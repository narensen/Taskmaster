import { expect, test } from "@playwright/test";
import { resolve } from "node:path";

test("claim a phone, send one task, reconnect, and handle revocation", async ({ page }) => {
  const origin = process.env.CLOUD_TEST_ORIGIN || "https://phone.test";
  if (!process.env.CLOUD_TEST_ORIGIN) {
    await page.route(origin + "/**", (route) => {
      const path = new URL(route.request().url()).pathname.slice(1) || "index.html";
      return route.fulfill({ path: resolve("cloud/dist", path) });
    });
  }
  await page.setViewportSize({ width: 360, height: 780 });
  let claims = 0,
    posts = 0,
    revoked = false,
    offline = false;
  await page.route("https://fixture.supabase.co/**", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.split("/").pop();
    const json = (body: unknown) =>
      route.fulfill({ json: body, headers: { "access-control-allow-origin": "*" } });
    if (path === "token")
      return json({ access_token: "phone-session", refresh_token: "refresh", expires_in: 3600 });
    expect(req.headers().authorization).toBe("Bearer phone-session");
    if (path === "claim_phone_pairing") {
      claims++;
      return json({ ok: true });
    }
    if (path === "tm_machines")
      return json(revoked ? [] : [{ online: true, last_seen_at: new Date(offline ? 0 : Date.now()).toISOString() }]);
    if (path === "tm_cloud_state") return json([{ state_json: { bots: [{ id: "tester", name: "Scout" }] } }]);
    if (path === "tm_commands" && req.method() === "POST") {
      posts++;
      expect(req.postDataJSON()).toMatchObject({
        machine_id: "tm-fixture",
        kind: "computer.start",
        payload_json: { task: "Check fixture", bot_id: "tester" },
      });
      return json([{ id: "one" }]);
    }
    if (path === "tm_commands") return json([{ status: "done", result_json: { id: "job" } }]);
    return json([]);
  });
  const fragment = Buffer.from(
    JSON.stringify({
      url: "https://fixture.supabase.co",
      anonKey: "sb_publishable_test",
      machineId: "tm-fixture",
      machineName: "Laptop",
      email: "phone@example.invalid",
      password: "private-pass",
      code: "one-time",
    }),
  ).toString("base64url");
  await page.goto(origin + "/#pair=" + fragment);
  await expect(page.getByText("Connect to Laptop?")).toBeVisible();
  expect(page.url()).toBe(origin + "/");
  await page.getByText("Connect this phone").click();
  await page.getByText("Scout", { exact: true }).click();
  await page.getByLabel("Task", { exact: true }).fill("Check fixture");
  await page.getByLabel("Send task").click();
  await expect(page.getByText("Task started")).toBeVisible();
  expect(posts).toBe(1);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("private-pass");
  await page.reload();
  await expect(page.getByText("Scout", { exact: true })).toBeVisible();
  expect(claims).toBe(1);
  for (const tab of ["Runs", "Inbox", "Routines", "Bots"]) {
    await page.getByRole("button", { name: tab, exact: true }).click();
    await expect(page.getByRole("heading", { name: tab, exact: true })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  }
  offline = true;
  await page.getByLabel("Refresh").click();
  await expect(page.getByText(/Computer offline/)).toBeVisible();
  await page.getByText("Scout", { exact: true }).click();
  await page.getByLabel("Task", { exact: true }).fill("Wait until online");
  await expect(page.getByLabel("Send task")).toBeDisabled();
  expect(posts).toBe(1);
  revoked = true;
  await page.getByLabel("Refresh").click();
  await expect(page.getByText(/Access was revoked/)).toBeVisible();
  await expect(page.getByText("Scout", { exact: true })).toHaveCount(0);
});
