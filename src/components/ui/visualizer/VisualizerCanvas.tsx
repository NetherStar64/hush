import { useEffect, useRef } from "react";

import {
  DEFAULT_PALETTE,
  clonePalette,
  extractPaletteFromImage,
  sanitizePalette,
  type Palette,
} from "../../../lib/ambientPalette";
import { AudioFeatureTracker } from "../../../lib/audioFeatures";
import {
  isEcoMode,
  isWindowVisible,
  subscribeWindowVisible,
  useEcoMode,
  useSpectrumDemand,
  useWindowVisible,
} from "../../../lib/power";
import { getSpectrumBands } from "../../../lib/spectrum";
import { getActiveSinger } from "../../../lib/visualizerSignals";
import { useSettings } from "../../../store/settings";
import styles from "../../../styles/fullscreen.module.css";
import type { VisualizerPresetId, VisualizerTuning } from "./presets";
import { DEFAULT_VISUALIZER_TUNING } from "./presets";
import { FRAGMENT_SHADERS, VERTEX_SHADER_SOURCE } from "./shaders";

interface VisualizerCanvasProps {
  src?: string | null;
  playing: boolean;
  active: boolean;
  preset: VisualizerPresetId;
  tuning?: VisualizerTuning;
  /** Optional element receiving `--vis-kick` and `--vis-mids` CSS variables. */
  reactiveHostRef?: React.RefObject<HTMLElement | null>;
  /** Optional scoped elements receiving `--vis-kick` and `--vis-mids` CSS variables. */
  reactiveHostRefs?: readonly React.RefObject<HTMLElement | null>[];
  /** Called if WebGL2 cannot initialize or loses its context permanently. */
  onFallback?: (failed: boolean) => void;
}

interface CompiledProgram {
  program: WebGLProgram;
  uResolution: WebGLUniformLocation | null;
  uTime: WebGLUniformLocation | null;
  uRawTime: WebGLUniformLocation | null;
  uC0: WebGLUniformLocation | null;
  uC1: WebGLUniformLocation | null;
  uC2: WebGLUniformLocation | null;
  uC3: WebGLUniformLocation | null;
  uAudio0: WebGLUniformLocation | null;
  uAudio1: WebGLUniformLocation | null;
  uParams: WebGLUniformLocation | null;
  uSinger: WebGLUniformLocation | null;
  uTuning: WebGLUniformLocation | null;
  uSpectrumTex: WebGLUniformLocation | null;
}

const SPECTRUM_TEX_WIDTH = 64;

function balanceLinearColor(
  r: number,
  g: number,
  b: number,
  out: Float32Array,
  offset: number,
): void {
  const lr = Math.pow(Math.max(r, 0), 2.2);
  const lg = Math.pow(Math.max(g, 0), 2.2);
  const lb = Math.pow(Math.max(b, 0), 2.2);
  const lum = lr * 0.2126 + lg * 0.7152 + lb * 0.0722;
  const scale =
    lum > 0.24 ? (0.24 + (lum - 0.24) * 0.32) / Math.max(lum, 1e-4) : 1.0;
  out[offset] = lr * scale;
  out[offset + 1] = lg * scale;
  out[offset + 2] = lb * scale;
}

function sampleSpectrumCubic(spec: Float32Array, t: number): number {
  const clampedT = t < 0 ? 0 : t > 1 ? 1 : t;
  const x = clampedT * 31;
  const i1 = Math.floor(x);
  const f = x - i1;
  const i0 = i1 > 0 ? i1 - 1 : 0;
  const i2 = i1 < 31 ? i1 + 1 : 31;
  const i3 = i1 < 30 ? i1 + 2 : 31;

  const v0 = spec[i0] ?? 0;
  const v1 = spec[i1] ?? 0;
  const v2 = spec[i2] ?? 0;
  const v3 = spec[i3] ?? 0;

  const f2 = f * f;
  const f3 = f2 * f;
  const res =
    0.5 *
    (2 * v1 +
      (-v0 + v2) * f +
      (2 * v0 - 5 * v1 + 4 * v2 - v3) * f2 +
      (-v0 + 3 * v1 - 3 * v2 + v3) * f3);
  return res < 0 ? 0 : res > 1 ? 1 : res;
}

function fillSpectrumTextureData(spec: Float32Array, out: Uint8Array): void {
  const invMax = 1 / (SPECTRUM_TEX_WIDTH - 1);
  for (let i = 0; i < SPECTRUM_TEX_WIDTH; i += 1) {
    const t = i * invMax;
    const raw = sampleSpectrumCubic(spec, t);
    const smooth =
      sampleSpectrumCubic(spec, t - 0.06) * 0.15 +
      sampleSpectrumCubic(spec, t - 0.03) * 0.22 +
      raw * 0.26 +
      sampleSpectrumCubic(spec, t + 0.03) * 0.22 +
      sampleSpectrumCubic(spec, t + 0.06) * 0.15;
    out[i * 2] = Math.round(raw * 255);
    out[i * 2 + 1] = Math.round(smooth * 255);
  }
}

function createSpectrumTexture(
  gl: WebGL2RenderingContext,
  initialData: Uint8Array,
): WebGLTexture | null {
  const tex = gl.createTexture();
  if (!tex) return null;
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(
    gl.TEXTURE_2D,
    0,
    gl.RG8,
    SPECTRUM_TEX_WIDTH,
    1,
    0,
    gl.RG,
    gl.UNSIGNED_BYTE,
    initialData,
  );
  return tex;
}

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader | null {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    console.warn("[hush] visualizer shader compile error:", gl.getShaderInfoLog(shader));
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

function buildProgram(
  gl: WebGL2RenderingContext,
  vertShader: WebGLShader,
  fragSource: string,
): CompiledProgram | null {
  const fragShader = compileShader(gl, gl.FRAGMENT_SHADER, fragSource);
  if (!fragShader) return null;

  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(fragShader);
    return null;
  }

  gl.attachShader(program, vertShader);
  gl.attachShader(program, fragShader);
  gl.linkProgram(program);
  gl.deleteShader(fragShader);

  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.warn("[hush] visualizer program link error:", gl.getProgramInfoLog(program));
    gl.deleteProgram(program);
    return null;
  }

  return {
    program,
    uResolution: gl.getUniformLocation(program, "u_resolution"),
    uTime: gl.getUniformLocation(program, "u_time"),
    uRawTime: gl.getUniformLocation(program, "u_rawTime"),
    uC0: gl.getUniformLocation(program, "u_c0"),
    uC1: gl.getUniformLocation(program, "u_c1"),
    uC2: gl.getUniformLocation(program, "u_c2"),
    uC3: gl.getUniformLocation(program, "u_c3"),
    uAudio0: gl.getUniformLocation(program, "u_audio0"),
    uAudio1: gl.getUniformLocation(program, "u_audio1"),
    uParams: gl.getUniformLocation(program, "u_params"),
    uSinger: gl.getUniformLocation(program, "u_singer"),
    uTuning: gl.getUniformLocation(program, "u_tuning"),
    uSpectrumTex: gl.getUniformLocation(program, "u_spectrumTex"),
  };
}

export default function VisualizerCanvas({
  src,
  playing,
  active,
  preset,
  tuning = DEFAULT_VISUALIZER_TUNING,
  reactiveHostRef,
  reactiveHostRefs,
  onFallback,
}: VisualizerCanvasProps) {
  const vividness = useSettings(
    (state) => state.settings?.ambientVividness ?? 1.25,
  );
  const speed = useSettings((state) => state.settings?.ambientSpeed ?? 1.5);
  const dither = useSettings((state) => state.settings?.ambientDither ?? true);
  const ditherStrength = useSettings(
    (state) => state.settings?.ambientDitherStrength ?? 0.35,
  );
  const grain = useSettings((state) => state.settings?.ambientGrain ?? 0.15);

  const windowVisible = useWindowVisible();
  const ecoMode = useEcoMode();
  useSpectrumDemand(active && playing && windowVisible);

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wakeRef = useRef<(() => void) | null>(null);
  const targetPaletteRef = useRef<Palette>(clonePalette(DEFAULT_PALETTE));
  const currentPaletteRef = useRef<Palette>(clonePalette(DEFAULT_PALETTE));
  const presetRef = useRef<VisualizerPresetId>(preset);
  const tuningRef = useRef<VisualizerTuning>(tuning);
  const playingRef = useRef<boolean>(playing);
  const reactiveHostsRef = useRef<readonly React.RefObject<HTMLElement | null>[]>([]);
  reactiveHostsRef.current = reactiveHostRefs
    ? reactiveHostRefs
    : reactiveHostRef
      ? [reactiveHostRef]
      : [];
  const paramsRef = useRef({
    vividness: Math.min(2, Math.max(0.5, vividness)),
    speed: Math.min(3, Math.max(0.25, speed)),
    grain: Math.min(1, Math.max(0, grain)),
    dither: dither ? Math.min(1, Math.max(0, ditherStrength)) : 0,
  });

  presetRef.current = preset;
  tuningRef.current = tuning;
  playingRef.current = playing;
  paramsRef.current = {
    vividness: Math.min(2, Math.max(0.5, vividness)),
    speed: Math.min(3, Math.max(0.25, speed)),
    grain: Math.min(1, Math.max(0, grain)),
    dither: dither ? Math.min(1, Math.max(0, ditherStrength)) : 0,
  };

  // Extract album cover palette without triggering canvas re-mounts.
  useEffect(() => {
    if (!src) return;
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => {
      if (!cancelled) {
        targetPaletteRef.current = sanitizePalette(extractPaletteFromImage(img));
        wakeRef.current?.();
      }
    };
    img.src = src;
    return () => {
      cancelled = true;
    };
  }, [src]);

  useEffect(() => {
    wakeRef.current?.();
  }, [playing, preset, tuning, vividness, speed, grain, dither, ditherStrength, ecoMode]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !active) return;

    const gl = canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: false,
      powerPreference: "low-power",
    });

    if (!gl) {
      onFallback?.(true);
      return;
    }

    let vertShader: WebGLShader | null = compileShader(
      gl,
      gl.VERTEX_SHADER,
      VERTEX_SHADER_SOURCE,
    );
    if (!vertShader) {
      onFallback?.(true);
      return;
    }

    let vao: WebGLVertexArrayObject | null = gl.createVertexArray();
    const spectrumTexData = new Uint8Array(SPECTRUM_TEX_WIDTH * 2);
    let spectrumTex: WebGLTexture | null = createSpectrumTexture(
      gl,
      spectrumTexData,
    );
    const linearPalette = new Float32Array(12);
    const programs = new Map<VisualizerPresetId, CompiledProgram>();
    const tracker = new AudioFeatureTracker();

    const getOrCompileProgram = (
      id: VisualizerPresetId,
    ): CompiledProgram | null => {
      const existing = programs.get(id);
      if (existing) return existing;
      if (!vertShader) {
        vertShader = compileShader(gl, gl.VERTEX_SHADER, VERTEX_SHADER_SOURCE);
        if (!vertShader) return null;
      }
      if (!vao) {
        vao = gl.createVertexArray();
      }
      if (!spectrumTex) {
        spectrumTex = createSpectrumTexture(gl, spectrumTexData);
      }
      const compiled = buildProgram(gl, vertShader, FRAGMENT_SHADERS[id]);
      if (!compiled) return null;
      programs.set(id, compiled);
      return compiled;
    };

    // Compile the initial preset immediately so we know if WebGL works cleanly.
    if (!getOrCompileProgram(presetRef.current)) {
      gl.deleteShader(vertShader);
      if (vao) gl.deleteVertexArray(vao);
      if (spectrumTex) gl.deleteTexture(spectrumTex);
      onFallback?.(true);
      return;
    }
    onFallback?.(false);

    let dprCap = Math.min(window.devicePixelRatio || 1, isEcoMode() ? 1.0 : 1.5);
    let slowFrameAvgMs = 16;
    let cssWidth = 1;
    let cssHeight = 1;
    let canvasWidth = 1;
    let canvasHeight = 1;
    let lastEco = isEcoMode();
    let lastDpr = window.devicePixelRatio || 1;

    const applyCanvasSize = (eco: boolean) => {
      const dpr = window.devicePixelRatio || 1;
      lastEco = eco;
      lastDpr = dpr;
      const targetCap = Math.min(dpr, eco ? 1.0 : dprCap);
      const w = Math.max(1, Math.round(cssWidth * targetCap));
      const h = Math.max(1, Math.round(cssHeight * targetCap));
      if (w !== canvasWidth || h !== canvasHeight) {
        canvasWidth = w;
        canvasHeight = h;
        canvas.width = w;
        canvas.height = h;
        gl.viewport(0, 0, w, h);
        return true;
      }
      return false;
    };

    const initialRect = canvas.getBoundingClientRect();
    cssWidth = Math.max(1, initialRect.width);
    cssHeight = Math.max(1, initialRect.height);
    applyCanvasSize(lastEco);

    const resizeObserver = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      cssWidth = Math.max(1, entry.contentRect.width);
      cssHeight = Math.max(1, entry.contentRect.height);
      if (applyCanvasSize(isEcoMode())) {
        wakeRef.current?.();
      }
    });
    resizeObserver.observe(canvas);

    const reducedMotionQuery = window.matchMedia(
      "(prefers-reduced-motion: reduce)",
    );

    let raf = 0;
    let contextLost = false;
    let prevTime = 0;
    let lastDrawAt = 0;
    let idleFramesAfterPause = 0;
    let lastKickCss = "";
    let lastMidsCss = "";
    const lastReactiveHosts: (HTMLElement | null)[] = [];
    let activeProgramId: VisualizerPresetId | null = null;
    let startTime = performance.now();
    let singerPan = 0;
    let singerPulse = 0;
    let lastSingerSwitch = getActiveSinger().switchCount;

    const renderFrame = (now: number) => {
      if (contextLost || !isWindowVisible()) {
        prevTime = 0;
        raf = 0;
        return;
      }

      const eco = isEcoMode();
      if (eco && lastDrawAt > 0 && now - lastDrawAt < 30) {
        raf = window.requestAnimationFrame(renderFrame);
        return;
      }
      lastDrawAt = now;

      const dpr = window.devicePixelRatio || 1;
      if (eco !== lastEco || dpr !== lastDpr) {
        applyCanvasSize(eco);
      }

      const dt = prevTime ? Math.min(0.1, (now - prevTime) / 1000) : 0.016;
      const frameMs = prevTime ? now - prevTime : 16;
      prevTime = now;

      // Gently downscale DPR cap to 1.0 if GPU frame times are consistently slow.
      if (!eco && dprCap > 1.05 && frameMs < 200) {
        slowFrameAvgMs += (frameMs - slowFrameAvgMs) * 0.06;
        if (slowFrameAvgMs > 24) {
          dprCap = 1.0;
          applyCanvasSize(eco);
        }
      }

      const reduced = reducedMotionQuery.matches;
      const { vividness: v, speed: spd, grain: gr, dither: dith } = paramsRef.current;

      // Smoothly morph palette colors toward the active album cover and
      // precompute balanced linear RGB once per frame on the CPU.
      const blend = 1 - Math.exp(-dt * Math.min(3.5, Math.max(1.2, spd * 1.6)));
      const cur = currentPaletteRef.current;
      const tgt = targetPaletteRef.current;
      for (let i = 0; i < 4; i += 1) {
        cur[i][0] += (tgt[i][0] - cur[i][0]) * blend;
        cur[i][1] += (tgt[i][1] - cur[i][1]) * blend;
        cur[i][2] += (tgt[i][2] - cur[i][2]) * blend;
        balanceLinearColor(cur[i][0], cur[i][1], cur[i][2], linearPalette, i * 3);
      }

      const currentTuning = tuningRef.current;
      const features = tracker.update(
        getSpectrumBands(),
        now,
        dt,
        playingRef.current && !reduced,
        spd,
        currentTuning.viscosity,
      );

      // Smoothly track singer switches (primary v1 <-> secondary v2) for
      // directional spotlight & chromatic sweep choreography.
      const singerState = getActiveSinger();
      if (singerState.switchCount !== lastSingerSwitch) {
        lastSingerSwitch = singerState.switchCount;
        if (!reduced) singerPulse = 1.0;
      }
      const targetPan =
        singerState.singer === "primary"
          ? -1
          : singerState.singer === "secondary"
            ? 1
            : 0;
      singerPan += (targetPan - singerPan) * (1 - Math.exp(-dt * 3.4));
      singerPulse *= Math.exp(-dt * 2.2);

      // Expose gentle reactive variables only on scoped reactive containers.
      const hostRefs = reactiveHostsRef.current;
      if (hostRefs.length > 0) {
        const kickCss = reduced ? "0" : features.kick.toFixed(3);
        const midsCss = reduced ? "0" : features.mids.toFixed(3);
        for (let i = 0; i < hostRefs.length; i += 1) {
          const host = hostRefs[i]?.current ?? null;
          if (!host) {
            lastReactiveHosts[i] = null;
            continue;
          }
          const hostChanged = lastReactiveHosts[i] !== host;
          if (hostChanged || kickCss !== lastKickCss) {
            host.style.setProperty("--vis-kick", kickCss);
          }
          if (hostChanged || midsCss !== lastMidsCss) {
            host.style.setProperty("--vis-mids", midsCss);
          }
          lastReactiveHosts[i] = host;
        }
        lastKickCss = kickCss;
        lastMidsCss = midsCss;
      }

      const presetId = presetRef.current;
      const prog = getOrCompileProgram(presetId);
      if (prog) {
        if (activeProgramId !== presetId) {
          gl.useProgram(prog.program);
          if (prog.uSpectrumTex) {
            gl.uniform1i(prog.uSpectrumTex, 0);
          }
          activeProgramId = presetId;
        }
        if (spectrumTex) {
          fillSpectrumTextureData(features.spectrum, spectrumTexData);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, spectrumTex);
          gl.texSubImage2D(
            gl.TEXTURE_2D,
            0,
            0,
            0,
            SPECTRUM_TEX_WIDTH,
            1,
            gl.RG,
            gl.UNSIGNED_BYTE,
            spectrumTexData,
          );
        }
        gl.bindVertexArray(vao);
        gl.uniform2f(prog.uResolution, canvasWidth, canvasHeight);
        gl.uniform1f(prog.uTime, reduced ? 4.2 : features.flowTime);
        gl.uniform1f(prog.uRawTime, (now - startTime) / 1000);
        gl.uniform3f(prog.uC0, linearPalette[0], linearPalette[1], linearPalette[2]);
        gl.uniform3f(prog.uC1, linearPalette[3], linearPalette[4], linearPalette[5]);
        gl.uniform3f(prog.uC2, linearPalette[6], linearPalette[7], linearPalette[8]);
        gl.uniform3f(prog.uC3, linearPalette[9], linearPalette[10], linearPalette[11]);
        gl.uniform4f(
          prog.uAudio0,
          features.kick,
          features.kickImpulse,
          features.bass,
          features.mids,
        );
        gl.uniform4f(
          prog.uAudio1,
          features.presence,
          features.air,
          features.energy,
          features.centroid,
        );
        gl.uniform4f(prog.uParams, v, gr, dith, reduced ? 1.0 : 0.0);
        gl.uniform2f(prog.uSinger, reduced ? 0 : singerPan, reduced ? 0 : singerPulse);
        gl.uniform4f(
          prog.uTuning,
          currentTuning.viscosity,
          currentTuning.reactivity,
          currentTuning.cymatics,
          currentTuning.gloss,
        );
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      }

      if (playingRef.current) {
        idleFramesAfterPause = 0;
        raf = window.requestAnimationFrame(renderFrame);
      } else {
        // Let ripples and palette transitions settle cleanly, then park the GPU loop.
        let paletteDelta = 0;
        for (let i = 0; i < 4; i += 1) {
          paletteDelta +=
            Math.abs(tgt[i][0] - cur[i][0]) +
            Math.abs(tgt[i][1] - cur[i][1]) +
            Math.abs(tgt[i][2] - cur[i][2]);
        }
        const settling =
          paletteDelta > 0.015 ||
          features.energy > 0.008 ||
          singerPulse > 0.015;
        if (settling && idleFramesAfterPause < 90) {
          idleFramesAfterPause += 1;
          raf = window.requestAnimationFrame(renderFrame);
        } else {
          prevTime = 0;
          raf = 0;
        }
      }
    };

    const startLoop = () => {
      if (!raf && !contextLost && isWindowVisible()) {
        idleFramesAfterPause = 0;
        prevTime = 0;
        raf = window.requestAnimationFrame(renderFrame);
      }
    };
    wakeRef.current = startLoop;

    const onVisibility = () => {
      if (!isWindowVisible()) {
        if (raf) {
          window.cancelAnimationFrame(raf);
          raf = 0;
        }
      } else {
        startLoop();
      }
    };

    const onContextLost = (event: Event) => {
      event.preventDefault();
      contextLost = true;
      if (raf) {
        window.cancelAnimationFrame(raf);
        raf = 0;
      }
      onFallback?.(true);
    };

    const onContextRestored = () => {
      contextLost = false;
      programs.clear();
      vertShader = null;
      vao = null;
      spectrumTex = null;
      activeProgramId = null;
      gl.viewport(0, 0, canvasWidth, canvasHeight);
      startTime = performance.now();
      onFallback?.(false);
      startLoop();
    };

    const unsubscribeVisible = subscribeWindowVisible(onVisibility);
    canvas.addEventListener("webglcontextlost", onContextLost);
    canvas.addEventListener("webglcontextrestored", onContextRestored);

    startLoop();

    return () => {
      wakeRef.current = null;
      if (raf) window.cancelAnimationFrame(raf);
      resizeObserver.disconnect();
      unsubscribeVisible();
      canvas.removeEventListener("webglcontextlost", onContextLost);
      canvas.removeEventListener("webglcontextrestored", onContextRestored);
      for (const compiled of programs.values()) {
        gl.deleteProgram(compiled.program);
      }
      programs.clear();
      gl.deleteShader(vertShader);
      if (vao) gl.deleteVertexArray(vao);
      if (spectrumTex) gl.deleteTexture(spectrumTex);
      for (const ref of reactiveHostsRef.current) {
        const host = ref?.current;
        if (host) {
          host.style.removeProperty("--vis-kick");
          host.style.removeProperty("--vis-mids");
        }
      }
    };
  }, [active, onFallback]);

  return (
    <canvas
      ref={canvasRef}
      className={styles.visualizerCanvas}
      aria-hidden="true"
    />
  );
}
