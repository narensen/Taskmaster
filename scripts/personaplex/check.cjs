// Smoke-test the real WebSocket against a disposable paired daemon. No microphone.
// Optional input and output files are raw signed 16-bit mono PCM at 24 kHz.
const { spawn, execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const assert = require("node:assert/strict");
const { once } = require("node:events");
const repo = path.resolve(__dirname, "../..");
const WebSocket = require(require.resolve("ws", { paths: [path.join(repo, "mobile")] }));
const temp = fs.mkdtempSync(path.join(os.tmpdir(), "tm-duplex-"));
const data = process.env.XDG_DATA_HOME || path.join(os.homedir(), ".local/share");
const input = process.argv[2] ? fs.readFileSync(process.argv[2]) : Buffer.alloc(0);
const paced = process.env.TM_VOICE_PACED === "1";
const count = paced ? 750 : 250, bytes = 3840;
const output = Buffer.alloc(count * bytes);
execFileSync("git", ["init", "-q", temp]);
fs.mkdirSync(path.join(temp, "taskmaster"));
fs.symlinkSync(path.join(data, "taskmaster/personaplex"), path.join(temp, "taskmaster/personaplex"));
const daemon = spawn(path.join(repo, "target/debug/tm-daemon"), ["serve", temp, "--bind", "127.0.0.1:0", "--offline"], {
  env: { ...process.env, HOME: temp, XDG_DATA_HOME: temp, XDG_STATE_HOME: temp, XDG_CONFIG_HOME: temp },
  stdio: ["ignore", "pipe", "inherit"],
});
const deadline = setTimeout(() => { daemon.kill(); throw new Error("Call timed out"); }, 120000);

async function test() {
  const lines = require("node:readline").createInterface({ input: daemon.stdout });
  const [line] = await once(lines, "line");
  const [, origin, code] = line.match(/api (\S+)  code (\S+)/);
  const url = new URL("/api/voice/duplex", origin);
  url.protocol = "ws:";
  const pair = await fetch(new URL("/api/pair", origin), {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code, label: "Test phone", kind: "phone" }),
  });
  assert.equal(pair.ok, true);
  const { token } = await pair.json();
  const headers = { Authorization: "Bearer " + token };
  async function rejected(options, status) {
    const peer = new WebSocket(url, options);
    const [, response] = await once(peer, "unexpected-response");
    response.resume();
    assert.equal(response.statusCode, status);
  }
  await rejected({}, 401);
  const start = performance.now();
  const ws = new WebSocket(url, { headers });
  const [ready] = await once(ws, "message");
  assert.equal(ready.toString(), "ready");
  console.log("Ready in", Math.round(performance.now() - start), "ms");
  await rejected({ headers }, 409);
  const times = [];
  const silence = Buffer.alloc(bytes);
  if (paced) {
    // Mirror the phone: a new packet every 80 ms regardless of reply timing.
    const sent = [];
    let peak = 0;
    const start = performance.now();
    await new Promise((resolve, reject) => {
      ws.on("error", reject);
      ws.on("close", () => reject(new Error("Connection closed during playback")));
      ws.on("message", (reply, binary) => {
        if (!binary || reply.length !== bytes) return reject(new Error("Invalid audio frame"));
        reply.copy(output, times.length * bytes);
        times.push(performance.now() - sent[times.length]);
        if (times.length === count) resolve();
      });
      function send() {
        const offset = (sent.length % 250) * bytes;
        const frame = input.subarray(offset, offset + bytes);
        sent.push(performance.now());
        peak = Math.max(peak, sent.length - times.length);
        if (peak > 6) return reject(new Error("Exceeded the six-frame buffer at packet " + sent.length));
        ws.send(frame.length === bytes ? frame : silence);
        if (sent.length < count) setTimeout(send, Math.max(0, start + sent.length * 80 - performance.now()));
      }
      send();
    });
    console.log("Peak frames in flight:", peak);
  } else for (let i = 0; i < count; i++) {
    const frame = input.subarray(i * bytes, (i + 1) * bytes);
    const before = performance.now();
    ws.send(frame.length === bytes ? frame : silence);
    const [reply, binary] = await once(ws, "message");
    times.push(performance.now() - before);
    assert.ok(binary);
    assert.equal(reply.length, bytes);
    reply.copy(output, i * bytes);
  }
  ws.send(Buffer.alloc(7));
  await once(ws, "close");
  if (process.argv[3]) fs.writeFileSync(process.argv[3], output);
  const mean = times.reduce((x, y) => x + y, 0) / count;
  times.sort((a,b) => a - b);
  console.log({ frames: count, meanMs: mean, p95Ms: times[Math.ceil(count * 0.95) - 1], maxMs: times.at(-1), ...(paced ? {} : { fps: 1000 / mean }) });
  assert.ok(output.some(sample => sample !== 0), "No audio output");
  if (!paced) assert.ok(mean < 80, "Slower than live audio");
}

test().catch(error => { console.error(error); process.exitCode = 1; }).finally(async () => {
  clearTimeout(deadline);
  daemon.kill();
  if (daemon.exitCode === null) await once(daemon, "exit");
  fs.rmSync(temp, { recursive: true, force: true });
});
