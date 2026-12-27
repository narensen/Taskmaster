import { NeutralToneMapping, DirectionalLight, Group, HemisphereLight, PMREMGenerator, PerspectiveCamera, Scene, WebGLRenderer } from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import type { BotShape } from "../store/types";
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

/** Takes stills and short moves of the bots. Neither costs anything to show or scroll. */
export class Studio {
  private readonly gl = new WebGLRenderer({ alpha: true, antialias: true, preserveDrawingBuffer: true });
  private readonly scene = new Scene();
  private readonly camera = new PerspectiveCamera(20, 1, 0.1, 30);

  private readonly check = Object.assign(document.createElement("canvas"), { width: 28, height: 28 }).getContext("2d", { willReadFrequently: true })!;

  constructor() {
    this.gl.setSize(PX, PX, false);
    this.gl.toneMapping = NeutralToneMapping;
    this.gl.toneMappingExposure = 1.05;
    const pmrem = new PMREMGenerator(this.gl);
    this.scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    pmrem.dispose();
    this.scene.environmentIntensity = 0.6;
    const key = new DirectionalLight("#fff3e0", 2.6);
    key.position.set(-2.5, 4, 5);
    this.scene.add(key, new HemisphereLight("#ffffff", "#c9a184", 0.9));
    this.camera.position.set(0, 1.35, 6.35);
    this.camera.lookAt(0, 1.0, 0);
  }

  async shoot(shape: BotShape, color: string, pose: PortraitPose): Promise<string | null> {
    const c = new Character(shape, color);
    c.setState(pose, 0);
    for (let i = 0; i < 40; i++) c.update(1, 0.05, -0.55, 0, 0);
    this.scene.add(c.root);
    await this.gl.compileAsync(this.scene, this.camera);
    let still: string | null = null;
    // A graphics driver that is still starting up can leave parts out. Such a still is taken again.
    for (let go = 0; go < 4 && !still; go++) {
      if (go) await new Promise((r) => setTimeout(r, 120));
      this.gl.render(this.scene, this.camera);
      this.check.clearRect(0, 0, 28, 28);
      this.check.drawImage(this.gl.domElement, 0, 0, 28, 28);
      const px = this.check.getImageData(0, 0, 28, 28).data;
      let solid = 0;
      for (let i = 3; i < px.length; i += 4) if (px[i]! > 128) solid++;
      if (solid > 28 * 28 * 0.14) still = this.gl.domElement.toDataURL("image/png");
    }
    this.scene.remove(c.root);
    c.dispose();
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
    this.gl.setSize(CELL, CELL, false);
    await this.gl.compileAsync(this.scene, wide);
    const strip = Object.assign(document.createElement("canvas"), { width: CELL * REEL_FRAMES, height: CELL });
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
    this.scene.remove(turned);
    c.dispose();
    this.gl.setSize(PX, PX, false);
    const px = pen.getImageData(CELL * 0.35, CELL * 0.35, CELL * 0.3, CELL * 0.3).data;
    let solid = 0;
    for (let i = 3; i < px.length; i += 4) if (px[i]! > 128) solid++;
    if (solid < px.length / 4 / 3) return null;
    const blob = await press(strip);
    return blob && URL.createObjectURL(blob);
  }

  close() {
    this.gl.dispose();
    this.gl.forceContextLoss();
  }
}
