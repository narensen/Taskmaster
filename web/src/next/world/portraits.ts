import { useSyncExternalStore } from "react";
import type { BotMoodState, BotShape } from "../store/types";
import { isWorldBusy } from "./busy";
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
/** Taken for the call screen of a phone and handed over at once, so these are not kept. */
const BIG = "|rest|large";
const ready = new Map<string, string>(shelf());
const wanted = new Map<string, [BotShape, string, PortraitPose, large?: boolean]>();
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

function shelve() {
  try {
    // The small blurry ones of an older app.
    if (LIGHT) localStorage.removeItem("taskmaster.stills.2");
    localStorage.setItem(SHELF, JSON.stringify([...ready].filter(([key]) => !key.endsWith(BIG)).slice(-24)));
  } catch {
    // They are taken again next time.
  }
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

async function waitForCalm(): Promise<void> {
  while (isWorldBusy()) {
    await new Promise((r) => setTimeout(r, 100));
  }
}

function nextIdle(fallbackMs: number): Promise<void> {
  return new Promise<void>((r) => {
    if ("requestIdleCallback" in window) requestIdleCallback(() => r(), { timeout: 600 });
    else setTimeout(r, fallbackMs);
  });
}

async function shootAll() {
  if (shooting) return;
  shooting = true;
  cancelClose();
  let shotAnyStill = false;
  try {
    await waitForCalm();
    await nextIdle(60);
    if (isWorldBusy()) return;
    if (!worldRuns()) {
      wanted.clear();
      reelsWanted.clear();
      return;
    }
    // Only here: imported at the top, they would bring the whole 3D library into the first load of every page.
    const [{ Studio }, { hasBlueprint }, { prepareBlueprintAsync }] = await Promise.all([
      import("./portrait"), import("./character"), import("./meshPool"), import("./roomLight").then((m) => m.fetchRoomLight()),
    ]);
    studio ??= new Studio();
    while (wanted.size) {
      await waitForCalm();
      const [key, look] = wanted.entries().next().value!;
      if (!hasBlueprint(look[0])) {
        await prepareBlueprintAsync(look[0]);
        await waitForCalm();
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
      await waitForCalm();
      const [key, look] = reelsWanted.entries().next().value!;
      if (!hasBlueprint(look[0])) {
        await prepareBlueprintAsync(look[0]);
        await waitForCalm();
      }
      const reel = await studio.reel(...look);
      if (reel) reels.set(key, reel);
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
    if (wanted.size || reelsWanted.size) window.setTimeout(() => void shootAll(), isWorldBusy() ? 250 : 60);
  }
}

function subscribe(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function usePortrait(shape: BotShape, color: string, state: BotMoodState, skip: boolean): string | null {
  const key = `${shape}|${color}|${poseOf(state)}`;
  const url = useSyncExternalStore(subscribe, () => ready.get(key) ?? null);
  if (!skip && !url && !wanted.has(key) && !given.has(key)) {
    wanted.set(key, [shape, color, poseOf(state)]);
    if (wanted.size === 1 && !shooting) window.setTimeout(() => void shootAll(), LIGHT ? 1800 : 350);
  }
  return skip ? null : url;
}

/** The large still of a bot at rest, for the phone's call screen. Nothing where 3D does not run, or not within `ms`. */
export function takePortrait(shape: BotShape, color: string, ms: number): Promise<string | null> {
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

/** The strip for one move, once it has been taken. A phone does without: it has no pointer to react to and less memory. */
export function useReel(shape: BotShape, color: string, kind: ReelKind | null): string | null {
  const key = `${shape}|${color}|${kind}`;
  const url = useSyncExternalStore(subscribe, () => reels.get(key) ?? null);
  if (kind && !url) wantReel(shape, color, kind);
  return kind ? url : null;
}

export function wantReel(shape: BotShape, color: string, kind: ReelKind) {
  const key = `${shape}|${color}|${kind}`;
  if (LIGHT || reels.has(key) || reelsWanted.has(key) || given.has(key)) return;
  reelsWanted.set(key, [shape, color, kind]);
  if (!shooting) window.setTimeout(() => void shootAll(), 60);
}
