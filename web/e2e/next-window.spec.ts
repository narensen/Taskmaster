import { expect, test, type Page } from "./fixtures";

/** The desktop shell's window, as Tauri hands it to the page. */
async function desktop(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as { __calls: string[]; __TAURI__: unknown };
    w.__calls = [];
    let max = false;
    const resized: (() => void)[] = [];
    const win = {
      label: "main",
      minimize: async () => void w.__calls.push("minimize"),
      toggleMaximize: async () => { w.__calls.push("maximize"); max = !max; resized.forEach((f) => f()); },
      close: async () => void w.__calls.push("close"),
      startDragging: async () => void w.__calls.push("drag"),
      isMaximized: async () => max,
      onResized: async (f: () => void) => { resized.push(f); return () => undefined; },
    };
    w.__TAURI__ = { core: { invoke: async () => null }, window: { getCurrentWindow: () => win } };
  });
}
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __calls: string[] }).__calls);

test("the desktop window has its buttons in the header, clear of everything else there", async ({ openFixture, page }) => {
  await desktop(page);
  for (const width of [880, 1000, 1360]) {
    await page.setViewportSize({ width, height: 800 });
    for (const path of ["/", "/needs", "/promises", "/settings/engines"]) {
      await openFixture(path);
      const bar = page.getByTestId("window-buttons");
      await expect(bar).toBeVisible();
      await expect(page.locator("header button, header h1, header h2").first()).toBeAttached();
      if (process.env.WINDOW_SHOTS) await page.screenshot({ path: `${process.env.WINDOW_SHOTS}/win-${width}${path.replaceAll("/", "-")}.png` });
      const covered = await page.evaluate(() => {
        const b = document.querySelector(".tm-win")!.getBoundingClientRect();
        return [...document.querySelectorAll("header button, header h1, header h2, header p, header a")]
          .map((el) => ({ el, r: el.getBoundingClientRect() }))
          .filter(({ r }) => r.width > 0 && r.right > b.left && r.left < b.right && r.bottom > b.top && r.top < b.bottom)
          .map(({ el }) => el.outerHTML.slice(0, 80));
      });
      expect(covered, `${path} at ${width}`).toEqual([]);
    }
  }
});

test("the window buttons work, and the header moves the window", async ({ openFixture, page }) => {
  await desktop(page);
  await openFixture("/");
  const bar = page.getByTestId("window-buttons");
  await bar.getByRole("button", { name: "Minimize" }).click();
  await bar.getByRole("button", { name: "Maximize" }).click();
  await bar.getByRole("button", { name: "Restore" }).click();
  await bar.getByRole("button", { name: "Close window" }).click();
  expect(await calls(page)).toEqual(["minimize", "maximize", "maximize", "close"]);
  await page.getByRole("heading", { level: 1 }).first().click();
  expect((await calls(page)).at(-1)).toBe("drag");
  await page.getByTestId("talk-btn").click();
  await expect(page.getByTestId("talk-view").getByTestId("window-buttons")).toBeVisible();
  await page.getByRole("button", { name: "End conversation" }).click();
  expect((await calls(page)).filter((c) => c === "drag")).toHaveLength(1);
});

test("the top edge moves the window at any width, also over the 3D view, and nothing below it does", async ({ openFixture, page }) => {
  await desktop(page);
  for (const width of [900, 1360]) {
    await page.setViewportSize({ width, height: 800 });
    await openFixture("/");
    await expect(page.getByTestId("window-buttons")).toBeVisible();
    // Everywhere along the top that is not a control.
    const free = await page.evaluate(() => {
      const xs: number[] = [];
      for (let x = 12; x < innerWidth - 4; x += 24) if (!document.elementFromPoint(x, 14)?.closest("button, a, input")) xs.push(x);
      return xs;
    });
    expect(free.length).toBeGreaterThan(20);
    for (const x of free.filter((_, i) => i % 5 === 0)) {
      const before = (await calls(page)).length;
      await page.mouse.click(x, 14);
      expect((await calls(page)).slice(before), `${x} of ${width}`).toEqual(["drag"]);
      await page.waitForTimeout(20);
    }
    const before = (await calls(page)).length;
    await page.mouse.click(width - 60, 300);
    expect(await calls(page)).toHaveLength(before);
  }
});

test("a browser tab has no window buttons", async ({ openFixture, page }) => {
  await openFixture("/");
  await expect(page.getByTestId("next-shell")).toBeVisible();
  await expect(page.getByTestId("window-buttons")).toHaveCount(0);
});

test("a broken screen says so, and the rest still works", async ({ openFixture, page }) => {
  const nameless = { id: "x", bot_id: "taskmaster-pa", enabled: true, prompt: "Look at the build", schedule: "daily 09:00", name: null };
  await page.route("**/api/computer/routines", (route) => route.fulfill({ json: { routines: [nameless] } }));
  await openFixture("/promises");
  await expect(page.getByTestId("crash-guard")).toContainText("This screen stopped working");
  await page.getByTestId("rail-settings").click();
  await expect(page.getByTestId("settings-page")).toBeVisible();
  await expect(page.getByTestId("crash-guard")).toHaveCount(0);
});

test("Settings -> Advanced shows desktop drawing mode and offers Restart the window in slow mode", async ({ openFixture, page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __calls: string[]; __TAURI__: unknown };
    w.__calls = [];
    const win = {
      label: "main",
      minimize: async () => undefined,
      toggleMaximize: async () => undefined,
      close: async () => undefined,
      startDragging: async () => undefined,
      isMaximized: async () => false,
      onResized: async () => () => undefined,
    };
    w.__TAURI__ = {
      core: {
        invoke: async (cmd: string) => {
          w.__calls.push(cmd);
          if (cmd === "get_drawing_mode") {
            return { mode: "cpu", is_slow: true, crashes_in_window: 2 };
          }
          if (cmd === "app_version") return "3.0.0";
          return null;
        },
      },
      window: { getCurrentWindow: () => win },
    };
  });

  await openFixture("/settings/advanced");
  await expect(page.getByTestId("advanced-drawing-mode")).toContainText("Drawing: Processor");
  const restartBtn = page.getByTestId("advanced-restart-window-btn");
  await expect(restartBtn).toBeVisible();
  await restartBtn.click();
  expect(await calls(page)).toContain("restart_webview");
});

test("composer draft survives a page reload", async ({ openFixture, page }) => {
  await openFixture("/");
  const input = page.getByTestId("composer-input");
  await expect(input).toBeVisible();
  await input.fill("Keep this draft across a webview crash");
  // Wait past the 300 ms save debounce.
  await page.waitForTimeout(450);
  await page.reload();
  await expect(page.getByTestId("composer-input")).toHaveValue("Keep this draft across a webview crash");
});
