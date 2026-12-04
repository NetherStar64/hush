import { describe, expect, it } from "vitest";

import {
  VOLUME_FINE_STEP_DB,
  dbToVolume,
  formatVolume,
  stepVolumeByDb,
  volumeToDb,
} from "./volume";

describe("logarithmic volume math", () => {
  it("maps endpoints and midpoint to dB", () => {
    expect(volumeToDb(0)).toBe(-Infinity);
    expect(volumeToDb(1)).toBe(0);
    expect(volumeToDb(0.5)).toBeCloseTo(-30, 5);
    expect(volumeToDb(0.8)).toBeCloseTo(-12, 5);
  });

  it("round-trips dB to normalized volume", () => {
    expect(dbToVolume(-Infinity)).toBe(0);
    expect(dbToVolume(-60)).toBe(0);
    expect(dbToVolume(0)).toBe(1);
    expect(dbToVolume(-18.5)).toBeCloseTo(1 - 18.5 / 60, 6);
    expect(volumeToDb(dbToVolume(-18.5))).toBeCloseTo(-18.5, 5);
  });

  it("steps cleanly by 0.5 dB for fine adjustment", () => {
    const start = dbToVolume(-18.0);
    const down = stepVolumeByDb(start, -VOLUME_FINE_STEP_DB);
    expect(volumeToDb(down)).toBeCloseTo(-18.5, 5);

    const up = stepVolumeByDb(down, VOLUME_FINE_STEP_DB);
    expect(volumeToDb(up)).toBeCloseTo(-18.0, 5);

    // Stepping up from silence enters at -59.5 dB
    const fromZero = stepVolumeByDb(0, VOLUME_FINE_STEP_DB);
    expect(volumeToDb(fromZero)).toBeCloseTo(-59.5, 5);

    // Stepping down past -60 dB hits exact silence
    const toZero = stepVolumeByDb(fromZero, -VOLUME_FINE_STEP_DB);
    expect(toZero).toBe(0);
  });

  it("formats percentage and dB readouts", () => {
    expect(formatVolume(0.8, "percent")).toBe("80%");
    expect(formatVolume(0.8, "db")).toBe("-12.0 dB");
    expect(formatVolume(dbToVolume(-18.5), "db")).toBe("-18.5 dB");
    expect(formatVolume(1, "db")).toBe("0.0 dB");
    expect(formatVolume(0, "db")).toBe("-\u221e dB");
  });
});
