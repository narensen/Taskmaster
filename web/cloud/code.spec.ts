import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

type Row = Record<string, unknown>;
const at = (ago = 0) => new Date(Date.now() - ago * 1000).toISOString();
const shop = "/home/me/shop";
const thread = (id: string, extra: Row = {}): Row => ({
  id, title: "Fix the total at checkout", project: shop, cwd: shop, engine: "codex", model: null, effort: null, mode: "free", branch: "tm/fix-the-total", state: "idle", turn: 1,
  queue: [], created: at(900), changed: at(60), pinned: false, done: false, unread: false, engines: ["codex"], added: 12, removed: 3, asks: [], last: "The total now has the tax in it.", ...extra,
});
const entry = (n: number, turn: number, kind: string, extra: Row = {}): Row => ({ n, turn, at: at(300 - n), kind, ...extra });
const patch = "diff --git a/src/cart.ts b/src/cart.ts\n--- a/src/cart.ts\n+++ b/src/cart.ts\n@@ -3,3 +3,4 @@ export function total\n const sum = add(items);\n-return sum;\n+const tax = sum * rate;\n+return sum + tax;\n";
const done = [
  entry(0, 1, "person", { text: "The total misses the tax. Fix it.", files: [] }),
  entry(1, 1, "tool", { id: "a", name: "read_file", input: { path: `${shop}/src/cart.ts` }, ok: true, out: "const sum" }),
  entry(2, 1, "tool", { id: "b", name: "edit", input: { path: `${shop}/src/cart.ts` }, ok: true, diff: patch }),
  entry(3, 1, "text", { text: "The total now has the **tax** in it." }),
  entry(4, 1, "end", { state: "done", secs: 42, files: [{ path: "src/cart.ts", added: 2, removed: 1 }] }),
];

/** The app with a computer that has Code. Threads and logs can be changed between two looks. */
async function phone(page: Page, state: { threads: Row[]; logs: Record<string, Row[]>; down?: boolean }, more: (method: string, path: string, body: Row) => unknown = () => undefined, host: Row = {}, sessions: Row[] = []) {
  const { html } = JSON.parse(readFileSync(resolve("../mobile/phone-shell.json"), "utf8"));
  const calls: { method: string; path: string; body: Row }[] = [];
  const errors: string[] = [];
  await page.setViewportSize({ width: 390, height: 800 });
  await page.exposeFunction("fromPhone", async (raw: string) => {
    const { id, action, args } = JSON.parse(raw);
    if (!id) return;
    let value: unknown = null;
    let error: string | undefined;
    if (action === "cloudWorkspace") value = { name: "Laptop", route: "direct", online: true, current: true, synced: Date.now(), seen: Date.now(), bots: [{ id: "taskmaster-pa", name: "Taskmaster" }], sessions };
    if (action === "botProviders") value = [{ id: "codex", name: "Codex", installed: true, models: [{ id: "big", name: "Big" }] }, { id: "claude", name: "Claude Code", installed: true, models: [] }, { id: "grok", name: "Grok", installed: false, models: [] }];
    if (action === "code") {
      const [method, path, body] = args as [string, string, Row];
      calls.push({ method, path, body });
      const log = /^\/api\/code\/threads\/([\w-]+)\/log\?after=(\d+)$/.exec(path);
      const own = state.down ? undefined : more(method, path, body);
      if (state.down) error = "Code needs the direct connection to your computer.";
      else if (own instanceof Error) error = own.message;
      else if (own !== undefined) value = own;
      else if (path === "/api/code") value = { projects: [{ path: shop, name: "shop", git: true, branch: "main", changed: 0 }], threads: state.threads };
      else if (log) value = { from: Number(log[2]), entries: (state.logs[log[1]!] ?? []).filter((e) => (e.n as number) >= Number(log[2])), thread: state.threads.find((t) => t.id === log[1]) };
      else if (/\/diff/.test(path)) value = { files: [{ path: "src/cart.ts", status: "changed", added: 2, removed: 1 }], added: 2, removed: 1, patch };
      else value = { thread: state.threads[0], ok: true };
    }
    await page.evaluate((m) => window.tmReceive?.(m), { id, value, error });
  });
  await page.addInitScript(() => { window.ReactNativeWebView = { postMessage: (window as unknown as { fromPhone: (m: string) => void }).fromPhone }; });
  page.on("pageerror", (e) => errors.push(e.message));
  await page.route("https://taskmaster.invalid/", (r) => r.fulfill({ contentType: "text/html", body: html.replace("__TM_HOST__", () => JSON.stringify({ nativeVoice: true, code: true, active: "direct", hosts: [{ id: "direct", name: "Laptop", direct: true }], ...host })) }));
  await page.goto("https://taskmaster.invalid/");
  const of = (method: string, end: RegExp) => calls.filter((c) => c.method === method && end.test(c.path));
  return { of, calls, errors, tab: () => page.getByRole("navigation", { name: "Screens" }).getByRole("button", { name: /Code$/ }).click() };
}
const shot = async (page: Page, name: string) => {
  if (!process.env.SHOTS_DIR) return;
  await page.waitForTimeout(700);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(600);
    await page.screenshot({ path: `${process.env.SHOTS_DIR}/${name}-${colorScheme}.png` });
  }
  await page.emulateMedia({ colorScheme: "light" });
};

test("threads stand by project, and one shows its work, its files and its lines", async ({ page }) => {
  const p = await phone(page, { threads: [thread("a"), thread("b", { title: "Rename the store", asks: [{ id: "q", tool: "shell", command: "rm -rf dist" }], state: "asking" })], logs: { a: done } });
  await expect(page.getByLabel("1 waiting")).toBeVisible();
  await p.tab();
  await expect(page.getByRole("heading", { name: "Needs you" })).toBeVisible();
  await expect(page.getByRole("button", { name: /Rename the store/ })).toContainText("Waits for you");
  await shot(page, "phone-code-list");
  await page.getByRole("button", { name: /Fix the total/ }).click();
  const room = page.getByRole("region", { name: "Thread Fix the total at checkout" });
  await expect(room.locator(".cloud-reply strong")).toHaveText("tax");
  await expect(room.getByText("Read", { exact: false }).first()).toBeHidden();
  await room.getByRole("button", { name: /2 steps in 42/ }).click();
  await room.getByRole("button", { name: /cart\.ts/ }).nth(1).click();
  await expect(room.locator('.pc-patch [data-kind="add"]')).toHaveCount(2);
  await shot(page, "phone-code-thread");
  await room.locator(".pc-files button").first().click();
  const sheet = page.getByRole("dialog", { name: "Changes of this message" });
  await expect(sheet.locator('.pc-patch [data-kind="del"]')).toContainText("return sum;");
  await expect(sheet.locator('.pc-patch [data-kind="add"] i').first()).toHaveText("4");
  await shot(page, "phone-code-changes");
  await page.evaluate(() => window.tmBack?.());
  await expect(sheet).toHaveCount(0);
  await page.evaluate(() => window.tmBack?.());
  await expect(page.getByRole("heading", { name: "Code", level: 1 })).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("a command is shown whole before a yes, and words go with a no", async ({ page }) => {
  const command = "npm run build && rm -rf dist/old --verbose";
  const state = { threads: [thread("a", { state: "asking", asks: [{ id: "q1", tool: "shell", command }] })], logs: { a: done.slice(0, 2) } };
  const p = await phone(page, state);
  await p.tab();
  await page.getByRole("button", { name: /Fix the total/ }).click();
  const ask = page.getByRole("group", { name: "Codex asks" });
  await expect(ask.locator("pre")).toHaveText(command);
  await shot(page, "phone-code-ask");
  await ask.getByLabel("Or say what to do instead").fill("Leave dist alone");
  await ask.getByRole("button", { name: "Send" }).click();
  await expect.poll(() => p.of("POST", /\/asks\/q1$/).map((c) => c.body)).toEqual([{ yes: false, why: "Leave dist alone" }]);
  state.threads = [thread("a", { state: "asking", asks: [{ id: "q2", tool: "question", questions: [{ id: "c", title: "Colour", text: "Which colour?", choices: [{ label: "Red", about: "Warm" }, { label: "Blue", about: "Cool" }], several: false, free: false }] }] })];
  await page.getByRole("button", { name: /^Red/ }).click();
  await expect.poll(() => p.of("POST", /\/asks\/q2$/).map((c) => c.body)).toEqual([{ yes: true, said: [{ id: "c", words: ["Red"] }] }]);
  expect(p.errors).toEqual([]);
});

test("words reach an agent at work, wait their turn where it cannot hear, and are not lost", async ({ page }) => {
  let fail = true;
  const state = { threads: [thread("a", { state: "working", offers: { steer: true } })], logs: { a: done.slice(0, 2) } };
  const p = await phone(page, state, (_m, path) => (/\/say$/.test(path) && fail ? Error("Network request failed") : undefined));
  await p.tab();
  await page.getByRole("button", { name: /Fix the total/ }).click();
  const box = page.getByRole("textbox", { name: "Message" });
  await box.fill("Use the old rate");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByText("Network request failed")).toBeVisible();
  await expect(box).toHaveValue("Use the old rate");
  fail = false;
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(box).toHaveValue("");
  expect(p.of("POST", /\/say$/).map((c) => c.body)).toEqual(Array(2).fill({ text: "Use the old rate", files: [], now: true }));
  state.threads = [thread("a", { state: "working", offers: {}, queue: [{ text: "Then run the tests", files: [] }] })];
  await expect(page.getByText("Waits its turn")).toBeVisible();
  await box.fill("And say so");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect.poll(() => p.of("POST", /\/say$/).at(-1)?.body.now).toBe(false);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect.poll(() => p.of("POST", /\/stop$/).length).toBe(1);
  // A draft is there again after the thread was closed.
  await box.fill("Half a thought");
  await page.waitForTimeout(400);
  await page.getByRole("button", { name: "All threads" }).click();
  await page.getByRole("button", { name: /Fix the total/ }).click();
  await expect(box).toHaveValue("Half a thought");
  expect(p.errors).toEqual([]);
});

test("a new thread starts with what the last one had, but never with full access", async ({ page }) => {
  const state = { threads: [thread("a", { mode: "full" })], logs: { a: done, n: [] as Row[] } };
  const p = await phone(page, state, (method, path) => {
    if (method !== "POST" || path !== "/api/code/threads") return undefined;
    state.threads = [thread("n", { title: "Add a search", state: "working" }), ...state.threads];
    state.logs.n = [entry(0, 1, "person", { text: "Add a search", files: [] })];
    return { thread: state.threads[0] };
  });
  await p.tab();
  await page.getByRole("button", { name: "New thread" }).click();
  const sheet = page.getByRole("dialog", { name: "New thread" });
  await sheet.getByLabel("What should change?").fill("Add a search");
  await expect(sheet.getByLabel("Model")).toBeVisible();
  await sheet.getByLabel("Model").selectOption("big");
  await shot(page, "phone-code-new");
  await sheet.getByRole("button", { name: "Start" }).click();
  await expect(page.getByRole("region", { name: "Thread Add a search" })).toBeVisible();
  expect(p.of("POST", /\/threads$/)[0]!.body).toEqual({ project: shop, text: "Add a search", files: [], engine: "codex", model: "big", effort: null, mode: "free", own_branch: true });
  expect(p.errors).toEqual([]);
});

test("a limit says when it ends, and offers another engine", async ({ page }) => {
  const limit = [done[0]!, entry(1, 1, "end", { state: "failed", text: "429", limit: { kind: "quota", engine: "codex", text: "429", after: 3600 } })];
  const p = await phone(page, { threads: [thread("a", { state: "failed" })], logs: { a: limit } });
  await p.tab();
  await page.getByRole("button", { name: /Fix the total/ }).click();
  await expect(page.getByRole("button", { name: "Switch" })).toBeVisible();
  await expect(page.getByText(/^It is back at/)).toBeVisible();
  await shot(page, "phone-code-limit");
  await page.getByRole("button", { name: "Switch" }).click();
  await page.getByRole("dialog").getByLabel("Engine").selectOption("claude");
  await expect.poll(() => p.of("PATCH", /\/threads\/a$/).at(-1)?.body).toEqual({ engine: "claude", model: null });
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.tmBack?.());
  await page.getByRole("button", { name: "Retry" }).click();
  await expect.poll(() => p.of("POST", /\/say$/).at(-1)?.body.text).toBe("The total misses the tax. Fix it.");
  expect(p.errors).toEqual([]);
});

test("a notice opens its thread, and a lost connection says so and comes back", async ({ page }) => {
  const state = { threads: [thread("a")], logs: { a: done }, down: true };
  const p = await phone(page, state, undefined, { open: { bot: "", code: "a" } });
  await expect(page.getByRole("alert")).toContainText("Code needs the direct connection");
  state.down = false;
  await expect(page.locator(".cloud-reply")).toContainText("tax", { timeout: 9000 });
  await expect(page.getByRole("alert")).toHaveCount(0);
  // A quiet thread is not asked for from its beginning, only from its last message on.
  expect(p.of("GET", /\/log\?after=0$/).length).toBeGreaterThan(0);
  expect(p.errors).toEqual([]);
});

test("what a bot asked for says whose words they are", async ({ page }) => {
  const p = await phone(page, { threads: [thread("a")], logs: { a: [entry(0, 1, "person", { text: "Add a test for the tax", files: [], by: "bot:tester", from: "Scout" }), ...done.slice(3)] } });
  await p.tab();
  await page.getByRole("button", { name: /Fix the total/ }).click();
  await expect(page.getByText("From Scout")).toBeVisible();
  await expect(page.locator(".cloud-msg-user")).toHaveText("Add a test for the tax");
});

test("a bot's link to a thread opens it", async ({ page }) => {
  const p = await phone(page, { threads: [thread("a")], logs: { a: done } }, undefined, {}, [{ id: "c", bot_id: "taskmaster-pa", task: "Fix it", status: "done", created_at: Date.now() / 1000, origin: "user", final_reply: "[Fix the total](/code/a) is done.", step_count: 0, job: { milestones: [] } }]);
  await page.getByRole("button", { name: /^Chat with Taskmaster/ }).click();
  await page.getByRole("link", { name: "Fix the total" }).click();
  await expect(page.getByRole("region", { name: "Thread Fix the total at checkout" })).toBeVisible();
  expect(p.errors).toEqual([]);
});

test("an app that cannot carry Code does not show it", async ({ page }) => {
  await phone(page, { threads: [], logs: {} }, undefined, { code: false });
  await expect(page.getByRole("navigation", { name: "Screens" }).getByRole("button")).toHaveCount(4);
});
