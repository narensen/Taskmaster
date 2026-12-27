import { useSyncExternalStore } from "react";
import type { BotMoodState, BotShape } from "../store/types";
import { LIGHT } from "./quality";
import { worldRuns } from "./support";

/** Small 3D stills of the bots, for lists. Until one is ready the flat drawing stands in. */
export type PortraitPose = "rest" | "asleep" | "stopped";

/** A phone keeps its stills, so opening the app again needs no second graphics context. Raise the number when a character changes its looks. */
const SHELF = "taskmaster.stills.1";
const ready = new Map<string, string>(LIGHT ? shelf() : []);
const wanted = new Map<string, [BotShape, string, PortraitPose]>();
const listeners = new Set<() => void>();
/** Looks that could not be taken. The drawing stays for those. */
const given = new Set<string>();
let shooting = false;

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
    const studio = new Studio();
    while (wanted.size) {
      const [key, look] = wanted.entries().next().value!;
      const still = await studio.shoot(...look);
      if (still) ready.set(key, still);
      else given.add(key);
      wanted.delete(key);
      for (const l of listeners) l();
      await new Promise((r) => setTimeout(r, 24));
    }
    studio.close();
    if (LIGHT) shelve();
  } catch {
    wanted.clear();
  } finally {
    shooting = false;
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
