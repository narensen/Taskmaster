import { expect, test } from "./fixtures";

test("White Gold persists separately from plain light and dark retains red actions", async ({ page, open }) => {
  await open("/settings?tab=appearance");
  const themes = page.getByRole("radiogroup", { name: "Theme", exact: true });
  await themes.getByRole("radio", { name: "White Gold" }).click();
  await expect(page.locator(".shell")).toHaveClass(/finish-gold/);
  await page.reload();
  await expect(themes.getByRole("radio", { name: "White Gold" })).toBeChecked();
  await expect(page.locator(".shell .main")).toHaveCSS("background-image", /gold-seams/);
  await page.setViewportSize({ width: 375, height: 812 });
  expect(await themes.evaluate(el => el.scrollWidth <= el.clientWidth)).toBeTruthy();
  await themes.getByRole("radio", { name: "Light", exact: true }).click();
  await expect(page.locator(".shell")).not.toHaveClass(/finish-gold/);
  await themes.getByRole("radio", { name: "Dark", exact: true }).click();
  await open("/bots");
  await expect(page.locator(".bot-directory-controls button.primary").first()).toHaveCSS("background-color", "rgb(205, 36, 54)");
});
