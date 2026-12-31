import { useEffect, useSyncExternalStore } from "react";
import { code, type Runs } from "./codeApi";

/** The terminals and commands of each thread that was looked at. What runs in them is the daemon's, so a reload loses nothing. */
const all = new Map<string, Runs>();
const heard = new Set<() => void>();
const listen = (cb: () => void) => { heard.add(cb); return () => void heard.delete(cb); };

export async function readRuns(id: string): Promise<Runs> {
  const next = await code.runs(id);
  if (JSON.stringify(all.get(id)) !== JSON.stringify(next)) {
    all.set(id, next);
    for (const cb of heard) cb();
  }
  return next;
}

/** Asks again every 2.5 s, for the open thread of a visible window, and only while something runs or the panel is there. */
export function useRuns(id: string, watching: boolean): Runs | null {
  const runs = useSyncExternalStore(listen, () => all.get(id) ?? null);
  const moving = watching || Boolean(runs?.terminals.some((t) => t.alive && t.kind !== "shell"));
  useEffect(() => { void readRuns(id).catch(() => undefined); }, [id]);
  useEffect(() => {
    if (!moving) return;
    const timer = window.setInterval(() => { if (!document.hidden) void readRuns(id).catch(() => undefined); }, 2500);
    return () => window.clearInterval(timer);
  }, [id, moving]);
  return runs;
}
