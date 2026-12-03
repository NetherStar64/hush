import type { Song } from "./types";

export type EffectiveReplayGain = "track" | "album";

function albumIdentity(song: Song | undefined): string | null {
  if (!song) return null;
  const albumId = song.albumId?.trim();
  if (albumId) return `id:${albumId}`;
  const album = song.album?.trim();
  if (!album) return null;
  const artist = (song.albumArtist ?? song.artist ?? "").trim().toLowerCase();
  return `name:${artist}::${album.toLowerCase()}`;
}

/**
 * Check whether two adjacent tracks from the same album are in sequential
 * (non-decreasing) disc/track order when numbering metadata is available.
 * If numbering metadata is absent on either track, assume sequential.
 */
function isOrderedAlbumPair(first: Song, second: Song): boolean {
  if (first.id && second.id && first.id === second.id) return false;
  if (first.track == null || second.track == null) return true;

  const discA = first.discNumber ?? 1;
  const discB = second.discNumber ?? 1;
  if (discB > discA) return true;
  if (discB < discA) return false;
  return second.track > first.track;
}

/**
 * Resolve Smart ReplayGain (`auto`) for the current queue position:
 * - Shuffled playback always uses `track` gain so jumps across tracks stay even.
 * - Unshuffled playback uses `album` gain when the current track is part of a
 *   sequential run from the same album (shares an album with its preceding or
 *   following neighbor in non-decreasing track order), preserving intended
 *   album dynamics.
 * - Mixed playlists, standalone singles, or out-of-order tracks use `track` gain.
 */
export function resolveAutoReplayGain(
  queue: Song[],
  currentIndex: number,
  shuffle: boolean,
): EffectiveReplayGain {
  if (shuffle) return "track";
  const current = queue[currentIndex];
  const key = albumIdentity(current);
  if (!current || !key) return "track";

  const prev = currentIndex > 0 ? queue[currentIndex - 1] : undefined;
  if (prev && albumIdentity(prev) === key && isOrderedAlbumPair(prev, current)) {
    return "album";
  }

  const next =
    currentIndex + 1 < queue.length ? queue[currentIndex + 1] : undefined;
  if (next && albumIdentity(next) === key && isOrderedAlbumPair(current, next)) {
    return "album";
  }

  return "track";
}
