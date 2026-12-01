import { describe, expect, it } from "vitest";

import { songToTrack } from "./track";

describe("songToTrack", () => {
  it("maps playback metadata without leaking the queue identity", () => {
    const track = songToTrack({
      id: "song-1",
      title: "Night",
      artist: "Artist",
      album: "Album",
      albumId: "album-1",
      artistId: "artist-1",
      coverArt: "cover-1",
      duration: 204,
      suffix: "flac",
      bitRate: 1000,
      queueId: "queue-1",
    });

    expect(track).toMatchObject({
      id: "song-1",
      title: "Night",
      artist: "Artist",
      albumId: "album-1",
      format: "flac",
      duration: 204,
    });
    expect("queueId" in track).toBe(false);
  });
});
