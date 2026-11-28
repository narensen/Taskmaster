import { expect } from "@playwright/test";
import { sse, test } from "./fixtures";

function failedRunPayload(id: string, overrides: Record<string, unknown> = {}) {
  return {
    id,
    phase: "failed",
    active: false,
    cancelled: false,
    error: "worker crashed with token sk-secret-e2e-99999",
    limit: null,
    branch: null,
    merged: null,
    pages: [{ id: "api", route: null, state: "failed", tier: "worker", repairs: 1 }],
    estimate: null,
    spent: {
      calls: 1,
      input: 10,
      output: 5,
      cache_read: 0,
      cache_write: 0,
      tokens: 15,
      fresh: 15,
      cost_usd: 0,
      unpriced_calls: 1,
      seconds: 1.2,
      by_role: {},
      by_model: {},
    },
    review_rounds: 0,
    amendments: 0,
    plan: {
      kind: "cli",
      contracts: [],
      pages: [{ id: "api", route: "/", owned_glob: "src/**", cites: [], brief: "Build api" }],
      estimate: { tokens: 0, usd: 0, priced: false },
    },
    prompt: "Build api",
    roles: { master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" },
    models: {},
    ...overrides,
  };
}

async function routeRunApis(page: import("@playwright/test").Page, id: string, runPayload: Record<string, unknown>) {
  page.on("pageerror", (err) => {
    throw err;
  });
  await page.route(`**/api/runs/${id}`, (route) => route.fulfill({ json: runPayload }));
  await page.route(`**/api/runs/${id}/ledger*`, (route) =>
    route.fulfill({ json: { totals: runPayload.spent, entries: [], after: 0, total_entries: 0 } }),
  );
  await page.route(`**/api/runs/${id}/agents*`, (route) =>
    route.fulfill({ json: { entries: [], next: 0, window_start: 0, has_older: false, older_calls: [] } }),
  );
  await page.route(`**/api/runs/${id}/events*`, (route) => route.fulfill({ json: { events: [], next: 0 } }));
  await page.route(`**/api/runs/${id}/stream*`, (route) =>
    route.fulfill({
      status: 200,
      contentType: "text/event-stream",
      body: sse([{ event: "idle", data: {} }]),
    }),
  );
  await page.route(`**/api/runs/${id}/notes*`, (route) => route.fulfill({ json: { notes: [] } }));
  await page.route(`**/api/approvals*`, (route) => route.fulfill({ json: { approvals: [], mode: "risky", timeout_secs: 60 } }));
  await page.route(`**/api/runs/${id}/preview*`, (route) => route.fulfill({ json: { available: false, state: "none" } }));
}

test("failed run asks before pulling a scrubbed GitHub issue and submits only on explicit confirmation", async ({ open, page }) => {
  const runId = "rsi-e2e-failed";
  await routeRunApis(page, runId, failedRunPayload(runId));

  let reportCalls = 0;
  let lastConsent: unknown = null;
  let lastBody = "";
  await page.route("**/api/rsi/draft", async (route) => {
    const resp = await route.fetch();
    const json = (await resp.json()) as Record<string, unknown>;
    await route.fulfill({ json: { ...json, can_post: true, via: "gh" } });
  });
  await page.route("**/api/rsi/report", async (route) => {
    reportCalls += 1;
    const reqBody = route.request().postDataJSON() as { consent?: unknown; body?: string; repo?: string; title?: string };
    lastConsent = reqBody.consent;
    lastBody = reqBody.body ?? "";
    await route.fulfill({
      json: {
        ok: true,
        via: "gh",
        repo: reqBody.repo ?? "narensen/Taskmaster",
        number: 42,
        url: "https://github.com/narensen/Taskmaster/issues/42",
      },
    });
  });

  await open(`/runs/${runId}`);

  // 1. Prompt asks permission first without filing anything yet.
  const prompt = page.getByTestId("rsi-prompt");
  await expect(prompt).toBeVisible();
  await expect(prompt).toContainText("Pull a GitHub issue for this error?");
  expect(reportCalls).toBe(0);

  // 2. Clicking review fetches real scrubbed draft from daemon and opens editable preview.
  await page.getByTestId("rsi-open").click();
  const preview = page.getByTestId("rsi-preview");
  await expect(preview).toBeVisible();
  await expect(page.getByTestId("rsi-title")).toBeVisible();
  const bodyValue = await page.getByTestId("rsi-body").inputValue();
  expect(bodyValue).not.toContain("sk-secret-e2e-99999");
  expect(bodyValue).toContain("•••");
  await expect(page.getByTestId("rsi-github-url")).toBeVisible();
  expect(reportCalls).toBe(0);

  // 3. Explicit confirmation calls POST /api/rsi/report with consent: true.
  await page.getByTestId("rsi-submit").click();
  await expect(page.getByTestId("rsi-created")).toContainText("https://github.com/narensen/Taskmaster/issues/42");
  expect(reportCalls).toBe(1);
  expect(lastConsent).toBe(true);
  expect(lastBody).not.toContain("sk-secret-e2e-99999");
});

test("dismissing True RSI prompt remembers dismissal and never calls report", async ({ open, page }) => {
  const runId = "rsi-e2e-dismiss";
  await routeRunApis(page, runId, failedRunPayload(runId));

  let reportCalls = 0;
  await page.route("**/api/rsi/report", async (route) => {
    reportCalls += 1;
    await route.abort();
  });

  await open(`/runs/${runId}`);
  const prompt = page.getByTestId("rsi-prompt");
  await expect(prompt).toBeVisible();
  await page.getByTestId("rsi-dismiss").click();
  await expect(prompt).toHaveCount(0);
  await page.reload();
  await expect(page.getByTestId("done-summary")).toBeVisible();
  await expect(prompt).toHaveCount(0);
  expect(reportCalls).toBe(0);
});

test("cancelled and quota-limited runs do not trigger True RSI prompt", async ({ open, page }) => {
  const cancelledId = "rsi-e2e-cancelled";
  await routeRunApis(page, cancelledId, failedRunPayload(cancelledId, { cancelled: true, error: "cancelled" }));
  await open(`/runs/${cancelledId}`);
  await expect(page.getByTestId("done-summary")).toBeVisible();
  await expect(page.getByTestId("rsi-prompt")).toHaveCount(0);

  const limitedId = "rsi-e2e-limited";
  await routeRunApis(
    page,
    limitedId,
    failedRunPayload(limitedId, {
      error: "Quota exhausted",
      limit: { provider: "codex", role: "worker", kind: "quota", reset: null, raw: "quota exceeded" },
    }),
  );
  await open(`/runs/${limitedId}`);
  await expect(page.getByTestId("done-summary")).toBeVisible();
  await expect(page.getByTestId("rsi-prompt")).toHaveCount(0);
});

test("Settings True RSI toggle persists ask_on_error setting", async ({ open, page }) => {
  await open("/settings#rsi");
  const setting = page.getByTestId("rsi-setting");
  await expect(setting).toBeVisible();
  const sw = setting.getByRole("switch");
  await expect(sw).toHaveAttribute("aria-checked", "true");

  await sw.click();
  await expect(sw).toHaveAttribute("aria-checked", "false");
  await page.reload();
  await expect(page.getByTestId("rsi-setting").getByRole("switch")).toHaveAttribute("aria-checked", "false");

  // Re-enable for clean daemon state.
  await page.getByTestId("rsi-setting").getByRole("switch").click();
  await expect(page.getByTestId("rsi-setting").getByRole("switch")).toHaveAttribute("aria-checked", "true");
});
