import { describe, expect, it } from "vitest";

import {
  exportEqualizerApo,
  parseEqualizerApo,
  resolveActiveEqProfile,
} from "./autoeq";
import type { EqConfig } from "./types";

describe("AutoEQ / EqualizerAPO parser", () => {
  it("parses standard Oratory1990 / AutoEQ ParametricEQ text", () => {
    const sample = `
      # Sennheiser HD 600 (Oratory1990 Harman)
      Preamp: -6.2 dB
      Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70
      Filter 2: ON PK Fc 215 Hz Gain -2.4 dB Q 1.15
      Filter 3: ON PK Fc 3.2 kHz Gain -1.6 dB Q 2.40
      Filter 4: OFF PK Fc 500 Hz Gain 1.0 dB Q 1.00
      Filter 5: ON HSC Fc 10000 Hz Gain -1.8 dB Q 0.71
    `;

    const parsed = parseEqualizerApo(sample);
    expect(parsed.preamp).toBeCloseTo(-6.2, 5);
    expect(parsed.warnings).toHaveLength(0);
    expect(parsed.bands).toHaveLength(5);

    expect(parsed.bands[0]).toEqual({
      freq: 105,
      gain: 5.5,
      q: 0.7,
      filterType: "low-shelf",
      enabled: true,
    });
    expect(parsed.bands[2].freq).toBe(3200);
    expect(parsed.bands[3].enabled).toBe(false);
    expect(parsed.bands[4].filterType).toBe("high-shelf");
  });

  it("exports and round-trips EqualizerAPO text", () => {
    const exported = exportEqualizerApo({
      id: "test",
      name: "HD 600",
      preamp: -5.5,
      bands: [
        { freq: 105, gain: 5.5, q: 0.7, filterType: "low-shelf", enabled: true },
        { freq: 1000, gain: -2.0, q: 1.41, filterType: "peak", enabled: true },
      ],
    });
    const reparsed = parseEqualizerApo(exported);
    expect(reparsed.preamp).toBeCloseTo(-5.5, 4);
    expect(reparsed.bands).toHaveLength(2);
    expect(reparsed.bands[0].filterType).toBe("low-shelf");
    expect(reparsed.bands[1].gain).toBeCloseTo(-2.0, 4);
  });

  it("resolves per-device profile mappings with fallback", () => {
    const config: EqConfig = {
      enabled: true,
      activeProfileId: "flat",
      profiles: [
        { id: "flat", name: "Flat", preamp: 0, bands: [] },
        { id: "iem", name: "Moondrop Blessing 3", preamp: -3, bands: [] },
      ],
      deviceProfiles: {
        "usb-dac": "iem",
      },
    };

    expect(resolveActiveEqProfile(config, "usb-dac").id).toBe("iem");
    expect(resolveActiveEqProfile(config, "speakers").id).toBe("flat");
    expect(resolveActiveEqProfile(config, null).id).toBe("flat");
  });
});
