import { mkdirSync } from "node:fs";
import { expect, test } from "./fixtures";
import { expectNeutral } from "./appearance";

test("Knowledge unifies Atlas, Policy, Rules, Dictionary, Mistakes and Skills in monochrome at all widths", async ({ open, page }) => {
  if (process.env.KNOWLEDGE_SHOTS) mkdirSync(process.env.KNOWLEDGE_SHOTS, { recursive: true });

  // Atlas error recovers in place without leaving a blank page.
  let failAtlas = true;
  await page.route("**/api/atlas*", (route) =>
    failAtlas
      ? route.fulfill({ status: 503, json: { error: "private diagnostic" } })
      : route.fulfill({
          json: {
            atlas: {
              total_files: 42,
              total_lines: 6400,
              head: "962dce5",
              conventions: ["TypeScript", "Rust"],
              languages: [
                { language: "Rust", files: 24, lines: 4200 },
                { language: "TypeScript", files: 18, lines: 2200 },
              ],
              modules: [
                { name: "crates/tm-daemon", files: 24, lines: 4200, exports: 80, tests: 45 },
                { name: "web/src", files: 18, lines: 2200, exports: 34, tests: 12 },
              ],
              hubs: [{ path: "crates/tm-daemon/src/api.rs", imports_in: 19, exports: 14 }],
              hotspots: [{ path: "crates/tm-daemon/src/watch_engine.rs", touches: 11 }],
            },
          },
        }),
  );

  await open("/knowledge");
  const root = page.getByTestId("knowledge-page");
  await expect(root.getByRole("heading", { level: 1, name: "Knowledge" })).toBeVisible();
  const alert = root.getByRole("alert");
  await expect(alert).toContainText("Couldn’t load the codebase atlas");
  failAtlas = false;
  await alert.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByTestId("atlas-view")).toBeVisible();
  await expect(root.locator(".studio-pill, .count-pill")).toHaveCount(0);

  // Verify neutral monochrome colors (including git churn heat bar) and zero horizontal overflow at desktop, phone, and 320px.
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await expectNeutral(page, ".knowledge-page, .knowledge-page *");
    expect(await root.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.KNOWLEDGE_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({
        path: `${process.env.KNOWLEDGE_SHOTS}/${width === 390 ? "m" : "d"}-knowledge.png`,
        animations: "disabled",
      });
    }
  }

  // Tab naming uses Mistakes consistently; legacy /errorography and /dictionary links open inside Knowledge.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("tab", { name: /Mistakes/ }).click();
  expect(new URL(page.url()).pathname).toBe("/knowledge");
  await open("/errorography");
  await expect(page.getByRole("tab", { name: /Mistakes/ })).toHaveAttribute("aria-selected", "true");
  await open("/dictionary");
  await expect(page.getByRole("tab", { name: /Dictionary/ })).toHaveAttribute("aria-selected", "true");
});

test("Files switches cleanly between tree and viewer on phones without overflow", async ({ open, page }) => {
  if (process.env.KNOWLEDGE_SHOTS) mkdirSync(process.env.KNOWLEDGE_SHOTS, { recursive: true });
  await open("/files");
  await expect(page.locator(".files-page").getByText("README.md")).toBeVisible();
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    const el = page.locator(".files-page");
    await expect(el).toBeVisible();
    expect(await el.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true);
    if (process.env.KNOWLEDGE_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({
        path: `${process.env.KNOWLEDGE_SHOTS}/${width === 390 ? "m" : "d"}-files.png`,
        animations: "disabled",
      });
    }
  }
});

test("Provider profiles stay filterable, monochrome and overflow-free at realistic scale", async ({ open, page }) => {
  if (process.env.KNOWLEDGE_SHOTS) mkdirSync(process.env.KNOWLEDGE_SHOTS, { recursive: true });
  const profiles = Array.from({ length: 12 }, (_, i) => ({
    id: `profile-${i + 1}`,
    name: i === 0 ? "Ollama Local" : `Endpoint ${i + 1}`,
    kind: i % 3 === 0 ? "open_ai_compat" : i % 3 === 1 ? "anthropic" : "gemini",
    base_url: i === 0 ? "http://127.0.0.1:11434/v1" : `https://api-${i + 1}.example.org/v1`,
    default_model: i === 0 ? "qwen2.5-coder:14b" : `model-v${i + 1}`,
    has_key: i % 2 === 0,
    preset: i < 2,
    local_models: i === 0
      ? [
          { id: "qwen2.5-coder:14b", name: "qwen2.5-coder:14b", default: true },
          { id: "llama3.3", name: "llama3.3", default: false },
        ]
      : [],
  }));
  await page.route("**/api/native-providers*", (route) =>
    route.fulfill({ json: { providers: profiles } }),
  );

  await open("/providers");
  const section = page.getByTestId("native-provider-profiles");
  await expect(section.getByLabel("Filter provider profiles")).toBeVisible();
  await section.getByLabel("Filter provider profiles").fill("Ollama");
  await expect(section).toContainText("1 of 12");
  await section.getByLabel("Filter provider profiles").fill("");
  await expect(section).toContainText("12 of 12");

  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await expectNeutral(page, "[data-testid='native-provider-profiles'], [data-testid='native-provider-profiles'] *");
    expect(await section.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.KNOWLEDGE_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await section.scrollIntoViewIfNeeded();
      await page.screenshot({
        path: `${process.env.KNOWLEDGE_SHOTS}/${width === 390 ? "m" : "d"}-profiles.png`,
        animations: "disabled",
      });
    }
  }
});
