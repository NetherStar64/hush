import { describe, expect, it } from "vitest";

import { selectRadioTracks, shouldExtendRadio } from "./radio";
import type { Song } from "./types";

const song = (id: string): Song => ({ id, title: id });

describe("radio queue planning", () => {
  it("filters seen and duplicate candidates while preserving server order", () => {
    expect(
      selectRadioTracks(
        [song("seen"), song("next"), song("next"), song("later")],
        new Set(["seen"]),
      ).map((track) => track.id),
    ).toEqual(["next", "later"]);
  });

  it("requests more recommendations near the end of the queue", () => {
    expect(shouldExtendRadio(10, 6)).toBe(true);
    expect(shouldExtendRadio(10, 5)).toBe(false);
    expect(shouldExtendRadio(0, 0)).toBe(false);
  });
});
