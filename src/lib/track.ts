import type { Song, TrackInfo } from "./types";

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
