import {
  NeutralToneMapping, AmbientLight, BufferGeometry, CapsuleGeometry, Color, CylinderGeometry, DirectionalLight, Fog, Group, HemisphereLight,
  Mesh, MeshBasicMaterial, MeshStandardMaterial, PCFShadowMap, PMREMGenerator, PerspectiveCamera, PlaneGeometry, Raycaster, Scene, SphereGeometry, SRGBColorSpace,
  CustomBlending, ShaderMaterial, SrcAlphaFactor, Vector2, Vector3, WebGLRenderer, ZeroFactor, type Texture,
} from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import type { BotMoodState, BotShape, DayMark } from "../store/types";
import { Character } from "./character";
import { DESK, ISLAND_R, islandGeometry } from "./island";
import { skyFor } from "./sky";

export type WorldMode = "room" | "overview" | "talk";
export interface WorldBot { id: string; shape: BotShape; body: string; accent: string }
export interface Label { id: string; x: number; y: number; shown: boolean }

interface Place {
  bot: WorldBot;
  at: Vector3;
  group: Group;
  character: Character;
  screen: MeshStandardMaterial;
  alarm: Group;
  state: BotMoodState;
  grow: number;
}

/** Ambient life runs at 30 frames a second. Flights, drags and hops use every frame. */
const AMBIENT_MS = 32;
const CALM_AFTER_MS = 45_000;
const FOV = 30;
const HOP_S = 0.95;

const lampGeo = new SphereGeometry(0.075, 16, 12);
const postGeo = new CylinderGeometry(0.018, 0.026, 0.24, 8);
const screenGeo = new PlaneGeometry(0.64, 0.4);
const puffGeo = new SphereGeometry(1, 20, 14);

/** Slots on a sunflower spiral, so any number of islands spreads evenly without touching. */
function slot(i: number): Vector3 {
  const a = i * 2.39996;
  const d = i === 0 ? 0 : 7.2 * Math.sqrt(i + 0.4);
  return new Vector3(Math.cos(a) * d, Math.sin(i * 1.7) * 1.5, Math.sin(a) * d);
}

class World {
  readonly canvas = document.createElement("canvas");
  private readonly gl: WebGLRenderer;
  private readonly scene = new Scene();
  private readonly camera = new PerspectiveCamera(FOV, 1, 0.5, 120);
  private readonly key = new DirectionalLight("#fff1dc", 2.6);
  private readonly fill = new HemisphereLight("#ffffff", "#b08968", 0.7);
  private readonly flat = new AmbientLight("#ffffff", 0.15);
  private readonly orbBall: Mesh<SphereGeometry, MeshBasicMaterial>;
  private readonly clouds = new Group();
  private readonly lamps = new Group();
  private readonly ground = new MeshStandardMaterial({ vertexColors: true, roughness: 0.82 });
  private readonly cloudMat = new MeshStandardMaterial({ color: "#ffffff", roughness: 1, transparent: true, opacity: 0.94 });
  private readonly postMat = new MeshStandardMaterial({ color: "#6b564c", roughness: 0.8 });
  private env: Texture | null = null;
  private readonly air = new Fog("#ffffff", 14, 44);

  private bots: WorldBot[] = [];
  private readonly places = new Map<string, Place>();
  private readonly states = new Map<string, BotMoodState>();
  private focusId: string | null = null;
  private mode: WorldMode = "room";
  private theme: "light" | "dark" = "light";
  private marks: DayMark[] = [];
  private onMark: ((mark: DayMark) => void) | null = null;
  private onPick: ((id: string) => void) | null = null;
  private onLabels: ((labels: Label[]) => void) | null = null;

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
  private flight = 1;
  private arc = 0;
  private orbit = 0;
  private orbitSpeed = 0;
  private drag: { x: number; moved: number; id: number } | null = null;
  private lookX = 0;
  private lookY = 0;
  private wantX = 0;
  private wantY = 0;
  private level = 0;
  private heard = 0;
  private mood: BotMoodState | null = null;

  private still = false;
  private time = 0;
  private last = 0;
  private raf = 0;
  private timer = 0;
  private lastInput = performance.now();
  private slow = 0;
  private counted = 0;
  private building = 0;
  private readonly ray = new Raycaster();
  private readonly size = new ResizeObserver(() => { this.measure(); this.paint(0); this.wake(); });

  /** Thins the picture out to nothing under the list of bots, so names stay easy to read. */
  private readonly veil = new Mesh(new PlaneGeometry(2, 2), new ShaderMaterial({
    uniforms: { from: { value: 0 }, to: { value: 0 } },
    vertexShader: "varying float x; void main() { x = position.x * 0.5 + 0.5; gl_Position = vec4(position.xy, 0.0, 1.0); }",
    fragmentShader: "varying float x; uniform float from; uniform float to; void main() { gl_FragColor = vec4(0.0, 0.0, 0.0, to > 0.0 ? smoothstep(from, to, x) : 1.0); }",
    transparent: true, depthTest: false, depthWrite: false,
    blending: CustomBlending, blendSrc: ZeroFactor, blendDst: SrcAlphaFactor, blendSrcAlpha: ZeroFactor, blendDstAlpha: SrcAlphaFactor,
  }));

  constructor() {
    this.gl = new WebGLRenderer({ canvas: this.canvas, alpha: true, antialias: true, powerPreference: "high-performance" });
    this.gl.outputColorSpace = SRGBColorSpace;
    this.gl.toneMapping = NeutralToneMapping;
    this.gl.toneMappingExposure = 1.12;
    this.gl.shadowMap.enabled = true;
    this.gl.shadowMap.type = PCFShadowMap;
    this.canvas.className = "tm-world-canvas";
    this.canvas.setAttribute("aria-hidden", "true");

    const pmrem = new PMREMGenerator(this.gl);
    this.env = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    pmrem.dispose();
    this.scene.environment = this.env;
    this.scene.fog = this.air;

    this.key.castShadow = true;
    this.key.shadow.mapSize.set(1024, 1024);
    this.key.shadow.radius = 5;
    this.key.shadow.bias = -0.0004;
    this.key.shadow.normalBias = 0.03;
    const cam = this.key.shadow.camera;
    cam.left = -3.4; cam.right = 3.4; cam.top = 3.4; cam.bottom = -3.4; cam.near = 1; cam.far = 24;
    this.orbBall = new Mesh(new SphereGeometry(1, 32, 24), new MeshBasicMaterial({ fog: false, toneMapped: false }));
    this.scene.add(this.key, this.key.target, this.fill, this.flat, this.orbBall, this.clouds, this.lamps, this.veil);
    this.veil.renderOrder = 100;
    this.veil.frustumCulled = false;
    for (let i = 0; i < 7; i++) {
      const cloud = new Group();
      for (const [x, y, s] of [[0, 0, 0.62], [0.68, -0.08, 0.45], [-0.66, -0.1, 0.42], [0.25, 0.26, 0.42]] as const) {
        const puff = new Mesh(puffGeo, this.cloudMat);
        puff.position.set(x, y, 0);
        puff.scale.set(s, s * 0.72, s * 0.8);
        cloud.add(puff);
      }
      cloud.userData = { a: i * 0.93 + 0.4, d: 7.5 + (i % 3) * 2.4, y: -1.9 + ((i * 1.37) % 4.6), s: 0.55 + (i % 3) * 0.22 };
      this.clouds.add(cloud);
    }

    this.canvas.addEventListener("webglcontextlost", (e) => e.preventDefault());
    this.canvas.addEventListener("webglcontextrestored", () => this.wake());
    this.canvas.addEventListener("pointerdown", this.down);
    this.canvas.addEventListener("pointermove", this.hover);
    window.addEventListener("pointermove", this.look, { passive: true });
    window.addEventListener("keydown", this.input, { passive: true });
    window.addEventListener("focus", this.wakeNow);
    document.addEventListener("visibilitychange", this.wakeNow);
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
    if (this.host) this.size.unobserve(this.host);
    this.host = host;
    host.prepend(this.canvas);
    this.size.observe(host);
    this.measure();
    this.jump();
    this.wake();
  }

  setStill(still: boolean) {
    this.still = still;
    if (still) this.jump();
    this.wake();
  }

  setTheme(theme: "light" | "dark") {
    this.theme = theme;
    this.dress();
    this.wake();
  }

  setBots(bots: WorldBot[]) {
    this.bots = bots;
    for (const [id, place] of this.places) {
      const now = bots.find((b) => b.id === id);
      if (!now || now.shape !== place.bot.shape || now.body !== place.bot.body) this.raze(id);
    }
    bots.forEach((b, i) => this.places.get(b.id)?.group.position.copy(slot(i)));
    bots.forEach((b, i) => this.places.get(b.id)?.at.copy(slot(i)));
    if (this.focusId && !this.places.has(this.focusId)) {
      this.ensure(this.focusId);
      this.jump();
      this.hangLamps();
    }
    this.fitKey = "";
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
    if (id === this.focusId) return;
    const had = this.focusId !== null && this.places.has(this.focusId);
    this.focusId = id;
    this.ensure(id);
    this.lookAhead();
    this.dress();
    this.orbitSpeed = 0;
    if (had && !this.still) this.fly();
    else this.jump();
    if (!this.still) this.places.get(id)?.character.hop(this.time + (had && !this.still ? HOP_S * 0.62 : 0.05), 0.6);
    this.hangLamps();
    this.wake();
  }

  setMode(mode: WorldMode) {
    if (mode === this.mode) return;
    this.mode = mode;
    if (mode === "overview") for (const b of this.bots) this.ensure(b.id);
    this.orbit = 0;
    this.orbitSpeed = 0;
    if (this.still) this.jump();
    else this.fly();
    this.wake();
  }

  setMarks(marks: DayMark[], onMark: (mark: DayMark) => void) {
    this.marks = marks;
    this.onMark = onMark;
    this.hangLamps();
    this.wake();
  }

  setPick(fn: ((id: string) => void) | null) { this.onPick = fn; }
  setLabels(fn: ((labels: Label[]) => void) | null) { this.onLabels = fn; this.wake(); }

  /** Loudness of the voice, from 0 to 1. */
  setLevel(level: number) {
    this.level = level;
    if (level > 0.01) this.wake();
  }

  // Building.

  private buildMore() {
    if (this.building || !this.bots.some((b) => !this.places.has(b.id))) return;
    // One island at a time, between frames, so opening the app never waits for the others.
    this.building = window.setTimeout(() => {
      this.building = 0;
      const next = this.bots.find((b) => !this.places.has(b.id));
      if (!next) return;
      if (this.flight >= 1 && this.host) this.ensure(next.id);
      this.wake();
      this.buildMore();
    }, 140);
  }

  private ensure(id: string) {
    if (this.places.has(id)) return;
    const i = this.bots.findIndex((b) => b.id === id);
    const bot = this.bots[i];
    if (!bot) return;
    const at = slot(i);
    const group = new Group();
    group.position.copy(at);
    const land = new Mesh(islandGeometry(bot.shape, bot.accent, bot.id), this.ground);
    land.castShadow = true;
    land.receiveShadow = true;
    const character = new Character(bot.shape, bot.body);
    const stand = new Group();
    stand.position.set(-0.35, 0, 0.1);
    stand.add(character.root);
    const screen = new MeshStandardMaterial({ color: "#23202a", emissive: new Color(bot.accent).lerp(new Color("#ffffff"), 0.45), emissiveIntensity: 0, roughness: 0.25 });
    const glass = new Mesh(screenGeo, screen);
    glass.position.set(0.02, 1.03, -0.05);
    const desk = new Group();
    desk.position.set(DESK.x, 0, DESK.z);
    desk.rotation.y = DESK.yaw;
    desk.add(glass);
    const alarm = new Group();
    const mark = new MeshStandardMaterial({ color: bot.accent, roughness: 0.35, emissive: bot.accent, emissiveIntensity: 0.35 });
    const stick = new Mesh(new CapsuleGeometry(0.085, 0.24, 6, 14), mark);
    stick.position.y = 0.3;
    const dot = new Mesh(puffGeo, mark);
    dot.scale.setScalar(0.1);
    alarm.add(stick, dot);
    alarm.position.set(-0.35, 2.4, 0.1);
    alarm.visible = false;
    group.add(land, stand, desk, alarm);
    this.scene.add(group);
    const place: Place = { bot, at, group, character, screen, alarm, state: "rest", grow: id === this.focusId || this.still ? 1 : 0 };
    this.places.set(id, place);
    this.lookAhead();
    this.applyState(place, this.states.get(id) ?? "rest");
  }

  private applyState(place: Place, told: BotMoodState) {
    const state = place.bot.id === this.focusId && this.mood ? this.mood : told;
    place.state = state;
    place.character.setState(state, this.still ? -10 : this.time);
    place.screen.emissiveIntensity = state === "working" ? 0.95 : 0;
    place.alarm.visible = state === "waiting";
  }

  private raze(id: string) {
    const place = this.places.get(id);
    if (!place) return;
    this.places.delete(id);
    this.scene.remove(place.group);
    place.character.dispose();
    place.screen.dispose();
    place.group.traverse((o) => {
      if (o instanceof Mesh && o.material === this.ground) (o.geometry as BufferGeometry).dispose();
    });
  }

  /** The day around the island's front edge, midnight on the left to midnight on the right. */
  private hangLamps() {
    for (const lamp of this.lamps.children) lamp.traverse((o) => { if (o instanceof Mesh && o.material !== this.postMat) (o.material as MeshStandardMaterial).dispose(); });
    this.lamps.clear();
    const place = this.focusId ? this.places.get(this.focusId) : null;
    if (!place) return;
    const start = new Date();
    start.setHours(0, 0, 0, 0);
    for (const mark of this.marks) {
      const day = Math.min(1, Math.max(0, (mark.atMs - start.getTime()) / 86_400_000));
      const a = Math.PI * (0.98 - day * 0.96);
      const lit = mark.status !== "scheduled" && mark.status !== "stopped";
      const color = mark.status === "failed" ? "#e2473f" : lit ? place.bot.accent : "#fff8ec";
      const glass = new Mesh(lampGeo, new MeshStandardMaterial({ color, emissive: color, emissiveIntensity: lit ? 0.75 : 0.05, roughness: 0.3 }));
      glass.position.y = 0.3;
      const post = new Mesh(postGeo, this.postMat);
      post.position.y = 0.12;
      const lamp = new Group();
      lamp.add(glass, post);
      lamp.userData = { mark };
      lamp.position.set(Math.cos(a) * ISLAND_R * 0.86, 0, Math.sin(a) * ISLAND_R * 0.86);
      this.lamps.add(lamp);
    }
    this.lamps.position.copy(place.at);
  }

  private dress() {
    const dark = this.theme === "dark";
    const accent = this.bots.find((b) => b.id === this.focusId)?.accent ?? "#e65a24";
    const sky = skyFor(accent, this.theme);
    this.air.color.set(sky.low);
    const hour = new Date().getHours() + new Date().getMinutes() / 60;
    const daytime = hour >= 6 && hour < 18;
    this.key.color.set(dark ? "#c9d4ff" : daytime ? "#fff0d6" : "#ffe2c4");
    this.key.intensity = dark ? 1.7 : 2.3;
    this.fill.color.set(dark ? sky.low : "#ffffff");
    this.fill.groundColor.set(dark ? "#1a1420" : "#c9a184");
    this.fill.intensity = dark ? 1.1 : 0.85;
    this.flat.intensity = dark ? 0.1 : 0.2;
    this.scene.environmentIntensity = dark ? 0.32 : 0.45;
    this.gl.toneMappingExposure = dark ? 1 : 0.98;
    this.cloudMat.color.set(dark ? sky.low : "#ffffff");
    this.cloudMat.opacity = dark ? 0.8 : 0.94;
    this.orbBall.material.color.set(daytime ? (dark ? "#ffcf8a" : "#fff6df") : dark ? "#f4efe2" : "#fffdf6");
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
    const all = this.bots.map((_, i) => slot(i));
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

  /** The three islands in front of the camera, nearest first. Worked out once per arrival. */
  private lookAhead() {
    this.near.clear();
    const at = this.focusId ? this.places.get(this.focusId)?.at : null;
    if (!at) return;
    const ahead = [...this.places.values()]
      .map((p) => ({ id: p.bot.id, d: p.at.distanceTo(at), z: p.at.z - at.z }))
      .filter((p) => p.d > 0 && p.z < 1)
      .sort((a, b) => a.d - b.d);
    for (const p of ahead.slice(0, 3)) this.near.add(p.id);
  }

  private jump() {
    this.flight = 1;
    this.pose(this.eye, this.aim);
  }

  private fly() {
    this.fromEye.copy(this.eye);
    this.fromAim.copy(this.aim);
    const to = new Vector3();
    this.pose(to, new Vector3());
    this.arc = Math.min(3.2, to.distanceTo(this.fromEye) * 0.16);
    this.flight = 0;
  }

  private measure() {
    if (!this.host) return;
    const w = Math.round(this.host.clientWidth);
    const h = Math.round(this.host.clientHeight);
    const cw = Math.round(this.canvas.clientWidth);
    const ch = Math.round(this.canvas.clientHeight);
    if (!w || !h || !cw || !ch || (w === this.width && h === this.height && cw === this.fullW && ch === this.fullH)) return;
    const jumped = this.width > 0 && this.flight >= 1;
    this.width = w;
    this.height = h;
    // Never more than about 2.4 million pixels, whatever the screen.
    this.ratio = Math.min(this.slow > 0 ? 1 : 2, window.devicePixelRatio || 1, Math.sqrt(2_400_000 / (cw * ch)));
    this.gl.setPixelRatio(this.ratio);
    this.gl.setSize(cw, ch, false);
    this.fullW = cw;
    this.fullH = ch;
    this.bleedX = -this.canvas.offsetLeft;
    this.bleedY = -this.canvas.offsetTop;
    this.camera.aspect = w / h;
    const veil = this.veil.material.uniforms;
    veil.from!.value = this.bleedX > 60 ? (this.bleedX * 0.86) / cw : 0;
    veil.to!.value = this.bleedX > 60 ? (this.bleedX + 90) / cw : 0;
    this.fitKey = "";
    // The picture runs on behind the list and the sheet, while the island stays centred in its own pane.
    this.camera.setViewOffset(w, h, -this.bleedX, -this.bleedY, cw, ch);
    this.camera.updateProjectionMatrix();
    if (jumped || this.flight >= 1) this.jump();
  }

  // Input.

  private readonly input = () => {
    const calm = performance.now() - this.lastInput > CALM_AFTER_MS;
    this.lastInput = performance.now();
    if (calm) this.wake();
  };
  private readonly wakeNow = () => { this.lastInput = performance.now(); this.wake(); };

  private readonly look = (e: PointerEvent) => {
    this.input();
    this.wantX = (e.clientX / window.innerWidth) * 2 - 0.8;
    this.wantY = (e.clientY / window.innerHeight) * 2 - 1;
    if (!this.drag || e.pointerId !== this.drag.id) return;
    const dx = e.clientX - this.drag.x;
    this.drag.x = e.clientX;
    this.drag.moved += Math.abs(dx);
    this.orbit -= dx * 0.007;
    this.orbitSpeed = -dx * 0.007 * 60;
    this.wake();
  };

  private readonly down = (e: PointerEvent) => {
    if (e.button !== 0) return;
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

  private hit(e: PointerEvent): { mark?: DayMark; id?: string; self?: boolean } | null {
    const box = this.canvas.getBoundingClientRect();
    this.ray.setFromCamera(new Vector2(((e.clientX - box.left) / box.width) * 2 - 1, 1 - ((e.clientY - box.top) / box.height) * 2), this.camera);
    if (this.mode === "room") {
      for (const lamp of this.lamps.children) {
        const p = lamp.getWorldPosition(new Vector3());
        p.y += 0.28;
        if (this.ray.ray.distanceToPoint(p) < 0.17) return { mark: lamp.userData.mark as DayMark };
      }
    }
    let best: { id: string; d: number } | null = null;
    for (const [id, place] of this.places) {
      const p = place.at.clone();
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
    this.raf = this.timer = 0;
    this.last = 0;
  }

  private warmUp() {
    if (this.warming || !this.places.size || !this.width) return;
    this.warming = true;
    this.hangLamps();
    void this.gl.compileAsync(this.scene, this.camera).then(() => {
      this.warm = true;
      this.canvas.classList.add("is-warm");
      this.wake();
    });
  }

  private wake() {
    if (!this.warm) return this.warmUp();
    if (this.raf || !this.host || document.hidden) return;
    window.clearTimeout(this.timer);
    this.timer = 0;
    this.raf = requestAnimationFrame(this.frame);
  }

  private readonly frame = (at: number) => {
    this.raf = 0;
    if (!this.host || document.hidden) return this.rest();
    const gap = this.last ? at - this.last : 16;
    this.last = at;
    const dt = Math.min(0.05, gap / 1000);
    this.time += dt;
    if (this.still) for (const place of this.places.values()) place.grow = 1;
    const fast = this.step(dt);
    // A still picture shows each pose already reached.
    this.paint(this.still ? 10 : dt);
    if (this.still) return void (this.last = 0);
    if (fast) {
      this.gauge(gap);
      this.raf = requestAnimationFrame(this.frame);
      return;
    }
    const busy = [...this.states.values()].includes("working");
    const calm = !document.hasFocus() || performance.now() - this.lastInput > CALM_AFTER_MS;
    if (calm && !busy && this.mode !== "talk") return void (this.last = 0);
    this.timer = window.setTimeout(() => { this.timer = 0; this.wake(); }, AMBIENT_MS - 8);
  };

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
      this.flight = Math.min(1, this.flight + dt / HOP_S);
      const p = this.flight;
      const k = p < 0.5 ? 4 * p ** 3 : 1 - (-2 * p + 2) ** 3 / 2;
      const eye = new Vector3();
      const aim = new Vector3();
      this.pose(eye, aim);
      this.eye.lerpVectors(this.fromEye, eye, k);
      this.aim.lerpVectors(this.fromAim, aim, k);
      this.eye.y += Math.sin(Math.PI * k) * this.arc;
      fast = true;
    } else this.pose(this.eye, this.aim);

    this.heard += (this.level - this.heard) * (1 - Math.exp(-dt * 18));
    if (this.level > 0.01 || this.heard > 0.01) fast = true;
    for (const place of this.places.values()) if (place.grow < 1 && place.group.visible) fast = true;
    return fast;
  }

  private paint(dt: number) {
    if (!this.host || !this.width) return;
    const now = this.time;
    const ease = 1 - Math.exp(-dt * 5);
    this.lookX += (Math.max(-1, Math.min(1, this.wantX)) - this.lookX) * ease;
    this.lookY += (this.wantY - this.lookY) * ease;
    this.camera.position.copy(this.eye);
    this.camera.lookAt(this.aim);
    const away = this.eye.distanceTo(this.aim);
    this.air.near = away + 2;
    this.air.far = this.mode === "overview" ? away * 3.4 + 24 : away * 1.1 + 20;

    for (const [id, place] of this.places) {
      const here = id === this.focusId;
      // In a room only the few islands ahead are drawn. The rest are behind the camera or lost in the air.
      place.group.visible = here || this.mode === "overview" || (this.mode === "room" && (this.flight < 1 || this.near.has(id)));
      if (!place.group.visible) continue;
      if (place.grow < 1) place.grow = Math.min(1, place.grow + dt / 0.7);
      const g = 1 - (1 - place.grow) ** 4;
      place.group.scale.setScalar(0.2 + 0.8 * g);
      place.group.position.y = place.at.y - (1 - g) * 2.5 + (here ? 0 : Math.sin(now * 0.7 + place.at.x) * 0.08);
      place.character.update(now, dt, here ? this.lookX : 0, here ? this.lookY : 0, here ? this.heard : 0);
      if (place.state === "working") place.screen.emissiveIntensity = 0.85 + Math.sin(now * 7) * 0.06 + Math.sin(now * 2.3) * 0.08;
      if (place.alarm.visible) {
        place.alarm.position.y = 2.42 + Math.sin(now * 3) * 0.06;
        place.alarm.rotation.y = now * 1.6;
      }
    }
    this.lamps.visible = this.mode === "room" && this.flight > 0.55;

    // The sun or the moon stands where the clock says, from the left edge to the right.
    const clock = new Date();
    const hour = clock.getHours() + clock.getMinutes() / 60;
    const day = ((hour + 18) % 12) / 12;
    const at = this.places.get(this.focusId ?? "")?.at ?? this.aim;
    const swing = (0.5 - day) * 2;
    const back = new Vector3().subVectors(this.aim, this.eye).setY(0).normalize();
    const side = new Vector3(-back.z, 0, back.x);
    const depth = 26;
    const reach = this.eye.distanceTo(this.aim) + depth;
    const half = Math.tan((FOV * Math.PI) / 360) * reach;
    this.orbBall.position.copy(this.aim).addScaledVector(back, depth).addScaledVector(side, -swing * half * Math.min(0.72, this.camera.aspect * 0.72));
    this.orbBall.position.y += half * (0.3 + 0.32 * Math.sin(day * Math.PI)) - depth * 0.3;
    this.orbBall.scale.setScalar(half * 0.1);
    this.key.position.set(at.x - swing * 4.4, at.y + 7.5, at.z + 4.6);
    this.key.target.position.copy(at);
    this.key.target.updateMatrixWorld();

    this.clouds.position.copy(this.mode === "overview" ? this.aim : at);
    for (const cloud of this.clouds.children) {
      const u = cloud.userData as { a: number; d: number; y: number; s: number };
      const a = u.a + now * 0.012;
      const far = this.mode === "overview" ? 2.6 : 1;
      cloud.position.set(Math.cos(a) * u.d * far, u.y - 0.4, -Math.abs(Math.sin(a)) * u.d * far - 1.5);
      cloud.scale.setScalar(u.s * far);
      cloud.quaternion.copy(this.camera.quaternion);
    }
    this.gl.render(this.scene, this.camera);
    if (this.onLabels) this.label();
  }

  private label() {
    const p = new Vector3();
    const out: Label[] = [];
    for (const [id, place] of this.places) {
      p.copy(place.at);
      p.y -= 0.35;
      p.z += ISLAND_R;
      p.project(this.camera);
      out.push({ id, x: (p.x * 0.5 + 0.5) * this.fullW - this.bleedX, y: (0.5 - p.y * 0.5) * this.fullH - this.bleedY, shown: p.z < 1 });
    }
    this.onLabels!(out);
  }

  /** A machine that cannot keep up gets fewer pixels first, then a still picture. */
  private gauge(gap: number) {
    if (gap > 250) return;
    this.counted = this.counted * 0.94 + gap * 0.06;
    if (this.counted < 34) return;
    this.counted = 0;
    this.slow++;
    if (this.slow === 1) {
      this.width = 0;
      this.measure();
    } else if (this.slow >= 3) this.setStill(true);
  }
}

let world: World | null = null;
export function theWorld(): World {
  world ??= new World();
  return world;
}
export type { World };
