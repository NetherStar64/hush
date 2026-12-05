import type { OfflineTrack, Song } from "./types";

/** Convert persisted download metadata into a queueable library track. */
export function offlineTrackToSong(track: OfflineTrack): Song {
  return {
    id: track.id,
    title: track.title,
    artist: track.artist ?? undefined,
    album: track.album ?? undefined,
    coverArt: track.coverArt ?? undefined,
    duration: track.duration ?? undefined,
    suffix: track.format ?? undefined,
  };
}
