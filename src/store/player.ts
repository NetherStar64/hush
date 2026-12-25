import { create } from "zustand";

import { api } from "../lib/ipc";
import { findQueueIndex, hydrateQueue, withQueueId } from "../lib/queue";
import { resolveAutoReplayGain } from "../lib/replaygain";
import { selectRadioTracks, shouldExtendRadio } from "../lib/radio";
import { ScrobbleClock } from "../lib/scrobble";
import { songToTrack } from "../lib/track";
import type {
  ForYouMode,
  ListeningEvent,
  PersistedPlayerState,
  PlaybackStatus,
  PlayerSnapshot,
  RepeatMode,
  ReplayGainMode,
  Song,
  TrackInfo,
  WaveformData,
} from "../lib/types";
import { useEmbeddings } from "./embeddings";
import { useSettings } from "./settings";

const SCROBBLE_THRESHOLD_MS = 30_000;
const SESSION_SAVE_DEBOUNCE_MS = 2_500;
const SESSION_SAVE_HEARTBEAT_MS = 30_000;

// Module-scoped scrobble bookkeeping (not reactive). Only actual playing time
// counts toward the submission threshold, not paused wall-clock time.
const scrobbleClock = new ScrobbleClock();

// The clock only tracks an id, while the Rewind history also needs display
// metadata. Kept module-scoped so track changes can flush the previous listen.
type ListenMeta = {
  id: string;
  title?: string;
  artist?: string;
  album?: string;
  albumId?: string;
  artistId?: string;
  coverArt?: string;
  genre?: string;
  duration?: number;
};

let currentListen: ListenMeta | null = null;
let currentListenStartedAt: number | null = null;
let currentListenAsGuest = false;
let listenTogetherGuestActive = false;
let embedTrackTimer: ReturnType<typeof setTimeout> | null = null;
const embedAttemptedIds = new Set<string>();

export function setListenTogetherGuest(active: boolean): void {
  listenTogetherGuestActive = active;
}

function scheduleBackgroundEmbed(songId: string | null): void {
  if (embedTrackTimer !== null) {
    clearTimeout(embedTrackTimer);
    embedTrackTimer = null;
  }
  if (!songId || embedAttemptedIds.has(songId)) return;
  const { mlEmbeddingsEnabled, autoEmbedPlaying } = useEmbeddings.getState();
  if (!mlEmbeddingsEnabled || !autoEmbedPlaying) return;
  embedTrackTimer = setTimeout(() => {
    embedTrackTimer = null;
    const latest = useEmbeddings.getState();
    if (!latest.mlEmbeddingsEnabled || !latest.autoEmbedPlaying) return;
    embedAttemptedIds.add(songId);
    void api.embedTrack(songId).catch(() => {});
  }, 1_500);
}

// Very short skips would only add noise to the listening-time totals.
const REWIND_MIN_LISTEN_MS = 10_000;

// Persistent-session bookkeeping (not reactive).
let sessionSaveTimer: number | null = null;
let sessionLastSavedAt = 0;
let sessionRestored = false;

// Gapless/fade boundary bookkeeping (not reactive).
let lastAdvancedAt = 0;

// Suppress stale pre-seek position ticks that arrive while a seek IPC is in flight.
let seekGuard: { target: number; until: number } | null = null;
const SEEK_GUARD_MS = 500;

// Waveform on-demand requests already issued in this session (not reactive).
const requestedWaveforms = new Set<string>();

// Last Smart ReplayGain auto-album decision pushed to Rust (not reactive).
let lastAutoReplayGainAlbum: boolean | null = null;

const RADIO_BATCH_SIZE = 30;
const FOR_YOU_BATCH_SIZE = 25;
const RADIO_REMAINING_THRESHOLD = 3;
let radioRequestToken = 0;
let radioFetchToken: number | null = null;
let radioSeenIds = new Set<string>();
let radioSkippedIds = new Set<string>();
let radioLikedIds = new Set<string>();
let radioRecentIds: string[] = [];
let radioForYouActive = false;

function syncAutoReplayGain(get: () => PlayerStore, force = false): void {
  const { queue, currentIndex, shuffle } = get();
  const useAlbum = resolveAutoReplayGain(queue, currentIndex, shuffle) === "album";
  if (!force && lastAutoReplayGainAlbum === useAlbum) return;
  lastAutoReplayGainAlbum = useAlbum;
  void api.playerSetReplayGainAutoAlbum(useAlbum).catch(() => {});
}

const toTrack = songToTrack;

function shuffleArray<T>(items: T[]): void {
  for (let i = items.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [items[i], items[j]] = [items[j], items[i]];
  }
}

function pauseScrobbleClock(): void {
  scrobbleClock.pause(Date.now());
}

function resumeScrobbleClock(): void {
  scrobbleClock.resume(Date.now());
}

function maybeSubmitScrobble(): void {
  const finished = scrobbleClock.stop(Date.now());
  const meta = currentListen;
  // Attribute the listen to when it started, not when it was flushed. This
  // keeps a late-night listen in the year it actually began in.
  const startedAt = new Date(currentListenStartedAt ?? Date.now());
  const wasGuest = currentListenAsGuest;
  currentListen = null;
  currentListenStartedAt = null;
  currentListenAsGuest = false;
  if (!finished) return;

  const durationMs =
    meta?.duration && meta.duration > 0
      ? Math.round(meta.duration * 1000)
      : undefined;

  if (radioForYouActive) {
    const isEarlySkip =
      finished.elapsedMs < SCROBBLE_THRESHOLD_MS ||
      (durationMs != null &&
        finished.elapsedMs < durationMs * 0.25 &&
        finished.elapsedMs < 45_000);
    if (isEarlySkip) {
      radioSkippedIds.add(finished.id);
    } else if (durationMs != null && finished.elapsedMs >= durationMs * 0.8) {
      radioLikedIds.add(finished.id);
    }
    radioRecentIds.push(finished.id);
    if (radioRecentIds.length > 20) {
      radioRecentIds = radioRecentIds.slice(-20);
    }
  }

  if (finished.elapsedMs >= REWIND_MIN_LISTEN_MS && meta) {
    const event: ListeningEvent = {
      songId: finished.id,
      title: meta.title ?? "",
      artist: meta.artist ?? "",
      album: meta.album ?? "",
      albumId: meta.albumId ?? "",
      artistId: meta.artistId ?? "",
      coverArt: meta.coverArt ?? "",
      genre: meta.genre ?? "",
      playedMs: Math.round(finished.elapsedMs),
      durationMs,
      listenTogetherGuest: wasGuest || undefined,
      at: startedAt.getTime(),
      year: startedAt.getFullYear(),
      month: startedAt.getMonth() + 1,
      day: startedAt.getDate(),
      hour: startedAt.getHours(),
      weekday: startedAt.getDay(),
    };
    void api.recordListen(event).catch((err: unknown) => {
      console.warn("[hush] Failed to record listen:", err);
    });
  }

  if (finished.elapsedMs >= SCROBBLE_THRESHOLD_MS) {
    void api.scrobble(finished.id, true).catch(() => {});
  }
}

function beginScrobble(track: ListenMeta | null): void {
  maybeSubmitScrobble();
  scheduleBackgroundEmbed(track?.id ?? null);
  if (!track) return;
  currentListen = track;
  currentListenStartedAt = Date.now();
  currentListenAsGuest = listenTogetherGuestActive;
  scrobbleClock.begin(track.id, Date.now());
  void api.scrobble(track.id, false).catch(() => {});
}

function persistSession(get: () => PlayerStore): void {
  const state = get();
  if (!state.queue.length) return;
  sessionLastSavedAt = Date.now();
  const session: PersistedPlayerState = {
    queue: state.queue,
    baseQueue: state.baseQueue,
    currentIndex: state.currentIndex,
    position: state.position,
    shuffle: state.shuffle,
    repeat: state.repeat,
    savedAt: sessionLastSavedAt,
  };
  void api.savePlayerSession(session).catch((err: unknown) => {
    console.warn("[hush] Failed to save player session:", err);
  });
}

function scheduleSessionSave(get: () => PlayerStore): void {
  if (sessionSaveTimer != null) window.clearTimeout(sessionSaveTimer);
  sessionSaveTimer = window.setTimeout(() => {
    sessionSaveTimer = null;
    persistSession(get);
  }, SESSION_SAVE_DEBOUNCE_MS);
}

function cancelScheduledSessionSave(): void {
  if (sessionSaveTimer != null) {
    window.clearTimeout(sessionSaveTimer);
    sessionSaveTimer = null;
  }
}

/**
 * The queue only carries a cover *id*, while the engine's enriched `TrackInfo`
 * also carries a resolved `coverUrl`. Dropping it during a transition made
 * artwork-driven surfaces (the fullscreen ambient backdrop) fall back to their
 * default palette and flash. Keep whatever we already resolved for the same
 * track.
 */
function withKnownArt(next: TrackInfo, prev: TrackInfo | null): TrackInfo {
  if (!prev || prev.id !== next.id) return next;
  if (next.coverUrl && next.server) return next;
  return {
    ...next,
    coverUrl: next.coverUrl ?? prev.coverUrl,
    server: next.server ?? prev.server,
  };
}

function findSongIndex(list: Song[], target: Song): number {
  const byRef = list.indexOf(target);
  if (byRef >= 0) return byRef;
  return list.findIndex((song) => song.id === target.id);
}

function heartbeatSessionSave(get: () => PlayerStore): void {
  if (Date.now() - sessionLastSavedAt >= SESSION_SAVE_HEARTBEAT_MS) {
    persistSession(get);
  }
}

interface PlayerStore {
  status: PlaybackStatus;
  position: number;
  seekEpoch: number;
  duration: number;
  volume: number;
  muted: boolean;
  replaygain: ReplayGainMode;
  buffering: boolean;
  track: TrackInfo | null;
  gainApplied: number | null;
  gainEffectiveMode: ReplayGainMode | null;
  waveforms: Record<string, WaveformData>;

  queue: Song[];
  baseQueue: Song[];
  currentIndex: number;
  shuffle: boolean;
  repeat: RepeatMode;

  error: string | null;
  nowPlayingOpen: boolean;
  queueOpen: boolean;
  /** Set when a queue was restored from disk and playback has not started yet. */
  restoredPosition: number | null;
  radioActive: boolean;
  radioLoading: boolean;
  forYouMode: ForYouMode | null;

  restoreSession: () => Promise<void>;
  resumeRestored: () => void;
  preloadNext: () => void;
  onAdvanced: (trackId: string) => void;

  applySnapshot: (snapshot: PlayerSnapshot) => void;
  applyPosition: (position: number, duration: number) => void;
  onTrack: (track: TrackInfo | null) => void;
  onEnded: () => void;
  onError: (message: string) => void;
  reportError: (message: string) => void;
  setGain: (applied: number | null, effective?: ReplayGainMode | null) => void;
  setWaveform: (trackId: string, peaks: number[], complete: boolean) => void;
  ensureWaveform: (trackId: string, duration: number) => void;

  toggle: () => void;
  play: () => void;
  pause: () => void;
  stop: () => void;
  next: (auto?: boolean) => void;
  prev: () => void;
  seek: (position: number) => void;
  seekRelative: (delta: number) => void;
  setVolume: (volume: number) => void;
  toggleMute: () => void;
  setShuffle: (shuffle: boolean) => void;
  cycleRepeat: () => void;
  setRepeat: (repeat: RepeatMode) => void;

  playSongs: (songs: Song[], startIndex?: number) => void;
  /**
   * Start radio playback from `seed`. `startIndex` picks which track of the
   * resulting mix (seed first, then the similar tracks) starts playing;
   * `shuffle` plays the mix in shuffled order instead.
   */
  startRadio: (
    seed: Song,
    initialCandidates?: Song[],
    options?: { startIndex?: number; shuffle?: boolean },
  ) => Promise<boolean>;
  stopRadio: () => void;
  playShuffled: (songs: Song[], startIndex?: number) => void;
  playIndex: (index: number) => void;
  playNext: (song: Song) => void;
  addToQueue: (song: Song) => void;
  addManyToQueue: (songs: Song[]) => void;
  removeFromQueue: (index: number) => void;
  moveInQueue: (from: number, to: number) => void;
  clearQueue: () => void;
  startForYouRadio: (
    mode: ForYouMode,
    initialSongs?: Song[],
    options?: { startIndex?: number; shuffle?: boolean },
  ) => Promise<boolean>;
  noteRadioLike: (songId: string) => void;

  setNowPlayingOpen: (open: boolean) => void;
  setQueueOpen: (open: boolean) => void;
  clearError: () => void;
  /** Best-effort flush of the in-flight listen (used when the window closes). */
  flushListen: () => void;
  init: () => Promise<void>;
}

export const usePlayer = create<PlayerStore>((set, get) => {
  let loadToken = 0;

  const stopRadio = () => {
    radioRequestToken += 1;
    radioFetchToken = null;
    radioSeenIds = new Set();
    radioSkippedIds = new Set();
    radioLikedIds = new Set();
    radioRecentIds = [];
    radioForYouActive = false;
    set({ radioActive: false, radioLoading: false, forYouMode: null });
  };

  const maybeExtendRadio = () => {
    const state = get();
    if (
      !state.radioActive ||
      state.radioLoading ||
      state.status !== "playing" ||
      state.repeat === "one" ||
      radioFetchToken === radioRequestToken ||
      !shouldExtendRadio(
        state.queue.length,
        state.currentIndex,
        RADIO_REMAINING_THRESHOLD,
      )
    ) {
      return;
    }

    const token = radioRequestToken;
    if (state.forYouMode) {
      const mode = state.forYouMode;
      radioFetchToken = token;
      set({ radioLoading: true });
      const recentQueueIds = state.queue
        .slice(Math.max(0, state.currentIndex - 2))
        .map((s) => s.id);
      const recentSongIds = [...radioRecentIds, ...recentQueueIds].slice(-10);
      void api
        .getForYouRadio(
          {
            mode,
            limit: FOR_YOU_BATCH_SIZE,
            excludeSongIds: Array.from(radioSeenIds),
            recentSongIds,
            skippedSongIds: Array.from(radioSkippedIds),
            likedSongIds: Array.from(radioLikedIds),
            localHour: new Date().getHours(),
            seedOffset: Date.now(),
          },
          false,
          useEmbeddings.getState().mlEmbeddingsEnabled,
        )
        .then((res) => {
          if (token !== radioRequestToken || !get().radioActive) return;
          const additions = selectRadioTracks(
            res.tracks.map((item) => item.song),
            radioSeenIds,
            FOR_YOU_BATCH_SIZE,
          );
          if (!additions.length) {
            set({ radioActive: false, radioLoading: false, forYouMode: null });
            radioForYouActive = false;
            return;
          }
          for (const song of additions) radioSeenIds.add(song.id);
          get().addManyToQueue(additions);
        })
        .catch(() => {
          if (token === radioRequestToken) {
            radioForYouActive = false;
            set({ radioActive: false, forYouMode: null });
          }
        })
        .finally(() => {
          if (radioFetchToken === token) radioFetchToken = null;
          if (token === radioRequestToken) set({ radioLoading: false });
        });
      return;
    }

    const seed = state.queue[state.queue.length - 1] ?? state.queue[state.currentIndex];
    if (!seed) return;
    radioFetchToken = token;
    set({ radioLoading: true });
    void api
      .getSimilarSongs(seed.id, RADIO_BATCH_SIZE)
      .then((candidates) => {
        if (token !== radioRequestToken || !get().radioActive) return;
        const additions = selectRadioTracks(candidates, radioSeenIds, RADIO_BATCH_SIZE);
        if (!additions.length) {
          set({ radioActive: false, radioLoading: false });
          return;
        }
        for (const song of additions) radioSeenIds.add(song.id);
        get().addManyToQueue(additions);
      })
      .catch(() => {
        if (token === radioRequestToken) set({ radioActive: false });
      })
      .finally(() => {
        if (radioFetchToken === token) radioFetchToken = null;
        if (token === radioRequestToken) set({ radioLoading: false });
      });
  };

  const loadIndex = (index: number) => {
    const { queue } = get();
    const song = queue[index];
    if (!song) return;

    const token = ++loadToken;

    beginScrobble(song);

    const track = toTrack(song);
    set({
      currentIndex: index,
      track,
      position: 0,
      duration: song.duration ?? 0,
      status: "playing",
      buffering: true,
      error: null,
      restoredPosition: null,
    });

    scheduleSessionSave(get);
    syncAutoReplayGain(get);

    void api
      .playerLoad(track)
      .then(() => {
        if (token !== loadToken) return;
        get().preloadNext();
      })
      .catch((err: unknown) => {
        if (token !== loadToken) return;
        pauseScrobbleClock();
        set({ error: String(err), status: "stopped", buffering: false });
      });

    void api
      .getWaveform(song.id)
      .then((data) => {
        if (data?.peaks.length) {
          get().setWaveform(song.id, data.peaks, data.complete);
        }
      })
      .catch(() => {});
  };

  return {
    status: "stopped",
    position: 0,
    seekEpoch: 0,
    duration: 0,
    volume: 0.8,
    muted: false,
    replaygain: "off",
    buffering: false,
    track: null,
    gainApplied: null,
    gainEffectiveMode: null,
    waveforms: {},

    queue: [],
    baseQueue: [],
    currentIndex: 0,
    shuffle: false,
    repeat: "off",

    error: null,
    nowPlayingOpen: false,
    queueOpen: false,
    restoredPosition: null,
    radioActive: false,
    radioLoading: false,
    forYouMode: null,

    restoreSession: async () => {
      if (sessionRestored) return;
      sessionRestored = true;
      try {
        const saved = await api.getPlayerSession();
        if (!saved || !saved.queue.length) return;
        // Do not clobber playback if the user already started playing a track
        // before the saved session finished loading.
        if (get().queue.length > 0 || get().track !== null) return;
        const index = Math.max(
          0,
          Math.min(saved.currentIndex ?? 0, saved.queue.length - 1),
        );
        const song = saved.queue[index];
        if (!song) return;

        const duration = song.duration ?? 0;
        const rawPosition = Number.isFinite(saved.position) ? saved.position : 0;
        const position =
          duration > 0
            ? Math.min(Math.max(0, rawPosition), duration)
            : Math.max(0, rawPosition);
        const shuffle = Boolean(saved.shuffle);
        const repeat: RepeatMode = saved.repeat ?? "off";

        const restored = hydrateQueue(saved.queue, saved.baseQueue);
        set({
          queue: restored.queue,
          baseQueue: restored.baseQueue,
          currentIndex: index,
          shuffle,
          repeat,
          track: toTrack(song),
          status: "paused",
          position,
          duration,
          restoredPosition: position,
          buffering: false,
          error: null,
        });

        void api.setPlaybackModes(shuffle, repeat).catch(() => {});
        syncAutoReplayGain(get, true);

        if (useSettings.getState().settings?.resumePlayback) {
          get().resumeRestored();
        }
      } catch {
        /* no saved session */
      }
    },

    resumeRestored: () => {
      const { track, restoredPosition, queue, currentIndex } = get();
      if (!track) return;
      const token = ++loadToken;
      const position = restoredPosition ?? 0;

      // Prefer the queue entry: it carries genre and album ids that the
      // engine's enriched TrackInfo does not.
      beginScrobble(queue[currentIndex] ?? track);

      set({
        restoredPosition: null,
        status: "playing",
        buffering: true,
        error: null,
        position,
      });
      scheduleSessionSave(get);
      syncAutoReplayGain(get, true);
      void api
        .playerLoad(track, position)
        .then(() => {
          if (token !== loadToken) return;
          get().preloadNext();
        })
        .catch((err: unknown) => {
          if (token !== loadToken) return;
          pauseScrobbleClock();
          set({ error: String(err), status: "stopped", buffering: false });
        });
    },

    preloadNext: () => {
      const { queue, currentIndex, repeat } = get();
      if (!queue.length) {
        void api.playerClearPreload().catch(() => {});
        return;
      }

      let nextIndex: number | null = null;
      if (repeat === "one") {
        nextIndex = currentIndex;
      } else {
        let candidate = currentIndex + 1;
        if (candidate >= queue.length) {
          candidate = repeat === "all" ? 0 : -1;
        }
        nextIndex = candidate >= 0 ? candidate : null;
      }

      const song = nextIndex == null ? null : queue[nextIndex];
      if (!song) {
        void api.playerClearPreload().catch(() => {});
        return;
      }

      void api.playerPreload(toTrack(song)).catch(() => {});
    },

    onAdvanced: (trackId) => {
      const state = get();

      // Prefer the next occurrence after the current index so duplicate ids
      // in a queue resolve to the entry the engine actually advanced to.
      let index = -1;
      const current = state.queue[state.currentIndex];
      if (current && current.id === trackId) {
        index = state.currentIndex;
      } else if (state.queue.length) {
        for (let offset = 1; offset <= state.queue.length; offset += 1) {
          const candidate = (state.currentIndex + offset) % state.queue.length;
          if (state.queue[candidate]?.id === trackId) {
            index = candidate;
            break;
          }
        }
        if (index < 0) {
          index = state.queue.findIndex((song) => song.id === trackId);
        }
      }

      const nextIndex = index >= 0 ? index : state.currentIndex;
      const song = state.queue[nextIndex];
      // Flush the previous listen and start tracking the track the engine
      // actually advanced to. When the id is not in the local queue, start
      // with an id-only stub; the engine's `track` event fills in the display
      // metadata shortly after (see `onTrack`). Falling back to `state.track`
      // here would attribute the new listen to the previous song.
      const advancedMeta = trackId
        ? index >= 0 && song
          ? song
          : state.track?.id === trackId
            ? state.track
            : { id: trackId, title: "" }
        : null;
      beginScrobble(advancedMeta);
      lastAdvancedAt = Date.now();

      set({
        currentIndex: nextIndex,
        // Update the displayed track immediately from the queue. The engine's
        // `hush://track` event carries the enriched cover URL, but waiting for
        // it made the UI lag behind gapless transitions.
        track: song ? withKnownArt(toTrack(song), state.track) : state.track,
        position: 0,
        duration: song?.duration ?? state.duration,
        status: "playing",
        buffering: false,
        restoredPosition: null,
      });

      if (trackId) {
        void api
          .getWaveform(trackId)
          .then((data) => {
            if (data?.peaks.length) {
              get().setWaveform(trackId, data.peaks, data.complete);
            }
          })
          .catch(() => {});
      }

      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    applySnapshot: (snapshot) => {
      const switchedToAuto =
        snapshot.replaygain === "auto" && get().replaygain !== "auto";
      if (snapshot.status === "playing") resumeScrobbleClock();
      else pauseScrobbleClock();
      set((state) => {
        // Keep a restored paused session intact when Rust emits unrelated
        // state updates (volume, mute, ReplayGain) before playback starts.
        if (
          state.restoredPosition != null &&
          snapshot.status === "stopped" &&
          !snapshot.track
        ) {
          return {
            volume: snapshot.volume,
            muted: snapshot.muted,
            replaygain: snapshot.replaygain,
            buffering: snapshot.buffering,
          };
        }
        let nextPosition = Number.isFinite(snapshot.position)
          ? snapshot.position
          : state.position;
        if (snapshot.track?.id !== state.track?.id) {
          seekGuard = null;
        } else if (seekGuard && performance.now() < seekGuard.until) {
          if (Math.abs(nextPosition - seekGuard.target) <= 1.0) {
            seekGuard = null;
          } else {
            nextPosition = state.position;
          }
        }
        return {
          status: snapshot.status,
          position: nextPosition,
          duration:
            snapshot.duration > 0
              ? snapshot.duration
              : snapshot.track
                ? state.duration
                : 0,
          volume: snapshot.volume,
          muted: snapshot.muted,
          replaygain: snapshot.replaygain,
          buffering: snapshot.buffering,
          track: snapshot.track
            ? withKnownArt(snapshot.track, state.track)
            : snapshot.track,
        };
      });
      if (switchedToAuto) {
        syncAutoReplayGain(get, true);
      }
    },

    applyPosition: (position, duration) => {
      set((state) => {
        if (state.restoredPosition != null) return state;
        let nextPosition = Number.isFinite(position) ? position : state.position;
        if (seekGuard) {
          if (performance.now() >= seekGuard.until) {
            seekGuard = null;
          } else if (Math.abs(nextPosition - seekGuard.target) <= 1.0) {
            seekGuard = null;
          } else {
            nextPosition = state.position;
          }
        }
        return {
          position: nextPosition,
          duration: duration > 0 ? duration : state.duration,
        };
      });
      if (get().status === "playing") {
        heartbeatSessionSave(get);
        maybeExtendRadio();
      }
    },

    onTrack: (track) => {
      set((state) => ({ track: track ?? state.track }));
      // The engine's enriched track event can arrive after `onAdvanced` when
      // the new id was not found in the queue. Fill in the metadata for the
      // listen that is already being timed.
      if (track && currentListen && currentListen.id === track.id) {
        currentListen = {
          ...currentListen,
          title: track.title || currentListen.title,
          artist: track.artist ?? currentListen.artist,
          album: track.album ?? currentListen.album,
          albumId: track.albumId ?? currentListen.albumId,
          artistId: track.artistId ?? currentListen.artistId,
          coverArt: track.coverArt ?? currentListen.coverArt,
        };
      }
    },

    onEnded: () => {
      // An engine-side advance already moved the queue; a late EOS message
      // from the old item must not advance again.
      if (Date.now() - lastAdvancedAt < 1_500) return;
      get().next(true);
    },

    onError: (message) => {
      // Playback errors are terminal for the current load. Flush the partial
      // listen so it is not lost; the next load starts a fresh clock.
      maybeSubmitScrobble();
      set({ error: message, status: "stopped", buffering: false });
    },

    reportError: (message) => set({ error: message }),

    setGain: (applied, effective) =>
      set((state) => ({
        gainApplied: applied,
        gainEffectiveMode: effective ?? state.gainEffectiveMode,
      })),

    setWaveform: (trackId, peaks, complete) => {
      if (!trackId || !peaks.length) return;
      set((state) => {
        const existing = state.waveforms[trackId];
        const merged =
          existing && existing.peaks.length > peaks.length
            ? existing.peaks
            : peaks;
        const waveforms = {
          ...state.waveforms,
          [trackId]: {
            peaks: merged,
            complete: complete || Boolean(existing?.complete),
          } satisfies WaveformData,
        };
        const keys = Object.keys(waveforms);
        if (keys.length > 64) {
          for (const key of keys.slice(0, keys.length - 64)) {
            delete waveforms[key];
          }
        }
        return { waveforms };
      });
    },

    ensureWaveform: (trackId, duration) => {
      if (!trackId || duration <= 0) return;
      const existing = get().waveforms[trackId];
      if (existing?.complete) return;
      if (requestedWaveforms.has(trackId)) return;
      requestedWaveforms.add(trackId);
      void api
        .ensureWaveform(trackId, duration)
        .then((data) => {
          if (data?.peaks.length) {
            get().setWaveform(trackId, data.peaks, data.complete);
          }
        })
        .catch(() => {
          requestedWaveforms.delete(trackId);
        });
    },

    toggle: () => {
      const { status, queue, currentIndex, restoredPosition, track } = get();
      if (status === "playing") {
        pauseScrobbleClock();
        void api.playerPause();
        set({ status: "paused" });
        scheduleSessionSave(get);
      } else if (status === "paused") {
        if (restoredPosition != null && track) {
          get().resumeRestored();
          return;
        }
        resumeScrobbleClock();
        void api.playerPlay();
        set({ status: "playing" });
        scheduleSessionSave(get);
      } else if (queue.length) {
        loadIndex(currentIndex);
      }
    },

    play: () => {
      const { status, queue, currentIndex, restoredPosition, track } = get();
      if (status === "paused") {
        if (restoredPosition != null && track) {
          get().resumeRestored();
          return;
        }
        resumeScrobbleClock();
        void api.playerPlay();
        set({ status: "playing" });
        scheduleSessionSave(get);
      } else if (status === "stopped" && queue.length) {
        loadIndex(currentIndex);
      }
    },

    pause: () => {
      if (get().status !== "playing") return;
      pauseScrobbleClock();
      void api.playerPause();
      set({ status: "paused" });
      scheduleSessionSave(get);
    },

    stop: () => {
      loadToken += 1;
      maybeSubmitScrobble();
      void api.playerStop();
      void api.playerClearPreload().catch(() => {});
      set({ status: "stopped", position: 0, buffering: false });
      if (get().queue.length) scheduleSessionSave(get);
    },

    next: (auto = false) => {
      const { queue, currentIndex, repeat } = get();
      if (!queue.length) return;
      if (auto && repeat === "one") {
        loadIndex(currentIndex);
        return;
      }
      let nextIndex = currentIndex + 1;
      if (nextIndex >= queue.length) {
        if (repeat === "all") {
          nextIndex = 0;
        } else {
          get().stop();
          return;
        }
      }
      loadIndex(nextIndex);
    },

    prev: () => {
      const { position, currentIndex, queue, repeat } = get();
      if (!queue.length) return;
      if (position > 3) {
        get().seek(0);
        return;
      }
      let prevIndex = currentIndex - 1;
      if (prevIndex < 0) {
        if (repeat === "all") {
          prevIndex = queue.length - 1;
        } else {
          get().seek(0);
          return;
        }
      }
      loadIndex(prevIndex);
    },

    seek: (position) => {
      const duration = get().duration;
      const target = Math.max(
        0,
        duration > 0 ? Math.min(position, duration) : position,
      );
      seekGuard = { target, until: performance.now() + SEEK_GUARD_MS };
      void api.playerSeek(target);
      const restored = get().restoredPosition;
      set((state) =>
        restored != null
          ? {
              position: target,
              restoredPosition: target,
              seekEpoch: state.seekEpoch + 1,
            }
          : { position: target, seekEpoch: state.seekEpoch + 1 },
      );
      scheduleSessionSave(get);
    },

    seekRelative: (delta) => {
      get().seek(get().position + delta);
    },

    setVolume: (volume) => {
      const value = Math.max(0, Math.min(1, volume));
      const wasMuted = get().muted;
      set({ volume: value, muted: false });
      void api.playerSetVolume(value);
      if (wasMuted) void api.playerSetMute(false);
    },

    toggleMute: () => {
      const muted = !get().muted;
      set({ muted });
      void api.playerSetMute(muted);
    },

    setShuffle: (shuffle) => {
      const state = get();
      if (shuffle === state.shuffle) return;

      const current = state.queue[state.currentIndex] ?? null;

      if (shuffle) {
        const rest = state.queue.filter((_, i) => i !== state.currentIndex);
        shuffleArray(rest);
        const queue = current ? [current, ...rest] : rest;
        set({ shuffle: true, queue, currentIndex: 0 });
      } else {
        const base = [...state.baseQueue];
        let index = current
          ? findQueueIndex(base, current.queueId)
          : 0;
        if (index < 0) index = current ? findSongIndex(base, current) : 0;
        if (index < 0) {
          if (current) {
            base.push(current);
            index = base.length - 1;
          } else {
            index = 0;
          }
        }
        set({
          shuffle: false,
          queue: base,
          currentIndex: Math.max(0, index),
        });
      }

      void api.setPlaybackModes(shuffle, get().repeat);
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    cycleRepeat: () => {
      const order: RepeatMode[] = ["off", "all", "one"];
      const current = get().repeat;
      const next = order[(order.indexOf(current) + 1) % order.length];
      get().setRepeat(next);
    },

    setRepeat: (repeat) => {
      set({ repeat });
      void api.setPlaybackModes(get().shuffle, repeat);
      scheduleSessionSave(get);
      get().preloadNext();
    },

    playSongs: (songs, startIndex = 0) => {
      if (!songs.length) return;
      stopRadio();
      const { shuffle } = get();
      const entries = songs.map(withQueueId);
      let queue = [...entries];
      let index = Math.max(0, Math.min(startIndex, entries.length - 1));

      if (shuffle && entries.length > 1) {
        const first = entries[index];
        const rest = entries.filter((_, i) => i !== index);
        shuffleArray(rest);
        queue = [first, ...rest];
        index = 0;
      }

      set({
        queue,
        baseQueue: entries.map((song) => ({ ...song })),
        currentIndex: index,
      });
      loadIndex(index);
    },

    startRadio: async (seed, initialCandidates, options = {}) => {
      stopRadio();
      const token = radioRequestToken;
      radioSeenIds = new Set([seed.id]);
      radioFetchToken = token;
      set({ radioActive: true, radioLoading: true });
      try {
        const candidates =
          initialCandidates ??
          (await api.getSimilarSongs(seed.id, RADIO_BATCH_SIZE));
        if (token !== radioRequestToken) return false;
        const additions = selectRadioTracks(
          candidates,
          radioSeenIds,
          RADIO_BATCH_SIZE,
        );
        if (!additions.length) {
          set({ radioActive: false, radioLoading: false });
          return false;
        }
        const mix = [seed, ...additions];
        for (const song of mix) radioSeenIds.add(song.id);
        if (options.shuffle) {
          get().playShuffled(mix);
        } else {
          const startIndex = options.startIndex ?? 0;
          get().playSongs(mix, Math.max(0, Math.min(startIndex, mix.length - 1)));
        }
        radioSeenIds = new Set(mix.map((song) => song.id));
        set({ radioActive: true, radioLoading: false });
        return true;
      } catch {
        if (token === radioRequestToken) {
          set({ radioActive: false, radioLoading: false });
        }
        return false;
      } finally {
        if (radioFetchToken === token) radioFetchToken = null;
      }
    },

    stopRadio: () => stopRadio(),

    playShuffled: (songs, startIndex) => {
      if (!songs.length) return;
      stopRadio();
      const entries = songs.map(withQueueId);
      let queue: Song[];
      if (startIndex == null) {
        queue = [...entries];
        shuffleArray(queue);
      } else {
        const index = Math.max(0, Math.min(startIndex, entries.length - 1));
        const first = entries[index];
        const rest = entries.filter((_, i) => i !== index);
        shuffleArray(rest);
        queue = [first, ...rest];
      }
      set({
        shuffle: true,
        queue,
        baseQueue: entries.map((song) => ({ ...song })),
        currentIndex: 0,
      });
      void api.setPlaybackModes(true, get().repeat);
      loadIndex(0);
    },

    playIndex: (index) => loadIndex(index),

    playNext: (song) => {
      const { queue, baseQueue, currentIndex } = get();
      const entry = withQueueId(song);
      if (!queue.length) {
        set({
          queue: [entry],
          baseQueue: [{ ...entry }],
          currentIndex: 0,
        });
        scheduleSessionSave(get);
        get().preloadNext();
        return;
      }
      const nextQueue = [...queue];
      nextQueue.splice(currentIndex + 1, 0, entry);
      const nextBase = [...baseQueue];
      const current = queue[currentIndex];
      let baseIndex = findQueueIndex(nextBase, current?.queueId);
      if (baseIndex < 0 && current) baseIndex = findSongIndex(nextBase, current);
      const insertAt = baseIndex >= 0 ? baseIndex + 1 : nextBase.length;
      nextBase.splice(insertAt, 0, { ...entry });
      set({ queue: nextQueue, baseQueue: nextBase });
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    addToQueue: (song) => {
      const { queue, baseQueue } = get();
      const entry = withQueueId(song);
      set({
        queue: [...queue, entry],
        baseQueue: [...baseQueue, { ...entry }],
      });
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    addManyToQueue: (songs) => {
      if (!songs.length) return;
      const { queue, baseQueue } = get();
      const entries = songs.map(withQueueId);
      set({
        queue: [...queue, ...entries],
        baseQueue: [...baseQueue, ...entries.map((entry) => ({ ...entry }))],
      });
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    removeFromQueue: (index) => {
      const { queue, baseQueue, currentIndex } = get();
      if (index < 0 || index >= queue.length) return;
      const removed = queue[index];
      const nextQueue = queue.filter((_, i) => i !== index);
      const nextBase = [...baseQueue];
      let baseIndex = findQueueIndex(nextBase, removed?.queueId);
      if (baseIndex < 0 && removed) baseIndex = findSongIndex(nextBase, removed);
      if (baseIndex >= 0) nextBase.splice(baseIndex, 1);

      let nextIndex = currentIndex;
      if (index < currentIndex) nextIndex = currentIndex - 1;
      else if (index === currentIndex) nextIndex = Math.min(index, nextQueue.length - 1);

      if (!nextQueue.length) {
        cancelScheduledSessionSave();
        void api.clearPlayerSession().catch(() => {});
        void api.playerClearPreload().catch(() => {});
        set({
          queue: [],
          baseQueue: nextBase,
          currentIndex: 0,
          track: null,
          restoredPosition: null,
        });
        get().stop();
        return;
      }

      set({
        queue: nextQueue,
        baseQueue: nextBase,
        currentIndex: Math.max(0, nextIndex),
      });
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();

      if (index === currentIndex) {
        loadIndex(Math.min(index, nextQueue.length - 1));
      }
    },

    moveInQueue: (from, to) => {
      const { queue, baseQueue, currentIndex, shuffle } = get();
      if (
        from === to ||
        from < 0 ||
        to < 0 ||
        from >= queue.length ||
        to >= queue.length
      ) {
        return;
      }

      const nextQueue = [...queue];
      const [item] = nextQueue.splice(from, 1);
      nextQueue.splice(to, 0, item);

      let nextIndex = currentIndex;
      if (from === currentIndex) nextIndex = to;
      else if (from < currentIndex && to >= currentIndex) nextIndex -= 1;
      else if (from > currentIndex && to <= currentIndex) nextIndex += 1;

      if (!shuffle) {
        set({
          queue: nextQueue,
          baseQueue: nextQueue.map((song) => ({ ...song })),
          currentIndex: nextIndex,
        });
      } else {
        set({ queue: nextQueue, baseQueue, currentIndex: nextIndex });
      }
      scheduleSessionSave(get);
      syncAutoReplayGain(get);
      get().preloadNext();
    },

    clearQueue: () => {
      stopRadio();
      loadToken += 1;
      maybeSubmitScrobble();
      cancelScheduledSessionSave();
      void api.clearPlayerSession().catch(() => {});
      void api.playerClearPreload().catch(() => {});
      set({
        queue: [],
        baseQueue: [],
        currentIndex: 0,
        track: null,
        status: "stopped",
        position: 0,
        duration: 0,
        restoredPosition: null,
      });
      void api.playerStop();
    },

    startForYouRadio: async (mode, initialSongs, options = {}) => {
      stopRadio();
      const token = radioRequestToken;
      radioFetchToken = token;
      set({ radioActive: true, radioLoading: true, forYouMode: mode });
      try {
        let mix: Song[];
        if (initialSongs && initialSongs.length > 0) {
          mix = selectRadioTracks(initialSongs, new Set(), FOR_YOU_BATCH_SIZE);
        } else {
          const res = await api.getForYouRadio(
            {
              mode,
              limit: FOR_YOU_BATCH_SIZE,
              localHour: new Date().getHours(),
              seedOffset: Date.now(),
            },
            false,
            useEmbeddings.getState().mlEmbeddingsEnabled,
          );
          if (token !== radioRequestToken) return false;
          mix = selectRadioTracks(
            res.tracks.map((item) => item.song),
            new Set(),
            FOR_YOU_BATCH_SIZE,
          );
        }
        if (!mix.length) {
          set({ radioActive: false, radioLoading: false, forYouMode: null });
          return false;
        }
        const startIdx =
          options.startIndex != null
            ? Math.max(0, Math.min(options.startIndex, mix.length - 1))
            : 0;
        if (options.shuffle) {
          get().playShuffled(mix, options.startIndex);
        } else {
          get().playSongs(mix, startIdx);
        }
        radioSeenIds = new Set(mix.map((song) => song.id));
        radioSkippedIds = new Set();
        radioLikedIds = new Set();
        radioRecentIds = [];
        radioForYouActive = true;
        set({ radioActive: true, radioLoading: false, forYouMode: mode });
        return true;
      } catch {
        if (token === radioRequestToken) {
          radioForYouActive = false;
          set({ radioActive: false, radioLoading: false, forYouMode: null });
        }
        return false;
      } finally {
        if (radioFetchToken === token) radioFetchToken = null;
      }
    },

    noteRadioLike: (songId) => {
      if (radioForYouActive && songId) {
        radioLikedIds.add(songId);
      }
    },

    setNowPlayingOpen: (open) =>
      set(
        open
          ? { nowPlayingOpen: true, queueOpen: false }
          : { nowPlayingOpen: false },
      ),
    setQueueOpen: (open) => set({ queueOpen: open }),

    clearError: () => set({ error: null }),

    flushListen: () => maybeSubmitScrobble(),

    init: async () => {
      try {
        const snapshot = await api.getPlayerState();
        get().applySnapshot(snapshot);
      } catch {
        /* backend not ready */
      }
    },
  };
});
