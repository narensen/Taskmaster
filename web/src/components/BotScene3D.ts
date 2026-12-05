import * as THREE from "three";
import type { BotColors } from "../api";

export type BotModel3D =
  | "chad"
  | "milo"
  | "pip"
  | "bolt"
  | "nova"
  | "hex"
  | "rex"
  | "lumi"
  | "orb";

export type BotMood = "idle" | "listening" | "thinking" | "speaking" | "done" | "error";

export interface BotRenderConfig {
  model3d: BotModel3D;
  colors: BotColors;
  size: number;
  interactive?: boolean;
  mood?: BotMood;
}

interface BotSlot {
  id: number;
  canvas: HTMLCanvasElement;
  config: BotRenderConfig;
  visible: boolean;
  hovered: boolean;
  yaw: number;
  pitch: number;
  roll: number;
  eyeX: number;
  eyeY: number;
  hoverAmount: number;
  pokeImpulse: number;
  errorImpulse: number;
  prevMood: BotMood;
  audioLevel: number;
  blinkScale: number;
  nextBlinkAt: number;
  lastRenderAt: number;
  lastKey: string;
}

interface RigHandle {
  root: THREE.Group;
  head: THREE.Group;
  torso: THREE.Group;
  eyeGroup: THREE.Group;
  blinkTargets: THREE.Object3D[];
  orbiters: THREE.Object3D[];
  clockHands: THREE.Object3D[];
  orbDots?: THREE.Object3D[];
  orbCore?: THREE.Mesh;
  haloRing?: THREE.Mesh;
  dispose: () => void;
}

export function inferModel3D(model3d?: string | null, avatarHint?: string | null): BotModel3D {
  const m = (model3d ?? "").trim().toLowerCase();
  if (m === "dots" || m === "voice" || m === "orb") return "orb";
  if (
    m === "chad" ||
    m === "milo" ||
    m === "pip" ||
    m === "bolt" ||
    m === "nova" ||
    m === "hex" ||
    m === "rex" ||
    m === "lumi"
  ) {
    return m;
  }
  const h = (avatarHint ?? "").toLowerCase();
  if (h.includes("icon.png") || h.includes("chad")) return "chad";
  if (h.includes("meet")) return "milo";
  if (h.includes("studio")) return "pip";
  if (h.includes("routine")) return "bolt";
  if (h.includes("scout")) return "nova";
  if (h.includes("coder")) return "hex";
  if (h.includes("ops")) return "rex";
  if (h.includes("orb") || h.includes("dots")) return "orb";
  return "lumi";
}

function configKey(c: BotRenderConfig): string {
  const col = c.colors;
  return `${c.model3d}|${col.primary}|${col.secondary}|${col.accent}|${col.eyes}|${col.bg}|${col.finish}`;
}

function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}

function hexMix(hexA: string, hexB: string, t: number): THREE.Color {
  const c = new THREE.Color(hexA);
  c.lerp(new THREE.Color(hexB), t);
  return c;
}

function makeMaterial(
  hex: string,
  finish: string,
  opts?: { emissive?: string; emissiveIntensity?: number; transparent?: boolean; opacity?: number },
): THREE.MeshStandardMaterial {
  let roughness = 0.68;
  let metalness = 0.05;
  if (finish === "glossy") {
    roughness = 0.16;
    metalness = 0.08;
  } else if (finish === "metallic") {
    roughness = 0.28;
    metalness = 0.82;
  } else if (finish === "marble") {
    roughness = 0.42;
    metalness = 0.06;
  }
  return new THREE.MeshStandardMaterial({
    color: new THREE.Color(hex || "#CCCCCC"),
    roughness,
    metalness,
    emissive: opts?.emissive ? new THREE.Color(opts.emissive) : new THREE.Color(0x000000),
    emissiveIntensity: opts?.emissiveIntensity ?? 0,
    transparent: opts?.transparent ?? false,
    opacity: opts?.opacity ?? 1,
  });
}

function createStarShape(outer = 0.24, inner = 0.105, points = 5): THREE.Shape {
  const s = new THREE.Shape();
  for (let i = 0; i < points * 2; i++) {
    const r = i % 2 === 0 ? outer : inner;
    const a = (i * Math.PI) / points - Math.PI / 2;
    const x = Math.cos(a) * r;
    const y = -Math.sin(a) * r;
    if (i === 0) s.moveTo(x, y);
    else s.lineTo(x, y);
  }
  s.closePath();
  return s;
}

function createHeartShape(scale = 0.14): THREE.Shape {
  const s = new THREE.Shape();
  s.moveTo(0, -0.5 * scale);
  s.bezierCurveTo(0.8 * scale, 0.2 * scale, 1.0 * scale, 1.1 * scale, 0.45 * scale, 1.1 * scale);
  s.bezierCurveTo(0.15 * scale, 1.1 * scale, 0, 0.85 * scale, 0, 0.65 * scale);
  s.bezierCurveTo(0, 0.85 * scale, -0.15 * scale, 1.1 * scale, -0.45 * scale, 1.1 * scale);
  s.bezierCurveTo(-1.0 * scale, 1.1 * scale, -0.8 * scale, 0.2 * scale, 0, -0.5 * scale);
  return s;
}

function createBoltShape(scale = 1): THREE.Shape {
  const s = new THREE.Shape();
  s.moveTo(-0.08 * scale, 0);
  s.lineTo(0.12 * scale, 0);
  s.lineTo(0.03 * scale, 0.22 * scale);
  s.lineTo(0.18 * scale, 0.22 * scale);
  s.lineTo(-0.05 * scale, 0.56 * scale);
  s.lineTo(0.02 * scale, 0.28 * scale);
  s.lineTo(-0.14 * scale, 0.28 * scale);
  s.closePath();
  return s;
}

function addStandardEyes(
  head: THREE.Group,
  eyeGroup: THREE.Group,
  blinkTargets: THREE.Object3D[],
  eyeMat: THREE.Material,
  darkMat: THREE.Material,
  opts?: {
    z?: number;
    y?: number;
    visorWidth?: number;
    visorHeight?: number;
    style?: "round" | "pill" | "arc" | "wink";
    smileColor?: string;
    rosy?: boolean;
  },
) {
  const z = opts?.z ?? 0.56;
  const y = opts?.y ?? 0.02;
  const vw = opts?.visorWidth ?? 0.92;
  const vh = opts?.visorHeight ?? 0.52;

  // Dark rounded screen/face mask
  const visorGeo = new THREE.CapsuleGeometry(vh * 0.48, Math.max(0.05, vw - vh), 10, 20);
  visorGeo.rotateZ(Math.PI / 2);
  visorGeo.scale(1, 1, 0.45);
  const visor = new THREE.Mesh(visorGeo, darkMat);
  visor.position.set(0, y, z - 0.06);
  head.add(visor);

  eyeGroup.position.set(0, y, z + 0.07);
  head.add(eyeGroup);

  const style = opts?.style ?? "round";
  const makeEye = (side: -1 | 1) => {
    if (style === "wink" && side === 1) {
      const arc = new THREE.Mesh(
        new THREE.TorusGeometry(0.085, 0.024, 10, 18, Math.PI),
        eyeMat,
      );
      arc.position.set(0.22, -0.01, 0.01);
      eyeGroup.add(arc);
      return;
    }
    if (style === "arc") {
      const arc = new THREE.Mesh(
        new THREE.TorusGeometry(0.085, 0.028, 10, 18, Math.PI),
        eyeMat,
      );
      arc.position.set(side * 0.21, -0.01, 0.01);
      eyeGroup.add(arc);
      blinkTargets.push(arc);
      return;
    }
    const g = style === "pill"
      ? new THREE.CapsuleGeometry(0.065, 0.06, 8, 14)
      : new THREE.SphereGeometry(0.095, 18, 18);
    g.scale(1, 1.05, 0.55);
    const mesh = new THREE.Mesh(g, eyeMat);
    mesh.position.set(side * 0.21, 0.03, 0.01);
    eyeGroup.add(mesh);
    blinkTargets.push(mesh);
  };
  makeEye(-1);
  makeEye(1);

  if (opts?.smileColor) {
    const smileMat = makeMaterial(opts.smileColor, "glossy", {
      emissive: opts.smileColor,
      emissiveIntensity: 0.45,
    });
    const smile = new THREE.Mesh(
      new THREE.TorusGeometry(0.11, 0.02, 10, 20, Math.PI),
      smileMat,
    );
    smile.rotation.z = Math.PI;
    smile.position.set(0, -0.08, 0.015);
    eyeGroup.add(smile);
  }

  if (opts?.rosy) {
    const cheekMat = makeMaterial("#FB7185", "clay", {
      emissive: "#FB7185",
      emissiveIntensity: 0.12,
    });
    for (const side of [-1, 1]) {
      const cheek = new THREE.Mesh(new THREE.SphereGeometry(0.075, 14, 14), cheekMat);
      cheek.scale.set(1.2, 0.85, 0.45);
      cheek.position.set(side * 0.34, -0.09, 0.0);
      eyeGroup.add(cheek);
    }
  }
}

function buildChadBust(
  colors: BotColors,
  mainMat: THREE.Material,
  trimMat: THREE.Material,
  accentMat: THREE.Material,
  eyeMat: THREE.Material,
): RigHandle {
  const root = new THREE.Group();
  const torso = new THREE.Group();
  const head = new THREE.Group();
  const eyeGroup = new THREE.Group();
  const blinkTargets: THREE.Object3D[] = [];
  const orbiters: THREE.Object3D[] = [];

  root.add(torso);
  torso.position.y = -0.62;

  // Classical pedestal base & draped chest
  const baseRing = new THREE.Mesh(new THREE.CylinderGeometry(0.42, 0.52, 0.16, 28), trimMat);
  baseRing.position.y = -0.34;
  torso.add(baseRing);

  const shoulders = new THREE.Mesh(new THREE.CylinderGeometry(0.84, 0.66, 0.52, 24), mainMat);
  shoulders.scale.set(1.12, 0.82, 0.62);
  shoulders.position.set(0, -0.02, -0.02);
  torso.add(shoulders);

  // Diagonal toga sash
  const sash = new THREE.Mesh(new THREE.TorusGeometry(0.56, 0.12, 14, 30, Math.PI * 1.15), trimMat);
  sash.rotation.set(0.35, -0.3, -0.65);
  sash.position.set(-0.08, 0.06, 0.18);
  torso.add(sash);

  // Medallion clasp on shoulder
  const brooch = new THREE.Mesh(new THREE.TorusGeometry(0.16, 0.04, 12, 24), accentMat);
  brooch.position.set(-0.42, 0.12, 0.32);
  brooch.rotation.y = -0.25;
  torso.add(brooch);
  const gem = new THREE.Mesh(new THREE.SphereGeometry(0.11, 16, 16), eyeMat);
  gem.scale.set(1, 1, 0.45);
  gem.position.set(-0.42, 0.12, 0.31);
  torso.add(gem);

  // Strong sculpted neck
  const neck = new THREE.Mesh(new THREE.CylinderGeometry(0.24, 0.29, 0.38, 22), mainMat);
  neck.position.set(0, 0.34, 0.0);
  torso.add(neck);

  // Chiseled Head Group
  head.position.set(0, 0.88, 0.02);
  torso.add(head);

  const cranium = new THREE.Mesh(new THREE.SphereGeometry(0.54, 28, 28), mainMat);
  cranium.scale.set(0.92, 1.05, 0.96);
  cranium.position.y = 0.08;
  head.add(cranium);

  // Sculpted Chad jaw & chin
  const jaw = new THREE.Mesh(new THREE.CylinderGeometry(0.42, 0.31, 0.42, 6), mainMat);
  jaw.rotation.y = Math.PI / 6;
  jaw.scale.set(0.95, 1, 0.85);
  jaw.position.set(0, -0.22, 0.08);
  head.add(jaw);

  // Classical brow ridge & nose bridge
  const brow = new THREE.Mesh(new THREE.BoxGeometry(0.62, 0.11, 0.24), mainMat);
  brow.position.set(0, 0.08, 0.42);
  head.add(brow);

  const nose = new THREE.Mesh(new THREE.BoxGeometry(0.11, 0.26, 0.22), mainMat);
  nose.rotation.x = -0.22;
  nose.position.set(0, -0.05, 0.48);
  head.add(nose);

  // Deep shadow eye sockets + piercing luminous cursor-tracking eyes
  const socketMat = makeMaterial("#0D0D12", "clay");
  for (const side of [-1, 1]) {
    const sock = new THREE.Mesh(new THREE.SphereGeometry(0.12, 14, 14), socketMat);
    sock.scale.set(1.2, 0.7, 0.5);
    sock.position.set(side * 0.2, 0.01, 0.43);
    head.add(sock);
  }
  eyeGroup.position.set(0, 0.01, 0.49);
  head.add(eyeGroup);
  for (const side of [-1, 1]) {
    const eye = new THREE.Mesh(new THREE.SphereGeometry(0.068, 16, 16), eyeMat);
    eye.scale.set(1.15, 0.75, 0.55);
    eye.position.set(side * 0.2, 0, 0);
    eyeGroup.add(eye);
    blinkTargets.push(eye);
  }

  // Sculpted classical beard/curls texture & hair crown
  const curlPositions: [number, number, number, number][] = [
    [-0.36, 0.44, 0.22, 0.2],
    [-0.14, 0.58, 0.24, 0.22],
    [0.12, 0.59, 0.22, 0.21],
    [0.34, 0.46, 0.18, 0.19],
    [-0.25, 0.56, -0.05, 0.22],
    [0.02, 0.62, -0.06, 0.23],
    [0.26, 0.55, -0.06, 0.21],
    [0, -0.36, 0.25, 0.22],
    [-0.22, -0.28, 0.22, 0.18],
    [0.22, -0.28, 0.22, 0.18],
  ];
  for (const [x, y, z, r] of curlPositions) {
    const curl = new THREE.Mesh(new THREE.SphereGeometry(r, 14, 14), mainMat);
    curl.position.set(x, y, z);
    head.add(curl);
  }

  // Iconic Laurel Wreath Leaves flanking temples (`accent` color!)
  const leafGeo = new THREE.SphereGeometry(0.11, 12, 12);
  leafGeo.scale(0.55, 1.35, 0.35);
  for (const side of [-1, 1]) {
    for (let i = 0; i < 5; i++) {
      const t = i / 4;
      const leaf = new THREE.Mesh(leafGeo, accentMat);
      leaf.position.set(
        side * (0.48 - t * 0.12),
        -0.02 + t * 0.52,
        0.16 - t * 0.14,
      );
      leaf.rotation.z = side * (-0.45 - t * 0.42);
      leaf.rotation.y = side * 0.4;
      head.add(leaf);
      orbiters.push(leaf);
    }
  }

  const dispose = () => {
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        if (Array.isArray(obj.material)) obj.material.forEach((m) => m.dispose());
        else obj.material.dispose();
      }
    });
  };
  void colors;

  return { root, head, torso, eyeGroup, blinkTargets, orbiters, clockHands: [], dispose };
}

function buildCuteBotRig(model: Exclude<BotModel3D, "chad">, colors: BotColors): RigHandle {
  const root = new THREE.Group();
  const torso = new THREE.Group();
  const head = new THREE.Group();
  const eyeGroup = new THREE.Group();
  const blinkTargets: THREE.Object3D[] = [];
  const orbiters: THREE.Object3D[] = [];
  const clockHands: THREE.Object3D[] = [];

  const mainMat = makeMaterial(colors.primary, colors.finish);
  const secMat = makeMaterial(colors.secondary, colors.finish);
  const accMat = makeMaterial(colors.accent, colors.finish === "clay" ? "glossy" : colors.finish);
  const eyeMat = makeMaterial(colors.eyes, "glossy", {
    emissive: colors.eyes,
    emissiveIntensity: 0.95,
  });
  const darkMat = makeMaterial("#14151D", "glossy");

  root.add(torso);
  torso.position.y = -0.52;

  // Chubby rounded torso shared cleanly across cute mascots
  const bodyMesh = new THREE.Mesh(new THREE.SphereGeometry(0.52, 26, 24), mainMat);
  bodyMesh.scale.set(1.06, 0.92, 0.88);
  torso.add(bodyMesh);

  // Cute contrasting belly patch
  const belly = new THREE.Mesh(new THREE.SphereGeometry(0.35, 22, 20), secMat);
  belly.scale.set(0.95, 0.85, 0.42);
  belly.position.set(0, -0.02, 0.36);
  torso.add(belly);

  // Stubby cute clay feet + arms
  for (const side of [-1, 1]) {
    const foot = new THREE.Mesh(new THREE.CapsuleGeometry(0.12, 0.1, 10, 14), mainMat);
    foot.rotation.x = Math.PI / 2;
    foot.position.set(side * 0.24, -0.45, 0.08);
    torso.add(foot);

    const arm = new THREE.Mesh(new THREE.CapsuleGeometry(0.11, 0.24, 10, 14), mainMat);
    arm.position.set(side * 0.56, 0.02, 0.05);
    arm.rotation.z = side * (model === "rex" && side === 1 ? 2.2 : 0.38);
    if (model === "rex" && side === 1) arm.position.y = 0.2;
    torso.add(arm);

    const shoulderPad = new THREE.Mesh(new THREE.SphereGeometry(0.09, 12, 12), secMat);
    shoulderPad.position.set(side * 0.5, 0.16, 0.04);
    torso.add(shoulderPad);
  }

  // Head Group
  head.position.set(0, 0.72, 0.02);
  torso.add(head);

  const headShell = new THREE.Mesh(new THREE.SphereGeometry(0.6, 28, 26), mainMat);
  headShell.scale.set(1.12, 0.94, 0.96);
  head.add(headShell);

  // Character-specific accessories + expressive eye style!
  if (model === "milo") {
    // Cozy headphones + ear cushions + broadcast boom mic
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "round",
      smileColor: colors.eyes,
    });
    const band = new THREE.Mesh(new THREE.TorusGeometry(0.68, 0.065, 14, 32, Math.PI), accMat);
    band.position.set(0, 0.08, 0);
    head.add(band);

    for (const side of [-1, 1]) {
      const cup = new THREE.Mesh(new THREE.CylinderGeometry(0.22, 0.22, 0.14, 22), accMat);
      cup.rotation.z = Math.PI / 2;
      cup.position.set(side * 0.69, 0.0, 0.02);
      head.add(cup);

      const cushion = new THREE.Mesh(new THREE.TorusGeometry(0.18, 0.055, 12, 22), darkMat);
      cushion.rotation.y = Math.PI / 2;
      cushion.position.set(side * 0.63, 0.0, 0.02);
      head.add(cushion);

      const ant = new THREE.Mesh(new THREE.CylinderGeometry(0.02, 0.025, 0.24, 10), secMat);
      ant.position.set(side * 0.74, 0.24, 0);
      ant.rotation.z = -side * 0.25;
      head.add(ant);
    }

    // Broadcast mic curving toward smile
    const boom = new THREE.Mesh(new THREE.TorusGeometry(0.32, 0.022, 8, 18, Math.PI * 0.55), darkMat);
    boom.position.set(-0.36, -0.1, 0.36);
    boom.rotation.set(0.35, -0.45, Math.PI * 1.05);
    head.add(boom);
    const micHead = new THREE.Mesh(new THREE.CapsuleGeometry(0.048, 0.06, 8, 12), darkMat);
    micHead.rotation.z = Math.PI / 2;
    micHead.position.set(-0.22, -0.22, 0.59);
    head.add(micHead);
  } else if (model === "pip") {
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, { style: "pill" });
    // Tilted artist beret + top stem
    const beret = new THREE.Mesh(new THREE.SphereGeometry(0.46, 24, 20), accMat);
    beret.scale.set(1.15, 0.38, 1.05);
    beret.position.set(-0.18, 0.54, 0.02);
    beret.rotation.z = 0.28;
    head.add(beret);
    const stem = new THREE.Mesh(new THREE.CylinderGeometry(0.025, 0.03, 0.14, 10), accMat);
    stem.position.set(-0.22, 0.71, 0.02);
    stem.rotation.z = 0.25;
    head.add(stem);

    // Floating holographic 3D slide card beside Pip!
    const slideGroup = new THREE.Group();
    slideGroup.position.set(0.86, 0.14, 0.26);
    slideGroup.rotation.set(-0.1, -0.35, -0.12);
    const card = new THREE.Mesh(new THREE.BoxGeometry(0.46, 0.34, 0.045), secMat);
    slideGroup.add(card);
    const headerBar = new THREE.Mesh(new THREE.BoxGeometry(0.46, 0.08, 0.055), accMat);
    headerBar.position.y = 0.14;
    slideGroup.add(headerBar);
    const pie = new THREE.Mesh(new THREE.CylinderGeometry(0.08, 0.08, 0.06, 16), eyeMat);
    pie.rotation.x = Math.PI / 2;
    pie.position.set(-0.1, -0.04, 0.01);
    slideGroup.add(pie);
    root.add(slideGroup);
    orbiters.push(slideGroup);

    // Glowing golden stylus wand
    const stylus = new THREE.Mesh(new THREE.CylinderGeometry(0.022, 0.035, 0.42, 12), secMat);
    stylus.rotation.set(0.3, 0, -0.5);
    stylus.position.set(-0.46, 0.14, 0.44);
    torso.add(stylus);
    const tip = new THREE.Mesh(new THREE.ConeGeometry(0.032, 0.08, 12), eyeMat);
    tip.rotation.set(0.3, 0, -0.5);
    tip.position.set(-0.34, -0.03, 0.5);
    torso.add(tip);
  } else if (model === "bolt") {
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "wink",
      smileColor: colors.eyes,
    });
    // Twin jagged lightning ears!
    const boltGeo = new THREE.ExtrudeGeometry(createBoltShape(1.1), {
      depth: 0.08,
      bevelEnabled: true,
      bevelSize: 0.02,
      bevelThickness: 0.02,
      bevelSegments: 3,
    });
    boltGeo.center();
    for (const side of [-1, 1]) {
      const ear = new THREE.Mesh(boltGeo, secMat);
      ear.position.set(side * 0.36, 0.72, 0);
      ear.rotation.z = -side * 0.25;
      ear.rotation.y = side * 0.2;
      head.add(ear);
    }
    // Side tread wheel pods on hips
    for (const side of [-1, 1]) {
      const wheel = new THREE.Mesh(new THREE.CylinderGeometry(0.24, 0.24, 0.16, 20), secMat);
      wheel.rotation.z = Math.PI / 2;
      wheel.position.set(side * 0.48, -0.26, 0.02);
      torso.add(wheel);
    }
    // Chest animated clock dial
    const rim = new THREE.Mesh(new THREE.TorusGeometry(0.22, 0.045, 12, 24), secMat);
    rim.position.set(0, -0.02, 0.5);
    torso.add(rim);
    const handPivot = new THREE.Group();
    handPivot.position.set(0, -0.02, 0.53);
    const hand = new THREE.Mesh(new THREE.BoxGeometry(0.035, 0.14, 0.02), accMat);
    hand.position.y = 0.05;
    handPivot.add(hand);
    torso.add(handPivot);
    clockHands.push(handPivot);
  } else if (model === "nova") {
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "round",
      smileColor: colors.eyes,
    });
    // Chunky oversized aviator goggles perched on forehead!
    const glassMat = makeMaterial(colors.accent, "glossy", {
      emissive: colors.accent,
      emissiveIntensity: 0.25,
      transparent: true,
      opacity: 0.85,
    });
    for (const side of [-1, 1]) {
      const rim = new THREE.Mesh(new THREE.TorusGeometry(0.21, 0.048, 12, 24), secMat);
      rim.position.set(side * 0.24, 0.44, 0.44);
      rim.rotation.x = -0.32;
      head.add(rim);
      const lens = new THREE.Mesh(new THREE.CylinderGeometry(0.18, 0.18, 0.04, 20), glassMat);
      lens.rotation.x = Math.PI / 2 - 0.32;
      lens.position.set(side * 0.24, 0.44, 0.43);
      head.add(lens);
    }
    const bridge = new THREE.Mesh(new THREE.BoxGeometry(0.16, 0.06, 0.08), secMat);
    bridge.position.set(0, 0.45, 0.45);
    head.add(bridge);

    // Beacon antenna on right ear
    const ant = new THREE.Mesh(new THREE.CylinderGeometry(0.02, 0.025, 0.3, 10), secMat);
    ant.position.set(0.68, 0.24, 0);
    ant.rotation.z = -0.22;
    head.add(ant);
    const bulb = new THREE.Mesh(new THREE.SphereGeometry(0.065, 14, 14), eyeMat);
    bulb.position.set(0.72, 0.4, 0);
    head.add(bulb);

    // Chest spinning compass medallion
    const compass = new THREE.Mesh(new THREE.OctahedronGeometry(0.15, 0), accMat);
    compass.scale.set(1, 1, 0.45);
    compass.position.set(0, -0.02, 0.52);
    torso.add(compass);
    orbiters.push(compass);
  } else if (model === "hex") {
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "arc",
      smileColor: colors.eyes,
    });
    // Chunky square glasses!
    const rimGeo = new THREE.TorusGeometry(0.17, 0.032, 10, 4);
    for (const side of [-1, 1]) {
      const frame = new THREE.Mesh(rimGeo, accMat);
      frame.rotation.z = Math.PI / 4;
      frame.position.set(side * 0.22, 0.03, 0.62);
      head.add(frame);
    }
    const gBridge = new THREE.Mesh(new THREE.BoxGeometry(0.14, 0.035, 0.04), accMat);
    gBridge.position.set(0, 0.05, 0.62);
    head.add(gBridge);

    // Cozy thick sculpted hoodie collar + drawstrings!
    const collar = new THREE.Mesh(new THREE.TorusGeometry(0.46, 0.14, 14, 28), secMat);
    collar.rotation.x = Math.PI / 2 - 0.18;
    collar.position.set(0, 0.32, 0.04);
    torso.add(collar);
    for (const side of [-1, 1]) {
      const string = new THREE.Mesh(new THREE.CylinderGeometry(0.025, 0.025, 0.24, 8), mainMat);
      string.position.set(side * 0.11, 0.14, 0.47);
      torso.add(string);
    }
  } else if (model === "rex") {
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "round",
      smileColor: colors.eyes,
      rosy: true,
    });
    // Playful arrow cursor antenna on top!
    const stalk = new THREE.Mesh(new THREE.CylinderGeometry(0.025, 0.025, 0.24, 10), accMat);
    stalk.position.set(0, 0.64, 0);
    head.add(stalk);
    const arrow = new THREE.Mesh(new THREE.ConeGeometry(0.16, 0.34, 4), secMat);
    arrow.position.set(0.03, 0.85, 0);
    arrow.rotation.z = 0.42;
    head.add(arrow);
    orbiters.push(arrow);

    // Extruded chest heart emblem
    const heartGeo = new THREE.ExtrudeGeometry(createHeartShape(0.22), {
      depth: 0.06,
      bevelEnabled: true,
      bevelSize: 0.015,
      bevelThickness: 0.015,
      bevelSegments: 2,
    });
    heartGeo.center();
    const heart = new THREE.Mesh(heartGeo, secMat);
    heart.position.set(0.16, 0.05, 0.49);
    torso.add(heart);
  } else {
    // Lumi: floating 3D star halo hovering cleanly overhead + rosy cheeks!
    addStandardEyes(head, eyeGroup, blinkTargets, eyeMat, darkMat, {
      style: "round",
      smileColor: colors.eyes,
      rosy: true,
    });
    const starGeo = new THREE.ExtrudeGeometry(createStarShape(0.25, 0.11, 5), {
      depth: 0.09,
      bevelEnabled: true,
      bevelSize: 0.025,
      bevelThickness: 0.025,
      bevelSegments: 3,
    });
    starGeo.center();
    const starMat = makeMaterial(colors.accent, "glossy", {
      emissive: colors.accent,
      emissiveIntensity: 0.38,
    });
    const star = new THREE.Mesh(starGeo, starMat);
    star.position.set(0, 0.88, 0.02);
    head.add(star);
    orbiters.push(star);

    for (const side of [-1, 1]) {
      const ear = new THREE.Mesh(new THREE.SphereGeometry(0.14, 14, 14), secMat);
      ear.scale.set(0.7, 1.2, 0.8);
      ear.position.set(side * 0.64, 0.14, 0);
      head.add(ear);
    }
  }

  // Subtle top ear caps on non-milo/lumi models for clean robot silhouette
  if (model !== "milo" && model !== "lumi") {
    for (const side of [-1, 1]) {
      const cap = new THREE.Mesh(new THREE.SphereGeometry(0.11, 12, 12), secMat);
      cap.scale.set(0.55, 1, 0.9);
      cap.position.set(side * 0.65, 0.02, 0);
      head.add(cap);
    }
  }

  const dispose = () => {
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        if (Array.isArray(obj.material)) obj.material.forEach((m) => m.dispose());
        else obj.material.dispose();
      }
    });
  };

  return { root, head, torso, eyeGroup, blinkTargets, orbiters, clockHands, dispose };
}

function buildOrbRig(colors: BotColors): RigHandle {
  const root = new THREE.Group();
  const torso = new THREE.Group();
  const head = new THREE.Group();
  const eyeGroup = new THREE.Group();
  const blinkTargets: THREE.Object3D[] = [];
  const orbiters: THREE.Object3D[] = [];
  const orbDots: THREE.Object3D[] = [];

  root.add(torso);
  torso.add(head);

  const shellMat = makeMaterial(colors.primary, colors.finish === "clay" ? "glossy" : colors.finish, {
    emissive: colors.accent,
    emissiveIntensity: 0.22,
    transparent: true,
    opacity: 0.88,
  });
  const auraMat = makeMaterial(colors.accent, "glossy", {
    emissive: colors.accent,
    emissiveIntensity: 0.35,
    transparent: true,
    opacity: 0.22,
  });
  const coreMat = makeMaterial(colors.eyes, "glossy", {
    emissive: colors.eyes,
    emissiveIntensity: 0.85,
  });
  const ringMat = makeMaterial(colors.secondary, "metallic", {
    emissive: colors.secondary,
    emissiveIntensity: 0.28,
  });

  // Glowing inner nucleus + translucent glass-like liquid core sphere
  const nucleus = new THREE.Mesh(new THREE.SphereGeometry(0.38, 28, 28), coreMat);
  head.add(nucleus);

  const orbCore = new THREE.Mesh(new THREE.SphereGeometry(0.68, 32, 32), shellMat);
  head.add(orbCore);

  const aura = new THREE.Mesh(new THREE.SphereGeometry(0.84, 24, 24), auraMat);
  head.add(aura);

  // Subtle oblique orbital ring
  const haloRing = new THREE.Mesh(new THREE.TorusGeometry(0.96, 0.028, 12, 42), ringMat);
  haloRing.rotation.x = Math.PI * 0.36;
  haloRing.rotation.y = 0.24;
  head.add(haloRing);
  orbiters.push(haloRing);

  // Minimal reactive eye shimmer dots on the front of the orb
  head.add(eyeGroup);
  eyeGroup.position.set(0, 0.04, 0.63);
  for (const side of [-1, 1]) {
    const dotEye = new THREE.Mesh(new THREE.SphereGeometry(0.068, 14, 14), coreMat);
    dotEye.scale.set(0.95, 1.35, 0.45);
    dotEye.position.set(side * 0.17, 0, 0);
    eyeGroup.add(dotEye);
    blinkTargets.push(dotEye);
  }

  // Four ChatGPT Dots orbiting / dancing dynamically with voice RMS & thinking state
  const dotColors: readonly [string, string, string, string] = [
    colors.accent,
    colors.primary,
    colors.secondary,
    colors.eyes,
  ];
  for (let i = 0; i < 4; i++) {
    const col = dotColors[i] ?? colors.accent;
    const dMat = makeMaterial(col, "glossy", {
      emissive: col,
      emissiveIntensity: 0.52,
    });
    const dot = new THREE.Mesh(new THREE.SphereGeometry(0.145, 20, 20), dMat);
    const angle = (i * Math.PI) / 2;
    dot.position.set(Math.cos(angle) * 0.98, 0, Math.sin(angle) * 0.98);
    root.add(dot);
    orbDots.push(dot);
  }

  const dispose = () => {
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        if (Array.isArray(obj.material)) obj.material.forEach((m) => m.dispose());
        else obj.material.dispose();
      }
    });
  };

  return {
    root,
    head,
    torso,
    eyeGroup,
    blinkTargets,
    orbiters,
    clockHands: [],
    orbDots,
    orbCore,
    haloRing,
    dispose,
  };
}

function buildRig(config: BotRenderConfig): RigHandle {
  const { model3d, colors } = config;
  if (model3d === "orb") {
    return buildOrbRig(colors);
  }
  if (model3d === "chad") {
    const mainMat = makeMaterial(colors.primary, colors.finish);
    const trimMat = makeMaterial(colors.secondary, colors.finish);
    const accMat = makeMaterial(colors.accent, "metallic");
    const eyeMat = makeMaterial(colors.eyes, "glossy", {
      emissive: colors.eyes,
      emissiveIntensity: 0.75,
    });
    return buildChadBust(colors, mainMat, trimMat, accMat, eyeMat);
  }
  return buildCuteBotRig(model3d, colors);
}

class SharedBotStage {
  private renderer: THREE.WebGLRenderer | null = null;
  private webglFailed = false;
  private scene = new THREE.Scene();
  private camera = new THREE.PerspectiveCamera(34, 1, 0.1, 20);
  private slots = new Map<number, BotSlot>();
  private rigs = new Map<string, RigHandle>();
  private nextId = 1;
  private raf: number | null = null;
  private io: IntersectionObserver | null = null;
  private pointerX = window.innerWidth * 0.5;
  private pointerY = window.innerHeight * 0.45;
  private hasPointer = false;
  private reducedMotion = false;
  private pixelBuf = 0;

  constructor() {
    this.camera.position.set(0, 0.08, 4.3);
    this.camera.lookAt(0, 0.02, 0);

    const hemi = new THREE.HemisphereLight(0xffffff, 0x222230, 1.35);
    this.scene.add(hemi);

    const keyLight = new THREE.DirectionalLight(0xfff5ea, 1.75);
    keyLight.position.set(2.8, 3.6, 4.2);
    this.scene.add(keyLight);

    const fillLight = new THREE.DirectionalLight(0xc8dcff, 0.7);
    fillLight.position.set(-3.2, 1.2, 2.5);
    this.scene.add(fillLight);

    const rimLight = new THREE.DirectionalLight(0xffffff, 1.05);
    rimLight.position.set(-1.5, 2.8, -3.5);
    this.scene.add(rimLight);

    if (typeof window !== "undefined") {
      this.reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
      window.addEventListener("pointermove", this.onGlobalPointer, { passive: true });
      window.addEventListener("pointerdown", this.onGlobalPointer, { passive: true });
      if (typeof IntersectionObserver !== "undefined") {
        this.io = new IntersectionObserver(
          (entries) => {
            for (const ent of entries) {
              const id = Number((ent.target as HTMLElement).dataset.botSlotId);
              const slot = this.slots.get(id);
              if (slot) {
                slot.visible = ent.isIntersecting;
                if (slot.visible) this.renderSlotOnce(slot, performance.now(), true);
              }
            }
            this.ensureTick();
          },
          { rootMargin: "120px" },
        );
      }
    }
  }

  private ensureRenderer(px: number): boolean {
    if (this.webglFailed) return false;
    if (!this.renderer) {
      try {
        this.renderer = new THREE.WebGLRenderer({
          antialias: true,
          alpha: true,
          powerPreference: "high-performance",
          preserveDrawingBuffer: true,
        });
        this.renderer.setClearColor(0x000000, 0);
        this.renderer.outputColorSpace = THREE.SRGBColorSpace;
        this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
        this.renderer.toneMappingExposure = 1.08;
      } catch {
        this.webglFailed = true;
        return false;
      }
    }
    if (px > this.pixelBuf) {
      this.pixelBuf = Math.min(Math.max(px, 128), 720);
      this.renderer.setSize(this.pixelBuf, this.pixelBuf, false);
    }
    return true;
  }

  private onGlobalPointer = (e: PointerEvent) => {
    this.pointerX = e.clientX;
    this.pointerY = e.clientY;
    this.hasPointer = true;
    if (this.reducedMotion) {
      const now = performance.now();
      for (const slot of this.slots.values()) {
        if (slot.visible) this.renderSlotOnce(slot, now, true);
      }
    }
  };

  register(canvas: HTMLCanvasElement, config: BotRenderConfig): {
    update: (next: BotRenderConfig) => void;
    setHovered: (h: boolean) => void;
    poke: () => void;
    dispose: () => void;
  } {
    const id = this.nextId++;
    canvas.dataset.botSlotId = String(id);
    const slot: BotSlot = {
      id,
      canvas,
      config,
      visible: true,
      hovered: false,
      yaw: 0,
      pitch: 0,
      roll: 0,
      eyeX: 0,
      eyeY: 0,
      hoverAmount: 0,
      pokeImpulse: 0,
      errorImpulse: 0,
      prevMood: config.mood ?? "idle",
      audioLevel: 0,
      blinkScale: 1,
      nextBlinkAt: performance.now() + 1800 + (id % 5) * 700,
      lastRenderAt: 0,
      lastKey: configKey(config),
    };
    this.slots.set(id, slot);
    this.io?.observe(canvas);
    this.renderSlotOnce(slot, performance.now(), true);
    this.ensureTick();

    return {
      update: (next: BotRenderConfig) => {
        const nextMood = next.mood ?? "idle";
        if (nextMood === "error" && slot.prevMood !== "error") {
          slot.errorImpulse = 1;
        }
        slot.prevMood = nextMood;
        slot.config = next;
        const k = configKey(next);
        if (k !== slot.lastKey || this.reducedMotion) {
          slot.lastKey = k;
          this.renderSlotOnce(slot, performance.now(), true);
        }
      },
      setHovered: (h: boolean) => {
        slot.hovered = h;
        if (this.reducedMotion) this.renderSlotOnce(slot, performance.now(), true);
        else this.ensureTick();
      },
      poke: () => {
        slot.pokeImpulse = 1;
        this.ensureTick();
      },
      dispose: () => {
        this.io?.unobserve(canvas);
        this.slots.delete(id);
        this.ensureTick();
      },
    };
  }

  setAudioLevel(canvas: HTMLCanvasElement, level: number) {
    const id = Number(canvas.dataset.botSlotId);
    const slot = this.slots.get(id);
    if (slot) {
      slot.audioLevel = clamp(level, 0, 1);
    }
  }

  private getOrBuildRig(config: BotRenderConfig): RigHandle {
    const key = configKey(config);
    let rig = this.rigs.get(key);
    if (!rig) {
      // Bound rig cache cleanly so interactive color-picker drags never bloat GPU memory.
      if (this.rigs.size >= 24) {
        const oldestKey = this.rigs.keys().next().value;
        if (oldestKey) {
          this.rigs.get(oldestKey)?.dispose();
          this.rigs.delete(oldestKey);
        }
      }
      rig = buildRig(config);
      this.rigs.set(key, rig);
    }
    return rig;
  }

  private drawBackdrop(ctx: CanvasRenderingContext2D, w: number, h: number, slot: BotSlot) {
    const bgHex = slot.config.colors.bg || "#121118";
    const glowHex = slot.config.colors.accent || slot.config.colors.primary || "#38BDF8";
    ctx.clearRect(0, 0, w, h);
    if (bgHex !== "transparent") {
      ctx.fillStyle = bgHex;
      ctx.fillRect(0, 0, w, h);
    }

    // Soft reactive glow halo following cursor gently behind the 3D bot
    const cx = w * (0.5 + slot.eyeX * 1.4);
    const cy = h * (0.46 - slot.eyeY * 1.2);
    const voiceBoost = slot.config.mood === "speaking" || slot.config.mood === "listening" ? slot.audioLevel * 0.18 : 0;
    const r = Math.max(w, h) * (0.58 + slot.hoverAmount * 0.12 + voiceBoost);
    const grad = ctx.createRadialGradient(cx, cy, 2, cx, cy, r);
    const effectiveGlow = slot.config.mood === "error" ? "#EF4444" : glowHex;
    const accentCol = hexMix(effectiveGlow, "#FFFFFF", 0.15);
    grad.addColorStop(
      0,
      `rgba(${Math.round(accentCol.r * 255)}, ${Math.round(accentCol.g * 255)}, ${Math.round(accentCol.b * 255)}, ${0.26 + slot.hoverAmount * 0.12 + voiceBoost})`,
    );
    grad.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, w, h);
  }

  private drawFallback25D(ctx: CanvasRenderingContext2D, w: number, h: number, slot: BotSlot) {
    const c = slot.config.colors;
    const cx = w * 0.5 + slot.eyeX * w * 0.08;
    const cy = h * 0.52 - slot.eyeY * h * 0.08;
    const r = Math.min(w, h) * 0.28;
    if (slot.config.model3d === "orb") {
      const grad = ctx.createRadialGradient(cx, cy, r * 0.1, cx, cy, r * 1.15);
      grad.addColorStop(0, c.eyes);
      grad.addColorStop(0.5, c.primary);
      grad.addColorStop(1, c.accent);
      ctx.fillStyle = grad;
      ctx.beginPath();
      ctx.arc(cx, cy, r * 0.9, 0, Math.PI * 2);
      ctx.fill();
      const t = performance.now() * 0.004;
      const dots = [c.accent, c.primary, c.secondary, c.eyes];
      for (let i = 0; i < 4; i++) {
        const x = cx + (i - 1.5) * r * 0.6;
        const y = cy + Math.sin(t + i * 1.2) * (r * 0.3 + slot.audioLevel * r * 0.45);
        ctx.fillStyle = dots[i] ?? c.accent;
        ctx.beginPath();
        ctx.arc(x, y, r * 0.18, 0, Math.PI * 2);
        ctx.fill();
      }
      return;
    }
    ctx.fillStyle = c.primary;
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = "#14151D";
    ctx.beginPath();
    ctx.roundRect?.(cx - r * 0.68, cy - r * 0.35, r * 1.36, r * 0.72, r * 0.35);
    ctx.fill();
    ctx.fillStyle = c.eyes;
    ctx.beginPath();
    ctx.arc(cx - r * 0.25 + slot.eyeX * r * 0.3, cy - slot.eyeY * r * 0.25, r * 0.14, 0, Math.PI * 2);
    ctx.arc(cx + r * 0.25 + slot.eyeX * r * 0.3, cy - slot.eyeY * r * 0.25, r * 0.14, 0, Math.PI * 2);
    ctx.fill();
  }

  private renderSlotOnce(slot: BotSlot, now: number, force = false) {
    const { canvas, config } = slot;
    const mood = config.mood ?? "idle";
    const isTinyIdle = config.size <= 56 && mood === "idle" && !slot.hovered && slot.pokeImpulse <= 0 && slot.errorImpulse <= 0;
    const minIntervalMs = force ? 0 : isTinyIdle ? 80 : mood === "idle" && !slot.hovered && slot.pokeImpulse <= 0 ? 40 : 0;
    if (minIntervalMs > 0 && slot.lastRenderAt > 0 && now - slot.lastRenderAt < minIntervalMs) {
      return;
    }
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0 || rect.right <= 0 || rect.bottom <= 0) return;
    slot.lastRenderAt = now;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const px = Math.min(Math.max(Math.round(config.size * dpr), 48), 720);
    if (canvas.width !== px || canvas.height !== px) {
      canvas.width = px;
      canvas.height = px;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    this.stepPhysics(slot, now);
    this.drawBackdrop(ctx, px, px, slot);

    if (!this.ensureRenderer(px) || !this.renderer) {
      this.drawFallback25D(ctx, px, px, slot);
      return;
    }

    const rig = this.getOrBuildRig(config);
    const phase = now * 0.001 + slot.id * 0.7;
    const reduced = this.reducedMotion;
    const speechAmp =
      mood === "speaking"
        ? Math.max(slot.audioLevel, reduced ? 0 : 0.32 + Math.sin(phase * 11) * 0.18)
        : mood === "listening"
          ? slot.audioLevel * 0.65
          : 0;

    const bob = reduced
      ? 0
      : mood === "done"
        ? Math.abs(Math.sin(phase * 3.8)) * 0.09
        : Math.sin(phase * (mood === "thinking" ? 2.8 : 1.8)) * 0.045;
    const pokeLift = slot.pokeImpulse > 0 ? Math.sin(slot.pokeImpulse * Math.PI) * 0.14 : 0;
    const listenZ = mood === "listening" ? 0.14 : 0;

    rig.root.position.set(0, bob + pokeLift, slot.hoverAmount * 0.16 + listenZ);
    rig.root.scale.setScalar(1 + slot.hoverAmount * 0.055 + speechAmp * 0.065);
    rig.torso.rotation.y =
      slot.yaw * 0.35 + (slot.pokeImpulse > 0 ? Math.sin(slot.pokeImpulse * Math.PI * 2) * 0.25 : 0);
    rig.torso.rotation.x = slot.pitch * 0.22 + (mood === "listening" ? -0.08 : 0);
    rig.head.rotation.y = slot.yaw * 0.72;
    rig.head.rotation.x = slot.pitch * 0.58;
    rig.head.rotation.z = slot.roll;

    const baseEyeZ = config.model3d === "chad" ? 0.49 : 0.63;
    const baseEyeY = config.model3d === "chad" ? 0.01 : config.model3d === "orb" ? 0.04 : 0.02;
    rig.eyeGroup.position.set(slot.eyeX * 0.75, baseEyeY + slot.eyeY * 0.6, baseEyeZ);

    for (const target of rig.blinkTargets) {
      target.scale.y = config.model3d === "chad" ? slot.blinkScale * 0.75 : slot.blinkScale;
    }

    if (rig.orbCore) {
      const pulse = 1 + speechAmp * 0.16 + (mood === "thinking" && !reduced ? Math.sin(phase * 4.5) * 0.04 : 0);
      rig.orbCore.scale.setScalar(pulse);
    }
    if (rig.haloRing) {
      rig.haloRing.rotation.z = reduced ? 0 : phase * (mood === "thinking" ? 2.4 : mood === "speaking" ? 1.8 : 0.65);
    }
    if (rig.orbDots) {
      rig.orbDots.forEach((dot, idx) => {
        if (mood === "speaking") {
          const spread = (idx - 1.5) * 0.52;
          const danceY = reduced ? 0 : Math.sin(phase * 10 + idx * 1.25) * (0.18 + speechAmp * 0.48);
          dot.position.set(spread, danceY, 0.78);
          dot.scale.setScalar(0.95 + speechAmp * 0.35);
        } else if (mood === "thinking") {
          const a = phase * 3.1 + (idx * Math.PI) / 2;
          dot.position.set(Math.cos(a) * 1.02, Math.sin(a * 1.5) * 0.28, Math.sin(a) * 1.02);
          dot.scale.setScalar(0.92);
        } else if (mood === "listening") {
          const a = phase * 1.2 + (idx * Math.PI) / 2;
          const r = 1.08 + slot.audioLevel * 0.25;
          dot.position.set(Math.cos(a) * r, 0, Math.sin(a) * r);
          dot.scale.setScalar(1.0 + slot.audioLevel * 0.32);
        } else {
          const a = (reduced ? 0.25 : phase * 0.85) + (idx * Math.PI) / 2;
          dot.position.set(Math.cos(a) * 0.96, Math.sin(phase * 2 + idx) * 0.08, Math.sin(a) * 0.96);
          dot.scale.setScalar(0.85);
        }
      });
    }

    for (const orb of rig.orbiters) {
      if (config.model3d === "lumi") {
        orb.rotation.y = reduced ? 0.2 : phase * (mood === "thinking" ? 3.2 : 1.4);
      } else if (config.model3d === "nova") {
        orb.rotation.z = reduced ? 0.2 : phase * (mood === "thinking" ? 2.8 : 1.1);
      } else if (config.model3d === "pip") {
        orb.position.y = 0.14 + (reduced ? 0 : Math.sin(phase * 2.2) * 0.06);
        orb.rotation.y = -0.35 + slot.yaw * 0.25;
      } else if (config.model3d === "rex") {
        orb.position.y = 0.85 + (reduced ? 0 : Math.sin(phase * 2.6) * 0.035);
      }
    }
    for (const ch of rig.clockHands) {
      ch.rotation.z = reduced ? -0.4 : -phase * (mood === "thinking" ? 4.8 : 2.4);
    }

    this.scene.add(rig.root);
    const yTop = Math.max(0, this.pixelBuf - px);
    this.renderer.setScissorTest(true);
    this.renderer.setViewport(0, yTop, px, px);
    this.renderer.setScissor(0, yTop, px, px);
    this.renderer.render(this.scene, this.camera);
    this.renderer.setScissorTest(false);
    this.scene.remove(rig.root);

    ctx.drawImage(this.renderer.domElement, 0, 0, px, px, 0, 0, px, px);
  }

  private stepPhysics(slot: BotSlot, now: number) {
    let targetYaw = 0;
    let targetPitch = 0;
    let moodRoll = 0;
    const mood = slot.config.mood ?? "idle";

    if (slot.config.interactive !== false && (this.hasPointer || slot.hovered)) {
      const rect = slot.canvas.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        const cx = rect.left + rect.width * 0.5;
        const cy = rect.top + rect.height * 0.5;
        const dx = clamp((this.pointerX - cx) / (slot.hovered ? 120 : 280), -1, 1);
        const dy = clamp((this.pointerY - cy) / (slot.hovered ? 120 : 240), -1, 1);
        const weight = slot.hovered ? 1.0 : 0.58;
        targetYaw = dx * 0.55 * weight;
        targetPitch = dy * 0.42 * weight;
      }
    }

    // Layered expressive mood offsets (always active even while pointer tracks!).
    if (!this.reducedMotion) {
      if (mood === "thinking") {
        targetYaw += Math.sin(now * 0.0022) * 0.14;
        targetPitch -= 0.12;
        moodRoll = Math.sin(now * 0.003) * 0.09;
      } else if (mood === "listening") {
        targetPitch -= 0.11;
        moodRoll = 0.08;
      } else if (mood === "speaking") {
        targetPitch += Math.sin(now * 0.011) * (0.04 + slot.audioLevel * 0.08);
      }
    }
    if (slot.errorImpulse > 0) {
      targetYaw += Math.sin(slot.errorImpulse * Math.PI * 6) * 0.35;
      slot.errorImpulse = Math.max(0, slot.errorImpulse - 0.065);
    }

    const lerpRate = this.reducedMotion ? 1 : 0.16;
    slot.yaw += (targetYaw - slot.yaw) * lerpRate;
    slot.pitch += (targetPitch - slot.pitch) * lerpRate;
    slot.roll += (-targetYaw * 0.18 + moodRoll - slot.roll) * lerpRate;
    slot.eyeX += (clamp(targetYaw * 0.16, -0.09, 0.09) - slot.eyeX) * 0.24;
    slot.eyeY += (clamp(-targetPitch * 0.14, -0.07, 0.07) - slot.eyeY) * 0.24;

    const targetHover = slot.hovered ? 1 : 0;
    slot.hoverAmount += (targetHover - slot.hoverAmount) * (this.reducedMotion ? 1 : 0.18);

    if (slot.pokeImpulse > 0) {
      slot.pokeImpulse = Math.max(0, slot.pokeImpulse - 0.055);
    }

    if (!this.reducedMotion && now >= slot.nextBlinkAt) {
      slot.blinkScale = 0.12;
      slot.nextBlinkAt = now + 2600 + Math.random() * 2800;
    } else {
      slot.blinkScale += (1 - slot.blinkScale) * 0.28;
    }
  }

  private ensureTick() {
    if (this.reducedMotion) return;
    const anyVisible = [...this.slots.values()].some((s) => s.visible);
    if (anyVisible && this.raf === null) {
      this.raf = window.requestAnimationFrame(this.tick);
    } else if (!anyVisible && this.raf !== null) {
      window.cancelAnimationFrame(this.raf);
      this.raf = null;
    }
  }

  private tick = (now: number) => {
    this.raf = null;
    if (typeof document !== "undefined" && document.visibilityState === "visible") {
      for (const slot of this.slots.values()) {
        if (slot.visible) {
          this.renderSlotOnce(slot, now);
        }
      }
    }
    this.ensureTick();
  };
}

let sharedStage: SharedBotStage | null = null;

export function getSharedBotStage(): SharedBotStage {
  if (!sharedStage) {
    sharedStage = new SharedBotStage();
  }
  return sharedStage;
}

export function setBotAudioLevel(canvas: HTMLCanvasElement | null, level: number) {
  if (canvas && sharedStage) {
    sharedStage.setAudioLevel(canvas, level);
  }
}
