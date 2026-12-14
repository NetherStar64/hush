import { create } from "zustand";

import { api } from "../lib/ipc";
import type { StarKind } from "../lib/types";
import { usePlayer } from "./player";

const MAX_RATING = 5;

function clampRating(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(MAX_RATING, Math.max(0, Math.round(value)));
}

interface LibraryStore {
  stars: Record<string, boolean>;
  ratings: Record<string, number>;
  isStarred: (
    kind: StarKind,
    id: string,
    original?: string | boolean | null,
  ) => boolean;
  toggleStar: (
    kind: StarKind,
    id: string,
    currentlyStarred: boolean,
  ) => void;
  /** Current 0-5 rating, preferring optimistic overrides over server data. */
  getRating: (kind: StarKind, id: string, original?: number | null) => number;
  /** Set an absolute 0-5 rating; 0 clears it. Rolls back if the server rejects. */
  setRating: (
    kind: StarKind,
    id: string,
    rating: number,
    previous: number,
  ) => void;
}

export const useLibrary = create<LibraryStore>((set, get) => ({
  stars: {},
  ratings: {},

  isStarred: (kind, id, original) => {
    const override = get().stars[`${kind}:${id}`];
    if (override !== undefined) return override;
    if (typeof original === "string") return original.length > 0;
    return Boolean(original);
  },

  toggleStar: (kind, id, currentlyStarred) => {
    const key = `${kind}:${id}`;
    const next = !currentlyStarred;
    set((state) => ({ stars: { ...state.stars, [key]: next } }));

    void api.setStar(kind, id, next).catch((err: unknown) => {
      set((state) => ({ stars: { ...state.stars, [key]: !next } }));
      usePlayer.getState().reportError(String(err));
    });
  },

  getRating: (kind, id, original) => {
    const override = get().ratings[`${kind}:${id}`];
    if (override !== undefined) return override;
    return clampRating(original ?? 0);
  },

  setRating: (kind, id, rating, previous) => {
    const key = `${kind}:${id}`;
    const next = clampRating(rating);
    const before = clampRating(previous);
    if (next === before) return;

    set((state) => ({ ratings: { ...state.ratings, [key]: next } }));

    void api.setRating(id, next).catch((err: unknown) => {
      set((state) => ({ ratings: { ...state.ratings, [key]: before } }));
      usePlayer.getState().reportError(String(err));
    });
  },
}));
