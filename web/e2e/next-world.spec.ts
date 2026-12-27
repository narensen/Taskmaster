import { expect, test, type Page } from "./fixtures";

// The test browser draws with the processor, where the islands stay off unless they are asked for.
const ask = (page: Page) => page.addInitScript(() => localStorage.setItem("taskmaster.next.world", "on"));

test("the islands open, show every bot, and lead to its room", async ({ openFixture, page }) => {
  test.setTimeout(60_000);
  await ask(page);
  await page.route("**/api/bots", async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.bots.push({ ...body.bots[0], id: "scout-bot", name: "Scout", model_3d: "nova", builtin: false, pinned: false });
    await route.fulfill({ response: res, json: body });
  });
  await openFixture("/");
  await expect(page.locator(".tm-world-canvas.is-warm")).toBeVisible({ timeout: 20_000 });
  const rows = await page.locator(".tm-rail-bot").count();

  const far = page.getByTestId("world-overview-btn");
  await far.click();
  await expect(far).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".tm-island-label")).toHaveCount(rows);
  await expect(page.locator(".tm-room")).toBeHidden();

  await page.keyboard.press("Escape");
  await expect(page.locator(".tm-room")).toBeVisible();
  await expect(page.getByTestId("composer-send-btn")).toBeVisible();

  await far.click();
  await page.locator(".tm-island-label").filter({ hasText: "Scout" }).dispatchEvent("click");
  await expect(page).toHaveURL(/\/bot\/scout-bot$/);
  await expect(page.locator(".tm-room")).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Scout");
});

test("talking borrows the world and gives it back", async ({ openFixture, page }) => {
  test.setTimeout(60_000);
  await ask(page);
  await openFixture("/");
  await expect(page.locator(".tm-world-pane .tm-world-canvas.is-warm")).toBeVisible({ timeout: 20_000 });
  await page.getByTestId("talk-btn").click();
  await expect(page.getByTestId("talk-view").locator(".tm-world-canvas")).toBeVisible({ timeout: 20_000 });
  await expect(page.locator(".tm-world-canvas")).toHaveCount(1);
  await page.getByRole("button", { name: "End conversation" }).click();
  await expect(page.locator(".tm-world-pane .tm-world-canvas")).toBeVisible();
});

test("without a graphics card the bot is a drawing and no 3D code is fetched", async ({ openFixture, page }) => {
  const js: string[] = [];
  page.on("response", (r) => js.push(new URL(r.url()).pathname));
  await openFixture("/");
  await expect(page.getByTestId("world").locator(".tm-bot-mark")).toBeVisible();
  await page.waitForTimeout(700);
  await expect(page.locator(".tm-world-canvas")).toHaveCount(0);
  expect(js.filter((p) => /three|engine-|portrait-/.test(p))).toEqual([]);
});

test("a bot in the list greets the pointer, and keeps still for someone who asked for that", async ({ openFixture, page }) => {
  await openFixture("/");
  const row = page.locator(".tm-rail-bot").first();
  const mark = row.locator(".tm-living");
  await row.hover();
  await expect(mark).toHaveAttribute("data-move", "hello");
  await page.mouse.move(900, 600);
  await expect(mark).not.toHaveAttribute("data-move", "hello", { timeout: 5000 });

  await page.emulateMedia({ reducedMotion: "reduce" });
  await row.hover();
  await page.waitForTimeout(300);
  await expect(mark).not.toHaveAttribute("data-move", /.+/);
});
