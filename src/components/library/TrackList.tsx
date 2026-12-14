import { Download, Heart, MoreHorizontal, Play } from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type MouseEvent,
} from "react";
import { Link } from "react-router-dom";

import { formatTime, isExplicit } from "../../lib/format";
import { useSpectrumDemand, useWindowVisible } from "../../lib/power";
import { getSpectrumBands, SPECTRUM_BANDS } from "../../lib/spectrum";
import type { Song } from "../../lib/types";
import { useContextMenu } from "../../store/contextMenu";
import { useLibrary } from "../../store/library";
import { useOffline } from "../../store/offline";
import { usePlayer } from "../../store/player";
import styles from "../../styles/library.module.css";
import { Artwork } from "../ui/Artwork";
import { ExplicitBadge } from "../ui/ExplicitBadge";
import { StarRating } from "../ui/StarRating";

const BAR_COUNT = SPECTRUM_BANDS;
const MIN_BAR = 0.08;
const DATA_TIMEOUT_MS = 250;
const REDUCED_MOTION =
  typeof window !== "undefined" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function SpectrumBars({ playing }: { playing: boolean }) {
  const windowVisible = useWindowVisible();
  const nowPlayingOpen = usePlayer((state) => state.nowPlayingOpen);
  const active = playing && windowVisible && !nowPlayingOpen && !REDUCED_MOTION;
  useSpectrumDemand(active);

  const barsRef = useRef<(HTMLSpanElement | null)[]>([]);
  const currentRef = useRef<number[]>(new Array(BAR_COUNT).fill(MIN_BAR));
  const rafRef = useRef<number | null>(null);

  useEffect(() => {
    if (!active) {
      if (rafRef.current != null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
      // Reset to a short resting height so the paused state looks like the
      // old equalizer: dimmed and still.
      currentRef.current.fill(MIN_BAR);
      for (let i = 0; i < BAR_COUNT; i += 1) {
        const el = barsRef.current[i];
        if (el) el.style.transform = `scaleY(${MIN_BAR})`;
      }
      return;
    }

    const loop = () => {
      const frame = getSpectrumBands();
      const now = performance.now();
      const live = now - frame.receivedAt < DATA_TIMEOUT_MS;

      for (let i = 0; i < BAR_COUNT; i += 1) {
        let target: number;
        if (live) {
          target = (frame.bands[i] ?? 0);
        } else {
          // Graceful fallback when no real spectrum data is arriving.
          const t = now / 1000;
          target = Math.sin(t * 2.5 + i * 0.9) * 0.25 + 0.35;
        }
        target = Math.max(MIN_BAR, Math.min(1, target));

        const current = currentRef.current[i];
        // Faster attack, slower release for a more musical feel.
        const k = target > current ? 0.45 : 0.18;
        const next = current + (target - current) * k;
        currentRef.current[i] = next;

        const el = barsRef.current[i];
        if (el) el.style.transform = `scaleY(${next.toFixed(3)})`;
      }

      rafRef.current = requestAnimationFrame(loop);
    };

    rafRef.current = requestAnimationFrame(loop);

    return () => {
      if (rafRef.current != null) cancelAnimationFrame(rafRef.current);
    };
  }, [active]);

  if (REDUCED_MOTION) {
    return (
      <div className={`${styles.eq} ${styles.eqPaused}`} aria-hidden="true">
        {Array.from({ length: BAR_COUNT }).map((_, i) => (
          <span key={i} style={{ transform: "scaleY(0.35)" }} />
        ))}
      </div>
    );
  }

  return (
    <div
      className={`${styles.eq} ${playing ? "" : styles.eqPaused}`}
      aria-hidden="true"
    >
      {Array.from({ length: BAR_COUNT }).map((_, i) => (
        <span
          key={i}
          ref={(el) => {
            barsRef.current[i] = el;
          }}
          style={{ transform: `scaleY(${MIN_BAR})` }}
        />
      ))}
    </div>
  );
}

interface TrackRowProps {
  song: Song;
  index: number;
  itemIndex: number;
  showArtwork: boolean;
  showAlbum: boolean;
  columns: string;
  draggable: boolean;
  dragOver: boolean;
  animate: boolean;
  /** Visually call out this row (e.g. when linked to from the player bar). */
  marked: boolean;
  onPlay: (itemIndex: number) => void;
  onMore: (song: Song, x: number, y: number, itemIndex: number) => void;
  onDragStart: (itemIndex: number) => void;
  onDragOver: (itemIndex: number, event: DragEvent) => void;
  onDrop: (itemIndex: number) => void;
  onDragEnd: () => void;
}

const TrackRow = memo(function TrackRow({
  song,
  index,
  itemIndex,
  showArtwork,
  showAlbum,
  columns,
  draggable,
  dragOver,
  animate,
  marked,
  onPlay,
  onMore,
  onDragStart,
  onDragOver,
  onDrop,
  onDragEnd,
}: TrackRowProps) {
  const active = usePlayer((state) => state.track?.id === song.id);
  const playing = usePlayer(
    (state) => state.track?.id === song.id && state.status === "playing",
  );
  const starred = useLibrary((state) =>
    state.isStarred("song", song.id, song.starred),
  );
  const toggleStar = useLibrary((state) => state.toggleStar);
  const rating = useLibrary((state) =>
    state.getRating("song", song.id, song.userRating),
  );
  const setRating = useLibrary((state) => state.setRating);
  const offline = useOffline((state) => state.offlineIds.has(song.id));

  return (
    <div
      className={`${styles.row} ${columns} ${active ? styles.rowActive : ""} ${
        marked ? styles.rowMarked : ""
      } ${dragOver ? styles.rowDragOver : ""} ${
        animate ? styles.rowAnimated : ""
      }`}
      style={
        animate ? { animationDelay: `${Math.min(index * 18, 360)}ms` } : undefined
      }
      data-song-id={song.id}
      draggable={draggable}
      onDragStart={() => onDragStart(itemIndex)}
      onDragOver={(event) => onDragOver(itemIndex, event)}
      onDrop={(event) => {
        event.preventDefault();
        onDrop(itemIndex);
      }}
      onDragEnd={onDragEnd}
      onDoubleClick={() => onPlay(itemIndex)}
      onContextMenu={(event: MouseEvent) => {
        event.preventDefault();
        onMore(song, event.clientX, event.clientY, itemIndex);
      }}
    >
      <button
        type="button"
        className={styles.index}
        onClick={() => onPlay(itemIndex)}
        aria-label={`Play ${song.title}`}
        title="Play"
      >
        {playing ? (
          <SpectrumBars playing />
        ) : (
          <>
            <span className={styles.indexNumber}>{index}</span>
            <Play
              size={13}
              className={styles.indexPlay}
              fill="currentColor"
              strokeWidth={0}
            />
          </>
        )}
      </button>

      {showArtwork ? (
        <Artwork
          coverId={song.coverArt}
          size={80}
          rounded="sm"
          className={styles.rowArt}
          style={{ width: 42, height: 42, flexShrink: 0 }}
        />
      ) : null}

      <div className={styles.main}>
        <div className={styles.titleRow}>
          {song.albumId ? (
            <Link
              to={{
                pathname: `/albums/${song.albumId}`,
                search: `?track=${song.id}`,
              }}
              className={`${styles.title} ${styles.titleLink}`}
              title={song.title}
              draggable={false}
            >
              {song.title || "Unknown title"}
            </Link>
          ) : (
            <span className={styles.title} title={song.title}>
              {song.title || "Unknown title"}
            </span>
          )}
          {isExplicit(song) ? <ExplicitBadge /> : null}
          {offline ? (
            <Download
              size={13}
              className={styles.offlineBadge}
              aria-label="Downloaded for offline"
            />
          ) : null}
        </div>
        {song.artist ? (
          <div className={styles.sub} title={song.artist}>
            {song.artistId ? (
              <Link
                to={`/artists/${song.artistId}`}
                className={styles.subLink}
                draggable={false}
              >
                {song.artist}
              </Link>
            ) : (
              song.artist
            )}
          </div>
        ) : null}
      </div>

      {showAlbum ? (
        <div className={styles.albumCell} title={song.album ?? ""}>
          {song.album && song.albumId ? (
            <Link
              to={`/albums/${song.albumId}`}
              className={styles.albumLink}
              draggable={false}
            >
              {song.album}
            </Link>
          ) : (
            (song.album ?? "—")
          )}
        </div>
      ) : null}

      <button
        type="button"
        className={`${styles.like} ${starred ? styles.likeActive : ""}`}
        onClick={(event) => {
          event.stopPropagation();
          toggleStar("song", song.id, starred);
        }}
        aria-label={starred ? "Remove from favorites" : "Add to favorites"}
        aria-pressed={starred}
        title={starred ? "Remove from favorites" : "Add to favorites"}
      >
        <Heart size={15} fill={starred ? "currentColor" : "none"} />
      </button>

      <div
        className={`${styles.rating} ${rating > 0 ? styles.ratingActive : ""}`}
        onDoubleClick={(event) => event.stopPropagation()}
      >
        <StarRating
          value={rating}
          onChange={(next) => setRating("song", song.id, next, rating)}
          label="Song"
          size={14}
        />
      </div>

      <div className={styles.duration}>{formatTime(song.duration)}</div>

      <button
        type="button"
        className={styles.more}
        aria-label="More options"
        onClick={(event) => {
          event.stopPropagation();
          const rect = event.currentTarget.getBoundingClientRect();
          onMore(song, rect.left, rect.bottom + 4, itemIndex);
        }}
      >
        <MoreHorizontal size={16} />
      </button>
    </div>
  );
});

const VIRTUAL_ROW_HEIGHT = 58;
const VIRTUAL_OVERSCAN = 8;

function useVirtualRange(itemCount: number) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState({ start: 0, end: itemCount - 1 });

  useEffect(() => {
    const main = document.querySelector("[data-main]");
    if (!main) return;

    const compute = () => {
      const body = bodyRef.current;
      if (!body) return;
      const mainEl = main as HTMLElement;
      const scrollTop = mainEl.scrollTop;
      const bodyTop = body.offsetTop;
      const visibleTop = scrollTop - bodyTop;
      const visibleHeight = mainEl.clientHeight;
      const start = Math.max(
        0,
        Math.floor(visibleTop / VIRTUAL_ROW_HEIGHT) - VIRTUAL_OVERSCAN,
      );
      const end = Math.min(
        itemCount - 1,
        Math.ceil((visibleTop + visibleHeight) / VIRTUAL_ROW_HEIGHT) +
          VIRTUAL_OVERSCAN,
      );
      setRange((current) =>
        current.start === start && current.end === end
          ? current
          : { start, end },
      );
    };

    compute();
    main.addEventListener("scroll", compute, { passive: true });
    window.addEventListener("resize", compute);
    return () => {
      main.removeEventListener("scroll", compute);
      window.removeEventListener("resize", compute);
    };
  }, [itemCount]);

  return { bodyRef, range };
}

interface TrackListProps {
  songs: Song[];
  showArtwork?: boolean;
  showAlbum?: boolean;
  showHeader?: boolean;
  startNumber?: number;
  className?: string;
  /** Animate rows in with a top-to-bottom stagger. */
  animate?: boolean;
  /** Render only the visible slice of a long list. */
  virtualize?: boolean;
  /** Highlight the row with this song id without playing it. */
  highlightId?: string | null;
  /** When provided, rows become draggable and reorderable. */
  onMove?: (from: number, to: number) => void;
  /** Override the context-menu handler (defaults to the global song menu). */
  onMore?: (song: Song, x: number, y: number, index: number) => void;
  /** Override what happens when a row is played (defaults to playing the list). */
  onPlay?: (index: number) => void;
}

export function TrackList({
  songs,
  showArtwork = true,
  showAlbum = true,
  showHeader = true,
  startNumber = 1,
  className = "",
  animate = false,
  virtualize = false,
  highlightId = null,
  onMove,
  onMore,
  onPlay,
}: TrackListProps) {
  const playSongs = usePlayer((state) => state.playSongs);
  const openMenu = useContextMenu((state) => state.open);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [overIndex, setOverIndex] = useState<number | null>(null);

  const songsRef = useRef(songs);
  songsRef.current = songs;
  const onPlayRef = useRef(onPlay);
  onPlayRef.current = onPlay;
  const onMoreRef = useRef(onMore);
  onMoreRef.current = onMore;
  const onMoveRef = useRef(onMove);
  onMoveRef.current = onMove;
  const dragIndexRef = useRef(dragIndex);
  dragIndexRef.current = dragIndex;

  const handlePlay = useCallback(
    (index: number) => {
      if (onPlayRef.current) onPlayRef.current(index);
      else playSongs(songsRef.current, index);
    },
    [playSongs],
  );

  const handleMore = useCallback(
    (song: Song, x: number, y: number, index: number) => {
      if (onMoreRef.current) onMoreRef.current(song, x, y, index);
      else openMenu(song, x, y);
    },
    [openMenu],
  );

  const handleDragStart = useCallback((index: number) => {
    setDragIndex(index);
  }, []);

  const handleDragOver = useCallback((index: number, event: DragEvent) => {
    if (!onMoveRef.current) return;
    event.preventDefault();
    setOverIndex((prev) => (prev === index ? prev : index));
  }, []);

  const handleDrop = useCallback((target: number) => {
    const from = dragIndexRef.current;
    if (from != null && from !== target) {
      onMoveRef.current?.(from, target);
    }
    setDragIndex(null);
    setOverIndex(null);
  }, []);

  const handleDragEnd = useCallback(() => {
    setDragIndex(null);
    setOverIndex(null);
  }, []);

  useEffect(() => {
    if (dragIndex === null) return;
    const clearDrag = () => {
      setDragIndex(null);
      setOverIndex(null);
    };
    window.addEventListener("dragend", clearDrag);
    return () => window.removeEventListener("dragend", clearDrag);
  }, [dragIndex]);

  const columns =
    !showArtwork && !showAlbum
      ? styles.columnsMinimal
      : !showArtwork
        ? styles.columnsNoArt
        : !showAlbum
          ? styles.columnsNoAlbum
          : styles.columnsFull;

  const enableVirtual = virtualize && songs.length > 40;
  const { bodyRef, range } = useVirtualRange(
    enableVirtual ? songs.length : 0,
  );

  const renderRow = (song: Song, index: number) => {
    const absoluteIndex = startNumber + index;
    return (
      <TrackRow
        key={`${song.id}-${index}`}
        song={song}
        index={absoluteIndex}
        itemIndex={index}
        showArtwork={showArtwork}
        showAlbum={showAlbum}
        columns={columns}
        draggable={Boolean(onMove)}
        dragOver={overIndex === index && dragIndex !== index}
        animate={animate}
        marked={highlightId != null && song.id === highlightId}
        onPlay={handlePlay}
        onMore={handleMore}
        onDragStart={handleDragStart}
        onDragOver={handleDragOver}
        onDrop={handleDrop}
        onDragEnd={handleDragEnd}
      />
    );
  };

  const header = showHeader ? (
    <div className={`${styles.trackHeader} ${columns}`}>
      <div className={styles.colIndex}>#</div>
      {showArtwork ? <div /> : null}
      <div>Title</div>
      {showAlbum ? <div>Album</div> : null}
      <div />
      <div className={styles.colRating}>Rating</div>
      <div className={styles.colDuration}>Time</div>
      <div />
    </div>
  ) : null;

  return (
    <div className={`${styles.trackList} ${className}`}>
      {header}
      {enableVirtual ? (
        <div
          ref={bodyRef}
          className={styles.virtualBody}
          style={{ height: songs.length * VIRTUAL_ROW_HEIGHT }}
        >
          <div
            className={styles.virtualInner}
            style={{ top: range.start * VIRTUAL_ROW_HEIGHT }}
          >
            {songs.slice(range.start, range.end + 1).map((song, offset) =>
              renderRow(song, range.start + offset),
            )}
          </div>
        </div>
      ) : (
        songs.map((song, index) => renderRow(song, index))
      )}
    </div>
  );
}
