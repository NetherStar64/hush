import { describe, expect, it } from "vitest";

import {
  bandResponseDb,
  computeAutoHeadroom,
  freqToNormX,
  normXToFreq,
} from "./eqMath";

describe("parametric EQ math", () => {
  it("round-trips log-frequency axis", () => {
    expect(freqToNormX(20)).toBeCloseTo(0, 6);
    expect(freqToNormX(20_000)).toBeCloseTo(1, 6);
    expect(normXToFreq(freqToNormX(1000))).toBeCloseTo(1000, 3);
  });

  it("evaluates peaking filter accurately at center and far frequencies", () => {
    const band = {
      freq: 1000,
      gain: 6.0,
      q: 2.0,
      filterType: "peak" as const,
      enabled: true,
    };
    expect(bandResponseDb(band, 1000)).toBeCloseTo(6.0, 2);
    expect(Math.abs(bandResponseDb(band, 40))).toBeLessThan(0.15);
  });

  it("evaluates low-shelf filter accurately", () => {
    const shelf = {
      freq: 105,
      gain: 5.5,
      q: 0.71,
      filterType: "low-shelf" as const,
      enabled: true,
    };
    expect(bandResponseDb(shelf, 25)).toBeGreaterThan(5.0);
    expect(Math.abs(bandResponseDb(shelf, 8000))).toBeLessThan(0.1);
  });

  it("computes auto headroom to prevent clipping on boosted bands", () => {
    const preamp = computeAutoHeadroom([
      { freq: 105, gain: 5.5, q: 0.71, filterType: "low-shelf", enabled: true },
    ]);
    expect(preamp).toBeLessThanOrEqual(-5.5);
    expect(preamp).toBeGreaterThan(-6.2);
  });
});
