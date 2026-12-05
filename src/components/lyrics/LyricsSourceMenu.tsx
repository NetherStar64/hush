import { Check, ChevronDown, Music2, Pencil, Sparkles } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import type { LyricsProvider } from "../../lib/types";
import {
  LYRICS_PROVIDERS,
  PROVIDER_HINTS,
  PROVIDER_LABELS,
  SOURCE_LABELS,
  SYNC_KIND_LABELS,
  useLyricsProvider,
} from "../../store/lyrics";
import styles from "../../styles/lyrics.module.css";

interface LyricsSourceMenuProps {
  trackId?: string | null;
  variant?: "fullscreen" | "editor";
  /** Optional extensible menu sections (e.g. future Auto-Align toggles). */
  extraSections?: ReactNode;
  /** Optional shortcut to open the lyrics editor for the current track. */
  onEditLyrics?: () => void;
  /** Notifies parent (e.g. fullscreen hover bar) when the popover opens/closes. */
  onOpenChange?: (open: boolean) => void;
}

export function LyricsSourceMenu({
  trackId,
  variant = "fullscreen",
  extraSections,
  onEditLyrics,
  onOpenChange,
}: LyricsSourceMenuProps) {
  const provider = useLyricsProvider((s) => s.provider);
  const setProvider = useLyricsProvider((s) => s.setProvider);
  const resolved = useLyricsProvider((s) => s.resolved);
  const mlLyricsEnabled = useLyricsProvider((s) => s.mlLyricsEnabled);
  const autoAlignUnsynced = useLyricsProvider((s) => s.autoAlignUnsynced);
  const setAutoAlignUnsynced = useLyricsProvider((s) => s.setAutoAlignUnsynced);
  const alignModelId = useLyricsProvider((s) => s.alignModelId);
  const setAlignModelId = useLyricsProvider((s) => s.setAlignModelId);
  const alignNwRefine = useLyricsProvider((s) => s.alignNwRefine);
  const setAlignNwRefine = useLyricsProvider((s) => s.setAlignNwRefine);
  const alignSyncMode = useLyricsProvider((s) => s.alignSyncMode);
  const setAlignSyncMode = useLyricsProvider((s) => s.setAlignSyncMode);
  const aligningTrackId = useLyricsProvider((s) => s.aligningTrackId);
  const alignStatusText = useLyricsProvider((s) => s.alignStatusText);
  const alignProgressPct = useLyricsProvider((s) => s.alignProgressPct);
  const isAligningThisTrack = Boolean(
    mlLyricsEnabled && trackId && aligningTrackId === trackId,
  );

  const [open, setOpen] = useState(false);
  const [mlExpanded, setMlExpanded] = useState<boolean>(() => {
    try {
      return localStorage.getItem("hush.lyrics.mlMenuExpanded") === "1";
    } catch {
      return false;
    }
  });
  const rootRef = useRef<HTMLDivElement>(null);

  const toggleMlExpanded = () => {
    setMlExpanded((prev) => {
      const next = !prev;
      try {
        localStorage.setItem("hush.lyrics.mlMenuExpanded", next ? "1" : "0");
      } catch {
        // Ignore storage errors.
      }
      return next;
    });
  };

  const updateOpen = (next: boolean) => {
    setOpen(next);
    onOpenChange?.(next);
  };

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (
        rootRef.current &&
        !rootRef.current.contains(event.target as Node | null)
      ) {
        updateOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        updateOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const activeInfo =
    resolved && trackId && resolved.trackId === trackId ? resolved : null;

  const resolvedSourceLabel =
    activeInfo && activeInfo.source !== "none"
      ? SOURCE_LABELS[activeInfo.source]
      : null;

  const triggerLabel =
    provider === "auto" && resolvedSourceLabel
      ? `Auto · ${resolvedSourceLabel}`
      : PROVIDER_LABELS[provider];

  const handleSelect = (next: LyricsProvider) => {
    setProvider(next);
    updateOpen(false);
  };

  return (
    <div
      ref={rootRef}
      className={`${styles.sourceMenu} ${
        variant === "editor" ? styles.sourceMenuEditor : styles.sourceMenuFullscreen
      }`}
    >
      <button
        type="button"
        className={`${styles.sourceTrigger} ${open ? styles.sourceTriggerOpen : ""}`}
        onClick={() => updateOpen(!open)}
        aria-haspopup="menu"
        aria-expanded={open}
        title={`Lyrics source: ${triggerLabel}`}
      >
        <Music2 size={13} />
        <span className={styles.sourceTriggerLabel}>{triggerLabel}</span>
        {isAligningThisTrack ? (
          <span
            className={styles.sourceProgressWrap}
            title={alignStatusText ?? "Auto-syncing lyrics…"}
            aria-label={alignStatusText ?? "Auto-syncing lyrics…"}
          >
            {alignProgressPct != null ? (
              <svg className={styles.sourceRingSvg} viewBox="0 0 16 16">
                <circle className={styles.sourceRingTrack} cx="8" cy="8" r="6" />
                <circle
                  className={styles.sourceRingFill}
                  cx="8"
                  cy="8"
                  r="6"
                  strokeDasharray={37.7}
                  strokeDashoffset={37.7 * (1 - Math.min(100, Math.max(0, alignProgressPct)) / 100)}
                />
              </svg>
            ) : (
              <span className={styles.sourceSpinner} />
            )}
          </span>
        ) : mlLyricsEnabled && activeInfo?.mlSynced ? (
          <span
            className={styles.sourceMlBadge}
            title="Synced locally using ML forced alignment"
          >
            ML
          </span>
        ) : null}
        <ChevronDown
          size={12}
          className={`${styles.sourceChevron} ${open ? styles.sourceChevronOpen : ""}`}
        />
      </button>

      {open ? (
        <div
          className={styles.sourcePopover}
          role="menu"
          aria-label="Lyrics source and options"
        >
          {activeInfo ? (
            <div className={styles.sourcePopoverStatus}>
              <span className={styles.sourceStatusName}>
                {activeInfo.source === "local"
                  ? "Local override"
                  : activeInfo.source === "none"
                    ? "No lyrics found"
                    : SOURCE_LABELS[activeInfo.source]}
              </span>
              <span
                className={`${styles.sourceSyncPill} ${
                  activeInfo.mlSynced
                    ? styles.sourceSyncPillMl
                    : activeInfo.syncKind === "word"
                      ? styles.sourceSyncPillWord
                      : activeInfo.syncKind === "line"
                        ? styles.sourceSyncPillLine
                        : ""
                }`}
              >
                {activeInfo.mlSynced
                  ? "ML-synced"
                  : SYNC_KIND_LABELS[activeInfo.syncKind]}
              </span>
            </div>
          ) : null}

          <div className={styles.sourceSection}>
            <div className={styles.sourceSectionLabel}>Lyrics Source</div>
            {LYRICS_PROVIDERS.map((item) => {
              const selected = provider === item;
              const isAutoWinner =
                provider === "auto" &&
                item !== "auto" &&
                activeInfo?.source === item;
              return (
                <button
                  key={item}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  className={`${styles.sourceOption} ${
                    selected ? styles.sourceOptionSelected : ""
                  }`}
                  onClick={() => handleSelect(item)}
                >
                  <span className={styles.sourceOptionMain}>
                    <span className={styles.sourceOptionTitleRow}>
                      <span className={styles.sourceOptionTitle}>
                        {PROVIDER_LABELS[item]}
                      </span>
                      {isAutoWinner ? (
                        <span className={styles.sourceActiveTag}>Active</span>
                      ) : null}
                      {item === "auto" && activeInfo?.source === "local" ? (
                        <span className={styles.sourceActiveTag}>Local</span>
                      ) : null}
                    </span>
                    <span className={styles.sourceOptionHint}>
                      {PROVIDER_HINTS[item]}
                    </span>
                  </span>
                  <span className={styles.sourceOptionCheck}>
                    {selected ? <Check size={13} /> : null}
                  </span>
                </button>
              );
            })}
          </div>

          {mlLyricsEnabled ? (
            <div className={styles.sourceSection}>
              <button
                type="button"
                className={styles.sourceSectionToggle}
                aria-expanded={mlExpanded}
                onClick={toggleMlExpanded}
              >
                <span>Auto-Sync (ML)</span>
                <span className={styles.sourceSectionToggleMeta}>
                  <span>{autoAlignUnsynced ? "On" : "Off"}</span>
                  <ChevronDown
                    size={12}
                    className={`${styles.sourceSectionChevron} ${
                      mlExpanded ? "" : styles.sourceSectionChevronCollapsed
                    }`}
                  />
                </span>
              </button>
              {mlExpanded ? (
                <>
                  <button
                    type="button"
                    role="menuitemcheckbox"
                    aria-checked={autoAlignUnsynced}
                    className={styles.sourceToggleItem}
                    onClick={() => setAutoAlignUnsynced(!autoAlignUnsynced)}
                  >
                    <span className={styles.sourceOptionMain}>
                      <span className={styles.sourceOptionTitleRow}>
                        <Sparkles size={12} />
                        <span className={styles.sourceOptionTitle}>
                          Auto-sync plain lyrics
                        </span>
                      </span>
                      <span className={styles.sourceOptionHint}>
                        {aligningTrackId && alignStatusText
                          ? alignStatusText
                          : "Line-by-line sync via local ONNX"}
                      </span>
                    </span>
                    <span
                      className={`${styles.sourceSwitch} ${
                        autoAlignUnsynced ? styles.sourceSwitchOn : ""
                      }`}
                      aria-hidden="true"
                    >
                      <span className={styles.sourceSwitchThumb} />
                    </span>
                  </button>
                  {autoAlignUnsynced ? (
                    <>
                      <button
                        type="button"
                        role="menuitemcheckbox"
                        aria-checked={alignNwRefine}
                        className={styles.sourceToggleItem}
                        onClick={() => setAlignNwRefine(!alignNwRefine)}
                        title="Global Needleman–Wunsch refinement: better for long intros, solos, and repeated choruses. Turn off for faster adaptive sync."
                      >
                        <span className={styles.sourceOptionMain}>
                          <span className={styles.sourceOptionTitleRow}>
                            <span className={styles.sourceOptionTitle}>
                              Global sync refine
                            </span>
                          </span>
                          <span className={styles.sourceOptionHint}>
                            For solos &amp; repeats · slower
                          </span>
                        </span>
                        <span
                          className={`${styles.sourceSwitch} ${
                            alignNwRefine ? styles.sourceSwitchOn : ""
                          }`}
                          aria-hidden="true"
                        >
                          <span className={styles.sourceSwitchThumb} />
                        </span>
                      </button>
                      <div
                        className={styles.sourceModelRow}
                        style={{ gridTemplateColumns: "1fr 1fr 1fr" }}
                        role="group"
                        aria-label="ML sync granularity"
                      >
                        <button
                          type="button"
                          className={`${styles.sourceModelPill} ${
                            alignSyncMode === "lines" ? styles.sourceModelPillActive : ""
                          }`}
                          onClick={() => setAlignSyncMode("lines")}
                          title="Line-by-line timestamps"
                        >
                          Lines
                        </button>
                        <button
                          type="button"
                          className={`${styles.sourceModelPill} ${
                            alignSyncMode === "words" ? styles.sourceModelPillActive : ""
                          }`}
                          onClick={() => setAlignSyncMode("words")}
                          title="Word-level sweep timestamps"
                        >
                          Words
                        </button>
                        <button
                          type="button"
                          className={`${styles.sourceModelPill} ${
                            alignSyncMode === "syllables" ? styles.sourceModelPillActive : ""
                          }`}
                          onClick={() => setAlignSyncMode("syllables")}
                          title="Syllable-level sweep timestamps"
                        >
                          Syllables
                        </button>
                      </div>
                      <div className={styles.sourceModelRow} role="group" aria-label="ML alignment model">
                        <button
                          type="button"
                          className={`${styles.sourceModelPill} ${
                            alignModelId === "whisper-base" ? styles.sourceModelPillActive : ""
                          }`}
                          onClick={() => setAlignModelId("whisper-base")}
                          title="Whisper-Base Cross-Attention DTW INT8 (78 MB · music & multilingual)"
                        >
                          Whisper Base · 78 MB
                        </button>
                        <button
                          type="button"
                          className={`${styles.sourceModelPill} ${
                            alignModelId === "whisper-small" ? styles.sourceModelPillActive : ""
                          }`}
                          onClick={() => setAlignModelId("whisper-small")}
                          title="Whisper-Small Cross-Attention DTW INT8 (250 MB · higher accuracy)"
                        >
                          Whisper Small · 250 MB
                        </button>
                      </div>
                    </>
                  ) : null}
                </>
              ) : null}
            </div>
          ) : null}

          {extraSections ? (
            <div className={styles.sourceSection}>{extraSections}</div>
          ) : null}

          {onEditLyrics ? (
            <div className={styles.sourceSection}>
              <button
                type="button"
                role="menuitem"
                className={styles.sourceActionItem}
                onClick={() => {
                  updateOpen(false);
                  onEditLyrics();
                }}
              >
                <Pencil size={13} />
                <span>Edit lyrics…</span>
              </button>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
