import { useCallback, useEffect, useRef, useState } from "react";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import { host } from "./embedded";
import { botOf } from "./model";

/** Small things kept between visits. Without storage they last for this visit. */
export function recall<T>(key: string): T | undefined {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null") ?? undefined;
  } catch {
    return undefined;
  }
}
export function keep(key: string, value: unknown) {
  try {
    if (value === undefined) localStorage.removeItem(key);
    else localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Full or not allowed. Nothing depends on it.
  }
}

const CHATS = "tm.phone.chats.";
const QUEUE = "tm.phone.queue.";
const SEEN = "tm.phone.seen.";
const TURNS = 60;

// Words are kept only inside the app, where no other page can read them, and only for computers it still knows.
if (host) {
  try {
    const known = new Set(host.hosts.map((h) => h.id));
    for (const key of Object.keys(localStorage)) {
      const own = [CHATS, QUEUE, SEEN].find((p) => key.startsWith(p));
      if (own && !known.has(key.slice(own.length))) localStorage.removeItem(key);
    }
  } catch {
    // No storage, nothing to clear.
  }
}

export interface LastSeen { name: string; seen: number; sessions: ComputerSessionSummary[] }
export const lastChats = (id: string) => (host ? recall<LastSeen>(CHATS + id) : undefined);
export const keepChats = (id: string, last: LastSeen | undefined) => {
  if (host) keep(CHATS + id, last && { ...last, sessions: last.sessions.slice(0, TURNS) });
};

/** Something asked while the computer could not be reached. */
export interface Queued { id: string; bot: string; text: string; /** Asked in a new chat. */ fresh?: boolean; state: "waits" | "going" | "unsure" }

/** Holds what was asked until the computer is back, and then sends it, one at a time and each one once. */
export function useQueue(id: string, online: boolean, deliver: (item: Queued) => Promise<unknown>) {
  const [list, setList] = useState<Queued[]>(() =>
    // One that was on its way when the app closed may have arrived. The person decides about it.
    ((host && recall<Queued[]>(QUEUE + id)) || []).map((q) => (q.state === "going" ? { ...q, state: "unsure" } : q)));
  const change = useCallback((next: (was: Queued[]) => Queued[]) => setList((was) => {
    const now = next(was);
    if (host) keep(QUEUE + id, now.length ? now : undefined);
    return now;
  }), [id]);
  const send = useRef(deliver);
  send.current = deliver;
  const next = list.some((q) => q.state === "going") ? undefined : list.find((q) => q.state === "waits");
  useEffect(() => {
    if (!online || !next) return;
    change((was) => was.map((q) => (q.id === next.id ? { ...q, state: "going" } : q)));
    void send.current(next).then(
      () => change((was) => was.filter((q) => q.id !== next.id)),
      () => change((was) => was.map((q) => (q.id === next.id ? { ...q, state: "unsure" } : q))),
    );
  }, [online, next?.id, change]);
  /** More words for a bot that already has some waiting go with them, as one request. */
  const add = useCallback((bot: string, text: string, fresh?: boolean) => change((was) => {
    const at = was.find((q) => q.bot === bot && q.state === "waits");
    return at ? was.map((q) => (q === at ? { ...q, text: q.text + "\n\n" + text } : q))
      : [...was, { id: Date.now().toString(36) + was.length, bot, text, fresh, state: "waits" }];
  }), [change]);
  const drop = useCallback((item: string) => change((was) => was.filter((q) => q.id !== item)), [change]);
  const again = useCallback((item: string) => change((was) => was.map((q) => (q.id === item ? { ...q, state: "waits" } : q))), [change]);
  return { list, add, drop, again };
}

/** Which bots have an answer nobody has looked at on this phone. Bots × one lookup per change of the list. */
export function useUnread(id: string, latest: Map<string, ComputerSessionSummary>, looking: string | undefined, ready: boolean) {
  const [seen, setSeen] = useState<Record<string, string> | undefined>(() => recall(SEEN + id));
  useEffect(() => {
    if (!ready) return;
    const over = (s?: ComputerSessionSummary) => s && s.status !== "running" && s.status !== "needs_human";
    setSeen((was) => {
      const now = { ...was };
      // The first time, everything that is there counts as read.
      for (const [bot, s] of latest) if (over(s) && (!was || bot === looking)) now[bot] = s.id;
      if (was && JSON.stringify(now) === JSON.stringify(was)) return was;
      keep(SEEN + id, now);
      return now;
    });
  }, [id, latest, looking, ready]);
  const unread = new Set<string>();
  if (seen) for (const [bot, s] of latest) if ((s.status === "done" || s.status === "failed") && seen[bot] !== s.id && bot !== looking) unread.add(bot);
  return unread;
}

/** The turn of a bot that ended since the last look, when nobody is in its chat. */
export function useEnded(sessions: ComputerSessionSummary[], looking: string | undefined, tell: (s: ComputerSessionSummary) => void) {
  const before = useRef<Map<string, string> | undefined>(undefined);
  const say = useRef(tell);
  say.current = tell;
  useEffect(() => {
    const was = before.current;
    before.current = new Map(sessions.map((s) => [s.id, s.status]));
    const ended = was && sessions.find((s) => was.get(s.id) === "running" && (s.status === "done" || s.status === "failed") && botOf(s) !== looking);
    if (ended) say.current(ended);
  }, [sessions, looking]);
}
