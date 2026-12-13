//! User-configured MCP servers offered per role under the approval policy (Item 4.4).
//!
//! Server definitions live in `.taskmaster/mcp_servers.json`. Any secret environment variables
//! (e.g. Sentry/Linear/DB tokens) are stored in [`crate::secrets::OsKeychain`] rather than
//! written into the JSON file or returned to the browser.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::secrets::SecretVault;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthConfig {
    #[serde(default)]
    pub authorization_url: String,
    #[serde(default)]
    pub token_url: String,
    pub client_id: String,
    #[serde(default)]
    pub has_client_secret: bool,
    #[serde(default)]
    pub scopes: Vec<String>,
}

fn default_transport() -> String {
    "stdio".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserMcpServer {
    pub name: String,
    /// `"stdio"` (default), `"http"` (Streamable HTTP MCP server), or `"sse"` (Legacy HTTP+SSE MCP server).
    #[serde(default = "default_transport")]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// HTTP/SSE endpoint URL when `transport == "http"` or `"sse"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Non-secret HTTP headers for Streamable HTTP servers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Optional OAuth 2.1 PKCE metadata for Streamable HTTP servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<McpOAuthConfig>,
    /// Dynamically computed: whether an OAuth access token is vaulted in OS keychain.
    #[serde(default)]
    pub oauth_connected: bool,
    /// Non-secret environment variables.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Names of secret environment variables whose values live in the OS keychain.
    #[serde(default)]
    pub secret_env_keys: Vec<String>,
    /// Roles allowed to see this server (`planner`, `worker`, `mid`, `master`, `reviewer`, `verifier`).
    /// Empty means all roles except `verifier`.
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub require_approval: bool,
    /// When true, tools stay deferred behind `mcp_search_tools` / `mcp_call_tool` (Context Diet).
    #[serde(default)]
    pub lazy: bool,
    /// When true on a `stdio` server, route tool calls through `tm-daemon`'s Hub instead of spawning per-worker processes.
    #[serde(default)]
    pub pooled: bool,
    /// Optional SHA-256 fingerprint of the last approved `tools/list` schema for rug-pull detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_schema_hash: Option<String>,
    /// Optional preset or server note shown in Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl UserMcpServer {
    pub fn is_remote(&self) -> bool {
        matches!(self.transport.as_str(), "http" | "sse")
    }

    pub fn uses_hub(&self) -> bool {
        self.enabled && (self.is_remote() || self.pooled)
    }
}

fn default_true() -> bool {
    true
}

fn store_path(project: &Path) -> PathBuf {
    project.join(".taskmaster").join("mcp_servers.json")
}

pub fn list(project: &Path) -> Vec<UserMcpServer> {
    let Ok(bytes) = std::fs::read(store_path(project)) else { return Vec::new() };
    let mut servers: Vec<UserMcpServer> = serde_json::from_slice(&bytes).unwrap_or_default();
    let vault = crate::mesh::default_vault();
    for srv in &mut servers {
        if srv.transport.trim().is_empty() {
            srv.transport = "stdio".into();
        }
        srv.oauth_connected = vault
            .get("taskmaster-mcp-oauth", &srv.name)
            .ok()
            .flatten()
            .is_some_and(|v| !v.trim().is_empty());
        if let Some(ref mut oauth) = srv.oauth {
            oauth.has_client_secret = vault
                .get("taskmaster-mcp-oauth-client", &srv.name)
                .ok()
                .flatten()
                .is_some_and(|v| !v.trim().is_empty());
        }
    }
    servers
}

fn save_all(project: &Path, servers: &[UserMcpServer]) -> anyhow::Result<()> {
    let path = store_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(servers)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Add or update a user MCP server, saving any provided `secret_env` entries into `vault`.
pub fn upsert(
    project: &Path,
    vault: &dyn SecretVault,
    server: UserMcpServer,
    secret_env: &BTreeMap<String, String>,
) -> anyhow::Result<UserMcpServer> {
    upsert_with_client_secret(project, vault, server, secret_env, None)
}

pub fn upsert_with_client_secret(
    project: &Path,
    vault: &dyn SecretVault,
    mut server: UserMcpServer,
    secret_env: &BTreeMap<String, String>,
    oauth_client_secret: Option<&str>,
) -> anyhow::Result<UserMcpServer> {
    let name = server.name.trim().to_string();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        anyhow::bail!("MCP server name must be alphanumeric with `-` or `_`");
    }
    let transport = match server.transport.trim().to_ascii_lowercase().as_str() {
        "http" | "streamable-http" => "http".to_string(),
        "sse" | "http-sse" | "http+sse" => "sse".to_string(),
        _ => "stdio".to_string(),
    };
    server.transport = transport.clone();
    if matches!(transport.as_str(), "http" | "sse") {
        let Some(url) = server.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
            anyhow::bail!("{} MCP server requires a `url`", transport.to_ascii_uppercase());
        };
        if !crate::mesh::is_allowed_node_url(url) {
            anyhow::bail!("{} MCP server URL must use https://, Tailscale, or localhost", transport.to_ascii_uppercase());
        }
        server.url = Some(url.to_string());
    } else if server.command.trim().is_empty() {
        anyhow::bail!("MCP server command cannot be empty");
    }
    if let Some(sec) = oauth_client_secret.map(str::trim).filter(|s| !s.is_empty()) {
        crate::secrets::register_secret(sec);
        vault.set("taskmaster-mcp-oauth-client", &name, sec)?;
    }
    if let Some(ref mut oauth) = server.oauth {
        oauth.has_client_secret = vault
            .get("taskmaster-mcp-oauth-client", &name)
            .ok()
            .flatten()
            .is_some_and(|v| !v.trim().is_empty());
    }
    server.oauth_connected = vault
        .get("taskmaster-mcp-oauth", &name)
        .ok()
        .flatten()
        .is_some_and(|v| !v.trim().is_empty());
    server.name = name.clone();
    let mut moved_secrets = secret_env.clone();
    server.headers = vault_secret_headers(&server.headers, &mut moved_secrets);
    for (k, v) in &moved_secrets {
        if !v.trim().is_empty() {
            crate::secrets::register_secret(v);
            vault.set("taskmaster-mcp", &format!("{name}:{k}"), v)?;
            if !server.secret_env_keys.contains(k) {
                server.secret_env_keys.push(k.clone());
            }
        }
    }
    server.secret_env_keys.sort();
    server.secret_env_keys.dedup();
    let mut list = list(project);
    if let Some(existing) = list.iter_mut().find(|s| s.name == server.name) {
        for k in &existing.secret_env_keys {
            if !server.secret_env_keys.contains(k) {
                server.secret_env_keys.push(k.clone());
            }
        }
        server.secret_env_keys.sort();
        server.secret_env_keys.dedup();
        if server.pinned_schema_hash.is_none() {
            server.pinned_schema_hash = existing.pinned_schema_hash.clone();
        }
        if server.description.is_none() {
            server.description = existing.description.clone();
        }
        *existing = server.clone();
    } else {
        list.push(server.clone());
    }
    save_all(project, &list)?;
    invalidate_health(project, &name);
    Ok(server)
}

pub fn remove(project: &Path, vault: &dyn SecretVault, name: &str) -> anyhow::Result<bool> {
    let mut servers = list(project);
    let before = servers.len();
    if let Some(existing) = servers.iter().find(|s| s.name == name) {
        for k in &existing.secret_env_keys {
            let _ = vault.delete("taskmaster-mcp", &format!("{name}:{k}"));
        }
        let _ = vault.delete("taskmaster-mcp-oauth", name);
        let _ = vault.delete("taskmaster-mcp-oauth-client", name);
    }
    servers.retain(|s| s.name != name);
    save_all(project, &servers)?;
    invalidate_health(project, name);
    Ok(servers.len() != before)
}

/// Pin (or clear) the approved `tools/list` SHA-256 fingerprint for an MCP server.
pub fn pin_schema_hash(project: &Path, name: &str, hash: Option<String>) -> anyhow::Result<Option<UserMcpServer>> {
    let mut servers = list(project);
    let Some(srv) = servers.iter_mut().find(|s| s.name == name) else {
        return Ok(None);
    };
    srv.pinned_schema_hash = hash.map(|h| h.trim().to_string()).filter(|h| !h.is_empty());
    let updated = srv.clone();
    save_all(project, &servers)?;
    Ok(Some(updated))
}

// UI polls and relay snapshots × configured servers. A status lookup never opens a
// connection. The generation handle keeps late checks from reviving a removed server.
#[derive(Default)]
struct Observation {
    checked: Option<Instant>,
    schema: Option<String>,
    auth_failed: bool,
    signed_in: bool,
}

type HealthMap = HashMap<(PathBuf, String), Arc<Mutex<Observation>>>;

fn observations() -> &'static Mutex<HealthMap> {
    static CACHE: OnceLock<Mutex<HealthMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn invalidate_health(project: &Path, name: &str) {
    observations().lock().unwrap().remove(&(project.to_owned(), name.to_owned()));
}

pub fn connector_health_label(project: &Path, server: &UserMcpServer) -> &'static str {
    if !server.enabled {
        return "disabled";
    }
    if server.oauth.is_some() && !server.oauth_connected {
        return "needs sign-in";
    }
    let entry = observations().lock().unwrap().get(&(project.to_owned(), server.name.clone())).cloned();
    let Some(entry) = entry else { return "not checked" };
    let state = entry.lock().unwrap();
    if state.signed_in != server.oauth_connected
        || state.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(900))
    {
        return "not checked";
    }
    if state.auth_failed {
        return "needs sign-in";
    }
    match &state.schema {
        None => "unreachable",
        Some(hash) if server.pinned_schema_hash.as_ref().is_some_and(|pin| pin != hash) => "tools changed",
        Some(_) => "connected",
    }
}

pub fn check_connector(project: &Path, server: &UserMcpServer) -> anyhow::Result<crate::mcp_http::ProbeOutcome> {
    anyhow::ensure!(server.enabled, "Connector is disabled.");
    let entry = Arc::new(Mutex::new(Observation::default()));
    observations().lock().unwrap().insert((project.to_owned(), server.name.clone()), entry.clone());
    let vault = crate::mesh::default_vault();
    let result = crate::mcp_http::probe_server(server, &vault);
    *entry.lock().unwrap() = Observation {
        signed_in: server.oauth_connected,
        checked: Some(Instant::now()),
        schema: result.as_ref().ok().map(|outcome| outcome.schema_hash.clone()),
        auth_failed: result.as_ref().is_err_and(|err| err.is::<crate::mcp_http::SignInRequired>()),
    };
    result
}

pub fn connector_summaries(project: &Path) -> Vec<serde_json::Value> {
    list(project).iter().map(|server| serde_json::json!({
        "name": server.name,
        "health": connector_health_label(project, server),
    })).collect()
}

/// Classifications and reviewed drafts belong to a specific service in a project.
/// Do not put paths, arguments or URLs in the card or the classification file.
pub fn connector_id(project: &Path, server: &UserMcpServer) -> String {
    use sha2::{Digest, Sha256};
    let identity = (&server.name, &server.transport, &server.url, &server.command, &server.args);
    let mut hash = Sha256::new();
    hash.update(project.as_os_str().as_encoded_bytes());
    hash.update(serde_json::to_vec(&identity).expect("serializable MCP identity"));
    format!("{:x}", hash.finalize())
}

pub fn tool_class(
    scope: &str,
    server: &UserMcpServer,
    tool: &str,
    schema_hash: &str,
) -> crate::bot_cards::ToolClassEntry {
    tool_classes(scope, server, [tool], schema_hash).pop().unwrap()
}

pub fn tool_classes<'a>(
    scope: &str,
    server: &UserMcpServer,
    tools: impl IntoIterator<Item = &'a str>,
    schema_hash: &str,
) -> Vec<crate::bot_cards::ToolClassEntry> {
    // Compare the configured endpoint once per probe. A matching name alone grants nothing.
    let trusted = crate::mcp_registry::preset_by_id(&server.name).is_some_and(|p| {
        server.transport == p.transport && server.url.as_deref() == p.url
            && server.command == p.command.unwrap_or_default() && server.args == p.args
    });
    let defaults = tools.into_iter().map(|tool| {
        let preset = if trusted { crate::mcp_registry::preset_tool_classification(&server.name, tool) } else { None };
        (tool, preset)
    });
    let mut classes = crate::bot_cards::ToolClassStore::global().resolve_many(scope, defaults, Some(schema_hash));
    for class in &mut classes {
        class.server.clone_from(&server.name);
    }
    classes
}

pub fn bot_servers(project: &Path, bot_id: &str) -> Vec<UserMcpServer> {
    let Some(bot) = crate::bots::BotStore::global().get(bot_id) else { return Vec::new() };
    servers_for_role(project, "worker").into_iter()
        .filter(|s| bot.custom_mcps.iter().any(|grant| grant == "*" || grant.eq_ignore_ascii_case(&s.name)))
        .collect()
}

pub fn bot_server(project: &Path, bot_id: &str, name: &str) -> Option<UserMcpServer> {
    bot_servers(project, bot_id).into_iter().find(|s| s.name == name)
}

/// Persist an auto-registered OAuth `client_id` (from RFC 7591 DCR or CIMD) alongside any client secret.
pub fn save_registered_oauth(
    project: &Path,
    vault: &dyn SecretVault,
    name: &str,
    auth_url: &str,
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> anyhow::Result<()> {
    let mut servers = list(project);
    let Some(srv) = servers.iter_mut().find(|s| s.name == name) else {
        anyhow::bail!("MCP server `{name}` not found");
    };
    let mut oauth = srv.oauth.clone().unwrap_or(McpOAuthConfig {
        authorization_url: auth_url.to_string(),
        token_url: token_url.to_string(),
        client_id: String::new(),
        has_client_secret: false,
        scopes: vec![],
    });
    if oauth.authorization_url.trim().is_empty() {
        oauth.authorization_url = auth_url.to_string();
    }
    if oauth.token_url.trim().is_empty() {
        oauth.token_url = token_url.to_string();
    }
    oauth.client_id = client_id.trim().to_string();
    if let Some(sec) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
        crate::secrets::register_secret(sec);
        vault.set("taskmaster-mcp-oauth-client", name, sec)?;
        oauth.has_client_secret = true;
    }
    srv.oauth = Some(oauth);
    save_all(project, &servers)?;
    Ok(())
}

/// Filter enabled MCP servers permitted for `role`.
pub fn servers_for_role(project: &Path, role: &str) -> Vec<UserMcpServer> {
    let role_l = role.trim().to_ascii_lowercase();
    list(project)
        .into_iter()
        .filter(|s| {
            if !s.enabled {
                return false;
            }
            if s.roles.is_empty() {
                role_l != "verifier"
            } else {
                s.roles.iter().any(|r| r.eq_ignore_ascii_case(&role_l))
            }
        })
        .collect()
}

/// Expand `${NAME}`, `${NAME:-default}`, and `${env:NAME}` references without mutating the
/// stored JSON template. Returns `Err(missing_var_name)` if a referenced variable is unset and
/// has no fallback default.
pub fn expand_env_refs_with<F>(input: &str, lookup: &F) -> Result<String, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("${") {
        out.push_str(&rest[..idx]);
        let after_open = &rest[idx + 2..];
        let Some(end) = after_open.find('}') else {
            out.push_str(&rest[idx..]);
            return Ok(out);
        };
        let expr = &after_open[..end];
        let (var_name, default_val) = if let Some(stripped) = expr.strip_prefix("env:") {
            (stripped.trim(), None)
        } else if let Some((name, def)) = expr.split_once(":-") {
            (name.trim(), Some(def))
        } else {
            (expr.trim(), None)
        };
        let valid_name = !var_name.is_empty()
            && var_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid_name {
            out.push_str(&rest[idx..idx + 2 + end + 1]);
        } else if let Some(val) = lookup(var_name).filter(|v| !v.is_empty()) {
            out.push_str(&val);
        } else if let Some(def) = default_val {
            out.push_str(def);
        } else {
            return Err(var_name.to_string());
        }
        rest = &after_open[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn expand_env_refs(input: &str) -> Result<String, String> {
    expand_env_refs_with(input, &|k| std::env::var(k).ok())
}

/// Expand `${NAME}`, checking the server's vaulted secrets in `SecretVault` before OS env vars.
pub fn expand_server_refs(
    server_name: &str,
    vault: &dyn SecretVault,
    input: &str,
) -> Result<String, String> {
    expand_env_refs_with(input, &|k| {
        if let Ok(Some(v)) = vault.get("taskmaster-mcp", &format!("{server_name}:{k}"))
            && !v.trim().is_empty()
        {
            crate::secrets::register_secret(&v);
            return Some(v);
        }
        std::env::var(k).ok()
    })
}

/// Resolve enabled user MCP servers for `role` into harness-ready specs, hydrating any
/// secret environment variables from `vault`, expanding `${VAR}` / `${env:VAR}` / `${VAR:-default}`
/// references, and registering resolved secrets for log redaction.
pub fn resolved_servers_for_role(
    project: &Path,
    vault: &dyn SecretVault,
    role: &str,
) -> Vec<tm_harness::UserMcpSpec> {
    servers_for_role(project, role)
        .into_iter()
        .filter(|srv| !matches!(srv.transport.as_str(), "http" | "sse") && !srv.pooled)
        .filter_map(|srv| {
            let command = match expand_env_refs(&srv.command) {
                Ok(c) => c,
                Err(missing) => {
                    eprintln!("taskmaster: skipping MCP server `{}` (unset env `{missing}`)", srv.name);
                    return None;
                }
            };
            let mut args = Vec::with_capacity(srv.args.len());
            for a in &srv.args {
                match expand_env_refs(a) {
                    Ok(v) => args.push(v),
                    Err(missing) => {
                        eprintln!("taskmaster: skipping MCP server `{}` (unset env `{missing}`)", srv.name);
                        return None;
                    }
                }
            }
            let mut env: Vec<(String, String)> = Vec::new();
            for (k, raw_v) in &srv.env {
                match expand_env_refs(raw_v) {
                    Ok(v) => env.push((k.clone(), v)),
                    Err(missing) => {
                        eprintln!("taskmaster: skipping MCP server `{}` (unset env `{missing}`)", srv.name);
                        return None;
                    }
                }
            }
            for key in &srv.secret_env_keys {
                if let Ok(Some(val)) = vault.get("taskmaster-mcp", &format!("{}:{key}", srv.name))
                    && !val.trim().is_empty()
                {
                    crate::secrets::register_secret(&val);
                    env.push((key.clone(), val));
                }
            }
            Some(tm_harness::UserMcpSpec {
                name: srv.name,
                command,
                args,
                env,
            })
        })
        .collect()
}

/// Summary of an MCP server found in another local coding agent's configuration (never exposes
/// secret values to HTTP callers).
#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredAgentMcp {
    pub name: String,
    pub source: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub env_keys: Vec<String>,
    pub already_added: bool,
}

#[derive(Debug, Clone)]
struct RawDiscoveredMcp {
    meta: DiscoveredAgentMcp,
    env: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
}

fn looks_secret_key(k: &str) -> bool {
    let lower = k.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("key")
        || lower.contains("pass")
        || lower.contains("auth")
}

/// True when an HTTP header name can carry credentials, cookies, or request signatures.
pub fn looks_secret_header_name(k: &str) -> bool {
    let lower = k.trim().to_ascii_lowercase();
    looks_secret_key(&lower)
        || lower.contains("cookie")
        || lower.contains("signature")
        || lower.ends_with("-sig")
        || lower == "sig"
}

fn vault_secret_headers(
    raw_headers: &BTreeMap<String, String>,
    secret_env: &mut BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut sanitized = BTreeMap::new();
    for (hk, hv) in raw_headers {
        let trimmed = hv.trim();
        if looks_secret_header_name(hk) && !hv.contains("${") && !trimmed.is_empty() {
            let clean_key: String = hk
                .trim()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
                .collect();
            let env_key = format!("HEADER_{clean_key}");
            if let Some(bearer) = trimmed.strip_prefix("Bearer ").or_else(|| trimmed.strip_prefix("bearer ")) {
                let tok = bearer.trim();
                if !tok.is_empty() {
                    secret_env.insert(env_key.clone(), tok.to_string());
                    sanitized.insert(hk.clone(), format!("Bearer ${{{env_key}}}"));
                    continue;
                }
            } else {
                secret_env.insert(env_key.clone(), trimmed.to_string());
                sanitized.insert(hk.clone(), format!("${{{env_key}}}"));
                continue;
            }
        }
        sanitized.insert(hk.clone(), hv.clone());
    }
    sanitized
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn collect_json_mcp_map(
    map: &serde_json::Map<String, serde_json::Value>,
    source: &str,
    existing: &std::collections::HashSet<String>,
    out: &mut Vec<RawDiscoveredMcp>,
) {
    for (name, val) in map {
        let Some(obj) = val.as_object() else { continue };
        let url = obj
            .get("url")
            .or_else(|| obj.get("serverUrl"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let command = obj
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if url.is_none() && command.is_none() {
            continue;
        }
        let transport = if url.is_some() { "http" } else { "stdio" }.to_string();
        let args: Vec<String> = obj
            .get("args")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let mut env = BTreeMap::new();
        if let Some(env_obj) = obj.get("env").and_then(|v| v.as_object()) {
            for (k, v) in env_obj {
                if let Some(s) = v.as_str() {
                    env.insert(k.clone(), s.to_string());
                }
            }
        }
        let mut headers = BTreeMap::new();
        if let Some(hdr_obj) = obj.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in hdr_obj {
                if let Some(s) = v.as_str() {
                    headers.insert(k.clone(), s.to_string());
                }
            }
        }
        let env_keys: Vec<String> = env.keys().cloned().collect();
        out.push(RawDiscoveredMcp {
            meta: DiscoveredAgentMcp {
                name: name.clone(),
                source: source.to_string(),
                transport,
                command,
                args,
                url,
                env_keys,
                already_added: existing.contains(name),
            },
            env,
            headers,
        });
    }
}

fn scan_agent_mcps(project: &Path, home: Option<&Path>) -> Vec<RawDiscoveredMcp> {
    let existing: std::collections::HashSet<String> = list(project).into_iter().map(|s| s.name).collect();
    let mut found = Vec::new();
    let mut json_sources: Vec<(&str, PathBuf)> = vec![("project .mcp.json", project.join(".mcp.json"))];
    if let Some(h) = home {
        json_sources.push(("Claude Code", h.join(".claude.json")));
        json_sources.push(("Cursor", h.join(".cursor").join("mcp.json")));
        json_sources.push(("Antigravity", h.join(".gemini").join("antigravity").join("mcp_config.json")));
    }
    for (label, path) in json_sources {
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
        if let Some(map) = val.get("mcpServers").and_then(|v| v.as_object()) {
            collect_json_mcp_map(map, label, &existing, &mut found);
        }
        if label == "Claude Code"
            && let Some(projects) = val.get("projects").and_then(|v| v.as_object())
        {
            for pval in projects.values() {
                if let Some(map) = pval.get("mcpServers").and_then(|v| v.as_object()) {
                    collect_json_mcp_map(map, "Claude Code", &existing, &mut found);
                }
            }
        }
    }
    if let Some(h) = home {
        let codex_path = h.join(".codex").join("config.toml");
        if let Ok(raw) = std::fs::read_to_string(&codex_path) {
            parse_codex_toml_mcps(&raw, &existing, &mut found);
        }
    }
    // Deduplicate by (source, name) keeping first match.
    let mut seen = std::collections::HashSet::new();
    found.retain(|item| seen.insert((item.meta.source.clone(), item.meta.name.clone())));
    found
}

fn parse_codex_toml_mcps(
    toml_text: &str,
    existing: &std::collections::HashSet<String>,
    out: &mut Vec<RawDiscoveredMcp>,
) {
    let mut cur_name: Option<String> = None;
    let mut cur_in_env = false;
    let mut cur_cmd: Option<String> = None;
    let mut cur_url: Option<String> = None;
    let mut cur_args: Vec<String> = Vec::new();
    let mut cur_env = BTreeMap::new();
    let flush = |name_opt: &mut Option<String>,
                 cmd: &mut Option<String>,
                 url: &mut Option<String>,
                 args: &mut Vec<String>,
                 env: &mut BTreeMap<String, String>,
                 out: &mut Vec<RawDiscoveredMcp>| {
        if let Some(name) = name_opt.take()
            && (cmd.is_some() || url.is_some())
        {
            let transport = if url.is_some() { "http" } else { "stdio" }.to_string();
            let env_keys = env.keys().cloned().collect();
            out.push(RawDiscoveredMcp {
                meta: DiscoveredAgentMcp {
                    name: name.clone(),
                    source: "Codex".into(),
                    transport,
                    command: cmd.take(),
                    args: std::mem::take(args),
                    url: url.take(),
                    env_keys,
                    already_added: existing.contains(&name),
                },
                env: std::mem::take(env),
                headers: BTreeMap::new(),
            });
        }
        *cmd = None;
        *url = None;
        args.clear();
        env.clear();
    };
    for line in toml_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let section = trimmed[1..trimmed.len() - 1].trim();
            if let Some(rest) = section.strip_prefix("mcp_servers.") {
                if let Some((srv, sub)) = rest.split_once('.') {
                    if cur_name.as_deref() != Some(srv) {
                        flush(&mut cur_name, &mut cur_cmd, &mut cur_url, &mut cur_args, &mut cur_env, out);
                        cur_name = Some(srv.trim_matches('"').to_string());
                    }
                    cur_in_env = sub.trim() == "env";
                } else {
                    flush(&mut cur_name, &mut cur_cmd, &mut cur_url, &mut cur_args, &mut cur_env, out);
                    cur_name = Some(rest.trim_matches('"').to_string());
                    cur_in_env = false;
                }
            } else {
                flush(&mut cur_name, &mut cur_cmd, &mut cur_url, &mut cur_args, &mut cur_env, out);
                cur_in_env = false;
            }
            continue;
        }
        if cur_name.is_none() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().trim_matches('"');
            let val = v.trim();
            if cur_in_env {
                cur_env.insert(key.to_string(), val.trim_matches('"').to_string());
            } else if key == "command" {
                cur_cmd = Some(val.trim_matches('"').to_string());
            } else if key == "url" {
                cur_url = Some(val.trim_matches('"').to_string());
            } else if key == "args"
                && val.starts_with('[')
                && val.ends_with(']')
                && let Ok(arr) = serde_json::from_str::<Vec<String>>(val)
            {
                cur_args = arr;
            }
        }
    }
    flush(&mut cur_name, &mut cur_cmd, &mut cur_url, &mut cur_args, &mut cur_env, out);
}

/// List MCP servers discovered in installed coding CLIs without exposing secret values.
pub fn discover_agent_mcps(project: &Path) -> Vec<DiscoveredAgentMcp> {
    scan_agent_mcps(project, home_dir().as_deref())
        .into_iter()
        .map(|raw| raw.meta)
        .collect()
}

/// Import one discovered agent MCP server on the daemon side, moving any literal secret env/header
/// values straight into `vault` while keeping `${VAR}` templates intact.
pub fn import_agent_mcp(
    project: &Path,
    vault: &dyn SecretVault,
    name: &str,
    source: Option<&str>,
) -> anyhow::Result<UserMcpServer> {
    import_agent_mcp_from(project, home_dir().as_deref(), vault, name, source)
}

pub fn import_agent_mcp_from(
    project: &Path,
    home: Option<&Path>,
    vault: &dyn SecretVault,
    name: &str,
    source: Option<&str>,
) -> anyhow::Result<UserMcpServer> {
    let raw = scan_agent_mcps(project, home)
        .into_iter()
        .find(|item| item.meta.name == name && source.is_none_or(|s| item.meta.source == s))
        .ok_or_else(|| anyhow::anyhow!("MCP server `{name}` not found in agent configs"))?;

    let mut plain_env = BTreeMap::new();
    let mut secret_env = BTreeMap::new();
    for (k, v) in raw.env {
        if v.contains("${") || !looks_secret_key(&k) {
            plain_env.insert(k, v);
        } else {
            secret_env.insert(k, v);
        }
    }
    let headers = vault_secret_headers(&raw.headers, &mut secret_env);
    let srv = UserMcpServer {
        name: raw.meta.name,
        transport: raw.meta.transport,
        command: raw.meta.command.unwrap_or_default(),
        args: raw.meta.args,
        url: raw.meta.url,
        headers,
        oauth: None,
        oauth_connected: false,
        env: plain_env,
        secret_env_keys: vec![],
        roles: vec![],
        enabled: true,
        require_approval: true,
        lazy: false,
        pooled: false,
        pinned_schema_hash: None,
        description: None,
    };
    upsert(project, vault, srv, &secret_env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::OsKeychain;

    #[test]
    fn connector_health_is_project_scoped_and_expires() {
        let path = Path::new("health-project");
        let mut server: UserMcpServer = serde_json::from_value(serde_json::json!({"name":"news"})).unwrap();
        let status = |s: &UserMcpServer| connector_health_label(path, s);
        assert_eq!(status(&server), "not checked");
        let entry = Arc::new(Mutex::new(Observation { checked: Some(Instant::now()), ..Default::default() }));
        observations().lock().unwrap().insert((path.to_owned(), server.name.clone()), entry.clone());
        assert_eq!(status(&server), "unreachable");
        entry.lock().unwrap().auth_failed = true;
        assert_eq!(status(&server), "needs sign-in");
        entry.lock().unwrap().auth_failed = false;
        entry.lock().unwrap().schema = Some("v1".into());
        assert_eq!(status(&server), "connected");
        assert_eq!(connector_health_label(Path::new("other-project"), &server), "not checked");
        server.pinned_schema_hash = Some("v2".into());
        assert_eq!(status(&server), "tools changed");
        entry.lock().unwrap().checked = None;
        assert_eq!(status(&server), "not checked");
        server.enabled = false;
        assert_eq!(status(&server), "disabled");
        invalidate_health(path, &server.name);
    }

    #[test]
    fn filters_mcp_servers_by_role_and_keeps_secret_env_out_of_json() {
        let dir = std::env::temp_dir().join(format!("tm-mcp-user-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = OsKeychain::new(dir.join("vault.json"));

        let srv = UserMcpServer {
            name: "sentry".into(),
            transport: "stdio".into(),
            command: "npx".into(),
            url: None,
            headers: BTreeMap::new(),
            oauth: None,
            oauth_connected: false,
            args: vec!["-y".into(), "@sentry/mcp-server".into()],
            env: BTreeMap::from([("SENTRY_ORG".into(), "acme".into())]),
            secret_env_keys: vec![],
            roles: vec!["planner".into(), "reviewer".into()],
            enabled: true,
            require_approval: true,
            lazy: false,
            pooled: false,
            pinned_schema_hash: None,
            description: None,
        };
        let secrets = BTreeMap::from([("SENTRY_AUTH_TOKEN".into(), "sntrys_fake_secret_999".into())]);
        let saved = upsert(&dir, &vault, srv, &secrets).unwrap();
        assert_eq!(saved.secret_env_keys, vec!["SENTRY_AUTH_TOKEN"]);

        let raw = std::fs::read_to_string(dir.join(".taskmaster/mcp_servers.json")).unwrap();
        assert!(!raw.contains("sntrys_fake_secret_999"));
        assert_eq!(servers_for_role(&dir, "planner").len(), 1);
        assert_eq!(servers_for_role(&dir, "worker").len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expand_env_refs_supports_default_and_env_prefix_and_rejects_unset() {
        let lookup = |k: &str| match k {
            "API_HOST" => Some("mcp.internal".into()),
            _ => None,
        };
        assert_eq!(
            expand_env_refs_with("https://${API_HOST}/v1/${env:API_HOST}/${PORT:-8443}", &lookup).unwrap(),
            "https://mcp.internal/v1/mcp.internal/8443"
        );
        assert_eq!(expand_env_refs_with("${MISSING_VAR}", &lookup).unwrap_err(), "MISSING_VAR");
    }

    #[test]
    fn discover_and_import_agent_mcp_vaults_literals_and_keeps_templates() {
        let root = std::env::temp_dir().join(format!("tm-mcp-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let home = root.join("home");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        std::fs::write(
            home.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"linear":{"command":"npx","args":["-y","@linear/mcp"],"env":{"LINEAR_API_KEY":"lin_secret_xyz","WORKSPACE":"${LINEAR_WS:-eng}"}}}}"#,
        )
        .unwrap();
        let vault = OsKeychain::new(root.join("vault.json"));

        let discovered = scan_agent_mcps(&proj, Some(&home));
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].meta.name, "linear");
        assert!(!discovered[0].meta.already_added);

        let imported = import_agent_mcp_from(&proj, Some(&home), &vault, "linear", Some("Cursor")).unwrap();
        assert_eq!(imported.secret_env_keys, vec!["LINEAR_API_KEY"]);
        assert_eq!(imported.env.get("WORKSPACE").map(String::as_str), Some("${LINEAR_WS:-eng}"));
        let raw = std::fs::read_to_string(proj.join(".taskmaster/mcp_servers.json")).unwrap();
        assert!(!raw.contains("lin_secret_xyz"));
        assert_eq!(vault.get("taskmaster-mcp", "linear:LINEAR_API_KEY").unwrap().as_deref(), Some("lin_secret_xyz"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn http_header_vaulting_preserves_shape_cookies_and_non_bearer_keys() {
        let dir = std::env::temp_dir().join(format!("tm-mcp-hdrs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = OsKeychain::new(dir.join("vault.json"));

        let srv = UserMcpServer {
            name: "stripe".into(),
            transport: "http".into(),
            command: String::new(),
            url: Some("https://mcp.stripe.com".into()),
            headers: BTreeMap::from([
                ("X-API-Key".into(), "sk_live_abc123".into()),
                ("Cookie".into(), "sid=topsecret".into()),
                ("Authorization".into(), "Bearer tok_bearer_999".into()),
                ("X-Env-Header".into(), "${EXISTING_ENV}".into()),
            ]),
            oauth: None,
            oauth_connected: false,
            args: vec![],
            env: BTreeMap::new(),
            secret_env_keys: vec![],
            roles: vec!["worker".into()],
            enabled: true,
            require_approval: true,
            lazy: false,
            pooled: false,
            pinned_schema_hash: None,
            description: None,
        };
        let saved = upsert(&dir, &vault, srv, &BTreeMap::new()).unwrap();
        assert_eq!(saved.headers.get("X-API-Key").map(String::as_str), Some("${HEADER_X_API_KEY}"));
        assert_eq!(saved.headers.get("Cookie").map(String::as_str), Some("${HEADER_COOKIE}"));
        assert_eq!(
            saved.headers.get("Authorization").map(String::as_str),
            Some("Bearer ${HEADER_AUTHORIZATION}")
        );
        assert_eq!(saved.headers.get("X-Env-Header").map(String::as_str), Some("${EXISTING_ENV}"));

        let raw = std::fs::read_to_string(dir.join(".taskmaster/mcp_servers.json")).unwrap();
        assert!(!raw.contains("sk_live_abc123"));
        assert!(!raw.contains("sid=topsecret"));
        assert!(!raw.contains("tok_bearer_999"));

        assert_eq!(
            expand_server_refs("stripe", &vault, saved.headers.get("X-API-Key").unwrap()).unwrap(),
            "sk_live_abc123"
        );
        assert_eq!(
            expand_server_refs("stripe", &vault, saved.headers.get("Cookie").unwrap()).unwrap(),
            "sid=topsecret"
        );
        assert_eq!(
            expand_server_refs("stripe", &vault, saved.headers.get("Authorization").unwrap()).unwrap(),
            "Bearer tok_bearer_999"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
