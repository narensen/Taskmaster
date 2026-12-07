import test from "node:test";
import assert from "node:assert/strict";
import { TaskmasterClient } from "../dist/index.js";

test("TaskmasterClient authenticates with login, sends bearer/project/csrf headers, and streams SSE", async () => {
  const seen = [];
  const fakeFetch = async (url, init = {}) => {
    seen.push({ url: String(url), method: init.method ?? "GET", headers: init.headers ?? {} });
    if (String(url).endsWith("/api/auth/login")) {
      return new Response(
        JSON.stringify({
          token: "tms_test_token",
          csrf_token: "csrf_123",
          username: "naren",
          session: { id: "sess_1", username: "naren", label: "SDK", kind: "cli", created_at: "", expires_at: "", active: true },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (String(url).includes("/stream")) {
      const encoder = new TextEncoder();
      const stream = new ReadableStream({
        start(controller) {
          controller.enqueue(encoder.encode("event: event\nid: 1\ndata: {\"kind\":\"ok\"}\n\n"));
          controller.enqueue(encoder.encode("event: idle\ndata: {\"phase\":\"done\"}\n\n"));
          controller.close();
        },
      });
      return new Response(stream, { status: 200, headers: { "content-type": "text/event-stream" } });
    }
    return new Response(JSON.stringify({ runs: [{ id: "r1", phase: "done" }] }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };

  const client = new TaskmasterClient({
    baseUrl: "https://tm.example.com/",
    project: "/repo/demo",
    fetchImpl: fakeFetch,
  });

  const login = await client.login("naren", "strong-password");
  assert.equal(login.token, "tms_test_token");

  const { runs } = await client.listRuns();
  assert.equal(runs.length, 1);
  assert.equal(seen[1].headers["Authorization"], "Bearer tms_test_token");
  assert.equal(seen[1].headers["X-Taskmaster-Project"], "/repo/demo");
  assert.equal(seen[1].headers["X-TM-CSRF"], "csrf_123");

  const events = [];
  for await (const ev of client.streamRun("r1", { after: 0 })) {
    events.push(ev);
  }
  assert.equal(events.length, 2);
  assert.equal(events[0].event, "event");
  assert.equal(events[1].event, "idle");
});
