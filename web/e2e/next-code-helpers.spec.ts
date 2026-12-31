import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** Other agents that work for the agent of a thread: called, watched, answered, and their work brought home. */
const project = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `helpers-${name}.png`) }); };
const call = (place: string, title: string, task: string) => `tool delegate ${JSON.stringify({ place, title, task })}`;

for (const theme of ["dark", "light"] as const) {
  test(`helpers work beside the agent and report to it, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    const dir = await project(page);
    await page.getByTestId("code-engine").click();
    await page.getByRole("option", { name: /Grok/i }).first().click();
    await page.getByTestId("code-input").fill([
      "I will split this in two.",
      call("own_branch", "Prices with tax", `write tax-${theme}.ts export const tax = 0.2;\nslow 60\nThe tax is in its own file.`),
      call("read_only", "Where prices are used", "slow 30\nOnly the basket uses them."),
      "Both are on their way.",
    ].join("\n"));
    await page.getByTestId("code-input").press("Enter");
    const cards = page.getByTestId("code-helper");
    await expect(cards).toHaveCount(2);
    await expect(page.getByText("still at work. It goes on when")).toBeVisible();
    await expect(page.getByRole("navigation", { name: "Coding threads" }).getByRole("button", { name: /^Where prices are used/ })).toBeVisible();
    await shot(page, theme);
    expect(await lowContrast(page)).toEqual([]);
    await expect(page.getByTestId("code-report")).toHaveCount(2, { timeout: 20_000 });
    await page.getByRole("button", { name: /Prices with tax reported/ }).click();
    await expect(page.getByText("The tax is in its own file.").last()).toBeVisible();
    await expect(cards.filter({ hasText: "Prices with tax" })).toContainText("Done");
    await shot(page, `reported-${theme}`);
    expect(await lowContrast(page)).toEqual([]);

    // The person goes to the helper and back by its name.
    await cards.filter({ hasText: "Prices with tax" }).getByRole("button").first().click();
    await expect(page.getByRole("heading", { name: "Prices with tax" })).toBeVisible();
    await expect(page.getByRole("button", { name: /^From “I will split/ })).toBeVisible();
    await shot(page, `inside-${theme}`);
    const id = decodeURIComponent(new URL(page.url()).pathname.split("/").pop()!);
    await page.getByRole("button", { name: /^From “I will split/ }).click();
    await expect(cards.first()).toBeVisible();

    await page.getByTestId("code-input").fill(`tool helper_take ${JSON.stringify({ id })}\nIt is here now.`);
    await page.getByTestId("code-input").press("Enter");
    await expect(page.getByText("It is here now.").last()).toBeVisible();
    await expect.poll(() => { try { return readFileSync(join(dir, `tax-${theme}.ts`), "utf8"); } catch { return ""; } }).toContain("0.2");
    execFileSync("sh", ["-c", "git checkout -q . && git clean -fdq"], { cwd: dir });
  });
}

test("a helper asks the person in the thread that called it, and Stop ends both", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await page.getByRole("combobox", { name: "What it may do" }).click();
  await page.getByRole("option", { name: /Ask/i }).first().click();
  await page.getByTestId("code-input").fill(`${call("own_branch", "The tests", "run npm test\nslow 400")}\nslow 300`);
  await page.getByTestId("code-input").press("Enter");
  const ask = page.getByRole("alertdialog", { name: "The helper “The tests” asks" });
  await expect(ask).toContainText("npm test");
  await shot(page, "asks");
  await ask.getByRole("button", { name: "Yes", exact: true }).click();
  await expect(ask).toHaveCount(0);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByTestId("code-helper")).toContainText("Stopped");
});
