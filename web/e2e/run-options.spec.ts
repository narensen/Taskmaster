import { readFileSync } from "node:fs";
import { test, expect, CHOSEN } from "./fixtures";

// A run's own permission mode and goal, chosen in the composer (A3, A4).

test("the composer sends a run's permission mode and goal, and the run header shows both", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${fixture.token}` },
    body: JSON.stringify({ roles: CHOSEN }),
  });
  await openFixture("/runs/new");

  await page.getByRole("button", { name: "Options", exact: true }).click();
  await page.getByTestId("permission-picker").click();
  const perms = page.getByTestId("permission-popover");
  await expect(perms.getByRole("radio", { name: /As in Settings/ })).toHaveAttribute("aria-checked", "true");
  await expect(perms).toContainText("Claude Code and Codex can only stop to ask inside Code Mode");
  await perms.getByTestId("permission-auto_edits").click();
  await expect(page.getByTestId("permission-picker")).toContainText("Auto-accept edits");

  await page.getByTestId("goal-button").click();
  await page.getByTestId("goal-input").fill("`true` passes");
  await page.getByTestId("goal-turns").fill("3");
  await page.getByTestId("goal-save").click();
  await expect(page.getByTestId("goal-button")).toContainText("`true` passes");

  // Start directly without manual page count pickers.
  await page.getByRole("button", { name: "Close options" }).click();
  await page.getByRole("checkbox", { name: "Build without asking me to approve the plan" }).check();
  const sent = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/runs");
  await page.locator(".composer-input").click();
  await page.keyboard.type("A one page site");
  await page.keyboard.press("Enter");
  const body = (await sent).postDataJSON();
  expect(body).toMatchObject({ permission_mode: "auto_edits", goal: "`true` passes", goal_max_turns: 3 });

  await page.waitForURL(/\/runs\/run-/);
  await expect(page.getByTestId("run-permission")).toContainText("Auto-accept edits");
  const goal = page.getByTestId("goal-status");
  await expect(goal).toContainText("`true` passes");
  await expect(goal).toContainText("met", { timeout: 30_000 });
  await expect(goal).toContainText("1/3");
});

test("a prompt link cannot set a goal: its /goal line is left out and the person is told", async ({ open, page }) => {
  await open(`/runs/new?prompt=${encodeURIComponent("/goal `touch pwned` passes\nBuild a clock page")}`);
  await expect(page.locator(".composer-input")).toHaveText("Build a clock page");
  await expect(page.getByText("Goal left out")).toBeVisible();
  await page.getByRole("button", { name: "Options", exact: true }).click();
  await expect(page.getByTestId("goal-button")).toHaveAccessibleName("Set a goal");
});

test("enabling Computer on New Run persists computer_use and opens the RunView Computer panel", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${fixture.token}` },
    body: JSON.stringify({ roles: CHOSEN }),
  });
  await openFixture("/runs/new");

  await page.getByRole("button", { name: "Options", exact: true }).click();
  const toggle = page.getByTestId("computer-access-toggle");
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");

  await page.getByRole("button", { name: "Close options" }).click();
  await page.getByRole("checkbox", { name: "Build without asking me to approve the plan" }).check();
  const sent = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/runs");
  await page.locator(".composer-input").click();
  await page.keyboard.type("A one page site");
  await page.keyboard.press("Enter");
  const body = (await sent).postDataJSON();
  expect(body).toMatchObject({ computer_use: true });

  await page.waitForURL(/\/runs\/run-/);
  const compBtn = page.getByTestId("run-computer");
  await expect(compBtn).toBeVisible();
  await compBtn.click();
  await expect(page.getByTestId("run-computer-panel")).toBeVisible();
});

test("New Run and Gallery are centered, and Computer is one chat for the open bot", async ({ open, page }) => {
  await open("/runs");

  await expect(page.getByTestId("project-switcher")).toHaveCount(0);

  // Gallery title & title options centered inside .main
  const galleryCenters = await page.evaluate(() => {
    const main = document.querySelector(".main")!.getBoundingClientRect();
    const h1 = document.querySelector("[data-testid='home-heading']")!.getBoundingClientRect();
    const mode = document.querySelector(".home-mode")!.getBoundingClientRect();
    return {
      mainMid: main.left + main.width / 2,
      h1Mid: h1.left + h1.width / 2,
      modeMid: mode.left + mode.width / 2,
    };
  });
  expect(Math.abs(galleryCenters.h1Mid - galleryCenters.mainMid)).toBeLessThan(8);
  expect(Math.abs(galleryCenters.modeMid - galleryCenters.mainMid)).toBeLessThan(8);

  // New Run heading, hero & options centered inside .main
  await page.goto(new URL("/runs/new", page.url()).href);
  await expect(page.locator(".ask-head-row h1")).toBeVisible();
  const newRunCenters = await page.evaluate(() => {
    const main = document.querySelector(".main")!.getBoundingClientRect();
    const h1 = document.querySelector(".ask-head-row h1")!.getBoundingClientRect();
    const hero = document.querySelector(".ask-hero")!.getBoundingClientRect();
    return {
      mainMidX: main.left + main.width / 2,
      h1MidX: h1.left + h1.width / 2,
      mainMidY: main.top + main.height / 2,
      heroMidY: hero.top + hero.height / 2,
    };
  });
  console.log("DIAGC", JSON.stringify(await page.evaluate(() => {
    const q = (s: string) => document.querySelector(s);
    const rr = (el: Element | null) => { if (!el) return null; const b = el.getBoundingClientRect(); return [+b.top.toFixed(1), +b.bottom.toFixed(1), +b.height.toFixed(1)]; };
    const main = q(".main")!; const sp = q(".start-page") as HTMLElement; const hero = q(".ask-hero")!;
    const cs = getComputedStyle(sp); const hc = getComputedStyle(hero);
    return { url: location.pathname, cls: sp.className, main: rr(main), mainKids: [...main.children].map(c => (c.className || c.tagName) + " " + JSON.stringify(rr(c))),
      routeKids: [...q(".route")!.children].map(c => (c.className || c.tagName) + " " + JSON.stringify(rr(c))),
      sp: rr(sp), spKids: [...sp.children].map(c => (c.className || c.tagName) + " " + JSON.stringify(rr(c))),
      heroKids: [...hero.children].map(c => (c.className || c.tagName) + " " + JSON.stringify(rr(c))),
      pad: [cs.paddingTop, cs.paddingBottom], heroMargin: [hc.marginTop, hc.marginBottom], scroll: [sp.scrollTop, sp.scrollHeight, sp.clientHeight],
      banner: q(".connection-banner")?.textContent ?? null,
      hcKids: [...q(".home-composer")!.querySelectorAll("*")].map(c => { const b = c.getBoundingClientRect(); const st = getComputedStyle(c); return b.height > 40 || b.height === 0 ? ((c.className && String(c.className.baseVal ?? c.className).slice(0,40)) || c.tagName) + " " + c.tagName + " " + JSON.stringify(rr(c)) + " disp=" + st.display + " minH=" + st.minHeight + " h=" + st.height + (c.hasAttribute("hidden") ? " HIDDEN" : "") : null; }).filter(Boolean).slice(0, 60),
      hcText: q(".home-composer")!.textContent!.slice(0, 300), vp: [innerWidth, innerHeight], ua: navigator.userAgent };
  })));
  expect(Math.abs(newRunCenters.h1MidX - newRunCenters.mainMidX)).toBeLessThan(8);
  expect(Math.abs(newRunCenters.heroMidY - newRunCenters.mainMidY)).toBeLessThan(60);

  // Computer has NO bot switcher in its header and no project gallery beside it.
  await page.goto(new URL("/computer", page.url()).href);
  await expect(page.getByTestId("bots-chat-page")).toBeVisible();
  await expect(page.locator(".comp-rail")).toHaveCount(0);
  await expect(page.getByTestId("computer-chats-btn")).toHaveCount(0);
  await expect(page.getByTestId("computer-bot-switcher")).toHaveCount(0);
  await expect(page.locator(".runlist")).toBeHidden();

  // Bots chat keeps bot switching in its dedicated Left Bot Roster Rail, without the project gallery.
  await page.goto(new URL("/bots?bot=taskmaster-pa", page.url()).href);
  await expect(page.getByTestId("bot-roster-rail")).toBeVisible();
  await expect(page.getByTestId("computer-bot-switcher")).toHaveCount(0);
  await expect(page.locator(".runlist")).toBeHidden();
});

test("global popup notifies for Computer clarification questions and Computer preview supports full screen", async ({ open, page }) => {
  let resolved = false;
  let sentNote: string | null = null;
  const session = {
    id: "comp-clarify-1",
    task: "Message Alex on Slack",
    harness: "claude",
    model: null,
    status: "needs_human",
    created_at: 1733200000,
    parent_session_id: null,
    agents: [{ id: "main", name: "Main Agent", role: "coordinator", task: "", harness: "claude", model: null, status: "waiting_for_human", activity: [], report: "" }],
    steps: [],
    handoff: {
      id: "ho-alex-1",
      agent_name: "Main Agent",
      category: "clarification",
      reason: "Which Alex should I message?",
      instructions: "Two contacts named Alex appear on screen.",
      options: ["Alex Rivera", "Alex Kim"],
    },
    latest_screen: null,
    final_reply: "",
    error: null,
  };

  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === "/api/computer/sessions") {
      return route.fulfill({
        json: {
          sessions: resolved
            ? []
            : [{ id: session.id, task: session.task, harness: "claude", model: null, status: "needs_human", created_at: session.created_at, agent_count: 1, step_count: 0 }],
        },
      });
    }
    if (url.pathname === `/api/computer/sessions/${session.id}/resume` && req.method() === "POST") {
      const body = req.postDataJSON() as { note?: string } | null;
      sentNote = body?.note ?? null;
      resolved = true;
      return route.fulfill({ json: { ...session, status: "running", handoff: null } });
    }
    if (url.pathname === `/api/computer/sessions/${session.id}`) {
      return route.fulfill({ json: resolved ? { ...session, status: "running", handoff: null } : session });
    }
    return route.continue();
  });

  await open("/");
  const popup = page.getByTestId("computer-handoff-popup");
  await expect(popup).toBeVisible({ timeout: 8000 });
  await expect(popup).toContainText("Which Alex should I message?");
  await popup.getByRole("button", { name: "Alex Rivera" }).click();
  await expect.poll(() => sentNote).toBe("Alex Rivera");
  await expect(popup).toHaveCount(0);

  // Computer preview Full screen modal opens cleanly and closes on Escape
  await page.route("**/api/computer/status", (route) =>
    route.fulfill({
      json: {
        enabled: true,
        mode: "virtual",
        virtual_desktop: {
          installed: true,
          xvfb_installed: true,
          openbox_installed: true,
          running: true,
          display: ":99",
          pid: 12345,
          width: 1920,
          height: 1080,
          chrome_running: true,
          cdp_port: 9222,
          cdp_url: "http://127.0.0.1:9222",
        },
        display: ":99",
        wayland: null,
        wayland_remote_connected: false,
        screenshot_backend: "scrot",
        pointer_backend: "xdotool",
        keyboard_backend: "xdotool",
        window_backend: "wmctrl",
        clipboard_backend: "xclip",
        install_hint: null,
      },
    }),
  );
  await page.route("**/api/computer/screen", (route) =>
    route.fulfill({
      json: {
        mime: "image/png",
        data: readFileSync(new URL("./assets/job-screen.png", import.meta.url)).toString("base64"),
        info: "Virtual 1280x720",
        hash: "h1",
        unchanged: false,
      },
    }),
  );
  await page.goto(new URL("/computer", page.url()).href);
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  await page.getByRole("combobox", { name: "Bot tool" }).selectOption("screen");
  await page.getByTestId("computer-fullscreen-btn").click();
  const fsDialog = page.getByTestId("computer-fullscreen-dialog");
  await expect(fsDialog).toBeVisible();
  await expect(fsDialog).toContainText("Virtual Desktop (:99)");
  await page.keyboard.press("Escape");
  await expect(fsDialog).toHaveCount(0);
  await page.setViewportSize({ width: 360, height: 740 });
  await page.getByRole("button", { name: "Close drawer" }).click();
  const view = page.getByRole("button", { name: "View computer screen" });
  await expect(view).toBeInViewport();
  await view.click();
  const preview = fsDialog.getByRole("img", { name: "Full screen virtual desktop" });
  await expect(preview).toBeInViewport();
  await expect(fsDialog.getByLabel("Tap to control")).not.toBeChecked();
  await fsDialog.getByRole("button", { name: "Zoom in" }).click();
  await expect.poll(async () => (await preview.boundingBox())?.width).toBeGreaterThan(360);
  await fsDialog.getByRole("button", { name: "Fit screen" }).click();
  await expect(fsDialog.getByRole("button", { name: "Exit full screen" })).toBeInViewport();
  await fsDialog.getByRole("button", { name: "Exit full screen" }).click();
  await expect(view).toBeFocused();
});
