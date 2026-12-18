import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expectNeutral } from "./appearance";
import { test, expect, lowContrast } from "./fixtures";

const metric = (value: number | null, known: number, unknown = 0) => ({ value, known, unknown });

// The JSON shape emitted by scripts/swarm/report.py --json, using the sample fixture project.
function sampleReport() {
  return {
    schema_version: 1,
    source: ".taskmaster/runs",
    runs: [
      { id: "run-alpha", ledger: "present", events: "present", calls: 6, malformed_lines: 0 },
      { id: "run-beta", ledger: "missing", events: "present", calls: 0, malformed_lines: 0 },
      { id: "run-partial", ledger: "present", events: "present", calls: 2, malformed_lines: 1 },
    ],
    rows: [
      {
        agent: "master", harness: "opencode", model: "deepseek-v4.1",
        calls: 1, completed: 1, failed: 0, outcome_unknown: 0,
        seconds: metric(2.5, 1), input_tokens: metric(1000, 1), output_tokens: metric(100, 1),
        cache_read_tokens: metric(200, 1), cache_write_tokens: metric(50, 1), total_tokens: metric(1350, 1),
      },
      {
        agent: "page:about", harness: "antigravity", model: null,
        calls: 1, completed: 1, failed: 0, outcome_unknown: 0,
        seconds: metric(1.5, 1), input_tokens: metric(300, 1), output_tokens: metric(100, 1),
        cache_read_tokens: metric(0, 1), cache_write_tokens: metric(0, 1), total_tokens: metric(400, 1),
      },
      {
        agent: "page:home", harness: "codex", model: "gpt-5",
        calls: 2, completed: 1, failed: 1, outcome_unknown: 0,
        seconds: metric(14, 2), input_tokens: metric(2500, 2), output_tokens: metric(320, 2),
        cache_read_tokens: metric(1000, 2), cache_write_tokens: metric(100, 2), total_tokens: metric(3920, 2),
      },
      {
        agent: "reviewer page:home", harness: "claude", model: "claude-sonnet",
        calls: 1, completed: 1, failed: 0, outcome_unknown: 0,
        seconds: metric(3, 1), input_tokens: metric(400, 1), output_tokens: metric(50, 1),
        cache_read_tokens: metric(0, 1), cache_write_tokens: metric(0, 1), total_tokens: metric(450, 1),
      },
      {
        agent: "unit:about/header", harness: "antigravity", model: "gemini-flash",
        calls: 1, completed: 1, failed: 0, outcome_unknown: 0,
        seconds: metric(1, 1), input_tokens: metric(200, 1), output_tokens: metric(50, 1),
        cache_read_tokens: metric(0, 1), cache_write_tokens: metric(0, 1), total_tokens: metric(250, 1),
      },
      {
        agent: "verifier page:home", harness: "opencode", model: "deepseek-v4.1",
        calls: 2, completed: 1, failed: 1, outcome_unknown: 0,
        seconds: metric(1.5, 2), input_tokens: metric(120, 1, 1), output_tokens: metric(40, 2),
        cache_read_tokens: metric(0, 2), cache_write_tokens: metric(0, 2), total_tokens: metric(150, 1, 1),
      },
    ],
    totals: {
      agent: null, harness: null, model: null,
      calls: 8, completed: 6, failed: 2, outcome_unknown: 0,
      seconds: metric(23.5, 8), input_tokens: metric(4520, 7, 1), output_tokens: metric(660, 8),
      cache_read_tokens: metric(1200, 8), cache_write_tokens: metric(150, 8), total_tokens: metric(6520, 7, 1),
    },
    unknowns: {
      missing_ledger_runs: ["run-beta"],
      empty_ledger_runs: [],
      malformed_lines: 1,
      fields: { model: 1, outcome: 0, timing: 0, tokens: 1 },
    },
  };
}

test("Swarm shows totals, model and agent comparisons, runs, and unknown data from the report", async ({ open, page }) => {
  await page.route("**/api/swarm/report", (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().postDataJSON()).toEqual({});
    return route.fulfill({ json: sampleReport() });
  });
  await open("/swarm");

  const swarm = page.getByTestId("swarm-page");
  await expect(swarm.getByRole("heading", { level: 1, name: "Swarm" })).toBeVisible();
  await expect(swarm.getByText(".taskmaster/runs", { exact: true })).toBeVisible();

  // Totals are the exact aggregates from the report, with unknown cells kept visible.
  const stats = swarm.locator(".swarm-stats");
  await expect(stats).toContainText("Calls");
  await expect(stats).toContainText("8");
  await expect(stats).toContainText("Completed");
  await expect(stats).toContainText("6");
  await expect(stats).toContainText("Failed");
  await expect(stats).toContainText("23.50s");
  await expect(stats).toContainText("6,520");
  await expect(stats).toContainText("1 unknown");
  await expect(swarm.locator(".swarm-token-split")).toContainText("4,520");
  await expect(swarm.locator(".swarm-token-split")).toContainText("1 unknown");

  // Default comparison groups rows by model, using the report's metrics only.
  await expect(swarm.getByRole("heading", { name: "Compare by model" })).toBeVisible();
  const byModel = swarm.getByRole("table", { name: "Comparison by model" });
  await expect(byModel).toBeVisible();
  const deepseek = byModel.getByRole("row", { name: /deepseek-v4\.1/ });
  await expect(deepseek).toContainText("3");
  await expect(deepseek).toContainText("1,500");
  await expect(deepseek).toContainText("1 unknown");
  const gpt = byModel.getByRole("row", { name: /gpt-5/ });
  await expect(gpt).toContainText("14.00s");
  await expect(gpt).toContainText("3,920");

  const rows = swarm.getByRole("table", { name: "Agent, harness and model metrics" });
  await expect(rows).toBeVisible();
  const verifier = rows.getByRole("row", { name: /verifier page:home/ });
  await expect(verifier).toContainText("1 unknown");
  await expect(verifier).toContainText("150");
  const unknownModel = rows.getByRole("row", { name: /page:about antigravity Unknown/ });
  await expect(unknownModel).toContainText("400");

  // Runs and unknowns are reported without inventing missing values.
  await expect(swarm.getByRole("heading", { name: "Unknown data" })).toBeVisible();
  const notes = swarm.locator(".swarm-notes");
  await expect(notes).toContainText("run-beta");
  await expect(notes).toContainText("has no ledger.jsonl");
  await expect(notes).toContainText("1 malformed ledger line was skipped");
  await expect(notes).toContainText("model: 1, tokens: 1");
  const runList = swarm.locator(".swarm-run-list");
  await expect(runList).toContainText("run-alpha");
  await expect(runList).toContainText("ledger missing");
  await expect(runList).toContainText("1 malformed line");

  await expectNeutral(page, ".swarm-page *");
  expect(await lowContrast(page)).toEqual([]);
});

test("Swarm filters by agent, harness, model and search, and compares by another dimension", async ({ open, page }) => {
  await page.route("**/api/swarm/report", (route) => route.fulfill({ json: sampleReport() }));
  await open("/swarm");
  const swarm = page.getByTestId("swarm-page");
  const status = swarm.locator(".swarm-result-status");

  await expect(status).toHaveText("Showing 6 of 6 rows.");

  await swarm.getByLabel("Filter by model").selectOption("gpt-5");
  await expect(swarm.getByText("Filtered to matching rows")).toBeVisible();
  await expect(status).toHaveText("Showing 1 of 6 rows matching the current filters.");
  await expect(swarm.locator(".swarm-stats")).toContainText("3,920");
  const filteredCompare = swarm.getByRole("table", { name: "Comparison by model" });
  await expect(filteredCompare.getByRole("row")).toHaveCount(2); // header + gpt-5
  await expect(filteredCompare).not.toContainText("deepseek-v4.1");
  await swarm.getByRole("button", { name: "Clear filters" }).click();
  await expect(status).toHaveText("Showing 6 of 6 rows.");

  await swarm.getByLabel("Filter by agent").selectOption("page:home");
  await expect(status).toHaveText("Showing 1 of 6 rows matching the current filters.");
  await swarm.getByRole("button", { name: "Clear filters" }).click();

  await swarm.getByLabel("Filter by harness").selectOption("opencode");
  await expect(status).toHaveText("Showing 2 of 6 rows matching the current filters.");
  await swarm.getByRole("button", { name: "Clear filters" }).click();

  // Unknown models are a real filter option, not silently dropped.
  await swarm.getByLabel("Filter by model").selectOption({ label: "Unknown" });
  await expect(status).toHaveText("Showing 1 of 6 rows matching the current filters.");
  await expect(swarm.getByRole("table", { name: "Agent, harness and model metrics" })).toContainText("page:about");
  await swarm.getByLabel("Filter by model").selectOption("all");

  // Switching the comparison dimension and sorting is real aggregation over the same rows.
  await swarm.getByRole("button", { name: "Agent", exact: true }).click();
  await expect(swarm.getByRole("heading", { name: "Compare by agent" })).toBeVisible();
  const byAgent = swarm.getByRole("table", { name: "Comparison by agent" });
  await expect(byAgent.getByRole("row", { name: /^page:home\b/ })).toContainText("2");
  await swarm.getByRole("button", { name: "Harness", exact: true }).click();
  await expect(swarm.getByRole("heading", { name: "Compare by harness" })).toBeVisible();
  await swarm.getByLabel("Sort comparison and rows").selectOption("total_tokens");
  await expect(swarm.locator(".swarm-table tbody tr").first()).toContainText("3,920");

  // Search matches labels and shows a clear empty state when nothing matches.
  await swarm.getByRole("searchbox", { name: "Search agent, harness or model" }).fill("verifier");
  await expect(status).toHaveText("Showing 1 of 6 rows matching the current filters.");
  await expect(swarm.getByRole("table", { name: "Agent, harness and model metrics" })).toContainText("1 unknown");
  await swarm.getByRole("searchbox", { name: "Search agent, harness or model" }).fill("no-such-agent");
  await expect(swarm.getByText("No rows match these filters", { exact: true })).toBeVisible();
  await swarm.locator(".empty").getByRole("button", { name: "Clear filters" }).click();
  await expect(status).toHaveText("Showing 6 of 6 rows.");
});

test("Swarm shows an honest empty state for no runs and for runs without ledgers", async ({ open, page }) => {
  let posted: unknown = null;
  let method = "";
  await page.route("**/api/swarm/report", async (route) => {
    method = route.request().method();
    posted = route.request().postDataJSON();
    await route.fulfill({ json: { rows: [], runs: [] } });
  });
  await open("/swarm");
  const swarm = page.getByTestId("swarm-page");
  await expect(swarm.getByText("No runs to report", { exact: true })).toBeVisible();
  expect(method).toBe("POST");
  expect(posted).toEqual({});
  await expect(swarm.locator("table")).toHaveCount(0);

  // A run with no ledger still reports unknowns, but no invented metrics.
  await page.unroute("**/api/swarm/report");
  await page.route("**/api/swarm/report", (route) => route.fulfill({
    json: {
      schema_version: 1,
      source: ".taskmaster/runs",
      runs: [{ id: "run-missing", ledger: "missing", events: "present", calls: 0, malformed_lines: 0 }],
      rows: [],
      totals: {
        agent: null, harness: null, model: null,
        calls: 0, completed: 0, failed: 0, outcome_unknown: 0,
        seconds: metric(null, 0), input_tokens: metric(null, 0), output_tokens: metric(null, 0),
        cache_read_tokens: metric(null, 0), cache_write_tokens: metric(null, 0), total_tokens: metric(null, 0),
      },
      unknowns: {
        missing_ledger_runs: ["run-missing"],
        empty_ledger_runs: [],
        malformed_lines: 0,
        fields: { model: 0, outcome: 0, timing: 0, tokens: 0 },
      },
    },
  }));
  await page.reload();
  await expect(swarm.getByText("No ledger rows yet", { exact: true })).toBeVisible();
  await expect(swarm.locator(".swarm-stats")).toContainText("Calls");
  await expect(swarm.locator(".swarm-stats")).toContainText("Unknown");
  await expect(swarm.locator(".swarm-notes")).toContainText("run-missing");
  await expect(swarm.locator(".swarm-run-list")).toContainText("ledger missing");
});

test("Swarm retries after an error and stays inside phone and 320px viewports", async ({ open, page }) => {
  let failing = true;
  await page.route("**/api/swarm/report", (route) => failing
    ? route.fulfill({ status: 503, json: { error: "swarm report unavailable" } })
    : route.fulfill({ json: sampleReport() }));
  await open("/swarm");
  const swarm = page.getByTestId("swarm-page");
  await expect(swarm.getByRole("alert")).toBeVisible();
  failing = false;
  await swarm.getByRole("button", { name: "Try again" }).click();
  await expect(swarm.getByRole("table", { name: "Comparison by model" })).toBeVisible();

  for (const [width, height] of [[1360, 860], [390, 844], [320, 568]] as const) {
    await page.setViewportSize({ width, height });
    await page.evaluate(() => document.fonts.ready);
    const overflow = await swarm.evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(overflow, `swarm overflow at ${width}px`).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), `document overflow at ${width}px`).toBeTruthy();
  }
  expect(await lowContrast(page)).toEqual([]);
});

test("Swarm reads the selected project through the authenticated daemon", async ({ daemon, open, page }) => {
  const root = join(daemon.project, ".taskmaster", "runs");
  mkdirSync(root, { recursive: true });
  const run = mkdtempSync(join(root, "dashboard-"));
  try {
    writeFileSync(join(run, "ledger.jsonl"), JSON.stringify({
      role: "planner", harness: "opencode", model_used: "fixture-swarm-model",
      input: 100, output: 20, cache_read: 0, cache_write: 0, seconds: 2, ok: true,
    }) + "\n");
    await open("/swarm");
    const row = page.getByRole("row", { name: /fixture-swarm-model 1 row/ });
    await expect(row).toBeVisible();
    await expect(row).toContainText("120");
  } finally {
    rmSync(run, { recursive: true, force: true });
  }
});
