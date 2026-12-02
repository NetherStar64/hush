import {
  AlignLeft,
  AlignRight,
  Crosshair,
  Merge,
  MessageCircle,
  Pause,
  Play,
  Redo2,
  Repeat,
  RotateCcw,
  Scissors,
  Sparkles,
  Trash2,
  Undo2,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";

import { api } from "../../lib/ipc";
import { formatLrcTime } from "../../lib/lyrics";
import {
  splitInlineBackground,
  SYNC_TIME_OFFSET_MS,
} from "../../lib/lyricsEngine";
import type { EditorWaveform, LyricLine, LyricSyllable } from "../../lib/types";
import { usePlayer } from "../../store/player";
import styles from "../../styles/lyrics.module.css";
import ui from "../../styles/ui.module.css";

export interface EditableWordLine {
  id: string;
  startMs: number;
  endMs: number;
  oppositeAligned: boolean;
  isBackground: boolean;
  syllables: LyricSyllable[];
  background: LyricSyllable[];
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

    const split = splitInlineBackground(line);
    const syllables: LyricSyllable[] = split.leadSyllables?.length
      ? split.leadSyllables.map((s) => ({
          startMs: Math.max(0, Math.round(s.startMs)),
          endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
          text: s.text,
          isBackground: s.isBackground,
        }))
      : splitTextToWords(split.leadText, startMs, fallbackEnd);

    const background: LyricSyllable[] = split.background?.length
      ? split.background.map((s) => ({
          startMs: Math.max(0, Math.round(s.startMs)),
          endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
          text: s.text,
          isBackground: true,
        }))
      : [];

    const allEnds = [
      fallbackEnd,
      ...syllables.map((s) => s.endMs),
      ...background.map((s) => s.endMs),
    ];
    const allStarts = [
      startMs,
      ...syllables.map((s) => s.startMs),
      ...background.map((s) => s.startMs),
    ];

    return {
      id: nextWordLineId(),
      startMs: Math.min(...allStarts),
      endMs: Math.max(...allEnds),
      oppositeAligned: Boolean(line.oppositeAligned),
      isBackground: Boolean(line.isBackground),
      syllables,
      background,
    };
  });
}

/** Convert editable word lines back into `LyricLine[]` for TTML serialization. */
export function wordLinesToLyricLines(lines: EditableWordLine[]): LyricLine[] {
  return lines
    .filter((line) => line.syllables.length > 0 || line.background.length > 0)
    .map((line) => {
      const syls = line.syllables.map((s) => ({
        startMs: Math.max(0, Math.round(s.startMs)),
        endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
        text: s.text,
        isBackground: s.isBackground,
      }));
      const bg = line.background.map((s) => ({
        startMs: Math.max(0, Math.round(s.startMs)),
        endMs: Math.max(Math.round(s.startMs) + 1, Math.round(s.endMs)),
        text: s.text,
        isBackground: true,
      }));
      const text = syls.map((s) => s.text).join("").trim();
      const allStarts = [...syls.map((s) => s.startMs), ...bg.map((s) => s.startMs)];
      const allEnds = [...syls.map((s) => s.endMs), ...bg.map((s) => s.endMs)];
      return {
        startMs: allStarts.length ? Math.min(...allStarts) : line.startMs,
        endMs: allEnds.length ? Math.max(...allEnds) : line.endMs,
        text,
        syllables: syls.length ? syls : undefined,
        background: bg.length ? bg : undefined,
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

type LaneKind = "lead" | "bg";
type DragKind = "move" | "start" | "end";

interface Selection {
  lineIdx: number;
  lane: LaneKind;
  wordIdx: number;
}

interface DragState {
  lineIdx: number;
  lane: LaneKind;
  wordIdx: number;
  kind: DragKind;
  originX: number;
  origStartMs: number;
  origEndMs: number;
  windowSpanMs: number;
  trackWidth: number;
}

const SPEED_OPTIONS = [0.5, 0.75, 1] as const;

interface WordTimingEditorProps {
  trackId: string;
  durationSec: number;
  wordLines: EditableWordLine[];
  positionMs: number;
  isCurrent: boolean;
  playing: boolean;
  onPlayToggle: () => void;
  onChange: (next: EditableWordLine[]) => void;
  onSeek: (seconds: number) => void;
  onConvertFromLines: () => void;
  getExactPositionMs: () => Promise<number>;
}

export function WordTimingEditor({
  trackId,
  durationSec,
  wordLines,
  positionMs,
  isCurrent,
  playing,
  onPlayToggle,
  onChange,
  onSeek,
  onConvertFromLines,
  getExactPositionMs,
}: WordTimingEditorProps) {
  const [selected, setSelected] = useState<Selection>(() => ({
    lineIdx: 0,
    lane: "lead",
    wordIdx: 0,
  }));
  const [tapSyncActive, setTapSyncActive] = useState(false);
  const [loopLine, setLoopLine] = useState(false);
  const [rate, setRate] = useState<number>(1);
  const [zoom, setZoom] = useState<number>(1);
  const [hiResWave, setHiResWave] = useState<EditorWaveform | null>(null);
  const [loadingWave, setLoadingWave] = useState(false);

  // 60fps monotonic clock subscribed directly to usePlayer (identical to LyricsPanel)
  const [smoothPosMs, setSmoothPosMs] = useState<number>(
    () => (isCurrent ? usePlayer.getState().position * 1000 : 0) + SYNC_TIME_OFFSET_MS,
  );
  const clockRef = useRef({
    targetMs: isCurrent ? usePlayer.getState().position * 1000 : 0,
    targetAt: performance.now(),
    smoothMs: isCurrent ? usePlayer.getState().position * 1000 : 0,
    lastFrameAt: performance.now(),
  });
  const rateRef = useRef(rate);
  rateRef.current = rate;

  useEffect(() => {
    const now = performance.now();
    const initial = isCurrent ? usePlayer.getState().position * 1000 : 0;
    clockRef.current = {
      targetMs: initial,
      targetAt: now,
      smoothMs: initial,
      lastFrameAt: now,
    };
    setSmoothPosMs(initial + SYNC_TIME_OFFSET_MS);

    return usePlayer.subscribe((state, prev) => {
      if (!isCurrent) return;
      if (state.position !== prev.position || state.status !== prev.status) {
        const t = performance.now();
        const rawMs = state.position * 1000;
        const clock = clockRef.current;
        clock.targetMs = rawMs;
        clock.targetAt = t;
        if (
          Math.abs(rawMs - clock.smoothMs) > 450 ||
          state.status !== "playing"
        ) {
          clock.smoothMs = rawMs;
          clock.lastFrameAt = t;
          setSmoothPosMs(rawMs + SYNC_TIME_OFFSET_MS);
        }
      }
    });
  }, [trackId, isCurrent]);

  useEffect(() => {
    if (!playing || !isCurrent) {
      const rawMs = isCurrent ? usePlayer.getState().position * 1000 : 0;
      clockRef.current.targetMs = rawMs;
      clockRef.current.smoothMs = rawMs;
      setSmoothPosMs(rawMs + SYNC_TIME_OFFSET_MS);
      return;
    }
    let raf = 0;
    clockRef.current.lastFrameAt = performance.now();
    const tick = () => {
      const now = performance.now();
      const clock = clockRef.current;
      const dtMs = Math.min(Math.max(1, now - clock.lastFrameAt), 64);
      clock.lastFrameAt = now;
      const r = rateRef.current;
      const estimated =
        clock.targetMs + Math.min(now - clock.targetAt, 400) * r;
      const diff = estimated - clock.smoothMs;
      if (Math.abs(diff) > 450) {
        clock.smoothMs = estimated;
      } else if (diff >= 0) {
        clock.smoothMs += dtMs * r + diff * 0.14;
      } else {
        clock.smoothMs += dtMs * r * Math.max(0.55, 1 + diff / 250);
      }
      setSmoothPosMs(clock.smoothMs + SYNC_TIME_OFFSET_MS);
      raf = window.requestAnimationFrame(tick);
    };
    raf = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(raf);
  }, [playing, isCurrent]);

  // Fetch high-resolution 20ms (50fps) waveform for syllable-level alignment
  useEffect(() => {
    if (!trackId) return;
    let cancelled = false;
    setHiResWave(null);
    setLoadingWave(true);
    void api
      .getEditorWaveform(trackId)
      .then((wf) => {
        if (!cancelled) setHiResWave(wf);
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setLoadingWave(false);
      });
    return () => {
      cancelled = true;
    };
  }, [trackId]);

  const waveCanvasRef = useRef<HTMLCanvasElement>(null);

  const dragRef = useRef<DragState | null>(null);
  const timelineTrackRef = useRef<HTMLDivElement>(null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const wordLinesRef = useRef(wordLines);
  wordLinesRef.current = wordLines;

  // Undo / Redo history for Word & Syllable edits
  const undoStackRef = useRef<EditableWordLine[][]>([]);
  const redoStackRef = useRef<EditableWordLine[][]>([]);
  const [historyCounts, setHistoryCounts] = useState({ undo: 0, redo: 0 });
  const textEditSnapshotTakenRef = useRef(false);

  const cloneWordLines = useCallback(
    (list: EditableWordLine[]): EditableWordLine[] =>
      list.map((line) => ({
        ...line,
        syllables: line.syllables.map((s) => ({ ...s })),
        background: line.background.map((s) => ({ ...s })),
      })),
    [],
  );

  const pushHistory = useCallback(() => {
    undoStackRef.current.push(cloneWordLines(wordLinesRef.current));
    if (undoStackRef.current.length > 100) undoStackRef.current.shift();
    redoStackRef.current = [];
    setHistoryCounts({ undo: undoStackRef.current.length, redo: 0 });
  }, [cloneWordLines]);

  const undo = useCallback(() => {
    const prev = undoStackRef.current.pop();
    if (!prev) return;
    redoStackRef.current.push(cloneWordLines(wordLinesRef.current));
    setHistoryCounts({
      undo: undoStackRef.current.length,
      redo: redoStackRef.current.length,
    });
    onChange(prev);
  }, [cloneWordLines, onChange]);

  const redo = useCallback(() => {
    const next = redoStackRef.current.pop();
    if (!next) return;
    undoStackRef.current.push(cloneWordLines(wordLinesRef.current));
    setHistoryCounts({
      undo: undoStackRef.current.length,
      redo: redoStackRef.current.length,
    });
    onChange(next);
  }, [cloneWordLines, onChange]);

  // Reset history when switching tracks
  useEffect(() => {
    undoStackRef.current = [];
    redoStackRef.current = [];
    setHistoryCounts({ undo: 0, redo: 0 });
  }, [trackId]);

  // Reset playback rate to 1.0x when leaving the editor
  useEffect(() => {
    return () => {
      void api.playerSetRate(1).catch(() => {});
    };
  }, []);

  const changeRate = useCallback((nextRate: number) => {
    setRate(nextRate);
    void api.playerSetRate(nextRate).catch(() => {});
  }, []);

  // Keep selection within bounds if lines change
  useEffect(() => {
    if (!wordLines.length) return;
    const lineIdx = Math.min(selected.lineIdx, wordLines.length - 1);
    const line = wordLines[lineIdx];
    const lane: LaneKind =
      selected.lane === "bg" && line.background.length > 0 ? "bg" : "lead";
    const list = lane === "bg" ? line.background : line.syllables;
    const wordIdx = Math.min(selected.wordIdx, Math.max(0, list.length - 1));
    if (
      lineIdx !== selected.lineIdx ||
      lane !== selected.lane ||
      wordIdx !== selected.wordIdx
    ) {
      setSelected({ lineIdx, lane, wordIdx });
    }
  }, [wordLines, selected]);

  const playingLineIdx = useMemo(() => {
    if (!isCurrent) return -1;
    return wordLines.findIndex(
      (l) => smoothPosMs >= l.startMs && smoothPosMs <= l.endMs,
    );
  }, [isCurrent, smoothPosMs, wordLines]);

  const activeLineIdx = selected.lineIdx;
  const focusedLine = wordLines[activeLineIdx] ?? null;
  const focusedList = focusedLine
    ? selected.lane === "bg"
      ? focusedLine.background
      : focusedLine.syllables
    : [];
  const focusedWord = focusedList[selected.wordIdx] ?? null;

  // Loop focused line while playing if Loop mode is on
  useEffect(() => {
    if (!loopLine || !playing || !isCurrent || !focusedLine) return;
    const loopStart = Math.max(0, focusedLine.startMs - 120);
    const loopEnd = focusedLine.endMs + 160;
    if (positionMs > loopEnd || positionMs < loopStart - 400) {
      onSeek(loopStart / 1000);
    }
  }, [loopLine, playing, isCurrent, focusedLine, positionMs, onSeek]);

  const updateSyllable = useCallback(
    (
      lineIdx: number,
      lane: LaneKind,
      wordIdx: number,
      patch: Partial<LyricSyllable>,
    ) => {
      const next = wordLinesRef.current.map((line, lIdx) => {
        if (lIdx !== lineIdx) return line;
        const target = lane === "bg" ? line.background : line.syllables;
        const updatedList = target.map((s, wIdx) => {
          if (wIdx !== wordIdx) return s;
          const startMs = Math.max(0, Math.round(patch.startMs ?? s.startMs));
          const endMs = Math.max(startMs + 25, Math.round(patch.endMs ?? s.endMs));
          return { ...s, ...patch, startMs, endMs };
        });
        const nextLead = lane === "lead" ? updatedList : line.syllables;
        const nextBg = lane === "bg" ? updatedList : line.background;
        const allStarts = [
          ...nextLead.map((s) => s.startMs),
          ...nextBg.map((s) => s.startMs),
        ];
        const allEnds = [
          ...nextLead.map((s) => s.endMs),
          ...nextBg.map((s) => s.endMs),
        ];
        return {
          ...line,
          startMs: allStarts.length ? Math.min(...allStarts) : line.startMs,
          endMs: allEnds.length ? Math.max(...allEnds) : line.endMs,
          syllables: nextLead,
          background: nextBg,
        };
      });
      onChange(next);
    },
    [onChange],
  );

  const splitSelectedSyllable = useCallback(() => {
    const sel = selectedRef.current;
    const line = wordLinesRef.current[sel.lineIdx];
    const list = sel.lane === "bg" ? line?.background : line?.syllables;
    const syl = list?.[sel.wordIdx];
    if (!syl) return;

    const trailingSpace = syl.text.endsWith(" ");
    const core = trailingSpace ? syl.text.slice(0, -1) : syl.text;
    if (core.length < 2) return;
    pushHistory();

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
      const copy = [...(sel.lane === "bg" ? l.background : l.syllables)];
      copy.splice(
        sel.wordIdx,
        1,
        {
          startMs: syl.startMs,
          endMs: Math.max(syl.startMs + 25, midMs),
          text: leftText,
          isBackground: sel.lane === "bg" ? true : undefined,
        },
        {
          startMs: Math.max(syl.startMs + 25, midMs),
          endMs: Math.max(midMs + 25, syl.endMs),
          text: rightText,
          isBackground: sel.lane === "bg" ? true : undefined,
        },
      );
      return sel.lane === "bg"
        ? { ...l, background: copy }
        : { ...l, syllables: copy };
    });
    onChange(next);
  }, [onChange, pushHistory]);

  const mergeWithNext = useCallback(() => {
    const sel = selectedRef.current;
    const line = wordLinesRef.current[sel.lineIdx];
    const list = sel.lane === "bg" ? line?.background : line?.syllables;
    if (!line || !list || sel.wordIdx >= list.length - 1) return;
    pushHistory();
    const a = list[sel.wordIdx];
    const b = list[sel.wordIdx + 1];

    const next = wordLinesRef.current.map((l, lIdx) => {
      if (lIdx !== sel.lineIdx) return l;
      const copy = [...(sel.lane === "bg" ? l.background : l.syllables)];
      copy.splice(sel.wordIdx, 2, {
        startMs: a.startMs,
        endMs: Math.max(a.startMs + 25, b.endMs),
        text: `${a.text}${b.text}`,
        isBackground: sel.lane === "bg" ? true : undefined,
      });
      return sel.lane === "bg"
        ? { ...l, background: copy }
        : { ...l, syllables: copy };
    });
    onChange(next);
  }, [onChange, pushHistory]);

  const addBackgroundVocal = useCallback(() => {
    const sel = selectedRef.current;
    const line = wordLinesRef.current[sel.lineIdx];
    if (!line) return;
    if (line.background.length > 0) {
      setSelected({ lineIdx: sel.lineIdx, lane: "bg", wordIdx: 0 });
      return;
    }
    pushHistory();
    const bgStart = Math.round(
      line.startMs + (line.endMs - line.startMs) * 0.45,
    );
    const bgEnd = Math.max(bgStart + 600, line.endMs);
    const next = wordLinesRef.current.map((l, idx) =>
      idx === sel.lineIdx
        ? {
            ...l,
            endMs: Math.max(l.endMs, bgEnd),
            background: [
              {
                startMs: bgStart,
                endMs: bgEnd,
                text: "ooh",
                isBackground: true,
              },
            ],
          }
        : l,
    );
    onChange(next);
    setSelected({ lineIdx: sel.lineIdx, lane: "bg", wordIdx: 0 });
  }, [onChange, pushHistory]);

  const removeBackgroundVocal = useCallback(() => {
    const sel = selectedRef.current;
    pushHistory();
    const next = wordLinesRef.current.map((l, idx) =>
      idx === sel.lineIdx ? { ...l, background: [] } : l,
    );
    onChange(next);
    setSelected({ lineIdx: sel.lineIdx, lane: "lead", wordIdx: 0 });
  }, [onChange, pushHistory]);

  const toggleDuet = useCallback(
    (lineIdx: number) => {
      pushHistory();
      const next = wordLinesRef.current.map((l, idx) =>
        idx === lineIdx ? { ...l, oppositeAligned: !l.oppositeAligned } : l,
      );
      onChange(next);
    },
    [onChange, pushHistory],
  );

  const tapWord = useCallback(async () => {
    const sel = selectedRef.current;
    const lines = wordLinesRef.current;
    const line = lines[sel.lineIdx];
    const list = sel.lane === "bg" ? line?.background : line?.syllables;
    if (!line || !list?.[sel.wordIdx]) return;

    pushHistory();
    const nowMs = Math.max(0, Math.round(await getExactPositionMs()));
    const next = lines.map((l, idx) => {
      if (idx === sel.lineIdx) {
        const updatedList = (sel.lane === "bg" ? l.background : l.syllables).map(
          (s, k) => {
            if (k === sel.wordIdx - 1) {
              return { ...s, endMs: Math.max(s.startMs + 35, nowMs) };
            }
            if (k === sel.wordIdx) {
              const dur = Math.max(160, s.endMs - s.startMs);
              return { ...s, startMs: nowMs, endMs: nowMs + dur };
            }
            return s;
          },
        );
        const nextLead = sel.lane === "lead" ? updatedList : l.syllables;
        const nextBg = sel.lane === "bg" ? updatedList : l.background;
        const allStarts = [
          ...nextLead.map((s) => s.startMs),
          ...nextBg.map((s) => s.startMs),
        ];
        const allEnds = [
          ...nextLead.map((s) => s.endMs),
          ...nextBg.map((s) => s.endMs),
        ];
        return {
          ...l,
          startMs: Math.min(...allStarts),
          endMs: Math.max(...allEnds),
          syllables: nextLead,
          background: nextBg,
        };
      }
      return l;
    });
    onChange(next);

    if (sel.wordIdx + 1 < list.length) {
      setSelected({ ...sel, wordIdx: sel.wordIdx + 1 });
    } else if (
      sel.lane === "lead" &&
      sel.lineIdx + 1 < lines.length &&
      lines[sel.lineIdx + 1].syllables.length > 0
    ) {
      setSelected({ lineIdx: sel.lineIdx + 1, lane: "lead", wordIdx: 0 });
    }
  }, [getExactPositionMs, onChange, pushHistory]);

  // Keyboard shortcuts:
  // - Ctrl/Cmd+Z: Undo; Ctrl/Cmd+Shift+Z or Ctrl+Y: Redo
  // - Space: Play/Pause (or Tap word when Tap-sync is active)
  // - L: Toggle loop focused line
  // - Alt+Left/Right: Nudge selected word ±20ms
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const inInput = Boolean(
        target &&
          (target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA" ||
            target.isContentEditable),
      );
      if ((event.ctrlKey || event.metaKey) && !event.altKey) {
        const key = event.key.toLowerCase();
        if (key === "z" && !inInput) {
          event.preventDefault();
          if (event.shiftKey) redo();
          else undo();
          return;
        }
        if (key === "y" && !inInput) {
          event.preventDefault();
          redo();
          return;
        }
      }
      if (inInput) return;
      if (event.code === "Space") {
        event.preventDefault();
        if (tapSyncActive) void tapWord();
        else onPlayToggle();
        return;
      }
      if (event.key.toLowerCase() === "l" && !event.ctrlKey && !event.metaKey) {
        event.preventDefault();
        setLoopLine((v) => !v);
        return;
      }
      const sel = selectedRef.current;
      const line = wordLinesRef.current[sel.lineIdx];
      const list = sel.lane === "bg" ? line?.background : line?.syllables;
      const syl = list?.[sel.wordIdx];
      if (!syl) return;
      if (event.key === "ArrowLeft" && event.altKey) {
        event.preventDefault();
        pushHistory();
        updateSyllable(sel.lineIdx, sel.lane, sel.wordIdx, {
          startMs: Math.max(0, syl.startMs - 20),
          endMs: Math.max(30, syl.endMs - 20),
        });
      } else if (event.key === "ArrowRight" && event.altKey) {
        event.preventDefault();
        pushHistory();
        updateSyllable(sel.lineIdx, sel.lane, sel.wordIdx, {
          startMs: syl.startMs + 20,
          endMs: syl.endMs + 20,
        });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [tapSyncActive, tapWord, onPlayToggle, updateSyllable, undo, redo, pushHistory]);

  // Direct-manipulation drag handlers for Lead & BG lanes
  const startDrag = (
    event: ReactPointerEvent,
    lineIdx: number,
    lane: LaneKind,
    wordIdx: number,
    kind: DragKind,
    windowSpanMs: number,
  ) => {
    event.stopPropagation();
    const track = timelineTrackRef.current;
    const line = wordLinesRef.current[lineIdx];
    const syl = (lane === "bg" ? line?.background : line?.syllables)?.[wordIdx];
    if (!track || !syl) return;
    pushHistory();
    setSelected({ lineIdx, lane, wordIdx });
    dragRef.current = {
      lineIdx,
      lane,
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
      updateSyllable(drag.lineIdx, drag.lane, drag.wordIdx, {
        startMs: nextStart,
        endMs: nextStart + dur,
      });
    } else if (drag.kind === "start") {
      const nextStart = Math.max(
        0,
        Math.min(drag.origEndMs - 30, drag.origStartMs + deltaMs),
      );
      updateSyllable(drag.lineIdx, drag.lane, drag.wordIdx, {
        startMs: nextStart,
      });
    } else {
      const nextEnd = Math.max(drag.origStartMs + 30, drag.origEndMs + deltaMs);
      updateSyllable(drag.lineIdx, drag.lane, drag.wordIdx, { endMs: nextEnd });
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

  // Padded time window for the focused line
  const padMs = 220;
  const winStart = focusedLine ? Math.max(0, focusedLine.startMs - padMs) : 0;
  const winEnd = focusedLine
    ? Math.max(winStart + 800, focusedLine.endMs + padMs)
    : 1000;
  const winSpan = Math.max(1, winEnd - winStart);
  const stagePlayheadPct =
    isCurrent && smoothPosMs >= winStart && smoothPosMs <= winEnd
      ? ((smoothPosMs - winStart) / winSpan) * 100
      : null;

  // Compute subtle ruler ticks (every 250ms or 500ms depending on zoom)
  const tickStepMs = zoom >= 2 ? 250 : 500;
  const firstTick = Math.ceil(winStart / tickStepMs) * tickStepMs;
  const ticks: number[] = [];
  for (let t = firstTick; t <= winEnd; t += tickStepMs) {
    ticks.push(t);
  }

  // Draw crisp mirrored 20ms-resolution DAW waveform inside the Stage timeline
  useEffect(() => {
    const canvas = waveCanvasRef.current;
    if (!canvas || !hiResWave?.peaks.length) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const width = canvas.clientWidth || 720;
    const height = canvas.clientHeight || 42;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    ctx.scale(dpr, dpr);

    ctx.clearRect(0, 0, width, height);
    const midY = height / 2;
    const hop = Math.max(1, hiResWave.hopMs);
    const peaks = hiResWave.peaks;

    // Subtle center baseline
    ctx.fillStyle = "rgba(255, 255, 255, 0.08)";
    ctx.fillRect(0, midY - 0.5, width, 1);

    const barW = 2;
    const gap = 1;
    const stepPx = barW + gap;
    const numBars = Math.max(1, Math.floor(width / stepPx));

    for (let i = 0; i < numBars; i += 1) {
      const ms = winStart + ((i + 0.5) / numBars) * winSpan;
      const idx0 = Math.floor(ms / hop);
      const idx1 = Math.max(idx0 + 1, Math.ceil((ms + winSpan / numBars) / hop));
      let amp = 0;
      for (let k = Math.max(0, idx0); k < Math.min(peaks.length, idx1); k += 1) {
        if (peaks[k] > amp) amp = peaks[k];
      }
      const h = Math.max(2, amp * (height * 0.44));
      const inSelected =
        focusedWord && ms >= focusedWord.startMs && ms <= focusedWord.endMs;
      const sung = isCurrent && ms <= smoothPosMs;
      ctx.fillStyle = inSelected
        ? "rgba(255, 255, 255, 0.85)"
        : sung
          ? "rgba(180, 210, 255, 0.55)"
          : "rgba(255, 255, 255, 0.28)";
      ctx.fillRect(i * stepPx, midY - h, barW, h * 2);
    }
  }, [hiResWave, winStart, winSpan, zoom, focusedWord, isCurrent, smoothPosMs]);

  const scrubTimeline = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!isCurrent) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const ratio = Math.max(
      0,
      Math.min(1, (event.clientX - rect.left) / Math.max(1, rect.width)),
    );
    onSeek((winStart + ratio * winSpan) / 1000);
  };

  return (
    <div className={styles.wordStudio}>
      {/* Unified, Uncluttered Live Stage + Zoomable Waveform Timeline */}
      {focusedLine && focusedWord ? (
        <section className={styles.stageCard}>
          {/* Single sleek transport & mode strip */}
          <div className={styles.stageTopRow}>
            <div className={styles.stageTransport}>
              <button
                type="button"
                className={`${styles.stagePlayBtn} ${playing ? styles.stagePlayBtnActive : ""}`}
                onClick={onPlayToggle}
                aria-label={playing ? "Pause (Space)" : "Play (Space)"}
                title="Play / Pause (Space)"
              >
                {playing ? <Pause size={14} /> : <Play size={14} />}
              </button>
              <button
                type="button"
                className={`${styles.stageChipBtn} ${loopLine ? styles.stageChipBtnActive : ""}`}
                onClick={() => setLoopLine((v) => !v)}
                title="Loop focused line (L)"
              >
                <Repeat size={12} />
                Loop
              </button>
              <div className={styles.speedPills} role="group" aria-label="Playback speed">
                {SPEED_OPTIONS.map((opt) => (
                  <button
                    key={opt}
                    type="button"
                    className={`${styles.speedPill} ${rate === opt ? styles.speedPillActive : ""}`}
                    onClick={() => changeRate(opt)}
                    title={`Play at ${opt}x speed`}
                  >
                    {opt}x
                  </button>
                ))}
              </div>
            </div>

            <div className={styles.stageTopActions}>
              <button
                type="button"
                className={styles.stageIconBtn}
                onClick={undo}
                disabled={historyCounts.undo === 0}
                title="Undo (Ctrl+Z)"
                aria-label="Undo"
              >
                <Undo2 size={13} />
              </button>
              <button
                type="button"
                className={styles.stageIconBtn}
                onClick={redo}
                disabled={historyCounts.redo === 0}
                title="Redo (Ctrl+Shift+Z)"
                aria-label="Redo"
              >
                <Redo2 size={13} />
              </button>
              <div className={styles.zoomGroup}>
                <button
                  type="button"
                  className={styles.stageIconBtn}
                  onClick={() => setZoom((z) => Math.max(1, z / 2))}
                  disabled={zoom <= 1}
                  title="Zoom out timeline"
                >
                  <ZoomOut size={13} />
                </button>
                <span className={styles.zoomLabel}>{zoom}x</span>
                <button
                  type="button"
                  className={styles.stageIconBtn}
                  onClick={() => setZoom((z) => Math.min(4, z * 2))}
                  disabled={zoom >= 4}
                  title="Zoom in timeline"
                >
                  <ZoomIn size={13} />
                </button>
              </div>
              <button
                type="button"
                className={`${styles.stageChipBtn} ${
                  tapSyncActive ? styles.stageChipBtnActive : ""
                }`}
                onClick={() => setTapSyncActive((v) => !v)}
              >
                <Crosshair size={12} />
                {tapSyncActive ? "Tap ON" : "Tap-sync"}
              </button>
              <button
                type="button"
                className={styles.stageIconBtn}
                onClick={onConvertFromLines}
                title="Re-split all lines from LRC view"
              >
                <RotateCcw size={13} />
              </button>
            </div>
          </div>

          {/* Luminous live-preview line (+ overlapping BG preview if present) */}
          <div
            className={`${styles.stagePreview} ${
              focusedLine.oppositeAligned ? styles.stagePreviewRight : ""
            }`}
          >
            {focusedLine.syllables.map((syl, wIdx) => {
              const isSel = selected.lane === "lead" && selected.wordIdx === wIdx;
              const fillPct =
                !isCurrent || smoothPosMs <= syl.startMs
                  ? 0
                  : smoothPosMs >= syl.endMs
                    ? 100
                    : ((smoothPosMs - syl.startMs) /
                        Math.max(1, syl.endMs - syl.startMs)) *
                      100;
              const isWordActive =
                isCurrent && smoothPosMs >= syl.startMs && smoothPosMs < syl.endMs;
              const joined =
                !syl.text.endsWith(" ") && wIdx < focusedLine.syllables.length - 1;
              return (
                <button
                  key={`${focusedLine.id}-pv-${wIdx}`}
                  type="button"
                  className={`${styles.stageWord} ${
                    isSel ? styles.stageWordSelected : ""
                  } ${isWordActive ? styles.stageWordActive : ""} ${
                    joined ? styles.stageWordJoined : ""
                  }`}
                  style={{ ["--fill" as string]: `${fillPct.toFixed(1)}%` }}
                  onClick={() => {
                    setSelected({ lineIdx: activeLineIdx, lane: "lead", wordIdx: wIdx });
                    if (isCurrent) onSeek(syl.startMs / 1000);
                  }}
                >
                  {syl.text.trim() || "·"}
                </button>
              );
            })}
          </div>

          {focusedLine.background.length > 0 ? (
            <div className={styles.stageBgPreview}>
              <span className={styles.stageBgParen}>(</span>
              {focusedLine.background.map((syl, wIdx) => {
                const isSel = selected.lane === "bg" && selected.wordIdx === wIdx;
                const fillPct =
                  !isCurrent || smoothPosMs <= syl.startMs
                    ? 0
                    : smoothPosMs >= syl.endMs
                      ? 100
                      : ((smoothPosMs - syl.startMs) /
                          Math.max(1, syl.endMs - syl.startMs)) *
                        100;
                const isWordActive =
                  isCurrent && smoothPosMs >= syl.startMs && smoothPosMs < syl.endMs;
                return (
                  <button
                    key={`${focusedLine.id}-bgpv-${wIdx}`}
                    type="button"
                    className={`${styles.stageBgWord} ${
                      isSel ? styles.stageWordSelected : ""
                    } ${isWordActive ? styles.stageWordActive : ""}`}
                    style={{ ["--fill" as string]: `${fillPct.toFixed(1)}%` }}
                    onClick={() => {
                      setSelected({ lineIdx: activeLineIdx, lane: "bg", wordIdx: wIdx });
                      if (isCurrent) onSeek(syl.startMs / 1000);
                    }}
                  >
                    {syl.text.trim() || "·"}
                  </button>
                );
              })}
              <span className={styles.stageBgParen}>)</span>
            </div>
          ) : null}

          {/* Zoomable Waveform + Draggable Multi-Lane Timeline */}
          <div className={styles.stageTimelineViewport}>
            <div
              ref={timelineTrackRef}
              className={styles.stageTimelineInner}
              style={{ width: `${zoom * 100}%` }}
              onPointerMove={onDragMove}
              onPointerUp={endDrag}
              onPointerCancel={endDrag}
            >
              {/* Clickable Time Ruler */}
              <div
                className={styles.stageRuler}
                onPointerDown={scrubTimeline}
                title="Click ruler to seek"
              >
                {ticks.map((t) => {
                  const pct = ((t - winStart) / winSpan) * 100;
                  return (
                    <span
                      key={t}
                      className={styles.stageRulerTick}
                      style={{ left: `${pct}%` }}
                    >
                      {formatLrcTime(t)}
                    </span>
                  );
                })}
              </div>

              {/* High-Resolution 20ms Audio Waveform Strip */}
              <div
                className={styles.stageWaveStrip}
                onPointerDown={scrubTimeline}
                title="Click waveform to seek"
              >
                {hiResWave?.peaks.length ? (
                  <canvas ref={waveCanvasRef} className={styles.stageWaveCanvas} />
                ) : (
                  <span className={styles.stageWaveLoading}>
                    {loadingWave ? "Decoding 20ms waveform…" : "Waveform unavailable"}
                  </span>
                )}
              </div>

              {/* Lead Vocal Lane */}
              <div className={styles.stageLane} onPointerDown={scrubTimeline}>
                {focusedLine.syllables.map((syl, wIdx) => {
                  const leftPct = ((syl.startMs - winStart) / winSpan) * 100;
                  const widthPct = Math.max(
                    2.5,
                    ((syl.endMs - syl.startMs) / winSpan) * 100,
                  );
                  const isSel = selected.lane === "lead" && selected.wordIdx === wIdx;
                  const isWordPlaying =
                    isCurrent && smoothPosMs >= syl.startMs && smoothPosMs < syl.endMs;
                  return (
                    <div
                      key={`${focusedLine.id}-pill-${wIdx}`}
                      className={`${styles.stagePill} ${
                        isSel ? styles.stagePillSelected : ""
                      } ${isWordPlaying ? styles.stagePillPlaying : ""}`}
                      style={{
                        left: `${Math.max(0, Math.min(97.5, leftPct))}%`,
                        width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                      }}
                      onPointerDown={(e) =>
                        startDrag(e, activeLineIdx, "lead", wIdx, "move", winSpan)
                      }
                    >
                      <span
                        className={styles.stageHandleLeft}
                        onPointerDown={(e) =>
                          startDrag(e, activeLineIdx, "lead", wIdx, "start", winSpan)
                        }
                      />
                      <span className={styles.stagePillLabel}>
                        {syl.text.trim() || "·"}
                      </span>
                      <span
                        className={styles.stageHandleRight}
                        onPointerDown={(e) =>
                          startDrag(e, activeLineIdx, "lead", wIdx, "end", winSpan)
                        }
                      />
                    </div>
                  );
                })}
              </div>

              {/* Overlapping () Background Vocal Lane */}
              {focusedLine.background.length > 0 ? (
                <div className={styles.stageLaneBg} onPointerDown={scrubTimeline}>
                  <span className={styles.stageLaneTag}>()</span>
                  {focusedLine.background.map((syl, wIdx) => {
                    const leftPct = ((syl.startMs - winStart) / winSpan) * 100;
                    const widthPct = Math.max(
                      2.5,
                      ((syl.endMs - syl.startMs) / winSpan) * 100,
                    );
                    const isSel = selected.lane === "bg" && selected.wordIdx === wIdx;
                    const isWordPlaying =
                      isCurrent && smoothPosMs >= syl.startMs && smoothPosMs < syl.endMs;
                    return (
                      <div
                        key={`${focusedLine.id}-bgpill-${wIdx}`}
                        className={`${styles.stagePill} ${styles.stagePillBg} ${
                          isSel ? styles.stagePillSelected : ""
                        } ${isWordPlaying ? styles.stagePillPlaying : ""}`}
                        style={{
                          left: `${Math.max(0, Math.min(97.5, leftPct))}%`,
                          width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                        }}
                        onPointerDown={(e) =>
                          startDrag(e, activeLineIdx, "bg", wIdx, "move", winSpan)
                        }
                      >
                        <span
                          className={styles.stageHandleLeft}
                          onPointerDown={(e) =>
                            startDrag(e, activeLineIdx, "bg", wIdx, "start", winSpan)
                          }
                        />
                        <span className={styles.stagePillLabel}>
                          {syl.text.trim() || "·"}
                        </span>
                        <span
                          className={styles.stageHandleRight}
                          onPointerDown={(e) =>
                            startDrag(e, activeLineIdx, "bg", wIdx, "end", winSpan)
                          }
                        />
                      </div>
                    );
                  })}
                </div>
              ) : null}

              {stagePlayheadPct != null ? (
                <div
                  className={styles.stagePlayhead}
                  style={{ left: `${stagePlayheadPct}%` }}
                />
              ) : null}
            </div>
          </div>

          {/* Minimal single-row inspector strip */}
          <div className={styles.stageInspector}>
            <input
              className={styles.stageWordInput}
              value={focusedWord.text}
              onFocus={() => {
                textEditSnapshotTakenRef.current = false;
              }}
              onChange={(e) => {
                if (!textEditSnapshotTakenRef.current) {
                  pushHistory();
                  textEditSnapshotTakenRef.current = true;
                }
                updateSyllable(activeLineIdx, selected.lane, selected.wordIdx, {
                  text: e.target.value,
                });
              }}
              onBlur={() => {
                textEditSnapshotTakenRef.current = false;
              }}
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
                title="Split into two syllables"
              >
                <Scissors size={12} />
                Split
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={mergeWithNext}
                disabled={selected.wordIdx >= focusedList.length - 1}
                title="Merge with next syllable"
              >
                <Merge size={12} />
                Merge
              </button>
              <button
                type="button"
                className={styles.stageChipBtn}
                onClick={addBackgroundVocal}
                title="Add or focus overlapping () background vocal lane"
              >
                <MessageCircle size={12} />
                {focusedLine.background.length > 0 ? "() BG" : "+ ()"}
              </button>
              {focusedLine.background.length > 0 && selected.lane === "bg" ? (
                <button
                  type="button"
                  className={styles.stageIconBtn}
                  onClick={removeBackgroundVocal}
                  title="Remove () background vocals on this line"
                >
                  <Trash2 size={12} />
                </button>
              ) : null}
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
          const overlapsPrev =
            lIdx > 0 && line.startMs < wordLines[lIdx - 1].endMs - 40;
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
                  setSelected({ lineIdx: lIdx, lane: "lead", wordIdx: 0 });
                }
              }}
            >
              <div className={styles.sheetLeftCol}>
                <button
                  type="button"
                  className={styles.sheetTime}
                  onClick={(e) => {
                    e.stopPropagation();
                    setSelected({ lineIdx: lIdx, lane: "lead", wordIdx: 0 });
                    if (isCurrent) onSeek(line.startMs / 1000);
                  }}
                  title="Select line & seek"
                >
                  {formatShortTime(line.startMs)}
                </button>
                {overlapsPrev ? (
                  <span
                    className={styles.overlapBadge}
                    title="Overlaps with previous line"
                  >
                    ∥
                  </span>
                ) : null}
              </div>
              <div className={styles.sheetLineBody}>
                <div className={styles.sheetWords}>
                  {line.syllables.map((syl, wIdx) => {
                    const isSel =
                      isFocused &&
                      selected.lane === "lead" &&
                      selected.wordIdx === wIdx;
                    const isWordPlaying =
                      isCurrent &&
                      smoothPosMs >= syl.startMs &&
                      smoothPosMs < syl.endMs;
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
                          setSelected({ lineIdx: lIdx, lane: "lead", wordIdx: wIdx });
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
                {line.background.length > 0 ? (
                  <div className={styles.sheetBgWords}>
                    <span>(</span>
                    {line.background.map((syl, wIdx) => {
                      const isSel =
                        isFocused &&
                        selected.lane === "bg" &&
                        selected.wordIdx === wIdx;
                      const isBgPlaying =
                        isCurrent &&
                        smoothPosMs >= syl.startMs &&
                        smoothPosMs < syl.endMs;
                      return (
                        <button
                          key={`${line.id}-sbg-${wIdx}`}
                          type="button"
                          className={`${styles.sheetBgWord} ${
                            isSel ? styles.sheetWordSelected : ""
                          } ${isBgPlaying ? styles.sheetWordPlaying : ""}`}
                          onClick={(e) => {
                            e.stopPropagation();
                            setSelected({ lineIdx: lIdx, lane: "bg", wordIdx: wIdx });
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
                    <span>)</span>
                  </div>
                ) : null}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
