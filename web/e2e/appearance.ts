import { expect, type Page } from "@playwright/test";

// Keep unexpected hues out while allowing the charcoal surfaces and the Taskmaster red
// accents, including the dark-mode brand mark (#ff6978).
export const themeRgb = [
  "131316", "0d0d10", "09090c", "1d1d22", "26262d", "24242a", "303037",
  "f6f5f7", "d5d4da", "abaab5", "323239", "53535f", "202126", "18191e",
  "141519", "292b32", "32343d", "343640", "3c3e48", "40424c",
  "cd2436", "b6192b", "cf2035", "ff6372", "ff6978",
].map(hex => hex.match(/../g)!.map(pair => parseInt(pair, 16)).join(","));

export async function expectNeutral(page: Page, surfaces: string) {
  const issues = await page.evaluate(({ surfaces, themeRgb }) => {
    const problems = new Set<string>();
    for (const el of document.querySelectorAll(surfaces)) {
      if (!el.getClientRects().length) continue;
      if (el.closest(".tm-sem-link")) continue;
      const style = getComputedStyle(el);
      for (const prop of ["color", "backgroundColor", "borderTopColor"] as const) {
        if (prop === "borderTopColor" && parseFloat(style.borderTopWidth) === 0) continue;
        const rgb = style[prop].match(/^rgba?\((\d+), (\d+), (\d+)/);
        if (rgb && !themeRgb.includes(rgb.slice(1).join(",")) && (rgb[1] !== rgb[2] || rgb[2] !== rgb[3])) {
          problems.add(`${el.getAttribute("class") || el.tagName} ${prop} ${style[prop]}`);
        }
      }
      if (el.matches(".start-state,.bot-directory-activity,.run-participant > span,.run-checks strong") &&
        (style.backgroundColor !== "rgba(0, 0, 0, 0)" || style.borderTopWidth !== "0px")) {
        problems.add("Boxed status");
      }
    }
    return [...problems];
  }, { surfaces, themeRgb });
  expect(issues).toEqual([]);
}
