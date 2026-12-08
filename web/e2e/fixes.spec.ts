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
