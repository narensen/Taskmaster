import { expectNeutral } from "./appearance";
import { test, expect, CHOSEN, finishedRun } from "./fixtures";

test("New Run supports Direct Agent mode (no plan approval gate) and Worktree/Local workspace picker", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const before = ((await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string })
    .project;
  const projName = `adedir${Date.now().toString().slice(-6)}`;
  const created = await fetch(`${fixture.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: projName, switch: true }),
  });
  expect(created.ok).toBe(true);

  try {
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers,
    body: JSON.stringify({ roles: CHOSEN }),
  });

  await openFixture("/runs/new");
  const modePicker = page.getByTestId("mode-picker");
  await expect(modePicker).toBeVisible();
  await modePicker.click();
  await expect(page.getByTestId("mode-agent")).toBeVisible();
  await expect(page.getByTestId("mode-code")).toContainText("Swarm");

  // Switching to Direct Agent hides the Auto-approve plan gate and swaps Model for Agent picker.
  await page.getByTestId("mode-agent").click();
  await expect(modePicker).toHaveAttribute("data-mode", "agent");
  await expect(page.getByTestId("direct-mode-note")).toBeVisible();
  await expect(page.getByTestId("agent-model-picker")).toBeVisible();
  await expect(page.getByTestId("master-model-picker")).toHaveCount(0);

  // Pick Worktree · Hold for PR option cleanly.
  await page.getByRole("button", { name: "Options", exact: true }).click();
  await page.getByTestId("workspace-picker").click();
  await expect(page.getByTestId("workspace-popover")).toBeVisible();
  await page.getByTestId("workspace-hold-checkbox").check();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("workspace-picker")).toContainText("Worktree · PR");
  await page.getByRole("button", { name: "Close options" }).click();

  const sent = page.waitForRequest((req) => req.method() === "POST" && new URL(req.url()).pathname === "/api/runs");
  await page.locator(".composer-input").click();
  await page.keyboard.type("Direct agent test edit");
  await page.keyboard.press("Enter");
  const reqBody = (await sent).postDataJSON() as Record<string, unknown>;
  expect(reqBody).toMatchObject({ mode: "agent", yes: true, workspace: "worktree", hold: true });

  await page.waitForURL(/\/runs\/run-/);
  await expect(page.getByTestId("run-headline")).toBeVisible();

  // Reset global mode back to Auto for sibling specs.
  await openFixture("/runs/new");
  await page.getByTestId("mode-picker").click();
  await page.getByTestId("mode-auto").click();
  } finally {
    await fetch(`${fixture.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    }).catch(() => undefined);
  }
});

test("RunView wires interactive agent questions, Swarm lens, and checkpoint-backed fork", async ({ openFixture, page, daemon }) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  await finishedRun(fixture, "ade-features-run", "Plan this small product quickly. A small dashboard.");

  // Stub pending interaction + resolution + swarm spawn + fork request inspection.
  let interactionAnswered = false;
  let repliedValue: string | null = null;
  let forkPayload: Record<string, unknown> | null = null;
  let swarmAdded: Record<string, unknown> | null = null;

  await page.route(/\/api\/interactions(?:\/|\?|$)/, async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (req.method() === "POST") {
      const body = req.postDataJSON() as { value: string };
      repliedValue = body.value;
      interactionAnswered = true;
      return route.fulfill({ json: { ok: true, id: url.pathname.split("/").pop(), kind: "question", run: "ade-features-run" } });
    }
    return route.fulfill({
      json: {
        interactions: interactionAnswered
          ? []
          : [
              {
                id: "int-e2e-1",
                run: "ade-features-run",
                kind: "question",
                prompt: "Which chart theme should the dashboard use?",
                options: ["Monochrome", "Minimal Grid"],
              },
            ],
      },
    });
  });

  await page.route("**/api/runs/ade-features-run/swarm", async (route) => {
    const req = route.request();
    if (req.method() === "POST") {
      swarmAdded = req.postDataJSON() as Record<string, unknown>;
      return route.fulfill({
        json: {
          title: "UI Swarm",
          workers: {
            "charts-helper": {
              name: "charts-helper",
              role: "swarm",
              harness: "grok",
              workspace: "worktree",
              branch: "tm-swarm/ade-features-run/charts-helper",
              merged: false,
              state: "done",
              tokens: 120,
              summary: "Checked chart module",
              updated_at: new Date().toISOString(),
            },
          },
          posts: [{ seq: 1, author: "person", message: "Assigned @charts-helper", at: new Date().toISOString() }],
        },
      });
    }
    return route.fulfill({ json: { workers: {}, posts: [] } });
  });

  await page.route("**/api/runs/ade-features-run/checkpoints", async (route) => {
    return route.fulfill({
      json: {
        checkpoints: [
          {
            sha: "1234567890abcdef1234567890abcdef12345678",
            short_sha: "1234567",
            kind: "turn",
            label: "Turn 1 snapshot",
          },
        ],
      },
    });
  });

  await page.route("**/api/runs/ade-features-run/fork", async (route) => {
    forkPayload = route.request().postDataJSON() as Record<string, unknown>;
    return route.fulfill({ status: 202, json: { id: "ade-features-run", forked_from: "ade-features-run" } });
  });

  await openFixture("/runs/ade-features-run");

  // 1. Interaction card answers pending agent question.
  const qCard = page.getByTestId("interaction-card-question");
  await expect(qCard).toBeVisible();
  await expect(qCard).toContainText("Which chart theme should the dashboard use?");
  await qCard.getByRole("button", { name: "Monochrome" }).click();
  await expect.poll(() => repliedValue).toBe("Monochrome");
  await expect(qCard).toHaveCount(0);

  // 2. Swarm lens spawns optional worker on demand.
  await page.getByTestId("lens-swarm").click();
  await expect(page.getByTestId("swarm-lens")).toBeVisible();
  await page.getByTestId("swarm-add-toggle").click();
  await page.getByTestId("swarm-worker-name").fill("charts-helper");
  await page.getByTestId("swarm-worker-brief").fill("Audit dashboard components");
  await page.getByTestId("swarm-worker-submit").click();
  await expect.poll(() => swarmAdded).toMatchObject({ action: "add", name: "charts-helper" });
  await expect(page.getByTestId("swarm-worker-charts-helper")).toBeVisible();

  // The Activity checkpoint form keeps the selected revision, budget and instructions.
  await page.getByTestId("lens-telemetry").click();
  await expect(page.getByTestId("telemetry-lens")).toBeVisible();
  await page.getByTestId("lens-stream").click();
  await page.getByTestId("run-checkpoints-btn").click();
  await page.getByLabel("Start from").selectOption({ index: 1 });
  await page.getByLabel("Budget in USD (optional)").fill("2.50");
  await page.getByLabel("Instructions (optional)").fill("Try another layout");
  await page.getByTestId("fork-run-btn").click();
  await expect.poll(() => forkPayload).toMatchObject({ note: "Try another layout", max_cost_usd: 2.5, checkpoint_sha: "1234567890abcdef1234567890abcdef12345678" });
});

test("Global Sudo/Secret popup captures password securely and finished RunView renders Summary, Checks, and Pending items", async ({ openFixture, page, daemon }) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  await finishedRun(fixture, "ade-handoff-run", "Plan this small product quickly. A small billing UI.");

  let secretSubmitted: { id: string; value: string } | null = null;
  // The shell only watches for prompts when a run reports pending work.
  await page.route("**/api/runs", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const run = body.runs.find((item: { id: string }) => item.id === "ade-handoff-run");
    run.pending_interactions = secretSubmitted ? 0 : 1;
    await route.fulfill({ response, json: body });
  });
  await page.route(/\/api\/interactions(?:\/|\?|$)/, async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (req.method() === "POST") {
      const body = req.postDataJSON() as { value: string };
      secretSubmitted = { id: url.pathname.split("/").pop() || "", value: body.value };
      return route.fulfill({ json: { ok: true, id: secretSubmitted.id, kind: "secret", run: "ade-handoff-run" } });
    }
    return route.fulfill({
      json: {
        interactions: secretSubmitted
          ? []
          : [
              {
                id: "int-sudo-1",
                run: "ade-handoff-run",
                kind: "secret",
                prompt: "Sudo password: Required to install Playwright dependencies",
                options: [],
                secret_name: "SUDO_PASSWORD",
              },
            ],
      },
    });
  });

  await page.route("**/api/runs/ade-handoff-run", async (route) => {
    const res = await route.fetch();
    const body = (await res.json()) as Record<string, unknown>;
    const headers = res.headers();
    delete headers["content-length"];
    delete headers["content-encoding"];
    await route.fulfill({
      status: res.status(),
      headers,
      json: {
        ...body,
        report: {
          takeaway: "Implemented the billing summary card and wired live webhook retries cleanly.",
          files: ["src/billing.tsx", "tests/billing.spec.ts"],
          checks: [
            { name: "tsc", status: "passed", duration_ms: 800 },
            { name: "e2e", status: "skipped", detail: "Playwright config detected; E2E suite has not run yet" },
          ],
          pending: [
            { kind: "branch", title: "Branch `tm/billing` not merged yet", detail: "Review diff or open PR", action: "review" },
            { kind: "e2e", title: "Playwright E2E tests not yet run", detail: "Run `npx playwright test` before merging", action: "followup" },
          ],
          generated_at: new Date().toISOString(),
        },
      },
    });
  });

  // 1. Default Auto mode hides Swarm footer button when unused and has no user page controls.
  await openFixture("/runs/new");
  await expect(page.getByRole("radiogroup", { name: "Pages at once" })).toHaveCount(0);

  // 2. Sudo password popup appears globally over /runs/new with masked input and delivers value securely.
  const popup = page.getByTestId("run-interaction-popup");
  await expect(popup).toBeVisible();
  await expect(popup).toContainText("Sudo authentication needed");
  await expect(popup).toContainText("SUDO_PASSWORD");
  const pwInput = page.getByTestId("run-popup-input");
  await expect(pwInput).toHaveAttribute("type", "password");
  await pwInput.fill("hunter2-secret");
  await page.getByTestId("run-popup-submit").click();
  await expect.poll(() => secretSubmitted).toEqual({ id: "int-sudo-1", value: "hunter2-secret" });
  await expect(popup).toHaveCount(0);

  // 3. RunView shows crisp Summary ("building body"), Verification checks, changed files, and Pending items.
  await openFixture("/runs/ade-handoff-run");
  await expect(page.getByTestId("composer-swarm-btn")).toHaveCount(0);
  await expect(page.getByTestId("done-takeaway")).toContainText("Implemented the billing summary card");
  const checks = page.getByTestId("done-checks");
  await expect(checks).toContainText("tsc");
  await expect(checks).toContainText("e2e");
  await expect(checks).toContainText("skipped");
  const pendingBox = page.getByTestId("done-pending");
  await expect(pendingBox).toContainText("Branch `tm/billing` not merged yet");
  await expect(pendingBox).toContainText("Playwright E2E tests not yet run");
});

test("RunView nests parallel child subagents under their parent with live bar and expandable activity", async ({ openFixture, page, daemon }) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  await finishedRun(fixture, "ade-subagents-run", "Inspect Rust backend and React frontend in parallel.");

  const now = new Date().toISOString();
  const entries = [
    { at: now, agent: { id: "master", role: "planner", harness: "antigravity", model: "gemini", call: 1 }, kind: "start", brief: "Coordinate research" },
    { at: now, agent: { id: "master", role: "planner", call: 1 }, kind: "delegate_start", child: "delegate/d1-1", title: "Rust Architecture Researcher", isolation: "inherit" },
    { at: now, agent: { id: "master", role: "planner", call: 1 }, kind: "delegate_start", child: "delegate/d1-2", title: "Frontend UX Researcher", isolation: "inherit" },
    { at: now, agent: { id: "master", role: "planner", call: 1 }, kind: "delegate_start", child: "delegate/d1-3", title: "Computer Operator", isolation: "inherit" },
    {
      at: now,
      agent: {
        id: "delegate/d1-1",
        role: "subagent",
        title: "Rust Architecture Researcher",
        kind: "research",
        parent: "master",
        depth: 1,
        harness: "claude",
        model: "sonnet",
        isolation: "inherit",
        writable: false,
        call: 1,
      },
      kind: "start",
      brief: "Inspect agent_tools and code mode",
    },
    {
      at: now,
      agent: { id: "delegate/d1-1", role: "subagent", title: "Rust Architecture Researcher", kind: "research", parent: "master", call: 1 },
      kind: "thought",
      text: "Mapping agent_tools and code mode pipelines",
    },
    {
      at: now,
      agent: { id: "delegate/d1-1", role: "subagent", title: "Rust Architecture Researcher", kind: "research", parent: "master", call: 1 },
      kind: "tool_call",
      id: "tc-r1",
      name: "read_file",
      target: "crates/tm-daemon/src/agent_tools.rs",
    },
    {
      at: now,
      agent: { id: "delegate/d1-1", role: "subagent", title: "Rust Architecture Researcher", kind: "research", parent: "master", call: 1 },
      kind: "output",
      id: "tc-r1",
      text: "ok",
    },
    {
      at: now,
      agent: { id: "delegate/d1-1", role: "subagent", title: "Rust Architecture Researcher", kind: "research", parent: "master", call: 1 },
      kind: "end",
      ok: true,
      seconds: 3,
      usage: { input: 120, output: 45, cache_read: 0, cache_write: 0 },
      cost_usd: 0.002,
    },
    {
      at: now,
      agent: {
        id: "delegate/d1-2",
        role: "subagent",
        title: "Frontend UX Researcher",
        kind: "research",
        parent: "master",
        depth: 1,
        harness: "codex",
        model: "gpt-5",
        isolation: "worktree",
        writable: false,
        call: 1,
      },
      kind: "start",
      brief: "Inspect Flow subagent grouping",
    },
    {
      at: now,
      agent: { id: "delegate/d1-2", role: "subagent", title: "Frontend UX Researcher", kind: "research", parent: "master", call: 1 },
      kind: "tool_call",
      id: "tc-u1",
      name: "read_file",
      target: "web/src/run/Flow.tsx",
    },
    {
      at: now,
      agent: {
        id: "delegate/d1-3",
        role: "subagent",
        title: "Computer Operator",
        kind: "computer",
        parent: "master",
        depth: 1,
        harness: "claude",
        model: "sonnet",
        isolation: "inherit",
        writable: false,
        call: 1,
      },
      kind: "start",
      brief: "Configure dashboard via Virtual Chrome CDP",
    },
    {
      at: now,
      agent: { id: "delegate/d1-3", role: "subagent", title: "Computer Operator", kind: "computer", parent: "master", call: 1 },
      kind: "tool_call",
      id: "tc-c1",
      name: "mcp_dictionary_browser_cdp_click",
      target: "button[type='submit']",
    },
    {
      at: now,
      agent: { id: "delegate/d1-3", role: "subagent", title: "Computer Operator", kind: "computer", parent: "master", call: 1 },
      kind: "computer_use",
      action: "click",
    },
  ];

  await page.route("**/api/runs/ade-subagents-run", async (route) => {
    const res = await route.fetch();
    const body = (await res.json()) as Record<string, unknown>;
    // Reading the body disposes the response, so fulfill must not reuse it.
    const headers = res.headers();
    delete headers["content-length"];
    delete headers["content-encoding"];
    await route.fulfill({
      status: res.status(),
      headers,
      json: { ...body, active: true, phase: "building" },
    });
  });

  await page.route(/\/api\/runs\/ade-subagents-run\/agents(?:\?|$)/, async (route) => {
    return route.fulfill({
      json: {
        next: entries.length,
        entries,
        window_start: 0,
        window_end: entries.length,
        has_older: false,
        older_calls: [],
      },
    });
  });

  await page.route(/\/api\/runs\/ade-subagents-run\/stream(?:\?|$)/, async (route) => {
    return route.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body: ": keepalive\n\n",
    });
  });

  await openFixture("/runs/ade-subagents-run");

  // 1. Live subagent chip renders above the composer while Frontend UX Researcher & Computer Operator are active.
  const liveBar = page.getByTestId("subagent-live-bar");
  await expect(liveBar).toBeVisible();
  await expect(liveBar).toContainText("Frontend UX Researcher");
  await expect(liveBar).toContainText("Computer Operator");

  // 2. Nested subagents group renders right inside Master's branch with roles, isolation and state counts.
  const subGroup = page.getByTestId("subagents-group");
  await expect(subGroup).toBeVisible();
  await expect(subGroup).toContainText("Subagents (1/3 done · 2 active)");
  await expect(subGroup).toContainText("Rust Architecture Researcher");
  await expect(subGroup).toContainText("Frontend UX Researcher");
  await expect(subGroup).toContainText("Computer Operator");
  await expect(subGroup).toContainText("research");
  await expect(subGroup).toContainText("computer");
  await expect(subGroup).toContainText("worktree");

  const computerCard = page.locator("[data-agent='delegate/d1-3']");
  await expect(computerCard).toHaveAttribute("data-role", "subagent");
  await computerCard.getByTestId("agent-headline").click();
  await expect(computerCard.getByTestId("agent-activity")).toContainText("Desktop action: click");

  // 3. Expanding a child subagent opens its own thoughts, tool calls, accessed files, and usage breakdown.
  const rustCard = page.locator("[data-agent='delegate/d1-1']");
  await expect(rustCard).toHaveAttribute("data-role", "subagent");
  await rustCard.getByTestId("agent-headline").click();
  await expect(rustCard.getByTestId("agent-headline")).toHaveAttribute("aria-expanded", "true");
  const activity = rustCard.getByTestId("agent-activity");
  await expect(activity).toBeVisible();
  await expect(activity).toContainText("Mapping agent_tools and code mode pipelines");
  await expect(activity.getByTestId("agent-files")).toContainText("agent_tools.rs");
  await expect(activity.getByTestId("agent-usage")).toContainText("45 out");
  await rustCard.getByTestId("subagent-inline-link").click();
  const inspector = page.getByTestId("subagent-inspector");
  await expect(inspector).toBeVisible();
  await expect(inspector).toContainText("Rust Architecture Researcher");
  await expect(inspector).toContainText("Mapping agent_tools and code mode pipelines");
  await inspector.getByTestId("subagent-open-full").click();
  const detail = page.getByTestId("subagent-page");
  await expect(detail.getByRole("heading", { name: "Rust Architecture Researcher" })).toBeVisible();
  await expect(detail).toContainText("Mapping agent_tools and code mode pipelines");
  await page.setViewportSize({ width: 320, height: 680 });
  expect(await detail.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expectNeutral(page, ".subagent-page *");
  await detail.getByText("Other subagents (2)").click();
  await detail.getByRole("link", { name: "Frontend UX Researcher" }).click();
  await expect(detail.getByRole("heading", { name: "Frontend UX Researcher" })).toBeVisible();
  await page.getByTestId("subagent-back").click();
  await expect(liveBar).toBeVisible();
  // The run is read again whenever its stream ends, so one read can still be open when the page closes.
  await page.unrouteAll({ behavior: "ignoreErrors" });
});



test("bot subagents retry failed loads and coalesce live activity without reloading per token", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  await page.addInitScript(() => {
    const Source = window.EventSource;
    window.EventSource = new Proxy(Source, {
      construct(target, args) {
        if (!String(args[0]).includes("/sessions/agent-demo/stream")) return Reflect.construct(target, args);
        const stream = Object.assign(new EventTarget(), { close() {} });
        queueMicrotask(() => {
          for (let i = 0; i < 100; i++) {
            stream.dispatchEvent(new MessageEvent("text_delta", { data: '{"text":"word"}' }));
            stream.dispatchEvent(new MessageEvent("activity", { data: '{"kind":"activity"}' }));
          }
          stream.dispatchEvent(new MessageEvent("done", { data: '{}' }));
        });
        return stream;
      },
    });
  });
  let failed = true;
  let reads = 0;
  await page.route("**/api/computer/sessions/agent-demo", route => {
    if (failed) return route.fulfill({ status: 503, json: { error: "unhandled" } });
    const running = ++reads === 1;
    const status = running ? "running" : "done";
    return route.fulfill({ json: {
      id: "agent-demo", bot_id: "bookshop", status,
      agents: [{ id: "research", name: "Catalog research", role: "research", status,
        task: "Check the saved titles against the catalog.", report: running ? "" : "Three titles matched." }],
    } });
  });
  await openFixture("/bots/subagents/agent-demo/research");
  await expect(page.getByRole("alert")).toContainText("Couldn’t load this bot conversation");
  failed = false;
  await page.getByRole("button", { name: "Try again" }).click();
  const agent = page.getByTestId("bot-subagent-page");
  await expect(agent).toContainText("Three titles matched.");
  expect(reads).toBe(2);
  expect(await agent.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expectNeutral(page, ".subagent-page *");
  await expect(agent.getByRole("link", { name: "Back to bot chat" })).toHaveAttribute("href", "/bots?bot=bookshop&session=agent-demo");
});
