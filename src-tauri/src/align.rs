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

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use gstreamer as gst;
use gstreamer::prelude::*;
#[cfg(target_os = "linux")]
use libloading::Library;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

use crate::error::{HushError, Result};
use crate::server::types::{LyricLine, LyricSyllable};

const SAMPLE_RATE: usize = 16_000;
const ALIGN_CACHE_SCHEMA_VERSION: &str = "v2";
const VOCAL_MODEL_FILENAME: &str = "htdemucs.onnx";
const VOCAL_MODEL_URL: &str =
    "https://huggingface.co/StemSplitio/htdemucs-onnx/resolve/main/htdemucs.onnx";
const VOCAL_CPU_MODEL_MIN_BYTES: u64 = 300_000_000;
const VOCAL_CPU_MODEL_SHA256: &str =
    "68d0bf16428ef66e692cdff8a9ccf28f1ef3f69440d57e58605a4cc55fcc5e74";
const VOCAL_GPU_MODEL_FILENAME: &str = "htdemucs_core.onnx";
const VOCAL_GPU_MODEL_URL: &str =
    "https://huggingface.co/t4t2k1m/metronitor-htdemucs-coreml/resolve/main/htdemucs_core.onnx";
const VOCAL_GPU_MODEL_MIN_BYTES: u64 = 160_000_000;
const VOCAL_GPU_MODEL_SHA256: &str =
    "dc8666f142743b2421a45d33272552eac744052d26f3f1782452eccb0ea786fd";
const ALIGN_DISK_CACHE_MAX_FILES: usize = 4096;
const ALIGN_CACHE_PRUNE_INTERVAL: usize = 32;
const WHISPER_IDLE_TTL: Duration = Duration::from_secs(180);

/// Cap decoded audio at 15 minutes to keep memory bounded on unusually long files.
const MAX_PCM_SAMPLES: usize = 15 * 60 * SAMPLE_RATE;
const MAX_STEREO_PCM_SAMPLES: usize = 15 * 60 * 44_100 * 2;

#[derive(Debug, Clone)]
pub struct VocalModelPaths {
    pub cpu_model: PathBuf,
    pub gpu_model: Option<PathBuf>,
    gpu_provider: Option<VocalGpuProvider>,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
enum VocalGpuProvider {
    Cuda,
    DirectMl,
}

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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignedSyllableDebug {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub confidence: f32,
    pub regularized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

struct WhisperCacheSlot {
    states: HashMap<AlignModelId, crate::whisper_align::WhisperState>,
    generation: u64,
}

/// Manages cached Whisper ONNX models, lazy ONNX Runtime sessions, and
/// two-tier (RAM + persistent disk) canonical word-level alignment caches.
#[derive(Clone)]
pub struct AlignEngine {
    model_dir: PathBuf,
    cache_dir: PathBuf,
    http: reqwest::Client,
    whisper_states: Arc<Mutex<WhisperCacheSlot>>,
    /// In-memory cache of canonical `Words`-granularity `SyllableAlignDebugResult`,
    /// keyed by `(schema, track_id, model, nw_refine, vocal_filter, vocal_separation, text_hash)`.
    /// Lines, Words, and Syllables outputs are all derived from this single entry.
    result_cache: Arc<Mutex<HashMap<String, SyllableAlignDebugResult>>>,
    /// Cancellation token for the currently active alignment run.
    /// Starting a new run (`begin_run`) cancels any previous run's token so rapid
    /// settings changes never clobber an in-flight cancellation.
    active_cancel: Arc<Mutex<Arc<AtomicBool>>>,
    disk_writes: Arc<AtomicUsize>,
}

impl AlignEngine {
    pub fn new(app_data_dir: PathBuf, http: reqwest::Client) -> Self {
        Self {
            model_dir: app_data_dir.join("models"),
            cache_dir: app_data_dir.join("align-cache"),
            http,
            whisper_states: Arc::new(Mutex::new(WhisperCacheSlot {
                states: HashMap::new(),
                generation: 0,
            })),
            result_cache: Arc::new(Mutex::new(HashMap::new())),
            active_cancel: Arc::new(Mutex::new(Arc::new(AtomicBool::new(false)))),
            disk_writes: Arc::new(AtomicUsize::new(0)),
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

    /// Look up a cached canonical `Words` alignment result in RAM, falling back
    /// to persistent disk cache (`<app_data_dir>/align-cache/<key>.json`).
    pub fn get_cached_result(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        nw_refine: bool,
        vocal_filter: bool,
        vocal_separation: bool,
        lines: &[String],
    ) -> Option<SyllableAlignDebugResult> {
        let key = align_cache_key(
            track_id,
            model_id,
            nw_refine,
            vocal_filter,
            vocal_separation,
            lines,
        );
        if let Some(hit) = self.result_cache.lock().ok()?.get(&key).cloned() {
            return Some(hit);
        }
        let disk_path = self.cache_dir.join(format!("{key}.json"));
        let bytes = std::fs::read(&disk_path).ok()?;
        match serde_json::from_slice::<SyllableAlignDebugResult>(&bytes) {
            Ok(parsed) => {
                if let Ok(mut guard) = self.result_cache.lock() {
                    if guard.len() >= 64 {
                        guard.clear();
                    }
                    guard.insert(key, parsed.clone());
                }
                Some(parsed)
            }
            Err(_) => {
                // Corrupt or incompatible cache entry — remove so it gets regenerated.
                let _ = std::fs::remove_file(&disk_path);
                None
            }
        }
    }

    /// Persist a canonical `Words` alignment result into RAM and disk cache.
    #[allow(clippy::too_many_arguments)]
    pub fn put_cached_result(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        nw_refine: bool,
        vocal_filter: bool,
        vocal_separation: bool,
        lines: &[String],
        canonical_words: &SyllableAlignDebugResult,
    ) {
        let key = align_cache_key(
            track_id,
            model_id,
            nw_refine,
            vocal_filter,
            vocal_separation,
            lines,
        );
        if let Ok(mut guard) = self.result_cache.lock() {
            if guard.len() >= 64 {
                guard.clear();
            }
            guard.insert(key.clone(), canonical_words.clone());
        }
        if std::fs::create_dir_all(&self.cache_dir).is_ok() {
            if let Ok(json) = serde_json::to_vec(canonical_words) {
                let tmp_path = self.cache_dir.join(format!("{key}.json.tmp"));
                let final_path = self.cache_dir.join(format!("{key}.json"));
                if std::fs::write(&tmp_path, json).is_ok() {
                    let _ = std::fs::rename(&tmp_path, &final_path);
                    let writes = self.disk_writes.fetch_add(1, Ordering::Relaxed) + 1;
                    if writes.is_multiple_of(ALIGN_CACHE_PRUNE_INTERVAL) {
                        prune_disk_cache(&self.cache_dir, ALIGN_DISK_CACHE_MAX_FILES);
                    }
                }
            }
        }
    }

    /// Convenience lookup for line-only alignment (derived from canonical cached words).
    pub fn get_cached_lines(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        nw_refine: bool,
        vocal_separation: bool,
        lines: &[String],
    ) -> Option<Vec<LyricLine>> {
        let cached = self.get_cached_result(
            track_id,
            model_id,
            nw_refine,
            false,
            vocal_separation,
            lines,
        )?;
        Some(debug_result_to_lines(&cached))
    }

    async fn download_asset_if_missing(
        &self,
        app: &AppHandle,
        progress_model_id: AlignModelId,
        filename: &str,
        url: &str,
        min_bytes: u64,
        expected_sha256: &str,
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
        let tmp_for_hash = tmp_path.clone();
        let digest = tauri::async_runtime::spawn_blocking(move || sha256_file(&tmp_for_hash))
            .await
            .map_err(|e| HushError::Other(e.to_string()))??;
        if digest != expected_sha256 {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(HushError::Other(format!(
                "Checksum mismatch for {filename} (expected {expected_sha256}, got {digest})."
            )));
        }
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
                crate::whisper_align::WHISPER_VOCAB_SHA256,
            )
            .await?;
        let merges = self
            .download_asset_if_missing(
                app,
                model_id,
                crate::whisper_align::WHISPER_MERGES_FILENAME,
                crate::whisper_align::WHISPER_MERGES_URL,
                100_000,
                crate::whisper_align::WHISPER_MERGES_SHA256,
            )
            .await?;
        let encoder = self
            .download_asset_if_missing(
                app,
                model_id,
                variant.encoder_filename(),
                variant.encoder_url(),
                variant.encoder_min_bytes(),
                variant.encoder_sha256(),
            )
            .await?;
        let decoder = self
            .download_asset_if_missing(
                app,
                model_id,
                variant.decoder_filename(),
                variant.decoder_url(),
                variant.decoder_min_bytes(),
                variant.decoder_sha256(),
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

    async fn ensure_vocal_model_asset(
        &self,
        app: &AppHandle,
        model_id: AlignModelId,
        filename: &str,
        url: &str,
        min_bytes: u64,
        expected_sha256: &str,
    ) -> Result<PathBuf> {
        let path = self
            .download_asset_if_missing(app, model_id, filename, url, min_bytes, expected_sha256)
            .await?;
        let already_verified = VERIFIED_VOCAL_MODELS
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .map_err(|_| HushError::Other("Vocal model verification lock poisoned.".into()))?
            .contains(&path);
        if !already_verified {
            let path_for_hash = path.clone();
            let digest = tauri::async_runtime::spawn_blocking(move || sha256_file(&path_for_hash))
                .await
                .map_err(|e| HushError::Other(e.to_string()))??;
            if digest != expected_sha256 {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(HushError::Other(format!(
                    "The downloaded {filename} model failed its SHA-256 integrity check. Please retry."
                )));
            }
            VERIFIED_VOCAL_MODELS
                .get_or_init(|| Mutex::new(HashSet::new()))
                .lock()
                .map_err(|_| HushError::Other("Vocal model verification lock poisoned.".into()))?
                .insert(path.clone());
        }
        Ok(path)
    }

    pub async fn ensure_vocal_models(
        &self,
        app: &AppHandle,
        model_id: AlignModelId,
    ) -> Result<VocalModelPaths> {
        register_gpu_provider_libraries(app)?;
        let cpu_model = self
            .ensure_vocal_model_asset(
                app,
                model_id,
                VOCAL_MODEL_FILENAME,
                VOCAL_MODEL_URL,
                VOCAL_CPU_MODEL_MIN_BYTES,
                VOCAL_CPU_MODEL_SHA256,
            )
            .await?;
        let gpu_provider = available_vocal_gpu_provider();
        let gpu_model = if gpu_provider.is_some() {
            match self
                .ensure_vocal_model_asset(
                    app,
                    model_id,
                    VOCAL_GPU_MODEL_FILENAME,
                    VOCAL_GPU_MODEL_URL,
                    VOCAL_GPU_MODEL_MIN_BYTES,
                    VOCAL_GPU_MODEL_SHA256,
                )
                .await
            {
                Ok(path) => Some(path),
                Err(err) if err.to_string().to_ascii_lowercase().contains("cancel") => {
                    return Err(err);
                }
                Err(err) => {
                    log::warn!("Could not prepare GPU HTDemucs model ({err}); using CPU");
                    None
                }
            }
        } else {
            None
        };
        Ok(VocalModelPaths {
            cpu_model,
            gpu_model,
            gpu_provider,
        })
    }

    fn prepare_pcm_blocking(
        &self,
        audio_uri: &str,
        vocal_filter: bool,
        vocal_models: Option<&VocalModelPaths>,
        app: Option<&AppHandle>,
        model_id: AlignModelId,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<f32>> {
        let mut pcm = if let Some(models) = vocal_models {
            separate_vocals_16k(audio_uri, models, app, model_id, cancel)?
        } else {
            decode_pcm_16k(audio_uri)?
        };
        if pcm.len() < SAMPLE_RATE / 2 {
            return Err(HushError::Other(
                "Decoded audio is too short to align.".into(),
            ));
        }
        if vocal_filter && vocal_models.is_none() {
            apply_vocal_bandpass(&mut pcm);
        }
        Ok(pcm)
    }

    fn schedule_whisper_idle_eviction(&self, generation: u64) {
        let states = Arc::clone(&self.whisper_states);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(WHISPER_IDLE_TTL).await;
                if let Ok(mut guard) = states.lock() {
                    if guard.generation == generation {
                        guard.states.clear();
                    }
                }
            });
        }
    }

    fn with_whisper_state<T>(
        &self,
        paths: &crate::whisper_align::WhisperAssetPaths,
        f: impl FnOnce(&mut crate::whisper_align::WhisperState) -> Result<T>,
    ) -> Result<T> {
        let key = paths.variant.model_id();
        let (result, generation) = {
            let mut guard = self
                .whisper_states
                .lock()
                .map_err(|_| HushError::Other("Whisper session lock poisoned.".into()))?;
            if !guard.states.contains_key(&key) {
                // Keep at most one Whisper model loaded in RAM at a time.
                guard.states.clear();
                shared_ort_env()?;
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get().clamp(2, 6))
                    .unwrap_or(4);
                let encoder = Session::builder()
                    .map_err(|e| HushError::Other(format!("Whisper encoder builder failed: {e}")))?
                    .with_optimization_level(GraphOptimizationLevel::Level3)
                    .map_err(|e| HushError::Other(format!("Whisper encoder opt failed: {e}")))?
                    .with_intra_threads(threads)
                    .map_err(|e| HushError::Other(format!("Whisper encoder threads failed: {e}")))?
                    .commit_from_file(&paths.encoder)
                    .map_err(|e| {
                        HushError::Other(format!("Failed to load Whisper encoder: {e}"))
                    })?;
                let decoder = Session::builder()
                    .map_err(|e| HushError::Other(format!("Whisper decoder builder failed: {e}")))?
                    .with_optimization_level(GraphOptimizationLevel::Level3)
                    .map_err(|e| HushError::Other(format!("Whisper decoder opt failed: {e}")))?
                    .with_intra_threads(threads)
                    .map_err(|e| HushError::Other(format!("Whisper decoder threads failed: {e}")))?
                    .commit_from_file(&paths.decoder)
                    .map_err(|e| {
                        HushError::Other(format!("Failed to load Whisper decoder: {e}"))
                    })?;
                let tokenizer =
                    crate::whisper_align::WhisperTokenizer::load(&paths.vocab, &paths.merges)?;
                guard.states.insert(
                    key,
                    crate::whisper_align::WhisperState {
                        variant: paths.variant,
                        encoder,
                        decoder,
                        tokenizer,
                    },
                );
            }
            guard.generation = guard.generation.wrapping_add(1);
            let gen = guard.generation;
            let state = guard
                .states
                .get_mut(&key)
                .ok_or_else(|| HushError::Other("Whisper state unavailable.".into()))?;
            (f(state), gen)
        };
        self.schedule_whisper_idle_eviction(generation);
        result
    }

    /// Run Whisper line-by-line forced alignment on `audio_uri` for `plain_lines`,
    /// caching the canonical word-level result so switching to Words/Syllables or
    /// opening the debug studio is an instant cache hit.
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
        vocal_models: Option<&VocalModelPaths>,
        cancel: &Arc<AtomicBool>,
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

        let seed_lines: Vec<LyricLine> = non_empty
            .iter()
            .map(|text| LyricLine {
                start_ms: 0,
                end_ms: None,
                text: text.clone(),
                syllables: None,
                background: None,
                opposite_aligned: false,
                is_background: false,
            })
            .collect();

        let pcm =
            self.prepare_pcm_blocking(audio_uri, false, vocal_models, app, model_id, cancel)?;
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

        let canonical = self.with_whisper_state(whisper_paths, |ws| {
            Self::check_cancelled(cancel)?;
            crate::whisper_align::whisper_align_syllables_debug(
                ws,
                &pcm,
                &seed_lines,
                None,
                false,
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
        })?;

        self.put_cached_result(
            track_id,
            model_id,
            nw_refine,
            false,
            vocal_models.is_some(),
            &non_empty,
            &canonical,
        );
        Ok(debug_result_to_lines(&canonical))
    }

    /// Run Whisper syllable/word forced alignment with full debug telemetry,
    /// caching the canonical word-level result and projecting to `granularity`.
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
        vocal_separation: bool,
        vocal_models: Option<&VocalModelPaths>,
        nw_refine: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<SyllableAlignDebugResult> {
        Self::check_cancelled(cancel)?;
        if timed_lines.is_empty() {
            return Err(HushError::Other("No timed lines to align.".into()));
        }

        let plain_lines: Vec<String> = timed_lines.iter().map(|l| l.text.clone()).collect();
        let pcm = self.prepare_pcm_blocking(
            audio_uri,
            vocal_filter,
            vocal_models,
            app,
            model_id,
            cancel,
        )?;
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

        let canonical = self.with_whisper_state(whisper_paths, |ws| {
            Self::check_cancelled(cancel)?;
            crate::whisper_align::whisper_align_syllables_debug(
                ws,
                &pcm,
                timed_lines,
                Some(granularity),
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
        })?;

        self.put_cached_result(
            track_id,
            model_id,
            nw_refine,
            vocal_filter,
            vocal_separation,
            &plain_lines,
            &canonical,
        );
        Ok(project_debug_result(&canonical, granularity))
    }
}

static ORT_ENV: OnceLock<()> = OnceLock::new();
static VERIFIED_VOCAL_MODELS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static VOCAL_GPU_PROVIDER_DISABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn shared_ort_env() -> Result<()> {
    ORT_ENV.get_or_init(|| {
        ort::init().commit();
    });
    Ok(())
}

#[allow(unused_variables)]
pub fn register_gpu_provider_libraries(app: &AppHandle) -> Result<()> {
    shared_ort_env()?;
    let env = match ort::environment::Environment::current() {
        Ok(env) => env,
        Err(err) => {
            log::warn!("Could not initialize ONNX environment for GPU providers: {err}");
            return Ok(());
        }
    };
    let resource_dir = match app.path().resource_dir() {
        Ok(path) => path,
        Err(err) => {
            log::warn!("Could not locate app resources for GPU providers: {err}");
            return Ok(());
        }
    };
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf));

    #[cfg(target_os = "windows")]
    let (registration_name, filename) = ("DML", "onnxruntime_providers_dml.dll");
    #[cfg(target_os = "linux")]
    let (registration_name, filename) = ("CUDA", "libonnxruntime_providers_cuda.so");
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (resource_dir, executable_dir);

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let candidates = [
            resource_dir.join("onnxruntime").join(filename),
            resource_dir.join(filename),
            executable_dir
                .as_ref()
                .map(|dir| dir.join(filename))
                .unwrap_or_default(),
        ];
        if let Some(path) = candidates.iter().find(|path| path.is_file()) {
            if let Err(err) = env.register_ep_library(registration_name, path) {
                log::warn!("Could not register ONNX {registration_name} provider: {err}");
            }
        }
    }
    Ok(())
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(1099511628211);
    }
}

fn align_cache_key(
    track_id: &str,
    model_id: AlignModelId,
    nw_refine: bool,
    vocal_filter: bool,
    vocal_separation: bool,
    lines: &[String],
) -> String {
    let mut hash: u64 = 14695981039346656037;
    fnv1a_update(&mut hash, ALIGN_CACHE_SCHEMA_VERSION.as_bytes());
    fnv1a_update(&mut hash, b"|");
    fnv1a_update(&mut hash, track_id.as_bytes());
    fnv1a_update(&mut hash, b"|");
    fnv1a_update(
        &mut hash,
        match model_id {
            AlignModelId::WhisperBase => b"whisper-base",
            AlignModelId::WhisperSmall => b"whisper-small",
        },
    );
    fnv1a_update(&mut hash, if nw_refine { b"|nw" } else { b"|fast" });
    fnv1a_update(&mut hash, if vocal_filter { b"|bp" } else { b"|raw" });
    fnv1a_update(
        &mut hash,
        if vocal_separation {
            b"|demucs"
        } else {
            b"|mixed"
        },
    );
    fnv1a_update(&mut hash, b"|");
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        fnv1a_update(&mut hash, trimmed.as_bytes());
        fnv1a_update(&mut hash, b"\n");
    }
    format!("{ALIGN_CACHE_SCHEMA_VERSION}-{hash:016x}")
}

fn prune_disk_cache(cache_dir: &std::path::Path, max_files: usize) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(mtime, _)| *mtime);
    let remove_count = files.len() - max_files;
    for (_, path) in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

/// Strip word/syllable spans from a canonical cached alignment to produce line-only lyrics.
pub fn debug_result_to_lines(base: &SyllableAlignDebugResult) -> Vec<LyricLine> {
    base.aligned_lines
        .iter()
        .map(|l| LyricLine {
            start_ms: l.start_ms,
            end_ms: l.end_ms,
            text: l.text.clone(),
            syllables: None,
            background: l.background.clone(),
            opposite_aligned: l.opposite_aligned,
            is_background: l.is_background,
        })
        .collect()
}

pub(crate) fn distribute_units_proportionally(
    units: &[String],
    start_ms: u64,
    end_ms: u64,
    confidence: f32,
    regularized: bool,
) -> Vec<AlignedSyllableDebug> {
    if units.is_empty() {
        return Vec::new();
    }
    let span = end_ms.saturating_sub(start_ms).max(units.len() as u64 * 25) as f64;
    let weights: Vec<f64> = units
        .iter()
        .map(|u| u.chars().filter(|c| c.is_alphanumeric()).count().max(1) as f64)
        .collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
    let mut out = Vec::with_capacity(units.len());
    let mut acc = 0.0f64;
    for (unit, w) in units.iter().zip(weights) {
        let s = start_ms + ((acc / total_w) * span).round() as u64;
        acc += w;
        let e = start_ms + ((acc / total_w) * span).round() as u64;
        out.push(AlignedSyllableDebug {
            text: unit.clone(),
            start_ms: s,
            end_ms: e.max(s + 25),
            confidence,
            regularized,
        });
    }
    out
}

/// Project a canonical `Words`-granularity debug result into `Words` or `Syllables`
/// without re-running Whisper inference.
pub fn project_debug_result(
    base_words: &SyllableAlignDebugResult,
    granularity: AlignGranularity,
) -> SyllableAlignDebugResult {
    if granularity == base_words.granularity {
        return base_words.clone();
    }
    let mut projected = base_words.clone();
    projected.granularity = granularity;
    if granularity == AlignGranularity::Words {
        return projected;
    }

    let mut total_conf = 0.0f64;
    let mut total_syls = 0usize;
    let mut regularized_count = 0usize;

    for (debug_line, aligned_line) in projected
        .lines
        .iter_mut()
        .zip(projected.aligned_lines.iter_mut())
    {
        let mut syl_debugs = Vec::new();
        for w in &debug_line.syllables {
            let mut parts = split_line_into_units(&w.text, AlignGranularity::Syllables);
            if w.text.ends_with(' ') {
                if let Some(last) = parts.last_mut() {
                    if !last.ends_with(' ') {
                        last.push(' ');
                    }
                }
            }
            if parts.len() <= 1 {
                syl_debugs.push(w.clone());
            } else {
                syl_debugs.extend(distribute_units_proportionally(
                    &parts,
                    w.start_ms,
                    w.end_ms,
                    w.confidence,
                    w.regularized,
                ));
            }
        }
        let line_conf = if syl_debugs.is_empty() {
            0.0
        } else {
            syl_debugs.iter().map(|s| s.confidence).sum::<f32>() / (syl_debugs.len() as f32)
        };
        for s in &syl_debugs {
            total_conf += s.confidence as f64;
            total_syls += 1;
            if s.regularized {
                regularized_count += 1;
            }
        }
        let is_bg = aligned_line.is_background;
        let out_syls: Vec<LyricSyllable> = syl_debugs
            .iter()
            .map(|s| LyricSyllable {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                text: s.text.clone(),
                is_background: is_bg,
            })
            .collect();
        debug_line.mean_confidence = line_conf;
        debug_line.syllables = syl_debugs;
        aligned_line.syllables = if out_syls.is_empty() {
            None
        } else {
            Some(out_syls)
        };
    }

    projected.mean_confidence = if total_syls > 0 {
        (total_conf / total_syls as f64) as f32
    } else {
        0.0
    };
    projected.regularized_count = regularized_count;
    projected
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

fn sha256_file(path: &std::path::Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(target_os = "linux")]
fn cuda_runtime_available() -> bool {
    // The ONNX Runtime CUDA provider requires CUDA 13 and cuDNN 9 at runtime.
    // Check these loader names before downloading the GPU-only model.
    // Most Linux distros only ship the unversioned `libcudnn.so` symlink in
    // `-dev` packages, while runtime installs provide `libcudnn.so.9`.
    unsafe {
        Library::new("libcudart.so.13").is_ok()
            && (Library::new("libcudnn.so.9").is_ok() || Library::new("libcudnn.so").is_ok())
            && Library::new("libcublas.so.13").is_ok()
            && Library::new("libcublasLt.so.13").is_ok()
            && Library::new("libcurand.so.10").is_ok()
    }
}

fn available_vocal_gpu_provider() -> Option<VocalGpuProvider> {
    if VOCAL_GPU_PROVIDER_DISABLED.load(Ordering::Relaxed) {
        return None;
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let env = ort::environment::Environment::current().ok()?;
        #[cfg(target_os = "windows")]
        let provider_name = "DmlExecutionProvider";
        #[cfg(target_os = "linux")]
        {
            if !cuda_runtime_available() {
                return None;
            }
        }
        #[cfg(target_os = "linux")]
        let provider_name = "CUDAExecutionProvider";
        if env.devices().any(|device| {
            device.ep().ok() == Some(provider_name)
                && device.hardware_device().ty() == ort::memory::DeviceType::GPU
        }) {
            #[cfg(target_os = "windows")]
            return Some(VocalGpuProvider::DirectMl);
            #[cfg(target_os = "linux")]
            return Some(VocalGpuProvider::Cuda);
        }
    }
    None
}

fn gpu_vocal_separator_config(
    model_path: &std::path::Path,
    provider: VocalGpuProvider,
    threads: usize,
) -> charon_audio::SeparatorConfig {
    let mut config = charon_audio::SeparatorConfig::htdemucs_split(model_path)
        .with_shifts(1)
        .with_progress(false);
    config.model.contract = charon_audio::ModelContract::DemucsSplit {
        mix: "mix".to_string(),
        spec: "mag".to_string(),
        time: "wave".to_string(),
        spec_out: "spec".to_string(),
    };
    config.model.onnx.intra_threads = Some(threads);
    config.model.onnx.execution_provider = match provider {
        VocalGpuProvider::Cuda => charon_audio::ExecutionProvider::Cuda,
        VocalGpuProvider::DirectMl => charon_audio::ExecutionProvider::DirectMl,
    };
    config
}

fn new_gpu_vocal_separator(
    model_path: &std::path::Path,
    provider: VocalGpuProvider,
    threads: usize,
) -> Result<charon_audio::Separator> {
    charon_audio::Separator::new(gpu_vocal_separator_config(model_path, provider, threads))
        .map_err(|e| HushError::Other(format!("Could not initialize GPU HTDemucs: {e}")))
}

fn new_cpu_vocal_separator(
    model_path: &std::path::Path,
    threads: usize,
) -> Result<charon_audio::Separator> {
    let mut config = charon_audio::SeparatorConfig::htdemucs(model_path)
        .with_shifts(1)
        .with_progress(false);
    config.model.onnx.intra_threads = Some(threads);
    charon_audio::Separator::new(config)
        .map_err(|e| HushError::Other(format!("Could not load CPU HTDemucs model: {e}")))
}

fn vocal_separation_control(
    app: Option<&AppHandle>,
    model_id: AlignModelId,
    cancel: &Arc<AtomicBool>,
    provider: &str,
) -> charon_audio::Control {
    let cancel_token = charon_audio::CancelToken::new();
    let progress_cancel = cancel_token.clone();
    let alignment_cancel = Arc::clone(cancel);
    let progress_app = app.cloned();
    let progress_provider = provider.to_string();
    charon_audio::Control::new()
        .with_cancel(cancel_token)
        .with_progress(move |progress| {
            if alignment_cancel.load(Ordering::Relaxed) {
                progress_cancel.cancel();
            }
            if let Some(app) = progress_app.as_ref() {
                let _ = app.emit(
                    "align://model-progress",
                    AlignModelProgress {
                        model_id,
                        downloaded: progress.done as u64,
                        total: Some(progress.total as u64),
                        stage: "separating".to_string(),
                        detail: Some(format!(
                            "Separating vocals on {progress_provider}… {}/{} audio windows",
                            progress.done, progress.total
                        )),
                    },
                );
            }
        })
}

fn run_vocal_separation(
    separator: &charon_audio::Separator,
    audio: &charon_audio::AudioBuffer,
    sink: &mut VocalsOnlySink,
    control: &charon_audio::Control,
) -> charon_audio::Result<()> {
    let mut source = charon_audio::stream::BufferSource::new(audio);
    separator.separate_stream(&mut source, sink, control)
}

fn separate_vocals_16k(
    audio_uri: &str,
    models: &VocalModelPaths,
    app: Option<&AppHandle>,
    model_id: AlignModelId,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<f32>> {
    AlignEngine::check_cancelled(cancel)?;
    let interleaved = decode_pcm_44100_stereo(audio_uri)?;
    AlignEngine::check_cancelled(cancel)?;
    let frames = interleaved.len() / 2;
    if frames < 22_050 {
        return Err(HushError::Other(
            "Decoded audio is too short to separate vocals.".into(),
        ));
    }
    let data = ndarray::Array2::from_shape_vec((frames, 2), interleaved)
        .map_err(|e| HushError::Other(format!("Could not prepare stereo audio: {e}")))?
        .reversed_axes()
        .to_owned();
    let audio = charon_audio::AudioBuffer::new(data, 44_100);
    shared_ort_env()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4);
    let (separator, provider_name, using_gpu) =
        if let (Some(path), Some(provider)) = (models.gpu_model.as_deref(), models.gpu_provider) {
            match new_gpu_vocal_separator(path, provider, threads) {
                Ok(separator) => {
                    let provider_name = separator.provider().to_string();
                    (separator, provider_name, true)
                }
                Err(err) => {
                    VOCAL_GPU_PROVIDER_DISABLED.store(true, Ordering::Relaxed);
                    log::warn!("GPU vocal separation unavailable ({err}); falling back to CPU");
                    (
                        new_cpu_vocal_separator(&models.cpu_model, threads)?,
                        "CPU fallback".to_string(),
                        false,
                    )
                }
            }
        } else {
            (
                new_cpu_vocal_separator(&models.cpu_model, threads)?,
                "CPU".to_string(),
                false,
            )
        };

    let control = vocal_separation_control(app, model_id, cancel, &provider_name);
    let mut sink = VocalsOnlySink::default();
    let mut separation_result = run_vocal_separation(&separator, &audio, &mut sink, &control);
    if let Err(err) = separation_result {
        AlignEngine::check_cancelled(cancel)?;
        if !using_gpu {
            return Err(HushError::Other(format!(
                "HTDemucs vocal separation failed: {err}"
            )));
        }

        VOCAL_GPU_PROVIDER_DISABLED.store(true, Ordering::Relaxed);
        log::warn!("GPU vocal inference failed ({err}); retrying with CPU");
        drop(separator);
        let cpu_separator = new_cpu_vocal_separator(&models.cpu_model, threads)?;
        sink = VocalsOnlySink::default();
        let cpu_control = vocal_separation_control(app, model_id, cancel, "CPU fallback");
        separation_result = run_vocal_separation(&cpu_separator, &audio, &mut sink, &cpu_control);
        if let Err(cpu_err) = separation_result {
            AlignEngine::check_cancelled(cancel)?;
            return Err(HushError::Other(format!(
                "HTDemucs vocal separation failed on GPU ({err}) and CPU fallback ({cpu_err})"
            )));
        }
    }
    AlignEngine::check_cancelled(cancel)?;
    drop(audio);
    let vocals = sink.into_audio_buffer()?;
    let mono = vocals
        .convert_channels(1)
        .and_then(|buffer| buffer.resample(SAMPLE_RATE as u32))
        .map_err(|e| HushError::Other(format!("Could not prepare separated vocals: {e}")))?;
    Ok(mono.data.row(0).to_vec())
}

#[derive(Default)]
struct VocalsOnlySink {
    vocals_stem_index: Option<usize>,
    sample_rate: u32,
    channels: usize,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl VocalsOnlySink {
    fn into_audio_buffer(self) -> Result<charon_audio::AudioBuffer> {
        let frames = self.left.len();
        if self.channels != 2 || frames == 0 || self.right.len() != frames {
            return Err(HushError::Other(
                "HTDemucs returned an incomplete stereo vocals stem.".into(),
            ));
        }
        let mut data = Vec::with_capacity(frames * 2);
        data.extend(self.left);
        data.extend(self.right);
        let audio = ndarray::Array2::from_shape_vec((2, frames), data)
            .map_err(|e| HushError::Other(format!("Could not assemble vocals stem: {e}")))?;
        Ok(charon_audio::AudioBuffer::new(audio, self.sample_rate))
    }
}

impl charon_audio::StemSink for VocalsOnlySink {
    fn begin(
        &mut self,
        stems: &[String],
        channels: usize,
        sample_rate: u32,
    ) -> charon_audio::Result<()> {
        self.vocals_stem_index = stems.iter().position(|stem| stem == "vocals");
        self.channels = channels;
        self.sample_rate = sample_rate;
        if self.vocals_stem_index.is_none() || channels != 2 {
            return Err(charon_audio::CharonError::InvalidConfig(
                "HTDemucs must provide a stereo vocals stem.".into(),
            ));
        }
        Ok(())
    }

    fn write(
        &mut self,
        stem: usize,
        block: ndarray::ArrayView2<'_, f32>,
    ) -> charon_audio::Result<()> {
        if Some(stem) == self.vocals_stem_index {
            self.left.extend(block.row(0).iter().copied());
            self.right.extend(block.row(1).iter().copied());
        }
        Ok(())
    }
}

/// Decode any GStreamer-readable URI (local file or HTTP stream) into 16 kHz mono f32 PCM.
pub(crate) fn decode_pcm_16k(uri: &str) -> Result<Vec<f32>> {
    decode_pcm_f32(uri, SAMPLE_RATE, 1, MAX_PCM_SAMPLES)
}

fn decode_pcm_44100_stereo(uri: &str) -> Result<Vec<f32>> {
    decode_pcm_f32(uri, 44_100, 2, MAX_STEREO_PCM_SAMPLES)
}

fn decode_pcm_f32(
    uri: &str,
    sample_rate: usize,
    channels: usize,
    max_samples: usize,
) -> Result<Vec<f32>> {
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
        .field("channels", channels as i32)
        .field("rate", sample_rate as i32)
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

    let pcm_acc: Arc<Mutex<Vec<f32>>> =
        Arc::new(Mutex::new(Vec::with_capacity(sample_rate * channels * 180)));
    let reached_max = Arc::new(AtomicBool::new(false));
    let pcm_probe = Arc::clone(&pcm_acc);
    let reached_probe = Arc::clone(&reached_max);
    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if reached_probe.load(Ordering::Relaxed) {
            return gst::PadProbeReturn::Drop;
        }
        if let Some(buffer) = info.buffer() {
            if let Ok(map) = buffer.map_readable() {
                if let Ok(mut guard) = pcm_probe.lock() {
                    if guard.len() < max_samples {
                        let remaining = max_samples - guard.len();
                        let chunks = map.as_slice().as_chunks::<4>().0;
                        let take = chunks.len().min(remaining);
                        guard.extend(chunks[..take].iter().map(|&b| f32::from_le_bytes(b)));
                    }
                    if guard.len() >= max_samples {
                        reached_probe.store(true, Ordering::Release);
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
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if reached_max.load(Ordering::Acquire) || Instant::now() >= deadline {
                break;
            }
            if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(50)) {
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
    }
    let _ = pipeline.set_state(gst::State::Null);

    let mut guard = pcm_acc
        .lock()
        .map_err(|_| HushError::Other("PCM buffer lock poisoned.".into()))?;
    Ok(std::mem::take(&mut *guard))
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
    fn vocals_sink_discards_other_stems_and_preserves_stereo_order() {
        let mut sink = VocalsOnlySink::default();
        charon_audio::StemSink::begin(
            &mut sink,
            &[
                "drums".to_string(),
                "vocals".to_string(),
                "other".to_string(),
            ],
            2,
            44_100,
        )
        .expect("valid HTDemucs stem layout");
        let non_vocals = ndarray::Array2::from_shape_vec((2, 2), vec![9.0, 9.0, 9.0, 9.0])
            .expect("valid test block");
        let vocal_block = ndarray::Array2::from_shape_vec((2, 2), vec![0.1, 0.2, 0.3, 0.4])
            .expect("valid test block");
        charon_audio::StemSink::write(&mut sink, 0, non_vocals.view()).expect("non-vocal block");
        charon_audio::StemSink::write(&mut sink, 1, vocal_block.view()).expect("vocal block");

        let vocals = sink.into_audio_buffer().expect("complete vocals stem");
        assert_eq!(vocals.data.row(0).to_vec(), vec![0.1, 0.2]);
        assert_eq!(vocals.data.row(1).to_vec(), vec![0.3, 0.4]);
    }

    #[test]
    fn gpu_vocal_model_uses_split_export_tensor_names() {
        let config = gpu_vocal_separator_config(
            std::path::Path::new("htdemucs_core.onnx"),
            VocalGpuProvider::DirectMl,
            4,
        );
        assert_eq!(
            config.model.onnx.execution_provider,
            charon_audio::ExecutionProvider::DirectMl
        );
        assert_eq!(
            config.model.sources,
            vec!["drums", "bass", "other", "vocals"]
        );
        assert!(matches!(
            config.model.contract,
            charon_audio::ModelContract::DemucsSplit {
                mix,
                spec,
                time,
                spec_out,
            } if mix == "mix" && spec == "mag" && time == "wave" && spec_out == "spec"
        ));
    }

    #[test]
    fn syllable_splitter_handles_common_english_words() {
        assert_eq!(
            split_word_to_syllables("confident"),
            vec!["con", "fi", "dent"]
        );
        assert_eq!(split_word_to_syllables("little"), vec!["lit", "tle"]);
        assert_eq!(split_word_to_syllables("like,"), vec!["like,"]);
    }

    #[test]
    fn alignment_cache_persists_to_disk_and_projects_granularities() {
        let dir =
            std::env::temp_dir().join(format!("hush-align-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let lines = vec!["Confident little line".to_string()];
        let sample = SyllableAlignDebugResult {
            model_id: AlignModelId::WhisperSmall,
            model_name: AlignModelId::WhisperSmall.display_name().to_string(),
            vocal_filter: false,
            nw_refine: true,
            granularity: AlignGranularity::Words,
            hop_ms: 20,
            duration_ms: 3000,
            elapsed_ms: 420,
            mean_confidence: 0.85,
            regularized_count: 0,
            lines: vec![AlignedLineDebug {
                line_index: 0,
                text: lines[0].clone(),
                start_ms: 100,
                end_ms: 1900,
                window_start_ms: 0,
                window_end_ms: 2000,
                greedy_transcript: "(Whisper Cross-Attention DTW)".to_string(),
                mean_confidence: 0.85,
                vocal_activity: vec![0.1, 0.9],
                syllables: vec![
                    AlignedSyllableDebug {
                        text: "Confident ".to_string(),
                        start_ms: 100,
                        end_ms: 1000,
                        confidence: 0.9,
                        regularized: false,
                    },
                    AlignedSyllableDebug {
                        text: "little ".to_string(),
                        start_ms: 1000,
                        end_ms: 1500,
                        confidence: 0.8,
                        regularized: false,
                    },
                    AlignedSyllableDebug {
                        text: "line".to_string(),
                        start_ms: 1500,
                        end_ms: 1900,
                        confidence: 0.85,
                        regularized: false,
                    },
                ],
            }],
            aligned_lines: vec![LyricLine {
                start_ms: 100,
                end_ms: Some(1900),
                text: lines[0].clone(),
                syllables: Some(vec![
                    LyricSyllable {
                        start_ms: 100,
                        end_ms: 1000,
                        text: "Confident ".to_string(),
                        is_background: false,
                    },
                    LyricSyllable {
                        start_ms: 1000,
                        end_ms: 1500,
                        text: "little ".to_string(),
                        is_background: false,
                    },
                    LyricSyllable {
                        start_ms: 1500,
                        end_ms: 1900,
                        text: "line".to_string(),
                        is_background: false,
                    },
                ]),
                background: None,
                opposite_aligned: false,
                is_background: false,
            }],
            diagnostics: None,
        };

        let engine1 = AlignEngine::new(dir.clone(), reqwest::Client::new());
        engine1.put_cached_result(
            "track-1",
            AlignModelId::WhisperSmall,
            true,
            false,
            false,
            &lines,
            &sample,
        );

        // Fresh engine instance (empty RAM cache) must hit from disk.
        let engine2 = AlignEngine::new(dir.clone(), reqwest::Client::new());
        let hit = engine2
            .get_cached_result(
                "track-1",
                AlignModelId::WhisperSmall,
                true,
                false,
                false,
                &lines,
            )
            .expect("disk cache hit");
        assert_eq!(hit.granularity, AlignGranularity::Words);

        // Switching NW refine or model must miss.
        assert!(engine2
            .get_cached_result(
                "track-1",
                AlignModelId::WhisperSmall,
                false,
                false,
                false,
                &lines
            )
            .is_none());
        assert!(engine2
            .get_cached_result(
                "track-1",
                AlignModelId::WhisperBase,
                true,
                false,
                false,
                &lines
            )
            .is_none());
        assert!(engine2
            .get_cached_result(
                "track-1",
                AlignModelId::WhisperSmall,
                true,
                false,
                true,
                &lines
            )
            .is_none());

        // Projecting Words -> Syllables splits "Confident " + "little " + "line" into 6 syllables.
        let syl_proj = project_debug_result(&hit, AlignGranularity::Syllables);
        assert_eq!(syl_proj.granularity, AlignGranularity::Syllables);
        let texts: Vec<&str> = syl_proj.lines[0]
            .syllables
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(texts, vec!["Con", "fi", "dent ", "lit", "tle ", "line"]);

        // Deriving line-only output strips syllables cleanly.
        let line_only = engine2
            .get_cached_lines("track-1", AlignModelId::WhisperSmall, true, false, &lines)
            .expect("cached lines");
        assert_eq!(line_only.len(), 1);
        assert!(line_only[0].syllables.is_none());
        assert_eq!(line_only[0].start_ms, 100);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
