import { useCallback, useRef, useSyncExternalStore } from "react";
import type { BotCard, ComputerRoutine, ComputerSession, ComputerSessionSummary } from "../../api";
import { store } from "../store/clientStore";
import { isBotFirst, nonUserSessionLabel, plainPreview } from "../store/humanize";
import {
  indexRoutinesByBot,
  indexSessionsByBot,
  indexWaitsByBot,
  normalizeBotId,
  selectBotStatus,
  selectDayLine,
  selectNeedsByBot,
} from "../store/selectors";
import type { BotMoodState, ComputerWait, DayMark, NeedItem, QueuedMessage, ScreenFrame, StoreState } from "../store/types";
import { isOpenWait } from "../store/waitsApi";

export const EMPTY_SESSIONS: ComputerSessionSummary[] = [];
export const EMPTY_ROUTINES: ComputerRoutine[] = [];
export const EMPTY_CARDS: BotCard[] = [];
export const EMPTY_NEEDS: NeedItem[] = [];
export const EMPTY_STRINGS: string[] = [];
export const EMPTY_WAITS: ComputerWait[] = [];
export const EMPTY_QUEUED: QueuedMessage[] = [];

// WeakMap indexes are built at most once per store array reference (store updates ~6x/s during
// 4-bot streaming) so each mounted TurnItem lookup stays O(1).
const sessionByIdCache = new WeakMap<ComputerSessionSummary[], Map<string, ComputerSessionSummary>>();
const sessionsByBotCache = new WeakMap<ComputerSessionSummary[], Map<string, ComputerSessionSummary[]>>();
const routinesByBotCache = new WeakMap<ComputerRoutine[], Map<string, ComputerRoutine[]>>();
const openCardsBySessionCache = new WeakMap<BotCard[], Map<string, BotCard[]>>();

export function getSessionByIdMap(
  sessions: ComputerSessionSummary[],
): Map<string, ComputerSessionSummary> {
  let map = sessionByIdCache.get(sessions);
  if (!map) {
    map = new Map();
    for (const s of sessions) map.set(s.id, s);
    sessionByIdCache.set(sessions, map);
  }
  return map;
}

export function getBotSessions(
  sessions: ComputerSessionSummary[],
  botId: string,
): ComputerSessionSummary[] {
  let map = sessionsByBotCache.get(sessions);
  if (!map) {
    map = indexSessionsByBot(sessions);
    sessionsByBotCache.set(sessions, map);
  }
  return map.get(botId) ?? EMPTY_SESSIONS;
}

export function getBotRoutines(
  routines: ComputerRoutine[],
  botId: string,
): ComputerRoutine[] {
  let map = routinesByBotCache.get(routines);
  if (!map) {
    map = indexRoutinesByBot(routines);
    routinesByBotCache.set(routines, map);
  }
  return map.get(botId) ?? EMPTY_ROUTINES;
}

function getOpenCardsBySessionMap(cards: BotCard[]): Map<string, BotCard[]> {
  let map = openCardsBySessionCache.get(cards);
  if (!map) {
    map = new Map();
    for (const card of cards) {
      if (card.status !== "open" || card.kind === "result" || card.kind === "team") continue;
      if (!card.session_id) continue;
      const list = map.get(card.session_id);
      if (list) list.push(card);
      else map.set(card.session_id, [card]);
    }
    openCardsBySessionCache.set(cards, map);
  }
  return map;
}

export function getSessionCards(cards: BotCard[] | undefined, sessionId: string): BotCard[] {
  if (!cards || cards.length === 0) return EMPTY_CARDS;
  return getOpenCardsBySessionMap(cards).get(sessionId) ?? EMPTY_CARDS;
}

export interface TurnSlice {
  summary: ComputerSessionSummary | undefined;
  detail: ComputerSession | undefined;
  cards: BotCard[];
  retrying: boolean;
}

export function selectTurnSlice(state: StoreState, botId: string, sessionId: string): TurnSlice {
  return {
    summary: getSessionByIdMap(state.sessions).get(sessionId),
    detail: state.sessionDetails[sessionId],
    cards: getSessionCards(state.cardsByBot[botId], sessionId),
    retrying: Boolean(state.busyAction[`retry:${sessionId}`]),
  };
}

export function sameTurnSlice(a: TurnSlice, b: TurnSlice): boolean {
  return (
    a.summary === b.summary &&
    a.detail === b.detail &&
    a.cards === b.cards &&
    a.retrying === b.retrying
  );
}

export function sameRefArray<T>(a: readonly T[], b: readonly T[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export interface RoomTurnListSlice {
  ids: string[];
  hasOlder: boolean;
  totalCount: number;
}

export function selectRoomTurnList(state: StoreState, botId: string): RoomTurnListSlice {
  const botSessions = getBotSessions(state.sessions, botId);
  const loadedCount = state.loadedCountByBot[botId] ?? 16;
  const start = Math.max(0, botSessions.length - loadedCount);
  const ids =
    start === 0 && botSessions.length === 0
      ? EMPTY_STRINGS
      : botSessions.slice(start).map((s) => s.id);
  return {
    ids,
    hasOlder: start > 0,
    totalCount: botSessions.length,
  };
}

export function sameRoomTurnList(a: RoomTurnListSlice, b: RoomTurnListSlice): boolean {
  return a.hasOlder === b.hasOlder && a.totalCount === b.totalCount && sameRefArray(a.ids, b.ids);
}

export interface RoomStatusSlice {
  state: BotMoodState;
  line: string;
  runningSessionId: string | null;
  runningCreatedAt: number | null;
}

export function selectRoomStatus(state: StoreState, botId: string): RoomStatusSlice {
  const botSessions = getBotSessions(state.sessions, botId);
  for (let i = botSessions.length - 1; i >= 0; i--) {
    const s = botSessions[i]!;
    if ((state.sessionDetails[s.id]?.status ?? s.status) === "running") {
      return {
        state: "working",
        line: "",
        runningSessionId: s.id,
        runningCreatedAt: s.created_at,
      };
    }
  }
  const botRoutines = getBotRoutines(state.routines, botId);
  const botNeeds = selectNeedsByBot(state).get(botId) ?? EMPTY_NEEDS;
  const { state: mood, line } = selectBotStatus(botSessions, botRoutines, botNeeds, 0, state.sessionDetails);
  return {
    state: mood,
    line,
    runningSessionId: null,
    runningCreatedAt: null,
  };
}

export function sameRoomStatus(a: RoomStatusSlice, b: RoomStatusSlice): boolean {
  return (
    a.state === b.state &&
    a.line === b.line &&
    a.runningSessionId === b.runningSessionId &&
    a.runningCreatedAt === b.runningCreatedAt
  );
}

function usesScreen(session: ComputerSession): boolean {
  return session.steps.some((s) => /browser_|computer_(act|screen|inspect|macro)/.test(s.tool));
}

export interface RoomWindowSlice {
  activeSessionId: string | null;
  session: ComputerSession | null;
  frame: ScreenFrame | null;
  hasWindowFrame: boolean;
  windowOpen: boolean;
  watchId: string | null;
}

const CLOSED_WINDOW: RoomWindowSlice = {
  activeSessionId: null,
  session: null,
  frame: null,
  hasWindowFrame: false,
  windowOpen: false,
  watchId: null,
};

export function selectRoomWindow(state: StoreState, botId: string): RoomWindowSlice {
  const botSessions = getBotSessions(state.sessions, botId);
  let candidate: ComputerSessionSummary | null = null;
  for (let i = botSessions.length - 1; i >= 0; i--) {
    const s = botSessions[i]!;
    const st = state.sessionDetails[s.id]?.status ?? s.status;
    if (st === "running" || st === "needs_human") {
      candidate = s;
      break;
    }
  }
  if (!candidate) return CLOSED_WINDOW;
  const active = state.sessionDetails[candidate.id] ?? null;
  if (!active) return CLOSED_WINDOW;

  const dismissed = state.windowDismissedFor[botId] === active.id;
  const frame = state.liveScreen?.sessionId === active.id ? state.liveScreen : null;
  const hasWindowFrame = Boolean(frame);
  const windowOpen = Boolean(hasWindowFrame && !dismissed);
  const watchId = !dismissed && usesScreen(active) ? active.id : null;

  if (!windowOpen && !hasWindowFrame && !watchId) return CLOSED_WINDOW;

  return {
    activeSessionId: active.id,
    session: windowOpen ? active : null,
    frame: windowOpen ? frame : null,
    hasWindowFrame,
    windowOpen,
    watchId,
  };
}

export function sameRoomWindow(a: RoomWindowSlice, b: RoomWindowSlice): boolean {
  return (
    a.activeSessionId === b.activeSessionId &&
    a.session === b.session &&
    a.frame === b.frame &&
    a.hasWindowFrame === b.hasWindowFrame &&
    a.windowOpen === b.windowOpen &&
    a.watchId === b.watchId
  );
}

export interface RoomDayLineSlice {
  past: DayMark[];
  future: DayMark[];
}

function sameMarks(a: readonly DayMark[], b: readonly DayMark[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i]!;
    const y = b[i]!;
    if (
      x.id !== y.id ||
      x.side !== y.side ||
      x.atMs !== y.atMs ||
      x.timeLabel !== y.timeLabel ||
      x.title !== y.title ||
      x.detail !== y.detail ||
      x.status !== y.status ||
      x.sessionId !== y.sessionId ||
      x.routineId !== y.routineId
    ) {
      return false;
    }
  }
  return true;
}

const dayLineCache = new Map<
  string,
  {
    botSessions: ComputerSessionSummary[];
    settledKey: string;
    routines: ComputerRoutine[];
    dayBucket: number;
    value: RoomDayLineSlice;
  }
>();
let lastDayLineBots: StoreState["bots"] | null = null;

function settledSessionsKey(sessions: ComputerSessionSummary[]): string {
  let key = "";
  for (let i = 0; i < sessions.length; i++) {
    const s = sessions[i]!;
    if (s.status === "running" || s.status === "needs_human" || s.status === "paused") continue;
    if (s.origin === "checkin") continue;
    key += `${s.id}:${s.status}:${s.finished_at ?? s.created_at}:${s.title ?? ""}|`;
  }
  return key;
}

export function selectRoomDayLine(state: StoreState, botId: string): RoomDayLineSlice {
  if (state.bots !== lastDayLineBots) {
    lastDayLineBots = state.bots;
    if (state.bots.length > 0 && dayLineCache.size > 0) {
      const live = new Set(state.bots.map((b) => normalizeBotId(b.id)));
      for (const key of dayLineCache.keys()) {
        if (!live.has(key)) dayLineCache.delete(key);
      }
    }
  }
  const botSessions = getBotSessions(state.sessions, botId);
  const botRoutines = getBotRoutines(state.routines, botId);
  const nowMs = Date.now();
  const dayBucket = Math.floor(nowMs / 60_000);
  const cached = dayLineCache.get(botId);
  if (cached && cached.botSessions === botSessions && cached.routines === botRoutines && cached.dayBucket === dayBucket) {
    return cached.value;
  }
  const key = settledSessionsKey(botSessions);
  if (cached && cached.settledKey === key && cached.routines === botRoutines && cached.dayBucket === dayBucket) {
    cached.botSessions = botSessions;
    return cached.value;
  }
  const value = selectDayLine(botSessions, botRoutines, nowMs);
  dayLineCache.set(botId, { botSessions, settledKey: key, routines: botRoutines, dayBucket, value });
  return value;
}

export function sameRoomDayLine(a: RoomDayLineSlice, b: RoomDayLineSlice): boolean {
  return sameMarks(a.past, b.past) && sameMarks(a.future, b.future);
}

/** What stands at the end of the conversation: open cards whose turn is not the last one, or not there at all. */
export function selectTrailingCards(state: StoreState, botId: string, lastId: string | null = null): BotCard[] {
  const raw = state.cardsByBot[botId];
  if (!raw || raw.length === 0) return EMPTY_CARDS;
  const open = raw.filter((c) => c.status === "open" && c.kind !== "result" && c.kind !== "team");
  if (open.length === 0) return EMPTY_CARDS;
  const trailing = open.filter((c) => !c.session_id || c.session_id !== lastId);
  return trailing.length === 0 ? EMPTY_CARDS : trailing;
}

const trailingAsksCache = new WeakMap<ComputerSessionSummary[], Map<string, ComputerSessionSummary[]>>();
const openWaitsCache = new WeakMap<ComputerWait[], ComputerWait[]>();
const queuedByBotCache = new WeakMap<QueuedMessage[], Map<string, QueuedMessage[]>>();
const latestReplyCache = new WeakMap<ComputerSession, { botName: string; value: string }>();

/** A question of a turn that is not the last one would sit far above, so it is asked at the end. */
export function selectTrailingAsks(state: StoreState, botId: string, lastId: string | null): ComputerSessionSummary[] {
  const botSessions = getBotSessions(state.sessions, botId);
  if (botSessions.length === 0) return EMPTY_SESSIONS;
  let byLast = trailingAsksCache.get(botSessions);
  if (!byLast) {
    byLast = new Map();
    trailingAsksCache.set(botSessions, byLast);
  }
  const key = lastId ?? "";
  const hit = byLast.get(key);
  if (hit) return hit;
  const asks = botSessions.filter((s) => s.id !== lastId && s.status === "needs_human" && s.handoff);
  const result = asks.length === 0 ? EMPTY_SESSIONS : asks;
  byLast.set(key, result);
  return result;
}

export function selectRoomOpenWaits(state: StoreState, botId: string): ComputerWait[] {
  const list = indexWaitsByBot(state.waits).get(botId);
  if (!list || list.length === 0) return EMPTY_WAITS;
  const hit = openWaitsCache.get(list);
  if (hit) return hit;
  const open = list.filter(isOpenWait);
  const result = open.length === 0 ? EMPTY_WAITS : open;
  openWaitsCache.set(list, result);
  return result;
}

export function selectRoomQueuedMessages(state: StoreState, botId: string): QueuedMessage[] {
  if (state.queuedMessages.length === 0) return EMPTY_QUEUED;
  let map = queuedByBotCache.get(state.queuedMessages);
  if (!map) {
    map = new Map();
    for (const q of state.queuedMessages) {
      const bucket = map.get(q.botId);
      if (bucket) bucket.push(q);
      else map.set(q.botId, [q]);
    }
    queuedByBotCache.set(state.queuedMessages, map);
  }
  return map.get(botId) ?? EMPTY_QUEUED;
}

export function selectLatestSettledReply(state: StoreState, botId: string, botName: string): string {
  const botSessions = getBotSessions(state.sessions, botId);
  const last = botSessions[botSessions.length - 1];
  if (!last) return "";
  const detail = state.sessionDetails[last.id];
  if (detail?.status === "done" && detail.final_reply) {
    const name = botName || "Bot";
    const hit = latestReplyCache.get(detail);
    if (hit && hit.botName === name) return hit.value;
    const lead = isBotFirst(detail) ? `, ${nonUserSessionLabel(detail)}` : " replied";
    const value = `${name}${lead}: ${plainPreview(detail.final_reply, 180)}`;
    latestReplyCache.set(detail, { botName: name, value });
    return value;
  }
  return "";
}

/**
 * Subscribe to a derived slice of `store` and preserve the previous reference while `equal` holds.
 * 1 mounted room × ~6 store updates/sec during multi-bot streaming; avoids re-renders on unrelated bots.
 */
export function useRoomStore<T>(
  selector: (state: StoreState) => T,
  equal: (a: T, b: T) => boolean,
): T {
  const ref = useRef<{
    state: StoreState | null;
    selector: ((state: StoreState) => T) | null;
    value: T;
  }>({
    state: null,
    selector: null,
    value: undefined as T,
  });

  const getSnapshot = useCallback(() => {
    const state = store.getState();
    if (ref.current.state === state && ref.current.selector === selector) {
      return ref.current.value;
    }
    const next = selector(state);
    if (ref.current.state !== null && equal(ref.current.value, next)) {
      ref.current.state = state;
      ref.current.selector = selector;
      return ref.current.value;
    }
    ref.current.state = state;
    ref.current.selector = selector;
    ref.current.value = next;
    return next;
  }, [selector, equal]);

  return useSyncExternalStore(store.subscribe, getSnapshot);
}

export { normalizeBotId };
