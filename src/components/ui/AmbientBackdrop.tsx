import { useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";

import styles from "../../styles/fullscreen.module.css";

type RGB = [number, number, number];
type Palette = [RGB, RGB, RGB, RGB];

const DEFAULT_PALETTE: Palette = [
  [0.14, 0.16, 0.24],
  [0.1, 0.1, 0.16],
  [0.18, 0.12, 0.22],
  [0.07, 0.08, 0.12],
];

/** How long a new palette takes to dissolve in over the previous one. */
const CROSSFADE_MS = 1600;

interface BlobSpec {
  /** Which palette entry paints this blob. */
  color: 0 | 1 | 2 | 3;
  left: string;
  top: string;
  /** Diameter as a percentage of the backdrop's width. */
  size: number;
  opacity: number;
  duration: string;
  delay: string;
  from: [string, string];
  to: [string, string];
}

/**
 * Four soft colour masses arranged like the quadrants of the fluid shader this
 * replaced: each one drifts on its own slow loop so the backdrop keeps moving
 * without a single frame of JavaScript or canvas work.
 */
const BLOBS: BlobSpec[] = [
  {
    color: 0,
    left: "-20%",
    top: "18%",
    size: 82,
    opacity: 0.62,
    duration: "52s",
    delay: "0s",
    from: ["-7%", "5%"],
    to: ["9%", "-8%"],
  },
  {
    color: 1,
    left: "40%",
    top: "-22%",
    size: 86,
    opacity: 0.52,
    duration: "61s",
    delay: "-14s",
    from: ["6%", "-6%"],
    to: ["-9%", "8%"],
  },
  {
    color: 2,
    left: "-14%",
    top: "-26%",
    size: 74,
    opacity: 0.56,
    duration: "47s",
    delay: "-27s",
    from: ["5%", "7%"],
    to: ["-6%", "-9%"],
  },
  {
    color: 3,
    left: "44%",
    top: "32%",
    size: 80,
    opacity: 0.58,
    duration: "57s",
    delay: "-8s",
    from: ["-8%", "-5%"],
    to: ["8%", "7%"],
  },
];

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

function rgba(color: RGB, alpha: number): string {
  return `rgba(${Math.round(color[0] * 255)}, ${Math.round(
    color[1] * 255,
  )}, ${Math.round(color[2] * 255)}, ${alpha})`;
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

/** Extract 4 vibrant, hue-diverse colors from an album cover image. */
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

  // Bucket pixels into 16 hue bins + 1 neutral bin
  interface Bucket {
    r: number;
    g: number;
    b: number;
    weight: number;
    count: number;
  }
  const buckets: Bucket[] = Array.from({ length: 17 }, () => ({
    r: 0,
    g: 0,
    b: 0,
    weight: 0,
    count: 0,
  }));

  for (let i = 0; i < data.length; i += 4) {
    const r = data[i] / 255;
    const g = data[i + 1] / 255;
    const b = data[i + 2] / 255;
    const [h, s, l] = rgbToHsl(r, g, b);
    // Ignore near-black and near-white pixels when picking vibrant hues
    if (l < 0.06 || l > 0.94) continue;
    const idx = s < 0.14 ? 16 : Math.min(15, Math.floor(h * 16));
    const chromaWeight = (0.25 + s * 2.4) * (1 - Math.abs(l - 0.52) * 1.1);
    const bucket = buckets[idx];
    bucket.r += r * chromaWeight;
    bucket.g += g * chromaWeight;
    bucket.b += b * chromaWeight;
    bucket.weight += chromaWeight;
    bucket.count += 1;
  }

  const ranked = buckets
    .filter((b) => b.weight > 0.25 && b.count >= 2)
    .sort((a, b) => b.weight - a.weight);

  const picked: RGB[] = [];
  const pickedHues: number[] = [];

  for (const bucket of ranked) {
    if (picked.length >= 4) break;
    const r = bucket.r / bucket.weight;
    const g = bucket.g / bucket.weight;
    const b = bucket.b / bucket.weight;
    const [h, s, l] = rgbToHsl(r, g, b);
    // Prefer distinct hues so green/pink/orange stay separate
    const tooClose = pickedHues.some((ph) => {
      const d = Math.abs(ph - h);
      return Math.min(d, 1 - d) < 0.09;
    });
    if (tooClose && ranked.length > 4) continue;

    // Normalize into a rich, luminous backdrop band (not too dark, not washed out)
    const boostS = s > 0.08 ? Math.min(1, s * 1.28 + 0.08) : s;
    const boostL = Math.max(0.16, Math.min(0.56, l * 0.92 + 0.05));
    picked.push(hslToRgb(h, boostS, boostL));
    pickedHues.push(h);
  }

  // Fill remaining slots with darker/shifted variations of picked colors
  while (picked.length < 4) {
    const base =
      picked[picked.length % Math.max(1, picked.length)] ??
      DEFAULT_PALETTE[picked.length];
    const [h, s, l] = rgbToHsl(base[0], base[1], base[2]);
    picked.push(
      hslToRgb((h + 0.08 * picked.length) % 1, s, Math.max(0.1, l * 0.65)),
    );
  }

  return [picked[0], picked[1], picked[2], picked[3]];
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
    }, CROSSFADE_MS + 120);
    return () => window.clearTimeout(timer);
  }, [layers]);

  const rootClass = [styles.ambientGlowLayer, playing ? "" : styles.ambientGlowPaused, className]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={rootClass} aria-hidden="true">
      {layers.map((layer) => (
        <div
          key={layer.id}
          className={`${styles.ambientGlowLayerInner} ${
            layer.entering ? styles.ambientGlowEnter : ""
          }`}
          style={{ animationDuration: `${CROSSFADE_MS}ms` }}
        >
          {BLOBS.map((blob, index) => (
            <div
              key={index}
              className={styles.ambientBlob}
              style={
                {
                  left: blob.left,
                  top: blob.top,
                  width: `${blob.size}%`,
                  "--blob-color": rgba(layer.palette[blob.color], blob.opacity),
                  "--blob-fade": rgba(layer.palette[blob.color], 0),
                  "--blob-duration": blob.duration,
                  "--blob-delay": blob.delay,
                  "--blob-from-x": blob.from[0],
                  "--blob-from-y": blob.from[1],
                  "--blob-to-x": blob.to[0],
                  "--blob-to-y": blob.to[1],
                } as CSSProperties
              }
            />
          ))}
        </div>
      ))}
    </div>
  );
}
