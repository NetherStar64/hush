import { useEffect, useMemo, useRef, useState } from "react";

import { useWindowInFocus } from "../../lib/hooks";
import { api } from "../../lib/ipc";
import { useEcoMode, useWindowVisible } from "../../lib/power";
import { setActiveSinger } from "../../lib/visualizerSignals";
import {
  cachedLyrics,
  LYRICS_CHANGED_EVENT,
  lyricsMeta,
  openExternalUrl,
  rememberLyrics,
} from "../../lib/lyrics";
import {
  BLUR_MAX_PX,
  BLUR_MULTIPLIER,
  buildPreparedItems,
  clamp,
  computeInterludeDots,
  evalGlow,
  evalLetterScale,
  evalLetterY,
  evalWordScale,
  type FlameLetterNode,
  getSweepGradientPosition,
  getSweepLetterPosition,
  getWordLift,
  type LineSweep,
  measureLineSweep,
  normalizeLines,
  PRE_HIDDEN_DOT_LINE_MS,
  type PreparedWord,
  SPRING_CONFIG,
  type SweepWordInput,
  SYNC_TIME_OFFSET_MS,
  updateLineSweep,
  wordLiftOffset,
} from "../../lib/lyricsEngine";
import { Spring } from "../../lib/spring";
import type { LyricLine, Lyrics } from "../../lib/types";
import { detectSyncKind, useLyricsProvider } from "../../store/lyrics";
import { usePlayer } from "../../store/player";
import { useSettings } from "../../store/settings";
import styles from "../../styles/player.module.css";

const MANUAL_SCROLL_HOLD_MS = 3500;

type LineState = "NotSung" | "Active" | "Sung";

function getElementState(
  pos: number,
  startMs: number,
  endMs: number,
): LineState {
  if (pos < startMs) return "NotSung";
  if (pos >= endMs) return "Sung";
  return "Active";
}

interface SpringTriple {
  scale: Spring;
  y: Spring;
  glow: Spring;
}

function createSpringTriple(): SpringTriple {
  return {
    scale: new Spring(1, SPRING_CONFIG.ScaleFrequency, SPRING_CONFIG.ScaleDamping),
    y: new Spring(0, SPRING_CONFIG.YOffsetFrequency, SPRING_CONFIG.YOffsetDamping),
    glow: new Spring(0, SPRING_CONFIG.GlowFrequency, SPRING_CONFIG.GlowDamping),
  };
}

interface WordDomNode {
  el: HTMLElement;
  word: PreparedWord;
  letters?: FlameLetterNode[];
  wordSprings?: SpringTriple;
  letterSprings?: SpringTriple[];
}

interface DotDomGroup {
  groupEl: HTMLElement | null;
  dotEls: (HTMLElement | null)[];
}

interface LineRuntime {
  animatedState?: LineState;
  settling: boolean;
  sungAt?: number;
  sweep: LineSweep | null;
  sweepInputs: SweepWordInput[] | null;
  sweepWordNodes: WordDomNode[] | null;
  sweepWordCount: number;
}

interface LyricsPanelProps {
  trackId: string;
  className?: string;
  /** False while the host view is closing or hidden, pausing background work. */
  active?: boolean;
}

function AlignStatusBanner({ trackId }: { trackId: string }) {
  const mlLyricsEnabled = useLyricsProvider((state) => state.mlLyricsEnabled);
  const aligningTrackId = useLyricsProvider((state) => state.aligningTrackId);
  const alignStatusText = useLyricsProvider((state) => state.alignStatusText);
  if (!mlLyricsEnabled || aligningTrackId !== trackId || !alignStatusText) return null;
  return <div className={styles.lyricsCredits}>{alignStatusText}</div>;
}

/** Ambient synced lyrics with full Bloom renderer: continuous line-level sweep,
 *  analytic spring lift with monotonic floatCap, center-outward letter emphasis
 *  waves, breathing 3-dot interludes, text-shadow depth blur, duet alignment,
 *  independent overlapping background vocals, and songwriter credits. */
export function LyricsPanel({
  trackId,
  className = "",
  active = true,
}: LyricsPanelProps) {
  const windowInFocus = useWindowInFocus();
  const windowVisible = useWindowVisible();
  const ecoMode = useEcoMode();
  const lyricsInFocus = active && windowInFocus;
  const lyricsVisible = active && windowVisible;
  const ecoModeRef = useRef(ecoMode);
  ecoModeRef.current = ecoMode;
  const duration = usePlayer((state) => state.duration);
  const track = usePlayer((state) => state.track);
  const status = usePlayer((state) => state.status);
  const seek = usePlayer((state) => state.seek);
  const provider = useLyricsProvider((state) => state.provider);
  const setResolved = useLyricsProvider((state) => state.setResolved);
  const mlLyricsEnabled = useLyricsProvider((state) => state.mlLyricsEnabled);
  const autoAlignUnsynced = useLyricsProvider((state) => state.autoAlignUnsynced);
  const alignModelId = useLyricsProvider((state) => state.alignModelId);
  const alignNwRefine = useLyricsProvider((state) => state.alignNwRefine);
  const alignSyncMode = useLyricsProvider((state) => state.alignSyncMode);
  const stripLyricsTiming = useLyricsProvider((state) => state.stripLyricsTiming);
  const setAligning = useLyricsProvider((state) => state.setAligning);
  const showMidInterludes = useSettings(
    (state) => state.settings?.lyricsInterludeDots ?? true,
  );

  const trackTitle = track?.id === trackId ? track.title : undefined;
  const trackArtist = track?.id === trackId ? track.artist : undefined;
  const trackAlbum = track?.id === trackId ? track.album : undefined;
  const trackDuration = track?.id === trackId ? track.duration : undefined;
  const trackIsrc = track?.id === trackId ? track.isrc : undefined;

  const meta = useMemo(() => {
    if (trackTitle === undefined) return undefined;
    return lyricsMeta({
      title: trackTitle,
      artist: trackArtist ?? "",
      album: trackAlbum ?? "",
      duration: trackDuration,
      isrc: trackIsrc,
    });
  }, [trackTitle, trackArtist, trackAlbum, trackDuration, trackIsrc]);

  const [reloadKey, setReloadKey] = useState(0);
  const [lyrics, setLyrics] = useState<Lyrics | null>(
    () => cachedLyrics(trackId, provider) ?? null,
  );
  const [mlAligned, setMlAligned] = useState<{
    key: string;
    lines: LyricLine[];
  } | null>(null);
  const mlAlignedCompleteKeyRef = useRef<string | null>(null);
  const [loading, setLoading] = useState(!cachedLyrics(trackId, provider));
  const [error, setError] = useState<string | null>(null);

  const scrollerRef = useRef<HTMLDivElement>(null);
  const manualScrollUntilRef = useRef(0);
  const lastScrolledIndexRef = useRef(-1);

  const lineElsRef = useRef<Map<number, HTMLButtonElement>>(new Map());
  const lineWordsRef = useRef<Map<number, WordDomNode[]>>(new Map());
  const dotGroupsRef = useRef<Map<number, DotDomGroup>>(new Map());
  const wakeLoopRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    const onChange = (event: Event) => {
      const detail = (event as CustomEvent<string | undefined>).detail;
      if (!detail || detail === trackId) setReloadKey((value) => value + 1);
    };
    window.addEventListener(LYRICS_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(LYRICS_CHANGED_EVENT, onChange);
  }, [trackId]);

  useEffect(() => {
    let cancelled = false;
    const cached = cachedLyrics(trackId, provider);
    if (cached) {
      setLyrics(cached);
      setLoading(false);
      setError(null);
      return;
    }

    setLyrics(null);
    setLoading(true);
    setError(null);

    api
      .getLyrics(trackId, meta, provider)
      .then((value) => {
        if (cancelled) return;
        rememberLyrics(trackId, value, provider);
        setLyrics(value);

        const alreadyWordSynced = Boolean(
          value.synced?.some((line) => line.syllables?.length),
        );
        if (
          provider === "auto" &&
          value.source !== "local" &&
          !alreadyWordSynced &&
          meta
        ) {
          void (async () => {
            const hasInitialContent = Boolean(
              value.synced?.length || value.plain?.trim(),
            );
            let fallbackUpgrade: Lyrics | null = null;

            for (const candidateProvider of ["lyricsplus", "lrcred"] as const) {
              if (cancelled) return;
              try {
                const upgraded = await api.getLyrics(
                  trackId,
                  meta,
                  candidateProvider,
                );
                if (cancelled) return;
                const hasWords = Boolean(
                  upgraded.synced?.some((line) => line.syllables?.length),
                );
                if (hasWords) {
                  rememberLyrics(trackId, upgraded, "auto");
                  rememberLyrics(trackId, upgraded, candidateProvider);
                  setLyrics(upgraded);
                  return;
                }
                if (
                  !hasInitialContent &&
                  !fallbackUpgrade &&
                  Boolean(upgraded.synced?.length || upgraded.plain?.trim())
                ) {
                  rememberLyrics(trackId, upgraded, candidateProvider);
                  fallbackUpgrade = upgraded;
                }
              } catch {
                // Try the next word-synced provider on error.
              }
            }

            if (!cancelled && fallbackUpgrade) {
              rememberLyrics(trackId, fallbackUpgrade, "auto");
              setLyrics(fallbackUpgrade);
            }
          })();
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [trackId, reloadKey, meta, provider]);

  const sourceLyrics = useMemo(() => {
    if (!lyrics) return null;
    if (!mlLyricsEnabled || !stripLyricsTiming || !lyrics.synced?.length) {
      return lyrics;
    }
    const plain =
      lyrics.plain?.trim() ||
      lyrics.synced
        .map((line) => line.text.trim())
        .filter(Boolean)
        .join("\n");
    return { ...lyrics, synced: null, plain };
  }, [lyrics, mlLyricsEnabled, stripLyricsTiming]);

  const alignRequestKey = useMemo(() => {
    if (
      !mlLyricsEnabled ||
      !autoAlignUnsynced ||
      loading ||
      !sourceLyrics?.plain ||
      sourceLyrics.synced?.length
    ) {
      return null;
    }
    return [
      trackId,
      provider,
      alignModelId,
      alignNwRefine ? "1" : "0",
      alignSyncMode,
      sourceLyrics.plain,
    ].join("\0");
  }, [
    mlLyricsEnabled,
    autoAlignUnsynced,
    loading,
    sourceLyrics,
    trackId,
    provider,
    alignModelId,
    alignNwRefine,
    alignSyncMode,
  ]);

  const mlAlignedLines =
    alignRequestKey && mlAligned?.key === alignRequestKey ? mlAligned.lines : null;

  const effectiveLyrics = useMemo(() => {
    if (!sourceLyrics) return null;
    if (
      mlLyricsEnabled &&
      autoAlignUnsynced &&
      !sourceLyrics.synced?.length &&
      mlAlignedLines?.length
    ) {
      return { ...sourceLyrics, synced: mlAlignedLines, mlSynced: true };
    }
    return sourceLyrics;
  }, [sourceLyrics, mlLyricsEnabled, autoAlignUnsynced, mlAlignedLines]);

  const lines = useMemo(
    () => normalizeLines(effectiveLyrics, duration),
    [effectiveLyrics, duration],
  );

  // Report the active resolved source & sync kind to the shared source menu
  useEffect(() => {
    if (loading) return;
    setResolved({
      trackId,
      source: effectiveLyrics?.source ?? "none",
      syncKind: detectSyncKind(effectiveLyrics),
      mlSynced: Boolean(effectiveLyrics?.mlSynced),
    });
  }, [trackId, effectiveLyrics, loading, setResolved]);

  // Live ML auto-sync when enabled, plain unsynced lyrics are available, and
  // the lyrics panel is actually visible and in focus (never in the background).
  useEffect(() => {
    if (!alignRequestKey || !lyricsInFocus) {
      return;
    }
    if (mlAlignedCompleteKeyRef.current === alignRequestKey) {
      return;
    }
    const plainLines = (sourceLyrics?.plain ?? "")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (!plainLines.length) return;

    mlAlignedCompleteKeyRef.current = null;
    let cancelled = false;
    let inFlight = true;
    let unlisten: (() => void) | null = null;
    let unlistenPartial: (() => void) | null = null;
    setAligning(trackId, "Auto-syncing lyrics…", null);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && inFlight) {
        cancelled = true;
        inFlight = false;
        void api.cancelAlignment().catch(() => {});
        unlisten?.();
        unlistenPartial?.();
        setAligning(null, null, null);
      }
    };
    window.addEventListener("keydown", onKeyDown);

    void api
      .onAlignPartialLines((partial) => {
        if (
          cancelled ||
          partial.trackId !== trackId ||
          partial.modelId !== alignModelId ||
          !partial.lines.length
        ) {
          return;
        }
        setMlAligned({ key: alignRequestKey, lines: partial.lines });
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenPartial = fn;
      })
      .catch(() => {});

    void api
      .onAlignModelProgress((progress) => {
        if (cancelled || progress.modelId !== alignModelId) return;
        const pct =
          progress.total && progress.total > 0
            ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
            : null;
        if (progress.stage === "downloading") {
          setAligning(
            trackId,
            pct != null ? `Downloading model… ${pct}%` : "Downloading model…",
            pct,
          );
        } else if (progress.stage === "aligning") {
          setAligning(
            trackId,
            pct != null ? `Aligning lyrics… ${pct}%` : "Aligning lyrics…",
            pct,
          );
        } else if (progress.stage === "ready") {
          setAligning(trackId, "Aligning lyrics…", null);
        }
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    const run = async (): Promise<LyricLine[]> => {
      if (alignSyncMode === "lines") {
        return api.autoAlignLyricsLines(
          trackId,
          plainLines,
          alignModelId,
          alignNwRefine,
        );
      }
      const granularity = alignSyncMode === "words" ? "words" : "syllables";
      const seedLines: LyricLine[] = plainLines.map((text) => ({ startMs: 0, text }));
      const res = await api.autoAlignLyricsSyllablesDebug(trackId, seedLines, {
        modelId: alignModelId,
        granularity,
        nwRefine: alignNwRefine,
        vocalFilter: false,
      });
      return res.alignedLines;
    };

    void run()
      .then((aligned) => {
        if (cancelled || !aligned.length) return;
        mlAlignedCompleteKeyRef.current = alignRequestKey;
        setMlAligned({ key: alignRequestKey, lines: aligned });
      })
      .catch(() => {})
      .finally(() => {
        inFlight = false;
        window.removeEventListener("keydown", onKeyDown);
        unlisten?.();
        unlistenPartial?.();
        if (!cancelled) setAligning(null, null, null);
      });

    return () => {
      cancelled = true;
      window.removeEventListener("keydown", onKeyDown);
      if (inFlight) {
        void api.cancelAlignment().catch(() => {});
      }
      unlisten?.();
      unlistenPartial?.();
      setAligning(null, null, null);
    };
  }, [
    alignRequestKey,
    lyricsInFocus,
    alignModelId,
    alignNwRefine,
    alignSyncMode,
    sourceLyrics,
    trackId,
    setAligning,
  ]);
  const { items, isSyllableMode, hasDuetLines } = useMemo(
    () => buildPreparedItems(lines, duration, showMidInterludes),
    [lines, duration, showMidInterludes],
  );

  // Reset DOM maps when prepared items change
  useEffect(() => {
    lastScrolledIndexRef.current = -1;
    manualScrollUntilRef.current = 0;
  }, [trackId, items]);

  // Manual scroll detection: unblur all lines while user browses
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const onManual = () => {
      manualScrollUntilRef.current = performance.now() + MANUAL_SCROLL_HOLD_MS;
      scroller.classList.add(styles.hideLineBlur);
    };
    scroller.addEventListener("wheel", onManual, { passive: true });
    scroller.addEventListener("touchstart", onManual, { passive: true });
    return () => {
      scroller.removeEventListener("wheel", onManual);
      scroller.removeEventListener("touchstart", onManual);
    };
  }, [items.length]);

  // Monotonic 60fps playback clock
  const clockRef = useRef({
    targetMs: 0,
    targetAt: performance.now(),
    smoothMs: 0,
    lastFrameAt: performance.now(),
  });
  useEffect(() => {
    const now = performance.now();
    const initial = usePlayer.getState().position * 1000;
    clockRef.current = {
      targetMs: initial,
      targetAt: now,
      smoothMs: initial,
      lastFrameAt: now,
    };
    return usePlayer.subscribe((state, prev) => {
      const didSeek = state.seekEpoch !== prev.seekEpoch;
      if (didSeek || state.position !== prev.position) {
        const t = performance.now();
        const rawMs = state.position * 1000;
        const clock = clockRef.current;
        clock.targetMs = rawMs;
        clock.targetAt = t;
        if (didSeek) {
          clock.smoothMs = rawMs;
          clock.lastFrameAt = t;
        } else if (state.status !== "playing") {
          if (Math.abs(rawMs - clock.smoothMs) > 600) {
            clock.smoothMs = rawMs;
            clock.lastFrameAt = t;
          }
        } else {
          const delta = rawMs - clock.smoothMs;
          // Snap immediately on large forward jumps (e.g. background tab) or
          // true backward seeks (>1.5s), but let small backward jitter settle
          // smoothly by holding the clock rather than snapping backwards.
          if (delta > 600 || delta < -1500) {
            clock.smoothMs = rawMs;
            clock.lastFrameAt = t;
          }
        }
        wakeLoopRef.current?.();
      }
    });
  }, [trackId]);

  // Main Bloom Animation Loop
  useEffect(() => {
    if (!items.length) return;

    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

    const runtimes = new Map<number, LineRuntime>();
    const getRuntime = (idx: number): LineRuntime => {
      let rt = runtimes.get(idx);
      if (!rt) {
        rt = {
          settling: false,
          sweep: null,
          sweepInputs: null,
          sweepWordNodes: null,
          sweepWordCount: 0,
        };
        runtimes.set(idx, rt);
      }
      return rt;
    };
    const states: LineState[] = new Array(items.length);

    // Invalidate cached line sweeps on container resize
    const resizeObserver =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            for (const rt of runtimes.values()) {
              rt.sweep = null;
            }
          })
        : null;
    if (scrollerRef.current && resizeObserver) {
      resizeObserver.observe(scrollerRef.current);
    }

    let lastBlurFocus = -2;
    let rafId = 0;
    clockRef.current.lastFrameAt = performance.now();

    const stepLetterSprings = (
      wn: WordDomNode,
      pos: number,
      dt: number,
      lineState: LineState,
      sweep: LineSweep | null,
      wIdx: number,
    ): boolean => {
      const letters = wn.letters;
      if (!letters?.length) return false;
      if (!wn.letterSprings || wn.letterSprings.length !== letters.length) {
        wn.letterSprings = letters.map(() => createSpringTriple());
      }

      const wordState =
        lineState === "Sung"
          ? "Sung"
          : getElementState(pos, wn.word.startMs, wn.word.endMs);

      let activeLetterIdx = -1;
      let activeLetterPct = 0;
      if (wordState === "Active") {
        for (let k = 0; k < letters.length; k += 1) {
          if (
            getElementState(pos, letters[k].startMs, letters[k].endMs) ===
            "Active"
          ) {
            activeLetterIdx = k;
            activeLetterPct = clamp(
              (pos - letters[k].startMs) /
                Math.max(1, letters[k].endMs - letters[k].startMs),
              0,
              1,
            );
            break;
          }
        }
      }

      let moving = false;
      for (let k = 0; k < letters.length; k += 1) {
        const lNode = letters[k];
        const sp = wn.letterSprings[k];
        const lState =
          lineState === "Sung"
            ? "Sung"
            : getElementState(pos, lNode.startMs, lNode.endMs);

        let targetScale = 1;
        let targetY = 0;
        let targetGlow = 0;

        if (!reducedMotion && wordState === "Active") {
          if (activeLetterIdx !== -1) {
            const baseScale = evalLetterScale(activeLetterPct);
            const baseY = evalLetterY(activeLetterPct);
            const baseGlow = evalGlow(activeLetterPct);
            const dist = Math.abs(k - activeLetterIdx);
            const falloff = 1 / (1 + Math.pow(dist, 2.8));
            const glowFalloff = 1 / (1 + dist * 0.9);
            targetScale = 1 + (baseScale - 1) * falloff;
            targetY = baseY * falloff;
            targetGlow = baseGlow * glowFalloff;
          }
          if (lState === "NotSung") {
            targetScale = 1;
            targetY = 0;
            targetGlow = 0;
          } else if (lState === "Sung" && activeLetterIdx === -1) {
            targetGlow = evalGlow(SPRING_CONFIG.SungLetterGlow);
          }
        }

        sp.scale.setGoal(targetScale);
        sp.y.setGoal(targetY);
        sp.glow.setGoal(targetGlow);

        const curScale = sp.scale.step(dt);
        const curY = sp.y.step(dt);
        const curGlow = Math.max(0, sp.glow.step(dt));
        if (!sp.scale.canSleep() || !sp.y.canSleep() || !sp.glow.canSleep()) {
          moving = true;
        }

        const grad =
          lineState === "Sung"
            ? ((sweep && getSweepLetterPosition(sweep, wIdx, k)) ?? 100)
            : ((sweep && getSweepLetterPosition(sweep, wIdx, k)) ??
              (lState === "NotSung"
                ? -50
                : lState === "Sung"
                  ? 100
                  : -50 + 150 * activeLetterPct));

        lNode.el.style.setProperty(
          "--slm-gradient-position",
          `${grad.toFixed(2)}%`,
        );
        const tyEm = curY * 2;
        lNode.el.style.transform =
          Math.abs(tyEm) < 0.0005
            ? "none"
            : `translate3d(0, ${tyEm.toFixed(4)}em, 0)`;
        lNode.el.style.scale = curScale.toFixed(4);
        lNode.el.style.setProperty(
          "--text-shadow-blur-radius",
          `${(4 + 12 * curGlow).toFixed(2)}px`,
        );
        lNode.el.style.setProperty(
          "--text-shadow-alpha",
          clamp(curGlow * SPRING_CONFIG.LetterGlowMultiplier, 0, 1).toFixed(3),
        );
      }

      return moving;
    };

    const buildSweepInputs = (nodes: WordDomNode[]): SweepWordInput[] =>
      nodes.map((n) => ({
        el: n.el,
        startMs: n.word.startMs,
        endMs: n.word.endMs,
        wordLetters: n.word.wordLetters,
        paced: n.word.paced,
        letters: n.letters,
      }));

    const getSweepInputs = (
      rt: LineRuntime,
      wordNodes: WordDomNode[],
    ): SweepWordInput[] => {
      if (
        rt.sweepInputs &&
        rt.sweepWordNodes === wordNodes &&
        rt.sweepWordCount === wordNodes.length
      ) {
        return rt.sweepInputs;
      }
      const inputs = buildSweepInputs(wordNodes);
      rt.sweepInputs = inputs;
      rt.sweepWordNodes = wordNodes;
      rt.sweepWordCount = wordNodes.length;
      return inputs;
    };

    if (!lyricsVisible) {
      wakeLoopRef.current = null;
      return;
    }

    let lastPaintAt = 0;
    const tick = () => {
      rafId = 0;
      const playing = usePlayer.getState().status === "playing";
      const now = performance.now();
      // Pace active lyrics to ~30 fps in Eco Mode.
      if (ecoModeRef.current && playing && lastPaintAt > 0 && now - lastPaintAt < 30) {
        rafId = window.requestAnimationFrame(tick);
        return;
      }
      lastPaintAt = now;
      const clock = clockRef.current;
      const dtMs = Math.min(Math.max(1, now - clock.lastFrameAt), 64);
      const dt = dtMs / 1000;
      clock.lastFrameAt = now;

      if (playing) {
        const estimatedTarget =
          clock.targetMs + Math.min(now - clock.targetAt, 400);
        const diff = estimatedTarget - clock.smoothMs;
        if (diff > 600) {
          clock.smoothMs = estimatedTarget;
        } else if (diff >= 0) {
          clock.smoothMs += dtMs + diff * 0.14;
        } else {
          // Never snap backwards inside the rAF loop: smoothly decelerate to a
          // halt if position ticks stall or lag behind the interpolated clock.
          clock.smoothMs += dtMs * Math.max(0, 1 + diff / 250);
        }
      } else if (Math.abs(clock.targetMs - clock.smoothMs) > 600) {
        clock.smoothMs = clock.targetMs;
      }

      const pos = clock.smoothMs + SYNC_TIME_OFFSET_MS;
      const scroller = scrollerRef.current;

      // 1. Determine line states & primary scroll/blur focus
      let primaryFocus = -1;
      let fallbackActive = -1;
      let nextUpcoming = -1;

      for (let i = 0; i < items.length; i += 1) {
        const item = items[i];
        const st = getElementState(pos, item.startMs, item.endMs);
        states[i] = st;
        if (st === "Active") {
          fallbackActive = i;
          if (item.kind === "interlude" || !item.isBackground) {
            primaryFocus = i;
          }
        } else if (st === "NotSung" && nextUpcoming < 0) {
          if (item.kind === "interlude" || !item.isBackground) {
            nextUpcoming = i;
          }
        }
      }

      const focusIndex =
        primaryFocus >= 0
          ? primaryFocus
          : fallbackActive >= 0
            ? fallbackActive
            : nextUpcoming >= 0
              ? nextUpcoming
              : items.length - 1;

      // 2. Layout READ phase (before any DOM writes to avoid forced reflows)
      let scrollTarget: number | null = null;
      if (
        focusIndex >= 0 &&
        focusIndex !== lastScrolledIndexRef.current &&
        now > manualScrollUntilRef.current &&
        scroller
      ) {
        const focusEl = lineElsRef.current.get(focusIndex);
        if (focusEl) {
          lastScrolledIndexRef.current = focusIndex;
          scrollTarget =
            focusEl.offsetTop -
            scroller.clientHeight * 0.42 +
            focusEl.offsetHeight / 2;
        }
      }

      for (let i = 0; i < items.length; i += 1) {
        if (states[i] !== "Active" || items[i].kind === "interlude") continue;
        const wordNodes = lineWordsRef.current.get(i);
        if (!wordNodes?.length) continue;
        const rt = getRuntime(i);
        const sweepInputs = getSweepInputs(rt, wordNodes);
        if (rt.settling || !rt.sweep || rt.sweep.spans.length !== wordNodes.length) {
          rt.sweep = measureLineSweep(sweepInputs);
        }
      }

      // 3. DOM WRITE phase
      // Re-enable depth blur once manual scroll hold expires
      if (
        scroller &&
        manualScrollUntilRef.current > 0 &&
        now > manualScrollUntilRef.current
      ) {
        manualScrollUntilRef.current = 0;
        scroller.classList.remove(styles.hideLineBlur);
      }

      // Apply progressive text-shadow depth blur whenever focus changes
      if (focusIndex !== lastBlurFocus) {
        lastBlurFocus = focusIndex;
        const focusItem = focusIndex >= 0 ? items[focusIndex] : undefined;
        if (!focusItem || focusItem.kind === "interlude") {
          setActiveSinger("neutral");
        } else {
          setActiveSinger(focusItem.oppositeAligned ? "secondary" : "primary");
        }
        for (let i = 0; i < items.length; i += 1) {
          const el = lineElsRef.current.get(i);
          if (!el) continue;
          const dist = Math.abs(i - focusIndex);
          const blurPx =
            states[i] === "Active" || dist === 0
              ? 0
              : Math.min(BLUR_MULTIPLIER * dist, BLUR_MAX_PX);
          el.style.setProperty("--blur-amount", `${blurPx.toFixed(2)}px`);
        }
      }

      if (scrollTarget !== null && scroller) {
        scroller.scrollTo({
          top: Math.max(0, scrollTarget),
          behavior: reducedMotion ? "auto" : "smooth",
        });
      }

      // 4. Animate each line (Active / NotSung / Sung + Settling)
      let anySettling = false;

      for (let i = 0; i < items.length; i += 1) {
        const item = items[i];
        const el = lineElsRef.current.get(i);
        if (!el) continue;

        const state = states[i];
        const rt = getRuntime(i);
        const prevState = rt.animatedState;

        if (prevState !== state) {
          if ((prevState === "Active" || rt.settling) && state === "NotSung") {
            rt.sweep = null;
          }
          rt.settling = state === "Sung" && prevState === "Active";
          rt.sungAt =
            state === "Sung" && prevState === "Active" ? pos : undefined;
          rt.animatedState = state;
          el.classList.toggle(styles.lineSettling, rt.settling);
        }

        const stateAttr =
          state === "Active"
            ? "active"
            : state === "Sung"
              ? "sung"
              : "notsung";
        if (el.dataset.lineState !== stateAttr) {
          el.dataset.lineState = stateAttr;
        }

        // --- Interlude Dots ---
        if (item.kind === "interlude") {
          const preHidden =
            state === "NotSung" ||
            (state === "Active" && pos > item.endMs - PRE_HIDDEN_DOT_LINE_MS);
          el.classList.toggle(styles.preHidden, preHidden);

          if (state === "Active") {
            const dots = dotGroupsRef.current.get(i);
            if (dots?.groupEl) {
              const { dotOpacities, groupScale, groupOpacity } =
                computeInterludeDots(item.startMs, item.endMs, pos, 3);
              for (let d = 0; d < 3; d += 1) {
                const dotEl = dots.dotEls[d];
                if (dotEl) {
                  dotEl.style.opacity = dotOpacities[d].toFixed(3);
                }
              }
              dots.groupEl.style.transform = `scale(${groupScale.toFixed(4)})`;
              dots.groupEl.style.opacity = groupOpacity.toFixed(3);
            }
          }
          continue;
        }

        // --- Syllable / Word-Synced Line ---
        const wordNodes = lineWordsRef.current.get(i);
        if (!wordNodes?.length) continue;

        if (state === "Active") {
          const sweepInputs = getSweepInputs(rt, wordNodes);
          if (rt.sweep) {
            updateLineSweep(rt.sweep, sweepInputs, pos);
          }

          let floatCap = 1;
          for (let wIdx = 0; wIdx < wordNodes.length; wIdx += 1) {
            const wn = wordNodes[wIdx];
            const span = rt.sweep?.spans[wIdx];

            if (wn.letters?.length) {
              wn.el.style.transform = "none";
              if (stepLetterSprings(wn, pos, dt, "Active", rt.sweep, wIdx)) {
                anySettling = true;
              }
            } else {
              if (!wn.wordSprings) wn.wordSprings = createSpringTriple();
              const wState = getElementState(
                pos,
                wn.word.startMs,
                wn.word.endMs,
              );
              const wPct = clamp(
                (pos - wn.word.startMs) /
                  Math.max(1, wn.word.endMs - wn.word.startMs),
                0,
                1,
              );
              const targetScale =
                !reducedMotion && wState === "Active" ? evalWordScale(wPct) : 1;
              const targetGlow =
                !reducedMotion && wState === "Active" ? evalGlow(wPct) : 0;
              wn.wordSprings.scale.setGoal(targetScale);
              wn.wordSprings.glow.setGoal(targetGlow);
              const curScale = wn.wordSprings.scale.step(dt);
              const curGlow = Math.max(0, wn.wordSprings.glow.step(dt));
              if (
                !wn.wordSprings.scale.canSleep() ||
                !wn.wordSprings.glow.canSleep()
              ) {
                anySettling = true;
              }

              if (!reducedMotion) {
                floatCap = Math.min(
                  floatCap,
                  getWordLift(pos - wn.word.startMs),
                );
                const yEm = wordLiftOffset(floatCap);
                wn.el.style.transform =
                  Math.abs(yEm) < 0.0005
                    ? "none"
                    : `translate3d(0, ${yEm.toFixed(4)}em, 0)`;
                wn.el.style.scale = curScale.toFixed(4);
              } else {
                wn.el.style.transform = "none";
                wn.el.style.scale = "1";
              }
              const grad = span
                ? getSweepGradientPosition(
                    rt.sweep!.edges[wIdx],
                    span.x,
                    span.w,
                    rt.sweep!.fade,
                  )
                : pos < wn.word.startMs
                  ? -50
                  : pos >= wn.word.endMs
                    ? 100
                    : -50 + 150 * wPct;
              wn.el.style.setProperty(
                "--slm-gradient-position",
                `${grad.toFixed(2)}%`,
              );
              wn.el.style.setProperty(
                "--text-shadow-blur-radius",
                `${(4 + 3 * curGlow).toFixed(2)}px`,
              );
              wn.el.style.setProperty(
                "--text-shadow-alpha",
                clamp(curGlow * 0.42, 0, 1).toFixed(3),
              );
            }
          }
        } else if (state === "Sung" && rt.settling) {
          let settled = true;
          const sungAt = Math.min(rt.sungAt ?? item.endMs, item.endMs);
          const liftLeft = 1 - getWordLift(pos - sungAt);
          if (liftLeft > 0) settled = false;

          rt.sweep = null;

          let floatCap = 1;
          for (let wIdx = 0; wIdx < wordNodes.length; wIdx += 1) {
            const wn = wordNodes[wIdx];
            if (wn.letters?.length) {
              if (stepLetterSprings(wn, pos, dt, "Sung", null, wIdx)) {
                settled = false;
              }
            } else {
              if (wn.wordSprings) {
                wn.wordSprings.scale.setGoal(1);
                wn.wordSprings.glow.setGoal(0);
                const curScale = wn.wordSprings.scale.step(dt);
                const curGlow = Math.max(0, wn.wordSprings.glow.step(dt));
                if (
                  !wn.wordSprings.scale.canSleep() ||
                  !wn.wordSprings.glow.canSleep()
                ) {
                  settled = false;
                }
                wn.el.style.scale = curScale.toFixed(4);
                wn.el.style.setProperty(
                  "--text-shadow-alpha",
                  clamp(curGlow * 0.42, 0, 1).toFixed(3),
                );
              }
              if (!reducedMotion) {
                floatCap = Math.min(
                  floatCap,
                  getWordLift(pos - wn.word.startMs),
                );
                const yEm = wordLiftOffset(floatCap * liftLeft);
                wn.el.style.transform =
                  Math.abs(yEm) < 0.0005
                    ? "none"
                    : `translate3d(0, ${yEm.toFixed(4)}em, 0)`;
              }
              wn.el.style.setProperty("--slm-gradient-position", "100%");
            }
          }

          if (settled) {
            rt.settling = false;
            rt.sweep = null;
            el.classList.remove(styles.lineSettling);
            for (const wn of wordNodes) {
              wn.el.style.transform = "";
              wn.el.style.scale = "";
              wn.el.style.setProperty("--text-shadow-alpha", "0");
              if (wn.letters) {
                for (const lNode of wn.letters) {
                  lNode.el.style.transform = "";
                  lNode.el.style.scale = "";
                  lNode.el.style.setProperty("--text-shadow-alpha", "0");
                }
              }
            }
          } else {
            anySettling = true;
          }
        } else if (
          state === "NotSung" &&
          (prevState === "Active" || prevState === "Sung")
        ) {
          // Ensure words/letters reset cleanly when seeking backwards
          for (const wn of wordNodes) {
            if (wn.el.style.transform) wn.el.style.transform = "";
            if (wn.el.style.scale) wn.el.style.scale = "";
            wn.el.style.setProperty("--slm-gradient-position", "-50%");
            wn.el.style.setProperty("--text-shadow-alpha", "0");
            wn.wordSprings?.scale.setGoal(1, true);
            wn.wordSprings?.glow.setGoal(0, true);
            if (wn.letters) {
              for (let k = 0; k < wn.letters.length; k += 1) {
                const lNode = wn.letters[k];
                if (lNode.el.style.transform) lNode.el.style.transform = "";
                if (lNode.el.style.scale) lNode.el.style.scale = "";
                lNode.el.style.setProperty("--slm-gradient-position", "-50%");
                lNode.el.style.setProperty("--text-shadow-alpha", "0");
                wn.letterSprings?.[k]?.scale.setGoal(1, true);
                wn.letterSprings?.[k]?.y.setGoal(0, true);
                wn.letterSprings?.[k]?.glow.setGoal(0, true);
              }
            }
          }
        }
      }

      if (playing || anySettling) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const wake = () => {
      if (!rafId) {
        clockRef.current.lastFrameAt = performance.now();
        rafId = window.requestAnimationFrame(tick);
      }
    };
    wakeLoopRef.current = wake;

    tick();
    return () => {
      wakeLoopRef.current = null;
      resizeObserver?.disconnect();
      if (rafId) window.cancelAnimationFrame(rafId);
    };
  }, [items, status, lyricsVisible]);

  const handleLineClick = (startMs: number) => {
    manualScrollUntilRef.current = 0;
    scrollerRef.current?.classList.remove(styles.hideLineBlur);
    const now = performance.now();
    clockRef.current.targetMs = startMs;
    clockRef.current.targetAt = now;
    clockRef.current.smoothMs = startMs;
    clockRef.current.lastFrameAt = now;
    seek(startMs / 1000);
    wakeLoopRef.current?.();
  };

  const renderWord = (
    word: PreparedWord,
    lineIndex: number,
    flatIndex: number,
    key: string,
  ) => {
    const classNames = [
      word.letters ? styles.letterGroup : styles.word,
      word.isPartOfWord ? styles.partOfWord : "",
      word.isLastInLine ? styles.lastWordInLine : "",
    ]
      .filter(Boolean)
      .join(" ");

    if (word.letters) {
      return (
        <span
          key={key}
          className={classNames}
          ref={(el) => {
            const arr = lineWordsRef.current.get(lineIndex) ?? [];
            if (el) {
              const existing = arr[flatIndex];
              arr[flatIndex] = {
                el,
                word,
                letters: existing?.letters ?? [],
              };
              lineWordsRef.current.set(lineIndex, arr);
            }
          }}
        >
          {word.letters.map((letter, lIdx) => (
            <span
              key={`${key}-l-${lIdx}`}
              className={`${styles.letter} ${letter.isSpace ? styles.spaceLetter : ""}`}
              ref={(el) => {
                if (!el) return;
                const arr = lineWordsRef.current.get(lineIndex) ?? [];
                let node = arr[flatIndex];
                if (!node) {
                  node = { el, word, letters: [] };
                  arr[flatIndex] = node;
                  lineWordsRef.current.set(lineIndex, arr);
                }
                node.letters ??= [];
                node.letters[lIdx] = {
                  el,
                  startMs: letter.startMs,
                  endMs: letter.endMs,
                };
              }}
            >
              {letter.char}
            </span>
          ))}
        </span>
      );
    }

    return (
      <span
        key={key}
        className={classNames}
        ref={(el) => {
          const arr = lineWordsRef.current.get(lineIndex) ?? [];
          if (el) {
            arr[flatIndex] = { el, word };
            lineWordsRef.current.set(lineIndex, arr);
          }
        }}
      >
        {word.text}
      </span>
    );
  };

  let body;
  if (loading) {
    body = <div className={styles.lyricsEmpty}>Loading lyrics…</div>;
  } else if (error) {
    body = <div className={styles.lyricsEmpty}>{error}</div>;
  } else if (items.length) {
    body = (
      <div
        className={`${styles.lyricsScroll} ${className}`}
        ref={scrollerRef}
        data-lyrics-type={isSyllableMode ? "Syllable" : "Line"}
      >
        <div
          className={`${styles.lyricsLines} ${hasDuetLines ? styles.hasDuetLines : ""}`}
        >
          {items.map((item, index) => {
            if (item.kind === "interlude") {
              return (
                <button
                  key={item.key}
                  ref={(el) => {
                    if (el) lineElsRef.current.set(index, el);
                    else {
                      lineElsRef.current.delete(index);
                      dotGroupsRef.current.delete(index);
                    }
                  }}
                  type="button"
                  data-line-state="notsung"
                  data-interlude="true"
                  className={`${styles.lyricLine} ${styles.musicalLine} ${styles.preHidden} ${
                    item.oppositeAligned ? styles.lyricLineOpposite : ""
                  }`}
                  onClick={() => handleLineClick(item.startMs)}
                  aria-label="Instrumental interlude"
                >
                  <span
                    className={styles.dotGroup}
                    ref={(el) => {
                      if (el) {
                        const existing = dotGroupsRef.current.get(index);
                        dotGroupsRef.current.set(index, {
                          groupEl: el,
                          dotEls: existing?.dotEls ?? [null, null, null],
                        });
                      } else {
                        dotGroupsRef.current.delete(index);
                      }
                    }}
                  >
                    {([0, 1, 2] as const).map((dotIdx) => (
                      <span
                        key={`${item.key}-d-${dotIdx}`}
                        className={styles.dot}
                        ref={(el) => {
                          let grp = dotGroupsRef.current.get(index);
                          if (!grp) {
                            grp = { groupEl: null, dotEls: [null, null, null] };
                            dotGroupsRef.current.set(index, grp);
                          }
                          grp.dotEls[dotIdx] = el;
                        }}
                      >
                        •
                      </span>
                    ))}
                  </span>
                </button>
              );
            }

            let flatCursor = 0;
            return (
              <button
                key={item.key}
                ref={(el) => {
                  if (el) lineElsRef.current.set(index, el);
                  else {
                    lineElsRef.current.delete(index);
                    lineWordsRef.current.delete(index);
                  }
                }}
                type="button"
                data-line-state="notsung"
                data-singer={item.oppositeAligned ? "secondary" : "primary"}
                data-bg={item.isBackground ? "true" : undefined}
                className={[
                  styles.lyricLine,
                  item.oppositeAligned ? styles.lyricLineOpposite : "",
                  item.isBackground ? styles.bgLine : "",
                  item.isRtl ? styles.rtlLine : "",
                ]
                  .filter(Boolean)
                  .join(" ")}
                onClick={() => handleLineClick(item.startMs)}
              >
                {item.wordGroups?.length
                  ? item.wordGroups.map((group, gIdx) => {
                      if (group.isGroup) {
                        return (
                          <span
                            key={`${item.key}-g-${gIdx}`}
                            className={styles.wordGroup}
                          >
                            {group.words.map((word) => {
                              const fIdx = flatCursor++;
                              return renderWord(
                                word,
                                index,
                                fIdx,
                                `${item.key}-w-${fIdx}`,
                              );
                            })}
                          </span>
                        );
                      }
                      const fIdx = flatCursor++;
                      return renderWord(
                        group.words[0],
                        index,
                        fIdx,
                        `${item.key}-w-${fIdx}`,
                      );
                    })
                  : item.text}
              </button>
            );
          })}

          {lyrics?.songWriters?.length ? (
            <div className={styles.lyricsCredits} data-lyrics-credits="true">
              Written by {lyrics.songWriters.join(", ")}
            </div>
          ) : null}
          {effectiveLyrics?.source === "lrcred" ? (
            <div className={styles.lyricsCredits} data-lyrics-credits="true">
              Lyrics provided by{" "}
              <a
                href={effectiveLyrics.sourceUrl ?? "https://lrc.red"}
                className={styles.lyricsCreditLink}
                target="_blank"
                rel="noopener noreferrer"
                onClick={(event) => {
                  event.preventDefault();
                  openExternalUrl(effectiveLyrics.sourceUrl ?? "https://lrc.red");
                }}
              >
                lrc.red
              </a>
            </div>
          ) : null}
        </div>
      </div>
    );
  } else if (lyrics?.plain) {
    body = (
      <div
        className={`${styles.lyricsScroll} ${className}`}
        ref={scrollerRef}
        data-lyrics-plain="true"
      >
        <AlignStatusBanner trackId={trackId} />
        <div className={styles.lyricsPlain}>{lyrics.plain}</div>
        {effectiveLyrics?.source === "lrcred" ? (
          <div className={styles.lyricsCredits} data-lyrics-credits="true">
            Lyrics provided by{" "}
            <a
              href={effectiveLyrics.sourceUrl ?? "https://lrc.red"}
              className={styles.lyricsCreditLink}
              target="_blank"
              rel="noopener noreferrer"
              onClick={(event) => {
                event.preventDefault();
                openExternalUrl(effectiveLyrics.sourceUrl ?? "https://lrc.red");
              }}
            >
              lrc.red
            </a>
          </div>
        ) : null}
      </div>
    );
  } else {
    body = (
      <div className={styles.lyricsEmpty}>No lyrics for this track.</div>
    );
  }

  return (
    <div className={`${styles.lyricsWrap} ${styles.lyricsWrapAmbient}`}>
      {body}
    </div>
  );
}
