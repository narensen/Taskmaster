import { expect, test, type Page } from "./fixtures";

const moreBots = (page: Page) => page.route("**/api/bots", async (r) => {
  if (r.request().method() !== "GET") return r.fallback();
  const res = await r.fetch();
  const all = await res.json().catch(() => null);
  if (!all?.bots) return r.fulfill({ response: res });
  const more = ["Scout", "Ledger", "Quill"].map((name) => ({ ...all.bots[0], id: name.toLowerCase(), name, builtin: false }));
  await r.fulfill({ response: res, json: { ...all, bots: [...all.bots, ...more] } });
});
const ghosts = (page: Page) => page.locator("[popover][aria-hidden=true][inert]");
/** The marker stands exactly on the current row. */
const onRow = (page: Page) => page.evaluate(() => {
  const a = document.querySelector(".tm-rail .tm-flow-mark")!.getBoundingClientRect();
  const b = document.querySelector('.tm-rail [aria-current="page"]')!.getBoundingClientRect();
  return Math.max(Math.abs(a.top - b.top), Math.abs(a.left - b.left), Math.abs(a.height - b.height));
});

test("one marker flows between bots and pages, and a second press in the middle turns it round", async ({ open, page }) => {
  await moreBots(page);
  await open("/");
  await expect(page.getByTestId("rail-bot-quill")).toBeVisible();
  await expect.poll(() => onRow(page)).toBeLessThan(1);
  await page.getByTestId("rail-bot-quill").click();
  await expect(page.getByTestId("rail-bot-quill")).toHaveAttribute("aria-current", "page");
  // Still on its way: it did not jump.
  expect(await onRow(page)).toBeGreaterThan(2);
  await page.getByTestId("rail-history").click();
  await page.getByTestId("rail-bot-scout").click();
  await expect.poll(() => onRow(page)).toBeLessThan(1);
  await expect(page.locator(".tm-rail .tm-flow-mark")).toHaveCount(1);
  await expect.poll(() => page.locator(".tm-wave").count()).toBe(0);
  // The form over the list moves every row, and the marker with them.
  await page.getByTestId("rail-new-bot-btn").click();
  await expect.poll(() => onRow(page)).toBeLessThan(1);
  await page.setViewportSize({ width: 1100, height: 600 });
  await expect.poll(() => onRow(page)).toBeLessThan(1);
});

test("menus and windows leave through where they came from, and nothing of them stays", async ({ open, page }) => {
  await open("/");
  await page.getByTestId("room-menu-btn").click();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await page.getByTestId("teach-open").click();
  const teach = page.getByTestId("teach");
  await expect(teach).toBeVisible();
  // The real window is gone at once and its picture leaves.
  const left = page.evaluate(() => new Promise<number>((done) => {
    const see = new MutationObserver(() => {
      const n = document.querySelectorAll(".tm-shell > [popover][aria-hidden=true]").length;
      if (n) { see.disconnect(); done(n); }
    });
    see.observe(document.querySelector(".tm-shell")!, { childList: true });
    setTimeout(() => done(0), 3000);
  }));
  await teach.getByRole("button", { name: "Close" }).click();
  expect(await left).toBeGreaterThan(0);
  await expect(teach).toHaveCount(0);
  await expect(ghosts(page)).toHaveCount(0);
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("dialog", { name: "Find" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Find" })).toHaveCount(0);
  await expect(ghosts(page)).toHaveCount(0);
});

test("a message flies out of the box once and is one message afterwards", async ({ open, page }) => {
  await open("/");
  await page.locator(".tm-composer textarea, textarea").first().fill("Say hello to the motion test");
  await page.getByTestId("composer-send-btn").click();
  await expect(page.locator("[data-flying]")).toHaveCount(0);
  const mine = page.locator(".tm-user-turn", { hasText: "Say hello to the motion test" });
  await expect(mine).toHaveCount(1);
  await expect(mine).toHaveCSS("opacity", "1");
});

test("a person who asked for calm gets the same app without any of it", async ({ open, page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await moreBots(page);
  await open("/");
  await page.getByTestId("rail-bot-quill").click();
  await expect(page.getByRole("heading", { name: "Quill", level: 1 })).toBeVisible();
  expect(await onRow(page)).toBeLessThan(1);
  await expect(page.locator(".tm-wave")).toHaveCount(0);
  await page.getByTestId("teach-open").click();
  await page.getByTestId("teach").getByRole("button", { name: "Close" }).click();
  await expect(ghosts(page)).toHaveCount(0);
});
