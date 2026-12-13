import { open, save } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  ArrowDownUp,
  ArrowLeft,
  Check,
  Download,
  Info,
  Music2,
  Pause,
  Play,
  Plus,
  Sparkles,
  Trash2,
  Undo2,
  Upload,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useNavigate, useParams } from "react-router-dom";

import { LyricsSourceMenu } from "../components/lyrics/LyricsSourceMenu";
import { SyllableAlignDebugModal } from "../components/lyrics/SyllableAlignDebugModal";
import {
  type EditableWordLine,
  lyricLinesToWordLines,
  WordTimingEditor,
  wordLinesToLyricLines,
} from "../components/lyrics/WordTimingEditor";
import { ConfirmDialog } from "../components/ui/Dialog";
import { Modal } from "../components/ui/Modal";
import { WaveformSeek } from "../components/ui/WaveformSeek";
import { formatTime } from "../lib/format";
import { api } from "../lib/ipc";
import {
  cachedLyrics,
  countUntimed,
  formatLrcTime,
  isOutOfOrder,
  lyricsMeta,
  lyricsToLrcLines,
  notifyLyricsChanged,
  openExternalUrl,
  orderLrcLines,
  parseLrcTime,
  rememberLyrics,
} from "../lib/lyrics";
import { normalizeLines } from "../lib/lyricsEngine";
import type {
  LrcLine,
  LrcMeta,
  Lyrics,
  LyricsSource,
  Song,
} from "../lib/types";
import { detectSyncKind, useLyricsProvider } from "../store/lyrics";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import styles from "../styles/lyrics.module.css";
import ui from "../styles/ui.module.css";

type EditableLine = LrcLine & { id: string };

let lineSequence = 0;

function editableId(): string {
  lineSequence += 1;
  return `line-${lineSequence}`;
}

function toEditable(lines: LrcLine[]): EditableLine[] {
  return lines.map((line) => ({
    id: editableId(),
    startMs: line.startMs,
    text: line.text,
  }));
}

function sanitizeFileName(value: string): string {
  return value.replace(/[\\/:*?"<>|]/g, "_").trim() || "lyrics";
}

function TimeField({
  value,
  disabled,
  onCommit,
}: {
  value: number | null;
  disabled?: boolean;
  onCommit: (value: number | null) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value == null ? "" : formatLrcTime(value));
  const cancelled = useRef(false);

  useEffect(() => {
    if (!editing) setDraft(value == null ? "" : formatLrcTime(value));
  }, [value, editing]);

  const reset = () => {
    setEditing(false);
    setDraft(value == null ? "" : formatLrcTime(value));
  };

  const commit = () => {
    if (cancelled.current) {
      cancelled.current = false;
      reset();
      return;
    }
    if (!draft.trim()) {
      onCommit(null);
      setEditing(false);
      return;
    }
    const parsed = parseLrcTime(draft);
    if (parsed == null) {
      reset();
      return;
    }
    onCommit(parsed);
    setEditing(false);
    setDraft(formatLrcTime(parsed));
  };

  return (
    <input
      className={styles.timeInput}
      value={draft}
      placeholder="--:--.--"
      spellCheck={false}
      disabled={disabled}
      onFocus={(event) => {
        setEditing(true);
        event.currentTarget.select();
      }}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          event.currentTarget.blur();
        } else if (event.key === "Escape") {
          event.preventDefault();
          cancelled.current = true;
          event.currentTarget.blur();
        }
      }}
      aria-label="Line timestamp"
    />
  );
}

function findActiveLineIndex(
  lines: EditableLine[],
  positionMs: number,
): number {
  for (let i = 0; i < lines.length; i += 1) {
    const startMs = lines[i].startMs;
    if (
      startMs != null &&
      positionMs >= startMs &&
      (lines[i + 1]?.startMs ?? Number.POSITIVE_INFINITY) > positionMs
    ) {
      return i;
    }
  }
  return -1;
}

function EditorTransportBar({
  trackId,
  song,
  isCurrent,
  playing,
  duration,
  lineRate,
  onPlay,
  onSeek,
  onChangeRate,
}: {
  trackId: string;
  song: Song | null;
  isCurrent: boolean;
  playing: boolean;
  duration: number;
  lineRate: number;
  onPlay: () => void;
  onSeek: (value: number) => void;
  onChangeRate: (rate: number) => void;
}) {
  const playerPosition = usePlayer((state) => state.position);
  const position = isCurrent ? playerPosition : 0;

  return (
    <div className={styles.transport}>
      <button
        type="button"
        className={`${styles.playBtn} ${playing ? styles.playBtnAccent : ""}`}
        onClick={onPlay}
        aria-label={playing ? "Pause" : "Play track"}
        disabled={!song}
      >
        {playing ? <Pause size={17} /> : <Play size={17} />}
      </button>
      <div className={styles.transportTime}>
        <strong>{formatTime(position)}</strong> / {formatTime(duration)}
      </div>
      <WaveformSeek
        className={styles.transportWave}
        value={position}
        max={duration}
        onCommit={onSeek}
        trackId={trackId}
        ariaLabel="Track position"
        height={42}
      />
      <div className={styles.speedPills} role="group" aria-label="Playback speed">
        {([0.5, 0.75, 1] as const).map((opt) => (
          <button
            key={opt}
            type="button"
            className={`${styles.speedPill} ${lineRate === opt ? styles.speedPillActive : ""}`}
            onClick={() => onChangeRate(opt)}
            title={`Play at ${opt}x speed`}
          >
            {opt}x
          </button>
        ))}
      </div>
      <span className={styles.rowMeta}>
        {isCurrent ? "" : "Load the track to sync"}
      </span>
    </div>
  );
}

function WordTimingEditorBridge({
  trackId,
  durationSec,
  wordLines,
  isCurrent,
  playing,
  onPlayToggle,
  onChange,
  onSeek,
  onConvertFromLines,
  getExactPositionMs,
}: {
  trackId: string;
  durationSec: number;
  wordLines: EditableWordLine[];
  isCurrent: boolean;
  playing: boolean;
  onPlayToggle: () => void;
  onChange: (next: EditableWordLine[]) => void;
  onSeek: (sec: number) => void;
  onConvertFromLines: () => void;
  getExactPositionMs: () => Promise<number>;
}) {
  const playerPosition = usePlayer((state) => state.position);
  const positionMs = isCurrent ? playerPosition * 1000 : 0;

  return (
    <WordTimingEditor
      trackId={trackId}
      durationSec={durationSec}
      wordLines={wordLines}
      positionMs={positionMs}
      isCurrent={isCurrent}
      playing={playing}
      onPlayToggle={onPlayToggle}
      onChange={onChange}
      onSeek={onSeek}
      onConvertFromLines={onConvertFromLines}
      getExactPositionMs={getExactPositionMs}
    />
  );
}

export function LyricsEditorView() {
  const { trackId = "" } = useParams();
  const navigate = useNavigate();
  const toast = useToast((state) => state.show);

  const [song, setSong] = useState<Song | null>(null);
  const [lines, setLines] = useState<EditableLine[]>([]);
  const [wordLines, setWordLines] = useState<EditableWordLine[]>([]);
  const [editorMode, setEditorMode] = useState<"lines" | "words">("lines");
  const [baseMeta, setBaseMeta] = useState<LrcMeta | null>(null);
  const [source, setSource] = useState<LyricsSource>("none");
  const [sourceUrl, setSourceUrl] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [leaveOpen, setLeaveOpen] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  const [undoCount, setUndoCount] = useState(0);
  const [lineRate, setLineRate] = useState<number>(1);
  const [alignStatus, setAlignStatus] = useState<string | null>(null);
  const [syllableDebugOpen, setSyllableDebugOpen] = useState(false);
  const [pasteLyricsOpen, setPasteLyricsOpen] = useState(false);
  const [pasteLyricsText, setPasteLyricsText] = useState("");

  useEffect(() => {
    return () => {
      void api.playerSetRate(1).catch(() => {});
    };
  }, []);

  const changeLineRate = useCallback((nextRate: number) => {
    setLineRate(nextRate);
    void api.playerSetRate(nextRate).catch(() => {});
  }, []);

  const undoStack = useRef<EditableLine[][]>([]);
  const focusUndoPendingRef = useRef<string | null>(null);
  const linesRef = useRef(lines);
  linesRef.current = lines;

  const currentTrack = usePlayer((state) => state.track);
  const lyricsProvider = useLyricsProvider((state) => state.provider);
  const mlLyricsEnabled = useLyricsProvider((state) => state.mlLyricsEnabled);
  const mlDebugTools = useLyricsProvider((state) => state.mlDebugTools);
  const alignModelId = useLyricsProvider((state) => state.alignModelId);
  const alignNwRefine = useLyricsProvider((state) => state.alignNwRefine);
  const alignVocalSeparation = useLyricsProvider((state) => state.alignVocalSeparation);
  const setAlignVocalSeparation = useLyricsProvider((state) => state.setAlignVocalSeparation);
  const setResolvedLyrics = useLyricsProvider((state) => state.setResolved);
  const playerStatus = usePlayer((state) => state.status);
  const playerDuration = usePlayer((state) => state.duration);
  const playSongs = usePlayer((state) => state.playSongs);
  const toggle = usePlayer((state) => state.toggle);
  const seek = usePlayer((state) => state.seek);
  const pause = usePlayer((state) => state.pause);

  const isCurrent = currentTrack?.id === trackId;
  const duration =
    isCurrent && playerDuration > 0 ? playerDuration : song?.duration ?? 0;
  const playing = isCurrent && playerStatus === "playing";
  const activeLineIndex = usePlayer((state) =>
    isCurrent && editorMode === "lines"
      ? findActiveLineIndex(lines, state.position * 1000)
      : -1,
  );

  useEffect(() => {
    let cancelled = false;

    async function load() {
      setLoading(true);
      setError(null);
      setDirty(false);
      setLines([]);
      setSong((current) => (current?.id === trackId ? current : null));
      undoStack.current = [];
      setUndoCount(0);

      const songResult = await api.getSong(trackId).catch(() => null);
      if (cancelled) return;
      if (songResult) setSong(songResult);

      // Build lookup metadata identically to LyricsPanel so the backend cache
      // key and LyricsPlus auto-upgrade always resolve the exact same lyrics.
      const activeTrack = usePlayer.getState().track;
      const reqMeta =
        activeTrack?.id === trackId
          ? lyricsMeta({
              title: activeTrack.title,
              artist: activeTrack.artist ?? "",
              album: activeTrack.album ?? "",
              duration: activeTrack.duration,
              isrc: activeTrack.isrc ?? songResult?.isrc,
            })
          : songResult
            ? lyricsMeta(songResult)
            : undefined;

      let loadedLyrics = cachedLyrics(trackId, lyricsProvider) ?? null;
      if (!loadedLyrics) {
        try {
          loadedLyrics = await api.getLyrics(trackId, reqMeta, lyricsProvider);
          rememberLyrics(trackId, loadedLyrics, lyricsProvider);
        } catch {
          loadedLyrics = null;
        }
      }

      // Match LyricsPanel's exact auto-upgrade to LyricsPlus / lrc.red for
      // word-synced lyrics so the editor and player always operate on the exact
      // same timings.
      if (
        !cancelled &&
        loadedLyrics &&
        lyricsProvider === "auto" &&
        loadedLyrics.source !== "local" &&
        !loadedLyrics.synced?.some((line) => line.syllables?.length) &&
        reqMeta
      ) {
        const hasInitialContent = Boolean(
          loadedLyrics.synced?.length || loadedLyrics.plain?.trim(),
        );
        let fallbackUpgrade: Lyrics | null = null;

        for (const candidateProvider of ["lyricsplus", "lrcred"] as const) {
          if (cancelled) break;
          try {
            const upgraded = await api.getLyrics(
              trackId,
              reqMeta,
              candidateProvider,
            );
            const hasWords = Boolean(
              upgraded.synced?.some((line) => line.syllables?.length),
            );
            if (hasWords) {
              rememberLyrics(trackId, upgraded, "auto");
              rememberLyrics(trackId, upgraded, candidateProvider);
              loadedLyrics = upgraded;
              fallbackUpgrade = null;
              break;
            }
            if (
              !hasInitialContent &&
              !fallbackUpgrade &&
              Boolean(upgraded.synced?.length || upgraded.plain?.trim())
            ) {
              rememberLyrics(trackId, upgraded, candidateProvider);
              fallbackUpgrade = upgraded;
            }
          } catch {
            // Try the next word-synced provider on error.
          }
        }

        if (!cancelled && fallbackUpgrade) {
          rememberLyrics(trackId, fallbackUpgrade, "auto");
          loadedLyrics = fallbackUpgrade;
        }
      }
      if (cancelled) return;

      const durSec =
        (activeTrack?.id === trackId ? activeTrack.duration : undefined) ??
        songResult?.duration ??
        0;
      const normalized = normalizeLines(loadedLyrics, durSec);
      const hasContent =
        Boolean(normalized.length) || Boolean(loadedLyrics?.plain);
      setLines(toEditable(lyricsToLrcLines(loadedLyrics)));
      const hasWordTimings = Boolean(
        normalized.some((l) => l.syllables && l.syllables.length > 0),
      );
      if (normalized.length) {
        setWordLines(
          lyricLinesToWordLines(
            normalized,
            durSec > 0 ? Math.round(durSec * 1000) : null,
          ),
        );
        setEditorMode(hasWordTimings ? "words" : "lines");
      } else {
        setWordLines([]);
        setEditorMode("lines");
      }
      setBaseMeta({
        title: loadedLyrics?.title ?? songResult?.title ?? activeTrack?.title ?? null,
        artist: loadedLyrics?.artist ?? songResult?.artist ?? activeTrack?.artist ?? null,
        album: loadedLyrics?.album ?? songResult?.album ?? activeTrack?.album ?? null,
        durationMs: durSec > 0 ? Math.round(durSec * 1000) : null,
      });
      const resolvedSource = hasContent ? loadedLyrics?.source ?? "server" : "none";
      setSource(resolvedSource);
      setSourceUrl(hasContent ? loadedLyrics?.sourceUrl ?? null : null);
      setResolvedLyrics({
        trackId,
        source: resolvedSource,
        syncKind: detectSyncKind(loadedLyrics),
        mlSynced: Boolean(loadedLyrics?.mlSynced),
      });
      if (!songResult && !hasContent) {
        setError("Could not load this track. The server may be unreachable.");
      }

      setSelectedId(null);
      setLoading(false);
    }

    void load();
    return () => {
      cancelled = true;
    };
  }, [trackId, reloadKey, lyricsProvider]);

  const timedLines = useMemo(
    () => lines.filter((line) => line.startMs != null),
    [lines],
  );
  const untimedCount = countUntimed(lines);
  const outOfOrder = useMemo(() => isOutOfOrder(lines), [lines]);
  const duplicates = useMemo(() => {
    const seen = new Set<number>();
    let count = 0;
    for (const line of lines) {
      if (line.startMs == null) continue;
      if (seen.has(line.startMs)) count += 1;
      seen.add(line.startMs);
    }
    return count;
  }, [lines]);

  const pushUndo = useCallback(() => {
    undoStack.current.push(
      linesRef.current.map((line) => ({ ...line })),
    );
    if (undoStack.current.length > 80) undoStack.current.shift();
    setUndoCount(undoStack.current.length);
  }, []);

  const undo = useCallback(() => {
    const previous = undoStack.current.pop();
    if (!previous) return;
    setLines(previous);
    setUndoCount(undoStack.current.length);
    setDirty(true);
  }, []);

  // Ctrl/Cmd+Z undo shortcut in Lines mode
  useEffect(() => {
    if (editorMode !== "lines") return;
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
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "z") {
        event.preventDefault();
        undo();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [editorMode, undo]);

  const updateLine = useCallback(
    (id: string, patch: Partial<LrcLine>) => {
      setLines((current) =>
        current.map((line) => (line.id === id ? { ...line, ...patch } : line)),
      );
      setDirty(true);
    },
    [],
  );

  const setLineTime = useCallback(
    (id: string, startMs: number | null) => {
      const current = linesRef.current.find((line) => line.id === id);
      if (!current || current.startMs === startMs) return;
      pushUndo();
      updateLine(id, { startMs });
    },
    [pushUndo, updateLine],
  );

  const applyTap = useCallback(
    async (lineId: string) => {
      if (!isCurrent) {
        if (song) {
          playSongs([song], 0);
          toast("Loading the track — tap again once it plays.");
        } else {
          toast("Play this track before syncing.");
        }
        return;
      }

      let seconds: number;
      try {
        seconds = await api.playerPositionNow();
      } catch (err) {
        toast(err instanceof Error ? err.message : String(err));
        return;
      }
      const startMs = Math.max(0, Math.round(seconds * 1000));
      const current = linesRef.current;
      const index = current.findIndex((line) => line.id === lineId);
      pushUndo();
      setLines((value) =>
        value.map((line) =>
          line.id === lineId ? { ...line, startMs } : line,
        ),
      );
      setDirty(true);

      const next = current[index + 1];
      setSelectedId(next?.id ?? lineId);
    },
    [isCurrent, song, playSongs, toast, pushUndo],
  );

  const tapNext = useCallback(() => {
    const current = linesRef.current;
    const target =
      current.find((line) => line.id === selectedId) ??
      current.find((line) => line.startMs == null) ??
      current[0];
    if (!target) {
      toast("Add a line first.");
      return;
    }
    void applyTap(target.id);
  }, [selectedId, applyTap, toast]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey) return;
      if (event.altKey) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName ?? "";
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        Boolean(target?.isContentEditable)
      ) {
        return;
      }

      if (event.key.toLowerCase() === "t") {
        event.preventDefault();
        tapNext();
        return;
      }

      if (event.key.toLowerCase() === "z") {
        event.preventDefault();
        undo();
        return;
      }

      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const current = linesRef.current;
        if (!current.length) return;
        event.preventDefault();
        const index = current.findIndex((line) => line.id === selectedId);
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const nextIndex = Math.min(
          current.length - 1,
          Math.max(0, (index === -1 ? 0 : index) + delta),
        );
        setSelectedId(current[nextIndex]?.id ?? null);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [tapNext, undo, selectedId]);

  const addLine = useCallback(() => {
    pushUndo();
    const line: EditableLine = { id: editableId(), startMs: null, text: "" };
    setLines((current) => {
      const index = current.findIndex((item) => item.id === selectedId);
      if (index === -1) return [...current, line];
      const next = [...current];
      next.splice(index + 1, 0, line);
      return next;
    });
    setSelectedId(line.id);
    setDirty(true);
  }, [pushUndo, selectedId]);

  const handlePasteLyrics = useCallback(
    (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      const texts = pasteLyricsText
        .split(/\r\n?|\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      if (!texts.length) {
        toast("Paste at least one lyric line.");
        return;
      }

      pushUndo();
      const added = texts.map((text) => ({
        id: editableId(),
        startMs: null,
        text,
      }));
      setLines((current) => [...current, ...added]);
      setWordLines([]);
      setSelectedId(added.at(-1)?.id ?? null);
      setDirty(true);
      setPasteLyricsText("");
      setPasteLyricsOpen(false);
      toast(`Added ${added.length} untimed lines.`);
    }, [pasteLyricsText, pushUndo, toast],
  );

  const deleteLine = useCallback(
    (id: string) => {
      pushUndo();
      setLines((current) => current.filter((line) => line.id !== id));
      setDirty(true);
      setSelectedId((current) => (current === id ? null : current));
    },
    [pushUndo],
  );

  const nudge = useCallback(
    (delta: number, scope: "line" | "all") => {
      if (scope === "line" && !selectedId) return;
      pushUndo();
      setLines((current) =>
        current.map((line) => {
          if (line.startMs == null) return line;
          if (scope === "line" && line.id !== selectedId) return line;
          return { ...line, startMs: Math.max(0, line.startMs + delta) };
        }),
      );
      setDirty(true);
    },
    [pushUndo, selectedId],
  );

  const distribute = useCallback(() => {
    const current = linesRef.current;
    if (current.length < 2) {
      toast("Add at least two lines to distribute timings.");
      return;
    }
    const total =
      duration > 0
        ? Math.max(1000, duration * 1000 - 800)
        : (current.length - 1) * 4000;
    pushUndo();
    setLines((value) =>
      value.map((line, index) => ({
        ...line,
        startMs: Math.round((index / (value.length - 1)) * total),
      })),
    );
    setDirty(true);
  }, [duration, pushUndo, toast]);

  const sortLines = useCallback(() => {
    const ordered = orderLrcLines(linesRef.current);
    const alreadySorted = ordered.every(
      (line, index) => line.id === linesRef.current[index]?.id,
    );
    if (alreadySorted) return;
    pushUndo();
    setLines(ordered);
    setDirty(true);
  }, [pushUndo]);

  const convertLinesToWords = useCallback(() => {
    const ordered = orderLrcLines(
      linesRef.current
        .filter((l) => l.text.trim().length > 0)
        .map((line) => ({
          startMs: line.startMs,
          text: line.text,
        })),
    );
    let cursor = 0;
    const syncedLines = ordered.map((l) => {
      const startMs = l.startMs ?? cursor;
      cursor = startMs + 3000;
      return { startMs, text: l.text };
    });
    const converted = lyricLinesToWordLines(
      syncedLines,
      duration > 0 ? Math.round(duration * 1000) : baseMeta?.durationMs ?? null,
    );
    setWordLines(converted);
    setEditorMode("words");
    setDirty(true);
    toast(`Split ${converted.length} lines into editable words.`);
  }, [baseMeta?.durationMs, duration, toast]);

  const handleWordLinesChange = useCallback((next: EditableWordLine[]) => {
    setWordLines(next);
    setDirty(true);
  }, []);

  const getExactPositionMs = useCallback(async () => {
    try {
      const sec = await api.playerPositionNow();
      return sec * 1000;
    } catch {
      return usePlayer.getState().position * 1000;
    }
  }, []);

  const saveLyrics = useCallback(async (): Promise<boolean> => {
    setSaving(true);
    try {
      const meta: LrcMeta = {
        title: song?.title ?? baseMeta?.title ?? null,
        artist: song?.artist ?? baseMeta?.artist ?? null,
        album: song?.album ?? baseMeta?.album ?? null,
        durationMs:
          duration > 0
            ? Math.round(duration * 1000)
            : baseMeta?.durationMs ?? null,
      };
      if (editorMode === "words" && wordLines.length > 0) {
        const lyricLines = wordLinesToLyricLines(wordLines);
        const saved = await api.saveLocalTtmlLyrics(trackId, lyricLines, meta);
        setLines(toEditable(lyricsToLrcLines(saved)));
        if (saved.synced?.length) {
          setWordLines(lyricLinesToWordLines(saved.synced, meta.durationMs));
        }
        setBaseMeta(meta);
        setSource("local");
        setResolvedLyrics({
          trackId,
          source: "local",
          syncKind: detectSyncKind(saved),
        });
        setDirty(false);
        setSelectedId(null);
        setUndoCount(0);
        undoStack.current = [];
        notifyLyricsChanged(trackId);
        toast("Word-synced TTML lyrics saved.");
        return true;
      }
      const ordered = orderLrcLines(
        linesRef.current.map((line) => ({
          startMs: line.startMs,
          text: line.text,
        })),
      );
      const saved = await api.saveLocalLyrics(trackId, ordered, meta);
      setLines(toEditable(saved.lines));
      setBaseMeta(saved.meta);
      setSource("local");
      setResolvedLyrics({
        trackId,
        source: "local",
        syncKind: saved.synced?.length ? "line" : saved.plain ? "plain" : "none",
      });
      setDirty(false);
      setSelectedId(null);
      setUndoCount(0);
      undoStack.current = [];
      notifyLyricsChanged(trackId);
      toast("Lyrics saved.");
      return true;
    } catch (err) {
      usePlayer.getState().reportError(String(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, [trackId, song, baseMeta, duration, toast, editorMode, wordLines, setResolvedLyrics]);

  const handleImport = useCallback(async () => {
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        filters: [
          { name: "Lyrics", extensions: ["lrc", "ttml", "xml", "txt"] },
          { name: "All files", extensions: ["*"] },
        ],
      });
      const path = Array.isArray(selected) ? selected[0] : selected;
      if (!path) return;
      if (/\.(ttml|xml)$/i.test(path)) {
        const imported = await api.importTtmlLyrics(trackId, path);
        setLines(toEditable(lyricsToLrcLines(imported)));
        if (imported.synced?.length) {
          setWordLines(
            lyricLinesToWordLines(
              imported.synced,
              duration > 0 ? Math.round(duration * 1000) : null,
            ),
          );
          setEditorMode("words");
        }
        setSource("local");
        setDirty(false);
        setSelectedId(null);
        notifyLyricsChanged(trackId);
        toast("Imported word-synced TTML lyrics.");
        return;
      }
      const imported = await api.importLyricsFile(path);
      pushUndo();
      setLines(toEditable(imported.lines));
      if (imported.meta.title || imported.meta.artist) {
        setBaseMeta((current) => ({
          title: imported.meta.title ?? current?.title ?? null,
          artist: imported.meta.artist ?? current?.artist ?? null,
          album: imported.meta.album ?? current?.album ?? null,
          durationMs: imported.meta.durationMs ?? current?.durationMs ?? null,
        }));
      }
      setDirty(true);
      setSelectedId(null);
      toast(
        imported.lines.length
          ? `Imported ${imported.lines.length} lines.`
          : "Imported a file with no lyric lines.",
      );
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    }
  }, [pushUndo, toast, trackId]);

  const handleExport = useCallback(async () => {
    try {
      if (dirty || source !== "local") {
        const saved = await saveLyrics();
        if (!saved) return;
      }
      const baseName = sanitizeFileName(
        [song?.artist, song?.title].filter(Boolean).join(" - ") ||
          song?.title ||
          "lyrics",
      );
      if (editorMode === "words" && wordLines.length > 0) {
        const path = await save({
          defaultPath: `${baseName}.ttml`,
          filters: [{ name: "TTML lyrics", extensions: ["ttml"] }],
        });
        if (!path) return;
        const target = path.toLowerCase().endsWith(".ttml") ? path : `${path}.ttml`;
        await api.exportTtmlFile(trackId, target);
        toast("Exported .ttml file.");
        return;
      }
      const path = await save({
        defaultPath: `${baseName}.lrc`,
        filters: [{ name: "LRC lyrics", extensions: ["lrc"] }],
      });
      if (!path) return;
      const target = path.toLowerCase().endsWith(".lrc") ? path : `${path}.lrc`;
      await api.exportLyricsFile(trackId, target);
      toast("Exported .lrc file.");
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    }
  }, [dirty, source, saveLyrics, song, trackId, toast, editorMode, wordLines.length]);

  const handleDelete = useCallback(async () => {
    try {
      await api.deleteLocalLyrics(trackId);
      notifyLyricsChanged(trackId);
      setDeleteOpen(false);
      toast("Local lyrics deleted.");
      setReloadKey((value) => value + 1);
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    }
  }, [trackId, toast]);

  const handlePlay = () => {
    if (!song) return;
    if (!isCurrent) {
      playSongs([song], 0);
      return;
    }
    if (playerStatus === "playing") pause();
    else toggle();
  };

  const handleAutoAlignLines = useCallback(async () => {
    if (!trackId || alignStatus) return;
    const nonEmpty = linesRef.current.filter((l) => l.text.trim().length > 0);
    if (!nonEmpty.length) {
      toast("Add some lyric lines first before auto-syncing.");
      return;
    }

    setAlignStatus("Aligning…");
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await api.onAlignModelProgress((progress) => {
        if (progress.stage === "downloading") {
          const pct =
            progress.total && progress.total > 0
              ? ` ${Math.min(100, Math.round((progress.downloaded / progress.total) * 100))}%`
              : "";
          setAlignStatus(`Downloading model…${pct}`);
        } else if (progress.stage === "separating") {
          setAlignStatus(progress.detail ?? "Separating vocals…");
        } else if (progress.stage === "aligning") {
          setAlignStatus(progress.detail ?? "Aligning…");
        } else if (progress.stage === "ready") {
          setAlignStatus("Aligning…");
        }
      });
    } catch {
      // Ignore listener errors outside Tauri.
    }

    try {
      const aligned = await api.autoAlignLyricsLines(
        trackId,
        nonEmpty.map((l) => l.text),
        alignModelId,
        alignNwRefine,
        alignVocalSeparation,
      );
      if (!aligned.length) {
        toast("Auto-sync did not produce any timestamps.");
        return;
      }
      undoStack.current.push(linesRef.current.map((l) => ({ ...l })));
      if (undoStack.current.length > 100) undoStack.current.shift();
      setUndoCount(undoStack.current.length);

      let cursor = 0;
      const updated = linesRef.current.map((line) => {
        if (!line.text.trim()) return line;
        const hit = aligned[cursor++];
        return hit ? { ...line, startMs: hit.startMs } : line;
      });
      setLines(updated);
      setDirty(true);
      setResolvedLyrics({
        trackId,
        source,
        syncKind: "line",
        mlSynced: true,
      });
      toast(`Auto-synced ${aligned.length} lines with Whisper.`);
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      unlisten?.();
      setAlignStatus(null);
    }
  }, [trackId, alignStatus, toast, source, setResolvedLyrics, alignModelId, alignNwRefine, alignVocalSeparation]);

  const requestBack = () => {
    if (dirty) {
      setLeaveOpen(true);
      return;
    }
    navigate("/lyrics");
  };

  const subtitle = [song?.artist, song?.album].filter(Boolean).join(" · ");

  if (loading) {
    return (
      <div className={styles.loading}>
        <div className={ui.spinner} />
      </div>
    );
  }

  return (
    <div className={styles.editor}>
      <header className={styles.editorHead}>
        <button type="button" className={styles.back} onClick={requestBack}>
          <ArrowLeft size={15} />
          Lyrics
        </button>
        <div className={styles.headInfo}>
          <h1 className={styles.editorTitle}>
            {song?.title || baseMeta?.title || "Untitled track"}
          </h1>
          <div className={styles.editorSub}>
            {subtitle || baseMeta?.artist || "Local lyrics"}
          </div>
        </div>
        <div className={styles.headActions}>
          <LyricsSourceMenu trackId={trackId} variant="editor" />
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={() => void handleImport()}
          >
            <Upload size={14} />
            Import
          </button>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={() => void handleExport()}
            disabled={saving || (!lines.length && source !== "local")}
          >
            <Download size={14} />
            Export
          </button>
          {source === "local" ? (
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => setDeleteOpen(true)}
            >
              <Trash2 size={14} />
              Delete
            </button>
          ) : null}
          <button
            type="button"
            className={`${ui.button} ${ui.primary}`}
            onClick={() => void saveLyrics()}
            disabled={!dirty || saving}
          >
            <Check size={14} />
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </header>

      {editorMode === "lines" ? (
        <EditorTransportBar
          trackId={trackId}
          song={song}
          isCurrent={isCurrent}
          playing={playing}
          duration={duration}
          lineRate={lineRate}
          onPlay={handlePlay}
          onSeek={(value) => {
            if (isCurrent) seek(value);
            else if (song) playSongs([song], 0);
          }}
          onChangeRate={changeLineRate}
        />
      ) : null}

      <div className={styles.modeSwitchRow}>
        <div className={ui.segmented} role="tablist" aria-label="Lyrics editor mode">
          <button
            type="button"
            role="tab"
            aria-selected={editorMode === "lines"}
            className={`${ui.segment} ${editorMode === "lines" ? ui.segmentActive : ""}`}
            onClick={() => setEditorMode("lines")}
          >
            Lines (LRC)
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={editorMode === "words"}
            className={`${ui.segment} ${editorMode === "words" ? ui.segmentActive : ""}`}
            onClick={() => {
              if (!wordLines.length && lines.length > 0) {
                convertLinesToWords();
              } else {
                setEditorMode("words");
              }
            }}
          >
            Words &amp; Syllables (TTML)
          </button>
        </div>
        <span className={styles.rowMeta}>
          {editorMode === "words"
            ? `${wordLines.length} lines · saves as .ttml`
            : `${lines.length} lines · saves as .lrc`}
        </span>
        {mlLyricsEnabled && mlDebugTools ? (
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => setSyllableDebugOpen(true)}
            disabled={!timedLines.length && !wordLines.length}
            title="Align syllables/words with Whisper Cross-Attention DTW and inspect alignment diagnostics"
          >
            <Sparkles size={12} />
            ML Syllable Sync &amp; Debug
          </button>
        ) : null}
      </div>

      {editorMode === "lines" ? (
      <div className={styles.toolbar}>
        <div className={styles.toolGroup}>
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => setSelectedId(null)}
            disabled={!selectedId}
          >
            <Music2 size={13} />
            Clear selection
          </button>
        </div>
        <div className={styles.toolGroup}>
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => nudge(-100, "line")}
            disabled={!selectedId}
          >
            −100 ms
          </button>
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => nudge(100, "line")}
            disabled={!selectedId}
          >
            +100 ms
          </button>
        </div>
        <div className={styles.toolGroup}>
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => nudge(-100, "all")}
          >
            Shift all −0.1s
          </button>
          <button
            type="button"
            className={styles.toolButton}
            onClick={() => nudge(100, "all")}
          >
            Shift all +0.1s
          </button>
        </div>
        <div className={styles.toolGroup}>
          {mlLyricsEnabled ? (
            <label
              className={styles.debugCheckbox}
              title="Download the 316 MB CPU model and, when DirectML (Windows) or CUDA/cuDNN (Linux) is available, a 174 MB GPU model. Align against the isolated vocal stem; this can help masking but may soften consonants and use over 1 GB RAM."
            >
              <input
                type="checkbox"
                checked={alignVocalSeparation}
                onChange={(event) => setAlignVocalSeparation(event.target.checked)}
                disabled={Boolean(alignStatus)}
              />
              <span>Separate vocals first</span>
            </label>
          ) : null}
          {mlLyricsEnabled ? (
            <button
              type="button"
              className={styles.toolButton}
              onClick={() => void handleAutoAlignLines()}
              disabled={Boolean(alignStatus) || !lines.length}
              title="Auto-sync all lines to the audio using local Whisper ONNX model"
            >
              <Sparkles size={12} />
              {alignStatus ?? "Auto-sync lines (ML)"}
            </button>
          ) : null}
          <button
            type="button"
            className={styles.toolButton}
            onClick={distribute}
          >
            <ArrowDownUp size={12} />
            Distribute
          </button>
          <button
            type="button"
            className={styles.toolButton}
            onClick={sortLines}
            disabled={!outOfOrder}
          >
            Sort by time
          </button>
          <button
            type="button"
            className={styles.toolButton}
            onClick={undo}
            disabled={undoCount === 0}
          >
            <Undo2 size={12} />
            Undo
          </button>
        </div>

        <button
          type="button"
          className={styles.tapButton}
          onClick={tapNext}
          disabled={!lines.length}
          title="Stamp the selected (or next untimed) line with the current playback position"
        >
          Tap
          <kbd>T</kbd>
        </button>
      </div>
      ) : null}

      {error ? (
        <div className={`${styles.banner} ${styles.bannerError}`}>
          <AlertTriangle size={15} />
          <span>{error}</span>
        </div>
      ) : null}

      {source === "lyricsplus" ||
      source === "lrcred" ||
      source === "lrclib" ||
      source === "server" ? (
        <div className={styles.banner}>
          <Info size={15} />
          <span>
            {source === "lrcred" ? (
              <>
                These lyrics come from{" "}
                <a
                  href={sourceUrl ?? "https://lrc.red"}
                  className={styles.bannerLink}
                  target="_blank"
                  rel="noopener noreferrer"
                  onClick={(event) => {
                    event.preventDefault();
                    openExternalUrl(sourceUrl ?? "https://lrc.red");
                  }}
                >
                  lrc.red
                </a>
                . Saving stores a local copy that overrides the provider inside hush.
              </>
            ) : source === "lyricsplus" ? (
              "These lyrics come from LyricsPlus. Saving stores a local copy that overrides the provider inside hush."
            ) : source === "lrclib" ? (
              "These lyrics come from LRCLIB. Saving stores a local copy that overrides the provider inside hush."
            ) : (
              "These lyrics come from the server. Saving stores a local copy that overrides the server version inside hush."
            )}
          </span>
        </div>
      ) : null}

      {!isCurrent && editorMode === "lines" ? (
        <div className={styles.banner}>
          <Info size={15} />
          <span>
            Press play (or Tap) to load this track. Playback position is used
            to stamp lines while you tap along.
          </span>
        </div>
      ) : null}

      {untimedCount > 0 ? (
        <div className={`${styles.banner} ${styles.bannerWarning}`}>
          <AlertTriangle size={15} />
          <span>
            {untimedCount === 1
              ? "1 line has no timestamp yet."
              : `${untimedCount} lines have no timestamp yet.`}{" "}
            Select a line, play the track and tap T in time with the music.
          </span>
        </div>
      ) : null}

      {duplicates > 0 ? (
        <div className={`${styles.banner} ${styles.bannerWarning}`}>
          <AlertTriangle size={15} />
          <span>
            {duplicates === 1
              ? "Two lines share the same timestamp."
              : `${duplicates} timestamps are used more than once.`}
          </span>
        </div>
      ) : null}

      {editorMode === "words" ? (
        <WordTimingEditorBridge
          trackId={trackId}
          durationSec={duration}
          wordLines={wordLines}
          isCurrent={isCurrent}
          playing={playing}
          onPlayToggle={handlePlay}
          onChange={handleWordLinesChange}
          onSeek={(sec) => {
            if (isCurrent) seek(sec);
          }}
          onConvertFromLines={convertLinesToWords}
          getExactPositionMs={getExactPositionMs}
        />
      ) : (
        <>
          <div className={styles.lines}>
        {lines.map((line, index) => {
          const isSelected = line.id === selectedId;
          const near = index === activeLineIndex;
          return (
            <div
              key={line.id}
              className={`${styles.line} ${
                isSelected ? styles.lineSelected : ""
              } ${near ? styles.lineActive : ""}`}
              onMouseDown={() => setSelectedId(line.id)}
              onDoubleClick={() => {
                if (line.startMs != null && isCurrent) {
                  seek(line.startMs / 1000);
                }
              }}
              title={
                line.startMs != null
                  ? "Double-click to jump playback to this line"
                  : undefined
              }
            >
              <span className={styles.lineIndex}>
                {String(index + 1).padStart(2, "0")}
              </span>
              <TimeField
                value={line.startMs}
                onCommit={(value) => setLineTime(line.id, value)}
              />
              <input
                className={styles.textInput}
                value={line.text}
                placeholder="Lyric line"
                spellCheck={false}
                onFocus={() => {
                  setSelectedId(line.id);
                  focusUndoPendingRef.current = line.id;
                }}
                onChange={(event) => {
                  if (focusUndoPendingRef.current === line.id) {
                    pushUndo();
                    focusUndoPendingRef.current = null;
                  }
                  updateLine(line.id, { text: event.target.value });
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    addLine();
                  }
                }}
              />
              <button
                type="button"
                className={styles.lineTap}
                onClick={() => {
                  setSelectedId(line.id);
                  void applyTap(line.id);
                }}
                title="Stamp this line at the current position"
              >
                Tap
              </button>
              <button
                type="button"
                className={styles.lineDelete}
                onClick={() => deleteLine(line.id)}
                aria-label={`Delete line ${index + 1}`}
              >
                <Trash2 size={14} />
              </button>
            </div>
          );
        })}

        {lines.length ? (
          <div className={styles.lineAddActions}>
            <button type="button" className={styles.addLine} onClick={addLine}>
              <Plus size={14} />
              Add line
            </button>
            <button
              type="button"
              className={styles.addLine}
              onClick={() => setPasteLyricsOpen(true)}
            >
              <Upload size={14} />
              Paste lyrics
            </button>
          </div>
        ) : null}
      </div>

      {!lines.length && !error ? (
        <div className={styles.empty}>
          <div className={styles.emptyTitle}>No lyrics yet</div>
          Add lines to sync them with the track, import an .lrc file, or paste
          all your lyrics at once.
          <div className={styles.lineAddActions}>
            <button type="button" className={styles.addLine} onClick={addLine}>
              <Plus size={14} />
              Add first line
            </button>
            <button
              type="button"
              className={styles.addLine}
              onClick={() => setPasteLyricsOpen(true)}
            >
              <Upload size={14} />
              Paste lyrics
            </button>
          </div>
        </div>
      ) : null}

      {timedLines.length === 0 && lines.length > 0 ? (
        <div className={`${styles.banner} ${styles.bannerWarning}`}>
          <AlertTriangle size={15} />
          <span>
            Nothing is timed yet. Use <strong>Distribute</strong> for a rough
            starting point, then tap along to refine each line.
          </span>
        </div>
      ) : null}
        </>
      )}

      <Modal
        open={pasteLyricsOpen}
        title="Paste lyrics"
        onClose={() => setPasteLyricsOpen(false)}
      >
        <div className={ui.modalTitle}>Paste lyrics</div>
        <form className={styles.bulkLyricsForm} onSubmit={handlePasteLyrics}>
          <label className={ui.label} htmlFor="bulk-lyrics-input">
            Lyrics, one line per lyric line
          </label>
          <textarea
            id="bulk-lyrics-input"
            name="lyrics"
            className={`${ui.textarea} ${styles.bulkLyricsTextarea}`}
            value={pasteLyricsText}
            onChange={(event) => setPasteLyricsText(event.target.value)}
            rows={12}
            required
            data-autofocus
            aria-describedby="bulk-lyrics-hint"
            placeholder="Paste the full lyrics here…"
          />
          <p id="bulk-lyrics-hint" className={ui.hint}>
            Blank lines are ignored. The lyrics will be appended as untimed lines;
            use Import .lrc for lyrics that already have timestamps.
          </p>
          <div className={styles.bulkLyricsActions}>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => setPasteLyricsOpen(false)}
            >
              Cancel
            </button>
            <button type="submit" className={`${ui.button} ${ui.primary}`}>
              Add lines
            </button>
          </div>
        </form>
      </Modal>

      {mlLyricsEnabled && mlDebugTools ? (
        <SyllableAlignDebugModal
          open={syllableDebugOpen}
        trackId={trackId}
        lines={
          editorMode === "words" && wordLines.length > 0
            ? wordLinesToLyricLines(wordLines)
            : timedLines
                .filter((l) => l.text.trim().length > 0)
                .map((l) => ({
                  startMs: l.startMs ?? 0,
                  text: l.text,
                }))
        }
        isCurrent={isCurrent}
        onClose={() => setSyllableDebugOpen(false)}
        onSeek={(sec) => {
          if (isCurrent) {
            void seek(sec);
            if (usePlayer.getState().status !== "playing") {
              void toggle();
            }
          } else if (song) {
            playSongs([song], 0);
            window.setTimeout(() => void seek(sec), 250);
          }
        }}
        onTogglePlay={() => {
          if (isCurrent) {
            void toggle();
          } else if (song) {
            void playSongs([song], 0);
          }
        }}
        onApply={(alignedLines) => {
          const hasSyllables = alignedLines.some(
            (l) => l.syllables && l.syllables.length > 0,
          );
          setLines(
            alignedLines.map((l, idx) => ({
              id: `ml-${idx}-${l.startMs}`,
              startMs: l.startMs,
              text: l.text,
            })),
          );
          if (hasSyllables) {
            const durMs = duration > 0 ? Math.round(duration * 1000) : null;
            setWordLines(lyricLinesToWordLines(alignedLines, durMs));
            setEditorMode("words");
          } else {
            setEditorMode("lines");
          }
          setDirty(true);
          setResolvedLyrics({
            trackId,
            source,
            syncKind: hasSyllables ? "word" : "line",
            mlSynced: true,
          });
          toast(
            hasSyllables
              ? `Applied ML syllable timings to ${alignedLines.length} lines.`
              : `Applied ML line timings to ${alignedLines.length} lines.`,
          );
        }}
        />
      ) : null}
      <ConfirmDialog
        open={deleteOpen}
        title="Delete local lyrics?"
        message="This removes hush's saved lyrics for this track. Server lyrics (if any) will be shown again."
        confirmLabel="Delete"
        danger
        onConfirm={() => void handleDelete()}
        onCancel={() => setDeleteOpen(false)}
      />

      <ConfirmDialog
        open={leaveOpen}
        title="Discard unsaved changes?"
        message="Your edits to these lyrics have not been saved."
        confirmLabel="Discard"
        danger
        onConfirm={() => navigate("/lyrics")}
        onCancel={() => setLeaveOpen(false)}
      />
    </div>
  );
}
