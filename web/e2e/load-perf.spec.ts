import { expect, test } from "./fixtures";

test("first screen stays free of legacy and secondary-view chunks", async ({ open, page }) => {
  const assets: string[] = [];
  page.on("response", (res) => {
    const pathname = new URL(res.url()).pathname;
    if (pathname.startsWith("/assets/")) assets.push(pathname);
  });

  await open("/");
  await expect(page.getByTestId("next-shell")).toBeVisible();
  await page.waitForTimeout(250);

  const js = assets.filter((p) => p.endsWith(".js"));
  const css = assets.filter((p) => p.endsWith(".css"));

  expect(js.length).toBeGreaterThan(0);
  expect(css).toHaveLength(1);
  expect(css[0]).toMatch(/\/assets\/entry-.*\.css$/);

  for (const forbidden of [
    /legacyEntry-/,
    /vendor-query-/,
    /vendor-toast-/,
    /overlay-/,
    /SettingsPage-/,
    /NeedsPage-/,
    /PromisesPage-/,
  ]) {
    expect(assets.some((p) => forbidden.test(p)), `unexpected asset matching ${forbidden}: ${assets.join(", ")}`).toBe(false);
  }
});

test("old app at /runs still loads its styles and renders the legacy shell", async ({ open, page }) => {
  const css: string[] = [];
  page.on("response", (res) => {
    const pathname = new URL(res.url()).pathname;
    if (pathname.startsWith("/assets/") && pathname.endsWith(".css")) css.push(pathname);
  });

  await open("/runs");
  const shell = page.locator(".shell");
  await expect(shell).toBeVisible();
  expect(css.some((p) => /legacyEntry-.*\.css$/.test(p))).toBe(true);

  const styled = await shell.evaluate((el) => {
    const cs = getComputedStyle(el);
    return { display: cs.display, height: el.getBoundingClientRect().height };
  });
  expect(styled.display).not.toBe("block");
  expect(styled.height).toBeGreaterThan(200);
});

test("deep links open their target screens and legacy settings redirects work", async ({ open, page }) => {
  await open("/needs");
  await expect(page.getByTestId("needs-page")).toBeVisible();

  await open("/promises");
  await expect(page.getByTestId("promises-page")).toBeVisible();

  await open("/settings/appearance");
  await expect(page.getByTestId("settings-page")).toBeVisible();
  await expect(page.getByTestId("settings-nav-appearance")).toHaveAttribute("aria-current", "page");

  await open("/bot/taskmaster-pa");
  await expect(page.getByTestId("next-shell")).toBeVisible();

  await open("/settings?tab=providers");
  await expect(page).toHaveURL(/\/studio\/settings\?tab=providers/);
  await expect(page.locator(".shell")).toBeVisible();
});

test("lazy screens switch without shifting the rail", async ({ open, page }) => {
  await open("/");
  const rail = page.getByTestId("shell-rail");
  await expect(rail).toBeVisible();
  const baseBox = await rail.boundingBox();
  expect(baseBox).not.toBeNull();

  for (const [navTestId, pageTestId] of [
    ["rail-needs", "needs-page"],
    ["rail-promises", "promises-page"],
    ["rail-settings", "settings-page"],
  ] as const) {
    await page.getByTestId(navTestId).click();
    await expect(page.getByTestId(pageTestId)).toBeVisible();
    const box = await rail.boundingBox();
    expect(box).not.toBeNull();
    expect(Math.abs(box!.x - baseBox!.x)).toBeLessThanOrEqual(1);
    expect(Math.abs(box!.y - baseBox!.y)).toBeLessThanOrEqual(1);
    expect(Math.abs(box!.width - baseBox!.width)).toBeLessThanOrEqual(1);
    expect(Math.abs(box!.height - baseBox!.height)).toBeLessThanOrEqual(1);
  }
});

test("a failed lazy view chunk reaches CrashGuard and recovers on route change", async ({ open, page }) => {
  await open("/");
  await expect(page.getByTestId("next-shell")).toBeVisible();

  await page.route("**/assets/NeedsPage-*.js", (route) => route.abort("failed"));
  await page.getByTestId("rail-needs").click();
  await expect(page.getByTestId("crash-guard")).toBeVisible();
  await expect(page.getByTestId("crash-guard")).toContainText("This screen stopped working");

  await page.unroute("**/assets/NeedsPage-*.js");
  await page.getByTestId("rail-promises").click();
  await expect(page.getByTestId("promises-page")).toBeVisible();
  await expect(page.getByTestId("crash-guard")).toHaveCount(0);
});

test("a failed entry chunk shows the crash-guard recovery screen", async ({ daemon, page }) => {
  await page.route("**/assets/entry-*.js", (route) => route.abort("failed"));
  await page.goto(`${daemon.url}/`);
  await expect(page.getByTestId("crash-guard")).toBeVisible();
  await expect(page.getByTestId("crash-guard")).toContainText("This screen stopped working");
  await expect(page.getByTestId("crash-guard").getByRole("button", { name: "Reload" })).toBeVisible();
});
