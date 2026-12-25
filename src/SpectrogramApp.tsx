import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Maximize2,
  Minimize2,
  RotateCcw,
  Square,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type WheelEvent as ReactWheelEvent,
} from "react";

import { api } from "./lib/ipc";
import type {
  SpectrogramData,
  SpectrogramScale,
  SpectrogramTrackPayload,
} from "./lib/types";
import styles from "./styles/spectrogram.module.css";

interface ViewRect {
  /** Normalized horizontal range [0, 1] across duration. */
  x0: number;
  x1: number;
  /** Normalized vertical range [0, 1] where 0 = top (maxFreq), 1 = bottom (minFreq). */
  y0: number;
  y1: number;
}

interface HoverReadout {
  timeSec: number;
  freqHz: number;
  db: number;
  px: number;
  py: number;
}

const FULL_VIEW: ViewRect = { x0: 0, x1: 1, y0: 0, y1: 1 };
const MIN_SPAN = 1 / 24;
const MARGIN = { left: 68, right: 60, top: 24, bottom: 38 };
const FFT_SIZES = [1024, 2048, 4096, 8192, 16384] as const;

const LOG_FREQ_TICKS = [
  20, 30, 40, 50, 60, 80, 100, 150, 200, 300, 400, 500, 700, 1000, 1500, 2000,
  3000, 4000, 5000, 7000, 10000, 15000, 20000, 30000, 40000, 48000, 80000,
  96000,
];

const LINEAR_FREQ_STEPS = [
  50, 100, 200, 250, 500, 1000, 2000, 2500, 4000, 5000, 10000, 20000,
];

const TIME_STEPS = [
  0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 20, 30, 45, 60, 120, 300,
];

/** Color stops matching the high-contrast inferno/showspectrumpic palette. */
const COLOR_STOPS: Array<[number, number, number, number]> = [
  [0.0, 0, 0, 0],
  [0.1, 8, 2, 32],
  [0.24, 48, 6, 102],
  [0.38, 112, 12, 132],
  [0.5, 172, 18, 104],
  [0.62, 216, 20, 32],
  [0.75, 242, 108, 0],
  [0.88, 250, 224, 48],
  [1.0, 255, 255, 255],
];

const COLOR_LUT: Uint8ClampedArray = (() => {
  const lut = new Uint8ClampedArray(256 * 4);
  for (let i = 0; i < 256; i++) {
    const t = i / 255;
    let left = COLOR_STOPS[0];
    let right = COLOR_STOPS[COLOR_STOPS.length - 1];
    for (let s = 0; s < COLOR_STOPS.length - 1; s++) {
      if (t >= COLOR_STOPS[s][0] && t <= COLOR_STOPS[s + 1][0]) {
        left = COLOR_STOPS[s];
        right = COLOR_STOPS[s + 1];
        break;
      }
    }
    const span = right[0] - left[0] || 1;
    const f = (t - left[0]) / span;
    lut[i * 4] = Math.round(left[1] + (right[1] - left[1]) * f);
    lut[i * 4 + 1] = Math.round(left[2] + (right[2] - left[2]) * f);
    lut[i * 4 + 2] = Math.round(left[3] + (right[3] - left[3]) * f);
    lut[i * 4 + 3] = 255;
  }
  return lut;
})();

function decodeBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

function parseInitialTrack(): SpectrogramTrackPayload | null {
  const hash = window.location.hash;
  const qIndex = hash.indexOf("?");
  if (qIndex === -1) return null;
  const params = new URLSearchParams(hash.slice(qIndex + 1));
  const songId = params.get("songId");
  if (!songId) return null;
  const rawDuration = params.get("duration");
  const duration = rawDuration ? Number(rawDuration) : null;
  return {
    songId,
    title: params.get("title"),
    artist: params.get("artist"),
    duration: duration && Number.isFinite(duration) ? duration : null,
  };
}

function formatFreqLabel(hz: number): string {
  if (hz >= 1000) {
    const khz = hz / 1000;
    return Number.isInteger(khz) ? `${khz} kHz` : `${khz.toFixed(1)} kHz`;
  }
  return `${Math.round(hz)}`;
}

function formatSampleRatePill(hz: number): string {
  const khz = hz / 1000;
  return `${Number.isInteger(khz) ? khz : khz.toFixed(1)} kHz`;
}

function formatTimeLabel(sec: number, span: number): string {
  if (sec <= 0.0001) return "0";
  if (span < 2) return `${sec.toFixed(2)}s`;
  if (span < 30) return `${sec.toFixed(1)}s`;
  return `${sec.toFixed(2)}s`;
}

function formatChannelLabel(channels: number): string {
  if (channels === 1) return "Mono";
  if (channels === 2) return "Stereo";
  return `${channels} ch`;
}

function normYToFreq(
  normY: number,
  minFreq: number,
  maxFreq: number,
  scale: SpectrogramScale,
): number {
  if (scale === "linear") {
    return maxFreq - normY * (maxFreq - minFreq);
  }
  const safeMin = Math.max(1, minFreq);
  const logMin = Math.log(safeMin);
  const logMax = Math.log(maxFreq);
  return Math.exp(logMax - normY * (logMax - logMin));
}

function freqToNormY(
  freq: number,
  minFreq: number,
  maxFreq: number,
  scale: SpectrogramScale,
): number {
  if (scale === "linear") {
    return (maxFreq - freq) / Math.max(1, maxFreq - minFreq);
  }
  const safeMin = Math.max(1, minFreq);
  const logMin = Math.log(safeMin);
  const logMax = Math.log(maxFreq);
  return (logMax - Math.log(Math.max(safeMin, freq))) / (logMax - logMin);
}

function clampView(x0: number, x1: number, y0: number, y1: number): ViewRect {
  const sx = Math.max(MIN_SPAN, Math.min(1, x1 - x0));
  const sy = Math.max(MIN_SPAN, Math.min(1, y1 - y0));
  const nx0 = Math.max(0, Math.min(1 - sx, x0));
  const ny0 = Math.max(0, Math.min(1 - sy, y0));
  return { x0: nx0, x1: nx0 + sx, y0: ny0, y1: ny0 + sy };
}

function buildOffscreen(
  spec: SpectrogramData,
  raw: Uint8Array,
): HTMLCanvasElement {
  const off = document.createElement("canvas");
  off.width = spec.width;
  off.height = spec.height;
  const ctx = off.getContext("2d");
  if (!ctx) return off;
  const img = ctx.createImageData(spec.width, spec.height);
  const dst = img.data;
  for (let i = 0; i < raw.length; i++) {
    const lutIdx = raw[i] * 4;
    const dstIdx = i * 4;
    dst[dstIdx] = COLOR_LUT[lutIdx];
    dst[dstIdx + 1] = COLOR_LUT[lutIdx + 1];
    dst[dstIdx + 2] = COLOR_LUT[lutIdx + 2];
    dst[dstIdx + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
  return off;
}

export function SpectrogramApp() {
  const [track, setTrack] = useState<SpectrogramTrackPayload | null>(() =>
    parseInitialTrack(),
  );
  const [scale, setScale] = useState<SpectrogramScale>("log");
  const [fftSize, setFftSize] = useState<number>(4096);
  const [spec, setSpec] = useState<SpectrogramData | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [view, setView] = useState<ViewRect>(FULL_VIEW);
  const [hover, setHover] = useState<HoverReadout | null>(null);
  const [smooth, setSmooth] = useState(true);
  const [panning, setPanning] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const offscreenRef = useRef<HTMLCanvasElement | null>(null);
  const rawRef = useRef<Uint8Array | null>(null);
  const dragRef = useRef<{
    x: number;
    y: number;
    startView: ViewRect;
    plotW: number;
    plotH: number;
  } | null>(null);

  const closeWindow = useCallback(() => {
    void api.closeSpectrogram().catch(() => {
      try {
        void getCurrentWindow().close();
      } catch {
        /* ignore */
      }
    });
  }, []);

  const toggleMaximize = useCallback(() => {
    try {
      void getCurrentWindow().toggleMaximize();
    } catch {
      /* ignore outside Tauri */
    }
  }, []);

  // Track window maximize state so corners flatten when maximized.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    try {
      const win = getCurrentWindow();
      const sync = () => {
        void win.isMaximized().then((max) => {
          if (disposed) return;
          setMaximized(max);
          document.documentElement.dataset.maximized = max ? "1" : "0";
        });
      };
      sync();
      void win.onResized(sync).then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
    } catch {
      /* ignore outside Tauri */
    }
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Listen for track changes when the popout is already open.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    listen<SpectrogramTrackPayload>("hush://spectrogram-track", (event) => {
      if (!disposed) {
        setTrack(event.payload);
        setView(FULL_VIEW);
      }
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        /* ignore outside Tauri */
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Fetch spectrogram for the current track, FFT size, & Y scale (scale
  // switches and previously computed FFT sizes hit the Rust in-memory cache).
  useEffect(() => {
    if (!track?.songId) return;
    let cancelled = false;
    const isScaleOnlySwitch =
      spec !== null && spec.fftSize === fftSize && spec.scale !== scale;
    if (!isScaleOnlySwitch) {
      setLoading(true);
      setSpec(null);
      offscreenRef.current = null;
      rawRef.current = null;
    }
    setError(null);
    setHover(null);

    void api
      .getSpectrogram(track.songId, track.duration ?? null, scale, fftSize)
      .then((data) => {
        if (cancelled) return;
        const raw = decodeBase64(data.dataBase64);
        rawRef.current = raw;
        offscreenRef.current = buildOffscreen(data, raw);
        setSpec(data);
        if (isScaleOnlySwitch) {
          // Reset vertical zoom when switching scales so frequencies stay intuitive.
          setView((prev) => ({ x0: prev.x0, x1: prev.x1, y0: 0, y1: 1 }));
        }
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setError(
          err instanceof Error
            ? err.message
            : typeof err === "string"
              ? err
              : "Failed to render spectrogram.",
        );
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [track?.songId, track?.duration, scale, fftSize, reloadNonce]);

  const zoomBy = useCallback(
    (factor: number, anchorX = 0.5, anchorY = 0.5) => {
      setView((prev) => {
        const spanX = prev.x1 - prev.x0;
        const spanY = prev.y1 - prev.y0;
        const newSpanX = Math.max(MIN_SPAN, Math.min(1, spanX * factor));
        const newSpanY = Math.max(MIN_SPAN, Math.min(1, spanY * factor));
        const fx = prev.x0 + anchorX * spanX;
        const fy = prev.y0 + anchorY * spanY;
        return clampView(
          fx - anchorX * newSpanX,
          fx + (1 - anchorX) * newSpanX,
          fy - anchorY * newSpanY,
          fy + (1 - anchorY) * newSpanY,
        );
      });
    },
    [],
  );

  const resetView = useCallback(() => setView(FULL_VIEW), []);

  // Keyboard shortcuts.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        closeWindow();
      } else if (e.key === "+" || e.key === "=") {
        e.preventDefault();
        zoomBy(0.7);
      } else if (e.key === "-" || e.key === "_") {
        e.preventDefault();
        zoomBy(1 / 0.7);
      } else if (e.key === "0") {
        e.preventDefault();
        resetView();
      } else if (e.key.toLowerCase() === "l") {
        setScale((prev) => (prev === "log" ? "linear" : "log"));
      } else if (e.key.toLowerCase() === "s") {
        setSmooth((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [closeWindow, zoomBy, resetView]);

  // Draw spectrogram + axes + colorbar + crosshair.
  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    const container = containerRef.current;
    const offscreen = offscreenRef.current;
    if (!canvas || !container || !spec || !offscreen) return;

    const width = container.clientWidth;
    const height = container.clientHeight;
    if (width <= 0 || height <= 0) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const targetW = Math.round(width * dpr);
    const targetH = Math.round(height * dpr);
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, width, height);

    const plotX = MARGIN.left;
    const plotY = MARGIN.top;
    const plotW = Math.max(40, width - MARGIN.left - MARGIN.right);
    const plotH = Math.max(40, height - MARGIN.top - MARGIN.bottom);

    // Subtle dark backing directly behind the plot.
    ctx.fillStyle = "#08080a";
    ctx.fillRect(plotX, plotY, plotW, plotH);

    // Draw zoomed slice of spectrogram.
    const sx = view.x0 * spec.width;
    const sy = view.y0 * spec.height;
    const sw = Math.max(1, (view.x1 - view.x0) * spec.width);
    const sh = Math.max(1, (view.y1 - view.y0) * spec.height);

    ctx.imageSmoothingEnabled = smooth;
    if (smooth) {
      ctx.imageSmoothingQuality = "high";
    }
    ctx.drawImage(offscreen, sx, sy, sw, sh, plotX, plotY, plotW, plotH);

    // Plot border matching Hush's glass border language.
    ctx.strokeStyle = "rgba(255, 255, 255, 0.16)";
    ctx.lineWidth = 1;
    ctx.strokeRect(plotX - 0.5, plotY - 0.5, plotW + 1, plotH + 1);

    const uiFont =
      '600 10.5px "Montserrat Variable", "Montserrat", system-ui, sans-serif';
    ctx.font = uiFont;

    // --- X axis (Time) top & bottom ---
    const tStart = view.x0 * spec.duration;
    const tEnd = view.x1 * spec.duration;
    const tSpan = Math.max(0.001, tEnd - tStart);
    const targetTicks = Math.max(4, Math.min(14, Math.floor(plotW / 82)));
    const rawStep = tSpan / targetTicks;
    const step =
      TIME_STEPS.find((s) => s >= rawStep) ?? Math.ceil(rawStep / 60) * 60;

    ctx.textAlign = "center";
    ctx.strokeStyle = "rgba(255, 255, 255, 0.22)";
    const firstTick = Math.ceil(tStart / step) * step;
    for (let t = firstTick; t <= tEnd + 1e-6; t += step) {
      const frac = (t - tStart) / tSpan;
      if (frac < 0 || frac > 1) continue;
      const x = plotX + frac * plotW;
      const label = formatTimeLabel(t, tSpan);

      ctx.beginPath();
      ctx.moveTo(x, plotY - 4);
      ctx.lineTo(x, plotY);
      ctx.stroke();
      ctx.textBaseline = "bottom";
      ctx.fillStyle = "rgba(184, 184, 180, 0.85)";
      ctx.fillText(label, x, plotY - 6);

      ctx.beginPath();
      ctx.moveTo(x, plotY + plotH);
      ctx.lineTo(x, plotY + plotH + 4);
      ctx.stroke();
      ctx.textBaseline = "top";
      ctx.fillStyle = "rgba(184, 184, 180, 0.85)";
      ctx.fillText(label, x, plotY + plotH + 6);
    }

    ctx.fillStyle = "rgba(133, 133, 129, 0.85)";
    ctx.textBaseline = "top";
    ctx.fillText("TIME", plotX + plotW / 2, plotY + plotH + 22);

    // --- Y axis (Logarithmic or Linear Frequency) ---
    const visMaxFreq = normYToFreq(
      view.y0,
      spec.minFreq,
      spec.maxFreq,
      spec.scale,
    );
    const visMinFreq = normYToFreq(
      view.y1,
      spec.minFreq,
      spec.maxFreq,
      spec.scale,
    );

    let tickFreqs: number[];
    if (spec.scale === "log") {
      tickFreqs = LOG_FREQ_TICKS.filter(
        (f) => f >= visMinFreq * 0.99 && f <= visMaxFreq * 1.01,
      );
    } else {
      const fSpan = Math.max(10, visMaxFreq - visMinFreq);
      const targetFTicks = Math.max(4, Math.min(12, Math.floor(plotH / 38)));
      const rawFStep = fSpan / targetFTicks;
      const fStep =
        LINEAR_FREQ_STEPS.find((s) => s >= rawFStep) ??
        Math.ceil(rawFStep / 5000) * 5000;
      tickFreqs = [];
      const firstF = Math.ceil(visMinFreq / fStep) * fStep;
      for (let f = firstF; f <= visMaxFreq + 1; f += fStep) {
        tickFreqs.push(f);
      }
    }

    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    let lastLabelY = -Infinity;
    for (let i = tickFreqs.length - 1; i >= 0; i--) {
      const freq = tickFreqs[i];
      const normY = freqToNormY(freq, spec.minFreq, spec.maxFreq, spec.scale);
      const frac = (normY - view.y0) / (view.y1 - view.y0);
      if (frac < 0 || frac > 1) continue;
      const y = plotY + frac * plotH;
      if (y - lastLabelY < 22) continue;
      lastLabelY = y;

      ctx.strokeStyle = "rgba(255, 255, 255, 0.24)";
      ctx.beginPath();
      ctx.moveTo(plotX - 5, y);
      ctx.lineTo(plotX, y);
      ctx.stroke();

      ctx.fillStyle = "rgba(184, 184, 180, 0.88)";
      ctx.fillText(formatFreqLabel(freq), plotX - 9, y);
    }

    // Rotated Y axis title.
    ctx.save();
    ctx.translate(13, plotY + plotH / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillStyle = "rgba(133, 133, 129, 0.85)";
    ctx.fillText(
      spec.scale === "log" ? "FREQUENCY (LOG)" : "FREQUENCY (LINEAR)",
      0,
      0,
    );
    ctx.restore();

    // --- Right dBFS color bar ---
    const barX = plotX + plotW + 14;
    const barW = 10;
    const grad = ctx.createLinearGradient(0, plotY, 0, plotY + plotH);
    for (const [stop, r, g, b] of COLOR_STOPS) {
      grad.addColorStop(1 - stop, `rgb(${r},${g},${b})`);
    }
    ctx.fillStyle = grad;
    ctx.fillRect(barX, plotY, barW, plotH);
    ctx.strokeStyle = "rgba(255, 255, 255, 0.2)";
    ctx.strokeRect(barX - 0.5, plotY - 0.5, barW + 1, plotH + 1);

    const dbSpan = spec.maxDb - spec.minDb;
    const dbStep = plotH >= 480 ? 5 : plotH >= 280 ? 10 : 20;
    ctx.textAlign = "left";
    ctx.textBaseline = "middle";
    ctx.fillStyle = "rgba(184, 184, 180, 0.85)";
    for (let db = spec.maxDb; db >= spec.minDb - 0.01; db -= dbStep) {
      const frac = (spec.maxDb - db) / dbSpan;
      const y = plotY + frac * plotH;
      ctx.fillText(String(Math.round(db)), barX + barW + 6, y);
    }
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillStyle = "rgba(133, 133, 129, 0.85)";
    ctx.fillText("dBFS", barX + barW / 2, plotY + plotH + 8);

    // --- Hover crosshair ---
    if (hover) {
      const cx = plotX + hover.px;
      const cy = plotY + hover.py;
      if (
        cx >= plotX &&
        cx <= plotX + plotW &&
        cy >= plotY &&
        cy <= plotY + plotH
      ) {
        ctx.save();
        ctx.strokeStyle = "rgba(236, 236, 232, 0.38)";
        ctx.setLineDash([4, 4]);
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(cx, plotY);
        ctx.lineTo(cx, plotY + plotH);
        ctx.moveTo(plotX, cy);
        ctx.lineTo(plotX + plotW, cy);
        ctx.stroke();
        ctx.restore();
      }
    }

    ctx.restore();
  }, [spec, view, hover, smooth]);

  useEffect(() => {
    draw();
  }, [draw]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const ro = new ResizeObserver(() => draw());
    ro.observe(container);
    return () => ro.disconnect();
  }, [draw]);

  const handleWheel = (e: ReactWheelEvent<HTMLCanvasElement>) => {
    if (!spec || !containerRef.current) return;
    e.preventDefault();
    const rect = containerRef.current.getBoundingClientRect();
    const plotW = Math.max(40, rect.width - MARGIN.left - MARGIN.right);
    const plotH = Math.max(40, rect.height - MARGIN.top - MARGIN.bottom);
    const mx = e.clientX - rect.left - MARGIN.left;
    const my = e.clientY - rect.top - MARGIN.top;
    const anchorX = Math.max(0, Math.min(1, mx / plotW));
    const anchorY = Math.max(0, Math.min(1, my / plotH));
    const factor = e.deltaY < 0 ? 0.8 : 1 / 0.8;
    zoomBy(factor, anchorX, anchorY);
  };

  const handleMouseDown = (e: ReactMouseEvent<HTMLCanvasElement>) => {
    if (!spec || !containerRef.current || e.button !== 0) return;
    const isZoomed = view.x1 - view.x0 < 0.999 || view.y1 - view.y0 < 0.999;
    if (!isZoomed) return;
    const rect = containerRef.current.getBoundingClientRect();
    dragRef.current = {
      x: e.clientX,
      y: e.clientY,
      startView: view,
      plotW: Math.max(40, rect.width - MARGIN.left - MARGIN.right),
      plotH: Math.max(40, rect.height - MARGIN.top - MARGIN.bottom),
    };
    setPanning(true);
  };

  const handleMouseMove = (e: ReactMouseEvent<HTMLCanvasElement>) => {
    if (!spec || !containerRef.current) return;
    const rect = containerRef.current.getBoundingClientRect();
    const plotW = Math.max(40, rect.width - MARGIN.left - MARGIN.right);
    const plotH = Math.max(40, rect.height - MARGIN.top - MARGIN.bottom);
    const px = e.clientX - rect.left - MARGIN.left;
    const py = e.clientY - rect.top - MARGIN.top;

    if (dragRef.current) {
      const dx = e.clientX - dragRef.current.x;
      const dy = e.clientY - dragRef.current.y;
      const sv = dragRef.current.startView;
      const shiftX = -(dx / dragRef.current.plotW) * (sv.x1 - sv.x0);
      const shiftY = -(dy / dragRef.current.plotH) * (sv.y1 - sv.y0);
      setView(
        clampView(
          sv.x0 + shiftX,
          sv.x1 + shiftX,
          sv.y0 + shiftY,
          sv.y1 + shiftY,
        ),
      );
      return;
    }

    if (px < 0 || px > plotW || py < 0 || py > plotH) {
      if (hover) setHover(null);
      return;
    }

    const normX = view.x0 + (px / plotW) * (view.x1 - view.x0);
    const normY = view.y0 + (py / plotH) * (view.y1 - view.y0);
    const timeSec = normX * spec.duration;
    const freqHz = normYToFreq(normY, spec.minFreq, spec.maxFreq, spec.scale);

    let db = spec.minDb;
    const raw = rawRef.current;
    if (raw) {
      const ix = Math.max(
        0,
        Math.min(spec.width - 1, Math.floor(normX * spec.width)),
      );
      const iy = Math.max(
        0,
        Math.min(spec.height - 1, Math.floor(normY * spec.height)),
      );
      const val = raw[iy * spec.width + ix];
      db = spec.minDb + (val / 255) * (spec.maxDb - spec.minDb);
    }

    setHover({ timeSec, freqHz, db, px, py });
  };

  const endPan = () => {
    if (dragRef.current) {
      dragRef.current = null;
      setPanning(false);
    }
  };

  const zoomFactorX = 1 / (view.x1 - view.x0);
  const isZoomed = zoomFactorX > 1.01 || view.y1 - view.y0 < 0.99;

  return (
    <div className={styles.shell}>
      <header className={styles.header} data-tauri-drag-region>
        <div className={styles.trackMeta}>
          <span className={styles.eyebrow}>Spectrogram</span>
          <div className={styles.titleRow}>
            <span className={styles.trackTitle}>
              {track?.title || "Untitled Track"}
            </span>
            {track?.artist ? (
              <span className={styles.trackArtist}>{track.artist}</span>
            ) : null}
          </div>
        </div>

        {hover && spec ? (
          <div className={styles.readout}>
            <span>{hover.timeSec.toFixed(2)}s</span>
            <span className={styles.readoutSep}>·</span>
            <span>
              {hover.freqHz >= 1000
                ? `${(hover.freqHz / 1000).toFixed(2)} kHz`
                : `${Math.round(hover.freqHz)} Hz`}
            </span>
            <span className={styles.readoutSep}>·</span>
            <span>{hover.db.toFixed(1)} dBFS</span>
          </div>
        ) : null}

        <div className={styles.headerControls}>
          <select
            className={styles.fftSelect}
            value={fftSize}
            onChange={(e) => setFftSize(Number(e.target.value))}
            aria-label="FFT size"
            title="FFT window size (larger = sharper frequency resolution, smaller = sharper time resolution)"
          >
            {FFT_SIZES.map((size) => (
              <option key={size} value={size}>
                FFT {size}
              </option>
            ))}
          </select>

          <div
            className={styles.segmented}
            role="group"
            aria-label="Frequency scale"
          >
            <button
              type="button"
              className={`${styles.segmentBtn} ${scale === "log" ? styles.segmentBtnActive : ""}`}
              onClick={() => setScale("log")}
              aria-pressed={scale === "log"}
              title="Logarithmic frequency scale (L)"
            >
              Log
            </button>
            <button
              type="button"
              className={`${styles.segmentBtn} ${scale === "linear" ? styles.segmentBtnActive : ""}`}
              onClick={() => setScale("linear")}
              aria-pressed={scale === "linear"}
              title="Linear frequency scale (L)"
            >
              Linear
            </button>
          </div>

          <span className={styles.controlDivider} />

          <button
            type="button"
            className={styles.chromeBtn}
            onClick={toggleMaximize}
            title={maximized ? "Restore" : "Maximize"}
            aria-label={maximized ? "Restore window" : "Maximize window"}
          >
            {maximized ? <Minimize2 size={13} /> : <Square size={12} />}
          </button>
          <button
            type="button"
            className={styles.chromeBtn}
            onClick={closeWindow}
            title="Close spectrogram (Esc)"
            aria-label="Close spectrogram"
          >
            <X size={15} />
          </button>
        </div>
      </header>

      <div ref={containerRef} className={styles.viewport}>
        <canvas
          ref={canvasRef}
          className={`${styles.canvas} ${panning ? styles.canvasPanning : ""}`}
          style={{ imageRendering: smooth ? "auto" : "pixelated" }}
          onWheel={handleWheel}
          onMouseDown={handleMouseDown}
          onMouseMove={handleMouseMove}
          onMouseUp={endPan}
          onMouseLeave={() => {
            endPan();
            setHover(null);
          }}
          onDoubleClick={resetView}
        />

        {loading ? (
          <div className={styles.overlay}>
            <div className={styles.spinner} />
            <span className={styles.statusText}>Rendering spectrogram…</span>
          </div>
        ) : error ? (
          <div className={styles.overlay}>
            <span className={styles.errorText}>{error}</span>
            <button
              type="button"
              className={styles.retryBtn}
              onClick={() => setReloadNonce((n) => n + 1)}
            >
              Retry
            </button>
          </div>
        ) : !track?.songId ? (
          <div className={styles.overlay}>
            <span className={styles.statusText}>No track selected.</span>
          </div>
        ) : null}
      </div>

      <footer className={styles.footer}>
        <div className={styles.zoomGroup}>
          <div className={styles.zoomControls}>
            <button
              type="button"
              className={styles.zoomBtn}
              onClick={() => zoomBy(0.7)}
              disabled={!spec}
              title="Zoom in (+)"
              aria-label="Zoom in"
            >
              <ZoomIn size={14} />
            </button>
            <button
              type="button"
              className={styles.zoomBtn}
              onClick={() => zoomBy(1 / 0.7)}
              disabled={!spec || !isZoomed}
              title="Zoom out (-)"
              aria-label="Zoom out"
            >
              <ZoomOut size={14} />
            </button>
            <button
              type="button"
              className={styles.zoomBtn}
              onClick={resetView}
              disabled={!spec || !isZoomed}
              title="Reset zoom (0)"
              aria-label="Reset zoom"
            >
              <RotateCcw size={13} />
            </button>
            <button
              type="button"
              className={styles.zoomBtn}
              onClick={resetView}
              disabled={!spec || !isZoomed}
              title="Fit to window"
              aria-label="Fit to window"
            >
              <Maximize2 size={13} />
            </button>
          </div>
          <button
            type="button"
            className={`${styles.togglePill} ${smooth ? styles.togglePillActive : ""}`}
            onClick={() => setSmooth((prev) => !prev)}
            aria-pressed={smooth}
            title="Toggle image interpolation when zoomed (S)"
          >
            {smooth ? "Smooth" : "Nearest"}
          </button>
          {isZoomed ? (
            <span className={styles.zoomBadge}>{zoomFactorX.toFixed(1)}×</span>
          ) : (
            <span className={styles.hint}>Scroll to zoom · Drag to pan</span>
          )}
        </div>

        {spec ? (
          <div className={styles.pills}>
            <span className={styles.pill}>{spec.fftSize} FFT</span>
            <span className={styles.pill}>
              {spec.scale === "log" ? "Logarithmic" : "Linear"}
            </span>
            <span className={styles.pill}>
              {formatSampleRatePill(spec.sampleRate)}
            </span>
            <span className={styles.pill}>
              {formatChannelLabel(spec.channels)}
            </span>
          </div>
        ) : null}
      </footer>
    </div>
  );
}
