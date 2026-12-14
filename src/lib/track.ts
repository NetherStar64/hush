import type { Song, TrackInfo } from "./types";

/** Case-insensitive, numeric-aware collation for titles and artists. */
const sortCollator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

function discOf(song: Song): number {
  const disc = song.discNumber;
  return disc != null && disc > 0 ? disc : 1;
}

/** Track numbers below 1 are treated as missing, like the disc number above. */
function trackOf(song: Song): number {
  const track = song.track;
  return track != null && track > 0 ? track : Number.POSITIVE_INFINITY;
}

/** Convert a library song into the metadata shape the Rust player expects. */
export function songToTrack(song: Song): TrackInfo {
  return {
    id: song.id,
    title: song.title,
    artist: song.artist,
    artistId: song.artistId,
    album: song.album,
    albumId: song.albumId,
    albumArtist: song.albumArtist,
    coverArt: song.coverArt,
    duration: song.duration,
    format: song.suffix,
    bitRate: song.bitRate,
    bitDepth: song.bitDepth,
    samplingRate: song.samplingRate,
    channelCount: song.channelCount,
    explicitStatus: song.explicitStatus,
    isrc: song.isrc,
  };
}

/**
 * Put an album's songs in listening order: discs ascending, then track numbers,
 * then title.
 *
 * Servers don't always return `getAlbum` songs in track order. Navidrome, for
 * instance, falls back to artist-then-title order when an album has no usable
 * disc/track numbers, which makes untagged albums look shuffled. Re-applying
 * the expected order here keeps the list stable and independent of the
 * server's tie breaking; for correctly ordered albums this is a no-op.
 */
export function sortAlbumSongs(songs: Song[]): Song[] {
  return [...songs].sort((a, b) => {
    const byDisc = discOf(a) - discOf(b);
    if (byDisc !== 0) return byDisc;

    // Untagged tracks sort after numbered ones within their disc. Compare the
    // keys directly: subtracting the sentinel `Infinity` yields `NaN`.
    const trackA = trackOf(a);
    const trackB = trackOf(b);
    if (trackA !== trackB) return trackA < trackB ? -1 : 1;

    const byTitle = sortCollator.compare(a.title ?? "", b.title ?? "");
    if (byTitle !== 0) return byTitle;

    // Fully deterministic tie breaker, e.g. duplicate titles on one album.
    const byArtist = sortCollator.compare(a.artist ?? "", b.artist ?? "");
    if (byArtist !== 0) return byArtist;

    return a.id.localeCompare(b.id);
  });
}
