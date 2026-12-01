import type { Song } from "./types";

let queueSequence = 0;

/** Create a fresh identity for one queue occurrence. */
export function nextQueueId(): string {
  queueSequence += 1;
  return `q-${Date.now().toString(36)}-${queueSequence.toString(36)}`;
}

/** Clone a song into a new queue entry. */
export function withQueueId(song: Song): Song {
  return { ...song, queueId: nextQueueId() };
}

/** Add identities to older saved queues that predate `queueId`. */
export function ensureQueueIds(songs: Song[]): Song[] {
  return songs.map((song) => (song.queueId ? song : withQueueId(song)));
}

export function findQueueIndex(items: Song[], queueId: string | undefined): number {
  if (!queueId) return -1;
  return items.findIndex((song) => song.queueId === queueId);
}

/**
 * Restore queue identities from disk. `baseQueue` may predate queue IDs, so
 * match it to the queue by song id while ensuring each occurrence stays
 * distinct.
 */
export function hydrateQueue(
  queue: Song[],
  baseQueue: Song[] | undefined,
): { queue: Song[]; baseQueue: Song[] } {
  const restoredQueue = ensureQueueIds(queue);
  const source = baseQueue?.length ? baseQueue : restoredQueue;
  const used = new Set<string>();

  const restoredBase = source.map((song) => {
    if (
      song.queueId &&
      !used.has(song.queueId) &&
      restoredQueue.some((entry) => entry.queueId === song.queueId)
    ) {
      used.add(song.queueId);
      return song;
    }
    const match = restoredQueue.find(
      (entry) =>
        entry.queueId &&
        !used.has(entry.queueId) &&
        entry.id === song.id,
    );
    if (match?.queueId) {
      used.add(match.queueId);
      return { ...song, queueId: match.queueId };
    }
    return withQueueId(song);
  });

  return { queue: restoredQueue, baseQueue: restoredBase };
}
