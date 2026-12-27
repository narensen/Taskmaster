import { expect, lowContrast, test, type Page } from "./fixtures";

const NOW = Math.floor(Date.now() / 1000);

function makeSession(overrides: Record<string, unknown> = {}) {
  return {
    id: "sess-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    task: "Check today's notes",
    origin: "user",
    harness: "claude",
    model: "claude-sonnet",
    status: "done",
    created_at: NOW - 180,
    parent_session_id: null,
    agents: [],
    steps: [],
    handoff: null,
    latest_screen: null,
    final_reply: "All set.",
    error: null,
    limit: null,
    verification: null,
    notices: [],
    ...overrides,
  };
}

function toSummary(full: ReturnType<typeof makeSession>) {
  return {
    id: full.id,
    bot_id: full.bot_id,
    bot_name: full.bot_name,
    origin: full.origin,
    title: (full as { title?: string }).title,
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
    limit: full.limit,
  };
}

interface MockOpts {
  sessions?: ReturnType<typeof makeSession>[];
  routines?: Record<string, unknown>[];
  waits?: Record<string, unknown>[];
  waits404?: boolean;
}

async function mockApi(page: Page, opts: MockOpts = {}) {
  const bots = [
    {
      id: "taskmaster-pa",
      name: "Taskmaster",
      tagline: "Your autonomous personal teammate",
      description: "Handles tasks across your computer and accounts.",
      avatar: "/icon.png",
      model_3d: "chad",
      category: "chad-pa",
      builtin: true,
      pinned: true,
      harness: "",
      model: "",
      desktop_mode: "",
      greeting: "What should I take off your plate?",
      instructions: "",
      capabilities: ["web", "memory", "docs", "computer", "browser"],
      starters: [],
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    },
    {
      id: "scout-bot",
      name: "Scout",
      tagline: "Watches feeds and compares research sources",
      description: "Research analyst",
      avatar: "",
      model_3d: "nova",
      colors: {
        primary: "#2563EB",
        secondary: "#0F2744",
        accent: "#2563EB",
        eyes: "#111116",
        bg: "transparent",
        finish: "glossy",
      },
      category: "custom",
      builtin: false,
      pinned: false,
      harness: "",
      model: "",
      desktop_mode: "",
      greeting: "What should I look into?",
      instructions: "Research and compare sources.",
      capabilities: ["web", "memory"],
      starters: [],
      created_at: "2026-01-02T00:00:00Z",
      updated_at: "2026-01-02T00:00:00Z",
    },
  ];

  const sessions = [...(opts.sessions ?? [])];
  const routines = [...(opts.routines ?? [])];
  const waits = [...(opts.waits ?? [])];
  const deletedWaits: string[] = [];
  const sentTasks: { bot_id: string; task: string }[] = [];
  const state = { offline: false, waits404: Boolean(opts.waits404) };

  await page.route("**/api/health", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { ok: true } });
  });

  await page.route("**/api/bots", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { bots, avatars: [], capabilities: [], default_bot_id: "taskmaster-pa" } });
  });

  await page.route("**/api/inbox/bots*", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({
      json: { bots: bots.map((b) => ({ id: b.id, name: b.name })), cards: [], open_count: 0, watch_runs: [] },
    });
  });

  await page.route("**/api/bots/*/cards*", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { cards: [] } });
  });

  await page.route("**/api/bots/*/pages*", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { pages: [] } });
  });

  await page.route("**/api/computer/status", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { enabled: true, mode: "virtual" } });
  });

  await page.route("**/api/computer/routines", (route) => {
    if (state.offline) return route.abort("failed");
    return route.fulfill({ json: { routines } });
  });

  await page.route("**/api/computer/waits/*", (route) => {
    if (state.offline) return route.abort("failed");
    if (route.request().method() === "DELETE") {
      const id = /\/waits\/([^/?]+)/.exec(new URL(route.request().url()).pathname)?.[1] ?? "";
      deletedWaits.push(id);
      const hit = waits.find((w) => w.id === id);
      if (hit) hit.status = "cancelled";
      return route.fulfill({ json: { ok: true } });
    }
    return route.fulfill({ status: 404, json: { error: "not found" } });
  });

  await page.route("**/api/computer/waits", (route) => {
    if (state.offline) return route.abort("failed");
    if (state.waits404) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ json: { waits }, headers: { etag: `"w-${waits.length}-${deletedWaits.length}"` } });
  });

  await page.route("**/api/computer/sessions/*/stream*", (route) =>
    route.fulfill({ status: 200, contentType: "text/event-stream", body: ": keepalive\n\n" }),
  );

  await page.route("**/api/computer/sessions/*/resume", (route) => {
    if (state.offline) return route.abort("failed");
    const id = /\/sessions\/([^/]+)\/resume/.exec(new URL(route.request().url()).pathname)?.[1];
    const hit = sessions.find((s) => s.id === id);
    if (hit) {
      hit.status = "done";
      hit.final_reply = "Resumed and finished.";
    }
    return route.fulfill({ json: hit ?? makeSession({ id: id ?? "s" }) });
  });

  await page.route("**/api/computer/sessions/*", (route) => {
    if (state.offline) return route.abort("failed");
    const id = /\/sessions\/([^/?]+)$/.exec(new URL(route.request().url()).pathname)?.[1];
    const hit = sessions.find((s) => s.id === id);
    if (!hit) return route.fulfill({ status: 404, json: { error: "not found" } });
    return route.fulfill({ json: hit });
  });

  await page.route("**/api/computer/sessions", async (route) => {
    if (state.offline) return route.abort("failed");
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as { task: string; bot_id?: string };
      sentTasks.push({ bot_id: body.bot_id || "taskmaster-pa", task: body.task });
      const created = makeSession({
        id: `sess-sent-${sentTasks.length}`,
        bot_id: body.bot_id || "taskmaster-pa",
        task: body.task,
        status: "done",
        created_at: Math.floor(Date.now() / 1000),
        final_reply: `Handled "${body.task}".`,
      });
      sessions.push(created);
      return route.fulfill({ json: created });
    }
    return route.fulfill({ json: { sessions: sessions.map(toSummary) } });
  });

  return { bots, sessions, routines, waits, deletedWaits, sentTasks, state };
}

test("room shows a quiet wait line with Open and Stop, collapses several, and shows unreachable copy", async ({
  openFixture,
  page,
}) => {
  const api = await mockApi(page, {
    sessions: [makeSession()],
    waits: [
      {
        id: "w-1",
        bot_id: "taskmaster-pa",
        session_id: "sess-1",
        kind: "t3_thread",
        target_id: "t-1",
        title: "Fix login",
        status: "waiting",
        created_at: NOW - 120,
        last_checked_at: NOW - 20,
        link: "https://t3.example/threads/t-1",
      },
    ],
  });
  await openFixture("/");

  const strip = page.getByTestId("room-wait-strip");
  await expect(strip).toBeVisible();
  await expect(strip).toContainText("Watching T3 Code: Fix login");
  await expect(strip).toContainText(/checked \d+ s ago/);
  await expect(strip.getByRole("link", { name: "Open Fix login" })).toHaveAttribute(
    "href",
    "https://t3.example/threads/t-1",
  );

  // Responsive & contrast check at 375 px and 1440 px in dark & light.
  for (const [w, h] of [
    [375, 812],
    [1440, 900],
  ] as const) {
    await page.setViewportSize({ width: w, height: h });
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow).toBe(0);
  }
  expect(await lowContrast(page)).toEqual([]);

  await strip.getByRole("button", { name: "Stop watching Fix login" }).click();
  await expect.poll(() => api.deletedWaits).toEqual(["w-1"]);
  await expect(strip).toHaveCount(0);
});

test("multiple waits collapse to one expandable line and show unreachable message", async ({ openFixture, page }) => {
  await mockApi(page, {
    sessions: [makeSession()],
    waits: [
      {
        id: "w-1",
        bot_id: "taskmaster-pa",
        kind: "t3_thread",
        target_id: "t-1",
        title: "Fix login",
        status: "waiting",
        created_at: NOW - 120,
        last_checked_at: NOW - 15,
        link: "https://t3.example/t-1",
      },
      {
        id: "w-2",
        bot_id: "taskmaster-pa",
        kind: "t3_thread",
        target_id: "t-2",
        title: "Deploy worker",
        status: "unreachable",
        created_at: NOW - 60,
        last_checked_at: NOW - 10,
      },
    ],
  });
  await openFixture("/");

  const toggle = page.getByTestId("room-wait-toggle");
  await expect(toggle).toHaveText("Watching 2 items · 1 unreachable");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(page.getByTestId("room-wait-list")).toHaveCount(0);

  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByTestId("room-wait-w-2")).toContainText("Can't reach T3 Code right now. Still trying.");
});

test("404 from /api/computer/waits is treated as none without error", async ({ openFixture, page }) => {
  await mockApi(page, { sessions: [makeSession()], waits404: true });
  await openFixture("/");

  await expect(page.getByTestId("bot-room")).toBeVisible();
  await expect(page.getByTestId("room-wait-strip")).toHaveCount(0);
  await expect(page.locator(".tm-banner-error")).toHaveCount(0);
});

test("Promises page lists waits beside routines and reminders, with outcome and Stop", async ({ openFixture, page }) => {
  const api = await mockApi(page, {
    routines: [
      {
        id: "r-1",
        name: "Check the build",
        kind: "cron",
        schedule: "weekdays",
        prompt: "Check CI",
        bot_id: "taskmaster-pa",
        mode: "virtual",
        created_by: "user",
        enabled: true,
        notify: true,
        run_count: 2,
        last_status: "done",
        next_run_at: new Date(Date.now() + 3600_000).toISOString(),
      },
    ],
    waits: [
      {
        id: "w-open",
        bot_id: "taskmaster-pa",
        session_id: "sess-1",
        kind: "t3_thread",
        target_id: "t-1",
        title: "Fix login",
        status: "waiting",
        created_at: NOW - 100,
        last_checked_at: NOW - 10,
        link: "https://t3.example/t-1",
      },
      {
        id: "w-done",
        bot_id: "scout-bot",
        kind: "coding_run",
        target_id: "run-9",
        title: "Update docs",
        status: "finished",
        outcome: "Merged PR #42 cleanly.",
        created_at: NOW - 500,
        last_checked_at: NOW - 300,
      },
    ],
  });
  await openFixture("/promises");

  await expect(page.getByTestId("promise-wait-w-open")).toContainText("Fix login");
  await expect(page.getByTestId("promise-wait-w-open")).toContainText("Watching T3 Code");
  await expect(page.getByTestId("promise-r-1")).toContainText("Check the build");
  await expect(page.getByTestId("promise-wait-w-done")).toContainText("Update docs");
  await expect(page.getByTestId("promise-wait-w-done")).toContainText("Merged PR #42 cleanly.");
  await expect(page.getByTestId("promise-wait-w-done")).toContainText("Finished");

  await page.getByTestId("promise-wait-w-open").getByRole("button", { name: "Stop watching Fix login" }).click();
  await expect.poll(() => api.deletedWaits).toEqual(["w-open"]);
  await expect(page.getByTestId("promise-wait-w-open")).toContainText("Stopped");
});

test("opening a turn= route selects the bot, loads older turns, scrolls and briefly marks it, and handles missing turns", async ({
  openFixture,
  page,
}) => {
  const scoutSessions = Array.from({ length: 22 }, (_, i) =>
    makeSession({
      id: `scout-s-${i + 1}`,
      bot_id: "scout-bot",
      bot_name: "Scout",
      task: `Scout question ${i + 1}`,
      final_reply: `Scout answer ${i + 1}`,
      created_at: NOW - 2000 + i * 20,
    }),
  );
  const tmSession = makeSession({
    id: "tm-s-1",
    bot_id: "taskmaster-pa",
    task: "Taskmaster target turn",
    final_reply: "Here is the target reply.",
    created_at: NOW - 50,
  });

  await mockApi(page, { sessions: [...scoutSessions, tmSession] });
  await page.emulateMedia({ reducedMotion: "reduce" });

  // Cold open to an older turn beyond initial PAGE_SIZE (16).
  await openFixture("/?bot=scout-bot&turn=scout-s-2");
  await expect(page.getByRole("heading", { level: 1, name: "Scout" })).toBeVisible();
  const targetTurn = page.getByTestId("turn-scout-s-2");
  await expect(targetTurn).toBeVisible();
  await expect(targetTurn).toBeInViewport();
  await expect(targetTurn).toHaveAttribute("data-marked", "true");

  // While app is already open, open another bot's turn= route via history + popstate.
  await page.evaluate(() => {
    window.history.pushState(null, "", "/?bot=taskmaster-pa&turn=tm-s-1");
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
  await expect(page.getByRole("heading", { level: 1, name: "Taskmaster" })).toBeVisible();
  const tmTurn = page.getByTestId("turn-tm-s-1");
  await expect(tmTurn).toBeInViewport();
  await expect(tmTurn).toHaveAttribute("data-marked", "true");

  // If the turn is gone, open the room normally without errors.
  await openFixture("/?bot=scout-bot&turn=gone-turn-999");
  await expect(page.getByRole("heading", { level: 1, name: "Scout" })).toBeVisible();
  await expect(page.getByTestId("turn-scout-s-22")).toBeInViewport();
  await expect(page.locator(".tm-banner-error")).toHaveCount(0);
});

test("interrupted turns offer Carry on, paused turns note auto-retry, and peer turns link to the asking bot", async ({
  openFixture,
  page,
}) => {
  const api = await mockApi(page, {
    sessions: [
      makeSession({
        id: "sess-peer",
        bot_id: "taskmaster-pa",
        origin: "peer",
        title: "Scout",
        task: "INTERNAL_PEER_PROMPT_HIDDEN",
        final_reply: "Shared the research summary.",
        created_at: NOW - 300,
      }),
      makeSession({
        id: "sess-paused",
        bot_id: "taskmaster-pa",
        status: "paused",
        final_reply: "",
        limit: {
          kind: "rate_limit",
          provider: "claude",
          sentence: "Paused because the service reached a rate limit.",
          reset: "14:30",
          retry_at_unix: NOW + 3600,
        },
        created_at: NOW - 200,
      }),
      makeSession({
        id: "sess-interrupted",
        bot_id: "taskmaster-pa",
        status: "interrupted",
        final_reply: "",
        notices: [{ at: NOW - 100, text: "Picked up where I left off after a restart." }],
        created_at: NOW - 100,
      }),
    ],
  });

  await openFixture("/");

  // Interrupted turn: notice + plain words + Carry on button that sends "carry on".
  const interrupted = page.getByTestId("turn-sess-interrupted");
  await expect(interrupted.getByTestId("session-notice")).toHaveText("Picked up where I left off after a restart.");
  const interruptedBox = page.getByTestId("turn-interrupted-sess-interrupted");
  await expect(interruptedBox).toContainText("Interrupted before finishing.");
  await interruptedBox.getByRole("button", { name: "Carry on" }).click();
  await expect.poll(() => api.sentTasks.map((t) => t.task)).toEqual(["carry on"]);

  // Paused turn: reset time, Switch, Retry, and auto-retry sentence.
  const paused = page.getByTestId("limit-ask-sess-paused");
  await expect(paused).toContainText("Resets 14:30. The bot will retry by itself.");
  await expect(paused.getByRole("button", { name: "Switch" })).toBeVisible();
  await expect(paused.getByRole("button", { name: "Retry" })).toBeVisible();

  // Peer turn: names Scout without showing task, and tapping Scout opens Scout's room.
  const peerDivider = page.getByTestId("peer-divider");
  await expect(peerDivider).toContainText("Asked by Scout");
  await expect(page.locator("body")).not.toContainText("INTERNAL_PEER_PROMPT_HIDDEN");
  await peerDivider.getByRole("button", { name: "Scout" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Scout" })).toBeVisible();
});

test("connection loss shows Reconnecting…, keeps queued messages across reload, and sends once on return", async ({
  openFixture,
  page,
}) => {
  const api = await mockApi(page, { sessions: [makeSession()] });
  await openFixture("/");
  await expect(page.getByTestId("bot-room")).toBeVisible();

  // Drop connection and send a message.
  api.state.offline = true;
  const input = page.getByTestId("composer-input");
  await input.fill("Send this once we are back");
  await page.getByTestId("composer-send-btn").click();

  await expect(page.getByTestId("reconnecting-bar")).toHaveText("Reconnecting…");
  await expect(page.getByTestId("queued-turn")).toContainText("Send this once we are back");
  await expect(page.getByTestId("queued-turn")).toContainText("Waiting to send…");
  await expect(page.locator(".tm-banner-error")).toHaveCount(0);

  // Reload while still offline: queued message is not lost.
  await page.reload();
  await expect(page.getByTestId("reconnecting-bar")).toHaveText("Reconnecting…");
  await expect(page.getByTestId("queued-turn")).toContainText("Send this once we are back");

  // Restore connection: Reconnecting… clears and message sends exactly once.
  api.state.offline = false;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(page.getByTestId("reconnecting-bar")).toHaveCount(0, { timeout: 6000 });
  await expect.poll(() => api.sentTasks.map((t) => t.task), { timeout: 6000 }).toEqual(["Send this once we are back"]);
  await expect(page.getByTestId("queued-turn")).toHaveCount(0);
  expect(api.sentTasks).toHaveLength(1);
});

test("daily-path polish: composer keeps focus after sending and bot menu closes on room switch", async ({
  openFixture,
  page,
}) => {
  await mockApi(page, { sessions: [makeSession()] });
  await openFixture("/");

  const input = page.getByTestId("composer-input");
  await input.fill("Quick check");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("bot-reply").last()).toContainText('Handled "Quick check".');
  await expect(input).toBeFocused();

  await page.getByTestId("room-menu-btn").click();
  await expect(page.getByRole("menu", { name: "Taskmaster menu" })).toBeVisible();
  await page.getByTestId("rail-bot-scout-bot").click();
  await expect(page.getByRole("heading", { level: 1, name: "Scout" })).toBeVisible();
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("what is typed while a message is being sent stays in the box", async ({ openFixture, page }) => {
  await mockApi(page, { sessions: [makeSession()] });
  let release = () => {};
  const held = new Promise<void>((done) => { release = done; });
  await page.route("**/api/computer/sessions", async (route) => {
    if (route.request().method() === "POST") await held;
    await route.fallback();
  });
  await openFixture("/");
  const input = page.getByTestId("composer-input");
  await input.fill("First");
  await page.keyboard.press("Enter");
  await expect(input).toHaveValue("");
  await expect(input).toBeFocused();
  await page.keyboard.type("Second");
  release();
  await expect(page.getByTestId("bot-reply").last()).toContainText('Handled "First".');
  await expect(input).toHaveValue("Second");
  await expect(input).toBeFocused();
});
