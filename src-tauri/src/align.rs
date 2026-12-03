//! Local ML forced alignment for lyrics using ONNX Runtime (`ort`) CTC models.
//!
//! Supports two downloadable INT8 ONNX models:
//! - `mms-300m-fa` (`romara-labs/mms-300m-1130-forced-aligner-ONNX`, ~356 MB):
//!   Meta's 300M-parameter Massively Multilingual Speech Forced Aligner (1,130+
//!   languages, 31-token CTC vocab, high resistance to background music & rap).
//! - `wav2vec2-base` (`onnx-community/wav2vec2-base-960h-ONNX`, ~95 MB):
//!   Lightweight English Wav2Vec2-Base-960h (32-token CTC vocab, fast on CPU).
//!
//! Provides both:
//! 1. **Line-by-line global CTC forced alignment** for plain unsynced lyrics.
//! 2. **Independent windowed syllable/word CTC alignment** with full acoustic
//!    debug telemetry (greedy CTC transcript, vocal activity curve, per-syllable
//!    confidence, and fast-rap regularization).

use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use futures_util::StreamExt;
use gstreamer as gst;
use gstreamer::prelude::*;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::error::{HushError, Result};
use crate::server::types::{LyricLine, LyricSyllable};

const SAMPLE_RATE: usize = 16_000;
/// Wav2Vec2 / MMS CNN feature extractor stride is 320 samples (20 ms/frame at 16 kHz).
const FRAME_HOP_SAMPLES: usize = 320;
const FRAME_MS: f64 = 20.0;
const BLANK_ID: usize = 0;

/// 25s core + 2.5s overlap on each side = 30s inference windows.
const CHUNK_CORE_SAMPLES: usize = 25 * SAMPLE_RATE;
const CHUNK_OVERLAP_SAMPLES: usize = 2_500 * (SAMPLE_RATE / 1000);

/// Cap decoded audio at 15 minutes to keep memory bounded on unusually long files.
const MAX_PCM_SAMPLES: usize = 15 * 60 * SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AlignModelId {
    #[default]
    #[serde(rename = "wav2vec2-base")]
    Wav2Vec2Base,
    #[serde(rename = "wav2vec2-large-lv60")]
    Wav2Vec2LargeLv60,
    #[serde(rename = "wav2vec2-base-fp32")]
    Wav2Vec2BaseFp32,
    #[serde(rename = "mms-300m-fa")]
    Mms300mFa,
    #[serde(rename = "whisper-base")]
    WhisperBase,
    #[serde(rename = "whisper-small")]
    WhisperSmall,
}

impl AlignModelId {
    pub fn whisper_variant(self) -> Option<crate::whisper_align::WhisperVariant> {
        match self {
            Self::WhisperBase => Some(crate::whisper_align::WhisperVariant::Base),
            Self::WhisperSmall => Some(crate::whisper_align::WhisperVariant::Small),
            _ => None,
        }
    }

    pub fn is_whisper(self) -> bool {
        self.whisper_variant().is_some()
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Wav2Vec2Base => "Wav2Vec2-Base 960h (INT8 · 95 MB)",
            Self::Wav2Vec2LargeLv60 => "Wav2Vec2-Large LV60 (INT8 · 355 MB)",
            Self::Wav2Vec2BaseFp32 => "Wav2Vec2-Base 960h (FP32 · 378 MB)",
            Self::Mms300mFa => "MMS-300M Forced Aligner (INT8 · 356 MB)",
            Self::WhisperBase => "Whisper-Base DTW (INT8 · 78 MB)",
            Self::WhisperSmall => "Whisper-Small DTW (INT8 · 250 MB)",
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Wav2Vec2Base => "wav2vec2-base-960h-int8.onnx",
            Self::Wav2Vec2LargeLv60 => "wav2vec2-large-960h-lv60-self-q8.onnx",
            Self::Wav2Vec2BaseFp32 => "wav2vec2-base-960h-fp32.onnx",
            Self::Mms300mFa => "mms-300m-1130-forced-aligner-q8.onnx",
            Self::WhisperBase => crate::whisper_align::WhisperVariant::Base.encoder_filename(),
            Self::WhisperSmall => crate::whisper_align::WhisperVariant::Small.encoder_filename(),
        }
    }

    fn url(self) -> &'static str {
        match self {
            Self::Wav2Vec2Base => {
                "https://huggingface.co/onnx-community/wav2vec2-base-960h-ONNX/resolve/main/onnx/model_int8.onnx"
            }
            Self::Wav2Vec2LargeLv60 => {
                "https://huggingface.co/linandrea/wav2vec2-large-960h-lv60-self-onnx/resolve/main/onnx/model_quantized.onnx"
            }
            Self::Wav2Vec2BaseFp32 => {
                "https://huggingface.co/onnx-community/wav2vec2-base-960h-ONNX/resolve/main/onnx/model.onnx"
            }
            Self::Mms300mFa => {
                "https://huggingface.co/romara-labs/mms-300m-1130-forced-aligner-ONNX/resolve/main/model.q8.onnx"
            }
            Self::WhisperBase => crate::whisper_align::WhisperVariant::Base.encoder_url(),
            Self::WhisperSmall => crate::whisper_align::WhisperVariant::Small.encoder_url(),
        }
    }

    fn vocab_size(self) -> usize {
        match self {
            Self::Wav2Vec2Base | Self::Wav2Vec2LargeLv60 | Self::Wav2Vec2BaseFp32 => 32,
            Self::Mms300mFa => 31,
            Self::WhisperBase | Self::WhisperSmall => 51865,
        }
    }

    fn min_valid_bytes(self) -> u64 {
        match self {
            Self::Wav2Vec2Base => 10_000_000,
            Self::Wav2Vec2LargeLv60 | Self::Wav2Vec2BaseFp32 | Self::Mms300mFa => 100_000_000,
            Self::WhisperBase => crate::whisper_align::WhisperVariant::Base.encoder_min_bytes(),
            Self::WhisperSmall => crate::whisper_align::WhisperVariant::Small.encoder_min_bytes(),
        }
    }

    fn space_id(self) -> Option<usize> {
        match self {
            Self::Wav2Vec2Base | Self::Wav2Vec2LargeLv60 | Self::Wav2Vec2BaseFp32 => Some(4), // '|'
            Self::Mms300mFa | Self::WhisperBase | Self::WhisperSmall => None,
        }
    }

    fn char_to_id(self, ch: char) -> Option<usize> {
        let folded = fold_latin(ch);
        match self {
            Self::WhisperBase | Self::WhisperSmall => None,
            Self::Wav2Vec2Base | Self::Wav2Vec2LargeLv60 | Self::Wav2Vec2BaseFp32 => match folded {
                'E' => Some(5),
                'T' => Some(6),
                'A' => Some(7),
                'O' => Some(8),
                'N' => Some(9),
                'I' => Some(10),
                'H' => Some(11),
                'S' => Some(12),
                'R' => Some(13),
                'D' => Some(14),
                'L' => Some(15),
                'U' => Some(16),
                'M' => Some(17),
                'W' => Some(18),
                'C' => Some(19),
                'F' => Some(20),
                'G' => Some(21),
                'Y' => Some(22),
                'P' => Some(23),
                'B' => Some(24),
                'V' => Some(25),
                'K' => Some(26),
                '\'' => Some(27),
                'X' => Some(28),
                'J' => Some(29),
                'Q' => Some(30),
                'Z' => Some(31),
                _ => None,
            },
            Self::Mms300mFa => match folded {
                'A' => Some(4),
                'I' => Some(5),
                'E' => Some(6),
                'N' => Some(7),
                'O' => Some(8),
                'U' => Some(9),
                'T' => Some(10),
                'S' => Some(11),
                'R' => Some(12),
                'M' => Some(13),
                'K' => Some(14),
                'L' => Some(15),
                'D' => Some(16),
                'G' => Some(17),
                'H' => Some(18),
                'Y' => Some(19),
                'B' => Some(20),
                'P' => Some(21),
                'W' => Some(22),
                'C' => Some(23),
                'V' => Some(24),
                'J' => Some(25),
                'Z' => Some(26),
                'F' => Some(27),
                '\'' => Some(28),
                'Q' => Some(29),
                'X' => Some(30),
                _ => None,
            },
        }
    }

    fn id_to_char(self, id: usize) -> Option<char> {
        match self {
            Self::WhisperBase | Self::WhisperSmall => None,
            Self::Wav2Vec2Base | Self::Wav2Vec2LargeLv60 | Self::Wav2Vec2BaseFp32 => match id {
                4 => Some(' '),
                5 => Some('e'),
                6 => Some('t'),
                7 => Some('a'),
                8 => Some('o'),
                9 => Some('n'),
                10 => Some('i'),
                11 => Some('h'),
                12 => Some('s'),
                13 => Some('r'),
                14 => Some('d'),
                15 => Some('l'),
                16 => Some('u'),
                17 => Some('m'),
                18 => Some('w'),
                19 => Some('c'),
                20 => Some('f'),
                21 => Some('g'),
                22 => Some('y'),
                23 => Some('p'),
                24 => Some('b'),
                25 => Some('v'),
                26 => Some('k'),
                27 => Some('\''),
                28 => Some('x'),
                29 => Some('j'),
                30 => Some('q'),
                31 => Some('z'),
                _ => None,
            },
            Self::Mms300mFa => match id {
                4 => Some('a'),
                5 => Some('i'),
                6 => Some('e'),
                7 => Some('n'),
                8 => Some('o'),
                9 => Some('u'),
                10 => Some('t'),
                11 => Some('s'),
                12 => Some('r'),
                13 => Some('m'),
                14 => Some('k'),
                15 => Some('l'),
                16 => Some('d'),
                17 => Some('g'),
                18 => Some('h'),
                19 => Some('y'),
                20 => Some('b'),
                21 => Some('p'),
                22 => Some('w'),
                23 => Some('c'),
                24 => Some('v'),
                25 => Some('j'),
                26 => Some('z'),
                27 => Some('f'),
                28 => Some('\''),
                29 => Some('q'),
                30 => Some('x'),
                _ => None,
            },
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
    /// Per-frame `1.0 - P(<blank>)` inside `[window_start_ms, window_end_ms]` at 20 ms/frame.
    pub vocal_activity: Vec<f32>,
    pub syllables: Vec<AlignedSyllableDebug>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyllableAlignDebugResult {
    pub model_id: AlignModelId,
    pub model_name: String,
    pub vocal_filter: bool,
    pub vocal_separation: bool,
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

/// Flat row-major 50 Hz log-probability matrix `[frames, vocab_size]`.
pub struct FrameLogProbs {
    pub frames: usize,
    pub vocab_size: usize,
    pub data: Vec<f32>,
}

impl FrameLogProbs {
    #[inline]
    pub fn row(&self, t: usize) -> &[f32] {
        let off = t * self.vocab_size;
        &self.data[off..off + self.vocab_size]
    }
}

type VocalPcmCache = Arc<Mutex<Vec<(String, Vec<f32>)>>>;

/// Manages cached ONNX models, lazy ONNX Runtime sessions, and per-track caches.
#[derive(Clone)]
pub struct AlignEngine {
    model_dir: PathBuf,
    http: reqwest::Client,
    sessions: Arc<Mutex<HashMap<AlignModelId, Session>>>,
    vocal_sep_session: Arc<Mutex<Option<Session>>>,
    whisper_states: Arc<Mutex<HashMap<AlignModelId, crate::whisper_align::WhisperState>>>,
    /// Small LRU cache of `(audio_uri, isolated_16k_vocals)` so switching CTC
    /// models or re-running debug sync on the same track skips re-separation.
    vocal_pcm_cache: VocalPcmCache,
    /// In-memory cache of `(track_id, model, vocal_sep, text_hash) -> line-aligned LyricLine[]`.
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
            sessions: Arc::new(Mutex::new(HashMap::new())),
            vocal_sep_session: Arc::new(Mutex::new(None)),
            whisper_states: Arc::new(Mutex::new(HashMap::new())),
            vocal_pcm_cache: Arc::new(Mutex::new(Vec::new())),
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

    pub fn model_path(&self, model_id: AlignModelId) -> PathBuf {
        self.model_dir.join(model_id.filename())
    }

    pub fn vocal_sep_model_path(&self) -> PathBuf {
        self.model_dir.join(crate::vocal_sep::VOCAL_SEP_FILENAME)
    }

    pub fn vocal_sep_ready(&self) -> bool {
        std::fs::metadata(self.vocal_sep_model_path())
            .map(|m| m.len() >= crate::vocal_sep::VOCAL_SEP_MIN_BYTES)
            .unwrap_or(false)
    }

    pub fn status(&self, model_id: AlignModelId) -> AlignModelStatus {
        let path = self.model_path(model_id);
        let meta = std::fs::metadata(&path).ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let ready = size_bytes >= model_id.min_valid_bytes();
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
        vocal_sep: bool,
        lines: &[String],
    ) -> Option<Vec<LyricLine>> {
        let key = align_cache_key(track_id, model_id, vocal_sep, lines);
        self.line_cache.lock().ok()?.get(&key).cloned()
    }

    pub fn put_cached(
        &self,
        track_id: &str,
        model_id: AlignModelId,
        vocal_sep: bool,
        lines: &[String],
        aligned: Vec<LyricLine>,
    ) {
        let key = align_cache_key(track_id, model_id, vocal_sep, lines);
        if let Ok(mut guard) = self.line_cache.lock() {
            if guard.len() >= 64 {
                guard.clear();
            }
            guard.insert(key, aligned);
        }
    }

    /// Download `Kim_Vocal_2.onnx` (~67 MB) from HuggingFace if not already on disk.
    pub async fn ensure_vocal_sep_model(
        &self,
        app: &AppHandle,
        progress_model_id: AlignModelId,
    ) -> Result<PathBuf> {
        let path = self.vocal_sep_model_path();
        if self.vocal_sep_ready() {
            return Ok(path);
        }

        tokio::fs::create_dir_all(&self.model_dir).await?;
        let tmp_path = path.with_extension("onnx.tmp");

        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                model_id: progress_model_id,
                downloaded: 0,
                total: None,
                stage: "downloading-vocals".to_string(),
                detail: None,
            },
        );

        let response = self
            .http
            .get(crate::vocal_sep::VOCAL_SEP_URL)
            .send()
            .await
            .map_err(|e| HushError::Other(format!("Failed to download vocal separator: {e}")))?;

        if !response.status().is_success() {
            return Err(HushError::Other(format!(
                "Vocal separator download failed with HTTP {}",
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
                HushError::Other(format!("Vocal separator stream interrupted: {e}"))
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
                        stage: "downloading-vocals".to_string(),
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
        let variant = model_id
            .whisper_variant()
            .ok_or_else(|| HushError::Other("Not a Whisper alignment model.".into()))?;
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

    /// Download the requested INT8 ONNX model from HuggingFace if not already on disk.
    pub async fn ensure_model(&self, app: &AppHandle, model_id: AlignModelId) -> Result<PathBuf> {
        let path = self.model_path(model_id);
        if self.status(model_id).ready {
            return Ok(path);
        }

        tokio::fs::create_dir_all(&self.model_dir).await?;
        let tmp_path = path.with_extension("onnx.tmp");

        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                model_id,
                downloaded: 0,
                total: None,
                stage: "downloading".to_string(),
                detail: None,
            },
        );

        let response =
            self.http.get(model_id.url()).send().await.map_err(|e| {
                HushError::Other(format!("Failed to download alignment model: {e}"))
            })?;

        if !response.status().is_success() {
            return Err(HushError::Other(format!(
                "Alignment model download failed with HTTP {}",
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
                HushError::Other(format!("Alignment model stream interrupted: {e}"))
            })?;
            file.write_all(&bytes).await?;
            downloaded += bytes.len() as u64;
            if downloaded - last_emit >= 512 * 1024 {
                last_emit = downloaded;
                let _ = app.emit(
                    "align://model-progress",
                    AlignModelProgress {
                        model_id,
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
        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                model_id,
                downloaded,
                total: Some(downloaded),
                stage: "ready".to_string(),
                detail: None,
            },
        );
        Ok(path)
    }

    fn run_inference(
        &self,
        model_id: AlignModelId,
        model_path: &Path,
        pcm: &[f32],
        cancel: &AtomicBool,
    ) -> Result<FrameLogProbs> {
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| HushError::Other("Aligner session lock poisoned.".into()))?;
        if let std::collections::hash_map::Entry::Vacant(entry) = guard.entry(model_id) {
            let env = shared_ort_env()?;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 6))
                .unwrap_or(4);
            let session = Session::builder(env)
                .map_err(|e| HushError::Other(format!("ONNX session builder failed: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| HushError::Other(format!("ONNX optimization level failed: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| HushError::Other(format!("ONNX threads config failed: {e}")))?
                .commit_from_file(model_path)
                .map_err(|e| {
                    HushError::Other(format!("Failed to load ONNX alignment model: {e}"))
                })?;
            entry.insert(session);
        }
        let session = guard
            .get_mut(&model_id)
            .ok_or_else(|| HushError::Other("ONNX session unavailable.".into()))?;

        run_chunked_ctc(session, pcm, model_id.vocab_size(), cancel)
    }

    fn prepare_pcm_blocking(
        &self,
        app: Option<&AppHandle>,
        progress_model_id: AlignModelId,
        audio_uri: &str,
        vocal_sep_path: Option<&Path>,
        vocal_filter: bool,
        cancel: &AtomicBool,
    ) -> Result<Vec<f32>> {
        let mut pcm = if let Some(sep_path) = vocal_sep_path {
            if let Some(hit) = self.vocal_pcm_cache.lock().ok().and_then(|g| {
                g.iter()
                    .find(|(u, _)| u == audio_uri)
                    .map(|(_, p)| p.clone())
            }) {
                hit
            } else {
                let mut guard = self.vocal_sep_session.lock().map_err(|_| {
                    HushError::Other("Vocal separator session lock poisoned.".into())
                })?;
                if guard.is_none() {
                    let env = shared_ort_env()?;
                    let threads = std::thread::available_parallelism()
                        .map(|n| n.get().clamp(2, 6))
                        .unwrap_or(4);
                    let session = Session::builder(env)
                        .map_err(|e| {
                            HushError::Other(format!("Vocal separator session builder failed: {e}"))
                        })?
                        .with_optimization_level(GraphOptimizationLevel::Level3)
                        .map_err(|e| {
                            HushError::Other(format!("Vocal separator opt level failed: {e}"))
                        })?
                        .with_intra_threads(threads)
                        .map_err(|e| {
                            HushError::Other(format!("Vocal separator threads config failed: {e}"))
                        })?
                        .commit_from_file(sep_path)
                        .map_err(|e| {
                            HushError::Other(format!("Failed to load vocal separator ONNX: {e}"))
                        })?;
                    *guard = Some(session);
                }
                let session = guard.as_mut().ok_or_else(|| {
                    HushError::Other("Vocal separator session unavailable.".into())
                })?;
                let vocals = crate::vocal_sep::separate_vocals_16k(
                    session,
                    audio_uri,
                    cancel,
                    |done, total| {
                        if let Some(app_handle) = app {
                            let _ = app_handle.emit(
                                "align://model-progress",
                                AlignModelProgress {
                                    model_id: progress_model_id,
                                    downloaded: done as u64,
                                    total: Some(total as u64),
                                    stage: "separating".to_string(),
                                    detail: Some(format!("Vocal separation chunk {done}/{total}")),
                                },
                            );
                        }
                    },
                )?;
                if let Ok(mut cache) = self.vocal_pcm_cache.lock() {
                    if cache.len() >= 2 {
                        cache.remove(0);
                    }
                    cache.push((audio_uri.to_string(), vocals.clone()));
                }
                vocals
            }
        } else {
            decode_pcm_16k(audio_uri)?
        };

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

    /// Run global ML line-by-line forced alignment on `audio_uri` for `plain_lines`.
    #[allow(clippy::too_many_arguments)]
    pub fn align_lines_blocking(
        &self,
        app: Option<&AppHandle>,
        track_id: &str,
        model_id: AlignModelId,
        model_path: &Path,
        whisper_paths: Option<&crate::whisper_align::WhisperAssetPaths>,
        vocal_sep_path: Option<&Path>,
        audio_uri: &str,
        plain_lines: &[String],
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

        // Only apply the aggressive 120-4200 Hz bandpass when NOT using ML vocal separation;
        // Kim_Vocal_2 already isolates vocals cleanly without muffling upper vocal harmonics.
        let use_bandpass = vocal_sep_path.is_none() && !model_id.is_whisper();
        let pcm = self.prepare_pcm_blocking(
            app,
            model_id,
            audio_uri,
            vocal_sep_path,
            use_bandpass,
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

        if model_id.is_whisper() {
            let wp = whisper_paths
                .ok_or_else(|| HushError::Other("Whisper model paths missing.".into()))?;
            return self.with_whisper_state(wp, |ws| {
                Self::check_cancelled(cancel)?;
                crate::whisper_align::whisper_align_lines(
                    ws,
                    &pcm,
                    &non_empty,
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
            });
        }

        Self::check_cancelled(cancel)?;
        let log_probs = self.run_inference(model_id, model_path, &pcm, cancel)?;
        ctc_viterbi_align_lines(&log_probs, model_id, &non_empty)
    }

    /// Run independent per-line windowed syllable/word CTC forced alignment
    /// with full debug telemetry (greedy CTC transcript, vocal activity curve,
    /// per-syllable confidence, and fast-rap regularization).
    #[allow(clippy::too_many_arguments)]
    pub fn align_syllables_blocking(
        &self,
        app: Option<&AppHandle>,
        track_id: &str,
        model_id: AlignModelId,
        model_path: &Path,
        whisper_paths: Option<&crate::whisper_align::WhisperAssetPaths>,
        vocal_sep_path: Option<&Path>,
        audio_uri: &str,
        timed_lines: &[LyricLine],
        granularity: AlignGranularity,
        vocal_filter: bool,
        cancel: &AtomicBool,
    ) -> Result<SyllableAlignDebugResult> {
        Self::check_cancelled(cancel)?;
        let started = Instant::now();
        if timed_lines.is_empty() {
            return Err(HushError::Other("No timed lines to align.".into()));
        }

        let vocal_separation = vocal_sep_path.is_some();
        let pcm = self.prepare_pcm_blocking(
            app,
            model_id,
            audio_uri,
            vocal_sep_path,
            vocal_filter,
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

        if model_id.is_whisper() {
            let wp = whisper_paths
                .ok_or_else(|| HushError::Other("Whisper model paths missing.".into()))?;
            return self.with_whisper_state(wp, |ws| {
                Self::check_cancelled(cancel)?;
                crate::whisper_align::whisper_align_syllables_debug(
                    ws,
                    &pcm,
                    timed_lines,
                    granularity,
                    vocal_filter,
                    vocal_separation,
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
            });
        }

        Self::check_cancelled(cancel)?;
        let log_probs = self.run_inference(model_id, model_path, &pcm, cancel)?;
        let duration_ms = ((log_probs.frames as f64) * FRAME_MS).round() as u64;

        let mut debug_lines = Vec::with_capacity(timed_lines.len());
        let mut aligned_lines = Vec::with_capacity(timed_lines.len());
        let mut total_conf = 0.0f64;
        let mut total_syls = 0usize;
        let mut regularized_count = 0usize;

        for (i, line) in timed_lines.iter().enumerate() {
            let next_start = timed_lines.get(i + 1).map(|l| l.start_ms);
            let line_start = line.start_ms;
            let raw_end = line
                .end_ms
                .filter(|&e| e > line_start + 150)
                .or_else(|| {
                    next_start
                        .filter(|&n| n > line_start + 150)
                        .map(|n| n.min(line_start + 9_000))
                })
                .unwrap_or_else(|| (line_start + 4_500).min(duration_ms));

            // Padded search window around this line, bounded so adjacent lines
            // cannot steal each other's audio.
            let prev_start = if i > 0 {
                timed_lines[i - 1].start_ms
            } else {
                0
            };
            let win_start_ms = line_start
                .saturating_sub(350)
                .max(prev_start)
                .min(duration_ms.saturating_sub(100));
            let win_end_limit = next_start
                .map(|n| n.saturating_add(250))
                .unwrap_or(duration_ms);
            let win_end_ms = raw_end
                .saturating_add(300)
                .min(win_end_limit)
                .min(duration_ms)
                .max((win_start_ms + 200).min(duration_ms));

            let f_start = ((win_start_ms as f64) / FRAME_MS).floor() as usize;
            let f_end = (((win_end_ms as f64) / FRAME_MS).ceil() as usize)
                .min(log_probs.frames)
                .max((f_start + 1).min(log_probs.frames));

            let units = split_line_into_units(&line.text, granularity);
            let (syl_debugs, greedy_transcript, vocal_activity) = align_line_window(
                &log_probs, model_id, f_start, f_end, line_start, raw_end, &units,
            );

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

            let out_syls: Vec<LyricSyllable> = syl_debugs
                .iter()
                .map(|s| LyricSyllable {
                    start_ms: s.start_ms,
                    end_ms: s.end_ms,
                    text: s.text.clone(),
                    is_background: line.is_background,
                })
                .collect();

            let eff_start = out_syls.first().map(|s| s.start_ms).unwrap_or(line_start);
            let eff_end = out_syls.last().map(|s| s.end_ms).unwrap_or(raw_end);

            debug_lines.push(AlignedLineDebug {
                line_index: i,
                text: line.text.clone(),
                start_ms: eff_start,
                end_ms: eff_end,
                window_start_ms: ((f_start as f64) * FRAME_MS).round() as u64,
                window_end_ms: ((f_end as f64) * FRAME_MS).round() as u64,
                greedy_transcript,
                mean_confidence: line_conf,
                vocal_activity,
                syllables: syl_debugs,
            });

            aligned_lines.push(LyricLine {
                start_ms: eff_start,
                end_ms: Some(eff_end),
                text: line.text.clone(),
                syllables: if out_syls.is_empty() {
                    None
                } else {
                    Some(out_syls)
                },
                background: line.background.clone(),
                opposite_aligned: line.opposite_aligned,
                is_background: line.is_background,
            });
        }

        let mean_confidence = if total_syls > 0 {
            (total_conf / total_syls as f64) as f32
        } else {
            0.0
        };

        Ok(SyllableAlignDebugResult {
            model_id,
            model_name: model_id.display_name().to_string(),
            vocal_filter,
            vocal_separation,
            granularity,
            hop_ms: FRAME_MS as u32,
            duration_ms,
            elapsed_ms: started.elapsed().as_millis() as u64,
            mean_confidence,
            regularized_count,
            lines: debug_lines,
            aligned_lines,
            diagnostics: None,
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
    vocal_sep: bool,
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
        if vocal_sep { "vsep" } else { "raw" }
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

/// Run CTC ONNX model in overlapping 30s chunks and stitch into 50 Hz log-probabilities.
fn run_chunked_ctc(
    session: &mut Session,
    pcm: &[f32],
    expected_vocab: usize,
    cancel: &AtomicBool,
) -> Result<FrameLogProbs> {
    let total_samples = pcm.len();
    let expected_frames = total_samples / FRAME_HOP_SAMPLES;
    let mut data: Vec<f32> = Vec::with_capacity((expected_frames + 32) * expected_vocab);
    let mut frames = 0usize;

    let mut core_start = 0usize;
    while core_start < total_samples {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
        let core_end = (core_start + CHUNK_CORE_SAMPLES).min(total_samples);
        let win_start = core_start.saturating_sub(CHUNK_OVERLAP_SAMPLES);
        let win_end = (core_end + CHUNK_OVERLAP_SAMPLES).min(total_samples);

        let slice = &pcm[win_start..win_end];
        if slice.len() < 400 {
            break;
        }
        let n = slice.len() as f64;
        let mean = slice.iter().map(|&x| x as f64).sum::<f64>() / n;
        let var = slice
            .iter()
            .map(|&x| {
                let d = x as f64 - mean;
                d * d
            })
            .sum::<f64>()
            / n;
        let inv_std = 1.0 / (var + 1e-7).sqrt();

        let normalized: Vec<f32> = slice
            .iter()
            .map(|&x| ((x as f64 - mean) * inv_std) as f32)
            .collect();

        let needs_mask = session
            .inputs()
            .iter()
            .any(|i| i.name() == "attention_mask");
        let n_len = normalized.len();
        let input_tensor = Tensor::from_array(([1usize, n_len], normalized))
            .map_err(|e| HushError::Other(format!("ONNX tensor creation failed: {e}")))?;

        let outputs = if needs_mask {
            let mask_tensor = Tensor::from_array(([1usize, n_len], vec![1i64; n_len]))
                .map_err(|e| HushError::Other(format!("ONNX mask creation failed: {e}")))?;
            session
                .run(ort::inputs![
                    "input_values" => input_tensor,
                    "attention_mask" => mask_tensor,
                ])
                .map_err(|e| HushError::Other(format!("CTC ONNX inference failed: {e}")))?
        } else {
            session
                .run(ort::inputs!["input_values" => input_tensor])
                .map_err(|e| HushError::Other(format!("CTC ONNX inference failed: {e}")))?
        };

        let (shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| HushError::Other(format!("Failed to read CTC logits: {e}")))?;

        if shape.len() != 3 || shape[2] as usize != expected_vocab {
            return Err(HushError::Other(format!(
                "Unexpected CTC output shape: {shape:?} (expected vocab {expected_vocab})"
            )));
        }

        let t_frames = shape[1] as usize;
        let left_trim = (core_start - win_start) / FRAME_HOP_SAMPLES;
        let keep_frames = (core_end - core_start) / FRAME_HOP_SAMPLES;
        let right_end = (left_trim + keep_frames).min(t_frames);

        for f in left_trim..right_end {
            let offset = f * expected_vocab;
            let row = &raw[offset..offset + expected_vocab];
            push_log_softmax(row, &mut data);
            frames += 1;
        }

        core_start = core_end;
    }

    if frames == 0 {
        return Err(HushError::Other(
            "CTC model produced zero acoustic frames.".into(),
        ));
    }
    Ok(FrameLogProbs {
        frames,
        vocab_size: expected_vocab,
        data,
    })
}

#[inline]
fn push_log_softmax(logits: &[f32], out: &mut Vec<f32>) {
    let mut max_v = f32::NEG_INFINITY;
    for &v in logits {
        if v > max_v {
            max_v = v;
        }
    }
    let mut sum_exp = 0.0f32;
    for &v in logits {
        sum_exp += (v - max_v).exp();
    }
    let log_sum = max_v + sum_exp.ln();
    for &v in logits {
        out.push(v - log_sum);
    }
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

/// Tokenize text into model vocab IDs.
fn tokenize_text(text: &str, model_id: AlignModelId) -> Vec<usize> {
    let mut out = Vec::new();
    let space_id = model_id.space_id();
    let mut prev_space = true;
    for ch in text.chars() {
        if let Some(id) = model_id.char_to_id(ch) {
            out.push(id);
            prev_space = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '—' || ch == '/') && !prev_space {
            if let Some(sp) = space_id {
                out.push(sp);
            }
            prev_space = true;
        }
    }
    if let Some(sp) = space_id {
        while out.last() == Some(&sp) {
            out.pop();
        }
    }
    out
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

/// Sentinel token ID representing a penalized wildcard (`<*>`) blank state at
/// line boundaries that absorbs unlisted ad-libs, vocal chops, or noisy gaps.
const STAR_ID: usize = usize::MAX;
/// Floor for individual character log-probabilities so one buried consonant
/// cannot drag an entire line across the song.
const EMISSION_FLOOR: f32 = -8.0;
/// Penalty subtracted from a frame's best token log-prob for the `<*>` state.
const STAR_PENALTY: f32 = 1.6;

/// Core CTC Viterbi forced alignment over a contiguous frame range `[f_start, f_end)`.
///
/// `star_blank_positions` lists even CTC state indices (`0`, `2*k`, ..., `2*num_tokens`)
/// that should act as `<*>` wildcard states (absorbing both `<blank>` and unlisted
/// vocals with a small penalty).
///
/// Returns `(tok_first_frame, tok_last_frame, tok_mean_confidence)` with frame
/// indices relative to `f_start`.
fn run_ctc_viterbi_window(
    log_probs: &FrameLogProbs,
    f_start: usize,
    f_end: usize,
    tokens: &[usize],
    star_blank_positions: &[usize],
) -> Option<(Vec<usize>, Vec<usize>, Vec<f32>)> {
    let t_len = f_end.saturating_sub(f_start);
    let num_tokens = tokens.len();
    if t_len == 0 || num_tokens == 0 || num_tokens >= t_len {
        return None;
    }

    let s_len = 2 * num_tokens + 1;
    let mut state_tok = vec![BLANK_ID; s_len];
    for (i, &tok) in tokens.iter().enumerate() {
        state_tok[2 * i + 1] = tok;
    }
    for &pos in star_blank_positions {
        if pos < s_len && pos % 2 == 0 {
            state_tok[pos] = STAR_ID;
        }
    }

    let mut back = vec![0u8; t_len * s_len];
    let mut prev = vec![f32::NEG_INFINITY; s_len];
    let mut curr = vec![f32::NEG_INFINITY; s_len];

    let frame_star_lp = |row: &[f32]| -> f32 {
        let mut max_lp = row[BLANK_ID];
        for &v in row.iter().skip(1) {
            if v > max_lp {
                max_lp = v;
            }
        }
        // When a frame is mostly `<blank>` (instrumental break), `<*>` stays cheap.
        // When vocal activity is high, penalize `<*>` more so Viterbi prefers aligning
        // actual sung characters instead of hiding in `<*>` and sprinting through lines.
        let p_vocal = (1.0 - row[BLANK_ID].exp()).clamp(0.0, 1.0);
        let penalty = STAR_PENALTY + 2.5 * p_vocal;
        row[BLANK_ID].max(max_lp - penalty).max(EMISSION_FLOOR)
    };

    let emit_lp = |row: &[f32], tok: usize, star_lp: f32| -> f32 {
        if tok == STAR_ID {
            star_lp
        } else if tok == BLANK_ID {
            row[BLANK_ID].max(EMISSION_FLOOR)
        } else {
            row[tok].max(EMISSION_FLOOR)
        }
    };

    let row0 = log_probs.row(f_start);
    let star0 = frame_star_lp(row0);
    prev[0] = emit_lp(row0, state_tok[0], star0);
    if s_len > 1 {
        prev[1] = emit_lp(row0, state_tok[1], star0);
    }

    for t in 1..t_len {
        let lp = log_probs.row(f_start + t);
        let star_lp = frame_star_lp(lp);
        let row_off = t * s_len;
        curr.fill(f32::NEG_INFINITY);

        let max_s = (2 * t + 2).min(s_len);
        let min_s = s_len.saturating_sub(2 * (t_len - t) + 1);

        for s in min_s..max_s {
            let mut best = prev[s];
            let mut bp = 0u8;

            if s >= 1 && prev[s - 1] > best {
                best = prev[s - 1];
                bp = 1;
            }
            if s >= 2 && s % 2 == 1 && state_tok[s] != state_tok[s - 2] && prev[s - 2] > best {
                best = prev[s - 2];
                bp = 2;
            }

            if best.is_finite() {
                curr[s] = best + emit_lp(lp, state_tok[s], star_lp);
                back[row_off + s] = bp;
            }
        }

        std::mem::swap(&mut prev, &mut curr);
    }

    let mut s = if s_len >= 2 && prev[s_len - 2] > prev[s_len - 1] {
        s_len - 2
    } else {
        s_len - 1
    };

    let mut tok_first = vec![usize::MAX; num_tokens];
    let mut tok_last = vec![0usize; num_tokens];
    let mut tok_lp_sum = vec![0.0f32; num_tokens];
    let mut tok_lp_cnt = vec![0u32; num_tokens];

    for t in (0..t_len).rev() {
        if s % 2 == 1 {
            let tok_idx = s / 2;
            if t < tok_first[tok_idx] {
                tok_first[tok_idx] = t;
            }
            if t > tok_last[tok_idx] {
                tok_last[tok_idx] = t;
            }
            let lp_val = log_probs.row(f_start + t)[state_tok[s]];
            tok_lp_sum[tok_idx] += lp_val;
            tok_lp_cnt[tok_idx] += 1;
        }
        if t > 0 {
            let bp = back[t * s_len + s];
            s = s.saturating_sub(bp as usize);
        }
    }

    let tok_conf: Vec<f32> = tok_lp_sum
        .iter()
        .zip(&tok_lp_cnt)
        .map(|(&sum, &cnt)| {
            if cnt > 0 {
                (sum / cnt as f32).exp().clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();

    Some((tok_first, tok_last, tok_conf))
}

/// Greedy CTC argmax decode of `[f_start, f_end)` so the debug view can display
/// literally what the acoustic model heard.
fn greedy_ctc_decode(
    log_probs: &FrameLogProbs,
    model_id: AlignModelId,
    f_start: usize,
    f_end: usize,
) -> (String, Vec<f32>) {
    let mut transcript = String::new();
    let mut vocal_activity = Vec::with_capacity(f_end.saturating_sub(f_start));
    let mut prev_id = BLANK_ID;

    for f in f_start..f_end {
        let row = log_probs.row(f);
        let p_blank = row[BLANK_ID].exp().clamp(0.0, 1.0);
        vocal_activity.push((1.0 - p_blank).clamp(0.0, 1.0));

        let mut best_id = 0usize;
        let mut best_v = f32::NEG_INFINITY;
        for (id, &v) in row.iter().enumerate() {
            if v > best_v {
                best_v = v;
                best_id = id;
            }
        }
        if best_id != prev_id && best_id != BLANK_ID {
            if let Some(ch) = model_id.id_to_char(best_id) {
                transcript.push(ch);
            }
        }
        prev_id = best_id;
    }

    (transcript.trim().to_string(), vocal_activity)
}

/// Align one line's units (syllables or words) inside `[f_start, f_end)` with
/// fast-rap / low-confidence regularization.
fn align_line_window(
    log_probs: &FrameLogProbs,
    model_id: AlignModelId,
    f_start: usize,
    f_end: usize,
    fallback_start_ms: u64,
    fallback_end_ms: u64,
    units: &[String],
) -> (Vec<AlignedSyllableDebug>, String, Vec<f32>) {
    let (greedy, vocal_activity) = greedy_ctc_decode(log_probs, model_id, f_start, f_end);
    if units.is_empty() {
        return (Vec::new(), greedy, vocal_activity);
    }

    // Build flat token sequence for this line's units.
    let mut tokens: Vec<usize> = Vec::new();
    let mut unit_spans: Vec<Option<(usize, usize)>> = Vec::with_capacity(units.len());
    let space_id = model_id.space_id();

    for (idx, unit) in units.iter().enumerate() {
        let toks = tokenize_text(unit, model_id);
        if toks.is_empty() {
            unit_spans.push(None);
            continue;
        }
        let start = tokens.len();
        tokens.extend_from_slice(&toks);
        let end = tokens.len();
        unit_spans.push(Some((start, end)));
        // Insert word-space token after words that end with whitespace (for Wav2Vec2-Base).
        if unit.ends_with(' ') && idx + 1 < units.len() {
            if let Some(sp) = space_id {
                tokens.push(sp);
            }
        }
    }

    // Proportional fallback if audio window is too short (e.g. ultra-fast rap) or non-Latin.
    // Put `<*>` at window start & end so bleed from adjacent lines is absorbed cleanly.
    let star_ends = [0usize, 2 * tokens.len()];
    let viterbi = run_ctc_viterbi_window(log_probs, f_start, f_end, &tokens, &star_ends);
    let Some((tok_first, tok_last, tok_conf)) = viterbi else {
        return (
            proportional_fallback(units, fallback_start_ms, fallback_end_ms),
            greedy,
            vocal_activity,
        );
    };

    let mut raw: Vec<AlignedSyllableDebug> = Vec::with_capacity(units.len());
    for (i, unit) in units.iter().enumerate() {
        if let Some((ts, te)) = unit_spans[i] {
            let f0 = (ts..te)
                .map(|k| tok_first[k])
                .filter(|&f| f != usize::MAX)
                .min();
            let f1 = (ts..te).map(|k| tok_last[k]).max().unwrap_or(0);
            let conf = if te > ts {
                (ts..te).map(|k| tok_conf[k]).sum::<f32>() / ((te - ts) as f32)
            } else {
                0.0
            };
            if let Some(first_rel) = f0 {
                let s_ms = (((f_start + first_rel) as f64) * FRAME_MS).round() as u64;
                let e_ms = (((f_start + f1 + 1) as f64) * FRAME_MS).round() as u64;
                raw.push(AlignedSyllableDebug {
                    text: unit.clone(),
                    start_ms: s_ms,
                    end_ms: e_ms.max(s_ms + 20),
                    confidence: conf,
                    regularized: false,
                });
                continue;
            }
        }
        raw.push(AlignedSyllableDebug {
            text: unit.clone(),
            start_ms: 0,
            end_ms: 0,
            confidence: 0.0,
            regularized: true,
        });
    }

    // Fast-rap & low-confidence safeguard:
    // Any unit that collapsed (<= 20ms with very low confidence < 0.12) or had no
    // tokens is interpolated proportionally by character weight between its
    // nearest confident neighbors, and adjacent overlaps are cleaned up.
    regularize_syllables(&mut raw, fallback_start_ms, fallback_end_ms);
    (raw, greedy, vocal_activity)
}

fn proportional_fallback(
    units: &[String],
    start_ms: u64,
    end_ms: u64,
) -> Vec<AlignedSyllableDebug> {
    let safe_end = end_ms.max(start_ms + (units.len() as u64) * 60);
    let span = (safe_end - start_ms) as f64;
    let total_w: f64 = units
        .iter()
        .map(|u| u.trim().chars().count().max(1) as f64)
        .sum();
    let mut cursor = start_ms as f64;
    units
        .iter()
        .enumerate()
        .map(|(i, u)| {
            let w = u.trim().chars().count().max(1) as f64;
            let share = (w / total_w.max(1.0)) * span;
            let s = cursor.round() as u64;
            let e = if i + 1 == units.len() {
                safe_end
            } else {
                (cursor + share).round() as u64
            };
            cursor += share;
            AlignedSyllableDebug {
                text: u.clone(),
                start_ms: s,
                end_ms: e.max(s + 30),
                confidence: 0.0,
                regularized: true,
            }
        })
        .collect()
}

fn regularize_syllables(syls: &mut [AlignedSyllableDebug], line_start: u64, line_end: u64) {
    if syls.is_empty() {
        return;
    }

    // Mark collapsed low-confidence units for proportional interpolation.
    let mut needs_fix = vec![false; syls.len()];
    for (i, s) in syls.iter().enumerate() {
        let dur = s.end_ms.saturating_sub(s.start_ms);
        if s.regularized || (dur <= 25 && s.confidence < 0.12) {
            needs_fix[i] = true;
        }
    }

    let mut i = 0;
    while i < syls.len() {
        if !needs_fix[i] {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < syls.len() && needs_fix[i] {
            i += 1;
        }
        let run_end = i;

        let left_ms = if run_start > 0 {
            syls[run_start - 1].end_ms
        } else {
            line_start
        };
        let right_ms = if run_end < syls.len() {
            syls[run_end]
                .start_ms
                .max(left_ms + 60 * (run_end - run_start) as u64)
        } else {
            line_end.max(left_ms + 60 * (run_end - run_start) as u64)
        };

        let span = (right_ms - left_ms) as f64;
        let total_w: f64 = syls[run_start..run_end]
            .iter()
            .map(|u| u.text.trim().chars().count().max(1) as f64)
            .sum();
        let mut cursor = left_ms as f64;
        for (offset, s) in syls[run_start..run_end].iter_mut().enumerate() {
            let w = s.text.trim().chars().count().max(1) as f64;
            let share = (w / total_w.max(1.0)) * span;
            let st = cursor.round() as u64;
            let en = if run_start + offset + 1 == run_end {
                right_ms
            } else {
                (cursor + share).round() as u64
            };
            cursor += share;
            s.start_ms = st;
            s.end_ms = en.max(st + 25);
            s.regularized = true;
        }
    }

    // Ensure strict monotonicity and close tiny intra-word gaps (<= 140ms) so
    // sweeps flow smoothly like human-authored TTML.
    for idx in 0..syls.len() {
        if idx > 0 {
            let prev_end = syls[idx - 1].end_ms;
            if syls[idx].start_ms < prev_end {
                syls[idx].start_ms = prev_end;
            }
            // Bridge small gaps inside the same multi-syllable word
            if !syls[idx - 1].text.ends_with(' ')
                && syls[idx].start_ms.saturating_sub(prev_end) <= 140
            {
                syls[idx - 1].end_ms = syls[idx].start_ms;
            }
        }
        if syls[idx].end_ms <= syls[idx].start_ms + 20 {
            syls[idx].end_ms = syls[idx].start_ms + 25;
        }
    }
}

/// Greedy CTC decode returning `(frame_idx, lowercase_char)` for every emitted
/// non-blank, non-space letter in the song. Used by Pass 1 anchor discovery.
fn greedy_ctc_letters(log_probs: &FrameLogProbs, model_id: AlignModelId) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut prev_id = BLANK_ID;
    for f in 0..log_probs.frames {
        let row = log_probs.row(f);
        let mut best_id = 0usize;
        let mut best_v = f32::NEG_INFINITY;
        for (id, &v) in row.iter().enumerate() {
            if v > best_v {
                best_v = v;
                best_id = id;
            }
        }
        if best_id != prev_id && best_id != BLANK_ID {
            if let Some(ch) = model_id.id_to_char(best_id) {
                if ch.is_ascii_alphabetic() {
                    out.push((f, ch));
                }
            }
        }
        prev_id = best_id;
    }
    out
}

fn normalize_letters_only(text: &str) -> Vec<char> {
    text.chars()
        .map(fold_latin)
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Normalized LCS similarity (`0.0..=1.0`) between a target line's letters and
/// a slice of decoded greedy characters.
fn lcs_similarity(target: &[char], window: &[(usize, char)]) -> f32 {
    let m = target.len();
    let n = window.len();
    if m == 0 || n == 0 {
        return 0.0;
    }
    let mut prev = vec![0u16; n + 1];
    let mut curr = vec![0u16; n + 1];
    for &tc in target {
        curr[0] = 0;
        for (j, &(_, wc)) in window.iter().enumerate() {
            curr[j + 1] = if tc == wc {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    (prev[n] as f32) / (m as f32)
}

#[derive(Debug, Clone, Copy)]
struct LineAnchor {
    line_idx: usize,
    start_frame: usize,
    end_frame: usize,
    score: f32,
}

/// Pass 1: Discover high-confidence, strictly monotonic anchor lines from the
/// greedy CTC transcript. Only unique lines (`len >= 10` letters) with a clear
/// margin over any second-best match are eligible, preventing chorus confusion.
fn discover_line_anchors(
    log_probs: &FrameLogProbs,
    model_id: AlignModelId,
    lines: &[String],
) -> Vec<LineAnchor> {
    if lines.len() < 4 {
        return Vec::new();
    }
    let decoded = greedy_ctc_letters(log_probs, model_id);
    if decoded.len() < 20 {
        return Vec::new();
    }

    let norm_lines: Vec<Vec<char>> = lines.iter().map(|l| normalize_letters_only(l)).collect();
    let mut freq: HashMap<String, usize> = HashMap::new();
    for chars in &norm_lines {
        let key: String = chars.iter().collect();
        *freq.entry(key).or_insert(0) += 1;
    }

    let mut candidates: Vec<LineAnchor> = Vec::new();
    for (line_idx, target) in norm_lines.iter().enumerate() {
        if target.len() < 10 {
            continue;
        }
        let key: String = target.iter().collect();
        if freq.get(&key).copied().unwrap_or(0) > 1 {
            // Skip repeated lines (e.g. choruses) so we never anchor to the wrong repeat.
            continue;
        }

        let win_len = ((target.len() as f32) * 1.15).round() as usize;
        if win_len == 0 || win_len > decoded.len() {
            continue;
        }
        let step = (target.len() / 5).max(1);
        let mut best_score = 0.0f32;
        let mut best_pos = 0usize;
        let mut second_score = 0.0f32;

        let mut pos = 0usize;
        while pos + win_len <= decoded.len() {
            let s = lcs_similarity(target, &decoded[pos..pos + win_len]);
            if s > best_score {
                if pos.abs_diff(best_pos) >= win_len {
                    second_score = best_score;
                }
                best_score = s;
                best_pos = pos;
            } else if s > second_score && pos.abs_diff(best_pos) >= win_len {
                second_score = s;
            }
            pos += step;
        }

        // Refine around best_pos at step = 1.
        let lo = best_pos.saturating_sub(step);
        let hi = (best_pos + step).min(decoded.len().saturating_sub(win_len));
        for p in lo..=hi {
            let s = lcs_similarity(target, &decoded[p..p + win_len]);
            if s > best_score {
                best_score = s;
                best_pos = p;
            }
        }

        if best_score >= 0.56 && (best_score - second_score) >= 0.09 {
            let sf = decoded[best_pos].0;
            // Do not let `end_frame` spill across a >1.5s (75-frame) silence or
            // buried-line gap into a later lyric line.
            let win_end_idx = (best_pos + win_len - 1).min(decoded.len() - 1);
            let mut trimmed_end = best_pos;
            for k in (best_pos + 1)..=win_end_idx {
                if decoded[k].0.saturating_sub(decoded[k - 1].0) > 75 {
                    break;
                }
                trimmed_end = k;
            }
            let ef = decoded[trimmed_end].0 + 1;
            candidates.push(LineAnchor {
                line_idx,
                start_frame: sf,
                end_frame: ef,
                score: best_score,
            });
        }
    }

    if candidates.is_empty() {
        return Vec::new();
    }

    // Weighted Longest Increasing Subsequence (strictly increasing in both line_idx and start_frame).
    let n = candidates.len();
    let mut dp = vec![0.0f32; n];
    let mut parent = vec![usize::MAX; n];
    let mut best_end = 0usize;

    for i in 0..n {
        dp[i] = candidates[i].score;
        for j in 0..i {
            if candidates[j].end_frame <= candidates[i].start_frame
                && dp[j] + candidates[i].score > dp[i]
            {
                dp[i] = dp[j] + candidates[i].score;
                parent[i] = j;
            }
        }
        if dp[i] > dp[best_end] {
            best_end = i;
        }
    }

    let mut chain = Vec::new();
    let mut cur = best_end;
    while cur != usize::MAX {
        chain.push(candidates[cur]);
        cur = parent[cur];
    }
    chain.reverse();
    chain
}

/// Align a contiguous slice of `lines` inside `[f_start, f_end)` using CTC
/// Viterbi with inter-line `<*>` wildcard states and emission floor.
fn align_line_segment(
    log_probs: &FrameLogProbs,
    model_id: AlignModelId,
    lines: &[String],
    f_start: usize,
    f_end: usize,
) -> Vec<(u64, u64)> {
    let seg_start_ms = ((f_start as f64) * FRAME_MS).round() as u64;
    let seg_end_ms = ((f_end as f64) * FRAME_MS).round() as u64;
    if lines.is_empty() {
        return Vec::new();
    }

    let mut tokens: Vec<usize> = Vec::new();
    let mut line_spans: Vec<Option<(usize, usize)>> = Vec::with_capacity(lines.len());
    let mut star_positions: Vec<usize> = vec![0];
    let space_id = model_id.space_id();

    for line in lines {
        let toks = tokenize_text(line, model_id);
        if toks.is_empty() {
            line_spans.push(None);
            continue;
        }
        if !tokens.is_empty() {
            if let Some(sp) = space_id {
                tokens.push(sp);
            }
            // Place a `<*>` wildcard in the blank slot right before each new line.
            star_positions.push(2 * tokens.len());
        }
        let start = tokens.len();
        tokens.extend_from_slice(&toks);
        let end = tokens.len();
        line_spans.push(Some((start, end)));
    }
    star_positions.push(2 * tokens.len());

    let viterbi = if !tokens.is_empty() {
        run_ctc_viterbi_window(log_probs, f_start, f_end, &tokens, &star_positions)
    } else {
        None
    };

    let Some((tok_first, tok_last, tok_conf)) = viterbi else {
        // Proportional fallback if segment window is shorter than token count.
        let span = seg_end_ms
            .saturating_sub(seg_start_ms)
            .max(lines.len() as u64 * 250) as f64;
        let step = span / (lines.len() as f64);
        return (0..lines.len())
            .map(|i| {
                let s = seg_start_ms + (i as f64 * step).round() as u64;
                let e = seg_start_ms + (((i + 1) as f64) * step).round() as u64;
                (s, e.max(s + 150))
            })
            .collect();
    };

    struct RawLineAlign {
        start_ms: u64,
        end_ms: u64,
        char_weight: f64,
        collapsed: bool,
    }

    let mut raw: Vec<RawLineAlign> = Vec::with_capacity(lines.len());
    let mut prev_ms = seg_start_ms;
    for (line, span) in lines.iter().zip(&line_spans) {
        let char_count = line.chars().filter(|c| c.is_alphanumeric()).count().max(1);
        if let Some((ts, te)) = *span {
            let f0 = (ts..te)
                .map(|k| tok_first[k])
                .filter(|&f| f != usize::MAX)
                .min();
            let f1 = (ts..te).map(|k| tok_last[k]).max().unwrap_or(0);
            let mean_conf = if te > ts {
                (ts..te).map(|k| tok_conf[k]).sum::<f32>() / ((te - ts) as f32)
            } else {
                0.0
            };
            if let Some(rel0) = f0 {
                let s = (((f_start + rel0) as f64) * FRAME_MS).round() as u64;
                let e = (((f_start + f1 + 1) as f64) * FRAME_MS).round() as u64;
                let cs = s.max(prev_ms);
                let ce = e.max(cs + 150);
                let dur = ce.saturating_sub(cs);
                let min_natural_ms = (char_count as u64 * 32).clamp(300, 1100);
                // Flag a line as collapsed/unreliable when confidence is very low or
                // Viterbi sprinted through it faster than humanly singable (<32 ms/char).
                let collapsed = mean_conf < 0.14 || (dur < min_natural_ms && mean_conf < 0.45);
                prev_ms = cs;
                raw.push(RawLineAlign {
                    start_ms: cs,
                    end_ms: ce,
                    char_weight: char_count as f64,
                    collapsed,
                });
                continue;
            }
        }
        let cs = prev_ms;
        let ce = (cs + 1500).min(seg_end_ms.max(cs + 150));
        raw.push(RawLineAlign {
            start_ms: cs,
            end_ms: ce,
            char_weight: char_count as f64,
            collapsed: true,
        });
    }

    // Redistribute any contiguous run of collapsed/low-confidence lines across the
    // available span between confident neighbors, weighted by vocal activity + char length,
    // so unrecognized lines never flash by in 0.3s bursts.
    let n = raw.len();
    let mut i = 0usize;
    while i < n {
        if !raw[i].collapsed {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < n && raw[i].collapsed {
            i += 1;
        }
        let run_end = i; // exclusive

        let left_ms = if run_start > 0 {
            raw[run_start - 1].end_ms
        } else {
            seg_start_ms
        };
        let right_ms = if run_end < n {
            raw[run_end].start_ms
        } else {
            seg_end_ms
        };
        let avail_ms = right_ms.saturating_sub(left_ms);
        if avail_ms < 200 {
            continue;
        }

        // Build a cumulative vocal-activity CDF over [left_ms, right_ms] blended
        // 50/50 with uniform time so lines land on vocal regions without collapsing
        // in quiet passages.
        let f0 = ((left_ms as f64) / FRAME_MS).floor().max(f_start as f64) as usize;
        let f1 = (((right_ms as f64) / FRAME_MS).ceil() as usize)
            .min(f_end)
            .min(log_probs.frames);
        let span_frames = f1.saturating_sub(f0);

        let total_weight: f64 = raw[run_start..run_end]
            .iter()
            .map(|r| r.char_weight)
            .sum::<f64>()
            .max(1.0);

        if span_frames >= 4 {
            let mut cdf = Vec::with_capacity(span_frames + 1);
            cdf.push(0.0f64);
            let mut acc = 0.0f64;
            for f in f0..f1 {
                let p_vocal = (1.0 - log_probs.row(f)[BLANK_ID].exp()).clamp(0.0, 1.0) as f64;
                acc += 0.5 + 0.5 * p_vocal;
                cdf.push(acc);
            }
            let total_cdf = acc.max(1e-6);

            let sample_time = |frac: f64| -> u64 {
                let target = frac.clamp(0.0, 1.0) * total_cdf;
                let idx = cdf.partition_point(|&v| v < target).min(span_frames);
                let ms = (((f0 + idx) as f64) * FRAME_MS).round() as u64;
                ms.clamp(left_ms, right_ms)
            };

            let mut w_acc = 0.0f64;
            for item in &mut raw[run_start..run_end] {
                let f_lo = w_acc / total_weight;
                w_acc += item.char_weight;
                let f_hi = w_acc / total_weight;
                let s = sample_time(f_lo);
                let e = sample_time(f_hi).max(s + 150);
                item.start_ms = s;
                item.end_ms = e.min(right_ms.max(s + 150));
            }
        } else {
            let mut w_acc = 0.0f64;
            for item in &mut raw[run_start..run_end] {
                let s = left_ms + ((w_acc / total_weight) * avail_ms as f64).round() as u64;
                w_acc += item.char_weight;
                let e = left_ms + ((w_acc / total_weight) * avail_ms as f64).round() as u64;
                item.start_ms = s;
                item.end_ms = e.max(s + 150);
            }
        }
    }

    let mut out = Vec::with_capacity(n);
    let mut last_start = seg_start_ms;
    for r in raw {
        let s = r.start_ms.max(last_start);
        let e = r.end_ms.max(s + 150);
        last_start = s;
        out.push((s, e));
    }
    out
}

/// Two-pass Anchor-and-Refine CTC Viterbi forced alignment of `lines` against
/// 50 Hz `log_probs`.
///
/// 1. Pass 1 discovers unique, high-confidence anchor lines from the greedy CTC
///    transcript in strictly monotonic order.
/// 2. Pass 2 aligns each segment between consecutive anchors independently with
///    inter-line `<*>` wildcard states and an emission floor, so one missed or
///    garbled line cannot cascade to the rest of the song.
pub fn ctc_viterbi_align_lines(
    log_probs: &FrameLogProbs,
    model_id: AlignModelId,
    lines: &[String],
) -> Result<Vec<LyricLine>> {
    let t_len = log_probs.frames;
    if t_len == 0 || lines.is_empty() {
        return Err(HushError::Other(
            "Cannot run CTC alignment on empty audio or lyrics.".into(),
        ));
    }

    let has_any_tokens = lines.iter().any(|l| !tokenize_text(l, model_id).is_empty());
    if !has_any_tokens {
        return Err(HushError::Other(
            "Lyrics contain no alignable Latin characters.".into(),
        ));
    }

    let anchors = discover_line_anchors(log_probs, model_id, lines);
    let mut times: Vec<(u64, u64)> = vec![(0, 0); lines.len()];

    if anchors.is_empty() {
        times = align_line_segment(log_probs, model_id, lines, 0, t_len);
    } else {
        // Align each segment between anchors (including the anchor line itself
        // inside a tight padded window so its start/end gets exact CTC refinement).
        let mut prev_line = 0usize;
        let mut prev_frame = 0usize;

        for anchor in &anchors {
            // Segment BEFORE this anchor: [prev_line .. anchor.line_idx)
            if anchor.line_idx > prev_line {
                let seg_end_f = (anchor.start_frame + 15).min(t_len);
                let seg_start_f = prev_frame.min(seg_end_f.saturating_sub(1));
                let seg_times = align_line_segment(
                    log_probs,
                    model_id,
                    &lines[prev_line..anchor.line_idx],
                    seg_start_f,
                    seg_end_f,
                );
                for (off, t) in seg_times.into_iter().enumerate() {
                    times[prev_line + off] = t;
                }
            }

            // Refine the anchor line itself in a tight ±400ms (20-frame) window.
            let a_lo = anchor.start_frame.saturating_sub(20);
            let a_hi = (anchor.end_frame + 20).min(t_len);
            let refined = align_line_segment(
                log_probs,
                model_id,
                &lines[anchor.line_idx..=anchor.line_idx],
                a_lo,
                a_hi,
            );
            times[anchor.line_idx] = refined[0];

            prev_line = anchor.line_idx + 1;
            let refined_end_frame = ((refined[0].1 as f64) / FRAME_MS).round() as usize;
            prev_frame = refined_end_frame.min(anchor.end_frame).min(t_len);
        }

        // Trailing segment AFTER the last anchor: [prev_line .. lines.len())
        if prev_line < lines.len() {
            let seg_start_f = prev_frame.min(t_len.saturating_sub(1));
            let seg_times =
                align_line_segment(log_probs, model_id, &lines[prev_line..], seg_start_f, t_len);
            for (off, t) in seg_times.into_iter().enumerate() {
                times[prev_line + off] = t;
            }
        }
    }

    let total_ms = (t_len as f64 * FRAME_MS).round() as u64;
    let mut results: Vec<LyricLine> = Vec::with_capacity(lines.len());
    let mut prev_start_ms: u64 = 0;

    for (i, line_text) in lines.iter().enumerate() {
        let (raw_start, raw_end) = times[i];
        let clamped_start = raw_start.max(prev_start_ms);
        let clamped_end = raw_end
            .max(clamped_start + 150)
            .min(total_ms.max(clamped_start + 150));
        prev_start_ms = clamped_start;

        results.push(LyricLine {
            start_ms: clamped_start,
            end_ms: Some(clamped_end),
            text: line_text.clone(),
            syllables: None,
            background: None,
            opposite_aligned: false,
            is_background: false,
        });
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_log_probs(frames: usize, vocab_size: usize) -> FrameLogProbs {
        let mut data = vec![-6.0f32; frames * vocab_size];
        for f in 0..frames {
            data[f * vocab_size + BLANK_ID] = -0.05;
        }
        FrameLogProbs {
            frames,
            vocab_size,
            data,
        }
    }

    fn set_active(lp: &mut FrameLogProbs, range: std::ops::Range<usize>, tok: usize) {
        for f in range {
            let off = f * lp.vocab_size;
            lp.data[off + BLANK_ID] = -4.0;
            lp.data[off + tok] = -0.05;
        }
    }

    #[test]
    fn ctc_viterbi_aligns_lines_past_instrumental_intro_and_gap() {
        let mut lp = make_log_probs(300, 32);
        // Line 1 "HI": H (11) at 50..58, I (10) at 60..68
        set_active(&mut lp, 50..58, 11);
        set_active(&mut lp, 60..68, 10);
        // Line 2 "GO": G (21) at 180..192, O (8) at 195..208
        set_active(&mut lp, 180..192, 21);
        set_active(&mut lp, 195..208, 8);

        let lines = vec!["Hi".to_string(), "Go".to_string()];
        let aligned = ctc_viterbi_align_lines(&lp, AlignModelId::Wav2Vec2Base, &lines).expect("ok");
        assert_eq!(aligned.len(), 2);
        assert!((aligned[0].start_ms as i64 - 1000).abs() <= 40);
        assert!((aligned[1].start_ms as i64 - 3600).abs() <= 40);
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
    fn mms_window_aligner_returns_syllables_and_greedy_transcript() {
        // MMS-300M-FA vocab: h=18, i=5, g=17, o=8
        let mut lp = make_log_probs(120, 31);
        set_active(&mut lp, 10..20, 18); // h
        set_active(&mut lp, 22..32, 5); // i
        set_active(&mut lp, 60..70, 17); // g
        set_active(&mut lp, 72..84, 8); // o

        let units = split_line_into_units("Hi go", AlignGranularity::Syllables);
        let (syls, greedy, activity) =
            align_line_window(&lp, AlignModelId::Mms300mFa, 0, 120, 0, 2400, &units);
        assert_eq!(syls.len(), 2);
        assert_eq!(greedy, "higo");
        assert_eq!(activity.len(), 120);
        assert!((syls[0].start_ms as i64 - 200).abs() <= 40);
        assert!((syls[1].start_ms as i64 - 1200).abs() <= 40);
        assert!(syls[0].confidence > 0.7);
    }

    fn emit_phrase(
        lp: &mut FrameLogProbs,
        model_id: AlignModelId,
        start_frame: usize,
        text: &str,
        frames_per_char: usize,
    ) {
        let mut cursor = start_frame;
        for ch in text.chars() {
            if let Some(id) = model_id.char_to_id(ch) {
                set_active(lp, cursor..cursor + frames_per_char, id);
                cursor += frames_per_char + 1;
            } else if ch.is_whitespace() {
                cursor += 2;
            }
        }
    }

    #[test]
    fn anchor_and_star_prevent_cascade_desync_on_garbled_line() {
        // 700 frames = 14.0 seconds.
        let mut lp = make_log_probs(700, 32);
        let m = AlignModelId::Wav2Vec2Base;
        // Line 0 at frame 50 (1000ms)
        emit_phrase(&mut lp, m, 50, "walking through the midnight rain", 2);
        // Unlisted ad-lib between lines at frame 165 (3300ms)
        emit_phrase(&mut lp, m, 165, "yeah oh baby", 2);
        // Line 1 is completely garbled/buried at frame 240 (4800ms)
        emit_phrase(&mut lp, m, 240, "zzzz qqqq xxxx", 2);
        // Line 2 at frame 350 (7000ms)
        emit_phrase(&mut lp, m, 350, "never gonna let you fade away", 2);
        // Line 3 at frame 520 (10400ms)
        emit_phrase(&mut lp, m, 520, "dancing under silver neon lights", 2);

        let lines = vec![
            "Walking through the midnight rain".to_string(),
            "Completely buried rap line here".to_string(),
            "Never gonna let you fade away".to_string(),
            "Dancing under silver neon lights".to_string(),
        ];

        let aligned = ctc_viterbi_align_lines(&lp, m, &lines).expect("alignment ok");
        assert_eq!(aligned.len(), 4);
        assert!((aligned[0].start_ms as i64 - 1000).abs() <= 60);
        assert!((aligned[2].start_ms as i64 - 7000).abs() <= 60);
        assert!((aligned[3].start_ms as i64 - 10400).abs() <= 60);
    }

    #[test]
    fn collapsed_lines_are_regularized_instead_of_flashing_by() {
        // 600 frames = 12.0 seconds.
        // Line 0 clear at 500ms, Lines 1 & 2 completely unrecognized (pure blank/noise),
        // Line 3 clear at 9000ms. Lines 1 & 2 must spread across the gap instead of
        // bunching up into <400ms bursts.
        let mut lp = make_log_probs(600, 32);
        let m = AlignModelId::Wav2Vec2Base;
        emit_phrase(&mut lp, m, 25, "walking through the midnight rain", 2);
        emit_phrase(&mut lp, m, 450, "dancing under silver neon lights", 2);

        let lines = vec![
            "Walking through the midnight rain".to_string(),
            "First completely buried verse line".to_string(),
            "Second completely buried verse line".to_string(),
            "Dancing under silver neon lights".to_string(),
        ];

        let aligned = ctc_viterbi_align_lines(&lp, m, &lines).expect("alignment ok");
        assert_eq!(aligned.len(), 4);
        let dur1 = aligned[1]
            .end_ms
            .unwrap_or(0)
            .saturating_sub(aligned[1].start_ms);
        let dur2 = aligned[2]
            .end_ms
            .unwrap_or(0)
            .saturating_sub(aligned[2].start_ms);
        assert!(
            dur1 >= 1500,
            "buried line 1 should not flash by: dur={dur1}ms"
        );
        assert!(
            dur2 >= 1500,
            "buried line 2 should not flash by: dur={dur2}ms"
        );
        assert!(
            aligned[2].start_ms >= aligned[1].start_ms + 1500,
            "buried lines should be spaced apart, not jumping back-to-back"
        );
    }
}
