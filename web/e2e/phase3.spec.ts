import { test, expect, finishedRun } from "./fixtures";

test("Phase 3: GitChip workbench, split-pane workspace tabs, and inline voice dictation", async ({
  open,
  page,
}) => {
  // 1. Composer inline voice dictation button on Home and New Run.
  await open("/");
  await expect(page.getByTestId("gallery-dictate-btn")).toBeVisible();

  await open("/runs/new");
  await expect(page.getByTestId("new-run-dictate-btn")).toBeVisible();

  // 2. Interactive GitChip Workbench popover (Changes / Branches / Stash / Conflicts).
  const chip = page.getByTestId("git-chip");
  await expect(chip).toBeVisible();
  await chip.click();
  const workbench = page.getByTestId("git-workbench");
  await expect(workbench).toBeVisible();
  await workbench.getByRole("tab", { name: /Branches/i }).click();
  await expect(workbench.getByTestId("git-new-branch-input")).toBeVisible();
  await workbench.getByRole("tab", { name: /Stash/i }).click();
  await workbench.getByRole("tab", { name: /Conflicts/i }).click();
  await page.keyboard.press("Escape");
  await expect(workbench).toHaveCount(0);

  // 3. Multi-tab & split-pane workspace toggle in TitleBar.
  const splitBtn = page.getByTestId("split-pane-btn");
  await expect(splitBtn).toBeVisible();
  await splitBtn.click();
  await expect(page.getByTestId("workspace-split")).toBeVisible();
  await expect(page.getByTestId("workspace-tabs")).toHaveCount(0);
  await page.getByLabel("Split pane view").selectOption("/reviews");
  await expect(page.getByLabel("Split pane view")).toHaveValue("/reviews");
  await splitBtn.click();
  await expect(page.getByTestId("workspace-split")).toHaveCount(0);
});

test("Phase 3: ReviewLens 2.0 tour, blast-radius graph, stacked PR preview, and inline file editor", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  const id = `p3-ui-${Date.now().toString(36)}`;
  await finishedRun(fixture, id, "Plan this small product quickly. A tiny shop.");

  await openFixture(`/runs/${encodeURIComponent(id)}`);
  await expect(page.getByTestId("lens-bar")).toBeVisible();
  await expect(page.getByTestId("run-dictate-btn")).toBeVisible();

  await page.getByTestId("lens-review").click();
  await expect(page.getByTestId("review-lens")).toBeVisible();
  await expect(page.getByTestId("review-tour-layers")).toBeVisible();

  const blastBtn = page.getByTestId("toggle-blast-graph");
  await expect(blastBtn).toBeVisible();
  await blastBtn.click();
  await expect(page.getByTestId("blast-radius-panel")).toBeVisible();

  const stackBtn = page.getByTestId("stack-prs-btn");
  if ((await stackBtn.count()) > 0) {
    await stackBtn.click();
    await expect(page.getByTestId("stack-prs-banner")).toBeVisible();
  }

  const editBtns = page.getByTestId("review-edit-file");
  if ((await editBtns.count()) > 0) {
    await editBtns.first().click();
    await expect(page.getByTestId("review-inline-editor")).toBeVisible();
  }
});
