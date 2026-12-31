import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** Coming back: what is new, what a thread was about, and where one was in the changes. */
const input = (page: Page) => page.getByTestId("code-input");
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `keep-${name}.png`) }); };
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
async function begin(page: Page, text: string) {
  await page.getByTestId("code-new").click();
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await input(page).fill(text);
  await input(page).press("Enter");
  await expect(page).toHaveURL(/\/code\/2/);
}
const row = (page: Page, name: string) => page.locator(".tm-code-row", { hasText: name });

for (const [scheme, one, two] of [["light", "tamarillo", "feijoa"], ["dark", "salak", "longan"]] as const) test(`what came while one was away is marked, and a row says what it was about (${scheme})`, async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), scheme);
  await page.reload();
  await begin(page, `about the ${two}`);
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
  await begin(page, `about the ${one}`);
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
  await expect(page.getByTestId("code-fresh")).toHaveCount(0);
  await input(page).fill("slow 700");
  await input(page).press("Enter");
  await expect(page.getByText("word 3,")).toBeVisible();
  await row(page, two).getByRole("button").first().click();
  await expect(row(page, one)).toHaveAttribute("data-unread", "", { timeout: 60_000 });

  // The row says what it was about, once the pointer rests on it.
  await page.mouse.move(900, 300);
  await row(page, one).hover({ position: { x: 60, y: 16 } });
  const peek = page.getByTestId("code-peek");
  await expect(peek).toContainText("Grok");
  await expect(peek).toContainText("word 1");
  await shot(page, `peek-${scheme}`);
  expect(await lowContrast(page)).toEqual([]);

  await row(page, one).getByRole("button").first().click();
  await expect(peek).toHaveCount(0);
  const line = page.getByTestId("code-fresh");
  await expect(line).toHaveCount(1);
  // The answer is taller than the window, so one reads from where it is new.
  await expect(line).toBeInViewport();
  await page.waitForTimeout(400);
  await expect(line).toBeInViewport();
  await shot(page, `new-${scheme}`);
  expect(await lowContrast(page)).toEqual([]);
  // Once read, it is not new any more.
  await row(page, two).getByRole("button").first().click();
  await row(page, one).getByRole("button").first().click();
  await expect(page.getByTestId("code-turn").first()).toBeVisible();
  await expect(line).toHaveCount(0);
});

test("another engine says that it begins anew, and @ calls one as a helper", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await begin(page, "about the ackee");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
  await input(page).fill("let @cod");
  await page.getByRole("option", { name: /Codex.*As a helper/ }).click();
  await expect(input(page)).toHaveValue(/^let a helper on Codex $/);
  await expect(input(page)).toBeFocused();
  await input(page).fill("");
  await expect(page.getByTestId("code-newcomer")).toHaveCount(0);
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Codex/i }).first().click();
  await expect(page.getByTestId("code-newcomer")).toContainText("begins anew");
  await shot(page, "newcomer");
});

test("what is dropped anywhere goes along, and the desktop names what lies in the project", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.addInitScript(() => {
    const heard: Record<string, (e: unknown) => void> = {};
    (window as unknown as { heard: typeof heard }).heard = heard;
    // Only as much of the desktop window as says where dropped files lie.
    if (sessionStorage.getItem("desk")) (window as unknown as { __TAURI__: unknown }).__TAURI__ = { core: { invoke: () => Promise.reject(new Error("no")) }, event: { listen: (name: string, cb: (e: unknown) => void) => { heard[name] = cb; return Promise.resolve(() => { delete heard[name]; }); } } };
  });
  await expect(input(page)).toBeVisible();
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.items.add(new File(["hello"], "breadfruit.txt", { type: "text/plain" }));
    const send = (type: string) => document.querySelector(".tm-code-list")!.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true }));
    send("dragover");
    (window as unknown as { send: typeof send }).send = send;
  });
  await expect(page.getByTestId("code-composer")).toHaveAttribute("data-over", "true");
  await page.evaluate(() => (window as unknown as { send: (t: string) => void }).send("drop"));
  await expect(page.getByTestId("code-composer")).toContainText("breadfruit.txt");
  await expect(page.getByTestId("code-composer")).not.toHaveAttribute("data-over", "true");

  const dir = await project(page);
  await page.evaluate(() => sessionStorage.setItem("desk", "1"));
  await page.reload();
  await input(page).fill("Look at");
  await page.waitForFunction(() => "tauri://drag-drop" in (window as unknown as { heard: object }).heard);
  await page.evaluate((root) => (window as unknown as { heard: Record<string, (e: unknown) => void> }).heard["tauri://drag-drop"]!({ payload: { paths: [`${root}/src/deep`, "/somewhere/else.log"] } }), dir);
  await expect(input(page)).toHaveValue("Look at src/deep ");
  await expect(page.getByTestId("code-composer")).toContainText("else.log");
});

test("the changes stay where one was reading when a file above comes in", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  const folder = join(dir, "kiwano");
  const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i}`).join("\n") + "\n";
  try {
    mkdirSync(folder);
    for (const n of ["m", "n", "o", "p", "q", "r"]) writeFileSync(join(folder, `${n}.txt`), lines(60));
    await begin(page, "about the kiwano");
    await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
    await page.keyboard.press("Control+e");
    await page.getByTestId("code-scope").click();
    await page.getByRole("option", { name: "Not committed yet" }).click();
    const file = (n: string) => page.locator(`[data-path="kiwano/${n}.txt"]`);
    const head = file("p").locator(".tm-code-change-head");
    if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
    await expect(file("p").locator(".tm-dl", { hasText: "line 5" }).first()).toBeAttached();
    const top = () => file("p").evaluate((el) => Math.round(el.getBoundingClientRect().top));
    await file("p").evaluate((el) => el.scrollIntoView({ block: "start" }));
    const was = await top();
    for (const n of ["a", "b", "c"]) writeFileSync(join(folder, `${n}.txt`), lines(40));
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(file("a")).toBeAttached();
    expect(Math.abs((await top()) - was)).toBeLessThan(3);
    await expect(file("p").locator(".tm-dl", { hasText: "line 5" }).first()).toBeAttached();
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});
