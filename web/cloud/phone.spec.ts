import { expect, test, type Page } from "@playwright/test";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

type Row = Record<string, unknown>;
const now = () => Date.now() / 1000;
const bots = [
  { id: "taskmaster-pa", name: "Taskmaster", tagline: "Your main assistant" },
  { id: "tester", name: "Scout", tagline: "Checks fixtures" },
];

/** The page as the Android app holds it. `answer` stands in for the computer and `calls` keeps what it was asked. */
async function phone(page: Page, sessions: Row[], answer: Record<string, (...args: never[]) => unknown> = {}, reducedMotion: "reduce" | "no-preference" = "reduce", home = true, host: Row = {}) {
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const calls: { action: string; args: unknown[]; id?: number }[] = [];
  const state: { sessions: Row[]; online: boolean; down: boolean } = { sessions, online: true, down: false };
  await page.setViewportSize({ width: 390, height: 800 });
  await page.emulateMedia({ reducedMotion });
  await page.exposeFunction("fromPhone", async (raw: string) => {
    const { id, action, args } = JSON.parse(raw);
    calls.push({ action, args, id });
    if (!id) return;
    let value: unknown = null;
    let error: string | undefined;
    try {
      if (state.down) throw Error("Network request failed");
      value = action === "cloudWorkspace" ? { name: "Laptop", route: "direct", online: state.online, current: state.online, synced: Date.now(), seen: Date.now(), bots, sessions: state.sessions }
        : answer[action] ? await answer[action](...(args as never[])) : null;
    } catch (e) {
      error = (e as Error).message;
    }
    await page.evaluate((m) => window.tmReceive?.(m), { id, value, error });
  });
  await page.addInitScript(() => {
    window.ReactNativeWebView = { postMessage: (window as unknown as { fromPhone: (m: string) => void }).fromPhone };
  });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (/Content Security Policy/.test(m.text())) errors.push(m.text()); });
  await page.route("https://taskmaster.invalid/", (r) => r.fulfill({
    contentType: "text/html",
    body: html.replace("__TM_HOST__", () => JSON.stringify({ nativeVoice: true, active: "direct", hosts: [{ id: "direct", name: "Laptop", direct: true }], ...host })),
  }));
  await page.goto("https://taskmaster.invalid/");
  if (home) await expect(page.getByRole("button", { name: /^Chat with Scout/ })).toBeVisible();
  const of = (action: string) => calls.filter((c) => c.action === action).map((c) => c.args);
  /** Asks the computer again, as coming back to the app does. */
  const again = () => page.evaluate(() => window.dispatchEvent(new Event("pageshow")));
  /** How far the files are, as the app tells it. */
  const part = (n: number, much: number) => page.evaluate(([id, m]) => window.tmPart?.(id!, m!), [calls.filter((c) => c.action === "sendFile")[n]!.id!, much]);
  return { of, state, errors, part, again, open: () => page.getByRole("button", { name: /^Chat with Scout/ }).click() };
}
const turn = (id: string, extra: Row = {}): Row => ({ id, bot_id: "tester", bot_name: "Scout", task: "Read the news from three papers", status: "done", created_at: now() - 60, step_count: 4, origin: "user", ...extra });

test("a finished chat on a direct connection shows its words, and a lesson can be forgotten", async ({ page }) => {
  const p = await phone(page, [turn("one")], {
    getComputerSession: () => turn("one", { final_reply: "Three **big** stories today.", job: { milestones: [], learned: [{ id: "mem-1", text: "Skip the sports." }] } }),
    forgetLesson: () => ({ ok: true }),
  });
  await p.open();
  await expect(page.locator(".cloud-reply")).toContainText("Three big stories today.");
  await expect(page.locator(".cloud-reply strong")).toHaveText("big");
  await expect(page.getByText("Kept for next time: Skip the sports.")).toBeVisible();
  await page.getByRole("button", { name: "Forget" }).click();
  await expect(page.getByText(/Kept for next time/)).toHaveCount(0);
  expect(p.of("forgetLesson")).toEqual([["mem-1"]]);
  expect(p.errors).toEqual([]);
});

test("words to a bot at work are talk, once, and an older computer gets them as guidance", async ({ page }) => {
  let old = false;
  const work = turn("busy", { status: "running", job: { milestones: [] } });
  const p = await phone(page, [work], {
    talkComputerSession: () => { if (old) throw Error("unknown remote command"); return { kind: "talk", say: "I am on the second page." }; },
    steerComputerSession: () => ({ ok: true }),
  });
  await p.open();
  const box = page.getByLabel("Guidance", { exact: true });
  await box.fill("Where are you?");
  await page.getByLabel("Send guidance").click();
  await expect(page.getByText("I am on the second page.")).toBeVisible();
  expect(p.of("talkComputerSession")).toEqual([["busy", "Where are you?"]]);
  expect(p.of("steerComputerSession")).toEqual([]);
  old = true;
  await box.fill("Use the blue one");
  await page.getByLabel("Send guidance").click();
  await expect(page.getByText("Passed on.")).toBeVisible();
  expect(p.of("steerComputerSession")).toEqual([["busy", "Use the blue one", { singleAttempt: true }]]);
  expect(p.of("startComputerSession")).toEqual([]);
  expect(p.errors).toEqual([]);
});

test("good work is done again or made a routine", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Done well.", job: { milestones: [] } })], {
    startComputerSession: (req: Row) => turn("two", { task: req.task, status: "running", created_at: now() }),
    createRoutine: (r: Row) => ({ ...r, id: "r1" }),
  });
  await p.open();
  await page.getByRole("button", { name: "Make it a routine" }).click();
  const sheet = page.getByRole("dialog");
  await expect(sheet).toBeVisible();
  await sheet.locator("button.cloud-primary").click();
  await expect.poll(() => p.of("createRoutine").length).toBe(1);
  expect(JSON.stringify(p.of("createRoutine"))).toContain("Read the news from three papers");
  await expect(sheet).toHaveCount(0);
  await page.getByRole("button", { name: "Do it again" }).click();
  await expect.poll(() => p.of("startComputerSession").length).toBe(1);
  expect(p.of("startComputerSession")[0]![0]).toMatchObject({ task: "Read the news from three papers", bot_id: "tester" });
  expect(p.errors).toEqual([]);
});

test("history finds words in chats the phone does not hold", async ({ page }) => {
  const p = await phone(page, [turn("one")], {
    searchChats: () => [{ session_id: "long-ago", bot_id: "tester", by: "bot", snippet: "The boiler was serviced in May", at: now() - 9e6 }],
    listRuns: () => [],
  });
  await page.getByRole("button", { name: /History$/ }).click();
  await page.getByRole("searchbox", { name: "Search history" }).fill("boiler");
  await page.getByRole("button", { name: /The boiler was serviced/ }).click();
  await expect(page.getByRole("region", { name: "Chat with Scout" })).toBeVisible();
  expect(p.of("searchChats")).toEqual([["boiler"]]);
});

test("Android's back closes the top thing first and then has nothing to close", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Done.", job: { milestones: [] } })]);
  const depth = () => p.of("depth").at(-1)?.[0];
  await p.open();
  await page.getByRole("button", { name: "Chat options" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect.poll(depth).toBe(2);
  const back = () => page.evaluate(() => window.tmBack?.());
  await back();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Chat with Scout" })).toBeVisible();
  await back();
  await expect(page.getByRole("heading", { name: "Bots", level: 1 })).toBeVisible();
  await expect.poll(depth).toBe(0);
});

test("a long chat shows its newest turns, and the rest on a tap", async ({ page }) => {
  const many = Array.from({ length: 30 }, (_, i) => turn("t" + i, { task: "Question " + i, final_reply: "Answer " + i, job: { milestones: [] }, created_at: now() - 3000 + i * 10, parent_session_id: i ? "t" + (i - 1) : undefined }));
  const p = await phone(page, many.reverse());
  await p.open();
  await expect(page.locator(".cloud-turn")).toHaveCount(8);
  await expect(page.getByText("Answer 29", { exact: true })).toBeInViewport();
  await page.getByRole("button", { name: "22 earlier" }).click();
  await expect(page.locator(".cloud-turn")).toHaveCount(30);
  expect(p.errors).toEqual([]);
});

test("the desktop's pictures are let go of as new ones come", async ({ page }) => {
  const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
  await page.addInitScript(() => {
    const w = window as unknown as { held: Set<string> };
    w.held = new Set();
    const [make, drop] = [URL.createObjectURL, URL.revokeObjectURL];
    URL.createObjectURL = (b) => { const u = make.call(URL, b); w.held.add(u); return u; };
    URL.revokeObjectURL = (u) => { w.held.delete(u); drop.call(URL, u); };
  });
  const held = () => page.evaluate(() => (window as unknown as { held: Set<string> }).held.size);
  const p = await phone(page, [turn("busy", { status: "running", job: { milestones: [] } })], {
    captureComputerScreen: () => ({ direct: true, mime: "image/png", hash: "one", data: png }),
    getDexterStatus: () => ({ installed: true, running: true }),
  });
  await p.open();
  await page.getByLabel("Watch desktop").click();
  await page.getByLabel(/Live stream/).check();
  await expect.poll(() => p.of("watchDesktop").length).toBe(1);
  const id = p.of("watchDesktop")[0]![0] as number;
  for (let i = 0; i < 30; i++) await page.evaluate(([id, data]) => window.tmReceive?.({ id: id as number, value: { mime: "image/png", data } }), [id, png]);
  await expect(page.getByAltText("Computer desktop")).toBeVisible();
  await expect.poll(held).toBeLessThanOrEqual(2);
  await page.getByText("Close screen").click();
  await expect.poll(held).toBe(0);
  expect(p.errors).toEqual([]);
});

test("words written while the computer is away go out once when it is back", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Done.", job: { milestones: [] } })], {
    startComputerSession: (req: Row) => turn("two", { task: req.task, status: "running", created_at: now(), job: { milestones: [] } }),
  });
  p.state.online = false;
  await p.again();
  await expect(page.getByText(/Laptop is offline/)).toBeVisible();
  await p.open();
  const box = page.getByLabel("Task", { exact: true });
  await box.fill("Book the table");
  await page.getByLabel("Send when your computer is back").click();
  await box.fill("For four people");
  await page.getByLabel("Send when your computer is back").click();
  await expect(page.locator(".ph-queued")).toHaveCount(1);
  expect(p.of("startComputerSession")).toEqual([]);
  // They outlast the app being closed.
  await page.reload();
  await expect(page.getByText("Goes out when your computer is back")).toBeVisible();
  p.state.online = true;
  await p.again();
  await expect.poll(() => p.of("startComputerSession").length).toBe(1);
  expect(p.of("startComputerSession")[0]![0]).toMatchObject({ task: "Book the table\n\nFor four people", bot_id: "tester", parent_session_id: "one" });
  await expect(page.getByText("Goes out when your computer is back")).toHaveCount(0);
  await p.again();
  await page.waitForTimeout(300);
  expect(p.of("startComputerSession").length).toBe(1);
  expect(p.errors).toEqual([]);
});

test("the last chats can be read with no connection, and one lost answer is not called a failure", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "The train leaves at nine.", job: { milestones: [] } })]);
  p.state.down = true;
  await p.again();
  await expect(page.getByText("Reconnecting…")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  p.state.down = false;
  await expect(page.getByText("Reconnecting…")).toHaveCount(0, { timeout: 4000 });
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  p.state.down = true;
  await page.reload();
  await p.open();
  await expect(page.getByText("The train leaves at nine.")).toBeVisible();
  await expect(page.getByRole("alert")).toBeVisible({ timeout: 6000 });
  await expect(page.getByText("The train leaves at nine.")).toBeVisible();
});

test("an answer nobody has seen is marked, said once, and opens on a tap", async ({ page }) => {
  const work = turn("one", { status: "running", job: { milestones: [] } });
  const p = await phone(page, [work]);
  const row = page.locator(".ph-row", { hasText: "Scout" });
  await expect(row).not.toHaveAttribute("data-new");
  p.state.sessions = [turn("one", { final_reply: "All read.", job: { milestones: [] } })];
  await p.again();
  await expect(row).toHaveAttribute("data-new");
  await page.getByRole("status").filter({ hasText: "Scout is done" }).click();
  await expect(page.getByText("All read.")).toBeVisible();
  await page.getByLabel("All bots").click();
  await expect(row).not.toHaveAttribute("data-new");
  expect(p.errors).toEqual([]);
});

test("something shared from another app goes to the bot that is chosen", async ({ page }) => {
  const p = await phone(page, [], { startComputerSession: (req: Row) => turn("two", { task: req.task, status: "running", created_at: now() }) });
  await page.evaluate(() => window.tmShare?.({ text: "https://example.com/flat", files: [{ id: "doc-1", name: "flat.jpg" }] }));
  const sheet = page.getByRole("dialog", { name: "Send to" });
  await expect(sheet).toContainText("flat.jpg");
  await sheet.getByRole("button", { name: /Scout/ }).click();
  await expect(sheet).toHaveCount(0);
  await expect(page.getByLabel("Task", { exact: true })).toHaveValue("https://example.com/flat");
  await page.getByLabel("Send task").click();
  await expect.poll(() => p.of("startComputerSession").length).toBe(1);
  expect(p.of("startComputerSession")[0]![0]).toMatchObject({ bot_id: "tester", task: "https://example.com/flat", attachments: ["doc-1"] });
  expect(p.errors).toEqual([]);
});

test("a notification opens the bot's latest chat, and running words come from the turn itself", async ({ page }) => {
  const p = await phone(page, [turn("new", { status: "running", created_at: now(), job: { milestones: [] } }), turn("old", { task: "An older thing to do", final_reply: "Old.", job: { milestones: [] } })]);
  await page.evaluate(() => window.tmOpenSession?.({ bot: "tester" }));
  await expect(page.getByRole("region", { name: "Chat with Scout" })).toBeVisible();
  await expect.poll(() => p.of("subscribe").at(-1)?.[2]).toBe("new");
  const id = p.of("subscribe").at(-1)![1] as number;
  const say = (text: string) => page.evaluate(([id, text]) => window.tmReceive?.({ id: id as number, value: { bot_id: "tester", session_id: "new", role: "assistant", message_key: "new:reply", via: "local-stream", text } }), [id, text] as const);
  await say("Reading the first");
  await expect(page.locator(".cloud-reply")).toContainText("Reading the first");
  await say("");
  await expect(page.locator(".cloud-reply")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Check progress" })).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("the islands stop drawing while the app is in the background", async ({ page }) => {
  test.setTimeout(45000);
  await page.addInitScript(() => {
    localStorage.setItem("taskmaster.next.world", "on");
    const real = WebGL2RenderingContext.prototype.drawElements;
    const count = window as unknown as { drawn: number };
    count.drawn = 0;
    WebGL2RenderingContext.prototype.drawElements = function (...a) { count.drawn++; return real.apply(this, a); };
  });
  const p = await phone(page, [], {}, "no-preference");
  const drawn = () => page.evaluate(() => (window as unknown as { drawn: number }).drawn);
  const drawsMore = async () => { const was = await drawn(); await expect.poll(drawn, { timeout: 12000 }).toBeGreaterThan(was); };
  await expect(page.locator(".ph-stage canvas.is-warm")).toBeVisible({ timeout: 12000 });
  await drawsMore();
  // The stills for the list are taken once, on their own.
  await page.waitForFunction(() => localStorage.getItem("taskmaster.stills.phone.3"), null, { timeout: 15000 });
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  const was = await drawn();
  await page.waitForTimeout(700);
  expect(await drawn()).toBe(was);
  await p.again();
  await drawsMore();
  expect(p.errors).toEqual([]);
});

test("AFK Mode is switched in the chat, and what the bot did alone can be read there", async ({ page }) => {
  let refuse = "";
  const at = now();
  const job = {
    milestones: [{ seq: 1, ts: at - 30, text: "Went on while you were away: Post it now? Yes.", kind: "step" }],
    asides: [{ ts: at - 40, question: "Where are you?", answer: "Halfway." }], steers: [],
    said: [{ ts: at - 50, text: "Found all three papers." }, { ts: at - 20, text: "Posting it **now**." }],
    goal: { met: false, note: "The third post was refused" },
  };
  const p = await phone(page, [turn("one", { final_reply: "Two are posted.", job })], {
    setAfk: () => { if (refuse) throw Error(refuse); return null; },
  });
  await p.open();
  await expect(page.locator(".ph-between")).toHaveText(/Found all three papers.*Where are you\?Halfway\..*Posting it now/s);
  await expect(page.getByText("It says the goal is not reached: The third post was refused")).toBeVisible();
  await page.getByText("Decided one thing without you").click();
  await expect(page.getByText("Post it now? Yes.")).toBeVisible();

  const moon = page.getByRole("button", { name: "AFK Mode" });
  await expect(moon).toHaveAttribute("aria-pressed", "false");
  await moon.click();
  await expect(moon).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("It only asks about payments and secrets.")).toBeVisible();
  await expect(page.getByPlaceholder("What should be done?")).toBeVisible();
  refuse = "unknown remote command";
  await moon.click();
  await expect(page.getByText("Update Taskmaster on your computer to use AFK Mode.")).toBeVisible();
  await expect(moon).toHaveAttribute("aria-pressed", "true");
  expect(p.of("setAfk")).toEqual([["tester", true], ["tester", false]]);
  expect(p.errors).toEqual([]);
});

test("notifications are set on the phone, and a refusal is said", async ({ page }) => {
  let state: Row | null = { on: false, said: true, allowed: false, battery: false, reach: true };
  let refuse = true;
  const p = await phone(page, [turn("one")], {
    noticeState: () => state,
    changeNotices: (next: Row) => {
      if (refuse) throw Error("Allow notifications for Taskmaster in your phone’s settings.");
      return (state = { ...state, allowed: true, ...next });
    },
  });
  const show = async () => {
    await page.getByRole("button", { name: /^Connections/ }).click();
    await page.getByRole("button", { name: /^Notifications/ }).click();
  };
  await show();
  const on = page.getByRole("switch", { name: /Tell me about my bots/ });
  const said = page.getByRole("switch", { name: /Progress messages too/ });
  await expect(on).toHaveAttribute("aria-checked", "false");
  await expect(said).toBeDisabled();
  await on.click();
  await expect(page.getByRole("alert")).toContainText("Allow notifications");
  await expect(on).toHaveAttribute("aria-checked", "false");
  refuse = false;
  await on.click();
  await expect(on).toHaveAttribute("aria-checked", "true");
  await expect(said).toHaveAttribute("aria-checked", "true");
  await said.click();
  await expect(said).toHaveAttribute("aria-checked", "false");
  await page.getByRole("button", { name: /Let them come on time/ }).click();
  expect(p.of("changeNotices")).toEqual([[{ on: true }], [{ on: true }], [{ said: false }]]);
  expect(p.of("askBattery")).toHaveLength(1);
  // An iPhone has no such service and keeps the older way.
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  state = null;
  await show();
  await expect.poll(() => p.of("alerts").length).toBe(1);
  expect(p.errors).toEqual([]);
});

test("a notification tapped before the page is ready still opens its chat", async ({ page }) => {
  await page.addInitScript(() => { window.tmLeft = { open: { bot: "tester", session: "one", nonce: 1 } }; });
  const p = await phone(page, [turn("one", { final_reply: "All posted.", job: { milestones: [] } })], {}, "reduce", false);
  await expect(page.getByRole("region", { name: "Chat with Scout" })).toBeVisible();
  await expect(page.getByText("All posted.")).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("all islands are seen at once, and a touch on one goes there", async ({ page }) => {
  test.setTimeout(45000);
  await page.addInitScript(() => localStorage.setItem("taskmaster.next.world", "on"));
  const p = await phone(page, [turn("one")], {}, "no-preference");
  await expect(page.locator(".ph-stage canvas.is-warm")).toBeVisible({ timeout: 12000 });
  const name = page.locator(".ph-front-name strong");
  await expect(name).toHaveText("Taskmaster");
  // An arrow and a swipe go to the next one.
  await page.getByRole("button", { name: "The next island" }).click();
  await expect(name).toHaveText("Scout");
  const stage = (await page.locator(".ph-stage").boundingBox())!;
  await page.mouse.move(stage.x + 120, stage.y + 90);
  await page.mouse.down();
  await page.mouse.move(stage.x + 300, stage.y + 92, { steps: 6 });
  await page.mouse.up();
  await expect(name).toHaveText("Taskmaster");
  await page.getByRole("button", { name: "All islands" }).click();
  await expect(page.getByRole("region", { name: "All islands" })).toBeVisible();
  await expect(page.locator(".ph-map-names button")).toHaveCount(2);
  // Every name stands inside the screen, and no two on the same place.
  const boxes = async () => (await page.locator(".ph-map-names button").evaluateAll((els) => els.map((e) => { const b = e.getBoundingClientRect(); return [b.left, b.top, b.right, b.bottom]; })));
  await expect.poll(async () => (await boxes()).every(([l, t, r, b]) => l! >= 0 && t! > 90 && r! <= 390 && b! <= 800)).toBe(true);
  // Android's back closes it, and nothing else.
  await page.evaluate(() => window.tmBack?.());
  await expect(page.getByRole("region", { name: "The bot in front" })).toBeVisible();
  await page.getByRole("button", { name: "All islands" }).click();
  // On the island itself, a little above its name.
  const label = page.getByRole("button", { name: "Go to Scout" });
  let was = "";
  await expect.poll(async () => { const now = JSON.stringify(await label.boundingBox()); const same = now === was; was = now; return same; }, { intervals: [400], timeout: 20_000 }).toBe(true);
  const at = (await label.boundingBox())!;
  await page.mouse.click(at.x + at.width / 2, at.y - 34);
  await expect(name).toHaveText("Scout");
  await expect(page.getByRole("heading", { name: "Bots", level: 1 })).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("the screen that is shown is this bot's, and an error is said in plain words", async ({ page }) => {
  let said = "This bot's computer is off. It starts when the bot needs it.";
  const p = await phone(page, [turn("busy", { status: "running", job: { milestones: [] } })], {
    captureComputerScreen: () => { throw Error(said); },
  });
  await p.open();
  await page.getByLabel("Watch desktop").click();
  await expect(page.getByText(/It wakes by itself as soon as the bot needs it/)).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(p.of("captureComputerScreen")[0]).toEqual(["desktop", null, "busy"]);
  said = "grim: 3f2a-77 compositor doesn't support wlr-screencopy";
  await expect(page.getByRole("alert")).toContainText("Trying again", { timeout: 9000 });
  await expect(page.getByText(said)).toBeHidden();
  await page.getByText("What the computer said").click();
  await expect(page.getByText(said)).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("computers are removed from the phone one by one or all together", async ({ page }) => {
  const p = await phone(page, [turn("one")], {}, "reduce", true, { forgets: true, hosts: [{ id: "direct", name: "Laptop", direct: true }, { id: "old", name: "Old laptop", cloud: true }] });
  await page.getByRole("button", { name: /^Connections/ }).click();
  await page.getByRole("button", { name: "Remove Old laptop" }).click();
  await page.getByRole("button", { name: "Remove all 2 computers" }).click();
  await expect.poll(() => p.of("forget")).toEqual([["old"], ["all"]]);
  expect(p.errors).toEqual([]);
});

test("a reply can be reported with a reason, and only when the app takes reports", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Something odd.", job: { milestones: [] } })], { report: () => "sent" }, "reduce", true, { reports: true });
  await p.open();
  await page.getByRole("button", { name: "Report" }).click();
  const sheet = page.getByRole("dialog", { name: "Report this reply" });
  await expect(sheet.getByRole("button", { name: "Send report" })).toBeDisabled();
  await sheet.getByLabel("False or misleading").check();
  await sheet.getByRole("button", { name: "Send report" }).click();
  await expect(sheet.getByText("Thank you. The report was sent.")).toBeVisible();
  expect(p.of("report")).toEqual([[{ reason: "False or misleading", note: "", text: "Something odd." }]]);
  expect(p.errors).toEqual([]);
});

test("an open question stays above the composer, however long the chat grows", async ({ page }) => {
  const asks = turn("ask", { status: "needs_human", created_at: now() - 900, final_reply: "A long reply.\n\n".repeat(60),
    handoff: { id: "h1", category: "decision", reason: "Which green should the buttons have?", instructions: "Both read well. ".repeat(60), options: ["Fern", "Sage"] } });
  const later = turn("later", { task: "And the weather?", final_reply: "Sunny.\n\n".repeat(60) });
  const p = await phone(page, [later, asks], {
    resumeComputerSession: () => { p.state.sessions = [later, turn("ask", { created_at: now() - 900, final_reply: "Fern it is." })]; return {}; },
  });
  await p.open();
  const block = page.getByRole("group", { name: /^Needs your help/ });
  await expect(block).toHaveCount(1);
  await expect(page.locator(".ph-dock").getByText("Which green should the buttons have?")).toBeInViewport();
  const seen = async () => {
    const dock = (await page.locator(".ph-dock").boundingBox())!;
    const composer = (await page.locator(".cloud-composer").boundingBox())!;
    expect(dock.y + dock.height).toBeLessThanOrEqual(composer.y + 1);
    expect(composer.y + composer.height).toBeLessThanOrEqual(801);
    expect(dock.height).toBeLessThan(380);
    return dock.y;
  };
  const before = await seen();
  await expect(block.getByRole("button", { name: "Sage" })).toBeInViewport({ ratio: 1 });
  await page.locator(".ph-scroll").evaluate((el) => el.scrollTo(0, 0));
  expect(Math.abs((await seen()) - before)).toBeLessThan(2);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/dock.png" : "test-results/dock.png" });
  await block.getByRole("button", { name: "Fern" }).click();
  expect(p.of("resumeComputerSession")).toEqual([["ask", "Fern", "h1"]]);
  await p.again();
  await expect(block).toHaveCount(0);
  expect(p.errors).toEqual([]);
});

test("calls are off at first, need the app's help, and can be tried", async ({ page }) => {
  let state: Row = { on: true, said: true, calls: false, allowed: true, battery: true, fullScreen: false, reach: true };
  let mic = false;
  const p = await phone(page, [turn("one")], {
    noticeState: () => state,
    changeNotices: (next: Row) => {
      if (next.calls && !mic) throw Error("A call needs the microphone. Allow it for Taskmaster in your phone’s settings.");
      return (state = { ...state, ...next });
    },
    tryCall: () => null,
  });
  await page.getByRole("button", { name: /^Connections/ }).click();
  await page.getByRole("button", { name: /^Notifications/ }).click();
  const calls = page.getByRole("switch", { name: /Bots may call me/ });
  await expect(calls).toHaveAttribute("aria-checked", "false");
  await expect(page.getByRole("button", { name: /Try a call/ })).toHaveCount(0);
  await calls.click();
  await expect(page.getByRole("alert")).toContainText("needs the microphone");
  await expect(calls).toHaveAttribute("aria-checked", "false");
  mic = true;
  await calls.click();
  await expect(calls).toHaveAttribute("aria-checked", "true");
  await expect(page.getByText(/Payments, sign-ins and secrets are never settled/)).toBeVisible();
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/calls.png" : "test-results/calls.png" });
  await page.getByRole("button", { name: /Show calls on the locked screen/ }).click();
  await page.getByRole("button", { name: /Try a call/ }).click();
  expect(p.of("askFullScreen")).toHaveLength(1);
  expect((p.of("tryCall")[0]![0] as Row).host).toBe("direct");
  // An app that cannot ring says nothing about it.
  state = { on: true, said: true, allowed: true, battery: true, reach: true };
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: /^Connections/ }).click();
  await page.getByRole("button", { name: /^Notifications/ }).click();
  await expect(page.getByRole("switch", { name: /Tell me about my bots/ })).toBeVisible();
  await expect(calls).toHaveCount(0);
  expect(p.errors).toEqual([]);
});

test("the phone gets each bot's face once, for notifications and calls", async ({ page }) => {
  const p = await phone(page, [turn("one")], { keepFaces: () => null }, "reduce", true, { faces: true });
  await expect.poll(() => p.of("keepFaces").length, { timeout: 15000 }).toBe(2);
  const faces = p.of("keepFaces").map((args) => (args[0] as Row[])[0]!);
  expect(faces.map((f) => f.bot).sort()).toEqual(["taskmaster-pa", "tester"]);
  for (const f of faces) {
    expect(f.colour).toMatch(/^#[0-9a-f]{6}$/i);
    expect(f.picture).toMatch(/^data:image\/png;base64,.{800,}/);
    expect((f.picture as string).length).toBeLessThan(2_000_000);
    // Sharp where it fills the call screen.
    const [w, h] = [16, 20].map((at) => Buffer.from((f.picture as string).split(",")[1]!, "base64").readUInt32BE(at));
    expect([w, h]).toEqual([640, 640]);
  }
  if (process.env.TM_SHOTS) for (const f of faces) writeFileSync(process.env.TM_SHOTS + "/face-" + f.bot + ".png", Buffer.from((f.picture as string).split(",")[1]!, "base64"));
  await page.reload();
  await expect(page.getByRole("button", { name: /^Chat with Scout/ })).toBeVisible();
  await page.waitForTimeout(500);
  expect(p.of("keepFaces")).toHaveLength(2);
  expect(p.errors).toEqual([]);
});

test("the app can be asked for a new version, and shows how it arrives or why not", async ({ page }) => {
  let state: Row = { version: "2.15.0", phase: "idle" };
  const p = await phone(page, [turn("one")], {
    updateState: () => state,
    checkUpdate: () => (state = { ...state, phase: "failed", problem: "The download broke off. Check that your computer is on." }),
    installUpdate: () => (state = { ...state, phase: "installing" }),
  }, "reduce", true, { updates: true });
  await page.getByRole("button", { name: /^Connections/ }).click();
  const check = page.getByRole("button", { name: "Check for updates" });
  await expect(check).toContainText("Taskmaster 2.15.0");
  await check.click();
  await expect(check).toContainText("The download broke off");
  await expect(check).toContainText("Try again");
  state = { version: "2.15.0", phase: "fetching", next: "2.15.1", got: 27_000_000, size: 54_000_000 };
  await page.reload();
  await page.getByRole("button", { name: /^Connections/ }).click();
  await expect(check).toContainText("Getting 2.15.1: 27 of 54 MB");
  await check.scrollIntoViewIfNeeded();
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/version.png" : "test-results/version.png" });
  state = { version: "2.15.0", phase: "ready", next: "2.15.1" };
  await page.getByRole("button", { name: "Install 2.15.1" }).click();
  await expect(page.getByText("Installing. The app closes when it’s done.")).toBeVisible();
  expect(p.of("installUpdate")).toHaveLength(1);
  expect(p.errors).toEqual([]);
});

const PHOTO = { name: "garden.png", mimeType: "image/png", buffer: Buffer.from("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", "base64") };
const PAPER = { name: "plan.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.4 plan") };

test("files go to the computer side by side, show how far they are, and the words wait for them", async ({ page }) => {
  const free: Record<string, (id: string | Error) => void> = {};
  const p = await phone(page, [turn("one")], {
    sendFile: (name: string) => new Promise((ok, no) => { free[name] = (id) => (typeof id === "string" ? ok({ id, title: name }) : no(id)); }),
    startComputerSession: (req: Row) => turn("two", { task: req.task, status: "running", created_at: now() }),
  }, "no-preference");
  await p.open();
  await page.locator(".ph-attach input").setInputFiles([PHOTO, PAPER]);
  // Both are under way at once, and the slow one holds up nobody.
  await expect.poll(() => p.of("sendFile").length).toBe(2);
  const tiles = page.locator(".cloud-composer .ph-tile");
  await expect(tiles).toHaveCount(2);
  const names = p.of("sendFile").map((a) => String(a[0]));
  await p.part(names.indexOf("garden.png"), 0.42);
  await expect(page.getByRole("progressbar", { name: "Sending garden.png" })).toHaveAttribute("aria-valuenow", "42");
  await page.waitForTimeout(400);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/files.png" : "test-results/files.png" });
  await page.getByLabel("Task", { exact: true }).fill("Plan the garden");
  await page.getByLabel("Send task").click();
  await expect(page.locator(".is-sending")).toContainText("Plan the garden");
  await expect(page.locator(".is-sending .ph-tile")).toHaveCount(2);
  expect(p.of("startComputerSession")).toEqual([]);
  free["garden.png"]!("doc-1");
  await expect(page.locator(".is-sending .ph-tile[data-state=there]")).toHaveCount(1);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/files-sending.png" : "test-results/files-sending.png" });
  expect(p.of("startComputerSession")).toEqual([]);
  free["plan.pdf"]!("doc-2");
  await expect.poll(() => p.of("startComputerSession").length).toBe(1);
  expect(p.of("startComputerSession")[0]![0]).toMatchObject({ task: "Plan the garden", attachments: ["doc-1", "doc-2"] });
  await expect(page.locator(".ph-tile")).toHaveCount(0);
  expect(p.errors).toEqual([]);
});

test("a file that is too big says so and is not offered again", async ({ page }) => {
  const p = await phone(page, [turn("one")]);
  await p.open();
  await page.locator(".ph-attach input").setInputFiles([{ name: "film.pdf", mimeType: "application/pdf", buffer: Buffer.alloc(8 * 1024 * 1024 + 1) }]);
  await expect(page.locator(".ph-files [role=alert]")).toContainText("over 8 MB");
  await expect(page.locator(".ph-tile-name")).toHaveText("Too big");
  await expect(page.getByRole("button", { name: "Send film.pdf again" })).toHaveCount(0);
  await page.getByRole("button", { name: "Remove film.pdf" }).click();
  await expect(page.locator(".ph-tile")).toHaveCount(0);
  expect(p.of("sendFile")).toEqual([]);
});

test("a file that could not be sent says so, keeps the words, and goes again on a tap", async ({ page }) => {
  let broken = true;
  const p = await phone(page, [turn("one")], {
    sendFile: () => { if (broken) throw Error("The connection broke on the way. Try again."); return { id: "doc-9", title: "plan.pdf" }; },
    startComputerSession: (req: Row) => turn("two", { task: req.task, status: "running", created_at: now() }),
  });
  await p.open();
  await page.locator(".ph-attach input").setInputFiles([PAPER]);
  await expect(page.locator(".ph-files [role=alert]")).toContainText("The connection broke");
  await page.getByLabel("Task", { exact: true }).fill("Read this");
  await page.getByLabel("Send task").click();
  await expect(page.locator(".cloud-chat-error")).toContainText("One file didn’t get through");
  await expect(page.getByLabel("Task", { exact: true })).toHaveValue("Read this");
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/files-failed.png" : "test-results/files-failed.png" });
  expect(p.of("startComputerSession")).toEqual([]);
  broken = false;
  await page.getByRole("button", { name: "Send plan.pdf again" }).click();
  await expect(page.locator(".ph-tile[data-state=there]")).toHaveCount(1);
  await page.getByLabel("Send task").click();
  await expect.poll(() => p.of("startComputerSession").length).toBe(1);
  expect(p.of("startComputerSession")[0]![0]).toMatchObject({ task: "Read this", attachments: ["doc-9"] });
  expect(p.errors).toEqual([]);
});

test("the app asks for all it needs as it opens, in one go, and not again after not now", async ({ page }) => {
  let setup = ["notify", "mic", "calls", "screen", "battery", "maker"];
  let ask = true;
  const state = () => ({ on: true, said: true, calls: !setup.includes("calls"), allowed: true, battery: false, fullScreen: false, reach: true, maker: "Xiaomi", setup, ask });
  const p = await phone(page, [turn("one")], {
    noticeState: state,
    setUp: (step: string) => {
      if (step === "later" || step === "done") ask = false;
      // The person refuses the battery the first time.
      else if (step !== "battery" || p.of("setUp").filter((a) => a[0] === "battery").length > 1) setup = setup.filter((s) => s !== step);
      return state();
    },
    tryCall: () => null,
  }, "reduce", false);
  const sheet = page.getByRole("dialog", { name: "Let your bots reach you" });
  await expect(sheet).toBeVisible();
  await expect(sheet.locator("li")).toHaveCount(6);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/setup.png" : "test-results/setup.png" });
  await sheet.getByRole("button", { name: "Allow all of it" }).click();
  await expect(sheet.locator("li[data-state=missing]")).toContainText("Work in the background");
  await expect(sheet.locator("li[data-state=done]")).toHaveCount(5);
  expect(p.of("setUp").map((a) => a[0])).toEqual(["notify", "mic", "calls", "screen", "battery", "maker", "done"]);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/setup-missing.png" : "test-results/setup-missing.png" });
  await sheet.getByRole("button", { name: "Ask again" }).click();
  await expect(page.getByRole("dialog", { name: "All set" })).toBeVisible();
  await page.getByRole("button", { name: "Try a call" }).click();
  expect(p.of("tryCall")).toHaveLength(1);
  await page.screenshot({ path: process.env.TM_SHOTS ? process.env.TM_SHOTS + "/setup-done.png" : "test-results/setup-done.png" });
  await page.getByRole("dialog").getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await p.again();
  await page.waitForTimeout(300);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(p.errors).toEqual([]);
});

test("Talk opens with the bot in front, by its name", async ({ page }) => {
  const p = await phone(page, [turn("one")]);
  await p.open();
  await page.getByRole("button", { name: "Talk to Scout" }).click();
  await expect.poll(() => p.of("voice")).toEqual([["tester", "Scout"]]);
});

const FILM = process.env.PHONE_FILM;
const still = async (page: Page, name: string) => void (FILM && await page.screenshot({ path: `${FILM}/${name}.png` }));
const shiftOf = (page: Page, css: string) => page.locator(css).evaluate((el) => { const m = new DOMMatrixReadOnly(getComputedStyle(el).transform); return { x: m.m41, y: m.m42, s: m.m11 }; });

test("the dock's drop is slid under the finger, ticks at every screen and lands where a throw takes it", async ({ page }) => {
  const p = await phone(page, [turn("one"), turn("two", { bot_id: "taskmaster-pa", bot_name: "Taskmaster" })], { listRuns: () => [], listRoutines: () => [] }, "no-preference");
  const dock = (await page.locator(".cloud-nav").boundingBox())!;
  const [one, y] = [(dock.width - 10) / 4, dock.y + 34];
  const x = (n: number) => dock.x + 5 + one * (n + 0.5);
  await page.mouse.move(x(0), y);
  await page.mouse.down();
  await page.mouse.move(x(0) + 10, y);
  await page.mouse.move(x(0) + 10 + one * 1.4, y, { steps: 6 });
  expect((await shiftOf(page, ".cloud-drop")).x).toBeCloseTo(one * 1.4, 0);
  await still(page, "dock-held");
  await page.mouse.move(x(0) + 10 + one * 2, y, { steps: 4 });
  await page.waitForTimeout(90);
  await page.mouse.up();
  await still(page, "dock-page");
  await expect(page.getByRole("button", { name: /History$/ })).toHaveAttribute("aria-current", "page");
  await expect.poll(async () => (await shiftOf(page, ".cloud-drop")).x).toBeCloseTo(one * 2, 0);
  expect(p.of("haptic").filter(([k]) => k === "tick")).toHaveLength(2);
  // Past the last screen it gives way less and less, and comes back.
  await page.mouse.move(x(2), y);
  await page.mouse.down();
  await page.mouse.move(x(2) + 300, y, { steps: 5 });
  const over = (await shiftOf(page, ".cloud-drop")).x - one * 3;
  expect(over).toBeGreaterThan(5);
  expect(over).toBeLessThan(70);
  await page.waitForTimeout(90);
  await page.mouse.up();
  await expect(page.getByRole("button", { name: /Routines$/ })).toHaveAttribute("aria-current", "page");
  // A plain tap still works.
  await page.getByRole("button", { name: /Bots$/ }).click();
  await expect.poll(async () => (await shiftOf(page, ".cloud-drop")).x).toBeCloseTo(0, 0);
  expect(p.errors).toEqual([]);
});

test("a chat is pulled down by its head, comes back from a small pull and closes from a long one", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Three big stories.", job: { milestones: [] } })], {}, "no-preference");
  await p.open();
  const chat = page.getByRole("region", { name: "Chat with Scout" });
  const name = (await chat.getByRole("heading", { name: "Scout" }).boundingBox())!;
  const [x, y] = [name.x + 30, name.y + 10];
  await page.waitForTimeout(600);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + 10);
  await page.mouse.move(x, y + 90, { steps: 5 });
  expect((await shiftOf(page, ".ph-talk")).y).toBeCloseTo(80, 0);
  await page.waitForTimeout(90);
  await page.mouse.up();
  await expect.poll(async () => Math.abs((await shiftOf(page, ".ph-talk")).y)).toBeLessThan(0.5);
  await expect(chat).toBeVisible();
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + 10);
  await page.mouse.move(x, y + 250, { steps: 6 });
  await still(page, "pull-held");
  await page.waitForTimeout(90);
  await page.mouse.up();
  await still(page, "pull-gone");
  await expect(chat).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Chat with Scout/ })).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("the app steps back behind a sheet, follows the finger, and is whole again after it", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Done.", job: { milestones: [] } })], {}, "no-preference");
  await p.open();
  const app = () => shiftOf(page, ".cloud-app");
  await page.getByRole("button", { name: "Chat options" }).click();
  const sheet = page.getByRole("dialog");
  await expect.poll(async () => (await app()).s).toBeCloseTo(0.94, 2);
  await still(page, "sheet-open");
  const head = (await sheet.locator(".sheet-grip").boundingBox())!;
  const at = [head.x + head.width / 2, head.y + head.height / 2] as const;
  await page.mouse.move(...at);
  await page.mouse.down();
  await page.mouse.move(at[0], at[1] + 60, { steps: 5 });
  const s = (await app()).s;
  expect(s).toBeGreaterThan(0.945);
  expect(s).toBeLessThan(0.995);
  await still(page, "sheet-held");
  await page.waitForTimeout(90);
  await page.mouse.up();
  await expect.poll(async () => (await app()).s).toBeCloseTo(0.94, 2);
  await sheet.getByRole("button", { name: "Close" }).click();
  await expect(sheet).toHaveCount(0);
  await expect.poll(() => page.locator(".cloud-app").evaluate((el) => (el as HTMLElement).style.transform + (el as HTMLElement).style.borderRadius)).toBe("");
  expect(p.errors).toEqual([]);
});

test("what was written flies from the box into the chat, and leaves nothing behind", async ({ page }) => {
  const p = await phone(page, [turn("one", { final_reply: "Done.", job: { milestones: [] } })], {
    startComputerSession: async (req: Row) => { await new Promise((r) => setTimeout(r, 250)); return turn("two", { task: req.task, status: "running", created_at: now(), job: { milestones: [] } }); },
  }, "no-preference");
  await p.open();
  await page.getByLabel("Task", { exact: true }).fill("Find a table for four on Friday");
  await page.waitForTimeout(500);
  await page.getByLabel("Send task").click();
  await expect(page.locator("[data-flying]")).toHaveCount(1);
  await still(page, "send-fly");
  await expect(page.locator("[data-flying]")).toHaveCount(0);
  const mine = page.locator(".cloud-msg-user", { hasText: "Find a table for four on Friday" });
  await expect(mine).toHaveCount(1);
  await expect(mine).toHaveCSS("opacity", "1");
  expect(p.errors).toEqual([]);
});

test("a flick sends the short word at the top away", async ({ page }) => {
  const p = await phone(page, [turn("one", { status: "running", job: { milestones: [] } })], {}, "no-preference");
  p.state.sessions = [turn("one", { status: "done", finished_at: now(), final_reply: "Done.", job: { milestones: [] } })];
  await p.again();
  const word = page.getByRole("status").filter({ hasText: "Scout is done" });
  await expect(word).toBeVisible();
  await page.waitForTimeout(500);
  await still(page, "toast");
  const b = (await word.boundingBox())!;
  await page.mouse.move(b.x + 60, b.y + 20);
  await page.mouse.down();
  await page.mouse.move(b.x + 60, b.y - 45, { steps: 5 });
  await page.mouse.up();
  await expect(word).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Chat with Scout" })).toHaveCount(0);
  expect(p.errors).toEqual([]);
});
