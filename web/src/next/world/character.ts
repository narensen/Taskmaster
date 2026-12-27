import {
  CapsuleGeometry, Color, Group, Mesh, MeshPhysicalMaterial, MeshStandardMaterial, SphereGeometry, TorusGeometry,
  type BufferGeometry,
} from "three";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import type { BotMoodState, BotShape } from "../store/types";
import { CHARACTERS } from "../ui/characters";
import { inflate, type Surface } from "./inflate";
import { Spring } from "./motion";
import { SOLIDS, type Part, type Tone } from "./parts";
import { LIGHT } from "./quality";

/** 48 drawing units stand two metres tall in the world. */
const SCALE = 2 / 48;
const GRAVITY = 15;

interface Blueprint {
  parts: { geometry: BufferGeometry; tone: Tone; moves?: "top" | "side" | "lids" }[];
  eyeZ: number;
  mouthZ: number;
}
const blueprints = new Map<BotShape, Blueprint>();

/** Cheeks and a small smile, laid on the face wherever its eyes are. */
function face(shape: BotShape): Part[] {
  const { eyes, mouth } = CHARACTERS[shape];
  if (shape === "chad") return [];
  const x = eyes.x ?? 24;
  const s = eyes.scale;
  const y = mouth?.y ?? eyes.y + 4 * s;
  const wide = eyes.gap + 2.9 * s;
  const smile: Part = { tone: "smile", line: { d: `M${x - 1.15 * s} ${y}Q${x} ${y + 1.15 * s} ${x + 1.15 * s} ${y}`, w: 0.62 * s }, puff: 0.5, on: true };
  if (shape === "hex") return [];
  return [{ tone: "blush", dots: [[x - wide, eyes.y + 2.7 * s, 1.35 * s, 0.85 * s], [x + wide, eyes.y + 2.7 * s, 1.35 * s, 0.85 * s]], puff: 0.16, on: true }, smile];
}

function blueprint(shape: BotShape): Blueprint {
  const hit = blueprints.get(shape);
  if (hit) return hit;
  const layers: Surface[] = [];
  const top: Surface = (x, y) => layers.reduce((z, s) => Math.max(z, s(x, y)), -Infinity);
  const rawParts = [...SOLIDS[shape].parts, ...face(shape)].map((part) => {
    const { geometry, surface } = inflate(part, top);
    if (part.on) {
      const below = [...layers];
      layers.push((x, y) => below.reduce((z, s) => Math.max(z, s(x, y)), -Infinity) + Math.max(0, surface(x, y)));
    } else layers.push(surface);
    return { geometry, tone: part.tone, moves: part.moves };
  });
  // Losslessly merge static parts that share the same animation pivot and material tone to cut WebGL draw calls.
  const parts: Blueprint["parts"] = [];
  const buckets = new Map<string, { tone: Tone; moves?: "top" | "side" | "lids"; geos: BufferGeometry[] }>();
  for (const p of rawParts) {
    if (p.tone === "smile") {
      parts.push(p);
      continue;
    }
    const key = `${p.moves ?? ""}|${p.tone}`;
    const b = buckets.get(key);
    if (b) b.geos.push(p.geometry);
    else buckets.set(key, { tone: p.tone, moves: p.moves, geos: [p.geometry] });
  }
  for (const b of buckets.values()) {
    if (b.geos.length === 1) {
      parts.push({ geometry: b.geos[0]!, tone: b.tone, moves: b.moves });
    } else {
      const merged = mergeGeometries(b.geos, false)!;
      for (const g of b.geos) g.dispose();
      parts.push({ geometry: merged, tone: b.tone, moves: b.moves });
    }
  }
  const { eyes, mouth } = CHARACTERS[shape];
  const x = eyes.x ?? 24;
  const made = {
    parts,
    eyeZ: Math.max(0, top(x + eyes.gap, eyes.y)),
    mouthZ: Math.max(0, top(x, mouth?.y ?? eyes.y + 4.4 * eyes.scale)),
  };
  blueprints.set(shape, made);
  return made;
}

/** Works out the solid shape of a bot ahead of time. Each shape is worked out once. */
export const prepare = (shape: BotShape) => void blueprint(shape);

const ball = new SphereGeometry(1, 28, 20);
const pill = new CapsuleGeometry(0.5, 0.9, 10, 24);
const hoop = new TorusGeometry(22, 1.7, 16, 96);
const glintPair = (() => {
  const specs = [[0.17, 0.44, 0.42, 0.17], [-0.16, -0.32, 0.45, 0.085]] as const;
  const geos = specs.map(([x, y, z, s]) => ball.clone().scale(s, s * 1.12, s).translate(x, y, z));
  const merged = mergeGeometries(geos, false)!;
  for (const g of geos) g.dispose();
  return merged;
})();

export class Character {
  /** Feet on the ground, facing the camera. */
  readonly root = new Group();
  private readonly pose = new Group();
  private readonly feet = new Group();
  private readonly tops = new Group();
  private readonly sides = new Group();
  private readonly eyes = new Group();
  private readonly lids: Mesh[] = [];
  /** Eyeballs that belong to the drawing. They close with the lids. */
  private readonly whites = new Group();
  private readonly mouth: Mesh;
  private smile: Mesh | null = null;
  private readonly materials: MeshStandardMaterial[] = [];
  private readonly eyeHeight: number;
  private readonly eyeX: number;
  private state: BotMoodState = "rest";

  // Heavy parts are slower and overshoot less than light ones.
  private readonly yaw = new Spring(0, 90, 13);
  private readonly pitch = new Spring(0, 90, 13);
  private readonly roll = new Spring(0, 80, 10);
  private readonly tall = new Spring(1, 260, 15);
  private readonly turn = new Spring(0, 46, 11);
  private readonly topZ = new Spring(0, 130, 7);
  private readonly topX = new Spring(0, 130, 7);
  private readonly sideZ = new Spring(0, 90, 7);
  private readonly gazeX = new Spring(0, 320, 30);
  private readonly gazeY = new Spring(0, 320, 30);
  private readonly open = new Spring(1, 420, 32);

  private y = 0;
  private vy = 0;
  private crouch = -1;
  private crouchFor = 0;
  private leap = 0;
  private turns = 0;
  private hopDue = Infinity;
  private hopSize = 0;
  private waitHop = 0;
  private blinkAt = 2;
  private glanceAt = 4;
  private glanceX = 0;
  private glanceY = 0;
  private busy = false;

  constructor(readonly shape: BotShape, color: string) {
    const solid = SOLIDS[shape];
    const plan = blueprint(shape);
    const { eyes, mouth, pale } = CHARACTERS[shape];
    const body = new Color(color);
    const lum = body.r * 0.2126 + body.g * 0.7152 + body.b * 0.0722;
    const dim = shape !== "chad" && !pale && lum < 0.14;
    const tone = (t: Tone) => {
      const c = body.clone();
      if (t === "body") c.lerp(new Color("#ffffff"), 0.05);
      if (t === "shade") c.lerp(new Color("#2a1a24"), 0.4);
      if (t === "light") c.lerp(new Color("#fff6e4"), 0.72);
      if (t === "screen") c.set("#17151d");
      if (t === "blush") c.lerp(new Color("#ff7f8e"), 0.55).lerp(new Color("#ffffff"), 0.12);
      if (t === "cream") c.set("#fffaf0");
      if (t === "smile") c.set(dim ? "#fff6e8" : "#17130f");
      const shiny = t === "screen";
      // A little of its own colour from within keeps the shaded side clean, never grey.
      const look = { emissive: c, emissiveIntensity: shiny || t === "smile" ? 0 : 0.14, color: c, roughness: shiny ? 0.16 : t === "blush" ? 0.7 : 0.46 };
      // The coat of lacquer is worked out per pixel, and the body covers most of a phone's picture.
      const m = LIGHT && !shiny ? new MeshStandardMaterial({ ...look, roughness: look.roughness - 0.04 }) : new MeshPhysicalMaterial({ ...look, clearcoat: shiny ? 1 : 0.4, clearcoatRoughness: shiny ? 0.08 : 0.36 });
      this.materials.push(m);
      return m;
    };
    const tones = new Map<Tone, MeshStandardMaterial>();
    const pivot = (g: Group, at?: readonly [number, number]) => {
      const [x, y] = at ?? [24, 24];
      g.position.set(x - 24, 24 - y, 0);
      this.pose.add(g);
    };
    pivot(this.tops, solid.top);
    pivot(this.sides, solid.side);
    pivot(this.whites, [24, eyes.y]);
    for (const part of plan.parts) {
      if (!tones.has(part.tone)) tones.set(part.tone, tone(part.tone));
      const mesh = new Mesh(part.geometry, tones.get(part.tone));
      const thin = part.tone === "blush" || part.tone === "smile";
      mesh.castShadow = !thin;
      mesh.receiveShadow = !thin;
      if (part.tone === "smile") this.smile = mesh;
      const home = part.moves === "top" ? this.tops : part.moves === "side" ? this.sides : part.moves === "lids" ? this.whites : this.pose;
      if (home !== this.pose) mesh.position.copy(home.position).negate();
      home.add(mesh);
    }
    if (solid.ring) {
      const ring = new Mesh(hoop, tone("light"));
      ring.rotation.set(-1.2, 0.3, 0);
      ring.scale.z = 0.7;
      ring.castShadow = true;
      ring.receiveShadow = true;
      this.sides.add(ring);
    }

    this.eyeX = (eyes.x ?? 24) - 24;
    const glow = shape === "chad";
    const ink = new MeshPhysicalMaterial({ color: glow ? "#fffdf5" : "#17130f", roughness: 0.1, clearcoat: 1, clearcoatRoughness: 0.04, emissive: glow ? "#fff2dc" : "#000000", emissiveIntensity: 0.75 });
    const glint = new MeshStandardMaterial({ color: "#ffffff", emissive: "#ffffff", emissiveIntensity: 0.6 });
    const white = new MeshPhysicalMaterial({ color: "#fffaf0", roughness: 0.3, clearcoat: 0.8 });
    this.materials.push(ink, glint, white);
    this.eyeHeight = (4.6 * eyes.scale) / 1.9;
    this.eyes.position.set(this.eyeX, 24 - eyes.y, plan.eyeZ);
    for (const side of [-1, 1]) {
      const eye = new Mesh(pill, ink);
      eye.position.x = side * eyes.gap;
      eye.scale.set(2.6 * eyes.scale, this.eyeHeight, 1.3 * eyes.scale);
      if (!glow) {
        eye.add(new Mesh(glintPair, glint));
      }
      // On a dark body the eyes need whites to be seen at all.
      if (dim && shape !== "hex") {
        const back = new Mesh(pill, white);
        back.scale.set(1.62, 1.3, 0.8);
        back.position.z = -0.24;
        eye.add(back);
      }
      this.lids.push(eye);
      this.eyes.add(eye);
    }
    this.pose.add(this.eyes);
    const size = mouth?.scale ?? eyes.scale;
    this.mouth = new Mesh(ball, ink);
    this.mouth.position.set(this.eyeX, 24 - (mouth?.y ?? eyes.y + 4.4 * eyes.scale), plan.mouthZ);
    this.mouth.scale.set(1.7 * size, 0.4, 0.7);
    this.mouth.visible = false;
    this.pose.add(this.mouth);

    // Everything turns and squashes around the feet, so it stays on the ground.
    this.pose.position.y = solid.foot - 24;
    this.feet.add(this.pose);
    this.feet.scale.setScalar(SCALE);
    this.root.add(this.feet);
  }

  /** How high it is off the ground, for the shadow under it. */
  get height() { return this.y; }
  /** True while something moves fast enough to need every frame. */
  get lively() { return this.busy; }

  setState(state: BotMoodState, now: number) {
    if (state === this.state) return;
    const was = this.state;
    this.state = state;
    this.waitHop = now + 0.5;
    this.glanceAt = now + 2.5;
    if (now >= 0) {
      if (state === "working") this.hop(now, 0.3);
      else if (was === "working" && state === "rest") this.hop(now, 0.12);
    }
    for (const m of this.materials) m.envMapIntensity = state === "stopped" ? 0.35 : 1;
  }

  /** Crouch, jump, land. `now` may lie ahead. */
  hop(now: number, size = 0.45) {
    this.hopDue = now;
    this.hopSize = size;
  }

  spin(now: number, size = 0.62) {
    this.hop(now, size);
    this.turns = 1;
  }

  private jump(dt: number, now: number) {
    if (now >= this.hopDue && this.y === 0 && this.crouch < 0) {
      this.hopDue = Infinity;
      this.crouch = 0;
      this.crouchFor = 0.1 + this.hopSize * 0.08;
      this.leap = this.hopSize;
    }
    if (this.crouch >= 0) {
      this.crouch += dt;
      if (this.crouch >= this.crouchFor) {
        this.crouch = -1;
        this.vy = Math.sqrt(2 * GRAVITY * this.leap);
        this.tall.v = 3.2 * Math.sqrt(this.leap);
        if (this.turns) {
          this.turn.x -= Math.PI * 2 * this.turns;
          this.turns = 0;
        }
      }
    }
    if (this.vy !== 0 || this.y > 0) {
      this.y += this.vy * dt - 0.5 * GRAVITY * dt * dt;
      this.vy -= GRAVITY * dt;
      if (this.y <= 0) {
        // The speed of the landing goes into the squash, and from there into the loose parts.
        const hit = -this.vy;
        this.y = 0;
        this.vy = 0;
        this.tall.v = -hit * 0.95;
        this.topX.v += hit * 1.1;
        this.sideZ.v += hit * 0.7;
        if (hit > 3.6) this.hop(now + 0.12, 0.035);
      }
    }
  }

  /** O(1) for one character: eleven springs and a dozen transforms. `lookX`/`lookY` run from -1 to 1. */
  update(now: number, dt: number, lookX: number, lookY: number, level: number) {
    const s = this.state;
    const work = s === "working";
    const out = s === "asleep" || s === "stopped";

    // Left alone, it looks around now and then.
    if (now > this.glanceAt) {
      const home = this.glanceX !== 0;
      this.glanceX = home ? 0 : (Math.random() < 0.5 ? -1 : 1) * (0.35 + Math.random() * 0.5);
      this.glanceY = home ? 0 : (Math.random() - 0.6) * 0.7;
      this.glanceAt = now + (home ? 4 + Math.random() * 5 : 0.9 + Math.random() * 1.1);
      this.blinkAt = Math.min(this.blinkAt, now + 0.05);
      if (home && !work && !out && Math.random() < 0.25) this.hop(now + 0.2, 0.09);
    }
    const free = !work && !out;
    const lx = Math.max(-1, Math.min(1, lookX + (free ? this.glanceX : 0)));
    const ly = Math.max(-1, Math.min(1, lookY + (free ? this.glanceY : 0)));

    // At the desk it types in bursts, and leans back between them to read.
    const beat = Math.sin(now * 0.62) + Math.sin(now * 1.07 + 1);
    const types = work && beat > -0.35;
    const tap = types ? Math.abs(Math.sin(now * 8.4)) : 0;
    const wantYaw = work ? 0.8 + (types ? 0 : -0.16) : out ? 0.12 : lx * 0.55;
    const wantPitch = work ? (types ? 0.1 : -0.05) : s === "asleep" ? 0.13 : s === "stopped" ? 0.17 : ly * 0.15;
    const wantRoll = s === "listening" ? 0.15 : s === "asleep" ? 0.09 : work ? Math.sin(now * 4.2) * (types ? 0.022 : 0.008) : -lx * 0.03;
    this.yaw.step(wantYaw, dt);
    this.pitch.step(wantPitch, dt);
    this.roll.step(wantRoll, dt);
    this.turn.step(0, dt);

    if (s === "waiting" && now > this.waitHop) {
      this.waitHop = now + 2.7;
      this.hop(now, 0.26);
    }
    this.jump(dt, now);

    const air = this.y > 0 ? 1 + Math.min(0.1, Math.abs(this.vy) * 0.018) : 1;
    const breath = s === "asleep" ? Math.sin(now * 1.35) * 0.03 : s === "stopped" ? -0.02 : Math.sin(now * 2) * 0.011;
    const down = this.crouch >= 0 ? -0.24 * Math.min(1, 0.45 + this.leap) : 0;
    const voice = s === "listening" ? level * 0.07 : s === "speaking" ? level * 0.12 : 0;
    const tall = Math.max(0.62, Math.min(1.35, this.tall.step(air + breath + down + voice - tap * 0.014, dt)));
    const wide = 1 / Math.sqrt(tall);
    this.feet.scale.set(SCALE * wide, SCALE * tall, SCALE * wide);
    this.root.position.y = this.y;
    this.root.rotation.set(this.pitch.x, this.yaw.x + this.turn.x, this.roll.x, "YXZ");

    // Ears, leaves, tails and tentacles trail behind the body that carries them.
    const swing = (this.yaw.v + this.turn.v) * 0.045;
    const drift = s === "stopped" ? 0 : 1;
    this.tops.rotation.z = this.topZ.step(swing + Math.sin(now * 1.6) * 0.035 * drift + tap * 0.03, dt);
    this.tops.rotation.x = this.topX.step(-this.vy * 0.035, dt);
    this.sides.rotation.z = this.sideZ.step(-swing * 0.8 + Math.sin(now * 1.25 + 1) * 0.035 * drift, dt);
    this.sides.rotation.y = Math.sin(now * 0.9) * 0.05 * drift - swing * 0.6;

    if (now > this.blinkAt + 0.13) {
      // Every few blinks comes in a pair.
      this.blinkAt = now + (Math.random() < 0.18 ? 0.16 : 2.2 + Math.random() * 3.8);
    }
    const blink = !out && now > this.blinkAt && now < this.blinkAt + 0.1;
    const wantOpen = out ? 0.1 : blink ? 0.06 : work ? 0.84 : s === "waiting" || s === "listening" ? 1.14 : 1;
    const open = Math.max(0.06, this.open.step(wantOpen, blink ? dt * 1.8 : dt));
    for (const lid of this.lids) lid.scale.y = this.eyeHeight * open;
    this.whites.scale.y = Math.min(1.04, 0.05 + open * 0.95);
    this.whites.visible = open > 0.16;
    // The eyes get there before the head does.
    const read = work ? ((now * 0.9) % 1) * 1.5 - 0.75 : 0;
    this.eyes.position.x = this.eyeX + this.gazeX.step(out ? 0 : work ? read : lx * 1.15, dt);
    this.eyes.position.y = 24 - CHARACTERS[this.shape].eyes.y + this.gazeY.step(out ? 0 : work ? -0.35 : -ly * 0.7, dt);

    const speaks = s === "speaking";
    this.mouth.visible = speaks;
    this.mouth.scale.y = 0.35 + level * 2.6;
    if (this.smile) this.smile.visible = !speaks && !out;

    this.busy =
      this.y > 0 || this.crouch >= 0 || this.hopDue !== Infinity || blink ||
      // Typing is small and steady, so the calm rate is enough for it.
      (!work && Math.abs(this.tall.v) > 0.2) || Math.abs(this.yaw.v) > 0.12 || Math.abs(this.turn.v) > 0.12 || Math.abs(this.topX.v) > 0.5 || (!work && Math.abs(this.gazeX.v) > 1.2);
  }

  dispose() {
    for (const m of this.materials) m.dispose();
  }
}
