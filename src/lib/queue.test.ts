import { describe, expect, it } from "vitest";

import {
  ensureQueueIds,
  findQueueIndex,
  hydrateQueue,
  withQueueId,
} from "./queue";
import type { Song } from "./types";

function song(id: string, title = id): Song {
  return { id, title };
}

describe("queue identities", () => {
  it("gives duplicate songs distinct identities", () => {
    const first = withQueueId(song("1"));
    const second = withQueueId(song("1"));
    expect(first.queueId).toBeTruthy();
    expect(second.queueId).toBeTruthy();
    expect(first.queueId).not.toBe(second.queueId);
  });

  it("adds identities to legacy entries", () => {
    const entries = ensureQueueIds([song("1"), song("2")]);
    expect(entries.every((entry) => Boolean(entry.queueId))).toBe(true);
    expect(new Set(entries.map((entry) => entry.queueId)).size).toBe(2);
  });

  it("matches a legacy base queue to distinct queue occurrences", () => {
    const queue = [withQueueId(song("a")), withQueueId(song("b")), withQueueId(song("a"))];
    const base = [song("a"), song("b"), song("a")];
    const restored = hydrateQueue(queue, base);

    expect(restored.queue).toEqual(queue);
    expect(restored.baseQueue.map((entry) => entry.queueId)).toEqual(
      queue.map((entry) => entry.queueId),
    );
    expect(new Set(restored.baseQueue.map((entry) => entry.queueId)).size).toBe(3);
  });

  it("finds entries by queue identity, not song id", () => {
    const first = withQueueId(song("same"));
    const second = withQueueId(song("same"));
    const items = [first, second];
    expect(findQueueIndex(items, second.queueId)).toBe(1);
    expect(findQueueIndex(items, "missing")).toBe(-1);
  });
});
