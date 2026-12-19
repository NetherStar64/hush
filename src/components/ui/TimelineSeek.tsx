import { useRef, useState } from "react";
import type { CSSProperties, KeyboardEvent, PointerEvent } from "react";

import { formatTime } from "../../lib/format";
import { useSettings } from "../../store/settings";
import styles from "../../styles/ui.module.css";
import { WaveformSeek } from "./WaveformSeek";

interface TimelineSeekProps {
  value: number;
  max: number;
  onPreview?: (value: number) => void;
  onCommit?: (value: number) => void;
  disabled?: boolean;
  ariaLabel: string;
  className?: string;
  height?: number;
}

/**
 * Seek timeline whose look follows the user's timeline preference: a plain
 * progress bar (default) or the analysed waveform.
 */
export function TimelineSeek(props: TimelineSeekProps) {
  const style = useSettings(
    (state) => state.settings?.timelineStyle ?? "normal",
  );
  if (style === "waveform") return <WaveformSeek {...props} />;
  return <LinearSeek {...props} />;
}

function LinearSeek({
  value,
  max,
  onPreview,
  onCommit,
  disabled = false,
  ariaLabel,
  className = "",
  height = 36,
}: TimelineSeekProps) {
  const trackRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const [draft, setDraft] = useState<number | null>(null);
  const [hover, setHover] = useState<number | null>(null);

  const safeMax = max > 0 ? max : 0;
  const shown = draft ?? value;
  const ratio = safeMax > 0 ? Math.min(1, Math.max(0, shown / safeMax)) : 0;
  const hoverValue = dragging ? draft : hover;
  const hoverRatio =
    hoverValue != null && safeMax > 0
      ? Math.min(1, Math.max(0, hoverValue / safeMax))
      : null;

  const valueFromClientX = (clientX: number) => {
    const track = trackRef.current;
    if (!track) return 0;
    const rect = track.getBoundingClientRect();
    const fraction = rect.width > 0 ? (clientX - rect.left) / rect.width : 0;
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

  const cancel = () => {
    if (!dragging) return;
    setDragging(false);
    setDraft(null);
    setHover(null);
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
    styles.timeline,
    dragging ? styles.timelineDragging : "",
    disabled ? styles.timelineDisabled : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");

  const previewStart =
    hoverRatio != null ? Math.min(ratio, hoverRatio) : null;
  const previewWidth =
    hoverRatio != null ? Math.abs(hoverRatio - ratio) * 100 : 0;

  return (
    <div
      ref={trackRef}
      className={classes}
      style={
        {
          height,
          "--timeline-height": `${height}px`,
        } as CSSProperties
      }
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
      onPointerCancel={cancel}
      onPointerLeave={handlePointerLeave}
      onKeyDown={handleKeyDown}
    >
      <div className={styles.timelineTrack}>
        {previewStart != null && previewWidth > 0.1 ? (
          <div
            className={styles.timelinePreview}
            style={{ left: `${previewStart * 100}%`, width: `${previewWidth}%` }}
          />
        ) : null}
        <div
          className={styles.timelineFill}
          style={{ width: `${ratio * 100}%` }}
        />
        <div
          className={styles.timelineThumb}
          style={{ left: `${ratio * 100}%` }}
        />
      </div>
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
