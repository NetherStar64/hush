import {
  ChevronLeft,
  Disc3,
  Download,
  FileText,
  Info,
  ListPlus,
  Play,
  Plus,
  Radio,
  SkipForward,
  Star,
  Trash2,
  User,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";

import { api } from "../../lib/ipc";
import { radioPath, type RadioNavState } from "../../lib/radio";
import { songToTrack } from "../../lib/track";
import type { Playlist, Song } from "../../lib/types";
import { usePresence } from "../../lib/usePresence";
import {
  useContextMenu,
  type ContextMenuPlaylistContext,
} from "../../store/contextMenu";
import { useInspector } from "../../store/inspector";
import { useLibrary } from "../../store/library";
import { useOffline } from "../../store/offline";
import { usePlayer } from "../../store/player";
import { useSession } from "../../store/session";
import { useToast } from "../../store/toast";
import ui from "../../styles/ui.module.css";
import { PromptDialog } from "./Dialog";
import { StarRating } from "./StarRating";

export function SongContextMenu() {
  const contextSong = useContextMenu((state) => state.song);
  const contextPlaylist = useContextMenu((state) => state.playlist);
  const x = useContextMenu((state) => state.x);
  const y = useContextMenu((state) => state.y);
  const close = useContextMenu((state) => state.close);
  const playSongs = usePlayer((state) => state.playSongs);
  const playNext = usePlayer((state) => state.playNext);
  const addToQueue = usePlayer((state) => state.addToQueue);
  const session = useSession((state) => state.snapshot);
  const sessionQueueAdd = useSession((state) => state.queueAdd);
  const isJamGuest =
    session?.role === "guest" &&
    session.connected &&
    session.guestQueueEnabled !== false;
  const navigate = useNavigate();
  const ref = useRef<HTMLDivElement>(null);
  const lastMenuRef = useRef<{
    song: Song;
    playlist: ContextMenuPlaylistContext | null;
  } | null>(null);
  if (contextSong) {
    lastMenuRef.current = { song: contextSong, playlist: contextPlaylist };
  }
  const shownMenu = contextSong
    ? { song: contextSong, playlist: contextPlaylist }
    : lastMenuRef.current;
  const { mounted, closing } = usePresence(Boolean(contextSong), 100);
  const starred = useLibrary((state) =>
    shownMenu
      ? state.isStarred("song", shownMenu.song.id, shownMenu.song.starred)
      : false,
  );
  const toggleStar = useLibrary((state) => state.toggleStar);
  const rating = useLibrary((state) =>
    shownMenu
      ? state.getRating("song", shownMenu.song.id, shownMenu.song.userRating)
      : 0,
  );
  const setRating = useLibrary((state) => state.setRating);
  const offlineTracks = useOffline((state) => state.tracks);
  const downloadOffline = useOffline((state) => state.download);
  const removeOffline = useOffline((state) => state.remove);

  const [view, setView] = useState<"main" | "playlists">("main");
  const [playlists, setPlaylists] = useState<Playlist[] | null>(null);
  const [loadingPlaylists, setLoadingPlaylists] = useState(false);
  const [promptOpen, setPromptOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const playlistsReqRef = useRef(0);

  useEffect(() => {
    if (!contextSong) return;
    playlistsReqRef.current += 1;
    setView("main");
    setPlaylists(null);
    setLoadingPlaylists(false);
    setPromptOpen(false);
    setBusy(false);
  }, [contextSong?.id]);

  useEffect(() => {
    if (!contextSong || promptOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (ref.current && !ref.current.contains(event.target as Node)) close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("blur", close);
    };
  }, [contextSong, promptOpen, close]);

  const openPlaylists = () => {
    setView("playlists");
    if (playlists === null && !loadingPlaylists) {
      const reqId = ++playlistsReqRef.current;
      setLoadingPlaylists(true);
      api
        .getPlaylists()
        .then((list) => {
          if (playlistsReqRef.current === reqId) setPlaylists(list);
        })
        .catch(() => {
          if (playlistsReqRef.current === reqId) setPlaylists([]);
        })
        .finally(() => {
          if (playlistsReqRef.current === reqId) setLoadingPlaylists(false);
        });
    }
  };

  const addToPlaylist = async (target: Playlist) => {
    if (!contextSong || busy) return;
    setBusy(true);
    try {
      await api.updatePlaylist(target.id, { songIdsToAdd: [contextSong.id] });
      useToast.getState().show(`Added to ${target.name || "playlist"}`);
      close();
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const createAndAdd = async (name: string) => {
    if (!contextSong || busy) return;
    setBusy(true);
    try {
      await api.createPlaylist(name, [contextSong.id]);
      useToast.getState().show(`Created “${name}”`);
      setPromptOpen(false);
      close();
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const removeFromPlaylist = async () => {
    if (!contextPlaylist || busy) return;
    setBusy(true);
    try {
      await api.updatePlaylist(contextPlaylist.playlistId, {
        songIndexesToRemove: [contextPlaylist.index],
      });
      useToast.getState().show("Removed from playlist");
      contextPlaylist.onChanged?.();
      close();
    } catch (err) {
      usePlayer.getState().reportError(String(err));
    } finally {
      setBusy(false);
    }
  };

  if (!mounted || !shownMenu) return null;

  const song = shownMenu.song;
  const playlist = shownMenu.playlist;
  const isDownloaded = offlineTracks.some((track) => track.id === song.id);
  const left = Math.max(8, Math.min(x, window.innerWidth - 250));
  const top = Math.max(8, Math.min(y, window.innerHeight - 430));

  return (
    <>
      <div
        ref={ref}
        className={`${ui.menu} ${closing ? ui.menuClosing : ""}`}
        style={{ left, top }}
        role="menu"
        onContextMenu={(event) => event.preventDefault()}
      >
        {view === "main" ? (
          <>
            <div className={ui.menuHeader}>{song.title || "Track"}</div>

            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                playSongs([song], 0);
                close();
              }}
            >
              <Play size={15} />
              Play
            </button>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                if (isJamGuest) {
                  const target = song;
                  close();
                  void sessionQueueAdd(target, true)
                    .then(() =>
                      useToast
                        .getState()
                        .show(`Queued next in Jam: ${target.title}`),
                    )
                    .catch((err: unknown) =>
                      usePlayer.getState().reportError(String(err)),
                    );
                } else {
                  playNext(song);
                  close();
                }
              }}
            >
              <SkipForward size={15} />
              {isJamGuest ? "Play next in Jam" : "Play next"}
            </button>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                if (isJamGuest) {
                  const target = song;
                  close();
                  void sessionQueueAdd(target, false)
                    .then(() =>
                      useToast
                        .getState()
                        .show(`Added to Jam queue: ${target.title}`),
                    )
                    .catch((err: unknown) =>
                      usePlayer.getState().reportError(String(err)),
                    );
                } else {
                  addToQueue(song);
                  close();
                }
              }}
            >
              <Plus size={15} />
              {isJamGuest ? "Add to Jam queue" : "Add to queue"}
            </button>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                if (isDownloaded) void removeOffline(song.id);
                else void downloadOffline(songToTrack(song));
                close();
              }}
            >
              {isDownloaded ? <Trash2 size={15} /> : <Download size={15} />}
              {isDownloaded ? "Remove download" : "Download for offline"}
            </button>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                const state: RadioNavState = { seed: song };
                navigate(radioPath("track", song.id), { state });
                close();
              }}
            >
              <Radio size={15} />
              Go to song radio
            </button>
            <button
              type="button"
              className={ui.menuItem}
              onClick={openPlaylists}
            >
              <ListPlus size={15} />
              Add to playlist
            </button>
            <div className={ui.menuRating}>
              <Star size={15} />
              <span>Rating</span>
              <StarRating
                className={ui.menuStars}
                value={rating}
                onChange={(next) => setRating("song", song.id, next, rating)}
                label="Song"
                size={16}
              />
            </div>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                toggleStar("song", song.id, starred);
                close();
              }}
            >
              <Star size={15} fill={starred ? "currentColor" : "none"} />
              {starred ? "Remove from favorites" : "Add to favorites"}
            </button>

            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                useInspector.getState().openTrack(song.id, song);
                close();
              }}
            >
              <Info size={15} />
              Track info &amp; credits
            </button>

            <button
              type="button"
              className={ui.menuItem}
              onClick={() => {
                navigate(`/lyrics/${song.id}`);
                close();
              }}
            >
              <FileText size={15} />
              Edit lyrics
            </button>

            {playlist ? (
              <button
                type="button"
                className={`${ui.menuItem} ${ui.menuDanger}`}
                onClick={() => void removeFromPlaylist()}
                disabled={busy}
              >
                <Trash2 size={15} />
                Remove from this playlist
              </button>
            ) : null}

            {song.albumId || song.artistId ? (
              <div className={ui.menuDivider} />
            ) : null}

            {song.albumId ? (
              <button
                type="button"
                className={ui.menuItem}
                onClick={() => {
                  navigate(`/albums/${song.albumId}`);
                  close();
                }}
              >
                <Disc3 size={15} />
                Go to album
              </button>
            ) : null}
            {song.artistId ? (
              <button
                type="button"
                className={ui.menuItem}
                onClick={() => {
                  navigate(`/artists/${song.artistId}`);
                  close();
                }}
              >
                <User size={15} />
                Go to artist
              </button>
            ) : null}
          </>
        ) : (
          <>
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => setView("main")}
            >
              <ChevronLeft size={15} />
              Back
            </button>
            <div className={ui.menuHeader}>Add to playlist</div>
            {loadingPlaylists ? (
              <div className={ui.menuNote}>Loading…</div>
            ) : null}
            {playlists?.map((item) => (
              <button
                key={item.id}
                type="button"
                className={ui.menuItem}
                disabled={busy}
                onClick={() => void addToPlaylist(item)}
              >
                <ListPlus size={15} />
                {item.name || "Playlist"}
              </button>
            ))}
            {playlists && !playlists.length ? (
              <div className={ui.menuNote}>No playlists yet.</div>
            ) : null}
            <div className={ui.menuDivider} />
            <button
              type="button"
              className={ui.menuItem}
              onClick={() => setPromptOpen(true)}
            >
              <Plus size={15} />
              New playlist…
            </button>
          </>
        )}
      </div>

      <PromptDialog
        open={promptOpen}
        title="New playlist"
        label="Playlist name"
        placeholder="My playlist"
        confirmLabel="Create"
        busy={busy}
        onConfirm={(name) => void createAndAdd(name)}
        onCancel={() => setPromptOpen(false)}
      />
    </>
  );
}
