import {
  Disc3,
  FileText,
  Heart,
  Home,
  HardDrive,
  ListMusic,
  Mic2,
  Maximize2,
  Music,
  PictureInPicture2,
  Play,
  Repeat,
  Search,
  Settings,
  Shuffle,
  Sparkles,
  SkipBack,
  SkipForward,
  Users,
  Volume2,
  VolumeX,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { useNavigate } from "react-router-dom";

import { formatDuration } from "../../lib/format";
import { useConfigured } from "../../lib/hooks";
import { api } from "../../lib/ipc";
import type { Album, Artist, Playlist, Song } from "../../lib/types";
import { useDebounced } from "../../lib/useAsync";
import { usePlayer } from "../../store/player";
import styles from "../../styles/command-palette.module.css";
import { Artwork } from "./Artwork";

interface PaletteItem {
  id: string;
  section: string;
  title: string;
  subtitle?: string;
  meta?: string;
  icon?: ReactNode;
  coverArt?: string;
  keywords?: string;
  run: () => void;
}

export function CommandPalette() {
  const navigate = useNavigate();
  const configured = useConfigured();

  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [searching, setSearching] = useState(false);
  const [songs, setSongs] = useState<Song[]>([]);
  const [albums, setAlbums] = useState<Album[]>([]);
  const [artists, setArtists] = useState<Artist[]>([]);
  const [playlists, setPlaylists] = useState<Playlist[]>([]);

  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const searchReqRef = useRef(0);

  const debounced = useDebounced(query.trim(), 200);

  const close = useCallback(() => {
    setOpen(false);
    setQuery("");
    setActiveIndex(0);
    setSongs([]);
    setAlbums([]);
    setArtists([]);
  }, []);

  // Global Ctrl+K / Cmd+K shortcut.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOpen((prev) => {
          if (prev) {
            setQuery("");
            setActiveIndex(0);
            return false;
          }
          return true;
        });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // The titlebar search pill opens the same palette.
  useEffect(() => {
    const onOpen = () => setOpen(true);
    window.addEventListener("hush://open-command-palette", onOpen);
    return () =>
      window.removeEventListener("hush://open-command-palette", onOpen);
  }, []);

  // Focus input and load playlists when opened.
  useEffect(() => {
    if (!open) return;
    requestAnimationFrame(() => inputRef.current?.focus());
    if (!configured) return;
    let alive = true;
    api
      .getPlaylists()
      .then((list) => {
        if (alive) setPlaylists(list);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [open, configured]);

  // Debounced server search for songs, albums, artists.
  useEffect(() => {
    if (!open || !configured || debounced.length < 2) {
      setSongs([]);
      setAlbums([]);
      setArtists([]);
      setSearching(false);
      return;
    }
    const reqId = ++searchReqRef.current;
    setSearching(true);
    api
      .search(debounced)
      .then((res) => {
        if (searchReqRef.current !== reqId) return;
        setSongs(res.songs.slice(0, 6));
        setAlbums(res.albums.slice(0, 4));
        setArtists(res.artists.slice(0, 4));
      })
      .catch(() => {
        if (searchReqRef.current !== reqId) return;
        setSongs([]);
        setAlbums([]);
        setArtists([]);
      })
      .finally(() => {
        if (searchReqRef.current === reqId) setSearching(false);
      });
  }, [open, configured, debounced]);

  const actions = useMemo<PaletteItem[]>(() => {
    const player = usePlayer.getState();
    const go = (path: string) => () => {
      navigate(path);
      close();
    };
    return [
      {
        id: "act:toggle",
        section: "Actions",
        title: player.status === "playing" ? "Pause playback" : "Play / Resume",
        keywords: "play pause toggle music",
        icon: <Play size={15} />,
        run: () => {
          usePlayer.getState().toggle();
          close();
        },
      },
      {
        id: "act:next",
        section: "Actions",
        title: "Next track",
        keywords: "skip forward next",
        icon: <SkipForward size={15} />,
        run: () => {
          usePlayer.getState().next();
          close();
        },
      },
      {
        id: "act:prev",
        section: "Actions",
        title: "Previous track",
        keywords: "back previous",
        icon: <SkipBack size={15} />,
        run: () => {
          usePlayer.getState().prev();
          close();
        },
      },
      {
        id: "act:shuffle",
        section: "Actions",
        title: "Toggle shuffle",
        keywords: "shuffle random",
        icon: <Shuffle size={15} />,
        run: () => {
          const p = usePlayer.getState();
          p.setShuffle(!p.shuffle);
          close();
        },
      },
      {
        id: "act:repeat",
        section: "Actions",
        title: "Cycle repeat mode",
        keywords: "repeat loop",
        icon: <Repeat size={15} />,
        run: () => {
          usePlayer.getState().cycleRepeat();
          close();
        },
      },
      {
        id: "act:mute",
        section: "Actions",
        title: "Toggle mute",
        keywords: "mute sound volume",
        icon: player.muted ? <VolumeX size={15} /> : <Volume2 size={15} />,
        run: () => {
          usePlayer.getState().toggleMute();
          close();
        },
      },
      {
        id: "act:mini-player",
        section: "Actions",
        title: "Toggle mini player",
        keywords: "mini compact window always on top",
        icon: <PictureInPicture2 size={15} />,
        run: () => {
          void api.toggleMiniPlayer();
          close();
        },
      },
      {
        id: "act:fullscreen",
        section: "Actions",
        title: "Toggle Fullscreen",
        keywords:
          "fullscreen ambient lyrics cozy cinema visualizer now playing",
        icon: <Maximize2 size={15} />,
        run: () => {
          const p = usePlayer.getState();
          p.setNowPlayingOpen(!p.nowPlayingOpen);
          close();
        },
      },
      {
        id: "act:queue",
        section: "Actions",
        title: "Toggle Queue panel",
        keywords: "queue up next",
        icon: <ListMusic size={15} />,
        run: () => {
          const p = usePlayer.getState();
          p.setQueueOpen(!p.queueOpen);
          close();
        },
      },
      {
        id: "nav:home",
        section: "Navigate",
        title: "Home",
        icon: <Home size={15} />,
        run: go("/"),
      },
      {
        id: "nav:rewind",
        section: "Navigate",
        title: "Rewind",
        keywords: "wrapped replay year stats top artists tracks",
        icon: <Sparkles size={15} />,
        run: go("/rewind"),
      },
      {
        id: "nav:songs",
        section: "Navigate",
        title: "Songs",
        icon: <Music size={15} />,
        run: go("/songs"),
      },
      {
        id: "nav:albums",
        section: "Navigate",
        title: "Albums",
        icon: <Disc3 size={15} />,
        run: go("/albums"),
      },
      {
        id: "nav:artists",
        section: "Navigate",
        title: "Artists",
        icon: <Mic2 size={15} />,
        run: go("/artists"),
      },
      {
        id: "nav:offline",
        section: "Navigate",
        title: "Offline downloads",
        keywords: "downloads local music no network",
        icon: <HardDrive size={15} />,
        run: go("/offline"),
      },
      {
        id: "nav:playlists",
        section: "Navigate",
        title: "Playlists",
        icon: <ListMusic size={15} />,
        run: go("/playlists"),
      },
      {
        id: "nav:liked",
        section: "Navigate",
        title: "Liked Songs",
        keywords: "starred favorites",
        icon: <Heart size={15} />,
        run: go("/liked"),
      },
      {
        id: "nav:lyrics",
        section: "Navigate",
        title: "Lyrics",
        icon: <FileText size={15} />,
        run: go("/lyrics"),
      },
      {
        id: "nav:together",
        section: "Navigate",
        title: "Listen Together",
        keywords: "jam session room sync",
        icon: <Users size={15} />,
        run: go("/together"),
      },
      {
        id: "nav:settings",
        section: "Navigate",
        title: "Settings",
        keywords: "preferences config audio",
        icon: <Settings size={15} />,
        run: go("/settings"),
      },
    ];
  }, [navigate, close, open]);

  const items = useMemo<PaletteItem[]>(() => {
    const q = query.trim().toLowerCase();
    const out: PaletteItem[] = [];

    if (q.length >= 2) {
      for (const song of songs) {
        out.push({
          id: `song:${song.id}`,
          section: "Songs",
          title: song.title,
          subtitle: [song.artist, song.album].filter(Boolean).join(" · "),
          meta: song.duration ? formatDuration(song.duration) : undefined,
          coverArt: song.coverArt,
          run: () => {
            usePlayer.getState().playSongs([song], 0);
            close();
          },
        });
      }
      for (const album of albums) {
        out.push({
          id: `album:${album.id}`,
          section: "Albums",
          title: album.name,
          subtitle: album.artist,
          meta: album.year ? String(album.year) : undefined,
          coverArt: album.coverArt,
          run: () => {
            navigate(`/albums/${encodeURIComponent(album.id)}`);
            close();
          },
        });
      }
      for (const artist of artists) {
        out.push({
          id: `artist:${artist.id}`,
          section: "Artists",
          title: artist.name,
          subtitle:
            artist.albumCount != null
              ? `${artist.albumCount} ${artist.albumCount === 1 ? "album" : "albums"}`
              : undefined,
          icon: <Mic2 size={15} />,
          run: () => {
            navigate(`/artists/${encodeURIComponent(artist.id)}`);
            close();
          },
        });
      }
    }

    const matchedPlaylists = q
      ? playlists.filter((p) => p.name.toLowerCase().includes(q)).slice(0, 4)
      : [];
    for (const pl of matchedPlaylists) {
      out.push({
        id: `playlist:${pl.id}`,
        section: "Playlists",
        title: pl.name,
        subtitle:
          pl.songCount != null
            ? `${pl.songCount} ${pl.songCount === 1 ? "song" : "songs"}`
            : undefined,
        icon: <ListMusic size={15} />,
        run: () => {
          navigate(`/playlists/${encodeURIComponent(pl.id)}`);
          close();
        },
      });
    }

    const matchedActions = q
      ? actions.filter(
          (item) =>
            item.title.toLowerCase().includes(q) ||
            (item.keywords?.toLowerCase().includes(q) ?? false),
        )
      : actions;
    out.push(...matchedActions);

    return out;
  }, [query, songs, albums, artists, playlists, actions, navigate, close]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query, items.length]);

  useEffect(() => {
    if (!open) return;
    const el = listRef.current?.querySelector<HTMLElement>(
      `[data-palette-index="${activeIndex}"]`,
    );
    el?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open]);

  if (!open) return null;

  const handleKeyDown = (event: React.KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      if (items.length) setActiveIndex((i) => (i + 1) % items.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (items.length) {
        setActiveIndex((i) => (i - 1 + items.length) % items.length);
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      items[activeIndex]?.run();
    }
  };

  let lastSection = "";

  return (
    <div
      className={styles.overlay}
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div
        className={styles.panel}
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onKeyDown={handleKeyDown}
      >
        <div className={styles.inputRow}>
          <Search size={16} />
          <input
            ref={inputRef}
            className={styles.input}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search songs, albums, artists, playlists, or commands…"
            spellCheck={false}
          />
          <span className={styles.kbd}>ESC</span>
        </div>

        <div className={styles.list} ref={listRef}>
          {!items.length ? (
            <div className={styles.empty}>
              {searching ? "Searching…" : "No matching results."}
            </div>
          ) : (
            items.map((item, idx) => {
              const showSection = item.section !== lastSection;
              lastSection = item.section;
              return (
                <div key={item.id}>
                  {showSection ? (
                    <div className={styles.section}>{item.section}</div>
                  ) : null}
                  <button
                    type="button"
                    data-palette-index={idx}
                    className={`${styles.item} ${idx === activeIndex ? styles.itemActive : ""}`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={item.run}
                  >
                    {item.coverArt ? (
                      <Artwork
                        coverId={item.coverArt}
                        size={56}
                        rounded="sm"
                        style={{ width: 28, height: 28, flexShrink: 0 }}
                      />
                    ) : (
                      <span className={styles.itemIcon}>{item.icon}</span>
                    )}
                    <span className={styles.itemText}>
                      <span className={styles.itemTitle}>{item.title}</span>
                      {item.subtitle ? (
                        <span className={styles.itemSub}>{item.subtitle}</span>
                      ) : null}
                    </span>
                    {item.meta ? (
                      <span className={styles.itemMeta}>{item.meta}</span>
                    ) : null}
                  </button>
                </div>
              );
            })
          )}
        </div>

        <div className={styles.footer}>
          <div className={styles.footerHints}>
            <span>↑↓ Navigate</span>
            <span>↵ Select</span>
            <span>Esc Close</span>
          </div>
          <span>Ctrl+K</span>
        </div>
      </div>
    </div>
  );
}
