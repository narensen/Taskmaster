import { CompressedCubeTexture, HalfFloatType, LinearFilter, LinearMipmapLinearFilter, LinearSRGBColorSpace, PMREMGenerator, REVISION, RGBAFormat, type CompressedTextureMipmap, type Texture, type WebGLRenderer } from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import url from "./room-light.bin?url";

/** The three.js the file was baked with. Another one may read it differently, so it works the light out itself. */
const BAKED_WITH = "187";
const SIZES = [256, 128, 64, 32, 16, 8];
const ONE = 0x3c00;

let baked: Uint16Array | null = null;
let asked: Promise<void> | null = null;

/** From the file's planes of differences back to red, green, blue and one, as half floats. */
export function unpack(file: Uint8Array): Uint16Array {
  const n = file.length / 6;
  const out = new Uint16Array(n * 4);
  for (let c = 0; c < 3; c++) {
    const low = c * 2 * n;
    const high = low + n;
    let v = 0;
    for (let i = 0; i < n; i++) out[i * 4 + c] = v = (v + file[low + i]! + (file[high + i]! << 8)) & 0xffff;
  }
  for (let i = 3; i < out.length; i += 4) out[i] = ONE;
  return out;
}

/** Fetches the light that was worked out beforehand. Whatever goes wrong, `roomLight` can do without. */
export function fetchRoomLight(): Promise<void> {
  // The phone app is one page with no files beside it.
  if (REVISION !== BAKED_WITH || "tmHost" in globalThis || typeof DecompressionStream === "undefined") return Promise.resolve();
  asked ??= (async () => {
    try {
      const res = await fetch(url);
      if (!res.ok || !res.body) return;
      const file = await new Response(res.body.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer();
      const px = SIZES.reduce((sum, s) => sum + s * s, 0) * 6;
      if (file.byteLength === px * 6) baked = unpack(new Uint8Array(file));
    } catch {
      // Worked out here instead.
    }
  })();
  return asked;
}

/** The soft light of a room, for everything that shines a little. */
export function roomLight(gl: WebGLRenderer): Texture {
  if (!baked) {
    const pmrem = new PMREMGenerator(gl);
    const light = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    pmrem.dispose();
    return light;
  }
  let at = 0;
  const faces = Array.from({ length: 6 }, () => ({
    width: SIZES[0]!,
    height: SIZES[0]!,
    mipmaps: SIZES.map((size) => ({ width: size, height: size, data: baked!.subarray(at, (at += size * size * 4)) })) as unknown as CompressedTextureMipmap[],
  }));
  const light = new CompressedCubeTexture(faces as unknown as { width: number; height: number }[], RGBAFormat as never, HalfFloatType);
  light.minFilter = LinearMipmapLinearFilter;
  light.magFilter = LinearFilter;
  light.colorSpace = LinearSRGBColorSpace;
  // Drawn by three.js itself, so it is neither mirrored nor filtered again.
  Object.assign(light, { isPMREMTexture: true, isRenderTargetTexture: true });
  light.needsUpdate = true;
  return light;
}
