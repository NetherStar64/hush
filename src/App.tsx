import { AlertCircle, X } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { HashRouter, Route, Routes, useLocation } from "react-router-dom";

import { PlayerBar } from "./components/PlayerBar";
import { QueuePanel } from "./components/QueuePanel";
import { Sidebar } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";
import { Artwork } from "./components/ui/Artwork";
import { CommandPalette } from "./components/ui/CommandPalette";
import { JamReactionsOverlay } from "./components/ui/JamReactions";
import { SongContextMenu } from "./components/ui/SongContextMenu";
import { Loading } from "./components/ui/States";
import { ToastHost } from "./components/ui/ToastHost";
import { UpdateDialog } from "./components/ui/UpdateDialog";
import { WindowResizeHandles } from "./components/ui/WindowResizeHandles";
import { dataCache } from "./lib/cache";
import { api, subscribePlayerEvents } from "./lib/ipc";
import { initPowerManagement } from "./lib/power";
import {
  VOLUME_FINE_STEP_DB,
  VOLUME_KEY_STEP_DB,
  stepVolumeByDb,
} from "./lib/volume";
import { setSpectrumBands } from "./lib/spectrum";
import type { RepeatMode } from "./lib/types";
import { useEqModal } from "./store/eq";
import { useInspector } from "./store/inspector";
import { useOffline } from "./store/offline";
import { usePlayer } from "./store/player";
import { useSession } from "./store/session";
import { isConfigured, useSettings } from "./store/settings";
import { useToast } from "./store/toast";
import { useUpdater } from "./store/updater";
import styles from "./styles/layout.module.css";
import ui from "./styles/ui.module.css";

const LYRICS_VISIBLE_KEY = "hush.fullscreen.lyrics";

const NowPlaying = lazy(() =>
  import("./components/NowPlaying").then((module) => ({
    default: module.NowPlaying,
  })),
);
const EqualizerModal = lazy(() =>
  import("./components/ui/EqualizerModal").then((module) => ({
    default: module.EqualizerModal,
  })),
);
const MetadataInspector = lazy(() =>
  import("./components/ui/MetadataInspector").then((module) => ({
    default: module.MetadataInspector,
  })),
);

const Home = lazy(() =>
  import("./views/Home").then((module) => ({ default: module.Home })),
);
const ForYouView = lazy(() =>
  import("./views/ForYouView").then((module) => ({
    default: module.ForYouView,
  })),
);
const SongsView = lazy(() =>
  import("./views/SongsView").then((module) => ({ default: module.SongsView })),
);
const TogetherView = lazy(() =>
  import("./views/TogetherView").then((module) => ({
    default: module.TogetherView,
  })),
);
const RewindView = lazy(() =>
  import("./views/RewindView").then((module) => ({
    default: module.RewindView,
  })),
);
const ArtistsView = lazy(() =>
  import("./views/ArtistsView").then((module) => ({
    default: module.ArtistsView,
  })),
);
const ArtistView = lazy(() =>
  import("./views/ArtistView").then((module) => ({ default: module.ArtistView })),
);
const AlbumsView = lazy(() =>
  import("./views/AlbumsView").then((module) => ({ default: module.AlbumsView })),
);
const OfflineView = lazy(() =>
  import("./views/OfflineView").then((module) => ({ default: module.OfflineView })),
);
const AlbumView = lazy(() =>
  import("./views/AlbumView").then((module) => ({ default: module.AlbumView })),
);
const GenresView = lazy(() =>
  import("./views/GenresView").then((module) => ({
    default: module.GenresView,
  })),
);
const GenreView = lazy(() =>
  import("./views/GenreView").then((module) => ({ default: module.GenreView })),
);
const PlaylistsView = lazy(() =>
  import("./views/PlaylistsView").then((module) => ({
    default: module.PlaylistsView,
  })),
);
const PlaylistView = lazy(() =>
  import("./views/PlaylistView").then((module) => ({
    default: module.PlaylistView,
  })),
);
const LikedView = lazy(() =>
  import("./views/LikedView").then((module) => ({ default: module.LikedView })),
);
const RadioView = lazy(() =>
  import("./views/RadioView").then((module) => ({ default: module.RadioView })),
);
const LyricsView = lazy(() =>
  import("./views/LyricsView").then((module) => ({ default: module.LyricsView })),
);
const LyricsEditorView = lazy(() =>
  import("./views/LyricsEditorView").then((module) => ({
    default: module.LyricsEditorView,
  })),
);
const SettingsView = lazy(() =>
  import("./views/SettingsView").then((module) => ({
    default: module.SettingsView,
  })),
);

function parseNumber(value: string | undefined): number {
  const parsed = Number.parseFloat(value ?? "");
  return Number.isFinite(parsed) ? parsed : 0;
}

function handleUiCommand(action: string, value?: string) {
  const player = usePlayer.getState();
  switch (action) {
    case "playPause":
      player.toggle();
      break;
    case "play":
      player.play();
      break;
    case "pause":
      player.pause();
      break;
    case "stop":
      player.stop();
      break;
    case "next":
      player.next();
      break;
    case "previous":
      player.prev();
      break;
    case "seekBy":
      player.seekRelative(parseNumber(value));
      break;
    case "seekTo":
      player.seek(parseNumber(value));
      break;
    case "setVolume":
      player.setVolume(parseNumber(value));
      break;
    case "setShuffle":
      player.setShuffle(value === "true");
      break;
    case "setRepeat":
      if (value === "off" || value === "one" || value === "all") {
        player.setRepeat(value as RepeatMode);
      }
      break;
    case "openNowPlaying":
      player.setNowPlayingOpen(true);
      break;
    case "openQueue":
      player.setNowPlayingOpen(false);
      player.setQueueOpen(true);
      break;
    case "openLyrics":
      try {
        localStorage.setItem(LYRICS_VISIBLE_KEY, "1");
      } catch {
        // Storage can be unavailable in private/locked-down contexts.
      }
      player.setNowPlayingOpen(true);
      window.dispatchEvent(new CustomEvent("hush://show-lyrics"));
      break;
    default:
      break;
  }
}

function useAppBootstrap() {
  const loadSettings = useSettings((state) => state.load);
  const initPlayer = usePlayer((state) => state.init);
  const restoreSession = usePlayer((state) => state.restoreSession);
  const loadSession = useSession((state) => state.load);
  const loadOffline = useOffline((state) => state.load);
  const loaded = useSettings((state) => state.loaded);
  const loadVersion = useUpdater((state) => state.loadVersion);

  useEffect(() => {
    async function boot() {
      await loadSettings();
      const configured = isConfigured(useSettings.getState().settings);
      const playerReady = initPlayer().then(() =>
        configured ? restoreSession() : undefined,
      );
      await Promise.all([playerReady, loadSession(), loadOffline()]);
    }
    void boot();
  }, [loadSettings, initPlayer, loadSession, loadOffline, restoreSession]);

  useEffect(() => {
    void loadVersion();
  }, [loadVersion]);

  // Once the app is loaded and configured, gently warm the caches for the
  // most common library views in the background. This keeps the first visit
  // to Albums/Artists/Songs snappy without blocking startup or playback.
  useEffect(() => {
    if (!loaded) return;
    if (!isConfigured(useSettings.getState().settings)) return;

    const prefetch = () => {
      if (!dataCache.has("artists:list")) {
        void api
          .getArtists()
          .then((data) => dataCache.set("artists:list", data))
          .catch(() => {});
      }
      if (!dataCache.has("albums:list:newest:0")) {
        void api
          .getAlbums("newest", 120, 0)
          .then((data) => dataCache.set("albums:list:newest:0", data))
          .catch(() => {});
      }
      if (!dataCache.has("songs:page::0")) {
        void api
          .getSongsPage("", 200, 0)
          .then((data) => dataCache.set("songs:page::0", data))
          .catch(() => {});
      }
    };

    const handle = window.requestIdleCallback
      ? window.requestIdleCallback(prefetch, { timeout: 3000 })
      : window.setTimeout(prefetch, 800);

    return () => {
      if (window.cancelIdleCallback) {
        window.cancelIdleCallback(handle as number);
      } else {
        window.clearTimeout(handle as number);
      }
    };
  }, [loaded]);

  // Silent update check a few seconds after launch. Delayed so it never
  // competes with restoring the library/session at startup.
  useEffect(() => {
    if (!import.meta.env.PROD || !loaded) return;
    const timer = window.setTimeout(() => {
      const settings = useSettings.getState().settings;
      if (settings?.autoUpdate !== false) {
        void useUpdater.getState().check();
      }
    }, 4000);
    return () => window.clearTimeout(timer);
  }, [loaded]);

  useEffect(() => {
    initPowerManagement();
    const unsubscribe = subscribePlayerEvents({
      state: (snapshot) => usePlayer.getState().applySnapshot(snapshot),
      position: (event) =>
        usePlayer.getState().applyPosition(event.position, event.duration),
      ended: () => usePlayer.getState().onEnded(),
      error: (message) => usePlayer.getState().onError(message),
      gain: (event) =>
        usePlayer.getState().setGain(event.applied, event.effective ?? event.mode),
      track: (track) => usePlayer.getState().onTrack(track),
      waveform: (event) =>
        usePlayer
          .getState()
          .setWaveform(event.trackId, event.peaks, event.complete),
      spectrum: (event) => setSpectrumBands(event.bands, event.detailed),
      session: (snapshot) => useSession.getState().setSnapshot(snapshot),
      sessionQueueAdd: (event) => {
        if (event.applyToLocalQueue) {
          const song = {
            id: event.track.id,
            title: event.track.title,
            artist: event.track.artist || undefined,
            album: event.track.album || undefined,
            coverArt: event.track.coverArt ?? undefined,
            duration: event.track.duration
              ? Math.round(event.track.duration)
              : undefined,
          };
          const player = usePlayer.getState();
          if (event.playNext) player.playNext(song);
          else player.addToQueue(song);
        }
        if (!event.isSelf) {
          useToast
            .getState()
            .show(
              `${event.fromName} ${event.playNext ? "queued next" : "added"} ${event.track.title}`,
            );
        }
      },
      sessionReaction: (event) => {
        useSession.getState().addReaction(event.fromName, event.emoji);
      },
      command: (command) => handleUiCommand(command.action, command.value),
      advanced: (event) => usePlayer.getState().onAdvanced(event.trackId),
      offlineProgress: (event) => useOffline.getState().setProgress(event),
    });
    return unsubscribe;
  }, []);

  useEffect(() => {
    document.title = "hush";
  }, []);

  // Best-effort flush of the currently playing listen when the window is
  // closing. IPC may not finish during teardown, but when it does the last
  // partial track still reaches the Rewind history.
  useEffect(() => {
    const flush = (event: PageTransitionEvent) => {
      if (event.persisted) return;
      usePlayer.getState().flushListen();
    };
    window.addEventListener("pagehide", flush);
    return () => window.removeEventListener("pagehide", flush);
  }, []);

  // Suppress the default WebView browser context menu outside editable fields
  // and text selections so right-clicking feels native on Windows/Linux.
  useEffect(() => {
    const onContextMenu = (event: MouseEvent) => {
      if (event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName ?? "";
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        Boolean(target?.isContentEditable)
      ) {
        return;
      }
      if (window.getSelection()?.toString().trim()) {
        return;
      }
      event.preventDefault();
    };
    window.addEventListener("contextmenu", onContextMenu);
    return () => window.removeEventListener("contextmenu", onContextMenu);
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName ?? "";
      const editing =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        Boolean(target?.isContentEditable);
      if (editing) return;

      const player = usePlayer.getState();

      if (
        event.code === "Space" &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey
      ) {
        if (
          event.defaultPrevented ||
          tag === "BUTTON" ||
          tag === "A" ||
          target?.getAttribute("role") === "button"
        ) {
          return;
        }
        event.preventDefault();
        player.toggle();
        return;
      }

      if (event.ctrlKey && event.key === "ArrowRight") {
        event.preventDefault();
        player.next();
      } else if (event.ctrlKey && event.key === "ArrowLeft") {
        event.preventDefault();
        player.prev();
      } else if (event.ctrlKey && event.key === "ArrowUp") {
        event.preventDefault();
        const step = event.shiftKey ? VOLUME_FINE_STEP_DB : VOLUME_KEY_STEP_DB;
        player.setVolume(stepVolumeByDb(player.volume, step));
      } else if (event.ctrlKey && event.key === "ArrowDown") {
        event.preventDefault();
        const step = event.shiftKey ? VOLUME_FINE_STEP_DB : VOLUME_KEY_STEP_DB;
        player.setVolume(stepVolumeByDb(player.volume, -step));
      } else if (event.ctrlKey && event.key.toLowerCase() === "m") {
        event.preventDefault();
        player.toggleMute();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}

function Splash() {
  return (
    <div className={styles.splash} data-tauri-drag-region>
      <div className={styles.splashMark} aria-hidden="true" data-tauri-drag-region>
        <span />
        <span />
        <span />
      </div>
      <div className={styles.splashName}>hush</div>
      <div className={ui.spinner} />
    </div>
  );
}

export default function App() {
  useAppBootstrap();

  const loaded = useSettings((state) => state.loaded);

  if (!loaded) return <Splash />;

  return (
    <HashRouter>
      <AppShell />
    </HashRouter>
  );
}

function AmbientShellBackdrop() {
  const coverUrl = usePlayer((state) => state.track?.coverUrl);
  const coverArt = usePlayer((state) => state.track?.coverArt);

  return (
    <div className={styles.shellAmbient} aria-hidden="true">
      {coverUrl || coverArt ? (
        <Artwork
          src={coverUrl}
          coverId={coverArt}
          size={180}
          className={styles.shellAmbientImg}
        />
      ) : null}
      <div className={styles.shellAmbientGlow} />
    </div>
  );
}

/** How long the outgoing view fades before the incoming one mounts. */
const VIEW_FADE_OUT_MS = 110;

function AppShell() {
  const location = useLocation();
  const nowPlayingOpen = usePlayer((state) => state.nowPlayingOpen);
  const [nowPlayingMounted, setNowPlayingMounted] = useState(nowPlayingOpen);
  const shuffle = usePlayer((state) => state.shuffle);

  useEffect(() => {
    if (nowPlayingOpen) setNowPlayingMounted(true);
  }, [nowPlayingOpen]);
  const repeat = usePlayer((state) => state.repeat);
  const error = usePlayer((state) => state.error);
  const clearError = usePlayer((state) => state.clearError);
  const equalizerOpen = useEqModal((state) => state.open);
  const inspectorOpen = useInspector((state) => state.target !== null);

  // Keep an open mini player in sync when the main window changes modes.
  useEffect(() => {
    void api.emitUiCommand("shuffleState", String(shuffle)).catch(() => {});
  }, [shuffle]);

  useEffect(() => {
    void api.emitUiCommand("repeatState", repeat).catch(() => {});
  }, [repeat]);

  // Route crossfade: fade the current view out, swap routes, fade the new one
  // in. Rendering from `displayLocation` keeps the old view mounted (and
  // visible) for the duration of the fade-out.
  const [displayLocation, setDisplayLocation] = useState(location);
  const [viewPhase, setViewPhase] = useState<"in" | "out">("in");

  useEffect(() => {
    if (location.pathname === displayLocation.pathname) {
      // Query/state-only navigation (e.g. ?track=…): no transition needed.
      if (
        location.key !== displayLocation.key ||
        location.search !== displayLocation.search
      ) {
        setDisplayLocation(location);
      }
      return;
    }

    setViewPhase("out");
    const timer = window.setTimeout(() => {
      const main = document.querySelector("[data-main]");
      if (main) main.scrollTop = 0;
      setDisplayLocation(location);
      setViewPhase("in");
    }, VIEW_FADE_OUT_MS);
    return () => window.clearTimeout(timer);
  }, [location, displayLocation]);

  return (
    <>
      <div
        className={`${styles.app} ${nowPlayingOpen ? styles.appImmersive : ""}`}
      >
        {!nowPlayingOpen ? <AmbientShellBackdrop /> : null}
        <TitleBar />
        <Sidebar />
        <main className={styles.main} data-main>
          <div
            className={`${styles.viewTransition} ${
              viewPhase === "out" ? styles.viewOut : styles.viewIn
            }`}
          >
            <Suspense fallback={<Loading label="Loading view…" />}>
              <Routes location={displayLocation}>
                <Route path="/" element={<Home />} />
                <Route path="/for-you" element={<ForYouView />} />
                <Route path="/songs" element={<SongsView />} />
                <Route path="/together" element={<TogetherView />} />
                <Route path="/rewind" element={<RewindView />} />
                <Route path="/artists" element={<ArtistsView />} />
                <Route path="/artists/:id" element={<ArtistView />} />
                <Route path="/albums" element={<AlbumsView />} />
                <Route path="/albums/:id" element={<AlbumView />} />
                <Route path="/offline" element={<OfflineView />} />
                <Route path="/genres" element={<GenresView />} />
                <Route path="/genres/:name" element={<GenreView />} />
                <Route path="/playlists" element={<PlaylistsView />} />
                <Route path="/playlists/:id" element={<PlaylistView />} />
                <Route path="/liked" element={<LikedView />} />
                <Route path="/radio/:kind/:id" element={<RadioView />} />
                <Route path="/lyrics" element={<LyricsView />} />
                <Route path="/lyrics/:trackId" element={<LyricsEditorView />} />
                <Route path="/settings" element={<SettingsView />} />
                <Route path="*" element={<Home />} />
              </Routes>
            </Suspense>
          </div>
        </main>
        {nowPlayingOpen ? null : (
          <div className={styles.playerSlot}>
            <PlayerBar />
          </div>
        )}
      </div>

      {nowPlayingMounted ? (
        <Suspense fallback={null}>
          <NowPlaying />
        </Suspense>
      ) : null}
      <QueuePanel />
      <SongContextMenu />
      <Suspense fallback={null}>
        {equalizerOpen ? <EqualizerModal /> : null}
        {inspectorOpen ? <MetadataInspector /> : null}
      </Suspense>
      <CommandPalette />
      <JamReactionsOverlay />
      <ToastHost />
      <UpdateDialog />
      <WindowResizeHandles />

      {error ? (
        <div className={styles.errorToast} role="alert">
          <AlertCircle size={16} className={styles.toastIcon} />
          <span>{error}</span>
          <button
            type="button"
            className={styles.toastClose}
            onClick={clearError}
            aria-label="Dismiss error"
          >
            <X size={15} />
          </button>
        </div>
      ) : null}
    </>
  );
}
