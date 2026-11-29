import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ChevronDown,
  Heart,
  ListMusic,
  Maximize2,
  Minimize2,
  Pause,
  PictureInPicture2,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  Sparkles,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";

import {
  formatBitrate,
  formatFormat,
  formatSampleRate,
  formatTime,
  isExplicit,
} from "../lib/format";
import {
  getSpectrumBands,
  SPECTRUM_BANDS,
  SPECTRUM_DETAILED_BANDS,
} from "../lib/spectrum";
import type { FullscreenPanel, Settings, TrackInfo } from "../lib/types";
import { useLibrary } from "../store/library";
import { usePlayer } from "../store/player";
import { useSettings } from "../store/settings";
import fullscreen from "../styles/fullscreen.module.css";
import { Artwork } from "./ui/Artwork";
import { ExplicitBadge } from "./ui/ExplicitBadge";
import { JamReactButton } from "./ui/JamReactions";
import { LyricsPanel } from "./ui/LyricsPanel";
import { VolumeControl } from "./ui/VolumeControl";
import { WaveformSeek } from "./ui/WaveformSeek";
import { WindowControls } from "./ui/WindowControls";

const PANELS: { key: FullscreenPanel; label: string }[] = [
  { key: "queue", label: "Queue" },
  { key: "lyrics", label: "Lyrics" },
  { key: "info", label: "Info" },
];

export function NowPlaying() {
  const open = usePlayer((state) => state.nowPlayingOpen);
  const setOpen = usePlayer((state) => state.setNowPlayingOpen);
  const ambient = usePlayer((state) => state.ambientOpen);
  const setAmbient = usePlayer((state) => state.setAmbientOpen);
  const toggleMini = usePlayer((state) => state.toggleMini);
  const stars = useLibrary((state) => state.stars);
  const toggleStar = useLibrary((state) => state.toggleStar);

  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const shuffle = usePlayer((state) => state.shuffle);
  const repeat = usePlayer((state) => state.repeat);
  const replaygain = usePlayer((state) => state.replaygain);
  const gainApplied = usePlayer((state) => state.gainApplied);
  const queue = usePlayer((state) => state.queue);
  const currentIndex = usePlayer((state) => state.currentIndex);

  const toggle = usePlayer((state) => state.toggle);
  const next = usePlayer((state) => state.next);
  const prev = usePlayer((state) => state.prev);
  const setShuffle = usePlayer((state) => state.setShuffle);
  const cycleRepeat = usePlayer((state) => state.cycleRepeat);
  const playIndex = usePlayer((state) => state.playIndex);

  const settings = useSettings((state) => state.settings);
  const patchSettings = useSettings((state) => state.patch);

  const [osFullscreen, setOsFullscreen] = useState(false);

  const toggleOsFullscreen = async () => {
    const win = getCurrentWindow();
    const next = !osFullscreen;
    try {
      await win.setFullscreen(next);
      setOsFullscreen(next);
    } catch {
      /* ignore fullscreen errors */
    }
  };

  useEffect(() => {
    if (!open && osFullscreen) {
      setOsFullscreen(false);
      void getCurrentWindow()
        .setFullscreen(false)
        .catch(() => {});
    }
  }, [open, osFullscreen]);

  const sidebarOpen = settings?.fullscreenSidebarOpen ?? true;
  const panel = settings?.fullscreenSidebarPanel ?? "queue";

  const update = (patch: Partial<Settings>) => {
    void patchSettings(patch).catch((err: unknown) =>
      usePlayer.getState().reportError(String(err)),
    );
  };

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (ambient) {
        setAmbient(false);
        return;
      }
      const current = useSettings.getState().settings;
      if (current?.fullscreenSidebarOpen) {
        update({ fullscreenSidebarOpen: false });
        return;
      }
      setOpen(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, ambient, setOpen]);

  const info = useMemo(() => {
    if (!track) return [] as { label: string; value: string }[];
    const rows: { label: string; value: string }[] = [
      { label: "Title", value: track.title || "—" },
    ];
    if (track.artist) rows.push({ label: "Artist", value: track.artist });
    if (track.album) rows.push({ label: "Album", value: track.album });
    if (track.albumArtist)
      rows.push({ label: "Album artist", value: track.albumArtist });
    if (track.format)
      rows.push({
        label: "Format",
        value: formatFormat(track.format) ?? track.format,
      });
    if (track.bitDepth)
      rows.push({ label: "Bit depth", value: `${track.bitDepth}-bit` });
    if (track.samplingRate)
      rows.push({
        label: "Sample rate",
        value: formatSampleRate(track.samplingRate) ?? "",
      });
    if (track.bitRate)
      rows.push({
        label: "Bitrate",
        value: formatBitrate(track.bitRate) ?? "",
      });
    if (track.channelCount)
      rows.push({
        label: "Channels",
        value:
          track.channelCount === 1
            ? "Mono"
            : track.channelCount === 2
              ? "Stereo"
              : `${track.channelCount} channels`,
      });
    rows.push({
      label: "ReplayGain",
      value:
        replaygain === "off"
          ? "Off"
          : gainApplied != null && Number.isFinite(gainApplied)
            ? `${replaygain === "album" ? "Album" : "Track"} · ${gainApplied > 0 ? "+" : ""}${gainApplied.toFixed(1)} dB`
            : replaygain === "album"
              ? "Album"
              : "Track",
    });
    if (track.server) rows.push({ label: "Server", value: track.server });
    if (track.duration)
      rows.push({ label: "Duration", value: formatTime(track.duration) });
    return rows;
  }, [track, replaygain, gainApplied]);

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
      className={`${fullscreen.overlay} ${ambient ? fullscreen.overlayAmbient : ""}`}
      aria-label="Now playing"
    >
      {ambient ? (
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
      ) : null}

      <div className={fullscreen.top} data-tauri-drag-region>
        <div className={fullscreen.topLabel} data-tauri-drag-region>
          {ambient ? "Ambient Lyrics" : "Now Playing"}
        </div>
        <div className={fullscreen.topActions}>
          <JamReactButton className={fullscreen.ctrlBtn} placement="down" />
          <button
            type="button"
            className={`${fullscreen.ctrlBtn} ${ambient ? fullscreen.ctrlActive : ""}`}
            onClick={() => setAmbient(!ambient)}
            aria-label="Ambient lyrics mode"
            aria-pressed={ambient}
            title="Ambient lyrics mode"
          >
            <Sparkles size={16} />
          </button>

          <button
            type="button"
            className={`${fullscreen.ctrlBtn} ${osFullscreen ? fullscreen.ctrlActive : ""}`}
            onClick={() => void toggleOsFullscreen()}
            aria-label={osFullscreen ? "Exit fullscreen" : "Enter fullscreen"}
            aria-pressed={osFullscreen}
            title={osFullscreen ? "Exit fullscreen" : "Enter fullscreen"}
          >
            {osFullscreen ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
          </button>

          {!ambient ? (
            <button
              type="button"
              className={`${fullscreen.ctrlBtn} ${sidebarOpen ? fullscreen.ctrlActive : ""}`}
              onClick={() => update({ fullscreenSidebarOpen: !sidebarOpen })}
              aria-label="Toggle sidebar"
              aria-pressed={sidebarOpen}
            >
              <ListMusic size={17} />
            </button>
          ) : null}

          <button
            type="button"
            className={fullscreen.ctrlBtn}
            onClick={() => void toggleMini()}
            aria-label="Mini player"
          >
            <PictureInPicture2 size={16} />
          </button>
          <button
            type="button"
            className={fullscreen.ctrlBtn}
            onClick={() => setOpen(false)}
            aria-label="Close now playing"
          >
            <ChevronDown size={20} />
          </button>
          <div className={fullscreen.winDivider} aria-hidden="true" />
          <WindowControls className={fullscreen.winControls} />
        </div>
      </div>

      {ambient ? (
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
                <span className={fullscreen.ambientTitle}>
                  {track?.title ?? "Nothing playing"}
                </span>
                {isExplicit(track) ? <ExplicitBadge /> : null}
              </div>
              <div className={fullscreen.ambientArtist}>
                {track?.artist ?? "—"}
              </div>
              {track?.album ? (
                <div className={fullscreen.ambientAlbum}>{track.album}</div>
              ) : null}
            </div>

            <div className={fullscreen.ambientControls}>
              <FullscreenProgress track={track} hasTrack={hasTrack} />
              <div className={fullscreen.controlRow}>
                <span
                  className={fullscreen.ambientCtrlSpacer}
                  aria-hidden="true"
                />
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
                  <Heart
                    size={18}
                    fill={isLiked ? "currentColor" : "none"}
                  />
                </button>
              </div>
            </div>

            <AmbientVisualizer playing={playing} />
          </div>

          <div className={fullscreen.ambientLyrics}>
            {track ? (
              <LyricsPanel trackId={track.id} ambient />
            ) : (
              <div className={fullscreen.queueEmpty}>
                Play a track to see synced lyrics.
              </div>
            )}
          </div>
        </div>
      ) : (
      <div className={fullscreen.body}>
        <div className={fullscreen.stage}>
          <div className={fullscreen.artWrap}>
            <Artwork
              src={track?.coverUrl}
              coverId={track?.coverArt}
              size={700}
              alt={track?.album ?? "Album art"}
              eager
            />
          </div>

          <div className={fullscreen.meta}>
            <div className={fullscreen.titleRow}>
              {track?.albumId ? (
                <Link
                  to={{
                    pathname: `/albums/${track.albumId}`,
                    search: `?track=${track.id}`,
                  }}
                  className={`${fullscreen.title} ${fullscreen.metaLink}`}
                  title={track.title}
                  onClick={() => setOpen(false)}
                >
                  {track.title}
                </Link>
              ) : (
                <span className={fullscreen.title}>
                  {track?.title ?? "Nothing playing"}
                </span>
              )}
              {isExplicit(track) ? <ExplicitBadge /> : null}
            </div>
            <div className={fullscreen.artist}>
              {track?.artistId && track.artist ? (
                <Link
                  to={`/artists/${track.artistId}`}
                  className={fullscreen.metaLink}
                  title={track.artist}
                  onClick={() => setOpen(false)}
                >
                  {track.artist}
                </Link>
              ) : (
                track?.artist ?? "—"
              )}
            </div>
            <div className={fullscreen.album}>
              {[track?.album, track?.albumArtist].filter(Boolean).join(" · ")}
            </div>
          </div>

          <div className={fullscreen.controls}>
            <div className={fullscreen.controlRow}>
              <button
                type="button"
                className={`${fullscreen.ctrlBtn} ${shuffle ? fullscreen.ctrlActive : ""}`}
                onClick={() => setShuffle(!shuffle)}
                aria-label="Shuffle"
                aria-pressed={shuffle}
              >
                <Shuffle size={17} />
              </button>
              <button
                type="button"
                className={fullscreen.ctrlBtn}
                onClick={() => prev()}
                aria-label="Previous track"
                disabled={!hasTrack}
              >
                <SkipBack size={22} fill="currentColor" strokeWidth={0} />
              </button>
              <button
                type="button"
                className={fullscreen.playBtn}
                onClick={() => toggle()}
                aria-label={playing ? "Pause" : "Play"}
                disabled={!hasTrack}
              >
                {playing ? (
                  <Pause size={20} fill="currentColor" strokeWidth={0} />
                ) : (
                  <Play
                    size={20}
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
                <SkipForward size={22} fill="currentColor" strokeWidth={0} />
              </button>
              <button
                type="button"
                className={`${fullscreen.ctrlBtn} ${repeat !== "off" ? fullscreen.ctrlActive : ""}`}
                onClick={() => cycleRepeat()}
                aria-label="Repeat"
                aria-pressed={repeat !== "off"}
              >
                {repeat === "one" ? (
                  <Repeat1 size={17} />
                ) : (
                  <Repeat size={17} />
                )}
              </button>
            </div>

            <FullscreenProgress track={track} hasTrack={hasTrack} />

            <div className={fullscreen.volumeRow}>
              <VolumeControl
                sliderClassName={fullscreen.volumeSlider}
                buttonClassName={fullscreen.ctrlBtn}
                sliderWrapClassName={fullscreen.volumeSliderWrap}
              />
            </div>
          </div>
        </div>

        {sidebarOpen ? (
          <aside className={fullscreen.sidebar} aria-label="Now playing details">
            <div className={fullscreen.sidebarHead}>
              <div className={fullscreen.tabs} role="tablist">
                {PANELS.map((item) => (
                  <button
                    key={item.key}
                    type="button"
                    role="tab"
                    aria-selected={panel === item.key}
                    className={`${fullscreen.tab} ${panel === item.key ? fullscreen.tabActive : ""}`}
                    onClick={() =>
                      update({ fullscreenSidebarPanel: item.key })
                    }
                  >
                    {item.label}
                  </button>
                ))}
              </div>
              <button
                type="button"
                className={fullscreen.ctrlBtn}
                onClick={() => update({ fullscreenSidebarOpen: false })}
                aria-label="Hide sidebar"
              >
                <X size={16} />
              </button>
            </div>

            {panel === "lyrics" ? (
              track ? (
                <div
                  className={`${fullscreen.sidebarBody} ${fullscreen.sidebarBodyLyrics}`}
                >
                  <LyricsPanel trackId={track.id} />
                </div>
              ) : (
                <div className={fullscreen.sidebarBody}>
                  <div className={fullscreen.queueEmpty}>
                    Nothing playing.
                  </div>
                </div>
              )
            ) : panel === "info" ? (
              <div className={fullscreen.sidebarBody}>
                {info.length ? (
                  <div className={fullscreen.infoGrid}>
                    {info.map((row) => (
                      <div key={row.label} className={fullscreen.infoItem}>
                        <div className={fullscreen.infoLabel}>{row.label}</div>
                        <div className={fullscreen.infoValue}>{row.value}</div>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className={fullscreen.queueEmpty}>
                    Nothing playing.
                  </div>
                )}
              </div>
            ) : (
              <div className={fullscreen.sidebarBody}>
                {queue.length ? (
                  <div className={fullscreen.queueList}>
                    {queue.map((song, index) => {
                      const active = index === currentIndex;
                      return (
                        <button
                          key={`${song.id}-${index}`}
                          type="button"
                          className={`${fullscreen.queueItem} ${
                            active ? fullscreen.queueItemActive : ""
                          }`}
                          onClick={() => playIndex(index)}
                        >
                          <span className={fullscreen.queueIndex}>
                            {index + 1}
                          </span>
                          <span className={fullscreen.queueArt}>
                            <Artwork
                              coverId={song.coverArt}
                              size={80}
                              rounded="sm"
                              style={{ width: 36, height: 36 }}
                            />
                          </span>
                          <span className={fullscreen.queueMain}>
                            <span className={fullscreen.queueTitleRow}>
                              <span className={fullscreen.queueTitleText}>
                                {song.title}
                              </span>
                              {isExplicit(song) ? <ExplicitBadge /> : null}
                            </span>
                            <span className={fullscreen.queueArtistText}>
                              {song.artist ?? ""}
                            </span>
                          </span>
                        </button>
                      );
                    })}
                  </div>
                ) : (
                  <div className={fullscreen.queueEmpty}>
                    Your queue is empty.
                    <br />
                    Use “Play next” or “Add to queue” from any track.
                  </div>
                )}
              </div>
            )}
          </aside>
        ) : null}
      </div>
      )}
    </section>
  );
}

const AMBIENT_BARS = SPECTRUM_DETAILED_BANDS;

function AmbientVisualizer({ playing }: { playing: boolean }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const smoothedRef = useRef<number[]>(new Array(AMBIENT_BARS).fill(0.06));
  const peaksRef = useRef<number[]>(new Array(AMBIENT_BARS).fill(0.08));

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = 320;
    const height = 64;
    canvas.width = width * dpr;
    canvas.height = height * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    let rafId = 0;
    const step = () => {
      const { bands, detailed, receivedAt } = getSpectrumBands();
      const fresh = playing && performance.now() - receivedAt < 600;
      const smoothed = smoothedRef.current;
      const peaks = peaksRef.current;
      const hasDetailed =
        fresh &&
        detailed.length >= AMBIENT_BARS &&
        detailed.some((v) => v > 0.001);

      ctx.clearRect(0, 0, width, height);

      const mainH = 46;
      const reflectH = 14;
      const baseline = mainH + 1;
      const gap = 5;
      const totalBarW = width - gap * (AMBIENT_BARS - 1);
      const barW = totalBarW / AMBIENT_BARS;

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

        // Power curve adds dynamic contrast so quiet bins stay subtle and
        // beats/vocals/cymbals pop instead of forming a flat wall.
        const shaped = Math.pow(Math.max(0, Math.min(1, raw)), 2.3);
        const target = Math.max(0.04, Math.min(1, 0.04 + shaped * 0.96));

        const prev = smoothed[i];
        const next = prev + (target - prev) * (target > prev ? 0.45 : 0.16);
        smoothed[i] = next;

        if (next >= peaks[i]) {
          peaks[i] = next;
        } else {
          peaks[i] = Math.max(next, peaks[i] - 0.012);
        }

        const x = i * (barW + gap);
        const barH = Math.max(2, next * (mainH - 4));
        const y = baseline - barH;
        const r = Math.min(barW / 2, barH / 2);

        // Main luminous bar
        const grad = ctx.createLinearGradient(0, baseline, 0, y);
        grad.addColorStop(0, "rgba(255, 228, 190, 0.18)");
        grad.addColorStop(0.6, "rgba(255, 245, 230, 0.65)");
        grad.addColorStop(1, "rgba(255, 253, 248, 0.96)");
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.roundRect(x, y, barW, barH, [r, r, 1, 1]);
        ctx.fill();

        // Floating peak-hold dot
        if (peaks[i] > 0.12) {
          const peakY = baseline - Math.max(4, peaks[i] * (mainH - 4)) - 3;
          ctx.fillStyle = "rgba(255, 250, 240, 0.78)";
          ctx.beginPath();
          ctx.roundRect(x, peakY, barW, 2, 1);
          ctx.fill();
        }

        // Soft mirrored reflection
        const refBarH = Math.min(reflectH, barH * 0.3);
        const refGrad = ctx.createLinearGradient(
          0,
          baseline + 1,
          0,
          baseline + 1 + refBarH,
        );
        refGrad.addColorStop(0, "rgba(255, 240, 218, 0.16)");
        refGrad.addColorStop(1, "rgba(255, 240, 218, 0)");
        ctx.fillStyle = refGrad;
        ctx.beginPath();
        ctx.roundRect(x, baseline + 1.5, barW, refBarH, [1, 1, r, r]);
        ctx.fill();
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
 * entire fullscreen overlay (lyrics panel, queue, info grid) every ~200ms. */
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
      <WaveformSeek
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
