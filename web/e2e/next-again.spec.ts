import { expect, test, type Page } from "./fixtures";

const now = Math.floor(Date.now() / 1000);
const work = (id: string, over: Record<string, unknown> = {}) => ({
  id, bot_id: "taskmaster-pa", bot_name: "Taskmaster", task: "Upload the newest ad to Instagram", origin: "user", harness: "claude", model: "m", status: "done",
  created_at: now - 600, parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null, attachments: [], artifacts: [],
  final_reply: "It is posted.", stream_text: "", error: null, limit: null, verification: null, notices: [], step_count: 3, agent_count: 1, ...over,
});

async function room(page: Page, all: ReturnType<typeof work>[]) {
  const sent: Record<string, unknown>[] = [];
  await page.route("**/api/computer/sessions/*/stream*", (r) => r.fulfill({ contentType: "text/event-stream", body: ": wait\n\n" }));
  await page.route(/\/api\/computer\/sessions\/[\w-]+$/, (r) => r.fulfill({ json: all.find((s) => r.request().url().endsWith(`/${s.id}`)) }));
  await page.route("**/api/computer/sessions", (r) => {
    if (r.request().method() === "POST") {
      sent.push(r.request().postDataJSON());
      return r.fulfill({ json: { session: work("sent", { status: "running", final_reply: "" }) } });
    }
    return r.fulfill({ json: { sessions: all } });
  });
  return sent;
}

test("something said weeks ago is found from the keyboard and opened where it was said", async ({ openFixture, page }) => {
  const sent = await room(page, [work("new", { task: "And the weather?" }), work("old", { created_at: now - 60 * 86_400 })]);
  const asked: string[] = [];
  await page.route("**/api/computer/search?*", (r) => {
    const q = new URL(r.request().url()).searchParams.get("q")!;
    asked.push(q);
    return r.fulfill({ json: { hits: q.includes("newest") ? [{ session_id: "old", bot_id: "taskmaster-pa", at: now - 60 * 86_400, by: "you", snippet: "Upload the newest ad to Instagram" }] : [] } });
  });
  await openFixture("/");
  await expect(page.locator("[data-session-id=new]")).toBeVisible();
  await page.keyboard.press("Control+k");
  const box = page.getByRole("combobox", { name: "Find a bot, a page or something said" });
  await box.pressSequentially("newest", { delay: 20 });
  const hit = page.getByRole("option", { name: /Upload the newest ad/ });
  await expect(hit).toBeVisible();
  await expect(hit.locator("mark")).toHaveText("newest");
  await expect(hit).toHaveAttribute("aria-selected", "true");
  expect(asked, "one request for one pause").toEqual(["newest"]);
  await box.press("Enter");
  await expect(page).toHaveURL(/turn=old/);
  await expect(page.locator("[data-session-id=old]")).toHaveAttribute("data-marked", "true");

  // Nothing matches: Enter alone must not send a half-typed search.
  await page.keyboard.press("Control+k");
  await box.fill("zebra crossing");
  await expect(page.getByRole("option")).toHaveCount(1);
  await box.press("Enter");
  await expect(box).toBeVisible();
  expect(sent).toHaveLength(0);
  await box.press("Control+Enter");
  await expect.poll(() => sent.length).toBe(1);
  expect(JSON.stringify(sent[0])).toContain("zebra crossing");
});

test("work that went well is done again, or promised for every week", async ({ openFixture, page }) => {
  const first = work("first", { step_count: 0, final_reply: "Shall I post it now?", created_at: now - 700 });
  const sent = await room(page, [work("done", { task: "yes please", parent_session_id: "first" }), first]);
  const promised: Record<string, unknown>[] = [];
  await page.route("**/api/computer/routines", (r) => {
    if (r.request().method() !== "POST") return r.fallback();
    promised.push(r.request().postDataJSON());
    return r.fulfill({ json: { routine: { id: "rt-1", next_run_at: new Date(Date.now() + 3 * 86_400_000).toISOString() } } });
  });
  await openFixture("/");
  const turn = page.locator("[data-session-id=done]");
  await expect(turn.getByTestId("do-again")).toBeVisible();
  await expect(page.locator("[data-session-id=first]").getByTestId("do-again")).toHaveCount(0);

  await turn.getByTestId("make-routine").click();
  const form = page.getByTestId("routine-form");
  await expect(form.getByRole("textbox", { name: /each time/ })).toHaveValue("Upload the newest ad to Instagram");
  await form.getByLabel("Days").click();
  await page.getByRole("option", { name: "Every Friday" }).click();
  await form.getByLabel("Time", { exact: true }).fill("18:30");
  await form.getByRole("button", { name: "Promise it" }).click();
  await expect(page.getByTestId("routine-made")).toContainText("Taskmaster will do this next");
  expect(promised[0]).toMatchObject({ kind: "cron", schedule: "30 18 * * 5", prompt: "Upload the newest ad to Instagram", bot_id: "taskmaster-pa" });

  await turn.getByTestId("do-again").click();
  await expect.poll(() => sent.length).toBe(1);
  expect(JSON.stringify(sent[0])).toContain("Upload the newest ad to Instagram");
});

test("a lesson is shown where it was learned and can be taken back", async ({ openFixture, page }) => {
  const taught = work("taught", { task: "The whole video needs to be 9:16", job: { milestones: [], asides: [], steers: [], learned: [{ id: "mem-1", text: "Post videos in 9:16 without cropping them" }] } });
  await room(page, [taught]);
  await page.route("**/api/memories/mem-1/delete", (r) => {
    (taught as unknown as { job: { learned: unknown[] } }).job.learned = [];
    return r.fulfill({ json: { ok: true, id: "mem-1" } });
  });
  await openFixture("/");
  const lesson = page.getByTestId("learned");
  await expect(lesson).toContainText("Post videos in 9:16 without cropping them");
  await lesson.getByRole("button", { name: "Forget" }).click();
  await expect(lesson).toHaveCount(0);
});

test("the desktop's Talk key opens the talk with the last bot from any page", async ({ openFixture, page }) => {
  await room(page, [work("done")]);
  await page.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => new AudioContext().createMediaStreamDestination().stream;
  });
  await openFixture("/settings");
  await expect(page.getByTestId("rail-settings")).toBeVisible();
  const press = () => page.evaluate(() => window.dispatchEvent(new Event("taskmaster:talk")));
  await press();
  await expect(page.getByTestId("talk-view")).toBeVisible();
  await expect(page.getByTestId("talk-view"), "not a button that hides the window").toBeFocused();
  await press();
  await expect(page.getByTestId("talk-view")).toHaveCount(0);
  await page.goto(`${new URL(page.url()).origin}/?talk=1`);
  await expect(page.getByTestId("talk-view")).toBeVisible();
  expect(page.url()).not.toContain("talk=");
});

test("the Talk key is turned on in Settings, and only where the desktop has one", async ({ openFixture, page }) => {
  await page.addInitScript(() => {
    let enabled = false;
    (window as unknown as { __TAURI__: unknown }).__TAURI__ = {
      core: { invoke: async (cmd: string, args?: { enabled?: boolean }) => {
        if (cmd === "set_talk_shortcut") enabled = Boolean(args?.enabled);
        return cmd.endsWith("talk_shortcut") ? { supported: true, enabled, keys: "Super + J" } : null;
      } },
    };
  });
  await openFixture("/settings/voice");
  const key = page.getByTestId("voice-shortcut-switch");
  await expect(page.getByText("Super + J")).toBeVisible();
  await expect(key).toHaveAttribute("aria-checked", "false");
  await key.click();
  await expect(key).toHaveAttribute("aria-checked", "true");
});
