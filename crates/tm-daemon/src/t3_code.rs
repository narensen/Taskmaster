//! First-class T3 Code MCP connector & coding-handoff integration for Taskmaster.
//!
//! Lets Taskmaster bots (from desktop Web, Voice, or the Mobile app) discover a local
//! or remote T3 Code instance, craft structured engineering prompts, launch coding
//! threads via T3 Code's Streamable HTTP MCP endpoint (`http://127.0.0.1:3773/mcp`),
//! read thread progress, and list linked remote environments (e.g. Oracle / VMware).

pub mod oauth;

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

const DEFAULT_T3_MCP_ENDPOINT: &str = "http://127.0.0.1:3773/mcp";
pub const T3_CONNECTOR_VERSION: &str = env!("CARGO_PKG_VERSION");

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<u64>,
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

#[derive(Debug, Clone, Deserialize)]
pub struct T3PromptRequest {
    pub goal: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub send_mode: Option<String>,
    #[serde(default)]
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

    let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(6)).build();
    let (session, init) = initialize(&agent, &cfg)?;
    let (_, list) = rpc(&agent, &cfg, Some(&session), 2, "tools/list", json!({}))?;
    cfg.protocol_version = Some(session.version);
    cfg.mcp_server_version = init["serverInfo"]["version"].as_str().map(str::to_owned);
    cfg.cached_tools = list["tools"].as_array().context("Missing T3 Code tool list")?
        .iter().filter_map(|t| t["name"].as_str().map(str::to_owned)).collect();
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
    if let Some(proj) = req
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
    lines.push(
        "\nExpectations:\n- Inspect the existing code before editing.\n- Keep changes minimal, clean, and well-tested.\n- Run typecheck/lint/tests for what you changed and summarize the diff."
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

struct Session {
    id: Option<String>,
    version: String,
}

fn transport_error(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(401, _) => anyhow::anyhow!("T3 Code rejected the MCP credential. Reconnect in Devices → T3 Code MCP."),
        ureq::Error::Status(403, _) => anyhow::anyhow!("T3 Code denied access. Check the MCP permissions in T3 Code."),
        _ => anyhow::anyhow!("T3 Code request failed. Check the endpoint and connection."),
    }
}

fn request(agent: &ureq::Agent, cfg: &T3CodeConfig, session: Option<&Session>) -> ureq::Request {
    let mut req = agent.post(&cfg.endpoint)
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

fn rpc(agent: &ureq::Agent, cfg: &T3CodeConfig, session: Option<&Session>, id: u32, method: &str, params: Value)
    -> Result<(Option<String>, Value)>
{
    let response = request(agent, cfg, session).send_json(json!({
        "jsonrpc": "2.0", "id": id, "method": method, "params": params
    })).map_err(transport_error)?;
    if !(200..300).contains(&response.status()) { bail!("Unexpected MCP redirect."); }
    let next = response.header("mcp-session-id").map(str::to_owned);
    let mut val = parse_mcp_http_response(&response.into_string()?)?;
    if val["jsonrpc"] != "2.0" || val["id"] != id || !val["result"].is_object() || val.get("error").is_some() {
        bail!("T3 Code returned an invalid or failed MCP response.");
    }
    Ok((next, val["result"].take()))
}

fn initialize(agent: &ureq::Agent, cfg: &T3CodeConfig) -> Result<(Session, Value)> {
    let (sid, init) = rpc(agent, cfg, None, 1, "initialize", json!({
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "taskmaster", "version": T3_CONNECTOR_VERSION }
    }))?;
    let version = init["protocolVersion"].as_str().unwrap_or_default();
    if !matches!(version, "2025-03-26" | "2025-06-18" | "2025-11-25") {
        bail!("Unsupported MCP protocol version.");
    }
    let session = Session { id: sid, version: version.into() };
    let response = request(agent, cfg, Some(&session)).send_json(json!({
        "jsonrpc": "2.0", "method": "notifications/initialized"
    })).map_err(|_| anyhow::anyhow!("Could not finish MCP initialization."))?;
    if !(200..300).contains(&response.status()) { bail!("Unexpected MCP redirect."); }
    Ok((session, init))
}

pub fn call_t3_mcp_tool(tool_name: &str, arguments: Value) -> Result<Value> {
    call_with_config(&load_config(), tool_name, arguments)
}

fn call_with_config(cfg: &T3CodeConfig, name: &str, arguments: Value) -> Result<Value> {
    parse_host_port(&cfg.endpoint).context("Invalid MCP endpoint")?;
    let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(20)).build();
    let (session, _) = initialize(&agent, cfg)?;
    let (_, result) = rpc(&agent, cfg, Some(&session), 2, "tools/call", json!({ "name": name, "arguments": arguments }))?;
    if result["isError"] == true || result["ok"] == false { bail!("T3 Code rejected the requested tool call."); }
    Ok(result)
}

/// Look up T3 Code's `projectId` for a local repo path via `t3_project_list`.
fn resolve_t3_project_id(project_path: &str, environment_id: Option<&str>) -> Result<String> {
    let target = project_path.trim().trim_end_matches('/');
    if target.is_empty() {
        bail!("Select a T3 Code project.");
    }
    let mut args = json!({ "limit": 50 });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    let raw = read_tool("t3_project_list", args)?;
    let text_blob = raw
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let inner = raw.get("structuredContent").or(text_blob.as_ref()).unwrap_or(&raw);
    let list = inner
        .get("projects")
        .or_else(|| inner.get("items"))
        .and_then(Value::as_array).context("Missing T3 Code project list.")?;
    let target_name = Path::new(target)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut matches = Vec::new();
    for item in list {
        let id = item
            .get("id")
            .or_else(|| item.get("projectId"))
            .and_then(Value::as_str);
        let p = item
            .get("workspaceRoot")
            .or_else(|| item.get("cwd"))
            .or_else(|| item.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/');
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        if let Some(id) = id {
            if p == target { return Ok(id.to_string()); }
            if p.is_empty() && !target_name.is_empty() && name.eq_ignore_ascii_case(target_name) {
                matches.push(id);
            }
        }
    }
    match matches.as_slice() {
        [id] => Ok(id.to_string()),
        _ => bail!("Could not match the selected project in T3 Code. Check the project and environment."),
    }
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

/// Dispatch once. Never change the clipboard or replay an uncertain delivery.
pub fn dispatch_prompt(req: &T3PromptRequest, default_project: Option<&Path>) -> Result<T3PromptResult> {
    let goal = req.goal.trim();
    if goal.is_empty() {
        bail!("`goal` is required for t3_code_prompt");
    }
    let crafted_prompt = craft_t3_prompt(req, default_project);
    let cfg = sync_if_version_changed()?;

    if is_mcp_reachable() {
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
            if let Some(env_id) = req.environment_id.as_deref().filter(|s| !s.trim().is_empty()) {
                send_args["environmentId"] = json!(env_id);
            }
            let mcp_res = dispatch_once(&cfg, "t3_thread_send", send_args);
            match mcp_res {
                Ok(raw) if !raw.get("isError").and_then(Value::as_bool).unwrap_or(false) => {
                    let text_blob = raw
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .and_then(|s| serde_json::from_str::<Value>(s).ok());
                    let inner = raw.get("structuredContent").or(text_blob.as_ref()).unwrap_or(&raw);
                    if inner["ok"] == false { bail!("T3 Code declined the coding request."); }
                    let link = inner.get("link").and_then(Value::as_str).map(str::to_string);
                    return Ok(T3PromptResult {
                        ok: true,
                        mode: "mcp_send".to_string(),
                        crafted_prompt,
                        thread_id: Some(tid.to_string()),
                        link,
                        raw: Some(raw),
                        note: None,
                    });
                }
                Ok(_) => bail!("T3 Code rejected the thread update."),
                Err(e) => return Err(e.context("Delivery unconfirmed. Check the thread before resending.")),
            }
        }

        let mut launch_args = json!({
            "title": derive_thread_title(req),
            "message": crafted_prompt,
        });
        let target_proj = req
            .project_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_project.and_then(|p| p.to_str()));
        if let Some(proj) = target_proj {
            let pid = resolve_t3_project_id(proj, req.environment_id.as_deref())?;
            launch_args["projectId"] = json!(pid);
        }
        if let Some(ws) = req.workspace_strategy.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            launch_args["workspaceStrategy"] = json!({ "type": ws });
        }
        if let Some(env_id) = req.environment_id.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["environmentId"] = json!(env_id);
        }
        if let Some(model) = req.model.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["modelSelection"] = json!({ "model": model });
        }

        let mcp_res = dispatch_once(&cfg, "t3_thread_launch", launch_args);
        match mcp_res {
            Ok(raw) => {
                let is_err = raw.get("isError").and_then(Value::as_bool).unwrap_or(false);
                if !is_err {
                    let text_blob = raw
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .and_then(|s| serde_json::from_str::<Value>(s).ok());
                    let inner = raw.get("structuredContent").or(text_blob.as_ref()).unwrap_or(&raw);
                    if inner["ok"] == false { bail!("T3 Code declined the coding request."); }
                    let thread_id = inner
                        .get("threadId")
                        .or_else(|| inner.get("thread_id"))
                        .or_else(|| inner.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if thread_id.as_deref().is_none_or(|id| id.trim().is_empty()) { bail!("Launch unconfirmed. Check T3 Code before retrying."); }
                    let link = inner
                        .get("link")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    return Ok(T3PromptResult {
                        ok: true,
                        mode: "mcp".to_string(),
                        crafted_prompt,
                        thread_id,
                        link,
                        raw: Some(raw),
                        note: None,
                    });
                }
            }
            Err(e) => return Err(e.context("Launch unconfirmed. Check T3 Code before retrying.")),
        }
    }
    bail!("T3 Code is unavailable. Check the app and connection in Devices.")
}

// A transport failure may arrive after the server accepted the message.
fn dispatch_once(cfg: &T3CodeConfig, name: &str, args: Value) -> Result<Value> {
    if cfg.cached_tools.iter().any(|t| t == name) {
        call_with_config(cfg, name, args)
    } else if cfg.cached_tools.iter().any(|t| t == "tool_call") {
        call_with_config(cfg, "tool_call", json!({ "name": name, "arguments": args }))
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

    let text_blob = raw
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let inner = raw.get("structuredContent").or(text_blob.as_ref()).unwrap_or(&raw);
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
            let link = it.get("link").and_then(Value::as_str).map(str::to_string);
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
    let cfg = load_config();
    if cfg.cached_tools.iter().any(|n| n == "tool_call") && !cfg.cached_tools.iter().any(|n| n == name) {
        call_with_config(&cfg, "tool_call", json!({ "name": name, "arguments": args }))
    } else {
        call_with_config(&cfg, name, args)
    }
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

/// A short, explicit request can be answered with a single read-only MCP call.
/// Leave compound instructions to the bot so their additional intent is preserved.
pub fn wants_workspace(task: &str) -> bool {
    let words = task.trim().trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words.strip_prefix("can you ").or_else(|| words.strip_prefix("could you ")).unwrap_or(&words);
    let words = words.strip_prefix("please ").unwrap_or(words);
    let words = words.strip_suffix(" please").unwrap_or(words);
    matches!(words, "open t3" | "open t3 code" | "open t3code" | "open t3 mcp" |
        "open t3 code mcp" | "open t3 via mcp" | "open t3 through mcp" |
        "show my five most recent t3 code threads and their status" |
        "show t3 threads" | "list t3 threads" | "show my t3 threads" | "open t3 threads")
}

pub fn workspace_reply() -> Result<String> {
    let result = list_threads(None, None, 5, None)?;
    let threads = result["threads"].as_array().context("Missing T3 Code threads.")?;
    if threads.is_empty() {
        return Ok("Connected to T3 Code over MCP. No recent threads were returned.".into());
    }
    let mut reply = String::from("Recent T3 Code threads · MCP\n");
    for thread in threads.iter().take(5) {
        let title = thread["title"].as_str().unwrap_or_default().replace(['\n','\r'], " ");
        let status = thread["status"].as_str().unwrap_or_default();
        reply.push_str(&format!("\n- {title} · {status}"));
        if let Some(link) = thread["link"].as_str().filter(|link| link.starts_with("https://") || link.starts_with("t3://")) {
            reply.push_str(&format!(" · {link}"));
        }
    }
    Ok(reply)
}

/// Built-in MCP toolset giving Taskmaster Bots native T3 Code discovery, prompt crafting,
/// thread launching, and remote environment (Oracle/VMware) listing.
pub struct T3CodeTools {
    default_project: PathBuf,
}

impl T3CodeTools {
    pub fn new(default_project: PathBuf) -> Self {
        Self { default_project }
    }
}

#[async_trait::async_trait]
impl Extension for T3CodeTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if grant.page != "main" {
            return Vec::new();
        }
        vec![
            json!({
                "name": "t3_code_status",
                "description": "Check whether T3 Code is installed and its local MCP server is reachable, and list local git repositories.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "t3_code_threads",
                "description": "List or search previous T3 Code threads so you can inspect prior work or select an existing thread to continue via `t3_code_prompt(thread_id=...)`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Optional search query to find matching previous threads" },
                        "project_path": { "type": "string", "description": "Optional repo path to filter threads by project" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Max threads to return (default 15)" },
                        "environment_id": { "type": "string", "description": "Optional remote environment ID" }
                    }
                }
            }),
            json!({
                "name": "t3_code_prompt",
                "description": "Craft a clean engineering prompt and either continue a selected previous T3 Code thread (when `thread_id` is passed via `t3_thread_send`) OR launch a new coding thread (`t3_thread_launch`). Works from desktop, voice, and phone.",
                "inputSchema": {
                    "type": "object",
                    "required": ["goal"],
                    "properties": {
                        "goal": { "type": "string", "description": "Clear coding task, follow-up, or bug fix for T3 Code" },
                        "thread_id": { "type": "string", "description": "Optional existing T3 Code thread ID (from `t3_code_threads`) to continue working inside that selected thread" },
                        "send_mode": { "type": "string", "enum": ["auto", "queue", "steer", "restart"], "description": "How to deliver into an existing thread when `thread_id` is set (default `auto`)" },
                        "project_path": { "type": "string", "description": "Absolute path to the target git repo (defaults to active project)" },
                        "context": { "type": "string", "description": "Extra background, constraints, or user requirements" },
                        "files": { "type": "array", "items": { "type": "string" }, "description": "Optional list of relevant file paths" },
                        "workspace_strategy": { "type": "string", "description": "Optional T3 Code workspace strategy (e.g. worktree)" },
                        "environment_id": { "type": "string", "description": "Optional linked remote environment ID (e.g. Oracle/VMware host)" },
                        "model": { "type": "string", "description": "Optional model override for the T3 Code thread" },
                        "title": { "type": "string", "description": "Optional short title for a new T3 Code thread" }
                    }
                }
            }),
            json!({
                "name": "t3_code_read",
                "description": "Read the latest status and messages of a T3 Code thread by thread_id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["thread_id"],
                    "properties": {
                        "thread_id": { "type": "string", "description": "T3 Code thread ID" },
                        "environment_id": { "type": "string", "description": "Optional remote environment ID" }
                    }
                }
            }),
            json!({
                "name": "t3_code_environments",
                "description": "List linked T3 Code environments (local machine and remote Oracle/VMware/VPS hosts).",
                "inputSchema": { "type": "object", "properties": {} }
            }),
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if grant.page != "main" { return None; }
        let stripped = tm_dictionary::strip_dict_prefix(name);
        let default_project = self.default_project.clone();
        let args_owned = args.clone();
        let res: Result<Value> = match stripped {
            "t3_code_status" => tokio::task::spawn_blocking(move || {
                sync_mcp_capabilities()?;
                Ok(serde_json::to_value(status(Some(&default_project)))?)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))),
            "t3_code_threads" => tokio::task::spawn_blocking(move || {
                let query = args_owned.get("query").and_then(Value::as_str);
                let proj = args_owned.get("project_path").and_then(Value::as_str);
                let lim = args_owned.get("limit").and_then(Value::as_u64).unwrap_or(15) as u32;
                let env_id = args_owned.get("environment_id").and_then(Value::as_str);
                list_threads(proj, query, lim, env_id)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))),
            "t3_code_prompt" => tokio::task::spawn_blocking(move || {
                let req: T3PromptRequest = serde_json::from_value(args_owned)
                    .context("invalid arguments for t3_code_prompt")?;
                let out = dispatch_prompt(&req, Some(&default_project))?;
                Ok(serde_json::to_value(out)?)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))),
            "t3_code_read" => tokio::task::spawn_blocking(move || {
                let tid = args_owned
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("`thread_id` is required")?;
                let env_id = args_owned.get("environment_id").and_then(Value::as_str);
                read_thread(tid, env_id)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))),
            "t3_code_environments" => tokio::task::spawn_blocking(list_environments)
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))),
            _ => return None,
        };
        Some(match res {
            Ok(val) => json!({
                "content": [{ "type": "text", "text": val.to_string() }]
            }),
            Err(err) => json!({
                "isError": true,
                "content": [{ "type": "text", "text": format!("{err:#}") }]
            }),
        })
    }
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
            title: None,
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
}
