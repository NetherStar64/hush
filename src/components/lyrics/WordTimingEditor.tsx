import {
  AlignLeft,
  AlignRight,
  Crosshair,
  Merge,
  Play,
  RotateCcw,
  Scissors,
  Sparkles,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";

import { formatLrcTime } from "../../lib/lyrics";
import type { LyricLine, LyricSyllable } from "../../lib/types";
import styles from "../../styles/lyrics.module.css";
import ui from "../../styles/ui.module.css";

export interface EditableWordLine {
  id: string;
  startMs: number;
  endMs: number;
  oppositeAligned: boolean;
  isBackground: boolean;
  syllables: LyricSyllable[];
}

let wordLineSeq = 0;

export function nextWordLineId(): string {
  wordLineSeq += 1;
  return `wline-${wordLineSeq}`;
}

/** Split plain text into word tokens with trailing spaces preserved on all but the last token. */
export function splitTextToWords(
  text: string,
  startMs: number,
  endMs: number,
): LyricSyllable[] {
  const tokens = text
    .trim()
    .split(/\s+/)
    .filter(Boolean);
  if (!tokens.length) return [];
  const safeEnd = Math.max(startMs + tokens.length * 120, endMs);
  const totalChars = tokens.reduce((sum, t) => sum + t.length, 0) || 1;
  const span = safeEnd - startMs;
  let cursor = startMs;
  return tokens.map((token, idx) => {
    const share = (token.length / totalChars) * span;
    const wStart = Math.round(cursor);
    const wEnd =
      idx === tokens.length - 1
        ? Math.round(safeEnd)
        : Math.max(wStart + 40, Math.round(cursor + share));
    cursor += share;
    return {
      startMs: wStart,
      endMs: wEnd,
      text: idx < tokens.length - 1 ? `${token} ` : token,
    };
  });
}

/** Convert synced `LyricLine[]` (or line-synced LRC lines) into editable word-level lines. */
export function lyricLinesToWordLines(
  lines: LyricLine[],
  durationMs?: number | null,
): EditableWordLine[] {
  return lines.map((line, idx) => {
    const startMs = Math.max(0, Math.round(line.startMs));
    const nextStart = lines[idx + 1]?.startMs;
    const fallbackEnd =
      line.endMs && line.endMs > startMs
        ? line.endMs
        : nextStart && nextStart > startMs
          ? Math.min(nextStart, startMs + 6000)
          : durationMs && durationMs > startMs
            ? Math.min(durationMs, startMs + 4000)
            : startMs + 3000;

    const syllables: LyricSyllable[] = line.syllables?.length
      ? line.syllables.map((s) => ({
          startMs: Math.max(0, Math.round(s.startMs)),
          endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
          text: s.text,
          isBackground: s.isBackground,
        }))
      : splitTextToWords(line.text, startMs, fallbackEnd);

    const endMs = syllables.length
      ? Math.max(fallbackEnd, syllables[syllables.length - 1].endMs)
      : fallbackEnd;

    return {
      id: nextWordLineId(),
      startMs: syllables.length ? Math.min(startMs, syllables[0].startMs) : startMs,
      endMs,
      oppositeAligned: Boolean(line.oppositeAligned),
      isBackground: Boolean(line.isBackground),
      syllables,
    };
  });
}

/** Convert editable word lines back into `LyricLine[]` for TTML serialization. */
export function wordLinesToLyricLines(lines: EditableWordLine[]): LyricLine[] {
  return lines
    .filter((line) => line.syllables.length > 0)
    .map((line) => {
      const syls = line.syllables.map((s) => ({
        startMs: Math.max(0, Math.round(s.startMs)),
        endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
        text: s.text,
        isBackground: s.isBackground,
      }));
      const text = syls.map((s) => s.text).join("").trim();
      return {
        startMs: syls[0].startMs,
        endMs: syls[syls.length - 1].endMs,
        text,
        syllables: syls,
        oppositeAligned: line.oppositeAligned || undefined,
        isBackground: line.isBackground || undefined,
      };
    });
}

function formatShortTime(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

type DragKind = "move" | "start" | "end";

interface DragState {
  lineIdx: number;
  wordIdx: number;
  kind: DragKind;
  originX: number;
  origStartMs: number;
  origEndMs: number;
  windowSpanMs: number;
  trackWidth: number;
}

interface WordTimingEditorProps {
  wordLines: EditableWordLine[];
  positionMs: number;
  isCurrent: boolean;
  onChange: (next: EditableWordLine[]) => void;
  onSeek: (seconds: number) => void;
  onConvertFromLines: () => void;
  getExactPositionMs: () => Promise<number>;
}

export function WordTimingEditor({
  wordLines,
  positionMs,
  isCurrent,
  onChange,
  onSeek,
  onConvertFromLines,
  getExactPositionMs,
}: WordTimingEditorProps) {
  const [selected, setSelected] = useState<{ lineIdx: number; wordIdx: number }>(
    () => ({ lineIdx: 0, wordIdx: 0 }),
  );
  const [tapSyncActive, setTapSyncActive] = useState(false);

  const dragRef = useRef<DragState | null>(null);
  const timelineRef = useRef<HTMLDivElement>(null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const wordLinesRef = useRef(wordLines);
  wordLinesRef.current = wordLines;

  // Keep selection within bounds if lines change
  useEffect(() => {
    if (!wordLines.length) return;
    const lineIdx = Math.min(selected.lineIdx, wordLines.length - 1);
    const line = wordLines[lineIdx];
    const wordIdx = Math.min(
      selected.wordIdx,
      Math.max(0, (line?.syllables.length ?? 1) - 1),
    );
    if (lineIdx !== selected.lineIdx || wordIdx !== selected.wordIdx) {
      setSelected({ lineIdx, wordIdx });
    }
  }, [wordLines, selected]);

  // Auto-follow playing line in the stage (unless user is actively dragging or tap-syncing)
  const playingLineIdx = useMemo(() => {
    if (!isCurrent) return -1;
    return wordLines.findIndex(
      (l) => positionMs >= l.startMs && positionMs <= l.endMs,
    );
  }, [isCurrent, positionMs, wordLines]);

  const activeLineIdx = selected.lineIdx;
  const focusedLine = wordLines[activeLineIdx] ?? null;
  const focusedWord = focusedLine?.syllables[selected.wordIdx] ?? null;

  const updateSyllable = useCallback(
    (lineIdx: number, wordIdx: number, patch: Partial<LyricSyllable>) => {
      const next = wordLinesRef.current.map((line, lIdx) => {
        if (lIdx !== lineIdx) return line;
        const syls = line.syllables.map((s, wIdx) => {
          if (wIdx !== wordIdx) return s;
          const startMs = Math.max(0, Math.round(patch.startMs ?? s.startMs));
          const endMs = Math.max(startMs + 30, Math.round(patch.endMs ?? s.endMs));
          return { ...s, ...patch, startMs, endMs };
        });
        return {
          ...line,
          startMs: syls[0]?.startMs ?? line.startMs,
          endMs: Math.max(
            syls[0]?.startMs ?? line.startMs,
            ...syls.map((s) => s.endMs),
          ),
          syllables: syls,
        };
      });
      onChange(next);
    },
    [onChange],
  );

  const splitSelectedSyllable = useCallback(() => {
    const sel = selectedRef.current;
    const line = wordLinesRef.current[sel.lineIdx];
    const syl = line?.syllables[sel.wordIdx];
    if (!syl) return;

    const trailingSpace = syl.text.endsWith(" ");
    const core = trailingSpace ? syl.text.slice(0, -1) : syl.text;
    if (core.length < 2) return;

    const hyphenIdx = core.indexOf("-", 1);
    const splitAt =
      hyphenIdx > 0 && hyphenIdx < core.length - 1
        ? hyphenIdx + 1
        : Math.ceil(core.length / 2);
    const leftText = core.slice(0, splitAt);
    const rightText = core.slice(splitAt) + (trailingSpace ? " " : "");
    const midMs = Math.round((syl.startMs + syl.endMs) / 2);

    const next = wordLinesRef.current.map((l, lIdx) => {
      if (lIdx !== sel.lineIdx) return l;
      const syls = [...l.syllables];
      syls.splice(
        sel.wordIdx,
        1,
        {
          startMs: syl.startMs,
          endMs: Math.max(syl.startMs + 30, midMs),
          text: leftText,
        },
        {
          startMs: Math.max(syl.startMs + 30, midMs),
          endMs: Math.max(midMs + 30, syl.endMs),
          text: rightText,
        },
      );
      return { ...l, syllables: syls };
    });
    onChange(next);
  }, [onChange]);

  const mergeWithNext = useCallback(() => {
    const sel = selectedRef.current;
    const line = wordLinesRef.current[sel.lineIdx];
    if (!line || sel.wordIdx >= line.syllables.length - 1) return;
    const a = line.syllables[sel.wordIdx];
    const b = line.syllables[sel.wordIdx + 1];

    const next = wordLinesRef.current.map((l, lIdx) => {
      if (lIdx !== sel.lineIdx) return l;
      const syls = [...l.syllables];
      syls.splice(sel.wordIdx, 2, {
        startMs: a.startMs,
        endMs: Math.max(a.startMs + 30, b.endMs),
        text: `${a.text}${b.text}`,
      });
      return { ...l, syllables: syls };
    });
    onChange(next);
  }, [onChange]);

  const toggleDuet = useCallback(
    (lineIdx: number) => {
      const next = wordLinesRef.current.map((l, idx) =>
        idx === lineIdx ? { ...l, oppositeAligned: !l.oppositeAligned } : l,
      );
      onChange(next);
    },
    [onChange],
  );

  const tapWord = useCallback(async () => {
    const sel = selectedRef.current;
    const lines = wordLinesRef.current;
    if (!lines.length) return;
    const lIdx = sel.lineIdx;
    const wIdx = sel.wordIdx;
    const line = lines[lIdx];
    if (!line || !line.syllables[wIdx]) return;

    const nowMs = Math.max(0, Math.round(await getExactPositionMs()));

    const next = lines.map((l, idx) => {
      if (idx === lIdx) {
        const syls = l.syllables.map((s, k) => {
          if (k === wIdx - 1) {
            return { ...s, endMs: Math.max(s.startMs + 40, nowMs) };
          }
          if (k === wIdx) {
            const dur = Math.max(180, s.endMs - s.startMs);
            return { ...s, startMs: nowMs, endMs: nowMs + dur };
          }
          return s;
        });
        return {
          ...l,
          startMs: syls[0].startMs,
          endMs: Math.max(l.endMs, ...syls.map((s) => s.endMs)),
          syllables: syls,
        };
      }
      if (wIdx === 0 && idx === lIdx - 1 && l.syllables.length > 0) {
        const lastIdx = l.syllables.length - 1;
        const syls = l.syllables.map((s, k) =>
          k === lastIdx
            ? { ...s, endMs: Math.min(nowMs, Math.max(s.startMs + 40, s.endMs)) }
            : s,
        );
        return {
          ...l,
          endMs: syls[lastIdx].endMs,
          syllables: syls,
        };
      }
      return l;
    });

    onChange(next);

    if (wIdx + 1 < line.syllables.length) {
      setSelected({ lineIdx: lIdx, wordIdx: wIdx + 1 });
    } else if (lIdx + 1 < lines.length && lines[lIdx + 1].syllables.length > 0) {
      setSelected({ lineIdx: lIdx + 1, wordIdx: 0 });
    }
  }, [getExactPositionMs, onChange]);

  // Keyboard shortcuts: Space for tap-sync, Left/Right arrows to nudge selected word ±25ms
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable)
      ) {
        return;
      }
      if (tapSyncActive && event.code === "Space") {
        event.preventDefault();
        void tapWord();
        return;
      }
      const sel = selectedRef.current;
      const syl = wordLinesRef.current[sel.lineIdx]?.syllables[sel.wordIdx];
      if (!syl) return;
      if (event.key === "ArrowLeft" && event.altKey) {
        event.preventDefault();
        updateSyllable(sel.lineIdx, sel.wordIdx, {
          startMs: Math.max(0, syl.startMs - 25),
          endMs: Math.max(30, syl.endMs - 25),
        });
      } else if (event.key === "ArrowRight" && event.altKey) {
        event.preventDefault();
        updateSyllable(sel.lineIdx, sel.wordIdx, {
          startMs: syl.startMs + 25,
          endMs: syl.endMs + 25,
        });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [tapSyncActive, tapWord, updateSyllable]);

  // Direct-manipulation drag handlers for the Stage timeline pills
  const startDrag = (
    event: ReactPointerEvent,
    lineIdx: number,
    wordIdx: number,
    kind: DragKind,
    windowSpanMs: number,
  ) => {
    event.stopPropagation();
    const track = timelineRef.current;
    const syl = wordLinesRef.current[lineIdx]?.syllables[wordIdx];
    if (!track || !syl) return;
    setSelected({ lineIdx, wordIdx });
    dragRef.current = {
      lineIdx,
      wordIdx,
      kind,
      originX: event.clientX,
      origStartMs: syl.startMs,
      origEndMs: syl.endMs,
      windowSpanMs,
      trackWidth: Math.max(1, track.clientWidth),
    };
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  };

  const onDragMove = (event: ReactPointerEvent) => {
    const drag = dragRef.current;
    if (!drag) return;
    const dx = event.clientX - drag.originX;
    const deltaMs = Math.round((dx / drag.trackWidth) * drag.windowSpanMs);
    if (drag.kind === "move") {
      const dur = drag.origEndMs - drag.origStartMs;
      const nextStart = Math.max(0, drag.origStartMs + deltaMs);
      updateSyllable(drag.lineIdx, drag.wordIdx, {
        startMs: nextStart,
        endMs: nextStart + dur,
      });
    } else if (drag.kind === "start") {
      const nextStart = Math.max(
        0,
        Math.min(drag.origEndMs - 40, drag.origStartMs + deltaMs),
      );
      updateSyllable(drag.lineIdx, drag.wordIdx, { startMs: nextStart });
    } else {
      const nextEnd = Math.max(drag.origStartMs + 40, drag.origEndMs + deltaMs);
      updateSyllable(drag.lineIdx, drag.wordIdx, { endMs: nextEnd });
    }
  };

  const endDrag = () => {
    dragRef.current = null;
  };

  if (!wordLines.length) {
    return (
      <div className={styles.empty}>
        <div className={styles.emptyTitle}>No word-synced lines yet</div>
        <p>
          Convert your line-by-line lyrics into editable words, or import a{" "}
          <code>.ttml</code> file.
        </p>
        <button
          type="button"
          className={`${ui.button} ${ui.primary} ${styles.addLine}`}
          onClick={onConvertFromLines}
        >
          <Sparkles size={14} />
          Split lines into words
        </button>
      </div>
    );
  }

  // Compute padded time window for the focused line's interactive stage timeline
  const padMs = 160;
  const winStart = focusedLine ? Math.max(0, focusedLine.startMs - padMs) : 0;
  const winEnd = focusedLine
    ? Math.max(winStart + 600, focusedLine.endMs + padMs)
    : 1000;
  const winSpan = Math.max(1, winEnd - winStart);
  const stagePlayheadPct =
    isCurrent && positionMs >= winStart && positionMs <= winEnd
      ? ((positionMs - winStart) / winSpan) * 100
      : null;

  return (
    <div className={styles.wordStudio}>
      {/* Live Karaoke Stage + Direct-Manipulation Draggable Timeline */}
      {focusedLine && focusedWord ? (
        <section className={styles.stageCard}>
          <div className={styles.stageTopRow}>
            <span className={styles.stageBadge}>
              Line {activeLineIdx + 1} · {formatLrcTime(focusedLine.startMs)} –{" "}
              {formatLrcTime(focusedLine.endMs)}
            </span>
            <div className={styles.stageTopActions}>
              {playingLineIdx >= 0 && playingLineIdx !== activeLineIdx ? (
                <button
                  type="button"
                  className={styles.stageChipBtn}
                  onClick={() =>
                    setSelected({ lineIdx: playingLineIdx, wordIdx: 0 })
                  }
                >
                  Follow playback
                </button>
              ) : null}
              <button
                type="button"
                className={`${styles.stageChipBtn} ${
                  tapSyncActive ? styles.stageChipBtnActive : ""
                }`}
                onClick={() => setTapSyncActive((v) => !v)}
              >
                <Crosshair size={12} />
                {tapSyncActive ? "Tap-sync ON (Space)" : "Tap-sync"}
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={onConvertFromLines}
                title="Re-split all lines from LRC view"
              >
                <RotateCcw size={12} />
                Re-split
              </button>
            </div>
          </div>

          {/* Big luminous live-preview line */}
          <div
            className={`${styles.stagePreview} ${
              focusedLine.oppositeAligned ? styles.stagePreviewRight : ""
            }`}
          >
            {focusedLine.syllables.map((syl, wIdx) => {
              const isSel = selected.wordIdx === wIdx;
              const fillPct =
                !isCurrent || positionMs <= syl.startMs
                  ? 0
                  : positionMs >= syl.endMs
                    ? 100
                    : ((positionMs - syl.startMs) /
                        Math.max(1, syl.endMs - syl.startMs)) *
                      100;
              const joined =
                !syl.text.endsWith(" ") && wIdx < focusedLine.syllables.length - 1;
              return (
                <button
                  key={`${focusedLine.id}-pv-${wIdx}`}
                  type="button"
                  className={`${styles.stageWord} ${
                    isSel ? styles.stageWordSelected : ""
                  } ${joined ? styles.stageWordJoined : ""}`}
                  style={{ ["--fill" as string]: `${fillPct.toFixed(1)}%` }}
                  onClick={() => {
                    setSelected({ lineIdx: activeLineIdx, wordIdx: wIdx });
                    if (isCurrent) onSeek(syl.startMs / 1000);
                  }}
                >
                  {syl.text.trim() || "·"}
                </button>
              );
            })}
          </div>

          {/* Interactive Draggable Pill Timeline */}
          <div
            ref={timelineRef}
            className={styles.stageTimeline}
            onPointerMove={onDragMove}
            onPointerUp={endDrag}
            onPointerCancel={endDrag}
          >
            {focusedLine.syllables.map((syl, wIdx) => {
              const leftPct = ((syl.startMs - winStart) / winSpan) * 100;
              const widthPct = Math.max(
                3.5,
                ((syl.endMs - syl.startMs) / winSpan) * 100,
              );
              const isSel = selected.wordIdx === wIdx;
              const isPlaying =
                isCurrent && positionMs >= syl.startMs && positionMs < syl.endMs;
              return (
                <div
                  key={`${focusedLine.id}-pill-${wIdx}`}
                  className={`${styles.stagePill} ${
                    isSel ? styles.stagePillSelected : ""
                  } ${isPlaying ? styles.stagePillPlaying : ""}`}
                  style={{
                    left: `${Math.max(0, Math.min(96.5, leftPct))}%`,
                    width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                  }}
                  onPointerDown={(e) =>
                    startDrag(e, activeLineIdx, wIdx, "move", winSpan)
                  }
                  title="Drag to slide timing; drag left/right edge to resize"
                >
                  <span
                    className={styles.stageHandleLeft}
                    onPointerDown={(e) =>
                      startDrag(e, activeLineIdx, wIdx, "start", winSpan)
                    }
                  />
                  <span className={styles.stagePillLabel}>
                    {syl.text.trim() || "·"}
                  </span>
                  <span
                    className={styles.stageHandleRight}
                    onPointerDown={(e) =>
                      startDrag(e, activeLineIdx, wIdx, "end", winSpan)
                    }
                  />
                </div>
              );
            })}
            {stagePlayheadPct != null ? (
              <div
                className={styles.stagePlayhead}
                style={{ left: `${stagePlayheadPct}%` }}
              />
            ) : null}
          </div>

          {/* Sleek single-row inspector bar */}
          <div className={styles.stageInspector}>
            <input
              className={styles.stageWordInput}
              value={focusedWord.text}
              onChange={(e) =>
                updateSyllable(activeLineIdx, selected.wordIdx, {
                  text: e.target.value,
                })
              }
              aria-label="Selected word text"
            />
            <span className={styles.stageTimeSpan}>
              {formatLrcTime(focusedWord.startMs)} → {formatLrcTime(focusedWord.endMs)}
              <span className={styles.stageDur}>
                {Math.round(focusedWord.endMs - focusedWord.startMs)}ms
              </span>
            </span>
            <div className={styles.stageInspectorBtns}>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={splitSelectedSyllable}
                title="Split word into two syllables"
              >
                <Scissors size={12} />
                Split
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={mergeWithNext}
                disabled={selected.wordIdx >= focusedLine.syllables.length - 1}
                title="Merge with next syllable"
              >
                <Merge size={12} />
                Merge
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={() => toggleDuet(activeLineIdx)}
                title="Toggle duet vocal alignment (v1 / v2)"
              >
                {focusedLine.oppositeAligned ? (
                  <>
                    <AlignRight size={12} /> v2
                  </>
                ) : (
                  <>
                    <AlignLeft size={12} /> v1
                  </>
                )}
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={() => onSeek(focusedWord.startMs / 1000)}
                disabled={!isCurrent}
                title="Play from selected word"
              >
                <Play size={12} />
                Play
              </button>
              {tapSyncActive ? (
                <button
                  type="button"
                  className={styles.stageTapBtn}
                  onClick={() => void tapWord()}
                  disabled={!isCurrent}
                >
                  Tap <kbd>Space</kbd>
                </button>
              ) : null}
            </div>
          </div>
        </section>
      ) : null}

      {/* Clean, Airy Flowing Lyrics Sheet */}
      <div className={styles.lyricSheet}>
        {wordLines.map((line, lIdx) => {
          const isFocused = lIdx === activeLineIdx;
          const isLinePlaying = lIdx === playingLineIdx;
          return (
            <div
              key={line.id}
              className={`${styles.sheetRow} ${
                isFocused ? styles.sheetRowFocused : ""
              } ${isLinePlaying ? styles.sheetRowPlaying : ""} ${
                line.oppositeAligned ? styles.sheetRowRight : ""
              }`}
              onClick={() => {
                if (activeLineIdx !== lIdx) {
                  setSelected({ lineIdx: lIdx, wordIdx: 0 });
                }
              }}
            >
              <button
                type="button"
                className={styles.sheetTime}
                onClick={(e) => {
                  e.stopPropagation();
                  setSelected({ lineIdx: lIdx, wordIdx: 0 });
                  if (isCurrent) onSeek(line.startMs / 1000);
                }}
                title="Select line & seek"
              >
                {formatShortTime(line.startMs)}
              </button>
              <div className={styles.sheetWords}>
                {line.syllables.map((syl, wIdx) => {
                  const isSel = isFocused && selected.wordIdx === wIdx;
                  const isWordPlaying =
                    isCurrent &&
                    positionMs >= syl.startMs &&
                    positionMs < syl.endMs;
                  const joined =
                    !syl.text.endsWith(" ") && wIdx < line.syllables.length - 1;
                  return (
                    <button
                      key={`${line.id}-sw-${wIdx}`}
                      type="button"
                      className={`${styles.sheetWord} ${
                        isSel ? styles.sheetWordSelected : ""
                      } ${isWordPlaying ? styles.sheetWordPlaying : ""} ${
                        joined ? styles.sheetWordJoined : ""
                      }`}
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelected({ lineIdx: lIdx, wordIdx: wIdx });
                      }}
                      onDoubleClick={(e) => {
                        e.stopPropagation();
                        if (isCurrent) onSeek(syl.startMs / 1000);
                      }}
                    >
                      {syl.text.trim() || "·"}
                    </button>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
