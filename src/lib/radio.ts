import type { Song } from "./types";

/** Keep radio additions unique by track ID and exclude tracks already queued. */
export function selectRadioTracks(
  candidates: Song[],
  seenIds: ReadonlySet<string>,
  limit = 30,
): Song[] {
  if (limit <= 0) return [];
  const added = new Set<string>();
  const selected: Song[] = [];
  for (const song of candidates) {
    if (!song.id || seenIds.has(song.id) || added.has(song.id)) continue;
    selected.push(song);
    added.add(song.id);
    if (selected.length >= limit) break;
  }
  return selected;
}

/**
 * Build the radio "playlist" shown on the radio page: the seed first, followed
 * by unique similar tracks (never repeating the seed).
 */
export function buildRadioMix(
  seed: Song,
  candidates: Song[],
  limit = 30,
): Song[] {
  return [seed, ...selectRadioTracks(candidates, new Set([seed.id]), limit)];
}

export type RadioKind = "track" | "artist";

/** Optional navigation state so the radio page can render without refetching. */
export interface RadioNavState {
  seed?: Song;
  artistName?: string;
  artistImageUrl?: string | null;
}

/** Route to the radio preview page for a track or an artist. */
export function radioPath(kind: RadioKind, id: string): string {
  return `/radio/${kind}/${encodeURIComponent(id)}`;
}

/** Fetch another radio batch when only a few queued tracks remain. */
export function shouldExtendRadio(
  queueLength: number,
  currentIndex: number,
  remainingThreshold = 3,
): boolean {
  const remaining = queueLength - currentIndex - 1;
  return remaining >= 0 && remaining <= remainingThreshold;
}
