import { useEffect, useMemo, useRef, useState } from "react";

import { ArtistCard } from "../components/library/ArtistCard";
import { EmptyState } from "../components/ui/EmptyState";
import { ErrorState } from "../components/ui/ErrorState";
import { NotConfigured } from "../components/ui/NotConfigured";
import { CardSkeletonGrid, Loading } from "../components/ui/States";
import { ViewSearchBar } from "../components/ui/ViewSearchBar";
import { useConfigured } from "../lib/hooks";
import { dataCache } from "../lib/cache";
import { api } from "../lib/ipc";
import { nextPageOffset, pageHasMore } from "../lib/pagination";
import type { Artist } from "../lib/types";
import { useDebounced } from "../lib/useAsync";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

const PAGE_SIZE = 120;

export function ArtistsView() {
  const configured = useConfigured();
  const [query, setQuery] = useState("");
  const term = useDebounced(query, 300).trim();
  const [artists, setArtists] = useState<Artist[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [done, setDone] = useState(true);
  const [visibleCount, setVisibleCount] = useState(PAGE_SIZE);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const requestIdRef = useRef(0);

  const searchKey = `artists:search:${term}:0`;

  useEffect(() => {
    const requestId = ++requestIdRef.current;
    let cancelled = false;
    setError(null);
    setLoadingMore(false);
    setVisibleCount(PAGE_SIZE);

    if (!configured) {
      setArtists([]);
      setDone(true);
      setLoading(false);
      return;
    }

    setLoading(true);
    setArtists([]);
    if (term) {
      setDone(false);
      const cached = dataCache.get<Artist[]>(searchKey);
      if (cached) {
        setArtists(cached);
        setDone(!pageHasMore(cached, PAGE_SIZE));
        setLoading(false);
      }
      api
        .getArtistsPage(term, PAGE_SIZE, 0)
        .then((page) => {
          if (cancelled) return;
          dataCache.set(searchKey, page);
          setArtists(page);
          setDone(!pageHasMore(page, PAGE_SIZE));
        })
        .catch((err: unknown) => {
          if (!cancelled) setError(String(err));
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    } else {
      const cached = dataCache.get<Artist[]>("artists:list");
      if (cached) {
        setArtists(cached);
        setDone(true);
        setLoading(false);
      } else {
        setDone(true);
      }
      api
        .getArtists()
        .then((list) => {
          if (cancelled) return;
          dataCache.set("artists:list", list);
          setArtists(list);
          setDone(true);
        })
        .catch((err: unknown) => {
          if (!cancelled) setError(String(err));
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    }

    return () => {
      cancelled = true;
      if (requestIdRef.current === requestId) requestIdRef.current += 1;
    };
  }, [configured, term, reloadKey, searchKey]);

  const visibleArtists = useMemo(
    () => artists.slice(0, visibleCount),
    [artists, visibleCount],
  );

  const loadMore = async () => {
    if (loading || loadingMore) return;
    if (!term) {
      setVisibleCount((count) => Math.min(artists.length, count + PAGE_SIZE));
      return;
    }
    if (done) return;

    const requestId = requestIdRef.current;
    setLoadingMore(true);
    try {
      const page = await api.getArtistsPage(
        term,
        PAGE_SIZE,
        nextPageOffset(artists.length),
      );
      if (requestIdRef.current !== requestId) return;
      setArtists((current) => [...current, ...page]);
      setDone(!pageHasMore(page, PAGE_SIZE));
    } catch (err) {
      if (requestIdRef.current === requestId) setError(String(err));
    } finally {
      if (requestIdRef.current === requestId) setLoadingMore(false);
    }
  };

  if (!configured) return <NotConfigured />;

  const hasMore = term ? !done : artists.length > visibleCount;
  const subtitle = loading && !artists.length
    ? "Loading artists…"
    : term
      ? `${artists.length}${done ? "" : "+"} matching artists`
      : `${artists.length} artists`;

  return (
    <div className={styles.page}>
      <div className={styles.pageHead}>
        <div>
          <h1 className={styles.pageTitle}>Artists</h1>
          <div className={styles.pageSubtitle}>{subtitle}</div>
        </div>
      </div>

      <ViewSearchBar
        value={query}
        onChange={setQuery}
        placeholder="Search artists"
        ariaLabel="Search artists"
      />

      {error && !artists.length ? (
        <ErrorState
          message={error}
          onRetry={() => setReloadKey((key) => key + 1)}
        />
      ) : loading && !artists.length ? (
        <CardSkeletonGrid count={12} />
      ) : artists.length ? (
        <>
          {error ? <p role="alert">Could not load more artists: {error}</p> : null}
          <div className={`${styles.grid} ${styles.artistGrid}`}>
            {visibleArtists.map((artist, index) => (
              <div
                key={artist.id}
                className={styles.gridItem}
                style={{ animationDelay: `${Math.min(index * 25, 420)}ms` }}
              >
                <ArtistCard artist={artist} />
              </div>
            ))}
          </div>
          {hasMore ? (
            <div className={styles.loadMore}>
              <button
                type="button"
                className={`${ui.button} ${ui.ghost}`}
                onClick={() => void loadMore()}
                disabled={loadingMore}
              >
                {loadingMore ? "Loading…" : "Load more artists"}
              </button>
            </div>
          ) : null}
        </>
      ) : term ? (
        <EmptyState
          title="No artists match"
          text={`Nothing found for “${term}”.`}
        />
      ) : (
        <EmptyState
          title="No artists"
          text="Your server did not return any artists."
        />
      )}
    </div>
  );
}
