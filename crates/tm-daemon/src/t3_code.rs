//! First-class T3 Code MCP connector & coding-handoff integration for Taskmaster.
//!
//! Lets Taskmaster bots (from desktop Web, Voice, or the Mobile app) discover a local
//! or remote T3 Code instance, craft structured engineering prompts, launch coding
//! threads via T3 Code's Streamable HTTP MCP endpoint (`http://127.0.0.1:3773/mcp`),
//! read thread progress, and list linked remote environments (e.g. Oracle / VMware).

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
    if cfg.authorization.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Ok(env_auth) = std::env::var("T3_ACP_MCP_AUTHORIZATION")
        && !env_auth.trim().is_empty()
    {
        cfg.authorization = Some(env_auth.trim().to_string());
    }
    cfg
}

pub fn save_config(endpoint: Option<&str>, authorization: Option<&str>) -> Result<T3CodeStatus> {
    let mut cfg = load_config();
    if let Some(ep) = endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.endpoint = ep.to_string();
    }
    if let Some(auth) = authorization.map(str::trim) {
        if auth.is_empty() {
            cfg.authorization = None;
        } else if auth.to_ascii_lowercase().starts_with("bearer ") {
            cfg.authorization = Some(auth.to_string());
        } else {
            cfg.authorization = Some(format!("Bearer {auth}"));
        }
    }
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    persist_config(&cfg)?;
    let _ = sync_mcp_capabilities();
    Ok(status(None))
}

fn persist_config(cfg: &T3CodeConfig) -> Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(cfg)?;
    std::fs::write(&path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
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

fn parse_host_port(url: &str) -> Option<(String, u16)> {
    let stripped = url
        .trim()
        .strip_prefix("http://")
        .or_else(|| url.trim().strip_prefix("https://"))
        .unwrap_or(url.trim());
    let authority = stripped.split('/').next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str.parse::<u16>().ok()?;
        Some((host.to_string(), port))
    } else {
        Some((authority.to_string(), 3773))
    }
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
    let mut cfg = load_config();
    let live_app_version = detect_t3_app_version();
    cfg.connector_version = Some(T3_CONNECTOR_VERSION.to_string());
    if live_app_version.is_some() {
        cfg.t3_app_version = live_app_version;
    }

    if is_mcp_reachable() {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(6))
            .build();
        let mut init_req = agent
            .post(&cfg.endpoint)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(auth) = cfg.authorization.as_deref().filter(|s| !s.trim().is_empty()) {
            init_req = init_req.set("Authorization", auth);
        }
        if let Ok(resp) = init_req.send_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "taskmaster", "version": T3_CONNECTOR_VERSION }
            }
        })) {
            let sid = resp.header("mcp-session-id").map(str::to_string);
            if let Ok(text) = resp.into_string()
                && let Ok(init_val) = parse_mcp_http_response(&text)
            {
                let res = init_val.get("result").unwrap_or(&init_val);
                if let Some(pv) = res.get("protocolVersion").and_then(Value::as_str) {
                    cfg.protocol_version = Some(pv.to_string());
                }
                if let Some(sv) = res
                    .get("serverInfo")
                    .and_then(|s| s.get("version"))
                    .and_then(Value::as_str)
                {
                    cfg.mcp_server_version = Some(sv.to_string());
                }
            }
            // Fetch live tool names via `tools/list` so future T3 Code updates auto-adapt.
            let mut list_req = agent
                .post(&cfg.endpoint)
                .set("Content-Type", "application/json")
                .set("Accept", "application/json, text/event-stream");
            if let Some(auth) = cfg.authorization.as_deref().filter(|s| !s.trim().is_empty()) {
                list_req = list_req.set("Authorization", auth);
            }
            if let Some(s) = sid.as_deref() {
                list_req = list_req.set("Mcp-Session-Id", s);
            }
            if let Ok(lresp) = list_req.send_json(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            })) && let Ok(ltext) = lresp.into_string()
                && let Ok(lval) = parse_mcp_http_response(&ltext)
                && let Some(tools) = lval
                    .get("result")
                    .and_then(|r| r.get("tools"))
                    .and_then(Value::as_array)
            {
                cfg.cached_tools = tools
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect();
            }
        }
    }

    cfg.last_synced_at = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    );
    let _ = persist_config(&cfg);
    Ok(cfg)
}

/// Automatically re-syncs T3 Code capabilities whenever T3 Code or Taskmaster updates.
pub fn sync_if_version_changed() -> T3CodeConfig {
    let cfg = load_config();
    let live = detect_t3_app_version();
    if !cfg!(test)
        && needs_version_sync(&cfg, live.as_deref())
        && let Ok(updated) = sync_mcp_capabilities()
    {
        return updated;
    }
    cfg
}

pub fn status(current_project: Option<&Path>) -> T3CodeStatus {
    let cfg = sync_if_version_changed();
    let live_app_version = detect_t3_app_version();
    let version_synced = !needs_version_sync(&cfg, live_app_version.as_deref());
    T3CodeStatus {
        installed: is_installed(),
        mcp_reachable: is_mcp_reachable(),
        configured: cfg.authorization.as_deref().is_some_and(|s| !s.trim().is_empty()),
        endpoint: cfg.endpoint,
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
            {
                last_json = Some(v);
            }
        }
    }
    last_json.context("could not parse T3 Code MCP response as JSON or SSE")
}

/// Invoke a tool on T3 Code's Streamable HTTP MCP server (`http://127.0.0.1:3773/mcp`).
pub fn call_t3_mcp_tool(tool_name: &str, arguments: Value) -> Result<Value> {
    let cfg = load_config();
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();

    let send_rpc = |session_id: Option<&str>, payload: Value| -> Result<(Option<String>, Value)> {
        let mut req = agent
            .post(&cfg.endpoint)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(auth) = cfg.authorization.as_deref().filter(|s| !s.trim().is_empty()) {
            req = req.set("Authorization", auth);
        }
        if let Some(sid) = session_id {
            req = req.set("Mcp-Session-Id", sid);
        }
        let resp = req
            .send_json(payload)
            .map_err(|e| anyhow::anyhow!("T3 Code MCP HTTP error: {e}"))?;
        let next_sid = resp.header("mcp-session-id").map(str::to_string);
        let text = resp.into_string().context("failed reading T3 Code MCP body")?;
        let val = parse_mcp_http_response(&text)?;
        Ok((next_sid, val))
    };

    let (sid, _) = send_rpc(
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "taskmaster", "version": env!("CARGO_PKG_VERSION") }
            }
        }),
    )?;

    let (_, call_val) = send_rpc(
        sid.as_deref(),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        }),
    )?;

    if let Some(err) = call_val.get("error") {
        bail!("T3 Code MCP `{tool_name}` error: {err}");
    }
    Ok(call_val.get("result").cloned().unwrap_or(call_val))
}

/// Dispatch a coding prompt to T3 Code (via direct MCP `t3_thread_launch`, falling back
/// gracefully to clipboard + app-launch guidance if MCP auth isn't paired yet).
pub fn dispatch_prompt(req: &T3PromptRequest, default_project: Option<&Path>) -> Result<T3PromptResult> {
    let goal = req.goal.trim();
    if goal.is_empty() {
        bail!("`goal` is required for t3_code_prompt");
    }
    let crafted_prompt = craft_t3_prompt(req, default_project);
    let cfg = sync_if_version_changed();

    if is_mcp_reachable() {
        let mut launch_args = json!({
            "prompt": crafted_prompt,
        });
        if let Some(proj) = req
            .project_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_project.and_then(|p| p.to_str()))
        {
            launch_args["projectPath"] = json!(proj);
        }
        if let Some(ws) = req.workspace_strategy.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["workspaceStrategy"] = json!(ws);
        }
        if let Some(env_id) = req.environment_id.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["environmentId"] = json!(env_id);
        }
        if let Some(model) = req.model.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["model"] = json!(model);
        }
        if let Some(title) = req.title.as_deref().filter(|s| !s.trim().is_empty()) {
            launch_args["title"] = json!(title);
        }

        // Adapt automatically whether T3 Code exposes `t3_thread_launch` directly or via `tool_call`.
        let direct_first = cfg.cached_tools.iter().any(|t| t == "t3_thread_launch");
        let mcp_res = if direct_first {
            call_t3_mcp_tool("t3_thread_launch", launch_args.clone()).or_else(|_| {
                call_t3_mcp_tool(
                    "tool_call",
                    json!({ "name": "t3_thread_launch", "arguments": launch_args }),
                )
            })
        } else {
            call_t3_mcp_tool(
                "tool_call",
                json!({ "name": "t3_thread_launch", "arguments": launch_args.clone() }),
            )
            .or_else(|_| call_t3_mcp_tool("t3_thread_launch", launch_args))
        };

        if let Ok(raw) = mcp_res {
            let text_blob = raw
                .get("content")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str::<Value>(s).ok());
            let inner = text_blob.as_ref().unwrap_or(&raw);
            let thread_id = inner
                .get("threadId")
                .or_else(|| inner.get("thread_id"))
                .or_else(|| inner.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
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

    // Graceful fallback when T3 Code MCP auth token isn't configured yet: copy the crafted
    // prompt to the host clipboard so the user (or Dexter) can paste it straight into T3 Code.
    let _ = crate::computer_use::run_computer_action(
        "clipboard_write",
        &json!({ "text": crafted_prompt }),
    );
    Ok(T3PromptResult {
        ok: true,
        mode: "clipboard_handoff".to_string(),
        crafted_prompt,
        thread_id: None,
        link: None,
        raw: None,
        note: Some(
            "T3 Code MCP auth is not paired yet — crafted prompt copied to clipboard. Pair your T3 Code MCP token in Connectors → T3 Code (or POST /api/t3-code/connect) for direct 1-tap thread launches from your phone."
                .to_string(),
        ),
    })
}

pub fn list_environments() -> Result<Value> {
    call_t3_mcp_tool(
        "tool_call",
        json!({ "name": "t3_environment_links", "arguments": {} }),
    )
    .or_else(|_| call_t3_mcp_tool("t3_environment_links", json!({})))
}

pub fn read_thread(thread_id: &str, environment_id: Option<&str>) -> Result<Value> {
    let mut args = json!({ "threadId": thread_id });
    if let Some(env_id) = environment_id.filter(|s| !s.trim().is_empty()) {
        args["environmentId"] = json!(env_id);
    }
    call_t3_mcp_tool(
        "tool_call",
        json!({ "name": "t3_thread_read", "arguments": args }),
    )
    .or_else(|_| call_t3_mcp_tool("t3_thread_read", args))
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
    fn tools(&self, _grant: &Grant) -> Vec<Value> {
        if !is_installed() && !is_mcp_reachable() {
            return Vec::new();
        }
        vec![
            json!({
                "name": "t3_code_status",
                "description": "Check whether T3 Code is installed and its local MCP server is reachable, and list local git repositories.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "t3_code_prompt",
                "description": "Craft a clean engineering prompt and launch a new coding thread in T3 Code (works from desktop, voice, and phone). Supports optional project_path, files, workspace_strategy, model, and environment_id (for remote Oracle/VMware/VPS hosts).",
                "inputSchema": {
                    "type": "object",
                    "required": ["goal"],
                    "properties": {
                        "goal": { "type": "string", "description": "Clear coding task or bug fix to hand off to T3 Code" },
                        "project_path": { "type": "string", "description": "Absolute path to the target git repo (defaults to active project)" },
                        "context": { "type": "string", "description": "Extra background, constraints, or user requirements" },
                        "files": { "type": "array", "items": { "type": "string" }, "description": "Optional list of relevant file paths" },
                        "workspace_strategy": { "type": "string", "description": "Optional T3 Code workspace strategy (e.g. worktree)" },
                        "environment_id": { "type": "string", "description": "Optional linked remote environment ID (e.g. Oracle/VMware host)" },
                        "model": { "type": "string", "description": "Optional model override for the T3 Code thread" },
                        "title": { "type": "string", "description": "Optional short title for the T3 Code thread" }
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

    async fn call(&self, _grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let stripped = tm_dictionary::strip_dict_prefix(name);
        let default_project = self.default_project.clone();
        let args_owned = args.clone();
        let res: Result<Value> = match stripped {
            "t3_code_status" => tokio::task::spawn_blocking(move || {
                Ok(serde_json::to_value(status(Some(&default_project)))?)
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

    #[test]
    fn crafts_structured_t3_prompt() {
        let req = T3PromptRequest {
            goal: "Fix the OAuth redirect loop".into(),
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
