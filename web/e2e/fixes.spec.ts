import { test, expect, finishedRun } from "./fixtures";

test("Bot chat defaults to Computer Off (no desktop mode chrome until opted in) and sidebar bots animate smoothly without blanking", async ({
  open,
  page,
}) => {
  await open("/");

  // Embedded sidebar bots load cleanly with flat icons (no per-row WebGL canvas thrash).
  const rail = page.getByTestId("bot-roster-rail");
  await expect(rail).toBeVisible();
  await expect(page.getByTestId("bot-roster-taskmaster-pa")).toBeVisible();
  await expect(rail.locator("canvas")).toHaveCount(0);

  // Sidebar group chevron uses a single rotating icon rather than swapping DOM nodes.
  const firstToggle = page.locator(".nav-section-toggle").first();
  await expect(firstToggle.locator(".nav-chev")).toHaveCount(1);
  await firstToggle.click();
  await expect(firstToggle.locator(".nav-chev.closed")).toHaveCount(1);
  await firstToggle.click();
  await expect(firstToggle.locator(".nav-chev.closed")).toHaveCount(0);

  // Navigate to a bot: focused sidebar rail keeps bots rendered without blanking and applies upward reveal class.
  await page.getByTestId("bot-roster-taskmaster-pa").click();
  await expect(page).toHaveURL(/\/bots\?bot=taskmaster-pa/);
  const focusedRail = page.getByTestId("bot-roster-rail");
  await expect(focusedRail).toHaveClass(/is-focused/);
  await expect(page.getByTestId("bot-roster-taskmaster-pa")).toBeVisible();
  await expect(focusedRail.locator("canvas")).toHaveCount(0);

  // Bot chat defaults to Computer Off — desktop-only controls stay hidden until explicitly opted in.
  const toggleWrap = page.getByTestId("bot-computer-toggle");
  const toggleSwitch = toggleWrap.getByRole("switch");
  await expect(toggleWrap).toBeVisible();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "false");
  await expect(toggleWrap).toContainText("Computer Off");
  await expect(page.getByRole("button", { name: "My Screen" })).toHaveCount(0);

  // Explicitly opting into Computer Access reveals desktop mode controls for the bot.
  await toggleSwitch.click();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "true");
  await expect(toggleWrap).toContainText("Computer On");
  await expect(page.getByRole("button", { name: "My Screen" })).toBeVisible();

  // Turn it back off to keep test state clean for sibling tests.
  await toggleSwitch.click();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "false");
});

test("RunView Files supports Add to prompt and Shift-click Close N, and cite popover opens Ask in new run", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(90_000);
  const headers = { "content-type": "application/json", authorization: `Bearer ${daemon.fixture!.token}` };
  const before = ((await (await fetch(`${daemon.fixture!.url}/api/settings`, { headers })).json()) as { project: string }).project;
  const made = await fetch(`${daemon.fixture!.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: `t3files${Date.now().toString().slice(-6)}`, switch: true }),
  });
  expect(made.ok).toBe(true);
  try {
    await finishedRun(daemon.fixture!, "t3-files-run", "Plan this small product quickly. A bookshop with home, books, and cart.");
    await openFixture("/runs/t3-files-run");

    // Wait for RunView to load, then ensure right-hand panel -> Files tab is open.
    await expect(page.getByTestId("run-headline")).toBeVisible();
    const rightPanel = page.getByTestId("right-panel");
    if (!(await rightPanel.isVisible())) {
      await page.getByRole("button", { name: "Show side panel" }).click();
    }
    await expect(rightPanel).toBeVisible();
    await rightPanel.locator(".panel-tabs").getByRole("button", { name: "Files", exact: true }).click();
    await rightPanel.getByPlaceholder("Filter files").fill(".tsx");
    const fileRows = rightPanel.locator('[role="treeitem"]:not([aria-expanded])');
    await expect(fileRows.first()).toBeVisible();
    const fileCount = await fileRows.count();
    expect(fileCount).toBeGreaterThanOrEqual(2);
    await fileRows.nth(0).click();
    await fileRows.nth(1).click();

    const tabs = rightPanel.locator(".ftabs .ftab");
    await expect(tabs).toHaveCount(2);

    // Add active file directly to the run composer via the file bar button.
    await rightPanel.getByTestId("files-add-to-prompt").click();
    await expect(page.locator(".composer-input")).toContainText(/@\S+/);

    // Shift-click second tab selects range [0..1] and shows bulk "Close 2".
    await tabs.nth(0).locator(".ftab-name").click();
    await tabs.nth(1).locator(".ftab-name").click({ modifiers: ["Shift"] });
    const bulkClose = rightPanel.getByTestId("files-close-selected");
    await expect(bulkClose).toBeVisible();
    await expect(bulkClose).toContainText("Close 2");
    await bulkClose.click();
    await expect(tabs).toHaveCount(0);

    // Selecting passage inside #agent-master shows .cite-pop anchored to composer with "Ask in new run".
    await page.evaluate(() => {
      const card = document.querySelector("#agent-master .plan-card");
      if (!card) throw new Error("missing #agent-master .plan-card");
      const walker = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
      let node: Text | null = null;
      while ((node = walker.nextNode() as Text | null)) {
        if ((node.textContent ?? "").trim().length >= 8) break;
      }
      if (!node) throw new Error("missing selectable text node");
      const r = document.createRange();
      r.setStart(node, 0);
      r.setEnd(node, Math.min(12, node.textContent!.length));
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(r);
      document.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    });
    const citePop = page.getByTestId("cite-pop");
    await expect(citePop).toBeVisible();
    await expect(citePop.getByRole("button", { name: "Ask in new run" })).toBeVisible();
    await citePop.getByRole("button", { name: "Ask in new run" }).click();
    await expect(page).toHaveURL(/\/runs\/new\?prompt=/);
  } finally {
    await fetch(`${daemon.fixture!.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    });
  }
});

test("Settings Tools renders discovered agent MCPs without leaking secrets and Connection shows host pressure banner", async ({
  open,
  page,
}) => {
  await page.route("**/api/ops/pressure", (route) =>
    route.fulfill({
      json: {
        pressure: {
          overall: "severe",
          memory: "severe",
          cpu: "elevated",
          io: "none",
          disk: "none",
          memory_used_pct: 91,
          warning: "Host resource warning (severe): memory 91% · CPU contention",
        },
      },
    }),
  );
  await page.route("**/api/mcp/discover", (route) =>
    route.fulfill({
      json: {
        servers: [
          {
            source: "claude:.mcp.json",
            name: "discovered-linear",
            transport: "stdio",
            command: "npx",
            args: ["-y", "@linear/mcp"],
            url: null,
            env_keys: ["LINEAR_API_KEY"],
            already_added: false,
          },
        ],
      },
    }),
  );

  await open("/settings?tab=tools");
  const banner = page.getByTestId("pressure-banner");
  await expect(banner).toBeVisible();
  await expect(banner).toContainText(/Host resource warning/i);
  await banner.getByRole("button", { name: "Dismiss resource warning" }).click();
  await expect(banner).toHaveCount(0);

  const discovered = page.getByTestId("ops-mcp-discovered");
  await expect(discovered).toBeVisible();
  await expect(discovered).toContainText("discovered-linear");
  await expect(discovered).toContainText("LINEAR_API_KEY");
});

test("App blocks Ctrl/Cmd+wheel and gesture pinch zoom while keeping normal wheel scroll intact", async ({ open, page }) => {
  await open("/");
  const check = await page.evaluate(() => {
    const target = document.querySelector(".shell") ?? document.body;
    const ctrlWheel = new WheelEvent("wheel", { deltaY: -120, ctrlKey: true, cancelable: true, bubbles: true });
    target.dispatchEvent(ctrlWheel);
    const normalWheel = new WheelEvent("wheel", { deltaY: 120, cancelable: true, bubbles: true });
    target.dispatchEvent(normalWheel);
    const gesture = new Event("gesturestart", { cancelable: true, bubbles: true });
    target.dispatchEvent(gesture);
    return {
      ctrlPrevented: ctrlWheel.defaultPrevented,
      normalPrevented: normalWheel.defaultPrevented,
      gesturePrevented: gesture.defaultPrevented,
      shellTouchAction: getComputedStyle(target).touchAction,
    };
  });
  expect(check).toEqual({
    ctrlPrevented: true,
    normalPrevented: false,
    gesturePrevented: true,
    shellTouchAction: "pan-x pan-y",
  });
});

test("Launch renders monochrome pre-hydrate loader immediately without blank screen", async ({ page, daemon }) => {
  let releaseAssets!: () => void;
  const gate = new Promise<void>((resolve) => {
    releaseAssets = resolve;
  });
  await page.route("**/assets/**", async (route) => {
    await gate;
    await route.continue();
  });

  await page.addInitScript((token) => {
    localStorage.setItem("taskmaster.token", token);
    localStorage.setItem("taskmaster.prefs", JSON.stringify({ theme: "dark" }));
  }, daemon.token);

  const nav = page.goto(daemon.url, { waitUntil: "commit" });
  const loader = page.getByTestId("launch-loader");
  await expect(loader).toBeVisible();
  await expect(loader).toContainText("TASKMASTER");
  await expect(loader).toContainText("Starting workspace…");
  const bg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor);
  expect(bg).toBe("rgb(7, 7, 9)");

  await page.emulateMedia({ reducedMotion: "reduce" });
  const infiniteCount = await page.evaluate(() =>
    document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getTiming().iterations === Infinity).length,
  );
  expect(infiniteCount).toBe(0);

  releaseAssets();
  await nav;
  await expect(page.locator(".home-composer .composer-input")).toBeVisible();
});

test("Lazy route transition shows styled route loader while chunk loads", async ({ open, page }) => {
  await open("/");

  let releaseSettings!: () => void;
  const chunkPaused = new Promise<void>((resolve) => {
    releaseSettings = resolve;
  });
  let interceptActive = true;
  await page.route("**/assets/Settings-*.js", async (route) => {
    if (interceptActive) {
      await chunkPaused;
    }
    await route.continue();
  });

  await page.getByRole("link", { name: "Settings" }).click();
  await expect(page.getByTestId("route-loader")).toBeVisible();
  await expect(page.getByTestId("route-loader")).toContainText("Loading view…");

  interceptActive = false;
  releaseSettings();
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
});

test("Zero-CLI quick onboarding connects local endpoint and starter recipes pre-fill Home composer", async ({ open, page }) => {
  const emptyProviders = [
    { id: "claude", name: "Claude Code", installed: false, install: "curl claude", login: "claude login", models: [], error: null },
    { id: "codex", name: "Codex", installed: false, install: "curl codex", login: "codex login", models: [], error: null },
    { id: "grok", name: "Grok Build", installed: false, install: "curl grok", login: "grok login", models: [], error: null },
    { id: "agy", name: "Antigravity", installed: false, install: "curl agy", login: "agy", models: [], error: null },
    { id: "opencode", name: "OpenCode", installed: false, install: "curl opencode", login: "opencode login", models: [], error: null },
    { id: "openrouter", name: "OpenRouter", installed: false, install: "echo openrouter", login: "openrouter key", models: [], error: null },
  ];
  const configuredProviders = emptyProviders.map((p) =>
    p.id === "openrouter"
      ? { ...p, installed: true, models: [{ id: "qwen2.5-coder", name: "qwen2.5-coder", default: true }] }
      : p,
  );
  let connectedLocal = false;

  await page.route("**/api/setup/local-llms", (route) =>
    route.fulfill({
      json: {
        active_base_url: "https://openrouter.ai/api/v1",
        endpoints: [{ id: "ollama", name: "Ollama (Local)", base_url: "http://127.0.0.1:11434/v1" }],
      },
    }),
  );
  await page.route("**/api/setup/providers/openrouter/endpoint", (route) => {
    connectedLocal = true;
    return route.fulfill({ json: { ok: true, base_url: "http://127.0.0.1:11434/v1", configured: true } });
  });
  await page.route("**/api/providers*", (route) =>
    route.fulfill({ json: { providers: connectedLocal ? configuredProviders : emptyProviders } }),
  );

  await open("/");
  await expect(page.getByTestId("quick-key-setup")).toBeVisible();
  await page.getByTestId("connect-local-ollama").click();
  await expect(page.getByTestId("starter-recipes")).toBeVisible();

  await page.getByTestId("recipe-react-spa").click();
  await expect(page.locator(".home-composer .composer-input")).toContainText("React + TypeScript dashboard");
});

test("Home Strip/Kanban Board toggle, Workspace Focused mode, Surface Tone, and RunView milestones/confidence/deploy work", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(90_000);
  const f = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${f.token}` };
  await fetch(`${f.url}/api/runs`, {
    method: "POST",
    headers,
    body: JSON.stringify({ id: "ux-kanban-run", prompt: "Plan this small product quickly. A tiny shop.", yes: true, roles: { master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" } }),
  });
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const r = (await (await fetch(`${f.url}/api/runs/ux-kanban-run`, { headers })).json()) as { active: boolean };
    if (!r.active) break;
    await new Promise((res) => setTimeout(res, 100));
  }

  await openFixture("/");
  await page.getByTestId("home-view-board").click();
  await expect(page.getByTestId("run-kanban-board")).toBeVisible();
  await expect(page.getByTestId("kanban-card-ux-kanban-run")).toBeVisible();
  await page.getByTestId("home-view-strip").click();

  // Workspace Focused mode hides Knowledge group while Studio restores it.
  await page.getByTestId("workspace-mode-toggle").getByRole("tab", { name: "Focused" }).click();
  await expect(page.locator("aside.side")).not.toContainText("Knowledge");
  await page.getByTestId("workspace-mode-toggle").getByRole("tab", { name: "Studio" }).click();
  await expect(page.locator("aside.side")).toContainText("Knowledge");

  // Settings Soft Slate monochrome surface tone
  await openFixture("/settings?tab=appearance");
  await page.getByTestId("surface-tone-picker").getByRole("radio", { name: /Soft Slate/ }).click();
  await expect(page.locator(".shell")).toHaveClass(/surface-slate/);
  await page.getByTestId("surface-tone-picker").getByRole("radio", { name: /Obsidian/ }).click();

  // RunView milestones, checkpoints drawer, confidence review card & deploy options
  await openFixture("/runs/ux-kanban-run");
  await expect(page.getByTestId("run-milestones")).toBeVisible();
  await page.getByTestId("run-checkpoints-btn").click();
  await expect(page.getByTestId("run-checkpoints-drawer")).toBeVisible();
  await page.getByTestId("milestone-review-btn").click();
  await expect(page.getByTestId("review-confidence-card")).toBeVisible();
  await page.getByTestId("review-deploy-btn").click();
  await expect(page.getByTestId("review-deploy-drawer")).toBeVisible();
});

test("MCP presets, Registry search, MCP App widget iframe, Rules Pack, Elicitation & OTel export work", async ({
  openFixture,
  page,
}) => {
  test.setTimeout(90_000);
  await page.route("**/api/mcp/context7/probe", (route) =>
    route.fulfill({
      json: {
        server: "context7",
        schema_hash: "deadbeef1234",
        rug_pull_changed: true,
        tools: [
          {
            name: "query_docs",
            description: "Lookup framework docs",
            annotations: { readOnlyHint: true },
            _meta: { ui: { resourceUri: "ui://context7/widget" } },
          },
        ],
      },
    }),
  );
  await page.route("**/api/mcp/context7/resources/read", (route) =>
    route.fulfill({
      json: {
        contents: [
          {
            uri: "ui://context7/widget",
            mimeType: "text/html;profile=mcp-app",
            text: "<!doctype html><html><body><h2 id='w'>Context7 Widget Live</h2></body></html>",
          },
        ],
      },
    }),
  );
  await page.route("**/api/mcp/registry?*", (route) =>
    route.fulfill({
      json: {
        query: "sentry",
        servers: [
          {
            id: "sentry-official",
            name: "io.sentry/mcp",
            title: "Sentry MCP",
            description: "Issue and trace triage",
            version: "1.0.0",
            transport: "http",
            url: "https://mcp.sentry.dev/mcp",
            args: [],
            env_keys: [],
          },
        ],
      },
    }),
  );

  // Settings -> MCP presets, starter stacks, probe + MCP App iframe, and Official Registry search.
  await openFixture("/settings?tab=tools#mcp-servers");
  await expect(page.getByTestId("ops-mcp-packs")).toBeVisible();
  await expect(page.getByTestId("ops-mcp-presets")).toBeVisible();
  await page.getByTestId("mcp-preset-context7").getByRole("button", { name: /Add|Re-add/ }).click();
  await expect(page.getByTestId("ops-mcp")).toContainText("context7");

  const ctxRow = page.getByTestId("ops-mcp").locator("li.ops-row", { hasText: "context7" });
  await ctxRow.getByRole("button", { name: "Probe" }).click();
  await expect(ctxRow).toContainText("Schema changed");
  await ctxRow.getByRole("button", { name: /Pin/i }).click();
  await expect(ctxRow).toContainText(/schema pinned/i);
  await ctxRow.getByRole("button", { name: "Launch UI" }).click();
  await expect(page.getByTestId("mcp-app-frame")).toBeVisible();
  await expect(page.locator("iframe.mcp-app-iframe")).toHaveAttribute("sandbox", "allow-scripts");
  await page.getByRole("button", { name: "Close MCP App widget" }).click();

  await page.getByTestId("mcp-registry-search-input").fill("sentry");
  await page.getByRole("button", { name: "Search Registry" }).click();
  await expect(page.getByTestId("ops-mcp-registry")).toContainText("Sentry MCP");

  // Clean up installed context7 server so fixture stays clean.
  await ctxRow.getByRole("button", { name: "remove" }).click();

  // Knowledge -> Rules & Pack tab
  await openFixture("/knowledge");
  await page.getByRole("tab", { name: /Rules & Pack/ }).click();
  await expect(page.getByTestId("rules-pack-panel")).toBeVisible();
  await expect(page.getByTestId("copy-context-pack-btn")).toBeVisible();

  // RunView -> MCP Elicitation card + Telemetry OTel JSON export
  let answeredElicitation = false;
  await page.route("**/api/mcp/elicitations*", (route) =>
    route.fulfill({
      json: {
        elicitations: answeredElicitation
          ? []
          : [
              {
                id: "el-test-1",
                server: "linear",
                run_id: "ux-kanban-run",
                mode: "form",
                message: "Select target Linear team key",
                requestedSchema: {
                  type: "object",
                  properties: { team: { type: "string", description: "Team key" } },
                },
                resolved: false,
                created_at: 1,
              },
            ],
      },
    }),
  );
  await page.route("**/api/mcp/elicitations/el-test-1/respond", (route) => {
    answeredElicitation = true;
    return route.fulfill({ json: { elicitation: { id: "el-test-1", resolved: true, action: "accept" } } });
  });

  await openFixture("/runs/ux-kanban-run");
  await expect(page.getByTestId("mcp-elicitation-panel")).toBeVisible();
  await page.getByTestId("elicit-el-test-1").getByPlaceholder("Team key").fill("ENG");
  await page.getByTestId("elicit-el-test-1").getByRole("button", { name: "Submit" }).click();
  await expect(page.getByTestId("mcp-elicitation-panel")).toHaveCount(0);

  await openFixture("/runs/ux-kanban-run?lens=telemetry");
  const otelReq = page.waitForResponse((r) => r.url().includes("/api/runs/ux-kanban-run/otel") && r.status() === 200);
  await page.getByTestId("export-otel-btn").click();
  await otelReq;
});
