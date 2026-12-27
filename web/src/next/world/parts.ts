import type { BotShape } from "../store/types";

/** The characters of `ui/characters.tsx` as solid parts, on the same 48 unit grid. */
export type Tone = "body" | "shade" | "light" | "screen" | "cream" | "blush" | "smile";

export interface Part {
  tone: Tone;
  /** Filled outline. */
  d?: string;
  /** Extra outline around a fill, or the width of an open line. */
  line?: { d: string; w: number };
  dots?: readonly (readonly [x: number, y: number, rx: number, ry?: number])[];
  /** How far the shape swells, where 1 makes a strip round. */
  puff?: number;
  /** The most it may stand out, which leaves a flat face. */
  cap?: number;
  z?: number;
  /** Round when seen from above, like something turned on a lathe. 1 is as deep as it is wide. */
  turn?: number;
  /** Lies on whatever was added before it. */
  on?: boolean;
  moves?: "top" | "side" | "lids";
}

export interface Solid {
  parts: readonly Part[];
  ring?: boolean;
  /** Turning points of the moving parts. */
  top?: readonly [number, number];
  side?: readonly [number, number];
  /** The lowest point, which stands on the ground. */
  foot: number;
}

const rect = (x: number, y: number, w: number, h: number, r: number) =>
  `M${x + r} ${y}h${w - 2 * r}q${r} 0 ${r} ${r}v${h - 2 * r}q0 ${r} ${-r} ${r}h${2 * r - w}q${-r} 0 ${-r} ${-r}v${2 * r - h}q0 ${-r} ${r} ${-r}Z`;

export const SOLIDS: Record<BotShape, Solid> = {
  chad: {
    foot: 42.2,
    parts: [
      { tone: "body", d: "M18.7 24h10.6v4.4q2.9.7 2.9 4.8v3.8q0 5.3-5.3 5.3H21.1q-5.3 0-5.3-5.3V33.1q0-4.1 2.9-4.8Z", puff: 1.05, turn: 0.95 },
      { tone: "body", d: "M10.6 5.8h26.8q6.7 0 6.7 6.7v6.7q0 6.7-6.7 6.7H10.6q-6.7 0-6.7-6.7v-6.7q0-6.7 6.7-6.7Z", puff: 1.15, cap: 10 },
      { tone: "screen", d: rect(9.3, 8.7, 29.4, 14.3, 4.6), puff: 0.25, on: true },
    ],
  },
  lumi: {
    foot: 46, top: [24, 10],
    parts: [
      { tone: "light", line: { d: "M24 1.4v2.8M7 7.2l2.2 2.2M41 7.2l-2.2 2.2", w: 2.8 }, moves: "top" },
      { tone: "shade", d: rect(16.2, 36.6, 15.6, 5.3, 2.2), turn: 1 },
      { tone: "shade", d: rect(19.2, 41.4, 9.6, 4.6, 2.1), turn: 1 },
      { tone: "body", d: "M24 7.2c9 0 15.6 6.4 15.6 14.4 0 5.7-3.1 9-5.4 11.7-1.2 1.4-1.9 2.5-1.9 4.2H15.7c0-1.7-.7-2.8-1.9-4.2-2.3-2.7-5.4-6-5.4-11.7 0-8 6.6-14.4 15.6-14.4Z", turn: 1 },
    ],
  },
  pip: {
    foot: 45, top: [24, 18],
    parts: [
      { tone: "shade", line: { d: "M24 20V10", w: 2.8 }, moves: "top" },
      { tone: "light", d: "M24 12.4C18.6 12.9 13.6 9.7 13 2.8c6.6-.6 11 3 11 9.6Z", puff: 0.7, moves: "top", z: 0.6 },
      { tone: "shade", d: "M24 14c4.6.5 9.2-2 10-8C28.3 5.2 24 8.2 24 14Z", puff: 0.7, moves: "top", z: -0.6 },
      { tone: "body", d: "M24 16.5c9.2 0 16 6 16 14.2C40 39.2 33.4 45 24 45S8 39.2 8 30.7c0-8.2 6.8-14.2 16-14.2Z", turn: 0.96 },
    ],
  },
  nova: {
    foot: 43.4, top: [25, 10],
    parts: [
      { tone: "body", d: "M24 6.5l5.3 11.2 12.2 1.7-8.9 8.6 2.2 12.2L24 34.4 13.2 40.2l2.2-12.2-8.9-8.6 12.2-1.7Z", line: { d: "M24 6.5l5.3 11.2 12.2 1.7-8.9 8.6 2.2 12.2L24 34.4 13.2 40.2l2.2-12.2-8.9-8.6 12.2-1.7Z", w: 6.4 }, puff: 1.05 },
      { tone: "light", d: "M41.5 2.2c.6 3 1.7 4.1 4.6 4.6-2.9.5-4 1.6-4.6 4.6-.6-3-1.7-4.1-4.6-4.6 2.9-.5 4-1.6 4.6-4.6Z", moves: "top" },
      { tone: "light", dots: [[6.2, 8.2, 1.8]], puff: 1.4, moves: "top" },
    ],
  },
  bolt: {
    foot: 47, side: [24.5, 28],
    parts: [
      { tone: "light", d: "M26.4 28 16.8 39.4h6.3L20.4 47l11.8-11.6h-6.4L29.6 28Z", puff: 0.9, moves: "side" },
      { tone: "body", d: "M13.6 34C7.6 34 3 29.7 3 24.3c0-5 3.7-8.9 8.6-9.6C13.5 8.8 18.6 5 24.7 5c7 0 12.5 4.8 13.6 11.4 4 .9 6.7 4.2 6.7 8.4 0 5.2-4.2 9.2-9.7 9.2Z", puff: 1.15 },
    ],
  },
  hex: {
    foot: 46, top: [24, 9], side: [24, 33],
    parts: [
      { tone: "shade", line: { d: "M12 27.5 5 25M12 33.5H4M13 39l-6 3.8M36 27.5l7-2.5M36 33.5H44M35 39l6 3.8", w: 2.8 }, moves: "side" },
      { tone: "shade", line: { d: "M18.5 9.5C17.8 5.5 16 3.6 13 3M29.5 9.5c.7-4 2.5-5.9 5.5-6.5", w: 2.4 }, moves: "top" },
      { tone: "shade", d: "M24 5.5c7 0 12 4.6 12 11.2 0 6-5 9.3-12 9.3s-12-3.3-12-9.3c0-6.6 5-11.2 12-11.2Z", turn: 0.9 },
      { tone: "body", d: "M24 21c8.6 0 14.5 4.7 14.5 12S32.6 46 24 46 9.5 40.3 9.5 33 15.4 21 24 21Z", turn: 0.9 },
      { tone: "shade", line: { d: "M24 23v21.5", w: 1.6 }, dots: [[16.8, 31, 2.3], [31.2, 31, 2.3], [18.4, 38.6, 1.7], [29.6, 38.6, 1.7]], puff: 0.4, on: true },
      { tone: "cream", dots: [[18.8, 14.8, 3.9, 4.3], [29.2, 14.8, 3.9, 4.3]], puff: 0.5, on: true, moves: "lids" },
    ],
  },
  rex: {
    foot: 45.7, top: [24, 15],
    parts: [
      { tone: "shade", d: "M13 15.5 11.4 6.4 20 10ZM19.6 10.4 24 2l4.4 8.4ZM28 10l8.6-3.6L35 15.5Z", line: { d: "M13 15.5 11.4 6.4 20 10ZM19.6 10.4 24 2l4.4 8.4ZM28 10l8.6-3.6L35 15.5Z", w: 1.6 }, puff: 1.1, moves: "top" },
      { tone: "body", d: "M24 9.5c8.8 0 14.5 6 14.5 14.5v4.5c4.2-.2 6.7-2.6 7.3-6.3.2 9-2.7 14.9-7.3 17.6v2.4a2.8 2.8 0 0 1-2.8 2.8h-4.4a2.8 2.8 0 0 1-2.8-2.8h-9a2.8 2.8 0 0 1-2.8 2.8h-4.4a2.8 2.8 0 0 1-2.8-2.8V24c0-8.5 5.7-14.5 14.5-14.5Z", puff: 1.15 },
      { tone: "light", d: "M24 29.4c4.9 0 8 2.2 8 5.8 0 3.3-3.3 5.4-8 5.4s-8-2.1-8-5.4c0-3.6 3.1-5.8 8-5.8Z", puff: 0.2, on: true },
    ],
  },
  orb: {
    foot: 38.5, ring: true, side: [23.5, 23.5],
    parts: [
      { tone: "body", dots: [[23.5, 23.5, 15]], puff: 1.41 },
      { tone: "shade", dots: [[14.8, 14.6, 2.3], [31, 32, 1.7], [12.6, 29, 1.4]], puff: 0.3, on: true },
    ],
  },
  milo: {
    foot: 45, top: [24, 16], side: [36, 40],
    parts: [
      { tone: "shade", line: { d: "M34 40c6.5.8 10.6-1.8 10.4-5.8-.1-2.4-1.9-3.7-1.7-6", w: 4 }, z: -4, moves: "side" },
      { tone: "body", d: "M8.2 7.6c0-2.5 2.7-3.5 4.5-1.9l5.6 5.2c1.8-.5 3.7-.7 5.7-.7s3.9.2 5.7.7l5.6-5.2c1.8-1.6 4.5-.6 4.5 1.9V27.5C39.8 37.8 33.2 45 24 45S8.2 37.8 8.2 27.5Z", puff: 1.15 },
      { tone: "shade", d: "M22.3 30.5h3.4L24 32.6Z", line: { d: "M22.3 30.5h3.4L24 32.6Z", w: 1.2 }, puff: 0.7, on: true },
      { tone: "shade", d: "M11.3 10.6l4.5 2.4q-3 1.2-4.5 3.4ZM36.7 10.6l-4.5 2.4q3 1.2 4.5 3.4Z", puff: 0.3, on: true, moves: "top" },
      { tone: "shade", line: { d: "M13 31.5l-7-1.2M13 34.7 6.6 36.8M35 31.5l7-1.2M35 34.7l6.4 2.1", w: 1.1 }, z: 5 },
    ],
  },
  ink: {
    foot: 46.5, side: [24, 26],
    parts: [
      { tone: "body", line: { d: "M14 24C13 32 11 37 6.6 40.6M34 24C35 32 37 37 41.4 40.6", w: 7.2 }, z: -2, moves: "side" },
      { tone: "body", line: { d: "M20 26C20 34 19 39 15.6 42.8M28 26C28 34 29 39 32.4 42.8", w: 7.2 }, z: 5, moves: "side" },
      { tone: "body", d: "M24 3.5c10.3 0 17.2 7 17.2 16.5 0 8.6-6.6 13.6-17.2 13.6S6.8 28.6 6.8 20C6.8 10.5 13.7 3.5 24 3.5Z", turn: 0.95 },
    ],
  },
  cap: {
    foot: 45.5, top: [24, 26],
    parts: [
      { tone: "light", d: "M13.8 22h20.4c0 6.6 1.8 10.4 1.8 15.2 0 5-3.6 8.3-8 8.3h-8c-4.4 0-8-3.3-8-8.3 0-4.8 1.8-8.6 1.8-15.2Z", turn: 0.95 },
      { tone: "body", d: "M24 3.5c11.8 0 20.3 7.7 20.3 18.3 0 3-1.8 4.9-4.7 4.9H8.4c-2.9 0-4.7-1.9-4.7-4.9C3.7 11.2 12.2 3.5 24 3.5Z", turn: 1, moves: "top" },
      { tone: "light", dots: [[24, 11.5, 3.9], [12.2, 19, 3], [35.8, 19, 3]], puff: 0.3, on: true, moves: "top" },
    ],
  },
  fin: {
    foot: 45, top: [20, 13], side: [34, 30],
    parts: [
      { tone: "light", line: { d: "M20 15V8.6C20 5.6 17.8 3.8 14.8 4M20 8.6c0-3 2.2-4.8 5.2-4.6", w: 2.8 }, moves: "top" },
      { tone: "shade", d: "M33 32c5-3.7 6.6-7.4 6.2-12-3.4-.4-5.7-2.3-6.2-5.5 3.6-.5 6.2.6 7.8 3.2 1.3-2.8 3.5-4.2 6.7-4-.1 3.3-1.6 5.5-4.5 6.7.6 8-1.7 14.2-7.5 17.6Z", puff: 1.1, z: -2, moves: "side" },
      { tone: "body", d: "M20.5 14.5c10.8 0 18 6.4 18 15.3 0 9-7.5 15.2-18 15.2S2.5 38.8 2.5 29.8c0-8.9 7.2-15.3 18-15.3Z", turn: 0.86 },
      { tone: "light", d: "M5.6 37.4c3.4 4.6 8.8 7 14.9 7s11.5-2.4 14.9-7c-4.7 1.7-9.3 2.4-14.9 2.4s-10.2-.7-14.9-2.4Z", puff: 0.2, on: true },
    ],
  },
  dune: {
    foot: 46, top: [24, 7], side: [24, 24],
    parts: [
      { tone: "body", line: { d: "M19 27.5h-6.5c-2.5 0-4-1.5-4-4V18M29 24h6.5c2.5 0 4-1.5 4-4v-5.5", w: 6.6 }, moves: "side" },
      { tone: "body", d: "M24 6c6.3 0 10.3 4.3 10.3 10.5V38H13.7V16.5C13.7 10.3 17.7 6 24 6Z", turn: 0.95 },
      { tone: "shade", d: "M11 34.5h26c1 0 1.7.9 1.4 1.9l-2.1 7.6c-.3 1.2-1.4 2-2.6 2H14.3c-1.2 0-2.3-.8-2.6-2l-2.1-7.6c-.3-1 .4-1.9 1.4-1.9Z", turn: 1 },
      { tone: "light", dots: [[24, 2.9, 2.2], [20.6, 5.4, 2.2], [27.4, 5.4, 2.2]], puff: 1.4, moves: "top" },
      { tone: "shade", dots: [[24, 5.2, 1.5]], puff: 1.4, z: 1.6, moves: "top" },
    ],
  },
};
