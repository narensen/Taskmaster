import {
  CapsuleGeometry, Color, Group, Mesh, MeshPhysicalMaterial, MeshStandardMaterial, SphereGeometry, TorusGeometry,
  type BufferGeometry,
} from "three";
import type { BotMoodState, BotShape } from "../store/types";
import { CHARACTERS } from "../ui/characters";
import { inflate, type Surface } from "./inflate";
import { SOLIDS, type Tone } from "./parts";

/** 48 drawing units stand two metres tall in the world. */
const SCALE = 2 / 48;

interface Blueprint {
  parts: { geometry: BufferGeometry; tone: Tone; moves?: "top" | "side" }[];
  eyeZ: number;
  mouthZ: number;
}
const blueprints = new Map<BotShape, Blueprint>();

function blueprint(shape: BotShape): Blueprint {
  const hit = blueprints.get(shape);
  if (hit) return hit;
  const solid = SOLIDS[shape];
  const layers: Surface[] = [];
  const top: Surface = (x, y) => layers.reduce((z, s) => Math.max(z, s(x, y)), -Infinity);
  const parts = solid.parts.map((part) => {
    const { geometry, surface } = inflate(part, top);
    if (part.on) {
      const below = [...layers];
      layers.push((x, y) => below.reduce((z, s) => Math.max(z, s(x, y)), -Infinity) + Math.max(0, surface(x, y)));
    } else layers.push(surface);
    return { geometry, tone: part.tone, moves: part.moves };
  });
  const { eyes, mouth } = CHARACTERS[shape];
  const x = eyes.x ?? 24;
  const made = {
    parts,
    eyeZ: Math.max(0, top(x + eyes.gap, eyes.y)),
    mouthZ: Math.max(0, top(x, mouth?.y ?? eyes.y + 4.8 * eyes.scale)),
  };
  blueprints.set(shape, made);
  return made;
}

const ball = new SphereGeometry(1, 20, 14);
const pill = new CapsuleGeometry(0.5, 0.9, 6, 16);
const hoop = new TorusGeometry(22, 1.7, 12, 72);

export class Character {
  /** Feet on the ground, facing the camera. */
  readonly root = new Group();
  private readonly pose = new Group();
  private readonly tops = new Group();
  private readonly sides = new Group();
  private readonly eyes = new Group();
  private readonly lids: Mesh[] = [];
  private readonly mouth: Mesh;
  private readonly materials: MeshStandardMaterial[] = [];
  private readonly body: Color;
  private state: BotMoodState = "rest";
  private yaw = 0;
  private pitch = 0;
  private roll = 0;
  private open = 1;
  private hopAt = -10;
  private hopSize = 0;
  private spinAt = -10;
  private blinkAt = 2;
  private eyeHeight: number;

  constructor(readonly shape: BotShape, color: string) {
    const solid = SOLIDS[shape];
    const plan = blueprint(shape);
    const { eyes, mouth, pale } = CHARACTERS[shape];
    this.body = new Color(color);
    const tone = (t: Tone) => {
      const c = this.body.clone();
      if (t === "shade") c.lerp(new Color("#2a1a14"), 0.42);
      if (t === "light") c.lerp(new Color("#fff6e4"), 0.68);
      if (t === "screen") c.set("#17151d");
      if (t === "cream") c.set("#fffaf0");
      const m = new MeshPhysicalMaterial({
        color: c,
        roughness: t === "screen" ? 0.18 : 0.42,
        clearcoat: t === "screen" ? 1 : 0.55,
        clearcoatRoughness: 0.28,
      });
      this.materials.push(m);
      return m;
    };
    const tones = new Map<Tone, MeshStandardMaterial>();
    const pivot = (g: Group, at?: readonly [number, number]) => {
      const [x, y] = at ?? [24, 24];
      g.position.set(x - 24, 24 - y, 0);
      this.pose.add(g);
      return g;
    };
    pivot(this.tops, solid.top);
    pivot(this.sides, solid.side);
    for (const part of plan.parts) {
      if (!tones.has(part.tone)) tones.set(part.tone, tone(part.tone));
      const mesh = new Mesh(part.geometry, tones.get(part.tone));
      mesh.castShadow = true;
      mesh.receiveShadow = true;
      const home = part.moves === "top" ? this.tops : part.moves === "side" ? this.sides : this.pose;
      if (home !== this.pose) mesh.position.copy(home.position).negate();
      home.add(mesh);
    }
    if (solid.ring) {
      const ring = new Mesh(hoop, tone("light"));
      ring.rotation.set(1.28, 0.42, 0);
      ring.scale.z = 1.5;
      ring.castShadow = true;
      this.sides.add(ring);
    }

    const cx = (eyes.x ?? 24) - 24;
    const lum = this.body.r * 0.2126 + this.body.g * 0.7152 + this.body.b * 0.0722;
    const bright = shape === "chad" || (!pale && lum < 0.035);
    const ink = new MeshPhysicalMaterial({ color: bright ? "#fffdf5" : "#17130f", roughness: 0.12, clearcoat: 1, emissive: shape === "chad" ? "#fff2dc" : "#000000", emissiveIntensity: 0.7 });
    const glint = new MeshStandardMaterial({ color: "#ffffff", emissive: "#ffffff", emissiveIntensity: 0.6 });
    this.materials.push(ink, glint);
    this.eyeHeight = 4.4 * eyes.scale;
    this.eyes.position.set(cx, 24 - eyes.y, plan.eyeZ);
    for (const side of [-1, 1]) {
      const eye = new Mesh(pill, ink);
      eye.position.x = side * eyes.gap;
      eye.scale.set(2.5 * eyes.scale, this.eyeHeight / 1.9, 1.5 * eyes.scale);
      if (!bright) {
        const g = new Mesh(ball, glint);
        g.position.set(0.16, 0.42, 0.42);
        g.scale.set(0.15, 0.17, 0.15);
        eye.add(g);
      }
      this.lids.push(eye);
      this.eyes.add(eye);
    }
    this.pose.add(this.eyes);
    const size = mouth?.scale ?? eyes.scale;
    this.mouth = new Mesh(ball, ink);
    this.mouth.position.set(cx, 24 - (mouth?.y ?? eyes.y + 4.8 * eyes.scale), plan.mouthZ);
    this.mouth.scale.set(1.9 * size, 0.4, 0.8);
    this.mouth.visible = false;
    this.pose.add(this.mouth);

    // Turn around the feet, so squash and tilt stay on the ground.
    this.pose.position.y = solid.foot - 24;
    const feet = new Group();
    feet.add(this.pose);
    feet.scale.setScalar(SCALE);
    this.root.add(feet);
    this.feet = feet;
  }
  private readonly feet: Group;

  setState(state: BotMoodState, now: number) {
    if (state === this.state) return;
    const was = this.state;
    this.state = state;
    if (state === "working" || (was === "working" && state === "rest")) this.hop(now, 0.5);
    const faded = state === "stopped";
    for (const m of this.materials) m.envMapIntensity = faded ? 0.35 : 1;
  }

  hop(now: number, size = 0.7) {
    this.hopAt = now;
    this.hopSize = size;
  }

  spin(now: number) {
    this.hop(now, 0.85);
    this.spinAt = now;
  }

  /** O(1) work for one character: a dozen transforms. `lookX`/`lookY` run from -1 to 1. */
  update(now: number, dt: number, lookX: number, lookY: number, level: number) {
    const s = this.state;
    const ease = 1 - Math.exp(-dt * 7);
    const busy = s === "working";
    const wantYaw = busy ? 0.78 + Math.sin(now * 0.9) * 0.1 : s === "asleep" || s === "stopped" ? 0.15 : lookX * 0.62;
    const wantPitch = busy ? 0.1 : s === "asleep" ? 0.12 : s === "stopped" ? 0.16 : lookY * 0.18;
    const wantRoll = s === "listening" ? 0.14 : s === "asleep" ? 0.1 : busy ? Math.sin(now * 5.6) * 0.035 : 0;
    this.yaw += (wantYaw - this.yaw) * ease;
    this.pitch += (wantPitch - this.pitch) * ease;
    this.roll += (wantRoll - this.roll) * ease;

    if (s === "waiting" && now - this.hopAt > 2.6) this.hop(now, 0.38);

    // One hop: a squash, a flight and a landing, in 0.62 s.
    const p = (now - this.hopAt) / 0.62;
    let y = 0;
    let stretch = 1;
    if (p >= 0 && p < 1.5) {
      if (p < 1) {
        y = 4 * p * (1 - p) * this.hopSize;
        stretch = 1 + 0.12 * Math.cos(p * Math.PI * 2) * this.hopSize;
      } else stretch = 1 - 0.2 * this.hopSize * Math.sin((p - 1) * 2 * Math.PI) * (1.5 - p) * 2;
    }
    const breath = s === "asleep" ? Math.sin(now * 1.5) * 0.028 : s === "stopped" ? 0 : Math.sin(now * 2.3) * 0.012;
    if (busy) y += Math.abs(Math.sin(now * 5.6)) * 0.035;
    if (s === "speaking") y += level * 0.16;
    if (s === "listening") stretch += level * 0.07;
    const tall = stretch + breath;
    this.feet.scale.set(SCALE / Math.sqrt(tall), SCALE * tall, SCALE / Math.sqrt(tall));
    this.root.position.y = y;
    const sp = Math.min(1, Math.max(0, (now - this.spinAt) / 0.7));
    const turn = sp < 1 ? (1 - (1 - sp) ** 3) * Math.PI * 2 : 0;
    this.root.rotation.set(this.pitch, this.yaw + turn, this.roll, "YXZ");

    const lively = busy || s === "speaking" || s === "listening" ? 1 : s === "stopped" ? 0 : 0.35;
    this.tops.rotation.z = Math.sin(now * (busy ? 4.8 : 1.7)) * 0.07 * lively;
    this.sides.rotation.z = Math.sin(now * (busy ? 3.7 : 1.3) + 1) * 0.05 * lively;
    this.sides.rotation.y = Math.sin(now * 1.1) * 0.08 * lively;

    if (now > this.blinkAt + 0.16) this.blinkAt = now + 2.4 + Math.random() * 3.6;
    const shut = s === "asleep" || s === "stopped";
    const blink = now > this.blinkAt ? 0.08 : 1;
    const wantOpen = shut ? 0.1 : busy ? 0.78 : s === "waiting" || s === "listening" ? 1.16 : 1;
    this.open += (wantOpen - this.open) * Math.min(1, ease * 2);
    const tallEye = (this.eyeHeight / 1.9) * Math.min(this.open, blink);
    for (const lid of this.lids) lid.scale.y = tallEye;
    this.eyes.position.x = (CHARACTERS[this.shape].eyes.x ?? 24) - 24 + (busy ? Math.sin(now * 2.4) * 0.7 : shut ? 0 : lookX * 0.9);
    this.mouth.visible = s === "speaking";
    this.mouth.scale.y = 0.35 + level * 2.6;
  }

  dispose() {
    for (const m of this.materials) m.dispose();
  }
}
