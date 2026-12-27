import { test, expect } from "./fixtures";

// The provider menu is positioned by the popover library. An opacity fade must not
// move it, and each of the five roles can be chosen on a fresh install.

const ROLES = ["Master", "Mid", "Worker", "Reviewer", "Verifier"] as const;

test("provider menus stay put, and each role can be chosen", async ({ openFixture, page, daemon }) => {
  test.setTimeout(60_000);
  await openFixture("/studio/settings");
  for (const role of ROLES) {
    const trigger = page.getByRole("button", { name: new RegExp(`^${role} provider`) });
    await trigger.scrollIntoViewIfNeeded();
    const before = await trigger.boundingBox();
    await trigger.click();
    const pop = page.locator(".prov-pop").last();
    await expect(pop).toBeVisible();
    const first = await pop.boundingBox();
    await page.waitForTimeout(80);
    const second = await pop.boundingBox();
    const after = await trigger.boundingBox();
    expect(first, `${role} menu`).not.toBeNull();
    expect(second).not.toBeNull();
    expect(Math.abs(first!.x - second!.x)).toBeLessThan(2);
    expect(Math.abs(first!.y - second!.y)).toBeLessThan(2);
    expect(Math.abs((before?.y ?? 0) - (after?.y ?? 0))).toBeLessThan(2);
    await pop.getByRole("listbox", { name: "Providers" }).getByRole("option", { name: /Grok/ }).click();
    await pop.getByRole("option", { name: /Provider default/ }).click();
    await expect(pop).toBeHidden();
  }
  const settings = await (await fetch(`${daemon.fixture!.url}/api/settings`, { headers: { authorization: `Bearer ${daemon.fixture!.token}` } })).json();
  expect(settings.roles).toMatchObject({ master: "grok", mid: "grok", worker: "grok", reviewer: "grok", verifier: "grok" });
});

test("composer model pills align horizontally, hold steady height, and resist diagonal hover flicker", async ({ openFixture, page }) => {
  test.setTimeout(60_000);
  const providers = [
    {
      id: "claude",
      name: "Claude Code",
      installed: true,
      install: "",
      login: "",
      error: null,
      models: [
        { id: "claude-sonnet-4-5", name: "Claude Sonnet 4.5", default: true },
        { id: "claude-opus-4-5", name: "Claude Opus 4.5", default: false },
        { id: "claude-haiku-4-5", name: "Claude Haiku 4.5", default: false },
        { id: "claude-3-7", name: "Claude 3.7", default: false },
      ],
    },
    {
      id: "codex",
      name: "Codex",
      installed: true,
      install: "",
      login: "",
      error: null,
      models: [
        { id: "gpt-5.2-codex", name: "GPT-5.2 Codex", default: true },
        { id: "gpt-5.1-codex-mini", name: "GPT-5.1 Codex Mini", default: false },
      ],
    },
    {
      id: "grok",
      name: "Grok",
      installed: true,
      install: "",
      login: "",
      error: null,
      models: [{ id: "grok-4", name: "Grok 4", default: true }],
    },
  ];
  await page.route("**/api/providers*", (route) => route.fulfill({ json: { providers } }));
  await page.route("**/api/settings*", async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    const res = await route.fetch();
    const body = await res.json();
    await route.fulfill({
      response: res,
      json: {
        ...body,
        roles: { master: "claude", mid: "claude", worker: "codex", reviewer: "grok", verifier: "grok" },
        models: { master: "claude-sonnet-4-5", worker: "gpt-5.2-codex" },
      },
    });
  });

  await openFixture("/runs/new");
  // Default Auto mode shows one borderless Logo+Model dropdown and hides Master/Workers split until explicit Swarm mode is chosen.
  const modePicker = page.getByTestId("mode-picker");
  await expect(modePicker).toBeVisible();
  await expect(page.getByTestId("agent-model-picker")).toBeVisible();
  await expect(page.getByTestId("master-model-picker")).toHaveCount(0);
  const readLayout = () => page.evaluate(() => {
    const modeEl = document.querySelector('[data-testid="mode-picker"]');
    const modelEl = document.querySelector('[data-testid="agent-model-picker"]');
    if (!modeEl || !modelEl) return null;
    const mStyle = getComputedStyle(modelEl);
    const modeStyle = getComputedStyle(modeEl);
    const mr = modeEl.getBoundingClientRect();
    const ar = modelEl.getBoundingClientRect();
    const overlapX = Math.min(mr.right, ar.right) - Math.max(mr.left, ar.left);
    const overlapY = Math.min(mr.bottom, ar.bottom) - Math.max(mr.top, ar.top);
    return {
      hasLogo: !!modelEl.querySelector("svg"),
      modelBorder: mStyle.borderTopWidth,
      modeBorder: modeStyle.borderTopWidth,
      overlaps: overlapX > 0 && overlapY > 0,
    };
  });
  // The styles of a screen that loads on demand arrive with it, and may be a moment later.
  await expect.poll(readLayout).toEqual({
    hasLogo: true,
    modelBorder: "0px",
    modeBorder: "0px",
    overlaps: false,
  });
  await modePicker.click();
  await expect(page.getByTestId("mode-menu")).toBeVisible();
  await page.getByTestId("mode-code").click();
  const master = page.getByTestId("master-model-picker");
  await expect(master.locator(".prov-pill-name")).toBeVisible();

  const boxes = await master.evaluate((el) => {
    const p = el.querySelector(".prov-pill-prefix")?.getBoundingClientRect();
    const n = el.querySelector(".prov-pill-name")?.getBoundingClientRect();
    return p && n
      ? {
          prefix: { x: p.x, y: p.y, width: p.width, height: p.height },
          name: { x: n.x, y: n.y, width: n.width, height: n.height },
        }
      : null;
  });
  expect(boxes).not.toBeNull();
  expect(Math.abs(boxes!.prefix.y - boxes!.name.y)).toBeLessThan(2);
  expect(boxes!.name.x - (boxes!.prefix.x + boxes!.prefix.width)).toBeGreaterThanOrEqual(3);

  await master.click();
  const pop = page.locator(".prov-pop").last();
  await expect(pop).toBeVisible();
  const firstBox = await pop.boundingBox();

  // Diagonal sweep through Codex toward the model list should not snap away from Claude Code.
  const codexRow = pop.getByRole("listbox", { name: "Providers" }).getByRole("option", { name: /Codex/ });
  const codexBox = await codexRow.boundingBox();
  const modelsBox = await pop.locator(".prov-models").boundingBox();
  await page.mouse.move(codexBox!.x + codexBox!.width - 8, codexBox!.y + codexBox!.height / 2);
  await page.mouse.move(modelsBox!.x + 40, modelsBox!.y + 40);
  await page.waitForTimeout(160);
  await expect(pop.locator(".prov-models")).toHaveAttribute("aria-label", "Claude Code models");

  // Explicit click switches to Grok (1 model vs 4) without jumping the top-anchored popover's height or Y.
  await pop.getByRole("listbox", { name: "Providers" }).getByRole("option", { name: /Grok/ }).click();
  await expect(pop.locator(".prov-models")).toHaveAttribute("aria-label", "Grok models");
  const grokBox = await pop.boundingBox();
  expect(Math.abs(firstBox!.height - grokBox!.height)).toBeLessThan(2);
  expect(Math.abs(firstBox!.y - grokBox!.y)).toBeLessThan(2);

  await pop.getByRole("option", { name: "Grok 4", exact: true }).click();
  await expect(pop).toBeHidden();
  await expect(master).toHaveAttribute("aria-label", /Grok, Grok 4/);

  // WorkersPicker lets you pick specific worker model without exposing manual page/worker counts.
  const workers = page.getByTestId("workers-picker");
  await workers.click();
  const wpop = page.locator(".workers-pop");
  await expect(wpop).toBeVisible();
  await expect(wpop.getByRole("radiogroup", { name: "Parallel workers" })).toHaveCount(0);
  await wpop.getByRole("listbox", { name: "Providers" }).getByRole("option", { name: /Codex/ }).click();
  await wpop.getByRole("option", { name: "GPT-5.1 Codex Mini" }).click();
  await expect(wpop).toBeHidden();
  await expect(workers).toContainText("GPT-5.1 Codex Mini");
});
