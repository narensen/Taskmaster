import { BufferAttribute, BufferGeometry } from "three";
import type { Part } from "./parts";
import { LIGHT } from "./quality";

/**
 * Blows a flat drawing up into a solid. The height over the outline solves Poisson's equation,
 * so a strip becomes a round tube and a blob becomes a cushion, with no seams or creases.
 * Runs once per part when a character is first built, never per frame.
 */

/** Cells along the longer side, and the rounds it takes for the height to settle on that many. */
const PAD = 4;
const SPAN = 48 + PAD * 2;

export type Surface = (x: number, y: number) => number;

export interface RawInflatedMesh {
  position: Float32Array;
  normal: Float32Array;
  index: Uint16Array | Uint32Array;
}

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

let scratchCanvas: HTMLCanvasElement | OffscreenCanvas | null = null;
let scratchCtx: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D | null = null;

function sheet(w: number, h: number): CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D {
  if (!scratchCanvas || !scratchCtx) {
    if (typeof document !== "undefined") {
      const c = document.createElement("canvas");
      c.width = w;
      c.height = h;
      scratchCanvas = c;
      scratchCtx = c.getContext("2d", { willReadFrequently: true })!;
    } else {
      const c = new OffscreenCanvas(w, h);
      scratchCanvas = c;
      scratchCtx = c.getContext("2d", { willReadFrequently: true })!;
    }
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
  let x0 = n;
  let y0 = n;
  let x1 = 0;
  let y1 = 0;
  for (let y = 0; y < n; y++) {
    let p = y * n * 4 + 3;
    for (let x = 0; x < n; x++, p += 4) {
      if (!px[p]) continue;
      if (x < x0) x0 = x;
      if (x > x1) x1 = x;
      if (y < y0) y0 = y;
      if (y > y1) y1 = y;
    }
  }
  const u = SPAN / n;
  return { x: x0 * u - PAD, y: y0 * u - PAD, w: (x1 - x0 + 1) * u, h: (y1 - y0 + 1) * u };
}

export function inflateRaw(
  part: Part,
  ground: Surface | null,
  light = LIGHT,
): { mesh: RawInflatedMesh; surface: Surface } {
  const grid = light ? 60 : 108;
  const rounds = light ? 110 : 190;
  const box = bounds(part);
  const cell = Math.max(0.2, Math.max(box.w, box.h) / grid);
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
    let p = y * stride * 4 + 3;
    for (let x = 0; x < stride; x++, p += 4) {
      const a = px[p]!;
      if (a) cover[rowOut + (x >> 2)]! += a * inv;
    }
  }
  const inside = (i: number) => cover[i]! >= 0.5;
  /** Where the outline crosses from an inside cell to an outside one. */
  const cross = (i: number, j: number) => Math.min(1, Math.max(0.12, (cover[i]! - 0.5) / (cover[i]! - cover[j]! || 1)));

  const cellsTmp = new Int32Array(n);
  let cellCount = 0;
  const pull = new Float32Array(n);
  for (let y = 1; y < ny - 1; y++) {
    const row = y * nx;
    for (let x = 1; x < nx - 1; x++) {
      const i = row + x;
      if (cover[i]! < 0.5) continue;
      cellsTmp[cellCount++] = i;
      let sum = 0;
      sum += cover[i + 1]! >= 0.5 ? 1 : 1 / cross(i, i + 1);
      sum += cover[i - 1]! >= 0.5 ? 1 : 1 / cross(i, i - 1);
      sum += cover[i + nx]! >= 0.5 ? 1 : 1 / cross(i, i + nx);
      sum += cover[i - nx]! >= 0.5 ? 1 : 1 / cross(i, i - nx);
      pull[i] = sum;
    }
  }
  const cells = cellsTmp.subarray(0, cellCount);
  const h = new Float32Array(n);
  const source = 2 * cell * cell;
  const omega = 2 / (1 + Math.sin(Math.PI / Math.max(12, Math.min(nx, ny))));
  const keep = 1 - omega;
  const invPull = new Float32Array(cellCount);
  for (let k = 0; k < cellCount; k++) invPull[k] = omega / pull[cells[k]!]!;
  for (let round = 0; round < rounds; round++) {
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
      let l = Infinity;
      let r = -Infinity;
      const row = y * nx;
      for (let x = 1; x < nx - 1; x++) {
        const i = row + x;
        if (cover[i]! < 0.5) continue;
        if (cover[i - 1]! < 0.5) l = Math.min(l, x - cross(i, i - 1));
        if (cover[i + 1]! < 0.5) r = Math.max(r, x + cross(i, i + 1));
      }
      raw.push(r > l ? [l, r] : null);
    }
    for (let y = 0; y < ny; y++) {
      let w = 0;
      let m = 0;
      let cnt = 0;
      for (let d = -2; d <= 2; d++) {
        const row = raw[y + d];
        if (!row) continue;
        const k = 3 - Math.abs(d);
        w += ((row[1] - row[0]) / 2) * k;
        m += ((row[1] + row[0]) / 2) * k;
        cnt += k;
      }
      half[y] = cnt ? (w / cnt) * cell : 0;
      middle[y] = cnt ? m / cnt : 0;
    }
  }

  // Squared height. Keeping it squared makes the slope finite at the rim.
  const puff = part.puff ?? 1;
  const cap = part.cap ?? Infinity;
  const finiteCap = Number.isFinite(cap);
  const g = h;
  for (let k = 0; k < cellCount; k++) {
    const i = cells[k]!;
    if (part.turn) {
      const y = (i / nx) | 0;
      const across = Math.max(1e-3, half[y]! ** 2 - (((i - y * nx) - middle[y]!) * cell) ** 2) * part.turn ** 2;
      // Rounded off towards a flat top or bottom, where a turned shape alone would end in a sharp edge.
      const over = Math.max(1e-3, h[i]! * 7);
      g[i] = (across ** -3 + over ** -3) ** (-1 / 3);
      continue;
    }
    const z = puff * Math.sqrt(Math.max(0, h[i]!));
    g[i] = finiteCap ? (cap * Math.tanh(z / cap)) ** 2 : z * z;
  }
  const at = (i: number, j: number) => (inside(j) ? g[j]! : (-g[i]! * (1 - cross(i, j))) / cross(i, j));
  const gx = new Float32Array(n);
  const gy = new Float32Array(n);
  const inv2Cell = 1 / (2 * cell);
  for (let k = 0; k < cellCount; k++) {
    const i = cells[k]!;
    gx[i] = (at(i, i + 1) - at(i, i - 1)) * inv2Cell;
    gy[i] = (at(i, i + nx) - at(i, i - nx)) * inv2Cell;
  }

  const lift = part.z ?? 0;
  const surface: Surface = (x, y) => {
    const fx = (x - ox) / cell;
    const fy = (y - oy) / cell;
    const ix = Math.floor(fx);
    const iy = Math.floor(fy);
    if (ix < 0 || iy < 0 || ix >= nx - 1 || iy >= ny - 1) return -Infinity;
    const u = fx - ix;
    const v = fy - iy;
    const i = iy * nx + ix;
    const sq = (g[i]! * (1 - u) + g[i + 1]! * u) * (1 - v) + (g[i + nx]! * (1 - u) + g[i + nx + 1]! * u) * v;
    return sq > 0 ? Math.sqrt(sq) + lift : -Infinity;
  };

  const base = part.on ? ground : null;
  const under = (x: number, y: number) => {
    const z = base ? base(x, y) : 0;
    return Number.isFinite(z) ? z : 0;
  };

  let vCap = Math.max(1024, (base ? cellCount : cellCount * 2) + 1024);
  let posBuf = new Float32Array(vCap * 3);
  let norBuf = new Float32Array(vCap * 3);
  let vCount = 0;

  let iCap = Math.max(2048, cellCount * (base ? 6 : 12));
  let idxBuf = new Uint32Array(iCap);
  let iCount = 0;

  const push = (x: number, y: number, z: number, dx: number, dy: number, side: 1 | -1) => {
    if (vCount >= vCap) {
      vCap *= 2;
      const nextPos = new Float32Array(vCap * 3);
      nextPos.set(posBuf);
      posBuf = nextPos;
      const nextNor = new Float32Array(vCap * 3);
      nextNor.set(norBuf);
      norBuf = nextNor;
    }
    let nX = -dx;
    let nY = -dy;
    const nZ = 2 * z;
    let zPos = side * z + lift;
    if (base) {
      const e = 0.35;
      const w = Math.max(nZ, 0.2);
      nX -= ((under(x + e, y) - under(x - e, y)) / (2 * e)) * w;
      nY -= ((under(x, y + e) - under(x, y - e)) / (2 * e)) * w;
      zPos = side * z + under(x, y) - 0.12;
    }
    const len = Math.hypot(nX, nY, nZ) || 1;
    const o = vCount * 3;
    posBuf[o] = x - 24;
    posBuf[o + 1] = 24 - y;
    posBuf[o + 2] = zPos;
    norBuf[o] = nX / len;
    norBuf[o + 1] = -nY / len;
    norBuf[o + 2] = (side * nZ) / len;
    return vCount++;
  };

  const pushTri = (a: number, b: number, c: number) => {
    if (iCount + 3 > iCap) {
      iCap *= 2;
      const nextIdx = new Uint32Array(iCap);
      nextIdx.set(idxBuf);
      idxBuf = nextIdx;
    }
    idxBuf[iCount++] = a;
    idxBuf[iCount++] = b;
    idxBuf[iCount++] = c;
  };

  const front = new Int32Array(n).fill(-1);
  const back = new Int32Array(n).fill(-1);
  for (let k = 0; k < cellCount; k++) {
    const i = cells[k]!;
    const iy = (i / nx) | 0;
    const ix = i - iy * nx;
    const x = ox + ix * cell;
    const y = oy + iy * cell;
    const z = Math.sqrt(g[i]!);
    front[i] = push(x, y, z, gx[i]!, gy[i]!, 1);
    if (!base) back[i] = push(x, y, z, gx[i]!, gy[i]!, -1);
  }

  // Flat Int32Array tables replace Map<number, number> for zero-allocation rim vertex lookup.
  const rimH = new Int32Array(n).fill(-1);
  const rimV = new Int32Array(n).fill(-1);
  const rimAt = (a: number, b: number) => {
    const horiz = a - b === 1 || b - a === 1;
    const minIdx = a < b ? a : b;
    const table = horiz ? rimH : rimV;
    let v = table[minIdx]!;
    if (v === -1) {
      const i = cover[a]! >= 0.5 ? a : b;
      const j = i === a ? b : a;
      const t = (cover[i]! - 0.5) / (cover[i]! - cover[j]! || 1);
      const step = j - i;
      const iy = (i / nx) | 0;
      const ix = i - iy * nx;
      const x = ox + (ix + (step === 1 ? t : step === -1 ? -t : 0)) * cell;
      const y = oy + (iy + (step === nx ? t : step === -nx ? -t : 0)) * cell;
      v = push(x, y, 0, gx[i]!, gy[i]!, 1);
      table[minIdx] = v;
    }
    return v;
  };

  const corners = new Int32Array(4);
  const f = new Int32Array(8);
  const b = new Int32Array(8);
  for (let y = 0; y < ny - 1; y++) {
    const row = y * nx;
    for (let x = 0; x < nx - 1; x++) {
      const a = row + x;
      corners[0] = a;
      corners[1] = a + 1;
      corners[2] = a + nx + 1;
      corners[3] = a + nx;
      let fc = 0;
      for (let k = 0; k < 4; k++) {
        const c = corners[k]!;
        const d = corners[(k + 1) & 3]!;
        const cIn = cover[c]! >= 0.5;
        if (cIn) {
          f[fc] = front[c]!;
          b[fc] = back[c]!;
          fc++;
        }
        if (cIn !== (cover[d]! >= 0.5)) {
          const v = rimAt(c, d);
          f[fc] = v;
          b[fc] = v;
          fc++;
        }
      }
      for (let k = 1; k + 1 < fc; k++) {
        pushTri(f[0]!, f[k + 1]!, f[k]!);
        if (!base) pushTri(b[0]!, b[k]!, b[k + 1]!);
      }
    }
  }

  const position = posBuf.slice(0, vCount * 3);
  const normal = norBuf.slice(0, vCount * 3);
  let index: Uint16Array | Uint32Array;
  if (vCount <= 65535) {
    index = new Uint16Array(iCount);
    for (let k = 0; k < iCount; k++) index[k] = idxBuf[k]!;
  } else {
    index = idxBuf.slice(0, iCount);
  }
  return { mesh: { position, normal, index }, surface };
}

export function geometryFromRaw(raw: RawInflatedMesh): BufferGeometry {
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new BufferAttribute(raw.position, 3));
  geometry.setAttribute("normal", new BufferAttribute(raw.normal, 3));
  geometry.setIndex(new BufferAttribute(raw.index, 1));
  return geometry;
}

export function inflate(part: Part, ground: Surface | null, light = LIGHT): { geometry: BufferGeometry; surface: Surface } {
  const { mesh, surface } = inflateRaw(part, ground, light);
  return { geometry: geometryFromRaw(mesh), surface };
}
