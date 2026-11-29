import { Pencil } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";

import { api } from "../../lib/ipc";
import {
  cachedLyrics,
  LYRICS_CHANGED_EVENT,
  lyricsMeta,
  rememberLyrics,
} from "../../lib/lyrics";
import type { LyricLine, Lyrics } from "../../lib/types";
import { usePlayer } from "../../store/player";
import styles from "../../styles/player.module.css";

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
  ambient?: boolean;
}

/** Plain or synced lyrics for the current track. */
export function LyricsPanel({
  trackId,
  className = "",
  ambient = false,
}: LyricsPanelProps) {
  const position = usePlayer((state) => state.position);
  const duration = usePlayer((state) => state.duration);
  const status = usePlayer((state) => state.status);
  const track = usePlayer((state) => state.track);
  const seek = usePlayer((state) => state.seek);
  const setNowPlayingOpen = usePlayer((state) => state.setNowPlayingOpen);
  const navigate = useNavigate();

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
    () => cachedLyrics(trackId) ?? null,
  );
  const [loading, setLoading] = useState(!cachedLyrics(trackId));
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
    const cached = cachedLyrics(trackId);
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
      .getLyrics(trackId, meta)
      .then((value) => {
        if (cancelled) return;
        rememberLyrics(trackId, value);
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
  }, [trackId, reloadKey, meta]);

  const lines = useMemo(
    () => normalizeLines(lyrics, duration),
    [lyrics, duration],
  );

  const activeIndex = useMemo(() => {
    if (!lines.length) return -1;
    const ms = position * 1000;
    let index = -1;
    for (let i = 0; i < lines.length; i += 1) {
      if (lines[i].startMs <= ms) index = i;
      else break;
    }
    return index;
  }, [lines, position]);

  const posRef = useRef({ position, at: performance.now() });
  useEffect(() => {
    posRef.current = { position, at: performance.now() };
  }, [position]);

  // Smooth 60fps karaoke progress sweep on the active lyric line in Ambient mode.
  useEffect(() => {
    if (!ambient || activeIndex < 0) return;
    const el = activeRef.current;
    if (!el) return;
    const lineStart = lines[activeIndex].startMs;
    const nextStart =
      lines[activeIndex + 1]?.startMs ??
      (duration > 0 ? duration * 1000 : lineStart + 4000);
    const span = Math.max(400, nextStart - lineStart);
    const playing = status === "playing";

    let rafId = 0;
    let lastPct = "";
    const tick = () => {
      const elapsedSec = playing
        ? posRef.current.position +
          Math.min(0.6, (performance.now() - posRef.current.at) / 1000)
        : posRef.current.position;
      const pct = Math.max(
        0,
        Math.min(100, ((elapsedSec * 1000 - lineStart) / span) * 100),
      );
      const formatted = `${pct.toFixed(1)}%`;
      if (formatted !== lastPct) {
        lastPct = formatted;
        el.style.setProperty("--lyric-progress", formatted);
      }
      if (playing && pct < 100) {
        rafId = requestAnimationFrame(tick);
      }
    };
    tick();
    return () => cancelAnimationFrame(rafId);
  }, [ambient, activeIndex, lines, duration, status]);

  useEffect(() => {
    const scroller = scrollerRef.current;
    const active = activeRef.current;
    if (!scroller || !active || activeIndex < 0) return;
    const target = active.offsetTop - scroller.clientHeight * 0.38;
    scroller.scrollTo({ top: Math.max(0, target), behavior: "smooth" });
  }, [activeIndex]);

  const hasLyrics = Boolean(lines.length || lyrics?.plain);
  const editLabel = hasLyrics ? "Edit" : "Add lyrics";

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
                data-dist={ambient ? distAttr : undefined}
                className={`${styles.lyricLine} ${
                  isActive ? styles.lyricLineActive : ""
                } ${isPast ? styles.lyricLinePast : ""}`}
                onClick={() => seek(line.startMs / 1000)}
              >
                {ambient && isInterlude ? (
                  <span
                    className={`${styles.interludeDots} ${isActive ? styles.interludeDotsActive : ""}`}
                    aria-label="Instrumental"
                  >
                    <span />
                    <span />
                    <span />
                  </span>
                ) : ambient && isActive ? (
                  <span className={styles.lyricKaraokeText}>
                    {line.text || "…"}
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
    <div
      className={`${styles.lyricsWrap} ${ambient ? styles.lyricsWrapAmbient : ""}`}
    >
      {!ambient ? (
        <div className={styles.lyricsToolbar}>
          {lyrics?.source === "local" ? (
            <span className={styles.lyricsLocalBadge}>Local</span>
          ) : lyrics?.source === "lrclib" ? (
            <span
              className={`${styles.lyricsLocalBadge} ${styles.lyricsProviderBadge}`}
            >
              LRCLIB
            </span>
          ) : null}
          <button
            type="button"
            className={styles.lyricsEdit}
            onClick={() => {
              setNowPlayingOpen(false);
              navigate(`/lyrics/${trackId}`);
            }}
          >
            <Pencil size={13} />
            {editLabel}
          </button>
        </div>
      ) : null}
      {body}
    </div>
  );
}
