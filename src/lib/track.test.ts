import { describe, expect, it } from "vitest";

import { songToTrack, sortAlbumSongs } from "./track";
import type { Song } from "./types";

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

describe("sortAlbumSongs", () => {
  const song = (title: string, extra: Partial<Song> = {}): Song => ({
    id: `id-${title}-${extra.artist ?? ""}`,
    title,
    ...extra,
  });

  it("sorts untagged albums by title instead of the server's artist order", () => {
    // Order Navidrome returns for an album without track numbers.
    const sorted = sortAlbumSongs([
      song("Wish Me Well", { artist: "Juice WRLD" }),
      song("Black Out", { artist: "Juice WRLD & G Herbo" }),
      song("Hard Work Pays Off", { artist: "Juice WRLD" }),
    ]);

    expect(sorted.map((item) => item.title)).toEqual([
      "Black Out",
      "Hard Work Pays Off",
      "Wish Me Well",
    ]);
  });

  it("keeps track numbers when the album has them", () => {
    const sorted = sortAlbumSongs([
      song("Ten", { track: 10 }),
      song("Two", { track: 2 }),
      song("One", { track: 1 }),
    ]);

    expect(sorted.map((item) => item.title)).toEqual(["One", "Two", "Ten"]);
  });

  it("orders discs first, then tracks, then untagged songs", () => {
    const sorted = sortAlbumSongs([
      song("Disc 2 second", { discNumber: 2, track: 2 }),
      song("Untagged", { discNumber: 1 }),
      song("Disc 1 second", { discNumber: 1, track: 2 }),
      song("Disc 2 first", { discNumber: 2, track: 1 }),
      song("Disc 1 first", { discNumber: 1, track: 1 }),
    ]);

    expect(sorted.map((item) => item.title)).toEqual([
      "Disc 1 first",
      "Disc 1 second",
      "Untagged",
      "Disc 2 first",
      "Disc 2 second",
    ]);
  });

  it("compares titles case-insensitively with natural number ordering", () => {
    const sorted = sortAlbumSongs([
      song("Track 10"),
      song("track 2"),
      song("Another"),
    ]);

    expect(sorted.map((item) => item.title)).toEqual([
      "Another",
      "track 2",
      "Track 10",
    ]);
  });

  it("does not mutate the input array", () => {
    const songs = [song("B", { track: 2 }), song("A", { track: 1 })];
    sortAlbumSongs(songs);

    expect(songs.map((item) => item.title)).toEqual(["B", "A"]);
  });
});
