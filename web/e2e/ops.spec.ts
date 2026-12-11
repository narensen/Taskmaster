import { test, expect, finishedRun } from "./fixtures";

test("Settings ops panels save schedules, vault MCP secrets, run GC, and Home imports issue URLs", async ({ open, page }) => {
  test.setTimeout(60_000);
  await open("/settings");

  // 1. Add and persist a scheduled run (Operations tab)
  await page.getByTestId("settings-tab-operations").click();
  const schedules = page.getByTestId("ops-schedules");
  await expect(schedules).toBeVisible();
  await schedules.getByPlaceholder("Name (e.g. Nightly audit)").fill("Weekly sweep");
  await schedules.getByPlaceholder("Prompt for the scheduled run").fill("Check for flaky tests");
  await schedules.getByRole("button", { name: "Add schedule" }).click();
  await expect(schedules).toContainText("Weekly sweep");

  // 2. Operations panel shows monthly spend + runs retention GC
  const ops = page.getByTestId("ops-overview");
  await expect(ops).toContainText("Monthly spend");
  await ops.getByRole("button", { name: "Run retention GC" }).click();
  await expect(ops).toContainText("GC: removed");

  // 3. Add a user MCP server with a vaulted secret env value (Tools tab)
  await page.getByTestId("settings-tab-tools").click();
  const mcp = page.getByTestId("ops-mcp");
  await mcp.getByPlaceholder("Server name (e.g. postgres)").fill("sentry");
  await mcp.getByPlaceholder("Command (e.g. npx)").fill("npx");
  await mcp.getByPlaceholder("Secret env key (optional)").fill("SENTRY_TOKEN");
  await mcp.getByPlaceholder("Secret env value (vaulted)").fill("sntrys-super-secret-value-999");
  await mcp.getByRole("button", { name: "Add MCP server" }).click();
  await expect(mcp).toContainText("sentry");
  await expect(mcp).toContainText("vaulted env: SENTRY_TOKEN");
  await expect(mcp).not.toContainText("sntrys-super-secret-value-999");

  // 4. Reload persists MCP server & schedule without leaking secret
  await page.reload();
  await expect(page.getByTestId("ops-mcp")).toContainText("vaulted env: SENTRY_TOKEN");
  await expect(page.getByTestId("ops-mcp")).not.toContainText("sntrys-super-secret-value-999");
  await page.getByTestId("settings-tab-operations").click();
  await expect(page.getByTestId("ops-schedules")).toContainText("Weekly sweep");

  // 5. New run launcher opens issue import bar and parses a GitHub issue URL
  await open("/runs/new");
  await page.getByRole("button", { name: "Import issue" }).click();
  const bar = page.getByTestId("issue-import-bar");
  await expect(bar).toBeVisible();
  await bar.getByPlaceholder(/Paste GitHub or GitLab issue URL/).fill("https://github.com/acme/demo/issues/42");
  await bar.getByRole("button", { name: "Import", exact: true }).click();
  await expect(bar).toHaveCount(0);
  await expect(page.getByRole("textbox")).toContainText("Closes #42");

  // 6. Computer Routines drawer schedules and persists a future task
  await open("/computer");
  await page.getByTestId("computer-routines-btn").click();
  const routines = page.getByTestId("computer-routines-panel");
  await expect(routines).toBeVisible();
  await routines.getByPlaceholder("Title (optional)").fill("Afternoon follow-up");
  await routines.getByPlaceholder(/What should Computer wake up/).fill("Check build logs and summarize");
  await routines.getByTestId("computer-routine-submit").click();
  await expect(routines).toContainText("Afternoon follow-up");

  await page.reload();
  await page.getByTestId("computer-routines-btn").click();
  await expect(page.getByTestId("computer-routines-panel")).toContainText("Afternoon follow-up");

  // 7. Dedicated /routines page edits routines & dedicated Computer Settings persist across /computer and /settings
  await open("/routines");
  await expect(page.getByTestId("routines-page")).toBeVisible();
  await expect(page.getByTestId("computer-routines-panel")).toContainText("Afternoon follow-up");

  await open("/computer");
  await page.getByTestId("computer-settings-btn").click();
  const compSettings = page.getByTestId("computer-settings-panel");
  await expect(compSettings).toBeVisible();
  await compSettings.locator("select").nth(4).selectOption("host");
  await Promise.all([
    page.waitForResponse((r) => r.url().includes("/api/computer/settings") && r.request().method() === "POST"),
    compSettings.getByTestId("computer-settings-save").click(),
  ]);

  await open("/settings?tab=computer");
  await expect(page.getByTestId("computer-settings-panel").locator("select").nth(4)).toHaveValue("host");

  // 8. Top bar Usage and Notifications popovers open cleanly
  await page.getByRole("banner").getByRole("button", { name: "Provider usage" }).click();
  await expect(page.getByRole("dialog", { name: "Provider usage limits" })).toBeVisible();
  await page.getByRole("banner").getByRole("button", { name: "Notifications" }).click();
  await expect(page.getByRole("dialog", { name: "Notifications" })).toBeVisible();

  // 9. Personal User Memory tab saves, lists, and deletes personal memories cleanly
  await open("/settings?tab=memory");
  const memPanel = page.getByTestId("user-memory-panel");
  await expect(memPanel).toBeVisible();
  await page.getByTestId("user-memory-input").fill("Prefer terse dark-mode UI without clutter");
  await page.getByTestId("user-memory-save").click();
  await expect(memPanel).toContainText("Prefer terse dark-mode UI without clutter");
  await memPanel.locator("[title='Forget memory']").first().click();
  await expect(memPanel).not.toContainText("Prefer terse dark-mode UI without clutter");
});

test("Composer slash commands, Swarm board API, and queued note promotion work end-to-end", async ({ open, openFixture, daemon, page }) => {
  // 1. Composer `/` triggers T3 Code parity slash commands and inserts prompt templates
  await open("/runs/new");
  const box = page.getByRole("textbox");
  await box.click();
  await page.keyboard.type("/swarm");
  const swarmOpt = page.getByRole("option", { name: /\/swarm/ });
  await expect(swarmOpt).toBeVisible();
  await swarmOpt.click();
  await expect(box).toContainText("Use `swarm`");

  // 2. Swarm board + queued note promotion HTTP APIs and UI work against live daemon runs
  if (daemon.fixture) {
    const headers = { "content-type": "application/json", authorization: `Bearer ${daemon.fixture.token}` };
    const runId = "ops-swarm-e2e";
    await finishedRun(daemon.fixture, runId, "Check swarm board");

    const titleRes = await page.request.post(`${daemon.fixture.url}/api/runs/${runId}/swarm`, {
      headers,
      data: { action: "title", title: "QA Swarm Board" },
    });
    expect(titleRes.ok()).toBeTruthy();

    const postRes = await page.request.post(`${daemon.fixture.url}/api/runs/${runId}/swarm`, {
      headers,
      data: { action: "post", author: "master", message: "Worker slice ready" },
    });
    expect(postRes.ok()).toBeTruthy();

    const boardRes = await page.request.get(`${daemon.fixture.url}/api/runs/${runId}/swarm`, { headers });
    expect(boardRes.ok()).toBeTruthy();
    const board = (await boardRes.json()) as { title?: string; posts: { message: string }[] };
    expect(board.title).toBe("QA Swarm Board");
    expect(board.posts.some((p) => p.message === "Worker slice ready")).toBeTruthy();

    // Create an unapproved run paused at Plan phase so a queued note stays queued until promoted.
    const promoId = "ops-promote-e2e";
    await page.request.post(`${daemon.fixture.url}/api/runs`, {
      headers,
      data: {
        id: promoId,
        prompt: "Hold at plan for queue promotion check",
        yes: false,
        roles: { master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" },
      },
    });
    for (let i = 0; i < 100; i++) {
      const r = await page.request.get(`${daemon.fixture.url}/api/runs/${promoId}`, { headers });
      const data = (await r.json()) as { phase: string };
      if (data.phase === "plan" || data.phase === "done") break;
      await page.waitForTimeout(50);
    }

    const addNoteRes = await page.request.post(`${daemon.fixture.url}/api/runs/${promoId}/notes`, {
      headers,
      data: { to: "master", text: "Promote me immediately", queued: true },
    });
    expect(addNoteRes.ok()).toBeTruthy();
    const added = (await addNoteRes.json()) as { id: string; queued: boolean };
    expect(added.queued).toBeTruthy();

    await openFixture(`/runs/${promoId}`);
    const queuedCard = page.getByTestId("queued-note");
    await expect(queuedCard).toContainText("Promote me immediately");
    await expect(queuedCard).toContainText("queued for next turn");

    const [promoRes] = await Promise.all([
      page.waitForResponse((r) => r.url().includes(`/api/runs/${promoId}/notes/${added.id}/promote`) && r.request().method() === "POST"),
      queuedCard.getByRole("button", { name: "Send now" }).click(),
    ]);
    expect(promoRes.ok()).toBeTruthy();
    await expect(page.getByTestId("draft")).toContainText("Promote me immediately");
  }
});

test("Bot Store renders Chad Taskmaster PA, cute 3D bot logos load, and custom bots switch & persist across /bots and /computer", async ({ open, page }) => {
  await open("/bots");
  const botsPage = page.getByTestId("bots-page");
  await expect(botsPage).toBeVisible();

  // 1. Only Taskmaster is built-in (no pre-seeded specialist cards), and interactive 3D canvas renders real pixels
  const hero = page.getByTestId("chad-pa-hero");
  await expect(hero).toContainText("Taskmaster");
  await expect(hero.locator(".bot-avatar")).toHaveAttribute("data-model-3d", "chad");
  await expect(page.locator(".bot-card")).toHaveCount(0);

  await page.waitForTimeout(350);
  const canvasStats = await page.evaluate(() => {
    const canvases = [...document.querySelectorAll<HTMLCanvasElement>(".bot-avatar canvas")];
    return canvases.map((c) => {
      const ctx = c.getContext("2d");
      const px = ctx?.getImageData(Math.floor(c.width / 2), Math.floor(c.height / 2), 1, 1).data;
      return {
        model: c.closest(".bot-avatar")?.getAttribute("data-model-3d"),
        w: c.width,
        hasPixels: Boolean(px && (px[0]! > 0 || px[1]! > 0 || px[2]! > 0 || px[3]! > 0)),
      };
    });
  });
  expect(canvasStats.length).toBeGreaterThanOrEqual(1);
  for (const s of canvasStats) {
    expect(s.w).toBeGreaterThan(0);
    expect(s.hasPixels, `canvas for ${s.model} had no painted pixels`).toBeTruthy();
  }

  // Sweep pointer across Chad PA 3D canvas to verify cursor reactivity throws no errors
  const heroBox = await hero.locator(".bot-avatar").boundingBox();
  if (heroBox) {
    await page.mouse.move(heroBox.x + heroBox.width * 0.2, heroBox.y + heroBox.height * 0.25);
    await page.mouse.move(heroBox.x + heroBox.width * 0.85, heroBox.y + heroBox.height * 0.75);
  }

  // 2. Create a custom 3D bot with customized shape + color + finish, chat with it, switch back to Taskmaster, then clean up
  await page.getByTestId("create-bot-btn").click();
  await expect(page.getByTestId("bot-editor-modal")).toBeVisible();
  await page.getByRole("radio", { name: /Hexagon/i }).click();
  await page.getByTestId("bot-name-input").fill("E2E Ops Bot");
  await page.locator(".bot-creator-advanced > summary").click();
  await page.getByTestId("bot-color-primary").fill("#ff3366");
  await page.getByLabel("Material finish").selectOption("metallic");
  await page.getByTestId("bot-instructions-input").fill("Reply concisely.");
  await page.getByTestId("bot-save-btn").click();

  const customCard = page.locator(".bot-card", { hasText: "E2E Ops Bot" });
  await expect(customCard).toBeVisible();
  await expect(customCard.locator(".bot-avatar")).toHaveAttribute("data-model-3d", "milo");
  await customCard.getByRole("button", { name: "Chat" }).click();

  await expect(page).toHaveURL(/\/bots\?bot=/);
  await expect(page.getByTestId("bot-roster-rail")).toBeVisible();
  await expect(page.getByTestId("computer-bot-switcher")).toHaveCount(0);
  await expect(page.getByTestId("active-bot-name")).toContainText("E2E Ops Bot");
  await expect(page.locator(".comp-hero-identity .bot-avatar")).toHaveAttribute("data-model-3d", "milo");
  await expect(page.locator(".comp-hero-title")).toHaveText("E2E Ops Bot");

  // Switch back to Chad Taskmaster PA via the Left Bot Roster rail
  await page.getByTestId("bot-roster-taskmaster-pa").click();
  await expect(page.getByTestId("active-bot-name")).toContainText("Taskmaster");
  await expect(page.locator(".comp-hero-title")).toContainText("Taskmaster");

  // Delete the temporary custom bot so ~/.taskmaster/bots.json stays clean
  await open("/bots");
  const cardAgain = page.locator(".bot-card", { hasText: "E2E Ops Bot" });
  await expect(cardAgain).toBeVisible();
  await cardAgain.getByRole("button", { name: "Delete E2E Ops Bot" }).click();
  await expect(page.locator(".bot-card", { hasText: "E2E Ops Bot" })).toHaveCount(0);
});

test("each bot keeps one isolated continuous chat and non-computer MCP bots never auto-enable computer access", async ({ open, page }) => {
  let toggleCalls = 0;
  let lastStartedBody: Record<string, unknown> | null = null;
  const paSession = {
    id: "comp-pa-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    bot_avatar: "/icon.png",
    task: "Summarize my day",
    harness: "grok-build",
    model: null,
    status: "done",
    created_at: 1733300000,
    parent_session_id: null,
    agents: [{ id: "main", name: "Main Agent", role: "coordinator", task: "Summarize my day", harness: "grok-build", model: null, status: "reported", activity: [], report: "All caught up." }],
    steps: [],
    handoff: null,
    latest_screen: null,
    final_reply: "All caught up.",
    error: null,
  };
  const mcpBotSession = {
    id: "comp-mcp-1",
    bot_id: "mcp-writer",
    bot_name: "Writer Bot",
    bot_avatar: "/icon.png",
    task: "Draft weekly notes",
    harness: "grok-build",
    model: null,
    status: "done",
    created_at: 1733300100,
    parent_session_id: null,
    agents: [{ id: "main", name: "Main Agent", role: "coordinator", task: "Draft weekly notes", harness: "grok-build", model: null, status: "reported", activity: [], report: "Notes drafted via docs MCP." }],
    steps: [{ seq: 1, ts: 1733300101, agent: "main", tool: "doc_create_docx", summary: "doc_create_docx \"weekly.docx\"", ok: true }],
    handoff: null,
    latest_screen: null,
    final_reply: "Notes drafted via docs MCP.",
    error: null,
  };
  const allSessions = [paSession, mcpBotSession];

  await page.route("**/api/bots**", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        bots: [
          {
            id: "taskmaster-pa",
            name: "Taskmaster",
            tagline: "Everyone's Personal Assistant",
            description: "Main PA",
            avatar: "/icon.png",
            model_3d: "chad",
            colors: { primary: "#E5E7EB", secondary: "#C4B5A0", accent: "#F59E0B", eyes: "#FFFFFF", bg: "#0A0A0D", finish: "marble" },
            greeting: "Ready.",
            instructions: "",
            harness: "",
            model: "",
            desktop_mode: "virtual",
            capabilities: ["computer", "browser", "meet", "docs", "memory"],
            starters: [],
            builtin: true,
            pinned: true,
            updated_at: "2026-12-05T00:00:00Z",
          },
          {
            id: "mcp-writer",
            name: "Writer Bot",
            tagline: "Docs & Memory only",
            description: "MCP writer without desktop computer access",
            avatar: "/icon.png",
            model_3d: "milo",
            colors: { primary: "#F48FB1", secondary: "#FCE4EC", accent: "#FDE047", eyes: "#FFF59D", bg: "#121118", finish: "clay" },
            greeting: "Ready to write docs.",
            instructions: "",
            harness: "",
            model: "",
            desktop_mode: "virtual",
            capabilities: ["docs", "memory", "web"],
            starters: [],
            builtin: false,
            pinned: true,
            updated_at: "2026-12-05T00:00:00Z",
          },
        ],
        avatars: [],
        color_presets: [],
        capabilities: [],
      }),
    });
  });
  await page.route("**/api/computer/status", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        enabled: false,
        mode: "host",
        os: "linux",
        wayland: false,
        wayland_remote_connected: false,
        virtual_desktop: { supported: true, xvfb_installed: true, running: false, display: null, resolution: "1920x1080" },
        screen_tool: null,
        input_tool: null,
        ocr_tool: null,
        cdp_ready: false,
        notes: [],
      }),
    });
  });
  await page.route("**/api/computer/toggle", async (route) => {
    toggleCalls += 1;
    await route.continue();
  });
  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === "/api/computer/sessions" && req.method() === "GET") {
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: allSessions }) });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "POST") {
      lastStartedBody = JSON.parse(req.postData() || "{}");
      const created = {
        ...mcpBotSession,
        id: "comp-mcp-2",
        task: String(lastStartedBody?.task ?? ""),
        parent_session_id: lastStartedBody?.parent_session_id ?? null,
        status: "done",
        final_reply: "Follow-up complete without computer popup.",
      };
      allSessions.push(created);
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(created) });
      return;
    }
    const id = url.pathname.split("/").pop();
    const hit = allSessions.find((s) => s.id === id);
    if (hit) {
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(hit) });
      return;
    }
    await route.fallback();
  });

  await open("/bots?bot=taskmaster-pa");
  // Chad PA shows only its own isolated conversation initially inside Bots workspace (zero Computer clutter).
  await expect(page.locator(".comp-messages")).toContainText("All caught up.");
  await expect(page.locator(".comp-messages")).not.toContainText("Notes drafted via docs MCP.");
  await expect(page.getByTestId("computer-chats-btn")).toHaveCount(0);
  await expect(page.getByTestId("computer-bot-switcher")).toHaveCount(0);
  await expect(page.getByTestId("virtual-chrome-signin-btn")).toHaveCount(0);

  // Switch to MCP-only Writer Bot via Left Bot Roster Rail. Each bot keeps its isolated conversation.
  await expect(page.getByTestId("bot-roster-rail")).toBeVisible();
  await page.getByTestId("bot-roster-mcp-writer").click();

  // Writer Bot loads ONLY its own isolated conversation and keeps full unified desktop & MCP tools without extra mode badges
  await expect(page.locator(".comp-messages")).toContainText("Notes drafted via docs MCP.");
  await expect(page.locator(".comp-messages")).not.toContainText("All caught up.");
  await expect(page.getByTestId("computer-mcp-only-badge")).toHaveCount(0);
  await expect(page.getByTestId("computer-screen-btn")).toBeVisible();

  // Sending a prompt to Writer Bot chains onto Writer Bot's own previous turn and NEVER auto-enables computer access
  await page.getByLabel("Bot message").fill("Add Q4 summary section");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.locator(".comp-messages")).toContainText("Follow-up complete without computer popup.");
  expect(toggleCalls).toBe(0);
  expect(lastStartedBody?.bot_id).toBe("mcp-writer");
  expect(lastStartedBody?.parent_session_id).toBe("comp-mcp-1");
});

test("supports Dots orb 3D model, Muse Canvas, Memory drawer, smart composer popups, triggers, and /orb route", async ({ open, page }) => {
  let createdBotPayload: Record<string, unknown> | null = null;
  let createdRoutinePayload: Record<string, unknown> | null = null;

  await page.route("**/api/skills", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        skills: [
          {
            name: "deck-designer",
            description: "Build clean slides",
            enabled: true,
            source: "local",
            repo: "",
          },
        ],
      }),
    });
  });

  await page.route("**/api/memories**", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        memories: [
          {
            id: "mem-1",
            category: "preference",
            content: "Prefer dark mode screenshots",
            pinned: true,
            importance: 5,
            source: "user",
            created_at: "2026-12-05T00:00:00Z",
            updated_at: "2026-12-05T00:00:00Z",
          },
        ],
      }),
    });
  });

  await page.route("**/api/bots", async (route) => {
    const req = route.request();
    if (req.method() === "POST") {
      createdBotPayload = JSON.parse(req.postData() || "{}");
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          ok: true,
          bot: {
            id: "orb-bot",
            name: createdBotPayload?.name ?? "Orb Assistant",
            tagline: createdBotPayload?.tagline ?? "Voice Orb",
            description: "",
            avatar: "/bots/spark-bot.png",
            model_3d: createdBotPayload?.model_3d ?? "orb",
            colors: createdBotPayload?.colors ?? {
              primary: "#38BDF8",
              secondary: "#818CF8",
              accent: "#22D3EE",
              eyes: "#F0F9FF",
              bg: "#090D16",
              finish: "glossy",
            },
            category: "custom",
            builtin: false,
            pinned: true,
            harness: "",
            model: "",
            desktop_mode: "",
            greeting: "Listening.",
            instructions: "",
            capabilities: ["web", "memory"],
            skills: ["deck-designer"],
            custom_mcps: [],
            voice: "nova",
            auto_speak: true,
            starters: [],
            created_at: "2026-12-05T00:00:00Z",
            updated_at: "2026-12-05T00:00:00Z",
          },
        }),
      });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        default_bot_id: "taskmaster-pa",
        bots: [
          {
            id: "taskmaster-pa",
            name: "Taskmaster",
            tagline: "Personal Assistant · Chad",
            description: "",
            avatar: "/icon.png",
            model_3d: "chad",
            colors: {
              primary: "#E5E7EB",
              secondary: "#C4B5A0",
              accent: "#F59E0B",
              eyes: "#FFFFFF",
              bg: "#0A0A0D",
              finish: "marble",
            },
            category: "chad-pa",
            builtin: true,
            pinned: true,
            harness: "",
            model: "",
            desktop_mode: "",
            greeting: "How can I help today?",
            instructions: "",
            capabilities: ["computer", "web", "memory", "docs", "mcp"],
            skills: [],
            custom_mcps: [],
            voice: "",
            auto_speak: false,
            starters: [],
            created_at: "2026-12-05T00:00:00Z",
            updated_at: "2026-12-05T00:00:00Z",
          },
        ],
        avatars: [
          { id: "chad-pa", model_3d: "chad", label: "Taskmaster Bust", path: "/icon.png", style: "3D hero bust" },
          { id: "dots-orb", model_3d: "orb", label: "Dots Orb", path: "/bots/spark-bot.png", style: "Voice orb" },
        ],
        color_presets: [],
        capabilities: [
          { id: "web", label: "Web", desc: "Web search" },
          { id: "memory", label: "Memory", desc: "Personal memory" },
        ],
      }),
    });
  });

  await page.route("**/api/computer/routines**", async (route) => {
    const req = route.request();
    if (req.method() === "POST") {
      createdRoutinePayload = JSON.parse(req.postData() || "{}");
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          routine: {
            id: "rt-wh1",
            name: createdRoutinePayload?.name || "GitHub Event",
            kind: createdRoutinePayload?.kind || "webhook",
            schedule: "webhook",
            prompt: createdRoutinePayload?.prompt || "Handle event",
            mode: "virtual",
            webhook_token: "wh-testtoken123",
            created_by: "user",
            enabled: true,
            notify: true,
            run_count: 0,
          },
        }),
      });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ now_local: "2026-12-05 14:00", routines: [] }),
    });
  });

  await page.route("**/api/computer/sessions**", async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === "/api/computer/sessions") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              id: "comp-canvas-1",
              bot_id: "taskmaster-pa",
              bot_name: "Taskmaster",
              bot_avatar: "/icon.png",
              task: "Show KPI card",
              harness: "claude",
              model: null,
              status: "done",
              created_at: 1_760_000_000,
              parent_session_id: null,
              agent_count: 1,
              step_count: 1,
            },
          ],
        }),
      });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        id: "comp-canvas-1",
        bot_id: "taskmaster-pa",
        bot_name: "Taskmaster",
        bot_avatar: "/icon.png",
        task: "Show KPI card",
        harness: "claude",
        model: null,
        status: "done",
        created_at: 1_760_000_000,
        parent_session_id: null,
        agents: [{ id: "main", name: "Taskmaster", role: "PA", task: "", harness: "claude", model: null, status: "done", activity: [], report: "" }],
        steps: [],
        handoff: null,
        latest_screen: null,
        final_reply: "| Metric | Value |\n| --- | --- |\n| Latency | 12ms |",
        error: null,
        ui_previews: [
          {
            id: "ui-1",
            title: "KPI Card",
            html: "<div>Hello Muse Canvas</div>",
            height: 280,
            created_at: 1_760_000_005,
          },
        ],
      }),
    });
  });

  await open("/computer");

  // GFM table & Muse Canvas drawer
  await expect(page.locator(".comp-md-table")).toContainText("Latency");
  await page.getByTestId("computer-canvas-btn").click();
  await expect(page.getByTestId("muse-canvas-panel")).toBeVisible();

  // Memory drawer
  await page.getByTestId("computer-memory-btn").click();
  await expect(page.getByTestId("user-memory-panel")).toContainText("Prefer dark mode screenshots");

  // Routines Webhook tab
  await page.getByTestId("computer-routines-btn").click();
  await page.getByTestId("routine-tab-webhook").click();
  await page.locator(".comp-routine-prompt").fill("Process inbound alert");
  await Promise.all([
    page.waitForResponse((r) => r.url().includes("/api/computer/routines") && r.request().method() === "POST"),
    page.getByTestId("computer-routine-submit").click(),
  ]);
  expect(createdRoutinePayload?.kind).toBe("webhook");

  // Composer autocomplete popups (`/` slash & `$` skills) + Voice buttons present
  await expect(page.getByTestId("comp-voice-mic-btn")).toBeVisible();
  await expect(page.getByTestId("comp-voice-mode-btn")).toBeVisible();
  const composer = page.getByLabel("Computer message");
  await composer.fill("/ca");
  await expect(page.getByTestId("comp-ac-menu")).toContainText("/canvas");
  await composer.fill("$dec");
  await expect(page.getByTestId("comp-ac-menu")).toContainText("$deck-designer");

  // Dots Orb model + voice settings in /bots editor
  await open("/bots");
  await page.getByTestId("create-bot-btn").click();
  await page.getByRole("radio", { name: /Dots/i }).click();
  await page.getByTestId("bot-name-input").fill("Orb Assistant");
  await page.locator(".bot-creator-advanced > summary").click();
  await page.getByLabel("Voice preset").selectOption("nova");
  await Promise.all([
    page.waitForResponse((r) => r.url().endsWith("/api/bots") && r.request().method() === "POST"),
    page.getByTestId("bot-save-btn").click(),
  ]);
  expect(createdBotPayload?.model_3d).toBe("orb");
  expect(createdBotPayload?.voice).toBe("nova");

  // Frameless /orb route renders companion stage
  await open("/orb");
  await expect(page.getByTestId("orb-companion")).toBeVisible();
});

test("stress-tests live SSE streaming, asking mid-run, slide revision, secret masking, Shiki/SVG markdown, all 9 3D rigs, and mobile layout", async ({ open, page }) => {
  const pageErrors: string[] = [];
  const consoleErrors: string[] = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });

  const allModels = ["chad", "milo", "pip", "bolt", "nova", "hex", "rex", "lumi", "orb"] as const;
  let queuedSubmittedTask: string | null = null;
  let secretSubmittedNote: string | null = null;
  let askedQuestion = "";
  let streamCompleted = false;

  await page.route("**/api/bots", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        default_bot_id: "taskmaster-pa",
        bots: allModels.map((m, idx) => ({
          id: m === "chad" ? "taskmaster-pa" : `bot-${m}`,
          name: m === "chad" ? "Taskmaster" : `Bot ${m}`,
          tagline: `${m} model`,
          description: "",
          avatar: "/icon.png",
          model_3d: m,
          colors: {
            primary: "#38BDF8",
            secondary: "#818CF8",
            accent: "#22D3EE",
            eyes: "#F0F9FF",
            bg: "#090D16",
            finish: idx % 2 === 0 ? "glossy" : "metallic",
          },
          category: m === "chad" ? "chad-pa" : "custom",
          builtin: m === "chad",
          pinned: true,
          harness: "",
          model: "",
          desktop_mode: "",
          greeting: "Ready",
          instructions: "",
          capabilities: ["web", "docs", "memory"],
          skills: [],
          custom_mcps: [],
          voice: "",
          auto_speak: false,
          starters: [],
          created_at: "2026-12-05T00:00:00Z",
          updated_at: "2026-12-05T00:00:00Z",
        })),
        avatars: [],
        color_presets: [],
        capabilities: [],
      }),
    });
  });

  const tinyPng = Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
    "base64"
  );
  await page.route("**/api/computer/docs/**", async (route) => {
    await route.fulfill({ status: 200, contentType: "image/png", body: tinyPng });
  });

  // Intercept /api/computer/sessions (register AFTER any narrower routes or dispatch inside one handler cleanly!)
  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === "/api/computer/sessions/comp-live-1/stream") {
      const frames = [
        {
          event: "thought_delta",
          data: { session_id: "comp-live-1", kind: "thought_delta", thought: "Analyzing deck layout..." },
        },
        {
          event: "text_delta",
          data: {
            session_id: "comp-live-1",
            kind: "text_delta",
            text: "```ts\nconst answer: number = 42;\n```\n\n```svg\n<svg width=\"40\" height=\"40\"><circle cx=\"20\" cy=\"20\" r=\"16\" fill=\"cyan\"/></svg>\n```\n",
          },
        },
        {
          event: "ui_preview",
          data: {
            session_id: "comp-live-1",
            kind: "ui_preview",
            preview: {
              id: "pv-sse",
              title: "Live Stream Chart",
              html: "<div>SSE Chart</div>",
              height: 240,
              created_at: 1_760_000_100,
            },
          },
        },
      ];
      const body = frames.map((f) => `event: ${f.event}\ndata: ${JSON.stringify(f.data)}\n\n`).join("");
      await route.fulfill({
        status: 200,
        headers: {
          "Content-Type": "text/event-stream",
          "Cache-Control": "no-cache",
        },
        body,
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "GET") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              id: "comp-live-1",
              bot_id: "taskmaster-pa",
              bot_name: "Taskmaster",
              bot_avatar: "/icon.png",
              task: "Build live report",
              harness: "claude",
              model: null,
              status: streamCompleted ? "needs_human" : "running",
              created_at: 1_760_000_000,
              parent_session_id: null,
              agent_count: 1,
              step_count: 1,
            },
          ],
        }),
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-live-1/ask" && req.method() === "POST") {
      const parsed = JSON.parse(req.postData() || "{}");
      askedQuestion = String(parsed.question ?? "");
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          aside: {
            ts: 1_760_000_050,
            question: askedQuestion,
            answer: "Still working (50s, 3 actions). Latest checkpoint: Drafted the deck.",
            source: "digest",
          },
          session: null,
        }),
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-live-1/resume" && req.method() === "POST") {
      const parsed = JSON.parse(req.postData() || "{}");
      secretSubmittedNote = String(parsed.note ?? "");
      streamCompleted = true;
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          id: "comp-live-1",
          bot_id: "taskmaster-pa",
          bot_name: "Taskmaster",
          bot_avatar: "/icon.png",
          task: "Build live report",
          harness: "claude",
          model: null,
          status: "done",
          created_at: 1_760_000_000,
          parent_session_id: null,
          agents: [{ id: "main", name: "Taskmaster", role: "PA", task: "", harness: "claude", model: null, status: "done", activity: [], report: "" }],
          steps: [],
          handoff: null,
          latest_screen: null,
          final_reply: "All set.",
          error: null,
          artifacts: [
            {
              id: "art-deck-1",
              filename: "q4-plan.pptx",
              kind: "pptx",
              title: "Q4 Plan",
              path: "/tmp/q4-plan.pptx",
              size_bytes: 2048,
              page_count: 3,
              source: "generated",
              created_at: 1_760_000_110,
              preview_urls: [
                "/api/computer/docs/art-deck-1/pages/1",
                "/api/computer/docs/art-deck-1/pages/2",
                "/api/computer/docs/art-deck-1/pages/3",
              ],
              download_url: "/api/computer/docs/art-deck-1/download",
            },
          ],
        }),
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "POST") {
      const body = JSON.parse(req.postData() || "{}");
      queuedSubmittedTask = String(body.task ?? "");
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          id: "comp-live-2",
          bot_id: "taskmaster-pa",
          bot_name: "Taskmaster",
          bot_avatar: "/icon.png",
          task: queuedSubmittedTask,
          harness: "claude",
          model: null,
          status: "done",
          created_at: 1_760_000_200,
          parent_session_id: "comp-live-1",
          agents: [{ id: "main", name: "Taskmaster", role: "PA", task: "", harness: "claude", model: null, status: "done", activity: [], report: "" }],
          steps: [],
          handoff: null,
          latest_screen: null,
          final_reply: "Queued follow-up processed.",
          error: null,
        }),
      });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        id: "comp-live-1",
        bot_id: "taskmaster-pa",
        bot_name: "Taskmaster",
        bot_avatar: "/icon.png",
        task: "Build live report",
        harness: "claude",
        model: null,
        status: streamCompleted ? "needs_human" : "running",
        created_at: 1_760_000_000,
        parent_session_id: null,
        agents: [{ id: "main", name: "Taskmaster", role: "PA", task: "", harness: "claude", model: null, status: "working", activity: ["Drafting deck"], report: "" }],
        steps: [],
        handoff: {
          id: "ho-sec-1",
          agent_name: "Taskmaster",
          category: "secret",
          reason: "Need Stripe API key",
          instructions: "Provide STRIPE_KEY securely.",
        },
        latest_screen: null,
        final_reply: "",
        error: null,
        artifacts: [
          {
            id: "art-deck-1",
            filename: "q4-plan.pptx",
            kind: "pptx",
            title: "Q4 Plan",
            path: "/tmp/q4-plan.pptx",
            size_bytes: 2048,
            page_count: 3,
            source: "generated",
            created_at: 1_760_000_110,
            preview_urls: [
              "/api/computer/docs/art-deck-1/pages/1",
              "/api/computer/docs/art-deck-1/pages/2",
              "/api/computer/docs/art-deck-1/pages/3",
            ],
            download_url: "/api/computer/docs/art-deck-1/download",
          },
        ],
      }),
    });
  });

  // 1. All 9 3D bot models render real pixels on /bots without WebGL errors
  await open("/bots");
  await page.waitForTimeout(450);
  const renderedModels = await page.evaluate(() => {
    const cards = [...document.querySelectorAll<HTMLElement>(".bot-avatar[data-model-3d]")];
    return cards.map((el) => {
      const c = el.querySelector("canvas");
      const ctx = c?.getContext("2d");
      const px = c && ctx ? ctx.getImageData(Math.floor(c.width / 2), Math.floor(c.height / 2), 1, 1).data : null;
      return {
        model: el.getAttribute("data-model-3d"),
        hasPixels: Boolean(px && (px[0]! > 0 || px[1]! > 0 || px[2]! > 0 || px[3]! > 0)),
      };
    });
  });
  for (const m of allModels) {
    const hit = renderedModels.find((r) => r.model === m);
    expect(hit, `model ${m} missing from /bots`).toBeTruthy();
    expect(hit?.hasPixels, `model ${m} canvas was empty`).toBeTruthy();
  }

  // 2. Live SSE streaming + auto-Canvas + SVG/Shiki preview + Queue + Slide revision + Secret password input
  await open("/computer");
  await expect(page.getByTestId("comp-live-stream")).toContainText("const answer: number = 42;", { timeout: 6000 });
  await expect(page.locator(".comp-md-svg-frame")).toHaveCount(1);
  await expect(page.getByTestId("muse-canvas-panel")).toContainText("Live Stream Chart");
  // A running job is one card: plain status line, latest checkpoint, Steer and Stop.
  await expect(page.getByTestId("bot-job-card")).toBeVisible();
  await expect(page.getByTestId("bot-job-status")).toContainText("Working for");
  await expect(page.getByTestId("bot-job-steer")).toBeVisible();
  await expect(page.getByTestId("bot-job-stop")).toBeVisible();

  // Asking mid-run is answered in the chat without interrupting the worker.
  const composer = page.getByLabel("Computer message");
  await composer.fill("progress?");
  await page.getByTestId("comp-ask-btn").click();
  await expect.poll(() => askedQuestion).toBe("progress?");
  await expect(page.getByTestId("bot-job-asides")).toContainText("Latest checkpoint: Drafted the deck.");
  expect(queuedSubmittedTask, "asking never starts another turn").toBeNull();

  // Click-a-slide 'Revise Slide 1' pre-fills composer
  await page.getByTestId("doc-revise-page-btn").click();
  await expect(composer).toHaveValue("Revise Slide 1 in q4-plan.pptx: ");

  // Secret handoff input uses type='password' and submits cleanly
  const secretInput = page.locator('.comp-handoff-card input[type="password"]');
  await expect(secretInput).toBeVisible();
  await secretInput.fill("sk_test_super_secret");
  await page.getByRole("button", { name: "Save Secret" }).click();
  await expect.poll(() => secretSubmittedNote).toBe("sk_test_super_secret");

  // 3. Mobile 390x844 responsive check with drawer open
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("tab", { name: "Memory" }).click();
  await expect(page.getByTestId("user-memory-panel")).toBeVisible();
  await page.getByRole("button", { name: "Close drawer" }).click();
  await expect(page.getByTestId("computer-memory-btn")).toBeVisible();
  await page.getByTestId("computer-memory-btn").click();
  await expect(page.getByTestId("user-memory-panel")).toBeVisible();

  expect(pageErrors, `Uncaught page errors: ${pageErrors.join("; ")}`).toEqual([]);
  expect(consoleErrors, `Console errors: ${consoleErrors.join("; ")}`).toEqual([]);
});

test("hides Virtual Chrome Sign-In button in My Screen (host) mode and shows it in Virtual mode", async ({ open, page }) => {
  let currentMode: "host" | "virtual" = "host";
  await page.route("**/api/computer/status", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        enabled: true,
        bot_desktop: true,
        mode: currentMode,
        os: "linux",
        wayland: false,
        wayland_remote_connected: false,
        virtual_desktop: {
          supported: true,
          xvfb_installed: true,
          running: currentMode === "virtual",
          display: currentMode === "virtual" ? ":99" : null,
          resolution: "1920x1080",
        },
        screen_tool: currentMode === "virtual" ? "scrot" : "xdg-desktop-portal",
        input_tool: currentMode === "virtual" ? "xdotool" : "wayland-portal",
        ocr_tool: "tesseract",
        cdp_ready: currentMode === "virtual",
        notes: [],
      }),
    });
  });
  await page.route("**/api/computer/mode", async (route) => {
    const body = JSON.parse(route.request().postData() || "{}") as { mode?: string };
    currentMode = body.mode === "virtual" ? "virtual" : "host";
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        enabled: true,
        bot_desktop: true,
        mode: currentMode,
        os: "linux",
        wayland: false,
        wayland_remote_connected: false,
        virtual_desktop: {
          supported: true,
          xvfb_installed: true,
          running: currentMode === "virtual",
          display: currentMode === "virtual" ? ":99" : null,
          resolution: "1920x1080",
        },
        screen_tool: currentMode === "virtual" ? "scrot" : "xdg-desktop-portal",
        input_tool: currentMode === "virtual" ? "xdotool" : "wayland-portal",
        ocr_tool: "tesseract",
        cdp_ready: currentMode === "virtual",
        notes: [],
      }),
    });
  });

  await open("/computer");
  await expect(page.getByRole("button", { name: "My Screen" })).toHaveClass(/is-on/);
  await expect(page.getByTestId("virtual-chrome-signin-btn")).toHaveCount(0);

  await page.getByRole("button", { name: /^Virtual$/ }).click();
  await expect(page.getByTestId("virtual-chrome-signin-btn")).toBeVisible();
});

test("Provider usage dialog displays remaining limits, credit balances, and on-demand refresh", async ({ open, page }) => {
  const futureReset = new Date(Date.now() + 2 * 3600_000).toISOString();
  const nowIso = new Date().toISOString();
  const baseActivity = {
    input: 12000,
    output: 3400,
    cache_read: 0,
    cache_write: 0,
    tokens: 15400,
    cost_usd: 0.42,
    turns: 4,
    coding_runs: 1,
    computer_sessions: 1,
    providers: [
      { provider: "claude", input: 8000, output: 2000, cache_read: 0, cache_write: 0, tokens: 10000, cost_usd: 0.3, turns: 2, top_model: "claude-sonnet-4-6" },
      { provider: "openrouter", input: 4000, output: 1400, cache_read: 0, cache_write: 0, tokens: 5400, cost_usd: 0.12, turns: 2, top_model: "deepseek-r1" },
    ],
  };

  await page.route("**/api/providers/usage", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        oauth_polling: false,
        warning_threshold_pct: 80,
        usage: [
          {
            provider: "claude",
            window_5h: { pct: 85, remaining_pct: 15, resets_at: futureReset },
            window_7d: { pct: 40, remaining_pct: 60 },
            plan: "max",
            source: "claude-oauth",
            updated_at: nowIso,
            warning: true,
          },
          {
            provider: "openrouter",
            window_7d: { pct: 45, remaining_pct: 55 },
            remaining_usd: 5.5,
            limit_usd: 10.0,
            remaining_label: "$5.50 left of $10.00 key limit",
            plan: "Credits",
            source: "openrouter-api",
            updated_at: nowIso,
            warning: false,
          },
          {
            provider: "codex",
            plan: "plus",
            note: "Signed in · live turns tracked locally",
            source: "cli",
            updated_at: nowIso,
            warning: false,
          },
        ],
        activity: {
          ...baseActivity,
          windows: { "7d": baseActivity, all: baseActivity },
        },
      }),
    });
  });

  await page.route("**/api/providers/usage/refresh", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        oauth_polling: false,
        warning_threshold_pct: 80,
        usage: [
          {
            provider: "claude",
            window_5h: { pct: 85, remaining_pct: 15, resets_at: futureReset },
            window_7d: { pct: 40, remaining_pct: 60 },
            plan: "max",
            source: "claude-oauth",
            updated_at: nowIso,
            warning: true,
          },
          {
            provider: "openrouter",
            window_7d: { pct: 45, remaining_pct: 55 },
            remaining_usd: 5.5,
            limit_usd: 10.0,
            remaining_label: "$5.50 left of $10.00 key limit",
            plan: "Credits",
            source: "openrouter-api",
            updated_at: nowIso,
            warning: false,
          },
          {
            provider: "codex",
            window_5h: { pct: 25, remaining_pct: 75, resets_at: futureReset },
            remaining_usd: 12.5,
            remaining_label: "$12.50 credits left",
            plan: "plus",
            source: "codex-oauth",
            updated_at: nowIso,
            warning: false,
          },
        ],
        activity: {
          ...baseActivity,
          windows: { "7d": baseActivity, all: baseActivity },
        },
      }),
    });
  });

  await open("/runs/new");
  await page.getByRole("banner").getByRole("button", { name: "Provider usage" }).click();
  const dialog = page.getByRole("dialog", { name: "Provider usage limits" });
  await expect(dialog).toBeVisible();

  await expect(dialog.getByTestId("usage-kpi-remaining")).toHaveText("15% left");
  await expect(dialog).toContainText("15% left");
  await expect(dialog).toContainText("(85% used");
  await expect(dialog).toContainText("60% left");
  await expect(dialog).toContainText("$5.50 left of $10.00 key limit");
  await expect(dialog).toContainText("Remaining quota not polled yet");

  await dialog.getByRole("button", { name: "Check limit" }).click();
  await expect(dialog).toContainText("75% left");
  await expect(dialog).toContainText("$12.50 credits left");
});



