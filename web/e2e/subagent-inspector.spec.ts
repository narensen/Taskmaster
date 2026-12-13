import { test, expect, finishedRun, lowContrast } from "./fixtures";

test("Subagents inspector opens nested worker without losing parent draft, attaches result, survives reload, labels read-only agents, and checks 320px + contrast", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  const runId = "subagent-inspector-run";
  await finishedRun(fixture, runId, "Inspect nested workers and verify read-only inspector behavior.");

  const now = new Date().toISOString();
  const syntheticEntries = [
    {
      at: now,
      agent: { id: "master", role: "planner", call: 1 },
      kind: "start",
      brief: "Coordinate nested specialist workers.",
    },
    {
      at: now,
      agent: { id: "master", role: "planner", call: 1 },
      kind: "delegate_start",
      child: "delegate/root-research",
      title: "Architecture Researcher",
      isolation: "inherit",
    },
    {
      at: now,
      agent: {
        id: "delegate/root-research",
        role: "subagent",
        title: "Architecture Researcher",
        kind: "research",
        parent: "master",
        isolation: "inherit",
        writable: false,
        harness: "claude",
        model: "claude-sonnet-4-6",
        call: 1,
      },
      kind: "start",
      brief: "Audit auth middleware and delegate token verification check",
    },
    {
      at: now,
      agent: {
        id: "delegate/root-research",
        role: "subagent",
        title: "Architecture Researcher",
        kind: "research",
        parent: "master",
        call: 1,
      },
      kind: "delegate_start",
      child: "delegate/nested-token",
      title: "Token Verifier",
      isolation: "inherit",
    },
    {
      at: now,
      agent: {
        id: "delegate/nested-token",
        role: "subagent",
        title: "Token Verifier",
        kind: "review",
        parent: "delegate/root-research",
        isolation: "inherit",
        writable: false,
        harness: "claude",
        model: "claude-haiku-4-5",
        call: 1,
      },
      kind: "start",
      brief: "Check JWT expiry validation in crates/tm-daemon/src/auth.rs",
    },
    {
      at: now,
      agent: {
        id: "delegate/nested-token",
        role: "subagent",
        title: "Token Verifier",
        kind: "review",
        parent: "delegate/root-research",
        call: 1,
      },
      kind: "text",
      text: "Found missing clock-skew tolerance in auth.rs line 88; recommend 30s leeway.",
    },
    {
      at: now,
      agent: {
        id: "delegate/nested-token",
        role: "subagent",
        title: "Token Verifier",
        kind: "review",
        parent: "delegate/root-research",
        call: 1,
      },
      kind: "end",
      ok: true,
      seconds: 2.1,
    },
    {
      at: now,
      agent: {
        id: "delegate/root-research",
        role: "subagent",
        title: "Architecture Researcher",
        kind: "research",
        parent: "master",
        call: 1,
      },
      kind: "text",
      text: "Auth audit finished; see Token Verifier findings.",
    },
    {
      at: now,
      agent: {
        id: "delegate/root-research",
        role: "subagent",
        title: "Architecture Researcher",
        kind: "research",
        parent: "master",
        call: 1,
      },
      kind: "end",
      ok: true,
      seconds: 4.3,
    },
  ];

  await page.route(`**/api/runs/${runId}`, async (route) => {
    const res = await route.fetch();
    const json = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...json, active: false, phase: "done" } });
  });
  await page.route(new RegExp(`/api/runs/${runId}/agents(?:\\?|$)`), async (route) => {
    const res = await route.fetch();
    const json = (await res.json()) as { entries: unknown[]; total: number; offset: number };
    const entries = [...(json.entries ?? []), ...syntheticEntries];
    await route.fulfill({ response: res, json: { ...json, entries, total: entries.length } });
  });

  await openFixture(`/runs/${runId}`);

  // 1. Type an unsent draft in the parent composer BEFORE inspecting subagents.
  await page.locator(".composer-input").click();
  await page.keyboard.type("Keep this parent draft untouched while inspecting");

  // 2. Click inline subagent link -> opens right-panel inspector WITHOUT leaving parent chat or losing draft.
  const rootCard = page.locator("[data-agent='delegate/root-research']");
  await expect(rootCard).toBeVisible();
  await rootCard.getByRole("link", { name: /Architecture Researcher/ }).click();

  const inspector = page.getByTestId("subagent-inspector");
  await expect(inspector).toBeVisible();
  await expect(page).toHaveURL(new RegExp(`/runs/${runId}\\?agent=delegate%2Froot-research`));
  await expect(page.locator(".composer-input")).toContainText("Keep this parent draft untouched while inspecting");

  // 3. Verify lineage, task, status, elapsed time, last activity, and read-only provider-native labeling.
  await expect(inspector.getByTestId("subagent-lineage")).toContainText("Architecture Researcher");
  await expect(inspector.getByTestId("subagent-task")).toContainText("Audit auth middleware");
  await expect(inspector.getByTestId("subagent-status")).toBeVisible();
  await expect(inspector.getByTestId("subagent-elapsed")).toBeVisible();
  await expect(inspector.getByTestId("subagent-readonly-label")).toContainText("Read-only (provider-native)");
  await expect(inspector.getByTestId("subagent-direct-steer")).toHaveCount(0);

  // 4. Open nested child worker (`Token Verifier`) from inside the inspector.
  await inspector.getByTestId("subagent-children").getByRole("link", { name: /Token Verifier/ }).click();
  await expect(inspector).toHaveAttribute("data-agent-id", "delegate/nested-token");
  await expect(inspector.getByTestId("subagent-lineage")).toContainText("Architecture Researcher");
  await expect(inspector.getByTestId("subagent-lineage")).toContainText("Token Verifier");
  await expect(page).toHaveURL(new RegExp(`/runs/${runId}\\?agent=delegate%2Fnested-token`));

  // 5. Attach nested worker's actual output back into the parent composer draft.
  await inspector.getByTestId("subagent-use-result").click();
  await expect(page.getByTestId("feedback-chip-subagent")).toBeVisible();
  await expect(page.getByTestId("feedback-chip-subagent")).toContainText("Token Verifier");
  const draftJson = await page.evaluate((rid) => localStorage.getItem(`tm:run-draft:v1:${rid}`) ?? "", runId);
  expect(draftJson).toContain("clock-skew tolerance in auth.rs line 88");

  // 6. Reload and verify ?agent link STILL reopens Token Verifier AND parent draft + attached result survive!
  await page.reload();
  await expect(page.getByTestId("subagent-inspector")).toHaveAttribute("data-agent-id", "delegate/nested-token");
  await expect(page.locator(".composer-input")).toContainText("Keep this parent draft untouched while inspecting");
  await expect(page.getByTestId("feedback-chip-subagent")).toContainText("Token Verifier");

  // 7. Verify SemanticLink accents & AA contrast in BOTH dark and light themes + keyboard focus.
  const darkColors = await page.evaluate(() => {
    const agent = document.querySelector(".tm-sem-link--agent");
    return agent ? getComputedStyle(agent).color : null;
  });
  expect(darkColors).toBeTruthy();
  expect(await lowContrast(page)).toEqual([]);

  // Switch to light theme and verify contrast stays >= 4.5:1.
  await page.evaluate(() => {
    const p = JSON.parse(localStorage.getItem("taskmaster.prefs") ?? "{}");
    localStorage.setItem("taskmaster.prefs", JSON.stringify({ ...p, theme: "light" }));
  });
  await page.reload();
  await expect(page.locator(".shell")).toHaveClass(/theme-light/);
  await expect(page.getByTestId("subagent-inspector")).toBeVisible();
  expect(await lowContrast(page)).toEqual([]);

  // 8. Test 320px phone drawer layout: zero horizontal overflow, closing inspector restores focus to composer.
  await page.setViewportSize({ width: 320, height: 680 });
  await page.locator("[data-agent='delegate/root-research']").getByRole("link", { name: /Architecture Researcher/ }).click();
  const sheet = page.locator(".sheet");
  await expect(sheet).toBeVisible();
  await expect(sheet.getByTestId("subagent-inspector")).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(0);

  await sheet.getByTestId("subagent-inspector-close").click();
  await expect(sheet).toBeHidden();
  await expect(page.locator(".composer-input")).toBeFocused();
});
