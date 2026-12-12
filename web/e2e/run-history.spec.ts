import { test, expect, finishedRun, planForPage } from "./fixtures";

const at = "2026-10-01T12:00:00Z";
const person = { id: "person", role: "person" };
function followUp(n: number) {
  const agent = { id: "master", role: "planner", call: n };
  return [
    { at, agent: person, kind: "turn", turn: n, text: `Check the catalog entry for book ${n}` },
    { at, agent, kind: "start", brief: "Review the book details" },
    { at, agent, kind: "text", text: `Verified catalog entry ${n}` },
    { at, agent, kind: "end", ok: true },
  ];
}

test("long conversations render a bounded set of turns and keep older requests accessible", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "long-chat", planForPage("titles"));
  const entries = Array.from({ length: 200 }, (_, i) => followUp(i + 2)).flat();
  await page.route("**/api/runs/long-chat/agents?window=recent", route =>
    route.fulfill({ json: { entries, next: entries.length, window_start: 0, has_older: false } }));
  await openFixture("/runs/long-chat");
  await expect(page.getByTestId("turn-prompt").last()).toContainText("book 201");
  await expect(page.getByTestId("past-turn")).toHaveCount(20);
  await page.setViewportSize({ width: 320, height: 720 });
  expect(await page.locator(".past-turn-head").first().evaluate(row => {
    const label = row.querySelector(".past-turn-n")!.getBoundingClientRect();
    const message = row.querySelector(".past-turn-ask")!.getBoundingClientRect();
    return label.bottom <= message.top && row.scrollWidth <= row.clientWidth;
  })).toBe(true);
  await page.getByRole("button", { name: /Show 20 earlier turns/ }).click();
  await expect(page.getByTestId("past-turn")).toHaveCount(40);
  await page.getByRole("region", { name: "Turn 161", exact: true }).getByRole("button").click();
  await expect(page.getByRole("region", { name: "Turn 161", exact: true })).toContainText("book 161");
  await openFixture("/runs/long-chat?entry=2&agent=master&turn=2&q=Verified");
  await expect(page.getByRole("region", { name: "Search result" })).toContainText("book 2");
  await expect(page.getByTestId("past-turn")).toHaveCount(21);
  await page.getByRole("button", { name: "Dismiss result" }).click();
  await expect(page.getByTestId("past-turn")).toHaveCount(20);
});

test("search pauses after a failed or stalled history read and retry resumes the same cursor", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "search-history", planForPage("authors"));
  const cursors: string[] = [];
  const errors: string[] = [];
  page.on("pageerror", e => errors.push(e.message));
  await page.route("**/api/runs/search-history/agents?*", route => {
    const before = new URL(route.request().url()).searchParams.get("before");
    if (!before) return route.fulfill({ json: { entries: followUp(3), next: 8, window_start: 4, has_older: true } });
    cursors.push(before);
    if (cursors.length === 1) return route.fulfill({ status: 503, json: { error: "internal error" } });
    if (cursors.length === 2) return route.fulfill({ json: { entries: [], next: 8, window_start: 4, has_older: true } });
    return route.fulfill({ json: { entries: followUp(2), next: 8, window_start: 0, window_end: 4, has_older: false } });
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await openFixture("/runs/search-history?entry=2&agent=master&turn=2&q=Verified");
  const history = page.getByTestId("load-older-bar");
  await expect(history.getByRole("alert")).toContainText("Couldn’t load earlier activity");
  expect(cursors).toEqual(["4"]);
  await expect(page.getByTestId("past-turn")).toHaveCount(0);
  await expect(page.getByTestId("turn-prompt").last()).toContainText("book 3");
  await history.getByRole("button", { name: "Try again" }).click();
  await expect(history.getByRole("alert")).toContainText("History didn’t advance");
  expect(cursors).toEqual(["4", "4"]);
  await history.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("region", { name: "Turn 2", exact: true }).locator(".past-turn-head")).toHaveAttribute("aria-expanded", "true");
  expect(cursors).toEqual(["4", "4", "4"]);
  expect(errors).toEqual([]);
});

test("retrying a failed first transcript read restores the thread, including the recent activity", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "history-start", planForPage("editions"));
  let failed = true;
  await page.route("**/api/runs/history-start/agents?window=recent", route => failed
    ? route.fulfill({ status: 503, json: { error: "private detail" } })
    : route.fulfill({ json: { entries: followUp(2), next: 4, window_start: 0, has_older: false } }));
  await openFixture("/runs/history-start");
  await expect(page.getByRole("alert")).toContainText("Couldn’t open the run activity");
  failed = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByTestId("turn-prompt")).toContainText("book 2");
});
