import { expect } from "@playwright/test";
import { test } from "./fixtures";

test("a pairing link signs a second browser in, and revoking it signs it out", async ({ open, page, browser, daemon }) => {
  await open("/connect");
  await expect(page.getByTestId("connect-reach")).toContainText("This computer");
  await page.getByTestId("pair-label").fill("Test phone");
  await page.getByTestId("pair-make").click();
  await expect(page.getByTestId("qr-code")).toBeVisible();
  const link = (await page.getByTestId("pair-link").textContent())!.trim();
  expect(link).toMatch(/\/pair#code=[A-Z2-9]{16}$/);

  // Another browser with no token opens the link: it is signed in with nothing to type.
  const other = await browser.newContext();
  const phone = await other.newPage();
  await phone.goto(link);
  await expect(phone.getByTestId("bots-page")).toBeVisible();
  expect(new URL(phone.url()).pathname).toBe("/");
  expect(phone.url()).not.toContain("code=");
  expect(await phone.evaluate(() => localStorage.getItem("taskmaster.token"))).toMatch(/^[0-9a-f]{64}$/);

  // The count updates while collapsed. The shortcut also opens the list.
  const devices = page.locator("#devices > details");
  await expect(devices).not.toHaveAttribute("open", "");
  const summary = devices.locator("summary");
  await expect(summary).toContainText("2 devices", { timeout: 10_000 });
  await summary.click();
  await expect(devices).toHaveAttribute("open", "");
  await summary.click();
  await expect(devices).not.toHaveAttribute("open", "");
  await page.getByRole("link", { name: "Signed in", exact: true }).click();
  await expect(devices).toHaveAttribute("open", "");
  // The first browser sees it by its name, and revokes it.
  const row = page.getByTestId("device-row").filter({ hasText: "Test phone" });
  await expect(row).toBeVisible({ timeout: 10_000 });
  await expect(row).toHaveAttribute("data-kind", "phone");
  await row.getByTestId("device-revoke").click();
  await row.getByTestId("device-revoke").click();
  await expect(row).toHaveCount(0);
  await expect(summary).toContainText("1 device");
  await phone.goto(daemon.url + "/settings");
  await expect(phone.getByTestId("pair-submit")).toBeVisible();
  await other.close();
});

test("an outside agent gets a token and a setup that works", async ({ open, page }) => {
  await open("/connect#agents");
  await page.getByTestId("agent-label").fill("Claude Code (test)");
  await page.getByTestId("agent-make").click();
  const snippet = page.getByTestId("agent-snippet");
  await expect(snippet).toContainText("claude mcp add --transport http taskmaster");
  await expect(snippet).toContainText("/mcp");
  await page.getByTestId("agent-test").click();
  await expect(page.getByTestId("agent-test-result")).toContainText(/It works: \d+ tools/);
  await expect(page.getByTestId("device-row").filter({ hasText: "Claude Code (test)" })).toHaveAttribute("data-kind", "agent");
  // The skill install line points at this daemon's /skill.md, which answers without a token.
  const skill = page.getByTestId("agent-skill");
  await expect(skill).toContainText("~/.claude/skills/taskmaster/SKILL.md");
  const href = await skill.getByRole("link", { name: "same file" }).getAttribute("href");
  const served = await fetch(href!);
  expect(served.status).toBe(200);
  expect(await served.text()).toContain("name: taskmaster");
});

test("a prompt link fills New Run without sending, and drops hidden characters", async ({ open, page }) => {
  await open(`/runs/new?prompt=${encodeURIComponent("Build a clock\u200b page")}&mode=agent`);
  await expect(page.locator(".composer-input")).toHaveText("Build a clock page");
  await expect(page.getByTestId("mode-picker")).toHaveAttribute("data-mode", "agent");
  await expect(page.getByText("Hidden characters removed")).toBeVisible();
  expect(new URL(page.url()).search).toBe("");
  // Restore the default mode for the other tests in this browser.
  await page.getByTestId("mode-picker").click();
  await page.getByTestId("mode-auto").click();
});

test("losing the daemon shows a line that clears when it answers again", async ({ open, page }) => {
  await open("/connect");
  await expect(page.getByTestId("connect-reach")).toBeVisible();
  await page.route("**/api/**", (route) => route.abort());
  await page.evaluate(() => fetch("/api/health").catch(() => undefined));
  await page.getByRole("link", { name: "Settings" }).first().click();
  await expect(page.getByTestId("connection-banner")).toBeVisible();
  await page.unroute("**/api/**");
  await page.getByTestId("connection-banner").getByRole("button", { name: "Retry now" }).click();
  await expect(page.getByTestId("connection-banner")).toHaveCount(0);
});

test("connect page shows LAN connect and Tailscale connect buttons instead of CLI commands", async ({ open, page }) => {
  await open("/connect");
  const reach = page.getByTestId("connect-reach");
  await expect(reach).toBeVisible();
  await expect(reach).not.toContainText("tm-daemon serve");
  await expect(page.getByTestId("connect-lan")).toBeVisible();
  await expect(page.getByTestId("connect-tailscale")).toBeVisible();

  await page.getByTestId("connect-lan").click();
  // Either opens the local network route (and shows Disconnect) or reports why LAN is unavailable here.
  await expect(page.getByTestId("connect-local").or(reach.locator(".problem"))).toBeVisible();
  if (await page.getByTestId("connect-local").isVisible()) {
    await expect(reach).toContainText("Local network");
    await page.getByTestId("connect-local").click();
    await expect(page.getByTestId("connect-lan")).toBeVisible();
    await expect(reach).not.toContainText("Local network");
  }
});

test("Devices retries network access without losing pairing input and fits small phones", async ({ page, open }) => {
  let fail = true;
  await page.route("**/api/connect", route => fail
    ? route.fulfill({ status: 503, json: { error: "private network detail" } })
    : route.continue());
  await open("/connect");
  const problem = page.getByRole("alert").filter({ hasText: "Couldn’t load network access." });
  await expect(problem).toBeVisible();
  await expect(page.locator(".connect-page")).not.toContainText("private network detail");
  const label = page.getByTestId("pair-label");
  await label.fill("Reading room");
  fail = false;
  await problem.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByTestId("connect-reach")).toBeVisible();
  await expect(label).toHaveValue("Reading room");
  await expect(page.getByTestId("direct-auth-card")).toBeVisible();
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await expect(page.getByTestId("pair-make")).toBeInViewport();
    const main = page.locator(".connect-page");
    expect(await main.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.CONNECTOR_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({path: process.env.CONNECTOR_SHOTS + (width === 390 ? "/m-devices.png" : "/d-devices.png"), animations: "disabled"});
    }
  }
});

test("device shortcuts reveal advanced settings without discarding pairing input", async ({ page, open }) => {
  await open("/connect");
  const label = page.getByTestId("pair-label");
  await label.fill("Reading room");
  const relay = page.locator("#cloud-supabase > details");
  await expect(relay).not.toHaveAttribute("open", "");
  await page.getByRole("link", { name: "Cloud relay", exact: true }).click();
  await expect(relay).toHaveAttribute("open", "");
  await expect(page.locator("#cloud-supabase")).toBeInViewport();
  await page.getByRole("link", { name: "Pair", exact: true }).click();
  await expect(label).toHaveValue("Reading room");
  await expect(label).toBeInViewport();
});

test("relay guides SQL setup, blocks stale pairing and removes a saved key explicitly", async ({ page, open }) => {
  const relay = { enabled: true, configured: true, url: "https://demo.supabase.co", machine_name: "Laptop",
    publishable_key: "sb_publishable_example", has_secret_key: true, online: true, schema_ready: false,
    last_error: "Migration required", missing_tables: ["tm_runs"], paired_phones: [], bucket_ready: true };
  await page.route("**/api/connect/supabase", r => r.fulfill({ json: relay }));
  await page.route("**/api/connect/supabase/sync", r => {
    Object.assign(relay, { schema_ready: true, missing_tables: [], last_error: null });
    return r.fulfill({ json: relay });
  });
  await page.route("**/api/connect/supabase/pair", r => r.fulfill({ json: {
    supabase_url: relay.url, pair_fragment: "#pair=test", expires_at: new Date(Date.now() + 60000).toISOString(),
  } }));
  const cleared: boolean[] = [];
  await page.route("**/api/connect/supabase/disconnect", r => {
    const clear = r.request().postDataJSON().clear_secret;
    cleared.push(clear);
    Object.assign(relay, { enabled: false, has_secret_key: !clear, online: false });
    return r.fulfill({ json: relay });
  });
  await page.setViewportSize({ width: 360, height: 800 });
  await open("/connect#cloud-supabase");
  const state = page.getByTestId("supabase-state");
  await expect(state).toHaveAttribute("data-state", "sql");
  await expect(page.getByTestId("supabase-pair-btn")).toHaveCount(0);
  await page.getByRole("button", { name: "Sync now", exact: true }).click();
  await expect(state).toHaveAttribute("data-state", "connected");
  await page.getByTestId("supabase-pair-btn").click();
  await expect(page.getByText("Hide pairing link")).toBeVisible();
  expect(await page.locator(".connect-page").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.getByRole("button", { name: "Pause relay" }).click();
  await expect(state).toHaveAttribute("data-state", "paused");
  await expect(page.getByText("Hide pairing link")).toHaveCount(0);
  await expect(page.getByTestId("supabase-pair-btn")).toHaveCount(0);
  await page.getByTestId("supabase-url").fill("https://other.supabase.co");
  await expect(page.getByTestId("supabase-save")).toBeDisabled();
  await page.getByText("Remove saved key…").click();
  expect(cleared).toEqual([false]);
  await page.getByRole("button", { name: "Remove key", exact: true }).click();
  await expect(state).toHaveAttribute("data-state", "sync-off");
  expect(cleared).toEqual([false, true]);
});

test("T3 Code distinguishes a listening endpoint from successful discovery", async ({ page, open }) => {
  let tools: string[] = [];
  await page.route("**/api/t3-code/status", r => r.fulfill({ json: { t3_code: {
    endpoint: "http://127.0.0.1:3773/mcp", mcp_reachable: true, discovered_tools: tools, configured: true,
  } } }));
  await page.route("**/api/t3-code/sync", r => {
    tools = ["t3_thread_launch", "t3_thread_read"];
    return r.fulfill({ json: {} });
  });
  await open("/connect#t3-code");
  const panel = page.locator("#t3-code");
  await expect(panel).toContainText("Needs sync");
  await panel.getByRole("button", { name: "Sync", exact: true }).click();
  await expect(panel).toContainText("2 tools");
});

test("T3 Code sign-in opens the local authorization page without a pasted credential", async ({ page, open }) => {
  const endpoint = "http://127.0.0.1:3773/mcp";
  const authorize = "http://127.0.0.1:3773/oauth/mcp/authorize?client_id=test";
  await page.addInitScript(() => { window.open = () => null; });
  await page.route("**/api/t3-code/status", route => route.fulfill({ json: { t3_code: {
    endpoint, mcp_reachable: true, configured: true, discovered_tools: ["t3_thread_read"],
  } } }));
  await page.route("**/api/t3-code/sync", route => route.fulfill({ status: 502, json: { error: "Reconnect to T3 Code." } }));
  await page.route("**/api/t3-code/connect", route => {
    expect(route.request().postDataJSON()).toEqual({ local_sign_in: true });
    return route.fulfill({ json: { authorize_url: authorize } });
  });
  await open("/connect#t3-code");
  const panel = page.locator("#t3-code");
  await panel.getByRole("button", { name: "Sync", exact: true }).click();
  await expect(panel.getByRole("alert")).toBeVisible();
  await panel.getByRole("button", { name: "Connect local T3 Code" }).click();
  await expect(panel.getByRole("link", { name: /Authorize in T3 Code/ })).toHaveAttribute("href", authorize);
  await expect(panel.getByLabel("T3 Code MCP bearer token")).toHaveValue("");
});

test("T3 approval updates Devices automatically and handles cancelled sign-in", async ({ page, open }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await page.addInitScript(() => { window.open = () => null; });
  let attempts = 0;
  let connected = false;
  await page.route("**/api/t3-code/status", route => route.fulfill({ json: { t3_code: {
    endpoint: "http://127.0.0.1:3773/mcp", mcp_reachable: true, configured: connected,
    discovered_tools: connected ? ["t3_thread_read"] : [],
  } } }));
  await page.route("**/api/t3-code/connect", route => {
    const body = route.request().postDataJSON();
    if (body.local_sign_in) {
      attempts++;
      return route.fulfill({ json: {
        authorize_url: "http://127.0.0.1:3773/oauth/mcp/authorize?client_id=test", login_id: String(attempts),
      } });
    }
    expect(body.login_id).toBe(String(attempts));
    connected = attempts === 2;
    return route.fulfill({ json: { state: connected ? "connected" : "cancelled" } });
  });
  await open("/connect#t3-code");
  const panel = page.locator("#t3-code");
  const connect = panel.getByRole("button", { name: "Connect local T3 Code" });
  await expect(panel.getByLabel("T3 Code MCP bearer token")).toBeHidden();
  await connect.click();
  await expect(panel.getByRole("alert")).toContainText("cancelled");
  await connect.click();
  await expect(panel.getByRole("status")).toHaveText("Connected · 1 tool");
  await expect(panel.getByRole("link", { name: "Open Bots" })).toBeVisible();
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBeTruthy();
});
