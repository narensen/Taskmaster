/** The store against a pretend daemon: what a poll, a stream and a second screen may leave behind. */
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { after, afterEach, before, beforeEach, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { rolldown } from "rolldown";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ENTRY = "\0store-test";
const RealDate = Date;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const define = (name, value) => Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });

let dir, bundle, store, selectNeeds, plainPreview, resolvePeerSession, waitRoomText, QUEUED_MESSAGES_KEY, server, sources, keptStorage;
before(async () => {
  dir = await mkdtemp(path.join(os.tmpdir(), "tm-store-"));
  bundle = path.join(dir, "store.mjs");
  const build = await rolldown({
    input: ENTRY,
    platform: "browser",
    logLevel: "silent",
    plugins: [
      {
        name: "entry",
        resolveId: (id) => (id === ENTRY ? id : null),
        load: (id) =>
          id === ENTRY
            ? `export { store } from ${JSON.stringify(path.join(HERE, "clientStore.ts"))};
               export { selectNeeds } from ${JSON.stringify(path.join(HERE, "selectors.ts"))};
               export { plainPreview, resolvePeerSession, waitRoomText } from ${JSON.stringify(path.join(HERE, "humanize.ts"))};
               export { QUEUED_MESSAGES_KEY } from ${JSON.stringify(path.join(HERE, "storeCore.ts"))};`
            : null,
      },
    ],
  });
  await build.write({ file: bundle, format: "esm", codeSplitting: false });
});
after(() => rm(dir, { recursive: true, force: true }));

beforeEach(async () => {
  keptStorage = new Map();
  const storage = { getItem: (k) => keptStorage.get(k) ?? null, setItem: (k, v) => keptStorage.set(k, v), removeItem: (k) => keptStorage.delete(k) };
  const winEvents = new EventTarget();
  define("localStorage", storage);
  define("sessionStorage", storage);
  define("document", Object.assign(new EventTarget(), { hidden: false, visibilityState: "visible" }));
  define("location", new URL("http://tm.test/"));
  define("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  define("requestAnimationFrame", (f) => setTimeout(f, 16));
  define("cancelAnimationFrame", clearTimeout);
  define("addEventListener", winEvents.addEventListener.bind(winEvents));
  define("removeEventListener", winEvents.removeEventListener.bind(winEvents));
  define("dispatchEvent", winEvents.dispatchEvent.bind(winEvents));
  define("window", globalThis);

  server = {
    sessions: [],
    full: {},
    inbox: [],
    cards: {},
    routines: [],
    waits: [],
    waitsStatus: 200,
    waitsEtag: null,
    waitsRequests: 0,
    deletedWaits: [],
    sentTasks: [],
    batchRequests: 0,
    detailRequests: 0,
    supportBatch: false,
    offline: false,
    hold: null,
    failDetails: false,
  };
  sources = [];
  define("fetch", async (url, init) => {
    if (server.offline) throw new TypeError("network down");
    const method = (init?.method ?? "GET").toUpperCase();
    const p = new URL(String(url), "http://tm.test").pathname;
    const bot = p.match(/^\/api\/bots\/(\w+)\/cards$/);
    const answer = p.match(/^\/api\/bots\/(\w+)\/cards\/(\w+)/);
    const detail = p.match(/^\/api\/computer\/sessions\/(\w+)$/);
    const delWait = p.match(/^\/api\/computer\/waits\/([^/]+)$/);
    let json = {};
    if (p === "/api/health") json = { ok: true };
    else if (p === "/api/bots") json = { bots: server.bots ?? [], avatars: [], capabilities: [], default_bot_id: "a" };
    else if (p === "/api/computer/sessions" && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}"));
      server.sentTasks.push(body);
      if (server.refuse) return new Response(JSON.stringify({ error: server.refuse }), { status: 400 });
      if (server.loseAnswer) throw new TypeError("connection dropped");
      const created = {
        id: `sent-${server.sentTasks.length}`,
        bot_id: body.bot_id ?? "a",
        bot_name: body.bot_id ?? "a",
        bot_avatar: "",
        origin: "user",
        task: body.task,
        harness: "c",
        model: "m",
        status: "done",
        created_at: 2000 + server.sentTasks.length,
        agents: [],
        steps: [],
        stream_text: "",
        stream_thought: "",
        final_reply: `Reply to ${body.task}`,
      };
      server.full[created.id] = created;
      server.sessions.push({ ...created, agent_count: 0, step_count: 0 });
      json = created;
    } else if (p === "/api/computer/sessions/batch" && method === "POST") {
      server.batchRequests += 1;
      if (!server.supportBatch) return new Response(JSON.stringify({ error: "not found" }), { status: 404 });
      const body = JSON.parse(String(init?.body ?? "{}"));
      const ids = Array.isArray(body.ids) ? body.ids : [];
      json = { sessions: ids.map((id) => server.full[id]).filter(Boolean) };
    } else if (p === "/api/computer/sessions") json = { sessions: server.sessions };
    else if (p === "/api/inbox/bots") json = { bots: [], cards: server.inbox, open_count: 0, watch_runs: [] };
    else if (p === "/api/computer/routines") json = { routines: server.routines };
    else if (p === "/api/computer/waits") {
      server.waitsRequests += 1;
      if (server.waitsStatus === 404) return new Response("", { status: 404 });
      const inm = init?.headers?.["if-none-match"] ?? init?.headers?.["If-None-Match"];
      if (server.waitsEtag && inm === server.waitsEtag) {
        return new Response(null, { status: 304, headers: { etag: server.waitsEtag } });
      }
      const headers = { "content-type": "application/json" };
      if (server.waitsEtag) headers.etag = server.waitsEtag;
      return new Response(JSON.stringify({ waits: server.waits }), { status: 200, headers });
    } else if (delWait && method === "DELETE") {
      server.deletedWaits.push(delWait[1]);
      server.waits = server.waits.map((w) => (w.id === delWait[1] ? { ...w, status: "cancelled" } : w));
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
    } else if (bot) json = { cards: server.cards[bot[1]] ?? [] };
    else if (answer) {
      const done = { ...server.cards[answer[1]].find((c) => c.id === answer[2]), status: "answered" };
      server.cards[answer[1]] = server.cards[answer[1]].map((c) => (c.id === done.id ? done : c));
      server.inbox = server.inbox.filter((c) => c.id !== done.id);
      json = { card: done };
    } else if (p.endsWith("/pages")) json = { pages: [] };
    else if (detail) {
      server.detailRequests += 1;
      if (server.failDetails) throw new TypeError("network");
      if (!server.full[detail[1]]) return new Response(JSON.stringify({ error: "not found" }), { status: 404 });
      json = server.full[detail[1]];
    }
    const body = JSON.stringify(json);
    if (server.hold?.path === p) {
      const { until } = server.hold;
      server.hold = null;
      await until;
    }
    return new Response(body, { status: 200, headers: { "content-type": "application/json" } });
  });
  define(
    "EventSource",
    class {
      constructor(url) {
        this.id = url.match(/sessions\/(\w+)\/stream/)[1];
        this.listeners = {};
        sources.push(this);
        setTimeout(() => this.emit("snapshot", server.full[this.id]), 5);
      }
      addEventListener(type, f) {
        (this.listeners[type] ??= []).push(f);
      }
      emit(type, data) {
        if (!this.closed) for (const f of this.listeners[type] ?? []) f({ data: JSON.stringify(data) });
      }
      close() {
        this.closed = true;
      }
    },
  );
  ({ store, selectNeeds, plainPreview, resolvePeerSession, waitRoomText, QUEUED_MESSAGES_KEY } = await import(`${pathToFileURL(bundle)}?${crypto.randomUUID()}`));
});
afterEach(() => {
  store.stop();
  globalThis.Date = RealDate;
});

const put = (id, bot_id, extra = {}) => {
  const full = {
    id, bot_id, bot_name: bot_id, bot_avatar: "", origin: "user", task: "t", harness: "c", model: "m", status: "running",
    created_at: 1000, agents: [], steps: [], stream_text: "", stream_thought: "", final_reply: "", ...extra,
  };
  const { agents, steps, stream_text: _t, stream_thought: _h, final_reply: _r, ...summary } = full;
  server.full[id] = full;
  server.sessions = [
    ...server.sessions.filter((s) => s.id !== id),
    { ...summary, agent_count: agents.length, step_count: steps.length },
  ];
};
const card = (id, bot_id, status = "open") => ({ id, bot_id, kind: "question", status, created_at: 5, payload: {} });
const needs = () => selectNeeds(store.getState()).map((n) => n.key);
const live = (id) => sources.findLast((s) => s.id === id && !s.closed);
const open = async (bot) => {
  store.start();
  void store.loadRoom(bot);
  await sleep(60);
};
const poll = async () => {
  await store.refreshLight();
  await sleep(40);
};

for (const [status, extra] of [
  ["needs_human", { handoff: { id: "h", reason: "r" } }],
  ["paused", { limit: { sentence: "x" } }],
]) {
  test(`a ${status} run that goes on elsewhere leaves Needs you`, async () => {
    put("s", "b", { status, ...extra });
    await open("a");
    assert.equal(needs().length, 1);
    put("s", "b");
    await poll();
    assert.deepEqual(needs(), []);
  });
}

test("a card answered on another screen goes, in the open room and in one left behind", async () => {
  for (const bot of ["a", "b"]) {
    server.cards.a = [card("c", "a")];
    server.inbox = [card("c", "a")];
    await open("a");
    await store.loadRoom(bot);
    await sleep(20);
    assert.deepEqual(needs(), ["card:a:c"]);
    server.cards.a = [card("c", "a", "answered")];
    server.inbox = [];
    await store.refreshBotWork("b");
    await poll();
    assert.deepEqual(needs(), []);
  }
});

test("an old answer from the daemon does not reopen a card", async () => {
  server.cards.a = [card("c", "a"), card("d", "a")];
  server.inbox = [...server.cards.a];
  await open("a");
  let release;
  server.hold = { path: "/api/bots/a/cards", until: new Promise((r) => (release = r)) };
  const first = store.answerCard("a", "c", { skipped: true });
  await sleep(20);
  const second = store.answerCard("a", "d", { skipped: true });
  await sleep(20);
  release();
  await Promise.all([first, second]);
  assert.deepEqual(needs(), []);
});

test("a card that arrives during a refresh stays", async () => {
  put("s", "a");
  await open("a");
  let release;
  server.hold = { path: "/api/bots/a/cards", until: new Promise((r) => (release = r)) };
  const refresh = store.refreshBotWork("a");
  await sleep(10);
  server.cards.a = [card("c", "a")];
  server.inbox = [card("c", "a")];
  live("s").emit("card", { kind: "card", card: card("c", "a") });
  await sleep(40);
  release();
  await refresh;
  assert.deepEqual(needs(), ["card:a:c"]);
});

test("a snapshot in the same frame does not lose a card", async () => {
  put("s", "a");
  await open("a");
  server.cards.a = [card("c", "a")];
  server.inbox = [card("c", "a")];
  live("s").emit("card", { kind: "card", card: card("c", "a") });
  live("s").emit("snapshot", server.full.s);
  await sleep(40);
  assert.deepEqual(needs(), ["card:a:c"]);
});

test("a turn whose load failed is loaded by the next poll", async () => {
  put("s", "a", { status: "done", final_reply: "hi" });
  server.failDetails = true;
  await open("a");
  server.failDetails = false;
  await poll();
  assert.equal(store.getState().sessionDetails.s?.final_reply, "hi");
});

test("steps keep their order when the room changes between them", async () => {
  put("s", "a");
  await open("a");
  live("s").emit("step", { kind: "step", seq: 1, tool: "t", summary: "1" });
  void store.loadRoom("b");
  live("s").emit("step", { kind: "step", seq: 2, tool: "t", summary: "2" });
  live("s").emit("step_failed", { kind: "step_failed", seq: 1 });
  await sleep(40);
  assert.deepEqual(store.getState().sessionDetails.s.steps.map((s) => [s.seq, s.ok]), [[1, false], [2, true]]);
});

test("a quiet poll still tells the screens when the clock has moved on", async () => {
  await open("a");
  await poll();
  let told = 0;
  store.subscribe(() => told++);
  await poll();
  const before = told;
  globalThis.Date = class extends RealDate {
    constructor(...a) {
      super(...(a.length ? a : [RealDate.now() + 86_400_000]));
    }
    static now() {
      return RealDate.now() + 86_400_000;
    }
  };
  await poll();
  assert.ok(before <= 1);
  assert.equal(told, before + 1);
});

test("reading a stream does not keep its text from the listeners", async () => {
  put("s", "a");
  await open("a");
  let told = 0;
  store.subscribeStream("s", () => told++);
  live("s").emit("text_delta", { kind: "text_delta", text: "last words" });
  store.getStream("s");
  await sleep(40);
  assert.equal(told, 1);
  assert.equal(store.getStream("s").text, "last words");
});

test("waits 404 is treated as empty and ETag 304 keeps the same waits reference", async () => {
  server.waitsStatus = 404;
  await open("a");
  assert.deepEqual(store.getState().waits, []);
  assert.equal(store.getState().error, null);

  server.waitsStatus = 200;
  server.waitsEtag = '"w-1"';
  server.waits = [
    {
      id: "w1",
      bot_id: "a",
      kind: "t3_thread",
      target_id: "t-1",
      title: "Fix login",
      status: "waiting",
      created_at: 1000,
      last_checked_at: 1020,
      link: "https://t3.example/t-1",
    },
  ];
  await store.refreshWaits(true);
  const firstRef = store.getState().waits;
  assert.equal(firstRef.length, 1);
  await store.refreshWaits();
  assert.equal(store.getState().waits, firstRef);

  await store.cancelWait("w1");
  assert.deepEqual(server.deletedWaits, ["w1"]);
  assert.equal(store.getState().waits[0]?.status, "cancelled");
});

test("a needs_human run that settles to done elsewhere clears Needs you on the next poll", async () => {
  put("s", "a", { status: "needs_human", handoff: { id: "h", reason: "confirm" } });
  await open("a");
  assert.deepEqual(needs(), ["handoff:s"]);
  put("s", "a", { status: "done", handoff: null, final_reply: "Done elsewhere." });
  await poll();
  assert.deepEqual(needs(), []);
});

test("messages typed while offline are persisted, survive reload, and send once on return", async () => {
  await open("a");
  server.offline = true;
  const ok = await store.sendMessage("a", "Check the deploy");
  assert.equal(ok, true);
  assert.equal(store.getState().reconnecting, true);
  assert.equal(store.getState().queuedMessages.length, 1);
  assert.ok(keptStorage.get(QUEUED_MESSAGES_KEY)?.includes("Check the deploy"));

  // Simulate a page reload by importing a fresh store instance sharing the same localStorage.
  store.stop();
  const reloaded = await import(`${pathToFileURL(bundle)}?${crypto.randomUUID()}`);
  store = reloaded.store;
  assert.equal(store.getState().queuedMessages.length, 1);

  // Daemon comes back; trigger start + concurrent flush calls and verify it sends exactly once.
  server.offline = false;
  store.start();
  await Promise.all([store.flushQueuedMessages(), store.flushQueuedMessages(), sleep(80)]);
  assert.equal(server.sentTasks.length, 1);
  assert.equal(server.sentTasks[0].task, "Check the deploy");
  assert.equal(store.getState().queuedMessages.length, 0);
  assert.equal(keptStorage.get(QUEUED_MESSAGES_KEY), undefined);
});

test("a message whose answer was lost goes again under the same id", async () => {
  await open("a");
  server.loseAnswer = true;
  assert.equal(await store.sendMessage("a", "Post it"), true);
  assert.equal(store.getState().queuedMessages.length, 1);
  server.loseAnswer = false;
  await sleep(1200);
  await sleep(100);
  assert.equal(server.sentTasks.length, 2);
  assert.ok(server.sentTasks[0].client_id);
  assert.equal(server.sentTasks[0].client_id, server.sentTasks[1].client_id);
  assert.equal(store.getState().queuedMessages.length, 0);
});

test("a waiting message the daemon refuses stays until the person sends it again or removes it", async () => {
  await open("a");
  server.offline = true;
  await store.sendMessage("a", "One");
  await store.sendMessage("a", "Two");
  server.offline = false;
  server.refuse = "No engine";
  await sleep(1200);
  assert.deepEqual(store.getState().queuedMessages.map((q) => [q.text, q.failed]), [["One", "No engine"], ["Two", "No engine"]]);
  server.refuse = null;
  const [one, two] = store.getState().queuedMessages;
  store.resendQueued(one.id);
  await sleep(60);
  store.removeQueuedMessage(two.id);
  assert.equal(store.getState().queuedMessages.length, 0);
  assert.equal(server.sentTasks.at(-1).task, "One");
});

test("a watch started by a turn shows up when that turn ends", async () => {
  put("s", "a", { status: "running" });
  await open("a");
  server.waits = [{ id: "w9", bot_id: "a", kind: "t3_thread", target_id: "t", title: "Fix", status: "waiting", created_at: 1 }];
  live("s").emit?.("done", { kind: "done", status: "done", text: "Watching" });
  await sleep(120);
  assert.equal(store.getState().waits.length, 1);
});

test("ensureSessionLoaded expands loadedCountByBot for older turns and returns false when gone", async () => {
  for (let i = 1; i <= 22; i++) {
    put(`s${i}`, "a", { status: "done", created_at: 1000 + i, final_reply: `Reply ${i}` });
  }
  await open("a");
  assert.equal(store.getState().loadedCountByBot.a, 16);
  const found = await store.ensureSessionLoaded("a", "s2");
  assert.equal(found, true);
  assert.ok(store.getState().loadedCountByBot.a >= 21);
  const missing = await store.ensureSessionLoaded("a", "does_not_exist");
  assert.equal(missing, false);
});

test("humanize helpers strip markdown/URLs, resolve peer bots, and format wait lines", () => {
  assert.equal(
    plainPreview("**Check** [build](https://github.com/org/repo/actions/runs/123) and https://example.com/a/b/c", 80),
    "Check build and example.com",
  );
  const peer = resolvePeerSession(
    { origin: "peer", title: "Scout: check the logs" },
    [{ id: "scout-bot", name: "Scout" }],
  );
  assert.equal(peer.peerBot?.id, "scout-bot");
  assert.equal(peer.peerName, "Scout");
  assert.equal(peer.suffix, ": check the logs");

  assert.equal(
    waitRoomText({ kind: "t3_thread", title: "Fix login", status: "unreachable" }),
    "Can't reach T3 Code right now. Still trying.",
  );
  assert.equal(
    waitRoomText({ kind: "t3_thread", title: "Fix login", status: "waiting" }),
    "Watching T3 Code: Fix login",
  );
});

test("loadRoom fetches multiple missing turns in one batch call and falls back cleanly on 404", async () => {
  server.supportBatch = true;
  for (let i = 1; i <= 5; i++) {
    put(`b${i}`, "a", { status: "done", created_at: 1000 + i, final_reply: `Batch reply ${i}` });
  }
  await open("a");
  assert.equal(server.batchRequests, 1);
  assert.equal(server.detailRequests, 0);
  assert.equal(store.getState().sessionDetails.b5?.final_reply, "Batch reply 5");

  // Older daemon without /batch: 404 falls back to single GETs and stops retrying /batch.
  server.supportBatch = false;
  put("old1", "b", { status: "done", created_at: 2001, final_reply: "Single 1" });
  put("old2", "b", { status: "done", created_at: 2002, final_reply: "Single 2" });
  await store.refreshLight();
  await store.loadRoom("b");
  assert.equal(server.batchRequests, 2);
  assert.equal(server.detailRequests, 2);
  assert.equal(store.getState().sessionDetails.old2?.final_reply, "Single 2");
});

test("the ends of the other chats are read ahead in one request, and never one by one", async () => {
  server.bots = [{ id: "a", name: "A" }, { id: "b", name: "B" }];
  server.supportBatch = true;
  for (let i = 1; i <= 5; i++) put(`a${i}`, "a", { status: "done", created_at: 1000 + i, final_reply: `A ${i}` });
  for (let i = 1; i <= 5; i++) put(`b${i}`, "b", { status: "done", created_at: 2000 + i, final_reply: `B ${i}` });
  await open("a");
  const before = server.batchRequests;
  await store.readAhead();
  assert.equal(server.batchRequests, before + 1);
  assert.equal(server.detailRequests, 0);
  const { sessionDetails } = store.getState();
  assert.deepEqual(["b1", "b2", "b3", "b4", "b5"].map((id) => id in sessionDetails), [false, false, true, true, true]);
  await store.readAhead();
  assert.equal(server.batchRequests, before + 1, "nothing is asked for twice");
});

test("a look at the bots that began before a press does not undo it", async () => {
  server.bots = [{ id: "a", name: "A", afk: false }];
  await open("a");
  let release;
  // Read while AFK was still off, and slow to arrive.
  server.hold = { path: "/api/bots", until: new Promise((r) => (release = r)) };
  const early = store.refreshBots();
  await sleep(10);
  server.hold = null;
  server.bots = [{ id: "a", name: "A", afk: true }];
  await store.setAfk("a", true);
  assert.equal(store.getState().bots[0].afk, true);
  release();
  await early;
  assert.equal(store.getState().bots[0].afk, true, "the older answer is left out");
});
