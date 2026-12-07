import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import type { OfflineTrack, TrackInfo } from "../lib/types";
import { useOffline } from "./offline";

const track: TrackInfo = {
  id: "track-1",
  title: "Quiet Signal",
  artist: "Demo Artist",
};

const savedTrack: OfflineTrack = {
  id: track.id,
  title: track.title,
  artist: track.artist,
  bytes: 1024,
  downloadedAt: 1,
};

describe("offline download recovery", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation((command: string) => {
      if (command === "list_offline_tracks") return Promise.resolve([savedTrack]);
      if (command === "offline_cache_info") return Promise.resolve({ count: 1, bytes: 1024 });
      return Promise.resolve(undefined);
    });
    vi.stubGlobal("window", {
      setTimeout: vi.fn(() => 1),
      clearTimeout: vi.fn(),
    });
    useOffline.setState({
      tracks: [],
      info: { count: 0, bytes: 0 },
      loading: false,
      downloading: {},
      failures: {},
      loadError: null,
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("retains a failed track for a user-triggered retry", async () => {
    let failDownload = true;
    invokeMock.mockImplementation((command: string) => {
      if (command === "download_track") {
        return failDownload
          ? Promise.reject(new Error("network unavailable"))
          : Promise.resolve(savedTrack);
      }
      if (command === "list_offline_tracks") return Promise.resolve([savedTrack]);
      if (command === "offline_cache_info") return Promise.resolve({ count: 1, bytes: 1024 });
      return Promise.resolve(undefined);
    });

    await useOffline.getState().download(track);
    expect(useOffline.getState().failures[track.id]).toMatchObject({
      track,
      error: "Error: network unavailable",
    });
    expect(useOffline.getState().downloading).toEqual({});

    failDownload = false;
    await useOffline.getState().download(useOffline.getState().failures[track.id].track);
    expect(useOffline.getState().failures).toEqual({});
    expect(useOffline.getState().tracks).toEqual([savedTrack]);
    expect(useOffline.getState().info).toEqual({ count: 1, bytes: 1024 });
  });

  it("preserves the track metadata when progress events arrive", () => {
    useOffline.setState({ downloading: { [track.id]: { track, downloaded: 0, total: 0 } } });

    useOffline.getState().setProgress({
      trackId: track.id,
      downloaded: 512,
      total: 1024,
    });

    expect(useOffline.getState().downloading[track.id]).toEqual({
      track,
      downloaded: 512,
      total: 1024,
    });
  });

  it("can request cancellation of an in-flight transfer", async () => {
    await useOffline.getState().cancel(track.id);
    expect(invokeMock).toHaveBeenCalledWith("cancel_offline_download", { id: track.id });
  });
});
