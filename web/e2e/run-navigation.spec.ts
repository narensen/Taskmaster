import { test, expect, finishedRun } from "./fixtures";

test("run tools stay closed until requested and phone navigation fits without scrolling", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "run-tools", "A shop");
  await openFixture("/runs/run-tools");
  const views = page.getByRole("navigation", { name: "Run views" });
  await expect(views).toBeVisible();
  await expect(page.getByTestId("right-panel")).toHaveCount(0);
  await page.getByRole("button", { name: "Show side panel" }).click();
  await expect(page.getByTestId("right-panel")).toBeVisible();
  await openFixture("/runs/run-tools");
  await expect(views).toBeVisible();
  await expect(page.getByTestId("right-panel")).toHaveCount(0);
  await page.setViewportSize({ width: 320, height: 680 });
  for (const name of ["Plan", "Activity", "Agents", "Review", "Usage"]) {
    const button = views.getByRole("button", { name });
    await expect(button).toBeInViewport({ ratio: 0.99 });
    await button.click();
    await expect(button).toHaveAttribute("aria-current", "page");
    expect(await page.evaluate(() => [...document.querySelectorAll(".flow-top, .flow-top-actions, .run-navigation, .run-navigation nav")]
      .filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.className))).toEqual([]);
  }
  const toggle = page.getByRole("button", { name: "Show side panel" });
  await toggle.click();
  const dialog = page.getByRole("dialog", { name: "Run tools" });
  await expect(dialog.getByRole("button", { name: "Close panel" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(toggle).toBeFocused();
});
