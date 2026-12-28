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

test("each bot in the list has its own face in its own colour", async ({ openFixture, page }) => {
  test.setTimeout(60_000);
  await ask(page);
  await page.route("**/api/bots", async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.bots.push({ ...body.bots[0], id: "t3-bot", name: "T3", model_3d: "lumi", colors: { ...body.bots[0].colors, primary: "#1A84FF" }, builtin: false, pinned: false });
    await route.fulfill({ response: res, json: body });
  });
  await openFixture("/");
  await expect(page.locator(".tm-world-canvas.is-warm")).toBeVisible({ timeout: 20_000 });
  /** The middle colour of the solid, coloured pixels: red minus blue. A picture that was brightened twice is close to white. */
  const warmth = (id: string) => page.getByTestId(`rail-bot-${id}`).locator(".tm-bot-portrait").evaluate((img: HTMLImageElement) => {
    const g = Object.assign(document.createElement("canvas"), { width: 112, height: 112 }).getContext("2d")!;
    g.drawImage(img, 0, 0);
    const px = g.getImageData(0, 0, 112, 112).data;
    const all: number[] = [];
    for (let i = 0; i < px.length; i += 4) if (px[i + 3]! > 200 && Math.abs(px[i]! - px[i + 2]!) > 40) all.push(px[i]! - px[i + 2]!);
    return all.sort((a, b) => a - b)[all.length >> 1] ?? 0;
  });
  for (const id of ["taskmaster-pa", "t3-bot"]) await expect(page.getByTestId(`rail-bot-${id}`).locator(".tm-bot-portrait")).toBeVisible({ timeout: 30_000 });
  const seen = [await warmth("taskmaster-pa"), await warmth("t3-bot")];
  expect(seen[0]).toBeGreaterThan(115);
  expect(seen[1]).toBeLessThan(-115);
});

test("a bot that works has its own moving face, and the world lives on when another app has the focus", async ({ openFixture, page }) => {
  test.setTimeout(60_000);
  await ask(page);
  await page.addInitScript(() => {
    document.hasFocus = () => false;
    const real = WebGL2RenderingContext.prototype.drawElements;
    const count = window as unknown as { drawn: number };
    count.drawn = 0;
    WebGL2RenderingContext.prototype.drawElements = function (...a) { count.drawn++; return real.apply(this, a); };
  });
  await page.route("**/api/bots", async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.bots.push({ ...body.bots[0], id: "social", name: "Social Man", model_3d: "rex", colors: { ...body.bots[0].colors, primary: "#1A84FF" }, builtin: false, pinned: false });
    await route.fulfill({ response: res, json: body });
  });
  const now = Math.floor(Date.now() / 1000);
  const all = ["taskmaster-pa", "social"].map((bot_id) => ({ id: `job-${bot_id}`, bot_id, bot_name: "x", task: "Work", origin: "user", harness: "claude", model: "m", status: "running", created_at: now - 60, parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null, final_reply: "", stream_text: "", stream_thought: "", error: null, limit: null, notices: [], verification: null }));
  await page.route("**/api/computer/sessions", (route) => route.fulfill({ json: { sessions: all, count: all.length } }));
  await page.route("**/api/computer/sessions/batch", (route) => route.fulfill({ json: { sessions: all, count: all.length } }));
  await openFixture("/");
  await expect(page.locator(".tm-world-canvas.is-warm")).toBeVisible({ timeout: 20_000 });
  /** Red minus blue of the middle coloured pixel in every fourth picture of the strip. */
  const warmth = (id: string) => page.getByTestId(`rail-bot-${id}`).locator(".tm-reel.is-work img").evaluate((img: HTMLImageElement) => {
    const g = Object.assign(document.createElement("canvas"), { width: 960, height: 120 }).getContext("2d")!;
    for (let q = 0; q < 8; q++) g.drawImage(img, q * 480, 0, 120, 120, q * 120, 0, 120, 120);
    return Array.from({ length: 8 }, (_, q) => {
      const px = g.getImageData(q * 120, 0, 120, 120).data;
      const all: number[] = [];
      for (let i = 0; i < px.length; i += 4) if (px[i + 3]! > 200 && Math.abs(px[i]! - px[i + 2]!) > 40) all.push(px[i]! - px[i + 2]!);
      return all.sort((a, b) => a - b)[all.length >> 1] ?? 0;
    });
  });
  for (const id of ["taskmaster-pa", "social"]) await expect(page.getByTestId(`rail-bot-${id}`).locator(".tm-living.is-playing")).toBeVisible({ timeout: 40_000 });
  expect(Math.min(...await warmth("taskmaster-pa"))).toBeGreaterThan(90);
  expect(Math.max(...await warmth("social"))).toBeLessThan(-90);

  const drawn = () => page.evaluate(() => (window as unknown as { drawn: number }).drawn);
  const was = await drawn();
  await expect.poll(drawn).toBeGreaterThan(was);
});
