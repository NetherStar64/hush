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
// x: singerPan (-1 primary .. +1 secondary, 0 neutral), y: singerSwitchPulse (0..1)
uniform vec2 u_singer;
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

// True 2D Simplex Noise (Gustavson / Ashima) — isotropic, C2-smooth.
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

// Polynomial smooth maximum for glossy 3D metaball meniscus blending.
float smax(float a, float b, float k) {
  float h = max(k - abs(a - b), 0.0) / k;
  return max(a, b) + h * h * k * 0.25;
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
  float sat = mix(0.90, 1.35, clamp((vividness - 0.5) / 1.5, 0.0, 1.0));
  linCol = mix(vec3(luma), linCol, sat);
  linCol = max(linCol, vec3(0.0));

  vec3 mapped = (linCol * (2.51 * linCol + 0.03)) / (linCol * (2.43 * linCol + 0.59) + 0.14);
  vec3 srgb = toSrgb(clamp(mapped, 0.0, 1.0));

  // Cinematic edge vignette.
  vec2 vig = (uv - 0.5) * vec2(1.12, 1.05);
  float vigMask = 1.0 - smoothstep(0.25, 1.05, dot(vig, vig));
  srgb *= mix(0.60, 1.0, vigMask);

  // Subtle 24fps animated film grain via Interleaved Gradient Noise.
  if (grainAmt > 0.001) {
    float frame = mod(floor(u_rawTime * 24.0), 64.0);
    vec2 seed = gl_FragCoord.xy + vec2(frame * 5.588238, frame * 11.17647);
    float g = ign(seed) - 0.5;
    srgb += g * grainAmt * 0.030;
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
 * Preset 1: Liquid Glass
 * 3D normal-mapped molten liquid surface with smooth-min metaball swells,
 * real 3D radial kick ripples, chromatic Fresnel rim lighting, and dual
 * studio key lights that glide across the surface on singer switches.
 */
const LIQUID_FRAGMENT = `${FRAGMENT_COMMON}

// Sculptural 3D liquid surface heightfield: glossy merging metaball domes
// + full-frame Faraday / speaker-cone standing waves + traveling beat swells.
float liquidHeight(vec2 p, float t, float kick, float kickImp, float bass, float mids, float motion) {
  // Whole-surface speaker-cone heave: domes surge outward and swell on kicks.
  float heave = (kick * 0.14 + kickImp * 0.18 + bass * 0.08) * motion;
  float spread = 0.44 + heave * 0.45;
  vec2 m0 = vec2(cos(t * 0.62), sin(t * 0.48)) * spread + vec2(-0.28, 0.08);
  vec2 m1 = vec2(sin(t * 0.51 + 2.1), cos(t * 0.43 + 1.1)) * spread + vec2(0.32, -0.10);
  vec2 m2 = vec2(cos(t * 0.45 + 4.0), sin(t * 0.58 + 2.7)) * spread + vec2(0.04, 0.24);
  vec2 m3 = vec2(sin(t * 0.39 + 5.2), cos(t * 0.47 + 3.8)) * spread + vec2(-0.16, -0.24);

  float d0 = exp(-dot(p - m0, p - m0) * 1.9) * (0.48 + heave * 1.05);
  float d1 = exp(-dot(p - m1, p - m1) * 1.75) * (0.46 + (mids * 0.18 + heave * 0.75) * motion);
  float d2 = exp(-dot(p - m2, p - m2) * 2.1) * (0.42 + heave * 0.85);
  float d3 = exp(-dot(p - m3, p - m3) * 1.65) * (0.40 + bass * 0.18 * motion);

  // Smooth meniscus merge between liquid domes.
  float h = smax(smax(d0, d1, 0.28), smax(d2, d3, 0.28), 0.30);

  // Broad, silky satin wave folds (single-octave Simplex + interference waves).
  vec2 flow = vec2(
    snoise(p * 0.78 + vec2(t * 0.30, -t * 0.20)),
    snoise(p * 0.78 + vec2(-t * 0.24 + 3.7, t * 0.28 + 1.9))
  );
  vec2 q = p + flow * (0.20 + mids * 0.08 * motion);
  float wave =
    sin(q.x * 2.4 + q.y * 1.6 + t * 0.80) * 0.08 +
    cos(q.x * 1.7 - q.y * 2.6 - t * 0.65) * 0.07 +
    snoise(q * 1.2 + vec2(t * 0.16, -t * 0.14)) * 0.085;
  h += wave * (0.85 + bass * 0.38 * motion);

  // Full-frame hexagonal Faraday / cymatic speaker-cone standing waves (0, 60, 120 deg)
  // so the ENTIRE liquid surface kicks and rolls from edge to edge with zero
  // pinched center wrinkle.
  float faradayAmp = (kick * 0.075 + kickImp * 0.11 + bass * 0.045) * motion;
  if (faradayAmp > 0.001) {
    float kFreq = 4.6;
    float phase = u_time * 3.1;
    vec2 k1 = vec2(1.0, 0.0);
    vec2 k2 = vec2(0.5, 0.8660254);
    vec2 k3 = vec2(-0.5, 0.8660254);
    // Gently stronger away from dead center so lyrics stay calm while the whole
    // basin around them heaves like liquid on a vibrating subwoofer.
    float outerLift = mix(0.55, 1.25, smoothstep(0.08, 0.78, length(p)));
    float fWave =
      cos(dot(q, k1) * kFreq - phase) +
      cos(dot(q, k2) * kFreq + phase * 0.85) +
      cos(dot(q, k3) * kFreq - phase * 0.72);
    h += (fWave * 0.333) * faradayAmp * outerLift;
  }

  // Broad traveling speaker wavefront that rolls all the way to the screen edges
  // (smoothly damped at r=0 so there's never a pinched bullseye wrinkle).
  float r = length(p);
  float centerTaper = smoothstep(0.0, 0.32, r);
  float edgeReach = exp(-r * 0.55);
  float travelWave = sin(r * 5.2 - u_time * 4.4) * centerTaper * edgeReach;
  h += travelWave * (kickImp * 0.085 + kick * 0.035) * motion;

  return h;
}

// Refracted interior palette color sampled through the 3D liquid normal.
vec3 sampleLiquidPalette(vec2 rp, float t, vec3 c0, vec3 c1, vec3 c2, vec3 c3, float singerMix) {
  float n1 = snoise(rp * 0.95 + vec2(t * 0.18, -t * 0.14)) * 0.5 + 0.5;
  float n2 = snoise(rp * 1.15 + vec2(-t * 0.15 + 4.1, t * 0.20 + 2.3)) * 0.5 + 0.5;
  vec3 primary = mix(c0, c1, smoothstep(0.22, 0.78, n1));
  vec3 secondary = mix(c1, c2, smoothstep(0.22, 0.78, n2));
  // Smoothly shift color balance when duet vocalist switches.
  vec3 col = mix(primary, secondary, clamp(0.32 + singerMix * 0.34, 0.1, 0.9));
  return mix(c3 * 0.22, col, smoothstep(0.12, 0.85, n1 * 0.6 + n2 * 0.4));
}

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
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  float singerPan = u_singer.x;    // -1 primary .. +1 secondary
  float singerPulse = u_singer.y;  // 0..1 sweep pulse on vocalist switch
  float singerMix = singerPan * 0.5 + 0.5;

  float t = u_time * 0.22;

  // Central-difference 3D surface normal from the heightfield.
  float eps = 0.016;
  float hC = liquidHeight(p, t, kick, kickImp, bass, mids, motion);
  float hX1 = liquidHeight(p + vec2(eps, 0.0), t, kick, kickImp, bass, mids, motion);
  float hX0 = liquidHeight(p - vec2(eps, 0.0), t, kick, kickImp, bass, mids, motion);
  float hY1 = liquidHeight(p + vec2(0.0, eps), t, kick, kickImp, bass, mids, motion);
  float hY0 = liquidHeight(p - vec2(0.0, eps), t, kick, kickImp, bass, mids, motion);

  vec3 N = normalize(vec3(hX0 - hX1, hY0 - hY1, eps * 2.2));
  vec3 V = normalize(vec3(-p * 0.25, 1.0));
  vec3 R = reflect(-V, N);

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  // Optical chromatic dispersion through the 3D liquid glass normal.
  vec2 dispR = p + N.xy * 0.44;
  vec2 dispG = p + N.xy * 0.52;
  vec2 dispB = p + N.xy * 0.60;
  vec3 refracted = vec3(
    sampleLiquidPalette(dispR, t, c0, c1, c2, c3, singerMix).r,
    sampleLiquidPalette(dispG, t, c0, c1, c2, c3, singerMix).g,
    sampleLiquidPalette(dispB, t, c0, c1, c2, c3, singerMix).b
  );

  // Dual studio key lights whose balance glides smoothly with the active singer.
  float lightShift = singerPan * 0.48;
  vec3 L1 = normalize(vec3(-0.65 + lightShift + cos(t * 0.4) * 0.25, 0.55 + sin(t * 0.3) * 0.2, 0.82));
  vec3 L2 = normalize(vec3(0.70 + lightShift * 0.6 - sin(t * 0.35) * 0.25, -0.45 + cos(t * 0.42) * 0.2, 0.78));

  float diff1 = max(dot(N, L1), 0.0);
  float diff2 = max(dot(N, L2), 0.0);
  float spec1 = pow(max(dot(R, L1), 0.0), 26.0);
  float spec2 = pow(max(dot(R, L2), 0.0), 34.0);

  // Sculptural subsurface depth: dark velvet valleys, glowing illuminated crests.
  float depthMask = smoothstep(0.18, 0.78, hC);
  vec3 col = vec3(0.012, 0.012, 0.017) + c3 * 0.09;
  col += refracted * (0.34 + depthMask * 0.62 + diff1 * 0.38 + diff2 * 0.24);

  // Fresnel rim lighting along the grazing 3D liquid ridges.
  float fresnel = pow(1.0 - max(dot(N, V), 0.0), 2.8);
  vec3 rimTint = mix(c0, c2, singerMix) + vec3(0.16);
  col += rimTint * fresnel * (0.28 + presence * 0.35 * motion + air * 0.30 * motion + kick * 0.18 * motion);

  // Glossy liquid-glass specular reflections from the two studio lights.
  vec3 specCol1 = mix(c0, vec3(1.0), 0.52);
  vec3 specCol2 = mix(c2, vec3(1.0), 0.45);
  col += specCol1 * spec1 * (0.28 + kick * 0.32 * motion + presence * 0.22 * motion);
  col += specCol2 * spec2 * (0.22 + air * 0.36 * motion + singerMix * 0.14);

  // Luminous sweeping highlight wave when switching between duet singers.
  if (singerPulse > 0.002) {
    float sweepFront = mix(-aspect * 0.65, aspect * 0.65, singerPan > 0.0 ? (1.0 - singerPulse) : singerPulse);
    float sweepBand = exp(-abs(p.x - sweepFront) * 4.2) * singerPulse;
    col += (mix(c0, c2, singerMix) + vec3(0.24)) * sweepBand * (0.22 + fresnel * 0.65);
  }

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 2: Aurora Ribbons
 * Three serene, silky translucent aurora waves gliding over a deep night field,
 * with directional light focus and sweeping shimmer on singer switches.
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
  float singerPan = u_singer.x;
  float singerPulse = u_singer.y;
  float singerMix = singerPan * 0.5 + 0.5;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  // Calm deep atmospheric backdrop with gentle directional singer warmth.
  float neb = softNoise(p * 0.85 + vec2(u_time * 0.06, -u_time * 0.04));
  vec3 col = vec3(0.012, 0.012, 0.018) + c3 * 0.10 + mix(c0, c1, neb) * (0.09 + bass * 0.07 * motion);

  float spotX = 0.5 + singerPan * 0.24;
  float singerSpot = exp(-pow((uv.x - spotX) * 2.2, 2.0));

  // Three wide, silky ribbons (balanced left/right, low-pass smoothed spectrum).
  float symX = abs(uv.x - 0.5) * 1.65;
  float xEnvelope = sin(uv.x * 3.14159265);

  for (int i = 0; i < 3; i++) {
    float fi = float(i);
    float bandPos = clamp(symX * 0.55 + fi * 0.22, 0.0, 1.0);
    float amp = sampleSpectrumSmooth(bandPos);

    float wave =
      sin(uv.x * (2.4 + fi * 0.55) + u_time * (0.36 + fi * 0.09) + fi * 2.1 + singerPan * 0.5) * 0.055 +
      cos(uv.x * (4.1 - fi * 0.35) - u_time * (0.24 + fi * 0.06) + fi * 1.4) * 0.022;

    float baseY = 0.5 + (fi - 1.0) * 0.16;
    float y = baseY + (wave * (0.65 + energy * 0.55) + (amp - 0.15) * 0.16 * xEnvelope) * motion;

    float d = abs(uv.y - y);
    float focusBoost = 0.82 + singerSpot * 0.38 + singerPulse * 0.25;
    float silkGlow = exp(-d * (6.0 + fi * 0.8)) * (0.18 + amp * 0.36 + kick * 0.08 * motion) * focusBoost;
    float silkEdge = exp(-d * (34.0 + fi * 4.0)) * (0.20 + amp * 0.52 + mids * 0.14 * motion) * focusBoost;

    vec3 ribbonCol = i == 0 ? mix(c0, c2, singerMix * 0.45) : (i == 1 ? c1 : mix(c2, c0, singerMix * 0.45));
    col += ribbonCol * silkGlow * 0.72;
    col += (ribbonCol + vec3(0.18)) * silkEdge * 0.46;
  }

  float topSheen = exp(-abs(uv.y - 0.5) * 3.2) * (0.04 + air * 0.08 * motion);
  col += mix(c0, c2, uv.x) * topSheen;

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 3: Harmonic Halo
 * Sleek, seamless solar-corona / eclipse ring framing the viewport cleanly.
 * Crescent spotlight glides smoothly between left (v1) and right (v2) singers.
 */
const HALO_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float presence = u_audio1.x;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;
  float singerPan = u_singer.x;
  float singerPulse = u_singer.y;
  float singerMix = singerPan * 0.5 + 0.5;

  vec3 c0 = balancePaletteColor(toLinear(u_c0));
  vec3 c1 = balancePaletteColor(toLinear(u_c1));
  vec3 c2 = balancePaletteColor(toLinear(u_c2));
  vec3 c3 = balancePaletteColor(toLinear(u_c3));

  float r = length(p);
  float angle = atan(p.y, p.x); // -PI..PI
  float symAngle = abs(angle) / 3.14159265;
  float spec = sampleSpectrumSmooth(symAngle * 0.85);

  // Seamless periodic unit vector on the circle (zero seam at +-PI).
  vec2 dir = vec2(cos(angle), sin(angle));

  float bgFlow = softNoise(p * 0.9 + vec2(u_time * 0.08, -u_time * 0.06));
  vec3 col = vec3(0.010, 0.010, 0.015) + c3 * 0.08;
  col += mix(c0, c1, bgFlow) * (0.09 + bass * 0.07 * motion) * exp(-r * 1.25);

  float gentleWave =
    (snoise(dir * 1.35 + vec2(u_time * 0.18, -u_time * 0.14)) * 0.018 +
     sin(angle * 3.0 + u_time * 0.45) * 0.006) * motion;

  float baseRadius = 0.36 + (bass * 0.028 + kick * 0.022 + singerPulse * 0.016) * motion;
  float targetR = baseRadius + spec * 0.048 * motion + gentleWave;

  float ringDist = abs(r - targetR);
  float aura = exp(-ringDist * (7.5 - energy * 1.2));
  float rim = exp(-ringDist * 30.0);

  // Crescent spotlight along the ring that follows the active singer smoothly.
  float crescent = 1.0 + dir.x * singerPan * 0.42;

  // Strictly integer-frequency angular color blend (2*PI periodic, zero seam).
  float huePhase = 0.5 + 0.5 * sin(angle * 2.0 + u_time * 0.25);
  float huePhase2 = 0.5 + 0.5 * cos(angle * 1.0 - u_time * 0.18);
  vec3 ringCol = mix(c0, c1, huePhase);
  ringCol = mix(ringCol, c2, huePhase2 * 0.42 + singerMix * 0.25 + smoothstep(0.3, 0.9, spec) * 0.30);

  col += ringCol * aura * (0.36 + energy * 0.34 + kick * 0.18 * motion) * crescent;
  col += (ringCol + vec3(0.18)) * rim * (0.34 + spec * 0.55 + presence * 0.22 * motion + singerPulse * 0.28) * crescent;

  if (reduced < 0.5) {
    float outerPulse = exp(-abs(r - (baseRadius + 0.06 + (kickImp + singerPulse * 0.6) * 0.08)) * 12.0);
    col += mix(c0, c2, singerMix) * outerPulse * (kickImp * 0.24 + singerPulse * 0.28);

    float corona = (0.5 + 0.5 * snoise(dir * 2.8 + vec2(u_time * 0.12))) * exp(-abs(r - targetR) * 4.5);
    col += (c2 + vec3(0.10)) * corona * (0.04 + air * 0.18);
  }

  float innerShade = smoothstep(baseRadius + 0.03, baseRadius * 0.55, r);
  col *= mix(1.0, 0.48, innerShade);

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 4: Prism Horizon
 * Minimalist mirrored silk frequency horizon along the lower third with a calm
 * wet-glass reflection and directional twilight aurora for singer switches.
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
  float singerPan = u_singer.x;
  float singerPulse = u_singer.y;
  float singerMix = singerPan * 0.5 + 0.5;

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
    float rippleAmp = (0.002 + dy * 0.018) * (0.6 + bass * 0.4 + singerPulse * 0.35) * motion;
    sampleUv.x += rippleNoise * rippleAmp;
    sampleUv.y = horizonY + dy * 1.15;
  }

  // Calm dark twilight sky with gentle directional aurora leaning toward active singer.
  vec2 skyP = vec2((sampleUv.x - 0.5) * aspect, sampleUv.y - horizonY);
  float aurora = softNoise(vec2(skyP.x * 0.95 + u_time * 0.08 - singerPan * 0.25, skyP.y * 1.4 - u_time * 0.05));
  float skyGrad = exp(-max(0.0, sampleUv.y - horizonY) * 3.0);
  float singerBias = 0.85 + 0.35 * exp(-pow((sampleUv.x - (0.5 + singerPan * 0.25)) * 2.2, 2.0));

  vec3 col = vec3(0.010, 0.010, 0.015) + c3 * (0.08 + skyGrad * 0.14);
  col += mix(c0, c1, aurora) * skyGrad * (0.20 + energy * 0.20 * motion) * singerBias;
  col += mix(c1, c2, singerMix) * pow(aurora, 2.2) * smoothstep(0.0, 0.55, sampleUv.y - horizonY) * (0.06 + air * 0.16 * motion);

  float symX = abs(sampleUv.x - 0.5) * 2.0;
  float edgeFade = smoothstep(1.0, 0.65, symX);

  for (int layer = 0; layer < 2; layer++) {
    float fl = float(layer);
    float bandCoord = clamp(symX * (0.72 + fl * 0.14) + fl * 0.08, 0.0, 1.0);
    float spec = sampleSpectrumSmooth(bandCoord);
    float swell = 0.012 + 0.008 * sin(symX * 4.0 - u_time * (0.45 + fl * 0.15) + fl * 1.8) * motion;
    float height = (spec * (0.21 - fl * 0.055) + swell + kick * 0.02 * (1.0 - symX)) * edgeFade * motion;

    float hDelta = (sampleUv.y - horizonY) - height;
    vec3 layerCol = layer == 0 ? mix(c0, c2, singerMix * 0.4) : mix(c1, c2, 0.5);

    float body = smoothstep(0.014, -0.022, hDelta) * exp(-max(0.0, -hDelta) * 5.5);
    float crest = exp(-abs(hDelta) * (isReflection ? 26.0 : 72.0));

    col += layerCol * body * (0.24 + spec * 0.34);
    col += (layerCol + vec3(0.22)) * crest * (0.30 + spec * 0.60 + presence * 0.20 * motion + singerPulse * 0.24);
  }

  float seam = exp(-dy * 95.0) * (0.28 + energy * 0.35 + (kickImp + singerPulse * 0.6) * 0.28 * motion);
  col += (mix(c0, c2, singerMix) + vec3(0.24)) * seam * edgeFade;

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
