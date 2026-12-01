import {
  ChevronUp,
  Pause,
  Play,
  SkipBack,
  SkipForward,
  X,
} from "lucide-react";
import { useEffect } from "react";

import { Artwork } from "./components/ui/Artwork";
import { TimelineSeek } from "./components/ui/TimelineSeek";
import { formatTime } from "./lib/format";
import { api, subscribePlayerEvents } from "./lib/ipc";
import { usePlayer } from "./store/player";
import { useSettings } from "./store/settings";
import styles from "./styles/mini.module.css";

/** Compact always-on-top window. Playback stays in the Rust engine. */
export function MiniApp() {
  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const position = usePlayer((state) => state.position);
  const duration = usePlayer((state) => state.duration);
  const toggle = usePlayer((state) => state.toggle);
  const seek = usePlayer((state) => state.seek);

  useEffect(() => {
    void useSettings.getState().load();
    void usePlayer.getState().init();
    return subscribePlayerEvents({
      state: (snapshot) => usePlayer.getState().applySnapshot(snapshot),
      position: (event) =>
        usePlayer.getState().applyPosition(event.position, event.duration),
      track: (next) => usePlayer.getState().onTrack(next),
      error: (message) => usePlayer.getState().onError(message),
      gain: (event) => usePlayer.getState().setGain(event.applied),
    });
  }, []);

  const playing = status === "playing";
  const hasTrack = Boolean(track);
  const total = duration || track?.duration || 0;

  const handleToggle = () => {
    // The main window owns the queue, so let it handle restarting a stopped
    // track. Paused/playing can be toggled directly for instant feedback.
    if (status === "stopped") {
      void api.emitUiCommand("playPause");
    } else {
      toggle();
    }
  };

  return (
    <div className={styles.page}>
      <div className={styles.top} data-tauri-drag-region>
        <div className={styles.art} data-tauri-drag-region>
          <Artwork
            src={track?.coverUrl}
            coverId={track?.coverArt}
            size={96}
            alt={track?.album ?? ""}
            eager
          />
        </div>
        <div className={styles.info} data-tauri-drag-region>
          <div className={styles.title} data-tauri-drag-region title={track?.title}>
            {track?.title ?? "Nothing playing"}
          </div>
          <div className={styles.artist} data-tauri-drag-region>
            {track?.artist ?? "Pick something in hush"}
          </div>
        </div>
        <div className={styles.windowActions}>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={() => void api.showMain()}
            aria-label="Open hush"
            title="Open hush"
          >
            <ChevronUp size={15} />
          </button>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={() => void api.hideMiniPlayer()}
            aria-label="Hide mini player"
            title="Hide mini player"
          >
            <X size={15} />
          </button>
        </div>
      </div>

      <div className={styles.progress}>
        <span className={styles.time}>{formatTime(position)}</span>
        <TimelineSeek
          className={styles.seek}
          value={position}
          max={total}
          height={18}
          disabled={!hasTrack || total <= 0}
          ariaLabel="Seek"
          onCommit={(value) => seek(value)}
        />
        <span className={styles.time}>{formatTime(total)}</span>
      </div>

      <div className={styles.controls}>
        <button
          type="button"
          className={styles.ctrlBtn}
          onClick={() => void api.emitUiCommand("previous")}
          aria-label="Previous track"
          disabled={!hasTrack}
        >
          <SkipBack size={16} fill="currentColor" strokeWidth={0} />
        </button>
        <button
          type="button"
          className={styles.playBtn}
          onClick={handleToggle}
          aria-label={playing ? "Pause" : "Play"}
          disabled={!hasTrack}
        >
          {playing ? (
            <Pause size={16} fill="currentColor" strokeWidth={0} />
          ) : (
            <Play
              size={16}
              fill="currentColor"
              strokeWidth={0}
              style={{ marginLeft: 1 }}
            />
          )}
        </button>
        <button
          type="button"
          className={styles.ctrlBtn}
          onClick={() => void api.emitUiCommand("next")}
          aria-label="Next track"
          disabled={!hasTrack}
        >
          <SkipForward size={16} fill="currentColor" strokeWidth={0} />
        </button>
      </div>
    </div>
  );
}
