import {
  NeutralToneMapping, AmbientLight, BufferGeometry, CapsuleGeometry, Color, DirectionalLight, Fog, Group, HemisphereLight, LatheGeometry,
  Mesh, MeshStandardMaterial, PCFShadowMap, PerspectiveCamera, PlaneGeometry, Raycaster, Scene, SphereGeometry, SRGBColorSpace,
  CustomBlending, ShaderMaterial, SrcAlphaFactor, Vector2, Vector3, WebGLRenderer, ZeroFactor, type Texture,
} from "three";
import { mergeGeometries } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import type { BotMoodState, BotShape, DayMark } from "../store/types";
import { Confetti, Lamp, breeze, clock, contact, motes, screenPattern, stars } from "./air";
import { holdWorldBusy, registerSharedStage, setWorldBusy } from "./busy";
import { Character } from "./character";
import { DESK, ISLAND_R, buildIsland, type Built } from "./island";
import { buildIslandAsync, buildsAside, prepareBlueprintAsync } from "./meshPool";
import { skyFor } from "./sky";
import { LIGHT, RefreshClock, restEvery } from "./quality";
import { roomLight } from "./roomLight";
import { compileGently } from "./gently";
import { markWorldLive, registerWorldDisposer, takeBootWebGL } from "./support";

export type WorldMode = "room" | "overview" | "talk";
export interface WorldBot { id: string; shape: BotShape; body: string; accent: string }
export interface Label { id: string; x: number; y: number; shown: boolean }

interface Place {
  bot: WorldBot;
  /** Where it floats now, and the way to where it belongs: from, to and how much of that is done. */
  at: Vector3;
  from: Vector3;
  goal: Vector3;
  move: number;
  /** Goes out of sight before it takes its new place. */
  hop: boolean;
  /** So no two of them bob together. */
  beat: number;
  group: Group;
  character: Character;
  built: Built;
  drift: Mesh;
  castMeshes: Mesh[];
  casting: boolean;
  shade: ReturnType<typeof contact>;
  screen: MeshStandardMaterial;
  glow: number;
  alarm: Group;
  alarmGeo: CapsuleGeometry;
  alarmMat: MeshStandardMaterial;
  state: BotMoodState;
  grow: number;
  /** 0 when put away, 1 when it stands there. Islands come and go through this, never at once. */
  show: number;
}

/** On a phone, breathing and drifting run at about 45 frames a second under the hand and 30 away from it, and rest after a while. */
const AMBIENT_MS = 24;
const AMBIENT_AWAY_MS = 33;
const REST_DESKTOP_MS = 34;
const REST_DESKTOP_BACKGROUND_MS = 42;
const CALM_AFTER_MS = 25_000;
const FOV = 30;
/** How much a flight leans towards its start: it leaves promptly and spends longer arriving. */
const LEAN = 0.35;
/** The look settles on the new bot before the camera has finished moving. */
const AIM_EARLY = 0.86;
const SCROLL_PAUSE_MS = 180;
/** Where the bot stands on its island. */
const STAND = new Vector3(-0.35, 0, 0.1);

const line = (points: [number, number][], round: number) => new LatheGeometry(points.map(([x, y]) => new Vector2(x, y)), round);
/** A lantern: foot, post and cap in one piece, and the glass between them. */
const postParts = [
  line([[0, 0], [0.062, 0], [0.062, 0.014], [0.03, 0.03], [0.017, 0.05], [0.017, 0.2], [0.05, 0.222], [0.05, 0.236], [0, 0.238]], 16),
  line([[0.066, 0.374], [0.07, 0.382], [0.045, 0.41], [0.014, 0.424], [0.016, 0.442], [0, 0.45]], 16),
];
const postGeo = mergeGeometries(postParts)!;
for (const g of postParts) g.dispose();
const lampGeo = line([[0, 0.232], [0.042, 0.236], [0.064, 0.27], [0.068, 0.31], [0.06, 0.35], [0.044, 0.378], [0, 0.382]], 18);
const screenGeo = new PlaneGeometry(0.66, 0.42);
const puffGeo = LIGHT ? new SphereGeometry(1, 20, 14) : new SphereGeometry(1, 32, 22);
let groundVerified = false;

/** Where the neighbours of the bot in front float: behind it and to the sides, so none hides it and one is always in sight. */
const SEATS = [new Vector3(-3.5, 0.6, -13), new Vector3(3.9, 1.1, -16.5), new Vector3(-6.6, 2.4, -31)];
/** How long an island takes to float to another place. */
const DRIFT_S = 1.5;

/** Seen from above, all of them: slots on a sunflower spiral, so any number of islands spreads evenly without touching. */
function slot(i: number): Vector3 {
  const a = i * 2.39996;
  const d = i === 0 ? 0 : 7.2 * Math.sqrt(i + 0.4);
  return new Vector3(Math.cos(a) * d, Math.sin(i * 1.7) * 0.5, Math.sin(a) * d);
}

/** Seen from above on a tall screen the islands stand in two rows, so each is as large as the width allows. */
function tallSlot(i: number, count: number): Vector3 {
  if (count < 4) return new Vector3(Math.sin(i * 2.1) * 1.4, 0, i * 9);
  const row = Math.floor(i / 2);
  const gap = Math.min(12, Math.max(8.4, 34 / Math.ceil(count / 2)));
  const alone = i === count - 1 && count % 2 === 1;
  return new Vector3(alone ? 0 : i % 2 ? 4.1 : -4.1, Math.sin(i * 1.7) * 0.4, row * gap + (i % 2 && !alone ? 2.2 : 0));
}

class World {
  readonly canvas: HTMLCanvasElement;
  private readonly gl: WebGLRenderer;
  private readonly scene = new Scene();
  private readonly camera = new PerspectiveCamera(FOV, 1, 0.5, 120);
  private readonly key = new DirectionalLight("#fff1dc", 2.6);
  private readonly fill = new HemisphereLight("#ffffff", "#b08968", 0.7);
  private readonly flat = new AmbientLight("#ffffff", 0.15);
  /** Colour from behind, so every outline stands clear of the sky. */
  private readonly rim = new DirectionalLight("#ffffff", 1);
  private readonly orbBall = new Lamp();
  private readonly stars = stars();
  private readonly motes = motes();
  private readonly paper = new Confetti();
  private readonly screenMap = screenPattern();
  private readonly clouds = new Group();
  private readonly cloudGeo: BufferGeometry;
  private readonly lamps = new Group();
  private readonly ground = breeze(new MeshStandardMaterial({ vertexColors: true, roughness: 0.78 }));
  private readonly cloudMat = new MeshStandardMaterial({ color: "#ffffff", roughness: 1 });
  private readonly postMat = new MeshStandardMaterial({ color: "#5b4a48", roughness: 0.5, metalness: 0.2 });
  private env: Texture | null = null;
  private readonly air = new Fog("#ffffff", 14, 44);

  private bots: WorldBot[] = [];
  private readonly places = new Map<string, Place>();
  private readonly states = new Map<string, BotMoodState>();
  private focusId: string | null = null;
  /** The bot to fly to as soon as its island is built. */
  private awaited: string | null = null;
  private mode: WorldMode = "room";
  private theme: "light" | "dark" = "light";
  private marks: DayMark[] = [];
  private onMark: ((mark: DayMark) => void) | null = null;
  private onPick: ((id: string) => void) | null = null;
  private onMenu: ((id: string, x: number, y: number) => void) | null = null;
  private onLabels: ((labels: Label[]) => void) | null = null;
  private onHead: ((x: number, y: number) => void) | null = null;

  private host: HTMLElement | null = null;
  private readonly hosts: HTMLElement[] = [];
  private width = 0;
  private height = 0;
  private fullW = 0;
  private fullH = 0;
  private bleedX = 0;
  private bleedY = 0;
  private ratio = 1;
  /** False until every shader is compiled, which happens off the page's own thread. */
  private warm = false;
  private warming = false;

  private readonly eye = new Vector3(0, 3, 12);
  private readonly aim = new Vector3(0, 1, 0);
  private readonly fromEye = new Vector3();
  private readonly fromAim = new Vector3();
  /** How fast both were moving in the last frame, so a flight that changes its mind bends instead of stopping. */
  private readonly eyeSpeed = new Vector3();
  private readonly aimSpeed = new Vector3();
  private flight = 1;
  private flightS = 1.2;
  private arc = 0;
  private orbit = 0;
  private orbitSpeed = 0;
  private drag: { x: number; moved: number; id: number } | null = null;
  private lookX = 0;
  private lookY = 0;
  private wantX = 0;
  private wantY = 0;
  private near3d = false;
  private level = 0;
  private heard = 0;
  private flying = false;
  /** Where the light, the shadow and the motes are centred. It travels with the camera. */
  private readonly spot = new Vector3();
  private readonly fromSpot = new Vector3();
  private wide = 0;
  private readonly keep = new Set<string>();
  private lampsDue = false;
  private lampsHome: string | null = null;
  private scrolledAt = -Infinity;
  private bank = 0;
  private mood: BotMoodState | null = null;

  private still = false;
  private away = false;
  private time = 0;
  private last = 0;
  private raf = 0;
  private timer = 0;
  private lastInput = performance.now();
  private slow = 0;
  private counted = 0;
  private sampleCount = 0;
  private fastStreak = 0;
  private building = 0;
  private buildingIdle = false;
  private buildingBotKey: string | null = null;
  private cachedHour = 12;
  private cachedHourAt = -Infinity;
  private shadowAtMs = -Infinity;
  private shadowDirty = true;
  private readonly tmpWasEye = new Vector3();
  private readonly tmpWasAim = new Vector3();
  private readonly tmpEye = new Vector3();
  private readonly tmpAim = new Vector3();
  private readonly tmpBack = new Vector3();
  private readonly tmpSide = new Vector3();
  private readonly tmpSwerve = new Vector3();
  private readonly tmpLabel = new Vector3();
  private readonly tmpGround = new Vector3();
  private readonly tmpPx = new Uint8Array(4);
  private readonly labelScratch: Label[] = [];
  private disposed = false;
  private readonly tmpRay2 = new Vector2();
  private readonly tmpRay3 = new Vector3();
  private readonly ray = new Raycaster();
  private readonly size = new ResizeObserver(() => {
    if (!this.measure()) return;
    this.paint(0);
    this.wake();
  });

  /** Thins the picture out to nothing under the list of bots, so names stay easy to read. */
  private readonly veil = new Mesh(new PlaneGeometry(2, 2), new ShaderMaterial({
    uniforms: { from: { value: 0 }, to: { value: 0 } },
    vertexShader: "varying float x; uniform float to; void main() { float u = (position.x * 0.5 + 0.5) * to; x = u; gl_Position = vec4(u * 2.0 - 1.0, position.y, 0.0, 1.0); }",
    fragmentShader: "varying float x; uniform float from; uniform float to; void main() { gl_FragColor = vec4(0.0, 0.0, 0.0, smoothstep(from, to, x)); }",
    transparent: true, depthTest: false, depthWrite: false,
    blending: CustomBlending, blendSrc: ZeroFactor, blendDst: SrcAlphaFactor, blendSrcAlpha: ZeroFactor, blendDstAlpha: SrcAlphaFactor,
  }));

  /** Some graphics drivers now and then lose whatever is drawn first in a frame. This is there to be lost: one triangle nobody can see. */
  private readonly decoy = new Mesh(new PlaneGeometry(2, 2), new ShaderMaterial({
    vertexShader: "void main() { gl_Position = vec4(position.xy * 0.001 - 1.0, 0.9999, 1.0); }",
    fragmentShader: "void main() { gl_FragColor = vec4(0.0); }",
    colorWrite: false, depthWrite: false, depthTest: false,
  }));

  constructor() {
    setWorldBusy(true);
    const boot = takeBootWebGL();
    this.canvas = boot?.canvas ?? document.createElement("canvas");
    this.gl = new WebGLRenderer({
      canvas: this.canvas,
      context: boot?.context,
      alpha: true,
      antialias: true,
      stencil: false,
      powerPreference: "high-performance",
    });
    markWorldLive();
    // Asking for errors makes the page wait for every shader once more.
    this.gl.debug.checkShaderErrors = import.meta.env.DEV;
    this.gl.outputColorSpace = SRGBColorSpace;
    this.gl.toneMapping = NeutralToneMapping;
    this.gl.toneMappingExposure = 1.12;
    this.gl.shadowMap.enabled = true;
    this.gl.shadowMap.type = PCFShadowMap;
    this.gl.shadowMap.autoUpdate = false;
    this.gl.shadowMap.needsUpdate = true;
    this.canvas.className = "tm-world-canvas";
    this.canvas.setAttribute("aria-hidden", "true");

    this.env = roomLight(this.gl);
    this.scene.environment = this.env;
    this.scene.fog = this.air;
    registerSharedStage({ gl: this.gl, env: this.env });

    this.key.castShadow = true;
    const shadow = LIGHT ? 1024 : 2048;
    this.key.shadow.mapSize.set(shadow, shadow);
    this.key.shadow.radius = LIGHT ? 3.5 : 7;
    this.key.shadow.bias = -0.0004;
    this.key.shadow.normalBias = 0.03;
    const cam = this.key.shadow.camera;
    cam.left = -3.4; cam.right = 3.4; cam.top = 3.4; cam.bottom = -3.4; cam.near = 1; cam.far = 24;
    this.orbBall.mesh.frustumCulled = false;
    this.scene.add(this.key, this.key.target, this.fill, this.flat, this.rim, this.rim.target, this.orbBall.mesh, this.stars, this.motes, this.paper.mesh, this.clouds, this.lamps, this.veil);
    this.scene.add(this.decoy);
    this.decoy.frustumCulled = false;
    this.decoy.renderOrder = -100;
    this.veil.renderOrder = 100;
    this.veil.frustumCulled = false;
    this.veil.visible = false;
    const puffs = [[0, 0, 0.62], [0.68, -0.08, 0.45], [-0.66, -0.1, 0.42], [0.24, 0.24, 0.46], [-0.26, 0.2, 0.36], [1.12, -0.16, 0.26], [-1.06, -0.17, 0.24]] as const;
    const cloudParts = puffs.map(([x, y, s]) => puffGeo.clone().scale(s, s * 0.8, s * 0.7).translate(x, y, x * 0.12));
    this.cloudGeo = mergeGeometries(cloudParts)!;
    for (const g of cloudParts) g.dispose();
    for (let i = 0; i < 7; i++) {
      const cloud = new Mesh(this.cloudGeo, this.cloudMat);
      cloud.userData = { a: i * 0.93 + 0.4, d: 7.5 + (i % 3) * 2.4, y: -1.9 + ((i * 1.37) % 4.6), s: 0.55 + (i % 3) * 0.22 };
      this.clouds.add(cloud);
    }

    this.canvas.addEventListener("webglcontextlost", this.onContextLost);
    this.canvas.addEventListener("webglcontextrestored", this.onContextRestored);
    this.canvas.addEventListener("pointerdown", this.down);
    this.canvas.addEventListener("contextmenu", this.onContextMenu);
    // Turning the island is not choosing text and not carrying a picture away.
    for (const kind of ["mousedown", "dragstart", "selectstart"]) this.canvas.addEventListener(kind, this.preventDefault);
    this.canvas.addEventListener("pointermove", this.hover);
    window.addEventListener("pointermove", this.look, { passive: true });
    window.addEventListener("keydown", this.input, { passive: true });
    window.addEventListener("wheel", this.wheel, { passive: true, capture: true });
    window.addEventListener("touchmove", this.hand, { passive: true, capture: true });
    window.addEventListener("pointerdown", this.onPointerDownGlobal, { passive: true, capture: true });
    for (const kind of ["pointerup", "pointercancel"]) window.addEventListener(kind, this.onPointerUpGlobal, { passive: true, capture: true });
    window.addEventListener("scroll", this.scrolled, { passive: true, capture: true });
    window.addEventListener("focus", this.wakeNow);
    document.addEventListener("visibilitychange", this.wakeNow);
    // The phone app says so itself when it goes to the background: its page is never "hidden".
    window.addEventListener("pagehide", this.onPageHide);
    window.addEventListener("pageshow", this.onPageShow);
  }

  private readonly onContextLost = (e: Event) => e.preventDefault();
  private readonly onContextRestored = () => this.wake();
  private readonly onContextMenu = (e: MouseEvent) => {
    e.preventDefault();
    const id = this.hit(e)?.id;
    if (id) this.onMenu?.(id, e.clientX, e.clientY);
  };
  private readonly preventDefault = (e: Event) => e.preventDefault();
  private readonly onPointerDownGlobal = () => {
    if (!this.host || this.away || document.hidden) return;
    this.held = true;
  };
  private readonly onPointerUpGlobal = () => {
    this.held = false;
    if (!this.host || this.away || document.hidden) return;
    this.hand();
  };
  private readonly onPageHide = () => { this.away = true; this.rest(); };
  private readonly onPageShow = () => { this.away = false; this.wakeNow(); };

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.rest();
    this.size.disconnect();
    this.canvas.removeEventListener("webglcontextlost", this.onContextLost);
    this.canvas.removeEventListener("webglcontextrestored", this.onContextRestored);
    this.canvas.removeEventListener("pointerdown", this.down);
    this.canvas.removeEventListener("contextmenu", this.onContextMenu);
    for (const kind of ["mousedown", "dragstart", "selectstart"]) this.canvas.removeEventListener(kind, this.preventDefault);
    this.canvas.removeEventListener("pointermove", this.hover);
    window.removeEventListener("pointermove", this.look);
    window.removeEventListener("keydown", this.input);
    window.removeEventListener("wheel", this.wheel, true);
    window.removeEventListener("touchmove", this.hand, true);
    window.removeEventListener("pointerdown", this.onPointerDownGlobal, true);
    for (const kind of ["pointerup", "pointercancel"]) window.removeEventListener(kind, this.onPointerUpGlobal, true);
    window.removeEventListener("scroll", this.scrolled, true);
    window.removeEventListener("focus", this.wakeNow);
    document.removeEventListener("visibilitychange", this.wakeNow);
    window.removeEventListener("pagehide", this.onPageHide);
    window.removeEventListener("pageshow", this.onPageShow);

    for (const id of Array.from(this.places.keys())) this.raze(id);
    for (const entry of this.ready.values()) {
      entry.built.land.dispose();
      entry.built.drift.dispose();
    }
    this.ready.clear();
    this.lamps.clear();
    for (const m of this.glasses.values()) m.dispose();
    this.glasses.clear();
    for (const pool of this.pools.values()) pool.material.dispose();
    this.pools.clear();
    this.cloudGeo.dispose();
    this.ground.dispose();
    this.cloudMat.dispose();
    this.postMat.dispose();
    this.screenMap.dispose();
    this.orbBall.mesh.material.dispose();
    this.stars.geometry.dispose();
    this.stars.material.dispose();
    this.motes.geometry.dispose();
    this.motes.material.dispose();
    this.paper.mesh.geometry.dispose();
    (this.paper.mesh.material as MeshStandardMaterial).dispose();
    this.veil.geometry.dispose();
    this.veil.material.dispose();
    this.decoy.geometry.dispose();
    this.decoy.material.dispose();
    this.env?.dispose();
    this.env = null;
    this.scene.environment = null;
    this.hosts.length = 0;
    this.host = null;
    this.canvas.remove();
    registerSharedStage(null);
    setWorldBusy(false);
    this.gl.dispose();
    this.gl.forceContextLoss();
    if (world === this) {
      world = null;
      registerWorldDisposer(null);
    }
  }

  // What the page tells the world.

  attach(host: HTMLElement) {
    this.hosts.push(host);
    this.moveTo(host);
  }

  detach(host: HTMLElement) {
    const i = this.hosts.indexOf(host);
    if (i >= 0) this.hosts.splice(i, 1);
    if (this.host !== host) return;
    this.size.unobserve(host);
    this.host = null;
    const next = this.hosts[this.hosts.length - 1];
    if (next) this.moveTo(next);
    else {
      this.canvas.remove();
      this.rest();
    }
  }

  private moveTo(host: HTMLElement) {
    // Keep Studio quiet across the route/Talk attach frames.
    holdWorldBusy(250);
    if (this.host) this.size.unobserve(this.host);
    this.host = host;
    host.prepend(this.canvas);
    this.size.observe(host);
    this.measure();
    this.jump();
    this.wake();
  }

  setStill(still: boolean) {
    if (still === this.still) return;
    this.still = still;
    if (still) this.jump();
    this.wake();
  }

  setTheme(theme: "light" | "dark") {
    if (theme === this.theme) return;
    this.theme = theme;
    this.dress();
    this.wake();
  }

  setBots(bots: WorldBot[]) {
    if (
      bots.length === this.bots.length &&
      bots.every((b, i) => {
        const o = this.bots[i]!;
        return o.id === b.id && o.shape === b.shape && o.body === b.body && o.accent === b.accent;
      })
    ) {
      return;
    }
    for (const b of bots) {
      const was = this.bots.find((o) => o.id === b.id);
      if (was?.shape !== b.shape || was.accent !== b.accent) {
        const stale = this.ready.get(b.id);
        if (stale) {
          stale.built.land.dispose();
          stale.built.drift.dispose();
          this.ready.delete(b.id);
        }
      }
    }
    const nextIds = new Set(bots.map((b) => b.id));
    for (const [id, entry] of this.ready) {
      if (!nextIds.has(id)) {
        entry.built.land.dispose();
        entry.built.drift.dispose();
        this.ready.delete(id);
      }
    }
    this.bots = bots;
    for (const [id, place] of this.places) {
      const now = bots.find((b) => b.id === id);
      if (!now) {
        this.raze(id);
      } else if (now.shape !== place.bot.shape || now.body !== place.bot.body || now.accent !== place.bot.accent) {
        if (id === this.focusId && buildsAside() && !this.ready.has(id)) {
          // Keep the current focused island visible while the worker builds the updated mesh off-thread.
          this.awaited = id;
        } else {
          this.raze(id);
        }
      }
    }
    if (this.focusId && !this.places.has(this.focusId)) {
      if (buildsAside() && !this.ready.has(this.focusId) && this.bots.some((b) => b.id === this.focusId)) {
        this.awaited = this.focusId;
      } else {
        this.ensure(this.focusId);
        this.jump();
      }
    }
    this.fitKey = "";
    this.shadowDirty = true;
    this.arrange();
    this.dress();
    this.buildMore();
    this.wake();
  }

  /** While talking, the voice decides how the bot in front stands. */
  setMood(mood: BotMoodState | null) {
    this.mood = mood;
    const place = this.focusId ? this.places.get(this.focusId) : null;
    if (place) this.applyState(place, this.states.get(place.bot.id) ?? "rest");
    this.wake();
  }

  setState(id: string, state: BotMoodState) {
    this.states.set(id, state);
    const place = this.places.get(id);
    if (place) this.applyState(place, state);
    this.wake();
  }

  focus(id: string) {
    this.awaited = null;
    if (id === this.focusId) return;
    // Building it here would stop the page for a fifth of a second. The camera leaves when it is done.
    if (!this.places.has(id) && !this.ready.has(id) && buildsAside() && this.bots.some((b) => b.id === id)) {
      this.awaited = id;
      this.buildMore();
      return;
    }
    const had = this.focusId !== null && this.places.has(this.focusId);
    const order = (of: string | null) => this.bots.findIndex((b) => b.id === of);
    const side = order(id) < order(this.focusId) ? -1 : 1;
    const from = this.home().clone();
    this.focusId = id;
    this.ensure(id);
    const place = this.places.get(id);
    if (place) {
      // One that was in sight stays where it was. One that was not waits just past the edge, on its side of the list.
      if (had && place.show === 0) place.at.set(from.x + side * 12, 0, from.z - 6);
      place.hop = false;
      place.move = 1;
    }
    this.arrange();
    this.orbitSpeed = 0;
    if (had && !this.still) this.fly();
    else this.jump();
    this.dress();
    if (!this.still) this.places.get(id)?.character.hop(this.time + (had && !this.still ? this.flightS * 0.55 : 0.05), 0.42);
    this.buildMore();
    this.wake();
  }

  setMode(mode: WorldMode) {
    if (mode === this.mode) return;
    this.mode = mode;
    if (mode === "overview") for (const b of this.bots) if (this.ready.has(b.id) || !buildsAside()) this.ensure(b.id);
    this.orbit = 0;
    this.orbitSpeed = 0;
    this.arrange();
    if (this.still) this.jump();
    else this.fly();
    this.buildMore();
    this.wake();
  }

  setMarks(marks: DayMark[], onMark: (mark: DayMark) => void) {
    this.onMark = onMark;
    if (
      this.lampsHome === this.focusId &&
      !this.lampsDue &&
      marks.length === this.marks.length &&
      marks.every((m, i) => {
        const o = this.marks[i]!;
        return o.id === m.id && o.atMs === m.atMs && o.status === m.status;
      })
    ) {
      this.marks = marks;
      return;
    }
    this.marks = marks;
    this.hangLamps();
    this.wake();
  }

  setPick(fn: ((id: string) => void) | null, menu: ((id: string, x: number, y: number) => void) | null = null) {
    this.onPick = fn;
    this.onMenu = menu;
  }
  setHead(cb: ((x: number, y: number) => void) | null) {
    this.onHead = cb;
    this.wake();
  }

  setLabels(fn: ((labels: Label[]) => void) | null) { this.onLabels = fn; this.wake(); }

  /** Loudness of the voice, from 0 to 1. */
  setLevel(level: number) {
    this.level = level;
    if (level > 0.01) this.wake();
  }

  // Building.

  private isBusyNow(): boolean {
    return !this.warm || this.flight < 1 || this.drag !== null || performance.now() - this.scrolledAt < 400;
  }

  private syncBusy() {
    setWorldBusy(Boolean(this.host && !this.away && !document.hidden) && this.isBusyNow());
  }

  private nextUnbuilt(): WorldBot | undefined {
    // The one someone waits for, then the neighbours in sight, then the top of the list. Seen from above, all of them.
    if (this.awaited) return this.bots.find((b) => b.id === this.awaited);
    for (const id of this.near) {
      if (!this.places.has(id)) return this.bots.find((b) => b.id === id);
    }
    const top = this.mode === "overview" ? this.bots.length : Math.min(this.bots.length, 5);
    for (let i = 0; i < top; i++) {
      const b = this.bots[i]!;
      if (!this.places.has(b.id)) return b;
    }
    return undefined;
  }

  private buildMore() {
    if (this.building || this.buildingBotKey || !this.nextUnbuilt()) return;
    const next = this.nextUnbuilt();
    if (!next) return;
    const step = this.ready.get(next.id);
    if (!step) {
      // Build heavy island (~50k tris) and character Poisson (~46k tris) geometry off the main thread.
      const key = `${next.id}|${next.shape}|${next.accent}`;
      this.buildingBotKey = key;
      void Promise.all([
        buildIslandAsync(next.shape, next.accent, next.id),
        prepareBlueprintAsync(next.shape),
      ]).then(([built]) => {
        if (this.buildingBotKey === key) this.buildingBotKey = null;
        if (this.disposed) {
          built.land.dispose();
          built.drift.dispose();
          return;
        }
        const cur = this.bots.find((b) => b.id === next.id);
        if (cur && cur.shape === next.shape && cur.accent === next.accent && (!this.places.has(next.id) || this.awaited === next.id)) {
          const prev = this.ready.get(next.id);
          if (prev) {
            prev.built.land.dispose();
            prev.built.drift.dispose();
          }
          this.ready.set(next.id, { built, solid: true });
        } else {
          built.land.dispose();
          built.drift.dispose();
        }
        if (this.awaited === next.id && this.ready.has(next.id)) {
          if (this.places.has(next.id)) {
            this.awaited = null;
            this.raze(next.id);
            this.ensure(next.id);
            this.shadowDirty = true;
            this.dress();
            this.wake();
            this.buildMore();
          } else {
            this.focus(next.id);
          }
        } else this.buildMore();
      });
      return;
    }
    // Mount one already-built island on a quiet frame (< 0.5 ms main-thread work).
    const mount = () => {
      this.building = 0;
      this.buildingIdle = false;
      const target = this.nextUnbuilt();
      if (!target) return;
      if ((this.flight >= 1 || this.mode === "overview") && !this.drag && performance.now() - this.scrolledAt > 300 && this.host && !this.away && !document.hidden) {
        if (this.ready.has(target.id)) {
          this.ensure(target.id);
          this.wake();
        }
      }
      this.buildMore();
    };
    this.buildingIdle = false;
    this.building = window.setTimeout(mount, 50);
  }

  private readonly ready = new Map<string, { built: Built; solid: boolean }>();

  private ensure(id: string) {
    if (this.places.has(id)) return;
    const i = this.bots.findIndex((b) => b.id === id);
    const bot = this.bots[i];
    if (!bot) return;
    const at = this.seat(i).add(this.origin);
    const group = new Group();
    group.position.copy(at);
    const built = this.ready.get(id)?.built ?? buildIsland(bot.shape, bot.accent, bot.id);
    this.ready.delete(id);
    const land = new Mesh(built.land, this.ground);
    const drift = new Mesh(built.drift, this.ground);
    // The same shadow setting as the land: two settings on one material make it change program on every draw.
    drift.receiveShadow = true;
    land.castShadow = true;
    land.receiveShadow = true;
    const character = new Character(bot.shape, bot.body);
    const stand = new Group();
    stand.position.copy(STAND);
    const shade = contact();
    stand.add(character.root, shade);
    const screen = new MeshStandardMaterial({ color: "#2b2836", emissive: new Color(bot.accent).lerp(new Color("#ffffff"), 0.4), emissiveMap: this.screenMap, emissiveIntensity: 0, roughness: 0.14 });
    const glass = new Mesh(screenGeo, screen);
    glass.position.set(0.02, 1.03, -0.05);
    const desk = new Group();
    desk.position.set(DESK.x, 0, DESK.z);
    desk.rotation.y = DESK.yaw;
    desk.add(glass);
    const alarm = new Group();
    const alarmMat = new MeshStandardMaterial({ color: bot.accent, roughness: 0.35, emissive: bot.accent, emissiveIntensity: 0.35 });
    const alarmGeo = new CapsuleGeometry(0.085, 0.24, 6, 14);
    const stick = new Mesh(alarmGeo, alarmMat);
    stick.position.y = 0.3;
    const dot = new Mesh(puffGeo, alarmMat);
    dot.scale.setScalar(0.1);
    alarm.add(stick, dot);
    alarm.position.set(-0.35, 2.4, 0.1);
    alarm.visible = false;
    group.add(land, drift, stand, desk, alarm);
    const castMeshes: Mesh[] = [];
    group.traverse((o) => {
      if (o instanceof Mesh && o.castShadow) castMeshes.push(o);
    });
    const casting = id === this.focusId;
    if (!casting) for (const m of castMeshes) m.castShadow = false;
    this.scene.add(group);
    const place: Place = { bot, at, from: at.clone(), goal: at.clone(), move: 1, hop: false, beat: i * 1.9, group, character, built, drift, castMeshes, casting, shade, glow: 0, screen, alarm, alarmGeo, alarmMat, state: "rest", grow: id === this.focusId || this.still ? 1 : 0, show: id === this.focusId || this.still ? 1 : 0 };
    this.places.set(id, place);
    this.shadowDirty = true;
    this.arrange();
    this.applyState(place, this.states.get(id) ?? "rest");
  }

  private applyState(place: Place, told: BotMoodState) {
    const state = place.bot.id === this.focusId && this.mood ? this.mood : told;
    if (place.state !== state) this.shadowDirty = true;
    place.state = state;
    place.character.setState(state, this.still ? -10 : this.time);
    place.alarm.visible = state === "waiting";
  }

  /** A finished job is thrown a little paper. Only the caller knows that it went well. */
  celebrate(id: string) {
    const place = this.places.get(id);
    if (this.still || !place || id !== this.focusId || this.mode === "overview") return;
    place.character.spin(this.time);
    this.paper.throw(place.at.clone().add(STAND).add(new Vector3(0, 1.5, 0.3)), place.bot.accent, this.time + 0.15);
    this.shadowDirty = true;
    this.wake();
  }

  private raze(id: string) {
    const place = this.places.get(id);
    if (!place) return;
    this.places.delete(id);
    this.scene.remove(place.group);
    place.character.dispose();
    place.screen.dispose();
    place.shade.material.dispose();
    place.alarmGeo.dispose();
    place.alarmMat.dispose();
    place.built.land.dispose();
    place.built.drift.dispose();
  }

  /** The day around the island's front edge, midnight on the left to midnight on the right. */
  private hangLamps() {
    // Halfway through a flight nobody looks at them, so that is when they change island.
    this.lampsDue = this.flight < 0.45 && this.lampsHome !== this.focusId;
    if (this.lampsDue) return;
    this.lampsHome = this.focusId;
    this.lamps.clear();
    const place = this.focusId ? this.places.get(this.focusId) : null;
    if (!place) return;
    const start = new Date();
    start.setHours(0, 0, 0, 0);
    for (const mark of this.marks) {
      const day = Math.min(1, Math.max(0, (mark.atMs - start.getTime()) / 86_400_000));
      const lit = mark.status !== "scheduled" && mark.status !== "stopped";
      const color = mark.status === "failed" ? "#e2473f" : lit ? place.bot.accent : "#fff8ec";
      const glass = new Mesh(lampGeo, this.glassFor(color, lit ? (this.theme === "dark" ? 1.3 : 0.6) : 0.05));
      const post = new Mesh(postGeo, this.postMat);
      post.castShadow = true;
      const lamp = new Group();
      lamp.add(glass, post);
      if (lit && this.theme === "dark") {
        const pool = this.poolFor(color).clone();
        pool.scale.setScalar(0.34);
        lamp.add(pool);
      }
      lamp.userData = { mark };
      const [x, z] = place.built.edge(day);
      lamp.position.set(x, 0, z);
      this.lamps.add(lamp);
    }
    this.lamps.position.copy(place.at);
    this.shadowDirty = true;
  }

  /** A few colours for the life of the app. Throwing them away would mean building the same shader again in the middle of a flight. */
  private readonly glasses = new Map<string, MeshStandardMaterial>();
  private readonly pools = new Map<string, ReturnType<typeof contact>>();
  private glassFor(color: string, glow: number) {
    const key = `${color}|${glow}`;
    let m = this.glasses.get(key);
    if (!m) this.glasses.set(key, (m = new MeshStandardMaterial({ color, emissive: color, emissiveIntensity: glow, roughness: 0.2 })));
    return m;
  }
  private poolFor(color: string) {
    let m = this.pools.get(color);
    if (!m) this.pools.set(color, (m = contact(color, 0.5)));
    return m;
  }

  /** Colours on their way to the next island's. The page behind fades over the same time. */
  private readonly tones: { now: Color; to: Color }[] = [];
  private tinting = 0;
  private tone(now: Color, to: Color | string) {
    let t = this.tones.find((x) => x.now === now);
    if (!t) {
      this.tones.push((t = { now, to: new Color() }));
      now.set(to);
    }
    t.to.set(to);
    if (this.still || !this.warm) now.copy(t.to);
    else if (!now.equals(t.to)) this.tinting = 1.4;
  }

  private dress() {
    const dark = this.theme === "dark";
    const accent = this.bots.find((b) => b.id === this.focusId)?.accent ?? "#e65a24";
    const sky = skyFor(accent, this.theme);
    this.tone(this.air.color, sky.low);
    const hour = new Date().getHours() + new Date().getMinutes() / 60;
    const daytime = hour >= 6 && hour < 18;
    this.key.color.set(dark ? "#c9d4ff" : daytime ? "#fff0d6" : "#ffe2c4");
    this.key.intensity = dark ? 2.1 : 2.4;
    this.tone(this.fill.color, dark ? sky.low : "#ffffff");
    this.tone(this.fill.groundColor, dark ? "#1a1420" : "#c9a184");
    this.fill.intensity = dark ? 1.1 : 0.85;
    this.flat.intensity = dark ? 0.1 : 0.2;
    this.scene.environmentIntensity = dark ? 0.42 : 0.45;
    this.gl.toneMappingExposure = dark ? 1 : 0.98;
    this.tone(this.rim.color, new Color(accent).lerp(new Color(dark ? "#a9b8ff" : "#ffffff"), 0.45));
    this.rim.intensity = dark ? 2.4 : 1.5;
    this.tone(this.cloudMat.color, dark ? new Color(sky.low).lerp(new Color("#ffffff"), 0.12) : "#ffffff");
    this.tone(this.cloudMat.emissive, dark ? "#000000" : sky.low);
    this.cloudMat.emissiveIntensity = 0.25;
    this.orbBall.dress(daytime ? (dark ? "#ffcf8a" : "#fff3cf") : dark ? "#f4efe2" : "#fffdf6", dark ? 0.32 : 0.6, !daytime);
    this.stars.visible = dark;
    const tiny = this.motes.material.uniforms;
    (tiny.tint!.value as Color).set(dark ? "#ffe08a" : "#ffffff");
    tiny.much!.value = dark ? 1 : 0.8;
    this.hangLamps();
  }

  // The camera.

  private pose(eye: Vector3, aim: Vector3) {
    const aspect = this.width / Math.max(1, this.height);
    const t = Math.tan((FOV * Math.PI) / 360);
    if (this.mode === "overview") {
      this.fit(t, aspect);
      const { mid, dist } = this.whole;
      aim.copy(mid);
      eye.set(mid.x + Math.sin(this.orbit) * dist * 0.76, mid.y + dist * 0.65, mid.z + Math.cos(this.orbit) * dist * 0.76);
      return;
    }
    const place = this.focusId ? this.places.get(this.focusId) : null;
    const at = place?.at ?? slot(0);
    const talk = this.mode === "talk";
    const wide = talk ? 3.6 : 6.1;
    const tall = talk ? 5.5 : 5.4;
    const dist = Math.max(wide / (2 * t * aspect), tall / (2 * t), 6);
    const lift = talk ? 0.13 : 0.3;
    aim.set(at.x + (talk ? -0.35 : 0), at.y + (talk ? 0.52 : 0.45), at.z);
    eye.set(aim.x + Math.sin(this.orbit) * dist * Math.cos(lift), aim.y + dist * Math.sin(lift), aim.z + Math.cos(this.orbit) * dist * Math.cos(lift));
  }

  private readonly near = new Set<string>();
  private fitKey = "";
  private readonly whole = { mid: new Vector3(), dist: 20 };

  /** Finds the closest view that holds every island. Runs when the bots or the pane change, not per frame. */
  private fit(t: number, aspect: number) {
    const key = `${this.bots.length}|${aspect.toFixed(3)}`;
    if (key === this.fitKey) return;
    this.fitKey = key;
    const all = this.bots.map((_, i) => this.seat(i).add(this.origin));
    const { mid } = this.whole;
    mid.set(0, 0, 0);
    for (const p of all) mid.addScaledVector(p, 1 / Math.max(1, all.length));
    let dist = 14;
    for (let round = 0; round < 60; round++) {
      let [x0, x1, y0, y1] = [0, 0, 0, 0];
      let inside = true;
      for (const p of all) {
        const [x, y, z] = [p.x - mid.x, p.y - mid.y, p.z - mid.z];
        const deep = dist - (z * 0.76 + y * 0.65);
        if (deep < 4) { inside = false; continue; }
        const u = x / (deep * t * aspect);
        const v = (y * 0.76 - z * 0.65) / (deep * t);
        const [mx, my] = [3 / (deep * t * aspect), 2.6 / (deep * t)];
        x0 = Math.min(x0, u - mx); x1 = Math.max(x1, u + mx);
        y0 = Math.min(y0, v - my * 1.25); y1 = Math.max(y1, v + my);
      }
      if (inside && x1 - x0 < 1.94 && y1 - y0 < 1.96) {
        // Then centre what is seen, as near islands take more room than far ones.
        const [cx, cy] = [(x0 + x1) / 2, (y0 + y1) / 2];
        mid.x += cx * dist * t * aspect;
        mid.y += cy * dist * t * 0.76;
        mid.z -= cy * dist * t * 0.65;
        break;
      }
      dist *= 1.045;
    }
    this.whole.dist = dist;
  }

  /** What is added to the spiral, so the bot in front stays where it is when all of them come into view. */
  private readonly origin = new Vector3();

  /** Gives every island its place around the bot in front. Runs when the bot, the view or the list changes, not per frame. */
  private arrange() {
    this.near.clear();
    const front = this.focusId ? this.places.get(this.focusId) : null;
    if (!front) return;
    const i = this.bots.findIndex((b) => b.id === this.focusId);
    if (this.mode === "overview") {
      this.origin.subVectors(front.at, this.seat(Math.max(0, i)));
      this.fitKey = "";
      this.fitKey = "";
      this.bots.forEach((b, k) => b.id !== this.focusId && this.send(b.id, this.seat(k).add(this.origin), true));
      return;
    }
    // Those next to it in the list, the earlier ones on the left.
    const free = [...SEATS];
    // A wide pane has room to set them further apart.
    const apart = Math.min(1.9, Math.max(1, (Math.tan((FOV * Math.PI) / 360) * (this.width / Math.max(1, this.height))) / 0.24));
    this.bots
      .map((b, k) => ({ id: b.id, by: k - i }))
      .filter((b) => b.by !== 0)
      .sort((a, b) => Math.abs(a.by) - Math.abs(b.by) || a.by - b.by)
      .slice(0, SEATS.length)
      .forEach((b) => {
        // The far one is the last to go.
        const at = Math.max(0, free.findIndex((seat) => seat !== SEATS[2] && Math.sign(seat.x) === Math.sign(b.by)));
        const [seat] = free.splice(at, 1);
        this.near.add(b.id);
        this.send(b.id, new Vector3(front.at.x + seat!.x * apart, seat!.y, front.at.z + seat!.z), false);
      });
  }

  /** Floats an island to its place. One that would have to pass the camera goes out of sight first. */
  private send(id: string, goal: Vector3, always: boolean) {
    const place = this.places.get(id);
    if (!place || (place.goal.distanceToSquared(goal) < 1e-4 && (place.hop || place.move < 1 || place.at.distanceToSquared(goal) < 1e-4))) return;
    place.goal.copy(goal);
    place.hop = false;
    if (this.still || place.show === 0) {
      place.at.copy(goal);
      place.move = 1;
    } else if (always || place.at.z < this.home().z - 3) {
      place.from.copy(place.at);
      place.move = 0;
    } else place.hop = true;
  }

  private seat(i: number): Vector3 {
    return this.mode === "overview" && this.width < this.height * 0.8 ? tallSlot(i, this.bots.length) : slot(i);
  }

  private home() {
    return (this.focusId ? this.places.get(this.focusId)?.at : null) ?? slot(0);
  }

  private jump() {
    this.flight = 1;
    this.eyeSpeed.set(0, 0, 0);
    this.aimSpeed.set(0, 0, 0);
    this.spot.copy(this.home());
    this.wide = this.mode === "overview" ? 1 : 0;
    this.shadowDirty = true;
    if (this.lampsDue) this.hangLamps();
    this.pose(this.eye, this.aim);
  }

  private fly() {
    this.fromEye.copy(this.eye);
    this.fromAim.copy(this.aim);
    this.fromSpot.copy(this.spot);
    this.eyeSpeed.copy(this.nowEye);
    this.aimSpeed.copy(this.nowAim);
    this.keep.clear();
    for (const [id, place] of this.places) if (place.show > 0) this.keep.add(id);
    this.pose(this.tmpEye, this.tmpAim);
    const far = this.tmpEye.distanceTo(this.fromEye);
    this.flightS = Math.min(1.65, 1.02 + far * 0.03);
    this.arc = this.mode === "room" ? Math.min(2.6, far * 0.13) : 0;
    this.flight = 0;
    this.syncBusy();
  }

  private measure(): boolean {
    if (!this.host) return false;
    const w = Math.round(this.host.clientWidth);
    const h = Math.round(this.host.clientHeight);
    const cw = Math.round(this.canvas.clientWidth);
    const ch = Math.round(this.canvas.clientHeight);
    if (!w || !h || !cw || !ch) {
      if (this.width !== 0 || this.height !== 0) {
        this.width = 0;
        this.height = 0;
        this.fullW = 0;
        this.fullH = 0;
        this.rest();
      }
      return false;
    }
    if (w === this.width && h === this.height && cw === this.fullW && ch === this.fullH) return false;
    const jumped = this.width > 0 && this.flight >= 1;
    this.width = w;
    this.height = h;
    // Never more than about 3.7 million pixels, whatever the screen.
    this.ratio = Math.min(this.slow > 0 ? 1 : 2, window.devicePixelRatio || 1, Math.sqrt(3_700_000 / (cw * ch)));
    this.gl.setPixelRatio(this.ratio);
    this.gl.setSize(cw, ch, false);
    this.fullW = cw;
    this.fullH = ch;
    this.bleedX = -this.canvas.offsetLeft;
    this.bleedY = -this.canvas.offsetTop;
    this.camera.aspect = w / h;
    this.stars.material.uniforms.size!.value = Math.max(1, this.ratio);
    this.motes.material.uniforms.size!.value = (this.ratio * h) / 800;
    const veil = this.veil.material.uniforms;
    const showVeil = this.bleedX > 60;
    this.veil.visible = showVeil;
    veil.from!.value = showVeil ? (this.bleedX * 0.86) / cw : 0;
    veil.to!.value = showVeil ? Math.min(1, (this.bleedX + 90) / cw) : 0;
    this.fitKey = "";
    // The picture runs on behind the list and the sheet, while the island stays centred in its own pane.
    this.camera.setViewOffset(w, h, -this.bleedX, -this.bleedY, cw, ch);
    this.camera.updateProjectionMatrix();
    this.shadowDirty = true;
    this.arrange();
    if (jumped || this.flight >= 1) this.jump();
    return true;
  }

  // Input.

  private readonly input = () => {
    if (!this.host || this.away || document.hidden) return;
    const calm = performance.now() - this.lastInput > CALM_AFTER_MS;
    this.lastInput = performance.now();
    if (calm) this.wake();
  };
  /** When a hand was last on the wheel, the screen or a scrollbar. */
  private handAt = -Infinity;
  private held = false;
  private readonly hand = () => {
    if (!this.host || this.away || document.hidden) return;
    this.handAt = performance.now();
  };
  /** A conversation also scrolls by itself, to follow what the bot writes. The world goes on living then, a little calmer. */
  private readonly scrolled = () => {
    if (!this.host || this.away || document.hidden) return;
    if (this.held || performance.now() - this.handAt < 500) this.scrolling();
    else {
      this.followedAt = performance.now();
      // Keep background Studio portrait/reel readbacks from stalling live streaming text.
      holdWorldBusy(600);
    }
  };
  private followedAt = -Infinity;
  private readonly wheel = () => {
    if (!this.host || this.away || document.hidden) return;
    this.hand();
    this.scrolling();
  };
  /** Text under a moving hand comes first. Breathing waits for it. */
  private readonly scrolling = () => {
    if (!this.host || this.away || document.hidden) return;
    this.scrolledAt = performance.now();
    holdWorldBusy(400);
  };
  private readonly wakeNow = () => {
    if (!this.host || this.away || document.hidden) return;
    this.lastInput = performance.now();
    this.wake();
  };

  private readonly look = (e: PointerEvent) => {
    if (!this.host || this.away || document.hidden) return;
    this.input();
    this.wantX = (e.clientX / window.innerWidth) * 2 - 0.8;
    this.wantY = (e.clientY / window.innerHeight) * 2 - 1;
    this.near3d = e.target === this.canvas;
    if (!this.drag || e.pointerId !== this.drag.id) return;
    const dx = e.clientX - this.drag.x;
    this.drag.x = e.clientX;
    this.drag.moved += Math.abs(dx);
    this.orbit -= dx * 0.007;
    this.orbitSpeed = -dx * 0.007 * 60;
    this.wake();
  };

  /** Which island is at this point of the screen, for a page that reads the touches itself. */
  at(e: MouseEvent): string | null {
    return this.hit(e)?.id ?? null;
  }

  /** Turns the view with a finger. Null lets go, and it swings back. */
  sway(by: number | null) {
    this.orbitSpeed = 0;
    if (by === null) {
      if (!this.orbit) return;
      this.orbit = 0;
      if (this.still) this.jump();
      else this.fly();
    } else this.orbit = by;
    this.wake();
  }

  private readonly down = (e: PointerEvent) => {
    if (e.button !== 0) return;
    // A press here still ends typing and choosing elsewhere, as it does anywhere else.
    window.getSelection()?.removeAllRanges();
    (document.activeElement as HTMLElement | null)?.blur?.();
    this.drag = { x: e.clientX, moved: 0, id: e.pointerId };
    const up = (u: PointerEvent) => {
      if (u.pointerId !== e.pointerId) return;
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      const tap = this.drag && this.drag.moved < 5 && u.type === "pointerup";
      this.drag = null;
      if (tap) this.tap(u);
      this.wake();
    };
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  private hit(e: MouseEvent): { mark?: DayMark; id?: string; self?: boolean } | null {
    const box = this.canvas.getBoundingClientRect();
    this.tmpRay2.set(((e.clientX - box.left) / box.width) * 2 - 1, 1 - ((e.clientY - box.top) / box.height) * 2);
    this.ray.setFromCamera(this.tmpRay2, this.camera);
    if (this.mode === "room") {
      for (const lamp of this.lamps.children) {
        const p = lamp.getWorldPosition(this.tmpRay3);
        p.y += 0.28;
        if (this.ray.ray.distanceToPoint(p) < 0.17) return { mark: lamp.userData.mark as DayMark };
      }
    }
    let best: { id: string; d: number } | null = null;
    for (const [id, place] of this.places) {
      if (place.show < 0.5) continue;
      const p = this.tmpRay3.copy(place.at);
      p.y += this.mode === "overview" ? 0.2 : 1;
      const reach = this.mode === "overview" ? 2.4 : id === this.focusId ? 1.05 : 2;
      if (this.ray.ray.distanceToPoint(p) > reach) continue;
      const d = p.distanceTo(this.eye);
      if (!best || d < best.d) best = { id, d };
    }
    return best ? { id: best.id, self: best.id === this.focusId } : null;
  }

  private lastHover = 0;
  private readonly hover = (e: PointerEvent) => {
    if (this.drag || e.timeStamp - this.lastHover < 60) return;
    this.lastHover = e.timeStamp;
    this.canvas.style.cursor = this.hit(e) ? "pointer" : "grab";
  };

  private tap(e: PointerEvent) {
    const hit = this.hit(e);
    if (!hit) return;
    if (hit.mark) this.onMark?.(hit.mark);
    else if (this.mode === "overview" || !hit.self) this.onPick?.(hit.id!);
    else if (!this.still) this.places.get(hit.id!)?.character.spin(this.time);
  }

  // Frames.

  private rest() {
    if (this.raf) cancelAnimationFrame(this.raf);
    window.clearTimeout(this.timer);
    if (this.building) {
      if (this.buildingIdle && "cancelIdleCallback" in window) window.cancelIdleCallback(this.building);
      else window.clearTimeout(this.building);
      this.building = 0;
      this.buildingIdle = false;
    }
    this.raf = this.timer = 0;
    this.last = 0;
    this.clock.reset();
    setWorldBusy(false);
    // Keep Studio quiet across the route transition frame when detaching the stage.
    holdWorldBusy(350);
  }

  private warmUp() {
    if (this.disposed || this.warming || !this.places.size || !this.width) return;
    this.warming = true;
    this.hangLamps();
    void compileGently(this.gl, this.scene, this.camera).then(() => {
      if (this.disposed) return;
      this.warm = true;
      this.canvas.classList.add("is-warm");
      this.syncBusy();
      this.buildMore();
      this.wake();
    });
  }

  private wake() {
    if (this.disposed) return;
    if (!this.warm) return this.warmUp();
    if (this.raf || !this.host || this.away || document.hidden || !this.width) return;
    window.clearTimeout(this.timer);
    this.timer = 0;
    this.raf = requestAnimationFrame(this.frame);
  }

  private readonly frame = (at: number) => {
    this.raf = 0;
    if (this.last > 0) this.clock.at(at);
    if (!this.host || this.away || document.hidden || !this.width) return this.rest();
    const gap = this.last ? at - this.last : 16;
    this.last = at;
    const dt = Math.min(0.05, gap / 1000);
    this.time += dt;
    if (this.still) for (const [id, place] of this.places) { place.grow = 1; place.show = this.wanted(id) ? 1 : 0; }
    const fast = this.step(dt);
    const moving = performance.now() - this.scrolledAt < SCROLL_PAUSE_MS;
    const user3d = this.drag !== null || this.flight < 1;
    this.syncBusy();
    if (!user3d && !this.still && moving) {
      this.last = 0;
      this.clock.reset();
      this.timer = window.setTimeout(() => { this.timer = 0; this.wake(); }, SCROLL_PAUSE_MS / 2);
      return;
    }
    // A still picture shows each pose already reached.
    this.paint(this.still ? 10 : dt, fast || this.voiced);
    if (this.still) return void (this.last = 0);
    if (fast || this.voiced) {
      this.gauge(gap);
      // A voice moves the bot at every refresh, unless something else has the graphics card.
      return this.after(fast || !this.clock.late ? 1 : restEvery(this.clock.refresh, true, true));
    }
    let busy = false;
    for (const [id, st] of this.states) {
      if (st === "working" && (id === this.focusId || this.mode === "overview" || this.near.has(id))) {
        busy = true;
        break;
      }
    }
    const calm = performance.now() - this.lastInput > CALM_AFTER_MS;
    if ((!document.hasFocus() || calm) && !busy && this.mode !== "talk") {
      this.last = 0;
      this.clock.reset();
      return;
    }
    if (!LIGHT) {
      const following = performance.now() - this.followedAt <= 600;
      const focused = document.hasFocus() && !following;
      const targetMs = following ? 68 : focused ? REST_DESKTOP_MS : REST_DESKTOP_BACKGROUND_MS;
      const minMs = Math.max(targetMs, restEvery(this.clock.refresh, focused, this.clock.late) * this.clock.refresh);
      return this.sleepFor(minMs);
    }
    this.last = 0;
    this.clock.reset();
    this.timer = window.setTimeout(() => { this.timer = 0; this.wake(); }, (this.near3d || this.mode !== "room" ? AMBIENT_MS : AMBIENT_AWAY_MS) - 8);
  };

  /** Draws again after `ms`, sleeping on a timer instead of waking every vsync. */
  private sleepFor(ms: number) {
    const delay = Math.max(1, Math.round(ms - Math.min(ms * 0.25, this.clock.refresh)));
    this.last = 0;
    this.clock.reset();
    this.timer = window.setTimeout(() => {
      this.timer = 0;
      if (!this.host || this.away || document.hidden || !this.width) return;
      this.raf = requestAnimationFrame(this.frame);
    }, delay);
  }

  /** Draws again at the nth refresh from now, sleeping on a timer when n > 1 instead of waking every vsync. */
  private after(n: number) {
    if (n <= 1) {
      this.raf = requestAnimationFrame(this.frame);
      return;
    }
    this.sleepFor(n * this.clock.refresh);
  }

  private readonly clock = new RefreshClock();

  private readonly nowEye = new Vector3();
  private readonly nowAim = new Vector3();

  /** In a room only the neighbours are drawn, and on the way there those that were in view. */
  private wanted(id: string) {
    if (id === this.focusId || this.mode === "overview") return true;
    return this.mode === "room" ? (this.near.has(id) && !this.places.get(id)?.hop) || (this.flight < 0.4 && this.keep.has(id)) : this.flight < 0.2 && this.keep.has(id);
  }

  /** Somebody speaks, and the bot in front moves with it. */
  private voiced = false;
  /** Moves everything on by `dt`. True while something needs every frame. */
  private step(dt: number): boolean {
    let fast = false;
    if (this.drag) fast = true;
    else if (Math.abs(this.orbitSpeed) > 0.02) {
      this.orbit += this.orbitSpeed * dt;
      this.orbitSpeed *= Math.exp(-dt * 3.4);
      fast = true;
    } else this.orbitSpeed = 0;

    if (this.flight < 1) {
      this.flight = Math.min(1, this.flight + dt / this.flightS);
      const p = this.flight + LEAN * this.flight * (1 - this.flight);
      const q = Math.min(1, p / AIM_EARLY);
      const wasEye = this.tmpWasEye.copy(this.eye);
      const wasAim = this.tmpWasAim.copy(this.aim);
      const eye = this.tmpEye;
      const aim = this.tmpAim;
      this.pose(eye, aim);
      const pace = this.flightS / (1 + LEAN);
      glideTo(this.eye, this.fromEye, eye, this.eyeSpeed, pace, p);
      glideTo(this.aim, this.fromAim, aim, this.aimSpeed, pace * AIM_EARLY, q);
      this.eye.y += Math.sin(Math.PI * p) ** 2 * this.arc;
      this.spot.lerpVectors(this.fromSpot, this.home(), q * q * (3 - 2 * q));
      if (dt > 0) {
        this.nowEye.subVectors(this.eye, wasEye).divideScalar(dt);
        this.nowAim.subVectors(this.aim, wasAim).divideScalar(dt);
      }
      if (this.lampsDue && this.flight >= 0.45) this.hangLamps();
      if (this.flight >= 1) this.shadowDirty = true;
      fast = true;
    } else {
      this.nowEye.set(0, 0, 0);
      this.nowAim.set(0, 0, 0);
      this.spot.copy(this.home());
      this.pose(this.eye, this.aim);
    }
    const open = this.mode === "overview" ? 1 : 0;
    if (Math.abs(open - this.wide) > 0.002) {
      this.wide += (open - this.wide) * (1 - Math.exp(-dt * 4.5));
      fast = true;
    } else this.wide = open;
    if (this.tinting > 0) {
      this.tinting -= dt;
      const k = this.tinting > 0 ? 1 - Math.exp(-dt * 4.5) : 1;
      for (const t of this.tones) t.now.lerp(t.to, k);
      fast = true;
    }
    for (const [id, place] of this.places) {
      if (place.hop && place.show === 0) {
        place.at.copy(place.goal);
        place.hop = false;
        place.move = 1;
      }
      if (place.move < 1) {
        place.move = Math.min(1, place.move + dt / DRIFT_S);
        const m = place.move;
        place.at.lerpVectors(place.from, place.goal, m * m * m * (m * (m * 6 - 15) + 10));
        fast = true;
      }
      const want = this.wanted(id) ? 1 : 0;
      if (place.show === want) continue;
      const by = dt / (want ? 0.6 : 0.4);
      place.show = want ? Math.min(1, place.show + by) : Math.max(0, place.show - by);
      fast = true;
    }

    const front = this.focusId ? this.places.get(this.focusId) : null;
    if (front?.character.lively || this.flying) fast = true;
    // Over the island the view follows the hand at once. Over the text it follows at the pace of breathing, so the text comes first.
    if (!this.still && this.near3d && Math.abs(this.wantX - this.lookX) + Math.abs(this.wantY - this.lookY) > 0.02) fast = true;
    this.heard += (this.level - this.heard) * (1 - Math.exp(-dt * 18));
    this.voiced = this.level > 0.01 || this.heard > 0.01;
    for (const place of this.places.values()) if (place.grow < 1 && place.group.visible) fast = true;
    return fast;
  }

  private paint(dt: number, fast = true) {
    if (!this.host || !this.width) return;
    const now = this.time;
    const ease = 1 - Math.exp(-dt * 5);
    this.lookX += (Math.max(-1, Math.min(1, this.wantX)) - this.lookX) * ease;
    this.lookY += (this.wantY - this.lookY) * ease;
    const away = this.eye.distanceTo(this.aim);
    const back = this.tmpBack.subVectors(this.aim, this.eye).setY(0).normalize();
    const side = this.tmpSide.set(-back.z, 0, back.x);
    // The camera leans a little towards the pointer, and into a flight like a glider.
    this.camera.position.copy(this.eye);
    if (!this.still) {
      this.camera.position.addScaledVector(side, this.lookX * away * 0.022);
      this.camera.position.y += -this.lookY * away * 0.012;
    }
    this.camera.lookAt(this.aim);
    const swerve = this.flight < 1 ? this.tmpSwerve.subVectors(this.aim, this.fromAim).dot(side) : 0;
    const lean = this.flight < 1 ? Math.max(-1, Math.min(1, swerve / 6)) * Math.sin(Math.PI * Math.min(1, this.flight * 1.5)) * 0.05 : 0;
    this.bank += (lean - this.bank) * (1 - Math.exp(-dt * 7));
    if (!this.still) this.camera.rotateZ(-this.bank);
    clock.value = now;
    this.screenMap.offset.y = -(now * 0.11) % 1;
    this.flying = this.paper.step(now);
    this.air.near = away + 2;
    this.air.far = away * (1.1 + 2.3 * this.wide) + 20 + 4 * this.wide;

    for (const [id, place] of this.places) {
      const here = id === this.focusId;
      place.group.visible = place.show > 0;
      if (!place.group.visible) continue;
      // Only islands inside the directional shadow frustum ([-3.4, 3.4] + ISLAND_R < 6 m) can write to the shadow map.
      const casts = place.at.distanceToSquared(this.spot) < 36;
      if (place.casting !== casts) {
        place.casting = casts;
        for (let i = 0; i < place.castMeshes.length; i++) place.castMeshes[i]!.castShadow = casts;
        this.shadowDirty = true;
      }
      if (place.grow < 1) place.grow = Math.min(1, place.grow + dt / 0.7);
      const g = (1 - (1 - place.grow) ** 4) * place.show * place.show * (3 - 2 * place.show);
      place.group.scale.setScalar(0.2 + 0.8 * g);
      const bob = this.still ? 0 : Math.sin(now * 0.7 + place.beat) * (here ? 0.025 : 0.09);
      place.group.position.x = place.at.x;
      place.group.position.z = place.at.z;
      place.group.position.y = place.at.y - (1 - g) * 2.5 + bob;
      place.drift.rotation.y = this.still ? 0 : now * 0.035;
      place.drift.position.y = this.still ? 0 : Math.sin(now * 0.5 + place.beat * 2) * 0.07;
      if (id === this.lampsHome) this.lamps.position.y = place.group.position.y;
      place.character.update(now, dt, here ? this.lookX : 0, here ? this.lookY : 0, here ? this.heard : 0);
      const up = Math.min(1, place.character.height);
      place.shade.scale.setScalar(0.92 - up * 0.3);
      place.shade.material.uniforms.much!.value = 0.46 * (1 - up * 0.75);
      place.glow += ((place.state === "working" ? 1 : 0) - place.glow) * ease;
      place.screen.emissiveIntensity = place.glow * 1.05;
      if (place.alarm.visible) {
        place.alarm.position.y = 2.42 + Math.sin(now * 3) * 0.06;
        place.alarm.rotation.y = now * 1.6;
      }
    }
    // The lanterns go out on the island left behind, and come up one after another on the next, from morning to night.
    const left = this.lampsHome !== this.focusId;
    const lit = this.still ? (this.mode === "room" ? 1 : 0) : this.mode === "room" ? (left ? Math.max(0, 1 - this.flight / 0.3) : 2) : Math.max(0, 1 - this.flight / 0.3);
    this.lamps.visible = lit > 0 && !(left && this.still);
    if (this.lamps.visible) {
      const lamps = this.lamps.children;
      for (let i = 0; i < lamps.length; i++) {
        const p = lit <= 1 ? lit : Math.max(0, Math.min(1, (this.flight - 0.5 - Math.min(0.2, i * 0.02)) / 0.3));
        lamps[i]!.scale.setScalar(Math.max(0.001, 1 + 2.2 * (p - 1) ** 3 + 1.2 * (p - 1) ** 2));
      }
    }

    // The sun or the moon stands where the clock says, from the left edge to the right.
    const wall = performance.now();
    if (wall - this.cachedHourAt > 30_000) {
      this.cachedHourAt = wall;
      const today = new Date();
      this.cachedHour = today.getHours() + today.getMinutes() / 60;
      this.shadowDirty = true;
    }
    const day = ((this.cachedHour + 18) % 12) / 12;
    const at = this.spot;
    const swing = (0.5 - day) * 2;
    const depth = 26;
    const reach = away + depth;
    const half = Math.tan((FOV * Math.PI) / 360) * reach;
    const orb = this.orbBall.mesh;
    orb.position.copy(this.aim).addScaledVector(back, depth).addScaledVector(side, -swing * half * Math.min(0.72, this.camera.aspect * 0.72));
    orb.position.y += half * (0.3 + 0.32 * Math.sin(day * Math.PI)) - depth * 0.3;
    orb.scale.setScalar(half * 0.1);
    orb.quaternion.copy(this.camera.quaternion);
    this.key.position.set(at.x - swing * 4.4, at.y + 7.5, at.z + 4.6);
    this.rim.position.copy(at).addScaledVector(back, 6).addScaledVector(side, swing * 5);
    this.rim.position.y += 4.5;
    this.rim.target.position.copy(at);
    this.rim.target.updateMatrixWorld();
    this.motes.visible = this.mode !== "overview" && !this.still;
    this.motes.position.copy(at);
    this.key.target.position.copy(at);
    this.key.target.updateMatrixWorld();

    // Only regenerate the shadow map when dirty (sun tick, landing, lamp/bot/resize change)
    // or while casters are actively moving (throttled further while streaming text auto-follows).
    const focusPlace = this.focusId ? this.places.get(this.focusId) : null;
    const following = wall - this.followedAt <= 600;
    const movingShadow =
      fast ||
      this.voiced ||
      focusPlace?.state === "working" ||
      focusPlace?.state === "waiting" ||
      Boolean(focusPlace?.character.lively);
    const shadowInterval = following ? 120 : 34;
    if (this.gl.shadowMap.enabled && (this.shadowDirty || (movingShadow && wall - this.shadowAtMs >= shadowInterval))) {
      this.gl.shadowMap.needsUpdate = true;
      this.shadowAtMs = wall;
      this.shadowDirty = false;
    }

    this.clouds.position.lerpVectors(at, this.aim, this.wide);
    for (const cloud of this.clouds.children) {
      const u = cloud.userData as { a: number; d: number; y: number; s: number };
      const a = u.a + now * 0.012;
      const far = 1 + 1.6 * this.wide;
      cloud.position.set(Math.cos(a) * u.d * far, u.y - 0.4, -Math.abs(Math.sin(a)) * u.d * far - 1.5);
      cloud.scale.setScalar(u.s * far);
      cloud.quaternion.copy(this.camera.quaternion);
    }
    this.gl.render(this.scene, this.camera);
    if (this.checks < 4 && now >= this.checkAt && this.mode === "room" && this.flight >= 1) this.checkGround();
    if (this.onLabels) this.label();
    if (this.onHead) this.head();
  }

  private checks = 0;
  private checkAt = 0;
  private sound = 0;
  private missed = 0;
  /** A graphics driver that is still starting up can leave the ground out. Verify once or twice per session with scratch buffers. */
  private checkGround() {
    if (groundVerified) {
      this.checks = 4;
      return;
    }
    const place = this.places.get(this.focusId ?? "");
    if (!place || place.grow < 1) return;
    const p = this.tmpGround.copy(place.at);
    p.y -= 0.12;
    p.z += ISLAND_R * 0.97;
    p.project(this.camera);
    if (Math.abs(p.x) >= 0.95 || Math.abs(p.y) >= 0.95) return;
    const gl = this.gl.getContext();
    const px = this.tmpPx;
    gl.readPixels(Math.round((p.x * 0.5 + 0.5) * gl.drawingBufferWidth), Math.round((p.y * 0.5 + 0.5) * gl.drawingBufferHeight), 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    if (px[3]! > 200) {
      this.checkAt = this.time + 1;
      this.missed = 0;
      if (++this.sound >= 2) {
        groundVerified = true;
        this.checks = 4;
      }
      return;
    }
    // One picture without it happens while the driver settles, and building it again would start that anew.
    this.checkAt = this.time + 0.2;
    if (++this.missed < 3) return;
    this.missed = 0;
    const go = ++this.checks;
    this.ground.customProgramCacheKey = () => `ground${go}`;
    this.ground.needsUpdate = true;
  }

  /** Where the top of the bot in front is, in pixels of the pane. One point per picture. */
  private head() {
    const place = this.places.get(this.focusId ?? "");
    if (!place) return;
    const p = this.crown.copy(place.group.position).add(STAND);
    p.y += 1.85 + place.character.height;
    p.project(this.camera);
    this.onHead!((p.x * 0.5 + 0.5) * this.fullW - this.bleedX, (0.5 - p.y * 0.5) * this.fullH - this.bleedY);
  }
  private readonly crown = new Vector3();

  private label() {
    const p = this.tmpLabel;
    const out = this.labelScratch;
    let idx = 0;
    for (const [id, place] of this.places) {
      p.copy(place.at);
      p.y -= 0.35;
      p.z += ISLAND_R;
      p.project(this.camera);
      const x = (p.x * 0.5 + 0.5) * this.fullW - this.bleedX;
      const y = (0.5 - p.y * 0.5) * this.fullH - this.bleedY;
      const shown = p.z < 1;
      const slot = out[idx];
      if (slot) {
        slot.id = id;
        slot.x = x;
        slot.y = y;
        slot.shown = shown;
      } else {
        out.push({ id, x, y, shown });
      }
      idx++;
    }
    out.length = idx;
    this.onLabels!(out);
  }

  /** A machine that cannot keep up gets lower resolution and no shadows first, then a still picture; transient spikes recover once frames run fast again. */
  private gauge(gap: number) {
    if (gap > 250) return;
    if (gap < 20) {
      this.fastStreak++;
      if (this.slow > 0 && this.fastStreak >= 180) {
        this.slow = Math.max(0, this.slow - 1);
        this.fastStreak = 0;
        if (this.slow === 0) {
          this.gl.shadowMap.enabled = true;
          this.shadowDirty = true;
          this.width = 0;
          this.measure();
        }
      }
    } else {
      this.fastStreak = 0;
    }
    this.counted = this.sampleCount === 0 ? gap : this.counted * 0.92 + gap * 0.08;
    this.sampleCount++;
    if (this.sampleCount < 30 || this.counted < 30) return;
    this.counted = 0;
    this.sampleCount = 0;
    this.slow++;
    if (this.slow === 1) {
      this.gl.shadowMap.enabled = false;
      this.width = 0;
      this.measure();
    } else if (this.slow >= 2) this.setStill(true);
  }
}

/** From `a`, moving at `v` a second, to rest at `b`, with no jolt at either end. */
function glideTo(out: Vector3, a: Vector3, b: Vector3, v: Vector3, seconds: number, p: number) {
  const [p3, p4, p5] = [p * p * p, p ** 4, p ** 5];
  const k = 10 * p3 - 15 * p4 + 6 * p5;
  const s = (p - 6 * p3 + 8 * p4 - 3 * p5) * seconds;
  out.set(a.x + (b.x - a.x) * k + v.x * s, a.y + (b.y - a.y) * k + v.y * s, a.z + (b.z - a.z) * k + v.z * s);
}

let world: World | null = null;
export function theWorld(): World {
  if (!world) {
    world = new World();
    registerWorldDisposer(() => world?.dispose());
  }
  return world;
}
export type { World };
