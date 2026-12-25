import { expect, test } from "./fixtures";

test("local chat settings persist and a missing model cannot fall through to a provider", async ({ open, page, daemon }) => {
  test.skip(!!process.env.SHOTS, "Uses isolated settings");
  const headers = { authorization: "Bearer " + daemon.token, "content-type": "application/json" };
  const url = daemon.url + "/api/computer/settings";
  const before = (await (await fetch(url, { headers })).json()).settings;
  await page.route("**/api/native-providers?*", route => route.fulfill({ json: {
    providers: [{ id: "ollama", local_models: [{ id: "missing-fixture:3b", name: "missing-fixture:3b", default: true }] }],
  } }));
  try {
    await open("/settings?tab=computer");
    await page.getByLabel("Chat routing").selectOption("local");
    await page.getByLabel("Ollama model").selectOption("missing-fixture:3b");
    await Promise.all([
      page.waitForResponse(r => r.url() === url && r.request().method() === "POST"),
      page.getByTestId("computer-settings-save").click(),
    ]);
    await page.reload();
    await expect(page.getByLabel("Chat routing")).toHaveValue("local");
    await expect(page.getByLabel("Ollama model")).toHaveValue("missing-fixture:3b");
    const start = await fetch(daemon.url + "/api/computer/sessions", {
      method: "POST", headers, body: JSON.stringify({ task: "Tell me about tides.", bot_id: "taskmaster-pa" }),
    });
    expect(start.ok).toBe(true);
    const { id } = await start.json();
    await expect.poll(async () => {
      const state = await fetch(daemon.url + "/api/computer/sessions/" + id, { headers });
      return (await state.json()).error;
    }).toContain("No provider was called");
  } finally {
    await fetch(url, { method: "POST", headers, body: JSON.stringify(before) });
  }
});

test("local Llama replies visibly stream before the final message", async ({ open, page, daemon }) => {
  test.skip(!process.env.TM_TEST_OLLAMA || !!process.env.SHOTS, "Opt in with a local llama3.2:3b installation");
  const headers = { authorization: "Bearer " + daemon.token, "content-type": "application/json" };
  const url = daemon.url + "/api/computer/settings";
  const before = (await (await fetch(url, { headers })).json()).settings;
  try {
    await fetch(url, { method: "POST", headers, body: JSON.stringify({
      ...before, fast_chat_enabled: true, fast_chat_model: "llama3.2:3b", fast_chat_fallback: false,
    }) });
    await open("/bots?bot=taskmaster-pa");
    await page.getByLabel("Bot message").fill("Explain in eight sentences why the sky is blue. Include a simple analogy.");
    const start = Date.now();
    const [response] = await Promise.all([
      page.waitForResponse(r => r.url().endsWith("/api/computer/sessions") && r.request().method() === "POST"),
      page.getByRole("button", { name: "Send message" }).click(),
    ]);
    const { id } = await response.json();
    const stream = page.getByTestId("comp-live-stream").last();
    await expect(stream).toBeVisible({ timeout: 15000 });
    const partial = (await stream.innerText()).trim();
    const first = Date.now() - start;
    const read = async () => (await fetch(daemon.url + "/api/computer/sessions/" + id, { headers })).json();
    await expect.poll(async () => (await read()).status, { timeout: 15000 }).toBe("done");
    const finished = await read();
    expect(finished.model).toBe("ollama/llama3.2:3b");
    expect(finished.final_reply.length).toBeGreaterThan(partial.length);
    await expect(stream).toHaveCount(0);
    console.log("Chat first visible ms", first, "completion observed ms", Date.now() - start);
  } finally {
    await fetch(url, { method: "POST", headers, body: JSON.stringify(before) });
  }
});
