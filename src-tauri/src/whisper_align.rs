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
    split_line_into_units, AlignBlockTrace, AlignDiagnostics, AlignGranularity, AlignModelId,
    AlignedLineDebug, AlignedSyllableDebug, SyllableAlignDebugResult,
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

/// Semi-global Dynamic Time Warping on a `[M, T]` cost matrix (`-attention_weights`).
///
/// Allows free leading silence (`cost[0][j] = 0.0`) and free trailing silence
/// (backtracking from the best ending frame `argmin_j cost[M][j]`) so the first
/// word of a chunk is never pinned to `t = 0` and the last word is never stretched
/// across trailing instrumental pauses.
///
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
    // Free leading silence: token 0 may begin at any frame j ∈ 0..=t.
    cost[0].fill(0.0);

    // Small per-frame stay bias so DTW prefers crisp vocal peaks over stretching
    // a single token across multi-second flat silence.
    const STAY_PENALTY: f32 = 0.15;

    for i in 1..=m {
        for j in 1..=t {
            let c = -weights[i - 1][j - 1];
            let diag = cost[i - 1][j - 1];
            let up = cost[i - 1][j];
            let left = cost[i][j - 1] + STAY_PENALTY;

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

    // Free trailing silence: backtrack from the best ending frame j ∈ 1..=t.
    let mut best_j = t;
    let mut best_end_cost = cost[m][t];
    for (j, &val) in cost[m].iter().enumerate().take(t + 1).skip(1) {
        if val < best_end_cost {
            best_end_cost = val;
            best_j = j;
        }
    }

    let mut tok_first = vec![usize::MAX; m];
    let mut tok_last = vec![0usize; m];
    let (mut i, mut j) = (m, best_j);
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

fn build_partial_lyric_lines(
    results: &[Option<WhisperAlignedLine>],
    lines: &[String],
    granularity: Option<AlignGranularity>,
    total_ms: u64,
) -> Vec<LyricLine> {
    let mut out = Vec::with_capacity(lines.len());
    let mut prev_end_ms = 0u64;
    for (i, text) in lines.iter().enumerate() {
        if let Some(item) = &results[i] {
            let cs = item.start_ms.max(prev_end_ms);
            let ce = item.end_ms.max(cs + 150).min(total_ms.max(cs + 150));
            prev_end_ms = ce;
            let syllables = granularity.map(|gran| {
                let syl_debugs: Vec<AlignedSyllableDebug> = match gran {
                    AlignGranularity::Words => item.words.clone(),
                    AlignGranularity::Syllables => {
                        let mut s_out = Vec::new();
                        for w in &item.words {
                            let mut parts =
                                split_line_into_units(&w.text, AlignGranularity::Syllables);
                            if w.text.ends_with(' ') {
                                if let Some(last) = parts.last_mut() {
                                    if !last.ends_with(' ') {
                                        last.push(' ');
                                    }
                                }
                            }
                            if parts.len() <= 1 {
                                s_out.push(w.clone());
                            } else {
                                s_out.extend(distribute_units_proportionally(
                                    &parts,
                                    w.start_ms,
                                    w.end_ms,
                                    w.confidence,
                                    w.regularized,
                                ));
                            }
                        }
                        s_out
                    }
                };
                syl_debugs
                    .into_iter()
                    .map(|s| LyricSyllable {
                        start_ms: s.start_ms,
                        end_ms: s.end_ms,
                        text: s.text,
                        is_background: false,
                    })
                    .collect()
            });
            out.push(LyricLine {
                start_ms: cs,
                end_ms: Some(ce),
                text: text.clone(),
                syllables,
                background: None,
                opposite_aligned: false,
                is_background: false,
            });
        } else {
            // Place uncommitted trailing lines well after the last committed line so
            // they render below the active line without prematurely highlighting.
            let cs = prev_end_ms.saturating_add(2_000);
            let ce = cs.saturating_add(2_000);
            prev_end_ms = ce;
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
    }
    out
}

/// Trim leading/trailing instrumental silence from a token's DTW span `[f0..=f1]`
/// by locating the maximum cross-attention frame `peak_idx` inside the span and
/// walking outward left/right while attention stays elevated (`>= (peak - 1.2).max(0.15)`).
///
/// Walking outward from `peak_idx` (rather than inward from `f0`/`f1`) prevents
/// isolated intro blips or previous-line tails at the edges of a long silence
/// from anchoring the word start prematurely.
pub fn trim_token_span_from_peak(row: &[f32], f0: usize, f1: usize) -> (usize, usize) {
    if f1 <= f0 + 1 || f1 >= row.len() {
        return (f0, f1.min(row.len().saturating_sub(1)));
    }
    let mut peak_idx = f0;
    let mut peak_val = f32::NEG_INFINITY;
    for (f, &v) in row.iter().enumerate().take(f1 + 1).skip(f0) {
        if v > peak_val {
            peak_val = v;
            peak_idx = f;
        }
    }
    let thresh = (peak_val - 1.2).max(0.15);
    let mut t0 = peak_idx;
    while t0 > f0 && row[t0 - 1] >= thresh {
        t0 -= 1;
    }
    let mut t1 = peak_idx;
    while t1 < f1 && row[t1 + 1] >= thresh {
        t1 += 1;
    }
    (t0, t1)
}

/// Needleman–Wunsch global monotonic DP assigning `B` lyric blocks to `C` fixed-grid
/// audio chunks given a `[B][C]` score matrix (`None` = outside search band).
///
/// Caps how many consecutive blocks can share the same 30s chunk (`max_run`) with
/// a progressive crowding penalty so blocks cannot pile up into one single loud chunk.
///
/// Returns `assigned_chunk[b] ∈ 0..C` in non-decreasing order (`c(0) <= c(1) <= ...`).
pub fn needleman_wunsch_assign_blocks(scores: &[Vec<Option<f32>>]) -> Vec<usize> {
    let b_len = scores.len();
    if b_len == 0 {
        return Vec::new();
    }
    let c_len = scores[0].len();
    if c_len <= 1 {
        return vec![0; b_len];
    }

    // Dynamic capacity per 30s chunk: normally 2–3 blocks (~6–9 lines), guaranteed feasible.
    let min_needed = b_len.div_ceil(c_len);
    let max_run = (min_needed + 1).clamp(2, 4);

    let neg_inf = -1e9f32;
    let mut dp = vec![vec![vec![neg_inf; max_run]; c_len]; b_len];
    let mut parent = vec![vec![vec![(0usize, 0usize); max_run]; c_len]; b_len];

    for c in 0..c_len {
        if let Some(s) = scores[0][c] {
            let intro_pen = 0.025 * (c as f32);
            dp[0][c][0] = s - intro_pen;
        }
    }

    let gap_penalty = |delta: usize| -> f32 {
        if delta <= 1 {
            0.0
        } else {
            0.035 * ((delta - 1) as f32)
        }
    };
    let same_chunk_penalty = |run_idx: usize| -> f32 {
        match run_idx {
            0 => 0.0,
            1 => 0.05,
            2 => 0.16,
            _ => 0.30,
        }
    };

    for b in 1..b_len {
        for c in 0..c_len {
            let Some(s) = scores[b][c] else {
                continue;
            };

            // Case 1: Enter chunk `c` as its first block (run = 0) from any strictly earlier chunk `prev_c < c`.
            let mut best = neg_inf;
            let mut best_prev = (0usize, 0usize);
            for (prev_c, prev_runs) in dp[b - 1].iter().enumerate().take(c) {
                let gp = gap_penalty(c - prev_c);
                for (prev_r, &prev_score) in prev_runs.iter().enumerate() {
                    if prev_score <= neg_inf * 0.5 {
                        continue;
                    }
                    let cand = prev_score + s - gp;
                    if cand > best {
                        best = cand;
                        best_prev = (prev_c, prev_r);
                    }
                }
            }
            if best > neg_inf * 0.5 {
                dp[b][c][0] = best;
                parent[b][c][0] = best_prev;
            }

            // Case 2: Stack onto the same chunk `c` (run = r > 0) up to `max_run`.
            for r in 1..max_run {
                let prev_score = dp[b - 1][c][r - 1];
                if prev_score > neg_inf * 0.5 {
                    dp[b][c][r] = prev_score + s - same_chunk_penalty(r);
                    parent[b][c][r] = (c, r - 1);
                }
            }
        }
    }

    let mut best_state = (0usize, 0usize);
    let mut best_v = neg_inf;
    for (c, runs) in dp[b_len - 1].iter().enumerate() {
        for (r, &v) in runs.iter().enumerate() {
            if v > best_v {
                best_v = v;
                best_state = (c, r);
            }
        }
    }

    let mut assigned = vec![0usize; b_len];
    let mut cur = best_state;
    for b in (0..b_len).rev() {
        assigned[b] = cur.0;
        if b > 0 {
            cur = parent[b][cur.0][cur.1];
        }
    }
    assigned
}

/// Returns true when a lyric word is asterisk-censored (e.g. `****`, `f***`),
/// so we skip feeding literal `*` tokens into Whisper and interpolate the word
/// cleanly between its neighboring words instead.
fn is_censored_word(trimmed: &str) -> bool {
    let stars = trimmed.chars().filter(|&c| c == '*').count();
    stars >= 2
}

/// Build aligned word debug entries for one line from Whisper's DTW path,
/// interpolating any skipped/censored words between their real neighbors and
/// snapping isolated outlier first words to the vocal entry.
fn build_aligned_words_for_line(
    word_spans: &[(String, usize, usize)],
    weights: &[Vec<f32>],
    probs: &[f32],
    dtw: &[(usize, usize)],
    chunk_origin_ms: u64,
    raw_f0: usize,
    raw_f1: usize,
) -> (Vec<AlignedSyllableDebug>, usize, usize) {
    let mut aligned_words = Vec::with_capacity(word_spans.len());
    let mut prev_w_end = chunk_origin_ms;
    let mut line_f0 = usize::MAX;
    let mut line_f1 = 0usize;

    for (w_text, ts, te) in word_spans {
        if ts < te {
            let (wf0, _) = trim_token_span_from_peak(&weights[*ts], dtw[*ts].0, dtw[*ts].1);
            let (_, wf1) =
                trim_token_span_from_peak(&weights[*te - 1], dtw[*te - 1].0, dtw[*te - 1].1);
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
            // Placeholder for censored/empty word — will be interpolated between neighbors below.
            aligned_words.push(AlignedSyllableDebug {
                text: w_text.clone(),
                start_ms: prev_w_end,
                end_ms: prev_w_end + 40,
                confidence: 0.0,
                regularized: true,
            });
        }
    }

    // Interpolate any censored/empty words smoothly into the gap between their neighbors.
    let n = aligned_words.len();
    for idx in 0..n {
        if !aligned_words[idx].regularized {
            continue;
        }
        let left = if idx > 0 {
            aligned_words[idx - 1].end_ms
        } else {
            aligned_words
                .get(idx + 1)
                .map(|w| w.start_ms.saturating_sub(250))
                .unwrap_or(chunk_origin_ms)
        };
        let right = aligned_words
            .iter()
            .skip(idx + 1)
            .find(|w| !w.regularized)
            .map(|w| w.start_ms)
            .unwrap_or(left + 250);
        if right > left + 30 {
            aligned_words[idx].start_ms = left;
            aligned_words[idx].end_ms = right;
        }
    }

    // Pull an isolated outlier first word (e.g. pinned to chunk edge >1.5s before word 1)
    // directly onto the vocal entry before word 1.
    if aligned_words.len() >= 2 {
        let w1_start = aligned_words[1].start_ms;
        let w0_end = aligned_words[0].end_ms;
        if w1_start.saturating_sub(w0_end) > 1_500 && aligned_words[0].confidence < 0.45 {
            let est_dur = (aligned_words[0].text.trim().len() as u64 * 75).clamp(220, 650);
            let new_start = w1_start.saturating_sub(est_dur).max(chunk_origin_ms);
            aligned_words[0].start_ms = new_start;
            aligned_words[0].end_ms = w1_start.max(new_start + 120);
            aligned_words[0].regularized = true;
            line_f0 =
                (((new_start.saturating_sub(chunk_origin_ms)) as f64) / FRAME_MS).floor() as usize;
        }
    }

    if line_f0 == usize::MAX {
        line_f0 = raw_f0;
        line_f1 = raw_f1;
    }
    (aligned_words, line_f0, line_f1)
}

/// Extract an unclipped, peak-normalized 20 ms attention activity curve for one line.
fn extract_line_attention_curve(
    weights: &[Vec<f32>],
    ts0: usize,
    te0: usize,
    line_f0: usize,
    line_f1: usize,
    valid_frames: usize,
    chunk_origin_ms: u64,
) -> (u64, u64, Vec<f32>) {
    let vf0 = line_f0.saturating_sub(5);
    let vf1 = (line_f1 + 6).min(valid_frames).max(vf0 + 1);
    let mut raw = vec![0.0f32; vf1 - vf0];
    let mut peak_mx = 2.5f32;
    for (idx, f) in (vf0..vf1).enumerate() {
        let mut mx = f32::NEG_INFINITY;
        for row in &weights[ts0..te0] {
            if row[f] > mx {
                mx = row[f];
            }
        }
        raw[idx] = mx;
        if mx > peak_mx {
            peak_mx = mx;
        }
    }
    let denom = (peak_mx + 1.0).max(3.5);
    let act: Vec<f32> = raw
        .into_iter()
        .map(|mx| ((mx + 1.0) / denom).clamp(0.0, 1.0))
        .collect();
    let win_start_ms = chunk_origin_ms + ((vf0 as f64) * FRAME_MS).round() as u64;
    let win_end_ms = chunk_origin_ms + ((vf1 as f64) * FRAME_MS).round() as u64;
    (win_start_ms, win_end_ms, act)
}

struct AdaptiveSequentialOutput {
    results: Vec<Option<WhisperAlignedLine>>,
    algorithm: String,
    num_chunks: usize,
    encode_ms: u64,
    chunk_line_counts: Vec<usize>,
}

/// Adaptive sequential 30s sliding-window DTW used when Needleman–Wunsch global
/// refining is disabled. Advances each chunk dynamically to just before the last
/// confident line's end timestamp, defers low-confidence trailing lines into a
/// fresh extended window, and steps by 15s (50% overlap) across instrumental gaps.
#[allow(clippy::too_many_arguments)]
fn run_adaptive_sequential_dtw(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    lines: &[String],
    partial_granularity: Option<AlignGranularity>,
    total_ms: u64,
    cancel: &AtomicBool,
    on_progress: &impl Fn(usize, usize, &str),
    on_partial: &impl Fn(Vec<LyricLine>, usize),
) -> Result<AdaptiveSequentialOutput> {
    let t_start = Instant::now();
    let mut results: Vec<Option<WhisperAlignedLine>> = (0..lines.len()).map(|_| None).collect();
    let mut chunk_line_counts: Vec<usize> = Vec::new();
    let mut line_cursor = 0usize;
    let mut audio_cursor_sample = 0usize;
    let mut extended_chunks = 0usize;
    let max_chunks = (pcm_16k.len() / (8 * SAMPLE_RATE)) + 10;

    type WordSpan = (String, usize, usize);
    struct CandidateLine {
        line_idx: usize,
        mean_p: f32,
        lf0: usize,
        aligned: WhisperAlignedLine,
    }

    while line_cursor < lines.len()
        && audio_cursor_sample < pcm_16k.len()
        && chunk_line_counts.len() < max_chunks
    {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
        let end_sample = (audio_cursor_sample + CHUNK_SAMPLES).min(pcm_16k.len());
        let is_last_chunk = end_sample >= pcm_16k.len();
        let pct =
            ((audio_cursor_sample as f64 / pcm_16k.len().max(1) as f64) * 95.0).round() as usize;
        let detail = format!(
            "Adaptive DTW · chunk {} ({:.0}s / {:.0}s)",
            chunk_line_counts.len() + 1,
            audio_cursor_sample as f64 / SAMPLE_RATE as f64,
            pcm_16k.len() as f64 / SAMPLE_RATE as f64
        );
        on_progress(pct.min(95), 100, &detail);

        let slice = &pcm_16k[audio_cursor_sample..end_sample];
        let valid_frames =
            (((slice.len() as f64) / 320.0).ceil() as usize).clamp(1, ENCODER_FRAMES);
        let (shape, hidden) = run_encoder(&mut state.encoder, slice)?;

        let chunk_origin_ms =
            ((audio_cursor_sample as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
        let max_tokens = if is_last_chunk { 380 } else { 140 };
        let mut p_toks: Vec<i64> = Vec::new();
        let mut p_spans: Vec<(usize, Vec<WordSpan>)> = Vec::new();
        let mut p_end = line_cursor;
        while p_end < lines.len() {
            let words = split_line_into_units(&lines[p_end], AlignGranularity::Words);
            let mut l_toks: Vec<i64> = Vec::new();
            let mut w_spans: Vec<WordSpan> = Vec::with_capacity(words.len());
            let base_t = p_toks.len();
            for (w_idx, word) in words.iter().enumerate() {
                let trimmed = word.trim_end();
                let ts = base_t + l_toks.len();
                if !is_censored_word(trimmed) {
                    let is_first = p_toks.is_empty() && w_idx == 0;
                    let piece = if is_first {
                        trimmed.to_string()
                    } else {
                        format!(" {trimmed}")
                    };
                    l_toks.extend_from_slice(&state.tokenizer.encode(&piece));
                }
                let te = base_t + l_toks.len();
                w_spans.push((word.clone(), ts, te));
            }
            if !p_toks.is_empty() && p_toks.len() + l_toks.len() > max_tokens {
                break;
            }
            p_toks.extend_from_slice(&l_toks);
            p_spans.push((p_end, w_spans));
            p_end += 1;
        }

        if p_toks.is_empty() {
            break;
        }

        let Ok((w, p)) = run_decoder_cross_attention(
            &mut state.decoder,
            state.variant.alignment_heads(),
            shape,
            &hidden,
            &p_toks,
            0,
            valid_frames,
        ) else {
            chunk_line_counts.push(0);
            if is_last_chunk {
                break;
            }
            audio_cursor_sample += 15 * SAMPLE_RATE;
            continue;
        };

        let dtw = dtw_align_matrix(&w);
        let cutoff = if is_last_chunk {
            valid_frames
        } else {
            ((valid_frames as f64) * 0.80).round() as usize
        };

        let mut candidates: Vec<CandidateLine> = Vec::new();
        let mut chunk_best_p = 0.0f32;
        let mut chunk_sum_p = 0.0f32;
        for (line_idx, word_spans) in &p_spans {
            let ts0 = word_spans
                .iter()
                .filter(|(_, ts, te)| ts < te)
                .map(|(_, ts, _)| *ts)
                .min();
            let te0 = word_spans
                .iter()
                .filter(|(_, ts, te)| ts < te)
                .map(|(_, _, te)| *te)
                .max();
            let (Some(ts0), Some(te0)) = (ts0, te0) else {
                continue;
            };
            if !is_last_chunk && dtw[te0 - 1].1 >= cutoff && !candidates.is_empty() {
                break;
            }
            let mean_p = (ts0..te0).map(|k| p[k]).sum::<f32>() / ((te0 - ts0).max(1) as f32);
            if mean_p > chunk_best_p {
                chunk_best_p = mean_p;
            }
            chunk_sum_p += mean_p;

            let (aligned_words, lf0, lf1) = build_aligned_words_for_line(
                word_spans,
                &w,
                &p,
                &dtw,
                chunk_origin_ms,
                dtw[ts0].0,
                dtw[te0 - 1].1,
            );
            let s_ms = aligned_words
                .first()
                .map(|x| x.start_ms)
                .unwrap_or(chunk_origin_ms + ((lf0 as f64) * FRAME_MS).round() as u64);
            let e_ms = aligned_words
                .last()
                .map(|x| x.end_ms)
                .unwrap_or(chunk_origin_ms + (((lf1 + 1) as f64) * FRAME_MS).round() as u64);
            let (win_start_ms, win_end_ms, act) =
                extract_line_attention_curve(&w, ts0, te0, lf0, lf1, valid_frames, chunk_origin_ms);
            candidates.push(CandidateLine {
                line_idx: *line_idx,
                mean_p,
                lf0,
                aligned: WhisperAlignedLine {
                    start_ms: s_ms,
                    end_ms: e_ms.max(s_ms + 150),
                    window_start_ms: win_start_ms,
                    window_end_ms: win_end_ms.max(win_start_ms + 150),
                    words: aligned_words,
                    vocal_activity: act,
                },
            });
        }

        let chunk_mean_p = if !candidates.is_empty() {
            chunk_sum_p / (candidates.len() as f32)
        } else {
            0.0
        };
        let chunk_has_vocals = is_last_chunk || chunk_best_p >= 0.22 || chunk_mean_p >= 0.15;

        if !chunk_has_vocals || candidates.is_empty() {
            chunk_line_counts.push(0);
            if is_last_chunk {
                break;
            }
            // Step forward by 15s (50% overlap) across instrumental gaps so we
            // don't overshoot vocals entering in the second half of the chunk.
            audio_cursor_sample += 15 * SAMPLE_RATE;
            continue;
        }

        // Dynamic chunk extension: if trailing lines past 10s in the chunk have
        // low confidence (< 28%) while an earlier line in this chunk was
        // confident (>= 30%), defer those trailing lines so they get a fresh
        // 30s window starting right after the last confident line.
        let mut commit_len = candidates.len();
        if !is_last_chunk {
            let has_confident_anchor = candidates.iter().any(|c| c.mean_p >= 0.30);
            if has_confident_anchor {
                while commit_len > 1 {
                    let tail = &candidates[commit_len - 1];
                    if tail.mean_p < 0.28 && tail.lf0 >= 500 {
                        commit_len -= 1;
                    } else {
                        break;
                    }
                }
                if commit_len < candidates.len() {
                    extended_chunks += 1;
                }
            }
        }

        let last_committed_end_ms = candidates[commit_len - 1].aligned.end_ms;
        for cand in candidates.into_iter().take(commit_len) {
            results[cand.line_idx] = Some(cand.aligned);
            line_cursor = cand.line_idx + 1;
        }
        chunk_line_counts.push(commit_len);

        let partial = build_partial_lyric_lines(&results, lines, partial_granularity, total_ms);
        on_partial(partial, line_cursor);

        if is_last_chunk || line_cursor >= lines.len() {
            break;
        }

        // Start the next 30s chunk 1.2s before the last committed line's end,
        // clamped to advance at least 3s and at most 25s.
        let desired_ms = last_committed_end_ms.saturating_sub(1_200);
        let desired_sample = ((desired_ms as f64) / 1000.0 * (SAMPLE_RATE as f64)).round() as usize;
        let min_next = audio_cursor_sample + 3 * SAMPLE_RATE;
        let max_next = audio_cursor_sample + 25 * SAMPLE_RATE;
        audio_cursor_sample = desired_sample.clamp(min_next, max_next);
    }

    let encode_ms = t_start.elapsed().as_millis() as u64;
    let num_chunks = chunk_line_counts.len();
    let algo = if extended_chunks > 0 {
        format!("Adaptive Sequential DTW · NW off ({extended_chunks} extended)")
    } else {
        "Adaptive Sequential DTW · NW off".to_string()
    };
    on_progress(100, 100, &algo);
    Ok(AdaptiveSequentialOutput {
        results,
        algorithm: algo,
        num_chunks,
        encode_ms,
        chunk_line_counts,
    })
}

/// 3-Stage Needleman–Wunsch Global Whisper Cross-Attention DTW forced aligner.
///
/// 1. Encodes fixed-grid 30s chunks (25s step, 5s overlap) once.
/// 2. Scores small lyric blocks (~3 lines) across a wide diagonal band and runs
///    Needleman–Wunsch global DP to assign each block to its globally optimal
///    audio chunk (handling long intros, 1–2 min solos, and repeated choruses).
/// 3. Runs one exact Cross-Attention DTW pass per assigned chunk with only the
///    lines that belong in that chunk, trimming word boundaries outward from
///    each token's attention peak.
#[allow(clippy::too_many_arguments)]
fn whisper_align_words_core(
    state: &mut WhisperState,
    pcm_16k: &[f32],
    lines: &[String],
    partial_granularity: Option<AlignGranularity>,
    nw_refine: bool,
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize, &str),
    on_partial: impl Fn(Vec<LyricLine>, usize),
) -> Result<(Vec<WhisperAlignedLine>, AlignDiagnostics)> {
    if pcm_16k.is_empty() || lines.is_empty() {
        return Err(HushError::Other(
            "Cannot run Whisper alignment on empty audio or lyrics.".into(),
        ));
    }

    let total_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;

    let (
        mut results,
        algorithm_name,
        num_chunks,
        num_blocks,
        encode_ms,
        dp_ms,
        dtw_ms,
        chunk_line_counts,
        block_traces,
        scores,
    ) = if !nw_refine {
        let out = run_adaptive_sequential_dtw(
            state,
            pcm_16k,
            lines,
            partial_granularity,
            total_ms,
            cancel,
            &on_progress,
            &on_partial,
        )?;
        (
            out.results,
            out.algorithm,
            out.num_chunks,
            0usize,
            out.encode_ms,
            0u64,
            0u64,
            out.chunk_line_counts,
            Vec::new(),
            Vec::new(),
        )
    } else {
        // -----------------------------------------------------------------------
        // Stage 1 (0% -> 40%): Encode fixed-grid 30s chunks (25s step, 5s overlap)
        // -----------------------------------------------------------------------
        let t_encode_start = Instant::now();
        const CHUNK_STEP_SAMPLES: usize = 25 * SAMPLE_RATE;
        let mut chunk_starts: Vec<usize> = Vec::new();
        let mut pos = 0usize;
        while pos < pcm_16k.len() {
            chunk_starts.push(pos);
            if pos + CHUNK_SAMPLES >= pcm_16k.len() {
                break;
            }
            pos += CHUNK_STEP_SAMPLES;
        }
        let num_chunks = chunk_starts.len();

        struct EncodedChunk {
            start_sample: usize,
            valid_frames: usize,
            shape: [usize; 3],
            hidden: Vec<f32>,
        }

        let mut encoded_chunks = Vec::with_capacity(num_chunks);
        let mut preview_results: Vec<Option<WhisperAlignedLine>> =
            (0..lines.len()).map(|_| None).collect();
        let mut preview_chunk_counts: Vec<usize> = vec![0usize; num_chunks];
        let mut preview_line_cursor = 0usize;

        for (c_idx, &start_sample) in chunk_starts.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(HushError::Other("Alignment cancelled.".into()));
            }
            let is_last_chunk = c_idx + 1 == num_chunks;
            let detail = format!(
                "Stage 1/3 · Encoding audio chunk {}/{}",
                c_idx + 1,
                num_chunks
            );
            on_progress((c_idx * 40) / num_chunks.max(1), 100, &detail);
            let end_sample = (start_sample + CHUNK_SAMPLES).min(pcm_16k.len());
            let slice = &pcm_16k[start_sample..end_sample];
            let valid_frames =
                (((slice.len() as f64) / 320.0).ceil() as usize).clamp(1, ENCODER_FRAMES);
            let (shape, hidden) = run_encoder(&mut state.encoder, slice)?;

            // Stream a fast live preview for every chunk as soon as it is encoded so the
            // player view stays synced ahead of playback throughout Stage 1.
            if preview_line_cursor < lines.len() {
                let chunk_origin_ms =
                    ((start_sample as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
                let max_preview_tokens = if is_last_chunk { 380 } else { 140 };
                type PreviewWordSpan = (String, usize, usize);
                let mut p_toks: Vec<i64> = Vec::new();
                let mut p_spans: Vec<(usize, Vec<PreviewWordSpan>)> = Vec::new();
                let mut p_end = preview_line_cursor;
                while p_end < lines.len() {
                    let words = split_line_into_units(&lines[p_end], AlignGranularity::Words);
                    let mut l_toks: Vec<i64> = Vec::new();
                    let mut w_spans: Vec<(String, usize, usize)> = Vec::with_capacity(words.len());
                    let base_t = p_toks.len();
                    for (w_idx, word) in words.iter().enumerate() {
                        let trimmed = word.trim_end();
                        let ts = base_t + l_toks.len();
                        if !is_censored_word(trimmed) {
                            let is_first = p_toks.is_empty() && w_idx == 0;
                            let piece = if is_first {
                                trimmed.to_string()
                            } else {
                                format!(" {trimmed}")
                            };
                            l_toks.extend_from_slice(&state.tokenizer.encode(&piece));
                        }
                        let te = base_t + l_toks.len();
                        w_spans.push((word.clone(), ts, te));
                    }
                    if !p_toks.is_empty() && p_toks.len() + l_toks.len() > max_preview_tokens {
                        break;
                    }
                    p_toks.extend_from_slice(&l_toks);
                    p_spans.push((p_end, w_spans));
                    p_end += 1;
                }
                if !p_toks.is_empty() {
                    if let Ok((w, p)) = run_decoder_cross_attention(
                        &mut state.decoder,
                        state.variant.alignment_heads(),
                        shape,
                        &hidden,
                        &p_toks,
                        0,
                        valid_frames,
                    ) {
                        let dtw = dtw_align_matrix(&w);
                        let cutoff = if is_last_chunk {
                            valid_frames
                        } else {
                            ((valid_frames as f64) * 0.80).round() as usize
                        };

                        // Evaluate the whole chunk window before deciding whether this
                        // chunk is an instrumental break, so a single quiet/low-confidence
                        // leading line can never wedge `preview_line_cursor` for the rest
                        // of the song.
                        let mut chunk_best_p = 0.0f32;
                        let mut chunk_sum_p = 0.0f32;
                        let mut chunk_cnt = 0usize;
                        for (_, word_spans) in &p_spans {
                            let ts0 = word_spans
                                .iter()
                                .filter(|(_, ts, te)| ts < te)
                                .map(|(_, ts, _)| *ts)
                                .min();
                            let te0 = word_spans
                                .iter()
                                .filter(|(_, ts, te)| ts < te)
                                .map(|(_, _, te)| *te)
                                .max();
                            let (Some(ts0), Some(te0)) = (ts0, te0) else {
                                continue;
                            };
                            if !is_last_chunk && dtw[te0 - 1].1 >= cutoff && chunk_cnt > 0 {
                                break;
                            }
                            let mean_p =
                                (ts0..te0).map(|k| p[k]).sum::<f32>() / ((te0 - ts0).max(1) as f32);
                            if mean_p > chunk_best_p {
                                chunk_best_p = mean_p;
                            }
                            chunk_sum_p += mean_p;
                            chunk_cnt += 1;
                        }
                        let chunk_mean_p = if chunk_cnt > 0 {
                            chunk_sum_p / (chunk_cnt as f32)
                        } else {
                            0.0
                        };
                        let chunk_has_vocals =
                            is_last_chunk || chunk_best_p >= 0.22 || chunk_mean_p >= 0.15;

                        let mut any_preview = false;
                        if chunk_has_vocals {
                            for (line_idx, word_spans) in &p_spans {
                                let ts0 = word_spans
                                    .iter()
                                    .filter(|(_, ts, te)| ts < te)
                                    .map(|(_, ts, _)| *ts)
                                    .min();
                                let te0 = word_spans
                                    .iter()
                                    .filter(|(_, ts, te)| ts < te)
                                    .map(|(_, _, te)| *te)
                                    .max();
                                let (Some(ts0), Some(te0)) = (ts0, te0) else {
                                    continue;
                                };
                                if !is_last_chunk && dtw[te0 - 1].1 >= cutoff && any_preview {
                                    break;
                                }
                                let (aligned_words, lf0, lf1) = build_aligned_words_for_line(
                                    word_spans,
                                    &w,
                                    &p,
                                    &dtw,
                                    chunk_origin_ms,
                                    dtw[ts0].0,
                                    dtw[te0 - 1].1,
                                );
                                let s_ms = aligned_words.first().map(|x| x.start_ms).unwrap_or(
                                    chunk_origin_ms + ((lf0 as f64) * FRAME_MS).round() as u64,
                                );
                                let e_ms = aligned_words.last().map(|x| x.end_ms).unwrap_or(
                                    chunk_origin_ms
                                        + (((lf1 + 1) as f64) * FRAME_MS).round() as u64,
                                );
                                let (win_start_ms, win_end_ms, act) = extract_line_attention_curve(
                                    &w,
                                    ts0,
                                    te0,
                                    lf0,
                                    lf1,
                                    valid_frames,
                                    chunk_origin_ms,
                                );
                                preview_results[*line_idx] = Some(WhisperAlignedLine {
                                    start_ms: s_ms,
                                    end_ms: e_ms.max(s_ms + 150),
                                    window_start_ms: win_start_ms,
                                    window_end_ms: win_end_ms.max(win_start_ms + 150),
                                    words: aligned_words,
                                    vocal_activity: act,
                                });
                                preview_chunk_counts[c_idx] += 1;
                                preview_line_cursor = line_idx + 1;
                                any_preview = true;
                            }
                        }
                        if any_preview {
                            let partial = build_partial_lyric_lines(
                                &preview_results,
                                lines,
                                partial_granularity,
                                total_ms,
                            );
                            on_partial(partial, preview_line_cursor);
                        }
                    }
                }
            }

            encoded_chunks.push(EncodedChunk {
                start_sample,
                valid_frames,
                shape,
                hidden,
            });
        }
        let encode_ms = t_encode_start.elapsed().as_millis() as u64;

        // -----------------------------------------------------------------------
        // High-confidence fast-path: if Stage 1's sequential pass already aligned
        // every line cleanly with strong confidence, skip Stage 2 DP & Stage 3.
        // -----------------------------------------------------------------------
        let stage1_all_aligned =
            preview_line_cursor == lines.len() && preview_results.iter().all(|r| r.is_some());
        let (stage1_mean_conf, stage1_low_frac) = if stage1_all_aligned {
            let mut sum_c = 0.0f32;
            let mut low_n = 0usize;
            for item in preview_results.iter().flatten() {
                let lc = if item.words.is_empty() {
                    0.0
                } else {
                    item.words.iter().map(|w| w.confidence).sum::<f32>() / (item.words.len() as f32)
                };
                sum_c += lc;
                if lc < 0.25 {
                    low_n += 1;
                }
            }
            (
                sum_c / (lines.len().max(1) as f32),
                (low_n as f32) / (lines.len().max(1) as f32),
            )
        } else {
            (0.0, 1.0)
        };
        let fast_path_ok =
            stage1_all_aligned && stage1_mean_conf >= 0.48 && stage1_low_frac <= 0.15;

        if fast_path_ok {
            let detail = format!(
                "High-confidence Stage 1 ({:.0}%) — skipped Stage 2 DP",
                stage1_mean_conf * 100.0
            );
            on_progress(100, 100, &detail);
            (
                preview_results,
                format!(
                    "Fast-Path Sequential DTW · Stage 2 skipped ({:.0}% conf)",
                    stage1_mean_conf * 100.0
                ),
                num_chunks,
                0usize,
                encode_ms,
                0u64,
                0u64,
                preview_chunk_counts,
                Vec::new(),
                Vec::new(),
            )
        } else {
            // -----------------------------------------------------------------------
            // Stage 2 (40% -> 75%): Global Needleman–Wunsch block-to-chunk assignment
            // -----------------------------------------------------------------------
            let t_dp_start = Instant::now();
            struct LyricBlock {
                line_indices: Vec<usize>,
                tokens: Vec<i64>,
            }

            let mut blocks: Vec<LyricBlock> = Vec::new();
            let mut cur_lines: Vec<usize> = Vec::new();
            let mut cur_tokens: Vec<i64> = Vec::new();
            for (idx, line) in lines.iter().enumerate() {
                let piece = if cur_lines.is_empty() {
                    line.trim().to_string()
                } else {
                    format!(" {}", line.trim())
                };
                let toks = state.tokenizer.encode(&piece);
                if !cur_lines.is_empty()
                    && (cur_lines.len() >= 3 || cur_tokens.len() + toks.len() > 42)
                {
                    blocks.push(LyricBlock {
                        line_indices: std::mem::take(&mut cur_lines),
                        tokens: std::mem::take(&mut cur_tokens),
                    });
                    let fresh_toks = state.tokenizer.encode(line.trim());
                    cur_lines.push(idx);
                    cur_tokens.extend_from_slice(&fresh_toks);
                } else {
                    cur_lines.push(idx);
                    cur_tokens.extend_from_slice(&toks);
                }
            }
            if !cur_lines.is_empty() {
                blocks.push(LyricBlock {
                    line_indices: cur_lines,
                    tokens: cur_tokens,
                });
            }

            let num_blocks = blocks.len();
            let mut scores: Vec<Vec<Option<f32>>> = vec![vec![None; num_chunks]; num_blocks];
            let assigned_chunks: Vec<usize> = if num_chunks <= 1 {
                for row in &mut scores {
                    if let Some(slot) = row.first_mut() {
                        *slot = Some(1.0);
                    }
                }
                vec![0; num_blocks]
            } else {
                // Adaptive search band: ±3 chunks (±75s) for normal tracks, ±5 chunks (±2m+)
                // for long tracks (>4.5 min) — cuts Stage 2 decoder work nearly in half while
                // still spanning long solos and intros.
                let half_band: usize = if num_chunks > 10 { 5 } else { 3 };
                let mut evals_done = 0usize;
                let total_evals: usize = (0..num_blocks)
                    .map(|b| {
                        let center = (b * (num_chunks - 1)) / num_blocks.saturating_sub(1).max(1);
                        let lo = center.saturating_sub(half_band);
                        let hi = (center + half_band).min(num_chunks - 1);
                        hi - lo + 1
                    })
                    .sum::<usize>()
                    .max(1);

                let mut last_reported_pct = 35usize;
                for (b_idx, block) in blocks.iter().enumerate() {
                    let center = (b_idx * (num_chunks - 1)) / num_blocks.saturating_sub(1).max(1);
                    let lo = center.saturating_sub(half_band);
                    let hi = (center + half_band).min(num_chunks - 1);

                    for (c_idx, enc) in encoded_chunks.iter().enumerate().take(hi + 1).skip(lo) {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(HushError::Other("Alignment cancelled.".into()));
                        }
                        if block.tokens.is_empty() {
                            scores[b_idx][c_idx] = Some(0.0);
                        } else {
                            let (_w, probs) = run_decoder_cross_attention(
                                &mut state.decoder,
                                state.variant.alignment_heads(),
                                enc.shape,
                                &enc.hidden,
                                &block.tokens,
                                0,
                                enc.valid_frames,
                            )?;
                            let mean_p = probs.iter().sum::<f32>() / (probs.len().max(1) as f32);
                            scores[b_idx][c_idx] = Some(mean_p);
                        }
                        evals_done += 1;
                        let pct = 40 + (evals_done * 35) / total_evals;
                        if pct >= last_reported_pct + 5 || evals_done == total_evals {
                            last_reported_pct = pct;
                            let detail = format!(
                        "Stage 2/3 · Global Needleman–Wunsch scoring ({evals_done}/{total_evals})"
                    );
                            on_progress(pct, 100, &detail);
                        }
                    }
                }

                needleman_wunsch_assign_blocks(&scores)
            };
            let dp_ms = t_dp_start.elapsed().as_millis() as u64;

            // Build per-block trace diagnostics for the debug UI.
            let mut block_traces = Vec::with_capacity(num_blocks);
            for (b_idx, &assigned_c) in assigned_chunks.iter().enumerate() {
                let block = &blocks[b_idx];
                let line_start = block.line_indices.first().copied().unwrap_or(0);
                let line_end = block.line_indices.last().copied().unwrap_or(line_start);
                let preview = lines
                    .get(line_start)
                    .map(|s| s.trim().chars().take(48).collect::<String>())
                    .unwrap_or_default();
                let enc = &encoded_chunks[assigned_c];
                let chunk_start_ms =
                    ((enc.start_sample as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;
                let chunk_end_ms =
                    chunk_start_ms + ((enc.valid_frames as f64) * FRAME_MS).round() as u64;
                let score = scores[b_idx][assigned_c].unwrap_or(0.0);

                let mut runner_up: Option<(usize, f32)> = None;
                for (c_idx, s_opt) in scores[b_idx].iter().enumerate() {
                    if c_idx == assigned_c {
                        continue;
                    }
                    if let Some(s) = *s_opt {
                        if runner_up.is_none_or(|(_, rs)| s > rs) {
                            runner_up = Some((c_idx, s));
                        }
                    }
                }
                let skipped_chunks_before = if b_idx == 0 {
                    assigned_c
                } else {
                    assigned_c.saturating_sub(assigned_chunks[b_idx - 1] + 1)
                };

                block_traces.push(AlignBlockTrace {
                    block_index: b_idx,
                    line_start,
                    line_end,
                    preview,
                    assigned_chunk: assigned_c,
                    chunk_start_ms,
                    chunk_end_ms,
                    score,
                    runner_up_chunk: runner_up.map(|(c, _)| c),
                    runner_up_score: runner_up.map(|(_, s)| s),
                    skipped_chunks_before,
                });
            }

            // Group lines assigned to each chunk c (in original line order).
            let mut chunk_line_groups: Vec<Vec<usize>> = vec![Vec::new(); num_chunks];
            for (b_idx, &c_idx) in assigned_chunks.iter().enumerate() {
                chunk_line_groups[c_idx].extend_from_slice(&blocks[b_idx].line_indices);
            }
            let chunk_line_counts: Vec<usize> = chunk_line_groups.iter().map(|g| g.len()).collect();

            // -----------------------------------------------------------------------
            // Stage 3 (75% -> 100%): Exact 20 ms Cross-Attention DTW per assigned chunk
            // -----------------------------------------------------------------------
            let t_dtw_start = Instant::now();
            let mut results: Vec<Option<WhisperAlignedLine>> =
                (0..lines.len()).map(|_| None).collect();
            let active_chunks = chunk_line_groups
                .iter()
                .filter(|g| !g.is_empty())
                .count()
                .max(1);
            let mut done_chunks = 0usize;
            let mut committed_total = 0usize;
            let mut last_stage3_partial = Instant::now();

            type WordTokSpan = (String, usize, usize);

            for (c_idx, line_indices) in chunk_line_groups.iter().enumerate() {
                if line_indices.is_empty() {
                    continue;
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err(HushError::Other("Alignment cancelled.".into()));
                }
                let detail = format!(
                    "Stage 3/3 · Cross-Attention DTW chunk {}/{}",
                    done_chunks + 1,
                    active_chunks
                );
                on_progress(75 + (done_chunks * 24) / active_chunks, 100, &detail);

                let enc = &encoded_chunks[c_idx];
                let chunk_origin_ms =
                    ((enc.start_sample as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;

                let mut batch_tokens: Vec<i64> = Vec::new();
                let mut line_word_spans: Vec<(usize, Vec<WordTokSpan>)> = Vec::new();

                for &line_idx in line_indices {
                    let words = split_line_into_units(&lines[line_idx], AlignGranularity::Words);
                    let mut line_toks: Vec<i64> = Vec::new();
                    let mut word_spans: Vec<WordTokSpan> = Vec::with_capacity(words.len());
                    let base_tok = batch_tokens.len();

                    for (w_idx, word) in words.iter().enumerate() {
                        let trimmed = word.trim_end();
                        let ts = base_tok + line_toks.len();
                        if !is_censored_word(trimmed) {
                            let is_chunk_first = batch_tokens.is_empty() && w_idx == 0;
                            let piece = if is_chunk_first {
                                trimmed.to_string()
                            } else {
                                format!(" {trimmed}")
                            };
                            line_toks.extend_from_slice(&state.tokenizer.encode(&piece));
                        }
                        let te = base_tok + line_toks.len();
                        word_spans.push((word.clone(), ts, te));
                    }

                    if batch_tokens.len() + line_toks.len() > 420 {
                        break;
                    }
                    batch_tokens.extend_from_slice(&line_toks);
                    line_word_spans.push((line_idx, word_spans));
                }

                if batch_tokens.is_empty() {
                    done_chunks += 1;
                    continue;
                }

                let (weights, probs) = run_decoder_cross_attention(
                    &mut state.decoder,
                    state.variant.alignment_heads(),
                    enc.shape,
                    &enc.hidden,
                    &batch_tokens,
                    0,
                    enc.valid_frames,
                )?;
                let dtw = dtw_align_matrix(&weights);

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

                    let (aligned_words, line_f0, line_f1) = build_aligned_words_for_line(
                        word_spans,
                        &weights,
                        &probs,
                        &dtw,
                        chunk_origin_ms,
                        raw_f0,
                        raw_f1,
                    );
                    let s_ms = aligned_words
                        .first()
                        .map(|w| w.start_ms)
                        .unwrap_or_else(|| {
                            chunk_origin_ms + ((line_f0 as f64) * FRAME_MS).round() as u64
                        });
                    let e_ms = aligned_words.last().map(|w| w.end_ms).unwrap_or_else(|| {
                        chunk_origin_ms + (((line_f1 + 1) as f64) * FRAME_MS).round() as u64
                    });

                    let (win_start_ms, win_end_ms, act) = extract_line_attention_curve(
                        &weights,
                        ts0,
                        te0,
                        line_f0,
                        line_f1,
                        enc.valid_frames,
                        chunk_origin_ms,
                    );

                    results[*line_idx] = Some(WhisperAlignedLine {
                        start_ms: s_ms,
                        end_ms: e_ms.max(s_ms + 150),
                        window_start_ms: win_start_ms,
                        window_end_ms: win_end_ms.max(win_start_ms + 150),
                        words: aligned_words,
                        vocal_activity: act,
                    });
                    committed_total += 1;
                }

                done_chunks += 1;
                if done_chunks < active_chunks && last_stage3_partial.elapsed().as_millis() >= 2_500
                {
                    last_stage3_partial = Instant::now();
                    let partial =
                        build_partial_lyric_lines(&results, lines, partial_granularity, total_ms);
                    on_partial(partial, committed_total);
                }
            }

            let dtw_ms = t_dtw_start.elapsed().as_millis() as u64;
            (
                results,
                "3-Stage Needleman–Wunsch Global DP + Cross-Attention DTW".to_string(),
                num_chunks,
                num_blocks,
                encode_ms,
                dp_ms,
                dtw_ms,
                chunk_line_counts,
                block_traces,
                scores,
            )
        }
    };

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

    // Regularize obviously collapsed/crowded low-confidence lines (e.g. a 25-char line
    // crammed into 0.20s at 6% confidence when a 2.0s gap exists before the next line).
    let n_out = out.len();
    for i in 0..n_out {
        let char_count = lines[i]
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count()
            .max(1);
        let dur = out[i].end_ms.saturating_sub(out[i].start_ms);
        let mean_conf = if out[i].words.is_empty() {
            0.0
        } else {
            out[i].words.iter().map(|w| w.confidence).sum::<f32>() / (out[i].words.len() as f32)
        };
        let min_natural_ms = (char_count as u64 * 28).clamp(320, 900);
        if dur < min_natural_ms && mean_conf < 0.30 {
            let left_bound = if i > 0 { out[i - 1].end_ms } else { 0 };
            let right_bound = if i + 1 < n_out {
                out[i + 1].start_ms
            } else {
                total_ms
            };
            let avail = right_bound.saturating_sub(left_bound);
            if avail > dur + 200 {
                let target_dur = avail.min((char_count as u64 * 85).clamp(900, 4_500));
                let new_start = left_bound;
                let new_end = (left_bound + target_dur).min(right_bound);
                let words = split_line_into_units(&lines[i], AlignGranularity::Words);
                out[i].start_ms = new_start;
                out[i].end_ms = new_end;
                out[i].window_start_ms = new_start;
                out[i].window_end_ms = new_end;
                out[i].words =
                    distribute_units_proportionally(&words, new_start, new_end, mean_conf, true);
            }
        }
    }

    on_progress(100, 100, "Done");
    let diagnostics = AlignDiagnostics {
        algorithm: algorithm_name,
        num_chunks,
        num_blocks,
        encode_ms,
        dp_ms,
        dtw_ms,
        chunk_line_counts,
        blocks: block_traces,
        score_matrix: scores,
    };
    Ok((out, diagnostics))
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
    nw_refine: bool,
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize, &str),
    on_partial: impl Fn(Vec<LyricLine>, usize),
) -> Result<Vec<LyricLine>> {
    let (aligned, _diag) = whisper_align_words_core(
        state,
        pcm_16k,
        lines,
        None,
        nw_refine,
        cancel,
        on_progress,
        on_partial,
    )?;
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
    nw_refine: bool,
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize, &str),
    on_partial: impl Fn(Vec<LyricLine>, usize),
) -> Result<SyllableAlignDebugResult> {
    let started = Instant::now();
    let duration_ms = ((pcm_16k.len() as f64) / (SAMPLE_RATE as f64) * 1000.0).round() as u64;

    let plain_lines: Vec<String> = timed_lines.iter().map(|l| l.text.clone()).collect();
    let (core, diagnostics) = whisper_align_words_core(
        state,
        pcm_16k,
        &plain_lines,
        Some(granularity),
        nw_refine,
        cancel,
        on_progress,
        on_partial,
    )?;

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
        nw_refine,
        granularity,
        hop_ms: FRAME_MS as u32,
        duration_ms,
        elapsed_ms: started.elapsed().as_millis() as u64,
        mean_confidence,
        regularized_count,
        lines: debug_lines,
        aligned_lines,
        diagnostics: Some(diagnostics),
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

    #[test]
    fn trim_token_span_from_peak_ignores_leading_intro_blip() {
        // Simulates a small blip at frame 0..2, 75 frames of silence, then the
        // true vocal peak at frames 80..90. Must snap to ~80 instead of frame 0.
        let mut row = vec![-0.8f32; 100];
        row[0] = 1.4;
        row[1] = 1.2;
        for slot in &mut row[80..=90] {
            *slot = 2.6;
        }
        let (t0, t1) = trim_token_span_from_peak(&row, 0, 95);
        assert_eq!(t0, 80);
        assert_eq!(t1, 90);
    }

    #[test]
    fn needleman_wunsch_assigns_blocks_across_solo_and_repeated_chorus() {
        // 6 audio chunks:
        // chunk 0: Chorus 1
        // chunk 1: Organ solo (all low)
        // chunk 2: Organ solo (all low)
        // chunk 3: Verse 1
        // chunk 4: Guitar solo (all low)
        // chunk 5: Chorus 2 (identical text to Chorus 1)
        let scores = vec![
            // Block 0 (Chorus 1): matches chunk 0 and chunk 5
            vec![
                Some(0.80),
                Some(0.05),
                Some(0.05),
                Some(0.08),
                Some(0.04),
                Some(0.85),
            ],
            // Block 1 (Verse 1): uniquely matches chunk 3
            vec![
                Some(0.06),
                Some(0.05),
                Some(0.04),
                Some(0.82),
                Some(0.05),
                Some(0.06),
            ],
            // Block 2 (Chorus 2): matches chunk 0 and chunk 5
            vec![
                Some(0.78),
                Some(0.05),
                Some(0.05),
                Some(0.07),
                Some(0.04),
                Some(0.84),
            ],
        ];
        let assigned = needleman_wunsch_assign_blocks(&scores);
        assert_eq!(assigned, vec![0, 3, 5]);
    }
}
