import type { EqBand } from "./types";

export const EQ_MIN_FREQ = 20;
export const EQ_MAX_FREQ = 20_000;
const SAMPLE_RATE = 48_000;

/** Map frequency in Hz (20..20000) to normalized X in [0, 1] on a log scale. */
export function freqToNormX(freq: number): number {
  const clamped = Math.max(EQ_MIN_FREQ, Math.min(EQ_MAX_FREQ, freq));
  const minLog = Math.log10(EQ_MIN_FREQ);
  const maxLog = Math.log10(EQ_MAX_FREQ);
  return (Math.log10(clamped) - minLog) / (maxLog - minLog);
}

/** Map normalized X in [0, 1] back to frequency in Hz on a log scale. */
export function normXToFreq(x: number): number {
  const clamped = Math.max(0, Math.min(1, x));
  const minLog = Math.log10(EQ_MIN_FREQ);
  const maxLog = Math.log10(EQ_MAX_FREQ);
  return Math.pow(10, minLog + clamped * (maxLog - minLog));
}

/**
 * Evaluate the exact magnitude response (in dB) of a single RBJ biquad filter
 * at frequency `evalFreq` Hz (sample rate 48 kHz).
 */
export function bandResponseDb(band: EqBand, evalFreq: number): number {
  if (!band.enabled || Math.abs(band.gain) < 1e-4) return 0;

  const f0 = Math.max(20, Math.min(20_000, band.freq));
  const q = Math.max(0.1, Math.min(18, band.q));
  const A = Math.pow(10, band.gain / 40);
  const w0 = (2 * Math.PI * f0) / SAMPLE_RATE;
  const cosW0 = Math.cos(w0);
  const sinW0 = Math.sin(w0);
  const alpha = sinW0 / (2 * q);

  let b0 = 1;
  let b1 = 0;
  let b2 = 0;
  let a0 = 1;
  let a1 = 0;
  let a2 = 0;

  if (band.filterType === "peak") {
    b0 = 1 + alpha * A;
    b1 = -2 * cosW0;
    b2 = 1 - alpha * A;
    a0 = 1 + alpha / A;
    a1 = -2 * cosW0;
    a2 = 1 - alpha / A;
  } else if (band.filterType === "low-shelf") {
    const twoSqrtAAlpha = 2 * Math.sqrt(A) * alpha;
    b0 = A * (A + 1 - (A - 1) * cosW0 + twoSqrtAAlpha);
    b1 = 2 * A * (A - 1 - (A + 1) * cosW0);
    b2 = A * (A + 1 - (A - 1) * cosW0 - twoSqrtAAlpha);
    a0 = A + 1 + (A - 1) * cosW0 + twoSqrtAAlpha;
    a1 = -2 * (A - 1 + (A + 1) * cosW0);
    a2 = A + 1 + (A - 1) * cosW0 - twoSqrtAAlpha;
  } else {
    // high-shelf
    const twoSqrtAAlpha = 2 * Math.sqrt(A) * alpha;
    b0 = A * (A + 1 + (A - 1) * cosW0 + twoSqrtAAlpha);
    b1 = -2 * A * (A - 1 + (A + 1) * cosW0);
    b2 = A * (A + 1 + (A - 1) * cosW0 - twoSqrtAAlpha);
    a0 = A + 1 - (A - 1) * cosW0 + twoSqrtAAlpha;
    a1 = 2 * (A - 1 - (A + 1) * cosW0);
    a2 = A + 1 - (A - 1) * cosW0 - twoSqrtAAlpha;
  }

  // Evaluate |H(e^{jw})|^2 using cos(w) and cos(2w)
  const w = (2 * Math.PI * evalFreq) / SAMPLE_RATE;
  const phi = Math.sin(w / 2);
  const phi2 = phi * phi;

  const bn0 = b0 / a0;
  const bn1 = b1 / a0;
  const bn2 = b2 / a0;
  const an1 = a1 / a0;
  const an2 = a2 / a0;

  const num =
    Math.pow(bn0 + bn1 + bn2, 2) -
    4 * (bn0 * bn1 + 4 * bn0 * bn2 + bn1 * bn2) * phi2 +
    16 * bn0 * bn2 * phi2 * phi2;
  const den =
    Math.pow(1 + an1 + an2, 2) -
    4 * (an1 + 4 * an2 + an1 * an2) * phi2 +
    16 * an2 * phi2 * phi2;

  if (num <= 0 || den <= 0) return 0;
  return 10 * Math.log10(num / den);
}

/** Sum the dB response of all enabled bands at `evalFreq` Hz. */
export function compositeResponseDb(bands: EqBand[], evalFreq: number): number {
  let total = 0;
  for (const band of bands) {
    total += bandResponseDb(band, evalFreq);
  }
  return total;
}

/**
 * Compute recommended preamp attenuation (in dB, <= 0) so the highest positive
 * boost across the audible spectrum never clips 0 dBFS.
 */
export function computeAutoHeadroom(bands: EqBand[]): number {
  let maxBoost = 0;
  const steps = 160;
  for (let i = 0; i <= steps; i += 1) {
    const freq = normXToFreq(i / steps);
    const db = compositeResponseDb(bands, freq);
    if (db > maxBoost) maxBoost = db;
  }
  if (maxBoost <= 0.05) return 0;
  // Round to nearest 0.1 dB with a tiny 0.1 dB safety margin
  return -Math.min(24, Math.ceil((maxBoost + 0.1) * 10) / 10);
}

export function formatFreqLabel(freq: number): string {
  if (freq >= 1000) {
    const khz = freq / 1000;
    return `${khz >= 10 ? khz.toFixed(0) : khz.toFixed(1).replace(/\.0$/, "")}k`;
  }
  return `${Math.round(freq)}`;
}

const NOTE_NAMES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
];

/** Map a frequency in Hz to the nearest musical note (e.g. 440 -> "A4"). */
export function freqToMusicalNote(freq: number): string {
  if (!Number.isFinite(freq) || freq <= 0) return "";
  const midi = Math.round(69 + 12 * Math.log2(freq / 440));
  const note = NOTE_NAMES[((midi % 12) + 12) % 12];
  const octave = Math.floor(midi / 12) - 1;
  return `${note}${octave}`;
}

/** Convert filter Q factor to bandwidth in octaves. */
export function qToOctaves(q: number): number {
  const safeQ = Math.max(0.1, q);
  return 2 * Math.asinh(1 / (2 * safeQ)) / Math.LN2;
}

/** Compute the maximum positive EQ boost in dB across 20 Hz - 20 kHz. */
export function computePeakBoost(bands: EqBand[]): number {
  let maxBoost = 0;
  const steps = 160;
  for (let i = 0; i <= steps; i += 1) {
    const freq = normXToFreq(i / steps);
    const db = compositeResponseDb(bands, freq);
    if (db > maxBoost) maxBoost = db;
  }
  return maxBoost;
}
