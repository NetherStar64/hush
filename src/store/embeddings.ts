import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { create } from "zustand";

import { api } from "../lib/ipc";
import type {
  EmbedBatchScope,
  EmbeddingBatchProgress,
  EmbeddingModelProgress,
  EmbeddingStatus,
} from "../lib/types";

const ENABLED_KEY = "hush:mlEmbeddingsEnabled";
const AUTO_EMBED_KEY = "hush:autoEmbedPlaying";

function readBool(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key);
    if (raw === "true") return true;
    if (raw === "false") return false;
  } catch {
    // Ignore storage errors in restricted contexts.
  }
  return fallback;
}

function writeBool(key: string, value: boolean): void {
  try {
    localStorage.setItem(key, value ? "true" : "false");
  } catch {
    // Ignore storage errors.
  }
}

interface EmbeddingsStore {
  /** Beta opt-in (default OFF). */
  mlEmbeddingsEnabled: boolean;
  /** Silently embed the currently playing song after 15s when enabled. */
  autoEmbedPlaying: boolean;
  status: EmbeddingStatus | null;
  downloading: boolean;
  modelProgress: EmbeddingModelProgress | null;
  batchProgress: EmbeddingBatchProgress | null;

  setMlEmbeddingsEnabled: (enabled: boolean) => void;
  setAutoEmbedPlaying: (enabled: boolean) => void;
  refreshStatus: () => Promise<void>;
  downloadModel: () => Promise<void>;
  deleteModel: () => Promise<void>;
  clearEmbeddings: () => Promise<void>;
  embedBatchTracks: (
    scope: EmbedBatchScope,
    limit?: number,
    offlineOnly?: boolean,
  ) => Promise<number>;
  cancelBatch: () => Promise<void>;
  subscribeEvents: () => Promise<UnlistenFn>;
}

export const useEmbeddings = create<EmbeddingsStore>((set, get) => ({
  mlEmbeddingsEnabled: readBool(ENABLED_KEY, false),
  autoEmbedPlaying: readBool(AUTO_EMBED_KEY, true),
  status: null,
  downloading: false,
  modelProgress: null,
  batchProgress: null,

  setMlEmbeddingsEnabled: (enabled) => {
    writeBool(ENABLED_KEY, enabled);
    set({ mlEmbeddingsEnabled: enabled });
    if (enabled) {
      void get().refreshStatus();
    }
  },

  setAutoEmbedPlaying: (enabled) => {
    writeBool(AUTO_EMBED_KEY, enabled);
    set({ autoEmbedPlaying: enabled });
  },

  refreshStatus: async () => {
    try {
      const status = await api.embeddingStatus();
      set({ status });
    } catch {
      // Backend not ready.
    }
  },

  downloadModel: async () => {
    if (get().downloading) return;
    set({ downloading: true, modelProgress: null });
    try {
      const status = await api.downloadEmbeddingModel();
      set({ status, downloading: false, modelProgress: null });
    } catch (err) {
      set({ downloading: false, modelProgress: null });
      throw err;
    }
  },

  deleteModel: async () => {
    const status = await api.deleteEmbeddingModel();
    set({ status });
  },

  clearEmbeddings: async () => {
    const status = await api.clearEmbeddings();
    set({ status });
  },

  embedBatchTracks: async (scope, limit = 50, offlineOnly = false) => {
    const count = await api.embedBatchTracks(scope, limit, offlineOnly);
    await get().refreshStatus();
    return count;
  },

  cancelBatch: async () => {
    await api.cancelBatchEmbed();
  },

  subscribeEvents: async () => {
    const unlistenModel = await listen<EmbeddingModelProgress>(
      "embedding://model-progress",
      (event) => {
        set({ modelProgress: event.payload });
      },
    );
    const unlistenBatch = await listen<EmbeddingBatchProgress>(
      "embedding://batch-progress",
      (event) => {
        set({ batchProgress: event.payload });
        if (!event.payload.running) {
          void get().refreshStatus();
        }
      },
    );
    return () => {
      unlistenModel();
      unlistenBatch();
    };
  },
}));
