import { rmSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { expect, lowContrast, test } from "./fixtures";

/** The live line to an engine: it asks, plans, listens while it works, and forgets what was taken back. */
const shot = async (page: Page, name: string) => { if (process.env.SHOTS_DIR) await page.screenshot({ path: join(process.env.SHOTS_DIR, `live-${name}.png`) }); };
const folder = (page: Page) => page.evaluate(async () => {
  const r = await fetch("/api/code", { headers: { authorization: `Bearer ${localStorage.getItem("taskmaster.token")}` } });
  return ((await r.json()) as { projects: { path: string }[] }).projects[0]!.path;
});
const themes = ["dark", "light"] as const;
const choices = JSON.stringify([
  { title: "Prices", text: "How should the shop round prices?", choices: [["To the cent", "Half up, as the receipts do"], ["To five cents", "As cash is paid here"], ["Not at all", ""]] },
  { title: "Checks", text: "What should be tested?", several: true, choices: [["The basket", ""], ["The receipt", ""], ["Refunds", ""]], free: false },
  { title: "Bank", text: "What is the key of the test account?", secret: true },
]);

async function fresh(page: Page, theme: string, engine = /^Codex/) {
  await page.evaluate((t) => localStorage.setItem("taskmaster.next.theme", t), theme);
  await page.reload();
  await page.getByTestId("code-engine").click();
  await page.getByRole("option", { name: engine }).first().click();
}
const say = async (page: Page, text: string) => {
  await page.getByTestId("code-input").fill(text);
  await page.getByTestId("code-input").press("Enter");
};

for (const theme of themes) {
  test(`it asks with choices, and its list and subagents are seen, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await fresh(page, theme);
    await say(page, ["list +Read the basket|*Ask how to round|-Write the change|-Test it", "inside find where prices are added", `ask ${choices}`, "list +Read the basket|+Ask how to round|*Write the change|-Test it", "listen", "list +Read the basket|+Ask how to round|+Write the change|+Test it", "All of it is in."].join("\n"));
    const card = page.getByTestId("code-question");
    await expect(card).toContainText("How should the shop round prices?");
    await expect(page.getByTestId("code-plan")).toContainText("Ask how to round");
    await page.getByTestId("code-plan").getByRole("button").click();
    await shot(page, `question-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.keyboard.press("2");
    await expect(card).toContainText("What should be tested?");
    await page.keyboard.press("1");
    await page.keyboard.press("3");
    await shot(page, `several-${theme}`);
    await card.getByRole("button", { name: "Next" }).click();
    await card.getByLabel("What is the key of the test account?").fill("abc123");
    await shot(page, `secret-${theme}`);
    await page.keyboard.press("Enter");
    await expect(page.getByText("To five cents; The basket and Refunds; a secret of 6 letters")).toBeVisible();
    await expect(page.getByText("abc123")).toHaveCount(0);

    // It hears the person while it works.
    await say(page, "use the helper in money.ts");
    await expect(page.getByTestId("code-mid")).toContainText("use the helper in money.ts");
    await expect(page.getByText("I heard: use the helper in money.ts")).toBeVisible();
    await expect(page.getByText("All of it is in.").last()).toBeVisible();
    await expect(page.getByTestId("code-memory")).toBeVisible();
    await shot(page, `done-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.getByRole("button", { name: /^(Worked|\d+ steps)/ }).first().click();
    await page.getByTestId("code-sub").first().getByRole("button").first().click();
    await expect(page.getByText("I looked into it: find where prices are added.")).toBeVisible();
    await shot(page, `open-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
  });

  test(`a message is taken back, and a thread is split in two, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await fresh(page, theme);
    await say(page, "The first thing.");
    await expect(page.getByTestId("code-split")).toHaveCount(1);
    await say(page, `write taken-${theme}.ts export const x = 1;\nThe second thing.`);
    await expect(page.getByTestId("code-split")).toHaveCount(2);
    await page.getByTestId("code-back").last().click();
    await shot(page, `back-${theme}`);
    await page.getByRole("menuitem", { name: "The message and the files" }).click();
    await expect(page.getByTestId("code-cut")).toContainText("A message was taken back, and the files with it");
    await expect(page.getByTestId("code-input")).toHaveValue(/The second thing/);
    await expect(page.getByTestId("code-show-changes")).toHaveText("Changes");
    await shot(page, `cut-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.getByTestId("code-cut").getByRole("button", { name: "Undo" }).click();
    await expect(page.getByTestId("code-cut")).toHaveCount(0);
    const was = page.url();
    await page.getByTestId("code-split").first().click();
    await expect.poll(() => page.url()).not.toBe(was);
    await expect(page.getByText("Split off from")).toBeVisible();
    await expect(page.getByText("The second thing.")).toHaveCount(0);
    await shot(page, `split-${theme}`);
    await say(page, "Another way.");
    await expect(page.getByTestId("code-split")).toHaveCount(2);
    rmSync(join(await folder(page), `taken-${theme}.ts`), { force: true });
  });

  test(`commands, a full memory and a limit are said, in ${theme}`, async ({ openFixture }) => {
    const page = await openFixture("/code/new");
    await fresh(page, theme);
    await say(page, "fill 176000\nleft 91\nMuch was read.");
    await expect(page.getByTestId("code-left")).toContainText("91% of what your plan with Codex");
    await expect(page.getByTestId("code-memory")).toContainText("%");
    await page.getByTestId("code-input").fill("/");
    const list = page.getByRole("listbox", { name: "Commands" });
    await expect(list.getByRole("option", { name: /review/ })).toBeVisible();
    await page.waitForTimeout(300);
    await shot(page, `commands-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.getByTestId("code-input").fill("");
    await page.getByTestId("code-memory").click();
    await expect(page.getByText("The conversation is shorter now.")).toBeVisible();
    await expect(page.getByTestId("code-memory")).not.toContainText("%");
    await shot(page, `shorter-${theme}`);
    await say(page, "limit");
    await expect(page.getByRole("button", { name: /^Go on (\w+ )?at/ })).toBeVisible();
    await page.getByRole("button", { name: /^Go on (\w+ )?at/ }).click();
    await expect(page.getByText(/Goes on by itself (\w+ )?at/)).toBeVisible();
    await shot(page, `later-${theme}`);
    expect(await lowContrast(page)).toEqual([]);
    await page.getByRole("button", { name: "Do not" }).click();
  });
}

test("a no can say what to do instead, and Always here is remembered", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await fresh(page, "dark");
  await page.getByRole("combobox", { name: "What it may do" }).click();
  await page.getByRole("option", { name: /Ask/i }).first().click();
  await say(page, "run npm install left-pad\nrun make lint-all\nrun make lint-all");
  const ask = page.getByTestId("code-ask");
  await expect(ask).toContainText("left-pad");
  await ask.getByLabel("Or say what to do instead").fill("Write it by hand.");
  await shot(page, "instead");
  await ask.getByRole("button", { name: "Tell it" }).click();
  await expect(ask).toContainText("make lint-all");
  await ask.getByRole("button", { name: "Always here" }).click();
  await expect(ask).toHaveCount(0);
  await expect(page.getByText("AskUserQuestion")).toHaveCount(0);
  await expect(page.getByTestId("code-split")).toBeVisible();
});

test("Stop ends the turn and the same agent goes on; After this waits", async ({ openFixture }) => {
  const page = await openFixture("/code/new");
  await fresh(page, "light");
  await say(page, "slow 400");
  await expect(page.getByText(/word 3,/)).toBeVisible();
  await page.getByTestId("code-input").fill("Then this.");
  await page.getByTestId("code-after").click();
  await expect(page.getByRole("list", { name: "Waiting messages" })).toContainText("Then this.");
  await page.waitForTimeout(400);
  await shot(page, "after");
  await page.getByTestId("code-stop").click();
  await expect(page.locator("[data-went=stopped]")).toBeVisible();
  await page.getByRole("button", { name: "Send the first one" }).click();
  await expect(page.getByTestId("code-split")).toHaveCount(2);
});
