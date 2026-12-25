import { expect, test } from "./fixtures";

test("the local inbox is reachable from Home and reads the daemon", async ({ page, open }) => {
  await open("/bots");
  const response = page.waitForResponse(r => r.url().includes("/api/inbox/bots?offset=0"));
  await page.getByRole("navigation", { name: "Workspace" }).getByRole("link", { name: "Inbox" }).click();
  expect((await response).status()).toBe(200);
  await expect(page.getByRole("heading", { name: "Recent watch scans" })).toBeVisible();
});

test("Inbox recovers, shows quiet watches, and reviews the full current draft before sending", async ({ page, open }) => {
  const now = Math.floor(Date.now() / 1000);
  const bots = [{ id: "scout", name: "Scout" }, { id: "editor", name: "Editor" }];
  const draft = { id: "reply", bot_id: "editor", kind: "draft", status: "open", created_at: now - 180,
    prompt: "Thanks for the notes. I’ll add the reading list to Friday’s update.",
    payload: { server: "Mail", tool: "Reply", preview: "Thanks for the notes.",
      arguments: { to: "alex@example.com", body: "Thanks for the notes. I’ll add the reading list to Friday’s update." } } };
  const question = { id: "which", bot_id: "scout", kind: "question", created_at: now - 660, status: "open",
    prompt: "Which newsletters should I include in your morning briefing?", options: ["All", "Design only"], payload: {} };
  const watch_runs = [{ id: "w1", routine_id: "Design notes", bot_id: "scout", outcome: "silent", ended_at: now - 900, scanned: 12, new_items: 0, kept_alert: 0, kept_digest: 0, model_scored: 0 },
    { id: "w2", routine_id: "Reading list", bot_id: "editor", outcome: "digest", ended_at: now - 3600, scanned: 24, new_items: 3, kept_alert: 0, kept_digest: 3, model_scored: 5 }];
  let fail = true;
  let sends = 0;
  await page.route("**/api/inbox/bots?*", route => fail ? route.fulfill({status: 503, json: {error: "internal"}})
    : route.fulfill({json: { bots, cards: [draft, question], open_count: 2, watch_runs }}));
  await page.route("**/api/bots/editor/cards?status=open", route => route.fulfill({json: {cards: [draft]}}));
  await page.route("**/api/bots/editor/cards/reply/send", route => {
    sends++;
    expect(route.request().postDataJSON().reviewed_payload).toEqual(draft.payload);
    return route.fulfill({json: {ok: true}});
  });
  await open("/inbox");
  await expect(page.getByRole("alert")).toContainText("Couldn’t refresh bot requests");
  fail = false;
  await page.getByRole("button", {name: "Try again"}).click();
  await expect(page.getByText(/No alert · 12 checked/)).toBeVisible();
  await expect(page.getByText(question.prompt)).toBeVisible();
  const capture = async (view: string) => {
    if (!process.env.INBOX_SHOTS) return;
    for (const [prefix, width, height] of [["d", 1440, 900], ["m", 390, 844]] as const) {
      await page.setViewportSize({ width, height });
      await page.screenshot({ path: `${process.env.INBOX_SHOTS}/${prefix}-${view}.png`, animations: "disabled" });
    }
  };
  await capture("inbox");
  await page.getByText(/Digest · 24 checked/).click();
  await expect(page.getByText(/3 for the digest/)).toBeVisible();
  await page.setViewportSize({width: 320, height: 680});
  await page.getByRole("link", {name: /Editor · Review draft/}).click();
  await expect(page.getByText("alex@example.com", {exact: false})).toBeVisible();
  await expect(page.getByText(draft.prompt, {exact: true})).toBeVisible();
  await capture("draft");
  await page.setViewportSize({width: 320, height: 680});
  expect(sends).toBe(0);
  expect(await page.locator(".page.inbox").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.getByRole("button", {name: "Send", exact: true}).click();
  await expect(page.getByText("Draft sent.")).toBeVisible();
  expect(sends).toBe(1);
});

test("a failed draft edit keeps the full message and leaves delivery explicit", async ({ open, page }) => {
  let body = "A".repeat(900) + " end";
  let attempts = 0;
  const card = () => ({ id: "a", bot_id: "b", status: "open", kind: "draft", prompt: "short preview",
    payload: { preview: "short preview", arguments: { to: "reader@example.com", body } } });
  await page.route("**/api/bots/b/cards?status=open", route => route.fulfill({ json: { cards: [card()] } }));
  await page.route("**/api/bots/b/cards/a/answer", route => {
    if (++attempts === 1) return route.fulfill({ status: 503, json: { error: "internal detail" } });
    body = route.request().postDataJSON().text;
    return route.fulfill({ json: { ok: true, card: card() } });
  });
  await open("/inbox?bot=b&card=a");
  await page.getByRole("button", {name: "Edit", exact: true}).click();
  const edit = page.getByLabel("Draft message");
  await expect(edit).toHaveValue(body);
  await edit.fill("Revised message");
  await page.getByRole("button", {name: "Save edit"}).click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t save");
  await expect(edit).toHaveValue("Revised message");
  await page.getByRole("button", {name: "Save edit"}).click();
  await expect(page.getByText("Revised message", {exact: true})).toBeVisible();
  await expect(page.getByRole("button", {name: "Send", exact: true})).toBeEnabled();
});
