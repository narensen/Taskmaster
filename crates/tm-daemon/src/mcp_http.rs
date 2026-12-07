//! Streamable HTTP MCP Client, OAuth 2.1 PKCE flow, and Hub Extension.
//!
//! Connects Taskmaster to remote Streamable HTTP MCP servers (with Bearer or OAuth 2.1 PKCE
//! tokens kept in [`crate::secrets::OsKeychain`]) and exposes discovered remote tools across
//! every harness through [`tm_dictionary::mcp::Extension`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::mcp_user::{UserMcpServer, list as list_mcp_servers};
use crate::secret::{random_bytes, random_hex};
use crate::secrets::SecretVault;

#[derive(Debug, Clone)]
struct PendingOAuth {
    server_name: String,
    token_url: String,
    client_id: String,
    redirect_uri: String,
    code_verifier: String,
    created: Instant,
}

fn oauth_states() -> &'static Mutex<HashMap<String, PendingOAuth>> {
    static MAP: OnceLock<Mutex<HashMap<String, PendingOAuth>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokenBundle {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

/// Start an OAuth 2.1 Authorization Code + PKCE (S256) flow for an HTTP MCP server.
pub fn start_oauth(server: &UserMcpServer, redirect_uri: &str) -> anyhow::Result<(String, String)> {
    let Some(ref cfg) = server.oauth else {
        bail!("MCP server `{}` does not have OAuth configuration", server.name);
    };
    if !crate::mesh::is_allowed_node_url(&cfg.authorization_url)
        || !crate::mesh::is_allowed_node_url(&cfg.token_url)
    {
        bail!("OAuth authorization_url and token_url must use https:// or localhost");
    }
    let state = random_hex(16)?;
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(32)?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let mut params = vec![
        ("response_type".to_string(), "code".to_string()),
        ("client_id".to_string(), cfg.client_id.clone()),
        ("redirect_uri".to_string(), redirect_uri.to_string()),
        ("state".to_string(), state.clone()),
        ("code_challenge".to_string(), challenge),
        ("code_challenge_method".to_string(), "S256".to_string()),
    ];
    if !cfg.scopes.is_empty() {
        params.push(("scope".to_string(), cfg.scopes.join(" ")));
    }
    let qs = params
        .into_iter()
        .map(|(k, v)| format!("{}={}", url_encode(&k), url_encode(&v)))
        .collect::<Vec<_>>()
        .join("&");
    let sep = if cfg.authorization_url.contains('?') { '&' } else { '?' };
    let authorize_url = format!("{}{sep}{qs}", cfg.authorization_url);

    let mut map = oauth_states().lock().unwrap();
    map.retain(|_, p| p.created.elapsed() < Duration::from_secs(900));
    map.insert(
        state.clone(),
        PendingOAuth {
            server_name: server.name.clone(),
            token_url: cfg.token_url.clone(),
            client_id: cfg.client_id.clone(),
            redirect_uri: redirect_uri.to_string(),
            code_verifier: verifier,
            created: Instant::now(),
        },
    );
    Ok((authorize_url, state))
}

/// Complete an OAuth 2.1 PKCE callback, exchanging `code` for tokens stored in `vault`.
pub fn complete_oauth(
    state: &str,
    code: &str,
    vault: &dyn SecretVault,
) -> anyhow::Result<String> {
    let pending = {
        let mut map = oauth_states().lock().unwrap();
        map.remove(state)
    }
    .ok_or_else(|| anyhow::anyhow!("invalid or expired OAuth state"))?;

    if pending.created.elapsed() > Duration::from_secs(900) {
        bail!("OAuth login session expired; start again");
    }

    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
    let resp = agent
        .post(&pending.token_url)
        .set("Accept", "application/json")
        .send_form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &pending.redirect_uri),
            ("client_id", &pending.client_id),
            ("code_verifier", &pending.code_verifier),
        ])
        .with_context(|| format!("exchanging OAuth token at {}", pending.token_url))?;
    let bundle: OAuthTokenBundle = resp
        .into_json()
        .context("parsing OAuth token response")?;
    if bundle.access_token.trim().is_empty() {
        bail!("OAuth server returned empty access_token");
    }
    crate::secrets::register_secret(&bundle.access_token);
    if let Some(ref rt) = bundle.refresh_token {
        crate::secrets::register_secret(rt);
    }
    let serialized = serde_json::to_string(&bundle)?;
    vault.set("taskmaster-mcp-oauth", &pending.server_name, &serialized)?;
    Ok(pending.server_name)
}

pub fn disconnect_oauth(name: &str, vault: &dyn SecretVault) -> anyhow::Result<()> {
    vault.delete("taskmaster-mcp-oauth", name)
}

fn bearer_for_server(server: &UserMcpServer, vault: &dyn SecretVault) -> Option<String> {
    if let Ok(Some(raw)) = vault.get("taskmaster-mcp-oauth", &server.name) {
        if let Ok(bundle) = serde_json::from_str::<OAuthTokenBundle>(&raw)
            && !bundle.access_token.trim().is_empty()
        {
            crate::secrets::register_secret(&bundle.access_token);
            return Some(bundle.access_token);
        }
        if !raw.trim().is_empty() {
            crate::secrets::register_secret(&raw);
            return Some(raw);
        }
    }
    for key in &server.secret_env_keys {
        let lower = key.to_ascii_lowercase();
        if (lower.contains("token") || lower.contains("auth") || lower.contains("key"))
            && let Ok(Some(val)) = vault.get("taskmaster-mcp", &format!("{}:{key}", server.name))
            && !val.trim().is_empty()
        {
            crate::secrets::register_secret(&val);
            return Some(val);
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteMcpTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Value,
}

fn post_jsonrpc(
    server: &UserMcpServer,
    vault: &dyn SecretVault,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let Some(url) = server.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
        bail!("MCP server `{}` has no HTTP URL", server.name);
    };
    if !crate::mesh::is_allowed_node_url(url) {
        bail!("HTTP MCP URL `{url}` is not allowed");
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let mut req = agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream");
    for (k, v) in &server.headers {
        req = req.set(k, v);
    }
    if let Some(tok) = bearer_for_server(server, vault) {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let resp = req
        .send_json(body)
        .with_context(|| format!("Streamable HTTP MCP call `{method}` to {}", server.name))?;
    let ct = resp.content_type().to_ascii_lowercase();
    let text = resp.into_string().unwrap_or_default();
    let parsed: Value = if ct.contains("text/event-stream") {
        // Parse Streamable HTTP SSE envelope (`data: {...}`).
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != "[DONE]")
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .next_back()
            .unwrap_or(Value::Null)
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    if let Some(err) = parsed.get("error") {
        bail!("MCP error from `{}`: {}", server.name, err);
    }
    Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
}

/// Probe a Streamable HTTP MCP server (`initialize` + `tools/list`).
pub fn probe_http_server(
    server: &UserMcpServer,
    vault: &dyn SecretVault,
) -> anyhow::Result<Vec<RemoteMcpTool>> {
    let _ = post_jsonrpc(
        server,
        vault,
        "initialize",
        json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "taskmaster", "version": env!("CARGO_PKG_VERSION") }
        }),
    );
    let result = post_jsonrpc(server, vault, "tools/list", json!({}))?;
    let tools = result["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value::<RemoteMcpTool>(v).ok())
        .collect();
    Ok(tools)
}

/// Invoke one tool on a Streamable HTTP MCP server (`tools/call`).
pub fn call_http_tool(
    server: &UserMcpServer,
    vault: &dyn SecretVault,
    tool_name: &str,
    arguments: Value,
) -> anyhow::Result<Value> {
    post_jsonrpc(
        server,
        vault,
        "tools/call",
        json!({ "name": tool_name, "arguments": arguments }),
    )
}

/// MCP Hub extension aggregating all enabled project Streamable HTTP MCP servers into
/// Taskmaster's internal MCP surface so every harness (including Native Agent) can call them.
pub struct McpHubExtension {
    project: PathBuf,
    cached_tools: Mutex<Vec<(String, RemoteMcpTool)>>,
}

impl McpHubExtension {
    pub fn new(project: PathBuf) -> Self {
        Self {
            project,
            cached_tools: Mutex::new(Vec::new()),
        }
    }

    pub fn refresh(&self) {
        let vault = crate::mesh::default_vault();
        let servers: Vec<UserMcpServer> = list_mcp_servers(&self.project)
            .into_iter()
            .filter(|s| s.enabled && s.transport == "http")
            .collect();
        let mut all = Vec::new();
        for srv in servers {
            if let Ok(tools) = probe_http_server(&srv, &vault) {
                for t in tools {
                    all.push((srv.name.clone(), t));
                }
            }
        }
        *self.cached_tools.lock().unwrap() = all;
    }
}

#[async_trait::async_trait]
impl tm_dictionary::mcp::Extension for McpHubExtension {
    fn tools(&self, _grant: &tm_dictionary::mcp::Grant) -> Vec<Value> {
        self.cached_tools
            .lock()
            .unwrap()
            .iter()
            .map(|(srv, t)| {
                json!({
                    "name": format!("mcp_{srv}__{}", t.name),
                    "description": format!("[MCP:{srv}] {}", t.description),
                    "inputSchema": if t.input_schema.is_object() {
                        t.input_schema.clone()
                    } else {
                        json!({ "type": "object", "properties": {} })
                    }
                })
            })
            .collect()
    }

    async fn call(
        &self,
        _grant: &tm_dictionary::mcp::Grant,
        name: &str,
        arguments: &Value,
    ) -> Option<Value> {
        let rest = name.strip_prefix("mcp_")?;
        let (srv_name, tool_name) = rest.split_once("__")?;
        let srv_name = srv_name.to_string();
        let tool_name = tool_name.to_string();
        let args = arguments.clone();
        let project = self.project.clone();
        let res = tokio::task::spawn_blocking(move || {
            let vault = crate::mesh::default_vault();
            let servers = list_mcp_servers(&project);
            let srv = servers
                .into_iter()
                .find(|s| s.name == srv_name && s.enabled && s.transport == "http")
                .ok_or_else(|| format!("HTTP MCP server `{srv_name}` not found or disabled"))?;
            call_http_tool(&srv, &vault, &tool_name, args).map_err(|e| format!("{e:#}"))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(val) => Some(val),
            Err(msg) => Some(json!({
                "isError": true,
                "content": [{ "type": "text", "text": msg }]
            })),
        }
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_user::McpOAuthConfig;
    use std::collections::BTreeMap;

    #[test]
    fn oauth_pkce_generates_valid_s256_authorize_url() {
        let srv = UserMcpServer {
            name: "linear".into(),
            transport: "http".into(),
            command: String::new(),
            args: vec![],
            url: Some("https://mcp.linear.app/mcp".into()),
            headers: BTreeMap::new(),
            oauth: Some(McpOAuthConfig {
                authorization_url: "https://linear.app/oauth/authorize".into(),
                token_url: "https://api.linear.app/oauth/token".into(),
                client_id: "tm-cli".into(),
                scopes: vec!["read".into(), "write".into()],
            }),
            oauth_connected: false,
            env: BTreeMap::new(),
            secret_env_keys: vec![],
            roles: vec![],
            enabled: true,
            require_approval: true,
        };
        let (url, state) = start_oauth(&srv, "http://127.0.0.1:8737/api/mcp/oauth/callback").unwrap();
        assert!(url.starts_with("https://linear.app/oauth/authorize?"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains(&format!("state={state}")));
    }
}
