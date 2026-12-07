//! User-configured MCP servers offered per role under the approval policy (Item 4.4).
//!
//! Server definitions live in `.taskmaster/mcp_servers.json`. Any secret environment variables
//! (e.g. Sentry/Linear/DB tokens) are stored in [`crate::secrets::OsKeychain`] rather than
//! written into the JSON file or returned to the browser.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::secrets::SecretVault;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthConfig {
    pub authorization_url: String,
    pub token_url: String,
    pub client_id: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

fn default_transport() -> String {
    "stdio".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserMcpServer {
    pub name: String,
    /// `"stdio"` (default) or `"http"` (Streamable HTTP MCP server).
    #[serde(default = "default_transport")]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Streamable HTTP endpoint URL when `transport == "http"`.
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
    mut server: UserMcpServer,
    secret_env: &BTreeMap<String, String>,
) -> anyhow::Result<UserMcpServer> {
    let name = server.name.trim().to_string();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        anyhow::bail!("MCP server name must be alphanumeric with `-` or `_`");
    }
    let transport = match server.transport.trim().to_ascii_lowercase().as_str() {
        "http" | "streamable-http" => "http".to_string(),
        _ => "stdio".to_string(),
    };
    server.transport = transport.clone();
    if transport == "http" {
        let Some(url) = server.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else {
            anyhow::bail!("HTTP MCP server requires a `url`");
        };
        if !crate::mesh::is_allowed_node_url(url) {
            anyhow::bail!("HTTP MCP server URL must use https://, Tailscale, or localhost");
        }
        server.url = Some(url.to_string());
    } else if server.command.trim().is_empty() {
        anyhow::bail!("MCP server command cannot be empty");
    }
    server.oauth_connected = vault
        .get("taskmaster-mcp-oauth", &name)
        .ok()
        .flatten()
        .is_some_and(|v| !v.trim().is_empty());
    server.name = name.clone();
    for (k, v) in secret_env {
        if !v.trim().is_empty() {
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
        *existing = server.clone();
    } else {
        list.push(server.clone());
    }
    save_all(project, &list)?;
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
    }
    servers.retain(|s| s.name != name);
    save_all(project, &servers)?;
    Ok(servers.len() != before)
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

/// Resolve enabled user MCP servers for `role` into harness-ready specs, hydrating any
/// secret environment variables from `vault` and registering them for log redaction.
pub fn resolved_servers_for_role(
    project: &Path,
    vault: &dyn SecretVault,
    role: &str,
) -> Vec<tm_harness::UserMcpSpec> {
    servers_for_role(project, role)
        .into_iter()
        .filter(|srv| srv.transport != "http")
        .map(|srv| {
            let mut env: Vec<(String, String)> =
                srv.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            for key in &srv.secret_env_keys {
                if let Ok(Some(val)) = vault.get("taskmaster-mcp", &format!("{}:{key}", srv.name))
                    && !val.trim().is_empty()
                {
                    crate::secrets::register_secret(&val);
                    env.push((key.clone(), val));
                }
            }
            tm_harness::UserMcpSpec {
                name: srv.name,
                command: srv.command,
                args: srv.args,
                env,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::OsKeychain;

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
}
