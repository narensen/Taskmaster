import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

type Row = Record<string, unknown>;
const now = () => Date.now() / 1000;
const bots = [
  { id: "taskmaster-pa", name: "Taskmaster", tagline: "Your main assistant" },
  { id: "tester", name: "Scout", tagline: "Checks fixtures" },
];

/** The page as the Android app holds it. `answer` stands in for the computer and `calls` keeps what it was asked. */
async function phone(page: Page, sessions: Row[], answer: Record<string, (...args: never[]) => unknown> = {}) {
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const calls: { action: string; args: unknown[] }[] = [];
  const state = { sessions };
  await page.setViewportSize({ width: 390, height: 800 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.exposeFunction("fromPhone", async (raw: string) => {
    const { id, action, args } = JSON.parse(raw);
    calls.push({ action, args });
    if (!id) return;
    let value: unknown = null;
    let error: string | undefined;
    try {
      value = action === "cloudWorkspace" ? { name: "Laptop", online: true, current: true, synced: Date.now(), seen: Date.now(), bots, sessions: state.sessions }
        : answer[action] ? answer[action](...(args as never[])) : null;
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
    body: html.replace("__TM_HOST__", () => JSON.stringify({ nativeVoice: true, active: "direct", hosts: [{ id: "direct", name: "Laptop", direct: true }] })),
  }));
  await page.goto("https://taskmaster.invalid/");
  await expect(page.getByRole("button", { name: /^Chat with Scout/ })).toBeVisible();
  const of = (action: string) => calls.filter((c) => c.action === action).map((c) => c.args);
  return { of, state, errors, open: () => page.getByRole("button", { name: /^Chat with Scout/ }).click() };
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
