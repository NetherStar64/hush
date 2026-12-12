import { SPECTRUM_DETAILED_BANDS } from "./spectrum";

export interface SpectrumSnapshot {
  bands: number[];
  detailed: number[];
  receivedAt: number;
}

/**
 * Smoothed, perceptually decomposed musical features updated at display
 * refresh rate (60+ Hz) from the 25 Hz Rust spectrum stream.
 *
 * All fields are normalized in `[0, 1]` except `flowTime` (monotonically
 * advancing phase that accelerates smoothly during high-energy passages).
 */
export interface AudioFeatures {
  /** Sub-bass & kick transient punch (45–110 Hz onset + body). */
  kick: number;
  /** Sharp beat impulse that spikes on kick hits and decays quickly. */
  kickImpulse: number;
  /** Sustained low-end warmth (110–300 Hz). */
  bass: number;
  /** Vocal & harmonic body (300 Hz–2.4 kHz). */
  mids: number;
  /** Crisp attack & upper harmonics (2.4–6.5 kHz). */
  presence: number;
  /** Air, cymbals & sparkle (6.5–16 kHz). */
  air: number;
  /** Overall loudness / dynamic swell across the spectrum. */
  energy: number;
  /** Spectral brightness (0 = dark/sub-heavy, 1 = bright/airy). */
  centroid: number;
  /** Monotonic time accumulator whose speed breathes with song energy. */
  flowTime: number;
  /** Smoothed 32-band logarithmic spectrum (`45 Hz – 16 kHz`). */
  spectrum: Float32Array;
}

function clamp01(value: number): number {
  return value <= 0 ? 0 : value >= 1 ? 1 : value;
}

function smoothStep(current: number, target: number, dt: number, attack: number, release: number): number {
  const rate = target > current ? attack : release;
  return current + (target - current) * (1 - Math.exp(-dt * rate));
}

function rangeAvg(arr: ArrayLike<number>, start: number, end: number): number {
  const lo = Math.max(0, start);
  const hi = Math.min(arr.length, end);
  if (hi <= lo) return 0;
  let sum = 0;
  for (let i = lo; i < hi; i += 1) {
    sum += arr[i] ?? 0;
  }
  return sum / (hi - lo);
}

/**
 * Stateful, allocation-free musical feature extractor for real-time visualizers.
 */
export class AudioFeatureTracker {
  readonly features: AudioFeatures = {
    kick: 0,
    kickImpulse: 0,
    bass: 0,
    mids: 0,
    presence: 0,
    air: 0,
    energy: 0,
    centroid: 0.35,
    flowTime: 0,
    spectrum: new Float32Array(SPECTRUM_DETAILED_BANDS),
  };

  private kickFloor = 0;
  private prevSubPower = 0;
  private energyFloor = 0;
  private raw32 = new Float32Array(SPECTRUM_DETAILED_BANDS);
  private stage1 = new Float32Array(SPECTRUM_DETAILED_BANDS);

  /** Reset transient state (e.g. on mount or context restore). */
  reset(): void {
    this.features.kick = 0;
    this.features.kickImpulse = 0;
    this.features.bass = 0;
    this.features.mids = 0;
    this.features.presence = 0;
    this.features.air = 0;
    this.features.energy = 0;
    this.features.centroid = 0.35;
    this.features.spectrum.fill(0);
    this.stage1.fill(0);
    this.kickFloor = 0;
    this.prevSubPower = 0;
    this.energyFloor = 0;
  }

  /**
   * Advance the smoothed musical features by `dt` seconds.
   *
   * When `playing` is false or the spectrum frame is stale (> 500ms old),
   * all reactive envelopes decay gracefully to zero while `flowTime` coasts
   * gently so visuals never freeze abruptly.
   */
  update(
    frame: SpectrumSnapshot,
    nowMs: number,
    dtSec: number,
    playing: boolean,
    speedMultiplier = 1,
    viscosity = 0.35,
  ): AudioFeatures {
    const dt = Math.min(0.1, Math.max(0.001, dtSec));
    const fresh = playing && nowMs - frame.receivedAt < 500;

    let rawKick = 0;
    let rawBass = 0;
    let rawMids = 0;
    let rawPresence = 0;
    let rawAir = 0;

    if (fresh) {
      const detailed = frame.detailed;
      let hasDetailed = false;
      if (detailed && detailed.length >= SPECTRUM_DETAILED_BANDS) {
        for (let i = 0; i < SPECTRUM_DETAILED_BANDS; i += 1) {
          const v = clamp01(detailed[i] ?? 0);
          this.raw32[i] = v;
          if (v > 0.001) hasDetailed = true;
        }
      }

      if (hasDetailed) {
        // 32 log-spaced bands from 45 Hz to 16 kHz:
        // 0..3   ≈ 45–95 Hz (true sub / kick drum fundamental)
        // 3..8   ≈ 95–260 Hz (bass guitar & 808 body)
        // 8..18  ≈ 260–2200 Hz (vocals & mids)
        // 18..25 ≈ 2200–6500 Hz (presence & attack)
        // 25..32 ≈ 6500–16000 Hz (air & shimmer)
        rawKick = clamp01((rangeAvg(this.raw32, 0, 3) - 0.1) / 0.65);
        rawBass = clamp01((rangeAvg(this.raw32, 3, 8) - 0.08) / 0.65);
        rawMids = clamp01((rangeAvg(this.raw32, 8, 18) - 0.07) / 0.62);
        rawPresence = clamp01((rangeAvg(this.raw32, 18, 25) - 0.05) / 0.6);
        rawAir = clamp01((rangeAvg(this.raw32, 25, 32) - 0.04) / 0.58);
      } else {
        // Fallback: synthesize 32 smooth bands from the 5-band summary.
        const b = frame.bands;
        const b0 = clamp01(b[0] ?? 0);
        const b1 = clamp01(b[1] ?? 0);
        const b2 = clamp01(b[2] ?? 0);
        const b3 = clamp01(b[3] ?? 0);
        const b4 = clamp01(b[4] ?? 0);
        const anchors = [b0, b1, b2, b3, b4];
        for (let i = 0; i < SPECTRUM_DETAILED_BANDS; i += 1) {
          const pos = (i / (SPECTRUM_DETAILED_BANDS - 1)) * 4;
          const idx = Math.min(3, Math.floor(pos));
          const frac = pos - idx;
          this.raw32[i] = anchors[idx] * (1 - frac) + anchors[idx + 1] * frac;
        }
        rawKick = clamp01((b0 - 0.1) / 0.58);
        rawBass = clamp01((b0 * 0.65 + b1 * 0.35 - 0.08) / 0.6);
        rawMids = clamp01((b1 * 0.55 + b2 * 0.45 - 0.06) / 0.6);
        rawPresence = clamp01((b2 * 0.35 + b3 * 0.65 - 0.05) / 0.6);
        rawAir = clamp01((b4 - 0.04) / 0.58);
      }
    } else {
      this.raw32.fill(0);
    }

    // Expand sub-bass dynamic range (squared power) so kick drums and 808 hits
    // stand out sharply above sustained low-end rumble instead of staying smeared.
    const subPower = rawKick * rawKick;
    this.kickFloor += (subPower - this.kickFloor) * (1 - Math.exp(-dt * 2.2));
    const flux = Math.max(0, subPower - this.prevSubPower);
    this.prevSubPower = subPower;

    const excess = clamp01((subPower - this.kickFloor * 0.85) * 3.4);
    const punch = clamp01(excess + flux * 4.5);
    const kickTarget = clamp01(subPower * 0.35 + punch * 0.95);

    // Fast attack so kicks land cleanly without raw FFT jitter; crisp release.
    this.features.kick = smoothStep(this.features.kick, kickTarget, dt, 55, 9.5);
    this.features.kickImpulse = smoothStep(
      this.features.kickImpulse,
      punch,
      dt,
      68,
      11.5,
    );
    this.features.bass = smoothStep(this.features.bass, rawBass * rawBass, dt, 24, 6.5);
    this.features.mids = smoothStep(this.features.mids, rawMids, dt, 20, 5.5);
    this.features.presence = smoothStep(
      this.features.presence,
      rawPresence,
      dt,
      24,
      6.5,
    );
    this.features.air = smoothStep(this.features.air, rawAir, dt, 28, 7.5);

    const rawEnergy = clamp01(
      rawKick * 0.28 +
        rawBass * 0.24 +
        rawMids * 0.26 +
        rawPresence * 0.14 +
        rawAir * 0.08,
    );
    this.energyFloor += (rawEnergy - this.energyFloor) * (1 - Math.exp(-dt * 1.4));
    const dynamicLift = clamp01((rawEnergy - this.energyFloor) * 1.6);
    this.features.energy = smoothStep(
      this.features.energy,
      clamp01(rawEnergy * 0.8 + dynamicLift * 0.35),
      dt,
      14,
      3.8,
    );

    // Weighted spectral centroid in [0, 1].
    const clampedVisc = clamp01(viscosity);
    // Low viscosity (0) => snappy light water; high viscosity (1) => thick silky oil.
    const s1Atk = 58 - clampedVisc * 40;
    const s1Rel = 20 - clampedVisc * 14;
    const s2Atk = 42 - clampedVisc * 30;
    const s2Rel = 18 - clampedVisc * 13;

    let weightedSum = 0;
    let totalWeight = 0;
    for (let i = 0; i < SPECTRUM_DETAILED_BANDS; i += 1) {
      const target = this.raw32[i];
      // Two-stage cascade smooths velocity kinks between discrete 40ms FFT
      // packets while honoring user-tuned viscosity.
      this.stage1[i] = smoothStep(this.stage1[i], target, dt, s1Atk, s1Rel);
      this.features.spectrum[i] = smoothStep(
        this.features.spectrum[i],
        this.stage1[i],
        dt,
        s2Atk,
        s2Rel,
      );
      const val = this.features.spectrum[i];
      weightedSum += val * (i / (SPECTRUM_DETAILED_BANDS - 1));
      totalWeight += val;
    }
    const targetCentroid = totalWeight > 0.02 ? weightedSum / totalWeight : 0.35;
    this.features.centroid = smoothStep(
      this.features.centroid,
      clamp01(targetCentroid),
      dt,
      6,
      3,
    );

    // Advance ambient flow phase at a calm, steady pace so the liquid never
    // churns frantically — beat energy drives physical thump/heave instead.
    const clampedSpeed = Math.min(3, Math.max(0.25, speedMultiplier));
    const gentleRate = playing ? 0.34 + this.features.energy * 0.24 : 0.12;
    this.features.flowTime += dt * clampedSpeed * gentleRate;

    return this.features;
  }
}
