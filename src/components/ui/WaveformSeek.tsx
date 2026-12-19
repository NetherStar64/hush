import { useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";

import { formatTime } from "../../lib/format";
import { useWindowVisible } from "../../lib/power";
import { usePlayer } from "../../store/player";
import styles from "../../styles/ui.module.css";

const WAVEFORM_SLOTS = 240;
/** Flat, low bar shown for slots that have not been analysed yet. */
const PENDING_BAR = 0.08;

interface WaveformSeekProps {
  value: number;
  max: number;
  onPreview?: (value: number) => void;
  onCommit?: (value: number) => void;
  disabled?: boolean;
  ariaLabel: string;
  className?: string;
  height?: number;
  /** Analyse this track instead of whatever is currently loaded. */
  trackId?: string;
}

/**
 * Waveform timeline used for seeking. Draws real peak data when available and
 * falls back to a deterministic placeholder while the analyser runs.
 */
export function WaveformSeek({
  value,
  max,
  onPreview,
  onCommit,
  disabled = false,
  ariaLabel,
  className = "",
  height = 36,
  trackId: forcedTrackId,
}: WaveformSeekProps) {
  const wrapperRef = useRef<HTMLDivElement>(null);
  const widthRef = useRef(0);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const ctxRef = useRef<CanvasRenderingContext2D | null>(null);
  const bucketsRef = useRef<Uint8Array>(new Uint8Array(WAVEFORM_SLOTS));
  const heightsRef = useRef<Float32Array>(new Float32Array(WAVEFORM_SLOTS));
  const colorsRef = useRef<{
    accent: string;
    played: string;
    unplayed: string;
  } | null>(null);
  const [dragging, setDragging] = useState(false);
  const [draft, setDraft] = useState<number | null>(null);
  const [hover, setHover] = useState<number | null>(null);

  const currentTrackId = usePlayer((state) => state.track?.id);
  const liveWaveform = usePlayer((state) => {
    const id = state.track?.id;
    return id ? state.waveforms[id] : undefined;
  });
  const storedWaveform = usePlayer((state) =>
    forcedTrackId ? state.waveforms[forcedTrackId] : undefined,
  );
  const trackId = forcedTrackId ?? currentTrackId;
  const waveform = forcedTrackId ? storedWaveform : liveWaveform;
  const ensureWaveform = usePlayer((state) => state.ensureWaveform);

  const peaks = waveform?.peaks;
  const pending = Boolean(trackId) && !peaks?.length;
  const data = useMemo(() => {
    const slots = new Array<number>(WAVEFORM_SLOTS).fill(PENDING_BAR);
    if (peaks) {
      const count = Math.min(WAVEFORM_SLOTS, peaks.length);
      for (let index = 0; index < count; index += 1) {
        slots[index] = peaks[index];
      }
    }
    return slots;
  }, [peaks]);

  const safeMax = max > 0 ? max : 0;

  // Views that show a track other than the one playing (the lyrics editor)
  // ask for its analysis explicitly.
  useEffect(() => {
    if (!forcedTrackId || peaks?.length || safeMax <= 0) return;
    ensureWaveform(forcedTrackId, safeMax);
  }, [forcedTrackId, peaks, safeMax, ensureWaveform]);

  const shown = draft ?? value;
  const ratio =
    safeMax > 0 ? Math.min(1, Math.max(0, shown / safeMax)) : 0;
  const hoverValue = dragging ? draft : hover;
  const hoverRatio =
    hoverValue != null && safeMax > 0
      ? Math.min(1, Math.max(0, hoverValue / safeMax))
      : null;

  const drawRef = useRef<() => void>(() => {});
  const draw = () => {
    const wrapper = wrapperRef.current;
    const canvas = canvasRef.current;
    if (!wrapper || !canvas) return;

    // Cache the wrapper width from the ResizeObserver instead of forcing a
    // layout read on every position tick (~5×/s).
    const width =
      widthRef.current ||
      Math.max(1, Math.floor(wrapper.getBoundingClientRect().width));
    const dpr = window.devicePixelRatio || 1;
    const pixelWidth = Math.max(1, Math.floor(width * dpr));
    const pixelHeight = Math.max(1, Math.floor(height * dpr));

    if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
    }

    let context = ctxRef.current;
    if (!context || context.canvas !== canvas) {
      context = canvas.getContext("2d");
      ctxRef.current = context;
    }
    if (!context) return;
    context.setTransform(dpr, 0, 0, dpr, 0, 0);
    context.clearRect(0, 0, width, height);

    // Reading the theme colors forces a style recalculation, so cache them
    // once: the waveform redraws several times per second.
    if (!colorsRef.current) {
      const computed = getComputedStyle(document.documentElement);
      colorsRef.current = {
        accent: "",
        played: computed.getPropertyValue("--accent").trim() || "#d6d6d2",
        unplayed:
          computed.getPropertyValue("--border-strong").trim() || "#3c3c3c",
      };
    }
    const { played, unplayed } = colorsRef.current;
    const progressX = ratio * width;
    const count = data.length;
    const slot = width / count;
    const gap = Math.min(2, Math.max(0.6, slot * 0.34));
    const barWidth = Math.max(0.7, slot - gap);
    const middle = height / 2;
    const hoverX = hoverRatio != null ? hoverRatio * width : null;
    const previewStart = hoverX != null ? Math.min(progressX, hoverX) : 0;
    const previewEnd = hoverX != null ? Math.max(progressX, hoverX) : 0;
    const hoverHighlightHalf = Math.max(barWidth / 2, 1.5);
    const showPreview = hoverX != null && Math.abs(hoverX - progressX) > 1;

    const buckets = bucketsRef.current;
    const heights = heightsRef.current;
    let hasPlayed = false;
    let hasUnplayed = false;
    let hasPreview = false;

    // Classify bars into <= 3 (fillStyle, globalAlpha) buckets so we batch
    // all 240 bars into at most 3 fill() calls instead of 240 fillRect() calls.
    for (let i = 0; i < count; i += 1) {
      const peak = Math.min(1, Math.max(0.03, data[i] ?? 0));
      heights[i] = Math.max(2, peak * (height - 2));
      const center = i * slot + gap / 2 + barWidth / 2;

      let bucket = center <= progressX ? 0 : 1;
      if (hoverX != null) {
        if (showPreview && center >= previewStart && center <= previewEnd) {
          bucket = 2;
        }
        if (Math.abs(center - hoverX) <= hoverHighlightHalf) {
          bucket = 0;
        }
      }

      buckets[i] = bucket;
      if (bucket === 0) hasPlayed = true;
      else if (bucket === 1) hasUnplayed = true;
      else hasPreview = true;
    }

    const drawBucket = (target: number, fill: string, alpha: number) => {
      context.globalAlpha = alpha;
      context.fillStyle = fill;
      context.beginPath();
      for (let i = 0; i < count; i += 1) {
        if (buckets[i] !== target) continue;
        const barHeight = heights[i];
        const x = i * slot + gap / 2;
        context.rect(x, middle - barHeight / 2, barWidth, barHeight);
      }
      context.fill();
    };

    if (hasUnplayed) drawBucket(1, unplayed, 1);
    if (hasPlayed) drawBucket(0, played, 1);
    if (hasPreview) drawBucket(2, played, 0.55);
    context.globalAlpha = 1;
  };

  // Keep the observer callback pointed at the latest draw closure.
  useEffect(() => {
    drawRef.current = draw;
  });

  // One observer for the component's lifetime; redraws reuse the latest draw.
  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (entry) {
        widthRef.current = Math.max(1, Math.floor(entry.contentRect.width));
      } else if (wrapper) {
        widthRef.current = Math.max(1, Math.floor(wrapper.clientWidth));
      }
      drawRef.current();
    });
    observer.observe(wrapper);
    return () => observer.disconnect();
  }, []);

  const windowVisible = useWindowVisible();

  useEffect(() => {
    if (!windowVisible) return;
    drawRef.current();
  }, [data, ratio, hoverRatio, height, windowVisible]);

  const valueFromClientX = (clientX: number) => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return 0;
    const rect = wrapper.getBoundingClientRect();
    const fraction =
      rect.width > 0 ? (clientX - rect.left) / rect.width : 0;
    return Math.min(safeMax, Math.max(0, fraction * safeMax));
  };

  const handlePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (disabled || safeMax <= 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    setDragging(true);
    const next = valueFromClientX(event.clientX);
    setDraft(next);
    setHover(next);
    onPreview?.(next);
  };

  const handlePointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (disabled || safeMax <= 0) return;
    const next = valueFromClientX(event.clientX);
    setHover(next);
    if (!dragging) return;
    setDraft(next);
    onPreview?.(next);
  };

  const handlePointerLeave = () => {
    if (!dragging) setHover(null);
  };

  const finish = () => {
    if (!dragging) return;
    setDragging(false);
    const next = draft ?? value;
    setDraft(null);
    setHover(null);
    onCommit?.(next);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (disabled || safeMax <= 0) return;
    const increment = safeMax / 100;
    let next = shown;
    switch (event.key) {
      case "ArrowRight":
      case "ArrowUp":
        next = Math.min(safeMax, shown + increment);
        break;
      case "ArrowLeft":
      case "ArrowDown":
        next = Math.max(0, shown - increment);
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = safeMax;
        break;
      default:
        return;
    }
    event.preventDefault();
    onCommit?.(next);
  };

  const classes = [
    styles.waveform,
    pending ? styles.waveformPending : "",
    disabled ? styles.waveformDisabled : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div
      ref={wrapperRef}
      className={classes}
      style={{ height }}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={ariaLabel}
      aria-valuemin={0}
      aria-valuemax={Math.round(safeMax)}
      aria-valuenow={Math.round(shown)}
      aria-valuetext={formatTime(shown)}
      aria-disabled={disabled}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={finish}
      onPointerCancel={finish}
      onPointerLeave={handlePointerLeave}
      onKeyDown={handleKeyDown}
    >
      <canvas ref={canvasRef} className={styles.waveformCanvas} />
      {hoverRatio != null ? (
        <span
          className={styles.waveformHint}
          style={{ left: `${Math.min(96, Math.max(4, hoverRatio * 100))}%` }}
        >
          {formatTime(hoverValue ?? 0)}
        </span>
      ) : null}
    </div>
  );
}
