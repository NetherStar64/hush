export type RGB = [number, number, number];
export type Palette = [RGB, RGB, RGB, RGB];

export const DEFAULT_PALETTE: Palette = [
  [0.14, 0.16, 0.24],
  [0.1, 0.1, 0.16],
  [0.18, 0.12, 0.22],
  [0.07, 0.08, 0.12],
];

function srgbToLinear(c: number): number {
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

function linearToSrgb(c: number): number {
  const clamped = Math.min(1, Math.max(0, c));
  return clamped <= 0.0031308
    ? clamped * 12.92
    : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
}

export function clonePalette(palette: Palette): Palette {
  return [[...palette[0]], [...palette[1]], [...palette[2]], [...palette[3]]];
}

/** Guard against a bad extraction (or a partially decoded image) producing
 *  non-finite channel values. */
export function sanitizePalette(palette: Palette): Palette {
  return palette.map((color, index) => {
    const fallback = DEFAULT_PALETTE[index];
    return color.map((value, channel) =>
      Number.isFinite(value)
        ? Math.min(1, Math.max(0, value))
        : fallback[channel],
    ) as RGB;
  }) as Palette;
}

export function palettesEqual(a: Palette, b: Palette): boolean {
  for (let i = 0; i < 4; i += 1) {
    for (let c = 0; c < 3; c += 1) {
      if (Math.abs(a[i][c] - b[i][c]) > 0.004) return false;
    }
  }
  return true;
}

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === r) h = (g - b) / d + (g < b ? 6 : 0);
  else if (max === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return [h / 6, s, l];
}

function hslToRgb(h: number, s: number, l: number): RGB {
  if (s === 0) return [l, l, l];
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const hue2rgb = (t: number) => {
    let x = t;
    if (x < 0) x += 1;
    if (x > 1) x -= 1;
    if (x < 1 / 6) return p + (q - p) * 6 * x;
    if (x < 1 / 2) return q;
    if (x < 2 / 3) return p + (q - p) * (2 / 3 - x) * 6;
    return p;
  };
  return [hue2rgb(h + 1 / 3), hue2rgb(h), hue2rgb(h - 1 / 3)];
}

function monochromePalette(avgLuma: number): Palette {
  const base = Math.min(0.36, Math.max(0.16, avgLuma * 0.34 + 0.14));
  const shade = (v: number): RGB => {
    const c = Math.min(0.62, Math.max(0.08, v));
    return [c, c, c];
  };
  return [
    shade(base + 0.16),
    shade(base + 0.05),
    shade(base - 0.03),
    shade(base * 0.55),
  ];
}

/** Extract 4 palette colors from raw RGBA pixel data (supports monochrome covers). */
export function extractPaletteFromPixels(data: Uint8ClampedArray): Palette {
  const totalPixels = Math.floor(data.length / 4);
  if (totalPixels === 0) return DEFAULT_PALETTE;

  interface Bucket {
    r: number;
    g: number;
    b: number;
    weight: number;
    count: number;
  }
  const hueBuckets: Bucket[] = Array.from({ length: 16 }, () => ({
    r: 0,
    g: 0,
    b: 0,
    weight: 0,
    count: 0,
  }));

  let colorfulCount = 0;
  let lumaSum = 0;

  for (let i = 0; i < data.length; i += 4) {
    const r = data[i] / 255;
    const g = data[i + 1] / 255;
    const b = data[i + 2] / 255;
    const [h, s, l] = rgbToHsl(r, g, b);
    lumaSum += l;

    // Ignore near-black and near-white pixels when picking chromatic hues
    if (l < 0.08 || l > 0.92 || s < 0.16) continue;

    colorfulCount += 1;
    const idx = Math.min(15, Math.floor(h * 16));
    const chromaWeight = (0.25 + s * 2.4) * (1 - Math.abs(l - 0.52) * 1.1);
    const bucket = hueBuckets[idx];
    // Accumulate in linear light so averaged bucket colors don't darken in sRGB.
    bucket.r += srgbToLinear(r) * chromaWeight;
    bucket.g += srgbToLinear(g) * chromaWeight;
    bucket.b += srgbToLinear(b) * chromaWeight;
    bucket.weight += chromaWeight;
    bucket.count += 1;
  }

  const avgLuma = lumaSum / totalPixels;
  const colorfulRatio = colorfulCount / totalPixels;

  // Pure or near-monochrome cover (< 4% chromatic pixels): use a true greyscale palette.
  if (colorfulRatio < 0.04) {
    return monochromePalette(avgLuma);
  }

  // Require a hue bin to represent a meaningful share of the cover (~1.2%) so
  // tiny specks or compression artifacts don't become full-screen colored blobs.
  const minBinCount = Math.max(8, Math.round(totalPixels * 0.012));
  const ranked = hueBuckets
    .filter((b) => b.weight > 0.25 && b.count >= minBinCount)
    .sort((a, b) => b.weight - a.weight);

  if (ranked.length === 0) {
    return monochromePalette(avgLuma);
  }

  const picked: RGB[] = [];
  const pickedHues: number[] = [];

  for (const bucket of ranked) {
    if (picked.length >= 4) break;
    const r = linearToSrgb(bucket.r / bucket.weight);
    const g = linearToSrgb(bucket.g / bucket.weight);
    const b = linearToSrgb(bucket.b / bucket.weight);
    const [h, s, l] = rgbToHsl(r, g, b);
    // Prefer distinct hues so green/pink/orange stay separate
    const tooClose = pickedHues.some((ph) => {
      const d = Math.abs(ph - h);
      return Math.min(d, 1 - d) < 0.09;
    });
    if (tooClose && ranked.length > 4) continue;

    // Normalize into a rich, luminous backdrop band (not too dark, not washed out)
    const boostS = s > 0.08 ? Math.min(1, s * 1.42 + 0.12) : s;
    const boostL = Math.max(0.2, Math.min(0.6, l * 0.95 + 0.08));
    picked.push(hslToRgb(h, boostS, boostL));
    pickedHues.push(h);
  }

  // Fill remaining slots: if the cover is mostly monochrome with 1-2 accents,
  // pair those accents with neutral charcoal/silver shades instead of inventing
  // unrelated hue-shifted colors.
  const mostlyMonochrome = colorfulRatio < 0.25;
  const mono = monochromePalette(avgLuma);

  while (picked.length < 4) {
    if (mostlyMonochrome) {
      picked.push(mono[picked.length]);
    } else {
      const base =
        picked[picked.length % Math.max(1, picked.length)] ??
        DEFAULT_PALETTE[picked.length];
      const [h, s, l] = rgbToHsl(base[0], base[1], base[2]);
      picked.push(
        hslToRgb(
          (h + 0.03 * picked.length) % 1,
          s * 0.9,
          Math.max(0.12, l * 0.68),
        ),
      );
    }
  }

  return [picked[0], picked[1], picked[2], picked[3]];
}

const PALETTE_CACHE_MAX = 64;
const paletteCache = new Map<string, Palette>();
let sharedExtractCtx: CanvasRenderingContext2D | null = null;

function getSharedExtractContext(): CanvasRenderingContext2D | null {
  if (sharedExtractCtx) return sharedExtractCtx;
  if (typeof document === "undefined") return null;
  const off = document.createElement("canvas");
  off.width = 32;
  off.height = 32;
  const ctx = off.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  sharedExtractCtx = ctx;
  return sharedExtractCtx;
}

/** Extract 4 vibrant, hue-diverse (or monochrome) colors from an album cover image. */
export function extractPaletteFromImage(img: HTMLImageElement): Palette {
  const key = img.currentSrc || img.src;
  if (key) {
    const cached = paletteCache.get(key);
    if (cached) {
      paletteCache.delete(key);
      paletteCache.set(key, cached);
      return clonePalette(cached);
    }
  }

  const size = 32;
  const ctx = getSharedExtractContext();
  if (!ctx) return DEFAULT_PALETTE;

  ctx.clearRect(0, 0, size, size);
  ctx.drawImage(img, 0, 0, size, size);
  let data: Uint8ClampedArray;
  try {
    data = ctx.getImageData(0, 0, size, size).data;
  } catch {
    sharedExtractCtx = null;
    return DEFAULT_PALETTE;
  }

  const palette = extractPaletteFromPixels(data);
  if (key) {
    if (paletteCache.size >= PALETTE_CACHE_MAX) {
      const oldest = paletteCache.keys().next().value;
      if (oldest !== undefined) paletteCache.delete(oldest);
    }
    paletteCache.set(key, clonePalette(palette));
  }
  return palette;
}
