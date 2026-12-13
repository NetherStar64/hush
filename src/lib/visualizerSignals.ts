/**
 * Lightweight, zero-React-state lyric/vocalist signals consumed by the
 * fullscreen visualizer's requestAnimationFrame loop.
 */

export type ActiveSinger = "neutral" | "primary" | "secondary";

interface SingerSignal {
  singer: ActiveSinger;
  /** Monotonic counter incremented whenever the singer switches between primary and secondary. */
  switchCount: number;
}

let signal: SingerSignal = {
  singer: "neutral",
  switchCount: 0,
};

export function setActiveSinger(next: ActiveSinger): void {
  if (signal.singer === next) return;
  const switchedVocalist =
    (signal.singer === "primary" && next === "secondary") ||
    (signal.singer === "secondary" && next === "primary");
  signal = {
    singer: next,
    switchCount: switchedVocalist ? signal.switchCount + 1 : signal.switchCount,
  };
}

export function getActiveSinger(): SingerSignal {
  return signal;
}
