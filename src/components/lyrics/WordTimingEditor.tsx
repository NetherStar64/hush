import {
  AlignLeft,
  AlignRight,
  Crosshair,
  Merge,
  Play,
  Scissors,
  Sparkles,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { formatLrcTime, parseLrcTime } from "../../lib/lyrics";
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

function WordTimeInput({
  value,
  label,
  onCommit,
}: {
  value: number;
  label: string;
  onCommit: (ms: number) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(formatLrcTime(value));

  useEffect(() => {
    if (!editing) setDraft(formatLrcTime(value));
  }, [value, editing]);

  const commit = () => {
    const parsed = parseLrcTime(draft);
    setEditing(false);
    if (parsed != null && parsed >= 0) {
      onCommit(parsed);
      setDraft(formatLrcTime(parsed));
    } else {
      setDraft(formatLrcTime(value));
    }
  };

  return (
    <input
      className={styles.wordTimeInput}
      value={draft}
      aria-label={label}
      spellCheck={false}
      onFocus={(e) => {
        setEditing(true);
        e.currentTarget.select();
      }}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          e.currentTarget.blur();
        } else if (e.key === "Escape") {
          e.preventDefault();
          setDraft(formatLrcTime(value));
          setEditing(false);
          e.currentTarget.blur();
        }
      }}
    />
  );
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
  const [selected, setSelected] = useState<{ lineIdx: number; wordIdx: number } | null>(
    () => (wordLines[0]?.syllables.length ? { lineIdx: 0, wordIdx: 0 } : null),
  );
  const [tapSyncActive, setTapSyncActive] = useState(false);

  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const wordLinesRef = useRef(wordLines);
  wordLinesRef.current = wordLines;

  // Keep selection valid if lines change
  useEffect(() => {
    if (!selected) return;
    const line = wordLines[selected.lineIdx];
    if (!line || !line.syllables[selected.wordIdx]) {
      setSelected(
        wordLines[0]?.syllables.length ? { lineIdx: 0, wordIdx: 0 } : null,
      );
    }
  }, [wordLines, selected]);

  const updateSyllable = useCallback(
    (lineIdx: number, wordIdx: number, patch: Partial<LyricSyllable>) => {
      const next = wordLinesRef.current.map((line, lIdx) => {
        if (lIdx !== lineIdx) return line;
        const syls = line.syllables.map((s, wIdx) => {
          if (wIdx !== wordIdx) return s;
          const updated = { ...s, ...patch };
          updated.startMs = Math.max(0, Math.round(updated.startMs));
          updated.endMs = Math.max(
            updated.startMs + 20,
            Math.round(updated.endMs),
          );
          return updated;
        });
        return {
          ...line,
          startMs: syls[0]?.startMs ?? line.startMs,
          endMs: syls[syls.length - 1]?.endMs ?? line.endMs,
          syllables: syls,
        };
      });
      onChange(next);
    },
    [onChange],
  );

  const splitSelectedSyllable = useCallback(() => {
    const sel = selectedRef.current;
    if (!sel) return;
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
        { startMs: syl.startMs, endMs: Math.max(syl.startMs + 20, midMs), text: leftText },
        {
          startMs: Math.max(syl.startMs + 20, midMs),
          endMs: Math.max(midMs + 20, syl.endMs),
          text: rightText,
        },
      );
      return { ...l, syllables: syls };
    });
    onChange(next);
  }, [onChange]);

  const mergeWithNext = useCallback(() => {
    const sel = selectedRef.current;
    if (!sel) return;
    const line = wordLinesRef.current[sel.lineIdx];
    if (!line || sel.wordIdx >= line.syllables.length - 1) return;
    const a = line.syllables[sel.wordIdx];
    const b = line.syllables[sel.wordIdx + 1];

    const next = wordLinesRef.current.map((l, lIdx) => {
      if (lIdx !== sel.lineIdx) return l;
      const syls = [...l.syllables];
      syls.splice(sel.wordIdx, 2, {
        startMs: a.startMs,
        endMs: Math.max(a.startMs + 20, b.endMs),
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
    const lIdx = sel?.lineIdx ?? 0;
    const wIdx = sel?.wordIdx ?? 0;
    const line = lines[lIdx];
    if (!line || !line.syllables[wIdx]) return;

    const nowMs = Math.max(0, Math.round(await getExactPositionMs()));

    const next = lines.map((l, idx) => {
      // Close previous word on the same line (or last word of previous line)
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
          endMs: Math.max(l.endMs, syls[syls.length - 1].endMs),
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

    // Advance selection to next word or first word of next line
    if (wIdx + 1 < line.syllables.length) {
      setSelected({ lineIdx: lIdx, wordIdx: wIdx + 1 });
    } else if (lIdx + 1 < lines.length && lines[lIdx + 1].syllables.length > 0) {
      setSelected({ lineIdx: lIdx + 1, wordIdx: 0 });
    }
  }, [getExactPositionMs, onChange]);

  // Keyboard shortcut: Space taps next word when Tap-Sync mode is enabled
  useEffect(() => {
    if (!tapSyncActive) return;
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
      if (event.code === "Space") {
        event.preventDefault();
        void tapWord();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [tapSyncActive, tapWord]);

  const selectedWord = useMemo(() => {
    if (!selected) return null;
    const line = wordLines[selected.lineIdx];
    const syl = line?.syllables[selected.wordIdx];
    if (!line || !syl) return null;
    return { line, syl, ...selected };
  }, [selected, wordLines]);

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

  return (
    <div className={styles.wordStudio}>
      <div className={styles.wordStudioBar}>
        <button
          type="button"
          className={`${ui.button} ${tapSyncActive ? ui.primary : ui.ghost}`}
          onClick={() => setTapSyncActive((v) => !v)}
        >
          <Crosshair size={14} />
          {tapSyncActive ? "Tap-sync ON (Space)" : "Tap-sync words"}
        </button>
        {tapSyncActive ? (
          <button
            type="button"
            className={styles.tapButton}
            onClick={() => void tapWord()}
            disabled={!isCurrent}
          >
            Tap word <kbd>Space</kbd>
          </button>
        ) : null}
        <button
          type="button"
          className={`${ui.button} ${ui.ghost}`}
          onClick={onConvertFromLines}
          title="Rebuild word timings from the Lines (LRC) view"
        >
          <Sparkles size={14} />
          Re-split from lines
        </button>
      </div>

      {selectedWord ? (
        <div className={styles.wordInspector}>
          <div className={styles.wordInspectorGroup}>
            <span className={styles.wordInspectorLabel}>Word / syllable</span>
            <input
              className={styles.wordTextInput}
              value={selectedWord.syl.text}
              onChange={(e) =>
                updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                  text: e.target.value,
                })
              }
              aria-label="Word text"
            />
          </div>

          <div className={styles.wordInspectorGroup}>
            <span className={styles.wordInspectorLabel}>Start</span>
            <div className={styles.wordTimeStepper}>
              <button
                type="button"
                className={styles.nudgeBtn}
                onClick={() =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    startMs: Math.max(0, selectedWord.syl.startMs - 50),
                  })
                }
              >
                −50
              </button>
              <WordTimeInput
                value={selectedWord.syl.startMs}
                label="Word start time"
                onCommit={(ms) =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    startMs: ms,
                  })
                }
              />
              <button
                type="button"
                className={styles.nudgeBtn}
                onClick={() =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    startMs: selectedWord.syl.startMs + 50,
                  })
                }
              >
                +50
              </button>
            </div>
          </div>

          <div className={styles.wordInspectorGroup}>
            <span className={styles.wordInspectorLabel}>End</span>
            <div className={styles.wordTimeStepper}>
              <button
                type="button"
                className={styles.nudgeBtn}
                onClick={() =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    endMs: Math.max(
                      selectedWord.syl.startMs + 20,
                      selectedWord.syl.endMs - 50,
                    ),
                  })
                }
              >
                −50
              </button>
              <WordTimeInput
                value={selectedWord.syl.endMs}
                label="Word end time"
                onCommit={(ms) =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    endMs: ms,
                  })
                }
              />
              <button
                type="button"
                className={styles.nudgeBtn}
                onClick={() =>
                  updateSyllable(selectedWord.lineIdx, selectedWord.wordIdx, {
                    endMs: selectedWord.syl.endMs + 50,
                  })
                }
              >
                +50
              </button>
            </div>
          </div>

          <div className={styles.wordInspectorActions}>
            <button
              type="button"
              className={styles.toolButton}
              onClick={splitSelectedSyllable}
              title="Split into two syllables"
            >
              <Scissors size={13} />
              Split
            </button>
            <button
              type="button"
              className={styles.toolButton}
              onClick={mergeWithNext}
              disabled={
                selectedWord.wordIdx >= selectedWord.line.syllables.length - 1
              }
              title="Merge with next syllable"
            >
              <Merge size={13} />
              Merge
            </button>
            <button
              type="button"
              className={styles.toolButton}
              onClick={() => onSeek(selectedWord.syl.startMs / 1000)}
              disabled={!isCurrent}
              title="Jump playback to this word"
            >
              <Play size={13} />
              Play
            </button>
          </div>
        </div>
      ) : null}

      <div className={styles.wordLinesList}>
        {wordLines.map((line, lIdx) => {
          const lineSpan = Math.max(1, line.endMs - line.startMs);
          const isLinePlaying =
            isCurrent && positionMs >= line.startMs && positionMs <= line.endMs;
          const playheadPct = isLinePlaying
            ? Math.min(100, Math.max(0, ((positionMs - line.startMs) / lineSpan) * 100))
            : null;

          return (
            <div
              key={line.id}
              className={`${styles.wordLineCard} ${
                isLinePlaying ? styles.wordLineCardActive : ""
              }`}
            >
              <div className={styles.wordLineHead}>
                <span className={styles.wordLineIndex}>{lIdx + 1}</span>
                <button
                  type="button"
                  className={styles.wordLineTimeBtn}
                  onClick={() => onSeek(line.startMs / 1000)}
                  disabled={!isCurrent}
                  title="Seek to line start"
                >
                  {formatLrcTime(line.startMs)} – {formatLrcTime(line.endMs)}
                </button>
                <button
                  type="button"
                  className={styles.toolButton}
                  onClick={() => toggleDuet(lIdx)}
                  title="Toggle duet / opposite alignment (v1 / v2)"
                >
                  {line.oppositeAligned ? (
                    <>
                      <AlignRight size={13} /> v2
                    </>
                  ) : (
                    <>
                      <AlignLeft size={13} /> v1
                    </>
                  )}
                </button>
              </div>

              {/* Visual proportional timeline bar */}
              <div className={styles.wordTimeline}>
                {line.syllables.map((syl, wIdx) => {
                  const leftPct = ((syl.startMs - line.startMs) / lineSpan) * 100;
                  const widthPct = Math.max(
                    2,
                    ((syl.endMs - syl.startMs) / lineSpan) * 100,
                  );
                  const isSel =
                    selected?.lineIdx === lIdx && selected?.wordIdx === wIdx;
                  const isWordPlaying =
                    isCurrent &&
                    positionMs >= syl.startMs &&
                    positionMs < syl.endMs;
                  return (
                    <button
                      key={`${line.id}-bar-${wIdx}`}
                      type="button"
                      className={`${styles.wordBarBlock} ${
                        isSel ? styles.wordBarBlockSelected : ""
                      } ${isWordPlaying ? styles.wordBarBlockPlaying : ""}`}
                      style={{
                        left: `${Math.max(0, Math.min(98, leftPct))}%`,
                        width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                      }}
                      onClick={() => {
                        setSelected({ lineIdx: lIdx, wordIdx: wIdx });
                        if (isCurrent) onSeek(syl.startMs / 1000);
                      }}
                      title={`${syl.text.trim()} (${formatLrcTime(syl.startMs)} – ${formatLrcTime(syl.endMs)})`}
                    >
                      <span>{syl.text.trim()}</span>
                    </button>
                  );
                })}
                {playheadPct != null ? (
                  <div
                    className={styles.wordTimelineCursor}
                    style={{ left: `${playheadPct}%` }}
                  />
                ) : null}
              </div>

              {/* Clickable word / syllable chips */}
              <div className={styles.wordChips}>
                {line.syllables.map((syl, wIdx) => {
                  const isSel =
                    selected?.lineIdx === lIdx && selected?.wordIdx === wIdx;
                  const isWordPlaying =
                    isCurrent &&
                    positionMs >= syl.startMs &&
                    positionMs < syl.endMs;
                  const joinedToNext =
                    !syl.text.endsWith(" ") && wIdx < line.syllables.length - 1;
                  return (
                    <button
                      key={`${line.id}-chip-${wIdx}`}
                      type="button"
                      className={`${styles.wordChip} ${
                        isSel ? styles.wordChipSelected : ""
                      } ${isWordPlaying ? styles.wordChipPlaying : ""} ${
                        joinedToNext ? styles.wordChipJoined : ""
                      }`}
                      onClick={() => {
                        setSelected({ lineIdx: lIdx, wordIdx: wIdx });
                      }}
                      onDoubleClick={() => {
                        if (isCurrent) onSeek(syl.startMs / 1000);
                      }}
                    >
                      <span className={styles.wordChipText}>
                        {syl.text.trim() || "·"}
                      </span>
                      <span className={styles.wordChipMs}>
                        {formatLrcTime(syl.startMs)}
                      </span>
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
