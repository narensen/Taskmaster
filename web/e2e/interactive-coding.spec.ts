import { test, expect, CHOSEN, finishedRun } from "./fixtures";

async function waitRunSettled(
  fixture: { url: string; token: string },
  runId: string,
  minTurns = 1,
  timeoutMs = 30_000,
) {
  const headers = { authorization: `Bearer ${fixture.token}` };
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const run = (await (await fetch(`${fixture.url}/api/runs/${runId}`, { headers })).json()) as {
      phase: string;
      active: boolean;
    };
    const ckpts = (await (
      await fetch(`${fixture.url}/api/runs/${runId}/checkpoints`, { headers })
    ).json()) as { turn_checkpoints?: { turn: number; has_turn_diff?: boolean }[] };
    const readyTurns = (ckpts.turn_checkpoints ?? []).filter((c) => c.has_turn_diff).length;
    if (!run.active && (run.phase === "done" || run.phase === "failed") && readyTurns >= minTurns) {
      return run;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`run ${runId} did not settle with ${minTurns} completed turn(s) within ${timeoutMs}ms`);
}

test("Direct Agent release flow: chat-first workspace, 3-source feedback draft+reload+provider switch, idempotent send, and turn-scoped diff", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(120_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const before = ((await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string })
    .project;
  const projName = `icoding${Date.now().toString().slice(-6)}`;
  const made = await fetch(`${fixture.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: projName, switch: true }),
  });
  expect(made.ok).toBe(true);

  try {
    // 1. Start a Direct Agent run (hold=true keeps the branch inspectable for multi-turn diffs).
    const runId = `ic-direct-${Date.now().toString().slice(-5)}`;
    const started = await fetch(`${fixture.url}/api/runs`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        id: runId,
        prompt: "Build page `agent` for the landing screen.",
        mode: "agent",
        yes: true,
        hold: true,
        roles: CHOSEN,
      }),
    });
    expect(started.status).toBe(202);
    await waitRunSettled(fixture, runId, 1);

    await openFixture(`/runs/${runId}`);
    await expect(page.getByTestId("run-headline")).toBeVisible();

    // Chat-first Direct Agent workspace: right panel opens beside chat with Changes, Files, Preview, Terminal.
    const rightPanel = page.getByTestId("right-panel");
    await expect(rightPanel).toBeVisible();
    await expect(rightPanel.getByTestId("panel-tab-changes")).toBeVisible();
    await expect(rightPanel.getByTestId("panel-tab-files")).toBeVisible();
    await expect(rightPanel.getByTestId("panel-tab-preview")).toBeVisible();
    await expect(rightPanel.getByTestId("panel-tab-terminal")).toBeVisible();
    // Plan, Agents, Usage remain accessible in the secondary nav.
    await expect(page.getByTestId("lens-mission")).toBeVisible();
    await expect(page.getByTestId("lens-swarm")).toBeVisible();
    await expect(page.getByTestId("lens-telemetry")).toBeVisible();

    // 2. Attach ONE diff hunk from Changes (defaults to This turn in Direct Agent).
    await rightPanel.getByTestId("panel-tab-changes").click();
    await expect(rightPanel.getByTestId("diff-scope-turn")).toHaveAttribute("aria-pressed", "true");
    await expect(rightPanel).toContainText("app/agent/page.tsx");
    await rightPanel.getByTestId("review-attach-hunk").first().click();
    await expect(page.getByTestId("feedback-chip-diff")).toBeVisible();

    // 3. Attach ONE failing terminal excerpt (with a secret that must be redacted).
    await rightPanel.getByTestId("panel-tab-terminal").click();
    // Completed run's worktree was cleaned up, so Terminal MUST explain & offer explicit project-root fallback.
    await expect(rightPanel.getByTestId("terminal-worktree-missing")).toBeVisible();
    await rightPanel.getByTestId("terminal-fallback-project-root").click();
    await expect(rightPanel.getByTestId("terminal-source")).toContainText("project root");
    await expect(rightPanel.getByTestId("terminal-cwd")).toContainText(projName);

    // Run a failing command containing a fake bearer token in the PTY and attach output.
    const termsRes = (await (await fetch(`${fixture.url}/api/terminals`, { headers })).json()) as {
      terminals: { id: string; run_id?: string | null; alive: boolean }[];
    };
    const activeTerm = termsRes.terminals.find((t) => t.alive && t.run_id === runId);
    expect(activeTerm).toBeTruthy();
    await fetch(`${fixture.url}/api/terminals/${activeTerm!.id}/input`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        data: "echo 'Authorization: Bearer sk-proj-supersecret999999 && FAIL: broken button test'\n",
      }),
    });
    await expect(rightPanel.locator(".xterm")).toContainText("FAIL: broken button test", { timeout: 10_000 });
    await rightPanel.getByTestId("terminal-attach-output").click();
    await expect(page.getByTestId("feedback-chip-terminal")).toBeVisible();
    // Secret must never appear in the attached chip or persisted draft!
    const storedAfterTerm = await page.evaluate((rid) => localStorage.getItem(`tm:run-draft:v1:${rid}`) ?? "", runId);
    expect(storedAfterTerm).not.toContain("sk-proj-supersecret999999");
    expect(storedAfterTerm).toContain("FAIL: broken button test");

    // 4. Attach ONE mobile preview annotation (360px).
    await rightPanel.getByTestId("panel-tab-preview").click();
    await rightPanel.getByTestId("preview-annotate-toggle").click();
    await rightPanel.getByTestId("preview-annotate-viewport").selectOption("mobile");
    await rightPanel.getByTestId("preview-annotate-selector").fill("main .hero-cta");
    await rightPanel.getByTestId("preview-annotate-note").fill("Button clips at 360px mobile width");
    await rightPanel.getByTestId("preview-attach-note").click();
    await expect(page.getByTestId("feedback-chip-preview")).toBeVisible();
    await expect(page.getByTestId("feedback-chip-preview")).toContainText("360x780 (mobile)");

    // Type message text in the composer and verify panel + draft + all 3 chips survive a reload!
    await page.locator(".composer-input").click();
    await page.keyboard.type("Fix all three attached issues on turn 2");
    await page.reload();

    await expect(page.getByTestId("right-panel")).toBeVisible();
    await expect(page.getByTestId("panel-tab-preview")).toHaveAttribute("aria-selected", "true").catch(async () => {
      // Tab button is inside role="tab"; assert its parent tab is selected.
      await expect(page.locator("[role='tab'][aria-selected='true']")).toContainText("Preview");
    });
    await expect(page.locator(".composer-input")).toContainText("Fix all three attached issues on turn 2");
    await expect(page.getByTestId("feedback-chip-diff")).toBeVisible();
    await expect(page.getByTestId("feedback-chip-terminal")).toBeVisible();
    await expect(page.getByTestId("feedback-chip-preview")).toBeVisible();

    // 5. Verify provider switch preserves pending feedback & its file, terminal, and preview references!
    const draftRaw = await page.evaluate((rid) => localStorage.getItem(`tm:run-draft:v1:${rid}`), runId);
    const parsedDraft = JSON.parse(draftRaw!) as {
      text: string;
      feedback: { kind: string }[];
      clientId: string;
    };
    expect(parsedDraft.feedback.map((f) => f.kind).sort()).toEqual(["diff", "preview", "terminal"]);

    // Queue a pending note carrying all 3 refs, then switch provider (grok -> codex) and verify handoff packet!
    const queuedNoteRes = await fetch(`${fixture.url}/api/runs/${runId}/notes`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        to: "master",
        text: "Pending feedback preserved across provider switch",
        queued: true,
        client_id: "handoff-check-cid",
        context: parsedDraft.feedback,
      }),
    });
    expect(queuedNoteRes.ok).toBe(true);
    const queuedNote = (await queuedNoteRes.json()) as { id: string; context: { kind: string }[] };
    expect(queuedNote.context).toHaveLength(3);

    // Retry with the EXACT same client_id must return the same note ID and NOT create a duplicate!
    const retryRes = await fetch(`${fixture.url}/api/runs/${runId}/notes`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        to: "master",
        text: "Pending feedback preserved across provider switch",
        queued: true,
        client_id: "handoff-check-cid",
        context: parsedDraft.feedback,
      }),
    });
    expect(retryRes.ok).toBe(true);
    const retriedNote = (await retryRes.json()) as { id: string };
    expect(retriedNote.id).toBe(queuedNote.id);

    const switchedRes = await fetch(`${fixture.url}/api/runs/${runId}/roles`, {
      method: "POST",
      headers,
      body: JSON.stringify({ roles: { master: "codex", worker: "codex" } }),
    });
    expect(switchedRes.ok).toBe(true);
    const switchedBody = (await switchedRes.json()) as {
      handoff: {
        text: string;
        packet: {
          pending_feedback: { id: string; text: string; context: { kind: string }[] }[];
        };
      };
    };
    expect(switchedBody.handoff.packet.pending_feedback).toHaveLength(1);
    expect(switchedBody.handoff.packet.pending_feedback[0]!.context.map((c) => c.kind).sort()).toEqual([
      "diff",
      "preview",
      "terminal",
    ]);
    expect(switchedBody.handoff.text).toContain("app/agent/page.tsx");
    expect(switchedBody.handoff.text).toContain("FAIL: broken button test");
    expect(switchedBody.handoff.text).toContain("main .hero-cta");
    expect(switchedBody.handoff.text).not.toContain("sk-proj-supersecret999999");

    // Clean up that test queued note before sending the live composer draft for Turn 2.
    await fetch(`${fixture.url}/api/runs/${runId}/notes/${queuedNote.id}`, {
      method: "POST",
      headers,
      body: JSON.stringify({}),
    });

    // 6. Send once from the unified composer -> triggers Turn 2 (`agent-2` writes `app/agent-2/page.tsx`).
    const sendBtn = page.getByRole("button", { name: "Send message" });
    await sendBtn.click();
    await waitRunSettled(fixture, runId, 2);

    // Verify note was delivered to master exactly once with all 3 structured context items.
    const notesAfter = (await (await fetch(`${fixture.url}/api/runs/${runId}/notes`, { headers })).json()) as {
      notes: { id: string; to: string; text: string; delivered: boolean; context?: { kind: string }[] }[];
    };
    const matchingNotes = notesAfter.notes.filter((n) => n.text.includes("Fix all three attached issues on turn 2"));
    expect(matchingNotes).toHaveLength(1);
    expect(matchingNotes[0]!.to).toBe("master");
    expect(matchingNotes[0]!.delivered).toBe(true);
    expect((matchingNotes[0]!.context ?? []).map((c) => c.kind).sort()).toEqual(["diff", "preview", "terminal"]);

    // 7. Open Turn-scoped diff for Turn 2: MUST show ONLY Turn 2's changes (`app/agent-2/page.tsx`),
    //    NOT Turn 1's changes (`app/agent/page.tsx`)!
    await page.getByTestId("panel-tab-changes").click();
    await page.getByTestId("diff-scope-turn").click();
    const turnSelect = page.getByTestId("diff-turn-select");
    await expect(turnSelect).toBeVisible();
    await turnSelect.selectOption("2");
    await expect(page.getByTestId("right-panel")).toContainText("app/agent-2/page.tsx");
    await expect(page.getByTestId("right-panel")).not.toContainText("app/agent/page.tsx");

    // Whole run diff still shows both turns.
    await page.getByTestId("diff-scope-run").click();
    await expect(page.getByTestId("right-panel")).toContainText("app/agent/page.tsx");
    await expect(page.getByTestId("right-panel")).toContainText("app/agent-2/page.tsx");

    // Missing turn checkpoint MUST report available=false (never silently fall back to whole-run diff).
    const missingTurn = (await (
      await fetch(`${fixture.url}/api/runs/${runId}/diff?scope=turn&turn=99`, { headers })
    ).json()) as { available: boolean; reason?: string; diff: string };
    expect(missingTurn.available).toBe(false);
    expect(missingTurn.diff).toBe("");
    expect(missingTurn.reason).toMatch(/checkpoint/i);

    // 8. 320px narrow Direct Agent layout: no horizontal overflow, drawer opens & returns focus to composer on close.
    await page.setViewportSize({ width: 320, height: 680 });
    await page.waitForTimeout(150);
    const narrowOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(narrowOverflow).toBeLessThanOrEqual(0);

    await page.getByRole("button", { name: /Show side panel/i }).click();
    const sheet = page.locator(".sheet");
    await expect(sheet).toBeVisible();
    const sheetOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(sheetOverflow).toBeLessThanOrEqual(0);

    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
    await expect(page.locator(".composer-input")).toBeFocused();
  } finally {
    await fetch(`${fixture.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    });
  }
});

test("stale diff anchor, 320px drawer focus return, missing worktree API rejection, and existing Swarm flow", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(120_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const before = ((await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string })
    .project;
  const projName = `icswarm${Date.now().toString().slice(-6)}`;
  const made = await fetch(`${fixture.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: projName, switch: true }),
  });
  expect(made.ok).toBe(true);

  try {
    // 1. Existing Swarm flow (`mode: "code"`) still completes with full dashboard (Plan, Agents, Review, Activity).
    const swarmId = `ic-swarm-${Date.now().toString().slice(-5)}`;
    await finishedRun(
      fixture,
      swarmId,
      "Plan this small product quickly. A bookshop with home, books, and cart.",
    );

    // 2. Missing worktree API rejects cleanly with 409 + code="worktree_missing" (never silent fallback).
    const missingTerm = await fetch(`${fixture.url}/api/terminals`, {
      method: "POST",
      headers,
      body: JSON.stringify({ run_id: swarmId, worker_id: "page:home" }),
    });
    expect(missingTerm.status).toBe(409);
    const missingBody = (await missingTerm.json()) as { code: string; expected_cwd: string; project_root: string };
    expect(missingBody.code).toBe("worktree_missing");
    expect(missingBody.expected_cwd).toContain("page-home");
    expect(missingBody.project_root).toContain(projName);

    // 3. Stale diff anchor surfaces warning in composer tray instead of silently sending stale lines.
    await page.addInitScript(
      ({ rid }) => {
        localStorage.setItem(
          `tm:run-draft:v1:${rid}`,
          JSON.stringify({
            text: "Check stale anchor",
            clientId: "stale-cid-1",
            feedback: [
              {
                kind: "diff",
                path: "app/home/page.tsx",
                revision: "00000000deadbeef",
                side: "new",
                start_line: 1,
                end_line: 5,
                owner: "page:home",
              },
            ],
          }),
        );
      },
      { rid: swarmId },
    );

    await openFixture(`/runs/${swarmId}`);
    await expect(page.getByTestId("run-headline")).toBeVisible();
    await expect(page.getByTestId("lens-mission")).toBeVisible();
    await expect(page.getByTestId("lens-swarm")).toBeVisible();
    await expect(page.getByTestId("lens-review")).toBeVisible();
    await expect(page.getByTestId("feedback-stale-warning")).toBeVisible();
    await expect(page.getByTestId("feedback-stale-warning")).toContainText("00000000");

    // 4. 320px narrow Swarm layout: no horizontal overflow, drawer opens cleanly.
    await page.setViewportSize({ width: 320, height: 680 });
    await page.waitForTimeout(150);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow).toBeLessThanOrEqual(0);

    await page.getByRole("button", { name: /Show side panel/i }).click();
    const sheet = page.locator(".sheet");
    await expect(sheet).toBeVisible();
    const sheetOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(sheetOverflow).toBeLessThanOrEqual(0);

    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
  } finally {
    await fetch(`${fixture.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    });
  }
});
