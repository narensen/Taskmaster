import { expect, test } from "./fixtures";

const assistant = { id: "taskmaster-pa", name: "Taskmaster", builtin: true, capabilities: ["computer"] };
const scout = { id: "scout", name: "Scout", builtin: false, capabilities: ["web"] };
const roster = {
  default_bot_id: assistant.id,
  bots: [assistant, scout],
  avatars: [],
  capabilities: [{ id: "computer", label: "Computer control" }, { id: "web", label: "Web research" }],
};

test("bots recover from a blocked request and search the whole directory, including Taskmaster", async ({ open, page }) => {
  let blocked = true;
  let reconnects = 0;
  await page.exposeFunction("countReconnect", () => reconnects++);
  await page.addInitScript(() => window.addEventListener("taskmaster-reconnected", () => (window as any).countReconnect()));
  await page.route("**/api/bots", (route) => blocked ? route.abort() : route.fulfill({ json: roster }));
  const now = Math.floor(Date.now() / 1000);
  const sessions = [
    { id: "newest", bot_id: "scout", status: "done", created_at: now },
    { id: "live", bot_id: "scout", status: "running", created_at: now - 20 },
    { id: "waiting", bot_id: "scout", status: "needs_human", created_at: now - 30 },
    { id: "old", status: "done", created_at: now - 600 },
  ];
  await page.route("**/api/computer/sessions", (route) => route.fulfill({ json: { sessions } }));
  await open("/bots");
  const directory = page.getByTestId("bots-page");
  await expect(directory.getByRole("alert")).toContainText("Couldn’t load bots");
  await page.getByTestId("bots-page").getByRole("button", { name: "New bot" }).click();
  const prompt = directory.getByLabel("Describe a new bot");
  await prompt.fill("Help me plan the week");
  blocked = false;
  await directory.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(prompt).toHaveValue("Help me plan the week");
  const taskmaster = directory.getByRole("link", { name: "Chat with Taskmaster" });
  const custom = directory.getByRole("link", { name: "Chat with Scout" });
  await expect(taskmaster).toContainText("Last run");
  await expect(custom).toContainText("Waiting for you");
  await expect(custom).toHaveAttribute("href", "/bots?bot=scout&session=waiting");
  await expect(custom.getByText("Waiting for you")).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect(directory.locator("[style*='--bot-glow']")).toHaveCount(0);
  await expect(directory.locator(".bot-avatar").first()).toBeVisible();

  const search = directory.getByRole("searchbox");
  await search.fill("no such bot");
  await expect(directory.getByText("No bots match your search.")).toBeVisible();
  await search.fill("TASKMASTER");
  await expect(taskmaster).toBeVisible();
  await expect(custom).toHaveCount(0);
  await search.fill("");
  await expect(custom).toBeVisible();
  expect(reconnects).toBe(0);
});

test("a session failure keeps bots openable and retry restores real activity", async ({ page, open }) => {
  let offline = true;
  await page.route("**/api/bots", (route) => route.fulfill({ json: roster }));
  await page.route("**/api/computer/sessions", (route) => offline
    ? route.fulfill({ status: 503, json: { error: "Offline" } })
    : route.fulfill({ json: { sessions: [
      { id: "running", bot_id: "scout", status: "running", created_at: 100, latest_milestone: "Read five pages" },
      { id: "paused", bot_id: "taskmaster-pa", status: "paused", created_at: 200 },
    ] } }));
  await open("/bots");
  const directory = page.getByTestId("bots-page");
  const row = directory.getByTestId("chat-bot-scout");
  await expect(row).toBeVisible();
  await expect(directory.getByText("Bot activity is unavailable.")).toBeVisible();
  await expect(directory.getByText("No runs yet")).toHaveCount(0);
  offline = false;
  await directory.getByRole("button", { name: "Retry activity" }).click();
  await expect(row).toContainText("Working");
  await expect(row).toContainText("Read five pages");
  await expect(directory.getByTestId("chat-bot-taskmaster-pa")).toContainText("Paused");
});

test("New bot starts with a description, retains it on failure and opens the created bot", async ({ page, open }) => {
  await page.route("**/api/bots/converse", (route) =>
    route.fulfill({ status: 503, json: { error: "Try later." } }), { times: 1 });
  await open("/bots?new=1");
  const prompt = page.getByLabel("Describe a new bot");
  await expect(prompt).toBeFocused();
  await expect(page.getByTestId("bot-editor-modal")).toHaveCount(0);
  await prompt.fill("Essay editor for my book");
  await prompt.press("Enter");
  await expect(page.getByTestId("bots-page").getByRole("alert")).toContainText("Couldn’t finish setup");
  await expect(prompt).toHaveValue("Essay editor for my book");
  await page.getByTestId("bot-converse-form").getByRole("button", { name: "Create bot" }).click();
  await expect(page).toHaveURL(/\/bots\?bot=essay-editor-/);
  await expect(page.getByTestId("active-bot-name")).toHaveText("Essay editor");
  await open("/bots");
  await expect(page.getByRole("link", { name: "Chat with Essay editor" })).toContainText("Waiting for you");
  await page.getByRole("button", { name: "Edit Essay editor" }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("button", { name: "Delete bot", exact: true }).click();
  await expect(page.getByRole("link", { name: "Chat with Essay editor" })).toHaveCount(0);
});

test("manual setup requires a unique name and starts with no grants", async ({ open, page }) => {
  await open("/bots");
  const directory = page.getByTestId("bots-page");
  await expect(directory.getByRole("link", { name: "Chat with Taskmaster" })).toBeVisible();
  await page.getByTestId("bots-page").getByRole("button", { name: "New bot" }).click();
  await directory.getByRole("button", { name: "Set up manually" }).click();
  const dialog = page.getByTestId("bot-editor-modal");
  const name = dialog.getByTestId("bot-name-input");
  await name.fill("  TASKMASTER ");
  await expect(dialog.getByRole("alert")).toContainText("Choose a different name");
  await expect(dialog.getByTestId("bot-save-btn")).toBeDisabled();
  await name.fill("Manual helper");
  await dialog.getByRole("button", { name: "Star", exact: true }).click();
  await dialog.getByTestId("bot-instructions-input").fill("Keep it short.");
  const saved = page.waitForResponse((response) =>
    response.url().endsWith("/api/bots") && response.request().method() === "POST");
  await dialog.getByTestId("bot-save-btn").click();
  const { bot } = await (await saved).json();
  expect(bot.model_3d).toBe("nova");
  expect(bot.colors.primary).toBe("#9364FF");
  expect(bot.capabilities).toEqual([]);
  expect(bot.custom_mcps).toEqual([]);
  await expect(page.getByTestId(`bot-roster-${bot.id}`)).toContainText("Manual helper");
  await directory.getByRole("button", { name: "Edit Manual helper" }).click();
  await expect(dialog.getByRole("button", { name: "Star", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(dialog.getByTestId("bot-instructions-input")).toHaveValue("Keep it short.");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await dialog.getByRole("button", { name: "Delete bot" }).click();
  await expect(directory.getByRole("link", { name: "Chat with Manual helper" })).toHaveCount(0);
});

test("edits save only changed fields and recover from a concurrent name conflict", async ({ page, open }) => {
  const bot = {
    ...scout, description: "News reader", tagline: "Digest", greeting: "Hi", instructions: "Only cite sources.",
    desktop_mode: "virtual", model: "saved-model", voice: "custom", auto_speak: true, pinned: false,
    colors: { bg: "#333333" }, starters: ["Tell me more"], custom_mcps: ["calendar"], skills: ["notes"],
  };
  await page.route("**/api/bots", (route) => route.fulfill({ json: { ...roster, bots: [assistant, bot] } }));
  await page.route("**/api/bots/scout", (route) => {
    const patch = route.request().postDataJSON();
    if (patch.name === "Taken") {
      return route.fulfill({ status: 400, json: { error: "A bot named “Taken” already exists. Choose a different name." } });
    }
    Object.assign(bot, patch);
    return route.fulfill({ json: { ok: true, bot } });
  });
  await open("/bots");
  await page.getByRole("button", { name: "Edit Scout" }).click();
  const dialog = page.getByTestId("bot-editor-modal");
  const name = dialog.getByTestId("bot-name-input");
  await name.fill("Taken");
  await dialog.getByTestId("bot-instructions-input").fill("Cite every source.");
  await dialog.getByTestId("bot-save-btn").click();
  await expect(dialog.getByRole("alert")).toContainText("Choose a different name");
  await expect(dialog.getByTestId("bot-instructions-input")).toHaveValue("Cite every source.");
  await name.fill("News assistant");
  const saved = page.waitForRequest("**/api/bots/scout");
  await dialog.getByTestId("bot-save-btn").click();
  expect((await saved).postDataJSON()).toEqual({ name: "News assistant", instructions: "Cite every source." });
  await expect(page.getByRole("link", { name: "Chat with News assistant" })).toContainText("Digest");
});

test("narrow screens fit long names and support explicit grants, scrolling and Escape", async ({ open, page }) => {
  await page.setViewportSize({ width: 320, height: 520 });
  const name = "W".repeat(60);
  await page.route("**/api/bots", (route) => route.fulfill({ json: { ...roster, bots: [assistant, { ...scout, name }] } }));
  await page.route("**/api/mcp", (route) => route.fulfill({ json: { servers: [{ name: "calendar", enabled: true }] } }));
  await page.route("**/api/bots/scout", (route) => route.fulfill({ json: { ok: true, bot: scout } }));
  await open("/bots");
  const directory = page.getByTestId("bots-page");
  const edit = directory.getByRole("button", { name: `Edit ${name}` });
  await expect(edit).toBeInViewport();
  expect(await directory.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await edit.click();
  const dialog = page.getByTestId("bot-editor-modal");
  await expect(dialog.locator("canvas, input[type=color], [role=radiogroup]")).toHaveCount(0);
  await expect(dialog.getByTestId("bot-name-input")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(edit).toBeFocused();
  await edit.click();
  await dialog.locator("summary").filter({ hasText: "Access" }).click();
  await expect(dialog.getByLabel("Computer control")).not.toBeChecked();
  await expect(dialog.getByLabel("Web research")).toBeChecked();
  await dialog.getByLabel("calendar").check();
  await dialog.getByLabel("Web research").uncheck();
  await dialog.locator("summary").filter({ hasText: "Model and voice" }).click();
  await expect(dialog.getByTestId("bot-save-btn")).toBeInViewport();
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth && el.clientHeight <= innerHeight)).toBe(true);
  const saved = page.waitForRequest("**/api/bots/scout");
  await dialog.getByTestId("bot-save-btn").click();
  expect((await saved).postDataJSON()).toEqual({ capabilities: [], custom_mcps: ["calendar"], expected_custom_mcps: [] });
});

test("old Computer links open the owning bot and keep an older linked request reachable", async ({ page, open }) => {
  await page.route("**/api/bots", route => route.fulfill({ json: roster }));
  const sessions = Array.from({ length: 25 }, (_, index) => ({
    id: `request-${index}`, bot_id: scout.id, task: `Look up edition ${index}.`,
    status: "done", created_at: index, steps: [], agents: [], answer: "Finished.",
  }));
  await page.route("**/api/computer/sessions", route => route.fulfill({ json: { sessions } }));
  await page.route("**/api/computer/sessions/*", route =>
    route.fulfill({ json: sessions.find(s => route.request().url().endsWith("/" + s.id)) }));
  await open("/computer?session=request-1&prompt=Compare+titles");
  await expect(page).toHaveURL(/\/bots\?.*bot=scout/);
  await expect(page.getByTestId("active-bot-name")).toHaveText("Scout");
  await expect(page.getByLabel("Bot message")).toHaveValue("Compare titles");
  await expect(page.locator(".comp-turn")).toHaveCount(20);
  await expect(page.locator(".comp-turn").first()).toContainText("Look up edition 1.");
  await expect(page.locator(".comp-turn").first()).toBeInViewport();
  await expect(page.locator(".comp-turn").last()).toContainText("Look up edition 24.");
});

test("phone chat keeps Send beside attachments and preserves drafts when hiding suggestions", async ({ page, openFixture }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  // Exercise the two-row composer even on hosts where CLI discovery takes seconds.
  await page.route("**/api/providers*", route => route.fulfill({ json: { providers: [
    { id: "grok", name: "Grok", installed: true, models: [{ id: "grok-4", name: "Grok 4", default: true }] },
  ] } }));
  await openFixture("/bots?bot=taskmaster-pa");
  const chat = page.getByTestId("bots-chat-page");
  const message = chat.getByLabel("Bot message");
  await expect(chat.getByRole("button", { name: "Provider", exact: true })).toBeVisible();
  const suggestions = chat.getByRole("group", { name: "Suggested tasks" });
  await suggestions.getByRole("button").first().click();
  await expect(message).toBeFocused();
  const draft = await message.inputValue();
  expect(draft.length).toBeGreaterThan(0);
  await chat.locator("summary").filter({ hasText: "Suggested tasks" }).click();
  await expect(suggestions).toBeHidden();
  await expect(message).toHaveValue(draft);
  const send = chat.getByRole("button", { name: "Send message" });
  await expect(send).toBeEnabled();
  const attach = await chat.getByRole("button", { name: "Attach file" }).boundingBox();
  const submit = await send.boundingBox();
  expect(Math.abs(attach!.y - submit!.y)).toBeLessThan(5);
  expect(submit!.x + submit!.width).toBeLessThanOrEqual(320);
});

test("one tools panel fits a narrow phone and restores the chat draft and keyboard focus", async ({ page, open }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await open("/bots?bot=taskmaster-pa");
  const chat = page.getByTestId("bots-chat-page");
  const tools = chat.getByRole("button", { name: "Tools", exact: true });
  const message = chat.getByLabel("Bot message");
  await message.fill("Keep this draft");
  await chat.getByRole("group", { name: "Suggested tasks" }).getByRole("button").first().click();
  await expect(message).toHaveValue(/^Keep this draft\n.+/);
  await expect(chat.locator("[style*='--bot-glow']")).toHaveCount(0);
  await expect(chat.locator(".bot-avatar").first()).toBeVisible();
  await expect(chat.locator("header").getByText(/^(Memory|Canvas|Screen|Routines)$/)).toHaveCount(0);
  await tools.click();
  const picker = chat.getByRole("combobox", { name: "Bot tool" });
  await expect(picker).toBeFocused();
  await picker.selectOption("pages");
  await expect(chat.getByTestId("bot-pages-list")).toBeVisible();
  for (const selector of [".comp-chat-head", ".comp-drawer-head", ".comp-hero-wrap"]) {
    expect(await chat.locator(selector).evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  }
  await picker.press("Escape");
  await expect(tools).toBeFocused();
  await expect(message).toHaveValue(/^Keep this draft\n.+/);
  await tools.click();
  await expect(picker).toHaveValue("pages");
});

test("Taskmaster reacts to hover, keeps drag separate from chat and respects reduced motion", async ({ open, page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await open("/bots");
  const brand = page.locator(".side-brand-mark");
  await brand.hover();
  await expect(brand).not.toHaveCSS("transform", "none");

  const logo = page.getByTestId("chat-bot-taskmaster-pa").locator("canvas");
  await expect(logo).toHaveAttribute("data-bot-slot-id", /\d+/);
  if (process.env.SHOTS_DIR) await page.screenshot({ path: process.env.SHOTS_DIR + "/directory.png" });
  // The whole card is the hover box, so the logo reacts from its title too.
  await page.getByTestId("chat-bot-taskmaster-pa").locator(".bot-card-title-row").hover();
  await expect(logo).toHaveAttribute("data-bot-hovered", "true");
  await page.mouse.move(0, 0);
  await expect(logo).not.toHaveAttribute("data-bot-hovered", "true");
  await logo.hover();
  const box = (await logo.boundingBox())!;
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.78, box.y + box.height / 2, { steps: 20 });
  await page.mouse.up();
  await expect(page).toHaveURL(/\/bots$/);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await brand.hover();
  await expect(brand).toHaveCSS("transform", "none");
  await logo.click();
  await expect(page.getByTestId("active-bot-name")).toHaveText("Taskmaster");
});

test("run history searches outcomes and Inbox replies only to the selected older run", async ({ open, page }) => {
  await page.setViewportSize({ width: 360, height: 780 });
  const base = { bot_id: scout.id, bot_name: scout.name, agents: [], steps: [], step_count: 0, final_reply: "" };
  const waiting = { ...base, id: "waiting", created_at: 10, task: "Check the schedule", status: "needs_human",
    status_line: "Waiting on you: Which calendar?",
    handoff: { id: "cal", category: "clarification", reason: "Which calendar?", instructions: "Pick a calendar." } };
  const sessions = [
    { ...base, id: "finished", created_at: 30, status: "done", task: "Download the report",
      verification: { verified: true, action_count: 1, note: "Opened budget.pdf" } },
    { ...base, id: "missing", created_at: 20, status: "failed", task: "Submit ticket",
      error: "Goal unverified. Missing receipt", verification: { verified: false, note: "Missing receipt" } },
    waiting,
  ];
  await page.route("**/api/bots", route => route.fulfill({ json: roster }));
  await page.route("**/api/computer/sessions", route => route.fulfill({ json: { sessions } }));
  await page.route("**/api/computer/sessions/*", route =>
    route.fulfill({ json: sessions.find(s => route.request().url().endsWith("/" + s.id)) }));
  await page.route("**/api/computer/sessions/waiting/stream*", route =>
    route.fulfill({ contentType: "text/event-stream", body: ": keepalive\n\n" }));
  let answered = "";
  await page.route("**/api/computer/sessions/*/resume", route => {
    expect(route.request().postDataJSON().handoff_id).toBe("cal");
    answered = new URL(route.request().url()).pathname + " " + route.request().postDataJSON().note;
    return route.fulfill({ json: { ...waiting, status: "done", handoff: null } });
  });
  await open("/bots");
  await page.getByRole("link", { name: "Run history" }).click();
  const history = page.getByRole("region", { name: "Run history" });
  await expect(history.getByRole("link")).toHaveCount(3);
  await history.getByLabel("Search runs").fill("budget.pdf");
  await expect(history.getByRole("link")).toHaveCount(1);
  await expect(history.getByRole("link")).toContainText("Download the report");
  await history.getByLabel("Run status").selectOption("Unverified");
  await history.getByRole("button", { name: "Clear filters" }).click();
  await history.getByLabel("Run status").selectOption("Unverified");
  await expect(history.getByRole("link")).toContainText("Missing receipt");
  expect(await history.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.getByRole("link", { name: "1 needs you" }).click();
  const inbox = page.locator(".page.inbox");
  await expect(inbox.getByText("No decisions waiting")).toHaveCount(0);
  await inbox.getByRole("link", { name: /Which calendar/ }).click();
  const form = page.locator(".comp-handoff-card");
  await form.getByRole("textbox").fill("Work");
  await form.getByRole("button", { name: "Done" }).click();
  await expect.poll(() => answered).toBe("/api/computer/sessions/waiting/resume Work");
  await expect(form).toHaveCount(0);
});

test("T3 welcome cards use coding access, respect custom prompts and never auto-send", async ({ page, open }) => {
  const bot = {
    ...scout, name: "T3", capabilities: ["code"], greeting: "What should we check?",
    starters: ["Research & monitor", "Draft replies", "Daily briefing", "Something else"],
  };
  await page.route("**/api/bots", route => route.fulfill({ json: { ...roster, bots: [assistant, bot] } }));
  await page.route("**/api/bots/scout", route => {
    Object.assign(bot, route.request().postDataJSON());
    return route.fulfill({ json: { bot } });
  });
  await open("/bots?bot=scout");
  const cards = page.getByRole("group", { name: "Suggested tasks" });
  await cards.getByRole("button", { name: /Recent threads/ }).click();
  await expect(page.getByLabel("Bot message")).toHaveValue(/recent T3 Code threads/);
  await page.getByRole("button", { name: "Edit prompts" }).click();
  const editor = page.getByTestId("bot-editor-modal");
  await expect(editor.getByLabel("Suggested prompts")).toBeFocused();
  await editor.getByLabel("Greeting").fill("Ready for review?");
  await editor.getByLabel("Suggested prompts").fill("Review my patch\nSummarize the changes");
  await editor.getByTestId("bot-save-btn").click();
  await expect(page.getByRole("heading", { name: "Ready for review?" })).toBeVisible();
  await expect(cards.getByRole("button")).toHaveCount(2);
  await expect(cards.getByText("Review my patch")).toBeVisible();
  await expect(page.getByLabel("Bot message")).toHaveValue(/recent T3 Code threads/);
  bot.capabilities = [];
  bot.starters = [];
  await page.reload();
  await expect(cards).toBeVisible();
  await expect(cards.getByText("Recent threads")).toHaveCount(0);
});

test("a changed intervention never replays the draft into the new choices", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 700 });
  const session = {
    id: "intervention", bot_id: scout.id, bot_name: scout.name, task: "Review calendar",
    status: "needs_human", created_at: 10, agents: [], steps: [],
    handoff: { id: "takeover", category: "blocked", reason: "You have control", instructions: "", options: [] as string[] },
  };
  const replies: unknown[] = [];
  await page.route("**/api/bots", route => route.fulfill({ json: roster }));
  await page.route("**/api/computer/sessions", route => route.fulfill({ json: { sessions: [session] } }));
  await page.route("**/api/computer/sessions/intervention", route => route.fulfill({ json: session }));
  await page.route("**/api/computer/sessions/intervention/stream*", route =>
    route.fulfill({ contentType: "text/event-stream", body: ": keepalive\n\n" }));
  await page.route("**/api/computer/sessions/intervention/resume", route => {
    replies.push(route.request().postDataJSON());
    if (replies.length === 1) {
      session.handoff = { id: "pick", category: "clarification", reason: "Which calendar?", instructions: "", options: ["Work", "Home"] };
      return route.fulfill({ status: 409, json: { error: "This intervention has ended." } });
    }
    return route.fulfill({ json: { ...session, status: "done", handoff: null } });
  });
  await openFixture("/bots?bot=scout&session=intervention");
  const card = page.locator(".comp-handoff-card");
  const giveBack = card.getByRole("button", { name: "Return control to bot" });
  await expect(giveBack).toBeVisible();
  const draft = page.getByLabel("Bot message");
  await draft.fill("A separate task");
  await draft.press("Enter");
  await expect(giveBack).toBeFocused();
  expect(replies).toEqual([]);
  await giveBack.click();
  await expect(card).toContainText("Which calendar?");
  await expect(card.locator("input")).toHaveCount(0);
  await expect(draft).toHaveValue("A separate task");
  await card.getByRole("button", { name: "Work" }).click();
  await expect.poll(() => replies).toEqual([{ handoff_id: "takeover" }, { handoff_id: "pick", note: "Work" }]);
});
