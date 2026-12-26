import { expect, test } from "./fixtures";

test("resting bot marks do not run infinite eye animations and reduced motion overrides animations", async ({ openFixture, page }) => {
  await openFixture("/");
  await expect(page.getByTestId("next-shell")).toBeVisible();

  const restEyeAnim = await page.evaluate(() => {
    const eyes = document.querySelector(".tm-bot-mark.is-rest .tm-eyes");
    return eyes ? getComputedStyle(eyes).animationName : null;
  });
  expect(restEyeAnim).toBe("none");

  await page.evaluate(() => {
    document.documentElement.dataset.motion = "reduced";
  });
  const reducedDur = await page.evaluate(() => {
    const el = document.querySelector(".tm-bot-mark");
    return el ? parseFloat(getComputedStyle(el).animationDuration) : null;
  });
  expect(reducedDur).not.toBeNull();
  expect(reducedDur!).toBeGreaterThan(0);
  expect(reducedDur!).toBeLessThan(0.001);
});

test("talk screen pauses background marks, keeps wave path static, and stops rAF when idle", async ({ openFixture, page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __rafCalls: number };
    w.__rafCalls = 0;
    const orig = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = (cb) => {
      w.__rafCalls += 1;
      return orig(cb);
    };
  });

  await openFixture("/");
  await expect(page.getByTestId("talk-btn")).toBeVisible();
  await page.getByTestId("talk-btn").click();

  const talk = page.getByTestId("talk-view");
  await expect(talk).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.dataset.talkOpen)).toBe("true");

  // Wave SVG paths are precomputed and never mutated frame-to-frame.
  const initialPaths = await talk.locator(".tm-talk-wave path").evaluateAll((els) => els.map((e) => e.getAttribute("d")));
  expect(initialPaths.length).toBe(2);
  expect(initialPaths.every((d) => typeof d === "string" && d.startsWith("M"))).toBe(true);

  await page.waitForTimeout(250);
  const before = await page.evaluate(() => (window as unknown as { __rafCalls: number }).__rafCalls);
  await page.waitForTimeout(400);
  const after = await page.evaluate(() => (window as unknown as { __rafCalls: number }).__rafCalls);
  expect(after - before).toBeLessThan(5);

  const laterPaths = await talk.locator(".tm-talk-wave path").evaluateAll((els) => els.map((e) => e.getAttribute("d")));
  expect(laterPaths).toEqual(initialPaths);

  await page.getByRole("button", { name: "End conversation" }).click();
  await expect(talk).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.dataset.talkOpen)).toBeUndefined();
});
