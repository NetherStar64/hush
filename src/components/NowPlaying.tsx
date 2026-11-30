import {
  ChevronDown,
  Heart,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

import { formatTime, isExplicit } from "../lib/format";
import {
  getSpectrumBands,
  SPECTRUM_BANDS,
  SPECTRUM_DETAILED_BANDS,
} from "../lib/spectrum";
import type { TrackInfo } from "../lib/types";
import { useLibrary } from "../store/library";
import { usePlayer } from "../store/player";
import fullscreen from "../styles/fullscreen.module.css";
import { Artwork } from "./ui/Artwork";
import { ExplicitBadge } from "./ui/ExplicitBadge";
import { JamReactButton } from "./ui/JamReactions";
import { LyricsPanel } from "./ui/LyricsPanel";
import { TimelineSeek } from "./ui/TimelineSeek";
import { WindowControls } from "./ui/WindowControls";

export function NowPlaying() {
  const open = usePlayer((state) => state.nowPlayingOpen);
  const setOpen = usePlayer((state) => state.setNowPlayingOpen);
  const stars = useLibrary((state) => state.stars);
  const toggleStar = useLibrary((state) => state.toggleStar);

  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const queue = usePlayer((state) => state.queue);
  const currentIndex = usePlayer((state) => state.currentIndex);

  const toggle = usePlayer((state) => state.toggle);
  const next = usePlayer((state) => state.next);
  const prev = usePlayer((state) => state.prev);
  const shuffle = usePlayer((state) => state.shuffle);
  const setShuffle = usePlayer((state) => state.setShuffle);
  const repeat = usePlayer((state) => state.repeat);
  const cycleRepeat = usePlayer((state) => state.cycleRepeat);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, setOpen]);

  if (!open) return null;

  const playing = status === "playing";
  const hasTrack = Boolean(track);
  const currentSong = queue[currentIndex];
  const isLiked = Boolean(
    track &&
      (stars[`song:${track.id}`] ??
        Boolean(currentSong?.id === track.id && currentSong.starred)),
  );

  return (
    <section
      className={`${fullscreen.overlay} ${fullscreen.overlayAmbient}`}
      aria-label="Fullscreen player"
    >
      <div className={fullscreen.ambientBackdrop} aria-hidden="true">
        <Artwork
          src={track?.coverUrl}
          coverId={track?.coverArt}
          size={300}
          className={fullscreen.ambientBackdropImg}
          eager
        />
        <div className={fullscreen.ambientBackdropScrim} />
      </div>

      <div className={fullscreen.top} data-tauri-drag-region>
        <div className={fullscreen.topActions}>
          <JamReactButton className={fullscreen.ctrlBtn} placement="down" />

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

      <div className={fullscreen.ambientBody}>
        <div className={fullscreen.ambientLeft}>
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
            {track?.album ? (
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

          <AmbientVisualizer playing={playing} />
        </div>

        <div className={fullscreen.ambientLyrics}>
          {track ? (
            <LyricsPanel trackId={track.id} />
          ) : (
            <div className={fullscreen.queueEmpty}>
              Play a track to see synced lyrics.
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

const AMBIENT_BARS = SPECTRUM_DETAILED_BANDS;
/** The visualizer is decorative; 30fps is indistinguishable from 60 here. */
const VISUALIZER_FRAME_MS = 1000 / 30;

function AmbientVisualizer({ playing }: { playing: boolean }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const smoothedRef = useRef<number[]>(new Array(AMBIENT_BARS).fill(0.06));

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = 390;
    const height = 56;
    canvas.width = width * dpr;
    canvas.height = height * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const mainH = 42;
    const reflectH = 11;
    const baseline = mainH + 1;
    const gap = 6;
    const totalBarW = width - gap * (AMBIENT_BARS - 1);
    const barW = totalBarW / AMBIENT_BARS;

    // Cache gradients once per setup instead of allocating 2 per bar per frame.
    const mainGrad = ctx.createLinearGradient(0, baseline, 0, 2);
    mainGrad.addColorStop(0, "rgba(255, 228, 190, 0.2)");
    mainGrad.addColorStop(0.55, "rgba(255, 245, 230, 0.65)");
    mainGrad.addColorStop(1, "rgba(255, 253, 248, 0.94)");

    const refGrad = ctx.createLinearGradient(
      0,
      baseline + 1,
      0,
      baseline + 1 + reflectH,
    );
    refGrad.addColorStop(0, "rgba(255, 240, 218, 0.14)");
    refGrad.addColorStop(1, "rgba(255, 240, 218, 0)");

    let rafId = 0;
    let lastFrame = 0;

    const draw = () => {
      const { bands, detailed, receivedAt } = getSpectrumBands();
      const fresh = playing && performance.now() - receivedAt < 600;
      const smoothed = smoothedRef.current;
      const hasDetailed =
        fresh &&
        detailed.length >= AMBIENT_BARS &&
        detailed.some((v) => v > 0.001);

      ctx.clearRect(0, 0, width, height);

      let settled = !playing;
      for (let i = 0; i < AMBIENT_BARS; i++) {
        let raw = 0;
        if (hasDetailed) {
          raw = detailed[i] ?? 0;
        } else if (fresh && bands.length >= SPECTRUM_BANDS) {
          const pos = (i / (AMBIENT_BARS - 1)) * (SPECTRUM_BANDS - 1);
          const lo = Math.floor(pos);
          const hi = Math.min(SPECTRUM_BANDS - 1, lo + 1);
          const t = pos - lo;
          raw = (bands[lo] ?? 0) * (1 - t) + (bands[hi] ?? 0) * t;
        }

        // Gentle contrast curve so both quiet vintage tracks and loud mixes
        // move expressively without flattening into a wall.
        const shaped = Math.pow(Math.max(0, Math.min(1, raw)), 1.55);
        const target = Math.max(0.05, Math.min(1, 0.05 + shaped * 0.95));

        const prev = smoothed[i];
        const next = prev + (target - prev) * (target > prev ? 0.38 : 0.14);
        smoothed[i] = next;
        if (Math.abs(next - target) > 0.002) {
          settled = false;
        }

        const x = i * (barW + gap);
        const barH = Math.max(3, next * (mainH - 2));
        const y = baseline - barH;
        const r = Math.min(barW / 2, barH / 2);

        // Smooth glowing bar
        ctx.fillStyle = mainGrad;
        ctx.beginPath();
        ctx.roundRect(x, y, barW, barH, [r, r, r * 0.4, r * 0.4]);
        ctx.fill();

        // Soft mirrored reflection
        const refBarH = Math.min(reflectH, barH * 0.28);
        ctx.fillStyle = refGrad;
        ctx.beginPath();
        ctx.roundRect(x, baseline + 1.5, barW, refBarH, [r * 0.4, r * 0.4, r, r]);
        ctx.fill();
      }

      return settled;
    };

    const step = (now: number) => {
      rafId = 0;
      if (now - lastFrame >= VISUALIZER_FRAME_MS) {
        lastFrame = now;
        if (draw()) return;
      }
      rafId = requestAnimationFrame(step);
    };

    rafId = requestAnimationFrame(step);
    return () => cancelAnimationFrame(rafId);
  }, [playing]);

  return (
    <canvas
      ref={canvasRef}
      className={fullscreen.ambientVisualizerCanvas}
      aria-hidden="true"
    />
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
