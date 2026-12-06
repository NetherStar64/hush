import { FlaskConical } from "lucide-react";

import { Switch } from "../../components/ui/Switch";
import type { AlignModelId, AlignSyncMode } from "../../lib/types";
import { useLyricsProvider } from "../../store/lyrics";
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

  return (
    <div className={styles.stack}>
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
    </div>
  );
}

export function BetaIcon() {
  return <FlaskConical size={18} />;
}
