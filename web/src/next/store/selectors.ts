import type { Bot, BotCard, ComputerRoutine, ComputerSessionSummary } from "../../api";
import { followUpTitle, formatElapsed, formatLimitReset, formatNextTime, formatClock, isNonUserSession, nonUserSessionLabel } from "./humanize";
import type { BotMoodState, DayMark, NeedItem, StoreState } from "./types";

export const DEFAULT_BOT_ID = "taskmaster-pa";

export function normalizeBotId(botId?: string | null): string {
  return botId?.trim() || DEFAULT_BOT_ID;
}

export function selectBotMap(bots: Bot[]): Map<string, Bot> {
  const map = new Map<string, Bot>();
  for (const bot of bots) map.set(bot.id, bot);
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

let cachedNeedsInputs: {
  sessions: StoreState["sessions"];
  sessionDetails: StoreState["sessionDetails"];
  inboxCards: StoreState["inboxCards"];
  cardsByBot: StoreState["cardsByBot"];
  result: NeedItem[];
} | null = null;

/**
 * Single source of truth for all open asks across bots.
 * Memoized by input references so React 19 `useSyncExternalStore` stays referentially stable
 * and both the Rail counter and `/needs` read this exact list.
 */
export function selectNeeds(state: StoreState): NeedItem[] {
  if (
    cachedNeedsInputs &&
    cachedNeedsInputs.sessions === state.sessions &&
    cachedNeedsInputs.sessionDetails === state.sessionDetails &&
    cachedNeedsInputs.inboxCards === state.inboxCards &&
    cachedNeedsInputs.cardsByBot === state.cardsByBot
  ) {
    return cachedNeedsInputs.result;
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
  cachedNeedsInputs = {
    sessions: state.sessions,
    sessionDetails: state.sessionDetails,
    inboxCards: state.inboxCards,
    cardsByBot: state.cardsByBot,
    result: items,
  };
  return items;
}

/** Index sessions by bot id once (O(N)) rather than filtering per bot row. */
export function indexSessionsByBot(sessions: ComputerSessionSummary[]): Map<string, ComputerSessionSummary[]> {
  const map = new Map<string, ComputerSessionSummary[]>();
  for (const s of sessions) {
    const id = normalizeBotId(s.bot_id);
    const bucket = map.get(id);
    if (bucket) bucket.push(s);
    else map.set(id, [s]);
  }
  for (const list of map.values()) {
    list.sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id));
  }
  return map;
}

export function indexRoutinesByBot(routines: ComputerRoutine[]): Map<string, ComputerRoutine[]> {
  const map = new Map<string, ComputerRoutine[]>();
  for (const r of routines) {
    const id = normalizeBotId(r.bot_id);
    const bucket = map.get(id);
    if (bucket) bucket.push(r);
    else map.set(id, [r]);
  }
  return map;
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

/** True character state and one plain status sentence for a bot's room head and rail row. */
export function selectBotStatus(
  sessions: ComputerSessionSummary[],
  routines: ComputerRoutine[],
  needsForBot: NeedItem[],
  nowSec: number,
  details?: Record<string, { status: string; limit?: { reset?: string | null; retry_at_unix?: number | null } | null }>,
): { state: BotMoodState; line: string } {
  // A catch-up reports on the work. It is not work, so it never hides how the last job went.
  const latest = sessions.findLast((s) => s.origin !== "checkin");
  const running = [...sessions].reverse().find((s) => (details?.[s.id]?.status ?? s.status) === "running");

  if (running) {
    const elapsed = formatElapsed(nowSec - running.created_at);
    return { state: "working", line: `Working for ${elapsed}` };
  }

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

  const latestStatus = latest ? (details?.[latest.id]?.status ?? latest.status) : null;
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

  if (latest && latestStatus === "done") {
    return { state: "rest", line: "Ready" };
  }
  return { state: "rest", line: "Ready" };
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
      : (s.task || "Conversation").trim().slice(0, 64);
    const status = s.status === "failed" ? "failed" : s.status === "cancelled" ? "stopped" : "done";
    past.push({
      id: `past:${s.id}`,
      side: "past",
      atMs: ms,
      timeLabel: formatClock(ms),
      title,
      detail: status === "done" ? `Finished at ${formatClock(ms)}` : status === "failed" ? `Stopped at ${formatClock(ms)}` : `Cancelled at ${formatClock(ms)}`,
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
