/**
 * Small in-memory + persistent cache for async route data and resolved cover
 * URLs.
 *
 * Library metadata is also written to localStorage so a relaunch can show the
 * last known library immediately while the server refreshes in the background.
 * Cover URLs are memory-only: they are resolved per session through the
 * `hushimg://` proxy and need not be persisted in the WebView.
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
const persistMeta = new Map<string, { storedAt: number; bytes: number }>();
let persistMetaLoaded = false;
let persistWrites = 0;
let pruneScheduled = false;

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
      const storageKey = persistKey(key);
      localStorage.removeItem(storageKey);
      persistMeta.delete(storageKey);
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

function loadPersistMeta(): void {
  if (persistMetaLoaded) return;
  persistMetaLoaded = true;
  persistMeta.clear();
  for (const key of persistentKeys()) {
    const raw = localStorage.getItem(key);
    if (!raw) continue;
    try {
      const parsed = JSON.parse(raw) as Entry;
      persistMeta.set(key, {
        storedAt: typeof parsed.storedAt === "number" ? parsed.storedAt : 0,
        bytes: raw.length,
      });
    } catch {
      localStorage.removeItem(key);
    }
  }
}

function prunePersistent(): void {
  try {
    loadPersistMeta();
    let bytes = 0;
    for (const meta of persistMeta.values()) bytes += meta.bytes;
    if (bytes <= MAX_PERSIST_BYTES * 0.75) return;

    const entries = Array.from(persistMeta.entries()).sort(
      (a, b) => a[1].storedAt - b[1].storedAt,
    );
    for (const [key, meta] of entries) {
      if (bytes <= MAX_PERSIST_BYTES * 0.75) break;
      localStorage.removeItem(key);
      persistMeta.delete(key);
      bytes -= meta.bytes;
    }
  } catch {
    // localStorage can be unavailable in private/locked-down contexts.
  }
}

function schedulePrunePersistent(): void {
  if (pruneScheduled) return;
  pruneScheduled = true;
  const run = () => {
    pruneScheduled = false;
    prunePersistent();
  };
  if (typeof window !== "undefined" && "requestIdleCallback" in window) {
    window.requestIdleCallback(run, { timeout: 2000 });
  } else {
    setTimeout(run, 0);
  }
}

function writePersistent(key: string, entry: Entry): void {
  if (!isPersistable(key)) return;
  const storageKey = persistKey(key);
  const serialized = JSON.stringify(entry);
  try {
    localStorage.setItem(storageKey, serialized);
    persistMeta.set(storageKey, {
      storedAt: entry.storedAt,
      bytes: serialized.length,
    });
    persistWrites += 1;
    if (persistWrites % 20 === 0) schedulePrunePersistent();
  } catch {
    prunePersistent();
    try {
      localStorage.setItem(storageKey, serialized);
      persistMeta.set(storageKey, {
        storedAt: entry.storedAt,
        bytes: serialized.length,
      });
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
        if (unprefixed.startsWith(prefix)) {
          localStorage.removeItem(key);
          persistMeta.delete(key);
        }
      }
    } catch {
      // ignore storage failures
    }
  },

  clear(): void {
    store.clear();
    persistMeta.clear();
    persistMetaLoaded = true;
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
