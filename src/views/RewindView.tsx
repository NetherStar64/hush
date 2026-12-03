import {
  ArrowLeft,
  ArrowRight,
  Check,
  Copy,
  Play,
  RotateCcw,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Link } from "react-router-dom";

import { Artwork } from "../components/ui/Artwork";
import { ConfirmDialog } from "../components/ui/Dialog";
import { EmptyState } from "../components/ui/EmptyState";
import { ErrorState } from "../components/ui/ErrorState";
import { Loading } from "../components/ui/States";
import { api } from "../lib/ipc";
import {
  formatListenTime,
  formatListenTimeLong,
  listeningDays,
  monthLabels,
  percentOf,
  rewindArchetype,
  WEEKDAY_LABELS,
} from "../lib/rewind";
import type { RewindStats, RewindTrack, Song } from "../lib/types";
import { useAsync } from "../lib/useAsync";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import styles from "../styles/rewind.module.css";
import ui from "../styles/ui.module.css";

interface Slide {
  id: string;
  label: string;
  render: () => ReactNode;
}

function trackToSong(track: RewindTrack): Song {
  return {
    id: track.id,
    title: track.title,
    artist: track.artist || undefined,
    album: track.album || undefined,
    albumId: track.albumId || undefined,
    artistId: track.artistId || undefined,
    coverArt: track.coverArt || undefined,
    genre: track.genre || undefined,
  };
}

function formatBusiestDate(date: string): string {
  const parsed = new Date(`${date}T00:00:00`);
  if (Number.isNaN(parsed.getTime())) return date;
  return parsed.toLocaleDateString(undefined, {
    month: "long",
    day: "numeric",
  });
}

function countLabel(value: number, singular: string): string {
  return `${value.toLocaleString()} ${value === 1 ? singular : `${singular}s`}`;
}

/** Prefer a play count, but fall back to listening time for short listens. */
function playsAndTime(plays: number, ms: number): string {
  return plays > 0
    ? `${countLabel(plays, "play")} · ${formatListenTime(ms)}`
    : formatListenTime(ms);
}

/** Best-effort clipboard fallback for WebViews without the async API. */
function fallbackCopy(text: string): boolean {
  const active = document.activeElement as HTMLElement | null;
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.top = "-9999px";
  textarea.style.opacity = "0";
  document.body.appendChild(textarea);
  textarea.select();
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    document.body.removeChild(textarea);
    active?.focus?.();
  }
}

export function RewindView() {
  const playSongs = usePlayer((state) => state.playSongs);
  const showToast = useToast((state) => state.show);

  const [year, setYear] = useState<number | null>(null);
  const [slide, setSlide] = useState(0);
  const [copied, setCopied] = useState(false);
  const [resetOpen, setResetOpen] = useState(false);
  const [resetting, setResetting] = useState(false);
  const copyTimer = useRef<number | null>(null);

  const state = useAsync<RewindStats>(() => api.getRewind(year), [year]);
  const stats = state.data;

  const hasData = Boolean(stats && stats.totalMs > 0);

  // A history entry without a song id cannot be played (it was reconstructed
  // from metadata only), so keep it out of the queue-building paths.
  const playableTracks = useMemo(
    () => (stats?.topTracks ?? []).filter((track) => Boolean(track.id)),
    [stats],
  );

  const playTop = useCallback(
    (startIndex = 0) => {
      if (!playableTracks.length) return;
      const songs = playableTracks.map(trackToSong);
      playSongs(songs, Math.min(startIndex, songs.length - 1));
    },
    [playableTracks, playSongs],
  );

  const markCopied = useCallback(() => {
    setCopied(true);
    if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopied(false), 2000);
  }, []);

  const copySummary = useCallback(async () => {
    if (!stats) return;
    const topArtist = stats.topArtists[0];
    const topTrack = stats.topTracks[0];
    const topAlbum = stats.topAlbums[0];
    const summary = [
      `hush Rewind ${stats.year}`,
      `${formatListenTimeLong(stats.totalMs)} · ${
        stats.totalPlays > 0
          ? `${countLabel(stats.totalPlays, "play")} · `
          : ""
      }${countLabel(stats.uniqueArtists, "artist")}`,
      topArtist ? `Top artist: ${topArtist.name}` : null,
      topTrack ? `Top track: ${topTrack.title} — ${topTrack.artist}` : null,
      topAlbum ? `Top album: ${topAlbum.name} — ${topAlbum.artist}` : null,
    ]
      .filter(Boolean)
      .join("\n");

    try {
      await navigator.clipboard.writeText(summary);
      markCopied();
    } catch {
      if (fallbackCopy(summary)) {
        markCopied();
      } else {
        showToast("Couldn't copy the summary.");
      }
    }
  }, [stats, showToast, markCopied]);

  useEffect(
    () => () => {
      if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
    },
    [],
  );

  const slides = useMemo<Slide[]>(() => {
    if (!stats || stats.totalMs <= 0) return [];

    const out: Slide[] = [];
    const topArtist = stats.topArtists[0];
    const topTrack = stats.topTracks[0];
    const archetype = rewindArchetype(stats);
    const totalDays = listeningDays(stats.totalMs);

    out.push({
      id: "overview",
      label: "Overview",
      render: () => (
        <div className={styles.intro}>
          <div className={styles.introText}>
            <div className={styles.year}>{stats.year}</div>
            <div className={styles.introLead}>You spent</div>
            <div className={styles.bigNumber}>
              {formatListenTimeLong(stats.totalMs)}
            </div>
            <div className={styles.introSub}>
              with your music across {countLabel(stats.daysListened, "day")}
            </div>
            <div className={styles.introPills}>
              {stats.totalPlays > 0 ? (
                <span>{countLabel(stats.totalPlays, "play")}</span>
              ) : null}
              <span>{countLabel(stats.uniqueArtists, "artist")}</span>
              <span>{countLabel(stats.uniqueTracks, "track")}</span>
            </div>
            {totalDays >= 1 ? (
              <div className={styles.introDays}>
                ≈ {countLabel(totalDays, "day")} of nonstop listening
              </div>
            ) : null}
          </div>
          <div className={styles.collage} aria-hidden="true">
            {(stats.topAlbums.length
              ? stats.topAlbums.slice(0, 4).map((album) => ({
                  id: album.id || album.name,
                  coverArt: album.coverArt,
                }))
              : stats.topTracks.slice(0, 4).map((track) => ({
                  id: track.id,
                  coverArt: track.coverArt,
                }))
            ).map((item, index) => (
              <Artwork
                key={`${item.id}-${index}`}
                coverId={item.coverArt}
                size={360}
                className={styles.collageArt}
              />
            ))}
          </div>
        </div>
      ),
    });

    if (topArtist) {
      out.push({
        id: "artists",
        label: "Top artists",
        render: () => (
          <>
            <div className={styles.slideHead}>
              <div className={styles.slideKicker}>Top artists</div>
              <h2 className={styles.slideTitle}>The voices of your year</h2>
            </div>
            <div className={styles.artistHero}>
              <Artwork
                coverId={topArtist.coverArt}
                size={420}
                rounded="full"
                className={styles.heroArt}
                style={{ width: "clamp(140px, 18vw, 200px)" }}
              />
              <div className={styles.heroText}>
                <div className={styles.heroRank}>#1</div>
                <div className={styles.heroName}>{topArtist.name}</div>
                <div className={styles.heroMeta}>
                  {playsAndTime(topArtist.plays, topArtist.ms)}
                </div>
              </div>
            </div>
            {stats.topArtists.length > 1 ? (
              <ol className={styles.rankList}>
                {stats.topArtists.slice(1, 6).map((artist, index) => (
                  <li key={`${artist.name}-${index}`} className={styles.rankRow}>
                    <span className={styles.rankNum}>{index + 2}</span>
                    <Artwork
                      coverId={artist.coverArt}
                      size={96}
                      rounded="full"
                      className={styles.rankArt}
                      style={{ width: 42 }}
                    />
                    <span className={styles.rankName}>{artist.name}</span>
                    <span className={styles.rankMeta}>
                      {formatListenTime(artist.ms)}
                    </span>
                  </li>
                ))}
              </ol>
            ) : null}
          </>
        ),
      });
    }

    if (topTrack && playableTracks.length) {
      out.push({
        id: "tracks",
        label: "Top tracks",
        render: () => (
          <>
            <div className={styles.slideHead}>
              <div className={styles.slideKicker}>Top tracks</div>
              <h2 className={styles.slideTitle}>On repeat</h2>
            </div>
            <ol className={styles.trackList}>
              {playableTracks.slice(0, 6).map((track, index) => (
                <li key={`${track.id}-${index}`}>
                  <button
                    type="button"
                    className={styles.trackRow}
                    onClick={() => playTop(index)}
                  >
                    <span className={styles.rankNum}>{index + 1}</span>
                    <Artwork
                      coverId={track.coverArt}
                      size={96}
                      className={styles.trackArt}
                      style={{ width: 52 }}
                    />
                    <span className={styles.trackText}>
                      <span className={styles.trackTitle}>{track.title}</span>
                      <span className={styles.trackArtist}>
                        {[track.artist, track.album]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                    </span>
                    <span className={styles.trackMeta}>
                      <span>
                        {track.plays > 0
                          ? countLabel(track.plays, "play")
                          : formatListenTime(track.ms)}
                      </span>
                      {track.plays > 0 ? (
                        <span className={styles.trackTime}>
                          {formatListenTime(track.ms)}
                        </span>
                      ) : null}
                    </span>
                    <Play size={16} className={styles.rowPlay} />
                  </button>
                </li>
              ))}
            </ol>
            <div className={styles.slideActions}>
              <button
                type="button"
                className={`${ui.button} ${ui.primary}`}
                onClick={() => playTop(0)}
              >
                <Play size={15} fill="currentColor" strokeWidth={0} />
                Play your top {Math.min(10, playableTracks.length)}
              </button>
            </div>
          </>
        ),
      });
    }

    if (stats.topAlbums.length) {
      out.push({
        id: "albums",
        label: "Top albums",
        render: () => (
          <>
            <div className={styles.slideHead}>
              <div className={styles.slideKicker}>Top albums</div>
              <h2 className={styles.slideTitle}>
                The records that stayed with you
              </h2>
            </div>
            <div className={styles.albumGrid}>
              {stats.topAlbums.slice(0, 6).map((album, index) => {
                const content = (
                  <>
                    <Artwork
                      coverId={album.coverArt}
                      size={360}
                      className={styles.albumArt}
                    />
                    <span className={styles.albumName}>{album.name}</span>
                    <span className={styles.albumArtist}>{album.artist}</span>
                    <span className={styles.albumMeta}>
                      {playsAndTime(album.plays, album.ms)}
                    </span>
                  </>
                );
                return album.id ? (
                  <Link
                    key={`${album.id}-${index}`}
                    to={`/albums/${encodeURIComponent(album.id)}`}
                    className={styles.albumCard}
                  >
                    {content}
                  </Link>
                ) : (
                  <div
                    key={`${album.name}-${index}`}
                    className={styles.albumCard}
                  >
                    {content}
                  </div>
                );
              })}
            </div>
          </>
        ),
      });
    }

    if (stats.topGenres.length) {
      const genreTotal =
        stats.genreTotalMs > 0
          ? stats.genreTotalMs
          : stats.topGenres.reduce((sum, genre) => sum + genre.ms, 0);
      const maxGenre = stats.topGenres[0]?.ms ?? 1;
      out.push({
        id: "genres",
        label: "Top genres",
        render: () => (
          <>
            <div className={styles.slideHead}>
              <div className={styles.slideKicker}>Top genres</div>
              <h2 className={styles.slideTitle}>What your year sounded like</h2>
            </div>
            <div className={styles.genreList}>
              {stats.topGenres.slice(0, 6).map((genre, index) => (
                <div key={`${genre.name}-${index}`} className={styles.genreRow}>
                  <span className={styles.rankNum}>{index + 1}</span>
                  <span className={styles.genreName}>{genre.name}</span>
                  <span className={styles.genreTrack}>
                    <span
                      className={styles.genreFill}
                      style={{
                        width: `${Math.max(3, percentOf(genre.ms, maxGenre))}%`,
                      }}
                    />
                  </span>
                  <span className={styles.genreMeta}>
                    {percentOf(genre.ms, genreTotal)}%
                  </span>
                </div>
              ))}
            </div>
            <p className={styles.slideNote}>
              Based on {formatListenTime(genreTotal)} of tagged listening.
            </p>
          </>
        ),
      });
    }

    const maxMonth = Math.max(...stats.months, 1);
    const maxHour = Math.max(...stats.hours, 1);
    const peakHour = stats.hours.lastIndexOf(maxHour);
    const maxWeekday = Math.max(...stats.weekdays, 0);
    const topWeekday = stats.weekdays.lastIndexOf(maxWeekday);
    out.push({
      id: "rhythm",
      label: "Listening rhythm",
      render: () => (
        <>
          <div className={styles.slideHead}>
            <div className={styles.slideKicker}>Listening rhythm</div>
            <h2 className={styles.slideTitle}>When the music happened</h2>
          </div>
          <div className={styles.monthChart}>
            {stats.months.map((ms, index) => (
              <div
                key={index}
                className={styles.monthCol}
                title={`${monthLabels()[index]}: ${formatListenTime(ms)}`}
              >
                <div className={styles.monthBarTrack}>
                  <span
                    className={styles.monthBar}
                    style={{
                      height: `${Math.max(2, percentOf(ms, maxMonth))}%`,
                    }}
                  />
                </div>
                <span className={styles.monthLabel}>
                  {monthLabels()[index]}
                </span>
              </div>
            ))}
          </div>
          <div className={styles.hourChart} aria-hidden="true">
            {stats.hours.map((ms, index) => (
              <span
                key={index}
                className={`${styles.hourBar} ${
                  index === peakHour ? styles.hourBarPeak : ""
                }`}
                style={{ height: `${Math.max(3, percentOf(ms, maxHour))}%` }}
                title={`${String(index).padStart(2, "0")}:00 — ${formatListenTime(ms)}`}
              />
            ))}
          </div>
          <div className={styles.hourLabels} aria-hidden="true">
            <span>00</span>
            <span>06</span>
            <span>12</span>
            <span>18</span>
            <span>23</span>
          </div>
          <div className={styles.statGrid}>
            <div className={styles.statCard}>
              <span className={styles.statLabel}>Busiest day</span>
              <strong className={styles.statValue}>
                {stats.busiestDay
                  ? formatBusiestDate(stats.busiestDay.date)
                  : "—"}
              </strong>
              <span className={styles.statHint}>
                {stats.busiestDay
                  ? formatListenTime(stats.busiestDay.ms)
                  : "No listening yet"}
              </span>
            </div>
            <div className={styles.statCard}>
              <span className={styles.statLabel}>Longest streak</span>
              <strong className={styles.statValue}>
                {countLabel(stats.longestStreak, "day")}
              </strong>
              <span className={styles.statHint}>
                {countLabel(stats.daysListened, "day")} total
              </span>
            </div>
            <div className={styles.statCard}>
              <span className={styles.statLabel}>Peak hour</span>
              <strong className={styles.statValue}>
                {String(peakHour).padStart(2, "0")}:00
              </strong>
              <span className={styles.statHint}>
                {formatListenTime(stats.hours[peakHour] ?? 0)}
              </span>
            </div>
            <div className={styles.statCard}>
              <span className={styles.statLabel}>Favourite day</span>
              <strong className={styles.statValue}>
                {WEEKDAY_LABELS[topWeekday] ?? "—"}
              </strong>
              <span className={styles.statHint}>
                {formatListenTime(stats.weekdays[topWeekday] ?? 0)}
              </span>
            </div>
            {stats.hasPriorHistory ? (
              <div className={styles.statCard}>
                <span className={styles.statLabel}>New to you</span>
                <strong className={styles.statValue}>
                  {stats.newArtists.toLocaleString()}
                </strong>
                <span className={styles.statHint}>
                  out of {stats.uniqueArtists.toLocaleString()}
                </span>
              </div>
            ) : null}
          </div>
        </>
      ),
    });

    out.push({
      id: "summary",
      label: "Summary",
      render: () => (
        <div className={styles.summary}>
          <div className={styles.summaryKicker}>That was your {stats.year}</div>
          <h2 className={styles.summaryTitle}>{archetype.title}</h2>
          <p className={styles.summaryText}>{archetype.text}</p>
          <div className={styles.summaryStats}>
            <div>
              <strong>{formatListenTimeLong(stats.totalMs)}</strong>
              <span>listened</span>
            </div>
            <div>
              <strong>{stats.uniqueArtists.toLocaleString()}</strong>
              <span>artists</span>
            </div>
            <div>
              <strong>{stats.uniqueAlbums.toLocaleString()}</strong>
              <span>albums</span>
            </div>
            <div>
              <strong>{stats.uniqueTracks.toLocaleString()}</strong>
              <span>tracks</span>
            </div>
          </div>
          {topTrack ? (
            <div className={styles.summaryTop}>
              <Artwork
                coverId={topTrack.coverArt}
                size={120}
                className={styles.summaryArt}
                style={{ width: 88 }}
              />
              <div className={styles.summaryTopText}>
                <span className={styles.summaryTopLabel}>Most played</span>
                <span className={styles.summaryTopTitle}>{topTrack.title}</span>
                <span className={styles.summaryTopMeta}>
                  {[topTrack.artist, playsAndTime(topTrack.plays, topTrack.ms)]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </div>
            </div>
          ) : null}
          <div className={styles.summaryActions}>
            {playableTracks.length ? (
              <button
                type="button"
                className={`${ui.button} ${ui.primary}`}
                onClick={() => playTop(0)}
              >
                <Play size={15} fill="currentColor" strokeWidth={0} />
                Play your top {Math.min(10, playableTracks.length)}
              </button>
            ) : null}
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => void copySummary()}
            >
              {copied ? <Check size={15} /> : <Copy size={15} />}
              {copied ? "Copied" : "Copy summary"}
            </button>
            <button
              type="button"
              className={`${ui.button} ${ui.subtle}`}
              onClick={() => setSlide(0)}
            >
              <RotateCcw size={15} />
              Start over
            </button>
          </div>
        </div>
      ),
    });

    return out;
  }, [stats, playableTracks, playTop, copySummary, copied]);

  useEffect(() => {
    setSlide(0);
  }, [stats?.year]);

  // If the backend falls back to another year (for example after the history
  // was cleared), keep the year picker in sync with the returned stats.
  useEffect(() => {
    if (!stats || year == null) return;
    if (!stats.availableYears.includes(year)) {
      setYear(stats.year);
    }
  }, [stats, year]);

  useEffect(() => {
    if (slide > slides.length - 1) {
      setSlide(Math.max(0, slides.length - 1));
    }
  }, [slide, slides.length]);

  useEffect(() => {
    if (!slides.length) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        resetOpen ||
        document.documentElement.dataset.modalOpen === "1"
      ) {
        return;
      }
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName ?? "";
      if (
        tag === "INPUT" ||
        tag === "SELECT" ||
        tag === "TEXTAREA" ||
        target?.isContentEditable
      ) {
        return;
      }
      if (event.key === "ArrowRight") {
        event.preventDefault();
        setSlide((current) => Math.min(slides.length - 1, current + 1));
      } else if (event.key === "ArrowLeft") {
        event.preventDefault();
        setSlide((current) => Math.max(0, current - 1));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [slides.length, resetOpen]);

  const resetHistory = async () => {
    setResetting(true);
    try {
      await api.clearListeningHistory();
      setResetOpen(false);
      setSlide(0);
      state.reload();
      showToast("Listening history cleared.");
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err));
    } finally {
      setResetting(false);
    }
  };

  const availableYears = stats?.availableYears ?? [];
  const activeSlide = slides[slide];

  return (
    <div className={styles.page}>
      <div className={styles.head}>
        <div>
          <div className={styles.kicker}>
            <Sparkles size={14} />
            hush Rewind
          </div>
          <h1 className={styles.title}>Your year in music</h1>
        </div>
        <div className={styles.headActions}>
          {state.loading ? (
            <span className={styles.loadingPill}>Updating…</span>
          ) : null}
          {availableYears.length > 0 ? (
            <select
              className={styles.yearSelect}
              aria-label="Rewind year"
              value={year ?? stats?.year ?? ""}
              onChange={(event) => {
                setSlide(0);
                setYear(Number(event.target.value));
              }}
            >
              {availableYears.map((available) => (
                <option key={available} value={available}>
                  {available}
                </option>
              ))}
            </select>
          ) : null}
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={() => setResetOpen(true)}
            disabled={!hasData}
          >
            <Trash2 size={15} />
            Reset history
          </button>
        </div>
      </div>

      {state.loading && !stats ? (
        <div className={styles.stage}>
          <div className={styles.stageCenter}>
            <Loading label="Building your Rewind…" />
          </div>
        </div>
      ) : state.error ? (
        <ErrorState message={state.error} onRetry={state.reload} />
      ) : !stats || !hasData ? (
        <div className={styles.stage}>
          <div className={styles.stageCenter}>
            <EmptyState
              icon={<Sparkles size={22} />}
              title="Your Rewind is waiting"
              text="hush builds your year in music from what you actually play. Start listening and come back — your top artists, tracks, albums, genres and listening rhythm will appear here."
              action={
                <Link
                  to="/songs"
                  className={`${ui.button} ${ui.primary}`}
                  style={{ marginTop: 18 }}
                >
                  Browse your songs
                </Link>
              }
            />
          </div>
        </div>
      ) : (
        <>
          <div className={styles.progress} aria-label="Rewind slides">
            {slides.map((item, index) => (
              <button
                key={item.id}
                type="button"
                aria-label={item.label}
                aria-current={index === slide ? "step" : undefined}
                className={`${styles.segment} ${
                  index === slide ? styles.segmentActive : ""
                } ${index < slide ? styles.segmentDone : ""}`}
                onClick={() => setSlide(index)}
              />
            ))}
          </div>

          <div className={styles.srOnly} aria-live="polite">
            Slide {slide + 1} of {slides.length}: {activeSlide?.label}
          </div>

          <section className={styles.stage}>
            <div
              key={`${stats.year}-${activeSlide?.id ?? slide}`}
              className={styles.slide}
            >
              {activeSlide?.render()}
            </div>

            <div className={styles.nav}>
              <button
                type="button"
                className={`${ui.iconBtn} ${styles.navBtn}`}
                onClick={() => setSlide(Math.max(0, slide - 1))}
                disabled={slide === 0}
                aria-label="Previous slide"
              >
                <ArrowLeft size={18} />
              </button>
              <span className={styles.counter}>
                {slide + 1} / {slides.length}
              </span>
              <button
                type="button"
                className={`${ui.iconBtn} ${styles.navBtn}`}
                onClick={() =>
                  setSlide(Math.min(slides.length - 1, slide + 1))
                }
                disabled={slide === slides.length - 1}
                aria-label="Next slide"
              >
                <ArrowRight size={18} />
              </button>
            </div>
          </section>
        </>
      )}

      <ConfirmDialog
        open={resetOpen}
        title="Reset listening history?"
        message="This permanently deletes your local hush Rewind history. Your music library and server play counts are not affected."
        confirmLabel="Reset history"
        danger
        busy={resetting}
        onConfirm={() => void resetHistory()}
        onCancel={() => setResetOpen(false)}
      />
    </div>
  );
}
