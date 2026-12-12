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

  // Catmull-Rom spline clamped to avoid ringing below 0.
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

// Interleaved Gradient Noise (Jorge Jimenez) — blue-noise-like screen-space
// hash with zero vertical/horizontal striping artifacts.
float ign(vec2 p) {
  return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

vec2 hash22(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

// True 2D Simplex Noise (Gustavson / Ashima) — isotropic, C2-smooth, zero
// grid alignment or square-cell faceting.
vec3 mod289(vec3 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec2 mod289(vec2 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec3 permute(vec3 x) { return mod289(((x * 34.0) + 1.0) * x); }

float snoise(vec2 v) {
  const vec4 C = vec4(
    0.211324865405187,   // (3.0 - sqrt(3.0)) / 6.0
    0.366025403784439,   // 0.5 * (sqrt(3.0) - 1.0)
    -0.577350269189626,  // -1.0 + 2.0 * C.x
    0.024390243902439    // 1.0 / 41.0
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

// Smooth 0..1 fractal Brownian motion built on 2D Simplex Noise.
float fbm(vec2 p) {
  float value = 0.0;
  float amp = 0.52;
  float norm = 0.0;
  mat2 rot = mat2(0.80, 0.60, -0.60, 0.80);
  for (int i = 0; i < 4; i++) {
    value += amp * (snoise(p) * 0.5 + 0.5);
    norm += amp;
    p = rot * p * 1.95 + vec2(3.1, -2.3);
    amp *= 0.48;
  }
  return value / norm;
}

// ACES-inspired soft filmic tone curve + vividness + grain + IGN dither.
vec3 finishColor(vec3 linCol, vec2 uv) {
  float vividness = u_params.x;
  float grainAmt = u_params.y;
  float ditherAmt = u_params.z;

  // Gentle saturation boost in linear light guided by user's ambientVividness.
  float luma = dot(linCol, vec3(0.2126, 0.7152, 0.0722));
  float sat = mix(0.85, 1.38, clamp((vividness - 0.5) / 1.5, 0.0, 1.0));
  linCol = mix(vec3(luma), linCol, sat);
  linCol = max(linCol, vec3(0.0));

  // Filmic roll-off so highlights glow instead of clipping harshly.
  vec3 mapped = (linCol * (2.51 * linCol + 0.03)) / (linCol * (2.43 * linCol + 0.59) + 0.14);
  vec3 srgb = toSrgb(clamp(mapped, 0.0, 1.0));

  // Soft edge vignette to keep the frame cinematic and composed.
  vec2 vig = (uv - 0.5) * vec2(1.15, 1.05);
  float vigMask = 1.0 - smoothstep(0.30, 1.02, dot(vig, vig));
  srgb *= mix(0.72, 1.0, vigMask);

  // Subtle 24fps animated film grain using Interleaved Gradient Noise (no stripes).
  if (grainAmt > 0.001) {
    float frame = mod(floor(u_rawTime * 24.0), 64.0);
    vec2 seed = gl_FragCoord.xy + vec2(frame * 5.588238, frame * 11.17647);
    float g = ign(seed) - 0.5;
    srgb += g * grainAmt * 0.042;
  }

  // Triangular-PDF 8-bit dithering via IGN to eliminate gradient banding cleanly.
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
 * Preset 1: Liquid Silk
 * Smooth Simplex domain-warped fluid with kick refractive ripples and silk caustics.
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
  float presence = u_audio1.x;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  float t = u_time * 0.20;

  // Kick-driven subtle refractive ripple expanding from center.
  float dist = length(p);
  float ripplePhase = dist * 7.5 - u_time * 3.0;
  float rippleEnv = exp(-dist * 2.1) * kickImp * motion;
  vec2 rippleOffset = normalize(p + vec2(1e-4)) * sin(ripplePhase) * rippleEnv * 0.045;

  // Gentle bass breathing scale.
  float zoom = 1.15 - bass * 0.14 * motion;
  vec2 q = (p + rippleOffset) * zoom;

  // Smooth Simplex domain warp (two gentle layers, zero faceting).
  vec2 w1 = vec2(
    snoise(q + vec2(t * 0.65, -t * 0.42)),
    snoise(q + vec2(-t * 0.48 + 4.3, t * 0.55 + 2.1))
  );

  float warpAmp = 0.72 + mids * 0.32 * motion + bass * 0.22 * motion;
  vec2 w2 = vec2(
    fbm(q + w1 * warpAmp + vec2(1.7, 5.2) + t * 0.28),
    fbm(q + w1 * warpAmp + vec2(6.3, 2.4) - t * 0.24)
  );

  float field = fbm(q * 0.9 + (w2 - 0.5) * (1.35 + energy * 0.4 * motion));

  // Convert album palette to linear light and keep rich velvet shadows so
  // centered white lyrics remain crisp even on bright pastel covers.
  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  // Cap overly bright palette components so bright covers stay rich, not washed out.
  float avgLum = dot((c0 + c1 + c2) * 0.333, vec3(0.2126, 0.7152, 0.0722));
  float exposure = mix(1.0, 0.52, smoothstep(0.18, 0.65, avgLum));

  vec3 col = c3 * (0.14 + bass * 0.08);

  float m0 = smoothstep(0.22, 0.78, field);
  float m1 = smoothstep(0.25, 0.80, w2.x);
  float m2 = smoothstep(0.30, 0.85, w2.y);

  col = mix(col, c0 * 0.95, m0 * 0.78);
  col = mix(col, c1 * 0.92, m1 * 0.58);
  col += c2 * pow(m2, 2.0) * (0.36 + mids * 0.38);

  // Soft silk caustic ridges illuminated by presence & air.
  float ridge = 1.0 - abs(field * 2.0 - 1.0);
  float caustic = pow(clamp(ridge, 0.0, 1.0), 5.0);
  float shimmer = pow(clamp(1.0 - abs(w2.x * 2.0 - 1.0), 0.0, 1.0), 7.0);
  vec3 highlightTint = mix(c0, c2, 0.5) + vec3(0.18);
  col += highlightTint * caustic * (0.10 + presence * 0.38 + air * 0.28);
  col += (c1 + vec3(0.22)) * shimmer * (0.05 + air * 0.28);

  // Warm cover-tinted central bloom on kick hits.
  float centerBloom = exp(-dist * dist * 2.3);
  col += (c0 * 0.65 + c2 * 0.30 + vec3(0.05)) * centerBloom * (0.06 + kick * 0.26 + kickImp * 0.20);

  col *= exposure;
  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 2: Aurora Ribbons
 * Layered translucent spectral silk waveforms + subtle drifting bokeh motes.
 */
const RIBBONS_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float mids = u_audio0.w;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;

  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  // Atmospheric twilight nebula backdrop.
  float neb = fbm(p * 1.15 + vec2(u_time * 0.08, -u_time * 0.05));
  vec3 col = c3 * 0.18 + mix(c0, c1, neb) * (0.12 + bass * 0.10);

  // Six translucent silk ribbons sculpted by slices of the 32-band spectrum.
  for (int i = 0; i < 6; i++) {
    float fi = float(i);
    float normI = fi / 5.0;

    // Mirrored horizontal coordinate so curves stay balanced and architectural.
    float specCoord = abs(uv.x - 0.5) * 1.75;
    float bandPos = clamp(specCoord * 0.65 + normI * 0.35, 0.0, 1.0);
    float amp = sampleSpectrum(bandPos);

    float wave1 = sin(uv.x * (3.2 + fi * 0.65) + u_time * (0.55 + fi * 0.12) + fi * 1.9);
    float wave2 = cos(uv.x * (5.5 - fi * 0.4) - u_time * (0.38 + fi * 0.08) + fi * 3.1);
    float baseY = 0.5 + (normI - 0.5) * 0.34;

    float motionScale = (1.0 - reduced);
    float displacement =
      (wave1 * 0.065 + wave2 * 0.032) * (0.55 + energy * 0.85) * motionScale +
      (amp - 0.18) * (0.24 + bass * 0.08) * sin(uv.x * 3.14159) * motionScale;

    float y = baseY + displacement;
    float d = abs(uv.y - y);

    // Wide soft silk glow + crisp luminous core thread.
    float glow = exp(-d * (7.5 + fi * 0.9)) * (0.20 + amp * 0.50 + kick * 0.12);
    float core = exp(-d * (48.0 + fi * 6.0)) * (0.26 + amp * 0.80 + mids * 0.22);

    vec3 ribbonCol = i % 3 == 0 ? c0 : (i % 3 == 1 ? c1 : c2);
    ribbonCol = mix(ribbonCol, c2 + vec3(0.20), smoothstep(0.35, 0.95, amp) * 0.42);

    col += ribbonCol * glow * 0.68;
    col += (ribbonCol + vec3(0.24)) * core * 0.52;
  }

  // Delicate drifting bokeh light motes energized by air/sparkle.
  if (reduced < 0.5) {
    float moteGlow = 0.0;
    for (int layer = 0; layer < 2; layer++) {
      float scale = layer == 0 ? 7.0 : 12.0;
      vec2 gridUv = p * scale + vec2(sin(u_time * 0.18 + float(layer)) * 0.6, -u_time * (0.22 + float(layer) * 0.12));
      vec2 id = floor(gridUv);
      vec2 f = fract(gridUv) - 0.5;
      vec2 rnd = hash22(id + float(layer) * 19.3);
      vec2 pos = (rnd - 0.5) * 0.68;
      float r = length(f - pos);
      float twinkle = 0.5 + 0.5 * sin(u_rawTime * (1.8 + rnd.x * 3.0) + rnd.y * 6.283);
      float size = mix(0.025, 0.075, rnd.y) * (1.0 + kickImp * 0.35);
      moteGlow += smoothstep(size, 0.0, r) * twinkle * (0.18 + air * 0.65);
    }
    col += mix(c0, c2, 0.5) * moteGlow * 0.60 + vec3(0.22) * moteGlow * 0.22;
  }

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 3: Harmonic Halo
 * Luminous standing-wave plasma ring framing the center (lyrics or album medallion).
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

  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  float r = length(p);
  float angle = atan(p.y, p.x); // -PI..PI
  // Symmetrical 0..1 spectrum coordinate around the ring.
  float symAngle = abs(angle) / 3.14159265;
  float spec = sampleSpectrum(symAngle * 0.88);

  // Soft swirling ambient field behind the halo.
  float bgNoise = fbm(p * 1.45 + vec2(u_time * 0.14, -u_time * 0.11));
  vec3 col = c3 * 0.16 + mix(c0, c1, bgNoise) * (0.12 + bass * 0.10) * exp(-r * 1.1);

  float motion = 1.0 - reduced;
  // Organic plasma ripple around the halo circumference.
  vec2 dir = vec2(cos(angle), sin(angle));
  float plasma = fbm(dir * 1.9 + vec2(u_time * 0.26, -u_time * 0.20)) - 0.5;
  float harmonic = sin(angle * 6.0 + u_time * 0.9) * 0.012 + cos(angle * 10.0 - u_time * 0.65) * 0.008;

  float baseRadius = 0.29 + (bass * 0.038 + kick * 0.028) * motion;
  float targetR = baseRadius + (spec * 0.115 + plasma * 0.065 + harmonic * (0.4 + mids)) * motion;

  float ringDist = abs(r - targetR);
  float outerHalo = exp(-ringDist * (7.0 - energy * 1.8));
  float crispRing = exp(-ringDist * 42.0);

  // Secondary counter-rotating harmonic filament.
  float spec2 = sampleSpectrum(clamp(1.0 - symAngle * 0.85, 0.0, 1.0));
  float targetR2 = baseRadius * 0.92 + (spec2 * 0.075 - plasma * 0.04) * motion;
  float ring2 = exp(-abs(r - targetR2) * 28.0) * (0.35 + presence * 0.55);

  // Color shifts smoothly around the circumference through the album palette.
  float huePhase = 0.5 + 0.5 * sin(angle * 1.5 + u_time * 0.35);
  vec3 ringColor = mix(c0, c1, huePhase);
  ringColor = mix(ringColor, c2, smoothstep(0.25, 0.9, spec) * 0.65);

  col += ringColor * outerHalo * (0.45 + energy * 0.50 + kick * 0.22);
  col += (ringColor + vec3(0.30)) * crispRing * (0.42 + spec * 0.80 + presence * 0.32);
  col += mix(c1, c2, 0.6) * ring2 * 0.50;

  // Expanding shockwave pulse on kick hits.
  if (reduced < 0.5) {
    float waveR = baseRadius + fract(u_time * 0.42) * 0.55;
    float shock = exp(-abs(r - waveR) * 34.0) * (1.0 - smoothstep(baseRadius, baseRadius + 0.55, waveR));
    col += (c0 + c2) * shock * kickImp * 0.50;

    // Subtle radial light rays on air/sparkle.
    float rays = pow(0.5 + 0.5 * sin(angle * 18.0 + u_time * 0.6), 4.0);
    float rayMask = smoothstep(baseRadius * 0.75, baseRadius + 0.12, r) * exp(-r * 2.1);
    col += (c2 + vec3(0.16)) * rays * rayMask * (0.05 + air * 0.34);
  }

  // Keep the interior softly grounded so centered lyrics remain effortlessly legible.
  float innerShade = smoothstep(baseRadius + 0.02, baseRadius * 0.42, r);
  col *= mix(1.0, 0.64, innerShade);

  fragColor = vec4(finishColor(col, uv), 1.0);
}
`;

/**
 * Preset 4: Prism Horizon
 * Minimalist mirrored frequency ridge along the lower third with a wet-glass reflection.
 */
const HORIZON_FRAGMENT = `${FRAGMENT_COMMON}
void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(u_resolution.y, 1.0);

  float kick = u_audio0.x;
  float kickImp = u_audio0.y;
  float bass = u_audio0.z;
  float mids = u_audio0.w;
  float presence = u_audio1.x;
  float air = u_audio1.y;
  float energy = u_audio1.z;
  float reduced = u_params.w;
  float motion = 1.0 - reduced;

  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  float horizonY = 0.34;
  bool isReflection = uv.y < horizonY;
  float dy = abs(uv.y - horizonY);

  // Silky glass reflection warp below the horizon line (no harsh scanline bars).
  vec2 sampleUv = uv;
  if (isReflection) {
    float rippleNoise = snoise(vec2(uv.x * 5.0, dy * 14.0 - u_time * 1.4));
    float rippleAmp = (0.002 + dy * 0.022) * (0.65 + bass * 0.45) * motion;
    sampleUv.x += rippleNoise * rippleAmp;
    sampleUv.y = horizonY + dy * 1.12;
  }

  // Atmospheric twilight sky & smooth aurora curtains above the horizon.
  vec2 skyP = vec2((sampleUv.x - 0.5) * aspect, sampleUv.y - horizonY);
  float aurora = fbm(vec2(skyP.x * 1.25 + u_time * 0.11, skyP.y * 1.9 - u_time * 0.07));
  float skyGrad = exp(-max(0.0, sampleUv.y - horizonY) * 2.5);
  vec3 col = c3 * (0.14 + skyGrad * 0.20);
  col += mix(c0, c1, aurora) * skyGrad * (0.26 + energy * 0.26);
  col += c2 * pow(aurora, 2.4) * smoothstep(0.0, 0.55, sampleUv.y - horizonY) * (0.10 + air * 0.24);

  // Mirrored frequency crest along the horizon (center = bass, edges = highs).
  float symX = abs(sampleUv.x - 0.5) * 2.0;
  float edgeFade = smoothstep(1.0, 0.72, symX);

  // Three layered translucent spectral ridges.
  for (int layer = 0; layer < 3; layer++) {
    float fl = float(layer);
    float bandCoord = clamp(symX * (0.78 + fl * 0.1) + fl * 0.06, 0.0, 1.0);
    float spec = sampleSpectrum(bandCoord);
    float swell = 0.015 + (0.01 * sin(symX * 5.0 - u_time * (0.6 + fl * 0.2) + fl * 2.0)) * motion;
    float height = (spec * (0.24 - fl * 0.045) + swell + kick * 0.025 * (1.0 - symX)) * edgeFade * motion;

    float hDelta = (sampleUv.y - horizonY) - height;
    vec3 layerCol = layer == 0 ? c0 : (layer == 1 ? c1 : c2);

    // Soft translucent body under the ridge.
    float body = smoothstep(0.015, -0.02, hDelta) * exp(-max(0.0, -hDelta) * 5.0);
    // Crisp luminous crest line.
    float crest = exp(-abs(hDelta) * (isReflection ? 30.0 : 82.0));

    col += layerCol * body * (0.26 + spec * 0.40);
    col += (layerCol + vec3(0.28)) * crest * (0.34 + spec * 0.72 + presence * 0.24);
  }

  // Luminous horizon seam line.
  float seam = exp(-dy * 110.0) * (0.32 + energy * 0.42 + kickImp * 0.32);
  col += (mix(c0, c2, 0.5) + vec3(0.30)) * seam * edgeFade;

  // Smoothly attenuate the wet-glass reflection with distance from the horizon.
  if (isReflection) {
    float reflFade = exp(-dy * 3.6);
    col *= reflFade * 0.66;
    col += c3 * 0.07 * (1.0 - reflFade);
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
