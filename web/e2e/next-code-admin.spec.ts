import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** The card for a password or a key. The fixture's `sudo` takes "good" and gives no rights at all. */
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `admin-${name}.png`) }); };
const say = async (page: Page, text: string) => {
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: /Grok/i }).first().click();
  await page.getByTestId("code-input").fill(text);
  await page.getByTestId("code-input").press("Enter");
};

for (const theme of ["dark", "light"] as const) {
  test(`a command as administrator, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    await say(page, `tool run_as_admin ${JSON.stringify({ command: "echo removed && rm -f /tmp/tm-nothing-here", reason: "The build needs a clean cache." })}\nIt is clean now.`);
    const card = page.getByTestId("admin-card");
    await expect(card).toContainText("echo removed && rm -f /tmp/tm-nothing-here");
    await expect(card).toContainText("The build needs a clean cache.");
    await expect(card).toContainText("Deletes files.");
    await page.waitForTimeout(500);
    await shot(page, theme);
    expect(await lowContrast(page)).toEqual([]);
    await page.getByTestId("admin-password").fill("bad");
    await page.getByTestId("admin-password").press("Enter");
    await expect(card.getByRole("alert")).toHaveText("That password was not right. 2 tries are left.");
    await expect(page.getByTestId("admin-password")).toBeFocused();
    await shot(page, `wrong-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.keyboard.type("good");
    await page.keyboard.press("Enter");
    await expect(page.getByText("It is clean now.").last()).toBeVisible();
    await expect(card).toHaveCount(0);
    await page.getByRole("button", { name: /^Ran as administrator/ }).click();
    await expect(page.getByText("removed", { exact: true })).toBeVisible();
    expect(await page.content()).not.toContain("good");
  });
}

test("a key is handed over without the agent seeing it, and No is an answer", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await say(page, `tool ask_for_secret ${JSON.stringify({ name: "NPM_TOKEN", label: "Your npm token", reason: "To publish the package.", url: "https://www.npmjs.com/settings/tokens" })}\nI have it.`);
  const card = page.getByTestId("admin-card");
  await expect(card.getByRole("heading")).toHaveText("Your npm token");
  await expect(card.getByRole("link")).toHaveText(/Get it at www\.npmjs\.com/);
  await shot(page, "key");
  await page.getByTestId("admin-password").fill("npm-value-123");
  await card.getByRole("button", { name: "Hand it over" }).click();
  await expect(page.getByText("I have it.").last()).toBeVisible();
  expect(await page.content()).not.toContain("npm-value-123");

  await page.getByTestId("code-input").fill(`tool run_as_admin ${JSON.stringify({ command: "echo no", reason: "Try." })}\nThen not.`);
  await page.getByTestId("code-input").press("Enter");
  await card.getByRole("button", { name: "No", exact: true }).click();
  await expect(page.getByText("Then not.").last()).toBeVisible();
  await page.getByRole("button", { name: /^Ran as administrator/ }).click();
  await expect(page.getByText("The person said no.")).toBeVisible();
});

for (const theme of ["dark", "light"] as const) {
  test(`a command with the person's own sign-ins, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    const push = `tool run_as_me ${JSON.stringify({ command: `echo pushed-${theme}`, reason: "To push the branch for review." })}\nIt is pushed.`;
    await say(page, push);
    const card = page.getByTestId("admin-card");
    await expect(card).toContainText("Run this as you?");
    await expect(page.getByTestId("admin-password")).toHaveCount(0);
    await page.waitForTimeout(500);
    await shot(page, `outside-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await card.getByRole("button", { name: "Always here" }).click();
    await expect(page.getByText("It is pushed.").last()).toBeVisible();
    await page.getByRole("button", { name: /^Ran as you/ }).click();
    await expect(page.getByText(`pushed-${theme}`, { exact: true })).toBeVisible();
    // The same one again needs no card.
    await page.getByTestId("code-input").fill(push);
    await page.getByTestId("code-input").press("Enter");
    await expect(page.getByRole("button", { name: /^Ran as you/ })).toHaveCount(2);
    await expect(page.getByText("It is pushed.", { exact: true })).toHaveCount(2);
    await expect(card).toHaveCount(0);
  });

  test(`a tool of the person's own server, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
    await page.reload();
    await say(page, `theirs mcp__claude_ai_Linear__create_issue ${JSON.stringify({ title: "Voucher takes too much", labels: ["bug"] })}\nFiled.`);
    const card = page.getByTestId("code-ask");
    await expect(card).toContainText("wants to use create issue of Linear");
    await expect(card).toContainText("title: Voucher takes too much");
    await expect(page.getByText("Using Linear:")).toBeVisible();
    await page.waitForTimeout(500);
    await shot(page, `theirs-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await card.getByRole("button", { name: "Yes", exact: true }).click();
    await expect(page.getByText("Filed.", { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Used Linear: create issue/ })).toBeVisible();
  });
}
