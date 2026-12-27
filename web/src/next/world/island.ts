import {
  CapsuleGeometry, Color, ConeGeometry, CylinderGeometry, IcosahedronGeometry, LatheGeometry, OctahedronGeometry, SphereGeometry, TorusGeometry, Vector2,
  BufferAttribute, type BufferGeometry,
} from "three";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";
import type { BotShape } from "../store/types";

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

function paint(geo: BufferGeometry, hex: string | Color): BufferGeometry {
  const g = geo.index ? geo.toNonIndexed() : geo;
  g.deleteAttribute("uv");
  const c = new Color(hex);
  const n = g.getAttribute("position").count;
  const data = new Float32Array(n * 3);
  for (let i = 0; i < n; i++) data.set([c.r, c.g, c.b], i * 3);
  g.setAttribute("color", new BufferAttribute(data, 3));
  return g;
}

/** One layer of the island: a thick slab with a soft rim and an uneven coast. */
function slab(r: number, y: number, tall: number, phase: number, wob: number, color: string | Color) {
  const line: Vector2[] = [];
  for (let i = 0; i <= 8; i++) line.push(new Vector2((r * 0.9 * i) / 8, y));
  for (let i = 1; i <= 6; i++) {
    const a = (i / 6) * Math.PI * 0.5;
    line.push(new Vector2(r * (0.9 + 0.1 * Math.sin(a)), y - 0.16 * (1 - Math.cos(a))));
  }
  line.push(new Vector2(r * 0.985, y - tall * 0.6), new Vector2(r * 0.93, y - tall * 0.86), new Vector2(r * 0.82, y - tall), new Vector2(0, y - tall));
  const geo = new LatheGeometry(line.reverse(), 72);
  const p = geo.getAttribute("position") as BufferAttribute;
  for (let i = 0; i < p.count; i++) {
    const x = p.getX(i);
    const z = p.getZ(i);
    const a = Math.atan2(z, x);
    const k = 1 + wob * (Math.sin(a * 3 + phase) * 0.6 + Math.sin(a * 5 - phase * 1.7) * 0.4);
    p.setX(i, x * k);
    p.setZ(i, z * k);
  }
  geo.computeVertexNormals();
  // The seam of the lathe has two copies of each point. Give both the same normal.
  const nn = geo.getAttribute("normal") as BufferAttribute;
  const row = line.length;
  for (let i = 0; i < row; i++) {
    const j = 72 * row + i;
    const v = [nn.getX(i) + nn.getX(j), nn.getY(i) + nn.getY(j), nn.getZ(i) + nn.getZ(j)] as const;
    const l = Math.hypot(...v) || 1;
    nn.setXYZ(i, v[0] / l, v[1] / l, v[2] / l);
    nn.setXYZ(j, v[0] / l, v[1] / l, v[2] / l);
  }
  return paint(geo, color);
}

function build(kind: Prop, r: () => number, accent: Color): BufferGeometry[] {
  const at = (g: BufferGeometry, x: number, y: number, z: number, c: string | Color) => paint(g.translate(x, y, z), c);
  const green = ["#5f9e52", "#74b25c", "#4d8a5b"][(r() * 3) | 0]!;
  switch (kind) {
    case "tree": {
      const h = 0.4 + r() * 0.25;
      return [
        at(new CylinderGeometry(0.06, 0.09, h, 10), 0, h / 2, 0, "#8a5b3d"),
        at(new SphereGeometry(0.34, 18, 14), 0, h + 0.2, 0, green),
        at(new SphereGeometry(0.23, 16, 12), 0.2, h + 0.06, 0.1, green),
        at(new SphereGeometry(0.2, 16, 12), -0.2, h + 0.1, 0.04, green),
      ];
    }
    case "pine":
      return [
        at(new CylinderGeometry(0.05, 0.07, 0.25, 8), 0, 0.12, 0, "#7b4f38"),
        at(new ConeGeometry(0.34, 0.5, 14), 0, 0.45, 0, green),
        at(new ConeGeometry(0.27, 0.44, 14), 0, 0.72, 0, green),
        at(new ConeGeometry(0.19, 0.38, 14), 0, 0.98, 0, green),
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
      return [at(new IcosahedronGeometry(s, 2).scale(1.25, 0.8, 1).rotateY(r() * 3), 0, s * 0.45, 0, "#a79c95")];
    }
    case "crater": {
      const s = 0.13 + r() * 0.2;
      return [at(new TorusGeometry(s, 0.045, 10, 28).rotateX(Math.PI / 2), 0, 0.005, 0, "#b5afc0")];
    }
    case "tuft":
      return [-0.5, 0, 0.5].map((a, i) => at(new ConeGeometry(0.028, 0.16 + (i === 1 ? 0.07 : 0), 6).translate(0, 0.09, 0).rotateZ(a), a * 0.06, 0, 0, green));
    case "flower": {
      const c = r() > 0.4 ? accent.clone().lerp(new Color("#ffffff"), 0.25) : new Color("#fff3d6");
      return [
        at(new CylinderGeometry(0.012, 0.012, 0.18, 6), 0, 0.09, 0, "#5f9e52"),
        ...[0, 1, 2, 3, 4].map((i) => at(new SphereGeometry(0.036, 8, 8), Math.cos(i * 1.257) * 0.045, 0.19, Math.sin(i * 1.257) * 0.045, c)),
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
      return [at(new RoundedBoxGeometry(s, s, s, 3, s * 0.14).rotateY(r() * 1.5), 0, s / 2, 0, c)];
    }
    case "cloud":
      return [[0, 0.2, 0.17], [0.19, 0.17, 0.13], [-0.18, 0.16, 0.12]].map(([x, y, s]) => at(new SphereGeometry(s, 16, 12), x!, y! + 0.02, 0, "#f6f8fc"));
    case "egg":
      return [at(new SphereGeometry(0.12, 16, 12).scale(1, 1.3, 1), 0, 0.14, 0, r() > 0.5 ? accent.clone().lerp(new Color("#fff"), 0.55) : "#fbf0dc")];
  }
}

/** Where the desk stands. Nothing grows there, or in front of the bot. */
export const DESK = { x: 1.15, z: 0.3, yaw: -0.5 } as const;

function clear(x: number, z: number, r: number) {
  if (Math.hypot(x + 0.35, z) < 1.05 + r) return false;
  if (Math.hypot(x - DESK.x, z - DESK.z) < 0.85 + r) return false;
  // Keep the view of the bot open, and the front edge free for the day's lanterns.
  return !(z > 0.7 && Math.hypot(x, z) > 1.75);
}

/** The whole island is one mesh with painted corners, so it costs one draw. Built once per bot. */
export function islandGeometry(shape: BotShape, accentHex: string, id: string): BufferGeometry {
  const land = LANDS[shape];
  const r = seeded(id + shape);
  const accent = new Color(accentHex);
  const tint = (hex: string, k = land.mix) => new Color(hex).lerp(accent, k);
  const phase = r() * 6;
  const list: BufferGeometry[] = [];
  if (land.sea) {
    list.push(slab(ISLAND_R, -0.1, 0.42, phase, 0.03, tint(land.sea, 0.06)));
    list.push(slab(ISLAND_R * 0.84, 0, 0.3, phase + 1, 0.06, tint(land.ground)));
  } else list.push(slab(ISLAND_R, 0, 0.42, phase, 0.05, tint(land.ground)));
  list.push(slab(ISLAND_R * 0.93, -0.38, 0.5, phase + 0.6, 0.06, tint(land.soil)));
  list.push(slab(ISLAND_R * 0.72, -0.82, 0.55, phase + 1.4, 0.08, tint(land.deep, land.mix * 0.7)));
  list.push(slab(ISLAND_R * 0.42, -1.3, 0.5, phase + 2.4, 0.1, tint(land.deep, land.mix * 0.4)));

  const reach = land.sea ? ISLAND_R * 0.74 : ISLAND_R * 0.88;
  const taken: [number, number, number][] = [];
  for (const [kind, count] of land.props) {
    const wide = kind === "tree" || kind === "pine" || kind === "cloud" ? 0.36 : kind === "tuft" || kind === "flower" ? 0.08 : 0.2;
    for (let i = 0; i < count; i++) {
      for (let attempt = 0; attempt < 24; attempt++) {
        const a = r() * Math.PI * 2;
        const d = Math.sqrt(r()) * (reach - wide * 0.5);
        const [x, z] = [Math.cos(a) * d, Math.sin(a) * d];
        const tall = kind === "tree" || kind === "pine" || kind === "lamp" || kind === "cactus" || kind === "crystal";
        if ((tall && z > 0) || !clear(x, z, wide) || taken.some(([tx, tz, tr]) => Math.hypot(x - tx, z - tz) < tr + wide)) continue;
        taken.push([x, z, wide]);
        const turn = r() * 6.28;
        for (const g of build(kind, r, accent)) list.push(g.rotateY(kind === "crate" ? 0 : turn).translate(x, 0, z));
        break;
      }
    }
  }

  // The desk the bot works at.
  const wood = new Color("#c98d5b");
  const desk: BufferGeometry[] = [
    paint(new RoundedBoxGeometry(1.02, 0.09, 0.62, 3, 0.04).translate(0, 0.62, 0), wood),
    ...[-0.42, 0.42].flatMap((x) => [-0.22, 0.22].map((z) => paint(new CylinderGeometry(0.035, 0.03, 0.6, 8).translate(x, 0.3, z), "#a26a42"))),
    paint(new RoundedBoxGeometry(0.74, 0.5, 0.09, 4, 0.045).translate(0.02, 1.03, -0.1), "#fbf4e8"),
    paint(new CylinderGeometry(0.05, 0.12, 0.16, 12).translate(0.02, 0.72, -0.1), "#e6d9c5"),
    paint(new RoundedBoxGeometry(0.46, 0.035, 0.16, 2, 0.015).translate(0, 0.68, 0.17), "#fbf4e8"),
    paint(new CylinderGeometry(0.05, 0.045, 0.11, 14).translate(0.4, 0.72, 0.14), accent),
  ];
  for (const g of desk) list.push(g.rotateY(DESK.yaw).translate(DESK.x, 0, DESK.z));

  const merged = mergeGeometries(list, false)!;
  for (const g of list) g.dispose();
  merged.computeBoundingSphere();
  return merged;
}
