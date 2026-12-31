import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** Many threads and many drafts: putting off, putting away several, setting aside, quoting. */
const input = (page: Page) => page.getByTestId("code-input");
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `fast-${name}.png`) }); };
async function begin(page: Page, text: string) {
  await page.getByTestId("code-new").click();
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await input(page).fill(text);
  await input(page).press("Enter");
  await expect(page).toHaveURL(/\/code\/2/);
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
}
const row = (page: Page, name: string) => page.locator(".tm-code-row", { hasText: name });

for (const [scheme, one, two, three] of [["light", "damson", "loquat", "greengage"], ["dark", "bullace", "azarole", "jostaberry"]] as const) test(`threads are put off, woken, and put away together (${scheme})`, async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.emulateMedia({ colorScheme: scheme });
  for (const fruit of [one, two, three]) await begin(page, `about the ${fruit}`);
  await row(page, one).getByRole("button").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Put off until…" }).click();
  await shot(page, `until-${scheme}`);
  await page.getByRole("menuitem", { name: "In an hour" }).click();
  await expect(row(page, one)).toHaveCount(0);
  await expect(page.locator(".tm-toast")).toContainText("or when it needs you");
  await page.getByRole("button", { name: "1 for later" }).click();
  await expect(row(page, one)).toContainText("Until");
  await shot(page, `later-${scheme}`);
  expect(await lowContrast(page)).toEqual([]);
  await row(page, one).getByRole("button").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Wake it now" }).click();
  await expect(page.getByRole("button", { name: /for later/ })).toHaveCount(0);
  await expect(row(page, one)).toBeVisible();

  // Pressed on one check and drawn over the next.
  await page.waitForTimeout(500);
  await row(page, two).hover();
  const from = (await row(page, two).locator(".tm-code-row-done").boundingBox())!;
  const to = (await row(page, one).boundingBox())!;
  await page.mouse.move(from.x + 10, from.y + 10);
  await page.mouse.down();
  await page.mouse.move(from.x + 10, to.y + to.height / 2, { steps: 12 });
  await shot(page, `sweep-${scheme}`);
  const swept = await page.locator(".tm-code-row[data-swept]").count();
  expect(swept).toBeGreaterThan(1);
  await page.mouse.up();
  await expect(page.getByRole("button", { name: `${swept} put away` })).toBeVisible();
  await page.locator(".tm-toast", { hasText: `${swept} threads` }).getByRole("button", { name: "Undo" }).click();
  await expect(row(page, one)).toBeVisible();
  await expect(row(page, two)).toBeVisible();
});

test("a draft is set aside, words are quoted, and what waits changes places", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await begin(page, "The medlar is eaten late.");
  await input(page).fill("a long thought");
  await input(page).press("Control+s");
  await expect(input(page)).toHaveValue("");
  await expect(page.getByTestId("code-aside")).toContainText("a long thought");
  await page.reload();
  await input(page).fill("first this");
  await page.getByTestId("code-aside").getByRole("button", { name: "Swap" }).click();
  await expect(input(page)).toHaveValue("a long thought");
  await expect(page.getByTestId("code-aside")).toContainText("first this");
  await shot(page, "aside");
  expect(await lowContrast(page)).toEqual([]);
  await page.getByRole("button", { name: "Forget what was put aside" }).click();
  await expect(page.getByTestId("code-aside")).toHaveCount(0);

  await input(page).fill("");
  await page.getByTestId("code-turn").first().locator(".tm-md p, p").last().dblclick({ position: { x: 45, y: 10 } });
  await page.getByTestId("code-quote").click();
  await expect(input(page)).toBeFocused();
  await expect(input(page)).toHaveValue(/^> \S+\n$/);
  await input(page).fill("");

  await input(page).fill("slow 400");
  await input(page).press("Enter");
  await expect(page.getByText("word 3,")).toBeVisible();
  for (const text of ["one waits", "two waits"]) { await input(page).fill(text); await input(page).press("Enter"); }
  const queue = page.getByRole("list", { name: "Waiting messages" }).getByRole("listitem");
  await expect(queue).toHaveCount(2);
  await queue.nth(1).getByRole("button", { name: "Move up: two waits" }).click();
  await expect(queue.first()).toContainText("two waits");
  await shot(page, "queue");
  await page.getByTestId("code-stop").click();

  await page.keyboard.press("Control+k");
  await page.keyboard.type("rename this");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("textbox", { name: "Name of this thread" })).toBeFocused();
});

test("every path has the same menu, and the palette finds what a thread can do", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  // Never a real editor or file manager of this computer.
  const opened: unknown[] = [];
  await page.route("**/api/editors", (route) => route.fulfill({ json: { editors: [{ id: "zed", name: "Zed", command: "zed", installed: true }], default: "zed" } }));
  await page.route("**/api/open", (route) => { opened.push(route.request().postDataJSON()); return route.fulfill({ json: {} }); });
  await page.reload();
  await begin(page, "write sloe.txt gin\nIt is in [the file](sloe.txt:1).");
  await page.locator(".tm-code-file", { hasText: "sloe.txt" }).click({ button: "right" });
  const menu = page.getByRole("menu", { name: "sloe.txt" });
  await shot(page, "path");
  await menu.getByRole("menuitem", { name: "Open in Zed" }).click();
  await page.locator("a.tm-md-link").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Open in Zed, line 1" }).click();
  await page.locator(".tm-code-file", { hasText: "sloe.txt" }).click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Show in the folder" }).click();
  const path = expect.stringMatching(/\/sloe\.txt$/);
  await expect.poll(() => opened).toEqual([{ path }, { path, line: 1 }, { path, reveal: true }]);
  await page.locator(".tm-code-file", { hasText: "sloe.txt" }).click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Open here" }).click();
  await expect(page.getByTestId("code-side").getByRole("heading", { name: /sloe\.txt/ })).toBeVisible();
});
