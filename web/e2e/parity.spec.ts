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

  // 5. Connect -> Expanded MCP Client Wizard ("Use in Another App").
  await open("/connect");
  await page.getByRole("tab", { name: "VS Code" }).click();
  await expect(page.getByTestId("agent-snippet")).toContainText(".vscode/mcp.json");
  await page.getByRole("tab", { name: "Windsurf" }).click();
  await expect(page.getByTestId("agent-snippet")).toContainText("windsurf");

  // 6. Providers -> Multi-Instance & Local Provider Profiles.
  await open("/providers");
  const prof = page.getByTestId("native-provider-profiles");
  await expect(prof).toBeVisible();
  await prof.getByPlaceholder("profile-id (e.g. ollama-coder)").fill("e2e-custom-llm");
  await prof.getByPlaceholder("Base URL (https://…)").fill("https://api.example.invalid/v1");
  await prof.getByPlaceholder("Default model").fill("gpt-4o-mini");
  await prof.getByRole("button", { name: "Add profile" }).click();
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
  await comments.getByPlaceholder("Your name (optional)").fill("Guest Reviewer");
  await comments.getByPlaceholder("Leave review feedback or a follow-up instruction…").fill("Looks clean from E2E");
  await comments.getByRole("button", { name: "Send" }).click();
  await expect(comments).toContainText("Looks clean from E2E");
});
