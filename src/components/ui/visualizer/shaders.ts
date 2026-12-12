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

// Fast 2D hash & value noise.
float hash21(vec2 p) {
  p = fract(p * vec2(234.34, 435.345));
  p += dot(p, p + 34.23);
  return fract(p.x * p.y);
}

vec2 hash22(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

float noise(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  float a = hash21(i);
  float b = hash21(i + vec2(1.0, 0.0));
  float c = hash21(i + vec2(0.0, 1.0));
  float d = hash21(i + vec2(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm(vec2 p) {
  float value = 0.0;
  float amp = 0.52;
  mat2 rot = mat2(0.80, 0.60, -0.60, 0.80);
  for (int i = 0; i < 4; i++) {
    value += amp * noise(p);
    p = rot * p * 2.03 + vec2(1.7, -1.2);
    amp *= 0.5;
  }
  return value;
}

// ACES-inspired soft filmic tone curve + vividness + grain + triangular dither.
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
  float vigMask = 1.0 - smoothstep(0.32, 0.98, dot(vig, vig));
  srgb *= mix(0.76, 1.0, vigMask);

  // Subtle 24fps animated film grain.
  if (grainAmt > 0.001) {
    float frame = floor(u_rawTime * 24.0);
    float g = hash21(gl_FragCoord.xy + vec2(frame * 17.3, frame * 31.7)) - 0.5;
    srgb += g * grainAmt * 0.055;
  }

  // Triangular-PDF 8-bit dithering to completely eliminate gradient banding.
  if (ditherAmt > 0.001) {
    float n1 = hash21(gl_FragCoord.xy + fract(u_rawTime * 7.13) * 19.0);
    float n2 = hash21(gl_FragCoord.xy + vec2(13.7, 29.3) + fract(u_rawTime * 11.7) * 23.0);
    float tri = (n1 + n2 - 1.0) / 255.0;
    srgb += tri * (1.2 + ditherAmt * 1.4);
  }

  return clamp(srgb, 0.0, 1.0);
}
`;

/**
 * Preset 1: Liquid Silk
 * Multi-octave domain-warped fluid with kick refractive ripples and iridescent caustics.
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

  float t = u_time * 0.24;

  // Kick-driven subtle refractive ripple expanding from center.
  float dist = length(p);
  float ripplePhase = dist * 8.5 - u_time * 3.4;
  float rippleEnv = exp(-dist * 2.2) * kickImp * (1.0 - reduced);
  vec2 rippleOffset = normalize(p + vec2(1e-4)) * sin(ripplePhase) * rippleEnv * 0.055;

  // Gentle bass breathing scale.
  float zoom = 1.45 - bass * 0.16 * (1.0 - reduced);
  vec2 q = (p + rippleOffset) * zoom;

  // First domain warp layer.
  vec2 w1 = vec2(
    fbm(q + vec2(t * 0.7, -t * 0.4)),
    fbm(q + vec2(-t * 0.5 + 3.1, t * 0.6 + 1.4))
  );

  // Second domain warp layer driven by mids & bass.
  float warpStrength = 1.35 + mids * 0.65 * (1.0 - reduced) + bass * 0.35 * (1.0 - reduced);
  vec2 w2 = vec2(
    fbm(q + w1 * warpStrength + vec2(1.7, 9.2) + t * 0.35),
    fbm(q + w1 * warpStrength + vec2(8.3, 2.8) - t * 0.3)
  );

  float field = fbm(q + w2 * (1.2 + energy * 0.45 * (1.0 - reduced)));

  // Convert album palette to linear light for luminous color blending.
  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  // Deep velvety base tinted by the darkest cover color.
  vec3 col = c3 * (0.22 + bass * 0.14);

  // Blend the three primary silk currents smoothly across the warped field.
  float m0 = smoothstep(0.18, 0.72, field);
  float m1 = smoothstep(0.24, 0.82, length(w1));
  float m2 = smoothstep(0.20, 0.78, w2.y);

  col = mix(col, c0 * 1.15, m0 * 0.82);
  col = mix(col, c1 * 1.12, m1 * 0.65);
  col += c2 * pow(m2, 1.8) * (0.45 + mids * 0.45);

  // Specular caustic silk ridges illuminated by presence & air.
  float ridge = 1.0 - abs(field * 2.0 - 1.0);
  float caustic = pow(clamp(ridge, 0.0, 1.0), 6.0);
  float shimmer = pow(clamp(1.0 - abs(w2.x * 2.0 - 1.0), 0.0, 1.0), 8.0);
  vec3 highlightTint = mix(c0, c2, 0.5) + vec3(0.28);
  col += highlightTint * caustic * (0.14 + presence * 0.48 + air * 0.35);
  col += (c1 + vec3(0.32)) * shimmer * (0.06 + air * 0.36);

  // Warm cover-tinted central bloom on kick hits (replaces harsh white flash).
  float centerBloom = exp(-dist * dist * 2.4);
  col += (c0 * 0.75 + c2 * 0.35 + vec3(0.08)) * centerBloom * (0.08 + kick * 0.32 + kickImp * 0.25);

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
  float neb = fbm(p * 1.4 + vec2(u_time * 0.08, -u_time * 0.05));
  vec3 col = c3 * 0.24 + mix(c0, c1, neb) * (0.14 + bass * 0.12);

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
    float glow = exp(-d * (7.5 + fi * 0.9)) * (0.22 + amp * 0.55 + kick * 0.12);
    float core = exp(-d * (48.0 + fi * 6.0)) * (0.28 + amp * 0.85 + mids * 0.25);

    // Subtle iridescent horizontal shimmer along the silk edge.
    vec3 ribbonCol = i % 3 == 0 ? c0 : (i % 3 == 1 ? c1 : c2);
    ribbonCol = mix(ribbonCol, c2 + vec3(0.22), smoothstep(0.35, 0.95, amp) * 0.45);

    col += ribbonCol * glow * 0.72;
    col += (ribbonCol + vec3(0.28)) * core * 0.55;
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
    col += mix(c0, c2, 0.5) * moteGlow * 0.65 + vec3(0.25) * moteGlow * 0.25;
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
  float bgNoise = fbm(p * 1.8 + vec2(u_time * 0.14, -u_time * 0.11));
  vec3 col = c3 * 0.20 + mix(c0, c1, bgNoise) * (0.12 + bass * 0.12) * exp(-r * 1.1);

  float motion = 1.0 - reduced;
  // Organic plasma ripple around the halo circumference.
  vec2 dir = vec2(cos(angle), sin(angle));
  float plasma = fbm(dir * 2.2 + vec2(u_time * 0.28, -u_time * 0.22)) - 0.5;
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

  col += ringColor * outerHalo * (0.48 + energy * 0.55 + kick * 0.25);
  col += (ringColor + vec3(0.35)) * crispRing * (0.45 + spec * 0.85 + presence * 0.35);
  col += mix(c1, c2, 0.6) * ring2 * 0.55;

  // Expanding shockwave pulse on kick hits.
  if (reduced < 0.5) {
    float waveR = baseRadius + fract(u_time * 0.42) * 0.55;
    float shock = exp(-abs(r - waveR) * 34.0) * (1.0 - smoothstep(baseRadius, baseRadius + 0.55, waveR));
    col += (c0 + c2) * shock * kickImp * 0.55;

    // Subtle radial light rays on air/sparkle.
    float rays = pow(0.5 + 0.5 * sin(angle * 18.0 + u_time * 0.6), 4.0);
    float rayMask = smoothstep(baseRadius * 0.75, baseRadius + 0.12, r) * exp(-r * 2.1);
    col += (c2 + vec3(0.18)) * rays * rayMask * (0.06 + air * 0.38);
  }

  // Keep the interior softly grounded so centered lyrics remain effortlessly legible.
  float innerShade = smoothstep(baseRadius + 0.02, baseRadius * 0.42, r);
  col *= mix(1.0, 0.68, innerShade);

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

  vec3 c0 = toLinear(u_c0);
  vec3 c1 = toLinear(u_c1);
  vec3 c2 = toLinear(u_c2);
  vec3 c3 = toLinear(u_c3);

  float horizonY = 0.34;
  bool isReflection = uv.y < horizonY;
  float dy = abs(uv.y - horizonY);

  // Rippled reflection UV below the horizon line.
  vec2 sampleUv = uv;
  if (isReflection) {
    float rippleFreq = 32.0 + dy * 90.0;
    float rippleAmp = (0.004 + dy * 0.026) * (0.65 + bass * 0.55) * (1.0 - reduced);
    sampleUv.x += sin(dy * rippleFreq - u_time * 2.6 + uv.x * 8.0) * rippleAmp;
    sampleUv.y = horizonY + dy * 1.12;
  }

  // Atmospheric twilight sky & subtle aurora curtains above the horizon.
  vec2 skyP = vec2((sampleUv.x - 0.5) * aspect, sampleUv.y - horizonY);
  float aurora = fbm(vec2(skyP.x * 1.6 + u_time * 0.12, skyP.y * 2.4 - u_time * 0.08));
  float skyGrad = exp(-max(0.0, sampleUv.y - horizonY) * 2.6);
  vec3 col = c3 * (0.16 + skyGrad * 0.22);
  col += mix(c0, c1, aurora) * skyGrad * (0.28 + energy * 0.28);
  col += c2 * pow(aurora, 2.4) * smoothstep(0.0, 0.55, sampleUv.y - horizonY) * (0.12 + air * 0.26);

  // Mirrored frequency crest along the horizon (center = bass, edges = highs).
  float symX = abs(sampleUv.x - 0.5) * 2.0;
  float edgeFade = smoothstep(1.0, 0.72, symX);
  float motion = 1.0 - reduced;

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
    float crest = exp(-abs(hDelta) * (isReflection ? 38.0 : 85.0));

    col += layerCol * body * (0.28 + spec * 0.42);
    col += (layerCol + vec3(0.32)) * crest * (0.35 + spec * 0.75 + presence * 0.25);
  }

  // Luminous horizon seam line.
  float seam = exp(-dy * 110.0) * (0.35 + energy * 0.45 + kickImp * 0.35);
  col += (mix(c0, c2, 0.5) + vec3(0.35)) * seam * edgeFade;

  // Attenuate and cool the wet-glass reflection with distance from the horizon.
  if (isReflection) {
    float reflFade = exp(-dy * 3.8);
    float sheen = 0.85 + 0.15 * sin(dy * 160.0 - u_time * 3.2);
    col *= reflFade * 0.68 * sheen;
    col += c3 * 0.08 * (1.0 - reflFade);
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
