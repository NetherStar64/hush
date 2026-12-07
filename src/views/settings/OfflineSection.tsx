import { HardDrive, Trash2 } from "lucide-react";

import { OfflineTransfers } from "../../components/ui/OfflineTransfers";
import { formatBytes } from "../../lib/format";
import { useOffline } from "../../store/offline";
import ui from "../../styles/ui.module.css";
import styles from "../../styles/settings.module.css";

export function OfflineSection() {
  const tracks = useOffline((state) => state.tracks);
  const info = useOffline((state) => state.info);
  const downloading = useOffline((state) => state.downloading);
  const loadError = useOffline((state) => state.loadError);
  const clear = useOffline((state) => state.clear);

  const activeDownloads = Object.keys(downloading).length;

  return (
    <div className={styles.stack}>
      <OfflineTransfers />
      {loadError ? <div className={styles.statusError} role="alert">{loadError}</div> : null}
      <div className={styles.rowBetween}>
        <div>
          <div className={styles.rowLabel}>Offline library</div>
          <div className={styles.rowHint}>
            Downloaded tracks are stored locally and played before the server
            stream. They survive restarts and work without a network connection.
          </div>
        </div>
        <HardDrive size={18} className={styles.cardIcon} />
      </div>

      <div className={styles.rowBetween}>
        <div>
          <div className={styles.rowLabel}>Storage used</div>
          <div className={styles.rowHint}>
            {info.count} {info.count === 1 ? "track" : "tracks"}
            {activeDownloads
              ? ` · ${activeDownloads} downloading`
              : ""}
          </div>
        </div>
        <span className={styles.preampValue}>
          {formatBytes(info.bytes) ?? "0 B"}
        </span>
      </div>

      {tracks.length ? (
        <div className={styles.stack}>
          {tracks.slice(0, 6).map((track) => (
            <div key={track.id} className={styles.rowBetween}>
              <div>
                <div className={styles.rowLabel}>{track.title}</div>
                <div className={styles.rowHint}>
                  {[track.artist, track.album].filter(Boolean).join(" · ")}
                </div>
              </div>
              <span className={styles.preampValue}>
                {formatBytes(track.bytes) ?? "0 B"}
              </span>
            </div>
          ))}
          {tracks.length > 6 ? (
            <div className={styles.rowHint}>
              and {tracks.length - 6} more…
            </div>
          ) : null}
        </div>
      ) : (
        <div className={styles.rowHint}>
          No downloads yet. Use a song’s context menu and choose “Download for
          offline”.
        </div>
      )}

      <div className={styles.actions}>
        <button
          type="button"
          className={`${ui.button} ${ui.danger}`}
          onClick={() => void clear()}
          disabled={!tracks.length || activeDownloads > 0}
        >
          <Trash2 size={14} />
          Clear all downloads
        </button>
      </div>
    </div>
  );
}
