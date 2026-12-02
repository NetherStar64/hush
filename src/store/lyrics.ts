import { create } from "zustand";

import type {
  AlignModelId,
  AlignSyncMode,
  Lyrics,
  LyricsProvider,
  LyricsSource,
} from "../lib/types";

const PROVIDER_KEY = "hush.lyrics.provider";
const AUTO_ALIGN_KEY = "hush.lyrics.autoAlign";
const ALIGN_MODEL_KEY = "hush.lyrics.alignModel";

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
  "local",
  "lyricsplus",
  "lrclib",
  "server",
];

export const PROVIDER_LABELS: Record<LyricsProvider, string> = {
  auto: "Auto",
  local: "Local",
  lyricsplus: "LyricsPlus",
  lrclib: "LRCLIB",
  server: "Server",
};

export const PROVIDER_HINTS: Record<LyricsProvider, string> = {
  auto: "Local → LyricsPlus → Server → LRCLIB",
  local: "Saved local override (LRC/TTML)",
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
    value === "local" ||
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

const VALID_ALIGN_MODELS: readonly AlignModelId[] = [
  "wav2vec2-base",
  "wav2vec2-large-lv60",
  "wav2vec2-base-fp32",
  "mms-300m-fa",
  "whisper-base",
  "whisper-small",
];

const ALIGN_VOCAL_SEP_KEY = "hush.lyrics.alignVocalSep";
const ALIGN_SYNC_MODE_KEY = "hush.lyrics.alignSyncMode";
const STRIP_TIMING_KEY = "hush.lyrics.stripTiming";

function initialAlignModel(): AlignModelId {
  try {
    const saved = localStorage.getItem(ALIGN_MODEL_KEY) as AlignModelId | null;
    if (saved && VALID_ALIGN_MODELS.includes(saved)) {
      return saved;
    }
    return "wav2vec2-large-lv60";
  } catch {
    return "wav2vec2-large-lv60";
  }
}

function initialAlignVocalSep(): boolean {
  try {
    const saved = localStorage.getItem(ALIGN_VOCAL_SEP_KEY);
    return saved === null ? true : saved === "1";
  } catch {
    return true;
  }
}

function initialAlignSyncMode(): AlignSyncMode {
  try {
    const saved = localStorage.getItem(ALIGN_SYNC_MODE_KEY);
    if (saved === "words" || saved === "syllables") return saved;
    return "lines";
  } catch {
    return "lines";
  }
}

function initialStripTiming(): boolean {
  try {
    return localStorage.getItem(STRIP_TIMING_KEY) === "1";
  } catch {
    return false;
  }
}

interface LyricsProviderStore {
  provider: LyricsProvider;
  resolved: ResolvedLyricsInfo | null;
  autoAlignUnsynced: boolean;
  alignModelId: AlignModelId;
  alignVocalSeparation: boolean;
  alignSyncMode: AlignSyncMode;
  stripLyricsTiming: boolean;
  aligningTrackId: string | null;
  alignStatusText: string | null;
  alignProgressPct: number | null;
  setProvider: (provider: LyricsProvider) => void;
  setResolved: (info: ResolvedLyricsInfo | null) => void;
  setAutoAlignUnsynced: (enabled: boolean) => void;
  setAlignModelId: (modelId: AlignModelId) => void;
  setAlignVocalSeparation: (enabled: boolean) => void;
  setAlignSyncMode: (mode: AlignSyncMode) => void;
  setStripLyricsTiming: (enabled: boolean) => void;
  setAligning: (
    trackId: string | null,
    statusText?: string | null,
    progressPct?: number | null,
  ) => void;
  cycleProvider: () => void;
}

export const useLyricsProvider = create<LyricsProviderStore>((set, get) => ({
  provider: initialProvider(),
  resolved: null,
  autoAlignUnsynced: initialAutoAlign(),
  alignModelId: initialAlignModel(),
  alignVocalSeparation: initialAlignVocalSep(),
  alignSyncMode: initialAlignSyncMode(),
  stripLyricsTiming: initialStripTiming(),
  aligningTrackId: null,
  alignStatusText: null,
  alignProgressPct: null,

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

  setAlignModelId: (alignModelId) => {
    try {
      localStorage.setItem(ALIGN_MODEL_KEY, alignModelId);
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ alignModelId });
  },

  setAlignVocalSeparation: (alignVocalSeparation) => {
    try {
      localStorage.setItem(ALIGN_VOCAL_SEP_KEY, alignVocalSeparation ? "1" : "0");
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ alignVocalSeparation });
  },

  setAlignSyncMode: (alignSyncMode) => {
    try {
      localStorage.setItem(ALIGN_SYNC_MODE_KEY, alignSyncMode);
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ alignSyncMode });
  },

  setStripLyricsTiming: (stripLyricsTiming) => {
    try {
      localStorage.setItem(STRIP_TIMING_KEY, stripLyricsTiming ? "1" : "0");
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
    set({ stripLyricsTiming });
  },

  setAligning: (trackId, statusText = null, progressPct = null) =>
    set({
      aligningTrackId: trackId,
      alignStatusText: statusText,
      alignProgressPct: progressPct,
    }),

  cycleProvider: () => {
    const current = get().provider;
    const index = LYRICS_PROVIDERS.indexOf(current);
    const next =
      LYRICS_PROVIDERS[(index + 1) % LYRICS_PROVIDERS.length] ?? "auto";
    get().setProvider(next);
  },
}));
