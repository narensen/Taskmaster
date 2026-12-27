import { AmbientLight, Color, DirectionalLight, Group, HemisphereLight, Mesh, MeshStandardMaterial, NeutralToneMapping, PCFShadowMap, PMREMGenerator, PerspectiveCamera, Scene, SphereGeometry, WebGLRenderer, type Object3D } from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import { Character } from "./character";
import { buildIsland } from "./island";

const W = 560;
const H = 520;

/** The pieces of the opening screen, seen by one camera so they fit on each other. Only `scripts/boot.mjs` loads this. */
export async function drawBoot() {
  const gl = new WebGLRenderer({ alpha: true, antialias: true, preserveDrawingBuffer: true });
  gl.setSize(W * 3, H * 3, false);
  gl.toneMapping = NeutralToneMapping;
  gl.shadowMap.enabled = true;
  gl.shadowMap.type = PCFShadowMap;
  const scene = new Scene();
  scene.environment = new PMREMGenerator(gl).fromScene(new RoomEnvironment(), 0.04).texture;
  scene.environmentIntensity = 0.45;
  const key = new DirectionalLight("#fff0d6", 2.4);
  key.position.set(-3.5, 6, 5);
  key.castShadow = true;
  key.shadow.mapSize.set(4096, 4096);
  key.shadow.radius = 8;
  key.shadow.normalBias = 0.03;
  Object.assign(key.shadow.camera, { left: -3.4, right: 3.4, top: 3.4, bottom: -3.4 });
  const rim = new DirectionalLight("#ffb795", 2);
  rim.position.set(4, 3, -5);
  scene.add(key, rim, new HemisphereLight("#ffffff", "#c9a184", 0.85), new AmbientLight("#ffffff", 0.2));
  const camera = new PerspectiveCamera(24, W / H, 0.1, 60);
  camera.position.set(0, 4.35, 12.9);
  camera.lookAt(0, 0.33, 0);

  const isle = new Group();
  const { land, drift } = buildIsland("chad", "#e65a24", "taskmaster-pa");
  const ground = new MeshStandardMaterial({ vertexColors: true, roughness: 0.78 });
  for (const g of [land, drift]) isle.add(Object.assign(new Mesh(g, ground), { castShadow: true, receiveShadow: true }));
  const bot = new Character("chad", "#FF692C");
  const stand = new Group();
  stand.position.set(-0.35, 0, 0.1);
  stand.add(bot.root);
  const cloud = new Group();
  const white = new MeshStandardMaterial({ color: "#ffffff", roughness: 1, emissive: new Color("#fbe6dc"), emissiveIntensity: 0.25 });
  for (const [x, y, s] of [[0, 0, 0.62], [0.68, -0.08, 0.45], [-0.66, -0.1, 0.42], [0.24, 0.24, 0.46], [-0.26, 0.2, 0.36], [1.12, -0.16, 0.26], [-1.06, -0.17, 0.24]] as const) {
    const puff = new Mesh(new SphereGeometry(1, 48, 32), white);
    puff.position.set(x, y + 0.6, x * 0.12);
    puff.scale.set(s, s * 0.8, s * 0.7);
    cloud.add(puff);
  }

  const shot = async (o: Object3D, quality: number, crop: [number, number, number, number] = [0, 0, W, H]) => {
    scene.add(o);
    await gl.compileAsync(scene, camera);
    gl.render(scene, camera);
    await new Promise((r) => setTimeout(r, 150));
    gl.render(scene, camera);
    scene.remove(o);
    const [x, y, w, h] = crop;
    const c = Object.assign(document.createElement("canvas"), { width: w, height: h });
    const g = c.getContext("2d")!;
    g.imageSmoothingQuality = "high";
    g.drawImage(gl.domElement, x * 3, y * 3, w * 3, h * 3, 0, 0, w, h);
    return c.toDataURL("image/webp", quality);
  };
  const settle = (state: "asleep" | "rest") => {
    bot.setState(state, -10);
    for (let i = 0; i < 60; i++) bot.update(1, 0.05, state === "rest" ? 0.12 : 0, 0.1, 0);
  };
  const out: Record<string, string> = {};
  out.isle = await shot(isle, 0.74);
  settle("asleep");
  out.asleep = await shot(stand, 0.8, BOT);
  settle("rest");
  out.awake = await shot(stand, 0.8, BOT);
  out.cloud = await shot(cloud, 0.6, [150, 130, 260, 150]);

  const font = new FontFace("Boot", "url(/node_modules/@fontsource-variable/gabarito/files/gabarito-latin-wght-normal.woff2)", { weight: "400 900" });
  document.fonts.add(await font.load());
  const name = Object.assign(document.createElement("canvas"), { width: 400, height: 88 });
  const g = name.getContext("2d")!;
  g.font = "700 72px Boot";
  g.letterSpacing = "-1.4px";
  g.textAlign = "center";
  g.fillText("Taskmaster", 200, 64);
  out.name = name.toDataURL("image/webp", 0.6);
  return out;
}

/** The part of the picture the robot stands in. */
const BOT: [number, number, number, number] = [130, 60, 240, 260];
