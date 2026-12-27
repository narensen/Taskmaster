import { BufferAttribute, BufferGeometry } from "three";
import type { Part } from "./parts";
import { LIGHT } from "./quality";

/**
 * Blows a flat drawing up into a solid. The height over the outline solves Poisson's equation,
 * so a strip becomes a round tube and a blob becomes a cushion, with no seams or creases.
 * Runs once per part when a character is first built, never per frame.
 */

/** Cells along the longer side, and the rounds it takes for the height to settle on that many. */
const GRID = LIGHT ? 60 : 108;
const ROUNDS = LIGHT ? 110 : 190;
const PAD = 4;
const SPAN = 48 + PAD * 2;

export type Surface = (x: number, y: number) => number;

function draw(ctx: OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D, part: Part) {
  ctx.fillStyle = "#000";
  ctx.strokeStyle = "#000";
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  if (part.d) ctx.fill(new Path2D(part.d));
  if (part.line) {
    ctx.lineWidth = part.line.w;
    ctx.stroke(new Path2D(part.line.d));
  }
  for (const [x, y, rx, ry] of part.dots ?? []) {
    ctx.beginPath();
    ctx.ellipse(x, y, rx, ry ?? rx, 0, 0, Math.PI * 2);
    ctx.fill();
  }
}

let scratchCanvas: HTMLCanvasElement | null = null;
let scratchCtx: CanvasRenderingContext2D | null = null;

function sheet(w: number, h: number) {
  if (!scratchCanvas || !scratchCtx) {
    scratchCanvas = document.createElement("canvas");
    scratchCanvas.width = w;
    scratchCanvas.height = h;
    scratchCtx = scratchCanvas.getContext("2d", { willReadFrequently: true })!;
    return scratchCtx;
  }
  if (scratchCanvas.width !== w || scratchCanvas.height !== h) {
    scratchCanvas.width = w;
    scratchCanvas.height = h;
  } else {
    scratchCtx.setTransform(1, 0, 0, 1, 0, 0);
    scratchCtx.clearRect(0, 0, w, h);
  }
  return scratchCtx;
}

function bounds(part: Part) {
  const n = 112;
  const ctx = sheet(n, n);
  ctx.scale(n / SPAN, n / SPAN);
  ctx.translate(PAD, PAD);
  draw(ctx, part);
  const px = ctx.getImageData(0, 0, n, n).data;
  let [x0, y0, x1, y1] = [n, n, 0, 0];
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    if (!px[(y * n + x) * 4 + 3]) continue;
    x0 = Math.min(x0, x); x1 = Math.max(x1, x);
    y0 = Math.min(y0, y); y1 = Math.max(y1, y);
  }
  const u = SPAN / n;
  return { x: x0 * u - PAD, y: y0 * u - PAD, w: (x1 - x0 + 1) * u, h: (y1 - y0 + 1) * u };
}

export function inflate(part: Part, ground: Surface | null): { geometry: BufferGeometry; surface: Surface } {
  const box = bounds(part);
  const cell = Math.max(0.2, Math.max(box.w, box.h) / GRID);
  const nx = Math.ceil(box.w / cell) + 5;
  const ny = Math.ceil(box.h / cell) + 5;
  const ox = box.x - cell * 2;
  const oy = box.y - cell * 2;
  const n = nx * ny;

  // Coverage per cell, from a drawing four times as fine.
  const S = 4;
  const ctx = sheet(nx * S, ny * S);
  ctx.scale(S / cell, S / cell);
  ctx.translate(-ox + cell / 2, -oy + cell / 2);
  draw(ctx, part);
  const px = ctx.getImageData(0, 0, nx * S, ny * S).data;
  const cover = new Float32Array(n);
  const stride = nx * S;
  const inv = 1 / (255 * S * S);
  for (let y = 0; y < ny * S; y++) {
    const rowOut = (y >> 2) * nx;
    const rowIn = y * stride;
    for (let x = 0; x < stride; x++) {
      const a = px[(rowIn + x) * 4 + 3]!;
      if (a) cover[rowOut + (x >> 2)]! += a * inv;
    }
  }
  const inside = (i: number) => cover[i]! >= 0.5;
  /** Where the outline crosses from an inside cell to an outside one. */
  const cross = (i: number, j: number) => Math.min(1, Math.max(0.12, (cover[i]! - 0.5) / (cover[i]! - cover[j]! || 1)));

  const cellsRaw: number[] = [];
  const pull = new Float32Array(n);
  const around = [1, -1, nx, -nx];
  for (let y = 1; y < ny - 1; y++) for (let x = 1; x < nx - 1; x++) {
    const i = y * nx + x;
    if (!inside(i)) continue;
    cellsRaw.push(i);
    for (const d of around) pull[i]! += inside(i + d) ? 1 : 1 / cross(i, i + d);
  }
  const cells = Int32Array.from(cellsRaw);
  const cellCount = cells.length;
  const h = new Float32Array(n);
  const source = 2 * cell * cell;
  const omega = 2 / (1 + Math.sin(Math.PI / Math.max(12, Math.min(nx, ny))));
  const keep = 1 - omega;
  const invPull = new Float32Array(cellCount);
  for (let k = 0; k < cellCount; k++) invPull[k] = omega / pull[cells[k]!]!;
  for (let round = 0; round < ROUNDS; round++) {
    for (let k = 0; k < cellCount; k++) {
      const i = cells[k]!;
      h[i] = keep * h[i]! + invPull[k]! * (h[i + 1]! + h[i - 1]! + h[i + nx]! + h[i - nx]! + source);
    }
  }

  // How far each row reaches from its middle, for shapes that are round from above.
  const half = new Float32Array(ny);
  const middle = new Float32Array(ny);
  if (part.turn) {
    const raw: ([number, number] | null)[] = [];
    for (let y = 0; y < ny; y++) {
      let [l, r] = [Infinity, -Infinity];
      for (let x = 1; x < nx - 1; x++) {
        const i = y * nx + x;
        if (!inside(i)) continue;
        if (!inside(i - 1)) l = Math.min(l, x - cross(i, i - 1));
        if (!inside(i + 1)) r = Math.max(r, x + cross(i, i + 1));
      }
      raw.push(r > l ? [l, r] : null);
    }
    for (let y = 0; y < ny; y++) {
      let [w, m, n] = [0, 0, 0];
      for (let d = -2; d <= 2; d++) {
        const row = raw[y + d];
        if (!row) continue;
        const k = 3 - Math.abs(d);
        w += ((row[1] - row[0]) / 2) * k; m += ((row[1] + row[0]) / 2) * k; n += k;
      }
      half[y] = n ? (w / n) * cell : 0;
      middle[y] = n ? m / n : 0;
    }
  }

  // Squared height. Keeping it squared makes the slope finite at the rim.
  const puff = part.puff ?? 1;
  const cap = part.cap ?? Infinity;
  const g = h;
  for (const i of cells) {
    if (part.turn) {
      const y = Math.floor(i / nx);
      const across = Math.max(1e-3, half[y]! ** 2 - (((i % nx) - middle[y]!) * cell) ** 2) * part.turn ** 2;
      // Rounded off towards a flat top or bottom, where a turned shape alone would end in a sharp edge.
      const over = Math.max(1e-3, h[i]! * 7);
      g[i] = (across ** -3 + over ** -3) ** (-1 / 3);
      continue;
    }
    const z = puff * Math.sqrt(Math.max(0, h[i]!));
    g[i] = Number.isFinite(cap) ? (cap * Math.tanh(z / cap)) ** 2 : z * z;
  }
  const at = (i: number, j: number) => (inside(j) ? g[j]! : (-g[i]! * (1 - cross(i, j))) / cross(i, j));
  const gx = new Float32Array(n);
  const gy = new Float32Array(n);
  for (const i of cells) {
    gx[i] = (at(i, i + 1) - at(i, i - 1)) / (2 * cell);
    gy[i] = (at(i, i + nx) - at(i, i - nx)) / (2 * cell);
  }

  const lift = part.z ?? 0;
  const surface: Surface = (x, y) => {
    const fx = (x - ox) / cell;
    const fy = (y - oy) / cell;
    const ix = Math.floor(fx);
    const iy = Math.floor(fy);
    if (ix < 0 || iy < 0 || ix >= nx - 1 || iy >= ny - 1) return -Infinity;
    const [u, v, i] = [fx - ix, fy - iy, iy * nx + ix];
    const sq = (g[i]! * (1 - u) + g[i + 1]! * u) * (1 - v) + (g[i + nx]! * (1 - u) + g[i + nx + 1]! * u) * v;
    return sq > 0 ? Math.sqrt(sq) + lift : -Infinity;
  };

  const base = part.on ? ground : null;
  const under = (x: number, y: number) => {
    const z = base ? base(x, y) : 0;
    return Number.isFinite(z) ? z : 0;
  };
  const pos: number[] = [];
  const nor: number[] = [];
  const index: number[] = [];
  const push = (x: number, y: number, z: number, dx: number, dy: number, side: 1 | -1) => {
    let nX = -dx;
    let nY = -dy;
    const nZ = 2 * z;
    if (base) {
      const e = 0.35;
      nX -= ((under(x + e, y) - under(x - e, y)) / (2 * e)) * Math.max(nZ, 0.2);
      nY -= ((under(x, y + e) - under(x, y - e)) / (2 * e)) * Math.max(nZ, 0.2);
    }
    const len = Math.hypot(nX, nY, nZ) || 1;
    pos.push(x - 24, 24 - y, side * z + (base ? under(x, y) - 0.12 : lift));
    nor.push(nX / len, -nY / len, (side * nZ) / len);
    return pos.length / 3 - 1;
  };
  const front = new Int32Array(n).fill(-1);
  const back = new Int32Array(n).fill(-1);
  for (const i of cells) {
    const x = ox + (i % nx) * cell;
    const y = oy + Math.floor(i / nx) * cell;
    const z = Math.sqrt(g[i]!);
    front[i] = push(x, y, z, gx[i]!, gy[i]!, 1);
    if (!base) back[i] = push(x, y, z, gx[i]!, gy[i]!, -1);
  }
  const rim = new Map<number, number>();
  const rimAt = (a: number, b: number) => {
    const [i, j] = inside(a) ? [a, b] : [b, a];
    const key = Math.min(a, b) * 2 + (Math.abs(a - b) === 1 ? 0 : 1);
    let v = rim.get(key);
    if (v === undefined) {
      const t = (cover[i]! - 0.5) / (cover[i]! - cover[j]! || 1);
      const step = j - i;
      const x = ox + ((i % nx) + (step === 1 ? t : step === -1 ? -t : 0)) * cell;
      const y = oy + (Math.floor(i / nx) + (step === nx ? t : step === -nx ? -t : 0)) * cell;
      v = push(x, y, 0, gx[i]!, gy[i]!, 1);
      rim.set(key, v);
    }
    return v;
  };
  for (let y = 0; y < ny - 1; y++) for (let x = 0; x < nx - 1; x++) {
    const a = y * nx + x;
    const corners = [a, a + 1, a + nx + 1, a + nx];
    const f: number[] = [];
    const b: number[] = [];
    for (let k = 0; k < 4; k++) {
      const c = corners[k]!;
      const d = corners[(k + 1) % 4]!;
      if (inside(c)) { f.push(front[c]!); b.push(back[c]!); }
      if (inside(c) !== inside(d)) { const v = rimAt(c, d); f.push(v); b.push(v); }
    }
    for (let k = 1; k + 1 < f.length; k++) {
      index.push(f[0]!, f[k + 1]!, f[k]!);
      if (!base) index.push(b[0]!, b[k]!, b[k + 1]!);
    }
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new BufferAttribute(new Float32Array(pos), 3));
  geometry.setAttribute("normal", new BufferAttribute(new Float32Array(nor), 3));
  geometry.setIndex(index);
  return { geometry, surface };
}
