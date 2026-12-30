import * as THREE from "three";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";
import { prefs, subscribePrefs } from "../prefs";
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
  /** Keep the rig, eyes, and error glow in equal-channel greys. */
  monochrome?: boolean;
}

interface BotSlot {
  id: number;
  canvas: HTMLCanvasElement;
  config: BotRenderConfig;
  visible: boolean;
  hovered: boolean;
  dragging: boolean;
  yaw: number;
  pitch: number;
  roll: number;
  orbitYaw: number;
  orbitPitch: number;
  orbitVelY: number;
  orbitVelX: number;
  spin360: number;
  eyeX: number;
  eyeY: number;
  hoverAmount: number;
  pokeImpulse: number;
  errorImpulse: number;
  prevMood: BotMood;
  audioLevel: number;
  blinkScale: number;
  nextBlinkAt: number;
  settleUntil: number;
  lastRenderAt: number;
  lastKey: string;
  cachedRect: DOMRect | null;
  rectMeasuredAt: number;
}

interface RigHandle {
  root: THREE.Group;
  body: THREE.Group;
  eyeGroup?: THREE.Group;
  blinkTargets: THREE.Object3D[];
  baseEyeZ: number;
  baseEyeY: number;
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
  return "milo";
}

function configKey(c: BotRenderConfig): string {
  const col = c.colors;
  return `${c.model3d}|${col.primary}|${col.secondary}|${col.accent}|${col.eyes}|${col.bg}|${col.finish}|${c.monochrome ? "mono" : "color"}`;
}

function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}

const scratchColorA = new THREE.Color();
const scratchColorB = new THREE.Color();

function hexMix(hexA: string, hexB: string, t: number): THREE.Color {
  scratchColorA.set(hexA || "#F4F4F4");
  scratchColorB.set(hexB);
  scratchColorA.lerp(scratchColorB, t);
  return scratchColorA;
}

function smartEyeHex(primaryHex: string): string {
  try {
    scratchColorA.set(primaryHex || "#F4F4F4");
    const lum = 0.2126 * scratchColorA.r + 0.7152 * scratchColorA.g + 0.0722 * scratchColorA.b;
    return lum < 0.09 ? "#F5F5F5" : "#111111";
  } catch {
    return "#111111";
  }
}

function makeCharacterMaterial(hex: string, finish: string): THREE.MeshPhysicalMaterial {
  let roughness = 0.28;
  let metalness = 0.08;
  let clearcoat = 0.55;
  let clearcoatRoughness = 0.18;

  if (finish === "glossy") {
    roughness = 0.14;
    metalness = 0.08;
    clearcoat = 1.0;
    clearcoatRoughness = 0.08;
  } else if (finish === "metallic") {
    roughness = 0.22;
    metalness = 0.78;
    clearcoat = 0.85;
    clearcoatRoughness = 0.12;
  } else if (finish === "marble") {
    roughness = 0.34;
    metalness = 0.05;
    clearcoat = 0.45;
    clearcoatRoughness = 0.24;
  }

  return new THREE.MeshPhysicalMaterial({
    color: new THREE.Color(hex || "#F4F4F4"),
    roughness,
    metalness,
    clearcoat,
    clearcoatRoughness,
  });
}

function makeDispose(root: THREE.Group): () => void {
  return () => {
    root.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        obj.geometry.dispose();
        const disposeMat = (m: THREE.Material) => {
          if ("map" in m && m.map instanceof THREE.Texture) {
            m.map.dispose();
          }
          m.dispose();
        };
        if (Array.isArray(obj.material)) obj.material.forEach(disposeMat);
        else disposeMat(obj.material);
      }
    });
  };
}

/** Smoothly rounded N-gon shape for clean sculpted geometric tokens (Hexagon, Squircle, Delta). */
function createRoundedPolygon(sides: number, radius: number, cornerRadius: number, rotOffset = 0): THREE.Shape {
  const pts: THREE.Vector2[] = [];
  for (let i = 0; i < sides; i++) {
    const a = (i / sides) * Math.PI * 2 + rotOffset;
    pts.push(new THREE.Vector2(Math.cos(a) * radius, Math.sin(a) * radius));
  }
  const shape = new THREE.Shape();
  for (let i = 0; i < sides; i++) {
    const prev = pts[(i - 1 + sides) % sides]!;
    const curr = pts[i]!;
    const next = pts[(i + 1) % sides]!;
    const v1 = prev.clone().sub(curr);
    const v2 = next.clone().sub(curr);
    const len1 = v1.length();
    const len2 = v2.length();
    const cr = Math.min(cornerRadius, len1 * 0.44, len2 * 0.44);
    const pStart = curr.clone().add(v1.normalize().multiplyScalar(cr));
    const pEnd = curr.clone().add(v2.normalize().multiplyScalar(cr));
    if (i === 0) shape.moveTo(pStart.x, pStart.y);
    else shape.lineTo(pStart.x, pStart.y);
    shape.quadraticCurveTo(curr.x, curr.y, pEnd.x, pEnd.y);
  }
  shape.closePath();
  return shape;
}

/** Plump sculpted 4-point star silhouette. */
function createPlumpStar(outer = 0.84, inner = 0.44): THREE.Shape {
  const shape = new THREE.Shape();
  const pts = 4;
  for (let i = 0; i < pts; i++) {
    const a0 = (i / pts) * Math.PI * 2 + Math.PI / 2;
    const aMid = a0 + Math.PI / pts;
    const a1 = ((i + 1) / pts) * Math.PI * 2 + Math.PI / 2;
    const p0 = new THREE.Vector2(Math.cos(a0) * outer, Math.sin(a0) * outer);
    const pm = new THREE.Vector2(Math.cos(aMid) * inner, Math.sin(aMid) * inner);
    const p1 = new THREE.Vector2(Math.cos(a1) * outer, Math.sin(a1) * outer);

    const tStart = p0.clone().lerp(pm, 0.22);
    const tMid1 = pm.clone().lerp(p0, 0.22);
    const tMid2 = pm.clone().lerp(p1, 0.22);
    const tEnd = p1.clone().lerp(pm, 0.22);

    if (i === 0) shape.moveTo(tStart.x, tStart.y);
    else shape.quadraticCurveTo(p0.x, p0.y, tStart.x, tStart.y);
    shape.lineTo(tMid1.x, tMid1.y);
    shape.quadraticCurveTo(pm.x, pm.y, tMid2.x, tMid2.y);
    shape.lineTo(tEnd.x, tEnd.y);
  }
  const firstA = Math.PI / 2;
  const firstP = new THREE.Vector2(Math.cos(firstA) * outer, Math.sin(firstA) * outer);
  const firstMid = new THREE.Vector2(Math.cos(firstA + Math.PI / pts) * inner, Math.sin(firstA + Math.PI / pts) * inner);
  const firstStart = firstP.clone().lerp(firstMid, 0.22);
  shape.quadraticCurveTo(firstP.x, firstP.y, firstStart.x, firstStart.y);
  shape.closePath();
  return shape;
}

/** Smooth organic teardrop / spark silhouette. */
function createTeardrop(scale = 0.82): THREE.Shape {
  const s = new THREE.Shape();
  s.moveTo(0, 0.96 * scale);
  s.bezierCurveTo(0.28 * scale, 0.62 * scale, 0.86 * scale, 0.14 * scale, 0.82 * scale, -0.3 * scale);
  s.bezierCurveTo(0.78 * scale, -0.76 * scale, 0.4 * scale, -0.96 * scale, 0, -0.96 * scale);
  s.bezierCurveTo(-0.4 * scale, -0.96 * scale, -0.78 * scale, -0.76 * scale, -0.82 * scale, -0.3 * scale);
  s.bezierCurveTo(-0.86 * scale, 0.14 * scale, -0.28 * scale, 0.62 * scale, 0, 0.96 * scale);
  s.closePath();
  return s;
}

/** Smooth 4-lobe sculpted clover / quatrefoil silhouette. */
function createClover(radius = 0.72): THREE.Shape {
  const s = new THREE.Shape();
  const lobes = 4;
  const samples = 96;
  for (let i = 0; i <= samples; i++) {
    const t = (i / samples) * Math.PI * 2;
    const r = radius * (0.94 + 0.17 * Math.cos(lobes * (t - Math.PI / 4)));
    const x = Math.cos(t) * r;
    const y = Math.sin(t) * r;
    if (i === 0) s.moveTo(x, y);
    else s.lineTo(x, y);
  }
  s.closePath();
  return s;
}

/** Smooth 5-lobe soft cloud silhouette. */
function createCloud(radius = 0.72): THREE.Shape {
  const s = new THREE.Shape();
  const samples = 100;
  for (let i = 0; i <= samples; i++) {
    const t = (i / samples) * Math.PI * 2;
    const r = radius * (0.94 + 0.13 * Math.cos(5 * t + 0.4) + 0.06 * Math.sin(3 * t));
    const x = Math.cos(t) * r * 1.1;
    const y = Math.sin(t) * r * 0.92;
    if (i === 0) s.moveTo(x, y);
    else s.lineTo(x, y);
  }
  s.closePath();
  return s;
}

/** A soft T with a recessed visor. Geometry is shared across all visible sizes. */
function buildTaskmasterMark(monochrome = false): RigHandle {
  const root = new THREE.Group();
  const body = new THREE.Group();
  const eyeGroup = new THREE.Group();
  const shell = makeCharacterMaterial(monochrome ? "#EEEEEE" : "#FF692C", "satin");
  const visor = new THREE.MeshStandardMaterial({ color: "#14131A", roughness: 0.4 });
  const ivory = new THREE.MeshBasicMaterial({ color: "#FFFDF5" });
  root.add(body);
  // Recess the join between the rounded shoulders, keeping the full silhouette centered.
  const neck = new THREE.Mesh(new RoundedBoxGeometry(0.46, 0.32, 0.42, 3, 0.09), shell);
  neck.position.y = -0.15;
  const stem = new THREE.Mesh(new RoundedBoxGeometry(0.72, 0.70, 0.66, 4, 0.23), shell);
  stem.position.y = -0.53;
  const crown = new THREE.Mesh(new RoundedBoxGeometry(1.83, 0.94, 0.78, 5, 0.34), shell);
  crown.position.y = 0.36;
  const face = new THREE.Mesh(new RoundedBoxGeometry(1.22, 0.59, 0.22, 4, 0.11), visor);
  face.position.set(0, 0.35, 0.33);
  body.add(stem, neck, crown, face, eyeGroup);
  const blinkTargets = [-0.22, 0.22].map(x => {
    const eye = new THREE.Mesh(new THREE.CapsuleGeometry(0.073, 0.14, 5, 12), ivory);
    eye.position.x = x;
    eyeGroup.add(eye);
    return eye;
  });
  return { root, body, eyeGroup, blinkTargets, baseEyeY: 0.35, baseEyeZ: 0.45, dispose: makeDispose(root) };
}

/**
 * Taskmaster Niche Bot Character Tokens:
 * Tactile sculpted 3D geometric silhouettes with expressive cursor-tracking pill eyes
 * that glide, blink naturally, and respond to mood & audio.
 */
function buildNicheBotToken(model: Exclude<BotModel3D, "chad">, colors: BotColors): RigHandle {
  const root = new THREE.Group();
  const body = new THREE.Group();
  const eyeGroup = new THREE.Group();
  const blinkTargets: THREE.Object3D[] = [];
  root.add(body);

  const primaryHex = colors.primary || "#F4F4F4";
  const bodyMat = makeCharacterMaterial(primaryHex, colors.finish || "glossy");
  const eyeColor = smartEyeHex(primaryHex);
  const eyeMat = new THREE.MeshPhysicalMaterial({
    color: new THREE.Color(eyeColor),
    roughness: 0.18,
    metalness: 0.08,
    clearcoat: 0.9,
    emissive: eyeColor === "#F5F5F5" ? new THREE.Color("#FFFFFF") : new THREE.Color(0x000000),
    emissiveIntensity: eyeColor === "#F5F5F5" ? 0.35 : 0,
  });

  const extrudeOpts: THREE.ExtrudeGeometryOptions = {
    depth: 0.34,
    bevelEnabled: true,
    bevelThickness: 0.24,
    bevelSize: 0.15,
    bevelSegments: 4,
    curveSegments: 16,
  };

  let baseEyeZ = 0.44;
  let baseEyeY = 0.03;
  let eyeSpacing = 0.21;
  let tiltZ = 0;

  if (model === "lumi") {
    // Classic Plump Sphere / Pebble
    const geo = new THREE.SphereGeometry(0.84, 48, 48);
    const mesh = new THREE.Mesh(geo, bodyMat);
    mesh.scale.set(1.0, 0.96, 0.78);
    body.add(mesh);
    baseEyeZ = 0.65;
    baseEyeY = 0.05;
    eyeSpacing = 0.2;
  } else if (model === "milo") {
    // Soft Rounded Hexagon Token
    const shape = createRoundedPolygon(6, 0.76, 0.25, Math.PI / 6);
    const geo = new THREE.ExtrudeGeometry(shape, extrudeOpts);
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = 0.14;
    baseEyeZ = 0.43;
    eyeSpacing = 0.21;
  } else if (model === "pip") {
    // Tilted Cushion / Squircle
    const shape = createRoundedPolygon(4, 0.78, 0.28, Math.PI / 4);
    const geo = new THREE.ExtrudeGeometry(shape, extrudeOpts);
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = 0.18;
    baseEyeZ = 0.43;
    eyeSpacing = 0.19;
  } else if (model === "nova") {
    // Sculpted Plump 4-Point Star
    const shape = createPlumpStar(0.86, 0.46);
    const geo = new THREE.ExtrudeGeometry(shape, { ...extrudeOpts, bevelSize: 0.12, bevelThickness: 0.2 });
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = 0.06;
    baseEyeZ = 0.39;
    eyeSpacing = 0.18;
  } else if (model === "bolt") {
    // Organic Sculpted Teardrop / Spark
    const shape = createTeardrop(0.8);
    const geo = new THREE.ExtrudeGeometry(shape, { ...extrudeOpts, bevelSize: 0.14 });
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = 0.1;
    baseEyeZ = 0.42;
    baseEyeY = -0.08;
    eyeSpacing = 0.19;
  } else if (model === "hex") {
    // 4-Lobe Sculpted Clover Token
    const shape = createClover(0.72);
    const geo = new THREE.ExtrudeGeometry(shape, extrudeOpts);
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = 0.1;
    baseEyeZ = 0.43;
    eyeSpacing = 0.2;
  } else if (model === "rex") {
    // Softly-Rounded Delta Triangle Token
    const shape = createRoundedPolygon(3, 0.88, 0.28, Math.PI / 2);
    const geo = new THREE.ExtrudeGeometry(shape, { ...extrudeOpts, bevelSize: 0.13 });
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    mesh.position.y = -0.04;
    body.add(mesh);
    tiltZ = -0.1;
    baseEyeZ = 0.42;
    baseEyeY = -0.1;
    eyeSpacing = 0.18;
  } else {
    // "orb" — Sculpted Organic Cloud Token
    const shape = createCloud(0.72);
    const geo = new THREE.ExtrudeGeometry(shape, { ...extrudeOpts, bevelSize: 0.13 });
    geo.center();
    const mesh = new THREE.Mesh(geo, bodyMat);
    body.add(mesh);
    tiltZ = -0.06;
    baseEyeZ = 0.42;
    baseEyeY = 0.04;
    eyeSpacing = 0.2;
  }

  body.rotation.z = tiltZ;

  // Expressive sleek recessed vertical pill eyes that track the cursor smoothly
  eyeGroup.position.set(0, baseEyeY, baseEyeZ);
  body.add(eyeGroup);

  for (const side of [-1, 1]) {
    const eyeGeo = new THREE.CapsuleGeometry(0.072, 0.165, 10, 18);
    const eye = new THREE.Mesh(eyeGeo, eyeMat);
    eye.scale.set(1.0, 1.0, 0.55);
    eye.position.set(side * eyeSpacing, 0, 0);
    eyeGroup.add(eye);
    blinkTargets.push(eye);
  }

  return {
    root,
    body,
    eyeGroup,
    blinkTargets,
    baseEyeZ,
    baseEyeY,
    dispose: makeDispose(root),
  };
}

class SharedBotStage {
  private renderer: THREE.WebGLRenderer | null = null;
  private webglFailed = false;
  private scene = new THREE.Scene();
  private camera = new THREE.PerspectiveCamera(32, 1, 0.1, 20);
  private slots = new Map<number, BotSlot>();
  private rigs = new Map<string, RigHandle>();
  private nextId = 1;
  private raf: number | null = null;
  private idleDisposeTimer: number | null = null;
  private io: IntersectionObserver | null = null;
  private pointerX = window.innerWidth * 0.5;
  private pointerY = window.innerHeight * 0.45;
  private hasPointer = false;
  // Only live or settling portraits participate in the frame loop.
  private moving = new Set<BotSlot>();
  private tracking = new Set<BotSlot>();
  private reducedMotion = false;
  private pixelBuf = 0;
  private rectEpoch = 0;

  private keyLight: THREE.DirectionalLight;
  private hemi: THREE.HemisphereLight;
  private fillLight: THREE.DirectionalLight;

  constructor() {
    this.camera.position.set(0, 0.02, 4.15);
    this.camera.lookAt(0, 0, 0);

    // Sculpted soft studio lighting (clean highlights on satin ceramic)
    this.hemi = new THREE.HemisphereLight(0xffffff, 0x262632, 1.45);
    this.scene.add(this.hemi);

    this.keyLight = new THREE.DirectionalLight(0xffffff, 1.85);
    this.keyLight.position.set(2.8, 3.8, 4.6);
    this.scene.add(this.keyLight);

    this.fillLight = new THREE.DirectionalLight(0xe0ecff, 0.75);
    this.fillLight.position.set(-3.2, 1.2, 2.8);
    this.scene.add(this.fillLight);

    const rimLight = new THREE.DirectionalLight(0xffffff, 1.15);
    rimLight.position.set(-1.4, 2.8, -3.5);
    this.scene.add(rimLight);

    if (typeof window !== "undefined") {
      const media = window.matchMedia("(prefers-reduced-motion: reduce)");
      const syncMotion = () => {
        const reduced = media.matches || !prefs().motion;
        if (reduced === this.reducedMotion) return;
        this.reducedMotion = reduced;
        for (const slot of this.slots.values()) {
          if (reduced) {
            slot.hovered = slot.dragging = false;
            delete slot.canvas.dataset.botHovered;
            slot.spin360 = slot.pokeImpulse = slot.errorImpulse = slot.hoverAmount = 0;
            slot.orbitYaw = slot.orbitPitch = slot.orbitVelX = slot.orbitVelY = 0;
          }
          this.refresh(slot);
        }
      };
      syncMotion();
      media.addEventListener("change", syncMotion);
      subscribePrefs(syncMotion);
      window.addEventListener("pointermove", this.onGlobalPointer, { passive: true });
      window.addEventListener("pointerdown", this.onGlobalPointer, { passive: true });
      const bumpRects = () => {
        this.rectEpoch += 1;
      };
      window.addEventListener("resize", bumpRects, { passive: true });
      window.addEventListener("scroll", bumpRects, { passive: true, capture: true });
      document.addEventListener("visibilitychange", () => {
        if (!document.hidden) this.ensureTick();
      });
      if (typeof IntersectionObserver !== "undefined") {
        this.io = new IntersectionObserver(
          (entries) => {
            for (const ent of entries) {
              const id = Number((ent.target as HTMLElement).dataset.botSlotId);
              const slot = this.slots.get(id);
              if (slot) {
                slot.visible = ent.isIntersecting;
                if (slot.visible) {
                  slot.cachedRect = null;
                  this.refresh(slot);
                } else {
                  this.moving.delete(slot);
                  this.tracking.delete(slot);
                }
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
      this.pixelBuf = Math.min(Math.max(px, 128), 280);
      this.renderer.setSize(this.pixelBuf, this.pixelBuf, false);
    }
    return true;
  }

  private onGlobalPointer = (e: PointerEvent) => {
    this.pointerX = e.clientX;
    this.pointerY = e.clientY;
    this.hasPointer = true;
    // Pointer events × tracked logos, independent of the roster size.
    if (this.reducedMotion || !this.tracking.size) return;
    const until = performance.now() + 380;
    for (const slot of this.tracking) {
      slot.settleUntil = until;
      this.moving.add(slot);
    }
    this.ensureTick();
  };

  private refresh(slot: BotSlot) {
    if (!slot.visible) return;
    if (slot.config.interactive && (slot.hovered || (slot.config.model3d === "chad" && slot.config.size >= 64))) {
      this.tracking.add(slot);
    } else {
      this.tracking.delete(slot);
    }
    this.renderSlotOnce(slot, performance.now(), true);
    this.wake(slot);
  }

  private wake(slot: BotSlot) {
    if (!slot.visible || this.reducedMotion) return;
    this.moving.add(slot);
    this.ensureTick();
  }

  private scheduleIdleDispose() {
    if (this.idleDisposeTimer !== null || this.slots.size > 0) return;
    this.idleDisposeTimer = window.setTimeout(() => {
      this.idleDisposeTimer = null;
      if (this.slots.size > 0) return;
      for (const rig of this.rigs.values()) rig.dispose();
      this.rigs.clear();
      if (this.renderer) {
        this.renderer.dispose();
        this.renderer.forceContextLoss();
        this.renderer = null;
        this.pixelBuf = 0;
      }
    }, 15_000);
  }

  register(canvas: HTMLCanvasElement, config: BotRenderConfig): {
    update: (next: BotRenderConfig) => void;
    setAudioLevel: (level: number) => void;
    setHovered: (h: boolean) => void;
    setDragging: (d: boolean) => void;
    drag: (dx: number, dy: number) => void;
    poke: () => void;
    dispose: () => void;
  } {
    if (this.idleDisposeTimer !== null) {
      window.clearTimeout(this.idleDisposeTimer);
      this.idleDisposeTimer = null;
    }
    const id = this.nextId++;
    canvas.dataset.botSlotId = String(id);
    const now = performance.now();
    const slot: BotSlot = {
      id,
      canvas,
      config,
      visible: !this.io,
      hovered: false,
      dragging: false,
      yaw: 0,
      pitch: 0,
      roll: 0,
      orbitYaw: 0,
      orbitPitch: 0,
      orbitVelY: 0,
      orbitVelX: 0,
      spin360: 0,
      eyeX: 0,
      eyeY: 0,
      hoverAmount: 0,
      pokeImpulse: 0,
      errorImpulse: 0,
      prevMood: config.mood ?? "idle",
      audioLevel: 0,
      blinkScale: 1,
      nextBlinkAt: now + 1800 + (id % 5) * 650,
      settleUntil: 0,
      lastRenderAt: 0,
      lastKey: configKey(config),
      cachedRect: null,
      rectMeasuredAt: -1,
    };
    this.slots.set(id, slot);
    this.io?.observe(canvas);
    if (!this.io) this.refresh(slot);

    return {
      update: (next: BotRenderConfig) => {
        const nextMood = next.mood ?? "idle";
        const key = configKey(next);
        if (slot.lastKey === key && slot.prevMood === nextMood && slot.config.size === next.size &&
            slot.config.interactive === next.interactive) return;
        if (!this.reducedMotion && nextMood === "error" && slot.prevMood !== "error") {
          slot.errorImpulse = 1;
        }
        slot.prevMood = nextMood;
        slot.config = next;
        slot.lastKey = key;
        this.refresh(slot);
      },
      setAudioLevel: (level) => { slot.audioLevel = clamp(level, 0, 1); },
      setHovered: (h: boolean) => {
        if (slot.hovered === h || !slot.config.interactive || this.reducedMotion) return;
        slot.hovered = h;
        if (h) slot.canvas.dataset.botHovered = "true";
        else delete slot.canvas.dataset.botHovered;
        slot.cachedRect = null;
        slot.settleUntil = performance.now() + 400;
        if (h && slot.visible) this.tracking.add(slot);
        else if (slot.config.model3d !== "chad" || slot.config.size < 64) this.tracking.delete(slot);
        this.wake(slot);
      },
      setDragging: (d: boolean) => {
        if (this.reducedMotion) return;
        slot.dragging = d;
        this.wake(slot);
      },
      drag: (dx: number, dy: number) => {
        if (this.reducedMotion) return;
        const sensitivity = 0.022;
        const stepY = dx * sensitivity;
        const stepX = dy * sensitivity;
        slot.orbitYaw += stepY;
        slot.orbitPitch = clamp(slot.orbitPitch + stepX, -1.15, 1.15);
        slot.orbitVelY = clamp(stepY, -0.32, 0.32);
        slot.orbitVelX = clamp(stepX, -0.22, 0.22);
      },
      poke: () => {
        if (this.reducedMotion) return;
        this.wake(slot);
        slot.pokeImpulse = 1;
        slot.spin360 += Math.PI * 2;
      },
      dispose: () => {
        this.io?.unobserve(canvas);
        this.slots.delete(id);
        this.tracking.delete(slot);
        this.moving.delete(slot);
        if (this.slots.size === 0) {
          if (this.raf !== null) {
            cancelAnimationFrame(this.raf);
            this.raf = null;
          }
          this.scheduleIdleDispose();
        }
      },
    };
  }

  private getOrBuildRig(config: BotRenderConfig): RigHandle {
    const key = configKey(config);
    let rig = this.rigs.get(key);
    if (!rig) {
      if (this.rigs.size >= 32) {
        const oldestKey = this.rigs.keys().next().value;
        if (oldestKey) {
          this.rigs.get(oldestKey)?.dispose();
          this.rigs.delete(oldestKey);
        }
      }
      rig =
        config.model3d === "chad"
          ? buildTaskmasterMark(config.monochrome)
          : buildNicheBotToken(config.model3d, config.colors);
      this.rigs.set(key, rig);
    }
    return rig;
  }

  private drawBackdrop(ctx: CanvasRenderingContext2D, w: number, h: number, slot: BotSlot) {
    const bgHex = slot.config.colors.bg || "transparent";
    const glowHex = slot.config.colors.primary || "#E8E8E8";
    ctx.clearRect(0, 0, w, h);
    if (bgHex !== "transparent") {
      ctx.fillStyle = bgHex;
      ctx.fillRect(0, 0, w, h);
    }

    const offsetX = clamp(slot.eyeX * 0.2, -0.03, 0.03);
    const offsetY = clamp(slot.eyeY * 0.2, -0.03, 0.03);
    const cx = w * (0.5 + offsetX);
    const cy = h * (0.5 - offsetY);
    const r = Math.min(w, h) * clamp(0.42 + slot.hoverAmount * 0.03, 0.36, 0.46);
    const grad = ctx.createRadialGradient(cx, cy, 1, cx, cy, r);
    const effectiveGlow = slot.config.mood === "error" ? (slot.config.monochrome ? "#D0D0D0" : "#EF4444") : glowHex;
    const accentCol = hexMix(effectiveGlow, "#FFFFFF", 0.12);
    const cr = Math.round(accentCol.r * 255);
    const cg = Math.round(accentCol.g * 255);
    const cb = Math.round(accentCol.b * 255);
    const peakAlpha = bgHex === "transparent" ? 0.12 + slot.hoverAmount * 0.06 : 0.2;
    grad.addColorStop(0, `rgba(${cr}, ${cg}, ${cb}, ${peakAlpha})`);
    grad.addColorStop(0.65, `rgba(${cr}, ${cg}, ${cb}, ${(peakAlpha * 0.28).toFixed(3)})`);
    grad.addColorStop(1, `rgba(${cr}, ${cg}, ${cb}, 0)`);
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, w, h);
  }

  private drawFallback25D(ctx: CanvasRenderingContext2D, w: number, h: number, slot: BotSlot) {
    const c = slot.config.colors;
    const cx = w * 0.5;
    const cy = h * 0.5;
    const r = Math.min(w, h) * 0.36;

    ctx.save();
    if (slot.config.model3d === "chad") {
      ctx.translate(cx, cy);
      ctx.scale(w / 100, h / 100);
      ctx.rotate(slot.roll);
      ctx.fillStyle = slot.config.monochrome ? "#eeeeee" : "#ff692c";
      ctx.beginPath();
      ctx.roundRect(-17, -10, 34, 49, 12);
      ctx.roundRect(-41, -37, 82, 42, 15);
      ctx.fill();
      ctx.fillStyle = "#14131a";
      ctx.beginPath();
      ctx.roundRect(-28, -30, 56, 28, 8);
      ctx.fill();
      ctx.fillStyle = "#fffdf5";
      for (const x of [-10, 10]) {
        ctx.beginPath();
        ctx.roundRect(x - 3 + slot.eyeX * 30, -16 - 6 * slot.blinkScale + slot.eyeY * 20, 6, 12 * slot.blinkScale, 3);
        ctx.fill();
      }
      ctx.restore();
      return;
    }
    ctx.fillStyle = c.primary || "#F4F4F4";
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.fill();

    ctx.fillStyle = smartEyeHex(c.primary || "#F4F4F4");
    const ex = slot.eyeX * r * 0.35;
    const ey = -slot.eyeY * r * 0.35;
    const ew = Math.max(2, r * 0.16);
    const eh = Math.max(3, r * 0.34 * slot.blinkScale);
    ctx.beginPath();
    ctx.roundRect?.(cx - r * 0.28 + ex - ew / 2, cy + ey - eh / 2, ew, eh, ew / 2);
    ctx.roundRect?.(cx + r * 0.28 + ex - ew / 2, cy + ey - eh / 2, ew, eh, ew / 2);
    ctx.fill();
    ctx.restore();
  }

  private getSlotRect(slot: BotSlot): DOMRect {
    if (!slot.cachedRect || slot.rectMeasuredAt !== this.rectEpoch) {
      slot.cachedRect = slot.canvas.getBoundingClientRect();
      slot.rectMeasuredAt = this.rectEpoch;
    }
    return slot.cachedRect;
  }

  private isSlotActive(slot: BotSlot, now: number): boolean {
    const mood = slot.config.mood;
    return slot.dragging || now < slot.settleUntil ||
      mood === "thinking" || mood === "speaking" || mood === "listening" ||
      slot.blinkScale < 1 || slot.pokeImpulse > 0 || slot.errorImpulse > 0 || Math.abs(slot.spin360) > 0.005 ||
      Math.abs(slot.orbitVelY) > 0.0008 || Math.abs(slot.orbitVelX) > 0.0008 ||
      Math.abs(slot.orbitPitch) > 0.003 || Math.abs(Math.sin(slot.orbitYaw / 2)) > 0.002;
  }

  private renderSlotOnce(slot: BotSlot, now: number, force = false): boolean {
    const { canvas, config } = slot;
    const mood = config.mood ?? "idle";
    // Live moods use 30 fps. Input and inertia take priority at display cadence.
    if (!force && !slot.dragging && now >= slot.settleUntil && !slot.spin360 &&
        (mood === "thinking" || mood === "listening" || mood === "speaking") &&
        now - slot.lastRenderAt < 32) return false;
    const rect = this.getSlotRect(slot);
    if (rect.width <= 0 || rect.height <= 0 || rect.right <= 0 || rect.bottom <= 0) return false;
    slot.lastRenderAt = now;

    const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
    const px = Math.min(Math.max(Math.round(config.size * dpr), 48), 280);
    if (canvas.width !== px || canvas.height !== px) {
      canvas.width = px;
      canvas.height = px;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return false;

    this.stepPhysics(slot, now, rect);
    this.drawBackdrop(ctx, px, px, slot);

    if (!this.ensureRenderer(px) || !this.renderer) {
      this.drawFallback25D(ctx, px, px, slot);
      return true;
    }

    // Monochrome avatars share this stage with colored ones. Drop the blue
    // fill for a grey slot so a Bots portrait does not pick up a hue.
    if (config.monochrome) {
      this.hemi.groundColor.set(0x2a2a2a);
      this.fillLight.color.set(0xffffff);
    } else {
      this.hemi.groundColor.set(0x262632);
      this.fillLight.color.set(0xe0ecff);
    }

    const rig = this.getOrBuildRig(config);
    const phase = now * 0.001 + slot.id * 0.7;
    const reduced = this.reducedMotion;
    const speechAmp =
      mood === "speaking"
        ? Math.max(
            slot.audioLevel,
            reduced ? 0 : 0.34 + Math.sin(phase * 10.5) * 0.18 + Math.sin(phase * 6.2) * 0.1,
          )
        : mood === "listening"
          ? Math.max(slot.audioLevel * 0.65, reduced ? 0 : 0.12 + Math.sin(phase * 4.2) * 0.06)
          : 0;

    const bob = reduced
      ? 0
      : mood === "speaking"
        ? Math.abs(Math.sin(phase * 6.4)) * (0.048 + speechAmp * 0.04)
        : mood === "thinking"
          ? Math.sin(phase * 2.2) * 0.052
          : mood === "done"
            ? Math.abs(Math.sin(phase * 3.8)) * 0.08
            : Math.sin(phase * 1.6) * 0.032;
    const pokeLift = slot.pokeImpulse > 0 ? Math.sin(slot.pokeImpulse * Math.PI) * 0.16 : 0;
    const pokeSpin = slot.pokeImpulse > 0 ? Math.sin(slot.pokeImpulse * Math.PI * 2) * 0.22 : 0;

    // Expressive talking & thinking motion overlays
    const talkNod = !reduced && mood === "speaking" ? Math.sin(phase * 9.2) * 0.13 + speechAmp * 0.09 : 0;
    const talkSway = !reduced && mood === "speaking" ? Math.sin(phase * 3.4) * 0.24 : 0;
    const thinkSway = !reduced && mood === "thinking" ? Math.sin(phase * 1.55) * 0.32 : 0;
    const thinkTilt = !reduced && mood === "thinking" ? Math.cos(phase * 1.25) * 0.11 : 0;

    rig.root.position.set(0, bob + pokeLift, slot.hoverAmount * 0.14 + (mood === "speaking" ? speechAmp * 0.08 : 0));
    rig.root.scale.setScalar(1 + slot.hoverAmount * 0.06 + speechAmp * 0.1);

    rig.body.rotation.y = slot.orbitYaw + slot.yaw * 0.72 + talkSway + thinkSway + pokeSpin * 0.35;
    rig.body.rotation.x = clamp(slot.orbitPitch + slot.pitch * 0.52 + talkNod, -1.1, 1.1);
    rig.body.rotation.z = thinkTilt * 0.8;
    this.keyLight.position.set(
      2.8 + (!reduced && (mood === "thinking" || mood === "speaking") ? Math.sin(phase * 1.8) * 1.6 : 0),
      3.8,
      4.6,
    );

    if (rig.eyeGroup) {
      const lookX = slot.eyeX * 1.15 + (mood === "thinking" && !reduced ? Math.sin(phase * 1.6) * 0.08 : 0);
      const lookY = slot.eyeY * 0.95 + (mood === "thinking" ? 0.07 : 0);
      rig.eyeGroup.position.set(
        clamp(lookX, -0.15, 0.15),
        rig.baseEyeY + clamp(lookY, -0.12, 0.12),
        rig.baseEyeZ,
      );
    }

    for (const target of rig.blinkTargets) {
      target.scale.y = slot.blinkScale * (1 + slot.hoverAmount * 0.08 + speechAmp * 0.14);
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
    return true;
  }

  private stepPhysics(slot: BotSlot, now: number, rect: DOMRect) {
    let targetYaw = 0;
    let targetPitch = 0;
    let moodRoll = 0;
    const mood = slot.config.mood ?? "idle";

    if (!this.reducedMotion && this.hasPointer && this.tracking.has(slot)) {
      if (rect.width > 0 && rect.height > 0) {
        const cx = rect.left + rect.width * 0.5;
        const cy = rect.top + rect.height * 0.5;
        const dx = clamp((this.pointerX - cx) / (slot.hovered ? 115 : 260), -1, 1);
        const dy = clamp((this.pointerY - cy) / (slot.hovered ? 115 : 230), -1, 1);
        const weight = slot.hovered ? 1.0 : 0.78;
        targetYaw = dx * 0.64 * weight;
        targetPitch = dy * 0.48 * weight;
      }
    }

    if (!this.reducedMotion) {
      if (mood === "thinking") {
        targetYaw += Math.sin(now * 0.002) * 0.12;
        targetPitch -= 0.1;
        moodRoll = Math.sin(now * 0.0028) * 0.07;
      } else if (mood === "listening") {
        targetPitch -= 0.1;
        moodRoll = 0.06;
      } else if (mood === "speaking") {
        targetPitch += Math.sin(now * 0.011) * (0.04 + slot.audioLevel * 0.08);
      }
    }
    if (slot.errorImpulse > 0) {
      targetYaw += Math.sin(slot.errorImpulse * Math.PI * 5) * 0.28 * slot.errorImpulse;
      slot.errorImpulse = Math.max(0, slot.errorImpulse - 0.045);
    }

    const lerp = this.reducedMotion ? 1 : slot.hovered ? 0.32 : 0.22;
    slot.yaw += (targetYaw - slot.yaw) * lerp;
    slot.pitch += (targetPitch - slot.pitch) * lerp;

    // 360° interactive orbit physics: smooth inertial coasting + full 2π poke spin
    if (!slot.dragging) {
      if (Math.abs(slot.spin360) > 0.005) {
        const step = this.reducedMotion ? slot.spin360 : slot.spin360 * 0.14;
        slot.orbitYaw += step;
        slot.spin360 -= step;
        if (slot.spin360 < 0.005) slot.spin360 = 0;
      }
      if (Math.abs(slot.orbitVelY) > 0.0008 || Math.abs(slot.orbitVelX) > 0.0008) {
        slot.orbitYaw += slot.orbitVelY;
        slot.orbitPitch = clamp(slot.orbitPitch + slot.orbitVelX, -1.15, 1.15);
        slot.orbitVelY *= 0.93;
        slot.orbitVelX *= 0.9;
      } else if (!this.reducedMotion) {
        // Gently spring pitch back toward level while keeping full 360° yaw settled cleanly to nearest front face
        slot.orbitPitch *= 0.95;
        const nearestTurn = Math.round(slot.orbitYaw / (Math.PI * 2)) * Math.PI * 2;
        const delta = nearestTurn - slot.orbitYaw;
        if (Math.abs(delta) > 0.002) {
          slot.orbitYaw += delta * 0.09;
        }
      }
    }
    slot.roll += (-slot.yaw * 0.12 + moodRoll - slot.roll) * lerp;
    slot.eyeX += (clamp(targetYaw * 0.22, -0.14, 0.14) - slot.eyeX) * 0.22;
    slot.eyeY += (clamp(-targetPitch * 0.18, -0.11, 0.11) - slot.eyeY) * 0.22;

    const hoverTarget = slot.hovered ? 1 : 0;
    slot.hoverAmount += (hoverTarget - slot.hoverAmount) * 0.16;
    if (slot.pokeImpulse > 0) {
      slot.pokeImpulse = Math.max(0, slot.pokeImpulse - 0.055);
    }

    // Natural smooth blink cycle
    if (!this.reducedMotion && now >= slot.nextBlinkAt) {
      const elapsed = now - slot.nextBlinkAt;
      if (elapsed < 75) {
        slot.blinkScale = clamp(1 - elapsed / 75, 0.12, 1);
      } else if (elapsed < 160) {
        slot.blinkScale = clamp(0.12 + ((elapsed - 75) / 85) * 0.88, 0.12, 1);
      } else {
        slot.blinkScale = 1;
        slot.nextBlinkAt = now + 2400 + ((slot.id * 937 + Math.floor(now)) % 2800);
      }
    } else {
      slot.blinkScale = 1;
    }
  }

  private ensureTick() {
    if (!this.moving.size || this.raf !== null || this.reducedMotion || (typeof document !== "undefined" && document.hidden)) return;
    const loop = (now: number) => {
      if (typeof document !== "undefined" && document.hidden) {
        this.raf = null;
        return;
      }
      for (const slot of this.moving) {
        if (this.reducedMotion || !this.isSlotActive(slot, now)) {
          this.moving.delete(slot);
          continue;
        }
        this.renderSlotOnce(slot, now);
      }
      if (this.moving.size) {
        this.raf = requestAnimationFrame(loop);
      } else {
        this.raf = null;
      }
    };
    this.raf = requestAnimationFrame(loop);
  }
}

let sharedStage: SharedBotStage | null = null;

export function getSharedBotStage(): SharedBotStage {
  if (!sharedStage) {
    sharedStage = new SharedBotStage();
  }
  return sharedStage;
}

export type BotController = ReturnType<SharedBotStage["register"]>;
