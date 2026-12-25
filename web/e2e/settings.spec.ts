import { test, expect } from "./fixtures";

test("the mid-tier checker is off by default and its switch is kept by the daemon", async ({ open, page, daemon }) => {
  await open("/studio/settings");
  const toggle = page.getByTestId("checker-setting").getByRole("switch", { name: "Check finished pages with the mid model" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  const saved = (await (await fetch(`${daemon.url}/api/settings`, { headers: { authorization: `Bearer ${daemon.token}` } })).json()) as { checker: { enabled: boolean } };
  expect(saved.checker.enabled).toBe(true);
  await page.reload();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.focus();
  await page.keyboard.press("Space");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
});

test("Code Mode is on by default and can be switched off", async ({ open, page }) => {
  await open("/studio/settings");
  const toggle = page.getByTestId("code-mode-setting").getByRole("switch", { name: "Use Code Mode for workers" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.reload();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
});

test("the model scorecard shows an empty state before any run", async ({ open, page }) => {
  await open("/studio/settings");
  await page.getByTestId("settings-tab-operations").click();
  const card = page.getByTestId("model-scorecard");
  await expect(card).toBeVisible();
  await expect(card).toContainText(/No runs yet|runs sampled/);
});

test("the worker sandbox's shell and package indexes are on by default and each can be turned off", async ({ open, page, daemon }) => {
  await open("/settings?tab=agents#sandbox");
  await expect(page.getByRole("tab", { name: "Permissions" })).toHaveAttribute("aria-selected", "true");
  const shell = page.getByTestId("sandbox-shell-setting").getByRole("switch", { name: "Let builders run commands in the sandbox" });
  const indexes = page.getByTestId("sandbox-indexes-setting").getByRole("switch", { name: "Let fetch tools reach package indexes" });
  await expect(shell).toHaveAttribute("aria-checked", "true");
  await expect(indexes).toHaveAttribute("aria-checked", "true");
  await shell.click();
  await expect(shell).toHaveAttribute("aria-checked", "false");
  await page.reload();
  await expect(shell).toHaveAttribute("aria-checked", "false");
  await expect(indexes).toHaveAttribute("aria-checked", "true");
  const saved = (await (await fetch(`${daemon.url}/api/settings`, { headers: { authorization: `Bearer ${daemon.token}` } })).json()) as {
    sandbox: { shell: boolean; package_indexes: boolean };
  };
  expect(saved.sandbox).toMatchObject({ shell: false, package_indexes: true });
  await shell.click();
  await expect(shell).toHaveAttribute("aria-checked", "true");
});

test("in the desktop app, Settings shows an available update with its notes and installs it", async ({ open, page }) => {
  // The desktop shell's commands, as the window would have them.
  await page.addInitScript(() => {
    const calls: string[] = [];
    (window as unknown as { __calls: string[] }).__calls = calls;
    (window as unknown as { __TAURI__: unknown }).__TAURI__ = {
      core: {
        invoke: async (command: string) => {
          calls.push(command);
          if (command === "app_version") return "0.4.0";
          if (command === "check_update") return { version: "0.5.0", current: "0.4.0", date: "2026-11-20 10:00:00 +00:00", notes: "Faster plans.\nA token ledger per agent." };
          if (command === "install_update") return new Promise(() => undefined);
          throw new Error(`unknown ${command}`);
        },
      },
    };
  });
  await open("/settings?tab=help");
  const updates = page.getByTestId("updates");
  await expect(updates).toContainText("This is Taskmaster 0.4.0");
  await expect(updates).toContainText("Update available: 0.5.0");
  await expect(updates).toContainText("A token ledger per agent.");
  await updates.getByRole("button", { name: "Install and restart" }).click();
  await expect(updates).toContainText("checking the signature");
  const calls = await page.evaluate(() => (window as unknown as { __calls: string[] }).__calls);
  expect(calls).toContain("install_update");
});

test("Help offers daemon updates in the browser", async ({ open, page }) => {
  await open("/studio/settings");
  await expect(page.getByRole("heading", { name: "Mid-tier checker" })).toBeVisible();
  await page.getByRole("tab", { name: "Help" }).click();
  await expect(page.getByTestId("daemon-updates")).toBeVisible();
  await expect(page.getByTestId("updates")).toHaveCount(0);
});

test("the master answering low-risk questions and the Labs suggestion are off by default and kept by the daemon", async ({ open, page, daemon }) => {
  await open("/studio/settings");
  const read = async () =>
    (await (await fetch(`${daemon.url}/api/settings`, { headers: { authorization: `Bearer ${daemon.token}` } })).json()) as {
      approvals: { master_answers: boolean };
      labs: { suggest_next: boolean };
    };
  const master = page.getByTestId("approvals-master").getByRole("switch");
  const labs = page.getByTestId("labs-suggest").getByRole("switch");
  await expect(labs).toHaveAttribute("aria-checked", "false");
  await labs.click();
  await expect(labs).toHaveAttribute("aria-checked", "true");
  await page.getByRole("tab", { name: "Permissions" }).click();
  await expect(master).toHaveAttribute("aria-checked", "false");
  await master.click();
  await expect(master).toHaveAttribute("aria-checked", "true");
  expect(await read()).toMatchObject({ approvals: { master_answers: true }, labs: { suggest_next: true } });
  // Back to the defaults for the other tests.
  await master.click();
  await expect(master).toHaveAttribute("aria-checked", "false");
  await page.getByRole("tab", { name: "Agents" }).click();
  await labs.click();
  await expect.poll(async () => (await read()).approvals.master_answers).toBe(false);
  await expect.poll(async () => (await read()).labs.suggest_next).toBe(false);
});

test("Computer waits for saved settings and a late voice response cannot overwrite edits", async ({ open, page }) => {
  let releaseVoice!: () => void;
  const voice = new Promise<void>(resolve => { releaseVoice = resolve; });
  await page.route("**/api/voice/status", async route => {
    await voice;
    await route.fulfill({ status: 503, json: { error: "internal detail" } });
  });
  let failed = true;
  await page.route("**/api/computer/settings", async route => {
    if (failed) return route.fulfill({ status: 503, json: { error: "internal detail" } });
    const response = await route.fetch();
    const body = await response.json();
    await route.fulfill({ response, json: { settings: { ...body.settings, default_mode: "virtual" } } });
  });
  await open("/settings?tab=computer");
  const warning = page.getByRole("alert").filter({ hasText: "Couldn’t load Computer settings" });
  await expect(warning).toBeVisible();
  await expect(page.getByTestId("computer-settings-save")).toHaveCount(0);
  failed = false;
  await warning.getByRole("button", { name: "Try again" }).click();
  const mode = page.getByTestId("computer-settings-panel").getByLabel("Preferred desktop mode");
  await expect(mode).toHaveValue("virtual");
  await mode.selectOption("host");
  releaseVoice();
  await expect(page.getByTestId("voice-engine-summary")).toContainText("Speech engine status unavailable");
  await expect(mode).toHaveValue("host");
});

test("Settings navigation clears the form when a phone scrolls to Computer", async ({ page, open }) => {
  for (const width of [320, 390, 768]) {
    await page.setViewportSize({ width, height: 740 });
    await open("/settings?tab=computer");
    const panel = page.getByTestId("computer-settings-panel");
    await expect(panel).toBeVisible();
    await panel.evaluate(el => el.scrollIntoView({ block: "start" }));
    await expect.poll(() => page.locator(".settings-bar-sticky").evaluate(el => el.getBoundingClientRect().bottom)).toBeLessThanOrEqual(52);
    await panel.getByTestId("computer-settings-save").click({ trial: true });
    const select = panel.getByLabel("Preferred desktop mode");
    await select.click({ trial: true });
    expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (width < 500) expect(await select.evaluate(el => el.clientWidth)).toBeGreaterThan(200);
  }
});

test("Settings keeps category changes from direct links and focuses search results", async ({ open, page }) => {
  await open("/settings?tab=computer");
  const agents = page.getByRole("tab", { name: "Agents" });
  await agents.click();
  await expect(agents).toHaveAttribute("aria-selected", "true");
  await agents.press("ArrowDown");
  await expect(page.getByRole("tab", { name: "Permissions" })).toBeFocused();
  await page.reload();
  await expect(page.getByTestId("approval-policy")).toBeVisible();
  const search = page.getByRole("searchbox", { name: "Find a setting" });
  await search.fill("time limit");
  await search.press("Enter");
  await expect(page.locator("#time-limit")).toBeFocused();
  await expect(agents).toHaveAttribute("aria-selected", "true");
});

test("Settings puts controls within reach at desktop and phone widths", async ({ open, page }) => {
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await open("/studio/settings");
    for (const [tab, selector] of [["agents", ".role-line"], ["permissions", "#tool-approvals button"], ["computer", "#computer-use button"]] as const) {
      if (width < 800) await page.getByLabel("Settings category").selectOption(tab);
      else await page.getByTestId("settings-tab-" + tab).click();
      await expect(page.locator(selector).first()).toBeInViewport();
      await expect(page.locator(".settings-modern")).toBeVisible();
      expect(await page.locator(".settings-modern").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
      if (process.env.SETTINGS_SHOTS && width !== 320) {
        await page.evaluate(() => document.fonts.ready);
        await page.screenshot({ path: process.env.SETTINGS_SHOTS + (width === 390 ? "/m-" : "/d-") + tab + ".png", animations: "disabled" });
      }
    }
  }
});

test("a rejected approval change leaves the saved policy selected", async ({ open, page }) => {
  await page.route("**/api/settings", route => route.request().method() === "POST"
    ? route.fulfill({ status: 503, json: { error: "internal detail" } })
    : route.continue());
  await open("/settings#tool-approvals");
  const group = page.getByRole("radiogroup", { name: "Approval mode" });
  const saved = await group.getByRole("radio", { checked: true }).innerText();
  await group.getByRole("radio", { checked: false }).first().click();
  await expect(page.getByRole("alert").filter({ hasText: "Couldn’t save tool approvals" })).toBeVisible();
  await expect(group.getByRole("radio", { checked: true })).toHaveText(saved);
  await expect(page.getByText("internal detail")).toHaveCount(0);
});
