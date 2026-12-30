//! OpenRouter direct HTTP API harness (`https://openrouter.ai/api/v1/chat/completions`).
//!
//! Runs any model offered by OpenRouter without an external CLI binary. Tool calls are
//! executed directly against Taskmaster's MCP server (`task.dictionary`) plus worktree-scoped
//! file tools gated by [`PermissionGate`]. Supports:
//! - Live model catalog (`GET /api/v1/models`)
//! - SSE streaming (`Text`, `Thought`, `ToolCall`, `ToolResult`, `ModelSelected`)
//! - Native web search (`plugins: [{ "id": "web" }]`) when `task.native_search` is enabled
//! - Native strict JSON Schema output (`response_format`) when `task.output_schema` is set
//! - Reasoning effort (`reasoning: { "effort": ... }`) when `task.effort` is set
//! - Multi-turn [`Session`] reuse with full message history

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::providers::ModelChoice;
use crate::{
    Decision, DictionaryAccess, Freed, Harness, HarnessEvent, PermissionGate, PermissionRequest,
    QuotaError, RunSummary, Session, ToolKind, Usage, WorkerTask, clip_result,
    detect_quota_or_rate_limit,
};

pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_MODEL: &str = "anthropic/claude-sonnet-4";
pub const DEFAULT_MAX_TOKENS: u64 = 16384;
const MAX_TOOL_ROUNDS: usize = 40;
const MAX_FILE_READ_BYTES: usize = 256 * 1024;

fn configured_max_tokens() -> u64 {
    std::env::var("OPENROUTER_MAX_TOKENS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n >= 256)
        .unwrap_or(DEFAULT_MAX_TOKENS)
}

/// Extract the affordable token cap from OpenRouter's HTTP 402 message
/// (`"... can only afford 8500"`).
fn parse_affordable_tokens(body: &str) -> Option<u64> {
    let lower = body.to_ascii_lowercase();
    let idx = lower.find("can only afford ")?;
    let rest = &lower[idx + "can only afford ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u64>().ok()
}

/// Path where the OpenRouter API key is persisted (mode `0600`) when not set in the environment.
pub fn api_key_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("taskmaster").join("openrouter.key"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".taskmaster").join("openrouter.key"))
}

/// Read the OpenRouter API key from `OPENROUTER_API_KEY` or the `0600` key file.
pub fn load_api_key() -> Option<String> {
    if let Ok(key) = std::env::var("OPENROUTER_API_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    for path in candidate_key_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn candidate_key_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(p) = api_key_path() {
        paths.push(p);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let legacy = PathBuf::from(home).join(".taskmaster").join("openrouter.key");
        if !paths.contains(&legacy) {
            paths.push(legacy);
        }
    }
    paths
}

/// Path where a custom OpenAI-compatible base URL (such as Ollama or LM Studio) is persisted.
pub fn base_url_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("taskmaster").join("openrouter.url"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".taskmaster").join("openrouter.url"))
}

fn candidate_url_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(p) = base_url_path() {
        paths.push(p);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let legacy = PathBuf::from(home).join(".taskmaster").join("openrouter.url");
        if !paths.contains(&legacy) {
            paths.push(legacy);
        }
    }
    paths
}

/// True when `base_url` points to loopback (Ollama, LM Studio, local vLLM), where no cloud key is required.
pub fn is_local_endpoint(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
}

/// Read the active OpenAI-compatible base URL (`OPENROUTER_BASE_URL`, saved file, or OpenRouter default).
pub fn load_base_url() -> String {
    if let Ok(url) = std::env::var("OPENROUTER_BASE_URL") {
        let trimmed = url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    for path in candidate_url_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let trimmed = text.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    DEFAULT_BASE_URL.to_string()
}

/// Persist (or reset to default when empty) the custom OpenAI-compatible base URL.
pub fn save_base_url(url: &str) -> anyhow::Result<()> {
    let path = base_url_path().context("could not determine config directory for endpoint URL")?;
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == DEFAULT_BASE_URL {
        for p in candidate_url_paths() {
            let _ = std::fs::remove_file(p);
        }
        return Ok(());
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        bail!("endpoint URL must start with http:// or https://");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, format!("{trimmed}\n"))?;
    Ok(())
}

/// True when an OpenRouter API key is configured or a local loopback endpoint is selected.
pub fn has_api_key() -> bool {
    load_api_key().is_some() || is_local_endpoint(&load_base_url())
}

/// Persist (or clear, when empty) the OpenRouter API key with `0600` permissions.
pub fn save_api_key(key: &str) -> anyhow::Result<()> {
    let path = api_key_path().context("could not determine config directory for OpenRouter key")?;
    let trimmed = key.trim();
    if trimmed.is_empty() {
        for p in candidate_key_paths() {
            let _ = std::fs::remove_file(p);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, format!("{trimmed}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn short_http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build())
}

fn mcp_call_http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).build())
}

fn stream_http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(600))
            .build()
    })
}

/// Fetch the live OpenRouter model catalog (`GET /api/v1/models`). Public endpoint; attaches
/// the API key when present.
pub async fn fetch_models(base_url: &str) -> anyhow::Result<Vec<ModelChoice>> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let key = load_api_key();
    let text = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let agent = short_http_agent();
        let mut req = agent.get(&url).set("Accept", "application/json");
        if let Some(k) = key {
            req = req.set("Authorization", &format!("Bearer {k}"));
        }
        let resp = req.call().context("OpenRouter /models request failed")?;
        resp.into_string().context("OpenRouter /models response was not UTF-8")
    })
    .await
    .context("OpenRouter model fetch task panicked")??;
    parse_openrouter_models(&text)
}

/// Parse OpenRouter's `GET /api/v1/models` JSON payload into [`ModelChoice`] entries.
pub fn parse_openrouter_models(text: &str) -> anyhow::Result<Vec<ModelChoice>> {
    let val: Value = serde_json::from_str(text.trim()).context("OpenRouter catalog is not JSON")?;
    let Some(entries) = val.get("data").and_then(Value::as_array) else {
        bail!("OpenRouter catalog has no `data` array");
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(id) = entry.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() || out.iter().any(|m: &ModelChoice| m.id == id) {
            continue;
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(id);
        out.push(ModelChoice {
            id: id.to_string(),
            name: name.to_string(),
            default: id == DEFAULT_MODEL,
            capabilities: None,
            context_length: None,
        });
    }
    if out.is_empty() {
        bail!("OpenRouter catalog listed no models");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct OpenRouter {
    pub base_url: String,
    pub api_key: Option<String>,
}

impl Default for OpenRouter {
    fn default() -> Self {
        Self { base_url: load_base_url(), api_key: None }
    }
}

impl OpenRouter {
    fn resolve_key(&self) -> anyhow::Result<String> {
        if let Some(k) = &self.api_key
            && !k.trim().is_empty()
        {
            return Ok(k.trim().to_string());
        }
        if is_local_endpoint(&self.base_url) {
            return Ok("local".into());
        }
        if let Some(k) = load_api_key() {
            return Ok(k);
        }
        bail!(
            "OpenRouter API key is not configured. Set OPENROUTER_API_KEY or add your key in Providers -> OpenRouter."
        )
    }
}

/// Build the OpenRouter `/chat/completions` JSON request body.
pub fn build_request_body(
    model: &str,
    messages: &[Value],
    tools: &[Value],
    effort: Option<&str>,
    native_search: bool,
    output_schema: Option<&Value>,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
        "max_tokens": configured_max_tokens(),
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.to_vec());
        body["tool_choice"] = json!("auto");
    }
    if let Some(eff) = effort.map(str::trim).filter(|e| !e.is_empty()) {
        body["reasoning"] = json!({ "effort": eff });
    }
    if native_search {
        body["plugins"] = json!([{ "id": "web" }]);
    }
    if let Some(schema) = output_schema {
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": {
                "name": "taskmaster_output",
                "strict": true,
                "schema": schema,
            }
        });
    }
    body
}

/// Tool call delta accumulated across SSE chunks.
#[derive(Debug, Default, Clone)]
struct PendingToolCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Debug, Default)]
struct StreamTurn {
    text: String,
    tool_calls: Vec<PendingToolCall>,
    usage: Usage,
    cost_usd: Option<f64>,
    model_used: Option<String>,
    think_buf: String,
    in_think: bool,
}

const THINK_OPEN_TAGS: [&str; 4] = ["<think>", "<thinking>", "<thought>", "<reasoning>"];
const THINK_CLOSE_TAGS: [&str; 4] = ["</think>", "</thinking>", "</thought>", "</reasoning>"];

fn push_filtered_content(turn: &mut StreamTurn, chunk: &str, events: &mpsc::Sender<HarnessEvent>) {
    turn.think_buf.push_str(chunk);
    loop {
        let low = turn.think_buf.to_ascii_lowercase();
        if !turn.in_think {
            let earliest = THINK_OPEN_TAGS
                .iter()
                .filter_map(|tag| low.find(tag).map(|idx| (idx, tag.len())))
                .min_by_key(|(idx, _)| *idx);
            if let Some((idx, tag_len)) = earliest {
                let before = turn.think_buf[..idx].to_string();
                if !before.is_empty() {
                    turn.text.push_str(&before);
                    let _ = events.blocking_send(HarnessEvent::Text { text: before });
                }
                turn.think_buf.drain(..idx + tag_len);
                turn.in_think = true;
                continue;
            }
            // Hold back up to 11 trailing bytes in case an opening `<thought>` splits across chunks.
            let hold = turn.think_buf.rfind('<').filter(|&i| turn.think_buf.len() - i <= 11);
            let flush_end = hold.unwrap_or(turn.think_buf.len());
            if flush_end > 0 {
                let ready = turn.think_buf[..flush_end].to_string();
                turn.think_buf.drain(..flush_end);
                turn.text.push_str(&ready);
                let _ = events.blocking_send(HarnessEvent::Text { text: ready });
            }
            break;
        } else {
            let earliest = THINK_CLOSE_TAGS
                .iter()
                .filter_map(|tag| low.find(tag).map(|idx| (idx, tag.len())))
                .min_by_key(|(idx, _)| *idx);
            if let Some((idx, tag_len)) = earliest {
                let thought = turn.think_buf[..idx].to_string();
                if !thought.is_empty() {
                    let _ = events.blocking_send(HarnessEvent::Thought { text: thought });
                }
                turn.think_buf.drain(..idx + tag_len);
                turn.in_think = false;
                continue;
            }
            let hold = turn.think_buf.rfind('<').filter(|&i| turn.think_buf.len() - i <= 12);
            let flush_end = hold.unwrap_or(turn.think_buf.len());
            if flush_end > 0 {
                let thought = turn.think_buf[..flush_end].to_string();
                turn.think_buf.drain(..flush_end);
                let _ = events.blocking_send(HarnessEvent::Thought { text: thought });
            }
            break;
        }
    }
}

fn flush_filtered_content(turn: &mut StreamTurn, events: &mpsc::Sender<HarnessEvent>) {
    if turn.think_buf.is_empty() {
        return;
    }
    let rem = std::mem::take(&mut turn.think_buf);
    if turn.in_think {
        let _ = events.blocking_send(HarnessEvent::Thought { text: rem });
    } else {
        turn.text.push_str(&rem);
        let _ = events.blocking_send(HarnessEvent::Text { text: rem });
    }
}

/// Parse one OpenAI/OpenRouter SSE `data: ...` JSON payload, updating `turn` and emitting events.
fn apply_sse_chunk(
    data: &str,
    turn: &mut StreamTurn,
    pending: &mut BTreeMap<usize, PendingToolCall>,
    events: &mpsc::Sender<HarnessEvent>,
) -> anyhow::Result<bool> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if trimmed == "[DONE]" {
        flush_filtered_content(turn, events);
        return Ok(true);
    }
    let val: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return Ok(false),
    };
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("OpenRouter stream error");
        if let Some(q) = detect_quota_or_rate_limit(msg) {
            return Err(q.into());
        }
        bail!("OpenRouter error: {msg}");
    }
    if turn.model_used.is_none()
        && let Some(m) = val.get("model").and_then(Value::as_str)
        && !m.trim().is_empty()
    {
        turn.model_used = Some(m.to_string());
    }
    if let Some(usage) = val.get("usage").and_then(Value::as_object) {
        if let Some(p) = usage.get("prompt_tokens").and_then(Value::as_u64) {
            turn.usage.input = p;
        }
        if let Some(c) = usage.get("completion_tokens").and_then(Value::as_u64) {
            turn.usage.output = c;
        }
        if let Some(cached) = usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
        {
            turn.usage.cache_read = cached;
        }
        if let Some(cost) = usage.get("cost").and_then(Value::as_f64)
            && cost.is_finite()
            && cost >= 0.0
        {
            turn.cost_usd = Some(cost);
        }
    }
    if let Some(choices) = val.get("choices").and_then(Value::as_array) {
        for choice in choices {
            let Some(delta) = choice.get("delta") else { continue };
            if let Some(reasoning) = delta
                .get("reasoning")
                .or_else(|| delta.get("reasoning_content"))
                .and_then(Value::as_str)
                && !reasoning.is_empty()
            {
                let _ = events.blocking_send(HarnessEvent::Thought { text: reasoning.to_string() });
            }
            if let Some(content) = delta.get("content").and_then(Value::as_str)
                && !content.is_empty()
            {
                push_filtered_content(turn, content, events);
            }
            if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                for tc in tcs {
                    let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let entry = pending.entry(idx).or_default();
                    if let Some(id) = tc.get("id").and_then(Value::as_str)
                        && !id.is_empty()
                    {
                        entry.id = id.to_string();
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = func.get("name").and_then(Value::as_str) {
                            entry.name.push_str(name);
                        }
                        if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                            entry.arguments.push_str(args);
                        }
                    }
                }
            }
        }
    }
    Ok(false)
}

/// Discover tools advertised by the daemon's MCP server (`task.dictionary`).
async fn discover_mcp_tools(dict: &DictionaryAccess) -> Vec<Value> {
    let url = dict.url.clone();
    let token = dict.bearer_token.clone();
    tokio::task::spawn_blocking(move || {
        let agent = short_http_agent();
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
        let Ok(resp) = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_json(req)
        else {
            return Vec::new();
        };
        let Ok(val) = resp.into_json::<Value>() else {
            return Vec::new();
        };
        let Some(tools) = val.pointer("/result/tools").and_then(Value::as_array) else {
            return Vec::new();
        };
        tools
            .iter()
            .filter_map(|t| {
                let name = t.get("name").and_then(Value::as_str)?;
                let desc = t.get("description").and_then(Value::as_str).unwrap_or("");
                let params = t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                Some(json!({
                    "type": "function",
                    "function": {
                        "name": name,
                        "description": desc,
                        "parameters": params,
                    }
                }))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

pub(crate) struct McpToolReply {
    pub(crate) text: String,
    /// `(mime_type, base64_data)` images returned by multimodal MCP tools like `computer_screen`.
    pub(crate) images: Vec<(String, String)>,
}

/// Invoke one tool on the daemon's MCP server (`task.dictionary`).
async fn call_mcp_tool(dict: &DictionaryAccess, name: &str, args: Value) -> anyhow::Result<McpToolReply> {
    let url = dict.url.clone();
    let token = dict.bearer_token.clone();
    let name = name.to_string();
    tokio::task::spawn_blocking(move || {
        // A command runs for hours and a question waits for the person, so only the connection has a clock.
        let agent = mcp_call_http_agent();
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        let resp = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_json(req)
            .with_context(|| format!("MCP tool `{name}` call failed"))?;
        let val: Value = resp.into_json().context("MCP tool returned invalid JSON")?;
        if let Some(err) = val.get("error") {
            let msg = err.get("message").and_then(Value::as_str).unwrap_or("MCP error");
            bail!("{msg}");
        }
        let mut parts = Vec::new();
        let mut images = Vec::new();
        if let Some(content) = val.pointer("/result/content").and_then(Value::as_array) {
            for item in content {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    parts.push(t.to_string());
                } else if item.get("type").and_then(Value::as_str) == Some("image")
                    && let Some(data) = item.get("data").and_then(Value::as_str)
                    && !data.is_empty()
                {
                    let mime = item
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("image/jpeg")
                        .to_string();
                    images.push((mime, data.to_string()));
                }
            }
        }
        let text = if parts.is_empty() {
            val.get("result").map(|r| r.to_string()).unwrap_or_default()
        } else {
            parts.join("\n")
        };
        Ok(McpToolReply { text, images })
    })
    .await
    .context("MCP tool task panicked")?
}

/// Built-in worktree file tools so OpenRouter models can read/edit files even without `run_code`.
fn builtin_file_tools(read_only: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a text file inside the project directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Relative path from the project root" }
                    },
                    "required": ["path"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "list_files",
                "description": "List files inside the project directory (up to 200 entries).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "dir": { "type": "string", "description": "Optional relative subdirectory" }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "grep_files",
                "description": "Search for a literal text pattern across project files.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Literal text to search for" }
                    },
                    "required": ["query"]
                }
            }
        }),
    ];
    if !read_only {
        tools.push(json!({
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Create or overwrite a file inside the project directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["path", "content"]
                }
            }
        }));
        tools.push(json!({
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Replace an exact unique substring in a file inside the project directory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "find": { "type": "string" },
                        "replace": { "type": "string" }
                    },
                    "required": ["path", "find", "replace"]
                }
            }
        }));
    }
    tools
}

pub(crate) async fn discover_mcp_tools_pub(dict: &DictionaryAccess) -> (Vec<Value>, Vec<String>) {
    let schemas = discover_mcp_tools(dict).await;
    let names = schemas
        .iter()
        .filter_map(|s| s["function"]["name"].as_str().map(str::to_string))
        .collect();
    (schemas, names)
}

pub(crate) async fn call_mcp_tool_reply_pub(
    dict: &DictionaryAccess,
    name: &str,
    arguments: Value,
) -> anyhow::Result<McpToolReply> {
    call_mcp_tool(dict, name, arguments).await
}

fn safe_join(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    crate::native_agent::safe_join_canonical(root, rel)
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(name_str.as_ref(), ".git" | "node_modules" | "target" | ".next" | ".flow") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_files(root, &path, out, limit);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

async fn run_builtin_file_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    read_only: bool,
    gate: &Arc<dyn PermissionGate>,
    events: &mpsc::Sender<HarnessEvent>,
    denied: &mut u32,
) -> Option<String> {
    match name {
        "read_file" => {
            let rel = args.get("path").and_then(Value::as_str).unwrap_or("");
            let path = match safe_join(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let dec = gate
                .decide_async(&PermissionRequest {
                    tool: "read_file".into(),
                    kind: ToolKind::Read,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await;
            let allowed = dec == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "read_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let slice = if bytes.len() > MAX_FILE_READ_BYTES {
                        &bytes[..MAX_FILE_READ_BYTES]
                    } else {
                        &bytes
                    };
                    Some(String::from_utf8_lossy(slice).into_owned())
                }
                Err(e) => Some(format!("error reading `{rel}`: {e}")),
            }
        }
        "list_files" => {
            let sub = args.get("dir").and_then(Value::as_str).unwrap_or("");
            let dir = if sub.trim().is_empty() {
                cwd.to_path_buf()
            } else {
                match safe_join(cwd, sub) {
                    Ok(p) => p,
                    Err(e) => return Some(format!("error: {e}")),
                }
            };
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "list_files".into(),
                    kind: ToolKind::Read,
                    paths: vec![dir.clone()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "list_files".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let cwd_buf = cwd.to_path_buf();
            let files = tokio::task::spawn_blocking(move || {
                let canon_cwd = crate::paths::canonicalize(&cwd_buf).unwrap_or(cwd_buf);
                let mut files = Vec::new();
                walk_files(&canon_cwd, &dir, &mut files, 200);
                files.sort();
                files
            })
            .await
            .unwrap_or_default();
            Some(files.join("\n"))
        }
        "grep_files" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            if query.is_empty() {
                return Some("error: empty query".into());
            }
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "grep_files".into(),
                    kind: ToolKind::Read,
                    paths: vec![cwd.to_path_buf()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "grep_files".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let cwd_buf = cwd.to_path_buf();
            let query_owned = query.to_string();
            let hits = tokio::task::spawn_blocking(move || {
                let canon_cwd = crate::paths::canonicalize(&cwd_buf).unwrap_or(cwd_buf);
                let mut files = Vec::new();
                walk_files(&canon_cwd, &canon_cwd, &mut files, 500);
                let mut hits = Vec::new();
                for rel in files {
                    if hits.len() >= 100 {
                        break;
                    }
                    let Ok(text) = std::fs::read_to_string(canon_cwd.join(&rel)) else { continue };
                    for (i, line) in text.lines().enumerate() {
                        if line.contains(&query_owned) {
                            hits.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                            if hits.len() >= 100 {
                                break;
                            }
                        }
                    }
                }
                hits
            })
            .await
            .unwrap_or_default();
            Some(if hits.is_empty() { "no matches".into() } else { hits.join("\n") })
        }
        "write_file" => {
            if read_only {
                *denied += 1;
                return Some("error: write_file is disabled in read-only mode".into());
            }
            let rel = args.get("path").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let path = match safe_join(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let dec = gate
                .decide_async(&PermissionRequest {
                    tool: "write_file".into(),
                    kind: ToolKind::Edit,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await;
            let allowed = dec == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "write_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&path, content) {
                Ok(()) => Some(format!("wrote {rel} ({} bytes)", content.len())),
                Err(e) => Some(format!("error writing `{rel}`: {e}")),
            }
        }
        "edit_file" => {
            if read_only {
                *denied += 1;
                return Some("error: edit_file is disabled in read-only mode".into());
            }
            let rel = args.get("path").and_then(Value::as_str).unwrap_or("");
            let find = args.get("find").and_then(Value::as_str).unwrap_or("");
            let replace = args.get("replace").and_then(Value::as_str).unwrap_or("");
            let path = match safe_join(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let dec = gate
                .decide_async(&PermissionRequest {
                    tool: "edit_file".into(),
                    kind: ToolKind::Edit,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await;
            let allowed = dec == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "edit_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => return Some(format!("error reading `{rel}`: {e}")),
            };
            let matches = text.matches(find).count();
            if matches != 1 {
                return Some(format!("error: expected 1 occurrence of `find` in `{rel}`, found {matches}"));
            }
            let updated = text.replacen(find, replace, 1);
            match std::fs::write(&path, updated) {
                Ok(()) => Some(format!("edited {rel}")),
                Err(e) => Some(format!("error writing `{rel}`: {e}")),
            }
        }
        _ => None,
    }
}

pub struct OpenRouterSession {
    base_url: String,
    api_key: String,
    model: String,
    model_used: Option<String>,
    effort: Option<String>,
    native_search: bool,
    output_schema: Option<Value>,
    cwd: PathBuf,
    read_only: bool,
    dictionary: Option<DictionaryAccess>,
    gate: Arc<dyn PermissionGate>,
    tools: Vec<Value>,
    mcp_tool_names: Vec<String>,
    messages: Vec<Value>,
}

impl OpenRouterSession {
    async fn run_turn(
        &mut self,
        user_text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        self.messages.push(json!({ "role": "user", "content": user_text }));
        let mut total_usage = Usage::default();
        let mut total_cost: Option<f64> = None;
        let mut denied = 0u32;
        let mut requests = 0u32;

        let fut = async {
            for _round in 0..MAX_TOOL_ROUNDS {
                requests += 1;
                let body = build_request_body(
                    &self.model,
                    &self.messages,
                    &self.tools,
                    self.effort.as_deref(),
                    self.native_search,
                    self.output_schema.as_ref(),
                );
                let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
                let api_key = self.api_key.clone();
                let ev = events.clone();
                let turn_timing = crate::current_turn_timing();

                let turn = tokio::task::spawn_blocking(move || -> anyhow::Result<StreamTurn> {
                    if let Some(ref t) = turn_timing {
                        t.note_spawned();
                    }
                    // Silence ends it, never the length of the answer.
                    let agent = stream_http_agent();
                    #[allow(clippy::result_large_err)]
                    let send_req = |payload: &Value| {
                        agent
                            .post(&url)
                            .set("Authorization", &format!("Bearer {api_key}"))
                            .set("Content-Type", "application/json")
                            .set("HTTP-Referer", "https://taskmaster.dev")
                            .set("X-Title", "Taskmaster")
                            .send_json(payload.clone())
                    };
                    let mut req_body = body;
                    let resp = match send_req(&req_body) {
                        Ok(r) => r,
                        Err(ureq::Error::Status(402, r)) => {
                            let hdr_retry = r.header("retry-after").and_then(crate::parse_retry_after_secs);
                            let err_body = r.into_string().unwrap_or_default();
                            if let Some(afford) = parse_affordable_tokens(&err_body)
                                && afford >= 512
                            {
                                let capped = afford.saturating_sub(256).max(512);
                                req_body["max_tokens"] = json!(capped);
                                match send_req(&req_body) {
                                    Ok(r2) => r2,
                                    Err(ureq::Error::Status(code2, r2)) => {
                                        let hdr_retry2 = r2.header("retry-after").and_then(crate::parse_retry_after_secs);
                                        let b2 = r2.into_string().unwrap_or_default();
                                        return Err(QuotaError {
                                            is_rate_limit: code2 == 429,
                                            reset: crate::extract_reset_time(&b2),
                                            retry_after_secs: hdr_retry2.or_else(|| crate::parse_retry_after_secs(&b2)),
                                            raw: b2.chars().take(1000).collect(),
                                        }
                                        .into());
                                    }
                                    Err(err) => bail!("OpenRouter request failed: {err}"),
                                }
                            } else {
                                return Err(QuotaError {
                                    is_rate_limit: false,
                                    reset: crate::extract_reset_time(&err_body),
                                    retry_after_secs: hdr_retry.or_else(|| crate::parse_retry_after_secs(&err_body)),
                                    raw: err_body.chars().take(1000).collect(),
                                }
                                .into());
                            }
                        }
                        Err(ureq::Error::Status(code, r)) => {
                            let hdr_retry = r.header("retry-after").and_then(crate::parse_retry_after_secs);
                            let err_body = r.into_string().unwrap_or_default();
                            if code == 429 {
                                return Err(QuotaError {
                                    is_rate_limit: true,
                                    reset: crate::extract_reset_time(&err_body),
                                    retry_after_secs: hdr_retry.or_else(|| crate::parse_retry_after_secs(&err_body)),
                                    raw: err_body.chars().take(1000).collect(),
                                }
                                .into());
                            }
                            if let Some(mut q) = detect_quota_or_rate_limit(&err_body) {
                                q.retry_after_secs = q.retry_after_secs.or(hdr_retry);
                                return Err(q.into());
                            }
                            bail!("OpenRouter HTTP {code}: {}", err_body.chars().take(400).collect::<String>());
                        }
                        Err(err) => bail!("OpenRouter request failed: {err}"),
                    };
                    let mut turn = StreamTurn::default();
                    let mut pending: BTreeMap<usize, PendingToolCall> = BTreeMap::new();
                    let reader = BufReader::new(resp.into_reader());
                    for line in reader.lines() {
                        let line = line.context("OpenRouter stream interrupted")?;
                        if let Some(ref t) = turn_timing {
                            t.note_first_byte();
                        }
                        if let Some(data) = line.strip_prefix("data:")
                            && apply_sse_chunk(data, &mut turn, &mut pending, &ev)?
                        {
                            break;
                        }
                    }
                    flush_filtered_content(&mut turn, &ev);
                    turn.tool_calls = pending.into_values().collect();
                    Ok(turn)
                })
                .await
                .context("OpenRouter stream task panicked")??;

                if let Some(used) = turn.model_used
                    && self.model_used.as_deref() != Some(used.as_str())
                {
                    let _ = events
                        .send(HarnessEvent::ModelSelected {
                            requested: Some(self.model.clone()),
                            used: used.clone(),
                        })
                        .await;
                    self.model_used = Some(used);
                }
                total_usage.input += turn.usage.input;
                total_usage.output += turn.usage.output;
                total_usage.cache_read += turn.usage.cache_read;
                total_usage.cache_write += turn.usage.cache_write;
                if let Some(c) = turn.cost_usd {
                    *total_cost.get_or_insert(0.0) += c;
                }

                if turn.tool_calls.is_empty() {
                    self.messages.push(json!({ "role": "assistant", "content": turn.text }));
                    return Ok(RunSummary {
                        ok: true,
                        usage: total_usage,
                        cost_usd: total_cost,
                        denied,
                        freed: None,
                        requests: Some(requests),
                    });
                }

                let assistant_calls: Vec<Value> = turn
                    .tool_calls
                    .iter()
                    .enumerate()
                    .map(|(i, tc)| {
                        let id = if tc.id.is_empty() { format!("call_{requests}_{i}") } else { tc.id.clone() };
                        json!({
                            "id": id,
                            "type": "function",
                            "function": { "name": tc.name, "arguments": tc.arguments }
                        })
                    })
                    .collect();
                self.messages.push(json!({
                    "role": "assistant",
                    "content": if turn.text.is_empty() { Value::Null } else { Value::String(turn.text) },
                    "tool_calls": assistant_calls,
                }));

                let mut round_images: Vec<(String, String)> = Vec::new();
                for (i, tc) in turn.tool_calls.into_iter().enumerate() {
                    let call_id = if tc.id.is_empty() { format!("call_{requests}_{i}") } else { tc.id };
                    let parsed_args: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                    let _ = events
                        .send(HarnessEvent::ToolCall {
                            id: call_id.clone(),
                            name: tc.name.clone(),
                            input: parsed_args.clone(),
                        })
                        .await;

                    let output = if self.mcp_tool_names.iter().any(|n| n == &tc.name) {
                        let kind = if crate::acp::is_browser_tool(&tc.name) {
                            ToolKind::Browser
                        } else {
                            ToolKind::Dictionary
                        };
                        let allowed = self
                            .gate
                            .decide_async(&PermissionRequest {
                                tool: tc.name.clone(),
                                kind,
                                paths: Vec::new(),
                                command: None,
                                url: parsed_args.get("url").and_then(Value::as_str).map(str::to_string),
                            })
                            .await
                            == Decision::Allow;
                        let _ = events
                            .send(HarnessEvent::PermissionDecided { tool: tc.name.clone(), allowed })
                            .await;
                        if !allowed {
                            denied += 1;
                            "permission denied".to_string()
                        } else if let Some(dict) = &self.dictionary {
                            match call_mcp_tool(dict, &tc.name, parsed_args).await {
                                Ok(reply) => {
                                    round_images.extend(reply.images);
                                    reply.text
                                }
                                Err(err) => format!("error: {err:#}"),
                            }
                        } else {
                            "error: MCP server not attached".to_string()
                        }
                    } else if let Some(out) = run_builtin_file_tool(
                        &tc.name,
                        &parsed_args,
                        &self.cwd,
                        self.read_only,
                        &self.gate,
                        &events,
                        &mut denied,
                    )
                    .await
                    {
                        out
                    } else {
                        format!("error: unknown tool `{}`", tc.name)
                    };

                    let clipped = clip_result(&output);
                    let _ = events
                        .send(HarnessEvent::ToolResult {
                            id: call_id.clone(),
                            text: clipped.clone(),
                            diff: None,
                        })
                        .await;
                    self.messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": clipped,
                    }));
                }
                if !round_images.is_empty() {
                    // Replace earlier screenshot user messages with a short placeholder so
                    // vision turns stay fast and never bloat context with old frames.
                    for msg in &mut self.messages {
                        if msg.get("role").and_then(Value::as_str) == Some("user")
                            && msg.get("content").and_then(Value::as_array).is_some()
                        {
                            msg["content"] = json!("[Earlier screenshot omitted to keep context fast]");
                        }
                    }
                    let mut parts = vec![json!({
                        "type": "text",
                        "text": "Captured desktop screenshot from the tool call above:"
                    })];
                    for (mime, data) in round_images {
                        parts.push(json!({
                            "type": "image_url",
                            "image_url": { "url": format!("data:{mime};base64,{data}") }
                        }));
                    }
                    self.messages.push(json!({
                        "role": "user",
                        "content": parts,
                    }));
                }
            }
            bail!("OpenRouter exceeded {MAX_TOOL_ROUNDS} tool-calling rounds");
        };

        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| anyhow::anyhow!("OpenRouter timed out after {}s", timeout.as_secs()))?
    }
}

#[async_trait]
impl Session for OpenRouterSession {
    async fn follow_up(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        self.run_turn(text, events, timeout).await
    }

    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        self.gate = gate;
    }

    fn model_used(&self) -> Option<&str> {
        self.model_used.as_deref()
    }

    async fn close(self: Box<Self>) -> Freed {
        Freed::default()
    }
}

#[async_trait]
impl Harness for OpenRouter {
    fn id(&self) -> &'static str {
        "openrouter"
    }

    fn has_native_search(&self) -> bool {
        // Paid OpenRouter web plugin is opt-in via OPENROUTER_WEB_PLUGIN=1; by default
        // OpenRouter models use Taskmaster's free daemon MCP `web_search` and `web_fetch`.
        std::env::var("OPENROUTER_WEB_PLUGIN").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
    }

    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        let api_key = match self.resolve_key() {
            Ok(k) => k,
            Err(err) => return (Err(err), None),
        };
        let model = task
            .model
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());
        let mcp_tools = match &task.dictionary {
            Some(dict) => discover_mcp_tools(dict).await,
            None => Vec::new(),
        };
        let mut seen_tools = std::collections::HashSet::new();
        let mut tools = Vec::new();
        for t in mcp_tools {
            if let Some(name) = t.pointer("/function/name").and_then(Value::as_str)
                && seen_tools.insert(name.to_string())
            {
                tools.push(t);
            }
        }
        let mcp_tool_names: Vec<String> = seen_tools.iter().cloned().collect();
        for builtin in builtin_file_tools(task.read_only) {
            if let Some(name) = builtin.pointer("/function/name").and_then(Value::as_str)
                && seen_tools.insert(name.to_string())
            {
                tools.push(builtin);
            }
        }
        let prompt = task.framed_brief();
        let mut session = OpenRouterSession {
            base_url: self.base_url.clone(),
            api_key,
            model,
            model_used: None,
            effort: task.effort.clone(),
            native_search: task.native_search,
            output_schema: task.output_schema.clone(),
            cwd: task.cwd.clone(),
            read_only: task.read_only,
            dictionary: task.dictionary.clone(),
            gate,
            tools,
            mcp_tool_names,
            messages: Vec::new(),
        };
        let result = session.run_turn(prompt, events, task.timeout).await;
        match result {
            Ok(summary) => (Ok(summary), Some(Box::new(session))),
            Err(err) => (Err(err), None),
        }
    }

    async fn run(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary> {
        let (result, session) = self.run_kept(task, gate, events).await;
        if let Some(s) = session {
            let _ = s.close().await;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openrouter_models_catalog() {
        let payload = r#"{
            "data": [
                {"id": "anthropic/claude-sonnet-4", "name": "Anthropic: Claude Sonnet 4"},
                {"id": "openai/gpt-4.1", "name": "OpenAI: GPT-4.1"},
                {"id": "openai/gpt-4.1", "name": "Duplicate ignored"},
                {"id": "deepseek/deepseek-r1"}
            ]
        }"#;
        let models = parse_openrouter_models(payload).unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "anthropic/claude-sonnet-4");
        assert!(models[0].default);
        assert_eq!(models[1].name, "OpenAI: GPT-4.1");
        assert!(!models[1].default);
        assert_eq!(models[2].name, "deepseek/deepseek-r1");
    }

    #[test]
    fn builds_request_with_native_search_effort_and_json_schema() {
        let schema = json!({"type": "object", "properties": {"ok": {"type": "boolean"}}, "required": ["ok"]});
        let body = build_request_body(
            "anthropic/claude-sonnet-4",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            Some("high"),
            true,
            Some(&schema),
        );
        assert_eq!(body["model"], "anthropic/claude-sonnet-4");
        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["plugins"][0]["id"], "web");
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    }

    #[test]
    fn parses_sse_chunks_for_text_thought_tools_and_usage() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut turn = StreamTurn::default();
        let mut pending = BTreeMap::new();

        apply_sse_chunk(
            r#"{"model":"anthropic/claude-sonnet-4","choices":[{"delta":{"reasoning":"thinking...","content":"hello"}}]}"#,
            &mut turn,
            &mut pending,
            &tx,
        )
        .unwrap();
        apply_sse_chunk(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"tc1","function":{"name":"read_file","arguments":"{\"path\":\"a.rs\"}"}}]}}]}"#,
            &mut turn,
            &mut pending,
            &tx,
        )
        .unwrap();
        apply_sse_chunk(
            r#"{"usage":{"prompt_tokens":100,"completion_tokens":50,"cost":0.0025}}"#,
            &mut turn,
            &mut pending,
            &tx,
        )
        .unwrap();
        assert!(apply_sse_chunk("[DONE]", &mut turn, &mut pending, &tx).unwrap());

        assert_eq!(turn.text, "hello");
        assert_eq!(turn.usage.input, 100);
        assert_eq!(turn.usage.output, 50);
        assert_eq!(turn.cost_usd, Some(0.0025));
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[&0].name, "read_file");

        let ev1 = rx.try_recv().unwrap();
        let ev2 = rx.try_recv().unwrap();
        assert_eq!(ev1, HarnessEvent::Thought { text: "thinking...".into() });
        assert_eq!(ev2, HarnessEvent::Text { text: "hello".into() });
    }

    #[test]
    fn splits_inline_think_tags_out_of_content_stream() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut turn = StreamTurn::default();
        let mut pending = BTreeMap::new();

        for chunk in [
            r#"{"choices":[{"delta":{"content":"<thi"}}]}"#,
            r#"{"choices":[{"delta":{"content":"nk>secret plan</thi"}}]}"#,
            r#"{"choices":[{"delta":{"content":"nk>Final answer"}}]}"#,
            "[DONE]",
        ] {
            apply_sse_chunk(chunk, &mut turn, &mut pending, &tx).unwrap();
        }
        assert_eq!(turn.text, "Final answer");
        let mut thoughts = Vec::new();
        let mut texts = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                HarnessEvent::Thought { text } => thoughts.push(text),
                HarnessEvent::Text { text } => texts.push(text),
                _ => {}
            }
        }
        assert_eq!(thoughts.concat(), "secret plan");
        assert_eq!(texts.concat(), "Final answer");
    }

    #[test]
    fn recognizes_local_endpoints_without_cloud_key() {
        assert!(is_local_endpoint("http://127.0.0.1:11434/v1"));
        assert!(is_local_endpoint("http://localhost:1234/v1"));
        assert!(!is_local_endpoint("https://openrouter.ai/api/v1"));

        let local = OpenRouter { base_url: "http://127.0.0.1:11434/v1".into(), api_key: None };
        assert_eq!(local.resolve_key().unwrap(), "local");
    }
}
