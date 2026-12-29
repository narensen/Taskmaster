import assert from "node:assert/strict";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../../..");

function makeSummary(overrides = {}) {
  return {
    id: "s-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    origin: "user",
    notices: [],
    task: "Check status",
    harness: "claude",
    model: "m",
    status: "done",
    created_at: Math.floor(Date.now() / 1000) - 60,
    parent_session_id: null,
    agent_count: 0,
    step_count: 1,
    error: null,
    handoff: null,
    verification: null,
    ...overrides,
  };
}

function makeDetail(summary, overrides = {}) {
  return {
    ...summary,
    agents: [],
    steps: [{ seq: 1, ts: summary.created_at, agent: "main", tool: "computer_files", summary: "Read", ok: true }],
    latest_screen: null,
    final_reply: summary.status === "done" ? "All set." : "",
    stream_text: "",
    stream_thought: "",
    limit: null,
    ...overrides,
  };
}

function makeState(overrides = {}) {
  return {
    ready: true,
    loading: false,
    error: null,
    bots: [],
    avatars: [],
    capabilities: [],
    defaultBotId: "taskmaster-pa",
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
    pendingFilesByBot: {},
    busyAction: {},
    notices: [],
    ...overrides,
  };
}

describe("roomSelectors narrow subscriptions", () => {
  let server;
  let mod;

  before(async () => {
    server = await createServer({
      root: WEB_ROOT,
      server: { middlewareMode: true, hmr: false },
      appType: "custom",
      logLevel: "error",
    });
    mod = await server.ssrLoadModule("/src/next/room/roomSelectors.ts");
  });

  after(async () => {
    await server?.close();
  });

  it("keeps open-room slices equal when another bot updates sessions, steps, routines, or screen", () => {
    const s1 = makeSummary({ id: "s-1", bot_id: "taskmaster-pa", status: "done" });
    const sLive = makeSummary({ id: "live-1", bot_id: "taskmaster-pa", status: "running", created_at: Math.floor(Date.now() / 1000) });
    const other = makeSummary({ id: "live-2", bot_id: "scout-bot", status: "running" });
    const d1 = makeDetail(s1);
    const dLive = makeDetail(sLive);
    const dOther = makeDetail(other);

    const stateA = makeState({
      sessions: [s1, sLive, other],
      sessionDetails: { "s-1": d1, "live-1": dLive, "live-2": dOther },
    });

    const otherStep = { ...other, step_count: 2 };
    const dOtherStep = { ...dOther, steps: [...dOther.steps, { seq: 2, ts: other.created_at, agent: "main", tool: "computer_files", summary: "Read 2", ok: true }] };
    const stateB = makeState({
      sessions: [s1, sLive, otherStep],
      sessionDetails: { "s-1": d1, "live-1": dLive, "live-2": dOtherStep },
      liveScreen: { mime: "image/png", data: "abc", info: "other", sessionId: "live-2" },
    });

    assert.equal(
      mod.sameRoomTurnList(mod.selectRoomTurnList(stateA, "taskmaster-pa"), mod.selectRoomTurnList(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomStatus(mod.selectRoomStatus(stateA, "taskmaster-pa"), mod.selectRoomStatus(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomDayLine(mod.selectRoomDayLine(stateA, "taskmaster-pa"), mod.selectRoomDayLine(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomWindow(mod.selectRoomWindow(stateA, "taskmaster-pa"), mod.selectRoomWindow(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(mod.getSessionByIdMap(stateB.sessions).get("s-1"), s1);
    assert.equal(mod.getSessionCards(stateB.cardsByBot["taskmaster-pa"], "s-1"), mod.EMPTY_CARDS);
  });

  it("keeps room slices stable when the open bot emits non-screen steps", () => {
    const s1 = makeSummary({ id: "s-1", bot_id: "taskmaster-pa", status: "done" });
    const sLive = makeSummary({ id: "live-1", bot_id: "taskmaster-pa", status: "running", created_at: Math.floor(Date.now() / 1000) });
    const d1 = makeDetail(s1);
    const dLive = makeDetail(sLive);

    const stateA = makeState({
      sessions: [s1, sLive],
      sessionDetails: { "s-1": d1, "live-1": dLive },
    });

    const sLiveStep = { ...sLive, step_count: 5 };
    const dLiveStep = { ...dLive, steps: [...dLive.steps, { seq: 2, ts: sLive.created_at, agent: "main", tool: "computer_files", summary: "Read 2", ok: true }] };
    const stateB = makeState({
      sessions: [s1, sLiveStep],
      sessionDetails: { "s-1": d1, "live-1": dLiveStep },
    });

    assert.equal(
      mod.sameRoomTurnList(mod.selectRoomTurnList(stateA, "taskmaster-pa"), mod.selectRoomTurnList(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomStatus(mod.selectRoomStatus(stateA, "taskmaster-pa"), mod.selectRoomStatus(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomDayLine(mod.selectRoomDayLine(stateA, "taskmaster-pa"), mod.selectRoomDayLine(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(
      mod.sameRoomWindow(mod.selectRoomWindow(stateA, "taskmaster-pa"), mod.selectRoomWindow(stateB, "taskmaster-pa")),
      true,
    );
    assert.equal(mod.getSessionByIdMap(stateB.sessions).get("s-1"), s1);
  });

  it("opens and dismisses the live window accurately", () => {
    const sLive = makeSummary({ id: "live-1", bot_id: "taskmaster-pa", status: "running" });
    const dLive = makeDetail(sLive, {
      steps: [{ seq: 1, ts: sLive.created_at, agent: "main", tool: "browser_open", summary: "Open", ok: true }],
    });
    const frame = { mime: "image/svg+xml", data: "abc", info: "example.com", sessionId: "live-1" };

    const openState = makeState({
      sessions: [sLive],
      sessionDetails: { "live-1": dLive },
      liveScreen: frame,
    });
    const openWin = mod.selectRoomWindow(openState, "taskmaster-pa");
    assert.equal(openWin.windowOpen, true);
    assert.equal(openWin.hasWindowFrame, true);
    assert.equal(openWin.watchId, "live-1");
    assert.equal(openWin.session, dLive);
    assert.equal(openWin.frame, frame);

    const dismissedState = makeState({
      sessions: [sLive],
      sessionDetails: { "live-1": dLive },
      liveScreen: frame,
      windowDismissedFor: { "taskmaster-pa": "live-1" },
    });
    const dismissedWin = mod.selectRoomWindow(dismissedState, "taskmaster-pa");
    assert.equal(dismissedWin.windowOpen, false);
    assert.equal(dismissedWin.hasWindowFrame, true);
    assert.equal(dismissedWin.watchId, null);
    assert.equal(dismissedWin.session, null);
  });

  it("reuses cached dayLine when only running sessions update and invalidates when a session settles", () => {
    const s1 = makeSummary({ id: "s-1", bot_id: "taskmaster-pa", status: "done" });
    const sLive = makeSummary({ id: "live-1", bot_id: "taskmaster-pa", status: "running", created_at: Math.floor(Date.now() / 1000) });
    const stateA = makeState({ sessions: [s1, sLive] });
    const stateB = makeState({ sessions: [s1, { ...sLive, step_count: 9 }] });
    const stateC = makeState({ sessions: [s1, { ...sLive, status: "done" }] });

    const dayA = mod.selectRoomDayLine(stateA, "taskmaster-pa");
    const dayB = mod.selectRoomDayLine(stateB, "taskmaster-pa");
    const dayC = mod.selectRoomDayLine(stateC, "taskmaster-pa");

    assert.equal(dayA, dayB);
    assert.notEqual(dayA, dayC);
    assert.equal(dayC.past.length, dayA.past.length + 1);
  });

  it("asks what an older turn wants at the end of the conversation, and leaves the last turn's own question alone", () => {
    const old = makeSummary({ id: "old", status: "needs_human", handoff: { id: "h1", category: "decision", reason: "Which green?" } });
    const last = makeSummary({ id: "last", status: "needs_human", handoff: { id: "h2", category: "decision", reason: "Send it?" }, created_at: old.created_at + 5 });
    const card = (id, session_id, kind = "approval") => ({ id, session_id, kind, status: "open", bot_id: "taskmaster-pa" });
    const state = makeState({ sessions: [old, last], cardsByBot: { "taskmaster-pa": [card("a", "old"), card("b", "last"), card("c", "old", "result")] } });
    assert.deepEqual(mod.selectTrailingAsks(state, "taskmaster-pa", "last").map((s) => s.id), ["old"]);
    assert.deepEqual(mod.selectTrailingAsks(state, "taskmaster-pa", null).map((s) => s.id), ["old", "last"]);
    assert.deepEqual(mod.selectTrailingCards(state, "taskmaster-pa", "last").map((c) => c.id), ["a"]);
  });
});
