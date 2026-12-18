import { test, expect } from "./fixtures";

test("quick navigation distinguishes Devices from Connectors", async ({ page, openFixture }) => {
  await page.setViewportSize({ width: 375, height: 800 });
  await openFixture("/connectors");
  const bar = page.getByRole("navigation", { name: "Quick navigation" });
  const devices = bar.getByRole("link", { name: "Devices" });
  await expect(devices).toBeVisible();
  await expect(devices).not.toHaveClass(/\bon\b/);
  await devices.click();
  await expect(devices).toHaveAttribute("aria-current", "page");
  await bar.getByRole("link", { name: "Routines" }).click();
  await expect(bar.locator("[aria-current=page]")).toHaveText("Routines");
});

test("composer disclosures preserve the draft and return focus on Escape", async ({ page, openFixture }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  await openFixture("/runs/new");
  const issue = page.getByTestId("gallery-issue-btn");
  await page.getByTestId("templates-toggle").click();
  await issue.click();
  await expect(page.getByTestId("templates-toggle")).toHaveAttribute("aria-expanded", "false");
  const url = page.getByRole("textbox", { name: "Issue URL" });
  await url.fill("https://example.org/issues/1");
  await url.press("Escape");
  await expect(issue).toBeFocused();
  await issue.click();
  await expect(url).toHaveValue("https://example.org/issues/1");
});

test("reopening a budget menu focuses the saved choice", async ({ page, openFixture }) => {
  await openFixture("/runs/new");
  await page.getByTestId("gallery-options-btn").click();
  const budget = page.getByTestId("budget-cap-picker");
  await budget.click();
  await page.getByRole("option").last().click();
  await budget.click();
  await expect(page.getByRole("option", { selected: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(budget).toBeFocused();
});
