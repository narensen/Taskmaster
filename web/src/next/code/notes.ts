import { useSyncExternalStore } from "react";

/** What the person says about some lines of a change. All of them go along with the next message. */
export interface Note { id: string; path: string; from: number; to: number; /** The lines as they were before the change. */ old: boolean; code: string; text: string }

const KEY = "taskmaster.code.notes.v1:";
const NONE: Note[] = [];
const all = new Map<string, Note[]>();
const heard = new Set<() => void>();

export function notesOf(thread: string): Note[] {
  let had = all.get(thread);
  if (!had) {
    try { had = JSON.parse(localStorage.getItem(KEY + thread) ?? "[]") as Note[]; } catch { had = NONE; }
    if (!had.length) had = NONE;
    all.set(thread, had);
  }
  return had;
}

export function setNotes(thread: string, notes: Note[]) {
  all.set(thread, notes.length ? notes : NONE);
  try { if (notes.length) localStorage.setItem(KEY + thread, JSON.stringify(notes)); else localStorage.removeItem(KEY + thread); } catch { /* A private window forgets. */ }
  for (const cb of heard) cb();
}

const listen = (cb: () => void) => { heard.add(cb); return () => void heard.delete(cb); };
export const useNotes = (thread: string) => useSyncExternalStore(listen, () => notesOf(thread));

export const placeOf = (n: Pick<Note, "path" | "from" | "to">) => `${n.path}:${n.from}${n.to > n.from ? `-${n.to}` : ""}`;

const MOST_LINES = 12;
/** The message as the agent reads it: the person's words, then each note under the lines it is about. */
export function withNotes(text: string, notes: Note[]): string {
  if (!notes.length) return text;
  const said = notes.map((n) => {
    const lines = n.code.split("\n");
    const shown = lines.length > MOST_LINES ? [...lines.slice(0, MOST_LINES), "…"] : lines;
    return `\`${placeOf(n)}\`${n.old ? " (as it was before)" : ""}\n${shown.map((l) => `> ${l}`).join("\n")}\n${n.text.trim()}`;
  });
  return [text.trim(), ...said].filter(Boolean).join("\n\n");
}
