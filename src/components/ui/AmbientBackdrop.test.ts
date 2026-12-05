import { describe, expect, it } from "vitest";

import {
  buildGammaSmoothBlobGradient,
  extractPaletteFromPixels,
} from "./AmbientBackdrop";

function makeSolidPixels(
  count: number,
  r: number,
  g: number,
  b: number,
): Uint8ClampedArray {
  const data = new Uint8ClampedArray(count * 4);
  for (let i = 0; i < count; i += 1) {
    data[i * 4] = r;
    data[i * 4 + 1] = g;
    data[i * 4 + 2] = b;
    data[i * 4 + 3] = 255;
  }
  return data;
}

function isNeutral([r, g, b]: [number, number, number]): boolean {
  return Math.abs(r - g) < 0.005 && Math.abs(g - b) < 0.005;
}

describe("extractPaletteFromPixels", () => {
  it("returns a greyscale palette for a pure monochrome cover", () => {
    const pixels = makeSolidPixels(1024, 90, 90, 90);
    const palette = extractPaletteFromPixels(pixels);
    expect(palette).toHaveLength(4);
    for (const color of palette) {
      expect(isNeutral(color)).toBe(true);
    }
    // Shades should have contrast from highlight down to deep charcoal
    expect(palette[0][0]).toBeGreaterThan(palette[3][0]);
  });

  it("ignores tiny colored specks on a monochrome cover", () => {
    const pixels = makeSolidPixels(1024, 40, 40, 40);
    // 5 bright green pixels (< 0.5% of image)
    for (let i = 0; i < 5; i += 1) {
      pixels[i * 4] = 20;
      pixels[i * 4 + 1] = 220;
      pixels[i * 4 + 2] = 40;
    }
    const palette = extractPaletteFromPixels(pixels);
    for (const color of palette) {
      expect(isNeutral(color)).toBe(true);
    }
  });

  it("pairs a single accent on a B&W cover with neutral greyscale shades", () => {
    const pixels = makeSolidPixels(1024, 30, 30, 30);
    // 10% vivid red text/accent
    for (let i = 0; i < 100; i += 1) {
      pixels[i * 4] = 220;
      pixels[i * 4 + 1] = 30;
      pixels[i * 4 + 2] = 30;
    }
    // 4 stray green pixels that should not become a green blob
    for (let i = 100; i < 104; i += 1) {
      pixels[i * 4] = 30;
      pixels[i * 4 + 1] = 210;
      pixels[i * 4 + 2] = 30;
    }

    const palette = extractPaletteFromPixels(pixels);
    // Primary blob is red
    expect(palette[0][0]).toBeGreaterThan(palette[0][1] + 0.25);
    expect(palette[0][0]).toBeGreaterThan(palette[0][2] + 0.25);
    // Remaining slots are neutral greyscale, not green/orange
    expect(isNeutral(palette[1])).toBe(true);
    expect(isNeutral(palette[2])).toBe(true);
    expect(isNeutral(palette[3])).toBe(true);
  });

  it("extracts distinct chromatic colors for colorful covers", () => {
    const pixels = new Uint8ClampedArray(1024 * 4);
    const regions: [number, number, number][] = [
      [220, 40, 40], // red
      [40, 190, 60], // green
      [40, 90, 220], // blue
      [220, 190, 40], // yellow
    ];
    for (let i = 0; i < 1024; i += 1) {
      const [r, g, b] = regions[Math.floor(i / 256)];
      pixels[i * 4] = r;
      pixels[i * 4 + 1] = g;
      pixels[i * 4 + 2] = b;
      pixels[i * 4 + 3] = 255;
    }

    const palette = extractPaletteFromPixels(pixels);
    for (const color of palette) {
      expect(isNeutral(color)).toBe(false);
    }
  });
});

describe("buildGammaSmoothBlobGradient", () => {
  it("builds a 10-stop closest-side C2-smooth gamma-corrected gradient ending before the edge", () => {
    const gradient = buildGammaSmoothBlobGradient([1, 0.5, 0], 0.6);
    expect(
      gradient.startsWith("radial-gradient(circle closest-side at center, "),
    ).toBe(true);
    const alphas = [
      ...gradient.matchAll(/rgba\(255, 128, 0, ([0-9.]+)\) (\d+)%/g),
    ].map((m) => ({ alpha: Number(m[1]), pct: Number(m[2]) }));
    expect(alphas).toHaveLength(10);
    expect(alphas[0]).toEqual({ alpha: 0.6, pct: 0 });
    expect(alphas[alphas.length - 1]).toEqual({ alpha: 0, pct: 96 });
    for (let i = 1; i < alphas.length; i += 1) {
      expect(alphas[i].alpha).toBeLessThan(alphas[i - 1].alpha);
      expect(alphas[i].pct).toBeGreaterThan(alphas[i - 1].pct);
    }
  });
});
