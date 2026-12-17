import { mkdirSync } from "node:fs";
import { expect, test } from "./fixtures";
import { expectNeutral } from "./appearance";

test("Orb renders on pure app-black without pills or tiles and surfaces configured wake word", async ({ open, page }) => {
  if (process.env.ORB_SHOTS) mkdirSync(process.env.ORB_SHOTS, { recursive: true });
  await page.route("**/api/computer/settings", (route) =>
    route.fulfill({
      json: {
        settings: {
          voice_wake_word: "hey taskmaster",
          voice_send_enabled: false,
        },
      },
    }),
  );

  await open("/orb");
  const root = page.getByTestId("orb-companion");
  await expect(root).toBeVisible();
  await expect(root.locator(".orb-mood-pill")).toHaveCount(0);
  await expect(page.getByTestId("orb-status")).toHaveText("Ready");
  await expect(page.getByTestId("orb-voice-state")).toContainText("hey taskmaster");
  await expect(page.getByTestId("orb-stage-mic")).toBeVisible();
  await expect(page.getByTestId("orb-handsfree-btn")).toBeVisible();

  // Check monochrome neutral palette and app-black canvas, plus zero overflow on desktop and phone.
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await expectNeutral(page, ".orb-companion, .orb-companion *");
    expect(await root.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.ORB_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({
        path: `${process.env.ORB_SHOTS}/${width === 390 ? "m" : "d"}-orb.png`,
        animations: "disabled",
      });
    }
  }
  // Clicking X cleanly quits voice mode and returns to Bots.
  await page.getByRole("button", { name: "Quit voice mode" }).click();
  await expect(page).toHaveURL(/\/bots/);
});

test("Wake word setting propagates to Runs dictation button", async ({ open, page }) => {
  await page.route("**/api/computer/settings", (route) =>
    route.fulfill({
      json: {
        settings: {
          voice_wake_word: "hey taskmaster",
          voice_send_enabled: false,
        },
      },
    }),
  );
  await open("/runs");
  const dictate = page.getByTestId("gallery-dictate-btn");
  await expect(dictate).toBeVisible();
  await expect(dictate).toHaveAttribute("data-wake-word", "hey taskmaster");
  await expect(dictate).toHaveAttribute("aria-label", /hey taskmaster/);
});

test("Orb skips saved Pages before and after answering a question", async ({ open, page }) => {
  const result = { id: "report", kind: "result", status: "open", payload: { page_id: "p1", title: "Candidate shortlist" } };
  const question = { id: "q1", kind: "question", status: "open", prompt: "Which period?", options: ["This week"], payload: {} };
  await page.route("**/api/bots/*/cards", route => route.fulfill({ json: { cards: [result, question] } }));
  await page.route("**/api/bots/*/cards/q1/answer", route => route.fulfill({ json: { ok: true } }));
  await page.route("**/api/bots/*/cards?status=open", route => route.fulfill({ json: { cards: [result] } }));
  await open("/orb?bot=taskmaster-pa");
  await expect(page.getByTestId("bot-card-q1")).toBeVisible();
  await expect(page.getByText("Candidate shortlist")).toHaveCount(0);
  await page.getByRole("button", { name: "This week" }).click();
  await expect(page.locator(".orb-companion-card")).toHaveCount(0);
  await expect(page.getByPlaceholder("Ask anything…")).toBeVisible();
});
