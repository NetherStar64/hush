import { useEffect, useState } from "react";
import type { CSSProperties } from "react";
import { Music2 } from "lucide-react";

import { coverCacheKey, dataCache } from "../../lib/cache";
import { api } from "../../lib/ipc";
import styles from "./Artwork.module.css";

const inFlightCovers = new Map<string, Promise<string>>();

function fetchCoverArtUrl(
  coverId: string,
  size: number,
  cacheKey: string,
): Promise<string> {
  const existing = inFlightCovers.get(cacheKey);
  if (existing) return existing;
  const req = api
    .getCoverArtUrl(coverId, size)
    .then((url) => {
      dataCache.set(cacheKey, url);
      return url;
    })
    .finally(() => {
      inFlightCovers.delete(cacheKey);
    });
  inFlightCovers.set(cacheKey, req);
  return req;
}

interface ArtworkProps {
  coverId?: string | null;
  src?: string | null;
  alt?: string;
  size?: number;
  className?: string;
  rounded?: "sm" | "md" | "lg" | "full";
  eager?: boolean;
  style?: CSSProperties;
}

export function Artwork({
  coverId,
  src,
  alt = "",
  size = 300,
  className = "",
  rounded = "md",
  eager = false,
  style,
}: ArtworkProps) {
  const [resolved, setResolved] = useState<string | null>(() => {
    if (src) return src;
    if (!coverId) return null;
    return dataCache.get<string>(coverCacheKey(coverId, size)) ?? null;
  });
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setFailed(false);

    if (src) {
      setResolved(src);
      return;
    }
    if (!coverId) {
      setResolved(null);
      return;
    }

    const cacheKey = coverCacheKey(coverId, size);
    const cached = dataCache.get<string>(cacheKey);
    if (cached) {
      setResolved(cached);
      return;
    }

    fetchCoverArtUrl(coverId, size, cacheKey)
      .then((url) => {
        if (!cancelled) setResolved(url);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });

    return () => {
      cancelled = true;
    };
  }, [coverId, src, size]);

  const classes = [styles.artwork, styles[rounded], className]
    .filter(Boolean)
    .join(" ");

  if (!resolved || failed) {
    return (
      <div
        className={`${classes} ${styles.placeholder}`}
        style={style}
        aria-hidden="true"
      >
        <Music2 size={Math.max(16, Math.min(40, Math.round(size / 8)))} />
      </div>
    );
  }

  return (
    <img
      className={classes}
      style={style}
      src={resolved}
      alt={alt}
      loading={eager ? "eager" : "lazy"}
      decoding="async"
      onError={() => setFailed(true)}
      draggable={false}
    />
  );
}
