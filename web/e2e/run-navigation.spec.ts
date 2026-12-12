import { expectNeutral } from "./appearance";
import { test, expect, finishedRun, planForPage } from "./fixtures";

test("run tools stay closed until requested and phone navigation fits without scrolling", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "run-tools", "A shop");
  await openFixture("/runs/run-tools");
  const views = page.getByRole("navigation", { name: "Run views" });
  await expect(views).toBeVisible();
  await expect(page.getByTestId("right-panel")).toHaveCount(0);
  await page.getByRole("button", { name: "Show side panel" }).click();
  await expect(page.getByTestId("right-panel")).toBeVisible();
  await openFixture("/runs/run-tools");
  await expect(views).toBeVisible();
  await expect(page.getByTestId("right-panel")).toHaveCount(0);
  await page.setViewportSize({ width: 320, height: 680 });
  for (const name of ["Plan", "Activity", "Agents", "Review", "Usage"]) {
    const button = views.getByRole("button", { name });
    await expect(button).toBeInViewport({ ratio: 0.99 });
    await button.click();
    await expect(button).toHaveAttribute("aria-current", "page");
    await expectNeutral(page, ".run-main, .run-main *, .titlebar *");
    expect(await page.evaluate(() => [...document.querySelectorAll(".flow-top, .flow-top-actions, .run-navigation, .run-navigation nav, .run-composer-foot .composer-group")]
      .filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.className))).toEqual([]);
  }
  const toggle = page.getByRole("button", { name: "Show side panel" });
  await toggle.click();
  const dialog = page.getByRole("dialog", { name: "Run tools" });
  await expect(dialog.getByRole("button", { name: "Close panel" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(toggle).toBeFocused();
});

test("Agents shows recorded work during a board outage and opens the matching activity", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "run-agents", planForPage("shipping"));
  let offline = true;
  let reads = 0;
  await page.route("**/api/runs/run-agents/swarm", (route) => {
    reads++;
    return offline ? route.fulfill({ status: 503, json: { error: "raw daemon detail" } }) : route.continue();
  });
  await page.setViewportSize({ width: 320, height: 680 });
  await openFixture("/runs/run-agents");
  await page.getByRole("button", { name: "Issues", exact: true }).click();
  await page.getByTestId("lens-swarm").click();
  const agents = page.getByRole("region", { name: "Run agents" });
  await expect(agents).toContainText("Master");
  const worker = agents.getByRole("button", { name: /Inspect Worker.*shipping/i });
  await expect(worker).toBeVisible();
  await expect(page.getByTestId("swarm-lens")).not.toContainText("raw daemon detail");
  const retry = page.getByRole("alert").getByRole("button", { name: "Retry" });
  await expect(retry).toBeVisible();
  offline = false;
  const before = reads;
  await retry.click();
  await expect(page.getByTestId("swarm-add-toggle")).toBeVisible();
  await expect(page.getByTestId("swarm-post-input")).toBeHidden();
  expect(reads).toBe(before + 1);
  await worker.click();
  await expect(page.getByTestId("lens-stream")).toHaveAttribute("aria-current", "page");
  await expect(page.locator('[data-agent="page:shipping"]')).toBeFocused();
  await expect(page.locator('[data-agent="page:shipping"] [data-testid=agent-headline]').first()).toHaveAttribute("aria-expanded", "true");
});

test("a merge and passed units never stand in for missing or timed-out checks", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "run-checks", planForPage("profile"));
  const checks = [{ name: "Lint", status: "passed" }, { name: "Browser", status: "timeout" }];
  const fixture = daemon.fixture!;
  const response = await fetch(`${fixture.url}/api/runs/run-checks`, { headers: { authorization: `Bearer ${fixture.token}` } });
  expect(response.ok).toBe(true);
  const body = await response.json();
  await page.route("**/api/runs/run-checks", (route) =>
    route.fulfill({ json: { ...body, merged: true, report: { ...body.report, pending: [], checks } } }));
  await openFixture("/runs/run-checks");
  await expect(page.getByTestId("done-checks-meta")).toHaveText("Checks · 1 of 2 passed");
  await expect(page.getByTestId("done-checks")).toContainText("timed out");
  await expect(page.getByTestId("done-summary")).not.toContainText("all checks passed");
  await page.getByTestId("lens-review").click();
  await expect(page.getByTestId("review-confidence-card")).toContainText("1/2 checks passed");
  await expect(page.getByTestId("review-confidence-card")).toContainText("Needs review");
  checks.length = 0;
  await openFixture("/runs/run-checks");
  await expect(page.getByTestId("done-checks-meta")).toHaveText("No check results recorded.");
  await expect(page.getByTestId("done-summary")).not.toContainText("all checks passed");
});

test("the plan adapts to the available pane and the unit inspector returns focus", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "plan-width", planForPage("listings"));
  await openFixture("/runs/plan-width?lens=mission");
  const plan = page.getByRole("region", { name: "Plan dependencies" });
  await expect(plan.locator("svg.dag-edges")).toBeVisible();
  await page.setViewportSize({ width: 320, height: 700 });
  const unit = page.getByTestId("dag-node-listings");
  await expect(unit).toBeVisible();
  await expect.poll(() => plan.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  await unit.click();
  await expect(page.getByRole("region", { name: "Unit listings details" })).toBeFocused();
  await page.getByRole("button", { name: "Close inspector" }).click();
  await expect(unit).toBeFocused();
  await page.getByTestId("lens-telemetry").click();
  const usage = page.locator(".telemetry-kpi-grid");
  await expect(usage).toBeVisible();
  expect(await usage.evaluate((grid) => new Set([...grid.children].map((child) => child.getBoundingClientRect().top)).size)).toBe(2);
});

test("checkpoint failures offer retry and restoring history requires confirmation", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "history-errors", "A shop");
  let reads = 0;
  await page.route("**/api/runs/history-errors/checkpoints", (route) => ++reads === 1
    ? route.fulfill({ status: 503, json: { error: "raw daemon error" } })
    : route.fulfill({ json: { checkpoints: [], turn_checkpoints: [{ turn: 1, commit: "1234567" }] } }));
  await openFixture("/runs/history-errors");
  await page.getByTestId("run-checkpoints-btn").click();
  const drawer = page.getByTestId("run-checkpoints-drawer");
  await expect(drawer.getByRole("alert")).toContainText("Couldn’t load checkpoints");
  await drawer.getByRole("button", { name: "Retry" }).click();
  await drawer.getByRole("button", { name: "Restore turn" }).click();
  await expect(page.getByText("Restore turn 1?")).toBeVisible();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(drawer).toBeVisible();
  expect(reads).toBe(2);
});

test("Review recovers a failed diff and keeps edits after a failed save", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "review-retry", planForPage("receipts"));
  await page.setViewportSize({ width: 320, height: 700 });
  await page.route("**/api/runs/review-retry/diff?*", (route) =>
    route.fulfill({ status: 503, json: { error: "raw daemon detail" } }), { times: 1 });
  await openFixture("/runs/review-retry?lens=review");
  const review = page.getByTestId("review-lens");
  await expect(review.getByRole("alert")).toContainText("Couldn’t load");
  await review.getByRole("button", { name: "Retry" }).click();
  const edit = review.getByTestId("review-edit-file").first();
  await expect(edit).toBeVisible();
  await review.getByRole("button", { name: "Review tools" }).click();
  expect(await review.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  await edit.click();
  const editor = page.getByTestId("review-inline-editor").getByRole("textbox");
  await expect(editor).toBeVisible();
  await editor.fill("Updated receipt");
  await page.route("**/api/**", (route) => route.request().method() === "GET"
    ? route.continue()
    : route.fulfill({ status: 503, json: { error: "raw daemon detail" } }));
  await page.getByTestId("review-save-file").click();
  await expect(page.getByText("Could not save file")).toBeVisible();
  await expect(editor).toHaveValue("Updated receipt");
  await edit.click();
  await expect(page.getByText("Discard unsaved changes?")).toBeVisible();
  await page.getByRole("button", { name: "Cancel", exact: true }).last().click();
  await expect(editor).toHaveValue("Updated receipt");
});

test("Attempts recovers saved patches without duplicating the current run review", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "attempt-history", planForPage("catalog"));
  let failed = true;
  await page.route("**/api/runs/attempt-history/attempts/*", route => failed
    ? route.fulfill({ status: 503, json: { error: "raw error" } })
    : route.fulfill({ json: { attempts: [{ outcome: "merged", diff: "diff --git a/catalog.ts b/catalog.ts\n--- a/catalog.ts\n+++ b/catalog.ts\n@@ -1 +1 @@\n-const limit = 10;\n+const limit = 20;\n" }] } }));
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await openFixture("/runs/attempt-history");
    await page.getByRole("button", { name: "Show side panel" }).click();
    await page.getByRole("tab", { name: "Attempts" }).click();
    const panel = page.getByTestId("right-panel");
    if (failed) {
      await expect(panel).toContainText("Couldn’t load attempts");
      failed = false;
      await panel.getByRole("button", { name: "Try again" }).click();
    }
    await expect(panel).toContainText("catalog.ts");
    await expect(panel.getByRole("tab", { name: "Diff" })).toHaveCount(0);
    expect(await panel.locator(".toolbar").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.TM_ATTEMPT_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({ path: process.env.TM_ATTEMPT_SHOTS + "/" + (width === 1440 ? "d" : "m") + "-attempts.png" });
    }
  }
});
