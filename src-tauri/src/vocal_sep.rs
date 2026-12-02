//! Local ONNX vocal separation using UVR MDX-Net (`Kim_Vocal_2.onnx`).
//!
//! Isolates singing vocals from drums, guitars, bass, and synths at 44.1 kHz
//! stereo before downmixing and resampling to 16 kHz mono for CTC forced
//! alignment.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use ort::session::Session;
use ort::value::Tensor;
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::error::{HushError, Result};

pub const VOCAL_SEP_MODEL_ID: &str = "kim-vocal-2";
pub const VOCAL_SEP_FILENAME: &str = "kim-vocal-2.onnx";
pub const VOCAL_SEP_URL: &str =
    "https://huggingface.co/diarizeapp/uvr-kim-vocal-2/resolve/main/Kim_Vocal_2.onnx";
pub const VOCAL_SEP_MIN_BYTES: u64 = 50_000_000;

const MDX_SAMPLE_RATE: usize = 44_100;
const OUT_SAMPLE_RATE: usize = 16_000;
const MDX_N_FFT: usize = 7680;
const MDX_HOP: usize = 1024;
const MDX_DIM_F: usize = 3072;
const MDX_DIM_T: usize = 256;
/// `center = true` STFT of `hop * (dim_t - 1)` samples produces exactly `dim_t` frames.
const MDX_CHUNK_SAMPLES: usize = MDX_HOP * (MDX_DIM_T - 1);
/// 50% overlap between consecutive MDX-Net inference chunks for seamless crossfading.
const MDX_STEP_SAMPLES: usize = MDX_CHUNK_SAMPLES / 2;
/// Cap decoded audio at 15 minutes (44.1 kHz stereo frames).
const MAX_STEREO_FRAMES: usize = 15 * 60 * MDX_SAMPLE_RATE;

/// Decode any GStreamer-readable URI into 44.1 kHz stereo `(left, right)` f32 PCM.
fn decode_pcm_stereo_44k(uri: &str) -> Result<(Vec<f32>, Vec<f32>)> {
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
        .field("channels", 2i32)
        .field("rate", MDX_SAMPLE_RATE as i32)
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

    let lr_acc: Arc<Mutex<(Vec<f32>, Vec<f32>)>> = Arc::new(Mutex::new((
        Vec::with_capacity(MDX_SAMPLE_RATE * 180),
        Vec::with_capacity(MDX_SAMPLE_RATE * 180),
    )));
    let lr_probe = Arc::clone(&lr_acc);
    let src_pad = filter
        .static_pad("src")
        .ok_or_else(|| HushError::Other("capsfilter has no src pad".into()))?;
    src_pad.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if let Some(buffer) = info.buffer() {
            if let Ok(map) = buffer.map_readable() {
                if let Ok(mut guard) = lr_probe.lock() {
                    if guard.0.len() < MAX_STEREO_FRAMES {
                        for &pair in map.as_slice().as_chunks::<8>().0 {
                            let l = f32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]);
                            let r = f32::from_le_bytes([pair[4], pair[5], pair[6], pair[7]]);
                            guard.0.push(l);
                            guard.1.push(r);
                            if guard.0.len() >= MAX_STEREO_FRAMES {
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
        .map_err(|e| HushError::Other(format!("Failed to start stereo decode pipeline: {e}")))?;

    if let Some(bus) = pipeline.bus() {
        for msg in bus.iter_timed(gst::ClockTime::from_seconds(60)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break,
                gst::MessageView::Error(err) => {
                    let _ = pipeline.set_state(gst::State::Null);
                    return Err(HushError::Other(format!(
                        "Stereo audio decode error: {}",
                        err.error()
                    )));
                }
                _ => {}
            }
        }
    }
    let _ = pipeline.set_state(gst::State::Null);

    let (left, right) = lr_acc
        .lock()
        .map_err(|_| HushError::Other("Stereo PCM buffer lock poisoned.".into()))?
        .clone();
    Ok((left, right))
}

fn periodic_hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| (0.5 * (1.0 - (2.0 * PI * i as f64 / n as f64).cos())) as f32)
        .collect()
}

/// Compute centered STFT of a stereo chunk (`len == MDX_CHUNK_SAMPLES`) into
/// `[1, 4, MDX_DIM_F, MDX_DIM_T]` layout: `[L_re, L_im, R_re, R_im]`.
fn mdx_stft_chunk(
    left: &[f32],
    right: &[f32],
    window: &[f32],
    fft_fwd: &Arc<dyn rustfft::Fft<f32>>,
    buf: &mut [Complex<f32>],
    out: &mut [f32],
) {
    let pad = MDX_N_FFT / 2;
    let plane_stride = MDX_DIM_F * MDX_DIM_T;
    let chunk_len = left.len();

    for (ch_idx, samples) in [left, right].iter().enumerate() {
        let re_plane = ch_idx * 2 * plane_stride;
        let im_plane = (ch_idx * 2 + 1) * plane_stride;

        for t in 0..MDX_DIM_T {
            let center_start = (t * MDX_HOP) as isize - pad as isize;
            for n in 0..MDX_N_FFT {
                let idx = center_start + n as isize;
                let s = if idx >= 0 && (idx as usize) < chunk_len {
                    samples[idx as usize]
                } else {
                    0.0
                };
                buf[n] = Complex::new(s * window[n], 0.0);
            }
            fft_fwd.process(buf);

            for (f, c) in buf.iter().enumerate().take(MDX_DIM_F) {
                let off = f * MDX_DIM_T + t;
                out[re_plane + off] = c.re;
                out[im_plane + off] = c.im;
            }
        }
    }
}

/// Reconstruct stereo time-domain chunk (`len == MDX_CHUNK_SAMPLES`) from
/// `[1, 4, MDX_DIM_F, MDX_DIM_T]` STFT output.
fn mdx_istft_chunk(
    spec: &[f32],
    window: &[f32],
    fft_inv: &Arc<dyn rustfft::Fft<f32>>,
    buf: &mut [Complex<f32>],
    out_l: &mut [f32],
    out_r: &mut [f32],
) {
    let pad = MDX_N_FFT / 2;
    let padded_len = MDX_CHUNK_SAMPLES + MDX_N_FFT;
    let plane_stride = MDX_DIM_F * MDX_DIM_T;
    let inv_n = 1.0 / (MDX_N_FFT as f32);

    let mut acc = vec![0.0f32; padded_len];
    let mut win_sq = vec![0.0f32; padded_len];

    for t in 0..MDX_DIM_T {
        let pos = t * MDX_HOP;
        for n in 0..MDX_N_FFT {
            win_sq[pos + n] += window[n] * window[n];
        }
    }

    for (ch_idx, out_ch) in [out_l, out_r].into_iter().enumerate() {
        acc.fill(0.0);
        let re_plane = ch_idx * 2 * plane_stride;
        let im_plane = (ch_idx * 2 + 1) * plane_stride;

        for t in 0..MDX_DIM_T {
            buf.fill(Complex::new(0.0, 0.0));
            for f in 0..MDX_DIM_F {
                let off = f * MDX_DIM_T + t;
                let c = Complex::new(spec[re_plane + off], spec[im_plane + off]);
                buf[f] = c;
                if f > 0 {
                    buf[MDX_N_FFT - f] = c.conj();
                }
            }
            fft_inv.process(buf);

            let pos = t * MDX_HOP;
            for n in 0..MDX_N_FFT {
                acc[pos + n] += buf[n].re * inv_n * window[n];
            }
        }

        for i in 0..MDX_CHUNK_SAMPLES {
            let denom = win_sq[pad + i];
            out_ch[i] = if denom > 1e-8 {
                acc[pad + i] / denom
            } else {
                0.0
            };
        }
    }
}

/// Anti-aliased windowed-sinc resampler from 44.1 kHz to 16 kHz mono.
pub fn resample_44k_to_16k(input: &[f32]) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    let ratio = (MDX_SAMPLE_RATE as f64) / (OUT_SAMPLE_RATE as f64);
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let cutoff = (OUT_SAMPLE_RATE as f64) / (MDX_SAMPLE_RATE as f64); // ~0.3628
    let half_taps: isize = 12;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let src = (i as f64) * ratio;
        let center = src.floor() as isize;
        let mut sum = 0.0f64;
        let mut w_sum = 0.0f64;

        for k in (center - half_taps)..=(center + half_taps) {
            if k < 0 || (k as usize) >= input.len() {
                continue;
            }
            let x = src - (k as f64);
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                let px = PI * cutoff * x;
                px.sin() / px
            };
            // Hann window over [-half_taps, +half_taps]
            let u = x / (half_taps as f64);
            let win = 0.5 * (1.0 + (PI * u).cos());
            let w = sinc * win;
            sum += (input[k as usize] as f64) * w;
            w_sum += w;
        }
        out.push(if w_sum.abs() > 1e-9 {
            (sum / w_sum) as f32
        } else {
            0.0
        });
    }
    out
}

/// Run `Kim_Vocal_2.onnx` vocal separation on `audio_uri` and return isolated
/// 16 kHz mono vocal PCM suitable for Wav2Vec2 / MMS CTC alignment.
pub fn separate_vocals_16k(
    session: &mut Session,
    audio_uri: &str,
    cancel: &AtomicBool,
    on_progress: impl Fn(usize, usize),
) -> Result<Vec<f32>> {
    if cancel.load(Ordering::Relaxed) {
        return Err(HushError::Other("Alignment cancelled.".into()));
    }
    let (left, right) = decode_pcm_stereo_44k(audio_uri)?;
    let total = left.len();
    if total < 1600 {
        return Err(HushError::Other(
            "Decoded audio is too short for vocal separation.".into(),
        ));
    }

    let input_name = session
        .inputs()
        .first()
        .map(|i| i.name().to_string())
        .unwrap_or_else(|| "input".to_string());

    let mut planner = FftPlanner::<f32>::new();
    let fft_fwd = planner.plan_fft_forward(MDX_N_FFT);
    let fft_inv = planner.plan_fft_inverse(MDX_N_FFT);
    let window = periodic_hann(MDX_N_FFT);

    let mut fft_buf = vec![Complex::new(0.0f32, 0.0f32); MDX_N_FFT];
    let spec_len = 4 * MDX_DIM_F * MDX_DIM_T;
    let mut spec_in = vec![0.0f32; spec_len];
    let mut chunk_l = vec![0.0f32; MDX_CHUNK_SAMPLES];
    let mut chunk_r = vec![0.0f32; MDX_CHUNK_SAMPLES];
    let mut voc_l = vec![0.0f32; MDX_CHUNK_SAMPLES];
    let mut voc_r = vec![0.0f32; MDX_CHUNK_SAMPLES];

    // Raised-cosine crossfade window for 50% overlapping chunks.
    let fade_win: Vec<f32> = (0..MDX_CHUNK_SAMPLES)
        .map(|i| {
            let phase = (i as f64) / (MDX_CHUNK_SAMPLES as f64);
            (0.5 * (1.0 - (2.0 * PI * phase).cos())) as f32
        })
        .collect();

    let mut out_mono = vec![0.0f32; total];
    let mut out_weight = vec![0.0f32; total];

    // Pad one half-chunk before start and after end so the raised-cosine
    // window covers the very first and last samples smoothly.
    let mut starts: Vec<isize> = Vec::new();
    let mut pos: isize = -(MDX_STEP_SAMPLES as isize);
    while pos < total as isize {
        starts.push(pos);
        pos += MDX_STEP_SAMPLES as isize;
    }
    let total_chunks = starts.len();

    for (chunk_idx, &start) in starts.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(HushError::Other("Alignment cancelled.".into()));
        }
        on_progress(chunk_idx, total_chunks);

        for i in 0..MDX_CHUNK_SAMPLES {
            let src = start + i as isize;
            if src >= 0 && (src as usize) < total {
                chunk_l[i] = left[src as usize];
                chunk_r[i] = right[src as usize];
            } else {
                chunk_l[i] = 0.0;
                chunk_r[i] = 0.0;
            }
        }

        mdx_stft_chunk(
            &chunk_l,
            &chunk_r,
            &window,
            &fft_fwd,
            &mut fft_buf,
            &mut spec_in,
        );

        let tensor = Tensor::from_array(([1usize, 4, MDX_DIM_F, MDX_DIM_T], spec_in.clone()))
            .map_err(|e| HushError::Other(format!("MDX tensor creation failed: {e}")))?;

        let outputs = session
            .run(ort::inputs![input_name.as_str() => tensor])
            .map_err(|e| HushError::Other(format!("MDX vocal separation inference failed: {e}")))?;

        let (shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| HushError::Other(format!("Failed to read MDX output tensor: {e}")))?;

        if shape.len() != 4
            || shape[1] as usize != 4
            || shape[2] as usize != MDX_DIM_F
            || shape[3] as usize != MDX_DIM_T
        {
            return Err(HushError::Other(format!(
                "Unexpected MDX output shape: {shape:?}"
            )));
        }

        mdx_istft_chunk(raw, &window, &fft_inv, &mut fft_buf, &mut voc_l, &mut voc_r);

        for i in 0..MDX_CHUNK_SAMPLES {
            let dst = start + i as isize;
            if dst >= 0 && (dst as usize) < total {
                let w = fade_win[i];
                let mono = 0.5 * (voc_l[i] + voc_r[i]);
                out_mono[dst as usize] += mono * w;
                out_weight[dst as usize] += w;
            }
        }
    }
    on_progress(total_chunks, total_chunks);

    for i in 0..total {
        if out_weight[i] > 1e-6 {
            out_mono[i] /= out_weight[i];
        }
    }

    Ok(resample_44k_to_16k(&out_mono))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stft_istft_roundtrip_reconstructs_low_freq_signal() {
        // A 440 Hz sine wave is well below the MDX dim_f cutoff (~17.6 kHz)
        // and should reconstruct with near-zero error away from chunk edges.
        let left: Vec<f32> = (0..MDX_CHUNK_SAMPLES)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / MDX_SAMPLE_RATE as f64).sin() as f32)
            .collect();
        let right: Vec<f32> = (0..MDX_CHUNK_SAMPLES)
            .map(|i| (2.0 * PI * 880.0 * i as f64 / MDX_SAMPLE_RATE as f64).cos() as f32)
            .collect();

        let mut planner = FftPlanner::<f32>::new();
        let fft_fwd = planner.plan_fft_forward(MDX_N_FFT);
        let fft_inv = planner.plan_fft_inverse(MDX_N_FFT);
        let window = periodic_hann(MDX_N_FFT);
        let mut buf = vec![Complex::new(0.0f32, 0.0f32); MDX_N_FFT];
        let mut spec = vec![0.0f32; 4 * MDX_DIM_F * MDX_DIM_T];
        let mut out_l = vec![0.0f32; MDX_CHUNK_SAMPLES];
        let mut out_r = vec![0.0f32; MDX_CHUNK_SAMPLES];

        mdx_stft_chunk(&left, &right, &window, &fft_fwd, &mut buf, &mut spec);
        mdx_istft_chunk(&spec, &window, &fft_inv, &mut buf, &mut out_l, &mut out_r);

        // Check interior away from zero-padded edges.
        let mut max_err_l = 0.0f32;
        let mut max_err_r = 0.0f32;
        for i in MDX_N_FFT..(MDX_CHUNK_SAMPLES - MDX_N_FFT) {
            max_err_l = max_err_l.max((left[i] - out_l[i]).abs());
            max_err_r = max_err_r.max((right[i] - out_r[i]).abs());
        }
        assert!(
            max_err_l < 1e-4,
            "left STFT roundtrip error too high: {max_err_l}"
        );
        assert!(
            max_err_r < 1e-4,
            "right STFT roundtrip error too high: {max_err_r}"
        );
    }

    #[test]
    fn resample_44k_to_16k_preserves_duration_and_tone() {
        // 1 second of 440 Hz tone at 44.1 kHz -> 16000 samples at 16 kHz.
        let src: Vec<f32> = (0..MDX_SAMPLE_RATE)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / MDX_SAMPLE_RATE as f64).sin() as f32)
            .collect();
        let dst = resample_44k_to_16k(&src);
        assert_eq!(dst.len(), OUT_SAMPLE_RATE);

        let mut max_err = 0.0f32;
        for (i, &sample) in dst.iter().enumerate().take(OUT_SAMPLE_RATE - 64).skip(64) {
            let expected = (2.0 * PI * 440.0 * i as f64 / OUT_SAMPLE_RATE as f64).sin() as f32;
            max_err = max_err.max((sample - expected).abs());
        }
        assert!(
            max_err < 1e-2,
            "resampled 440 Hz tone error too high: {max_err}"
        );
    }
}
