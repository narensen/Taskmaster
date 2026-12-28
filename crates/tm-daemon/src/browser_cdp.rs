//! Native Chrome DevTools Protocol (CDP) DOM bridge for Virtual Computer.
//!
//! Connects over loopback (`http://127.0.0.1:9222`) to the isolated Chrome instance running
//! inside Taskmaster's Virtual Computer (`Xvfb`) and exposes ultra-fast (~10–25ms) DOM
//! inspection and interaction MCP tools:
//! - `browser_dom`: list visible interactive elements (`idx`, `tag`, `role`, `label`, `selector`, `0–1000` coords) + page text across document, open shadow roots, and same-origin iframes.
//! - `browser_click`: click any element by `idx`, CSS `selector`, or visible `text` using real CDP mouse events, with optional `dom_after`.
//! - `browser_fill`: focus + clear + insert arbitrary text (including React/contenteditable/Unicode/newlines) via CDP `Input.insertText` + optional `Enter` submit and `dom_after`.
//! - `browser_batch`: execute up to 12 browser steps (`open`, `navigate`, `switch`, `click`, `fill`, `press`, `scroll`, `wait`, `dom`) over a single CDP WebSocket connection.
//! - `browser_eval`: run JavaScript in the active tab and return JSON.
//! - `browser_tabs`: list, switch, open, navigate, or close tabs in Virtual Chrome.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tokio_tungstenite::tungstenite::Message;

use crate::commit_gate::{Commit, CommitGate, Refused};
use crate::outcome::{PageView, Receipt};
use crate::chrome_extension::{
    BrowserActionConfirmer, ChromeExtensionHub, enrich_challenge_handoff,
    sensitive_browser_action_reason,
};
use crate::virtual_desktop::virtual_cdp_port;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdpTarget {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(rename = "type", default)]
    pub target_type: String,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub ws_url: String,
}

fn cdp_base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn cdp_agent(timeout_ms: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(800))
        .timeout(Duration::from_millis(timeout_ms))
        .build()
}

/// Quick probe: is a loopback CDP Chrome endpoint currently listening?
pub fn is_cdp_reachable(port: u16) -> bool {
    let url = format!("{}/json/version", cdp_base_url(port));
    cdp_agent(600).get(&url).call().is_ok()
}

/// List open top-level `page` tabs exposed by Chrome CDP.
pub fn list_page_targets(port: u16) -> anyhow::Result<Vec<CdpTarget>> {
    let url = format!("{}/json/list", cdp_base_url(port));
    let resp = cdp_agent(2500)
        .get(&url)
        .call()
        .with_context(|| format!("Chrome CDP not reachable on 127.0.0.1:{port} (launch a page in Virtual Computer first)"))?;
    let all: Vec<CdpTarget> = resp.into_json().context("invalid JSON from Chrome CDP /json/list")?;
    Ok(all
        .into_iter()
        .filter(|t| {
            t.target_type == "page"
                && !t.ws_url.is_empty()
                && !t.url.starts_with("devtools://")
                && !t.url.starts_with("chrome-extension://")
        })
        .collect())
}

fn activate_target_http(port: u16, id: &str) -> anyhow::Result<()> {
    let url = format!("{}/json/activate/{id}", cdp_base_url(port));
    cdp_agent(2000).get(&url).call().context("failed to activate Chrome tab")?;
    Ok(())
}

fn close_target_http(port: u16, id: &str) -> anyhow::Result<()> {
    let url = format!("{}/json/close/{id}", cdp_base_url(port));
    cdp_agent(2000).get(&url).call().context("failed to close Chrome tab")?;
    Ok(())
}

fn open_target_http(port: u16, target_url: &str) -> anyhow::Result<CdpTarget> {
    let encoded = crate::search::build_url("", target_url);
    // `build_url("", url)` returns `?q=<encoded>` — strip the `?q=` prefix for `/json/new?<url>`.
    let enc_url = encoded.strip_prefix("?q=").unwrap_or(target_url);
    let endpoint = format!("{}/json/new?{enc_url}", cdp_base_url(port));
    // Chrome >=111 requires PUT for /json/new (falls back to GET on older Chromium).
    let resp = match cdp_agent(3000).put(&endpoint).call() {
        Ok(r) => r,
        Err(_) => cdp_agent(3000)
            .get(&endpoint)
            .call()
            .context("failed to open new Chrome tab via CDP")?,
    };
    resp.into_json().context("invalid JSON from Chrome /json/new")
}

struct PooledCdp {
    tab_id: String,
    ws_url: String,
    page: CdpPage,
}

#[derive(Debug, Clone)]
struct DownloadEvent {
    guid: String,
    filename: String,
    state: String,
    received_bytes: u64,
}

/// Persistent or per-call CDP WebSocket session bound to one page tab.
struct CdpPage {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next_id: u64,
    monitoring_enabled: bool,
    events: Vec<String>,
    downloads: Vec<DownloadEvent>,
}

impl CdpPage {
    async fn connect(ws_url: &str) -> anyhow::Result<Self> {
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(4),
            tokio_tungstenite::connect_async(ws_url),
        )
        .await
        .context("timed out connecting to Chrome tab WebSocket")?
        .context("could not connect to Chrome tab WebSocket")?;
        Ok(Self {
            socket,
            next_id: 0,
            monitoring_enabled: false,
            events: Vec::new(),
            downloads: Vec::new(),
        })
    }

    fn record_event(&mut self, val: &Value) {
        let Some(method) = val.get("method").and_then(Value::as_str) else {
            return;
        };
        let params = val.get("params").unwrap_or(&Value::Null);
        let msg = match method {
            "Runtime.exceptionThrown" => {
                let desc = params
                    .pointer("/exceptionDetails/exception/description")
                    .or_else(|| params.pointer("/exceptionDetails/text"))
                    .and_then(Value::as_str)
                    .unwrap_or("uncaught exception");
                Some(format!("JS error: {}", clip_cdp_msg(desc, 160)))
            }
            "Runtime.consoleAPICalled" => {
                if params.get("type").and_then(Value::as_str) != Some("error") {
                    return;
                }
                let joined = params
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| {
                                a.get("value")
                                    .and_then(Value::as_str)
                                    .or_else(|| a.get("description").and_then(Value::as_str))
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if joined.trim().is_empty() {
                    return;
                }
                Some(format!("Console error: {}", clip_cdp_msg(&joined, 160)))
            }
            "Network.responseReceived" => {
                let status = params.pointer("/response/status").and_then(Value::as_u64).unwrap_or(0);
                if status < 400 {
                    return;
                }
                let url = params.pointer("/response/url").and_then(Value::as_str).unwrap_or("");
                if url.ends_with("/favicon.ico") && status == 404 {
                    return;
                }
                Some(format!("HTTP {status}: {}", clip_cdp_msg(url, 120)))
            }
            "Network.loadingFailed" => {
                if params.get("canceled").and_then(Value::as_bool) == Some(true) {
                    return;
                }
                let err_txt = params.get("errorText").and_then(Value::as_str).unwrap_or("failed");
                Some(format!("Network error: {}", clip_cdp_msg(err_txt, 120)))
            }
            "Browser.downloadWillBegin" | "Page.downloadWillBegin" => {
                let guid = params.get("guid").and_then(Value::as_str).unwrap_or("").to_string();
                let filename = params
                    .get("suggestedFilename")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !guid.is_empty() {
                    if let Some(ex) = self.downloads.iter_mut().find(|d| d.guid == guid) {
                        if !filename.is_empty() {
                            ex.filename = filename;
                        }
                    } else {
                        if self.downloads.len() >= 20 {
                            self.downloads.remove(0);
                        }
                        self.downloads.push(DownloadEvent {
                            guid,
                            filename,
                            state: "inProgress".into(),
                            received_bytes: 0,
                        });
                    }
                }
                None
            }
            "Browser.downloadProgress" | "Page.downloadProgress" => {
                let guid = params.get("guid").and_then(Value::as_str).unwrap_or("").to_string();
                let st = params.get("state").and_then(Value::as_str).unwrap_or("inProgress").to_string();
                let bytes = params.get("receivedBytes").and_then(Value::as_u64).unwrap_or(0);
                if !guid.is_empty() {
                    if let Some(ex) = self.downloads.iter_mut().find(|d| d.guid == guid) {
                        ex.state = st;
                        ex.received_bytes = bytes;
                    } else {
                        if self.downloads.len() >= 20 {
                            self.downloads.remove(0);
                        }
                        self.downloads.push(DownloadEvent {
                            guid,
                            filename: String::new(),
                            state: st,
                            received_bytes: bytes,
                        });
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(m) = msg {
            if self.events.len() >= 15 {
                self.events.remove(0);
            }
            self.events.push(m);
        }
    }

    fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.events)
    }

    async fn enable_monitoring(&mut self) {
        if self.monitoring_enabled {
            return;
        }
        let _ = self.call("Runtime.enable", json!({})).await;
        let _ = self.call("Network.enable", json!({})).await;
        self.monitoring_enabled = true;
    }

    async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.socket
            .send(Message::Text(msg.to_string().into()))
            .await
            .with_context(|| format!("failed sending CDP `{method}`"))?;
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                bail!("Chrome CDP timed out waiting for `{method}`");
            }
            let next = tokio::time::timeout(left, self.socket.next())
                .await
                .with_context(|| format!("Chrome CDP timed out on `{method}`"))?;
            let Some(frame) = next else {
                bail!("Chrome CDP closed connection during `{method}`");
            };
            let Message::Text(text) = frame? else { continue };
            let Ok(val) = serde_json::from_str::<Value>(&text) else { continue };
            if val.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = val.get("error") {
                    bail!("Chrome CDP `{method}` error: {err}");
                }
                return Ok(val.get("result").cloned().unwrap_or(Value::Null));
            }
            self.record_event(&val);
        }
    }

    async fn eval_json(&mut self, expr: &str) -> anyhow::Result<Value> {
        let res = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "userGesture": true,
                }),
            )
            .await?;
        if let Some(exc) = res.get("exceptionDetails") {
            let desc = exc
                .pointer("/exception/description")
                .or_else(|| exc.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("JS exception");
            bail!("Page JS error: {desc}");
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    async fn eval_remote_object(&mut self, expr: &str) -> anyhow::Result<Option<String>> {
        let res = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "awaitPromise": true,
                    "returnByValue": false,
                    "userGesture": true,
                }),
            )
            .await?;
        if let Some(exc) = res.get("exceptionDetails") {
            let desc = exc
                .pointer("/exception/description")
                .or_else(|| exc.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("JS exception");
            bail!("Page JS error: {desc}");
        }
        Ok(res.pointer("/result/objectId").and_then(Value::as_str).map(str::to_string))
    }

    async fn dispatch_click(&mut self, x: f64, y: f64) -> anyhow::Result<()> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y, "button": "none" }),
        )
        .await?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;
        Ok(())
    }

    async fn dispatch_key(&mut self, combo: &str) -> anyhow::Result<()> {
        let (modifiers, key_tok) = parse_cdp_key_combo(combo)?;
        let (key, code, vk, text) = cdp_key_spec(&key_tok)?;
        let mut down = json!({
            "type": "rawKeyDown",
            "key": key,
            "code": code,
            "windowsVirtualKeyCode": vk,
            "nativeVirtualKeyCode": vk,
            "modifiers": modifiers,
        });
        if modifiers == 0 && !text.is_empty() {
            down["text"] = Value::String(text.clone());
        }
        self.call("Input.dispatchKeyEvent", down).await?;
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
                "modifiers": modifiers,
            }),
        )
        .await?;
        Ok(())
    }

    async fn dispatch_scroll(&mut self, delta_x: f64, delta_y: f64, x: f64, y: f64) -> anyhow::Result<()> {
        self.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseWheel",
                "x": x,
                "y": y,
                "deltaX": delta_x,
                "deltaY": delta_y,
            }),
        )
        .await?;
        Ok(())
    }

    async fn wait_ready(&mut self, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(200, 8000));
        while Instant::now() < deadline {
            if let Ok(state) = self.eval_json("document.readyState").await
                && matches!(state.as_str(), Some("interactive" | "complete"))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    }

    /// Wait in-page until `document.readyState !== 'loading'` and structural DOM mutations
    /// have gone quiet for `quiet_ms`, returning early on fast pages instead of fixed sleeps.
    async fn wait_dom_settled(&mut self, max_wait_ms: u64, quiet_ms: u64) -> bool {
        let max_ms = max_wait_ms.clamp(120, 8000);
        let q_ms = quiet_ms.clamp(50, 1500);
        let expr = format!(
            "(function(){{ return new Promise(function(resolve){{ \
                var done = false; var tQuiet = null; var tMax = null; var obs = null; \
                function finish(s){{ if(done) return; done = true; try{{ if(obs) obs.disconnect(); }}catch(e){{}} clearTimeout(tQuiet); clearTimeout(tMax); resolve(Boolean(s)); }} \
                function bump(){{ clearTimeout(tQuiet); tQuiet = setTimeout(function(){{ if(document.readyState !== 'loading') finish(true); }}, {q_ms}); }} \
                tMax = setTimeout(function(){{ finish(false); }}, {max_ms}); \
                try {{ var target = document.body || document.documentElement; \
                  if(target) {{ obs = new MutationObserver(bump); obs.observe(target, {{ childList: true, subtree: true, characterData: true }}); }} \
                }} catch(e) {{}} \
                bump(); \
            }}); }})()"
        );
        self.eval_json(&expr).await.ok().and_then(|v| v.as_bool()).unwrap_or(false)
    }
}

fn clip_cdp_msg(s: &str, max_chars: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (i, ch) in flat.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn parse_cdp_key_combo(combo: &str) -> anyhow::Result<(u32, String)> {
    let mut modifiers = 0u32;
    let mut key_tok = String::new();
    for raw in combo.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match raw.to_ascii_lowercase().as_str() {
            "alt" => modifiers |= 1,
            "ctrl" | "control" => modifiers |= 2,
            "meta" | "super" | "cmd" | "win" => modifiers |= 4,
            "shift" => modifiers |= 8,
            _ => key_tok = raw.to_string(),
        }
    }
    if key_tok.is_empty() {
        bail!("invalid key specification `{combo}`");
    }
    Ok((modifiers, key_tok))
}

fn cdp_key_spec(tok: &str) -> anyhow::Result<(String, String, u32, String)> {
    let low = tok.to_ascii_lowercase();
    let mapped = match low.as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, "\r"),
        "tab" => ("Tab", "Tab", 9, "\t"),
        "esc" | "escape" => ("Escape", "Escape", 27, ""),
        "backspace" => ("Backspace", "Backspace", 8, ""),
        "delete" | "del" => ("Delete", "Delete", 46, ""),
        "space" => (" ", "Space", 32, " "),
        "up" | "arrowup" => ("ArrowUp", "ArrowUp", 38, ""),
        "down" | "arrowdown" => ("ArrowDown", "ArrowDown", 40, ""),
        "left" | "arrowleft" => ("ArrowLeft", "ArrowLeft", 37, ""),
        "right" | "arrowright" => ("ArrowRight", "ArrowRight", 39, ""),
        "home" => ("Home", "Home", 36, ""),
        "end" => ("End", "End", 35, ""),
        "pageup" | "pgup" => ("PageUp", "PageUp", 33, ""),
        "pagedown" | "pgdn" => ("PageDown", "PageDown", 34, ""),
        _ if tok.len() == 1 => {
            let ch = tok.chars().next().unwrap();
            if ch.is_ascii_alphabetic() {
                let up = ch.to_ascii_uppercase();
                let vk = up as u32;
                return Ok((
                    tok.to_string(),
                    format!("Key{up}"),
                    vk,
                    tok.to_string(),
                ));
            }
            if ch.is_ascii_digit() {
                return Ok((
                    tok.to_string(),
                    format!("Digit{ch}"),
                    ch as u32,
                    tok.to_string(),
                ));
            }
            return Ok((tok.to_string(), tok.to_string(), 0, tok.to_string()));
        }
        _ => bail!("unsupported key `{tok}` for CDP dispatch"),
    };
    Ok((
        mapped.0.to_string(),
        mapped.1.to_string(),
        mapped.2,
        mapped.3.to_string(),
    ))
}

/// Shared JS helper snippet (injected inside `DOM_SNAPSHOT_JS` and `LOCATE_ELEMENT_JS`)
/// to traverse the main document, open `shadowRoot` trees, and same-origin `iframe` documents
/// while computing top-level viewport coordinate offsets.
const COLLECT_ROOTS_JS: &str = r#"
  function collectRoots() {
    const roots = [];
    const seenDocs = new Set([document]);
    let visitedNodes = 0;
    function visit(root, doc, ox, oy, depth) {
      if (!root || depth > 4 || visitedNodes > 6000) return;
      roots.push({ root, doc, ox, oy });
      let nodes = [];
      try { nodes = root.querySelectorAll('*'); } catch (e) { return; }
      const cap = Math.min(nodes.length, 6000 - visitedNodes);
      for (let i = 0; i < cap; i++) {
        visitedNodes++;
        const el = nodes[i];
        if (el.shadowRoot) {
          visit(el.shadowRoot, doc, ox, oy, depth + 1);
        }
        if (el.tagName === 'IFRAME') {
          try {
            const idoc = el.contentDocument;
            if (idoc && !seenDocs.has(idoc)) {
              seenDocs.add(idoc);
              const fr = el.getBoundingClientRect();
              if (fr.width >= 4 && fr.height >= 4) {
                visit(idoc, idoc, ox + fr.left, oy + fr.top, depth + 1);
              }
            }
          } catch (e) {}
        }
      }
    }
    visit(document, document, 0, 0, 0);
    return roots;
  }
"#;

/// JavaScript executed inside the active Chrome tab to stamp `data-tm-idx` on visible
/// interactive elements (across document, open shadow roots, and same-origin iframes)
/// and return a compact structured DOM map + viewport `0–1000` coords.
const DOM_SNAPSHOT_JS: &str = r#"(function(filterStr, maxEls, includeText) {
  const filter = (filterStr || '').trim().toLowerCase();
  const limit = Math.max(10, Math.min(150, maxEls || 80));
  const vw = window.innerWidth || 1920;
  const vh = window.innerHeight || 1080;
__COLLECT_ROOTS__
  const roots = collectRoots();

  // Clear previous transient index markers across all reachable roots.
  for (const r of roots) {
    try { r.root.querySelectorAll('[data-tm-idx]').forEach(el => el.removeAttribute('data-tm-idx')); } catch (e) {}
  }

  const selector = [
    'a[href]', 'button', 'input:not([type="hidden"])', 'textarea', 'select',
    '[role="button"]', '[role="link"]', '[role="textbox"]', '[role="searchbox"]',
    '[role="combobox"]', '[role="menuitem"]', '[role="tab"]', '[role="option"]',
    '[role="checkbox"]', '[role="switch"]', '[contenteditable="true"]',
    '[contenteditable=""]', '[data-testid]', '[aria-label]'
  ].join(',');

  function isVisible(el, doc, ox, oy) {
    const win = (doc && doc.defaultView) || window;
    const st = win.getComputedStyle(el);
    if (!st || st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.height < 4) return false;
    if (r.bottom + oy < 0 || r.right + ox < 0 || r.top + oy > vh || r.left + ox > vw) return false;
    return true;
  }

  function bestLabel(el, doc) {
    const aria = el.getAttribute('aria-label') || '';
    const ph = el.getAttribute('placeholder') || '';
    const title = el.getAttribute('title') || '';
    const alt = el.getAttribute('alt') || '';
    let labelText = '';
    if (el.id && doc) {
      const lab = doc.querySelector('label[for="' + CSS.escape(el.id) + '"]');
      if (lab) labelText = (lab.innerText || '').trim();
    }
    const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
    const raw = aria || labelText || ph || txt || title || alt || el.getAttribute('name') || '';
    return raw.slice(0, 90);
  }

  function bestSelector(el, idx, inNested) {
    if (!inNested) {
      if (el.id && /^[A-Za-z_][A-Za-z0-9_:-]*$/.test(el.id)) return '#' + el.id;
      const dt = el.getAttribute('data-testid');
      if (dt) return '[data-testid="' + dt.replace(/"/g, '\\"') + '"]';
    }
    return '[data-tm-idx="' + idx + '"]';
  }

  const seen = new Set();
  const elements = [];
  let idx = 1;
  for (const rt of roots) {
    if (elements.length >= limit) break;
    let found = [];
    try { found = rt.root.querySelectorAll(selector); } catch (e) { continue; }
    const inNested = rt.root !== document;
    for (const el of found) {
      if (elements.length >= limit) break;
      if (seen.has(el) || !isVisible(el, rt.doc, rt.ox, rt.oy)) continue;
      const tag = el.tagName.toLowerCase();
      const role = el.getAttribute('role') || '';
      const type = el.getAttribute('type') || '';
      const isEditable = el.isContentEditable || tag === 'input' || tag === 'textarea' || tag === 'select';
      const isInteractive = isEditable || tag === 'a' || tag === 'button' ||
        ['button','link','textbox','searchbox','combobox','menuitem','tab','option','checkbox','switch'].includes(role);
      if (!isInteractive) continue;

      const label = bestLabel(el, rt.doc);
      if (!label && !isEditable) continue;

      const r = el.getBoundingClientRect();
      const cx = r.left + rt.ox + r.width / 2;
      const cy = r.top + rt.oy + r.height / 2;
      const nx = Math.max(0, Math.min(999, Math.round((cx / vw) * 1000)));
      const ny = Math.max(0, Math.min(999, Math.round((cy / vh) * 1000)));

      let val = '';
      if (tag === 'input' && type.toLowerCase() === 'password') {
        val = el.value ? '[password]' : '';
      } else if (tag === 'input' || tag === 'textarea' || tag === 'select') {
        val = String(el.value || '').slice(0, 80);
      } else if (el.isContentEditable) {
        val = (el.innerText || '').trim().slice(0, 80);
      }

      if (filter) {
        const hay = (label + ' ' + tag + ' ' + role + ' ' + type + ' ' + val + ' ' + (el.getAttribute('href') || '')).toLowerCase();
        if (!hay.includes(filter)) continue;
      }

      seen.add(el);
      el.setAttribute('data-tm-idx', String(idx));
      const item = {
        idx,
        tag,
        label,
        nx,
        ny,
        selector: bestSelector(el, idx, inNested),
      };
      if (role) item.role = role;
      if (type) item.type = type;
      if (val) item.value = val;
      if (el.isContentEditable) item.editable = true;
      if (rt.doc && rt.doc.activeElement === el) item.focused = true;
      if (inNested) item.nested = true;
      elements.push(item);
      idx++;
    }
  }

  let pageText = '';
  if (includeText) {
    pageText = (document.body ? (document.body.innerText || '') : '')
      .replace(/\n{3,}/g, '\n\n')
      .trim();
    if (pageText.length < 1400) {
      for (const rt of roots) {
        if (rt.doc !== document && rt.doc.body) {
          const sub = (rt.doc.body.innerText || '').replace(/\n{3,}/g, '\n\n').trim();
          if (sub) pageText = (pageText ? pageText + '\n' + sub : sub);
          if (pageText.length >= 1400) break;
        }
      }
    }
    pageText = pageText.slice(0, 1400);
  }

  return {
    url: location.href,
    title: document.title || '',
    viewport: { w: vw, h: vh, dpr: Number(window.devicePixelRatio || 1), scrollY: Math.round(window.scrollY || 0), scrollHeight: Math.round((document.documentElement && document.documentElement.scrollHeight) || vh) },
    count: elements.length,
    elements,
    page_text: pageText,
  };
})"#;

/// JavaScript to locate one element by `idx`, CSS `selector`, or visible `text`/`label`
/// across main document, open shadow roots, and same-origin iframes, scroll it into view,
/// focus it, and return its exact top-level viewport click coordinates.
const LOCATE_ELEMENT_JS: &str = r#"(function(idx, selector, textQuery, editableOnly, enterText) {
__COLLECT_ROOTS__
__COMMIT__
  const roots = collectRoots();
  function frameOffset(doc) {
    let ox = 0, oy = 0, d = doc;
    try {
      while (d && d !== document && d.defaultView && d.defaultView.frameElement) {
        const fe = d.defaultView.frameElement;
        const fr = fe.getBoundingClientRect();
        ox += fr.left;
        oy += fr.top;
        d = fe.ownerDocument;
      }
    } catch (e) {}
    return { ox, oy };
  }

  let el = null;
  if (idx !== null && idx !== undefined) {
    for (const rt of roots) {
      el = rt.root.querySelector('[data-tm-idx="' + idx + '"]');
      if (el) break;
    }
  }
  if (!el && selector) {
    for (const rt of roots) {
      try { el = rt.root.querySelector(selector); } catch (e) {}
      if (el) break;
    }
  }
  if (!el && textQuery) {
    const q = textQuery.trim().toLowerCase();
    const sel = editableOnly
      ? 'input:not([type="hidden"]),textarea,[contenteditable="true"],[contenteditable=""],[role="textbox"],[role="searchbox"],[role="combobox"]'
      : 'a,button,input:not([type="hidden"]),textarea,select,[role="button"],[role="link"],[role="textbox"],[role="searchbox"],[role="combobox"],[role="menuitem"],[role="tab"],[contenteditable="true"],[aria-label]';
    let bestScore = -1;
    for (const rt of roots) {
      const win = (rt.doc && rt.doc.defaultView) || window;
      let candidates = [];
      try { candidates = Array.from(rt.root.querySelectorAll(sel)); } catch (e) { continue; }
      for (const c of candidates) {
        const st = win.getComputedStyle(c);
        if (!st || st.display === 'none' || st.visibility === 'hidden') continue;
        const r = c.getBoundingClientRect();
        if (r.width < 4 || r.height < 4) continue;
        const parts = [
          c.getAttribute('aria-label') || '',
          c.getAttribute('placeholder') || '',
          c.getAttribute('title') || '',
          c.getAttribute('name') || '',
          (c.innerText || c.textContent || '').replace(/\s+/g, ' ').trim(),
        ];
        if (c.id && rt.doc) {
          const lab = rt.doc.querySelector('label[for="' + CSS.escape(c.id) + '"]');
          if (lab) parts.push((lab.innerText || '').trim());
        }
        let score = -1;
        for (const p of parts) {
          const lp = p.toLowerCase();
          if (!lp) continue;
          if (lp === q) score = Math.max(score, 100);
          else if (lp.startsWith(q)) score = Math.max(score, 80);
          else if (lp.includes(q)) score = Math.max(score, 60);
        }
        if (score > bestScore) {
          bestScore = score;
          el = c;
        }
      }
    }
  }
  if (!el) return { found: false };
  try {
    let cur = el.ownerDocument;
    while (cur && cur !== document && cur.defaultView && cur.defaultView.frameElement) {
      cur.defaultView.frameElement.scrollIntoView({ behavior: 'instant', block: 'nearest', inline: 'nearest' });
      cur = cur.defaultView.frameElement.ownerDocument;
    }
  } catch (e) {}
  el.scrollIntoView({ behavior: 'instant', block: 'center', inline: 'center' });
  const off = frameOffset(el.ownerDocument);
  const r = el.getBoundingClientRect();
  const vw = window.innerWidth || 1920;
  const vh = window.innerHeight || 1080;
  const cx = Math.max(1, Math.min(vw - 1, r.left + off.ox + r.width / 2));
  const cy = Math.max(1, Math.min(vh - 1, r.top + off.oy + r.height / 2));
  try { el.focus({ preventScroll: true }); } catch (e) {}
  return {
    found: true,
    commit: commitOf(el, enterText !== null, enterText),
    tag: el.tagName.toLowerCase(),
    type: el.getAttribute('type') || '',
    editable: Boolean(el.isContentEditable || ['INPUT', 'TEXTAREA'].includes(el.tagName)),
    label: (el.getAttribute('aria-label') || el.getAttribute('placeholder') || (el.innerText || '').trim()).slice(0, 80),
    x: cx,
    y: cy,
    nx: Math.round((cx / vw) * 1000),
    ny: Math.round((cy / vh) * 1000),
  };
})"#;

fn render_dom_snapshot_js(filter: &str, max_elements: u64, include_text: bool) -> anyhow::Result<String> {
    let body = DOM_SNAPSHOT_JS.replace("__COLLECT_ROOTS__", COLLECT_ROOTS_JS);
    Ok(format!(
        "({body})({}, {}, {})",
        serde_json::to_string(filter)?,
        max_elements,
        include_text
    ))
}

const FIND_FILE_INPUT_JS: &str = r#"(function(idx, selector, labelQuery) {
__COLLECT_ROOTS__
  const roots = collectRoots();
  if (idx !== null && idx !== undefined) {
    for (const rt of roots) {
      const el = rt.root.querySelector('[data-tm-idx="' + idx + '"]');
      if (el && el.tagName === 'INPUT' && (el.getAttribute('type') || '').toLowerCase() === 'file') return el;
    }
  }
  if (selector) {
    for (const rt of roots) {
      try {
        const el = rt.root.querySelector(selector);
        if (el && el.tagName === 'INPUT' && (el.getAttribute('type') || '').toLowerCase() === 'file') return el;
      } catch (e) {}
    }
  }
  const q = (labelQuery || '').trim().toLowerCase();
  let first = null;
  for (const rt of roots) {
    let inputs = [];
    try { inputs = rt.root.querySelectorAll('input[type="file"]'); } catch (e) { continue; }
    for (const el of inputs) {
      if (!first) first = el;
      if (!q) return el;
      const aria = (el.getAttribute('aria-label') || el.getAttribute('name') || el.getAttribute('accept') || '').toLowerCase();
      if (aria.includes(q)) return el;
    }
  }
  return first;
})"#;

const EXTRACT_PAGE_JS: &str = r#"(function(mode, selector, maxChars) {
__COLLECT_ROOTS__
  const roots = collectRoots();
  const cap = Math.max(500, Math.min(24000, maxChars || 10000));
  const normMode = (mode || 'markdown').toLowerCase();

  let scope = null;
  if (selector) {
    for (const rt of roots) {
      try { scope = rt.root.querySelector(selector); } catch (e) {}
      if (scope) break;
    }
  }

  if (normMode === 'tables') {
    const tables = [];
    for (const rt of roots) {
      const container = scope && rt.root.contains(scope) ? scope : rt.root;
      if (scope && container === rt.root) continue;
      let list = [];
      try { list = container.querySelectorAll('table'); } catch (e) { continue; }
      for (const tbl of list) {
        if (tables.length >= 12) break;
        const capEl = tbl.querySelector('caption');
        const rows = [];
        let headers = [];
        const trs = tbl.querySelectorAll('tr');
        for (let r = 0; r < trs.length && rows.length < 80; r++) {
          const cells = Array.from(trs[r].querySelectorAll('th,td')).map(c => (c.innerText || c.textContent || '').replace(/\s+/g, ' ').trim());
          if (!cells.some(Boolean)) continue;
          if (r === 0 && trs[r].querySelectorAll('th').length > 0 && headers.length === 0) {
            headers = cells;
          } else {
            rows.push(cells);
          }
        }
        if (headers.length > 0 || rows.length > 0) {
          tables.push({
            caption: capEl ? (capEl.innerText || '').trim() : '',
            headers,
            rows,
          });
        }
      }
    }
    return { url: location.href, title: document.title || '', mode: 'tables', count: tables.length, tables };
  }

  if (normMode === 'links') {
    const seen = new Set();
    const links = [];
    for (const rt of roots) {
      const container = scope && rt.root.contains(scope) ? scope : rt.root;
      if (scope && container === rt.root) continue;
      let anchors = [];
      try { anchors = container.querySelectorAll('a[href]'); } catch (e) { continue; }
      for (const a of anchors) {
        if (links.length >= 150) break;
        const href = a.href || a.getAttribute('href') || '';
        const text = (a.innerText || a.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
        if (!href || href.startsWith('javascript:') || seen.has(href + '|' + text)) continue;
        seen.add(href + '|' + text);
        links.push({ text: text.slice(0, 120), href: href.slice(0, 300) });
      }
    }
    return { url: location.href, title: document.title || '', mode: 'links', count: links.length, links };
  }

  const rootTarget = scope || (normMode === 'article' ? (document.querySelector('main,article,[role="main"]') || document.body) : document.body);
  if (!rootTarget) return { url: location.href, title: document.title || '', mode: normMode, content: '' };

  const out = [];
  let len = 0;
  function pushLine(ln) {
    const clean = (ln || '').replace(/\s+/g, ' ').trim();
    if (!clean || len >= cap) return;
    out.push(clean);
    len += clean.length + 1;
  }
  const blocks = rootTarget.querySelectorAll('h1,h2,h3,h4,p,li,pre,blockquote,tr');
  for (const el of blocks) {
    if (len >= cap) break;
    if (el.closest('nav,script,style,noscript,template') && !scope) continue;
    const tag = el.tagName.toLowerCase();
    const txt = (el.innerText || el.textContent || '').trim();
    if (!txt) continue;
    if (tag === 'h1') pushLine('# ' + txt);
    else if (tag === 'h2') pushLine('## ' + txt);
    else if (tag === 'h3' || tag === 'h4') pushLine('### ' + txt);
    else if (tag === 'li') pushLine('- ' + txt);
    else if (tag === 'tr') {
      const cells = Array.from(el.querySelectorAll('th,td')).map(c => (c.innerText || '').replace(/\s+/g, ' ').trim());
      if (cells.some(Boolean)) pushLine('| ' + cells.join(' | ') + ' |');
    } else if (tag === 'pre') {
      pushLine('```\n' + txt.slice(0, 1200) + '\n```');
    } else {
      pushLine(txt);
    }
  }
  let md = out.join('\n');
  if (!md) {
    md = (rootTarget.innerText || '').replace(/\n{3,}/g, '\n\n').trim();
  }
  return {
    url: location.href,
    title: document.title || '',
    mode: normMode,
    chars: Math.min(md.length, cap),
    truncated: md.length > cap,
    content: md.slice(0, cap),
  };
})"#;

fn render_locate_js(
    idx: Option<u64>,
    selector: Option<&str>,
    text_query: Option<&str>,
    editable_only: bool,
    enter_text: Option<&str>,
) -> anyhow::Result<String> {
    let body = LOCATE_ELEMENT_JS.replace("__COLLECT_ROOTS__", COLLECT_ROOTS_JS).replace("__COMMIT__", crate::commit_gate::COMMIT_JS);
    Ok(format!(
        "({body})({}, {}, {}, {}, {})",
        serde_json::to_string(&idx)?,
        serde_json::to_string(&selector)?,
        serde_json::to_string(&text_query)?,
        editable_only,
        serde_json::to_string(&enter_text)?
    ))
}

fn render_find_file_input_js(
    idx: Option<u64>,
    selector: Option<&str>,
    label: Option<&str>,
) -> anyhow::Result<String> {
    let body = FIND_FILE_INPUT_JS.replace("__COLLECT_ROOTS__", COLLECT_ROOTS_JS);
    Ok(format!(
        "({body})({}, {}, {})",
        serde_json::to_string(&idx)?,
        serde_json::to_string(&selector)?,
        serde_json::to_string(&label)?,
    ))
}

fn render_extract_page_js(mode: &str, selector: Option<&str>, max_chars: u64) -> anyhow::Result<String> {
    let body = EXTRACT_PAGE_JS.replace("__COLLECT_ROOTS__", COLLECT_ROOTS_JS);
    Ok(format!(
        "({body})({}, {}, {})",
        serde_json::to_string(mode)?,
        serde_json::to_string(&selector)?,
        max_chars
    ))
}

/// MCP Extension providing native Chrome DOM tools via the Taskmaster Chrome Extension
/// (when connected to the user's real Chrome) or Chrome CDP (for Virtual Computer & coding runs).
pub struct BrowserCdpTools {
    /// A given port, in tests. Otherwise the port of the computer each call targets.
    fixed_port: Option<u16>,
    active_tab_id: Mutex<Option<String>>,
    pool: tokio::sync::Mutex<Option<PooledCdp>>,
    recording: Mutex<Option<(PathBuf, tokio::task::AbortHandle)>>,
    coding_run_enabled: bool,
    extension: Arc<ChromeExtensionHub>,
    confirmer: Option<BrowserActionConfirmer>,
    /// The yes before a send, a payment or a delete. Only a bot's session has one.
    gate: Option<Arc<CommitGate>>,
    /// Element names from the last page the person's Chrome returned, by index.
    ext_labels: Mutex<HashMap<u64, String>>,
    /// The tab this run works in, in the person's Chrome. They may be looking at another one.
    chrome_tab: Mutex<Option<i64>>,
    /// Where the last message was typed on the screen, for an app that only shows pixels.
    typed_at: Mutex<Option<(i64, i64)>>,
    /// The page last worked on, to open again if the browser dies.
    last_url: Mutex<Option<String>>,
}


/// Tools that can be done again without doing anything twice: they read, or they open a page.
fn can_repeat(tool: &str, args: &Value) -> bool {
    match tool {
        "browser_dom" | "browser_extract" | "browser_screenshot" | "browser_wait" => true,
        "browser_tabs" => matches!(args.get("action").and_then(Value::as_str), None | Some("list" | "open" | "navigate")),
        _ => false,
    }
}

/// The control at a point of the page in front. Never what a field holds: it may be a password.
fn control_js(x: f64, y: f64, scale: bool) -> String {
    let (sx, sy) = if scale { (format!("{x}/1000*screen.width"), format!("{y}/1000*screen.height")) } else { (x.to_string(), y.to_string()) };
    format!(
        "(function(){{ if(!document.hasFocus()) return null; \
         let x={sx}-window.screenX-(window.outerWidth-window.innerWidth)/2, y={sy}-window.screenY-(window.outerHeight-window.innerHeight); \
         let el=document.elementFromPoint(x,y); if(!el) return null; \
         for(let i=0;i<8;i++){{const s=el.shadowRoot&&el.shadowRoot.elementFromPoint(x,y); if(!s||s===el)break; el=s;}} \
         if(el.tagName==='IFRAME'||el.tagName==='CANVAS') return null; \
         const c=el.closest('a,button,input,textarea,select,summary,label,[role=button],[role=link],[role=checkbox],[role=radio],[role=tab],[role=menuitem],[role=option],[role=switch],[role=row],[contenteditable=true],[onclick]'); \
         if(!c) return getComputedStyle(el).cursor==='pointer' ? null : {{none:true}}; \
         const press=c.tagName==='INPUT'&&['button','submit','reset'].includes(c.type); \
         const label=(c.getAttribute('aria-label')||(press?c.value:'')||(c.tagName==='INPUT'||c.tagName==='TEXTAREA'||c.isContentEditable?'':c.innerText)||c.placeholder||c.title||'').trim().split('\\n')[0].slice(0,60); \
         return {{label, kind: c.getAttribute('role')||({{A:'link',BUTTON:'button',INPUT:'field',TEXTAREA:'field',SELECT:'list'}})[c.tagName]||'control'}}; }})()"
    )
}

fn commit_in(located: &Value) -> Option<Commit> {
    serde_json::from_value(located.get("commit")?.clone()).ok()
}

/// Keys that press a button or send a message. Shift+Enter is a new line.
fn presses(key: &str) -> bool {
    let low = key.trim().to_ascii_lowercase();
    !low.contains("shift") && (low.ends_with("enter") || low.ends_with("return") || low == "space" || key == " ")
}

/// The browser stopped answering in the middle of a send. Not tried again by itself.
fn half_pressed() -> anyhow::Error {
    Refused("The browser stopped answering while the button was pressed. It may have gone through. Do not press it again. Look at the page and tell the person.".into()).into()
}

impl BrowserCdpTools {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            fixed_port: None,
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: false,
            extension: ChromeExtensionHub::global(),
            confirmer: None,
            gate: None,
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        })
    }

    pub fn for_bot(confirmer: BrowserActionConfirmer, gate: Arc<CommitGate>) -> Arc<Self> {
        Arc::new(Self {
            fixed_port: None,
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: false,
            extension: ChromeExtensionHub::global(),
            confirmer: Some(confirmer),
            gate: Some(gate),
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        })
    }

    pub fn for_coding_run(enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            fixed_port: None,
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: enabled,
            extension: ChromeExtensionHub::global(),
            confirmer: None,
            gate: None,
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        })
    }

    pub fn with_port(port: u16) -> Arc<Self> {
        Arc::new(Self {
            fixed_port: Some(port),
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: false,
            extension: ChromeExtensionHub::in_memory(),
            confirmer: None,
            gate: None,
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        })
    }

    pub fn with_extension_hub(
        port: u16,
        extension: Arc<ChromeExtensionHub>,
        confirmer: Option<BrowserActionConfirmer>,
    ) -> Arc<Self> {
        Arc::new(Self {
            fixed_port: Some(port),
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: false,
            extension,
            confirmer,
            gate: None,
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        })
    }

    fn port(&self) -> u16 {
        self.fixed_port.unwrap_or_else(virtual_cdp_port)
    }

    /// Prefer the connected Chrome Extension for real-browser bot sessions whenever we are not
    /// explicitly driving an isolated Virtual Computer display (or when Virtual CDP is absent).
    fn should_use_extension(&self) -> bool {
        if self.coding_run_enabled {
            return false;
        }
        if !self.extension.is_ready() {
            return false;
        }
        match crate::virtual_desktop::scoped_target() {
            // A bot told to use its own computer never reaches into the person's Chrome.
            Some(target) => !target.is_virtual(),
            None => crate::virtual_desktop::active_virtual_display().is_none() || !is_cdp_reachable(self.port()),
        }
    }

    /// One command to the person's Chrome, in the tab this run already works in. Without that, a
    /// yes given in another tab would send the click to that other tab.
    async fn chrome(&self, method: &str, mut params: Value, timeout_ms: Option<u64>) -> anyhow::Result<Value> {
        let named = params.get("tab_id").is_some_and(|t| !t.is_null());
        let mine = *self.chrome_tab.lock().unwrap();
        if let (false, false, Some(id), Some(map)) = (named, matches!(method, "tabs.list" | "tabs.open"), mine, params.as_object_mut()) {
            map.insert("tab_id".into(), json!(id));
        }
        let res = self.extension.call(method, params, timeout_ms).await;
        match &res {
            Ok(_) if method == "tabs.close" => *self.chrome_tab.lock().unwrap() = None,
            Ok(v) if method != "tabs.list" => {
                if let Some(id) = v.get("tab_id").and_then(Value::as_i64) {
                    *self.chrome_tab.lock().unwrap() = Some(id);
                }
            }
            Err(err) if !named && mine.is_some() && err.to_string().contains("No tab with id") => {
                *self.chrome_tab.lock().unwrap() = None;
                bail!("The tab was closed. Look at the open tabs with browser_tabs before going on.");
            }
            _ => {}
        }
        res
    }

    /// A press in the person's Chrome. When nothing was there to press, nothing was sent.
    async fn press_in_chrome(&self, method: &str, params: Value, timeout_ms: Option<u64>, press: &Option<(usize, String)>) -> anyhow::Result<Value> {
        let res = self.chrome(method, params, timeout_ms).await;
        let (Err(err), Some((id, _))) = (&res, press) else { return res };
        let why = err.to_string().to_lowercase();
        if ["element not found", "is paused", "is disabled", "not connected", "tab was closed", "cannot automate"].iter().any(|w| why.contains(w)) {
            if let Some(gate) = &self.gate {
                gate.evidence.never_pressed(*id);
            }
            return res;
        }
        self.pressed();
        Err(half_pressed())
    }

    /// Address of the tab this run works in, else of the one in front.
    fn chrome_url(&self) -> Option<String> {
        let mine = *self.chrome_tab.lock().unwrap();
        mine.and_then(|id| self.extension.tab_url(id)).or_else(|| self.extension.active_tab_url())
    }

    async fn confirm_if_sensitive(
        &self,
        agent_page: &str,
        action: &str,
        target_hint: &str,
    ) -> anyhow::Result<()> {
        let tab_url = self.chrome_url().unwrap_or_default();
        if !tab_url.is_empty() {
            let _ = self.extension.check_url_policy(&tab_url)?;
        }
        let Some(reason) = sensitive_browser_action_reason(&self.extension, action, target_hint, &tab_url) else {
            return Ok(());
        };
        let Some(confirmer) = &self.confirmer else {
            return Ok(());
        };
        let summary = format!("{action}: {}", if target_hint.trim().is_empty() { "(active element)" } else { target_hint.trim() });
        let approved = (confirmer)(agent_page.to_string(), reason.clone(), summary, tab_url).await?;
        if !approved {
            bail!("User declined sensitive browser action ({reason})");
        }
        Ok(())
    }

    /// True when the person was asked and said yes; false when there was nothing to ask.
    async fn ask_first(&self, agent_page: &str, commit: Option<Commit>) -> anyhow::Result<bool> {
        match (&self.gate, commit) {
            (Some(gate), Some(commit)) => gate.check(agent_page, &commit).await,
            _ => Ok(false),
        }
    }

    fn pressed(&self) {
        if let Some(gate) = &self.gate {
            gate.done();
        }
    }

    /// Read the page for a receipt. `page` is the bot's own browser, without it the person's Chrome.
    async fn view(&self, page: Option<&mut CdpPage>, tab: &Value, text: &str) -> Option<PageView> {
        let read = async {
            let Some(page) = page else {
                return match self.chrome("page.look", json!({ "text": text, "tab_id": tab }), Some(1_000)).await {
                    Ok(v) => v.get("view").cloned(),
                    // An extension from before 2.3. Strict sites refuse this, and then it stays unknown.
                    Err(err) if err.to_string().contains("Unknown extension command") => {
                        let js = crate::outcome::look_js(COLLECT_ROOTS_JS, text);
                        self.chrome("page.eval", json!({ "js": js, "tab_id": tab }), Some(1_000)).await.ok()?.get("value").cloned()
                    }
                    Err(_) => None,
                };
            };
            page.eval_json(&crate::outcome::look_js(COLLECT_ROOTS_JS, text)).await.ok()
        };
        serde_json::from_value(tokio::time::timeout(Duration::from_millis(500), read).await.ok()??).ok()
    }

    /// Note a send, payment or delete just before it is pressed. Nothing for any other press.
    async fn pressing(&self, page: Option<&mut CdpPage>, tab: &Value, commit: Option<&Commit>) -> Option<(usize, String)> {
        let evidence = &self.gate.as_ref()?.evidence;
        let commit = commit.filter(|c| c.kind().is_some())?;
        let text = crate::outcome::needle(commit);
        let before = self.view(page, tab, &text).await;
        Some((evidence.pressing(commit, before)?, text))
    }

    /// Wait for the page to show what became of the press. Reads only. A page that has not moved
    /// gets a second, one that has moved a little longer, one that says "Sending" up to four.
    async fn receipt(&self, mut page: Option<&mut CdpPage>, tab: &Value, press: Option<(usize, String)>) -> Option<&'static str> {
        let evidence = &self.gate.as_ref()?.evidence;
        let (press, text) = press?;
        let begun = Instant::now();
        let mut last = Receipt::Unknown;
        let mut wait = Duration::from_millis(2_500);
        while begun.elapsed() < wait {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let Some(view) = self.view(page.as_deref_mut(), tab, &text).await else { continue };
            last = evidence.saw(press, &view);
            wait = Duration::from_millis(match last {
                Receipt::Confirmed | Receipt::Failed => break,
                _ if view.busy => 4_000,
                Receipt::Stuck => 900,
                Receipt::Unknown => 2_500,
            });
        }
        Some(last.hint())
    }

    /// One more read at the end of a run: a message that went out slowly, or an error that came late.
    pub(crate) async fn look_again(&self) {
        let Some(evidence) = self.gate.as_ref().map(|g| &g.evidence) else { return };
        let Some((press, text)) = evidence.last_press() else { return };
        if evidence.last_press_in_app() {
            match tokio::time::timeout(Duration::from_millis(1_600), self.app_view(&text, false)).await {
                Ok(Some(view)) => evidence.saw_again(press, &view),
                _ => evidence.could_not_look_again(),
            }
            return;
        }
        let read = async {
            if self.should_use_extension() {
                return self.view(None, &Value::Null, &text).await;
            }
            let target = self.resolve_active_target_async().await.ok()?;
            let mut page = self.acquire_page(&target, false).await.ok()?;
            let view = self.view(Some(&mut page), &Value::Null, &text).await;
            self.release_page(&target, page).await;
            view
        };
        // The person's Chrome answers over a longer way than the bot's own browser.
        let patience = if self.should_use_extension() { 600 } else { 150 };
        match tokio::time::timeout(Duration::from_millis(patience), read).await {
            Ok(Some(view)) => evidence.saw_again(press, &view),
            _ => evidence.could_not_look_again(),
        }
    }

    async fn press_key(&self, agent_page: &str, page: &mut CdpPage, key: &str) -> anyhow::Result<Option<&'static str>> {
        let mut press = None;
        if self.gate.is_some() && presses(key) {
            let js = crate::commit_gate::enter_js(None);
            let before: Option<Commit> = serde_json::from_value(page.eval_json(&js).await?).ok();
            if self.ask_first(agent_page, before.clone()).await? && serde_json::from_value::<Commit>(page.eval_json(&js).await?).ok() != before {
                return Err(Refused("The page changed while waiting for the person's yes. Nothing was sent. Look at the page again.".into()).into());
            }
            press = self.pressing(Some(&mut *page), &Value::Null, before.as_ref()).await;
        }
        let done = page.dispatch_key(key).await;
        self.pressed();
        if press.is_some() && done.is_err() {
            return Err(half_pressed());
        }
        done?;
        Ok(self.receipt(Some(page), &Value::Null, press).await)
    }

    /// The same question for the person's own Chrome, which answers over the extension.
    /// Returns what the press will do, when it sends, pays or deletes.
    ///
    /// The extension reads the very element it is going to press, beside the page's own scripts.
    async fn ask_first_in_chrome(&self, agent_page: &str, act: &str, hint: &str, args: &Value) -> anyhow::Result<Option<Commit>> {
        if self.gate.is_none() || (matches!(act, "press" | "key") && !presses(args.get("key").and_then(Value::as_str).unwrap_or(""))) {
            return self.ask_by_script(agent_page, act, hint, args).await;
        }
        let mut ask = args.clone();
        if let Some(map) = ask.as_object_mut() {
            map.insert("act".into(), json!(if act == "key" { "press" } else { act }));
        }
        let read = async || -> anyhow::Result<Option<Commit>> {
            let seen = self.chrome("page.commit", ask.clone(), Some(5_000)).await?;
            Ok(seen.get("commit").cloned().and_then(|c| serde_json::from_value(c).ok()))
        };
        let before = match read().await {
            Ok(found) => found,
            Err(err) if err.to_string().contains("Unknown extension command") => return self.ask_by_script(agent_page, act, hint, args).await,
            Err(err) => return Err(err),
        };
        let Some(commit) = before else {
            // Nothing there to press. The press itself then says so.
            return self.confirm_if_sensitive(agent_page, act, hint).await.map(|_| None);
        };
        self.extension.check_url_policy(&commit.page)?;
        if commit.kind().is_none() {
            return self.confirm_if_sensitive(agent_page, act, hint).await.map(|_| None);
        }
        if self.ask_first(agent_page, Some(commit.clone())).await? && read().await?.as_ref() != Some(&commit) {
            return Err(Refused("The page changed while waiting for the person's yes. Nothing was sent. Look at the page again.".into()).into());
        }
        Ok(Some(commit))
    }

    /// The same, for an extension from before 2.3.
    async fn ask_by_script(&self, agent_page: &str, act: &str, hint: &str, args: &Value) -> anyhow::Result<Option<Commit>> {
        let Some(_) = &self.gate else {
            return self.confirm_if_sensitive(agent_page, act, hint).await.map(|_| None);
        };
        if let Some(url) = self.chrome_url() {
            let _ = self.extension.check_url_policy(&url)?;
        }
        let str_arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let named = args.get("idx").and_then(Value::as_u64).and_then(|i| self.ext_labels.lock().unwrap().get(&i).cloned());
        let js = match act {
            "press" | "key" => {
                if !presses(str_arg("key").unwrap_or("")) {
                    return Ok(None);
                }
                crate::commit_gate::enter_js(None)
            }
            "fill" if str_arg("selector").is_none() && str_arg("label").is_none() && named.is_none() => crate::commit_gate::enter_js(str_arg("text")),
            "fill" => render_locate_js(None, str_arg("selector"), str_arg("label").or(named.as_deref()), true, Some(str_arg("text").unwrap_or("")))?,
            _ => render_locate_js(None, str_arg("selector"), str_arg("text").or(named.as_deref()), false, None)?,
        };
        let seen = self.chrome("page.eval", json!({ "js": js, "tab_id": args.get("tab_id") }), Some(5_000)).await.ok();
        let commit = seen
            .and_then(|v| v.get("value").cloned())
            .and_then(|v| commit_in(&v).or_else(|| serde_json::from_value(v).ok()))
            // Some sites forbid scripts. The button's name is still enough to ask.
            .unwrap_or_else(|| Commit::named(named.as_deref().unwrap_or(hint)));
        if commit.kind().is_some() {
            return self.ask_first(agent_page, Some(commit.clone())).await.map(|_| Some(commit));
        }
        self.confirm_if_sensitive(agent_page, act, hint).await.map(|_| None)
    }

    fn remember_labels(&self, reply: &Value) {
        let Some(list) = reply.get("elements").or_else(|| reply.pointer("/dom/elements")).and_then(Value::as_array) else { return };
        *self.ext_labels.lock().unwrap() =
            list.iter().filter_map(|e| Some((e.get("idx")?.as_u64()?, e.get("label")?.as_str()?.to_string()))).collect();
    }

    /// Desktop clicks and keys land on the same pages. At most 12 steps per call, one page read
    /// for each that presses something. Returns the last send, payment or delete among them.
    pub(crate) async fn guard_desktop(&self, agent_page: &str, args: &Value) -> anyhow::Result<Option<(usize, String)>> {
        let mut press = None;
        if self.gate.is_none() {
            return Ok(None);
        }
        let one = [args.clone()];
        let steps = args.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&one);
        let mut typed: Option<String> = None;
        let on_page = crate::virtual_desktop::active_virtual_display().is_some() && is_cdp_reachable(self.port());
        // On the person's own desktop the app in front is read, once for the whole call. The bot's
        // separate desktop has no such window to ask, and theirs is none of its business.
        let acts = steps.iter().any(|s| match s.get("action").and_then(Value::as_str).unwrap_or("") {
            "click" | "click_text" => true,
            "type" => s.get("press_enter").and_then(Value::as_bool) == Some(true),
            "press" => presses(s.get("key").and_then(Value::as_str).unwrap_or("")),
            _ => false,
        });
        let front = if acts && crate::virtual_desktop::active_virtual_display().is_none() {
            crate::virtual_desktop::spawn_blocking(crate::desktop_look::window).await.ok().flatten()
        } else {
            None
        };
        for step in steps {
            let text = step.get("text").and_then(Value::as_str);
            let in_app: Option<Commit>;
            let js = match step.get("action").and_then(Value::as_str).unwrap_or("") {
                "click" => {
                    let at = |k: &str| step.get(k).and_then(Value::as_f64);
                    let corner = |i: usize| step.get("box").and_then(|b| b.get(i)).and_then(Value::as_f64);
                    let x = at("x").or_else(|| Some((corner(0)? + corner(2)?) / 2.0));
                    let y = at("y").or_else(|| Some((corner(1)? + corner(3)?) / 2.0));
                    let pixels = step.get("coord_space").or_else(|| args.get("coord_space")).and_then(Value::as_str) == Some("pixels")
                        || step.get("normalized").and_then(Value::as_bool) == Some(false);
                    match (x, y) {
                        (Some(x), Some(y)) => {
                            let (w, h) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
                            let (px, py) = if pixels { (x, y) } else { (x / 1000.0 * f64::from(w), y / 1000.0 * f64::from(h)) };
                            in_app = front.as_ref().and_then(|f| f.at(px, py));
                            crate::commit_gate::point_js(x, y, !pixels)
                        }
                        _ => continue,
                    }
                }
                "click_text" => {
                    in_app = front.as_ref().zip(text).map(|(f, t)| f.press(t));
                    render_locate_js(None, None, text, false, None)?
                }
                "type" => {
                    typed = text.map(str::to_string);
                    if step.get("press_enter").and_then(Value::as_bool) != Some(true) {
                        continue;
                    }
                    in_app = front.as_ref().and_then(|f| f.enter(text));
                    crate::commit_gate::enter_js(text)
                }
                "press" if presses(step.get("key").and_then(Value::as_str).unwrap_or("")) => {
                    in_app = front.as_ref().and_then(|f| f.enter(typed.as_deref()));
                    crate::commit_gate::enter_js(typed.as_deref())
                }
                _ => continue,
            };
            let seen = if on_page { self.handle_eval_raw(&js).await.ok() } else { None };
            let mut commit = seen.and_then(|v| commit_in(&v).or_else(|| serde_json::from_value(v).ok())).or(in_app);
            if commit.is_none() && step.get("action").and_then(Value::as_str) == Some("click_text") {
                commit = text.map(Commit::named);
            }
            if let (Some(c), Some(t)) = (commit.as_mut(), &typed)
                && !c.values.contains(t)
            {
                c.values.push(t.clone());
            }
            self.ask_first(agent_page, commit.clone()).await?;
            if let Some((gate, commit)) = self.gate.as_ref().zip(commit.filter(|c| c.kind().is_some())) {
                let text = crate::outcome::needle(&commit);
                let before = if on_page {
                    self.handle_eval_raw(&crate::outcome::look_js(COLLECT_ROOTS_JS, &text)).await.ok().and_then(|v| serde_json::from_value(v).ok())
                } else {
                    *self.typed_at.lock().unwrap() = None;
                    self.app_view(&text, true).await
                };
                press = gate.evidence.pressing(&commit, before).map(|id| (id, text));
            }
        }
        self.pressed();
        Ok(press)
    }

    /// What a click by coordinates lands on in the bot's own Chrome, and the surer way to press it.
    /// One page read per desktop click, about 15 ms. `None` for other apps.
    pub(crate) async fn control_under(&self, args: &Value) -> Option<String> {
        if args.get("action").and_then(Value::as_str) != Some("click")
            || crate::virtual_desktop::current_target().active_display().is_none()
            || !is_cdp_reachable(self.port())
        {
            return None;
        }
        let (x, y) = (args.get("x").and_then(Value::as_f64)?, args.get("y").and_then(Value::as_f64)?);
        let pixels = args.get("coord_space").and_then(Value::as_str) == Some("pixels") || args.get("normalized").and_then(Value::as_bool) == Some(false);
        let found = tokio::time::timeout(Duration::from_millis(800), self.handle_eval_raw(&control_js(x, y, !pixels))).await.ok()?.ok()?;
        if found.get("none").is_some() {
            return Some("[On this web page nothing clickable is at that point. `browser_dom` lists what is.]".into());
        }
        let label = found.get("label").and_then(Value::as_str)?.trim();
        let kind = found.get("kind").and_then(Value::as_str).unwrap_or("control");
        if label.is_empty() {
            return None;
        }
        Some(format!("[That is the {kind} \"{label}\" on a web page. `browser_click(text={})` presses it without guessing coordinates.]", json!(label)))
    }

    /// Whether the bot's own Chrome stopped answering, or its tab crashed.
    async fn browser_died(&self, err: &anyhow::Error) -> bool {
        if crate::virtual_desktop::scoped_target().is_none_or(|t| !t.is_virtual()) {
            return false;
        }
        let port = self.port();
        format!("{err:#}").contains("crashed")
            || crate::virtual_desktop::spawn_blocking(move || list_page_targets(port).map_or(true, |tabs| tabs.is_empty())).await.unwrap_or(false)
    }

    /// Chrome answers before it has opened the page it was started with. Read then, that page is
    /// blank. At most 5 s: a slow site is the bot's to wait for.
    async fn first_page_loaded(&self) {
        let port = self.port();
        let load = async {
            loop {
                let tabs = crate::virtual_desktop::spawn_blocking(move || list_page_targets(port)).await;
                if let Ok(Ok(tabs)) = tabs
                    && let Some(tab) = tabs.iter().find(|t| t.url.starts_with("http"))
                    && let Ok(mut page) = CdpPage::connect(&tab.ws_url).await
                    && page.eval_json("location.protocol.startsWith('http') && document.readyState === 'complete'").await.is_ok_and(|v| v == true)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), load).await;
    }

    /// Start the bot's Chrome again on the page it was on.
    async fn revive(&self) -> anyhow::Result<()> {
        let target = crate::virtual_desktop::current_target();
        let url = self.last_url.lock().unwrap().clone().filter(|u| u.starts_with("http"));
        self.invalidate_pool().await;
        *self.active_tab_id.lock().unwrap() = None;
        let bot_id = target.bot_id().context("this browser belongs to the person")?.to_string();
        let expected = url.is_some();
        crate::virtual_desktop::spawn_blocking(move || crate::virtual_desktop::restart_bot_virtual_chrome(&bot_id, url.as_deref())).await??;
        if expected {
            self.first_page_loaded().await;
        }
        Ok(())
    }

    /// What the app in front shows about `text`: its own words, else what stands on the screen.
    async fn app_view(&self, text: &str, before: bool) -> Option<PageView> {
        if crate::virtual_desktop::active_virtual_display().is_none()
            && let Some(front) = crate::virtual_desktop::spawn_blocking(crate::desktop_look::window).await.ok().flatten()
            && front.speaks()
        {
            return Some(front.view(text));
        }
        let words = crate::desktop_look::opening(text)?;
        let spots = crate::virtual_desktop::spawn_blocking(move || crate::computer_use::find_on_screen(&words)).await.ok().flatten()?;
        let mut typed_at = self.typed_at.lock().unwrap();
        if before {
            // The lowest one is the box: chats put it under the messages.
            *typed_at = spots.iter().copied().max_by_key(|s| s.1);
        }
        // Without a place where it was typed, the box and the message cannot be told apart.
        typed_at.as_ref()?;
        Some(crate::desktop_look::screen_view(&spots, *typed_at))
    }

    /// What the page or the app shows after a desktop click or key that [`Self::guard_desktop`]
    /// let through.
    pub(crate) async fn desktop_receipt(&self, press: (usize, String)) -> Option<&'static str> {
        if crate::virtual_desktop::active_virtual_display().is_some() && is_cdp_reachable(self.port()) {
            let target = self.resolve_active_target_async().await.ok()?;
            let mut page = self.acquire_page(&target, false).await.ok()?;
            let hint = self.receipt(Some(&mut page), &Value::Null, Some(press)).await;
            self.release_page(&target, page).await;
            return hint;
        }
        let evidence = &self.gate.as_ref()?.evidence;
        let begun = Instant::now();
        let mut last = Receipt::Unknown;
        while begun.elapsed() < Duration::from_millis(3_000) {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let Some(view) = self.app_view(&press.1, false).await else { break };
            last = evidence.saw(press.0, &view);
            if matches!(last, Receipt::Confirmed | Receipt::Failed) || (last == Receipt::Stuck && begun.elapsed() > Duration::from_millis(1_500)) {
                break;
            }
        }
        Some(last.hint())
    }

    async fn handle_eval_raw(&self, js: &str) -> anyhow::Result<Value> {
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        if page.eval_json("1").await.is_err() {
            page = self.acquire_page(&target, true).await?;
        }
        let val = page.eval_json(js).await;
        self.release_page(&target, page).await;
        val
    }

    async fn invalidate_pool(&self) {
        *self.pool.lock().await = None;
    }

    async fn acquire_page(&self, target: &CdpTarget, force_fresh: bool) -> anyhow::Result<CdpPage> {
        if !force_fresh {
            let mut guard = self.pool.lock().await;
            if let Some(pooled) = guard.take()
                && pooled.tab_id == target.id
                && pooled.ws_url == target.ws_url
            {
                return Ok(pooled.page);
            }
        }
        let mut page = CdpPage::connect(&target.ws_url).await?;
        page.enable_monitoring().await;
        Ok(page)
    }

    async fn release_page(&self, target: &CdpTarget, page: CdpPage) {
        *self.pool.lock().await = Some(PooledCdp {
            tab_id: target.id.clone(),
            ws_url: target.ws_url.clone(),
            page,
        });
    }

    async fn resolve_active_target_async(&self) -> anyhow::Result<CdpTarget> {
        let port = self.port();
        if !is_cdp_reachable(port) && crate::virtual_desktop::active_virtual_display().is_some() {
            self.ensure_virtual_chrome(None).await?;
        }
        let preferred = self.active_tab_id.lock().unwrap().clone();
        let chosen = crate::virtual_desktop::spawn_blocking(move || -> anyhow::Result<CdpTarget> {
            let targets = list_page_targets(port)?;
            pick_active_target(&targets, preferred.as_deref())
        })
        .await??;
        *self.active_tab_id.lock().unwrap() = Some(chosen.id.clone());
        *self.last_url.lock().unwrap() = Some(chosen.url.clone());
        Ok(chosen)
    }

    pub(crate) async fn open_url_with_init_script(&self, url: &str, init_script: Option<&str>) -> anyhow::Result<CdpTarget> {
        self.ensure_virtual_chrome(Some(url)).await?;
        let target = if let Ok(t) = self.resolve_active_target_async().await {
            let mut page = self.acquire_page(&t, false).await?;
            if let Some(script) = init_script {
                let _ = page.call("Page.enable", json!({})).await;
                let _ = page
                    .call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": script }))
                    .await;
            }
            page.call("Page.navigate", json!({ "url": url })).await?;
            tokio::time::sleep(Duration::from_millis(250)).await;
            page.wait_dom_settled(4000, 200).await;
            self.release_page(&t, page).await;
            t
        } else {
            let port = self.port();
            let u = if init_script.is_some() { "about:blank".to_string() } else { url.to_string() };
            let opened = crate::virtual_desktop::spawn_blocking(move || open_target_http(port, &u)).await??;
            *self.active_tab_id.lock().unwrap() = Some(opened.id.clone());
            let mut page = self.acquire_page(&opened, true).await?;
            if let Some(script) = init_script {
                let _ = page.call("Page.enable", json!({})).await;
                let _ = page
                    .call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": script }))
                    .await;
                page.call("Page.navigate", json!({ "url": url })).await?;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            page.wait_dom_settled(4000, 200).await;
            self.release_page(&opened, page).await;
            opened
        };
        crate::computer_use::mark_capture_stale();
        Ok(target)
    }

    pub(crate) async fn eval_active_json(&self, expr: &str) -> anyhow::Result<Value> {
        self.ensure_virtual_chrome(None).await?;
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let res = page.eval_json(expr).await;
        match res {
            Ok(v) => {
                self.release_page(&target, page).await;
                Ok(v)
            }
            Err(err) => {
                self.invalidate_pool().await;
                Err(err)
            }
        }
    }

    pub(crate) async fn fill_and_enter_selector(&self, selector: &str, text: &str) -> anyhow::Result<Value> {
        self.ensure_virtual_chrome(None).await?;
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let res = self.exec_fill_on_page(
            "main",
            &mut page,
            &target.title,
            &json!({
                "selector": selector,
                "text": text,
                "clear": true,
                "press_enter": true,
            }),
        )
        .await;
        match res {
            Ok(v) => {
                self.release_page(&target, page).await;
                Ok(v)
            }
            Err(err) => {
                self.invalidate_pool().await;
                Err(err)
            }
        }
    }

    /// Ensure Virtual Chrome is running with CDP open when the user is in Virtual mode
    /// (or auto-boot the isolated Virtual Desktop during a coding run with Computer access).
    async fn ensure_virtual_chrome(&self, initial_url: Option<&str>) -> anyhow::Result<()> {
        if is_cdp_reachable(self.port()) {
            return Ok(());
        }
        let vdisp = match crate::virtual_desktop::active_virtual_display() {
            Some(d) => Some(d),
            None if self.coding_run_enabled && crate::virtual_desktop::status().available => {
                let started = crate::virtual_desktop::spawn_blocking(crate::virtual_desktop::start)
                    .await
                    .context("virtual desktop start task failed")??;
                started.display
            }
            None => None,
        };
        if let Some(vdisp) = vdisp {
            // A browser that went away comes back on the page it was on.
            let url_owned = initial_url.map(str::to_string).or_else(|| self.last_url.lock().unwrap().clone().filter(|u| u.starts_with("http")));
            let expected = url_owned.is_some();
            let disp_owned = vdisp.clone();
            crate::virtual_desktop::spawn_blocking(move || {
                crate::virtual_desktop::launch_browser_in_virtual(&disp_owned, url_owned.as_deref())
            })
            .await
            .context("launch task failed")??;
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                if is_cdp_reachable(self.port()) {
                    if expected {
                        self.first_page_loaded().await;
                    }
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            bail!("Virtual Chrome launched on {vdisp} but CDP port {} did not open within 6s", self.port());
        }
        bail!(
            "Chrome CDP is not listening on 127.0.0.1:{}. Browser DOM tools work inside Virtual Computer Chrome (or Host Chrome launched with --remote-debugging-port={}). Fall back to `computer_act` / `computer_screen` on Host desktop.",
            self.port(),
            self.port()
        )
    }

    async fn exec_dom_on_page(page: &mut CdpPage, args: &Value) -> anyhow::Result<Value> {
        let filter = args.get("filter").and_then(Value::as_str).unwrap_or("");
        let max_elements = args
            .get("max_elements")
            .and_then(Value::as_u64)
            .unwrap_or(80)
            .clamp(10, 150);
        let include_text = args.get("include_text").and_then(Value::as_bool).unwrap_or(true);
        let expr = render_dom_snapshot_js(filter, max_elements, include_text)?;
        page.eval_json(&expr).await
    }

    async fn exec_click_on_page(&self, agent_page: &str, page: &mut CdpPage, tab_title: &str, args: &Value) -> anyhow::Result<Value> {
        let idx = args.get("idx").and_then(Value::as_u64);
        let selector = args
            .get("selector")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if idx.is_none() && selector.is_none() && text.is_none() {
            bail!("browser_click requires one of `idx`, `selector`, or `text`.");
        }
        let expr = render_locate_js(idx, selector, text, false, None)?;
        let mut loc = page.eval_json(&expr).await?;
        if self.ask_first(agent_page, commit_in(&loc)).await? {
            // The person may have taken a while, or used the page: press only what they agreed to.
            let now = page.eval_json(&expr).await?;
            if commit_in(&now) != commit_in(&loc) {
                return Err(Refused("The page changed while waiting for the person's yes. Nothing was pressed. Look at the page again.".into()).into());
            }
            loc = now;
        }
        if loc.get("found").and_then(Value::as_bool) != Some(true) {
            bail!(
                "Element not found in active tab (`{tab_title}`). Call `browser_dom` to see live visible elements."
            );
        }
        let x = loc.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = loc.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let press = self.pressing(Some(&mut *page), &Value::Null, commit_in(&loc).as_ref()).await;
        let done = page.dispatch_click(x, y).await;
        self.pressed();
        // The caller tries a failed click again. Never one that may have sent something.
        if press.is_some() && done.is_err() {
            return Err(half_pressed());
        }
        done?;
        let receipt = self.receipt(Some(page), &Value::Null, press).await;
        crate::computer_use::mark_capture_stale();
        if let Some(map) = loc.as_object_mut() {
            map.remove("commit");
            if let Some(hint) = receipt {
                map.insert("receipt".into(), json!(hint));
            }
        }
        Ok(loc)
    }

    async fn exec_fill_on_page(&self, agent_page: &str, page: &mut CdpPage, tab_title: &str, args: &Value) -> anyhow::Result<Value> {
        let text_val = args
            .get("text")
            .and_then(Value::as_str)
            .context("`text` is required for browser_fill")?;
        let idx = args.get("idx").and_then(Value::as_u64);
        let selector = args
            .get("selector")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let label = args
            .get("label")
            .or_else(|| args.get("placeholder"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(true);
        let submit = args
            .get("submit")
            .or_else(|| args.get("press_enter"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let loc = if idx.is_some() || selector.is_some() || label.is_some() {
            let expr = render_locate_js(idx, selector, label, true, None)?;
            let mut found = page.eval_json(&expr).await?;
            if found.get("found").and_then(Value::as_bool) != Some(true) {
                bail!(
                    "Input element not found in active tab (`{tab_title}`). Call `browser_dom` to inspect inputs."
                );
            }
            let x = found.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = found.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            page.dispatch_click(x, y).await?;
            if let Some(map) = found.as_object_mut() {
                map.remove("commit");
            }
            found
        } else {
            json!({ "focused": "activeElement" })
        };

        if clear {
            // Clear the active field inside its document (works across top document and same-origin iframes).
            let _ = page
                .eval_json(
                    r#"(function() {
                      let el = document.activeElement;
                      while (el && el.tagName === 'IFRAME') {
                        try {
                          const sub = el.contentDocument && el.contentDocument.activeElement;
                          if (!sub || sub === el) break;
                          el = sub;
                        } catch (e) { break; }
                      }
                      while (el && el.shadowRoot && el.shadowRoot.activeElement) {
                        el = el.shadowRoot.activeElement;
                      }
                      if (!el) return false;
                      const doc = el.ownerDocument || document;
                      const win = doc.defaultView || window;
                      if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
                        el.select();
                      } else if (el.isContentEditable) {
                        const sel = win.getSelection();
                        const range = doc.createRange();
                        range.selectNodeContents(el);
                        sel.removeAllRanges();
                        sel.addRange(range);
                      }
                      doc.execCommand('delete');
                      return true;
                    })()"#,
                )
                .await;
        }

        page.call("Input.insertText", json!({ "text": text_val })).await?;

        let mut receipt = None;
        if submit {
            tokio::time::sleep(Duration::from_millis(45)).await;
            receipt = self.press_key(agent_page, page, "Enter").await?;
        }
        crate::computer_use::mark_capture_stale();
        let mut out = json!({
            "ok": true,
            "chars": text_val.chars().count(),
            "submitted": submit,
            "target": loc,
        });
        if let Some(hint) = receipt {
            out["receipt"] = json!(hint);
        }
        Ok(out)
    }

    async fn maybe_dom_after(page: &mut CdpPage, args: &Value, default_dom: bool) -> anyhow::Result<Option<Value>> {
        let dom_after = args
            .get("dom_after")
            .and_then(Value::as_bool)
            .unwrap_or(default_dom);
        if !dom_after {
            return Ok(None);
        }
        if let Some(wait_ms) = args.get("wait_ms").and_then(Value::as_u64) {
            let clamped = wait_ms.min(3000);
            if clamped > 0 {
                tokio::time::sleep(Duration::from_millis(clamped)).await;
            }
            page.wait_ready(1500).await;
        } else {
            page.wait_dom_settled(900, 110).await;
        }
        let dom = Self::exec_dom_on_page(page, args).await?;
        Ok(Some(dom))
    }

    async fn handle_dom(&self, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let res = self.chrome("page.dom", args.clone(), None).await?;
            self.remember_labels(&res);
            return Ok(enrich_challenge_handoff(json!({
                "backend": "chrome_extension",
                "dom": res,
            })));
        }
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let snap = match Self::exec_dom_on_page(&mut page, args).await {
            Ok(s) => s,
            Err(_) => {
                page = self.acquire_page(&target, true).await?;
                Self::exec_dom_on_page(&mut page, args).await?
            }
        };
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        let mut out = json!({
            "tab_id": target.id,
            "dom": snap,
        });
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    async fn handle_click(&self, grant_page: &str, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            let hint = args
                .get("text")
                .or_else(|| args.get("selector"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let commit = self.ask_first_in_chrome(grant_page, "click", hint, args).await?;
            let tab = args.get("tab_id").cloned().unwrap_or(Value::Null);
            let press = self.pressing(None, &tab, commit.as_ref()).await;
            let mut res = self.press_in_chrome("page.click", args.clone(), None, &press).await?;
            self.pressed();
            if let Some(hint) = self.receipt(None, &tab, press).await {
                res["receipt"] = json!(hint);
            }
            self.remember_labels(&res);
            return Ok(enrich_challenge_handoff(res));
        }
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let loc = match self.exec_click_on_page(grant_page, &mut page, &target.title, args).await {
            Ok(l) => l,
            Err(first_err) if !first_err.is::<Refused>() && !first_err.to_string().contains("Element not found") => {
                page = self.acquire_page(&target, true).await?;
                self.exec_click_on_page(grant_page, &mut page, &target.title, args).await?
            }
            Err(e) => {
                self.release_page(&target, page).await;
                return Err(e);
            }
        };
        let dom = Self::maybe_dom_after(&mut page, args, false).await?;
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        let mut out = json!({
            "ok": true,
            "clicked": loc,
            "tab_url": target.url,
        });
        if let Some(d) = dom {
            out["dom"] = d;
        }
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    async fn handle_fill(&self, grant_page: &str, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            let submit = args
                .get("submit")
                .or_else(|| args.get("press_enter"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let hint = args
                .get("label")
                .or_else(|| args.get("selector"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let tab = args.get("tab_id").cloned().unwrap_or(Value::Null);
            let mut press = None;
            if submit {
                let commit = self.ask_first_in_chrome(grant_page, "fill", hint, args).await?;
                press = self.pressing(None, &tab, commit.as_ref()).await;
            } else if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let mut res = self.press_in_chrome("page.fill", args.clone(), None, &press).await?;
            if submit {
                self.pressed();
            }
            if let Some(hint) = self.receipt(None, &tab, press).await {
                res["receipt"] = json!(hint);
            }
            self.remember_labels(&res);
            return Ok(enrich_challenge_handoff(res));
        }
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let mut out = match self.exec_fill_on_page(grant_page, &mut page, &target.title, args).await {
            Ok(res) => res,
            Err(first_err) if !first_err.is::<Refused>() && !first_err.to_string().contains("Input element not found") => {
                page = self.acquire_page(&target, true).await?;
                self.exec_fill_on_page(grant_page, &mut page, &target.title, args).await?
            }
            Err(e) => {
                self.release_page(&target, page).await;
                return Err(e);
            }
        };
        if let Some(d) = Self::maybe_dom_after(&mut page, args, false).await? {
            out["dom"] = d;
        }
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    async fn handle_batch(&self, grant_page: &str, args: &Value) -> anyhow::Result<Value> {
        let steps = args
            .get("steps")
            .and_then(Value::as_array)
            .context("`steps` array is required for browser_batch")?;
        if steps.is_empty() {
            bail!("`steps` cannot be empty");
        }
        if steps.len() > 12 {
            bail!("browser_batch accepts at most 12 steps (got {})", steps.len());
        }
        if self.should_use_extension() {
            for step in steps {
                let act = step.get("action").and_then(Value::as_str).unwrap_or("");
                if matches!(act, "open" | "navigate")
                    && let Some(u) = step.get("url").and_then(Value::as_str)
                {
                    let _ = self.extension.check_url_policy(u)?;
                }
            }
            // Up to 12 steps. Each press is read off the page as it is by then, so the steps
            // before it run first.
            let mut pending: Vec<Value> = Vec::new();
            let mut results: Vec<Value> = Vec::new();
            for step in steps {
                let act = step.get("action").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
                let submits = act == "fill" && ["submit", "press_enter"].iter().any(|k| step.get(*k).and_then(Value::as_bool) == Some(true));
                if self.gate.is_some() && (submits || matches!(act.as_str(), "click" | "press" | "key")) {
                    if !pending.is_empty() {
                        let done = self.chrome("page.batch", json!({ "steps": std::mem::take(&mut pending), "dom_after": false }), Some(25_000)).await?;
                        results.extend(done["results"].as_array().cloned().unwrap_or_default());
                    }
                    let hint = ["text", "label", "selector"].iter().filter(|k| **k != "text" || act == "click").find_map(|k| step.get(*k).and_then(Value::as_str)).unwrap_or("");
                    let commit = self.ask_first_in_chrome(grant_page, &act, hint, step).await?;
                    let tab = step.get("tab_id").cloned().unwrap_or(Value::Null);
                    let press = self.pressing(None, &tab, commit.as_ref()).await;
                    let mut done = self.press_in_chrome("page.batch", json!({ "steps": [step], "dom_after": false }), Some(25_000), &press).await?;
                    self.pressed();
                    if let Some(hint) = self.receipt(None, &tab, press).await
                        && let Some(first) = done.pointer_mut("/results/0").and_then(Value::as_object_mut)
                    {
                        first.insert("receipt".into(), json!(hint));
                    }
                    results.extend(done["results"].as_array().cloned().unwrap_or_default());
                } else {
                    pending.push(step.clone());
                }
            }
            let mut last = args.clone();
            // The extension refuses an empty batch; a short wait still returns the page.
            last["steps"] = if pending.is_empty() { json!([{ "action": "wait", "ms": 10 }]) } else { json!(pending) };
            let mut res = self.chrome("page.batch", last, Some(25_000)).await?;
            if !pending.is_empty() {
                results.extend(res["results"].as_array().cloned().unwrap_or_default());
            }
            if !results.is_empty() {
                for (i, r) in results.iter_mut().enumerate() {
                    r["step"] = json!(i);
                }
                res["steps_executed"] = json!(results.len());
                res["results"] = json!(results);
            }
            self.remember_labels(&res);
            return Ok(enrich_challenge_handoff(res));
        }

        let first_act = steps[0]
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let mut target: Option<CdpTarget> = None;
        let mut page: Option<CdpPage> = None;
        if first_act != "open" {
            let t = self.resolve_active_target_async().await?;
            let mut p = self.acquire_page(&t, false).await?;
            // Quick probe on pooled socket so mid-batch failures don't occur from stale tab WS.
            if p.eval_json("1").await.is_err() {
                p = self.acquire_page(&t, true).await?;
            }
            page = Some(p);
            target = Some(t);
        }

        let mut results = Vec::with_capacity(steps.len());
        let mut last_step_was_dom = false;

        for (i, step) in steps.iter().enumerate() {
            let act = step
                .get("action")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .with_context(|| format!("step {i} missing `action`"))?
                .to_ascii_lowercase();
            last_step_was_dom = act == "dom";
            match act.as_str() {
                "open" => {
                    let res = self.handle_tabs(&json!({ "action": "open", "url": step.get("url") })).await?;
                    let t = self.resolve_active_target_async().await?;
                    let mut p = self.acquire_page(&t, true).await?;
                    p.wait_dom_settled(2200, 140).await;
                    target = Some(t);
                    page = Some(p);
                    results.push(json!({ "step": i, "action": "open", "result": res }));
                }
                "navigate" => {
                    let url = step
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                        .with_context(|| format!("step {i} navigate requires http(s) url"))?;
                    if page.is_none() {
                        let t = self.resolve_active_target_async().await?;
                        page = Some(self.acquire_page(&t, false).await?);
                        target = Some(t);
                    }
                    let p = page.as_mut().unwrap();
                    p.call("Page.navigate", json!({ "url": url })).await?;
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    p.wait_dom_settled(2400, 140).await;
                    crate::computer_use::mark_capture_stale();
                    results.push(json!({ "step": i, "action": "navigate", "url": url }));
                }
                "switch" => {
                    let tid = step
                        .get("tab_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .with_context(|| format!("step {i} switch requires tab_id"))?
                        .to_string();
                    let port = self.port();
                    let tid_c = tid.clone();
                    crate::virtual_desktop::spawn_blocking(move || activate_target_http(port, &tid_c)).await??;
                    *self.active_tab_id.lock().unwrap() = Some(tid.clone());
                    let t = self.resolve_active_target_async().await?;
                    page = Some(self.acquire_page(&t, true).await?);
                    target = Some(t);
                    crate::computer_use::mark_capture_stale();
                    results.push(json!({ "step": i, "action": "switch", "tab_id": tid }));
                }
                "click" => {
                    let t = target.as_ref().context("no active browser tab")?;
                    let p = page.as_mut().unwrap();
                    let loc = self.exec_click_on_page(grant_page, p, &t.title, step).await?;
                    results.push(json!({ "step": i, "action": "click", "clicked": loc }));
                }
                "fill" => {
                    let t = target.as_ref().context("no active browser tab")?;
                    let p = page.as_mut().unwrap();
                    let res = self.exec_fill_on_page(grant_page, p, &t.title, step).await?;
                    results.push(json!({ "step": i, "action": "fill", "result": res }));
                }
                "press" | "key" => {
                    let p = page.as_mut().context("no active browser tab")?;
                    let key = step
                        .get("key")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .with_context(|| format!("step {i} press requires `key`"))?;
                    let receipt = self.press_key(grant_page, p, key).await?;
                    crate::computer_use::mark_capture_stale();
                    let mut done = json!({ "step": i, "action": "press", "key": key });
                    if let Some(hint) = receipt {
                        done["receipt"] = json!(hint);
                    }
                    results.push(done);
                }
                "scroll" => {
                    let p = page.as_mut().context("no active browser tab")?;
                    let dx = step.get("delta_x").or_else(|| step.get("dx")).and_then(Value::as_f64).unwrap_or(0.0);
                    let dy = step.get("delta_y").or_else(|| step.get("dy")).and_then(Value::as_f64).unwrap_or(500.0);
                    let norm = step.get("coord_space").and_then(Value::as_str) == Some("normalized")
                        || step.get("normalized").and_then(Value::as_bool) == Some(true);
                    let (mut x, mut y) = (
                        step.get("x").and_then(Value::as_f64).unwrap_or(if norm { 500.0 } else { 640.0 }),
                        step.get("y").and_then(Value::as_f64).unwrap_or(if norm { 500.0 } else { 420.0 }),
                    );
                    if norm {
                        let vp = p
                            .eval_json("[window.innerWidth||1920, window.innerHeight||1080]")
                            .await
                            .ok();
                        let vw = vp.as_ref().and_then(|v| v[0].as_f64()).filter(|&n| n > 0.0).unwrap_or(1920.0);
                        let vh = vp.as_ref().and_then(|v| v[1].as_f64()).filter(|&n| n > 0.0).unwrap_or(1080.0);
                        x = ((x.clamp(0.0, 1000.0) / 1000.0) * vw).round();
                        y = ((y.clamp(0.0, 1000.0) / 1000.0) * vh).round();
                    }
                    p.dispatch_scroll(dx, dy, x, y).await?;
                    crate::computer_use::mark_capture_stale();
                    results.push(json!({ "step": i, "action": "scroll", "delta_x": dx, "delta_y": dy }));
                }
                "wait" => {
                    let p = page.as_mut().context("no active browser tab")?;
                    if let Some(needle) = step.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                        let timeout_ms = step.get("timeout_ms").or_else(|| step.get("ms")).and_then(Value::as_u64).unwrap_or(4000).clamp(100, 10_000);
                        let needle_js = serde_json::to_string(&needle.to_ascii_lowercase())?;
                        let check_js = format!(
                            "Boolean(document.body && (document.body.innerText || '').toLowerCase().includes({needle_js}))"
                        );
                        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                        let mut matched = false;
                        while Instant::now() < deadline {
                            if p.eval_json(&check_js).await.ok().and_then(|v| v.as_bool()) == Some(true) {
                                matched = true;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(75)).await;
                        }
                        results.push(json!({ "step": i, "action": "wait", "text": needle, "matched": matched }));
                    } else if step.get("settled").and_then(Value::as_bool) == Some(true) {
                        let timeout_ms = step.get("timeout_ms").or_else(|| step.get("ms")).and_then(Value::as_u64).unwrap_or(1800);
                        let settled = p.wait_dom_settled(timeout_ms, 130).await;
                        results.push(json!({ "step": i, "action": "wait", "settled": settled }));
                    } else {
                        let ms = step.get("ms").and_then(Value::as_u64).unwrap_or(200).clamp(10, 5000);
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        results.push(json!({ "step": i, "action": "wait", "ms": ms }));
                    }
                }
                "dom" => {
                    let p = page.as_mut().context("no active browser tab")?;
                    let dom = Self::exec_dom_on_page(p, step).await?;
                    results.push(json!({ "step": i, "action": "dom", "dom": dom }));
                }
                other => bail!("unknown browser_batch action `{other}` at step {i}"),
            }
        }

        let mut out = json!({
            "ok": true,
            "steps_executed": results.len(),
            "results": results,
        });
        if let (Some(t), Some(mut p)) = (target, page) {
            if !last_step_was_dom
                && let Some(dom) = Self::maybe_dom_after(&mut p, args, true).await?
            {
                out["dom"] = dom;
            }
            let errors = p.take_errors();
            attach_page_errors(&mut out, errors);
            self.release_page(&t, p).await;
        }
        Ok(out)
    }

    async fn handle_eval(&self, args: &Value) -> anyhow::Result<Value> {
        let script = args.get("js").or_else(|| args.get("expression")).and_then(Value::as_str).unwrap_or("");
        if self.gate.is_some() && crate::commit_gate::script_acts(script) {
            bail!("browser_eval only reads pages. Press with browser_click, type with browser_fill, or use browser_batch.");
        }
        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let res = self.chrome("page.eval", args.clone(), None).await?;
            return Ok(res);
        }
        let target = self.resolve_active_target_async().await?;
        let js = args
            .get("js")
            .or_else(|| args.get("expression"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("`js` expression is required for browser_eval")?;
        let mut page = self.acquire_page(&target, false).await?;
        let val = match page.eval_json(js).await {
            Ok(v) => v,
            Err(first_err) if !first_err.to_string().contains("Page JS error") => {
                page = self.acquire_page(&target, true).await?;
                page.eval_json(js).await?
            }
            Err(e) => {
                self.release_page(&target, page).await;
                return Err(e);
            }
        };
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        let mut s = serde_json::to_string(&val).unwrap_or_default();
        if s.len() > 16_000 {
            s.truncate(16_000);
            let mut out = json!({ "ok": true, "truncated": true, "value_preview": s });
            attach_page_errors(&mut out, errors);
            return Ok(out);
        }
        let mut out = json!({ "ok": true, "value": val });
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    /// Public entry point so `computer_access` macros can replay a `browser_batch` directly.
    pub(crate) async fn run_batch(&self, args: &Value) -> anyhow::Result<Value> {
        self.handle_batch("macro", args).await
    }

    async fn handle_upload(&self, args: &Value) -> anyhow::Result<Value> {
        let mut raw_paths = Vec::new();
        if let Some(arr) = args.get("paths").and_then(Value::as_array) {
            for p in arr {
                if let Some(s) = p.as_str() {
                    raw_paths.push(s.to_string());
                }
            }
        } else if let Some(single) = args.get("path").and_then(Value::as_str) {
            raw_paths.push(single.to_string());
        }
        let resolved_paths = resolve_upload_paths(&raw_paths)?;
        let idx = args.get("idx").and_then(Value::as_u64);
        let selector = args.get("selector").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let label = args.get("label").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());

        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            const MAX_EXT_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
            let mut total_bytes: u64 = 0;
            let mut files_payload = Vec::with_capacity(resolved_paths.len());
            for rp in &resolved_paths {
                let file_path = std::path::Path::new(rp);
                let meta = std::fs::metadata(file_path)
                    .with_context(|| format!("cannot read upload file `{}`", file_path.display()))?;
                total_bytes = total_bytes.saturating_add(meta.len());
                if total_bytes > MAX_EXT_UPLOAD_BYTES {
                    bail!(
                        "upload payload exceeds Chrome extension limit ({total_bytes} bytes; max 25 MB)"
                    );
                }
                let bytes = std::fs::read(file_path)
                    .with_context(|| format!("failed reading `{}`", file_path.display()))?;
                let filename = file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("upload.bin")
                    .to_string();
                let ext = file_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let mime = match ext.as_str() {
                    "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                    "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                    "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                    "pdf" => "application/pdf",
                    "png" => "image/png",
                    "jpg" | "jpeg" => "image/jpeg",
                    "webp" => "image/webp",
                    "gif" => "image/gif",
                    "mp4" => "video/mp4",
                    "mp3" => "audio/mpeg",
                    "wav" => "audio/wav",
                    "csv" => "text/csv",
                    "json" => "application/json",
                    "txt" | "md" => "text/plain",
                    "zip" => "application/zip",
                    _ => "application/octet-stream",
                };
                let data_base64 = base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    &bytes,
                );
                files_payload.push(json!({
                    "filename": filename,
                    "mime": mime,
                    "data_base64": data_base64,
                }));
            }
            let mut rpc_args = json!({
                "files": files_payload,
                "dom_after": args.get("dom_after").and_then(Value::as_bool).unwrap_or(true),
                "wait_ms": args.get("wait_ms").and_then(Value::as_u64).unwrap_or(300),
            });
            if let Some(sel) = selector {
                rpc_args["selector"] = json!(sel);
            }
            if let Some(tid) = args.get("tab_id") {
                rpc_args["tab_id"] = tid.clone();
            }
            if let Some(drop_flag) = args.get("drop").and_then(Value::as_bool) {
                rpc_args["drop"] = json!(drop_flag);
            }
            let res = self
                .chrome("page.upload", rpc_args, Some(25_000))
                .await?;
            crate::computer_use::mark_capture_stale();
            return Ok(enrich_challenge_handoff(res));
        }

        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let find_expr = render_find_file_input_js(idx, selector, label)?;
        let obj_id = match page.eval_remote_object(&find_expr).await {
            Ok(Some(oid)) => oid,
            Ok(None) => {
                self.release_page(&target, page).await;
                bail!("No <input type=\"file\"> element found on `{}` (pass `selector` or open the upload form first).", target.title);
            }
            Err(_) => {
                page = self.acquire_page(&target, true).await?;
                page.eval_remote_object(&find_expr)
                    .await?
                    .context("No <input type=\"file\"> element found on active page")?
            }
        };
        let _ = page.call("DOM.enable", json!({})).await;
        page.call(
            "DOM.setFileInputFiles",
            json!({
                "files": resolved_paths,
                "objectId": obj_id,
            }),
        )
        .await?;
        let dom = Self::maybe_dom_after(&mut page, args, false).await?;
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        crate::computer_use::mark_capture_stale();
        let mut out = json!({
            "ok": true,
            "uploaded_count": resolved_paths.len(),
            "files": resolved_paths,
        });
        if let Some(d) = dom {
            out["dom"] = d;
        }
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    async fn handle_download(&self, grant_page: &str, args: &Value) -> anyhow::Result<Value> {
        let save_dir = resolve_download_dir(args.get("save_dir").and_then(Value::as_str))?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| {
                if args.get("idx").is_some()
                    || args.get("selector").is_some()
                    || args.get("text").is_some()
                    || args.get("url").is_some()
                {
                    "trigger".into()
                } else {
                    "list".into()
                }
            });
        if action == "list" {
            let files = list_recent_files_in(&save_dir, 15)?;
            return Ok(json!({
                "ok": true,
                "download_dir": save_dir.display().to_string(),
                "count": files.len(),
                "files": files,
            }));
        }

        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(15_000)
                .clamp(2_000, 60_000);
            let res = self
                .chrome("page.download", args.clone(), Some(timeout_ms.max(25_000) + 5_000))
                .await?;
            return Ok(res);
        }

        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let dl_str = save_dir.display().to_string();
        if page
            .call(
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": "allow",
                    "downloadPath": dl_str,
                    "eventsEnabled": true,
                }),
            )
            .await
            .is_err()
        {
            let _ = page
                .call(
                    "Page.setDownloadBehavior",
                    json!({ "behavior": "allow", "downloadPath": dl_str }),
                )
                .await;
        }
        if action == "prepare" {
            self.release_page(&target, page).await;
            return Ok(json!({
                "ok": true,
                "download_dir": save_dir.display().to_string(),
                "ready": true,
            }));
        }

        page.downloads.clear();
        let before = snapshot_dir_files(&save_dir);
        let started_at = std::time::SystemTime::now();
        if action == "trigger" {
            if let Some(url) = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            {
                let _ = page.call("Page.navigate", json!({ "url": url })).await;
            } else if args.get("idx").is_some()
                || args.get("selector").is_some()
                || args.get("text").is_some()
            {
                self.exec_click_on_page(grant_page, &mut page, &target.title, args).await?;
            } else {
                self.release_page(&target, page).await;
                bail!("browser_download(action='trigger') requires `url`, `idx`, `selector`, or `text`");
            }
        }

        let timeout_ms = args.get("timeout_ms").and_then(Value::as_u64).unwrap_or(12_000).clamp(500, 30_000);
        let begun = Instant::now();
        // `wait` is about a download that began earlier, and may have stopped moving since.
        let since = if action == "wait" { started_at.checked_sub(Duration::from_secs(600)).unwrap_or(started_at) } else { started_at };
        let mut partial = Partial::new(part_bytes(&save_dir, since));
        let mut completed: Option<(PathBuf, u64)> = None;
        let why = loop {
            // Pump pending CDP download events cleanly.
            let _ = page.eval_json("1").await;
            if let Some(ev) = page.downloads.iter().find(|d| d.state == "canceled") {
                let fname = ev.filename.clone();
                self.release_page(&target, page).await;
                bail!("Download canceled ({fname})");
            }
            if let Some(newest) = find_new_completed_file(&save_dir, &before, started_at) {
                completed = Some(newest);
                break String::new();
            }
            // One folder read, about eight times a second, only while a download is awaited.
            if let Some(why) = partial.verdict(part_bytes(&save_dir, since), begun.elapsed(), Duration::from_millis(timeout_ms)) {
                break why;
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        };
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        let Some((path, size_bytes)) = completed else {
            bail!("{why}");
        };
        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let mut out = json!({
            "ok": true,
            "path": path.display().to_string(),
            "filename": filename,
            "size_bytes": size_bytes,
            "download_dir": save_dir.display().to_string(),
        });
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    async fn handle_extract(&self, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let res = self.chrome("page.read", args.clone(), None).await?;
            return Ok(enrich_challenge_handoff(res));
        }
        let mode = args.get("mode").and_then(Value::as_str).unwrap_or("markdown");
        let selector = args.get("selector").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let max_chars = args.get("max_chars").and_then(Value::as_u64).unwrap_or(10_000).clamp(500, 24_000);

        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let expr = render_extract_page_js(mode, selector, max_chars)?;
        let val = match page.eval_json(&expr).await {
            Ok(v) => v,
            Err(_) => {
                page = self.acquire_page(&target, true).await?;
                page.eval_json(&expr).await?
            }
        };
        let errors = page.take_errors();
        self.release_page(&target, page).await;
        let mut out = json!({
            "ok": true,
            "extracted": val,
        });
        attach_page_errors(&mut out, errors);
        Ok(out)
    }

    /// [`Self::handle_tabs`], with the page itself once a tab was opened, moved or switched to.
    async fn tabs_with_page(&self, args: &Value) -> anyhow::Result<Value> {
        let mut out = self.handle_tabs(args).await?;
        let moved = matches!(args["action"].as_str().unwrap_or_default().trim(), "open" | "navigate" | "switch");
        if moved && let Some(map) = out.as_object_mut() {
            if self.should_use_extension() {
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
            // The tab did open. A page that cannot be read yet is not a failed action.
            if let Ok(page) = self.handle_dom(&json!({})).await {
                map.insert("page".into(), page["dom"].clone());
            }
        }
        Ok(out)
    }

    async fn handle_tabs(&self, args: &Value) -> anyhow::Result<Value> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list")
            .trim()
            .to_ascii_lowercase();
        if self.should_use_extension() {
            if matches!(action.as_str(), "open" | "navigate")
                && let Some(u) = args.get("url").and_then(Value::as_str)
            {
                let _ = self.extension.check_url_policy(u)?;
            }
            let method = match action.as_str() {
                "list" => "tabs.list",
                "open" => "tabs.open",
                "navigate" => "tabs.navigate",
                "switch" => "tabs.switch",
                "close" => "tabs.close",
                other => bail!("browser_tabs action must be list|open|navigate|switch|close, got `{other}`"),
            };
            let res = self.chrome(method, args.clone(), None).await?;
            return Ok(res);
        }
        let port = self.port();
        match action.as_str() {
            "list" => {
                if !is_cdp_reachable(port) {
                    return Ok(json!({
                        "ok": true,
                        "chrome_running": false,
                        "count": 0,
                        "tabs": [],
                    }));
                }
                let targets = crate::virtual_desktop::spawn_blocking(move || list_page_targets(port)).await??;
                let active_id = self.active_tab_id.lock().unwrap().clone();
                let tabs: Vec<Value> = targets
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        json!({
                            "id": t.id,
                            "title": t.title,
                            "url": t.url,
                            "active": active_id.as_deref() == Some(t.id.as_str()) || (active_id.is_none() && i == 0),
                        })
                    })
                    .collect();
                Ok(json!({ "ok": true, "chrome_running": true, "count": tabs.len(), "tabs": tabs }))
            }
            "open" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                    .context("`url` (http:// or https://) is required for browser_tabs(action='open')")?;
                self.invalidate_pool().await;
                if !is_cdp_reachable(port) {
                    self.ensure_virtual_chrome(Some(url)).await?;
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let target = self.resolve_active_target_async().await?;
                    let mut page = self.acquire_page(&target, true).await?;
                    page.wait_dom_settled(2200, 140).await;
                    self.release_page(&target, page).await;
                    crate::computer_use::mark_capture_stale();
                    return Ok(json!({ "ok": true, "launched_chrome": true, "tab": { "id": target.id, "url": target.url, "title": target.title } }));
                }
                let url_owned = url.to_string();
                let tab = crate::virtual_desktop::spawn_blocking(move || open_target_http(port, &url_owned)).await??;
                let tid = tab.id.clone();
                let _ = crate::virtual_desktop::spawn_blocking(move || activate_target_http(port, &tid)).await;
                *self.active_tab_id.lock().unwrap() = Some(tab.id.clone());
                if let Ok(mut page) = self.acquire_page(&tab, true).await {
                    page.wait_dom_settled(2200, 140).await;
                    self.release_page(&tab, page).await;
                }
                crate::computer_use::mark_capture_stale();
                Ok(json!({ "ok": true, "tab": { "id": tab.id, "url": tab.url, "title": tab.title } }))
            }
            "navigate" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                    .context("`url` (http:// or https://) is required for browser_tabs(action='navigate')")?;
                if !is_cdp_reachable(port) {
                    self.ensure_virtual_chrome(Some(url)).await?;
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let target = self.resolve_active_target_async().await?;
                    let mut page = self.acquire_page(&target, true).await?;
                    page.wait_dom_settled(2200, 140).await;
                    self.release_page(&target, page).await;
                    crate::computer_use::mark_capture_stale();
                    return Ok(json!({ "ok": true, "launched_chrome": true, "url": target.url }));
                }
                let target = self.resolve_active_target_async().await?;
                let mut page = self.acquire_page(&target, false).await?;
                page.call("Page.navigate", json!({ "url": url })).await?;
                tokio::time::sleep(Duration::from_millis(80)).await;
                page.wait_dom_settled(2400, 140).await;
                let errors = page.take_errors();
                self.release_page(&target, page).await;
                crate::computer_use::mark_capture_stale();
                let mut out = json!({ "ok": true, "tab_id": target.id, "navigated_to": url });
                attach_page_errors(&mut out, errors);
                Ok(out)
            }
            "switch" => {
                let tid = args
                    .get("tab_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("`tab_id` is required for browser_tabs(action='switch')")?
                    .to_string();
                let tid_c = tid.clone();
                crate::virtual_desktop::spawn_blocking(move || activate_target_http(port, &tid_c)).await??;
                *self.active_tab_id.lock().unwrap() = Some(tid.clone());
                self.invalidate_pool().await;
                crate::computer_use::mark_capture_stale();
                Ok(json!({ "ok": true, "active_tab_id": tid }))
            }
            "close" => {
                let tid = args
                    .get("tab_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("`tab_id` is required for browser_tabs(action='close')")?
                    .to_string();
                let tid_c = tid.clone();
                crate::virtual_desktop::spawn_blocking(move || close_target_http(port, &tid_c)).await??;
                {
                    let mut guard = self.active_tab_id.lock().unwrap();
                    if guard.as_deref() == Some(tid.as_str()) {
                        *guard = None;
                    }
                }
                self.invalidate_pool().await;
                crate::computer_use::mark_capture_stale();
                Ok(json!({ "ok": true, "closed_tab_id": tid }))
            }
            other => bail!("unknown browser_tabs action `{other}` (expected list, open, navigate, switch, close)"),
        }
    }
}

fn attach_page_errors(out: &mut Value, errors: Vec<String>) {
    if !errors.is_empty() {
        out["page_errors"] = json!(errors);
    }
}

fn resolve_upload_paths(raw: &[String]) -> anyhow::Result<Vec<String>> {
    if raw.is_empty() {
        bail!("browser_upload requires `paths` (non-empty array of local file paths)");
    }
    let home = crate::computer_platform::home_dir();
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw.iter().take(12) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let expanded = if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
            home.join(rest)
        } else {
            PathBuf::from(trimmed)
        };
        let canon = tm_harness::paths::canonicalize(&expanded)
            .with_context(|| format!("upload file not found: {}", expanded.display()))?;
        if !canon.is_file() {
            bail!("upload path is not a regular file: {}", canon.display());
        }
        if is_sensitive_path(&canon) {
            bail!("refusing to upload sensitive/credential file: {}", canon.display());
        }
        out.push(canon.display().to_string());
    }
    if out.is_empty() {
        bail!("browser_upload requires at least one valid file path");
    }
    Ok(out)
}

fn is_sensitive_path(path: &Path) -> bool {
    if crate::computer_platform::is_sensitive_path(path) {
        return true;
    }
    let lower = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    lower.ends_with("/.taskmaster/supabase.json")
}

fn resolve_download_dir(raw: Option<&str>) -> anyhow::Result<PathBuf> {
    let home = crate::computer_platform::home_dir();
    let path = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
                home.join(rest)
            } else {
                PathBuf::from(s)
            }
        }
        None => home.join("Downloads").join("Taskmaster"),
    };
    if is_sensitive_path(&path) {
        bail!("refusing sensitive download path: {}", path.display());
    }
    std::fs::create_dir_all(&path)
        .with_context(|| format!("failed creating download dir {}", path.display()))?;
    Ok(path)
}

fn snapshot_dir_files(dir: &std::path::Path) -> std::collections::HashMap<String, (u64, std::time::SystemTime)> {
    let mut map = std::collections::HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return map;
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.ends_with(".crdownload") || name.ends_with(".tmp") || name.starts_with('.') {
            continue;
        }
        if let Ok(meta) = ent.metadata()
            && let Ok(mtime) = meta.modified()
        {
            map.insert(name, (meta.len(), mtime));
        }
    }
    map
}

/// Bytes in unfinished files this download is writing, or nothing when it has not started.
fn part_bytes(dir: &std::path::Path, since: std::time::SystemTime) -> Option<u64> {
    let since = since.checked_sub(Duration::from_secs(1)).unwrap_or(since);
    std::fs::read_dir(dir).ok()?.flatten()
        .filter(|e| { let n = e.file_name(); let n = n.to_string_lossy(); n.ends_with(".crdownload") || n.ends_with(".part") })
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.modified().is_ok_and(|t| t >= since))
        .map(|m| m.len())
        .reduce(|a, b| a + b)
}

/// Tells a download that hangs from one that is only large.
struct Partial {
    bytes: Option<u64>,
    moved: Duration,
}

impl Partial {
    const STUCK: Duration = Duration::from_secs(8);
    const LONGEST: Duration = Duration::from_secs(90);

    fn new(bytes: Option<u64>) -> Self {
        Self { bytes, moved: Duration::ZERO }
    }

    /// Why to stop waiting, or nothing while it is worth waiting on.
    fn verdict(&mut self, bytes: Option<u64>, at: Duration, patience: Duration) -> Option<String> {
        if bytes != self.bytes {
            self.bytes = bytes;
            self.moved = at;
        }
        let Some(got) = self.bytes else {
            return (at >= patience).then(|| format!("No download started within {} seconds.", patience.as_secs().max(1)));
        };
        if at.saturating_sub(self.moved) >= Self::STUCK {
            return Some(format!(
                "The download started and then stopped: {got} bytes arrived and nothing more for {} seconds. The site is not sending the file, so fetching the same address again or from a terminal will hang too. Tell the person it did not finish.",
                Self::STUCK.as_secs()
            ));
        }
        (at >= Self::LONGEST.max(patience)).then(|| format!("Still downloading: {got} bytes so far and more is arriving. Look again with action `list` in a while. Do not start it a second time."))
    }
}

fn find_new_completed_file(
    dir: &std::path::Path,
    before: &std::collections::HashMap<String, (u64, std::time::SystemTime)>,
    started_at: std::time::SystemTime,
) -> Option<(PathBuf, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };
    let mut has_active_tmp = false;
    let mut candidates = Vec::new();
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name.ends_with(".crdownload") || name.ends_with(".part") {
            has_active_tmp = true;
            continue;
        }
        let p = ent.path();
        if !p.is_file() || name.ends_with(".tmp") || name.starts_with('.') {
            continue;
        }
        let Ok(meta) = ent.metadata() else { continue };
        let Ok(mtime) = meta.modified() else { continue };
        let is_new = match before.get(&name) {
            Some(&(prev_len, prev_mtime)) => mtime > prev_mtime || (meta.len() != prev_len && meta.len() > 0),
            None => mtime >= started_at.checked_sub(Duration::from_secs(1)).unwrap_or(started_at),
        };
        if is_new && meta.len() > 0 {
            candidates.push((mtime, p, meta.len()));
        }
    }
    if has_active_tmp && candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, p, sz)| (p, sz))
}

fn list_recent_files_in(dir: &std::path::Path, limit: usize) -> anyhow::Result<Vec<Value>> {
    let mut rows = Vec::new();
    for ent in std::fs::read_dir(dir)?.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if let Ok(meta) = ent.metadata() {
            let secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            rows.push((
                secs,
                json!({
                    "name": name,
                    "path": p.display().to_string(),
                    "size_bytes": meta.len(),
                    "modified_unix": secs,
                }),
            ));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    rows.truncate(limit);
    Ok(rows.into_iter().map(|(_, v)| v).collect())
}

fn pick_active_target(targets: &[CdpTarget], preferred: Option<&str>) -> anyhow::Result<CdpTarget> {
    if targets.is_empty() {
        bail!("No open browser tabs found in Virtual Chrome (call `browser_tabs(action='open', url='https://...')` first).");
    }
    if let Some(pid) = preferred
        && let Some(found) = targets.iter().find(|t| t.id == pid)
    {
        return Ok(found.clone());
    }
    Ok(targets
        .iter()
        .find(|t| t.url.starts_with("http://") || t.url.starts_with("https://"))
        .unwrap_or(&targets[0])
        .clone())
}

fn mcp_ok(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn mcp_err(text: &str) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
}

impl BrowserCdpTools {
    /// Start or stop a live browser video/frame recording session via Chrome CDP.
    pub async fn record_action(&self, args: &Value) -> anyhow::Result<Value> {
        self.handle_record(args).await
    }

    /// Inject cookies into Virtual Chrome via CDP `Network.setCookie`.
    pub async fn inject_cookies(&self, cookies: &[Value]) -> anyhow::Result<usize> {
        let port = self.port();
        let preferred = self.active_tab_id.lock().unwrap().clone();
        let target = crate::virtual_desktop::spawn_blocking(move || {
            let targets = list_page_targets(port)?;
            pick_active_target(&targets, preferred.as_deref())
        })
        .await??;
        let mut page = CdpPage::connect(&target.ws_url).await?;
        let mut count = 0usize;
        for cookie in cookies {
            if let Some(name) = cookie.get("name").and_then(Value::as_str)
                && let Some(value) = cookie.get("value").and_then(Value::as_str)
            {
                let mut params = json!({
                    "name": name,
                    "value": value,
                    "path": cookie.get("path").and_then(Value::as_str).unwrap_or("/"),
                });
                if let Some(domain) = cookie.get("domain").and_then(Value::as_str) {
                    params["domain"] = json!(domain);
                } else if let Some(url) = cookie.get("url").and_then(Value::as_str) {
                    params["url"] = json!(url);
                } else if !target.url.is_empty() {
                    params["url"] = json!(target.url);
                }
                if page.call("Network.setCookie", params).await.is_ok() {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    async fn handle_screenshot(&self, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            if let Some(url) = self.chrome_url() {
                let _ = self.extension.check_url_policy(&url)?;
            }
            let res = self.chrome("tabs.screenshot", args.clone(), Some(10_000)).await?;
            return Ok(json!({
                "ok": true,
                "backend": "chrome_extension",
                "tab_id": res.get("tab_id"),
                "url": res.get("url"),
                "title": res.get("title"),
                "mime": res.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg"),
                "width": res.get("width"),
                "height": res.get("height"),
                "captured_bytes": res.get("data_base64").and_then(Value::as_str).map(|s| s.len()).unwrap_or(0),
            }));
        }
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let shot = page
            .call("Page.captureScreenshot", json!({ "format": "jpeg", "quality": 70 }))
            .await?;
        self.release_page(&target, page).await;
        let data = shot.get("data").and_then(Value::as_str).unwrap_or("");
        Ok(json!({
            "ok": true,
            "backend": "cdp",
            "tab_id": target.id,
            "url": target.url,
            "title": target.title,
            "mime": "image/jpeg",
            "captured_bytes": data.len(),
        }))
    }

    async fn handle_wait(&self, args: &Value) -> anyhow::Result<Value> {
        if self.should_use_extension() {
            let res = self.chrome("page.wait", args.clone(), Some(20_000)).await?;
            return Ok(enrich_challenge_handoff(res));
        }
        let target = self.resolve_active_target_async().await?;
        let mut page = self.acquire_page(&target, false).await?;
        let ms = args.get("ms").and_then(Value::as_u64).unwrap_or(0).min(8000);
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        let timeout_ms = args.get("timeout_ms").and_then(Value::as_u64).unwrap_or(5000).min(15_000);
        if let Some(needle) = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            let needle_json = serde_json::to_string(&needle.to_ascii_lowercase())?;
            let expr = format!(
                "(function(){{ return (document.body && document.body.innerText || '').toLowerCase().includes({needle_json}); }})()"
            );
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let mut found = false;
            while Instant::now() < deadline {
                if page.eval_json(&expr).await.ok().and_then(|v| v.as_bool()) == Some(true) {
                    found = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(180)).await;
            }
            self.release_page(&target, page).await;
            return Ok(json!({ "ok": found, "matched_text": needle, "timed_out": !found }));
        }
        page.wait_dom_settled(timeout_ms.min(4000), 150).await;
        self.release_page(&target, page).await;
        Ok(json!({ "ok": true, "settled": true }))
    }

    async fn handle_record(&self, args: &Value) -> anyhow::Result<Value> {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("");
        match action {
            "start" => {
                self.ensure_virtual_chrome(None).await?;
                let fps = args.get("fps").and_then(Value::as_u64).unwrap_or(2).clamp(1, 5);
                let frame_dir = std::env::temp_dir().join(format!(
                    "tm-rec-{}",
                    crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())
                ));
                std::fs::create_dir_all(&frame_dir)?;
                let port = self.port();
                let preferred = self.active_tab_id.lock().unwrap().clone();
                let dir_clone = frame_dir.clone();
                let handle = tokio::spawn(async move {
                    let mut idx = 0u32;
                    let interval = Duration::from_millis(1000 / fps);
                    while idx < 180 {
                        let tab_pref = preferred.clone();
                        let target = crate::virtual_desktop::spawn_blocking(move || {
                            let targets = list_page_targets(port)?;
                            pick_active_target(&targets, tab_pref.as_deref())
                        })
                        .await;
                        if let Ok(Ok(tgt)) = target
                            && let Ok(mut page) = CdpPage::connect(&tgt.ws_url).await
                            && let Ok(resp) = page.call("Page.captureScreenshot", json!({ "format": "png" })).await
                            && let Some(b64) = resp["data"].as_str()
                            && let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
                        {
                            idx += 1;
                            let _ = std::fs::write(dir_clone.join(format!("frame_{idx:04}.png")), bytes);
                        }
                        tokio::time::sleep(interval).await;
                    }
                });
                if let Some((old_dir, prev)) = self.recording.lock().unwrap().replace((frame_dir.clone(), handle.abort_handle())) {
                    prev.abort();
                    let _ = std::fs::remove_dir_all(old_dir);
                }
                Ok(json!({ "ok": true, "recording": true, "frames_dir": frame_dir.display().to_string() }))
            }
            "stop" => {
                let taken = self.recording.lock().unwrap().take();
                let Some((frame_dir, abort)) = taken else {
                    anyhow::bail!("no active browser recording");
                };
                abort.abort();
                let out_dir = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir)
                    .join("Documents")
                    .join("Taskmaster")
                    .join("recordings");
                let _ = std::fs::create_dir_all(&out_dir);
                let stem = crate::secret::random_hex(4).unwrap_or_else(|_| "rec".into());
                let webm_path = out_dir.join(format!("browser-{stem}.webm"));
                let ff = tokio::process::Command::new("ffmpeg")
                    .args(["-y", "-framerate", "2", "-i"])
                    .arg(frame_dir.join("frame_%04d.png"))
                    .arg(&webm_path)
                    .output()
                    .await;
                let saved = if ff.is_ok_and(|o| o.status.success()) && webm_path.exists() {
                    let _ = std::fs::remove_dir_all(&frame_dir);
                    webm_path.display().to_string()
                } else {
                    frame_dir.display().to_string()
                };
                Ok(json!({ "ok": true, "recording": false, "path": saved }))
            }
            other => anyhow::bail!("browser_record action must be 'start' or 'stop', got `{other}`"),
        }
    }
}

#[async_trait::async_trait]
impl Extension for BrowserCdpTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if self.coding_run_enabled {
            let role = crate::web_access::WebRole::from_grant(grant);
            if !matches!(role, crate::web_access::WebRole::Planner | crate::web_access::WebRole::Worker) {
                return Vec::new();
            }
            if !crate::virtual_desktop::status().available
                && !is_cdp_reachable(self.port())
                && crate::computer_platform::find_chrome_binary().is_none()
            {
                return Vec::new();
            }
        } else if !self.extension.is_connected()
            && crate::virtual_desktop::active_virtual_display().is_none()
            && !is_cdp_reachable(self.port())
        {
            return Vec::new();
        }
        let click_name = if self.coding_run_enabled { "browser_cdp_click" } else { "browser_click" };
        vec![
            json!({
                "name": "browser_dom",
                "description": "ULTRA-FAST (~15ms) live DOM inspection of the active Virtual Chrome tab over CDP! Returns URL, title, visible page text, and every visible interactive element (`idx`, `tag`, `role`, `label`, `value`, `selector`, and `0–1000` coords). ALWAYS prefer this over `computer_screen` + OCR when working on web apps (LinkedIn, Gmail, YouTube, WhatsApp Web, GitHub, etc.).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "filter": { "type": "string", "description": "Optional case-insensitive substring filter (e.g. 'send', 'search', 'message')" },
                        "max_elements": { "type": "integer", "description": "Max interactive elements to return (default 80, max 150)" },
                        "include_text": { "type": "boolean", "description": "Include up to 1400 chars of visible page text (default true)" }
                    }
                }
            }),
            json!({
                "name": click_name,
                "description": "Click an exact element in Chrome via CDP (~15ms, zero OCR misses, works across open shadow roots and same-origin iframes). Target by `idx` from `browser_dom`, CSS `selector`, or visible `text`. Returns the updated page, so do not call `browser_dom` after it.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "idx": { "type": "integer", "description": "Element `idx` returned by the latest `browser_dom` call" },
                        "selector": { "type": "string", "description": "CSS selector (e.g. '#submit', '[aria-label=\"Send\"]')" },
                        "text": { "type": "string", "description": "Visible button/link label or aria-label to match" },
                        "dom_after": { "type": "boolean", "description": "Return the updated page (default true)" },
                        "wait_ms": { "type": "integer", "description": "Optional ms (0-3000) to settle before `dom_after` (default 120)" }
                    }
                }
            }),
            json!({
                "name": "browser_fill",
                "description": "Focus an input/textarea/contenteditable field in Chrome and insert text instantaneously via native CDP `Input.insertText` (~15ms — works on React, LinkedIn, Gmail, WhatsApp Web, Unicode, emojis, multiline text, and shadow/iframe inputs!). Set `submit: true` to press Enter. Returns the updated page, so do not call `browser_dom` after it.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Text to insert into the field" },
                        "idx": { "type": "integer", "description": "Element `idx` from `browser_dom`" },
                        "selector": { "type": "string", "description": "CSS selector of the input/contenteditable" },
                        "label": { "type": "string", "description": "Visible label, placeholder, or aria-label of the input" },
                        "clear": { "type": "boolean", "description": "Clear existing value before inserting (default true)" },
                        "submit": { "type": "boolean", "description": "Press Enter immediately after filling (default false)" },
                        "dom_after": { "type": "boolean", "description": "Return the updated page (default true)" },
                        "wait_ms": { "type": "integer", "description": "Optional ms (0-3000) to settle before `dom_after` (default 120)" }
                    }
                }
            }),
            json!({
                "name": "browser_batch",
                "description": "FASTEST browser execution (~30-200ms): execute up to 12 browser actions sequentially over one persistent CDP connection, automatically returning the updated DOM at the end (unless `dom_after: false`). Actions: `open` (url), `navigate` (url), `switch` (tab_id), `click` (idx/selector/text), `fill` (text, idx/selector/label, clear, submit), `press` (key), `scroll` (delta_y/delta_x), `wait` (ms OR text+timeout_ms), `dom`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["steps"],
                    "properties": {
                        "steps": {
                            "type": "array",
                            "maxItems": 12,
                            "items": {
                                "type": "object",
                                "required": ["action"],
                                "properties": {
                                    "action": { "type": "string", "enum": ["open", "navigate", "switch", "click", "fill", "press", "key", "scroll", "wait", "dom"] },
                                    "url": { "type": "string" },
                                    "tab_id": { "type": "string" },
                                    "idx": { "type": "integer" },
                                    "selector": { "type": "string" },
                                    "label": { "type": "string" },
                                    "text": { "type": "string" },
                                    "clear": { "type": "boolean" },
                                    "submit": { "type": "boolean" },
                                    "key": { "type": "string" },
                                    "delta_x": { "type": "number" },
                                    "delta_y": { "type": "number" },
                                    "ms": { "type": "integer" },
                                    "timeout_ms": { "type": "integer" },
                                    "settled": { "type": "boolean", "description": "For wait: resolve as soon as DOM mutations settle" },
                                    "filter": { "type": "string" },
                                    "include_text": { "type": "boolean" }
                                }
                            }
                        },
                        "dom_after": { "type": "boolean", "description": "Return final DOM snapshot after batch completes (default true)" },
                        "wait_ms": { "type": "integer", "description": "Ms to wait before trailing `dom_after` (default 120)" },
                        "filter": { "type": "string", "description": "Optional DOM filter for trailing `dom_after`" },
                        "include_text": { "type": "boolean", "description": "Include page_text in trailing `dom_after` (default true)" }
                    }
                }
            }),
            json!({
                "name": "browser_eval",
                "description": "Execute a JavaScript expression in the active Chrome tab and return the JSON result (~15ms).",
                "inputSchema": {
                    "type": "object",
                    "required": ["js"],
                    "properties": {
                        "js": { "type": "string", "description": "JavaScript expression or IIFE to evaluate in the page" }
                    }
                }
            }),
            json!({
                "name": "browser_tabs",
                "description": "Manage Chrome tabs over CDP: `list`, `open(url)`, `navigate(url)`, `switch(tab_id)`, or `close(tab_id)`. `open`, `navigate` and `switch` return the page's text and elements, so do not call `browser_dom` after them. Automatically launches Virtual Chrome if not running yet in Virtual mode.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "open", "navigate", "switch", "close"] },
                        "url": { "type": "string", "description": "http(s):// URL for `open` or `navigate`" },
                        "tab_id": { "type": "string", "description": "Tab ID from `list` for `switch` or `close`" }
                    }
                }
            }),
            json!({
                "name": "browser_upload",
                "description": "Upload local file(s) straight to an <input type='file'> (including shadow roots & iframes) via CDP `DOM.setFileInputFiles` — completely bypasses slow native OS file picker dialogs!",
                "inputSchema": {
                    "type": "object",
                    "required": ["paths"],
                    "properties": {
                        "paths": { "type": "array", "items": { "type": "string" }, "description": "Local file path(s) to attach (e.g. ~/Downloads/deck.pptx)" },
                        "idx": { "type": "integer", "description": "Optional `idx` of <input type='file'> from `browser_dom`" },
                        "selector": { "type": "string", "description": "Optional CSS selector for <input type='file'>" },
                        "label": { "type": "string", "description": "Optional aria-label/name/accept hint to match" },
                        "dom_after": { "type": "boolean" }
                    }
                }
            }),
            json!({
                "name": "browser_download",
                "description": "Configure Chrome downloads into a local folder, trigger a download (`idx`/`selector`/`text`/`url`), wait for completion, and return exact saved file path & size (`action`: `trigger`, `wait`, `prepare`, `list`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["trigger", "wait", "prepare", "list"] },
                        "save_dir": { "type": "string", "description": "Optional directory (default ~/Downloads/Taskmaster)" },
                        "url": { "type": "string", "description": "Direct file URL when action=trigger" },
                        "idx": { "type": "integer", "description": "Button/link idx to click when action=trigger" },
                        "selector": { "type": "string" },
                        "text": { "type": "string" },
                        "timeout_ms": { "type": "integer", "description": "Max ms to wait (default 12000)" }
                    }
                }
            }),
            json!({
                "name": "browser_extract",
                "description": "Extract clean structured content from the active Chrome tab (~15ms): full readable `markdown`, HTML `tables` (headers+rows), clean deduplicated `links`, or main `article` text without scrolling screenshots.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["markdown", "tables", "links", "article"] },
                        "selector": { "type": "string", "description": "Optional CSS selector scoping extraction" },
                        "max_chars": { "type": "integer", "description": "Max output chars (default 10000, max 24000)" }
                    }
                }
            }),
            json!({
                "name": "browser_record",
                "description": "Start or stop video/GIF recording of the active Chrome tab and return the saved file path.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["start", "stop"] },
                        "fps": { "type": "integer", "description": "Capture FPS when starting (default 2, max 5)" }
                    }
                }
            }),
            json!({
                "name": "browser_screenshot",
                "description": "Capture a fresh screenshot of the active Chrome tab (via the Chrome Extension or CDP) and cache it for desktop and phone live preview.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "format": { "type": "string", "enum": ["jpeg", "png"] },
                        "quality": { "type": "integer", "description": "JPEG quality 30-95 (default 70)" }
                    }
                }
            }),
            json!({
                "name": "browser_wait",
                "description": "Wait for visible text to appear, a URL change, or DOM mutations to settle in the active Chrome tab.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "Wait until this text appears on the page" },
                        "ms": { "type": "integer", "description": "Optional fixed wait in milliseconds (0-8000)" },
                        "timeout_ms": { "type": "integer", "description": "Max milliseconds to wait (default 5000, max 15000)" }
                    }
                }
            }),
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if self.coding_run_enabled {
            let role = crate::web_access::WebRole::from_grant(grant);
            if !matches!(role, crate::web_access::WebRole::Planner | crate::web_access::WebRole::Worker) {
                return None;
            }
        }
        let stripped = tm_dictionary::strip_dict_prefix(name);
        // An action answers with the page it led to. Asking for it separately costs the bot a whole
        // model turn, which is far more than the snapshot.
        let mut args = args.clone();
        if matches!(stripped, "browser_click" | "browser_cdp_click" | "browser_fill")
            && let Some(map) = args.as_object_mut()
        {
            map.entry("dom_after").or_insert(json!(true));
        }
        let args = &args;
        let presses = || self.gate.as_ref().map_or(0, |g| g.evidence.press_count());
        let before = presses();
        let mut res = self.run_tool(stripped, grant, args).await?;
        if let Err(err) = &res
            && !err.is::<Refused>()
            && self.browser_died(err).await
        {
            crate::log::note(&format!("browser: `{stripped}` found the bot's Chrome gone, starting it again: {err:#}"));
            res = match self.revive().await {
                Ok(()) if can_repeat(stripped, args) => self.run_tool(stripped, grant, args).await?,
                Ok(()) => res.map_err(|err| err.context("The browser had stopped and was started again. This action was not repeated, because it may already have gone through. Look at the page first")),
                Err(again) => res.map_err(|err| err.context(format!("The browser stopped and could not be started again ({again:#})"))),
            };
        }
        Some(match res {
            Ok(val) => mcp_ok(&val.to_string()),
            // The error came from something after the press. Without this it reads as "not sent".
            Err(err) if presses() > before && !err.is::<Refused>() => {
                mcp_err(&format!("{err:#}\nA send, payment or delete was already pressed in this call. Do not press it again. Look at the page first."))
            }
            Err(err) => mcp_err(&format!("{err:#}")),
        })
    }
}

impl BrowserCdpTools {
    async fn run_tool(&self, tool: &str, grant: &Grant, args: &Value) -> Option<anyhow::Result<Value>> {
        Some(match tool {
            "browser_dom" => self.handle_dom(args).await,
            "browser_click" | "browser_cdp_click" => self.handle_click(&grant.page, args).await,
            "browser_fill" => self.handle_fill(&grant.page, args).await,
            "browser_batch" => self.handle_batch(&grant.page, args).await,
            "browser_eval" => self.handle_eval(args).await,
            "browser_tabs" => self.tabs_with_page(args).await,
            "browser_upload" => self.handle_upload(args).await,
            "browser_download" => self.handle_download(&grant.page, args).await,
            "browser_extract" => self.handle_extract(args).await,
            "browser_record" => self.handle_record(args).await,
            "browser_screenshot" => self.handle_screenshot(args).await,
            "browser_wait" => self.handle_wait(args).await,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_download_is_not_taken_for_a_large_one() {
        let s = Duration::from_secs;
        let patience = s(12);
        let mut none = Partial::new(None);
        assert_eq!(none.verdict(None, s(11), patience), None);
        assert!(none.verdict(None, s(12), patience).unwrap().starts_with("No download started"));
        let mut stuck = Partial::new(None);
        assert_eq!(stuck.verdict(Some(9), s(1), patience), None);
        assert_eq!(stuck.verdict(Some(9), s(8), patience), None);
        assert!(stuck.verdict(Some(9), s(9), patience).unwrap().contains("stopped: 9 bytes"));
        let mut large = Partial::new(None);
        for t in 1..90 {
            assert_eq!(large.verdict(Some(t * 1_000_000), s(t), patience), None, "still arriving at {t} s");
        }
        assert!(large.verdict(Some(90_000_000), s(90), patience).unwrap().starts_with("Still downloading"));
    }

    #[test]
    fn unreachable_port_returns_false_quickly() {
        // Ephemeral unused port should fail fast (<800ms) without hanging.
        let start = Instant::now();
        assert!(!is_cdp_reachable(19229));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn tools_advertise_five_cdp_tools_when_enabled() {
        let tools = BrowserCdpTools::with_port(19229);
        // When neither virtual desktop nor port 19229 is active, tools() stays empty so Host mode stays clean.
        let grant = Grant { run: "r".into(), page: "main".into(), unit: String::new() };
        assert!(tools.tools(&grant).is_empty());
    }

    #[tokio::test]
    async fn coding_run_cdp_restricts_to_planner_and_worker_roles() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let port = listener.local_addr().unwrap().port();
        // Keep listener open so `is_cdp_reachable(port)` succeeds cleanly without launching Chrome.
        let _keep = listener;

        let tools = Arc::new(BrowserCdpTools {
            fixed_port: Some(port),
            active_tab_id: Mutex::new(None),
            pool: tokio::sync::Mutex::new(None),
            recording: Mutex::new(None),
            coding_run_enabled: true,
            extension: ChromeExtensionHub::in_memory(),
            confirmer: None,
            gate: None,
            ext_labels: Mutex::default(),
            chrome_tab: Mutex::default(),
            typed_at: Mutex::default(),
            last_url: Mutex::default(),
        });

        let planner = Grant { run: "r".into(), page: "master".into(), unit: String::new() };
        let worker = Grant { run: "r".into(), page: "home".into(), unit: String::new() };
        let reviewer = Grant { run: "r".into(), page: "reviewer".into(), unit: String::new() };
        let verifier = Grant { run: "r".into(), page: "verifier".into(), unit: String::new() };

        assert_eq!(tools.tools(&planner).len(), 12);
        assert_eq!(tools.tools(&worker).len(), 12);
        assert!(tools.tools(&reviewer).is_empty());
        assert!(tools.tools(&verifier).is_empty());

        assert!(tools.call(&reviewer, "browser_tabs", &json!({})).await.is_none());
        assert!(tools.call(&verifier, "browser_dom", &json!({})).await.is_none());
    }

    #[tokio::test]
    async fn browser_upload_blocks_sensitive_files_and_extract_script_renders_cleanly() {
        let dir = std::env::temp_dir().join(format!("tm-cdp-upload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".ssh")).unwrap();
        let secret = dir.join(".ssh").join("id_ed25519");
        std::fs::write(&secret, "PRIVATE").unwrap();
        let err = resolve_upload_paths(&[secret.display().to_string()]).unwrap_err();
        assert!(err.to_string().contains("sensitive"), "{err:#}");

        let ok_file = dir.join("report.txt");
        std::fs::write(&ok_file, "ok").unwrap();
        let ok = resolve_upload_paths(&[ok_file.display().to_string()]).unwrap();
        assert_eq!(ok.len(), 1);

        let ex_js = render_extract_page_js("tables", None, 4000).unwrap();
        assert!(ex_js.contains("collectRoots"));
        assert!(!ex_js.contains("__COLLECT_ROOTS__"));

        let up_js = render_find_file_input_js(None, None, Some("resume")).unwrap();
        assert!(up_js.contains("input[type=\"file\"]"));
        assert!(!up_js.contains("__COLLECT_ROOTS__"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn browser_batch_validates_steps_and_renders_shadow_iframe_dom_scripts() {
        let tools = BrowserCdpTools::with_port(19229);
        let grant = Grant { run: "r".into(), page: "main".into(), unit: String::new() };

        let empty = tools
            .call(&grant, "browser_batch", &json!({ "steps": [] }))
            .await
            .expect("call returns error mcp payload");
        assert_eq!(empty.get("isError").and_then(Value::as_bool), Some(true));

        let too_many: Vec<Value> = (0..13).map(|_| json!({ "action": "wait", "ms": 10 })).collect();
        let over = tools
            .call(&grant, "browser_batch", &json!({ "steps": too_many }))
            .await
            .expect("call returns error mcp payload");
        assert_eq!(over.get("isError").and_then(Value::as_bool), Some(true));

        let dom_js = render_dom_snapshot_js("send", 50, true).unwrap();
        assert!(dom_js.contains("shadowRoot"));
        assert!(dom_js.contains("contentDocument"));
        assert!(!dom_js.contains("__COLLECT_ROOTS__"));

        let loc_js = render_locate_js(Some(3), None, None, false, None).unwrap();
        assert!(loc_js.contains("frameOffset"));
        assert!(!loc_js.contains("__COLLECT_ROOTS__"));

        assert_eq!(parse_cdp_key_combo("Ctrl+Shift+a").unwrap(), (10, "a".into()));
    }

    #[test]
    fn coding_run_cdp_avoids_browser_click_name_collision() {
        let tools = BrowserCdpTools::for_coding_run(true);
        let worker = Grant { run: "r".into(), page: "main".into(), unit: String::new() };
        let listed = tools.tools(&worker);
        let names: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
        if !names.is_empty() {
            assert!(!names.contains(&"browser_click"), "coding run CDP must not emit duplicate browser_click: {names:?}");
            assert!(names.contains(&"browser_cdp_click"), "coding run CDP should emit browser_cdp_click: {names:?}");
            let uniq: std::collections::HashSet<&str> = names.iter().copied().collect();
            assert_eq!(uniq.len(), names.len(), "CDP tool list must contain unique names");
        }
    }

    #[tokio::test]
    async fn connected_chrome_extension_routes_browser_tools_and_enforces_confirmer() {
        let hub = ChromeExtensionHub::in_memory();
        let mut guard = hub.attach_stream("0.1.0".into(), "Chrome".into());
        let sess_id = guard.session_id.clone();
        hub.handle_hello(crate::chrome_extension::ExtensionHello {
            session_id: sess_id.clone(),
            version: "0.1.0".into(),
            browser: "Chrome".into(),
            paused: Some(false),
            active_tab_id: Some(7),
            tabs: vec![crate::chrome_extension::ExtensionTab {
                id: 7,
                window_id: 1,
                title: "Shop".into(),
                url: "https://shop.example.com/cart".into(),
                active: true,
                status: "complete".into(),
                incognito: false,
            }],
        })
        .unwrap();

        let denied_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let denied_flag = Arc::clone(&denied_calls);
        let confirmer: BrowserActionConfirmer = Arc::new(move |_page, _reason, _summary, _url| {
            let count = denied_flag.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move { Ok(count > 0) })
        });

        let tools = BrowserCdpTools::with_extension_hub(19229, Arc::clone(&hub), Some(confirmer));
        let grant = Grant { run: "s1".into(), page: "coordinator".into(), unit: String::new() };
        // Even with unreachable CDP port 19229 and no Virtual Desktop, connected extension exposes all 12 tools.
        assert_eq!(tools.tools(&grant).len(), 12);

        // Sensitive click ("Place Order") is denied on first confirmer call before touching extension.
        let denied = tools
            .call(&grant, "browser_click", &json!({ "text": "Place Order" }))
            .await
            .expect("returns mcp reply");
        assert_eq!(denied["isError"], true);
        assert!(denied["content"][0]["text"].as_str().unwrap_or("").contains("declined"));

        // Spawn mock extension responder for page.dom (including CAPTCHA detection) and approved click.
        let hub_bg = Arc::clone(&hub);
        let responder = tokio::spawn(async move {
            for _ in 0..2 {
                let cmd = guard.rx.recv().await.expect("command");
                let payload = if cmd.method == "page.dom" {
                    json!({
                        "url": "https://shop.example.com/cart",
                        "elements": [{ "idx": 1, "label": "Place Order" }],
                        "challenge_detected": { "detected": true, "kind": "turnstile" }
                    })
                } else {
                    json!({ "ok": true, "clicked": "Place Order" })
                };
                hub_bg.handle_reply(crate::chrome_extension::ExtensionReply {
                    session_id: sess_id.clone(),
                    id: cmd.id,
                    ok: true,
                    result: Some(payload),
                    error: None,
                });
            }
            guard
        });

        let dom_reply = tools.call(&grant, "browser_dom", &json!({})).await.unwrap();
        assert_ne!(dom_reply.get("isError").and_then(Value::as_bool), Some(true));
        let dom_text = dom_reply["content"][0]["text"].as_str().unwrap();
        assert!(dom_text.contains("chrome_extension"), "{dom_text}");
        assert!(dom_text.contains("human_required"), "{dom_text}");

        // Second sensitive click is approved by confirmer and reaches extension.
        let click_reply = tools
            .call(&grant, "browser_click", &json!({ "text": "Place Order" }))
            .await
            .unwrap();
        assert_ne!(click_reply.get("isError").and_then(Value::as_bool), Some(true));
        assert_eq!(denied_calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        let _guard = responder.await.unwrap();
    }

    /// Four sites in a real Chrome: one sends, one says so in a notice, one does nothing, one fails.
    /// `cargo test -p tm-daemon --lib receipts_in_a_real_browser -- --ignored`
    #[tokio::test]
    #[ignore = "starts Chrome"]
    async fn receipts_in_a_real_browser() {
        use crate::outcome::State;
        let Some(chrome) = crate::computer_platform::find_chrome_binary() else { return };
        let dir = std::env::temp_dir().join(format!("tm-receipts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut child = std::process::Command::new(chrome)
            .args(["--headless=new", "--no-first-run", "--remote-allow-origins=*", &format!("--remote-debugging-port={port}"), &format!("--user-data-dir={}", dir.display()), "about:blank"])
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        for _ in 0..100 {
            if is_cdp_reachable(port) { break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let html = |body: &str| format!("<body><div id=log><p>Earlier line</p></div><textarea id=t aria-label=Message></textarea><button id=b onclick=\"window.n=(window.n||0)+1;{body}\">Send</button><div id=note role=status></div>");
        let mut seen = Vec::new();
        for (script, enter) in [
            ("const p=document.createElement('p');p.textContent=t.value;log.append(p);t.value=''", false),
            ("setTimeout(()=>{note.textContent='Your message has been sent';t.value=''},300)", false),
            ("", false),
            ("note.textContent='Message could not be sent'", false),
            ("", true),
        ] {
            let asker: crate::commit_gate::Asker = Arc::new(|_, _| Box::pin(async { None }));
            let gate = CommitGate::new("", true, "autonomous", asker);
            let mut tools = Arc::into_inner(BrowserCdpTools::with_port(port)).unwrap();
            tools.gate = Some(Arc::clone(&gate));
            let target = open_target_http(port, "about:blank").unwrap();
            *tools.active_tab_id.lock().unwrap() = Some(target.id.clone());
            let page = serde_json::to_string(&html(script)).unwrap();
            tools.handle_eval_raw(&format!("document.write({page}),document.close(),1")).await.unwrap();
            let words = json!({ "selector": "#t", "text": "Practice starts at six tomorrow", "submit": enter });
            tools.handle_fill("main", &words).await.unwrap();
            if !enter {
                let out = tools.handle_click("main", &json!({ "selector": "#b" })).await.unwrap();
                assert!(out["clicked"]["receipt"].is_string(), "{out}");
                assert_eq!(tools.handle_eval_raw("window.n").await.unwrap(), 1, "pressed once");
            }
            let begun = Instant::now();
            tools.look_again().await;
            assert!(begun.elapsed() < Duration::from_millis(300), "{:?}", begun.elapsed());
            assert_eq!(gate.evidence.press_count(), 1);
            seen.push(gate.evidence.press_findings()[0].state);
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        // Enter in a text box only starts a new line here, so nothing was sent.
        assert_eq!(seen[..4], [State::Confirmed, State::Confirmed, State::Missing, State::Missing]);
        assert_ne!(seen[4], State::Confirmed);
    }

    #[test]
    fn only_reading_is_done_again_after_a_restart() {
        for (tool, args) in [("browser_dom", json!({})), ("browser_extract", json!({})), ("browser_tabs", json!({ "action": "open", "url": "https://a.b" }))] {
            assert!(can_repeat(tool, &args), "{tool}");
        }
        for tool in ["browser_click", "browser_cdp_click", "browser_fill", "browser_batch", "browser_eval", "browser_upload", "browser_download"] {
            assert!(!can_repeat(tool, &json!({})), "{tool}");
        }
        assert!(!can_repeat("browser_tabs", &json!({ "action": "close" })));
    }

    /// Two bots, two real Chromes, one page server on this machine. Run by hand with a throwaway HOME:
    /// `cargo test -p tm-daemon --lib two_bots_work_at_once -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "starts two displays and two Chromes"]
    async fn two_bots_work_at_once() {
        use crate::virtual_desktop::{ComputerTarget, with_target};
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let submits = Arc::new(AtomicUsize::new(0));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::clone(&submits);
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let count = Arc::clone(&count);
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    if req.starts_with("POST /submit") {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    let who = req.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                    let body = format!(
                        "<title>{who}</title><h1>Page of {who}</h1><button style='position:fixed;left:0;top:0;width:100vw;height:60vh' \
                         onclick=\"fetch('/submit',{{method:'POST'}});this.textContent='Saved for {who}'\">Save for {who}</button>"
                    );
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                });
            }
        });
        let grant = Grant { run: "t".into(), page: "main".into(), unit: String::new() };
        let bot = |id: &'static str| {
            let (base, grant) = (base.clone(), grant.clone());
            async move {
                let target = ComputerTarget::virtual_for(id);
                let on = target.clone();
                tokio::task::spawn_blocking(move || on.ensure()).await.unwrap().unwrap();
                let tools = BrowserCdpTools::with_extension_hub(0, ChromeExtensionHub::in_memory(), None);
                let mut tools = Arc::try_unwrap(tools).ok().unwrap();
                tools.fixed_port = None;
                with_target(target.clone(), async {
                    let begun = Instant::now();
                    let opened = tools.call(&grant, "browser_tabs", &json!({ "action": "open", "url": format!("{base}/{id}") })).await.unwrap().to_string();
                    assert!(!opened.contains("\"isError\":true"), "{opened}");
                    let page = tools.call(&grant, "browser_dom", &json!({})).await.unwrap().to_string();
                    println!("{id}: page read after {:?}", begun.elapsed());
                    assert!(page.contains(&format!("Page of {id}")), "{page}");
                    let shot = crate::virtual_desktop::spawn_blocking(|| crate::computer_use::watch_frame(None)).await.unwrap().unwrap();
                    let act = json!({ "action": "click", "x": 500, "y": 500 });
                    let named = tools.control_under(&act).await;
                    println!("{id}: {named:?}");

                    // The browser dies. Looking brings it back on the same page.
                    let port = tools.port();
                    let kill = |port: u16| {
                        let out = std::process::Command::new("pkill").args(["-KILL", "-f", "--", &format!("--remote-debugging-port={port}")]).status();
                        assert!(out.unwrap().success());
                        std::thread::sleep(Duration::from_millis(400));
                        assert!(!is_cdp_reachable(port));
                    };
                    kill(port);
                    let begun = Instant::now();
                    let again = tools.call(&grant, "browser_dom", &json!({})).await.unwrap().to_string();
                    println!("{id}: back after {:?}", begun.elapsed());
                    assert!(again.contains(&format!("Page of {id}")), "{again}");
                    (shot.hash, named, tools.port())
                })
                .await
            }
        };
        let (one, two) = tokio::join!(bot("e2e-one"), bot("e2e-two"));
        assert_ne!(one.0, two.0, "each saw its own screen");
        assert_ne!(one.2, two.2);
        assert!(one.1.unwrap().contains("Save for e2e-one"));
        assert!(two.1.unwrap().contains("Save for e2e-two"));
        assert_eq!(submits.load(Ordering::SeqCst), 0, "nothing was pressed by looking");

        // A press that finds the browser gone is reported, not done again.
        with_target(ComputerTarget::virtual_for("e2e-one"), async {
            let tools = BrowserCdpTools::with_extension_hub(0, ChromeExtensionHub::in_memory(), None);
            let mut tools = Arc::try_unwrap(tools).ok().unwrap();
            tools.fixed_port = None;
            let ok = tools.call(&grant, "browser_click", &json!({ "text": "Save for e2e-one" })).await.unwrap().to_string();
            assert!(ok.contains("clicked"), "{ok}");
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(submits.load(Ordering::SeqCst), 1);

            // The same key twice with nothing to show for it earns advice. One that works does not.
            let dir = std::env::temp_dir().join(format!("tm-e2e-{}", std::process::id()));
            let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(&dir));
            let desktop = crate::computer_use::ComputerTools::new(true, Arc::new(crate::live::Live::new(store)));
            let press = async |key: &str| desktop.call(&grant, "computer_act", &json!({ "action": "press", "key": key })).await.unwrap().to_string();
            assert!(!press("F9").await.contains("did not change"));
            let second = press("F9").await;
            assert!(second.contains("did not change") && second.contains("browser_click"), "{second}");
            tools.call(&grant, "browser_eval", &json!({ "js": "document.onkeydown=()=>{document.body.style.background=['red','blue','green','black'][window.n=((window.n||0)+1)%4];document.querySelector('button')?.remove();}" })).await;
            for _ in 0..6 {
                let out = press("Down").await;
                assert!(!out.contains("did not change") && !out.contains("CIRCUIT_BREAKER"), "{out}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        })
        .await;
        tokio::task::spawn_blocking(crate::virtual_desktop::stop_all).await.unwrap();
    }
}
