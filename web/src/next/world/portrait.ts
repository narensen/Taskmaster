import { Color, NeutralToneMapping, DirectionalLight, Group, HemisphereLight, PMREMGenerator, PerspectiveCamera, Scene, SRGBColorSpace, Vector4, WebGLRenderer, WebGLRenderTarget, type Texture } from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import type { BotShape } from "../store/types";
import { getSharedStage, isWorldBusy } from "./busy";
import { Character } from "./character";
import { REEL_FRAMES, type PortraitPose, type ReelKind } from "./portraits";

const PX = 112;
/** One picture of a reel. The view is half as wide again as a still, so a jump stays inside it. */
const CELL = 120;
const wide = new PerspectiveCamera((360 / Math.PI) * Math.atan(1.5 * Math.tan(Math.PI / 18)), 1, 0.1, 30);
wide.position.set(0, 1.35, 6.35);
wide.lookAt(0, 1.0, 0);

let worker: Worker | null = null;
async function press(strip: HTMLCanvasElement): Promise<Blob | null> {
  if (typeof OffscreenCanvas !== "undefined") {
    try {
      const bitmap = await createImageBitmap(strip);
      worker ??= new Worker(new URL("./press.worker.ts", import.meta.url), { type: "module" });
      const w = worker;
      return await new Promise<Blob>((ok, no) => {
        w.onmessage = (e: MessageEvent<Blob>) => ok(e.data);
        w.onerror = no;
        w.postMessage(bitmap, [bitmap]);
      });
    } catch {
      // Done here instead.
    }
  }
  return new Promise((r) => strip.toBlob(r, "image/webp", 0.92));
}

function makeTarget(w: number, h: number): WebGLRenderTarget {
  const rt = new WebGLRenderTarget(w, h, {
    samples: 4,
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

/** Which look each picture was taken for, by a sum over its pixels. */
const takenFor = new Map<number, string>();

/**
 * Reads the target into `buf`. False when the graphics card gave nothing back, or gave back the picture of another bot:
 * then the list keeps what it shows. Once per picture, over a seventh of its pixels.
 */
function readBack(gl: WebGLRenderer, rt: WebGLRenderTarget, w: number, h: number, buf: Uint8Array, look: string): boolean {
  buf.fill(0);
  gl.readRenderTargetPixels(rt, 0, 0, w, h, buf);
  let solid = false;
  let sum = 0x811c9dc5;
  for (let i = 3; i < buf.length; i += 28) {
    if (buf[i]! <= 128) continue;
    solid = true;
    sum = Math.imul(sum ^ (i + (buf[i - 3]! << 16) + (buf[i - 2]! << 8) + buf[i - 1]!), 0x01000193);
  }
  if (!solid) return false;
  const first = takenFor.get(sum);
  if (first === undefined) takenFor.set(sum, look);
  return first === undefined || first === look;
}

/** Copy bottom-up WebGL RGBA pixels into a top-down 2D canvas, reusing ImageData when supplied. */
function blitFlipped(buf: Uint8Array, w: number, h: number, dst: CanvasRenderingContext2D, dstX = 0, reusable?: ImageData): ImageData {
  const img = reusable && reusable.width === w && reusable.height === h ? reusable : dst.createImageData(w, h);
  const out = img.data;
  const rowBytes = w * 4;
  for (let y = 0; y < h; y++) {
    const srcOff = (h - 1 - y) * rowBytes;
    out.set(buf.subarray(srcOff, srcOff + rowBytes), y * rowBytes);
  }
  dst.putImageData(img, dstX, 0);
  return img;
}

async function waitForCalm(): Promise<void> {
  while (isWorldBusy()) {
    await new Promise((r) => setTimeout(r, 100));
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
  private stillCanvas: HTMLCanvasElement | null = null;
  private stillCtx: CanvasRenderingContext2D | null = null;
  private stillImg: ImageData | null = null;
  private stripRT: WebGLRenderTarget | null = null;
  private stripBuf: Uint8Array | null = null;
  private stripCanvas: HTMLCanvasElement | null = null;
  private stripCtx: CanvasRenderingContext2D | null = null;
  private stripImg: ImageData | null = null;
  private cellRT: WebGLRenderTarget | null = null;
  private cellBuf: Uint8Array | null = null;
  private cellImg: ImageData | null = null;
  private verified = false;
  private compiled = false;
  private readonly savedViewport = new Vector4();
  private readonly savedScissor = new Vector4();
  private readonly savedClearColor = new Color();

  private readonly check = Object.assign(document.createElement("canvas"), { width: 28, height: 28 }).getContext("2d", { willReadFrequently: true })!;

  constructor() {
    const shared = getSharedStage();
    if (shared && !shared.gl.getContext().isContextLost()) {
      this.gl = shared.gl;
      this.ownsGl = false;
      this.ownEnv = null;
      this.scene.environment = shared.env;
      // The world context is already warmed and verified.
      this.verified = true;
    } else {
      this.gl = new WebGLRenderer({ alpha: true, antialias: true, stencil: false, preserveDrawingBuffer: true });
      this.ownsGl = true;
      this.gl.setSize(PX, PX, false);
      this.gl.toneMapping = NeutralToneMapping;
      this.gl.toneMappingExposure = 1.05;
      const pmrem = new PMREMGenerator(this.gl);
      this.ownEnv = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
      pmrem.dispose();
      this.scene.environment = this.ownEnv;
    }
    this.scene.environmentIntensity = 0.6;
    const key = new DirectionalLight("#fff3e0", 2.6);
    key.position.set(-2.5, 4, 5);
    this.scene.add(key, new HemisphereLight("#ffffff", "#c9a184", 0.9));
    this.camera.position.set(0, 1.35, 6.35);
    this.camera.lookAt(0, 1.0, 0);
  }

  private hasPixels(source: HTMLCanvasElement, sx = 0, sy = 0, sw = source.width, sh = source.height): boolean {
    this.check.clearRect(0, 0, 28, 28);
    this.check.drawImage(source, sx, sy, sw, sh, 0, 0, 28, 28);
    const px = this.check.getImageData(0, 0, 28, 28).data;
    let solid = 0;
    for (let i = 3; i < px.length; i += 4) if (px[i]! > 128) solid++;
    return solid > 28 * 28 * 0.14;
  }

  private withSharedTarget<T>(rt: WebGLRenderTarget, fn: () => T): T {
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

  async shoot(shape: BotShape, color: string, pose: PortraitPose): Promise<string | null> {
    const c = new Character(shape, color);
    c.setState(pose, 0);
    for (let i = 0; i < 40; i++) c.update(1, 0.05, -0.55, 0, 0);
    this.scene.add(c.root);
    let still: string | null = null;
    try {
      if (!this.ownsGl) {
        const rt = (this.stillRT ??= makeTarget(PX, PX));
        const buf = (this.stillBuf ??= new Uint8Array(PX * PX * 4));
        const canvas = (this.stillCanvas ??= Object.assign(document.createElement("canvas"), { width: PX, height: PX }));
        const ctx = (this.stillCtx ??= canvas.getContext("2d")!);
        if (!this.compiled) {
          await this.gl.compileAsync(this.scene, this.camera);
          this.compiled = true;
          await waitForCalm();
        }
        const taken = this.withSharedTarget(rt, () => {
          this.gl.clear();
          this.gl.render(this.scene, this.camera);
          return readBack(this.gl, rt, PX, PX, buf, `${shape}|${color}`);
        });
        if (!taken) return null;
        this.stillImg = blitFlipped(buf, PX, PX, ctx, 0, this.stillImg ?? undefined);
        still = canvas.toDataURL("image/png");
      } else {
        await this.gl.compileAsync(this.scene, this.camera);
        if (this.verified) {
          this.gl.render(this.scene, this.camera);
          still = this.gl.domElement.toDataURL("image/png");
        } else {
          // A graphics driver that is still starting up can leave parts out. Such a still is taken again.
          for (let go = 0; go < 4 && !still; go++) {
            if (go) await new Promise((r) => setTimeout(r, 120));
            this.gl.render(this.scene, this.camera);
            if (this.hasPixels(this.gl.domElement)) {
              this.verified = true;
              still = this.gl.domElement.toDataURL("image/png");
            }
          }
        }
      }
    } finally {
      this.scene.remove(c.root);
      c.dispose();
    }
    return still;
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

    const stripW = CELL * REEL_FRAMES;
    try {
      if (!this.ownsGl) {
        if (!this.compiled) {
          await this.gl.compileAsync(this.scene, wide);
          this.compiled = true;
          await waitForCalm();
        }
        const strip = (this.stripCanvas ??= Object.assign(document.createElement("canvas"), { width: stripW, height: CELL }));
        const pen = (this.stripCtx ??= strip.getContext("2d")!);
        const singlePass = this.gl.capabilities.maxTextureSize >= stripW;
        if (singlePass) {
          const rt = (this.stripRT ??= makeTarget(stripW, CELL));
          const buf = (this.stripBuf ??= new Uint8Array(stripW * CELL * 4));
          // Render 32 frames into the reusable GPU strip in 8-frame slices so the main thread never stalls, then read back once.
          let taken = false;
          for (let slice = 0; slice < REEL_FRAMES; slice += 8) {
            if (slice > 0) await waitForCalm();
            if (!this.stripRT) return null;
            const end = Math.min(REEL_FRAMES, slice + 8);
            this.withSharedTarget(rt, () => {
              this.gl.autoClear = false;
              this.gl.setScissorTest(true);
              if (slice === 0) {
                this.gl.setViewport(0, 0, stripW, CELL);
                this.gl.setScissor(0, 0, stripW, CELL);
                this.gl.clear();
              }
              for (let i = slice; i < end; i++) {
                const at = i / REEL_FRAMES;
                const looks = (kind === "hello" && at > 0.02 && at < 0.66) || (kind === "glance" && at > 0.12 && at < 0.55);
                const x = i * CELL;
                this.gl.setViewport(x, 0, CELL, CELL);
                this.gl.setScissor(x, 0, CELL, CELL);
                this.gl.render(this.scene, wide);
                for (let k = 0; k < 3; k++) c.update((now += 1 / 72), 1 / 72, looks ? 0.95 : side, looks && kind === "hello" ? -0.35 : 0, 0);
              }
              if (end === REEL_FRAMES) taken = readBack(this.gl, rt, stripW, CELL, buf, `${shape}|${color}`);
            });
            if (end < REEL_FRAMES) await new Promise((r) => setTimeout(r, 8));
          }
          if (!taken) return null;
          this.stripImg = blitFlipped(buf, stripW, CELL, pen, 0, this.stripImg ?? undefined);
        } else {
          const rt = (this.cellRT ??= makeTarget(CELL, CELL));
          const buf = (this.cellBuf ??= new Uint8Array(CELL * CELL * 4));
          for (let i = 0; i < REEL_FRAMES; i++) {
            const at = i / REEL_FRAMES;
            const looks = (kind === "hello" && at > 0.02 && at < 0.66) || (kind === "glance" && at > 0.12 && at < 0.55);
            const taken = this.withSharedTarget(rt, () => {
              this.gl.clear();
              this.gl.render(this.scene, wide);
              return readBack(this.gl, rt, CELL, CELL, buf, `${shape}|${color}`);
            });
            if (!taken) return null;
            this.cellImg = blitFlipped(buf, CELL, CELL, pen, i * CELL, this.cellImg ?? undefined);
            for (let k = 0; k < 3; k++) c.update((now += 1 / 72), 1 / 72, looks ? 0.95 : side, looks && kind === "hello" ? -0.35 : 0, 0);
            if (i % 8 === 7) await new Promise((r) => setTimeout(r, 8));
          }
        }
        const blob = await press(strip);
        return blob && URL.createObjectURL(blob);
      }

      const singlePass = this.gl.capabilities.maxTextureSize >= stripW;
      if (singlePass) {
        // Render all 32 frames directly into one WebGL strip canvas so GPU->CPU transfer happens once instead of 32 times.
        this.gl.setSize(stripW, CELL, false);
        await this.gl.compileAsync(this.scene, wide);
        this.gl.autoClear = false;
        this.gl.setScissorTest(true);
        this.gl.setViewport(0, 0, stripW, CELL);
        this.gl.setScissor(0, 0, stripW, CELL);
        this.gl.clear();
        for (let i = 0; i < REEL_FRAMES; i++) {
          const at = i / REEL_FRAMES;
          const looks = (kind === "hello" && at > 0.02 && at < 0.66) || (kind === "glance" && at > 0.12 && at < 0.55);
          const x = i * CELL;
          this.gl.setViewport(x, 0, CELL, CELL);
          this.gl.setScissor(x, 0, CELL, CELL);
          this.gl.render(this.scene, wide);
          for (let k = 0; k < 3; k++) c.update((now += 1 / 72), 1 / 72, looks ? 0.95 : side, looks && kind === "hello" ? -0.35 : 0, 0);
          if (i % 8 === 7) await new Promise((r) => setTimeout(r, 8));
        }
        if (!this.verified) {
          if (!this.hasPixels(this.gl.domElement, 0, 0, CELL, CELL)) return null;
          this.verified = true;
        }
        const blob = await press(this.gl.domElement);
        return blob && URL.createObjectURL(blob);
      }

      this.gl.setSize(CELL, CELL, false);
      await this.gl.compileAsync(this.scene, wide);
      const strip = Object.assign(document.createElement("canvas"), { width: stripW, height: CELL });
      const pen = strip.getContext("2d")!;
      for (let i = 0; i < REEL_FRAMES; i++) {
        const at = i / REEL_FRAMES;
        const looks = (kind === "hello" && at > 0.02 && at < 0.66) || (kind === "glance" && at > 0.12 && at < 0.55);
        this.gl.render(this.scene, wide);
        pen.drawImage(this.gl.domElement, i * CELL, 0);
        for (let k = 0; k < 3; k++) c.update((now += 1 / 72), 1 / 72, looks ? 0.95 : side, looks && kind === "hello" ? -0.35 : 0, 0);
        // A few pictures at a time, between the page's own frames.
        if (i % 4 === 3) await new Promise((r) => setTimeout(r, 12));
      }
      if (!this.verified) {
        if (!this.hasPixels(strip, 0, 0, CELL, CELL)) return null;
        this.verified = true;
      }
      const blob = await press(strip);
      return blob && URL.createObjectURL(blob);
    } finally {
      this.scene.remove(turned);
      c.dispose();
      if (this.ownsGl) {
        this.gl.setScissorTest(false);
        this.gl.autoClear = true;
        this.gl.setSize(PX, PX, false);
        this.gl.setViewport(0, 0, PX, PX);
      }
    }
  }

  close() {
    this.stillRT?.dispose();
    this.stillRT = null;
    this.stillBuf = null;
    this.stillImg = null;
    this.stripRT?.dispose();
    this.stripRT = null;
    this.stripBuf = null;
    this.stripImg = null;
    this.cellRT?.dispose();
    this.cellRT = null;
    this.cellBuf = null;
    this.cellImg = null;
    this.scene.environment = null;
    if (this.ownEnv) this.ownEnv.dispose();
    if (this.ownsGl) {
      this.gl.dispose();
      this.gl.forceContextLoss();
    }
  }
}
