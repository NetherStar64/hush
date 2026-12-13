import type { EqBand } from "./types";

export const EQ_MIN_FREQ = 20;
export const EQ_MAX_FREQ = 20_000;
const SAMPLE_RATE = 48_000;
const MIN_LOG = Math.log10(EQ_MIN_FREQ);
const LOG_SPAN = Math.log10(EQ_MAX_FREQ) - MIN_LOG;

/** Map frequency in Hz (20..20000) to normalized X in [0, 1] on a log scale. */
export function freqToNormX(freq: number): number {
  const clamped = Math.max(EQ_MIN_FREQ, Math.min(EQ_MAX_FREQ, freq));
  return (Math.log10(clamped) - MIN_LOG) / LOG_SPAN;
}

/** Map normalized X in [0, 1] back to frequency in Hz on a log scale. */
export function normXToFreq(x: number): number {
  const clamped = Math.max(0, Math.min(1, x));
  return Math.pow(10, MIN_LOG + clamped * LOG_SPAN);
}

/** Precomputed RBJ biquad polynomial coefficients for fast frequency sweeps. */
export interface PreparedBiquad {
  bSumSq: number;
  bCross: number;
  bProd16: number;
  aSumSq: number;
  aCross: number;
  aProd16: number;
}

/** Precompute RBJ biquad magnitude polynomial terms for a single EQ band. */
export function prepareBiquad(band: EqBand): PreparedBiquad | null {
  if (!band.enabled || Math.abs(band.gain) < 1e-4) return null;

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
    const twoSqrtAAlpha = 2 * Math.sqrt(A) * alpha;
    b0 = A * (A + 1 + (A - 1) * cosW0 + twoSqrtAAlpha);
    b1 = -2 * A * (A - 1 + (A + 1) * cosW0);
    b2 = A * (A + 1 + (A - 1) * cosW0 - twoSqrtAAlpha);
    a0 = A + 1 - (A - 1) * cosW0 + twoSqrtAAlpha;
    a1 = 2 * (A - 1 - (A + 1) * cosW0);
    a2 = A + 1 - (A - 1) * cosW0 - twoSqrtAAlpha;
  }

  const bn0 = b0 / a0;
  const bn1 = b1 / a0;
  const bn2 = b2 / a0;
  const an1 = a1 / a0;
  const an2 = a2 / a0;

  const bSum = bn0 + bn1 + bn2;
  const aSum = 1 + an1 + an2;

  return {
    bSumSq: bSum * bSum,
    bCross: 4 * (bn0 * bn1 + 4 * bn0 * bn2 + bn1 * bn2),
    bProd16: 16 * bn0 * bn2,
    aSumSq: aSum * aSum,
    aCross: 4 * (an1 + 4 * an2 + an1 * an2),
    aProd16: 16 * an2,
  };
}

/** Precompute all active bands once before sweeping frequencies. */
export function prepareBands(bands: EqBand[]): PreparedBiquad[] {
  const prepared: PreparedBiquad[] = [];
  for (let i = 0; i < bands.length; i += 1) {
    const b = prepareBiquad(bands[i]);
    if (b) prepared.push(b);
  }
  return prepared;
}

/** Compute `sin^2(pi * freq / SAMPLE_RATE)` once per evaluation frequency. */
export function freqToPhi2(evalFreq: number): number {
  const phi = Math.sin((Math.PI * evalFreq) / SAMPLE_RATE);
  return phi * phi;
}

/** Evaluate a prepared biquad's magnitude response (in dB) at `phi2`. */
export function evalPreparedBiquadDb(
  biquad: PreparedBiquad,
  phi2: number,
): number {
  const phi4 = phi2 * phi2;
  const num = biquad.bSumSq - biquad.bCross * phi2 + biquad.bProd16 * phi4;
  const den = biquad.aSumSq - biquad.aCross * phi2 + biquad.aProd16 * phi4;
  if (num <= 0 || den <= 0) return 0;
  return 10 * Math.log10(num / den);
}

/** Sum the dB response of prepared bands at `evalFreq` Hz. */
export function preparedCompositeResponseDb(
  prepared: readonly PreparedBiquad[],
  evalFreq: number,
): number {
  if (prepared.length === 0) return 0;
  const phi2 = freqToPhi2(evalFreq);
  let total = 0;
  for (let i = 0; i < prepared.length; i += 1) {
    total += evalPreparedBiquadDb(prepared[i], phi2);
  }
  return total;
}

/**
 * Evaluate the exact magnitude response (in dB) of a single RBJ biquad filter
 * at frequency `evalFreq` Hz (sample rate 48 kHz).
 */
export function bandResponseDb(band: EqBand, evalFreq: number): number {
  const prepared = prepareBiquad(band);
  if (!prepared) return 0;
  return evalPreparedBiquadDb(prepared, freqToPhi2(evalFreq));
}

/** Sum the dB response of all enabled bands at `evalFreq` Hz. */
export function compositeResponseDb(bands: EqBand[], evalFreq: number): number {
  const phi2 = freqToPhi2(evalFreq);
  let total = 0;
  for (let i = 0; i < bands.length; i += 1) {
    const prepared = prepareBiquad(bands[i]);
    if (prepared) total += evalPreparedBiquadDb(prepared, phi2);
  }
  return total;
}

/**
 * Compute recommended preamp attenuation (in dB, <= 0) so the highest positive
 * boost across the audible spectrum never clips 0 dBFS.
 */
export function computeAutoHeadroom(bands: EqBand[]): number {
  const maxBoost = computePeakBoost(bands);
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
  const prepared = prepareBands(bands);
  if (prepared.length === 0) return 0;
  let maxBoost = 0;
  const steps = 160;
  for (let i = 0; i <= steps; i += 1) {
    const freq = normXToFreq(i / steps);
    const db = preparedCompositeResponseDb(prepared, freq);
    if (db > maxBoost) maxBoost = db;
  }
  return maxBoost;
}
