import type { VisualizerPresetId } from "./presets";

/** Fullscreen triangle vertex shader (no vertex buffer needed in WebGL2). */
export const VERTEX_SHADER_SOURCE = `#version 300 es
precision highp float;

out vec2 v_uv;

void main() {
  vec2 pos = vec2(
    float((gl_VertexID & 1) << 2) - 1.0,
    float((gl_VertexID & 2) << 1) - 1.0
  );
  v_uv = pos * 0.5 + 0.5;
  gl_Position = vec4(pos, 0.0, 1.0);
}
`;

const FRAGMENT_COMMON = `#version 300 es
precision highp float;

in vec2 v_uv;
out vec4 fragColor;

uniform vec2 u_resolution;
uniform float u_time;
uniform float u_rawTime;
uniform vec3 u_c0;
uniform vec3 u_c1;
uniform vec3 u_c2;
uniform vec3 u_c3;
// x: kick, y: kickImpulse, z: bass, w: mids
uniform vec4 u_audio0;
// x: presence, y: air, z: energy, w: centroid
uniform vec4 u_audio1;
// x: vividness, y: grain, z: dither, w: reducedMotion
uniform vec4 u_params;
uniform float u_spectrum[32];

vec3 toLinear(vec3 c) {
  return pow(max(c, vec3(0.0)), vec3(2.2));
}

vec3 toSrgb(vec3 c) {
  return pow(max(c, vec3(0.0)), vec3(1.0 / 2.2));
}

// Smooth cubic-interpolated lookup across the 32 log-spaced spectrum bands.
float sampleSpectrum(float t) {
  float x = clamp(t, 0.0, 1.0) * 31.0;
  int i1 = int(floor(x));
  float f = fract(x);
  int i0 = max(i1 - 1, 0);
  int i2 = min(i1 + 1, 31);
  int i3 = min(i1 + 2, 31);

  float v0 = u_spectrum[i0];
  float v1 = u_spectrum[i1];
  float v2 = u_spectrum[i2];
  float v3 = u_spectrum[i3];

  float f2 = f * f;
  float f3 = f2 * f;
  float res = 0.5 * (
    (2.0 * v1) +
    (-v0 + v2) * f +
    (2.0 * v0 - 5.0 * v1 + 4.0 * v2 - v3) * f2 +
    (-v0 + 3.0 * v1 - 3.0 * v2 + v3) * f3
  );
  return clamp(res, 0.0, 1.0);
}

// Wide Gaussian-smoothed spectrum sample so curves are silky and never jagged.
float sampleSpectrumSmooth(float t) {
  return (
    sampleSpectrum(t - 0.06) * 0.15 +
    sampleSpectrum(t - 0.03) * 0.22 +
    sampleSpectrum(t) * 0.26 +
    sampleSpectrum(t + 0.03) * 0.22 +
    sampleSpectrum(t + 0.06) * 0.15
  );
}

// Interleaved Gradient Noise (Jorge Jimenez) — blue-noise-like screen-space
// hash with zero vertical/horizontal striping artifacts.
float ign(vec2 p) {
  return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

// True 2D Simplex Noise (Gustavson / Ashima) — isotropic, C2-smooth, zero
// grid alignment or square-cell faceting.
vec3 mod289(vec3 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec2 mod289(vec2 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec3 permute(vec3 x) { return mod289(((x * 34.0) + 1.0) * x); }

float snoise(vec2 v) {
  const vec4 C = vec4(
    0.211324865405187,
    0.366025403784439,
    -0.577350269189626,
    0.024390243902439
  );
  vec2 i  = floor(v + dot(v, C.yy));
  vec2 x0 = v - i + dot(i, C.xx);

  vec2 i1 = (x0.x > x0.y) ? vec2(1.0, 0.0) : vec2(0.0, 1.0);
  vec4 x12 = x0.xyxy + C.xxzz;
  x12.xy -= i1;

  i = mod289(i);
  vec3 p = permute(permute(i.y + vec3(0.0, i1.y, 1.0)) + i.x + vec3(0.0, i1.x, 1.0));

  vec3 m = max(0.5 - vec3(dot(x0, x0), dot(x12.xy, x12.xy), dot(x12.zw, x12.zw)), 0.0);
  m = m * m;
  m = m * m;

  vec3 x = 2.0 * fract(p * C.www) - 1.0;
  vec3 h = abs(x) - 0.5;
  vec3 ox = floor(x + 0.5);
  vec3 a0 = x - ox;

  m *= 1.79284291400159 - 0.85373472095314 * (a0 * a0 + h * h);

  vec3 g;
  g.x  = a0.x  * x0.x  + h.x  * x0.y;
  g.yz = a0.yz * x12.xz + h.yz * x12.yw;
  return 130.0 * dot(m, g);
}

// Gentle 2-octave smooth noise (0..1) — broad, painterly, never chaotic.
float softNoise(vec2 p) {
  float a = snoise(p) * 0.5 + 0.5;
  float b = snoise(p * 1.85 + vec2(4.2, -3.1)) * 0.5 + 0.5;
  return a * 0.68 + b * 0.32;
}

// Normalize overly bright/pastel palettes so dark velvet depth and white lyric
// contrast are always preserved.
vec3 balancePaletteColor(vec3 linCol) {
  float lum = dot(linCol, vec3(0.2126, 0.7152, 0.0722));
  float scale = lum > 0.24 ? (0.24 + (lum - 0.24) * 0.32) / max(lum, 1e-4) : 1.0;
  return linCol * scale;
}

// Filmic tone curve + vividness + subtle vignette + IGN grain & dither.
vec3 finishColor(vec3 linCol, vec2 uv) {
  float vividness = u_params.x;
  float grainAmt = u_params.y;
  float ditherAmt = u_params.z;

  float luma = dot(linCol, vec3(0.2126, 0.7152, 0.0722));
  float sat = mix(0.88, 1.32, clamp((vividness - 0.5) / 1.5, 0.0, 1.0));
  linCol = mix(vec3(luma), linCol, sat);
  linCol = max(linCol, vec3(0.0));

  vec3 mapped = (linCol * (2.51 * linCol + 0.03)) / (linCol * (2.43 * linCol + 0.59) + 0.14);
  vec3 srgb = toSrgb(clamp(mapped, 0.0, 1.0));

  // Cinematic edge vignette.
  vec2 vig = (uv - 0.5) * vec2(1.12, 1.05);
  float vigMask = 1.0 - smoothstep(0.25, 1.05, dot(vig, vig));
  srgb *= mix(0.62, 1.0, vigMask);

  // Subtle 24fps animated film grain via Interleaved Gradient Noise.
  if (grainAmt > 0.001) {
    float frame = mod(floor(u_rawTime * 24.0), 64.0);
    vec2 seed = gl_FragCoord.xy + vec2(frame * 5.588238, frame * 11.17647);
    float g = ign(seed) - 0.5;
    srgb += g * grainAmt * 0.032;
  }

  // Triangular-PDF 8-bit dithering via IGN to eliminate gradient banding.
  if (ditherAmt > 0.001) {
    float tShift = mod(floor(u_rawTime * 60.0), 64.0);
    float n1 = ign(gl_FragCoord.xy + vec2(tShift * 3.17, tShift * 7.31));
    float n2 = ign(gl_FragCoord.xy + vec2(19.37 + tShift * 5.13, 41.73 + tShift * 2.89));
    float tri = (n1 + n2 - 1.0) / 255.0;
    srgb += tri * (1.0 + ditherAmt * 1.1);
  }

  return clamp(srgb, 0.0, 1.0);
}
`;

/**
 * Preset 1: Liquid
 * Calm, vast, Apple-Music-inspired fluid mesh gradient with slow organic drift
 * and gentle bass/kick luminance breathing.
 */
const LIQUID_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float mids = u_audio0.w;
  float air = u_audio1.y;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  float t = u_time * 0.14;

  // Very gentle, large-scale organic flow field (no busy fractal marbling).
  vec2 flow = vec2(
    snoise(p * 0.65 + vec2(t * 0.55, -t * 0.35)),
    snoise(p * 0.65 + vec2(-t * 0.42 + 5.2, t * 0.48 + 2.7))
  ) * (0.24 + mids * 0.08 * motion);

  vec2 q = p + flow;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  // Four slow-orbiting luminous color pools over deep dark obsidian.
  float spread = 0.38 + bass * 0.07 * motion + kick * 0.05 * motion;
  vec2 o0 = vec2(cos(t * 0.72), sin(t * 0.58)) * spread + vec2(-0.22, 0.08);
  vec2 o1 = vec2(sin(t * 0.61 + 1.8), cos(t * 0.49 + 0.9)) * spread + vec2(0.26, -0.10);
  vec2 o2 = vec2(cos(t * 0.53 + 3.4), sin(t * 0.67 + 2.5)) * spread + vec2(0.04, 0.22);
  vec2 o3 = vec2(sin(t * 0.44 + 4.7), cos(t * 0.52 + 3.9)) * spread + vec2(-0.14, -0.22);

  float rScale = 1.0 + bass * 0.16 * motion;
  float g0 = exp(-dot(q - o0, q - o0) / (0.42 * rScale));
  float g1 = exp(-dot(q - o1, q - o1) / (0.48 * rScale));
  float g2 = exp(-dot(q - o2, q - o2) / (0.38 * rScale));
  float g3 = exp(-dot(q - o3, q - o3) / (0.55 * rScale));

  // Deep velvet base so colors glow richly without washing out lyrics.
  vec3 col = c3 * 0.08 + vec3(0.012, 0.012, 0.016);
  col += c0 * g0 * (0.72 + kick * 0.28 * motion);
  col += c1 * g1 * (0.64 + mids * 0.24 * motion);
  col += c2 * g2 * (0.52 + air * 0.28 * motion);
  col += c3 * g3 * 0.35;

  // Subtle broad silk sheen sweeping across the pools on melodic swells.
  float veil = softNoise(q * 0.95 + vec2(t * 0.28, -t * 0.22));
  col += mix(c0, c2, veil) * smoothstep(0.55, 0.95, veil) * (0.06 + kickImp * 0.16 * motion + air * 0.10 * motion);

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 2: Aurora Ribbons
 * Three serene, silky translucent aurora waves gliding over a deep night field.
 */
const RIBBONS_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float kick = u_audio0.x;
  float bass = u_audio0.z;
  float mids = u_audio0.w;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  // Calm deep atmospheric backdrop.
  float neb = softNoise(p * 0.85 + vec2(u_time * 0.06, -u_time * 0.04));
  vec3 col = vec3(0.012, 0.012, 0.018) + c3 * 0.10 + mix(c0, c1, neb) * (0.09 + bass * 0.07 * motion);

  // Three wide, silky ribbons (balanced left/right, low-pass smoothed spectrum).
  float symX = abs(uv.x - 0.5) * 1.65;
  float xEnvelope = sin(uv.x * 3.14159265);

  for (int i = 0; i < 3; i++) {
    float fi = float(i);
    float bandPos = clamp(symX * 0.55 + fi * 0.22, 0.0, 1.0);
    float amp = sampleSpectrumSmooth(bandPos);

    float wave =
      sin(uv.x * (2.4 + fi * 0.55) + u_time * (0.36 + fi * 0.09) + fi * 2.1) * 0.055 +
      cos(uv.x * (4.1 - fi * 0.35) - u_time * (0.24 + fi * 0.06) + fi * 1.4) * 0.022;

    float baseY = 0.5 + (fi - 1.0) * 0.16;
    float y = baseY + (wave * (0.65 + energy * 0.55) + (amp - 0.15) * 0.16 * xEnvelope) * motion;

    float d = abs(uv.y - y);
    float silkGlow = exp(-d * (6.0 + fi * 0.8)) * (0.18 + amp * 0.36 + kick * 0.08 * motion);
    float silkEdge = exp(-d * (34.0 + fi * 4.0)) * (0.20 + amp * 0.52 + mids * 0.14 * motion);

    vec3 ribbonCol = i == 0 ? c0 : (i == 1 ? c1 : c2);
    col += ribbonCol * silkGlow * 0.72;
    col += (ribbonCol + vec3(0.16)) * silkEdge * 0.45;
  }

  // Very subtle upper atmospheric shimmer on highs.
  float topSheen = exp(-abs(uv.y - 0.5) * 3.2) * (0.04 + air * 0.08 * motion);
  col += mix(c0, c2, uv.x) * topSheen;

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 3: Harmonic Halo
 * Sleek, seamless solar-corona / eclipse ring framing the viewport cleanly.
 * Strictly 2*PI periodic in angle (zero horizontal seam).
 */
const HALO_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float mids = u_audio0.w;
  float presence = u_audio1.x;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  float r = length(p);
  float angle = atan(p.y, p.x); // -PI..PI
  // Smooth, symmetric 0..1 spectrum lookup around the circumference.
  float symAngle = abs(angle) / 3.14159265;
  float spec = sampleSpectrumSmooth(symAngle * 0.85);

  // Seamless periodic unit vector on the circle (zero seam at +-PI).
  vec2 dir = vec2(cos(angle), sin(angle));

  // Deep calm ambient field behind the halo.
  float bgFlow = softNoise(p * 0.9 + vec2(u_time * 0.08, -u_time * 0.06));
  vec3 col = vec3(0.010, 0.010, 0.015) + c3 * 0.08;
  col += mix(c0, c1, bgFlow) * (0.09 + bass * 0.07 * motion) * exp(-r * 1.25);

  // Sleek, wide, calm ring radius that frames centered lyrics gracefully.
  float gentleWave =
    (snoise(dir * 1.35 + vec2(u_time * 0.18, -u_time * 0.14)) * 0.018 +
     sin(angle * 3.0 + u_time * 0.45) * 0.006) * motion;

  float baseRadius = 0.36 + (bass * 0.028 + kick * 0.022) * motion;
  float targetR = baseRadius + spec * 0.048 * motion + gentleWave;

  float ringDist = abs(r - targetR);
  // Wide atmospheric corona + soft luminous rim (no jagged neon outline).
  float aura = exp(-ringDist * (7.5 - energy * 1.2));
  float rim = exp(-ringDist * 30.0);

  // Strictly integer-frequency angular color blend (2*PI periodic, zero seam).
  float huePhase = 0.5 + 0.5 * sin(angle * 2.0 + u_time * 0.25);
  float huePhase2 = 0.5 + 0.5 * cos(angle * 1.0 - u_time * 0.18);
  vec3 ringCol = mix(c0, c1, huePhase);
  ringCol = mix(ringCol, c2, huePhase2 * 0.45 + smoothstep(0.3, 0.9, spec) * 0.35);

  col += ringCol * aura * (0.38 + energy * 0.35 + kick * 0.18 * motion);
  col += (ringCol + vec3(0.18)) * rim * (0.34 + spec * 0.55 + presence * 0.22 * motion);

  // Soft outer eclipse bloom on kick hits.
  if (reduced < 0.5) {
    float outerPulse = exp(-abs(r - (baseRadius + 0.06 + kickImp * 0.08)) * 12.0);
    col += mix(c0, c2, 0.5) * outerPulse * kickImp * 0.24;

    // Gentle, seamless radial corona sheen on air/sparkle.
    float corona = (0.5 + 0.5 * snoise(dir * 2.8 + vec2(u_time * 0.12))) * exp(-abs(r - targetR) * 4.5);
    col += (c2 + vec3(0.10)) * corona * (0.04 + air * 0.18);
  }

  // Keep the interior deeply calm so centered lyrics pop with high contrast.
  float innerShade = smoothstep(baseRadius + 0.03, baseRadius * 0.55, r);
  col *= mix(1.0, 0.48, innerShade);

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 4: Prism Horizon
 * Minimalist mirrored silk frequency horizon along the lower third with a calm
 * wet-glass reflection and dark atmospheric sky above for lyrics.
 */
const HORIZON_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float presence = u_audio1.x;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  float horizonY = 0.29;
  bool isReflection = uv.y < horizonY;
  float dy = abs(uv.y - horizonY);

  vec2 sampleUv = uv;
  if (isReflection) {
    float rippleNoise = snoise(vec2(uv.x * 4.0, dy * 10.0 - u_time * 1.0));
    float rippleAmp = (0.002 + dy * 0.018) * (0.6 + bass * 0.4) * motion;
    sampleUv.x += rippleNoise * rippleAmp;
    sampleUv.y = horizonY + dy * 1.15;
  }

  // Calm dark twilight sky above the horizon.
  vec2 skyP = vec2((sampleUv.x - 0.5) * aspect, sampleUv.y - horizonY);
  float aurora = softNoise(vec2(skyP.x * 0.95 + u_time * 0.08, skyP.y * 1.4 - u_time * 0.05));
  float skyGrad = exp(-max(0.0, sampleUv.y - horizonY) * 3.0);
  vec3 col = vec3(0.010, 0.010, 0.015) + c3 * (0.08 + skyGrad * 0.14);
  col += mix(c0, c1, aurora) * skyGrad * (0.20 + energy * 0.20 * motion);
  col += c2 * pow(aurora, 2.2) * smoothstep(0.0, 0.55, sampleUv.y - horizonY) * (0.06 + air * 0.16 * motion);

  // Two sleek, Gaussian-smoothed mirrored frequency crests (calm, never jagged).
  float symX = abs(sampleUv.x - 0.5) * 2.0;
  float edgeFade = smoothstep(1.0, 0.65, symX);

  for (int layer = 0; layer < 2; layer++) {
    float fl = float(layer);
    float bandCoord = clamp(symX * (0.72 + fl * 0.14) + fl * 0.08, 0.0, 1.0);
    float spec = sampleSpectrumSmooth(bandCoord);
    float swell = 0.012 + 0.008 * sin(symX * 4.0 - u_time * (0.45 + fl * 0.15) + fl * 1.8) * motion;
    float height = (spec * (0.21 - fl * 0.055) + swell + kick * 0.02 * (1.0 - symX)) * edgeFade * motion;

    float hDelta = (sampleUv.y - horizonY) - height;
    vec3 layerCol = layer == 0 ? c0 : mix(c1, c2, 0.5);

    float body = smoothstep(0.014, -0.022, hDelta) * exp(-max(0.0, -hDelta) * 5.5);
    float crest = exp(-abs(hDelta) * (isReflection ? 26.0 : 72.0));

    col += layerCol * body * (0.24 + spec * 0.34);
    col += (layerCol + vec3(0.22)) * crest * (0.30 + spec * 0.60 + presence * 0.20 * motion);
  }

  // Luminous horizon seam line.
  float seam = exp(-dy * 95.0) * (0.28 + energy * 0.35 + kickImp * 0.28 * motion);
  col += (mix(c0, c2, 0.5) + vec3(0.24)) * seam * edgeFade;

  if (isReflection) {
    float reflFade = exp(-dy * 4.0);
    col *= reflFade * 0.62;
    col += c3 * 0.05 * (1.0 - reflFade);
  }

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

export const FRAGMENT_SHADERS: Record<VisualizerPresetId, string> = {
  liquid: LIQUID_FRAGMENT,
  ribbons: RIBBONS_FRAGMENT,
  halo: HALO_FRAGMENT,
  horizon: HORIZON_FRAGMENT,
};
