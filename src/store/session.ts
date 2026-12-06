import { create } from "zustand";

import { api } from "../lib/ipc";
import type { SessionSnapshot, Song } from "../lib/types";
import { setListenTogetherGuest, usePlayer } from "./player";
import { useToast } from "./toast";

export interface JamReaction {
  id: number;
  fromName: string;
  emoji: string;
  x: number;
  drift: number;
  tilt: number;
  scale: number;
  durationMs: number;
}

let reactionSeq = 0;

interface SessionStore {
  snapshot: SessionSnapshot | null;
  loading: boolean;
  error: string | null;
  reactions: JamReaction[];

  load: () => Promise<void>;
  setSnapshot: (snapshot: SessionSnapshot) => void;
  addReaction: (fromName: string, emoji: string) => void;
  create: (isPrivate?: boolean) => Promise<void>;
  join: (code: string) => Promise<void>;
  joinUser: (targetId: string) => Promise<void>;
  leave: () => Promise<void>;
  queueAdd: (song: Song, playNext?: boolean) => Promise<void>;
  setGuestQueue: (enabled: boolean) => Promise<void>;
  setReactionsEnabled: (enabled: boolean) => Promise<void>;
  setPrivate: (isPrivate: boolean) => Promise<void>;
  kick: (id: string) => Promise<void>;
  transferHost: (to: string) => Promise<void>;
  react: (emoji: string) => Promise<void>;
}

export const useSession = create<SessionStore>((set) => ({
  snapshot: null,
  loading: false,
  error: null,
  reactions: [],

  load: async () => {
    try {
      const snapshot = await api.getSessionState();
      setListenTogetherGuest(snapshot.role === "guest");
      set({ snapshot });
    } catch {
      /* backend not ready */
    }
  },

  setSnapshot: (snapshot) =>
    set((state) => {
      setListenTogetherGuest(snapshot.role === "guest");
      // Once we actually join as a guest, clear any stale local queue so it
      // cannot advance independently during the Listen Together session.
      if (state.snapshot?.role !== "guest" && snapshot.role === "guest") {
        usePlayer.getState().clearQueue();
      }
      // Notify when someone joins your solo listening session automatically.
      if (
        state.snapshot?.role === "none" &&
        snapshot.role === "host" &&
        snapshot.members.length > 1
      ) {
        const guest = snapshot.members.find((m) => !m.isHost);
        if (guest) {
          useToast
            .getState()
            .show(`${guest.name} joined your listening session`);
        }
      }
      // Notify members when DJ/host control actually changes on the relay.
      if (
        state.snapshot?.role !== "none" &&
        snapshot.role !== "none" &&
        state.snapshot?.hostId &&
        snapshot.hostId &&
        state.snapshot.hostId !== snapshot.hostId
      ) {
        const newHost = snapshot.members.find((m) => m.id === snapshot.hostId);
        if (newHost) {
          useToast
            .getState()
            .show(
              snapshot.role === "host"
                ? "You are now the DJ!"
                : `${newHost.name} is now the DJ`,
            );
        }
      }
      return {
        snapshot,
        reactions: snapshot.role === "none" ? [] : state.reactions,
        loading:
          snapshot.role !== "none"
            ? false
            : snapshot.error
              ? false
              : state.loading,
        error: snapshot.error ?? null,
      };
    }),

  addReaction: (fromName, emoji) => {
    const id = ++reactionSeq;
    const durationMs = 2800 + Math.round(Math.random() * 900);
    const reaction: JamReaction = {
      id,
      fromName,
      emoji,
      x: 12 + Math.random() * 76,
      drift: Math.round((Math.random() - 0.5) * 96),
      tilt: Math.round((Math.random() - 0.5) * 26),
      scale: Number((0.92 + Math.random() * 0.35).toFixed(2)),
      durationMs,
    };
    set((state) => ({
      reactions: [...state.reactions.slice(-27), reaction],
    }));
    window.setTimeout(() => {
      set((state) => ({
        reactions: state.reactions.filter((item) => item.id !== id),
      }));
    }, durationMs + 150);
  },

  create: async (isPrivate = false) => {
    set({ loading: true, error: null });
    try {
      await api.sessionCreate(isPrivate);
    } catch (err) {
      set({ loading: false, error: String(err) });
    }
  },

  join: async (code) => {
    set({ loading: true, error: null });
    try {
      await api.sessionJoin(code);
    } catch (err) {
      set({ loading: false, error: String(err) });
    }
  },

  joinUser: async (targetId) => {
    set({ loading: true, error: null });
    try {
      await api.sessionJoinUser(targetId);
    } catch (err) {
      set({ loading: false, error: String(err) });
    }
  },

  leave: async () => {
    set({ loading: true });
    try {
      await api.sessionLeave();
    } catch (err) {
      set({ loading: false, error: String(err) });
      return;
    }
    set({ loading: false, reactions: [] });
  },

  queueAdd: async (song, playNext = false) => {
    await api.sessionQueueAdd(
      {
        id: song.id,
        title: song.title,
        artist: song.artist ?? "",
        album: song.album ?? "",
        coverArt: song.coverArt ?? null,
        duration: song.duration ?? 0,
      },
      playNext,
    );
  },

  setGuestQueue: async (enabled) => {
    await api.sessionSetGuestQueue(enabled);
  },

  setReactionsEnabled: async (enabled) => {
    await api.sessionSetReactionsEnabled(enabled);
  },

  setPrivate: async (isPrivate) => {
    await api.sessionSetPrivate(isPrivate);
  },

  kick: async (id) => {
    await api.sessionKick(id);
  },

  transferHost: async (to) => {
    await api.sessionTransferHost(to);
  },

  react: async (emoji) => {
    await api.sessionReact(emoji);
  },
}));
