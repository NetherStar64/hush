import { describe, expect, it } from "vitest";

import {
  buildPreparedItems,
  getSweepGradientPosition,
  type LineSweep,
  type SweepWordInput,
  updateLineSweep,
} from "./lyricsEngine";
import type { LyricLine } from "./types";

describe("lyricsEngine — pause bleed & syllable accent", () => {
  it("does not bleed sweep into the next syllable during a pause", () => {
    const sweep: LineSweep = {
      fade: 30,
      spans: [
        {
          x: 0,
          w: 60,
          letterX: null,
          letterW: null,
          reach: 0.25,
          rowStart: true,
          rowEnd: false,
        },
        {
          x: 68,
          w: 60,
          letterX: null,
          letterW: null,
          reach: 1,
          rowStart: false,
          rowEnd: true,
        },
      ],
      edges: [-Infinity, -Infinity],
    };

    const words: SweepWordInput[] = [
      { el: {} as HTMLElement, startMs: 0, endMs: 400, wordLetters: 4 },
      // 350ms pause before next word
      { el: {} as HTMLElement, startMs: 750, endMs: 1200, wordLetters: 4 },
    ];

    // Mid-pause at 550ms: first word fully lit, second word completely unlit
    updateLineSweep(sweep, words, 550);
    const firstGrad = getSweepGradientPosition(sweep.edges[0], 0, 60, 30);
    const secondGrad = getSweepGradientPosition(sweep.edges[1], 68, 60, 30);

    expect(firstGrad).toBe(100);
    expect(sweep.edges[1]).toBe(-Infinity);
    expect(secondGrad).toBe(-50);
  });

  it("accents an individual held syllable instead of the entire word", () => {
    const lines: LyricLine[] = [
      {
        startMs: 1000,
        endMs: 2500,
        text: "forever",
        syllables: [
          { startMs: 1000, endMs: 1180, text: "for" },
          { startMs: 1180, endMs: 1360, text: "ev" },
          { startMs: 1360, endMs: 2400, text: "er" },
        ],
      },
    ];

    const { items } = buildPreparedItems(lines, 10, false);
    const line = items.find((i) => i.kind === "line");
    expect(line && line.kind === "line").toBe(true);
    if (!line || line.kind !== "line") return;

    const words = line.flatWords ?? [];
    expect(words).toHaveLength(3);
    expect(words[0].letters).toBeUndefined();
    expect(words[1].letters).toBeUndefined();
    expect(words[2].letters).toBeDefined();
    expect(words[2].letters?.map((l) => l.char).join("")).toBe("er");
  });
});
