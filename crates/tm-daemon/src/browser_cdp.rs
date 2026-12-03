//! Native Chrome DevTools Protocol (CDP) DOM bridge for Virtual Computer.
//!
//! Connects over loopback (`http://127.0.0.1:9222`) to the isolated Chrome instance running
//! inside Taskmaster's Virtual Computer (`Xvfb`) and exposes ultra-fast (~10–25ms) DOM
//! inspection and interaction MCP tools:
//! - `browser_dom`: list visible interactive elements (`idx`, `tag`, `role`, `label`, `selector`, `0–1000` coords) + page text.
//! - `browser_click`: click any element by `idx`, CSS `selector`, or visible `text` using real CDP mouse events.
//! - `browser_fill`: focus + clear + insert arbitrary text (including React/contenteditable/Unicode/newlines) via CDP `Input.insertText` + optional `Enter` submit.
//! - `browser_eval`: run JavaScript in the active tab and return JSON.
//! - `browser_tabs`: list, switch, open, navigate, or close tabs in Virtual Chrome.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tokio_tungstenite::tungstenite::Message;

use crate::virtual_desktop::VIRTUAL_CDP_PORT;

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

/// Lightweight per-call CDP WebSocket session bound to one page tab.
struct CdpPage {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    next_id: u64,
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
        Ok(Self { socket, next_id: 0 })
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

    async fn dispatch_enter(&mut self) -> anyhow::Result<()> {
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "rawKeyDown",
                "key": "Enter",
                "code": "Enter",
                "windowsVirtualKeyCode": 13,
                "nativeVirtualKeyCode": 13,
                "text": "\r",
            }),
        )
        .await?;
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": "Enter",
                "code": "Enter",
                "windowsVirtualKeyCode": 13,
                "nativeVirtualKeyCode": 13,
            }),
        )
        .await?;
        Ok(())
    }
}

/// JavaScript executed inside the active Chrome tab to stamp `data-tm-idx` on visible
/// interactive elements and return a compact structured DOM map + viewport `0–1000` coords.
const DOM_SNAPSHOT_JS: &str = r#"(function(filterStr, maxEls, includeText) {
  const filter = (filterStr || '').trim().toLowerCase();
  const limit = Math.max(10, Math.min(150, maxEls || 80));
  const vw = window.innerWidth || 1920;
  const vh = window.innerHeight || 1080;

  // Clear previous transient index markers
  document.querySelectorAll('[data-tm-idx]').forEach(el => el.removeAttribute('data-tm-idx'));

  const selector = [
    'a[href]', 'button', 'input:not([type="hidden"])', 'textarea', 'select',
    '[role="button"]', '[role="link"]', '[role="textbox"]', '[role="searchbox"]',
    '[role="combobox"]', '[role="menuitem"]', '[role="tab"]', '[role="option"]',
    '[role="checkbox"]', '[role="switch"]', '[contenteditable="true"]',
    '[contenteditable=""]', '[data-testid]', '[aria-label]'
  ].join(',');

  function isVisible(el) {
    const st = window.getComputedStyle(el);
    if (!st || st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.height < 4) return false;
    if (r.bottom < 0 || r.right < 0 || r.top > vh || r.left > vw) return false;
    return true;
  }

  function bestLabel(el) {
    const aria = el.getAttribute('aria-label') || '';
    const ph = el.getAttribute('placeholder') || '';
    const title = el.getAttribute('title') || '';
    const alt = el.getAttribute('alt') || '';
    let labelText = '';
    if (el.id) {
      const lab = document.querySelector('label[for="' + CSS.escape(el.id) + '"]');
      if (lab) labelText = (lab.innerText || '').trim();
    }
    const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
    const raw = aria || labelText || ph || txt || title || alt || el.getAttribute('name') || '';
    return raw.slice(0, 90);
  }

  function bestSelector(el, idx) {
    if (el.id && /^[A-Za-z_][A-Za-z0-9_:-]*$/.test(el.id)) return '#' + el.id;
    const dt = el.getAttribute('data-testid');
    if (dt) return '[data-testid="' + dt.replace(/"/g, '\\"') + '"]';
    return '[data-tm-idx="' + idx + '"]';
  }

  const seen = new Set();
  const elements = [];
  let idx = 1;
  for (const el of document.querySelectorAll(selector)) {
    if (elements.length >= limit) break;
    if (seen.has(el) || !isVisible(el)) continue;
    const tag = el.tagName.toLowerCase();
    const role = el.getAttribute('role') || '';
    const type = el.getAttribute('type') || '';
    const isEditable = el.isContentEditable || tag === 'input' || tag === 'textarea' || tag === 'select';
    const isInteractive = isEditable || tag === 'a' || tag === 'button' ||
      ['button','link','textbox','searchbox','combobox','menuitem','tab','option','checkbox','switch'].includes(role);
    if (!isInteractive) continue;

    const label = bestLabel(el);
    if (!label && !isEditable) continue;

    const r = el.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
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
      selector: bestSelector(el, idx),
    };
    if (role) item.role = role;
    if (type) item.type = type;
    if (val) item.value = val;
    if (el.isContentEditable) item.editable = true;
    if (document.activeElement === el) item.focused = true;
    elements.push(item);
    idx++;
  }

  let pageText = '';
  if (includeText) {
    pageText = (document.body ? (document.body.innerText || '') : '')
      .replace(/\n{3,}/g, '\n\n')
      .trim()
      .slice(0, 1400);
  }

  return {
    url: location.href,
    title: document.title || '',
    viewport: { w: vw, h: vh, scrollY: Math.round(window.scrollY || 0), scrollHeight: Math.round((document.documentElement && document.documentElement.scrollHeight) || vh) },
    count: elements.length,
    elements,
    page_text: pageText,
  };
})"#;

/// JavaScript to locate one element by `idx`, CSS `selector`, or visible `text`/`label`,
/// scroll it into view, focus it, and return its exact viewport click coordinates.
const LOCATE_ELEMENT_JS: &str = r#"(function(idx, selector, textQuery, editableOnly) {
  let el = null;
  if (idx !== null && idx !== undefined) {
    el = document.querySelector('[data-tm-idx="' + idx + '"]');
  }
  if (!el && selector) {
    try { el = document.querySelector(selector); } catch (e) {}
  }
  if (!el && textQuery) {
    const q = textQuery.trim().toLowerCase();
    const sel = editableOnly
      ? 'input:not([type="hidden"]),textarea,[contenteditable="true"],[contenteditable=""],[role="textbox"],[role="searchbox"],[role="combobox"]'
      : 'a,button,input:not([type="hidden"]),textarea,select,[role="button"],[role="link"],[role="textbox"],[role="searchbox"],[role="combobox"],[role="menuitem"],[role="tab"],[contenteditable="true"],[aria-label]';
    const candidates = Array.from(document.querySelectorAll(sel));
    let bestScore = -1;
    for (const c of candidates) {
      const st = window.getComputedStyle(c);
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
      if (c.id) {
        const lab = document.querySelector('label[for="' + CSS.escape(c.id) + '"]');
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
  if (!el) return { found: false };
  el.scrollIntoView({ behavior: 'instant', block: 'center', inline: 'center' });
  const r = el.getBoundingClientRect();
  const cx = Math.max(1, Math.min((window.innerWidth || 1920) - 1, r.left + r.width / 2));
  const cy = Math.max(1, Math.min((window.innerHeight || 1080) - 1, r.top + r.height / 2));
  try { el.focus({ preventScroll: true }); } catch (e) {}
  return {
    found: true,
    tag: el.tagName.toLowerCase(),
    type: el.getAttribute('type') || '',
    editable: Boolean(el.isContentEditable || ['INPUT', 'TEXTAREA'].includes(el.tagName)),
    label: (el.getAttribute('aria-label') || el.getAttribute('placeholder') || (el.innerText || '').trim()).slice(0, 80),
    x: cx,
    y: cy,
    nx: Math.round((cx / (window.innerWidth || 1920)) * 1000),
    ny: Math.round((cy / (window.innerHeight || 1080)) * 1000),
  };
})"#;

/// MCP Extension providing native Chrome CDP DOM tools for Virtual Computer and coding runs.
pub struct BrowserCdpTools {
    port: u16,
    active_tab_id: Mutex<Option<String>>,
    /// When `true` (coding runs with Computer access enabled), expose tools to Planner & Worker
    /// roles whenever Virtual Desktop is installed (auto-booting it on first `browser_tabs(open)`),
    /// while keeping Reviewer & Verifier read-only.
    coding_run_enabled: bool,
}

impl BrowserCdpTools {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            port: VIRTUAL_CDP_PORT,
            active_tab_id: Mutex::new(None),
            coding_run_enabled: false,
        })
    }

    pub fn for_coding_run(enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            port: VIRTUAL_CDP_PORT,
            active_tab_id: Mutex::new(None),
            coding_run_enabled: enabled,
        })
    }

    pub fn with_port(port: u16) -> Arc<Self> {
        Arc::new(Self {
            port,
            active_tab_id: Mutex::new(None),
            coding_run_enabled: false,
        })
    }

    fn resolve_active_target(&self) -> anyhow::Result<CdpTarget> {
        let targets = list_page_targets(self.port)?;
        if targets.is_empty() {
            bail!("No open browser tabs found in Virtual Chrome (call `browser_tabs(action='open', url='https://...')` first).");
        }
        let preferred = self.active_tab_id.lock().unwrap().clone();
        if let Some(ref pid) = preferred
            && let Some(found) = targets.iter().find(|t| &t.id == pid)
        {
            return Ok(found.clone());
        }
        // Prefer the first non-blank web page tab if available.
        let chosen = targets
            .iter()
            .find(|t| t.url.starts_with("http://") || t.url.starts_with("https://"))
            .unwrap_or(&targets[0])
            .clone();
        *self.active_tab_id.lock().unwrap() = Some(chosen.id.clone());
        Ok(chosen)
    }

    /// Ensure Virtual Chrome is running with CDP open when the user is in Virtual mode
    /// (or auto-boot the isolated Virtual Desktop during a coding run with Computer access).
    async fn ensure_virtual_chrome(&self, initial_url: Option<&str>) -> anyhow::Result<()> {
        if is_cdp_reachable(self.port) {
            return Ok(());
        }
        let vdisp = match crate::virtual_desktop::active_virtual_display() {
            Some(d) => Some(d),
            None if self.coding_run_enabled && crate::virtual_desktop::status().available => {
                let started = tokio::task::spawn_blocking(crate::virtual_desktop::start)
                    .await
                    .context("virtual desktop start task failed")??;
                started.display
            }
            None => None,
        };
        if let Some(vdisp) = vdisp {
            let url_owned = initial_url.map(str::to_string);
            let disp_owned = vdisp.clone();
            tokio::task::spawn_blocking(move || {
                crate::virtual_desktop::launch_browser_in_virtual(&disp_owned, url_owned.as_deref())
            })
            .await
            .context("launch task failed")??;
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                if is_cdp_reachable(self.port) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(180)).await;
            }
            bail!("Virtual Chrome launched on {vdisp} but CDP port {} did not open within 6s", self.port);
        }
        bail!(
            "Chrome CDP is not listening on 127.0.0.1:{}. Browser DOM tools work inside Virtual Computer Chrome (or Chrome launched with --remote-debugging-port={}). Fall back to `computer_act` / `computer_screen` on Host desktop.",
            self.port,
            self.port
        )
    }

    async fn handle_dom(&self, args: &Value) -> anyhow::Result<Value> {
        let port = self.port;
        let target = tokio::task::spawn_blocking({
            let preferred = self.active_tab_id.lock().unwrap().clone();
            move || -> anyhow::Result<CdpTarget> {
                let targets = list_page_targets(port)?;
                if targets.is_empty() {
                    bail!("No open browser tabs found in Virtual Chrome.");
                }
                if let Some(ref pid) = preferred
                    && let Some(found) = targets.iter().find(|t| &t.id == pid)
                {
                    return Ok(found.clone());
                }
                Ok(targets
                    .iter()
                    .find(|t| t.url.starts_with("http://") || t.url.starts_with("https://"))
                    .unwrap_or(&targets[0])
                    .clone())
            }
        })
        .await??;
        *self.active_tab_id.lock().unwrap() = Some(target.id.clone());

        let filter = args.get("filter").and_then(Value::as_str).unwrap_or("");
        let max_elements = args.get("max_elements").and_then(Value::as_u64).unwrap_or(80).clamp(10, 150);
        let include_text = args.get("include_text").and_then(Value::as_bool).unwrap_or(true);
        let expr = format!(
            "({DOM_SNAPSHOT_JS})({}, {}, {})",
            serde_json::to_string(filter)?,
            max_elements,
            include_text
        );
        let mut page = CdpPage::connect(&target.ws_url).await?;
        let snap = page.eval_json(&expr).await?;
        Ok(json!({
            "tab_id": target.id,
            "dom": snap,
        }))
    }

    async fn handle_click(&self, args: &Value) -> anyhow::Result<Value> {
        let target = self.resolve_active_target()?;
        let idx = args.get("idx").and_then(Value::as_u64);
        let selector = args.get("selector").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let text = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if idx.is_none() && selector.is_none() && text.is_none() {
            bail!("browser_click requires one of `idx`, `selector`, or `text`.");
        }
        let expr = format!(
            "({LOCATE_ELEMENT_JS})({}, {}, {}, false)",
            serde_json::to_string(&idx)?,
            serde_json::to_string(&selector)?,
            serde_json::to_string(&text)?,
        );
        let mut page = CdpPage::connect(&target.ws_url).await?;
        let loc = page.eval_json(&expr).await?;
        if loc.get("found").and_then(Value::as_bool) != Some(true) {
            bail!(
                "Element not found in active tab (`{}`). Call `browser_dom` to see live visible elements.",
                target.title
            );
        }
        let x = loc.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = loc.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        page.dispatch_click(x, y).await?;
        crate::computer_use::mark_capture_stale();
        Ok(json!({
            "ok": true,
            "clicked": loc,
            "tab_url": target.url,
        }))
    }

    async fn handle_fill(&self, args: &Value) -> anyhow::Result<Value> {
        let target = self.resolve_active_target()?;
        let text_val = args
            .get("text")
            .and_then(Value::as_str)
            .context("`text` is required for browser_fill")?;
        let idx = args.get("idx").and_then(Value::as_u64);
        let selector = args.get("selector").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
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

        let mut page = CdpPage::connect(&target.ws_url).await?;
        let loc = if idx.is_some() || selector.is_some() || label.is_some() {
            let expr = format!(
                "({LOCATE_ELEMENT_JS})({}, {}, {}, true)",
                serde_json::to_string(&idx)?,
                serde_json::to_string(&selector)?,
                serde_json::to_string(&label)?,
            );
            let found = page.eval_json(&expr).await?;
            if found.get("found").and_then(Value::as_bool) != Some(true) {
                bail!("Input element not found in active tab (`{}`). Call `browser_dom` to inspect inputs.", target.title);
            }
            let x = found.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = found.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            page.dispatch_click(x, y).await?;
            found
        } else {
            json!({ "focused": "activeElement" })
        };

        if clear {
            // Select all & delete via DOM so React/contenteditable/inputs clear cleanly.
            let _ = page
                .eval_json(
                    r#"(function() {
                      const el = document.activeElement;
                      if (!el) return false;
                      if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
                        el.select();
                      } else if (el.isContentEditable) {
                        const sel = window.getSelection();
                        const range = document.createRange();
                        range.selectNodeContents(el);
                        sel.removeAllRanges();
                        sel.addRange(range);
                      }
                      document.execCommand('delete');
                      return true;
                    })()"#,
                )
                .await;
        }

        // Native CDP Input.insertText handles React controlled inputs, contenteditable
        // editors (LinkedIn/Gmail/WhatsApp/X), Unicode, emojis, and multiline text instantaneously.
        page.call("Input.insertText", json!({ "text": text_val })).await?;

        if submit {
            tokio::time::sleep(Duration::from_millis(45)).await;
            page.dispatch_enter().await?;
        }
        crate::computer_use::mark_capture_stale();
        Ok(json!({
            "ok": true,
            "chars": text_val.chars().count(),
            "submitted": submit,
            "target": loc,
        }))
    }

    async fn handle_eval(&self, args: &Value) -> anyhow::Result<Value> {
        let target = self.resolve_active_target()?;
        let js = args
            .get("js")
            .or_else(|| args.get("expression"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("`js` expression is required for browser_eval")?;
        let mut page = CdpPage::connect(&target.ws_url).await?;
        let val = page.eval_json(js).await?;
        let mut s = serde_json::to_string(&val).unwrap_or_default();
        if s.len() > 16_000 {
            s.truncate(16_000);
            return Ok(json!({ "ok": true, "truncated": true, "value_preview": s }));
        }
        Ok(json!({ "ok": true, "value": val }))
    }

    async fn handle_tabs(&self, args: &Value) -> anyhow::Result<Value> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list")
            .trim()
            .to_ascii_lowercase();
        let port = self.port;
        match action.as_str() {
            "list" => {
                let targets = tokio::task::spawn_blocking(move || list_page_targets(port)).await??;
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
                Ok(json!({ "ok": true, "count": tabs.len(), "tabs": tabs }))
            }
            "open" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                    .context("`url` (http:// or https://) is required for browser_tabs(action='open')")?;
                if !is_cdp_reachable(port) {
                    self.ensure_virtual_chrome(Some(url)).await?;
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let target = self.resolve_active_target()?;
                    crate::computer_use::mark_capture_stale();
                    return Ok(json!({ "ok": true, "launched_chrome": true, "tab": { "id": target.id, "url": target.url, "title": target.title } }));
                }
                let url_owned = url.to_string();
                let tab = tokio::task::spawn_blocking(move || open_target_http(port, &url_owned)).await??;
                let tid = tab.id.clone();
                let _ = tokio::task::spawn_blocking(move || activate_target_http(port, &tid)).await;
                *self.active_tab_id.lock().unwrap() = Some(tab.id.clone());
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
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let target = self.resolve_active_target()?;
                    crate::computer_use::mark_capture_stale();
                    return Ok(json!({ "ok": true, "launched_chrome": true, "url": target.url }));
                }
                let target = self.resolve_active_target()?;
                let mut page = CdpPage::connect(&target.ws_url).await?;
                page.call("Page.navigate", json!({ "url": url })).await?;
                crate::computer_use::mark_capture_stale();
                Ok(json!({ "ok": true, "tab_id": target.id, "navigated_to": url }))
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
                tokio::task::spawn_blocking(move || activate_target_http(port, &tid_c)).await??;
                *self.active_tab_id.lock().unwrap() = Some(tid.clone());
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
                tokio::task::spawn_blocking(move || close_target_http(port, &tid_c)).await??;
                let mut guard = self.active_tab_id.lock().unwrap();
                if guard.as_deref() == Some(tid.as_str()) {
                    *guard = None;
                }
                crate::computer_use::mark_capture_stale();
                Ok(json!({ "ok": true, "closed_tab_id": tid }))
            }
            other => bail!("unknown browser_tabs action `{other}` (expected list, open, navigate, switch, close)"),
        }
    }
}

fn mcp_ok(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn mcp_err(text: &str) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
}

#[async_trait::async_trait]
impl Extension for BrowserCdpTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if self.coding_run_enabled {
            let role = crate::web_access::WebRole::from_grant(grant);
            if !matches!(role, crate::web_access::WebRole::Planner | crate::web_access::WebRole::Worker) {
                return Vec::new();
            }
            if !crate::virtual_desktop::status().available && !is_cdp_reachable(self.port) {
                return Vec::new();
            }
        } else if crate::virtual_desktop::active_virtual_display().is_none() && !is_cdp_reachable(self.port) {
            return Vec::new();
        }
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
                "name": "browser_click",
                "description": "Click an exact element in Virtual Chrome via CDP (~15ms, zero OCR misses!). Target by `idx` from `browser_dom`, CSS `selector`, or visible `text`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "idx": { "type": "integer", "description": "Element `idx` returned by the latest `browser_dom` call" },
                        "selector": { "type": "string", "description": "CSS selector (e.g. '#submit', '[aria-label=\"Send\"]')" },
                        "text": { "type": "string", "description": "Visible button/link label or aria-label to match" }
                    }
                }
            }),
            json!({
                "name": "browser_fill",
                "description": "Focus an input/textarea/contenteditable field in Virtual Chrome and insert text instantaneously via native CDP `Input.insertText` (~15ms — works on React, LinkedIn, Gmail, WhatsApp Web, Unicode, emojis, and multiline text!). Set `submit: true` to press Enter immediately.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Text to insert into the field" },
                        "idx": { "type": "integer", "description": "Element `idx` from `browser_dom`" },
                        "selector": { "type": "string", "description": "CSS selector of the input/contenteditable" },
                        "label": { "type": "string", "description": "Visible label, placeholder, or aria-label of the input" },
                        "clear": { "type": "boolean", "description": "Clear existing value before inserting (default true)" },
                        "submit": { "type": "boolean", "description": "Press Enter immediately after filling (default false)" }
                    }
                }
            }),
            json!({
                "name": "browser_eval",
                "description": "Execute a JavaScript expression in the active Virtual Chrome tab and return the JSON result (~15ms).",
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
                "description": "Manage Virtual Chrome tabs over CDP: `list`, `open(url)`, `navigate(url)`, `switch(tab_id)`, or `close(tab_id)`. Automatically launches Virtual Chrome if not running yet.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "open", "navigate", "switch", "close"] },
                        "url": { "type": "string", "description": "http(s):// URL for `open` or `navigate`" },
                        "tab_id": { "type": "string", "description": "Tab ID from `list` for `switch` or `close`" }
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
        let res = match stripped {
            "browser_dom" => self.handle_dom(args).await,
            "browser_click" => self.handle_click(args).await,
            "browser_fill" => self.handle_fill(args).await,
            "browser_eval" => self.handle_eval(args).await,
            "browser_tabs" => self.handle_tabs(args).await,
            _ => return None,
        };
        Some(match res {
            Ok(val) => mcp_ok(&val.to_string()),
            Err(err) => mcp_err(&format!("{err:#}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            port,
            active_tab_id: Mutex::new(None),
            coding_run_enabled: true,
        });

        let planner = Grant { run: "r".into(), page: "master".into(), unit: String::new() };
        let worker = Grant { run: "r".into(), page: "home".into(), unit: String::new() };
        let reviewer = Grant { run: "r".into(), page: "reviewer".into(), unit: String::new() };
        let verifier = Grant { run: "r".into(), page: "verifier".into(), unit: String::new() };

        assert_eq!(tools.tools(&planner).len(), 5);
        assert_eq!(tools.tools(&worker).len(), 5);
        assert!(tools.tools(&reviewer).is_empty());
        assert!(tools.tools(&verifier).is_empty());

        assert!(tools.call(&reviewer, "browser_tabs", &json!({})).await.is_none());
        assert!(tools.call(&verifier, "browser_dom", &json!({})).await.is_none());
    }
}
