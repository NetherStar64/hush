import { describe, expect, it } from "vitest";

import { offlineTrackToSong } from "./offline";
import type { OfflineTrack } from "./types";

const download: OfflineTrack = {
  id: "track-1",
  title: "Signal",
  artist: "Demo Artist",
  album: "First Album",
  coverArt: "cover-1",
  duration: 183,
  format: "flac",
  bytes: 42,
  downloadedAt: 1,
};

describe("offline queue metadata", () => {
  it("converts persisted downloads into queueable songs", () => {
    expect(offlineTrackToSong(download)).toMatchObject({
      id: "track-1",
      title: "Signal",
      artist: "Demo Artist",
      album: "First Album",
      coverArt: "cover-1",
      duration: 183,
      suffix: "flac",
    });
  });

  it("omits optional metadata that was not captured at download time", () => {
    expect(
      offlineTrackToSong({ ...download, artist: null, album: null, format: null }),
    ).toEqual({ id: "track-1", title: "Signal", duration: 183, coverArt: "cover-1" });
  });
});
