import { AudioLines, Check, Copy, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";

import {
  formatBitrate,
  formatDuration,
  formatFormat,
  formatSampleRate,
  formatTime,
} from "../../lib/format";
import { api } from "../../lib/ipc";
import {
  aggregateAlbumCredits,
  formatBytes,
  formatChannels,
  formatGainDb,
  formatItemDate,
  formatPeak,
  groupCredits,
  type CreditGroup,
} from "../../lib/metadata";
import type { Album, AlbumDetail, Song } from "../../lib/types";
import { useInspector } from "../../store/inspector";
import styles from "../../styles/metadata.module.css";
import { Artwork } from "./Artwork";
import { Modal } from "./Modal";

interface FieldItem {
  label: string;
  value: string;
  mono?: boolean;
  full?: boolean;
  copyValue?: string;
}

function CopyableValue({
  value,
  mono,
  copyValue,
}: {
  value: string;
  mono?: boolean;
  copyValue?: string;
}) {
  const [copied, setCopied] = useState(false);

  const onCopy = () => {
    if (!copyValue) return;
    void navigator.clipboard?.writeText(copyValue).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };

  return (
    <div className={styles.copyRow}>
      <span className={`${styles.value} ${mono ? styles.mono : ""}`}>
        {value}
      </span>
      {copyValue ? (
        <button
          type="button"
          className={styles.copyBtn}
          onClick={onCopy}
          title={copied ? "Copied" : "Copy to clipboard"}
          aria-label="Copy to clipboard"
        >
          {copied ? <Check size={13} /> : <Copy size={13} />}
        </button>
      ) : null}
    </div>
  );
}

function FieldGrid({ title, items }: { title: string; items: FieldItem[] }) {
  if (!items.length) return null;
  return (
    <section className={styles.section}>
      <div className={styles.sectionTitle}>{title}</div>
      <div className={styles.grid}>
        {items.map((item) => (
          <div
            key={item.label}
            className={`${styles.row} ${item.full ? styles.rowFull : ""}`}
          >
            <span className={styles.label}>{item.label}</span>
            <CopyableValue
              value={item.value}
              mono={item.mono}
              copyValue={item.copyValue}
            />
          </div>
        ))}
      </div>
    </section>
  );
}

function CreditsSection({
  groups,
  onNavigateArtist,
}: {
  groups: CreditGroup[];
  onNavigateArtist: (artistId: string) => void;
}) {
  if (!groups.length) return null;
  return (
    <section className={styles.section}>
      <div className={styles.sectionTitle}>Mastering &amp; Production Credits</div>
      <div className={styles.creditsList}>
        {groups.map((group) => (
          <div key={group.roleLabel} className={styles.creditRow}>
            <span className={styles.creditRole}>{group.roleLabel}</span>
            <div className={styles.creditChips}>
              {group.entries.map((entry, idx) =>
                entry.artistId ? (
                  <button
                    key={`${entry.name}-${idx}`}
                    type="button"
                    className={`${styles.creditChip} ${styles.creditChipLink}`}
                    onClick={() => onNavigateArtist(entry.artistId!)}
                  >
                    {entry.name}
                  </button>
                ) : (
                  <span key={`${entry.name}-${idx}`} className={styles.creditChip}>
                    {entry.name}
                  </span>
                ),
              )}
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}

function buildReleaseFields(album?: Album | null, song?: Song | null): FieldItem[] {
  const items: FieldItem[] = [];
  if (album?.version?.trim()) {
    items.push({ label: "Edition / Remaster", value: album.version.trim() });
  }
  if (album?.releaseTypes?.length) {
    items.push({
      label: "Release type",
      value: album.releaseTypes
        .map((t) => t.replace(/\b\w/g, (c) => c.toUpperCase()))
        .join(" · "),
    });
  }
  if (album?.recordLabels?.length) {
    items.push({
      label: album.recordLabels.length > 1 ? "Record labels" : "Record label",
      value: album.recordLabels.map((l) => l.name).filter(Boolean).join(", "),
    });
  }
  if (album?.catalogNumber?.trim()) {
    items.push({
      label: "Catalog number",
      value: album.catalogNumber.trim(),
      mono: true,
      copyValue: album.catalogNumber.trim(),
    });
  }
  const releaseDate = formatItemDate(album?.releaseDate);
  if (releaseDate) {
    items.push({ label: "Release date", value: releaseDate });
  } else if (album?.year ?? song?.year) {
    items.push({ label: "Year", value: String(album?.year ?? song?.year) });
  }
  const origDate = formatItemDate(album?.originalReleaseDate);
  if (origDate && origDate !== releaseDate) {
    items.push({ label: "Original release", value: origDate });
  }
  if (song?.isrc?.length) {
    const isrcText = song.isrc.join(", ");
    items.push({
      label: "ISRC",
      value: isrcText,
      mono: true,
      copyValue: song.isrc[0],
    });
  }
  const mbid = song?.musicBrainzId?.trim() || album?.musicBrainzId?.trim();
  if (mbid) {
    items.push({
      label: song?.musicBrainzId ? "MusicBrainz Recording ID" : "MusicBrainz Release ID",
      value: mbid,
      mono: true,
      full: true,
      copyValue: mbid,
    });
  }
  if (album?.discTitles?.length) {
    items.push({
      label: "Disc titles",
      value: album.discTitles
        .map((d) => `Disc ${d.disc}: ${d.title}`)
        .join(" · "),
      full: true,
    });
  }
  if (song?.comment?.trim()) {
    items.push({
      label: "Comment",
      value: song.comment.trim(),
      full: true,
    });
  }
  if (song?.path?.trim()) {
    items.push({
      label: "Server path",
      value: song.path.trim(),
      mono: true,
      full: true,
    });
  }
  return items;
}

function TrackInspectorBody({
  songId,
  initialSong,
  onNavigateArtist,
  onClose,
}: {
  songId: string;
  initialSong?: Song;
  onNavigateArtist: (artistId: string) => void;
  onClose: () => void;
}) {
  const [song, setSong] = useState<Song | null>(initialSong ?? null);
  const [album, setAlbum] = useState<Album | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setSong(initialSong ?? null);
    setAlbum(null);
    setLoading(true);

    void api
      .getSong(songId)
      .then(async (fetched) => {
        if (cancelled) return;
        setSong(fetched);
        if (fetched.albumId) {
          try {
            const detail = await api.getAlbum(fetched.albumId);
            if (!cancelled) setAlbum(detail.album);
          } catch {
            /* album fetch is best-effort */
          }
        }
      })
      .catch(() => {
        /* keep initialSong if server lookup fails */
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [songId, initialSong]);

  const audioFields = useMemo<FieldItem[]>(() => {
    if (!song) return [];
    const items: FieldItem[] = [];
    const fmt = formatFormat(song.suffix);
    if (fmt) {
      const codec = song.contentType ? `${fmt} (${song.contentType})` : fmt;
      items.push({ label: "Format / Codec", value: codec });
    }
    const resolution = [
      song.bitDepth ? `${song.bitDepth}-bit` : null,
      formatSampleRate(song.samplingRate),
    ]
      .filter(Boolean)
      .join(" / ");
    if (resolution) {
      items.push({ label: "Resolution", value: resolution });
    }
    const channels = formatChannels(song.channelCount);
    if (channels) {
      items.push({ label: "Channels", value: channels });
    }
    const bitrate = formatBitrate(song.bitRate);
    if (bitrate) {
      items.push({ label: "Bitrate", value: bitrate });
    }
    if (song.duration) {
      items.push({ label: "Duration", value: formatTime(song.duration) });
    }
    const size = formatBytes(song.size);
    if (size) {
      items.push({ label: "File size", value: size });
    }
    if (song.track) {
      const discText = song.discNumber ? `Disc ${song.discNumber} · ` : "";
      items.push({ label: "Track", value: `${discText}#${song.track}` });
    }
    if (song.bpm) {
      items.push({ label: "Tempo", value: `${song.bpm} BPM` });
    }
    return items;
  }, [song]);

  const rgFields = useMemo<FieldItem[]>(() => {
    const rg = song?.replayGain;
    if (!rg) return [];
    const items: FieldItem[] = [];
    const trackGain = formatGainDb(rg.trackGain);
    if (trackGain) items.push({ label: "Track gain", value: trackGain });
    const trackPeak = formatPeak(rg.trackPeak);
    if (trackPeak) items.push({ label: "Track peak", value: trackPeak });
    const albumGain = formatGainDb(rg.albumGain);
    if (albumGain) items.push({ label: "Album gain", value: albumGain });
    const albumPeak = formatPeak(rg.albumPeak);
    if (albumPeak) items.push({ label: "Album peak", value: albumPeak });
    const baseGain = formatGainDb(rg.baseGain);
    if (baseGain) items.push({ label: "Base gain", value: baseGain });
    return items;
  }, [song]);

  const releaseFields = useMemo(
    () => buildReleaseFields(album, song),
    [album, song],
  );

  const credits = useMemo(
    () => groupCredits(song?.contributors, song?.displayComposer),
    [song],
  );

  const summaryPills = useMemo(() => {
    if (!song) return [];
    const pills: string[] = [];
    const fmt = formatFormat(song.suffix);
    if (fmt) pills.push(fmt);
    const res = [
      song.bitDepth ? `${song.bitDepth}-bit` : null,
      formatSampleRate(song.samplingRate),
    ]
      .filter(Boolean)
      .join(" / ");
    if (res) pills.push(res);
    const ch = formatChannels(song.channelCount);
    if (ch) pills.push(ch);
    const br = formatBitrate(song.bitRate);
    if (br) pills.push(br);
    const sz = formatBytes(song.size);
    if (sz) pills.push(sz);
    return pills;
  }, [song]);

  return (
    <>
      <div className={styles.header}>
        <div className={styles.headerLeft}>
          {song ? (
            <div className={styles.art}>
              <Artwork coverId={song.coverArt} size={120} alt={song.album ?? ""} />
            </div>
          ) : null}
          <div className={styles.headerText}>
            <span className={styles.eyebrow}>Track &amp; Mastering Info</span>
            <div className={styles.titleRow}>
              <span className={styles.title}>{song?.title ?? "Loading…"}</span>
              {album?.version?.trim() ? (
                <span className={styles.editionPill}>
                  {album.version.trim()}
                </span>
              ) : null}
            </div>
            {song ? (
              <span className={styles.subtitle}>
                {[song.artist, song.album].filter(Boolean).join(" — ")}
              </span>
            ) : null}
          </div>
        </div>
        <div className={styles.headerActions}>
          <button
            type="button"
            className={styles.actionBtn}
            onClick={() => {
              void api.openSpectrogram({
                songId,
                title: song?.title ?? null,
                artist: song?.artist ?? null,
                duration: song?.duration ?? null,
              });
            }}
            title="Open spectrogram in a separate window"
            aria-label="Open spectrogram"
          >
            <AudioLines size={14} />
            <span>Spectrogram</span>
          </button>
          <button
            type="button"
            className={styles.closeBtn}
            onClick={onClose}
            aria-label="Close inspector"
          >
            <X size={16} />
          </button>
        </div>
      </div>

      {summaryPills.length ? (
        <div className={styles.pills}>
          {summaryPills.map((pill) => (
            <span key={pill} className={styles.summaryPill}>
              {pill}
            </span>
          ))}
        </div>
      ) : null}

      <div className={styles.scroll}>
        {loading && !song ? (
          <div className={styles.loading}>Loading track metadata…</div>
        ) : null}

        <FieldGrid title="Audio & Codec" items={audioFields} />
        <FieldGrid title="ReplayGain & Peaks" items={rgFields} />
        <FieldGrid title="Release & Mastering" items={releaseFields} />
        <CreditsSection groups={credits} onNavigateArtist={onNavigateArtist} />

        {!loading &&
        !audioFields.length &&
        !rgFields.length &&
        !releaseFields.length &&
        !credits.length ? (
          <div className={styles.emptyNote}>
            No extended metadata was reported by the server for this track.
          </div>
        ) : null}
      </div>
    </>
  );
}

function AlbumInspectorBody({
  detail,
  onNavigateArtist,
  onClose,
}: {
  detail: AlbumDetail;
  onNavigateArtist: (artistId: string) => void;
  onClose: () => void;
}) {
  const { album, songs } = detail;

  const audioFields = useMemo<FieldItem[]>(() => {
    const items: FieldItem[] = [];
    const formats = [...new Set(songs.map((s) => formatFormat(s.suffix)).filter(Boolean))];
    if (formats.length) {
      items.push({ label: "Format", value: formats.join(" / ") });
    }
    const resolutions = [
      ...new Set(
        songs
          .map((s) =>
            [s.bitDepth ? `${s.bitDepth}-bit` : null, formatSampleRate(s.samplingRate)]
              .filter(Boolean)
              .join(" / "),
          )
          .filter(Boolean),
      ),
    ];
    if (resolutions.length) {
      items.push({ label: "Resolution", value: resolutions.join(" · ") });
    }
    const channels = [
      ...new Set(songs.map((s) => formatChannels(s.channelCount)).filter(Boolean)),
    ];
    if (channels.length) {
      items.push({ label: "Channels", value: channels.join(" · ") });
    }
    const totalDuration =
      album.duration ?? songs.reduce((sum, s) => sum + (s.duration ?? 0), 0);
    if (totalDuration > 0) {
      items.push({
        label: "Length",
        value: `${songs.length} tracks · ${formatDuration(totalDuration)}`,
      });
    }
    const totalBytes = songs.reduce((sum, s) => sum + (s.size ?? 0), 0);
    const sizeText = formatBytes(totalBytes);
    if (sizeText) {
      items.push({ label: "Total size", value: sizeText });
    }
    return items;
  }, [album, songs]);

  const rgFields = useMemo<FieldItem[]>(() => {
    const sample = songs.find(
      (s) =>
        s.replayGain?.albumGain != null || s.replayGain?.albumPeak != null,
    )?.replayGain;
    if (!sample) return [];
    const items: FieldItem[] = [];
    const albumGain = formatGainDb(sample.albumGain);
    if (albumGain) items.push({ label: "Album gain", value: albumGain });
    const albumPeak = formatPeak(sample.albumPeak);
    if (albumPeak) items.push({ label: "Album peak", value: albumPeak });
    return items;
  }, [songs]);

  const releaseFields = useMemo(() => buildReleaseFields(album, null), [album]);
  const credits = useMemo(() => aggregateAlbumCredits(songs), [songs]);

  const summaryPills = useMemo(() => {
    const pills: string[] = [];
    for (const item of audioFields.slice(0, 4)) {
      pills.push(item.value);
    }
    return pills;
  }, [audioFields]);

  return (
    <>
      <div className={styles.header}>
        <div className={styles.headerLeft}>
          <div className={styles.art}>
            <Artwork coverId={album.coverArt} size={120} alt={album.name} />
          </div>
          <div className={styles.headerText}>
            <span className={styles.eyebrow}>Release &amp; Mastering Info</span>
            <div className={styles.titleRow}>
              <span className={styles.title}>{album.name}</span>
              {album.version?.trim() ? (
                <span className={styles.editionPill}>{album.version.trim()}</span>
              ) : null}
            </div>
            <span className={styles.subtitle}>
              {[album.artist, album.genre].filter(Boolean).join(" · ")}
            </span>
          </div>
        </div>
        <button
          type="button"
          className={styles.closeBtn}
          onClick={onClose}
          aria-label="Close inspector"
        >
          <X size={16} />
        </button>
      </div>

      {summaryPills.length ? (
        <div className={styles.pills}>
          {summaryPills.map((pill) => (
            <span key={pill} className={styles.summaryPill}>
              {pill}
            </span>
          ))}
        </div>
      ) : null}

      <div className={styles.scroll}>
        <FieldGrid title="Audio Summary" items={audioFields} />
        <FieldGrid title="Album ReplayGain" items={rgFields} />
        <FieldGrid title="Release & Mastering" items={releaseFields} />
        <CreditsSection groups={credits} onNavigateArtist={onNavigateArtist} />
      </div>
    </>
  );
}

export function MetadataInspector() {
  const target = useInspector((state) => state.target);
  const close = useInspector((state) => state.close);
  const navigate = useNavigate();

  const onNavigateArtist = (artistId: string) => {
    close();
    navigate(`/artists/${artistId}`);
  };

  const title =
    target?.kind === "album"
      ? "Release & Mastering Info"
      : "Track & Mastering Info";

  return (
    <Modal
      open={Boolean(target)}
      title={title}
      onClose={close}
      className={styles.modal}
    >
      {target?.kind === "track" ? (
        <TrackInspectorBody
          songId={target.songId}
          initialSong={target.initialSong}
          onNavigateArtist={onNavigateArtist}
          onClose={close}
        />
      ) : target?.kind === "album" ? (
        <AlbumInspectorBody
          detail={target.detail}
          onNavigateArtist={onNavigateArtist}
          onClose={close}
        />
      ) : null}
    </Modal>
  );
}
