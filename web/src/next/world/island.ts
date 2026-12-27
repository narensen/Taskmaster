import {
  CapsuleGeometry, Color, ConeGeometry, CylinderGeometry, LatheGeometry, OctahedronGeometry, SphereGeometry, TorusGeometry, Vector2,
  BufferAttribute, BufferGeometry,
} from "three";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";
import type { BotShape } from "../store/types";
import { LIGHT } from "./quality";

export const ISLAND_R = 2.5;

type Prop = "tree" | "pine" | "cactus" | "mushroom" | "crystal" | "rock" | "crater" | "tuft" | "flower" | "coral" | "lamp" | "crate" | "cloud" | "egg";

interface Land {
  ground: string;
  soil: string;
  deep: string;
  /** How much of the bot's own colour goes into the ground. */
  mix: number;
  props: readonly (readonly [Prop, number])[];
  sea?: string;
}

const LANDS: Record<BotShape, Land> = {
  chad: { ground: "#f3dcb8", soil: "#d98a56", deep: "#8f4a35", mix: 0.08, props: [["crate", 5], ["tuft", 7], ["lamp", 1], ["rock", 3]] },
  lumi: { ground: "#8fae7c", soil: "#b98a5a", deep: "#6d4a3a", mix: 0.1, props: [["lamp", 4], ["tuft", 9], ["flower", 5], ["tree", 1]] },
  pip: { ground: "#8ecb6b", soil: "#a8754a", deep: "#5f3e30", mix: 0.12, props: [["tree", 3], ["flower", 9], ["tuft", 9]] },
  nova: { ground: "#c9bdf0", soil: "#8576c4", deep: "#483f80", mix: 0.14, props: [["crystal", 7], ["rock", 3], ["tuft", 4]] },
  bolt: { ground: "#aebfd2", soil: "#74889f", deep: "#41506a", mix: 0.16, props: [["cloud", 4], ["rock", 6], ["pine", 2]] },
  hex: { ground: "#7fb46a", soil: "#93663f", deep: "#523626", mix: 0.08, props: [["tuft", 14], ["mushroom", 2], ["rock", 3], ["tree", 1]] },
  rex: { ground: "#a9c169", soil: "#b5794c", deep: "#653f33", mix: 0.1, props: [["pine", 4], ["egg", 3], ["rock", 4], ["tuft", 6]] },
  orb: { ground: "#cfcbd6", soil: "#9a94a8", deep: "#595468", mix: 0.16, props: [["crater", 6], ["rock", 5], ["crystal", 2]] },
  milo: { ground: "#a5cf8c", soil: "#c08a5c", deep: "#6f4a3c", mix: 0.08, props: [["tree", 2], ["tuft", 9], ["flower", 6]] },
  ink: { ground: "#f0ddae", soil: "#d1a873", deep: "#7b5a4c", mix: 0.05, props: [["coral", 7], ["rock", 4]], sea: "#58b9c9" },
  cap: { ground: "#7ea568", soil: "#86603f", deep: "#4a3228", mix: 0.08, props: [["mushroom", 7], ["tuft", 8], ["rock", 2]] },
  fin: { ground: "#f3e2b8", soil: "#d7ae78", deep: "#80604f", mix: 0.04, props: [["coral", 4], ["rock", 3], ["tuft", 3]], sea: "#4fa6dc" },
  dune: { ground: "#f0cd8c", soil: "#dd9a5b", deep: "#8f4e38", mix: 0.06, props: [["cactus", 4], ["rock", 5], ["tuft", 2]] },
};

function seeded(text: string) {
  let s = 2166136261;
  for (let i = 0; i < text.length; i++) s = Math.imul(s ^ text.charCodeAt(i), 16777619);
  return () => {
    s = Math.imul(s ^ (s >>> 15), 2246822507);
    s ^= s + Math.imul(s ^ (s >>> 7), 61);
    return ((s ^ (s >>> 14)) >>> 0) / 4294967296;
  };
}

type Paint = string | Color | ((x: number, y: number, z: number, out: Color) => void);

/** `sway` is how far a point moves in the wind. Below zero it is water. */
function paint(geo: BufferGeometry, color: Paint, sway: number | ((y: number) => number) = 0): BufferGeometry {
  const g = geo;
  g.deleteAttribute("uv");
  // Corners are shared, which keeps an island at a fifth of the points. All parts need an index to be joined.
  if (!g.index) {
    const count = g.getAttribute("position").count;
    const idx = count > 65535 ? new Uint32Array(count) : new Uint16Array(count);
    for (let i = 0; i < count; i++) idx[i] = i;
    g.setIndex(new BufferAttribute(idx, 1));
  }
  const c = new Color();
  if (typeof color !== "function") c.set(color);
  const p = g.getAttribute("position");
  const count = p.count;
  const data = new Float32Array(count * 3);
  const wind = new Float32Array(count);
  const dynamicColor = typeof color === "function";
  const dynamicSway = typeof sway === "function";
  for (let i = 0; i < count; i++) {
    if (dynamicColor) color(p.getX(i), p.getY(i), p.getZ(i), c);
    const j = i * 3;
    data[j] = c.r;
    data[j + 1] = c.g;
    data[j + 2] = c.b;
    wind[i] = dynamicSway ? sway(p.getY(i)) : sway;
  }
  g.setAttribute("color", new BufferAttribute(data, 3));
  g.setAttribute("sway", new BufferAttribute(wind, 1));
  return g;
}

/** The coast: how far the edge lies from a true circle at one angle. */
const coast = (a: number, phase: number, wob: number) =>
  1 + wob * (Math.sin(a * 2 + phase) * 0.5 + Math.sin(a * 3 - phase * 1.3) * 0.35 + Math.sin(a * 5 + phase * 2.1) * 0.15);

interface Slab { r: number; y: number; tall: number; phase: number; wob: number; color: Paint; drip?: number; rings?: number; rough?: number; sway?: number; around: number }

/** One layer of the island: a thick slab with a soft rim and an uneven coast. */
function slab({ r, y, tall, phase, wob, color, drip = 0, rings = 5, rough = 0, sway = 0, around }: Slab) {
  const line: Vector2[] = [];
  for (let i = 0; i < rings; i++) line.push(new Vector2((r * 0.93 * i) / rings, y));
  const lip = Math.min(0.17, tall * 0.42);
  for (let i = 0; i <= 8; i++) {
    const a = (i / 8) * Math.PI * 0.5;
    line.push(new Vector2(r * (0.93 + 0.07 * Math.sin(a)), y - lip * (1 - Math.cos(a))));
  }
  const rim = line.length;
  line.push(new Vector2(r * 0.996, y - tall * 0.62), new Vector2(r * 0.975, y - tall * 0.82), new Vector2(r * 0.93, y - tall * 0.95), new Vector2(r * 0.84, y - tall), new Vector2(0, y - tall));
  const geo = new LatheGeometry(line, around);
  // The outline runs from the top down, so its faces have to be turned to look outwards.
  const index = geo.getIndex()!;
  for (let i = 0; i < index.count; i += 3) {
    const a = index.getX(i);
    index.setX(i, index.getX(i + 1));
    index.setX(i + 1, a);
  }
  const p = geo.getAttribute("position") as BufferAttribute;
  const row = line.length;
  // LatheGeometry lays out vertices column-by-column; precompute each column's angle, coast scale, and drip factor once.
  const cols = around + 1;
  for (let col = 0; col < cols; col++) {
    const baseIdx = col * row;
    const sampleIdx = baseIdx + 1;
    const a = Math.atan2(p.getZ(sampleIdx), p.getX(sampleIdx));
    const baseK = coast(a, phase, wob);
    const dripFactor = drip ? drip * (0.5 + 0.5 * Math.sin(a * 12 + phase + 1.4 * Math.sin(a * 5))) : 0;
    for (let at = 0; at < row; at++) {
      const i = baseIdx + at;
      const x = p.getX(i);
      const h = p.getY(i);
      const z = p.getZ(i);
      let k = baseK;
      if (rough && at >= rim - 4) k += rough * (Math.sin(a * 9 + phase * 3 + h * 7) * 0.5 + Math.sin(a * 17 - h * 11) * 0.3);
      p.setX(i, x * k);
      p.setZ(i, z * k);
      // The turf hangs over the soil in soft, uneven tongues.
      if (dripFactor && at >= rim && at < row - 1) p.setY(i, h - dripFactor * (at === rim ? 0.6 : 1));
    }
  }
  geo.computeVertexNormals();
  closeSeam(geo, around * row, 1, row);
  return paint(geo, color, sway);
}

/** Where a round shape closes, each point exists twice. Both get the same normal, or a line shows. */
function closeSeam(geo: BufferGeometry, apart: number, step: number, count: number) {
  const n = geo.getAttribute("normal") as BufferAttribute;
  for (let k = 0; k < count; k++) {
    const i = k * step;
    const j = i + apart;
    const [x, y, z] = [n.getX(i) + n.getX(j), n.getY(i) + n.getY(j), n.getZ(i) + n.getZ(j)];
    const l = Math.hypot(x, y, z) || 1;
    n.setXYZ(i, x / l, y / l, z / l);
    n.setXYZ(j, x / l, y / l, z / l);
  }
}

/** Anything that grows bends more the higher it is. */
const bend = (much: number) => (y: number) => Math.max(0, y) * much;

/** A soft cone with a rounded hem. */
function skirt(w: number, t: number) {
  const line = [[0, -t * 0.42], [w * 0.8, -t * 0.46], [w * 0.97, -t * 0.42], [w, -t * 0.34], [w * 0.93, -t * 0.24], [w * 0.55, t * 0.14], [w * 0.2, t * 0.46], [w * 0.07, t * 0.54], [0, t * 0.56]];
  return new LatheGeometry(line.map(([x, y]) => new Vector2(x, y)), 28);
}

/** A stone with soft, uneven faces. */
function boulder(s: number, f: number) {
  const g = new SphereGeometry(s, 22, 15);
  const p = g.getAttribute("position") as BufferAttribute;
  for (let i = 0; i < p.count; i++) {
    const [x, y, z] = [p.getX(i) / s, p.getY(i) / s, p.getZ(i) / s];
    const k = 1 + 0.13 * Math.sin(x * 3.1 + f) + 0.1 * Math.sin(y * 4.3 + f * 2) + 0.1 * Math.sin(z * 3.7 - f) + 0.03 * Math.sin(x * 9 - y * 8 + f);
    p.setXYZ(i, p.getX(i) * k * 1.25, p.getY(i) * k * 0.82, p.getZ(i) * k);
  }
  g.computeVertexNormals();
  closeSeam(g, 22, 23, 16);
  return g;
}

function build(kind: Prop, r: () => number, accent: Color): BufferGeometry[] {
  const wind = kind === "tree" || kind === "pine" ? 0.05 : kind === "tuft" ? 0.32 : kind === "flower" ? 0.24 : kind === "coral" ? 0.12 : 0;
  const at = (g: BufferGeometry, x: number, y: number, z: number, c: string | Color) => paint(g.translate(x, y, z), c, wind ? bend(wind) : 0);
  const green = ["#5f9e52", "#74b25c", "#4d8a5b"][(r() * 3) | 0]!;
  switch (kind) {
    case "tree": {
      const h = 0.4 + r() * 0.25;
      return [
        at(new CylinderGeometry(0.06, 0.09, h, 10), 0, h / 2, 0, "#8a5b3d"),
        at(new SphereGeometry(0.33, 24, 18), 0, h + 0.2, 0, green),
        at(new SphereGeometry(0.24, 20, 16), 0.21, h + 0.07, 0.1, green),
        at(new SphereGeometry(0.21, 20, 16), -0.21, h + 0.1, 0.05, green),
        at(new SphereGeometry(0.2, 20, 16), 0.04, h + 0.42, 0.04, new Color(green).lerp(new Color("#ffffff"), 0.12)),
        ...(r() > 0.5 ? [[0.16, 0.28, 0.27], [-0.13, 0.1, 0.27], [0.27, 0.06, 0.28]].map(([x, y, z]) => at(new SphereGeometry(0.042, 10, 8), x!, h + y!, z!, accent)) : []),
      ];
    }
    case "pine":
      return [
        at(new CylinderGeometry(0.05, 0.07, 0.25, 8), 0, 0.12, 0, "#7b4f38"),
        ...[[0.35, 0.44, 0.42], [0.28, 0.4, 0.68], [0.2, 0.36, 0.92]].map(([w, t, y], i) => at(skirt(w!, t!), 0, y!, 0, new Color(green).lerp(new Color("#ffffff"), i * 0.05))),
      ];
    case "cactus": {
      const c = "#5da06c";
      const h = 0.45 + r() * 0.35;
      return [
        at(new CapsuleGeometry(0.12, h, 6, 12), 0, h / 2, 0, c),
        at(new CapsuleGeometry(0.065, 0.16, 5, 10).rotateZ(Math.PI / 2), 0.17, h * 0.5, 0, c),
        at(new CapsuleGeometry(0.065, 0.2, 5, 10), 0.27, h * 0.5 + 0.12, 0, c),
        at(new SphereGeometry(0.05, 8, 8), 0, h + 0.13, 0, accent),
      ];
    }
    case "mushroom": {
      const s = 0.6 + r() * 0.9;
      const c = accent.clone().lerp(new Color("#d8443a"), r() * 0.6);
      return [
        at(new CylinderGeometry(0.06 * s, 0.09 * s, 0.32 * s, 12), 0, 0.16 * s, 0, "#fbf0dc"),
        at(new SphereGeometry(0.24 * s, 20, 10, 0, Math.PI * 2, 0, Math.PI / 1.8).scale(1, 0.8, 1), 0, 0.28 * s, 0, c),
        at(new SphereGeometry(0.045 * s, 8, 8), 0.1 * s, 0.44 * s, 0.09 * s, "#fff6e4"),
        at(new SphereGeometry(0.035 * s, 8, 8), -0.1 * s, 0.42 * s, 0.11 * s, "#fff6e4"),
      ];
    }
    case "crystal": {
      const s = 0.5 + r() * 0.9;
      const c = accent.clone().lerp(new Color("#ffffff"), 0.35 + r() * 0.3);
      return [
        at(new OctahedronGeometry(0.17 * s).scale(1, 2.3, 1).rotateZ(0.14), 0, 0.3 * s, 0, c),
        at(new OctahedronGeometry(0.11 * s).scale(1, 2, 1).rotateZ(-0.5), 0.16 * s, 0.14 * s, 0.03, c),
      ];
    }
    case "rock": {
      const s = 0.1 + r() * 0.15;
      const smooth = boulder(s, r() * 9);
      const stone = new Color("#a79c95").lerp(accent, 0.06);
      return [
        at(smooth, 0, s * 0.42, 0, stone),
        ...(s > 0.17 ? [at(new SphereGeometry(s * 0.34, 14, 10), s * 1.35, s * 0.18, s * 0.5, stone)] : []),
      ];
    }
    case "crater": {
      const s = 0.13 + r() * 0.2;
      return [
        at(new TorusGeometry(s, 0.05, 14, 40).scale(1, 1, 0.7).rotateX(Math.PI / 2), 0, 0, 0, "#c3bccf"),
        at(new CylinderGeometry(s, s, 0.012, 40), 0, 0, 0, "#9d95ad"),
      ];
    }
    case "tuft":
      return [[-0.62, 0.13], [-0.25, 0.2], [0.12, 0.25], [0.45, 0.18], [0.75, 0.12]].map(([a, t], i) =>
        at(new ConeGeometry(0.024, t!, 7).translate(0, t! / 2, 0).rotateZ(-a!), a! * 0.05, 0, (i % 2) * 0.03, new Color(green).lerp(new Color("#d8f09a"), 0.12 + i * 0.05)));
    case "flower": {
      const c = r() > 0.45 ? accent.clone().lerp(new Color("#ffffff"), 0.35) : new Color("#fff3d6");
      return [
        at(new CylinderGeometry(0.012, 0.012, 0.18, 6), 0, 0.09, 0, "#5f9e52"),
        ...[0, 1, 2, 3, 4].map((i) => at(new SphereGeometry(0.04, 12, 10).scale(1, 0.55, 1), Math.cos(i * 1.257) * 0.045, 0.19, Math.sin(i * 1.257) * 0.045, c)),
        at(new SphereGeometry(0.03, 8, 8), 0, 0.205, 0, "#f3b53f"),
      ];
    }
    case "coral": {
      const c = r() > 0.5 ? accent.clone().lerp(new Color("#ff9e8a"), 0.5) : new Color("#f2a65e");
      return [
        at(new CapsuleGeometry(0.055, 0.34, 5, 10), 0, 0.2, 0, c),
        at(new CapsuleGeometry(0.045, 0.24, 5, 10).rotateZ(-0.6), 0.11, 0.3, 0, c),
        at(new CapsuleGeometry(0.04, 0.2, 5, 10).rotateZ(0.7), -0.1, 0.24, 0.02, c),
      ];
    }
    case "lamp":
      return [
        at(new CylinderGeometry(0.03, 0.05, 0.9, 10), 0, 0.45, 0, "#5b4a44"),
        at(new SphereGeometry(0.12, 16, 12), 0, 0.98, 0, "#ffe3a1"),
        at(new ConeGeometry(0.15, 0.1, 16), 0, 1.09, 0, "#5b4a44"),
      ];
    case "crate": {
      const s = 0.2 + r() * 0.16;
      const c = r() > 0.55 ? accent : new Color(r() > 0.5 ? "#c98d5b" : "#f7ead2");
      const turn = r() * 1.5;
      const band = new Color(c).lerp(new Color("#3a2118"), 0.28);
      return [
        at(new RoundedBoxGeometry(s, s, s, 4, s * 0.12).rotateY(turn), 0, s / 2, 0, c),
        ...[0.2, 0.8].map((h) => at(new RoundedBoxGeometry(s * 1.05, s * 0.11, s * 1.05, 2, s * 0.04).rotateY(turn), 0, s * h, 0, band)),
      ];
    }
    case "cloud":
      return [[0, 0.2, 0.17], [0.19, 0.17, 0.13], [-0.18, 0.16, 0.12]].map(([x, y, s]) => at(new SphereGeometry(s, 16, 12), x!, y! + 0.02, 0, "#f6f8fc"));
    case "egg":
      return [at(new SphereGeometry(0.12, 16, 12).scale(1, 1.3, 1), 0, 0.14, 0, r() > 0.5 ? accent.clone().lerp(new Color("#fff"), 0.55) : "#fbf0dc")];
  }
}

/** Where the desk stands. Nothing grows there, or in front of the bot. */
export const DESK = { x: 1.15, z: 0.3, yaw: -0.5 } as const;

let cachedStaticDesk: BufferGeometry | null = null;
let cachedAccentDesk: BufferGeometry | null = null;

function staticDeskGeo(): BufferGeometry {
  if (cachedStaticDesk) return cachedStaticDesk;
  const wood = new Color("#cf9560");
  const parts: BufferGeometry[] = [
    paint(new RoundedBoxGeometry(1.04, 0.085, 0.64, 4, 0.04).translate(0, 0.62, 0), wood),
    paint(new RoundedBoxGeometry(0.9, 0.07, 0.05, 2, 0.02).translate(0, 0.55, -0.24), "#b57c4b"),
    ...[-0.43, 0.43].flatMap((x) => [-0.23, 0.23].map((z) => paint(new CylinderGeometry(0.04, 0.026, 0.6, 14).translate(x, 0.3, z), "#a86e45"))),
    paint(new RoundedBoxGeometry(0.76, 0.52, 0.08, 5, 0.04).translate(0.02, 1.05, -0.1), "#fbf4e8"),
    paint(new RoundedBoxGeometry(0.34, 0.26, 0.09, 4, 0.04).translate(0.02, 1.02, -0.15), "#e6d9c5"),
    paint(new CylinderGeometry(0.04, 0.055, 0.16, 16).translate(0.02, 0.74, -0.12), "#e6d9c5"),
    paint(new CylinderGeometry(0.14, 0.15, 0.022, 28).translate(0.02, 0.672, -0.1), "#efe4d2"),
    paint(new RoundedBoxGeometry(0.46, 0.03, 0.17, 3, 0.014).translate(-0.02, 0.68, 0.17), "#f3e9d9"),
    // Three rows of keys (except the bottom-right accent key).
    ...[0, 1, 2].flatMap((k) =>
      Array.from({ length: 9 }, (_, i) =>
        i === 8 && k === 2 ? null : paint(new RoundedBoxGeometry(0.038, 0.016, 0.036, 1, 0.006).translate(-0.21 + i * 0.047, 0.7, 0.12 + k * 0.048), "#fffaf0"),
      ).filter((g): g is BufferGeometry => g !== null),
    ),
  ];
  for (const g of parts) g.rotateY(DESK.yaw).translate(DESK.x, 0, DESK.z);
  cachedStaticDesk = mergeGeometries(parts, false)!;
  for (const g of parts) g.dispose();
  return cachedStaticDesk;
}

function accentDeskGeo(accent: Color): BufferGeometry {
  if (!cachedAccentDesk) {
    const parts: BufferGeometry[] = [
      paint(new RoundedBoxGeometry(0.038, 0.016, 0.036, 1, 0.006).translate(-0.21 + 8 * 0.047, 0.7, 0.12 + 2 * 0.048), "#ffffff"),
      paint(new LatheGeometry([[0, 0], [0.045, 0], [0.052, 0.012], [0.054, 0.11], [0.046, 0.112], [0.043, 0.03], [0, 0.026]].map(([x, y]) => new Vector2(x, y)), 24).translate(0.4, 0.665, 0.14), "#ffffff"),
      paint(new TorusGeometry(0.03, 0.009, 8, 18).translate(0.462, 0.725, 0.14), "#ffffff"),
    ];
    for (const g of parts) g.rotateY(DESK.yaw).translate(DESK.x, 0, DESK.z);
    cachedAccentDesk = mergeGeometries(parts, false)!;
    for (const g of parts) g.dispose();
  }
  const copy = cachedAccentDesk.clone();
  const col = copy.getAttribute("color") as BufferAttribute;
  const arr = col.array as Float32Array;
  for (let i = 0; i < arr.length; i += 3) {
    arr[i] = accent.r;
    arr[i + 1] = accent.g;
    arr[i + 2] = accent.b;
  }
  return copy;
}

function clear(x: number, z: number, r: number) {
  if (Math.hypot(x + 0.35, z) < 1.05 + r) return false;
  if (Math.hypot(x - DESK.x, z - DESK.z) < 0.85 + r) return false;
  // Keep the view of the bot open, and the front edge free for the day's lanterns.
  return !(z > 0.5 && Math.hypot(x, z) + r > 1.72);
}

export interface RawIslandMesh {
  position: Float32Array;
  normal: Float32Array;
  color: Float32Array;
  sway: Float32Array;
  index: Uint16Array | Uint32Array;
}

export interface RawIsland {
  land: RawIslandMesh;
  drift: RawIslandMesh;
  front: number;
  shorePhase: number;
  shoreWob: number;
}

export interface Built { land: BufferGeometry; drift: BufferGeometry; edge: (day: number) => [number, number] }

function toRawIslandMesh(geo: BufferGeometry): RawIslandMesh {
  return {
    position: geo.getAttribute("position").array as Float32Array,
    normal: geo.getAttribute("normal").array as Float32Array,
    color: geo.getAttribute("color").array as Float32Array,
    sway: geo.getAttribute("sway").array as Float32Array,
    index: geo.getIndex()!.array as Uint16Array | Uint32Array,
  };
}

function fromRawIslandMesh(raw: RawIslandMesh): BufferGeometry {
  const geo = new BufferGeometry();
  geo.setAttribute("position", new BufferAttribute(raw.position, 3));
  geo.setAttribute("normal", new BufferAttribute(raw.normal, 3));
  geo.setAttribute("color", new BufferAttribute(raw.color, 3));
  geo.setAttribute("sway", new BufferAttribute(raw.sway, 1));
  geo.setIndex(new BufferAttribute(raw.index, 1));
  geo.computeBoundingSphere();
  return geo;
}

export function islandFromRaw(raw: RawIsland): Built {
  const { front, shorePhase, shoreWob } = raw;
  return {
    land: fromRawIslandMesh(raw.land),
    drift: fromRawIslandMesh(raw.drift),
    // Midnight on the left, midnight on the right, along the real coast.
    edge: (day) => {
      const a = Math.PI * (0.97 - day * 0.94);
      const d = front * coast(a, shorePhase, shoreWob);
      return [Math.cos(a) * d, Math.sin(a) * d];
    },
  };
}

function buildIslandCore(shape: BotShape, accentHex: string, id: string, light: boolean) {
  const around = light ? 72 : 120;
  const land = LANDS[shape];
  const r = seeded(id + shape);
  const accent = new Color(accentHex);
  const tint = (hex: string, k = land.mix) => new Color(hex).lerp(accent, k);
  const phase = r() * 6;
  const list: BufferGeometry[] = [];

  const reach = land.sea ? ISLAND_R * 0.72 : ISLAND_R * 0.86;
  const taken: [number, number, number][] = [];
  for (const [kind, count] of land.props) {
    const wide = kind === "tree" || kind === "pine" || kind === "cloud" ? 0.36 : kind === "tuft" || kind === "flower" ? 0.08 : 0.22;
    for (let i = 0; i < count; i++) {
      for (let attempt = 0; attempt < 30; attempt++) {
        const a = r() * Math.PI * 2;
        const d = Math.sqrt(r()) * (reach - wide * 0.5);
        const [x, z] = [Math.cos(a) * d, Math.sin(a) * d];
        const tall = kind === "tree" || kind === "pine" || kind === "lamp" || kind === "cactus" || kind === "crystal";
        if ((tall && z > 0) || (wide > 0.1 && z > 0.3 && Math.abs(x + 0.35) < 1.15) || !clear(x, z, wide) || taken.some(([tx, tz, tr]) => Math.hypot(x - tx, z - tz) < tr + wide)) continue;
        taken.push([x, z, wide]);
        const turn = r() * 6.28;
        for (const g of build(kind, r, accent)) list.push(g.rotateY(kind === "crate" ? 0 : turn).translate(x, 0, z));
        break;
      }
    }
  }

  // The desk the bot works at.
  const cos = Math.cos(DESK.yaw);
  const sin = Math.sin(DESK.yaw);
  const onDesk = (x: number, z: number): [number, number] => [DESK.x + x * cos + z * sin, DESK.z - x * sin + z * cos];
  list.push(staticDeskGeo().clone(), accentDeskGeo(accent));

  // The ground is darker where something stands on it, and drifts a little in colour.
  const feet = [-0.43, 0.43].flatMap((x) => [-0.23, 0.23].map((z) => onDesk(x, z)));
  const takenCheck = taken.map(([tx, tz, w]) => {
    const rad = w * 1.5 + 0.05;
    return [tx, tz, rad, rad * rad, w > 0.1 ? 0.75 : 0.32] as const;
  });
  const base = tint(land.ground);
  const deepTone = base.clone().multiplyScalar(0.72).lerp(accent, 0.05);
  const pale = base.clone().lerp(new Color("#ffffff"), 0.16);
  const ground: Paint = (x, _y, z, out) => {
    let dark = 0;
    for (let i = 0; i < takenCheck.length; i++) {
      const [tx, tz, rad, rad2, strength] = takenCheck[i]!;
      const dx = x - tx;
      const dz = z - tz;
      const d2 = dx * dx + dz * dz;
      if (d2 < rad2) {
        const t = 1 - Math.sqrt(d2) / rad;
        const v = t * t * strength;
        if (v > dark) dark = v;
      }
    }
    for (let i = 0; i < feet.length; i++) {
      const [fx, fz] = feet[i]!;
      const dx = x - fx;
      const dz = z - fz;
      const d2 = dx * dx + dz * dz;
      if (d2 < 0.0324) {
        const t = 1 - Math.sqrt(d2) / 0.18;
        const v = t * t * 0.6;
        if (v > dark) dark = v;
      }
    }
    const ddx = x - DESK.x;
    const ddz = z - DESK.z;
    const dd2 = ddx * ddx + ddz * ddz;
    if (dd2 < 0.64) {
      const t = 1 - Math.sqrt(dd2) / 0.8;
      const v = t * t * 0.32;
      if (v > dark) dark = v;
    }
    const drift = Math.sin(x * 1.9 + phase) * Math.sin(z * 2.3 - phase) + 0.5 * Math.sin(x * 4.1 - z * 3.3 + phase * 2);
    out.copy(base).lerp(pale, Math.max(0, drift) * 0.5).lerp(deepTone, Math.max(0, -drift) * 0.14).lerp(deepTone, dark);
  };
  const soil = tint(land.soil);
  const deep = tint(land.deep, land.mix * 0.7);
  const lower = (from: Color, to: Color, y0: number, y1: number): Paint => (_x, y, _z, out) => { out.copy(from).lerp(to, Math.min(1, Math.max(0, (y0 - y) / (y0 - y1)))); };
  const seaside = tint(land.ground).lerp(new Color("#ffffff"), 0.55);

  if (land.sea) {
    const sea = tint(land.sea, 0.06);
    const shoal = sea.clone().lerp(new Color("#ffffff"), 0.4);
    const inner = ISLAND_R * 0.8;
    // Paler over the sand, with a line of foam where it meets the shore.
    list.push(slab({ r: ISLAND_R, y: -0.09, tall: 0.42, phase, wob: 0.05, rings: 34, sway: -1, around, color: (x, _y, z, out) => {
      const edge = Math.hypot(x, z) / (inner * coast(Math.atan2(z, x), phase + 1, 0.06));
      out.copy(sea).lerp(shoal, Math.max(0, 1 - Math.abs(edge - 1) * 4.5)).lerp(seaside, Math.max(0, 1 - Math.abs(edge - 1.035) * 32));
    } }));
    list.push(slab({ r: inner, y: 0, tall: 0.3, phase: phase + 1, wob: 0.06, rings: 26, around, color: ground }));
  } else list.push(slab({ r: ISLAND_R, y: 0, tall: 0.3, phase, wob: 0.05, rings: 32, drip: 0.2, around, color: ground }));
  list.push(slab({ r: ISLAND_R * 0.945, y: -0.26, tall: 0.56, phase, wob: 0.055, rough: 0.012, around, color: lower(soil, soil.clone().lerp(deep, 0.4), -0.35, -0.85) }));
  list.push(slab({ r: ISLAND_R * 0.76, y: -0.74, tall: 0.5, phase: phase + 0.5, wob: 0.08, rough: 0.03, around, color: lower(soil.clone().lerp(deep, 0.55), deep, -0.75, -1.25) }));
  list.push(slab({ r: ISLAND_R * 0.52, y: -1.16, tall: 0.42, phase: phase + 1.2, wob: 0.11, rough: 0.045, around, color: lower(deep, deep.clone().multiplyScalar(0.8), -1.2, -1.6) }));
  list.push(slab({ r: ISLAND_R * 0.27, y: -1.5, tall: 0.36, phase: phase + 2, wob: 0.14, rough: 0.06, around, color: deep.clone().multiplyScalar(0.78) }));

  // Stones that came loose and float along underneath.
  const loose: BufferGeometry[] = [];
  for (let i = 0; i < 6; i++) {
    const a = phase + i * 1.05;
    const s = 0.05 + r() * 0.09;
    const g = boulder(s, r() * 9).rotateZ(r() - 0.5);
    loose.push(paint(g.translate(Math.cos(a) * (1.75 + r() * 0.5), -0.95 - r() * 0.6, Math.sin(a) * (1.75 + r() * 0.5)), i % 2 ? soil : deep));
  }

  const join = (parts: BufferGeometry[]) => {
    const merged = mergeGeometries(parts, false)!;
    for (const g of parts) g.dispose();
    merged.computeBoundingSphere();
    return merged;
  };
  const front = (land.sea ? ISLAND_R * 0.8 : ISLAND_R) * 0.885;
  const [shorePhase, shoreWob] = land.sea ? [phase + 1, 0.06] : [phase, 0.05];
  return { landGeo: join(list), driftGeo: join(loose), front, shorePhase, shoreWob };
}

/** Builds transferable typed arrays for a Web Worker without touching the main thread. */
export function buildIslandRaw(shape: BotShape, accentHex: string, id: string, light = LIGHT): RawIsland {
  const { landGeo, driftGeo, front, shorePhase, shoreWob } = buildIslandCore(shape, accentHex, id, light);
  return {
    land: toRawIslandMesh(landGeo),
    drift: toRawIslandMesh(driftGeo),
    front,
    shorePhase,
    shoreWob,
  };
}

/** The whole island is one mesh with painted corners, so it costs one draw. Built once per bot. */
export function buildIsland(shape: BotShape, accentHex: string, id: string, light = LIGHT): Built {
  const { landGeo, driftGeo, front, shorePhase, shoreWob } = buildIslandCore(shape, accentHex, id, light);
  return {
    land: landGeo,
    drift: driftGeo,
    // Midnight on the left, midnight on the right, along the real coast.
    edge: (day) => {
      const a = Math.PI * (0.97 - day * 0.94);
      const d = front * coast(a, shorePhase, shoreWob);
      return [Math.cos(a) * d, Math.sin(a) * d];
    },
  };
}
