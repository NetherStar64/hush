import { useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";

import { useSettings } from "../../store/settings";
import styles from "../../styles/fullscreen.module.css";

type RGB = [number, number, number];
type Palette = [RGB, RGB, RGB, RGB];

const DEFAULT_PALETTE: Palette = [
  [0.14, 0.16, 0.24],
  [0.1, 0.1, 0.16],
  [0.18, 0.12, 0.22],
  [0.07, 0.08, 0.12],
];

/** Base duration (ms) for a new palette to dissolve in over the previous one. */
const BASE_CROSSFADE_MS = 1400;

interface BlobSpec {
  /** Which palette entry paints this blob. */
  color: 0 | 1 | 2 | 3;
  left: string;
  top: string;
  /** Diameter as a percentage of the backdrop's width. */
  size: number;
  opacity: number;
  /** Base loop duration in seconds (scaled inversely by ambientSpeed). */
  durationSec: number;
  /** Initial phase offset in seconds (scaled inversely by ambientSpeed). */
  delaySec: number;
  from: [string, string];
  to: [string, string];
}

/**
 * Four soft colour masses arranged like the quadrants of the fluid shader this
 * replaced: each one drifts on its own loop so the backdrop keeps moving
 * without a single frame of JavaScript or canvas work.
 */
const BLOBS: BlobSpec[] = [
  {
    color: 0,
    left: "-28%",
    top: "6%",
    size: 110,
    opacity: 0.62,
    durationSec: 32,
    delaySec: 0,
    from: ["-12%", "9%"],
    to: ["14%", "-12%"],
  },
  {
    color: 1,
    left: "26%",
    top: "-30%",
    size: 116,
    opacity: 0.56,
    durationSec: 38,
    delaySec: -9,
    from: ["11%", "-10%"],
    to: ["-14%", "12%"],
  },
  {
    color: 2,
    left: "-22%",
    top: "-34%",
    size: 104,
    opacity: 0.58,
    durationSec: 29,
    delaySec: -17,
    from: ["9%", "11%"],
    to: ["-11%", "-13%"],
  },
  {
    color: 3,
    left: "30%",
    top: "18%",
    size: 108,
    opacity: 0.58,
    durationSec: 35,
    delaySec: -5,
    from: ["-13%", "-9%"],
    to: ["12%", "11%"],
  },
];

const BLOB_FALLOFF_STOPS = [0, 0.15, 0.3, 0.45, 0.58, 0.7, 0.8, 0.88, 0.94, 1];
const GAMMA = 2.2;

function srgbToLinear(c: number): number {
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

function linearToSrgb(c: number): number {
  const clamped = Math.min(1, Math.max(0, c));
  return clamped <= 0.0031308
    ? clamped * 12.92
    : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
}

/**
 * Build a 10-stop C2-smooth radial gradient (`(1 - t^2)^3` in linear light,
 * gamma-compensated to sRGB via `^(1/2.2)`). Uses `closest-side` ending at 96%
 * so the gradient reaches exact zero alpha strictly inside the element bounds
 * with zero radial slope at both center and edge (no clipping or Mach bands).
 */
export function buildGammaSmoothBlobGradient(
  color: RGB,
  peakOpacity: number,
): string {
  const r = Math.round(color[0] * 255);
  const g = Math.round(color[1] * 255);
  const b = Math.round(color[2] * 255);
  const clampedPeak = Math.min(1, Math.max(0, peakOpacity));

  const stops = BLOB_FALLOFF_STOPS.map((t) => {
    const linearWeight = Math.pow(1 - t * t, 3);
    const srgbAlpha =
      t >= 1 ? 0 : clampedPeak * Math.pow(linearWeight, 1 / GAMMA);
    const pct = Math.round(t * 96);
    return `rgba(${r}, ${g}, ${b}, ${srgbAlpha.toFixed(4)}) ${pct}%`;
  });
  return `radial-gradient(circle closest-side at center, ${stops.join(", ")})`;
}

function clonePalette(palette: Palette): Palette {
  return [[...palette[0]], [...palette[1]], [...palette[2]], [...palette[3]]];
}

/** Guard against a bad extraction (or a partially decoded image) producing
 *  non-finite channel values. */
function sanitizePalette(palette: Palette): Palette {
  return palette.map((color, index) => {
    const fallback = DEFAULT_PALETTE[index];
    return color.map((value, channel) =>
      Number.isFinite(value)
        ? Math.min(1, Math.max(0, value))
        : fallback[channel],
    ) as RGB;
  }) as Palette;
}

function palettesEqual(a: Palette, b: Palette): boolean {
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

  // Bucket chromatic pixels into 16 hue bins; track neutral luminance separately.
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

/** Extract 4 vibrant, hue-diverse (or monochrome) colors from an album cover image. */
function extractPalette(img: HTMLImageElement): Palette {
  const size = 32;
  const off = document.createElement("canvas");
  off.width = size;
  off.height = size;
  const ctx = off.getContext("2d", { willReadFrequently: true });
  if (!ctx) return DEFAULT_PALETTE;

  ctx.drawImage(img, 0, 0, size, size);
  let data: Uint8ClampedArray;
  try {
    data = ctx.getImageData(0, 0, size, size).data;
  } catch {
    return DEFAULT_PALETTE;
  }

  return extractPaletteFromPixels(data);
}

interface AmbientBackdropProps {
  src?: string | null;
  playing: boolean;
  className?: string;
}

interface BackdropLayer {
  id: number;
  palette: Palette;
  entering: boolean;
}

/** Ambient, album-art-derived backdrop for the fullscreen player.
 *
 * Deliberately implemented with plain, compositor-friendly CSS layers instead of
 * a WebGL canvas: WebKitGTK's canvas presentation path (DMABUF compositing)
 * showed up as the backdrop flickering between frames while playback animated
 * the lyrics above it. Gradient layers that only animate `transform` are
 * rasterised once and then composited by the GPU, so there is no per-frame
 * buffer handoff that can flicker — and no 60fps JS loop either. */
export function AmbientBackdrop({
  src,
  playing,
  className = "",
}: AmbientBackdropProps) {
  const vividness = useSettings(
    (state) => state.settings?.ambientVividness ?? 1.25,
  );
  const speed = useSettings((state) => state.settings?.ambientSpeed ?? 1.5);
  const dither = useSettings((state) => state.settings?.ambientDither ?? true);
  const ditherStrength = useSettings(
    (state) => state.settings?.ambientDitherStrength ?? 0.35,
  );
  const grain = useSettings((state) => state.settings?.ambientGrain ?? 0.15);

  const clampedVividness = Math.min(2, Math.max(0.5, vividness));
  const clampedSpeed = Math.min(3, Math.max(0.25, speed));
  const effectiveDither = dither ? Math.min(1, Math.max(0, ditherStrength)) : 0;
  const clampedGrain = Math.min(1, Math.max(0, grain));
  const crossfadeMs = Math.round(
    Math.min(2200, Math.max(450, BASE_CROSSFADE_MS / clampedSpeed)),
  );

  const [palette, setPalette] = useState<Palette>(DEFAULT_PALETTE);
  const [layers, setLayers] = useState<BackdropLayer[]>(() => [
    { id: 0, palette: clonePalette(DEFAULT_PALETTE), entering: false },
  ]);
  const nextLayerId = useRef(1);

  useEffect(() => {
    // A track transition briefly loses the resolved cover URL (the queue entry
    // has no `coverUrl`, the engine's enriched one does). Keep the palette we
    // already have instead of flashing back to the default one.
    if (!src) return;
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => {
      if (!cancelled) setPalette(sanitizePalette(extractPalette(img)));
    };
    img.src = src;
    return () => {
      cancelled = true;
    };
  }, [src]);

  // Dissolve the new palette in over the previous one.
  useEffect(() => {
    setLayers((current) => {
      const top = current[current.length - 1];
      if (top && palettesEqual(top.palette, palette)) return current;
      return [
        ...current.slice(-1),
        { id: nextLayerId.current++, palette, entering: true },
      ];
    });
  }, [palette]);

  // Drop the outgoing layer once it is fully covered.
  useEffect(() => {
    if (layers.length < 2) return;
    const timer = window.setTimeout(() => {
      setLayers((current) => current.slice(-1));
    }, crossfadeMs + 120);
    return () => window.clearTimeout(timer);
  }, [layers, crossfadeMs]);

  const rootClass = [
    styles.ambientGlowLayer,
    playing ? "" : styles.ambientGlowPaused,
    className,
  ]
    .filter(Boolean)
    .join(" ");

  const rootStyle = {
    "--ambient-saturate": (0.85 + clampedVividness * 0.45).toFixed(3),
    "--ambient-brightness": (0.82 + clampedVividness * 0.22).toFixed(3),
    "--ambient-dither-opacity": (effectiveDither * 0.14).toFixed(4),
    "--ambient-grain-opacity": (clampedGrain * 0.22).toFixed(4),
  } as CSSProperties;

  return (
    <div className={rootClass} style={rootStyle} aria-hidden="true">
      {layers.map((layer) => (
        <div
          key={layer.id}
          className={`${styles.ambientGlowLayerInner} ${
            layer.entering ? styles.ambientGlowEnter : ""
          }`}
          style={{ animationDuration: `${crossfadeMs}ms` }}
        >
          {BLOBS.map((blob, index) => {
            const opacity = Math.min(
              0.8,
              blob.opacity * (0.62 + clampedVividness * 0.32),
            );
            const duration = `${(blob.durationSec / clampedSpeed).toFixed(2)}s`;
            const delay = `${(blob.delaySec / clampedSpeed).toFixed(2)}s`;
            return (
              <div
                key={index}
                className={styles.ambientBlob}
                style={
                  {
                    left: blob.left,
                    top: blob.top,
                    width: `${blob.size}%`,
                    background: buildGammaSmoothBlobGradient(
                      layer.palette[blob.color],
                      opacity,
                    ),
                    "--blob-duration": duration,
                    "--blob-delay": delay,
                    "--blob-from-x": blob.from[0],
                    "--blob-from-y": blob.from[1],
                    "--blob-to-x": blob.to[0],
                    "--blob-to-y": blob.to[1],
                  } as CSSProperties
                }
              />
            );
          })}
        </div>
      ))}
      {effectiveDither > 0 ? <div className={styles.ambientDither} /> : null}
      {clampedGrain > 0 ? <div className={styles.ambientGrain} /> : null}
    </div>
  );
}
