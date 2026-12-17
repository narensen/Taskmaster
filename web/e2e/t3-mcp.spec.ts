import { createServer } from "node:http";
import { randomUUID } from "node:crypto";
import { expect, test } from "./fixtures";

test("MCP discovery requires initialization and a lost response never replays a coding prompt", async ({ daemon }) => {
  test.skip(!!process.env.SHOTS, "This test needs the fixture's isolated HOME");
  const token = randomUUID();
  let calls = 0;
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
      if (params.name === "t3_thread_search") {
        return respond({ structuredContent: { matches: [{ threadId: "local", title: "Fixture" }] } });
      }
      calls++;
      if (calls === 1) return res.destroy();
      return respond({ structuredContent: { ok: true, link: "local-test-link" } });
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
    const command = { goal: "Review fixture", thread_id: "local" };
    const uncertain = await post("prompt", command);
    expect(uncertain.ok).toBe(false);
    expect(await uncertain.text()).toContain("Delivery unconfirmed");
    expect(calls).toBe(1);
    const next = await post("prompt", { ...command, goal: "Read the fixture" });
    expect(await next.json()).toMatchObject({ ok: true, link: "local-test-link" });
    expect(calls).toBe(2);

    tokenExpired = true;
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
