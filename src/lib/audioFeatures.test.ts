import { describe, expect, it } from "vitest";

import { AudioFeatureTracker } from "./audioFeatures";
import { SPECTRUM_BANDS, SPECTRUM_DETAILED_BANDS } from "./spectrum";

function makeFrame(
  detailed: number[],
  receivedAt = 1000,
  bands: number[] = new Array(SPECTRUM_BANDS).fill(0),
) {
  return { bands, detailed, receivedAt };
}

describe("AudioFeatureTracker", () => {
  it("separates sub-bass kicks from high-frequency air", () => {
    const tracker = new AudioFeatureTracker();
    const subOnly = new Array(SPECTRUM_DETAILED_BANDS).fill(0);
    subOnly[0] = 0.85;
    subOnly[1] = 0.8;
    subOnly[2] = 0.7;

    let f = tracker.update(makeFrame(subOnly, 1000), 1016, 0.016, true);
    for (let i = 0; i < 12; i += 1) {
      f = tracker.update(makeFrame(subOnly, 1000 + i * 16), 1016 + i * 16, 0.016, true);
    }

    expect(f.kick).toBeGreaterThan(0.5);
    expect(f.kickImpulse).toBeGreaterThan(0.2);
    expect(f.air).toBeLessThan(0.05);
    expect(f.centroid).toBeLessThan(0.25);

    const airOnly = new Array(SPECTRUM_DETAILED_BANDS).fill(0);
    for (let i = 26; i < 32; i += 1) airOnly[i] = 0.8;

    const airTracker = new AudioFeatureTracker();
    let af = airTracker.update(makeFrame(airOnly, 1000), 1016, 0.016, true);
    for (let i = 0; i < 12; i += 1) {
      af = airTracker.update(makeFrame(airOnly, 1000 + i * 16), 1016 + i * 16, 0.016, true);
    }

    expect(af.air).toBeGreaterThan(0.5);
    expect(af.kick).toBeLessThan(0.05);
    expect(af.centroid).toBeGreaterThan(0.55);
  });

  it("decays smoothly to zero when paused or frame is stale", () => {
    const tracker = new AudioFeatureTracker();
    const loud = new Array(SPECTRUM_DETAILED_BANDS).fill(0.75);
    for (let i = 0; i < 10; i += 1) {
      tracker.update(makeFrame(loud, 1000), 1000 + i * 16, 0.016, true);
    }
    expect(tracker.features.energy).toBeGreaterThan(0.4);

    // Pause for ~1.5 seconds of frames
    const flowBefore = tracker.features.flowTime;
    for (let i = 0; i < 90; i += 1) {
      tracker.update(makeFrame(loud, 1000), 2000 + i * 16, 0.016, false);
    }

    expect(tracker.features.kick).toBeLessThan(0.02);
    expect(tracker.features.energy).toBeLessThan(0.02);
    // Still drifts gently when paused rather than freezing
    expect(tracker.features.flowTime).toBeGreaterThan(flowBefore);
  });

  it("falls back to 5-band data when detailed spectrum is empty", () => {
    const tracker = new AudioFeatureTracker();
    const emptyDetailed = new Array(SPECTRUM_DETAILED_BANDS).fill(0);
    const fiveBands = [0.8, 0.5, 0.4, 0.2, 0.1];

    let f = tracker.update(makeFrame(emptyDetailed, 1000, fiveBands), 1016, 0.016, true);
    for (let i = 0; i < 8; i += 1) {
      f = tracker.update(
        makeFrame(emptyDetailed, 1000 + i * 16, fiveBands),
        1016 + i * 16,
        0.016,
        true,
      );
    }

    expect(f.kick).toBeGreaterThan(0.4);
    expect(f.mids).toBeGreaterThan(0.2);
    expect(f.spectrum[0]).toBeGreaterThan(0.4);
  });
});
