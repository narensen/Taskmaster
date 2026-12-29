/**
 * Springs in Apple's two words: `damping` (1 settles without passing its place, less swings past it) and `response`
 * (how soon it gets there, in seconds). The computer app and the phone page move by these and by nothing else.
 */
export interface Feel { damping: number; response: number }

/** Things that arrive by themselves do not swing. Things that were thrown, pressed or sent do, a little. */
export const SOFT: Feel = { damping: 1, response: 0.38 };
export const QUICK: Feel = { damping: 1, response: 0.26 };
export const LIVELY: Feel = { damping: 0.74, response: 0.36 };

/** Where a spring that started `x0` from its place with speed `v0` is after `t` seconds, and how fast it goes. */
export function springAt(t: number, x0: number, v0: number, { damping, response }: Feel): [x: number, v: number] {
  const w = (2 * Math.PI) / response;
  if (damping >= 1) {
    const b = v0 + w * x0;
    const e = Math.exp(-w * t);
    return [(x0 + b * t) * e, (b - w * (x0 + b * t)) * e];
  }
  const d = w * Math.sqrt(1 - damping * damping);
  const s = damping * w;
  const b = (v0 + s * x0) / d;
  const e = Math.exp(-s * t);
  const c = Math.cos(d * t);
  const n = Math.sin(d * t);
  return [e * (x0 * c + b * n), e * ((b * d - s * x0) * c - (x0 * d + s * b) * n)];
}

/** A spring as a CSS curve from 0 to 1, so the compositor runs it and a busy page cannot make it stutter. */
export function curve(feel: Feel): { easing: string; duration: number } {
  let end = 0.05;
  for (let t = 0; t < 2; t += 0.01) {
    const [x, v] = springAt(t, 1, 0, feel);
    if (Math.abs(x) > 0.002 || Math.abs(v) > 0.04) end = t;
  }
  const n = 24;
  const stops = Array.from({ length: n + 1 }, (_, i) => (i === n ? 1 : i === 0 ? 0 : +(1 - springAt((end * i) / n, 1, 0, feel)[0]).toFixed(4)));
  return { easing: `linear(${stops.join(", ")})`, duration: Math.round(end * 1000) };
}

/** Where a throw comes to rest: Apple's own formula for a list that is let go. */
export const project = (velocity: number, rate = 0.998) => ((velocity / 1000) * rate) / (1 - rate);

/** Past an edge, more pull and less way. */
export const rubber = (over: number, size: number) => (over * size * 0.55) / (size + 0.55 * Math.abs(over));

/**
 * A value under a hand. `to` keeps the place and the speed it has at that moment, so it can be caught, thrown and
 * turned round at any time.
 */
export class Spring {
  value: number;
  velocity = 0;
  private frame = 0;
  private readonly draw: (value: number, velocity: number) => void;
  constructor(value: number, draw: (value: number, velocity: number) => void) {
    this.value = value;
    this.draw = draw;
  }
  /** Held: it is where the finger is. */
  hold(value: number, velocity = 0) {
    this.stop();
    this.value = value;
    this.velocity = velocity;
    this.draw(value, velocity);
  }
  to(target: number, feel: Feel, velocity = this.velocity, rest?: () => void) {
    this.stop();
    const from = this.value - target;
    let start = 0;
    const step = (now: number) => {
      start ||= now - 8;
      const [x, v] = springAt((now - start) / 1000, from, velocity, feel);
      const done = Math.abs(x) < 0.3 && Math.abs(v) < 8;
      this.value = done ? target : target + x;
      this.velocity = done ? 0 : v;
      this.frame = done ? 0 : requestAnimationFrame(step);
      this.draw(this.value, this.velocity);
      if (done) rest?.();
    };
    this.frame = requestAnimationFrame(step);
  }
  stop() {
    cancelAnimationFrame(this.frame);
    this.frame = 0;
  }
}

/** The speed of a finger over its last tenth of a second, in pixels a second. */
export class Speed {
  private seen: [at: number, t: number][] = [];
  add(at: number, t: number) {
    this.seen.push([at, t]);
    while (this.seen.length > 2 && t - this.seen[0]![1] > 100) this.seen.shift();
  }
  now(t: number) {
    const a = this.seen[0];
    const b = this.seen[this.seen.length - 1];
    // A finger that rested before it left did not throw.
    return !a || !b || b[1] <= a[1] || t - b[1] > 70 ? 0 : ((b[0] - a[0]) / (b[1] - a[1])) * 1000;
  }
}
