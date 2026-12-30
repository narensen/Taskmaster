import type { Bot, BotCard, ComputerRoutine, ComputerSessionSummary } from "../../api";
import { followUpTitle, formatElapsed, formatLimitReset, formatNextTime, formatClock, isNonUserSession, nonUserSessionLabel, plainPreview } from "./humanize";
import { deepEqual, reconcileByKey, sameRefList } from "./structural";
import type { BotMoodState, ComputerWait, DayMark, NeedItem, StoreState } from "./types";
import { isOpenWait } from "./waitsApi";

export const DEFAULT_BOT_ID = "taskmaster-pa";

const EMPTY_SESSIONS: ComputerSessionSummary[] = [];
const EMPTY_ROUTINES: ComputerRoutine[] = [];
const EMPTY_NEEDS: NeedItem[] = [];

export function normalizeBotId(botId?: string | null): string {
  return botId?.trim() || DEFAULT_BOT_ID;
}

const botMapCache = new WeakMap<Bot[], Map<string, Bot>>();

export function selectBotMap(bots: Bot[]): Map<string, Bot> {
  const hit = botMapCache.get(bots);
  if (hit) return hit;
  const map = new Map<string, Bot>();
  for (const bot of bots) map.set(bot.id, bot);
  botMapCache.set(bots, map);
  return map;
}

/** Never returns a raw bot id. If a bot was deleted, returns "Deleted bot". */
export function selectBotName(botMap: Map<string, Bot>, botId: string | null | undefined, botsReady: boolean): string {
  const id = normalizeBotId(botId);
  const bot = botMap.get(id);
  if (bot?.name?.trim()) return bot.name.trim();
  if (!botsReady && id === DEFAULT_BOT_ID) return "Taskmaster";
  return "Deleted bot";
}

function isOpenAskCard(card: BotCard): boolean {
  return card.status === "open" && card.kind !== "result" && card.kind !== "team";
}

function sameNeedItem(a: NeedItem, b: NeedItem): boolean {
  if (a === b) return true;
  if (
    a.kind !== b.kind ||
    a.key !== b.key ||
    a.botId !== b.botId ||
    a.sessionId !== b.sessionId ||
    a.createdAt !== b.createdAt
  ) {
    return false;
  }
  if (a.kind === "card" && b.kind === "card") {
    return a.card === b.card || deepEqual(a.card, b.card);
  }
  if (a.kind === "handoff" && b.kind === "handoff") {
    return (
      a.session === b.session &&
      a.fullSession === b.fullSession &&
      (a.handoff === b.handoff || deepEqual(a.handoff, b.handoff))
    );
  }
  if (a.kind === "limit" && b.kind === "limit") {
    return a.session === b.session && a.fullSession === b.fullSession;
  }
  return false;
}

const stateNeedsVersion = new WeakMap<StoreState, number>();

/** Stamp a store state with a needsVersion that only increments when sessions/cards/status/handoff/limit change. */
export function markNeedsVersion(state: StoreState, version: number): void {
  stateNeedsVersion.set(state, version);
}

let cachedNeedsInputs: {
  needsVersion: number | undefined;
  sessions: StoreState["sessions"];
  sessionDetails: StoreState["sessionDetails"];
  inboxCards: StoreState["inboxCards"];
  cardsByBot: StoreState["cardsByBot"];
  result: NeedItem[];
} | null = null;

/**
 * Single source of truth for all open asks across bots.
 * Memoized by needsVersion (so routine streaming steps/activity updates stay O(1) cached)
 * with reference fallback for synthetic test states, and reconciled by item key so React 19
 * `useSyncExternalStore` keeps the same array reference whenever open asks did not change.
 * Frequency x cardinality: store updates that touch needs-relevant data x total sessions + cards.
 */
export function selectNeeds(state: StoreState): NeedItem[] {
  const needsVersion = stateNeedsVersion.get(state);
  if (cachedNeedsInputs) {
    if (needsVersion !== undefined && cachedNeedsInputs.needsVersion === needsVersion) {
      return cachedNeedsInputs.result;
    }
    if (
      needsVersion === undefined &&
      cachedNeedsInputs.needsVersion === undefined &&
      cachedNeedsInputs.sessions === state.sessions &&
      cachedNeedsInputs.sessionDetails === state.sessionDetails &&
      cachedNeedsInputs.inboxCards === state.inboxCards &&
      cachedNeedsInputs.cardsByBot === state.cardsByBot
    ) {
      return cachedNeedsInputs.result;
    }
  }
  const items: NeedItem[] = [];
  const seen = new Set<string>();

  for (const session of state.sessions) {
    const full = state.sessionDetails[session.id];
    const botId = normalizeBotId(session.bot_id);
    const status = full?.status ?? session.status;
    const handoff = full?.handoff ?? session.handoff ?? null;
    if (status === "needs_human" && handoff) {
      const key = `handoff:${session.id}`;
      if (!seen.has(key)) {
        seen.add(key);
        items.push({
          kind: "handoff",
          key,
          botId,
          sessionId: session.id,
          createdAt: session.created_at,
          handoff,
          session,
          fullSession: full,
        });
      }
    } else if (status === "paused" && (full?.limit ?? session.limit)) {
      const key = `limit:${session.id}`;
      if (!seen.has(key)) {
        seen.add(key);
        items.push({
          kind: "limit",
          key,
          botId,
          sessionId: session.id,
          createdAt: session.created_at,
          session,
          fullSession: full,
        });
      }
    }
  }

  const pushCard = (card: BotCard) => {
    if (!isOpenAskCard(card)) return;
    const botId = normalizeBotId(card.bot_id);
    const key = `card:${botId}:${card.id}`;
    if (seen.has(key)) return;
    seen.add(key);
    items.push({
      kind: "card",
      key,
      botId,
      sessionId: card.session_id ?? null,
      createdAt: card.created_at,
      card,
    });
  };

  for (const card of state.inboxCards) pushCard(card);
  for (const list of Object.values(state.cardsByBot)) {
    for (const card of list) pushCard(card);
  }

  items.sort((a, b) => b.createdAt - a.createdAt || a.key.localeCompare(b.key));
  const prevResult = cachedNeedsInputs?.result ?? EMPTY_NEEDS;
  const result = reconcileByKey(prevResult, items, (item) => item.key, sameNeedItem);
  cachedNeedsInputs = {
    needsVersion,
    sessions: state.sessions,
    sessionDetails: state.sessionDetails,
    inboxCards: state.inboxCards,
    cardsByBot: state.cardsByBot,
    result,
  };
  return result;
}

export function selectNeedsCount(state: StoreState): number {
  return selectNeeds(state).length;
}

const needsByBotCache = new WeakMap<NeedItem[], Map<string, NeedItem[]>>();
let lastNeedsByBot: Map<string, NeedItem[]> | null = null;

export function selectNeedsByBot(state: StoreState): Map<string, NeedItem[]> {
  const needs = selectNeeds(state);
  const hit = needsByBotCache.get(needs);
  if (hit) return hit;
  const map = new Map<string, NeedItem[]>();
  for (const n of needs) {
    const bucket = map.get(n.botId);
    if (bucket) bucket.push(n);
    else map.set(n.botId, [n]);
  }
  if (lastNeedsByBot) {
    for (const [id, list] of map) {
      const prev = lastNeedsByBot.get(id);
      if (sameRefList(prev, list)) map.set(id, prev!);
    }
  }
  needsByBotCache.set(needs, map);
  lastNeedsByBot = map;
  return map;
}

const sessionsByBotCache = new WeakMap<ComputerSessionSummary[], Map<string, ComputerSessionSummary[]>>();
let lastSessionsByBot: Map<string, ComputerSessionSummary[]> | null = null;

/**
 * Index sessions by bot id once per sessions array (O(N log N)) and reuse unchanged per-bot buckets.
 * Frequency x cardinality: once per sessions array change x total sessions; O(1) on cache hits.
 */
export function indexSessionsByBot(sessions: ComputerSessionSummary[]): Map<string, ComputerSessionSummary[]> {
  const hit = sessionsByBotCache.get(sessions);
  if (hit) return hit;
  const map = new Map<string, ComputerSessionSummary[]>();
  for (const s of sessions) {
    const id = normalizeBotId(s.bot_id);
    const bucket = map.get(id);
    if (bucket) bucket.push(s);
    else map.set(id, [s]);
  }
  for (const [id, list] of map) {
    list.sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id));
    const prev = lastSessionsByBot?.get(id);
    if (sameRefList(prev, list)) map.set(id, prev!);
  }
  sessionsByBotCache.set(sessions, map);
  lastSessionsByBot = map;
  return map;
}

const routinesByBotCache = new WeakMap<ComputerRoutine[], Map<string, ComputerRoutine[]>>();
let lastRoutinesByBot: Map<string, ComputerRoutine[]> | null = null;

export function indexRoutinesByBot(routines: ComputerRoutine[]): Map<string, ComputerRoutine[]> {
  const hit = routinesByBotCache.get(routines);
  if (hit) return hit;
  const map = new Map<string, ComputerRoutine[]>();
  for (const r of routines) {
    const id = normalizeBotId(r.bot_id);
    const bucket = map.get(id);
    if (bucket) bucket.push(r);
    else map.set(id, [r]);
  }
  if (lastRoutinesByBot) {
    for (const [id, list] of map) {
      const prev = lastRoutinesByBot.get(id);
      if (sameRefList(prev, list)) map.set(id, prev!);
    }
  }
  routinesByBotCache.set(routines, map);
  lastRoutinesByBot = map;
  return map;
}

const waitsByBotCache = new WeakMap<ComputerWait[], Map<string, ComputerWait[]>>();
let lastWaitsByBot: Map<string, ComputerWait[]> | null = null;

export function indexWaitsByBot(waits: ComputerWait[]): Map<string, ComputerWait[]> {
  const hit = waitsByBotCache.get(waits);
  if (hit) return hit;
  const map = new Map<string, ComputerWait[]>();
  for (const w of waits) {
    const id = normalizeBotId(w.bot_id);
    const bucket = map.get(id);
    if (bucket) bucket.push(w);
    else map.set(id, [w]);
  }
  if (lastWaitsByBot) {
    for (const [id, list] of map) {
      const prev = lastWaitsByBot.get(id);
      if (sameRefList(prev, list)) map.set(id, prev!);
    }
  }
  waitsByBotCache.set(waits, map);
  lastWaitsByBot = map;
  return map;
}

const activeRoutinesCache = new WeakMap<ComputerRoutine[], number>();
const openWaitsCountCache = new WeakMap<ComputerWait[], number>();

export function selectActivePromisesCount(state: StoreState): number {
  let routinesCount = activeRoutinesCache.get(state.routines);
  if (routinesCount === undefined) {
    routinesCount = 0;
    for (const r of state.routines) {
      if (r.enabled && !r.watch?.backoff?.paused_reason) routinesCount++;
    }
    activeRoutinesCache.set(state.routines, routinesCount);
  }
  let waitsCount = openWaitsCountCache.get(state.waits);
  if (waitsCount === undefined) {
    waitsCount = 0;
    for (const w of state.waits) {
      if (isOpenWait(w)) waitsCount++;
    }
    openWaitsCountCache.set(state.waits, waitsCount);
  }
  return routinesCount + waitsCount;
}

export function nextScheduledRoutine(routines: ComputerRoutine[]): ComputerRoutine | null {
  let best: ComputerRoutine | null = null;
  let bestTs = Infinity;
  for (const r of routines) {
    if (!r.enabled || r.watch?.backoff?.paused_reason || !r.next_run_at) continue;
    const ts = Date.parse(r.next_run_at);
    if (Number.isNaN(ts)) continue;
    if (ts < bestTs) {
      bestTs = ts;
      best = r;
    }
  }
  return best;
}

function resolveNonRunningStatus(
  sessions: ComputerSessionSummary[],
  routines: ComputerRoutine[],
  needsForBot: NeedItem[],
  details?: Record<string, { status: string; limit?: { reset?: string | null; retry_at_unix?: number | null } | null }>,
): { state: BotMoodState; line: string } {
  if (needsForBot.length > 0) {
    const limitNeed = needsForBot.find((n) => n.kind === "limit");
    if (limitNeed && limitNeed.kind === "limit") {
      const reset = formatLimitReset(limitNeed.fullSession?.limit ?? limitNeed.session.limit);
      return {
        state: "waiting",
        line: reset ? `Paused until ${reset}` : "Waiting for you",
      };
    }
    return { state: "waiting", line: "Waiting for you" };
  }

  // A catch-up reports on the work. It is not work, so it never hides how the last job went.
  const latest = sessions.findLast((s) => s.origin !== "checkin");
  const latestStatus = latest ? (details?.[latest.id]?.status ?? latest.status) : null;
  if (latest && latestStatus === "interrupted") {
    return {
      state: "stopped",
      line: "Interrupted — ready to carry on",
    };
  }
  if (latest && (latestStatus === "failed" || latestStatus === "cancelled")) {
    return {
      state: "stopped",
      line: latestStatus === "failed" ? "Stopped — needs a look" : "Stopped",
    };
  }

  const upcoming = nextScheduledRoutine(routines);
  if (upcoming && upcoming.next_run_at) {
    const when = formatNextTime(upcoming.next_run_at);
    if (upcoming.follow_up) {
      return { state: "asleep", line: `Waiting for ${upcoming.follow_up.who?.trim() || "a reply"}, looks again ${when}` };
    }
    const label = upcoming.name?.trim() || "scheduled check";
    return { state: "asleep", line: `Next: ${label} ${when}` };
  }

  return { state: "rest", line: "Ready" };
}

/** True character state and one plain status sentence for a bot's room head and rail row. */
export function selectBotStatus(
  sessions: ComputerSessionSummary[],
  routines: ComputerRoutine[],
  needsForBot: NeedItem[],
  nowSec: number,
  details?: Record<string, { status: string; limit?: { reset?: string | null; retry_at_unix?: number | null } | null }>,
): { state: BotMoodState; line: string } {
  const running = sessions.findLast((s) => (details?.[s.id]?.status ?? s.status) === "running");

  if (running) {
    const elapsed = formatElapsed(nowSec - running.created_at);
    return { state: "working", line: `Working for ${elapsed}` };
  }

  return resolveNonRunningStatus(sessions, routines, needsForBot, details);
}

export interface BotRailStatus {
  state: BotMoodState;
  /** Static status line when not working; empty while working because elapsed time ticks in its own leaf. */
  line: string;
  /** Unix start seconds for the running session, or null when not working. */
  runningStartedAt: number | null;
}

interface BotRailStatusEntry {
  sessions: ComputerSessionSummary[];
  routines: ComputerRoutine[];
  needs: NeedItem[];
  runningId: string | null;
  runningStartedAt: number | null;
  latestId: string | null;
  latestStatus: string | null;
  dayKey: number;
  result: BotRailStatus;
}

const botRailStatusCache = new Map<string, BotRailStatusEntry>();
let lastPrunedBots: Bot[] | null = null;

/**
 * Stable per-bot status snapshot for one rail row.
 * Memoized by per-bot inputs before calling resolveNonRunningStatus / nextScheduledRoutine / formatNextTime.
 * Frequency x cardinality: store notifications x visible rail bots (~12); O(1) on cache hits.
 */
export function selectBotRailStatus(state: StoreState, botId: string): BotRailStatus {
  if (state.bots !== lastPrunedBots && state.bots.length > 0) {
    lastPrunedBots = state.bots;
    const botMap = selectBotMap(state.bots);
    for (const key of botRailStatusCache.keys()) {
      if (key !== DEFAULT_BOT_ID && !botMap.has(key)) {
        botRailStatusCache.delete(key);
      }
    }
  }

  const id = normalizeBotId(botId);
  const botSessions = indexSessionsByBot(state.sessions).get(id) ?? EMPTY_SESSIONS;
  const running = botSessions.findLast((s) => (state.sessionDetails[s.id]?.status ?? s.status) === "running");
  const prev = botRailStatusCache.get(id);

  if (running) {
    if (prev && prev.runningId === running.id && prev.runningStartedAt === running.created_at) {
      prev.sessions = botSessions;
      return prev.result;
    }
    const result: BotRailStatus =
      prev && prev.result.state === "working" && prev.result.line === "" && prev.result.runningStartedAt === running.created_at
        ? prev.result
        : { state: "working", line: "", runningStartedAt: running.created_at };
    botRailStatusCache.set(id, {
      sessions: botSessions,
      routines: prev?.routines ?? EMPTY_ROUTINES,
      needs: prev?.needs ?? EMPTY_NEEDS,
      runningId: running.id,
      runningStartedAt: running.created_at,
      latestId: null,
      latestStatus: null,
      dayKey: 0,
      result,
    });
    return result;
  }

  const botRoutines = indexRoutinesByBot(state.routines).get(id) ?? EMPTY_ROUTINES;
  const botNeeds = selectNeedsByBot(state).get(id) ?? EMPTY_NEEDS;
  const latest = botSessions.findLast((s) => s.origin !== "checkin");
  const latestId = latest?.id ?? null;
  const latestStatus = latest ? (state.sessionDetails[latest.id]?.status ?? latest.status) : null;
  const dayKey = Math.floor(Date.now() / 86_400_000);

  if (
    prev &&
    prev.runningId === null &&
    prev.sessions === botSessions &&
    prev.routines === botRoutines &&
    prev.needs === botNeeds &&
    prev.latestId === latestId &&
    prev.latestStatus === latestStatus &&
    (prev.result.state !== "asleep" || prev.dayKey === dayKey)
  ) {
    return prev.result;
  }

  const resolved = resolveNonRunningStatus(botSessions, botRoutines, botNeeds, state.sessionDetails);
  const result: BotRailStatus =
    prev &&
    prev.result.state === resolved.state &&
    prev.result.line === resolved.line &&
    prev.result.runningStartedAt === null
      ? prev.result
      : { state: resolved.state, line: resolved.line, runningStartedAt: null };

  botRailStatusCache.set(id, {
    sessions: botSessions,
    routines: botRoutines,
    needs: botNeeds,
    runningId: null,
    runningStartedAt: null,
    latestId,
    latestStatus,
    dayKey,
    result,
  });
  return result;
}

/** Day line marks for one bot: finished work today (left) and upcoming promises with times (right). */
export function selectDayLine(
  sessions: ComputerSessionSummary[],
  routines: ComputerRoutine[],
  nowMs: number,
): { past: DayMark[]; future: DayMark[] } {
  const startOfDay = new Date(nowMs);
  startOfDay.setHours(0, 0, 0, 0);
  const startMs = startOfDay.getTime();

  const past: DayMark[] = [];
  for (const s of sessions) {
    if (s.status === "running" || s.status === "needs_human" || s.status === "paused") continue;
    if (s.origin === "checkin") continue;
    const ms = (s.finished_at ?? s.created_at) * 1000;
    if (ms < startMs || ms > nowMs + 60_000) continue;
    const title = isNonUserSession(s)
      ? nonUserSessionLabel(s)
      : plainPreview(s.task || "Conversation", 64) || "Conversation";
    const status = s.status === "failed" ? "failed" : s.status === "cancelled" || s.status === "interrupted" ? "stopped" : "done";
    past.push({
      id: `past:${s.id}`,
      side: "past",
      atMs: ms,
      timeLabel: formatClock(ms),
      title,
      detail:
        status === "done"
          ? `Finished at ${formatClock(ms)}`
          : status === "failed"
            ? `Stopped at ${formatClock(ms)}`
            : s.status === "interrupted"
              ? `Interrupted at ${formatClock(ms)}`
              : `Cancelled at ${formatClock(ms)}`,
      status,
      sessionId: s.id,
    });
  }
  past.sort((a, b) => a.atMs - b.atMs);

  const future: DayMark[] = [];
  for (const r of routines) {
    if (!r.enabled || r.watch?.backoff?.paused_reason || !r.next_run_at) continue;
    const ms = Date.parse(r.next_run_at);
    if (Number.isNaN(ms)) continue;
    future.push({
      id: `future:${r.id}`,
      side: "future",
      atMs: ms,
      timeLabel: formatNextTime(r.next_run_at).replace(/^at /, ""),
      title: r.follow_up ? followUpTitle(r.follow_up) : r.name?.trim() || "Scheduled promise",
      detail: `${r.follow_up ? "Looks again" : "Next"} ${formatNextTime(r.next_run_at)}`,
      status: "scheduled",
      routineId: r.id,
    });
  }
  future.sort((a, b) => a.atMs - b.atMs);

  return { past: past.slice(-12), future: future.slice(0, 8) };
}
