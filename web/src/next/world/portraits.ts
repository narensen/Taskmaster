import { useEffect, useSyncExternalStore } from "react";
import type { BotMoodState, BotShape } from "../store/types";
import { getSharedStage, isWorldBusy } from "./busy";
import type { Studio } from "./portrait";
import { LIGHT } from "./quality";
import { worldRuns } from "./support";

/** Small 3D stills of the bots, for lists. Until one is ready the flat drawing stands in. */
export type PortraitPose = "rest" | "asleep" | "stopped";

/** Short moves of the same bots, as strips of pictures. */
export type ReelKind = "hello" | "glance" | "work" | "wait" | "done";
export const REEL_FRAMES = 32;

/** Cached stills so repeat visits skip creating a second WebGL context. Raise the number when a character changes its looks. */
const SHELF = LIGHT ? "taskmaster.stills.phone.3" : "taskmaster.stills.2";
const STUDIO_IDLE_CLOSE_MS = 4000;
const MAX_REELS = 16;
/** Taken for the call screen of a phone and handed over at once, so these are not kept. */
const BIG = "|rest|large";
const ready = new Map<string, string>();
let hydrated = false;
const wanted = new Map<string, [BotShape, string, PortraitPose, large?: boolean]>();
const wantedRefs = new Map<string, number>();
const reels = new Map<string, string>();
const reelsWanted = new Map<string, [BotShape, string, ReelKind]>();
const listeners = new Set<() => void>();
/** Looks that could not be taken. The drawing stays for those. */
const given = new Set<string>();
let shooting = false;
let studio: Studio | null = null;
let closeTimer = 0;

function shelf(): [string, string][] {
  try {
    const all: unknown = JSON.parse(localStorage.getItem(SHELF) ?? "[]");
    return Array.isArray(all) ? all.filter((e): e is [string, string] => Array.isArray(e) && typeof e[0] === "string" && String(e[1]).startsWith("data:image/png")) : [];
  } catch {
    return [];
  }
}

function ensureHydrated() {
  if (hydrated) return;
  hydrated = true;
  for (const [k, v] of shelf()) {
    if (!ready.has(k)) ready.set(k, v);
  }
}

function shelve() {
  try {
    // The small blurry ones of an older app.
    if (LIGHT) localStorage.removeItem("taskmaster.stills.2");
    localStorage.setItem(SHELF, JSON.stringify([...ready].filter(([key]) => !key.endsWith(BIG)).slice(-24)));
  } catch {
    // They are taken again next time.
  }
}

function putReel(key: string, url: string) {
  const prev = reels.get(key);
  if (prev && prev !== url) URL.revokeObjectURL(prev);
  reels.delete(key);
  reels.set(key, url);
  while (reels.size > MAX_REELS) {
    const oldest = reels.entries().next().value;
    if (!oldest) break;
    URL.revokeObjectURL(oldest[1]);
    reels.delete(oldest[0]);
  }
}

function touchReel(key: string): string | null {
  const hit = reels.get(key);
  if (!hit) return null;
  reels.delete(key);
  reels.set(key, hit);
  return hit;
}

const poseOf = (state: BotMoodState): PortraitPose => (state === "asleep" || state === "stopped" ? state : "rest");

function cancelClose() {
  if (closeTimer) {
    window.clearTimeout(closeTimer);
    closeTimer = 0;
  }
}

function scheduleClose() {
  cancelClose();
  if (!studio) return;
  closeTimer = window.setTimeout(() => {
    closeTimer = 0;
    if (shooting || wanted.size || reelsWanted.size || !studio) return;
    studio.close();
    studio = null;
  }, LIGHT ? 0 : STUDIO_IDLE_CLOSE_MS);
}

async function waitForCalm(): Promise<boolean> {
  let delay = 120;
  const deadline = performance.now() + 10_000;
  while (isWorldBusy()) {
    if (document.hidden || performance.now() >= deadline) return false;
    await new Promise((r) => setTimeout(r, delay));
    delay = Math.min(1000, delay * 2);
  }
  return !document.hidden;
}

function nextIdle(fallbackMs: number): Promise<void> {
  return new Promise<void>((r) => {
    if ("requestIdleCallback" in window) requestIdleCallback(() => r(), { timeout: 600 });
    else setTimeout(r, fallbackMs);
  });
}

function hasLargeWanted(): boolean {
  for (const look of wanted.values()) {
    if (look[3]) return true;
  }
  return false;
}

/** Wakes portrait shooting once a room has initialized the shared WebGL stage. */
export function kickPortraits() {
  if (!shooting && (wanted.size || reelsWanted.size) && getSharedStage()) {
    window.setTimeout(() => void shootAll(), LIGHT ? 400 : 120);
  }
}

async function shootAll() {
  if (shooting) return;
  // Avoid spinning up a 2nd WebGL context on non-room routes; wait for SharedStage (except explicit large call portraits).
  if (!getSharedStage() && !hasLargeWanted()) return;
  shooting = true;
  cancelClose();
  let shotAnyStill = false;
  let deferred = false;
  try {
    if (!(await waitForCalm())) {
      deferred = true;
      return;
    }
    await nextIdle(60);
    if (isWorldBusy()) {
      deferred = true;
      return;
    }
    if (!worldRuns()) {
      wanted.clear();
      reelsWanted.clear();
      return;
    }
    if (!getSharedStage() && !hasLargeWanted()) {
      deferred = true;
      return;
    }
    // Only here: imported at the top, they would bring the whole 3D library into the first load of every page.
    const [{ Studio }, { hasBlueprint }, { prepareBlueprintAsync }] = await Promise.all([
      import("./portrait"), import("./character"), import("./meshPool"), import("./roomLight").then((m) => m.fetchRoomLight()),
    ]);
    studio ??= new Studio();
    while (wanted.size) {
      if (!(await waitForCalm())) {
        deferred = true;
        return;
      }
      const next = wanted.entries().next().value;
      if (!next) break;
      const [key, look] = next;
      if (!hasBlueprint(look[0])) {
        await prepareBlueprintAsync(look[0]);
        if (!(await waitForCalm())) {
          deferred = true;
          return;
        }
      }
      const still = await studio.shoot(...look);
      if (still) {
        ready.set(key, still);
        shotAnyStill = true;
      } else given.add(key);
      wanted.delete(key);
      for (const l of listeners) l();
      await nextIdle(40);
    }
    if (shotAnyStill) shelve();
    // Then the moves, one at a time while the page is idle and the 3D world is calm.
    while (reelsWanted.size && !wanted.size) {
      if (!getSharedStage()) {
        deferred = true;
        return;
      }
      if (!(await waitForCalm())) {
        deferred = true;
        return;
      }
      const next = reelsWanted.entries().next().value;
      if (!next) break;
      const [key, look] = next;
      if (!hasBlueprint(look[0])) {
        await prepareBlueprintAsync(look[0]);
        if (!(await waitForCalm())) {
          deferred = true;
          return;
        }
      }
      const reel = await studio.reel(...look);
      if (reel) putReel(key, reel);
      else given.add(key);
      reelsWanted.delete(key);
      for (const l of listeners) l();
      await nextIdle(80);
    }
    if (LIGHT && studio) {
      studio.close();
      studio = null;
    } else {
      scheduleClose();
    }
  } catch {
    wanted.clear();
    reelsWanted.clear();
    scheduleClose();
  } finally {
    shooting = false;
    if ((wanted.size || reelsWanted.size) && (getSharedStage() || hasLargeWanted())) {
      // Put off, it is tried again: a moment later, or when somebody looks at the page.
      if (!deferred) window.setTimeout(() => void shootAll(), isWorldBusy() ? 250 : 60);
      else if (document.hidden) document.addEventListener("visibilitychange", kickPortraits, { once: true });
      else window.setTimeout(() => void shootAll(), 2500);
    }
  }
}

function subscribe(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function usePortrait(shape: BotShape, color: string, state: BotMoodState, skip: boolean): string | null {
  if (!skip) ensureHydrated();
  const pose = poseOf(state);
  const key = `${shape}|${color}|${pose}`;
  const url = useSyncExternalStore(subscribe, () => (skip ? null : ready.get(key) ?? null));

  useEffect(() => {
    if (skip || ready.has(key) || given.has(key)) return;
    wantedRefs.set(key, (wantedRefs.get(key) ?? 0) + 1);
    if (!wanted.has(key)) {
      wanted.set(key, [shape, color, pose]);
      if (wanted.size === 1 && !shooting && getSharedStage()) {
        window.setTimeout(() => void shootAll(), LIGHT ? 1800 : 350);
      }
    }
    return () => {
      const next = (wantedRefs.get(key) ?? 1) - 1;
      if (next <= 0) {
        wantedRefs.delete(key);
        wanted.delete(key);
      } else {
        wantedRefs.set(key, next);
      }
    };
  }, [skip, key, shape, color, pose]);

  return skip ? null : url;
}

/** The large still of a bot at rest, for the phone's call screen. Nothing where 3D does not run, or not within `ms`. */
export function takePortrait(shape: BotShape, color: string, ms: number): Promise<string | null> {
  ensureHydrated();
  const key = `${shape}|${color}${BIG}`;
  if (!ready.has(key) && !worldRuns()) return Promise.resolve(null);
  return new Promise((resolve) => {
    const look = () => {
      const still = ready.get(key);
      if (!still && !given.has(key)) return false;
      ready.delete(key);
      resolve(still ?? null);
      return true;
    };
    if (look()) return;
    if (!wanted.has(key)) wanted.set(key, [shape, color, "rest", true]);
    if (!shooting) window.setTimeout(() => void shootAll(), LIGHT ? 1800 : 350);
    const stop = subscribe(() => { if (look()) end(); });
    const timer = window.setTimeout(() => { end(); resolve(null); }, ms);
    const end = () => { stop(); window.clearTimeout(timer); };
  });
}

export function hasReel(shape: BotShape, color: string, kind: ReelKind): boolean {
  return reels.has(`${shape}|${color}|${kind}`);
}

/** The strip for one move, once it has been taken. A phone does without: it has no pointer to react to and less memory. */
export function useReel(shape: BotShape, color: string, kind: ReelKind | null): string | null {
  const key = `${shape}|${color}|${kind}`;
  const url = useSyncExternalStore(subscribe, () => (kind ? reels.get(key) ?? null : null));
  useEffect(() => {
    if (!kind) return;
    if (reels.has(key)) touchReel(key);
    else wantReel(shape, color, kind);
  }, [shape, color, kind, key]);
  return kind ? url : null;
}

export function wantReel(shape: BotShape, color: string, kind: ReelKind) {
  const key = `${shape}|${color}|${kind}`;
  if (LIGHT || reels.has(key) || reelsWanted.has(key) || given.has(key)) return;
  reelsWanted.set(key, [shape, color, kind]);
  if (!shooting && getSharedStage()) window.setTimeout(() => void shootAll(), 60);
}
