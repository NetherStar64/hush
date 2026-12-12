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
