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

test("Connection works on a fresh project and keeps empty lists usable after saving", async ({ open, page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open("/settings?tab=connection");
  const mode = page.getByLabel("Branch naming mode");
  await expect(mode).toBeVisible();
  const initial = await mode.inputValue();
  await mode.selectOption("semantic");
  await expect(mode).toHaveValue("semantic");
  await mode.selectOption(initial);
  await expect(mode).toHaveValue(initial);
  await expect(page.getByRole("button", { name: "Add folder" })).toBeDisabled();
  expect(errors).toEqual([]);
});

test("an unreachable server offers recovery before asking for a pairing code", async ({ page, daemon }) => {
  await page.route("**/api/health", (route) => route.abort());
  await page.goto(daemon.url);
  await expect(page.getByRole("heading", { name: "Can’t reach Taskmaster" })).toBeVisible();
  await expect(page.getByLabel("Taskmaster server address")).toBeVisible();
  await expect(page.getByTestId("pair-submit")).toHaveCount(0);
  await page.unroute("**/api/health");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByTestId("pair-submit")).toBeVisible();
  await page.getByText("Where is the log?").click();
  await expect(page.getByText(/daemon\.log/)).toBeVisible();
});
