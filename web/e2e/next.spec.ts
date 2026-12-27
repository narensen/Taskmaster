import { expect, lowContrast, test, type Page } from "./fixtures";

const NOW = Math.floor(Date.now() / 1000);

// Tiny valid SVG data URI rendered as base64 for live-window screen frame tests.
const SAMPLE_SCREEN_B64 = Buffer.from(
  `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="600" viewBox="0 0 960 600">
    <rect width="960" height="600" fill="#18181b"/>
    <rect x="0" y="0" width="960" height="44" fill="#242429"/>
    <circle cx="24" cy="22" r="6" fill="#ef4444"/><circle cx="44" cy="22" r="6" fill="#eab308"/><circle cx="64" cy="22" r="6" fill="#22c55e"/>
    <rect x="110" y="10" width="540" height="24" rx="5" fill="#141417"/>
    <text x="124" y="27" fill="#a1a1aa" font-family="monospace" font-size="13">https://github.com/acme/taskmaster/actions</text>
    <rect x="48" y="84" width="864" height="72" rx="8" fill="#222227"/>
    <text x="72" y="126" fill="#f4f4f5" font-family="sans-serif" font-size="22" font-weight="600">CI Pipeline · main #418</text>
    <rect x="48" y="180" width="864" height="56" rx="6" fill="#1f2922"/>
    <text x="72" y="214" fill="#4ade80" font-family="monospace" font-size="16">PASS  cargo test --workspace (142 passed)</text>
    <rect x="48" y="252" width="864" height="56" rx="6" fill="#1f2922"/>
    <text x="72" y="286" fill="#4ade80" font-family="monospace" font-size="16">PASS  web build &amp; lint (0 warnings)</text>
    <rect x="48" y="324" width="864" height="56" rx="6" fill="#2a241b"/>
    <text x="72" y="358" fill="#facc15" font-family="monospace" font-size="16">RUN   e2e browser checks (7/12)</text>
  </svg>`,
).toString("base64");

function makeSession(overrides: Record<string, unknown> = {}) {
  return {
    id: "sess-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    task: "Summarize today’s standup notes",
    origin: "user",
    harness: "claude",
    model: "claude-sonnet",
    status: "done",
    created_at: NOW - 180,
    parent_session_id: null,
    agents: [],
    steps: [
      { seq: 1, ts: NOW - 165, agent: "main", tool: "computer_files", summary: "Read notes.md", ok: true },
      { seq: 2, ts: NOW - 140, agent: "main", tool: "doc_create_docx", summary: "Drafted summary", ok: true },
    ],
    handoff: null,
    latest_screen: null,
    final_reply: "Here are the three action items from today’s standup:\n\n- Ship the bot-first shell\n- Verify mobile layout at 390 px\n- Close out the scheduled build check",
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
  };
}

/** The same moment in both themes, on a desktop and a phone, when a folder for pictures is given. */
async function shoot(page: Page, name: string) {
  const dir = process.env.CHECK_SHOTS;
  if (!dir) return;
  const before = page.viewportSize()!;
  for (const [size, width, height] of [["desktop", 1360, 860], ["phone", 390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(350);
      await page.screenshot({ path: `${dir}/${name}-${size}-${colorScheme}.png` });
    }
  }
  await page.setViewportSize(before);
}

async function mockBotApi(
  page: Page,
  opts: {
    sessions?: ReturnType<typeof makeSession>[];
    inboxCards?: Record<string, unknown>[];
    routines?: Record<string, unknown>[];
    bots?: Record<string, unknown>[];
  } = {},
) {
  const bots = opts.bots ?? [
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
      colors: { primary: "#2563EB", secondary: "#0F2744", accent: "#2563EB", eyes: "#111116", bg: "transparent", finish: "glossy" },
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
  const cards = [...(opts.inboxCards ?? [])];
  const routines = [...(opts.routines ?? [])];

  await page.route("**/api/bots", async (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as Record<string, unknown>;
      const created = {
        id: `bot-${Date.now().toString(36)}`,
        name: String(body.name ?? "Helper"),
        tagline: String(body.tagline ?? ""),
        description: "",
        avatar: "",
        model_3d: String(body.model_3d ?? "lumi"),
        colors: body.colors,
        category: "custom",
        builtin: false,
        pinned: false,
        harness: "",
        model: "",
        desktop_mode: "",
        greeting: "",
        instructions: String(body.instructions ?? ""),
        capabilities: (body.capabilities as string[]) ?? [],
        starters: [],
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString(),
      };
      bots.push(created);
      return route.fulfill({ json: { ok: true, bot: created } });
    }
    return route.fulfill({
      json: { bots, avatars: [], capabilities: [], default_bot_id: "taskmaster-pa" },
    });
  });

  await page.route("**/api/inbox/bots*", (route) =>
    route.fulfill({
      json: {
        bots: bots.map((b) => ({ id: b.id, name: b.name })),
        cards: cards.filter((c) => c.status === "open"),
        open_count: cards.filter((c) => c.status === "open").length,
        watch_runs: [],
      },
    }),
  );

  await page.route("**/api/bots/*/cards*", (route) => {
    const url = new URL(route.request().url());
    const match = /\/api\/bots\/([^/]+)\/cards/.exec(url.pathname);
    const botId = match?.[1] ?? "taskmaster-pa";
    return route.fulfill({ json: { cards: cards.filter((c) => c.bot_id === botId) } });
  });

  await page.route("**/api/bots/*/pages*", (route) => route.fulfill({ json: { pages: [] } }));
  await page.route("**/api/computer/status", (route) =>
    route.fulfill({ json: { enabled: true, mode: "virtual", virtual_desktop: { available: true, xvfb_installed: true, wm: null, running: false, display: null, width: 1280, height: 800, install_hint: null }, display: null, wayland: null, wayland_remote_connected: false, screenshot_backend: null, pointer_backend: null, keyboard_backend: null, window_backend: null, clipboard_backend: null, install_hint: null } }),
  );
  await page.route("**/api/computer/routines", (route) =>
    route.fulfill({ json: { routines } }),
  );
  await page.route("**/api/computer/routines/*/toggle", (route) => {
    const id = /\/routines\/([^/]+)\/toggle/.exec(new URL(route.request().url()).pathname)?.[1];
    const body = route.request().postDataJSON() as { enabled: boolean };
    const r = routines.find((x) => x.id === id);
    if (r) r.enabled = body.enabled;
    return route.fulfill({ json: { routine: r ?? {} } });
  });
  await page.route("**/api/computer/routines/*/remove", (route) => {
    const id = /\/routines\/([^/]+)\/remove/.exec(new URL(route.request().url()).pathname)?.[1];
    const idx = routines.findIndex((x) => x.id === id);
    if (idx >= 0) routines.splice(idx, 1);
    return route.fulfill({ json: { removed: true } });
  });

  await page.route("**/api/computer/sessions/*/stream*", (route) =>
    route.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body: ": keepalive\n\n",
    }),
  );

  await page.route("**/api/computer/sessions/*/resume", (route) => {
    const id = /\/sessions\/([^/]+)\/resume/.exec(new URL(route.request().url()).pathname)?.[1];
    const hit = sessions.find((s) => s.id === id);
    if (hit) {
      hit.status = "done";
      hit.handoff = null;
      hit.final_reply = "Thanks — sent the update.";
    }
    return route.fulfill({ json: hit ?? makeSession({ id: id ?? "s" }) });
  });

  await page.route("**/api/computer/sessions/*/cancel", (route) => {
    const id = /\/sessions\/([^/]+)\/cancel/.exec(new URL(route.request().url()).pathname)?.[1];
    const hit = sessions.find((s) => s.id === id);
    if (hit) hit.status = "cancelled";
    return route.fulfill({ json: { ok: true } });
  });

  await page.route("**/api/computer/sessions/*/steer", (route) =>
    route.fulfill({ json: { outcome: "queued" } }),
  );

  await page.route("**/api/computer/sessions/*", (route) => {
    const id = /\/sessions\/([^/?]+)$/.exec(new URL(route.request().url()).pathname)?.[1];
    const hit = sessions.find((s) => s.id === id);
    return route.fulfill({ json: hit ?? makeSession({ id: id ?? "missing" }) });
  });

  await page.route("**/api/computer/sessions", async (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as { task: string; bot_id?: string };
      const created = makeSession({
        id: `sess-sent-${sessions.length + 1}`,
        bot_id: body.bot_id || "taskmaster-pa",
        task: body.task,
        status: "done",
        created_at: Math.floor(Date.now() / 1000),
        final_reply: `Got it — handled “${body.task}”.`,
      });
      sessions.push(created);
      return route.fulfill({ json: created });
    }
    return route.fulfill({ json: { sessions: sessions.map(toSummary) } });
  });

  return { bots, sessions, cards, routines };
}

test("opening the app lands in a conversation without old stylesheet or model pickers", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [makeSession()] });
  await openFixture("/");

  await expect(page.getByTestId("next-shell")).toBeVisible();
  await expect(page.getByTestId("bot-room")).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name: "Taskmaster" })).toBeVisible();
  await expect(page.getByTestId("bot-reply")).toContainText("Ship the bot-first shell");

  // Confirm no legacy stylesheet and no engine/model selector in the room.
  const hasLegacyCss = await page.evaluate(() =>
    Array.from(document.querySelectorAll('link[rel="stylesheet"]')).some((el) =>
      (el as HTMLLinkElement).href.includes("legacyEntry"),
    ),
  );
  expect(hasLegacyCss).toBe(false);
  await expect(page.locator("[data-testid='bot-room'] select")).toHaveCount(0);
});

test("sending a message adds it to the continuous conversation", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [] });
  await openFixture("/");

  await expect(page.getByTestId("empty-room")).toBeVisible();
  const input = page.getByTestId("composer-input");
  await input.fill("Check my calendar for tomorrow morning");
  await page.getByTestId("composer-send-btn").click();

  await expect(page.locator(".tm-user-text")).toHaveText("Check my calendar for tomorrow morning");
  await expect(page.getByTestId("bot-reply")).toContainText("Got it — handled");
});

test("a scheduled session never renders its internal prompt", async ({ openFixture, page }) => {
  const secretPrompt = "[SCHEDULED ROUTINE \"Check the build\"] INTERNAL_SYSTEM_PROMPT_DO_NOT_SHOW run diagnostics";
  const promiseSession = makeSession({
    id: "sess-sched-1",
    origin: "promise",
    title: "Check the build",
    task: secretPrompt,
    final_reply: "All 42 checks passed on main.",
  });
  const legacySched = makeSession({
    id: "sess-sched-2",
    origin: undefined,
    task: "[SCHEDULED ROUTINE \"Morning brief\"] INTERNAL_LEGACY_PROMPT_HIDDEN summarize mail",
    final_reply: "Three urgent threads waiting.",
    created_at: NOW - 60,
  });
  await mockBotApi(page, { sessions: [promiseSession, legacySched] });
  await openFixture("/");

  const dividers = page.getByTestId("scheduled-divider");
  await expect(dividers).toHaveCount(2);
  await expect(dividers.nth(0)).toContainText("Scheduled: Check the build");
  await expect(dividers.nth(1)).toContainText("Scheduled: Morning brief");
  await expect(page.locator("body")).not.toContainText("INTERNAL_SYSTEM_PROMPT_DO_NOT_SHOW");
  await expect(page.locator("body")).not.toContainText("INTERNAL_LEGACY_PROMPT_HIDDEN");
});

test("an ask is answerable in the room and the Needs you count drops immediately", async ({ openFixture, page }) => {
  const waitingSession = makeSession({
    id: "sess-ask",
    status: "needs_human",
    final_reply: "",
    handoff: {
      id: "ho-1",
      agent_name: "Taskmaster",
      category: "confirmation",
      reason: "Send the Friday update to the team?",
      instructions: "Nothing is sent until you say yes.",
      options: ["Yes, send it", "Hold off"],
    },
  });
  const deletedBotCard = {
    id: "card-orphan",
    bot_id: "bot-gone-9912",
    session_id: null,
    kind: "question",
    status: "open",
    created_at: NOW - 300,
    prompt: "Keep weekly digest enabled?",
    options: ["Keep", "Stop"],
    multi: false,
    allow_custom: false,
    allow_skip: false,
    payload: {},
  };
  await mockBotApi(page, { sessions: [waitingSession], inboxCards: [deletedBotCard] });
  await openFixture("/");

  // Rail shows 2 open asks (1 handoff + 1 orphan card).
  await expect(page.getByTestId("rail-needs-count")).toHaveText("2");

  // Visit Needs you: confirms exact list length = 2 and deleted bot never shows raw id.
  await page.getByTestId("rail-needs").click();
  await expect(page.getByTestId("need-item")).toHaveCount(2);
  await expect(page.getByTestId("needs-list")).toContainText("Deleted bot");
  await expect(page.getByTestId("needs-list")).not.toContainText("bot-gone-9912");

  // Return to Taskmaster room and answer the handoff in place.
  await page.getByTestId("rail-bot-taskmaster-pa").click();
  const ask = page.getByTestId("handoff-ask-sess-ask");
  await expect(ask).toContainText("Send the Friday update to the team?");
  await ask.getByRole("button", { name: "Yes, send it" }).click();

  // Count drops from 2 to 1 and reply appears.
  await expect(page.getByTestId("rail-needs-count")).toHaveText("1");
  await expect(page.getByTestId("bot-reply")).toContainText("Thanks — sent the update.");
});

test("failure text is calm and technical details stay behind a disclosure", async ({ openFixture, page }) => {
  const failedSession = makeSession({
    id: "sess-fail",
    status: "failed",
    final_reply: "",
    error: "Error: spawn /usr/local/bin/foo ENOENT exit code 127\n    at ChildProcess.spawn",
  });
  const limitSession = makeSession({
    id: "sess-limit",
    status: "failed",
    created_at: NOW - 30,
    final_reply: "",
    error: "usage limit",
    limit: {
      kind: "quota",
      provider: "claude",
      sentence: "Reached your Claude usage limit.",
      reset: "21:30",
    },
  });
  await mockBotApi(page, { sessions: [failedSession, limitSession] });
  await openFixture("/");

  const failure = page.getByTestId("turn-failure");
  await expect(failure).toBeVisible();
  await expect(failure).toContainText("Stopped because an engine isn’t ready on this computer.");
  await expect(failure.getByRole("button", { name: "Try again" })).toBeVisible();
  await expect(failure.locator(".tm-failure-raw")).toBeHidden();
  await failure.getByText("Details").click();
  await expect(failure.locator(".tm-failure-raw")).toBeVisible();
  await expect(failure.locator(".tm-failure-raw")).toContainText("ENOENT");

  const limitAsk = page.getByTestId("limit-ask-sess-limit");
  await expect(limitAsk).toContainText("Reached your Claude usage limit.");
  await expect(limitAsk).toContainText("Resets 21:30");
  await expect(limitAsk.getByRole("button", { name: "Switch" })).toBeVisible();
  await expect(limitAsk.getByRole("button", { name: "Retry" })).toBeVisible();
});

test("live window opens while working with a screen frame and closes with Escape", async ({ openFixture, page }) => {
  const working = makeSession({
    id: "sess-work",
    status: "running",
    final_reply: "",
    latest_screen: {
      mime: "image/svg+xml",
      data: SAMPLE_SCREEN_B64,
      info: "github.com/acme/taskmaster/actions",
    },
  });
  await mockBotApi(page, { sessions: [working] });
  await openFixture("/");

  const win = page.getByTestId("live-window");
  await expect(win).toBeVisible();
  await expect(page.getByTestId("composer-stop-btn")).toBeVisible();
  await expect(page.getByTestId("composer-send-btn")).toContainText("Add");

  await page.keyboard.press("Escape");
  await expect(win).toHaveCount(0);
  await expect(page.getByTestId("reopen-window-btn")).toBeVisible();
  await page.getByTestId("reopen-window-btn").click();
  await expect(win).toBeVisible();
});

test("live window streams with session_id via object URLs and sends session_id on takeover actions", async ({ openFixture, page }) => {
  const streamUrls: string[] = [];
  const actBodies: Record<string, unknown>[] = [];
  const working = makeSession({
    id: "sess-stream-1",
    status: "running",
    final_reply: "",
    steps: [{ seq: 1, ts: NOW - 5, agent: "main", tool: "browser_open", summary: "Open example.com", ok: true }],
    latest_screen: {
      mime: "image/svg+xml",
      data: SAMPLE_SCREEN_B64,
      info: "example.com",
    },
  });
  await mockBotApi(page, { sessions: [working] });
  await page.route("**/api/computer/screen/stream*", async (route) => {
    streamUrls.push(route.request().url());
    const line = JSON.stringify({
      mime: "image/svg+xml",
      data: SAMPLE_SCREEN_B64,
      info: "example.com",
      hash: "stream-h1",
      unchanged: false,
    });
    await route.fulfill({
      status: 200,
      contentType: "application/x-ndjson",
      body: `${line}\n`,
    });
  });
  await page.route("**/api/computer/act", async (route) => {
    actBodies.push(route.request().postDataJSON() as Record<string, unknown>);
    await route.fulfill({
      status: 200,
      json: {
        ok: true,
        result: "clicked",
        screen: { mime: "image/svg+xml", data: SAMPLE_SCREEN_B64, info: "after-click", hash: "click-h2" },
      },
    });
  });

  await openFixture("/");
  const win = page.getByTestId("live-window");
  await expect(win).toBeVisible();
  const img = win.locator("img");
  await expect(img).toHaveAttribute("src", /^blob:/);
  await expect.poll(() => streamUrls.length).toBeGreaterThan(0);
  expect(streamUrls[0]).toContain("session_id=sess-stream-1");

  await page.getByTestId("window-takeover-btn").click();
  await img.click({ position: { x: 40, y: 40 } });
  await expect.poll(() => actBodies.length).toBe(1);
  expect(actBodies[0]?.session_id).toBe("sess-stream-1");
  expect(actBodies[0]?.action).toBe("click");
});

test("on a phone the live view leaves the current work and the composer in view", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockBotApi(page, {
    sessions: [
      ...[1, 2, 3, 4].map((n) => makeSession({ id: `old-${n}`, created_at: NOW - 900 + n })),
      makeSession({
        id: "sess-work",
        status: "running",
        final_reply: "",
        latest_screen: { mime: "image/svg+xml", data: SAMPLE_SCREEN_B64, info: "example.com" },
      }),
    ],
  });
  await openFixture("/");

  await expect(page.getByTestId("live-window")).toBeVisible();
  await expect(page.getByTestId("live-work")).toBeInViewport({ ratio: 1 });
  // The live view slides in, so a slow machine can measure it before it has settled.
  await expect(async () => {
    const [view, work, line] = await Promise.all(
      ["live-window", "live-work", "day-line"].map(async (id) => (await page.getByTestId(id).boundingBox())!),
    );
    expect(view!.y).toBeGreaterThanOrEqual(line!.y + line!.height - 1);
    expect(work!.y).toBeGreaterThan(view!.y + view!.height);
  }).toPass({ timeout: 5000 });
  await expect(page.getByTestId("composer-stop-btn")).toBeInViewport();

  // Once the person scrolls up to read, nothing pulls them back down.
  await page.mouse.move(190, 600);
  await page.mouse.wheel(0, -600);
  await expect(page.getByTestId("live-work")).not.toBeInViewport();
  await page.setViewportSize({ width: 390, height: 780 });
  await page.waitForTimeout(300);
  await expect(page.getByTestId("live-work")).not.toBeInViewport();
});

test("phone layout at 390 px has no horizontal scroll and opens bots list on back", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockBotApi(page, {
    sessions: [makeSession()],
    routines: [
      {
        id: "r1",
        name: "Check the build",
        kind: "cron",
        schedule: "weekdays",
        prompt: "Check CI and report failures.",
        bot_id: "taskmaster-pa",
        mode: "virtual",
        created_by: "user",
        enabled: true,
        notify: true,
        run_count: 4,
        last_status: "done",
        next_run_at: new Date(Date.now() + 3600_000).toISOString(),
      },
    ],
  });
  await openFixture("/");

  await expect(page.getByTestId("bot-room")).toBeVisible();
  const overflowRoom = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflowRoom).toBe(0);

  await page.getByTestId("mobile-back-btn").click();
  await expect(page.getByTestId("shell-rail")).toBeVisible();
  const overflowList = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflowList).toBe(0);

  await page.getByTestId("rail-promises").click();
  await expect(page.getByTestId("promises-page")).toBeVisible();
  const overflowPromises = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflowPromises).toBe(0);
});

test("the old coding app (Studio) still opens on full page load", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [makeSession()] });
  await openFixture("/");

  await expect(page.getByTestId("shell-rail")).not.toContainText("Studio");
  await page.getByTestId("rail-palette-btn").click();
  await page.keyboard.type("Studio");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/runs$/);
  await expect(page.locator(".shell")).toBeVisible();
});

test("new shell meets WCAG AA contrast in both light and dark themes", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [makeSession()] });
  for (const theme of ["light", "dark"] as const) {
    await page.addInitScript((t) => {
      localStorage.setItem("taskmaster.next.theme", t);
    }, theme);
    await openFixture("/");
    await expect(page.getByTestId("bot-room")).toBeVisible();
    expect(await lowContrast(page), `room (${theme})`).toEqual([]);
  }
});

/** A pretend microphone and speaker: `heard` is what the person says next, `spoken` is what was read aloud. */
async function mockVoice(page: Page) {
  await page.route("**/api/voice/**", (route) => route.fulfill({ json: { ready: true, model: null } }));
  await page.route("**/api/computer/voice/**", (route) => route.fulfill({ status: 503, json: { error: "off" } }));
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    const state = { heard: "", spoken: [] as string[], open: 0 };
    w.__voice = state;
    class Recognition {
      onresult: ((e: unknown) => void) | null = null;
      onend: (() => void) | null = null;
      start() { state.open += 1; }
      stop() {
        state.open -= 1;
        this.onresult?.({ results: [Object.assign([{ transcript: state.heard }], { isFinal: true })] });
        this.onend?.();
      }
      abort() { state.open -= 1; }
    }
    w.SpeechRecognition = w.webkitSpeechRecognition = Recognition;
    navigator.mediaDevices.getUserMedia = () => Promise.reject(new DOMException("none", "NotFoundError"));
    Object.defineProperty(window, "speechSynthesis", {
      value: {
        cancel() {},
        resume() {},
        speak(u: SpeechSynthesisUtterance) {
          state.spoken.push(u.text);
          setTimeout(() => u.onend?.(new Event("end") as SpeechSynthesisEvent), 60);
        },
      },
    });
  });
  const voice = () => page.evaluate(() => (window as unknown as { __voice: { spoken: string[]; open: number } }).__voice);
  return {
    voice,
    async sayAloud(text: string) {
      await expect(page.locator(".tm-talk-state")).toHaveText("Listening");
      await page.evaluate((t) => { (window as unknown as { __voice: { heard: string } }).__voice.heard = t; }, text);
      await page.locator(".tm-talk-bot").click();
    },
  };
}

test("talking to a bot: it listens, answers aloud, and listens again until closed", async ({ openFixture, page }) => {
  const { voice, sayAloud } = await mockVoice(page);
  await mockBotApi(page, { sessions: [] });
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  const talk = page.getByTestId("talk-view");
  await sayAloud("What is on my calendar");
  await expect(talk.locator(".tm-talk-heard")).toHaveText("What is on my calendar");
  await expect(talk.locator(".tm-talk-saying")).toContainText("Got it — handled");
  await expect.poll(async () => (await voice()).spoken.join(" ")).toContain("handled");
  await expect(talk).toHaveAttribute("data-mood", "listening");
  if (process.env.TALK_SHOTS) await page.screenshot({ path: `${process.env.TALK_SHOTS}/talk.png` });

  await page.keyboard.press("Escape");
  await expect(talk).toHaveCount(0);
  expect((await voice()).open).toBe(0);
  await expect(page.getByTestId("talk-btn")).toBeFocused();
  await expect(page.locator(".tm-user-text")).toHaveText("What is on my calendar");
});

test("a bot that works can be talked to about anything, and its work goes on", async ({ openFixture, page }) => {
  const { voice, sayAloud: tell } = await mockVoice(page);
  const work = makeSession({ id: "sess-work", task: "Compare three hotels", status: "running", final_reply: "", created_at: Math.floor(Date.now() / 1000) - 60 });
  const api = await mockBotApi(page, { sessions: [work] });
  const said: string[] = [];
  await page.route("**/api/computer/sessions/sess-work/talk", (route) => {
    const { text } = route.request().postDataJSON() as { text: string };
    said.push(text);
    return route.fulfill({ json: text.includes("jazz") ? { kind: "talk", say: "I do, mostly the slow ones." } : { kind: "later", say: "I’ll do that next, right after this." } });
  });
  await page.route("**/api/computer/sessions/sess-work/stream*", (route) =>
    route.fulfill({ status: 200, contentType: "text/event-stream", body: `retry: 300\nevent: snapshot\ndata: ${JSON.stringify(api.sessions.find((s) => s.id === "sess-work"))}\n\n` }),
  );
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  const talk = page.getByTestId("talk-view");
  await expect(talk.getByTestId("talk-work")).toBeVisible();
  await tell("Do you like jazz");
  await expect.poll(async () => (await voice()).spoken.at(-1)).toBe("I do, mostly the slow ones.");
  await tell("And then email Sam");
  await expect.poll(async () => (await voice()).spoken.at(-1)).toBe("I’ll do that next, right after this.");
  await expect(talk.getByTestId("talk-work")).toBeVisible();
  if (process.env.TALK_SHOTS) await page.screenshot({ path: `${process.env.TALK_SHOTS}/talk-busy.png` });
  expect(said).toEqual(["Do you like jazz", "And then email Sam"]);
  const done = api.sessions.find((s) => s.id === "sess-work")!;
  done.status = "done";
  done.final_reply = "The one by the river is best.";
  await expect.poll(async () => (await voice()).spoken.at(-1), { timeout: 15_000 }).toBe("The one by the river is best.");
  await expect(talk.locator(".tm-talk-state")).toHaveText("Listening");
});

test("talking never approves anything: a question is read aloud and needs a tap", async ({ openFixture, page }) => {
  const { voice, sayAloud } = await mockVoice(page);
  const api = await mockBotApi(page, { sessions: [] });
  await page.route("**/api/computer/sessions", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const ask = makeSession({
      id: "sess-voice-ask", task: "Send the update", status: "needs_human", final_reply: "", created_at: Math.floor(Date.now() / 1000),
      handoff: { id: "ho-9", agent_name: "Taskmaster", category: "confirmation", reason: "Send the Friday update to the team?", instructions: "Nothing is sent until you say yes.", options: ["Yes, send it", "Hold off"] },
    });
    api.sessions.push(ask);
    return route.fulfill({ json: ask });
  });
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  await sayAloud("Send the update");
  const talk = page.getByTestId("talk-view");
  await expect(talk).toHaveAttribute("data-mood", "waiting");
  expect((await voice()).spoken).toEqual(["Send the Friday update to the team?"]);
  await page.locator(".tm-talk-bot").click();
  await expect(talk).toHaveAttribute("data-mood", "waiting");
  expect((await voice()).open).toBe(0);
  if (process.env.TALK_SHOTS) await page.screenshot({ path: `${process.env.TALK_SHOTS}/ask.png` });
  await talk.getByRole("button", { name: "Yes, send it" }).click();
  await expect.poll(async () => (await voice()).spoken.join(" ")).toContain("sent the update");
  await expect(talk).toHaveAttribute("data-mood", "listening");
});

test("saying stop ends the work in progress", async ({ openFixture, page }) => {
  const { voice, sayAloud } = await mockVoice(page);
  const api = await mockBotApi(page, { sessions: [makeSession({ id: "sess-busy", status: "running", final_reply: "" })] });
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  await sayAloud("Stop");
  await expect.poll(async () => (await voice()).spoken).toEqual(["Stopped."]);
  expect(api.sessions[0]!.status).toBe("cancelled");
  expect(api.sessions).toHaveLength(1);
});

test("closing while the microphone prompt is open leaves no microphone on", async ({ openFixture, page }) => {
  await mockVoice(page);
  await mockBotApi(page, { sessions: [] });
  await openFixture("/");
  await page.evaluate(() => {
    const w = window as unknown as { __grant: () => void; __live: () => string[] };
    const tracks: MediaStreamTrack[] = [];
    navigator.mediaDevices.getUserMedia = () =>
      new Promise((resolve) => {
        const before = w.__grant;
        w.__grant = () => {
          before?.();
          const stream = new AudioContext().createMediaStreamDestination().stream;
          tracks.push(...stream.getTracks());
          resolve(stream);
        };
      });
    w.__live = () => tracks.map((t) => t.readyState);
  });
  await page.getByTestId("talk-btn").click();
  await expect(page.getByTestId("talk-view")).toBeVisible();
  await page.getByRole("button", { name: "End conversation" }).click();
  await page.evaluate(() => (window as unknown as { __grant: () => void }).__grant());
  await expect.poll(() => page.evaluate(() => [...new Set((window as unknown as { __live: () => string[] }).__live())])).toEqual(["ended"]);
});

test("a new bot can wear any of the twelve looks", async ({ openFixture, page }) => {
  const api = await mockBotApi(page, { sessions: [] });
  await openFixture("/");
  await page.getByRole("button", { name: "New bot" }).first().click();
  const looks = page.getByRole("radiogroup", { name: "Choose a look" }).getByRole("radio");
  await expect(looks).toHaveCount(12);
  await page.getByRole("radio", { name: "Octopus" }).click();
  if (process.env.TALK_SHOTS) await page.screenshot({ path: `${process.env.TALK_SHOTS}/picker.png` });
  await page.getByTestId("new-bot-form").locator("input").first().fill("Inky");
  await page.getByTestId("new-bot-submit").click();
  await expect.poll(() => api.bots.find((b) => b.name === "Inky")?.model_3d).toBe("ink");
});

const VERIFIED = { verified: true, action_count: 2, mutating_actions: 1, typed_or_sent: false, post_action_screen: false, note: "" };
const NO_SEND_NOTE = "No send or submit action was recorded.";

test("a checked reply says so in one line that opens to what was looked at", async ({ openFixture, page }) => {
  await mockBotApi(page, {
    sessions: [makeSession({
      task: "Put the March numbers in a budget sheet",
      final_reply: "The March budget is ready, and I will remind you on Friday.",
      verification: { ...VERIFIED, checked: [
        { text: "budget.xlsx is in Documents, 14 KB.", state: "confirmed" },
        { text: "The Friday reminder is set for 09:00.", state: "confirmed" },
      ] },
    })],
  });
  await openFixture("/");
  const line = page.getByRole("button", { name: "Checked", exact: true });
  await expect(line).toHaveAttribute("aria-expanded", "false");
  await expect(page.getByTestId("checked-list")).toBeHidden();
  await shoot(page, "checked-closed");

  await line.focus();
  await page.keyboard.press("Enter");
  await expect(line).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByTestId("checked-list").getByRole("listitem")).toHaveText([
    "Confirmedbudget.xlsx is in Documents, 14 KB.",
    "ConfirmedThe Friday reminder is set for 09:00.",
  ]);
  expect(await lowContrast(page)).toEqual([]);
  await shoot(page, "checked-open");
});

test("something missing is shown without a tap, and said only once", async ({ openFixture, page }) => {
  await mockBotApi(page, {
    sessions: [makeSession({
      task: "Save the invoice and tell Priya it is paid",
      final_reply: "I wrote to Priya. The invoice did not download, so that part is not done.",
      verification: { ...VERIFIED, verified: false, note: NO_SEND_NOTE, checked: [
        { text: "The notes are in Documents, 3 KB.", state: "confirmed" },
        { text: "The message to Priya may not have arrived.", state: "unknown" },
        { text: "invoice-march.pdf is not in Downloads.", state: "missing" },
      ] },
    })],
  });
  await openFixture("/");
  const items = page.getByTestId("checked-list").getByRole("listitem");
  await expect(items).toHaveText(["Missinginvoice-march.pdf is not in Downloads."]);
  await expect(page.getByTestId("checked-line")).toHaveText("Checked, 1 missing, 1 unclear");
  await expect(page.getByTestId("unconfirmed-note")).toHaveCount(0);
  await shoot(page, "missing");
  await page.getByTestId("checked-line").click();
  await expect(items).toHaveCount(3);
  await expect(items.nth(1)).toHaveText("UnclearThe message to Priya may not have arrived.");
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
  expect((await page.getByTestId("checked-line").boundingBox())!.height).toBeGreaterThanOrEqual(44);
  await shoot(page, "missing-open");
});

test("what could not be told is neither a success nor a failure, and nothing checked adds no line", async ({ openFixture, page }) => {
  const reply = (id: string, verification: unknown, n: number) =>
    makeSession({ id, verification, created_at: NOW - 100 + n, final_reply: `Reply ${id}` });
  await mockBotApi(page, {
    sessions: [
      reply("unknown", { ...VERIFIED, checked: [{ text: "The message to Priya may not have arrived.", state: "unknown" }] }, 1),
      reply("newer-state", { ...VERIFIED, checked: [{ text: "The page changed.", state: "something-new" }] }, 2),
      reply("absent", { ...VERIFIED, verified: false, note: NO_SEND_NOTE }, 3),
      reply("empty", { ...VERIFIED, checked: [] }, 4),
      reply("none", null, 5),
    ],
  });
  await openFixture("/");
  for (const id of ["unknown", "newer-state"]) {
    const line = page.getByTestId(`turn-${id}`).getByTestId("checked-line");
    await expect(line).toHaveText("Checked, 1 unclear");
    await line.click();
    await expect(page.getByTestId(`turn-${id}`).getByTestId("checked-list")).toContainText("Unclear");
  }
  for (const id of ["absent", "empty", "none"]) {
    await expect(page.getByTestId(`turn-${id}`).getByTestId("bot-reply")).toBeVisible();
    await expect(page.getByTestId(`turn-${id}`).getByTestId("checked-line")).toHaveCount(0);
  }
  // An older daemon still warns the old way.
  await expect(page.getByTestId("turn-absent").getByTestId("unconfirmed-note")).toContainText("Sending was not confirmed");
});

const CATCH_UP = makeSession({
  id: "sess-checkin",
  origin: "checkin",
  title: "Morning catch-up",
  task: "",
  steps: [],
  created_at: NOW - 60,
  final_reply: "Finished since yesterday: the March budget and the flight search.\nNeeds you: the Friday update is waiting for a yes.\nFailed: the build check, because GitHub asked for a sign-in.\nPromised today: the standup notes at 14:00.",
});

test("a catch-up reads as the bot speaking first", async ({ openFixture, page }) => {
  await mockBotApi(page, {
    sessions: [
      makeSession({ id: "sess-failed", status: "failed", final_reply: "", error: "The page closed", created_at: NOW - 400 }),
      CATCH_UP,
      makeSession({ id: "sess-priya", origin: "promise", title: "Priya replied", task: "internal prompt", steps: [], created_at: NOW - 30, final_reply: "Priya says Friday at 18:00 works. Do you want me to draft an answer?" }),
    ],
  });
  await openFixture("/");
  const turn = page.getByTestId("turn-sess-checkin");
  await expect(turn.getByTestId("bot-first")).toContainText("Morning catch-up");
  await expect(turn.locator("time")).toHaveText(/\d\d:\d\d$/);
  await expect(turn.getByTestId("bot-reply")).toContainText("Needs you: the Friday update");
  // The person never wrote anything here, and nothing says otherwise.
  await expect(turn.locator(".tm-user-turn")).toHaveCount(0);
  await expect(page.locator(".tm-user-turn")).toHaveCount(1);
  await expect(page.getByTestId("day-line").getByRole("button", { name: /catch-up/i })).toHaveCount(0);
  await expect(page.getByTestId("turn-sess-priya").getByTestId("bot-first")).toContainText("Priya replied");
  await expect(page.locator("body")).not.toContainText("Scheduled: Priya");
  await expect(page.locator("body")).not.toContainText("internal prompt");
  expect(await lowContrast(page)).toEqual([]);
  await shoot(page, "catch-up");
});

test("a catch-up does not hide that the last job stopped", async ({ openFixture, page }) => {
  await mockBotApi(page, {
    sessions: [makeSession({ status: "failed", final_reply: "", error: "The page closed", created_at: NOW - 400 }), CATCH_UP],
  });
  await openFixture("/");
  await expect(page.locator(".tm-room-status")).toHaveText("Stopped — needs a look");
});

test("a look that found nothing leaves no trace, and its signal is never shown", async ({ openFixture, page }) => {
  await mockBotApi(page, {
    sessions: [
      makeSession({ id: "sess-kept" }),
      makeSession({ id: "sess-silent", origin: "promise", title: "Waiting for Priya", final_reply: "NOTHING_NEW", created_at: NOW - 50 }),
      makeSession({ id: "sess-chatty", origin: "promise", title: "Priya replied", final_reply: "Priya said yes.\n\n**NOTHING_NEW**", created_at: NOW - 40 }),
      makeSession({ id: "sess-live", origin: "promise", title: "Waiting for Sam", status: "running", final_reply: "", stream_text: "NOTHING_N", steps: [], created_at: NOW - 5 }),
    ],
  });
  await openFixture("/");
  await expect(page.getByTestId("turn-sess-chatty")).toContainText("Priya said yes.");
  await expect(page.getByTestId("turn-sess-live")).toBeVisible();
  await expect(page.getByTestId("turn-sess-silent")).toHaveCount(0);
  await expect(page.getByTestId("day-line").getByRole("button", { name: /Waiting for Priya/ })).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText("NOTHING_N");
});

test("the talk screen shows a catch-up to read, and never takes one for an answer", async ({ openFixture, page }) => {
  const { voice, sayAloud } = await mockVoice(page);
  const api = await mockBotApi(page, { sessions: [CATCH_UP] });
  await page.route("**/api/computer/sessions", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const asked = makeSession({ id: "sess-asked", task: "What is next", status: "running", final_reply: "", created_at: Math.floor(Date.now() / 1000) });
    // The daily message lands while the person waits for their answer.
    api.sessions.push(asked, { ...CATCH_UP, id: "sess-checkin-2", created_at: Math.floor(Date.now() / 1000) + 1 });
    return route.fulfill({ json: asked });
  });
  await page.route("**/api/computer/sessions/sess-asked/stream*", (route) =>
    route.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body: `retry: 300\nevent: snapshot\ndata: ${JSON.stringify(api.sessions.find((s) => s.id === "sess-asked"))}\n\n`,
    }),
  );
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  const talk = page.getByTestId("talk-view");
  await expect(talk.getByTestId("talk-news")).toContainText("Morning catch-up");
  await expect(talk.getByTestId("talk-news")).toContainText("the standup notes at 14:00");
  await shoot(page, "talk");
  await sayAloud("What is next");
  await expect(talk.getByTestId("talk-news")).toHaveCount(0);
  await expect(talk).toHaveAttribute("data-mood", "working");
  await page.waitForTimeout(2600);
  expect((await voice()).spoken.filter((t) => t !== "On it.")).toEqual([]);
  const asked = api.sessions.find((s) => s.id === "sess-asked")!;
  asked.status = "done";
  asked.final_reply = "The standup is next.";
  await expect.poll(async () => (await voice()).spoken.at(-1), { timeout: 15_000 }).toBe("The standup is next.");
});

test("Promises shows who a bot waits for, and Stop waiting ends it", async ({ openFixture, page }) => {
  const base = { kind: "cron", schedule: "*/30 * * * *", bot_id: "taskmaster-pa", mode: "virtual", created_by: "agent", notify: true, run_count: 3, last_status: "done", last_run_id: "gone" };
  const soon = new Date(Date.now() + 20 * 60_000).toISOString();
  await mockBotApi(page, {
    sessions: [makeSession()],
    routines: [
      { ...base, id: "f1", name: "follow_up_priya", prompt: "Look for a reply. Say NOTHING_NEW if there is none.", enabled: true, next_run_at: soon, follow_up: { who: "Priya", about: "Friday practice", where: "WhatsApp", until: new Date(Date.now() + 3 * 86_400_000).toISOString() } },
      { ...base, id: "f2", name: "x", prompt: "Look.", enabled: true, follow_up: { who: "Sam" } },
      { ...base, id: "f3", name: "y", prompt: "Look.", enabled: false, follow_up: { who: "the landlord", about: "the boiler", where: "Gmail", until: "2026-01-05" } },
      { ...base, id: "r1", name: "Check the build", schedule: "weekdays", prompt: "Check CI and report failures.", enabled: true, next_run_at: soon },
    ],
  });
  await openFixture("/");
  await expect(page.locator(".tm-room-status")).toHaveText(/^Waiting for Priya, looks again (tomorrow )?at \d\d:\d\d$/);
  await page.getByTestId("rail-promises").click();
  const row = page.getByTestId("promise-f1");
  await expect(row).toContainText("Waiting for Priya, about Friday practice");
  await expect(row).toContainText("Looks in WhatsApp");
  await expect(row).toContainText(/Stops .+ at \d\d:\d\d/);
  await expect(row.getByRole("button")).toHaveCount(1);
  await expect(page.getByTestId("promise-f2")).toContainText("Waiting for Sam");
  await expect(page.getByTestId("promise-f3")).toContainText("Waited for the landlord, about the boiler");
  await expect(page.getByTestId("promises-page")).toContainText("3 running.");
  await expect(page.locator("body")).not.toContainText("NOTHING_NEW");
  expect(await lowContrast(page)).toEqual([]);
  await shoot(page, "promises");
  await row.getByRole("button", { name: "Stop waiting for Priya" }).click();
  await expect(row).toHaveCount(0);
  await expect(page.getByText("Stopped waiting for Priya.")).toBeVisible();
  await expect(page.getByTestId("promise-r1")).toBeVisible();
});

test("the bot menu is whole and its items can be tapped", async ({ openFixture, page }) => {
  await mockBotApi(page);
  await openFixture("/bot/scout-bot");
  await page.getByRole("button", { name: "Options for Scout" }).click();
  for (const item of await page.getByRole("menuitem").all()) await item.click({ trial: true });
  await page.getByRole("menuitem").first().click();
  await expect(page.getByLabel("Bot name")).toBeVisible();
});

test("the composer grows with wide letters and after the window gets narrow", async ({ openFixture, page }) => {
  await mockBotApi(page);
  await openFixture("/");
  const box = page.getByTestId("composer-input");
  const hidden = () => box.evaluate((el) => el.scrollHeight - el.clientHeight);
  await box.fill("W".repeat(60));
  expect(await hidden()).toBeLessThanOrEqual(0);
  await box.fill("");
  await box.pressSequentially("hello");
  await page.setViewportSize({ width: 390, height: 844 });
  await box.pressSequentially(" and a few more words that wrap on a phone");
  expect(await hidden()).toBeLessThanOrEqual(0);
});

test("the cloud shows what the bot really thought, and claims nothing before that", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [makeSession({ id: "live-1", status: "running", final_reply: "", stream_text: "", steps: [] })] });
  await page.addInitScript(() => {
    const w = window as unknown as { __think: (thought: string) => void; EventSource: unknown };
    const all: ((e: { data: string }) => void)[] = [];
    w.__think = (thought) => all.forEach((f) => f({ data: JSON.stringify({ kind: "thought_delta", thought }) }));
    w.EventSource = class {
      addEventListener(type: string, f: (e: { data: string }) => void) {
        if (type === "thought_delta") all.push(f);
      }
      close() {}
    };
  });
  await openFixture("/");
  const line = page.getByTestId("thought-line");
  await expect(line).toHaveText(/^[A-Z][a-z ]+…$/);
  const think = (text: string) => page.evaluate((t) => (window as unknown as { __think: (thought: string) => void }).__think(t), text);
  await think("**Comparing the two** invoices first. The second one is mi");
  await expect(line).toHaveText("Comparing the two invoices first.");
  await think("ssing a date.\n");
  await expect(line).toHaveText("The second one is missing a date.");
});

test("a block that finishes while a reply streams stays the same element", async ({ openFixture, page }) => {
  await mockBotApi(page, { sessions: [makeSession({ id: "live-1", status: "running", final_reply: "", stream_text: "" })] });
  await page.addInitScript(() => {
    const w = window as unknown as { __say: (text: string) => void; EventSource: unknown };
    w.EventSource = class {
      l: Record<string, ((e: { data: string }) => void)[]> = {};
      constructor() {
        w.__say = (text) => this.l.text_delta?.forEach((f) => f({ data: JSON.stringify({ kind: "text_delta", text }) }));
      }
      addEventListener(type: string, f: (e: { data: string }) => void) {
        (this.l[type] ??= []).push(f);
      }
      close() {}
    };
  });
  await openFixture("/");
  const say = (text: string) => page.evaluate((t) => (window as unknown as { __say: (text: string) => void }).__say(t), text);
  const reply = page.getByTestId("live-stream-reply");
  await expect(page.getByTestId("live-work")).toBeVisible();
  await say("First words");
  await expect(reply).toContainText("First words");
  await reply.locator(".tm-md-p").first().evaluate((el) => el.setAttribute("data-kept", "yes"));
  await say(".\n\nSecond block.\n\nThird");
  await expect(reply).toContainText("Third");
  await expect(reply.locator("[data-kept]")).toHaveText("First words.");
});
