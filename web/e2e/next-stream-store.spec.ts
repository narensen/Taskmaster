import { expect, test } from "./fixtures";

function makeBot(id: string, name: string, builtin = false) {
  return {
    id,
    name,
    tagline: "Helps",
    description: "",
    avatar: "",
    model_3d: "nova",
    category: "custom",
    builtin,
    pinned: builtin,
    harness: "",
    model: "",
    desktop_mode: "",
    greeting: "Hello",
    instructions: "",
    capabilities: [],
    starters: [],
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
}

function makeRunningSession(id: string, botId: string, botName: string) {
  return {
    id,
    bot_id: botId,
    bot_name: botName,
    task: `Work for ${botName}`,
    origin: "user",
    harness: "claude",
    model: "m",
    status: "running",
    created_at: Math.floor(Date.now() / 1000) - 5,
    parent_session_id: null,
    agents: [],
    steps: [],
    handoff: null,
    latest_screen: null,
    final_reply: "",
    stream_text: "",
    stream_thought: "",
    error: null,
    limit: null,
    verification: null,
    notices: [],
  };
}

function summaryOf(s: ReturnType<typeof makeRunningSession>) {
  return {
    id: s.id,
    bot_id: s.bot_id,
    bot_name: s.bot_name,
    origin: s.origin,
    notices: s.notices,
    task: s.task,
    harness: s.harness,
    model: s.model,
    status: s.status,
    created_at: s.created_at,
    parent_session_id: s.parent_session_id,
    agent_count: s.agents.length,
    step_count: s.steps.length,
    error: s.error,
    handoff: s.handoff,
    verification: s.verification,
  };
}

function sseFrame(event: string, data: unknown): string {
  return `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
}

test("SSE snapshot avoids redundant detail polls and background bot updates promote on room switch", async ({
  openFixture,
  page,
}) => {
  const bots = [makeBot("taskmaster-pa", "Taskmaster", true), makeBot("scout-bot", "Scout")];
  const mainSess = makeRunningSession("live-main", "taskmaster-pa", "Taskmaster");
  const bgSess = makeRunningSession("live-bg", "scout-bot", "Scout");
  const detailFetches: string[] = [];

  await page.route("**/api/bots", (r) =>
    r.fulfill({ json: { bots, avatars: [], capabilities: [], default_bot_id: "taskmaster-pa" } }),
  );
  await page.route("**/api/inbox/bots*", (r) =>
    r.fulfill({ json: { bots: [], cards: [], open_count: 0, watch_runs: [] } }),
  );
  await page.route("**/api/bots/*/cards*", (r) => r.fulfill({ json: { cards: [] } }));
  await page.route("**/api/bots/*/pages*", (r) => r.fulfill({ json: { pages: [] } }));
  await page.route("**/api/computer/routines", (r) => r.fulfill({ json: { routines: [] } }));
  await page.route("**/api/computer/status", (r) => r.fulfill({ json: { enabled: true, mode: "virtual" } }));
  await page.route("**/api/computer/sessions", (r) =>
    r.fulfill({ json: { sessions: [summaryOf(mainSess), summaryOf(bgSess)] } }),
  );
  await page.route("**/api/computer/sessions/live-main", (r) => {
    detailFetches.push("live-main");
    return r.fulfill({ json: mainSess });
  });
  await page.route("**/api/computer/sessions/live-bg", (r) => {
    detailFetches.push("live-bg");
    return r.fulfill({ json: bgSess });
  });

  await page.route("**/api/computer/sessions/live-main/stream*", (r) =>
    r.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body:
        sseFrame("snapshot", mainSess) +
        sseFrame("text_delta", { kind: "text_delta", text: "Hello " }) +
        sseFrame("text_delta", { kind: "text_delta", text: "from main." }) +
        sseFrame("step", { kind: "step", seq: 1, tool: "computer_files", summary: "Read main file", ok: true }),
    }),
  );

  await page.route("**/api/computer/sessions/live-bg/stream*", (r) =>
    r.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body:
        sseFrame("snapshot", bgSess) +
        sseFrame("text_delta", { kind: "text_delta", text: "Background scout answer." }) +
        sseFrame("step", { kind: "step", seq: 1, tool: "computer_files", summary: "Checked scout file", ok: true }),
    }),
  );

  await openFixture("/");
  await expect(page.getByTestId("live-stream-reply")).toContainText("Hello from main.");
  await expect(page.getByTestId("rail-bot-taskmaster-pa")).toContainText("Working for");
  await expect(page.getByTestId("rail-bot-scout-bot")).toContainText("Working for");

  // Running sessions pushed via SSE snapshot should not have triggered redundant HTTP GET detail fetches.
  expect(detailFetches).toEqual([]);

  // Switching to the background bot promotes its shadowed details and buffered stream text immediately.
  await page.getByTestId("rail-bot-scout-bot").click();
  await expect(page.getByTestId("live-stream-reply")).toContainText("Background scout answer.");
});

test("final stream events commit and non-terminal events flush when the tab is hidden and rAF is stopped", async ({
  openFixture,
  page,
}) => {
  const bots = [makeBot("taskmaster-pa", "Taskmaster", true)];
  const liveSess = makeRunningSession("live-hidden", "taskmaster-pa", "Taskmaster");
  let finished = false;

  // Replace EventSource with a controllable mock in the page and simulate a hidden tab where rAF never fires.
  await page.addInitScript(() => {
    const sources: Array<{
      url: string;
      listeners: Map<string, Array<(ev: { data: string }) => void>>;
      closed: boolean;
    }> = [];
    class MockEventSource {
      url: string;
      listeners = new Map<string, Array<(ev: { data: string }) => void>>();
      onmessage: ((ev: { data: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      closed = false;
      constructor(url: string) {
        this.url = url;
        sources.push(this);
      }
      addEventListener(type: string, cb: (ev: { data: string }) => void) {
        const list = this.listeners.get(type) ?? [];
        list.push(cb);
        this.listeners.set(type, list);
      }
      close() {
        this.closed = true;
      }
    }
    (window as unknown as { EventSource: unknown }).EventSource = MockEventSource;
    (window as unknown as { __mockSSE: unknown }).__mockSSE = {
      sources,
      emit(event: string, data: unknown) {
        const payload = { data: JSON.stringify(data) };
        for (const s of sources) {
          if (s.closed) continue;
          for (const cb of s.listeners.get(event) ?? []) cb(payload);
        }
      },
    };
  });

  await page.route("**/api/bots", (r) =>
    r.fulfill({ json: { bots, avatars: [], capabilities: [], default_bot_id: "taskmaster-pa" } }),
  );
  await page.route("**/api/inbox/bots*", (r) =>
    r.fulfill({ json: { bots: [], cards: [], open_count: 0, watch_runs: [] } }),
  );
  await page.route("**/api/bots/*/cards*", (r) => r.fulfill({ json: { cards: [] } }));
  await page.route("**/api/bots/*/pages*", (r) => r.fulfill({ json: { pages: [] } }));
  await page.route("**/api/computer/routines", (r) => r.fulfill({ json: { routines: [] } }));
  await page.route("**/api/computer/status", (r) => r.fulfill({ json: { enabled: true, mode: "virtual" } }));
  await page.route("**/api/computer/sessions", (r) => {
    const cur = finished ? { ...liveSess, status: "done", final_reply: "Final hidden answer." } : liveSess;
    return r.fulfill({ json: { sessions: [summaryOf(cur)] } });
  });
  await page.route("**/api/computer/sessions/live-hidden", (r) => {
    const cur = finished ? { ...liveSess, status: "done", final_reply: "Final hidden answer." } : liveSess;
    return r.fulfill({ json: cur });
  });

  await openFixture("/");

  // Wait for the EventSource to connect, then push initial snapshot.
  await page.waitForFunction(() => ((window as unknown as { __mockSSE: { sources: unknown[] } }).__mockSSE.sources.length > 0));
  await page.evaluate((snap) => {
    (window as unknown as { __mockSSE: { emit: (e: string, d: unknown) => void } }).__mockSSE.emit("snapshot", snap);
  }, liveSess);

  // Now simulate a hidden window where requestAnimationFrame never runs.
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    window.requestAnimationFrame = () => 999999;
    window.cancelAnimationFrame = () => {};
    document.dispatchEvent(new Event("visibilitychange"));
  });

  // Push non-terminal text while hidden; timer fallback must flush it without rAF.
  await page.evaluate(() => {
    const sse = (window as unknown as { __mockSSE: { emit: (e: string, d: unknown) => void } }).__mockSSE;
    sse.emit("text_delta", { kind: "text_delta", text: "Streaming while hidden..." });
  });
  await expect(page.getByTestId("live-stream-reply")).toContainText("Streaming while hidden...");

  // Now mark the backend session done and emit final events while hidden.
  finished = true;
  await page.evaluate(() => {
    const sse = (window as unknown as { __mockSSE: { emit: (e: string, d: unknown) => void } }).__mockSSE;
    sse.emit("text_delta", { kind: "text_delta", text: " finishing." });
    sse.emit("done", { kind: "done" });
  });

  await expect(page.getByTestId("bot-reply")).toContainText("Final hidden answer.");
});
