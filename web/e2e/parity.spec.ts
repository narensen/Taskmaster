import { test, expect, finishedRun } from "./fixtures";

test("Parity suite: Settings diagnostics, cred-proxy, pricing, workflows, theme/i18n, and provider profiles", async ({
  open,
  page,
}) => {
  test.setTimeout(60_000);

  // 1. Settings -> Operations: SnapShot, Processes/Storage, CLI Import, Cred Proxy, Model Pricing.
  await open("/settings?tab=operations");
  await expect(page.getByTestId("os-snapshot-btn")).toBeVisible();
  await expect(page.getByTestId("external-cli-import")).toBeVisible();
  await expect(page.getByTestId("host-discovery")).toBeVisible();

  const credPanel = page.getByTestId("cred-proxy-panel");
  await expect(credPanel).toBeVisible();
  await credPanel.getByPlaceholder("Host glob (e.g. api.stripe.com)").fill("api.github.com");
  await credPanel.getByPlaceholder("Vault key name").fill("GH_TEST_TOKEN");
  await credPanel.getByRole("button", { name: "Add rule" }).click();
  await expect(credPanel).toContainText("api.github.com");

  const pricingPanel = page.getByTestId("model-pricing-panel");
  await expect(pricingPanel).toBeVisible();
  await pricingPanel.getByPlaceholder("Model glob (e.g. ollama/*)").fill("local/*");
  await pricingPanel.getByPlaceholder("Display alias").fill("Local Test Alias");
  await pricingPanel.getByRole("button", { name: "Save rate" }).click();
  await expect(pricingPanel).toContainText("Local Test Alias");

  // 2. Settings -> Appearance: Theme Studio & 11-language RTL toggle.
  await open("/settings?tab=appearance");
  await expect(page.getByTestId("theme-editor-panel")).toBeVisible();
  const localeSelect = page.getByTestId("locale-selector");
  await expect(localeSelect).toBeVisible();
  await localeSelect.selectOption("ar");
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await localeSelect.selectOption("en");
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

  // 3. Settings -> Alerts: Voice engine status.
  await open("/settings?tab=alerts");
  await expect(page.getByTestId("voice-status")).toBeVisible();

  // 4. Routines -> Workflows & Webhooks: create and run a shell workflow.
  await open("/routines?tab=workflows");
  const wfPanel = page.getByTestId("routines-workflows-panel");
  await expect(wfPanel).toBeVisible();
  await wfPanel.getByPlaceholder("Workflow name").fill("E2E Smoke Workflow");
  await wfPanel.getByPlaceholder("Command or notification message…").fill("echo wf-ok");
  await wfPanel.getByRole("button", { name: "Save workflow" }).click();
  await expect(wfPanel).toContainText("E2E Smoke Workflow");
  await wfPanel.getByRole("button", { name: "Trigger" }).first().click();
  await expect(wfPanel).toContainText("Recent Executions");

  // 5. Devices offers client-specific instructions for the same agent token.
  await open("/connect#agents");
  const formats = page.getByRole("group", { name: "Agent setup format" });
  const vscode = formats.getByRole("button", { name: "VS Code" });
  await vscode.click();
  await expect(vscode).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByTestId("agent-snippet")).toContainText(".vscode/mcp.json");
  await formats.getByRole("button", { name: "Windsurf" }).click();
  await expect(vscode).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByTestId("agent-snippet")).toContainText("windsurf");

  // 6. Providers -> Multi-Instance & Local Provider Profiles.
  await open("/providers");
  const prof = page.getByTestId("native-provider-profiles");
  await expect(prof).toBeVisible();
  await prof.getByRole("button", { name: "Add profile" }).click();
  await prof.getByLabel("Profile ID").fill("e2e-custom-llm");
  await prof.getByLabel("Base URL").fill("https://api.example.invalid/v1");
  await prof.getByLabel("Default model").fill("gpt-4o-mini");
  await prof.getByRole("button", { name: "Save profile" }).click();
  await expect(prof).toContainText("e2e-custom-llm");
});

test("Parity suite: Interactive public shared trajectory comments and Reviews issue trackers", async ({
  open,
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(60_000);
  await open("/reviews");
  await expect(page.getByRole("button", { name: "Issues" })).toBeVisible();

  const fixture = daemon.fixture!;
  const id = `parity-share-${Date.now().toString(36)}`;
  await finishedRun(fixture, id, "Interactive guest share trajectory check.");
  await openFixture(`/runs/${encodeURIComponent(id)}`);
  await expect(page.getByTestId("lens-bar")).toBeVisible();
  await page.keyboard.press("5");
  await expect(page.getByTestId("telemetry-lens")).toBeVisible();
  await page.getByTestId("share-run-btn").click();
  await expect(page.getByTestId("share-link-output")).toContainText("/share/shr_");
  const href = await page.getByTestId("share-link-output").locator("a").getAttribute("href");
  expect(href).toBeTruthy();

  await page.evaluate(() => localStorage.removeItem("taskmaster.token"));
  await page.goto(href!);
  const comments = page.getByTestId("shared-run-comments");
  await expect(comments).toBeVisible();
  await comments.getByLabel("Name (optional)").fill("Guest Reviewer");
  await comments.getByRole("textbox", { name: "Comment" }).fill("Looks clean from E2E");
  await comments.getByRole("button", { name: "Send" }).click();
  await expect(comments).toContainText("Looks clean from E2E");
});

test("Launch server launches/stops workspace dev server and sidebar layout has zero overlap or clipping", async ({
  open,
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(60_000);
  // 1. Top-bar Launch server starts & stops a real project server cleanly
  await open("/bots");
  const srvBtn = page.getByTestId("launch-server-btn");
  await expect(srvBtn).toBeVisible();
  await srvBtn.click();
  const pop = page.getByTestId("server-popover");
  await expect(pop).toBeVisible();
  await page.getByTestId("server-start-btn").click();
  await expect(page.getByTestId("server-live-url")).toBeVisible({ timeout: 15_000 });
  await expect(srvBtn).toContainText("Server :");
  await pop.getByRole("button", { name: /View server logs/i }).click();
  await expect(page.getByTestId("server-logs-pre")).toBeVisible();
  await page.getByTestId("server-stop-btn").click();
  await expect(page.getByTestId("server-start-btn")).toBeVisible();
  await page.keyboard.press("Escape");

  // 2. Sidebar layout geometry: nav not crushed, System toggle & footer visible, unread single-line, hover actions zero overlap
  const fixture = daemon.fixture!;
  const runId = `sidebar-layout-long-name-${Date.now().toString(36)}`;
  await finishedRun(fixture, runId, "Sidebar layout and unread row alignment verification");
  await page.setViewportSize({ width: 1360, height: 860 });
  await openFixture("/runs");

  const row = page.locator(".runrow", { hasText: runId });
  await expect(row).toBeVisible();
  await row.hover();

  const audit = await page.evaluate((targetId) => {
    const side = document.querySelector("aside.side")!;
    const sr = side.getBoundingClientRect();
    const nav = side.querySelector(".nav")!.getBoundingClientRect();
    const sys = side.querySelector(".nav a:last-child")!.getBoundingClientRect();
    const foot = side.querySelector(".side-foot")!.getBoundingClientRect();
    const runEl = [...side.querySelectorAll(".runrow")].find((r) => r.textContent?.includes(targetId))!;
    const title = runEl.querySelector(".run-title")!.getBoundingClientRect();
    const firstAct = runEl.querySelector(".runrow-actions button")!.getBoundingClientRect();
    return {
      sideScrollH: side.scrollHeight,
      sideClientH: side.clientHeight,
      navHeight: nav.height,
      sysBottomInsideNav: sys.bottom <= nav.bottom + 2,
      footBottomInsideViewport: foot.bottom <= window.innerHeight + 1,
      titleSingleLine: title.height <= 26,
      hoverOverlapPx: title.right - firstAct.left,
      sideBottom: sr.bottom,
    };
  }, runId);

  expect(audit.sideScrollH).toBeLessThanOrEqual(audit.sideClientH + 2);
  expect(audit.navHeight).toBeGreaterThanOrEqual(120);
  expect(audit.sysBottomInsideNav).toBe(true);
  expect(audit.footBottomInsideViewport).toBe(true);
  expect(audit.titleSingleLine).toBe(true);
  expect(audit.hoverOverlapPx).toBeLessThanOrEqual(1);

  // 3. Mobile 390x844 drawer fits cleanly inside viewport without horizontal overflow
  await page.setViewportSize({ width: 390, height: 844 });
  await openFixture("/bots");
  await page.getByRole("button", { name: "Menu" }).click();
  await expect(page.locator("aside.side.open")).toBeVisible();
  const mobileAudit = await page.evaluate(() => {
    const side = document.querySelector("aside.side.open")!;
    const sr = side.getBoundingClientRect();
    const foot = side.querySelector(".side-foot")!.getBoundingClientRect();
    return { width: sr.width, footBottom: foot.bottom, innerW: window.innerWidth, innerH: window.innerHeight };
  });
  expect(mobileAudit.width).toBeLessThanOrEqual(320);
  expect(mobileAudit.width).toBeLessThan(mobileAudit.innerW);
  expect(mobileAudit.footBottom).toBeLessThanOrEqual(mobileAudit.innerH + 1);
});

test("Finished run shows a summary and Launch server exposes Ship & release section", async ({
  open,
  openFixture,
  page,
  daemon,
}) => {
  // Check Ship & release on the main daemon workspace before switching localStorage token via openFixture.
  await open("/bots");
  const srvBtn = page.getByTestId("launch-server-btn");
  await expect(srvBtn).toBeVisible();
  await srvBtn.click();
  const pop = page.getByTestId("server-popover");
  await expect(pop).toBeVisible();
  await expect(pop.getByTestId("ship-section")).toBeVisible();
  await page.keyboard.press("Escape");

  const fixture = daemon.fixture!;
  const runId = `ade-tldr-${Date.now().toString(36)}`;
  await finishedRun(fixture, runId, "Verify TLDR summary, proof matrix, and ship readiness");

  await openFixture(`/runs/${runId}`);
  const summary = page.getByTestId("done-summary");
  await expect(summary).toBeVisible();
  await expect(page.getByTestId("done-takeaway")).toContainText("Summary");
});
