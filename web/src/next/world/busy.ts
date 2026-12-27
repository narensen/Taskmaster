import type { Texture, WebGLRenderer } from "three";

export interface SharedStage {
  gl: WebGLRenderer;
  env: Texture;
}

/** Shared signal so off-screen portrait rendering yields while the main 3D view is warming, flying, dragging, scrolling, or transitioning routes. */
let busy = false;
let busyUntil = 0;
let stage: SharedStage | null = null;

export function isWorldBusy(): boolean {
  return busy || performance.now() < busyUntil;
}

export function setWorldBusy(next: boolean): void {
  busy = next;
}

export function holdWorldBusy(ms: number): void {
  const until = performance.now() + ms;
  if (until > busyUntil) busyUntil = until;
}

export function registerSharedStage(next: SharedStage | null): void {
  stage = next;
}

export function getSharedStage(): SharedStage | null {
  return stage;
}
