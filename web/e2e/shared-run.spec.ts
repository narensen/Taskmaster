import { expectNeutral } from "./appearance";
import { expect, test } from "./fixtures";

const snapshot = {
  meta: { run_id: "shop", title: "Bookshop", created_at: "2026-01-10T16:00:00Z", expires_at: "2026-01-11T16:00:00Z", interactive: true },
  bundle: {
    run: { phase: "done" },
    changes: Array.from({ length: 42 }, (_, index) => ({ kind: "page_built", page: "x".repeat(80) + index })),
  },
};

test("feedback survives interrupted requests, and the rest of a long snapshot stays reachable on a phone", async ({ page, openFixture }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  let loadFailed = true;
  let postFailed = true;
  await page.route("**/api/share/example?*", (route) => loadFailed
    ? route.fulfill({ status: 503, json: { error: "unhandled" } })
    : route.fulfill({ json: snapshot }));
  await page.route("**/api/share/example/comments?*", (route) => postFailed
    ? route.fulfill({ status: 500, json: { error: "unhandled" } })
    : route.fulfill({ json: { comments: [{ ...route.request().postDataJSON(), id: "guest", created_at: snapshot.meta.created_at }] } }));
  await openFixture("/share/example?sig=fixture");
  await expect(page.getByRole("alert")).toContainText("Couldn’t open");
  loadFailed = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await page.getByRole("button", { name: /Show more changes/ }).click();
  await expect(page.getByText("Unit built", { exact: true })).toHaveCount(42);
  await page.getByLabel("Feedback type").selectOption("prompt");
  const draft = page.getByLabel("What should the run do next?");
  const send = page.getByRole("button", { name: "Send follow-up" });
  await draft.fill("Include the reading list.");
  await send.click();
  await expect(page.getByRole("alert")).toContainText("Your draft is still here");
  await expect(draft).toHaveValue("Include the reading list.");
  await expect(page.getByTestId("shared-run-page")).not.toContainText("unhandled");
  postFailed = false;
  await send.click();
  await expect(draft).toHaveValue("");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.locator(".share-comments")).toContainText("Include the reading list.");
  await expect(send).toBeInViewport();
  expect(await page.getByTestId("shared-run-page").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await expectNeutral(page, ".shared-run-page, .shared-run-page *");
});

test("incomplete, expired and read-only shared links never offer to send feedback", async ({ page, openFixture }) => {
  await openFixture("/share/example");
  await expect(page.getByRole("alert")).toContainText("incomplete");
  await page.route("**/api/share/example?*", route => route.fulfill({ status: 404, json: { error: "gone" } }));
  await openFixture("/share/example?sig=expired");
  await expect(page.getByRole("alert")).toContainText("Ask for a new link");
  await page.route("**/api/share/example?*", route => route.fulfill({
    json: { ...snapshot, meta: { ...snapshot.meta, interactive: false } },
  }));
  await openFixture("/share/example?sig=readonly");
  await expect(page.getByRole("main")).toContainText("Read only");
  await expect(page.getByRole("textbox")).toHaveCount(0);
});
