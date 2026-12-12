import { expectNeutral } from "./appearance";
import { test, expect, CHOSEN } from "./fixtures";

// O5: race a request across two providers, compare, and merge only the one picked.

test("a race runs the request per provider, holds both, and merges only the one picked", async ({ openFixture, page, daemon }) => {
  test.setTimeout(90_000);
  const fixture = daemon.fixture!;
  await fetch(`${fixture.url}/api/settings`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${fixture.token}` },
    body: JSON.stringify({ roles: CHOSEN }),
  });
  await openFixture("/runs/new");
  await page.getByRole("button", { name: "Options", exact: true }).click();
  await page.getByTestId("race-button").click();
  const pop = page.getByTestId("race-popover");
  await pop.getByTestId("race-grok").click();
  await pop.getByTestId("race-codex").click();
  await expect(page.getByTestId("race-button")).toContainText("Race");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Close options" }).click();
  await page.getByRole("checkbox", { name: "Build without asking me to approve the plan" }).check();
  await page.locator(".composer-input").click();
  await page.keyboard.type("A small bookshop");
  await page.keyboard.press("Enter");
  await page.waitForURL(/\/races\/race-/);

  const cols = page.getByTestId("race-col");
  await expect(cols).toHaveCount(2);
  await expect(cols.nth(0).getByTestId("race-state")).toHaveText(/Done|Failed/, { timeout: 60_000 });
  await expect(cols.nth(1).getByTestId("race-state")).toHaveText(/Done|Failed/, { timeout: 60_000 });
  const label = await cols.filter({ has: page.getByTestId("race-state").filter({ hasText: "Done" }) }).first().getAttribute("aria-label");
  const picked = page.getByRole("region", { name: label! });
  await picked.getByTestId("race-pick").click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Merge winner" }).click();
  await expect(picked.getByTestId("race-state")).toHaveText("Merged");
  await expect(page.getByTestId("race-state").filter({ hasText: "Archived" })).toHaveCount(1);
  await expect(page.getByText(/Merged .*The other runs are archived/)).toBeVisible();
});

test("a failed comparison retries at phone width without exposing server errors", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  let failed = true;
  await page.route("**/api/races/sample", (route) => failed
    ? route.fulfill({ status: 503, json: { error: "internal detail" } })
    : route.fulfill({ json: {
      race: { id: "sample", prompt: "Compare shortlists" },
      runs: ["claude", "codex"].map(provider => ({
        run: provider, provider, model: "x".repeat(100), phase: "done", pages: 3, passed: 2, cost_usd: 0.2,
        active: false, diff: { files: 1, added: 7, removed: 1 },
      })),
    } }));
  await openFixture("/races/sample");
  const race = page.locator(".race-page");
  await expect(race).toContainText("Couldn’t load this race");
  await expect(race).not.toContainText("internal detail");
  failed = false;
  await race.getByRole("button", { name: "Try again" }).click();
  await expect(race.getByTestId("race-col")).toHaveCount(2);
  await expect(race.getByTestId("race-state").first()).toHaveText("Done");
  await expect(race).toContainText("2 of 3 passed");
  expect(await race.evaluate(el => el.scrollWidth <= el.clientWidth)).toBeTruthy();
  await expectNeutral(page, ".race-page *");
});
