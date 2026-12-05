import { Play, Radio, RefreshCw, Shuffle } from "lucide-react";
import { useRef, useState } from "react";
import { Link, useLocation, useParams } from "react-router-dom";

import { TrackList } from "../components/library/TrackList";
import { ArtistAvatar } from "../components/ui/ArtistAvatar";
import { Artwork } from "../components/ui/Artwork";
import { AsyncContent } from "../components/ui/AsyncContent";
import { EmptyState } from "../components/ui/EmptyState";
import { NotConfigured } from "../components/ui/NotConfigured";
import { formatDuration } from "../lib/format";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import { buildRadioMix, type RadioKind, type RadioNavState } from "../lib/radio";
import type { Song } from "../lib/types";
import { useAsync } from "../lib/useAsync";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

const RADIO_SIZE = 30;

interface RadioData {
  kind: RadioKind;
  id: string;
  title: string;
  /** Artist line for track radios. */
  artist?: string;
  artistId?: string;
  coverArt?: string;
  artistImageUrl?: string | null;
  songs: Song[];
}

/**
 * Generated mixes are kept for the app session so going back to a radio page
 * (e.g. after visiting an album) shows the same list instead of a new one.
 */
const mixCache = new Map<string, RadioData>();

async function loadRadio(
  kind: RadioKind,
  id: string,
  navState: RadioNavState | null,
): Promise<RadioData> {
  if (kind === "track") {
    const seed =
      navState?.seed && navState.seed.id === id
        ? navState.seed
        : await api.getSong(id);
    const candidates = await api.getSimilarSongs(id, RADIO_SIZE);
    const songs = candidates.length
      ? buildRadioMix(seed, candidates, RADIO_SIZE)
      : [];
    return {
      kind,
      id,
      title: seed.title || "Track",
      artist: seed.artist,
      artistId: seed.artistId,
      coverArt: seed.coverArt,
      songs,
    };
  }

  const [artist, candidates] = await Promise.all([
    navState?.artistName
      ? Promise.resolve({
          name: navState.artistName,
          artistImageUrl: navState.artistImageUrl ?? null,
        })
      : api.getArtist(id).then((detail) => ({
          name: detail.artist.name,
          artistImageUrl: detail.artist.artistImageUrl ?? null,
        })),
    api.getSimilarSongs(id, RADIO_SIZE),
  ]);
  const songs = candidates.length
    ? buildRadioMix(candidates[0], candidates.slice(1), RADIO_SIZE)
    : [];
  return {
    kind,
    id,
    title: artist.name || "Artist",
    artistId: id,
    artistImageUrl: artist.artistImageUrl,
    songs,
  };
}

function RadioBody({
  data,
  onRefresh,
}: {
  data: RadioData;
  onRefresh: () => void;
}) {
  const startRadio = usePlayer((state) => state.startRadio);
  const [starting, setStarting] = useState(false);
  const { songs } = data;
  const total = songs.reduce((sum, song) => sum + (song.duration ?? 0), 0);

  const play = async (options: { startIndex?: number; shuffle?: boolean } = {}) => {
    if (starting || !songs.length) return;
    setStarting(true);
    try {
      const started = await startRadio(songs[0], songs.slice(1), options);
      if (!started) {
        useToast.getState().show("No similar tracks were found.");
      }
    } finally {
      setStarting(false);
    }
  };

  return (
    <>
      <div className={styles.hero}>
        {data.kind === "artist" ? (
          <ArtistAvatar
            artistId={data.id}
            name={data.title}
            serverUrl={data.artistImageUrl}
            className={styles.heroArtistAvatar}
          />
        ) : (
          <div className={styles.heroArt}>
            <Artwork coverId={data.coverArt} size={600} alt={data.title} />
          </div>
        )}
        <div className={styles.heroInfo}>
          <div className={styles.heroKind}>
            {data.kind === "artist" ? "Artist radio" : "Song radio"}
          </div>
          <h1 className={styles.heroTitle}>{data.title} Radio</h1>
          <div className={styles.heroMeta}>
            {data.kind === "track" && data.artist ? (
              <>
                <span>
                  Based on {data.title} by{" "}
                  {data.artistId ? (
                    <Link to={`/artists/${encodeURIComponent(data.artistId)}`}>
                      {data.artist}
                    </Link>
                  ) : (
                    data.artist
                  )}
                </span>
                <span className={styles.dot} />
              </>
            ) : null}
            <span>
              {songs.length} {songs.length === 1 ? "song" : "songs"}
            </span>
            {total ? (
              <>
                <span className={styles.dot} />
                <span>{formatDuration(total)}</span>
              </>
            ) : null}
          </div>
          <div className={styles.heroActions}>
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              onClick={() => void play()}
              disabled={!songs.length || starting}
            >
              <Play size={15} fill="currentColor" strokeWidth={0} />
              Play
            </button>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => void play({ shuffle: true })}
              disabled={!songs.length || starting}
            >
              <Shuffle size={15} />
              Shuffle
            </button>
            <button
              type="button"
              className={ui.iconBtn}
              onClick={onRefresh}
              aria-label="Generate a new mix"
              title="Generate a new mix"
            >
              <RefreshCw size={16} />
            </button>
          </div>
        </div>
      </div>

      {songs.length ? (
        <TrackList
          songs={songs}
          showAlbum
          showArtwork
          onPlay={(index) => void play({ startIndex: index })}
        />
      ) : (
        <EmptyState
          icon={<Radio size={22} />}
          title="No radio available"
          text="Your server didn't return any similar tracks for this radio."
        />
      )}
    </>
  );
}

export function RadioView() {
  const { kind: rawKind, id } = useParams<{ kind: string; id: string }>();
  const location = useLocation();
  const configured = useConfigured();
  const [refreshNonce, setRefreshNonce] = useState(0);
  const forceRefreshRef = useRef(false);
  const kind: RadioKind | null =
    rawKind === "track" || rawKind === "artist" ? rawKind : null;
  const navState = (location.state ?? null) as RadioNavState | null;

  const state = useAsync<RadioData | null>(async () => {
    if (!configured || !kind || !id) return null;
    const key = `${kind}:${id}`;
    const cached = mixCache.get(key);
    const force = forceRefreshRef.current;
    forceRefreshRef.current = false;
    if (cached && !force) return cached;
    const data = await loadRadio(kind, id, navState);
    mixCache.set(key, data);
    return data;
  }, [kind, id, configured, refreshNonce]);

  if (!configured) return <NotConfigured />;

  return (
    <div className={styles.page}>
      <AsyncContent state={state} loadingLabel="Tuning radio…">
        {(data) =>
          data ? (
            <RadioBody
              data={data}
              onRefresh={() => {
                forceRefreshRef.current = true;
                setRefreshNonce((value) => value + 1);
              }}
            />
          ) : null
        }
      </AsyncContent>
    </div>
  );
}
