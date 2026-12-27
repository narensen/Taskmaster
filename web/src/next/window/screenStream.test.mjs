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
    for (const u of urls) {
      assert.equal(u, "http://127.0.0.1:47737/api/computer/screen/stream?session_id=sess-bot-a");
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

  it("FramePresenter decodes off hot path, coalesces superseded frames, and frees all object URLs", async () => {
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
    // While f1 is decoding, f2 and f3 arrive -> f1 is superseded, f2 is overwritten by f3.
    presenter.present({ mime: "image/jpeg", data: TINY_B64_2, hash: "f2" });
    presenter.present({ mime: "image/jpeg", data: TINY_B64_3, hash: "f3" });

    assert.equal(pendingDecodes.length, 1);
    pendingDecodes.shift()();
    await sleep(10);

    // f1's URL should have been revoked without ever being swapped, and f3 should now be decoding.
    assert.deepEqual(swapped, []);
    assert.deepEqual(revoked, ["blob:test-1"]);
    assert.equal(pendingDecodes.length, 1);

    pendingDecodes.shift()();
    await sleep(10);

    // f3 is swapped onto the image.
    assert.deepEqual(swapped, [{ url: "blob:test-2", hash: "f3" }]);

    // Next frame swaps and revokes previous URL.
    presenter.present({ mime: "image/jpeg", data: TINY_B64, hash: "f4" });
    assert.equal(pendingDecodes.length, 1);
    pendingDecodes.shift()();
    await sleep(10);
    assert.deepEqual(swapped, [
      { url: "blob:test-2", hash: "f3" },
      { url: "blob:test-3", hash: "f4" },
    ]);
    assert.deepEqual(revoked, ["blob:test-1", "blob:test-2"]);

    // Dispose revokes the active URL too.
    presenter.dispose();
    assert.deepEqual(revoked, ["blob:test-1", "blob:test-2", "blob:test-3"]);
    assert.equal(created.length, revoked.length);
  });
});
