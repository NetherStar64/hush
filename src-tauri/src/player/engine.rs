use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::Receiver, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::config::{EqConfig, EqFilterType, ReplayGainMode, TransitionMode};
use crate::discord::{DiscordHandle, PresenceData};
use crate::mpris::MprisHandle;
use crate::player::waveform::WaveformHandle;

use super::{Command, PlaybackStatus, PlayerSnapshot, TrackInfo};

const POSITION_INTERVAL: Duration = Duration::from_millis(200);
const BACKGROUND_POSITION_INTERVAL: Duration = Duration::from_millis(1000);
const BACKGROUND_POLL_INTERVAL: Duration = Duration::from_millis(250);
const PAUSED_POLL_INTERVAL: Duration = Duration::from_millis(500);
const MPRIS_POSITION_INTERVAL: Duration = Duration::from_millis(1000);
const DISCORD_REFRESH: Duration = Duration::from_secs(12);
const LEVELS_INTERVAL: Duration = Duration::from_millis(40);
const SPECTRUM_INTERVAL: Duration = Duration::from_millis(40);
const PLAYBACK_POLL_INTERVAL: Duration = Duration::from_millis(16);
const TICK_INTERVAL: Duration = Duration::from_millis(60);
const SPECTRUM_BANDS: u32 = 512;
const SPECTRUM_OUTPUT_BANDS: usize = 5;
const SPECTRUM_FLOOR_DB: f64 = -60.0;
const SPECTRUM_MAX_BOOST_DB: f64 = 36.0;
const SPECTRUM_DETAILED_BANDS: usize = 32;
const SPECTRUM_ANALYZER_BANDS: usize = 96;
const LEVEL_ELEMENT_NAME: &str = "hush-level";
const SPECTRUM_ELEMENT_NAME: &str = "hush-spectrum";

/// How many consecutive ticks (≈60 ms each) a boundary condition must hold
/// before a fade is allowed to start. Guards against position-query transients.
const BOUNDARY_DEBOUNCE_TICKS: u32 = 5;
/// The window at the end of a track where the gapless switch is expected.
const WRAP_WINDOW: f64 = 3.0;
/// Extra slack on top of the remaining duration before the fallback advance.
/// Keep this small: if the position-wrap heuristic misses a gapless switch,
/// the UI must not keep showing the old track for several seconds while the
/// new one is already audible.
const ADVANCE_DEADLINE_MARGIN: f64 = 0.75;
/// After an advance, ignore pipeline position updates while things settle.
const POSITION_SETTLE: Duration = Duration::from_millis(1500);
const NORMAL_PLAYBACK_RATE: f64 = 1.0;
const PLAYBACK_RATE_EPSILON: f64 = 1e-4;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PositionEvent {
    position: f64,
    duration: f64,
}

#[derive(Clone, Serialize)]
struct ErrorEvent {
    message: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct GainEvent {
    applied: Option<f64>,
    mode: ReplayGainMode,
    effective: ReplayGainMode,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdvancedEvent {
    track_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LevelsEvent {
    peak: f64,
    rms: f64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpectrumEvent {
    bands: [f32; SPECTRUM_OUTPUT_BANDS],
    detailed: [f32; SPECTRUM_DETAILED_BANDS],
    analyzer: Vec<f32>,
}

fn log_line(message: &str) {
    eprintln!("[hush] {message}");

    #[cfg(target_os = "windows")]
    {
        use std::io::Write;

        let dir = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("app.hush.desktop");
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("hush.log"))
            {
                let _ = writeln!(file, "{message}");
            }
        }
    }
}

fn emit_error(app: &AppHandle, message: &str) {
    log_line(&format!("playback error: {message}"));
    let _ = app.emit(
        "player://error",
        ErrorEvent {
            message: message.to_string(),
        },
    );
}

fn element_error(name: &str, err: impl std::fmt::Display) -> String {
    format!(
        "Could not create GStreamer element '{name}': {err}. \
         The GStreamer plugins may be missing or could not be loaded."
    )
}

fn make_leaky_branch_queue() -> Result<gst::Element, String> {
    gst::ElementFactory::make("queue")
        .property("max-size-time", 3_000_000_000u64)
        .property("max-size-buffers", 0u32)
        .property("max-size-bytes", 0u32)
        .property_from_str("leaky", "downstream")
        .build()
        .map_err(|err| element_error("queue", err))
}

fn make_branch_fakesink(sync: bool) -> Result<gst::Element, String> {
    gst::ElementFactory::make("fakesink")
        .property("sync", sync)
        .property("async", false)
        .build()
        .map_err(|err| element_error("fakesink", err))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FadeGoal {
    /// Fade out, then pause (manual fade-out).
    Pause,
    /// Fade out, then advance to the preloaded track (fade transitions).
    Advance,
    /// Fade from silence up to full volume after a transition.
    FadeIn,
    /// Just ramp and hold (no follow-up action).
    None,
}

#[derive(Clone, Copy)]
struct FadeRamp {
    from: f64,
    to: f64,
    started: Instant,
    duration: Duration,
    goal: FadeGoal,
}

struct Engine {
    app: AppHandle,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    discord: DiscordHandle,
    mpris: MprisHandle,
    waveforms: WaveformHandle,

    pipeline: Option<gst::Pipeline>,
    volume_el: Option<gst::Element>,
    /// Real audio sink, used for position queries. The pipeline-level query is
    /// unreliable once the waveform probe fakesink is in the chain: it reports
    /// the decode position, which runs ahead of what is audible.
    audio_sink_el: Option<gst::Element>,
    /// Real audio sink, when it exposes its own stream volume (pulsesink).
    /// Applying volume there makes changes audible immediately.
    sink_volume_el: Option<gst::Element>,
    fade_el: Option<gst::Element>,
    rg_el: Option<gst::Element>,
    eq_preamp_el: Option<gst::Element>,
    eq_el: Option<gst::Element>,
    level_el: Option<gst::Element>,
    spectrum_el: Option<gst::Element>,
    eq_applied: Option<AppliedEqState>,
    uri: Option<String>,

    rg_mode: ReplayGainMode,
    /// Effective album-mode selection used when `rg_mode == ReplayGainMode::Auto`.
    rg_auto_album: bool,
    preamp: f64,
    eq_config: EqConfig,
    user_volume: f64,
    muted: bool,
    playback_rate: f64,

    next: Arc<Mutex<Option<(String, TrackInfo)>>>,
    pending_advance: Arc<Mutex<Option<(String, TrackInfo)>>>,
    gapless_enabled: Arc<AtomicBool>,

    /// Preloaded track that playbin has queued; the bookkeeping advance waits
    /// for the stream-start / end-of-track switch.
    awaiting_advance: Option<(String, TrackInfo)>,
    advance_deadline: Instant,
    awaiting_wrap_hits: u32,
    settle_until: Option<Instant>,

    transition_mode: TransitionMode,
    fade_seconds: f64,
    spectrum_boost: f64,
    audio_device: Option<String>,
    fade_level: f64,
    fade_ramp: Option<FadeRamp>,
    boundary_ticks: u32,

    levels_enabled: bool,
    last_levels: Option<(f64, f64)>,
    last_level_emit: Instant,

    ui_visible: bool,
    spectrum_requested: bool,
    /// Shared lock-free gate read by the `spec_queue` pad probe so the FFT
    /// branch drops buffers before `audioconvert`/`spectrum` whenever no
    /// visible UI needs spectrum data.
    spectrum_active: Arc<AtomicBool>,
    spectrum_dirty: bool,
    spectrum_mags_buf: Vec<f64>,
    spectrum_power_buf: Vec<f64>,
    last_spectrum: [f32; SPECTRUM_OUTPUT_BANDS],
    last_detailed_spectrum: [f32; SPECTRUM_DETAILED_BANDS],
    last_analyzer_spectrum: Vec<f32>,
    last_spectrum_emit: Instant,

    last_position_emit: Instant,
    last_mpris_position: Instant,
    last_discord: Instant,
    last_gain: Option<f64>,

    stream_recovery_attempts: u8,
    last_recovery_at: Option<Instant>,
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    app: AppHandle,
    rx: Receiver<Command>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    discord: DiscordHandle,
    mpris: MprisHandle,
    waveforms: WaveformHandle,
    volume: f64,
    muted: bool,
    replaygain: ReplayGainMode,
    preamp: f64,
    transition_mode: TransitionMode,
    fade_seconds: f64,
    spectrum_boost: f64,
    audio_device: Option<String>,
    eq: EqConfig,
) {
    if gst::init().is_err() {
        emit_error(
            &app,
            "GStreamer could not be initialized. Check your GStreamer installation.",
        );
        return;
    }

    let audio_device = normalize_audio_device(audio_device);

    let mut engine = Engine {
        app,
        snapshot,
        discord,
        mpris,
        waveforms,
        pipeline: None,
        volume_el: None,
        audio_sink_el: None,
        sink_volume_el: None,
        fade_el: None,
        rg_el: None,
        eq_preamp_el: None,
        eq_el: None,
        level_el: None,
        spectrum_el: None,
        eq_applied: None,
        uri: None,
        rg_mode: replaygain,
        rg_auto_album: false,
        preamp,
        eq_config: eq,
        user_volume: volume.clamp(0.0, 1.0),
        muted,
        playback_rate: 1.0,
        next: Arc::new(Mutex::new(None)),
        pending_advance: Arc::new(Mutex::new(None)),
        gapless_enabled: Arc::new(AtomicBool::new(transition_mode == TransitionMode::Gapless)),
        awaiting_advance: None,
        advance_deadline: Instant::now(),
        awaiting_wrap_hits: 0,
        settle_until: None,
        transition_mode,
        fade_seconds: fade_seconds.clamp(1.0, 8.0),
        spectrum_boost: spectrum_boost.clamp(0.0, SPECTRUM_MAX_BOOST_DB),
        audio_device,
        fade_level: 1.0,
        fade_ramp: None,
        boundary_ticks: 0,
        levels_enabled: false,
        last_levels: None,
        last_level_emit: Instant::now() - LEVELS_INTERVAL,

        ui_visible: true,
        spectrum_requested: false,
        spectrum_active: Arc::new(AtomicBool::new(false)),
        spectrum_dirty: false,
        spectrum_mags_buf: Vec::with_capacity(SPECTRUM_BANDS as usize),
        spectrum_power_buf: Vec::with_capacity(SPECTRUM_BANDS as usize),
        last_spectrum: [0.0; SPECTRUM_OUTPUT_BANDS],
        last_detailed_spectrum: [0.0; SPECTRUM_DETAILED_BANDS],
        last_analyzer_spectrum: vec![0.0; SPECTRUM_ANALYZER_BANDS],
        last_spectrum_emit: Instant::now() - SPECTRUM_INTERVAL,

        last_position_emit: Instant::now() - POSITION_INTERVAL,
        last_mpris_position: Instant::now() - MPRIS_POSITION_INTERVAL,
        last_discord: Instant::now() - DISCORD_REFRESH,
        last_gain: None,
        stream_recovery_attempts: 0,
        last_recovery_at: None,
    };

    engine.mpris.set_volume(engine.user_volume);
    engine.mpris.set_status(PlaybackStatus::Stopped);

    let mut last_tick = Instant::now() - TICK_INTERVAL;

    loop {
        let next = match engine.poll_timeout() {
            Some(timeout) => rx.recv_timeout(timeout),
            None => rx
                .recv()
                .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(command) => engine.handle(command),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(command) = rx.try_recv() {
            engine.handle(command);
        }
        engine.poll_bus();
        if last_tick.elapsed() >= TICK_INTERVAL {
            last_tick = Instant::now();
            engine.tick();
        }
    }

    engine.teardown();
    engine.discord.clear();
}

impl Engine {
    // ----- snapshot helpers -------------------------------------------------

    fn snap(&self) -> PlayerSnapshot {
        self.snapshot
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn snap_transport(&self) -> (PlaybackStatus, f64, f64) {
        self.snapshot
            .lock()
            .map(|guard| (guard.status, guard.position, guard.duration))
            .unwrap_or((PlaybackStatus::Stopped, 0.0, 0.0))
    }

    fn snap_transport_buffering(&self) -> (PlaybackStatus, f64, f64, bool) {
        self.snapshot
            .lock()
            .map(|guard| {
                (
                    guard.status,
                    guard.position,
                    guard.duration,
                    guard.buffering,
                )
            })
            .unwrap_or((PlaybackStatus::Stopped, 0.0, 0.0, false))
    }

    fn mutate(&self, f: impl FnOnce(&mut PlayerSnapshot)) {
        if let Ok(mut guard) = self.snapshot.lock() {
            f(&mut guard);
        }
    }

    fn emit_state(&self) {
        let snapshot = self.snap();
        let _ = self.app.emit("player://state", &snapshot);
    }

    fn emit_position(&self) {
        let (_, position, duration) = self.snap_transport();
        let _ = self
            .app
            .emit("player://position", PositionEvent { position, duration });
    }

    // ----- command handling ------------------------------------------------

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load {
                url,
                track,
                start_position,
                play,
            } => self.load(url, track, start_position, play),
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::Stop => self.stop(),
            Command::Seek(position) => self.seek(position),
            Command::SeekBy(delta) => {
                let target = (self.snap_transport().1 + delta).max(0.0);
                self.seek(target);
            }
            Command::SetRate(rate) => self.set_rate(rate),
            Command::SetVolume(volume) => self.set_volume(volume),
            Command::SetMute(muted) => self.set_mute(muted),
            Command::SetReplayGain(mode) => self.set_replaygain(mode),
            Command::SetReplayGainAutoAlbum(album) => self.set_replaygain_auto_album(album),
            Command::SetPreamp(db) => {
                self.preamp = db;
                if let Some(rg) = self.rg_el.clone() {
                    rg.set_property("pre-amp", db);
                }
            }
            Command::SetEq(eq) => self.set_eq(eq),
            Command::SetAudioDevice(device) => self.set_audio_device(device),
            Command::Preload { url, track } => self.preload(url, track),
            Command::ClearPreload => self.clear_preload(),
            Command::SetLevelsEnabled(enabled) => {
                self.levels_enabled = enabled;
                if let Some(level) = self.level_el.clone() {
                    level.set_property("post-messages", enabled);
                }
                if !enabled {
                    self.last_levels = None;
                }
            }
            Command::SetSpectrumEnabled(enabled) => {
                self.spectrum_requested = enabled;
                self.sync_spectrum_active();
            }
            Command::SetUiVisible(visible) => {
                let was_visible = self.ui_visible;
                self.ui_visible = visible;
                self.sync_spectrum_active();
                if visible && !was_visible {
                    let (status, _, duration) = self.snap_transport();
                    if status == PlaybackStatus::Playing || status == PlaybackStatus::Paused {
                        if let Some(seconds) = self.playback_position() {
                            if seconds.is_finite() {
                                let clamped = if duration > 0.0 {
                                    seconds.clamp(0.0, duration)
                                } else {
                                    seconds.max(0.0)
                                };
                                self.mutate(|state| state.position = clamped);
                            }
                        }
                        self.emit_position();
                        self.last_position_emit = Instant::now();
                    }
                }
            }
            Command::SetTransition(mode, seconds) => {
                self.transition_mode = mode;
                self.fade_seconds = seconds.clamp(1.0, 8.0);
                self.gapless_enabled
                    .store(gapless_allowed(mode, self.playback_rate), Ordering::Relaxed);
            }
            Command::FadeOut {
                seconds,
                pause_after,
            } => {
                let goal = if pause_after {
                    FadeGoal::Pause
                } else {
                    FadeGoal::None
                };
                self.start_fade(0.0, seconds, goal);
            }
            Command::QueryPosition(reply) => {
                let position = self
                    .playback_position()
                    .unwrap_or_else(|| self.snap_transport().1);
                let _ = reply.send(position);
            }
        }
    }

    fn load(&mut self, url: String, track: TrackInfo, start_position: f64, play: bool) {
        self.uri = Some(url.clone());
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        self.clear_preload();
        self.reset_fade();
        self.fade_ramp = None;
        self.boundary_ticks = 0;
        self.fade_level = 1.0;
        self.playback_rate = 1.0;
        self.stream_recovery_attempts = 0;
        self.last_recovery_at = None;
        self.teardown();

        let start = if start_position.is_finite() {
            start_position.max(0.0)
        } else {
            0.0
        };
        let duration = track.duration.map(|d| d as f64).unwrap_or(0.0);
        self.mutate(|snapshot| {
            snapshot.track = Some(track.clone());
            snapshot.position = start;
            snapshot.duration = duration;
            snapshot.status = if play {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Paused
            };
            snapshot.buffering = true;
        });
        self.settle_until = Some(Instant::now() + POSITION_SETTLE);

        let _ = self.app.emit("hush://track", &track);
        self.mpris.set_metadata(&track);

        if !track.id.is_empty() {
            self.waveforms.playing_changed(Some(&track.id), duration);
            self.waveforms
                .analyze_current(track.id.clone(), url.clone(), duration);
        }

        match self.build(&url) {
            Ok(()) => self.start_playback(start, play),
            Err(err) => {
                self.fail(&err);
                return;
            }
        }

        self.emit_state();
        self.emit_position();
        self.update_discord();
    }

    fn preload(&mut self, url: String, track: TrackInfo) {
        // Pre-warm the next track's waveform while the current one plays, so it
        // is ready the moment a gapless/fade transition happens.
        if !track.id.is_empty() {
            let duration = track.duration.map(|value| value as f64).unwrap_or(0.0);
            self.waveforms
                .prewarm(track.id.clone(), url.clone(), duration);
        }
        if let Ok(mut next) = self.next.lock() {
            *next = Some((url, track));
        }
    }

    fn clear_preload(&mut self) {
        if let Ok(mut next) = self.next.lock() {
            *next = None;
        }
        if let Ok(mut pending) = self.pending_advance.lock() {
            *pending = None;
        }
    }

    fn has_next(&self) -> bool {
        self.next
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    fn take_next(&mut self) -> Option<(String, TrackInfo)> {
        self.next.lock().ok().and_then(|mut guard| guard.take())
    }

    fn build(&mut self, uri: &str) -> Result<(), String> {
        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", uri)
            .build()
            .map_err(|err| element_error("playbin", err))?;

        // Configure HTTP sources (e.g. GstSoupHTTPSrc) to retry transient
        // disconnects/range-seek resets instead of immediately failing.
        let _ = playbin.connect("source-setup", false, |values| {
            if let Ok(source) = values[1].get::<gst::Element>() {
                if source.has_property("retries") {
                    source.set_property("retries", 5i32);
                }
                if source.has_property("timeout") {
                    source.set_property("timeout", 15u32);
                }
            }
            None
        });

        // hush is audio-only: never let an embedded video/cover stream open
        // a window.
        let video_sink = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .property("async", false)
            .build()
            .map_err(|err| element_error("fakesink", err))?;
        playbin.set_property("video-sink", &video_sink);

        if let Some(ref device_id) = self.audio_device {
            match create_audio_sink_for_device(device_id) {
                Some(sink) => {
                    playbin.set_property("audio-sink", &sink);
                }
                None => {
                    eprintln!(
                        "[hush] audio output device '{device_id}' not found; falling back to system default"
                    );
                }
            }
        }

        // Audio chain:
        //   tee ─┬─ rgvolume? → fade → volume → level?
        //        └─ audioconvert → audioresample → capsfilter(4k mono) → fakesink
        //
        // The second branch is the waveform playthrough probe: it costs no extra
        // bandwidth and sees the audio exactly as it is being played.
        let chain = gst::Bin::new();

        let tee = gst::ElementFactory::make("tee")
            .build()
            .map_err(|err| element_error("tee", err))?;
        chain.add(&tee).map_err(|e| e.to_string())?;

        let fade = gst::ElementFactory::make("volume")
            .property("volume", self.fade_level)
            .build()
            .map_err(|err| element_error("volume", err))?;
        let volume = gst::ElementFactory::make("volume")
            .property("volume", volume_to_linear_gain(self.user_volume))
            .property("mute", self.muted)
            .build()
            .map_err(|err| element_error("volume", err))?;
        chain.add(&fade).map_err(|e| e.to_string())?;
        chain.add(&volume).map_err(|e| e.to_string())?;

        let mut rg_el = None;
        if self.rg_mode != ReplayGainMode::Off {
            let rg = gst::ElementFactory::make("rgvolume")
                .property("album-mode", self.effective_rg_album_mode())
                .property("pre-amp", self.preamp)
                .build()
                .map_err(|err| element_error("rgvolume", err))?;
            chain.add(&rg).map_err(|e| e.to_string())?;
            rg_el = Some(rg);
        }

        // Always keep a fixed 24-band parametric EQ in the chain (unused or
        // bypassed bands sit at 0 dB gain). That way toggling EQ, switching
        // profiles with different band counts, or adding/removing bands updates
        // live in-place without tearing down the pipeline or WASAPI2 sink.
        let mut eq_conv_el = None;
        let mut eq_preamp_el = None;
        let mut eq_el = None;
        let mut eq_applied = None;
        match (
            gst::ElementFactory::make("audioconvert").build(),
            gst::ElementFactory::make("volume")
                .property("volume", 1.0f64)
                .build(),
            gst::ElementFactory::make("equalizer-nbands")
                .property("num-bands", EQ_MAX_BANDS as u32)
                .build(),
        ) {
            (Ok(conv), Ok(preamp), Ok(eq)) => {
                eq_applied = Some(apply_eq_config(
                    &preamp,
                    &eq,
                    &self.eq_config,
                    self.audio_device.as_deref(),
                    None,
                ));
                if chain.add(&conv).is_ok() && chain.add(&preamp).is_ok() && chain.add(&eq).is_ok()
                {
                    eq_conv_el = Some(conv);
                    eq_preamp_el = Some(preamp);
                    eq_el = Some(eq);
                }
            }
            _ => {
                log_line("equalizer-nbands unavailable; continuing without EQ");
            }
        }

        let level = match gst::ElementFactory::make("level")
            .property("interval", 40_000_000u64)
            .property("post-messages", self.levels_enabled)
            .build()
        {
            Ok(level) => {
                level.set_property("name", LEVEL_ELEMENT_NAME);
                chain.add(&level).map_err(|e| e.to_string())?;
                Some(level)
            }
            Err(err) => {
                eprintln!("[hush] level element unavailable: {err}");
                None
            }
        };

        let mut elements: Vec<gst::Element> = Vec::new();
        // Avoid carrying the stateful time-stretcher across playbin's gapless
        // stream boundary. Keep it out of the common 1x path; rebuild the
        // pipeline when entering/leaving non-1x playback so it is only present
        // while pitch-preserving rate changes are needed.
        if needs_time_stretch(self.playback_rate) {
            if let (Ok(st_conv), Ok(scaletempo), Ok(st_post)) = (
                gst::ElementFactory::make("audioconvert").build(),
                gst::ElementFactory::make("scaletempo").build(),
                gst::ElementFactory::make("audioconvert").build(),
            ) {
                if chain.add(&st_conv).is_ok()
                    && chain.add(&scaletempo).is_ok()
                    && chain.add(&st_post).is_ok()
                {
                    elements.push(st_conv);
                    elements.push(scaletempo);
                    elements.push(st_post);
                }
            }
        }
        if let Some(rg) = &rg_el {
            elements.push(rg.clone());
        }
        if let (Some(conv), Some(preamp), Some(eq)) = (&eq_conv_el, &eq_preamp_el, &eq_el) {
            elements.push(conv.clone());
            elements.push(preamp.clone());
            elements.push(eq.clone());
        }
        elements.push(fade.clone());
        elements.push(volume.clone());
        if let Some(level) = &level {
            elements.push(level.clone());
        }
        for pair in elements.windows(2) {
            pair[0].link(&pair[1]).map_err(|e| e.to_string())?;
        }

        let Some(tee_src) = tee.request_pad_simple("src_%u") else {
            return Err("tee has no request pad".to_string());
        };
        let first = elements.first().ok_or("empty audio chain")?;
        let chain_sink = first
            .static_pad("sink")
            .ok_or_else(|| "audio chain has no sink pad".to_string())?;
        tee_src.link(&chain_sink).map_err(|e| e.to_string())?;

        // Playthrough probe branch (silent, unthrottled).
        // Both tee side-branches use a leaky queue and `async=false` on their
        // fakesink so they complete READY->PAUSED synchronously without
        // blocking preroll or interfering with the real audio sink's ASYNC
        // state change.
        let tap_queue = make_leaky_branch_queue()?;
        let tap_convert = gst::ElementFactory::make("audioconvert")
            .build()
            .map_err(|err| element_error("audioconvert", err))?;
        let tap_resample = gst::ElementFactory::make("audioresample")
            .build()
            .map_err(|err| element_error("audioresample", err))?;
        let tap_caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("channels", 1i32)
            .field("rate", 4000i32)
            .build();
        let tap_filter = gst::ElementFactory::make("capsfilter")
            .property("caps", tap_caps)
            .build()
            .map_err(|err| element_error("capsfilter", err))?;
        let tap_sink = make_branch_fakesink(false)?;
        for element in [
            &tap_queue,
            &tap_convert,
            &tap_resample,
            &tap_filter,
            &tap_sink,
        ] {
            chain.add(element).map_err(|e| e.to_string())?;
        }
        gst::Element::link_many([
            &tap_queue,
            &tap_convert,
            &tap_resample,
            &tap_filter,
            &tap_sink,
        ])
        .map_err(|e| e.to_string())?;

        let Some(tap_src) = tee.request_pad_simple("src_%u") else {
            return Err("tee has no second request pad".to_string());
        };
        let tap_queue_sink = tap_queue
            .static_pad("sink")
            .ok_or_else(|| "queue has no sink pad".to_string())?;
        tap_src.link(&tap_queue_sink).map_err(|e| e.to_string())?;

        let waveforms_gate = self.waveforms.clone();
        if let Some(pad) = tap_queue.static_pad("src") {
            pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, _info| {
                if waveforms_gate.is_playing_complete() {
                    gst::PadProbeReturn::Drop
                } else {
                    gst::PadProbeReturn::Ok
                }
            });
        }

        let waveforms = self.waveforms.clone();
        if let Some(pad) = tap_filter.static_pad("src") {
            pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
                if let Some(buffer) = info.buffer() {
                    let pts = buffer.pts().map(|time| time.seconds_f64());
                    if let Ok(map) = buffer.map_readable() {
                        waveforms.feed_playback(pts, map.as_slice());
                    }
                }
                gst::PadProbeReturn::Ok
            });
        }

        // Spectrum visualizer branch (pre-volume so it dances even when muted).
        let spectrum_active_now = self.is_spectrum_active();
        let spectrum_el = if let Ok(spectrum) = gst::ElementFactory::make("spectrum")
            .property("name", SPECTRUM_ELEMENT_NAME)
            .property("bands", SPECTRUM_BANDS)
            .property("interval", 40_000_000u64)
            .property("threshold", -90i32)
            .property("post-messages", spectrum_active_now)
            .property("message-magnitude", true)
            .build()
        {
            // The audio sink buffers audio ahead of playback, so a plain tee
            // branch analyzes samples up to the sink's latency early. A leaky
            // queue lets the tee keep the sink fed, while `fakesink sync=true`
            // paces this branch to the pipeline clock. Avoid `identity sync=true`
            // here: it returns `NO_PREROLL` on READY->PAUSED, which clobbers
            // the real audio sink's `ASYNC` state change inside `playsink`.
            let spec_queue = make_leaky_branch_queue()?;
            let spec_active_gate = self.spectrum_active.clone();
            if let Some(pad) = spec_queue.static_pad("src") {
                pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, _info| {
                    if spec_active_gate.load(Ordering::Relaxed) {
                        gst::PadProbeReturn::Ok
                    } else {
                        gst::PadProbeReturn::Drop
                    }
                });
            }
            let spec_convert = gst::ElementFactory::make("audioconvert")
                .build()
                .map_err(|err| element_error("audioconvert", err))?;
            let spec_sink = make_branch_fakesink(true)?;
            for element in [&spec_queue, &spec_convert, &spectrum, &spec_sink] {
                chain.add(element).map_err(|e| e.to_string())?;
            }
            gst::Element::link_many([&spec_queue, &spec_convert, &spectrum, &spec_sink])
                .map_err(|e| e.to_string())?;

            let Some(spec_src) = tee.request_pad_simple("src_%u") else {
                return Err("tee has no spectrum request pad".to_string());
            };
            let spec_queue_sink = spec_queue
                .static_pad("sink")
                .ok_or_else(|| "queue has no sink pad".to_string())?;
            spec_src.link(&spec_queue_sink).map_err(|e| e.to_string())?;
            Some(spectrum)
        } else {
            eprintln!("[hush] spectrum element unavailable; visualizer will fall back");
            None
        };

        let tee_sink = tee
            .static_pad("sink")
            .ok_or_else(|| "tee has no sink pad".to_string())?;
        let last = elements.last().ok_or("empty audio chain")?;
        let src_target = last
            .static_pad("src")
            .ok_or_else(|| "audio chain has no src pad".to_string())?;
        let sink_ghost = gst::GhostPad::with_target(&tee_sink).map_err(|e| e.to_string())?;
        let src_ghost = gst::GhostPad::with_target(&src_target).map_err(|e| e.to_string())?;
        chain.add_pad(&sink_ghost).map_err(|e| e.to_string())?;
        chain.add_pad(&src_ghost).map_err(|e| e.to_string())?;
        playbin.set_property("audio-filter", &chain);

        // Gapless: swap the URI on `about-to-finish`. The streaming thread
        // only records the pair; the engine loop does the bookkeeping later.
        // Hold a weak reference to `playbin` so the signal closure does not
        // form a reference cycle that leaks the pipeline on teardown.
        let playbin_for_signal = playbin.downgrade();
        let next_for_signal = self.next.clone();
        let pending_for_signal = self.pending_advance.clone();
        let gapless_for_signal = self.gapless_enabled.clone();
        let _ = playbin.connect("about-to-finish", false, move |_| {
            if !gapless_for_signal.load(Ordering::Relaxed) {
                return None;
            }
            let playbin_for_signal = playbin_for_signal.upgrade()?;
            let pair = next_for_signal
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            if let Some((url, track)) = pair {
                playbin_for_signal.set_property("uri", url.as_str());
                if let Ok(mut pending) = pending_for_signal.lock() {
                    *pending = Some((url, track));
                }
            }
            None
        });

        let pipeline = gst::Pipeline::new();
        pipeline.add(&playbin).map_err(|e| e.to_string())?;

        self.pipeline = Some(pipeline);
        self.volume_el = Some(volume);
        self.fade_el = Some(fade);
        self.rg_el = rg_el;
        self.eq_preamp_el = eq_preamp_el;
        self.eq_el = eq_el;
        self.level_el = level;
        self.spectrum_el = spectrum_el;
        self.eq_applied = eq_applied;
        Ok(())
    }

    fn start_playback(&mut self, position: f64, play: bool) {
        let Some(pipeline) = self.pipeline.clone() else {
            return;
        };
        let _ = pipeline.set_state(gst::State::Paused);
        let _ = pipeline.state(gst::ClockTime::from_seconds(5));
        self.resolve_audio_sink();
        self.resolve_sink_volume();

        if position.is_finite() && (position > 0.5 || needs_time_stretch(self.playback_rate)) {
            let _ = pipeline.seek(
                self.playback_rate,
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                gst::ClockTime::from_seconds_f64(position),
                gst::SeekType::None,
                gst::ClockTime::NONE,
            );
        }

        if play {
            let _ = pipeline.set_state(gst::State::Playing);
            self.mutate(|snapshot| snapshot.status = PlaybackStatus::Playing);
        } else {
            self.mutate(|snapshot| snapshot.status = PlaybackStatus::Paused);
        }

        self.mpris.set_status(self.snap_transport().0);
        self.emit_state();
        self.emit_position();
    }

    fn play(&mut self) {
        if let Some(pipeline) = self.pipeline.clone() {
            self.restore_fade();
            let _ = pipeline.set_state(gst::State::Playing);
            self.mutate(|snapshot| snapshot.status = PlaybackStatus::Playing);
            self.emit_state();
            self.mpris.set_status(PlaybackStatus::Playing);
            self.update_discord();
        } else if let Some(uri) = self.uri.clone() {
            let position = self.snap_transport().1;
            match self.build(&uri) {
                Ok(()) => {
                    self.start_playback(position, true);
                    self.update_discord();
                }
                Err(err) => self.fail(&err),
            }
        }
    }

    fn pause(&mut self) {
        self.pause_internal();
    }

    fn pause_internal(&mut self) {
        if let Some(pipeline) = self.pipeline.clone() {
            let _ = pipeline.set_state(gst::State::Paused);
            if let Some(seconds) = self.playback_position() {
                self.mutate(|snapshot| snapshot.position = seconds);
            }
        }
        self.mutate(|snapshot| snapshot.status = PlaybackStatus::Paused);
        self.fade_ramp = None;
        self.boundary_ticks = 0;
        self.emit_state();
        self.emit_position();
        self.mpris.set_status(PlaybackStatus::Paused);
        self.update_discord();
    }

    fn stop(&mut self) {
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        self.clear_preload();
        self.reset_fade();
        self.fade_ramp = None;
        self.boundary_ticks = 0;
        self.fade_level = 1.0;
        self.playback_rate = 1.0;
        self.stream_recovery_attempts = 0;
        self.last_recovery_at = None;
        self.teardown();
        self.uri = None;
        self.waveforms.playing_changed(None, 0.0);
        self.mutate(|snapshot| {
            snapshot.status = PlaybackStatus::Stopped;
            snapshot.position = 0.0;
            snapshot.duration = 0.0;
            snapshot.track = None;
            snapshot.buffering = false;
        });
        self.emit_state();
        self.emit_position();
        self.mpris.set_status(PlaybackStatus::Stopped);
        self.mpris.clear_metadata();
        self.update_discord();
    }

    fn seek(&mut self, position: f64) {
        if !position.is_finite() {
            return;
        }
        // Seeking overrides a pending transition fade.
        self.reset_fade();
        if let Some(ramp) = self.fade_ramp {
            if ramp.goal != FadeGoal::FadeIn {
                self.fade_ramp = None;
                self.fade_level = 1.0;
            }
        }
        if self.fade_ramp.is_none() {
            if let Some(element) = self.fade_el.clone() {
                element.set_property("volume", 1.0);
            }
        }
        self.settle_until = None;
        self.boundary_ticks = 0;
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;

        let duration = self.snap_transport().2;
        let target = if !position.is_finite() {
            0.0
        } else if duration > 0.0 {
            position.clamp(0.0, duration)
        } else {
            position.clamp(0.0, 86_400.0 * 365.0)
        };

        if let Some(pipeline) = self.pipeline.clone() {
            let _ = pipeline.seek(
                self.playback_rate,
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                gst::ClockTime::from_seconds_f64(target),
                gst::SeekType::None,
                gst::ClockTime::NONE,
            );
            self.mutate(|snapshot| snapshot.position = target);
            self.emit_position();
            self.mpris.seeked(target);
            self.update_discord();
        }
    }

    fn set_rate(&mut self, rate: f64) {
        if !rate.is_finite() {
            return;
        }
        let clamped = rate.clamp(0.25, 2.0);
        if (self.playback_rate - clamped).abs() < PLAYBACK_RATE_EPSILON {
            return;
        }
        let rebuild_filter_chain =
            needs_time_stretch(self.playback_rate) != needs_time_stretch(clamped);
        self.playback_rate = clamped;
        self.gapless_enabled.store(
            gapless_allowed(self.transition_mode, clamped),
            Ordering::Relaxed,
        );

        if rebuild_filter_chain {
            let Some(uri) = self.uri.clone() else {
                return;
            };
            let (status, snap_position, _) = self.snap_transport();
            let position = self
                .playback_position()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .unwrap_or(snap_position);
            let was_playing = status == PlaybackStatus::Playing;
            self.teardown();
            match self.build(&uri) {
                Ok(()) => self.start_playback(position, was_playing),
                Err(err) => self.fail(&err),
            }
        } else if let Some(pipeline) = self.pipeline.clone() {
            let pos = self
                .playback_position()
                .unwrap_or_else(|| self.snap_transport().1)
                .max(0.0);
            let _ = pipeline.seek(
                clamped,
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                gst::ClockTime::from_seconds_f64(pos),
                gst::SeekType::None,
                gst::ClockTime::NONE,
            );
        }
    }

    /// Locate the real audio sink once per pipeline. Playback position must be
    /// queried from it directly: once the waveform probe's un-synced fakesink
    /// is in the chain, the pipeline/playsink query reports the decode
    /// position, which runs ahead of the audible position by the internal
    /// queue + sink buffer (about a second).
    fn resolve_audio_sink(&mut self) {
        if self.audio_sink_el.is_some() {
            return;
        }
        let Some(pipeline) = self.pipeline.clone() else {
            return;
        };
        self.audio_sink_el = find_audio_sink(&pipeline);
    }

    /// Audible playback position in seconds. Falls back to the pipeline query
    /// only when no concrete audio sink has been resolved yet — falling back
    /// transiently after sink resolution would jump ahead to decode position
    /// and then snap backwards on the next sink query.
    fn playback_position(&self) -> Option<f64> {
        if let Some(sink) = self.audio_sink_el.as_ref() {
            return sink
                .query_position::<gst::ClockTime>()
                .map(|position| position.seconds_f64());
        }
        self.pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.query_position::<gst::ClockTime>())
            .map(|position| position.seconds_f64())
    }

    /// Find the real audio sink once per pipeline. PulseAudio/PipeWire apply a
    /// stream's own volume at mix time, so using it makes slider changes
    /// audible immediately instead of after the buffered audio drains.
    fn resolve_sink_volume(&mut self) {
        if self.sink_volume_el.is_some() {
            return;
        }
        let Some(pipeline) = self.pipeline.clone() else {
            return;
        };
        let Some(sink) = find_output_sink(&pipeline) else {
            return;
        };
        // The sink now owns the user volume; keep the chain element at unity
        // so the two do not multiply.
        if let Some(element) = self.volume_el.clone() {
            element.set_property("volume", 1.0);
        }
        sink.set_property("volume", volume_to_linear_gain(self.user_volume));
        if sink.has_property("mute") {
            sink.set_property("mute", self.muted);
        }
        self.sink_volume_el = Some(sink);
    }

    fn set_volume(&mut self, volume: f64) {
        if !volume.is_finite() {
            return;
        }
        let volume = volume.clamp(0.0, 1.0);
        self.user_volume = volume;
        self.resolve_sink_volume();
        let gain = volume_to_linear_gain(volume);
        if let Some(sink) = self.sink_volume_el.clone() {
            sink.set_property("volume", gain);
            if let Some(element) = self.volume_el.clone() {
                element.set_property("volume", 1.0);
            }
        } else if let Some(element) = self.volume_el.clone() {
            element.set_property("volume", gain);
        }
        self.mutate(|snapshot| snapshot.volume = volume);
        self.emit_state();
        self.mpris.set_volume(volume);
    }

    fn set_mute(&mut self, muted: bool) {
        self.muted = muted;
        self.resolve_sink_volume();
        if let Some(sink) = self.sink_volume_el.clone() {
            if sink.has_property("mute") {
                sink.set_property("mute", muted);
            }
        }
        if let Some(element) = self.volume_el.clone() {
            element.set_property("mute", muted);
        }
        self.mutate(|snapshot| snapshot.muted = muted);
        self.emit_state();
    }

    fn effective_rg_mode(&self) -> ReplayGainMode {
        effective_replaygain_mode(self.rg_mode, self.rg_auto_album)
    }

    fn effective_rg_album_mode(&self) -> bool {
        self.effective_rg_mode() == ReplayGainMode::Album
    }

    fn set_replaygain_auto_album(&mut self, album: bool) {
        if album == self.rg_auto_album {
            return;
        }
        self.rg_auto_album = album;
        if self.rg_mode == ReplayGainMode::Auto {
            if let Some(element) = self.rg_el.clone() {
                element.set_property("album-mode", album);
            }
            self.last_gain = None;
        }
    }

    fn set_replaygain(&mut self, mode: ReplayGainMode) {
        if mode == self.rg_mode {
            return;
        }

        let was_off = self.rg_mode == ReplayGainMode::Off;
        let now_off = mode == ReplayGainMode::Off;
        self.rg_mode = mode;
        self.mutate(|snapshot| snapshot.replaygain = mode);

        if was_off || now_off {
            // The gain stage must be added/removed, so rebuild while keeping
            // the current position and transport state.
            let (status, position, _) = self.snap_transport();
            if status != PlaybackStatus::Stopped {
                if let Some(uri) = self.uri.clone() {
                    self.awaiting_advance = None;
                    self.awaiting_wrap_hits = 0;
                    self.fade_ramp = None;
                    self.teardown();
                    match self.build(&uri) {
                        Ok(()) => {
                            let play = status == PlaybackStatus::Playing;
                            self.start_playback(position, play);
                        }
                        Err(err) => self.fail(&err),
                    }
                }
            }
        } else if let Some(element) = self.rg_el.clone() {
            element.set_property("album-mode", self.effective_rg_album_mode());
        }

        self.last_gain = None;
        self.emit_state();
    }

    fn set_eq(&mut self, config: EqConfig) {
        if config == self.eq_config {
            return;
        }
        self.eq_config = config;
        if let (Some(preamp), Some(eq)) = (self.eq_preamp_el.clone(), self.eq_el.clone()) {
            let next_applied = apply_eq_config(
                &preamp,
                &eq,
                &self.eq_config,
                self.audio_device.as_deref(),
                self.eq_applied.as_ref(),
            );
            self.eq_applied = Some(next_applied);
        }
    }

    fn set_audio_device(&mut self, device: Option<String>) {
        let normalized = normalize_audio_device(device);
        if normalized == self.audio_device {
            return;
        }
        self.audio_device = normalized;
        let (status, position, _) = self.snap_transport();
        if status != PlaybackStatus::Stopped {
            if let Some(uri) = self.uri.clone() {
                self.awaiting_advance = None;
                self.awaiting_wrap_hits = 0;
                self.fade_ramp = None;
                self.teardown();
                match self.build(&uri) {
                    Ok(()) => {
                        let play = status == PlaybackStatus::Playing;
                        self.start_playback(position, play);
                    }
                    Err(err) => self.fail(&err),
                }
            }
        }
    }

    // ----- fades / boundaries ----------------------------------------------

    fn restore_fade(&mut self) {
        if self.fade_ramp.is_none() {
            self.fade_level = 1.0;
            if let Some(element) = self.fade_el.clone() {
                element.set_property("volume", 1.0);
            }
        }
    }

    fn start_fade(&mut self, to: f64, seconds: f64, goal: FadeGoal) {
        let seconds = if seconds.is_finite() { seconds } else { 0.05 };
        let duration = Duration::from_secs_f64(seconds.clamp(0.05, 60.0));
        self.fade_ramp = Some(FadeRamp {
            from: self.fade_level,
            to,
            started: Instant::now(),
            duration,
            goal,
        });
    }

    fn reset_fade(&mut self) {
        if let Some(ramp) = self.fade_ramp {
            if ramp.goal == FadeGoal::Pause {
                self.fade_ramp = None;
            }
        }
        if self.fade_ramp.is_none() {
            self.fade_level = 1.0;
            if let Some(element) = self.fade_el.clone() {
                element.set_property("volume", 1.0);
            }
        }
    }

    fn tick_fade(&mut self) {
        let Some(ramp) = self.fade_ramp else {
            return;
        };

        let elapsed = ramp.started.elapsed().as_secs_f64();
        let total = ramp.duration.as_secs_f64().max(0.001);
        let progress = (elapsed / total).clamp(0.0, 1.0);
        let level = ramp.from + (ramp.to - ramp.from) * progress;
        self.fade_level = level;
        if let Some(element) = self.fade_el.clone() {
            element.set_property("volume", level);
        }

        if progress < 1.0 {
            return;
        }

        self.fade_ramp = None;
        match ramp.goal {
            FadeGoal::Pause => self.pause_internal(),
            FadeGoal::Advance => {
                log_line("boundary: fade complete, rebuilding next track");
                if !self.advance_via_rebuild() {
                    self.restore_fade();
                }
            }
            FadeGoal::FadeIn | FadeGoal::None => {}
        }
    }

    fn tick_boundary(&mut self) {
        if self.fade_ramp.is_some() {
            self.boundary_ticks = 0;
            return;
        }
        let (status, position, duration) = self.snap_transport();
        if status != PlaybackStatus::Playing || duration <= 0.0 {
            self.boundary_ticks = 0;
            return;
        }
        let remaining = duration - position;
        if !remaining.is_finite() || remaining <= 0.0 {
            self.boundary_ticks = 0;
            return;
        }

        let transition_ready = self.transition_mode == TransitionMode::Fade
            && self.has_next()
            && remaining <= self.fade_seconds + 0.2;

        if transition_ready {
            self.boundary_ticks = self.boundary_ticks.saturating_add(1);
            if self.boundary_ticks < BOUNDARY_DEBOUNCE_TICKS {
                return;
            }
            self.boundary_ticks = 0;
            log_line(&format!(
                "boundary: fade transition trigger remaining={remaining:.2}s"
            ));
            self.start_fade(0.0, remaining.max(0.3), FadeGoal::Advance);
        } else {
            self.boundary_ticks = 0;
        }
    }

    fn advance_via_rebuild(&mut self) -> bool {
        let Some((url, track)) = self.take_next() else {
            return false;
        };
        self.advance_to(url, track, true);
        true
    }

    fn advance_to(&mut self, url: String, track: TrackInfo, rebuild: bool) {
        self.uri = Some(url.clone());
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        self.fade_ramp = None;
        self.boundary_ticks = 0;

        let duration = track.duration.map(|d| d as f64).unwrap_or(0.0);
        self.mutate(|snapshot| {
            snapshot.track = Some(track.clone());
            snapshot.position = 0.0;
            snapshot.duration = duration;
            snapshot.status = PlaybackStatus::Playing;
            snapshot.buffering = rebuild;
        });

        if !track.id.is_empty() {
            self.waveforms.playing_changed(Some(&track.id), duration);
            self.waveforms
                .analyze_current(track.id.clone(), url.clone(), duration);
        }

        if rebuild {
            self.teardown();
            let fading = self.transition_mode == TransitionMode::Fade;
            self.fade_level = if fading { 0.0 } else { 1.0 };
            match self.build(&url) {
                Ok(()) => {
                    self.start_playback(0.0, true);
                    if fading {
                        self.start_fade(1.0, self.fade_seconds.max(0.5), FadeGoal::FadeIn);
                    }
                }
                Err(err) => {
                    self.fail(&err);
                    return;
                }
            }
        }
        self.settle_until = Some(Instant::now() + POSITION_SETTLE);

        let _ = self.app.emit("hush://track", &track);
        let _ = self.app.emit(
            "player://advanced",
            AdvancedEvent {
                track_id: track.id.clone(),
            },
        );
        self.mpris.set_metadata(&track);
        self.emit_state();
        self.emit_position();
        self.update_discord();
    }

    // ----- boundary detection ----------------------------------------------

    fn on_stream_start(&mut self) {
        let Some(pair) = self.awaiting_advance.clone() else {
            return;
        };
        let (_, position, duration) = self.snap_transport();
        let remaining = (duration - position).max(0.0);
        if remaining > WRAP_WINDOW {
            // STREAM_START can be posted while the next item is being
            // prerolled; defer until the real end-of-track switch.
            log_line(&format!(
                "boundary: stream-start early (remaining={remaining:.1}s), deferring"
            ));
            return;
        }
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        log_line("boundary: stream-start advance");
        self.advance_to(pair.0, pair.1, false);
    }

    fn tick_awaiting_advance(&mut self) {
        let Some(pair) = self.awaiting_advance.clone() else {
            self.awaiting_wrap_hits = 0;
            return;
        };
        let (status, position, duration, buffering) = self.snap_transport_buffering();
        let remaining = (duration - position).max(0.0);
        if status != PlaybackStatus::Playing || buffering {
            // Keep the deadline tracking remaining playback time while paused
            // or buffering so resuming never triggers a premature advance.
            self.advance_deadline =
                Instant::now() + Duration::from_secs_f64(remaining + ADVANCE_DEADLINE_MARGIN);
            return;
        }

        let near_end = remaining <= WRAP_WINDOW;
        let query = self.playback_position();

        if near_end && position > 0.5 && query.map(|seconds| seconds < 0.5).unwrap_or(false) {
            self.awaiting_wrap_hits = self.awaiting_wrap_hits.saturating_add(1);
        } else {
            self.awaiting_wrap_hits = 0;
        }

        let wrapped = self.awaiting_wrap_hits >= 2;
        let expired = Instant::now() >= self.advance_deadline;
        if wrapped || expired {
            if expired && !wrapped {
                log_line(&format!(
                    "boundary: advance deadline fallback (remaining={remaining:.1}s)"
                ));
            } else {
                log_line("boundary: position-wrap advance");
            }
            self.awaiting_advance = None;
            self.awaiting_wrap_hits = 0;
            self.advance_to(pair.0, pair.1, false);
        }
    }

    // ----- bus / ticking ---------------------------------------------------

    fn poll_bus(&mut self) {
        let Some(pipeline) = self.pipeline.clone() else {
            return;
        };
        let Some(bus) = pipeline.bus() else {
            return;
        };

        let mut pending = Vec::new();
        while let Some(message) = bus.pop() {
            pending.push(message);
        }

        let mut latest_level: Option<gst::Message> = None;
        let mut latest_spectrum: Option<gst::Message> = None;
        let mut aborted = false;

        for message in pending {
            match message.view() {
                gst::MessageView::Eos(_) => self.on_eos(),
                gst::MessageView::StreamStart(_) => self.on_stream_start(),
                gst::MessageView::Error(error) => {
                    let detail = error.error().to_string();
                    let debug = error.debug().map(|d| d.to_string()).unwrap_or_default();
                    let text = if debug.is_empty() {
                        detail.clone()
                    } else {
                        format!("{detail} ({debug})")
                    };
                    if is_transient_playback_error(&detail, &debug)
                        && self.try_recover_stream(&text)
                    {
                        aborted = true;
                        break;
                    }
                    self.fail(&text);
                    aborted = true;
                    break;
                }
                gst::MessageView::Warning(warning) => {
                    eprintln!("[hush] gstreamer warning: {}", warning.error());
                }
                gst::MessageView::Buffering(buffering) => {
                    let percent = buffering.percent();
                    let buffering_active = percent < 100;
                    self.mutate(|snapshot| snapshot.buffering = buffering_active);
                    if !buffering_active {
                        self.emit_state();
                    }
                }
                gst::MessageView::DurationChanged(_) => {
                    self.refresh_duration();
                }
                gst::MessageView::AsyncDone(_) => {
                    if self.audio_sink_el.is_none() {
                        self.resolve_audio_sink();
                    }
                    if self.sink_volume_el.is_none() {
                        self.resolve_sink_volume();
                    }
                    self.refresh_duration();
                }
                gst::MessageView::Element(element) => {
                    let coalesced = element
                        .src()
                        .zip(element.structure())
                        .map(|(src, st)| (src.name(), st.name()));
                    match coalesced {
                        Some((src, st)) if src == LEVEL_ELEMENT_NAME && st == "level" => {
                            latest_level = Some(message);
                        }
                        Some((src, st)) if src == SPECTRUM_ELEMENT_NAME && st == "spectrum" => {
                            latest_spectrum = Some(message);
                        }
                        _ => self.on_element_message(element),
                    }
                }
                _ => {}
            }
        }

        if !aborted {
            if let Some(msg) = latest_level {
                if let gst::MessageView::Element(element) = msg.view() {
                    self.on_element_message(element);
                }
            }
            if let Some(msg) = latest_spectrum {
                if let gst::MessageView::Element(element) = msg.view() {
                    self.on_element_message(element);
                }
            }
        }
    }

    fn on_element_message(&mut self, message: &gst::message::Element) {
        let Some(source) = message.src() else {
            return;
        };
        let Some(structure) = message.structure() else {
            return;
        };
        let name = source.name();
        let structure_name = structure.name();

        if self.levels_enabled && name == LEVEL_ELEMENT_NAME && structure_name == "level" {
            let peak = read_level_max(structure, "peak");
            let rms = read_level_max(structure, "rms");

            self.last_levels = Some((db_to_amplitude(peak, true), db_to_amplitude(rms, false)));
            return;
        }

        if name == SPECTRUM_ELEMENT_NAME && structure_name == "spectrum" {
            if !self.is_spectrum_active() {
                return;
            }
            read_level_array_into(structure, "magnitude", &mut self.spectrum_mags_buf);
            self.spectrum_power_buf.clear();
            self.spectrum_power_buf.extend(
                self.spectrum_mags_buf
                    .iter()
                    .map(|&db| 10_f64.powf(db / 10.0)),
            );
            self.last_spectrum =
                aggregate_spectrum_from_powers(&self.spectrum_power_buf, self.spectrum_boost);
            self.last_detailed_spectrum = aggregate_detailed_spectrum_from_powers(
                &self.spectrum_power_buf,
                self.spectrum_boost,
            );
            aggregate_analyzer_spectrum_into(
                &self.spectrum_mags_buf,
                &self.spectrum_power_buf,
                self.spectrum_boost,
                &mut self.last_analyzer_spectrum,
            );
            self.spectrum_dirty = true;
            if self.snap_transport().0 == PlaybackStatus::Playing {
                self.emit_spectrum();
            }
        }
    }

    fn refresh_duration(&mut self) {
        // Ignore duration updates while a gapless next track is prerolling;
        // otherwise a shorter next track would overwrite the current track's
        // duration and prematurely trigger `on_stream_start`.
        if self.awaiting_advance.is_some() {
            return;
        }
        if let Some(pipeline) = self.pipeline.clone() {
            if let Some(duration) = pipeline.query_duration::<gst::ClockTime>() {
                let seconds = duration.seconds_f64();
                if seconds.is_finite() && seconds > 0.0 {
                    self.mutate(|snapshot| snapshot.duration = seconds);
                    self.waveforms.set_duration(seconds);
                    self.emit_state();
                }
            }
        }
    }

    fn tick(&mut self) {
        // Gapless swap recorded by the streaming thread.
        let pending = self
            .pending_advance
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some((url, track)) = pending {
            let (_, position, duration) = self.snap_transport();
            let remaining = (duration - position).max(0.0);
            self.advance_deadline =
                Instant::now() + Duration::from_secs_f64(remaining + ADVANCE_DEADLINE_MARGIN);
            self.awaiting_advance = Some((url, track));
            self.awaiting_wrap_hits = 0;
            log_line(&format!(
                "boundary: about-to-finish (remaining={remaining:.1}s)"
            ));
        }

        self.tick_awaiting_advance();
        self.tick_fade();
        self.tick_boundary();

        let (status, mut current_position, duration) = self.snap_transport();

        if status == PlaybackStatus::Playing {
            // After an advance, reject the old track's tail position for a
            // short settle window (but let the new track's clock through).
            let settle_limit = self.settle_until.and_then(|until| {
                until
                    .checked_sub(POSITION_SETTLE)
                    .map(|advanced| advanced.elapsed().as_secs_f64() + 1.0)
            });
            if let Some(seconds) = self.playback_position() {
                if seconds.is_finite() {
                    let value = seconds.max(0.0);
                    let plausible = settle_limit.map(|limit| value <= limit).unwrap_or(true);
                    if plausible {
                        let clamped = if duration > 0.0 {
                            value.clamp(0.0, duration)
                        } else {
                            value
                        };
                        current_position = clamped;
                        self.mutate(|state| state.position = clamped);
                    }
                }
            }

            let position_interval = if self.ui_visible {
                POSITION_INTERVAL
            } else {
                BACKGROUND_POSITION_INTERVAL
            };
            if self.last_position_emit.elapsed() >= position_interval {
                self.emit_position();
                self.last_position_emit = Instant::now();
            }

            if self.last_mpris_position.elapsed() >= MPRIS_POSITION_INTERVAL {
                self.mpris.set_position(current_position);
                self.last_mpris_position = Instant::now();
            }

            if self.last_discord.elapsed() >= DISCORD_REFRESH {
                self.update_discord();
                self.last_discord = Instant::now();
            }

            self.emit_levels();
            self.emit_spectrum();
        }

        if self
            .settle_until
            .map(|until| Instant::now() >= until)
            .unwrap_or(false)
        {
            self.settle_until = None;
        }

        if status == PlaybackStatus::Playing {
            if let Some(element) = self.rg_el.clone() {
                let gain = element.property::<f64>("result-gain");
                let changed = self
                    .last_gain
                    .map(|previous| (previous - gain).abs() > 0.05)
                    .unwrap_or(true);
                if changed {
                    self.last_gain = Some(gain);
                    let _ = self.app.emit(
                        "player://gain",
                        GainEvent {
                            applied: Some(gain),
                            mode: self.rg_mode,
                            effective: self.effective_rg_mode(),
                        },
                    );
                }
            }
        }
    }

    fn is_spectrum_active(&self) -> bool {
        self.ui_visible && self.spectrum_requested
    }

    fn sync_spectrum_active(&mut self) {
        let active = self.is_spectrum_active();
        self.spectrum_active.store(active, Ordering::Relaxed);
        if let Some(spectrum) = self.spectrum_el.clone() {
            spectrum.set_property("post-messages", active);
        }
        if !active {
            self.spectrum_dirty = false;
            self.last_spectrum = [0.0; SPECTRUM_OUTPUT_BANDS];
            self.last_detailed_spectrum = [0.0; SPECTRUM_DETAILED_BANDS];
            self.last_analyzer_spectrum.fill(0.0);
        }
    }

    fn poll_timeout(&self) -> Option<Duration> {
        let (status, position, duration) = self.snap_transport();
        if self.pipeline.is_none() && status == PlaybackStatus::Stopped {
            return None;
        }
        if self.fade_ramp.is_some() || self.awaiting_advance.is_some() {
            return Some(TICK_INTERVAL);
        }
        match status {
            PlaybackStatus::Stopped => None,
            PlaybackStatus::Paused => Some(PAUSED_POLL_INTERVAL),
            PlaybackStatus::Playing => {
                if self.is_spectrum_active() {
                    return Some(PLAYBACK_POLL_INTERVAL);
                }
                if self.ui_visible {
                    return Some(TICK_INTERVAL);
                }
                let near_end = duration > 0.0 && (duration - position) <= (self.fade_seconds + 5.0);
                if near_end {
                    Some(TICK_INTERVAL)
                } else {
                    Some(BACKGROUND_POLL_INTERVAL)
                }
            }
        }
    }

    fn emit_levels(&mut self) {
        if !self.levels_enabled || self.last_level_emit.elapsed() < LEVELS_INTERVAL {
            return;
        }
        let Some((peak, rms)) = self.last_levels else {
            return;
        };
        self.last_level_emit = Instant::now();
        let _ = self.app.emit("player://levels", LevelsEvent { peak, rms });
    }

    fn emit_spectrum(&mut self) {
        if !self.spectrum_dirty
            || !self.is_spectrum_active()
            || self.last_spectrum_emit.elapsed() < SPECTRUM_INTERVAL
        {
            return;
        }
        self.spectrum_dirty = false;
        self.last_spectrum_emit = Instant::now();
        let _ = self.app.emit(
            "player://spectrum",
            SpectrumEvent {
                bands: self.last_spectrum,
                detailed: self.last_detailed_spectrum,
                analyzer: self.last_analyzer_spectrum.clone(),
            },
        );
    }

    fn on_eos(&mut self) {
        // A fade-out may still be ramping when the stream ends; finish it as
        // a pause instead of advancing.
        let pausing = matches!(self.fade_ramp.map(|ramp| ramp.goal), Some(FadeGoal::Pause));
        if pausing {
            self.fade_ramp = None;
            self.boundary_ticks = 0;
            self.fade_level = 0.0;
            if let Some(element) = self.fade_el.clone() {
                element.set_property("volume", 0.0);
            }
            log_line("boundary: eos during fade-out, pausing");
            self.pause_internal();
            return;
        }

        // The gapless switch already happened in playbin: bookkeeping only.
        let pending = self.awaiting_advance.take().or_else(|| {
            self.pending_advance
                .lock()
                .ok()
                .and_then(|mut guard| guard.take())
        });
        if let Some((url, track)) = pending {
            self.awaiting_wrap_hits = 0;
            log_line("boundary: eos during gapless advance");
            self.advance_to(url, track, false);
            return;
        }

        // Fade mode: EOS arrived while (or before) the ramp finished.
        if matches!(
            self.fade_ramp.map(|ramp| ramp.goal),
            Some(FadeGoal::Advance)
        ) {
            self.fade_ramp = None;
            log_line("boundary: eos during fade transition");
            if self.advance_via_rebuild() {
                return;
            }
        }

        // Nothing was preloaded: the queue (or repeat) is handled upstream.
        let duration = self.snap_transport().2;
        self.boundary_ticks = 0;
        self.mutate(|snapshot| {
            snapshot.status = PlaybackStatus::Stopped;
            snapshot.position = duration;
            snapshot.buffering = false;
        });
        self.emit_state();
        self.emit_position();
        log_line("boundary: eos without preload, emitting ended");
        let _ = self.app.emit("player://ended", ());
        self.mpris.set_status(PlaybackStatus::Stopped);
        self.update_discord();
    }

    fn try_recover_stream(&mut self, reason: &str) -> bool {
        let Some(uri) = self.uri.clone() else {
            return false;
        };
        if let Some(last) = self.last_recovery_at {
            if last.elapsed() > Duration::from_secs(10) {
                self.stream_recovery_attempts = 0;
            }
        }
        if self.stream_recovery_attempts >= 2 {
            return false;
        }
        self.stream_recovery_attempts += 1;
        self.last_recovery_at = Some(Instant::now());

        let (status, snap_position, _) = self.snap_transport();
        let was_playing = status == PlaybackStatus::Playing;
        let position = self
            .playback_position()
            .filter(|p| p.is_finite() && *p >= 0.0)
            .unwrap_or(snap_position);

        log_line(&format!(
            "transient stream error (attempt {}): {reason}; recovering at {position:.2}s",
            self.stream_recovery_attempts
        ));

        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        self.fade_ramp = None;
        self.teardown();

        match self.build(&uri) {
            Ok(()) => {
                self.start_playback(position, was_playing);
                true
            }
            Err(err) => {
                log_line(&format!("stream recovery build failed: {err}"));
                false
            }
        }
    }

    fn fail(&mut self, message: &str) {
        self.awaiting_advance = None;
        self.awaiting_wrap_hits = 0;
        self.clear_preload();
        self.reset_fade();
        self.teardown();
        self.mutate(|snapshot| {
            snapshot.status = PlaybackStatus::Stopped;
            snapshot.buffering = false;
        });
        emit_error(&self.app, message);
        self.emit_state();
        self.mpris.set_status(PlaybackStatus::Stopped);
        self.update_discord();
    }

    fn update_discord(&mut self) {
        let snapshot = self.snap();
        if snapshot.status == PlaybackStatus::Playing {
            if let Some(track) = &snapshot.track {
                self.discord.set_presence(PresenceData {
                    title: track.title.clone(),
                    artist: track.artist.clone().unwrap_or_default(),
                    album: track.album.clone().unwrap_or_default(),
                    album_artist: track.album_artist.clone().unwrap_or_default(),
                    server: track
                        .server
                        .clone()
                        .unwrap_or_else(|| "Navidrome".to_string()),
                    format: track.format.clone().unwrap_or_default(),
                    bitrate: track.bit_rate,
                    cover_url: track
                        .cover_source_url
                        .clone()
                        .or_else(|| track.cover_url.clone()),
                    elapsed: snapshot.position.max(0.0) as u64,
                    duration: snapshot.duration.max(0.0) as u64,
                });
                return;
            }
        }
        self.discord.clear();
    }

    fn teardown(&mut self) {
        if let Some(pipeline) = self.pipeline.take() {
            let _ = pipeline.set_state(gst::State::Null);
        }
        self.volume_el = None;
        self.audio_sink_el = None;
        self.sink_volume_el = None;
        self.fade_el = None;
        self.rg_el = None;
        self.eq_preamp_el = None;
        self.eq_el = None;
        self.level_el = None;
        self.spectrum_el = None;
        self.eq_applied = None;
        self.last_gain = None;
        self.last_levels = None;
        self.spectrum_dirty = false;
        self.settle_until = None;
    }
}

/// Returns whether a GStreamer bus error represents a transient network or
/// Windows WASAPI2 audio-device/ring-buffer glitch that can be recovered by
/// rebuilding the pipeline at the current playback position.
fn is_transient_playback_error(detail: &str, debug: &str) -> bool {
    debug.contains("GstSoupHTTPSrc")
        || detail.contains("Internal data stream error")
        // Windows WASAPI2 transient device & ring-buffer I/O errors:
        // - AUDCLNT_E_DEVICE_INVALIDATED (0x88890004): endpoint changed/reset
        // - AUDCLNT_E_BUFFER_TOO_LARGE   (0x88890006): ring-buffer write stall
        // - AUDCLNT_E_SERVICE_NOT_RUNNING (0x88890010): audio service restart
        // - AUDCLNT_E_RESOURCES_INVALIDATED (0x88890026): session invalidated
        // - gst_wasapi2_rbuf_post_io_error: transient WASAPI2 ring-buffer write failure
        || debug.contains("AUDCLNT_E_DEVICE_INVALIDATED")
        || debug.contains("0x88890004")
        || debug.contains("AUDCLNT_E_BUFFER_TOO_LARGE")
        || debug.contains("0x88890006")
        || debug.contains("AUDCLNT_E_SERVICE_NOT_RUNNING")
        || debug.contains("0x88890010")
        || debug.contains("AUDCLNT_E_RESOURCES_INVALIDATED")
        || debug.contains("0x88890026")
        || debug.contains("gst_wasapi2_rbuf_post_io_error")
}

/// Locate the concrete audio sink (the element whose clock represents the
/// device). Wrapper bins such as `autoaudiosink` are only used as a fallback.
fn normalize_audio_device(device: Option<String>) -> Option<String> {
    device
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn device_stable_id(device: &gst::Device) -> String {
    if let Some(props) = device.properties() {
        for key in [
            "node.name",
            "device.id",
            "device.strid",
            "device.name",
            "api.alsa.path",
        ] {
            if let Ok(value) = props.get::<String>(key) {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    device.display_name().to_string()
}

fn device_is_default(device: &gst::Device) -> bool {
    device
        .properties()
        .and_then(|props| props.get::<bool>("is-default").ok())
        .unwrap_or(false)
}

/// Enumerate available audio output sinks via GStreamer's `DeviceMonitor`.
pub fn list_audio_devices() -> Vec<super::AudioDevice> {
    if gst::init().is_err() {
        return Vec::new();
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Sink"), None);
    if monitor.start().is_err() {
        return Vec::new();
    }
    let raw = monitor.devices();
    monitor.stop();

    let mut seen = std::collections::HashSet::new();
    let mut devices = Vec::new();
    for device in raw {
        let id = device_stable_id(&device);
        if !seen.insert(id.clone()) {
            continue;
        }
        let name = device.display_name().to_string();
        let is_default = device_is_default(&device);
        devices.push(super::AudioDevice {
            id,
            name,
            is_default,
        });
    }

    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    devices
}

fn create_audio_sink_for_device(device_id: &str) -> Option<gst::Element> {
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Sink"), None);
    if monitor.start().is_err() {
        return None;
    }
    let raw = monitor.devices();
    monitor.stop();

    let found = raw
        .iter()
        .find(|device| device_stable_id(device) == device_id)
        .or_else(|| {
            raw.iter()
                .find(|device| device.display_name().as_str() == device_id)
        })?;
    found.create_element(None).ok()
}

fn find_audio_sink(pipeline: &gst::Pipeline) -> Option<gst::Element> {
    let mut fallback = None;
    let mut iter = pipeline.iterate_recurse();
    loop {
        match iter.next() {
            Ok(Some(element)) => {
                let klass = element.metadata("klass").unwrap_or_default();
                if !(klass.contains("Sink") && klass.contains("Audio")) {
                    continue;
                }
                if !element.type_().is_a(gst::Bin::static_type()) {
                    return Some(element);
                }
                if fallback.is_none() {
                    fallback = Some(element);
                }
            }
            Ok(None) => return fallback,
            Err(gst::IteratorError::Resync) => iter.resync(),
            Err(gst::IteratorError::Error) => return fallback,
        }
    }
}

/// Locate the audio sink that exposes its own stream volume. On Linux this is
/// usually `pulsesink` (also when running on PipeWire); Windows sinks have no
/// such property, in which case the in-chain volume element stays in charge.
fn find_output_sink(pipeline: &gst::Pipeline) -> Option<gst::Element> {
    let mut iter = pipeline.iterate_recurse();
    loop {
        match iter.next() {
            Ok(Some(element)) => {
                let klass = element.metadata("klass").unwrap_or_default();
                if klass.contains("Sink")
                    && klass.contains("Audio")
                    && element.has_property("volume")
                {
                    return Some(element);
                }
            }
            Ok(None) => return None,
            Err(gst::IteratorError::Resync) => iter.resync(),
            Err(gst::IteratorError::Error) => return None,
        }
    }
}

fn read_level_array_into(structure: &gst::StructureRef, name: &str, out: &mut Vec<f64>) {
    out.clear();
    if let Ok(list) = structure.get::<gst::List>(name) {
        out.extend(list.iter().filter_map(|value| {
            value
                .get::<f64>()
                .ok()
                .or_else(|| value.get::<f32>().ok().map(f64::from))
        }));
        return;
    }
    if let Ok(array) = structure.get::<gst::Array>(name) {
        out.extend(array.iter().filter_map(|value| {
            value
                .get::<f64>()
                .ok()
                .or_else(|| value.get::<f32>().ok().map(f64::from))
        }));
        return;
    }
    if let Ok(array) = structure.get::<glib::ValueArray>(name) {
        out.extend(array.as_slice().iter().filter_map(|value| {
            value
                .get::<f64>()
                .ok()
                .or_else(|| value.get::<f32>().ok().map(f64::from))
        }));
    }
}

fn read_level_max(structure: &gst::StructureRef, name: &str) -> f64 {
    if let Ok(list) = structure.get::<gst::List>(name) {
        return list
            .iter()
            .filter_map(|value| {
                value
                    .get::<f64>()
                    .ok()
                    .or_else(|| value.get::<f32>().ok().map(f64::from))
            })
            .fold(f64::NEG_INFINITY, f64::max);
    }
    if let Ok(array) = structure.get::<gst::Array>(name) {
        return array
            .iter()
            .filter_map(|value| {
                value
                    .get::<f64>()
                    .ok()
                    .or_else(|| value.get::<f32>().ok().map(f64::from))
            })
            .fold(f64::NEG_INFINITY, f64::max);
    }
    if let Ok(array) = structure.get::<glib::ValueArray>(name) {
        return array
            .as_slice()
            .iter()
            .filter_map(|value| {
                value
                    .get::<f64>()
                    .ok()
                    .or_else(|| value.get::<f32>().ok().map(f64::from))
            })
            .fold(f64::NEG_INFINITY, f64::max);
    }
    f64::NEG_INFINITY
}

/// `level` reports peak as a power ratio (10·log10) and RMS as amplitude
/// (20·log10). Convert both to a 0..1 linear value for the visualizer.
fn db_to_amplitude(db: f64, power: bool) -> f64 {
    if !db.is_finite() {
        return 0.0;
    }
    let divisor = if power { 10.0 } else { 20.0 };
    10_f64.powf(db / divisor).clamp(0.0, 1.0)
}

/// Map a dB magnitude to a 0..1 visual value using a linear dB scale. A small
/// amount of headroom (+6 dB) keeps the bass bar from hard-clipping at 1.0 so
/// it still moves with the music's dynamics.
fn spectrum_band_value(db: f64) -> f64 {
    if !db.is_finite() {
        return 0.0;
    }
    let floor = SPECTRUM_FLOOR_DB;
    let headroom = 6.0;
    ((db - floor) / (headroom - floor)).clamp(0.0, 1.0)
}

#[derive(Clone, Copy)]
enum AnalyzerBin {
    Range {
        start: usize,
        end: usize,
        tilt: f64,
    },
    Interp {
        i0: usize,
        i1: usize,
        frac: f64,
        tilt: f64,
    },
}

struct SpectrumTable {
    output: [(usize, usize, f64); SPECTRUM_OUTPUT_BANDS],
    detailed: [(usize, usize, f64); SPECTRUM_DETAILED_BANDS],
    analyzer: [AnalyzerBin; SPECTRUM_ANALYZER_BANDS],
}

static SPECTRUM_TABLE_512: OnceLock<SpectrumTable> = OnceLock::new();

fn spectrum_table_512() -> &'static SpectrumTable {
    SPECTRUM_TABLE_512.get_or_init(|| build_spectrum_table(SPECTRUM_BANDS as usize))
}

fn build_spectrum_table(band_count: usize) -> SpectrumTable {
    const NYQUIST_HZ: f64 = 24_000.0;

    const BUCKET_EDGES_HZ: [f64; SPECTRUM_OUTPUT_BANDS + 1] =
        [0.0, 500.0, 1_500.0, 4_000.0, 9_000.0, 16_000.0];
    let mut boundaries = [0usize; SPECTRUM_OUTPUT_BANDS + 1];
    for i in 1..=SPECTRUM_OUTPUT_BANDS {
        let fraction = BUCKET_EDGES_HZ[i] / NYQUIST_HZ;
        let index = (fraction * band_count as f64).round() as usize;
        boundaries[i] = index.clamp(
            boundaries[i - 1] + 1,
            band_count - (SPECTRUM_OUTPUT_BANDS - i),
        );
    }
    let output_last = (SPECTRUM_OUTPUT_BANDS - 1) as f64;
    let mut output = [(0usize, 0usize, 0.0f64); SPECTRUM_OUTPUT_BANDS];
    for (i, slot) in output.iter_mut().enumerate() {
        let start = boundaries[i];
        let end = boundaries[i + 1].min(band_count).max(start);
        let tilt = (i as f64 / output_last).powf(1.2);
        *slot = (start, end, tilt);
    }

    const DET_MIN_HZ: f64 = 45.0;
    const DET_MAX_HZ: f64 = 16_000.0;
    let det_ratio = DET_MAX_HZ / DET_MIN_HZ;
    let det_last = (SPECTRUM_DETAILED_BANDS - 1) as f64;
    let mut detailed = [(0usize, 0usize, 0.0f64); SPECTRUM_DETAILED_BANDS];
    let mut prev_end = 0usize;
    for (i, slot) in detailed.iter_mut().enumerate() {
        let hi_hz = DET_MIN_HZ * det_ratio.powf((i + 1) as f64 / SPECTRUM_DETAILED_BANDS as f64);
        let raw_end = ((hi_hz / NYQUIST_HZ) * band_count as f64).round() as usize;
        let end = raw_end.clamp(prev_end + 1, band_count);
        let start = prev_end.min(end.saturating_sub(1));
        prev_end = end.min(band_count.saturating_sub(1));
        let tilt = (i as f64 / det_last).powf(1.2);
        *slot = (start, end, tilt);
    }

    const ANA_MIN_HZ: f64 = 20.0;
    const ANA_MAX_HZ: f64 = 20_000.0;
    let ana_ratio = ANA_MAX_HZ / ANA_MIN_HZ;
    let ana_last = (SPECTRUM_ANALYZER_BANDS - 1) as f64;
    let mut analyzer = [AnalyzerBin::Range {
        start: 0,
        end: 1,
        tilt: 0.0,
    }; SPECTRUM_ANALYZER_BANDS];
    for (i, slot) in analyzer.iter_mut().enumerate() {
        let f_lo = ANA_MIN_HZ * ana_ratio.powf(i as f64 / SPECTRUM_ANALYZER_BANDS as f64);
        let f_hi = ANA_MIN_HZ * ana_ratio.powf((i + 1) as f64 / SPECTRUM_ANALYZER_BANDS as f64);
        let f_center = (f_lo * f_hi).sqrt();
        let bin_f = (f_center / NYQUIST_HZ) * (band_count - 1) as f64;
        let lo_idx = (f_lo / NYQUIST_HZ * band_count as f64).floor() as usize;
        let hi_idx = (f_hi / NYQUIST_HZ * band_count as f64).ceil() as usize;
        let tilt = (i as f64 / ana_last).powf(1.1);
        *slot = if hi_idx > lo_idx + 1 {
            let start = lo_idx.min(band_count - 1);
            let end = hi_idx.clamp(start + 1, band_count);
            AnalyzerBin::Range { start, end, tilt }
        } else {
            let i0 = (bin_f.floor() as usize).min(band_count - 1);
            let i1 = (i0 + 1).min(band_count - 1);
            let frac = bin_f - i0 as f64;
            AnalyzerBin::Interp { i0, i1, frac, tilt }
        };
    }

    SpectrumTable {
        output,
        detailed,
        analyzer,
    }
}

fn aggregate_spectrum_from_powers(powers: &[f64], boost_db: f64) -> [f32; SPECTRUM_OUTPUT_BANDS] {
    if powers.len() < SPECTRUM_OUTPUT_BANDS {
        return [0.0; SPECTRUM_OUTPUT_BANDS];
    }

    let mut out = [0.0_f32; SPECTRUM_OUTPUT_BANDS];
    if powers.len() == SPECTRUM_BANDS as usize {
        let table = &spectrum_table_512().output;
        for (slot, &(start, end, tilt)) in out.iter_mut().zip(table.iter()) {
            let slice = &powers[start..end];
            if slice.is_empty() {
                continue;
            }
            let power = slice.iter().sum::<f64>() / slice.len() as f64;
            let avg_db = 10.0 * power.log10();
            *slot = spectrum_band_value(avg_db + boost_db * tilt) as f32;
        }
        return out;
    }

    let band_count = powers.len();
    const BUCKET_EDGES_HZ: [f64; SPECTRUM_OUTPUT_BANDS + 1] =
        [0.0, 500.0, 1_500.0, 4_000.0, 9_000.0, 16_000.0];
    const NYQUIST_HZ: f64 = 24_000.0;

    let mut boundaries = [0usize; SPECTRUM_OUTPUT_BANDS + 1];
    for i in 1..=SPECTRUM_OUTPUT_BANDS {
        let fraction = BUCKET_EDGES_HZ[i] / NYQUIST_HZ;
        let index = (fraction * band_count as f64).round() as usize;
        boundaries[i] = index.clamp(
            boundaries[i - 1] + 1,
            band_count - (SPECTRUM_OUTPUT_BANDS - i),
        );
    }

    let last = (SPECTRUM_OUTPUT_BANDS - 1) as f64;
    for (i, bucket) in out.iter_mut().enumerate() {
        let start = boundaries[i];
        let end = boundaries[i + 1].min(band_count).max(start);
        let slice = &powers[start..end];
        if slice.is_empty() {
            continue;
        }
        let power = slice.iter().sum::<f64>() / slice.len() as f64;
        let avg_db = 10.0 * power.log10();
        let tilt = (i as f64 / last).powf(1.2);
        *bucket = spectrum_band_value(avg_db + boost_db * tilt) as f32;
    }

    out
}

#[cfg(test)]
fn aggregate_spectrum(magnitudes: &[f64], boost_db: f64) -> [f32; SPECTRUM_OUTPUT_BANDS] {
    let powers: Vec<f64> = magnitudes
        .iter()
        .map(|&db| 10_f64.powf(db / 10.0))
        .collect();
    aggregate_spectrum_from_powers(&powers, boost_db)
}

fn aggregate_detailed_spectrum_from_powers(
    powers: &[f64],
    boost_db: f64,
) -> [f32; SPECTRUM_DETAILED_BANDS] {
    if powers.len() < SPECTRUM_DETAILED_BANDS {
        return [0.0; SPECTRUM_DETAILED_BANDS];
    }

    let mut out = [0.0_f32; SPECTRUM_DETAILED_BANDS];
    if powers.len() == SPECTRUM_BANDS as usize {
        let table = &spectrum_table_512().detailed;
        for (slot, &(start, end, tilt)) in out.iter_mut().zip(table.iter()) {
            let slice = &powers[start..end];
            if slice.is_empty() {
                continue;
            }
            let power = slice.iter().sum::<f64>() / slice.len() as f64;
            let avg_db = 10.0 * power.log10();
            *slot = spectrum_band_value(avg_db + boost_db * tilt) as f32;
        }
        return out;
    }

    let band_count = powers.len();
    const MIN_HZ: f64 = 45.0;
    const MAX_HZ: f64 = 16_000.0;
    const NYQUIST_HZ: f64 = 24_000.0;
    let ratio = MAX_HZ / MIN_HZ;
    let last = (SPECTRUM_DETAILED_BANDS - 1) as f64;

    let mut prev_end = 0usize;
    for (i, slot) in out.iter_mut().enumerate() {
        let hi_hz = MIN_HZ * ratio.powf((i + 1) as f64 / SPECTRUM_DETAILED_BANDS as f64);
        let raw_end = ((hi_hz / NYQUIST_HZ) * band_count as f64).round() as usize;
        let end = raw_end.clamp(prev_end + 1, band_count);
        let start = prev_end.min(end.saturating_sub(1));
        prev_end = end.min(band_count.saturating_sub(1));

        let slice = &powers[start..end];
        if slice.is_empty() {
            continue;
        }
        let power = slice.iter().sum::<f64>() / slice.len() as f64;
        let avg_db = 10.0 * power.log10();
        let tilt = (i as f64 / last).powf(1.2);
        *slot = spectrum_band_value(avg_db + boost_db * tilt) as f32;
    }

    out
}

fn aggregate_analyzer_spectrum_into(
    magnitudes: &[f64],
    powers: &[f64],
    boost_db: f64,
    out: &mut Vec<f32>,
) {
    out.resize(SPECTRUM_ANALYZER_BANDS, 0.0);
    if magnitudes.is_empty() || powers.len() != magnitudes.len() {
        out.fill(0.0);
        return;
    }

    let scaled_boost = boost_db * 0.75;
    if magnitudes.len() == SPECTRUM_BANDS as usize {
        let table = &spectrum_table_512().analyzer;
        for (slot, bin) in out.iter_mut().zip(table.iter()) {
            let (db, tilt) = match *bin {
                AnalyzerBin::Range { start, end, tilt } => {
                    let slice = &powers[start..end];
                    let power = slice.iter().sum::<f64>() / slice.len() as f64;
                    (10.0 * power.log10(), tilt)
                }
                AnalyzerBin::Interp { i0, i1, frac, tilt } => {
                    (magnitudes[i0] * (1.0 - frac) + magnitudes[i1] * frac, tilt)
                }
            };
            *slot = spectrum_band_value(db + scaled_boost * tilt) as f32;
        }
        return;
    }

    let band_count = magnitudes.len();
    const MIN_HZ: f64 = 20.0;
    const MAX_HZ: f64 = 20_000.0;
    const NYQUIST_HZ: f64 = 24_000.0;
    let ratio = MAX_HZ / MIN_HZ;
    let last = (SPECTRUM_ANALYZER_BANDS - 1) as f64;

    for (i, slot) in out.iter_mut().enumerate() {
        let f_lo = MIN_HZ * ratio.powf(i as f64 / SPECTRUM_ANALYZER_BANDS as f64);
        let f_hi = MIN_HZ * ratio.powf((i + 1) as f64 / SPECTRUM_ANALYZER_BANDS as f64);
        let f_center = (f_lo * f_hi).sqrt();

        let bin_f = (f_center / NYQUIST_HZ) * (band_count - 1) as f64;
        let lo_idx = (f_lo / NYQUIST_HZ * band_count as f64).floor() as usize;
        let hi_idx = (f_hi / NYQUIST_HZ * band_count as f64).ceil() as usize;

        let db = if hi_idx > lo_idx + 1 {
            let start = lo_idx.min(band_count - 1);
            let end = hi_idx.clamp(start + 1, band_count);
            let slice = &powers[start..end];
            let power = slice.iter().sum::<f64>() / slice.len() as f64;
            10.0 * power.log10()
        } else {
            let i0 = (bin_f.floor() as usize).min(band_count - 1);
            let i1 = (i0 + 1).min(band_count - 1);
            let frac = bin_f - i0 as f64;
            magnitudes[i0] * (1.0 - frac) + magnitudes[i1] * frac
        };

        let tilt = (i as f64 / last).powf(1.1);
        *slot = spectrum_band_value(db + scaled_boost * tilt) as f32;
    }
}

const EQ_MAX_BANDS: usize = 24;

#[derive(Clone, Copy, PartialEq)]
struct AppliedEqBand {
    freq: f64,
    bandwidth: f64,
    gain: f64,
    filter_type: EqFilterType,
}

impl Default for AppliedEqBand {
    fn default() -> Self {
        Self {
            freq: 1000.0,
            bandwidth: 700.0,
            gain: 0.0,
            filter_type: EqFilterType::Peak,
        }
    }
}

#[derive(Clone)]
struct AppliedEqState {
    preamp_gain: f64,
    bands: [AppliedEqBand; EQ_MAX_BANDS],
}

fn eq_preamp_to_gain(db: f64) -> f64 {
    let clamped = if db.is_finite() {
        db.clamp(-24.0, 12.0)
    } else {
        0.0
    };
    10.0_f64.powf(clamped / 20.0)
}

fn apply_eq_config(
    preamp_el: &gst::Element,
    eq: &gst::Element,
    config: &EqConfig,
    audio_device: Option<&str>,
    previous: Option<&AppliedEqState>,
) -> AppliedEqState {
    let active_profile = if config.enabled {
        config.resolve_profile(audio_device)
    } else {
        None
    };

    let preamp_gain = active_profile
        .map(|profile| eq_preamp_to_gain(profile.preamp))
        .unwrap_or(1.0);
    if previous.is_none_or(|prev| (prev.preamp_gain - preamp_gain).abs() > 1e-6) {
        preamp_el.set_property("volume", preamp_gain);
    }

    let mut next_bands = [AppliedEqBand::default(); EQ_MAX_BANDS];
    let active_bands = active_profile.map(|p| p.bands.as_slice()).unwrap_or(&[]);

    let proxy = eq.dynamic_cast_ref::<gst::ChildProxy>();
    for (idx, next_slot) in next_bands.iter_mut().enumerate() {
        let target = if let Some(band) = active_bands.get(idx) {
            let freq = if band.freq.is_finite() {
                band.freq.clamp(20.0, 20_000.0)
            } else {
                1000.0
            };
            let q = if band.q.is_finite() {
                band.q.clamp(0.1, 18.0)
            } else {
                1.41
            };
            let gain = if band.enabled && band.gain.is_finite() {
                band.gain.clamp(-24.0, 12.0)
            } else {
                0.0
            };
            let bandwidth = (freq / q).clamp(1.0, 20_000.0);
            AppliedEqBand {
                freq,
                bandwidth,
                gain,
                filter_type: band.filter_type,
            }
        } else if let Some(prev) = previous {
            AppliedEqBand {
                gain: 0.0,
                ..prev.bands[idx]
            }
        } else {
            AppliedEqBand::default()
        };

        *next_slot = target;

        let Some(proxy) = proxy else {
            continue;
        };
        let prev_band = previous.map(|p| p.bands[idx]);
        if prev_band == Some(target) {
            continue;
        }
        let Some(child) = proxy.child_by_index(idx as u32) else {
            continue;
        };
        if prev_band.is_none_or(|p| (p.freq - target.freq).abs() > 1e-3) {
            child.set_property("freq", target.freq);
        }
        if prev_band.is_none_or(|p| (p.bandwidth - target.bandwidth).abs() > 1e-3) {
            child.set_property("bandwidth", target.bandwidth);
        }
        if prev_band.is_none_or(|p| (p.gain - target.gain).abs() > 1e-3) {
            child.set_property("gain", target.gain);
        }
        if prev_band.is_none_or(|p| p.filter_type != target.filter_type) {
            child.set_property_from_str("type", target.filter_type.gst_nick());
        }
    }

    AppliedEqState {
        preamp_gain,
        bands: next_bands,
    }
}

/// Dynamic range of the perceptual volume curve in decibels.
/// `volume = 1.0` maps to `0.0 dB` (unity gain), `volume = 0.0` maps to silence (`0.0`).
const VOLUME_MIN_DB: f64 = -60.0;

/// Map a normalized slider position (`0.0..=1.0`) to linear PCM amplitude using
/// a perceptual dB scale (`-60 dB` to `0 dB`).
pub(crate) fn volume_to_linear_gain(volume: f64) -> f64 {
    if !volume.is_finite() || volume <= 0.0 {
        return 0.0;
    }
    if volume >= 1.0 {
        return 1.0;
    }
    let db = (volume - 1.0) * -VOLUME_MIN_DB;
    10.0_f64.powf(db / 20.0)
}

fn needs_time_stretch(rate: f64) -> bool {
    (rate - NORMAL_PLAYBACK_RATE).abs() >= PLAYBACK_RATE_EPSILON
}

fn gapless_allowed(mode: TransitionMode, rate: f64) -> bool {
    mode == TransitionMode::Gapless && !needs_time_stretch(rate)
}

fn effective_replaygain_mode(mode: ReplayGainMode, auto_album: bool) -> ReplayGainMode {
    match mode {
        ReplayGainMode::Off => ReplayGainMode::Off,
        ReplayGainMode::Track => ReplayGainMode::Track,
        ReplayGainMode::Album => ReplayGainMode::Album,
        ReplayGainMode::Auto => {
            if auto_album {
                ReplayGainMode::Album
            } else {
                ReplayGainMode::Track
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Minimal 8 kHz mono 16-bit PCM WAV so the test does not need an encoder.
    fn write_silence_wav(path: &std::path::Path, seconds: u32) {
        let rate = 8000u32;
        let data_len = rate * seconds * 2;
        let mut file = std::fs::File::create(path).expect("create wav");
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + data_len).to_le_bytes()).unwrap();
        file.write_all(b"WAVEfmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&rate.to_le_bytes()).unwrap();
        file.write_all(&(rate * 2).to_le_bytes()).unwrap();
        file.write_all(&2u16.to_le_bytes()).unwrap();
        file.write_all(&16u16.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&data_len.to_le_bytes()).unwrap();
        file.write_all(&vec![0u8; data_len as usize]).unwrap();
    }

    #[test]
    fn time_stretch_is_only_used_off_normal_rate() {
        assert!(!needs_time_stretch(NORMAL_PLAYBACK_RATE));
        assert!(!needs_time_stretch(
            NORMAL_PLAYBACK_RATE + PLAYBACK_RATE_EPSILON / 2.0
        ));
        assert!(needs_time_stretch(0.75));
        assert!(needs_time_stretch(1.25));
    }

    #[test]
    fn gapless_mode_is_disabled_while_time_stretch_is_active() {
        assert!(gapless_allowed(
            TransitionMode::Gapless,
            NORMAL_PLAYBACK_RATE
        ));
        assert!(!gapless_allowed(TransitionMode::Gapless, 0.75));
        assert!(!gapless_allowed(TransitionMode::Fade, NORMAL_PLAYBACK_RATE));
    }

    /// Needs a working audio device. Run with `cargo test engine::tests -- --ignored`.
    #[test]
    #[ignore]
    fn finds_sink_stream_volume() {
        let _ = gst::init();
        let path = std::env::temp_dir().join("hush-sink-volume-test.wav");
        write_silence_wav(&path, 1);

        let pipeline = gst::Pipeline::new();
        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", format!("file://{}", path.display()))
            .build()
            .expect("playbin");
        pipeline.add(&playbin).unwrap();
        let _ = pipeline.set_state(gst::State::Paused);
        let _ = pipeline.state(gst::ClockTime::from_seconds(5));

        let sink = find_output_sink(&pipeline);
        let _ = pipeline.set_state(gst::State::Null);
        let _ = std::fs::remove_file(&path);

        let sink = sink.expect("audio sink with a stream volume");
        assert!(sink.has_property("volume"));
        assert!(sink.has_property("mute"));
        assert!(sink.metadata("klass").unwrap_or_default().contains("Audio"));
        sink.set_property("volume", 0.42);
        assert!((sink.property::<f64>("volume") - 0.42).abs() < 0.05);
        sink.set_property("mute", true);
    }

    /// The waveform probe puts an un-synced fakesink in the audio chain, which
    /// makes the pipeline position query lead the audible position. Position
    /// must therefore come from the real sink. Needs an audio device; run with
    /// `cargo test engine::tests -- --ignored`.
    #[test]
    #[ignore]
    fn sink_position_does_not_lead_audio() {
        let _ = gst::init();
        let path = std::env::temp_dir().join("hush-position-test.wav");
        write_silence_wav(&path, 20);

        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", format!("file://{}", path.display()))
            .build()
            .expect("playbin");
        let video_sink = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .property("async", false)
            .build()
            .expect("video sink");
        playbin.set_property("video-sink", &video_sink);

        // Replicate hush's audio filter: tee with a playthrough probe branch.
        let chain = gst::Bin::new();
        let tee = gst::ElementFactory::make("tee").build().unwrap();
        let volume = gst::ElementFactory::make("volume").build().unwrap();
        let convert = gst::ElementFactory::make("audioconvert").build().unwrap();
        let resample = gst::ElementFactory::make("audioresample").build().unwrap();
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("channels", 1i32)
            .field("rate", 4000i32)
            .build();
        let filter = gst::ElementFactory::make("capsfilter")
            .property("caps", caps)
            .build()
            .unwrap();
        let probe_sink = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .property("async", false)
            .build()
            .unwrap();
        for element in [&tee, &volume, &convert, &resample, &filter, &probe_sink] {
            chain.add(element).unwrap();
        }
        gst::Element::link_many([&convert, &resample, &filter, &probe_sink]).unwrap();
        let main_pad = tee.request_pad_simple("src_%u").unwrap();
        main_pad.link(&volume.static_pad("sink").unwrap()).unwrap();
        let probe_pad = tee.request_pad_simple("src_%u").unwrap();
        probe_pad
            .link(&convert.static_pad("sink").unwrap())
            .unwrap();
        let sink_ghost = gst::GhostPad::with_target(&tee.static_pad("sink").unwrap()).unwrap();
        let src_ghost = gst::GhostPad::with_target(&volume.static_pad("src").unwrap()).unwrap();
        chain.add_pad(&sink_ghost).unwrap();
        chain.add_pad(&src_ghost).unwrap();
        playbin.set_property("audio-filter", &chain);

        let pipeline = gst::Pipeline::new();
        pipeline.add(&playbin).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(2_500));

        let pipeline_position = pipeline
            .query_position::<gst::ClockTime>()
            .map(|value| value.seconds_f64())
            .unwrap_or(0.0);
        let sink = find_audio_sink(&pipeline).expect("concrete audio sink");
        let sink_position = sink
            .query_position::<gst::ClockTime>()
            .map(|value| value.seconds_f64())
            .unwrap_or(0.0);

        let _ = pipeline.set_state(gst::State::Null);
        let _ = std::fs::remove_file(&path);

        assert!(sink_position > 0.0);
        assert!(
            pipeline_position - sink_position > 0.2,
            "expected the pipeline query to lead the sink: pipeline={pipeline_position:.2} sink={sink_position:.2}"
        );
    }

    #[test]
    fn aggregate_spectrum_empty() {
        let out = aggregate_spectrum(&[], 0.0);
        assert_eq!(out, [0.0; SPECTRUM_OUTPUT_BANDS]);
    }

    #[test]
    fn aggregate_spectrum_spreads_energy() {
        // 96 bands (the real band count): put a strong signal in the lowest
        // bands and silence in the rest.
        let mut input = [-80.0_f64; 96];
        input[0] = -6.0;
        input[1] = -6.0;
        let out = aggregate_spectrum(&input, 0.0);

        assert!(out[0] > 0.7, "first bucket should be loud: {}", out[0]);
        assert!(
            out.iter().all(|v| *v >= 0.0 && *v <= 1.0),
            "all buckets must be normalized 0..1"
        );
        assert!(
            out[4] < out[0],
            "high-frequency bucket should be quieter than bass: {} vs {}",
            out[4],
            out[0]
        );
    }

    #[test]
    fn aggregate_spectrum_full_scale() {
        let input = [0.0_f64; 96];
        let out = aggregate_spectrum(&input, 0.0);
        // +6 dB of headroom means 0 dB input maps to ~0.91, not 1.0.
        assert!(out.iter().all(|v| *v >= 0.85), "full-scale -> near the top");
        assert!(out.iter().all(|v| *v <= 1.0), "values stay clamped to 1.0");
    }

    #[test]
    fn aggregate_spectrum_headroom_unpins_bass() {
        // A loud bass bucket should no longer be clamped to exactly 1.0.
        let input = [0.0_f64; 96];
        let out = aggregate_spectrum(&input, 0.0);
        assert!(out[0] < 1.0, "bass should have headroom: {}", out[0]);
        assert!(
            out[0] > 0.85,
            "bass should still be near the top: {}",
            out[0]
        );
    }

    #[test]
    fn aggregate_spectrum_boost_lifts_highs() {
        let mut input = [-80.0_f64; 96];
        for band in &mut input[40..60] {
            *band = -40.0;
        }
        let unboosted = aggregate_spectrum(&input, 0.0);
        let boosted = aggregate_spectrum(&input, 24.0);
        assert!(
            boosted[4] > unboosted[4],
            "high boost should raise the last bucket"
        );
    }

    #[test]
    fn aggregate_spectrum_quiet_highs_are_visible_with_boost() {
        // A quiet -50 dB signal across the top bucket is barely audible, but
        // with the default 24 dB boost it should produce a clearly visible bar.
        let mut input = [-80.0_f64; 96];
        for band in &mut input[40..60] {
            *band = -50.0;
        }
        let out = aggregate_spectrum(&input, 24.0);
        assert!(
            out[4] > 0.3,
            "default boost should make quiet highs visible: {}",
            out[4]
        );
    }

    #[test]
    fn aggregate_spectrum_high_tone_lands_in_top_bar() {
        // ~10 kHz is band 40 at 48 kHz. It should drive the last bar, not the
        // first, and the upper bands above ~16 kHz must not dilute it.
        let mut input = [-80.0_f64; 96];
        input[40] = -10.0;
        let out = aggregate_spectrum(&input, 24.0);
        assert!(out[4] > 0.5, "10 kHz should light the top bar: {}", out[4]);
        assert!(
            out[0] < 0.05,
            "10 kHz should not move the bass bar: {}",
            out[0]
        );
    }

    #[test]
    fn volume_curve_maps_endpoints_and_midpoint_perceptually() {
        assert_eq!(volume_to_linear_gain(0.0), 0.0);
        assert_eq!(volume_to_linear_gain(-0.5), 0.0);
        assert_eq!(volume_to_linear_gain(f64::NAN), 0.0);
        assert_eq!(volume_to_linear_gain(1.0), 1.0);
        assert_eq!(volume_to_linear_gain(1.5), 1.0);

        // 50% on a -60 dB..0 dB scale is -30 dB => 10^(-1.5) ≈ 0.03162
        let mid = volume_to_linear_gain(0.5);
        assert!((mid - 10.0_f64.powf(-1.5)).abs() < 1e-6, "mid={mid}");

        // 80% is -12 dB => 10^(-0.6) ≈ 0.25119
        let eighty = volume_to_linear_gain(0.8);
        assert!(
            (eighty - 10.0_f64.powf(-0.6)).abs() < 1e-6,
            "eighty={eighty}"
        );
    }

    #[test]
    fn effective_replaygain_resolves_auto_mode() {
        assert_eq!(
            effective_replaygain_mode(ReplayGainMode::Off, true),
            ReplayGainMode::Off
        );
        assert_eq!(
            effective_replaygain_mode(ReplayGainMode::Track, true),
            ReplayGainMode::Track
        );
        assert_eq!(
            effective_replaygain_mode(ReplayGainMode::Album, false),
            ReplayGainMode::Album
        );
        assert_eq!(
            effective_replaygain_mode(ReplayGainMode::Auto, true),
            ReplayGainMode::Album
        );
        assert_eq!(
            effective_replaygain_mode(ReplayGainMode::Auto, false),
            ReplayGainMode::Track
        );
    }

    #[test]
    fn transient_playback_error_detects_wasapi2_and_stream_glitches() {
        assert!(is_transient_playback_error(
            "Failed to write to device",
            "../sys/wasapi2/gstwasapi2rbuf.cpp(1579): gst_wasapi2_rbuf_post_io_error (): /GstPipeline:pipeline3/GstPlayBin:playbin3/GstPlaySink:playsink/GstBin:abin/GstWasapi2Sink:wasapi2sink3:\nAUDCLNT_E_BUFFER_TOO_LARGE, hr: 0x88890006"
        ));
        assert!(is_transient_playback_error(
            "Failed to write to device",
            "AUDCLNT_E_DEVICE_INVALIDATED, hr: 0x88890004"
        ));
        assert!(is_transient_playback_error(
            "Failed to write to device",
            "AUDCLNT_E_SERVICE_NOT_RUNNING, hr: 0x88890010"
        ));
        assert!(is_transient_playback_error(
            "Failed to write to device",
            "AUDCLNT_E_RESOURCES_INVALIDATED, hr: 0x88890026"
        ));
        assert!(is_transient_playback_error(
            "Internal data stream error.",
            ""
        ));
        assert!(is_transient_playback_error(
            "Could not open resource",
            "GstSoupHTTPSrc: connection reset"
        ));
        assert!(!is_transient_playback_error(
            "Your GStreamer installation is missing a plug-in.",
            "gstdecodebin2.c: missing decoder"
        ));
    }
}
