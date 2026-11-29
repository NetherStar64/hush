import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ChevronDown,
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
import { getSpectrumBands, SPECTRUM_BANDS } from "../lib/spectrum";
import type { FullscreenPanel, Settings, TrackInfo } from "../lib/types";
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
  const toggleMini = usePlayer((state) => state.toggleMini);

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

  const [ambient, setAmbient] = useState(false);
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
    if (!open && ambient) {
      setAmbient(false);
    }
  }, [open, osFullscreen, ambient]);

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
            onClick={() => setAmbient((prev) => !prev)}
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

const AMBIENT_BARS = 24;

function AmbientVisualizer({ playing }: { playing: boolean }) {
  const barRefs = useRef<(HTMLSpanElement | null)[]>([]);
  const smoothedRef = useRef<number[]>(new Array(AMBIENT_BARS).fill(0.12));

  useEffect(() => {
    let rafId = 0;
    const step = () => {
      const { bands, receivedAt } = getSpectrumBands();
      const fresh = playing && performance.now() - receivedAt < 600;
      const smoothed = smoothedRef.current;

      for (let i = 0; i < AMBIENT_BARS; i++) {
        let target = 0.1;
        if (fresh && bands.length >= SPECTRUM_BANDS) {
          const pos = (i / (AMBIENT_BARS - 1)) * (SPECTRUM_BANDS - 1);
          const lo = Math.floor(pos);
          const hi = Math.min(SPECTRUM_BANDS - 1, lo + 1);
          const t = pos - lo;
          const raw = (bands[lo] ?? 0) * (1 - t) + (bands[hi] ?? 0) * t;
          target = Math.max(0.1, Math.min(1, 0.12 + raw * 0.88));
        }
        const prev = smoothed[i];
        const next = prev + (target - prev) * (target > prev ? 0.35 : 0.14);
        smoothed[i] = next;
        const el = barRefs.current[i];
        if (el) el.style.transform = `scaleY(${next.toFixed(3)})`;
      }
      rafId = requestAnimationFrame(step);
    };
    rafId = requestAnimationFrame(step);
    return () => cancelAnimationFrame(rafId);
  }, [playing]);

  return (
    <div className={fullscreen.ambientVisualizer} aria-hidden="true">
      {Array.from({ length: AMBIENT_BARS }, (_, i) => (
        <span
          key={i}
          ref={(el) => {
            barRefs.current[i] = el;
          }}
          className={fullscreen.ambientBar}
        />
      ))}
    </div>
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
