import { useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";

import {
  DEFAULT_PALETTE,
  clonePalette,
  extractPaletteFromImage,
  extractPaletteFromPixels,
  palettesEqual,
  sanitizePalette,
  type Palette,
  type RGB,
} from "../../lib/ambientPalette";
import { getSpectrumBands } from "../../lib/spectrum";
import { isEcoMode, useSpectrumDemand, useWindowVisible } from "../../lib/power";
import { useSettings } from "../../store/settings";
import styles from "../../styles/fullscreen.module.css";

export { extractPaletteFromPixels };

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

/** Per-blob kick direction (in % of own size) so hits shove the colours apart. */
const KICKS: [string, string][] = [
  ["-14%", "-8%"],
  ["10%", "-14%"],
  ["6%", "14%"],
  ["-8%", "10%"],
];

const BLOB_FALLOFF_STOPS = [0, 0.15, 0.3, 0.45, 0.58, 0.7, 0.8, 0.88, 0.94, 1];
const GAMMA = 2.2;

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

interface AmbientBackdropProps {
  src?: string | null;
  playing: boolean;
  visualizer?: boolean;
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
  visualizer = false,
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

  const windowVisible = useWindowVisible();
  const rootRef = useRef<HTMLDivElement>(null);
  const [palette, setPalette] = useState<Palette>(DEFAULT_PALETTE);
  const [layers, setLayers] = useState<BackdropLayer[]>(() => [
    { id: 0, palette: clonePalette(DEFAULT_PALETTE), entering: false },
  ]);
  const nextLayerId = useRef(1);

  const visualizerRunning = Boolean(visualizer && playing && windowVisible);
  useSpectrumDemand(visualizerRunning);

  // Read the shared audio frame without React updates. The bass envelope drives
  // only a compositor-friendly scale on the three colour blobs.
  useEffect(() => {
    const root = rootRef.current;
    if (
      !visualizerRunning ||
      !root ||
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      root?.style.setProperty("--bass-pulse", "0");
      return;
    }

    let raf = 0;
    let pulse = 0;
    let avg = 0;
    let previousTime = 0;
    let lastPaintAt = 0;
    let lastPulseCss = "";
    const tick = (time: number) => {
      if (isEcoMode() && lastPaintAt > 0 && time - lastPaintAt < 30) {
        raf = window.requestAnimationFrame(tick);
        return;
      }
      lastPaintAt = time;
      const frame = getSpectrumBands();
      const fresh = time - frame.receivedAt < 500;
      const bass = fresh ? (frame.bands[0] ?? 0) : 0;
      const dt = previousTime ? Math.min(0.1, (time - previousTime) / 1000) : 0.016;
      previousTime = time;
      // Sustained bass level plus an onset term (level above its slow average)
      // so kicks/808 hits punch instead of just holding the blobs inflated.
      const level = Math.min(1, Math.max(0, (bass - 0.1) / 0.55));
      avg += (level - avg) * (1 - Math.exp(-dt * 3));
      const hit = Math.min(1, Math.max(0, (level - avg) * 3));
      const target = Math.min(1, level * 0.45 + hit);
      const rate = target > pulse ? 40 : 5.5;
      pulse += (target - pulse) * (1 - Math.exp(-dt * rate));
      const pulseCss = pulse.toFixed(3);
      if (pulseCss !== lastPulseCss) {
        lastPulseCss = pulseCss;
        root.style.setProperty("--bass-pulse", pulseCss);
      }
      raf = window.requestAnimationFrame(tick);
    };

    raf = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(raf);
  }, [visualizerRunning]);

  useEffect(() => {
    // A track transition briefly loses the resolved cover URL (the queue entry
    // has no `coverUrl`, the engine's enriched one does). Keep the palette we
    // already have instead of flashing back to the default one.
    if (!src) return;
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => {
      if (!cancelled) setPalette(sanitizePalette(extractPaletteFromImage(img)));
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
    visualizer ? styles.ambientVisualizer : "",
    playing && windowVisible ? "" : styles.ambientGlowPaused,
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
    <div ref={rootRef} className={rootClass} style={rootStyle} aria-hidden="true">
      {layers.map((layer) => (
        <div
          key={layer.id}
          className={`${styles.ambientGlowLayerInner} ${
            layer.entering ? styles.ambientGlowEnter : ""
          }`}
          style={{ animationDuration: `${crossfadeMs}ms` }}
        >
          {(visualizer ? BLOBS.slice(0, 3) : BLOBS).map((blob, index) => {
            const opacity = Math.min(
              visualizer ? 1 : 0.8,
              blob.opacity *
                (0.62 + clampedVividness * 0.32) *
                (visualizer ? 1.45 : 1),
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
                    "--kick-x": KICKS[index][0],
                    "--kick-y": KICKS[index][1],
                  } as CSSProperties
                }
              />
            );
          })}
        </div>
      ))}
      {visualizer ? <div className={styles.ambientKickFlash} /> : null}
      {!visualizer && effectiveDither > 0 ? <div className={styles.ambientDither} /> : null}
      {!visualizer && clampedGrain > 0 ? <div className={styles.ambientGrain} /> : null}
    </div>
  );
}
