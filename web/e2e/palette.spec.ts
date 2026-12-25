import { expect, test } from "./fixtures";

test("Command palette surfaces bots, grouped navigation without redundant hints, and slash modes", async ({ open, page }) => {
  await open("/bots");
  await expect(page.getByRole("button", { name: /^Search/ })).toBeVisible();
  await page.keyboard.press("Control+k");

  const dialog = page.getByRole("dialog", { name: "Command palette" });
  await expect(dialog).toBeVisible();

  // Bots group includes the default Taskmaster bot and opens its chat on select
  const botsGroup = dialog.getByRole("group", { name: "Bots" });
  await expect(botsGroup).toBeVisible();
  await expect(botsGroup.getByRole("option", { name: /Taskmaster/i }).first()).toBeVisible();

  // Commands are cleanly grouped into Go to / Actions — never repeating "Commands" as a meta hint
  const redundantHints = await dialog.locator(".pal-meta").evaluateAll((els) =>
    els.map((el) => el.textContent?.trim() ?? "").filter((t) => t === "Commands" || t === "Go to"),
  );
  expect(redundantHints).toEqual([]);

  // All key destinations are reachable by typing
  const input = dialog.getByRole("combobox");
  await input.fill("Inbox");
  await expect(dialog.getByRole("option", { name: /^Inbox$/ })).toBeVisible();
  await input.fill("Connectors");
  await expect(dialog.getByRole("option", { name: /Connectors/ })).toBeVisible();

  // Typing > or / reveals slash modes including /learn referencing Mistakes (not Errorography)
  await input.fill("/learn");
  await expect(dialog.getByRole("option", { name: /\/learn.*Mistakes/ })).toBeVisible();

  // Navigating to a bot from the palette opens /bots?bot=...
  await input.fill("Taskmaster");
  await dialog.getByRole("option", { name: /Taskmaster/i }).first().click();
  await expect(page).toHaveURL(/\/bots\?bot=/);
});
