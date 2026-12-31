import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** The small things of a day with coding threads: keys, pictures, copying, finding. */
async function engine(page: Page) {
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
}
const input = (page: Page) => page.getByTestId("code-input");
async function say(page: Page, text: string) {
  await input(page).fill(text);
  await input(page).press("Enter");
}
const turns = (page: Page) => page.getByTestId("code-turn");
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `hands-${name}.png`) }); };
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAYAAACNMs+9AAAAFUlEQVR42mP8z8BQz0AEYBxVSF+FABJADveWkH6oAAAAAElFTkSuQmCC";
const paste = (page: Page, what: { text?: string; png?: string }) => page.evaluate(({ text, png }) => {
  const data = new DataTransfer();
  if (text) data.setData("text/plain", text);
  if (png) data.items.add(new File([Uint8Array.from(atob(png), (c) => c.charCodeAt(0))], "screen.png", { type: "image/png" }));
  document.querySelector("[data-testid=code-input]")!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
}, what);

test("a picture is seen before and after it is sent, and a long paste goes as a file", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await paste(page, { png: PNG });
  await page.getByRole("button", { name: "Show screen.png large" }).click();
  await expect(page.getByTestId("code-large").getByRole("img")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("code-large")).toHaveCount(0);

  await paste(page, { text: Array.from({ length: 90 }, (_, i) => `line ${i}`).join("\n") });
  await expect(page.getByText("pasted.txt")).toBeVisible();
  await expect(input(page)).toHaveValue("");
  await page.getByRole("button", { name: "As text" }).click();
  await expect(input(page)).toHaveValue(/line 89/);
  await expect(page.getByText("pasted.txt")).toHaveCount(0);

  // What was attached is still there after the app was closed.
  await input(page).fill("See the picture.");
  await page.waitForTimeout(400);
  await page.reload();
  await expect(input(page)).toHaveValue("See the picture.");
  const small = page.getByRole("button", { name: "Show screen.png large" });
  await expect(small.getByRole("img")).toBeVisible();
  await shot(page, "picture");
  await expect(page.getByTestId("code-send")).toBeEnabled();
  await input(page).press("Enter");
  await expect(turns(page).first().getByRole("button", { name: "Show screen.png large" }).getByRole("img")).toBeVisible();
});

test("a key is noticed, and can be taken out", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await input(page).fill(`use ghp_${"a1B2".repeat(9)} for it`);
  await expect(page.getByTestId("code-secret")).toContainText("looks like a key");
  await page.getByRole("button", { name: "Take it out" }).click();
  await expect(input(page)).toHaveValue("use  for it");
  await expect(page.getByTestId("code-secret")).toHaveCount(0);
  await input(page).fill("");
});

test("typing goes into the box from anywhere, and the arrow brings back what was said", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, "first words");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toHaveCount(1);
  await say(page, "second words");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toHaveCount(2);
  await page.getByRole("heading", { name: "Code", exact: true }).click();
  await page.keyboard.type("hello");
  await expect(input(page)).toHaveValue("hello");
  await input(page).fill("");
  await input(page).press("ArrowUp");
  await expect(input(page)).toHaveValue("second words");
  await input(page).press("ArrowUp");
  await expect(input(page)).toHaveValue("first words");
  await input(page).press("ArrowDown");
  await input(page).press("ArrowDown");
  await expect(input(page)).toHaveValue("");

  // While it works, the arrow takes back what waits.
  await say(page, "slow 400");
  await expect(page.getByText("word 3,")).toBeVisible();
  await say(page, "and then this");
  await expect(page.getByRole("list", { name: "Waiting messages" })).toContainText("and then this");
  await input(page).press("ArrowUp");
  await expect(input(page)).toHaveValue("and then this");
  await expect(page.getByRole("list", { name: "Waiting messages" })).toHaveCount(0);
  await page.getByTestId("code-stop").click();
});

test("reading further up stays put, says what is new, and one can find and copy", async ({ openFixture, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, `${Array.from({ length: 60 }, (_, i) => `Paragraph ${i} about nothing.`).join("\n\n")}\n\`\`\`ts\nexport const marmalade = "orange"; // sweet\n\`\`\``);
  const code = page.locator(".tm-md-code").last();
  await expect(code.locator("code span").first()).toBeVisible();
  await shot(page, "code");
  await say(page, "slow 300");
  await expect(page.getByText("word 3,")).toBeVisible();
  const box = page.getByTestId("code-scroll");
  await box.hover();
  await page.mouse.wheel(0, -500);
  const end = page.getByTestId("code-toend");
  await expect(end).toBeVisible();
  await page.waitForTimeout(400);
  const was = await box.evaluate((el) => el.scrollTop);
  await page.waitForTimeout(700);
  expect(Math.abs((await box.evaluate((el) => el.scrollTop)) - was)).toBeLessThan(2);
  await shot(page, "up");
  await end.click();
  await expect(end).toHaveCount(0);
  await page.getByTestId("code-stop").click();

  // Colours cut the line into pieces. It is found all the same.
  await page.keyboard.press("Control+f");
  await page.getByRole("textbox", { name: "Find in this thread" }).fill("const marmalade = \"orange\"");
  const bar = page.getByTestId("code-find-bar");
  await expect(bar.getByRole("status")).toHaveText(/^\d of 2$/);
  await page.keyboard.press("Enter");
  await expect(bar.getByRole("status")).toHaveText("1 of 2");
  await shot(page, "find");
  await page.keyboard.press("Escape");
  await expect(bar).toHaveCount(0);
  await expect(input(page)).toBeFocused();

  await page.getByRole("button", { name: "Copy the answer" }).first().click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("marmalade");
});

test("threads by number, renamed with F2, put away with Undo, and found with the palette", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, "about the quince");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
  const first = page.url();
  await page.keyboard.press("Alt+n");
  await expect(page).toHaveURL(/\/code\/new$/);
  await say(page, "about the medlar");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
  await page.keyboard.down("Control");
  await expect(page.locator(".tm-code-nr").first()).toBeVisible();
  await shot(page, "numbers");
  await page.keyboard.up("Control");
  await expect(page.locator(".tm-code-nr")).toHaveCount(0);
  await page.keyboard.press("Control+2");
  await expect(page).toHaveURL(first);

  await page.keyboard.press("F2");
  await page.getByRole("textbox", { name: "Name of this thread" }).fill("Quince jelly");
  await page.keyboard.press("Enter");
  const row = page.locator(".tm-code-row", { hasText: "Quince jelly" });
  await expect(row).toBeVisible();
  await row.hover();
  await row.getByRole("button", { name: "Put away Quince jelly" }).click();
  await page.locator(".tm-toast").getByRole("button", { name: "Undo" }).click();
  await expect(row).toBeVisible();

  await page.waitForTimeout(700);
  // The mark lies on the open thread again.
  const [mark, open] = [await page.locator(".tm-code-list .tm-flow-mark > i").boundingBox(), await row.boundingBox()];
  expect(Math.abs(mark!.y - open!.y)).toBeLessThan(6);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("quince");
  await expect(page.getByRole("option", { name: /Quince jelly/ })).toBeVisible();
  await page.waitForTimeout(300);
  await shot(page, "palette");
  await page.keyboard.press("Escape");
});

test("notes on changed lines go along with the next message, side by side too", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.evaluate(() => localStorage.setItem("taskmaster.next.theme", "light"));
  await page.reload();
  await engine(page);
  await say(page, "write notes.ts const one = 1;\nThere it is.");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toHaveCount(1);
  await say(page, "write notes.ts const one = 2;\nChanged.");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toHaveCount(2);
  await turns(page).last().getByRole("button", { name: /1 file changed/ }).click();
  const changes = page.getByTestId("code-changes");
  await page.getByRole("button", { name: "Side by side" }).click();
  await changes.getByRole("button", { name: "Write about line 1" }).last().click();
  await page.getByTestId("code-note-text").fill("Give it a better name.");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("code-note")).toHaveText("Give it a better name.");
  await page.waitForTimeout(400);
  await shot(page, "note");
  expect(await lowContrast(page)).toEqual([]);
  // It outlives a restart of the app.
  await page.reload();
  await expect(page.getByTestId("code-notes")).toContainText("1 note goes along");
  await page.getByTestId("code-send").click();
  await expect(turns(page).nth(2)).toContainText("`notes.ts:1`\n> const one = 2;\nGive it a better name.");
  await expect(page.getByTestId("code-notes")).toHaveCount(0);

  await page.getByTestId("code-show-changes").click();
  const side = page.getByTestId("code-side");
  // It glides in first.
  await page.waitForTimeout(700);
  const was = (await side.boundingBox())!;
  await page.mouse.move(was.x, was.y + 300);
  await page.mouse.down();
  await page.mouse.move(was.x + 90, was.y + 300, { steps: 6 });
  await page.mouse.up();
  expect(Math.abs((await side.boundingBox())!.width - was.width + 90)).toBeLessThan(4);
  await page.getByRole("button", { name: "Side by side" }).click();
});
