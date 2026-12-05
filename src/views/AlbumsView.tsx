import { useEffect, useRef, useState } from "react";

import { AlbumCard } from "../components/library/AlbumCard";
import { EmptyState } from "../components/ui/EmptyState";
import { CardSkeletonGrid } from "../components/ui/States";
import { ViewSearchBar } from "../components/ui/ViewSearchBar";
import { NotConfigured } from "../components/ui/NotConfigured";
import { api } from "../lib/ipc";
import { dataCache } from "../lib/cache";
import { nextPageOffset, pageHasMore } from "../lib/pagination";
import type { Album } from "../lib/types";
import { useDebounced } from "../lib/useAsync";
import { useConfigured } from "../lib/hooks";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

const PAGE_SIZE = 120;

const SORTS = [
  { value: "newest", label: "Recently added" },
  { value: "recent", label: "Recently played" },
  { value: "frequent", label: "Most played" },
  { value: "alphabetical", label: "A → Z" },
  { value: "random", label: "Random" },
  { value: "starred", label: "Starred" },
];

export function AlbumsView() {
  const configured = useConfigured();
  const [sort, setSort] = useState("newest");
  const [query, setQuery] = useState("");
  const term = useDebounced(query, 300).trim();
  const [albums, setAlbums] = useState<Album[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const requestIdRef = useRef(0);

  const cacheKey = term ? `albums:search:${term}` : `albums:list:${sort}`;
  const fetchPage = (offset: number) =>
    term
      ? api.searchAlbums(term, PAGE_SIZE, offset)
      : api.getAlbums(sort, PAGE_SIZE, offset);

  useEffect(() => {
    const requestId = ++requestIdRef.current;
    let cancelled = false;
    setError(null);
    setLoadingMore(false);

    if (!configured) {
      setAlbums([]);
      setDone(true);
      setLoading(false);
      return;
    }

    setLoading(true);
    setAlbums([]);
    setDone(false);
    const cached = dataCache.get<Album[]>(`${cacheKey}:0`);
    if (cached) {
      setAlbums(cached);
      setDone(!pageHasMore(cached, PAGE_SIZE));
      setLoading(false);
    }

    fetchPage(0)
      .then((page) => {
        if (cancelled) return;
        dataCache.set(`${cacheKey}:0`, page);
        setAlbums(page);
        setDone(!pageHasMore(page, PAGE_SIZE));
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
      if (requestIdRef.current === requestId) requestIdRef.current += 1;
    };
    // `fetchPage` closes over the current sort/query, represented by cacheKey.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cacheKey, configured, reloadKey]);

  const loadMore = async () => {
    if (loading || loadingMore || done) return;
    const requestId = requestIdRef.current;
    setLoadingMore(true);
    try {
      const page = await fetchPage(nextPageOffset(albums.length));
      if (requestIdRef.current !== requestId) return;
      setAlbums((current) => [...current, ...page]);
      setDone(!pageHasMore(page, PAGE_SIZE));
    } catch (err) {
      if (requestIdRef.current === requestId) setError(String(err));
    } finally {
      if (requestIdRef.current === requestId) setLoadingMore(false);
    }
  };

  if (!configured) return <NotConfigured />;

  const subtitle = loading
    ? "Loading albums…"
    : `${albums.length}${done ? "" : "+"} ${albums.length === 1 ? "album" : "albums"}`;

  return (
    <div className={styles.page}>
      <div className={styles.pageHead}>
        <div>
          <h1 className={styles.pageTitle}>Albums</h1>
          <div className={styles.pageSubtitle}>
            {term ? `Results for “${term}” · ${subtitle}` : subtitle}
          </div>
        </div>
        {term ? null : (
          <div className={styles.headActions}>
            <select
              className={ui.select}
              style={{ width: 186 }}
              value={sort}
              onChange={(event) => setSort(event.target.value)}
              aria-label="Sort albums"
            >
              {SORTS.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          </div>
        )}
      </div>

      <ViewSearchBar
        value={query}
        onChange={setQuery}
        placeholder="Search albums"
        ariaLabel="Search albums"
      />

      {error && !albums.length ? (
        <div className={styles.loadMore}>
          <p role="alert">{error}</p>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={() => setReloadKey((key) => key + 1)}
          >
            Retry
          </button>
        </div>
      ) : loading && !albums.length ? (
        <CardSkeletonGrid count={12} />
      ) : albums.length ? (
        <>
          {error ? <p role="alert">Could not load more albums: {error}</p> : null}
          <div className={`${styles.grid} ${styles.gridWide}`}>
            {albums.map((album, index) => (
              <div
                key={album.id}
                className={styles.gridItem}
                style={{ animationDelay: `${Math.min(index * 25, 420)}ms` }}
              >
                <AlbumCard album={album} />
              </div>
            ))}
          </div>
          {!done ? (
            <div className={styles.loadMore}>
              <button
                type="button"
                className={`${ui.button} ${ui.ghost}`}
                onClick={() => void loadMore()}
                disabled={loadingMore}
              >
                {loadingMore ? "Loading…" : "Load more albums"}
              </button>
            </div>
          ) : null}
        </>
      ) : term ? (
        <EmptyState
          title="No albums match"
          text={`Nothing found for “${term}”.`}
        />
      ) : (
        <EmptyState
          title="No albums"
          text="Your server did not return any albums for this view."
        />
      )}
    </div>
  );
}
