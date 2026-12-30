/** Whether the 3D world should run here. Reuses the probed hardware WebGL2 context so the world never pays for a second context init. */
import { preferLiteAvatars } from "../../liteDevice";

const KEY = "taskmaster.next.world";
export type WorldPref = "on" | "off";
const listeners = new Set<() => void>();

export interface BootWebGL {
  canvas: HTMLCanvasElement;
  context: WebGL2RenderingContext;
}

let bootWebGL: BootWebGL | null = null;
let liveWorld = false;
let worldDisposer: (() => void) | null = null;

/** Records that the singleton 3D renderer is alive so toggling preferences never probes a second context. */
export function markWorldLive() {
  liveWorld = true;
}

/** Registers a disposer for the live 3D world so turning 3D off frees GPU memory without static Three.js imports here. */
export function registerWorldDisposer(fn: (() => void) | null) {
  worldDisposer = fn;
  if (!fn) liveWorld = false;
}

function disposeLiveWorld() {
  const fn = worldDisposer;
  worldDisposer = null;
  liveWorld = false;
  fn?.();
}

function releaseBootWebGL() {
  if (!bootWebGL) return;
  bootWebGL.context.getExtension("WEBGL_lose_context")?.loseContext();
  bootWebGL = null;
}

/** Hands over the hardware WebGL2 canvas/context created during capability probing, once. */
export function takeBootWebGL(): BootWebGL | null {
  const hit = bootWebGL;
  bootWebGL = null;
  return hit;
}

export function worldPref(): WorldPref | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "on" || v === "off" ? v : null;
  } catch {
    return null;
  }
}

export function setWorldPref(v: WorldPref) {
  try {
    localStorage.setItem(KEY, v);
  } catch {
    // Kept for this visit only.
  }
  if (v === "off") {
    releaseBootWebGL();
    disposeLiveWorld();
  }
  answer = null;
  for (const l of listeners) l();
}

export function subscribeWorld(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

let failed = false;
export function worldFailed() {
  failed = true;
  releaseBootWebGL();
  disposeLiveWorld();
  answer = null;
  for (const l of listeners) l();
}

let answer: boolean | null = null;
export function worldRuns(): boolean {
  if (answer !== null) return answer;
  const pref = worldPref();
  if (failed || pref === "off" || typeof document === "undefined") return (answer = false);
  if (pref !== "on" && preferLiteAvatars()) return (answer = false);
  if (liveWorld) return (answer = true);
  const canvas = document.createElement("canvas");
  const gl = canvas.getContext("webgl2", {
    alpha: true,
    antialias: true,
    stencil: false,
    powerPreference: "high-performance",
  });
  if (!gl) return (answer = false);
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const card = String(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER));
  const ok =
    pref === "on" ||
    !/swiftshader|llvmpipe|softpipe|software|microsoft basic render|warp|lavapipe|offscreen|svga3d/i.test(card);
  if (ok) {
    bootWebGL = { canvas, context: gl };
  } else {
    gl.getExtension("WEBGL_lose_context")?.loseContext();
  }
  // Drawn by the processor it would only slow the page down.
  return (answer = ok);
}
