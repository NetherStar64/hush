import { Check, Cpu, Play, Sparkles } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { api } from "../../lib/ipc";
import { formatLrcTime } from "../../lib/lyrics";
import type {
  AlignedLineDebug,
  AlignGranularity,
  AlignModelId,
  LyricLine,
  SyllableAlignDebugResult,
} from "../../lib/types";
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
  onApply: (alignedLines: LyricLine[]) => void;
}

function VocalActivityCanvas({ line }: { line: AlignedLineDebug }) {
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

  return <canvas ref={canvasRef} className={styles.debugWaveCanvas} />;
}

export function SyllableAlignDebugModal({
  open,
  trackId,
  lines,
  isCurrent,
  onClose,
  onSeek,
  onApply,
}: SyllableAlignDebugModalProps) {
  const [modelId, setModelId] = useState<AlignModelId>("wav2vec2-large-lv60");
  const [granularity, setGranularity] = useState<AlignGranularity>("syllables");
  const [vocalSeparation, setVocalSeparation] = useState(true);
  const [vocalFilter, setVocalFilter] = useState(false);
  const [running, setRunning] = useState(false);
  const [statusText, setStatusText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<SyllableAlignDebugResult | null>(null);

  const cancelAlignment = () => {
    setStatusText("Cancelling…");
    void api.cancelAlignment().catch(() => {});
  };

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

  const runAlignment = async () => {
    if (!trackId || !lines.length || running) return;
    setRunning(true);
    setError(null);
    setStatusText("Decoding audio & running CTC inference…");

    let unlisten: (() => void) | null = null;
    try {
      unlisten = await api.onAlignModelProgress((progress) => {
        if (progress.modelId !== modelId) return;
        const pct =
          progress.total && progress.total > 0
            ? ` ${Math.min(100, Math.round((progress.downloaded / progress.total) * 100))}%`
            : "";
        if (progress.stage === "downloading-vocals") {
          const mb = (progress.downloaded / (1024 * 1024)).toFixed(0);
          setStatusText(`Downloading vocal separator…${pct} (${mb} MB)`);
        } else if (progress.stage === "downloading") {
          const mb = (progress.downloaded / (1024 * 1024)).toFixed(0);
          setStatusText(`Downloading model…${pct} (${mb} MB)`);
        } else if (progress.stage === "separating") {
          setStatusText(`Separating vocals…${pct}`);
        } else if (progress.stage === "ready" || progress.stage === "aligning") {
          setStatusText("Aligning syllables…");
        }
      });
    } catch {
      // Ignore outside Tauri
    }

    try {
      const res = await api.autoAlignLyricsSyllablesDebug(trackId, lines, {
        modelId,
        granularity,
        vocalFilter,
        vocalSeparation,
      });
      setResult(res);
    } catch (err) {
      const msg = String(err);
      if (!msg.includes("Alignment cancelled")) {
        setError(msg);
      }
    } finally {
      unlisten?.();
      setRunning(false);
      setStatusText(null);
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
              <option value="whisper-base">
                Whisper-Base Cross-Attention DTW (78 MB · Music &amp; Multilingual)
              </option>
              <option value="wav2vec2-large-lv60">
                Wav2Vec2-Large LV60 (355 MB · Best English)
              </option>
              <option value="wav2vec2-base-fp32">
                Wav2Vec2-Base 960h FP32 (378 MB · Unquantized English)
              </option>
              <option value="wav2vec2-base">
                Wav2Vec2-Base 960h INT8 (95 MB · Fast English)
              </option>
              <option value="mms-300m-fa">
                MMS-300M Forced Aligner (356 MB · Multilingual)
              </option>
            </select>
          </div>

          <div className={styles.debugControlGroup}>
            <span className={styles.debugLabel}>Units</span>
            <div className={styles.speedPills}>
              <button
                type="button"
                className={`${styles.speedPill} ${
                  granularity === "syllables" ? styles.speedPillActive : ""
                }`}
                onClick={() => setGranularity("syllables")}
                disabled={running}
              >
                Syllables
              </button>
              <button
                type="button"
                className={`${styles.speedPill} ${
                  granularity === "words" ? styles.speedPillActive : ""
                }`}
                onClick={() => setGranularity("words")}
                disabled={running}
              >
                Words
              </button>
            </div>
          </div>

          <label className={styles.debugCheckbox}>
            <input
              type="checkbox"
              checked={vocalSeparation}
              onChange={(e) => setVocalSeparation(e.target.checked)}
              disabled={running}
            />
            <span>Isolate vocals (Kim Vocal 2 · 67 MB)</span>
          </label>

          <label className={styles.debugCheckbox}>
            <input
              type="checkbox"
              checked={vocalFilter}
              onChange={(e) => setVocalFilter(e.target.checked)}
              disabled={running}
            />
            <span>Bandpass (120–4200 Hz)</span>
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

        {error ? <div className={styles.debugError}>{error}</div> : null}

        {result ? (
          <>
            <div className={styles.debugStats}>
              <span>
                <Cpu size={12} /> {result.modelName}
              </span>
              <span>{result.lines.length} lines</span>
              <span>
                Avg confidence:{" "}
                <strong>{Math.round(result.meanConfidence * 100)}%</strong>
              </span>
              <span>
                Regularized (fast/noisy):{" "}
                <strong>{result.regularizedCount}</strong>
              </span>
              <span>{(result.elapsedMs / 1000).toFixed(2)}s</span>
            </div>

            <div className={styles.debugList}>
              {result.lines.map((line) => {
                const span = Math.max(1, line.windowEndMs - line.windowStartMs);
                const confPct = Math.round(line.meanConfidence * 100);
                return (
                  <div key={line.lineIndex} className={styles.debugLineCard}>
                    <div className={styles.debugLineHead}>
                      <button
                        type="button"
                        className={styles.debugPlayBtn}
                        onClick={() => {
                          if (isCurrent) onSeek(line.startMs / 1000);
                        }}
                        disabled={!isCurrent}
                        title={
                          isCurrent
                            ? `Seek to ${formatLrcTime(line.startMs)}`
                            : "Play this track to audition lines"
                        }
                      >
                        <Play size={11} />
                        {formatLrcTime(line.startMs)} → {formatLrcTime(line.endMs)}
                      </button>
                      <span className={styles.debugTargetText}>{line.text}</span>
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

                    <div className={styles.debugGreedyRow}>
                      <span className={styles.debugGreedyLabel}>Model heard:</span>
                      <code className={styles.debugGreedyText}>
                        {line.greedyTranscript || "— (blank / instrumental)"}
                      </code>
                    </div>

                    <div className={styles.debugTimeline}>
                      <VocalActivityCanvas line={line} />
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
                              onClick={() => {
                                if (isCurrent) onSeek(syl.startMs / 1000);
                              }}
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
