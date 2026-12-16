import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { expect, test } from "./fixtures";

type ProviderMode = "ok" | "503";

interface CapturedRequest {
  url: string;
  body: {
    model?: string;
    messages?: Array<{ role?: string; content?: unknown }>;
  };
}

function readJsonBody(req: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

function writeSseReply(res: ServerResponse, model: string, chunks: string[]) {
  res.writeHead(200, {
    "content-type": "text/event-stream; charset=utf-8",
    "cache-control": "no-cache",
    connection: "close",
  });
  for (const part of chunks) {
    const frame = {
      id: "cmpl-local-e2e",
      object: "chat.completion.chunk",
      model,
      choices: [{ index: 0, delta: { content: part }, finish_reason: null }],
    };
    res.write(`data: ${JSON.stringify(frame)}\n\n`);
  }
  const tail = {
    id: "cmpl-local-e2e",
    object: "chat.completion.chunk",
    model,
    choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
    usage: { prompt_tokens: 42, completion_tokens: 18, total_tokens: 60 },
  };
  res.write(`data: ${JSON.stringify(tail)}\n\n`);
  res.write("data: [DONE]\n\n");
  res.end();
}

async function startLocalProvider() {
  let mode: ProviderMode = "ok";
  const requests: CapturedRequest[] = [];
  const server = createServer(async (req, res) => {
    const url = req.url ?? "";
    if (req.method === "GET" && url.endsWith("/models")) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ data: [{ id: "local-qwen-test" }] }));
      return;
    }
    if (req.method === "POST" && url.endsWith("/chat/completions")) {
      const raw = await readJsonBody(req);
      const parsed = JSON.parse(raw || "{}") as CapturedRequest["body"];
      requests.push({ url, body: parsed });

      if (mode === "503") {
        res.writeHead(503, { "content-type": "application/json" });
        res.end(JSON.stringify({ error: { message: "Local model backend temporarily unavailable (503)" } }));
        return;
      }

      const serialized = JSON.stringify(parsed.messages ?? []);
      if (serialized.includes("Verify recovery after outage")) {
        writeSseReply(res, parsed.model || "local-qwen-test", [
          "Gamma reply: ",
          "recovered cleanly after 503 outage.",
        ]);
        return;
      }
      if (serialized.includes("What codename did I give you earlier")) {
        const sawContext = serialized.includes("ZEBRA-42") && serialized.includes("Alpha reply");
        writeSseReply(res, parsed.model || "local-qwen-test", [
          sawContext ? "Beta reply: " : "Beta reply (MISSING CONTEXT): ",
          sawContext ? "codename was ZEBRA-42 from turn one." : "did not see turn one.",
        ]);
        return;
      }
      writeSseReply(res, parsed.model || "local-qwen-test", [
        "Alpha reply: ",
        "acknowledged codename ZEBRA-42.",
      ]);
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  if (!addr || typeof addr === "string") throw new Error("failed to bind local provider");
  return {
    baseUrl: `http://127.0.0.1:${addr.port}/v1`,
    requests,
    setMode(next: ProviderMode) {
      mode = next;
    },
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

async function daemonJson<T>(
  daemon: { url: string; token: string },
  path: string,
  init: RequestInit = {},
  timeoutMs = 3_000,
): Promise<T> {
  const res = await fetch(`${daemon.url}${path}`, {
    ...init,
    signal: AbortSignal.timeout(timeoutMs),
    headers: {
      Authorization: `Bearer ${daemon.token}`,
      ...(init.body ? { "Content-Type": "application/json" } : {}),
    },
  });
  if (!res.ok) {
    throw new Error(`${init.method ?? "GET"} ${path} failed with ${res.status}: ${await res.text()}`);
  }
  return (await res.json()) as T;
}

async function waitForBotSession(
  daemon: { url: string; token: string },
  botId: string,
  expectedCount: number,
  expectedStatus: "done" | "failed" | "needs_human",
  deadlineMs = 15_000,
  excludeIds: string[] = [],
): Promise<{ id: string; status: string; final_reply: string; error?: string | null; parent_session_id?: string | null }> {
  const deadline = Date.now() + deadlineMs;
  while (Date.now() < deadline) {
    const list = await daemonJson<{ sessions: Array<{ id: string; bot_id?: string; status: string; created_at: number }> }>(
      daemon,
      "/api/computer/sessions",
      {},
      3_000,
    );
    const matching = list.sessions
      .filter((s) => s.bot_id === botId)
      .sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id));
    if (matching.length >= expectedCount) {
      const target =
        matching.find((s) => !excludeIds.includes(s.id)) ?? matching[expectedCount - 1]!;
      // Explicitly hit GET /api/computer/sessions/{id} with a 3s timeout so any lock deadlock fails immediately.
      const detail = await daemonJson<{
        id: string;
        status: string;
        final_reply: string;
        error?: string | null;
        parent_session_id?: string | null;
      }>(daemon, `/api/computer/sessions/${encodeURIComponent(target.id)}`, {}, 3_000);
      if (detail.status === expectedStatus) {
        return detail;
      }
      if (detail.status !== "running") {
        throw new Error(`Expected session ${detail.id} to reach ${expectedStatus}, got ${detail.status} (error=${detail.error ?? ""})`);
      }
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out after ${deadlineMs}ms waiting for bot ${botId} turn #${expectedCount} to reach ${expectedStatus}`);
}

test("Real daemon bot completes two turns with context carryover and survives reload without deadlocking", async ({
  daemon,
  open,
  page,
}) => {
  test.setTimeout(45_000);
  const provider = await startLocalProvider();
  const nonce = Date.now().toString(36);
  const profileId = `local-bot-ok-${nonce}`;
  let botId: string | null = null;

  try {
    await daemonJson(daemon, "/api/native-providers", {
      method: "POST",
      body: JSON.stringify({
        id: profileId,
        name: "Local Deterministic Qwen",
        kind: "open_ai_compat",
        base_url: provider.baseUrl,
        default_model: "local-qwen-test",
        local: true,
        enabled: true,
      }),
    });

    const created = await daemonJson<{ ok: boolean; bot: { id: string } }>(daemon, "/api/bots", {
      method: "POST",
      body: JSON.stringify({
        name: `Completion Bot ${nonce}`,
        tagline: "Local completion regression bot",
        harness: profileId,
        model: "local-qwen-test",
        capabilities: [],
      }),
    });
    botId = created.bot.id;

    await open(`/bots?bot=${encodeURIComponent(botId)}`);
    await expect(page.getByTestId("active-bot-name")).toHaveText(`Completion Bot ${nonce}`);

    const input = page.locator(".comp-composer-input");
    await expect(input).toBeVisible();

    // Turn 1: send message and verify completion without deadlock.
    await input.fill("Remember codename ZEBRA-42 and confirm.");
    await page.locator(".comp-send-btn").click();

    const turn1 = await waitForBotSession(daemon, botId, 1, "done", 15_000);
    expect(turn1.final_reply).toContain("Alpha reply: acknowledged codename ZEBRA-42.");
    await expect(page.locator(".comp-msg-bot")).toContainText("Alpha reply: acknowledged codename ZEBRA-42.", { timeout: 10_000 });
    await expect(page.locator(".comp-send-btn.is-stop")).toHaveCount(0, { timeout: 5_000 });
    await expect(page.getByTestId("bot-job-card")).toHaveCount(0, { timeout: 5_000 });

    // Verify GET /api/computer/sessions/{id} remains immediately responsive after completion.
    const check1 = await daemonJson<{ id: string; status: string }>(
      daemon,
      `/api/computer/sessions/${encodeURIComponent(turn1.id)}`,
      {},
      3_000,
    );
    expect(check1.status).toBe("done");

    // Turn 2: verify second turn receives turn 1's context and completes cleanly.
    await input.fill("What codename did I give you earlier?");
    await page.locator(".comp-send-btn").click();

    const turn2 = await waitForBotSession(daemon, botId, 2, "done", 15_000, [turn1.id]);
    expect(turn2.parent_session_id).toBe(turn1.id);
    expect(turn2.final_reply).toContain("Beta reply: codename was ZEBRA-42 from turn one.");
    await expect(page.locator(".comp-messages")).toContainText("Beta reply: codename was ZEBRA-42 from turn one.", { timeout: 10_000 });
    await expect(page.locator(".comp-send-btn.is-stop")).toHaveCount(0, { timeout: 5_000 });

    expect(provider.requests.length).toBeGreaterThanOrEqual(2);
    const secondPayload = JSON.stringify(provider.requests[1]!.body.messages ?? []);
    expect(secondPayload).toContain("ZEBRA-42");
    expect(secondPayload).toContain("Alpha reply: acknowledged codename ZEBRA-42.");

    // Reload page and confirm both turns and replies persist from the real daemon.
    await page.reload();
    await expect(page.locator(".comp-messages")).toContainText("Remember codename ZEBRA-42 and confirm.", { timeout: 10_000 });
    await expect(page.locator(".comp-messages")).toContainText("Alpha reply: acknowledged codename ZEBRA-42.");
    await expect(page.locator(".comp-messages")).toContainText("What codename did I give you earlier?");
    await expect(page.locator(".comp-messages")).toContainText("Beta reply: codename was ZEBRA-42 from turn one.");

    // A confident reply without any tool calls must never finish an action.
    const before = provider.requests.length;
    await input.fill("Open the calendar and check my meetings");
    await page.locator(".comp-send-btn").click();
    const blocked = await waitForBotSession(daemon, botId, 3, "needs_human", 15_000, [turn1.id, turn2.id]);
    expect(provider.requests.length - before).toBe(2);
    expect(blocked.final_reply).toBe("");
    await expect(page.locator(".comp-handoff-card")).toContainText("No successful action");
    await daemonJson(daemon, `/api/computer/sessions/${blocked.id}/resume`, {
      method: "POST", body: JSON.stringify({ note: "Calendar is now available." }),
    });
    await expect(page.getByTestId("goal-result").last()).toContainText("Goal not verified", { timeout: 10_000 });
    await page.getByRole("button", { name: "Continue with details" }).click();
    await expect(input).toHaveValue(/Check the current state first/);
    expect(provider.requests.length - before).toBe(3);
    expect(JSON.stringify(provider.requests.at(-1)?.body.messages)).toContain("Calendar is now available.");
  } finally {
    if (botId) {
      await daemonJson(daemon, `/api/bots/${encodeURIComponent(botId)}/delete`, { method: "POST", body: "{}" }).catch(() => {});
    }
    await daemonJson(daemon, "/api/native-providers/delete", {
      method: "POST",
      body: JSON.stringify({ id: profileId }),
    }).catch(() => {});
    await provider.close();
  }
});

test("Real daemon bot settles on failed after provider HTTP 503 and recovers on the next turn", async ({
  daemon,
  open,
  page,
}) => {
  test.setTimeout(45_000);
  const provider = await startLocalProvider();
  provider.setMode("503");
  const nonce = Date.now().toString(36);
  const profileId = `local-bot-503-${nonce}`;
  let botId: string | null = null;

  try {
    await daemonJson(daemon, "/api/native-providers", {
      method: "POST",
      body: JSON.stringify({
        id: profileId,
        name: "Local 503 Recovery Qwen",
        kind: "open_ai_compat",
        base_url: provider.baseUrl,
        default_model: "local-qwen-test",
        local: true,
        enabled: true,
      }),
    });

    const created = await daemonJson<{ ok: boolean; bot: { id: string } }>(daemon, "/api/bots", {
      method: "POST",
      body: JSON.stringify({
        name: `Recovery Bot ${nonce}`,
        tagline: "Local 503 recovery regression bot",
        harness: profileId,
        model: "local-qwen-test",
        capabilities: [],
      }),
    });
    botId = created.bot.id;

    await open(`/bots?bot=${encodeURIComponent(botId)}`);
    await expect(page.getByTestId("active-bot-name")).toHaveText(`Recovery Bot ${nonce}`);

    const input = page.locator(".comp-composer-input");
    await expect(input).toBeVisible();

    // Inject HTTP 503: turn must reach failed without deadlocking, and UI must leave "Working".
    await input.fill("Trigger provider 503 failure.");
    await page.locator(".comp-send-btn").click();

    const failedTurn = await waitForBotSession(daemon, botId, 1, "failed", 15_000);
    expect(failedTurn.error ?? "").toContain("503");
    await expect(page.locator(".comp-status-failed")).toBeVisible({ timeout: 10_000 });
    await expect(page.locator(".comp-send-btn.is-stop")).toHaveCount(0, { timeout: 5_000 });
    await expect(page.getByTestId("bot-job-card")).toHaveCount(0, { timeout: 5_000 });
    await expect(page.locator(".comp-messages").getByText(/^Working/)).toHaveCount(0);

    // Recover provider and send a new message: turn must reach done cleanly.
    provider.setMode("ok");
    await input.fill("Verify recovery after outage.");
    await page.locator(".comp-send-btn").click();

    const okTurn = await waitForBotSession(daemon, botId, 2, "done", 15_000, [failedTurn.id]);
    expect(okTurn.final_reply).toContain("Gamma reply: recovered cleanly after 503 outage.");
    await expect(page.locator(".comp-messages")).toContainText("Gamma reply: recovered cleanly after 503 outage.", { timeout: 10_000 });
    await expect(page.locator(".comp-send-btn.is-stop")).toHaveCount(0, { timeout: 5_000 });
  } finally {
    if (botId) {
      await daemonJson(daemon, `/api/bots/${encodeURIComponent(botId)}/delete`, { method: "POST", body: "{}" }).catch(() => {});
    }
    await daemonJson(daemon, "/api/native-providers/delete", {
      method: "POST",
      body: JSON.stringify({ id: profileId }),
    }).catch(() => {});
    await provider.close();
  }
});
