import { expect, test } from "./fixtures";

test("a legacy SSE connector keeps its URL and transport after reopening settings", async ({ open, page }) => {
  await open("/settings?tab=tools");
  await page.getByRole("button", { name: "MCP transport" }).click();
  await page.getByRole("option", { name: /SSE/ }).click();
  await page.getByPlaceholder(/Server name/).fill("legacy-test");
  await page.getByPlaceholder(/Legacy SSE URL/).fill("https://example.invalid/sse");
  await page.getByRole("button", { name: "Add MCP server" }).click();
  const row = page.getByRole("listitem").filter({ hasText: "legacy-test" });
  await expect(row).toContainText("SSE");
  await page.reload();
  await expect(row).toContainText("https://example.invalid/sse");
  await row.getByRole("button", { name: "remove" }).click();
  await expect(row).toHaveCount(0);
});
