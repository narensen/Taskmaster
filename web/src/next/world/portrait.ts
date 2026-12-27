import { NeutralToneMapping, DirectionalLight, HemisphereLight, PMREMGenerator, PerspectiveCamera, Scene, WebGLRenderer } from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import type { BotShape } from "../store/types";
import { Character } from "./character";
import type { PortraitPose } from "./portraits";

const PX = 112;

/** Takes one still per look, then lets the graphics context go. A still costs nothing to show or scroll. */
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

  close() {
    this.gl.dispose();
    this.gl.forceContextLoss();
  }
}
