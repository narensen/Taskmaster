import { test, expect, finishedRun } from "./fixtures";

test("Phase 1: coding routes skip BotScene3D, /phone pairs cleanly, font scale works, and Knowledge keeps URL", async ({ open, openFixture, page }) => {
  const loadedScripts: string[] = [];
  const onRes = (res: import("@playwright/test").Response) => {
    if (res.url().includes("/assets/")) loadedScripts.push(res.url());
  };
  page.on("response", onRes);

  await open("/");
  await page.waitForTimeout(300);
  await open("/runs/new");
  await page.waitForTimeout(200);
  expect(loadedScripts.some((u) => /BotScene3D/i.test(u))).toBe(false);
  page.off("response", onRes);

  // TitleBar project switcher button opens command palette on project screens.
  await expect(page.getByTestId("switch-project-btn")).toBeVisible();
  await page.getByTestId("switch-project-btn").click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");

  // /phone route renders mobile pairing screen instead of 404.
  await open("/phone#offer=demo-offer&url=https://demo.supabase.co");
  await expect(page.getByTestId("phone-pair-page")).toBeVisible();
  await expect(page.getByTestId("phone-deeplink")).toHaveAttribute(
    "href",
    "taskmaster://pair#offer=demo-offer&url=https://demo.supabase.co",
  );

  // Settings text-size picker scales root font-size independently of browser zoom.
  await open("/settings");
  await page.getByRole("tab", { name: "Appearance" }).click();
  const picker = page.getByTestId("font-scale-picker");
  await expect(picker).toBeVisible();
  await picker.getByRole("radio", { name: "16px" }).click();
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("16px");
  await page.keyboard.press("Control+0");
  await expect(picker.getByRole("radio", { name: "16px" })).toHaveAttribute("aria-checked", "true");
  await picker.getByRole("radio", { name: "14px" }).click();
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("14px");

  // Opening Skills inside Knowledge Hub does not silently hijack pathname to /skills.
  await open("/knowledge");
  await page.getByRole("tab", { name: /Skills/i }).click();
  await page.waitForTimeout(200);
  expect(new URL(page.url()).pathname).toBe("/knowledge");

  // Settings Personal Assistant & Bots toggle hides Bots & Routines from sidebar and restores them.
  await open("/settings");
  await page.getByRole("tab", { name: "Appearance" }).click();
  const botsToggle = page.getByTestId("toggle-bots-mode");
  await expect(botsToggle).toBeVisible();
  await expect(botsToggle).toHaveAttribute("aria-checked", "true");
  await expect(page.locator("aside.side nav a", { hasText: "Bots" })).toBeVisible();
  await botsToggle.click();
  await expect(botsToggle).toHaveAttribute("aria-checked", "false");
  await expect(page.locator("aside.side nav a", { hasText: "Bots" })).toHaveCount(0);
  await expect(page.locator("aside.side nav a", { hasText: "Routines" })).toHaveCount(0);
  await botsToggle.click();
  await expect(botsToggle).toHaveAttribute("aria-checked", "true");
  await expect(page.locator("aside.side nav a", { hasText: "Bots" })).toBeVisible();

  // Home composer parity: issue import bar, options drawer (budget cap, auto-approve, quick-start).
  await openFixture("/");
  await page.getByTestId("gallery-issue-btn").click();
  await expect(page.getByTestId("gallery-issue-bar")).toBeVisible();
  await page.getByTestId("gallery-issue-btn").click();
  await expect(page.getByTestId("gallery-issue-bar")).toHaveCount(0);

  await page.getByTestId("gallery-options-btn").click();
  await expect(page.getByTestId("gallery-budget-select")).toBeVisible();
  await expect(page.getByTestId("gallery-auto-approve")).toBeAttached();
  const quickBtn = page.getByTestId("quick-start-use-everywhere");
  await expect(quickBtn).toBeVisible();
  if (await quickBtn.isEnabled()) {
    await quickBtn.click();
    await expect(quickBtn).toBeDisabled();
  }
});

test("Phase 1: RunView lens shortcuts 1..5 match visual order and ReviewLens toggles Unified/Split diff", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  const fixture = daemon.fixture!;
  // Other specs may already have merged the scripted shop. A distinct page
  // ensures the diff contains real source even when all tests run together.
  await finishedRun(fixture, "phase1-diff-run", {
    contracts: [],
    pages: [{ id: "catalog", route: "/catalog", owned_glob: "app/catalog/**", cites: [], brief: "Display a catalog." }],
    estimate: { tokens: 0, usd: 0 },
  });

  await openFixture("/runs/phase1-diff-run");
  await expect(page.getByTestId("lens-bar")).toBeVisible();

  // Keyboard 3 -> Swarm, 4 -> Review, 5 -> Telemetry.
  await page.keyboard.press("3");
  await expect(page.getByTestId("swarm-lens")).toBeVisible();
  await page.keyboard.press("5");
  await expect(page.getByTestId("telemetry-lens")).toBeVisible();
  await page.keyboard.press("4");
  await expect(page.getByTestId("review-lens")).toBeVisible();

  await expect(page.getByTestId("review-lens")).toContainText("page.tsx");
  await expect(page.getByTestId("review-lens")).not.toContainText(".flow/");
  await expect(page.getByTestId("review-lens")).not.toContainText(".taskmaster/");
  // Toggle Unified -> Split -> Unified in ReviewLens.
  const toggle = page.getByTestId("diff-style-toggle");
  await expect(toggle).toBeVisible();
  await toggle.getByRole("radio", { name: "Split" }).click();
  await expect(page.locator("[data-diff-style='split']").first()).toBeVisible();
  await toggle.getByRole("radio", { name: "Unified" }).click();
  await expect(page.locator("[data-diff-style='unified']").first()).toBeVisible();
});
