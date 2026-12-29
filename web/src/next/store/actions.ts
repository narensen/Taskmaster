import {
  api,
  ApiError,
  daemonReachable,
  type Bot,
  type BotCard,
  type BotUpsertPayload,
  type ComputerSession,
  type ComputerSessionSummary,
} from "../../api";
import { invalidateComputerSessions } from "../../computerSessions";
import { indexSessionsByBot, normalizeBotId } from "./selectors";
import { isNetworkError, newClientId, StoreCore } from "./storeCore";
import type { ScreenFrame } from "./types";
import { cancelComputerWait } from "./waitsApi";

export class NextStore extends StoreCore {
  private flushingQueue = false;
  private inFlightQueuedIds = new Set<string>();

  protected override onReconnected(): void {
    void this.flushQueuedMessages();
  }

  private async sendDirect(
    id: string,
    text: string,
    attachmentIds: string[] | undefined,
    clientId: string,
    showPending = true,
  ): Promise<{ ok: boolean; networkError?: boolean; reason?: string }> {
    const state = this.getState();
    const list = indexSessionsByBot(state.sessions).get(id) ?? [];
    const running = list.findLast((s) => (state.sessionDetails[s.id]?.status ?? s.status) === "running");

    // While the bot works, the same composer sends a steer.
    if (running) {
      try {
        await api.steerComputerSession(running.id, text, clientId);
        this.pushNotice("Sent to the running work.");
        await this.fetchSessionDetail(running.id);
        return { ok: true };
      } catch (err) {
        if (isNetworkError(err)) return { ok: false, networkError: true };
        const reason = err instanceof Error ? err.message : "That note did not reach the running work. Send it again.";
        this.pushNotice(reason, "error");
        return { ok: false, reason };
      }
    }

    const bot = state.bots.find((b) => b.id === id);
    const latest = list[list.length - 1];
    if (showPending) {
      this.setState((prev) => ({
        ...prev,
        pendingPromptByBot: { ...prev.pendingPromptByBot, [id]: text },
        pendingFilesByBot: { ...prev.pendingFilesByBot, [id]: attachmentIds },
      }));
    }
    try {
      const started = await api.startComputerSession({
        task: text,
        client_id: clientId,
        bot_id: id,
        harness: bot?.harness?.trim() || undefined,
        model: bot?.model?.trim() || undefined,
        parent_session_id: latest?.id,
        attachments: attachmentIds?.length ? attachmentIds : undefined,
      });
      this.upsertSessionDetail(started);
      invalidateComputerSessions();
      void this.refreshLight();
      return { ok: true };
    } catch (err) {
      if (isNetworkError(err)) return { ok: false, networkError: true };
      const reason = err instanceof Error ? err.message : "Could not send message.";
      this.pushNotice(reason, "error");
      return { ok: false, reason };
    } finally {
      if (showPending) {
        this.setState((prev) => ({
          ...prev,
          pendingPromptByBot: { ...prev.pendingPromptByBot, [id]: null },
          pendingFilesByBot: { ...prev.pendingFilesByBot, [id]: undefined },
        }));
      }
    }
  }

  async sendMessage(botId: string, rawText: string, attachmentIds?: string[]): Promise<boolean> {
    const id = normalizeBotId(botId);
    const text = rawText.trim();
    if (!text) return false;

    const clientId = newClientId();
    const { reconnecting, queuedMessages } = this.getState();
    // Behind one that still waits, so a chat keeps its order.
    const behind = queuedMessages.some((q) => q.botId === id && !q.failed);
    if (!reconnecting && daemonReachable() && behind) {
      this.enqueueMessage(clientId, id, text, attachmentIds);
      void this.flushQueuedMessages();
      return true;
    }
    if (reconnecting || !daemonReachable()) {
      this.enqueueMessage(clientId, id, text, attachmentIds);
      this.setReconnecting(true);
      return true;
    }

    const res = await this.sendDirect(id, text, attachmentIds, clientId);
    if (res.ok) return true;
    if (res.networkError) {
      this.enqueueMessage(clientId, id, text, attachmentIds);
      this.setReconnecting(true);
      return true;
    }
    return false;
  }

  /** Says something to a bot that is busy. Null when it isn't any more, so it is a new message. */
  async talkTo(sessionId: string, text: string): Promise<string | null> {
    try {
      const { say } = await api.talkComputerSession(sessionId, text);
      void this.fetchSessionDetail(sessionId);
      return say;
    } catch (err) {
      if (err instanceof ApiError && (err.status === 409 || err.status === 404)) return null;
      throw err;
    }
  }

  resendQueued(id: string) {
    this.markQueuedMessage(id, undefined);
    void this.flushQueuedMessages();
  }

  async flushQueuedMessages(): Promise<void> {
    if (this.flushingQueue) return;
    if (this.getState().reconnecting || !daemonReachable()) return;
    this.flushingQueue = true;
    try {
      while (true) {
        if (this.getState().reconnecting || !daemonReachable()) break;
        const item = this.getState().queuedMessages.find((q) => !q.failed);
        if (!item) break;
        if (this.inFlightQueuedIds.has(item.id)) break;
        this.inFlightQueuedIds.add(item.id);
        let res: { ok: boolean; networkError?: boolean; reason?: string };
        try {
          res = await this.sendDirect(item.botId, item.text, item.attachmentIds, item.id, false);
        } finally {
          this.inFlightQueuedIds.delete(item.id);
        }
        if (res.ok) {
          this.removeQueuedMessage(item.id);
        } else if (res.networkError) {
          this.setReconnecting(true);
          break;
        } else {
          // Refused, not lost: it stays in the chat for the person to send again or remove.
          this.markQueuedMessage(item.id, res.reason ?? "Could not send message.");
        }
      }
    } finally {
      this.flushingQueue = false;
    }
  }

  async cancelWait(waitId: string): Promise<boolean> {
    const key = `wait:${waitId}`;
    this.setBusy(key, true);
    try {
      await cancelComputerWait(waitId);
      this.setState((prev) => ({
        ...prev,
        waits: prev.waits.map((w) => (w.id === waitId ? { ...w, status: "cancelled" } : w)),
      }));
      await this.refreshWaits(true);
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not stop watching.", "error");
      return false;
    } finally {
      this.setBusy(key, false);
    }
  }

  async steerSession(sessionId: string, text: string): Promise<boolean> {
    try {
      await api.steerComputerSession(sessionId, text);
      this.pushNotice("Sent to the running work.");
      await this.fetchSessionDetail(sessionId);
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "That note did not reach the running work. Send it again.", "error");
      return false;
    }
  }

  async stopSession(sessionId: string): Promise<void> {
    this.setBusy(`stop:${sessionId}`, true);
    try {
      await api.cancelComputerSession(sessionId);
      await this.fetchSessionDetail(sessionId);
      invalidateComputerSessions();
      void this.refreshLight();
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not stop.", "error");
    } finally {
      this.setBusy(`stop:${sessionId}`, false);
    }
  }

  async retrySession(botId: string, session: ComputerSession | ComputerSessionSummary): Promise<void> {
    this.setBusy(`retry:${session.id}`, true);
    try {
      if (session.status === "paused") {
        const next = await api.resumeComputerSession(session.id);
        this.upsertSessionDetail(next);
      } else {
        const id = normalizeBotId(botId);
        const bot = this.getState().bots.find((b) => b.id === id);
        const started = await api.startComputerSession({
          task: session.task,
          bot_id: id,
          harness: bot?.harness?.trim() || undefined,
          model: bot?.model?.trim() || undefined,
          parent_session_id: session.parent_session_id ?? undefined,
        });
        this.upsertSessionDetail(started);
      }
      invalidateComputerSessions();
      void this.refreshLight();
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not retry.", "error");
    } finally {
      this.setBusy(`retry:${session.id}`, false);
    }
  }

  async answerHandoff(sessionId: string, handoffId: string, note?: string): Promise<boolean> {
    const key = `handoff:${sessionId}`;
    this.setBusy(key, true);
    try {
      const next = await api.resumeComputerSession(sessionId, note?.trim() || undefined, {
        handoff_id: handoffId,
      });
      this.upsertSessionDetail(next);
      invalidateComputerSessions();
      await this.refreshLight();
      return true;
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        await this.fetchSessionDetail(sessionId);
        await this.refreshLight();
      }
      this.pushNotice(err instanceof Error ? err.message : "Could not send reply.", "error");
      return false;
    } finally {
      this.setBusy(key, false);
    }
  }

  async answerCard(
    botId: string,
    cardId: string,
    body: { choice?: string[]; text?: string; skipped?: boolean; via?: string; action?: string },
  ): Promise<boolean> {
    const id = normalizeBotId(botId);
    const key = `card:${id}:${cardId}`;
    this.setBusy(key, true);
    try {
      const res = await api.answerBotCard(id, cardId, body);
      if (res.card) this.mergeCard(res.card);
      if (res.next_card) this.mergeCard(res.next_card);
      await this.refreshBotWork(id);
      if (res.routine) void this.refreshRoutines();
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not save response.", "error");
      return false;
    } finally {
      this.setBusy(key, false);
    }
  }

  async sendDraftCard(botId: string, card: BotCard): Promise<boolean> {
    const id = normalizeBotId(botId);
    const key = `card:${id}:${card.id}`;
    this.setBusy(key, true);
    try {
      const res = await api.sendBotDraftCard(id, card.id, {
        via: "tap",
        reviewed_payload: card.payload,
      });
      if (res.card) this.mergeCard(res.card);
      await this.refreshBotWork(id);
      this.pushNotice("Sent.");
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not send draft.", "error");
      return false;
    } finally {
      this.setBusy(key, false);
    }
  }

  async createBot(payload: BotUpsertPayload): Promise<Bot | null> {
    this.setBusy("bot:create", true);
    try {
      const res = await api.saveBot({
        capabilities: ["web", "memory", "docs", "computer", "browser"],
        ...payload,
      });
      await this.refreshBots();
      return res.bot;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not create bot.", "error");
      return null;
    } finally {
      this.setBusy("bot:create", false);
    }
  }

  /** Shown at once; put back when the computer did not take it. */
  async setAfk(botId: string, on: boolean): Promise<void> {
    const put = (afk: boolean) => {
      this.botsChanged();
      this.setState((prev) => ({ ...prev, bots: prev.bots.map((b) => (b.id === botId ? { ...b, afk } : b)) }));
    };
    put(on);
    try {
      await api.setAfk(botId, on);
      await this.refreshBots();
    } catch (err) {
      put(!on);
      this.pushNotice(err instanceof Error ? err.message : "Could not switch AFK Mode.", "error");
    }
  }

  async updateBot(botId: string, patch: BotUpsertPayload): Promise<Bot | null> {
    this.setBusy(`bot:${botId}`, true);
    try {
      const res = await api.updateBot(botId, patch);
      await this.refreshBots();
      return res.bot;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not save bot.", "error");
      return null;
    } finally {
      this.setBusy(`bot:${botId}`, false);
    }
  }

  async deleteBot(botId: string): Promise<boolean> {
    this.setBusy(`bot:${botId}`, true);
    try {
      await api.deleteBot(botId);
      const id = normalizeBotId(botId);
      this.setState((prev) => {
        if (!(id in prev.cardsByBot) && !(id in prev.pagesByBot)) return prev;
        const cardsByBot = { ...prev.cardsByBot };
        const pagesByBot = { ...prev.pagesByBot };
        delete cardsByBot[id];
        delete pagesByBot[id];
        return { ...prev, cardsByBot, pagesByBot };
      });
      await this.refreshBots();
      void this.refreshLight();
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not delete bot.", "error");
      return false;
    } finally {
      this.setBusy(`bot:${botId}`, false);
    }
  }

  async resetBot(botId: string): Promise<boolean> {
    this.setBusy(`bot:${botId}`, true);
    try {
      await api.resetBot(botId);
      await this.refreshBots();
      this.pushNotice("Reset to defaults.");
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not reset bot.", "error");
      return false;
    } finally {
      this.setBusy(`bot:${botId}`, false);
    }
  }

  async clearBotConversation(botId: string): Promise<void> {
    const id = normalizeBotId(botId);
    try {
      await api.clearComputerSessions(id);
      const removedIds: string[] = [];
      for (const s of this.getState().sessions) {
        if (normalizeBotId(s.bot_id) === id) removedIds.push(s.id);
      }
      for (const sid of removedIds) this.dropSessionStream(sid);
      this.setState((prev) => {
        const remaining = prev.sessions.filter((s) => normalizeBotId(s.bot_id) !== id);
        let removedDetail = false;
        const nextDetails: Record<string, ComputerSession> = {};
        for (const [k, v] of Object.entries(prev.sessionDetails)) {
          if (normalizeBotId(v.bot_id) !== id) nextDetails[k] = v;
          else removedDetail = true;
        }
        if (remaining.length === prev.sessions.length && !removedDetail) return prev;
        return { ...prev, sessions: remaining, sessionDetails: removedDetail ? nextDetails : prev.sessionDetails };
      });
      invalidateComputerSessions();
      this.pushNotice("Conversation cleared.");
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not clear conversation.", "error");
    }
  }

  async toggleRoutine(id: string, enabled: boolean): Promise<void> {
    this.setBusy(`routine:${id}`, true);
    try {
      await api.toggleComputerRoutine(id, enabled);
      await this.refreshRoutines();
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not update promise.", "error");
    } finally {
      this.setBusy(`routine:${id}`, false);
    }
  }

  async runRoutineNow(id: string): Promise<string | null> {
    this.setBusy(`routine:run:${id}`, true);
    try {
      const res = await api.runComputerRoutine(id);
      await this.refreshRoutines();
      invalidateComputerSessions();
      void this.refreshLight();
      this.pushNotice("Started.");
      return res.session_id ?? null;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not run promise.", "error");
      return null;
    } finally {
      this.setBusy(`routine:run:${id}`, false);
    }
  }

  async deleteRoutine(id: string): Promise<boolean> {
    this.setBusy(`routine:del:${id}`, true);
    try {
      await api.removeComputerRoutine(id);
      await this.refreshRoutines();
      return true;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Could not delete promise.", "error");
      return false;
    } finally {
      this.setBusy(`routine:del:${id}`, false);
    }
  }

  closeWindow(botId: string, sessionId: string) {
    const id = normalizeBotId(botId);
    this.setState((prev) => {
      if (
        !prev.takingOver &&
        prev.windowDismissedFor[id] === sessionId &&
        prev.windowForcedFor[id] === ""
      ) {
        return prev;
      }
      return {
        ...prev,
        takingOver: false,
        windowDismissedFor:
          prev.windowDismissedFor[id] === sessionId
            ? prev.windowDismissedFor
            : { ...prev.windowDismissedFor, [id]: sessionId },
        windowForcedFor:
          prev.windowForcedFor[id] === ""
            ? prev.windowForcedFor
            : { ...prev.windowForcedFor, [id]: "" },
      };
    });
  }

  reopenWindow(botId: string, sessionId: string) {
    const id = normalizeBotId(botId);
    this.setState((prev) => {
      if (prev.windowDismissedFor[id] === "" && prev.windowForcedFor[id] === sessionId) {
        return prev;
      }
      return {
        ...prev,
        windowDismissedFor:
          prev.windowDismissedFor[id] === ""
            ? prev.windowDismissedFor
            : { ...prev.windowDismissedFor, [id]: "" },
        windowForcedFor:
          prev.windowForcedFor[id] === sessionId
            ? prev.windowForcedFor
            : { ...prev.windowForcedFor, [id]: sessionId },
      };
    });
  }

  startTakeOver(_sessionId?: string) {
    this.setState({ takingOver: true });
  }

  async handBack(session?: ComputerSession | null) {
    this.setState({ takingOver: false });
    if (!session) return;
    if (session.status === "needs_human" && session.handoff?.id) {
      await this.answerHandoff(session.id, session.handoff.id);
    } else if (session.status === "running") {
      await this.steerSession(session.id, "I've handed control back — continue from here.");
    }
  }

  async sendScreenAction(body: Record<string, unknown>): Promise<ScreenFrame | null> {
    try {
      const res = await api.computerAct(body);
      if (res.screen?.data) {
        return {
          mime: res.screen.mime,
          data: res.screen.data,
          info: res.screen.info,
          hash: res.screen.hash,
          sessionId: typeof body.session_id === "string" ? body.session_id : this.getState().liveScreen?.sessionId,
        };
      }
      return null;
    } catch (err) {
      this.pushNotice(err instanceof Error ? err.message : "Screen action failed.", "error");
      return null;
    }
  }
}
