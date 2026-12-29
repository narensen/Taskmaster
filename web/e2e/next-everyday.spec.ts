import { existsSync, mkdirSync, readdirSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "./fixtures";
import { STATE } from "./setup";

const home = () => join((JSON.parse(readFileSync(STATE, "utf8")) as { base: string }).base, "home");
const SHOTS = process.env.EVERYDAY_SHOTS;
const shot = async (page: Page, name: string) => {
  if (!SHOTS) return;
  await page.waitForTimeout(500);
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForTimeout(1300);
    await page.screenshot({ path: `${SHOTS}/${name}-${scheme}.png` });
  }
  await page.emulateMedia({ colorScheme: "light" });
};

test("the first job sorts a real folder without any AI, and one press puts it back", async ({ open, page }) => {
  const dir = join(home(), "Downloads");
  mkdirSync(dir, { recursive: true });
  const names = ["trip.jpg", "cat.png", "sunset.heic", "tax.pdf", "lease.docx", "budget.xlsx", "talk.pptx", "film.mp4", "song.mp3", "photos.zip", "app.deb", "readme.unknown"];
  const old = Date.now() / 1000 - 3600;
  for (const [i, n] of names.entries()) {
    writeFileSync(join(dir, n), "x".repeat(900 * (i + 1)));
    utimesSync(join(dir, n), old, old);
  }
  // The tests share one home, and another one may have talked to the bot already.
  await page.route("**/api/computer/sessions", (r) => r.fulfill({ json: { sessions: [] } }));
  await page.route("**/api/computer/first", async (r) => {
    const answer = await r.fetch();
    await r.fulfill({ response: answer, json: { ...(await answer.json()), fresh: true } });
  });
  await open("/");
  const first = page.getByTestId("first-run");
  await expect(first).toContainText("Your Downloads folder has 11 loose files. Shall I sort them?");
  await expect(first.getByRole("heading").first()).toBeInViewport();
  await shot(page, "first");
  await first.getByRole("button", { name: /^Installers/ }).click();
  await first.getByTestId("first-sort").click();
  await expect(first).toContainText("10 files sorted");
  expect(existsSync(join(dir, "Pictures/cat.png")) && existsSync(join(dir, "app.deb")) && !existsSync(join(dir, "tax.pdf"))).toBe(true);
  await shot(page, "sorted");

  // The same job stands in History, with every file and its own way back.
  await page.getByTestId("rail-history").click();
  const job = page.locator(".tm-ed-job").filter({ hasText: "Sorted Downloads" });
  await expect(job).toContainText("10 files");
  await job.getByRole("button", { expanded: false }).click();
  await expect(job.locator(".tm-ed-files li")).toHaveCount(10);
  await shot(page, "history");
  await job.getByRole("button", { name: "Put back Downloads/Documents/tax.pdf" }).click();
  await expect(job).toContainText("10 files, 1 put back");
  expect(existsSync(join(dir, "tax.pdf"))).toBe(true);
  // One was changed by hand since. It stays, and that is said.
  writeFileSync(join(dir, "Music/song.mp3"), "a new recording");
  await job.getByTestId("history-undo").click();
  await expect(page.getByRole("status")).toContainText("8 files put back. song.mp3: it was changed since, so it stays.");
  expect(readdirSync(dir).sort()).toEqual([...names.filter((n) => n !== "song.mp3"), "Music"].sort());
});

test("something is shown once, corrected, kept and started again with other values", async ({ open, page }) => {
  await open("/");
  await page.getByTestId("teach-open").click();
  await expect(page.getByTestId("teach")).toContainText("never read");
  await shot(page, "teach");
  await page.getByTestId("teach-start").click();
  const watch = page.getByTestId("teach-watch");
  for (const text of ["Open the invoice sheet", "Send it to the client of the month"]) {
    await watch.getByLabel("A note for the bot").fill(text);
    await watch.getByRole("button", { name: "Add" }).click();
    await expect(watch.getByRole("log")).toContainText(`Note: ${text}`);
  }
  await shot(page, "watch");
  await page.getByTestId("teach-done").click();
  // No engine is signed in here, so the plain list is offered instead of nothing.
  const edit = page.getByTestId("teach-edit");
  await expect(edit).toContainText("engine did not answer");
  await edit.getByLabel("Name", { exact: true }).fill("Send the monthly invoice");
  await edit.getByLabel(/^Steps/).fill("Open the invoice sheet\nSend it to {client}");
  await edit.getByRole("button", { name: "Add one" }).click();
  await edit.getByLabel("What it is").fill("client");
  await edit.getByLabel("Usual value of client").fill("Kim");
  await shot(page, "edit");
  await edit.getByRole("button", { name: "Keep it" }).click();
  await shot(page, "recipes");

  let asked: unknown = null;
  await page.route("**/api/computer/recipes/*/run", (r) => { asked = r.request().postDataJSON(); return r.fulfill({ json: { id: "x" } }); });
  await page.getByTestId("teach").getByRole("button", { name: /^Send the monthly invoice/ }).click();
  await page.getByTestId("teach-run").getByLabel("client").fill("Robin");
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByTestId("teach-run")).toHaveCount(0);
  expect(asked).toEqual({ inputs: { client: "Robin" } });
});

test("a bot goes to a friend as a link, and is read before it is added", async ({ open, page, daemon, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const made = await fetch(`${daemon.url}/api/bots`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${daemon.token}` },
    body: JSON.stringify({ name: "Invoice Fox", tagline: "Bills that send themselves", instructions: "Write bills.\nSend a copy to kim@example.com.", model_3d: "rex", harness: "claude" }),
  });
  const id = ((await made.json()) as { id?: string; bot?: { id: string } });
  const botId = id.id ?? id.bot!.id;
  await open(`/bot/${botId}`);
  await page.getByTestId("room-menu-btn").click();
  await page.getByTestId("bot-menu-share").click();
  const share = page.getByTestId("share-bot");
  await expect(share.getByRole("note")).toContainText("Send a copy to kim@example.com");
  await shot(page, "share");
  await share.getByTestId("share-copy").click();
  await expect(share.getByTestId("share-copy")).toHaveText("Copied");
  const link = await page.evaluate(() => navigator.clipboard.readText());
  expect(link).toMatch(/^https:\/\/github\.com\/narensen\/Taskmaster#bot=[\w-]+$/);
  await page.keyboard.press("Escape");
  await expect(share).toHaveCount(0);

  await page.getByTestId("rail-new-bot-btn").click();
  await page.getByTestId("new-bot-friend").click();
  const add = page.getByTestId("add-bot");
  await add.getByLabel("The link").fill(link.slice(0, -30));
  await expect(add.getByRole("alert")).toContainText("a part of it is missing");
  await add.getByLabel("The link").fill(link);
  await expect(add).toContainText("Somebody else wrote this.");
  await expect(add).toContainText("Write bills.");
  await shot(page, "add");
  await add.getByTestId("add-bot-go").click();
  await expect(add).toHaveCount(0);
  await expect(page).not.toHaveURL(new RegExp(`${botId}$`));
  const bots = (await (await fetch(`${daemon.url}/api/bots`, { headers: { authorization: `Bearer ${daemon.token}` } })).json()) as { bots: { id: string; name: string; harness: string }[] };
  const added = bots.bots.filter((b) => b.name.startsWith("Invoice Fox") && b.id !== botId);
  expect(added.map((b) => b.harness)).toEqual([""]);
});

test("the screen is used without GNOME's question only after the switch, and it is kept", async ({ open, page }) => {
  await page.route("**/api/computer/status", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...(await res.json()), wayland: "wayland-0" } });
  });
  await open("/settings/advanced");
  const given = page.getByTestId("screen-without-asking");
  await expect(given).toHaveAttribute("aria-checked", "false");
  await given.scrollIntoViewIfNeeded();
  await given.click();
  await expect(given).toHaveAttribute("aria-checked", "true");
  await shot(page, "screen");
  await page.reload();
  await expect(given).toHaveAttribute("aria-checked", "true");
  await given.click();
  await expect(given).toHaveAttribute("aria-checked", "false");
});
