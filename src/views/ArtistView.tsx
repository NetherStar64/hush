import { Radio } from "lucide-react";
import { useState } from "react";
import { useParams } from "react-router-dom";

import { AlbumCard } from "../components/library/AlbumCard";
import { ArtistAvatar } from "../components/ui/ArtistAvatar";
import { AsyncContent } from "../components/ui/AsyncContent";
import { EmptyState } from "../components/ui/EmptyState";
import { NotConfigured } from "../components/ui/NotConfigured";
import { CardSkeletonGrid } from "../components/ui/States";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import type { ArtistDetail } from "../lib/types";
import { useCachedAsync } from "../lib/useAsync";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

function ArtistBody({ detail }: { detail: ArtistDetail }) {
  const { artist, albums } = detail;
  const startRadioQueue = usePlayer((state) => state.startRadio);
  const [startingRadio, setStartingRadio] = useState(false);

  const startArtistRadio = async () => {
    if (startingRadio) return;
    setStartingRadio(true);
    try {
      const mix = await api.getSimilarSongs(artist.id, 30);
      if (!mix.length) {
        useToast.getState().show("No similar songs found.");
        return;
      }
      const started = await startRadioQueue(mix[0], mix.slice(1));
      if (started) {
        useToast.getState().show(`Started ${artist.name} radio`);
      } else {
        useToast.getState().show("No similar tracks found for this artist.");
      }
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      setStartingRadio(false);
    }
  };

  return (
    <>
      <div className={styles.hero}>
        <ArtistAvatar
          artistId={artist.id}
          name={artist.name}
          serverUrl={artist.artistImageUrl}
          className={styles.heroArtistAvatar}
        />
        <div className={styles.heroInfo}>
          <div className={styles.heroKind}>Artist</div>
          <h1 className={styles.heroTitle}>{artist.name}</h1>
          <div className={styles.heroMeta}>
            <span>
              {albums.length} {albums.length === 1 ? "album" : "albums"}
            </span>
          </div>
          <div className={styles.heroActions}>
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              onClick={() => void startArtistRadio()}
              disabled={startingRadio}
            >
              <Radio size={15} />
              {startingRadio ? "Starting radio…" : "Start radio"}
            </button>
          </div>
        </div>
      </div>

      {albums.length ? (
        <div className={`${styles.grid} ${styles.gridWide}`}>
          {albums.map((album, index) => (
            <div
              key={album.id}
              className={styles.gridItem}
              style={{
                animationDelay: `${Math.min(index * 25, 420)}ms`,
              }}
            >
              <AlbumCard album={album} />
            </div>
          ))}
        </div>
      ) : (
        <EmptyState title="No albums" text="No albums were found." />
      )}
    </>
  );
}

export function ArtistView() {
  const { id } = useParams<{ id: string }>();
  const configured = useConfigured();

  const state = useCachedAsync<ArtistDetail | null>(
    configured && id ? `artist:detail:${id}` : null,
    () =>
      configured && id ? api.getArtist(id) : Promise.resolve(null),
    [id, configured],
  );

  if (!configured) return <NotConfigured />;

  return (
    <div className={styles.page}>
      <AsyncContent
        state={state}
        skeleton={<CardSkeletonGrid count={8} />}
        loadingLabel="Loading artist…"
      >
        {(detail) => (detail ? <ArtistBody detail={detail} /> : null)}
      </AsyncContent>
    </div>
  );
}
