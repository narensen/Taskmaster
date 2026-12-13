import { expect, test } from "./fixtures";

test("a legacy SSE connector keeps its URL and transport after reopening settings", async ({ open, page }) => {
  await open("/connectors?add=custom");
  await page.getByRole("button", { name: "MCP transport" }).click();
  await page.getByRole("option", { name: /SSE/ }).click();
  await page.getByPlaceholder(/Server name/).fill("legacy-test");
  await page.getByPlaceholder(/Legacy SSE URL/).fill("https://example.invalid/sse");
  await page.getByRole("button", { name: "Add MCP server" }).click();
  const row = page.getByTestId("ops-mcp").getByRole("listitem").filter({ hasText: "legacy-test" });
  await expect(row).toContainText("SSE");
  await page.reload();
  await expect(row).toContainText("https://example.invalid/sse");
  await row.getByRole("button", { expanded: false }).click();
  await row.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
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
  await expect(page.getByText(/open Devices there/)).toBeVisible();
  if (process.env.CONNECTOR_SHOTS) {
    await page.evaluate(() => document.fonts.ready);
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
      await page.screenshot({ path: process.env.CONNECTOR_SHOTS + (width === 390 ? "/m-pairing.png" : "/d-pairing.png"), animations: "disabled" });
    }
  }
  await page.getByText("Where is the log?").click();
  await expect(page.getByText(/daemon\.log/)).toBeVisible();
});

test("custom HTTP headers stay vaulted and a failed save keeps the form", async ({ open, page, daemon }) => {
  await open("/settings?tab=tools#custom-mcp");
  const form = page.getByRole("form", { name: "Custom MCP server" });
  await form.getByLabel("Server name").fill("custom-http");
  await form.getByRole("button", { name: "MCP transport" }).click();
  await page.getByRole("option", { name: "Streamable HTTP" }).click();
  await form.getByLabel("Server URL").fill("https://example.invalid/mcp");
  const header = form.getByLabel("Vaulted HTTP header");
  await header.fill("no separator");
  const save = form.getByRole("button", { name: "Add MCP server" });
  await save.click();
  await expect(form.getByRole("alert")).toContainText("header name");
  const marker = crypto.randomUUID();
  await header.fill("X-Workspace: " + marker);
  await page.route("**/api/mcp", route => route.fulfill({ status: 503, json: { error: marker } }), { times: 1 });
  await save.click();
  await expect(form.getByRole("alert")).toContainText("Couldn’t save");
  await expect(form.getByRole("alert")).not.toContainText(marker);
  await expect(header).toHaveValue("X-Workspace: " + marker);
  await save.click();
  const row = page.getByTestId("ops-mcp").getByRole("listitem").filter({ hasText: "custom-http" });
  await expect(row).toContainText("HEADER_X_WORKSPACE");
  await expect(form).toHaveCount(0);
  await page.getByRole("link", { name: "Custom MCP" }).click();
  await form.getByRole("button", { name: "MCP transport" }).click();
  await page.getByRole("option", { name: "Streamable HTTP" }).click();
  await expect(header).toHaveValue("");
  const list = await fetch(daemon.url + "/api/mcp", { headers: { authorization: "Bearer " + daemon.token } });
  expect(list.ok).toBe(true);
  const raw = await list.text();
  expect(raw).toContain("HEADER_X_WORKSPACE");
  expect(raw).not.toContain(marker);
  const { readFile } = await import("node:fs/promises");
  const config = await readFile(daemon.project + "/.taskmaster/mcp_servers.json", "utf8");
  expect(config).toContain("HEADER_X_WORKSPACE");
  expect(config).not.toContain(marker);
  await row.getByRole("button", { expanded: false }).click();
  await row.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await expect(row).toHaveCount(0);
});

test("changing connector transports drops hidden credentials and fits the phone", async ({ open, page }) => {
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await open("/settings#custom-mcp");
    const form = page.getByRole("form", { name: "Custom MCP server" });
    const transport = form.getByRole("button", { name: "MCP transport" });
    await transport.click();
    await page.getByRole("option", { name: "Streamable HTTP" }).click();
    await expect(form.getByLabel("Vaulted HTTP header")).toBeVisible();
    await form.evaluate(el => el.scrollIntoView({ block: "start" }));
    expect(await form.evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth)).toBe(true);
    if (process.env.SETTINGS_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({ path: process.env.SETTINGS_SHOTS + (width === 390 ? "/m-custom.png" : "/d-custom.png"), animations: "disabled" });
    }
    await form.getByLabel("Vaulted HTTP header").fill("X-Workspace: " + crypto.randomUUID());
    await form.getByText("OAuth settings").click();
    await form.getByLabel("Client secret").fill(crypto.randomUUID());
    await transport.click();
    await page.getByRole("option", { name: "stdio command" }).click();
    await expect(form.getByLabel("Client secret")).toHaveCount(0);
    await transport.click();
    await page.getByRole("option", { name: /SSE/ }).click();
    await expect(form.getByLabel("Client secret")).toHaveValue("");
    await expect(form.getByLabel("Vaulted HTTP header")).toHaveValue("");
  }
});
