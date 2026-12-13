import { test, expect } from "./fixtures";
import { createServer } from "node:http";
import { once } from "node:events";

test("connector status follows real HTTP checks, schema changes and bot grants", async ({ open, page, daemon }) => {
  let state = "offline";
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const data of req) raw += data;
    const { id, method } = JSON.parse(raw);
    res.setHeader("content-type", "application/json");
    if (state === "offline" || state === "login") {
      res.statusCode = state === "login" ? 401 : 503;
      return res.end(JSON.stringify({ error: { message: "private server detail" } }));
    }
    const tools = [{ name: "list_notes", description: state === "changed" ? "Read a different collection" : "Read shared notes", annotations: { readOnlyHint: true } }];
    res.end(JSON.stringify({ jsonrpc: "2.0", id, result: method === "tools/list" ? { tools } : {} }));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string") throw Error("Missing fixture port");
  const request = (path: string, body?: object) => fetch(daemon.url + "/api/" + path, {
    method: body ? "POST" : "GET", headers: { authorization: "Bearer " + daemon.token, "content-type": "application/json" },
    body: body ? JSON.stringify(body) : undefined,
  });
  const bot = (await (await request("bots", { name: "Notebook helper" })).json()).bot;
  try {
    const saved = await request("mcp", { name: "notes", transport: "http", url: "http://127.0.0.1:" + address.port + "/mcp" });
    expect(saved.ok).toBe(true);
    await open("/settings?tab=tools#mcp-servers");
    await expect(page).toHaveURL(/\/connectors$/);
    const row = page.locator(".connector-row").filter({ hasText: "notes" });
    const status = row.getByRole("status");
    const check = row.getByRole("button", { name: "Check tools" });
    await expect(status).toHaveText("not checked");
    await check.click();
    await expect(status).toHaveText("unreachable");
    await expect(row).not.toContainText("private server detail");
    state = "login";
    await check.click();
    await expect(status).toHaveText("needs sign-in");
    await expect(row.getByRole("button", { name: "Reconnect" })).toBeVisible();
    state = "ready";
    await check.click();
    await expect(status).toHaveText("connected");
    const access = row.getByLabel("Notebook helper");
    await expect(access).not.toBeChecked();
    await access.click();
    await expect(access).toBeChecked();
    const read = row.getByLabel("list_notes read-only");
    await expect(read).not.toBeChecked();
    await read.click();
    await expect(read).toBeChecked();
    await row.getByRole("button", { name: "Pin schema" }).click();
    await expect(row).toContainText("schema pinned");
    await page.reload();
    await expect(status).toHaveText("connected");
    await check.click();
    await expect(access).toBeChecked();
    await expect(read).toBeChecked();
    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
      expect(await row.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
      if (process.env.CONNECTOR_SHOTS && width !== 320) {
        await page.evaluate(() => document.fonts.ready);
        await page.screenshot({ path: process.env.CONNECTOR_SHOTS + (width === 390 ? "/m-grants.png" : "/d-grants.png"), animations: "disabled" });
      }
    }
    state = "changed";
    await check.click();
    await expect(status).toHaveText("tools changed");
    await expect(read).not.toBeChecked();
    await expect(read).toBeDisabled();
    const directory = await (await request("bots?connectors=1")).json();
    expect(directory.connectors.find((s: {name:string}) => s.name === "notes")).toEqual({name:"notes",health:"tools changed"});
  } finally {
    server.close();
    await request("mcp/notes/remove", {});
    await request("bots/" + bot.id + "/delete", {});
  }
});

test("catalog search, loading failure and phone layouts", async ({ open, page }) => {
  let fail = true;
  await page.route("**/api/mcp/presets", route => fail
    ? route.fulfill({status: 503, json: { error: "private server detail" }}) : route.continue());
  await open("/connectors");
  const retry = page.getByRole("alert").filter({ hasText: "Couldn’t load the catalog" });
  await expect(retry).toBeVisible();
  fail = false;
  await retry.getByRole("button", {name: "Try again"}).click();
  await expect(page.getByTestId("mcp-preset-context7")).toBeVisible();
  const search = page.getByRole("searchbox", { name: "Find a connector" });
  await search.fill("missing fixture");
  await expect(page.getByText("No matches.", { exact: false })).toBeVisible();
  await search.clear();
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({width, height: width === 1440 ? 900 : 844});
    await expect(page.getByRole("link", { name: "Custom MCP" })).toBeInViewport();
    const main = page.locator(".page.connectors");
    expect(await main.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    if (process.env.CONNECTOR_SHOTS && width !== 320) {
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({ path: process.env.CONNECTOR_SHOTS + (width === 390 ? "/m-catalog.png" : "/d-catalog.png"), animations: "disabled" });
    }
  }
});
