import { create } from "zustand";

import type { LyricsProvider } from "../lib/types";

const PROVIDER_KEY = "hush.lyrics.provider";

/** Cycle order used by the fullscreen provider button. */
export const LYRICS_PROVIDERS: LyricsProvider[] = [
  "auto",
  "lyricsplus",
  "lrclib",
  "server",
];

export const PROVIDER_LABELS: Record<LyricsProvider, string> = {
  auto: "Auto",
  lyricsplus: "LyricsPlus",
  lrclib: "LRCLIB",
  server: "Server",
};

export const PROVIDER_HINTS: Record<LyricsProvider, string> = {
  auto: "LyricsPlus → Server → LRCLIB",
  lyricsplus: "Only LyricsPlus lyrics",
  lrclib: "Only LRCLIB lyrics",
  server: "Only music-server lyrics",
};

function isProvider(value: string | null): value is LyricsProvider {
  return (
    value === "auto" ||
    value === "lyricsplus" ||
    value === "lrclib" ||
    value === "server"
  );
}

function initialProvider(): LyricsProvider {
  try {
    const saved = localStorage.getItem(PROVIDER_KEY);
    return isProvider(saved) ? saved : "auto";
  } catch {
    return "auto";
  }
}

interface LyricsProviderStore {
  provider: LyricsProvider;
  setProvider: (provider: LyricsProvider) => void;
  cycleProvider: () => void;
}

export const useLyricsProvider = create<LyricsProviderStore>((set, get) => ({
  provider: initialProvider(),

  setProvider: (provider) => {
    try {
      localStorage.setItem(PROVIDER_KEY, provider);
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ provider });
  },

  cycleProvider: () => {
    const current = get().provider;
    const index = LYRICS_PROVIDERS.indexOf(current);
    const next =
      LYRICS_PROVIDERS[(index + 1) % LYRICS_PROVIDERS.length] ?? "auto";
    get().setProvider(next);
  },
}));
