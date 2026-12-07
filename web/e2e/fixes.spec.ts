import { test, expect } from "./fixtures";

test("Bot chat defaults to Computer Off (no desktop mode chrome until opted in) and sidebar bots animate smoothly without blanking", async ({
  open,
  page,
}) => {
  await open("/");

  // Embedded sidebar bots load cleanly with flat icons (no per-row WebGL canvas thrash).
  const rail = page.getByTestId("bot-roster-rail");
  await expect(rail).toBeVisible();
  await expect(page.getByTestId("bot-roster-taskmaster-pa")).toBeVisible();
  await expect(rail.locator("canvas")).toHaveCount(0);

  // Sidebar group chevron uses a single rotating icon rather than swapping DOM nodes.
  const firstToggle = page.locator(".nav-section-toggle").first();
  await expect(firstToggle.locator(".nav-chev")).toHaveCount(1);
  await firstToggle.click();
  await expect(firstToggle.locator(".nav-chev.closed")).toHaveCount(1);
  await firstToggle.click();
  await expect(firstToggle.locator(".nav-chev.closed")).toHaveCount(0);

  // Navigate to a bot: focused sidebar rail keeps bots rendered without blanking and applies upward reveal class.
  await page.getByTestId("bot-roster-taskmaster-pa").click();
  await expect(page).toHaveURL(/\/bots\?bot=taskmaster-pa/);
  const focusedRail = page.getByTestId("bot-roster-rail");
  await expect(focusedRail).toHaveClass(/is-focused/);
  await expect(page.getByTestId("bot-roster-taskmaster-pa")).toBeVisible();
  await expect(focusedRail.locator("canvas")).toHaveCount(0);

  // Bot chat defaults to Computer Off — desktop-only controls stay hidden until explicitly opted in.
  const toggleWrap = page.getByTestId("bot-computer-toggle");
  const toggleSwitch = toggleWrap.getByRole("switch");
  await expect(toggleWrap).toBeVisible();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "false");
  await expect(toggleWrap).toContainText("Computer Off");
  await expect(page.getByRole("button", { name: "My Screen" })).toHaveCount(0);

  // Explicitly opting into Computer Access reveals desktop mode controls for the bot.
  await toggleSwitch.click();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "true");
  await expect(toggleWrap).toContainText("Computer On");
  await expect(page.getByRole("button", { name: "My Screen" })).toBeVisible();

  // Turn it back off to keep test state clean for sibling tests.
  await toggleSwitch.click();
  await expect(toggleSwitch).toHaveAttribute("aria-checked", "false");
});
