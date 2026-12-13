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

  const queueIds = new Set<string>();
  const queueIdsBySongId = new Map<string, string[]>();
  const songIdCursor = new Map<string, number>();

  for (const entry of restoredQueue) {
    if (!entry.queueId) continue;
    queueIds.add(entry.queueId);
    let list = queueIdsBySongId.get(entry.id);
    if (!list) {
      list = [];
      queueIdsBySongId.set(entry.id, list);
    }
    list.push(entry.queueId);
  }

  const restoredBase = source.map((song) => {
    if (song.queueId && !used.has(song.queueId) && queueIds.has(song.queueId)) {
      used.add(song.queueId);
      return song;
    }
    const candidates = queueIdsBySongId.get(song.id);
    if (candidates) {
      let cursor = songIdCursor.get(song.id) ?? 0;
      while (cursor < candidates.length && used.has(candidates[cursor])) {
        cursor += 1;
      }
      if (cursor < candidates.length) {
        const matchedId = candidates[cursor];
        songIdCursor.set(song.id, cursor + 1);
        used.add(matchedId);
        return { ...song, queueId: matchedId };
      }
    }
    return withQueueId(song);
  });

  return { queue: restoredQueue, baseQueue: restoredBase };
}
