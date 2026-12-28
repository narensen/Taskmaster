import { createServer } from "node:http";
import { randomUUID } from "node:crypto";
import { expect, test } from "./fixtures";

test("MCP discovery requires initialization and a lost response never replays a coding prompt", async ({ daemon, open, page }) => {
  test.skip(!!process.env.SHOTS, "This test needs the fixture's isolated HOME");
  const token = randomUUID();
  let calls = 0;
  let looks = 0;
  let lists = 0;
  let initialized = false;
  let tokenExpired = false;
  const server = createServer(async (req, res) => {
    if (tokenExpired || req.headers.authorization !== "Bearer " + token) return res.writeHead(401).end();
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const { method, id, params } = JSON.parse(raw);
    const respond = (result: unknown) => res.end(JSON.stringify({ jsonrpc: "2.0", id, result }));
    if (method === "initialize") {
      initialized = false;
      res.setHeader("Mcp-Session-Id", "fixture");
      return respond({ protocolVersion: "2025-06-18" });
    }
    if (req.headers["mcp-protocol-version"] !== "2025-06-18") return res.writeHead(400).end();
    if (req.headers["mcp-session-id"] !== "fixture") return res.writeHead(400).end();
    if (method === "notifications/initialized") {
      initialized = true;
      return res.writeHead(202).end();
    }
    if (!initialized) return res.writeHead(400).end();
    if (method === "tools/list") return respond({ tools: [{ name: "t3_thread_send" }] });
    if (method === "tools/call") {
      if (params.name === "t3_thread_list") {
        lists++;
        expect(params.arguments).toEqual({ allProjects: true, limit: 5 });
        return respond({ structuredContent: { threads: [{ threadId: "local", title: "Fixture", status: "running" }] } });
      }
      if (params.name === "t3_thread_search") {
        return respond({ structuredContent: { matches: [{ threadId: "local", title: "Fixture" }] } });
      }
      // Looking whether the lost message arrived is a read, and it is not in the thread.
      if (params.name === "t3_thread_read") {
        looks++;
        return respond({ structuredContent: { thread: { threadId: "local" }, items: [] } });
      }
      expect(params.name).toBe("t3_thread_send");
      calls++;
      if (calls === 1) return res.destroy();
      return respond({ structuredContent: { ok: true, link: "t3://thread/local" } });
    }
    res.writeHead(404).end();
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Missing fixture port");
  const post = (path: string, body: unknown) => fetch(daemon.url + "/api/t3-code/" + path, {
    method: "POST", headers: { authorization: "Bearer " + daemon.token, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  async function openWorkspace(expected: string) {
    const headers = { authorization: "Bearer " + daemon.token, "content-type": "application/json" };
    const url = daemon.url + "/api/computer/sessions";
    const started = await fetch(url, {
      method: "POST", headers, body: JSON.stringify({ task: "Show T3 threads", bot_id: "taskmaster-pa" }),
    });
    expect(started.ok).toBeTruthy();
    const { id } = await started.json();
    const session = async () => (await fetch(url + "/" + id, { headers })).json();
    await expect.poll(async () => (await session()).status).toBe(expected);
    const result = await session();
    expect(result.steps.map((step: { tool: string }) => step.tool)).toEqual(["t3_code_threads"]);
    expect(result.latest_screen ?? null).toBeNull();
    expect(result.input_tokens).toBe(0);
    return result;
  }
  try {
    const endpoint = "http://127.0.0.1:" + address.port + "/mcp";
    const connected = await post("connect", { endpoint, authorization: token });
    expect(connected.ok).toBe(true);
    expect((await connected.text()).includes(token)).toBe(false);
    expect((await post("connect", { endpoint: endpoint + "/other" })).ok).toBe(false);
    const replacement = await post("connect", { endpoint, authorization: randomUUID() });
    expect(replacement.ok).toBe(false);
    const search = await fetch(daemon.url + "/api/t3-code/threads?query=Fixture", {
      headers: { authorization: "Bearer " + daemon.token },
    });
    expect(await search.json()).toMatchObject({ threads: [{ id: "local", title: "Fixture" }] });
    const workspace = await openWorkspace("done");
    expect(workspace.final_reply).toContain("Fixture — running");
    expect(lists).toBe(1);
    const command = { goal: "Review fixture", thread_id: "local" };
    const uncertain = await post("prompt", command);
    expect(uncertain.ok).toBe(false);
    expect(await uncertain.text()).toContain("Delivery unconfirmed");
    expect(calls).toBe(1);
    expect(looks).toBeGreaterThan(0);
    const next = await post("prompt", { ...command, goal: "Read the fixture" });
    expect(await next.json()).toMatchObject({ ok: true, link: "t3://thread/local" });
    expect(calls).toBe(2);

    tokenExpired = true;
    const denied = await openWorkspace("failed");
    expect(denied.error).toContain("Reconnect in Devices");
    const rejected = await fetch(daemon.url + "/api/t3-code/status", {
      headers: { authorization: "Bearer " + daemon.token },
    });
    expect(await rejected.json()).toMatchObject({ t3_code: {
      mcp_reachable: true, discovered_tools: [], connection_error: expect.stringContaining("Reconnect"),
    } });
    await open("/bots?bot=taskmaster-pa&session=" + denied.id);
    await page.getByRole("button", { name: "T3 Code settings" }).last().click();
    await expect(page).toHaveURL(/connect#t3-code$/);
    await expect(page.locator("#t3-code").getByRole("alert")).toContainText("Sign in again");
    await expect(page.getByRole("button", { name: "Connect local T3 Code" })).toBeVisible();
    const sync = await post("sync", {});
    expect(sync.status).toBe(502);
    expect(await sync.text()).not.toContain(token);
    const status = await fetch(daemon.url + "/api/t3-code/status", {
      headers: { authorization: "Bearer " + daemon.token },
    });
    expect(await status.json()).toMatchObject({ t3_code: { discovered_tools: [] } });
    expect(calls).toBe(2);
  } finally {
    server.close();
  }
});
