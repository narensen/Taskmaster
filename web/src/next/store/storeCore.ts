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
import { deepEqual, reconcileByKey, reconcileList } from "./structural";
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

const cardKey = (c: BotCard) => `${normalizeBotId(c.bot_id)}:${c.id}`;
const idKey = <T extends { id: string }>(item: T) => item.id;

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

interface UpsertOptions {
  fromStreamEvent?: boolean;
  fromSnapshot?: boolean;
  clearLoadingOlderForBot?: string;
}

export class StoreCore {
  private state: StoreState = INITIAL_STATE;
  private listeners = new Set<() => void>();
  private streams = new Map<string, StreamSlice>();
  private streamListeners = new Map<string, Set<() => void>>();
  private activeStreams = new Map<string, () => void>();
  private inflightSessionFetch = new Map<string, Promise<ComputerSession | null>>();
  private inflightBotWork = new Map<string, Promise<void>>();
  private refreshLightInFlight: Promise<void> | null = null;
  private refreshLightQueued = false;
  private pollTimer: number | null = null;
  private screenTimer: number | null = null;
  private onVisible: (() => void) | null = null;
  private activeRoomBotId: string | null = null;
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

  getStream = (sessionId: string): StreamSlice => this.streams.get(sessionId) ?? EMPTY_STREAM;

  subscribeStream = (sessionId: string, listener: () => void): (() => void) => {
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
    let dropped = false;
    for (let i = 0; i < sessions.length; i++) {
      if (this.silent.has(sessions[i]!.id)) {
        dropped = true;
        break;
      }
    }
    return dropped ? sessions.filter((s) => !this.silent.has(s.id)) : sessions;
  }

  setBusy(key: string, busy: boolean) {
    this.setState((prev) => {
      if (Boolean(prev.busyAction[key]) === busy) return prev;
      return { ...prev, busyAction: { ...prev.busyAction, [key]: busy } };
    });
  }

  private setStream(sessionId: string, slice: StreamSlice) {
    const prev = this.streams.get(sessionId);
    if (prev && prev.text === slice.text && prev.thought === slice.thought) return;
    this.streams.set(sessionId, slice);
    const set = this.streamListeners.get(sessionId);
    if (set) for (const listener of set) listener();
  }

  private clearStream(sessionId: string) {
    if (!this.streams.has(sessionId)) return;
    this.streams.delete(sessionId);
    const set = this.streamListeners.get(sessionId);
    if (set) for (const listener of set) listener();
  }

  protected dropSessionStream(sessionId: string) {
    this.clearStream(sessionId);
    this.closeStream(sessionId);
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
      if (document.visibilityState === "visible") void this.refreshLight();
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
      if (this.activeRoomBotId) void this.loadRoom(this.activeRoomBotId, { includeInbox: false });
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
        this.setState((prev) => {
          const sessions = reconcileByKey(prev.sessions, heardSessions, idKey);
          const inboxCards = inboxRes ? reconcileByKey(prev.inboxCards, inboxRes.cards, cardKey) : prev.inboxCards;
          const routines = routinesRes ? reconcileByKey(prev.routines, routinesRes.routines, idKey) : prev.routines;
          if (sessions === prev.sessions && inboxCards === prev.inboxCards && routines === prev.routines) {
            return prev;
          }
          return { ...prev, sessions, inboxCards, routines };
        });
        this.syncLiveSubscriptions(sessRes.sessions);
        if (this.activeRoomBotId) void this.loadRoom(this.activeRoomBotId, { includeInbox: false });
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
    const count = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
    if (!this.state.loadedCountByBot[id]) {
      this.setState((prev) => {
        if (prev.loadedCountByBot[id] !== undefined) return prev;
        return { ...prev, loadedCountByBot: { ...prev.loadedCountByBot, [id]: count } };
      });
    }
    void this.refreshBotWork(id, opts);
    const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
    const missing = list.slice(-count).filter((s) => !this.state.sessionDetails[s.id]);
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
    for (const item of settled) {
      if (item) out.push(item);
    }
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

  /**
   * Merge one or more full sessions in a single setState.
   * Frequency x cardinality: room load / batch fetch / stream event x batch size (typically 1-16).
   */
  protected upsertSessionDetails(rawList: ComputerSession[], opts?: UpsertOptions) {
    const clearBot = opts?.clearLoadingOlderForBot;
    if (rawList.length === 0 && !clearBot) return;

    const silentIds: string[] = [];
    const kept: ComputerSession[] = [];
    for (const raw of rawList) {
      if (isSilentRun(raw)) {
        this.silent.add(raw.id);
        this.clearStream(raw.id);
        this.closeStream(raw.id);
        silentIds.push(raw.id);
      } else {
        const cleanReply = raw.final_reply ? withoutSilentWord(raw.final_reply) : raw.final_reply;
        kept.push(cleanReply !== raw.final_reply ? { ...raw, final_reply: cleanReply } : raw);
      }
    }

    this.setState((prev) => {
      let nextDetails = prev.sessionDetails;
      let detailsCopied = false;
      const ensureDetailsCopy = () => {
        if (!detailsCopied) {
          nextDetails = { ...prev.sessionDetails };
          detailsCopied = true;
        }
      };

      for (const sid of silentIds) {
        if (sid in nextDetails) {
          ensureDetailsCopy();
          delete nextDetails[sid];
        }
      }

      let nextSessions = silentIds.length > 0 ? this.heard(prev.sessions) : prev.sessions;
      let sessionsCopied = nextSessions !== prev.sessions;
      let indexById: Map<string, number> | null = null;
      const ensureIndex = () => {
        if (!indexById) {
          indexById = new Map<string, number>();
          for (let i = 0; i < nextSessions.length; i++) indexById.set(nextSessions[i]!.id, i);
        }
        return indexById;
      };
      const ensureSessionsCopy = () => {
        if (!sessionsCopied) {
          nextSessions = nextSessions.slice();
          sessionsCopied = true;
        }
      };

      let nextLiveScreen = prev.liveScreen;

      for (const full of kept) {
        const prevDetail = nextDetails[full.id];
        if (!prevDetail || (prevDetail !== full && !deepEqual(prevDetail, full))) {
          ensureDetailsCopy();
          nextDetails[full.id] = full;
        }

        const idx = ensureIndex().get(full.id);
        if (idx === undefined) {
          ensureSessionsCopy();
          const summary = summaryFromDetail(full);
          ensureIndex().set(full.id, nextSessions.length);
          nextSessions.push(summary);
        } else {
          const existing = nextSessions[idx]!;
          if (visibleSummaryChanged(existing, full)) {
            ensureSessionsCopy();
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

      let nextLoadingOlder = prev.loadingOlderByBot;
      if (clearBot && prev.loadingOlderByBot[clearBot]) {
        nextLoadingOlder = { ...prev.loadingOlderByBot, [clearBot]: false };
      }

      if (
        nextSessions === prev.sessions &&
        nextDetails === prev.sessionDetails &&
        nextLiveScreen === prev.liveScreen &&
        nextLoadingOlder === prev.loadingOlderByBot
      ) {
        return prev;
      }

      return {
        ...prev,
        sessions: nextSessions,
        sessionDetails: nextDetails,
        liveScreen: nextLiveScreen,
        loadingOlderByBot: nextLoadingOlder,
      };
    });

    for (const full of kept) {
      if (full.status === "running") {
        if (opts?.fromSnapshot) {
          this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
        } else if (!opts?.fromStreamEvent && !this.streams.has(full.id)) {
          this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
        }
        this.ensureStream(full.id);
      } else {
        this.clearStream(full.id);
        this.closeStream(full.id);
      }
    }
  }

  mergeCard(card: BotCard) {
    const botId = normalizeBotId(card.bot_id);
    this.setState((prev) => {
      const existing = prev.cardsByBot[botId] ?? [];
      const nextBotRaw = [...existing.filter((c) => c.id !== card.id), card];
      const nextBot = reconcileByKey(existing, nextBotRaw, cardKey);
      const filteredInbox = prev.inboxCards.filter((c) => !(c.id === card.id && normalizeBotId(c.bot_id) === botId));
      const nextInboxRaw = card.status === "open" ? [...filteredInbox, card] : filteredInbox;
      const nextInbox = reconcileByKey(prev.inboxCards, nextInboxRaw, cardKey);
      if (nextBot === existing && prev.cardsByBot[botId] !== undefined && nextInbox === prev.inboxCards) {
        return prev;
      }
      return {
        ...prev,
        cardsByBot: nextBot === existing && prev.cardsByBot[botId] !== undefined
          ? prev.cardsByBot
          : { ...prev.cardsByBot, [botId]: nextBot },
        inboxCards: nextInbox,
      };
    });
  }

  mergePage(page: BotPage) {
    const botId = normalizeBotId(page.bot_id);
    this.setState((prev) => {
      const existing = prev.pagesByBot[botId] ?? [];
      const nextPages = reconcileList(existing, [page, ...existing.filter((p) => p.id !== page.id)]);
      if (nextPages === existing && prev.pagesByBot[botId] !== undefined) return prev;
      return {
        ...prev,
        pagesByBot: { ...prev.pagesByBot, [botId]: nextPages },
      };
    });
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
        if (!this.state.sessionDetails[s.id]) missingDetailIds.push(s.id);
      } else if ((s.status === "needs_human" || s.status === "paused") && !this.state.sessionDetails[s.id]) {
        missingDetailIds.push(s.id);
      }
    }
    if (missingDetailIds.length > 0) {
      void this.fetchSessionDetails(missingDetailIds);
    }
    for (const id of this.activeStreams.keys()) {
      if (!liveIds.has(id)) this.closeStream(id);
    }
  }

  private ensureStream(sessionId: string) {
    if (this.activeStreams.has(sessionId)) return;
    let raf: number | null = null;
    const pendingText: Array<{ kind: string; text?: string; thought?: string }> = [];

    const flushStreamText = () => {
      raf = null;
      if (pendingText.length === 0) return;
      const batch = pendingText.splice(0, pendingText.length);
      let { text, thought } = this.getStream(sessionId);
      for (const item of batch) {
        if (item.kind === "text_reset") text = "";
        else if (item.kind === "text_delta" && item.text) text += item.text;
        else if (item.kind === "thought_delta" && item.thought) thought += item.thought;
      }
      this.setStream(sessionId, { text, thought });
    };

    const close = subscribeComputerStream(sessionId, {
      onSnapshot: (snap) => {
        pendingText.length = 0;
        this.upsertSessionDetails([snap], { fromSnapshot: true });
        if (snap.status !== "running") {
          invalidateComputerSessions();
          void this.refreshLight();
          void this.refreshBotWork(normalizeBotId(snap.bot_id));
        }
      },
      onEvent: (eventName, data) => {
        const kind = String(data.kind ?? data.type ?? eventName);
        if (kind === "text_delta" || kind === "thought_delta" || kind === "text_reset") {
          pendingText.push({
            kind,
            text: typeof data.text === "string" ? data.text : undefined,
            thought: typeof data.thought === "string" ? data.thought : undefined,
          });
          if (raf === null) raf = window.requestAnimationFrame(flushStreamText);
          return;
        }
        if (kind === "notice" && typeof data.text === "string" && data.text.trim()) {
          const cur = this.state.sessionDetails[sessionId];
          if (cur) {
            const notice: SessionNotice = {
              at: typeof data.at === "number" ? data.at : Math.floor(Date.now() / 1000),
              text: data.text.trim(),
            };
            this.upsertSessionDetails([{ ...cur, notices: [...(cur.notices ?? []), notice] }], { fromStreamEvent: true });
          }
          return;
        }
        const cur = this.state.sessionDetails[sessionId];
        if (cur) {
          const eff = applyComputerStreamEvent(cur, eventName, data);
          if (eff.next !== cur) this.upsertSessionDetails([eff.next], { fromStreamEvent: true });
          if (eff.card) this.mergeCard(eff.card);
          if (eff.page) this.mergePage(eff.page);
          if (eff.needsRefresh || eff.terminal) {
            invalidateComputerSessions();
            void this.fetchSessionDetail(sessionId).then(() => this.refreshLight());
            void this.refreshBotWork(normalizeBotId(cur.bot_id));
          }
          if (eff.terminal) this.closeStream(sessionId);
        } else if (kind === "done" || kind === "handoff" || kind === "needs_human") {
          void this.fetchSessionDetail(sessionId).then(() => this.refreshLight());
        }
      },
    });

    this.activeStreams.set(sessionId, () => {
      if (raf !== null) window.cancelAnimationFrame(raf);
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
