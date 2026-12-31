//! Project worktree configuration (`taskmaster.yaml`, O1).
//!
//! Committed at the project root so every worktree gets deterministic setup, shared
//! dependency links, copied ignored files (like `.env`), and custom preview/test/archive
//! commands. Executable commands are trusted per SHA-256 hash so a cloned repository or
//! edited `setup` command always asks the person before running.

use std::fs;
use std::path::{Component, Path};
use std::process::Command;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CONFIG_FILE: &str = "taskmaster.yaml";
const TRUST_FILE: &str = "trusted_yaml.json";
const EXTRAS_FILE: &str = "project_extras.json";

/// Named project action button (`t3.json` / UI script runner parity).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectAction {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub run_on_worktree_create: bool,
    #[serde(default)]
    pub run_on_settle: bool,
    #[serde(default)]
    pub stop_on_settle: bool,
    #[serde(default)]
    pub async_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub auto_open_preview: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackedFolder {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BranchNamingConfig {
    /// `"repo_conventions" | "static_prefix" | "semantic" | "custom"`
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default)]
    pub start_from_origin: bool,
}

impl Default for BranchNamingConfig {
    fn default() -> Self {
        Self {
            mode: "repo_conventions".into(),
            prefix: None,
            instructions: None,
            start_from_origin: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectIcon {
    /// `"lucide" | "emoji" | "monogram"`
    pub kind: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Per-project actions (`t3.json` importable), extra tracked folders, branch rules, and icon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectExtras {
    pub actions: Vec<ProjectAction>,
    pub tracked_folders: Vec<TrackedFolder>,
    #[serde(default)]
    pub branch_naming: BranchNamingConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_icon: Option<ProjectIcon>,
}

pub fn load_extras(project: &Path) -> ProjectExtras {
    let path = project.join(".taskmaster").join(EXTRAS_FILE);
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_extras(project: &Path, extras: &ProjectExtras) -> anyhow::Result<ProjectExtras> {
    let dir = project.join(".taskmaster");
    fs::create_dir_all(&dir)?;
    let path = dir.join(EXTRAS_FILE);
    let mut clean = extras.clone();
    clean.tracked_folders.truncate(64);
    fs::write(&path, serde_json::to_string_pretty(&clean)?)?;
    Ok(clean)
}

pub fn find_t3_json(project: &Path) -> Option<std::path::PathBuf> {
    for rel in ["t3.json", ".t3/t3.json"] {
        let candidate = project.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Parse scripts/actions declared in `t3.json` (if present) and merge missing IDs into extras.
pub fn import_t3_actions(project: &Path) -> anyhow::Result<ProjectExtras> {
    let (extras, _) = import_t3_actions_with_warnings(project)?;
    Ok(extras)
}

/// Supported keys inside each `t3.json` script/action entry.
const SUPPORTED_T3_ACTION_KEYS: &[&str] = &[
    "id",
    "name",
    "command",
    "icon",
    "runOnWorktreeCreate",
    "runOnSettle",
    "stopOnSettle",
    "async",
    "previewUrl",
    "autoOpenPreview",
];

/// Parse `t3.json` actions and report any unsupported keys instead of silently ignoring them.
pub fn import_t3_actions_with_warnings(project: &Path) -> anyhow::Result<(ProjectExtras, Vec<String>)> {
    let mut extras = load_extras(project);
    let (actions, warnings) = t3_actions(project)?;
    for action in actions {
        if !extras.actions.iter().any(|a| a.id == action.id) {
            extras.actions.push(action);
        }
    }
    Ok((save_extras(project, &extras)?, warnings))
}

/// The actions `t3.json` names, as they are there now. Nothing is written.
pub fn t3_actions(project: &Path) -> anyhow::Result<(Vec<ProjectAction>, Vec<String>)> {
    let mut actions: Vec<ProjectAction> = Vec::new();
    let Some(t3_path) = find_t3_json(project) else {
        bail!("no t3.json found in project");
    };
    let raw = fs::read_to_string(&t3_path)?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).context("t3.json is invalid JSON")?;
    let mut warnings = Vec::new();
    if let Some(obj) = parsed.as_object() {
        for key in obj.keys() {
            if !matches!(key.as_str(), "scripts" | "actions" | "$schema" | "version" | "name") {
                warnings.push(format!("t3.json top-level key `{key}` has no effect in Taskmaster"));
            }
        }
    }
    let scripts = parsed
        .get("scripts")
        .or_else(|| parsed.get("actions"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (idx, item) in scripts.iter().enumerate() {
        let Some(name) = item.get("name").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(command) = item.get("command").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(obj) = item.as_object() {
            for key in obj.keys() {
                if !SUPPORTED_T3_ACTION_KEYS.contains(&key.as_str()) {
                    warnings.push(format!("t3.json action `{name}` key `{key}` is not supported"));
                }
            }
        }
        let id = item
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("t3-{}", idx + 1));
        if actions.iter().any(|a| a.id == id) {
            continue;
        }
        actions.push(ProjectAction {
            id,
            name: name.to_string(),
            command: command.to_string(),
            icon: item.get("icon").and_then(serde_json::Value::as_str).map(str::to_string),
            run_on_worktree_create: item.get("runOnWorktreeCreate").and_then(serde_json::Value::as_bool).unwrap_or(false),
            run_on_settle: item.get("runOnSettle").and_then(serde_json::Value::as_bool).unwrap_or(false),
            stop_on_settle: item.get("stopOnSettle").and_then(serde_json::Value::as_bool).unwrap_or(false),
            async_run: item.get("async").and_then(serde_json::Value::as_bool).unwrap_or(false),
            preview_url: item.get("previewUrl").and_then(serde_json::Value::as_str).map(str::to_string),
            auto_open_preview: item.get("autoOpenPreview").and_then(serde_json::Value::as_bool).unwrap_or(false),
        });
    }
    Ok((actions, warnings))
}

/// Canonical SHA-256 trust digest for one project action (`action_id` + exact trimmed `command`).
/// Any change to `command` produces a different hash and automatically invalidates prior trust.
pub fn action_trust_hash(action_id: &str, command: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"tm-action-v1:");
    hasher.update(action_id.trim().as_bytes());
    hasher.update(b"\n");
    hasher.update(command.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn is_action_trusted(project: &Path, action_id: &str, command: &str) -> bool {
    let h = action_trust_hash(action_id, command);
    is_trusted(project, &h)
}

pub fn trust_action(project: &Path, action_id: &str, command: &str) -> anyhow::Result<String> {
    let h = action_trust_hash(action_id, command);
    trust(project, &h)?;
    Ok(h)
}

/// Unified runnable action presented in a run thread (built-in Test / Preview + project actions).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedAction {
    pub id: String,
    pub name: String,
    pub command: String,
    /// `"finite"` (tests, scripts) or `"long_lived"` (dev servers, async previews).
    pub kind: String,
    pub source: String,
    pub hash: String,
    pub trusted: bool,
    pub run_on_worktree_create: bool,
    pub run_on_settle: bool,
    pub stop_on_settle: bool,
    pub async_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    pub auto_open_preview: bool,
}

pub fn resolved(project: &Path, act: ProjectAction, source: &str) -> ResolvedAction {
    let hash = action_trust_hash(&act.id, &act.command);
    let long_lived = act.async_run || act.preview_url.as_deref().is_some_and(|u| !u.trim().is_empty());
    ResolvedAction {
        trusted: is_trusted(project, &hash),
        id: act.id,
        name: act.name,
        command: act.command,
        kind: if long_lived { "long_lived".into() } else { "finite".into() },
        source: source.into(),
        hash,
        run_on_worktree_create: act.run_on_worktree_create,
        run_on_settle: act.run_on_settle,
        stop_on_settle: act.stop_on_settle,
        async_run: act.async_run,
        preview_url: act.preview_url.filter(|u| !u.trim().is_empty()),
        auto_open_preview: act.auto_open_preview,
    }
}

/// Build the unified list of Test, Preview, and custom ProjectActions for `project` / `worktree_cwd`.
pub fn resolved_actions(project: &Path, worktree_cwd: Option<&Path>) -> (Vec<ResolvedAction>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let loaded = load(project).ok().flatten();
    if let Some(ref l) = loaded {
        warnings.extend(l.unsupported_keys.iter().map(|k| format!("taskmaster.yaml key `{k}` is not supported")));
    }
    let cwd = worktree_cwd.filter(|p| p.is_dir()).unwrap_or(project);

    // 1. Built-in Test action (from taskmaster.yaml `test`, or first check override).
    let test_cmd = loaded
        .as_ref()
        .and_then(|l| l.config.test.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            loaded
                .as_ref()
                .and_then(|l| l.config.checks.first().map(|c| c.command.clone()))
        });
    if let Some(cmd) = test_cmd {
        let hash = action_trust_hash("tm:test", &cmd);
        let trusted = loaded.as_ref().is_some_and(|l| l.trusted) || is_trusted(project, &hash);
        out.push(ResolvedAction {
            id: "tm:test".into(),
            name: "Test".into(),
            command: cmd,
            kind: "finite".into(),
            source: "taskmaster.yaml".into(),
            hash,
            trusted,
            run_on_worktree_create: false,
            run_on_settle: false,
            stop_on_settle: false,
            async_run: false,
            preview_url: None,
            auto_open_preview: false,
        });
    }

    // 2. Built-in Preview action (from taskmaster.yaml `preview`, or detected dev command).
    let preview_cmd = loaded
        .as_ref()
        .and_then(|l| l.config.preview.clone())
        .filter(|s| !s.trim().is_empty())
        .map(|cmd| (cmd, "taskmaster.yaml"))
        .or_else(|| {
            crate::preview::dev_command_and_dir_with_token(cwd, "", "${PORT:-3000}")
                .map(|(_, cmd)| (cmd, "package.json"))
        });
    if let Some((cmd, src)) = preview_cmd {
        let hash = action_trust_hash("tm:preview", &cmd);
        let trusted = (src == "taskmaster.yaml" && loaded.as_ref().is_some_and(|l| l.trusted))
            || is_trusted(project, &hash);
        out.push(ResolvedAction {
            id: "tm:preview".into(),
            name: "Preview".into(),
            command: cmd,
            kind: "long_lived".into(),
            source: src.into(),
            hash,
            trusted,
            run_on_worktree_create: false,
            run_on_settle: false,
            stop_on_settle: true,
            async_run: true,
            preview_url: None,
            auto_open_preview: true,
        });
    }

    // 3. ProjectActions from `.taskmaster/project_extras.json` (including T3 imports).
    let extras = load_extras(project);
    for act in extras.actions {
        if !act.command.trim().is_empty() {
            out.push(resolved(project, act, "project_actions"));
        }
    }
    (out, warnings)
}

/// One deterministic lifecycle hook declared under `hooks:` in `taskmaster.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleHook {
    pub name: String,
    /// Lifecycle point: `pre_tool`, `post_tool`, `pre_merge`, `post_merge`, `pre_review`,
    /// `post_verify`, `on_finish`, `on_worktree_create`, `on_worktree_archive`.
    pub event: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(default = "default_hook_timeout")]
    pub timeout_secs: u64,
    /// `"block"` (default) halts the action on non-zero exit; `"warn"` logs and continues.
    #[serde(default = "default_hook_fail_mode")]
    pub fail_mode: String,
}

fn default_hook_timeout() -> u64 {
    30
}

fn default_hook_fail_mode() -> String {
    "block".into()
}

/// One path-scoped check override under `checks:` in `taskmaster.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOverride {
    pub pattern: String,
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<LifecycleHook>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedProjectConfig {
    pub config: ProjectConfig,
    pub raw: String,
    /// SHA-256 hex digest of the canonical command fields (`setup`, `preview`, `test`, `archive`).
    pub hash: String,
    pub has_commands: bool,
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TrustRecord {
    approved_hashes: Vec<String>,
}

impl ProjectConfig {
    pub fn has_commands(&self) -> bool {
        self.setup.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.preview.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.test.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.archive.as_deref().is_some_and(|s| !s.trim().is_empty())
            || !self.checks.is_empty()
            || !self.hooks.is_empty()
    }

    pub fn command_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(cmd) = self.setup.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("setup: `{cmd}`"));
        }
        if let Some(cmd) = self.preview.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("preview: `{cmd}`"));
        }
        if let Some(cmd) = self.test.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("test: `{cmd}`"));
        }
        for ov in &self.checks {
            parts.push(format!("check.{}: `{}`", ov.pattern, ov.command));
        }
        if let Some(cmd) = self.archive.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("archive: `{cmd}`"));
        }
        for hook in &self.hooks {
            parts.push(format!("hook.{}: `{}`", hook.event, hook.command));
        }
        parts.join(", ")
    }

    /// Canonical SHA-256 digest of all executable command fields (including check overrides and lifecycle hooks).
    pub fn commands_hash(&self) -> String {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "setup".into(),
            serde_json::json!(self.setup.as_deref().map(str::trim).filter(|s| !s.is_empty())),
        );
        obj.insert(
            "preview".into(),
            serde_json::json!(self.preview.as_deref().map(str::trim).filter(|s| !s.is_empty())),
        );
        obj.insert(
            "test".into(),
            serde_json::json!(self.test.as_deref().map(str::trim).filter(|s| !s.is_empty())),
        );
        obj.insert(
            "archive".into(),
            serde_json::json!(self.archive.as_deref().map(str::trim).filter(|s| !s.is_empty())),
        );
        if !self.checks.is_empty() {
            obj.insert("checks".into(), serde_json::json!(self.checks));
        }
        if !self.hooks.is_empty() {
            obj.insert("hooks".into(), serde_json::json!(self.hooks));
        }
        let canonical = serde_json::Value::Object(obj);
        let mut hasher = Sha256::new();
        hasher.update(canonical.to_string().as_bytes());
        format!("{:x}", hasher.finalize())
    }
}

/// Return deduplicated check commands matching `changed` paths (or all check overrides when
/// `changed` is `None` or empty).
pub fn matching_check_commands(checks: &[CheckOverride], changed: Option<&[String]>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let files: Vec<String> = changed
        .unwrap_or(&[])
        .iter()
        .map(|f| f.trim().trim_start_matches("./").replace('\\', "/"))
        .filter(|f| !f.is_empty())
        .collect();
    for ov in checks {
        let cmd = ov.command.trim();
        if cmd.is_empty() {
            continue;
        }
        let matched = if files.is_empty() {
            true
        } else {
            let pat = ov.pattern.trim().trim_start_matches("./").replace('\\', "/");
            if let Ok(glob) = globset::Glob::new(&pat) {
                let matcher = glob.compile_matcher();
                files.iter().any(|f| matcher.is_match(f))
            } else {
                let prefix = format!("{}/", pat.trim_end_matches('/'));
                files.iter().any(|f| f == &pat || f.starts_with(&prefix))
            }
        };
        if matched && !out.iter().any(|c| c == cmd) {
            out.push(cmd.to_string());
        }
    }
    out
}

/// Parse the YAML subset used by `taskmaster.yaml`: scalar keys (`setup`, `preview`,
/// `test`, `archive`), string list keys (`shared`, `copy`), `checks:` path overrides,
/// and nested `hooks:` entries.
pub fn parse_yaml(text: &str) -> anyhow::Result<ProjectConfig> {
    parse_yaml_with_warnings(text).map(|(cfg, _)| cfg)
}

pub fn parse_yaml_with_warnings(text: &str) -> anyhow::Result<(ProjectConfig, Vec<String>)> {
    let mut cfg = ProjectConfig::default();
    let mut unsupported_keys: Vec<String> = Vec::new();
    let mut current_list: Option<&'static str> = None;
    let mut in_checks = false;
    let mut in_hooks = false;
    let mut current_hook_event: Option<String> = None;
    let mut pending_hook: Option<LifecycleHook> = None;

    let flush_pending = |pending: &mut Option<LifecycleHook>, out: &mut Vec<LifecycleHook>| {
        if let Some(h) = pending.take()
            && !h.command.trim().is_empty()
        {
            out.push(h);
        }
    };

    for (line_no, raw_line) in text.lines().enumerate() {
        let stripped = strip_yaml_comment(raw_line);
        let indent = stripped.len() - stripped.trim_start_matches([' ', '\t']).len();
        let trimmed = stripped.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }
        if indent == 0 {
            flush_pending(&mut pending_hook, &mut cfg.hooks);
            in_checks = false;
            in_hooks = false;
            current_hook_event = None;
        }
        if in_checks && indent > 0 {
            if let Some((pat, cmd)) = trimmed.split_once(':') {
                let pattern = unquote_scalar(pat);
                let command = unquote_scalar(cmd);
                if !pattern.is_empty() && !command.is_empty() {
                    cfg.checks.push(CheckOverride { pattern, command });
                }
            }
            continue;
        }
        if in_hooks && indent > 0 {
            if let Some(item) = trimmed.strip_prefix("- ") {
                let item = item.trim();
                let event = current_hook_event.clone().unwrap_or_else(|| "pre_tool".into());
                if let Some((hk, hv)) = item.split_once(':') {
                    flush_pending(&mut pending_hook, &mut cfg.hooks);
                    let mut h = LifecycleHook {
                        name: format!("{event}-{}", cfg.hooks.len() + 1),
                        event,
                        command: String::new(),
                        matcher: None,
                        timeout_secs: default_hook_timeout(),
                        fail_mode: default_hook_fail_mode(),
                    };
                    apply_hook_field(&mut h, hk.trim(), hv.trim());
                    pending_hook = Some(h);
                } else {
                    flush_pending(&mut pending_hook, &mut cfg.hooks);
                    let cmd = unquote_scalar(item);
                    if !cmd.is_empty() {
                        cfg.hooks.push(LifecycleHook {
                            name: format!("{event}-{}", cfg.hooks.len() + 1),
                            event,
                            command: cmd,
                            matcher: None,
                            timeout_secs: default_hook_timeout(),
                            fail_mode: default_hook_fail_mode(),
                        });
                    }
                }
                continue;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let k = k.trim();
                let v = v.trim();
                if indent <= 2 {
                    flush_pending(&mut pending_hook, &mut cfg.hooks);
                    let ev = k.to_string();
                    if v.is_empty() {
                        current_hook_event = Some(ev);
                    } else {
                        let cmd = unquote_scalar(v);
                        if !cmd.is_empty() {
                            cfg.hooks.push(LifecycleHook {
                                name: ev.clone(),
                                event: ev,
                                command: cmd,
                                matcher: None,
                                timeout_secs: default_hook_timeout(),
                                fail_mode: default_hook_fail_mode(),
                            });
                        }
                        current_hook_event = None;
                    }
                } else if let Some(ref mut h) = pending_hook {
                    apply_hook_field(h, k, v);
                }
                continue;
            }
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            let val = unquote_scalar(item.trim());
            if val.is_empty() {
                continue;
            }
            match current_list {
                Some("shared") => cfg.shared.push(val),
                Some("copy") => cfg.copy.push(val),
                _ => bail!("taskmaster.yaml:{}: unexpected list item outside `shared` or `copy`", line_no + 1),
            }
            continue;
        }
        current_list = None;
        let Some((key, rest)) = trimmed.split_once(':') else {
            bail!("taskmaster.yaml:{}: expected `key: value`", line_no + 1);
        };
        let key = key.trim();
        let val = rest.trim();
        match key {
            "setup" => cfg.setup = non_empty(unquote_scalar(val)),
            "preview" => cfg.preview = non_empty(unquote_scalar(val)),
            "test" => cfg.test = non_empty(unquote_scalar(val)),
            "archive" => cfg.archive = non_empty(unquote_scalar(val)),
            "checks" => {
                in_checks = true;
            }
            "hooks" => {
                in_hooks = true;
                current_hook_event = None;
            }
            "shared" => {
                if val.is_empty() {
                    current_list = Some("shared");
                } else {
                    cfg.shared = parse_flow_list(val)?;
                }
            }
            "copy" => {
                if val.is_empty() {
                    current_list = Some("copy");
                } else {
                    cfg.copy = parse_flow_list(val)?;
                }
            }
            other => {
                if !other.is_empty() && !unsupported_keys.iter().any(|k| k == other) {
                    unsupported_keys.push(other.to_string());
                }
            }
        }
    }
    flush_pending(&mut pending_hook, &mut cfg.hooks);
    Ok((cfg, unsupported_keys))
}

fn apply_hook_field(h: &mut LifecycleHook, key: &str, raw_val: &str) {
    let val = unquote_scalar(raw_val);
    match key {
        "name" if !val.is_empty() => h.name = val,
        "command" | "run" => h.command = val,
        "matcher" | "match" => h.matcher = non_empty(val),
        "timeout_secs" | "timeout" => {
            if let Ok(n) = val.parse::<u64>() {
                h.timeout_secs = n.clamp(1, 600);
            }
        }
        "fail_mode" | "on_fail" => {
            let lower = val.to_ascii_lowercase();
            h.fail_mode = if lower == "warn" { "warn".into() } else { "block".into() };
        }
        _ => {}
    }
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_space = true;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double && prev_space => return &line[..idx],
            _ => {}
        }
        prev_space = ch.is_whitespace();
    }
    line
}

fn unquote_scalar(val: &str) -> String {
    let v = val.trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

fn parse_flow_list(val: &str) -> anyhow::Result<Vec<String>> {
    let v = val.trim();
    if v == "[]" {
        return Ok(Vec::new());
    }
    if let Some(inner) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        Ok(inner
            .split(',')
            .map(unquote_scalar)
            .filter(|s| !s.is_empty())
            .collect())
    } else {
        let single = unquote_scalar(v);
        if single.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![single])
        }
    }
}

/// Load `taskmaster.yaml` from `project` root (returns `Ok(None)` if absent).
pub fn load(project: &Path) -> anyhow::Result<Option<LoadedProjectConfig>> {
    let path = project.join(CONFIG_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let (config, unsupported_keys) = parse_yaml_with_warnings(&raw)?;
    let hash = config.commands_hash();
    let has_commands = config.has_commands();
    let trusted = !has_commands || is_trusted(project, &hash);
    Ok(Some(LoadedProjectConfig {
        config,
        raw,
        hash,
        has_commands,
        trusted,
        unsupported_keys,
    }))
}

fn trust_path(project: &Path) -> std::path::PathBuf {
    project.join(".taskmaster").join(TRUST_FILE)
}

pub fn is_trusted(project: &Path, hash: &str) -> bool {
    let Ok(raw) = fs::read_to_string(trust_path(project)) else {
        return false;
    };
    let Ok(rec) = serde_json::from_str::<TrustRecord>(&raw) else {
        return false;
    };
    rec.approved_hashes.iter().any(|h| h == hash)
}

pub fn trust(project: &Path, hash: &str) -> anyhow::Result<()> {
    let path = trust_path(project);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut rec: TrustRecord = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if !rec.approved_hashes.iter().any(|h| h == hash) {
        rec.approved_hashes.push(hash.to_string());
    }
    fs::write(&path, serde_json::to_string_pretty(&rec)?)?;
    Ok(())
}

fn is_safe_entry(rel: &str) -> bool {
    let rel = rel.trim();
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel == ".git" || rel.starts_with(".git/") {
        return false;
    }
    let p = Path::new(rel);
    !p.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
}

/// Apply `shared` links (generalizing `borrow_node_modules`) and `copy` ignored files into `worktree`.
pub fn apply_shared_and_copy(project: &Path, worktree: &Path, cfg: Option<&ProjectConfig>) {
    crate::git::borrow_node_modules(project, worktree);
    let Some(cfg) = cfg else {
        return;
    };
    for rel in &cfg.shared {
        if !is_safe_entry(rel) {
            continue;
        }
        let src = project.join(rel);
        let dest = worktree.join(rel);
        if !src.exists() || dest.exists() || dest.symlink_metadata().is_ok() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(&src, &dest);
        #[cfg(windows)]
        if src.is_dir() {
            let _ = std::os::windows::fs::symlink_dir(&src, &dest);
        } else {
            let _ = std::os::windows::fs::symlink_file(&src, &dest);
        }
    }
    for rel in &cfg.copy {
        if !is_safe_entry(rel) {
            continue;
        }
        let src = project.join(rel);
        let dest = worktree.join(rel);
        if !src.exists() {
            continue;
        }
        if src.is_file() {
            if let Some(parent) = dest.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if !crate::git::cow_clone_file(&src, &dest) {
                let _ = fs::copy(&src, &dest);
            }
        } else if src.is_dir() {
            if let Some(parent) = dest.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if !crate::git::cow_clone_dir(&src, &dest) {
                let _ = copy_dir_recursive(&src, &dest);
            }
        }
    }
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst = dest.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst)?;
        } else if ty.is_file() {
            let src_file = entry.path();
            if !crate::git::cow_clone_file(&src_file, &dst) {
                fs::copy(src_file, dst)?;
            }
        }
    }
    Ok(())
}

/// Execute `setup` synchronously in `worktree` (`wait-for-setup` semantics) and return `(ok, combined_output)`.
pub fn run_setup(worktree: &Path, setup_cmd: &str) -> anyhow::Result<(bool, String)> {
    let out = Command::new("sh")
        .arg("-c")
        .arg(setup_cmd)
        .current_dir(worktree)
        .output()
        .with_context(|| format!("failed to start taskmaster.yaml setup `{setup_cmd}`"))?;
    let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    Ok((out.status.success(), combined))
}

/// Run the optional `archive` hook before removing a worktree (best effort).
pub fn run_archive(worktree: &Path, archive_cmd: &str) {
    let cmd = archive_cmd.trim();
    if cmd.is_empty() || !worktree.is_dir() {
        return;
    }
    let _ = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(worktree)
        .status();
}

/// Generate a sensible starter `taskmaster.yaml` by inspecting `project`.
pub fn generate_from_project(project: &Path) -> String {
    let mut setup = String::new();
    let mut preview = String::new();
    let mut test = String::new();
    let mut shared: Vec<&str> = Vec::new();
    let mut copy: Vec<&str> = Vec::new();

    if project.join("package.json").is_file() {
        let pkg: serde_json::Value = fs::read_to_string(project.join("package.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let scripts = pkg.get("scripts").and_then(|v| v.as_object());
        let runner = if project.join("pnpm-lock.yaml").is_file() {
            "pnpm"
        } else if project.join("yarn.lock").is_file() {
            "yarn"
        } else if project.join("bun.lockb").is_file() || project.join("bun.lock").is_file() {
            "bun"
        } else {
            "npm"
        };
        if runner == "npm" && project.join("package-lock.json").is_file() {
            setup = "npm ci".into();
        } else {
            setup = format!("{runner} install");
        }
        if scripts.is_some_and(|s| s.contains_key("dev")) {
            preview = format!("{runner} run dev -- --port $PORT");
        } else if scripts.is_some_and(|s| s.contains_key("start")) {
            preview = format!("{runner} start");
        }
        if scripts.and_then(|s| s.get("test")).and_then(|v| v.as_str()).is_some_and(|s| !s.contains("no test specified")) {
            test = format!("{runner} test");
        }
        shared.push("node_modules");
    } else if project.join("Cargo.toml").is_file() {
        test = "cargo test".into();
    } else if project.join("pyproject.toml").is_file() || project.join("requirements.txt").is_file() {
        test = "pytest".into();
        shared.push(".venv");
    }

    for env_file in [".env", ".env.local"] {
        if project.join(env_file).is_file() {
            copy.push(env_file);
        }
    }
    if project.join(".cache").is_dir() && !shared.contains(&".cache") {
        shared.push(".cache");
    }

    let mut out = String::from("# Taskmaster worktree configuration\n");
    if !setup.is_empty() {
        out.push_str(&format!("setup: {setup}\n"));
    } else {
        out.push_str("# setup: npm ci\n");
    }
    if !preview.is_empty() {
        out.push_str(&format!("preview: {preview}\n"));
    } else {
        out.push_str("# preview: npm run dev -- --port $PORT\n");
    }
    if !test.is_empty() {
        out.push_str(&format!("test: {test}\n"));
    } else {
        out.push_str("# test: npm test\n");
    }
    out.push_str(&format!("shared: [{}]\n", shared.join(", ")));
    out.push_str(&format!("copy: [{}]\n", copy.join(", ")));
    out.push_str("archive: \"\"\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_project_extras_have_iterable_lists() {
        let extras: ProjectExtras = serde_json::from_str("{}").unwrap();
        let payload = serde_json::to_value(extras).unwrap();
        assert_eq!(payload["actions"], serde_json::json!([]));
        assert_eq!(payload["tracked_folders"], serde_json::json!([]));
    }

    #[test]
    fn parses_flow_and_block_yaml_and_hashes_commands() {
        let yaml = r#"
setup: npm ci # install deps
preview: "npm run dev -- --port $PORT"
test: npm test
shared: [node_modules, .venv, .cache]
copy:
  - .env
  - .env.local
archive: ""
"#;
        let cfg = parse_yaml(yaml).unwrap();
        assert_eq!(cfg.setup.as_deref(), Some("npm ci"));
        assert_eq!(cfg.preview.as_deref(), Some("npm run dev -- --port $PORT"));
        assert_eq!(cfg.test.as_deref(), Some("npm test"));
        assert_eq!(cfg.shared, vec!["node_modules", ".venv", ".cache"]);
        assert_eq!(cfg.copy, vec![".env", ".env.local"]);
        assert_eq!(cfg.archive, None);
        assert!(cfg.has_commands());

        let mut cfg2 = cfg.clone();
        cfg2.setup = Some("touch .ready".into());
        assert_ne!(cfg.commands_hash(), cfg2.commands_hash());
    }

    #[test]
    fn parses_and_matches_check_overrides() {
        let yaml = r#"
checks:
  "web/**": "npm run typecheck --prefix web"
  crates/**: cargo test -p tm-daemon --quiet
"#;
        let cfg = parse_yaml(yaml).unwrap();
        assert_eq!(cfg.checks.len(), 2);
        assert!(cfg.has_commands());
        assert_eq!(
            matching_check_commands(&cfg.checks, Some(&["web/src/botJob.ts".into()])),
            vec!["npm run typecheck --prefix web"]
        );
        assert_eq!(
            matching_check_commands(
                &cfg.checks,
                Some(&["web/src/botJob.ts".into(), "crates/tm-daemon/src/cli.rs".into()])
            ),
            vec![
                "npm run typecheck --prefix web",
                "cargo test -p tm-daemon --quiet"
            ]
        );
        assert_eq!(matching_check_commands(&cfg.checks, None).len(), 2);
    }

    #[test]
    fn imports_t3_json_actions_and_persists_project_extras() {
        let dir = std::env::temp_dir().join(format!("tm-proj-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("t3.json"),
            r#"{"scripts":[{"id":"lint","name":"Lint","command":"npm run lint","icon":"lint","runOnWorktreeCreate":true}]}"#,
        )
        .unwrap();
        let imported = import_t3_actions(&dir).unwrap();
        assert_eq!(imported.actions.len(), 1);
        assert_eq!(imported.actions[0].name, "Lint");
        assert!(imported.actions[0].run_on_worktree_create);
        let reloaded = load_extras(&dir);
        assert_eq!(reloaded.actions[0].command, "npm run lint");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
