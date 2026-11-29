import { SmilePlus } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";

import { useSession } from "../../store/session";
import styles from "../../styles/jam-reactions.module.css";

export const JAM_EMOJIS = ["🔥", "❤️", "🙌", "😮", "😂", "🎵", "👏", "💯"];

export function JamReactionsOverlay() {
  const reactions = useSession((state) => state.reactions);

  if (!reactions.length) return null;

  return (
    <div className={styles.overlay} aria-hidden="true">
      {reactions.map((item) => {
        const style = {
          left: `${item.x}%`,
          "--jam-drift": `${item.drift}px`,
          "--jam-tilt": `${item.tilt}deg`,
          "--jam-scale": item.scale,
          "--jam-dur": `${item.durationMs}ms`,
        } as CSSProperties;

        return (
          <div key={item.id} className={styles.particle} style={style}>
            <span className={styles.emoji}>{item.emoji}</span>
            <span className={styles.author}>{item.fromName}</span>
          </div>
        );
      })}
    </div>
  );
}

export function JamReactButton({
  className,
  placement = "up",
}: {
  className?: string;
  placement?: "up" | "down";
}) {
  const snapshot = useSession((state) => state.snapshot);
  const react = useSession((state) => state.react);
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);

  const active = Boolean(snapshot && snapshot.role !== "none" && snapshot.connected);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  useEffect(() => {
    if (!active && open) setOpen(false);
  }, [active, open]);

  if (!active) return null;

  return (
    <div className={styles.wrap} ref={wrapRef}>
      <button
        type="button"
        className={className}
        onClick={() => setOpen((prev) => !prev)}
        aria-label="Send Jam reaction"
        aria-expanded={open}
        title="Send Jam reaction"
      >
        <SmilePlus size={16} />
      </button>
      {open ? (
        <div
          className={`${styles.popover} ${placement === "down" ? styles.popoverDown : styles.popoverUp}`}
          role="menu"
          aria-label="Jam reactions"
        >
          {JAM_EMOJIS.map((emoji) => (
            <button
              key={emoji}
              type="button"
              className={styles.emojiBtn}
              onClick={() => void react(emoji)}
              aria-label={`React with ${emoji}`}
            >
              {emoji}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
