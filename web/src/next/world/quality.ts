/**
 * A phone draws the same world with fewer triangles and a smaller shadow. On its screen the two look alike,
 * and its graphics chip has a fraction of a computer's power.
 */
export const LIGHT = typeof window !== "undefined"
  && ("tmHost" in window || (window.matchMedia?.("(pointer: coarse)").matches === true && Math.min(screen.width, screen.height) < 600));

/**
 * How many refreshes one picture of the resting world lasts. Breathing and drifting move less than a pixel
 * at a time, so past about 90 pictures a second nobody sees more, and the rest is heat. Beside another app,
 * or text that is being written, about 60 do, and never more than every second refresh, so those keep most of the graphics card.
 * Flights, drags, hops and talk do not ask: they get every refresh.
 */
export function restEvery(refreshMs: number, alone: boolean): number {
  const hz = 1000 / refreshMs;
  return alone ? Math.max(1, Math.floor(hz / 90)) : Math.max(2, Math.floor(hz / 60));
}
