//! Universal ACP Client Registry (`~/.taskmaster/acp-agents.json`).
//!
//! Lets Taskmaster plug in any Agent Client Protocol (ACP) CLI — including built-in presets
//! (`gemini`, `cursor-agent`, `kiro`, `pi`, `goose`) and arbitrary custom stdio ACP servers —
//! with optional `fs/*` and `terminal/*` capability brokering gated by [`crate::PermissionGate`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::acp::{AcpClientCaps, AcpHarness};
use crate::sandbox::resolve_binary;

const MAX_INTERNED_STRINGS: usize = 256;

static INTERN_POOL: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();

/// Intern a short bounded identifier/prefix so dynamic ACP harnesses satisfy `Harness::id() -> &'static str`.
pub(crate) fn intern_static(s: &str) -> &'static str {
    let pool = INTERN_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pool.lock().unwrap();
    if let Some(&existing) = guard.get(s) {
        return existing;
    }
    if guard.len() >= MAX_INTERNED_STRINGS {
        return "acp-custom";
    }
    let leaked: &'static str = Box::leak(s.to_string().into_boxed_str());
    guard.insert(s.to_string(), leaked);
    leaked
}

/// Configuration for one pluggable ACP agent CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AcpAgentSpec {
    /// Short lowercase identifier (letters, digits, `-`, `_`; up to 32 chars).
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Executable name on PATH or absolute path.
    pub binary: String,
    /// Arguments passed to launch ACP over stdio (e.g. `["acp"]`).
    pub args: Vec<String>,
    /// Extra environment variables passed to the agent process.
    pub env: Vec<(String, String)>,
    /// Template for how this agent prefixes MCP tool names (`{server}__`, `mcp_{server}_`, etc.).
    pub mcp_tool_prefix: String,
    /// Optional CLI flag for reasoning effort.
    pub effort_flag: Option<String>,
    /// Advertise and broker `fs/read_text_file` & `fs/write_text_file` through `PermissionGate`.
    pub fs_capability: bool,
    /// Advertise and broker `terminal/*` through `PermissionGate`.
    pub terminal_capability: bool,
    /// Whether this agent is enabled for lookup by [`resolve_harness`].
    pub enabled: bool,
    /// Short description shown in UI / CLI.
    pub description: String,
    /// Suggested install command shown when the binary is not on PATH.
    pub install_hint: String,
}

impl Default for AcpAgentSpec {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            binary: String::new(),
            args: vec!["acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: String::new(),
            install_hint: String::new(),
        }
    }
}

impl AcpAgentSpec {
    pub fn validate(&self) -> Result<()> {
        let id = self.id.trim();
        if id.is_empty()
            || id.len() > 32
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
            || !id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        {
            bail!("ACP agent `id` must be 1..=32 lowercase chars (a-z, 0-9, -, _) starting with a letter");
        }
        if crate::HARNESSES.contains(&id) {
            bail!("`{id}` is a built-in harness and cannot be overridden as a custom ACP agent");
        }
        if self.binary.trim().is_empty() {
            bail!("ACP agent `{id}` requires a non-empty `binary`");
        }
        for (k, _) in &self.env {
            let key = k.trim();
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                bail!("ACP agent `{id}` has invalid env variable name `{k}`");
            }
        }
        Ok(())
    }

    pub fn sanitized(mut self) -> Result<Self> {
        self.id = self.id.trim().to_ascii_lowercase();
        self.binary = self.binary.trim().to_string();
        if self.name.trim().is_empty() {
            self.name = self.id.clone();
        } else {
            self.name = self.name.trim().to_string();
        }
        if self.mcp_tool_prefix.trim().is_empty() {
            self.mcp_tool_prefix = "{server}__".into();
        }
        self.validate()?;
        Ok(self)
    }

    /// True if the agent's binary is currently discoverable on PATH.
    pub fn is_installed(&self) -> bool {
        resolve_binary(&self.binary).is_ok()
    }

    /// Build a runnable [`AcpHarness`] from this spec.
    pub fn to_harness(&self) -> Result<AcpHarness> {
        self.validate()?;
        let id = intern_static(&self.id);
        let prefix = intern_static(&self.mcp_tool_prefix);
        let effort = self.effort_flag.as_deref().filter(|s| !s.trim().is_empty()).map(intern_static);
        Ok(AcpHarness {
            id,
            binary: self.binary.clone(),
            args: self.args.clone(),
            sandbox: None,
            mcp_tool_prefix: prefix,
            effort_flag: effort,
            client_caps: AcpClientCaps {
                fs: self.fs_capability,
                terminal: self.terminal_capability,
            },
            env: self.env.clone(),
        })
    }
}

/// Curated presets for major community ACP coding CLIs.
pub fn preset_specs() -> Vec<AcpAgentSpec> {
    vec![
        AcpAgentSpec {
            id: "gemini".into(),
            name: "Gemini CLI (ACP)".into(),
            binary: "gemini".into(),
            args: vec!["--experimental-acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: "Google Gemini CLI over Agent Client Protocol".into(),
            install_hint: "npm install -g @google/gemini-cli".into(),
        },
        AcpAgentSpec {
            id: "cursor-agent".into(),
            name: "Cursor Agent (ACP)".into(),
            binary: "cursor-agent".into(),
            args: vec!["acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: "Cursor CLI agent speaking ACP over stdio".into(),
            install_hint: "curl https://cursor.com/install -fsS | bash".into(),
        },
        AcpAgentSpec {
            id: "kiro".into(),
            name: "Kiro CLI (ACP)".into(),
            binary: "kiro-cli".into(),
            args: vec!["acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: "AWS Kiro CLI over Agent Client Protocol".into(),
            install_hint: "curl -fsSL https://cli.kiro.dev/install | bash".into(),
        },
        AcpAgentSpec {
            id: "pi".into(),
            name: "Pi Coding Agent (ACP)".into(),
            binary: "pi".into(),
            args: vec!["--acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: "Minimalist Pi coding agent over ACP".into(),
            install_hint: "npm install -g @mariozechner/pi-coding-agent".into(),
        },
        AcpAgentSpec {
            id: "goose".into(),
            name: "Goose (ACP)".into(),
            binary: "goose".into(),
            args: vec!["acp".into()],
            env: Vec::new(),
            mcp_tool_prefix: "{server}__".into(),
            effort_flag: None,
            fs_capability: true,
            terminal_capability: true,
            enabled: true,
            description: "Block Goose coding agent over ACP".into(),
            install_hint: "curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash".into(),
        },
    ]
}

/// Default config path (`~/.taskmaster/acp-agents.json`).
pub fn registry_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(".taskmaster").join("acp-agents.json"))
}

pub fn load_custom_agents_at(path: &Path) -> Vec<AcpAgentSpec> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<AcpAgentSpec>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.sanitized().ok())
        .collect()
}

pub fn save_custom_agents_at(path: &Path, agents: &[AcpAgentSpec]) -> Result<()> {
    let mut clean = Vec::with_capacity(agents.len());
    for a in agents {
        clean.push(a.clone().sanitized()?);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(&clean)?;
    std::fs::write(path, body).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

pub fn load_custom_agents() -> Vec<AcpAgentSpec> {
    registry_path().map(|p| load_custom_agents_at(&p)).unwrap_or_default()
}

pub fn upsert_custom_agent(spec: AcpAgentSpec) -> Result<Vec<AcpAgentSpec>> {
    let path = registry_path().context("HOME is not set")?;
    upsert_custom_agent_at(&path, spec)
}

pub fn upsert_custom_agent_at(path: &Path, spec: AcpAgentSpec) -> Result<Vec<AcpAgentSpec>> {
    let clean = spec.sanitized()?;
    let mut list = load_custom_agents_at(path);
    if let Some(existing) = list.iter_mut().find(|a| a.id == clean.id) {
        *existing = clean;
    } else {
        list.push(clean);
    }
    save_custom_agents_at(path, &list)?;
    Ok(list)
}

pub fn delete_custom_agent(id: &str) -> Result<Vec<AcpAgentSpec>> {
    let path = registry_path().context("HOME is not set")?;
    delete_custom_agent_at(&path, id)
}

pub fn delete_custom_agent_at(path: &Path, id: &str) -> Result<Vec<AcpAgentSpec>> {
    let target = id.trim().to_ascii_lowercase();
    let mut list = load_custom_agents_at(path);
    list.retain(|a| a.id != target);
    save_custom_agents_at(path, &list)?;
    Ok(list)
}

/// Merged list of user-configured ACP agents plus any non-overridden built-in presets.
pub fn all_agents() -> Vec<AcpAgentSpec> {
    let mut out = load_custom_agents();
    for preset in preset_specs() {
        if !out.iter().any(|a| a.id == preset.id) {
            out.push(preset);
        }
    }
    out
}

/// Resolve an enabled ACP agent by `id` (custom entries override presets; presets only resolve when installed
/// unless explicitly saved in `~/.taskmaster/acp-agents.json`).
pub fn resolve_harness(id: &str) -> Option<Result<AcpHarness>> {
    let target = id.trim().to_ascii_lowercase();
    if let Some(custom) = load_custom_agents().into_iter().find(|a| a.id == target) {
        if !custom.enabled {
            return None;
        }
        return Some(custom.to_harness());
    }
    if let Some(preset) = preset_specs().into_iter().find(|a| a.id == target) {
        if preset.enabled && preset.is_installed() {
            return Some(preset.to_harness());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid_and_distinct_from_builtin_harnesses() {
        let presets = preset_specs();
        assert!(presets.len() >= 5);
        for p in &presets {
            p.validate().expect("preset valid");
            assert!(!crate::HARNESSES.contains(&p.id.as_str()));
            assert!(p.fs_capability);
            assert!(p.terminal_capability);
        }
    }

    #[test]
    fn custom_agent_persistence_validates_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("tm-acp-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("acp-agents.json");

        // Rejects built-in harness collision.
        let bad = AcpAgentSpec { id: "claude".into(), binary: "claude".into(), ..Default::default() };
        assert!(upsert_custom_agent_at(&path, bad).is_err());

        // Saves and builds runnable AcpHarness.
        let spec = AcpAgentSpec {
            id: "my-acp".into(),
            name: "My Custom ACP".into(),
            binary: "sh".into(),
            args: vec!["-c".into(), "true".into()],
            env: vec![("FOO".into(), "bar".into())],
            mcp_tool_prefix: "{server}__".into(),
            fs_capability: true,
            terminal_capability: true,
            ..Default::default()
        };
        let list = upsert_custom_agent_at(&path, spec).unwrap();
        assert_eq!(list.len(), 1);
        let loaded = load_custom_agents_at(&path);
        assert_eq!(loaded, list);
        let h = loaded[0].to_harness().unwrap();
        assert_eq!(h.id, "my-acp");
        assert!(h.client_caps.fs);
        assert!(h.client_caps.terminal);

        let after_del = delete_custom_agent_at(&path, "my-acp").unwrap();
        assert!(after_del.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
