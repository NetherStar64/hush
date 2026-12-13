import { HardDrive, Play, Shuffle, Trash2 } from "lucide-react";
import { useEffect, useMemo } from "react";

import { TrackList } from "../components/library/TrackList";
import { OfflineTransfers } from "../components/ui/OfflineTransfers";
import { EmptyState } from "../components/ui/EmptyState";
import { Loading } from "../components/ui/States";
import { formatBytes } from "../lib/format";
import { offlineTrackToSong } from "../lib/offline";
import { useOffline } from "../store/offline";
import { usePlayer } from "../store/player";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

export function OfflineView() {
  const tracks = useOffline((state) => state.tracks);
  const info = useOffline((state) => state.info);
  const loading = useOffline((state) => state.loading);
  const loadError = useOffline((state) => state.loadError);
  const hasActiveDownloads = useOffline(
    (state) => Object.keys(state.downloading).length > 0,
  );
  const load = useOffline((state) => state.load);
  const clear = useOffline((state) => state.clear);
  const playSongs = usePlayer((state) => state.playSongs);
  const playShuffled = usePlayer((state) => state.playShuffled);
  const songs = useMemo(() => tracks.map(offlineTrackToSong), [tracks]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className={styles.page}>
      <div className={styles.pageHead}>
        <div>
          <h1 className={styles.pageTitle}>Offline downloads</h1>
          <div className={styles.pageSubtitle}>
            {info.count} {info.count === 1 ? "track" : "tracks"} · {formatBytes(info.bytes) ?? "0 B"} used
          </div>
        </div>
        <div className={styles.headActions}>
          <button
            type="button"
            className={`${ui.button} ${ui.primary}`}
            onClick={() => playSongs(songs)}
            disabled={!songs.length}
          >
            <Play size={15} fill="currentColor" strokeWidth={0} />
            Play all
          </button>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={() => playShuffled(songs)}
            disabled={!songs.length}
          >
            <Shuffle size={15} />
            Shuffle
          </button>
          <button
            type="button"
            className={`${ui.button} ${ui.danger}`}
            onClick={() => void clear()}
            disabled={!tracks.length || hasActiveDownloads}
            aria-label="Clear all offline downloads"
          >
            <Trash2 size={15} />
            Clear all
          </button>
        </div>
      </div>

      <OfflineTransfers />

      {loadError ? (
        <div className={styles.offlineError} role="alert">
          Could not refresh offline downloads: {loadError}
        </div>
      ) : null}

      {loading && !tracks.length ? (
        <Loading label="Loading offline downloads…" />
      ) : tracks.length ? (
        <>
          <div className={styles.pageSubtitle}>
            Right-click a track for playback and individual download actions.
          </div>
          <TrackList songs={songs} showAlbum showArtwork virtualize />
        </>
      ) : (
        <EmptyState
          title="No offline downloads"
          text="Use a track’s context menu to download music for listening without a network connection."
          icon={<HardDrive size={24} />}
        />
      )}
    </div>
  );
}
