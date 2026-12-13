import { expect, type Page } from "@playwright/test";

export async function expectNeutral(page: Page, surfaces: string) {
  const issues = await page.evaluate((surfaces) => {
    const problems = new Set<string>();
    for (const el of document.querySelectorAll(surfaces)) {
      if (!el.getClientRects().length) continue;
      if (el.closest(".tm-sem-link")) continue;
      const style = getComputedStyle(el);
      for (const prop of ["color", "backgroundColor", "borderTopColor"] as const) {
        if (prop === "borderTopColor" && parseFloat(style.borderTopWidth) === 0) continue;
        const rgb = style[prop].match(/^rgba?\((\d+), (\d+), (\d+)/);
        if (rgb && (rgb[1] !== rgb[2] || rgb[2] !== rgb[3])) {
          problems.add(`${el.getAttribute("class") || el.tagName} ${prop} ${style[prop]}`);
        }
      }
      if (el.matches(".start-state,.bot-directory-activity,.run-participant > span,.run-checks strong") &&
        (style.backgroundColor !== "rgba(0, 0, 0, 0)" || style.borderTopWidth !== "0px")) {
        problems.add("Boxed status");
      }
    }
    return [...problems];
  }, surfaces);
  expect(issues).toEqual([]);
}
