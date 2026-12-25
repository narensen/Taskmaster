import { expect, test } from "./fixtures";

test("a heading that is still arriving does not freeze the page", async ({ openFixture, page }) => {
  const session = {
    id: "live-1", bot_id: "taskmaster-pa", bot_name: "Taskmaster", task: "Tell me", origin: "user", harness: "claude", model: "m", status: "running",
    created_at: Math.floor(Date.now() / 1000), parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null,
    final_reply: "", stream_text: "All done.\n\n## ", error: null, limit: null, verification: null, notices: [],
  };
  await page.route("**/api/computer/sessions/*/stream*", (r) => r.fulfill({ contentType: "text/event-stream", body: ": wait\n\n" }));
  await page.route("**/api/computer/sessions/live-1", (r) => r.fulfill({ json: session }));
  await page.route("**/api/computer/sessions", (r) => r.fulfill({ json: { sessions: [{ ...session, agent_count: 0, step_count: 0 }] } }));
  await openFixture("/");
  await expect(page.getByTestId("live-stream-reply")).toContainText("All done.");
  expect(await page.evaluate(() => 1 + 1)).toBe(2);
});
