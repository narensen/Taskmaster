import { Color, NeutralToneMapping, DirectionalLight, Group, HemisphereLight, PerspectiveCamera, Scene, SRGBColorSpace, Vector4, WebGLRenderer, WebGLRenderTarget, type Texture } from "three";
import type { BotShape } from "../store/types";
import { getSharedStage, isWorldBusy } from "./busy";
import { Character } from "./character";
import { REEL_FRAMES, type PortraitPose, type ReelKind } from "./portraits";
import { compileGently } from "./gently";
import { LIGHT } from "./quality";
import { roomLight } from "./roomLight";

/** A phone packs three dots into one, and shows the bots larger than a list on a computer does. */
const PX = LIGHT ? 264 : 112;
/** For the screen of a call, where the bot is most of the picture. */
export const LARGE = 640;
/** One picture of a reel. The view is half as wide again as a still, so a jump stays inside it. */
const CELL = 120;
const AT_ONCE = 2;
const wide = new PerspectiveCamera((360 / Math.PI) * Math.atan(1.5 * Math.tan(Math.PI / 18)), 1, 0.1, 30);
wide.position.set(0, 1.35, 6.35);
wide.lookAt(0, 1.0, 0);

const PRESS_IDLE_MS = 15_000;
const MAX_TAKEN_FOR = 64;
let worker: Worker | null = null;
let workerIdleTimer = 0;

function clearPressIdleTimer() {
  if (workerIdleTimer) {
    window.clearTimeout(workerIdleTimer);
    workerIdleTimer = 0;
  }
}

function terminatePressWorker() {
  clearPressIdleTimer();
  if (worker) {
    worker.terminate();
    worker = null;
  }
}

function schedulePressIdleTerminate() {
  clearPressIdleTimer();
  workerIdleTimer = window.setTimeout(() => {
    workerIdleTimer = 0;
    terminatePressWorker();
  }, PRESS_IDLE_MS);
}

/**
 * Pixels to a picture file. Transfers the RGBA buffer zero-copy to the press worker,
 * and falls back to a main-thread canvas when OffscreenCanvas is unavailable.
 */
async function press(img: ImageData): Promise<Blob | null> {
  if (typeof OffscreenCanvas !== "undefined" && !("tmHost" in globalThis)) {
    try {
      clearPressIdleTimer();
      worker ??= new Worker(new URL("./press.worker.ts", import.meta.url), { type: "module" });
      const w = worker;
      const buffer = img.data.buffer;
      const blob = await new Promise<Blob>((ok, no) => {
        w.onmessage = (e: MessageEvent<Blob>) => ok(e.data);
        w.onerror = no;
        w.postMessage({ width: img.width, height: img.height, buffer }, [buffer]);
      });
      schedulePressIdleTerminate();
      return blob;
    } catch {
      terminatePressWorker();
      // Done here instead (if buffer was not detached).
      if (img.data.byteLength === 0) return null;
    }
  }
  return new Promise((r) => canvasOf(img).toBlob(r, "image/webp", 0.92));
}

function canvasOf(img: ImageData): HTMLCanvasElement {
  const canvas = Object.assign(document.createElement("canvas"), { width: img.width, height: img.height });
  canvas.getContext("2d")!.putImageData(img, 0, 0);
  return canvas;
}

function makeTarget(w: number, h: number): WebGLRenderTarget {
  const rt = new WebGLRenderTarget(w, h, {
    samples: w <= 128 && h <= 128 ? 0 : 4,
    depthBuffer: true,
    stencilBuffer: false,
    colorSpace: SRGBColorSpace,
    // Named, or three.js pairs an RGBA8 drawing with an SRGB8 copy. The copy then brightens every colour a second time,
    // and a copy between two formats may fail and leave the last bot's picture in place.
    internalFormat: "RGBA8",
  });
  // Opt into Three.js tone mapping + sRGB shader output directly into RGBA8 (matches default framebuffer pixels).
  (rt as unknown as { isXRRenderTarget: boolean }).isXRRenderTarget = true;
  return rt;
}

/**
 * three.js throws a shader away with the last thing drawn by it. One bot stays for as long as the world does,
 * or the next strip would build the same shaders again while the camera lands.
 */
let keeper: Character | null = null;

/** Which look each picture was taken for, by a sum over its pixels. */
const takenFor = new Map<number, string>();

/**
 * Reads the target into `buf`. False when the graphics card gave nothing back, or gave back the picture of another bot:
 * then the list keeps what it shows. Once per picture, over a seventh of its pixels.
 */
function readBack(gl: WebGLRenderer, rt: WebGLRenderTarget, w: number, h: number, buf: Uint8Array, look: string): boolean {
  buf.fill(0);
  gl.readRenderTargetPixels(rt, 0, 0, w, h, buf);
  let solid = 0;
  let sum = 0x811c9dc5;
  for (let i = 3; i < buf.length; i += 28) {
    if (buf[i]! <= 128) continue;
    solid++;
    sum = Math.imul(sum ^ (i + (buf[i - 3]! << 16) + (buf[i - 2]! << 8) + buf[i - 1]!), 0x01000193);
  }
  // A driver that is still starting up can leave parts out.
  if (solid < (w * h) / 7 * 0.04) return false;
  const first = takenFor.get(sum);
  if (first === undefined) {
    if (takenFor.size >= MAX_TAKEN_FOR) {
      const oldest = takenFor.keys().next().value;
      if (oldest !== undefined) takenFor.delete(oldest);
    }
    takenFor.set(sum, look);
  }
  return first === undefined || first === look;
}

/** The graphics card hands rows out from the bottom up. */
function upright(buf: Uint8Array, w: number, h: number): ImageData {
  const img = new ImageData(w, h);
  const row = w * 4;
  for (let y = 0; y < h; y++) img.data.set(buf.subarray((h - 1 - y) * row, (h - y) * row), y * row);
  return img;
}

async function waitForCalm(): Promise<void> {
  let delay = 120;
  const deadline = performance.now() + 12_000;
  while (isWorldBusy() && performance.now() < deadline) {
    await new Promise((r) => setTimeout(r, delay));
    delay = Math.min(1000, delay * 2);
  }
}

/** Takes stills and short moves of the bots. Reuses the world's WebGL context & PMREM when active to avoid a 2nd GPU context. */
export class Studio {
  private readonly gl: WebGLRenderer;
  private readonly ownsGl: boolean;
  private readonly scene = new Scene();
  private readonly camera = new PerspectiveCamera(20, 1, 0.1, 30);
  private readonly ownEnv: Texture | null;
  private stillRT: WebGLRenderTarget | null = null;
  private stillBuf: Uint8Array | null = null;
  private stripRT: WebGLRenderTarget | null = null;
  private stripBuf: Uint8Array | null = null;
  private compiled = false;
  private readonly savedViewport = new Vector4();
  private readonly savedScissor = new Vector4();
  private readonly savedClearColor = new Color();

  constructor() {
    const shared = getSharedStage();
    if (shared && !shared.gl.getContext().isContextLost()) {
      this.gl = shared.gl;
      this.ownsGl = false;
      this.ownEnv = null;
      this.scene.environment = shared.env;
    } else {
      this.gl = new WebGLRenderer({ alpha: true, antialias: false, stencil: false });
      this.ownsGl = true;
      this.gl.setSize(PX, PX, false);
      this.gl.toneMapping = NeutralToneMapping;
      this.gl.toneMappingExposure = 1.05;
      this.ownEnv = roomLight(this.gl);
      this.scene.environment = this.ownEnv;
    }
    this.scene.environmentIntensity = 0.6;
    const key = new DirectionalLight("#fff3e0", 2.6);
    key.position.set(-2.5, 4, 5);
    this.scene.add(key, new HemisphereLight("#ffffff", "#c9a184", 0.9));
    this.camera.position.set(0, 1.35, 6.35);
    this.camera.lookAt(0, 1.0, 0);
  }

  private withTarget<T>(rt: WebGLRenderTarget, fn: () => T): T {
    const gl = this.gl;
    const prevTarget = gl.getRenderTarget();
    const prevTone = gl.toneMapping;
    const prevExp = gl.toneMappingExposure;
    const prevAutoClear = gl.autoClear;
    const prevScissorTest = gl.getScissorTest();
    const prevClearAlpha = gl.getClearAlpha();
    gl.getClearColor(this.savedClearColor);
    gl.getViewport(this.savedViewport);
    gl.getScissor(this.savedScissor);
    gl.toneMapping = NeutralToneMapping;
    gl.toneMappingExposure = 1.05;
    gl.autoClear = true;
    gl.setScissorTest(false);
    gl.setRenderTarget(rt);
    gl.setClearColor(0x000000, 0);
    try {
      return fn();
    } finally {
      gl.setClearColor(this.savedClearColor, prevClearAlpha);
      gl.setRenderTarget(prevTarget);
      gl.setViewport(this.savedViewport);
      gl.setScissor(this.savedScissor);
      gl.setScissorTest(prevScissorTest);
      gl.autoClear = prevAutoClear;
      gl.toneMapping = prevTone;
      gl.toneMappingExposure = prevExp;
    }
  }

  async shoot(shape: BotShape, color: string, pose: PortraitPose, large = false): Promise<string | null> {
    const c = new Character(shape, color);
    c.setState(pose, 0);
    let big: WebGLRenderTarget | undefined;
    // On the call screen it looks at the person.
    for (let i = 0; i < 40; i++) c.update(1, 0.05, large ? -0.12 : -0.55, 0, 0);
    this.scene.add(c.root);
    try {
      const px = large ? LARGE : PX;
      // A large one is rare, so its memory goes back right after it.
      const rt = large ? (big = makeTarget(px, px)) : (this.stillRT ??= makeTarget(px, px));
      const buf = large ? new Uint8Array(px * px * 4) : (this.stillBuf ??= new Uint8Array(px * px * 4));
      await this.compile(this.camera, rt, shape);
      for (let go = 0; go < 4; go++) {
        if (go) await new Promise((r) => setTimeout(r, 120));
        const taken = this.withTarget(rt, () => {
          this.gl.clear();
          this.gl.render(this.scene, this.camera);
          return readBack(this.gl, rt, px, px, buf, `${shape}|${color}`);
        });
        if (taken) return canvasOf(upright(buf, px, px)).toDataURL("image/png");
      }
      return null;
    } finally {
      big?.dispose();
      this.scene.remove(c.root);
      c.dispose();
    }
  }

  /** Drawing into a target takes other programs than drawing to the page, so they are made with the target in place. */
  private async compile(camera: PerspectiveCamera, rt: WebGLRenderTarget, shape: BotShape) {
    if (this.compiled) return;
    if (!this.ownsGl && !keeper) {
      keeper = new Character(shape, "#ffffff");
      this.scene.add(keeper.root);
    }
    await compileGently(this.gl, this.scene, camera, (fn) => this.withTarget(rt, fn));
    keeper?.root.removeFromParent();
    this.compiled = true;
    await waitForCalm();
  }

  /** One short move as a strip of pictures side by side. The page slides the strip, so playing it draws nothing. */
  async reel(shape: BotShape, color: string, kind: ReelKind): Promise<string | null> {
    const c = new Character(shape, color);
    const turned = new Group();
    turned.add(c.root);
    let now = 0;
    const side = kind === "wait" ? -0.2 : -0.55;
    c.setState(kind === "work" ? "working" : kind === "wait" ? "waiting" : "rest", 0);
    // At its desk it faces away. Here it has no desk, so it is turned back to be seen.
    if (kind === "work") turned.rotation.y = -0.62;
    if (kind === "glance") now = 1.85;
    if (kind === "wait") now = 0.4;
    for (let i = 0; i < 50; i++) c.update(now, 0.05, side, 0, 0);
    if (kind === "hello") c.hop(now + 0.04, 0.2);
    if (kind === "done") c.spin(now + 0.04, 0.4);
    this.scene.add(turned);

    // One row, or several on a card that takes no picture this wide. The file is one row either way.
    const across = Math.min(REEL_FRAMES, Math.floor(this.gl.capabilities.maxTextureSize / CELL));
    const w = CELL * across;
    const h = CELL * Math.ceil(REEL_FRAMES / across);
    try {
      const rt = (this.stripRT ??= makeTarget(w, h));
      await this.compile(wide, rt, shape);
      const buf = (this.stripBuf ??= new Uint8Array(w * h * 4));
      // Two pictures at a time, so the world keeps its own pace beside them.
      for (let slice = 0; slice < REEL_FRAMES; slice += AT_ONCE) {
        if (slice > 0) {
          await new Promise((r) => setTimeout(r, 16));
          await waitForCalm();
        }
        if (!this.stripRT) return null;
        const end = Math.min(REEL_FRAMES, slice + AT_ONCE);
        this.withTarget(rt, () => {
          this.gl.autoClear = false;
          if (slice === 0) this.gl.clear();
          this.gl.setScissorTest(true);
          for (let i = slice; i < end; i++) {
            const at = i / REEL_FRAMES;
            const looks = (kind === "hello" && at > 0.02 && at < 0.66) || (kind === "glance" && at > 0.12 && at < 0.55);
            const [x, y] = [(i % across) * CELL, Math.floor(i / across) * CELL];
            this.gl.setViewport(x, y, CELL, CELL);
            this.gl.setScissor(x, y, CELL, CELL);
            this.gl.render(this.scene, wide);
            for (let k = 0; k < 3; k++) c.update((now += 1 / 72), 1 / 72, looks ? 0.95 : side, looks && kind === "hello" ? -0.35 : 0, 0);
          }
        });
      }
      // Reading waits for the graphics card to finish, and the page with it, so it is given the time first.
      await new Promise((r) => setTimeout(r, 60));
      if (!this.stripRT) return null;
      const taken = this.withTarget(rt, () => readBack(this.gl, rt, w, h, buf, `${shape}|${color}`));
      if (!taken) return null;
      const strip = new ImageData(CELL * REEL_FRAMES, CELL);
      for (let i = 0; i < REEL_FRAMES; i++) {
        for (let y = 0; y < CELL; y++) {
          const from = ((Math.floor(i / across) * CELL + CELL - 1 - y) * w + (i % across) * CELL) * 4;
          strip.data.set(buf.subarray(from, from + CELL * 4), (y * strip.width + i * CELL) * 4);
        }
      }
      const blob = await press(strip);
      return blob && URL.createObjectURL(blob);
    } finally {
      this.scene.remove(turned);
      c.dispose();
    }
  }

  close() {
    this.stillRT?.dispose();
    this.stillRT = null;
    this.stillBuf = null;
    this.stripRT?.dispose();
    this.stripRT = null;
    this.stripBuf = null;
    if (keeper) {
      keeper.dispose();
      keeper = null;
    }
    terminatePressWorker();
    this.scene.environment = null;
    if (this.ownEnv) this.ownEnv.dispose();
    if (this.ownsGl) {
      this.gl.dispose();
      this.gl.forceContextLoss();
    }
  }
}
