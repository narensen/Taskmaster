import { expect, test, type Page } from "./fixtures";

const session = (id: string, over: Record<string, unknown> = {}) => ({
  id, bot_id: "taskmaster-pa", bot_name: "Taskmaster", task: `Question ${id}`, origin: "user", harness: "claude", model: "m", status: "done",
  created_at: Math.floor(Date.now() / 1000) - 600, parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null,
  final_reply: Array.from({ length: 14 }, (_, i) => `Paragraph ${i} of ${id}, long enough to be a line of its own.`).join("\n\n"),
  stream_text: "", error: null, limit: null, verification: null, notices: [], ...over,
});

async function longRoom(page: Page) {
  const all = ["a", "b", "c", "d", "e"].map((id, i) => session(id, { created_at: Math.floor(Date.now() / 1000) - 600 + i }));
  await page.route("**/api/computer/sessions/*/stream*", (r) => r.fulfill({ contentType: "text/event-stream", body: ": wait\n\n" }));
  await page.route(/\/api\/computer\/sessions\/[a-e]$/, (r) => r.fulfill({ json: all.find((s) => r.request().url().endsWith(`/${s.id}`)) }));
  await page.route("**/api/computer/sessions", (r) => r.fulfill({ json: { sessions: all.map((s) => ({ ...s, agent_count: 0, step_count: 0 })) } }));
}
const place = (page: Page) => page.locator(".tm-room-scroll").evaluate((el) => ({ top: Math.round(el.scrollTop), left: Math.round(el.scrollHeight - el.clientHeight - el.scrollTop) }));
/** Makes the last turn taller the way a growing reply does. */
const grow = (page: Page, px: number) => page.locator(".tm-room-scroll > .tm-room-column").evaluate((el, h) => {
  const more = document.createElement("div");
  more.style.cssText = `height:${h}px;flex:none`;
  el.append(more);
}, px);

test("a small step up from the end stays where it is while the reply grows", async ({ openFixture, page }) => {
  await longRoom(page);
  await openFixture("/");
  await expect(page.locator("[data-session-id=e]")).toBeVisible();
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);
  await page.waitForTimeout(800);

  await grow(page, 120);
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);

  await page.locator(".tm-room-scroll").hover();
  await page.mouse.wheel(0, -30);
  await expect.poll(async () => (await place(page)).left).toBe(30);
  const { top } = await place(page);
  for (let i = 0; i < 4; i++) {
    await grow(page, 40);
    await page.waitForTimeout(60);
  }
  expect((await place(page)).top).toBe(top);

  await page.mouse.wheel(0, 4000);
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);
  await grow(page, 90);
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);
});

test("going up through a long conversation never moves the text by itself", async ({ openFixture, page }) => {
  await longRoom(page);
  await openFixture("/");
  await expect(page.locator("[data-session-id=e]")).toBeVisible();
  await page.waitForTimeout(800);
  await page.locator(".tm-room-scroll").hover();
  const height = await page.locator(".tm-room-scroll").evaluate((el) => el.scrollHeight);
  const seen: number[] = [];
  for (let i = 0; i < 12; i++) {
    const before = (await place(page)).top;
    await page.mouse.wheel(0, -100);
    await expect.poll(async () => (await place(page)).top).not.toBe(before);
    await page.waitForTimeout(40);
    seen.push(before - (await place(page)).top);
  }
  expect(seen).toEqual(seen.map(() => 100));
  expect(await page.locator(".tm-room-scroll").evaluate((el) => el.scrollHeight)).toBe(height);
});

test("a dropdown works with the keyboard, stays in the window and closes on Escape", async ({ openFixture, page }) => {
  await page.setViewportSize({ width: 1100, height: 520 });
  await openFixture("/settings/memory");
  const group = page.locator("#tm-memory-new-cat");
  await group.focus();
  const first = await group.getAttribute("data-value");
  await page.keyboard.press("Enter");
  const list = page.getByRole("listbox");
  await expect(list).toBeVisible();
  const box = (await page.locator(".tm-pick-list").boundingBox())!;
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(box.y + box.height).toBeLessThanOrEqual(520);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);
  await expect(group).toBeFocused();
  await expect(group).toHaveAttribute("data-value", first!);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(group).not.toHaveAttribute("data-value", first!);
  // The label around it must not open it again.
  await expect(list).toHaveCount(0);
});

test("hints are the app's own, also above the conversation window", async ({ openFixture, page }) => {
  await openFixture("/");
  await page.getByTestId("rail-new-bot-btn").hover();
  const tip = page.locator(".tm-tip");
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText("New bot");
  await page.getByTestId("rail-palette-btn").hover();
  await expect(tip).toContainText("Jump to");
  await page.mouse.move(600, 500);
  await expect(tip).toBeHidden();

  await page.getByTestId("talk-btn").click();
  const end = page.getByRole("button", { name: "End conversation" });
  await end.hover();
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText("End conversation");
  const [a, b] = [(await tip.boundingBox())!, (await end.boundingBox())!];
  expect(a.y).toBeGreaterThan(b.y + b.height);
  expect(a.x + a.width).toBeLessThanOrEqual(page.viewportSize()!.width);
  expect(await page.locator("[title]:not(iframe)").count()).toBe(0);
});

test("files are chosen in the app's own window and attached", async ({ openFixture, page }) => {
  const now = Math.floor(Date.now() / 1000);
  const file = (path: string, size: number, age: number) => ({ name: path.split("/").pop()!, path, dir: false, size, modified: now - age });
  const folders: Record<string, unknown> = {
    "recent:": { path: "", parent: null, entries: [file("/home/alex/Documents/plan.pdf", 52_000, 60)] },
    "/home/alex/Documents": {
      path: "/home/alex/Documents", parent: "/home/alex",
      entries: [
        { name: "Trips", path: "/home/alex/Documents/Trips", dir: true, size: 0, modified: now },
        file("/home/alex/Documents/plan.pdf", 52_000, 60), file("/home/alex/Documents/budget.xlsx", 9_100, 90_000), file("/home/alex/Documents/film.mp4", 900_000_000, 200_000),
      ],
    },
    "/home/alex/Documents/Trips": { path: "/home/alex/Documents/Trips", parent: "/home/alex/Documents", entries: [] },
  };
  const places = [{ id: "home", name: "Home", path: "/home/alex" }, { id: "documents", name: "Documents", path: "/home/alex/Documents" }];
  await page.route("**/api/computer/browse?*", (r) => {
    const at = folders[new URL(r.request().url()).searchParams.get("path") ?? ""];
    return at ? r.fulfill({ json: { home: "/home/alex", places, cut: false, ...at } }) : r.fulfill({ status: 400, json: { error: "This folder isn’t there any more." } });
  });
  await page.route("**/api/computer/browse/thumb*", (r) => r.fulfill({ status: 404, json: { error: "no picture" } }));
  const picked: string[] = [];
  await page.route("**/api/computer/files/pick", (r) => {
    const { path } = r.request().postDataJSON() as { path: string };
    picked.push(path);
    return r.fulfill({ json: { id: path, filename: path.split("/").pop(), kind: "upload", title: "x", created_at: now, bytes: 1 } });
  });

  await openFixture("/");
  await page.getByRole("button", { name: "Attach file" }).click();
  const win = page.getByTestId("file-picker");
  await expect(win.getByTestId("file-picker-file")).toHaveText([/plan\.pdf/]);
  await win.getByRole("button", { name: "Documents" }).click();
  await expect(win.getByTestId("file-picker-folder")).toHaveText(["Trips"]);
  await expect(win.getByTestId("file-picker-file")).toHaveText([/plan\.pdf/, /budget\.xlsx/, /film\.mp4.*Too large/s]);
  await expect(win.getByTestId("file-picker-file").nth(2)).toBeDisabled();

  await win.getByTestId("file-picker-folder").click();
  await expect(win).toContainText("This folder is empty.");
  await page.keyboard.press("Backspace");
  await win.getByLabel("Find a file here").fill("bud");
  await expect(win.getByTestId("file-picker-file")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await win.getByLabel("Find a file here").fill("");
  await win.getByTestId("file-picker-file").first().click();
  await expect(win.getByTestId("file-picker-take")).toHaveText("Attach 2 files");
  await win.getByTestId("file-picker-take").click();
  await expect(win).toHaveCount(0);
  await expect(page.locator(".tm-attached-item")).toHaveText(["budget.xlsx", "plan.pdf"]);
  expect(picked).toEqual(["/home/alex/Documents/budget.xlsx", "/home/alex/Documents/plan.pdf"]);

  // It opens again where it was, and Escape closes it without choosing.
  await page.getByRole("button", { name: "Attach file" }).click();
  await expect(win.getByTestId("file-picker-file")).toHaveCount(3);
  await page.keyboard.press("Escape");
  await expect(win).toHaveCount(0);
  await expect(page.getByTestId("composer-input")).toBeFocused();
});

test("words appear while they are still being said, and quiet is never sent", async ({ openFixture, page }) => {
  await page.route("**/api/voice/status", (r) => r.fulfill({ json: { voice: { ready: true, stt_engine: "cohere-transcribe", engine: "cohere-transcribe", models: [], models_dir: "", ffmpeg: true, install: { state: "ready" } } } }));
  await page.route("**/api/voice/warm", (r) => r.fulfill({ json: { model: null } }));
  const pieces: number[] = [];
  await page.route("**/api/computer/voice/transcribe", (r) => {
    pieces.push((r.request().postDataJSON().audio_base64.length * 0.75 - 44) / 32000);
    return r.fulfill({ json: { ok: true, text: `Heard ${pieces.length} times`, engine: "cohere-transcribe", cloud_fallback: false, stt_ms: 30, fallback: null } });
  });
  await page.addInitScript(() => {
    // Two seconds of quiet, then four of something with the pitch and the swell of a voice.
    navigator.mediaDevices.getUserMedia = async () => {
      const ctx = new AudioContext();
      const buf = ctx.createBuffer(1, ctx.sampleRate * 6, ctx.sampleRate);
      const wave = buf.getChannelData(0);
      let phase = 0;
      for (let i = ctx.sampleRate * 2; i < wave.length; i++) {
        const t = i / ctx.sampleRate;
        phase += (2 * Math.PI * (135 + 35 * Math.sin(t * 7))) / ctx.sampleRate;
        for (let h = 1; h < 14; h++) wave[i]! += (Math.sin(phase * h) * 0.22 * (0.35 + 0.65 * Math.abs(Math.sin(t * 13)))) / h;
      }
      const node = ctx.createBufferSource();
      node.buffer = buf;
      const out = ctx.createMediaStreamDestination();
      node.connect(out);
      node.start();
      (window as unknown as { __began: number }).__began = performance.now();
      return out.stream;
    };
  });
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  await expect(page.locator(".tm-talk-heard")).toHaveText(/Heard \d+ times/, { timeout: 8000 });
  // It is still being said: it goes on until six seconds.
  expect(await page.evaluate(() => performance.now() - (window as unknown as { __began: number }).__began)).toBeLessThan(5500);
  await expect(page.getByTestId("talk-view")).toHaveAttribute("data-mood", "listening");
  await expect.poll(() => pieces.length).toBeGreaterThan(2);
  expect(pieces[0]!).toBeLessThan(2);
  expect(Math.max(...pieces)).toBeGreaterThan(pieces[0]!);
});
