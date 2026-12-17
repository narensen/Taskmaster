import { test, expect } from "./fixtures";

test("Chrome extension bridge connects over authenticated SSE, dispatches RPC, and surfaces in Connect UI", async ({ open, page, daemon }) => {
  await open("/connect");
  const card = page.getByTestId("connect-chrome-extension");
  await expect(card).toBeVisible();
  await expect(page.getByTestId("chrome-extension-status")).toHaveText("Not connected");

  // Generate a one-time pairing link for the Chrome Extension.
  await page.getByTestId("chrome-extension-pair").click();
  await expect(page.getByTestId("chrome-extension-pair-link")).toContainText("/pair#code=");

  // Simulate the Manifest V3 service worker connecting to /api/extension/stream with Bearer auth.
  const controller = new AbortController();
  const streamRes = await fetch(`${daemon.url}/api/extension/stream?version=0.1.0&browser=Chrome`, {
    headers: {
      authorization: `Bearer ${daemon.token}`,
      origin: "chrome-extension://testextensionid",
      accept: "text/event-stream",
    },
    signal: controller.signal,
  });
  expect(streamRes.ok).toBeTruthy();

  const reader = streamRes.body!.getReader();
  const decoder = new TextDecoder();
  let sessionId = "";
  let buf = "";

  // Read initial `connected` SSE frame.
  while (!sessionId) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += decoder.decode(value, { stream: true });
    const match = buf.match(/data:\s*(\{[^\n]+\})/);
    if (match) {
      const parsed = JSON.parse(match[1]) as { session_id?: string };
      if (parsed.session_id) sessionId = parsed.session_id;
    }
  }
  expect(sessionId).toMatch(/^ext-sess-/);

  // Report open tabs via /api/extension/hello.
  const helloRes = await fetch(`${daemon.url}/api/extension/hello`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${daemon.token}`,
      origin: "chrome-extension://testextensionid",
    },
    body: JSON.stringify({
      session_id: sessionId,
      version: "0.1.0",
      browser: "Chrome",
      paused: false,
      active_tab_id: 11,
      tabs: [
        { id: 11, window_id: 1, title: "Gmail Inbox", url: "https://mail.google.com", active: true, status: "complete", incognito: false },
        { id: 12, window_id: 1, title: "Taskmaster", url: "http://127.0.0.1:4310", active: false, status: "complete", incognito: false },
      ],
    }),
  });
  expect(helloRes.ok).toBeTruthy();

  // Verify the Connect UI reflects the live connected Chrome Extension and tab count.
  await expect(page.getByTestId("chrome-extension-status")).toContainText("Connected · Chrome · 2 tabs", { timeout: 8000 });

  // Dispatch a real RPC command from daemon -> SSE -> reply and verify round-trip result.
  const cmdPromise = fetch(`${daemon.url}/api/extension/command`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${daemon.token}`,
    },
    body: JSON.stringify({ method: "page.dom", params: { max_elements: 20 }, timeout_ms: 4000 }),
  }).then((r) => r.json());

  let cmdId = "";
  while (!cmdId) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += decoder.decode(value, { stream: true });
    const idx = buf.indexOf("event: cmd");
    if (idx >= 0) {
      const after = buf.slice(idx);
      const m = after.match(/data:\s*(\{[^\n]+\})/);
      if (m) {
        const cmd = JSON.parse(m[1]) as { id?: string; method?: string };
        expect(cmd.method).toBe("page.dom");
        cmdId = cmd.id || "";
      }
    }
  }
  expect(cmdId).toMatch(/^ext-/);

  const replyRes = await fetch(`${daemon.url}/api/extension/reply`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${daemon.token}`,
      origin: "chrome-extension://testextensionid",
    },
    body: JSON.stringify({
      session_id: sessionId,
      id: cmdId,
      ok: true,
      result: { url: "https://mail.google.com", elements: [{ idx: 1, label: "Compose" }] },
    }),
  });
  expect(replyRes.ok).toBeTruthy();

  const cmdOut = await cmdPromise as { ok: boolean; result: { elements: Array<{ label: string }> } };
  expect(cmdOut.ok).toBe(true);
  expect(cmdOut.result.elements[0].label).toBe("Compose");

  // Pause control from the Web UI and verify daemon state flips to Paused.
  await page.getByTestId("chrome-extension-pause").click();
  await expect(page.getByTestId("chrome-extension-status")).toContainText("Paused · 2 tabs");

  // Rejects untrusted third-party web origins trying to attach to the extension bridge.
  const evilRes = await fetch(`${daemon.url}/api/extension/hello`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${daemon.token}`,
      origin: "https://evil.example.com",
    },
    body: JSON.stringify({ session_id: sessionId, tabs: [] }),
  });
  expect(evilRes.status).toBe(403);

  controller.abort();
});

test("Home opens native Bots with collapsible ADE Studio on the left sidebar", async ({ open, page }) => {
  await open("/");
  await expect(page.getByTestId("bots-page")).toBeVisible();
  await expect(page.locator("[data-model-3d='chad']").first()).toBeVisible();
  await expect(page.locator(".bot-directory-row [data-model-3d]").first()).toBeVisible();

  const nav = page.locator("aside.side .nav.destinations");
  await expect(nav.getByRole("link", { name: "Bots" })).toBeVisible();
  await expect(nav.getByRole("link", { name: "Devices" })).toBeVisible();
  await expect(page.getByTestId("nav-ade-studio-toggle")).toBeVisible();
  await expect(page.getByTestId("nav-ade-studio-items")).toHaveCount(0);

  // Clicking ADE Studio expands Runs/Reviews/Files/Knowledge and opens Runs.
  await page.getByTestId("nav-ade-studio-toggle").click();
  await expect(page).toHaveURL(/\/runs$/);
  await expect(page.getByTestId("nav-ade-studio-items")).toBeVisible();
  await expect(nav.getByRole("link", { name: "Runs" })).toBeVisible();
  await expect(nav.getByRole("link", { name: "Reviews" })).toBeVisible();

  // Clicking ADE Studio again collapses back to pure Bots on /.
  await page.getByTestId("nav-ade-studio-toggle").click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByTestId("nav-ade-studio-items")).toHaveCount(0);
  await expect(page.getByTestId("bots-page")).toBeVisible();
});

test("restoring the last project keeps Bots home and preserves explicit routes", async ({ page, open }) => {
  const last = "/tmp/previous-taskmaster-project";
  await page.addInitScript((lastProject) => {
    localStorage.setItem("taskmaster.prefs", JSON.stringify({ lastProject, motion: false }));
  }, last);
  await page.route("**/api/projects", route => route.fulfill({ json: {
    projects: [{ path: last, name: "Previous" }], workspace: "/tmp",
  } }));
  await page.route("**/api/projects/open", route => route.fulfill({ json: { project: last } }));
  await page.addInitScript(() => {
    window.addEventListener("taskmaster-project-changed", () => document.body.dataset.restored = "yes");
  });
  for (const path of ["/", "/settings", "/runs"]) {
    await open(path);
    await expect(page.locator("body")).toHaveAttribute("data-restored", "yes");
    expect(new URL(page.url()).pathname).toBe(path);
    if (path === "/") {
      await expect(page.getByTestId("bots-page")).toBeVisible();
      await expect(page.locator(".nav.destinations a[aria-current=page] .taskmaster-mark")).toBeVisible();
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.locator(".mobile-bottom-bar a.on .taskmaster-mark")).toBeVisible();
      await page.setViewportSize({ width: 1360, height: 860 });
    }
  }
});
