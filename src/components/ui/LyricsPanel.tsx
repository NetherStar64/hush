import { useEffect, useMemo, useRef, useState } from "react";

import { api } from "../../lib/ipc";
import {
  cachedLyrics,
  LYRICS_CHANGED_EVENT,
  lyricsMeta,
  rememberLyrics,
} from "../../lib/lyrics";
import type { LyricLine, Lyrics } from "../../lib/types";
import { useLyricsProvider } from "../../store/lyrics";
import { usePlayer } from "../../store/player";
import styles from "../../styles/player.module.css";

function lineIndexAt(lines: LyricLine[], ms: number): number {
  let low = 0;
  let high = lines.length - 1;
  let found = -1;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lines[mid].startMs <= ms) {
      found = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return found;
}

function normalizeLines(
  lyrics: Lyrics | null,
  duration: number,
): LyricLine[] {
  if (!lyrics?.synced?.length) return [];
  const lines = [...lyrics.synced].sort((a, b) => a.startMs - b.startMs);
  const max = lines.reduce((value, line) => Math.max(value, line.startMs), 0);
  const durationMs = duration * 1000;
  // Some servers report line starts in 10 ms ticks instead of milliseconds.
  // If the whole lyric sheet fits into a small fraction of the track, rescale.
  if (durationMs > 0 && max > 0 && max * 20 < durationMs) {
    return lines.map((line) => ({ ...line, startMs: line.startMs * 100 }));
  }
  return lines;
}

interface LyricsPanelProps {
  trackId: string;
  className?: string;
}

/** Ambient synced lyrics for the current track. */
export function LyricsPanel({ trackId, className = "" }: LyricsPanelProps) {
  const duration = usePlayer((state) => state.duration);
  const track = usePlayer((state) => state.track);
  const seek = usePlayer((state) => state.seek);
  const provider = useLyricsProvider((state) => state.provider);

  const trackTitle = track?.id === trackId ? track.title : undefined;
  const trackArtist = track?.id === trackId ? track.artist : undefined;
  const trackAlbum = track?.id === trackId ? track.album : undefined;
  const trackDuration = track?.id === trackId ? track.duration : undefined;

  const meta = useMemo(() => {
    if (trackTitle === undefined) return undefined;
    return lyricsMeta({
      title: trackTitle,
      artist: trackArtist ?? "",
      album: trackAlbum ?? "",
      duration: trackDuration,
    });
  }, [trackTitle, trackArtist, trackAlbum, trackDuration]);

  const [reloadKey, setReloadKey] = useState(0);
  const [lyrics, setLyrics] = useState<Lyrics | null>(
    () => cachedLyrics(trackId, provider) ?? null,
  );
  const [loading, setLoading] = useState(!cachedLyrics(trackId, provider));
  const [error, setError] = useState<string | null>(null);

  const scrollerRef = useRef<HTMLDivElement>(null);
  const activeRef = useRef<HTMLButtonElement>(null);

  // Refresh whenever the editor saves or removes local lyrics.
  useEffect(() => {
    const onChange = (event: Event) => {
      const detail = (event as CustomEvent<string | undefined>).detail;
      if (!detail || detail === trackId) setReloadKey((value) => value + 1);
    };
    window.addEventListener(LYRICS_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(LYRICS_CHANGED_EVENT, onChange);
  }, [trackId]);

  useEffect(() => {
    let cancelled = false;
    const cached = cachedLyrics(trackId, provider);
    if (cached) {
      setLyrics(cached);
      setLoading(false);
      setError(null);
      return;
    }

    setLyrics(null);
    setLoading(true);
    setError(null);

    api
      .getLyrics(trackId, meta, provider)
      .then((value) => {
        if (cancelled) return;
        rememberLyrics(trackId, value, provider);
        setLyrics(value);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [trackId, reloadKey, meta, provider]);

  const lines = useMemo(
    () => normalizeLines(lyrics, duration),
    [lyrics, duration],
  );

  // Selector-based so position ticks (several per second) only re-render the
  // panel when the active line actually changes, not on every tick.
  const activeIndex = usePlayer((state) =>
    lines.length ? lineIndexAt(lines, state.position * 1000) : -1,
  );

  useEffect(() => {
    const scroller = scrollerRef.current;
    const active = activeRef.current;
    if (!scroller || !active || activeIndex < 0) return;
    const target = active.offsetTop - scroller.clientHeight * 0.38;
    scroller.scrollTo({ top: Math.max(0, target), behavior: "smooth" });
  }, [activeIndex]);

  let body;
  if (loading) {
    body = <div className={styles.lyricsEmpty}>Loading lyrics…</div>;
  } else if (error) {
    body = <div className={styles.lyricsEmpty}>{error}</div>;
  } else if (lines.length) {
    body = (
      <div className={`${styles.lyricsScroll} ${className}`} ref={scrollerRef}>
        <div className={styles.lyricsLines}>
          {lines.map((line, index) => {
            const isActive = index === activeIndex;
            const isPast = index < activeIndex;
            const dist = activeIndex < 0 ? 1 : Math.abs(index - activeIndex);
            const distAttr =
              dist === 0 ? "0" : dist === 1 ? "1" : dist === 2 ? "2" : "far";
            const trimmed = line.text.trim();
            const isInterlude = !trimmed || trimmed === "…" || trimmed === "...";
            return (
              <button
                key={`${line.startMs}-${index}`}
                ref={isActive ? activeRef : undefined}
                type="button"
                data-dist={distAttr}
                className={`${styles.lyricLine} ${
                  isActive ? styles.lyricLineActive : ""
                } ${isPast ? styles.lyricLinePast : ""}`}
                onClick={() => seek(line.startMs / 1000)}
              >
                {isInterlude ? (
                  <span
                    className={`${styles.interludeDots} ${isActive ? styles.interludeDotsActive : ""}`}
                    aria-label="Instrumental"
                  >
                    <span />
                    <span />
                    <span />
                  </span>
                ) : (
                  line.text || "…"
                )}
              </button>
            );
          })}
        </div>
      </div>
    );
  } else if (lyrics?.plain) {
    body = (
      <div className={`${styles.lyricsScroll} ${className}`} ref={scrollerRef}>
        <div className={styles.lyricsPlain}>{lyrics.plain}</div>
      </div>
    );
  } else {
    body = (
      <div className={styles.lyricsEmpty}>No lyrics for this track.</div>
    );
  }

  return (
    <div className={`${styles.lyricsWrap} ${styles.lyricsWrapAmbient}`}>
      {body}
    </div>
  );
}
