import { create } from "zustand";

import type { Lyrics, LyricsProvider, LyricsSource } from "../lib/types";

const PROVIDER_KEY = "hush.lyrics.provider";

export type LyricsSyncKind = "word" | "line" | "plain" | "none";

export interface ResolvedLyricsInfo {
  trackId: string;
  source: LyricsSource;
  syncKind: LyricsSyncKind;
}

/** Order shown in the lyrics source dropdown menu. */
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
  auto: "Local → LyricsPlus → Server → LRCLIB",
  lyricsplus: "Word & syllable-synced",
  lrclib: "Community line-synced",
  server: "Music server embedded",
};

export const SOURCE_LABELS: Record<LyricsSource, string> = {
  local: "Local",
  lyricsplus: "LyricsPlus",
  lrclib: "LRCLIB",
  server: "Server",
  none: "None",
};

export const SYNC_KIND_LABELS: Record<LyricsSyncKind, string> = {
  word: "Word-synced",
  line: "Line-synced",
  plain: "Plain text",
  none: "No lyrics",
};

export function detectSyncKind(lyrics: Lyrics | null): LyricsSyncKind {
  if (!lyrics) return "none";
  if (lyrics.synced?.some((line) => line.syllables?.length)) return "word";
  if (lyrics.synced?.length) return "line";
  if (lyrics.plain?.trim()) return "plain";
  return "none";
}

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
  resolved: ResolvedLyricsInfo | null;
  setProvider: (provider: LyricsProvider) => void;
  setResolved: (info: ResolvedLyricsInfo | null) => void;
  cycleProvider: () => void;
}

export const useLyricsProvider = create<LyricsProviderStore>((set, get) => ({
  provider: initialProvider(),
  resolved: null,

  setProvider: (provider) => {
    try {
      localStorage.setItem(PROVIDER_KEY, provider);
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ provider });
  },

  setResolved: (info) => set({ resolved: info }),

  cycleProvider: () => {
    const current = get().provider;
    const index = LYRICS_PROVIDERS.indexOf(current);
    const next =
      LYRICS_PROVIDERS[(index + 1) % LYRICS_PROVIDERS.length] ?? "auto";
    get().setProvider(next);
  },
}));
