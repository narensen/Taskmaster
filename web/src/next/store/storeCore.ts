import {
  api,
  ApiError,
  daemonReachable,
  type BotCard,
  type BotPage,
  type ComputerSession,
  type ComputerSessionSummary,
  type SessionNotice,
} from "../../api";
import { applyComputerStreamEvent, subscribeComputerStream } from "../../computerStream";
import { fetchComputerSessions, invalidateComputerSessions } from "../../computerSessions";
import { isSilentRun, withoutSilentWord } from "./humanize";
import { DEFAULT_BOT_ID, indexSessionsByBot, markNeedsVersion, normalizeBotId } from "./selectors";
import { deepEqual, reconcileByKey } from "./structural";
import type { QueuedMessage, ScreenFrame, StoreState, StreamSlice } from "./types";
import { fetchComputerWaits, isOpenWait } from "./waitsApi";

export const PAGE_SIZE = 16;
/** The end of the chat of the bots on top of the list, read once after start, so a first visit has its text at hand. */
const AHEAD_BOTS = 8;
const AHEAD_TURNS = 3;
const AHEAD_AFTER_MS = 1500;
export const QUEUED_MESSAGES_KEY = "taskmaster.next.queuedMessages.v1";
const WAITS_POLL_MS = 15_000;
const RECONNECT_FIRST_MS = 1_000;
const RECONNECT_MAX_MS = 15_000;

function readPersistedQueue(): QueuedMessage[] {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(QUEUED_MESSAGES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    const out: QueuedMessage[] = [];
    for (const item of parsed) {
      if (
        item &&
        typeof item === "object" &&
        typeof (item as QueuedMessage).id === "string" &&
        typeof (item as QueuedMessage).botId === "string" &&
        typeof (item as QueuedMessage).text === "string" &&
        (item as QueuedMessage).text.trim()
      ) {
        const q = item as QueuedMessage;
        out.push({
          id: q.id,
          botId: normalizeBotId(q.botId),
          text: q.text,
          attachmentIds: Array.isArray(q.attachmentIds) ? q.attachmentIds.filter((a) => typeof a === "string") : undefined,
          createdAt: typeof q.createdAt === "number" ? q.createdAt : Date.now(),
          failed: typeof q.failed === "string" ? q.failed : undefined,
        });
      }
    }
    return out;
  } catch {
    return [];
  }
}

function writePersistedQueue(list: QueuedMessage[]) {
  if (typeof localStorage === "undefined") return;
  try {
    if (list.length === 0) localStorage.removeItem(QUEUED_MESSAGES_KEY);
    else localStorage.setItem(QUEUED_MESSAGES_KEY, JSON.stringify(list));
  } catch {
    // Ignore storage quota / private mode failures.
  }
}

export function isNetworkError(err: unknown): boolean {
  return err instanceof ApiError && err.status === 0;
}

export function newClientId(): string {
  return typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(36).slice(2, 9)}`;
}

const INITIAL_STATE: StoreState = {
  ready: false,
  loading: false,
  error: null,
  reconnecting: false,
  bots: [],
  avatars: [],
  capabilities: [],
  defaultBotId: DEFAULT_BOT_ID,
  sessions: [],
  sessionDetails: {},
  loadedCountByBot: {},
  loadingOlderByBot: {},
  inboxCards: [],
  cardsByBot: {},
  pagesByBot: {},
  routines: [],
  waits: [],
  computerCaps: null,
  liveScreen: null,
  windowDismissedFor: {},
  windowForcedFor: {},
  takingOver: false,
  pendingPromptByBot: {},
  pendingFilesByBot: {},
  queuedMessages: [],
  busyAction: {},
  notices: [],
};

const EMPTY_STREAM: StreamSlice = { text: "", thought: "" };
const HIDDEN_FLUSH_MS = 50;
const SNAPSHOT_FALLBACK_MS = 1_500;
const MAX_LIVE_STREAMS = 3;
const MAX_SESSION_DETAILS = 96;
const VISIBILITY_REFRESH_MIN_MS = 5_000;

function sameScreen(a?: ComputerSession["latest_screen"], b?: ComputerSession["latest_screen"]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const aHash = (a as { hash?: string }).hash;
  const bHash = (b as { hash?: string }).hash;
  if (aHash && bHash) return aHash === bHash && a.info === b.info && a.mime === b.mime;
  return a.mime === b.mime && a.info === b.info && a.data.length === b.data.length && a.data === b.data;
}

function sessionDetailEqual(a: ComputerSession, b: ComputerSession): boolean {
  if (a === b) return true;
  if (
    a.id !== b.id ||
    a.status !== b.status ||
    a.bot_id !== b.bot_id ||
    a.final_reply !== b.final_reply ||
    (a.error ?? null) !== (b.error ?? null) ||
    a.stream_text !== b.stream_text ||
    a.stream_thought !== b.stream_thought ||
    (a.finished_at ?? null) !== (b.finished_at ?? null) ||
    (a.title ?? null) !== (b.title ?? null) ||
    a.steps.length !== b.steps.length ||
    a.agents.length !== b.agents.length ||
    !sameScreen(a.latest_screen, b.latest_screen)
  ) {
    return false;
  }
  const { latest_screen: _aScreen, ...aRest } = a;
  const { latest_screen: _bScreen, ...bRest } = b;
  return deepEqual(aRest, bRest);
}

function needsFieldsChanged(a: ComputerSession | undefined, b: ComputerSession): boolean {
  if (!a) return b.status === "needs_human" || b.status === "paused";
  return (
    a.status !== b.status ||
    !deepEqual(a.handoff ?? null, b.handoff ?? null) ||
    !deepEqual(a.limit ?? null, b.limit ?? null)
  );
}

const cardKey = (c: BotCard) => `${normalizeBotId(c.bot_id)}:${c.id}`;
const idKey = <T extends { id: string }>(item: T) => item.id;

type PendingTextOp =
  | { kind: "text_reset" }
  | { kind: "text_delta"; text: string }
  | { kind: "thought_delta"; thought: string };

interface PendingSessionOp {
  eventName: string;
  data: Record<string, unknown>;
}

interface UpsertOptions {
  fromStreamEvent?: boolean;
  fromSnapshot?: boolean;
  clearLoadingOlderForBot?: string;
  cards?: BotCard[];
  pages?: BotPage[];
}

const sessionIndexCache = new WeakMap<ComputerSessionSummary[], Map<string, number>>();

/** O(1) id -> index lookup cached per sessions array reference. */
function sessionIndexOf(sessions: ComputerSessionSummary[]): Map<string, number> {
  const hit = sessionIndexCache.get(sessions);
  if (hit) return hit;
  const map = new Map<string, number>();
  for (let i = 0; i < sessions.length; i++) map.set(sessions[i]!.id, i);
  sessionIndexCache.set(sessions, map);
  return map;
}

function summaryFromDetail(full: ComputerSession, existing?: ComputerSessionSummary): ComputerSessionSummary {
  const milestone = full.job?.milestones?.[full.job.milestones.length - 1]?.text;
  const out: ComputerSessionSummary = {
    ...existing,
    id: full.id,
    bot_id: full.bot_id,
    bot_name: full.bot_name,
    bot_avatar: full.bot_avatar,
    origin: full.origin,
    title: full.title,
    notices: full.notices,
    finished_at: full.finished_at ?? existing?.finished_at,
    limit: full.limit !== undefined ? full.limit : existing?.limit,
    task: full.task,
    harness: full.harness,
    model: full.model,
    status: full.status,
    created_at: full.created_at,
    parent_session_id: full.parent_session_id,
    agent_count: full.agents.length,
    step_count: full.steps.length,
    error: full.error,
    handoff: full.handoff,
    verification: full.verification,
  };
  if (full.job?.status_line !== undefined) out.status_line = full.job.status_line;
  if (milestone !== undefined) out.latest_milestone = milestone;
  return out;
}

/** True when any summary field read by lists, status lines, needs, or turns differs from the full session. */
function visibleSummaryChanged(existing: ComputerSessionSummary, full: ComputerSession): boolean {
  return (
    existing.bot_id !== full.bot_id ||
    existing.bot_name !== full.bot_name ||
    existing.bot_avatar !== full.bot_avatar ||
    existing.origin !== full.origin ||
    (existing.title ?? null) !== (full.title ?? null) ||
    existing.task !== full.task ||
    existing.harness !== full.harness ||
    existing.model !== full.model ||
    existing.status !== full.status ||
    existing.created_at !== full.created_at ||
    (existing.finished_at ?? null) !== (full.finished_at ?? null) ||
    (existing.parent_session_id ?? null) !== (full.parent_session_id ?? null) ||
    (existing.error ?? null) !== (full.error ?? null) ||
    !deepEqual(existing.handoff ?? null, full.handoff ?? null) ||
    !deepEqual(existing.verification ?? null, full.verification ?? null) ||
    !deepEqual(existing.notices ?? [], full.notices ?? []) ||
    !deepEqual(existing.limit ?? null, full.limit ?? null)
  );
}

function applySessionStreamOp(
  cur: ComputerSession,
  eventName: string,
  data: Record<string, unknown>,
): { next: ComputerSession; needsRefresh: boolean; terminal: boolean; card?: BotCard; page?: BotPage } {
  const kind = String(data.kind ?? data.type ?? eventName);
  if (kind === "notice") {
    const text = typeof data.text === "string" ? data.text.trim() : "";
    if (!text) return { next: cur, needsRefresh: false, terminal: false };
    const notice: SessionNotice = {
      at: typeof data.at === "number" ? data.at : Math.floor(Date.now() / 1000),
      text,
    };
    return {
      next: { ...cur, notices: [...(cur.notices ?? []), notice] },
      needsRefresh: false,
      terminal: false,
    };
  }
  return applyComputerStreamEvent(cur, eventName, data);
}

function mergeCardsIntoState(
  prevCardsByBot: Record<string, BotCard[]>,
  prevInboxCards: BotCard[],
  cards: BotCard[],
): { cardsByBot: Record<string, BotCard[]>; inboxCards: BotCard[] } {
  let cardsByBot = prevCardsByBot;
  let inboxCards = prevInboxCards;
  for (const card of cards) {
    const botId = normalizeBotId(card.bot_id);
    const existing = cardsByBot[botId] ?? [];
    const nextBot = reconcileByKey(existing, [...existing.filter((c) => c.id !== card.id), card], cardKey);
    if (nextBot !== existing || cardsByBot[botId] === undefined) {
      cardsByBot = { ...cardsByBot, [botId]: nextBot };
    }
    const filtered = inboxCards.filter((c) => !(c.id === card.id && normalizeBotId(c.bot_id) === botId));
    inboxCards = reconcileByKey(inboxCards, card.status === "open" ? [...filtered, card] : filtered, cardKey);
  }
  return { cardsByBot, inboxCards };
}

function mergePagesIntoState(
  prevPagesByBot: Record<string, BotPage[]>,
  pages: BotPage[],
): Record<string, BotPage[]> {
  let pagesByBot = prevPagesByBot;
  for (const page of pages) {
    const botId = normalizeBotId(page.bot_id);
    const existing = pagesByBot[botId] ?? [];
    const nextPages = reconcileByKey(existing, [page, ...existing.filter((p) => p.id !== page.id)], idKey);
    if (nextPages !== existing || pagesByBot[botId] === undefined) {
      pagesByBot = { ...pagesByBot, [botId]: nextPages };
    }
  }
  return pagesByBot;
}

export class StoreCore {
  private state: StoreState = INITIAL_STATE;
  private listeners = new Set<() => void>();
  private streams = new Map<string, StreamSlice>();
  private streamListeners = new Map<string, Set<() => void>>();
  private activeStreams = new Map<string, () => void>();
  private pendingStreamText = new Map<string, PendingTextOp[]>();
  private pendingStreamEvents = new Map<string, PendingSessionOp[]>();
  private streamFlushRaf: number | null = null;
  private streamFlushTimer: ReturnType<typeof setTimeout> | null = null;
  private inflightSessionFetch = new Map<string, Promise<ComputerSession | null>>();
  private inflightBotWork = new Map<string, Promise<void>>();
  /** Bots whose cards changed since their last request went out. Its answer is already old. */
  private staleBotWork = new Set<string>();
  private botWorkNeedsInbox = new Set<string>();
  private notifiedDay = "";
  private lastRefreshLightAt = 0;
  private bootGen = 0;
  private inboxTurn = 0;
  private inboxShown = 0;
  private needsVersion = 0;
  private nextStateNeedsDirty = false;
  private detailLru = new Set<string>();
  private noticeTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private terminalHandled = new Set<string>();
  private refreshLightInFlight: Promise<void> | null = null;
  private refreshLightQueued = false;
  private pollTimer: number | null = null;
  private waitsTimer: ReturnType<typeof setInterval> | null = null;
  private waitsEtag: string | null = null;
  private waitsLastFetchedAt = 0;
  private waitsInFlight: Promise<void> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectDelayMs = RECONNECT_FIRST_MS;
  private probingHealth = false;
  private onVisible: (() => void) | null = null;
  private onConnectionChange: ((ev: Event) => void) | null = null;
  private onOnline: (() => void) | null = null;
  private onOffline: (() => void) | null = null;
  private activeRoomBotId: string | null = null;
  private started = false;
  private batchSessionsSupported = true;
  /** Runs that looked and found nothing. Only the full session says so, and the list keeps sending them. */
  private silent = new Set<string>();

  constructor() {
    const persisted = readPersistedQueue();
    const down = !daemonReachable();
    if (persisted.length > 0 || down) {
      this.state = { ...INITIAL_STATE, queuedMessages: persisted, reconnecting: down };
    }
    markNeedsVersion(this.state, this.needsVersion);
  }

  getState = (): StoreState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getStream = (sessionId: string): StreamSlice => {
    // Text nobody watches waits in the queue. Text somebody watches waits for the frame, which tells them all.
    if (!this.streamListeners.has(sessionId)) this.drainPendingText(sessionId, false);
    return this.streams.get(sessionId) ?? EMPTY_STREAM;
  };

  subscribeStream = (sessionId: string, listener: () => void): (() => void) => {
    this.drainPendingText(sessionId, true);
    let set = this.streamListeners.get(sessionId);
    if (!set) {
      set = new Set();
      this.streamListeners.set(sessionId, set);
    }
    set.add(listener);
    return () => {
      set?.delete(listener);
      if (set && set.size === 0) this.streamListeners.delete(sessionId);
    };
  };

  setState(updater: Partial<StoreState> | ((prev: StoreState) => StoreState)) {
    const prev = this.state;
    let next: StoreState;
    if (typeof updater === "function") {
      next = updater(prev);
      if (next === prev) {
        this.nextStateNeedsDirty = false;
        return;
      }
    } else {
      let changed = false;
      for (const k in updater) {
        if (!Object.hasOwn(updater, k)) continue;
        const key = k as keyof StoreState;
        if (!Object.is(prev[key], updater[key])) {
          changed = true;
          break;
        }
      }
      if (!changed) {
        this.nextStateNeedsDirty = false;
        return;
      }
      next = { ...prev, ...updater };
    }
    const needsDirty =
      this.nextStateNeedsDirty ||
      next.sessions !== prev.sessions ||
      next.inboxCards !== prev.inboxCards ||
      next.cardsByBot !== prev.cardsByBot;
    this.nextStateNeedsDirty = false;
    if (needsDirty) this.needsVersion += 1;
    this.state = next;
    markNeedsVersion(this.state, this.needsVersion);
    for (const listener of this.listeners) listener();
  }

  private heard(sessions: ComputerSessionSummary[]): ComputerSessionSummary[] {
    if (this.silent.size === 0) return sessions;
    for (let i = 0; i < sessions.length; i++) {
      if (this.silent.has(sessions[i]!.id)) return sessions.filter((s) => !this.silent.has(s.id));
    }
    return sessions;
  }

  setBusy(key: string, busy: boolean) {
    this.setState((prev) => {
      if (Boolean(prev.busyAction[key]) === busy) return prev;
      const nextBusy = { ...prev.busyAction };
      if (busy) nextBusy[key] = true;
      else delete nextBusy[key];
      return { ...prev, busyAction: nextBusy };
    });
  }

  private setStream(sessionId: string, slice: StreamSlice) {
    this.pendingStreamText.delete(sessionId);
    const prev = this.streams.get(sessionId);
    if (prev && prev.text === slice.text && prev.thought === slice.thought) return;
    this.streams.set(sessionId, slice);
    const set = this.streamListeners.get(sessionId);
    if (set) for (const listener of set) listener();
  }

  private clearStream(sessionId: string) {
    this.pendingStreamText.delete(sessionId);
    if (!this.streams.has(sessionId)) return;
    this.streams.delete(sessionId);
    const set = this.streamListeners.get(sessionId);
    if (set) for (const listener of set) listener();
  }

  protected dropSessionStream(sessionId: string) {
    this.pendingStreamEvents.delete(sessionId);
    this.clearStream(sessionId);
    this.closeStream(sessionId);
  }

  private drainPendingText(sessionId: string, notify: boolean) {
    const queue = this.pendingStreamText.get(sessionId);
    if (!queue || queue.length === 0) return;
    this.pendingStreamText.delete(sessionId);
    const prev = this.streams.get(sessionId) ?? EMPTY_STREAM;
    let text = prev.text;
    let thought = prev.thought;
    let textParts: string[] | null = null;
    let thoughtParts: string[] | null = null;
    for (let i = 0; i < queue.length; i++) {
      const item = queue[i]!;
      if (item.kind === "text_reset") {
        text = "";
        textParts = null;
      } else if (item.kind === "text_delta") {
        if (textParts) textParts.push(item.text);
        else textParts = text ? [text, item.text] : [item.text];
      } else {
        if (thoughtParts) thoughtParts.push(item.thought);
        else thoughtParts = thought ? [thought, item.thought] : [item.thought];
      }
    }
    if (textParts) text = textParts.join("");
    if (thoughtParts) thought = thoughtParts.join("");
    if (prev.text === text && prev.thought === thought && this.streams.has(sessionId)) return;
    this.streams.set(sessionId, { text, thought });
    if (notify) {
      const set = this.streamListeners.get(sessionId);
      if (set) for (const listener of set) listener();
    }
  }

  private scheduleStreamFlush() {
    if (this.streamFlushRaf !== null || this.streamFlushTimer !== null) return;
    const hidden = typeof document !== "undefined" && document.hidden;
    if (!hidden && typeof globalThis.requestAnimationFrame === "function") {
      this.streamFlushRaf = globalThis.requestAnimationFrame(this.flushStreamFrame);
    } else {
      this.streamFlushTimer = setTimeout(this.flushStreamFrame, hidden ? HIDDEN_FLUSH_MS : 0);
    }
  }

  private cancelStreamFlush() {
    if (this.streamFlushRaf !== null && typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(this.streamFlushRaf);
      this.streamFlushRaf = null;
    }
    if (this.streamFlushTimer !== null) {
      clearTimeout(this.streamFlushTimer);
      this.streamFlushTimer = null;
    }
  }

  /**
   * Flush all pending text deltas (for subscribed streams) and non-text stream events in one frame.
   * Frequency x cardinality: <= 1 frame x (1 visible stream + the runs with events, ~4).
   */
  private flushStreamFrame = () => {
    this.streamFlushRaf = null;
    this.streamFlushTimer = null;

    // Text deltas flush before non-text events from the same frame so text -> step order holds.
    for (const sessionId of Array.from(this.pendingStreamText.keys())) {
      if (this.streamListeners.has(sessionId)) {
        this.drainPendingText(sessionId, true);
      }
    }

    if (this.pendingStreamEvents.size === 0) return;
    const batches = Array.from(this.pendingStreamEvents.entries());
    this.pendingStreamEvents.clear();
    this.applyEventBatches(batches);
  };

  private applyEventBatches(batches: Array<[string, PendingSessionOp[]]>) {
    const updatedSessions: ComputerSession[] = [];
    const cards: BotCard[] = [];
    const pages: BotPage[] = [];
    const refreshes: Array<{ sessionId: string; botId: string | null; terminal: boolean }> = [];

    for (let b = 0; b < batches.length; b++) {
      const [sessionId, ops] = batches[b]!;
      const start = this.state.sessionDetails[sessionId];
      if (!start) {
        for (let i = 0; i < ops.length; i++) {
          const op = ops[i]!;
          const kind = String(op.data.kind ?? op.data.type ?? op.eventName);
          if (kind === "done" || kind === "handoff" || kind === "needs_human") {
            refreshes.push({ sessionId, botId: null, terminal: kind === "done" });
          }
        }
        continue;
      }

      let cur = start;
      let needsRefresh = false;
      let terminal = false;
      for (let i = 0; i < ops.length; i++) {
        const op = ops[i]!;
        const eff = applySessionStreamOp(cur, op.eventName, op.data);
        cur = eff.next;
        if (eff.card) cards.push(eff.card);
        if (eff.page) pages.push(eff.page);
        if (eff.needsRefresh) needsRefresh = true;
        if (eff.terminal) terminal = true;
      }

      if (cur !== start) updatedSessions.push(cur);
      if (needsRefresh || terminal) {
        refreshes.push({ sessionId, botId: normalizeBotId(cur.bot_id), terminal });
      }
    }

    if (updatedSessions.length > 0 || cards.length > 0 || pages.length > 0) {
      this.upsertSessionDetails(updatedSessions, {
        fromStreamEvent: true,
        cards: cards.length > 0 ? cards : undefined,
        pages: pages.length > 0 ? pages : undefined,
      });
    }

    if (refreshes.length > 0) {
      invalidateComputerSessions();
      const refreshedBots = new Set<string>();
      const detailIds: string[] = [];
      for (const r of refreshes) {
        detailIds.push(r.sessionId);
        if (r.botId) refreshedBots.add(r.botId);
        if (r.terminal) {
          this.terminalHandled.add(r.sessionId);
          this.dropSessionStream(r.sessionId);
        }
      }
      void this.fetchSessionDetails(detailIds).then(() => this.refreshLight());
      for (const botId of refreshedBots) void this.refreshBotWork(botId, true);
      // A turn that just ended may have started a watch.
      if (refreshes.some((r) => r.terminal)) void this.refreshWaits();
    }
  }

  pushNotice(text: string, tone: "info" | "error" = "info", act?: { label: string; run: () => void }) {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    this.setState((prev) => ({ ...prev, notices: [...prev.notices.slice(-3), { id, text, tone, act }] }));
    const timer = setTimeout(() => {
      this.noticeTimers.delete(id);
      this.dismissNotice(id);
    }, act ? 8000 : tone === "error" ? 6000 : 3500);
    this.noticeTimers.set(id, timer);
  }

  dismissNotice(id: string) {
    const timer = this.noticeTimers.get(id);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.noticeTimers.delete(id);
    }
    this.setState((prev) => {
      if (!prev.notices.some((n) => n.id === id)) return prev;
      return { ...prev, notices: prev.notices.filter((n) => n.id !== id) };
    });
  }

  protected onReconnected(): void {
    // Subclass overrides to flush queued messages.
  }

  protected setReconnecting(next: boolean) {
    if (next) {
      this.setState((prev) => (prev.reconnecting && prev.error === null ? prev : { ...prev, reconnecting: true, error: null }));
      this.syncLiveSubscriptions();
      this.scheduleHealthProbe(false);
    } else {
      this.clearReconnectTimer();
      this.reconnectDelayMs = RECONNECT_FIRST_MS;
      const wasDown = this.state.reconnecting;
      if (wasDown || this.state.error !== null) {
        this.setState((prev) => ({ ...prev, reconnecting: false, error: null }));
      }
      if (wasDown) {
        if (!this.state.ready) void this.bootstrap();
        else void this.refreshLight();
        this.onReconnected();
      }
    }
  }

  private clearReconnectTimer() {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private scheduleHealthProbe(immediate: boolean) {
    if (!this.started || !this.state.reconnecting) return;
    if (typeof document !== "undefined" && document.hidden) return;
    if (this.probingHealth) return;
    if (immediate) {
      this.clearReconnectTimer();
      void this.probeHealth();
      return;
    }
    if (this.reconnectTimer !== null) return;
    const wait = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(RECONNECT_MAX_MS, this.reconnectDelayMs * 2);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.probeHealth();
    }, wait);
  }

  private async probeHealth() {
    if (!this.started || !this.state.reconnecting || this.probingHealth) return;
    if (typeof document !== "undefined" && document.hidden) return;
    this.probingHealth = true;
    try {
      await api.health();
      this.setReconnecting(false);
    } catch {
      if (this.started && this.state.reconnecting) {
        this.scheduleHealthProbe(false);
      }
    } finally {
      this.probingHealth = false;
    }
  }

  protected enqueueMessage(id: string, botId: string, text: string, attachmentIds?: string[]): QueuedMessage {
    const item: QueuedMessage = {
      id,
      botId: normalizeBotId(botId),
      text,
      attachmentIds: attachmentIds?.length ? [...attachmentIds] : undefined,
      createdAt: Date.now(),
    };
    const next = [...this.state.queuedMessages, item];
    writePersistedQueue(next);
    this.setState({ queuedMessages: next });
    return item;
  }

  protected markQueuedMessage(id: string, failed: string | undefined) {
    const next = this.state.queuedMessages.map((q) => (q.id === id ? { ...q, failed } : q));
    writePersistedQueue(next);
    this.setState({ queuedMessages: next });
  }

  removeQueuedMessage(id: string) {
    const cur = this.state.queuedMessages;
    if (!cur.some((q) => q.id === id)) return;
    const next = cur.filter((q) => q.id !== id);
    writePersistedQueue(next);
    this.setState({ queuedMessages: next });
  }

  start() {
    if (this.started) return;
    this.started = true;
    const persisted = readPersistedQueue();
    if (persisted.length > 0 && this.state.queuedMessages.length === 0) {
      this.setState({ queuedMessages: persisted });
    }
    void this.bootstrap();
    this.onVisible = () => {
      if (document.visibilityState === "hidden") {
        // requestAnimationFrame pauses in hidden windows; flush any queued rAF batch immediately.
        if (this.streamFlushRaf !== null) {
          this.cancelStreamFlush();
          this.flushStreamFrame();
        }
        // Pause non-active-room background SSE streams while the tab is hidden.
        this.syncLiveSubscriptions();
        return;
      }
      if (document.visibilityState === "visible") {
        if (this.streamFlushTimer !== null) {
          this.cancelStreamFlush();
          this.flushStreamFrame();
        }
        if (this.state.reconnecting) {
          this.reconnectDelayMs = RECONNECT_FIRST_MS;
          this.scheduleHealthProbe(true);
        } else {
          this.syncLiveSubscriptions();
          if (Date.now() - this.lastRefreshLightAt >= VISIBILITY_REFRESH_MIN_MS) {
            void this.refreshLight();
          }
          if (this.state.waits.some(isOpenWait) && Date.now() - this.waitsLastFetchedAt >= WAITS_POLL_MS) {
            void this.refreshWaits();
          }
        }
      }
    };
    document.addEventListener("visibilitychange", this.onVisible);
    this.onConnectionChange = (ev: Event) => {
      const up = Boolean((ev as CustomEvent<boolean>).detail);
      this.setReconnecting(!up);
    };
    this.onOnline = () => {
      if (this.state.reconnecting) {
        this.reconnectDelayMs = RECONNECT_FIRST_MS;
        this.scheduleHealthProbe(true);
      }
    };
    // The daemon is usually on this machine and answers without any network, so only a failed request says it is gone.
    this.onOffline = () => {
      void api.health().catch(() => undefined);
    };
    if (typeof window.addEventListener === "function") {
      window.addEventListener("taskmaster-connection", this.onConnectionChange);
      window.addEventListener("online", this.onOnline);
      window.addEventListener("offline", this.onOffline);
    }
    if (!daemonReachable()) {
      this.setReconnecting(true);
    }
    this.pollTimer = window.setInterval(() => {
      if (document.visibilityState === "visible" && !this.state.reconnecting) void this.refreshLight();
    }, 10_000);
    this.syncWaitsPolling();
  }

  stop() {
    this.started = false;
    this.bootGen += 1;
    if (this.aheadTimer !== null) clearTimeout(this.aheadTimer);
    this.aheadTimer = null;
    for (const timer of this.noticeTimers.values()) clearTimeout(timer);
    this.noticeTimers.clear();
    if (this.onVisible) {
      document.removeEventListener("visibilitychange", this.onVisible);
      this.onVisible = null;
    }
    if (typeof window.removeEventListener === "function") {
      if (this.onConnectionChange) window.removeEventListener("taskmaster-connection", this.onConnectionChange);
      if (this.onOnline) window.removeEventListener("online", this.onOnline);
      if (this.onOffline) window.removeEventListener("offline", this.onOffline);
    }
    this.onConnectionChange = null;
    this.onOnline = null;
    this.onOffline = null;
    if (this.pollTimer !== null) {
      window.clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
    if (this.waitsTimer !== null) {
      clearInterval(this.waitsTimer);
      this.waitsTimer = null;
    }
    this.clearReconnectTimer();
    this.cancelStreamFlush();
    this.pendingStreamText.clear();
    this.pendingStreamEvents.clear();
    for (const close of this.activeStreams.values()) close();
    this.activeStreams.clear();
  }

  /**
   * A new wait shows up when a turn ends or a room opens. Poll `/api/computer/waits` only while at least one wait is open, at most every 15 s, paused when hidden.
   * Frequency x cardinality: <= 1 request / 15 s (0 when no open waits or tab hidden) x waits count (~1-10), ETag/304.
   */
  private syncWaitsPolling() {
    const hasOpen = this.started && this.state.waits.some(isOpenWait);
    if (hasOpen && this.waitsTimer === null) {
      this.waitsTimer = setInterval(() => {
        if (typeof document !== "undefined" && document.visibilityState !== "visible") return;
        if (this.state.reconnecting) return;
        void this.refreshWaits();
      }, WAITS_POLL_MS);
    } else if (!hasOpen && this.waitsTimer !== null) {
      clearInterval(this.waitsTimer);
      this.waitsTimer = null;
    }
  }

  async refreshWaits(force = false): Promise<void> {
    if (this.waitsInFlight && !force) {
      await this.waitsInFlight;
      return;
    }
    const run = (async () => {
      try {
        const res = await fetchComputerWaits(force ? null : this.waitsEtag);
        this.waitsLastFetchedAt = Date.now();
        if (res.etag !== null) this.waitsEtag = res.etag;
        if (!res.notModified && res.waits !== null) {
          const incoming = res.waits;
          this.setState((prev) => {
            const waits = reconcileByKey(prev.waits, incoming, idKey);
            return waits === prev.waits ? prev : { ...prev, waits };
          });
        }
        this.syncWaitsPolling();
      } catch {
        // Keep current waits on transient error.
      }
    })();
    this.waitsInFlight = run;
    try {
      await run;
    } finally {
      if (this.waitsInFlight === run) this.waitsInFlight = null;
    }
  }

  /** Counts every look at the list of bots and every change made here, in the order they began. */
  private botsTurn = 0;
  private botsShown = 0;
  /** A change made here counts at once: a look that began before it does not know it, and is left out. */
  protected botsChanged() {
    this.botsShown = ++this.botsTurn;
  }
  private botsAreNew(turn: number): boolean {
    if (turn < this.botsShown && this.state.bots.length > 0) return false;
    this.botsShown = Math.max(turn, this.botsShown);
    return true;
  }

  private inboxIsNew(turn: number): boolean {
    if (turn < this.inboxShown) return false;
    this.inboxShown = Math.max(turn, this.inboxShown);
    return true;
  }

  async bootstrap() {
    this.setState({ loading: true, error: null });
    const gen = ++this.bootGen;
    const turn = ++this.botsTurn;
    const inboxTurn = ++this.inboxTurn;
    // Start secondary metadata fetches in parallel, but unlock ready + loadRoom as soon as bots + sessions land.
    const botsPromise = api.bots();
    const sessPromise = fetchComputerSessions(true);
    const inboxPromise = api.botInbox(0).catch(() => null);
    const routinesPromise = api.computerRoutines().catch(() => null);
    const waitsPromise = fetchComputerWaits(null).catch(() => null);

    try {
      const [botsRes, sessRes] = await Promise.all([botsPromise, sessPromise]);
      if (this.bootGen !== gen) return;
      this.lastRefreshLightAt = Date.now();
      const heardSessions = this.heard(sessRes.sessions);
      const nextDefaultBot = botsRes.default_bot_id || DEFAULT_BOT_ID;
      const botsAreNew = this.botsAreNew(turn);
      this.setState((prev) => ({
        ...prev,
        ready: true,
        loading: false,
        error: null,
        reconnecting: false,
        bots: botsAreNew ? reconcileByKey(prev.bots, botsRes.bots, idKey) : prev.bots,
        avatars: reconcileByKey(prev.avatars, botsRes.avatars, idKey),
        capabilities: reconcileByKey(prev.capabilities, botsRes.capabilities, idKey),
        defaultBotId: nextDefaultBot,
        sessions: reconcileByKey(prev.sessions, heardSessions, idKey),
      }));
      this.syncLiveSubscriptions(sessRes.sessions);
      if (this.activeRoomBotId) void this.loadRoom(this.activeRoomBotId);
      if (this.state.queuedMessages.length > 0) this.onReconnected();
      this.aheadTimer ??= setTimeout(() => void this.readAhead(), AHEAD_AFTER_MS);

      void Promise.all([inboxPromise, routinesPromise, waitsPromise]).then(([inboxRes, routinesRes, waitsRes]) => {
        if (this.bootGen !== gen) return;
        if (waitsRes) {
          this.waitsLastFetchedAt = Date.now();
          if (waitsRes.etag !== null) this.waitsEtag = waitsRes.etag;
        }
        const applyInbox = inboxRes !== null && this.inboxIsNew(inboxTurn);
        this.setState((prev) => {
          const inboxCards = applyInbox ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
          const routines = routinesRes ? reconcileByKey(prev.routines, routinesRes.routines, idKey) : prev.routines;
          const waits = waitsRes?.waits ? reconcileByKey(prev.waits, waitsRes.waits, idKey) : prev.waits;
          if (inboxCards === prev.inboxCards && routines === prev.routines && waits === prev.waits) return prev;
          return { ...prev, inboxCards, routines, waits };
        });
        this.syncWaitsPolling();
      });
    } catch (err) {
      if (isNetworkError(err)) {
        this.setState({ ready: true, loading: false, error: null });
        this.setReconnecting(true);
      } else {
        this.setState({
          ready: true,
          loading: false,
          error: err instanceof Error ? err.message : "Could not reach Taskmaster.",
        });
      }
    }
  }

  private aheadTimer: ReturnType<typeof setTimeout> | null = null;
  /** One request a start, for at most 24 turns. */
  async readAhead() {
    if (this.state.reconnecting) return;
    const byBot = indexSessionsByBot(this.state.sessions);
    const ids = this.state.bots.slice(0, AHEAD_BOTS).flatMap((b) =>
      (byBot.get(normalizeBotId(b.id)) ?? [])
        .slice(-AHEAD_TURNS)
        .filter((s) => s.status !== "running" && !this.state.sessionDetails[s.id])
        .map((s) => s.id));
    // Without the batch call it would be a request for each. The rooms load their own then.
    if (ids.length > 1 && this.batchSessionsSupported) await this.fetchSessionDetails(ids);
  }

  async refreshLight() {
    if (this.refreshLightInFlight) {
      this.refreshLightQueued = true;
      await this.refreshLightInFlight;
      return;
    }
    const run = (async () => {
      try {
        const inboxTurn = ++this.inboxTurn;
        const [sessRes, inboxRes, routinesRes] = await Promise.all([
          fetchComputerSessions(true),
          api.botInbox(0).catch(() => null),
          api.computerRoutines().catch(() => null),
        ]);
        this.lastRefreshLightAt = Date.now();
        const heardSessions = this.heard(sessRes.sessions);
        const applyInbox = inboxRes !== null && this.inboxIsNew(inboxTurn);
        let inboxChanged = false;
        this.setState((prev) => {
          const sessions = reconcileByKey(prev.sessions, heardSessions, idKey);
          const inboxCards = applyInbox ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
          const routines = routinesRes ? reconcileByKey(prev.routines, routinesRes.routines, idKey) : prev.routines;
          inboxChanged = applyInbox && inboxCards !== prev.inboxCards;
          // Clear liveScreen if its session has settled on the daemon.
          let liveScreen = prev.liveScreen;
          if (liveScreen?.sessionId) {
            const idx = sessionIndexOf(sessions).get(liveScreen.sessionId);
            const liveSess = idx !== undefined ? sessions[idx] : undefined;
            if (liveSess && liveSess.status !== "running" && liveSess.status !== "needs_human") {
              liveScreen = null;
            }
          }
          // Notify once when the calendar day rolls over so "tomorrow at 09:00" updates without 1-minute store clones.
          const day = new Date().toDateString();
          const dayChanged = this.notifiedDay !== "" && day !== this.notifiedDay;
          this.notifiedDay = day;
          if (
            !dayChanged &&
            sessions === prev.sessions &&
            inboxCards === prev.inboxCards &&
            routines === prev.routines &&
            liveScreen === prev.liveScreen
          ) {
            return prev;
          }
          return { ...prev, sessions, inboxCards, routines, liveScreen };
        });
        this.syncLiveSubscriptions(sessRes.sessions);
        // Re-fetch details whose status changed on the daemon (e.g. needs_human -> done elsewhere)
        // so Needs you counts and room turns never stay stale.
        const staleDetailIds: string[] = [];
        for (const s of heardSessions) {
          const detail = this.state.sessionDetails[s.id];
          if (detail && detail.status !== s.status) {
            staleDetailIds.push(s.id);
          }
        }
        // Also retry any missing visible turns for the active room without duplicating botCards/botPages/botInbox.
        if (this.activeRoomBotId) {
          const roomId = this.activeRoomBotId;
          const count = this.state.loadedCountByBot[roomId] ?? PAGE_SIZE;
          const list = indexSessionsByBot(this.state.sessions).get(roomId) ?? [];
          for (const s of list.slice(-count)) {
            if (!this.state.sessionDetails[s.id] && !this.activeStreams.has(s.id) && !staleDetailIds.includes(s.id)) {
              staleDetailIds.push(s.id);
            }
          }
        }
        if (staleDetailIds.length > 0) void this.fetchSessionDetails(staleDetailIds);
        if (inboxChanged && this.activeRoomBotId) {
          void this.refreshBotWork(this.activeRoomBotId, true);
        }
        if (inboxRes) this.refreshAnsweredElsewhere(inboxRes.cards);
      } catch {
        // Keep current state on background poll hiccup.
      }
    })();
    this.refreshLightInFlight = run;
    try {
      await run;
    } finally {
      this.refreshLightInFlight = null;
      if (this.refreshLightQueued) {
        this.refreshLightQueued = false;
        void this.refreshLight();
      }
    }
  }

  async refreshBots() {
    const turn = ++this.botsTurn;
    const res = await api.bots();
    if (!this.botsAreNew(turn)) return;
    const nextDefaultBot = res.default_bot_id || DEFAULT_BOT_ID;
    this.setState((prev) => {
      const bots = reconcileByKey(prev.bots, res.bots, idKey);
      const avatars = reconcileByKey(prev.avatars, res.avatars, idKey);
      const capabilities = reconcileByKey(prev.capabilities, res.capabilities, idKey);
      if (
        bots === prev.bots &&
        avatars === prev.avatars &&
        capabilities === prev.capabilities &&
        nextDefaultBot === prev.defaultBotId
      ) {
        return prev;
      }
      return { ...prev, bots, avatars, capabilities, defaultBotId: nextDefaultBot };
    });
  }

  async refreshRoutines() {
    const res = await api.computerRoutines();
    this.setState((prev) => {
      const routines = reconcileByKey(prev.routines, res.routines, idKey);
      return routines === prev.routines ? prev : { ...prev, routines };
    });
  }

  /** A card still open here and gone from the inbox was answered on another screen. One pass over open cards per poll. */
  private refreshAnsweredElsewhere(inbox: BotCard[]) {
    const open = new Set(inbox.map(cardKey));
    for (const [botId, cards] of Object.entries(this.state.cardsByBot)) {
      if (cards.some((c) => c.status === "open" && !open.has(cardKey(c)))) {
        void this.refreshBotWork(botId, true);
      }
    }
  }

  /** One request at a time for each bot. A call or a card that arrives meanwhile makes it ask again. */
  refreshBotWork(botId: string, skipInbox = false): Promise<void> {
    const id = normalizeBotId(botId);
    this.staleBotWork.add(id);
    if (!skipInbox) this.botWorkNeedsInbox.add(id);
    const running = this.inflightBotWork.get(id);
    if (running) return running;
    const req = this.runBotWork(id).finally(() => this.inflightBotWork.delete(id));
    this.inflightBotWork.set(id, req);
    return req;
  }

  private async runBotWork(id: string) {
    while (this.staleBotWork.delete(id)) {
      const fetchInbox = this.botWorkNeedsInbox.delete(id);
      const inboxTurn = fetchInbox ? ++this.inboxTurn : 0;
      const [cardsRes, pagesRes, inboxRes] = await Promise.all([
        api.botCards(id).catch(() => null),
        api.botPages(id).catch(() => null),
        fetchInbox ? api.botInbox(0).catch(() => null) : Promise.resolve(null),
      ]);
      if (this.staleBotWork.has(id)) continue;
      const applyInbox = fetchInbox && inboxRes !== null && this.inboxIsNew(inboxTurn);
      this.setState((prev) => {
        const cards = cardsRes ? reconcileByKey(prev.cardsByBot[id] ?? [], cardsRes.cards, cardKey) : undefined;
        const pages = pagesRes ? reconcileByKey(prev.pagesByBot[id] ?? [], pagesRes.pages, idKey) : undefined;
        const cardsByBot =
          cards && cards !== prev.cardsByBot[id] ? { ...prev.cardsByBot, [id]: cards } : prev.cardsByBot;
        const pagesByBot =
          pages && pages !== prev.pagesByBot[id] ? { ...prev.pagesByBot, [id]: pages } : prev.pagesByBot;
        const inboxCards = applyInbox ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
        if (cardsByBot === prev.cardsByBot && pagesByBot === prev.pagesByBot && inboxCards === prev.inboxCards) {
          return prev;
        }
        return { ...prev, cardsByBot, pagesByBot, inboxCards };
      });
    }
  }

  /** Trim expanded history window when leaving a room; details remain cached so scrolling up is instant. */
  leaveRoom(botId: string) {
    const id = normalizeBotId(botId);
    if (this.activeRoomBotId === id) this.activeRoomBotId = null;
    if ((this.state.loadedCountByBot[id] ?? PAGE_SIZE) > PAGE_SIZE) {
      // Only RoomView reads loadedCountByBot[id] and it is unmounting; update state silently to avoid a synchronous unmount re-render.
      this.state = {
        ...this.state,
        loadedCountByBot: { ...this.state.loadedCountByBot, [id]: PAGE_SIZE },
      };
    }
  }

  async loadRoom(botId: string) {
    const id = normalizeBotId(botId);
    const prevId = this.activeRoomBotId;
    if (!this.state.ready) {
      this.activeRoomBotId = id;
      return;
    }
    if (prevId !== id) void this.refreshWaits();
    this.activeRoomBotId = id;
    if (prevId !== id) this.syncLiveSubscriptions();
    const count = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
    const needsTrimPrev = prevId !== null && prevId !== id && (this.state.loadedCountByBot[prevId] ?? PAGE_SIZE) > PAGE_SIZE;
    if (this.state.loadedCountByBot[id] === undefined || needsTrimPrev) {
      this.setState((prev) => {
        const nextCounts = { ...prev.loadedCountByBot };
        if (nextCounts[id] === undefined) nextCounts[id] = count;
        if (prevId && prevId !== id && (nextCounts[prevId] ?? PAGE_SIZE) > PAGE_SIZE) {
          nextCounts[prevId] = PAGE_SIZE;
        }
        return { ...prev, loadedCountByBot: nextCounts };
      });
    }
    void this.refreshBotWork(id);
    const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
    const missing = list
      .slice(-count)
      .filter((s) => !this.state.sessionDetails[s.id] && !this.activeStreams.has(s.id));
    if (missing.length > 0) {
      await this.fetchSessionDetails(missing.map((s) => s.id));
    }
  }

  async loadOlderTurns(botId: string) {
    const id = normalizeBotId(botId);
    if (this.state.loadingOlderByBot[id]) return;
    const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
    const cur = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
    if (cur >= list.length) return;
    const nextCount = Math.min(list.length, cur + PAGE_SIZE);
    this.setState((prev) => ({
      ...prev,
      loadingOlderByBot: { ...prev.loadingOlderByBot, [id]: true },
      loadedCountByBot: { ...prev.loadedCountByBot, [id]: nextCount },
    }));
    const slice = list.slice(-nextCount, list.length - cur);
    const fetched = await this.fetchRawSessions(slice.map((s) => s.id));
    this.upsertSessionDetails(fetched, { clearLoadingOlderForBot: id });
  }

  async ensureSessionLoaded(botId: string, sessionId: string): Promise<boolean> {
    const id = normalizeBotId(botId);
    const expandFor = (sid: string): boolean => {
      const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
      const idx = list.findIndex((s) => s.id === sid);
      if (idx < 0) return false;
      const needed = list.length - idx;
      const cur = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
      if (needed > cur) {
        this.setState((prev) => ({ ...prev, loadedCountByBot: { ...prev.loadedCountByBot, [id]: needed } }));
      }
      return true;
    };

    const inList = expandFor(sessionId);
    const full = await this.fetchSessionDetail(sessionId);
    if (full) {
      expandFor(full.id);
      return true;
    }
    return inList;
  }

  private fetchRawSession(sessionId: string): Promise<ComputerSession | null> {
    const inflight = this.inflightSessionFetch.get(sessionId);
    if (inflight) return inflight;
    const req = api
      .getComputerSession(sessionId)
      .catch(() => null)
      .finally(() => {
        if (this.inflightSessionFetch.get(sessionId) === req) {
          this.inflightSessionFetch.delete(sessionId);
        }
      });
    this.inflightSessionFetch.set(sessionId, req);
    return req;
  }

  private async fetchRawSessions(sessionIds: string[]): Promise<ComputerSession[]> {
    if (sessionIds.length === 0) return [];
    const unique = sessionIds.length === 1 ? sessionIds : Array.from(new Set(sessionIds));
    if (unique.length === 1 || !this.batchSessionsSupported || typeof api.getComputerSessionsBatch !== "function") {
      const settled = await Promise.all(unique.map((id) => this.fetchRawSession(id)));
      const out: ComputerSession[] = [];
      for (const item of settled) if (item) out.push(item);
      return out;
    }

    const waiters: Promise<ComputerSession | null>[] = [];
    const toBatch: string[] = [];
    for (const id of unique) {
      const inflight = this.inflightSessionFetch.get(id);
      if (inflight) waiters.push(inflight);
      else toBatch.push(id);
    }

    if (toBatch.length === 1) {
      waiters.push(this.fetchRawSession(toBatch[0]!));
    } else if (toBatch.length > 1) {
      // One POST /api/computer/sessions/batch per room load or "Load earlier" instead of 16 HTTP GETs.
      for (let offset = 0; offset < toBatch.length; offset += 64) {
        const chunk = toBatch.slice(offset, offset + 64);
        const batchReq = api
          .getComputerSessionsBatch(chunk)
          .then((res) => {
            if (!res || !Array.isArray(res.sessions)) {
              this.batchSessionsSupported = false;
              return null;
            }
            const byId = new Map<string, ComputerSession>();
            for (const item of res.sessions) byId.set(item.id, item);
            return byId;
          })
          .catch((err) => {
            if (err instanceof ApiError && (err.status === 404 || err.status === 405)) {
              this.batchSessionsSupported = false;
            }
            return null;
          });

        for (const id of chunk) {
          const perId = batchReq
            .then((map) => (map ? (map.get(id) ?? null) : api.getComputerSession(id).catch(() => null)))
            .finally(() => {
              if (this.inflightSessionFetch.get(id) === perId) {
                this.inflightSessionFetch.delete(id);
              }
            });
          this.inflightSessionFetch.set(id, perId);
          waiters.push(perId);
        }
      }
    }

    const settled = await Promise.all(waiters);
    const out: ComputerSession[] = [];
    for (const item of settled) if (item) out.push(item);
    return out;
  }

  async fetchSessionDetails(sessionIds: string[]): Promise<ComputerSession[]> {
    const fetched = await this.fetchRawSessions(sessionIds);
    if (fetched.length > 0) this.upsertSessionDetails(fetched);
    return fetched;
  }

  async fetchSessionDetail(sessionId: string): Promise<ComputerSession | null> {
    const full = await this.fetchRawSession(sessionId);
    if (full) this.upsertSessionDetails([full]);
    return full;
  }

  upsertSessionDetail(raw: ComputerSession) {
    this.upsertSessionDetails([raw]);
  }

  private syncStreamForSession(full: ComputerSession, opts?: UpsertOptions) {
    if (full.status === "running") {
      this.terminalHandled.delete(full.id);
      if (opts?.fromSnapshot) {
        this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
      } else if (!opts?.fromStreamEvent && !this.streams.has(full.id) && !this.pendingStreamText.has(full.id)) {
        this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
      }
      this.syncLiveSubscriptions();
    } else {
      this.dropSessionStream(full.id);
    }
  }

  private evictOldSessionDetails(
    nextDetails: Record<string, ComputerSession>,
    sessions: ComputerSessionSummary[],
  ): void {
    const keys = Object.keys(nextDetails);
    if (keys.length <= MAX_SESSION_DETAILS) return;

    const protectedIds = new Set<string>(this.activeStreams.keys());
    for (const s of sessions) {
      if (s.status === "running" || s.status === "needs_human" || s.status === "paused") {
        protectedIds.add(s.id);
      }
    }
    if (this.activeRoomBotId) {
      const count = this.state.loadedCountByBot[this.activeRoomBotId] ?? PAGE_SIZE;
      const roomSessions = indexSessionsByBot(sessions).get(this.activeRoomBotId) ?? [];
      for (const s of roomSessions.slice(-count)) protectedIds.add(s.id);
    }

    let remaining = keys.length;
    for (const id of Array.from(this.detailLru)) {
      if (remaining <= MAX_SESSION_DETAILS) break;
      if (!(id in nextDetails)) {
        this.detailLru.delete(id);
        continue;
      }
      if (protectedIds.has(id)) continue;
      delete nextDetails[id];
      this.detailLru.delete(id);
      remaining -= 1;
    }
  }

  /**
   * Merge one or more full sessions (plus optional stream cards/pages) in a single setState.
   * Frequency x cardinality: room load / batch fetch / <= 1 rAF stream flush x batch size (1-16).
   */
  protected upsertSessionDetails(rawList: ComputerSession[], opts?: UpsertOptions) {
    const clearBot = opts?.clearLoadingOlderForBot;
    const extraCards = opts?.cards;
    const extraPages = opts?.pages;
    if (
      rawList.length === 0 &&
      !clearBot &&
      (!extraCards || extraCards.length === 0) &&
      (!extraPages || extraPages.length === 0)
    ) {
      return;
    }

    for (const card of extraCards ?? []) {
      const id = normalizeBotId(card.bot_id);
      if (this.inflightBotWork.has(id)) this.staleBotWork.add(id);
    }

    const silentIds: string[] = [];
    const kept: ComputerSession[] = [];

    for (const raw of rawList) {
      if (isSilentRun(raw)) {
        this.silent.add(raw.id);
        this.dropSessionStream(raw.id);
        this.detailLru.delete(raw.id);
        silentIds.push(raw.id);
        continue;
      }
      const cleanReply = raw.final_reply ? withoutSilentWord(raw.final_reply) : raw.final_reply;
      const stripScreen = raw.status !== "running" && raw.status !== "needs_human" && Boolean(raw.latest_screen);
      let full = raw;
      if (cleanReply !== raw.final_reply || stripScreen) {
        full = {
          ...raw,
          final_reply: cleanReply,
          ...(stripScreen ? { latest_screen: null } : {}),
        };
      }
      kept.push(full);
    }

    if (
      silentIds.length > 0 ||
      kept.length > 0 ||
      clearBot ||
      (extraCards && extraCards.length > 0) ||
      (extraPages && extraPages.length > 0)
    ) {
      this.setState((prev) => {
        let nextDetails = prev.sessionDetails;
        let detailsCopied = false;
        const copyDetails = () => {
          if (!detailsCopied) {
            nextDetails = { ...prev.sessionDetails };
            detailsCopied = true;
          }
        };

        let needsDirty = silentIds.length > 0;
        for (const sid of silentIds) {
          if (sid in nextDetails) {
            copyDetails();
            delete nextDetails[sid];
          }
        }

        let nextSessions = silentIds.length > 0 ? this.heard(prev.sessions) : prev.sessions;
        let sessionsCopied = nextSessions !== prev.sessions;
        let indexById = sessionIndexOf(nextSessions);
        const copySessions = () => {
          if (!sessionsCopied) {
            nextSessions = nextSessions.slice();
            sessionsCopied = true;
            indexById = new Map(indexById);
          }
        };

        let nextLiveScreen = prev.liveScreen;

        for (const full of kept) {
          const prevDetail = nextDetails[full.id];
          const detailChanged =
            !prevDetail ||
            (prevDetail !== full && (opts?.fromStreamEvent || !sessionDetailEqual(prevDetail, full)));
          if (detailChanged) {
            if (!needsDirty && needsFieldsChanged(prevDetail, full)) needsDirty = true;
            copyDetails();
            nextDetails[full.id] = full;
          }
          this.detailLru.delete(full.id);
          this.detailLru.add(full.id);

          const idx = indexById.get(full.id);
          if (idx === undefined) {
            copySessions();
            indexById.set(full.id, nextSessions.length);
            nextSessions.push(summaryFromDetail(full));
          } else {
            const existing = nextSessions[idx]!;
            if (visibleSummaryChanged(existing, full)) {
              copySessions();
              nextSessions[idx] = summaryFromDetail(full, existing);
            }
          }

          if (full.status === "running" || full.status === "needs_human") {
            if (full.latest_screen && nextLiveScreen?.sessionId !== full.id) {
              nextLiveScreen = { ...full.latest_screen, sessionId: full.id };
            }
          } else if (nextLiveScreen?.sessionId === full.id) {
            nextLiveScreen = null;
          }
        }

        if (detailsCopied) {
          this.evictOldSessionDetails(nextDetails, nextSessions);
        }

        let nextCardsByBot = prev.cardsByBot;
        let nextInboxCards = prev.inboxCards;
        if (extraCards && extraCards.length > 0) {
          const merged = mergeCardsIntoState(nextCardsByBot, nextInboxCards, extraCards);
          nextCardsByBot = merged.cardsByBot;
          nextInboxCards = merged.inboxCards;
        }

        const nextPagesByBot =
          extraPages && extraPages.length > 0 ? mergePagesIntoState(prev.pagesByBot, extraPages) : prev.pagesByBot;

        const nextLoadingOlder =
          clearBot && prev.loadingOlderByBot[clearBot]
            ? { ...prev.loadingOlderByBot, [clearBot]: false }
            : prev.loadingOlderByBot;

        if (
          nextSessions === prev.sessions &&
          nextDetails === prev.sessionDetails &&
          nextLiveScreen === prev.liveScreen &&
          nextCardsByBot === prev.cardsByBot &&
          nextInboxCards === prev.inboxCards &&
          nextPagesByBot === prev.pagesByBot &&
          nextLoadingOlder === prev.loadingOlderByBot
        ) {
          return prev;
        }

        if (needsDirty) this.nextStateNeedsDirty = true;

        return {
          ...prev,
          sessions: nextSessions,
          sessionDetails: nextDetails,
          liveScreen: nextLiveScreen,
          cardsByBot: nextCardsByBot,
          inboxCards: nextInboxCards,
          pagesByBot: nextPagesByBot,
          loadingOlderByBot: nextLoadingOlder,
        };
      });
    }

    for (const full of kept) this.syncStreamForSession(full, opts);
  }

  mergeCard(card: BotCard) {
    this.upsertSessionDetails([], { cards: [card] });
  }

  mergePage(page: BotPage) {
    this.upsertSessionDetails([], { pages: [page] });
  }

  /**
   * Seed the initial screen frame for a session at most once so `LiveWindow` can open.
   * Subsequent live frames flow directly through `LiveScreenClient` without touching store state.
   */
  seedLiveScreen(sessionId: string, frame: ScreenFrame) {
    this.setState((prev) => {
      if (prev.liveScreen?.sessionId === sessionId) return prev;
      return { ...prev, liveScreen: { ...frame, sessionId } };
    });
  }

  private syncLiveSubscriptions(sessions: ComputerSessionSummary[] = this.state.sessions) {
    if (this.state.reconnecting) {
      for (const id of Array.from(this.activeStreams.keys())) this.closeStream(id);
      return;
    }

    const hidden = typeof document !== "undefined" && document.hidden;
    const allRunningIds = new Set<string>();
    const activeRoomRunning: ComputerSessionSummary[] = [];
    const otherRunning: ComputerSessionSummary[] = [];
    const missingDetailIds: string[] = [];

    for (const s of sessions) {
      if (s.status === "running") {
        allRunningIds.add(s.id);
        if (this.activeRoomBotId && normalizeBotId(s.bot_id) === this.activeRoomBotId) {
          activeRoomRunning.push(s);
        } else {
          otherRunning.push(s);
        }
        if (typeof EventSource === "undefined" && !this.state.sessionDetails[s.id]) {
          missingDetailIds.push(s.id);
        }
      } else if ((s.status === "needs_human" || s.status === "paused") && !this.state.sessionDetails[s.id]) {
        missingDetailIds.push(s.id);
      }
    }

    // Prioritize active room's running sessions first, then newest background runs, capped at MAX_LIVE_STREAMS
    // so HTTP/1.1's 6-socket origin limit is never exhausted. Pause non-active-room streams when hidden.
    activeRoomRunning.sort((a, b) => b.created_at - a.created_at);
    otherRunning.sort((a, b) => b.created_at - a.created_at);
    const prioritized = hidden ? activeRoomRunning : [...activeRoomRunning, ...otherRunning];
    const desiredIds = new Set<string>();
    for (const s of prioritized) {
      if (desiredIds.size >= MAX_LIVE_STREAMS) break;
      desiredIds.add(s.id);
    }

    // Close/drop streams first to free sockets before opening new ones.
    for (const id of Array.from(this.activeStreams.keys())) {
      if (!allRunningIds.has(id)) {
        this.dropSessionStream(id);
      } else if (!desiredIds.has(id)) {
        this.closeStream(id);
      }
    }

    for (const id of desiredIds) {
      this.ensureStream(id);
    }

    if (missingDetailIds.length > 0) {
      void this.fetchSessionDetails(missingDetailIds);
    }
  }

  private ensureStream(sessionId: string) {
    if (this.activeStreams.has(sessionId)) return;

    // SSE pushes an initial `snapshot`; only fall back to HTTP GET if SSE errors or doesn't deliver one promptly.
    let gotSnapshot = Boolean(this.state.sessionDetails[sessionId]);
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;
    const clearFallback = () => {
      if (fallbackTimer !== null) {
        clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
    };
    const fetchFallback = () => {
      clearFallback();
      if (gotSnapshot || this.state.sessionDetails[sessionId]) return;
      gotSnapshot = true;
      void this.fetchSessionDetails([sessionId]);
    };
    if (!gotSnapshot && typeof EventSource !== "undefined") {
      fallbackTimer = setTimeout(fetchFallback, SNAPSHOT_FALLBACK_MS);
    }

    const close = subscribeComputerStream(sessionId, {
      onSnapshot: (snap) => {
        gotSnapshot = true;
        clearFallback();
        this.pendingStreamText.delete(sessionId);
        // A snapshot carries the run so far. Cards and pages are not in it, so they are applied first.
        const queued = this.pendingStreamEvents.get(sessionId);
        this.pendingStreamEvents.delete(sessionId);
        const kept = queued?.filter(({ eventName, data }) => {
          const kind = String(data.kind ?? data.type ?? eventName);
          return kind === "card" || kind === "page";
        });
        if (kept?.length) this.applyEventBatches([[sessionId, kept]]);
        const prevStatus = this.state.sessionDetails[snap.id]?.status;
        this.upsertSessionDetails([snap], { fromSnapshot: true });
        if (snap.status !== "running" && !this.terminalHandled.has(snap.id) && (prevStatus === undefined || prevStatus === "running")) {
          this.terminalHandled.add(snap.id);
          invalidateComputerSessions();
          void this.refreshLight();
          void this.refreshBotWork(normalizeBotId(snap.bot_id), true);
        }
      },
      onError: fetchFallback,
      onEvent: (eventName, data) => {
        const kind = String(data.kind ?? data.type ?? eventName);

        // Text / thought deltas: keep background chunks in an array and join once on subscribe/finish (O(N)).
        if (kind === "text_reset" || kind === "text_delta" || kind === "thought_delta") {
          let op: PendingTextOp | null = null;
          if (kind === "text_reset") op = { kind: "text_reset" };
          else if (kind === "text_delta" && typeof data.text === "string" && data.text) {
            op = { kind: "text_delta", text: data.text };
          } else if (kind === "thought_delta" && typeof data.thought === "string" && data.thought) {
            op = { kind: "thought_delta", thought: data.thought };
          }
          if (!op) return;
          let queue = this.pendingStreamText.get(sessionId);
          if (!queue) {
            queue = [];
            this.pendingStreamText.set(sessionId, queue);
          }
          if (op.kind === "text_reset") {
            queue.length = 0;
          }
          queue.push(op);
          if (this.streamListeners.has(sessionId)) {
            this.scheduleStreamFlush();
          }
          return;
        }

        // Terminal and handoff events commit promptly after draining earlier text/non-text events in order.
        if (kind === "done" || kind === "handoff" || kind === "needs_human") {
          this.drainPendingText(sessionId, true);
          const queued = this.pendingStreamEvents.get(sessionId) ?? [];
          this.pendingStreamEvents.delete(sessionId);
          queued.push({ eventName, data });
          this.applyEventBatches([[sessionId, queued]]);
          return;
        }

        // Other events, every bot's, batch into the shared frame flush.
        let queue = this.pendingStreamEvents.get(sessionId);
        if (!queue) {
          queue = [];
          this.pendingStreamEvents.set(sessionId, queue);
        }
        queue.push({ eventName, data });
        this.scheduleStreamFlush();
      },
    });

    this.activeStreams.set(sessionId, () => {
      clearFallback();
      close();
    });
  }

  private closeStream(sessionId: string) {
    const close = this.activeStreams.get(sessionId);
    if (close) {
      this.activeStreams.delete(sessionId);
      close();
    }
  }
}
