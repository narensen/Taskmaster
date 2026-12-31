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
  await terms.getByRole("button", { name: "Stop" }).click();
  await expect(terms.getByRole("button", { name: "Again" })).toBeVisible();

  await terms.getByRole("button", { name: "New shell" }).click();
  await expect(terms.getByRole("tab", { name: "Shell" })).toHaveAttribute("aria-selected", "true");
  await page.getByRole("button", { name: "Close Shell" }).click();
  await expect(terms.getByRole("tab", { name: "Shell" })).toHaveCount(0);
  execFileSync("sh", ["-c", "git checkout -q . && git clean -fdq"], { cwd: dir });
});
