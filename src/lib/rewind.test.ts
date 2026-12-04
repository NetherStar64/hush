import { describe, expect, it } from "vitest";

import {
  formatListenTime,
  formatListenTimeLong,
  listeningDays,
  percentOf,
  rewindArchetype,
} from "./rewind";
import type { RewindStats } from "./types";

function makeStats(overrides: Partial<RewindStats> = {}): RewindStats {
  return {
    year: 2025,
    availableYears: [2025],
    totalMs: 3_600_000,
    totalPlays: 10,
    uniqueTracks: 20,
    uniqueArtists: 10,
    uniqueAlbums: 5,
    newArtists: 2,
    hasPriorHistory: true,
    topTracks: [],
    topArtists: [],
    topAlbums: [],
    topGenres: [],
    genreTotalMs: 0,
    months: new Array(12).fill(0),
    hours: new Array(24).fill(0),
    weekdays: new Array(7).fill(0),
    busiestDay: null,
    longestStreak: 0,
    daysListened: 0,
    firstPlayAt: null,
    lastPlayAt: null,
    ...overrides,
  };
}

describe("formatListenTime", () => {
  it("handles empty and sub-minute durations", () => {
    expect(formatListenTime(0)).toBe("0 min");
    expect(formatListenTime(-10)).toBe("0 min");
    expect(formatListenTime(1_000)).toBe("<1 min");
  });

  it("formats minutes and hours", () => {
    expect(formatListenTime(42 * 60_000)).toBe("42 min");
    expect(formatListenTime(60 * 60_000)).toBe("1 hr");
    expect(formatListenTime((3 * 60 + 12) * 60_000)).toBe("3 hr 12 min");
  });

  it("drops the minutes part for very large totals", () => {
    const expected = `${new Intl.NumberFormat().format(1_204)} hr`;
    expect(formatListenTime((1_204 * 60 + 25) * 60_000)).toBe(expected);
  });
});

describe("formatListenTimeLong", () => {
  it("uses singular and plural units", () => {
    expect(formatListenTimeLong(0)).toBe("0 minutes");
    expect(formatListenTimeLong(20_000)).toBe("<1 minute");
    expect(formatListenTimeLong(60_000)).toBe("1 minute");
    expect(formatListenTimeLong(42 * 60_000)).toBe("42 minutes");
    expect(formatListenTimeLong(60 * 60_000)).toBe("1 hour");
    expect(formatListenTimeLong(412 * 60 * 60_000)).toBe("412 hours");
  });
});

describe("listeningDays", () => {
  it("rounds to whole days", () => {
    expect(listeningDays(0)).toBe(0);
    expect(listeningDays(60_000)).toBe(0);
    expect(listeningDays(86_400_000 * 3)).toBe(3);
  });
});

describe("percentOf", () => {
  it("clamps and guards against a zero total", () => {
    expect(percentOf(25, 100)).toBe(25);
    expect(percentOf(200, 100)).toBe(100);
    expect(percentOf(10, 0)).toBe(0);
    expect(percentOf(Number.NaN, 100)).toBe(0);
  });
});

describe("rewindArchetype", () => {
  it("describes an empty year", () => {
    const archetype = rewindArchetype(makeStats({ totalMs: 0 }));
    expect(archetype.title).toBe("A quiet year");
  });

  it("detects a night owl", () => {
    const hours = new Array(24).fill(1);
    hours[23] = 1000;
    const archetype = rewindArchetype(
      makeStats({
        hours,
        topArtists: [
          { name: "Low Light", id: "a", coverArt: "", plays: 5, ms: 900 },
        ],
      }),
    );
    expect(archetype.title).toBe("Night owl");
    expect(archetype.text).toContain("Low Light");
  });

  it("detects an early bird", () => {
    const hours = new Array(24).fill(1);
    hours[7] = 1000;
    const archetype = rewindArchetype(
      makeStats({
        hours,
        topTracks: [
          {
            id: "t",
            title: "Morning Light",
            artist: "Dawn",
            album: "",
            albumId: "",
            artistId: "",
            coverArt: "",
            genre: "",
            plays: 4,
            ms: 800,
          },
        ],
      }),
    );
    expect(archetype.title).toBe("Early bird");
    expect(archetype.text).toContain("Morning Light");
  });

  it("detects an explorer when most artists were new", () => {
    const hours = new Array(24).fill(1);
    hours[12] = 1000;
    const archetype = rewindArchetype(
      makeStats({ hours, uniqueArtists: 10, newArtists: 6 }),
    );
    expect(archetype.title).toBe("Explorer");
    expect(archetype.text).toContain("6 of the 10");
  });

  it("does not call the first year of history an explorer", () => {
    const hours = new Array(24).fill(1);
    hours[12] = 1000;
    const archetype = rewindArchetype(
      makeStats({
        hours,
        hasPriorHistory: false,
        uniqueArtists: 10,
        newArtists: 10,
        topGenres: [{ name: "Jazz", plays: 10, ms: 10_000 }],
      }),
    );
    expect(archetype.title).not.toBe("Explorer");
  });

  it("detects a genre devotee", () => {
    const hours = new Array(24).fill(1);
    hours[12] = 1000;
    const archetype = rewindArchetype(
      makeStats({
        hours,
        newArtists: 1,
        topGenres: [
          { name: "Jazz", plays: 8, ms: 8000 },
          { name: "Pop", plays: 2, ms: 1000 },
        ],
      }),
    );
    expect(archetype.title).toBe("Jazz devotee");
  });

  it("falls back to a steady listener", () => {
    const hours = new Array(24).fill(1);
    hours[12] = 1000;
    const archetype = rewindArchetype(
      makeStats({
        hours,
        newArtists: 1,
        topGenres: [
          { name: "Jazz", plays: 3, ms: 3000 },
          { name: "Pop", plays: 3, ms: 3000 },
          { name: "Rock", plays: 4, ms: 4000 },
        ],
      }),
    );
    expect(archetype.title).toBe("Steady listener");
  });
});
