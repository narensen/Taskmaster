import { test, expect, sse } from "./fixtures";

function runPayload(id: string, overrides: Record<string, unknown> = {}) {
  return {
    id,
    phase: "done",
    active: false,
    cancelled: false,
    error: null,
    limit: null,
    branch: null,
    merged: null,
    pages: [{ id: "web", route: "/", state: "passed", tier: "worker", repairs: 0 }],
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
      pages: [{ id: "web", route: "/", owned_glob: "app/**", cites: [], brief: "Build web" }],
      estimate: { tokens: 0, usd: 0, priced: false },
    },
    prompt: "Build web",
    roles: { master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" },
    models: {},
    ...overrides,
  };
}

async function routeRun(
  page: import("@playwright/test").Page,
  id: string,
  payload: Record<string, unknown>,
  entries: unknown[],
) {
  page.on("pageerror", (err) => {
    throw err;
  });
  await page.route(`**/api/runs/${id}`, (route) => route.fulfill({ json: payload }));
  await page.route(`**/api/runs/${id}/ledger*`, (route) =>
    route.fulfill({ json: { totals: (payload as { spent: unknown }).spent, entries: [], after: 0, total_entries: 0 } }),
  );
  await page.route(`**/api/runs/${id}/agents*`, (route) =>
    route.fulfill({ json: { entries, next: entries.length, window_start: 0, has_older: false } }),
  );
  await page.route(`**/api/runs/${id}/events*`, (route) => route.fulfill({ json: { events: [], next: 0 } }));
  await page.route(`**/api/runs/${id}/stream*`, (route) =>
    route.fulfill({ status: 200, contentType: "text/event-stream", body: sse([{ event: "idle", data: {} }]) }),
  );
  await page.route(`**/api/runs/${id}/notes*`, (route) => route.fulfill({ json: { notes: [] } }));
  await page.route("**/api/approvals*", (route) => route.fulfill({ json: { approvals: [], mode: "risky", timeout_secs: 60 } }));
  await page.route(`**/api/runs/${id}/preview*`, (route) => route.fulfill({ json: { available: false, state: "none" } }));
}

test("run prose renders safe Markdown, wraps long lines and exposes tool disclosures", async ({ open, page }) => {
  const runId = "run-markdown-long-e2e";
  const at = "2026-10-01T12:00:00Z";
  const agent = { id: "master", role: "planner", call: 1 };
  const secret = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWx";
  const prose = [
    "## Findings",
    "[Untrusted link](javascript:alert) and [Docs](https://example.org/help)",
    "",
    "- **Ready** for `app/main.ts`",
    "- Long line: " + "x".repeat(420),
    "",
    "```ts",
    'const veryLong = "' + "y".repeat(260) + '";',
    "```",
    "",
    "| Name | Value |",
    "| --- | --- |",
    "| payload | " + "z".repeat(220) + " |",
    "",
    `The key ${secret} stays masked.`,
  ].join("\n");
  const entries = [
    { at, agent, kind: "start", brief: "Check the page" },
    { at, agent, kind: "text", text: prose },
    { at, agent, kind: "tool_call", id: "tc-read", name: "read_file", target: "app/main.ts" },
    { at, agent, kind: "output", id: "tc-read", text: "ok" },
    { at, agent, kind: "end", ok: true, seconds: 1 },
  ];
  await routeRun(page, runId, runPayload(runId), entries);
  await open(`/runs/${runId}`);

  const master = page.locator("#agent-master");
  await master.getByTestId("agent-headline").click();
  const proseEl = master.locator(".stream-prose").first();
  await expect(proseEl.getByRole("heading", { name: "Findings" })).toBeVisible();
  await expect(proseEl.getByRole("link", { name: "Untrusted link" })).toHaveCount(0);
  await expect(proseEl.getByRole("link", { name: "Docs" })).toHaveAttribute("href", "https://example.org/help");
  await expect(proseEl.locator("strong")).toHaveText("Ready");
  await expect(proseEl.locator("pre")).toContainText("const veryLong");
  await expect(proseEl.locator("table")).toContainText("payload");
  await expect(proseEl).not.toContainText("```");
  await expect(proseEl).not.toContainText(`sk-ant-api03-${"AbCdEfGhIjKlMnOpQrStUvWx"}`);
  await expect(proseEl).toContainText("••");
  expect(await page.locator(".run-scroll").evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  expect(await proseEl.locator(".run-md").evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);

  const group = master.getByTestId("work-group").first();
  const groupHead = group.locator(".work-group-head");
  await expect(groupHead).toHaveAttribute("aria-expanded", "false");
  await groupHead.click();
  await expect(groupHead).toHaveAttribute("aria-expanded", "true");
  const groupBodyId = await groupHead.getAttribute("aria-controls");
  expect(groupBodyId).toBeTruthy();
  await expect(group.locator(`[id="${groupBodyId}"]`)).toBeVisible();

  const stepButton = group.getByRole("button", { name: /Read: app\/main\.ts/ });
  await expect(stepButton).toHaveAttribute("aria-expanded", "false");
  const stepBodyId = await stepButton.getAttribute("aria-controls");
  expect(stepBodyId).toBeTruthy();
  await expect(group.locator(`[id="${stepBodyId}"]`)).toBeHidden();
  await stepButton.click();
  await expect(stepButton).toHaveAttribute("aria-expanded", "true");
  await expect(group.locator(`[id="${stepBodyId}"]`)).toBeVisible();
  await expect(group.locator(`[id="${stepBodyId}"]`)).toContainText("ok");
});

test("failed and limited runs keep their recovery actions reachable", async ({ open, page }) => {
  const failedId = "run-failed-recovery-e2e";
  const failed = runPayload(failedId, { phase: "failed", error: "worker crashed" });
  await routeRun(page, failedId, failed, []);
  await open(`/runs/${failedId}`);
  const fix = page.getByTestId("failed-continue");
  await expect(fix).toBeVisible();
  await fix.click();
  await expect(page.locator(".composer-input").last()).toBeFocused();

  const limitedId = "run-limit-recovery-e2e";
  let resumed = 0;
  await routeRun(
    page,
    limitedId,
    runPayload(limitedId, {
      phase: "failed",
      error: "Grok hit its usage limit. Resets 6:30 PM.",
      limit: { provider: "grok", role: "master", kind: "quota", reset: "6:30 PM", raw: "quota exceeded" },
    }),
    [],
  );
  await page.route(`**/api/runs/${limitedId}/resume`, (route) => {
    resumed++;
    return route.fulfill({ status: 202, json: { id: limitedId } });
  });
  await open(`/runs/${limitedId}`);
  const notice = page.getByTestId("limit");
  await expect(notice).toContainText("Grok hit its usage limit");
  const reply = notice.getByRole("button", { name: "Show the reply" });
  await expect(reply).toHaveAttribute("aria-expanded", "false");
  const replyId = await reply.getAttribute("aria-controls");
  expect(replyId).toBeTruthy();
  await reply.click();
  await expect(notice.locator(`[id="${replyId}"]`)).toContainText("quota exceeded");
  await notice.getByRole("button", { name: "Retry" }).click();
  await expect.poll(() => resumed).toBe(1);
});
