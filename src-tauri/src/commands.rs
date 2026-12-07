use futures_util::StreamExt;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::config::{PublicSettings, RepeatMode, Settings, SettingsUpdate};
use crate::discord::DiscordConfig;
use crate::embeddings::{BatchEmbedItem, EmbeddingStatus};
use crate::error::{HushError, Result};
use crate::offline::{OfflineInfo, OfflineTrack};
use crate::player::{Command, PlayerSnapshot, TrackInfo};
use crate::recommend::{CatalogStatus, ForYouResponse, SessionContext};
use crate::server::types::*;
use crate::server::{self, AlbumSort, MusicServer};
use crate::AppState;

fn build_server(state: &AppState) -> Result<std::sync::Arc<dyn MusicServer>> {
    server::build(&state.config.get(), state.http.clone())
}

fn has_synced(lyrics: &Lyrics) -> bool {
    lyrics
        .synced
        .as_ref()
        .map(|lines| !lines.is_empty())
        .unwrap_or(false)
}

fn has_word_synced(lyrics: &Lyrics) -> bool {
    lyrics
        .synced
        .as_ref()
        .map(|lines| {
            lines
                .iter()
                .any(|line| line.syllables.as_ref().is_some_and(|s| !s.is_empty()))
        })
        .unwrap_or(false)
}

fn has_content(lyrics: &Lyrics) -> bool {
    has_synced(lyrics)
        || lyrics
            .plain
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
}

async fn server_lyrics(state: &AppState, id: &str) -> Result<Lyrics> {
    let mut lyrics = build_server(state)?.lyrics(id).await?;
    if !has_content(&lyrics) {
        lyrics.source = LyricsSource::None;
    }
    Ok(lyrics)
}

async fn lrclib_lyrics(
    state: &AppState,
    id: &str,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lrclib.lyrics(id, meta).await
}

async fn lyricsplus_lyrics(
    state: &AppState,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lyricsplus.fetch(meta).await
}

async fn lrcred_lyrics(
    state: &AppState,
    meta: Option<&crate::lrclib::LyricsMeta>,
) -> Option<Lyrics> {
    let meta = meta?;
    state.lrcred.fetch(meta).await
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> PublicSettings {
    PublicSettings::from_settings(&state.config.get())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: SettingsUpdate,
) -> Result<PublicSettings> {
    let config = state.config.clone();
    let session_store = state.session_store.clone();
    let catalog = state.catalog.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || -> Result<Settings> {
        let previous = config.get();
        let next = settings.into_settings(previous.clone());
        let saved = config.set(next)?;
        // A different server or user makes the saved queue and catalog cache meaningless.
        if previous.server_url != saved.server_url || previous.username != saved.username {
            let _ = session_store.clear();
            let _ = catalog.clear();
        }
        Ok(saved)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))??;
    state.player.send(Command::SetReplayGain(saved.replaygain));
    state
        .player
        .send(Command::SetPreamp(saved.replaygain_preamp));
    state.player.send(Command::SetTransition(
        saved.transition_mode,
        saved.fade_seconds as f64,
    ));
    state
        .player
        .send(Command::SetAudioDevice(saved.audio_device.clone()));
    state.player.send(Command::SetEq(saved.eq.clone()));
    state.discord.configure(DiscordConfig::from(&saved));
    state.session.refresh_config();
    Ok(PublicSettings::from_settings(&saved))
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    settings: SettingsUpdate,
) -> Result<ServerInfo> {
    let merged = settings.into_settings(state.config.get());
    let http = state.http.clone();
    let client = server::build(&merged, http)?;
    let mut info = client.ping().await?;
    info.name = Some(merged.display_server_name());
    Ok(info)
}

// ---------------------------------------------------------------------------
// Library browsing
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_artists(state: State<'_, AppState>) -> Result<Vec<Artist>> {
    build_server(&state)?.artists().await
}

#[tauri::command]
pub async fn get_artists_page(
    state: State<'_, AppState>,
    query: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Artist>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    build_server(&state)?
        .artists_page(
            query,
            size.unwrap_or(100).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn get_albums(
    state: State<'_, AppState>,
    sort: Option<String>,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    let sort = AlbumSort::parse(sort.as_deref().unwrap_or("newest"));
    build_server(&state)?
        .album_list(sort, size.unwrap_or(100), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn get_album(state: State<'_, AppState>, id: String) -> Result<AlbumDetail> {
    build_server(&state)?.album(&id).await
}

#[tauri::command]
pub async fn get_artist(state: State<'_, AppState>, id: String) -> Result<ArtistDetail> {
    build_server(&state)?.artist(&id).await
}

#[tauri::command]
pub async fn get_song(state: State<'_, AppState>, id: String) -> Result<Song> {
    build_server(&state)?.song(&id).await
}

#[tauri::command]
pub async fn get_playlists(state: State<'_, AppState>) -> Result<Vec<Playlist>> {
    build_server(&state)?.playlists().await
}

#[tauri::command]
pub async fn get_playlist(state: State<'_, AppState>, id: String) -> Result<PlaylistDetail> {
    build_server(&state)?.playlist(&id).await
}

#[tauri::command]
pub async fn search(state: State<'_, AppState>, query: String) -> Result<SearchResults> {
    if query.trim().is_empty() {
        return Ok(SearchResults::default());
    }
    build_server(&state)?.search(query.trim()).await
}

#[tauri::command]
pub async fn get_songs(
    state: State<'_, AppState>,
    query: Option<String>,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .songs_page(
            &query.unwrap_or_default(),
            size.unwrap_or(200).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn search_albums(
    state: State<'_, AppState>,
    query: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    build_server(&state)?
        .albums_page(
            &query,
            size.unwrap_or(120).clamp(1, 500),
            offset.unwrap_or(0),
        )
        .await
}

#[tauri::command]
pub async fn get_starred(state: State<'_, AppState>) -> Result<SearchResults> {
    build_server(&state)?.starred().await
}

#[tauri::command]
pub async fn get_random_songs(state: State<'_, AppState>, size: Option<u32>) -> Result<Vec<Song>> {
    build_server(&state)?.random_songs(size.unwrap_or(50)).await
}

#[tauri::command]
pub async fn get_similar_songs(
    state: State<'_, AppState>,
    id: String,
    count: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .similar_songs(&id, count.unwrap_or(30).clamp(1, 100))
        .await
}

#[tauri::command]
pub async fn get_lyrics(
    state: State<'_, AppState>,
    id: String,
    meta: Option<crate::lrclib::LyricsMeta>,
    provider: Option<LyricsProvider>,
) -> Result<Lyrics> {
    let provider = provider.unwrap_or_default();

    // hush's editable local layer wins in automatic mode. Explicitly choosing
    // a provider lets the fullscreen switcher compare providers instead.
    if provider == LyricsProvider::Auto || provider == LyricsProvider::Local {
        if let Some(ttml) = state.lyrics.get_ttml(&id) {
            return Ok(ttml);
        }
        if let Some(local) = state.lyrics.get(&id) {
            let has_synced = local
                .synced
                .as_ref()
                .map(|lines| !lines.is_empty())
                .unwrap_or(false);
            let parsed = crate::lyrics::ParsedLrc {
                lines: local.lines,
                meta: local.meta,
                plain: local.plain,
                synced: local.synced,
                has_synced,
            };
            return Ok(crate::lyrics::to_lyrics(
                &parsed,
                crate::server::types::LyricsSource::Local,
            ));
        }
        if provider == LyricsProvider::Local {
            return Ok(Lyrics::default());
        }
    }

    match provider {
        LyricsProvider::Local => Ok(Lyrics::default()),
        LyricsProvider::LyricsPlus => {
            if state.lyrics.is_rejected(&id, LyricsSource::LyricsPlus) {
                return Ok(Lyrics::default());
            }
            Ok(lyricsplus_lyrics(&state, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::LrcRed => {
            if state.lyrics.is_rejected(&id, LyricsSource::LrcRed) {
                return Ok(Lyrics::default());
            }
            Ok(lrcred_lyrics(&state, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::Server => {
            if state.lyrics.is_rejected(&id, LyricsSource::Server) {
                return Ok(Lyrics::default());
            }
            server_lyrics(&state, &id).await
        }
        LyricsProvider::Lrclib => {
            if state.lyrics.is_rejected(&id, LyricsSource::Lrclib) {
                return Ok(Lyrics::default());
            }
            Ok(lrclib_lyrics(&state, &id, meta.as_ref())
                .await
                .unwrap_or_default())
        }
        LyricsProvider::Auto => {
            // Fast path: if LyricsPlus or lrc.red already has a cached word-synced
            // hit, return it immediately without any network delay. Otherwise serve
            // the fast providers (server → LRCLIB) right away; the frontend
            // silently upgrades in the background if LyricsPlus or lrc.red finds
            // word sync.
            if !state.lyrics.is_rejected(&id, LyricsSource::LyricsPlus) {
                if let Some(cached) = meta
                    .as_ref()
                    .and_then(|m| state.lyricsplus.get_cached(m))
                    .filter(has_word_synced)
                {
                    return Ok(cached);
                }
            }
            if !state.lyrics.is_rejected(&id, LyricsSource::LrcRed) {
                if let Some(cached) = meta
                    .as_ref()
                    .and_then(|m| state.lrcred.get_cached(m))
                    .filter(has_word_synced)
                {
                    return Ok(cached);
                }
            }

            let server = if state.lyrics.is_rejected(&id, LyricsSource::Server) {
                None
            } else {
                server_lyrics(&state, &id).await.ok()
            };
            if let Some(lyrics) = server.as_ref().filter(|lyrics| has_synced(lyrics)) {
                return Ok(lyrics.clone());
            }

            let lrclib = if state.lyrics.is_rejected(&id, LyricsSource::Lrclib) {
                None
            } else {
                lrclib_lyrics(&state, &id, meta.as_ref()).await
            };
            if let Some(lyrics) = lrclib.as_ref().filter(|lyrics| has_synced(lyrics)) {
                return Ok(lyrics.clone());
            }

            for candidate in [server, lrclib].into_iter().flatten() {
                if has_content(&candidate) {
                    return Ok(candidate);
                }
            }
            Ok(Lyrics::default())
        }
    }
}

#[tauri::command]
pub fn get_rejected_lyrics(state: State<'_, AppState>, track_id: String) -> Vec<LyricsSource> {
    state.lyrics.rejected_sources(&track_id)
}

#[tauri::command]
pub fn reject_lyrics_source(
    state: State<'_, AppState>,
    track_id: String,
    source: LyricsSource,
) -> Result<Vec<LyricsSource>> {
    state.lyrics.reject_source(&track_id, source)
}

#[tauri::command]
pub fn clear_rejected_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    source: Option<LyricsSource>,
) -> Result<Vec<LyricsSource>> {
    state.lyrics.clear_rejected_sources(&track_id, source)
}

#[tauri::command]
pub fn get_local_lyrics(
    state: State<'_, AppState>,
    track_id: String,
) -> Option<crate::lyrics::LocalLyrics> {
    state.lyrics.get(&track_id)
}

#[tauri::command]
pub async fn list_local_lyrics(
    state: State<'_, AppState>,
) -> Result<Vec<crate::lyrics::LocalLyricsSummary>> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.list())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn save_local_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::lyrics::LrcLine>,
    meta: crate::lyrics::LrcMeta,
) -> Result<crate::lyrics::LocalLyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.save(&track_id, &lines, &meta))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn delete_local_lyrics(state: State<'_, AppState>, track_id: String) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || lyrics.delete(&track_id))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

/// Write a local lyrics file to an arbitrary path (e.g. next to the audio file
/// on a mounted library so Navidrome picks it up on its next scan).
#[tauri::command]
pub async fn export_lyrics_file(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let local = lyrics
            .get(&track_id)
            .ok_or_else(|| HushError::Other("There are no saved lyrics for this track.".into()))?;
        if let Some(parent) = std::path::Path::new(&path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&path, local.text)?;
        Ok(())
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

/// Read an `.lrc`/`.txt` file from disk and parse it for the editor.
#[tauri::command]
pub async fn import_lyrics_file(path: String) -> Result<crate::lyrics::ImportedLyrics> {
    tauri::async_runtime::spawn_blocking(move || -> Result<crate::lyrics::ImportedLyrics> {
        let text = std::fs::read_to_string(&path)?;
        let parsed = crate::lyrics::parse(&text);
        Ok(crate::lyrics::ImportedLyrics {
            text,
            plain: parsed.plain,
            lines: parsed.lines,
            meta: parsed.meta,
        })
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

/// Import a `.ttml`/`.xml` word-synced lyrics file from disk and save it as the
/// local lyrics override for `track_id`.
#[tauri::command]
pub async fn import_ttml_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<Lyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Lyrics> {
        let xml = std::fs::read_to_string(&path)?;
        lyrics.save_ttml(&track_id, &xml)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn save_local_ttml_lyrics(
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::server::types::LyricLine>,
    meta: crate::lyrics::LrcMeta,
) -> Result<Lyrics> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Lyrics> {
        let xml = crate::ttml::serialize(&lines, meta.title.as_deref(), meta.artist.as_deref());
        lyrics.save_ttml(&track_id, &xml)
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn export_ttml_file(
    state: State<'_, AppState>,
    track_id: String,
    path: String,
) -> Result<()> {
    let lyrics = state.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let xml = lyrics
            .get_ttml_raw(&track_id)
            .ok_or_else(|| HushError::Other("No local TTML lyrics saved for this track.".into()))?;
        std::fs::write(&path, xml)?;
        Ok(())
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn player_position_now(state: State<'_, AppState>) -> Result<f64> {
    let player = state.player.clone();
    tauri::async_runtime::spawn_blocking(move || player.position_now())
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn list_audio_devices() -> Result<Vec<crate::player::AudioDevice>> {
    tauri::async_runtime::spawn_blocking(crate::player::list_audio_devices)
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn get_genres(state: State<'_, AppState>) -> Result<Vec<Genre>> {
    build_server(&state)?.genres().await
}

// ---------------------------------------------------------------------------
// Artist artwork
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn artist_image(
    state: State<'_, AppState>,
    name: String,
    server_url: Option<String>,
) -> Result<Option<crate::artist_images::ArtistImageInfo>> {
    let mode = state.config.get().artist_images;
    Ok(state.artist_images.resolve(&name, server_url, mode).await)
}

#[tauri::command]
pub fn artist_image_cache_info(state: State<'_, AppState>) -> crate::artist_images::CacheInfo {
    state.artist_images.info()
}

#[tauri::command]
pub fn clear_artist_image_cache(state: State<'_, AppState>) -> crate::artist_images::CacheInfo {
    state.artist_images.clear()
}

#[tauri::command]
pub async fn get_songs_by_genre(
    state: State<'_, AppState>,
    genre: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Song>> {
    build_server(&state)?
        .songs_by_genre(&genre, size.unwrap_or(200), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn get_albums_by_genre(
    state: State<'_, AppState>,
    genre: String,
    size: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Album>> {
    build_server(&state)?
        .albums_by_genre(&genre, size.unwrap_or(50), offset.unwrap_or(0))
        .await
}

#[tauri::command]
pub async fn create_playlist(
    state: State<'_, AppState>,
    name: String,
    song_ids: Vec<String>,
) -> Result<PlaylistDetail> {
    build_server(&state)?
        .create_playlist(Some(&name), None, &song_ids)
        .await
}

#[tauri::command]
pub async fn replace_playlist(
    state: State<'_, AppState>,
    id: String,
    song_ids: Vec<String>,
) -> Result<PlaylistDetail> {
    build_server(&state)?
        .create_playlist(None, Some(&id), &song_ids)
        .await
}

#[tauri::command]
pub async fn update_playlist(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    comment: Option<String>,
    song_ids_to_add: Vec<String>,
    song_indexes_to_remove: Vec<u32>,
) -> Result<()> {
    build_server(&state)?
        .update_playlist(
            &id,
            name.as_deref(),
            comment.as_deref(),
            &song_ids_to_add,
            &song_indexes_to_remove,
        )
        .await
}

#[tauri::command]
pub async fn delete_playlist(state: State<'_, AppState>, id: String) -> Result<()> {
    build_server(&state)?.delete_playlist(&id).await
}

#[tauri::command]
pub fn get_cover_art_url(
    state: State<'_, AppState>,
    id: String,
    size: Option<u32>,
) -> Result<String> {
    if !state.config.get().is_configured() {
        return Err(HushError::NotConfigured);
    }
    Ok(crate::playback::cover_proxy_url(&id, size.unwrap_or(600)))
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorWaveform {
    pub hop_ms: u32,
    pub peaks: Vec<f32>,
}

static EDITOR_WAVEFORM_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, EditorWaveform>>,
> = std::sync::OnceLock::new();

fn decode_editor_waveform(uri: &str) -> Result<EditorWaveform> {
    use gstreamer as gst;
    use gstreamer::prelude::*;

    gst::init().map_err(|err| HushError::Other(format!("GStreamer init failed: {err}")))?;

    const RATE: i32 = 8_000;
    const HOP_MS: u32 = 20; // 50 peaks/sec for syllable-level alignment
    const HOP_SAMPLES: usize = (RATE as usize * HOP_MS as usize) / 1000;

    let source = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let convert = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let resample = gst::ElementFactory::make("audioresample")
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "S16LE")
        .field("channels", 1i32)
        .field("rate", RATE)
        .build();
    let filter = gst::ElementFactory::make("capsfilter")
        .property("caps", caps)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let sink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .property("async", false)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;

    let pipeline = gst::Pipeline::new();
    for el in [&source, &convert, &resample, &filter, &sink] {
        pipeline
            .add(el)
            .map_err(|e| HushError::Other(e.to_string()))?;
    }
    gst::Element::link_many([&convert, &resample, &filter, &sink])
        .map_err(|e| HushError::Other(e.to_string()))?;

    let conv_pad = convert.clone();
    source.connect_pad_added(move |_src, pad| {
        let is_audio = pad
            .current_caps()
            .or_else(|| Some(pad.query_caps(None)))
            .and_then(|c| c.structure(0).map(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        if !is_audio {
            return;
        }
        if let Some(sink_pad) = conv_pad.static_pad("sink") {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        }
    });

    let acc: std::sync::Arc<std::sync::Mutex<(Vec<f32>, f32, usize)>> =
        std::sync::Arc::new(std::sync::Mutex::new((Vec::with_capacity(12_000), 0.0, 0)));
    let acc_probe = acc.clone();

    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if let Some(buffer) = info.buffer() {
            if let Ok(map) = buffer.map_readable() {
                if let Ok(mut guard) = acc_probe.lock() {
                    let (ref mut peaks, ref mut cur_max, ref mut count) = *guard;
                    if peaks.len() < 45_000 {
                        for &chunk in map.as_slice().as_chunks::<2>().0 {
                            let sample = (i16::from_le_bytes(chunk) as f32 / 32768.0).abs();
                            if sample > *cur_max {
                                *cur_max = sample;
                            }
                            *count += 1;
                            if *count >= HOP_SAMPLES {
                                peaks.push(*cur_max);
                                *cur_max = 0.0;
                                *count = 0;
                            }
                        }
                    }
                }
            }
        }
        gst::PadProbeReturn::Ok
    });

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|e| HushError::Other(e.to_string()))?;
    let bus = pipeline
        .bus()
        .ok_or_else(|| HushError::Other("pipeline has no bus".into()))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);

    let outcome = loop {
        if std::time::Instant::now() > deadline {
            break Err(HushError::Other("Editor waveform decode timed out.".into()));
        }
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break Ok(()),
                gst::MessageView::Error(err) => {
                    break Err(HushError::Other(err.error().to_string()));
                }
                _ => {}
            }
        }
    };
    let _ = pipeline.set_state(gst::State::Null);
    outcome?;

    let mut peaks = acc
        .lock()
        .map(|g| g.0.clone())
        .map_err(|_| HushError::Other("waveform lock poisoned".into()))?;
    let max_peak = peaks.iter().copied().fold(0.0f32, f32::max);
    if max_peak > 1e-5 {
        for p in &mut peaks {
            *p = (*p / max_peak).clamp(0.0, 1.0);
        }
    }
    Ok(EditorWaveform {
        hop_ms: HOP_MS,
        peaks,
    })
}

#[tauri::command]
pub async fn get_editor_waveform(state: State<'_, AppState>, id: String) -> Result<EditorWaveform> {
    let cache = EDITOR_WAVEFORM_CACHE.get_or_init(|| std::sync::Mutex::new(Default::default()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&id) {
            return Ok(hit.clone());
        }
    }
    let url = if let Some(local) = state.offline.local_url(&id) {
        local
    } else {
        build_server(&state)?.stream_url(&id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for waveform.".into(),
        ));
    }
    let id_key = id.clone();
    let result = tauri::async_runtime::spawn_blocking(move || decode_editor_waveform(&url))
        .await
        .map_err(|err| HushError::Other(err.to_string()))??;
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 12 {
            guard.clear();
        }
        guard.insert(id_key, result.clone());
    }
    Ok(result)
}

#[tauri::command]
pub fn get_align_model_status(
    state: State<'_, AppState>,
    model_id: Option<crate::align::AlignModelId>,
) -> crate::align::AlignModelStatus {
    state.align.status(model_id.unwrap_or_default())
}

#[tauri::command]
pub async fn download_align_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: Option<crate::align::AlignModelId>,
) -> Result<crate::align::AlignModelStatus> {
    let id = model_id.unwrap_or_default();
    state.align.ensure_whisper_models(&app, id).await?;
    Ok(state.align.status(id))
}

#[tauri::command]
pub fn cancel_alignment(state: State<'_, AppState>) {
    state.align.cancel();
}

#[tauri::command]
pub async fn auto_align_lyrics_lines(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    plain_lines: Vec<String>,
    model_id: Option<crate::align::AlignModelId>,
    nw_refine: Option<bool>,
) -> Result<Vec<crate::server::types::LyricLine>> {
    let model = model_id.unwrap_or_default();
    let use_nw_refine = nw_refine.unwrap_or(true);
    if let Some(hit) = state
        .align
        .get_cached_lines(&track_id, model, use_nw_refine, &plain_lines)
    {
        return Ok(hit);
    }

    let cancel = state.align.begin_run();

    let whisper_paths = state.align.ensure_whisper_models(&app, model).await?;
    let url = if let Some(local) = state.offline.local_url(&track_id) {
        local
    } else {
        build_server(&state)?.stream_url(&track_id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for lyrics alignment.".into(),
        ));
    }

    let engine = state.align.clone();
    let lines_for_task = plain_lines.clone();
    let app_for_task = app.clone();
    let track_id_for_task = track_id.clone();
    let cancel_for_task = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.align_lines_blocking(
            Some(&app_for_task),
            &track_id_for_task,
            model,
            &whisper_paths,
            &url,
            &lines_for_task,
            use_nw_refine,
            &cancel_for_task,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn auto_align_lyrics_syllables_debug(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
    lines: Vec<crate::server::types::LyricLine>,
    model_id: Option<crate::align::AlignModelId>,
    granularity: Option<crate::align::AlignGranularity>,
    vocal_filter: Option<bool>,
    nw_refine: Option<bool>,
) -> Result<crate::align::SyllableAlignDebugResult> {
    let model = model_id.unwrap_or_default();
    let gran = granularity.unwrap_or_default();
    let use_nw_refine = nw_refine.unwrap_or(true);
    let filter = vocal_filter.unwrap_or(false);

    let plain_lines: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
    if let Some(hit) =
        state
            .align
            .get_cached_result(&track_id, model, use_nw_refine, filter, &plain_lines)
    {
        return Ok(crate::align::project_debug_result(&hit, gran));
    }

    let cancel = state.align.begin_run();

    let whisper_paths = state.align.ensure_whisper_models(&app, model).await?;
    let url = if let Some(local) = state.offline.local_url(&track_id) {
        local
    } else {
        build_server(&state)?.stream_url(&track_id)
    };
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not resolve stream URL for syllable alignment.".into(),
        ));
    }

    let engine = state.align.clone();
    let app_for_task = app.clone();
    let track_id_for_task = track_id.clone();
    let cancel_for_task = cancel.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.align_syllables_blocking(
            Some(&app_for_task),
            &track_id_for_task,
            model,
            &whisper_paths,
            &url,
            &lines,
            gran,
            filter,
            use_nw_refine,
            &cancel_for_task,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn scrobble(state: State<'_, AppState>, id: String, submission: bool) -> Result<()> {
    build_server(&state)?.scrobble(&id, submission).await
}

// ---------------------------------------------------------------------------
// hush Rewind (local listening history)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn record_listen(
    state: State<'_, AppState>,
    event: crate::rewind::PlayEvent,
) -> Result<()> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || rewind.record(event))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn get_rewind(
    state: State<'_, AppState>,
    year: Option<i32>,
) -> Result<crate::rewind::Rewind> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<crate::rewind::Rewind> {
        let events = rewind.snapshot()?;
        let available = crate::rewind::available_years(&events);
        let selected = year
            .filter(|candidate| available.contains(candidate))
            .or_else(|| available.first().copied())
            .unwrap_or_else(crate::rewind::current_year);
        Ok(crate::rewind::aggregate(&events, selected))
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn clear_listening_history(state: State<'_, AppState>) -> Result<()> {
    let rewind = state.rewind.clone();
    tauri::async_runtime::spawn_blocking(move || rewind.clear())
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn set_star(
    state: State<'_, AppState>,
    kind: crate::server::StarKind,
    id: String,
    starred: bool,
) -> Result<()> {
    build_server(&state)?.set_star(kind, &id, starred).await
}

// ---------------------------------------------------------------------------
// Offline downloads
// ---------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OfflineProgress {
    track_id: String,
    downloaded: u64,
    total: u64,
}

fn offline_extension(track: &TrackInfo, content_type: Option<&str>) -> String {
    if let Some(format) = track
        .format
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return format.to_string();
    }
    let subtype = content_type
        .and_then(|value| value.split(';').next())
        .and_then(|value| value.split('/').nth(1))
        .unwrap_or("audio");
    match subtype {
        "mpeg" => "mp3".to_string(),
        "mp4" | "x-m4a" => "m4a".to_string(),
        "ogg" => "ogg".to_string(),
        "opus" => "opus".to_string(),
        "flac" | "x-flac" => "flac".to_string(),
        "wav" | "x-wav" => "wav".to_string(),
        other => other.to_string(),
    }
}

#[tauri::command]
pub async fn download_track(
    app: AppHandle,
    state: State<'_, AppState>,
    track: TrackInfo,
) -> Result<OfflineTrack> {
    if track.id.is_empty() {
        return Err(HushError::Other(
            "Cannot download a track without an id.".into(),
        ));
    }
    let client = build_server(&state)?;
    let url = client.stream_url(&track.id);
    if url.is_empty() {
        return Err(HushError::Playback(
            "Could not build a stream URL for this track.".into(),
        ));
    }

    // The shared client has a short request timeout. Downloads can take much
    // longer, so use a dedicated long-lived client for the transfer.
    let download_http = reqwest::Client::builder()
        .user_agent(concat!("hush/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(60 * 60))
        .build()?;
    let response = download_http.get(url).send().await?;
    if !response.status().is_success() {
        return Err(HushError::Server(format!(
            "The server returned HTTP {} while downloading this track.",
            response.status().as_u16()
        )));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    if let Some(ct) = content_type.as_deref() {
        let mime = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if matches!(
            mime.as_str(),
            "application/json" | "text/xml" | "application/xml" | "text/html" | "text/plain"
        ) {
            return Err(HushError::Server(format!(
                "The server returned an unexpected response ({mime}) instead of audio."
            )));
        }
    }
    let total = response.content_length().unwrap_or(0);
    let extension = offline_extension(&track, content_type.as_deref());
    let (tmp, _target, file) = state.offline.target_paths(&track.id, &extension);
    if let Some(parent) = tmp.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let result: Result<u64> = async {
        let mut handle = tokio::fs::File::create(&tmp).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded = 0u64;
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            tokio::io::AsyncWriteExt::write_all(&mut handle, &chunk).await?;
            downloaded += chunk.len() as u64;
            if last_emit.elapsed() >= std::time::Duration::from_millis(100)
                || (total > 0 && downloaded >= total)
            {
                last_emit = std::time::Instant::now();
                let _ = app.emit(
                    "offline://progress",
                    OfflineProgress {
                        track_id: track.id.clone(),
                        downloaded,
                        total,
                    },
                );
            }
        }
        tokio::io::AsyncWriteExt::flush(&mut handle).await?;
        Ok(downloaded)
    }
    .await;

    let bytes = match result {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(err);
        }
    };
    if bytes == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(HushError::Playback(
            "The downloaded track was empty.".into(),
        ));
    }
    state.offline.commit_from_part(&track, &tmp, file, bytes)
}

#[tauri::command]
pub fn list_offline_tracks(state: State<'_, AppState>) -> Vec<OfflineTrack> {
    state.offline.list()
}

#[tauri::command]
pub fn get_offline_track(state: State<'_, AppState>, id: String) -> Option<OfflineTrack> {
    state.offline.get(&id)
}

#[tauri::command]
pub fn remove_offline_track(state: State<'_, AppState>, id: String) -> Result<()> {
    state.offline.remove(&id)
}

#[tauri::command]
pub fn clear_offline_tracks(state: State<'_, AppState>) -> Result<OfflineInfo> {
    state.offline.clear()
}

#[tauri::command]
pub fn offline_cache_info(state: State<'_, AppState>) -> OfflineInfo {
    state.offline.info()
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn player_load(
    state: State<'_, AppState>,
    track: TrackInfo,
    start_position: Option<f64>,
) -> Result<()> {
    let settings = state.config.get();
    let local_url = state.offline.local_url(&track.id);
    crate::playback::load_track(
        &state.player,
        &settings,
        &state.http,
        track,
        start_position.unwrap_or(0.0),
        local_url,
    )
}

#[tauri::command]
pub fn player_play(state: State<'_, AppState>) {
    state.session.set_local_paused(false);
    state.player.send(Command::Play);
}

#[tauri::command]
pub fn player_pause(state: State<'_, AppState>) {
    state.session.set_local_paused(true);
    state.player.send(Command::Pause);
}

#[tauri::command]
pub fn player_stop(state: State<'_, AppState>) {
    state.player.send(Command::Stop);
}

#[tauri::command]
pub fn player_seek(state: State<'_, AppState>, position: f64) {
    state.player.send(Command::Seek(position));
}

#[tauri::command]
pub fn player_set_rate(state: State<'_, AppState>, rate: f64) {
    state.player.send(Command::SetRate(rate));
}

#[tauri::command]
pub fn player_set_volume(state: State<'_, AppState>, volume: f64) {
    state.player.send(Command::SetVolume(volume));
}

#[tauri::command]
pub fn player_set_mute(state: State<'_, AppState>, muted: bool) {
    state.player.send(Command::SetMute(muted));
}

#[tauri::command]
pub fn player_preload(state: State<'_, AppState>, track: TrackInfo) -> Result<()> {
    let settings = state.config.get();
    let local_url = state.offline.local_url(&track.id);
    crate::playback::preload_track(&state.player, &settings, &state.http, track, local_url)
}

#[tauri::command]
pub fn player_clear_preload(state: State<'_, AppState>) {
    state.player.send(Command::ClearPreload);
}

#[tauri::command]
pub fn player_set_levels_enabled(state: State<'_, AppState>, enabled: bool) {
    state.player.send(Command::SetLevelsEnabled(enabled));
}

#[tauri::command]
pub fn player_set_transition(
    state: State<'_, AppState>,
    mode: crate::config::TransitionMode,
    seconds: f64,
) {
    state.player.send(Command::SetTransition(mode, seconds));
}

#[tauri::command]
pub fn player_fade_out(state: State<'_, AppState>, seconds: f64, pause_after: bool) {
    state.player.send(Command::FadeOut {
        seconds,
        pause_after,
    });
}

#[tauri::command]
pub fn player_set_replaygain(state: State<'_, AppState>, mode: crate::config::ReplayGainMode) {
    let mut settings = state.config.get();
    settings.replaygain = mode;
    let _ = state.config.set(settings);
    state.player.send(Command::SetReplayGain(mode));
}

#[tauri::command]
pub fn player_set_eq(state: State<'_, AppState>, eq: crate::config::EqConfig) {
    state.player.send(Command::SetEq(eq));
}

#[tauri::command]
pub fn player_set_replaygain_auto_album(state: State<'_, AppState>, album: bool) {
    state.player.send(Command::SetReplayGainAutoAlbum(album));
}

#[tauri::command]
pub fn get_player_state(state: State<'_, AppState>) -> PlayerSnapshot {
    state.player.snapshot()
}

#[tauri::command]
pub fn get_current_track(state: State<'_, AppState>) -> Option<TrackInfo> {
    state.player.snapshot().track
}

#[tauri::command]
pub fn get_waveform(
    state: State<'_, AppState>,
    id: String,
) -> Option<crate::player::waveform::WaveformData> {
    state.waveforms.get(&id)
}

/// Analyse a track on demand (used by views that are not playing it, such as
/// the lyrics editor). Progress and the final result arrive on `hush://waveform`.
#[tauri::command]
pub fn ensure_waveform(
    state: State<'_, AppState>,
    id: String,
    duration: f64,
) -> Option<crate::player::waveform::WaveformData> {
    if id.is_empty() {
        return None;
    }
    let url = state.offline.local_url(&id).or_else(|| {
        build_server(&state)
            .ok()
            .map(|client| client.stream_url(&id))
    })?;
    if url.is_empty() {
        return None;
    }
    state.waveforms.ensure(id, url, duration.max(0.0))
}

// ---------------------------------------------------------------------------
// Resumable player session
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_player_session(
    state: State<'_, AppState>,
) -> Option<crate::session_state::PersistedPlayerState> {
    state.session_store.get()
}

#[tauri::command]
pub fn save_player_session(
    state: State<'_, AppState>,
    session: crate::session_state::PersistedPlayerState,
) -> Result<()> {
    state.session_store.set(session)
}

#[tauri::command]
pub fn clear_player_session(state: State<'_, AppState>) -> Result<()> {
    state.session_store.clear()
}

// ---------------------------------------------------------------------------
// Listen together
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn session_create(state: State<'_, AppState>, is_private: Option<bool>) {
    state.session.create(is_private.unwrap_or(false));
}

#[tauri::command]
pub fn session_join(state: State<'_, AppState>, code: String) {
    state.session.join(code);
}

#[tauri::command]
pub fn session_join_user(state: State<'_, AppState>, target_id: String) {
    state.session.join_user(target_id);
}

#[tauri::command]
pub fn session_leave(state: State<'_, AppState>) {
    state.session.leave();
}

#[tauri::command]
pub fn session_get_state(state: State<'_, AppState>) -> crate::session::SessionSnapshot {
    state.session.snapshot()
}

#[tauri::command]
pub fn session_queue_add(
    state: State<'_, AppState>,
    track: hush_session_protocol::SessionTrack,
    play_next: Option<bool>,
) {
    state.session.queue_add(track, play_next.unwrap_or(false));
}

#[tauri::command]
pub fn session_set_guest_queue(state: State<'_, AppState>, enabled: bool) {
    state.session.set_guest_queue(enabled);
}

#[tauri::command]
pub fn session_set_reactions_enabled(state: State<'_, AppState>, enabled: bool) {
    state.session.set_reactions_enabled(enabled);
}

#[tauri::command]
pub fn session_set_private(state: State<'_, AppState>, is_private: bool) {
    state.session.set_private(is_private);
}

#[tauri::command]
pub fn session_kick(state: State<'_, AppState>, id: String) {
    state.session.kick(id);
}

#[tauri::command]
pub async fn session_list_rooms(
    state: State<'_, AppState>,
) -> Result<Vec<hush_session_protocol::PublicRoom>> {
    let settings = state.config.get();
    let base = relay_http_base(&settings);
    let url = match crate::session::server_id_for_url(&settings.server_url) {
        Some(server_id) => format!("{base}/rooms?server_id={server_id}"),
        None => format!("{base}/rooms"),
    };
    let response = state.http.get(&url).send().await?;
    if !response.status().is_success() {
        return Ok(Vec::new());
    }
    let rooms = response
        .json::<Vec<hush_session_protocol::PublicRoom>>()
        .await
        .unwrap_or_default();
    Ok(rooms)
}

#[tauri::command]
pub async fn session_list_listeners(
    state: State<'_, AppState>,
) -> Result<Vec<hush_session_protocol::PublicListener>> {
    let settings = state.config.get();
    let Some(server_id) = crate::session::server_id_for_url(&settings.server_url) else {
        return Ok(Vec::new());
    };
    let base = relay_http_base(&settings);
    let url = format!("{base}/listeners?server_id={server_id}");
    let response = state.http.get(&url).send().await?;
    if !response.status().is_success() {
        return Ok(Vec::new());
    }
    let listeners = response
        .json::<Vec<hush_session_protocol::PublicListener>>()
        .await
        .unwrap_or_default();
    Ok(listeners)
}

fn relay_http_base(settings: &Settings) -> String {
    let raw = settings.session_relay_url.trim();
    let base = if raw.is_empty() {
        "http://127.0.0.1:8787".to_string()
    } else if let Some(rest) = raw.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if let Some(rest) = raw.strip_prefix("wss://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    base.trim_end_matches('/').to_string()
}

#[tauri::command]
pub fn session_transfer_host(state: State<'_, AppState>, to: String) {
    state.session.transfer_host(to);
}

#[tauri::command]
pub fn session_react(state: State<'_, AppState>, emoji: String) {
    state.session.react(emoji);
}

#[tauri::command]
pub fn set_playback_modes(state: State<'_, AppState>, shuffle: bool, repeat: RepeatMode) {
    state.mpris.set_shuffle(shuffle);
    state.mpris.set_repeat(repeat);
}

/// Tauri's updater can replace AppImages and Windows installers, but not
/// Debian/RPM packages. The AppImage runtime exports `APPIMAGE`; use it to
/// avoid offering a download that cannot be applied to a `.deb` install.
#[tauri::command]
pub fn updater_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("APPIMAGE").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

// ---------------------------------------------------------------------------
// Window / app control
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub fn show_main(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[tauri::command]
pub async fn toggle_mini_player(app: AppHandle) -> Result<()> {
    if let Some(window) = app.get_webview_window("mini") {
        let visible = window.is_visible().unwrap_or(false);
        if visible {
            window
                .close()
                .map_err(|err| HushError::Other(err.to_string()))?;
        } else {
            window
                .show()
                .map_err(|err| HushError::Other(err.to_string()))?;
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(&app, "mini", WebviewUrl::App("index.html".into()))
        .title("hush mini")
        .inner_size(400.0, 400.0)
        .min_inner_size(320.0, 320.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(true)
        .build()
        .map_err(|err| HushError::Other(err.to_string()))?;
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
pub fn hide_mini_player(app: AppHandle) -> Result<()> {
    if let Some(window) = app.get_webview_window("mini") {
        window
            .close()
            .map_err(|err| HushError::Other(err.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub fn emit_ui_command(app: AppHandle, action: String, value: Option<String>) {
    crate::events::emit(&app, &action, value);
}

// ---------------------------------------------------------------------------
// Personalized "For You" radio & local catalog cache
// ---------------------------------------------------------------------------

fn catalog_server_key(settings: &Settings) -> String {
    format!(
        "{}|{}",
        settings.server_url.trim().trim_end_matches('/'),
        settings.username.trim()
    )
}

#[tauri::command]
pub async fn get_for_you_radio(
    state: State<'_, AppState>,
    context: SessionContext,
    force_sync: Option<bool>,
    use_embeddings: Option<bool>,
) -> Result<ForYouResponse> {
    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);

    let cache = state
        .catalog
        .ensure_synced(server.clone(), &server_key, force_sync.unwrap_or(false))
        .await?;

    let events = state.rewind.snapshot()?;
    let seeds = crate::recommend::pick_server_similar_seeds(&cache, &events, &context);
    let server_similar =
        crate::recommend::fetch_server_similar_boost(server.as_ref(), &seeds).await;

    let embeddings_map = if use_embeddings.unwrap_or(false) {
        state.embeddings.snapshot()
    } else {
        std::collections::HashMap::new()
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    tauri::async_runtime::spawn_blocking(move || {
        crate::recommend::generate_recommendations(
            &cache,
            &events,
            &context,
            &server_similar,
            &embeddings_map,
            now,
        )
    })
    .await
    .map_err(|err| HushError::Other(err.to_string()))
}

#[tauri::command]
pub async fn sync_catalog_cache(state: State<'_, AppState>) -> Result<CatalogStatus> {
    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);
    let _ = state
        .catalog
        .ensure_synced(server, &server_key, true)
        .await?;
    state.catalog.status(&server_key)
}

#[tauri::command]
pub fn catalog_cache_status(state: State<'_, AppState>) -> Result<CatalogStatus> {
    let settings = state.config.get();
    let server_key = catalog_server_key(&settings);
    state.catalog.status(&server_key)
}

// ---------------------------------------------------------------------------
// Local ML audio embeddings (Discogs-EffNet, Beta)
// ---------------------------------------------------------------------------

fn resolve_audio_uri(state: &AppState, server: &dyn MusicServer, song_id: &str) -> String {
    if let Some(path) = state.offline.local_path(song_id) {
        if let Ok(url) = url::Url::from_file_path(&path) {
            return url.to_string();
        }
    }
    server.stream_url(song_id)
}

#[tauri::command]
pub fn embedding_status(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.status()
}

#[tauri::command]
pub async fn download_embedding_model(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<EmbeddingStatus> {
    state.embeddings.download_model(&app).await
}

#[tauri::command]
pub fn delete_embedding_model(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.delete_model()
}

#[tauri::command]
pub fn clear_embeddings(state: State<'_, AppState>) -> Result<EmbeddingStatus> {
    state.embeddings.clear_embeddings()
}

#[tauri::command]
pub async fn embed_track(state: State<'_, AppState>, song_id: String) -> Result<bool> {
    if state.embeddings.has_embedding(&song_id) {
        return Ok(false);
    }
    if !state.embeddings.is_model_ready() {
        return Ok(false);
    }
    let server = build_server(&state)?;
    let uri = resolve_audio_uri(&state, server.as_ref(), &song_id);
    let engine = state.embeddings.clone();
    tauri::async_runtime::spawn_blocking(move || engine.embed_track_blocking(&song_id, &uri))
        .await
        .map_err(|err| HushError::Other(err.to_string()))?
}

#[tauri::command]
pub async fn embed_batch_tracks(
    app: AppHandle,
    state: State<'_, AppState>,
    scope: String,
    limit: Option<usize>,
    offline_only: Option<bool>,
) -> Result<usize> {
    let only_offline = offline_only.unwrap_or(false) || scope == "offline";
    let offline_tracks = state.offline.list();
    let offline_ids: std::collections::HashSet<String> =
        offline_tracks.iter().map(|t| t.id.clone()).collect();

    if scope == "offline" {
        let mut items = Vec::new();
        for track in offline_tracks {
            if !state.embeddings.has_embedding(&track.id) {
                if let Some(path) = state.offline.local_path(&track.id) {
                    if let Ok(url) = url::Url::from_file_path(&path) {
                        items.push(BatchEmbedItem {
                            song_id: track.id,
                            title: track.title,
                            audio_uri: url.to_string(),
                        });
                    }
                }
            }
        }
        let count = items.len();
        if count > 0 {
            state.embeddings.start_batch_embed(app, items)?;
        }
        return Ok(count);
    }

    let settings = state.config.get();
    let server = build_server(&state)?;
    let server_key = catalog_server_key(&settings);
    let cache = state
        .catalog
        .ensure_synced(server.clone(), &server_key, false)
        .await?;
    let events = state.rewind.snapshot()?;

    let items: Vec<BatchEmbedItem> = if scope == "coldStart" {
        // Capped cold-start pass for beta users: prioritize starred & top played
        // tracks first (~60% of budget), then fill the rest with a smart unplayed sample.
        let budget = limit.unwrap_or(60).clamp(1, 200);
        let mut already: std::collections::HashSet<String> =
            state.embeddings.snapshot().into_keys().collect();
        let mut local_plays: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        for ev in &events {
            if ev.played_ms >= crate::rewind::MIN_PLAY_MS && !ev.song_id.is_empty() {
                *local_plays.entry(ev.song_id.clone()).or_insert(0) += 1;
            }
        }
        let mut played_candidates: Vec<(&Song, u32)> = cache
            .songs
            .iter()
            .filter_map(|song| {
                if already.contains(&song.id) {
                    return None;
                }
                let lp = local_plays.get(&song.id).copied().unwrap_or(0);
                let sp = song.play_count.unwrap_or(0);
                let starred = song.starred.is_some() || cache.starred_song_ids.contains(&song.id);
                let weight = lp * 3 + sp + if starred { 10 } else { 0 };
                if weight > 0 {
                    Some((song, weight))
                } else {
                    None
                }
            })
            .collect();
        played_candidates.sort_by_key(|a| std::cmp::Reverse(a.1));

        let played_cap = ((budget * 3) / 5).max(1);
        let mut out: Vec<BatchEmbedItem> = Vec::with_capacity(budget);
        for (song, _) in played_candidates.into_iter().take(played_cap) {
            already.insert(song.id.clone());
            let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
            out.push(BatchEmbedItem {
                song_id: song.id.clone(),
                title: song.title.clone(),
                audio_uri: uri,
            });
        }

        let remaining = budget.saturating_sub(out.len());
        if remaining > 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let sample = crate::recommend::select_smart_unplayed_sample(
                &cache, &events, &already, None, remaining, now,
            );
            for song in sample {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                out.push(BatchEmbedItem {
                    song_id: song.id,
                    title: song.title,
                    audio_uri: uri,
                });
            }
        }
        out
    } else if scope == "smartSample" {
        let already: std::collections::HashSet<String> =
            state.embeddings.snapshot().into_keys().collect();
        let allowed = if only_offline {
            Some(&offline_ids)
        } else {
            None
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let sample = crate::recommend::select_smart_unplayed_sample(
            &cache,
            &events,
            &already,
            allowed,
            limit.unwrap_or(50).clamp(1, 5000),
            now,
        );
        sample
            .into_iter()
            .map(|song| {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                BatchEmbedItem {
                    song_id: song.id,
                    title: song.title,
                    audio_uri: uri,
                }
            })
            .collect()
    } else {
        // Default "played": tracks with >= 1 local/server listen or starred.
        let mut local_plays: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        for ev in &events {
            if ev.played_ms >= crate::rewind::MIN_PLAY_MS && !ev.song_id.is_empty() {
                *local_plays.entry(ev.song_id.clone()).or_insert(0) += 1;
            }
        }
        let mut out = Vec::new();
        for song in &cache.songs {
            if only_offline && !offline_ids.contains(&song.id) {
                continue;
            }
            let lp = local_plays.get(&song.id).copied().unwrap_or(0);
            let sp = song.play_count.unwrap_or(0);
            let starred = song.starred.is_some() || cache.starred_song_ids.contains(&song.id);
            if ((lp + sp) >= 1 || starred) && !state.embeddings.has_embedding(&song.id) {
                let uri = resolve_audio_uri(&state, server.as_ref(), &song.id);
                out.push(BatchEmbedItem {
                    song_id: song.id.clone(),
                    title: song.title.clone(),
                    audio_uri: uri,
                });
            }
        }
        out
    };

    let count = items.len();
    if count > 0 {
        state.embeddings.start_batch_embed(app, items)?;
    }
    Ok(count)
}

#[tauri::command]
pub fn cancel_batch_embed(state: State<'_, AppState>) {
    state.embeddings.cancel_batch();
}
