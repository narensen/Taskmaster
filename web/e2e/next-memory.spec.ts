import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "./fixtures";
import { STATE } from "./setup";

const home = () => join((JSON.parse(readFileSync(STATE, "utf8")) as { base: string }).base, "home");
/** The test's home can be on a disk with little room, which is never offered. Everything else is real. */
const offerHome = (page: Page) => page.route("**/api/memory/long", async (r) => {
  const answer = await r.fetch();
  await r.fulfill({ response: answer, json: { ...(await answer.json()), places: [{ path: home(), name: "This computer", free: 40 * 2 ** 30, total: 200 * 2 ** 30 }] } });
});

test("the person says where the memory goes, gives it a folder, finds a line in it and has it forgotten", async ({ open, page }) => {
  const papers = join(home(), "Papers");
  mkdirSync(papers, { recursive: true });
  writeFileSync(join(papers, "lease.md"), "# Lease\nThe landlord is Mrs. Adeyemi. The notice period is three months.");
  writeFileSync(join(papers, "ferry.txt"), "The ferry leaves from pier 4 at 9:05.");
  await offerHome(page);
  await open("/settings/memory");
  await page.getByTestId("memory-size").fill("1");
  await expect(page.locator(".tm-place-size")).toContainText("up to 2 GB");
  await page.getByTestId("memory-keep").click();
  const memory = page.getByTestId("long-memory");
  await expect(memory).toContainText("of 2 GB in");

  await page.getByTestId("memory-add-folder").click();
  const dialog = page.getByRole("dialog");
  await dialog.getByTestId("file-picker-folder").filter({ hasText: "Papers" }).click();
  await expect(dialog.locator("footer p")).toHaveText("Papers");
  await dialog.getByRole("button", { name: "Read this folder" }).click();
  await expect(memory).toContainText("2 documents", { timeout: 15_000 });

  await page.getByTestId("long-memory-search").fill("who is the landlord");
  const found = page.getByTestId("memory-found");
  await expect(found).toHaveCount(1);
  await expect(found.locator("mark")).toHaveText("landlord");
  await expect(found).toContainText("lease.md");
  await found.getByRole("button", { expanded: false }).click();
  await expect(found.locator(".tm-found-all")).toContainText("three months");
  await page.getByTestId("long-memory-search").fill("submarine");
  await expect(page.getByTestId("long-memory-none")).toContainText("Nothing about that is kept");

  await page.getByTestId("long-memory-search").fill("landlord");
  await found.getByRole("button", { name: "Forget lease.md" }).click();
  await found.getByRole("button", { name: "Forget", exact: true }).click();
  await expect(page.getByTestId("long-memory-none")).toBeVisible();

  await memory.getByRole("button", { name: "Turn off" }).click();
  await memory.getByRole("alert").getByRole("button", { name: "Turn off" }).click();
  await expect(page.getByTestId("memory-keep")).toBeVisible();
});

test("the bot asks where to keep things once, and takes no for an answer", async ({ open, page }) => {
  const now = Math.floor(Date.now() / 1000);
  const said: unknown[] = [];
  await page.route("**/api/memory/long", async (r) => {
    if (r.request().method() === "POST") said.push(r.request().postDataJSON());
    const declined = said.length > 0;
    await r.fulfill({ json: { on: false, declined, place: "", limit_gb: 0, folders: [], files_left: 0, trouble: "", model: null, suggested_model: "m", places: [{ path: "/home/p", name: "This computer", free: 2 ** 36, total: 2 ** 38 }] } });
  });
  const sessions = [1, 2, 3].map((n) => ({ id: `mem-${n}`, bot_id: "taskmaster-pa", bot_name: "Taskmaster", bot_avatar: "", task: `Question ${n}`, harness: "agy", model: null, status: "done", created_at: now - 100 * n, finished_at: now - 100 * n + 5, parent_session_id: null, agents: [], steps: [], agent_count: 0, step_count: 0, handoff: null, final_reply: `Answer ${n}`, error: null, attachments: [], artifacts: [], ui_previews: [], stream_text: "", origin: "user" }));
  await page.route("**/api/computer/sessions", (r) => (r.request().method() === "GET" ? r.fulfill({ json: { sessions } }) : r.continue()));
  await page.route("**/api/computer/sessions/batch", (r) => r.fulfill({ json: { sessions } }));
  await page.route(/api\/computer\/sessions\/mem-\d$/, (r) => r.fulfill({ json: sessions.find((s) => r.request().url().endsWith(s.id)) }));
  await open("/");
  const ask = page.getByTestId("ask-memory");
  await expect(ask).toContainText("Where may I keep what we do together?");
  await ask.getByTestId("memory-not-now").click();
  await expect(ask).toHaveCount(0);
  expect(said).toEqual([{ declined: true }]);
  await page.reload();
  await expect(page.getByTestId("turn-mem-1")).toBeVisible();
  await expect(ask).toHaveCount(0);
});
