import {
  CapsuleGeometry, Color, DirectionalLight, Group, HemisphereLight, Mesh, MeshPhysicalMaterial, MeshStandardMaterial, NeutralToneMapping, PCFShadowMap, PMREMGenerator,
  PerspectiveCamera, Scene, WebGLRenderer,
} from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";

/** The app icon: the first bot in front of an evening sun. Smoother than the one on the island, as it is seen from closer. Only `scripts/icon.mjs` loads this.
 *  `full` leaves out the tile and draws to every edge, smaller, for Android, which cuts its own shape. */
export function drawIcon(size = 1024, full = false): string {
  const big = size * 2;
  const k = full ? 0.72 : 1;
  const gl = new WebGLRenderer({ alpha: true, antialias: true, preserveDrawingBuffer: true });
  gl.setSize(big, big, false);
  gl.toneMapping = NeutralToneMapping;
  gl.shadowMap.enabled = true;
  gl.shadowMap.type = PCFShadowMap;
  const scene = new Scene();
  scene.environment = new PMREMGenerator(gl).fromScene(new RoomEnvironment(), 0.03).texture;
  scene.environmentIntensity = 0.42;

  const skin = new MeshPhysicalMaterial({ color: "#ec4f16", roughness: 0.42, clearcoat: 0.35, clearcoatRoughness: 0.4 });
  const glass = new MeshPhysicalMaterial({ color: "#120a1c", roughness: 0.12, clearcoat: 1, clearcoatRoughness: 0.08 });
  const light = new MeshStandardMaterial({ color: "#fff4e0", emissive: new Color("#ffe9c8"), emissiveIntensity: 0.55, roughness: 0.4 });
  const solid = (g: ConstructorParameters<typeof Mesh>[0], m: MeshStandardMaterial) => Object.assign(new Mesh(g, m), { castShadow: true, receiveShadow: true });

  const head = new Group();
  const visor = solid(new RoundedBoxGeometry(1.62, 0.86, 0.5, 20, 0.25), glass);
  visor.position.z = 0.36;
  head.add(solid(new RoundedBoxGeometry(2.12, 1.32, 1.06, 24, 0.44), skin), visor);
  for (const x of [-0.31, 0.31]) {
    const eye = new Mesh(new CapsuleGeometry(0.105, 0.2, 16, 32), light);
    eye.scale.z = 0.35;
    eye.position.set(x, 0.01, 0.605);
    head.add(eye);
  }
  head.position.y = 1.52;
  head.rotation.set(-0.05, -0.42, 0.045);
  const neck = solid(new CapsuleGeometry(0.24, 0.5, 12, 48), skin);
  neck.position.y = 0.75;
  const body = solid(new RoundedBoxGeometry(1.5, full ? 4.5 : 1.5, 1, 24, 0.46), skin);
  body.position.y = full ? -1.53 : -0.03;
  body.rotation.y = -0.3;
  scene.add(head, neck, body);

  const key = new DirectionalLight("#fff0dc", 3);
  key.position.set(-3, 5, 5);
  key.castShadow = true;
  key.shadow.mapSize.set(4096, 4096);
  key.shadow.radius = 9;
  key.shadow.normalBias = 0.03;
  Object.assign(key.shadow.camera, { left: -2.5, right: 2.5, top: 3, bottom: -2 });
  const rim = new DirectionalLight("#ffc79a", 5);
  rim.position.set(3.6, 2.6, -3.4);
  const rim2 = new DirectionalLight("#ff9a8a", 2.4);
  rim2.position.set(-4, 1.5, -3);
  scene.add(key, rim, rim2, new HemisphereLight("#ffffff", "#8a2f4a", 0.7));
  const camera = new PerspectiveCamera(20, 1, 0.1, 30);
  camera.position.set(0, 1.62, 7.9);
  camera.lookAt(-0.02, 1.4, 0);
  camera.zoom = k;
  camera.updateProjectionMatrix();
  gl.render(scene, camera);

  const c = document.createElement("canvas");
  c.width = c.height = big;
  const x = c.getContext("2d")!;
  const m = big * 0.045;
  const w = big - m * 2;
  const tile = new Path2D();
  tile.roundRect(m, m, w, w, w * 0.235);
  x.save();
  if (!full) x.clip(tile);
  const fill = (g: CanvasGradient, stops: [number, string][]) => {
    for (const [at, color] of stops) g.addColorStop(at, color);
    x.fillStyle = g;
  };
  fill(x.createLinearGradient(0, m, 0, m + w), [[0, "#1f1040"], [0.5, "#5a1f5c"], [1, "#8c2456"]]);
  x.fillRect(0, 0, big, big);
  const [sx, sy, sr] = [big * 0.5, big * (0.5 - 0.03 * k), big * 0.385 * k];
  x.globalCompositeOperation = "screen";
  fill(x.createRadialGradient(sx, sy, sr * 0.95, sx, sy, sr * 1.75), [[0, "rgba(255,120,60,0.62)"], [0.45, "rgba(240,80,80,0.2)"], [1, "rgba(200,50,90,0)"]]);
  x.fillRect(0, 0, big, big);
  x.globalCompositeOperation = "source-over";
  fill(x.createLinearGradient(0, sy - sr, 0, sy + sr), [[0, "#fff3d2"], [0.55, "#ffd592"], [1, "#ffa95e"]]);
  x.beginPath();
  x.arc(sx, sy, sr, 0, 7);
  x.fill();
  x.drawImage(gl.domElement, 0, 0);
  // Light along the top edge, as on every key in the app.
  x.lineWidth = big * 0.009;
  const edge = x.createLinearGradient(0, m, 0, m + w * 0.4);
  edge.addColorStop(0, "rgba(255,225,240,0.42)");
  edge.addColorStop(1, "rgba(255,225,240,0)");
  x.strokeStyle = edge;
  if (!full) x.stroke(tile);
  x.restore();
  const small = document.createElement("canvas");
  small.width = small.height = size;
  const s = small.getContext("2d")!;
  s.imageSmoothingQuality = "high";
  s.drawImage(c, 0, 0, size, size);
  return small.toDataURL("image/png");
}
