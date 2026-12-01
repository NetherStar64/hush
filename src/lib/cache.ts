/**
 * Small in-memory + persistent cache for async route data and resolved cover
 * URLs.
 *
 * Library metadata is also written to localStorage so a relaunch can show the
 * last known library immediately while the server refreshes in the background.
 * Cover URLs are memory-only: they contain server credentials and should not be
 * persisted in the WebView.
 */

interface Entry<T = unknown> {
  value: T;
  expires: number;
  storedAt: number;
}

const MAX_MEMORY_ENTRIES = 600;
const CACHE_TTL_MS = 24 * 60 * 60 * 1000;
const PERSIST_PREFIX = "hush.cache.v1:";
const MAX_PERSIST_BYTES = 1_500_000;

const store = new Map<string, Entry>();
let persistWrites = 0;

function isPersistable(key: string): boolean {
  return !key.startsWith("cover:");
}

function persistKey(key: string): string {
  return `${PERSIST_PREFIX}${key}`;
}

function readPersistent(key: string): Entry | undefined {
  if (!isPersistable(key)) return undefined;
  try {
    const raw = localStorage.getItem(persistKey(key));
    if (!raw) return undefined;
    const entry = JSON.parse(raw) as Entry;
    if (
      !entry ||
      typeof entry.expires !== "number" ||
      entry.expires <= Date.now()
    ) {
      localStorage.removeItem(persistKey(key));
      return undefined;
    }
    return entry;
  } catch {
    return undefined;
  }
}

function persistentKeys(): string[] {
  try {
    return Object.keys(localStorage).filter((key) =>
      key.startsWith(PERSIST_PREFIX),
    );
  } catch {
    return [];
  }
}

function prunePersistent(): void {
  try {
    const entries = persistentKeys()
      .map((key) => {
        const raw = localStorage.getItem(key);
        if (!raw) return null;
        try {
          const parsed = JSON.parse(raw) as Entry;
          return {
            key,
            storedAt:
              typeof parsed.storedAt === "number" ? parsed.storedAt : 0,
            bytes: raw.length,
          };
        } catch {
          localStorage.removeItem(key);
          return null;
        }
      })
      .filter((entry): entry is NonNullable<typeof entry> => entry != null)
      .sort((a, b) => a.storedAt - b.storedAt);

    let bytes = entries.reduce((total, entry) => total + entry.bytes, 0);
    for (const entry of entries) {
      if (bytes <= MAX_PERSIST_BYTES * 0.75) break;
      localStorage.removeItem(entry.key);
      bytes -= entry.bytes;
    }
  } catch {
    // localStorage can be unavailable in private/locked-down contexts.
  }
}

function writePersistent(key: string, entry: Entry): void {
  if (!isPersistable(key)) return;
  try {
    localStorage.setItem(persistKey(key), JSON.stringify(entry));
    persistWrites += 1;
    if (persistWrites % 20 === 0) prunePersistent();
  } catch {
    prunePersistent();
    try {
      localStorage.setItem(persistKey(key), JSON.stringify(entry));
    } catch {
      // Quota exceeded or storage unavailable: memory cache still works.
    }
  }
}

function evictMemory(): void {
  while (store.size > MAX_MEMORY_ENTRIES) {
    const oldest = store.keys().next().value;
    if (oldest == null) break;
    store.delete(oldest);
  }
}

export const dataCache = {
  get<T>(key: string): T | undefined {
    const entry = store.get(key);
    if (entry) {
      if (entry.expires > Date.now()) {
        // Refresh insertion order so the Map behaves like an LRU cache.
        store.delete(key);
        store.set(key, entry);
        return entry.value as T;
      }
      store.delete(key);
    }

    const persisted = readPersistent(key);
    if (persisted) {
      store.set(key, persisted);
      evictMemory();
      return persisted.value as T;
    }
    return undefined;
  },

  set<T>(key: string, value: T): void {
    const now = Date.now();
    const entry: Entry<T> = {
      value,
      expires: now + CACHE_TTL_MS,
      storedAt: now,
    };
    store.set(key, entry);
    evictMemory();
    writePersistent(key, entry);
  },

  has(key: string): boolean {
    return this.get(key) !== undefined;
  },

  /** Drop every entry whose key starts with `prefix`. */
  invalidate(prefix: string): void {
    for (const key of store.keys()) {
      if (key.startsWith(prefix)) store.delete(key);
    }
    try {
      for (const key of persistentKeys()) {
        const unprefixed = key.slice(PERSIST_PREFIX.length);
        if (unprefixed.startsWith(prefix)) localStorage.removeItem(key);
      }
    } catch {
      // ignore storage failures
    }
  },

  clear(): void {
    store.clear();
    try {
      for (const key of persistentKeys()) localStorage.removeItem(key);
    } catch {
      // ignore storage failures
    }
  },
};

export function coverCacheKey(id: string, size: number): string {
  return `cover:${id}:${size}`;
}
