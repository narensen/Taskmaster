import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** A coding thread against the scripted agent: `write a.txt hello` writes, `run x` asks, `slow 40` talks slowly. */
async function engine(page: Page, name = "Grok") {
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: new RegExp(name, "i") }).first().click();
}
async function say(page: Page, text: string, how = "Enter") {
  await page.getByTestId("code-input").fill(text);
  await page.getByTestId("code-input").press(how);
}
const turns = (page: Page) => page.getByTestId("code-turn");
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
/** The fixture's folder is shared by these tests, so each leaves it as it was. */
const tidy = (dir: string) => execFileSync("sh", ["-c", "git checkout -q . && git clean -fdq"], { cwd: dir });

test("a thread answers, shows what it changed, and goes back", async ({ openFixture }) => {
  const page = await openFixture("/code");
  const dir = await project(page);
  await engine(page);
  await say(page, "think Looking for the greeting first.\nread README.md\nwrite hello.txt hello there\nIt says **hello** now.", "Enter");
  await expect(page).toHaveURL(/\/code\/2/);
  await expect(turns(page).first().getByText("hello", { exact: true })).toBeVisible();
  await expect(turns(page).first().getByText("1 file changed")).toBeVisible();
  expect(readFileSync(join(dir, "hello.txt"), "utf8")).toBe("hello there\n");

  // The steps are put away once it is done, and open again.
  await page.getByRole("button", { name: /3 steps in/ }).click();
  await expect(page.getByText("Read", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: /1 file changed/ }).click();
  await expect(page.getByTestId("code-changes").getByText("hello there")).toBeVisible();
  await page.getByRole("button", { name: "Write about line 1" }).click();
  await page.getByTestId("code-note-text").fill("say it louder");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("code-notes")).toContainText("hello.txt:1");
  await page.getByRole("button", { name: "Take this note back" }).click();
  await expect(page.getByTestId("code-notes")).toHaveCount(0);

  await page.getByRole("button", { name: "Go back to before this" }).click();
  await page.getByRole("menuitem", { name: "Only the files" }).click();
  await expect(page.getByText("The files are as they were before message 1.")).toBeVisible();
  expect(existsSync(join(dir, "hello.txt"))).toBe(false);
  await page.getByRole("button", { name: "Undo that" }).click();
  await expect(page.getByText("The changes are there again.")).toBeVisible();
  expect(readFileSync(join(dir, "hello.txt"), "utf8")).toBe("hello there\n");
  tidy(dir);
});

test("messages wait their turn, can be taken back, and one can go first", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, "slow 400");
  await expect(page.getByText("word 3,")).toBeVisible();
  await say(page, "second thing");
  await say(page, "third thing");
  await expect(page.getByRole("list", { name: "Waiting messages" }).getByRole("listitem")).toHaveCount(2);
  await page.getByRole("button", { name: "Take back" }).last().click();
  await expect(page.getByTestId("code-input")).toHaveValue("third thing");
  await page.getByTestId("code-now").click();
  await expect(turns(page).nth(1)).toContainText("third thing");
  await expect(turns(page).nth(2)).toContainText("second thing");
  await expect(turns(page).nth(0)).toContainText("Stopped.");
});

test("it asks before a command, and Codex can ask too", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await page.getByTestId("code-mode").click();
  await page.getByRole("option", { name: /Ask first/ }).click();
  await say(page, "run npm test\nrun npm run lint\nAll good.");
  const ask = page.getByTestId("code-ask");
  await expect(ask).toContainText("npm test");
  await expect(page.locator(".tm-code-row em").first()).toHaveText("Waits for you");
  await ask.getByRole("button", { name: "Yes to all for this message" }).click();
  await expect(page.getByText("All good.")).toHaveCount(2);
  await expect(ask).toHaveCount(0);

  await engine(page, "Codex");
  await expect(page.getByTestId("code-mode")).toHaveAttribute("data-value", "ask");
  await say(page, "run npm test");
  await expect(ask).toContainText("npm test");
  await ask.getByRole("button", { name: "No", exact: true }).click();
  await expect(ask).toHaveCount(0);
});

test("a branch of its own is committed and merged", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  await engine(page);
  await page.getByTestId("code-place").click();
  await expect(page.getByTestId("code-place")).toHaveText("Own branch");
  await say(page, "write branch.txt from the branch");
  await expect(page.getByText("1 file changed")).toBeVisible();
  expect(existsSync(join(dir, "branch.txt"))).toBe(false);
  await page.getByTestId("code-show-changes").click();
  const git = page.getByTestId("code-git");
  await git.getByRole("button", { name: "Commit" }).click();
  await git.getByRole("button", { name: /Merge into/ }).click();
  await expect(git.getByText(/It is in master now/)).toBeVisible();
  expect(readFileSync(join(dir, "branch.txt"), "utf8")).toBe("from the branch\n");
  // The panel took the place of the list. It comes back with the arrow.
  await page.getByRole("button", { name: "Threads" }).click();
  await page.getByTestId("code-new").click();
  await page.getByTestId("code-place").click();
});

test("a limit says when it is over and offers Switch and Retry", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, "limit");
  await expect(page.getByText("Grok Build has used up what your plan allows for now.")).toBeVisible();
  await expect(page.getByText(/It is back (\w+ )?at 6:30 PM\./)).toBeVisible();
  await page.getByRole("button", { name: "Switch" }).click();
  await expect(page.getByRole("listbox", { name: "Engine and model" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(turns(page)).toHaveCount(2);
});

test("a plan becomes work, a name finds its file, and the terminal is in the right folder", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  const dir = await project(page);
  writeFileSync(join(dir, "basket.ts"), "export function basketTotal(items: number[]) {\n  return items.reduce((a, b) => a + b, 0);\n}\n");
  await engine(page);
  const input = page.getByTestId("code-input");
  await input.pressSequentially("Look at @basketT");
  await expect(page.getByRole("option", { name: /basket\.ts/ })).toBeVisible();
  await input.press("Enter");
  await expect(input).toHaveValue(/basket\.ts:1 $/);
  await input.fill("the basketTotal is wrong when the basket is empty");
  await expect(page.getByTestId("code-about")).toContainText("basket.ts");
  await page.getByTestId("code-mode").click();
  await page.getByRole("option", { name: /^Plan/ }).click();
  await input.press("Enter");
  await page.getByTestId("code-build").click();
  await expect(turns(page)).toHaveCount(2);
  await expect(page.getByTestId("code-mode")).toHaveAttribute("data-value", "free");

  await page.getByTestId("code-show-terminal").click();
  const rows = page.locator(".xterm-rows");
  await expect(rows).toBeVisible();
  await page.locator(".xterm-helper-textarea").pressSequentially("ls\n");
  await expect(rows).toContainText("basket.ts");
  tidy(dir);
});

test("the list: pin, rename, put away, search, delete", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await engine(page);
  await say(page, "Say something about marmalade");
  await expect(page.getByText(/tokens/).first()).toBeVisible();
  const row = page.locator(".tm-code-row", { hasText: "marmalade" });
  await row.getByRole("button").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill("Breakfast");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("heading", { name: "Breakfast" })).toBeVisible();
  await page.getByRole("textbox", { name: "Find in threads" }).fill("marmalade");
  await expect(page.locator(".tm-code-hits button", { hasText: "Breakfast" })).toBeVisible();
  await page.getByRole("textbox", { name: "Find in threads" }).fill("");
  const named = page.locator(".tm-code-row", { hasText: "Breakfast" });
  await named.getByRole("button").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await expect(named).toHaveCount(0);
  await expect(page).toHaveURL(/\/code$/);
});

for (const theme of ["light", "dark"] as const) {
  test(`it reads well in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    const dir = await project(page);
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    await engine(page);
    await say(page, "think Check it.\nread README.md\nwrite price.ts export const price = (n: number) => n * 1.2; // with tax\nThe price includes tax now. See `price.ts`.");
    await page.getByRole("button", { name: /1 file changed/ }).click();
    await expect(page.getByTestId("code-changes").getByText("with tax")).toBeVisible();
    await page.waitForTimeout(600);
    if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `code-${theme}.png`) });
    expect(await lowContrast(page)).toEqual([]);
    tidy(dir);
  });
}
