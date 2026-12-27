import { expect, test, type Page } from "./fixtures";

const IDS = ["taskmaster-pa", "scout", "social"];
async function threeBots(page: Page) {
  await page.route("**/api/bots", async (r) => {
    if (r.request().method() !== "GET") return r.fallback();
    const json = await (await r.fetch()).json();
    const own = json.bots.find((b: { builtin?: boolean }) => b.builtin) ?? json.bots[0];
    await r.fulfill({ json: { ...json, bots: [own, ...["Scout", "Social Man"].map((name, i) => ({ ...own, id: IDS[i + 1], name, builtin: false, tagline: "", instructions: "Looks around", colors: { primary: ["#2563EB", "#159957"][i], accent: ["#2563EB", "#159957"][i] }, model_3d: ["nova", "rex"][i] }))] } });
  });
}
const menu = (page: Page) => page.getByTestId("bot-menu-at");

test("a right click on a bot opens its settings, wherever the bot is", async ({ openFixture, page }) => {
  await threeBots(page);
  await openFixture("/");
  const row = page.getByTestId("rail-bot-scout");
  await row.click({ button: "right" });
  await expect(menu(page)).toContainText("Scout");
  await expect(page).toHaveURL(/\/$/);
  await expect(menu(page).getByRole("menuitem", { name: "Rename" })).toBeFocused();

  // It stays inside the window when a taller part opens at the bottom edge.
  await menu(page).getByRole("menuitem", { name: "Change look" }).click();
  await page.setViewportSize({ width: 1100, height: 560 });
  await expect(menu(page)).toHaveCount(0);
  await row.click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Change look" }).click();
  await expect(menu(page).getByRole("button", { name: "Save" })).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("Escape");
  await expect(menu(page)).toHaveCount(0);

  const saved = page.waitForRequest((r) => r.method() !== "GET" && r.url().includes("/api/bots/scout"));
  await page.route("**/api/bots/scout", (r) => r.fulfill({ json: { bot: { id: "scout", name: "Ranger" } } }));
  await row.focus();
  await row.dispatchEvent("contextmenu", { clientX: 0, clientY: 0 });
  await menu(page).getByRole("menuitem", { name: "Rename" }).click();
  await menu(page).getByLabel("Bot name").fill("Ranger");
  await menu(page).getByRole("button", { name: "Save" }).click();
  expect((await saved).postDataJSON()).toMatchObject({ name: "Ranger" });

  await row.click({ button: "right" });
  await page.mouse.click(700, 400);
  await expect(menu(page)).toHaveCount(0);
  await row.click({ button: "right" });
  await menu(page).getByTestId("bot-menu-engine").click();
  await expect(page).toHaveURL(/\/settings\/engines\?bot=scout$/);
});

test("every room shows its neighbours, and turning the island selects nothing", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => localStorage.setItem("taskmaster.next.world", "on"));
  // Without motion every island takes its place at once.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await threeBots(page);
  await openFixture("/");
  const canvas = page.locator(".tm-world-canvas");
  await expect(canvas).toHaveClass(/is-warm/, { timeout: 25_000 });
  const at = async (x: number, y: number) => {
    const box = (await page.getByTestId("world").boundingBox())!;
    return { x: box.x + box.width * x, y: box.y + box.height * y };
  };
  // Behind the bot, one on the left and one on the right, whoever is in front. A click goes there.
  const visit = async (side: number, url: RegExp) => {
    const p = await at(side, 0.2);
    await expect(async () => {
      await page.mouse.click(p.x, p.y);
      await expect(page).toHaveURL(url, { timeout: 700 });
    }).toPass({ timeout: 15_000 });
  };
  await visit(0.8, /\/bot\/scout$/);
  await visit(0.8, /\/bot\/social$/);
  await visit(0.8, /taskmaster-pa$/);
  await visit(0.2, /\/bot\/social$/);
  await visit(0.2, /\/bot\/scout$/);
  await visit(0.2, /taskmaster-pa$/);
  const other = await at(0.8, 0.2);
  await page.mouse.click(other.x, other.y, { button: "right" });
  await expect(menu(page)).toContainText("Scout");
  await page.keyboard.press("Escape");

  const box = (await page.getByTestId("world").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height * 0.6);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.9, box.y + box.height * 0.5, { steps: 6 });
  await page.mouse.move(box.x + box.width + 300, box.y + 300, { steps: 6 });
  await page.mouse.move(40, 700, { steps: 6 });
  expect(await page.evaluate(() => getSelection()?.toString() ?? "")).toBe("");
  await page.mouse.up();

  await page.mouse.move(60, 300);
  await page.mouse.down();
  await page.mouse.move(200, 860, { steps: 8 });
  expect(await page.evaluate(() => getSelection()?.toString() ?? "")).toBe("");
  await page.mouse.up();
});
