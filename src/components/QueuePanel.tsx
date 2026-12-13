import { ListPlus, Pause, Play, Radio, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { DragEvent, RefObject } from "react";

import { isExplicit } from "../lib/format";
import { api } from "../lib/ipc";
import type { Song } from "../lib/types";
import { usePresence } from "../lib/usePresence";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import styles from "../styles/player.module.css";
import ui from "../styles/ui.module.css";
import { Artwork } from "./ui/Artwork";
import { PromptDialog } from "./ui/Dialog";
import { ExplicitBadge } from "./ui/ExplicitBadge";

const QUEUE_ROW_HEIGHT = 52;
const QUEUE_OVERSCAN = 8;
const QUEUE_VIRTUAL_THRESHOLD = 40;

function useQueueVirtualRange(
  listRef: RefObject<HTMLDivElement | null>,
  itemCount: number,
) {
  const [range, setRange] = useState({ start: 0, end: Math.max(0, itemCount - 1) });

  useEffect(() => {
    const el = listRef.current;
    if (!el || itemCount === 0) {
      setRange({ start: 0, end: 0 });
      return;
    }

    const compute = () => {
      const scrollTop = el.scrollTop;
      const clientHeight = el.clientHeight || 600;
      const maxIndex = itemCount - 1;
      const start = Math.max(
        0,
        Math.min(maxIndex, Math.floor(scrollTop / QUEUE_ROW_HEIGHT) - QUEUE_OVERSCAN),
      );
      const end = Math.min(
        maxIndex,
        Math.ceil((scrollTop + clientHeight) / QUEUE_ROW_HEIGHT) + QUEUE_OVERSCAN,
      );
      setRange((current) =>
        current.start === start && current.end === end ? current : { start, end },
      );
    };

    compute();
    el.addEventListener("scroll", compute, { passive: true });
    window.addEventListener("resize", compute);
    return () => {
      el.removeEventListener("scroll", compute);
      window.removeEventListener("resize", compute);
    };
  }, [listRef, itemCount]);

  return range;
}

export function QueuePanel() {
  const open = usePlayer((state) => state.queueOpen);
  const { mounted, closing } = usePresence(open, 180);

  if (!mounted) return null;

  return <QueuePanelContent open={open} closing={closing} />;
}

function QueuePanelContent({
  open,
  closing,
}: {
  open: boolean;
  closing: boolean;
}) {
  const fullscreen = usePlayer((state) => state.nowPlayingOpen);
  const setOpen = usePlayer((state) => state.setQueueOpen);
  const queue = usePlayer((state) => state.queue);
  const currentIndex = usePlayer((state) => state.currentIndex);
  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const playIndex = usePlayer((state) => state.playIndex);
  const removeFromQueue = usePlayer((state) => state.removeFromQueue);
  const moveInQueue = usePlayer((state) => state.moveInQueue);
  const clearQueue = usePlayer((state) => state.clearQueue);
  const radioActive = usePlayer((state) => state.radioActive);
  const radioLoading = usePlayer((state) => state.radioLoading);
  const forYouMode = usePlayer((state) => state.forYouMode);
  const stopRadio = usePlayer((state) => state.stopRadio);
  const toggle = usePlayer((state) => state.toggle);

  const toast = useToast((state) => state.show);
  const listRef = useRef<HTMLDivElement>(null);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [overIndex, setOverIndex] = useState<number | null>(null);
  const [saveOpen, setSaveOpen] = useState(false);
  const [saving, setSaving] = useState(false);

  const enableVirtual = queue.length > QUEUE_VIRTUAL_THRESHOLD;
  const range = useQueueVirtualRange(listRef, enableVirtual ? queue.length : 0);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !saveOpen) setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, saveOpen, setOpen]);

  const playing = status === "playing";

  const handleDrop = (target: number) => {
    if (dragIndex != null && dragIndex !== target) {
      moveInQueue(dragIndex, target);
    }
    setDragIndex(null);
    setOverIndex(null);
  };

  const handleSaveQueue = async (name: string) => {
    setSaving(true);
    try {
      await api.createPlaylist(
        name,
        queue.map((song) => song.id),
      );
      toast(`Saved “${name}”`);
      setSaveOpen(false);
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      setSaving(false);
    }
  };

  useEffect(() => {
    if (dragIndex === null) return;
    const clearDrag = () => {
      setDragIndex(null);
      setOverIndex(null);
    };
    window.addEventListener("dragend", clearDrag);
    return () => window.removeEventListener("dragend", clearDrag);
  }, [dragIndex]);

  const renderItem = (song: Song, index: number) => {
    const active = index === currentIndex;
    return (
      <div
        key={`${song.id}-${index}`}
        className={[
          styles.queueItem,
          active ? styles.queueItemActive : "",
          overIndex === index ? styles.queueItemDragOver : "",
        ]
          .filter(Boolean)
          .join(" ")}
        style={enableVirtual ? { height: QUEUE_ROW_HEIGHT } : undefined}
        draggable
        onDragStart={(event: DragEvent<HTMLDivElement>) => {
          event.dataTransfer.effectAllowed = "move";
          setDragIndex(index);
        }}
        onDragOver={(event: DragEvent<HTMLDivElement>) => {
          event.preventDefault();
          setOverIndex((prev) => (prev === index ? prev : index));
        }}
        onDragLeave={() => setOverIndex(null)}
        onDrop={(event: DragEvent<HTMLDivElement>) => {
          event.preventDefault();
          handleDrop(index);
        }}
        onDragEnd={() => {
          setDragIndex(null);
          setOverIndex(null);
        }}
        onClick={() => playIndex(index)}
        role="button"
        tabIndex={0}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return;
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            event.stopPropagation();
            playIndex(index);
          }
        }}
      >
        <span className={styles.queueIndex}>
          {active && playing ? "▶" : index + 1}
        </span>
        <Artwork
          coverId={song.coverArt}
          size={80}
          rounded="sm"
          className={styles.queueArt}
          style={{ width: 38, height: 38, flexShrink: 0 }}
        />
        <span className={styles.queueMain}>
          <span className={styles.queueTitleRow}>
            <span className={styles.queueItemTitle}>{song.title}</span>
            {isExplicit(song) ? <ExplicitBadge /> : null}
          </span>
          <span className={styles.queueItemArtist}>{song.artist ?? ""}</span>
        </span>
        <button
          type="button"
          className={styles.queueRemove}
          onClick={(event) => {
            event.stopPropagation();
            removeFromQueue(index);
          }}
          aria-label={`Remove ${song.title} from queue`}
        >
          <X size={15} />
        </button>
      </div>
    );
  };

  return (
    <>
    <aside
      className={`${styles.queuePanel} ${
        fullscreen ? styles.queuePanelFullscreen : ""
      } ${closing ? styles.queuePanelClosing : ""}`}
      aria-label="Play queue"
    >
      <div className={styles.queueHead}>
        <div>
          <div className={styles.queueTitle}>Queue</div>
          <div className={styles.queueSub}>
            {queue.length} {queue.length === 1 ? "track" : "tracks"}
            {radioActive
              ? ` · ${
                  forYouMode === "forYou"
                    ? "For You"
                    : forYouMode === "familiar"
                      ? "Familiar"
                      : forYouMode === "discovery"
                        ? "Discovery"
                        : forYouMode === "rediscover"
                          ? "Rediscover"
                          : "Radio"
                }${radioLoading ? " loading" : " on"}`
              : ""}
          </div>
        </div>
        <div style={{ display: "flex", gap: 4 }}>
          {radioActive ? (
            <button
              type="button"
              className={ui.iconBtn}
              onClick={stopRadio}
              aria-label="Stop radio"
              title="Stop radio"
            >
              <Radio size={16} />
            </button>
          ) : null}
          <button
            type="button"
            className={ui.iconBtn}
            onClick={() => setSaveOpen(true)}
            disabled={!queue.length}
            aria-label="Save queue as playlist"
            title="Save queue as playlist"
          >
            <ListPlus size={16} />
          </button>
          <button
            type="button"
            className={ui.iconBtn}
            onClick={() => clearQueue()}
            disabled={!queue.length}
            aria-label="Clear queue"
            title="Clear queue"
          >
            <Trash2 size={16} />
          </button>
          <button
            type="button"
            className={ui.iconBtn}
            onClick={() => setOpen(false)}
            aria-label="Close queue"
          >
            <X size={18} />
          </button>
        </div>
      </div>

      {track ? (
        <div className={styles.queueNowPlaying}>
          <Artwork
            src={track.coverUrl}
            coverId={track.coverArt}
            size={120}
            rounded="sm"
            className={styles.queueNowArt}
          />
          <div className={styles.queueNowMain}>
            <div className={styles.queueTitleRow}>
              <span className={styles.queueItemTitle}>{track.title}</span>
              {isExplicit(track) ? <ExplicitBadge /> : null}
            </div>
            <div className={styles.queueItemArtist}>{track.artist ?? ""}</div>
          </div>
          <button
            type="button"
            className={ui.iconBtn}
            onClick={() => toggle()}
            aria-label={playing ? "Pause" : "Play"}
          >
            {playing ? (
              <Pause size={16} fill="currentColor" strokeWidth={0} />
            ) : (
              <Play size={16} fill="currentColor" strokeWidth={0} />
            )}
          </button>
        </div>
      ) : null}

      <div ref={listRef} className={styles.queueList}>
        {queue.length === 0 ? (
          <div className={styles.queueEmpty}>
            Your queue is empty.
            <br />
            Use “Play next” or “Add to queue” from any track.
          </div>
        ) : enableVirtual ? (
          <div
            style={{
              position: "relative",
              height: queue.length * QUEUE_ROW_HEIGHT,
            }}
          >
            <div
              style={{
                position: "absolute",
                top: range.start * QUEUE_ROW_HEIGHT,
                left: 0,
                right: 0,
              }}
            >
              {queue
                .slice(range.start, range.end + 1)
                .map((song, offset) => renderItem(song, range.start + offset))}
            </div>
          </div>
        ) : (
          queue.map((song, index) => renderItem(song, index))
        )}
      </div>

      <PromptDialog
        open={saveOpen}
        title="Save queue as playlist"
        label="Playlist name"
        placeholder="Tonight's queue"
        confirmLabel="Save"
        busy={saving}
        onConfirm={(name) => void handleSaveQueue(name)}
        onCancel={() => setSaveOpen(false)}
      />
    </aside>
    </>
  );
}
