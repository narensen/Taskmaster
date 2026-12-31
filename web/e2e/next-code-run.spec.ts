import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** The project's own commands, its terminals, and the page its server serves. */
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `run-${name}.png`) }); };

test("commands of the project run in terminals that survive a reload, and its page is seen beside", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  writeFileSync(join(dir, "taskmaster.yaml"), "test: echo all good; echo README.md:1; exit 0\n");
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await page.getByTestId("code-input").fill("hello");
  await page.getByTestId("code-input").press("Enter");
  await expect(page).toHaveURL(/\/code\/2/);

  // A command from a file of the repository is shown before it runs for the first time.
  const menu = page.getByTestId("code-runmenu");
  await page.getByTestId("code-run").click();
  await menu.getByRole("button", { name: /^Test/ }).click();
  await expect(menu).toContainText("comes from taskmaster.yaml");
  await expect(menu.locator("pre")).toHaveText("echo all good; echo README.md:1; exit 0");
  await shot(page, "look");
  await menu.getByRole("button", { name: "Run it" }).click();
  const terms = page.getByTestId("code-terminal");
  await expect(terms.getByRole("tab", { name: "Test done" })).toBeVisible();
  await expect(terms.locator(".xterm-rows")).toContainText("all good");

  // A place in the output opens the file.
  const place = terms.locator(".xterm-rows").getByText("README.md:1").first();
  const box = (await place.boundingBox())!;
  await page.mouse.move(box.x + 20, box.y + box.height / 2);
  await page.waitForTimeout(150);
  await page.mouse.move(box.x + 30, box.y + box.height / 2);
  await page.mouse.click(box.x + 30, box.y + box.height / 2);
  await expect(page.getByTestId("code-side").getByRole("heading", { name: /README\.md/ })).toBeVisible();

  // Allowed once, it runs at once.
  await page.getByTestId("code-run").click();
  await menu.getByRole("button", { name: /^Test/ }).click();
  await expect(terms.getByRole("tab", { name: /^Test/ })).toHaveCount(2);

  // One of the person's own, which keeps running.
  await page.getByTestId("code-run").click();
  await menu.getByRole("button", { name: "Add a command" }).click();
  await menu.getByLabel("Name").fill("Server");
  await menu.getByLabel("Command").fill('python3 -u -m http.server "$PORT" --bind 127.0.0.1');
  await menu.getByLabel(/Keeps running/).check();
  await menu.getByRole("button", { name: "Save" }).click();
  await menu.getByRole("button", { name: /^Server/ }).click();
  await expect(terms.getByRole("tab", { name: "Server running" })).toBeVisible();
  await shot(page, "terminals");
  await terms.getByRole("button", { name: "Look at it" }).click();
  await expect(page.frameLocator("[data-testid=code-preview] iframe").getByText("README.md")).toBeVisible();
  await shot(page, "preview");

  await page.reload();
  await expect(page.getByTestId("code-show-preview")).toBeVisible();
  await page.getByTestId("code-show-terminal").click();
  await expect(terms.getByRole("tab")).toHaveCount(3);
  await expect(terms.getByRole("tab", { name: "Server running" })).toHaveAttribute("aria-selected", "true");
  await expect(terms.locator(".xterm-rows")).toContainText("Serving HTTP");
  expect(await lowContrast(page)).toEqual([]);
  // The list says that something runs there, until it does not.
  const runs = page.locator(".tm-code-row", { hasText: "hello" }).locator(".tm-code-row-runs");
  await expect(runs).toBeAttached();
  await terms.getByRole("button", { name: "Stop" }).click();
  await expect(terms.getByRole("button", { name: "Again" })).toBeVisible();
  await expect(runs).toHaveCount(0);

  await terms.getByRole("button", { name: "New shell" }).click();
  await expect(terms.getByRole("tab", { name: "Shell" })).toHaveAttribute("aria-selected", "true");
  await page.getByRole("button", { name: "Close Shell" }).click();
  await expect(terms.getByRole("tab", { name: "Shell" })).toHaveCount(0);
  execFileSync("sh", ["-c", "git checkout -q . && git clean -fdq"], { cwd: dir });
});

for (const scheme of ["light", "dark"] as const) test(`something on the page is pointed at and goes along with the message (${scheme})`, async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.emulateMedia({ colorScheme: scheme });
  const dir = await project(page);
  writeFileSync(join(dir, "index.html"), `<!doctype html><html><head><title>Shop</title></head><body>
    <main data-astro-source-file="${dir}/src/Shop.astro" data-astro-source-loc="7:3"><h1>Shop</h1><p>One</p><p>Two</p>
    <button onclick="document.title='bought'" disabled>Buy  now</button><a href="/more.html">More</a></main></body></html>`);
  writeFileSync(join(dir, "more.html"), "<!doctype html><title>More</title><h2 id=deep>Deeper</h2>");
  writeFileSync(join(dir, "plain.txt"), "only words");
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await page.getByTestId("code-input").fill("hello");
  await page.getByTestId("code-input").press("Enter");
  await expect(page).toHaveURL(/\/code\/2/);
  const menu = page.getByTestId("code-runmenu");
  await page.getByTestId("code-run").click();
  await menu.getByRole("button", { name: "Add a command" }).click();
  await menu.getByLabel("Name").fill(`Shop ${scheme}`);
  await menu.getByLabel("Command").fill('python3 -u -m http.server "$PORT" --bind 127.0.0.1');
  await menu.getByLabel(/Keeps running/).check();
  await menu.getByRole("button", { name: "Save" }).click();
  await menu.getByRole("button", { name: new RegExp(`^Shop ${scheme}`) }).click();
  await page.getByTestId("code-terminal").getByRole("button", { name: "Look at it" }).click();
  const app = page.frameLocator("[data-testid=code-preview] iframe");
  await expect(app.getByRole("heading", { name: "Shop" })).toBeVisible();

  const side = page.getByTestId("code-side");
  const cards = page.getByTestId("code-pointed").getByRole("listitem");
  const point = side.getByRole("button", { name: "Point at something" });
  const veil = page.locator("[data-testid=code-preview] iframe");
  const at = async (name: string, more = false) => {
    const b = (await app.getByText(name).boundingBox())!;
    await page.mouse.move(b.x + 8, b.y + 8);
    await page.waitForTimeout(80);
    if (more) await page.keyboard.down("Shift");
    await page.mouse.click(b.x + 8, b.y + 8);
    if (more) await page.keyboard.up("Shift");
  };
  await point.click();
  await expect(app.locator("taskmaster-look")).toBeAttached();
  // A button that is off can be pointed at too, and nothing on the page is pressed.
  const buy = (await app.getByText("Buy now").boundingBox())!;
  await page.mouse.move(buy.x + 8, buy.y + 8);
  await shot(page, `pointing-${scheme}`);
  await at("Two", true);
  await expect(cards).toHaveCount(1);
  await at("Buy now");
  await expect(cards).toHaveCount(2);
  await expect(point).toHaveAttribute("aria-pressed", "false");
  await expect(cards.nth(1)).toContainText("button “Buy now”");
  await expect(cards.nth(1)).toContainText("src/Shop.astro:7");
  const say = cards.nth(1).getByRole("textbox");
  await expect(say).toBeFocused();
  await say.fill("Make it bigger");
  expect(await lowContrast(page)).toEqual([]);
  await shot(page, `pointed-${scheme}`);
  await say.press("Enter");
  await expect(page.getByTestId("code-input")).toBeFocused();
  await expect(page.getByTestId("code-notes")).toContainText("2 notes go along");

  // The address follows the page, and says the page's own address.
  await app.getByRole("link", { name: "More" }).click();
  await expect(app.getByText("Deeper")).toBeVisible();
  await expect(side.getByLabel("Address")).toHaveValue(/^http:\/\/(localhost|127\.0\.0\.1):\d+\/more\.html$/);
  await point.click();
  await expect(app.locator("taskmaster-look")).toBeAttached();
  await page.keyboard.press("Escape");
  await expect(point).toHaveAttribute("aria-pressed", "false");
  await expect(app.locator("taskmaster-look")).toHaveCount(0);

  await page.getByTestId("code-input").fill("Two things.");
  await page.getByTestId("code-input").press("Enter");
  await expect(page.getByText("Make it bigger").first()).toBeVisible();
  await expect(page.getByText("main > button").first()).toBeVisible();
  await expect(cards).toHaveCount(0);
  await shot(page, `sent-${scheme}`);

  await side.getByRole("button", { name: "Show it directly" }).click();
  await expect(app.getByText("Deeper")).toBeVisible();
  await expect(veil).toHaveAttribute("src", /more\.html$/);
});
