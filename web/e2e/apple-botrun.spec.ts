import { expect, test, type Page } from "./fixtures";

const assistant = {
  id: "taskmaster-pa",
  name: "Taskmaster",
  builtin: true,
  has_computer: true,
  capabilities: ["computer", "browser", "meet"],
  tagline: "Plans, builds, and checks your work.",
  model: "claude-sonnet-5-5",
  harness: "claude",
};

const roster = {
  default_bot_id: assistant.id,
  bots: [assistant],
  avatars: [],
  capabilities: [
    { id: "computer", label: "Computer control" },
    { id: "browser", label: "Browser" },
    { id: "meet", label: "Meet" },
  ],
};

function makeLiveSession(id: string, opts: { inline?: boolean } = {}) {
  const now = Math.floor(Date.now() / 1000);
  return {
    id,
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    task: "Research three catalog tools, compare pricing, and write a short recommendation.",
    harness: "claude",
    model: "claude-sonnet-5-5",
    status: "running",
    created_at: now - 84,
    parent_session_id: null,
    agents: [],
    steps: [
      { seq: 1, ts: now - 70, agent: "main", tool: "web_search", summary: "Search catalog tools", ok: true },
      { seq: 2, ts: now - 40, agent: "main", tool: "browse", summary: "Open pricing page", ok: true },
    ],
    handoff: null,
    latest_screen: null,
    final_reply: "",
    error: null,
    ack_line: opts.inline ? "On it — checking the three tools now." : null,
    is_inline: Boolean(opts.inline),
    job: {
      status_line: "Working",
      milestones: [
        { seq: 1, ts: now - 70, text: "Searched for catalog tools", kind: "progress" },
        { seq: 2, ts: now - 40, text: "Comparing pricing pages", kind: "progress" },
      ],
      asides: [] as { ts: number; question: string; answer: string; source: string }[],
      steers: [] as { ts: number; text: string; state: string }[],
    },
  };
}

function makeDoneSession(id: string) {
  const now = Math.floor(Date.now() / 1000);
  return {
    id,
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    task: "Summarize the saved reading list and flag duplicates.",
    harness: "claude",
    model: "claude-sonnet-5-5",
    status: "done",
    created_at: now - 3600,
    parent_session_id: null,
    agents: [],
    steps: [
      { seq: 1, ts: now - 3590, agent: "main", tool: "read_file", summary: "Opened reading-list.md", ok: true },
    ],
    handoff: null,
    latest_screen: null,
    final_reply:
      "Three titles matched the catalog. The reading list has no duplicates.\n\n- **The Design of Everyday Things** — Don Norman\n- **Thinking in Systems** — Donella Meadows\n- **A Pattern Language** — Christopher Alexander",
    error: null,
    verification: {
      verified: true,
      action_count: 1,
      mutating_actions: 0,
      typed_or_sent: false,
      post_action_screen: false,
      note: "Read the list and reported what it found.",
    },
    is_inline: true,
    job: { status_line: "Done in 12s", milestones: [], asides: [], steers: [] },
  };
}

type Session = ReturnType<typeof makeLiveSession> | ReturnType<typeof makeDoneSession>;

async function installRunRoutes(
  page: Page,
  sessions: Session[],
  state: { asked: string[] } = { asked: [] },
) {
  await page.route("**/api/bots", (route) => route.fulfill({ json: roster }));
  await page.route("**/api/bots/*/cards*", (route) => route.fulfill({ json: { cards: [] } }));
  await page.route("**/api/bots/*/pages", (route) => route.fulfill({ json: { pages: [] } }));
  await page.route("**/api/bots/*/tasks", (route) => route.fulfill({ json: { tasks: [] } }));
  await page.route("**/api/bots/*/watches/runs*", (route) => route.fulfill({ json: { runs: [] } }));
  await page.route("**/api/computer/status", (route) =>
    route.fulfill({
      json: {
        enabled: true,
        mode: "virtual",
        xvfb_installed: true,
        virtual_desktop: { display: ":99", running: true },
      },
    }),
  );
  await page.route("**/api/computer/sessions", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      json: {
        sessions: sessions.map((s) => ({
          id: s.id,
          bot_id: s.bot_id,
          bot_name: s.bot_name,
          task: s.task,
          harness: s.harness,
          model: s.model,
          status: s.status,
          created_at: s.created_at,
          parent_session_id: s.parent_session_id,
          agent_count: s.agents.length,
          step_count: s.steps.length,
        })),
      },
    });
  });
  for (const session of sessions) {
    const ask = new RegExp(`/api/computer/sessions/${session.id}/ask$`);
    await page.route(ask, (route) => {
      const question = String(JSON.parse(route.request().postData() || "{}").question ?? "");
      state.asked.push(question);
      const aside = {
        ts: Math.floor(Date.now() / 1000),
        question,
        answer: "Two tools checked; one pricing page left.",
        source: "digest",
      };
      if ("job" in session) session.job.asides = [...session.job.asides, aside];
      return route.fulfill({ json: { aside, session: null } });
    });
    await page.route(
      new RegExp(`/api/computer/sessions/${session.id}/stream`),
      (route) =>
        route.fulfill({
          status: 200,
          contentType: "text/event-stream",
          body: ": keepalive\n\n",
        }),
    );
    await page.route(new RegExp(`/api/computer/sessions/${session.id}$`), (route) =>
      route.fulfill({ json: session }),
    );
  }
}

test("phone bot run: one-row header, Tools drawer holds desktop controls and chat actions", async ({
  page,
  open,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const live = makeLiveSession("live-run");
  const state = { asked: [] as string[] };
  await installRunRoutes(page, [live], state);
  await open("/bots?bot=taskmaster-pa&session=live-run");
  await expect(page.getByTestId("active-bot-name")).toHaveText("Taskmaster");
  await expect(page.getByTestId("bot-job-card")).toBeVisible();

  const chat = page.getByTestId("bots-chat-page");
  const header = chat.locator(".comp-chat-head");
  // Compact: identity and actions share one row, no horizontal overflow.
  expect((await header.boundingBox())!.height).toBeLessThanOrEqual(60);
  const left = (await chat.locator(".comp-head-left").boundingBox())!;
  const right = (await chat.locator(".comp-head-right").boundingBox())!;
  expect(Math.abs(left.y - right.y)).toBeLessThan(3);
  expect(await header.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);

  // Secondary desktop controls moved out of the phone header.
  await expect(chat.getByRole("button", { name: "My Screen" })).toHaveCount(0);
  await expect(page.getByTestId("virtual-chrome-signin-btn")).toHaveCount(0);

  const tools = chat.getByRole("button", { name: "Tools", exact: true });
  await tools.click();
  await expect(tools).toHaveAttribute("aria-expanded", "true");
  await expect(tools).toHaveClass(/is-open/);
  const drawer = chat.locator(".comp-drawer");
  await expect(drawer).toBeVisible();
  const drawerBox = (await drawer.boundingBox())!;
  expect(drawerBox.width).toBeGreaterThanOrEqual(388);

  // The drawer carries the desktop controls and the chat actions on phone.
  const picker = chat.getByRole("combobox", { name: "Bot tool" });
  await picker.selectOption("screen");
  await expect(chat.getByTestId("drawer-desktop-controls")).toBeVisible();
  await expect(drawer.getByRole("button", { name: "My Screen" })).toBeVisible();
  await expect(drawer.getByTestId("virtual-chrome-signin-btn")).toBeVisible();
  await expect(drawer.getByRole("button", { name: /Customize bot/ })).toBeVisible();
  await expect(drawer.getByRole("button", { name: /Clear chat/ })).toBeVisible();

  // Narrower phone still fits header and drawer header without horizontal scroll.
  await page.setViewportSize({ width: 320, height: 640 });
  await expect.poll(async () => (await chat.locator(".comp-head-right").boundingBox())?.y).toBeTruthy();
  expect(await header.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await chat.locator(".comp-drawer-head").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);

  // Escape closes the drawer and restores focus to Tools.
  await picker.press("Escape");
  await expect(tools).toBeFocused();
  await expect(tools).toHaveAttribute("aria-expanded", "false");
  await expect(drawer).toHaveCount(0);
  await expect(chat.getByRole("button", { name: "My Screen" })).toHaveCount(0);

  // Asking for an update from the card works and is visible on the Runs page too.
  await page.setViewportSize({ width: 390, height: 844 });
  const card = page.getByTestId("bot-job-card");
  await card.getByRole("button", { name: "Check progress" }).click();
  expect(state.asked).toContain("How is it going?");
  await expect(page.getByTestId("bot-job-asides")).toContainText("Two tools checked");
  await open("/computer");
  await expect(page.getByTestId("bot-job-card")).toBeVisible();
  await expect(page.getByTestId("bot-job-asides")).toContainText("Two tools checked");
});

test("phone inline run: compact Check progress chip", async ({ page, open }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const inline = makeLiveSession("inline-run", { inline: true });
  const state = { asked: [] as string[] };
  await installRunRoutes(page, [inline], state);
  await open("/bots?bot=taskmaster-pa&session=inline-run");
  await expect(page.getByTestId("active-bot-name")).toHaveText("Taskmaster");

  const progress = page.getByTestId("comp-inline-progress-btn");
  await expect(progress).toBeVisible();
  const progressBox = (await progress.boundingBox())!;
  const columnBox = (await page.locator(".comp-msg-bot").first().boundingBox())!;
  // The box is measured in fractions: 39.99998 is 40.
  expect(Math.round(progressBox.height)).toBeGreaterThanOrEqual(40);
  expect(progressBox.width).toBeLessThan(columnBox.width * 0.6);

  await progress.click();
  expect(state.asked).toContain("How is it going?");
  await expect(page.getByTestId("bot-job-asides")).toContainText("Two tools checked");
});

test("phone job card details expand with no entrance animation under reduced motion", async ({
  page,
  open,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 390, height: 844 });
  const live = makeLiveSession("card-run");
  await installRunRoutes(page, [live]);
  await open("/bots?bot=taskmaster-pa&session=card-run");
  await expect(page.getByTestId("bot-job-card")).toBeVisible();

  await page.getByTestId("bot-job-toggle").click();
  const details = page.locator(".job-details-body");
  await expect(details).toBeVisible();
  await expect(page.getByTestId("bot-job-milestones")).toContainText("Searched for catalog tools");
  expect(await details.evaluate((el) => getComputedStyle(el).animationName)).toBe("none");
});

test("desktop bot run: one calm header row, name stays readable, tools drawer exposes chat actions", async ({
  page,
  open,
}) => {
  await page.setViewportSize({ width: 1360, height: 860 });
  const live = makeLiveSession("live-run");
  await installRunRoutes(page, [live]);
  await open("/bots?bot=taskmaster-pa&session=live-run");
  await expect(page.getByTestId("active-bot-name")).toHaveText("Taskmaster");

  const chat = page.getByTestId("bots-chat-page");
  const header = chat.locator(".comp-chat-head");
  expect((await header.boundingBox())!.height).toBeLessThanOrEqual(60);
  expect(await header.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  const left = (await chat.locator(".comp-head-left").boundingBox())!;
  const right = (await chat.locator(".comp-head-right").boundingBox())!;
  expect(Math.abs(left.y - right.y)).toBeLessThan(3);

  await expect(chat.getByRole("button", { name: "My Screen" })).toBeVisible();
  await expect(page.getByTestId("virtual-chrome-signin-btn")).toBeVisible();
  await expect(chat.getByRole("button", { name: "View computer screen" })).toBeVisible();
  const tools = chat.getByRole("button", { name: "Tools", exact: true });
  await expect(tools).toBeVisible();
  await expect(chat.locator("header").getByRole("button", { name: "Customize bot" })).toHaveCount(0);
  await expect(chat.locator("header").getByTestId("computer-clear-chat-btn")).toHaveCount(0);

  // Opening the drawer keeps the header inside its column and the bot name readable.
  await tools.click();
  await expect(tools).toHaveClass(/is-open/);
  await expect(chat.locator(".comp-drawer")).toBeVisible();
  expect(await header.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  const name = page.getByTestId("active-bot-name");
  expect(await name.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  const drawer = chat.locator(".comp-drawer");
  await expect(drawer.getByRole("button", { name: /Customize bot/ })).toBeVisible();
  await expect(drawer.getByRole("button", { name: /Clear chat/ })).toBeVisible();

  // Reasoning disclosure opens cleanly and focuses the drawer picker when selected.
  const picker = drawer.getByRole("combobox", { name: "Bot tool" });
  await picker.selectOption("pages");
  await expect(page.getByTestId("bot-pages-list")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(chat.locator(".comp-drawer")).toHaveCount(0);
  await expect(tools).toBeFocused();
});

test("phone done turn: reasoning disclosure opens, and reduced motion disables its height transition", async ({
  page,
  open,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.setViewportSize({ width: 390, height: 844 });
  const done = makeDoneSession("done-run");
  await installRunRoutes(page, [done]);
  await open("/bots?bot=taskmaster-pa&session=done-run");
  await expect(page.getByTestId("active-bot-name")).toHaveText("Taskmaster");

  const drop = page.getByTestId("comp-reasoning-trail");
  await expect(drop).toBeVisible();
  const summary = drop.locator("summary");
  const box = drop.locator(".comp-reasoning-box");
  if (!(await drop.evaluate((el) => (el as HTMLDetailsElement).open))) {
    await summary.click();
  }
  await expect(box).toBeVisible();
  const transition = await drop.evaluate(
    (el) => getComputedStyle(el, "::details-content").transitionDuration,
  );
  // Either the browser supports ::details-content transitions or it ignores them;
  // in both cases the disclosure opens without layout overflow.
  expect(transition.length).toBeGreaterThan(0);
  expect(await drop.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

  await page.emulateMedia({ reducedMotion: "reduce" });
  const reduced = await drop.evaluate((el) => {
    const s = getComputedStyle(el, "::details-content");
    return {
      media: matchMedia("(prefers-reduced-motion: reduce)").matches,
      transition: s.transitionDuration,
      doc: getComputedStyle(el).transitionDuration,
    };
  });
  console.log(JSON.stringify(reduced));
  expect(reduced.media).toBe(true);
  expect(reduced.transition.includes("0.001ms") || reduced.transition === "0s").toBe(true);
});

test("a sent message appears in the run at once, before the daemon answers", async ({ page, open }) => {
  await installRunRoutes(page, []);
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => (release = r));
  await page.route("**/api/computer/sessions", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    await gate;
    return route.fulfill({ json: makeLiveSession("late-run", { inline: true }) });
  });
  await open("/bots?bot=taskmaster-pa");
  const box = page.getByRole("textbox").last();
  await box.fill("Ship the quick fix please");
  await box.press("Enter");
  await expect(page.getByTestId("bot-sending-turn")).toContainText("Ship the quick fix please", { timeout: 300 });
  release();
  await expect(page.getByTestId("bot-sending-turn")).toHaveCount(0);
});
