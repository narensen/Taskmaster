import { useSyncExternalStore } from "react";

/** Which changed files the person has looked at, and what they looked like then. A file that changes again is unread again. */
type Seen = Record<string, number>;
const KEY = "taskmaster.code.seen.v1:";
const NONE: Seen = {};
const all = new Map<string, Seen>();
const heard = new Set<() => void>();

function seenOf(thread: string): Seen {
  let had = all.get(thread);
  if (!had) {
    try { had = JSON.parse(localStorage.getItem(KEY + thread) ?? "{}") as Seen; } catch { had = NONE; }
    all.set(thread, had);
  }
  return had;
}

export function setSeen(thread: string, path: string, mark: number | null) {
  const { [path]: _, ...rest } = seenOf(thread);
  const next = mark === null ? rest : { ...rest, [path]: mark };
  all.set(thread, next);
  try { if (Object.keys(next).length) localStorage.setItem(KEY + thread, JSON.stringify(next)); else localStorage.removeItem(KEY + thread); } catch { /* A private window forgets. */ }
  for (const cb of heard) cb();
}

const listen = (cb: () => void) => { heard.add(cb); return () => void heard.delete(cb); };
export const useSeen = (thread: string) => useSyncExternalStore(listen, () => seenOf(thread));

/** Only the changed lines count: the same change further down in the file was seen already. */
export function markOf(patch: string): number {
  let h = 5381;
  for (const line of patch.split("\n")) {
    if (!/^[+-]/.test(line) || /^(\+\+\+|---) /.test(line)) continue;
    for (let i = 0; i < line.length; i++) h = ((h * 33) ^ line.charCodeAt(i)) | 0;
  }
  return h;
}
