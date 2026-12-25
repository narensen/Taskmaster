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

export class StoreCore {
  private state: StoreState = INITIAL_STATE;
  private listeners = new Set<() => void>();
  private streams = new Map<string, StreamSlice>();
  private streamListeners = new Map<string, Set<() => void>>();
  private activeStreams = new Map<string, () => void>();
  private inflightSessionFetch = new Set<string>();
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
    const next = typeof updater === "function" ? updater(this.state) : { ...this.state, ...updater };
    if (next === this.state) return;
    this.state = next;
    for (const listener of this.listeners) listener();
  }

  private heard(sessions: ComputerSessionSummary[]): ComputerSessionSummary[] {
    return this.silent.size > 0 ? sessions.filter((s) => !this.silent.has(s.id)) : sessions;
  }

  setBusy(key: string, busy: boolean) {
    this.setState((prev) => ({ ...prev, busyAction: { ...prev.busyAction, [key]: busy } }));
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

  pushNotice(text: string, tone: "info" | "error" = "info") {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    this.setState((prev) => ({ ...prev, notices: [...prev.notices.slice(-3), { id, text, tone }] }));
    window.setTimeout(() => this.dismissNotice(id), tone === "error" ? 6000 : 3500);
  }

  dismissNotice(id: string) {
    this.setState((prev) => ({ ...prev, notices: prev.notices.filter((n) => n.id !== id) }));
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
      this.setState((prev) => ({
        ...prev,
        ready: true,
        loading: false,
        error: null,
        bots: botsRes.bots,
        avatars: botsRes.avatars,
        capabilities: botsRes.capabilities,
        defaultBotId: botsRes.default_bot_id || DEFAULT_BOT_ID,
        sessions: this.heard(sessRes.sessions),
        inboxCards: inboxRes.cards,
        routines: routinesRes.routines,
        computerCaps: capsRes,
      }));
      this.syncLiveSubscriptions(sessRes.sessions);
      if (this.activeRoomBotId) void this.loadRoom(this.activeRoomBotId);
    } catch (err) {
      this.setState({
        ready: true,
        loading: false,
        error: err instanceof Error ? err.message : "Could not reach Taskmaster.",
      });
    }
  }

  async refreshLight() {
    try {
      const [sessRes, inboxRes, routinesRes] = await Promise.all([
        fetchComputerSessions(true),
        api.botInbox(0).catch(() => null),
        api.computerRoutines().catch(() => null),
      ]);
      this.setState((prev) => ({
        ...prev,
        sessions: this.heard(sessRes.sessions),
        inboxCards: inboxRes ? inboxRes.cards : prev.inboxCards,
        routines: routinesRes ? routinesRes.routines : prev.routines,
      }));
      this.syncLiveSubscriptions(sessRes.sessions);
      for (const s of sessRes.sessions) {
        if ((s.status === "needs_human" || s.status === "paused") && !this.state.sessionDetails[s.id]) {
          void this.fetchSessionDetail(s.id);
        }
      }
      if (this.activeRoomBotId) void this.loadRoom(this.activeRoomBotId);
    } catch {
      // Keep current state on background poll hiccup.
    }
  }

  async refreshBots() {
    const res = await api.bots();
    this.setState({
      bots: res.bots,
      avatars: res.avatars,
      capabilities: res.capabilities,
      defaultBotId: res.default_bot_id || DEFAULT_BOT_ID,
    });
  }

  async refreshRoutines() {
    const res = await api.computerRoutines();
    this.setState({ routines: res.routines });
  }

  async refreshBotWork(botId: string) {
    const id = normalizeBotId(botId);
    const [cardsRes, pagesRes, inboxRes] = await Promise.all([
      api.botCards(id).catch(() => null),
      api.botPages(id).catch(() => null),
      api.botInbox(0).catch(() => null),
    ]);
    this.setState((prev) => ({
      ...prev,
      cardsByBot: cardsRes ? { ...prev.cardsByBot, [id]: cardsRes.cards } : prev.cardsByBot,
      pagesByBot: pagesRes ? { ...prev.pagesByBot, [id]: pagesRes.pages } : prev.pagesByBot,
      inboxCards: inboxRes ? inboxRes.cards : prev.inboxCards,
    }));
  }

  async loadRoom(botId: string) {
    const id = normalizeBotId(botId);
    this.activeRoomBotId = id;
    const count = this.state.loadedCountByBot[id] ?? PAGE_SIZE;
    if (!this.state.loadedCountByBot[id]) {
      this.setState((prev) => ({ ...prev, loadedCountByBot: { ...prev.loadedCountByBot, [id]: count } }));
    }
    void this.refreshBotWork(id);
    const list = indexSessionsByBot(this.state.sessions).get(id) ?? [];
    const missing = list.slice(-count).filter((s) => !this.state.sessionDetails[s.id]);
    await Promise.all(missing.map((s) => this.fetchSessionDetail(s.id)));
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
    await Promise.all(list.slice(-nextCount, list.length - cur).map((s) => this.fetchSessionDetail(s.id)));
    this.setState((prev) => ({
      ...prev,
      loadingOlderByBot: { ...prev.loadingOlderByBot, [id]: false },
    }));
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

  async fetchSessionDetail(sessionId: string): Promise<ComputerSession | null> {
    if (this.inflightSessionFetch.has(sessionId)) return this.state.sessionDetails[sessionId] ?? null;
    this.inflightSessionFetch.add(sessionId);
    try {
      const full = await api.getComputerSession(sessionId);
      this.upsertSessionDetail(full);
      return full;
    } catch {
      return null;
    } finally {
      this.inflightSessionFetch.delete(sessionId);
    }
  }

  upsertSessionDetail(raw: ComputerSession) {
    if (isSilentRun(raw)) {
      this.silent.add(raw.id);
      this.clearStream(raw.id);
      this.closeStream(raw.id);
      this.setState((prev) => {
        const { [raw.id]: _gone, ...sessionDetails } = prev.sessionDetails;
        return { ...prev, sessions: this.heard(prev.sessions), sessionDetails };
      });
      return;
    }
    const full = raw.final_reply ? { ...raw, final_reply: withoutSilentWord(raw.final_reply) } : raw;
    const summary: ComputerSessionSummary = {
      id: full.id,
      bot_id: full.bot_id,
      bot_name: full.bot_name,
      bot_avatar: full.bot_avatar,
      origin: full.origin,
      title: full.title,
      notices: full.notices,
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
      status_line: full.job?.status_line,
      latest_milestone: full.job?.milestones?.[full.job.milestones.length - 1]?.text ?? null,
    };
    this.setState((prev) => {
      const exists = prev.sessions.some((s) => s.id === full.id);
      const sessions = exists
        ? prev.sessions.map((s) => (s.id === full.id ? { ...s, ...summary } : s))
        : [...prev.sessions, summary];
      const liveScreen =
        full.status === "running" || full.status === "needs_human"
          ? (full.latest_screen && prev.liveScreen?.sessionId !== full.id
            ? { ...full.latest_screen, sessionId: full.id }
            : prev.liveScreen)
          : prev.liveScreen;
      return {
        ...prev,
        sessions,
        sessionDetails: { ...prev.sessionDetails, [full.id]: full },
        liveScreen,
      };
    });
    if (full.status === "running") {
      this.setStream(full.id, { text: full.stream_text ?? "", thought: full.stream_thought ?? "" });
      this.ensureStream(full.id);
    } else {
      this.clearStream(full.id);
      this.closeStream(full.id);
    }
  }

  mergeCard(card: BotCard) {
    const botId = normalizeBotId(card.bot_id);
    this.setState((prev) => {
      const existing = prev.cardsByBot[botId] ?? [];
      const nextBot = [...existing.filter((c) => c.id !== card.id), card];
      const nextInbox =
        card.status === "open"
          ? [...prev.inboxCards.filter((c) => !(c.id === card.id && normalizeBotId(c.bot_id) === botId)), card]
          : prev.inboxCards.filter((c) => !(c.id === card.id && normalizeBotId(c.bot_id) === botId));
      return {
        ...prev,
        cardsByBot: { ...prev.cardsByBot, [botId]: nextBot },
        inboxCards: nextInbox,
      };
    });
  }

  mergePage(page: BotPage) {
    const botId = normalizeBotId(page.bot_id);
    this.setState((prev) => {
      const existing = prev.pagesByBot[botId] ?? [];
      return {
        ...prev,
        pagesByBot: { ...prev.pagesByBot, [botId]: [page, ...existing.filter((p) => p.id !== page.id)] },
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
    for (const s of sessions) {
      if (s.status === "running") {
        liveIds.add(s.id);
        this.ensureStream(s.id);
        if (!this.state.sessionDetails[s.id]) void this.fetchSessionDetail(s.id);
      } else if ((s.status === "needs_human" || s.status === "paused") && !this.state.sessionDetails[s.id]) {
        void this.fetchSessionDetail(s.id);
      }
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
        this.upsertSessionDetail(snap);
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
            this.upsertSessionDetail({ ...cur, notices: [...(cur.notices ?? []), notice] });
          }
          return;
        }
        const cur = this.state.sessionDetails[sessionId];
        if (cur) {
          const eff = applyComputerStreamEvent(cur, eventName, data);
          if (eff.next !== cur) this.upsertSessionDetail(eff.next);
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
