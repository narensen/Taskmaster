import { expect, test, type Page } from "./fixtures";

const now = Math.floor(Date.now() / 1000);
const work = (id: string, over: Record<string, unknown> = {}) => ({
  id, bot_id: "taskmaster-pa", bot_name: "Taskmaster", task: "Put the site online and send Mia the link", origin: "user", harness: "claude", model: "m", status: "done",
  created_at: now - 600, parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null, attachments: [], artifacts: [],
  final_reply: "The site is online and Mia has the link.", stream_text: "", error: null, limit: null, verification: null, notices: [], step_count: 3, agent_count: 1, ...over,
});

async function room(page: Page, all: ReturnType<typeof work>[]) {
  await page.route("**/api/computer/sessions/*/stream*", (r) => r.fulfill({ contentType: "text/event-stream", body: ": wait\n\n" }));
  await page.route(/\/api\/computer\/sessions\/[\w-]+$/, (r) => r.fulfill({ json: all.find((s) => r.request().url().endsWith(`/${s.id}`)) }));
  await page.route("**/api/computer/sessions", (r) => r.fulfill({ json: { sessions: all } }));
}

test("AFK Mode is one press, says what it still asks about, and one press ends it", async ({ openFixture, page }) => {
  await room(page, [work("done")]);
  const asked: unknown[] = [];
  let fail = false;
  await page.route("**/api/bots/taskmaster-pa/afk", async (r) => {
    asked.push(r.request().postDataJSON());
    if (fail) return r.fulfill({ status: 500, json: { error: "disk is full" } });
    return r.continue();
  });
  await openFixture("/");
  const moon = page.getByRole("button", { name: "AFK Mode" });
  await expect(moon).toHaveAttribute("aria-pressed", "false");
  await moon.click();
  await expect(moon).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByTestId("afk-line")).toContainText("only asks about payments and secrets");

  // The computer kept it.
  await page.reload();
  await expect(moon).toHaveAttribute("aria-pressed", "true");
  fail = true;
  await moon.click();
  await expect(moon, "a change that did not arrive is taken back").toHaveAttribute("aria-pressed", "true");
  fail = false;
  await moon.click();
  await expect(moon).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByTestId("afk-line")).toHaveCount(0);
  expect(asked).toEqual([{ on: true }, { on: false }, { on: false }]);
});

test("what a bot said on the way stays in the chat, with what it decided and whether the goal holds", async ({ openFixture, page }) => {
  const job = {
    afk: true, asides: [], steers: [],
    said: [{ ts: now - 500, text: "The build works. Putting it online now." }, { ts: now - 400, text: "It is **online**. Writing to Mia." }],
    milestones: [{ seq: 1, ts: now - 420, kind: "step", text: "Went on while you were away: Send the link to Mia? Yes." }],
    goal: { met: true, note: "Both are done." },
  };
  await room(page, [work("done", { job })]);
  await openFixture("/");
  const turn = page.locator("[data-session-id=done]");
  await expect(turn.getByTestId("bot-said")).toHaveCount(2);
  await expect(turn.getByTestId("bot-said").nth(1).locator("strong")).toHaveText("online");
  await expect(turn.getByTestId("goal-verdict")).toContainText("the goal is reached");
  await turn.getByText("Decided one thing without you").click();
  await expect(turn.getByTestId("afk-decided")).toContainText("Send the link to Mia? Yes.");
});

test("an errand for another bot never looks like the goal, and the work above it stays in view", async ({ openFixture, page }) => {
  const errand = { afk: true, asides: [], steers: [], milestones: [], goal: { met: true } };
  await room(page, [
    work("build", { task: "Build the whole game", status: "running", final_reply: "", job: { afk: true, asides: [], steers: [], milestones: [] } }),
    ...Array.from({ length: 5 }, (_, i) => work(`note${i}`, { origin: "bot", title: "Asked by Social Man", task: "Meshy is signed in", created_at: now - 300 + i, final_reply: `Noted.\n\n${"Thanks for telling me. ".repeat(60)}`, job: errand })),
  ]);
  await openFixture("/");
  await expect(page.locator("[data-session-id=note4]")).toBeVisible();
  await expect(page.getByTestId("goal-verdict")).toHaveCount(0);
  const strip = page.getByTestId("work-above");
  await expect(strip).toContainText("Taskmaster is still working on “Build the whole game”");
  await expect(page.locator("[data-session-id=build]")).not.toBeInViewport();
  await strip.click();
  await expect(page.locator("[data-session-id=build]")).toBeInViewport();
});
