//! Local ML audio embeddings using Essentia's official Discogs-EffNet ONNX model.
//!
//! - Model: `discogs-effnet-bsdynamic-1.onnx` (~17.2 MB, official MTG/Essentia release)
//! - Input: `serving_default_melspectrogram` (`[n_patches, 128, 96]` f32, 16 kHz mono,
//!   512-pt FFT, 256-sample hop, 96 mel bands, `log10(10000 * mel + 1)`)
//! - Output: `PartitionedCall:1` (`[n_patches, 1280]` f32 sonic embeddings),
//!   averaged across patches and L2-normalized.
//!
//! Embeddings are quantized to `i8` on disk (`audio-embeddings.json`) for a tiny
//! footprint (~4× smaller than raw f32 with >0.9999 cosine fidelity) and kept
//! dequantized in memory for instant dot-product similarity in `recommend.rs`.

use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::error::{HushError, Result};

pub const EFFNET_MODEL_URL: &str =
    "https://essentia.upf.edu/models/feature-extractors/discogs-effnet/discogs-effnet-bsdynamic-1.onnx";
const EFFNET_MODEL_SHA256: &str =
    "a280825b334797cf677939db8cd5762c0392aedd0ca6415dbc1cd083f045e43c";
const EFFNET_MODEL_FILENAME: &str = "discogs-effnet-bsdynamic-1.onnx";
const EMBEDDINGS_FILE: &str = "audio-embeddings.json";

const SAMPLE_RATE: usize = 16_000;
const FRAME_SIZE: usize = 512;
const HOP_SIZE: usize = 256;
const N_BINS: usize = FRAME_SIZE / 2 + 1; // 257
const N_MELS: usize = 96;
const PATCH_FRAMES: usize = 128;
const PATCH_HOP: usize = 64;
/// Analyze up to 16 overlapping 2s patches (~32s from the middle of each track).
const MAX_PATCHES: usize = 16;
/// Middle slice window before mel extraction (~45 seconds).
const MAX_WINDOW_SAMPLES: usize = 45 * SAMPLE_RATE;
pub const EMBEDDING_DIM: usize = 1280;
const BATCH_PERSIST_INTERVAL: usize = 15;
const SESSION_IDLE_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingStatus {
    pub model_ready: bool,
    pub model_size_bytes: u64,
    pub embedded_count: usize,
    pub batch_running: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingModelProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingBatchProgress {
    pub done: usize,
    pub total: usize,
    pub embedded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub current_title: String,
    pub running: bool,
}

#[derive(Debug, Clone)]
pub struct BatchEmbedItem {
    pub song_id: String,
    pub title: String,
    pub audio_uri: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct QuantizedVector {
    scale: f32,
    data: Vec<i8>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PersistedEmbeddings {
    version: u32,
    dim: usize,
    vectors: HashMap<String, QuantizedVector>,
}

fn quantize_unit_vec(vec: &[f32]) -> QuantizedVector {
    let max_abs = vec.iter().fold(0.0_f32, |acc, &v| acc.max(v.abs()));
    let scale = if max_abs > 1e-8 { max_abs / 127.0 } else { 1.0 };
    let data = vec
        .iter()
        .map(|&v| (v / scale).round().clamp(-127.0, 127.0) as i8)
        .collect();
    QuantizedVector { scale, data }
}

fn dequantize_unit_vec(q: &QuantizedVector) -> Arc<[f32]> {
    let mut out: Vec<f32> = q.data.iter().map(|&b| b as f32 * q.scale).collect();
    l2_normalize(&mut out);
    Arc::from(out)
}

fn l2_normalize(vec: &mut [f32]) {
    let norm = vec.iter().map(|&v| v * v).sum::<f32>().sqrt();
    if norm > 1e-8 {
        for v in vec.iter_mut() {
            *v /= norm;
        }
    }
}

struct SessionSlot {
    session: Option<Session>,
    generation: u64,
}

pub struct EmbeddingEngine {
    model_path: PathBuf,
    cache_path: PathBuf,
    http: reqwest::Client,
    session: Arc<Mutex<SessionSlot>>,
    vectors: Mutex<Arc<HashMap<String, Arc<[f32]>>>>,
    persist_lock: Mutex<()>,
    loaded: AtomicBool,
    ready_signal: (Mutex<bool>, Condvar),
    download_lock: tokio::sync::Mutex<()>,
    batch_running: Arc<AtomicBool>,
    batch_cancel: Arc<AtomicBool>,
}

fn load_vectors_from_disk(cache_path: &std::path::Path) -> HashMap<String, Arc<[f32]>> {
    std::fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<PersistedEmbeddings>(&raw).ok())
        .map(|persisted| {
            persisted
                .vectors
                .into_iter()
                .filter(|(_, q)| q.data.len() == EMBEDDING_DIM)
                .map(|(id, q)| (id, dequantize_unit_vec(&q)))
                .collect()
        })
        .unwrap_or_default()
}

impl EmbeddingEngine {
    pub fn load(app_data_dir: PathBuf, http: reqwest::Client) -> Self {
        let model_path = app_data_dir
            .join("models")
            .join("discogs-effnet")
            .join(EFFNET_MODEL_FILENAME);
        let cache_path = app_data_dir.join(EMBEDDINGS_FILE);
        let vectors = load_vectors_from_disk(&cache_path);

        Self {
            model_path,
            cache_path,
            http,
            session: Arc::new(Mutex::new(SessionSlot {
                session: None,
                generation: 0,
            })),
            vectors: Mutex::new(Arc::new(vectors)),
            persist_lock: Mutex::new(()),
            loaded: AtomicBool::new(true),
            ready_signal: (Mutex::new(true), Condvar::new()),
            download_lock: tokio::sync::Mutex::new(()),
            batch_running: Arc::new(AtomicBool::new(false)),
            batch_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Create an engine whose disk cache is loaded asynchronously on a background thread.
    /// Any method reading or writing vectors transparently waits if loading is still in progress.
    pub fn load_in_background(app_data_dir: PathBuf, http: reqwest::Client) -> Arc<Self> {
        let model_path = app_data_dir
            .join("models")
            .join("discogs-effnet")
            .join(EFFNET_MODEL_FILENAME);
        let cache_path = app_data_dir.join(EMBEDDINGS_FILE);

        let engine = Arc::new(Self {
            model_path,
            cache_path: cache_path.clone(),
            http,
            session: Arc::new(Mutex::new(SessionSlot {
                session: None,
                generation: 0,
            })),
            vectors: Mutex::new(Arc::new(HashMap::new())),
            persist_lock: Mutex::new(()),
            loaded: AtomicBool::new(false),
            ready_signal: (Mutex::new(false), Condvar::new()),
            download_lock: tokio::sync::Mutex::new(()),
            batch_running: Arc::new(AtomicBool::new(false)),
            batch_cancel: Arc::new(AtomicBool::new(false)),
        });

        let bg = Arc::clone(&engine);
        std::thread::spawn(move || {
            let vectors = load_vectors_from_disk(&cache_path);
            if let Ok(mut guard) = bg.vectors.lock() {
                *guard = Arc::new(vectors);
            }
            let (lock, cvar) = &bg.ready_signal;
            if let Ok(mut ready) = lock.lock() {
                *ready = true;
                bg.loaded.store(true, Ordering::Release);
                cvar.notify_all();
            } else {
                bg.loaded.store(true, Ordering::Release);
            }
        });

        engine
    }

    fn wait_ready(&self) {
        if self.loaded.load(Ordering::Acquire) {
            return;
        }
        let (lock, cvar) = &self.ready_signal;
        if let Ok(mut ready) = lock.lock() {
            while !*ready {
                match cvar.wait(ready) {
                    Ok(g) => ready = g,
                    Err(_) => break,
                }
            }
        }
    }

    pub fn is_model_ready(&self) -> bool {
        self.model_path
            .metadata()
            .map(|m| m.is_file() && m.len() > 1_000_000)
            .unwrap_or(false)
    }

    pub fn status(&self) -> Result<EmbeddingStatus> {
        self.wait_ready();
        let meta = self.model_path.metadata().ok();
        let model_size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let model_ready = meta
            .as_ref()
            .map(|m| m.is_file() && m.len() > 1_000_000)
            .unwrap_or(false);
        let embedded_count = self
            .vectors
            .lock()
            .map(|g| g.len())
            .map_err(|_| HushError::Other("Embeddings lock poisoned.".into()))?;
        Ok(EmbeddingStatus {
            model_ready,
            model_size_bytes,
            embedded_count,
            batch_running: self.batch_running.load(Ordering::Relaxed),
        })
    }

    pub fn snapshot(&self) -> Arc<HashMap<String, Arc<[f32]>>> {
        self.wait_ready();
        self.vectors
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(HashMap::new()))
    }

    pub fn embedded_ids(&self) -> HashSet<String> {
        self.wait_ready();
        self.vectors
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn has_embedding(&self, song_id: &str) -> bool {
        self.wait_ready();
        self.vectors
            .lock()
            .map(|g| g.contains_key(song_id))
            .unwrap_or(false)
    }

    pub fn cancel_batch(&self) {
        self.batch_cancel.store(true, Ordering::Relaxed);
    }

    pub async fn download_model(&self, app: &AppHandle) -> Result<EmbeddingStatus> {
        let _guard = self.download_lock.lock().await;
        if self.is_model_ready() {
            return self.status();
        }

        if let Some(parent) = self.model_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part_path = self.model_path.with_extension("onnx.part");

        let _ = app.emit(
            "embedding://model-progress",
            EmbeddingModelProgress {
                downloaded: 0,
                total: None,
                stage: "downloading".to_string(),
            },
        );

        let response = self
            .http
            .get(EFFNET_MODEL_URL)
            .send()
            .await
            .map_err(|e| HushError::Other(format!("Failed to download Discogs-EffNet: {e}")))?;

        if !response.status().is_success() {
            return Err(HushError::Other(format!(
                "Discogs-EffNet download returned HTTP {}",
                response.status().as_u16()
            )));
        }

        let total = response.content_length();
        let mut file = tokio::fs::File::create(&part_path).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded: u64 = 0;
        let mut last_emit: u64 = 0;

        while let Some(chunk) = stream.next().await {
            let bytes =
                chunk.map_err(|e| HushError::Other(format!("Error reading model stream: {e}")))?;
            file.write_all(&bytes).await?;
            downloaded += bytes.len() as u64;
            if downloaded.saturating_sub(last_emit) >= 256 * 1024 || total == Some(downloaded) {
                last_emit = downloaded;
                let _ = app.emit(
                    "embedding://model-progress",
                    EmbeddingModelProgress {
                        downloaded,
                        total,
                        stage: "downloading".to_string(),
                    },
                );
            }
        }
        file.flush().await?;
        drop(file);

        let part_for_hash = part_path.clone();
        let digest = tauri::async_runtime::spawn_blocking(move || -> Result<String> {
            use std::io::Read;
            let mut f = std::fs::File::open(&part_for_hash)?;
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 128 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let digest = hasher.finalize();
            Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
        })
        .await
        .map_err(|e| HushError::Other(e.to_string()))??;
        if digest != EFFNET_MODEL_SHA256 {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(HushError::Other(format!(
                "Checksum mismatch for {EFFNET_MODEL_FILENAME} (expected {EFFNET_MODEL_SHA256}, got {digest})."
            )));
        }

        tokio::fs::rename(&part_path, &self.model_path).await?;
        let _ = app.emit(
            "embedding://model-progress",
            EmbeddingModelProgress {
                downloaded,
                total,
                stage: "ready".to_string(),
            },
        );
        self.status()
    }

    pub fn delete_model(&self) -> Result<EmbeddingStatus> {
        if let Ok(mut guard) = self.session.lock() {
            guard.session = None;
            guard.generation = guard.generation.wrapping_add(1);
        }
        match std::fs::remove_file(&self.model_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.status()
    }

    pub fn clear_embeddings(&self) -> Result<EmbeddingStatus> {
        self.wait_ready();
        let _persist_guard = self
            .persist_lock
            .lock()
            .map_err(|_| HushError::Other("Embeddings persist lock poisoned.".into()))?;
        let mut guard = self
            .vectors
            .lock()
            .map_err(|_| HushError::Other("Embeddings lock poisoned.".into()))?;
        match std::fs::remove_file(&self.cache_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Arc::make_mut(&mut *guard).clear();
        drop(guard);
        drop(_persist_guard);
        self.status()
    }

    /// Compute and persist the Discogs-EffNet embedding for one track (blocking).
    /// Returns `Ok(true)` if newly computed, `Ok(false)` if already cached.
    pub fn embed_track_blocking(&self, song_id: &str, audio_uri: &str) -> Result<bool> {
        let computed = self.embed_track_inner(song_id, audio_uri, true)?;
        if computed && !self.batch_running.load(Ordering::Relaxed) {
            self.schedule_idle_session_release();
        }
        Ok(computed)
    }

    fn embed_track_inner(&self, song_id: &str, audio_uri: &str, persist: bool) -> Result<bool> {
        self.wait_ready();
        if self.has_embedding(song_id) {
            return Ok(false);
        }
        if !self.is_model_ready() {
            return Err(HushError::Other(
                "Discogs-EffNet model is not downloaded yet.".into(),
            ));
        }

        let pcm = crate::align::decode_pcm_16k(audio_uri)?;
        if pcm.len() < SAMPLE_RATE * 3 {
            return Err(HushError::Other("Track is too short to embed.".into()));
        }

        let (n_patches, mel_data) = compute_effnet_patches(&pcm);
        if n_patches == 0 {
            return Err(HushError::Other(
                "Could not extract mel spectrogram patches.".into(),
            ));
        }

        let embedding = self.run_inference(n_patches, mel_data)?;
        {
            let mut guard = self
                .vectors
                .lock()
                .map_err(|_| HushError::Other("Embeddings lock poisoned.".into()))?;
            Arc::make_mut(&mut *guard).insert(song_id.to_string(), Arc::from(embedding));
        }
        if persist {
            self.persist_latest()?;
        }
        Ok(true)
    }

    fn flush_embeddings(&self) -> Result<()> {
        self.persist_latest()
    }

    fn persist_latest(&self) -> Result<()> {
        let _persist_guard = self
            .persist_lock
            .lock()
            .map_err(|_| HushError::Other("Embeddings persist lock poisoned.".into()))?;
        let snapshot = self.snapshot();
        self.persist_snapshot(&snapshot)
    }

    fn schedule_idle_session_release(&self) {
        let gen = match self.session.lock() {
            Ok(guard) => {
                if guard.session.is_none() {
                    return;
                }
                guard.generation
            }
            Err(_) => return,
        };
        let session = Arc::clone(&self.session);
        let batch_running = Arc::clone(&self.batch_running);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(SESSION_IDLE_TTL).await;
                if batch_running.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(mut guard) = session.lock() {
                    if guard.generation == gen {
                        guard.session = None;
                    }
                }
            });
        } else if let Ok(mut guard) = self.session.lock() {
            if guard.generation == gen {
                guard.session = None;
            }
        }
    }

    /// Run batch embedding over a list of tracks in the background, emitting
    /// `embedding://batch-progress` events and supporting cancellation.
    pub fn start_batch_embed(
        self: &Arc<Self>,
        app: AppHandle,
        items: Vec<BatchEmbedItem>,
    ) -> Result<bool> {
        if !self.is_model_ready() {
            return Err(HushError::Other(
                "Download the Discogs-EffNet model first.".into(),
            ));
        }
        if self
            .batch_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(false);
        }
        self.batch_cancel.store(false, Ordering::SeqCst);

        let engine = Arc::clone(self);
        std::thread::spawn(move || {
            let total = items.len();
            let mut done = 0usize;
            let mut embedded = 0usize;
            let mut skipped = 0usize;
            let mut failed = 0usize;
            let mut dirty_since_flush = 0usize;

            let _ = app.emit(
                "embedding://batch-progress",
                EmbeddingBatchProgress {
                    done: 0,
                    total,
                    embedded: 0,
                    skipped: 0,
                    failed: 0,
                    current_title: String::new(),
                    running: true,
                },
            );

            for item in items {
                if engine.batch_cancel.load(Ordering::Relaxed) {
                    break;
                }
                let _ = app.emit(
                    "embedding://batch-progress",
                    EmbeddingBatchProgress {
                        done,
                        total,
                        embedded,
                        skipped,
                        failed,
                        current_title: item.title.clone(),
                        running: true,
                    },
                );

                match engine.embed_track_inner(&item.song_id, &item.audio_uri, false) {
                    Ok(true) => {
                        embedded += 1;
                        dirty_since_flush += 1;
                        if dirty_since_flush >= BATCH_PERSIST_INTERVAL
                            && engine.flush_embeddings().is_ok()
                        {
                            dirty_since_flush = 0;
                        }
                    }
                    Ok(false) => skipped += 1,
                    Err(_) => failed += 1,
                }
                done += 1;
            }

            if dirty_since_flush > 0 {
                let _ = engine.flush_embeddings();
            }

            engine.batch_running.store(false, Ordering::SeqCst);
            engine.batch_cancel.store(false, Ordering::SeqCst);
            // Release ONNX session memory after a batch finishes.
            if let Ok(mut guard) = engine.session.lock() {
                guard.session = None;
                guard.generation = guard.generation.wrapping_add(1);
            }

            let _ = app.emit(
                "embedding://batch-progress",
                EmbeddingBatchProgress {
                    done,
                    total,
                    embedded,
                    skipped,
                    failed,
                    current_title: String::new(),
                    running: false,
                },
            );
        });

        Ok(true)
    }

    fn run_inference(&self, n_patches: usize, mel_data: Vec<f32>) -> Result<Vec<f32>> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| HushError::Other("EffNet session lock poisoned.".into()))?;
        if guard.session.is_none() {
            let env = crate::align::shared_ort_env()?;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 4))
                .unwrap_or(2);
            let session = Session::builder(env)
                .map_err(|e| HushError::Other(format!("EffNet session builder failed: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| HushError::Other(format!("EffNet opt level failed: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| HushError::Other(format!("EffNet threads failed: {e}")))?
                .commit_from_file(&self.model_path)
                .map_err(|e| HushError::Other(format!("Failed to load Discogs-EffNet: {e}")))?;
            guard.session = Some(session);
        }
        guard.generation = guard.generation.wrapping_add(1);

        let session = guard
            .session
            .as_mut()
            .ok_or_else(|| HushError::Other("EffNet session unavailable.".into()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|i| i.name().to_string())
            .unwrap_or_else(|| "serving_default_melspectrogram".to_string());

        let emb_output_idx = session
            .outputs()
            .iter()
            .position(|o| o.name() == "PartitionedCall:1")
            .unwrap_or_else(|| if session.outputs().len() > 1 { 1 } else { 0 });

        let input_tensor = Tensor::from_array(([n_patches, PATCH_FRAMES, N_MELS], mel_data))
            .map_err(|e| HushError::Other(format!("EffNet input tensor failed: {e}")))?;

        let outputs = session
            .run(ort::inputs![input_name.as_str() => input_tensor])
            .map_err(|e| HushError::Other(format!("EffNet inference failed: {e}")))?;

        let (shape, raw) = outputs[emb_output_idx]
            .try_extract_tensor::<f32>()
            .map_err(|e| HushError::Other(format!("Failed to read EffNet embeddings: {e}")))?;

        if shape.len() != 2 || shape[1] as usize != EMBEDDING_DIM {
            return Err(HushError::Other(format!(
                "Unexpected EffNet embedding shape: {shape:?}"
            )));
        }

        let rows = shape[0] as usize;
        let mut avg = vec![0.0_f32; EMBEDDING_DIM];
        for r in 0..rows {
            let slice = &raw[r * EMBEDDING_DIM..(r + 1) * EMBEDDING_DIM];
            for (dst, &val) in avg.iter_mut().zip(slice.iter()) {
                *dst += val;
            }
        }
        if rows > 0 {
            let inv = 1.0 / rows as f32;
            for v in &mut avg {
                *v *= inv;
            }
        }
        l2_normalize(&mut avg);
        Ok(avg)
    }

    fn persist_snapshot(&self, vectors: &HashMap<String, Arc<[f32]>>) -> Result<()> {
        if let Some(parent) = self.cache_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let persisted = PersistedEmbeddings {
            version: 1,
            dim: EMBEDDING_DIM,
            vectors: vectors
                .iter()
                .map(|(id, v)| (id.clone(), quantize_unit_vec(v)))
                .collect(),
        };
        let tmp = self.cache_path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(&persisted)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &self.cache_path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Essentia TensorflowInputMusiCNN 96-band Mel Spectrogram
// ---------------------------------------------------------------------------

fn hz_to_mel(hz: f32) -> f32 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f32) -> f32 {
    700.0 * (10.0_f32.powf(mel / 2595.0) - 1.0)
}

fn build_mel_filterbank() -> Vec<Vec<(usize, f32)>> {
    let mel_min = hz_to_mel(0.0);
    let mel_max = hz_to_mel(SAMPLE_RATE as f32 / 2.0);
    let mut mel_pts = Vec::with_capacity(N_MELS + 2);
    for i in 0..(N_MELS + 2) {
        let m = mel_min + (mel_max - mel_min) * (i as f32 / (N_MELS + 1) as f32);
        mel_pts.push(mel_to_hz(m));
    }

    let bin_hz = SAMPLE_RATE as f32 / FRAME_SIZE as f32;
    let mut bank = Vec::with_capacity(N_MELS);
    for m in 0..N_MELS {
        let f_left = mel_pts[m];
        let f_center = mel_pts[m + 1];
        let f_right = mel_pts[m + 2];
        let mut weights = Vec::new();
        for b in 0..N_BINS {
            let freq = b as f32 * bin_hz;
            let w = if freq >= f_left && freq <= f_center && f_center > f_left {
                (freq - f_left) / (f_center - f_left)
            } else if freq > f_center && freq <= f_right && f_right > f_center {
                (f_right - freq) / (f_right - f_center)
            } else {
                0.0
            };
            if w > 0.0 {
                weights.push((b, w));
            }
        }
        bank.push(weights);
    }
    bank
}

struct EffnetDsp {
    hann: Vec<f32>,
    filterbank: Vec<Vec<(usize, f32)>>,
    fft: Arc<dyn Fft<f32>>,
}

static EFFNET_DSP: OnceLock<EffnetDsp> = OnceLock::new();

fn effnet_dsp() -> &'static EffnetDsp {
    EFFNET_DSP.get_or_init(|| {
        let hann = (0..FRAME_SIZE)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / FRAME_SIZE as f32).cos()))
            .collect();
        let filterbank = build_mel_filterbank();
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FRAME_SIZE);
        EffnetDsp {
            hann,
            filterbank,
            fft,
        }
    })
}

/// Compute Essentia-compatible `[n_patches, 128, 96]` log-mel spectrogram patches
/// from 16 kHz mono f32 PCM.
pub fn compute_effnet_patches(pcm: &[f32]) -> (usize, Vec<f32>) {
    // Take a representative middle slice up to 45s so long intros/outros don't dominate.
    let slice = if pcm.len() > MAX_WINDOW_SAMPLES {
        let start = (pcm.len() - MAX_WINDOW_SAMPLES) / 2;
        &pcm[start..start + MAX_WINDOW_SAMPLES]
    } else {
        pcm
    };

    if slice.len() < FRAME_SIZE {
        return (0, Vec::new());
    }

    let n_frames = (slice.len() - FRAME_SIZE) / HOP_SIZE + 1;
    if n_frames < PATCH_FRAMES {
        return (0, Vec::new());
    }

    let dsp = effnet_dsp();
    let hann = &dsp.hann;
    let filterbank = &dsp.filterbank;
    let fft = &dsp.fft;
    let mut buf = vec![Complex::new(0.0_f32, 0.0_f32); FRAME_SIZE];
    let mut power = vec![0.0_f32; N_BINS];
    let mut frames = Vec::with_capacity(n_frames * N_MELS);

    for f in 0..n_frames {
        let offset = f * HOP_SIZE;
        for i in 0..FRAME_SIZE {
            buf[i] = Complex::new(slice[offset + i] * hann[i], 0.0);
        }
        fft.process(&mut buf);
        for (dst, c) in power.iter_mut().zip(buf.iter().take(N_BINS)) {
            *dst = c.re * c.re + c.im * c.im;
        }
        for band in filterbank {
            let mut energy = 0.0_f32;
            for &(bin, w) in band {
                energy += power[bin] * w;
            }
            // Essentia TensorflowInputMusiCNN log compression.
            frames.push((10_000.0 * energy + 1.0).log10());
        }
    }

    let total_patches = (n_frames - PATCH_FRAMES) / PATCH_HOP + 1;
    let n_patches = total_patches.min(MAX_PATCHES);
    let step = if total_patches > MAX_PATCHES {
        (total_patches - 1) as f32 / (MAX_PATCHES - 1) as f32
    } else {
        1.0
    };

    let mut out = Vec::with_capacity(n_patches * PATCH_FRAMES * N_MELS);
    for p in 0..n_patches {
        let patch_idx = (p as f32 * step).round() as usize;
        let start_frame = patch_idx * PATCH_HOP;
        let start_el = start_frame * N_MELS;
        let end_el = (start_frame + PATCH_FRAMES) * N_MELS;
        out.extend_from_slice(&frames[start_el..end_el]);
    }

    (n_patches, out)
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| x as f64 * y as f64)
        .sum();
    dot.clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_round_trip_preserves_cosine_similarity() {
        let mut v: Vec<f32> = (0..EMBEDDING_DIM)
            .map(|i| ((i as f32 * 0.13).sin()) * 0.5)
            .collect();
        l2_normalize(&mut v);
        let q = quantize_unit_vec(&v);
        let restored = dequantize_unit_vec(&q);
        let sim = cosine_similarity(&v, &restored);
        assert!(
            sim > 0.9995,
            "expected >0.9995 cosine similarity, got {sim}"
        );
    }

    #[test]
    fn effnet_mel_patches_have_expected_shape_and_finite_values() {
        // 6 seconds of 440 Hz sine wave at 16 kHz.
        let pcm: Vec<f32> = (0..SAMPLE_RATE * 6)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.3)
            .collect();
        let (n_patches, data) = compute_effnet_patches(&pcm);
        assert!((2..=MAX_PATCHES).contains(&n_patches));
        assert_eq!(data.len(), n_patches * PATCH_FRAMES * N_MELS);
        assert!(data.iter().all(|v| v.is_finite() && *v >= 0.0));
    }
}
