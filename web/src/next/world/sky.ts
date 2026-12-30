/** The colour of the air around each bot. Plain maths, so the page can paint it before any 3D loads. */

export interface Sky {
  top: string;
  low: string;
  /** Opaque paper for the conversation, touched by the same colour. */
  paper: string;
}

function toLch(hex: string): [number, number, number] {
  const n = parseInt(/^#?([0-9a-f]{6})$/i.exec(hex.trim())?.[1] ?? "e65a24", 16);
  const lin = [n >> 16, (n >> 8) & 255, n & 255].map((v) => {
    const c = v / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  const [r, g, b] = lin;
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, Math.hypot(a, bb), Math.atan2(bb, a)];
}

function fromLch(L: number, C: number, h: number): string {
  const a = C * Math.cos(h);
  const b = C * Math.sin(h);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const out = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].map((v) => {
    const c = v <= 0.0031308 ? 12.92 * v : 1.055 * Math.max(0, v) ** (1 / 2.4) - 0.055;
    return Math.round(Math.min(1, Math.max(0, c)) * 255).toString(16).padStart(2, "0");
  });
  return `#${out.join("")}`;
}

/** After dark every colour is mixed into indigo, so a warm bot gets dusk and never brown. */
function night(L: number, C: number, h: number): string {
  const [a, b] = [Math.cos(4.9) * 0.62 + Math.cos(h) * 0.38, Math.sin(4.9) * 0.62 + Math.sin(h) * 0.38];
  return fromLch(L, C, Math.atan2(b, a));
}

/** Paper for a phone after dark: dusk in the bot's colour. Near-black paper made its bars look like holes. */
export function duskPaper(accent: string): string {
  const [, c, h] = toLch(accent);
  return night(0.252, 0.044 * Math.min(1, c / 0.12), h);
}

const MAX_CACHE = 64;
const cache = new Map<string, Sky>();

export function skyFor(accent: string, theme: "light" | "dark"): Sky {
  const key = `${accent}|${theme}`;
  const hit = cache.get(key);
  if (hit) return hit;
  const [, c, h] = toLch(accent);
  const k = Math.min(1, c / 0.12);
  const sky =
    theme === "light"
      ? { top: fromLch(0.875, 0.062 * k, h), low: fromLch(0.945, 0.034 * k, h), paper: fromLch(0.988, 0.006 * k, h) }
      : { top: night(0.17, 0.034 * k, h), low: night(0.312, 0.06 * k, h), paper: fromLch(0.205, 0.012 * k, h) };
  if (cache.size >= MAX_CACHE) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(key, sky);
  return sky;
}
