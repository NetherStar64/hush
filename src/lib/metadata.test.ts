import { describe, expect, it } from "vitest";

import {
  formatBytes,
  formatChannels,
  formatGainDb,
  formatItemDate,
  formatPeak,
  groupCredits,
} from "./metadata";

describe("metadata formatting helpers", () => {
  it("groups and prioritizes mastering, mixing, and production credits", () => {
    const groups = groupCredits([
      { role: "performer", artist: { name: "David Gilmour" } },
      { role: "engineer", subRole: "mastering", artist: { name: "Doug Sax" } },
      { role: "producer", artist: { id: "p1", name: "Pink Floyd" } },
      { role: "mixer", artist: { name: "Alan Parsons" } },
      { role: "producer", artist: { name: "Pink Floyd" } }, // duplicate
    ]);

    expect(groups.map((g) => g.roleLabel)).toEqual([
      "Mastering Engineer",
      "Mixing Engineer",
      "Producer",
      "Performer",
    ]);
    expect(groups[2].entries).toEqual([{ name: "Pink Floyd", artistId: "p1" }]);
  });

  it("splits and deduplicates combined multi-person credit strings", () => {
    const groups = groupCredits([
      { role: "composer", artist: { id: "c1", name: "Alice & Bob" } },
      { role: "composer", artist: { id: "c2", name: "Alice, Charlie & Bob" } },
    ]);
    expect(groups).toHaveLength(1);
    expect(groups[0].entries.map((e) => e.name)).toEqual([
      "Alice",
      "Bob",
      "Charlie",
    ]);
  });

  it("formats channels, ReplayGain values, peaks, dates, and sizes", () => {
    expect(formatChannels(2)).toBe("2 ch (Stereo)");
    expect(formatChannels(1)).toBe("1 ch (Mono)");
    expect(formatChannels(6)).toBe("6 ch (5.1)");

    expect(formatGainDb(-7.42)).toBe("-7.42 dB");
    expect(formatGainDb(1.2)).toBe("+1.20 dB");

    expect(formatPeak(1.0)).toBe("1.0000 (0.00 dBFS)");
    expect(formatPeak(0.5)).toBe("0.5000 (-6.02 dBFS)");

    expect(formatItemDate({ year: 1973, month: 3, day: 1 })).toBe("1973-03-01");
    expect(formatItemDate({ year: 2011 })).toBe("2011");

    expect(formatBytes(45 * 1024 * 1024)).toBe("45.0 MB");
  });
});
