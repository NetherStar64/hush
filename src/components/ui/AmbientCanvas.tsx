import { useEffect, useRef } from "react";

type RGB = [number, number, number];

const DEFAULT_PALETTE: [RGB, RGB, RGB, RGB] = [
  [0.14, 0.16, 0.24],
  [0.1, 0.1, 0.16],
  [0.18, 0.12, 0.22],
  [0.07, 0.08, 0.12],
];

const VERT_SRC = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

// Domain-warped 4-color fluid mesh shader inspired by Apple Music / Kawarp.
const FRAG_SRC = `
precision mediump float;
varying vec2 v_uv;
uniform float u_time;
uniform vec3 u_c0;
uniform vec3 u_c1;
uniform vec3 u_c2;
uniform vec3 u_c3;

void main() {
  vec2 uv = v_uv;
  float t = u_time * 0.22;

  // Smooth multi-octave trigonometric domain warp for organic liquid motion
  vec2 p = uv * 2.0 - 1.0;
  for (int i = 0; i < 3; i++) {
    float fi = float(i) + 1.0;
    p.x += 0.28 / fi * sin(fi * 1.9 * p.y + t * (1.1 + 0.2 * fi) + fi * 1.3);
    p.y += 0.28 / fi * cos(fi * 1.7 * p.x - t * (0.9 + 0.15 * fi) + fi * 2.1);
  }

  vec2 w = clamp(p * 0.5 + 0.5, 0.0, 1.0);

  // Orbiting color anchors so each quadrant flows across the viewport
  vec2 a0 = vec2(0.22 + 0.18 * sin(t * 0.7), 0.78 + 0.14 * cos(t * 0.6));
  vec2 a1 = vec2(0.78 + 0.16 * cos(t * 0.8), 0.74 + 0.16 * sin(t * 0.5));
  vec2 a2 = vec2(0.24 + 0.16 * cos(t * 0.55), 0.22 + 0.16 * sin(t * 0.75));
  vec2 a3 = vec2(0.80 + 0.15 * sin(t * 0.65), 0.24 + 0.15 * cos(t * 0.85));

  float d0 = 1.0 / (0.14 + dot(w - a0, w - a0));
  float d1 = 1.0 / (0.14 + dot(w - a1, w - a1));
  float d2 = 1.0 / (0.14 + dot(w - a2, w - a2));
  float d3 = 1.0 / (0.14 + dot(w - a3, w - a3));
  float sum = d0 + d1 + d2 + d3;

  vec3 col = (u_c0 * d0 + u_c1 * d1 + u_c2 * d2 + u_c3 * d3) / sum;

  // Subtle luminance boost & soft edge vignette for lyric legibility
  float luma = dot(col, vec3(0.299, 0.587, 0.114));
  col = mix(vec3(luma), col, 1.25);
  col *= 0.82;

  float vig = 1.0 - 0.28 * dot(uv - vec2(0.45, 0.5), uv - vec2(0.45, 0.5));
  col *= clamp(vig, 0.68, 1.0);

  gl_FragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
`;

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === r) h = (g - b) / d + (g < b ? 6 : 0);
  else if (max === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return [h / 6, s, l];
}

function hslToRgb(h: number, s: number, l: number): RGB {
  if (s === 0) return [l, l, l];
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const hue2rgb = (t: number) => {
    let x = t;
    if (x < 0) x += 1;
    if (x > 1) x -= 1;
    if (x < 1 / 6) return p + (q - p) * 6 * x;
    if (x < 1 / 2) return q;
    if (x < 2 / 3) return p + (q - p) * (2 / 3 - x) * 6;
    return p;
  };
  return [hue2rgb(h + 1 / 3), hue2rgb(h), hue2rgb(h - 1 / 3)];
}

/** Extract 4 vibrant, hue-diverse colors from an album cover image. */
function extractPalette(img: HTMLImageElement): [RGB, RGB, RGB, RGB] {
  const size = 32;
  const off = document.createElement("canvas");
  off.width = size;
  off.height = size;
  const ctx = off.getContext("2d", { willReadFrequently: true });
  if (!ctx) return DEFAULT_PALETTE;

  ctx.drawImage(img, 0, 0, size, size);
  let data: Uint8ClampedArray;
  try {
    data = ctx.getImageData(0, 0, size, size).data;
  } catch {
    return DEFAULT_PALETTE;
  }

  // Bucket pixels into 16 hue bins + 1 neutral bin
  interface Bucket {
    r: number;
    g: number;
    b: number;
    weight: number;
    count: number;
    hue: number;
  }
  const buckets: Bucket[] = Array.from({ length: 17 }, (_, i) => ({
    r: 0,
    g: 0,
    b: 0,
    weight: 0,
    count: 0,
    hue: i / 16,
  }));

  for (let i = 0; i < data.length; i += 4) {
    const r = data[i] / 255;
    const g = data[i + 1] / 255;
    const b = data[i + 2] / 255;
    const [h, s, l] = rgbToHsl(r, g, b);
    // Ignore near-black and near-white pixels when picking vibrant hues
    if (l < 0.06 || l > 0.94) continue;
    const idx = s < 0.14 ? 16 : Math.min(15, Math.floor(h * 16));
    const chromaWeight = (0.25 + s * 2.4) * (1 - Math.abs(l - 0.52) * 1.1);
    const bucket = buckets[idx];
    bucket.r += r * chromaWeight;
    bucket.g += g * chromaWeight;
    bucket.b += b * chromaWeight;
    bucket.weight += chromaWeight;
    bucket.count += 1;
  }

  const ranked = buckets
    .filter((b) => b.weight > 0.25 && b.count >= 2)
    .sort((a, b) => b.weight - a.weight);

  const picked: RGB[] = [];
  const pickedHues: number[] = [];

  for (const bucket of ranked) {
    if (picked.length >= 4) break;
    const r = bucket.r / bucket.weight;
    const g = bucket.g / bucket.weight;
    const b = bucket.b / bucket.weight;
    const [h, s, l] = rgbToHsl(r, g, b);
    // Prefer distinct hues so green/pink/orange stay separate
    const tooClose = pickedHues.some((ph) => {
      const d = Math.abs(ph - h);
      return Math.min(d, 1 - d) < 0.09;
    });
    if (tooClose && ranked.length > 4) continue;

    // Normalize into a rich, luminous backdrop band (not too dark, not washed out)
    const boostS = s > 0.08 ? Math.min(1, s * 1.28 + 0.08) : s;
    const boostL = Math.max(0.16, Math.min(0.56, l * 0.92 + 0.05));
    picked.push(hslToRgb(h, boostS, boostL));
    pickedHues.push(h);
  }

  // Fill remaining slots with darker/shifted variations of picked colors
  while (picked.length < 4) {
    const base = picked[picked.length % Math.max(1, picked.length)] ?? DEFAULT_PALETTE[picked.length];
    const [h, s, l] = rgbToHsl(base[0], base[1], base[2]);
    picked.push(
      hslToRgb((h + 0.08 * picked.length) % 1, s, Math.max(0.1, l * 0.65)),
    );
  }

  return [picked[0], picked[1], picked[2], picked[3]];
}

interface AmbientCanvasProps {
  src?: string | null;
  playing: boolean;
  className?: string;
}

/** 60fps WebGL fluid color-mesh background derived from the current album art. */
export function AmbientCanvas({
  src,
  playing,
  className = "",
}: AmbientCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const playingRef = useRef(playing);
  playingRef.current = playing;

  const targetPaletteRef = useRef<[RGB, RGB, RGB, RGB]>(DEFAULT_PALETTE);
  const currentPaletteRef = useRef<[RGB, RGB, RGB, RGB]>([
    [...DEFAULT_PALETTE[0]],
    [...DEFAULT_PALETTE[1]],
    [...DEFAULT_PALETTE[2]],
    [...DEFAULT_PALETTE[3]],
  ]);

  useEffect(() => {
    if (!src) {
      targetPaletteRef.current = DEFAULT_PALETTE;
      return;
    }
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => {
      if (!cancelled) {
        targetPaletteRef.current = extractPalette(img);
      }
    };
    img.src = src;
    return () => {
      cancelled = true;
    };
  }, [src]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const gl = canvas.getContext("webgl", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: "low-power",
    });
    if (!gl) return;

    const compile = (type: number, source: string) => {
      const shader = gl.createShader(type);
      if (!shader) return null;
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        gl.deleteShader(shader);
        return null;
      }
      return shader;
    };

    const vs = compile(gl.VERTEX_SHADER, VERT_SRC);
    const fs = compile(gl.FRAGMENT_SHADER, FRAG_SRC);
    if (!vs || !fs) return;

    const program = gl.createProgram();
    if (!program) return;
    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;

    gl.useProgram(program);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]),
      gl.STATIC_DRAW,
    );
    const posLoc = gl.getAttribLocation(program, "a_pos");
    gl.enableVertexAttribArray(posLoc);
    gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);

    const uTime = gl.getUniformLocation(program, "u_time");
    const uCols = [
      gl.getUniformLocation(program, "u_c0"),
      gl.getUniformLocation(program, "u_c1"),
      gl.getUniformLocation(program, "u_c2"),
      gl.getUniformLocation(program, "u_c3"),
    ];

    // Render at compact internal resolution (320x180) and let the GPU upscale
    // smoothly — practically zero GPU cost while looking silky smooth.
    canvas.width = 320;
    canvas.height = 180;
    gl.viewport(0, 0, canvas.width, canvas.height);

    const reducedMotion = window.matchMedia?.(
      "(prefers-reduced-motion: reduce)",
    ).matches;

    let simTime = 0;
    let lastAt = performance.now();
    let rafId = 0;

    const frame = (now: number) => {
      const dt = Math.min((now - lastAt) / 1000, 0.05);
      lastAt = now;
      if (playingRef.current && !reducedMotion) {
        simTime += dt;
      }

      // Smoothly crossfade palette colors toward the new track's palette
      const cur = currentPaletteRef.current;
      const tgt = targetPaletteRef.current;
      const lerp = 1 - Math.exp(-dt * 2.6);
      for (let i = 0; i < 4; i += 1) {
        cur[i][0] += (tgt[i][0] - cur[i][0]) * lerp;
        cur[i][1] += (tgt[i][1] - cur[i][1]) * lerp;
        cur[i][2] += (tgt[i][2] - cur[i][2]) * lerp;
        gl.uniform3f(uCols[i], cur[i][0], cur[i][1], cur[i][2]);
      }

      gl.uniform1f(uTime, simTime);
      gl.drawArrays(gl.TRIANGLES, 0, 6);
      rafId = window.requestAnimationFrame(frame);
    };

    rafId = window.requestAnimationFrame(frame);
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      gl.deleteBuffer(buf);
      gl.deleteProgram(program);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
    };
  }, []);

  return <canvas ref={canvasRef} className={className} aria-hidden="true" />;
}
