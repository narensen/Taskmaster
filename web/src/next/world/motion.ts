/** A damped spring. It keeps its speed when the target moves, so nothing ever snaps or restarts. */
export class Spring {
  v = 0;
  constructor(public x = 0, private readonly stiff = 120, private readonly damp = 14) {}

  step(to: number, dt: number) {
    // Small fixed steps stay stable after a slow frame.
    const n = Math.max(1, Math.ceil(dt / 0.008));
    const h = dt / n;
    for (let i = 0; i < n; i++) {
      this.v += ((to - this.x) * this.stiff - this.v * this.damp) * h;
      this.x += this.v * h;
    }
    return this.x;
  }

  set(x: number) {
    this.x = x;
    this.v = 0;
  }

  moving(to: number, eps = 0.004) {
    return Math.abs(to - this.x) > eps || Math.abs(this.v) > eps * 8;
  }
}
