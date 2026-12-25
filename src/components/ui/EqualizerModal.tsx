import {
  Check,
  Copy,
  Headphones,
  Link2,
  Plus,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
} from "react";

import {
  STARTER_PRESETS,
  defaultEqConfig,
  exportEqualizerApo,
  makeFlatProfile,
  parseEqualizerApo,
  resolveActiveEqProfile,
} from "../../lib/autoeq";
import {
  computeAutoHeadroom,
  evalPreparedBiquadDb,
  formatFreqLabel,
  freqToMusicalNote,
  freqToNormX,
  freqToPhi2,
  normXToFreq,
  prepareBands,
  prepareBiquad,
  preparedCompositeResponseDb,
  qToOctaves,
} from "../../lib/eqMath";
import { api, subscribePlayerEvents } from "../../lib/ipc";
import { isEcoMode, useSpectrumDemand, useWindowVisible } from "../../lib/power";
import type {
  AudioDevice,
  EqBand,
  EqConfig,
  EqFilterType,
  EqProfile,
} from "../../lib/types";
import { useEqModal } from "../../store/eq";
import { usePlayer } from "../../store/player";
import { useSettings } from "../../store/settings";
import { useToast } from "../../store/toast";
import styles from "../../styles/equalizer.module.css";
import ui from "../../styles/ui.module.css";
import { Modal } from "./Modal";
import { Slider } from "./Slider";

const SVG_W = 900;
const SVG_H = 320;
const PAD_L = 42;
const PAD_R = 18;
const PAD_T = 26;
const PAD_B = 28;
const PLOT_W = SVG_W - PAD_L - PAD_R;
const PLOT_H = SVG_H - PAD_T - PAD_B;
const FREQ_TICKS = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];
const FREQ_MINOR_TICKS = [
  30, 40, 60, 70, 80, 90, 300, 400, 600, 700, 800, 900, 3000, 4000, 6000, 7000,
  8000, 9000, 15000,
];
const DB_SCALES = [6, 12, 18, 24] as const;
const ANALYZER_BINS = 96;

const FREQ_REGIONS: { label: string; freq: number }[] = [
  { label: "SUB", freq: 34 },
  { label: "BASS", freq: 110 },
  { label: "LOW MID", freq: 340 },
  { label: "MID", freq: 1000 },
  { label: "HIGH MID", freq: 3000 },
  { label: "PRESENCE", freq: 7200 },
  { label: "AIR", freq: 15000 },
];

const FILTER_LABELS: Record<EqFilterType, string> = {
  peak: "Peak",
  "low-shelf": "Low Shelf",
  "high-shelf": "High Shelf",
};

function dbToY(db: number, range: number): number {
  const clamped = Math.max(-range, Math.min(range, db));
  return PAD_T + ((range - clamped) / (2 * range)) * PLOT_H;
}

function yToDb(y: number, range: number): number {
  const norm = (y - PAD_T) / PLOT_H;
  const db = range - norm * 2 * range;
  return Math.max(-24, Math.min(12, Math.round(db * 10) / 10));
}

function freqToX(freq: number): number {
  return PAD_L + freqToNormX(freq) * PLOT_W;
}

function xToFreq(x: number): number {
  const norm = (x - PAD_L) / PLOT_W;
  const raw = normXToFreq(norm);
  if (raw < 100) return Math.round(raw);
  if (raw < 1000) return Math.round(raw / 5) * 5;
  return Math.round(raw / 10) * 10;
}

function buildCurvePath(
  evalFn: (freq: number) => number,
  range: number,
  samples = 180,
): { line: string; area: string; peakBoost: number } {
  const parts: string[] = new Array(samples + 1);
  let peakBoost = 0;
  for (let i = 0; i <= samples; i += 1) {
    const t = i / samples;
    const freq = normXToFreq(t);
    const x = PAD_L + t * PLOT_W;
    const db = evalFn(freq);
    if (db > peakBoost) peakBoost = db;
    const y = dbToY(db, range);
    parts[i] = `${i === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`;
  }
  const zeroY = dbToY(0, range);
  const line = parts.join(" ");
  const area = `${line} L${(PAD_L + PLOT_W).toFixed(1)},${zeroY.toFixed(1)} L${PAD_L.toFixed(1)},${zeroY.toFixed(1)} Z`;
  return { line, area, peakBoost };
}

export function EqualizerModal() {
  const open = useEqModal((state) => state.open);
  const closeModal = useEqModal((state) => state.closeModal);
  const settings = useSettings((state) => state.settings);
  const patchSettings = useSettings((state) => state.patch);

  const [draft, setDraft] = useState<EqConfig>(() =>
    settings?.eq ? structuredClone(settings.eq) : defaultEqConfig(),
  );
  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [selectedBand, setSelectedBand] = useState(0);
  const [draggingBand, setDraggingBand] = useState<number | null>(null);
  const [dbScale, setDbScale] = useState<(typeof DB_SCALES)[number]>(12);
  const [hoverPt, setHoverPt] = useState<{ x: number; y: number; freq: number } | null>(null);
  const [abSlot, setAbSlot] = useState<"A" | "B">("A");
  const slotBRef = useRef<EqProfile | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importName, setImportName] = useState("");
  const [importText, setImportText] = useState("");
  const [copiedExport, setCopiedExport] = useState(false);

  const svgRef = useRef<SVGSVGElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const lastLivePushRef = useRef(0);
  const livePushTimerRef = useRef<number | null>(null);

  const currentDeviceId = settings?.audioDevice ?? "";

  // Only sync draft & query audio devices when the modal opens — never re-run
  // `listAudioDevices()` on `settings.eq` edits, because GStreamer's WASAPI2
  // device monitor can stutter/invalidate active Windows playback.
  useEffect(() => {
    if (!open) return;
    const latestEq = useSettings.getState().settings?.eq;
    setDraft(latestEq ? structuredClone(latestEq) : defaultEqConfig());
    setImportOpen(false);
    if (useSettings.getState().settings?.audioDevice) {
      void api
        .listAudioDevices()
        .then(setDevices)
        .catch(() => {});
    }
  }, [open]);

  useEffect(() => {
    return () => {
      if (livePushTimerRef.current != null) {
        window.clearTimeout(livePushTimerRef.current);
      }
    };
  }, []);

  // High-resolution 96-bin 20 Hz–20 kHz monochrome RTA + peak-hold trace behind the EQ curve.
  const windowVisible = useWindowVisible();
  const playing = usePlayer((state) => state.status === "playing");
  useSpectrumDemand(open && windowVisible && playing);

  useEffect(() => {
    if (!open || !windowVisible) return;
    const target = new Float32Array(ANALYZER_BINS);
    const smoothed = new Float32Array(ANALYZER_BINS);
    const peaks = new Float32Array(ANALYZER_BINS);
    let rafId = 0;
    let lastDrawAt = 0;
    let ctx: CanvasRenderingContext2D | null = null;
    let cssW = 0;
    let cssH = 0;
    let dpr = Math.min(window.devicePixelRatio || 1, 2);
    let fillGrad: CanvasGradient | null = null;
    let observedCanvas: HTMLCanvasElement | null = null;

    const syncCanvas = (canvas: HTMLCanvasElement, w: number, h: number) => {
      if (w <= 0 || h <= 0) return;
      const nextDpr = Math.min(window.devicePixelRatio || 1, 2);
      const targetW = Math.round(w * nextDpr);
      const targetH = Math.round(h * nextDpr);
      const sizeChanged =
        w !== cssW ||
        h !== cssH ||
        nextDpr !== dpr ||
        canvas.width !== targetW ||
        canvas.height !== targetH;
      if (canvas.width !== targetW || canvas.height !== targetH) {
        canvas.width = targetW;
        canvas.height = targetH;
      }
      if (!ctx || ctx.canvas !== canvas) {
        ctx = canvas.getContext("2d");
        fillGrad = null;
      }
      if (ctx && (sizeChanged || !fillGrad)) {
        cssW = w;
        cssH = h;
        dpr = nextDpr;
        const scaleY = h / SVG_H;
        const bottom = (PAD_T + PLOT_H) * scaleY;
        const plotH = PLOT_H * scaleY;
        const grad = ctx.createLinearGradient(0, bottom - plotH * 0.84, 0, bottom);
        grad.addColorStop(0, "rgba(255, 255, 255, 0.14)");
        grad.addColorStop(0.65, "rgba(255, 255, 255, 0.05)");
        grad.addColorStop(1, "rgba(255, 255, 255, 0.005)");
        fillGrad = grad;
      }
    };

    const resizeObserver =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver((entries) => {
            const entry = entries[0];
            const canvas = canvasRef.current;
            if (!entry || !canvas) return;
            syncCanvas(canvas, entry.contentRect.width, entry.contentRect.height);
          })
        : null;

    const ensureObserved = (canvas: HTMLCanvasElement) => {
      if (observedCanvas === canvas) return;
      if (observedCanvas) resizeObserver?.unobserve(observedCanvas);
      observedCanvas = canvas;
      resizeObserver?.observe(canvas);
      syncCanvas(canvas, canvas.clientWidth, canvas.clientHeight);
    };

    if (canvasRef.current) {
      ensureObserved(canvasRef.current);
    }

    const schedule = () => {
      if (!rafId) {
        rafId = window.requestAnimationFrame(draw);
      }
    };

    const unsubscribe = subscribePlayerEvents({
      spectrum: (event) => {
        const src = event.analyzer?.length ? event.analyzer : event.detailed;
        if (!src?.length) return;
        const len = src.length;
        for (let i = 0; i < ANALYZER_BINS; i += 1) {
          const pos = (i / (ANALYZER_BINS - 1)) * (len - 1);
          const i0 = Math.floor(pos);
          const i1 = Math.min(len - 1, i0 + 1);
          const frac = pos - i0;
          const v = (src[i0] ?? 0) * (1 - frac) + (src[i1] ?? 0) * frac;
          target[i] = Math.max(0, Math.min(1, v));
        }
        schedule();
      },
    });

    const draw = (now: number) => {
      rafId = 0;
      if (isEcoMode() && lastDrawAt > 0 && now - lastDrawAt < 30) {
        schedule();
        return;
      }
      lastDrawAt = now;

      const isPlaying = usePlayer.getState().status === "playing";
      if (!isPlaying) {
        target.fill(0);
      }
      let activeEnergy = 0;
      const canvas = canvasRef.current;
      if (canvas) {
        ensureObserved(canvas);
        if (cssW <= 0 || cssH <= 0 || !ctx) {
          syncCanvas(canvas, canvas.clientWidth, canvas.clientHeight);
        }
        const curDpr = Math.min(window.devicePixelRatio || 1, 2);
        if (curDpr !== dpr && cssW > 0 && cssH > 0) {
          syncCanvas(canvas, cssW, cssH);
        }
        if (ctx && cssW > 0 && cssH > 0) {
          const w = cssW;
          const h = cssH;
          ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
          ctx.clearRect(0, 0, w, h);

          let energy = 0;
          for (let i = 0; i < ANALYZER_BINS; i += 1) {
            const t = target[i];
            const rate = t > smoothed[i] ? 0.42 : 0.14;
            smoothed[i] += (t - smoothed[i]) * rate;
            if (smoothed[i] >= peaks[i]) {
              peaks[i] = smoothed[i];
            } else {
              peaks[i] = Math.max(smoothed[i], peaks[i] - 0.0045);
            }
            energy += peaks[i];
          }
          activeEnergy = energy;

          if (energy > 0.01) {
            const scaleX = w / SVG_W;
            const scaleY = h / SVG_H;
            const left = PAD_L * scaleX;
            const width = PLOT_W * scaleX;
            const bottom = (PAD_T + PLOT_H) * scaleY;
            const plotH = PLOT_H * scaleY;

            const traceY = (val: number) => bottom - Math.pow(val, 1.08) * plotH * 0.84;

            // Live FFT filled spectrum
            ctx.beginPath();
            ctx.moveTo(left, bottom);
            for (let i = 0; i < ANALYZER_BINS; i += 1) {
              const x = left + (i / (ANALYZER_BINS - 1)) * width;
              ctx.lineTo(x, traceY(smoothed[i]));
            }
            ctx.lineTo(left + width, bottom);
            ctx.closePath();

            if (fillGrad) {
              ctx.fillStyle = fillGrad;
              ctx.fill();
            }

            // Crisp live FFT stroke
            ctx.beginPath();
            for (let i = 0; i < ANALYZER_BINS; i += 1) {
              const x = left + (i / (ANALYZER_BINS - 1)) * width;
              const y = traceY(smoothed[i]);
              if (i === 0) ctx.moveTo(x, y);
              else ctx.lineTo(x, y);
            }
            ctx.strokeStyle = "rgba(255, 255, 255, 0.22)";
            ctx.lineWidth = 1;
            ctx.stroke();

            // Delicate peak-hold trace
            ctx.beginPath();
            for (let i = 0; i < ANALYZER_BINS; i += 1) {
              const x = left + (i / (ANALYZER_BINS - 1)) * width;
              const y = traceY(peaks[i]);
              if (i === 0) ctx.moveTo(x, y);
              else ctx.lineTo(x, y);
            }
            ctx.strokeStyle = "rgba(255, 255, 255, 0.11)";
            ctx.lineWidth = 0.8;
            ctx.stroke();
          }
        }
      }
      if (isPlaying || activeEnergy > 0.01) {
        schedule();
      }
    };

    schedule();
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      resizeObserver?.disconnect();
      unsubscribe();
    };
  }, [open, windowVisible]);

  const currentDeviceName = useMemo(() => {
    if (!currentDeviceId) return "System default";
    return (
      devices.find((d) => d.id === currentDeviceId)?.name ?? currentDeviceId
    );
  }, [devices, currentDeviceId]);

  const activeProfile = useMemo(
    () => resolveActiveEqProfile(draft, currentDeviceId || null),
    [draft, currentDeviceId],
  );

  const isLinkedToDevice =
    draft.deviceProfiles[currentDeviceId] === activeProfile.id;

  useEffect(() => {
    if (selectedBand >= activeProfile.bands.length) {
      setSelectedBand(Math.max(0, activeProfile.bands.length - 1));
    }
  }, [activeProfile.bands.length, selectedBand]);

  const commit = useCallback(
    (next: EqConfig, persist: boolean) => {
      setDraft(next);
      draftRef.current = next;
      if (persist) {
        if (livePushTimerRef.current != null) {
          window.clearTimeout(livePushTimerRef.current);
          livePushTimerRef.current = null;
        }
        lastLivePushRef.current = performance.now();
        void api.playerSetEq(next).catch((err: unknown) => {
          usePlayer.getState().reportError(String(err));
        });
        void patchSettings({ eq: next }).catch((err: unknown) => {
          usePlayer.getState().reportError(String(err));
        });
        return;
      }

      // Throttle live drag IPC pushes to ~30 Hz so GStreamer's IIR equalizer
      // isn't locked on every 120 Hz mousemove event.
      const now = performance.now();
      const elapsed = now - lastLivePushRef.current;
      if (elapsed >= 33) {
        lastLivePushRef.current = now;
        void api.playerSetEq(next).catch(() => {});
      } else if (livePushTimerRef.current == null) {
        livePushTimerRef.current = window.setTimeout(() => {
          livePushTimerRef.current = null;
          lastLivePushRef.current = performance.now();
          void api.playerSetEq(draftRef.current).catch(() => {});
        }, 33 - elapsed);
      }
    },
    [patchSettings],
  );

  const updateActiveProfile = useCallback(
    (updater: (profile: EqProfile) => EqProfile, persist: boolean) => {
      const prev = draftRef.current;
      const target = resolveActiveEqProfile(prev, currentDeviceId || null);
      const profiles = prev.profiles.map((p) =>
        p.id === target.id ? updater(p) : p,
      );
      commit({ ...prev, profiles }, persist);
    },
    [commit, currentDeviceId],
  );

  const updateBand = useCallback(
    (index: number, patch: Partial<EqBand>, persist: boolean) => {
      updateActiveProfile(
        (profile) => ({
          ...profile,
          bands: profile.bands.map((b, i) =>
            i === index ? { ...b, ...patch } : b,
          ),
        }),
        persist,
      );
    },
    [updateActiveProfile],
  );

  const dbRange = dbScale;

  const { dbTicks, dbMinorTicks } = useMemo(() => {
    if (dbRange === 6) {
      return { dbTicks: [6, 4, 2, 0, -2, -4, -6], dbMinorTicks: [5, 3, 1, -1, -3, -5] };
    }
    if (dbRange === 12) {
      return { dbTicks: [12, 6, 0, -6, -12], dbMinorTicks: [9, 3, -3, -9] };
    }
    if (dbRange === 18) {
      return { dbTicks: [18, 12, 6, 0, -6, -12, -18], dbMinorTicks: [15, 9, 3, -3, -9, -15] };
    }
    return { dbTicks: [24, 12, 0, -12, -24], dbMinorTicks: [18, 6, -6, -18] };
  }, [dbRange]);

  const preparedBands = useMemo(
    () => prepareBands(activeProfile.bands),
    [activeProfile.bands],
  );

  const composite = useMemo(
    () =>
      buildCurvePath(
        (f) => preparedCompositeResponseDb(preparedBands, f),
        dbRange,
      ),
    [preparedBands, dbRange],
  );

  const peakBoost = composite.peakBoost;
  const netPeak = peakBoost + activeProfile.preamp;
  const clipRisk = draft.enabled && netPeak > 0.1;

  const cycleDbScale = () => {
    const idx = DB_SCALES.indexOf(dbScale);
    setDbScale(DB_SCALES[(idx + 1) % DB_SCALES.length]);
  };

  const toggleAbSlot = (nextSlot: "A" | "B") => {
    if (nextSlot === abSlot) return;
    const current = structuredClone(activeProfile);
    const other = slotBRef.current ?? makeFlatProfile(activeProfile.id, activeProfile.name);
    slotBRef.current = current;
    setAbSlot(nextSlot);
    updateActiveProfile(
      (profile) => ({
        ...profile,
        preamp: other.preamp,
        bands: structuredClone(other.bands),
      }),
      true,
    );
  };

  const selectedBandObj = activeProfile.bands[selectedBand] ?? null;

  const selectedBandCurve = useMemo(() => {
    if (!selectedBandObj || !selectedBandObj.enabled) return "";
    const prepared = prepareBiquad(selectedBandObj);
    if (!prepared) {
      return buildCurvePath(() => 0, dbRange, 140).line;
    }
    return buildCurvePath(
      (f) => evalPreparedBiquadDb(prepared, freqToPhi2(f)),
      dbRange,
      140,
    ).line;
  }, [selectedBandObj, dbRange]);

  const svgPoint = (clientX: number, clientY: number) => {
    const svg = svgRef.current;
    if (!svg) return null;
    const rect = svg.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    return {
      x: ((clientX - rect.left) / rect.width) * SVG_W,
      y: ((clientY - rect.top) / rect.height) * SVG_H,
    };
  };

  const onNodePointerDown = (
    index: number,
    event: ReactPointerEvent<SVGGElement>,
  ) => {
    event.stopPropagation();
    setSelectedBand(index);
    setDraggingBand(index);
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
  };

  const onSvgPointerMove = (event: ReactPointerEvent<SVGSVGElement>) => {
    const pt = svgPoint(event.clientX, event.clientY);
    if (!pt) return;
    if (
      pt.x >= PAD_L &&
      pt.x <= PAD_L + PLOT_W &&
      pt.y >= PAD_T &&
      pt.y <= PAD_T + PLOT_H
    ) {
      setHoverPt({ x: pt.x, y: pt.y, freq: xToFreq(pt.x) });
    } else {
      setHoverPt(null);
    }
    if (draggingBand == null) return;
    const freq = xToFreq(pt.x);
    const gain = yToDb(pt.y, dbRange);
    updateBand(draggingBand, { freq, gain, enabled: true }, false);
  };

  const onSvgPointerUp = () => {
    if (draggingBand == null) return;
    setDraggingBand(null);
    commit(draftRef.current, true);
  };

  const onSvgDoubleClick = (event: ReactMouseEvent<SVGSVGElement>) => {
    if (activeProfile.bands.length >= 24) return;
    const pt = svgPoint(event.clientX, event.clientY);
    if (!pt) return;
    if (
      pt.x < PAD_L ||
      pt.x > PAD_L + PLOT_W ||
      pt.y < PAD_T ||
      pt.y > PAD_T + PLOT_H
    ) {
      return;
    }
    const nextBand: EqBand = {
      freq: xToFreq(pt.x),
      gain: yToDb(pt.y, dbRange),
      q: 1.41,
      filterType: "peak",
      enabled: true,
    };
    updateActiveProfile(
      (profile) => ({ ...profile, bands: [...profile.bands, nextBand] }),
      true,
    );
    setSelectedBand(activeProfile.bands.length);
  };

  const onNodeWheel = (
    index: number,
    event: ReactWheelEvent<SVGGElement>,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const band = activeProfile.bands[index];
    if (!band) return;
    const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12;
    const nextQ = Math.max(
      0.1,
      Math.min(18, Math.round(band.q * factor * 100) / 100),
    );
    setSelectedBand(index);
    updateBand(index, { q: nextQ }, true);
  };

  const selectProfileOrPreset = (value: string) => {
    const starter = STARTER_PRESETS.find((p) => p.id === value);
    if (starter && !draft.profiles.some((p) => p.id === value)) {
      const profiles = [...draft.profiles, structuredClone(starter)];
      const deviceProfiles = { ...draft.deviceProfiles };
      if (deviceProfiles[currentDeviceId]) {
        deviceProfiles[currentDeviceId] = starter.id;
      }
      commit(
        {
          ...draft,
          enabled: true,
          activeProfileId: starter.id,
          profiles,
          deviceProfiles,
        },
        true,
      );
      setSelectedBand(0);
      return;
    }

    const next: EqConfig = {
      ...draft,
      activeProfileId: value,
      deviceProfiles: { ...draft.deviceProfiles },
    };
    if (next.deviceProfiles[currentDeviceId]) {
      next.deviceProfiles[currentDeviceId] = value;
    }
    commit(next, true);
  };

  const toggleLinkToDevice = () => {
    const deviceProfiles = { ...draft.deviceProfiles };
    if (isLinkedToDevice) {
      delete deviceProfiles[currentDeviceId];
      useToast.getState().show(`Unlinked EQ profile from ${currentDeviceName}`);
    } else {
      deviceProfiles[currentDeviceId] = activeProfile.id;
      useToast
        .getState()
        .show(`Linked “${activeProfile.name}” to ${currentDeviceName}`);
    }
    commit({ ...draft, deviceProfiles }, true);
  };

  const addBand = () => {
    if (activeProfile.bands.length >= 24) return;
    const nextBand: EqBand = {
      freq: 1000,
      gain: 0,
      q: 1.41,
      filterType: "peak",
      enabled: true,
    };
    updateActiveProfile(
      (profile) => ({ ...profile, bands: [...profile.bands, nextBand] }),
      true,
    );
    setSelectedBand(activeProfile.bands.length);
  };

  const removeBand = (index: number) => {
    if (activeProfile.bands.length <= 1) return;
    updateActiveProfile(
      (profile) => ({
        ...profile,
        bands: profile.bands.filter((_, i) => i !== index),
      }),
      true,
    );
    setSelectedBand((prev) =>
      Math.max(0, Math.min(prev, activeProfile.bands.length - 2)),
    );
  };

  const resetActiveProfile = () => {
    updateActiveProfile(
      (profile) => ({
        ...profile,
        preamp: 0,
        bands: profile.bands.map((b) => ({ ...b, gain: 0, enabled: true })),
      }),
      true,
    );
  };

  const applyAutoHeadroom = () => {
    const preamp = computeAutoHeadroom(activeProfile.bands);
    updateActiveProfile((profile) => ({ ...profile, preamp }), true);
  };

  const deleteActiveProfile = () => {
    if (draft.profiles.length <= 1 || activeProfile.id === "flat") return;
    const profiles = draft.profiles.filter((p) => p.id !== activeProfile.id);
    const fallbackId = profiles[0]?.id ?? "flat";
    const deviceProfiles = { ...draft.deviceProfiles };
    for (const [dev, profId] of Object.entries(deviceProfiles)) {
      if (profId === activeProfile.id) delete deviceProfiles[dev];
    }
    commit(
      {
        ...draft,
        activeProfileId: fallbackId,
        profiles,
        deviceProfiles,
      },
      true,
    );
  };

  const parsedImport = useMemo(
    () => (importText.trim() ? parseEqualizerApo(importText) : null),
    [importText],
  );

  const onFilePicked = (file: File | undefined) => {
    if (!file) return;
    const baseName = file.name
      .replace(/\.txt$/i, "")
      .replace(/\s*ParametricEQ$/i, "")
      .trim();
    if (!importName.trim()) setImportName(baseName || "Imported AutoEQ");
    void file.text().then((content) => setImportText(content));
  };

  const confirmImport = () => {
    if (!parsedImport || !parsedImport.bands.length) return;
    const id = `autoeq-${Date.now()}`;
    const name = importName.trim() || "AutoEQ Profile";
    const profile: EqProfile = {
      id,
      name,
      preamp: parsedImport.preamp,
      bands: parsedImport.bands,
    };
    const deviceProfiles = { ...draft.deviceProfiles };
    if (deviceProfiles[currentDeviceId]) {
      deviceProfiles[currentDeviceId] = id;
    }
    commit(
      {
        ...draft,
        enabled: true,
        activeProfileId: id,
        profiles: [...draft.profiles, profile],
        deviceProfiles,
      },
      true,
    );
    setImportOpen(false);
    setImportName("");
    setImportText("");
    setSelectedBand(0);
    useToast
      .getState()
      .show(`Imported “${name}” (${profile.bands.length} bands)`);
  };

  const onCopyExport = () => {
    const text = exportEqualizerApo(activeProfile);
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedExport(true);
      window.setTimeout(() => setCopiedExport(false), 1400);
      useToast.getState().show("Copied EqualizerAPO profile to clipboard");
    });
  };

  const onCreateBlankProfile = () => {
    const id = `custom-${Date.now()}`;
    const name = `Custom ${draft.profiles.length}`;
    const profile = makeFlatProfile(id, name);
    commit(
      {
        ...draft,
        activeProfileId: id,
        profiles: [...draft.profiles, profile],
      },
      true,
    );
  };

  const unloadedPresets = useMemo(
    () =>
      STARTER_PRESETS.filter(
        (preset) => !draft.profiles.some((p) => p.id === preset.id),
      ),
    [draft.profiles],
  );

  const selectedX = selectedBandObj ? freqToX(selectedBandObj.freq) : 0;
  const selectedY = selectedBandObj
    ? dbToY(selectedBandObj.gain, dbRange)
    : 0;
  const zeroY = dbToY(0, dbRange);

  return (
    <Modal
      open={open}
      title="Parametric EQ"
      onClose={closeModal}
      className={styles.modal}
    >
      {/* Unified Studio Header */}
      <div className={styles.modalHeader}>
        <div className={styles.headerLeft}>
          <span className={styles.modalTitle}>Parametric EQ</span>
          <button
            type="button"
            className={`${styles.powerBtn} ${draft.enabled ? styles.powerBtnOn : ""}`}
            onClick={() => commit({ ...draft, enabled: !draft.enabled }, true)}
            aria-pressed={draft.enabled}
          >
            <span className={styles.powerDot} />
            {draft.enabled ? "Active" : "Bypassed"}
          </button>

          <select
            className={styles.profileSelect}
            aria-label="EQ Profile"
            value={activeProfile.id}
            onChange={(e) => selectProfileOrPreset(e.target.value)}
          >
            <optgroup label="Profiles">
              {draft.profiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </optgroup>
            {unloadedPresets.length ? (
              <optgroup label="Starter Curves">
                {unloadedPresets.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </optgroup>
            ) : null}
          </select>

          <button
            type="button"
            className={styles.iconBtn}
            onClick={onCreateBlankProfile}
            title="New blank profile"
          >
            <Plus size={13} />
          </button>
        </div>

        <div className={styles.headerRight}>
          <div className={styles.abGroup} title="Compare A/B EQ curves live">
            <button
              type="button"
              className={`${styles.abBtn} ${abSlot === "A" ? styles.abBtnActive : ""}`}
              onClick={() => toggleAbSlot("A")}
            >
              A
            </button>
            <button
              type="button"
              className={`${styles.abBtn} ${abSlot === "B" ? styles.abBtnActive : ""}`}
              onClick={() => toggleAbSlot("B")}
            >
              B
            </button>
          </div>
          <button
            type="button"
            className={`${styles.iconBtn} ${importOpen ? styles.iconBtnActive : ""}`}
            onClick={() => setImportOpen((v) => !v)}
          >
            <Upload size={13} />
            Import AutoEQ
          </button>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={onCopyExport}
            title="Copy as EqualizerAPO .txt"
          >
            {copiedExport ? <Check size={13} /> : <Copy size={13} />}
            Export
          </button>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={resetActiveProfile}
            title="Flatten all bands"
          >
            <RotateCcw size={13} />
          </button>
          {activeProfile.id !== "flat" && draft.profiles.length > 1 ? (
            <button
              type="button"
              className={styles.iconBtn}
              onClick={deleteActiveProfile}
              title="Delete profile"
            >
              <Trash2 size={13} />
            </button>
          ) : null}
          <button
            type="button"
            className={styles.closeBtn}
            onClick={closeModal}
            aria-label="Close Parametric EQ"
          >
            <X size={15} />
          </button>
        </div>
      </div>

      <div className={styles.shell}>
        {/* AutoEQ / EqualizerAPO Import drawer */}
        {importOpen ? (
          <div className={styles.importPanel}>
            <div className={styles.importHeader}>
              <span className={styles.importTitle}>
                Import AutoEQ / EqualizerAPO (.txt)
              </span>
              <input
                ref={fileInputRef}
                type="file"
                accept=".txt,text/plain"
                style={{ display: "none" }}
                onChange={(e) => onFilePicked(e.target.files?.[0])}
              />
              <button
                type="button"
                className={styles.iconBtn}
                onClick={() => fileInputRef.current?.click()}
              >
                <Upload size={13} />
                Choose .txt file
              </button>
            </div>
            <div className={styles.importRow}>
              <input
                type="text"
                className={styles.importName}
                placeholder="Profile name (e.g. Sennheiser HD 600 — Oratory1990)"
                value={importName}
                onChange={(e) => setImportName(e.target.value)}
              />
            </div>
            <textarea
              className={styles.importTextarea}
              placeholder={
                "Preamp: -6.2 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 215 Hz Gain -2.4 dB Q 1.15"
              }
              value={importText}
              onChange={(e) => setImportText(e.target.value)}
            />
            <div className={styles.importFooter}>
              <span>
                {parsedImport
                  ? parsedImport.bands.length > 0
                    ? `Detected ${parsedImport.bands.length} bands · Preamp ${parsedImport.preamp.toFixed(1)} dB`
                    : "No valid EqualizerAPO Filter lines found."
                  : "Paste Oratory1990 / AutoEQ ParametricEQ text or choose a .txt file."}
              </span>
              <button
                type="button"
                className={`${ui.button} ${ui.primary}`}
                disabled={!parsedImport || parsedImport.bands.length === 0}
                onClick={confirmImport}
              >
                Import Profile
              </button>
            </div>
          </div>
        ) : null}

        {/* Hero Frequency Response Canvas with live FFT spectrum */}
        <div
          className={`${styles.graphCard} ${!draft.enabled ? styles.graphCardDisabled : ""}`}
        >
          <canvas ref={canvasRef} className={styles.spectrumCanvas} />
          <svg
            ref={svgRef}
            className={styles.graphSvg}
            viewBox={`0 0 ${SVG_W} ${SVG_H}`}
            onPointerMove={onSvgPointerMove}
            onPointerLeave={() => setHoverPt(null)}
            onPointerUp={onSvgPointerUp}
            onPointerCancel={onSvgPointerUp}
            onDoubleClick={onSvgDoubleClick}
          >
            <defs>
              <linearGradient id="hushEqFill" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="rgba(244,244,248,0.18)" />
                <stop offset="50%" stopColor="rgba(244,244,248,0.02)" />
                <stop offset="100%" stopColor="rgba(244,244,248,0.13)" />
              </linearGradient>
            </defs>

            {/* Subtle studio frequency-region headers */}
            {FREQ_REGIONS.map((region) => (
              <text
                key={region.label}
                x={freqToX(region.freq)}
                y={15}
                className={styles.regionLabel}
              >
                {region.label}
              </text>
            ))}

            {/* Minor decade log-frequency grid */}
            {FREQ_MINOR_TICKS.map((freq) => {
              const x = freqToX(freq);
              return (
                <line
                  key={`mf-${freq}`}
                  x1={x}
                  y1={PAD_T}
                  x2={x}
                  y2={PAD_T + PLOT_H}
                  className={styles.gridMinor}
                />
              );
            })}

            {/* Minor dB grid */}
            {dbMinorTicks.map((db) => {
              const y = dbToY(db, dbRange);
              return (
                <line
                  key={`md-${db}`}
                  x1={PAD_L}
                  y1={y}
                  x2={PAD_L + PLOT_W}
                  y2={y}
                  className={styles.gridMinor}
                />
              );
            })}

            {/* Vertical log-frequency grid */}
            {FREQ_TICKS.map((freq) => {
              const x = freqToX(freq);
              return (
                <g key={freq}>
                  <line
                    x1={x}
                    y1={PAD_T}
                    x2={x}
                    y2={PAD_T + PLOT_H}
                    className={styles.gridLine}
                  />
                  <text
                    x={x}
                    y={SVG_H - 9}
                    textAnchor="middle"
                    className={styles.axisLabel}
                  >
                    {formatFreqLabel(freq)}
                  </text>
                </g>
              );
            })}

            {/* Horizontal dB grid */}
            {dbTicks.map((db) => {
              const y = dbToY(db, dbRange);
              return (
                <g key={db}>
                  <line
                    x1={PAD_L}
                    y1={y}
                    x2={PAD_L + PLOT_W}
                    y2={y}
                    className={db === 0 ? styles.gridZero : styles.gridLine}
                  />
                  <text
                    x={PAD_L - 8}
                    y={y + 3}
                    textAnchor="end"
                    className={styles.axisLabel}
                  >
                    {db > 0 ? `+${db}` : db}
                  </text>
                </g>
              );
            })}

            {/* Live hover cursor crosshair */}
            {hoverPt && draggingBand == null ? (
              <line
                x1={hoverPt.x}
                y1={PAD_T}
                x2={hoverPt.x}
                y2={PAD_T + PLOT_H}
                className={styles.cursorLine}
              />
            ) : null}

            {/* Selected band crosshair guide */}
            {selectedBandObj ? (
              <g>
                <line
                  x1={selectedX}
                  y1={selectedY}
                  x2={selectedX}
                  y2={zeroY}
                  className={styles.crosshair}
                />
                <line
                  x1={PAD_L}
                  y1={selectedY}
                  x2={selectedX}
                  y2={selectedY}
                  className={styles.crosshair}
                />
              </g>
            ) : null}

            {/* Shaded response area, selected band hairline & glowing curve */}
            <path
              d={composite.area}
              className={styles.compositeArea}
              fill="url(#hushEqFill)"
            />
            {selectedBandCurve ? (
              <path d={selectedBandCurve} className={styles.bandCurve} />
            ) : null}
            <path d={composite.line} className={styles.compositeStroke} />

            {/* Perfectly circular draggable band nodes */}
            {activeProfile.bands.map((band, index) => {
              const x = freqToX(band.freq);
              const y = dbToY(band.gain, dbRange);
              const isSelected = index === selectedBand;
              const isMuted = !band.enabled;
              return (
                <g
                  key={index}
                  className={styles.nodeGroup}
                  onPointerDown={(e) => onNodePointerDown(index, e)}
                  onDoubleClick={(e) => {
                    e.stopPropagation();
                    updateBand(index, { gain: 0 }, true);
                  }}
                  onWheel={(e) => onNodeWheel(index, e)}
                >
                  {isSelected ? (
                    <circle cx={x} cy={y} r={16} className={styles.nodeHalo} />
                  ) : null}
                  <circle
                    cx={x}
                    cy={y}
                    r={isSelected ? 10 : 8}
                    className={`${styles.nodeCircle} ${
                      isSelected ? styles.nodeCircleSelected : ""
                    } ${isMuted ? styles.nodeCircleMuted : ""}`}
                  />
                  <text
                    x={x}
                    y={y}
                    className={`${styles.nodeIndex} ${
                      isSelected ? styles.nodeIndexSelected : ""
                    } ${isMuted ? styles.nodeIndexMuted : ""}`}
                  >
                    {index + 1}
                  </text>
                </g>
              );
            })}
          </svg>

          <button
            type="button"
            className={styles.scaleBtn}
            onClick={cycleDbScale}
            title="Cycle vertical dB zoom scale (±6 / ±12 / ±18 / ±24 dB)"
          >
            ±{dbRange} dB
          </button>

          {hoverPt && draggingBand == null ? (() => {
            const hoverDb = preparedCompositeResponseDb(preparedBands, hoverPt.freq);
            return (
              <div className={styles.graphHud}>
                <span>{hoverPt.freq} Hz</span>
                <span className={styles.hudSep}>·</span>
                <span>{freqToMusicalNote(hoverPt.freq)}</span>
                <span className={styles.hudSep}>·</span>
                <span>
                  Curve {hoverDb > 0 ? "+" : ""}
                  {hoverDb.toFixed(1)} dB
                </span>
              </div>
            );
          })() : selectedBandObj ? (
            <div className={styles.graphHud}>
              <span>Band {selectedBand + 1}</span>
              <span className={styles.hudSep}>·</span>
              <span>
                {Math.round(selectedBandObj.freq)} Hz (
                {freqToMusicalNote(selectedBandObj.freq)})
              </span>
              <span className={styles.hudSep}>·</span>
              <span>
                {selectedBandObj.gain > 0 ? "+" : ""}
                {selectedBandObj.gain.toFixed(1)} dB
              </span>
              <span className={styles.hudSep}>·</span>
              <span>
                Q {selectedBandObj.q.toFixed(2)} (BW{" "}
                {qToOctaves(selectedBandObj.q).toFixed(2)} oct)
              </span>
            </div>
          ) : null}
        </div>

        {/* Selected Band Precision Controls */}
        {selectedBandObj ? (
          <div className={styles.consoleRow}>
            <div className={styles.consoleGroup}>
              <span className={styles.bandTag}>Band {selectedBand + 1}</span>
              <div className={ui.segmented}>
                {(["low-shelf", "peak", "high-shelf"] as EqFilterType[]).map(
                  (ft) => (
                    <button
                      key={ft}
                      type="button"
                      className={`${ui.segment} ${
                        selectedBandObj.filterType === ft ? ui.segmentActive : ""
                      }`}
                      onClick={() =>
                        updateBand(selectedBand, { filterType: ft }, true)
                      }
                    >
                      {FILTER_LABELS[ft]}
                    </button>
                  ),
                )}
              </div>
            </div>

            <div className={styles.consoleGroup}>
              <label className={styles.numField}>
                Hz
                <input
                  type="number"
                  className={styles.numInput}
                  min={20}
                  max={20000}
                  step={1}
                  value={Math.round(selectedBandObj.freq)}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { freq: Math.max(20, Math.min(20000, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <label className={styles.numField}>
                dB
                <input
                  type="number"
                  className={styles.numInput}
                  min={-24}
                  max={12}
                  step={0.1}
                  value={Number(selectedBandObj.gain.toFixed(1))}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { gain: Math.max(-24, Math.min(12, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <label className={styles.numField}>
                Q
                <input
                  type="number"
                  className={styles.numInput}
                  min={0.1}
                  max={18}
                  step={0.05}
                  value={Number(selectedBandObj.q.toFixed(2))}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { q: Math.max(0.1, Math.min(18, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <span className={styles.bwTag}>
                BW {qToOctaves(selectedBandObj.q).toFixed(2)} oct
              </span>
              <button
                type="button"
                className={`${styles.iconBtn} ${selectedBandObj.enabled ? styles.iconBtnActive : ""}`}
                onClick={() =>
                  updateBand(
                    selectedBand,
                    { enabled: !selectedBandObj.enabled },
                    true,
                  )
                }
              >
                {selectedBandObj.enabled ? "On" : "Muted"}
              </button>
              <button
                type="button"
                className={styles.iconBtn}
                onClick={() => removeBand(selectedBand)}
                disabled={activeProfile.bands.length <= 1}
                title="Remove band"
              >
                <Trash2 size={13} />
              </button>
            </div>
          </div>
        ) : null}

        {/* Preamp & Per-Device Link */}
        <div className={styles.bottomBar}>
          <div className={styles.preampBar}>
            <span className={styles.preampLabel}>Preamp</span>
            <Slider
              value={activeProfile.preamp + 18}
              max={24}
              step={0.1}
              ariaLabel="EQ Preamp"
              onChange={(v) =>
                updateActiveProfile(
                  (p) => ({ ...p, preamp: Math.round((v - 18) * 10) / 10 }),
                  true,
                )
              }
            />
            <span className={styles.preampValue}>
              {activeProfile.preamp > 0 ? "+" : ""}
              {activeProfile.preamp.toFixed(1)} dB
            </span>
            <span
              className={`${styles.peakPill} ${clipRisk ? styles.peakPillClip : ""}`}
              title={
                clipRisk
                  ? `Peak boost + preamp = +${netPeak.toFixed(1)} dB (may clip)`
                  : `Peak boost: +${peakBoost.toFixed(1)} dB`
              }
            >
              {clipRisk
                ? `Clip +${netPeak.toFixed(1)} dB`
                : `Peak +${peakBoost.toFixed(1)} dB`}
            </span>
            <button
              type="button"
              className={styles.iconBtn}
              onClick={applyAutoHeadroom}
              title="Automatically set preamp so peak boost never clips 0 dBFS"
            >
              <Sparkles size={13} />
              Auto headroom
            </button>
          </div>

          <div className={styles.deviceBar}>
            <div className={styles.deviceInfo} title={currentDeviceName}>
              <Headphones size={13} />
              <span className={styles.deviceName}>{currentDeviceName}</span>
            </div>
            <button
              type="button"
              className={`${styles.iconBtn} ${isLinkedToDevice ? styles.iconBtnActive : ""}`}
              onClick={toggleLinkToDevice}
              title="Automatically switch to this EQ profile whenever this output device is active"
            >
              <Link2 size={13} />
              {isLinkedToDevice ? "Linked" : "Link"}
            </button>
          </div>
        </div>

        {/* Band Chips with mini gain indicators + subtle interaction hint */}
        <div className={styles.footerMeta}>
          <div className={styles.bandChips}>
            {activeProfile.bands.map((band, i) => {
              const norm = Math.max(-1, Math.min(1, band.gain / 12));
              const meterStyle =
                norm >= 0
                  ? { bottom: "50%", height: `${Math.max(12, norm * 50)}%` }
                  : { top: "50%", height: `${Math.max(12, -norm * 50)}%` };
              return (
                <button
                  key={i}
                  type="button"
                  className={`${styles.bandChip} ${
                    i === selectedBand ? styles.bandChipSelected : ""
                  } ${!band.enabled ? styles.bandChipMuted : ""}`}
                  onClick={() => setSelectedBand(i)}
                >
                  <span className={styles.bandMeter}>
                    {Math.abs(band.gain) >= 0.05 ? (
                      <span
                        className={styles.bandMeterFill}
                        style={meterStyle}
                      />
                    ) : null}
                  </span>
                  <span>{formatFreqLabel(band.freq)}</span>
                  <span>
                    {band.gain > 0 ? "+" : ""}
                    {band.gain.toFixed(1)}
                  </span>
                </button>
              );
            })}
            {activeProfile.bands.length < 24 ? (
              <button
                type="button"
                className={styles.bandChip}
                onClick={addBand}
                title="Add parametric band (or double-click on the graph)"
              >
                <Plus size={11} />
                Add
              </button>
            ) : null}
          </div>

          <span className={styles.hintText}>
            Drag · Scroll node for Q · Double-click graph to add
          </span>
        </div>
      </div>
    </Modal>
  );
}
