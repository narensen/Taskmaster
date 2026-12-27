import type { BufferGeometry } from "three";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { geometryFromRaw, inflateRaw, type RawInflatedMesh, type Surface } from "./inflate";
import type { Part, Tone } from "./parts";
import { LIGHT } from "./quality";

export interface RawBlueprintPart {
  mesh: RawInflatedMesh;
  tone: Tone;
  moves?: "top" | "side" | "lids";
}

export interface RawBlueprint {
  parts: RawBlueprintPart[];
  eyeZ: number;
  mouthZ: number;
}

export interface BlueprintInput {
  parts: Part[];
  eyeX: number;
  eyeY: number;
  mouthX: number;
  mouthY: number;
  light: boolean;
}

function extractRaw(geo: BufferGeometry): RawInflatedMesh {
  const pos = geo.getAttribute("position").array as Float32Array;
  const nor = geo.getAttribute("normal").array as Float32Array;
  const idx = geo.getIndex()!.array as Uint16Array | Uint32Array;
  return { position: pos, normal: nor, index: idx };
}

/**
 * Inflates and merges character parts into transferable typed arrays.
 * Pure (no React/DOM imports) so it runs identically in a Web Worker or on the main thread.
 */
export function buildBlueprintRaw(input: BlueprintInput): RawBlueprint {
  const layers: Surface[] = [];
  const top: Surface = (x, y) => {
    let best = -Infinity;
    for (let i = 0; i < layers.length; i++) {
      const z = layers[i]!(x, y);
      if (z > best) best = z;
    }
    return best;
  };

  const rawParts = input.parts.map((part) => {
    const { mesh, surface } = inflateRaw(part, top, input.light);
    if (part.on) {
      const below = [...layers];
      layers.push((x, y) => {
        let best = -Infinity;
        for (let i = 0; i < below.length; i++) {
          const z = below[i]!(x, y);
          if (z > best) best = z;
        }
        return best + Math.max(0, surface(x, y));
      });
    } else {
      layers.push(surface);
    }
    return { mesh, tone: part.tone, moves: part.moves };
  });

  // Losslessly merge static parts that share the same animation pivot and material tone to cut WebGL draw calls.
  const parts: RawBlueprintPart[] = [];
  const buckets = new Map<string, { tone: Tone; moves?: "top" | "side" | "lids"; meshes: RawInflatedMesh[] }>();
  for (const p of rawParts) {
    if (p.tone === "smile") {
      parts.push(p);
      continue;
    }
    const key = `${p.moves ?? ""}|${p.tone}`;
    const b = buckets.get(key);
    if (b) b.meshes.push(p.mesh);
    else buckets.set(key, { tone: p.tone, moves: p.moves, meshes: [p.mesh] });
  }
  for (const b of buckets.values()) {
    if (b.meshes.length === 1) {
      parts.push({ mesh: b.meshes[0]!, tone: b.tone, moves: b.moves });
    } else {
      const geos = b.meshes.map(geometryFromRaw);
      const merged = mergeGeometries(geos, false)!;
      for (const g of geos) g.dispose();
      parts.push({ mesh: extractRaw(merged), tone: b.tone, moves: b.moves });
    }
  }

  return {
    parts,
    eyeZ: Math.max(0, top(input.eyeX, input.eyeY)),
    mouthZ: Math.max(0, top(input.mouthX, input.mouthY)),
  };
}

export function defaultLight(): boolean {
  return LIGHT;
}
