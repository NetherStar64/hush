/**
 * Damped harmonic oscillator spring (Fraktality spr algorithm, MIT).
 * Drives silky-smooth word lift, scale swell, glow, and interlude dots
 * without snapping or jittering on fast syllables.
 */
const SLEEP_OFFSET_SQ = (1 / 3840) ** 2;
const SLEEP_VEL_SQ = 1e-2 ** 2;
const EPS = 1e-5;
const TWO_PI = Math.PI * 2;

export class Spring {
  private d: number;
  private f: number;
  private g: number;
  private p: number;
  private v: number;

  constructor(
    startPosition: number,
    frequency: number,
    dampingRatio: number,
    goal?: number,
  ) {
    this.d = dampingRatio;
    this.f = frequency;
    this.g = goal ?? startPosition;
    this.p = startPosition;
    this.v = 0;
  }

  step(dt: number): number {
    const d = this.d;
    const f = this.f * TWO_PI;
    const g = this.g;
    let p = this.p;
    let v = this.v;

    if (d === 1) {
      const q = Math.exp(-f * dt);
      const w = dt * q;
      const c0 = q + w * f;
      const c2 = q - w * f;
      const c3 = w * f * f;
      const o = p - g;
      p = o * c0 + v * w + g;
      v = v * c2 - o * c3;
    } else if (d < 1) {
      const q = Math.exp(-d * f * dt);
      const c = Math.sqrt(1 - d * d);
      const i = Math.cos(dt * f * c);
      const j = Math.sin(dt * f * c);

      let z: number;
      if (c > EPS) {
        z = j / c;
      } else {
        const a = dt * f;
        z = a + (((a * a * c * c * c * c) / 20 - c * c) * a * a * a) / 6;
      }

      let y: number;
      if (f * c > EPS) {
        y = j / (f * c);
      } else {
        const b = f * c;
        y = dt + (((dt * dt * b * b * b * b) / 20 - b * b) * dt * dt * dt) / 6;
      }

      const o = p - g;
      p = (o * (i + z * d) + v * y) * q + g;
      v = (v * (i - z * d) - o * (z * f)) * q;
    } else {
      const c = Math.sqrt(d * d - 1);
      const r1 = -f * (d + c);
      const r2 = -f * (d - c);
      const ec1 = Math.exp(r1 * dt);
      const ec2 = Math.exp(r2 * dt);
      const o = p - g;
      const co2 = (v - o * r1) / (2 * f * c);
      const co1 = ec1 * (o - co2);
      p = co1 + co2 * ec2 + g;
      v = co1 * r1 + co2 * ec2 * r2;
    }

    this.p = p;
    this.v = v;
    return p;
  }

  canSleep(): boolean {
    if (this.v * this.v > SLEEP_VEL_SQ) return false;
    const offset = this.p - this.g;
    return offset * offset <= SLEEP_OFFSET_SQ;
  }

  get value(): number {
    return this.p;
  }

  setGoal(goal: number, snap = false): void {
    this.g = goal;
    if (snap) {
      this.p = goal;
      this.v = 0;
    }
  }
}
