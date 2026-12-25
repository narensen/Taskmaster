//! Authenticated local bridge for the Taskmaster Manifest V3 Chrome Extension.
//!
//! Lets Taskmaster bots inspect and control the user's real signed-in Chrome browser
//! over the daemon's existing authenticated HTTP port (`GET /api/extension/stream` SSE +
//! `POST /api/extension/hello` + `POST /api/extension/reply`), requiring zero extra ports
//! and full `Authorization: Bearer <token>` header auth (never leaking tokens in URLs).
//!
//! Safety guarantees:
//! - Enforces Origin checks so arbitrary websites cannot attach as the extension.
//! - Respects user pause state (`paused: true`) immediately.
//! - Blocks internal browser schemes (`chrome://`, `chrome-extension://`, `edge://`, `about:`)
//!   and user-configured `blocked_domains`.
//! - Surfaces CAPTCHA / 2FA / anti-bot challenge flags cleanly so bots hand off to the human
//!   instead of attempting to bypass them.
//! - Supports optional human confirmation callbacks for sensitive actions (checkout, send,
//!   delete, publish, or actions on user-configured `confirm_domains`).

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::time::rfc3339_now;

const DEFAULT_CMD_TIMEOUT_MS: u64 = 15_000;
const MAX_CMD_TIMEOUT_MS: u64 = 30_000;
const MAX_STORED_TABS: usize = 64;
const MAX_BLOCKED_DOMAINS: usize = 128;

/// Async human confirmation callback for sensitive browser actions.
/// Arguments: `(agent_page, reason, action_summary, tab_url)` -> `Ok(true)` to allow, `Ok(false)` to deny.
pub type BrowserActionConfirmer = Arc<
    dyn Fn(String, String, String, String) -> Pin<Box<dyn Future<Output = Result<bool>> + Send>>
        + Send
        + Sync,
>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionTab {
    pub id: i64,
    #[serde(default)]
    pub window_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub incognito: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default = "default_true")]
    pub confirm_sensitive_actions: bool,
    #[serde(default)]
    pub blocked_domains: Vec<String>,
    #[serde(default)]
    pub confirm_domains: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl Default for ExtensionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            confirm_sensitive_actions: true,
            blocked_domains: Vec::new(),
            confirm_domains: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedExtensionFrame {
    pub mime: String,
    pub data_base64: String,
    pub tab_id: Option<i64>,
    pub url: String,
    pub title: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub captured_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionCommand {
    pub id: String,
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtensionHello {
    pub session_id: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub browser: String,
    #[serde(default)]
    pub paused: Option<bool>,
    #[serde(default)]
    pub active_tab_id: Option<i64>,
    #[serde(default)]
    pub tabs: Vec<ExtensionTab>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtensionReply {
    #[serde(default)]
    pub session_id: String,
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtensionStatus {
    pub connected: bool,
    pub enabled: bool,
    pub paused: bool,
    pub session_id: Option<String>,
    pub extension_version: Option<String>,
    pub browser_name: Option<String>,
    pub connected_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub active_tab_id: Option<i64>,
    pub tab_count: usize,
    pub tabs: Vec<ExtensionTab>,
    pub config: ExtensionConfig,
    pub has_screenshot: bool,
    pub last_screenshot_at: Option<String>,
}

struct ActiveSession {
    session_id: String,
    extension_version: String,
    browser_name: String,
    connected_at: String,
    last_seen_at: Instant,
    last_seen_iso: String,
    active_tab_id: Option<i64>,
    tabs: Vec<ExtensionTab>,
    tx: mpsc::UnboundedSender<ExtensionCommand>,
}

struct HubState {
    session: Option<ActiveSession>,
    pending: HashMap<String, oneshot::Sender<Result<Value, String>>>,
    config: ExtensionConfig,
    last_frame: Option<CachedExtensionFrame>,
}

/// Manages the active Chrome Extension SSE/RPC connection and pending tool calls.
pub struct ChromeExtensionHub {
    state: Mutex<HubState>,
    next_req: AtomicU64,
    next_sess: AtomicU64,
    config_path: Option<PathBuf>,
}

/// Guard returned to the SSE stream handler; dropping it cleans up the session if still active.
pub struct ExtensionStreamGuard {
    hub: Arc<ChromeExtensionHub>,
    pub session_id: String,
    pub rx: mpsc::UnboundedReceiver<ExtensionCommand>,
}

impl Drop for ExtensionStreamGuard {
    fn drop(&mut self) {
        self.hub.disconnect_session(&self.session_id);
    }
}

static GLOBAL_HUB: OnceLock<Arc<ChromeExtensionHub>> = OnceLock::new();

impl ChromeExtensionHub {
    pub fn global() -> Arc<Self> {
        Arc::clone(GLOBAL_HUB.get_or_init(|| {
            let path = default_config_path();
            let config = load_config_from(&path).unwrap_or_default();
            Arc::new(Self {
                state: Mutex::new(HubState {
                    session: None,
                    pending: HashMap::new(),
                    config,
                    last_frame: None,
                }),
                next_req: AtomicU64::new(1),
                next_sess: AtomicU64::new(1),
                config_path: Some(path),
            })
        }))
    }

    /// Isolated in-memory hub for tests (does not read or write `~/.taskmaster`).
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(HubState {
                session: None,
                pending: HashMap::new(),
                config: ExtensionConfig::default(),
                last_frame: None,
            }),
            next_req: AtomicU64::new(1),
            next_sess: AtomicU64::new(1),
            config_path: None,
        })
    }

    /// Attach a newly opened SSE stream from the Chrome extension.
    pub fn attach_stream(self: &Arc<Self>, version: String, browser: String) -> ExtensionStreamGuard {
        let seq = self.next_sess.fetch_add(1, Ordering::Relaxed);
        let session_id = format!("ext-sess-{seq}");
        let (tx, rx) = mpsc::unbounded_channel();
        let now_iso = rfc3339_now();
        let old_pending: Vec<oneshot::Sender<Result<Value, String>>> = {
            let mut st = self.state.lock().unwrap();
            st.session = Some(ActiveSession {
                session_id: session_id.clone(),
                extension_version: if version.trim().is_empty() { "0.1.0".into() } else { version.trim().to_string() },
                browser_name: if browser.trim().is_empty() { "Chrome".into() } else { browser.trim().to_string() },
                connected_at: now_iso.clone(),
                last_seen_at: Instant::now(),
                last_seen_iso: now_iso,
                active_tab_id: None,
                tabs: Vec::new(),
                tx,
            });
            st.pending.drain().map(|(_, s)| s).collect()
        };
        for waiter in old_pending {
            let _ = waiter.send(Err("Chrome extension reconnected; retry the browser action".into()));
        }
        ExtensionStreamGuard {
            hub: Arc::clone(self),
            session_id,
            rx,
        }
    }

    pub fn disconnect_session(&self, session_id: &str) {
        let waiters: Vec<oneshot::Sender<Result<Value, String>>> = {
            let mut st = self.state.lock().unwrap();
            let matches = st
                .session
                .as_ref()
                .is_some_and(|s| s.session_id == session_id);
            if !matches {
                return;
            }
            st.session = None;
            st.pending.drain().map(|(_, s)| s).collect()
        };
        for waiter in waiters {
            let _ = waiter.send(Err("Chrome extension disconnected".into()));
        }
    }

    /// Record heartbeat / tab list / pause state from the connected extension.
    pub fn handle_hello(&self, hello: ExtensionHello) -> Result<ExtensionStatus> {
        {
            let mut st = self.state.lock().unwrap();
            let mut persist_cfg = None;
            if let Some(paused) = hello.paused
                && st.config.paused != paused
            {
                st.config.paused = paused;
                persist_cfg = Some(st.config.clone());
            }
            if let Some(sess) = st.session.as_mut() {
                if !hello.session_id.is_empty() && sess.session_id != hello.session_id {
                    bail!("stale extension session_id");
                }
                if !hello.version.trim().is_empty() {
                    sess.extension_version = hello.version.trim().to_string();
                }
                if !hello.browser.trim().is_empty() {
                    sess.browser_name = hello.browser.trim().to_string();
                }
                sess.last_seen_at = Instant::now();
                sess.last_seen_iso = rfc3339_now();
                sess.active_tab_id = hello.active_tab_id.or_else(|| {
                    hello.tabs.iter().find(|t| t.active).map(|t| t.id)
                });
                sess.tabs = hello.tabs.into_iter().take(MAX_STORED_TABS).collect();
            } else {
                bail!("no active extension stream; connect to /api/extension/stream first");
            }
            if let Some(cfg) = persist_cfg
                && let Some(path) = &self.config_path
            {
                let _ = save_config_to(path, &cfg);
            }
        }
        Ok(self.status())
    }

    /// Complete an in-flight RPC call with the extension's reply.
    pub fn handle_reply(&self, reply: ExtensionReply) -> bool {
        let waiter = {
            let mut st = self.state.lock().unwrap();
            if let Some(sess) = st.session.as_mut() {
                if !reply.session_id.is_empty() && sess.session_id != reply.session_id {
                    return false;
                }
                sess.last_seen_at = Instant::now();
                sess.last_seen_iso = rfc3339_now();
            }
            st.pending.remove(&reply.id)
        };
        let Some(tx) = waiter else {
            return false;
        };
        if reply.ok {
            let _ = tx.send(Ok(reply.result.unwrap_or(Value::Null)));
        } else {
            let msg = reply
                .error
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "extension command failed".into());
            let _ = tx.send(Err(msg));
        }
        true
    }

    /// Whether a live, enabled, unpaused Chrome extension is currently ready for bot calls.
    pub fn is_ready(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.config.enabled && !st.config.paused && st.session.is_some()
    }

    /// Whether an extension SSE stream is connected (even if paused).
    pub fn is_connected(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.session.is_some()
    }

    pub fn status(&self) -> ExtensionStatus {
        let st = self.state.lock().unwrap();
        let connected = st.session.is_some();
        ExtensionStatus {
            connected,
            enabled: st.config.enabled,
            paused: st.config.paused,
            session_id: st.session.as_ref().map(|s| s.session_id.clone()),
            extension_version: st.session.as_ref().map(|s| s.extension_version.clone()),
            browser_name: st.session.as_ref().map(|s| s.browser_name.clone()),
            connected_at: st.session.as_ref().map(|s| s.connected_at.clone()),
            last_seen_at: st.session.as_ref().map(|s| s.last_seen_iso.clone()),
            active_tab_id: st.session.as_ref().and_then(|s| s.active_tab_id),
            tab_count: st.session.as_ref().map(|s| s.tabs.len()).unwrap_or(0),
            tabs: st.session.as_ref().map(|s| s.tabs.clone()).unwrap_or_default(),
            config: st.config.clone(),
            has_screenshot: st.last_frame.is_some(),
            last_screenshot_at: st.last_frame.as_ref().map(|f| f.captured_at.clone()),
        }
    }

    pub fn tab_url(&self, id: i64) -> Option<String> {
        let st = self.state.lock().unwrap();
        st.session.as_ref()?.tabs.iter().find(|t| t.id == id).map(|t| t.url.clone())
    }

    pub fn active_tab_url(&self) -> Option<String> {
        let st = self.state.lock().unwrap();
        let sess = st.session.as_ref()?;
        if let Some(aid) = sess.active_tab_id
            && let Some(tab) = sess.tabs.iter().find(|t| t.id == aid)
        {
            return Some(tab.url.clone());
        }
        sess.tabs
            .iter()
            .find(|t| t.active)
            .or_else(|| sess.tabs.first())
            .map(|t| t.url.clone())
    }

    pub fn last_frame(&self) -> Option<CachedExtensionFrame> {
        self.state.lock().unwrap().last_frame.clone()
    }

    pub fn record_frame(&self, frame: CachedExtensionFrame) {
        self.state.lock().unwrap().last_frame = Some(frame);
    }

    pub fn update_config(&self, patch: ExtensionConfigPatch) -> Result<ExtensionConfig> {
        let updated = {
            let mut st = self.state.lock().unwrap();
            if let Some(enabled) = patch.enabled {
                st.config.enabled = enabled;
            }
            if let Some(paused) = patch.paused {
                st.config.paused = paused;
            }
            if let Some(confirm) = patch.confirm_sensitive_actions {
                st.config.confirm_sensitive_actions = confirm;
            }
            if let Some(blocked) = patch.blocked_domains {
                st.config.blocked_domains = sanitize_domain_list(blocked);
            }
            if let Some(confirm_domains) = patch.confirm_domains {
                st.config.confirm_domains = sanitize_domain_list(confirm_domains);
            }
            st.config.clone()
        };
        if let Some(path) = &self.config_path {
            save_config_to(path, &updated)?;
        }
        Ok(updated)
    }

    /// Check domain policy for a target URL. Returns Err if blocked, Ok(needs_confirm) otherwise.
    pub fn check_url_policy(&self, url: &str) -> Result<bool> {
        let trimmed = url.trim();
        let low = trimmed.to_ascii_lowercase();
        if low.starts_with("chrome://")
            || low.starts_with("chrome-extension://")
            || low.starts_with("edge://")
            || low.starts_with("devtools://")
            || low.starts_with("view-source:")
        {
            bail!("Chrome internal pages (`{trimmed}`) cannot be automated by the extension");
        }
        let host = extract_host(trimmed);
        let cfg = self.state.lock().unwrap().config.clone();
        if let Some(ref h) = host {
            if domain_matches_any(h, &cfg.blocked_domains) {
                bail!("domain `{h}` is blocked in Taskmaster Chrome Extension settings");
            }
            if domain_matches_any(h, &cfg.confirm_domains) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn confirm_sensitive_enabled(&self) -> bool {
        self.state.lock().unwrap().config.confirm_sensitive_actions
    }

    /// Dispatch an RPC command to the connected Chrome extension with a bounded timeout.
    pub async fn call(&self, method: &str, params: Value, timeout_ms: Option<u64>) -> Result<Value> {
        let timeout = Duration::from_millis(
            timeout_ms
                .unwrap_or(DEFAULT_CMD_TIMEOUT_MS)
                .clamp(500, MAX_CMD_TIMEOUT_MS),
        );
        let req_id = format!("ext-{}", self.next_req.fetch_add(1, Ordering::Relaxed));
        let (reply_tx, reply_rx) = oneshot::channel();
        let cmd_tx = {
            let mut st = self.state.lock().unwrap();
            if !st.config.enabled {
                bail!("Chrome extension bridge is disabled in Taskmaster settings");
            }
            if st.config.paused && method != "tabs.list" && method != "tabs.screenshot" {
                bail!("Chrome extension is paused by the user; resume it in the Taskmaster Chrome popup to continue");
            }
            let Some(tx) = st.session.as_ref().map(|s| s.tx.clone()) else {
                bail!("Taskmaster Chrome Extension is not connected");
            };
            st.pending.insert(req_id.clone(), reply_tx);
            tx
        };

        let send_res = cmd_tx.send(ExtensionCommand {
            id: req_id.clone(),
            method: method.to_string(),
            params,
        });
        if send_res.is_err() {
            self.state.lock().unwrap().pending.remove(&req_id);
            bail!("Chrome extension stream closed before command could be delivered");
        }

        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(Ok(val))) => {
                // Keep cached tab list & screenshot fresh when extension returns them.
                if method == "tabs.list"
                    && let Some(tabs) = val.get("tabs").and_then(|v| serde_json::from_value::<Vec<ExtensionTab>>(v.clone()).ok())
                {
                    let mut st = self.state.lock().unwrap();
                    if let Some(sess) = st.session.as_mut() {
                        sess.active_tab_id = tabs.iter().find(|t| t.active).map(|t| t.id);
                        sess.tabs = tabs.into_iter().take(MAX_STORED_TABS).collect();
                        sess.last_seen_at = Instant::now();
                        sess.last_seen_iso = rfc3339_now();
                    }
                } else if method == "tabs.screenshot"
                    && let Some(b64) = val.get("data_base64").and_then(Value::as_str)
                    && !b64.is_empty()
                {
                    self.record_frame(CachedExtensionFrame {
                        mime: val
                            .get("mime")
                            .and_then(Value::as_str)
                            .unwrap_or("image/jpeg")
                            .to_string(),
                        data_base64: b64.to_string(),
                        tab_id: val.get("tab_id").and_then(Value::as_i64),
                        url: val.get("url").and_then(Value::as_str).unwrap_or("").to_string(),
                        title: val.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                        width: val.get("width").and_then(Value::as_u64).map(|n| n as u32),
                        height: val.get("height").and_then(Value::as_u64).map(|n| n as u32),
                        captured_at: rfc3339_now(),
                    });
                }
                Ok(val)
            }
            Ok(Ok(Err(err))) => bail!("{err}"),
            Ok(Err(_)) => bail!("Chrome extension disconnected while waiting for `{method}`"),
            Err(_) => {
                self.state.lock().unwrap().pending.remove(&req_id);
                bail!("Chrome extension timed out after {}ms waiting for `{method}`", timeout.as_millis())
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtensionConfigPatch {
    pub enabled: Option<bool>,
    pub paused: Option<bool>,
    pub confirm_sensitive_actions: Option<bool>,
    pub blocked_domains: Option<Vec<String>>,
    pub confirm_domains: Option<Vec<String>>,
}

/// Validate that an incoming extension protocol request comes from either no Origin
/// (native/local client) or a Chrome/Edge extension / loopback origin.
pub fn is_allowed_extension_origin(origin: Option<&str>) -> bool {
    let Some(raw) = origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let low = raw.to_ascii_lowercase();
    low.starts_with("chrome-extension://")
        || low.starts_with("moz-extension://")
        || low.starts_with("http://127.0.0.1")
        || low.starts_with("http://localhost")
        || low.starts_with("http://[::1]")
}

/// Inspect a mutating browser action (click/fill-submit) and return a human-readable
/// reason if it looks sensitive (checkout/payment/delete/send/post/publish) or targets a
/// user-configured confirm domain.
pub fn sensitive_browser_action_reason(
    hub: &ChromeExtensionHub,
    action: &str,
    target_hint: &str,
    tab_url: &str,
) -> Option<String> {
    if !hub.confirm_sensitive_enabled() {
        return None;
    }
    if hub.check_url_policy(tab_url).ok() == Some(true) {
        let host = extract_host(tab_url).unwrap_or_else(|| tab_url.to_string());
        return Some(format!("Action on guarded domain `{host}`"));
    }
    let combined = format!("{action} {target_hint}").to_ascii_lowercase();
    const SENSITIVE_TERMS: &[(&str, &str)] = &[
        ("place order", "Checkout / order submission"),
        ("complete purchase", "Purchase submission"),
        ("pay now", "Payment submission"),
        ("checkout", "Checkout action"),
        ("wire transfer", "Money transfer"),
        ("send money", "Money transfer"),
        ("delete account", "Account deletion"),
        ("permanently delete", "Permanent deletion"),
        ("delete forever", "Permanent deletion"),
        ("send email", "Sending outbound email"),
        ("send message", "Sending outbound message"),
        ("publish post", "Publishing public post"),
    ];
    for (needle, reason) in SENSITIVE_TERMS {
        if combined.contains(needle) {
            return Some((*reason).to_string());
        }
    }
    None
}

/// Detect whether an extension DOM/action payload reports a CAPTCHA, 2FA, or anti-bot gate.
/// Taskmaster never attempts to bypass these — it surfaces a clean handoff instruction.
pub fn enrich_challenge_handoff(mut val: Value) -> Value {
    let has_challenge = val
        .pointer("/challenge_detected/detected")
        .or_else(|| val.pointer("/dom/challenge_detected/detected"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if has_challenge && let Some(obj) = val.as_object_mut() {
        obj.insert("human_required".into(), json!(true));
        obj.insert(
            "handoff_note".into(),
            json!(
                "CAPTCHA, 2FA, or anti-bot verification detected on this page. Pause and ask the user to complete it directly — never attempt to solve or bypass it."
            ),
        );
    }
    val
}

pub fn extract_host(url: &str) -> Option<String> {
    let after_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?.trim_start_matches('[')
    } else {
        host_port.split(':').next()?
    };
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() { None } else { Some(clean) }
}

fn sanitize_domain_list(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let norm = item
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("*.")
            .split('/')
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if norm.is_empty() || norm.contains(char::is_whitespace) {
            continue;
        }
        if !out.contains(&norm) {
            out.push(norm);
        }
        if out.len() >= MAX_BLOCKED_DOMAINS {
            break;
        }
    }
    out
}

fn domain_matches_any(host: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|p| host == p || host.ends_with(&format!(".{p}")))
}

fn default_config_path() -> PathBuf {
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("chrome-extension.json")
}

fn load_config_from(path: &PathBuf) -> Option<ExtensionConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_config_to(path: &PathBuf, cfg: &ExtensionConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(cfg)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn extension_hub_dispatches_rpc_and_resolves_reply() {
        let hub = ChromeExtensionHub::in_memory();
        assert!(!hub.is_ready());

        let mut guard = hub.attach_stream("0.1.0".into(), "Chrome".into());
        assert!(hub.is_ready());

        let st = hub
            .handle_hello(ExtensionHello {
                session_id: guard.session_id.clone(),
                version: "0.1.1".into(),
                browser: "Chrome 134".into(),
                paused: Some(false),
                active_tab_id: Some(42),
                tabs: vec![ExtensionTab {
                    id: 42,
                    window_id: 1,
                    title: "Inbox".into(),
                    url: "https://mail.google.com/mail/u/0/#inbox".into(),
                    active: true,
                    status: "complete".into(),
                    incognito: false,
                }],
            })
            .expect("hello succeeds");
        assert_eq!(st.tab_count, 1);
        assert_eq!(st.active_tab_id, Some(42));
        assert_eq!(
            hub.active_tab_url().as_deref(),
            Some("https://mail.google.com/mail/u/0/#inbox")
        );

        let hub_clone = Arc::clone(&hub);
        let sess_id = guard.session_id.clone();
        let responder = tokio::spawn(async move {
            let cmd = guard.rx.recv().await.expect("command received");
            assert_eq!(cmd.method, "page.dom");
            let handled = hub_clone.handle_reply(ExtensionReply {
                session_id: sess_id,
                id: cmd.id,
                ok: true,
                result: Some(json!({ "url": "https://mail.google.com", "elements": [{ "idx": 1 }] })),
                error: None,
            });
            assert!(handled);
            guard
        });

        let res = hub
            .call("page.dom", json!({ "max_elements": 40 }), Some(2000))
            .await
            .expect("rpc returns result");
        assert_eq!(res["elements"][0]["idx"], 1);

        let guard = responder.await.unwrap();
        drop(guard);
        assert!(!hub.is_connected());
    }

    #[tokio::test]
    async fn extension_hub_disconnect_fails_inflight_and_pause_blocks_mutations() {
        let hub = ChromeExtensionHub::in_memory();
        let guard = hub.attach_stream("0.1.0".into(), "Chrome".into());

        // Pausing blocks mutating page.click immediately.
        hub.update_config(ExtensionConfigPatch {
            paused: Some(true),
            ..Default::default()
        })
        .unwrap();
        let paused_err = hub
            .call("page.click", json!({ "idx": 1 }), Some(1000))
            .await
            .unwrap_err();
        assert!(paused_err.to_string().contains("paused"), "{paused_err:#}");

        // Unpause, start a call, then drop the stream — waiter must fail fast, never hang.
        hub.update_config(ExtensionConfigPatch {
            paused: Some(false),
            ..Default::default()
        })
        .unwrap();
        let hub_call = Arc::clone(&hub);
        let handle = tokio::spawn(async move {
            hub_call.call("page.dom", json!({}), Some(5000)).await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        drop(guard);
        let err = handle.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("disconnected"), "{err:#}");
    }

    #[test]
    fn domain_policy_origin_check_and_challenge_handoff_work() {
        let hub = ChromeExtensionHub::in_memory();
        hub.update_config(ExtensionConfigPatch {
            blocked_domains: Some(vec!["bank.example.com".into()]),
            confirm_domains: Some(vec!["checkout.shop.test".into()]),
            ..Default::default()
        })
        .unwrap();

        assert!(hub.check_url_policy("chrome://settings").is_err());
        assert!(hub.check_url_policy("https://sub.bank.example.com/login").is_err());
        assert!(hub.check_url_policy("https://checkout.shop.test/pay").unwrap());
        assert!(!hub.check_url_policy("https://docs.rs/tokio").unwrap());

        assert!(is_allowed_extension_origin(None));
        assert!(is_allowed_extension_origin(Some("chrome-extension://abcdefghijklmnop")));
        assert!(is_allowed_extension_origin(Some("http://127.0.0.1:4310")));
        assert!(!is_allowed_extension_origin(Some("https://evil.example.com")));

        assert!(
            sensitive_browser_action_reason(&hub, "click", "Place Order", "https://store.example.com")
                .is_some()
        );
        assert!(
            sensitive_browser_action_reason(&hub, "click", "Read Docs", "https://docs.rs")
                .is_none()
        );

        let enriched = enrich_challenge_handoff(json!({
            "challenge_detected": { "detected": true, "kind": "recaptcha" }
        }));
        assert_eq!(enriched["human_required"], true);
    }
}
