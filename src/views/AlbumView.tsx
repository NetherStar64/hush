import { Download, Heart, Info, Play, Shuffle } from "lucide-react";
import { useEffect, useMemo, useRef } from "react";
import { Link, useLocation, useParams, useSearchParams } from "react-router-dom";

import { AlbumCard } from "../components/library/AlbumCard";
import { AsyncContent } from "../components/ui/AsyncContent";
import { Artwork } from "../components/ui/Artwork";
import { ExplicitBadge } from "../components/ui/ExplicitBadge";
import { NotConfigured } from "../components/ui/NotConfigured";
import { TrackList } from "../components/library/TrackList";
import { StarRating } from "../components/ui/StarRating";
import { formatDuration, isExplicit } from "../lib/format";
import { songToTrack } from "../lib/track";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import type { Album, AlbumDetail, Song } from "../lib/types";
import { useCachedAsync } from "../lib/useAsync";
import { useInspector } from "../store/inspector";
import { useLibrary } from "../store/library";
import { useOffline } from "../store/offline";
import { usePlayer } from "../store/player";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

function AlbumBody({ detail }: { detail: AlbumDetail }) {
  const { album, songs } = detail;
  const location = useLocation();
  const [searchParams] = useSearchParams();
  const trackParam = searchParams.get("track");
  const playingId = usePlayer((state) => state.track?.id);
  // Follow the actually playing song once it belongs to this album, so the
  // mark stays correct after the user starts another track from the list.
  const highlightId =
    playingId && songs.some((song) => song.id === playingId)
      ? playingId
      : trackParam;
  const scrolledRef = useRef<string | null>(null);

  useEffect(() => {
    if (!trackParam) return;
    const scrollKey = `${location.key}:${trackParam}`;
    if (scrolledRef.current === scrollKey) return;

    let cancelled = false;
    let timerId: number | null = null;
    const selector = `[data-song-id="${CSS.escape(trackParam)}"]`;

    const scrollToTrack = (attempt: number) => {
      if (cancelled) return;
      const row = document.querySelector(selector) as HTMLElement | null;

      if (row) {
        scrolledRef.current = scrollKey;
        // Use instant scroll: smooth scrolling over hundreds of rows in a
        // content-visibility list often stops short of the target.
        row.scrollIntoView({ block: "center", behavior: "auto" });
        return;
      }

      if (attempt < 10) {
        timerId = window.setTimeout(() => scrollToTrack(attempt + 1), 50);
      }
    };

    // Defer past AppShell's pathname-change scroll-to-top effect and any
    // entrance animations, then try to scroll the row into view.
    const rafId = window.requestAnimationFrame(() => {
      if (!cancelled) {
        timerId = window.setTimeout(() => scrollToTrack(0), 0);
      }
    });

    return () => {
      cancelled = true;
      window.cancelAnimationFrame(rafId);
      if (timerId != null) window.clearTimeout(timerId);
    };
  }, [trackParam, location.key, detail]);

  const playSongs = usePlayer((state) => state.playSongs);
  const playShuffled = usePlayer((state) => state.playShuffled);
  const offlineTracks = useOffline((state) => state.tracks);
  const downloadMany = useOffline((state) => state.downloadMany);
  const starred = useLibrary((state) =>
    state.isStarred("album", album.id, album.starred),
  );
  const toggleStar = useLibrary((state) => state.toggleStar);
  const albumRating = useLibrary((state) =>
    state.getRating("album", album.id, album.userRating),
  );
  const setRating = useLibrary((state) => state.setRating);

  const groups = useMemo(() => {
    const map = new Map<number, Song[]>();
    for (const song of songs) {
      const disc = song.discNumber && song.discNumber > 0 ? song.discNumber : 1;
      const list = map.get(disc);
      if (list) list.push(song);
      else map.set(disc, [song]);
    }
    return [...map.entries()].sort((a, b) => a[0] - b[0]);
  }, [songs]);

  const total =
    album.duration ?? songs.reduce((sum, song) => sum + (song.duration ?? 0), 0);
  const multiDisc = groups.length > 1;
  const explicit =
    isExplicit({ explicitStatus: album.explicitStatus }) ||
    songs.some((song) => isExplicit(song));

  const offlineIds = new Set(offlineTracks.map((track) => track.id));
  const allDownloaded =
    songs.length > 0 && songs.every((song) => offlineIds.has(song.id));
  const artistId = album.artistId;
  const genre =
    album.genre?.trim() ||
    songs.find((song) => song.genre?.trim())?.genre?.trim() ||
    "";

  const artistAlbums = useCachedAsync<Album[]>(
    artistId ? `album:${album.id}:artistShelf` : null,
    () =>
      artistId
        ? api
            .getArtist(artistId)
            .then((detail) =>
              detail.albums
                .filter((item) => item.id !== album.id)
                .slice(0, 8),
            )
        : Promise.resolve([]),
    [artistId, album.id],
  );
  const genreAlbums = useCachedAsync<Album[]>(
    genre ? `album:${album.id}:genreShelf:${genre}` : null,
    () =>
      genre
        ? api.getAlbumsByGenre(genre, 12).catch(() => [] as Album[])
        : Promise.resolve([]),
    [genre],
  );

  const artistShelf = artistAlbums.data ?? [];
  const shownArtistIds = new Set(artistShelf.map((item) => item.id));
  const genreShelf = (genreAlbums.data ?? [])
    .filter((item) => item.id !== album.id && !shownArtistIds.has(item.id))
    .slice(0, 8);

  return (
    <>
      <div className={styles.hero}>
        <div className={styles.heroArt}>
          <Artwork
            coverId={album.coverArt}
            size={600}
            alt={album.name}
            eager
          />
        </div>
        <div className={styles.heroInfo}>
          <div className={styles.heroKind}>Album</div>
          <div className={styles.heroTitleRow}>
            <h1 className={styles.heroTitle}>{album.name}</h1>
            {album.version?.trim() ? (
              <span className={`${ui.badge} ${ui.badgeSurface}`}>
                {album.version.trim()}
              </span>
            ) : null}
            {explicit ? <ExplicitBadge /> : null}
          </div>
          <div className={styles.heroMeta}>
            {album.artist ? (
              album.artistId ? (
                <Link to={`/artists/${album.artistId}`}>{album.artist}</Link>
              ) : (
                <span>{album.artist}</span>
              )
            ) : null}
            {album.year ? (
              <>
                <span className={styles.dot} />
                <span>{album.year}</span>
              </>
            ) : null}
            <span className={styles.dot} />
            <span>
              {songs.length} {songs.length === 1 ? "song" : "songs"}
            </span>
            {total ? (
              <>
                <span className={styles.dot} />
                <span>{formatDuration(total)}</span>
              </>
            ) : null}
            {album.genre ? (
              <>
                <span className={styles.dot} />
                <Link to={`/genres/${encodeURIComponent(album.genre)}`}>
                  {album.genre}
                </Link>
              </>
            ) : null}
          </div>
          <div className={styles.heroActions}>
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              onClick={() => playSongs(songs, 0)}
              disabled={!songs.length}
            >
              <Play size={15} fill="currentColor" strokeWidth={0} />
              Play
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
              className={`${ui.button} ${ui.ghost}`}
              onClick={() =>
                void downloadMany(songs.map(songToTrack), album.name)
              }
              disabled={!songs.length || allDownloaded}
            >
              <Download size={15} />
              {allDownloaded ? "Downloaded" : "Download"}
            </button>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => toggleStar("album", album.id, starred)}
              aria-pressed={starred}
            >
              <Heart size={15} fill={starred ? "currentColor" : "none"} />
              {starred ? "Favorited" : "Favorite"}
            </button>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => useInspector.getState().openAlbum(detail)}
            >
              <Info size={15} />
              Release info
            </button>
          </div>
          <div className={styles.heroRating}>
            <span>Your rating</span>
            <StarRating
              value={albumRating}
              onChange={(next) =>
                setRating("album", album.id, next, albumRating)
              }
              label="Album"
              size={17}
            />
          </div>
        </div>
      </div>

      {multiDisc ? (
        groups.map(([disc, list]) => (
          <div key={disc}>
            <div className={styles.discHead}>Disc {disc}</div>
            <TrackList
              songs={list}
              showAlbum={false}
              showArtwork={false}
              highlightId={highlightId}
            />
          </div>
        ))
      ) : (
        <TrackList
          songs={songs}
          showAlbum={false}
          showArtwork={false}
          highlightId={highlightId}
        />
      )}

      {artistShelf.length || genreShelf.length ? (
        <div className={styles.recs}>
          {artistShelf.length ? (
            <section className={styles.section}>
              <div className={styles.sectionHead}>
                <h2 className={styles.sectionTitle}>
                  More by {album.artist ?? "this artist"}
                </h2>
                {artistId ? (
                  <Link
                    to={`/artists/${artistId}`}
                    className={styles.sectionLink}
                  >
                    See all
                  </Link>
                ) : null}
              </div>
              <div className={`${styles.grid} ${styles.gridWide}`}>
                {artistShelf.map((item, index) => (
                  <div
                    key={item.id}
                    className={styles.gridItem}
                    style={{
                      animationDelay: `${Math.min(index * 25, 420)}ms`,
                    }}
                  >
                    <AlbumCard album={item} />
                  </div>
                ))}
              </div>
            </section>
          ) : null}

          {genreShelf.length ? (
            <section className={styles.section}>
              <div className={styles.sectionHead}>
                <h2 className={styles.sectionTitle}>More {genre} albums</h2>
                <Link
                  to={`/genres/${encodeURIComponent(genre)}`}
                  className={styles.sectionLink}
                >
                  See all
                </Link>
              </div>
              <div className={`${styles.grid} ${styles.gridWide}`}>
                {genreShelf.map((item, index) => (
                  <div
                    key={item.id}
                    className={styles.gridItem}
                    style={{
                      animationDelay: `${Math.min(index * 25, 420)}ms`,
                    }}
                  >
                    <AlbumCard album={item} />
                  </div>
                ))}
              </div>
            </section>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

export function AlbumView() {
  const { id } = useParams<{ id: string }>();
  const configured = useConfigured();

  const state = useCachedAsync<AlbumDetail | null>(
    configured && id ? `album:detail:${id}` : null,
    () =>
      configured && id
        ? api.getAlbum(id)
        : Promise.resolve(null),
    [id, configured],
  );

  if (!configured) return <NotConfigured />;

  return (
    <div className={styles.page}>
      <AsyncContent state={state} loadingLabel="Loading album…">
        {(detail) => (detail ? <AlbumBody detail={detail} /> : null)}
      </AsyncContent>
    </div>
  );
}
