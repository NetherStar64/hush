import { create } from "zustand";

import { api } from "../lib/ipc";
import type {
  OfflineInfo,
  OfflineProgressEvent,
  OfflineTrack,
  TrackInfo,
} from "../lib/types";
import { useToast } from "./toast";

interface DownloadProgress {
  downloaded: number;
  total: number;
  track: TrackInfo;
}

interface OfflineFailure {
  track: TrackInfo;
  error: string;
}

function isCancellation(err: unknown): boolean {
  return String(err).toLowerCase().includes("download cancelled");
}

interface OfflineStore {
  tracks: OfflineTrack[];
  offlineIds: Set<string>;
  info: OfflineInfo;
  loading: boolean;
  downloading: Record<string, DownloadProgress>;
  failures: Record<string, OfflineFailure>;
  loadError: string | null;

  load: () => Promise<void>;
  download: (track: TrackInfo) => Promise<void>;
  downloadMany: (tracks: TrackInfo[], label: string) => Promise<void>;
  remove: (id: string) => Promise<void>;
  cancel: (id: string) => Promise<void>;
  clear: () => Promise<void>;
  setProgress: (event: OfflineProgressEvent) => void;
}

export const useOffline = create<OfflineStore>((set, get) => ({
  tracks: [],
  offlineIds: new Set<string>(),
  info: { count: 0, bytes: 0 },
  loading: false,
  downloading: {},
  failures: {},
  loadError: null,

  load: async () => {
    set({ loading: true });
    try {
      const [tracks, info] = await Promise.all([
        api.listOfflineTracks(),
        api.offlineCacheInfo(),
      ]);
      set({
        tracks,
        offlineIds: new Set(tracks.map((track) => track.id)),
        info,
        loading: false,
        loadError: null,
      });
    } catch (err) {
      set({ loading: false, loadError: String(err) });
    }
  },

  download: async (track) => {
    if (get().downloading[track.id]) return;
    set((state) => ({
      downloading: {
        ...state.downloading,
        [track.id]: { downloaded: 0, total: 0, track },
      },
      failures: Object.fromEntries(
        Object.entries(state.failures).filter(([id]) => id !== track.id),
      ),
    }));
    try {
      await api.downloadTrack(track);
      await get().load();
      useToast.getState().show(`Downloaded “${track.title}” for offline`);
    } catch (err) {
      if (!isCancellation(err)) {
        set((state) => ({
          failures: { ...state.failures, [track.id]: { track, error: String(err) } },
        }));
        useToast.getState().show(String(err));
      } else {
        useToast.getState().show(`Cancelled download of “${track.title}”`);
      }
    } finally {
      set((state) => {
        const downloading = { ...state.downloading };
        delete downloading[track.id];
        return { downloading };
      });
    }
  },

  downloadMany: async (tracks, label) => {
    const offlineIds = get().offlineIds;
    const seen = new Set<string>();
    const pending = tracks.filter((track) => {
      if (seen.has(track.id)) return false;
      seen.add(track.id);
      return !get().downloading[track.id] && !offlineIds.has(track.id);
    });
    if (!pending.length) return;
    let completed = 0;
    let failure: { track: TrackInfo; error: unknown } | null = null;
    for (const track of pending) {
      set((state) => {
        const downloading = { ...state.downloading, [track.id]: { downloaded: 0, total: 0, track } };
        const failures = { ...state.failures };
        delete failures[track.id];
        return { downloading, failures };
      });
      try {
        await api.downloadTrack(track);
        completed += 1;
      } catch (err) {
        if (!isCancellation(err)) {
          set((state) => ({
            failures: { ...state.failures, [track.id]: { track, error: String(err) } },
          }));
        }
        failure = { track, error: err };
      } finally {
        set((state) => {
          const downloading = { ...state.downloading };
          delete downloading[track.id];
          return { downloading };
        });
      }
      if (failure) break;
    }

    await get().load();
    if (failure) {
      const cancelled = isCancellation(failure.error);
      const summary = cancelled
        ? `Download cancelled after ${completed} of ${pending.length} tracks`
        : `Downloaded ${completed} of ${pending.length} tracks: ${String(failure.error)}`;
      useToast.getState().show(summary);
    } else {
      useToast
        .getState()
        .show(
          `Downloaded ${completed} ${completed === 1 ? "track" : "tracks"} from “${label}”`,
        );
    }
  },

  cancel: async (id) => {
    try {
      const accepted = await api.cancelOfflineDownload(id);
      if (!accepted) useToast.getState().show("This download is no longer active");
    } catch (err) {
      useToast.getState().show(String(err));
    }
  },

  remove: async (id) => {
    try {
      await api.removeOfflineTrack(id);
      await get().load();
      useToast.getState().show("Removed offline download");
    } catch (err) {
      useToast.getState().show(String(err));
    }
  },

  clear: async () => {
    if (Object.keys(get().downloading).length) {
      useToast.getState().show("Cancel active downloads before clearing the offline library");
      return;
    }
    try {
      const cleared = await api.clearOfflineTracks();
      set({
        tracks: [],
        offlineIds: new Set<string>(),
        info: { count: 0, bytes: 0 },
        failures: {},
        loadError: null,
      });
      useToast
        .getState()
        .show(
          `Cleared ${cleared.count} offline ${
            cleared.count === 1 ? "track" : "tracks"
          }`,
        );
    } catch (err) {
      useToast.getState().show(String(err));
    }
  },

  setProgress: (event) => {
    set((state) => {
      if (!(event.trackId in state.downloading)) return state;
      return {
        downloading: {
          ...state.downloading,
          [event.trackId]: {
            ...state.downloading[event.trackId],
            downloaded: event.downloaded,
            total: event.total,
          },
        },
      };
    });
  },
}));
