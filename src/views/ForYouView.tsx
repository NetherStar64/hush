import {
  Compass,
  Database,
  Heart,
  History,
  Play,
  Radio,
  RefreshCw,
  Shuffle,
  Sparkles,
} from "lucide-react";
import type { ComponentType } from "react";
import { useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";

import { Artwork } from "../components/ui/Artwork";
import { AsyncContent } from "../components/ui/AsyncContent";
import { EmptyState } from "../components/ui/EmptyState";
import { NotConfigured } from "../components/ui/NotConfigured";
import { formatDuration, formatTime } from "../lib/format";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import type { ForYouMode, ForYouResponse } from "../lib/types";
import { useAsync } from "../lib/useAsync";
import { useContextMenu } from "../store/contextMenu";
import { useEmbeddings } from "../store/embeddings";
import { usePlayer } from "../store/player";
import { useToast } from "../store/toast";
import forYouStyles from "../styles/foryou.module.css";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

const MIX_SIZE = 25;

export interface ForYouModeMeta {
  id: ForYouMode;
  label: string;
  description: string;
  icon: ComponentType<{ size?: number }>;
}

export const FOR_YOU_MODES: ForYouModeMeta[] = [
  {
    id: "forYou",
    label: "For You",
    description: "Balanced mix tuned to your rotation, producers, and time of day.",
    icon: Sparkles,
  },
  {
    id: "familiar",
    label: "Familiar",
    description: "Comfort picks, top artists, starred tracks, and tight neighbors.",
    icon: Heart,
  },
  {
    id: "discovery",
    label: "Discovery",
    description: "Unheard tracks, deep cuts, and wider exploration across your library.",
    icon: Compass,
  },
  {
    id: "rediscover",
    label: "Rediscover",
    description: "Favorites you loved before but haven't spun in a while.",
    icon: History,
  },
];

function parseMode(raw: string | null): ForYouMode {
  if (
    raw === "forYou" ||
    raw === "familiar" ||
    raw === "discovery" ||
    raw === "rediscover"
  ) {
    return raw;
  }
  return "forYou";
}

function uniqueCovers(data: ForYouResponse): string[] {
  const seen = new Set<string>();
  const covers: string[] = [];
  for (const item of data.tracks) {
    const id = item.song.coverArt;
    if (id && !seen.has(id)) {
      seen.add(id);
      covers.push(id);
      if (covers.length >= 4) break;
    }
  }
  return covers;
}

function formatSyncedAgo(syncedAt: number): string {
  if (!syncedAt) return "not synced yet";
  const mins = Math.max(0, Math.floor((Date.now() - syncedAt) / 60_000));
  if (mins < 1) return "synced just now";
  if (mins < 60) return `synced ${mins}m ago`;
  const hours = Math.floor(mins / 60);
  return `synced ${hours}h ago`;
}

/** Session cache per mode so navigating away and back keeps the same preview. */
const modeCache = new Map<ForYouMode, ForYouResponse>();

export function ForYouView() {
  const configured = useConfigured();
  const [searchParams, setSearchParams] = useSearchParams();
  const mode = parseMode(searchParams.get("mode"));
  const [refreshNonce, setRefreshNonce] = useState(0);
  const [syncing, setSyncing] = useState(false);
  const [starting, setStarting] = useState(false);
  const forceRefreshRef = useRef(false);
  const forceSyncRef = useRef(false);

  const startForYouRadio = usePlayer((state) => state.startForYouRadio);
  const radioActive = usePlayer((state) => state.radioActive);
  const activeForYouMode = usePlayer((state) => state.forYouMode);
  const currentTrackId = usePlayer((state) => state.track?.id ?? null);
  const openContextMenu = useContextMenu((state) => state.open);

  const mlEmbeddingsEnabled = useEmbeddings((s) => s.mlEmbeddingsEnabled);

  const modeMeta =
    FOR_YOU_MODES.find((item) => item.id === mode) ?? FOR_YOU_MODES[0];

  const state = useAsync<ForYouResponse | null>(async () => {
    if (!configured) return null;
    const force = forceRefreshRef.current;
    const forceSync = forceSyncRef.current;
    forceRefreshRef.current = false;
    forceSyncRef.current = false;
    if (!force && !forceSync) {
      const cached = modeCache.get(mode);
      if (cached) return cached;
    }
    const res = await api.getForYouRadio(
      {
        mode,
        limit: MIX_SIZE,
        localHour: new Date().getHours(),
        seedOffset: Date.now(),
      },
      forceSync,
      mlEmbeddingsEnabled,
    );
    modeCache.set(mode, res);
    return res;
  }, [configured, mode, refreshNonce, mlEmbeddingsEnabled]);

  if (!configured) return <NotConfigured />;

  const selectMode = (next: ForYouMode) => {
    setSearchParams(next === "forYou" ? {} : { mode: next }, { replace: true });
  };

  const refreshMix = () => {
    forceRefreshRef.current = true;
    setRefreshNonce((n) => n + 1);
  };

  const resyncCatalog = async () => {
    if (syncing) return;
    setSyncing(true);
    try {
      const status = await api.syncCatalogCache();
      modeCache.clear();
      forceRefreshRef.current = true;
      setRefreshNonce((n) => n + 1);
      useToast
        .getState()
        .show(`Indexed ${status.catalogSize.toLocaleString()} tracks from your server.`);
    } catch {
      useToast.getState().show("Could not refresh library cache.");
    } finally {
      setSyncing(false);
    }
  };

  const playMix = async (
    data: ForYouResponse,
    options: { startIndex?: number; shuffle?: boolean } = {},
  ) => {
    if (starting || !data.tracks.length) return;
    setStarting(true);
    try {
      const started = await startForYouRadio(
        data.mode,
        data.tracks.map((item) => item.song),
        options,
      );
      if (!started) {
        useToast.getState().show("Could not start For You radio.");
      }
    } finally {
      setStarting(false);
    }
  };

  return (
    <div className={styles.page}>
      <div className={forYouStyles.modeTabs} role="tablist" aria-label="Radio mode">
        {FOR_YOU_MODES.map((item) => {
          const Icon = item.icon;
          const active = item.id === mode;
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`${forYouStyles.modeTab} ${active ? forYouStyles.modeTabActive : ""}`}
              onClick={() => selectMode(item.id)}
            >
              <Icon size={14} />
              {item.label}
            </button>
          );
        })}
      </div>

      <AsyncContent state={state} loadingLabel="Tuning your personal radio…">
        {(data) => {
          if (!data) return null;
          const covers = uniqueCovers(data);
          const totalDuration = data.tracks.reduce(
            (sum, item) => sum + (item.song.duration ?? 0),
            0,
          );
          const isLive = radioActive && activeForYouMode === data.mode;

          return (
            <>
              <div className={styles.hero}>
                {covers.length >= 4 ? (
                  <div className={forYouStyles.collage} aria-hidden="true">
                    {covers.map((coverId) => (
                      <div key={coverId} className={forYouStyles.collageCell}>
                        <Artwork coverId={coverId} size={300} alt="" />
                      </div>
                    ))}
                  </div>
                ) : covers.length > 0 ? (
                  <div className={forYouStyles.collageSingle}>
                    <Artwork coverId={covers[0]} size={600} alt={modeMeta.label} />
                  </div>
                ) : (
                  <div className={forYouStyles.collageSingle}>
                    <Radio size={40} />
                  </div>
                )}

                <div className={styles.heroInfo}>
                  <div className={styles.heroKind}>
                    <span>Personal auto radio</span>
                    {isLive ? (
                      <>
                        {" · "}
                        <span className={forYouStyles.livePill}>
                          <span className={forYouStyles.liveDot} />
                          Live
                        </span>
                      </>
                    ) : null}
                  </div>
                  <h1 className={styles.heroTitle}>{modeMeta.label} Radio</h1>
                  <div className={styles.heroMeta}>
                    <span>{data.subtitle}</span>
                    {data.tracks.length ? (
                      <>
                        <span className={styles.dot} />
                        <span>{data.tracks.length} tracks queued per batch</span>
                      </>
                    ) : null}
                    {totalDuration ? (
                      <>
                        <span className={styles.dot} />
                        <span>{formatDuration(totalDuration)}</span>
                      </>
                    ) : null}
                  </div>

                  <div className={styles.heroActions}>
                    <button
                      type="button"
                      className={`${ui.button} ${ui.primary}`}
                      onClick={() => void playMix(data)}
                      disabled={!data.tracks.length || starting}
                    >
                      <Play size={15} fill="currentColor" strokeWidth={0} />
                      {isLive ? "Restart radio" : "Start radio"}
                    </button>
                    <button
                      type="button"
                      className={`${ui.button} ${ui.ghost}`}
                      onClick={() => void playMix(data, { shuffle: true })}
                      disabled={!data.tracks.length || starting}
                    >
                      <Shuffle size={15} />
                      Shuffle
                    </button>
                    <button
                      type="button"
                      className={ui.iconBtn}
                      onClick={refreshMix}
                      aria-label="Generate a fresh mix"
                      title="Generate a fresh mix"
                    >
                      <RefreshCw size={16} />
                    </button>
                  </div>

                  <div className={forYouStyles.syncMeta}>
                    <span>
                      {data.catalogSize.toLocaleString()} library tracks indexed ·{" "}
                      {formatSyncedAgo(data.syncedAt)}
                    </span>
                    <button
                      type="button"
                      className={forYouStyles.syncBtn}
                      onClick={() => void resyncCatalog()}
                      disabled={syncing}
                    >
                      <Database size={12} />
                      {syncing ? "Syncing…" : "Re-sync library"}
                    </button>
                  </div>
                </div>
              </div>

              {data.tracks.length ? (
                <div className={forYouStyles.trackTable}>
                  {data.tracks.map((item, index) => {
                    const isCurrent = item.song.id === currentTrackId;
                    return (
                      <button
                        key={item.song.id}
                        type="button"
                        className={`${forYouStyles.trackRow} ${
                          isCurrent ? forYouStyles.trackRowActive : ""
                        }`}
                        onClick={() => void playMix(data, { startIndex: index })}
                        onContextMenu={(event) => {
                          event.preventDefault();
                          openContextMenu(item.song, event.clientX, event.clientY);
                        }}
                      >
                        <span className={forYouStyles.trackNum}>{index + 1}</span>
                        <span className={forYouStyles.trackArt}>
                          <Artwork
                            coverId={item.song.coverArt}
                            size={120}
                            alt={item.song.title}
                          />
                        </span>
                        <span className={forYouStyles.trackMain}>
                          <span className={forYouStyles.trackTitle}>
                            {item.song.title}
                          </span>
                          <span className={forYouStyles.trackArtist}>
                            {[item.song.artist, item.song.album]
                              .filter(Boolean)
                              .join(" · ")}
                          </span>
                        </span>
                        <span className={forYouStyles.trackReason}>
                          {item.reason}
                        </span>
                        <span className={forYouStyles.trackDuration}>
                          {item.song.duration ? formatTime(item.song.duration) : ""}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ) : (
                <EmptyState
                  icon={<Radio size={22} />}
                  title="Nothing to tune yet"
                  text="Your server didn't return any tracks for your personal radio."
                />
              )}
            </>
          );
        }}
      </AsyncContent>
    </div>
  );
}
