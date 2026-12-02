//! Local Whisper-Base ONNX forced alignment using Cross-Attention DTW.
//!
//! Uses `onnx-community/whisper-base_timestamped` (INT8 encoder ~23 MB + INT8
//! decoder ~53 MB + GPT-2 BPE vocab/merges ~1.5 MB). Because the lyrics are
//! already known, we run the decoder in a **single non-autoregressive forward
//! pass** per 30s chunk, extract the 8 official Whisper-Base alignment heads
//! (`cross_attentions`), and run Dynamic Time Warping (DTW) to get 20 ms
//! token/syllable/word/line timestamps and decoder probabilities.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ort::session::Session;
use ort::value::Tensor;
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::align::{
    split_line_into_units, AlignGranularity, AlignModelId, AlignedLineDebug, AlignedSyllableDebug,
    SyllableAlignDebugResult,
};
use crate::error::{HushError, Result};
use crate::server::types::{LyricLine, LyricSyllable};

pub const WHISPER_ENCODER_FILENAME: &str = "whisper-base-encoder-int8.onnx";
pub const WHISPER_DECODER_FILENAME: &str = "whisper-base-decoder-int8.onnx";
pub const WHISPER_VOCAB_FILENAME: &str = "whisper-base-vocab.json";
pub const WHISPER_MERGES_FILENAME: &str = "whisper-base-merges.txt";

pub const WHISPER_ENCODER_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/onnx/encoder_model_int8.onnx";
pub const WHISPER_DECODER_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/onnx/decoder_model_int8.onnx";
pub const WHISPER_VOCAB_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/vocab.json";
pub const WHISPER_MERGES_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/merges.txt";

pub const WHISPER_ENCODER_MIN_BYTES: u64 = 15_000_000;
pub const WHISPER_DECODER_MIN_BYTES: u64 = 35_000_000;

const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 400;
const HOP_LENGTH: usize = 160;
const N_MELS: usize = 80;
const N_MEL_FRAMES: usize = 3000;
const CHUNK_SAMPLES: usize = 30 * SAMPLE_RATE; // 480,000 samples = 30.0s
const ENCODER_FRAMES: usize = 1500; // 20 ms/frame
const FRAME_MS: f64 = 20.0;

// Whisper-Base special token IDs.
const SOT_TOKEN: i64 = 50258; // <|startoftranscript|>
const EN_TOKEN: i64 = 50259; // <|en|>
const TRANSCRIBE_TOKEN: i64 = 50359; // <|transcribe|>
const NO_TIMESTAMPS_TOKEN: i64 = 50363; // <|notimestamps|>
const EOT_TOKEN: i64 = 50257; // <|endoftext|>
const PROMPT_PREFIX: [i64; 4] = [SOT_TOKEN, EN_TOKEN, TRANSCRIBE_TOKEN, NO_TIMESTAMPS_TOKEN];

/// Official OpenAI Whisper-Base alignment heads `(decoder_layer, head_index)`.
const ALIGNMENT_HEADS: [(usize, usize); 8] = [
    (3, 1),
    (4, 2),
    (4, 3),
    (4, 7),
    (5, 1),
    (5, 2),
    (5, 4),
    (5, 6),
];

/// Paths to the 4 Whisper-Base ONNX & tokenizer assets on disk.
#[derive(Debug, Clone)]
pub struct WhisperAssetPaths {
    pub encoder: std::path::PathBuf,
    pub decoder: std::path::PathBuf,
    pub vocab: std::path::PathBuf,
    pub merges: std::path::PathBuf,
}

/// Loaded Whisper-Base ONNX sessions + byte-level BPE tokenizer.
pub struct WhisperState {
    pub encoder: Session,
    pub decoder: Session,
    pub tokenizer: WhisperTokenizer,
}

/// Pure-Rust GPT-2 / Whisper byte-level BPE tokenizer.
pub struct WhisperTokenizer {
    encoder: HashMap<String, i64>,
    bpe_ranks: HashMap<(String, String), usize>,
    byte_encoder: [char; 256],
}

impl WhisperTokenizer {
    pub fn load(vocab_path: &Path, merges_path: &Path) -> Result<Self> {
        let vocab_str = std::fs::read_to_string(vocab_path)
            .map_err(|e| HushError::Other(format!("Failed to read Whisper vocab.json: {e}")))?;
        let encoder: HashMap<String, i64> = serde_json::from_str(&vocab_str)
            .map_err(|e| HushError::Other(format!("Failed to parse Whisper vocab.json: {e}")))?;

        let merges_str = std::fs::read_to_string(merges_path)
            .map_err(|e| HushError::Other(format!("Failed to read Whisper merges.txt: {e}")))?;
        let mut bpe_ranks = HashMap::new();
        for (rank, line) in merges_str.lines().enumerate() {
            if rank == 0 && line.starts_with("#version") {
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
                bpe_ranks.insert((a.to_string(), b.to_string()), rank);
            }
        }

        Ok(Self {
            encoder,
            bpe_ranks,
            byte_encoder: build_gpt2_byte_encoder(),
        })
    }

    /// Encode `text` into Whisper BPE token IDs.
    pub fn encode(&self, text: &str) -> Vec<i64> {
        let mut ids = Vec::new();
        // Split into GPT-2-style chunks keeping leading spaces attached to words.
        for chunk in split_bpe_chunks(text) {
            let encoded: String = chunk
                .as_bytes()
                .iter()
                .map(|&b| self.byte_encoder[b as usize])
                .collect();
            for piece in self.bpe(&encoded) {
                if let Some(&id) = self.encoder.get(&piece) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    fn bpe(&self, token: &str) -> Vec<String> {
        let mut word: Vec<String> = token.chars().map(|c| c.to_string()).collect();
        if word.len() <= 1 {
            return word;
        }
        loop {
            let mut best_rank = usize::MAX;
            let mut best_pair: Option<(String, String)> = None;
            for i in 0..word.len().saturating_sub(1) {
                let pair = (word[i].clone(), word[i + 1].clone());
                if let Some(&rank) = self.bpe_ranks.get(&pair) {
                    if rank < best_rank {
                        best_rank = rank;
                        best_pair = Some(pair);
                    }
                }
            }
            let Some((first, second)) = best_pair else {
                break;
            };
            let mut merged = Vec::with_capacity(word.len());
            let mut i = 0usize;
            while i < word.len() {
                if i + 1 < word.len() && word[i] == first && word[i + 1] == second {
                    merged.push(format!("{first}{second}"));
                    i += 2;
                } else {
                    merged.push(word[i].clone());
                    i += 1;
                }
            }
            word = merged;
            if word.len() <= 1 {
                break;
            }
        }
        word
    }
}

/// Exact OpenAI GPT-2 byte-to-unicode table so byte-level BPE matches `vocab.json`.
fn build_gpt2_byte_encoder() -> [char; 256] {
    let mut table = ['\0'; 256];
    let mut is_direct = [false; 256];
    for b in 33u8..=126 {
        is_direct[b as usize] = true;
    }
    for b in 161u8..=172 {
        is_direct[b as usize] = true;
    }
    for b in 174u8..=255 {
        is_direct[b as usize] = true;
    }
    let mut extra: u32 = 256;
    for b in 0u32..256 {
        if is_direct[b as usize] {
            table[b as usize] = char::from_u32(b).unwrap_or('?');
        } else {
            table[b as usize] = char::from_u32(extra).unwrap_or('?');
            extra += 1;
        }
    }
    table
}

/// Lightweight GPT-2 pre-tokenizer keeping a single leading space attached to words.
fn split_bpe_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' ' {
            if !cur.is_empty() {
                chunks.push(std::mem::take(&mut cur));
            }
            cur.push(' ');
        } else if c.is_alphanumeric() || c == '\'' {
            cur.push(c);
        } else {
            if !cur.is_empty() && cur != " " {
                chunks.push(std::mem::take(&mut cur));
            }
            cur.push(c);
            if chars.peek().is_none_or(|&n| n != c) {
                chunks.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// Build Slaney-normalized 80-bin mel filterbank (`[N_MELS, N_FFT / 2 + 1]`).
fn build_mel_filters() -> Vec<f32> {
    let n_freqs = N_FFT / 2 + 1;
    let f_min = 0.0f64;
    let f_max = (SAMPLE_RATE as f64) * 0.5;

    // Slaney mel scale (matches librosa.filters.mel(..., htk=False, norm="slaney")).
    let hz_to_mel = |hz: f64| -> f64 {
        let f_sp = 200.0 / 3.0;
        let min_log_hz = 1000.0;
        let min_log_mel = min_log_hz / f_sp;
        let logstep = (6.4f64).ln() / 27.0;
        if hz >= min_log_hz {
            min_log_mel + (hz / min_log_hz).ln() / logstep
        } else {
            hz / f_sp
        }
    };
    let mel_to_hz = |mel: f64| -> f64 {
        let f_sp = 200.0 / 3.0;
        let min_log_hz = 1000.0;
        let min_log_mel = min_log_hz / f_sp;
        let logstep = (6.4f64).ln() / 27.0;
        if mel >= min_log_mel {
            min_log_hz * (logstep * (mel - min_log_mel)).exp()
        } else {
            f_sp * mel
        }
    };

    let mel_min = hz_to_mel(f_min);
    let mel_max = hz_to_mel(f_max);
    let mut mel_pts = Vec::with_capacity(N_MELS + 2);
    for i in 0..(N_MELS + 2) {
        let m = mel_min + (mel_max - mel_min) * (i as f64) / ((N_MELS + 1) as f64);
        mel_pts.push(mel_to_hz(m));
    }

    let fft_freqs: Vec<f64> = (0..n_freqs)
        .map(|k| (k as f64) * (SAMPLE_RATE as f64) / (N_FFT as f64))
        .collect();

    let mut weights = vec![0.0f32; N_MELS * n_freqs];
    for m in 0..N_MELS {
        let f_left = mel_pts[m];
        let f_center = mel_pts[m + 1];
        let f_right = mel_pts[m + 2];
        let enorm = 2.0 / (f_right - f_left).max(1e-9);
        for (k, &freq) in fft_freqs.iter().enumerate() {
            let lower = (freq - f_left) / (f_center - f_left).max(1e-9);
            let upper = (f_right - freq) / (f_right - f_center).max(1e-9);
            let w = lower.min(upper).max(0.0) * enorm;
            weights[m * n_freqs + k] = w as f32;
        }
    }
    weights
}

/// Compute Whisper's `[1, 80, 3000]` log-mel spectrogram for a ≤30s 16 kHz mono slice.
pub fn compute_log_mel_80(pcm: &[f32]) -> Vec<f32> {
    let n_freqs = N_FFT / 2 + 1;
    let pad = N_FFT / 2;
    let mut padded = vec![0.0f32; CHUNK_SAMPLES + 2 * pad];
    let copy_len = pcm.len().min(CHUNK_SAMPLES);
    padded[pad..pad + copy_len].copy_from_slice(&pcm[..copy_len]);
    // Reflect padding on left edge.
    for (i, slot) in padded.iter_mut().enumerate().take(pad) {
        let src = (pad - i).min(copy_len.saturating_sub(1));
        *slot = if copy_len > 0 { pcm[src] } else { 0.0 };
    }

    let window: Vec<f32> = (0..N_FFT)
        .map(|i| (0.5 * (1.0 - (2.0 * PI * i as f64 / N_FFT as f64).cos())) as f32)
        .collect();
    let mel_filters = build_mel_filters();

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N_FFT);
    let mut buf = vec![Complex::new(0.0f32, 0.0f32); N_FFT];
    let mut power = vec![0.0f32; n_freqs];

    let mut mel = vec![0.0f32; N_MELS * N_MEL_FRAMES];
    let mut max_log = f32::NEG_INFINITY;

    for t in 0..N_MEL_FRAMES {
        let start = t * HOP_LENGTH;
        for n in 0..N_FFT {
            buf[n] = Complex::new(padded[start + n] * window[n], 0.0);
        }
        fft.process(&mut buf);
        for k in 0..n_freqs {
            power[k] = buf[k].norm_sqr();
        }
        for m in 0..N_MELS {
            let row = &mel_filters[m * n_freqs..(m + 1) * n_freqs];
            let mut sum = 0.0f32;
            for k in 0..n_freqs {
                sum += row[k] * power[k];
            }
            let lv = sum.max(1e-10).log10();
            if lv > max_log {
                max_log = lv;
            }
            mel[m * N_MEL_FRAMES + t] = lv;
        }
    }

    let floor = max_log - 8.0;
    for v in &mut mel {
        *v = (v.max(floor) + 4.0) / 4.0;
    }
    mel
}

/// Run Whisper encoder on a ≤30s PCM slice and return `(shape, flat_hidden_states)`.
fn run_encoder(encoder: &mut Session, pcm_chunk: &[f32]) -> Result<([usize; 3], Vec<f32>)> {
    let mel = compute_log_mel_80(pcm_chunk);
    let input_tensor = Tensor::from_array(([1usize, N_MELS, N_MEL_FRAMES], mel))
        .map_err(|e| HushError::Other(format!("Whisper encoder tensor failed: {e}")))?;

    let input_name = encoder
        .inputs()
        .first()
        .map(|i| i.name().to_string())
        .unwrap_or_else(|| "input_features".to_string());

    let outputs = encoder
        .run(ort::inputs![input_name.as_str() => input_tensor])
        .map_err(|e| HushError::Other(format!("Whisper encoder inference failed: {e}")))?;

    let (shape, raw) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| HushError::Other(format!("Failed to read Whisper encoder output: {e}")))?;
    if shape.len() != 3 {
        return Err(HushError::Other(format!(
            "Unexpected Whisper encoder output shape: {shape:?}"
        )));
    }
    Ok((
        [shape[0] as usize, shape[1] as usize, shape[2] as usize],
        raw.to_vec(),
    ))
}

/// 7-frame median filter along time for one token row of cross-attention.
fn median_filter_7(row: &[f32]) -> Vec<f32> {
    let n = row.len();
    let mut out = Vec::with_capacity(n);
    let mut win = [0.0f32; 7];
    for i in 0..n {
        for (k, slot) in win.iter_mut().enumerate() {
            let idx = (i as isize + k as isize - 3).clamp(0, (n - 1) as isize) as usize;
            *slot = row[idx];
        }
        win.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        out.push(win[3]);
    }
    out
}

/// Dynamic Time Warping on a `[M, T]` cost matrix (`-attention_weights`).
/// Returns `(start_frame, end_frame)` (inclusive, relative to `0..T`) for each token `0..M`.
pub fn dtw_align_matrix(weights: &[Vec<f32>]) -> Vec<(usize, usize)> {
    let m = weights.len();
    if m == 0 {
        return Vec::new();
    }
    let t = weights[0].len();
    if t == 0 {
        return vec![(0, 0); m];
    }

    let mut cost = vec![vec![f32::INFINITY; t + 1]; m + 1];
    let mut trace = vec![vec![0u8; t + 1]; m + 1];
    cost[0][0] = 0.0;

    for i in 1..=m {
        for j in 1..=t {
            let c = -weights[i - 1][j - 1];
            let diag = cost[i - 1][j - 1];
            let up = cost[i - 1][j];
            let left = cost[i][j - 1];

            let (best, dir) = if diag <= up && diag <= left {
                (diag, 0u8)
            } else if up <= left {
                (up, 1u8)
            } else {
                (left, 2u8)
            };
            cost[i][j] = c + best;
            trace[i][j] = dir;
        }
    }

    let mut tok_first = vec![usize::MAX; m];
    let mut tok_last = vec![0usize; m];
    let (mut i, mut j) = (m, t);
    while i > 0 && j > 0 {
        let ti = i - 1;
        let fj = j - 1;
        if fj < tok_first[ti] {
            tok_first[ti] = fj;
        }
        if fj > tok_last[ti] {
            tok_last[ti] = fj;
        }
        match trace[i][j] {
            0 => {
                i -= 1;
                j -= 1;
            }
            1 => {
                i -= 1;
            }
            _ => {
                j -= 1;
            }
        }
    }

    let mut out = Vec::with_capacity(m);
    let mut prev = 0usize;
    for k in 0..m {
        let s = if tok_first[k] == usize::MAX {
            prev
        } else {
            tok_first[k]
        };
        let e = tok_last[k].max(s);
        prev = s;
        out.push((s, e));
    }
    out
}

/// Run single-pass Whisper decoder on `text_tokens` against `enc_hidden` and
/// return `(weights[num_tokens][frame_span], token_probs[num_tokens])` sliced to
/// `[f_start..f_end)`.
fn run_decoder_cross_attention(
    decoder: &mut Session,
    enc_shape: [usize; 3],
    enc_hidden: &[f32],
    text_tokens: &[i64],
    f_start: usize,
    f_end: usize,
) -> Result<(Vec<Vec<f32>>, Vec<f32>)> {
    let mut input_ids = Vec::with_capacity(PROMPT_PREFIX.len() + text_tokens.len() + 1);
    input_ids.extend_from_slice(&PROMPT_PREFIX);
    input_ids.extend_from_slice(text_tokens);
    input_ids.push(EOT_TOKEN);

    let seq_len = input_ids.len();
    let ids_tensor = Tensor::from_array(([1usize, seq_len], input_ids.clone()))
        .map_err(|e| HushError::Other(format!("Whisper decoder ids tensor failed: {e}")))?;
    let enc_tensor = Tensor::from_array((enc_shape, enc_hidden.to_vec()))
        .map_err(|e| HushError::Other(format!("Whisper decoder enc tensor failed: {e}")))?;

    let output_names: Vec<String> = decoder
        .outputs()
        .iter()
        .map(|o| o.name().to_string())
        .collect();

    let outputs = decoder
        .run(ort::inputs![
            "input_ids" => ids_tensor,
            "encoder_hidden_states" => enc_tensor,
        ])
        .map_err(|e| HushError::Other(format!("Whisper decoder inference failed: {e}")))?;

    // Extract per-token probabilities from logits[0, PROMPT_LEN + i - 1, tok_id].
    let (logits_shape, logits) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| HushError::Other(format!("Failed to read Whisper logits: {e}")))?;
    let vocab_size = logits_shape[2] as usize;
    let mut token_probs = Vec::with_capacity(text_tokens.len());
    for (i, &tok_id) in text_tokens.iter().enumerate() {
        let pred_pos = PROMPT_PREFIX.len() + i - 1;
        let row = &logits[pred_pos * vocab_size..(pred_pos + 1) * vocab_size];
        let mut max_v = f32::NEG_INFINITY;
        for &v in row {
            if v > max_v {
                max_v = v;
            }
        }
        let mut sum_exp = 0.0f32;
        for &v in row {
            sum_exp += (v - max_v).exp();
        }
        let tid = (tok_id as usize).min(vocab_size - 1);
        let prob = ((row[tid] - max_v).exp() / sum_exp.max(1e-9)).clamp(0.0, 1.0);
        token_probs.push(prob);
    }

    // Locate cross-attention outputs by name (`cross_attentions.{layer}`).
    let mut layer_outputs: HashMap<usize, usize> = HashMap::new();
    for (idx, name) in output_names.iter().enumerate() {
        if let Some(rest) = name.strip_prefix("cross_attentions.") {
            if let Ok(layer) = rest.parse::<usize>() {
                layer_outputs.insert(layer, idx);
            }
        }
    }

    let f_lo = f_start.min(ENCODER_FRAMES.saturating_sub(1));
    let f_hi = f_end.min(ENCODER_FRAMES).max(f_lo + 1);
    let span = f_hi - f_lo;
    let num_tok = text_tokens.len();

    let mut avg_weights = vec![vec![0.0f32; span]; num_tok];
    let mut head_count = 0usize;

    for &(layer, head) in &ALIGNMENT_HEADS {
        let Some(&out_idx) = layer_outputs.get(&layer) else {
            continue;
        };
        let (shape, data) = outputs[out_idx]
            .try_extract_tensor::<f32>()
            .map_err(|e| HushError::Other(format!("Failed to read Whisper cross_attn: {e}")))?;
        if shape.len() != 4 {
            continue;
        }
        let n_heads = shape[1] as usize;
        let s_len = shape[2] as usize;
        let t_len = shape[3] as usize;
        if head >= n_heads || PROMPT_PREFIX.len() + num_tok > s_len || f_hi > t_len {
            continue;
        }

        head_count += 1;
        for (i, avg_row) in avg_weights.iter_mut().enumerate().take(num_tok) {
            let row_idx = PROMPT_PREFIX.len() + i;
            let base = ((head * s_len) + row_idx) * t_len;
            let slice = &data[base + f_lo..base + f_hi];

            // Z-score normalize across the window, then 7-frame median filter.
            let mean = slice.iter().sum::<f32>() / (span as f32);
            let var = slice.iter().map(|&x| (x - mean) * (x - mean)).sum::<f32>() / (span as f32);
            let inv_std = 1.0 / (var + 1e-6).sqrt();
            let norm: Vec<f32> = slice.iter().map(|&x| (x - mean) * inv_std).collect();
            let filtered = median_filter_7(&norm);

            for (j, &v) in filtered.iter().enumerate() {
                avg_row[j] += v;
            }
        }
    }

    if head_count == 0 {
        return Err(HushError::Other(
            "Whisper decoder did not expose cross_attentions outputs.".into(),
        ));
    }

    let inv_heads = 1.0 / (head_count as f32);
    for row in &mut avg_weights {
        for v in row.iter_mut() {
            *v *= inv_heads;
        }
    }

    Ok((avg_weights, token_probs))
}

/// Sliding-window Whisper Cross-Attention DTW forced alignment for plain lyrics.
pub fn whisper_align_lines(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    lines: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<LyricLine>> {
    if pcm_16k.is_empty() || lines.is_empty() {
        return Err(HushError::Other(
            "Cannot run Whisper alignment on empty audio or lyrics.".into(),
        ));
    }

    let total_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
    let mut results: Vec<Option<(u64, u64)>> = vec![None; lines.len()];

    let mut line_cursor = 0usize;
    let mut audio_cursor_samples = 0usize;

    while line_cursor < lines.len() && audio_cursor_samples < pcm_16k.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
        let chunk_end = (audio_cursor_samples + CHUNK_SAMPLES).min(pcm_16k.len());
        let pcm_chunk = &pcm_16k[audio_cursor_samples..chunk_end];
        let valid_frames = ((pcm_chunk.len() as f64) / 320.0).ceil() as usize;
        let valid_frames = valid_frames.clamp(1, ENCODER_FRAMES);
        let is_last_chunk = chunk_end >= pcm_16k.len();

        // Pack lines into this 30s window up to ~160 tokens (leaving plenty of
        // room under Whisper's 448-token limit and ~30s speech budget).
        let mut batch_tokens: Vec<i64> = Vec::new();
        let mut line_tok_spans: Vec<(usize, usize, usize)> = Vec::new();
        let mut end_line = line_cursor;
        while end_line < lines.len() {
            let text = if end_line == line_cursor {
                lines[end_line].clone()
            } else {
                format!(" {}", lines[end_line])
            };
            let toks = state.tokenizer.encode(&text);
            if !batch_tokens.is_empty() && batch_tokens.len() + toks.len() > 160 && !is_last_chunk {
                break;
            }
            if batch_tokens.len() + toks.len() > 420 {
                break;
            }
            let ts = batch_tokens.len();
            batch_tokens.extend_from_slice(&toks);
            let te = batch_tokens.len();
            line_tok_spans.push((end_line, ts, te));
            end_line += 1;
        }

        if batch_tokens.is_empty() {
            break;
        }

        let (enc_shape, enc_hidden) = run_encoder(&mut state.encoder, pcm_chunk)?;
        let (weights, _probs) = run_decoder_cross_attention(
            &mut state.decoder,
            enc_shape,
            &enc_hidden,
            &batch_tokens,
            0,
            valid_frames,
        )?;
        let dtw = dtw_align_matrix(&weights);

        let chunk_origin_ms =
            ((audio_cursor_samples as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
        // Commit lines that finish comfortably before the 30s edge (26.5s) unless
        // this is the final audio chunk.
        let commit_cutoff_frame = if is_last_chunk {
            valid_frames
        } else {
            ((valid_frames as f64) * 0.88).round() as usize
        };

        let mut committed_any = false;
        let mut last_committed_end_frame = 0usize;

        for (line_idx, ts, te) in &line_tok_spans {
            if ts >= te {
                continue;
            }
            let f0 = dtw[*ts].0;
            let f1 = dtw[*te - 1].1;
            if !is_last_chunk && committed_any && f1 >= commit_cutoff_frame {
                break;
            }
            let s_ms = chunk_origin_ms + ((f0 as f64) * FRAME_MS).round() as u64;
            let e_ms = chunk_origin_ms + (((f1 + 1) as f64) * FRAME_MS).round() as u64;
            results[*line_idx] = Some((s_ms, e_ms.max(s_ms + 150)));
            line_cursor = line_idx + 1;
            last_committed_end_frame = f1 + 1;
            committed_any = true;
        }

        if is_last_chunk {
            break;
        }

        if committed_any && last_committed_end_frame > 50 {
            audio_cursor_samples += last_committed_end_frame * 320;
        } else {
            // Advance by 20s if no line was grounded in this chunk (e.g. long intro).
            audio_cursor_samples += 20 * SAMPLE_RATE;
        }
    }

    // Fill any unaligned trailing lines proportionally up to track end.
    let mut out = Vec::with_capacity(lines.len());
    let mut prev_ms = 0u64;
    for (i, text) in lines.iter().enumerate() {
        let (s, e) = results[i].unwrap_or_else(|| {
            let rem = (lines.len() - i) as u64;
            let step = total_ms.saturating_sub(prev_ms) / rem.max(1);
            let s = prev_ms;
            let e = (s + step).min(total_ms).max(s + 200);
            (s, e)
        });
        let cs = s.max(prev_ms);
        let ce = e.max(cs + 150).min(total_ms.max(cs + 150));
        prev_ms = cs;
        out.push(LyricLine {
            start_ms: cs,
            end_ms: Some(ce),
            text: text.clone(),
            syllables: None,
            background: None,
            opposite_aligned: false,
            is_background: false,
        });
    }

    Ok(out)
}

/// Independent per-line windowed syllable/word forced alignment using Whisper
/// Cross-Attention DTW, returning the same `SyllableAlignDebugResult` telemetry
/// as the CTC models.
pub fn whisper_align_syllables_debug(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    timed_lines: &[LyricLine],
    granularity: AlignGranularity,
    vocal_filter: bool,
    vocal_separation: bool,
    cancel: &AtomicBool,
) -> Result<SyllableAlignDebugResult> {
    let started = Instant::now();
    let duration_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;

    // Cache the current 30s encoder output so consecutive lines in the same 30s
    // span reuse the encoder without re-running it.
    let mut cached_chunk: Option<(u64, [usize; 3], Vec<f32>)> = None;

    let mut debug_lines = Vec::with_capacity(timed_lines.len());
    let mut aligned_lines = Vec::with_capacity(timed_lines.len());
    let mut total_conf = 0.0f64;
    let mut total_syls = 0usize;
    let mut regularized_count = 0usize;

    for (i, line) in timed_lines.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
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

        // Ensure the 30s encoder chunk covers [win_start_ms, win_end_ms].
        let need_new_chunk = match &cached_chunk {
            Some((chunk_start_ms, _, _)) => {
                win_start_ms < *chunk_start_ms || win_end_ms > chunk_start_ms + 29_500
            }
            None => true,
        };
        if need_new_chunk {
            let chunk_start_ms = win_start_ms.saturating_sub(500);
            let start_sample =
                ((chunk_start_ms as f64) / 1000.0 * SAMPLE_RATE as f64).floor() as usize;
            let start_sample = start_sample.min(pcm_16k.len().saturating_sub(1));
            let end_sample = (start_sample + CHUNK_SAMPLES).min(pcm_16k.len());
            let (shape, hidden) =
                run_encoder(&mut state.encoder, &pcm_16k[start_sample..end_sample])?;
            cached_chunk = Some((chunk_start_ms, shape, hidden));
        }

        let (chunk_start_ms, enc_shape, enc_hidden) = cached_chunk
            .as_ref()
            .ok_or_else(|| HushError::Other("Whisper encoder chunk missing.".into()))?;

        let rel_f_start =
            (((win_start_ms.saturating_sub(*chunk_start_ms)) as f64) / FRAME_MS).floor() as usize;
        let rel_f_end =
            (((win_end_ms.saturating_sub(*chunk_start_ms)) as f64) / FRAME_MS).ceil() as usize;
        let rel_f_start = rel_f_start.min(ENCODER_FRAMES.saturating_sub(1));
        let rel_f_end = rel_f_end
            .min(ENCODER_FRAMES)
            .max((rel_f_start + 1).min(ENCODER_FRAMES));

        let units = split_line_into_units(&line.text, granularity);
        let mut tokens: Vec<i64> = Vec::new();
        let mut unit_spans: Vec<(usize, usize)> = Vec::with_capacity(units.len());
        for (u_idx, unit) in units.iter().enumerate() {
            let piece = if u_idx == 0 {
                unit.trim_end().to_string()
            } else if units[u_idx - 1].ends_with(' ') {
                format!(" {}", unit.trim_end())
            } else {
                unit.trim_end().to_string()
            };
            let ts = tokens.len();
            tokens.extend_from_slice(&state.tokenizer.encode(&piece));
            let te = tokens.len();
            unit_spans.push((ts, te));
        }

        let (syl_debugs, vocal_activity) = if tokens.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let (weights, probs) = run_decoder_cross_attention(
                &mut state.decoder,
                *enc_shape,
                enc_hidden,
                &tokens,
                rel_f_start,
                rel_f_end,
            )?;
            let dtw = dtw_align_matrix(&weights);

            // Build a normalized vocal-activity visualization curve from max attention per frame.
            let span = weights[0].len();
            let mut act = vec![0.0f32; span];
            for (f, slot) in act.iter_mut().enumerate() {
                let mut mx = f32::NEG_INFINITY;
                for row in &weights {
                    if row[f] > mx {
                        mx = row[f];
                    }
                }
                // Map z-score roughly [-1, +3] into [0, 1].
                *slot = ((mx + 1.0) / 4.0).clamp(0.0, 1.0);
            }

            let mut raw = Vec::with_capacity(units.len());
            let mut prev_ms = win_start_ms;
            for (u_idx, unit) in units.iter().enumerate() {
                let (ts, te) = unit_spans[u_idx];
                if ts < te {
                    let f0 = dtw[ts].0;
                    let f1 = dtw[te - 1].1;
                    let conf = (ts..te).map(|k| probs[k]).sum::<f32>() / ((te - ts) as f32);
                    let s = win_start_ms + ((f0 as f64) * FRAME_MS).round() as u64;
                    let e = win_start_ms + (((f1 + 1) as f64) * FRAME_MS).round() as u64;
                    let cs = s.max(prev_ms);
                    let ce = e.max(cs + 30);
                    prev_ms = cs;
                    raw.push(AlignedSyllableDebug {
                        text: unit.clone(),
                        start_ms: cs,
                        end_ms: ce,
                        confidence: conf,
                        regularized: false,
                    });
                } else {
                    raw.push(AlignedSyllableDebug {
                        text: unit.clone(),
                        start_ms: prev_ms,
                        end_ms: prev_ms + 40,
                        confidence: 0.0,
                        regularized: true,
                    });
                }
            }
            (raw, act)
        };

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
            window_start_ms: win_start_ms,
            window_end_ms: win_end_ms,
            greedy_transcript: "(Whisper Cross-Attention DTW)".to_string(),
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
        model_id: AlignModelId::WhisperBase,
        model_name: AlignModelId::WhisperBase.display_name().to_string(),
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtw_recovers_diagonal_alignment_peaks() {
        // 3 tokens, 30 frames: peak for tok 0 at frame 5, tok 1 at frame 15, tok 2 at frame 25.
        let mut weights = vec![vec![-1.0f32; 30]; 3];
        for slot in &mut weights[0][4..=7] {
            *slot = 4.0;
        }
        for slot in &mut weights[1][14..=17] {
            *slot = 4.0;
        }
        for slot in &mut weights[2][24..=27] {
            *slot = 4.0;
        }
        let spans = dtw_align_matrix(&weights);
        assert_eq!(spans.len(), 3);
        assert!(spans[0].0 <= 5 && spans[0].1 >= 5);
        assert!(spans[1].0 <= 15 && spans[1].1 >= 15);
        assert!(spans[2].0 <= 25 && spans[2].1 >= 25);
        assert!(spans[0].0 < spans[1].0 && spans[1].0 < spans[2].0);
    }

    #[test]
    fn log_mel_80_produces_expected_shape_and_finite_values() {
        let pcm: Vec<f32> = (0..SAMPLE_RATE)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / SAMPLE_RATE as f64).sin() as f32)
            .collect();
        let mel = compute_log_mel_80(&pcm);
        assert_eq!(mel.len(), N_MELS * N_MEL_FRAMES);
        assert!(mel.iter().all(|v| v.is_finite()));
    }
}
