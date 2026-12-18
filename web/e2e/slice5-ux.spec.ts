import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { test, expect, CHOSEN } from "./fixtures";

async function getFreePort(): Promise<number> {
  return await new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close(() => resolve(port));
    });
  });
}

async function waitRunDone(
  fixture: { url: string; token: string },
  runId: string,
  timeoutMs = 30_000,
) {
  const headers = { authorization: `Bearer ${fixture.token}` };
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const run = (await (await fetch(`${fixture.url}/api/runs/${runId}`, { headers })).json()) as {
      phase: string;
      active: boolean;
    };
    if (!run.active && (run.phase === "done" || run.phase === "failed")) return run;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`run ${runId} did not finish within ${timeoutMs}ms`);
}

test("Slice 5 UX: flat sidebar, desktop<->320px draft/evidence preservation, true preview URL readiness, and independent desktop bottom terminal drawer", async ({
  openFixture,
  page,
  daemon,
}) => {
  test.setTimeout(120_000);
  const fixture = daemon.fixture!;
  const headers = { "content-type": "application/json", authorization: `Bearer ${fixture.token}` };
  const before = ((await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string })
    .project;
  const projName = `s5ux${Date.now().toString().slice(-6)}`;
  const made = await fetch(`${fixture.url}/api/projects`, {
    method: "POST",
    headers,
    body: JSON.stringify({ name: projName, switch: true }),
  });
  expect(made.ok).toBe(true);
  const currentProject = (
    (await (await fetch(`${fixture.url}/api/settings`, { headers })).json()) as { project: string }
  ).project;

  try {
    const readyPort = await getFreePort();
    const deadPort = await getFreePort();
    const readyUrl = `http://127.0.0.1:${readyPort}/app/ready`;
    const deadUrl = `http://127.0.0.1:${deadPort}/never-listens`;

    // Delayed real HTTP server (sleeps 900ms before binding so UI observes waiting -> ready!)
    const srvScript = path.join(currentProject, "s5_delayed_srv.py");
    fs.writeFileSync(
      srvScript,
      [
        "import time, http.server, socketserver",
        "time.sleep(0.9)",
        "class H(http.server.BaseHTTPRequestHandler):",
        "    def do_GET(self):",
        "        self.send_response(200)",
        "        self.send_header('Content-Type', 'text/html')",
        "        self.end_headers()",
        "        self.wfile.write(b'<h1>EXACT_PREVIEW_READY</h1>')",
        "    def log_message(self, *a):",
        "        pass",
        "socketserver.TCPServer.allow_reuse_address = True",
        `socketserver.TCPServer(('127.0.0.1', ${readyPort}), H).serve_forever()`,
      ].join("\n"),
    );

    const savedExtras = await fetch(`${fixture.url}/api/project-config/extras`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        actions: [
          {
            id: "delayed-srv",
            name: "Delayed Server",
            command: `python3 ${srvScript}`,
            async_run: true,
            stop_on_settle: true,
            preview_url: readyUrl,
            auto_open_preview: false,
          },
          {
            id: "dead-srv",
            name: "Dead Server",
            command: `echo 'fake ready ${deadUrl}' && sleep 15`,
            async_run: true,
            stop_on_settle: true,
            preview_url: deadUrl,
            auto_open_preview: true,
          },
        ],
        tracked_folders: [],
        branch_naming: { mode: "repo_conventions", start_from_origin: false },
      }),
    });
    expect(savedExtras.ok).toBe(true);

    // Start a Direct Agent run so we can inspect sidebar + run workspace.
    const runId = `s5-run-${Date.now().toString().slice(-5)}`;
    const started = await fetch(`${fixture.url}/api/runs`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        id: runId,
        prompt: "Build page `agent` for Slice 5 UX verification.",
        mode: "agent",
        yes: true,
        hold: true,
        roles: CHOSEN,
      }),
    });
    expect(started.status).toBe(202);
    await waitRunDone(fixture, runId);

    // 1. Flat sidebar verification on desktop.
    await page.setViewportSize({ width: 1280, height: 800 });
    await openFixture(`/runs/${runId}`);
    const navHome = page.locator("aside.side .nav.destinations a").first();
    await expect(navHome).toBeVisible();
    const activeRunRow = page.locator("aside.side .runlist .runrow.on").first();
    await expect(activeRunRow).toBeVisible();

    const sidebarStyles = await page.evaluate(() => {
      const navLink = document.querySelector("aside.side .nav.destinations a") as HTMLElement | null;
      const runRow = document.querySelector("aside.side .runlist .runrow.on") as HTMLElement | null;
      return {
        navBg: navLink ? getComputedStyle(navLink).backgroundColor : "",
        navRadius: navLink ? getComputedStyle(navLink).borderRadius : "",
        runBg: runRow ? getComputedStyle(runRow).backgroundColor : "",
        runRadius: runRow ? getComputedStyle(runRow).borderRadius : "",
        runShadow: runRow ? getComputedStyle(runRow).boxShadow : "",
      };
    });
    expect(sidebarStyles.navBg).toBe("rgba(0, 0, 0, 0)");
    expect(sidebarStyles.navRadius).toBe("0px");
    expect(sidebarStyles.runBg).toBe("rgba(0, 0, 0, 0)");
    expect(sidebarStyles.runRadius).toBe("0px");
    expect(sidebarStyles.runShadow).toContain("inset");

    // 2. Independent desktop bottom Terminal drawer while keeping Changes open on the right!
    const rightPanel = page.getByTestId("right-panel");
    await expect(rightPanel).toBeVisible();
    await rightPanel.getByTestId("panel-tab-changes").click();
    await expect(rightPanel.locator("[role='tab'][aria-selected='true']")).toContainText("Changes");

    await page.getByTestId("toggle-bottom-terminal").click();
    const bottomDrawer = page.getByTestId("bottom-terminal-drawer");
    await expect(bottomDrawer).toBeVisible();
    // Changes stays open on the right simultaneously!
    await expect(rightPanel.locator("[role='tab'][aria-selected='true']")).toContainText("Changes");

    // 3. True preview URL readiness & exact-URL opening (delayed server + never-listening server).
    // Track whether the unrelated daemon preview endpoint `/preview/start` is ever called.
    let unrelatedPreviewStarted = false;
    page.on("request", (req) => {
      if (req.url().includes(`/api/runs/${runId}/preview/start`) && req.method() === "POST") {
        unrelatedPreviewStarted = true;
      }
    });

    // Completed run's worktree was cleaned up: confirm explicit project-root fallback before running actions!
    const fallbackBtn = bottomDrawer.getByTestId("actions-fallback-root");
    const delayed = bottomDrawer.getByTestId("run-action-btn-delayed-srv");
    await expect(fallbackBtn.or(delayed.and(page.locator(":enabled"))).first()).toBeVisible();
    if (await fallbackBtn.isVisible()) {
      await fallbackBtn.click();
    }

    // Launch Delayed Server from bottom drawer (approve first!).
    await delayed.click();
    await expect(bottomDrawer.getByTestId("action-approval-card")).toBeVisible();
    await bottomDrawer.getByTestId("approval-confirm").click();

    // Immediately after launch (before 900ms bind): MUST show waiting text, NOT a ready URL button!
    await expect(bottomDrawer.locator("[data-testid^='action-proc-waiting-']").first()).toContainText(readyUrl);
    await expect(bottomDrawer.locator("[data-testid^='action-proc-url-']")).toHaveCount(0);

    // Once server binds: exact URL (with port and /app/ready path!) becomes ready!
    const readyUrlBtn = bottomDrawer.locator("[data-testid^='action-proc-url-']").first();
    await expect(readyUrlBtn).toBeVisible({ timeout: 8_000 });
    await expect(readyUrlBtn).toContainText(readyUrl);

    // Clicking the ready URL opens the EXACT URL in preview iframe WITHOUT starting daemon preview server!
    await readyUrlBtn.click();
    const previewIframe = page.getByTestId("live-preview-iframe");
    await expect(previewIframe).toBeVisible();
    await expect(previewIframe).toHaveAttribute("src", readyUrl);
    expect(unrelatedPreviewStarted).toBe(false);

    // Launch Dead Server (configured preview_url + auto_open_preview: true, never listens!):
    await bottomDrawer.getByTestId("run-action-btn-dead-srv").click();
    await expect(bottomDrawer.getByTestId("action-approval-card")).toBeVisible();
    await bottomDrawer.getByTestId("approval-confirm").click();
    await page.waitForTimeout(900);
    // Dead Server MUST NEVER show a ready URL button or hijack the preview iframe!
    await expect(bottomDrawer.locator("[data-testid^='action-proc-url-']", { hasText: deadUrl })).toHaveCount(0);
    await expect(previewIframe).toHaveAttribute("src", readyUrl);

    // Stop both preview processes cleanly & close bottom drawer.
    const stopBtns = bottomDrawer.locator("[data-testid^='action-proc-stop-']");
    const stopCount = await stopBtns.count();
    for (let i = 0; i < stopCount; i++) {
      await stopBtns.first().click();
      await page.waitForTimeout(150);
    }
    await page.getByTestId("close-bottom-terminal").click();
    await expect(bottomDrawer).toBeHidden();

    // 4. Draft + evidence preservation across reload AND desktop <-> 320px resize!
    // Attach an evidence item and type a draft on desktop, open Files tool, reload, resize to 320px, edit, resize back!
    await page.evaluate((rid) => {
      localStorage.setItem(
        `tm:run-draft:v1:${rid}`,
        JSON.stringify({
          text: "Keep this exact draft across reload and resize",
          feedback: [
            {
              kind: "diff",
              path: "app/agent/page.tsx",
              side: "new",
              start_line: 1,
              end_line: 3,
              note: "Keep evidence chip across resize",
            },
          ],
          clientId: "s5-resize-cid",
        }),
      );
    }, runId);
    await rightPanel.getByTestId("panel-tab-files").click();
    await page.reload();

    const composer = page.locator(".composer-input").first();
    await expect(composer).toContainText("Keep this exact draft across reload and resize");
    await expect(page.getByTestId("feedback-chip-diff")).toBeVisible();

    // Resize to 320 px phone width -> draft & evidence MUST remain visible and editable!
    await page.setViewportSize({ width: 320, height: 700 });
    await page.waitForTimeout(200);
    await expect(composer).toBeVisible();
    await expect(composer).toContainText("Keep this exact draft across reload and resize");
    await expect(page.getByTestId("feedback-chip-diff")).toBeVisible();
    await composer.click();
    await page.keyboard.press("End");
    await page.keyboard.type(" + mobile edit");
    await expect(composer).toContainText("Keep this exact draft");
    await expect(composer).toContainText("+ mobile edit");
    const editedAt320 = (await composer.textContent())?.trim() ?? "";

    // Verify mobile Terminal drawer opens compactly and restores focus to composer when closed!
    await page.getByTestId("toggle-bottom-terminal").click();
    await expect(page.getByTestId("run-terminal-pane")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("run-terminal-pane")).toBeHidden();
    await expect(composer).toBeFocused();

    // Resize back to desktop 1280px -> BOTH desktop draft, mobile edit, and evidence chip remain intact!
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.waitForTimeout(200);
    await expect(composer).toContainText(editedAt320);
    await expect(page.getByTestId("feedback-chip-diff")).toBeVisible();
  } finally {
    await fetch(`${fixture.url}/api/projects/open`, {
      method: "POST",
      headers,
      body: JSON.stringify({ path: before }),
    });
  }
});
