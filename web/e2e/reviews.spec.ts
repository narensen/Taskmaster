import { test, expect } from "./fixtures";
import { expectNeutral } from "./appearance";
import type { Page } from "@playwright/test";

async function checkLayout(page: Page) {
  // Opening the form turns the red "New review" button into "Close"; sample colours
  // only after that background transition ends, not partway through it.
  await page.evaluate(() => Promise.all(document.getAnimations()
    .filter(a => a.playState === "running" && a.effect?.getComputedTiming().iterations !== Infinity)
    .map(a => a.finished.catch(() => undefined))));
  const view = page.locator(".reviews-page");
  expect(await view.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expectNeutral(page, ".reviews-page, .reviews-page *");
}

test("review errors recover and switching to Issues retains the target at phone width", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 660 });
  let failed = true;
  await page.route("**/api/reviews", route => failed
    ? route.fulfill({ status: 500, json: { error: "private detail" } })
    : route.fulfill({ json: { reviews: [
      { id: "paused", target: "x".repeat(120), at: new Date().toISOString(), status: "failed", cancelled: true, confirmed: null },
    ] } }));
  await page.route("**/api/integrations/trackers", route => route.fulfill({ json: {
    github: { available: true }, linear: { connected: false }, jira: { connected: false },
  } }));
  await page.route("**/api/issues?*", route => route.fulfill({ status: 503, json: { error: "private detail" } }));
  await openFixture("/reviews");
  const reviews = page.locator(".reviews-page");
  await expect(reviews).toContainText("Couldn’t load reviews for this project");
  await expect(reviews).not.toContainText("private detail");
  failed = false;
  await reviews.getByRole("button", { name: "Try again" }).click();
  await expect(reviews).toContainText("Cancelled");
  await checkLayout(page);
  await reviews.getByRole("button", { name: "New review" }).click();
  const target = reviews.getByLabel(/What to review/);
  await target.fill("local-checkout");
  await reviews.getByText("Branches and pull request number").click();
  await reviews.getByLabel("Base", { exact: true }).fill("main");
  await checkLayout(page);
  await reviews.getByRole("button", { name: "Issues" }).click();
  await expect(reviews).toContainText("Couldn’t load GitHub issues.");
  await expect(reviews).not.toContainText("No open issues");
  await reviews.getByRole("button", { name: "Jira" }).click();
  await expect(reviews.getByLabel("Account email")).toBeVisible();
  await checkLayout(page);
  await reviews.getByRole("button", { name: "Reviews", exact: true }).click();
  await expect(target).toHaveValue("local-checkout");
  await expect(reviews.getByLabel("Base", { exact: true })).toHaveValue("main");
});

test("issue details stay with their tracker and failed reads retry in place", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 660 });
  await page.route("**/api/integrations/trackers", route => route.fulfill({ json: {
    github: { available: true }, linear: { connected: true }, jira: { connected: false },
  } }));
  await page.route("**/api/issues?*", route => route.fulfill({ json: {
    issues: route.request().url().includes("linear") ? [{ key: "ABC-1", title: "Repair checkout", state: "open", labels: ["orders"] }] : [],
  } }));
  let failed = true;
  await page.route("**/api/issues/read?*", route => failed
    ? route.fulfill({ status: 503, json: { error: "private detail" } })
    : route.fulfill({ json: { details: { issue: { key: "ABC-1", url: "https://example.org/1" }, title: "Repair checkout", body: "x".repeat(130), comments: [] } } }));
  await openFixture("/reviews");
  const reviews = page.locator(".reviews-page");
  await reviews.getByRole("button", { name: "Issues" }).click();
  await reviews.getByRole("button", { name: /Repair checkout/ }).click();
  await expect(reviews).toContainText("Couldn’t open this issue");
  failed = false;
  await reviews.getByRole("button", { name: "Try again" }).click();
  await expect(reviews.getByRole("button", { name: "Fix in new run" })).toBeVisible();
  await checkLayout(page);
  await reviews.getByRole("button", { name: "GitHub" }).click();
  await expect(reviews).toContainText("No open issues");
  await expect(reviews).not.toContainText("Repair checkout");
});

test("review detail confirms stopping and returns to the related run", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  let stopped = false;
  await page.route("**/api/reviews/demo", route => route.fulfill({ json: {
    id: "demo", target: "/demo/" + "x".repeat(100), at: new Date().toISOString(), run: "shop",
    reviewer: "grok", verifier: "codex", status: stopped ? "failed" : "running", error: stopped ? "cancelled" : undefined,
  } }));
  await page.route("**/api/reviews/demo/cancel", route => {
    stopped = true;
    return route.fulfill({ json: { id: "demo" } });
  });
  await openFixture("/reviews/demo");
  const stop = page.getByRole("button", { name: "Stop review" });
  await expect(stop).toBeVisible();
  await checkLayout(page);
  await stop.click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  expect(stopped).toBe(false);
  await stop.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Stop review" }).click();
  await expect(page.locator(".review-status")).toHaveText("Cancelled");
  await expect(page.getByRole("link", { name: "See changes in the run" })).toHaveAttribute("href", "/runs/shop?lens=review");
});
