import { test, expect, CHOSEN } from "./fixtures";

async function waitRunDone(
  fixture: { url: string; token: string },
  runId: string,
  timeoutMs = 30_000,
) {
  const headers = { authorization: `Bearer ${fixture.token}` };
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const run = (await (await fetch(`${fixture.url}/api/runs/${runId}`, { headers })).json()) as {
      phase: string;
      active: boolean;
    };
    if (!run.active && (run.phase === "done" || run.phase === "failed")) return run;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`run ${runId} did not finish within ${timeoutMs}ms`);
}

test("Roadmap Phases 1–5 E2E: workflows editor, worktree actions approval, terminal search+quote, browser takeover, PR hub saved views, and 320px drawer", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(120_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const before = ((await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string })
    .project;
  const projName = `road${Date.now().toString().slice(-6)}`;
  const made = await fetch(`${fixture.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: projName, switch: true }),
  });
  expect(made.ok).toBe(true);

  try {
    // Seed a project action (untrusted initially!) so Phase 2 approval + execution can be verified end-to-end.
    const savedExtras = await fetch(`${fixture.url}/api/project-config/extras`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        actions: [
          {
            id: "quick-check",
            name: "Quick Check",
            command: "echo ROADMAP_ACTION_OK",
            async_run: false,
          },
        ],
        tracked_folders: [],
        branch_naming: { mode: "repo_conventions", start_from_origin: false },
      }),
    });
    expect(savedExtras.ok).toBe(true);

    // 1. Phase 1: Routines -> Workflows multi-step editor (only wired triggers offered).
    await openFixture("/routines?tab=workflows");
    const wfPanel = page.getByTestId("routines-workflows-panel");
    await expect(wfPanel).toBeVisible();
    await wfPanel.getByPlaceholder("Workflow name").fill("Roadmap Ordered Flow");
    await wfPanel.getByPlaceholder("Command or notification message…").first().fill("echo step-one");
    await wfPanel.getByRole("button", { name: /Add step/i }).click();
    await wfPanel.getByPlaceholder("Command or notification message…").nth(1).fill("echo step-two");
    await wfPanel.getByRole("button", { name: "Save workflow" }).click();
    await expect(wfPanel).toContainText("Roadmap Ordered Flow");
    await wfPanel.getByRole("button", { name: "Trigger" }).first().click();
    await expect(wfPanel).toContainText("Recent Executions");

    // 2. Start a Direct Agent run (hold=true so branch exists for PR hub & diff scope).
    const runId = `rm-run-${Date.now().toString().slice(-5)}`;
    const started = await fetch(`${fixture.url}/api/runs`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        id: runId,
        prompt: "Build page `agent` for the roadmap verification.",
        mode: "agent",
        yes: true,
        hold: true,
        roles: CHOSEN,
      }),
    });
    expect(started.status).toBe(202);
    await waitRunDone(fixture, runId);

    // Open Direct Agent workspace at desktop width.
    await openFixture(`/runs/${runId}`);
    const rightPanel = page.getByTestId("right-panel");
    await expect(rightPanel).toBeVisible();

    // 3. Phase 2: Worktree actions approval + real PTY execution + exit code reporting.
    await rightPanel.getByTestId("panel-tab-terminal").click();
    const actionsPanel = rightPanel.getByTestId("run-actions-panel");
    await expect(actionsPanel).toBeVisible();
    // Completed run's worktree was cleaned up, so explicit fallback is offered (never silent!).
    await expect(actionsPanel.getByTestId("actions-fallback-root")).toBeVisible();
    await actionsPanel.getByTestId("actions-fallback-root").click();
    await expect(actionsPanel.getByTestId("run-action-btn-quick-check")).toBeEnabled();
    await actionsPanel.getByTestId("run-action-btn-quick-check").click();
    // Untrusted action MUST display exact worktree + command before running.
    await expect(actionsPanel.getByTestId("action-approval-card")).toBeVisible();
    await expect(actionsPanel.getByTestId("approval-command")).toContainText("ROADMAP_ACTION_OK");
    await actionsPanel.getByTestId("approval-confirm").click();
    await expect(actionsPanel.getByTestId("finite-processes")).toContainText("passed (exit 0)", {
      timeout: 15_000,
    });

    // 4. Phase 3: Terminal search (Next/Prev) + Quote selection into composer.
    await expect(rightPanel.getByTestId("terminal-fallback-project-root")).toBeVisible();
    await rightPanel.getByTestId("terminal-fallback-project-root").click();
    await expect(rightPanel.getByTestId("terminal-search-toggle")).toBeVisible();
    const termsRes = (await (await fetch(`${fixture.url}/api/terminals`, { headers })).json()) as {
      terminals: { id: string; run_id?: string | null; alive: boolean; kind?: string }[];
    };
    const shell = termsRes.terminals.find((t) => t.alive && t.run_id === runId && t.kind === "shell");
    expect(shell).toBeTruthy();
    await fetch(`${fixture.url}/api/terminals/${shell!.id}/input`, {
      method: "POST",
      headers,
      body: JSON.stringify({ data: "echo FINDME_ALPHA && echo FINDME_BETA\r" }),
    });
    await page.waitForTimeout(350);

    await rightPanel.getByTestId("terminal-search-toggle").click();
    await rightPanel.getByTestId("terminal-search-input").fill("FINDME_");
    await expect(rightPanel.getByTestId("terminal-search-count")).toContainText("/");
    await rightPanel.getByTestId("terminal-search-next").click();
    await rightPanel.getByTestId("terminal-quote-selection").click();
    await expect(page.getByTestId("feedback-chip-terminal")).toBeVisible();

    // Verify unsent draft + typed evidence survive page reload.
    await page.locator(".composer-input").click();
    await page.keyboard.type("Follow up on quoted terminal output");
    await page.reload();
    await expect(page.locator(".composer-input")).toContainText("Follow up on quoted terminal output");
    await expect(page.getByTestId("feedback-chip-terminal")).toBeVisible();

    // 5. Phase 5: Explicit browser takeover in Preview -> reject stale agent action -> explicit return.
    await page.getByTestId("right-panel").getByTestId("panel-tab-preview").click();
    await page.getByTestId("live-preview-start").click();
    await expect(page.getByTestId("preview-takeover-btn")).toBeVisible({ timeout: 20_000 });
    await page.getByTestId("preview-takeover-btn").click();
    await expect(page.getByTestId("preview-takeover-banner")).toBeVisible();
    // Verify daemon rejects an agent browser action while user holds control.
    const blockedAct = await fetch(`${fixture.url}/api/runs/${runId}/preview/agent-action`, {
      method: "POST",
      headers,
      body: JSON.stringify({ action: "click", selector: "button" }),
    });
    expect(blockedAct.status).toBe(409);
    await page.getByTestId("preview-return-btn").click();
    await expect(page.getByTestId("preview-takeover-btn")).toBeVisible();

    // 6. Phase 3: 320px narrow drawer layout with zero horizontal overflow.
    await page.setViewportSize({ width: 320, height: 700 });
    await page.waitForTimeout(150);
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(2);
    await page.setViewportSize({ width: 1280, height: 800 });

    // 7. Phase 5: PR & Issues Hub with filters, merge readiness (unknown != green), and saved views.
    await openFixture("/reviews");
    await page.getByTestId("reviews-tab-prs").click();
    const prHub = page.getByTestId("pr-hub-panel");
    await expect(prHub).toBeVisible();
    await expect(prHub.getByTestId(`pr-hub-row-${runId}`)).toBeVisible();
    await expect(prHub.getByTestId(`pr-hub-row-${runId}`)).toContainText("unknown (not green)");
    await prHub.getByTestId("pr-hub-filter-unknown").click();
    await prHub.getByTestId("pr-hub-view-name").fill("Needs CI");
    await prHub.getByTestId("pr-hub-save-view").click();
    await expect(prHub.getByTestId("pr-hub-saved-views")).toContainText("Needs CI");
  } finally {
    await fetch(`${fixture.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    }).catch(() => undefined);
  }
});
