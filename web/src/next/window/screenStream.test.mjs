import assert from "node:assert/strict";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../../..");
const TINY_B64 = Buffer.from("frame-bytes").toString("base64");
const TINY_B64_2 = Buffer.from("frame-bytes-2").toString("base64");
const TINY_B64_3 = Buffer.from("frame-bytes-3").toString("base64");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function ndjsonResponse(lines, opts = {}) {
  const encoder = new TextEncoder();
  let idx = 0;
  const stream = new ReadableStream({
    async pull(controller) {
      if (opts.signal?.aborted) {
        controller.error(new DOMException("Aborted", "AbortError"));
        return;
      }
      if (idx >= lines.length) {
        if (opts.hang) {
          await new Promise((_, reject) => {
            opts.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), {
              once: true,
            });
          });
          return;
        }
        controller.close();
        return;
      }
      const line = lines[idx++];
      if (opts.delayMs) await sleep(opts.delayMs);
      if (opts.signal?.aborted) return;
      controller.enqueue(encoder.encode(`${JSON.stringify(line)}\n`));
    },
  });
  return new Response(stream, {
    status: 200,
    headers: { "content-type": "application/x-ndjson" },
  });
}

describe("LiveScreenClient and FramePresenter", () => {
  let vite;
  let mod;

  before(async () => {
    vite = await createServer({
      root: WEB_ROOT,
      server: { middlewareMode: true, hmr: false },
      appType: "custom",
      logLevel: "error",
    });
    mod = await vite.ssrLoadModule("/src/next/window/screenStream.ts");
  });

  after(async () => {
    await vite?.close();
  });

  it("streams NDJSON with session_id query param and reconnects cleanly across stream end", async () => {
    const urls = [];
    let reqCount = 0;
    const frames = [];

    const client = new mod.LiveScreenClient({
      sessionId: "sess-bot-a",
      baseUrl: () => "http://127.0.0.1:47737",
      getToken: () => "tok-1",
      isHidden: () => false,
      onFrame: (f) => {
        frames.push(f);
        if (frames.length >= 3) client.stop();
      },
      fetchImpl: async (url, init) => {
        urls.push(String(url));
        assert.equal(init.headers.authorization, "Bearer tok-1");
        reqCount += 1;
        if (reqCount === 1) {
          return ndjsonResponse([
            { mime: "image/jpeg", data: TINY_B64, hash: "h1" },
            { mime: "image/jpeg", data: TINY_B64_2, hash: "h2" },
          ]);
        }
        return ndjsonResponse([{ mime: "image/jpeg", data: TINY_B64_3, hash: "h3" }], {
          hang: true,
          signal: init.signal,
        });
      },
    });

    client.start();
    for (let i = 0; i < 40 && frames.length < 3; i++) await sleep(15);
    client.stop();

    assert.equal(frames.length, 3);
    assert.deepEqual(
      frames.map((f) => f.hash),
      ["h1", "h2", "h3"],
    );
    assert.ok(urls.length >= 2, "expected seamless reconnect after stream close");
    assert.equal(urls[0], "http://127.0.0.1:47737/api/computer/screen/stream?session_id=sess-bot-a");
    for (const u of urls.slice(1)) {
      assert.equal(
        u,
        "http://127.0.0.1:47737/api/computer/screen/stream?session_id=sess-bot-a&since_hash=h2",
      );
    }
  });

  it("falls back to POST /api/computer/screen with session_id when stream returns 404", async () => {
    const postBodies = [];
    const frames = [];

    const client = new mod.LiveScreenClient({
      sessionId: "sess-fallback",
      baseUrl: () => "http://127.0.0.1:47737",
      getToken: () => "",
      isHidden: () => false,
      pollIntervalMs: 10,
      onFrame: (f) => {
        frames.push(f);
        if (frames.length >= 2) client.stop();
      },
      fetchImpl: async (url, init) => {
        if (String(url).includes("/stream")) {
          return new Response("not found", { status: 404 });
        }
        postBodies.push(JSON.parse(init.body));
        const n = postBodies.length;
        return new Response(
          JSON.stringify({ mime: "image/png", data: n === 1 ? TINY_B64 : TINY_B64_2, hash: `p${n}` }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    client.start();
    for (let i = 0; i < 40 && frames.length < 2; i++) await sleep(15);
    client.stop();

    assert.equal(frames.length, 2);
    assert.equal(postBodies[0].session_id, "sess-fallback");
    assert.equal(postBodies[1].session_id, "sess-fallback");
    assert.equal(postBodies[1].since_hash, "p1");
  });

  it("marks reconnecting after silence, but treats unchanged frames as healthy answers", async () => {
    let clock = 1_000;
    const states = [];
    let aborted = false;

    const client = new mod.LiveScreenClient({
      sessionId: "sess-quiet",
      baseUrl: () => "http://127.0.0.1:47737",
      getToken: () => "",
      isHidden: () => false,
      now: () => clock,
      reconnectQuietMs: 3_000,
      onFrame: () => {},
      onReconnectingChange: (v) => states.push(v),
      fetchImpl: async (_url, init) => {
        init.signal.addEventListener("abort", () => {
          aborted = true;
        });
        return ndjsonResponse([{ mime: "image/jpeg", unchanged: true, hash: "same" }], {
          hang: true,
          signal: init.signal,
        });
      },
    });

    client.start();
    await sleep(30);
    // Advance clock to 2.5s -> still healthy because unchanged frame arrived.
    clock += 2_500;
    await sleep(60);
    assert.deepEqual(states, []);

    // Advance past 3s silence -> quiet reconnecting becomes true.
    clock += 1_000;
    for (let i = 0; i < 30 && !states.includes(true); i++) await sleep(30);
    assert.deepEqual(states, [true]);

    // Immediate takeover frame counts as a fresh answer and clears reconnecting.
    client.pushImmediateFrame({ mime: "image/png", data: TINY_B64, hash: "imm-1" });
    assert.deepEqual(states, [true, false]);

    // Stopping aborts the in-flight stream immediately.
    client.stop();
    assert.equal(aborted, true);
  });

  it("FramePresenter shows each decoded frame even under slow decode, then takes the newest pending one", async () => {
    let urlId = 0;
    const created = [];
    const revoked = [];
    const swapped = [];
    const pendingDecodes = [];

    const presenter = new mod.FramePresenter({
      createObjectURL: () => {
        const u = `blob:test-${++urlId}`;
        created.push(u);
        return u;
      },
      revokeObjectURL: (u) => revoked.push(u),
      decodeImage: () =>
        new Promise((resolve) => {
          pendingDecodes.push(resolve);
        }),
      onSwap: (url, frame) => swapped.push({ url, hash: frame.hash }),
    });

    presenter.present({ mime: "image/jpeg", data: TINY_B64, hash: "f1" });
    // While f1 is decoding, f2 and f3 arrive -> f2 is coalesced into f3, and f1 is still shown once decoded.
    presenter.present({ mime: "image/jpeg", data: TINY_B64_2, hash: "f2" });
    presenter.present({ mime: "image/jpeg", data: TINY_B64_3, hash: "f3" });

    assert.equal(pendingDecodes.length, 1);
    pendingDecodes.shift()();
    await sleep(10);

    // f1 MUST be shown (forward progress under slow decode), and f3 starts decoding next (f2 skipped).
    assert.deepEqual(swapped, [{ url: "blob:test-1", hash: "f1" }]);
    assert.deepEqual(revoked, []);
    assert.equal(pendingDecodes.length, 1);

    pendingDecodes.shift()();
    await sleep(10);

    // f3 is swapped onto the image and f1's URL is revoked.
    assert.deepEqual(swapped, [
      { url: "blob:test-1", hash: "f1" },
      { url: "blob:test-2", hash: "f3" },
    ]);
    assert.deepEqual(revoked, ["blob:test-1"]);

    // Dispose revokes the active URL too.
    presenter.dispose();
    assert.deepEqual(revoked, ["blob:test-1", "blob:test-2"]);
    assert.equal(created.length, revoked.length);
  });

  it("FramePresenter clears an older pending frame when the decoding frame arrives again (A, B, A ends on A)", async () => {
    let urlId = 0;
    const swapped = [];
    const pendingDecodes = [];

    const presenter = new mod.FramePresenter({
      createObjectURL: () => `blob:aba-${++urlId}`,
      revokeObjectURL: () => {},
      decodeImage: () =>
        new Promise((resolve) => {
          pendingDecodes.push(resolve);
        }),
      onSwap: (_url, frame) => swapped.push(frame.hash),
    });

    // A starts decoding; while it decodes, B arrives, then A arrives again -> B must be cleared so we end on A.
    presenter.present({ mime: "image/jpeg", data: TINY_B64, hash: "A" });
    presenter.present({ mime: "image/jpeg", data: TINY_B64_2, hash: "B" });
    presenter.present({ mime: "image/jpeg", data: TINY_B64, hash: "A" });

    assert.equal(pendingDecodes.length, 1);
    pendingDecodes.shift()();
    await sleep(10);

    assert.deepEqual(swapped, ["A"]);
    assert.equal(pendingDecodes.length, 0);
    presenter.dispose();
  });

  it("LiveScreenClient throttles streams that end early instead of spinning in a tight loop", async () => {
    let clock = 10_000;
    let fetches = 0;

    const client = new mod.LiveScreenClient({
      sessionId: "sess-early",
      baseUrl: () => "http://127.0.0.1:47737",
      getToken: () => "",
      isHidden: () => false,
      now: () => clock,
      earlyStreamCloseMs: 1_000,
      earlyStreamFloorMs: 120,
      onFrame: () => {},
      fetchImpl: async () => {
        fetches += 1;
        // Stream returns one line and closes immediately (elapsed = 0ms < 1000ms).
        return ndjsonResponse([{ mime: "image/jpeg", data: TINY_B64, hash: `e${fetches}` }]);
      },
    });

    client.start();
    await sleep(180);
    client.stop();

    // With a floor of >= 250ms backoff on early close, a 180ms window must NOT spin (>2 fetches would mean a tight loop).
    assert.ok(fetches <= 2, `expected throttled reconnects on early close, got ${fetches} fetches in 180ms`);
  });

  it("orders takeover action frames ahead of late stream frames and out-of-order actions", async () => {
    const frames = [];
    const encoder = new TextEncoder();
    let emitLateStreamFrame = null;
    let streamCount = 0;

    const client = new mod.LiveScreenClient({
      sessionId: "sess-order",
      baseUrl: () => "http://127.0.0.1:47737",
      getToken: () => "",
      isHidden: () => false,
      onFrame: (f) => frames.push(f.hash),
      fetchImpl: async (_url, init) => {
        streamCount += 1;
        if (streamCount === 1) {
          const stream = new ReadableStream({
            start(controller) {
              controller.enqueue(encoder.encode(`${JSON.stringify({ mime: "image/jpeg", data: TINY_B64, hash: "pre-click" })}\n`));
              emitLateStreamFrame = () => {
                try {
                  controller.enqueue(
                    encoder.encode(`${JSON.stringify({ mime: "image/jpeg", data: TINY_B64_2, hash: "stale-late-stream" })}\n`),
                  );
                } catch {
                  // Stream already aborted/closed.
                }
              };
            },
          });
          return new Response(stream, { status: 200, headers: { "content-type": "application/x-ndjson" } });
        }
        return ndjsonResponse([{ mime: "image/jpeg", data: TINY_B64_3, hash: "post-click-stream" }], {
          hang: true,
          signal: init.signal,
        });
      },
    });

    client.start();
    for (let i = 0; i < 30 && frames.length < 1; i++) await sleep(10);
    assert.deepEqual(frames, ["pre-click"]);

    // User performs two takeover clicks; click 2 finishes before click 1, and a late stream frame arrives.
    const tok1 = client.beginAction();
    const tok2 = client.beginAction();
    client.pushImmediateFrame({ mime: "image/png", data: TINY_B64_3, hash: "click-2" }, tok2);
    // Late pre-click stream chunk tries to arrive after click-2.
    emitLateStreamFrame?.();
    // Out-of-order click-1 response arrives after click-2.
    client.pushImmediateFrame({ mime: "image/png", data: TINY_B64_2, hash: "click-1-late" }, tok1);

    for (let i = 0; i < 30 && !frames.includes("post-click-stream"); i++) await sleep(10);
    client.stop();

    assert.ok(!frames.includes("stale-late-stream"), `late stream frame overwrote click frame: ${JSON.stringify(frames)}`);
    assert.ok(!frames.includes("click-1-late"), `older click response overwrote newer click: ${JSON.stringify(frames)}`);
    assert.deepEqual(frames, ["pre-click", "click-2", "post-click-stream"]);
  });
});
