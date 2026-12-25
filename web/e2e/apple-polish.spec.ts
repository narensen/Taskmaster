import { expect, finishedRun, test } from "./fixtures";

// Apple-design interaction polish: direct manipulation of the mobile drawer,
// momentum/spring settling, rubber-banding, reduced-motion behavior, and
// size-aware typography.

test("mobile drawer tracks the pointer, resists past open, and settles with springs", async ({ open, page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open("/runs");
  await page.getByRole("button", { name: "Menu" }).click();
  const side = page.locator(".side.open");
  await expect(side).toBeVisible();
  await expect.poll(async () => (await side.boundingBox())!.x, { timeout: 2000 }).toBeGreaterThanOrEqual(0);
  const back = page.locator(".drawer-back.open");
  await expect(back).toBeVisible();

  const box = (await side.boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  const width = box.width;
  const grabY = box.y + box.height * 0.55;

  // Partial drag: 1:1 tracking and backdrop progress mid-gesture.
  await page.mouse.move(box.x + width - 24, grabY);
  await page.mouse.down();
  await page.mouse.move(box.x + width - 24 - 70, grabY, { steps: 8 });
  const mid = (await side.boundingBox())!;
  expect(mid.x).toBeLessThan(-40);
  expect(mid.x).toBeGreaterThan(-90);
  const midOpacity = Number(await back.evaluate((el) => getComputedStyle(el).opacity));
  expect(midOpacity).toBeGreaterThan(0.4);
  expect(midOpacity).toBeLessThan(0.95);

  // Pause so velocity is zero, then release short of the halfway point: settles back open.
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect.poll(async () => (await side.boundingBox())!.x, { timeout: 2000 }).toBeGreaterThan(-1);
  await expect(side).toBeVisible();
  await expect.poll(async () => Number(await back.evaluate((el) => getComputedStyle(el).opacity))).toBeGreaterThan(0.98);

  // Rubber band: dragging right past the open edge resists and caps.
  await page.mouse.move(24, grabY);
  await page.mouse.down();
  await page.mouse.move(24 + 150, grabY, { steps: 10 });
  const pulled = (await side.boundingBox())!;
  expect(pulled.x).toBeGreaterThan(2);
  expect(pulled.x).toBeLessThan(80);
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect.poll(async () => Math.abs((await side.boundingBox())!.x), { timeout: 2000 }).toBeLessThan(1);

  // Full drag past halfway closes and returns focus to the menu trigger.
  await page.mouse.move(box.x + width - 24, grabY);
  await page.mouse.down();
  await page.mouse.move(box.x + width - 24 - width * 0.68, grabY, { steps: 12 });
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect(page.locator(".side.open")).toHaveCount(0, { timeout: 2500 });
  await expect(page.getByRole("button", { name: "Menu" })).toBeFocused();
});

test("reduced motion closes the drawer without springing or transitions", async ({ open, page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open("/runs");
  await page.getByRole("button", { name: "Menu" }).click();
  const side = page.locator(".side.open");
  await expect(side).toBeVisible();
  const durations = await side.evaluate((el) => getComputedStyle(el).transitionDuration);
  expect(durations.split(",").every((value) => parseFloat(value) === 0)).toBe(true);

  const box = (await side.boundingBox())!;
  const y = box.y + box.height * 0.55;
  await page.mouse.move(box.x + box.width - 24, y);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 24 - box.width * 0.7, y, { steps: 8 });
  await page.mouse.up();
  await expect(page.locator(".side.open")).toHaveCount(0);
});
test("headings use size-aware negative tracking and balanced wrapping", async ({ open, page }) => {
  await open("/runs");
  const h1 = page.locator(".gallery-page h1, [data-testid='home-heading']").first();
  await expect(h1).toBeVisible();
  const styles = await h1.evaluate((el) => {
    const cs = getComputedStyle(el);
    return {
      letterSpacing: parseFloat(cs.letterSpacing),
      fontSize: parseFloat(cs.fontSize),
      textWrap: cs.getPropertyValue("text-wrap"),
    };
  });
  expect(styles.fontSize).toBeGreaterThan(16);
  expect(styles.letterSpacing).toBeLessThan(0);
  expect(styles.textWrap).toBe("balance");
});

test("narrow run tools sheet drags from the grip, springs back, and dismisses", async ({ daemon, openFixture, page }) => {
  await finishedRun(daemon.fixture!, "polish-sheet", "A shop");
  await page.setViewportSize({ width: 390, height: 844 });
  await openFixture("/runs/polish-sheet");
  const toggle = page.getByRole("button", { name: "Show side panel" });
  await toggle.click();
  const sheet = page.getByRole("dialog", { name: "Run tools" });
  await expect(sheet).toBeVisible();
  await page.waitForTimeout(350);
  const rest = (await sheet.boundingBox())!;
  const grip = (await sheet.locator(".sheet-grip").boundingBox())!;
  const x = grip.x + grip.width / 2;
  const y = grip.y + grip.height / 2;

  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + 72, { steps: 8 });
  const mid = (await sheet.boundingBox())!;
  expect(mid.y - rest.y).toBeGreaterThan(55);
  expect(mid.y - rest.y).toBeLessThan(90);
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect.poll(async () => Math.abs((await sheet.boundingBox())!.y - rest.y), { timeout: 1500 }).toBeLessThan(1);

  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + rest.height * 0.5, { steps: 12 });
  await expect(sheet).toBeVisible();
  await page.waitForTimeout(160);
  await page.mouse.up();
  await expect(sheet).toHaveCount(0, { timeout: 2000 });
  await expect(page.getByRole("button", { name: "Show side panel" })).toBeVisible();
});
