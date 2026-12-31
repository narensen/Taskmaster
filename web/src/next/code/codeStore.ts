import { useSyncExternalStore } from "react";
import type { Provider } from "../../api";
import { store } from "../store/clientStore";
import { code, streamUrl, type Catalog, type CodeThread, type Mode, type Project } from "./codeApi";
import { ThreadLog, type Frame, type Turn } from "./threadLog";

interface Snapshot {
  projects: Project[];
  threads: CodeThread[];
  engines: Provider[];
  /** The computer was asked which engines it has. */
  looked: boolean;
  ready: boolean;
  problem: string | null;
  /** The connection dropped. The browser tries again by itself. */
  away: boolean;
  /** What each engine offers in a folder, by `engine|folder`, once it was asked. Null while it is. */
  catalogs: Record<string, Catalog | null>;
  open: { id: string; turns: Turn[]; from: number; ready: boolean } | null;
}

/** What the next new thread starts with: the last choice. */
export interface Choice { project: string; engine: string; model: string | null; effort: string | null; mode: Mode; own_branch: boolean }
const CHOICE = "taskmaster.code.choice.v1";

const byTime = (a: CodeThread, b: CodeThread) => (a.changed < b.changed ? 1 : a.changed > b.changed ? -1 : 0);
export const says = (e: unknown, otherwise: string) => (e instanceof Error && e.message ? e.message : otherwise);
export const complain = (e: unknown, otherwise: string) => store.pushNotice(says(e, otherwise), "error");

/** Asking every engine what it offers takes seconds. What was there last time stands there until then. */
const ENGINES = "taskmaster.code.engines.v1";
function knownEngines(): Provider[] {
  try { return JSON.parse(localStorage.getItem(ENGINES) ?? "[]") as Provider[]; } catch { return []; }
}

class CodeStore {
  private now: Snapshot = { projects: [], threads: [], engines: knownEngines(), looked: false, ready: false, problem: null, away: false, catalogs: {}, open: null };
  private heard = new Set<() => void>();
  private source: EventSource | null = null;
  private log = new ThreadLog();
  private wanted: string | null = null;
  private timer = 0;
  private frame = 0;
  private fetching = false;

  get = () => this.now;
  subscribe = (cb: () => void) => {
    this.heard.add(cb);
    return () => void this.heard.delete(cb);
  };
  private set(next: Partial<Snapshot>) {
    this.now = { ...this.now, ...next };
    for (const cb of this.heard) cb();
  }

  /** Follow a thread and the list. One connection for this page, whatever is open. */
  follow(id: string | null) {
    if (this.source && this.wanted === id) return;
    this.wanted = id;
    this.source?.close();
    this.set({ open: id ? { id, turns: [], from: 0, ready: false } : null });
    this.connect(id);
    if (!this.now.ready) void this.load();
  }

  /** What is on the screen stays there until the first frame of the new line replaces it. */
  private connect(id: string | null) {
    this.log = new ThreadLog();
    const source = new EventSource(streamUrl(id));
    this.source = source;
    source.onmessage = (e) => this.source === source && this.hear(JSON.parse(e.data as string) as Frame);
    source.onopen = () => this.now.away && this.set({ away: false });
    source.onerror = () => {
      if (this.source !== source) return;
      this.set({ away: true });
      // Closed for good, as after a restart with a new token: ask again a little later.
      if (source.readyState === EventSource.CLOSED) {
        this.source = null;
        window.setTimeout(() => this.source === null && this.wanted === id && this.heard.size && this.follow(id), 2500);
      }
    };
  }

  leave() {
    window.clearTimeout(this.sleep);
    this.source?.close();
    this.source = null;
    this.wanted = null;
    this.log = new ThreadLog();
    this.now = { ...this.now, open: null };
  }

  async load() {
    if (this.fetching) return;
    this.fetching = true;
    try {
      const { projects, threads } = await code.overview();
      this.set({ projects, threads: threads.map((t) => this.newer(t)).sort(byTime), ready: true, problem: null });
    } catch (e) {
      this.set({ problem: says(e, "Your projects could not be read.") });
    } finally {
      this.fetching = false;
    }
    if (!this.now.looked) code.providers().then((all) => {
      const engines = all.filter((p) => p.installed);
      this.set({ engines, looked: true });
      try { localStorage.setItem(ENGINES, JSON.stringify(engines)); } catch { /* A private window forgets. */ }
    }, () => this.set({ looked: true }));
  }

  /** Ask an engine what it offers, once. It has to start for that, so only when somebody is about to need it. */
  ask(engine: string, root: string | null) {
    const key = `${engine}|${root}`;
    if (!engine || !root || key in this.now.catalogs) return;
    this.set({ catalogs: { ...this.now.catalogs, [key]: null } });
    code.engine(engine, root).then((c) => this.set({ catalogs: { ...this.now.catalogs, [key]: c } }), () => {
      const { [key]: _, ...rest } = this.now.catalogs;
      this.set({ catalogs: rest });
    });
  }

  /** Nobody can see the page: let go of the line, so that the daemon knows to call the person over. */
  private sleep = 0;
  seen(yes: boolean) {
    window.clearTimeout(this.sleep);
    if (!yes) {
      this.sleep = window.setTimeout(() => {
        this.source?.close();
        this.source = null;
      }, 4000);
    } else if (!this.source && this.wanted) {
      this.connect(this.wanted);
    }
  }

  private hear(frame: Frame) {
    if (frame.threads) this.set({ threads: frame.threads.sort(byTime) });
    if (frame.gone) this.set({ threads: this.now.threads.filter((t) => t.id !== frame.gone) });
    if (frame.thread) this.put(frame.thread);
    if (this.log.take(frame)) this.soon(Boolean(frame.all));
  }

  /** The answer to a request may come after the news of what it set off. The newer one stays. */
  private newer(thread: CodeThread): CodeThread {
    const known = this.now.threads.find((t) => t.id === thread.id);
    return known && known.rev > thread.rev ? known : thread;
  }

  put(thread: CodeThread) {
    if (this.newer(thread) !== thread) return;
    const rest = this.now.threads.filter((t) => t.id !== thread.id);
    this.set({ threads: [thread, ...rest].sort(byTime) });
    if (!this.now.projects.some((p) => p.path === thread.project)) void this.load();
  }

  private soon(now: boolean) {
    if (now) return this.draw();
    if (this.frame || this.timer) return;
    // A hidden page gets no frames, and still has to keep up.
    if (document.hidden) this.timer = window.setTimeout(this.draw, 400);
    else this.frame = requestAnimationFrame(this.draw);
  }

  private draw = () => {
    cancelAnimationFrame(this.frame);
    window.clearTimeout(this.timer);
    this.frame = this.timer = 0;
    if (!this.wanted) return;
    this.log.settle();
    this.set({ open: { id: this.wanted, turns: this.log.turns, from: this.log.from, ready: true } });
  };

  async older(): Promise<void> {
    const id = this.wanted;
    const from = this.log.from;
    if (!id || !from) return;
    const page = await code.older(id, from);
    if (this.wanted !== id) return;
    this.log.older(page.from, page.entries);
    this.draw();
  }
}

/** What can be done in the open thread, for the palette. The thread's room says so while it is there. */
export interface Deed { id: string; label: string; hint: string; run: () => void }
let deeds: () => Deed[] = () => [];
export const offerDeeds = (now: () => Deed[]) => { deeds = now; return () => { if (deeds === now) deeds = () => []; }; };
export const deedsHere = () => deeds();

export const codeStore = new CodeStore();
if (typeof document !== "undefined") {
  // Frames stop with the page, and the last one asked for may never come.
  document.addEventListener("visibilitychange", () => {
    codeStore.seen(!document.hidden);
    if (codeStore.get().open?.ready) codeStore["draw"]();
  });
}

export function useCode<T>(pick: (s: Snapshot) => T): T {
  return useSyncExternalStore(codeStore.subscribe, () => pick(codeStore.get()));
}

export function readChoice(): Partial<Choice> {
  try {
    return JSON.parse(localStorage.getItem(CHOICE) ?? "{}") as Partial<Choice>;
  } catch {
    return {};
  }
}
export function keepChoice(choice: Partial<Choice>) {
  try {
    localStorage.setItem(CHOICE, JSON.stringify({ ...readChoice(), ...choice }));
  } catch {
    // A private window forgets.
  }
}
