type QualityNavigator = Navigator & { connection?: { saveData?: boolean }; deviceMemory?: number };

function isConstrainedHardware(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as QualityNavigator;
  if (nav.connection?.saveData) return true;
  if (typeof nav.deviceMemory === "number" && nav.deviceMemory <= 2) return true;
  const cores = nav.hardwareConcurrency;
  return typeof cores === "number" && cores > 0 && cores <= 2;
}

/**
 * A phone or constrained device draws the same world with fewer triangles and a smaller shadow.
 * On its screen the two look alike, and its graphics chip has a fraction of a computer's power.
 */
export const LIGHT = typeof window !== "undefined"
  && ("tmHost" in window || (window.matchMedia?.("(pointer: coarse)").matches === true && Math.min(screen.width, screen.height) < 600) || isConstrainedHardware());

/**
 * How many refreshes one picture of the resting world lasts. Breathing and drifting move less than a pixel
 * at a time, so past about 90 pictures a second nobody sees more, and the rest is heat. Beside another app,
 * or text that is being written, about 60 do, and never more than every second refresh, so those keep most of the graphics card.
 * Flights, drags and hops do not ask: they get every refresh.
 * `late` says that refreshes are being missed, as when a local model has the graphics card. Then the page
 * gets about 15 ms between two pictures of the world, so typing and scrolling stay quick.
 */
export function restEvery(refreshMs: number, alone: boolean, late = false): number {
  const hz = 1000 / refreshMs;
  const every = alone ? Math.max(1, Math.floor(hz / 90)) : Math.max(2, Math.floor(hz / 60));
  return late ? Math.max(every, 1 + Math.ceil(14 / refreshMs)) : every;
}

/** Learns how long one refresh of this screen lasts, and whether they are being missed, from the frames themselves. */
export class RefreshClock {
  refresh = 16.7;
  late = false;
  private usual = 16.7;
  private tick = 0;

  reset() {
    this.tick = 0;
  }

  at(now: number) {
    const gap = now - this.tick;
    this.tick = now;
    if (gap <= 2 || gap >= 100) return;
    // A missed refresh is no slower screen: up goes seven times slower than down.
    if (gap < 40) this.refresh += (gap - this.refresh) * (gap < this.refresh ? 0.05 : 0.007);
    this.usual += (gap - this.usual) * 0.05;
    const over = this.usual / this.refresh;
    if (over > 1.7) this.late = true;
    else if (over < 1.3) this.late = false;
  }
}
