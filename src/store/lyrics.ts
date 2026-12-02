import { create } from "zustand";

import type { Lyrics, LyricsProvider, LyricsSource } from "../lib/types";

const PROVIDER_KEY = "hush.lyrics.provider";
const AUTO_ALIGN_KEY = "hush.lyrics.autoAlign";

export type LyricsSyncKind = "word" | "line" | "plain" | "none";

export interface ResolvedLyricsInfo {
  trackId: string;
  source: LyricsSource;
  syncKind: LyricsSyncKind;
  mlSynced?: boolean;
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

function initialAutoAlign(): boolean {
  try {
    return localStorage.getItem(AUTO_ALIGN_KEY) === "1";
  } catch {
    return false;
  }
}

interface LyricsProviderStore {
  provider: LyricsProvider;
  resolved: ResolvedLyricsInfo | null;
  autoAlignUnsynced: boolean;
  aligningTrackId: string | null;
  alignStatusText: string | null;
  setProvider: (provider: LyricsProvider) => void;
  setResolved: (info: ResolvedLyricsInfo | null) => void;
  setAutoAlignUnsynced: (enabled: boolean) => void;
  setAligning: (trackId: string | null, statusText?: string | null) => void;
  cycleProvider: () => void;
}

export const useLyricsProvider = create<LyricsProviderStore>((set, get) => ({
  provider: initialProvider(),
  resolved: null,
  autoAlignUnsynced: initialAutoAlign(),
  aligningTrackId: null,
  alignStatusText: null,

  setProvider: (provider) => {
    try {
      localStorage.setItem(PROVIDER_KEY, provider);
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ provider });
  },

  setResolved: (info) => set({ resolved: info }),

  setAutoAlignUnsynced: (enabled) => {
    try {
      localStorage.setItem(AUTO_ALIGN_KEY, enabled ? "1" : "0");
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ autoAlignUnsynced: enabled });
  },

  setAligning: (trackId, statusText = null) =>
    set({ aligningTrackId: trackId, alignStatusText: statusText }),

  cycleProvider: () => {
    const current = get().provider;
    const index = LYRICS_PROVIDERS.indexOf(current);
    const next =
      LYRICS_PROVIDERS[(index + 1) % LYRICS_PROVIDERS.length] ?? "auto";
    get().setProvider(next);
  },
}));
