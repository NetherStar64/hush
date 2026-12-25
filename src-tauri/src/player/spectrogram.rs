use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use serde::Serialize;

use crate::error::{HushError, Result};

/// FFT window size. 4096 samples gives ~10.8 Hz bin spacing at 44.1 kHz,
/// providing clean low-frequency resolution on a logarithmic Y axis.
const FFT_SIZE: usize = 4096;
/// Number of logarithmically spaced frequency rows in the output grid.
const LOG_BINS: usize = 512;
/// Target maximum number of time columns in the output grid.
const MAX_COLS: usize = 1400;
/// Floor frequency for the logarithmic Y axis (Hz).
const MIN_FREQ_HZ: f64 = 20.0;
/// Dynamic range mapped linearly into `0..=255` (`min_db..=max_db`).
const MIN_DB: f32 = -100.0;
const MAX_DB: f32 = 0.0;
/// Hard timeout for decoding a single track.
const DECODE_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum cached spectrograms kept in memory.
const MAX_CACHE_ENTRIES: usize = 6;
/// Maximum raw FFT frames kept before triggering 2x column merge.
const MERGE_THRESHOLD: usize = MAX_COLS * 2;

/// Quantized spectrogram payload returned to the popout viewer.
///
/// `data_base64` encodes `width * height` bytes in row-major order where row `0`
/// is the highest frequency (`max_freq`) and row `height - 1` is `min_freq`.
/// Each byte `b` represents `min_db + (b / 255.0) * (max_db - min_db)` dBFS.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrogramData {
    pub width: usize,
    pub height: usize,
    pub sample_rate: u32,
    pub channels: u32,
    pub duration: f64,
    pub min_freq: f64,
    pub max_freq: f64,
    pub min_db: f32,
    pub max_db: f32,
    pub data_base64: String,
}

static CACHE: OnceLock<Mutex<HashMap<String, SpectrogramData>>> = OnceLock::new();

pub fn get_cached(track_id: &str) -> Option<SpectrogramData> {
    let cache = CACHE.get()?;
    cache.lock().ok()?.get(track_id).cloned()
}

pub fn store_cached(track_id: String, data: SpectrogramData) {
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&track_id) {
            if let Some(first) = guard.keys().next().cloned() {
                guard.remove(&first);
            }
        }
        guard.insert(track_id, data);
    }
}

/// Decode `uri` at its native sample rate via GStreamer and compute a
/// logarithmic-frequency, dBFS-scaled spectrogram.
pub fn compute_spectrogram(uri: &str, duration_hint: Option<f64>) -> Result<SpectrogramData> {
    gst::init().map_err(|err| HushError::Other(format!("GStreamer init failed: {err}")))?;

    let source = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri)
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let convert = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| HushError::Other(e.to_string()))?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "F32LE")
        .field("layout", "interleaved")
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
    for el in [&source, &convert, &filter, &sink] {
        pipeline
            .add(el)
            .map_err(|e| HushError::Other(e.to_string()))?;
    }
    gst::Element::link_many([&convert, &filter, &sink])
        .map_err(|e| HushError::Other(e.to_string()))?;

    let convert_for_pad = convert.clone();
    source.connect_pad_added(move |_src, pad| {
        let is_audio = pad
            .current_caps()
            .or_else(|| Some(pad.query_caps(None)))
            .and_then(|c| c.structure(0).map(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        if !is_audio {
            return;
        }
        if let Some(sink_pad) = convert_for_pad.static_pad("sink") {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        }
    });

    let analyzer = Arc::new(Mutex::new(AnalyzerState::new(duration_hint)));
    let analyzer_probe = Arc::clone(&analyzer);

    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
        if let Some(buffer) = info.buffer() {
            if let Ok(mut state) = analyzer_probe.lock() {
                if !state.initialized {
                    if let Some(caps) = pad.current_caps() {
                        if let Some(s) = caps.structure(0) {
                            let rate = s.get::<i32>("rate").unwrap_or(44_100).max(8_000) as u32;
                            let channels = s.get::<i32>("channels").unwrap_or(2).max(1) as u32;
                            state.init(rate, channels);
                        }
                    }
                }
                if state.initialized {
                    if let Ok(map) = buffer.map_readable() {
                        state.push_bytes(map.as_slice());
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
    let deadline = Instant::now() + DECODE_TIMEOUT;

    let outcome = loop {
        if Instant::now() > deadline {
            break Err(HushError::Other("Spectrogram decoding timed out.".into()));
        }
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break Ok(()),
                gst::MessageView::Error(err) => {
                    let detail = err.error().to_string();
                    let debug = err.debug().map(|d| d.to_string()).unwrap_or_default();
                    break Err(HushError::Other(if debug.is_empty() {
                        detail
                    } else {
                        format!("{detail} ({debug})")
                    }));
                }
                _ => {}
            }
        }
    };

    let _ = pipeline.set_state(gst::State::Null);
    outcome?;

    let mut state = analyzer
        .lock()
        .map_err(|_| HushError::Other("Spectrogram analyzer lock poisoned.".into()))?;
    state.finalize()
}

struct AnalyzerState {
    initialized: bool,
    sample_rate: u32,
    channels: u32,
    duration_hint: Option<f64>,
    hop_samples: usize,
    total_samples: u64,
    /// Sliding mono sample buffer of up to `FFT_SIZE` samples.
    ring: Vec<f32>,
    samples_since_fft: usize,
    /// Stored quantized columns, each length `LOG_BINS` (row 0 = min_freq).
    columns: Vec<Vec<u8>>,
    /// Merge stride when frames exceed `MERGE_THRESHOLD` (doubled each merge).
    merge_factor: usize,
    /// Accumulator for merging `merge_factor` consecutive FFT frames (max-hold).
    merge_buf: Vec<u8>,
    merge_count: usize,
    /// Precomputed Hann window and coherent gain normalization factor.
    window: Vec<f32>,
    norm: f32,
    /// FFT plan & reusable scratch buffers.
    fft: Arc<dyn rustfft::Fft<f32>>,
    fft_buf: Vec<Complex<f32>>,
    mag_buf: Vec<f32>,
    /// Precomputed logarithmic frequency bin bounds (indices into `mag_buf`).
    log_map: Vec<LogRow>,
}

#[derive(Clone, Copy)]
enum LogRow {
    /// Range spans multiple FFT bins; take max over `[start..=end]`.
    Range { start: usize, end: usize },
    /// Range is narrower than one bin; linearly interpolate `idx` and `idx + 1`.
    Lerp { idx: usize, frac: f32 },
}

impl AnalyzerState {
    fn new(duration_hint: Option<f64>) -> Self {
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|n| {
                0.5 * (1.0 - (2.0 * std::f32::consts::PI * n as f32 / (FFT_SIZE - 1) as f32).cos())
            })
            .collect();
        let window_sum: f32 = window.iter().sum();
        // Multiply positive-frequency FFT bin magnitudes by `2 / sum(w)` so a
        // full-scale sine wave (amplitude 1.0) reads 0.0 dBFS.
        let norm = 2.0 / window_sum.max(1.0);

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);

        Self {
            initialized: false,
            sample_rate: 44_100,
            channels: 2,
            duration_hint,
            hop_samples: FFT_SIZE / 2,
            total_samples: 0,
            ring: Vec::with_capacity(FFT_SIZE),
            samples_since_fft: 0,
            columns: Vec::with_capacity(MAX_COLS + 64),
            merge_factor: 1,
            merge_buf: vec![0u8; LOG_BINS],
            merge_count: 0,
            window,
            norm,
            fft,
            fft_buf: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            mag_buf: vec![0.0f32; FFT_SIZE / 2 + 1],
            log_map: Vec::new(),
        }
    }

    fn init(&mut self, sample_rate: u32, channels: u32) {
        self.sample_rate = sample_rate;
        self.channels = channels;
        self.log_map = build_log_map(sample_rate, FFT_SIZE, LOG_BINS);

        if let Some(dur) = self.duration_hint.filter(|d| *d > 0.5 && d.is_finite()) {
            let est_samples = (dur * sample_rate as f64) as usize;
            let desired_hop = (est_samples / MAX_COLS).max(FFT_SIZE / 4);
            // Keep hop reasonable so short tracks still have dense frames.
            self.hop_samples = desired_hop.clamp(512, est_samples.max(512));
        } else {
            self.hop_samples = FFT_SIZE / 2;
        }
        self.initialized = true;
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let ch = self.channels as usize;
        let frame_bytes = ch * 4;
        if frame_bytes == 0 {
            return;
        }
        let inv_ch = 1.0 / ch as f32;
        let mut offset = 0;
        while offset + frame_bytes <= bytes.len() {
            let mut sum = 0.0f32;
            for c in 0..ch {
                let start = offset + c * 4;
                let sample = f32::from_le_bytes([
                    bytes[start],
                    bytes[start + 1],
                    bytes[start + 2],
                    bytes[start + 3],
                ]);
                sum += if sample.is_finite() { sample } else { 0.0 };
            }
            self.push_sample(sum * inv_ch);
            offset += frame_bytes;
        }
    }

    fn push_sample(&mut self, sample: f32) {
        self.total_samples += 1;
        if self.ring.len() < FFT_SIZE {
            self.ring.push(sample);
            if self.ring.len() == FFT_SIZE {
                self.process_frame();
                self.samples_since_fft = 0;
            }
            return;
        }

        // Append to ring buffer and shift in blocks of `hop_samples` to avoid
        // O(N) memmove on every single sample.
        self.ring.push(sample);
        self.samples_since_fft += 1;
        if self.samples_since_fft >= self.hop_samples {
            let drain = self.ring.len() - FFT_SIZE;
            if drain > 0 {
                self.ring.drain(0..drain);
            }
            self.process_frame();
            self.samples_since_fft = 0;
        }
    }

    fn process_frame(&mut self) {
        for (i, dst) in self.fft_buf.iter_mut().enumerate() {
            dst.re = self.ring[i] * self.window[i];
            dst.im = 0.0;
        }
        self.fft.process(&mut self.fft_buf);

        let nyquist_bin = FFT_SIZE / 2;
        for (k, mag) in self.mag_buf.iter_mut().enumerate() {
            let c = self.fft_buf[k];
            let scale = if k == 0 || k == nyquist_bin {
                self.norm * 0.5
            } else {
                self.norm
            };
            *mag = (c.re * c.re + c.im * c.im).sqrt() * scale;
        }

        for (row_idx, row) in self.log_map.iter().enumerate() {
            let mag = match *row {
                LogRow::Range { start, end } => {
                    let mut peak = 0.0f32;
                    for &m in &self.mag_buf[start..=end] {
                        if m > peak {
                            peak = m;
                        }
                    }
                    peak
                }
                LogRow::Lerp { idx, frac } => {
                    let a = self.mag_buf[idx];
                    let b = self.mag_buf[(idx + 1).min(nyquist_bin)];
                    a + (b - a) * frac
                }
            };
            let q = mag_to_u8(mag);
            if q > self.merge_buf[row_idx] {
                self.merge_buf[row_idx] = q;
            }
        }

        self.merge_count += 1;
        if self.merge_count >= self.merge_factor {
            self.flush_merge();
        }
    }

    fn flush_merge(&mut self) {
        if self.merge_count == 0 {
            return;
        }
        self.columns.push(self.merge_buf.clone());
        self.merge_buf.fill(0);
        self.merge_count = 0;

        if self.columns.len() >= MERGE_THRESHOLD {
            self.compact_halve();
        }
    }

    fn compact_halve(&mut self) {
        let mut next = Vec::with_capacity(self.columns.len() / 2 + 1);
        let mut i = 0;
        while i < self.columns.len() {
            if i + 1 < self.columns.len() {
                let mut col = self.columns[i].clone();
                let rhs = &self.columns[i + 1];
                for (a, &b) in col.iter_mut().zip(rhs.iter()) {
                    if b > *a {
                        *a = b;
                    }
                }
                next.push(col);
            } else {
                next.push(self.columns[i].clone());
            }
            i += 2;
        }
        self.columns = next;
        self.merge_factor *= 2;
    }

    fn finalize(&mut self) -> Result<SpectrogramData> {
        if !self.initialized || self.total_samples == 0 {
            return Err(HushError::Other("No audio samples decoded.".into()));
        }
        if self.columns.is_empty() && !self.ring.is_empty() {
            while self.ring.len() < FFT_SIZE {
                self.ring.push(0.0);
            }
            self.process_frame();
        }
        self.flush_merge();

        if self.columns.is_empty() {
            return Err(HushError::Other("No spectrogram frames produced.".into()));
        }

        // Downsample to at most MAX_COLS using max-hold per output column.
        let out_width = self.columns.len().min(MAX_COLS);
        let out_height = LOG_BINS;
        let mut pixels = vec![0u8; out_width * out_height];

        let src_len = self.columns.len();
        for x in 0..out_width {
            let start = x * src_len / out_width;
            let end = ((x + 1) * src_len / out_width).max(start + 1).min(src_len);
            for y in 0..out_height {
                // Flip vertically so row 0 is max_freq and row height-1 is min_freq.
                let src_y = out_height - 1 - y;
                let mut peak = 0u8;
                for col in &self.columns[start..end] {
                    let v = col[src_y];
                    if v > peak {
                        peak = v;
                    }
                }
                pixels[y * out_width + x] = peak;
            }
        }

        let duration = self.total_samples as f64 / self.sample_rate as f64;
        let max_freq = self.sample_rate as f64 / 2.0;

        Ok(SpectrogramData {
            width: out_width,
            height: out_height,
            sample_rate: self.sample_rate,
            channels: self.channels,
            duration,
            min_freq: MIN_FREQ_HZ,
            max_freq,
            min_db: MIN_DB,
            max_db: MAX_DB,
            data_base64: encode_base64(&pixels),
        })
    }
}

fn build_log_map(sample_rate: u32, fft_size: usize, num_rows: usize) -> Vec<LogRow> {
    let max_freq = sample_rate as f64 / 2.0;
    let min_freq = MIN_FREQ_HZ.min(max_freq * 0.5);
    let ratio = max_freq / min_freq;
    let bin_hz = sample_rate as f64 / fft_size as f64;
    let max_bin = fft_size / 2;

    let mut map = Vec::with_capacity(num_rows);
    for y in 0..num_rows {
        let f_low = min_freq * ratio.powf(y as f64 / num_rows as f64);
        let f_high = min_freq * ratio.powf((y + 1) as f64 / num_rows as f64);
        let b_low = f_low / bin_hz;
        let b_high = f_high / bin_hz;

        let i_low = b_low.floor() as usize;
        let i_high = b_high.ceil() as usize;

        if i_high > i_low + 1 {
            map.push(LogRow::Range {
                start: i_low.min(max_bin),
                end: i_high.min(max_bin),
            });
        } else {
            let b_mid = (b_low + b_high) * 0.5;
            let idx = (b_mid.floor() as usize).min(max_bin.saturating_sub(1));
            let frac = (b_mid - idx as f64).clamp(0.0, 1.0) as f32;
            map.push(LogRow::Lerp { idx, frac });
        }
    }
    map
}

#[inline]
fn mag_to_u8(mag: f32) -> u8 {
    if mag <= 1e-6 {
        return 0;
    }
    let db = 20.0 * mag.log10();
    let norm = (db - MIN_DB) / (MAX_DB - MIN_DB);
    (norm * 255.0).round().clamp(0.0, 255.0) as u8
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | input[i + 2] as u32;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn mag_to_u8_maps_dbfs_accurately() {
        assert_eq!(mag_to_u8(1.0), 255); // 0 dBFS
        assert_eq!(mag_to_u8(0.0), 0); // -inf dBFS
        let minus_6 = mag_to_u8(0.501_187); // ~ -6 dBFS
        assert!((238..=242).contains(&minus_6), "got {minus_6}");
        let minus_50 = mag_to_u8(0.003_162_28); // -50 dBFS
        assert!((126..=130).contains(&minus_50), "got {minus_50}");
    }

    #[test]
    fn analyzer_detects_full_scale_sine_at_log_frequency() {
        let sample_rate = 44_100u32;
        let freq = 1_000.0f32;
        let mut state = AnalyzerState::new(Some(1.0));
        state.init(sample_rate, 1);

        let num_samples = sample_rate as usize;
        for n in 0..num_samples {
            let t = n as f32 / sample_rate as f32;
            let sample = (2.0 * std::f32::consts::PI * freq * t).sin();
            state.push_sample(sample);
        }

        let spec = state.finalize().expect("spectrogram");
        assert_eq!(spec.sample_rate, sample_rate);
        assert_eq!(spec.height, LOG_BINS);
        assert!(spec.width >= 1);

        // Locate expected row for 1 kHz (row 0 = max_freq, row H-1 = min_freq).
        let ratio = spec.max_freq / spec.min_freq;
        let log_pos = (freq as f64 / spec.min_freq).ln() / ratio.ln();
        let expected_row = ((1.0 - log_pos) * spec.height as f64).round() as usize;

        // Decode column 0 directly from the stored state before base64.
        let mut best_row = 0usize;
        let mut best_val = 0u8;
        for src_y in 0..LOG_BINS {
            let val = state.columns[0][src_y];
            let flipped_y = LOG_BINS - 1 - src_y;
            if val > best_val {
                best_val = val;
                best_row = flipped_y;
            }
        }
        assert!(
            best_row.abs_diff(expected_row) <= 2,
            "expected row {expected_row}, got {best_row}"
        );
        assert!(
            best_val >= 250,
            "full-scale sine should be near 0 dBFS, got {best_val}/255"
        );
    }
}
