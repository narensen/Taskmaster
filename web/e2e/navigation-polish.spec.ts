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

test("a secret handoff hides desktop images and reply controls outside the bot", async ({ page, openFixture }) => {
  const session = {
    id: "paused-session", bot_id: "taskmaster-pa", status: "needs_human",
    handoff: { id: "secret-1", category: "secret", reason: "Sign in", options: ["Continue"] },
    latest_screen: { mime: "image/jpeg", data: "AA==" },
  };
  await page.route("**/api/computer/sessions", route => route.fulfill({ json: { sessions: [session] } }));
  await page.route("**/api/computer/sessions/paused-session", route => route.fulfill({ json: session }));
  await openFixture("/runs/new");
  const popup = page.getByTestId("computer-handoff-popup");
  await expect(popup).toContainText("Enter secrets on your computer");
  await expect(popup.locator("input, img, button[type=submit]")).toHaveCount(0);
  await expect(popup.getByText("Continue")).toHaveCount(0);
  await popup.getByRole("button", { name: "Open Bot" }).click();
  await expect(page).toHaveURL(/bot=taskmaster-pa&session=paused-session/);
});
