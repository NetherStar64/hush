import { describe, expect, it } from "vitest";

import { resolveAutoReplayGain } from "./replaygain";
import type { Song } from "./types";

function makeSong(overrides: Partial<Song> & { id: string }): Song {
  return {
    title: overrides.id,
    ...overrides,
  };
}

describe("resolveAutoReplayGain", () => {
  const albumQueue: Song[] = [
    makeSong({ id: "a1", albumId: "alb-1", discNumber: 1, track: 1 }),
    makeSong({ id: "a2", albumId: "alb-1", discNumber: 1, track: 2 }),
    makeSong({ id: "a3", albumId: "alb-1", discNumber: 1, track: 3 }),
  ];

  it("uses album gain for sequential tracks from the same album", () => {
    expect(resolveAutoReplayGain(albumQueue, 0, false)).toBe("album");
    expect(resolveAutoReplayGain(albumQueue, 1, false)).toBe("album");
    expect(resolveAutoReplayGain(albumQueue, 2, false)).toBe("album");
  });

  it("switches to track gain when shuffle is enabled", () => {
    expect(resolveAutoReplayGain(albumQueue, 0, true)).toBe("track");
    expect(resolveAutoReplayGain(albumQueue, 1, true)).toBe("track");
  });

  it("uses track gain for mixed playlists", () => {
    const playlist: Song[] = [
      makeSong({ id: "s1", albumId: "alb-1", track: 1 }),
      makeSong({ id: "s2", albumId: "alb-2", track: 4 }),
      makeSong({ id: "s3", albumId: "alb-3", track: 2 }),
    ];
    expect(resolveAutoReplayGain(playlist, 0, false)).toBe("track");
    expect(resolveAutoReplayGain(playlist, 1, false)).toBe("track");
    expect(resolveAutoReplayGain(playlist, 2, false)).toBe("track");
  });

  it("uses track gain for a single standalone track", () => {
    const single = [makeSong({ id: "s1", albumId: "alb-1", track: 1 })];
    expect(resolveAutoReplayGain(single, 0, false)).toBe("track");
  });

  it("handles multi-disc albums sequentially", () => {
    const multiDisc: Song[] = [
      makeSong({ id: "d1t10", albumId: "alb-m", discNumber: 1, track: 10 }),
      makeSong({ id: "d2t1", albumId: "alb-m", discNumber: 2, track: 1 }),
    ];
    expect(resolveAutoReplayGain(multiDisc, 0, false)).toBe("album");
    expect(resolveAutoReplayGain(multiDisc, 1, false)).toBe("album");
  });

  it("uses track gain when same-album tracks are in reverse order", () => {
    const reversed: Song[] = [
      makeSong({ id: "a3", albumId: "alb-1", track: 3 }),
      makeSong({ id: "a2", albumId: "alb-1", track: 2 }),
    ];
    expect(resolveAutoReplayGain(reversed, 0, false)).toBe("track");
    expect(resolveAutoReplayGain(reversed, 1, false)).toBe("track");
  });

  it("falls back to album name + artist when albumId is absent", () => {
    const byName: Song[] = [
      makeSong({ id: "n1", album: "Kind of Blue", artist: "Miles Davis" }),
      makeSong({ id: "n2", album: "Kind of Blue", artist: "Miles Davis" }),
    ];
    expect(resolveAutoReplayGain(byName, 0, false)).toBe("album");
    expect(resolveAutoReplayGain(byName, 1, false)).toBe("album");
  });
});
