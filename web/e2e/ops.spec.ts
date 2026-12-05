import { test, expect, finishedRun } from "./fixtures";

test("Settings ops panels save schedules, vault MCP secrets, run GC, and Home imports issue URLs", async ({ open, page }) => {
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

  // 1. Only Chad Taskmaster PA is built-in (no pre-seeded specialist cards), and interactive 3D canvas renders real pixels
  const hero = page.getByTestId("chad-pa-hero");
  await expect(hero).toContainText("Taskmaster");
  await expect(hero).toContainText("Main Personal Assistant");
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

  // 2. Create a custom 3D bot with customized model + colors + finish, chat with it on /computer, switch back to Chad PA, then clean up
  await page.getByTestId("create-bot-btn").click();
  await expect(page.getByTestId("bot-editor-modal")).toBeVisible();
  await page.getByRole("radio", { name: /Milo/i }).click();
  await page.getByTestId("bot-color-primary").fill("#ff3366");
  await page.getByLabel("Material finish").selectOption("metallic");
  await page.getByTestId("bot-name-input").fill("E2E Ops Bot");
  await page.getByTestId("bot-tagline-input").fill("Test automation mascot");
  await page.getByTestId("bot-instructions-input").fill("Reply concisely.");
  await page.getByTestId("bot-save-btn").click();

  const customCard = page.locator(".bot-card", { hasText: "E2E Ops Bot" });
  await expect(customCard).toBeVisible();
  await expect(customCard.locator(".bot-avatar")).toHaveAttribute("data-model-3d", "milo");
  await customCard.getByRole("button", { name: "Chat" }).click();

  await expect(page).toHaveURL(/\/computer\?bot=/);
  await expect(page.getByTestId("computer-bot-switcher")).toContainText("E2E Ops Bot");
  await expect(page.locator(".comp-hero-identity .bot-avatar")).toHaveAttribute("data-model-3d", "milo");
  await expect(page.locator(".comp-hero-title")).toHaveText("E2E Ops Bot");

  // Switch back to Chad Taskmaster PA via quick bot dot
  await page.getByTestId("bot-dot-taskmaster-pa").click();
  await expect(page.getByTestId("computer-bot-switcher")).toContainText("Taskmaster");
  await expect(page.locator(".comp-hero-title")).toContainText("Taskmaster");

  // Delete the temporary custom bot so ~/.taskmaster/bots.json stays clean
  await open("/bots");
  const cardAgain = page.locator(".bot-card", { hasText: "E2E Ops Bot" });
  await expect(cardAgain).toBeVisible();
  await cardAgain.getByRole("button", { name: "Delete E2E Ops Bot" }).click();
  await expect(page.locator(".bot-card", { hasText: "E2E Ops Bot" })).toHaveCount(0);
});
