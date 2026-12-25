import { test, expect, finishedRun, CHOSEN, lowContrast } from "./fixtures";

// The shell and the new controls: the title bar, choosing providers with nothing chosen
// for you, pages at once, Command-K, the quick terminal and the files panel.

test("the title bar shows the project, then where you are, on the app's own surface", async ({ open, page }) => {
  await open("/studio/settings");
  const crumbs = page.getByRole("navigation", { name: "Where you are" });
  await expect(crumbs.getByRole("link", { name: "project" })).toBeVisible();
  await expect(crumbs.locator("[aria-current=page]")).toHaveText("Settings");
  const [bar, canvas] = await page.evaluate(() => [
    getComputedStyle(document.querySelector(".titlebar")!).backgroundColor,
    getComputedStyle(document.querySelector(".main")!).backgroundColor,
  ]);
  expect(bar).toBe(canvas);
});

test("gallery and computer omit project crumbs and git chip, while new run keeps them", async ({ open, page }) => {
  await open("/runs");
  const crumbs = page.getByRole("navigation", { name: "Where you are" });
  await expect(crumbs.locator("[aria-current=page]")).toHaveText("Runs");
  await expect(crumbs.getByRole("link", { name: "project" })).toHaveCount(0);
  await expect(page.getByTestId("git-chip")).toHaveCount(0);
  await expect(page.locator(".runlist")).toBeVisible();

  await open("/computer");
  await expect(page).toHaveURL(/\/bots\?bot=taskmaster-pa$/);
  await expect(crumbs.locator("[aria-current=page]")).toHaveText("Bots");
  await expect(crumbs.getByRole("link", { name: "project" })).toHaveCount(0);
  await expect(page.getByTestId("git-chip")).toHaveCount(0);
  await expect(page.locator(".runlist")).toBeHidden();
  await expect(page.getByTestId("computer-chats-btn")).toHaveCount(0);

  await open("/bots");
  await expect(crumbs.locator("[aria-current=page]")).toHaveText("Bots");
  await expect(crumbs.getByRole("link", { name: "project" })).toHaveCount(0);
  await expect(page.getByTestId("git-chip")).toHaveCount(0);
  await expect(page.locator(".runlist")).toBeHidden();

  await open("/runs/new");
  await expect(crumbs.getByRole("link", { name: "project" })).toBeVisible();
  await expect(crumbs.locator("[aria-current=page]")).toHaveText("New run");
  await expect(page.locator(".runlist")).toBeVisible();
});

test("a fresh install chooses no provider and opens Models & options when requested", async ({ openFixture, page, daemon }) => {
  // The real daemon on CI has no coding CLI, so Runs shows zero-CLI setup instead of
  // this deck. The scripted daemon has a stub CLI and can still have no role chosen.
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers,
    body: JSON.stringify({ roles: { master: "", mid: "", worker: "", reviewer: "", verifier: "" } }),
  });
  const settings = await (await fetch(`${fixture.url}/api/settings`, { headers })).json();
  const roles = (settings.roles ?? {}) as Record<string, string>;
  for (const role of ["master", "mid", "worker", "reviewer", "verifier"]) expect(roles[role] ?? "").toBe("");
  await openFixture("/runs/new");
  await page.getByRole("button", { name: "Choose providers" }).click();
  const deck = page.getByRole("region", { name: "Who plays each role" });
  await expect(deck).toContainText("only do this once");
  for (const seat of ["Master", "Mid", "Worker", "Reviewer"]) {
    await expect(deck.getByRole("button", { name: `${seat} provider: not chosen` })).toBeVisible();
  }
  await expect(deck.getByText("Remember for this project")).toBeVisible();
});

test("pages control is hidden from the user so the model decides slice count automatically", async ({ open, page }) => {
  await open("/runs/new");
  await expect(page.getByRole("radiogroup", { name: "Pages at once" })).toHaveCount(0);
  await page.getByRole("button", { name: "Options" }).click();
  await expect(page.getByRole("dialog", { name: "Models & options" })).toBeVisible();
  await expect(page.getByRole("radiogroup", { name: "Pages at once" })).toHaveCount(0);
});

test("a provider and model are picked in place, and the first run saves them", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  // Start from nothing chosen, whatever an earlier spec saved for the fixture's project.
  const none = { master: "", mid: "", worker: "", reviewer: "", verifier: "" };
  await fetch(`${daemon.fixture!.url}/api/settings`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${daemon.fixture!.token}` },
    body: JSON.stringify({ roles: none }),
  });
  await openFixture("/runs/new");
  await page.getByRole("button", { name: "Choose providers" }).click();
  for (const seat of ["Master", "Mid", "Worker", "Reviewer"]) {
    await page.getByRole("button", { name: new RegExp(`^${seat} provider`) }).click();
    const pop = page.locator(".prov-pop").last();
    await expect(pop).toBeVisible();
    await pop.getByRole("listbox", { name: "Providers" }).getByRole("option", { name: /Grok/ }).click();
    await pop.getByRole("option", { name: /Provider default/ }).click();
  }
  await expect(page.getByRole("button", { name: /^Master provider: Grok/ })).toBeVisible();
  await page.getByRole("button", { name: "Close options" }).click();
  await page.locator(".composer-input").click();
  await page.keyboard.type("A one page site");
  await page.keyboard.press("Enter");
  await page.waitForURL(/\/runs\/run-/);
  const settings = await (await fetch(`${daemon.fixture!.url}/api/settings`, { headers: { authorization: `Bearer ${daemon.fixture!.token}` } })).json();
  expect(settings.roles).toMatchObject({ master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" });
});

test("Command-K finds a file and a command, and switches the theme", async ({ open, page }) => {
  await open("/bots");
  await expect(page.getByRole("button", { name: /^Search Ctrl/ })).toBeVisible();
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await expect(palette).toBeVisible();
  await page.keyboard.type("readme");
  await expect(palette.getByRole("option", { name: /README\.md/ })).toBeVisible();
  await page.keyboard.press("Control+a");
  await page.keyboard.type(">light theme");
  await page.keyboard.press("Enter");
  await expect(page.locator(".shell")).toHaveClass(/theme-light/);
  await page.evaluate(() => {
    const p = JSON.parse(localStorage.getItem("taskmaster.prefs") ?? "{}");
    localStorage.setItem("taskmaster.prefs", JSON.stringify({ ...p, theme: "dark" }));
  });
});

test("Ctrl-J opens a shell in the project, and hiding it keeps the shell", async ({ open, page, daemon }) => {
  await open("/bots");
  await page.locator(".main").click({ position: { x: 20, y: 20 } });
  await page.keyboard.press("Control+j");
  const drawer = page.getByRole("region", { name: "Terminal" });
  await expect(drawer.locator(".xterm")).toBeVisible();
  await page.waitForTimeout(500);
  await page.keyboard.type("echo marker-$((40+2)) && pwd\n");
  await expect(drawer.locator(".xterm-rows")).toContainText("marker-42");
  await expect(drawer.locator(".xterm-rows")).toContainText(daemon.project.split("/").pop()!);
  await page.keyboard.press("Control+j");
  // Hidden from the page and from assistive tech, but not closed.
  await expect(page.locator(".qterm")).toHaveAttribute("aria-hidden", "true");
  const shells = await (await fetch(`${daemon.url}/api/terminals`, { headers: { authorization: `Bearer ${daemon.token}` } })).json();
  expect(shells.terminals.filter((t: { alive: boolean }) => t.alive).length).toBeGreaterThan(0);
});

test("the files panel opens a file in a tab with its path, and finds in it", async ({ open, page }) => {
  await open("/files?path=README.md");
  await expect(page.getByRole("tab", { name: "README.md" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("README.md");
  await expect(page.getByTestId("preview")).toContainText("# e2e");
  await page.getByTestId("preview").click();
  await page.keyboard.press("Control+f");
  await page.getByLabel("Find in this file").fill("e2e");
  await expect(page.locator(".findbar-count")).toHaveText("1 of 1");
});

test("? opens the keyboard sheet", async ({ open, page }) => {
  await open("/bots");
  await page.locator(".main").click({ position: { x: 20, y: 20 } });
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog", { name: "Keyboard" })).toBeVisible();
});

for (const theme of ["dark", "light", "gold"] as const) {
  test(`every text on the main screens reads at 4.5:1 or better, ${theme}`, async ({ open, page }) => {
    await page.addInitScript((t) => {
      const p = JSON.parse(localStorage.getItem("taskmaster.prefs") ?? "{}");
      localStorage.setItem("taskmaster.prefs", JSON.stringify({ ...p, theme: t === "gold" ? "light" : t, lightFinish: t === "gold" ? "gold" : "plain", motion: false }));
    }, theme);
    for (const path of ["/", "/bots", "/computer", "/runs/new", "/studio/settings", "/files?path=README.md"]) {
      await open(path);
      await page.waitForTimeout(600);
      expect(await lowContrast(page), path).toEqual([]);
    }
  });
}

test("Ctrl-S puts a draft aside with its chips and attachments, and brings it back in an empty box", async ({ open, page }) => {
  await open("/runs/new");
  const box = page.locator(".composer-input");
  await box.click();
  await page.keyboard.type("Make the header sticky with $");
  await expect(page.getByRole("listbox").getByRole("option", { name: /tidy-css/ })).toBeVisible();
  await page.keyboard.type("tid");
  await page.keyboard.press("Enter");
  await expect(box.locator(".chip")).toHaveCount(1);
  await page.keyboard.press("Control+s");
  await expect(page.getByText("Draft stashed")).toBeVisible();
  await expect(box).toHaveText("");
  await page.keyboard.press("Control+s");
  await expect(box).toContainText("Make the header sticky with");
  await expect(box.locator(".chip-skill")).toHaveText("$tidy-css");
  // The stash is gone once taken back.
  await box.evaluate((el) => (el.innerHTML = ""));
  await box.click();
  await page.keyboard.press("Control+s");
  await expect(page.getByText("Nothing stashed")).toBeVisible();
});

test("the sidebar lists another machine's runs with its own Needs you, and an unreachable one with Retry", async ({ open, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  await finishedRun(fixture, "far-done", "A page built on the other machine");
  // A run there that waits for its plan to be approved needs a person.
  await fetch(`${fixture.url}/api/runs`, { method: "POST", headers, body: JSON.stringify({ id: "far-asks", prompt: "A plan to approve over there", roles: CHOSEN }) });
  await expect.poll(async () => (await (await fetch(`${fixture.url}/api/runs/far-asks`, { headers })).json()).phase, { timeout: 30_000 }).toBe("awaiting_approval");

  await page.addInitScript(
    ([url, token]) => {
      const prefs = JSON.parse(localStorage.getItem("taskmaster.prefs") ?? "{}");
      prefs.daemons = [
        { url, token, pinned: false },
        { url: "http://127.0.0.1:9", token: "x", pinned: false },
      ];
      localStorage.setItem("taskmaster.prefs", JSON.stringify(prefs));
    },
    [fixture.url, fixture.token],
  );
  await open("/runs");
  const there = page.getByTestId("machine").filter({ hasText: new URL(fixture.url).host });
  await expect(there.getByText("A page built on the other machine")).toBeVisible();
  await expect(there.getByTestId("machine-needs")).toHaveText(/1 needs you|\d+ need you/);
  await expect(there.locator(".runrow.ask", { hasText: "A plan to approve over there" })).toBeVisible();
  const link = await there.locator("a.runrow-link", { hasText: "A page built on the other machine" }).getAttribute("href");
  expect(link).toBe(`${fixture.url.replace(/\/+$/, "")}/runs/far-done`);

  const gone = page.getByTestId("machine").filter({ hasText: "127.0.0.1:9" });
  await expect(gone.getByTestId("machine-offline")).toContainText("Not reachable");
  await expect(gone.getByRole("button", { name: "Retry" })).toBeVisible();
  await page.evaluate(() => {
    const prefs = JSON.parse(localStorage.getItem("taskmaster.prefs") ?? "{}");
    prefs.daemons = [];
    localStorage.setItem("taskmaster.prefs", JSON.stringify(prefs));
  });
});

test("Main destinations, pending decisions and keyboard-accessible phone navigation", async ({ open, page }) => {
  await page.setViewportSize({ width: 1280, height: 768 });
  const handoffSession = {
    id: "comp-need-home-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    bot_avatar: "/icon.png",
    task: "Sign into Vercel",
    harness: "claude",
    model: null,
    status: "needs_human",
    created_at: 1_760_000_000,
    parent_session_id: null,
    agents: [{ id: "main", name: "Taskmaster", role: "PA", task: "", harness: "claude", model: null, status: "needs_human", activity: [], report: "" }],
    steps: [],
    handoff: {
      id: "ho-home-1",
      agent_name: "Taskmaster",
      category: "login",
      reason: "Needs 2FA confirmation",
      instructions: "Approve the login prompt.",
    },
    latest_screen: null,
    final_reply: "",
    error: null,
  };

  await page.route("**/api/bots", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        default_bot_id: "taskmaster-pa",
        bots: [
          {
            id: "taskmaster-pa",
            name: "Taskmaster",
            tagline: "Everyone's PA",
            description: "",
            avatar: "/icon.png",
            model_3d: "chad",
            colors: { primary: "#E5E7EB", secondary: "#C4B5A0", accent: "#F59E0B", eyes: "#FFFFFF", bg: "#0A0A0D", finish: "marble" },
            category: "chad-pa",
            builtin: true,
            pinned: true,
            harness: "",
            model: "",
            desktop_mode: "",
            greeting: "Ready",
            instructions: "",
            capabilities: ["web"],
            starters: [],
            created_at: "2026-12-05T00:00:00Z",
            updated_at: "2026-12-05T00:00:00Z",
          },
        ],
        avatars: [],
        capabilities: [],
      }),
    });
  });

  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === "/api/computer/sessions" && req.method() === "GET") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ sessions: [handoffSession] }),
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "POST") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ ...handoffSession, id: "comp-started-home-2", status: "done", handoff: null }),
      });
      return;
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(handoffSession) });
  });

  await open("/runs");

  await expect(page.locator(".shell")).toHaveClass(/theme-dark/);
  const side = page.getByRole("complementary", { name: "Main" });
  for (const name of ["Runs", "Inbox", "Bots", "Routines", "Knowledge", "Models", "Connectors", "Devices", "New run"]) {
    await expect(side.getByRole("link", { name, exact: true })).toBeVisible();
  }
  await expect(side.getByRole("link", { name: "Dictionary" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Provider usage" })).toHaveCount(1);

  const ratio = await page.evaluate(() => {
    const sideBox = document.querySelector(".side")!.getBoundingClientRect();
    const listBox = document.querySelector(".runlist")!.getBoundingClientRect();
    return listBox.height / sideBox.height;
  });
  expect(ratio).toBeGreaterThanOrEqual(0.40);

  // 2. Gallery stays a project list. A bot that needs you shows on the footer, not as a gallery card.
  await expect(page.locator(".home-needs-bot-card")).toHaveCount(0);
  await expect(page.getByTestId("home-mode-bot")).toHaveCount(0);
  await expect(page.getByTestId("home-heading")).toHaveText("Start a new project");
  await expect(side.locator(".side-bot-mood")).toHaveText("Needs you");
  await expect(side.getByRole("button", { name: "Toggle floating orb" })).toBeVisible();

  // The menu is the only drawer trigger.
  await page.setViewportSize({ width: 390, height: 844 });
  await open("/bots");
  const bottomBar = page.getByRole("navigation", { name: "Quick navigation" });
  await expect(bottomBar).toBeVisible();
  await expect(bottomBar.getByRole("link", { name: "Routines" })).toBeVisible();
  await bottomBar.getByRole("link", { name: "Inbox" }).click();
  await expect(page.getByRole("heading", { name: "Waiting for you" })).toBeVisible();
  const menu = page.getByRole("button", { name: "Menu" });
  await menu.click();
  await expect(page.locator(".side.open")).toBeVisible();
  await expect(page.getByRole("button", { name: "Close navigation" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(menu).toBeFocused();
});

test("navigation fits a small phone, keeps tools reachable and leaves no history tabs", async ({ openFixture, page, daemon }) => {
  await finishedRun(daemon.fixture!, "narrow-run", "Plan this small product quickly. A bookshop.");
  await page.setViewportSize({ width: 320, height: 680 });
  for (const [path, title] of [["/runs", "Runs"], ["/studio/settings", "Settings"], ["/runs/narrow-run", "narrow-run"]]) {
    await openFixture(path!);
    const header = page.getByRole("banner").first();
    await expect(header.getByText(title!, { exact: true })).toBeVisible();
    await expect(page.getByTestId("workspace-tabs")).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBe(0);
    expect(await header.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  }
  await page.getByRole("button", { name: "Workspace tools" }).click();
  const tools = page.getByRole("dialog", { name: "Workspace tools" });
  await expect(tools.getByRole("button", { name: "Project tools" })).toBeVisible();
  await expect(tools.getByRole("button", { name: "Approval mode" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(tools).toHaveCount(0);
});
