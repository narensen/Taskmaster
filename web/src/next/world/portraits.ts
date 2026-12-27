import { useSyncExternalStore } from "react";
import type { BotMoodState, BotShape } from "../store/types";
import type { Studio } from "./portrait";
import { LIGHT } from "./quality";
import { worldRuns } from "./support";

/** Small 3D stills of the bots, for lists. Until one is ready the flat drawing stands in. */
export type PortraitPose = "rest" | "asleep" | "stopped";

/** Short moves of the same bots, as strips of pictures. */
export type ReelKind = "hello" | "glance" | "work" | "wait" | "done";
export const REEL_FRAMES = 32;

/** A phone keeps its stills, so opening the app again needs no second graphics context. Raise the number when a character changes its looks. */
const SHELF = "taskmaster.stills.1";
const ready = new Map<string, string>(LIGHT ? shelf() : []);
const wanted = new Map<string, [BotShape, string, PortraitPose]>();
const reels = new Map<string, string>();
const reelsWanted = new Map<string, [BotShape, string, ReelKind]>();
const listeners = new Set<() => void>();
/** Looks that could not be taken. The drawing stays for those. */
const given = new Set<string>();
let shooting = false;
/** Opening it takes 200 ms, so on a computer that happens once, while the app starts. A phone gives the memory back. */
let studio: Studio | null = null;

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
    localStorage.setItem(SHELF, JSON.stringify([...ready].slice(-24)));
  } catch {
    // They are taken again next time.
  }
}

const poseOf = (state: BotMoodState): PortraitPose => (state === "asleep" || state === "stopped" ? state : "rest");

async function shootAll() {
  if (shooting) return;
  shooting = true;
  try {
    const { Studio } = await import("./portrait");
    studio ??= new Studio();
    while (wanted.size) {
      const [key, look] = wanted.entries().next().value!;
      const still = await studio.shoot(...look);
      if (still) ready.set(key, still);
      else given.add(key);
      wanted.delete(key);
      for (const l of listeners) l();
      await new Promise((r) => setTimeout(r, 24));
    }
    // Then the moves, one at a time while the page is idle.
    while (reelsWanted.size && !wanted.size) {
      const [key, look] = reelsWanted.entries().next().value!;
      const reel = await studio.reel(...look);
      if (reel) reels.set(key, reel);
      else given.add(key);
      reelsWanted.delete(key);
      for (const l of listeners) l();
      await new Promise<void>((r) => ("requestIdleCallback" in window ? requestIdleCallback(() => r(), { timeout: 600 }) : setTimeout(r, 80)));
    }
    if (LIGHT) {
      studio.close();
      studio = null;
      shelve();
    }
  } catch {
    wanted.clear();
    reelsWanted.clear();
  } finally {
    shooting = false;
    if (wanted.size || reelsWanted.size) void shootAll();
  }
}

function subscribe(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function usePortrait(shape: BotShape, color: string, state: BotMoodState, skip: boolean): string | null {
  const key = `${shape}|${color}|${poseOf(state)}`;
  const url = useSyncExternalStore(subscribe, () => ready.get(key) ?? null);
  if (!skip && !url && !wanted.has(key) && !given.has(key) && worldRuns()) {
    wanted.set(key, [shape, color, poseOf(state)]);
    if (wanted.size === 1 && !shooting) window.setTimeout(() => void shootAll(), LIGHT ? 1800 : 350);
  }
  return skip ? null : url;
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
  if (LIGHT || reels.has(key) || reelsWanted.has(key) || given.has(key) || !worldRuns()) return;
  reelsWanted.set(key, [shape, color, kind]);
  if (!shooting) window.setTimeout(() => void shootAll(), 60);
}
