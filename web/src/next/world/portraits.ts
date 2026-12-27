import { useSyncExternalStore } from "react";
import type { BotMoodState, BotShape } from "../store/types";
import { worldRuns } from "./support";

/** Small 3D stills of the bots, for lists. Until one is ready the flat drawing stands in. */
export type PortraitPose = "rest" | "asleep" | "stopped";

const ready = new Map<string, string>();
const wanted = new Map<string, [BotShape, string, PortraitPose]>();
const listeners = new Set<() => void>();
/** Looks that could not be taken. The drawing stays for those. */
const given = new Set<string>();
let shooting = false;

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
    if (wanted.size === 1 && !shooting) window.setTimeout(() => void shootAll(), 350);
  }
  return skip ? null : url;
}
