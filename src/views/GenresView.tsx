import { Music2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type { CSSProperties } from "react";
import { Link } from "react-router-dom";

import { Artwork } from "../components/ui/Artwork";
import { AsyncContent } from "../components/ui/AsyncContent";
import { EmptyState } from "../components/ui/EmptyState";
import { NotConfigured } from "../components/ui/NotConfigured";
import { CardSkeletonGrid } from "../components/ui/States";
import { ViewSearchBar } from "../components/ui/ViewSearchBar";
import { dataCache } from "../lib/cache";
import { useConfigured } from "../lib/hooks";
import { api } from "../lib/ipc";
import type { Genre } from "../lib/types";
import { useAsync } from "../lib/useAsync";
import styles from "../styles/library.module.css";
import ui from "../styles/ui.module.css";

type GenreSort = "songs" | "albums" | "name";

const SORTS: { value: GenreSort; label: string }[] = [
  { value: "songs", label: "Most songs" },
  { value: "albums", label: "Most albums" },
  { value: "name", label: "A–Z" },
];

const TOP_GENRE_COUNT = 6;
const MIN_FOR_TOP_SECTION = 8;

const inFlightGenreCovers = new Map<string, Promise<string | null>>();

function genreCoverCacheKey(genreName: string): string {
  return `genre-cover:${genreName.toLowerCase()}`;
}

function fetchGenreCoverId(genreName: string): Promise<string | null> {
  const key = genreCoverCacheKey(genreName);
  const existing = inFlightGenreCovers.get(key);
  if (existing) return existing;
  const req = api
    .getAlbumsByGenre(genreName, 1)
    .then((albums) => {
      const coverId = albums[0]?.coverArt ?? null;
      dataCache.set(key, coverId ?? "");
      return coverId;
    })
    .catch(() => null)
    .finally(() => {
      inFlightGenreCovers.delete(key);
    });
  inFlightGenreCovers.set(key, req);
  return req;
}

/** Deterministic calm hue for fallback card tinting before/without cover art. */
function genreHue(name: string): number {
  let hash = 2166136261;
  for (let i = 0; i < name.length; i++) {
    hash ^= name.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return Math.abs(hash) % 360;
}

function formatGenreMeta(genre: Genre): string {
  const parts: string[] = [];
  if (genre.songCount) {
    parts.push(
      `${genre.songCount.toLocaleString()} ${genre.songCount === 1 ? "song" : "songs"}`,
    );
  }
  if (genre.albumCount) {
    parts.push(
      `${genre.albumCount.toLocaleString()} ${genre.albumCount === 1 ? "album" : "albums"}`,
    );
  }
  return parts.join(" · ");
}

function GenreCard({
  genre,
  featured = false,
  index,
}: {
  genre: Genre;
  featured?: boolean;
  index: number;
}) {
  const cacheKey = genreCoverCacheKey(genre.value);
  const [coverId, setCoverId] = useState<string | null>(() => {
    const cached = dataCache.get<string>(cacheKey);
    if (cached === undefined) return null;
    return cached || null;
  });

  useEffect(() => {
    let cancelled = false;
    const cached = dataCache.get<string>(cacheKey);
    if (cached !== undefined) {
      setCoverId(cached || null);
      return;
    }
    fetchGenreCoverId(genre.value).then((id) => {
      if (!cancelled) setCoverId(id);
    });
    return () => {
      cancelled = true;
    };
  }, [genre.value, cacheKey]);

  const hue = genreHue(genre.value);
  const meta = formatGenreMeta(genre);
  const cardStyle = {
    "--genre-hue": String(hue),
    animationDelay: `${Math.min(index * 22, 320)}ms`,
  } as CSSProperties;

  return (
    <Link
      to={`/genres/${encodeURIComponent(genre.value)}`}
      className={`${styles.genreCard} ${featured ? styles.genreCardFeatured : ""}`}
      style={cardStyle}
    >
      {coverId ? (
        <div className={styles.genreCardArt} aria-hidden="true">
          <Artwork coverId={coverId} size={featured ? 400 : 240} rounded="sm" />
        </div>
      ) : null}
      <div className={styles.genreCardScrim} aria-hidden="true" />
      <div className={styles.genreCardBody}>
        <span className={styles.genreCardName}>{genre.value}</span>
        {meta ? <span className={styles.genreCardMeta}>{meta}</span> : null}
      </div>
    </Link>
  );
}

export function GenresView() {
  const configured = useConfigured();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<GenreSort>("songs");

  const state = useAsync<Genre[]>(
    () => (configured ? api.getGenres() : Promise.resolve([])),
    [configured],
  );

  const term = query.trim().toLowerCase();

  const sortedGenres = useMemo(() => {
    const items = state.data ?? [];
    const filtered = term
      ? items.filter((genre) => genre.value.toLowerCase().includes(term))
      : items;

    return [...filtered].sort((a, b) => {
      if (sort === "songs") {
        const diff = (b.songCount ?? 0) - (a.songCount ?? 0);
        if (diff !== 0) return diff;
      } else if (sort === "albums") {
        const diff = (b.albumCount ?? 0) - (a.albumCount ?? 0);
        if (diff !== 0) return diff;
      }
      return a.value.localeCompare(b.value);
    });
  }, [state.data, term, sort]);

  if (!configured) return <NotConfigured />;

  const totalCount = state.data?.length ?? 0;
  const showTopSection =
    !term &&
    (sort === "songs" || sort === "albums") &&
    sortedGenres.length >= MIN_FOR_TOP_SECTION;

  const topGenres = showTopSection ? sortedGenres.slice(0, TOP_GENRE_COUNT) : [];
  const restGenres = showTopSection
    ? sortedGenres.slice(TOP_GENRE_COUNT)
    : sortedGenres;

  const subtitle = !state.data
    ? "Browse your library by genre"
    : term
      ? `${sortedGenres.length.toLocaleString()} of ${totalCount.toLocaleString()} ${totalCount === 1 ? "genre" : "genres"}`
      : `${totalCount.toLocaleString()} ${totalCount === 1 ? "genre" : "genres"}`;

  return (
    <div className={styles.page}>
      <div className={styles.pageHead}>
        <div>
          <h1 className={styles.pageTitle}>Genres</h1>
          <div className={styles.pageSubtitle}>{subtitle}</div>
        </div>
        <div className={styles.headActions}>
          <select
            className={ui.select}
            style={{ width: 164 }}
            value={sort}
            onChange={(event) => setSort(event.target.value as GenreSort)}
            aria-label="Sort genres"
          >
            {SORTS.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      <ViewSearchBar
        value={query}
        onChange={setQuery}
        placeholder="Search genres"
        ariaLabel="Search genres"
      />

      <AsyncContent state={state} skeleton={<CardSkeletonGrid count={12} />}>
        {() =>
          sortedGenres.length ? (
            <>
              {topGenres.length ? (
                <section className={styles.section}>
                  <div className={styles.sectionHead}>
                    <h2 className={styles.sectionTitle}>Top genres</h2>
                  </div>
                  <div className={styles.genreFeaturedGrid}>
                    {topGenres.map((genre, index) => (
                      <GenreCard
                        key={genre.value}
                        genre={genre}
                        featured
                        index={index}
                      />
                    ))}
                  </div>
                </section>
              ) : null}

              <section className={styles.section}>
                {topGenres.length ? (
                  <div className={styles.sectionHead}>
                    <h2 className={styles.sectionTitle}>More genres</h2>
                  </div>
                ) : null}
                <div className={styles.genreGrid}>
                  {restGenres.map((genre, index) => (
                    <GenreCard key={genre.value} genre={genre} index={index} />
                  ))}
                </div>
              </section>
            </>
          ) : (
            <EmptyState
              icon={<Music2 size={22} />}
              title={term ? "No matching genres" : "No genres"}
              text={
                term
                  ? `No genres matched “${query.trim()}”.`
                  : "Your server did not return any genres."
              }
            />
          )
        }
      </AsyncContent>
    </div>
  );
}
