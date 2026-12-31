import { useSyncExternalStore } from "react";

/** Something the person pointed at on their own page, as the page describes it. */
export interface Pointed { url: string; selector: string; tag: string; words: string; html: string; styles: string; size: [number, number]; file: string | null; line: number | null; components: string[] }

/** What the person says about some lines of a change, or about something on the page. All of them go along with the next message. */
export interface Note { page?: Pointed; id: string; path: string; from: number; to: number; /** The lines as they were before the change. */ old: boolean; code: string; text: string }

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

/** A page is not ours, so what it sends is taken only in the form it should have, and never more than fits. */
export function pointedFrom(raw: Record<string, unknown>, url: string): Pointed | null {
  const words = (v: unknown, most: number) => (typeof v === "string" ? v.slice(0, most) : "");
  const line = (v: unknown, most: number) => words(v, most).replace(/[\s`]+/g, " ").trim();
  const selector = line(raw.selector, 620), tag = line(raw.tag, 60);
  if (!selector || !tag) return null;
  const size = Array.isArray(raw.size) ? raw.size.map((n) => (Number.isFinite(n) ? Number(n) : 0)) : [];
  return {
    url, selector, tag, words: line(raw.words, 130), html: words(raw.html, 1300), styles: line(raw.styles, 620), size: [size[0] ?? 0, size[1] ?? 0],
    file: line(raw.file, 320) || null, line: Number.isInteger(raw.line) ? Number(raw.line) : null,
    components: Array.isArray(raw.components) ? raw.components.slice(0, 3).map((c) => line(c, 60)).filter(Boolean) : [],
  };
}
/** What a person would call it. */
export const nameOf = (p: Pointed) => (p.words ? `${p.tag} “${p.words.length > 40 ? `${p.words.slice(0, 40)}…` : p.words}”` : p.components[0] ? `${p.tag} in ${p.components[0]}` : p.tag);
export const sourceOf = (p: Pointed) => (p.file ? `${p.file}${p.line ? `:${p.line}` : ""}` : null);

export const placeOf = (n: Pick<Note, "path" | "from" | "to" | "page">) => n.page ? nameOf(n.page) : `${n.path}:${n.from}${n.to > n.from ? `-${n.to}` : ""}`;

const MOST_LINES = 12;
function aboutPage(p: Pointed, text: string) {
  const facts = [
    `On ${p.url}: \`${p.selector}\`, ${p.size[0]} × ${p.size[1]}`,
    p.components.length ? `In ${p.components.map((c) => `\`${c}\``).join(", inside ")}` : null,
    sourceOf(p) ? `From \`${sourceOf(p)}\`` : null,
    p.styles ? `Styles: ${p.styles}` : null,
  ].filter(Boolean).join("\n");
  return `${facts}\n${p.html.split("\n").map((l) => `> ${l}`).join("\n")}\n${text.trim()}`.trimEnd();
}
/** The message as the agent reads it: the person's words, then each note under the lines it is about. */
export function withNotes(text: string, notes: Note[]): string {
  if (!notes.length) return text;
  const said = notes.map((n) => {
    if (n.page) return aboutPage(n.page, n.text);
    const lines = n.code.split("\n");
    const shown = lines.length > MOST_LINES ? [...lines.slice(0, MOST_LINES), "…"] : lines;
    return `\`${placeOf(n)}\`${n.old ? " (as it was before)" : ""}\n${shown.map((l) => `> ${l}`).join("\n")}\n${n.text.trim()}`;
  });
  return [text.trim(), ...said].filter(Boolean).join("\n\n");
}
