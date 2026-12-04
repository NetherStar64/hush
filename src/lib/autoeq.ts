import type { EqBand, EqConfig, EqFilterType, EqProfile } from "./types";

export interface ParsedAutoEq {
  preamp: number;
  bands: EqBand[];
  warnings: string[];
}

function mapFilterType(raw: string): EqFilterType | null {
  const token = raw.trim().toUpperCase();
  if (token === "PK" || token === "PEQ") return "peak";
  if (token === "LS" || token === "LSC" || token === "LSQ") return "low-shelf";
  if (token === "HS" || token === "HSC" || token === "HSQ") return "high-shelf";
  return null;
}

/** Convert bandwidth in octaves to Q factor. */
function octavesToQ(octaves: number): number {
  if (!Number.isFinite(octaves) || octaves <= 0) return 1.41;
  const twoPow = Math.pow(2, octaves);
  return Math.sqrt(twoPow) / (twoPow - 1);
}

/**
 * Parse an AutoEQ / EqualizerAPO ParametricEQ `.txt` profile.
 * Supports standard Oratory1990, Crinacle, and AutoEQ exports:
 *
 * ```
 * Preamp: -6.2 dB
 * Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70
 * Filter 2: ON PK Fc 215 Hz Gain -2.4 dB Q 1.15
 * Filter 3: ON HSC Fc 10000 Hz Gain -1.8 dB Q 0.70
 * ```
 */
export function parseEqualizerApo(text: string): ParsedAutoEq {
  let preamp = 0;
  const bands: EqBand[] = [];
  const warnings: string[] = [];

  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.replace(/#.*$/, "").trim();
    if (!line) continue;

    const preampMatch = /^Preamp\s*:\s*([+-]?\d+(?:\.\d+)?)\s*(?:dB)?/i.exec(
      line,
    );
    if (preampMatch) {
      const value = Number.parseFloat(preampMatch[1]);
      if (Number.isFinite(value)) {
        preamp = Math.max(-24, Math.min(12, value));
      }
      continue;
    }

    const filterMatch =
      /^Filter(?:\s+\d+)?\s*:\s*(ON|OFF)\s+([A-Z]+)\s+Fc\s+(\d+(?:\.\d+)?)\s*(k?Hz)\s+Gain\s+([+-]?\d+(?:\.\d+)?)\s*dB(?:\s+(?:Q\s+(\d+(?:\.\d+)?)|BW\s+Oct\s+(\d+(?:\.\d+)?)))?/i.exec(
        line,
      );
    if (!filterMatch) continue;

    const enabled = filterMatch[1].toUpperCase() === "ON";
    const filterType = mapFilterType(filterMatch[2]);
    if (!filterType) {
      warnings.push(`Unsupported filter type "${filterMatch[2]}" skipped.`);
      continue;
    }

    let freq = Number.parseFloat(filterMatch[3]);
    if (filterMatch[4].toLowerCase() === "khz") {
      freq *= 1000;
    }
    const gain = Number.parseFloat(filterMatch[5]);
    const qRaw = filterMatch[6]
      ? Number.parseFloat(filterMatch[6])
      : filterMatch[7]
        ? octavesToQ(Number.parseFloat(filterMatch[7]))
        : filterType === "peak"
          ? 1.41
          : 0.71;

    if (!Number.isFinite(freq) || !Number.isFinite(gain) || !Number.isFinite(qRaw)) {
      continue;
    }

    bands.push({
      freq: Math.round(Math.max(20, Math.min(20_000, freq)) * 10) / 10,
      gain: Math.round(Math.max(-24, Math.min(12, gain)) * 100) / 100,
      q: Math.round(Math.max(0.1, Math.min(18, qRaw)) * 100) / 100,
      filterType,
      enabled,
    });
  }

  return { preamp, bands, warnings };
}

/** Export a hush `EqProfile` to standard EqualizerAPO / AutoEQ `.txt` syntax. */
export function exportEqualizerApo(profile: EqProfile): string {
  const lines: string[] = [
    `# ${profile.name} — exported from hush`,
    `Preamp: ${profile.preamp.toFixed(1)} dB`,
  ];
  profile.bands.forEach((band, index) => {
    const typeCode =
      band.filterType === "low-shelf"
        ? "LSC"
        : band.filterType === "high-shelf"
          ? "HSC"
          : "PK";
    const state = band.enabled ? "ON" : "OFF";
    lines.push(
      `Filter ${index + 1}: ${state} ${typeCode} Fc ${Math.round(band.freq)} Hz Gain ${band.gain.toFixed(1)} dB Q ${band.q.toFixed(2)}`,
    );
  });
  return lines.join("\n");
}

export const DEFAULT_FLAT_FREQS = [
  31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000,
];

export function makeFlatProfile(id = "flat", name = "Flat"): EqProfile {
  return {
    id,
    name,
    preamp: 0,
    bands: DEFAULT_FLAT_FREQS.map((freq) => ({
      freq,
      gain: 0,
      q: 1.41,
      filterType: "peak",
      enabled: true,
    })),
  };
}

export const STARTER_PRESETS: EqProfile[] = [
  {
    id: "preset-harman-bass",
    name: "Harman Bass Shelf",
    preamp: -4.0,
    bands: [
      { freq: 105, gain: 4.0, q: 0.71, filterType: "low-shelf", enabled: true },
      { freq: 250, gain: -1.0, q: 1.1, filterType: "peak", enabled: true },
      { freq: 3000, gain: 1.5, q: 1.4, filterType: "peak", enabled: true },
      { freq: 8000, gain: -1.0, q: 2.0, filterType: "peak", enabled: true },
      { freq: 12000, gain: 0.5, q: 0.71, filterType: "high-shelf", enabled: true },
    ],
  },
  {
    id: "preset-warm",
    name: "Warm & Relaxed",
    preamp: -2.5,
    bands: [
      { freq: 90, gain: 2.5, q: 0.71, filterType: "low-shelf", enabled: true },
      { freq: 220, gain: 1.2, q: 1.0, filterType: "peak", enabled: true },
      { freq: 3500, gain: -1.8, q: 1.5, filterType: "peak", enabled: true },
      { freq: 7000, gain: -2.2, q: 2.2, filterType: "peak", enabled: true },
      { freq: 12000, gain: -1.0, q: 0.71, filterType: "high-shelf", enabled: true },
    ],
  },
  {
    id: "preset-vocal",
    name: "Vocal Clarity",
    preamp: -2.5,
    bands: [
      { freq: 80, gain: -1.0, q: 0.71, filterType: "low-shelf", enabled: true },
      { freq: 300, gain: -1.2, q: 1.2, filterType: "peak", enabled: true },
      { freq: 2200, gain: 2.4, q: 1.3, filterType: "peak", enabled: true },
      { freq: 5000, gain: 1.5, q: 1.8, filterType: "peak", enabled: true },
      { freq: 11000, gain: 0.8, q: 0.71, filterType: "high-shelf", enabled: true },
    ],
  },
];

export function defaultEqConfig(): EqConfig {
  return {
    enabled: false,
    activeProfileId: "flat",
    profiles: [makeFlatProfile()],
    deviceProfiles: {},
  };
}

export function resolveActiveEqProfile(
  eq: EqConfig,
  audioDevice?: string | null,
): EqProfile {
  const key = audioDevice ?? "";
  const mappedId = eq.deviceProfiles[key];
  if (mappedId) {
    const mapped = eq.profiles.find((p) => p.id === mappedId);
    if (mapped) return mapped;
  }
  return (
    eq.profiles.find((p) => p.id === eq.activeProfileId) ??
    eq.profiles[0] ??
    makeFlatProfile()
  );
}
