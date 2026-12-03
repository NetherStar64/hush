//! Local ML forced alignment for lyrics using ONNX Runtime (`ort`) Whisper models.
//!
//! Supports two downloadable INT8 ONNX Whisper timestamped models:
//! - `whisper-small` (`onnx-community/whisper-small_timestamped`, ~250 MB):
//!   Higher-accuracy multilingual Whisper-Small Cross-Attention DTW aligner (default).
//! - `whisper-base` (`onnx-community/whisper-base_timestamped`, ~78 MB):
//!   Lightweight Whisper-Base Cross-Attention DTW aligner (fast on CPU).
//!
//! Provides both:
//! 1. **Line-by-line forced alignment** for plain unsynced lyrics.
//! 2. **Syllable/word forced alignment** with full acoustic debug telemetry
//!    (per-syllable confidence, attention activity curve, and Needleman–Wunsch
//!    chunk assignment diagnostics).

use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures_util::StreamExt;
use gstreamer as gst;
use gstreamer::prelude::*;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::error::{HushError, Result};
use crate::server::types::LyricLine;

const SAMPLE_RATE: usize = 16_000;

/// Cap decoded audio at 15 minutes to keep memory bounded on unusually long files.
const MAX_PCM_SAMPLES: usize = 15 * 60 * SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AlignModelId {
    #[serde(rename = "whisper-base")]
    WhisperBase,
    #[default]
    #[serde(rename = "whisper-small")]
    WhisperSmall,
}

impl AlignModelId {
    pub fn whisper_variant(self) -> crate::whisper_align::WhisperVariant {
        match self {
            Self::WhisperBase => crate::whisper_align::WhisperVariant::Base,
            Self::WhisperSmall => crate::whisper_align::WhisperVariant::Small,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::WhisperBase => "Whisper-Base DTW (INT8 · 78 MB)",
            Self::WhisperSmall => "Whisper-Small DTW (INT8 · 250 MB)",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignModelStatus {
    pub model_id: AlignModelId,
    pub ready: bool,
    pub size_bytes: u64,
    pub model_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignModelProgress {
    pub model_id: AlignModelId,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignBlockTrace {
    pub block_index: usize,
    pub line_start: usize,
    pub line_end: usize,
    pub preview: String,
    pub assigned_chunk: usize,
    pub chunk_start_ms: u64,
    pub chunk_end_ms: u64,
    pub score: f32,
    pub runner_up_chunk: Option<usize>,
    pub runner_up_score: Option<f32>,
    pub skipped_chunks_before: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignDiagnostics {
    pub algorithm: String,
    pub num_chunks: usize,
    pub num_blocks: usize,
    pub encode_ms: u64,
    pub dp_ms: u64,
    pub dtw_ms: u64,
    pub chunk_line_counts: Vec<usize>,
    pub blocks: Vec<AlignBlockTrace>,
    /// `[num_blocks][num_chunks]` Needleman–Wunsch probability matrix (`None` = outside band).
    pub score_matrix: Vec<Vec<Option<f32>>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignPartialLines {
    pub track_id: String,
    pub model_id: AlignModelId,
    pub lines: Vec<LyricLine>,
    pub committed_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AlignGranularity {
    #[default]
    Syllables,
    Words,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignedSyllableDebug {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub confidence: f32,
    pub regularized: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignedLineDebug {
    pub line_index: usize,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub window_start_ms: u64,
    pub window_end_ms: u64,
    pub greedy_transcript: String,
    pub mean_confidence: f32,
    /// Per-frame normalized attention activity curve inside `[window_start_ms, window_end_ms]`.
    pub vocal_activity: Vec<f32>,
    pub syllables: Vec<AlignedSyllableDebug>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyllableAlignDebugResult {
    pub model_id: AlignModelId,
    pub model_name: String,
    pub vocal_filter: bool,
    pub nw_refine: bool,
    pub granularity: AlignGranularity,
    pub hop_ms: u32,
    pub duration_ms: u64,
    pub elapsed_ms: u64,
    pub mean_confidence: f32,
    pub regularized_count: usize,
    pub lines: Vec<AlignedLineDebug>,
    pub aligned_lines: Vec<LyricLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<AlignDiagnostics>,
}

/// Manages cached Whisper ONNX models, lazy ONNX Runtime sessions, and per-track caches.
#[derive(Clone)]
pub struct AlignEngine {
    model_dir: PathBuf,
    http: reqwest::Client,
    whisper_states: Arc<Mutex<HashMap<AlignModelId, crate::whisper_align::WhisperState>>>,
    /// In-memory cache of `(track_id, model, nw_refine, text_hash) -> line-aligned LyricLine[]`.
    line_cache: Arc<Mutex<HashMap<String, Vec<LyricLine>>>>,
    /// Cancellation token for the currently active alignment run.
    /// Starting a new run (`begin_run`) cancels any previous run's token so rapid
    /// settings changes never clobber an in-flight cancellation.
    active_cancel: Arc<Mutex<Arc<AtomicBool>>>,
}

impl AlignEngine {
    pub fn new(app_data_dir: PathBuf, http: reqwest::Client) -> Self {
        Self {
            model_dir: app_data_dir.join("models"),
            http,
            whisper_states: Arc::new(Mutex::new(HashMap::new())),
            line_cache: Arc::new(Mutex::new(HashMap::new())),
            active_cancel: Arc::new(Mutex::new(Arc::new(AtomicBool::new(false)))),
        }
    }

    /// Cancel whichever alignment run is currently active.
    pub fn cancel(&self) {
        if let Ok(guard) = self.active_cancel.lock() {
            guard.store(true, Ordering::SeqCst);
        }
    }

    /// Start a new alignment run: immediately cancels any previous run's token
    /// and returns a fresh uncancelled token exclusively for this run.
    pub fn begin_run(&self) -> Arc<AtomicBool> {
        let fresh = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.active_cancel.lock() {
            guard.store(true, Ordering::SeqCst);
            *guard = fresh.clone();
        }
        fresh
    }

    fn current_cancel_token(&self) -> Arc<AtomicBool> {
        self.active_cancel
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)))
    }

    fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            Err(HushError::Other("Alignment cancelled.".into()))
        } else {
            Ok(())
        }
    }

    pub fn status(&self, model_id: AlignModelId) -> AlignModelStatus {
        let variant = model_id.whisper_variant();
        let enc_size = std::fs::metadata(self.model_dir.join(variant.encoder_filename()))
            .map(|m| m.len())
            .unwrap_or(0);
        let dec_size = std::fs::metadata(self.model_dir.join(variant.decoder_filename()))
            .map(|m| m.len())
            .unwrap_or(0);
        let vocab_size = std::fs::metadata(
            self.model_dir
                .join(crate::whisper_align::WHISPER_VOCAB_FILENAME),
        )
        .map(|m| m.len())
        .unwrap_or(0);
        let merges_size = std::fs::metadata(
            self.model_dir
                .join(crate::whisper_align::WHISPER_MERGES_FILENAME),
        )
        .map(|m| m.len())
        .unwrap_or(0);

        let ready = enc_size >= variant.encoder_min_bytes()
            && dec_size >= variant.decoder_min_bytes()
            && vocab_size >= 100_000
            && merges_size >= 100_000;
        let size_bytes = enc_size + dec_size + vocab_size + merges_size;
        AlignModelStatus {
            model_id,
            ready,
            size_bytes,
            model_name: model_id.display_name().to_string(),
        }
    }

    pub fn get_cached(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        nw_refine: bool,
        lines: &[String],
    ) -> Option<Vec<LyricLine>> {
        let key = align_cache_key(track_id, model_id, nw_refine, lines);
        self.line_cache.lock().ok()?.get(&key).cloned()
    }

    pub fn put_cached(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        nw_refine: bool,
        lines: &[String],
        aligned: Vec<LyricLine>,
    ) {
        let key = align_cache_key(track_id, model_id, nw_refine, lines);
        if let Ok(mut guard) = self.line_cache.lock() {
            if guard.len() >= 64 {
                guard.clear();
            }
            guard.insert(key, aligned);
        }
    }

    async fn download_asset_if_missing(
        &self,
        app: &AppHandle,
        progress_model_id: AlignModelId,
        filename: &str,
        url: &str,
        min_bytes: u64,
    ) -> Result<PathBuf> {
        let path = self.model_dir.join(filename);
        let ready = std::fs::metadata(&path)
            .map(|m| m.len() >= min_bytes)
            .unwrap_or(false);
        if ready {
            return Ok(path);
        }

        tokio::fs::create_dir_all(&self.model_dir).await?;
        let tmp_path = path.with_extension("part.tmp");

        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                model_id: progress_model_id,
                downloaded: 0,
                total: None,
                stage: "downloading".to_string(),
                detail: None,
            },
        );

        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| HushError::Other(format!("Failed to download {filename}: {e}")))?;

        if !response.status().is_success() {
            return Err(HushError::Other(format!(
                "Download of {filename} failed with HTTP {}",
                response.status()
            )));
        }

        let total = response.content_length();
        let mut file = tokio::fs::File::create(&tmp_path).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded: u64 = 0;
        let mut last_emit: u64 = 0;

        let cancel = self.current_cancel_token();
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(HushError::Other("Alignment cancelled.".into()));
            }
            let bytes = chunk.map_err(|e| {
                HushError::Other(format!("Download stream for {filename} failed: {e}"))
            })?;
            file.write_all(&bytes).await?;
            downloaded += bytes.len() as u64;
            if downloaded - last_emit >= 512 * 1024 {
                last_emit = downloaded;
                let _ = app.emit(
                    "align://model-progress",
                    AlignModelProgress {
                        model_id: progress_model_id,
                        downloaded,
                        total,
                        stage: "downloading".to_string(),
                        detail: None,
                    },
                );
            }
        }
        file.flush().await?;
        drop(file);
        tokio::fs::rename(&tmp_path, &path).await?;
        Ok(path)
    }

    /// Download all 4 Whisper timestamped ONNX & tokenizer assets if missing.
    pub async fn ensure_whisper_models(
        &self,
        app: &AppHandle,
        model_id: AlignModelId,
    ) -> Result<crate::whisper_align::WhisperAssetPaths> {
        let variant = model_id.whisper_variant();
        let vocab = self
            .download_asset_if_missing(
                app,
                model_id,
                crate::whisper_align::WHISPER_VOCAB_FILENAME,
                crate::whisper_align::WHISPER_VOCAB_URL,
                100_000,
            )
            .await?;
        let merges = self
            .download_asset_if_missing(
                app,
                model_id,
                crate::whisper_align::WHISPER_MERGES_FILENAME,
                crate::whisper_align::WHISPER_MERGES_URL,
                100_000,
            )
            .await?;
        let encoder = self
            .download_asset_if_missing(
                app,
                model_id,
                variant.encoder_filename(),
                variant.encoder_url(),
                variant.encoder_min_bytes(),
            )
            .await?;
        let decoder = self
            .download_asset_if_missing(
                app,
                model_id,
                variant.decoder_filename(),
                variant.decoder_url(),
                variant.decoder_min_bytes(),
            )
            .await?;

        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                model_id,
                downloaded: 1,
                total: Some(1),
                stage: "ready".to_string(),
                detail: None,
            },
        );
        Ok(crate::whisper_align::WhisperAssetPaths {
            variant,
            encoder,
            decoder,
            vocab,
            merges,
        })
    }

    fn prepare_pcm_blocking(&self, audio_uri: &str, vocal_filter: bool) -> Result<Vec<f32>> {
        let mut pcm = decode_pcm_16k(audio_uri)?;
        if pcm.len() < SAMPLE_RATE / 2 {
            return Err(HushError::Other(
                "Decoded audio is too short to align.".into(),
            ));
        }
        if vocal_filter {
            apply_vocal_bandpass(&mut pcm);
        }
        Ok(pcm)
    }

    fn with_whisper_state<T>(
        &self,
        paths: &crate::whisper_align::WhisperAssetPaths,
        f: impl FnOnce(&mut crate::whisper_align::WhisperState) -> Result<T>,
    ) -> Result<T> {
        let key = paths.variant.model_id();
        let mut guard = self
            .whisper_states
            .lock()
            .map_err(|_| HushError::Other("Whisper session lock poisoned.".into()))?;
        if let std::collections::hash_map::Entry::Vacant(entry) = guard.entry(key) {
            let env = shared_ort_env()?;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 6))
                .unwrap_or(4);
            let encoder = Session::builder(env)
                .map_err(|e| HushError::Other(format!("Whisper encoder builder failed: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| HushError::Other(format!("Whisper encoder opt failed: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| HushError::Other(format!("Whisper encoder threads failed: {e}")))?
                .commit_from_file(&paths.encoder)
                .map_err(|e| HushError::Other(format!("Failed to load Whisper encoder: {e}")))?;
            let decoder = Session::builder(env)
                .map_err(|e| HushError::Other(format!("Whisper decoder builder failed: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| HushError::Other(format!("Whisper decoder opt failed: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| HushError::Other(format!("Whisper decoder threads failed: {e}")))?
                .commit_from_file(&paths.decoder)
                .map_err(|e| HushError::Other(format!("Failed to load Whisper decoder: {e}")))?;
            let tokenizer =
                crate::whisper_align::WhisperTokenizer::load(&paths.vocab, &paths.merges)?;
            entry.insert(crate::whisper_align::WhisperState {
                variant: paths.variant,
                encoder,
                decoder,
                tokenizer,
            });
        }
        let state = guard
            .get_mut(&key)
            .ok_or_else(|| HushError::Other("Whisper state unavailable.".into()))?;
        f(state)
    }

    /// Run Whisper line-by-line forced alignment on `audio_uri` for `plain_lines`.
    #[allow(clippy::too_many_arguments)]
    pub fn align_lines_blocking(
        &self,
        app: Option<&AppHandle>,
        track_id: &str,
        model_id: AlignModelId,
        whisper_paths: &crate::whisper_align::WhisperAssetPaths,
        audio_uri: &str,
        plain_lines: &[String],
        nw_refine: bool,
        cancel: &AtomicBool,
    ) -> Result<Vec<LyricLine>> {
        Self::check_cancelled(cancel)?;
        let non_empty: Vec<String> = plain_lines
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if non_empty.is_empty() {
            return Err(HushError::Other("No lyric lines to align.".into()));
        }

        let pcm = self.prepare_pcm_blocking(audio_uri, false)?;
        Self::check_cancelled(cancel)?;

        if let Some(app_handle) = app {
            let _ = app_handle.emit(
                "align://model-progress",
                AlignModelProgress {
                    model_id,
                    downloaded: 0,
                    total: None,
                    stage: "aligning".to_string(),
                    detail: None,
                },
            );
        }

        self.with_whisper_state(whisper_paths, |ws| {
            Self::check_cancelled(cancel)?;
            crate::whisper_align::whisper_align_lines(
                ws,
                &pcm,
                &non_empty,
                nw_refine,
                cancel,
                |done, total, detail| {
                    if let Some(app_handle) = app {
                        let _ = app_handle.emit(
                            "align://model-progress",
                            AlignModelProgress {
                                model_id,
                                downloaded: done as u64,
                                total: Some(total as u64),
                                stage: "aligning".to_string(),
                                detail: Some(detail.to_string()),
                            },
                        );
                    }
                },
                |partial_lines, committed_count| {
                    if let Some(app_handle) = app {
                        let _ = app_handle.emit(
                            "align://partial-lines",
                            AlignPartialLines {
                                track_id: track_id.to_string(),
                                model_id,
                                lines: partial_lines,
                                committed_count,
                            },
                        );
                    }
                },
            )
        })
    }

    /// Run Whisper syllable/word forced alignment with full debug telemetry.
    #[allow(clippy::too_many_arguments)]
    pub fn align_syllables_blocking(
        &self,
        app: Option<&AppHandle>,
        track_id: &str,
        model_id: AlignModelId,
        whisper_paths: &crate::whisper_align::WhisperAssetPaths,
        audio_uri: &str,
        timed_lines: &[LyricLine],
        granularity: AlignGranularity,
        vocal_filter: bool,
        nw_refine: bool,
        cancel: &AtomicBool,
    ) -> Result<SyllableAlignDebugResult> {
        Self::check_cancelled(cancel)?;
        if timed_lines.is_empty() {
            return Err(HushError::Other("No timed lines to align.".into()));
        }

        let pcm = self.prepare_pcm_blocking(audio_uri, vocal_filter)?;
        Self::check_cancelled(cancel)?;

        if let Some(app_handle) = app {
            let _ = app_handle.emit(
                "align://model-progress",
                AlignModelProgress {
                    model_id,
                    downloaded: 0,
                    total: None,
                    stage: "aligning".to_string(),
                    detail: None,
                },
            );
        }

        self.with_whisper_state(whisper_paths, |ws| {
            Self::check_cancelled(cancel)?;
            crate::whisper_align::whisper_align_syllables_debug(
                ws,
                &pcm,
                timed_lines,
                granularity,
                vocal_filter,
                nw_refine,
                cancel,
                |done, total, detail| {
                    if let Some(app_handle) = app {
                        let _ = app_handle.emit(
                            "align://model-progress",
                            AlignModelProgress {
                                model_id,
                                downloaded: done as u64,
                                total: Some(total as u64),
                                stage: "aligning".to_string(),
                                detail: Some(detail.to_string()),
                            },
                        );
                    }
                },
                |partial_lines, committed_count| {
                    if let Some(app_handle) = app {
                        let _ = app_handle.emit(
                            "align://partial-lines",
                            AlignPartialLines {
                                track_id: track_id.to_string(),
                                model_id,
                                lines: partial_lines,
                                committed_count,
                            },
                        );
                    }
                },
            )
        })
    }
}

static ORT_ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> =
    OnceLock::new();

fn shared_ort_env() -> Result<&'static ort::environment::Environment> {
    let res = ORT_ENV.get_or_init(|| ort::init().build().map_err(|e| e.to_string()));
    res.as_ref()
        .map_err(|e| HushError::Other(format!("ONNX environment init failed: {e}")))
}

fn align_cache_key(
    track_id: &str,
    model_id: AlignModelId,
    nw_refine: bool,
    lines: &[String],
) -> String {
    let mut hash: u64 = 14695981039346656037;
    for line in lines {
        for b in line.trim().as_bytes() {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(1099511628211);
        }
        hash ^= b'\n' as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    format!(
        "{track_id}:{model_id:?}:{}:{hash:016x}",
        if nw_refine { "nw" } else { "fast" }
    )
}

/// 2nd-order Butterworth high-pass (120 Hz) + low-pass (4200 Hz) vocal focus filter.
/// Strips sub-bass/kick drums and cymbal fizz while keeping vocal formants & consonants.
fn apply_vocal_bandpass(pcm: &mut [f32]) {
    let fs = SAMPLE_RATE as f64;
    apply_biquad(pcm, butterworth_highpass(120.0, fs));
    apply_biquad(pcm, butterworth_lowpass(4200.0, fs));
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

fn butterworth_highpass(fc: f64, fs: f64) -> Biquad {
    let w0 = 2.0 * PI * fc / fs;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / std::f64::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    Biquad {
        b0: ((1.0 + cos_w0) * 0.5) / a0,
        b1: -(1.0 + cos_w0) / a0,
        b2: ((1.0 + cos_w0) * 0.5) / a0,
        a1: (-2.0 * cos_w0) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

fn butterworth_lowpass(fc: f64, fs: f64) -> Biquad {
    let w0 = 2.0 * PI * fc / fs;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / std::f64::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    Biquad {
        b0: ((1.0 - cos_w0) * 0.5) / a0,
        b1: (1.0 - cos_w0) / a0,
        b2: ((1.0 - cos_w0) * 0.5) / a0,
        a1: (-2.0 * cos_w0) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

fn apply_biquad(samples: &mut [f32], q: Biquad) {
    let (mut z1, mut z2) = (0.0f64, 0.0f64);
    for s in samples.iter_mut() {
        let x = *s as f64;
        let y = q.b0 * x + z1;
        z1 = q.b1 * x - q.a1 * y + z2;
        z2 = q.b2 * x - q.a2 * y;
        *s = y as f32;
    }
}

/// Decode any GStreamer-readable URI (local file or HTTP stream) into 16 kHz mono f32 PCM.
fn decode_pcm_16k(uri: &str) -> Result<Vec<f32>> {
    let _ = gst::init();
    let pipeline = gst::Pipeline::new();
    let decode = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri)
        .build()
        .map_err(|e| HushError::Other(format!("uridecodebin failed: {e}")))?;
    let convert = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| HushError::Other(format!("audioconvert failed: {e}")))?;
    let resample = gst::ElementFactory::make("audioresample")
        .build()
        .map_err(|e| HushError::Other(format!("audioresample failed: {e}")))?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "F32LE")
        .field("channels", 1i32)
        .field("rate", SAMPLE_RATE as i32)
        .build();
    let filter = gst::ElementFactory::make("capsfilter")
        .property("caps", &caps)
        .build()
        .map_err(|e| HushError::Other(format!("capsfilter failed: {e}")))?;
    let sink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .build()
        .map_err(|e| HushError::Other(format!("fakesink failed: {e}")))?;

    pipeline
        .add_many([&decode, &convert, &resample, &filter, &sink])
        .map_err(|e| HushError::Other(e.to_string()))?;
    gst::Element::link_many([&convert, &resample, &filter, &sink])
        .map_err(|e| HushError::Other(e.to_string()))?;

    let convert_weak = convert.downgrade();
    decode.connect_pad_added(move |_src, src_pad| {
        let Some(convert) = convert_weak.upgrade() else {
            return;
        };
        if let Some(caps) = src_pad.current_caps() {
            if let Some(s) = caps.structure(0) {
                if !s.name().starts_with("audio/") {
                    return;
                }
            }
        }
        if let Some(sink_pad) = convert.static_pad("sink") {
            if !sink_pad.is_linked() {
                let _ = src_pad.link(&sink_pad);
            }
        }
    });

    let pcm_acc: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::with_capacity(SAMPLE_RATE * 180)));
    let pcm_probe = Arc::clone(&pcm_acc);
    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if let Some(buffer) = info.buffer() {
            if let Ok(map) = buffer.map_readable() {
                if let Ok(mut guard) = pcm_probe.lock() {
                    if guard.len() < MAX_PCM_SAMPLES {
                        for &bytes in map.as_slice().as_chunks::<4>().0 {
                            guard.push(f32::from_le_bytes(bytes));
                            if guard.len() >= MAX_PCM_SAMPLES {
                                break;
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
        .map_err(|e| HushError::Other(format!("Failed to start audio decode pipeline: {e}")))?;

    if let Some(bus) = pipeline.bus() {
        for msg in bus.iter_timed(gst::ClockTime::from_seconds(60)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break,
                gst::MessageView::Error(err) => {
                    let _ = pipeline.set_state(gst::State::Null);
                    return Err(HushError::Other(format!(
                        "Audio decode error: {}",
                        err.error()
                    )));
                }
                _ => {}
            }
        }
    }
    let _ = pipeline.set_state(gst::State::Null);

    let pcm = pcm_acc
        .lock()
        .map_err(|_| HushError::Other("PCM buffer lock poisoned.".into()))?
        .clone();
    Ok(pcm)
}

fn fold_latin(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'ç' | 'Ç' => 'C',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'ñ' | 'Ñ' => 'N',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ý' | 'ÿ' | 'Ý' => 'Y',
        '’' | '‘' | '`' => '\'',
        other => other.to_ascii_uppercase(),
    }
}

/// Split a single word into natural orthographic syllables while preserving
/// exact punctuation and capitalization.
pub fn split_word_to_syllables(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let is_vowel = |c: char| matches!(fold_latin(c), 'A' | 'E' | 'I' | 'O' | 'U' | 'Y');
    let is_alpha = |c: char| fold_latin(c).is_ascii_alphabetic();

    // Find vowel nuclei indices (contiguous vowel clusters).
    let mut nuclei: Vec<(usize, usize)> = Vec::new();
    let mut idx = 0;
    while idx < chars.len() {
        if is_vowel(chars[idx]) {
            let start = idx;
            while idx < chars.len() && is_vowel(chars[idx]) {
                idx += 1;
            }
            nuclei.push((start, idx));
        } else {
            idx += 1;
        }
    }

    // Drop silent trailing 'e' nucleus (e.g. "like", "make", "time") if another nucleus precedes it.
    if nuclei.len() > 1 {
        let last_alpha = chars.iter().rposition(|&c| is_alpha(c));
        if let (Some(la), Some(&(ns, ne))) = (last_alpha, nuclei.last()) {
            if ne - ns == 1 && ns == la && fold_latin(chars[ns]) == 'E' {
                // Keep "-le" after consonant (e.g. "lit-tle", "peo-ple").
                let is_consonant_le =
                    ns >= 2 && fold_latin(chars[ns - 1]) == 'L' && !is_vowel(chars[ns - 2]);
                if !is_consonant_le {
                    nuclei.pop();
                }
            }
        }
    }

    if nuclei.len() <= 1 {
        return vec![word.to_string()];
    }

    let mut cut_points = Vec::with_capacity(nuclei.len() - 1);
    for pair in nuclei.windows(2) {
        let prev_end = pair[0].1;
        let next_start = pair[1].0;
        let gap = next_start.saturating_sub(prev_end);
        let cut = match gap {
            0 => next_start,
            1 => prev_end, // V-CV (e.g. "o-ver", "con-fi-dent")
            2 => {
                // Keep common onset clusters together (e.g. "th", "ch", "sh", "tr", "pr", "bl").
                let c0 = fold_latin(chars[prev_end]);
                let c1 = fold_latin(chars[prev_end + 1]);
                let cluster = matches!(
                    (c0, c1),
                    ('T' | 'C' | 'S' | 'P' | 'W', 'H')
                        | ('B' | 'C' | 'D' | 'F' | 'G' | 'P' | 'T', 'R')
                        | ('B' | 'C' | 'F' | 'G' | 'P' | 'S', 'L')
                );
                if cluster {
                    prev_end
                } else {
                    prev_end + 1
                }
            }
            _ => prev_end + 1,
        };
        cut_points.push(cut);
    }

    let mut out = Vec::with_capacity(cut_points.len() + 1);
    let mut start = 0;
    for cut in cut_points {
        if cut > start && cut < chars.len() {
            out.push(chars[start..cut].iter().collect());
            start = cut;
        }
    }
    if start < chars.len() {
        out.push(chars[start..].iter().collect());
    }
    out
}

/// Split a lyric line into either words or syllables, preserving trailing spaces
/// on word boundaries so joining `units` reconstructs the original line.
pub(crate) fn split_line_into_units(line: &str, granularity: AlignGranularity) -> Vec<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut units = Vec::new();
    for (w_idx, word) in words.iter().enumerate() {
        let trailing = if w_idx + 1 < words.len() { " " } else { "" };
        match granularity {
            AlignGranularity::Words => units.push(format!("{word}{trailing}")),
            AlignGranularity::Syllables => {
                let mut syls = split_word_to_syllables(word);
                if let Some(last) = syls.last_mut() {
                    last.push_str(trailing);
                }
                units.extend(syls);
            }
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syllable_splitter_handles_common_english_words() {
        assert_eq!(
            split_word_to_syllables("confident"),
            vec!["con", "fi", "dent"]
        );
        assert_eq!(split_word_to_syllables("little"), vec!["lit", "tle"]);
        assert_eq!(split_word_to_syllables("like,"), vec!["like,"]);
    }
}
