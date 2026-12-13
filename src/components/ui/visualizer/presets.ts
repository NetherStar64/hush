export type VisualizerPresetId = "liquid" | "ribbons" | "halo" | "horizon";

export interface VisualizerPreset {
  id: VisualizerPresetId;
  label: string;
  description: string;
  shortcut: string;
}

export const VISUALIZER_PRESETS: VisualizerPreset[] = [
  {
    id: "liquid",
    label: "Liquid",
    description: "Domain-warped fluid silk with kick ripples and iridescent caustics",
    shortcut: "1",
  },
  {
    id: "ribbons",
    label: "Ribbons",
    description: "Layered translucent spectral silk waves with drifting light motes",
    shortcut: "2",
  },
  {
    id: "halo",
    label: "Halo",
    description: "Harmonic plasma corona framing the center of the viewport",
    shortcut: "3",
  },
  {
    id: "horizon",
    label: "Horizon",
    description: "Luminous mirrored frequency ridge over a wet-glass reflection",
    shortcut: "4",
  },
];

export const VISUALIZER_PRESET_KEY = "hush.fullscreen.visualizerPreset";
export const VISUALIZER_TUNING_KEY = "hush.fullscreen.visualizerTuning";

export interface VisualizerTuning {
  /** 0 = light lively water, 1 = thick slow velvet/oil. */
  viscosity: number;
  /** Audio-reactive wave/motion intensity (0.3 .. 1.6). */
  reactivity: number;
  /** Sustained-bass cymatic standing-wave strength (0 .. 1.5). */
  cymatics: number;
  /** Surface specular & Fresnel rim sheen (0.2 .. 1.6). */
  gloss: number;
}

export const DEFAULT_VISUALIZER_TUNING: VisualizerTuning = {
  viscosity: 0.35,
  reactivity: 1.0,
  cymatics: 1.0,
  gloss: 1.0,
};

function clamp(v: number, min: number, max: number): number {
  return Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : min;
}

export function sanitizeVisualizerTuning(
  raw?: Partial<VisualizerTuning> | null,
): VisualizerTuning {
  return {
    viscosity: clamp(
      raw?.viscosity ?? DEFAULT_VISUALIZER_TUNING.viscosity,
      0,
      1,
    ),
    reactivity: clamp(
      raw?.reactivity ?? DEFAULT_VISUALIZER_TUNING.reactivity,
      0.3,
      1.6,
    ),
    cymatics: clamp(
      raw?.cymatics ?? DEFAULT_VISUALIZER_TUNING.cymatics,
      0,
      1.5,
    ),
    gloss: clamp(raw?.gloss ?? DEFAULT_VISUALIZER_TUNING.gloss, 0.2, 1.6),
  };
}

export function loadVisualizerTuning(): VisualizerTuning {
  try {
    const stored = localStorage.getItem(VISUALIZER_TUNING_KEY);
    if (!stored) return { ...DEFAULT_VISUALIZER_TUNING };
    const parsed = JSON.parse(stored) as Partial<VisualizerTuning>;
    return sanitizeVisualizerTuning(parsed);
  } catch {
    return { ...DEFAULT_VISUALIZER_TUNING };
  }
}

export function saveVisualizerTuning(tuning: VisualizerTuning): void {
  try {
    localStorage.setItem(
      VISUALIZER_TUNING_KEY,
      JSON.stringify(sanitizeVisualizerTuning(tuning)),
    );
  } catch {
    // Storage can be unavailable in private/locked-down contexts.
  }
}

export function isVisualizerPresetId(value: string | null): value is VisualizerPresetId {
  return (
    value === "liquid" ||
    value === "ribbons" ||
    value === "halo" ||
    value === "horizon"
  );
}

export function loadVisualizerPreset(): VisualizerPresetId {
  try {
    const stored = localStorage.getItem(VISUALIZER_PRESET_KEY);
    if (isVisualizerPresetId(stored)) return stored;
  } catch {
    // Storage can be unavailable in private/locked-down contexts.
  }
  return "liquid";
}

export function saveVisualizerPreset(preset: VisualizerPresetId): void {
  try {
    localStorage.setItem(VISUALIZER_PRESET_KEY, preset);
  } catch {
    // Storage can be unavailable in private/locked-down contexts.
  }
}
