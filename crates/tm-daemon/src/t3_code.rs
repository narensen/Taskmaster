//! First-class T3 Code MCP connector & coding-handoff integration for Taskmaster.
//!
//! Lets Taskmaster bots (from desktop Web, Voice, or the Mobile app) discover a local
//! or remote T3 Code instance, craft structured engineering prompts, launch coding
//! threads via T3 Code's Streamable HTTP MCP endpoint (`http://127.0.0.1:3773/mcp`),
//! read thread progress, and list linked remote environments (e.g. Oracle / VMware).

pub(crate) mod bot_tools;
pub mod oauth;

pub use bot_tools::T3CodeTools;

use std::error::Error as _;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

const DEFAULT_T3_MCP_ENDPOINT: &str = "http://127.0.0.1:3773/mcp";
pub const T3_CONNECTOR_VERSION: &str = env!("CARGO_PKG_VERSION");
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const READ_RETRY_PAUSE: Duration = Duration::from_millis(250);
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(45);
const LAUNCH_RECOVERY_ATTEMPTS: usize = 5;
const LAUNCH_RECOVERY_DELAY: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum T3ErrorKind {
    NotRunning,
    NotAuthorized,
    TimedOut,
    Other,
}

pub fn classify_error(err: &anyhow::Error) -> T3ErrorKind {
    let msg = format!("{err:#}").to_ascii_lowercase();
    if msg.contains("not authorized")
        || msg.contains("denied access")
        || msg.contains("rejected the mcp credential")
        || msg.contains("(401)")
        || msg.contains("(403)")
    {
        return T3ErrorKind::NotAuthorized;
    }
    if msg.contains("timed out") || msg.contains("timeout") {
        return T3ErrorKind::TimedOut;
    }
    if msg.contains("not running")
        || msg.contains("unreachable")
        || msg.contains("connection refused")
        || msg.contains("unavailable")
    {
        return T3ErrorKind::NotRunning;
    }
    T3ErrorKind::Other
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct T3CodeConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_login: Option<oauth::PhoneLogin>,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t3_app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cached_tools: Vec<String>,
    /// Tools whose discovered `inputSchema.properties` includes `clientRequestId`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idempotent_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<u64>,
}

impl T3CodeConfig {
    pub fn supports_client_request_id(&self, tool_name: &str) -> bool {
        self.idempotent_tools.iter().any(|t| t == tool_name)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct T3CodeStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_error: Option<String>,
    pub phone_login: Option<oauth::PhoneLogin>,
    pub installed: bool,
    pub mcp_reachable: bool,
    pub configured: bool,
    pub endpoint: String,
    pub connector_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t3_app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_server_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    pub version_synced: bool,
    pub discovered_tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    pub projects: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct T3PromptRequest {
    #[serde(alias = "message")]
    pub goal: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default, alias = "when")]
    pub send_mode: Option<String>,
    #[serde(default, alias = "project")]
    pub project_path: Option<String>,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub workspace_strategy: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// A separate git worktree for the new thread.
    #[serde(default)]
    pub own_copy: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct T3PromptResult {
    pub ok: bool,
    pub mode: String,
    pub crafted_prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub fn config_path() -> PathBuf {
    crate::settings::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".taskmaster")
        .join("t3-code.json")
}

pub fn load_config() -> T3CodeConfig {
    let mut cfg = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str::<T3CodeConfig>(&s).ok())
        .unwrap_or_default();
    if cfg.endpoint.trim().is_empty() {
        cfg.endpoint = std::env::var("T3_ACP_MCP_ENDPOINT")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_T3_MCP_ENDPOINT.to_string());
    }
    if cfg.endpoint == std::env::var("T3_ACP_MCP_ENDPOINT").unwrap_or_else(|_| DEFAULT_T3_MCP_ENDPOINT.into())
        && cfg.authorization.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Ok(env_auth) = std::env::var("T3_ACP_MCP_AUTHORIZATION")
        && !env_auth.trim().is_empty()
    {
        cfg.authorization = Some(env_auth.trim().to_string());
    }
    cfg
}

static CONFIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save_config(endpoint: Option<&str>, authorization: Option<&str>) -> Result<T3CodeStatus> {
    let _guard = CONFIG_LOCK.lock().unwrap();
    let mut cfg = load_config();
    if let Some(ep) = endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        parse_host_port(ep).context("Use a local MCP URL or HTTPS, without credentials, query or fragment.")?;
        if ep != cfg.endpoint {
            if authorization.is_none_or(|a| a.trim().is_empty()) {
                bail!("Provide a new token when changing the MCP endpoint.");
            }
            cfg.cached_tools.clear();
            cfg.last_synced_at = None;
        }
        cfg.endpoint = ep.to_string();
    }
    if let Some(auth) = authorization.map(str::trim) {
        cfg.cached_tools.clear();
        cfg.last_synced_at = None;
        if auth.chars().any(char::is_control) { bail!("Invalid MCP authorization."); }
        if auth.is_empty() {
            cfg.authorization = None;
        } else if auth.to_ascii_lowercase().starts_with("bearer ") {
            cfg.authorization = Some(auth.to_string());
        } else {
            cfg.authorization = Some(format!("Bearer {auth}"));
        }
    }
    drop_cached_client(None);
    persist_config(&discover_tools(cfg)?)?;
    Ok(status(None))
}

fn persist_config(cfg: &T3CodeConfig) -> Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(cfg)?;
    crate::supabase::write_private(&path, body.as_bytes())?;
    Ok(())
}

/// Detect the currently installed T3 Code desktop version from `~/.t3/userdata/desktop-last-started-version`.
pub fn detect_t3_app_version() -> Option<String> {
    let path = crate::settings::home_dir()?
        .join(".t3")
        .join("userdata")
        .join("desktop-last-started-version");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Returns true when the installed T3 Code version or Taskmaster connector version differs
/// from the last synced capability manifest.
pub fn needs_version_sync(cfg: &T3CodeConfig, live_app_version: Option<&str>) -> bool {
    if cfg.connector_version.as_deref() != Some(T3_CONNECTOR_VERSION) {
        return true;
    }
    if let Some(live) = live_app_version
        && cfg.t3_app_version.as_deref() != Some(live)
    {
        return true;
    }
    false
}

pub fn detect_binary() -> Option<PathBuf> {
    if let Ok(env_bin) = std::env::var("T3_ACP_MCP_NODE") {
        let p = PathBuf::from(env_bin.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    // Dynamic scan of `/opt/T3 Code*` so Beta -> Stable / versioned installs stay detected.
    if let Ok(entries) = std::fs::read_dir("/opt") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("T3 Code") {
                let candidate = entry.path().join("t3code");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let candidates = [
        "/opt/T3 Code (Beta)/t3code",
        "/opt/T3 Code/t3code",
        "/usr/bin/t3code",
        "/usr/local/bin/t3code",
        "/Applications/T3 Code.app/Contents/MacOS/T3 Code",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn is_installed() -> bool {
    if detect_binary().is_some() {
        return true;
    }
    crate::settings::home_dir()
        .map(|h| h.join(".t3").is_dir())
        .unwrap_or(false)
}

fn parse_host_port(raw: &str) -> Option<(String, u16)> {
    let url = url::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some()
        || url.fragment().is_some() || raw.contains('\\') || raw.chars().any(char::is_whitespace)
        || !(url.scheme() == "https" || (url.scheme() == "http" && matches!(host, "127.0.0.1" | "[::1]" | "localhost"))) {
        return None;
    }
    Some((host.trim_matches(['[', ']']).to_string(), url.port_or_known_default()?))
}

pub fn is_mcp_reachable() -> bool {
    if cfg!(test) {
        return false;
    }
    let cfg = load_config();
    let Some((host, port)) = parse_host_port(&cfg.endpoint) else {
        return false;
    };
    let Ok(mut addrs) = (host.as_str(), port).to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

pub fn discover_local_projects(current_project: Option<&Path>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cur) = current_project {
        out.push(cur.display().to_string());
    }
    if let Some(home) = crate::settings::home_dir() {
        let docs = home.join("Documents");
        if let Ok(entries) = std::fs::read_dir(&docs) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && p.join(".git").exists() {
                    let s = p.display().to_string();
                    if !out.contains(&s) {
                        out.push(s);
                    }
                }
                if out.len() >= 12 {
                    break;
                }
            }
        }
    }
    out
}

/// Probe T3 Code's MCP server (`initialize` + `tools/list`), extract live server/protocol
/// versions and tool names, and persist them in `~/.taskmaster/t3-code.json`.
pub fn sync_mcp_capabilities() -> Result<T3CodeConfig> {
    let _guard = CONFIG_LOCK.lock().unwrap();
    let mut current = load_config();
    match discover_tools(current.clone()) {
        Ok(verified) => {
            persist_config(&verified)?;
            Ok(verified)
        }
        Err(error) => {
            drop_cached_client(Some(&ClientKey::from_config(&current)));
            // A failed recheck invalidates the tool list, but keep the configured
            // credential so a transient outage does not require another login.
            if !current.cached_tools.is_empty() || current.last_synced_at.is_some() {
                current.cached_tools.clear();
                current.last_synced_at = None;
                persist_config(&current)?;
            }
            Err(error)
        }
    }
}

fn discover_tools(mut cfg: T3CodeConfig) -> Result<T3CodeConfig> {
    parse_host_port(&cfg.endpoint).context("Invalid MCP endpoint")?;
    let live_app_version = detect_t3_app_version();
    cfg.connector_version = Some(T3_CONNECTOR_VERSION.to_string());
    if live_app_version.is_some() {
        cfg.t3_app_version = live_app_version;
    }

    let timeout = Duration::from_secs(6);
    let key = ClientKey::from_config(&cfg);
    let agent = new_agent();
    let (session, init) = initialize(&agent, &cfg, timeout)?;
    let (_, list) = rpc(&agent, &cfg, Some(&session), "tools/list", &json!({}), timeout)?;
    store_client(key, agent, session.clone());
    cfg.protocol_version = Some(session.version);
    cfg.mcp_server_version = init["serverInfo"]["version"].as_str().map(str::to_owned);
    let tools_arr = list["tools"].as_array().context("Missing T3 Code tool list")?;
    cfg.cached_tools = tools_arr
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    cfg.idempotent_tools = tools_arr
        .iter()
        .filter_map(|t| {
            let name = t["name"].as_str()?;
            let has_key = t
                .pointer("/inputSchema/properties/clientRequestId")
                .is_some();
            has_key.then(|| name.to_owned())
        })
        .collect();
    if cfg.cached_tools.is_empty() {
        bail!("No tools discovered. Check the T3 Code endpoint and token, then sync again.");
    }
    cfg.last_synced_at = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    );
    Ok(cfg)
}

/// Automatically re-syncs T3 Code capabilities whenever T3 Code or Taskmaster updates.
fn sync_if_version_changed() -> Result<T3CodeConfig> {
    let cfg = load_config();
    if cfg.cached_tools.is_empty() || needs_version_sync(&cfg, detect_t3_app_version().as_deref()) {
        return sync_mcp_capabilities();
    }
    Ok(cfg)
}

/// An explicit status request must distinguish a listening port from an
/// authenticated server. Never advertise an old catalog after a failed probe.
pub fn checked_status(project: Option<&Path>) -> T3CodeStatus {
    let mut result = status(project);
    if result.mcp_reachable {
        match discover_tools(load_config()) {
            Ok(config) => {
                result.discovered_tools = config.cached_tools;
                result.version_synced = true;
                result.protocol_version = config.protocol_version;
                result.mcp_server_version = config.mcp_server_version;
                return result;
            }
            Err(err) => result.connection_error = Some(err.to_string()),
        }
    }
    result.discovered_tools.clear();
    result.version_synced = false;
    result
}

pub fn status(current_project: Option<&Path>) -> T3CodeStatus {
    let cfg = load_config();
    let live_app_version = detect_t3_app_version();
    let version_synced = !needs_version_sync(&cfg, live_app_version.as_deref());
    T3CodeStatus {
        connection_error: None,
        phone_login: cfg.phone_login,
        installed: is_installed(),
        mcp_reachable: is_mcp_reachable(),
        configured: cfg.authorization.as_deref().is_some_and(|s| !s.trim().is_empty()),
        endpoint: if parse_host_port(&cfg.endpoint).is_some() { cfg.endpoint } else { String::new() },
        connector_version: T3_CONNECTOR_VERSION.to_string(),
        t3_app_version: live_app_version.or(cfg.t3_app_version),
        mcp_server_version: cfg.mcp_server_version,
        protocol_version: cfg.protocol_version,
        version_synced,
        discovered_tools: cfg.cached_tools,
        binary_path: detect_binary().map(|p| p.display().to_string()),
        projects: discover_local_projects(current_project),
    }
}

/// Turn a short natural-language goal (e.g. from phone/voice) into a crisp, structured
/// engineering prompt ready for T3 Code.
pub fn craft_t3_prompt(req: &T3PromptRequest, default_project: Option<&Path>) -> String {
    let mut lines = Vec::new();
    lines.push(req.goal.trim().to_string());
    // A thread that exists knows its own folder and rules; naming ours would send it elsewhere.
    let goes_on = req.thread_id.as_deref().is_some_and(|t| !t.trim().is_empty());
    if !goes_on && let Some(proj) = req
        .project_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| default_project.and_then(|p| p.to_str()))
    {
        lines.push(format!("\nRepository: `{proj}`"));
    }
    if let Some(ctx) = req.context.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(format!("\nContext:\n{ctx}"));
    }
    if !req.files.is_empty() {
        let list = req
            .files
            .iter()
            .map(|f| format!("- `{}`", f.trim()))
            .collect::<Vec<_>>()
            .join("\n");
        lines.push(format!("\nRelevant files:\n{list}"));
    }
    if goes_on {
        return lines.join("\n");
    }
    lines.push(
        "\nExpectations:\n- Inspect the existing code before editing.\n- Keep changes minimal, clean, and well-tested.\n- Run typecheck/lint/tests for what you changed and summarize the diff.\n- End with what is done, how you checked it, and what is missing."
            .to_string(),
    );
    lines.join("\n")
}

fn parse_mcp_http_response(body: &str) -> Result<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        bail!("empty response from T3 Code MCP");
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }
    // Streamable HTTP MCP may respond with SSE `data: {...}` frames.
    let mut last_json = None;
    for line in trimmed.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.trim();
            if !payload.is_empty()
                && payload != "[DONE]"
                && let Ok(v) = serde_json::from_str::<Value>(payload)
                && v.get("id").is_some()
            {
                last_json = Some(v);
            }
        }
    }
    last_json.context("could not parse T3 Code MCP response as JSON or SSE")
}

#[derive(Clone, PartialEq, Eq)]
struct ClientKey {
    endpoint: String,
    authorization: Option<String>,
}

impl ClientKey {
    fn from_config(cfg: &T3CodeConfig) -> Self {
        Self {
            endpoint: cfg.endpoint.clone(),
            authorization: cfg.authorization.clone(),
        }
    }
}

#[derive(Clone)]
struct Session {
    id: Option<String>,
    version: String,
}

#[derive(Clone)]
struct CachedClient {
    key: ClientKey,
    agent: ureq::Agent,
    session: Session,
}

static CLIENT_CACHE: std::sync::Mutex<Vec<CachedClient>> = std::sync::Mutex::new(Vec::new());
static NEXT_RPC_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn next_rpc_id() -> u32 {
    NEXT_RPC_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed).max(1)
}

fn new_agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).build()
}

fn cached_client(key: &ClientKey) -> Option<(ureq::Agent, Session)> {
    let cache = CLIENT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.iter().find(|c| c.key == *key).map(|c| (c.agent.clone(), c.session.clone()))
}

fn store_client(key: ClientKey, agent: ureq::Agent, session: Session) {
    let mut cache = CLIENT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|c| c.key.endpoint != key.endpoint);
    if cache.len() >= 16 {
        cache.remove(0);
    }
    cache.push(CachedClient { key, agent, session });
}

fn invalidate_session(key: &ClientKey, stale_id: &str) {
    let mut cache = CLIENT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|c| !(c.key == *key && c.session.id.as_deref() == Some(stale_id)));
}

fn drop_cached_client(key: Option<&ClientKey>) {
    let mut cache = CLIENT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match key {
        Some(k) => cache.retain(|c| c.key.endpoint != k.endpoint),
        None => cache.clear(),
    }
}

enum RpcError {
    SessionRejected(u16),
    Other(anyhow::Error),
}

fn transport_error(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(401, _) => {
            anyhow::anyhow!("T3 Code is not authorized (401). Reconnect in Devices → T3 Code MCP.")
        }
        ureq::Error::Status(403, _) => {
            anyhow::anyhow!("T3 Code denied access (403). Check MCP permissions in Devices → T3 Code MCP.")
        }
        ureq::Error::Status(code, _) => {
            anyhow::anyhow!("T3 Code returned HTTP {code}. Check T3 Code and try again.")
        }
        ureq::Error::Transport(t) => {
            let msg = t.to_string().to_ascii_lowercase();
            let is_timeout = msg.contains("timed out")
                || msg.contains("timeout")
                || matches!(
                    t.source()
                        .and_then(|s| s.downcast_ref::<std::io::Error>())
                        .map(|e| e.kind()),
                    Some(std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)
                );
            if is_timeout {
                anyhow::anyhow!("T3 Code timed out waiting for a reply. Check T3 Code or try again.")
            } else if matches!(
                t.kind(),
                ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns
            ) || msg.contains("connection refused")
            {
                anyhow::anyhow!("T3 Code is not running or its MCP server is unreachable. Open T3 Code and check Devices → T3 Code MCP.")
            } else {
                anyhow::anyhow!("T3 Code request failed: {t}")
            }
        }
    }
}

fn request(agent: &ureq::Agent, cfg: &T3CodeConfig, session: Option<&Session>, timeout: Duration) -> ureq::Request {
    let mut req = agent.post(&cfg.endpoint)
        .timeout(timeout)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream");
    if let Some(auth) = cfg.authorization.as_deref() {
        req = req.set("Authorization", auth);
    }
    if let Some(session) = session {
        req = req.set("MCP-Protocol-Version", &session.version);
        if let Some(id) = &session.id {
            req = req.set("Mcp-Session-Id", id);
        }
    }
    req
}

fn rpc_inner(
    agent: &ureq::Agent,
    cfg: &T3CodeConfig,
    session: Option<&Session>,
    method: &str,
    params: &Value,
    timeout: Duration,
) -> std::result::Result<(Option<String>, Value), RpcError> {
    let id = next_rpc_id();
    let has_session_id = session.and_then(|s| s.id.as_deref()).is_some();
    let response = request(agent, cfg, session, timeout)
        .send_json(json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        }))
        .map_err(|err| match err {
            ureq::Error::Status(code @ (400 | 404), _) if has_session_id => RpcError::SessionRejected(code),
            other => RpcError::Other(transport_error(other)),
        })?;
    if !(200..300).contains(&response.status()) {
        return Err(RpcError::Other(anyhow::anyhow!("Unexpected MCP redirect.")));
    }
    let next = response.header("mcp-session-id").map(str::to_owned);
    let body = response.into_string().map_err(|e| RpcError::Other(e.into()))?;
    let mut val = parse_mcp_http_response(&body).map_err(RpcError::Other)?;
    if val["jsonrpc"] != "2.0" || val["id"] != id || !val["result"].is_object() || val.get("error").is_some() {
        let why = val["error"]["message"].as_str().map(|m| format!(" It said: {}", crate::secrets::redact_text(m).chars().take(300).collect::<String>()));
        return Err(RpcError::Other(anyhow::anyhow!("T3 Code returned an invalid or failed MCP response.{}", why.unwrap_or_default())));
    }
    Ok((next, val["result"].take()))
}

fn rpc(
    agent: &ureq::Agent,
    cfg: &T3CodeConfig,
    session: Option<&Session>,
    method: &str,
    params: &Value,
    timeout: Duration,
) -> Result<(Option<String>, Value)> {
    rpc_inner(agent, cfg, session, method, params, timeout).map_err(|err| match err {
        RpcError::SessionRejected(code) => anyhow::anyhow!("T3 Code returned HTTP {code}. Check T3 Code and try again."),
        RpcError::Other(e) => e,
    })
}

fn initialize(agent: &ureq::Agent, cfg: &T3CodeConfig, timeout: Duration) -> Result<(Session, Value)> {
    let (sid, init) = rpc(agent, cfg, None, "initialize", &json!({
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "taskmaster", "version": T3_CONNECTOR_VERSION }
    }), timeout)?;
    let version = init["protocolVersion"].as_str().unwrap_or_default();
    if !matches!(version, "2025-03-26" | "2025-06-18" | "2025-11-25") {
        bail!("Unsupported MCP protocol version.");
    }
    let session = Session { id: sid, version: version.into() };
    let response = request(agent, cfg, Some(&session), timeout).send_json(json!({
        "jsonrpc": "2.0", "method": "notifications/initialized"
    })).map_err(|_| anyhow::anyhow!("Could not finish MCP initialization."))?;
    if !(200..300).contains(&response.status()) { bail!("Unexpected MCP redirect."); }
    // Drain the body so ureq can return the keep-alive socket to its pool.
    let _ = response.into_string();
    Ok((session, init))
}

pub fn call_t3_mcp_tool(tool_name: &str, arguments: Value) -> Result<Value> {
    call_with_config_timeout(&load_config(), tool_name, arguments, READ_TIMEOUT)
}

fn call_with_config(cfg: &T3CodeConfig, name: &str, arguments: Value) -> Result<Value> {
    call_with_config_timeout(cfg, name, arguments, READ_TIMEOUT)
}

fn call_with_config_timeout(
    cfg: &T3CodeConfig,
    name: &str,
    arguments: Value,
    timeout: Duration,
) -> Result<Value> {
    parse_host_port(&cfg.endpoint).context("Invalid MCP endpoint")?;
    let key = ClientKey::from_config(cfg);
    let params = json!({ "name": name, "arguments": arguments });

    let (agent, session, reused) = match cached_client(&key) {
        Some((agent, session)) => (agent, session, true),
        None => {
            let agent = new_agent();
            let (session, _) = initialize(&agent, cfg, timeout)?;
            store_client(key.clone(), agent.clone(), session.clone());
            (agent, session, false)
        }
    };

    let result = match rpc_inner(&agent, cfg, Some(&session), "tools/call", &params, timeout) {
        Ok((_, res)) => res,
        // Only a cached session rejected by the server (HTTP 400/404 to its session id)
        // re-initializes and resends once; timeouts and transport failures never resend.
        Err(RpcError::SessionRejected(_)) if reused => {
            if let Some(stale_id) = session.id.as_deref() {
                invalidate_session(&key, stale_id);
            }
            let (fresh, _) = initialize(&agent, cfg, timeout)?;
            store_client(key, agent.clone(), fresh.clone());
            rpc(&agent, cfg, Some(&fresh), "tools/call", &params, timeout)?.1
        }
        Err(RpcError::SessionRejected(code)) => {
            bail!("T3 Code returned HTTP {code}. Check T3 Code and try again.");
        }
        Err(RpcError::Other(e)) => return Err(e),
    };

    if result["isError"] == true || result["ok"] == false {
        let said = into_mcp_payload(result);
        let why = said["message"].as_str().map(|m| crate::secrets::redact_text(m).chars().take(300).collect::<String>());
        return Err(Refused { code: said["code"].as_str().unwrap_or_default().to_string(), why }.into());
    }
    Ok(result)
}

/// T3 Code answered, and the answer was no. Nothing was started.
const REJECTED: &str = "T3 Code rejected the requested tool call.";

#[derive(Debug)]
struct Refused {
    code: String,
    why: Option<String>,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(REJECTED)?;
        self.why.as_ref().map_or(Ok(()), |why| write!(f, " It said: {why}"))
    }
}

impl std::error::Error for Refused {}

/// T3 Code answered, and the answer was no. Asking the same again gives the same.
pub(crate) fn is_refused(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Refused>().is_some()
}

/// T3 Code answered that it has no such thread.
pub(crate) fn is_gone(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Refused>().is_some_and(|r| r.code == "thread_not_found")
}

fn into_mcp_payload(mut raw: Value) -> Value {
    if let Some(structured) = raw.as_object_mut().and_then(|o| o.remove("structuredContent")) {
        return structured;
    }
    if let Some(parsed) = raw
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        return parsed;
    }
    raw
}

fn extract_mcp_payload(raw: &Value) -> Value {
    if let Some(structured) = raw.get("structuredContent") {
        return structured.clone();
    }
    raw.get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| raw.clone())
}

/// A read changes nothing, so one that got lost on the way is asked once more, on a new connection.
fn read_tool_with_config(cfg: &T3CodeConfig, name: &str, args: Value) -> Result<Value> {
    let (name, args) = if cfg.cached_tools.iter().any(|n| n == "tool_call") && !cfg.cached_tools.iter().any(|n| n == name) {
        ("tool_call", json!({ "name": name, "arguments": args }))
    } else {
        (name, args)
    };
    let first = match call_with_config_timeout(cfg, name, args.clone(), READ_TIMEOUT) {
        Ok(done) => return Ok(done),
        Err(err) if is_refused(&err) || matches!(classify_error(&err), T3ErrorKind::NotAuthorized) => return Err(err),
        Err(err) => err,
    };
    drop_cached_client(Some(&ClientKey::from_config(cfg)));
    std::thread::sleep(READ_RETRY_PAUSE);
    call_with_config_timeout(cfg, name, args, READ_TIMEOUT).map_err(|again| if is_refused(&again) { again } else { first })
}

/// A project as T3 Code lists it. `title` is the name shown there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct T3Project {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// Every T3 Code project, at most 10 pages of 100. One call per coding request, never polled.
fn t3_projects(cfg: &T3CodeConfig, environment_id: Option<&str>) -> Result<Vec<T3Project>> {
    let mut out: Vec<T3Project> = Vec::new();
    let mut cursor: Option<Value> = None;
    for _ in 0..10 {
        let mut args = json!({ "limit": 100 });
        if let Some(c) = cursor.take() {
            args["cursor"] = c;
        }
        if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
            args["environmentId"] = json!(env_id);
        }
        let raw = read_tool_with_config(cfg, "t3_project_list", args)?;
        let inner = into_mcp_payload(raw);
        let list = inner
            .get("projects")
            .or_else(|| inner.get("items"))
            .and_then(Value::as_array)
            .context("Missing T3 Code project list.")?;
        let before = out.len();
        for item in list {
            let Some(id) = item.get("id").or_else(|| item.get("projectId")).and_then(Value::as_str) else {
                continue;
            };
            if out.iter().any(|p| p.id == id) {
                continue;
            }
            let path = item
                .get("workspaceRoot")
                .or_else(|| item.get("cwd"))
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string();
            let name = ["title", "name"]
                .iter()
                .filter_map(|k| item.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .find(|s| !s.is_empty())
                .or_else(|| Path::new(&path).file_name().and_then(|s| s.to_str()))
                .unwrap_or(id)
                .to_string();
            out.push(T3Project { id: id.to_string(), name, path });
        }
        cursor = inner.get("nextCursor").filter(|c| !c.is_null()).cloned();
        if cursor.is_none() || out.len() == before {
            break;
        }
    }
    Ok(out)
}

/// The project a new thread will open in, by its real name, so the person approves a place and
/// the launch goes to that same place. The most recently used one stands in when none was named.
pub fn target_project(
    project: Option<&str>,
    environment_id: Option<&str>,
    default_project: Option<&Path>,
) -> Result<T3Project> {
    target_project_with_config(&load_config(), project, environment_id, default_project)
}

fn target_project_with_config(
    cfg: &T3CodeConfig,
    project: Option<&str>,
    environment_id: Option<&str>,
    default_project: Option<&Path>,
) -> Result<T3Project> {
    let id = match project.map(str::trim).filter(|s| !s.is_empty()) {
        Some(named) => {
            let projects = t3_projects(cfg, environment_id)?;
            return pick_project(&projects, named).or_else(|err| {
                new_folder(named, environment_id).with_context(|| {
                    let known = projects.iter().take(12).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
                    format!("{err:#} T3 Code has: {known}. The full path of a folder on this computer adds it as a new one.")
                })
            });
        }
        None => resolve_most_recent_t3_project_id(cfg, environment_id),
    };
    let projects = t3_projects(cfg, environment_id)?;
    if let Some(found) = id.and_then(|id| projects.iter().find(|p| p.id == id)) {
        return Ok(found.clone());
    }
    default_project
        .and_then(Path::to_str)
        .and_then(|p| pick_project(&projects, p).ok())
        .context("Say which T3 Code project this belongs to.")
}

/// A folder on this computer that T3 Code does not know yet. Never a whole home or system folder.
fn new_folder(named: &str, environment_id: Option<&str>) -> Option<T3Project> {
    if environment_id.is_some_and(|e| !e.trim().is_empty()) {
        return None;
    }
    let path = Path::new(named.trim().trim_end_matches(['/', '\\']));
    let home = crate::computer_platform::home_dir();
    if !path.is_absolute() || !path.is_dir() || path.components().count() < 4 || home.starts_with(path) {
        return None;
    }
    let name = path.file_name()?.to_str().filter(|n| !n.starts_with('.'))?.to_string();
    Some(T3Project { id: String::new(), name, path: path.to_str()?.to_string() })
}

fn add_project(cfg: &T3CodeConfig, folder: &T3Project) -> Result<String> {
    let raw = call_with_config(cfg, "t3_project_create", json!({ "title": folder.name, "workspaceRoot": folder.path }))?;
    let inner = into_mcp_payload(raw);
    ["/projectId", "/id", "/project/id", "/project/projectId"]
        .iter()
        .find_map(|p| inner.pointer(p).and_then(Value::as_str))
        .map(str::to_string)
        .map_or_else(|| resolve_t3_project_id_with_config(cfg, &folder.path, None), Ok)
}

/// The model of a new thread. T3 Code wants one named when the project has no default, so without a wish
/// it is the one last used there, or last used anywhere. A wish may be loose ("opus", "codex"). At most
/// two reads per launch.
fn model_selection(cfg: &T3CodeConfig, wish: Option<&str>, effort: Option<&str>, project: Option<&str>, environment_id: Option<&str>) -> Result<Option<Value>> {
    let said = |s: Option<&str>| s.map(str::trim).filter(|m| !m.is_empty()).map(str::to_string);
    let (wish, effort) = (said(wish), said(effort));
    let mut args = json!({ "limit": 30, "allProjects": true });
    if let Some(env) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env);
    }
    let used = read_tool_with_config(cfg, "t3_thread_list", args).map(into_mcp_payload).unwrap_or_default();
    let threads = used["threads"].as_array().map(Vec::as_slice).unwrap_or_default();
    let of = |t: &Value| Some(json!({ "instanceId": t["providerInstanceId"].as_str()?, "model": t["model"].as_str()? }));
    let fits = |t: &&Value| wish.as_deref().is_none_or(|w| t["model"] == w);
    let here = threads.iter().filter(fits).filter(|t| project.is_some() && t["projectId"].as_str() == project).find_map(of);
    let known = here.or_else(|| threads.iter().filter(fits).find_map(of));
    if effort.is_none() && (known.is_some() || wish.is_none()) {
        return Ok(known);
    }
    let Ok(all) = read_tool_with_config(cfg, "orchestrator_capabilities", json!({})).map(into_mcp_payload) else {
        return Ok(known.or_else(|| wish.map(|w| json!({ "model": w }))));
    };
    let offers: Vec<(&Value, &Value)> = all["providers"].as_array().into_iter().flatten()
        .filter(|p| p["constraints"].as_array().is_none_or(Vec::is_empty))
        .flat_map(|p| p["models"].as_array().into_iter().flatten().map(move |m| (p, m)))
        .collect();
    let words = |s: &str| s.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let found = match (&known, &wish) {
        (Some(k), _) => offers.iter().find(|(p, m)| p["providerInstanceId"] == k["instanceId"] && m["id"] == k["model"]),
        (None, Some(w)) => offers.iter().find(|(_, m)| m["id"] == w.as_str()).or_else(|| {
            let want = words(w);
            offers.iter().find(|(p, m)| {
                let has = words(&format!("{} {} {} {}", m["id"].as_str().unwrap_or(""), m["label"].as_str().unwrap_or(""), p["displayName"].as_str().unwrap_or(""), p["providerInstanceId"].as_str().unwrap_or("")));
                !want.is_empty() && want.iter().all(|w| has.contains(w))
            })
        }),
        _ => None,
    };
    let Some((provider, model)) = found else {
        if known.is_some() {
            return Ok(known);
        }
        let some: Vec<&str> = offers.iter().filter_map(|(_, m)| m["id"].as_str()).take(10).collect();
        // T3 Code lists only a part of its models, so an exact name it left out is still tried.
        return match wish {
            Some(w) if w.contains(['-', '/']) => Ok(Some(json!({ "model": w }))),
            Some(w) => bail!("T3 Code has no model like `{w}`. It has: {}.", some.join(", ")),
            None => Ok(None),
        };
    };
    let mut out = json!({ "instanceId": provider["providerInstanceId"], "model": model["id"] });
    if let Some(effort) = effort {
        let level = effort.to_ascii_lowercase();
        let option = model["options"].as_array().into_iter().flatten().find(|o| matches!(o["id"].as_str(), Some("effort" | "reasoningEffort")));
        let values: Vec<&str> = option.and_then(|o| o["values"].as_array()).into_iter().flatten().filter_map(Value::as_str).collect();
        if !values.contains(&level.as_str()) {
            bail!("{} has no effort `{effort}`. {}", model["id"].as_str().unwrap_or("That model"), if values.is_empty() { "Leave `effort` out.".to_string() } else { format!("It has: {}.", values.join(", ")) });
        }
        out["options"] = json!({ option.and_then(|o| o["id"].as_str()).unwrap_or("effort"): level });
    }
    Ok(Some(out))
}

/// Match a T3 Code project by id or exact path, then exact name, then unique partial name.
/// Returns candidate names if ambiguous.
fn resolve_t3_project_id_with_config(
    cfg: &T3CodeConfig,
    project_query: &str,
    environment_id: Option<&str>,
) -> Result<String> {
    Ok(pick_project(&t3_projects(cfg, environment_id)?, project_query)?.id)
}

fn pick_project(projects: &[T3Project], project_query: &str) -> Result<T3Project> {
    let target = project_query.trim().trim_end_matches('/');
    if target.is_empty() {
        bail!("Select a T3 Code project.");
    }

    // 1. Exact path match.
    if let Some(p) = projects.iter().find(|p| (!p.path.is_empty() && p.path == target) || p.id == target) {
        return Ok(p.clone());
    }

    // 2. Exact name match (either against full query or its path basename).
    let target_lower = target.to_ascii_lowercase();
    let target_basename = Path::new(target)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let exact_name: Vec<&T3Project> = projects
        .iter()
        .filter(|p| {
            let nl = p.name.to_ascii_lowercase();
            nl == target_lower || (!target_basename.is_empty() && nl == target_basename)
        })
        .collect();
    if exact_name.len() == 1 {
        return Ok(exact_name[0].clone());
    }
    if exact_name.len() > 1 {
        let names = exact_name.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
        bail!("Multiple T3 Code projects match `{target}`: {names}. Specify which one you want.");
    }

    // 3. Unique partial name (or path) match.
    let partial: Vec<&T3Project> = projects
        .iter()
        .filter(|p| {
            p.name.to_ascii_lowercase().contains(&target_lower)
                || (!p.path.is_empty() && p.path.to_ascii_lowercase().contains(&target_lower))
        })
        .collect();
    match partial.as_slice() {
        [only] => Ok((*only).clone()),
        [] => bail!("No T3 Code project matched `{target}`. Check the project name or path."),
        many => {
            let names = many
                .iter()
                .take(8)
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            bail!("Multiple T3 Code projects match `{target}`: {names}. Specify which one you want.");
        }
    }
}

/// Default to the most recently used T3 Code project when the person named none.
fn resolve_most_recent_t3_project_id(
    cfg: &T3CodeConfig,
    environment_id: Option<&str>,
) -> Option<String> {
    let mut args = json!({ "limit": 5, "allProjects": true });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    if let Ok(raw) = read_tool_with_config(cfg, "t3_thread_list", args) {
        let inner = into_mcp_payload(raw);
        if let Some(items) = inner
            .get("threads")
            .or_else(|| inner.get("items"))
            .and_then(Value::as_array)
        {
            for item in items {
                if let Some(pid) = item
                    .get("projectId")
                    .or_else(|| item.get("project_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(pid.to_string());
                }
            }
        }
    }
    if let Some(ref saved) = cfg.last_project_id
        && !saved.trim().is_empty()
    {
        return Some(saved.clone());
    }
    let mut pargs = json!({ "limit": 20 });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        pargs["environmentId"] = json!(env_id);
    }
    if let Ok(raw) = read_tool_with_config(cfg, "t3_project_list", pargs) {
        let inner = into_mcp_payload(raw);
        if let Some(list) = inner
            .get("projects")
            .or_else(|| inner.get("items"))
            .and_then(Value::as_array)
            && let Some(first) = list.first()
            && let Some(id) = first
                .get("id")
                .or_else(|| first.get("projectId"))
                .and_then(Value::as_str)
        {
            return Some(id.to_string());
        }
    }
    None
}

fn resolve_t3_project_id(project_path: &str, environment_id: Option<&str>) -> Result<String> {
    resolve_t3_project_id_with_config(&load_config(), project_path, environment_id)
}

fn derive_thread_title(req: &T3PromptRequest) -> String {
    if let Some(t) = req.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return t.chars().take(72).collect();
    }
    let first_line = req.goal.lines().next().unwrap_or(req.goal.as_str()).trim();
    let trimmed: String = first_line.chars().take(64).collect();
    if trimmed.is_empty() {
        "Taskmaster coding handoff".to_string()
    } else {
        trimmed
    }
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_thread_timestamp_unix(item: &Value) -> Option<u64> {
    for key in ["createdAt", "created_at", "updatedAt", "updated_at"] {
        if let Some(v) = item.get(key) {
            if let Some(n) = v.as_u64() {
                return Some(if n > 10_000_000_000 { n / 1000 } else { n });
            }
            if let Some(s) = v.as_str()
                && let Some(ts) = crate::time::parse_rfc3339(s)
            {
                return Some(ts);
            }
        }
    }
    None
}

fn find_launched_thread(
    cfg: &T3CodeConfig,
    project_id: Option<&str>,
    environment_id: Option<&str>,
    expected_title: &str,
    started_at_unix: u64,
) -> Option<(String, Option<String>)> {
    let want = expected_title.trim().to_ascii_lowercase();
    if want.is_empty() {
        return None;
    }
    let min_ts = started_at_unix.saturating_sub(15);

    let check_items = |raw: &Value| -> Option<(String, Option<String>)> {
        let inner = extract_mcp_payload(raw);
        let items = inner
            .get("threads")
            .or_else(|| inner.get("matches"))
            .or_else(|| inner.get("items"))
            .or_else(|| inner.get("results"))
            .and_then(Value::as_array)?;
        for item in items {
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if title != want {
                continue;
            }
            if let Some(ts) = parse_thread_timestamp_unix(item)
                && ts < min_ts
            {
                continue;
            }
            if let Some(id) = item
                .get("threadId")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let link = item.get("link").and_then(Value::as_str).and_then(crate::waits::link_target);
                return Some((id.to_string(), link));
            }
        }
        None
    };

    // 1. Check project thread list.
    let mut list_args = json!({ "limit": 20 });
    if let Some(pid) = project_id {
        list_args["projectId"] = json!(pid);
    } else {
        list_args["allProjects"] = json!(true);
    }
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        list_args["environmentId"] = json!(env_id);
    }
    if let Ok(raw) = read_tool_with_config(cfg, "t3_thread_list", list_args)
        && let Some(found) = check_items(&raw)
    {
        return Some(found);
    }

    // 2. Also check thread search by title.
    let mut search_args = json!({ "query": expected_title, "limit": 10 });
    if let Some(pid) = project_id {
        search_args["projectId"] = json!(pid);
    }
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        search_args["environmentId"] = json!(env_id);
    }
    if let Ok(raw) = read_tool_with_config(cfg, "t3_thread_search", search_args)
        && let Some(found) = check_items(&raw)
    {
        return Some(found);
    }

    None
}

fn extract_launch_result(raw: &Value) -> Result<Option<(String, Option<String>)>> {
    if raw.get("isError").and_then(Value::as_bool).unwrap_or(false) {
        bail!("T3 Code rejected the coding request.");
    }
    let inner = extract_mcp_payload(raw);
    if inner["ok"] == false {
        bail!("T3 Code declined the coding request.");
    }
    let thread_id = inner
        .get("threadId")
        .or_else(|| inner.get("thread_id"))
        .or_else(|| inner.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let link = inner.get("link").and_then(Value::as_str).and_then(crate::waits::link_target);
    Ok(thread_id.map(|id| (id, link)))
}

/// Dispatch a prompt to T3 Code. Passes `clientRequestId` when supported by the tool schema,
/// recovers uncertain launches by checking list + search over ~30s, and retries once ONLY when
/// idempotency (`clientRequestId`) is supported.
pub fn dispatch_prompt(req: &T3PromptRequest, default_project: Option<&Path>) -> Result<T3PromptResult> {
    let cfg = sync_if_version_changed()?;
    dispatch_prompt_with_config(
        &cfg,
        req,
        default_project,
        LAUNCH_TIMEOUT,
        LAUNCH_RECOVERY_ATTEMPTS,
        LAUNCH_RECOVERY_DELAY,
    )
}

pub(crate) fn dispatch_prompt_with_config(
    cfg: &T3CodeConfig,
    req: &T3PromptRequest,
    default_project: Option<&Path>,
    launch_timeout: Duration,
    recovery_attempts: usize,
    recovery_delay: Duration,
) -> Result<T3PromptResult> {
    let goal = req.goal.trim();
    if goal.is_empty() {
        bail!("`goal` is required for t3_code_prompt");
    }
    let crafted_prompt = craft_t3_prompt(req, default_project);
    let client_request_id = format!(
        "tm-{}",
        crate::secret::random_hex(8).unwrap_or_else(|_| format!("{}", unix_now_secs()))
    );

    // Continue an existing/selected T3 Code thread via `t3_thread_send`.
    if let Some(tid) = req.thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let mut send_args = json!({
            "threadId": tid,
            "message": crafted_prompt,
            "mode": req
                .send_mode
                .as_deref()
                .map(str::trim)
                .filter(|s| matches!(*s, "auto" | "queue" | "steer" | "restart"))
                .unwrap_or("auto"),
        });
        if cfg.supports_client_request_id("t3_thread_send") {
            send_args["clientRequestId"] = json!(client_request_id);
        }
        if let Some(env_id) = req.environment_id.as_deref().filter(|s| !s.trim().is_empty()) {
            send_args["environmentId"] = json!(env_id);
        }
        let env = req.environment_id.as_deref();
        let mut note = None;
        let mut mcp_res = dispatch_once_with_timeout(cfg, "t3_thread_send", send_args.clone(), SEND_TIMEOUT);
        // No answer is not a no. Look whether it is there; the same request id makes a second try safe.
        if let Err(err) = &mcp_res
            && !is_refused(err)
            && !matches!(classify_error(err), T3ErrorKind::NotAuthorized)
        {
            if bot_tools::has_message(cfg, tid, env, &crafted_prompt) {
                return Ok(T3PromptResult { ok: true, mode: "mcp_send".into(), crafted_prompt, thread_id: Some(tid.into()), link: None, raw: None, note: Some("The answer got lost, but the message is in the thread.".into()) });
            }
            if send_args.get("clientRequestId").is_some() {
                drop_cached_client(Some(&ClientKey::from_config(cfg)));
                std::thread::sleep(READ_RETRY_PAUSE);
                mcp_res = dispatch_once_with_timeout(cfg, "t3_thread_send", send_args, SEND_TIMEOUT);
                note = Some("Delivered at the second try.".to_string());
            }
        }
        match mcp_res {
            Ok(raw) if !raw.get("isError").and_then(Value::as_bool).unwrap_or(false) => {
                let inner = extract_mcp_payload(&raw);
                if inner["ok"] == false {
                    bail!("T3 Code declined the coding request.");
                }
                let link = inner.get("link").and_then(Value::as_str).and_then(crate::waits::link_target);
                return Ok(T3PromptResult {
                    ok: true,
                    mode: "mcp_send".to_string(),
                    crafted_prompt,
                    thread_id: Some(tid.to_string()),
                    link,
                    raw: Some(raw),
                    note,
                });
            }
            Ok(_) => bail!("T3 Code rejected the thread update."),
            Err(e) => {
                if is_refused(&e) || matches!(classify_error(&e), T3ErrorKind::NotAuthorized | T3ErrorKind::NotRunning) {
                    return Err(e);
                }
                return Err(e.context("Delivery unconfirmed. Check the thread before resending."));
            }
        }
    }

    let title = derive_thread_title(req);
    let mut launch_args = json!({
        "title": title,
        "message": crafted_prompt,
    });
    let resolved_pid = if let Some(proj) = req
        .project_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(match new_folder(proj, req.environment_id.as_deref()) {
            Some(folder) => match t3_projects(cfg, None)?.into_iter().find(|p| p.path == folder.path) {
                Some(known) => known.id,
                None => add_project(cfg, &folder)?,
            },
            None => resolve_t3_project_id_with_config(cfg, proj, req.environment_id.as_deref())?,
        })
    } else {
        // Default to the most recently used T3 project if the person named none.
        resolve_most_recent_t3_project_id(cfg, req.environment_id.as_deref()).or_else(|| {
            default_project
                .and_then(|p| p.to_str())
                .and_then(|p| resolve_t3_project_id_with_config(cfg, p, req.environment_id.as_deref()).ok())
        })
    };
    if let Some(ref pid) = resolved_pid {
        launch_args["projectId"] = json!(pid);
    }
    let has_idempotency = cfg.supports_client_request_id("t3_thread_launch");
    if has_idempotency {
        launch_args["clientRequestId"] = json!(client_request_id);
    }
    if let Some(ws) = req.workspace_strategy.as_deref().map(str::trim).filter(|s| !s.is_empty()).or(req.own_copy.then_some("worktree")) {
        launch_args["workspaceStrategy"] = json!({ "type": ws });
    }
    if let Some(env_id) = req.environment_id.as_deref().filter(|s| !s.trim().is_empty()) {
        launch_args["environmentId"] = json!(env_id);
    }
    if let Some(selection) = model_selection(cfg, req.model.as_deref(), req.effort.as_deref(), resolved_pid.as_deref(), req.environment_id.as_deref())? {
        launch_args["modelSelection"] = selection;
    }

    let launch_started_unix = unix_now_secs();
    let first_err = match dispatch_once_with_timeout(cfg, "t3_thread_launch", launch_args.clone(), launch_timeout) {
        Ok(raw) => match extract_launch_result(&raw)? {
            Some((tid, link)) => {
                return Ok(T3PromptResult {
                    ok: true,
                    mode: "mcp".to_string(),
                    crafted_prompt,
                    thread_id: Some(tid),
                    link,
                    raw: Some(raw),
                    note: None,
                });
            }
            None => anyhow::anyhow!("T3 Code returned no thread id for the launch."),
        },
        Err(e) => {
            if e.to_string().starts_with(REJECTED) || matches!(classify_error(&e), T3ErrorKind::NotAuthorized | T3ErrorKind::NotRunning) {
                return Err(e);
            }
            e
        }
    };

    // Uncertain launch: automatically check list + search for the thread over ~30s.
    let attempts = recovery_attempts.max(1);
    for attempt in 0..attempts {
        if let Some((found_id, found_link)) = find_launched_thread(
            cfg,
            resolved_pid.as_deref(),
            req.environment_id.as_deref(),
            &title,
            launch_started_unix,
        ) {
            return Ok(T3PromptResult {
                ok: true,
                mode: "mcp".to_string(),
                crafted_prompt,
                thread_id: Some(found_id),
                link: found_link,
                raw: None,
                note: Some("Confirmed started after delayed response.".to_string()),
            });
        }
        if attempt + 1 < attempts && !recovery_delay.is_zero() {
            std::thread::sleep(recovery_delay);
        }
    }

    // Not found after recovery window: retry once ONLY if idempotency (`clientRequestId`) is supported.
    if has_idempotency {
        if let Ok(raw) = dispatch_once_with_timeout(cfg, "t3_thread_launch", launch_args, launch_timeout)
            && let Ok(Some((tid, link))) = extract_launch_result(&raw)
        {
            return Ok(T3PromptResult {
                ok: true,
                mode: "mcp".to_string(),
                crafted_prompt,
                thread_id: Some(tid),
                link,
                raw: Some(raw),
                note: Some("Started on idempotent retry.".to_string()),
            });
        }
        if let Some((found_id, found_link)) = find_launched_thread(
            cfg,
            resolved_pid.as_deref(),
            req.environment_id.as_deref(),
            &title,
            launch_started_unix,
        ) {
            return Ok(T3PromptResult {
                ok: true,
                mode: "mcp".to_string(),
                crafted_prompt,
                thread_id: Some(found_id),
                link: found_link,
                raw: None,
                note: Some("Confirmed started after idempotent retry.".to_string()),
            });
        }
    }

    Err(first_err.context("Launch unconfirmed: T3 Code did not confirm the new thread. Check T3 Code before retrying."))
}

// A transport failure may arrive after the server accepted the message.
#[cfg(test)]
fn dispatch_once(cfg: &T3CodeConfig, name: &str, args: Value) -> Result<Value> {
    dispatch_once_with_timeout(cfg, name, args, SEND_TIMEOUT)
}

fn dispatch_once_with_timeout(
    cfg: &T3CodeConfig,
    name: &str,
    args: Value,
    timeout: Duration,
) -> Result<Value> {
    if cfg.cached_tools.iter().any(|t| t == name) {
        call_with_config_timeout(cfg, name, args, timeout)
    } else if cfg.cached_tools.iter().any(|t| t == "tool_call") {
        call_with_config_timeout(cfg, "tool_call", json!({ "name": name, "arguments": args }), timeout)
    } else {
        bail!("Sync T3 Code in Devices before sending a prompt.")
    }
}

pub fn list_threads(
    project_path: Option<&str>,
    query: Option<&str>,
    limit: u32,
    environment_id: Option<&str>,
) -> Result<Value> {
    let lim = limit.clamp(1, 50);
    let pid = project_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| resolve_t3_project_id(p, environment_id)).transpose()?;

    let raw = if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        let mut args = json!({ "query": q, "limit": lim });
        if let Some(p) = pid {
            args["projectId"] = json!(p);
        }
        if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
            args["environmentId"] = json!(env_id);
        }
        read_tool("t3_thread_search", args)?
    } else {
        let mut args = json!({ "limit": lim });
        if let Some(p) = pid {
            args["projectId"] = json!(p);
        } else {
            args["allProjects"] = json!(true);
        }
        if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
            args["environmentId"] = json!(env_id);
        }
        read_tool("t3_thread_list", args)?
    };

    let inner = into_mcp_payload(raw);
    if inner["ok"] == false { bail!("T3 Code declined the coding request."); }
    let items = inner
        .get("threads")
        .or_else(|| inner.get("matches"))
        .or_else(|| inner.get("items"))
        .or_else(|| inner.get("results"))
        .and_then(Value::as_array)
        .context("T3 Code returned an unrecognized thread list.")?;
    let threads: Vec<Value> = items
        .iter()
        .filter_map(|it| {
            let id = it
                .get("threadId")
                .or_else(|| it.get("id"))
                .and_then(Value::as_str)?
                .to_string();
            let title = it
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Untitled thread")
                .to_string();
            let status = it
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("idle")
                .to_string();
            let link = it.get("link").and_then(Value::as_str).and_then(crate::waits::link_target);
            let updated_at = it
                .get("updatedAt")
                .or_else(|| it.get("updated_at"))
                .and_then(Value::as_str)
                .map(str::to_string);
            Some(json!({
                "id": id,
                "title": title,
                "status": status,
                "link": link,
                "updated_at": updated_at,
                "run_id": it.get("latestRunId"),
            }))
        })
        .collect();
    Ok(json!({ "threads": threads, "count": threads.len() }))
}

// Select one advertised transport. An auth failure must reach the bot unchanged.
fn read_tool(name: &str, args: Value) -> Result<Value> {
    read_tool_with_config(&load_config(), name, args)
}

pub fn list_environments() -> Result<Value> {
    read_tool("t3_environment_links", json!({}))
}

pub fn read_thread(thread_id: &str, environment_id: Option<&str>) -> Result<Value> {
    let mut args = json!({ "threadId": thread_id });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    read_tool("t3_thread_read", args)
}

/// The name the person knows a thread by, for the card that asks them about it.
pub(crate) fn thread_title(thread_id: &str, environment_id: Option<&str>) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    let mut args = json!({ "threadId": thread_id, "limit": 1, "maxCharsPerItem": 1 });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    let got = into_mcp_payload(read_tool("t3_thread_read", args).ok()?);
    got.pointer("/thread/title").and_then(Value::as_str).map(|t| t.chars().take(120).collect())
}

/// What a thread that has ended said last.
pub(crate) fn last_words(thread_id: &str) -> Option<String> {
    use crate::waits::ProbeResult as P;
    if cfg!(test) {
        return None;
    }
    match probe_thread(thread_id, None) {
        P::Finished { last_message, .. } | P::Failed { last_message, .. } | P::NeedsYou { last_message, .. } => last_message,
        _ => None,
    }
}

/// Probe a T3 Code thread once for the daemon wait loop. When nobody answers, T3 Code may have
/// restarted somewhere else, so it is looked for again before it counts as out of reach.
/// At most once per look of a wait, which is every 20 to 120 seconds.
pub fn probe_thread(thread_id: &str, environment_id: Option<&str>) -> crate::waits::ProbeResult {
    let seen = probe_thread_with_config(&load_config(), thread_id, environment_id);
    if cfg!(test) || !matches!(seen, crate::waits::ProbeResult::Unreachable { .. }) {
        return seen;
    }
    match sync_mcp_capabilities() {
        Ok(cfg) => probe_thread_with_config(&cfg, thread_id, environment_id),
        Err(_) => seen,
    }
}

/// The thread someone wants to watch: its real id, title and link. What a bot gives may be a link,
/// a title, or an id of something else, and a wait on that would never end.
pub(crate) fn thread_to_watch(target: Option<&str>, words: Option<&str>, env: Option<&str>) -> Result<(String, String, Option<String>)> {
    if cfg!(test) {
        let id = target.context("No matching T3 Code thread found to wait on.")?;
        return Ok((id.to_string(), String::new(), None));
    }
    thread_to_watch_with_config(&load_config(), target, words, env)
}

pub(crate) fn thread_to_watch_with_config(cfg: &T3CodeConfig, target: Option<&str>, words: Option<&str>, env: Option<&str>) -> Result<(String, String, Option<String>)> {
    let with_env = |mut args: Value| {
        if let Some(env) = env {
            args["environmentId"] = json!(env);
        }
        args
    };
    let found = |thread: &Value| {
        let id = thread["threadId"].as_str().or(thread["id"].as_str())?.to_string();
        let title = thread["title"].as_str().unwrap_or_default().chars().take(120).collect();
        Some((id, title, thread["link"].as_str().and_then(crate::waits::link_target)))
    };
    let given = target.map(|t| t.trim().trim_end_matches([')', '/']).rsplit('/').next().unwrap_or(t).to_string()).filter(|t| !t.is_empty());
    if let Some(id) = &given {
        match read_tool_with_config(cfg, "t3_thread_read", with_env(json!({ "threadId": id, "limit": 1, "maxCharsPerItem": 1 }))) {
            Ok(got) => {
                let got = into_mcp_payload(got);
                return Ok(found(&got["thread"]).unwrap_or((id.clone(), String::new(), None)));
            }
            Err(err) if is_refused(&err) => {}
            Err(err) => return Err(err.context("T3 Code does not answer right now, so the thread could not be checked. Try again in a moment.")),
        }
    }
    let list = into_mcp_payload(read_tool_with_config(cfg, "t3_thread_list", with_env(json!({ "allProjects": true, "limit": 100 })))?);
    let threads: Vec<&Value> = list["threads"].as_array().into_iter().flatten().filter(|t| t["relationshipToParent"] != "subagent").collect();
    let plain = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    for said in [words, target].into_iter().flatten().map(plain).filter(|s| s.len() > 2) {
        let title = |t: &Value| plain(t["title"].as_str().unwrap_or_default());
        let hit = threads.iter().find(|t| title(t) == said).or_else(|| threads.iter().find(|t| title(t).contains(&said)));
        if let Some(hit) = hit.and_then(|t| found(t)) {
            return Ok(hit);
        }
    }
    let open: Vec<String> = threads.iter().filter(|t| bot_tools::state(t) == "working").take(5)
        .filter_map(|t| Some(format!("`{}` {}", t["threadId"].as_str()?, t["title"].as_str().unwrap_or_default()))).collect();
    let at_work = if open.is_empty() { "No thread is at work now.".to_string() } else { format!("At work now: {}.", open.join("; ")) };
    bail!("T3 Code has no such thread, so nothing is watched. {at_work} Take the thread_id from `t3_code_threads`.")
}

pub(crate) fn probe_thread_with_config(
    cfg: &T3CodeConfig,
    thread_id: &str,
    environment_id: Option<&str>,
) -> crate::waits::ProbeResult {
    let mut args = json!({ "threadId": thread_id, "limit": 5, "maxCharsPerItem": 600 });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    let raw = match read_tool_with_config(cfg, "t3_thread_read", args) {
        Ok(v) => v,
        // Deleted, or never a thread: it will never end, so whoever waits for it is told now.
        Err(err) if is_refused(&err) => {
            return crate::waits::ProbeResult::Failed {
                state: "removed".into(),
                last_message: Some(if is_gone(&err) { "T3 Code has no such thread. It was removed, or it was the wrong id.".into() } else { format!("{err:#}") }),
                link: None,
            };
        }
        Err(err) => {
            return crate::waits::ProbeResult::Unreachable {
                reason: format!("{err:#}"),
            };
        }
    };
    let inner = into_mcp_payload(raw);
    let thread = inner.get("thread").unwrap_or(&inner);
    let state = thread
        .get("status")
        .or_else(|| thread.get("state"))
        .or_else(|| inner.get("status"))
        .or_else(|| thread.get("latestRunStatus"))
        .and_then(Value::as_str)
        .unwrap_or("running")
        .to_ascii_lowercase();
    let link = thread
        .get("link")
        .or_else(|| inner.get("link"))
        .and_then(Value::as_str)
        .and_then(crate::waits::link_target);
    let asking = thread.get("pendingRequestCount").and_then(Value::as_u64);
    let still_busy = thread.get("blockedOnThreadWait").and_then(Value::as_bool) == Some(true)
        || thread.get("pendingBackgroundTasks").is_some_and(|t| {
            t.as_array().is_some_and(|a| !a.is_empty()) || t.as_u64().is_some_and(|n| n > 0)
        });

    let last_message = extract_last_thread_message(thread).or_else(|| extract_last_thread_message(&inner));

    if asking.is_some_and(|n| n > 0) {
        return crate::waits::ProbeResult::NeedsYou { state, last_message, link };
    }
    match state.as_str() {
        // The turn ended, but the thread is watching something and will carry on by itself.
        "completed" | "idle" | "waiting" if still_busy => crate::waits::ProbeResult::Running { state, last_message, link },
        "waiting" if asking.is_none() => crate::waits::ProbeResult::NeedsYou { state, last_message, link },
        "completed" | "done" | "finished" => crate::waits::ProbeResult::Finished {
            state,
            last_message,
            link,
        },
        "failed" | "error" | "aborted" | "cancelled" | "interrupted" | "rolled_back" => crate::waits::ProbeResult::Failed {
            state,
            last_message,
            link,
        },
        "needs_input" | "waiting_input" | "waiting_for_user" | "approval" | "blocked" | "paused" => {
            crate::waits::ProbeResult::NeedsYou {
                state,
                last_message,
                link,
            }
        }
        "idle" => {
            let run_status = thread
                .get("latestRunStatus")
                .or_else(|| inner.get("latestRunStatus"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if run_status == "failed" || run_status == "error" {
                crate::waits::ProbeResult::Failed {
                    state: run_status,
                    last_message,
                    link,
                }
            } else if run_status == "completed" || run_status == "done" || last_message.is_some() {
                crate::waits::ProbeResult::Finished {
                    state: "completed".into(),
                    last_message,
                    link,
                }
            } else {
                crate::waits::ProbeResult::Running { state, last_message, link }
            }
        }
        _ => crate::waits::ProbeResult::Running { state, last_message, link },
    }
}

fn extract_last_thread_message(obj: &Value) -> Option<String> {
    // T3 Code sends `items`, newest last; the thread's own words are `assistant_message`.
    if let Some(said) = obj.get("items").and_then(Value::as_array).and_then(|items| {
        items
            .iter()
            .rev()
            .filter(|i| i.get("type").and_then(Value::as_str) == Some("assistant_message"))
            .filter_map(|i| i.get("text").and_then(Value::as_str).map(str::trim))
            .find(|t| !t.is_empty())
    }) {
        return Some(said.to_string());
    }
    if let Some(arr) = obj.get("messages").and_then(Value::as_array) {
        for msg in arr.iter().rev() {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role == "user" {
                continue;
            }
            if let Some(txt) = msg
                .get("text")
                .or_else(|| msg.get("content"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(txt.to_string());
            }
        }
    }
    for key in ["lastMessage", "latestMessage", "summary", "error"] {
        if let Some(txt) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(txt.to_string());
        }
    }
    None
}

pub fn plain_thread_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "running" | "working" | "in_progress" | "queued" | "preparing" | "starting" => "running",
        "completed" | "done" | "finished" => "done",
        "failed" | "error" | "aborted" => "failed",
        "cancelled" | "interrupted" | "rolled_back" => "stopped",
        "needs_input" | "waiting" | "waiting_input" | "waiting_for_user" | "approval" | "blocked" | "paused" => {
            "needs input"
        }
        _ => "idle",
    }
}

pub fn format_thread_markdown_line(title: &str, status: &str, link: Option<&str>) -> String {
    let clean_title = title.replace(['\n', '\r', '[', ']'], " ").trim().to_string();
    let label = if clean_title.is_empty() {
        "Untitled thread".to_string()
    } else {
        clean_title
    };
    let status_word = plain_thread_status(status);
    if let Some(url) = link.and_then(crate::waits::link_target).filter(|u| !u.starts_with('/')) {
        format!("- [{label}]({url}) — {status_word}")
    } else {
        format!("- {label} — {status_word}")
    }
}

fn normalize_workspace_phrase(task: &str) -> String {
    let words = task.trim().trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words
        .strip_prefix("can you ")
        .or_else(|| words.strip_prefix("could you "))
        .unwrap_or(&words);
    let words = words.strip_prefix("please ").unwrap_or(words);
    words.strip_suffix(" please").unwrap_or(words).to_string()
}

/// True when the person explicitly asked to open the T3 Code desktop app.
pub fn wants_app_open(task: &str) -> bool {
    matches!(
        normalize_workspace_phrase(task).as_str(),
        "open t3" | "open t3 code" | "open t3code"
    )
}

/// A short, explicit request can be answered directly without a full model turn.
/// Leave compound instructions to the bot so their additional intent is preserved.
pub fn wants_workspace(task: &str) -> bool {
    matches!(
        normalize_workspace_phrase(task).as_str(),
        "open t3"
            | "open t3 code"
            | "open t3code"
            | "open t3 mcp"
            | "open t3 code mcp"
            | "open t3 via mcp"
            | "open t3 through mcp"
            | "show my five most recent t3 code threads and their status"
            | "show t3 threads"
            | "list t3 threads"
            | "show my t3 threads"
            | "open t3 threads"
    )
}

/// Open the installed T3 Code desktop app using the same detached-spawn pattern as `launch_host_desktop_app`.
pub fn open_t3_app() -> Result<String> {
    if cfg!(test) {
        bail!("T3 Code desktop app is not opened during unit tests.");
    }
    if let Some(bin) = detect_binary() {
        let mut cmd = std::process::Command::new(&bin);
        cmd.env_remove("ELECTRON_RUN_AS_NODE");
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.spawn()
            .with_context(|| format!("Could not launch T3 Code from `{}`", bin.display()))?;
        return Ok("Opened T3 Code.".to_string());
    }
    crate::virtual_desktop::launch_host_desktop_app("T3 Code")
        .map(|_| "Opened T3 Code.".to_string())
        .map_err(|_| anyhow::anyhow!("Could not open T3 Code — the desktop app was not found on this machine."))
}

pub fn workspace_reply_for(task: &str) -> Result<String> {
    if wants_app_open(task) {
        let open_line = match open_t3_app() {
            Ok(line) => line,
            Err(err) => format!("Could not open T3 Code ({err})."),
        };
        let mut reply = open_line;
        if let Ok(result) = list_threads(None, None, 3, None)
            && let Some(threads) = result["threads"].as_array()
            && !threads.is_empty()
        {
            for thread in threads.iter().take(3) {
                let title = thread["title"].as_str().unwrap_or_default();
                let status = thread["status"].as_str().unwrap_or_default();
                let link = thread["link"].as_str();
                reply.push('\n');
                reply.push_str(&format_thread_markdown_line(title, status, link));
            }
        }
        return Ok(reply);
    }
    workspace_reply()
}

pub fn workspace_reply() -> Result<String> {
    let result = list_threads(None, None, 5, None)?;
    let threads = result["threads"].as_array().context("Missing T3 Code threads.")?;
    if threads.is_empty() {
        return Ok("Connected to T3 Code over MCP. No recent threads were returned.".into());
    }
    let mut reply = String::from("Recent T3 Code threads");
    for thread in threads.iter().take(5) {
        let title = thread["title"].as_str().unwrap_or_default();
        let status = thread["status"].as_str().unwrap_or_default();
        let link = thread["link"].as_str();
        reply.push('\n');
        reply.push_str(&format_thread_markdown_line(title, status, link));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn t3_negotiates_version_and_session_before_calling_tools() {
        use axum::{Json, Router, http::HeaderMap, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            let method = body["method"].as_str().unwrap();
            if method != "initialize" {
                assert_eq!(headers["mcp-session-id"], "test-session");
                assert_eq!(headers["mcp-protocol-version"], "2025-06-18");
            }
            let result = match method {
                "initialize" => json!({"protocolVersion": "2025-06-18"}),
                "notifications/initialized" => json!({}),
                "tools/call" => json!({"name": body["params"]["name"]}),
                _ => panic!("Unexpected call"),
            };
            ([("mcp-session-id", "test-session")], Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})))
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let result = tokio::task::spawn_blocking(move || {
            call_with_config(&T3CodeConfig { endpoint, ..Default::default() }, "t3_thread_list", json!({}))
        }).await.unwrap().unwrap();
        handle.abort();
        assert_eq!(result["name"], "t3_thread_list");
    }

    #[test]
    fn t3_workspace_is_only_for_explicit_reads() {
        for task in ["open T3", "Please open T3 Code!", "can you open t3code?", "Show my five most recent T3 Code threads and their status."] {
            assert!(wants_workspace(task));
        }
        for task in ["open T30", "open T3 and fix the build", "don't open t3", "open terminal"] {
            assert!(!wants_workspace(task));
        }
    }

    #[test]
    fn crafts_structured_t3_prompt() {
        let req = T3PromptRequest {
            goal: "Fix the OAuth redirect loop".into(),
            thread_id: None,
            send_mode: None,
            project_path: Some("/home/naren/Documents/Taskmaster".into()),
            context: Some("Triggered from mobile app".into()),
            files: vec!["crates/tm-daemon/src/api.rs".into()],
            workspace_strategy: None,
            environment_id: None,
            model: None,
            title: None, ..Default::default()
        };
        let prompt = craft_t3_prompt(&req, None);
        assert!(prompt.contains("Fix the OAuth redirect loop"));
        assert!(prompt.contains("/home/naren/Documents/Taskmaster"));
        assert!(prompt.contains("crates/tm-daemon/src/api.rs"));
        assert!(prompt.contains("Expectations:"));
    }

    #[test]
    fn parses_plain_json_and_sse_mcp_responses() {
        let j = parse_mcp_http_response(r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#).unwrap();
        assert_eq!(j["result"]["ok"], true);

        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"threadId\":\"th-1\"}}\n\n";
        let s = parse_mcp_http_response(sse).unwrap();
        assert_eq!(s["result"]["threadId"], "th-1");
    }

    #[tokio::test]
    async fn specialist_cannot_use_t3_tools() {
        let tools = T3CodeTools::new(PathBuf::new());
        let grant = Grant { run: "r".into(), page: "worker".into(), unit: String::new() };
        assert!(tools.tools(&grant).is_empty());
        assert!(tools.call(&grant, "t3_code_status", &json!({})).await.is_none());
    }

    #[test]
    fn endpoint_and_dispatch_fail_closed() {
        assert!(parse_host_port(DEFAULT_T3_MCP_ENDPOINT).is_some());
        for url in ["http://localhost.example/mcp", "https://user@example.com/mcp", "https://example.com/mcp?token=x"] {
            assert!(parse_host_port(url).is_none());
        }
        assert!(dispatch_once(&T3CodeConfig::default(), "t3_thread_send", json!({})).is_err());
    }

    #[test]
    fn detects_version_drift_for_auto_resync() {
        let mut cfg = T3CodeConfig {
            connector_version: Some(T3_CONNECTOR_VERSION.to_string()),
            t3_app_version: Some("0.1.15".to_string()),
            ..Default::default()
        };
        assert!(!needs_version_sync(&cfg, Some("0.1.15")));
        assert!(needs_version_sync(&cfg, Some("0.1.16")));

        cfg.connector_version = Some("2.1.0".to_string());
        assert!(needs_version_sync(&cfg, Some("0.1.15")));
    }

    #[tokio::test]
    async fn launch_timeout_then_found_via_recovery() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};

        let created: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let created_c = Arc::clone(&created);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route(
            "/mcp",
            post(move |Json(body): Json<Value>| {
                let created = Arc::clone(&created_c);
                async move {
                    let method = body["method"].as_str().unwrap_or("");
                    let result = match method {
                        "initialize" => json!({"protocolVersion": "2025-06-18"}),
                        "notifications/initialized" => json!({}),
                        "tools/call" => {
                            let name = body["params"]["name"].as_str().unwrap_or("");
                            let args = &body["params"]["arguments"];
                            match name {
                                "t3_thread_launch" => {
                                    // Record the thread as created, then stall past the client timeout.
                                    let title = args["title"].as_str().unwrap_or("").to_string();
                                    *created.lock().unwrap() = Some(("th-recovered-1".into(), title));
                                    tokio::time::sleep(Duration::from_millis(600)).await;
                                    json!({"ok": true, "threadId": "th-recovered-1"})
                                }
                                "t3_thread_list" | "t3_thread_search" => {
                                    let items = if let Some((id, title)) = created.lock().unwrap().clone() {
                                        vec![json!({
                                            "id": id,
                                            "title": title,
                                            "status": "running",
                                            "link": format!("t3://thread/{id}"),
                                            "createdAt": unix_now_secs(),
                                        })]
                                    } else {
                                        vec![]
                                    };
                                    json!({"structuredContent": {"threads": items}})
                                }
                                "t3_project_list" => {
                                    json!({"structuredContent": {"projects": [{"id": "proj-1", "name": "Taskmaster", "workspaceRoot": "/tmp/taskmaster"}]}})
                                }
                                _ => json!({"ok": true}),
                            }
                        }
                        _ => json!({}),
                    };
                    (
                        [("mcp-session-id", "test-session")],
                        Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})),
                    )
                }
            }),
        );
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });

        let cfg = T3CodeConfig {
            endpoint,
            cached_tools: vec![
                "t3_thread_launch".into(),
                "t3_thread_list".into(),
                "t3_thread_search".into(),
                "t3_project_list".into(),
            ],
            ..Default::default()
        };
        let req = T3PromptRequest {
            goal: "Fix flaky test".into(),
            thread_id: None,
            send_mode: None,
            project_path: Some("Taskmaster".into()),
            context: None,
            files: vec![],
            workspace_strategy: None,
            environment_id: None,
            model: None,
            title: Some("Fix flaky test".into()), ..Default::default()
        };

        let res = tokio::task::spawn_blocking(move || {
            dispatch_prompt_with_config(
                &cfg,
                &req,
                None,
                Duration::from_millis(150),
                3,
                Duration::from_millis(20),
            )
        })
        .await
        .unwrap()
        .unwrap();
        handle.abort();

        assert!(res.ok);
        assert_eq!(res.thread_id.as_deref(), Some("th-recovered-1"));
        assert_eq!(res.link.as_deref(), Some("t3://thread/th-recovered-1"));
        assert!(res.note.as_deref().unwrap_or("").contains("Confirmed started"));
    }

    #[tokio::test]
    async fn a_new_thread_names_a_model_opens_an_unknown_folder_and_says_why_it_was_refused() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};

        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let seen = Arc::clone(&calls);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |Json(body): Json<Value>| {
            let seen = Arc::clone(&seen);
            async move {
                let text = |v: Value| json!({ "content": [{ "type": "text", "text": v.to_string() }] });
                let (name, args) = (body["params"]["name"].as_str().unwrap_or("").to_string(), body["params"]["arguments"].clone());
                let result = match name.as_str() {
                    "" => json!({ "protocolVersion": "2025-06-18" }),
                    "t3_project_list" => text(json!({ "projects": [{ "id": "p-1", "title": "Taskmaster", "workspaceRoot": "/home/user/Taskmaster" }] })),
                    "t3_project_create" => text(json!({ "project": { "id": "p-new" } })),
                    "t3_thread_list" => text(json!({ "threads": [
                        { "threadId": "a", "projectId": "p-9", "providerInstanceId": "claudeAgent", "model": "claude-opus-5-6" },
                        { "threadId": "b", "projectId": "p-1", "providerInstanceId": "antigravity", "model": "gemini-4-neon" },
                    ] })),
                    "t3_thread_launch" if args["title"] == "Refused" => {
                        let mut out = text(json!({ "message": "That model is not offered." }));
                        out["isError"] = json!(true);
                        out
                    }
                    "t3_thread_launch" => text(json!({ "threadId": "th-1" })),
                    other => panic!("{other}"),
                };
                if !name.is_empty() {
                    seen.lock().unwrap().push((name, args));
                }
                Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result }))
            }
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let folder = std::env::temp_dir().join(format!("tm-t3-{}/games/kurogane", crate::secret::random_hex(4).unwrap()));
        std::fs::create_dir_all(&folder).unwrap();
        let at = folder.to_str().unwrap().to_string();
        let go = |project: &str, title: &str, model: Option<&str>| {
            let cached_tools = ["t3_thread_launch", "t3_thread_list", "t3_project_list", "t3_project_create"].map(String::from).to_vec();
            let cfg = T3CodeConfig { endpoint: endpoint.clone(), cached_tools, ..Default::default() };
            let req = T3PromptRequest {
                goal: "Go".into(), thread_id: None, send_mode: None, project_path: Some(project.into()), context: None, files: vec![],
                workspace_strategy: None, environment_id: None, model: model.map(Into::into), title: Some(title.into()), ..Default::default()
            };
            tokio::task::spawn_blocking(move || dispatch_prompt_with_config(&cfg, &req, None, Duration::from_secs(5), 3, Duration::from_secs(5)))
        };
        let last = || calls.lock().unwrap().last().unwrap().1.clone();

        go("Taskmaster", "Known", None).await.unwrap().unwrap();
        assert_eq!(last()["modelSelection"], json!({ "instanceId": "antigravity", "model": "gemini-4-neon" }), "the one last used there");
        go("Taskmaster", "Wish", Some("claude-opus-5-6")).await.unwrap().unwrap();
        assert_eq!(last()["modelSelection"]["instanceId"], "claudeAgent");

        go(&at, "New", None).await.unwrap().unwrap();
        assert_eq!(last()["projectId"], "p-new");
        assert!(calls.lock().unwrap().iter().any(|(n, a)| n == "t3_project_create" && a["workspaceRoot"] == at.as_str()));
        assert!(go("/nowhere/at/all", "None", None).await.unwrap().is_err());

        let began = std::time::Instant::now();
        let err = go("Taskmaster", "Refused", None).await.unwrap().unwrap_err();
        assert!(format!("{err:#}").contains("That model is not offered."), "{err:#}");
        assert!(began.elapsed() < Duration::from_secs(4), "a plain no is not looked for again");
        handle.abort();
        let _ = std::fs::remove_dir_all(folder.parent().unwrap().parent().unwrap());
    }

    #[tokio::test]
    async fn launch_timeout_not_found_retries_once_only_when_idempotent() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};

        let seen_keys: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen_keys);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route(
            "/mcp",
            post(move |Json(body): Json<Value>| {
                let seen = Arc::clone(&seen_c);
                async move {
                    let method = body["method"].as_str().unwrap_or("");
                    let result = match method {
                        "initialize" => json!({"protocolVersion": "2025-06-18"}),
                        "notifications/initialized" => json!({}),
                        "tools/call" => {
                            let name = body["params"]["name"].as_str().unwrap_or("");
                            let args = &body["params"]["arguments"];
                            match name {
                                "t3_thread_launch" => {
                                    let key = args
                                        .get("clientRequestId")
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    let attempt = {
                                        let mut guard = seen.lock().unwrap();
                                        guard.push(key);
                                        guard.len()
                                    };
                                    if attempt == 1 {
                                        tokio::time::sleep(Duration::from_millis(500)).await;
                                        json!({"ok": true})
                                    } else {
                                        json!({"structuredContent": {"ok": true, "threadId": "th-retry-ok", "link": "t3://thread/th-retry-ok"}})
                                    }
                                }
                                "t3_thread_list" | "t3_thread_search" => {
                                    json!({"structuredContent": {"threads": []}})
                                }
                                _ => json!({"ok": true}),
                            }
                        }
                        _ => json!({}),
                    };
                    (
                        [("mcp-session-id", "test-session")],
                        Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})),
                    )
                }
            }),
        );
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });

        let req = T3PromptRequest {
            goal: "Add metric".into(),
            thread_id: None,
            send_mode: None,
            project_path: None,
            context: None,
            files: vec![],
            workspace_strategy: None,
            environment_id: None,
            model: None,
            title: Some("Add metric".into()), ..Default::default()
        };

        // Case 1: clientRequestId supported -> retries once with the EXACT same key.
        let cfg_idem = T3CodeConfig {
            endpoint: endpoint.clone(),
            cached_tools: vec![
                "t3_thread_launch".into(),
                "t3_thread_list".into(),
                "t3_thread_search".into(),
            ],
            idempotent_tools: vec!["t3_thread_launch".into()],
            ..Default::default()
        };
        let req1 = req.clone();
        let res1 = tokio::task::spawn_blocking(move || {
            dispatch_prompt_with_config(
                &cfg_idem,
                &req1,
                None,
                Duration::from_millis(120),
                2,
                Duration::from_millis(10),
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(res1.thread_id.as_deref(), Some("th-retry-ok"));
        {
            let keys = seen_keys.lock().unwrap();
            assert_eq!(keys.len(), 2);
            assert!(keys[0].is_some());
            assert_eq!(keys[0], keys[1], "retry must reuse the exact same clientRequestId");
        }

        // Case 2: clientRequestId NOT supported -> does NOT retry; returns unconfirmed error.
        seen_keys.lock().unwrap().clear();
        let cfg_no_idem = T3CodeConfig {
            endpoint,
            cached_tools: vec![
                "t3_thread_launch".into(),
                "t3_thread_list".into(),
                "t3_thread_search".into(),
            ],
            idempotent_tools: vec![],
            ..Default::default()
        };
        let err = tokio::task::spawn_blocking(move || {
            dispatch_prompt_with_config(
                &cfg_no_idem,
                &req,
                None,
                Duration::from_millis(120),
                2,
                Duration::from_millis(10),
            )
        })
        .await
        .unwrap()
        .unwrap_err();
        handle.abort();

        assert!(format!("{err:#}").to_ascii_lowercase().contains("unconfirmed"));
        assert_eq!(seen_keys.lock().unwrap().len(), 1, "must not retry launch without clientRequestId");
    }

    #[tokio::test]
    async fn project_matching_path_exact_partial_ambiguous_and_recent_default() {
        use axum::{Json, Router, routing::post};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route(
            "/mcp",
            post(|Json(body): Json<Value>| async move {
                let method = body["method"].as_str().unwrap_or("");
                let result = match method {
                    "initialize" => json!({"protocolVersion": "2025-06-18"}),
                    "notifications/initialized" => json!({}),
                    "tools/call" => match body["params"]["name"].as_str().unwrap_or("") {
                        "t3_project_list" => json!({"structuredContent": {"projects": [
                            {"id": "p-tm", "title": "Taskmaster Desktop", "workspaceRoot": "/home/user/Taskmaster"},
                            {"id": "p-web", "name": "web-app", "workspaceRoot": "/home/user/web-app"},
                            {"id": "p-mob", "name": "mobile-app", "workspaceRoot": "/home/user/mobile-app"}
                        ]}}),
                        "t3_thread_list" => json!({"structuredContent": {"threads": [
                            {"id": "th-recent", "projectId": "p-mob", "title": "Recent", "status": "idle"}
                        ]}}),
                        _ => json!({}),
                    },
                    _ => json!({}),
                };
                (
                    [("mcp-session-id", "s1")],
                    Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})),
                )
            }),
        );
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cfg = T3CodeConfig { endpoint, ..Default::default() };

        tokio::task::spawn_blocking(move || {
            // 1. Exact path
            assert_eq!(resolve_t3_project_id_with_config(&cfg, "/home/user/Taskmaster/", None).unwrap(), "p-tm");
            // 2. Exact name
            assert_eq!(resolve_t3_project_id_with_config(&cfg, "taskmaster desktop", None).unwrap(), "p-tm");
            // 3. Unique partial name
            assert_eq!(resolve_t3_project_id_with_config(&cfg, "mobile", None).unwrap(), "p-mob");
            // 4. Ambiguous partial name returns candidate names
            let ambig = resolve_t3_project_id_with_config(&cfg, "app", None).unwrap_err().to_string();
            assert!(ambig.contains("web-app") && ambig.contains("mobile-app"), "got: {ambig}");
            assert_eq!(resolve_t3_project_id_with_config(&cfg, "p-web", None).unwrap(), "p-web");
            // The approval card names the place the launch will really use.
            let target = target_project_with_config(&cfg, None, None, None).unwrap();
            assert_eq!((target.id.as_str(), target.name.as_str()), ("p-mob", "mobile-app"));
            // 5. Most recently used project when none named
            assert_eq!(resolve_most_recent_t3_project_id(&cfg, None).as_deref(), Some("p-mob"));
        })
        .await
        .unwrap();
        handle.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_reads_a_thread_the_way_t3_code_sends_it() {
        use axum::{Json, Router, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route(
            "/mcp",
            post(|Json(body): Json<Value>| async move {
                let result = if body["method"] == "tools/call" {
                    // The thread id spells out the case: status, open requests, background work.
                    let id = body["params"]["arguments"]["threadId"].as_str().unwrap_or("").to_string();
                    let part: Vec<&str> = id.split('/').collect();
                    let tasks = if part[2] == "busy" { json!([{ "id": "t1" }]) } else { json!([]) };
                    let reply = json!({
                        "thread": {
                            "threadId": id, "title": "Fix login", "status": part[0],
                            "link": "[Fix login](t3-thread://local/th-1)",
                            "pendingRequestCount": part[1].parse::<u64>().unwrap(),
                            "blockedOnThreadWait": false, "pendingBackgroundTasks": tasks
                        },
                        "items": [
                            { "type": "assistant_message", "text": "Looking." },
                            { "type": "assistant_message", "text": "Fixed and tested." },
                            { "type": "user_message", "text": "thanks" }
                        ]
                    });
                    json!({ "content": [{ "type": "text", "text": reply.to_string() }] })
                } else {
                    json!({ "protocolVersion": "2025-06-18" })
                };
                ([("mcp-session-id", "s1")], Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cfg = T3CodeConfig { endpoint, ..Default::default() };
        tokio::task::spawn_blocking(move || {
            use crate::waits::ProbeResult as P;
            let probe = |id: &str| probe_thread_with_config(&cfg, id, None);
            match probe("completed/0/free") {
                P::Finished { last_message, link, .. } => {
                    assert_eq!(last_message.as_deref(), Some("Fixed and tested."));
                    assert_eq!(link.as_deref(), Some("t3-thread://local/th-1"));
                }
                other => panic!("{other:?}"),
            }
            assert!(matches!(probe("completed/0/busy"), P::Running { .. }), "background work means it carries on");
            assert!(matches!(probe("waiting/1/free"), P::NeedsYou { .. }));
            assert!(matches!(probe("running/2/free"), P::NeedsYou { .. }));
            assert!(matches!(probe("waiting/0/free"), P::Running { .. }));
            assert!(matches!(probe("interrupted/0/free"), P::Failed { .. }));
            assert!(matches!(probe("queued/0/free"), P::Running { .. }));
        })
        .await
        .unwrap();
    }

    #[test]
    fn thread_list_formats_markdown_links_without_bare_urls() {
        let line = format_thread_markdown_line(
            "Fix [OAuth] flow",
            "completed",
            Some("https://t3.example.com/threads/very-long-url-id-1234567890"),
        );
        assert_eq!(
            line,
            "- [Fix  OAuth  flow](https://t3.example.com/threads/very-long-url-id-1234567890) — done"
        );
        assert!(!line.contains(" · https://"), "must format as markdown link, not bare URL");
        assert!(wants_app_open("open T3 Code"));
        assert!(!wants_app_open("list t3 threads"));
    }

    #[tokio::test]
    async fn actionable_errors_separate_not_running_unauthorized_and_timeout() {
        use axum::{Router, http::StatusCode, routing::post};

        // 1. Unauthorized (401)
        let l401 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ep401 = format!("http://{}/mcp", l401.local_addr().unwrap());
        let h401 = tokio::spawn(async move {
            let app = Router::new().route("/mcp", post(|| async { StatusCode::UNAUTHORIZED }));
            axum::serve(l401, app).await.unwrap();
        });

        // 2. Timeout
        let lto = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let epto = format!("http://{}/mcp", lto.local_addr().unwrap());
        let hto = tokio::spawn(async move {
            let app = Router::new().route(
                "/mcp",
                post(|| async {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    StatusCode::OK
                }),
            );
            axum::serve(lto, app).await.unwrap();
        });

        // 3. Not running (closed ephemeral port)
        let lclosed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let epclosed = format!("http://{}/mcp", lclosed.local_addr().unwrap());
        drop(lclosed);

        tokio::task::spawn_blocking(move || {
            let e1 = call_with_config_timeout(
                &T3CodeConfig { endpoint: ep401, ..Default::default() },
                "t3_thread_list",
                json!({}),
                Duration::from_secs(2),
            )
            .unwrap_err();
            assert_eq!(classify_error(&e1), T3ErrorKind::NotAuthorized);

            let e2 = call_with_config_timeout(
                &T3CodeConfig { endpoint: epto, ..Default::default() },
                "t3_thread_list",
                json!({}),
                Duration::from_millis(100),
            )
            .unwrap_err();
            assert_eq!(classify_error(&e2), T3ErrorKind::TimedOut);

            let e3 = call_with_config_timeout(
                &T3CodeConfig { endpoint: epclosed, ..Default::default() },
                "t3_thread_list",
                json!({}),
                Duration::from_secs(2),
            )
            .unwrap_err();
            assert_eq!(classify_error(&e3), T3ErrorKind::NotRunning);
        })
        .await
        .unwrap();

        h401.abort();
        hto.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn session_is_reused_and_keyed_by_endpoint_and_authorization() {
        use axum::{Json, Router, http::HeaderMap, routing::post};
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let inits = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let (inits_s, calls_s) = (Arc::clone(&inits), Arc::clone(&calls));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let (inits, calls) = (Arc::clone(&inits_s), Arc::clone(&calls_s));
            async move {
                let method = body["method"].as_str().unwrap_or("");
                let sid = match method {
                    "initialize" => {
                        let n = inits.fetch_add(1, Ordering::SeqCst) + 1;
                        format!("sess-{n}")
                    }
                    "tools/call" => {
                        calls.fetch_add(1, Ordering::SeqCst);
                        headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
                    }
                    _ => headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or("").to_string(),
                };
                let result = match method {
                    "initialize" => json!({ "protocolVersion": "2025-06-18" }),
                    "notifications/initialized" => json!({}),
                    "tools/call" => json!({ "sid": sid }),
                    _ => json!({}),
                };
                ([("mcp-session-id", sid)], Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })))
            }
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });

        let cfg_a = T3CodeConfig {
            endpoint: endpoint.clone(),
            authorization: Some("Bearer tok-1".into()),
            ..Default::default()
        };
        let cfg_b = T3CodeConfig {
            endpoint,
            authorization: Some("Bearer tok-2".into()),
            ..Default::default()
        };

        tokio::task::spawn_blocking(move || {
            for _ in 0..3 {
                let res = call_with_config(&cfg_a, "t3_thread_list", json!({})).unwrap();
                assert_eq!(res["sid"], "sess-1");
            }
            assert_eq!(inits.load(Ordering::SeqCst), 1);
            assert_eq!(calls.load(Ordering::SeqCst), 3);

            // Different authorization for the same endpoint must not reuse sess-1 and drops it.
            let res_b = call_with_config(&cfg_b, "t3_thread_list", json!({})).unwrap();
            assert_eq!(res_b["sid"], "sess-2");
            assert_eq!(inits.load(Ordering::SeqCst), 2);

            // Going back to tok-1 re-initializes because tok-2 replaced that endpoint's entry.
            let res_a2 = call_with_config(&cfg_a, "t3_thread_list", json!({})).unwrap();
            assert_eq!(res_a2["sid"], "sess-3");
            assert_eq!(inits.load(Ordering::SeqCst), 3);
        })
        .await
        .unwrap();
        handle.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lost_session_reinitializes_and_resends_once() {
        use axum::{Json, Router, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::post};
        use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};

        let valid_sid: Arc<Mutex<String>> = Arc::new(Mutex::new("sess-1".into()));
        let reject_status: Arc<Mutex<StatusCode>> = Arc::new(Mutex::new(StatusCode::NOT_FOUND));
        let inits = Arc::new(AtomicUsize::new(0));
        let tool_attempts = Arc::new(AtomicUsize::new(0));

        let (sid_s, rej_s, inits_s, attempts_s) = (
            Arc::clone(&valid_sid),
            Arc::clone(&reject_status),
            Arc::clone(&inits),
            Arc::clone(&tool_attempts),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let (valid_sid, reject_status, inits, attempts) = (
                Arc::clone(&sid_s),
                Arc::clone(&rej_s),
                Arc::clone(&inits_s),
                Arc::clone(&attempts_s),
            );
            async move {
                let method = body["method"].as_str().unwrap_or("");
                match method {
                    "initialize" => {
                        let n = inits.fetch_add(1, Ordering::SeqCst) + 1;
                        let sid = format!("sess-{n}");
                        *valid_sid.lock().unwrap() = sid.clone();
                        (
                            StatusCode::OK,
                            [("mcp-session-id", sid)],
                            Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": { "protocolVersion": "2025-06-18" } })),
                        ).into_response()
                    }
                    "notifications/initialized" => {
                        (
                            StatusCode::OK,
                            Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": {} })),
                        ).into_response()
                    }
                    "tools/call" => {
                        attempts.fetch_add(1, Ordering::SeqCst);
                        let got = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or("");
                        let expected = valid_sid.lock().unwrap().clone();
                        if got != expected {
                            return (*reject_status.lock().unwrap()).into_response();
                        }
                        (
                            StatusCode::OK,
                            [("mcp-session-id", expected)],
                            Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": { "ok": true, "sid": got } })),
                        ).into_response()
                    }
                    _ => StatusCode::BAD_REQUEST.into_response(),
                }
            }
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cfg = T3CodeConfig { endpoint, ..Default::default() };

        tokio::task::spawn_blocking(move || {
            // 1. Initial call creates sess-1.
            let r1 = call_with_config(&cfg, "t3_thread_list", json!({})).unwrap();
            assert_eq!(r1["sid"], "sess-1");
            assert_eq!(inits.load(Ordering::SeqCst), 1);

            // 2. Server forgets sess-1 and returns 404 -> one re-init + one resend -> succeeds on sess-2.
            *valid_sid.lock().unwrap() = "gone".into();
            *reject_status.lock().unwrap() = StatusCode::NOT_FOUND;
            let r2 = call_with_config(&cfg, "t3_thread_list", json!({})).unwrap();
            assert_eq!(r2["sid"], "sess-2");
            assert_eq!(inits.load(Ordering::SeqCst), 2);
            assert_eq!(tool_attempts.load(Ordering::SeqCst), 3);

            // 3. Server forgets sess-2 and returns 400 -> one re-init + one resend -> succeeds on sess-3.
            *valid_sid.lock().unwrap() = "gone".into();
            *reject_status.lock().unwrap() = StatusCode::BAD_REQUEST;
            let r3 = call_with_config(&cfg, "t3_thread_list", json!({})).unwrap();
            assert_eq!(r3["sid"], "sess-3");
            assert_eq!(inits.load(Ordering::SeqCst), 3);
            assert_eq!(tool_attempts.load(Ordering::SeqCst), 5);
        })
        .await
        .unwrap();
        handle.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_threads_calling_at_once_do_not_block_each_other() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let inits = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let both_arrived = Arc::new(tokio::sync::Notify::new());

        let (inits_s, in_flight_s, max_s, notify_s) = (
            Arc::clone(&inits),
            Arc::clone(&in_flight),
            Arc::clone(&max_in_flight),
            Arc::clone(&both_arrived),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |Json(body): Json<Value>| {
            let (inits, in_flight, max_in_flight, notify) = (
                Arc::clone(&inits_s),
                Arc::clone(&in_flight_s),
                Arc::clone(&max_s),
                Arc::clone(&notify_s),
            );
            async move {
                let method = body["method"].as_str().unwrap_or("");
                let result = match method {
                    "initialize" => {
                        inits.fetch_add(1, Ordering::SeqCst);
                        json!({ "protocolVersion": "2025-06-18" })
                    }
                    "notifications/initialized" => json!({}),
                    "tools/call" => {
                        let name = body["params"]["name"].as_str().unwrap_or("");
                        if name == "parallel_call" {
                            let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                            max_in_flight.fetch_max(cur, Ordering::SeqCst);
                            if cur >= 2 {
                                notify.notify_waiters();
                            } else {
                                let _ = tokio::time::timeout(Duration::from_secs(2), notify.notified()).await;
                            }
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                        }
                        json!({ "ok": true, "who": body["params"]["arguments"]["who"] })
                    }
                    _ => json!({}),
                };
                ([("mcp-session-id", "shared-sess")], Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })))
            }
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cfg = T3CodeConfig { endpoint, ..Default::default() };

        tokio::task::spawn_blocking(move || {
            // Warm up session once.
            call_with_config(&cfg, "warmup", json!({})).unwrap();
            assert_eq!(inits.load(Ordering::SeqCst), 1);

            let (c1, c2) = (cfg.clone(), cfg.clone());
            let t1 = std::thread::spawn(move || call_with_config(&c1, "parallel_call", json!({ "who": 1 })));
            let t2 = std::thread::spawn(move || call_with_config(&c2, "parallel_call", json!({ "who": 2 })));
            assert_eq!(t1.join().unwrap().unwrap()["who"], 1);
            assert_eq!(t2.join().unwrap().unwrap()["who"], 2);
            assert_eq!(max_in_flight.load(Ordering::SeqCst), 2, "both requests must overlap on the server");
            assert_eq!(inits.load(Ordering::SeqCst), 1, "both threads reuse the same session");
        })
        .await
        .unwrap();
        handle.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timeout_never_resends_mutating_call() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};

        let inits = Arc::new(AtomicUsize::new(0));
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let (inits_s, received_s) = (Arc::clone(&inits), Arc::clone(&received));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = Router::new().route("/mcp", post(move |Json(body): Json<Value>| {
            let (inits, received) = (Arc::clone(&inits_s), Arc::clone(&received_s));
            async move {
                let method = body["method"].as_str().unwrap_or("");
                let result = match method {
                    "initialize" => {
                        inits.fetch_add(1, Ordering::SeqCst);
                        json!({ "protocolVersion": "2025-06-18" })
                    }
                    "notifications/initialized" => json!({}),
                    "tools/call" => {
                        let name = body["params"]["name"].as_str().unwrap_or("").to_string();
                        if name != "t3_thread_list" {
                            received.lock().unwrap().push(name);
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                        json!({ "ok": true })
                    }
                    _ => json!({}),
                };
                ([("mcp-session-id", "sess-mut")], Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })))
            }
        }));
        let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let cfg = T3CodeConfig { endpoint, ..Default::default() };

        tokio::task::spawn_blocking(move || {
            // Establish cached session first.
            call_with_config(&cfg, "t3_thread_list", json!({})).unwrap();
            assert_eq!(inits.load(Ordering::SeqCst), 1);

            for (tool, args) in [
                ("t3_thread_send", json!({ "threadId": "th-1", "message": "hi" })),
                ("t3_thread_launch", json!({ "title": "t", "message": "hi" })),
                ("t3_pending_request", json!({ "action": "respond", "threadId": "th-1", "requestId": "r-1", "answers": {} })),
                ("t3_thread_interrupt", json!({ "threadId": "th-1" })),
            ] {
                let err = call_with_config_timeout(&cfg, tool, args, Duration::from_millis(60)).unwrap_err();
                assert_eq!(classify_error(&err), T3ErrorKind::TimedOut, "{tool}: {err:#}");
            }
            assert_eq!(
                *received.lock().unwrap(),
                vec!["t3_thread_send", "t3_thread_launch", "t3_pending_request", "t3_thread_interrupt"],
                "each timed-out mutating call must be delivered at most once"
            );
            assert_eq!(inits.load(Ordering::SeqCst), 1, "timeouts must not trigger re-initialize");
        })
        .await
        .unwrap();
        handle.abort();
    }
}
