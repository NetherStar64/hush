import { cubicBezier } from "./cubicBezier";
import type { LyricLine, LyricSyllable, Lyrics } from "./types";

// ---------------------------------------------------------------------------
// Core Synced Lyrics Animation Constants
// ---------------------------------------------------------------------------

export const INTERLUDE_GAP_MS = 3000;
export const OUTRO_INTERLUDE_GAP_MS = 5000;
export const PRE_HIDDEN_DOT_LINE_MS = 500;
export const SYNC_TIME_OFFSET_MS = -33.5;
export const BLUR_MULTIPLIER = 1.25;
export const BLUR_MAX_PX = BLUR_MULTIPLIER * 5 + BLUR_MULTIPLIER * 0.465;

const MIN_LETTER_CAPABLE_MS = 1000;
const MIN_SYLLABLE_ACCENT_MS = 700;
const SWEEP_PAUSE_GAP_MS = 80;
const EMPHASIS_START_SHIFT_MS = 0;
const EMPHASIS_END_SHIFT_MS = -250;

const MAX_JOIN_GAP_MS = 100;
const MAX_PACE_RATIO = 3;

const UNSPACED_SCRIPT =
  /[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Thai}\p{scx=Lao}\p{scx=Khmer}\p{scx=Myanmar}]/u;
const RTL_RE = /[\u0591-\u07FF\uFB1D-\uFDFD\uFE70-\uFEFC]/;
const ZERO_WIDTH_RE = /[\u200B-\u200D\uFEFF]/g;

// Analytic word lift spring
export const WORD_LIFT = {
  Em: 0.0588,
  Omega: 5,
  Damping: 0.93,
} as const;

// Continuous line-level horizontal sweep
export const LINE_SWEEP = {
  FadeEm: 0.882,
  Reach: {
    RowEnd: 1,
    Short: 0.5,
    Word: 0.25,
    ShortSplit: 0.25,
    Split: 0.12,
  },
  RushMs: 500,
} as const;

// Interlude 3-dot progress & breathing
export const INTERLUDE_DOTS = {
  Dim: 0.18,
  Lit: 0.94,
  EnterMs: 750,
  EnterStaggerMs: 50,
  BreathMs: 4000,
  BreathScale: 0.2,
  ExitGrowMs: 750,
  ExitShrinkMs: 250,
  ExitScale: 0.5,
} as const;

export const emphasisEase = cubicBezier(0.25, 0.1, 0.25, 1);
export const dotFillEase = cubicBezier(0, 0.25, 1, 0.58);
export const dotExitEase = cubicBezier(0.25, 0, 1, 0.2);
export const dotBreathEase = cubicBezier(0.5, 0.02, 0.42, 0.98);

export function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(value, max));
}

export function isRtlText(text: string): boolean {
  return RTL_RE.test(text);
}

const graphemeSegmenter =
  typeof Intl !== "undefined" && "Segmenter" in Intl
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

export function splitLetters(text: string): string[] {
  if (!text) return [];
  if (graphemeSegmenter) {
    const out: string[] = [];
    for (const seg of graphemeSegmenter.segment(text)) {
      out.push(seg.segment);
    }
    return out;
  }
  return Array.from(text);
}

// ---------------------------------------------------------------------------
// Data Model for Prepared Bloom Lines, Words, Syllables, and Letters
// ---------------------------------------------------------------------------

interface JoinableSyllable {
  text: string;
  startMs: number;
  endMs: number;
  isPartOfWord: boolean;
  parts?: JoinableSyllable[];
}

export interface PreparedLetter {
  char: string;
  isSpace: boolean;
  startMs: number;
  endMs: number;
}

export interface FlameGroupSpec {
  id: string;
  startMs: number;
  endMs: number;
  totalLetters: number;
}

export interface PreparedWord {
  text: string;
  startMs: number;
  endMs: number;
  isPartOfWord: boolean;
  isLastInLine: boolean;
  wordLetters: number;
  letters?: PreparedLetter[];
  paced?: boolean;
  flameGroup?: FlameGroupSpec;
  flameOffset?: number;
}

export interface PreparedWordGroup {
  isGroup: boolean;
  words: PreparedWord[];
}

export type PreparedItem =
  | {
      kind: "line";
      key: string;
      startMs: number;
      /** Extended to next line start when gap < INTERLUDE_GAP_MS. */
      endMs: number;
      /** Real vocal end time before extension. */
      leadEndMs: number;
      text: string;
      oppositeAligned: boolean;
      isBackground: boolean;
      isRtl: boolean;
      wordGroups?: PreparedWordGroup[];
      flatWords?: PreparedWord[];
    }
  | {
      kind: "interlude";
      key: string;
      startMs: number;
      endMs: number;
      leadEndMs: number;
      oppositeAligned: boolean;
    };

// ---------------------------------------------------------------------------
// Syllable Conversion & JoinSplitWords ("steady" mode)
// ---------------------------------------------------------------------------

function toJoinableSyllables(raw: LyricSyllable[]): JoinableSyllable[] {
  const result: JoinableSyllable[] = [];
  for (let i = 0; i < raw.length; i += 1) {
    const s = raw[i];
    const hasTrailingSpace = /\s$/.test(s.text);
    const cleaned = s.text.replace(ZERO_WIDTH_RE, "").trim();
    if (!cleaned) continue;
    const isLast = i === raw.length - 1;
    const endsWithComma = cleaned.endsWith(",");
    const isPartOfWord = !isLast && !hasTrailingSpace && !endsWithComma;
    result.push({
      text: cleaned,
      startMs: s.startMs,
      endMs: Math.max(s.startMs + 1, s.endMs),
      isPartOfWord,
    });
  }
  if (result.length > 0) {
    result[result.length - 1].isPartOfWord = false;
  }
  return result;
}

function startsNewWord(prev: JoinableSyllable, next: JoinableSyllable): boolean {
  return /[-‐‑‒–—―/]$/.test(prev.text) || /^[-‐‑‒–—―/]/.test(next.text);
}

function isOneWord(run: JoinableSyllable[]): boolean {
  if (!run.every((p) => p.text.length > 0 && !/\s/.test(p.text))) return false;
  return !run.some((p) => UNSPACED_SCRIPT.test(p.text));
}

function paceIsEven(run: JoinableSyllable[]): boolean {
  const duration = run[run.length - 1].endMs - run[0].startMs;
  const chars = run.reduce((sum, part) => sum + part.text.length, 0);
  if (duration <= 0 || chars === 0) return false;
  return run.every((part) => {
    const timeShare = (part.endMs - part.startMs) / duration;
    const charShare = part.text.length / chars;
    return (
      timeShare >= charShare / MAX_PACE_RATIO &&
      timeShare <= charShare * MAX_PACE_RATIO
    );
  });
}

function isSungSteadily(run: JoinableSyllable[]): boolean {
  for (let i = 1; i < run.length; i += 1) {
    if (run[i].startMs - run[i - 1].endMs > MAX_JOIN_GAP_MS) return false;
  }
  return paceIsEven(run);
}

function joinSplitWords(syllables: JoinableSyllable[]): JoinableSyllable[] {
  const joined: JoinableSyllable[] = [];
  for (let i = 0; i < syllables.length; i += 1) {
    let end = i;
    while (
      syllables[end].isPartOfWord &&
      end + 1 < syllables.length &&
      !startsNewWord(syllables[end], syllables[end + 1])
    ) {
      end += 1;
    }
    const run = syllables.slice(i, end + 1);
    const hasAccentedSyllable = run.some(
      (p) => p.endMs - p.startMs >= MIN_SYLLABLE_ACCENT_MS,
    );
    if (
      run.length > 1 &&
      !hasAccentedSyllable &&
      isOneWord(run) &&
      isSungSteadily(run)
    ) {
      joined.push({
        text: run.map((p) => p.text).join(""),
        startMs: run[0].startMs,
        endMs: Math.max(...run.map((p) => p.endMs)),
        isPartOfWord: run[run.length - 1].isPartOfWord,
        parts: run,
      });
    } else {
      joined.push(...run);
    }
    i = end;
  }
  return joined;
}

function isLetterCapable(
  letterCount: number,
  durationMs: number,
  isBackground: boolean,
): boolean {
  if (isBackground) return false;
  return letterCount >= 1 && durationMs >= MIN_LETTER_CAPABLE_MS;
}

function computeLetterTimes(
  letters: string[],
  startMs: number,
  endMs: number,
  syl: JoinableSyllable,
): Array<[number, number]> {
  const spread = (
    n: number,
    from: number,
    to: number,
  ): Array<[number, number]> =>
    Array.from({ length: n }, (_, idx) => [
      from + (idx * (to - from)) / n,
      from + ((idx + 1) * (to - from)) / n,
    ]);

  if (!syl.parts?.length) {
    return spread(letters.length, startMs, endMs);
  }

  const partCounts = syl.parts.map((p) => splitLetters(p.text).length);
  const sum = partCounts.reduce((a, b) => a + b, 0);
  if (sum !== letters.length) {
    return spread(letters.length, startMs, endMs);
  }

  const sungStart = syl.startMs;
  const scale = (endMs - startMs) / Math.max(1, syl.endMs - sungStart);
  const times: Array<[number, number]> = [];
  let cursor = startMs;
  for (let i = 0; i < syl.parts.length; i += 1) {
    const next = syl.parts[i + 1];
    const partEnd = next
      ? Math.min(
          endMs,
          Math.max(cursor, startMs + (next.startMs - sungStart) * scale),
        )
      : endMs;
    times.push(...spread(partCounts[i], cursor, partEnd));
    cursor = partEnd;
  }
  return times;
}

function prepareWords(
  raw: LyricSyllable[],
  isBackground: boolean,
  lineKey: string,
): { wordGroups: PreparedWordGroup[]; flatWords: PreparedWord[] } {
  const joined = joinSplitWords(toJoinableSyllables(raw));
  const flatWords: PreparedWord[] = [];

  for (let i = 0; i < joined.length; i += 1) {
    let end = i;
    while (joined[end].isPartOfWord && end + 1 < joined.length) {
      end += 1;
    }

    if (end === i) {
      const syl = joined[i];
      const dur = syl.endMs - syl.startMs;
      const chars = splitLetters(syl.text);
      const split =
        chars.length > 0 &&
        isLetterCapable(chars.length, dur, isBackground) &&
        !isRtlText(syl.text);

      if (split) {
        const startMs = syl.startMs + EMPHASIS_START_SHIFT_MS;
        const endMs = Math.max(startMs + 1, syl.endMs + EMPHASIS_END_SHIFT_MS);
        const times = computeLetterTimes(chars, startMs, endMs, syl);
        flatWords.push({
          text: syl.text,
          startMs,
          endMs,
          isPartOfWord: syl.isPartOfWord,
          isLastInLine: i === joined.length - 1,
          wordLetters: chars.length,
          paced: Boolean(syl.parts?.length),
          letters: chars.map((char, idx) => ({
            char,
            isSpace: char.trim().length === 0,
            startMs: times[idx][0],
            endMs: times[idx][1],
          })),
        });
      } else {
        flatWords.push({
          text: syl.text,
          startMs: syl.startMs,
          endMs: syl.endMs,
          isPartOfWord: syl.isPartOfWord,
          isLastInLine: i === joined.length - 1,
          wordLetters: chars.length,
        });
      }
      continue;
    }

    // Multi-syllable word kept split: allow individual held syllables to be
    // accented on their own instead of forcing whole-word emphasis.
    const slice = joined.slice(i, end + 1);
    const wholeDuration = slice[slice.length - 1].endMs - slice[0].startMs;
    const partChars = slice.map((p) => splitLetters(p.text));
    const totalLetters = partChars.reduce((s, arr) => s + arr.length, 0);
    const isRtlWord = slice.some((p) => isRtlText(p.text));

    // Check which individual syllables qualify for syllable-level accent.
    const sylAccented = slice.map((syl, k) => {
      if (isBackground || isRtlWord || partChars[k].length === 0) return false;
      return syl.endMs - syl.startMs >= MIN_SYLLABLE_ACCENT_MS;
    });
    const anySylAccented = sylAccented.some(Boolean);
    const splitWholeWord =
      !anySylAccented &&
      totalLetters > 0 &&
      isLetterCapable(totalLetters, wholeDuration, isBackground) &&
      !isRtlWord;

    const flameGroup: FlameGroupSpec | undefined = splitWholeWord
      ? {
          id: `${lineKey}-fg-${i}`,
          startMs: slice[0].startMs + EMPHASIS_START_SHIFT_MS,
          endMs: Math.max(
            slice[0].startMs + EMPHASIS_START_SHIFT_MS + 1,
            slice[slice.length - 1].endMs + EMPHASIS_END_SHIFT_MS,
          ),
          totalLetters,
        }
      : undefined;

    let flameOffset = 0;
    for (let k = 0; k < slice.length; k += 1) {
      const syl = slice[k];
      const chars = partChars[k];
      const idx = i + k;
      const shouldSplitSyl =
        chars.length > 0 && (splitWholeWord || sylAccented[k]);

      if (shouldSplitSyl) {
        const startMs = syl.startMs + EMPHASIS_START_SHIFT_MS;
        const endMs = Math.max(startMs + 1, syl.endMs + EMPHASIS_END_SHIFT_MS);
        const times = computeLetterTimes(chars, startMs, endMs, syl);
        flatWords.push({
          text: syl.text,
          startMs,
          endMs,
          isPartOfWord: syl.isPartOfWord,
          isLastInLine: idx === joined.length - 1,
          wordLetters: splitWholeWord ? totalLetters : chars.length,
          ...(flameGroup ? { flameGroup, flameOffset } : {}),
          letters: chars.map((char, cIdx) => ({
            char,
            isSpace: char.trim().length === 0,
            startMs: times[cIdx][0],
            endMs: times[cIdx][1],
          })),
        });
        flameOffset += chars.length;
      } else {
        flatWords.push({
          text: syl.text,
          startMs: syl.startMs,
          endMs: syl.endMs,
          isPartOfWord: syl.isPartOfWord,
          isLastInLine: idx === joined.length - 1,
          wordLetters: anySylAccented ? chars.length : totalLetters,
        });
      }
    }
    i = end;
  }

  // Group contiguous PartOfWord runs into <span class="word-group"> so a split
  // word never wraps across two visual lines.
  const wordGroups: PreparedWordGroup[] = [];
  let i = 0;
  while (i < flatWords.length) {
    if (flatWords[i].isPartOfWord) {
      const group: PreparedWord[] = [flatWords[i]];
      while (i + 1 < flatWords.length && flatWords[i].isPartOfWord) {
        i += 1;
        group.push(flatWords[i]);
      }
      wordGroups.push({ isGroup: true, words: group });
    } else {
      wordGroups.push({ isGroup: false, words: [flatWords[i]] });
    }
    i += 1;
  }

  return { wordGroups, flatWords };
}

// ---------------------------------------------------------------------------
// Line Normalization & Display Item Builder (Syllable.ts + Line.ts)
// ---------------------------------------------------------------------------

export function normalizeLines(
  lyrics: Lyrics | null,
  durationSec: number,
): LyricLine[] {
  if (!lyrics?.synced?.length) return [];
  const lines = [...lyrics.synced].sort((a, b) => a.startMs - b.startMs);
  const max = lines.reduce((value, line) => Math.max(value, line.startMs), 0);
  const durationMs = durationSec * 1000;
  if (durationMs > 0 && max > 0 && max * 20 < durationMs) {
    return lines.map((line) => ({
      ...line,
      startMs: line.startMs * 100,
      endMs: line.endMs != null ? line.endMs * 100 : undefined,
    }));
  }
  return lines;
}

function isStandaloneAdlib(line: LyricLine): boolean {
  if (line.isBackground) return true;
  if (line.syllables?.length) return false;
  const trimmed = line.text.trim();
  return (
    trimmed.length >= 3 &&
    trimmed.length <= 48 &&
    trimmed.startsWith("(") &&
    trimmed.endsWith(")")
  );
}

function stripOuterParens(text: string): string {
  const trimmed = text.trim();
  if (trimmed.startsWith("(") && trimmed.endsWith(")")) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

/**
 * When a provider embeds background vocals inline inside `syllables` using
 * parentheses — e.g. `Now I'm so anxious at the function ('Merican girl)` —
 * separate the parenthesized run into `background` so it renders as a smaller
 * sibling `.bgLine` with its own independent timing.
 */
export function splitInlineBackground(line: LyricLine): {
  leadText: string;
  leadSyllables?: LyricSyllable[];
  background?: LyricSyllable[];
} {
  if (line.background?.length || !line.syllables?.length) {
    return {
      leadText: line.text,
      leadSyllables: line.syllables,
      background: line.background,
    };
  }

  let depth = 0;
  const lead: LyricSyllable[] = [];
  const bg: LyricSyllable[] = [];

  for (const syl of line.syllables) {
    const raw = syl.text;
    const opens = (raw.match(/\(/g) ?? []).length;
    const closes = (raw.match(/\)/g) ?? []).length;

    if (depth > 0 || opens > 0) {
      depth = Math.max(0, depth + opens - closes);
      const cleaned = raw.replace(/[()]/g, "");
      if (cleaned.trim()) {
        bg.push({ ...syl, text: cleaned, isBackground: true });
      }
    } else {
      lead.push(syl);
    }
  }

  // Only split if there is BOTH lead vocal content AND cleanly closed paren BG
  if (depth === 0 && lead.length > 0 && bg.length > 0) {
    const leadText = lead.map((s) => s.text).join("").trim();
    return {
      leadText,
      leadSyllables: lead,
      background: bg,
    };
  }

  return {
    leadText: line.text,
    leadSyllables: line.syllables,
    background: line.background,
  };
}

export function buildPreparedItems(
  lines: LyricLine[],
  durationSec: number,
  showMidInterludes = true,
): { items: PreparedItem[]; isSyllableMode: boolean; hasDuetLines: boolean } {
  if (!lines.length) {
    return { items: [], isSyllableMode: false, hasDuetLines: false };
  }

  const durationMs = Math.max(0, durationSec * 1000);
  const isSyllableMode = lines.some(
    (l) => Boolean(l.syllables?.length) || Boolean(l.background?.length),
  );
  const hasDuetLines = lines.some((l) => Boolean(l.oppositeAligned));
  const items: PreparedItem[] = [];

  // Intro interlude (Syllable.ts line 233: data.StartTime >= getLyricsBetweenShow())
  if (lines[0].startMs >= INTERLUDE_GAP_MS) {
    items.push({
      kind: "interlude",
      key: "interlude-intro",
      startMs: 0,
      endMs: lines[0].startMs,
      leadEndMs: lines[0].startMs,
      oppositeAligned: Boolean(lines[0].oppositeAligned),
    });
  }

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const next = lines[i + 1];
    const trimmed = line.text.trim();
    const explicitInterlude =
      (!trimmed && !line.background?.length) ||
      trimmed === "…" ||
      trimmed === "...";

    // Compute raw vocal end time from lead syllables or line.endMs.
    let leadEndMs = line.endMs ?? 0;
    if (line.syllables?.length) {
      const lastSylEnd = line.syllables[line.syllables.length - 1].endMs;
      if (lastSylEnd > leadEndMs) leadEndMs = lastSylEnd;
    }
    if (leadEndMs <= line.startMs) {
      leadEndMs = next
        ? Math.max(line.startMs + 300, next.startMs)
        : durationMs > line.startMs
          ? durationMs
          : line.startMs + 4000;
    }

    if (explicitInterlude) {
      if (!showMidInterludes) continue;
      const interludeEnd = next ? Math.max(line.startMs + 400, next.startMs) : leadEndMs;
      items.push({
        kind: "interlude",
        key: `interlude-${line.startMs}-${i}`,
        startMs: line.startMs,
        endMs: interludeEnd,
        leadEndMs: interludeEnd,
        oppositeAligned: Boolean(line.oppositeAligned),
      });
      continue;
    }

    // Spring (Default) mode: line ends at its real vocal end time so pauses
    // between lines do not keep the previous line highlighted.
    const splitLine = splitInlineBackground(line);
    const effectiveText = splitLine.leadText.trim();
    const standaloneBg = isStandaloneAdlib(line);
    const lineKey = `line-${line.startMs}-${i}`;
    const prepared = splitLine.leadSyllables?.length
      ? prepareWords(splitLine.leadSyllables, standaloneBg, lineKey)
      : undefined;

    items.push({
      kind: "line",
      key: lineKey,
      startMs: line.startMs,
      endMs: leadEndMs,
      leadEndMs,
      text: standaloneBg ? stripOuterParens(effectiveText) : effectiveText || "…",
      oppositeAligned: Boolean(line.oppositeAligned),
      isBackground: standaloneBg,
      isRtl: isRtlText(effectiveText),
      wordGroups: prepared?.wordGroups,
      flatWords: prepared?.flatWords,
    });

    // Background vocals are SEPARATE sibling `.line.bg-line` items with their
    // own startMs/endMs (exact match to Syllable.ts lines 458-569).
    if (splitLine.background?.length) {
      const bgStart = splitLine.background[0].startMs;
      const bgEnd = Math.max(
        bgStart + 1,
        splitLine.background[splitLine.background.length - 1].endMs,
      );
      const bgText = splitLine.background
        .map((s) => s.text)
        .join("")
        .trim();
      if (bgText) {
        const bgKey = `bg-${bgStart}-${i}`;
        const bgPrepared = prepareWords(splitLine.background, true, bgKey);
        items.push({
          kind: "line",
          key: bgKey,
          startMs: bgStart,
          endMs: bgEnd,
          leadEndMs: bgEnd,
          text: bgText,
          oppositeAligned: Boolean(line.oppositeAligned),
          isBackground: true,
          isRtl: isRtlText(bgText),
          wordGroups: bgPrepared.wordGroups,
          flatWords: bgPrepared.flatWords,
        });
      }
    }

    // Interlude dots between lines when enabled and gap >= INTERLUDE_GAP_MS
    if (showMidInterludes && next && next.startMs - leadEndMs >= INTERLUDE_GAP_MS) {
      items.push({
        kind: "interlude",
        key: `interlude-gap-${leadEndMs}-${i}`,
        startMs: leadEndMs,
        endMs: next.startMs,
        leadEndMs: next.startMs,
        oppositeAligned: Boolean(next.oppositeAligned),
      });
    }
  }

  // Outro interlude if enabled and plenty of instrumental time remains
  const last = items[items.length - 1];
  if (
    showMidInterludes &&
    last &&
    last.kind === "line" &&
    durationMs > last.leadEndMs + OUTRO_INTERLUDE_GAP_MS
  ) {
    items.push({
      kind: "interlude",
      key: "interlude-outro",
      startMs: last.leadEndMs,
      endMs: durationMs,
      leadEndMs: durationMs,
      oppositeAligned: last.oppositeAligned,
    });
  }

  return { items, isSyllableMode, hasDuetLines };
}

// ---------------------------------------------------------------------------
// Physics & Animation Math
// ---------------------------------------------------------------------------

/** Analytic barely-underdamped spring lift from 0 to 1. */
export function getWordLift(elapsedMs: number): number {
  if (elapsedMs <= 0) return 0;
  const { Omega: w, Damping: z } = WORD_LIFT;
  const t = elapsedMs / 1000;
  const decay = Math.exp(-z * w * t);
  if (decay < 1e-4) return 1;
  const wd = w * Math.sqrt(1 - z * z);
  return 1 - decay * (Math.cos(wd * t) + ((z * w) / wd) * Math.sin(wd * t));
}

export function wordLiftOffset(lift: number): number {
  return -WORD_LIFT.Em * lift;
}

// ---------------------------------------------------------------------------
// Spring Emphasis Splines
// ---------------------------------------------------------------------------

export const SPRING_CONFIG = {
  YOffsetDamping: 0.4,
  YOffsetFrequency: 1.45,
  ScaleDamping: 0.64,
  ScaleFrequency: 0.88,
  GlowDamping: 0.56,
  GlowFrequency: 1.18,
  SungLetterGlow: 0.2,
  LetterGlowMultiplier: 1.85,
} as const;

function evalPiecewiseSmooth(
  points: readonly [number, number][],
  t: number,
): number {
  const x = clamp(t, 0, 1);
  if (x <= points[0][0]) return points[0][1];
  for (let i = 1; i < points.length; i += 1) {
    const [x0, y0] = points[i - 1];
    const [x1, y1] = points[i];
    if (x <= x1) {
      const u = (x - x0) / Math.max(1e-6, x1 - x0);
      const s = u * u * (3 - 2 * u);
      return y0 + (y1 - y0) * s;
    }
  }
  return points[points.length - 1][1];
}

const WORD_SCALE_POINTS: readonly [number, number][] = [
  [0, 1.0],
  [0.7, 1.0505],
  [1, 1.0],
];

const LETTER_SCALE_POINTS: readonly [number, number][] = [
  [0, 1.0],
  [0.7, 1.175],
  [1, 1.0],
];

const LETTER_Y_POINTS: readonly [number, number][] = [
  [0, 0],
  [0.9, -(1 / 56)],
  [1, 0],
];

const GLOW_POINTS: readonly [number, number][] = [
  [0, 0],
  [0.15, 1],
  [0.6, 1],
  [1, 0],
];

export const evalWordScale = (t: number) =>
  evalPiecewiseSmooth(WORD_SCALE_POINTS, t);
export const evalLetterScale = (t: number) =>
  evalPiecewiseSmooth(LETTER_SCALE_POINTS, t);
export const evalLetterY = (t: number) =>
  evalPiecewiseSmooth(LETTER_Y_POINTS, t);
export const evalGlow = (t: number) => evalPiecewiseSmooth(GLOW_POINTS, t);

export interface FlameLetterNode {
  el: HTMLElement;
  startMs: number;
  endMs: number;
}

// ---------------------------------------------------------------------------
// Continuous Line Sweep
// ---------------------------------------------------------------------------

export interface SweepWordInput {
  el: HTMLElement;
  startMs: number;
  endMs: number;
  wordLetters: number;
  paced?: boolean;
  letters?: FlameLetterNode[];
}

export interface SweepSpan {
  x: number;
  w: number;
  letterX: number[] | null;
  letterW: number[] | null;
  reach: number;
  rowStart: boolean;
  rowEnd: boolean;
}

export interface LineSweep {
  spans: SweepSpan[];
  fade: number;
  edges: number[];
}

function getSweepReach(word: SweepWordInput, rowEnd: boolean): number {
  const R = LINE_SWEEP.Reach;
  if (word.letters?.length) {
    return word.wordLetters <= 2 ? R.ShortSplit : R.Split;
  }
  if (rowEnd) return R.RowEnd;
  return word.wordLetters <= 2 ? R.Short : R.Word;
}

export function measureLineSweep(words: SweepWordInput[]): LineSweep | null {
  const spans: SweepSpan[] = [];
  const tops: number[] = [];
  let x = 0;
  let fontPx = 0;

  for (const word of words) {
    const width = word.el.offsetWidth;
    tops.push(word.el.offsetTop);
    let letterX: number[] | null = null;
    let letterW: number[] | null = null;
    if (word.letters?.length) {
      letterX = [];
      letterW = [];
      let lx = 0;
      for (const letter of word.letters) {
        const lw = letter.el.offsetWidth;
        letterX.push(lx);
        letterW.push(lw);
        lx += lw;
      }
    }
    if (!fontPx) {
      fontPx = parseFloat(getComputedStyle(word.el).fontSize) || 0;
    }
    spans.push({
      x,
      w: width,
      letterX,
      letterW,
      reach: 0,
      rowStart: false,
      rowEnd: false,
    });
    x += width;
  }

  if (x <= 0 || fontPx <= 0) return null;

  let prev = -1;
  for (let i = 0; i < spans.length; i += 1) {
    if (prev < 0 || tops[i] > tops[prev] + 1) {
      spans[i].rowStart = true;
      if (prev >= 0) spans[prev].rowEnd = true;
    }
    prev = i;
  }
  if (prev >= 0) spans[prev].rowEnd = true;

  for (let i = 0; i < spans.length; i += 1) {
    spans[i].reach = getSweepReach(words[i], spans[i].rowEnd);
  }

  return {
    spans,
    fade: fontPx * LINE_SWEEP.FadeEm,
    edges: Array.from({ length: words.length }, () => -Infinity),
  };
}

function getPacedShare(
  word: SweepWordInput,
  span: SweepSpan,
  positionMs: number,
): number | null {
  const letters = word.letters;
  const { letterX: lx, letterW: lw } = span;
  if (!letters?.length || !lx || !lw || letters.length !== lx.length) {
    return null;
  }
  const width = lx[lx.length - 1] + lw[lw.length - 1];
  if (width <= 0) return null;
  let x = 0;
  for (let j = 0; j < letters.length; j += 1) {
    const letter = letters[j];
    if (positionMs < letter.startMs) break;
    const len = letter.endMs - letter.startMs;
    const filled = len > 0 ? Math.min(1, (positionMs - letter.startMs) / len) : 1;
    x = lx[j] + lw[j] * filled;
    if (filled < 1) break;
  }
  return Math.min(1, x / width);
}

export function updateLineSweep(
  sweep: LineSweep,
  words: SweepWordInput[],
  positionMs: number,
): void {
  const { spans, edges } = sweep;
  const half = sweep.fade / 2;
  let reached = -Infinity;
  let carried = -Infinity;

  for (let i = 0; i < spans.length; i += 1) {
    const span = spans[i];
    const word = words[i];
    const hasPauseBefore =
      i > 0 && word.startMs - words[i - 1].endMs > SWEEP_PAUSE_GAP_MS;
    const hasPauseAfter =
      i + 1 < spans.length &&
      words[i + 1].startMs - word.endMs > SWEEP_PAUSE_GAP_MS;
    const start = span.x - half;
    const from =
      span.rowStart || hasPauseBefore ? start : Math.max(start, carried);
    const reach = hasPauseAfter ? LINE_SWEEP.Reach.RowEnd : span.reach;
    const to = Math.max(from, span.x + span.w + sweep.fade * reach - half);
    carried = hasPauseAfter ? -Infinity : to;
    let at = -Infinity;
    if (positionMs >= word.endMs) {
      at = to;
      const lit = span.x + span.w + half;
      if ((span.rowEnd || hasPauseAfter) && to < lit) {
        at =
          to +
          (lit - to) *
            Math.min(1, (positionMs - word.endMs) / LINE_SWEEP.RushMs);
      }
    } else if (positionMs > word.startMs) {
      const paced = word.paced ? getPacedShare(word, span, positionMs) : null;
      const share =
        paced ??
        (positionMs - word.startMs) / Math.max(1, word.endMs - word.startMs);
      at = from + (to - from) * share;
    }
    edges[i] = at;
    if (at > reached) reached = at;
  }

  let before = -Infinity;
  for (let i = 0; i < spans.length; i += 1) {
    const span = spans[i];
    const word = words[i];
    const hasPauseBefore =
      i > 0 && word.startMs - words[i - 1].endMs > SWEEP_PAUSE_GAP_MS;
    if (span.rowStart || hasPauseBefore) before = -Infinity;
    const at = edges[i];
    if (positionMs >= word.endMs) edges[i] = reached;
    else if (positionMs <= word.startMs) edges[i] = before;
    if (at > before) before = at;
  }
}

export function getSweepGradientPosition(
  edge: number,
  x: number,
  width: number,
  fade: number,
): number {
  if (edge === -Infinity) return -50;
  const rest = (width + fade / 2 - (edge - x)) / Math.max(1, width + fade);
  return clamp(100 - 150 * rest, -50, 100);
}

export function getSweepLetterPosition(
  sweep: LineSweep,
  wordIndex: number,
  letterIndex: number,
): number | null {
  const span = sweep.spans[wordIndex];
  if (!span?.letterX || !span.letterW || letterIndex >= span.letterX.length) {
    return null;
  }
  return getSweepGradientPosition(
    sweep.edges[wordIndex],
    span.x + span.letterX[letterIndex],
    span.letterW[letterIndex],
    sweep.fade,
  );
}

// ---------------------------------------------------------------------------
// Interlude 3-Dot Breathing & Progress Math
// ---------------------------------------------------------------------------

function dotBreath(x: number): number {
  const extra = INTERLUDE_DOTS.BreathScale;
  return x < 0.5
    ? 1 + extra * dotBreathEase(x * 2)
    : 1 + extra - extra * dotBreathEase((x - 0.5) * 2);
}

export function computeInterludeDots(
  lineStartMs: number,
  lineEndMs: number,
  positionMs: number,
  dotCount = 3,
): { dotOpacities: number[]; groupScale: number; groupOpacity: number } {
  const D = INTERLUDE_DOTS;
  const elapsed = positionMs - lineStartMs;
  const exitAt = Math.max(
    0,
    lineEndMs - lineStartMs - PRE_HIDDEN_DOT_LINE_MS - D.ExitGrowMs,
  );
  const share = (exitAt + D.ExitGrowMs) / Math.max(1, dotCount);

  const dotOpacities: number[] = [];
  for (let index = 0; index < dotCount; index += 1) {
    let fill: number;
    if (index < dotCount - 1) {
      fill = dotFillEase(
        clamp((elapsed - index * share) / Math.max(1, share), 0, 1),
      );
    } else {
      const from = index * share;
      const room = Math.max(1, exitAt - from);
      const reached = Math.min(1, room / Math.max(1, share));
      fill =
        elapsed < exitAt
          ? reached * dotFillEase(clamp((elapsed - from) / room, 0, 1))
          : reached +
            (1 - reached) * clamp((elapsed - exitAt) / D.ExitGrowMs, 0, 1);
    }
    const enter =
      clamp((elapsed - index * D.EnterStaggerMs) / D.EnterMs, 0, 1) ** 2;
    dotOpacities.push((D.Dim + (D.Lit - D.Dim) * fill) * enter);
  }

  const breathScale = (at: number) => {
    const cycles = Math.floor(exitAt / D.BreathMs);
    if (cycles < 1) return 1;
    const length = exitAt / cycles;
    return dotBreath((clamp(at, 0, exitAt) % length) / length);
  };

  let groupScale: number;
  let groupOpacity = 1;
  if (elapsed < exitAt) {
    groupScale = breathScale(elapsed);
  } else if (elapsed < exitAt + D.ExitGrowMs) {
    const from = breathScale(exitAt);
    const top = 1 + D.BreathScale;
    groupScale =
      from + (top - from) * emphasisEase((elapsed - exitAt) / D.ExitGrowMs);
  } else {
    const x = dotExitEase(
      clamp((elapsed - exitAt - D.ExitGrowMs) / D.ExitShrinkMs, 0, 1),
    );
    groupScale = 1 + D.BreathScale + (D.ExitScale - 1 - D.BreathScale) * x;
    groupOpacity = 1 - x;
  }

  return { dotOpacities, groupScale, groupOpacity };
}
