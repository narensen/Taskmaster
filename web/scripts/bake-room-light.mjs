/**
 * Bakes the light of three.js's RoomEnvironment into `src/next/world/room-light.bin`, ready for the graphics card.
 * The app used to work it out at every start, which held the page up for about 170 ms.
 *
 *     node scripts/bake-room-light.mjs     # in web/, after three.js changes; needs Google Chrome
 *
 * Six faces, each with its levels from 256 down to 8 pixels, as half floats: red, green and blue, the low bytes of
 * each and then the high ones, every value less the one before it, and the whole of it gzipped. Values are rounded to
 * one part in 512, which no screen shows and which halves the file.
 */
import { readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { gzipSync } from "node:zlib";
import { chromium } from "@playwright/test";

const page = `<!doctype html><script type="importmap">{"imports":{"three":"/node_modules/three/build/three.module.js"}}</script><script type="module">
import { PMREMGenerator, REVISION, WebGLRenderer } from "three";
import { RoomEnvironment } from "/node_modules/three/examples/jsm/environments/RoomEnvironment.js";
const gl = new WebGLRenderer(), g = gl.getContext(), parts = [];
const rt = new PMREMGenerator(gl).fromScene(new RoomEnvironment(), 0.04);
for (let face = 0; face < 6; face++) rt.texture.mipmaps.forEach((m, level) => {
  const px = new Uint16Array(m.width * m.height * 4);
  gl.setRenderTarget(rt, face, level);
  g.readPixels(0, 0, m.width, m.height, g.RGBA, g.HALF_FLOAT, px);
  parts.push(px);
});
const all = new Uint8Array(parts.reduce((n, p) => n + p.byteLength, 0));
let at = 0, text = "";
for (const p of parts) { all.set(new Uint8Array(p.buffer), at); at += p.byteLength; }
for (let i = 0; i < all.length; i += 8192) text += String.fromCharCode(...all.subarray(i, i + 8192));
window.baked = { error: g.getError(), revision: REVISION, sizes: rt.texture.mipmaps.map((m) => m.width), data: btoa(text) };
</script>`;

const server = http.createServer((req, res) => {
  res.setHeader("content-type", req.url === "/" ? "text/html" : "text/javascript");
  try { res.end(req.url === "/" ? page : readFileSync(`.${req.url}`)); } catch { res.writeHead(404).end(); }
}).listen(0, "127.0.0.1");
const browser = await chromium.launch({ executablePath: process.env.TASKMASTER_CHROME ?? "/usr/bin/google-chrome", args: ["--use-angle=vulkan", "--enable-gpu", "--ignore-gpu-blocklist"] });
try {
  const tab = await browser.newPage();
  await tab.goto(`http://127.0.0.1:${server.address().port}/`);
  await tab.waitForFunction(() => window.baked, undefined, { timeout: 20_000 });
  const { error, revision, sizes, data } = await tab.evaluate(() => window.baked);
  if (error || sizes.join() !== "256,128,64,32,16,8") throw new Error(`three.js r${revision} stores this light differently (${sizes}); roomLight.ts needs a look`);
  const px = Buffer.from(data, "base64"), n = px.length / 8, out = Buffer.alloc(n * 6);
  for (let c = 0; c < 3; c++) {
    let was = 0;
    for (let i = 0; i < n; i++) {
      const v = (px.readUInt16LE(i * 8 + c * 2) + 2) & 0xfffc, d = (v - was) & 0xffff;
      was = v;
      out[c * 2 * n + i] = d & 0xff;
      out[(c * 2 + 1) * n + i] = d >> 8;
    }
  }
  const file = gzipSync(out, { level: 9 });
  writeFileSync("src/next/world/room-light.bin", file);
  console.log(`three.js r${revision}: ${file.length} bytes`);
} finally {
  await browser.close();
  server.close();
}
