import { test, expect, CHOSEN } from "./fixtures";

test("the project destination changes without losing the prompt or its files", async ({ page, openFixture }) => {
  await openFixture("/");
  const text = page.locator(".composer-input");
  await text.fill("Keep the address book on this machine");
  await page.locator(".home-composer input[type=file]").setInputFiles({
    name: "brief.txt", mimeType: "text/plain", buffer: Buffer.from("Display names in a list."),
  });
  await expect(page.getByTestId("gallery-staged-attachments")).toContainText("brief.txt");
  await page.getByTestId("project-mode-this").click();
  await expect(page).toHaveURL(/\/runs\/new$/);
  await expect(text).toHaveText("Keep the address book on this machine");
  await expect(page.getByTestId("staged-attachments")).toContainText("brief.txt");
  await page.getByTestId("project-mode-clone").click();
  await expect(page.getByLabel("Git address")).toBeVisible();
  await page.getByTestId("project-mode-new").click();
  await expect(text).toHaveText("Keep the address book on this machine");
  await expect(page.getByTestId("gallery-staged-attachments")).toContainText("brief.txt");
});

test("the options dialog fits a small phone, scrolls independently and returns focus", async ({ page, openFixture }) => {
  await page.setViewportSize({ width: 320, height: 520 });
  await openFixture("/");
  const heading = page.getByTestId("home-heading");
  await expect(heading).toBeInViewport();
  const options = page.getByRole("button", { name: "Options", exact: true });
  await options.click();
  const dialog = page.getByRole("dialog", { name: "Models & options" });
  const done = dialog.getByRole("button", { name: "Done", exact: true });
  await expect(done).toBeInViewport({ ratio: 1 });
  await expect(dialog.getByRole("button", { name: "Close options" })).toBeFocused();
  await dialog.getByTestId("workspace-picker").click();
  await expect(page.getByTestId("workspace-hold-checkbox")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await dialog.getByTestId("doctor-pill").click();
  await expect(dialog.getByTestId("doctor-drawer")).toBeVisible();
  await expect(done).toBeInViewport({ ratio: 1 });
  for (const element of [page.locator(".start-page"), dialog, dialog.locator(".start-options-body")]) {
    expect(await element.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  }
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(options).toBeFocused();
});

test("a slow provider check and repeated Enter send one request and retain a failed draft", async ({ page, open }) => {
  const settings = { roles: CHOSEN, project: "/work/shop" };
  await page.route("**/api/settings", (route) => route.fulfill({ json: settings }));
  let selected = false;
  let release!: () => void;
  const ready = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/providers*", async (route) => {
    if (new URL(route.request().url()).searchParams.get("harness") === "grok") selected = true;
    await ready;
    await route.fulfill({ json: { providers: [{ id: "grok", name: "Grok", installed: true, models: [] }] } });
  });
  const requests: unknown[] = [];
  await page.route("**/api/runs", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    requests.push(route.request().postDataJSON());
    await route.fulfill({ status: 503, json: { error: "backend detail for logs" } });
  });
  await open("/runs/new");
  await expect(page.getByTestId("project-mode-this")).toHaveText("In shop");
  const text = page.locator(".composer-input");
  await text.fill("Make a catalog");
  await text.press("Enter");
  await page.keyboard.press("Enter");
  await expect.poll(() => selected).toBe(true);
  release();
  await expect(page.getByRole("alert")).toContainText("Couldn’t start");
  await expect(page.getByRole("alert")).not.toContainText("backend detail");
  await expect(text).toHaveText("Make a catalog");
  expect(requests).toHaveLength(1);
  expect(requests[0]).toMatchObject({ prompt: "Make a catalog", roles: CHOSEN });
});

test("empty and failed model checks offer setup or retry while the draft stays put", async ({ page, open }) => {
  let offline = true;
  await page.route("**/api/providers*", (route) => offline
    ? route.fulfill({ status: 503, json: { error: "backend detail for logs" } })
    : route.fulfill({ json: { providers: [] } }));
  await open("/");
  const input = page.locator(".composer-input");
  await input.fill("Build a guest list");
  const problem = page.getByRole("alert").filter({ hasText: "Couldn’t load models" });
  await expect(problem).toBeVisible();
  offline = false;
  await problem.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByTestId("provider-setup")).toBeVisible();
  await expect(input).toHaveText("Build a guest list");
});

test("the start flow and bot directory keep neutral surfaces and bare status text in dark mode", async ({ page, openFixture }) => {
  const check = async () => {
    const issues = await page.evaluate(() => {
      const problems = new Set<string>();
      const surfaces = ".start-page *, .start-options *, .bot-directory *, .side *, .titlebar *";
      for (const el of document.querySelectorAll(surfaces)) {
        if (!el.getClientRects().length) continue;
        const style = getComputedStyle(el);
        for (const prop of ["color", "backgroundColor", "borderTopColor"] as const) {
          if (prop === "borderTopColor" && parseFloat(style.borderTopWidth) === 0) continue;
          const rgb = style[prop].match(/^rgba?\((\d+), (\d+), (\d+)/);
          if (rgb && (rgb[1] !== rgb[2] || rgb[2] !== rgb[3])) {
            problems.add(`${el.getAttribute("class") || el.tagName} ${prop} ${style[prop]}`);
          }
        }
        if (el.matches(".start-state,.bot-directory-activity") &&
          (style.backgroundColor !== "rgba(0, 0, 0, 0)" || style.borderTopWidth !== "0px")) {
          problems.add("Boxed status");
        }
      }
      return [...problems];
    });
    expect(issues).toEqual([]);
  };
  await openFixture("/");
  await expect(page.locator(".shell.theme-dark")).toBeVisible();
  await page.getByTestId("gallery-options-btn").click();
  await expect(page.getByTestId("doctor-pill")).toBeVisible();
  await check();
  await openFixture("/bots");
  await expect(page.getByTestId("chat-bot-taskmaster-pa")).toBeVisible();
  await check();
});
