/**
 * A phone draws the same world with fewer triangles and a smaller shadow. On its screen the two look alike,
 * and its graphics chip has a fraction of a computer's power.
 */
export const LIGHT = typeof window !== "undefined"
  && ("tmHost" in window || (window.matchMedia?.("(pointer: coarse)").matches === true && Math.min(screen.width, screen.height) < 600));
