import { AlertTriangle, Check, Cpu, Play, Sparkles } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { api } from "../../lib/ipc";
import { formatLrcTime } from "../../lib/lyrics";
import type {
  AlignedLineDebug,
  AlignModelId,
  AlignSyncMode,
  LyricLine,
  SyllableAlignDebugResult,
} from "../../lib/types";
import { usePlayer } from "../../store/player";
import { useLyricsProvider } from "../../store/lyrics";
import styles from "../../styles/lyrics.module.css";
import ui from "../../styles/ui.module.css";
import { Modal } from "../ui/Modal";

interface SyllableAlignDebugModalProps {
  open: boolean;
  trackId: string;
  lines: LyricLine[];
  isCurrent: boolean;
  onClose: () => void;
  onSeek: (seconds: number) => void;
  onTogglePlay?: () => void;
  onApply: (alignedLines: LyricLine[]) => void;
}

function VocalActivityCanvas({
  line,
  onSeek,
}: {
  line: AlignedLineDebug;
  onSeek: (seconds: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const w = canvas.clientWidth || 560;
    const h = canvas.clientHeight || 34;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, w, h);

    const act = line.vocalActivity;
    if (!act.length) return;

    // Filled vocal-activity curve (1 - P(blank)) from the CTC model
    ctx.beginPath();
    ctx.moveTo(0, h);
    for (let i = 0; i < act.length; i += 1) {
      const x = (i / Math.max(1, act.length - 1)) * w;
      const y = h - act[i] * (h - 4) - 2;
      ctx.lineTo(x, y);
    }
    ctx.lineTo(w, h);
    ctx.closePath();
    ctx.fillStyle = "rgba(130, 170, 255, 0.22)";
    ctx.fill();

    ctx.beginPath();
    for (let i = 0; i < act.length; i += 1) {
      const x = (i / Math.max(1, act.length - 1)) * w;
      const y = h - act[i] * (h - 4) - 2;
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.strokeStyle = "rgba(165, 200, 255, 0.72)";
    ctx.lineWidth = 1.25;
    ctx.stroke();
  }, [line]);

  return (
    <canvas
      ref={canvasRef}
      className={styles.debugWaveCanvas}
      style={{ cursor: "pointer" }}
      title="Click waveform to play from this point"
      onClick={(e) => {
        const rect = e.currentTarget.getBoundingClientRect();
        if (rect.width <= 0) return;
        const frac = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
        const ms = line.windowStartMs + frac * (line.windowEndMs - line.windowStartMs);
        onSeek(ms / 1000);
      }}
    />
  );
}

type DebugFilter = "all" | "low" | "issues" | "good";

function hasLineIssue(
  line: AlignedLineDebug,
  prevLine?: AlignedLineDebug,
): string | null {
  const dur = line.endMs - line.startMs;
  if (prevLine && line.startMs + 40 < prevLine.endMs) {
    return "Overlap";
  }
  if (dur < 320 && line.text.trim().length >= 8) {
    return "Short";
  }
  return null;
}

function SongQualityGraph({
  result,
  activeLineIndex,
  playheadMs,
  onSelectLine,
}: {
  result: SyllableAlignDebugResult;
  activeLineIndex: number | null;
  playheadMs: number | null;
  onSelectLine: (lineIndex: number) => void;
}) {
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const durationMs = Math.max(
    1,
    result.durationMs,
    ...result.lines.map((l) => l.endMs),
  );
  const hoveredLine =
    hoveredIdx != null
      ? result.lines.find((l) => l.lineIndex === hoveredIdx) ?? null
      : null;

  return (
    <div className={styles.debugOverview}>
      <div className={styles.debugOverviewHead}>
        <span className={styles.debugOverviewTitle}>
          Song alignment quality timeline
        </span>
        <span className={styles.debugOverviewHover}>
          {hoveredLine ? (
            <>
              <strong>#{hoveredLine.lineIndex + 1}</strong>{" "}
              {formatLrcTime(hoveredLine.startMs)} →{" "}
              {formatLrcTime(hoveredLine.endMs)} (
              {((hoveredLine.endMs - hoveredLine.startMs) / 1000).toFixed(2)}s) ·{" "}
              <strong>{Math.round(hoveredLine.meanConfidence * 100)}%</strong> ·{" "}
              <span>{hoveredLine.text}</span>
            </>
          ) : (
            "Hover a bar to inspect · Click to jump to line"
          )}
        </span>
      </div>

      <div className={styles.debugGraphCanvas}>
        <div
          className={styles.debugGraphGuide}
          style={{ bottom: "60%" }}
          aria-hidden="true"
        >
          <span>60%</span>
        </div>
        <div
          className={styles.debugGraphGuide}
          style={{ bottom: "30%" }}
          aria-hidden="true"
        >
          <span>30%</span>
        </div>

        {result.lines.map((line, idx) => {
          const prev = idx > 0 ? result.lines[idx - 1] : undefined;
          const issue = hasLineIssue(line, prev);
          const confPct = Math.round(line.meanConfidence * 100);
          const leftPct = (line.startMs / durationMs) * 100;
          const widthPct = Math.max(
            0.45,
            ((line.endMs - line.startMs) / durationMs) * 100,
          );
          const heightPct = Math.max(8, confPct);
          const colorClass =
            confPct >= 60
              ? styles.debugGraphBarHigh
              : confPct >= 30
                ? styles.debugGraphBarMid
                : styles.debugGraphBarLow;
          const isSelected = activeLineIndex === line.lineIndex;
          return (
            <button
              key={line.lineIndex}
              type="button"
              className={`${styles.debugGraphBar} ${colorClass} ${
                isSelected ? styles.debugGraphBarSelected : ""
              } ${issue ? styles.debugGraphBarIssue : ""}`}
              style={{
                left: `${Math.max(0, Math.min(99.4, leftPct))}%`,
                width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                height: `${heightPct}%`,
              }}
              onMouseEnter={() => setHoveredIdx(line.lineIndex)}
              onMouseLeave={() =>
                setHoveredIdx((cur) => (cur === line.lineIndex ? null : cur))
              }
              onClick={() => onSelectLine(line.lineIndex)}
              aria-label={`Line ${line.lineIndex + 1}: ${confPct}% confidence`}
            />
          );
        })}

        {playheadMs != null && playheadMs >= 0 && playheadMs <= durationMs ? (
          <div
            className={styles.debugPlayhead}
            style={{ left: `${(playheadMs / durationMs) * 100}%` }}
            aria-hidden="true"
          />
        ) : null}
      </div>

      <div className={styles.debugGraphAxis}>
        <span>00:00</span>
        <span>{formatLrcTime(Math.round(durationMs * 0.25))}</span>
        <span>{formatLrcTime(Math.round(durationMs * 0.5))}</span>
        <span>{formatLrcTime(Math.round(durationMs * 0.75))}</span>
        <span>{formatLrcTime(durationMs)}</span>
      </div>
    </div>
  );
}

export function SyllableAlignDebugModal({
  open,
  trackId,
  lines,
  isCurrent: _isCurrent,
  onClose,
  onSeek,
  onTogglePlay,
  onApply,
}: SyllableAlignDebugModalProps) {
  const [modelId, setModelId] = useState<AlignModelId>("whisper-small");
  const [syncMode, setSyncMode] = useState<AlignSyncMode>("syllables");
  const [nwRefine, setNwRefine] = useState(true);
  const [vocalFilter, setVocalFilter] = useState(false);
  const vocalSeparation = useLyricsProvider((state) => state.alignVocalSeparation);
  const setVocalSeparation = useLyricsProvider((state) => state.setAlignVocalSeparation);
  const [running, setRunning] = useState(false);
  const [statusText, setStatusText] = useState<string | null>(null);
  const [progressPct, setProgressPct] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<SyllableAlignDebugResult | null>(null);
  const [filter, setFilter] = useState<DebugFilter>("all");
  const [highlightedLine, setHighlightedLine] = useState<number | null>(null);
  const [showTrace, setShowTrace] = useState(true);
  const [playheadMs, setPlayheadMs] = useState<number | null>(null);
  const cardRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const playerTrackId = usePlayer((s) => s.track?.id ?? null);
  const playerStatus = usePlayer((s) => s.status);
  const playerPosition = usePlayer((s) => s.position);

  // Smooth 60fps playhead tracking while the debug modal is open.
  useEffect(() => {
    if (!open || playerTrackId !== trackId) {
      setPlayheadMs(null);
      return;
    }
    const anchorPosMs = playerPosition * 1000;
    const anchorNow = performance.now();
    setPlayheadMs(anchorPosMs);
    if (playerStatus !== "playing") return;

    let raf = 0;
    const tick = () => {
      const elapsed = performance.now() - anchorNow;
      setPlayheadMs(anchorPosMs + elapsed);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [open, trackId, playerTrackId, playerStatus, playerPosition]);

  const summary = useMemo(() => {
    if (!result) return null;
    let good = 0;
    let mid = 0;
    let low = 0;
    let issues = 0;
    result.lines.forEach((line, idx) => {
      const pct = Math.round(line.meanConfidence * 100);
      if (pct >= 60) good += 1;
      else if (pct >= 30) mid += 1;
      else low += 1;
      if (hasLineIssue(line, idx > 0 ? result.lines[idx - 1] : undefined)) {
        issues += 1;
      }
    });
    return { good, mid, low, issues };
  }, [result]);

  const visibleLines = useMemo(() => {
    if (!result) return [];
    return result.lines
      .map((line, idx) => ({
        line,
        issue: hasLineIssue(line, idx > 0 ? result.lines[idx - 1] : undefined),
      }))
      .filter(({ line, issue }) => {
        const pct = Math.round(line.meanConfidence * 100);
        if (filter === "low") return pct < 35;
        if (filter === "good") return pct >= 60;
        if (filter === "issues") return Boolean(issue) || pct < 20;
        return true;
      });
  }, [result, filter]);

  const jumpToLine = (lineIndex: number) => {
    setFilter("all");
    setHighlightedLine(lineIndex);
    requestAnimationFrame(() => {
      const el = cardRefs.current.get(lineIndex);
      el?.scrollIntoView({ behavior: "smooth", block: "center" });
    });
  };

  const cancelAlignment = () => {
    setStatusText("Cancelling…");
    void api.cancelAlignment().catch(() => {});
  };

  useEffect(() => {
    if (!open || !onTogglePlay) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== "Space") return;
      const tag = (event.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      event.preventDefault();
      onTogglePlay();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onTogglePlay]);

  useEffect(() => {
    if (!open || !running) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        cancelAlignment();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, running]);

  // Cancel any in-flight alignment when the user changes model/mode/audio settings or closes the modal.
  const runningRef = useRef(false);
  runningRef.current = running;
  useEffect(() => {
    if (runningRef.current) {
      cancelAlignment();
    }
  }, [modelId, syncMode, nwRefine, vocalFilter, vocalSeparation, open]);

  const runAlignment = async () => {
    if (!trackId || !lines.length || running) return;
    setRunning(true);
    setError(null);
    setProgressPct(null);
    setStatusText("Decoding audio & preparing alignment…");

    let unlisten: (() => void) | null = null;
    try {
      unlisten = await api.onAlignModelProgress((progress) => {
        if (progress.modelId !== modelId) return;
        const pctNum =
          progress.total && progress.total > 0
            ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
            : null;
        const pct = pctNum != null ? ` ${pctNum}%` : "";
        setProgressPct(pctNum);
        if (progress.stage === "downloading") {
          const mb = (progress.downloaded / (1024 * 1024)).toFixed(0);
          setStatusText(`${vocalSeparation ? "Downloading Whisper / HTDemucs models" : "Downloading Whisper model"}…${pct} (${mb} MB)`);
        } else if (progress.stage === "separating") {
          setStatusText(progress.detail ?? "Separating vocals…");
        } else if (progress.stage === "aligning") {
          setStatusText(progress.detail ?? `Aligning…${pct}`);
        } else if (progress.stage === "ready") {
          setStatusText("Model ready — starting alignment…");
        }
      });
    } catch {
      // Ignore outside Tauri
    }

    try {
      const res = await api.autoAlignLyricsSyllablesDebug(trackId, lines, {
        modelId,
        granularity: syncMode === "syllables" ? "syllables" : "words",
        vocalFilter,
        vocalSeparation,
        nwRefine,
      });
      if (syncMode === "lines") {
        setResult({
          ...res,
          alignedLines: res.alignedLines.map((l) => ({
            ...l,
            syllables: undefined,
          })),
        });
      } else {
        setResult(res);
      }
    } catch (err) {
      const msg = String(err);
      if (!msg.includes("Alignment cancelled")) {
        setError(msg);
      }
    } finally {
      unlisten?.();
      setRunning(false);
      setStatusText(null);
      setProgressPct(null);
    }
  };

  if (!open) return null;

  return (
    <Modal
      open={open}
      title="ML Syllable Sync & Acoustic Debug"
      onClose={onClose}
      busy={running}
      className={styles.debugModalPanel}
    >
      <div className={ui.modalTitle}>ML Syllable Sync &amp; Acoustic Debug</div>
      <div className={styles.debugModal}>
        <div className={styles.debugControls}>
          <div className={styles.debugControlGroup}>
            <label className={styles.debugLabel} htmlFor="align-model-select">
              Model
            </label>
            <select
              id="align-model-select"
              className={styles.debugSelect}
              value={modelId}
              onChange={(e) => setModelId(e.target.value as AlignModelId)}
              disabled={running}
            >
              <option value="whisper-small">
                Whisper-Small Cross-Attention DTW (250 MB · Best Music &amp; Multilingual)
              </option>
              <option value="whisper-base">
                Whisper-Base Cross-Attention DTW (78 MB · Fast Music &amp; Multilingual)
              </option>
            </select>
          </div>

          <div className={styles.debugControlGroup}>
            <span className={styles.debugLabel}>Mode</span>
            <div className={styles.speedPills}>
              <button
                type="button"
                className={`${styles.speedPill} ${
                  syncMode === "lines" ? styles.speedPillActive : ""
                }`}
                onClick={() => setSyncMode("lines")}
                disabled={running}
              >
                Lines
              </button>
              <button
                type="button"
                className={`${styles.speedPill} ${
                  syncMode === "words" ? styles.speedPillActive : ""
                }`}
                onClick={() => setSyncMode("words")}
                disabled={running}
              >
                Words
              </button>
              <button
                type="button"
                className={`${styles.speedPill} ${
                  syncMode === "syllables" ? styles.speedPillActive : ""
                }`}
                onClick={() => setSyncMode("syllables")}
                disabled={running}
              >
                Syllables
              </button>
            </div>
          </div>

          <label
            className={styles.debugCheckbox}
            title="Run Stage 2 Needleman–Wunsch global pass to handle long intros, solos, and repeated choruses. Turn off for faster adaptive sequential sync."
          >
            <input
              type="checkbox"
              checked={nwRefine}
              onChange={(e) => setNwRefine(e.target.checked)}
              disabled={running}
            />
            <span>Global refine (Needleman–Wunsch)</span>
          </label>

          <label className={styles.debugCheckbox}>
            <input
              type="checkbox"
              checked={vocalFilter}
              onChange={(e) => {
                setVocalFilter(e.target.checked);
                if (e.target.checked) setVocalSeparation(false);
              }}
              disabled={running}
            />
            <span>Bandpass (120–4200 Hz)</span>
          </label>

          <label
            className={styles.debugCheckbox}
            title="Use the local HTDemucs vocal stem instead of the full mix. Downloads a 316 MB CPU model and a 174 MB GPU model when DirectML (Windows) or CUDA/cuDNN (Linux) is available; falls back to CPU. May use over 1 GB RAM."
          >
            <input
              type="checkbox"
              checked={vocalSeparation}
              onChange={(e) => {
                setVocalSeparation(e.target.checked);
                if (e.target.checked) setVocalFilter(false);
              }}
              disabled={running}
            />
            <span>Separate vocals first (HTDemucs · 316 MB)</span>
          </label>

          <div className={styles.debugControlActions}>
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              onClick={() => void runAlignment()}
              disabled={running || !lines.length}
            >
              <Sparkles size={14} />
              {running ? statusText ?? "Aligning…" : "Run alignment"}
            </button>
            {running ? (
              <button
                type="button"
                className={`${ui.button} ${ui.ghost}`}
                onClick={cancelAlignment}
              >
                Cancel (Esc)
              </button>
            ) : null}
            {result ? (
              <button
                type="button"
                className={`${ui.button} ${ui.ghost}`}
                onClick={() => {
                  onApply(result.alignedLines);
                  onClose();
                }}
              >
                <Check size={14} />
                Apply to editor
              </button>
            ) : null}
          </div>
        </div>

        {running ? (
          <div className={styles.debugProgressWrap} role="progressbar" aria-valuenow={progressPct ?? undefined} aria-valuemin={0} aria-valuemax={100}>
            <div className={styles.debugProgressMeta}>
              <span>{statusText ?? "Aligning…"}</span>
              {progressPct != null ? <strong>{progressPct}%</strong> : null}
            </div>
            <div className={styles.debugProgressTrack}>
              <div
                className={`${styles.debugProgressFill} ${
                  progressPct == null ? styles.debugProgressIndeterminate : ""
                }`}
                style={progressPct != null ? { width: `${progressPct}%` } : undefined}
              />
            </div>
          </div>
        ) : null}

        {error ? <div className={styles.debugError}>{error}</div> : null}

        {result && summary ? (
          <>
            <div className={styles.debugStatsBar}>
              <div className={styles.debugStats}>
                <span>
                  <Cpu size={12} /> {result.modelName}
                </span>
                <span>
                  Avg:{" "}
                  <strong>{Math.round(result.meanConfidence * 100)}%</strong>
                </span>
                <span className={styles.debugStatDotGood}>
                  Good {summary.good}
                </span>
                <span className={styles.debugStatDotMid}>
                  Mid {summary.mid}
                </span>
                <span className={styles.debugStatDotLow}>
                  Low {summary.low}
                </span>
                <span>{(result.elapsedMs / 1000).toFixed(2)}s</span>
              </div>

              <div className={styles.speedPills} role="group" aria-label="Filter aligned lines">
                <button
                  type="button"
                  className={`${styles.speedPill} ${
                    filter === "all" ? styles.speedPillActive : ""
                  }`}
                  onClick={() => setFilter("all")}
                >
                  All ({result.lines.length})
                </button>
                <button
                  type="button"
                  className={`${styles.speedPill} ${
                    filter === "low" ? styles.speedPillActive : ""
                  }`}
                  onClick={() => setFilter("low")}
                >
                  Low &lt;35% ({summary.low})
                </button>
                <button
                  type="button"
                  className={`${styles.speedPill} ${
                    filter === "issues" ? styles.speedPillActive : ""
                  }`}
                  onClick={() => setFilter("issues")}
                >
                  Issues ({summary.issues})
                </button>
                <button
                  type="button"
                  className={`${styles.speedPill} ${
                    filter === "good" ? styles.speedPillActive : ""
                  }`}
                  onClick={() => setFilter("good")}
                >
                  Good ({summary.good})
                </button>
              </div>
            </div>

            <SongQualityGraph
              result={result}
              activeLineIndex={highlightedLine}
              playheadMs={playheadMs}
              onSelectLine={jumpToLine}
            />

            {result.diagnostics ? (
              <div className={styles.debugTracePanel}>
                <button
                  type="button"
                  className={styles.debugTraceToggle}
                  onClick={() => setShowTrace((v) => !v)}
                >
                  <span>
                    <strong>Algorithm trace:</strong> {result.diagnostics.algorithm}
                  </span>
                  <span className={styles.debugTraceTimings}>
                    Encode {(result.diagnostics.encodeMs / 1000).toFixed(1)}s · DP{" "}
                    {(result.diagnostics.dpMs / 1000).toFixed(1)}s · DTW{" "}
                    {(result.diagnostics.dtwMs / 1000).toFixed(1)}s ·{" "}
                    {showTrace ? "Hide" : "Show"} ({result.diagnostics.blocks.length} blocks)
                  </span>
                </button>
                {showTrace ? (
                  <div className={styles.debugTraceBody}>
                    {result.diagnostics.scoreMatrix?.length ? (
                      <div className={styles.debugNwWrap}>
                        <div className={styles.debugNwLabel}>
                          Needleman–Wunsch DP Matrix (rows: blocks, cols: 25s chunks · green = chosen path)
                        </div>
                        <div
                          className={styles.debugNwGrid}
                          style={{
                            gridTemplateColumns: `46px repeat(${result.diagnostics.numChunks}, minmax(16px, 1fr))`,
                          }}
                        >
                          <span className={styles.debugNwCorner} />
                          {Array.from({ length: result.diagnostics.numChunks }, (_, cIdx) => (
                            <span key={cIdx} className={styles.debugNwColHead}>
                              C{cIdx}
                            </span>
                          ))}
                          {result.diagnostics.scoreMatrix.map((row, bIdx) => {
                            const blk = result.diagnostics?.blocks[bIdx];
                            return (
                              <div key={bIdx} className={styles.debugNwRowFrag}>
                                <button
                                  type="button"
                                  className={styles.debugNwRowHead}
                                  onClick={() => blk && jumpToLine(blk.lineStart)}
                                  title={blk ? `B${bIdx}: ${blk.preview}` : `B${bIdx}`}
                                >
                                  B{bIdx}
                                </button>
                                {row.map((val, cIdx) => {
                                  const isPath = blk?.assignedChunk === cIdx;
                                  const pct = val != null ? Math.round(val * 100) : null;
                                  return (
                                    <button
                                      key={cIdx}
                                      type="button"
                                      className={`${styles.debugNwCell} ${
                                        isPath ? styles.debugNwCellPath : ""
                                      }`}
                                      style={{
                                        background:
                                          val == null
                                            ? "rgba(255,255,255,0.02)"
                                            : isPath
                                              ? `rgba(74, 222, 128, ${0.28 + val * 0.65})`
                                              : `rgba(120, 170, 255, ${0.08 + val * 0.65})`,
                                      }}
                                      onClick={() => blk && jumpToLine(blk.lineStart)}
                                      title={`B${bIdx} (L${(blk?.lineStart ?? 0) + 1}–${(blk?.lineEnd ?? 0) + 1}) × C${cIdx} (${formatLrcTime(cIdx * 25_000)}): ${pct != null ? `${pct}%` : "outside band"}${isPath ? " · CHOSEN" : ""}`}
                                    >
                                      {pct != null ? pct : ""}
                                    </button>
                                  );
                                })}
                              </div>
                            );
                          })}
                        </div>
                      </div>
                    ) : null}
                    <div className={styles.debugChunkChips}>
                      {result.diagnostics.chunkLineCounts.map((cnt, cIdx) => (
                        <span
                          key={cIdx}
                          className={`${styles.debugChunkChip} ${
                            cnt === 0 ? styles.debugChunkChipEmpty : ""
                          }`}
                          title={`Chunk #${cIdx} (${formatLrcTime(cIdx * 25_000)}): ${cnt} lines assigned`}
                        >
                          C{cIdx} · {cnt === 0 ? "skip" : `${cnt}L`}
                        </span>
                      ))}
                    </div>
                    <div className={styles.debugTraceList}>
                      {result.diagnostics.blocks.map((b) => (
                        <button
                          key={b.blockIndex}
                          type="button"
                          className={styles.debugTraceRow}
                          onClick={() => jumpToLine(b.lineStart)}
                        >
                          <span className={styles.debugTraceColId}>
                            B{b.blockIndex} (L{b.lineStart + 1}–{b.lineEnd + 1})
                          </span>
                          <span className={styles.debugTraceColChunk}>
                            → C{b.assignedChunk} ({formatLrcTime(b.chunkStartMs)})
                          </span>
                          <span className={styles.debugTraceColScore}>
                            {Math.round(b.score * 100)}%
                            {b.runnerUpChunk != null && b.runnerUpScore != null
                              ? ` (2nd: C${b.runnerUpChunk} ${Math.round(b.runnerUpScore * 100)}%)`
                              : ""}
                          </span>
                          {b.skippedChunksBefore > 0 ? (
                            <span className={styles.debugTraceGapTag}>
                              +{b.skippedChunksBefore} gap
                            </span>
                          ) : null}
                          <span className={styles.debugTraceColText}>{b.preview}</span>
                        </button>
                      ))}
                    </div>
                  </div>
                ) : null}
              </div>
            ) : null}

            <div className={styles.debugList}>
              {visibleLines.map(({ line, issue }) => {
                const span = Math.max(1, line.windowEndMs - line.windowStartMs);
                const confPct = Math.round(line.meanConfidence * 100);
                const durSec = ((line.endMs - line.startMs) / 1000).toFixed(2);
                const showGreedy =
                  line.greedyTranscript &&
                  !line.greedyTranscript.startsWith("(Whisper");
                const isPlayingInWindow =
                  playheadMs != null &&
                  playheadMs >= line.windowStartMs &&
                  playheadMs <= line.windowEndMs;
                const linePlayheadPct = isPlayingInWindow
                  ? ((playheadMs - line.windowStartMs) / span) * 100
                  : null;
                return (
                  <div
                    key={line.lineIndex}
                    ref={(node) => {
                      if (node) cardRefs.current.set(line.lineIndex, node);
                      else cardRefs.current.delete(line.lineIndex);
                    }}
                    className={`${styles.debugLineCard} ${
                      highlightedLine === line.lineIndex || isPlayingInWindow
                        ? styles.debugLineCardActive
                        : ""
                    }`}
                  >
                    <div className={styles.debugLineHead}>
                      <span className={styles.debugLineNum}>
                        #{line.lineIndex + 1}
                      </span>
                      <button
                        type="button"
                        className={styles.debugPlayBtn}
                        onClick={() => onSeek(line.startMs / 1000)}
                        title={`Play from ${formatLrcTime(line.startMs)}`}
                      >
                        <Play size={11} />
                        {formatLrcTime(line.startMs)} → {formatLrcTime(line.endMs)}
                      </button>
                      <span className={styles.debugDurTag}>{durSec}s</span>
                      <span className={styles.debugTargetText}>{line.text}</span>
                      {issue ? (
                        <span className={styles.debugIssueBadge}>
                          <AlertTriangle size={10} /> {issue}
                        </span>
                      ) : null}
                      <span
                        className={`${styles.debugConfBadge} ${
                          confPct >= 60
                            ? styles.debugConfHigh
                            : confPct >= 30
                              ? styles.debugConfMid
                              : styles.debugConfLow
                        }`}
                      >
                        {confPct}%
                      </span>
                    </div>

                    {showGreedy ? (
                      <div className={styles.debugGreedyRow}>
                        <span className={styles.debugGreedyLabel}>Model heard:</span>
                        <code className={styles.debugGreedyText}>
                          {line.greedyTranscript}
                        </code>
                      </div>
                    ) : null}

                    <div className={styles.debugTimeline}>
                      <VocalActivityCanvas line={line} onSeek={onSeek} />
                      {linePlayheadPct != null ? (
                        <div
                          className={styles.debugPlayhead}
                          style={{ left: `${linePlayheadPct}%` }}
                          aria-hidden="true"
                        />
                      ) : null}
                      <div className={styles.debugSylTrack}>
                        {line.syllables.map((syl, sIdx) => {
                          const leftPct =
                            ((syl.startMs - line.windowStartMs) / span) * 100;
                          const widthPct = Math.max(
                            2,
                            ((syl.endMs - syl.startMs) / span) * 100,
                          );
                          const tier = syl.regularized
                            ? styles.debugSylReg
                            : syl.confidence >= 0.6
                              ? styles.debugSylHigh
                              : syl.confidence >= 0.28
                                ? styles.debugSylMid
                                : styles.debugSylLow;
                          return (
                            <button
                              key={`${line.lineIndex}-${sIdx}`}
                              type="button"
                              className={`${styles.debugSylPill} ${tier}`}
                              style={{
                                left: `${Math.max(0, Math.min(98, leftPct))}%`,
                                width: `${Math.min(100 - Math.max(0, leftPct), widthPct)}%`,
                              }}
                              title={`${syl.text.trim()} · ${formatLrcTime(syl.startMs)}→${formatLrcTime(syl.endMs)} · conf ${Math.round(syl.confidence * 100)}%${syl.regularized ? " (regularized fallback)" : ""}`}
                              onClick={() => onSeek(syl.startMs / 1000)}
                            >
                              {syl.text.trim() || "·"}
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          </>
        ) : (
          <div className={styles.debugEmpty}>
            Aligns each timed line independently inside its own audio window so
            fast rap or noisy sections cannot desync later lines. Click{" "}
            <strong>Run alignment</strong> to inspect the model&apos;s raw CTC
            predictions, vocal activity curve, and per-syllable confidence.
          </div>
        )}
      </div>
    </Modal>
  );
}
