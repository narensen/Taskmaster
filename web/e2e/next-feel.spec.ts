import { expect, test, type Page } from "./fixtures";

const session = (id: string, over: Record<string, unknown> = {}) => ({
  id, bot_id: "taskmaster-pa", bot_name: "Taskmaster", task: `Question ${id}`, origin: "user", harness: "claude", model: "m", status: "done",
  created_at: Math.floor(Date.now() / 1000) - 600, parent_session_id: null, agents: [], steps: [], handoff: null, latest_screen: null,
  final_reply: Array.from({ length: 14 }, (_, i) => `Paragraph ${i} of ${id}, long enough to be a line of its own.`).join("\n\n"),
  stream_text: "", error: null, limit: null, verification: null, notices: [], ...over,
});

async function longRoom(page: Page, ids = ["a", "b", "c", "d", "e"]) {
  const all = ids.map((id, i) => session(id, { created_at: Math.floor(Date.now() / 1000) - 600 + i }));
  await page.route("**/api/computer/sessions/*/stream*", (r) => r.fulfill({ contentType: "text/event-stream", body: ": wait\n\n" }));
  await page.route(/\/api\/computer\/sessions\/[a-z]$/, (r) => r.fulfill({ json: all.find((s) => r.request().url().endsWith(`/${s.id}`)) }));
  await page.route("**/api/computer/sessions/batch", (r) => {
    const { ids } = r.request().postDataJSON() as { ids: string[] };
    return r.fulfill({ json: { sessions: all.filter((s) => ids.includes(s.id)) } });
  });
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

test("a long room opens at its end, and the turns above it follow without moving the text", async ({ openFixture, page }) => {
  await longRoom(page, [..."abcdefghijklmn"]);
  await openFixture("/");
  await expect(page.locator("[data-session-id=n]")).toBeVisible();
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);
  await expect(page.locator("[data-session-id]")).toHaveCount(14);
  await expect.poll(async () => (await place(page)).left).toBeLessThanOrEqual(1);

  // Someone who moves up at once gets the rest at once, and stays where they went.
  await page.locator('[data-testid="rail-needs"]').click();
  await expect(page.getByTestId("needs-page")).toBeVisible();
  await page.locator(".tm-brand").click();
  await expect(page.locator("[data-session-id=n]")).toBeVisible();
  await page.locator(".tm-room-scroll").hover();
  await page.mouse.wheel(0, -200);
  await expect(page.locator("[data-session-id]")).toHaveCount(14);
  await expect.poll(async () => (await place(page)).left).toBeGreaterThan(150);
  const { left } = await place(page);
  await page.waitForTimeout(700);
  expect(Math.abs((await place(page)).left - left)).toBeLessThanOrEqual(2);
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
  await expect(tip).toContainText("Find anything");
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
  await expect(page.locator(".tm-file-name")).toHaveText(["budget.xlsx", "plan.pdf"]);
  await expect.poll(() => picked).toEqual(["/home/alex/Documents/budget.xlsx", "/home/alex/Documents/plan.pdf"]);

  // It opens again where it was, and Escape closes it without choosing.
  await page.getByRole("button", { name: "Attach file" }).click();
  await expect(win.getByTestId("file-picker-file")).toHaveCount(3);
  await page.keyboard.press("Escape");
  await expect(win).toHaveCount(0);
  await expect(page.getByTestId("composer-input")).toBeFocused();
});

test("a dropped file is seen arriving, the message waits for it, and it stands in the message", async ({ openFixture, page }) => {
  await longRoom(page, ["a"]);
  let arrive = () => {};
  const there = new Promise<void>((done) => { arrive = done; });
  let tries = 0;
  await page.route("**/api/computer/files", async (r) => {
    const { name } = r.request().postDataJSON() as { name: string };
    if (name === "notes.txt" && ++tries === 1) return r.fulfill({ status: 500, json: { error: "The disk is full." } });
    if (name === "plan.pdf") await there;
    return r.fulfill({ json: { id: `doc-${name}`, filename: name, kind: "file", title: name, size_bytes: 2048, created_at: 1 } });
  });
  const sent: string[][] = [];
  await page.route("**/api/computer/sessions", (r) => {
    if (r.request().method() !== "POST") return r.fallback();
    sent.push(r.request().postDataJSON().attachments);
    return new Promise<void>((done) => setTimeout(() => done(r.fulfill({ status: 400, json: { error: "Not now." } })), 900));
  });
  await openFixture("/");
  const drop = (names: string[]) => page.locator(".tm-composer").evaluate((el, all) => {
    const data = new DataTransfer();
    for (const n of all) data.items.add(new File(["x".repeat(2048)], n));
    el.dispatchEvent(new DragEvent("drop", { dataTransfer: data, bubbles: true, cancelable: true }));
  }, names);
  await drop(["notes.txt", "plan.pdf"]);
  const cards = page.getByTestId("attached-file");
  await expect(cards.nth(0)).toContainText("The disk is full.");
  await expect(cards.nth(1).getByRole("progressbar", { name: "Adding plan.pdf" })).toBeVisible();

  // Sent while one is on its way and one failed: nothing goes, and nothing is lost.
  await page.getByTestId("composer-input").fill("Read both");
  await page.getByRole("button", { name: "Add notes.txt again" }).click();
  await page.keyboard.press("Tab");
  await page.getByTestId("composer-input").press("Enter");
  await page.waitForTimeout(300);
  expect(sent).toEqual([]);
  arrive();
  await expect(page.getByTestId("pending-turn").locator(".tm-file-name")).toHaveText(["notes.txt", "plan.pdf"]);
  await expect(cards).toHaveCount(0);
  expect(sent).toEqual([["doc-notes.txt", "doc-plan.pdf"]]);

  // The message was refused, so the words and the files are back.
  await expect(cards).toHaveCount(2);
  await expect(page.getByTestId("composer-input")).toHaveValue("Read both");
  await page.getByRole("button", { name: "Remove plan.pdf" }).click();
  await expect(cards).toHaveCount(1);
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

test("talking over the bot stops it, and only the person's words are kept", async ({ openFixture, page }) => {
  await page.route("**/api/voice/status", (r) => r.fulfill({ json: { voice: { ready: true, stt_engine: "cohere-transcribe", engine: "cohere-transcribe", models: [], models_dir: "", ffmpeg: true, install: { state: "ready" } } } }));
  await page.route("**/api/voice/warm", (r) => r.fulfill({ json: { model: null } }));
  const work = { id: "busy", task: "Compare hotels", bot_id: "taskmaster-pa", origin: "user", status: "running", created_at: Math.floor(Date.now() / 1000) - 30, steps: [], agents: [], artifacts: [], attachments: [], final_reply: "", harness: "claude-code", job: { milestones: [], asides: [], steers: [] } };
  await page.route("**/api/computer/sessions", (r) => r.fulfill({ json: { sessions: [work] } }));
  await page.route("**/api/computer/sessions/busy", (r) => r.fulfill({ json: work }));
  const told: string[] = [];
  await page.route("**/api/computer/sessions/busy/talk", (r) => {
    told.push(r.request().postDataJSON().text);
    return r.fulfill({ json: { kind: "talk", say: "The one near the river is the best value. It has breakfast and a quiet courtyard." } });
  });
  // Eight seconds of the bot's voice.
  await page.route("**/api/computer/voice/speak", (r) => {
    const n = 16_000 * 8;
    const wav = Buffer.alloc(44 + n * 2);
    wav.write("RIFF", 0); wav.writeUInt32LE(36 + n * 2, 4); wav.write("WAVEfmt ", 8);
    wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(16_000, 24); wav.writeUInt32LE(32_000, 28); wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34);
    wav.write("data", 36); wav.writeUInt32LE(n * 2, 40);
    for (let i = 0; i < n; i++) wav.writeInt16LE(Math.round(Math.sin(i / 12) * 3000), 44 + i * 2);
    return r.fulfill({ contentType: "audio/wav", headers: { "x-voice-engine": "kokoro-onnx" }, body: wav });
  });
  let caught = "What did you find?";
  await page.route("**/api/computer/voice/transcribe", (r) => r.fulfill({ json: { ok: true, text: caught, engine: "cohere-transcribe", cloud_fallback: false, stt_ms: 30, fallback: null } }));
  let opened = 0;
  await page.exposeFunction("__opened", () => { opened++; });
  await page.addInitScript(() => {
    const w = window as unknown as { __say: (s: number) => void; __opened: () => void };
    const ctx = new AudioContext();
    const out = ctx.createMediaStreamDestination();
    navigator.mediaDevices.getUserMedia = async () => { w.__opened(); await ctx.resume(); return out.stream; };
    w.__say = (seconds) => {
      const buf = ctx.createBuffer(1, ctx.sampleRate * seconds, ctx.sampleRate);
      const wave = buf.getChannelData(0);
      let phase = 0;
      for (let i = 0; i < wave.length; i++) {
        const t = i / ctx.sampleRate;
        phase += (2 * Math.PI * (135 + 35 * Math.sin(t * 7))) / ctx.sampleRate;
        for (let h = 1; h < 14; h++) wave[i]! += (Math.sin(phase * h) * 0.22 * (0.35 + 0.65 * Math.abs(Math.sin(t * 13)))) / h;
      }
      const node = ctx.createBufferSource();
      node.buffer = buf;
      node.connect(out);
      node.start();
    };
  });
  const say = (s: number) => page.evaluate((n) => (window as unknown as { __say: (s: number) => void }).__say(n), s);
  await openFixture("/");
  await page.getByTestId("talk-btn").click();
  const talk = page.getByTestId("talk-view");
  const mood = (m: string) => expect(talk).toHaveAttribute("data-mood", m, { timeout: 8000 });
  await expect(talk.locator(".tm-talk-state")).toHaveText("Listening");
  await say(1.2);
  await mood("speaking");
  expect(told).toEqual(["What did you find?"]);

  // Its own voice in the microphone does not stop it.
  caught = "One near the river is the best value.";
  await say(1.2);
  await page.waitForTimeout(1500);
  await mood("speaking");

  caught = "is the best value. It has breakfast. No, I meant the other one.";
  await say(1.6);
  await expect(talk.locator(".tm-talk-state")).toHaveText("Listening", { timeout: 2500 });
  await expect.poll(() => told.at(-1), { timeout: 6000 }).toBe("No, I meant the other one.");
  // One microphone for the whole conversation.
  expect(opened).toBe(1);
});
