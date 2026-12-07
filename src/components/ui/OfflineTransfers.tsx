import { AlertCircle, Download, X } from "lucide-react";

import { useOffline } from "../../store/offline";
import ui from "../../styles/ui.module.css";
import styles from "../../styles/offline-transfers.module.css";

function formatProgress(downloaded: number, total: number): string {
  if (total <= 0) return `${(downloaded / 1_048_576).toFixed(1)} MB downloaded`;
  const percent = Math.min(100, Math.round((downloaded / total) * 100));
  return `${percent}% · ${(downloaded / 1_048_576).toFixed(1)} of ${(total / 1_048_576).toFixed(1)} MB`;
}

export function OfflineTransfers() {
  const downloading = useOffline((state) => state.downloading);
  const failures = useOffline((state) => state.failures);
  const cancel = useOffline((state) => state.cancel);
  const download = useOffline((state) => state.download);
  const active = Object.values(downloading);
  const failed = Object.values(failures);

  if (!active.length && !failed.length) return null;

  return (
    <section className={styles.panel} aria-label="Offline download activity">
      <h2 className={styles.heading}>Download activity</h2>
      {active.map(({ track, downloaded, total }) => (
        <div className={styles.item} key={track.id}>
          <div className={styles.itemHead}>
            <div className={styles.trackName}>{track.title}</div>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost} ${styles.action}`}
              onClick={() => void cancel(track.id)}
              aria-label={`Cancel download of ${track.title}`}
            >
              <X size={14} />
              Cancel
            </button>
          </div>
          <progress
            className={styles.progress}
            value={total > 0 ? Math.min(downloaded, total) : undefined}
            max={total > 0 ? total : undefined}
            aria-label={`Downloading ${track.title}`}
          />
          <div className={styles.detail}>{formatProgress(downloaded, total)}</div>
        </div>
      ))}
      {failed.map(({ track, error }) => (
        <div className={styles.item} key={track.id}>
          <div className={styles.itemHead}>
            <div className={styles.failureTitle}>
              <AlertCircle size={14} aria-hidden="true" />
              <span>{track.title}</span>
            </div>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost} ${styles.action}`}
              onClick={() => void download(track)}
            >
              <Download size={14} />
              Retry
            </button>
          </div>
          <div className={styles.errorText}>{error}</div>
        </div>
      ))}
    </section>
  );
}
