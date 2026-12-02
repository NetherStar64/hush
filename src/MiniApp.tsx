import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  MessageSquare,
  Ellipsis,
  Home,
  ListMusic,
  Maximize2,
  Minus,
  Pause,
  Pin,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  Volume1,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { WheelEvent } from "react";

import { Artwork } from "./components/ui/Artwork";
import { ExplicitBadge } from "./components/ui/ExplicitBadge";
import { TimelineSeek } from "./components/ui/TimelineSeek";
import { formatTime, isExplicit } from "./lib/format";
import { api, subscribePlayerEvents } from "./lib/ipc";
import type { RepeatMode } from "./lib/types";
import { usePlayer } from "./store/player";
import { useSettings } from "./store/settings";
import styles from "./styles/mini.module.css";

const REPEAT_ORDER: RepeatMode[] = ["off", "all", "one"];

function currentWindow() {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

/** Compact always-on-top window. Playback stays in the Rust engine. */
export function MiniApp() {
  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const position = usePlayer((state) => state.position);
  const duration = usePlayer((state) => state.duration);
  const volume = usePlayer((state) => state.volume);
  const muted = usePlayer((state) => state.muted);
  const toggle = usePlayer((state) => state.toggle);
  const seek = usePlayer((state) => state.seek);
  const setVolume = usePlayer((state) => state.setVolume);
  const toggleMute = usePlayer((state) => state.toggleMute);

  const [shuffle, setShuffle] = useState(false);
  const [repeat, setRepeat] = useState<RepeatMode>("off");
  const [pinned, setPinned] = useState(true);
  const [menuOpen, setMenuOpen] = useState(false);
  const [preview, setPreview] = useState<number | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void useSettings.getState().load();
    void usePlayer.getState().init();

    // The main window owns the queue, but the saved session carries the
    // shuffle/repeat modes so the mini player can show the right state.
    void api
      .getPlayerSession()
      .then((saved) => {
        if (!saved) return;
        setShuffle(Boolean(saved.shuffle));
        setRepeat(saved.repeat ?? "off");
      })
      .catch(() => {});

    return subscribePlayerEvents({
      state: (snapshot) => usePlayer.getState().applySnapshot(snapshot),
      position: (event) =>
        usePlayer.getState().applyPosition(event.position, event.duration),
      track: (next) => usePlayer.getState().onTrack(next),
      error: (message) => usePlayer.getState().onError(message),
      gain: (event) => usePlayer.getState().setGain(event.applied),
      command: (command) => {
        if (command.action === "shuffleState") {
          setShuffle(command.value === "true");
        } else if (
          command.action === "repeatState" &&
          (command.value === "off" ||
            command.value === "all" ||
            command.value === "one")
        ) {
          setRepeat(command.value);
        }
      },
    });
  }, []);

  useEffect(() => {
    const appWindow = currentWindow();
    if (!appWindow) return;
    void appWindow
      .isAlwaysOnTop()
      .then(setPinned)
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [menuOpen]);

  useEffect(() => {
    setPreview(null);
  }, [track?.id]);

  const playing = status === "playing";
  const hasTrack = Boolean(track);
  const total = duration || track?.duration || 0;
  const shownPosition = preview ?? position;
  const remaining = Math.max(0, total - shownPosition);

  const handleToggle = () => {
    // The main window owns the queue, so let it handle restarting a stopped
    // track. Paused/playing can be toggled directly for instant feedback.
    if (status === "stopped") {
      void api.emitUiCommand("playPause");
    } else {
      toggle();
    }
  };

  const openMain = () => {
    void api.showMain();
  };

  const openFullscreen = () => {
    void api.showMain();
    void api.emitUiCommand("openNowPlaying");
  };

  const openQueue = () => {
    void api.showMain();
    void api.emitUiCommand("openQueue");
  };

  const openLyrics = () => {
    void api.showMain();
    void api.emitUiCommand("openLyrics");
  };

  const togglePin = () => {
    const next = !pinned;
    setPinned(next);
    void currentWindow()?.setAlwaysOnTop(next).catch(() => {});
  };

  const minimize = () => {
    void currentWindow()?.minimize().catch(() => {});
  };

  const toggleShuffle = () => {
    const next = !shuffle;
    setShuffle(next);
    void api.emitUiCommand("setShuffle", String(next));
  };

  const cycleRepeat = () => {
    const next =
      REPEAT_ORDER[(REPEAT_ORDER.indexOf(repeat) + 1) % REPEAT_ORDER.length];
    setRepeat(next);
    void api.emitUiCommand("setRepeat", next);
  };

  const handleVolumeWheel = (event: WheelEvent<HTMLButtonElement>) => {
    if (event.deltaY === 0) return;
    const step = event.deltaY < 0 ? 0.05 : -0.05;
    setVolume(Math.round((volume + step) * 100) / 100);
  };

  const volumeIcon =
    muted || volume === 0 ? (
      <VolumeX size={16} />
    ) : volume < 0.5 ? (
      <Volume1 size={16} />
    ) : (
      <Volume2 size={16} />
    );

  return (
    <div className={styles.page}>
      <div className={styles.backdrop} aria-hidden="true">
        {hasTrack ? (
          <div className={styles.backdropArtWrap}>
            <Artwork
              src={track?.coverUrl}
              coverId={track?.coverArt}
              size={600}
              alt=""
              eager
              className={styles.backdropArt}
              style={{ width: "100%", height: "100%", objectFit: "cover" }}
            />
          </div>
        ) : null}
        <div className={styles.backdropScrim} />
      </div>

      <div className={styles.chrome} data-tauri-drag-region>
        <div className={styles.chromeDrag} data-tauri-drag-region />
        <div className={styles.chromeActions}>
          <button
            type="button"
            className={`${styles.chromeBtn} ${pinned ? styles.chromeBtnActive : ""}`}
            onClick={togglePin}
            aria-label={pinned ? "Unpin mini player" : "Pin mini player on top"}
            aria-pressed={pinned}
            title={pinned ? "Always on top" : "Keep on top"}
          >
            <Pin size={14} fill={pinned ? "currentColor" : "none"} />
          </button>
          <button
            type="button"
            className={styles.chromeBtn}
            onClick={minimize}
            aria-label="Minimize mini player"
            title="Minimize"
          >
            <Minus size={15} />
          </button>
          <button
            type="button"
            className={styles.chromeBtn}
            onClick={() => void api.hideMiniPlayer()}
            aria-label="Hide mini player"
            title="Hide mini player"
          >
            <X size={15} />
          </button>
        </div>
      </div>

      <div className={styles.dragArea} data-tauri-drag-region />

      <div className={styles.card}>
        <div className={styles.header} data-tauri-drag-region>
          <div className={styles.titleRow} data-tauri-drag-region>
            <span
              className={styles.title}
              data-tauri-drag-region
              title={track?.title}
            >
              {track?.title ?? "Nothing playing"}
            </span>
            {isExplicit(track) ? (
              <ExplicitBadge className={styles.explicit} />
            ) : null}
            <button
              type="button"
              className={styles.expandBtn}
              onClick={openFullscreen}
              aria-label="Open fullscreen player"
              title="Fullscreen"
            >
              <Maximize2 size={15} />
            </button>
          </div>
          <div
            className={styles.artist}
            data-tauri-drag-region
            title={track?.artist}
          >
            {track?.artist ?? "Pick something in hush"}
          </div>
        </div>

        <div className={styles.progress}>
          <span className={styles.time}>{formatTime(shownPosition)}</span>
          <TimelineSeek
            className={styles.seek}
            value={shownPosition}
            max={total}
            height={14}
            disabled={!hasTrack || total <= 0}
            ariaLabel="Seek"
            onPreview={(value) => setPreview(value)}
            onCommit={(value) => {
              setPreview(null);
              seek(value);
            }}
          />
          <span className={`${styles.time} ${styles.timeRemaining}`}>
            -{formatTime(remaining)}
          </span>
        </div>

        <div className={styles.controls}>
          <button
            type="button"
            className={styles.ctrlBtn}
            onClick={() => toggleMute()}
            onWheel={handleVolumeWheel}
            aria-label={muted ? "Unmute" : "Mute"}
            title={`${Math.round(volume * 100)}% — ${muted ? "unmute" : "mute"}`}
          >
            {volumeIcon}
          </button>

          <div className={styles.menuAnchor} ref={menuRef}>
            <button
              type="button"
              className={styles.ctrlBtn}
              onClick={() => setMenuOpen((open) => !open)}
              aria-label="More options"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              title="More options"
            >
              <Ellipsis size={16} />
            </button>
            {menuOpen ? (
              <div className={styles.menu} role="menu">
                <button
                  type="button"
                  className={styles.menuItem}
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    openMain();
                  }}
                >
                  <Home size={14} />
                  <span>Open hush</span>
                </button>
                <button
                  type="button"
                  className={styles.menuItem}
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    openFullscreen();
                  }}
                >
                  <Maximize2 size={14} />
                  <span>Fullscreen</span>
                </button>
                <button
                  type="button"
                  className={styles.menuItem}
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    openQueue();
                  }}
                >
                  <ListMusic size={14} />
                  <span>Queue</span>
                </button>
                <button
                  type="button"
                  className={styles.menuItem}
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    openLyrics();
                  }}
                >
                  <MessageSquare size={14} />
                  <span>Lyrics</span>
                </button>
              </div>
            ) : null}
          </div>

          <button
            type="button"
            className={`${styles.ctrlBtn} ${shuffle ? styles.ctrlActive : ""}`}
            onClick={toggleShuffle}
            aria-label="Shuffle"
            aria-pressed={shuffle}
            title="Shuffle"
          >
            <Shuffle size={16} />
          </button>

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
              <Pause size={15} fill="currentColor" strokeWidth={0} />
            ) : (
              <Play
                size={15}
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

          <button
            type="button"
            className={`${styles.ctrlBtn} ${repeat !== "off" ? styles.ctrlActive : ""}`}
            onClick={cycleRepeat}
            aria-label={
              repeat === "one"
                ? "Repeat one"
                : repeat === "all"
                  ? "Repeat all"
                  : "Repeat off"
            }
            aria-pressed={repeat !== "off"}
            title={
              repeat === "one"
                ? "Repeat one"
                : repeat === "all"
                  ? "Repeat all"
                  : "Repeat off"
            }
          >
            {repeat === "one" ? (
              <Repeat1 size={16} />
            ) : (
              <Repeat size={16} />
            )}
          </button>

          <button
            type="button"
            className={styles.ctrlBtn}
            onClick={openLyrics}
            aria-label="Open lyrics"
            title="Lyrics"
          >
            <MessageSquare size={16} />
          </button>

          <button
            type="button"
            className={styles.ctrlBtn}
            onClick={openQueue}
            aria-label="Open queue"
            title="Queue"
          >
            <ListMusic size={16} />
          </button>
        </div>
      </div>
    </div>
  );
}
