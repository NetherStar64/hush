import { ArrowRight, Play, Server, Sparkles } from "lucide-react";
import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";

import type { Album, ForYouMode, RewindStats, SearchResults } from "../lib/types";
import { FOR_YOU_MODES } from "../lib/forYouModes";
import { useToast } from "../store/toast";
import forYouStyles from "../styles/foryou.module.css";
import { formatListenTimeLong } from "../lib/rewind";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import { useAsync, type AsyncState } from "../lib/useAsync";
import { usePlayer } from "../store/player";
import { AlbumCard } from "../components/library/AlbumCard";
import { TrackList } from "../components/library/TrackList";
import { AsyncContent } from "../components/ui/AsyncContent";
import { ErrorState } from "../components/ui/ErrorState";
import { CardSkeletonGrid } from "../components/ui/States";
import styles from "../styles/library.module.css";
import rewindStyles from "../styles/rewind.module.css";
import ui from "../styles/ui.module.css";

function greeting(): string {
  const hour = new Date().getHours();
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

function AlbumShelf({
  title,
  state,
  allLink,
}: {
  title: string;
  state: AsyncState<Album[]>;
  allLink?: string;
}) {
  return (
    <section className={styles.section}>
      <div className={styles.sectionHead}>
        <h2 className={styles.sectionTitle}>{title}</h2>
        {allLink ? (
          <Link to={allLink} className={styles.sectionLink}>
            See all
          </Link>
        ) : null}
      </div>
      {state.loading ? (
        <CardSkeletonGrid count={6} />
      ) : state.error ? (
        <ErrorState message={state.error} onRetry={state.reload} />
      ) : state.data && state.data.length ? (
        <div className={styles.grid}>
          {state.data.map((album) => (
            <AlbumCard key={album.id} album={album} />
          ))}
        </div>
      ) : (
        <div className={styles.inlineLoading}>Nothing here yet.</div>
      )}
    </section>
  );
}

const REWIND_BANNER_SEEN_KEY = "hush.home.rewind-banner-seen";

function localDayKey(date = new Date()): string {
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${date.getFullYear()}-${month}-${day}`;
}

function hasSeenRewindBannerToday(): boolean {
  try {
    return localStorage.getItem(REWIND_BANNER_SEEN_KEY) === localDayKey();
  } catch {
    return false;
  }
}

function RewindCard() {
  const [showToday] = useState(() => !hasSeenRewindBannerToday());
  const state = useAsync<RewindStats | null>(
    () =>
      showToday ? api.getRewind(null).catch(() => null) : Promise.resolve(null),
    [showToday],
  );
  const stats = state.data;

  useEffect(() => {
    if (!showToday || !stats || stats.totalMs <= 0) return;
    try {
      localStorage.setItem(REWIND_BANNER_SEEN_KEY, localDayKey());
    } catch {
      // Keep the banner available when storage is disabled.
    }
  }, [showToday, stats]);

  if (!showToday || !stats || stats.totalMs <= 0) return null;

  const topArtist = stats.topArtists[0]?.name;

  return (
    <Link to="/rewind" className={rewindStyles.rewindCard}>
      <span className={rewindStyles.rewindMark} aria-hidden="true">
        <Sparkles size={20} />
      </span>
      <span className={rewindStyles.rewindText}>
        <span className={rewindStyles.rewindKicker}>
          hush Rewind {stats.year}
        </span>
        <span className={rewindStyles.rewindTitle}>
          {formatListenTimeLong(stats.totalMs)} of music
        </span>
        <span className={rewindStyles.rewindMeta}>
          {stats.uniqueArtists.toLocaleString()} artists
          {topArtist ? ` · top: ${topArtist}` : ""}
        </span>
      </span>
      <span className={rewindStyles.rewindCta}>
        View <ArrowRight size={15} />
      </span>
    </Link>
  );
}

function ConnectPrompt() {
  return (
    <div className={styles.connectWrap}>
      <div className={styles.connectCard}>
        <div className={styles.connectIcon}>
          <Server size={26} />
        </div>
        <div className={styles.connectTitle}>Connect your music</div>
        <p className={styles.connectText}>
          hush plays from Navidrome or any Subsonic-compatible server. Add your
          server details to get started.
        </p>
        <Link to="/settings" className={`${ui.button} ${ui.primary}`}>
          Open settings <ArrowRight size={15} />
        </Link>
      </div>
    </div>
  );
}

function ForYouStations() {
  const navigate = useNavigate();
  const startForYouRadio = usePlayer((state) => state.startForYouRadio);
  const [startingMode, setStartingMode] = useState<ForYouMode | null>(null);

  const launch = async (mode: ForYouMode) => {
    if (startingMode) return;
    setStartingMode(mode);
    try {
      const ok = await startForYouRadio(mode);
      if (!ok) {
        useToast.getState().show("Could not start For You radio.");
      }
    } finally {
      setStartingMode(null);
    }
  };

  return (
    <section className={styles.section}>
      <div className={styles.sectionHead}>
        <h2 className={styles.sectionTitle}>For You radio</h2>
        <Link to="/for-you" className={styles.sectionLink}>
          Open radio
        </Link>
      </div>
      <div className={forYouStyles.stationGrid}>
        {FOR_YOU_MODES.map((item) => {
          const Icon = item.icon;
          const busy = startingMode === item.id;
          return (
            <div
              key={item.id}
              className={forYouStyles.stationCard}
              role="button"
              tabIndex={0}
              onClick={() =>
                navigate(
                  item.id === "forYou" ? "/for-you" : `/for-you?mode=${item.id}`,
                )
              }
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  navigate(
                    item.id === "forYou"
                      ? "/for-you"
                      : `/for-you?mode=${item.id}`,
                  );
                }
              }}
            >
              <div className={forYouStyles.stationTop}>
                <span className={forYouStyles.stationIcon} aria-hidden="true">
                  <Icon size={17} />
                </span>
                <button
                  type="button"
                  className={forYouStyles.stationPlay}
                  aria-label={`Play ${item.label} radio`}
                  title={`Play ${item.label} radio`}
                  disabled={busy}
                  onClick={(event) => {
                    event.stopPropagation();
                    void launch(item.id);
                  }}
                >
                  <Play size={14} fill="currentColor" strokeWidth={0} />
                </button>
              </div>
              <div>
                <div className={forYouStyles.stationTitle}>{item.label}</div>
                <div className={forYouStyles.stationDesc}>{item.description}</div>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export function Home() {
  const configured = useConfigured();

  const newest = useAsync<Album[]>(
    () => (configured ? api.getAlbums("newest", 12) : Promise.resolve([])),
    [configured],
  );
  const recent = useAsync<Album[]>(
    () => (configured ? api.getAlbums("recent", 12) : Promise.resolve([])),
    [configured],
  );
  const picks = useAsync(
    () => (configured ? api.getRandomSongs(10) : Promise.resolve([])),
    [configured],
  );
  const mostPlayed = useAsync<Album[]>(
    () => (configured ? api.getAlbums("frequent", 12) : Promise.resolve([])),
    [configured],
  );
  const starred = useAsync<SearchResults | null>(
    () => (configured ? api.getStarred() : Promise.resolve(null)),
    [configured],
  );

  if (!configured) return <ConnectPrompt />;

  return (
    <div className={styles.page}>
      <div className={styles.pageHead}>
        <div>
          <h1 className={styles.pageTitle}>Home</h1>
          <div className={styles.pageSubtitle}>
            {greeting()} · A quiet place for your music.
          </div>
        </div>
      </div>

      <RewindCard />
      <ForYouStations />

      <section className={styles.section}>
        <div className={styles.sectionHead}>
          <h2 className={styles.sectionTitle}>Quick picks</h2>
        </div>
        <AsyncContent state={picks} loadingLabel="Loading picks…">
          {(songs) =>
            songs.length ? (
              <TrackList
                songs={songs}
                showAlbum={false}
                showArtwork
                showHeader={false}
              />
            ) : (
              <div className={styles.inlineLoading}>No picks yet.</div>
            )
          }
        </AsyncContent>
      </section>

      <AlbumShelf title="Recently added" state={newest} allLink="/albums" />
      <AlbumShelf title="Recently played" state={recent} allLink="/albums" />
      <AlbumShelf title="Most played" state={mostPlayed} />
      {starred.loading || (starred.data?.albums.length ?? 0) > 0 ? (
        <AlbumShelf
          title="Liked albums"
          state={{
            data: starred.data?.albums ?? null,
            loading: starred.loading,
            error: starred.error,
            reload: starred.reload,
          }}
        />
      ) : null}
    </div>
  );
}
