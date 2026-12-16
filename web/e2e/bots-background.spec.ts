import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test, expect } from "./fixtures";

// A bot job runs in the background: the chat answers questions mid-run from the job's
// milestones, Steer and Stop are separate actions on one collapsed card, and nothing
// interrupts the worker unless asked. Set SHOTS_DIR to save screenshots.
const here = dirname(fileURLToPath(import.meta.url));
const screenPng = readFileSync(join(here, "assets/job-screen.png")).toString("base64");
const shotsDir = process.env.SHOTS_DIR;

test("a running bot job is one card: ask without interrupting, steer, stop", async ({ open, page }) => {
  const now = Math.floor(Date.now() / 1000);
  let asked = "";
  let steered = "";
  let cancelled = false;
  let started: string | null = null;
  const session = {
    id: "comp-job-1",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    bot_avatar: "/icon.png",
    task: "Open my Google Classroom, go to IPR Unit PPTs, and download each PDF into a folder in Downloads",
    harness: "agy",
    model: "gemini-4-hydrogen-high",
    status: "running",
    created_at: now - 134,
    parent_session_id: null,
    agents: [{ id: "main", name: "Main Agent", role: "coordinator", task: "", harness: "agy", model: null, status: "working", activity: [], report: "" }],
    steps: Array.from({ length: 18 }, (_, i) => ({
      seq: i + 1,
      ts: now - 130 + i * 7,
      agent: "Main Agent",
      tool: "taskmaster__computer_act",
      summary: i === 17 ? "click (420, 300) [+screen]" : "batch [+screen]",
      ok: true,
    })),
    handoff: null,
    latest_screen: { mime: "image/png", data: screenPng, info: "screen 1920x1080 · Google Chrome" },
    final_reply: "",
    error: null,
    job: {
      milestones: [
        { seq: 1, ts: now - 120, text: "Opened classroom.google.com", kind: "progress" },
        { seq: 2, ts: now - 70, text: "Found IPR Unit PPTs", kind: "progress" },
        { seq: 3, ts: now - 20, text: "Downloading 5 PDFs", kind: "progress" },
      ],
      asides: [] as { ts: number; question: string; answer: string; source: string }[],
      steers: [] as { ts: number; text: string; state: string }[],
    },
  };

  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body: unknown) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
    if (url.pathname.endsWith("/stream")) {
      await route.fulfill({ status: 200, headers: { "Content-Type": "text/event-stream" }, body: ": keepalive\n\n" });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "GET") {
      await json({
        sessions: [
          {
            id: session.id,
            bot_id: session.bot_id,
            bot_name: session.bot_name,
            bot_avatar: session.bot_avatar,
            task: session.task,
            harness: session.harness,
            model: session.model,
            status: session.status,
            created_at: session.created_at,
            parent_session_id: null,
            agent_count: 1,
            step_count: session.steps.length,
            status_line: "Working",
            latest_milestone: "Downloading 5 PDFs",
          },
        ],
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "POST") {
      started = String(JSON.parse(req.postData() || "{}").task ?? "");
      await json(session);
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-1/ask") {
      asked = String(JSON.parse(req.postData() || "{}").question ?? "");
      const aside = {
        ts: now,
        question: asked,
        answer:
          "Still working (2m 14s, 18 actions). Latest checkpoint: Downloading 5 PDFs. Before that: Opened classroom.google.com, then Found IPR Unit PPTs. Right now it's clicking on the page.",
        source: "digest",
      };
      session.job.asides = [...session.job.asides, aside];
      await json({ aside, session: null });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-1/steer") {
      steered = String(JSON.parse(req.postData() || "{}").text ?? "");
      session.job.steers = [{ ts: now, text: steered, state: "queued" }];
      await json({ outcome: "queued" });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-1/cancel") {
      cancelled = true;
      await json({ ok: true });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-1") {
      await json(session);
      return;
    }
    await route.continue();
  });

  await open("/computer");
  const card = page.getByTestId("bot-job-card");
  await expect(card).toBeVisible();
  await expect(page.getByTestId("comp-reasoning-trail")).toHaveCount(0);
  await expect(page.getByTestId("comp-bot-thinking-badge")).toHaveCount(0);
  await expect(page.getByTestId("bot-job-status")).toContainText(/Working for \d+m \d+s, 18 actions/);
  await expect(page.getByTestId("bot-job-milestone")).toHaveText("Downloading 5 PDFs");
  await expect(page.getByTestId("bot-job-thumb")).toBeVisible();
  // Plain text status, no pill chrome.
  const statusBg = await page.getByTestId("bot-job-status").evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(statusBg === "rgba(0, 0, 0, 0)" || statusBg === "transparent").toBeTruthy();
  if (shotsDir) await page.screenshot({ path: join(shotsDir, "1-bot-chat-running-card.png") });

  // Ask mid-run: answered from milestones, no new turn, no steer, no stop.
  const composer = page.getByLabel("Bot message");
  await composer.fill("progress?");
  await composer.press("Enter");
  await expect(page.getByTestId("bot-job-asides")).toContainText("Latest checkpoint: Downloading 5 PDFs.");
  expect(asked).toBe("progress?");
  expect(started).toBeNull();
  expect(steered).toBe("");
  expect(cancelled).toBe(false);
  if (shotsDir) await page.screenshot({ path: join(shotsDir, "2-ask-progress-answered.png") });

  // Expand: milestone list and the larger live screen.
  await page.getByTestId("bot-job-toggle").click();
  await expect(page.getByTestId("bot-job-milestones")).toContainText("Found IPR Unit PPTs");
  await page.getByTestId("bot-job-thumb").click();
  if (shotsDir) await card.screenshot({ path: join(shotsDir, "3-job-card-expanded.png") });

  await expect(card.locator(".job-goal")).toContainText(session.task);
  await page.setViewportSize({ width: 360, height: 740 });
  await expect(card.locator(".job-screen")).toHaveCount(0);
  expect(await card.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  if (shotsDir) await page.screenshot({ path: join(shotsDir, "mobile-progress.png") });
  await page.getByTestId("bot-job-thumb").click();
  const capture = page.getByRole("dialog", { name: "Captured computer screen" });
  await expect(capture.getByRole("img", { name: "Saved desktop capture" })).toBeInViewport();
  await expect(capture.getByLabel("Tap to control")).toHaveCount(0);
  await capture.getByRole("button", { name: "Exit full screen" }).click();
  await page.setViewportSize({ width: 1360, height: 860 });

  // Steer is its own action and keeps the run going.
  await page.getByTestId("bot-job-steer").click();
  await page.getByTestId("bot-job-steer-input").fill("Put them in Downloads/IPR");
  await page.getByTestId("bot-job-steer-input").press("Enter");
  await expect.poll(() => steered).toBe("Put them in Downloads/IPR");
  await expect(page.getByTestId("bot-job-queued")).toContainText("Put them in Downloads/IPR");
  expect(cancelled).toBe(false);
  if (shotsDir) await card.screenshot({ path: join(shotsDir, "4-steer-queued.png") });

  // /steer in the composer steers too.
  await composer.fill("/steer skip unit 5");
  await composer.press("Enter");
  await expect.poll(() => steered).toBe("skip unit 5");

  // Stop is separate.
  await page.getByTestId("bot-job-stop").click();
  await expect.poll(() => cancelled).toBe(true);
});

test("quota-paused bot job shows paused status, resume, and switch provider actions instead of failed", async ({ open, page }) => {
  const now = Math.floor(Date.now() / 1000);
  let resumed = false;
  const session = {
    id: "comp-job-paused",
    bot_id: "taskmaster-pa",
    bot_name: "Taskmaster",
    bot_avatar: "/icon.png",
    task: "Check my inbox for receipts",
    harness: "codex",
    model: null,
    status: "paused",
    created_at: now - 40,
    parent_session_id: null,
    agents: [
      {
        id: "main",
        name: "Main Agent",
        role: "coordinator",
        task: "",
        harness: "codex",
        model: null,
        status: "paused",
        activity: [],
        report: "Paused: provider quota, retrying at 06:15",
      },
    ],
    steps: [],
    handoff: null,
    latest_screen: null,
    final_reply: "",
    error: null,
    limit: {
      kind: "rate_limit",
      provider: "codex",
      sentence: "Codex is rate limited (Main Agent).",
      reset: "06:15",
      retry_at_unix: now + 120,
      disposition: "retryable",
    },
    job: {
      milestones: [{ seq: 1, ts: now - 10, text: "Paused: provider quota, retrying at 06:15", kind: "blocked" }],
      asides: [],
      steers: [],
    },
  };

  await page.route("**/api/computer/sessions**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const json = (body: unknown) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
    if (url.pathname.endsWith("/stream")) {
      await route.fulfill({ status: 200, headers: { "Content-Type": "text/event-stream" }, body: ": keepalive\n\n" });
      return;
    }
    if (url.pathname === "/api/computer/sessions" && req.method() === "GET") {
      await json({
        sessions: [
          {
            id: session.id,
            bot_id: session.bot_id,
            bot_name: session.bot_name,
            bot_avatar: session.bot_avatar,
            task: session.task,
            harness: session.harness,
            model: session.model,
            status: session.status,
            created_at: session.created_at,
            parent_session_id: null,
            agent_count: 1,
            step_count: 0,
            status_line: "Paused: provider quota, retrying at 06:15",
            latest_milestone: "Paused: provider quota, retrying at 06:15",
          },
        ],
      });
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-paused/resume") {
      resumed = true;
      session.status = "running";
      await json(session);
      return;
    }
    if (url.pathname === "/api/computer/sessions/comp-job-paused") {
      await json(session);
      return;
    }
    await route.continue();
  });

  await open("/computer");
  await expect(page.getByTestId("bot-job-card")).toBeVisible();
  await expect(page.getByTestId("bot-job-status")).toHaveText("Paused: provider quota, retrying at 06:15");
  await expect(page.getByTestId("bot-job-switch")).toBeVisible();
  await page.getByTestId("bot-job-resume").click();
  await expect.poll(() => resumed).toBe(true);
});

test("completed jobs show the observed outcome in the conversation", async ({ open, page }) => {
  const session = {
    id: "comp-job-verified", bot_id: "taskmaster-pa", bot_name: "Taskmaster", bot_avatar: "/icon.png",
    task: "Download the report", harness: "agy", status: "done", created_at: Math.floor(Date.now() / 1000),
    agents: [], steps: [{ seq: 1, ts: Math.floor(Date.now() / 1000), tool: "taskmaster__browser_download",
      agent: "Main Agent", ok: true, result_received: true, summary: "Download report" }], final_reply: "Downloaded the report.", parent_session_id: null,
    verification: { verified: true, action_count: 1, mutating_actions: 1, note: "report.pdf opened with all 8 pages." },
  };
  await page.route("**/api/computer/sessions**", route => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/api/computer/sessions") return route.fulfill({ json: { sessions: [session] } });
    if (path.endsWith(session.id)) return route.fulfill({ json: session });
    return route.continue();
  });
  await open("/bots?bot=taskmaster-pa&session=comp-job-verified");
  await expect(page.getByTestId("goal-result")).toContainText(session.verification.note);
  await page.getByText("Review tool activity (1)").click();
  await expect(page.locator(".run-evidence li")).toContainText("browser download");
  await expect(page.locator(".run-evidence li")).toContainText("Result received");
});

test("saved results live in Pages without a duplicate chat card", async ({ open, page }) => {
  const result = { id: "report", title: "Candidate shortlist", summary: "Four candidates", markdown: "Report", citations: [], bot_id: "taskmaster-pa", created_at: 123 };
  await page.route("**/api/bots/taskmaster-pa/cards", route => route.fulfill({ json: {
    cards: [{ id: "r1", kind: "result", status: "open", payload: { page_id: result.id, title: result.title } }],
  } }));
  await page.route("**/api/bots/taskmaster-pa/pages", route => route.fulfill({ json: { pages: [result] } }));
  await open("/computer");
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  await page.getByLabel("Bot tool", { exact: true }).selectOption("pages");
  await page.getByTestId("bot-pages-list").getByText(result.title).click();
  await expect(page.getByTestId("bot-card-r1")).toHaveCount(0);
  await expect(page.locator(".comp-messages").getByText(result.title)).toBeVisible();
});

test("phone taps download bot file links while desktop clicks use the host", async ({ open, page }) => {
  const session = {
    id: "comp-job-file", bot_id: "taskmaster-pa", bot_name: "Taskmaster", bot_avatar: "/icon.png",
    task: "Show the readme", harness: "agy", status: "done", created_at: Math.floor(Date.now() / 1000),
    agents: [], steps: [], final_reply: "[Project readme](README.md:1)", parent_session_id: null,
  };
  await page.route("**/api/computer/sessions**", route => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/api/computer/sessions") return route.fulfill({ json: { sessions: [session] } });
    if (path.endsWith(session.id)) return route.fulfill({ json: session });
    return route.continue();
  });
  let opens = 0;
  await page.route("**/api/computer/open-file", route => {
    opens++;
    return route.fulfill({ json: { ok: true } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await open("/bots?bot=taskmaster-pa&session=comp-job-file");
  const link = page.getByRole("link", { name: "Project readme" }).first();
  await expect(link).toBeVisible();
  const [file] = await Promise.all([page.waitForEvent("download", { timeout: 5000 }), link.click()]);
  expect(file.suggestedFilename()).toBe("README.md");
  expect(readFileSync(await file.path(), "utf8").trim()).toBe("# e2e");
  expect(opens).toBe(0);
  await page.setViewportSize({ width: 1280, height: 850 });
  await link.click();
  await expect.poll(() => opens).toBe(1);
});
