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
}

interface OfflineStore {
  tracks: OfflineTrack[];
  info: OfflineInfo;
  loading: boolean;
  downloading: Record<string, DownloadProgress>;

  load: () => Promise<void>;
  download: (track: TrackInfo) => Promise<void>;
  downloadMany: (tracks: TrackInfo[], label: string) => Promise<void>;
  remove: (id: string) => Promise<void>;
  clear: () => Promise<void>;
  setProgress: (event: OfflineProgressEvent) => void;
}

export const useOffline = create<OfflineStore>((set, get) => ({
  tracks: [],
  info: { count: 0, bytes: 0 },
  loading: false,
  downloading: {},

  load: async () => {
    set({ loading: true });
    try {
      const [tracks, info] = await Promise.all([
        api.listOfflineTracks(),
        api.offlineCacheInfo(),
      ]);
      set({ tracks, info, loading: false });
    } catch {
      set({ loading: false });
    }
  },

  download: async (track) => {
    if (get().downloading[track.id]) return;
    set((state) => ({
      downloading: {
        ...state.downloading,
        [track.id]: { downloaded: 0, total: 0 },
      },
    }));
    try {
      await api.downloadTrack(track);
      await get().load();
      useToast.getState().show(`Downloaded “${track.title}” for offline`);
    } catch (err) {
      useToast.getState().show(String(err));
    } finally {
      set((state) => {
        const downloading = { ...state.downloading };
        delete downloading[track.id];
        return { downloading };
      });
    }
  },

  downloadMany: async (tracks, label) => {
    const offlineIds = new Set(get().tracks.map((track) => track.id));
    const seen = new Set<string>();
    const pending = tracks.filter((track) => {
      if (seen.has(track.id)) return false;
      seen.add(track.id);
      return !get().downloading[track.id] && !offlineIds.has(track.id);
    });
    if (!pending.length) return;
    set((state) => {
      const downloading = { ...state.downloading };
      for (const track of pending) {
        downloading[track.id] = { downloaded: 0, total: 0 };
      }
      return { downloading };
    });
    let completed = 0;
    try {
      for (const track of pending) {
        await api.downloadTrack(track);
        completed += 1;
        set((state) => {
          const downloading = { ...state.downloading };
          delete downloading[track.id];
          return { downloading };
        });
      }
      await get().load();
      useToast
        .getState()
        .show(
          `Downloaded ${completed} ${completed === 1 ? "track" : "tracks"} from “${label}”`,
        );
    } catch (err) {
      await get().load();
      useToast
        .getState()
        .show(
          completed
            ? `Downloaded ${completed} of ${pending.length} tracks: ${String(err)}`
            : String(err),
        );
    } finally {
      set((state) => {
        const downloading = { ...state.downloading };
        for (const track of pending) delete downloading[track.id];
        return { downloading };
      });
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
    try {
      const cleared = await api.clearOfflineTracks();
      set({ tracks: [], info: { count: 0, bytes: 0 } });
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
            downloaded: event.downloaded,
            total: event.total,
          },
        },
      };
    });
  },
}));
