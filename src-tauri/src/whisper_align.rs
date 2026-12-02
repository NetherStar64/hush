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

pub const WHISPER_VOCAB_FILENAME: &str = "whisper-base-vocab.json";
pub const WHISPER_MERGES_FILENAME: &str = "whisper-base-merges.txt";
pub const WHISPER_VOCAB_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/vocab.json";
pub const WHISPER_MERGES_URL: &str =
    "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/merges.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WhisperVariant {
    Base,
    Small,
}

impl WhisperVariant {
    pub fn model_id(self) -> AlignModelId {
        match self {
            Self::Base => AlignModelId::WhisperBase,
            Self::Small => AlignModelId::WhisperSmall,
        }
    }

    pub fn encoder_filename(self) -> &'static str {
        match self {
            Self::Base => "whisper-base-encoder-int8.onnx",
            Self::Small => "whisper-small-encoder-int8.onnx",
        }
    }

    pub fn decoder_filename(self) -> &'static str {
        match self {
            Self::Base => "whisper-base-decoder-int8.onnx",
            Self::Small => "whisper-small-decoder-int8.onnx",
        }
    }

    pub fn encoder_url(self) -> &'static str {
        match self {
            Self::Base => "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/onnx/encoder_model_int8.onnx",
            Self::Small => "https://huggingface.co/onnx-community/whisper-small_timestamped/resolve/main/onnx/encoder_model_int8.onnx",
        }
    }

    pub fn decoder_url(self) -> &'static str {
        match self {
            Self::Base => "https://huggingface.co/onnx-community/whisper-base_timestamped/resolve/main/onnx/decoder_model_int8.onnx",
            Self::Small => "https://huggingface.co/onnx-community/whisper-small_timestamped/resolve/main/onnx/decoder_model_int8.onnx",
        }
    }

    pub fn encoder_min_bytes(self) -> u64 {
        match self {
            Self::Base => 15_000_000,
            Self::Small => 70_000_000,
        }
    }

    pub fn decoder_min_bytes(self) -> u64 {
        match self {
            Self::Base => 35_000_000,
            Self::Small => 120_000_000,
        }
    }

    /// Official OpenAI Whisper alignment heads `(decoder_layer, head_index)`.
    pub fn alignment_heads(self) -> &'static [(usize, usize)] {
        match self {
            Self::Base => &[
                (3, 1),
                (4, 2),
                (4, 3),
                (4, 7),
                (5, 1),
                (5, 2),
                (5, 4),
                (5, 6),
            ],
            Self::Small => &[
                (5, 3),
                (5, 9),
                (8, 0),
                (8, 4),
                (8, 7),
                (8, 8),
                (9, 0),
                (9, 7),
                (9, 9),
                (10, 5),
            ],
        }
    }
}

const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 400;
const HOP_LENGTH: usize = 160;
const N_MELS: usize = 80;
const N_MEL_FRAMES: usize = 3000;
const CHUNK_SAMPLES: usize = 30 * SAMPLE_RATE; // 480,000 samples = 30.0s
const ENCODER_FRAMES: usize = 1500; // 20 ms/frame
const FRAME_MS: f64 = 20.0;

// Whisper special token IDs.
const SOT_TOKEN: i64 = 50258; // <|startoftranscript|>
const EN_TOKEN: i64 = 50259; // <|en|>
const TRANSCRIBE_TOKEN: i64 = 50359; // <|transcribe|>
const NO_TIMESTAMPS_TOKEN: i64 = 50363; // <|notimestamps|>
const EOT_TOKEN: i64 = 50257; // <|endoftext|>
const PROMPT_PREFIX: [i64; 4] = [SOT_TOKEN, EN_TOKEN, TRANSCRIBE_TOKEN, NO_TIMESTAMPS_TOKEN];

/// Paths to the 4 Whisper ONNX & tokenizer assets on disk.
#[derive(Debug, Clone)]
pub struct WhisperAssetPaths {
    pub variant: WhisperVariant,
    pub encoder: std::path::PathBuf,
    pub decoder: std::path::PathBuf,
    pub vocab: std::path::PathBuf,
    pub merges: std::path::PathBuf,
}

/// Loaded Whisper ONNX sessions + byte-level BPE tokenizer.
pub struct WhisperState {
    pub variant: WhisperVariant,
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
    alignment_heads: &[(usize, usize)],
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

    for &(layer, head) in alignment_heads {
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
            // In Whisper's causal decoder, position `PROMPT_PREFIX.len() + i - 1`
            // is the step that predicts `text_tokens[i]` and holds its cross-attention.
            let row_idx = PROMPT_PREFIX.len() + i - 1;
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

struct WhisperAlignedLine {
    start_ms: u64,
    end_ms: u64,
    window_start_ms: u64,
    window_end_ms: u64,
    words: Vec<AlignedSyllableDebug>,
    vocal_activity: Vec<f32>,
}

/// Core sliding-window Whisper Cross-Attention DTW forced aligner.
///
/// Ignores any pre-existing timestamps, feeds natural full-word BPE text across
/// each 30s audio window so Whisper has full multi-line context, and extracts
/// exact 20 ms word- and line-level timestamps plus decoder probabilities.
fn whisper_align_words_core(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    lines: &[String],
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize),
) -> Result<Vec<WhisperAlignedLine>> {
    if pcm_16k.is_empty() || lines.is_empty() {
        return Err(HushError::Other(
            "Cannot run Whisper alignment on empty audio or lyrics.".into(),
        ));
    }

    let total_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
    let mut results: Vec<Option<WhisperAlignedLine>> = (0..lines.len()).map(|_| None).collect();

    let mut line_cursor = 0usize;
    let mut audio_cursor_samples = 0usize;

    while line_cursor < lines.len() && audio_cursor_samples < pcm_16k.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
        let audio_pct = (audio_cursor_samples * 100) / pcm_16k.len().max(1);
        let line_pct = (line_cursor * 100) / lines.len().max(1);
        on_progress(audio_pct.max(line_pct).min(99), 100);
        let chunk_end = (audio_cursor_samples + CHUNK_SAMPLES).min(pcm_16k.len());
        let pcm_chunk = &pcm_16k[audio_cursor_samples..chunk_end];
        let valid_frames = ((pcm_chunk.len() as f64) / 320.0).ceil() as usize;
        let valid_frames = valid_frames.clamp(1, ENCODER_FRAMES);
        let is_last_chunk = chunk_end >= pcm_16k.len();

        // Pack natural full-word BPE tokens for upcoming lines into this 30s chunk.
        type WordTokSpan = (String, usize, usize);
        let mut batch_tokens: Vec<i64> = Vec::new();
        let mut line_word_spans: Vec<(usize, Vec<WordTokSpan>)> = Vec::new();
        let mut end_line = line_cursor;

        while end_line < lines.len() {
            let words = split_line_into_units(&lines[end_line], AlignGranularity::Words);
            let mut line_toks: Vec<i64> = Vec::new();
            let mut word_spans: Vec<(String, usize, usize)> = Vec::with_capacity(words.len());
            let base_tok = batch_tokens.len();

            for (w_idx, word) in words.iter().enumerate() {
                let is_chunk_first = batch_tokens.is_empty() && w_idx == 0;
                let piece = if is_chunk_first {
                    word.trim_end().to_string()
                } else {
                    format!(" {}", word.trim_end())
                };
                let ts = base_tok + line_toks.len();
                line_toks.extend_from_slice(&state.tokenizer.encode(&piece));
                let te = base_tok + line_toks.len();
                word_spans.push((word.clone(), ts, te));
            }

            if !batch_tokens.is_empty()
                && batch_tokens.len() + line_toks.len() > 65
                && !is_last_chunk
            {
                break;
            }
            if batch_tokens.len() + line_toks.len() > 380 {
                break;
            }

            batch_tokens.extend_from_slice(&line_toks);
            line_word_spans.push((end_line, word_spans));
            end_line += 1;
        }

        if batch_tokens.is_empty() {
            break;
        }

        let (enc_shape, enc_hidden) = run_encoder(&mut state.encoder, pcm_chunk)?;
        let (weights, probs) = run_decoder_cross_attention(
            &mut state.decoder,
            state.variant.alignment_heads(),
            enc_shape,
            &enc_hidden,
            &batch_tokens,
            0,
            valid_frames,
        )?;
        let dtw = dtw_align_matrix(&weights);

        let chunk_origin_ms =
            ((audio_cursor_samples as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
        // Commit lines that finish comfortably before the 30s edge (~22.5s) unless
        // this is the final audio chunk. This prevents future lines that haven't
        // been sung yet from piling up at the right edge of the 30s window.
        let commit_cutoff_frame = if is_last_chunk {
            valid_frames
        } else {
            ((valid_frames as f64) * 0.75).round() as usize
        };

        let mut committed_any = false;
        let mut last_committed_end_frame = 0usize;

        for (line_idx, word_spans) in &line_word_spans {
            let line_ts = word_spans
                .iter()
                .filter(|(_, ts, te)| ts < te)
                .map(|(_, ts, _)| *ts)
                .min();
            let line_te = word_spans
                .iter()
                .filter(|(_, ts, te)| ts < te)
                .map(|(_, _, te)| *te)
                .max();
            let (Some(ts0), Some(te0)) = (line_ts, line_te) else {
                continue;
            };

            let raw_f0 = dtw[ts0].0;
            let raw_f1 = dtw[te0 - 1].1;
            if !is_last_chunk && raw_f1 >= commit_cutoff_frame {
                break;
            }
            // If a line was crammed into <200ms near the edge of a non-final chunk,
            // stop committing here so the next overlapping chunk aligns it cleanly.
            if !is_last_chunk && raw_f1.saturating_sub(raw_f0) < 10 && raw_f0 > valid_frames / 2 {
                break;
            }

            // Trim leading/trailing instrumental silence from each token's DTW span
            // using its cross-attention peak so words snap to vocal onsets/offsets.
            let trim_token_span = |tok_idx: usize, f0: usize, f1: usize| -> (usize, usize) {
                if f1 <= f0 + 2 {
                    return (f0, f1);
                }
                let row = &weights[tok_idx];
                let mut peak = f32::NEG_INFINITY;
                for &v in &row[f0..=f1] {
                    if v > peak {
                        peak = v;
                    }
                }
                let thresh = (peak - 1.5).max(0.0);
                let mut t0 = f0;
                while t0 < f1 && row[t0] < thresh {
                    t0 += 1;
                }
                let mut t1 = f1;
                while t1 > t0 && row[t1] < thresh {
                    t1 -= 1;
                }
                (t0, t1)
            };

            // Build per-word aligned debug entries directly from Whisper's DTW path.
            let mut aligned_words = Vec::with_capacity(word_spans.len());
            let mut prev_w_end = chunk_origin_ms + ((raw_f0 as f64) * FRAME_MS).round() as u64;
            let mut line_f0 = usize::MAX;
            let mut line_f1 = 0usize;

            for (w_text, ts, te) in word_spans {
                if ts < te {
                    let (wf0, _) = trim_token_span(*ts, dtw[*ts].0, dtw[*ts].1);
                    let (_, wf1) = trim_token_span(*te - 1, dtw[*te - 1].0, dtw[*te - 1].1);
                    let wf1 = wf1.max(wf0);
                    line_f0 = line_f0.min(wf0);
                    line_f1 = line_f1.max(wf1);
                    let conf = (*ts..*te).map(|k| probs[k]).sum::<f32>() / ((*te - *ts) as f32);
                    let ws = chunk_origin_ms + ((wf0 as f64) * FRAME_MS).round() as u64;
                    let we = chunk_origin_ms + (((wf1 + 1) as f64) * FRAME_MS).round() as u64;
                    let cs = ws.max(prev_w_end);
                    let ce = we.max(cs + 30);
                    prev_w_end = ce;
                    aligned_words.push(AlignedSyllableDebug {
                        text: w_text.clone(),
                        start_ms: cs,
                        end_ms: ce,
                        confidence: conf,
                        regularized: false,
                    });
                } else {
                    let cs = prev_w_end;
                    let ce = cs + 40;
                    prev_w_end = ce;
                    aligned_words.push(AlignedSyllableDebug {
                        text: w_text.clone(),
                        start_ms: cs,
                        end_ms: ce,
                        confidence: 0.0,
                        regularized: true,
                    });
                }
            }

            if line_f0 == usize::MAX {
                line_f0 = raw_f0;
                line_f1 = raw_f1;
            }
            let s_ms = aligned_words
                .first()
                .map(|w| w.start_ms)
                .unwrap_or_else(|| chunk_origin_ms + ((line_f0 as f64) * FRAME_MS).round() as u64);
            let e_ms = aligned_words.last().map(|w| w.end_ms).unwrap_or_else(|| {
                chunk_origin_ms + (((line_f1 + 1) as f64) * FRAME_MS).round() as u64
            });

            // Slice normalized vocal-activity curve around this line's aligned frames.
            let vf0 = line_f0.saturating_sub(5);
            let vf1 = (line_f1 + 6).min(valid_frames).max(vf0 + 1);
            let mut act = vec![0.0f32; vf1 - vf0];
            for (idx, f) in (vf0..vf1).enumerate() {
                let mut mx = f32::NEG_INFINITY;
                for row in &weights[ts0..te0] {
                    if row[f] > mx {
                        mx = row[f];
                    }
                }
                act[idx] = ((mx + 1.0) / 4.0).clamp(0.0, 1.0);
            }

            let win_start_ms = chunk_origin_ms + ((vf0 as f64) * FRAME_MS).round() as u64;
            let win_end_ms = chunk_origin_ms + ((vf1 as f64) * FRAME_MS).round() as u64;

            results[*line_idx] = Some(WhisperAlignedLine {
                start_ms: s_ms,
                end_ms: e_ms.max(s_ms + 150),
                window_start_ms: win_start_ms,
                window_end_ms: win_end_ms.max(win_start_ms + 150),
                words: aligned_words,
                vocal_activity: act,
            });
            line_cursor = line_idx + 1;
            last_committed_end_frame = line_f1 + 1;
            committed_any = true;
        }

        if is_last_chunk {
            break;
        }

        if committed_any && last_committed_end_frame > 30 {
            // Back up 10 frames (200 ms) so the next chunk doesn't clip the first consonant.
            let advance_frames = last_committed_end_frame.saturating_sub(10).max(25);
            audio_cursor_samples += advance_frames * 320;
        } else {
            // Advance by 12s if no line was grounded in this chunk (e.g. long live intro/organ).
            audio_cursor_samples += 12 * SAMPLE_RATE;
        }
    }

    // Fill any unaligned trailing lines proportionally up to track end and prevent
    // consecutive lines from overlapping.
    let mut out: Vec<WhisperAlignedLine> = Vec::with_capacity(lines.len());
    let mut prev_end_ms = 0u64;
    for (i, text) in lines.iter().enumerate() {
        if let Some(mut item) = results[i].take() {
            // If this line starts slightly before the previous line ended, trim the
            // previous line's end_ms cleanly instead of allowing overlapping lines.
            if let Some(prev) = out.last_mut() {
                if item.start_ms < prev.end_ms && item.start_ms > prev.start_ms + 150 {
                    prev.end_ms = item.start_ms;
                    if let Some(last_w) = prev.words.last_mut() {
                        if last_w.end_ms > prev.end_ms {
                            last_w.end_ms = prev.end_ms.max(last_w.start_ms + 25);
                        }
                    }
                    prev_end_ms = prev.end_ms;
                }
            }
            let cs = item.start_ms.max(prev_end_ms);
            let ce = item.end_ms.max(cs + 150).min(total_ms.max(cs + 150));
            if cs > item.start_ms {
                let shift = cs - item.start_ms;
                for w in &mut item.words {
                    w.start_ms = w.start_ms.saturating_add(shift).min(ce);
                    w.end_ms = w.end_ms.saturating_add(shift).max(w.start_ms + 25).min(ce);
                }
            }
            item.start_ms = cs;
            item.end_ms = ce;
            prev_end_ms = ce;
            out.push(item);
        } else {
            let rem = (lines.len() - i) as u64;
            let step = total_ms.saturating_sub(prev_end_ms) / rem.max(1);
            let cs = prev_end_ms;
            let ce = (cs + step).min(total_ms).max(cs + 200);
            prev_end_ms = ce;
            let words = split_line_into_units(text, AlignGranularity::Words);
            let word_debugs = distribute_units_proportionally(&words, cs, ce, 0.0, true);
            out.push(WhisperAlignedLine {
                start_ms: cs,
                end_ms: ce,
                window_start_ms: cs,
                window_end_ms: ce,
                words: word_debugs,
                vocal_activity: Vec::new(),
            });
        }
    }

    on_progress(100, 100);
    Ok(out)
}

fn distribute_units_proportionally(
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

/// Sliding-window Whisper Cross-Attention DTW forced alignment for plain lyrics.
pub fn whisper_align_lines(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    lines: &[String],
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize),
) -> Result<Vec<LyricLine>> {
    let aligned = whisper_align_words_core(state, pcm_16k, lines, cancel, on_progress)?;
    Ok(aligned
        .into_iter()
        .zip(lines)
        .map(|(a, text)| LyricLine {
            start_ms: a.start_ms,
            end_ms: Some(a.end_ms),
            text: text.clone(),
            syllables: None,
            background: None,
            opposite_aligned: false,
            is_background: false,
        })
        .collect())
}

/// Global sliding-window syllable/word forced alignment using Whisper
/// Cross-Attention DTW (ignores pre-existing line timestamps so Whisper
/// aligns lines and words together with full multi-line context).
#[allow(clippy::too_many_arguments)]
pub fn whisper_align_syllables_debug(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    timed_lines: &[LyricLine],
    granularity: AlignGranularity,
    vocal_filter: bool,
    vocal_separation: bool,
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize),
) -> Result<SyllableAlignDebugResult> {
    let started = Instant::now();
    let duration_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;

    let plain_lines: Vec<String> = timed_lines.iter().map(|l| l.text.clone()).collect();
    let core = whisper_align_words_core(state, pcm_16k, &plain_lines, cancel, on_progress)?;

    let mut debug_lines = Vec::with_capacity(timed_lines.len());
    let mut aligned_lines = Vec::with_capacity(timed_lines.len());
    let mut total_conf = 0.0f64;
    let mut total_syls = 0usize;
    let mut regularized_count = 0usize;

    for (i, (line, item)) in timed_lines.iter().zip(core).enumerate() {
        let syl_debugs: Vec<AlignedSyllableDebug> = match granularity {
            AlignGranularity::Words => item.words,
            AlignGranularity::Syllables => {
                // Split each Whisper-aligned word proportionally across its orthographic syllables.
                let mut out = Vec::new();
                for w in &item.words {
                    let mut parts = split_line_into_units(&w.text, AlignGranularity::Syllables);
                    if w.text.ends_with(' ') {
                        if let Some(last) = parts.last_mut() {
                            if !last.ends_with(' ') {
                                last.push(' ');
                            }
                        }
                    }
                    if parts.len() <= 1 {
                        out.push(w.clone());
                    } else {
                        out.extend(distribute_units_proportionally(
                            &parts,
                            w.start_ms,
                            w.end_ms,
                            w.confidence,
                            w.regularized,
                        ));
                    }
                }
                out
            }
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

        let eff_start = out_syls
            .first()
            .map(|s| s.start_ms)
            .unwrap_or(item.start_ms);
        let eff_end = out_syls.last().map(|s| s.end_ms).unwrap_or(item.end_ms);

        debug_lines.push(AlignedLineDebug {
            line_index: i,
            text: line.text.clone(),
            start_ms: eff_start,
            end_ms: eff_end,
            window_start_ms: item.window_start_ms,
            window_end_ms: item.window_end_ms,
            greedy_transcript: "(Whisper Cross-Attention DTW)".to_string(),
            mean_confidence: line_conf,
            vocal_activity: item.vocal_activity,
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

    let model_id = state.variant.model_id();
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
