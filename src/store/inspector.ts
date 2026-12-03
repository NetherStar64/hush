import { create } from "zustand";

import type { AlbumDetail, Song } from "../lib/types";

export type InspectorTarget =
  | { kind: "track"; songId: string; initialSong?: Song }
  | { kind: "album"; detail: AlbumDetail };

interface InspectorStore {
  target: InspectorTarget | null;
  openTrack: (songId: string, initialSong?: Song) => void;
  openAlbum: (detail: AlbumDetail) => void;
  close: () => void;
}

export const useInspector = create<InspectorStore>((set) => ({
  target: null,
  openTrack: (songId, initialSong) =>
    set({ target: { kind: "track", songId, initialSong } }),
  openAlbum: (detail) => set({ target: { kind: "album", detail } }),
  close: () => set({ target: null }),
}));
