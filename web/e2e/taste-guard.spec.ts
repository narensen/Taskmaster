import { expect, test } from "./fixtures";

const ROUTES = [
  "/",
  "/inbox",
  "/bots",
  "/routines",
  "/reviews",
  "/files",
  "/knowledge",
  "/providers",
  "/connectors",
  "/connect",
  "/settings",
  "/phone",
  "/orb",
  "/not-a-real-route",
] as const;

test("F20 guard: every primary route stays monochrome, pill-free, tile-free, and overflow-free at desktop, phone, and 320px", async ({ open, page }) => {
  for (const route of ROUTES) {
    await open(route);
    await page.locator(".tm-boot").waitFor({ state: "detached", timeout: 5000 }).catch(() => {});
    await page.locator("main, .orb-root").first().waitFor({ state: "visible", timeout: 5000 }).catch(() => {});
    await page.waitForTimeout(120);

    for (const [width, height] of [
      [1440, 900],
      [390, 844],
      [320, 568],
    ] as const) {
      await page.setViewportSize({ width, height });
      await page.evaluate(() => document.fonts.ready);

      const report = await page.evaluate(() => {
        const overflow = document.documentElement.scrollWidth - window.innerWidth;
        const hues: string[] = [];
        const pills: string[] = [];
        const tiles: string[] = [];

        const pillSel = ".studio-pill, .count-pill, .orb-mood-pill, .comp-handoff-pill, .needs-pill, .review-risk-pill";
        for (const el of document.querySelectorAll(pillSel)) {
          if (el.getClientRects().length > 0) {
            pills.push(el.className || el.tagName);
          }
        }

        const isNeutralRgb = (val: string) => {
          const m = val.match(/^rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([0-9.]+))?\)/);
          if (!m) return true;
          if (m[4] !== undefined && parseFloat(m[4]) === 0) return true;
          const r = Number(m[1]);
          const g = Number(m[2]);
          const b = Number(m[3]);
          return Math.max(Math.abs(r - g), Math.abs(g - b), Math.abs(r - b)) <= 4;
        };

        for (const el of document.querySelectorAll("body *")) {
          if (!el.getClientRects().length) continue;
          if (el.closest("[role='alert'], .problem, .diff-add, .diff-del, .hljs, pre code, canvas, .tm-sem-link")) continue;
          const style = getComputedStyle(el);
          for (const prop of ["color", "backgroundColor", "borderTopColor"] as const) {
            if (prop === "borderTopColor" && parseFloat(style.borderTopWidth) === 0) continue;
            if (!isNeutralRgb(style[prop])) {
              hues.push(`${el.tagName}.${String(el.className).slice(0, 40)} ${prop}=${style[prop]}`);
              if (hues.length >= 8) break;
            }
          }
          if (hues.length >= 8) break;

          // Flag non-interactive decorative icon tiles (small bordered/filled boxes wrapping only an SVG)
          if (
            !el.matches("button, a, input, select, [role='button'], [role='switch']") &&
            el.children.length === 1 &&
            el.firstElementChild?.tagName.toLowerCase() === "svg" &&
            !el.textContent?.trim()
          ) {
            const rect = el.getBoundingClientRect();
            const bg = style.backgroundColor;
            const hasBg = bg !== "rgba(0, 0, 0, 0)" && bg !== "transparent";
            const radius = parseFloat(style.borderTopLeftRadius);
            if (rect.width <= 48 && rect.height <= 48 && hasBg && radius >= 4) {
              tiles.push(`${el.tagName}.${String(el.className).slice(0, 40)} bg=${bg}`);
            }
          }
        }

        return { overflow, hues, pills, tiles };
      });

      expect(report.overflow, `${route} @ ${width}px horizontal overflow`).toBeLessThanOrEqual(0);
      expect(report.pills, `${route} @ ${width}px boxed status pills`).toEqual([]);
      expect(report.tiles, `${route} @ ${width}px decorative icon tiles`).toEqual([]);
      // Bots is the one screen allowed to use identity color. Everywhere else stays monochrome.
      if (route !== "/" && route !== "/bots") {
        expect(report.hues, `${route} @ ${width}px dark-mode hue accents`).toEqual([]);
      }
    }
  }
});
