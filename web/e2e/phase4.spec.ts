import { test, expect, finishedRun } from "./fixtures";

test("Phase 4: Direct Remote Login (no Tailscale), Runner Enrollment, Streamable HTTP MCP, Eval & Open Errorography", async ({
  open,
  page,
}) => {
  // 1. Direct Remote Login card on /connect (enable owner password + public HTTPS URL, sign out, sign back in via password!).
  await open("/connect");
  const authCard = page.getByTestId("direct-auth-card");
  await expect(authCard).toBeVisible();
  if ((await page.getByTestId("connect-auth-setup").count()) > 0) {
    await page.getByTestId("connect-auth-username").fill("naren");
    await page.getByTestId("connect-auth-password").fill("phase4-remote-pass");
    await page.getByTestId("connect-auth-public-url").fill("https://tm.example.com");
    await page.getByTestId("connect-auth-save").click();
    await expect(authCard).toContainText("Enabled (naren)");
  }

  // Sign out -> SignIn page defaults to Password login -> sign back in with username & password!
  await page.getByTestId("sign-out-btn").click();
  await expect(page.getByTestId("password-login-form")).toBeVisible();
  await page.getByTestId("login-username").fill("naren");
  await page.getByTestId("login-password").fill("phase4-remote-pass");
  await page.getByTestId("login-submit").click();
  await expect(page.getByTestId("direct-auth-card")).toBeVisible();

  // 2. Settings -> Tools: Streamable HTTP MCP transport selector.
  await open("/connectors?add=custom");
  await expect(page.getByTestId("mcp-transport-select")).toBeVisible();

  // 3. Settings -> Operations: Self-Hosted Orb runner enrollment, Eval Runner, and Open Errorography sync.
  await open("/settings?tab=operations");
  await expect(page.getByTestId("self-hosted-orbs")).toBeVisible();
  await page.getByTestId("enroll-runner-btn").click();
  await expect(page.getByTestId("runner-join-command")).toContainText("taskmaster runner join --hub");
  await expect(page.getByTestId("run-eval-btn")).toBeVisible();
  await page.getByTestId("sync-errorography-btn").click();
  await expect(page.getByTestId("errorography-sync-msg")).toBeVisible();
});

test("Phase 4: TelemetryLens session tree, smart compaction, signed share link viewer, and preview portal", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  const id = `p4-ui-${Date.now().toString(36)}`;
  await finishedRun(fixture, id, "Plan this small product quickly. A tiny shop.");

  await openFixture(`/runs/${encodeURIComponent(id)}`);
  await expect(page.getByTestId("lens-bar")).toBeVisible();
  await page.keyboard.press("5");
  await expect(page.getByTestId("telemetry-lens")).toBeVisible();
  await expect(page.getByTestId("session-tree-panel")).toBeVisible();

  // Smart context compaction.
  await page.getByTestId("compact-run-btn").click();
  await expect(page.getByTestId("compaction-result")).toBeVisible();

  // Preview portal minting.
  await page.getByTestId("portal-run-btn").click();
  await expect(page.getByTestId("portal-link-output")).toContainText("/portal/v1.");

  // Signed trajectory share link -> open publicly without any auth token!
  await page.getByTestId("share-run-btn").click();
  const shareOut = page.getByTestId("share-link-output");
  await expect(shareOut).toContainText("/share/shr_");
  const href = await shareOut.locator("a").getAttribute("href");
  expect(href).toBeTruthy();

  // Clear localStorage token to prove the shared link is truly public read-only!
  await page.evaluate(() => localStorage.removeItem("taskmaster.token"));
  await page.goto(href!);
  await expect(page.getByTestId("shared-run-page")).toBeVisible();
  await expect(page.getByTestId("shared-run-page")).toContainText(id);
});
