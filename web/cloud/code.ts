import { useCallback, useEffect, useRef, useState } from "react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import type { Answered, CodeThread, Diffed, Entry, Mode, Overview, Project, Said } from "../src/next/code/codeApi";
import { ThreadLog, type Turn } from "../src/next/code/threadLog";
import { host } from "./embedded";

/** An app from before this has no way to ask for code. It gets the screen with its next version. */
export const hasCode = Boolean(host?.code);

const enc = encodeURIComponent;
const at = (id: string, rest = "") => `/api/code/threads/${enc(id)}${rest}`;
export interface Start { project: string; text: string; files: string[]; engine: string; model: string | null; effort: null; mode: Mode; own_branch: boolean }

/** What the phone asks of Code on the computer. */
export const codeOf = (client: TaskmasterClient) => ({
  overview: () => client.code<Overview>("GET", "/api/code"),
  log: (id: string, after: number) => client.code<{ from: number; entries: Entry[]; thread?: CodeThread }>("GET", at(id, `/log?after=${after}`)),
  before: (id: string, before: number) => client.code<{ from: number; entries: Entry[] }>("GET", at(id, `/log?before=${before}`)),
  entry: (id: string, n: number) => client.code<{ entry: Entry }>("GET", at(id, `/entries/${n}`)).then((r) => r.entry),
  start: (what: Start) => client.code<{ thread: CodeThread }>("POST", "/api/code/threads", what).then((r) => r.thread),
  say: (id: string, said: Said, now: boolean) => client.code<{ thread: CodeThread }>("POST", at(id, "/say"), { files: [], ...said, now }).then((r) => r.thread),
  stop: (id: string) => client.code("POST", at(id, "/stop"), {}),
  answer: (id: string, ask: string, answer: { yes?: boolean; all?: boolean; why?: string; said?: Answered[] }) => client.code("POST", at(id, `/asks/${enc(ask)}`), answer),
  unqueue: (id: string, i: number) => client.code<{ said: Said }>("DELETE", at(id, `/queue/${i}`)).then((r) => r.said),
  change: (id: string, what: Partial<Pick<CodeThread, "title" | "pinned" | "done" | "unread" | "engine" | "model" | "mode">>) => client.code<{ thread: CodeThread }>("PATCH", at(id), what).then((r) => r.thread),
  diff: (id: string, turn: number | null) => client.code<Diffed>("GET", at(id, `/diff${turn ? `?turn=${turn}` : ""}`)),
  attach: (name: string, data: string) => client.code<{ path: string }>("POST", "/api/code/attach", { name, data }).then((r) => r.path),
});
export type CodeCalls = ReturnType<typeof codeOf>;

export const needs = (t: CodeThread) => t.state === "asking" || Boolean(t.asks?.length || t.admin?.length);
export const busy = (t: CodeThread) => t.state === "working" || t.state === "asking";

const words = (e: unknown) => (e instanceof Error ? e.message : "The computer did not answer.");

/** Asks again and again while the page is seen, and stops when it is not. `next` says how long to wait after an answer. */
function useAsk(ask: (alive: () => boolean) => Promise<number>, on: boolean) {
  const now = useRef(ask);
  now.current = ask;
  const again = useRef<() => void>(() => undefined);
  useEffect(() => {
    if (!on) return;
    let live = true;
    let timer = 0;
    let going = false;
    let more = false;
    let away = false;
    const run = async () => {
      window.clearTimeout(timer);
      if (!live || away || document.hidden) return;
      if (going) { more = true; return; }
      going = true;
      const wait = await now.current(() => live);
      going = false;
      if (!live) return;
      timer = window.setTimeout(() => void run(), more ? 0 : wait);
      more = false;
    };
    const seen = () => { away = false; void run(); };
    const gone = () => { away = true; window.clearTimeout(timer); };
    again.current = () => void run();
    void run();
    document.addEventListener("visibilitychange", seen);
    window.addEventListener("online", seen);
    window.addEventListener("pageshow", seen);
    window.addEventListener("pagehide", gone);
    return () => {
      live = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", seen);
      window.removeEventListener("online", seen);
      window.removeEventListener("pageshow", seen);
      window.removeEventListener("pagehide", gone);
    };
  }, [on]);
  return useCallback(() => again.current(), []);
}

export interface CodeList { projects: Project[]; threads: CodeThread[] }

/** Projects and threads. One small request each 4 s while something works and the list is seen, each 20 s for the mark on the dock. */
export function useCodeList(calls: CodeCalls, on: boolean, looking: boolean) {
  const [list, setList] = useState<CodeList>();
  const [problem, setProblem] = useState("");
  const last = useRef("");
  const again = useAsk(async (alive) => {
    try {
      const got = await calls.overview();
      const text = JSON.stringify(got);
      if (alive()) {
        setProblem("");
        if (text !== last.current) { last.current = text; setList(got); }
      }
      return !looking ? 20_000 : got.threads.some(busy) ? 4000 : 9000;
    } catch (e) {
      if (alive()) setProblem(words(e));
      return 8000;
    }
  }, on && hasCode);
  useEffect(() => { if (looking) again(); }, [looking, again]);
  /** What a request answered, before the next look. */
  const put = useCallback((t: CodeThread) => {
    last.current = "";
    setList((was) => was && { ...was, threads: [t, ...was.threads.filter((o) => o.id !== t.id)] });
  }, []);
  return { list, problem, again, put };
}

/** One open thread. Only its last message is asked for again: one request each 1.8 s while it works, each 7 s when it rests. */
export function useThread(calls: CodeCalls, id: string) {
  const [state, setState] = useState<{ turns: Turn[]; from: number; thread?: CodeThread; ready: boolean; problem: string }>({ turns: [], from: 0, ready: false, problem: "" });
  const log = useRef<ThreadLog>(null as unknown as ThreadLog);
  log.current ??= new ThreadLog();
  const last = useRef("");
  const again = useAsk(async (alive) => {
    const l = log.current;
    try {
      const got = await calls.log(id, l.turns.at(-1)?.entries[0]?.n ?? 0);
      if (!alive()) return 0;
      const text = JSON.stringify(got);
      if (text !== last.current) {
        last.current = text;
        l.take({ all: got.entries, from: got.from });
        l.settle();
        setState((was) => ({ turns: l.turns, from: l.from, thread: got.thread ?? was.thread, ready: true, problem: "" }));
      } else setState((was) => (was.problem ? { ...was, problem: "" } : was));
      return got.thread && busy(got.thread) ? 1800 : 7000;
    } catch (e) {
      if (alive()) setState((was) => ({ ...was, problem: words(e) }));
      return 3000;
    }
  }, true);
  const older = useCallback(async () => {
    const l = log.current;
    const page = await calls.before(id, l.from);
    l.older(page.from, page.entries);
    setState((was) => ({ ...was, turns: l.turns, from: l.from }));
  }, [calls, id]);
  return { ...state, again, older };
}
