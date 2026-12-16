import {
  Heart,
  ListMusic,
  Maximize2,
  Pause,
  PictureInPicture2,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersVertical,
} from "lucide-react";
import { useMemo, useState, type MouseEvent } from "react";
import { Link } from "react-router-dom";

import { api } from "../lib/ipc";
import {
  formatBitrate,
  formatFormat,
  formatSampleRate,
  formatTime,
} from "../lib/format";
import { resolveActiveEqProfile } from "../lib/autoeq";
import type { Song, TrackInfo } from "../lib/types";
import { useContextMenu } from "../store/contextMenu";
import { useEqModal } from "../store/eq";
import { useInspector } from "../store/inspector";
import { useLibrary } from "../store/library";
import { usePlayer } from "../store/player";
import { useSettings } from "../store/settings";
import styles from "../styles/player.module.css";
import ui from "../styles/ui.module.css";
import { Artwork } from "./ui/Artwork";
import { JamReactButton } from "./ui/JamReactions";
import { StarRating } from "./ui/StarRating";
import { TimelineSeek } from "./ui/TimelineSeek";
import { VolumeControl } from "./ui/VolumeControl";

export function PlayerBar({
  variant = "default",
}: {
  /** `visualizer` renders the minimal dock bar shown over the visualizer. */
  variant?: "default" | "visualizer";
}) {
  const minimal = variant === "visualizer";
  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const shuffle = usePlayer((state) => state.shuffle);
  const repeat = usePlayer((state) => state.repeat);
  const replaygain = usePlayer((state) => state.replaygain);
  const gainApplied = usePlayer((state) => state.gainApplied);
  const gainEffectiveMode = usePlayer((state) => state.gainEffectiveMode);
  const toggle = usePlayer((state) => state.toggle);
  const next = usePlayer((state) => state.next);
  const prev = usePlayer((state) => state.prev);
  const setShuffle = usePlayer((state) => state.setShuffle);
  const cycleRepeat = usePlayer((state) => state.cycleRepeat);
  const nowPlayingOpen = usePlayer((state) => state.nowPlayingOpen);
  const setNowPlayingOpen = usePlayer((state) => state.setNowPlayingOpen);
  const queueOpen = usePlayer((state) => state.queueOpen);
  const setQueueOpen = usePlayer((state) => state.setQueueOpen);
  const currentSong = usePlayer((state) => state.queue[state.currentIndex]);
  const stars = useLibrary((state) => state.stars);
  const toggleStar = useLibrary((state) => state.toggleStar);
  const setRating = useLibrary((state) => state.setRating);
  const eqOpen = useEqModal((state) => state.open);
  const toggleEqModal = useEqModal((state) => state.toggleModal);
  const eqConfig = useSettings((state) => state.settings?.eq);
  const audioDevice = useSettings((state) => state.settings?.audioDevice);
  const eqActive = Boolean(eqConfig?.enabled);
  const eqActiveName = useMemo(
    () => (eqConfig ? resolveActiveEqProfile(eqConfig, audioDevice).name : "Flat"),
    [eqConfig, audioDevice],
  );
  const openTrackInspector = useInspector((state) => state.openTrack);

  const quality = useMemo(() => {
    if (!track) return null;
    const parts = [
      formatFormat(track.format),
      track.bitDepth ? `${track.bitDepth}-bit` : null,
      formatSampleRate(track.samplingRate),
      formatBitrate(track.bitRate),
    ].filter(Boolean);
    return parts.length ? parts.join(" · ") : null;
  }, [track]);

  const playing = status === "playing";
  const hasTrack = Boolean(track);

  const rgModeText =
    replaygain === "auto"
      ? `auto · ${gainEffectiveMode === "album" || gainEffectiveMode === "track" ? gainEffectiveMode : "track"}`
      : replaygain;

  const rgLabel =
    replaygain === "off"
      ? null
      : gainApplied != null && Number.isFinite(gainApplied)
        ? `RG ${rgModeText} · ${gainApplied > 0 ? "+" : ""}${gainApplied.toFixed(1)} dB`
        : `RG ${rgModeText}`;

  const isLiked = Boolean(
    track &&
      (stars[`song:${track.id}`] ??
        Boolean(currentSong?.id === track.id && currentSong.starred)),
  );
  const rating = useLibrary((state) =>
    track && !minimal
      ? state.getRating(
          "song",
          track.id,
          currentSong?.id === track.id ? currentSong.userRating : undefined,
        )
      : 0,
  );

  const openTrackMenu = (event: MouseEvent) => {
    if (!track) return;
    event.preventDefault();
    const song: Song =
      currentSong && currentSong.id === track.id
        ? currentSong
        : {
            id: track.id,
            title: track.title,
            artist: track.artist,
            artistId: track.artistId,
            album: track.album,
            albumId: track.albumId,
            albumArtist: track.albumArtist,
            coverArt: track.coverArt,
            duration: track.duration,
            suffix: track.format,
            bitRate: track.bitRate,
            bitDepth: track.bitDepth,
            samplingRate: track.samplingRate,
            channelCount: track.channelCount,
            explicitStatus: track.explicitStatus,
          };
    useContextMenu.getState().open(song, event.clientX, event.clientY);
  };

  return (
    <footer className={styles.bar}>
      <div className={styles.left} onContextMenu={openTrackMenu}>
        <button
          type="button"
          className={styles.artWrap}
          onClick={() => hasTrack && setNowPlayingOpen(true)}
          aria-label="Open fullscreen"
          disabled={!hasTrack}
        >
          <Artwork
            src={track?.coverUrl}
            coverId={track?.coverArt}
            size={120}
            alt={track?.album ?? ""}
          />
        </button>
        <div className={styles.meta}>
          {track?.albumId ? (
            <Link
              to={{
                pathname: `/albums/${track.albumId}`,
                search: `?track=${track.id}`,
              }}
              className={`${styles.title} ${styles.metaLink}`}
              title={track.title}
              onClick={() => queueOpen && setQueueOpen(false)}
            >
              {track.title}
            </Link>
          ) : (
            <span className={styles.title}>
              {track?.title ?? "Nothing playing"}
            </span>
          )}
          {track?.artistId && track.artist ? (
            <Link
              to={`/artists/${track.artistId}`}
              className={`${styles.artist} ${styles.metaLink}`}
              title={track.artist}
              onClick={() => queueOpen && setQueueOpen(false)}
            >
              {track.artist}
            </Link>
          ) : (
            <span className={styles.artist}>
              {track?.artist ?? "Pick something from your library"}
            </span>
          )}
          {!minimal && (quality || rgLabel) && (
            <span className={styles.metaBadges}>
              {quality && track ? (
                <button
                  type="button"
                  className={`${ui.badge} ${ui.badgeSurface}`}
                  style={{ cursor: "pointer" }}
                  title={`${quality} — click for track & mastering info`}
                  onClick={() =>
                    openTrackInspector(
                      track.id,
                      currentSong?.id === track.id ? currentSong : undefined,
                    )
                  }
                >
                  {quality}
                </button>
              ) : null}
              {rgLabel ? (
                <span className={`${ui.badge} ${ui.badgeAccent}`} title={rgLabel}>
                  {rgLabel}
                </span>
              ) : null}
            </span>
          )}
          {track && !minimal ? (
            <div
              className={`${styles.metaRating} ${
                rating > 0 ? styles.metaRatingRated : ""
              }`}
            >
              <StarRating
                value={rating}
                onChange={(next) => setRating("song", track.id, next, rating)}
                label="Song"
                size={13}
              />
            </div>
          ) : null}
        </div>
      </div>

      <div className={styles.center}>
        <div className={styles.controls}>
          <button
            type="button"
            className={`${styles.ctrlBtn} ${shuffle ? styles.ctrlActive : ""}`}
            onClick={() => setShuffle(!shuffle)}
            aria-label="Shuffle"
            aria-pressed={shuffle}
          >
            <Shuffle size={16} />
          </button>
          <button
            type="button"
            className={styles.ctrlBtn}
            onClick={() => prev()}
            aria-label="Previous track"
            disabled={!hasTrack}
          >
            <SkipBack size={18} fill="currentColor" strokeWidth={0} />
          </button>
          <button
            type="button"
            className={styles.playBtn}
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
            className={styles.ctrlBtn}
            onClick={() => next()}
            aria-label="Next track"
            disabled={!hasTrack}
          >
            <SkipForward size={18} fill="currentColor" strokeWidth={0} />
          </button>
          <button
            type="button"
            className={`${styles.ctrlBtn} ${repeat !== "off" ? styles.ctrlActive : ""}`}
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
            {repeat === "one" ? <Repeat1 size={16} /> : <Repeat size={16} />}
          </button>
        </div>

        <PlayerProgress track={track} hasTrack={hasTrack} />
      </div>

      <div className={styles.right}>
        <JamReactButton className={styles.ctrlBtn} placement="up" />
        <button
          type="button"
          className={`${styles.ctrlBtn} ${isLiked ? styles.likeActive : ""}`}
          onClick={() => {
            if (!track) return;
            toggleStar("song", track.id, isLiked);
          }}
          aria-label={isLiked ? "Remove from liked songs" : "Like song"}
          aria-pressed={isLiked}
          title={isLiked ? "Liked" : "Like song"}
          disabled={!hasTrack}
        >
          <Heart size={16} fill={isLiked ? "currentColor" : "none"} />
        </button>

        <button
          type="button"
          className={`${styles.ctrlBtn} ${eqActive || eqOpen ? styles.queueActive : ""}`}
          onClick={() => toggleEqModal()}
          aria-label="Parametric EQ"
          aria-pressed={eqOpen}
          title={
            eqActive
              ? `Parametric EQ: ${eqActiveName}`
              : "Parametric EQ (bypassed)"
          }
        >
          <SlidersVertical size={16} />
        </button>

        <button
          type="button"
          className={`${styles.ctrlBtn} ${queueOpen ? styles.queueActive : ""}`}
          onClick={() => setQueueOpen(!queueOpen)}
          aria-label="Queue"
          aria-pressed={queueOpen}
        >
          <ListMusic size={17} />
        </button>

        <VolumeControl
          className={styles.volumeWrap}
          sliderClassName={styles.volumeSlider}
          buttonClassName={styles.ctrlBtn}
        />

        <button
          type="button"
          className={styles.ctrlBtn}
          onClick={() => void api.toggleMiniPlayer()}
          aria-label="Mini player"
          title="Mini player"
        >
          <PictureInPicture2 size={16} />
        </button>

        <button
          type="button"
          className={`${styles.ctrlBtn} ${nowPlayingOpen ? styles.queueActive : ""}`}
          onClick={() => setNowPlayingOpen(!nowPlayingOpen)}
          aria-label="Fullscreen"
          aria-pressed={nowPlayingOpen}
          title="Fullscreen"
        >
          <Maximize2 size={16} />
        </button>
      </div>
    </footer>
  );
}

/** Progress row isolated from the rest of the player bar so position/duration
 * ticks only re-render this small subtree (~5×/s), not the whole bar. */
function PlayerProgress({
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
    <div className={styles.progressRow}>
      <span className={styles.time}>{formatTime(elapsed)}</span>
      <TimelineSeek
        className={styles.seek}
        value={elapsed}
        max={total}
        height={36}
        disabled={!hasTrack || total <= 0}
        ariaLabel="Seek"
        onPreview={(value) => setPreview(value)}
        onCommit={(value) => {
          setPreview(null);
          seek(value);
        }}
      />
      <span className={styles.time}>{formatTime(total)}</span>
    </div>
  );
}
