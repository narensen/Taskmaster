import type { CodeThread, Entry } from "./codeApi";

/** Everything that happened after one message, in order. */
export interface Turn { turn: number; entries: Entry[] }
export interface Frame {
  all?: Entry[];
  from?: number;
  set?: Entry;
  add?: number;
  text?: string;
  thread?: CodeThread;
  threads?: CodeThread[];
  gone?: string;
}

/**
 * The open thread as the screen draws it. Words arrive far more often than the screen can show them, so they are
 * collected and applied once per frame: open thread (1) × frames (60/s), and only the turn that changed is made anew.
 */
export class ThreadLog {
  from = 0;
  turns: Turn[] = [];
  private entries: Entry[] = [];
  private words = new Map<number, string>();
  private dirty = new Set<number>();
  private whole = false;

  take(frame: Frame): boolean {
    if (frame.all) {
      const from = frame.from ?? 0;
      // After a lost connection the last page comes again. What was scrolled up to stays.
      const keep = from > this.from && from <= this.from + this.entries.length ? this.entries.slice(0, from - this.from) : [];
      this.from = keep.length ? this.from : from;
      this.entries = [...keep, ...frame.all];
      this.words.clear();
      this.whole = true;
      return true;
    }
    if (frame.set) {
      const i = frame.set.n - this.from;
      if (i < 0 || i > this.entries.length) return false;
      this.words.delete(frame.set.n);
      const was = this.entries[i];
      this.entries[i] = frame.set;
      if (was && was.turn !== frame.set.turn) this.whole = true;
      this.dirty.add(frame.set.turn);
      return true;
    }
    if (frame.add !== undefined) {
      this.words.set(frame.add, (this.words.get(frame.add) ?? "") + (frame.text ?? ""));
      return true;
    }
    return false;
  }

  older(from: number, entries: Entry[]) {
    if (from + entries.length !== this.from) return;
    this.entries = [...entries, ...this.entries];
    this.from = from;
    this.whole = true;
    this.settle();
  }

  /** Bring `turns` up to date. */
  settle() {
    for (const [n, words] of this.words) {
      const i = n - this.from;
      const entry = this.entries[i];
      if (!entry) continue;
      this.entries[i] = { ...entry, text: (entry.text ?? "") + words };
      this.dirty.add(entry.turn);
    }
    this.words.clear();
    if (this.whole) {
      const old = new Map(this.turns.map((t) => [t.turn, t]));
      const turns: Turn[] = [];
      for (const entry of this.entries) {
        const last = turns.at(-1);
        if (last?.turn === entry.turn) last.entries.push(entry);
        else turns.push({ turn: entry.turn, entries: [entry] });
      }
      this.turns = turns.map((t) => {
        const was = old.get(t.turn);
        return was && !this.dirty.has(t.turn) && was.entries.length === t.entries.length && was.entries.every((e, i) => e === t.entries[i]) ? was : t;
      });
    } else if (this.dirty.size) {
      const turns = [...this.turns];
      for (const turn of this.dirty) {
        const at = turns.findIndex((t) => t.turn === turn);
        // The entries of a turn stand next to each other, and what changes is nearly always the last one.
        let end = this.entries.length;
        while (end > 0 && this.entries[end - 1]!.turn > turn) end--;
        let start = end;
        while (start > 0 && this.entries[start - 1]!.turn === turn) start--;
        const next = { turn, entries: this.entries.slice(start, end) };
        if (at >= 0) turns[at] = next;
        else turns.push(next);
      }
      this.turns = turns;
    }
    this.whole = false;
    this.dirty.clear();
  }
}

const WORK = new Set<Entry["kind"]>(["text", "thought", "tool", "asked"]);

/** Steps with what the person said in between, which is never folded away. */
export function stretches(steps: Entry[]): Entry[][] {
  const out: Entry[][] = [];
  for (const e of steps) {
    const last = out.at(-1);
    if (e.kind === "person" || !last || last[0]!.kind === "person") out.push([e]);
    else last.push(e);
  }
  return out;
}

/** A finished turn: what led to the answer, and the answer. */
export function parts(turn: Turn): { person?: Entry; told: Entry[]; helpers: Entry[]; places?: Entry; plan?: Entry; steps: Entry[]; under: Map<string, Entry[]>; answer: Entry[]; end?: Entry; back: Entry[]; notes: Entry[] } {
  // What helpers reported may come together with a message of the person, which is the last one then.
  const told = turn.entries.filter((e) => e.kind === "person" && !e.mid);
  const person = told.at(-1);
  const helpers = turn.entries.filter((e) => e.kind === "helper");
  const places = turn.entries.find((e) => e.kind === "places");
  const end = turn.entries.findLast((e) => e.kind === "end");
  const back = turn.entries.filter((e) => e.kind === "restored");
  const plan = turn.entries.findLast((e) => e.kind === "steps");
  const notes = turn.entries.filter((e) => ["split", "shipped", "moved"].includes(e.kind) || (e.kind === "nothing" && Boolean(e.text)) || (e.kind === "compacted" && (!end || e.n > end.n)));
  // What a subagent did stands under the step that called it.
  const under = new Map<string, Entry[]>();
  for (const e of turn.entries) if (e.under) under.set(e.under, [...(under.get(e.under) ?? []), e]);
  // The question and the list have a place of their own.
  const twice = (e: Entry) => e.kind === "tool" && (/^AskUserQuestion$/i.test(e.name ?? "") || (Boolean(plan) && /^(TodoWrite|Task(Create|Update|List|Get))$/i.test(e.name ?? "")));
  const work = turn.entries.filter((e) => !e.under && !twice(e) && (WORK.has(e.kind) || (e.kind === "person" && e.mid) || (e.kind === "compacted" && !notes.includes(e))));
  let cut = work.length;
  while (cut > 0 && work[cut - 1]!.kind === "text") cut--;
  return { person, told, helpers, places, plan, steps: work.slice(0, cut), under, answer: work.slice(cut), end, back, notes };
}

/** A bot of Taskmaster wrote it, and not a thread. */
export const byBot = (by?: string | null) => Boolean(by?.startsWith("bot:"));

export type StepKind = "run" | "edit" | "read" | "find" | "web" | "other";

const first = (input: Entry["input"], keys: string[]): string => {
  if (typeof input === "string") return input;
  if (Array.isArray(input)) return first(input[0] as Entry["input"], keys);
  for (const key of keys) {
    const value = input?.[key];
    if (typeof value === "string" && value.trim()) return value;
    if (Array.isArray(value) && typeof value[0] === "string") return value.join(" ");
  }
  return "";
};

/** Taskmaster's own tools. */
const OWN: Record<string, string> = {
  engines: "Looked which engines are here",
  delegate: "Called a helper",
  helper_result: "Asked a helper how it goes",
  helper_say: "Told a helper",
  helper_take: "Brought a helper’s changes over",
  helper_stop: "Stopped a helper",
  ask_for_secret: "Asked you for",
};

const RAN: Record<string, string> = { run_as_admin: "Ran as administrator", run_as_me: "Ran as you", run_with_secret: "Ran with a secret" };

/** A tool of a server the person or the project set up: whose it is, and which. */
export function theirTool(name: string): { server: string; tool: string } | null {
  const at = /^(?:mcp__)?([^\s/]+?)__(.+)$/.exec(name);
  return at ? { server: at[1]!.replace(/^claude_ai_/, "").replace(/_/g, " "), tool: at[2]!.replace(/[_-]+/g, " ") } : null;
}

/** What a tool call did, in a word and the thing it did it to. The names are each engine's own. */
export function step(entry: Pick<Entry, "name" | "input" | "diff">, cwd: string): { kind: StepKind; verb: string; what: string } {
  const name = (entry.name ?? "").toLowerCase();
  const input = entry.input;
  const near = (path: string) => (path.startsWith(`${cwd}/`) ? path.slice(cwd.length + 1) : path);
  const path = near(first(input, ["file_path", "path", "Path", "filePath", "absolute_path", "AbsolutePath", "TargetFile", "target_file", "file", "notebook_path"]));
  // An engine that sends one bare string sends a command only to its shell.
  const own = /taskmaster[_./:]+(engines|delegate|helper_\w+|run_as_admin|run_as_me|ask_for_secret|run_with_secret)$/.exec(name)?.[1];
  if (own && own in RAN) return { kind: "run", verb: RAN[own]!, what: first(input, ["command"]) };
  if (own) return { kind: "other", verb: OWN[own] ?? "Used Taskmaster", what: own === "delegate" ? first(input, ["title", "task"]) : first(input, ["label", "text"]) };
  const theirs = theirTool(entry.name ?? "");
  if (theirs) return { kind: "other", verb: `Used ${theirs.server}:`, what: theirs.tool };
  if (/^(task|agent|spawn_?agent|collab\w*|delegate_task)$/.test(name)) return { kind: "other", verb: "Subagent", what: first(input, ["description", "title", "prompt", "message", "task"]) };
  const command = typeof input === "string" && !/shell|bash|exec|command|run|terminal/.test(name) ? "" : first(input, ["command", "cmd", "CommandLine", "script"]);
  const query = first(input, ["pattern", "query", "Query", "regex", "q"]);
  const url = first(input, ["url", "Url", "uri"]);
  if (command) return { kind: "run", verb: "Ran", what: command.replace(/^(?:\/bin\/)?(?:ba|z)?sh -l?c (['"]?)([\s\S]*)\1$/, "$2") };
  if (entry.diff || /edit|write|patch|replace|create_file|delete/.test(name)) return { kind: "edit", verb: /write|create/.test(name) && !entry.diff ? "Wrote" : "Edited", what: path };
  if (url || /fetch|web|browse/.test(name)) return { kind: "web", verb: query && !url ? "Searched the web for" : "Opened", what: url || query };
  if (/grep|search|glob|find|codebase/.test(name) || (query && !path)) return { kind: "find", verb: "Looked for", what: query || path };
  if (/list|^ls$/.test(name)) return { kind: "find", verb: "Listed", what: path || "the folder" };
  if (/read|view|cat|open/.test(name) || path) return { kind: "read", verb: "Read", what: path };
  return { kind: "other", verb: entry.name ?? "Step", what: query };
}

/** Splits a patch over many files into one for each. */
export function byFile(patch: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const part of patch.split(/^(?=diff --git )/m)) {
    const path = /^\+\+\+ b\/(.+?)\t?$/m.exec(part)?.[1] ?? /^--- a\/(.+?)\t?$/m.exec(part)?.[1] ?? /^diff --git a\/(.+) b\/\1$/m.exec(part)?.[1];
    if (path) out.set(path, part);
  }
  return out;
}

export function shortCount(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}k`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}
