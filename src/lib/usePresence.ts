import { useEffect, useState } from "react";

/**
 * Keeps a conditionally rendered surface mounted long enough to play its
 * closing animation. `mounted` tells the caller whether to render, and
 * `closing` should be used to swap the entrance animation for its reverse.
 */
export function usePresence(open: boolean, durationMs: number) {
  const [mounted, setMounted] = useState(open);

  useEffect(() => {
    if (open) {
      setMounted(true);
      return;
    }
    if (!mounted) return;

    const reducedMotion =
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const timer = window.setTimeout(
      () => setMounted(false),
      reducedMotion ? 0 : durationMs,
    );
    return () => window.clearTimeout(timer);
  }, [open, mounted, durationMs]);

  return { mounted: open || mounted, closing: mounted && !open };
}
