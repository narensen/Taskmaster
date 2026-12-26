import {
  api,
  type BotCard,
  type BotPage,
  type ComputerSession,
  type ComputerSessionSummary,
  type SessionNotice,
} from "../../api";
import { applyComputerStreamEvent, subscribeComputerStream } from "../../computerStream";
import { fetchComputerSessions, invalidateComputerSessions } from "../../query";
import { isSilentRun, withoutSilentWord } from "./humanize";
import { DEFAULT_BOT_ID, indexSessionsByBot, normalizeBotId } from "./selectors";
import { deepEqual, reconcileByKey } from "./structural";
import type { ScreenFrame, StoreState, StreamSlice } from "./types";

export const PAGE_SIZE = 16;

const INITIAL_STATE: StoreState = {
  ready: false,
  loading: false,
  error: null,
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
  computerCaps: null,
  liveScreen: null,
  windowDismissedFor: {},
  windowForcedFor: {},
  takingOver: false,
  pendingPromptByBot: {},
  busyAction: {},
  notices: [],
};

const EMPTY_STREAM: StreamSlice = { text: "", thought: "" };
const BG_TEXT_COMPACT_THRESHOLD = 256;
const HIDDEN_FLUSH_MS = 50;
const SNAPSHOT_FALLBACK_MS = 150;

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
  deferBackgroundRunning?: boolean;
  clearLoadingOlderForBot?: string;
  initLoadedCountForBot?: { botId: string; count: number };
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
  /** Detail-only updates for off-screen bots, promoted when their room opens or status changes. */
  private shadowDetails = new Map<string, ComputerSession>();
  private streamFlushRaf: number | null = null;
  private streamFlushTimer: ReturnType<typeof setTimeout> | null = null;
  private inflightSessionFetch = new Map<string, Promise<ComputerSession | null>>();
  private inflightBotWork = new Map<string, Promise<void>>();
  private refreshLightInFlight: Promise<void> | null = null;
  private refreshLightQueued = false;
  private pollTimer: number | null = null;
  private screenTimer: number | null = null;
  private onVisible: (() => void) | null = null;
  private activeRoomBotId: string | null = null;
  /** undefined before any room/shell sets visibility; null on non-room views; botId when a room is visible. */
  private visibleRoomBot: string | null | undefined = undefined;
  screenHash: string | undefined;
  private watched: string | null = null;
  private started = false;
  /** Runs that looked and found nothing. Only the full session says so, and the list keeps sending them. */
  private silent = new Set<string>();

  getState = (): StoreState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getStream = (sessionId: string): StreamSlice => {
    this.drainPendingText(sessionId, false);
    return this.streams.get(sessionId) ?? EMPTY_STREAM;
  };

  subscribeStream = (sessionId: string, listener: () => void): (() => void) => {
    this.drainPendingText(sessionId, false);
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

  setVisibleRoomBot(botId: string | null) {
    const normalized = botId === null ? null : normalizeBotId(botId);
    this.visibleRoomBot = normalized;
    if (normalized !== null) {
      this.activeRoomBotId = normalized;
      const promoted = this.takeShadowForBot(normalized);
      if (promoted.length > 0) this.upsertSessionDetails(promoted, { fromStreamEvent: true });
    }
  }

  private isBackgroundBot(botId?: string | null): boolean {
    if (this.visibleRoomBot === undefined) return false;
    if (this.visibleRoomBot === null) return true;
    return normalizeBotId(botId) !== this.visibleRoomBot;
  }

  private takeShadowForBot(botId: string): ComputerSession[] {
    if (this.shadowDetails.size === 0) return [];
    const list: ComputerSession[] = [];
    for (const [sid, session] of this.shadowDetails) {
      if (normalizeBotId(session.bot_id) === botId) {
        this.shadowDetails.delete(sid);
        list.push(session);
      }
    }
    return list;
  }

  setState(updater: Partial<StoreState> | ((prev: StoreState) => StoreState)) {
    if (typeof updater === "function") {
      const next = updater(this.state);
      if (next === this.state) return;
      this.state = next;
    } else {
      let changed = false;
      for (const k in updater) {
        if (!Object.hasOwn(updater, k)) continue;
        const key = k as keyof StoreState;
        if (!Object.is(this.state[key], updater[key])) {
          changed = true;
          break;
        }
      }
      if (!changed) return;
      this.state = { ...this.state, ...updater };
    }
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
      return { ...prev, busyAction: { ...prev.busyAction, [key]: busy } };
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
    this.shadowDetails.delete(sessionId);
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
   * Frequency x cardinality: <= 1 frame x (1 visible stream + active-room non-text events).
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
      const hadShadow = this.shadowDetails.has(sessionId);
      const start = this.shadowDetails.get(sessionId) ?? this.state.sessionDetails[sessionId];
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

      if (cur !== start || hadShadow) {
        this.shadowDetails.delete(sessionId);
        updatedSessions.push(cur);
      }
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
        if (r.terminal) this.closeStream(r.sessionId);
      }
      void this.fetchSessionDetails(detailIds).then(() => this.refreshLight());
      for (const botId of refreshedBots) void this.refreshBotWork(botId);
    }
  }

  pushNotice(text: string, tone: "info" | "error" = "info") {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    this.setState((prev) => ({ ...prev, notices: [...prev.notices.slice(-3), { id, text, tone }] }));
    window.setTimeout(() => this.dismissNotice(id), tone === "error" ? 6000 : 3500);
  }

  dismissNotice(id: string) {
    this.setState((prev) => {
      if (!prev.notices.some((n) => n.id === id)) return prev;
      return { ...prev, notices: prev.notices.filter((n) => n.id !== id) };
    });
  }

  start() {
    if (this.started) return;
    this.started = true;
    void this.bootstrap();
    this.onVisible = () => {
      if (document.visibilityState === "hidden") {
        // requestAnimationFrame pauses in hidden windows; flush any queued rAF batch immediately.
        if (this.streamFlushRaf !== null) {
          this.cancelStreamFlush();
          this.flushStreamFrame();
        }
        return;
      }
      if (document.visibilityState === "visible") {
        if (this.streamFlushTimer !== null) {
          this.cancelStreamFlush();
          this.flushStreamFrame();
        }
        void this.refreshLight();
      }
    };
    document.addEventListener("visibilitychange", this.onVisible);
    this.pollTimer = window.setInterval(() => {
      if (document.visibilityState === "visible") void this.refreshLight();
    }, 10_000);
  }

  stop() {
    this.started = false;
    if (this.onVisible) {
      document.removeEventListener("visibilitychange", this.onVisible);
      this.onVisible = null;
    }
    if (this.pollTimer !== null) {
      window.clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
    this.cancelStreamFlush();
    this.pendingStreamText.clear();
    this.pendingStreamEvents.clear();
    this.shadowDetails.clear();
    this.stopScreenPolling();
    for (const close of this.activeStreams.values()) close();
    this.activeStreams.clear();
  }

  async bootstrap() {
    this.setState({ loading: true, error: null });
    try {
      const [botsRes, sessRes, inboxRes, routinesRes, capsRes] = await Promise.all([
        api.bots(),
        fetchComputerSessions(true),
        api.botInbox(0).catch(() => ({ bots: [], cards: [], open_count: 0, watch_runs: [] })),
        api.computerRoutines().catch(() => ({ routines: [] })),
        api.computerStatus().catch(() => null),
      ]);
      const heardSessions = this.heard(sessRes.sessions);
      const nextDefaultBot = botsRes.default_bot_id || DEFAULT_BOT_ID;
      this.setState((prev) => ({
        ...prev,
        ready: true,
        loading: false,
        error: null,
        bots: reconcileByKey(prev.bots, botsRes.bots, idKey),
        avatars: reconcileByKey(prev.avatars, botsRes.avatars, idKey),
        capabilities: reconcileByKey(prev.capabilities, botsRes.capabilities, idKey),
        defaultBotId: nextDefaultBot,
        sessions: reconcileByKey(prev.sessions, heardSessions, idKey),
        inboxCards: reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey),
        routines: reconcileByKey(prev.routines, routinesRes.routines, idKey),
        computerCaps: deepEqual(prev.computerCaps, capsRes) ? prev.computerCaps : capsRes,
      }));
      this.syncLiveSubscriptions(sessRes.sessions);
      if (this.activeRoomBotId && this.visibleRoomBot !== null) {
        void this.loadRoom(this.activeRoomBotId, { includeInbox: false });
      }
    } catch (err) {
      this.setState({
        ready: true,
        loading: false,
        error: err instanceof Error ? err.message : "Could not reach Taskmaster.",
      });
    }
  }

  async refreshLight() {
    if (this.refreshLightInFlight) {
      this.refreshLightQueued = true;
      await this.refreshLightInFlight;
      return;
    }
    const run = (async () => {
      try {
        const [sessRes, inboxRes, routinesRes] = await Promise.all([
          fetchComputerSessions(true),
          api.botInbox(0).catch(() => null),
          api.computerRoutines().catch(() => null),
        ]);
        const heardSessions = this.heard(sessRes.sessions);
        let roomNeedsRefresh = false;
        this.setState((prev) => {
          const sessions = reconcileByKey(prev.sessions, heardSessions, idKey);
          const inboxCards = inboxRes ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
          const routines = routinesRes ? reconcileByKey(prev.routines, routinesRes.routines, idKey) : prev.routines;
          if (sessions !== prev.sessions || inboxCards !== prev.inboxCards) roomNeedsRefresh = true;
          if (sessions === prev.sessions && inboxCards === prev.inboxCards && routines === prev.routines) {
            return prev;
          }
          return { ...prev, sessions, inboxCards, routines };
        });
        this.syncLiveSubscriptions(sessRes.sessions);
        if (this.activeRoomBotId && this.visibleRoomBot !== null && roomNeedsRefresh) {
          void this.loadRoom(this.activeRoomBotId, { includeInbox: false });
        }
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
    const res = await api.bots();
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

  async refreshBotWork(botId: string, opts?: { includeInbox?: boolean }) {
    const id = normalizeBotId(botId);
    const includeInbox = opts?.includeInbox !== false;
    const inflightKey = `${id}:${includeInbox ? "1" : "0"}`;
    const existing = this.inflightBotWork.get(inflightKey);
    if (existing) return existing;

    const req = (async () => {
      const [cardsRes, pagesRes, inboxRes] = await Promise.all([
        api.botCards(id).catch(() => null),
        api.botPages(id).catch(() => null),
        includeInbox ? api.botInbox(0).catch(() => null) : Promise.resolve(null),
      ]);
      this.setState((prev) => {
        let cardsByBot = prev.cardsByBot;
        if (cardsRes) {
          const prevCards = prev.cardsByBot[id];
          if (prevCards !== undefined || cardsRes.cards.length > 0) {
            const nextCards = reconcileByKey(prevCards ?? [], cardsRes.cards, cardKey);
            if (nextCards !== prevCards) cardsByBot = { ...prev.cardsByBot, [id]: nextCards };
          }
        }
        let pagesByBot = prev.pagesByBot;
        if (pagesRes) {
          const prevPages = prev.pagesByBot[id];
          if (prevPages !== undefined || pagesRes.pages.length > 0) {
            const nextPages = reconcileByKey(prevPages ?? [], pagesRes.pages, idKey);
            if (nextPages !== prevPages) pagesByBot = { ...prev.pagesByBot, [id]: nextPages };
          }
        }
        const inboxCards = inboxRes ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
        if (cardsByBot === prev.cardsByBot && pagesByBot === prev.pagesByBot && inboxCards === prev.inboxCards) {
          return prev;
        }
        return { ...prev, cardsByBot, pagesByBot, inboxCards };
      });
    })();
    this.inflightBotWork.set(inflightKey, req);
    try {
      await req;
    } finally {
      if (this.inflightBotWork.get(inflightKey) === req) this.inflightBotWork.delete(inflightKey);
    }
  }

  async loadRoom(botId: string, opts?: { includeInbox?: boolean }) {
    const id = normalizeBotId(botId);
    this.activeRoomBotId = id;
    this.visibleRoomBot = id;
    const count = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
    const promoted = this.takeShadowForBot(id);
    const needInitCount = this.state.loadedCountByBot[id] === undefined;
    if (promoted.length > 0 || needInitCount) {
      this.upsertSessionDetails(promoted, {
        fromStreamEvent: true,
        initLoadedCountForBot: needInitCount ? { botId: id, count } : undefined,
      });
    }
    void this.refreshBotWork(id, opts);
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

  async ensureSessionLoaded(botId: string, sessionId: string) {
    const id = normalizeBotId(botId);
    const shadow = this.shadowDetails.get(sessionId);
    if (shadow) {
      this.shadowDetails.delete(sessionId);
      this.upsertSessionDetails([shadow], { fromStreamEvent: true });
    }
    const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
    const idx = list.findIndex((s) => s.id === sessionId);
    if (idx >= 0) {
      const needed = list.length - idx;
      const cur = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
      if (needed > cur) {
        this.setState((prev) => ({ ...prev, loadedCountByBot: { ...prev.loadedCountByBot, [id]: needed } }));
      }
    }
    await this.fetchSessionDetail(sessionId);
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
    const settled = await Promise.all(unique.map((id) => this.fetchRawSession(id)));
    const out: ComputerSession[] = [];
    for (const item of settled) if (item) out.push(item);
    return out;
  }

  async fetchSessionDetails(
    sessionIds: string[],
    opts?: { deferBackgroundRunning?: boolean },
  ): Promise<ComputerSession[]> {
    const fetched = await this.fetchRawSessions(sessionIds);
    if (fetched.length > 0) this.upsertSessionDetails(fetched, opts);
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
      if (opts?.fromSnapshot) {
        this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
      } else if (!opts?.fromStreamEvent && !this.streams.has(full.id) && !this.pendingStreamText.has(full.id)) {
        this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
      }
      this.ensureStream(full.id);
    } else {
      this.clearStream(full.id);
      this.closeStream(full.id);
    }
  }

  /**
   * Merge one or more full sessions (plus optional stream cards/pages) in a single setState.
   * Frequency x cardinality: room load / batch fetch / <= 1 rAF stream flush x batch size (1-16).
   */
  protected upsertSessionDetails(rawList: ComputerSession[], opts?: UpsertOptions) {
    const clearBot = opts?.clearLoadingOlderForBot;
    const initLoaded = opts?.initLoadedCountForBot;
    const extraCards = opts?.cards;
    const extraPages = opts?.pages;
    if (
      rawList.length === 0 &&
      !clearBot &&
      !initLoaded &&
      (!extraCards || extraCards.length === 0) &&
      (!extraPages || extraPages.length === 0)
    ) {
      return;
    }

    const silentIds: string[] = [];
    const kept: ComputerSession[] = [];
    const deferredBackground: ComputerSession[] = [];

    for (const raw of rawList) {
      if (isSilentRun(raw)) {
        this.silent.add(raw.id);
        this.dropSessionStream(raw.id);
        silentIds.push(raw.id);
        continue;
      }
      const cleanReply = raw.final_reply ? withoutSilentWord(raw.final_reply) : raw.final_reply;
      const full = cleanReply !== raw.final_reply ? { ...raw, final_reply: cleanReply } : raw;

      // Running background sessions already in state.sessions stay in shadowDetails
      // until their room opens or their visible summary changes.
      if (opts?.deferBackgroundRunning && full.status === "running" && this.isBackgroundBot(full.bot_id)) {
        const idx = sessionIndexOf(this.state.sessions).get(full.id);
        const existingSummary = idx !== undefined ? this.state.sessions[idx] : undefined;
        if (existingSummary && !visibleSummaryChanged(existingSummary, full)) {
          this.shadowDetails.set(full.id, full);
          deferredBackground.push(full);
          continue;
        }
      }
      this.shadowDetails.delete(full.id);
      kept.push(full);
    }

    if (
      silentIds.length > 0 ||
      kept.length > 0 ||
      clearBot ||
      initLoaded ||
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
            (prevDetail !== full && (opts?.fromStreamEvent || !deepEqual(prevDetail, full)));
          if (detailChanged) {
            copyDetails();
            nextDetails[full.id] = full;
          }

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

          if (
            (full.status === "running" || full.status === "needs_human") &&
            full.latest_screen &&
            nextLiveScreen?.sessionId !== full.id
          ) {
            nextLiveScreen = { ...full.latest_screen, sessionId: full.id };
          }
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

        const nextLoadedCount =
          initLoaded && prev.loadedCountByBot[initLoaded.botId] === undefined
            ? { ...prev.loadedCountByBot, [initLoaded.botId]: initLoaded.count }
            : prev.loadedCountByBot;

        if (
          nextSessions === prev.sessions &&
          nextDetails === prev.sessionDetails &&
          nextLiveScreen === prev.liveScreen &&
          nextCardsByBot === prev.cardsByBot &&
          nextInboxCards === prev.inboxCards &&
          nextPagesByBot === prev.pagesByBot &&
          nextLoadingOlder === prev.loadingOlderByBot &&
          nextLoadedCount === prev.loadedCountByBot
        ) {
          return prev;
        }

        return {
          ...prev,
          sessions: nextSessions,
          sessionDetails: nextDetails,
          liveScreen: nextLiveScreen,
          cardsByBot: nextCardsByBot,
          inboxCards: nextInboxCards,
          pagesByBot: nextPagesByBot,
          loadingOlderByBot: nextLoadingOlder,
          loadedCountByBot: nextLoadedCount,
        };
      });
    }

    for (const full of kept) this.syncStreamForSession(full, opts);
    for (const full of deferredBackground) this.syncStreamForSession(full, opts);
  }

  mergeCard(card: BotCard) {
    this.upsertSessionDetails([], { cards: [card] });
  }

  mergePage(page: BotPage) {
    this.upsertSessionDetails([], { pages: [page] });
  }

  /** One open room × one small frame every 1.4 s, and nothing when the picture has not changed. */
  startScreenPolling(sessionId: string) {
    if (this.screenTimer !== null && this.watched === sessionId) return;
    this.stopScreenPolling();
    this.watched = sessionId;
    this.screenHash = undefined;
    const tick = () => {
      if (document.hidden) return;
      void api
        .computerScreen({ compact: true, since_hash: this.screenHash, watch: !this.state.takingOver })
        .then((res) => {
          if (this.watched !== sessionId) return;
          if (res.hash) this.screenHash = res.hash;
          if (!res.unchanged && res.data) {
            const frame: ScreenFrame = { mime: res.mime, data: res.data, info: res.info, hash: res.hash, sessionId };
            this.setState({ liveScreen: frame });
          }
        })
        .catch(() => {});
    };
    tick();
    this.screenTimer = window.setInterval(tick, 1400);
  }

  stopScreenPolling() {
    this.watched = null;
    if (this.screenTimer !== null) {
      window.clearInterval(this.screenTimer);
      this.screenTimer = null;
    }
  }

  private syncLiveSubscriptions(sessions: ComputerSessionSummary[]) {
    const liveIds = new Set<string>();
    const missingDetailIds: string[] = [];
    for (const s of sessions) {
      if (s.status === "running") {
        liveIds.add(s.id);
        this.ensureStream(s.id);
        if (typeof EventSource === "undefined" && !this.state.sessionDetails[s.id] && !this.shadowDetails.has(s.id)) {
          missingDetailIds.push(s.id);
        }
      } else if ((s.status === "needs_human" || s.status === "paused") && !this.state.sessionDetails[s.id]) {
        missingDetailIds.push(s.id);
      }
    }
    if (missingDetailIds.length > 0) {
      void this.fetchSessionDetails(missingDetailIds, { deferBackgroundRunning: true });
    }
    for (const id of this.activeStreams.keys()) {
      if (!liveIds.has(id)) this.closeStream(id);
    }
    for (const id of Array.from(this.shadowDetails.keys())) {
      if (!liveIds.has(id)) this.shadowDetails.delete(id);
    }
  }

  private ensureStream(sessionId: string) {
    if (this.activeStreams.has(sessionId)) return;

    // SSE pushes an initial `snapshot`; only fall back to HTTP GET if SSE errors or doesn't deliver one promptly.
    let gotSnapshot = Boolean(this.state.sessionDetails[sessionId] || this.shadowDetails.has(sessionId));
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;
    const clearFallback = () => {
      if (fallbackTimer !== null) {
        clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
    };
    const fetchFallback = () => {
      clearFallback();
      if (gotSnapshot || this.state.sessionDetails[sessionId] || this.shadowDetails.has(sessionId)) return;
      gotSnapshot = true;
      void this.fetchSessionDetails([sessionId], { deferBackgroundRunning: true });
    };
    if (!gotSnapshot && typeof EventSource !== "undefined") {
      fallbackTimer = setTimeout(fetchFallback, SNAPSHOT_FALLBACK_MS);
    }

    const close = subscribeComputerStream(sessionId, {
      onSnapshot: (snap) => {
        gotSnapshot = true;
        clearFallback();
        this.pendingStreamText.delete(sessionId);
        this.pendingStreamEvents.delete(sessionId);
        this.shadowDetails.delete(sessionId);
        this.upsertSessionDetails([snap], { fromSnapshot: true, deferBackgroundRunning: true });
        if (snap.status !== "running") {
          invalidateComputerSessions();
          void this.refreshLight();
          void this.refreshBotWork(normalizeBotId(snap.bot_id));
        }
      },
      onError: fetchFallback,
      onEvent: (eventName, data) => {
        const kind = String(data.kind ?? data.type ?? eventName);

        // Text / thought deltas: only schedule a frame flush when a component listens to this stream.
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
          queue.push(op);
          if (this.streamListeners.has(sessionId)) {
            this.scheduleStreamFlush();
          } else if (queue.length >= BG_TEXT_COMPACT_THRESHOLD) {
            this.drainPendingText(sessionId, false);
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

        // Detail-only events for off-screen bots fold into shadowDetails with zero React work.
        if (kind !== "card" && kind !== "page") {
          const base = this.shadowDetails.get(sessionId) ?? this.state.sessionDetails[sessionId];
          if (base && this.isBackgroundBot(base.bot_id)) {
            const eff = applySessionStreamOp(base, eventName, data);
            if (!eff.card && !eff.page && !eff.needsRefresh && !eff.terminal) {
              if (eff.next !== base) this.shadowDetails.set(sessionId, eff.next);
              return;
            }
          }
        }

        // Active-room non-text events (and cross-bot cards/pages) batch into the shared frame flush.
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
