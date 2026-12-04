import type { VolumeReadout } from "./types";

/**
 * Dynamic range of the perceptual volume curve in dB.
 * Must match `VOLUME_MIN_DB` in `src-tauri/src/player/engine.rs`.
 */
export const VOLUME_MIN_DB = -60;

/** Normal mouse-wheel step in dB (1.5 dB = 2.5% of the slider). */
export const VOLUME_WHEEL_STEP_DB = 1.5;

/** Fine adjustment step in dB when holding Shift (0.5 dB). */
export const VOLUME_FINE_STEP_DB = 0.5;

/** Keyboard shortcut step (Ctrl+Up/Down) in dB (3 dB = 5% of the slider). */
export const VOLUME_KEY_STEP_DB = 3.0;

/**
 * Convert a normalized slider position (`0..1`) to attenuation in decibels.
 * `1` maps to `0 dB` (unity gain), `0` maps to `-Infinity` (silence).
 */
export function volumeToDb(volume: number): number {
  if (!Number.isFinite(volume) || volume <= 0) return -Infinity;
  if (volume >= 1) return 0;
  return (volume - 1) * -VOLUME_MIN_DB;
}

/**
 * Convert attenuation in decibels (`-60..0`) back to a normalized slider
 * position (`0..1`). Values at or below `VOLUME_MIN_DB` map to `0`.
 */
export function dbToVolume(db: number): number {
  if (!Number.isFinite(db) || db <= VOLUME_MIN_DB) return 0;
  if (db >= 0) return 1;
  return Math.max(0, Math.min(1, 1 + db / -VOLUME_MIN_DB));
}

/**
 * Step a normalized volume by `deltaDb` decibels, snapping cleanly to the
 * step grid so repeated fine steps produce crisp values like `-18.5 dB`.
 */
export function stepVolumeByDb(volume: number, deltaDb: number): number {
  if (deltaDb === 0) return Math.max(0, Math.min(1, volume));
  const currentDb = volumeToDb(volume);

  if (!Number.isFinite(currentDb)) {
    if (deltaDb < 0) return 0;
    return dbToVolume(VOLUME_MIN_DB + deltaDb);
  }

  const rawNextDb = currentDb + deltaDb;
  if (rawNextDb <= VOLUME_MIN_DB) return 0;
  if (rawNextDb >= 0) return 1;

  // Snap to 0.1 dB precision to avoid floating-point drift like -18.5000000001
  const snapped = Math.round(rawNextDb * 10) / 10;
  return dbToVolume(snapped);
}

/**
 * Format a normalized volume (`0..1`) as either a percentage (`80%`) or
 * decibel attenuation (`-12.0 dB`, `0.0 dB`, `-∞ dB`).
 */
export function formatVolume(
  volume: number,
  readout: VolumeReadout = "percent",
): string {
  const clamped = Number.isFinite(volume) ? Math.max(0, Math.min(1, volume)) : 0;
  if (readout === "db") {
    if (clamped <= 0) return "-\u221e dB";
    const db = volumeToDb(clamped);
    // Avoid "-0.0 dB"
    const normalized = Math.abs(db) < 0.05 ? 0 : db;
    return `${normalized.toFixed(1)} dB`;
  }
  return `${Math.round(clamped * 100)}%`;
}
