import { expect, type Locator } from "@playwright/test";

/** Opens the app's own dropdown and takes one choice, by its value. */
export async function choose(select: Locator, value: string) {
  await select.click();
  await select.page().locator(`.tm-pick-item[data-value="${value}"]`).click();
  await expect(select).toHaveAttribute("data-value", value);
}
