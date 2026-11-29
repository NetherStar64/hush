import { useCallback, useEffect, useRef, useState } from "react";

import { dataCache } from "./cache";

export interface AsyncState<T> {
  data: T | null;
  loading: boolean;
  error: string | null;
  reload: () => void;
}

/**
 * Small async data hook with loading / error state. Kept intentionally tiny —
 * the app talks to a local server, so aggressive caching isn't needed.
 */
export function useAsync<T>(
  factory: () => Promise<T>,
  deps: unknown[],
): AsyncState<T> {
  const [data, setData] = useState<T | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);

  const factoryRef = useRef(factory);
  factoryRef.current = factory;

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);

    factoryRef
      .current()
      .then((result) => {
        if (cancelled) return;
        setData(result);
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : String(err));
        setLoading(false);
      });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, nonce]);

  const reload = useCallback(() => setNonce((value) => value + 1), []);

  return { data, loading, error, reload };
}

/**
 * Like `useAsync`, but backed by `dataCache`. The cached value is returned
 * immediately on mount, then refreshed in the background. This gives route
 * views a "stale-while-revalidate" feel: going back to a previously loaded
 * screen shows content instantly instead of a skeleton.
 */
export function useCachedAsync<T>(
  key: string | null,
  factory: () => Promise<T>,
  deps: unknown[],
): AsyncState<T> {
  const cached = key ? dataCache.get<T>(key) : null;
  const [data, setData] = useState<T | null>(cached ?? null);
  const [loading, setLoading] = useState(!cached);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);

  const factoryRef = useRef(factory);
  factoryRef.current = factory;

  useEffect(() => {
    let cancelled = false;
    setError(null);

    if (!key) {
      setData(null);
      setLoading(false);
      return;
    }

    const stale = dataCache.get<T>(key);
    setData(stale ?? null);
    setLoading(!stale);

    factoryRef
      .current()
      .then((result) => {
        if (cancelled) return;
        dataCache.set(key, result);
        setData(result);
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : String(err));
        setLoading(false);
        // Keep stale data visible if a background refresh fails.
        if (stale) setData(stale);
      });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, ...deps, nonce]);

  const reload = useCallback(() => setNonce((value) => value + 1), []);

  return { data, loading, error, reload };
}

/** Debounce a value (used for the search box). */
export function useDebounced<T>(value: T, delay = 320): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(value), delay);
    return () => window.clearTimeout(timer);
  }, [value, delay]);
  return debounced;
}
