import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** The files of a thread: found, read, changed by hand, and never lost. */
async function begin(page: Page, text: string) {
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await page.getByTestId("code-input").fill(text);
  await page.getByTestId("code-input").press("Enter");
  await expect(page.getByRole("button", { name: "Copy the answer" })).toBeVisible();
}
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
const tidy = (dir: string) => execFileSync("sh", ["-c", "git checkout -q . && git clean -fdq"], { cwd: dir });
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `files-${name}.png`) }); };
const editor = (page: Page) => page.getByTestId("code-editor");

for (const theme of ["dark", "light"] as const) {
  test(`a file is found, changed and saved, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    const dir = await project(page);
    writeFileSync(join(dir, "basket.ts"), `// The basket.\nexport function total(items: number[]) {\n  return items.length;\n}\n${"const filler = 1;\n".repeat(300)}export const last = "end";\n`);
    await begin(page, "See `src/none.ts` and [the basket](basket.ts:3).");
    // The agent's own link opens it here, at the line.
    await page.getByRole("link", { name: "the basket" }).click();
    await expect(page.locator(".tm-src-line[data-mark]")).toHaveText("  return items.length;\n");
    await expect(page.locator(".tm-src-line span").first()).toBeVisible();

    await editor(page).evaluate((el: HTMLTextAreaElement) => { const at = el.value.indexOf(".length;") + 8; el.focus(); el.setSelectionRange(at, at); });
    await page.keyboard.press("Enter");
    await page.keyboard.type("// more");
    await expect(page.locator(".tm-src-line[data-n='4']")).toHaveText("  // more\n");
    await page.waitForTimeout(500);
    await shot(page, theme);
    expect(await lowContrast(page)).toEqual([]);

    // Not saved, and still there after the app was closed.
    await page.reload();
    await page.getByTestId("code-show-files").click();
    await expect(page.getByRole("treeitem", { name: "basket.ts Not saved" })).toBeVisible();
    await shot(page, `tree-${theme}`);
    await page.keyboard.type("total");
    await page.keyboard.press("Enter");
    await expect(editor(page)).toHaveValue(/ {2}\/\/ more/);
    await editor(page).focus();
    await page.keyboard.press("Control+s");
    await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
    expect(readFileSync(join(dir, "basket.ts"), "utf8")).toContain("return items.length;\n  // more\n}");

    await page.keyboard.press("Control+f");
    await page.getByRole("textbox", { name: "Find in this file" }).fill("last = ");
    await expect(page.getByTestId("code-find-bar").getByRole("status")).toHaveText("1 of 1");
    await expect(page.locator(".tm-src-line", { hasText: "last =" })).toBeInViewport();
    tidy(dir);
  });
}

test("a change on both sides asks whose to keep, and lines can be written about", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  writeFileSync(join(dir, "both.txt"), "one\ntwo\n");
  await begin(page, "Nothing to do.");
  await page.keyboard.press("Control+p");
  await page.keyboard.type("both");
  await expect(page.getByRole("option", { name: /both\.txt/ })).toBeVisible();
  await page.keyboard.press("Enter");
  await editor(page).fill("one\ntwo\nmine\n");
  writeFileSync(join(dir, "both.txt"), "one\ntheirs\n");
  await editor(page).press("Control+s");
  await expect(page.getByText("This file was changed since you began to type.")).toBeVisible();
  expect(readFileSync(join(dir, "both.txt"), "utf8")).toBe("one\ntheirs\n");
  await page.getByRole("button", { name: "Keep mine" }).click();
  await expect.poll(() => readFileSync(join(dir, "both.txt"), "utf8")).toBe("one\ntwo\nmine\n");

  await editor(page).evaluate((el: HTMLTextAreaElement) => { el.focus(); el.setSelectionRange(0, 7); });
  await page.getByRole("button", { name: "Write about lines 1 to 2" }).click();
  await page.getByTestId("code-note-text").fill("Say it in words.");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("code-notes")).toContainText("both.txt:1-2");
  await page.getByRole("button", { name: "Take all notes back" }).click();
  tidy(dir);
  expect(existsSync(join(dir, "both.txt"))).toBe(false);
});
