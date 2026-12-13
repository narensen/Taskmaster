import { expect, test } from "./fixtures";
import type { ComputerRoutine } from "../src/api";

test("feed watches keep the chosen bot, filters, delivery and paused state after editing", async ({ page, open, daemon }) => {
  const call = async (path: string, body?: object) => fetch(daemon.url + "/api/" + path, {
    method: body ? "POST" : "GET",
    headers: { authorization: "Bearer " + daemon.token, "content-type": "application/json" },
    body: body && JSON.stringify(body),
  });
  const list = async (): Promise<ComputerRoutine[]> => (await (await call("computer/routines")).json()).routines;
  const find = async () => (await list()).find(item => item.name === "Release notes");
  const bot = (await (await call("bots", { name: "Release editor" })).json()).bot;
  try {
    await open("/routines");
    await page.getByRole("button", {name:"New routine"}).click();
    const form = page.locator(".comp-routine-form");
    await form.getByLabel("Trigger type").selectOption("watch");
    await expect(form.getByLabel("Path to watch")).toBeVisible();
    await form.getByLabel("Trigger type").selectOption("feed");
    await expect(form.getByLabel("Path to watch")).toHaveCount(0);
    await form.getByLabel("Title").fill("Release notes");
    await form.getByRole("combobox", { name: "Bot", exact: true }).selectOption(bot.id);
    await form.getByLabel("Check feeds").selectOption("hourly");
    const urls = form.getByLabel("Feed addresses");
    await urls.fill("file:///tmp/feed");
    await form.getByLabel("Include any of").fill("release, milestone");
    await form.getByLabel("Exclude").fill("preview");
    await form.getByLabel("Instructions").fill("Draft a short reply about each stable release. Mention what changed.");
    const create = form.getByRole("button", { name: "Create watch" });
    await create.click();
    await expect(form.getByRole("alert")).toContainText("public HTTP");
    await urls.fill("http://127.0.0.1/feed");
    await form.getByRole("button", { name: "Preview matches" }).click();
    await expect(form.getByText(/Couldn’t preview/)).toBeVisible();
    await urls.fill("https://news.example.org/releases.xml");
    await page.route("**/api/computer/routines/preview", route => route.fulfill({ json: {
      scanned: 4, failed: 0, matches: [{ title: "Stable release", delivery: "alert" }],
    } }));
    await form.getByRole("button", { name: "Preview matches" }).click();
    await expect(form.getByRole("status")).toContainText("Stable release");
    expect(await find()).toBeUndefined();
    await urls.fill("https://news.example.org/releases.xml\nhttps://updates.example.org/atom");
    await expect(form.getByRole("status")).toHaveCount(0);
    await page.route("**/api/computer/routines", route => route.request().method() === "POST"
      ? route.fulfill({ status: 503, json: { error: "private diagnostic" } }) : route.continue());
    await create.click();
    await expect(form.getByRole("alert")).toContainText("Couldn’t save");
    await expect(urls).toHaveValue(/updates.example.org/);
    await page.unroute("**/api/computer/routines");
    await create.click();
    const edit = page.getByRole("button", { name: "Edit Release notes" });
    await expect(edit).toBeVisible();
    const saved = (await find())!;
    expect(saved).toMatchObject({ kind: "feed", bot_id: bot.id, schedule: "0 * * * *", watch: {
      routine_id: saved.id, include: ["release", "milestone"], exclude: ["preview"], output: "draft",
      sources: [{ url: "https://news.example.org/releases.xml" }, { url: "https://updates.example.org/atom" }],
    } });
    await page.getByText("Scan history", { exact: true }).first().click();
    await expect(page.getByText("No scans yet.")).toBeVisible();
    await page.getByRole("switch", { name: "Toggle Release notes" }).click();
    await expect.poll(async () => (await find())?.enabled).toBe(false);
    await page.reload();
    await expect(edit).toBeVisible();
    await expect(form).toHaveCount(0);
    await expect(page.getByText(/Release editor · Hourly · 2 feeds · Draft replies/)).toBeVisible();
    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
      await expect(page.getByText("Paused", { exact: true })).toBeVisible();
      expect(await page.getByTestId("routines-page").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
      if (process.env.WATCH_SHOTS && width !== 320) {
        await page.evaluate(() => document.fonts.ready);
        await page.screenshot({ path: process.env.WATCH_SHOTS + (width === 390 ? "/m-list.png" : "/d-list.png"), animations:"disabled" });
      }
    }
    await edit.click();
    await expect(form.getByLabel("Feed addresses")).toHaveValue(/releases.xml/);
    await expect(form.getByLabel("Check feeds")).toHaveValue("hourly");
    await expect(form.getByRole("combobox", { name: "Bot", exact: true })).toHaveValue(bot.id);
    await form.getByLabel("When items match").selectOption("summary");
    await form.getByLabel("Include any of").fill("security");
    await form.getByText("Connector source, filters & digest schedule").click();
    await form.getByLabel("Allow authors").fill("maintainer");
    await form.getByLabel("Block authors").fill("spam-bot");
    await form.getByLabel("Digest times (24h HH:MM)").fill("09:15, 18:00");
    await form.getByLabel("Quiet hours (HH:MM-HH:MM)").fill("22:00-07:00");
    await form.getByRole("button", { name: "Save changes" }).click();
    await expect.poll(async () => (await find())?.watch?.output).toBe("summary");
    expect(await find()).toMatchObject({
      enabled: false,
      bot_id: bot.id,
      watch: {
        include: ["security"],
        exclude: ["preview"],
        authors_allow: ["maintainer"],
        authors_block: ["spam-bot"],
        digest_times: ["09:15", "18:00"],
        quiet_hours: "22:00-07:00",
      },
    });
    await expect(page.getByText(/Digest 09:15, 18:00 · Quiet 22:00-07:00/)).toBeVisible();
    await page.getByRole("button", { name: "History" }).click();
    await expect(page.getByText("Recent executions across routines and workflows")).toBeVisible();
    const downgrade = await call("computer/routines", { id: saved.id, kind: "cron", prompt: "Check", schedule: "hourly" });
    expect(downgrade.status).toBe(400);
    expect((await find())?.kind).toBe("feed");
  } finally {
    const saved = await find();
    if (saved) await call("computer/routines/" + saved.id + "/remove", {});
    await call("bots/" + bot.id + "/delete", {});
  }
});

test("feed watch setup fits desktop and narrow phones", async ({ page, open }) => {
  await open("/routines");
  await page.getByRole("button", {name:"New routine"}).click();
  await page.getByLabel("Trigger type").selectOption("feed");
  await page.getByLabel("Title", { exact: true }).fill("Release notes");
  await page.getByLabel("Feed addresses").fill("https://news.example.org/releases.xml");
  await page.getByLabel("Include any of").fill("release, milestone");
  await page.getByLabel("Exclude").fill("preview");
  await page.getByLabel("Instructions").fill("Draft a short reply about each stable release. Mention what changed.");
  await expect(page.getByRole("combobox", {name:"Bot",exact:true})).toHaveValue("taskmaster-pa");
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    const main = page.getByTestId("routines-page");
    await main.evaluate(el => el.scrollIntoView({block:"start"}));
    await page.evaluate(() => document.fonts.ready);
    expect(await main.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.WATCH_SHOTS && width !== 320) {
      await page.screenshot({ path: process.env.WATCH_SHOTS + (width === 390 ? "/m-watch.png" : "/d-watch.png"), animations:"disabled" });
    }
    await page.getByRole("button", { name: "Create watch" }).scrollIntoViewIfNeeded();
    await expect(page.getByRole("button", { name: "Create watch" })).toBeInViewport();
  }
});

test("routine sections preserve browser history and old settings links", async ({ page, open }) => {
  await open("/routines");
  await page.getByRole("link", { name: "Saved macros" }).click();
  await expect(page).toHaveURL(/routines\?tab=macros$/);
  await page.goBack();
  await expect(page.getByRole("button", {name:"New routine"})).toBeVisible();
  await open("/routines?tab=settings");
  await expect(page).toHaveURL(/settings\?tab=computer$/);
  await expect(page.getByTestId("computer-settings-panel")).toBeVisible();
});

for (const [section, endpoint, empty] of [
  ["workflows", "workflows", "No saved workflows yet."],
  ["macros", "computer/macros", "No macros yet."],
] as const) {
  test(section + " distinguishes failed requests from empty lists", async ({ page, open }) => {
    let fail = true;
    await page.route("**/api/" + endpoint, route => fail
      ? route.fulfill({status: 503, json: {error: "private diagnostic"}})
      : route.fulfill({json: section === "workflows" ? {workflows: [], logs: []} : {macros: []}}));
    await open("/routines?tab=" + section);
    const alert = page.getByRole("alert").filter({hasText:"Couldn’t load"});
    await expect(alert).toBeVisible();
    await expect(page.getByText(empty, {exact:false})).toHaveCount(0);
    fail = false;
    await alert.getByRole("button", {name:"Try again"}).click();
    await expect(page.getByText(empty, {exact:false})).toBeVisible();
    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
      expect(await page.getByTestId("routines-page").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
      if (process.env.WATCH_SHOTS && width !== 320) {
        await page.evaluate(() => document.fonts.ready);
        await page.screenshot({ path: process.env.WATCH_SHOTS + (width === 390 ? "/m-" : "/d-") + section + ".png", animations:"disabled" });
      }
    }
  });
}
