import { Download, FlaskConical, Play, Square, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { Switch } from "../../components/ui/Switch";
import type { AlignModelId, AlignSyncMode, EmbedBatchScope } from "../../lib/types";
import { useEmbeddings } from "../../store/embeddings";
import { useLyricsProvider } from "../../store/lyrics";
import { useToast } from "../../store/toast";
import styles from "../../styles/settings.module.css";
import ui from "../../styles/ui.module.css";

const MODELS: { id: AlignModelId; label: string }[] = [
  { id: "whisper-base", label: "Whisper Base · 78 MB" },
  { id: "whisper-small", label: "Whisper Small · 250 MB" },
];

const SYNC_MODES: { id: AlignSyncMode; label: string }[] = [
  { id: "lines", label: "Lines" },
  { id: "words", label: "Words" },
  { id: "syllables", label: "Syllables" },
];

const COLD_START_LIMIT = 60;

const MANUAL_EMBED_SCOPES: { id: EmbedBatchScope; label: string }[] = [
  { id: "played", label: "Played (≥ 1)" },
  { id: "smartSample", label: "Smart sample" },
  { id: "offline", label: "Offline" },
];

export function BetaSection() {
  const mlLyricsEnabled = useLyricsProvider((s) => s.mlLyricsEnabled);
  const setMlLyricsEnabled = useLyricsProvider((s) => s.setMlLyricsEnabled);
  const mlDebugTools = useLyricsProvider((s) => s.mlDebugTools);
  const setMlDebugTools = useLyricsProvider((s) => s.setMlDebugTools);
  const autoAlignUnsynced = useLyricsProvider((s) => s.autoAlignUnsynced);
  const setAutoAlignUnsynced = useLyricsProvider((s) => s.setAutoAlignUnsynced);
  const alignModelId = useLyricsProvider((s) => s.alignModelId);
  const setAlignModelId = useLyricsProvider((s) => s.setAlignModelId);
  const alignSyncMode = useLyricsProvider((s) => s.alignSyncMode);
  const setAlignSyncMode = useLyricsProvider((s) => s.setAlignSyncMode);
  const alignNwRefine = useLyricsProvider((s) => s.alignNwRefine);
  const setAlignNwRefine = useLyricsProvider((s) => s.setAlignNwRefine);
  const stripLyricsTiming = useLyricsProvider((s) => s.stripLyricsTiming);
  const setStripLyricsTiming = useLyricsProvider((s) => s.setStripLyricsTiming);

  const mlEmbeddingsEnabled = useEmbeddings((s) => s.mlEmbeddingsEnabled);
  const setMlEmbeddingsEnabled = useEmbeddings((s) => s.setMlEmbeddingsEnabled);
  const autoEmbedPlaying = useEmbeddings((s) => s.autoEmbedPlaying);
  const setAutoEmbedPlaying = useEmbeddings((s) => s.setAutoEmbedPlaying);
  const embStatus = useEmbeddings((s) => s.status);
  const embDownloading = useEmbeddings((s) => s.downloading);
  const embModelProgress = useEmbeddings((s) => s.modelProgress);
  const embBatchProgress = useEmbeddings((s) => s.batchProgress);
  const refreshEmbStatus = useEmbeddings((s) => s.refreshStatus);
  const downloadEmbModel = useEmbeddings((s) => s.downloadModel);
  const deleteEmbModel = useEmbeddings((s) => s.deleteModel);
  const clearEmbCache = useEmbeddings((s) => s.clearEmbeddings);
  const embedBatchTracks = useEmbeddings((s) => s.embedBatchTracks);
  const cancelBatch = useEmbeddings((s) => s.cancelBatch);
  const subscribeEmbEvents = useEmbeddings((s) => s.subscribeEvents);
  const [startingBatch, setStartingBatch] = useState(false);
  const [embedScope, setEmbedScope] = useState<EmbedBatchScope>("smartSample");
  const [embedLimit, setEmbedLimit] = useState(50);

  useEffect(() => {
    if (!mlEmbeddingsEnabled) return;
    void refreshEmbStatus();
    let unlisten: (() => void) | null = null;
    void subscribeEmbEvents().then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [mlEmbeddingsEnabled, refreshEmbStatus, subscribeEmbEvents]);

  const handleDownloadModel = async () => {
    try {
      await downloadEmbModel();
      useToast.getState().show("Discogs-EffNet model downloaded.");
    } catch (err) {
      useToast
        .getState()
        .show(
          err instanceof Error
            ? err.message
            : "Could not download Discogs-EffNet model.",
        );
    }
  };

  const runBatch = async (scope: EmbedBatchScope, limit: number) => {
    if (startingBatch) return;
    setStartingBatch(true);
    try {
      if (!embStatus?.modelReady) {
        await downloadEmbModel();
      }
      const queued = await embedBatchTracks(
        scope,
        limit,
        scope === "offline",
      );
      if (queued === 0) {
        useToast
          .getState()
          .show("No unembedded tracks matched that selection.");
      } else {
        useToast
          .getState()
          .show(`Embedding ${queued.toLocaleString()} tracks in the background…`);
      }
    } catch (err) {
      useToast
        .getState()
        .show(
          err instanceof Error ? err.message : "Could not start batch embedding.",
        );
    } finally {
      setStartingBatch(false);
    }
  };

  const handleColdStart = () => runBatch("coldStart", COLD_START_LIMIT);

  const handleManualBatch = () => {
    const clamped = Math.max(1, Math.min(5000, Math.round(embedLimit) || 50));
    return runBatch(embedScope, clamped);
  };

  const batchActive =
    Boolean(embBatchProgress?.running) || Boolean(embStatus?.batchRunning);
  const downloadPct =
    embModelProgress?.total && embModelProgress.total > 0
      ? Math.min(
          100,
          Math.round((embModelProgress.downloaded / embModelProgress.total) * 100),
        )
      : null;

  return (
    <div className={styles.stack}>
      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>Lyrics auto-sync</div>
        <div className={styles.rowBetween}>
          <div>
            <div className={styles.rowLabel}>ML lyrics auto-sync (Beta)</div>
          <div className={styles.rowHint}>
            Enable local Whisper ONNX forced alignment for plain lyrics in the
            lyrics menu and editor. Downloads a 78–250 MB model on first use.
          </div>
        </div>
        <Switch
          checked={mlLyricsEnabled}
          onChange={setMlLyricsEnabled}
          label="ML lyrics auto-sync (Beta)"
        />
      </div>

      {mlLyricsEnabled ? (
        <>
          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Auto-sync plain lyrics</div>
              <div className={styles.rowHint}>
                Automatically align unsynced lyrics when the lyrics view is
                visible and in focus, caching results on disk.
              </div>
            </div>
            <Switch
              checked={autoAlignUnsynced}
              onChange={setAutoAlignUnsynced}
              label="Auto-sync plain lyrics"
            />
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Whisper model</div>
              <div className={styles.rowHint}>
                Small is more accurate; Base is faster and uses less disk space.
              </div>
            </div>
            <div className={ui.segmented}>
              {MODELS.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  className={`${ui.segment} ${alignModelId === m.id ? ui.segmentActive : ""}`}
                  onClick={() => setAlignModelId(m.id)}
                >
                  {m.label}
                </button>
              ))}
            </div>
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Sync granularity</div>
              <div className={styles.rowHint}>
                All modes reuse the same cached word alignment on disk.
              </div>
            </div>
            <div className={ui.segmented}>
              {SYNC_MODES.map((mode) => (
                <button
                  key={mode.id}
                  type="button"
                  className={`${ui.segment} ${alignSyncMode === mode.id ? ui.segmentActive : ""}`}
                  onClick={() => setAlignSyncMode(mode.id)}
                >
                  {mode.label}
                </button>
              ))}
            </div>
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Global sync refine</div>
              <div className={styles.rowHint}>
                Run Needleman–Wunsch global chunk refinement for long intros,
                solos, and repeated choruses. Turn off for faster adaptive sync.
              </div>
            </div>
            <Switch
              checked={alignNwRefine}
              onChange={setAlignNwRefine}
              label="Global sync refine"
            />
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>
                Acoustic Debug Studio (Debug)
              </div>
              <div className={styles.rowHint}>
                Show the ML Syllable Sync &amp; Debug studio button inside the
                lyrics editor to inspect confidence timelines and chunk traces.
              </div>
            </div>
            <Switch
              checked={mlDebugTools}
              onChange={setMlDebugTools}
              label="Acoustic Debug Studio (Debug)"
            />
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>
                Strip source lyrics timing (Debug)
              </div>
              <div className={styles.rowHint}>
                Ignore synced timestamps from lyrics providers so tracks fall
                back to plain text for testing local ML auto-sync.
              </div>
            </div>
            <Switch
              checked={stripLyricsTiming}
              onChange={setStripLyricsTiming}
              label="Strip source lyrics timing (Debug)"
            />
          </div>
        </>
      ) : null}
      </section>

      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>For You audio embeddings</div>
        <div className={styles.rowBetween}>
          <div>
            <div className={styles.rowLabel}>
              ML audio embeddings · Discogs-EffNet (Beta)
            </div>
          <div className={styles.rowHint}>
            Compute local sonic embeddings (17.2 MB ONNX model) to blend real
            audio similarity into For You radio. Unembedded tracks stay neutral
            and still mix normally.
          </div>
        </div>
        <Switch
          checked={mlEmbeddingsEnabled}
          onChange={setMlEmbeddingsEnabled}
          label="ML audio embeddings (Beta)"
        />
      </div>

      {mlEmbeddingsEnabled ? (
        <>
          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Cold start (up to {COLD_START_LIMIT} tracks)</div>
              <div className={styles.rowHint}>
                {batchActive && embBatchProgress
                  ? `Embedding ${embBatchProgress.done}/${embBatchProgress.total}${
                      embBatchProgress.currentTitle
                        ? ` · ${embBatchProgress.currentTitle}`
                        : ""
                    } (${embBatchProgress.embedded} new, ${embBatchProgress.failed} failed)`
                  : `Embed your top liked & played tracks plus a diverse smart sample (capped at ${COLD_START_LIMIT} tracks). ${(embStatus?.embeddedCount ?? 0).toLocaleString()} embedded so far.`}
              </div>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              {batchActive ? (
                <button
                  type="button"
                  className={`${ui.button} ${ui.ghost}`}
                  onClick={() => void cancelBatch()}
                >
                  <Square size={13} />
                  Cancel
                </button>
              ) : (
                <button
                  type="button"
                  className={`${ui.button} ${ui.primary}`}
                  disabled={startingBatch || embDownloading}
                  onClick={() => void handleColdStart()}
                >
                  <Play size={13} fill="currentColor" strokeWidth={0} />
                  {startingBatch ? "Starting…" : "Run cold start"}
                </button>
              )}
            </div>
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>
                Auto-embed currently playing track
              </div>
              <div className={styles.rowHint}>
                Quietly analyze each played track once in the background (~150
                ms CPU, cached on disk) so the preference probe can learn from
                both listens and early skips.
              </div>
            </div>
            <Switch
              checked={autoEmbedPlaying}
              onChange={setAutoEmbedPlaying}
              label="Auto-embed currently playing track"
            />
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Discogs-EffNet model</div>
              <div className={styles.rowHint}>
                {embDownloading
                  ? downloadPct != null
                    ? `Downloading model… ${downloadPct}%`
                    : "Downloading model…"
                  : embStatus?.modelReady
                    ? `Ready on disk (${(embStatus.modelSizeBytes / 1024 / 1024).toFixed(1)} MB)`
                    : "Not downloaded yet · 17.2 MB official Essentia ONNX"}
              </div>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              {embStatus?.modelReady ? (
                <button
                  type="button"
                  className={`${ui.button} ${ui.ghost}`}
                  disabled={batchActive}
                  onClick={() => void deleteEmbModel()}
                >
                  <Trash2 size={14} />
                  Delete model
                </button>
              ) : (
                <button
                  type="button"
                  className={`${ui.button} ${ui.primary}`}
                  disabled={embDownloading}
                  onClick={() => void handleDownloadModel()}
                >
                  <Download size={14} />
                  {embDownloading ? "Downloading…" : "Download (17.2 MB)"}
                </button>
              )}
            </div>
          </div>

          <div className={styles.rowBetween}>
            <div>
              <div className={styles.rowLabel}>Manual additional embedding</div>
              <div className={styles.rowHint}>
                Optionally embed more tracks beyond cold start: all played (≥ 1
                listen), N smart-sampled unplayed tracks, or offline downloads.
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <div className={ui.segmented}>
                {MANUAL_EMBED_SCOPES.map((s) => (
                  <button
                    key={s.id}
                    type="button"
                    className={`${ui.segment} ${embedScope === s.id ? ui.segmentActive : ""}`}
                    disabled={batchActive}
                    onClick={() => setEmbedScope(s.id)}
                  >
                    {s.label}
                  </button>
                ))}
              </div>
              {embedScope === "smartSample" ? (
                <input
                  type="number"
                  min={1}
                  max={5000}
                  step={10}
                  value={embedLimit}
                  disabled={batchActive}
                  aria-label="Smart sample track count"
                  title="Number of unplayed tracks to embed"
                  onChange={(e) => {
                    const parsed = Number.parseInt(e.target.value, 10);
                    setEmbedLimit(Number.isFinite(parsed) ? parsed : 50);
                  }}
                  style={{
                    width: 72,
                    height: 34,
                    padding: "0 10px",
                    borderRadius: 8,
                    border: "1px solid var(--glass-border)",
                    background: "var(--glass-bg-subtle)",
                    color: "var(--text)",
                    fontSize: 13,
                    textAlign: "right",
                  }}
                />
              ) : null}
              <button
                type="button"
                className={`${ui.button} ${ui.ghost}`}
                disabled={batchActive || startingBatch || embDownloading}
                onClick={() => void handleManualBatch()}
              >
                <Play size={13} fill="currentColor" strokeWidth={0} />
                Run
              </button>
              {(embStatus?.embeddedCount ?? 0) > 0 && !batchActive ? (
                <button
                  type="button"
                  className={`${ui.button} ${ui.ghost}`}
                  onClick={() => void clearEmbCache()}
                >
                  Clear cache
                </button>
              ) : null}
            </div>
          </div>
        </>
      ) : null}
      </section>
    </div>
  );
}

export function BetaIcon() {
  return <FlaskConical size={18} />;
}
