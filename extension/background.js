/* Taskmaster Browser Bridge — Manifest V3 Service Worker.
 *
 * Maintains an authenticated SSE command stream (`Authorization: Bearer <token>`)
 * to the local Taskmaster daemon, reports open tabs via `/api/extension/hello`,
 * executes structured DOM / tab / screenshot commands, and posts replies to
 * `/api/extension/reply`.
 */

const EXT_VERSION = chrome.runtime.getManifest().version;
const DEFAULT_DAEMON_URL = "http://127.0.0.1:4310";
const KEEPALIVE_ALARM = "taskmaster-ext-keepalive";

let streamAbort = null;
let sessionId = null;
let connected = false;
let lastError = "";
let reconnectDelayMs = 1000;
let reconnectTimer = null;
let tabSyncTimer = null;
let busyCount = 0;
let lastHelloHash = "";
let showingCache = undefined;

const CONTENT_MISS = "__tm_content_miss__";

async function loadSettings() {
  const data = await chrome.storage.local.get({
    daemonUrl: DEFAULT_DAEMON_URL,
    token: "",
    paused: false,
  });
  return {
    daemonUrl: String(data.daemonUrl || DEFAULT_DAEMON_URL).replace(/\/+$/, ""),
    token: String(data.token || "").trim(),
    paused: Boolean(data.paused),
  };
}

function updateBadge(paused) {
  let text = "";
  let color = "#262629";
  if (!connected) {
    text = "";
  } else if (paused) {
    text = "||";
    color = "#52525b";
  } else if (busyCount > 0) {
    text = "...";
    color = "#ededee";
  } else {
    text = "ON";
    color = "#262629";
  }
  chrome.action.setBadgeText({ text }).catch(() => {});
  chrome.action.setBadgeBackgroundColor({ color }).catch(() => {});
  if (chrome.action.setBadgeTextColor) {
    chrome.action
      .setBadgeTextColor({ color: busyCount > 0 ? "#0b0b0c" : "#ededee" })
      .catch(() => {});
  }
}

async function listTabsSummary() {
  const tabs = await chrome.tabs.query({});
  const mapped = tabs
    .filter((t) => typeof t.id === "number")
    .map((t) => ({
      id: t.id,
      window_id: t.windowId ?? 0,
      title: String(t.title || ""),
      url: String(t.url || ""),
      active: Boolean(t.active),
      status: String(t.status || ""),
      incognito: Boolean(t.incognito),
    }));
  const active = mapped.find((t) => t.active) || mapped[0] || null;
  return { tabs: mapped, activeTabId: active ? active.id : null };
}

async function postJson(path, body, settingsOverride) {
  const cfg = settingsOverride || (await loadSettings());
  if (!cfg.token) throw new Error("Not paired with Taskmaster daemon");
  const resp = await fetch(`${cfg.daemonUrl}${path}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${cfg.token}`,
    },
    body: JSON.stringify(body),
  });
  const text = await resp.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : {};
  } catch {
    json = { raw: text };
  }
  if (!resp.ok) {
    throw new Error(json?.error || `HTTP ${resp.status}`);
  }
  return json;
}

function hashHelloState(sid, paused, activeTabId, tabs) {
  let h = 2166136261;
  const mix = (str) => {
    for (let i = 0; i < str.length; i += 1) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
  };
  mix(`${sid}|${paused ? 1 : 0}|${activeTabId ?? ""}|${tabs.length}`);
  for (const t of tabs) {
    mix(`|${t.id},${t.window_id},${t.active ? 1 : 0},${t.status},${t.url},${t.title}`);
  }
  return String(h >>> 0);
}

async function sendHello(force = false) {
  if (!connected || !sessionId) return;
  try {
    const cfg = await loadSettings();
    const { tabs, activeTabId } = await listTabsSummary();
    const nextHash = hashHelloState(sessionId, cfg.paused, activeTabId, tabs);
    if (!force && nextHash === lastHelloHash) {
      return;
    }
    await postJson(
      "/api/extension/hello",
      {
        session_id: sessionId,
        version: EXT_VERSION,
        browser: "Chrome",
        paused: cfg.paused,
        active_tab_id: activeTabId,
        tabs,
      },
      cfg
    );
    lastHelloHash = nextHash;
    updateBadge(cfg.paused);
  } catch {
    // Will recover on next reconnect/heartbeat.
  }
}

function scheduleTabSync() {
  if (!connected || !sessionId) return;
  if (tabSyncTimer) clearTimeout(tabSyncTimer);
  tabSyncTimer = setTimeout(() => {
    tabSyncTimer = null;
    sendHello();
  }, 1000);
}

async function resolveTargetTab(tabId) {
  if (tabId != null && tabId !== "") {
    const parsed = Number(tabId);
    if (Number.isFinite(parsed)) {
      return await chrome.tabs.get(parsed);
    }
  }
  // The person may be answering the bot in Taskmaster itself. That tab is never the one meant.
  const home = new URL((await loadSettings()).daemonUrl).host;
  const own = (t) => {
    try {
      return new URL(t.url || t.pendingUrl || "").host === home;
    } catch {
      return false;
    }
  };
  const front = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  const frontTab = front[0];
  if (frontTab && /^https?:/i.test(frontTab.url || "") && !own(frontTab)) {
    return frontTab;
  }
  const rest = await chrome.tabs.query({});
  rest.sort((a, b) => Number(b.active) - Number(a.active) || (b.lastAccessed || 0) - (a.lastAccessed || 0));
  const tab = rest.find((t) => /^https?:/i.test(t.url || "") && !own(t)) || frontTab || rest[0];
  if (tab) return tab;
  throw new Error("No active Chrome tab found");
}

function assertAutomatableUrl(url) {
  const low = String(url || "").toLowerCase();
  if (
    low.startsWith("chrome://") ||
    low.startsWith("chrome-extension://") ||
    low.startsWith("edge://") ||
    low.startsWith("devtools://") ||
    low.startsWith("about:")
  ) {
    throw new Error(`Cannot automate internal browser page: ${url}`);
  }
}

async function ensureContentScript(tabId) {
  await chrome.scripting.executeScript({
    target: { tabId },
    files: ["commit.js", "look.js", "content.js"],
  });
}

async function runContentMethod(tabId, methodName, args) {
  const invoke = () =>
    chrome.scripting.executeScript({
      target: { tabId },
      func: (version, miss, method, payload) => {
        const api = window.__taskmasterExt;
        if (!api || api.version !== version) {
          return miss;
        }
        if (typeof api[method] !== "function") {
          return { ok: false, error: `Missing content method: ${method}` };
        }
        return api[method](payload || {});
      },
      args: [EXT_VERSION, CONTENT_MISS, methodName, args || {}],
    });
  let results = await invoke();
  let out = results?.[0]?.result ?? null;
  if (out === CONTENT_MISS) {
    await ensureContentScript(tabId);
    results = await invoke();
    out = results?.[0]?.result ?? null;
  }
  return out;
}

function waitForTabComplete(tabId, timeoutMs = 8000) {
  return new Promise((resolve) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      chrome.tabs.onUpdated.removeListener(onUpdated);
      clearTimeout(timer);
      resolve();
    };
    const onUpdated = (updatedId, info) => {
      if (updatedId === tabId && info.status === "complete") {
        finish();
      }
    };
    const timer = setTimeout(finish, timeoutMs);
    chrome.tabs.onUpdated.addListener(onUpdated);
    chrome.tabs
      .get(tabId)
      .then((t) => {
        if (t && t.status === "complete") finish();
      })
      .catch(finish);
  });
}

async function sleep(ms) {
  await new Promise((r) => setTimeout(r, Math.max(0, Math.min(ms, 8000))));
}

async function executeCommand(method, params = {}) {
  switch (method) {
    case "tabs.list": {
      const { tabs, activeTabId } = await listTabsSummary();
      return { ok: true, backend: "chrome_extension", active_tab_id: activeTabId, count: tabs.length, tabs };
    }
    case "tabs.open": {
      const url = String(params.url || "").trim();
      if (!/^https?:\/\//i.test(url)) {
        throw new Error("tabs.open requires an http(s):// URL");
      }
      const tab = await chrome.tabs.create({ url, active: true });
      await waitForTabComplete(tab.id, 6000);
      await sendHello();
      return { ok: true, backend: "chrome_extension", tab_id: tab.id, url: tab.url || url, title: tab.title || "" };
    }
    case "tabs.navigate": {
      const url = String(params.url || "").trim();
      if (!/^https?:\/\//i.test(url)) {
        throw new Error("tabs.navigate requires an http(s):// URL");
      }
      const tab = await resolveTargetTab(params.tab_id);
      await chrome.tabs.update(tab.id, { url, active: true });
      await waitForTabComplete(tab.id, 6000);
      const refreshed = await chrome.tabs.get(tab.id);
      await sendHello();
      return { ok: true, backend: "chrome_extension", tab_id: refreshed.id, url: refreshed.url || url, title: refreshed.title || "" };
    }
    case "tabs.switch": {
      const tab = await resolveTargetTab(params.tab_id);
      await chrome.tabs.update(tab.id, { active: true });
      if (tab.windowId != null) {
        await chrome.windows.update(tab.windowId, { focused: true }).catch(() => {});
      }
      await sendHello();
      return { ok: true, backend: "chrome_extension", tab_id: tab.id, url: tab.url || "", title: tab.title || "" };
    }
    case "tabs.close": {
      const tab = await resolveTargetTab(params.tab_id);
      await chrome.tabs.remove(tab.id);
      await sendHello();
      return { ok: true, backend: "chrome_extension", closed_tab_id: tab.id };
    }
    case "tabs.screenshot": {
      const tab = await resolveTargetTab(params.tab_id);
      // A picture shows whatever is in front, which may be something private of the person's.
      if (!tab.active) throw new Error("That tab is not in front, so it cannot be pictured. Read it with browser_dom.");
      const format = params.format === "png" ? "png" : "jpeg";
      const quality = Math.min(Math.max(Number(params.quality || 70), 30), 95);
      const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, {
        format,
        ...(format === "jpeg" ? { quality } : {}),
      });
      const comma = dataUrl.indexOf(",");
      const dataBase64 = comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
      return {
        ok: true,
        backend: "chrome_extension",
        tab_id: tab.id,
        url: tab.url || "",
        title: tab.title || "",
        mime: format === "png" ? "image/png" : "image/jpeg",
        width: tab.width || null,
        height: tab.height || null,
        data_base64: dataBase64,
      };
    }
    case "page.dom": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const dom = await runContentMethod(tab.id, "snapshotDom", params);
      return { ...dom, tab_id: tab.id };
    }
    // The person shows how something is done. Kept across a restart of this worker, never longer than they show.
    case "record.start": {
      const startedAt = Date.now();
      showingCache = startedAt;
      await chrome.storage.session.set({ showing: startedAt });
      await watchTab((await resolveTargetTab()).id).catch(() => {});
      return { ok: true };
    }
    case "record.stop": {
      showingCache = null;
      await chrome.storage.session.remove("showing");
      for (const t of await chrome.tabs.query({ url: ["http://*/*", "https://*/*"] })) {
        chrome.scripting.executeScript({ target: { tabId: t.id, allFrames: true }, func: () => window.__taskmasterShow?.stop() }).catch(() => {});
      }
      return { ok: true };
    }
    case "page.read": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      return { ...(await runContentMethod(tab.id, "readPage", params)), tab_id: tab.id };
    }
    // These two run beside the page, not in it, so a site's script rules cannot stop them.
    case "page.commit":
    case "page.look": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const res = await runContentMethod(tab.id, method === "page.look" ? "readReceipt" : "readCommit", params);
      if (!res || res.ok === false) throw new Error(res?.error || "The page could not be read");
      return { ...res, tab_id: tab.id };
    }
    case "page.click": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      let res;
      try {
        res = await runContentMethod(tab.id, "clickElement", params);
      } catch (err) {
        // The click opened another page before it could answer.
        if (!/frame .*(removed|detached)|No frame|message channel|navigat/i.test(String(err?.message || err))) throw err;
        res = { ok: true, clicked: { label: String(params.text || "") }, navigated: true };
      }
      if (!res || res.ok === false) {
        throw new Error(res?.error || "Click failed");
      }
      if (params.dom_after) {
        await sleep(Number(params.wait_ms ?? 150));
        res.dom = await runContentMethod(tab.id, "snapshotDom", params);
      }
      return { ...res, backend: "chrome_extension", tab_id: tab.id };
    }
    case "page.fill": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const res = await runContentMethod(tab.id, "fillElement", params);
      if (!res || res.ok === false) {
        throw new Error(res?.error || "Fill failed");
      }
      if (params.dom_after) {
        await sleep(Number(params.wait_ms ?? 150));
        res.dom = await runContentMethod(tab.id, "snapshotDom", params);
      }
      return { ...res, backend: "chrome_extension", tab_id: tab.id };
    }
    case "page.upload": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const res = await runContentMethod(tab.id, "uploadFile", params);
      if (!res || res.ok === false) {
        throw new Error(res?.error || "File upload failed");
      }
      if (params.dom_after !== false) {
        await sleep(Number(params.wait_ms ?? 300));
        res.dom = await runContentMethod(tab.id, "snapshotDom", params);
      }
      return { ...res, backend: "chrome_extension", tab_id: tab.id };
    }
    case "page.download": {
      if (!chrome.downloads) {
        throw new Error("Chrome downloads API unavailable — reload the extension to grant downloads permission.");
      }
      const timeoutMs = Math.min(Math.max(Number(params.timeout_ms ?? 15000), 2000), 60000);
      const startedAfter = new Date(Date.now() - 1000).toISOString();
      let downloadId = null;
      if (params.url) {
        const url = String(params.url).trim();
        assertAutomatableUrl(url);
        downloadId = await chrome.downloads.download({ url, conflictAction: "uniquify" });
      } else {
        const tab = await resolveTargetTab(params.tab_id);
        assertAutomatableUrl(tab.url);
        const clickRes = await runContentMethod(tab.id, "clickElement", params);
        if (!clickRes || clickRes.ok === false) {
          throw new Error(clickRes?.error || "Download trigger click failed");
        }
      }
      // A large file may take long, as long as it keeps growing.
      let deadline = Date.now() + timeoutMs;
      const latest = Date.now() + 25000;
      let last = null;
      while (Date.now() < deadline) {
        const query = downloadId != null
          ? { id: downloadId }
          : { startedAfter, orderBy: ["-startTime"], limit: 5 };
        const items = await chrome.downloads.search(query);
        const done = items.find((it) => it.state === "complete" && it.filename);
        if (done) {
          return {
            ok: true,
            backend: "chrome_extension",
            path: done.filename,
            url: done.finalUrl || done.url,
            size: done.fileSize,
            mime: done.mime || "",
            state: done.state,
          };
        }
        const moving = items.find((it) => it.state === "in_progress");
        if (moving) {
          if (moving.bytesReceived > (last?.bytesReceived ?? -1)) deadline = Math.min(latest, Date.now() + Math.max(8000, timeoutMs));
          last = moving;
        }
        const failed = items.find((it) => it.state === "interrupted");
        if (failed) {
          throw new Error(`Download interrupted: ${failed.error || "unknown reason"}`);
        }
        await sleep(300);
      }
      if (last) {
        const of = last.totalBytes > 0 ? ` of ${last.totalBytes}` : "";
        throw new Error(
          last.paused
            ? `The download is paused in Chrome at ${last.bytesReceived}${of} bytes. The file is not complete.`
            : `The download has not finished: ${last.bytesReceived}${of} bytes so far. The file is not complete. Do not start it again; tell the person.`
        );
      }
      throw new Error("No download started. Nothing was saved.");
    }
    case "page.eval": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const js = String(params.js || params.expression || "").trim();
      if (!js) throw new Error("`js` expression is required for browser_eval");
      const results = await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        world: "MAIN",
        func: async (source) => {
          try {
            // eslint-disable-next-line no-eval
            const raw = await (0, eval)(source);
            if (raw === undefined) return { ok: true, value: null };
            const serialized = JSON.stringify(raw);
            if (serialized && serialized.length > 24000) {
              return { ok: true, truncated: true, value_preview: serialized.slice(0, 24000) };
            }
            return { ok: true, value: serialized ? JSON.parse(serialized) : null };
          } catch (err) {
            return { ok: false, error: String(err?.message || err) };
          }
        },
        args: [js],
      });
      const out = results?.[0]?.result;
      if (!out || out.ok === false) {
        throw new Error(out?.error || "Evaluation failed");
      }
      return out.truncated
        ? { ok: true, backend: "chrome_extension", truncated: true, value_preview: out.value_preview }
        : { ok: true, backend: "chrome_extension", value: out.value };
    }
    case "page.wait": {
      const tab = await resolveTargetTab(params.tab_id);
      assertAutomatableUrl(tab.url);
      const ms = Number(params.ms || 0);
      if (ms > 0) await sleep(ms);
      const needle = String(params.text || "").trim();
      const timeoutMs = Math.min(Math.max(Number(params.timeout_ms || 5000), 200), 15000);
      if (needle) {
        const res = await runContentMethod(tab.id, "waitForText", {
          text: params.text,
          timeout_ms: timeoutMs,
        });
        return res || { ok: false, matched_text: params.text, timed_out: true };
      }
      await sleep(180);
      return { ok: true, settled: true };
    }
    case "page.batch": {
      const steps = Array.isArray(params.steps) ? params.steps : [];
      if (steps.length === 0 || steps.length > 12) {
        throw new Error("browser_batch requires 1..12 steps");
      }
      // The tab a step opened or used stays the one for the steps after it.
      let tabId = params.tab_id ?? null;
      const results = [];
      let lastWasDom = false;
      for (let i = 0; i < steps.length; i += 1) {
        const step = { ...(tabId != null ? { tab_id: tabId } : {}), ...(steps[i] || {}) };
        const act = String(step.action || "").toLowerCase();
        lastWasDom = act === "dom";
        if (act === "open") {
          results.push({ step: i, action: act, result: await executeCommand("tabs.open", step) });
        } else if (act === "navigate") {
          results.push({ step: i, action: act, result: await executeCommand("tabs.navigate", step) });
        } else if (act === "switch") {
          results.push({ step: i, action: act, result: await executeCommand("tabs.switch", step) });
        } else if (act === "click") {
          results.push({ step: i, action: act, result: await executeCommand("page.click", { ...step, dom_after: false }) });
        } else if (act === "fill") {
          results.push({ step: i, action: act, result: await executeCommand("page.fill", { ...step, dom_after: false }) });
        } else if (act === "press" || act === "key") {
          const tab = await resolveTargetTab(step.tab_id);
          assertAutomatableUrl(tab.url);
          results.push({ step: i, action: act, result: await runContentMethod(tab.id, "pressKey", step) });
        } else if (act === "scroll") {
          const tab = await resolveTargetTab(step.tab_id);
          assertAutomatableUrl(tab.url);
          results.push({ step: i, action: act, result: await runContentMethod(tab.id, "scrollPage", step) });
        } else if (act === "wait") {
          results.push({ step: i, action: act, result: await executeCommand("page.wait", step) });
        } else if (act === "dom") {
          results.push({ step: i, action: act, result: await executeCommand("page.dom", step) });
        } else {
          throw new Error(`Unsupported batch action: ${act}`);
        }
        tabId = results[results.length - 1]?.result?.tab_id ?? step.tab_id ?? tabId;
      }
      const out = { ok: true, backend: "chrome_extension", steps_executed: results.length, results };
      if (tabId != null) out.tab_id = tabId;
      if (params.dom_after !== false && !lastWasDom) {
        await sleep(Number(params.wait_ms ?? 140));
        out.dom = await executeCommand("page.dom", {
          tab_id: tabId,
          filter: params.filter,
          include_text: params.include_text,
        });
      }
      return out;
    }
    default:
      throw new Error(`Unknown extension command: ${method}`);
  }
}

async function handleIncomingCommand(cmd) {
  const cfg = await loadSettings();
  busyCount += 1;
  updateBadge(cfg.paused);
  try {
    if (cfg.paused && cmd.method !== "tabs.list" && cmd.method !== "tabs.screenshot") {
      throw new Error("Chrome extension is paused by the user");
    }
    const result = await executeCommand(cmd.method, cmd.params || {});
    await postJson(
      "/api/extension/reply",
      { session_id: sessionId || "", id: cmd.id, ok: true, result },
      cfg
    );
  } catch (err) {
    await postJson(
      "/api/extension/reply",
      {
        session_id: sessionId || "",
        id: cmd.id,
        ok: false,
        error: String(err?.message || err || "Command failed"),
      },
      cfg
    ).catch(() => {});
  } finally {
    busyCount = Math.max(0, busyCount - 1);
    updateBadge(cfg.paused);
  }
}

function disconnectStream() {
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (streamAbort) {
    try {
      streamAbort.abort();
    } catch {
      // Ignore abort errors.
    }
    streamAbort = null;
  }
  connected = false;
  sessionId = null;
  lastHelloHash = "";
  updateBadge(false);
}

function scheduleReconnect() {
  if (reconnectTimer) return;
  const delay = reconnectDelayMs;
  reconnectDelayMs =
    reconnectDelayMs < 15000
      ? Math.min(reconnectDelayMs * 2, 15000)
      : Math.min(reconnectDelayMs * 2, 60000);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connectStream();
  }, delay);
}

async function connectStream() {
  const cfg = await loadSettings();
  if (!cfg.token) {
    disconnectStream();
    lastError = "";
    return;
  }
  if (streamAbort) {
    return;
  }

  const controller = new AbortController();
  streamAbort = controller;
  try {
    const url = `${cfg.daemonUrl}/api/extension/stream?version=${encodeURIComponent(EXT_VERSION)}&browser=Chrome`;
    const resp = await fetch(url, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${cfg.token}`,
        Accept: "text/event-stream",
      },
      signal: controller.signal,
    });
    if (!resp.ok || !resp.body) {
      throw new Error(`Stream refused (HTTP ${resp.status})`);
    }
    connected = true;
    lastError = "";
    reconnectDelayMs = 1000;
    updateBadge(cfg.paused);

    const reader = resp.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    let eventName = "";
    let dataLines = [];

    const flushEvent = () => {
      if (dataLines.length === 0) {
        eventName = "";
        return;
      }
      const rawData = dataLines.join("\n");
      const ev = eventName || "message";
      eventName = "";
      dataLines = [];
      if (ev === "connected") {
        try {
          const parsed = JSON.parse(rawData);
          sessionId = parsed.session_id || null;
          lastHelloHash = "";
          sendHello(true);
        } catch {
          // Ignore malformed connected frame.
        }
      } else if (ev === "cmd") {
        try {
          const cmd = JSON.parse(rawData);
          handleIncomingCommand(cmd);
        } catch {
          // Ignore malformed cmd frame.
        }
      }
    };

    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let idx;
      while ((idx = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, idx).replace(/\r$/, "");
        buffer = buffer.slice(idx + 1);
        if (line === "") {
          flushEvent();
        } else if (line.startsWith("event:")) {
          eventName = line.slice(6).trim();
        } else if (line.startsWith("data:")) {
          dataLines.push(line.slice(5).trimStart());
        }
      }
    }
  } catch (err) {
    if (!controller.signal.aborted) {
      lastError = String(err?.message || err || "Connection dropped");
    }
  } finally {
    if (streamAbort === controller) {
      streamAbort = null;
      connected = false;
      sessionId = null;
      updateBadge(false);
      const latest = await loadSettings();
      if (latest.token) {
        scheduleReconnect();
      }
    }
  }
}

async function pairWithCodeOrLink(daemonUrlInput, credentialInput) {
  let daemonUrl = String(daemonUrlInput || DEFAULT_DAEMON_URL).trim().replace(/\/+$/, "");
  let code = String(credentialInput || "").trim();

  // Support pasting a full pairing link like http://127.0.0.1:4310/pair#code=ABCD-1234
  if (/^https?:\/\//i.test(code)) {
    try {
      const parsed = new URL(code);
      daemonUrl = parsed.origin;
      const hashParams = new URLSearchParams(parsed.hash.replace(/^#/, ""));
      const queryCode = parsed.searchParams.get("code");
      code = hashParams.get("code") || queryCode || code;
    } catch {
      // Fall through as literal token/code.
    }
  }

  let token = code;
  // Exchange short pairing code via /api/pair; if already a raw daemon bearer token (>32 hex chars), test /api/extension/status directly.
  if (code.length <= 32 || code.includes("-")) {
    const resp = await fetch(`${daemonUrl}/api/pair`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code, label: "Chrome Extension", kind: "browser" }),
    });
    const body = await resp.json().catch(() => ({}));
    if (!resp.ok || !body.token) {
      throw new Error(body.error || `Pairing failed (HTTP ${resp.status})`);
    }
    token = body.token;
  } else {
    const verify = await fetch(`${daemonUrl}/api/extension/status`, {
      headers: { Authorization: `Bearer ${token}` },
    });
    if (!verify.ok) {
      throw new Error(`Token rejected (HTTP ${verify.status})`);
    }
  }

  await chrome.storage.local.set({ daemonUrl, token });
  disconnectStream();
  reconnectDelayMs = 1000;
  connectStream();
  return { ok: true, daemonUrl };
}

chrome.runtime.onInstalled.addListener(() => {
  chrome.alarms.create(KEEPALIVE_ALARM, { periodInMinutes: 0.5 });
  connectStream();
});

chrome.runtime.onStartup.addListener(() => {
  chrome.alarms.create(KEEPALIVE_ALARM, { periodInMinutes: 0.5 });
  connectStream();
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === KEEPALIVE_ALARM) {
    if (!connected && !streamAbort && !reconnectTimer) {
      connectStream();
    } else if (connected) {
      sendHello(false);
    }
  }
});

chrome.tabs.onCreated.addListener(scheduleTabSync);
chrome.tabs.onRemoved.addListener(scheduleTabSync);
chrome.tabs.onActivated.addListener(scheduleTabSync);
const LONGEST_SHOW_MS = 20 * 60 * 1000;

async function getShowing() {
  if (showingCache === undefined) {
    const { showing } = await chrome.storage.session.get("showing");
    showingCache = typeof showing === "number" ? showing : null;
  }
  if (showingCache && Date.now() - showingCache > LONGEST_SHOW_MS) {
    showingCache = null;
  }
  return showingCache;
}

/** Only the tab in front, and only while something is shown. Taskmaster's own page is left out. */
async function watchTab(tabId) {
  const showing = await getShowing();
  if (!showing) return;
  const tab = await chrome.tabs.get(tabId);
  if (!tab.active || tab.incognito || !/^https?:/i.test(tab.url || "") || new URL(tab.url).host === new URL((await loadSettings()).daemonUrl).host) return;
  await chrome.scripting.executeScript({ target: { tabId, allFrames: true }, files: ["show.js"] });
}
chrome.tabs.onActivated.addListener(({ tabId }) => void watchTab(tabId).catch(() => {}));

chrome.tabs.onUpdated.addListener((id, info) => {
  if (info.status === "complete") void watchTab(id).catch(() => {});
  if (info.status === "complete" || info.title || info.url) {
    scheduleTabSync();
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  (async () => {
    const cfg = await loadSettings();
    if (msg.type === "get_state") {
      const { tabs, activeTabId } = await listTabsSummary();
      let remoteStatus = null;
      if (cfg.token) {
        try {
          const r = await fetch(`${cfg.daemonUrl}/api/extension/status`, {
            headers: { Authorization: `Bearer ${cfg.token}` },
          });
          if (r.ok) remoteStatus = (await r.json())?.status || null;
        } catch {
          // Daemon may be offline.
        }
      }
      sendResponse({
        ok: true,
        connected,
        paired: Boolean(cfg.token),
        paused: cfg.paused,
        daemonUrl: cfg.daemonUrl,
        lastError,
        sessionId,
        activeTabId,
        tabs,
        remoteStatus,
      });
    } else if (msg.type === "seen") {
      const showing = await getShowing();
      if (showing) await postJson("/api/extension/seen", msg.seen, cfg);
      sendResponse({ ok: true });
    } else if (msg.type === "pair") {
      const res = await pairWithCodeOrLink(msg.daemonUrl, msg.credential);
      sendResponse(res);
    } else if (msg.type === "disconnect") {
      disconnectStream();
      await chrome.storage.local.set({ token: "" });
      lastError = "";
      sendResponse({ ok: true });
    } else if (msg.type === "set_paused") {
      const paused = Boolean(msg.paused);
      await chrome.storage.local.set({ paused });
      updateBadge(paused);
      if (cfg.token) {
        await postJson("/api/extension/config", { paused }, cfg).catch(() => {});
        await sendHello();
      }
      sendResponse({ ok: true, paused });
    } else if (msg.type === "save_config") {
      const res = await postJson("/api/extension/config", msg.patch || {}, cfg);
      sendResponse({ ok: true, status: res.status });
    } else if (msg.type === "switch_tab") {
      await executeCommand("tabs.switch", { tab_id: msg.tabId });
      sendResponse({ ok: true });
    } else if (msg.type === "reconnect") {
      disconnectStream();
      reconnectDelayMs = 1000;
      connectStream();
      sendResponse({ ok: true });
    } else {
      sendResponse({ ok: false, error: "Unknown message" });
    }
  })().catch((err) => {
    sendResponse({ ok: false, error: String(err?.message || err) });
  });
  return true;
});

connectStream();
