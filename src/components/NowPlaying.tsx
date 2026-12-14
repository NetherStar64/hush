import {
  AudioLines,
  Captions,
  ChevronDown,
  Heart,
  ListMusic,
  Pause,
  Play,
  Repeat,
  Repeat1,
  RotateCcw,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
} from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate } from "react-router-dom";

import { formatTime, isExplicit } from "../lib/format";
import type { TrackInfo } from "../lib/types";
import { usePresence } from "../lib/usePresence";
import { useLibrary } from "../store/library";
import { useLyricsProvider } from "../store/lyrics";
import { usePlayer } from "../store/player";
import { useSettings } from "../store/settings";
import fullscreen from "../styles/fullscreen.module.css";
import { PlayerBar } from "./PlayerBar";
import { LyricsSourceMenu } from "./lyrics/LyricsSourceMenu";
import { AmbientBackdrop } from "./ui/AmbientBackdrop";
import { Artwork } from "./ui/Artwork";
import { ExplicitBadge } from "./ui/ExplicitBadge";
import { JamReactButton } from "./ui/JamReactions";
import { LyricsPanel } from "./ui/LyricsPanel";
import { StarRating } from "./ui/StarRating";
import { TimelineSeek } from "./ui/TimelineSeek";
import { VolumeControl } from "./ui/VolumeControl";
import { WindowControls } from "./ui/WindowControls";
import {
  DEFAULT_VISUALIZER_TUNING,
  VISUALIZER_PRESETS,
  loadVisualizerPreset,
  loadVisualizerTuning,
  saveVisualizerPreset,
  saveVisualizerTuning,
  type VisualizerPresetId,
  type VisualizerTuning,
} from "./ui/visualizer/presets";

const VisualizerCanvas = lazy(() => import("./ui/visualizer/VisualizerCanvas"));

export const LYRICS_VISIBLE_KEY = "hush.fullscreen.lyrics";
const VISUALIZER_MODE_KEY = "hush.fullscreen.visualizer";

export function NowPlaying() {
  const open = usePlayer((state) => state.nowPlayingOpen);
  const { mounted, closing } = usePresence(open, 220);
  if (!mounted) return null;
  return <NowPlayingContent open={open} closing={closing} />;
}

function NowPlayingContent({
  open,
  closing,
}: {
  open: boolean;
  closing: boolean;
}) {
  const navigate = useNavigate();
  const setOpen = usePlayer((state) => state.setNowPlayingOpen);
  const stars = useLibrary((state) => state.stars);
  const toggleStar = useLibrary((state) => state.toggleStar);
  const setRating = useLibrary((state) => state.setRating);
  const [sourceMenuOpen, setSourceMenuOpen] = useState(false);
  const [visualizerMode, setVisualizerMode] = useState(() => {
    try {
      return localStorage.getItem(VISUALIZER_MODE_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [visualizerPreset, setVisualizerPreset] =
    useState<VisualizerPresetId>(loadVisualizerPreset);
  const [visualizerTuning, setVisualizerTuning] =
    useState<VisualizerTuning>(loadVisualizerTuning);
  const [tuningOpen, setTuningOpen] = useState(false);
  const [webglFallback, setWebglFallback] = useState(false);
  const [webglReady, setWebglReady] = useState(false);
  const centerArtRef = useRef<HTMLDivElement>(null);
  const lyricsBodyRef = useRef<HTMLDivElement>(null);
  const reactiveHostRefs = useMemo(() => [centerArtRef, lyricsBodyRef], []);
  const tuningAnchorRef = useRef<HTMLDivElement>(null);
  const tuningOpenRef = useRef(false);
  tuningOpenRef.current = tuningOpen;
  const resolvedLyrics = useLyricsProvider((state) => state.resolved);
  const handleWebglFallback = useCallback((failed: boolean) => {
    setWebglFallback(failed);
    setWebglReady(!failed);
  }, []);
  const [lyricsVisible, setLyricsVisible] = useState(() => {
    try {
      return localStorage.getItem(LYRICS_VISIBLE_KEY) !== "0";
    } catch {
      return true;
    }
  });

  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const queue = usePlayer((state) => state.queue);
  const currentIndex = usePlayer((state) => state.currentIndex);
  const queueOpen = usePlayer((state) => state.queueOpen);
  const setQueueOpen = usePlayer((state) => state.setQueueOpen);

  const toggle = usePlayer((state) => state.toggle);
  const next = usePlayer((state) => state.next);
  const prev = usePlayer((state) => state.prev);
  const shuffle = usePlayer((state) => state.shuffle);
  const setShuffle = usePlayer((state) => state.setShuffle);
  const repeat = usePlayer((state) => state.repeat);
  const cycleRepeat = usePlayer((state) => state.cycleRepeat);

  const autoHideChrome = useSettings(
    (state) => state.settings?.fullscreenAutoHideChrome ?? true,
  );
  const autoHideSeconds = useSettings(
    (state) => state.settings?.fullscreenAutoHideSeconds ?? 4,
  );
  const glassPanel = useSettings(
    (state) => state.settings?.fullscreenGlassPanel ?? true,
  );
  const [chromeIdle, setChromeIdle] = useState(false);
  const topBarHoverRef = useRef(false);

  useEffect(() => {
    if (!open || !autoHideChrome) {
      setChromeIdle(false);
      return;
    }

    const delayMs = Math.min(15, Math.max(2, autoHideSeconds)) * 1000;
    let timer = 0;

    const schedule = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (!topBarHoverRef.current && !tuningOpenRef.current) {
          setChromeIdle(true);
        }
      }, delayMs);
    };

    const onActivity = () => {
      setChromeIdle(false);
      schedule();
    };

    schedule();
    window.addEventListener("mousemove", onActivity, { passive: true });
    window.addEventListener("mousedown", onActivity, { passive: true });
    window.addEventListener("keydown", onActivity);
    window.addEventListener("touchstart", onActivity, { passive: true });
    window.addEventListener("wheel", onActivity, { passive: true });

    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("mousemove", onActivity);
      window.removeEventListener("mousedown", onActivity);
      window.removeEventListener("keydown", onActivity);
      window.removeEventListener("touchstart", onActivity);
      window.removeEventListener("wheel", onActivity);
    };
  }, [open, autoHideChrome, autoHideSeconds]);

  useEffect(() => {
    try {
      localStorage.setItem(VISUALIZER_MODE_KEY, visualizerMode ? "1" : "0");
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
  }, [visualizerMode]);

  useEffect(() => {
    saveVisualizerPreset(visualizerPreset);
  }, [visualizerPreset]);

  useEffect(() => {
    saveVisualizerTuning(visualizerTuning);
  }, [visualizerTuning]);

  useEffect(() => {
    if (!visualizerMode || !open) {
      setTuningOpen(false);
      setWebglReady(false);
    }
  }, [visualizerMode, open]);

  useEffect(() => {
    if (!tuningOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (
        tuningAnchorRef.current &&
        event.target instanceof Node &&
        !tuningAnchorRef.current.contains(event.target)
      ) {
        setTuningOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    return () => window.removeEventListener("mousedown", onPointerDown);
  }, [tuningOpen]);

  useEffect(() => {
    try {
      localStorage.setItem(LYRICS_VISIBLE_KEY, lyricsVisible ? "1" : "0");
    } catch {
      // Storage can be unavailable in private/locked-down contexts.
    }
  }, [lyricsVisible]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (tuningOpen) {
          setTuningOpen(false);
          return;
        }
        if (!sourceMenuOpen) setOpen(false);
        return;
      }
      if (
        sourceMenuOpen ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.target instanceof HTMLInputElement ||
        event.target instanceof HTMLTextAreaElement ||
        event.target instanceof HTMLSelectElement
      ) {
        return;
      }
      if (event.key === "v" || event.key === "V") {
        event.preventDefault();
        setVisualizerMode((prev) => {
          const next = !prev;
          if (next) setLyricsVisible(true);
          return next;
        });
        return;
      }
      if (visualizerMode) {
        const matched = VISUALIZER_PRESETS.find((p) => p.shortcut === event.key);
        if (matched) {
          event.preventDefault();
          setVisualizerPreset(matched.id);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, setOpen, sourceMenuOpen, tuningOpen, visualizerMode]);

  // The mini player can ask the main window to open straight into lyrics.
  useEffect(() => {
    const showLyrics = () => setLyricsVisible(true);
    window.addEventListener("hush://show-lyrics", showLyrics);
    return () => window.removeEventListener("hush://show-lyrics", showLyrics);
  }, []);

  const playing = status === "playing";
  const hasTrack = Boolean(track);
  const currentSong = queue[currentIndex];
  const isLiked = Boolean(
    track &&
      (stars[`song:${track.id}`] ??
        Boolean(currentSong?.id === track.id && currentSong.starred)),
  );
  const rating = useLibrary((state) =>
    track
      ? state.getRating(
          "song",
          track.id,
          currentSong?.id === track.id ? currentSong.userRating : undefined,
        )
      : 0,
  );
  const visualizerActive = visualizerMode && open && !closing;
  const hasSyncedLyrics = Boolean(
    track &&
      resolvedLyrics?.trackId === track.id &&
      (resolvedLyrics.syncKind === "word" || resolvedLyrics.syncKind === "line"),
  );
  const showInstrumentalCenterpiece =
    visualizerMode && lyricsVisible && hasTrack && !hasSyncedLyrics;

  return (
    <section
      className={`${fullscreen.overlay} ${fullscreen.overlayAmbient} ${
        visualizerMode ? fullscreen.visualizerMode : ""
      } ${closing ? fullscreen.overlayClosing : ""} ${chromeIdle ? fullscreen.overlayIdle : ""}`}
      aria-label="Fullscreen player"
    >
      <div className={fullscreen.ambientBackdrop} aria-hidden="true">
        {!(visualizerActive && !webglFallback && webglReady) ? (
          <AmbientBackdrop
            src={track?.coverUrl}
            playing={playing}
            visualizer={visualizerActive && webglFallback}
          />
        ) : null}
        {visualizerActive && !webglFallback ? (
          <Suspense fallback={null}>
            <VisualizerCanvas
              src={track?.coverUrl}
              playing={playing}
              active={visualizerActive}
              preset={visualizerPreset}
              tuning={visualizerTuning}
              reactiveHostRefs={reactiveHostRefs}
              onFallback={handleWebglFallback}
            />
          </Suspense>
        ) : null}
        <div className={fullscreen.ambientBackdropScrim} />
      </div>

      <div
        className={`${fullscreen.top} ${chromeIdle ? fullscreen.topHidden : ""}`}
        data-tauri-drag-region
        onMouseEnter={() => {
          topBarHoverRef.current = true;
          setChromeIdle(false);
        }}
        onMouseLeave={() => {
          topBarHoverRef.current = false;
        }}
      >
        {visualizerMode ? (
          <div className={fullscreen.visualizerPresetAnchor} ref={tuningAnchorRef}>
            <div
              className={fullscreen.visualizerPresetBar}
              role="radiogroup"
              aria-label="Visualizer preset"
            >
              {VISUALIZER_PRESETS.map((preset) => {
                const selected = visualizerPreset === preset.id;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    className={`${fullscreen.visualizerPresetBtn} ${
                      selected ? fullscreen.visualizerPresetBtnActive : ""
                    }`}
                    onClick={() => setVisualizerPreset(preset.id)}
                    title={`${preset.description} (Press ${preset.shortcut})`}
                  >
                    {preset.label}
                  </button>
                );
              })}
              <div className={fullscreen.visualizerPresetDivider} aria-hidden="true" />
              <button
                type="button"
                className={`${fullscreen.visualizerTuneBtn} ${
                  tuningOpen ? fullscreen.visualizerPresetBtnActive : ""
                }`}
                onClick={() => setTuningOpen((prev) => !prev)}
                aria-label="Customize visualizer"
                aria-expanded={tuningOpen}
                title="Customize visualizer"
              >
                <SlidersHorizontal size={14} />
              </button>
            </div>

            {tuningOpen ? (
              <div
                className={fullscreen.visualizerTunePopover}
                role="dialog"
                aria-label="Visualizer customization"
              >
                <div className={fullscreen.visualizerTuneHeader}>
                  <span className={fullscreen.visualizerTuneTitle}>
                    {visualizerPreset === "liquid" ? "Liquid Tuning" : "Visualizer Tuning"}
                  </span>
                  {(visualizerTuning.viscosity !== DEFAULT_VISUALIZER_TUNING.viscosity ||
                    visualizerTuning.reactivity !== DEFAULT_VISUALIZER_TUNING.reactivity ||
                    visualizerTuning.cymatics !== DEFAULT_VISUALIZER_TUNING.cymatics ||
                    visualizerTuning.gloss !== DEFAULT_VISUALIZER_TUNING.gloss) ? (
                    <button
                      type="button"
                      className={fullscreen.visualizerTuneReset}
                      onClick={() => setVisualizerTuning({ ...DEFAULT_VISUALIZER_TUNING })}
                      title="Reset to defaults"
                    >
                      <RotateCcw size={12} />
                      <span>Reset</span>
                    </button>
                  ) : null}
                </div>

                <label className={fullscreen.visualizerTuneRow}>
                  <span className={fullscreen.visualizerTuneLabel}>
                    <span>Viscosity</span>
                    <span className={fullscreen.visualizerTuneVal}>
                      {Math.round(visualizerTuning.viscosity * 100)}%
                    </span>
                  </span>
                  <input
                    type="range"
                    min={0}
                    max={1}
                    step={0.01}
                    value={visualizerTuning.viscosity}
                    className={fullscreen.visualizerTuneSlider}
                    onChange={(e) =>
                      setVisualizerTuning((prev) => ({
                        ...prev,
                        viscosity: parseFloat(e.target.value),
                      }))
                    }
                  />
                </label>

                {visualizerPreset === "liquid" ? (
                  <label className={fullscreen.visualizerTuneRow}>
                    <span className={fullscreen.visualizerTuneLabel}>
                      <span>Cymatics</span>
                      <span className={fullscreen.visualizerTuneVal}>
                        {Math.round(visualizerTuning.cymatics * 100)}%
                      </span>
                    </span>
                    <input
                      type="range"
                      min={0}
                      max={1.5}
                      step={0.02}
                      value={visualizerTuning.cymatics}
                      className={fullscreen.visualizerTuneSlider}
                      onChange={(e) =>
                        setVisualizerTuning((prev) => ({
                          ...prev,
                          cymatics: parseFloat(e.target.value),
                        }))
                      }
                    />
                  </label>
                ) : null}

                <label className={fullscreen.visualizerTuneRow}>
                  <span className={fullscreen.visualizerTuneLabel}>
                    <span>Reactivity</span>
                    <span className={fullscreen.visualizerTuneVal}>
                      {Math.round(visualizerTuning.reactivity * 100)}%
                    </span>
                  </span>
                  <input
                    type="range"
                    min={0.3}
                    max={1.6}
                    step={0.02}
                    value={visualizerTuning.reactivity}
                    className={fullscreen.visualizerTuneSlider}
                    onChange={(e) =>
                      setVisualizerTuning((prev) => ({
                        ...prev,
                        reactivity: parseFloat(e.target.value),
                      }))
                    }
                  />
                </label>

                <label className={fullscreen.visualizerTuneRow}>
                  <span className={fullscreen.visualizerTuneLabel}>
                    <span>Gloss</span>
                    <span className={fullscreen.visualizerTuneVal}>
                      {Math.round(visualizerTuning.gloss * 100)}%
                    </span>
                  </span>
                  <input
                    type="range"
                    min={0.2}
                    max={1.6}
                    step={0.02}
                    value={visualizerTuning.gloss}
                    className={fullscreen.visualizerTuneSlider}
                    onChange={(e) =>
                      setVisualizerTuning((prev) => ({
                        ...prev,
                        gloss: parseFloat(e.target.value),
                      }))
                    }
                  />
                </label>
              </div>
            ) : null}
          </div>
        ) : null}

        <div className={fullscreen.topActions}>
          <JamReactButton className={fullscreen.ctrlBtn} placement="down" />

          <button
            type="button"
            className={`${fullscreen.ctrlBtn} ${queueOpen ? fullscreen.ctrlActive : ""}`}
            onClick={() => setQueueOpen(!queueOpen)}
            aria-label={queueOpen ? "Close queue" : "Open queue"}
            aria-pressed={queueOpen}
            title={queueOpen ? "Close queue" : "Open queue"}
          >
            <ListMusic size={19} />
          </button>

          <button
            type="button"
            className={`${fullscreen.ctrlBtn} ${visualizerMode ? fullscreen.ctrlActive : ""}`}
            onClick={() => {
              const nextMode = !visualizerMode;
              setVisualizerMode(nextMode);
              if (nextMode) setLyricsVisible(true);
            }}
            aria-label={visualizerMode ? "Turn off visualizer" : "Turn on visualizer"}
            aria-pressed={visualizerMode}
            title={visualizerMode ? "Turn off visualizer" : "Turn on visualizer"}
          >
            <AudioLines size={19} />
          </button>

          <button
            type="button"
            className={`${fullscreen.ctrlBtn} ${lyricsVisible ? fullscreen.ctrlActive : ""}`}
            onClick={() => setLyricsVisible((value) => !value)}
            aria-label={lyricsVisible ? "Hide lyrics" : "Show lyrics"}
            aria-pressed={lyricsVisible}
            title={lyricsVisible ? "Hide lyrics" : "Show lyrics"}
          >
            <Captions size={19} />
          </button>

          <button
            type="button"
            className={fullscreen.ctrlBtn}
            onClick={() => setOpen(false)}
            aria-label="Close fullscreen"
          >
            <ChevronDown size={20} />
          </button>
          <div className={fullscreen.winDivider} aria-hidden="true" />
          <WindowControls className={fullscreen.winControls} />
        </div>
      </div>

      <div
        className={`${fullscreen.ambientBody} ${
          lyricsVisible ? "" : fullscreen.ambientBodySolo
        }`}
      >
        {!visualizerMode ? (
        <div
          className={`${fullscreen.ambientLeft} ${
            glassPanel ? "" : fullscreen.ambientLeftFrameless
          }`}
        >
          <div
            className={`${fullscreen.ambientArt} ${playing ? fullscreen.ambientArtPlaying : ""}`}
          >
            <Artwork
              src={track?.coverUrl}
              coverId={track?.coverArt}
              size={700}
              alt={track?.album ?? "Album art"}
              eager
            />
          </div>

          <div className={fullscreen.ambientMeta}>
            <div className={fullscreen.titleRow}>
              {track?.albumId ? (
                <Link
                  to={{
                    pathname: `/albums/${track.albumId}`,
                    search: `?track=${track.id}`,
                  }}
                  className={`${fullscreen.ambientTitle} ${fullscreen.ambientMetaLink}`}
                  title={track.title}
                  onClick={() => setOpen(false)}
                >
                  {track.title || "Unknown title"}
                </Link>
              ) : (
                <span className={fullscreen.ambientTitle}>
                  {track?.title ?? "Nothing playing"}
                </span>
              )}
              {isExplicit(track) ? <ExplicitBadge /> : null}
            </div>
            <div className={fullscreen.ambientArtist}>
              {track?.artistId && track.artist ? (
                <Link
                  to={`/artists/${track.artistId}`}
                  className={fullscreen.ambientMetaLink}
                  title={track.artist}
                  onClick={() => setOpen(false)}
                >
                  {track.artist}
                </Link>
              ) : (
                (track?.artist ?? "—")
              )}
            </div>
            {track?.album && track.albumId ? (
              <Link
                to={{
                  pathname: `/albums/${track.albumId}`,
                  search: `?track=${track.id}`,
                }}
                className={`${fullscreen.ambientAlbum} ${fullscreen.ambientMetaLink}`}
                title={track.album}
                onClick={() => setOpen(false)}
              >
                {track.album}
              </Link>
            ) : track?.album ? (
              <div className={fullscreen.ambientAlbum}>{track.album}</div>
            ) : null}
          </div>

          <div className={fullscreen.ambientControls}>
            <FullscreenProgress track={track} hasTrack={hasTrack} />
            <div className={fullscreen.controlRow}>
              <button
                type="button"
                className={`${fullscreen.ctrlBtn} ${shuffle ? fullscreen.ctrlActive : ""}`}
                onClick={() => setShuffle(!shuffle)}
                aria-label="Shuffle"
                aria-pressed={shuffle}
              >
                <Shuffle size={18} />
              </button>
              <button
                type="button"
                className={fullscreen.ctrlBtn}
                onClick={() => prev()}
                aria-label="Previous track"
                disabled={!hasTrack}
              >
                <SkipBack size={20} fill="currentColor" strokeWidth={0} />
              </button>
              <button
                type="button"
                className={fullscreen.playBtn}
                onClick={() => toggle()}
                aria-label={playing ? "Pause" : "Play"}
                disabled={!hasTrack}
              >
                {playing ? (
                  <Pause size={18} fill="currentColor" strokeWidth={0} />
                ) : (
                  <Play
                    size={18}
                    fill="currentColor"
                    strokeWidth={0}
                    style={{ marginLeft: 2 }}
                  />
                )}
              </button>
              <button
                type="button"
                className={fullscreen.ctrlBtn}
                onClick={() => next()}
                aria-label="Next track"
                disabled={!hasTrack}
              >
                <SkipForward size={20} fill="currentColor" strokeWidth={0} />
              </button>
              <button
                type="button"
                className={`${fullscreen.ctrlBtn} ${repeat !== "off" ? fullscreen.ctrlActive : ""}`}
                onClick={() => cycleRepeat()}
                aria-label={
                  repeat === "one"
                    ? "Repeat one"
                    : repeat === "all"
                      ? "Repeat all"
                      : "Repeat off"
                }
                aria-pressed={repeat !== "off"}
              >
                {repeat === "one" ? <Repeat1 size={18} /> : <Repeat size={18} />}
              </button>
            </div>
            <div className={fullscreen.likeRow}>
              <VolumeControl
                className={fullscreen.ambientVolume}
                sliderClassName={fullscreen.ambientVolumeSlider}
                buttonClassName={fullscreen.ctrlBtn}
              />
              <StarRating
                className={fullscreen.ambientRating}
                value={rating}
                onChange={(next) => {
                  if (!track) return;
                  setRating("song", track.id, next, rating);
                }}
                label="Song"
                size={20}
                disabled={!hasTrack}
              />
              <button
                type="button"
                className={`${fullscreen.ctrlBtn} ${isLiked ? fullscreen.likeActive : ""}`}
                onClick={() => {
                  if (!track) return;
                  toggleStar("song", track.id, isLiked);
                }}
                aria-label={isLiked ? "Remove from liked songs" : "Like song"}
                aria-pressed={isLiked}
                title={isLiked ? "Liked" : "Like song"}
                disabled={!hasTrack}
              >
                <Heart size={18} fill={isLiked ? "currentColor" : "none"} />
              </button>
            </div>
          </div>
        </div>
        ) : null}

        {showInstrumentalCenterpiece && track ? (
          <div className={fullscreen.visualizerCenterpiece}>
            <div
              ref={centerArtRef}
              className={`${fullscreen.visualizerCenterArt} ${
                playing ? fullscreen.visualizerCenterArtPlaying : ""
              }`}
            >
              <Artwork
                src={track.coverUrl}
                coverId={track.coverArt}
                size={512}
                alt={track.album ?? "Album art"}
                eager
              />
            </div>
            <div className={fullscreen.visualizerCenterMeta}>
              <div className={fullscreen.visualizerCenterTitle}>
                {track.title || "Unknown title"}
              </div>
              {track.artist ? (
                <div className={fullscreen.visualizerCenterArtist}>
                  {track.artist}
                </div>
              ) : null}
            </div>
          </div>
        ) : null}

        {lyricsVisible ? (
          <div
            className={`${fullscreen.ambientLyrics} ${
              showInstrumentalCenterpiece ? fullscreen.visualizerLyricsHidden : ""
            }`}
          >
            <div
              className={`${fullscreen.lyricsProviderBar} ${
                sourceMenuOpen ? fullscreen.lyricsProviderBarOpen : ""
              }`}
            >
              <LyricsSourceMenu
                trackId={track?.id}
                variant="fullscreen"
                onOpenChange={setSourceMenuOpen}
                onEditLyrics={
                  track
                    ? () => {
                        setOpen(false);
                        navigate(`/lyrics/${track.id}`);
                      }
                    : undefined
                }
              />
            </div>
            <div ref={lyricsBodyRef} className={fullscreen.ambientLyricsBody}>
              {track ? (
                <LyricsPanel trackId={track.id} active={open && !closing} />
              ) : (
                <div className={fullscreen.queueEmpty}>
                  Play a track to see synced lyrics.
                </div>
              )}
            </div>
          </div>
        ) : null}
      </div>

      {visualizerMode ? (
        <div className={fullscreen.visualizerDock}>
          <div className={fullscreen.visualizerDockBar}>
            <PlayerBar />
          </div>
        </div>
      ) : null}
    </section>
  );
}

/** Isolated progress/timeline section so position ticks don't re-render the
 * lyrics panel and artwork every ~200ms. */
function FullscreenProgress({
  track,
  hasTrack,
}: {
  track: TrackInfo | null;
  hasTrack: boolean;
}) {
  const position = usePlayer((state) => state.position);
  const duration = usePlayer((state) => state.duration);
  const seek = usePlayer((state) => state.seek);
  const [preview, setPreview] = useState<number | null>(null);

  const elapsed = preview ?? position;
  const total = duration || track?.duration || 0;

  return (
    <div className={fullscreen.progressRow}>
      <span className={fullscreen.time}>{formatTime(elapsed)}</span>
      <TimelineSeek
        className={fullscreen.seek}
        value={elapsed}
        max={total}
        height={56}
        disabled={!hasTrack || total <= 0}
        ariaLabel="Seek"
        onPreview={(value) => setPreview(value)}
        onCommit={(value) => {
          setPreview(null);
          seek(value);
        }}
      />
      <span className={fullscreen.time}>{formatTime(total)}</span>
    </div>
  );
}
