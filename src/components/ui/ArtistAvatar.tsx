import { useEffect, useState } from "react";

import { api } from "../../lib/ipc";
import { useSettings } from "../../store/settings";
import styles from "../../styles/library.module.css";

const resolvedCache = new Map<string, string | null>();
const inFlightAvatars = new Map<string, Promise<string | null>>();
const proxiedCache = new Map<string, string | null>();
const inFlightProxied = new Map<string, Promise<string | null>>();

/**
 * Server-provided artist image URLs are proxied through Rust (`hushimg://`) so
 * the WebView never contacts a remote origin and the CSP can stay strict.
 */
function fetchProxiedImage(url: string): Promise<string | null> {
  const cached = proxiedCache.get(url);
  if (cached !== undefined) return Promise.resolve(cached);
  const existing = inFlightProxied.get(url);
  if (existing) return existing;
  const req = api
    .getImageProxyUrl(url)
    .then((proxied) => {
      proxiedCache.set(url, proxied);
      return proxied;
    })
    .catch(() => {
      proxiedCache.set(url, null);
      return null;
    })
    .finally(() => {
      inFlightProxied.delete(url);
    });
  inFlightProxied.set(url, req);
  return req;
}

function fetchArtistAvatar(
  artistId: string,
  name: string,
): Promise<string | null> {
  const existing = inFlightAvatars.get(artistId);
  if (existing) return existing;
  const req = api
    .artistImage(name)
    .then((info) => {
      const url = info?.url ?? null;
      resolvedCache.set(artistId, url);
      return url;
    })
    .finally(() => {
      inFlightAvatars.delete(artistId);
    });
  inFlightAvatars.set(artistId, req);
  return req;
}

export function clearArtistAvatarCache(): void {
  resolvedCache.clear();
  proxiedCache.clear();
}

interface ArtistAvatarProps {
  artistId: string;
  name: string;
  serverUrl?: string | null;
  className?: string;
}

/**
 * Circular artist artwork. Uses the server-provided image when available and
 * otherwise resolves a cached/fetched picture; falls back to the initial
 * letter while loading or when no image can be found.
 */
export function ArtistAvatar({
  artistId,
  name,
  serverUrl,
  className,
}: ArtistAvatarProps) {
  const mode = useSettings((state) => state.settings?.artistImages ?? "auto");
  const [src, setSrc] = useState<string | null>(() => {
    if (mode === "off") return null;
    if (serverUrl) return proxiedCache.get(serverUrl) ?? null;
    if (mode !== "auto") return null;
    return resolvedCache.has(artistId)
      ? (resolvedCache.get(artistId) ?? null)
      : null;
  });
  const [failed, setFailed] = useState(false);
  const initial = name?.trim().charAt(0).toUpperCase() || "?";

  useEffect(() => {
    let cancelled = false;
    setFailed(false);

    if (mode === "off") {
      setSrc(null);
      return;
    }
    if (serverUrl) {
      fetchProxiedImage(serverUrl).then((url) => {
        if (!cancelled) setSrc(url);
      });
      return () => {
        cancelled = true;
      };
    }
    if (mode !== "auto") {
      setSrc(null);
      return;
    }

    if (resolvedCache.has(artistId)) {
      setSrc(resolvedCache.get(artistId) ?? null);
      return;
    }

    fetchArtistAvatar(artistId, name)
      .then((url) => {
        if (!cancelled) setSrc(url);
      })
      .catch(() => {
        if (!cancelled) setSrc(null);
      });

    return () => {
      cancelled = true;
    };
  }, [artistId, name, serverUrl, mode]);

  const classes = [className ?? styles.artistAvatar]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={classes} aria-hidden="true">
      {src && !failed ? (
        <img
          className={styles.artistAvatarImage}
          src={src}
          alt=""
          loading="lazy"
          decoding="async"
          draggable={false}
          onError={() => setFailed(true)}
        />
      ) : (
        <span>{initial}</span>
      )}
    </div>
  );
}
