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

let dir, bundle, store, selectNeeds, server, sources;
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
               export { selectNeeds } from ${JSON.stringify(path.join(HERE, "selectors.ts"))};`
            : null,
      },
    ],
  });
  await build.write({ file: bundle, format: "esm", codeSplitting: false });
});
after(() => rm(dir, { recursive: true, force: true }));

beforeEach(async () => {
  const kept = new Map();
  const storage = { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => kept.set(k, v), removeItem: (k) => kept.delete(k) };
  define("localStorage", storage);
  define("sessionStorage", storage);
  define("document", Object.assign(new EventTarget(), { hidden: false, visibilityState: "visible" }));
  define("location", new URL("http://tm.test/"));
  define("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  define("requestAnimationFrame", (f) => setTimeout(f, 16));
  define("cancelAnimationFrame", clearTimeout);
  define("window", globalThis);

  server = { sessions: [], full: {}, inbox: [], cards: {}, routines: [], hold: null, failDetails: false };
  sources = [];
  define("fetch", async (url) => {
    const p = new URL(String(url), "http://tm.test").pathname;
    const bot = p.match(/^\/api\/bots\/(\w+)\/cards$/);
    const answer = p.match(/^\/api\/bots\/(\w+)\/cards\/(\w+)/);
    const detail = p.match(/^\/api\/computer\/sessions\/(\w+)$/);
    let json = {};
    if (p === "/api/bots") json = { bots: [], avatars: [], capabilities: [], default_bot_id: "a" };
    else if (p === "/api/computer/sessions") json = { sessions: server.sessions };
    else if (p === "/api/inbox/bots") json = { bots: [], cards: server.inbox, open_count: 0, watch_runs: [] };
    else if (p === "/api/computer/routines") json = { routines: server.routines };
    else if (bot) json = { cards: server.cards[bot[1]] ?? [] };
    else if (answer) {
      const done = { ...server.cards[answer[1]].find((c) => c.id === answer[2]), status: "answered" };
      server.cards[answer[1]] = server.cards[answer[1]].map((c) => (c.id === done.id ? done : c));
      server.inbox = server.inbox.filter((c) => c.id !== done.id);
      json = { card: done };
    } else if (p.endsWith("/pages")) json = { pages: [] };
    else if (detail) {
      if (server.failDetails) throw new TypeError("network");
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
  ({ store, selectNeeds } = await import(`${pathToFileURL(bundle)}?${crypto.randomUUID()}`));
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
