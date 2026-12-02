//! Local ML forced alignment for lyrics using Wav2Vec2 CTC via ONNX Runtime (`ort`).
//!
//! Decodes track audio to 16 kHz mono PCM via GStreamer, runs chunked ONNX
//! inference on `onnx-community/wav2vec2-base-960h-ONNX` (INT8, ~95 MB,
//! downloaded on demand), and performs exact CTC Viterbi forced alignment
//! against known lyric lines to produce accurate line-level timestamps.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use gstreamer as gst;
use gstreamer::prelude::*;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::error::{HushError, Result};
use crate::server::types::LyricLine;

pub const ALIGN_MODEL_NAME: &str = "wav2vec2-base-960h (INT8)";
const ALIGN_MODEL_FILENAME: &str = "wav2vec2-base-960h-int8.onnx";
const ALIGN_MODEL_URL: &str =
    "https://huggingface.co/onnx-community/wav2vec2-base-960h-ONNX/resolve/main/onnx/model_int8.onnx";

const SAMPLE_RATE: usize = 16_000;
/// Wav2Vec2 CNN feature extractor stride is 320 samples (20 ms per frame at 16 kHz).
const FRAME_HOP_SAMPLES: usize = 320;
const FRAME_MS: f64 = 20.0;
const VOCAB_SIZE: usize = 32;
const BLANK_ID: usize = 0;
const SPACE_ID: usize = 4;

/// 25s core + 2.5s overlap on each side = 30s inference windows.
const CHUNK_CORE_SAMPLES: usize = 25 * SAMPLE_RATE;
const CHUNK_OVERLAP_SAMPLES: usize = 2_500 * (SAMPLE_RATE / 1000);

/// Cap decoded audio at 15 minutes to keep memory bounded on unusually long files.
const MAX_PCM_SAMPLES: usize = 15 * 60 * SAMPLE_RATE;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignModelStatus {
    pub ready: bool,
    pub size_bytes: u64,
    pub model_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignModelProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub stage: String,
}

/// Manages the cached ONNX model, lazy ONNX Runtime session, and per-track
/// aligned line cache.
#[derive(Clone)]
pub struct AlignEngine {
    model_dir: PathBuf,
    http: reqwest::Client,
    session: Arc<Mutex<Option<Session>>>,
    /// In-memory cache of `(track_id, text_hash) -> aligned LyricLine[]`.
    cache: Arc<Mutex<HashMap<String, Vec<LyricLine>>>>,
}

impl AlignEngine {
    pub fn new(app_data_dir: PathBuf, http: reqwest::Client) -> Self {
        Self {
            model_dir: app_data_dir.join("models"),
            http,
            session: Arc::new(Mutex::new(None)),
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn model_path(&self) -> PathBuf {
        self.model_dir.join(ALIGN_MODEL_FILENAME)
    }

    pub fn status(&self) -> AlignModelStatus {
        let path = self.model_path();
        let meta = std::fs::metadata(&path).ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let ready = size_bytes > 10_000_000;
        AlignModelStatus {
            ready,
            size_bytes,
            model_name: ALIGN_MODEL_NAME.to_string(),
        }
    }

    pub fn get_cached(&self, track_id: &str, lines: &[String]) -> Option<Vec<LyricLine>> {
        let key = align_cache_key(track_id, lines);
        self.cache.lock().ok()?.get(&key).cloned()
    }

    pub fn put_cached(&self, track_id: &str, lines: &[String], aligned: Vec<LyricLine>) {
        let key = align_cache_key(track_id, lines);
        if let Ok(mut guard) = self.cache.lock() {
            if guard.len() >= 64 {
                guard.clear();
            }
            guard.insert(key, aligned);
        }
    }

    /// Download the INT8 Wav2Vec2 ONNX model from HuggingFace if not already on disk.
    pub async fn ensure_model(&self, app: &AppHandle) -> Result<PathBuf> {
        let path = self.model_path();
        if self.status().ready {
            return Ok(path);
        }

        tokio::fs::create_dir_all(&self.model_dir).await?;
        let tmp_path = path.with_extension("onnx.tmp");

        let _ = app.emit(
            "align://model-progress",
            AlignModelProgress {
                downloaded: 0,
                total: None,
                stage: "downloading".to_string(),
            },
        );

        let response =
            self.http.get(ALIGN_MODEL_URL).send().await.map_err(|e| {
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

        while let Some(chunk) = stream.next().await {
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
                        downloaded,
                        total,
                        stage: "downloading".to_string(),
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
                downloaded,
                total: Some(downloaded),
                stage: "ready".to_string(),
            },
        );
        Ok(path)
    }

    /// Run full ML line-by-line forced alignment on `audio_uri` for `plain_lines`.
    pub fn align_lines_blocking(
        &self,
        model_path: &Path,
        audio_uri: &str,
        plain_lines: &[String],
    ) -> Result<Vec<LyricLine>> {
        let non_empty: Vec<String> = plain_lines
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if non_empty.is_empty() {
            return Err(HushError::Other("No lyric lines to align.".into()));
        }

        // 1. Decode track to 16 kHz mono F32LE PCM via GStreamer.
        let pcm = decode_pcm_16k(audio_uri)?;
        if pcm.len() < SAMPLE_RATE / 2 {
            return Err(HushError::Other(
                "Decoded audio is too short to align.".into(),
            ));
        }

        // 2. Load (or reuse) the ONNX Runtime session and run chunked Wav2Vec2 inference.
        let mut guard = self
            .session
            .lock()
            .map_err(|_| HushError::Other("Aligner session lock poisoned.".into()))?;
        if guard.is_none() {
            let env = ort::init()
                .build()
                .map_err(|e| HushError::Other(format!("ONNX environment init failed: {e}")))?;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 6))
                .unwrap_or(4);
            let session = Session::builder(&env)
                .map_err(|e| HushError::Other(format!("ONNX session builder failed: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| HushError::Other(format!("ONNX optimization level failed: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| HushError::Other(format!("ONNX threads config failed: {e}")))?
                .commit_from_file(model_path)
                .map_err(|e| {
                    HushError::Other(format!("Failed to load Wav2Vec2 ONNX model: {e}"))
                })?;
            *guard = Some(session);
        }
        let session = guard
            .as_mut()
            .ok_or_else(|| HushError::Other("ONNX session unavailable.".into()))?;

        let log_probs = run_chunked_wav2vec2(session, &pcm)?;
        drop(guard);

        // 3. Exact CTC Viterbi forced alignment across all lines.
        let aligned = ctc_viterbi_align_lines(&log_probs, &non_empty)?;
        Ok(aligned)
    }
}

fn align_cache_key(track_id: &str, lines: &[String]) -> String {
    let mut hash: u64 = 14695981039346656037;
    for line in lines {
        for b in line.trim().as_bytes() {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(1099511628211);
        }
        hash ^= b'\n' as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    format!("{track_id}:{hash:016x}")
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

/// Run Wav2Vec2 ONNX in overlapping 30s chunks and stitch into 50 Hz log-probabilities.
fn run_chunked_wav2vec2(session: &mut Session, pcm: &[f32]) -> Result<Vec<[f32; VOCAB_SIZE]>> {
    let total_samples = pcm.len();
    let expected_frames = total_samples / FRAME_HOP_SAMPLES;
    let mut stitched: Vec<[f32; VOCAB_SIZE]> = Vec::with_capacity(expected_frames + 32);

    let mut core_start = 0usize;
    while core_start < total_samples {
        let core_end = (core_start + CHUNK_CORE_SAMPLES).min(total_samples);
        let win_start = core_start.saturating_sub(CHUNK_OVERLAP_SAMPLES);
        let win_end = (core_end + CHUNK_OVERLAP_SAMPLES).min(total_samples);

        // Zero-mean, unit-variance normalize this window (exact Wav2Vec2FeatureExtractor).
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

        let input_tensor = Tensor::from_array(([1usize, normalized.len()], normalized))
            .map_err(|e| HushError::Other(format!("ONNX tensor creation failed: {e}")))?;

        let outputs = session
            .run(ort::inputs![input_tensor])
            .map_err(|e| HushError::Other(format!("Wav2Vec2 inference failed: {e}")))?;

        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| HushError::Other(format!("Failed to read Wav2Vec2 logits: {e}")))?;

        if shape.len() != 3 || shape[2] as usize != VOCAB_SIZE {
            return Err(HushError::Other(format!(
                "Unexpected Wav2Vec2 output shape: {shape:?}"
            )));
        }

        let t_frames = shape[1] as usize;
        let left_trim = (core_start - win_start) / FRAME_HOP_SAMPLES;
        let keep_frames = (core_end - core_start) / FRAME_HOP_SAMPLES;
        let right_end = (left_trim + keep_frames).min(t_frames);

        for f in left_trim..right_end {
            let offset = f * VOCAB_SIZE;
            let row = &data[offset..offset + VOCAB_SIZE];
            stitched.push(log_softmax_32(row));
        }

        core_start = core_end;
    }

    if stitched.is_empty() {
        return Err(HushError::Other(
            "Wav2Vec2 produced zero acoustic frames.".into(),
        ));
    }
    Ok(stitched)
}

#[inline]
fn log_softmax_32(logits: &[f32]) -> [f32; VOCAB_SIZE] {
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
    let mut out = [0.0f32; VOCAB_SIZE];
    for (i, &v) in logits.iter().enumerate() {
        out[i] = v - log_sum;
    }
    out
}

/// Map a character (with basic Latin diacritic folding) to a Wav2Vec2 vocab ID.
fn char_to_vocab_id(ch: char) -> Option<usize> {
    let folded = match ch {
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
    };
    match folded {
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
    }
}

/// Tokenize a line into Wav2Vec2 vocab IDs (A-Z, ', separated by `|`).
fn tokenize_line(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut prev_space = true;
    for ch in text.chars() {
        if let Some(id) = char_to_vocab_id(ch) {
            out.push(id);
            prev_space = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '—' || ch == '/') && !prev_space {
            out.push(SPACE_ID);
            prev_space = true;
        }
    }
    while out.last() == Some(&SPACE_ID) {
        out.pop();
    }
    out
}

/// Exact CTC Viterbi forced alignment of `lines` against 50 Hz `log_probs`.
///
/// Returns one `LyricLine` per input line with globally optimal `start_ms` and
/// `end_ms`. Long instrumental intros, bridges, and pauses are absorbed by the
/// CTC `<pad>` blank state.
pub fn ctc_viterbi_align_lines(
    log_probs: &[[f32; VOCAB_SIZE]],
    lines: &[String],
) -> Result<Vec<LyricLine>> {
    let t_len = log_probs.len();
    if t_len == 0 || lines.is_empty() {
        return Err(HushError::Other(
            "Cannot run CTC alignment on empty audio or lyrics.".into(),
        ));
    }

    // Build flat token sequence across all lines, recording each line's token span.
    let mut tokens: Vec<usize> = Vec::new();
    let mut line_spans: Vec<Option<(usize, usize)>> = Vec::with_capacity(lines.len());

    for line in lines {
        let toks = tokenize_line(line);
        if toks.is_empty() {
            line_spans.push(None);
            continue;
        }
        if !tokens.is_empty() {
            tokens.push(SPACE_ID);
        }
        let start = tokens.len();
        tokens.extend_from_slice(&toks);
        let end = tokens.len(); // exclusive
        line_spans.push(Some((start, end)));
    }

    if tokens.is_empty() {
        return Err(HushError::Other(
            "Lyrics contain no alignable Latin characters.".into(),
        ));
    }

    // CTC extended state sequence: [BLANK, tok[0], BLANK, tok[1], ..., BLANK]
    let num_tokens = tokens.len();
    let s_len = 2 * num_tokens + 1;

    // Guard against degenerate case where lyrics have more tokens than audio frames.
    if num_tokens >= t_len {
        return Err(HushError::Other(
            "Audio is shorter than the lyric token count.".into(),
        ));
    }

    let mut state_tok = vec![BLANK_ID; s_len];
    for (i, &tok) in tokens.iter().enumerate() {
        state_tok[2 * i + 1] = tok;
    }

    // Compact backpointer table: 0 = stay, 1 = from s-1, 2 = from s-2.
    let mut back = vec![0u8; t_len * s_len];
    let mut prev = vec![f32::NEG_INFINITY; s_len];
    let mut curr = vec![f32::NEG_INFINITY; s_len];

    // Initialization at t = 0: can start at blank (0) or first token (1).
    prev[0] = log_probs[0][BLANK_ID];
    if s_len > 1 {
        prev[1] = log_probs[0][state_tok[1]];
    }

    for (t, lp) in log_probs.iter().enumerate().skip(1) {
        let row_off = t * s_len;
        curr.fill(f32::NEG_INFINITY);

        // Feasibility bounds so we don't waste work on unreachable states.
        let max_s = (2 * t + 2).min(s_len);
        let min_s = s_len.saturating_sub(2 * (t_len - t) + 1);

        for s in min_s..max_s {
            let mut best = prev[s];
            let mut bp = 0u8;

            if s >= 1 && prev[s - 1] > best {
                best = prev[s - 1];
                bp = 1;
            }
            if s >= 2
                && state_tok[s] != BLANK_ID
                && state_tok[s] != state_tok[s - 2]
                && prev[s - 2] > best
            {
                best = prev[s - 2];
                bp = 2;
            }

            if best.is_finite() {
                curr[s] = best + lp[state_tok[s]];
                back[row_off + s] = bp;
            }
        }

        std::mem::swap(&mut prev, &mut curr);
    }

    // Best final state is either the trailing blank (s_len - 1) or last token (s_len - 2).
    let mut s = if s_len >= 2 && prev[s_len - 2] > prev[s_len - 1] {
        s_len - 2
    } else {
        s_len - 1
    };

    // Backtrack to find the first and last frame assigned to each token index.
    let mut tok_first = vec![usize::MAX; num_tokens];
    let mut tok_last = vec![0usize; num_tokens];

    for t in (0..t_len).rev() {
        if s % 2 == 1 {
            let tok_idx = s / 2;
            if t < tok_first[tok_idx] {
                tok_first[tok_idx] = t;
            }
            if t > tok_last[tok_idx] {
                tok_last[tok_idx] = t;
            }
        }
        if t > 0 {
            let bp = back[t * s_len + s];
            s = s.saturating_sub(bp as usize);
        }
    }

    let total_ms = (t_len as f64 * FRAME_MS).round() as u64;
    let mut results: Vec<LyricLine> = Vec::with_capacity(lines.len());
    let mut prev_start_ms: u64 = 0;

    for (i, line_text) in lines.iter().enumerate() {
        let (start_ms, end_ms) = if let Some((tok_start, tok_end)) = line_spans[i] {
            let first_f = (tok_start..tok_end)
                .map(|k| tok_first[k])
                .filter(|&f| f != usize::MAX)
                .min();
            let last_f = (tok_start..tok_end).map(|k| tok_last[k]).max().unwrap_or(0);
            if let Some(f0) = first_f {
                let s_ms = ((f0 as f64) * FRAME_MS).round() as u64;
                let e_ms = (((last_f + 1) as f64) * FRAME_MS).round() as u64;
                (s_ms, e_ms.max(s_ms + 200))
            } else {
                (prev_start_ms, (prev_start_ms + 2000).min(total_ms))
            }
        } else {
            (prev_start_ms, (prev_start_ms + 2000).min(total_ms))
        };

        let clamped_start = start_ms.max(prev_start_ms);
        let clamped_end = end_ms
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

    #[test]
    fn ctc_viterbi_aligns_lines_past_instrumental_intro_and_gap() {
        // 300 frames = 6.0 seconds at 20ms/frame.
        // Instrumental intro: frames 0..50 (0.0s..1.0s)
        // Line 1 "HI": frames 50..70 (1.0s..1.4s)
        // Instrumental gap: frames 70..180 (1.4s..3.6s)
        // Line 2 "GO": frames 180..210 (3.6s..4.2s)
        let mut lp = vec![[-6.0f32; VOCAB_SIZE]; 300];
        for row in &mut lp {
            row[BLANK_ID] = -0.05;
        }

        // Line 1: H (11) at frames 50..58, I (10) at frames 60..68
        for row in &mut lp[50..58] {
            row[BLANK_ID] = -4.0;
            row[11] = -0.05;
        }
        for row in &mut lp[60..68] {
            row[BLANK_ID] = -4.0;
            row[10] = -0.05;
        }

        // Line 2: G (21) at frames 180..192, O (8) at frames 195..208
        for row in &mut lp[180..192] {
            row[BLANK_ID] = -4.0;
            row[21] = -0.05;
        }
        for row in &mut lp[195..208] {
            row[BLANK_ID] = -4.0;
            row[8] = -0.05;
        }

        let lines = vec!["Hi".to_string(), "Go".to_string()];
        let aligned = ctc_viterbi_align_lines(&lp, &lines).expect("alignment succeeds");
        assert_eq!(aligned.len(), 2);
        // Line 1 should start right around 1000ms (frame 50)
        assert!((aligned[0].start_ms as i64 - 1000).abs() <= 40);
        // Line 2 should start right around 3600ms (frame 180)
        assert!((aligned[1].start_ms as i64 - 3600).abs() <= 40);
    }
}
