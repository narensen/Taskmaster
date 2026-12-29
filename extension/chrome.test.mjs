/* The extension in a real Chrome, on a site with strict script rules (no eval), a rich editor,
 * two Send buttons and a tab the person switches to in between. A small stand-in for the daemon
 * sends the commands. Run: node --test extension/chrome.test.mjs  (skipped without Chrome)
 */
import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const chrome = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].find((b) => {
  try {
    execFileSync("which", [b], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
});

const sent = [];
const SITE_JS = {
  // A rich editor that keeps its own copy, like Lexical or Slate: only real input events fill it.
  "/rich.js": `const box=document.querySelector('#box'),log=document.querySelector('#log');let model='';
    box.addEventListener('beforeinput',(e)=>{const s=getSelection();if(e.inputType==='insertText')model=(s.toString()?'':model)+(e.data||'');});
    const go=()=>{if(!model)return;fetch('/sent',{method:'POST',body:model});const p=document.createElement('p');p.textContent=model;log.append(p);model='';box.textContent='';};
    document.querySelector('#send').onclick=go;
    box.addEventListener('keydown',(e)=>{if(e.key==='Enter'&&e.keyCode===13&&!e.shiftKey){e.preventDefault();go();}});`,
  "/two.js": `for(const f of document.querySelectorAll('section'))f.querySelector('button').onclick=()=>{fetch('/sent',{method:'POST',body:f.id+':'+f.querySelector('textarea').value});f.querySelector('textarea').value='';f.querySelector('[role=status]').textContent='Your message has been sent';};`,
  "/form.js": `document.querySelector('form').addEventListener('submit',(e)=>{e.preventDefault();fetch('/sent',{method:'POST',body:'form:'+document.querySelector('input').value});});
    document.querySelector('input').addEventListener('keydown',(e)=>{if(e.key==='Enter'){e.preventDefault();fetch('/sent',{method:'POST',body:'key:'+e.target.value});}});`,
  "/dead.js": "",
};
const PAGES = {
  "/rich": `<div id=log><p>Earlier</p></div><div id=box contenteditable=true role=textbox aria-label="Type a message"></div><button id=send aria-label=Send>&gt;</button><script src=/rich.js></script>`,
  "/two": `<section id=a><textarea aria-label="Message Anna"></textarea><button>Send</button><div role=status></div></section><section id=b><textarea aria-label="Message Ben"></textarea><button>Send</button><div role=status></div></section><script src=/two.js></script>`,
  "/form": `<form><input aria-label="Reply"><button>Post</button></form><script src=/form.js></script>`,
  "/plain": `<form method=post action=/plain><input name=t aria-label="Comment"><button>Post</button></form>`,
  "/show": `<input aria-label="Client"><select aria-label="Month"><option>May<option>June</select><input type=password aria-label="Key phrase"><input aria-label="One-time code"><button>Send bill</button>`,
  "/dead": `<textarea aria-label="Message"></textarea><button>Send</button>`,
  "/other": `<h1>Something private</h1><textarea aria-label="Message">my diary</textarea><button>Send</button>`,
};

function serve(handler) {
  return new Promise((ok) => {
    const s = http.createServer(handler).listen(0, "127.0.0.1", () => ok([s, s.address().port]));
  });
}
const body = async (req) => {
  let out = "";
  for await (const c of req) out += c;
  return out;
};

test("the extension in a real Chrome", { skip: !chrome && "no Chrome here", timeout: 90_000 }, async (t) => {
  const [site, sitePort] = await serve(async (req, res) => {
    const csp = { "content-security-policy": "default-src 'self'; script-src 'self'; require-trusted-types-for 'script'" };
    if (req.method === "POST") {
      const text = await body(req);
      sent.push(req.url === "/plain" ? `plain:${decodeURIComponent(text)}` : text);
      if (req.url === "/plain") return res.writeHead(303, { location: "/plain" }).end();
      return res.writeHead(200, csp).end("ok");
    }
    if (SITE_JS[req.url] != null) return res.writeHead(200, { "content-type": "text/javascript", ...csp }).end(SITE_JS[req.url]);
    res.writeHead(200, { "content-type": "text/html", ...csp }).end(`<!doctype html><title>${req.url}</title>${PAGES[req.url] || ""}`);
  });

  let stream = null;
  let hello = null;
  const seen = [];
  const waiting = new Map();
  const [daemon, daemonPort] = await serve(async (req, res) => {
    const cors = { "access-control-allow-origin": "*", "access-control-allow-headers": "*" };
    if (req.method === "OPTIONS") return res.writeHead(204, cors).end();
    if (req.url.startsWith("/api/extension/stream")) {
      res.writeHead(200, { "content-type": "text/event-stream", ...cors });
      res.write(`event: connected\ndata: {"session_id":"s1"}\n\n`);
      stream = res;
      return;
    }
    const json = JSON.parse((await body(req)) || "{}");
    if (req.url === "/api/extension/hello") hello = json;
    if (req.url === "/api/extension/seen") seen.push(json);
    if (req.url === "/api/extension/reply") waiting.get(json.id)?.(json);
    res.writeHead(200, { "content-type": "application/json", ...cors }).end("{}");
  });
  let n = 0;
  const call = (method, params = {}) =>
    new Promise((ok, no) => {
      const id = `c${(n += 1)}`;
      const timer = setTimeout(() => no(new Error(`${method} timed out`)), 6_000);
      waiting.set(id, (r) => {
        clearTimeout(timer);
        r.ok ? ok(r.result) : no(new Error(r.error));
      });
      stream.write(`event: cmd\ndata: ${JSON.stringify({ id, method, params })}\n\n`);
    });

  const profile = mkdtempSync(join(tmpdir(), "tm-ext-"));
  const proc = spawn(chrome, ["--headless=new", "--no-first-run", "--no-default-browser-check", "--remote-debugging-pipe", "--enable-unsafe-extension-debugging", `--user-data-dir=${profile}`, "about:blank"], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  t.after(() => {
    proc.kill("SIGKILL");
    daemon.closeAllConnections();
    site.closeAllConnections();
    daemon.close();
    site.close();
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  });
  let buf = "";
  let m = 0;
  const cdpWaiting = new Map();
  proc.stdio[4].on("data", (d) => {
    buf += d;
    for (let i = buf.indexOf("\0"); i >= 0; i = buf.indexOf("\0")) {
      const msg = JSON.parse(buf.slice(0, i));
      buf = buf.slice(i + 1);
      cdpWaiting.get(msg.id)?.(msg);
    }
  });
  const cdp = (method, params = {}, sessionId) =>
    new Promise((ok, no) => {
      m += 1;
      cdpWaiting.set(m, (r) => (r.error ? no(new Error(`${method}: ${r.error.message}`)) : ok(r.result)));
      proc.stdio[3].write(`${JSON.stringify({ id: m, method, params, sessionId })}\0`);
    });
  const until = async (what, fn) => {
    for (let i = 0; i < 80; i += 1) {
      const v = await fn();
      if (v) return v;
      await new Promise((r) => setTimeout(r, 100));
    }
    throw new Error(`never: ${what}`);
  };

  const { id: ext } = await cdp("Extensions.loadUnpacked", { path: here });
  const worker = await until("the extension started", async () => (await cdp("Target.getTargets")).targetInfos.find((x) => x.type === "service_worker" && x.url.includes(ext)));
  const { sessionId } = await cdp("Target.attachToTarget", { targetId: worker.targetId, flatten: true });
  await cdp("Runtime.evaluate", { expression: `chrome.storage.local.set({daemonUrl:"http://127.0.0.1:${daemonPort}",token:"t"}).then(()=>connectStream())`, awaitPromise: false }, sessionId);
  await until("the extension connected", () => stream);
  const url = (p) => `http://127.0.0.1:${sitePort}${p}`;

  await t.test("a rich editor really takes the text, and Send is seen to work", async () => {
    const { tab_id } = await call("tabs.open", { url: url("/rich") });
    const dom = await call("page.dom", { tab_id });
    const box = dom.elements.find((e) => e.label.includes("Type a message"));
    await call("page.fill", { idx: box.idx, text: "Practice starts at six tomorrow", tab_id });
    const button = dom.elements.find((e) => e.label === "Send");
    const { commit } = await call("page.commit", { act: "click", idx: button.idx, tab_id });
    assert.deepEqual(commit.labels.includes("Send"), true);
    assert.deepEqual(commit.values, ["Practice starts at six tomorrow"]);
    const look = async () => (await call("page.look", { text: "Practice starts at six tomorrow", tab_id })).view;
    const before = await look();
    assert.equal(before.boxed, true);
    await call("page.click", { idx: button.idx, tab_id });
    const after = await look();
    assert.equal(after.boxed, false);
    assert.equal(after.shown, before.shown + 1);
    assert.deepEqual(sent.splice(0), ["Practice starts at six tomorrow"]);
  });

  await t.test("Enter sends once", async () => {
    const { tab_id } = await call("tabs.open", { url: url("/rich") });
    await call("page.fill", { label: "Type a message", text: "By Enter", submit: true, tab_id });
    await until("it was sent", () => sent.length);
    assert.deepEqual(sent.splice(0), ["By Enter"]);
    const form = await call("tabs.open", { url: url("/form") });
    await call("page.fill", { label: "Reply", text: "hello", submit: true, tab_id: form.tab_id });
    await new Promise((r) => setTimeout(r, 300));
    assert.deepEqual(sent.splice(0), ["key:hello"]);
    const plain = await call("tabs.open", { url: url("/plain") });
    await call("page.fill", { label: "Comment", text: "hi", submit: true, tab_id: plain.tab_id });
    await until("the form went out", () => sent.length);
    assert.deepEqual(sent.splice(0), ["plain:t=hi"]);
  });

  await t.test("of two Send buttons the numbered one is read and pressed", async () => {
    const { tab_id } = await call("tabs.open", { url: url("/two") });
    const dom = await call("page.dom", { tab_id });
    await call("page.fill", { label: "Message Ben", text: "Hi Ben, see you there", tab_id });
    const second = dom.elements.filter((e) => e.label === "Send")[1];
    const { commit } = await call("page.commit", { act: "click", idx: second.idx, tab_id });
    assert.ok(commit.values.includes("Hi Ben, see you there"));
    await call("page.click", { idx: second.idx, tab_id });
    const { view } = await call("page.look", { text: "Hi Ben, see you there", tab_id });
    assert.ok(view.alerts.includes("Your message has been sent"));
    await until("it was sent", () => sent.length);
    assert.deepEqual(sent.splice(0), ["b:Hi Ben, see you there"]);
  });

  await t.test("a dead Send button leaves the text in the box", async () => {
    const { tab_id } = await call("tabs.open", { url: url("/dead") });
    await call("page.fill", { label: "Message", text: "The keys are on the desk", tab_id });
    const look = async () => (await call("page.look", { text: "The keys are on the desk", tab_id })).view;
    const before = await look();
    await call("page.click", { text: "Send", tab_id });
    const after = await look();
    assert.equal(after.boxed, true);
    assert.equal(after.hash, before.hash);
  });

  await t.test("what a person shows is told as words, a secret is only named, and it ends when it ends", async () => {
    const { tab_id } = await call("tabs.open", { url: url("/show") });
    await call("record.start");
    await until("the page is seen", () => seen.some((s) => s.kind === "open" && s.url === url("/show")));
    const { targetInfos } = await cdp("Target.getTargets");
    const { sessionId } = await cdp("Target.attachToTarget", { targetId: targetInfos.find((x) => x.url === url("/show")).targetId, flatten: true });
    const act = (expression) => cdp("Runtime.evaluate", { expression }, sessionId);
    await act(`(() => { const [a, p, o] = document.querySelectorAll("input"); const m = document.querySelector("select");
      const put = (el, v) => { el.focus(); el.value = v; el.dispatchEvent(new Event("change", { bubbles: true })); };
      put(a, "Kim Larsen"); put(m, "June"); put(p, "hunter2"); put(o, "123456"); document.querySelector("button").click(); })()`);
    await until("the button is seen", () => seen.some((s) => s.kind === "press"));
    assert.deepEqual(seen.filter((s) => s.kind !== "open").map((s) => [s.kind, s.name, s.text]), [
      ["type", "Client", "Kim Larsen"],
      ["pick", "Month", "June"],
      ["secret", "Key phrase", undefined],
      ["secret", "One-time code", undefined],
      ["press", "Send bill", undefined],
    ]);
    const count = seen.length;
    await call("record.stop");
    await act(`document.querySelector("button").click()`);
    await new Promise((r) => setTimeout(r, 400));
    assert.equal(seen.length, count);
    await call("tabs.close", { tab_id });
  });

  await t.test("a tab in the background is never pictured, and Taskmaster's own tab is never used", async () => {
    const work = await call("tabs.open", { url: url("/two") });
    await call("tabs.open", { url: url("/other") });
    await assert.rejects(call("tabs.screenshot", { tab_id: work.tab_id }), /not in front/);
    await cdp("Target.createTarget", { url: `http://127.0.0.1:${daemonPort}/bots` });
    await until("Taskmaster's tab is in front", async () => {
      const { tabs } = await call("tabs.list");
      return tabs.some((x) => x.active && x.url.includes(`:${daemonPort}/`));
    });
    const dom = await call("page.dom");
    assert.equal(dom.url, url("/other"));
  });

  assert.equal(hello?.version, "2.4.0");
});
