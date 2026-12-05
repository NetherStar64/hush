import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.hoisted(() => vi.fn());
const listenMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@tauri-apps/api/event", () => ({ listen: listenMock }));

import { api, subscribePlayerEvents } from "./ipc";
import type { Song, TrackInfo } from "./types";
import { usePlayer } from "../store/player";

const firstSong: Song = {
  id: "track-1",
  title: "Signal",
  artist: "Demo Artist",
  artistId: "artist-1",
  album: "First Album",
  albumId: "album-1",
  coverArt: "cover-1",
  duration: 183,
  suffix: "flac",
};

const secondSong: Song = {
  ...firstSong,
  id: "track-2",
  title: "Afterglow",
};

const thirdSong: Song = {
  ...firstSong,
  id: "track-3",
  title: "Blue Hour",
};

describe("frontend player IPC flow", () => {
  const eventHandlers = new Map<string, (event: { payload: unknown }) => void>();
  const unlisteners: ReturnType<typeof vi.fn>[] = [];

  beforeEach(() => {
    eventHandlers.clear();
    unlisteners.length = 0;
    invokeMock.mockReset();
    invokeMock.mockImplementation((command: string) =>
      Promise.resolve(command === "get_song" ? firstSong : undefined),
    );
    listenMock.mockReset();
    listenMock.mockImplementation(
      (event: string, handler: (event: { payload: unknown }) => void) => {
        eventHandlers.set(event, handler);
        const unlisten = vi.fn(() => eventHandlers.delete(event));
        unlisteners.push(unlisten);
        return Promise.resolve(unlisten);
      },
    );
    vi.stubGlobal("window", {
      setTimeout: vi.fn(() => 1),
      clearTimeout: vi.fn(),
    });
    usePlayer.setState({
      status: "stopped",
      position: 0,
      duration: 0,
      buffering: false,
      track: null,
      queue: [],
      baseQueue: [],
      currentIndex: 0,
      shuffle: false,
      repeat: "off",
      error: null,
      restoredPosition: null,
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("loads a server song, starts playback, and applies Rust player events", async () => {
    const fetchedSong = await api.getSong("track-1");
    expect(invokeMock).toHaveBeenCalledWith("get_song", { id: "track-1" });

    const unsubscribe = subscribePlayerEvents({
      state: (snapshot) => usePlayer.getState().applySnapshot(snapshot),
      position: (event) =>
        usePlayer.getState().applyPosition(event.position, event.duration),
      track: (track) => usePlayer.getState().onTrack(track),
      advanced: (event) => usePlayer.getState().onAdvanced(event.trackId),
    });

    usePlayer.getState().playSongs([fetchedSong, secondSong, thirdSong]);
    const playerLoad = invokeMock.mock.calls.find(([command]) => command === "player_load");
    expect(playerLoad).toBeDefined();
    expect(playerLoad?.[1]).toMatchObject({
      track: {
        id: "track-1",
        title: "Signal",
        artistId: "artist-1",
        albumId: "album-1",
        format: "flac",
      },
      startPosition: 0,
    });
    expect(usePlayer.getState()).toMatchObject({
      status: "playing",
      buffering: true,
      currentIndex: 0,
      track: { id: "track-1" },
    });

    const enrichedTrack: TrackInfo = {
      id: "track-1",
      title: "Signal",
      artist: "Demo Artist",
      album: "First Album",
      coverUrl: "hushimg://localhost/cover/600/636f7665722d31",
      server: "Test library",
      duration: 183,
    };
    eventHandlers.get("player://state")?.({
      payload: {
        status: "playing",
        position: 0,
        duration: 183,
        volume: 0.8,
        muted: false,
        replaygain: "off",
        buffering: false,
        track: enrichedTrack,
      },
    });
    eventHandlers.get("hush://track")?.({ payload: enrichedTrack });
    eventHandlers.get("player://position")?.({
      payload: { position: 24, duration: 183 },
    });

    expect(usePlayer.getState()).toMatchObject({
      status: "playing",
      buffering: false,
      position: 24,
      duration: 183,
      track: { id: "track-1", coverUrl: enrichedTrack.coverUrl },
    });

    await vi.waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("player_preload", {
        track: expect.objectContaining({ id: "track-2", title: "Afterglow" }),
      });
    });

    eventHandlers.get("player://advanced")?.({ payload: { trackId: "track-2" } });
    expect(usePlayer.getState()).toMatchObject({
      currentIndex: 1,
      position: 0,
      status: "playing",
      buffering: false,
      track: { id: "track-2", title: "Afterglow" },
    });

    await vi.waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("player_preload", {
        track: expect.objectContaining({ id: "track-3", title: "Blue Hour" }),
      });
    });

    unsubscribe();
    await Promise.resolve();
    for (const unlisten of unlisteners) expect(unlisten).toHaveBeenCalledOnce();
    expect(eventHandlers.size).toBe(0);
  });
});
