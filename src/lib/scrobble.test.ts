import { describe, expect, it } from "vitest";

import { ScrobbleClock } from "./scrobble";

describe("ScrobbleClock", () => {
  it("counts only playing time", () => {
    const clock = new ScrobbleClock();
    clock.begin("track-1", 0);
    clock.pause(20_000);
    clock.resume(120_000);
    clock.pause(130_000);

    expect(clock.stop(130_000)).toEqual({
      id: "track-1",
      elapsedMs: 30_000,
    });
  });

  it("starts a new track by finishing the previous one", () => {
    const clock = new ScrobbleClock();
    clock.begin("track-1", 0);
    clock.begin("track-2", 40_000);
    clock.pause(45_000);
    expect(clock.stop(45_000)).toEqual({
      id: "track-2",
      elapsedMs: 5_000,
    });
  });

  it("returns nothing when no track is active", () => {
    const clock = new ScrobbleClock();
    clock.pause(10);
    clock.resume(20);
    expect(clock.stop(30)).toBeNull();
  });
});
