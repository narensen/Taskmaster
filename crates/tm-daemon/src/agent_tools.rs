//! Agentic interaction & orchestration MCP tools:
//! - `ask_user`: ask the user a concise clarifying question (with optional choices) mid-turn
//! - `request_secret`: request a private secret/token stored straight into `OsKeychain` (never logged)
//! - `delegate_task`: run a read-only specialist subagent on any configured harness & model

use tm_harness::paths::RealPath as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant, McpState};
use tm_harness::{DictionaryAccess, Harness, HarnessEvent, PermissionGate, PermissionMode, WorkerTask, WorktreeGate};
use tokio::sync::{mpsc, oneshot};

use crate::computer_access::TerminalRisk;
use crate::live::Live;
use crate::secrets::SecretVault;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingInteraction {
    pub id: String,
    pub run: String,
    pub kind: String,
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
}

struct WaitingEntry {
    info: PendingInteraction,
    secret_to_file: bool,
    tx: oneshot::Sender<String>,
}

/// Process-wide broker for pending `ask_user` / `request_secret` calls so the HTTP API can
/// list and answer them cleanly.
pub struct InteractionBroker {
    next_id: AtomicU64,
    waiting: Mutex<HashMap<String, WaitingEntry>>,
}

impl Default for InteractionBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractionBroker {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            waiting: Mutex::new(HashMap::new()),
        }
    }

    pub fn global() -> &'static InteractionBroker {
        static GLOBAL: std::sync::OnceLock<InteractionBroker> = std::sync::OnceLock::new();
        GLOBAL.get_or_init(InteractionBroker::new)
    }

    pub fn open(
        &self,
        run: &str,
        kind: &str,
        prompt: String,
        options: Vec<String>,
        secret_name: Option<String>,
    ) -> (PendingInteraction, oneshot::Receiver<String>) {
        self.open_with_file(run, kind, prompt, options, secret_name, false)
    }

    pub fn open_with_file(
        &self,
        run: &str,
        kind: &str,
        prompt: String,
        options: Vec<String>,
        secret_name: Option<String>,
        secret_to_file: bool,
    ) -> (PendingInteraction, oneshot::Receiver<String>) {
        let id = format!("int-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let info = PendingInteraction {
            id: id.clone(),
            run: run.to_string(),
            kind: kind.to_string(),
            prompt,
            options,
            secret_name,
        };
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(
            id,
            WaitingEntry {
                info: info.clone(),
                secret_to_file,
                tx,
            },
        );
        (info, rx)
    }

    pub fn pending(&self, run: Option<&str>) -> Vec<PendingInteraction> {
        self.waiting
            .lock()
            .unwrap()
            .values()
            .filter(|e| run.is_none_or(|r| e.info.run == r))
            .map(|e| e.info.clone())
            .collect()
    }

    pub fn respond(&self, id: &str, value: String) -> anyhow::Result<PendingInteraction> {
        let entry = self
            .waiting
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("no pending interaction `{id}`"))?;
        let info = entry.info.clone();
        if info.kind == "secret" {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                let _ = entry.tx.send("cancelled".into());
                return Ok(info);
            }
            crate::secrets::register_secret(trimmed);
            if entry.secret_to_file {
                let dir = std::env::temp_dir().join("taskmaster-secrets");
                std::fs::create_dir_all(&dir)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                }
                let file_name = format!(
                    "sec-{}.txt",
                    crate::secret::random_hex(8).unwrap_or_else(|_| "secret".into())
                );
                let path = dir.join(file_name);
                std::fs::write(&path, trimmed)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                }
                if let Some(name) = &info.secret_name {
                    let _ = crate::web_access::default_vault().set("taskmaster-secrets", name, trimmed);
                }
                let _ = entry.tx.send(format!("stored_file:{}", path.display()));
            } else {
                if let Some(name) = &info.secret_name {
                    let vault = crate::web_access::default_vault();
                    vault.set("taskmaster-secrets", name, trimmed)?;
                }
                let _ = entry.tx.send("stored".into());
            }
        } else {
            let _ = entry.tx.send(value);
        }
        Ok(info)
    }

    pub fn cancel(&self, id: &str) {
        let _ = self.waiting.lock().unwrap().remove(id);
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FastPathEscalation {
    pub page: String,
    pub reason: String,
    pub summary: String,
    pub suggested_units: Vec<String>,
    pub files_touched: Vec<String>,
}

/// Daemon MCP extension exposing `ask_user`, `request_secret`, `render_ui_preview`, and recursive `delegate_task`.
pub struct AgentTools {
    project_root: PathBuf,
    root: RwLock<PathBuf>,
    live: Arc<Live>,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    broker: &'static InteractionBroker,
    interaction_timeout: Duration,
    mcp_ctx: RwLock<Option<(Arc<McpState>, String)>>,
    dev_tools: RwLock<Option<Arc<crate::dev_tools::DevTools>>>,
    status_tools: RwLock<Option<Arc<crate::code::StatusTools>>>,
    run_launcher: RwLock<Option<crate::RunLauncher>>,
    flags_invalidator: RwLock<Option<crate::RunFlagsInvalidator>>,
    computer_use_enabled: RwLock<bool>,
    fast_path_escalation_enabled: RwLock<bool>,
    fast_path_escalation: Mutex<Option<FastPathEscalation>>,
    max_depth: usize,
    delegate_seq: AtomicU64,
    expected_schemas: Mutex<HashMap<String, Value>>,
    structured_outputs: Mutex<HashMap<String, Value>>,
}

impl AgentTools {
    pub fn new(
        project: PathBuf,
        live: Arc<Live>,
        default_harness: Arc<dyn Harness>,
        default_model: Option<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            project_root: project.clone(),
            root: RwLock::new(project),
            live,
            default_harness,
            default_model,
            broker: InteractionBroker::global(),
            interaction_timeout: Duration::from_secs(300),
            mcp_ctx: RwLock::new(None),
            dev_tools: RwLock::new(None),
            status_tools: RwLock::new(None),
            run_launcher: RwLock::new(None),
            flags_invalidator: RwLock::new(None),
            computer_use_enabled: RwLock::new(false),
            fast_path_escalation_enabled: RwLock::new(false),
            fast_path_escalation: Mutex::new(None),
            max_depth: 3,
            delegate_seq: AtomicU64::new(1),
            expected_schemas: Mutex::new(HashMap::new()),
            structured_outputs: Mutex::new(HashMap::new()),
        })
    }

    pub fn attach_mcp(&self, mcp: Arc<McpState>, url: String) {
        *self.mcp_ctx.write().unwrap() = Some((mcp, url));
    }

    pub fn attach_dev_tools(&self, dev: Arc<crate::dev_tools::DevTools>) {
        *self.dev_tools.write().unwrap() = Some(dev);
    }

    pub fn attach_status_tools(&self, status: Arc<crate::code::StatusTools>) {
        *self.status_tools.write().unwrap() = Some(status);
    }

    pub fn attach_run_launcher(&self, launcher: crate::RunLauncher) {
        *self.run_launcher.write().unwrap() = Some(launcher);
    }

    pub fn attach_flags_invalidator(&self, invalidator: crate::RunFlagsInvalidator) {
        *self.flags_invalidator.write().unwrap() = Some(invalidator);
    }

    /// Enable or disable delegating specialist Computer Operator subagents (`type="computer"`
    /// or `computer_use=true`) for the active project or run.
    pub fn set_computer_use(&self, enabled: bool) {
        *self.computer_use_enabled.write().unwrap() = enabled;
    }

    pub fn has_computer_access(&self) -> bool {
        *self.computer_use_enabled.read().unwrap() || crate::computer_use::computer_use_env_enabled()
    }

    /// Enable or disable the `escalate_to_planner` tool for workers running under fast-path routing.
    pub fn set_fast_path_escalation(&self, enabled: bool) {
        *self.fast_path_escalation_enabled.write().unwrap() = enabled;
        if !enabled {
            *self.fast_path_escalation.lock().unwrap() = None;
        }
    }

    pub fn has_escalation(&self) -> bool {
        self.fast_path_escalation.lock().unwrap().is_some()
    }

    pub fn take_escalation(&self) -> Option<FastPathEscalation> {
        self.fast_path_escalation.lock().unwrap().take()
    }

    fn parent_tag(&self, grant: &Grant) -> Value {
        if let Some(child_id) = grant.unit.strip_prefix("delegate:").and_then(|rest| rest.split(':').nth(1)) {
            return json!({ "id": format!("delegate/{child_id}"), "role": "subagent" });
        }
        if let Some(status) = self.status_tools.read().unwrap().as_ref() {
            return status.tag_for(grant);
        }
        WebRole::agent_tag(grant)
    }

    fn current_depth(grant: &Grant) -> usize {
        grant
            .unit
            .strip_prefix("delegate:")
            .and_then(|rest| rest.split(':').next())
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(0)
    }

    pub fn set_root(&self, root: PathBuf) {
        *self.root.write().unwrap() = root.clone();
        if let Some(dev) = self.dev_tools.read().unwrap().as_ref() {
            dev.set_root(root);
        }
    }

    async fn handle_ask_user(&self, grant: &Grant, args: &Value) -> Value {
        let Some(question) = args.get("question").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`question` is required");
        };
        let options: Vec<String> = args
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let (info, rx) = self.broker.open(&grant.run, "question", question.to_string(), options, None);
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "interaction_requested",
            json!(info),
        );
        match tokio::time::timeout(self.interaction_timeout, rx).await {
            Ok(Ok(answer)) => mcp_ok(&json!({ "id": info.id, "answer": answer }).to_string()),
            _ => {
                self.broker.cancel(&info.id);
                mcp_err("timed out waiting for user answer; proceed with your best reasonable assumption")
            }
        }
    }

    async fn handle_request_secret(&self, grant: &Grant, args: &Value) -> Value {
        let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`name` is required (e.g. STRIPE_API_KEY)");
        };
        let label = args.get("label").and_then(Value::as_str).unwrap_or(name);
        let reason = args.get("reason").and_then(Value::as_str).unwrap_or("Required by agent");
        let delivery = args
            .get("delivery")
            .and_then(Value::as_str)
            .unwrap_or("vault")
            .trim()
            .to_ascii_lowercase();
        if !matches!(delivery.as_str(), "vault" | "file") {
            return mcp_err("`delivery` must be 'vault' or 'file'");
        }
        let secret_to_file = delivery == "file";
        let prompt = format!("{label}: {reason}");
        let (info, rx) = self.broker.open_with_file(
            &grant.run,
            "secret",
            prompt,
            Vec::new(),
            Some(name.to_string()),
            secret_to_file,
        );
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "interaction_requested",
            json!(info),
        );
        match tokio::time::timeout(self.interaction_timeout, rx).await {
            Ok(Ok(status)) if status == "stored" => {
                mcp_ok(&json!({ "stored": true, "delivery": "vault", "vault_service": "taskmaster-secrets", "name": name }).to_string())
            }
            Ok(Ok(status)) if status.starts_with("stored_file:") => {
                let path = status.trim_start_matches("stored_file:");
                mcp_ok(&json!({
                    "stored": true,
                    "delivery": "file",
                    "name": name,
                    "file": path,
                    "hint": "Read via `$(cat <file>)` in a shell command; never echo or log the contents."
                }).to_string())
            }
            Ok(Ok(_)) => mcp_err("user cancelled secret request"),
            _ => {
                self.broker.cancel(&info.id);
                mcp_err("timed out waiting for secret")
            }
        }
    }

    async fn prompt_inline_interaction(
        &self,
        grant: &Grant,
        kind: &str,
        prompt: String,
        options: Vec<String>,
        secret_name: Option<String>,
    ) -> Option<String> {
        let (info, rx) = self.broker.open_with_file(
            &grant.run,
            kind,
            prompt,
            options,
            secret_name,
            false,
        );
        self.live.push(
            &grant.run,
            &self.parent_tag(grant),
            "interaction_requested",
            json!(info),
        );
        match tokio::time::timeout(self.interaction_timeout, rx).await {
            Ok(Ok(val)) => Some(val),
            _ => {
                self.broker.cancel(&info.id);
                None
            }
        }
    }

    async fn handle_cred_fetch(&self, grant: &Grant, args: &Value) -> Value {
        let _ = grant;
        let Some(url) = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`url` is required");
        };
        let method = args.get("method").and_then(Value::as_str).unwrap_or("GET").to_string();
        let body = args.get("body").cloned();
        let url = url.to_string();
        let project = self.project_root.clone();
        match tokio::task::spawn_blocking(move || {
            crate::cred_proxy::execute_proxied_request(&project, &url, &method, body.as_ref())
        })
        .await
        {
            Ok(Ok(res)) => mcp_ok(&crate::secrets::redact_text(&res.to_string())),
            Ok(Err(err)) => mcp_err(&crate::secrets::redact_text(&format!("cred_fetch failed: {err:#}"))),
            Err(err) => mcp_err(&format!("cred_fetch task failed: {err}")),
        }
    }

    async fn handle_host_exec(&self, grant: &Grant, args: &Value) -> Value {
        let Some(command) = args.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`command` is required");
        };
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(900).clamp(5, 24 * 3600);
        let dry_run_command = args.get("dry_run_command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let reason = args.get("reason").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());

        let cwd = match resolve_host_cwd(&self.root.read().unwrap().clone(), args.get("cwd").and_then(Value::as_str)) {
            Ok(p) => p,
            Err(err) => return mcp_err(&err),
        };
        let risk = crate::computer_access::classify_terminal_command(command);
        let sensitive_why = match &risk {
            TerminalRisk::Blocked(why) => return mcp_err(&format!("host_exec blocked by safety policy: {why}")),
            TerminalRisk::Sensitive(why) => Some(*why),
            TerminalRisk::ReadOnly | TerminalRisk::Standard => None,
        };

        let dry_preview = if let Some(dry) = dry_run_command {
            if matches!(crate::computer_access::classify_terminal_command(dry), TerminalRisk::Blocked(_) | TerminalRisk::Sensitive(_)) {
                Some("[dry-run skipped: dry_run_command itself is sensitive/blocked]".to_string())
            } else {
                match run_plain_host_dry_run(dry, &cwd).await {
                    Ok(preview) if !preview.is_empty() => Some(preview),
                    Ok(_) => Some("(dry-run passed with empty output)".to_string()),
                    Err(err) => Some(format!("dry-run warning: {err}")),
                }
            }
        } else {
            None
        };

        let reason_text = match (reason, sensitive_why, &dry_preview) {
            (Some(r), _, Some(d)) => format!("{r}\nDry-run preview:\n{d}"),
            (Some(r), Some(w), None) => format!("{r} ({w})"),
            (Some(r), None, None) => r.to_string(),
            (None, Some(w), Some(d)) => format!("Host execution ({w})\nDry-run preview:\n{d}"),
            (None, Some(w), None) => format!("Host execution ({w})"),
            (None, None, Some(d)) => format!("Host execution requested\nDry-run preview:\n{d}"),
            (None, None, None) => "Run host command outside worker bwrap sandbox".to_string(),
        };

        let allowed = self
            .live
            .approvals
            .ask_command(
                &self.live,
                &grant.run,
                &self.parent_tag(grant),
                "host_exec",
                command,
                &cwd.display().to_string(),
                &reason_text,
                sensitive_why.is_some(),
            )
            .await;
        if !allowed {
            return mcp_err("host_exec denied or timed out awaiting approval");
        }

        match execute_host_pty(self, grant, command, &cwd, Duration::from_secs(timeout_secs)).await {
            Ok(mut out) => {
                if let Some(preview) = dry_preview
                    && let Some(obj) = out.as_object_mut()
                {
                    obj.insert("dry_run_preview".into(), json!(preview));
                }
                mcp_ok(&out.to_string())
            }
            Err(err) => mcp_err(&crate::secrets::redact_text(&format!("host_exec failed: {err:#}"))),
        }
    }

    async fn handle_ship_preflight(&self, args: &Value) -> Value {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("inspect")
            .trim()
            .to_ascii_lowercase();
        let root = self.project_root.clone();
        match action.as_str() {
            "inspect" => mcp_ok(&crate::ship::inspect_ship_targets(&root).to_string()),
            "dry_run" => {
                let target = args.get("target").and_then(Value::as_str).unwrap_or("");
                match crate::ship::run_ship_dry_run(&root, target).await {
                    Ok(res) => mcp_ok(&res.to_string()),
                    Err(err) => mcp_err(&format!("ship_preflight dry_run failed: {err:#}")),
                }
            }
            other => mcp_err(&format!("unknown ship_preflight action `{other}` (use inspect | dry_run)")),
        }
    }

    fn handle_render_ui_preview(&self, grant: &Grant, args: &Value) -> Value {
        let Some(html) = args.get("html").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`html` is required");
        };
        if html.len() > 256 * 1024 {
            return mcp_err("`html` exceeds 256 KB limit");
        }
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("UI Preview");
        let height = args.get("height").and_then(Value::as_u64).unwrap_or(520).clamp(120, 1600);
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "html_render",
            json!({
                "title": title,
                "html": html,
                "height": height,
            }),
        );
        mcp_ok(&format!("Rendered `{title}` inline in the run stream ({height}px)."))
    }

    /// Headlessly render self-contained HTML in Chromium (`--headless=new --screenshot`) to verify
    /// visual output, layout, and PNG dimensions before or alongside `render_ui_preview`.
    async fn handle_html_preview(&self, grant: &Grant, args: &Value) -> Value {
        let Some(html) = args.get("html").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`html` is required");
        };
        if html.len() > 256 * 1024 {
            return mcp_err("`html` exceeds 256 KB limit");
        }
        let width = args.get("width").and_then(Value::as_u64).unwrap_or(960).clamp(240, 2560);
        let height = args.get("height").and_then(Value::as_u64).unwrap_or(640).clamp(160, 2400);
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("HTML Preview");

        let dir = std::env::temp_dir().join("tm-html-preview");
        let _ = std::fs::create_dir_all(&dir);
        let nonce = crate::secret::random_hex(4).unwrap_or_else(|_| "0".into());
        let html_path = dir.join(format!("{nonce}.html"));
        let png_path = dir.join(format!("{nonce}.png"));
        if let Err(e) = std::fs::write(&html_path, html) {
            return mcp_err(&format!("failed to write temporary html: {e}"));
        }

        let mut rendered = false;
        let mut stderr_tail = String::new();
        if let Some(chrome) = crate::computer_platform::find_chrome_binary() {
            let file_url = format!("file://{}", html_path.display());
            let win_size = format!("--window-size={width},{height}");
            let shot_arg = format!("--screenshot={}", png_path.display());
            if let Ok(Ok(out)) = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::process::Command::new(&chrome)
                    .args([
                        "--headless=new",
                        "--no-sandbox",
                        "--disable-gpu",
                        "--hide-scrollbars",
                        &win_size,
                        &shot_arg,
                        &file_url,
                    ])
                    .output(),
            )
            .await
            {
                rendered = out.status.success() && png_path.exists();
                stderr_tail = String::from_utf8_lossy(&out.stderr).chars().take(400).collect();
            }
        }

        let png_bytes = std::fs::read(&png_path).unwrap_or_default();
        let _ = std::fs::remove_file(&html_path);

        if rendered && !png_bytes.is_empty() {
            use base64::Engine as _;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
            if args.get("emit_stream").and_then(Value::as_bool).unwrap_or(false) {
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "html_render",
                    json!({ "title": title, "html": html, "height": height }),
                );
            }
            return mcp_ok(
                &json!({
                    "ok": true,
                    "title": title,
                    "width": width,
                    "height": height,
                    "screenshot_path": png_path.display().to_string(),
                    "bytes": png_bytes.len(),
                    "data_url": format!("data:image/png;base64,{b64}"),
                })
                .to_string(),
            );
        }

        // Graceful fallback validation if Chrome headless isn't available in container.
        let unclosed_script = html.matches("<script").count() != html.matches("</script>").count();
        mcp_ok(
            &json!({
                "ok": !unclosed_script,
                "title": title,
                "width": width,
                "height": height,
                "headless_rendered": false,
                "unclosed_script": unclosed_script,
                "note": "Headless Chromium screenshot unavailable; structural check only.",
                "stderr": stderr_tail,
            })
            .to_string(),
        )
    }

    async fn handle_delegate_task(&self, grant: &Grant, args: &Value) -> Value {
        if args.get("tasks").and_then(Value::as_array).is_some() {
            return self.handle_delegate_tasks(grant, args).await;
        }
        match self.run_one_delegate(grant, args).await {
            Ok(payload) => mcp_ok(&payload.to_string()),
            Err(err) => mcp_err(&err),
        }
    }

    async fn handle_delegate_tasks(&self, grant: &Grant, args: &Value) -> Value {
        let Some(items) = args.get("tasks").and_then(Value::as_array).filter(|arr| !arr.is_empty()) else {
            return mcp_err("`tasks` must be a non-empty array of subagent task specs");
        };
        let depth = Self::current_depth(grant);
        if depth >= self.max_depth {
            return mcp_err("maximum recursion depth reached for delegate_tasks; perform this check or edit directly instead of delegating further");
        }
        if items.len() > 8 {
            return mcp_err("at most 8 subagents may be launched per `delegate_tasks` batch");
        }
        let max_conc = args
            .get("max_concurrency")
            .and_then(Value::as_u64)
            .unwrap_or(4)
            .clamp(1, 6) as usize;
        let specs: Vec<Value> = items
            .iter()
            .map(|item| match item {
                Value::String(s) => json!({ "task": s }),
                other => other.clone(),
            })
            .collect();
        let mut results: Vec<(usize, Value)> = stream::iter(specs.into_iter().enumerate())
            .map(|(idx, spec)| async move {
                let outcome = match self.run_one_delegate(grant, &spec).await {
                    Ok(payload) => payload,
                    Err(err) => json!({ "ok": false, "error": err }),
                };
                (idx, outcome)
            })
            .buffer_unordered(max_conc)
            .collect()
            .await;
        results.sort_by_key(|(idx, _)| *idx);
        let ordered: Vec<Value> = results.into_iter().map(|(_, v)| v).collect();
        let all_ok = ordered.iter().all(|v| v["ok"].as_bool() == Some(true));
        mcp_ok(&json!({
            "ok": all_ok,
            "count": ordered.len(),
            "results": ordered,
        }).to_string())
    }

    async fn run_one_delegate(&self, grant: &Grant, args: &Value) -> Result<Value, String> {
        let Some(task_brief) = args.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("`task` is required".into());
        };
        let depth = Self::current_depth(grant);
        if depth >= self.max_depth {
            return Err("maximum recursion depth reached for delegate_task; perform this check or edit directly instead of delegating further".into());
        }
        let harness = match args.get("harness").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => tm_harness::harness(id).map_err(|err| format!("{err:#}"))?,
            None => self.default_harness.clone(),
        };
        let model = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_model.clone());
        let explicit_title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let explicit_type = args
            .get("type")
            .or_else(|| args.get("type_name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let explicit_computer = args.get("computer_use").and_then(Value::as_bool);
        let default_role = if explicit_type.is_some_and(|t| t.eq_ignore_ascii_case("computer"))
            || explicit_computer == Some(true)
        {
            "computer"
        } else {
            "research"
        };
        let raw_role = args
            .get("role")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_role);
        let role_lower = raw_role.to_ascii_lowercase();
        let kind_label = explicit_type
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| match role_lower.as_str() {
                "research" | "review" | "design" | "test" | "implementation" | "computer" | "general" => {
                    role_lower.clone()
                }
                r if explicit_computer == Some(true)
                    || r.contains("computer")
                    || r.contains("desktop") =>
                {
                    "computer".into()
                }
                _ => "research".into(),
            });
        let wants_computer = explicit_computer == Some(true) || kind_label == "computer";
        if wants_computer && !self.has_computer_access() {
            return Err(
                "Computer access is disabled for this project/run; ask the user to enable Computer Access in Settings or the composer, or call `ask_user` instead."
                    .into(),
            );
        }
        let display_title = explicit_title
            .map(str::to_string)
            .unwrap_or_else(|| format_subagent_title(raw_role));
        let writable = args.get("writable").and_then(Value::as_bool).unwrap_or(false);
        let isolation = args
            .get("isolation")
            .and_then(Value::as_str)
            .unwrap_or("inherit")
            .trim()
            .to_ascii_lowercase();
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(24 * 3600).clamp(15, 24 * 3600);
        let output_schema = parse_optional_schema(args.get("output_schema"))?;
        let root = self.root.read().unwrap().clone();

        let child_id = format!("d{}-{}", depth + 1, self.delegate_seq.fetch_add(1, Ordering::Relaxed));
        let child_unit = format!("delegate:{}:{}", depth + 1, child_id);
        let schema_key = format!("{}:{}", grant.run, child_unit);
        if let Some(ref schema) = output_schema {
            self.expected_schemas.lock().unwrap().insert(schema_key.clone(), schema.clone());
        }
        let mut worktree_dir: Option<PathBuf> = None;
        let cwd = if isolation == "worktree" && root.join(".git").exists() {
            let wt_path = root.join(".taskmaster").join("delegates").join(&child_id);
            if let Some(parent) = wt_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["worktree", "add", "--detach"])
                .arg(&wt_path)
                .status();
            if status.is_ok_and(|s| s.success()) {
                worktree_dir = Some(wt_path.clone());
                wt_path
            } else {
                root.clone()
            }
        } else {
            root.clone()
        };

        let child_dict = self.mcp_ctx.read().unwrap().as_ref().map(|(mcp, url)| {
            let tok = format!(
                "tok-del-{}",
                crate::secret::random_hex(8).unwrap_or_else(|_| child_id.clone())
            );
            mcp.grant(
                &tok,
                Grant {
                    run: grant.run.clone(),
                    page: if writable { "worker" } else { "master" }.into(),
                    unit: child_unit.clone(),
                },
            );
            DictionaryAccess {
                name: "dictionary".into(),
                url: url.clone(),
                bearer_token: tok,
            }
        });

        let parent_tag = self.parent_tag(grant);
        let parent_id = parent_tag["id"].as_str().unwrap_or("master").to_string();
        let child_tag_id = format!("delegate/{child_id}");
        let iso_label = if worktree_dir.is_some() { "worktree" } else { "inherit" };
        let mut child_tag = json!({
            "id": child_tag_id,
            "role": "subagent",
            "title": display_title,
            "kind": kind_label,
            "parent": parent_id,
            "depth": depth + 1,
            "harness": harness.id(),
            "isolation": iso_label,
            "writable": writable,
            "computer_use": wants_computer,
            "call": 1,
        });
        if let Some(ref m) = model {
            child_tag["model"] = json!(m);
        }
        self.live.push(
            &grant.run,
            &parent_tag,
            "delegate_start",
            json!({
                "child": child_tag_id,
                "title": display_title,
                "kind": kind_label,
                "depth": depth + 1,
                "harness": harness.id(),
                "model": model,
                "isolation": iso_label,
                "writable": writable,
                "computer_use": wants_computer,
                "task": task_brief.chars().take(180).collect::<String>(),
            }),
        );
        self.live.push(
            &grant.run,
            &child_tag,
            "start",
            json!({
                "brief": task_brief,
                "title": display_title,
                "kind": kind_label,
                "parent": parent_id,
                "isolation": iso_label,
                "writable": writable,
                "computer_use": wants_computer,
            }),
        );

        let schema_note = if let Some(ref schema) = output_schema {
            format!(
                "\n\nREQUIRED OUTPUT SCHEMA:\nYou MUST call `submit_output` with JSON strictly matching this schema before finishing:\n{}",
                serde_json::to_string_pretty(schema).unwrap_or_default()
            )
        } else {
            String::new()
        };
        let cid = harness.id();
        let flow_tool = tm_harness::mcp_tool_name(cid, "dictionary", "flow_query");
        let tabs_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_tabs");
        let dom_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_dom");
        let fill_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_fill");
        let click_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_cdp_click");
        let batch_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_batch");
        let eval_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_eval");
        let extract_tool = tm_harness::mcp_tool_name(cid, "dictionary", "browser_extract");
        let screen_tool = tm_harness::mcp_tool_name(cid, "dictionary", "computer_screen");
        let act_tool = tm_harness::mcp_tool_name(cid, "dictionary", "computer_act");
        let ask_tool = tm_harness::mcp_tool_name(cid, "dictionary", "ask_user");
        let secret_tool = tm_harness::mcp_tool_name(cid, "dictionary", "request_secret");
        let role_instructions = if wants_computer {
            if writable {
                format!(
                    "Focus strictly on the assigned task below using workspace tools, `.flow` (`{flow_tool}`), LSP/dev tools, Virtual Chrome CDP (`{tabs_tool}`, `{dom_tool}`, `{fill_tool}`, `{click_tool}`, `{batch_tool}`, `{eval_tool}`, `{extract_tool}`), and desktop automation (`{screen_tool}`, `{act_tool}` with normalized 0–1000 coords). Call `{ask_tool}` or `{secret_tool}` if login, 2FA, CAPTCHA, or billing confirmation is needed, and never echo raw secrets in your report."
                )
            } else {
                format!(
                    "Focus strictly on accomplishing this setup/verification task using Virtual Chrome CDP (`{tabs_tool}`, `{dom_tool}`, `{fill_tool}`, `{click_tool}`, `{batch_tool}`, `{eval_tool}`, `{extract_tool}`) for web dashboards/OAuth portals and desktop automation (`{screen_tool}`, `{act_tool}` with normalized 0–1000 coords) for local desktop apps. Call `{ask_tool}` or `{secret_tool}` whenever login, 2FA, CAPTCHA, or billing confirmation is needed. Return a concise, factual report of actions verified and non-secret outputs (never echo raw secrets)."
                )
            }
        } else {
            format!(
                "Focus strictly on the assigned task below using `.flow` (`{flow_tool}`), LSP/dev tools, and workspace tools available to you. Return a concise, factual report with exact file paths and symbol names."
            )
        };
        let brief = format!(
            "[Subagent {child_id} | role: {display_title} ({kind_label}) | depth: {}/{}]\n\
             {role_instructions}\n\n\
             Task:\n{task_brief}{schema_note}",
            depth + 1,
            self.max_depth
        );

        let mut worker_task = WorkerTask {
            brief,
            cwd: cwd.clone(),
            model: model.clone(),
            effort: None,
            dictionary: child_dict,
            timeout: Duration::from_secs(timeout_secs),
            stall: None,
            read_only: !writable,
            code_mode: false,
            shell: None,
            permission_mode: Some(PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: None,
        };
        if wants_computer {
            worker_task.act_as_bot();
        }
        let dict_prefixes = vec![
            "dictionary__".into(),
            "mcp__dictionary__".into(),
            "mcp_dictionary_".into(),
            "dictionary_".into(),
            "taskmaster__".into(),
            "mcp__taskmaster__".into(),
            "mcp_taskmaster_".into(),
            "taskmaster_".into(),
        ];
        let mut wgate = WorktreeGate::new(&cwd, dict_prefixes).with_public_https_fetch();
        if !writable {
            wgate = wgate.read_only();
        }
        if wants_computer {
            wgate = wgate.with_computer_browser();
        }
        if harness.has_native_search() {
            wgate = wgate.with_native_search();
        }
        let gate: Arc<dyn PermissionGate> = Arc::new(wgate);
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let live_stream = self.live.clone();
        let run_stream = grant.run.clone();
        let tag_stream = child_tag.clone();
        let harness_id = harness.id().to_string();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            let mut model_used: Option<String> = None;
            let mut merging: Option<(&'static str, String)> = None;
            let flush = |m: &mut Option<(&'static str, String)>| {
                if let Some((kind, buf)) = m.take()
                    && !buf.is_empty()
                {
                    live_stream.push(&run_stream, &tag_stream, kind, json!({ "text": buf }));
                }
            };
            while let Some(ev) = rx.recv().await {
                match ev {
                    HarnessEvent::Text { text: chunk } => {
                        text.push_str(&chunk);
                        match &mut merging {
                            Some(("text", buf)) => buf.push_str(&chunk),
                            _ => {
                                flush(&mut merging);
                                merging = Some(("text", chunk));
                            }
                        }
                    }
                    HarnessEvent::Thought { text: chunk } => match &mut merging {
                        Some(("thought", buf)) => buf.push_str(&chunk),
                        _ => {
                            flush(&mut merging);
                            merging = Some(("thought", chunk));
                        }
                    },
                    HarnessEvent::ToolCall { id, name, input } => {
                        flush(&mut merging);
                        live_stream.push(
                            &run_stream,
                            &tag_stream,
                            "tool_call",
                            json!({
                                "id": id,
                                "name": name,
                                "target": crate::live::tool_target(&input),
                                "input": input,
                            }),
                        );
                    }
                    HarnessEvent::ToolResult { id, text: out, diff } => {
                        flush(&mut merging);
                        let mut fields = json!({ "id": id, "text": out });
                        if let Some(d) = diff {
                            fields["diff"] = json!(d);
                        }
                        live_stream.push(&run_stream, &tag_stream, "output", fields);
                    }
                    HarnessEvent::ToolDiff { id, diff, synthetic } => {
                        flush(&mut merging);
                        live_stream.push(
                            &run_stream,
                            &tag_stream,
                            "tool_diff",
                            json!({
                                "id": id,
                                "diff": diff,
                                "synthetic": synthetic,
                                "diff_bytes": diff.len(),
                            }),
                        );
                    }
                    HarnessEvent::PermissionDecided { tool, allowed } => {
                        flush(&mut merging);
                        live_stream.push(&run_stream, &tag_stream, "permission", json!({ "tool": tool, "allowed": allowed }));
                    }
                    HarnessEvent::ModelSelected { requested, used } if !used.is_empty() => {
                        flush(&mut merging);
                        model_used = Some(used.clone());
                        let mut fields = json!({ "model_used": used });
                        if let Some(req) = requested.as_ref().filter(|s| !s.is_empty()) {
                            fields["model_requested"] = json!(req);
                        }
                        live_stream.push(&run_stream, &tag_stream, "model", fields);
                    }
                    HarnessEvent::SessionStarted { session_id } if !session_id.is_empty() => {
                        flush(&mut merging);
                        live_stream.push(&run_stream, &tag_stream, "session", json!({ "session_id": session_id }));
                    }
                    HarnessEvent::RateLimit(ref report) => {
                        live_stream.usage.record_report(&harness_id, report);
                    }
                    _ => {}
                }
            }
            flush(&mut merging);
            (text, model_used)
        });
        let started_at = std::time::Instant::now();
        let run_res = harness.run(worker_task, gate, tx).await;
        let (reply, reported_model) = collector.await.unwrap_or_default();
        let elapsed_secs = started_at.elapsed().as_secs();

        let diff_stat = if writable {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&cwd)
                .args(["status", "--short"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        if let Some(wt) = worktree_dir.as_ref()
            && !writable
        {
            let _ = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["worktree", "remove", "--force"])
                .arg(wt)
                .status();
        }

        self.expected_schemas.lock().unwrap().remove(&schema_key);
        let finish_child = |ok: bool, err: Option<&str>, usage: Option<Value>, cost_usd: Option<f64>| {
            let mut end_fields = json!({
                "ok": ok,
                "seconds": elapsed_secs,
                "cost_usd": cost_usd,
            });
            if let Some(u) = usage {
                end_fields["usage"] = u;
            }
            if let Some(e) = err {
                end_fields["error"] = json!(e);
            }
            self.live.push(&grant.run, &child_tag, "end", end_fields);
            self.live.push(
                &grant.run,
                &parent_tag,
                "delegate_done",
                json!({
                    "child": child_tag_id,
                    "title": display_title,
                    "ok": ok,
                    "cost_usd": cost_usd,
                    "error": err,
                }),
            );
        };

        let structured_output = if let Some(ref schema) = output_schema {
            let candidate = self
                .structured_outputs
                .lock()
                .unwrap()
                .remove(&schema_key)
                .or_else(|| serde_json::from_str::<Value>(reply.trim()).ok());
            match candidate {
                Some(val) => match validate_json_schema(schema, &val, "$") {
                    Ok(()) => Some(val),
                    Err(reason) => {
                        let msg = format!("delegated subagent structured output failed schema validation: {reason}");
                        finish_child(false, Some(&msg), None, None);
                        return Err(msg);
                    }
                },
                None => {
                    let msg = "delegated subagent finished without calling `submit_output` matching `output_schema`";
                    finish_child(false, Some(msg), None, None);
                    return Err(msg.into());
                }
            }
        } else {
            self.structured_outputs.lock().unwrap().remove(&schema_key)
        };

        match run_res {
            Ok(summary) => {
                let usage_json = json!({
                    "input": summary.usage.input,
                    "output": summary.usage.output,
                    "cache_read": summary.usage.cache_read,
                    "cache_write": summary.usage.cache_write,
                });
                let err_str = (!summary.ok).then_some("subagent exited with non-zero status");
                finish_child(summary.ok, err_str, Some(usage_json), summary.cost_usd);
                let mut payload = json!({
                    "ok": summary.ok,
                    "child_id": child_id,
                    "role": display_title,
                    "type": kind_label,
                    "depth": depth + 1,
                    "harness": harness.id(),
                    "model": reported_model.or(model),
                    "tokens": summary.usage.total(),
                    "cost_usd": summary.cost_usd,
                    "changes": diff_stat,
                    "worktree": worktree_dir.filter(|_| writable).map(|p| p.display().to_string()),
                    "reply": reply,
                });
                if let Some(so) = structured_output {
                    payload["structured_output"] = so;
                }
                Ok(payload)
            }
            Err(err) => {
                let msg = format!("delegated task failed: {err:#}");
                finish_child(false, Some(&msg), None, None);
                Err(msg)
            }
        }
    }

    fn handle_submit_output(&self, grant: &Grant, args: &Value) -> Value {
        let Some(raw) = args.get("json") else {
            return mcp_err("`json` is required (JSON string or object)");
        };
        let parsed = match raw {
            Value::String(s) => match serde_json::from_str::<Value>(s) {
                Ok(v) => v,
                Err(err) => return mcp_err(&format!("invalid JSON string in `submit_output`: {err}")),
            },
            other => other.clone(),
        };
        let key = format!("{}:{}", grant.run, grant.unit);
        if let Some(schema) = self.expected_schemas.lock().unwrap().get(&key).cloned()
            && let Err(reason) = validate_json_schema(&schema, &parsed, "$")
        {
            return mcp_err(&format!("output rejected by schema: {reason}. Fix it and call `submit_output` again."));
        }
        self.structured_outputs.lock().unwrap().insert(key, parsed.clone());
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "structured_output",
            json!({ "unit": grant.unit, "output": parsed }),
        );
        mcp_ok(&json!({ "accepted": true }).to_string())
    }

    fn handle_thread_read(&self, grant: &Grant, args: &Value) -> Value {
        let run_id = args
            .get("run")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&grant.run);
        let after = args.get("after").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(40).clamp(1, 200) as usize;
        let (next, mut events) = self.live.read(run_id, after);
        if after == 0 && events.len() > limit {
            let skip = events.len() - limit;
            events.drain(0..skip);
        } else if events.len() > limit {
            events.truncate(limit);
        }
        let notes = self.live.notes(run_id);
        mcp_ok(
            &json!({
                "run": run_id,
                "next": next,
                "events": events,
                "notes": notes,
            })
            .to_string(),
        )
    }

    fn handle_thread_send(&self, grant: &Grant, args: &Value) -> Value {
        let target_run = args
            .get("run")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&grant.run);
        let to = args
            .get("to")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("master");
        let Some(message) = args.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`message` is required");
        };
        let queued = args.get("queued").and_then(Value::as_bool).unwrap_or(false);
        match self.live.add_note_full(target_run, to, message, None, queued) {
            Ok(note) => {
                self.live.notify_events(target_run);
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "thread_sent",
                    json!({ "target_run": target_run, "to": to, "queued": queued, "note_id": note.id }),
                );
                mcp_ok(&json!({ "ok": true, "run": target_run, "note": note }).to_string())
            }
            Err(err) => mcp_err(&format!("failed to send note to run `{target_run}`: {err:#}")),
        }
    }

    fn handle_queue_control(&self, grant: &Grant, args: &Value) -> Value {
        let target_run = args
            .get("run")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&grant.run);
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`action` is required (list|read|edit|cancel|reorder|promote_to_steer)");
        };
        let note_id = args
            .get("note_id")
            .or_else(|| args.get("queued_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match action {
            "list" => {
                let pending: Vec<_> = self
                    .live
                    .notes(target_run)
                    .into_iter()
                    .filter(|n| !n.delivered)
                    .collect();
                mcp_ok(&json!({ "ok": true, "run": target_run, "notes": pending }).to_string())
            }
            "read" => {
                let Some(id) = note_id else {
                    return mcp_err("`note_id` is required for `read`");
                };
                let notes = self.live.notes(target_run);
                let Some(found) = notes.into_iter().find(|n| n.id == id) else {
                    return mcp_err(&format!("note `{id}` not found"));
                };
                mcp_ok(&json!({ "ok": true, "run": target_run, "note": found }).to_string())
            }
            "edit" => {
                let Some(id) = note_id else {
                    return mcp_err("`note_id` is required for `edit`");
                };
                let Some(text) = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("non-empty `text` is required for `edit`");
                };
                match self.live.edit_note_full(target_run, id, Some(text), None) {
                    Ok(true) => {
                        self.live.notify_events(target_run);
                        mcp_ok(&json!({ "ok": true, "run": target_run, "note_id": id }).to_string())
                    }
                    Ok(false) => mcp_err("note was already delivered or does not exist"),
                    Err(e) => mcp_err(&format!("edit failed: {e:#}")),
                }
            }
            "cancel" => {
                let Some(id) = note_id else {
                    return mcp_err("`note_id` is required for `cancel`");
                };
                match self.live.remove_note(target_run, id) {
                    Ok(true) => {
                        self.live.notify_events(target_run);
                        mcp_ok(&json!({ "ok": true, "cancelled": id }).to_string())
                    }
                    Ok(false) => mcp_err("note was already delivered or does not exist"),
                    Err(e) => mcp_err(&format!("cancel failed: {e:#}")),
                }
            }
            "reorder" => {
                let Some(id) = note_id else {
                    return mcp_err("`note_id` is required for `reorder`");
                };
                let before_id = args
                    .get("before_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match self.live.reorder_note(target_run, id, before_id) {
                    Ok(true) => {
                        self.live.notify_events(target_run);
                        mcp_ok(&json!({ "ok": true, "notes": self.live.notes(target_run) }).to_string())
                    }
                    Ok(false) => mcp_err("note was already delivered or does not exist"),
                    Err(e) => mcp_err(&format!("reorder failed: {e:#}")),
                }
            }
            "promote_to_steer" => {
                let Some(id) = note_id else {
                    return mcp_err("`note_id` is required for `promote_to_steer`");
                };
                match self.live.edit_note_full(target_run, id, None, Some(false)) {
                    Ok(true) => {
                        self.live.notify_events(target_run);
                        mcp_ok(&json!({ "ok": true, "promoted": id }).to_string())
                    }
                    Ok(false) => mcp_err("note was already delivered or does not exist"),
                    Err(e) => mcp_err(&format!("promote failed: {e:#}")),
                }
            }
            other => mcp_err(&format!("unknown `queue_control` action `{other}`")),
        }
    }

    fn handle_thread_transfer(&self, grant: &Grant, args: &Value) -> Value {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("fork");
        let root = self.root.read().unwrap().clone();
        let forks_dir = root.join(".taskmaster").join("forks");
        match action {
            "fork" => {
                let source_run = args
                    .get("source_run")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&grant.run);
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Forked context");
                let (_, mut events) = self.live.read(source_run, 0);
                if events.len() > 60 {
                    events.drain(0..(events.len() - 60));
                }
                let notes = self.live.notes(source_run);
                let fork_id = format!(
                    "fork-{}",
                    crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())
                );
                let _ = std::fs::create_dir_all(&forks_dir);
                let payload = json!({
                    "fork_id": fork_id,
                    "source_run": source_run,
                    "title": title,
                    "events": events,
                    "notes": notes,
                });
                let path = forks_dir.join(format!("{fork_id}.json"));
                if let Err(err) = std::fs::write(&path, serde_json::to_string_pretty(&payload).unwrap_or_default()) {
                    return mcp_err(&format!("failed writing fork snapshot: {err}"));
                }
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "thread_forked",
                    json!({ "fork_id": fork_id, "source_run": source_run, "title": title, "path": path }),
                );
                mcp_ok(&json!({ "ok": true, "fork_id": fork_id, "source_run": source_run, "path": path }).to_string())
            }
            "merge_back" => {
                let fork_id = args
                    .get("fork_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let target_run = args
                    .get("target_run")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&grant.run);
                let summary_note = args
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let (source_label, count) = if let Some(fid) = fork_id {
                    let path = forks_dir.join(format!("{fid}.json"));
                    let ok_read = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
                    let n = ok_read
                        .as_ref()
                        .and_then(|v| v["events"].as_array().map(|a| a.len()))
                        .unwrap_or(0);
                    (fid.to_string(), n)
                } else {
                    ("current".to_string(), 0)
                };
                let note_text = summary_note
                    .map(|s| format!("[Merged context from `{source_label}` ({count} events)]\n{s}"))
                    .unwrap_or_else(|| format!("[Merged context from `{source_label}` ({count} events)]"));
                match self.live.add_note_as(target_run, "master", &note_text, None) {
                    Ok(note) => {
                        self.live.notify_events(target_run);
                        self.live.push(
                            &grant.run,
                            &WebRole::agent_tag(grant),
                            "thread_merged",
                            json!({ "fork_id": source_label, "target_run": target_run, "note_id": note.id }),
                        );
                        mcp_ok(&json!({ "ok": true, "target_run": target_run, "note": note }).to_string())
                    }
                    Err(err) => mcp_err(&format!("merge_back failed: {err:#}")),
                }
            }
            other => mcp_err(&format!("`action` must be 'fork' or 'merge_back', got `{other}`")),
        }
    }

    fn handle_worktree_handoff(&self, grant: &Grant, args: &Value) -> Value {
        let Some(branch) = args.get("branch").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`branch` is required");
        };
        if !branch
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.'))
            || branch.contains("..")
        {
            return mcp_err("invalid branch name");
        }
        let root = self.root.read().unwrap().clone();
        if !root.join(".git").exists() {
            return mcp_err("current workspace is not a git repository");
        }
        let wt_slug = branch.replace('/', "-");
        let wt_path = root.join(".taskmaster").join("worktrees").join(&wt_slug);
        if let Some(parent) = wt_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut cmd = std::process::Command::new("git");
        cmd.arg("-C").arg(&root).args(["worktree", "add"]);
        let exists = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "--verify", branch])
            .output()
            .is_ok_and(|o| o.status.success());
        if !exists {
            cmd.args(["-b", branch]);
        }
        cmd.arg(&wt_path);
        if !exists
            && let Some(base_ref) = args.get("base_ref").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        {
            cmd.arg(base_ref);
        }
        let out = match cmd.output() {
            Ok(o) => o,
            Err(err) => return mcp_err(&format!("git worktree failed: {err}")),
        };
        if !out.status.success() {
            return mcp_err(&format!(
                "git worktree add failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        self.set_root(wt_path.clone());
        if let Some(cont) = args
            .get("continuation_prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let to = if grant.page == "master" { "master" } else { grant.page.as_str() };
            let _ = self.live.add_note_full(
                &grant.run,
                to,
                &format!("[Worktree handoff `{}`]\n{}", wt_path.display(), cont),
                None,
                true,
            );
        }
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "worktree_handoff",
            json!({ "branch": branch, "worktree": wt_path }),
        );
        mcp_ok(&json!({ "ok": true, "branch": branch, "worktree": wt_path }).to_string())
    }

    async fn handle_thread_launch(&self, grant: &Grant, args: &Value) -> Value {
        let Some(prompt) = args.get("prompt").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`prompt` is required");
        };
        let id = args.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let mode = args.get("mode").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(m) = mode.as_deref()
            && crate::RunMode::parse(m).is_none()
        {
            return mcp_err(&format!("invalid `mode` `{m}`: use `auto`, `agent`, or `code`"));
        }
        let workspace = args
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(ws) = workspace.as_deref()
            && !matches!(ws, "worktree" | "local")
        {
            return mcp_err(&format!("invalid `workspace` `{ws}`: use `worktree` or `local`"));
        }
        let harness = args.get("harness").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let model = args.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let base_ref = args.get("base_ref").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let yes = args.get("yes").and_then(Value::as_bool).unwrap_or(true);

        let launcher = self.run_launcher.read().unwrap().as_ref().cloned();
        let Some(launcher) = launcher else {
            return mcp_err("`thread_launch` requires an active Taskmaster daemon HTTP runtime (`tm-daemon serve`)");
        };
        let req = crate::RunLaunchRequest {
            id,
            prompt: prompt.to_string(),
            mode: mode.clone(),
            harness,
            model,
            workspace: workspace.clone(),
            base_ref,
            yes,
        };
        match launcher(req).await {
            Ok(run_id) => {
                let url = format!("/runs/{run_id}");
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "thread_launched",
                    json!({
                        "launched_run": run_id,
                        "url": url,
                        "mode": mode,
                        "workspace": workspace,
                    }),
                );
                mcp_ok(
                    &json!({
                        "ok": true,
                        "run": run_id,
                        "url": url,
                        "link": format!("[run:{run_id}]({url})"),
                    })
                    .to_string(),
                )
            }
            Err(err) => mcp_err(&format!("failed to launch thread: {err:#}")),
        }
    }

    fn handle_thread_organize(&self, grant: &Grant, args: &Value) -> Value {
        let target_run = args
            .get("run")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&grant.run);
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`action` is required (settle|unsettle|archive|unarchive|pin|unpin|snooze|unsnooze|mark_unread|mark_read)");
        };
        let records = crate::store::Records::new(self.live.store());
        let mut flags = records.flags(target_run).ok().flatten().unwrap_or_default();
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match action {
            "settle" => {
                flags.settled = true;
                flags.settled_by = Some("agent".to_string());
                flags.settled_reason = reason;
                flags.settled_at = Some(crate::time::rfc3339_now());
            }
            "unsettle" => {
                flags.settled = false;
                flags.settled_by = None;
                flags.settled_reason = None;
                flags.settled_at = None;
            }
            "archive" => flags.archived = true,
            "unarchive" => flags.archived = false,
            "pin" => flags.pinned = true,
            "unpin" => flags.pinned = false,
            "snooze" => {
                let hours = args.get("snooze_hours").and_then(Value::as_u64).unwrap_or(24).clamp(1, 24 * 365);
                flags.snoozed_until = Some(crate::time::rfc3339_after(Duration::from_secs(hours * 3600)));
                flags.unread = false;
            }
            "unsnooze" => flags.snoozed_until = None,
            "mark_unread" => flags.unread = true,
            "mark_read" => flags.unread = false,
            other => {
                return mcp_err(&format!(
                    "unknown `thread_organize` action `{other}`: use settle|unsettle|archive|unarchive|pin|unpin|snooze|unsnooze|mark_unread|mark_read"
                ));
            }
        }
        if let Err(err) = records.save_flags(target_run, &flags) {
            return mcp_err(&format!("failed to save flags for `{target_run}`: {err:#}"));
        }
        if let Some(inv) = self.flags_invalidator.read().unwrap().as_ref() {
            inv(target_run);
        }
        self.live.notify_events(target_run);
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "thread_organized",
            json!({
                "target_run": target_run,
                "action": action,
                "flags": flags,
            }),
        );
        mcp_ok(&json!({ "ok": true, "run": target_run, "action": action, "flags": flags }).to_string())
    }

    async fn handle_environment_links(&self, args: &Value) -> Value {
        let kind = args.get("kind").and_then(Value::as_str).map(str::trim).unwrap_or("all");
        if !matches!(kind, "all" | "environment" | "runner") {
            return mcp_err(&format!("invalid `kind` `{kind}`: use `all`, `environment`, or `runner`"));
        }
        let probe = args.get("probe").and_then(Value::as_bool).unwrap_or(false);
        let root = &self.project_root;
        let envs = if matches!(kind, "all" | "environment") {
            crate::mesh::list_nodes(root, "environments.json")
        } else {
            Vec::new()
        };
        let runners = if matches!(kind, "all" | "runner") {
            crate::mesh::list_nodes(root, "runners.json")
        } else {
            Vec::new()
        };
        let enrolled = if matches!(kind, "all" | "runner") {
            crate::mesh::list_enrolled_runners(root)
        } else {
            Vec::new()
        };
        let mut health = Vec::new();
        if probe {
            for node in envs.iter().chain(runners.iter()).filter(|n| n.enabled) {
                health.push(crate::mesh::probe_node(node).await);
            }
        }
        mcp_ok(
            &json!({
                "environments": envs,
                "runners": runners,
                "enrolled_runners": enrolled,
                "health": health,
            })
            .to_string(),
        )
    }

    async fn handle_environment_handoff(&self, grant: &Grant, args: &Value) -> Value {
        let Some(env_id) = args
            .get("environment_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return mcp_err("`environment_id` is required");
        };
        let Some(prompt) = args
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return mcp_err("`prompt` is required");
        };
        let target_run = args
            .get("run")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&grant.run);
        let kind = args.get("kind").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("handoff");
        if !matches!(kind, "handoff" | "run" | "command") {
            return mcp_err(&format!("invalid `kind` `{kind}`: use `handoff`, `run`, or `command`"));
        }
        let mode = args.get("mode").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("agent");
        if crate::RunMode::parse(mode).is_none() {
            return mcp_err(&format!("invalid `mode` `{mode}`: use `auto`, `agent`, or `code`"));
        }
        let yes = args.get("yes").and_then(Value::as_bool).unwrap_or(true);

        let root = &self.project_root;
        let enrolled = crate::mesh::list_enrolled_runners(root);
        if let Some(runner) = enrolled.into_iter().find(|r| r.id == env_id || r.name == env_id) {
            if !runner.enabled {
                return mcp_err(&format!("runner `{}` is currently disabled", runner.name));
            }
            let payload = json!({
                "source_run": target_run,
                "mode": mode,
                "yes": yes,
                "requested_by": WebRole::agent_tag(grant),
            });
            return match crate::mesh::enqueue_job(root, &runner.id, Some(target_run.to_string()), kind, prompt, payload) {
                Ok(job) => {
                    self.live.push(
                        &grant.run,
                        &WebRole::agent_tag(grant),
                        "environment_handoff",
                        json!({
                            "transport": "runner_queue",
                            "target_id": runner.id,
                            "target_name": runner.name,
                            "job_id": job.id,
                        }),
                    );
                    mcp_ok(
                        &json!({
                            "ok": true,
                            "transport": "runner_queue",
                            "environment_id": runner.id,
                            "environment_name": runner.name,
                            "job": job,
                        })
                        .to_string(),
                    )
                }
                Err(err) => mcp_err(&format!("failed to enqueue runner job: {err:#}")),
            };
        }

        let nodes = crate::mesh::list_nodes(root, "environments.json")
            .into_iter()
            .chain(crate::mesh::list_nodes(root, "runners.json"));
        let Some(node) = nodes.into_iter().find(|n| n.id == env_id || n.name == env_id) else {
            return mcp_err(&format!(
                "unknown environment or runner `{env_id}`; call `environment_links` first or link one in Settings"
            ));
        };
        if !node.enabled {
            return mcp_err(&format!("environment `{}` is currently disabled", node.name));
        }
        if !crate::mesh::is_allowed_node_url(&node.url) {
            return mcp_err("environment URL violates transport policy (must use https://, Tailscale, or localhost)");
        }
        let post_url = format!("{}/api/runs", node.url.trim_end_matches('/'));
        let node_id = node.id.clone();
        let body_json = json!({
            "prompt": prompt,
            "mode": mode,
            "yes": yes,
        });
        let outcome = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let vault = crate::mesh::default_vault();
            let token = vault.get("taskmaster-node", &node_id).ok().flatten();
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
            let mut req = agent.post(&post_url);
            if let Some(tok) = token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                req = req.set("Authorization", &format!("Bearer {tok}"));
            }
            match req.send_json(body_json) {
                Ok(resp) => Ok(resp.into_json::<Value>().unwrap_or_else(|_| json!({}))),
                Err(ureq::Error::Status(code, resp)) => {
                    let detail = resp.into_string().unwrap_or_default();
                    anyhow::bail!("HTTP {code}: {}", detail.trim());
                }
                Err(ureq::Error::Transport(err)) => anyhow::bail!("{err}"),
            }
        })
        .await;

        match outcome {
            Ok(Ok(reply)) => {
                let remote_run = reply.get("id").and_then(Value::as_str).map(str::to_string);
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "environment_handoff",
                    json!({
                        "transport": "remote_daemon",
                        "target_id": node.id,
                        "target_name": node.name,
                        "remote_run": remote_run,
                    }),
                );
                mcp_ok(
                    &json!({
                        "ok": true,
                        "transport": "remote_daemon",
                        "environment_id": node.id,
                        "environment_name": node.name,
                        "remote_run": remote_run,
                    })
                    .to_string(),
                )
            }
            Ok(Err(err)) => mcp_err(&format!("remote environment handoff failed: {err:#}")),
            Err(err) => mcp_err(&format!("remote environment handoff join error: {err}")),
        }
    }

    fn handle_escalate_to_planner(&self, grant: &Grant, args: &Value) -> Value {
        if WebRole::from_grant(grant) != WebRole::Worker || !*self.fast_path_escalation_enabled.read().unwrap() {
            return mcp_err("`escalate_to_planner` is only available to workers on a direct fast-path run.");
        }
        let Some(reason) = args.get("reason").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`reason` is required for escalate_to_planner");
        };
        let Some(summary) = args.get("summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`summary` is required for escalate_to_planner");
        };
        let suggested_units: Vec<String> = args
            .get("suggested_units")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(12).collect())
            .unwrap_or_default();
        let files_touched: Vec<String> = args
            .get("files_touched")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(40).collect())
            .unwrap_or_default();
        let esc = FastPathEscalation {
            page: grant.page.clone(),
            reason: reason.to_string(),
            summary: summary.to_string(),
            suggested_units,
            files_touched,
        };
        self.live.push(
            &grant.run,
            &self.parent_tag(grant),
            "escalated_to_planner",
            json!({
                "page": esc.page,
                "reason": esc.reason,
                "suggested_units": esc.suggested_units,
                "files_touched": esc.files_touched,
            }),
        );
        *self.fast_path_escalation.lock().unwrap() = Some(esc);
        mcp_ok(&json!({
            "ok": true,
            "escalated": true,
            "message": "Escalation recorded. Stop editing and summarize what was already inspected or started so Master Planning can decompose the task."
        }).to_string())
    }

    fn handle_run_import(&self, args: &Value) -> Value {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
        match action {
            "list" => {
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                let sessions = crate::history_import::discover_external_sessions(limit);
                mcp_ok(&json!({ "sessions": sessions }).to_string())
            }
            "import" => {
                let source = args.get("source").and_then(Value::as_str).unwrap_or("");
                let Some(session_id) = args.get("session_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`session_id` is required for action='import'");
                };
                let root = self.root.read().unwrap().clone();
                let records = crate::store::Records::new(Arc::new(crate::store::FileStore::new(&root)));
                match crate::history_import::import_session_by_path(&root, &records, source, session_id, None) {
                    Ok(run_id) => mcp_ok(&json!({ "ok": true, "run_id": run_id }).to_string()),
                    Err(e) => mcp_err(&format!("run_import failed: {e:#}")),
                }
            }
            other => mcp_err(&format!("unknown run_import action `{other}`")),
        }
    }

    fn handle_mcp_servers_read(&self) -> Value {
        let root = self.root.read().unwrap().clone();
        let servers = crate::mcp_user::list(&root);
        let view: Vec<Value> = servers
            .into_iter()
            .map(|s| {
                json!({
                    "name": s.name,
                    "transport": s.transport,
                    "command": s.command,
                    "args": s.args,
                    "url": s.url,
                    "env": s.env,
                    "secret_env_keys": s.secret_env_keys,
                    "roles": s.roles,
                    "enabled": s.enabled,
                    "oauth_connected": s.oauth_connected,
                    "require_approval": s.require_approval,
                })
            })
            .collect();
        mcp_ok(&json!({ "servers": view }).to_string())
    }

    fn handle_mcp_server_update(&self, args: &Value) -> Value {
        let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`name` is required");
        };
        let root = self.root.read().unwrap().clone();
        let vault = crate::web_access::default_vault();
        if args.get("remove").and_then(Value::as_bool).unwrap_or(false) {
            return match crate::mcp_user::remove(&root, &vault, name) {
                Ok(removed) => mcp_ok(&json!({ "ok": true, "removed": removed, "name": name }).to_string()),
                Err(e) => mcp_err(&format!("failed to remove MCP server `{name}`: {e:#}")),
            };
        }
        let existing = crate::mcp_user::list(&root).into_iter().find(|s| s.name == name);
        let transport = args
            .get("transport")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .or_else(|| existing.as_ref().map(|e| e.transport.clone()))
            .unwrap_or_else(|| if args.get("url").is_some() { "http".into() } else { "stdio".into() });
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|e| e.command.clone()))
            .unwrap_or_default();
        let cmd_args = args
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .or_else(|| existing.as_ref().map(|e| e.args.clone()))
            .unwrap_or_default();
        let url = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| existing.as_ref().and_then(|e| e.url.clone()));
        let env = args
            .get("env")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .or_else(|| existing.as_ref().map(|e| e.env.clone()))
            .unwrap_or_default();
        let headers = args
            .get("headers")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .or_else(|| existing.as_ref().map(|e| e.headers.clone()))
            .unwrap_or_default();
        let roles = args
            .get("roles")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .or_else(|| existing.as_ref().map(|e| e.roles.clone()))
            .unwrap_or_default();
        let enabled = args
            .get("enabled")
            .and_then(Value::as_bool)
            .or_else(|| existing.as_ref().map(|e| e.enabled))
            .unwrap_or(true);
        let require_approval = args
            .get("require_approval")
            .and_then(Value::as_bool)
            .or_else(|| existing.as_ref().map(|e| e.require_approval))
            .unwrap_or(true);

        let mut secret_env = std::collections::BTreeMap::new();
        if let Some(refs) = args.get("secret_refs").and_then(Value::as_object) {
            for (env_key, ref_val) in refs {
                let Some(secret_name) = ref_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err(&format!("`secret_refs.{env_key}` must name a secret stored via `request_secret`"));
                };
                match vault.get("taskmaster-secrets", secret_name) {
                    Ok(Some(val)) if !val.trim().is_empty() => {
                        secret_env.insert(env_key.clone(), val);
                    }
                    _ => {
                        return mcp_err(&format!(
                            "secret `{secret_name}` is not in the keychain yet; call `request_secret` with name `{secret_name}` first"
                        ));
                    }
                }
            }
        }
        let srv = crate::mcp_user::UserMcpServer {
            name: name.to_string(),
            transport,
            command,
            args: cmd_args,
            url,
            headers,
            oauth: existing.as_ref().and_then(|e| e.oauth.clone()),
            oauth_connected: existing.as_ref().is_some_and(|e| e.oauth_connected),
            env,
            secret_env_keys: existing.as_ref().map(|e| e.secret_env_keys.clone()).unwrap_or_default(),
            roles,
            enabled,
            require_approval,
            lazy: existing.as_ref().is_some_and(|e| e.lazy),
            pooled: existing.as_ref().is_some_and(|e| e.pooled),
            pinned_schema_hash: existing.as_ref().and_then(|e| e.pinned_schema_hash.clone()),
            description: existing.as_ref().and_then(|e| e.description.clone()),
        };
        match crate::mcp_user::upsert(&root, &vault, srv, &secret_env) {
            Ok(saved) => mcp_ok(&json!({ "ok": true, "server": saved }).to_string()),
            Err(e) => mcp_err(&format!("failed to update MCP server `{name}`: {e:#}")),
        }
    }
}

fn parse_optional_schema(raw: Option<&Value>) -> Result<Option<Value>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let parsed = match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            serde_json::from_str::<Value>(trimmed).map_err(|e| format!("invalid `output_schema` JSON: {e}"))?
        }
        Value::Object(_) => val.clone(),
        _ => return Err("`output_schema` must be a JSON object or JSON schema string".into()),
    };
    if !parsed.is_object() {
        return Err("`output_schema` must be a JSON object schema".into());
    }
    Ok(Some(parsed))
}

fn validate_json_schema(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(obj) = schema.as_object() else {
        return Ok(());
    };
    if let Some(ty) = obj.get("type").and_then(Value::as_str) {
        let matches = match ty {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => true,
        };
        if !matches {
            return Err(format!("{path}: expected type `{ty}`"));
        }
    }
    if let Some(allowed) = obj.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|candidate| candidate == value)
    {
        return Err(format!("{path}: value not in allowed enum"));
    }
    if let Some(val_obj) = value.as_object() {
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for r in req {
                if let Some(k) = r.as_str()
                    && !val_obj.contains_key(k)
                {
                    return Err(format!("{path}.{k}: missing required property"));
                }
            }
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, sub) in props {
                if let Some(field_val) = val_obj.get(k) {
                    validate_json_schema(sub, field_val, &format!("{path}.{k}"))?;
                }
            }
        }
    }
    if let Some(val_arr) = value.as_array()
        && let Some(item_schema) = obj.get("items")
    {
        for (i, item) in val_arr.iter().enumerate() {
            validate_json_schema(item_schema, item, &format!("{path}[{i}]"))?;
        }
    }
    Ok(())
}

#[async_trait::async_trait]
impl Extension for AgentTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        let mut tools = vec![
            json!({
                "name": "ask_user",
                "description": "Ask the user a concise clarifying question (with optional multiple-choice options) when a missing decision would materially change the result.",
                "inputSchema": {
                    "type": "object",
                    "required": ["question"],
                    "properties": {
                        "question": { "type": "string" },
                        "options": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            json!({
                "name": "request_secret",
                "description": "Request a private secret (API key, token, or sudo/CLI password) via a secure popup card. Stored in the OS keychain ('vault', default) or a 0600 file ('file') and never echoed in logs. For host commands/sudo/publish outside bwrap, prefer `host_exec` which also handles interactive password/OTP prompts automatically.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name", "label", "reason"],
                    "properties": {
                        "name": { "type": "string", "description": "Secret key name, e.g. STRIPE_API_KEY or SUDO_PASSWORD" },
                        "label": { "type": "string" },
                        "reason": { "type": "string" },
                        "delivery": { "type": "string", "enum": ["vault", "file"], "description": "Store in keychain ('vault') or write a 0600 file ('file') returning only its path" }
                    }
                }
            }),
            json!({
                "name": "cred_fetch",
                "description": "Call an external API host using vaulted credentials injected host-side (configured via Settings/Cred Proxy) without exposing tokens to prompts or sandboxed code.",
                "inputSchema": {
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": { "type": "string" },
                        "method": { "type": "string", "description": "HTTP method (GET, POST, PUT, PATCH, DELETE; default GET)" },
                        "body": { "type": "object", "description": "Optional JSON request body object" }
                    }
                }
            }),
            json!({
                "name": "host_exec",
                "description": "Run an audited command on the host PTY outside bwrap (sudo/apt/npm publish/cargo publish/gh/docker/deploy). Supports optional safe dry_run_command preview, enforces approval policy, and opens live UI cards for password/OTP/[y/N] prompts.",
                "inputSchema": {
                    "type": "object",
                    "required": ["command"],
                    "properties": {
                        "command": { "type": "string" },
                        "cwd": { "type": "string", "description": "Optional working directory (default active workspace)" },
                        "dry_run_command": { "type": "string", "description": "Optional non-mutating preview command shown in the approval card" },
                        "reason": { "type": "string" },
                        "timeout_secs": { "type": "integer", "description": "Timeout in seconds (default 900; give long work hours)" }
                    }
                }
            }),
            json!({
                "name": "ship_preflight",
                "description": "Inspect publishable targets (npm/cargo/pypi/docker + git cleanliness) or run non-mutating dry-run preflights before asking user confirmation to publish.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["inspect", "dry_run"] },
                        "target": { "type": "string", "description": "Target id (e.g. npm, cargo, pypi)" }
                    }
                }
            }),
            json!({
                "name": "html_preview",
                "description": "Verify and render self-contained HTML in headless Chromium into a PNG screenshot before calling `render_ui_preview`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["html"],
                    "properties": {
                        "title": { "type": "string" },
                        "html": { "type": "string" },
                        "width": { "type": "integer", "description": "Viewport width in px (default 960)" },
                        "height": { "type": "integer", "description": "Viewport height in px (default 640)" },
                        "emit_stream": { "type": "boolean", "description": "Also emit directly to the run UI stream if valid" }
                    }
                }
            }),
            json!({
                "name": "render_ui_preview",
                "description": "Render an interactive self-contained HTML UI mockup, component preview, diagram, or chart inline in the run stream so the user can visually inspect it immediately.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "html"],
                    "properties": {
                        "title": { "type": "string", "description": "Short caption for the visual" },
                        "html": { "type": "string", "description": "Self-contained HTML (inline <style>/<script>); use CSS vars --background, --foreground, --muted, --border, --ink, --line" },
                        "height": { "type": "integer", "description": "Frame height in CSS pixels (120-1600, default 520)" }
                    }
                }
            }),
            json!({
                "name": "submit_output",
                "description": "Submit a structured JSON output for the current delegated task or run when an output schema is expected.",
                "inputSchema": {
                    "type": "object",
                    "required": ["json"],
                    "properties": {
                        "json": { "type": "string", "description": "JSON-encoded result matching the required schema" }
                    }
                }
            }),
        ];
        if matches!(role, WebRole::Worker) && *self.fast_path_escalation_enabled.read().unwrap() {
            tools.push(json!({
                "name": "escalate_to_planner",
                "description": "Escalate a fast-path single-unit task back to Master Planning when you discover multiple independent subsystems, shared contracts, or broad changes needing parallel planning. Pass partial-work findings and stop.",
                "inputSchema": {
                    "type": "object",
                    "required": ["reason", "summary"],
                    "properties": {
                        "reason": { "type": "string", "description": "Why multiple planned units are needed" },
                        "summary": { "type": "string", "description": "Handover summary of findings, architecture discovered, and partial work already completed" },
                        "suggested_units": { "type": "array", "items": { "type": "string" } },
                        "files_touched": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }));
        }
        tools.extend([
            json!({
                "name": "thread_read",
                "description": "Read recent live events and follow-up notes for this run or another run id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "run": { "type": "string", "description": "Run id (defaults to current run)" },
                        "after": { "type": "integer", "description": "Event cursor offset (default 0)" },
                        "limit": { "type": "integer", "description": "Max events returned (1-200, default 40)" }
                    }
                }
            }),
            json!({
                "name": "thread_send",
                "description": "Send a follow-up steer or queued note to an agent page in this run or another run.",
                "inputSchema": {
                    "type": "object",
                    "required": ["message"],
                    "properties": {
                        "run": { "type": "string", "description": "Target run id (defaults to current run)" },
                        "to": { "type": "string", "description": "Target recipient (defaults to 'master')" },
                        "message": { "type": "string" },
                        "queued": { "type": "boolean", "description": "Queue for next turn instead of immediate steer" }
                    }
                }
            }),
            json!({
                "name": "queue_control",
                "description": "Inspect, edit, cancel, reorder, or promote-to-steer queued follow-up notes on a run.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "read", "edit", "cancel", "reorder", "promote_to_steer"] },
                        "run": { "type": "string", "description": "Run id (defaults to current run)" },
                        "note_id": { "type": "string", "description": "Queued note id" },
                        "text": { "type": "string", "description": "Replacement text for action='edit'" },
                        "before_id": { "type": "string", "description": "Target note id to insert before for action='reorder' (omit or empty moves to end)" }
                    }
                }
            }),
            json!({
                "name": "thread_transfer",
                "description": "Fork run context snapshot into a reusable checkpoint or merge a fork's context back into a run.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["fork", "merge_back"] },
                        "source_run": { "type": "string" },
                        "target_run": { "type": "string" },
                        "fork_id": { "type": "string" },
                        "title": { "type": "string" },
                        "summary": { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "worktree_handoff",
                "description": "Move the current session into a dedicated git worktree on a new or existing branch.",
                "inputSchema": {
                    "type": "object",
                    "required": ["branch"],
                    "properties": {
                        "branch": { "type": "string", "description": "Target git branch name" },
                        "base_ref": { "type": "string", "description": "Optional base commit/branch when creating a new branch" },
                        "continuation_prompt": { "type": "string", "description": "Optional queued note recorded for continuation in the new worktree" }
                    }
                }
            }),
            json!({
                "name": "thread_launch",
                "description": "Create and launch a new top-level Taskmaster run (separate thread/task with its own workspace/worktree and agent). Use delegate_task for subagents.",
                "inputSchema": {
                    "type": "object",
                    "required": ["prompt"],
                    "properties": {
                        "prompt": { "type": "string", "description": "Initial prompt or task description for the new top-level run" },
                        "id": { "type": "string", "description": "Optional custom run id (letters, digits, '_', '-')" },
                        "mode": { "type": "string", "enum": ["auto", "agent", "code"], "description": "Run mode: 'auto' (default), 'agent' (single agent), or 'code' (orchestrated swarm)" },
                        "harness": { "type": "string", "description": "Optional provider harness id" },
                        "model": { "type": "string", "description": "Optional model id for the new run" },
                        "workspace": { "type": "string", "enum": ["worktree", "local"], "description": "Workspace mode: 'worktree' (default) or 'local'" },
                        "base_ref": { "type": "string", "description": "Optional base branch or commit SHA when starting a worktree" },
                        "yes": { "type": "boolean", "description": "Auto-approve and start building immediately (default true)" }
                    }
                }
            }),
            json!({
                "name": "thread_organize",
                "description": "Organize a run thread: settle, unsettle, archive, unarchive, pin, unpin, snooze, unsnooze, or mark unread/read.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "run": { "type": "string", "description": "Target run id (defaults to current run)" },
                        "action": {
                            "type": "string",
                            "enum": ["settle", "unsettle", "archive", "unarchive", "pin", "unpin", "snooze", "unsnooze", "mark_unread", "mark_read"],
                            "description": "Thread organization action"
                        },
                        "snooze_hours": { "type": "integer", "description": "Hours to snooze when action='snooze' (default 24, clamped 1..=8760)" },
                        "reason": { "type": "string", "description": "Optional note stored when settling a run" }
                    }
                }
            }),
            json!({
                "name": "environment_links",
                "description": "List linked remote environments and enrolled remote runners (safe metadata only, never exposes secrets), optionally probing health.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "probe": { "type": "boolean", "description": "Probe configured HTTP nodes for reachability and version (default false)" },
                        "kind": { "type": "string", "enum": ["all", "environment", "runner"], "description": "Filter link kind (default 'all')" }
                    }
                }
            }),
            json!({
                "name": "environment_handoff",
                "description": "Hand off or queue continuation work onto a linked remote environment daemon or enrolled remote runner.",
                "inputSchema": {
                    "type": "object",
                    "required": ["environment_id", "prompt"],
                    "properties": {
                        "environment_id": { "type": "string", "description": "Target environment id, runner id, or exact name from environment_links" },
                        "prompt": { "type": "string", "description": "Continuation instruction or task brief to execute remotely" },
                        "run": { "type": "string", "description": "Source run id (defaults to current run)" },
                        "kind": { "type": "string", "enum": ["handoff", "run", "command"], "description": "Job kind when queueing on an enrolled runner (default 'handoff')" },
                        "mode": { "type": "string", "enum": ["auto", "agent", "code"], "description": "Run mode on a remote daemon (default 'agent')" },
                        "yes": { "type": "boolean", "description": "Auto-approve on remote daemon (default true)" }
                    }
                }
            }),
            json!({
                "name": "mcp_servers_read",
                "description": "List configured project MCP servers (secret keys appear only as names, never values).",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "run_import",
                "description": "List or import external Claude Code / Codex CLI session history into searchable Taskmaster runs.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "import"] },
                        "source": { "type": "string", "enum": ["claude", "codex"] },
                        "session_id": { "type": "string" },
                        "limit": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "mcp_server_update",
                "description": "Add, update, toggle, or remove a project MCP server without putting raw secrets in JSON. Use `${VAR}` in `env`/`headers` or pass `secret_refs` naming keys already captured with `request_secret`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name"],
                    "properties": {
                        "name": { "type": "string" },
                        "transport": { "type": "string", "enum": ["stdio", "http"] },
                        "command": { "type": "string" },
                        "args": { "type": "array", "items": { "type": "string" } },
                        "url": { "type": "string" },
                        "headers": { "type": "object" },
                        "env": { "type": "object" },
                        "secret_refs": { "type": "object", "description": "Map of ENV_VAR -> secret name previously saved via `request_secret`" },
                        "roles": { "type": "array", "items": { "type": "string" } },
                        "enabled": { "type": "boolean" },
                        "require_approval": { "type": "boolean" },
                        "remove": { "type": "boolean" }
                    }
                }
            }),
        ]);
        if Self::current_depth(grant) < self.max_depth {
            let single_task_schema = json!({
                "type": "object",
                "required": ["task"],
                "properties": {
                    "task": { "type": "string", "description": "Self-contained brief for the subagent" },
                    "role": { "type": "string", "description": "Job-title role (e.g. 'Rust Architecture Researcher', 'Frontend UX Researcher')" },
                    "title": { "type": "string", "description": "Optional display title overriding role label" },
                    "type": { "type": "string", "enum": ["research", "review", "design", "test", "implementation", "computer", "general"], "description": "Specialist subagent type ('computer' grants desktop & Virtual Chrome CDP tools)" },
                    "computer_use": { "type": "boolean", "description": "Grant desktop (computer_screen/computer_act) and Virtual Chrome CDP browser tools (requires Computer Access enabled)" },
                    "harness": { "type": "string", "description": "Optional provider id (defaults to active harness)" },
                    "model": { "type": "string", "description": "Optional model id" },
                    "isolation": { "type": "string", "enum": ["inherit", "worktree"], "description": "Run in inherited workspace or isolated git worktree" },
                    "writable": { "type": "boolean", "description": "Grant file write permissions inside worktree/workspace (default false)" },
                    "timeout_secs": { "type": "integer", "description": "Only when the answer is worthless after this many seconds. No limit otherwise" },
                    "output_schema": { "type": "string", "description": "Optional JSON Schema string requiring child to submit validated JSON via submit_output" }
                }
            });
            tools.push(json!({
                "name": "delegate_task",
                "description": "Spawn a specialist child subagent (use type='computer' for desktop & Virtual Chrome CDP setup when Computer Access is enabled; streams live inside the run thread and inherits .flow, LSP, git/PR, web, and sub-delegation tools) on the current or another configured harness/model.",
                "inputSchema": single_task_schema
            }));
            tools.push(json!({
                "name": "delegate_tasks",
                "description": "Spawn multiple orthogonal specialist subagents concurrently in parallel (up to 6 at once) and return all synthesized reports together.",
                "inputSchema": {
                    "type": "object",
                    "required": ["tasks"],
                    "properties": {
                        "tasks": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 8,
                            "items": single_task_schema
                        },
                        "max_concurrency": { "type": "integer", "description": "Max subagents to run simultaneously (1-6, default 4)" }
                    }
                }
            }));
        }
        tools
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "ask_user" => Some(self.handle_ask_user(grant, args).await),
            "request_secret" => Some(self.handle_request_secret(grant, args).await),
            "cred_fetch" => Some(self.handle_cred_fetch(grant, args).await),
            "host_exec" => Some(self.handle_host_exec(grant, args).await),
            "ship_preflight" => Some(self.handle_ship_preflight(args).await),
            "html_preview" => Some(self.handle_html_preview(grant, args).await),
            "render_ui_preview" => Some(self.handle_render_ui_preview(grant, args)),
            "delegate_task" => Some(self.handle_delegate_task(grant, args).await),
            "delegate_tasks" => Some(self.handle_delegate_tasks(grant, args).await),
            "submit_output" => Some(self.handle_submit_output(grant, args)),
            "thread_read" => Some(self.handle_thread_read(grant, args)),
            "thread_send" => Some(self.handle_thread_send(grant, args)),
            "queue_control" => Some(self.handle_queue_control(grant, args)),
            "thread_transfer" => Some(self.handle_thread_transfer(grant, args)),
            "worktree_handoff" => Some(self.handle_worktree_handoff(grant, args)),
            "thread_launch" => Some(self.handle_thread_launch(grant, args).await),
            "thread_organize" => Some(self.handle_thread_organize(grant, args)),
            "environment_links" => Some(self.handle_environment_links(args).await),
            "environment_handoff" => Some(self.handle_environment_handoff(grant, args).await),
            "mcp_servers_read" => Some(self.handle_mcp_servers_read()),
            "mcp_server_update" => Some(self.handle_mcp_server_update(args)),
            "run_import" => Some(self.handle_run_import(args)),
            "escalate_to_planner" => Some(self.handle_escalate_to_planner(grant, args)),
            _ => None,
        }
    }
}

fn resolve_host_cwd(default_root: &Path, raw_cwd: Option<&str>) -> Result<PathBuf, String> {
    let dir = match raw_cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { default_root.join(p) }
        }
        None => default_root.to_path_buf(),
    };
    let canonical = dir.real_path().map_err(|e| format!("invalid cwd `{}`: {e}", dir.display()))?;
    if !canonical.is_dir() {
        return Err(format!("cwd is not a directory: {}", canonical.display()));
    }
    if crate::computer_platform::is_sensitive_path(&canonical) {
        return Err(format!("cwd points to a sensitive path: {}", canonical.display()));
    }
    Ok(canonical)
}

async fn run_plain_host_dry_run(command: &str, cwd: &Path) -> Result<String, String> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "dry-run timed out after 15s".to_string())?
        .map_err(|e| format!("failed spawning dry-run: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    let scrubbed = crate::secrets::redact_text(&text);
    Ok(scrubbed.chars().take(1_200).collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PtyPromptKind {
    Secret { key: &'static str, label: &'static str },
    Confirm { options: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PtyPrompt {
    pub kind: PtyPromptKind,
    pub prompt: String,
    pub fingerprint: String,
}

pub(crate) fn detect_pty_prompt(screen_text: &str) -> Option<PtyPrompt> {
    let tail_lines: Vec<&str> = screen_text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let last = tail_lines.last()?.trim();
    if last.is_empty() {
        return None;
    }
    let window = tail_lines.join("\n");
    let low = window.to_ascii_lowercase();
    let last_low = last.to_ascii_lowercase();

    if low.contains("one-time password")
        || low.contains("enter otp")
        || low.contains("2fa code")
        || low.contains("verification code")
        || low.contains("authenticator code")
        || last_low.ends_with("otp:")
    {
        return Some(PtyPrompt {
            kind: PtyPromptKind::Secret {
                key: "HOST_OTP_CODE",
                label: "Enter 2FA / One-Time Password (OTP)",
            },
            prompt: window.clone(),
            fingerprint: format!("otp:{last}"),
        });
    }

    if low.contains("[sudo] password")
        || low.contains("enter sudo password")
        || low.contains("enter passphrase")
        || low.contains("passphrase for")
        || last_low.ends_with("password:")
        || last_low.ends_with("password for:")
        || last_low.contains("password:") && last_low.len() < 80
    {
        let key = if low.contains("sudo") { "SUDO_PASSWORD" } else { "HOST_AUTH_SECRET" };
        let label = if low.contains("sudo") { "Sudo password required" } else { "Password / passphrase required" };
        return Some(PtyPrompt {
            kind: PtyPromptKind::Secret { key, label },
            prompt: window.clone(),
            fingerprint: format!("secret:{last}"),
        });
    }

    if last_low.contains("(y/n)")
        || last_low.contains("[y/n]")
        || last_low.contains("(yes/no)")
        || last_low.contains("press enter to continue")
        || last_low.contains("press <enter>")
    {
        let options = if last_low.contains("press") {
            vec!["".into(), "Cancel".into()]
        } else {
            vec!["y".into(), "n".into()]
        };
        return Some(PtyPrompt {
            kind: PtyPromptKind::Confirm { options },
            prompt: window.clone(),
            fingerprint: format!("confirm:{last}"),
        });
    }

    None
}

fn scrub_inline_secrets(mut text: String, secrets: &[String]) -> String {
    for sec in secrets {
        let trimmed = sec.trim();
        if !trimmed.is_empty() {
            text = text.replace(trimmed, "•••");
        }
    }
    crate::secrets::redact_text(&text)
}

pub(crate) async fn execute_host_pty(
    tools: &AgentTools,
    grant: &Grant,
    command: &str,
    cwd: &Path,
    timeout: Duration,
) -> anyhow::Result<Value> {
    if !tm_harness::pty::AVAILABLE {
        anyhow::bail!("{}", tm_harness::pty::UNAVAILABLE);
    }
    let started = Instant::now();
    let (program, args_owned): (&str, Vec<&str>) = if cfg!(windows) {
        ("powershell", vec!["-NoProfile", "-Command", command])
    } else {
        ("sh", vec!["-c", command])
    };
    let mut pty = tm_harness::pty::spawn(
        Path::new(program),
        &args_owned,
        cwd,
        [("TERM", "xterm-256color"), ("NO_COLOR", "1")],
        36,
        120,
    )?;

    let mut screen = tm_harness::screen::Screen::new(36, 120);
    let mut raw_buf: Vec<u8> = Vec::new();
    let mut handled_prompts: usize = 0;
    let mut last_fingerprint = String::new();
    let mut inline_secrets: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    let mut exit_code: Option<i32> = None;
    let mut timed_out = false;
    let mut child_done = false;
    let mut idle_pending = false;
    let idle_sleep = tokio::time::sleep(Duration::from_millis(220));
    tokio::pin!(idle_sleep);

    loop {
        if child_done {
            while let Ok(Some(chunk)) = tokio::time::timeout(Duration::from_millis(30), pty.output.recv()).await {
                if raw_buf.len() < 128 * 1024 {
                    raw_buf.extend_from_slice(&chunk);
                }
                screen.feed(&chunk);
            }
            break;
        }
        tokio::select! {
            res = pty.child.wait() => {
                exit_code = res.ok().and_then(|s| s.code());
                child_done = true;
            }
            maybe = pty.output.recv() => {
                match maybe {
                    Some(chunk) => {
                        if raw_buf.len() < 128 * 1024 {
                            raw_buf.extend_from_slice(&chunk);
                        }
                        screen.feed(&chunk);
                        idle_pending = true;
                        idle_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(220));
                    }
                    None => {
                        if let Ok(st) = tokio::time::timeout(Duration::from_secs(2), pty.child.wait()).await {
                            exit_code = st.ok().and_then(|s| s.code());
                        }
                        child_done = true;
                    }
                }
            }
            () = &mut idle_sleep, if idle_pending && handled_prompts < 4 => {
                idle_pending = false;
                let scrubbed_screen = scrub_inline_secrets(screen.text(), &inline_secrets);
                if let Some(prompt) = detect_pty_prompt(&scrubbed_screen)
                    && prompt.fingerprint != last_fingerprint
                {
                    last_fingerprint = prompt.fingerprint.clone();
                    handled_prompts += 1;
                    let answer = match prompt.kind {
                        PtyPromptKind::Secret { key, label } => {
                            tools
                                .prompt_inline_interaction(
                                    grant,
                                    "secret",
                                    format!("{label}\n\n{}", prompt.prompt),
                                    Vec::new(),
                                    Some(key.to_string()),
                                )
                                .await
                        }
                        PtyPromptKind::Confirm { options } => {
                            tools
                                .prompt_inline_interaction(
                                    grant,
                                    "question",
                                    prompt.prompt,
                                    options,
                                    None,
                                )
                                .await
                        }
                    };
                    if let Some(val) = answer {
                        if val != "Cancel" && !val.is_empty() {
                            inline_secrets.push(val.clone());
                        }
                        if val == "Cancel" {
                            let _ = pty.writer.write(b"\x03");
                        } else {
                            let line = format!("{val}\r");
                            let _ = pty.writer.write(line.as_bytes());
                        }
                    } else {
                        let _ = pty.writer.write(b"\x03");
                    }
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                timed_out = true;
                let _ = pty.writer.write(b"\x03");
                break;
            }
        }
    }

    drop(pty.guard);
    let rendered = screen.text();
    let combined = if rendered.trim().is_empty() {
        String::from_utf8_lossy(&raw_buf).into_owned()
    } else {
        rendered
    };
    let clean = scrub_inline_secrets(combined, &inline_secrets);
    let clipped: String = clean.chars().rev().take(12_000).collect::<Vec<_>>().into_iter().rev().collect();
    let ok = !timed_out && exit_code == Some(0);
    Ok(json!({
        "ok": ok,
        "exit_code": exit_code,
        "timed_out": timed_out,
        "duration_ms": started.elapsed().as_millis() as u64,
        "cwd": cwd.display().to_string(),
        "command": command,
        "prompts_answered": handled_prompts,
        "output": clipped,
    }))
}

fn format_subagent_title(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Subagent".into();
    }
    if trimmed.chars().any(char::is_uppercase) || trimmed.contains(' ') {
        return trimmed.to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "research" => "Researcher".into(),
        "review" => "Reviewer".into(),
        "design" => "Designer".into(),
        "test" => "Tester".into(),
        "implementation" => "Implementer".into(),
        "computer" => "Computer Operator".into(),
        _ => {
            let mut chars = trimmed.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Subagent".into(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interaction_broker_resolves_questions_and_stores_secrets_without_echoing() {
        let broker = InteractionBroker::new();
        let (q, rx) = broker.open("run-1", "question", "Pick DB?".into(), vec!["sqlite".into(), "postgres".into()], None);
        assert_eq!(broker.pending(Some("run-1")).len(), 1);
        broker.respond(&q.id, "sqlite".into()).unwrap();
        assert_eq!(rx.await.unwrap(), "sqlite");
        assert!(broker.pending(Some("run-1")).is_empty());
    }

    #[tokio::test]
    async fn request_secret_file_delivery_writes_private_file() {
        let broker = InteractionBroker::new();
        let (q, rx) = broker.open_with_file(
            "run-sec",
            "secret",
            "API key".into(),
            Vec::new(),
            Some("TEST_TOKEN".into()),
            true,
        );
        broker.respond(&q.id, "super-secret-value".into()).unwrap();
        let status = rx.await.unwrap();
        let path_str = status.strip_prefix("stored_file:").expect("file delivery prefix");
        let path = PathBuf::from(path_str);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "super-secret-value");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn structured_output_schema_validation_enforces_types_and_required_keys() {
        let schema = json!({
            "type": "object",
            "required": ["ok", "count"],
            "properties": {
                "ok": { "type": "boolean" },
                "count": { "type": "integer" }
            }
        });
        assert!(validate_json_schema(&schema, &json!({ "ok": true, "count": 3 }), "$").is_ok());
        assert!(validate_json_schema(&schema, &json!({ "ok": true }), "$").is_err());
        assert!(validate_json_schema(&schema, &json!({ "ok": "yes", "count": 3 }), "$").is_err());
    }

    #[test]
    fn subagent_title_formats_single_word_and_preserves_custom_roles() {
        assert_eq!(format_subagent_title("research"), "Researcher");
        assert_eq!(format_subagent_title("computer"), "Computer Operator");
        assert_eq!(format_subagent_title("Rust Architecture Researcher"), "Rust Architecture Researcher");
        assert_eq!(format_subagent_title("  "), "Subagent");
    }

    #[tokio::test]
    async fn delegate_tasks_runs_parallel_children_and_streams_full_lifecycle() {
        use std::sync::atomic::AtomicUsize;

        struct FakeParallelHarness {
            in_flight: AtomicUsize,
            peak: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl Harness for FakeParallelHarness {
            fn id(&self) -> &'static str {
                "fake"
            }

            async fn run(
                &self,
                task: WorkerTask,
                _gate: Arc<dyn PermissionGate>,
                events: mpsc::Sender<HarnessEvent>,
            ) -> anyhow::Result<tm_harness::RunSummary> {
                let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                let _ = events.send(HarnessEvent::Thought { text: "Checking module map".into() }).await;
                let _ = events
                    .send(HarnessEvent::ToolCall {
                        id: "tc-1".into(),
                        name: "read_file".into(),
                        input: json!({ "file_path": "src/lib.rs" }),
                    })
                    .await;
                let _ = events
                    .send(HarnessEvent::ToolResult {
                        id: "tc-1".into(),
                        text: "ok".into(),
                        diff: None,
                    })
                    .await;
                let tag = if task.brief.contains("Rust Architecture") { "rust-ok" } else { "ui-ok" };
                let _ = events.send(HarnessEvent::Text { text: format!("Found {tag}") }).await;
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(tm_harness::RunSummary {
                    ok: true,
                    usage: tm_harness::Usage { input: 10, output: 5, cache_read: 0, cache_write: 0 },
                    cost_usd: Some(0.001),
                    denied: 0,
                    freed: None,
                    requests: Some(1),
                })
            }
        }

        let dir = std::env::temp_dir().join(format!("tm-del-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.clone()));
        let live = Arc::new(Live::new(store));
        let harness = Arc::new(FakeParallelHarness {
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        });
        let tools = AgentTools::new(dir.clone(), live.clone(), harness.clone(), Some("mock-1".into()));
        let grant = Grant { run: "r-del".into(), page: "master".into(), unit: String::new() };
        let res = tools
            .call(
                &grant,
                "delegate_tasks",
                &json!({
                    "tasks": [
                        { "role": "Rust Architecture Researcher", "type": "research", "task": "Inspect Rust crates" },
                        { "role": "Frontend UX Researcher", "type": "research", "task": "Inspect React pages" }
                    ]
                }),
            )
            .await
            .unwrap();
        assert_ne!(res["isError"], true, "{res}");
        assert!(harness.peak.load(Ordering::SeqCst) >= 2, "expected parallel execution, peak={}", harness.peak.load(Ordering::SeqCst));
        let text = res["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["count"], 2);
        assert_eq!(parsed["results"][0]["role"], "Rust Architecture Researcher");
        assert_eq!(parsed["results"][0]["reply"], "Found rust-ok");
        assert_eq!(parsed["results"][1]["role"], "Frontend UX Researcher");
        assert_eq!(parsed["results"][1]["reply"], "Found ui-ok");

        let (_, entries) = live.read("r-del", 0);
        assert!(entries.iter().any(|e| e["kind"] == "delegate_start"));
        assert!(entries.iter().any(|e| e["kind"] == "delegate_done"));
        assert!(entries.iter().any(|e| e["agent"]["id"] == "delegate/d1-1" && e["kind"] == "start"));
        assert!(entries.iter().any(|e| e["agent"]["id"] == "delegate/d1-1" && e["kind"] == "thought"));
        assert!(entries.iter().any(|e| e["agent"]["id"] == "delegate/d1-1" && e["kind"] == "tool_call"));
        assert!(entries.iter().any(|e| e["agent"]["id"] == "delegate/d1-1" && e["kind"] == "end" && e["ok"] == true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delegate_computer_grants_desktop_rules_and_respects_computer_use_flag() {
        struct CaptureComputerHarness {
            seen_framed: Mutex<Option<String>>,
            browser_allowed: Mutex<bool>,
        }

        #[async_trait::async_trait]
        impl Harness for CaptureComputerHarness {
            fn id(&self) -> &'static str {
                "fake"
            }

            async fn run(
                &self,
                task: WorkerTask,
                gate: Arc<dyn PermissionGate>,
                events: mpsc::Sender<HarnessEvent>,
            ) -> anyhow::Result<tm_harness::RunSummary> {
                *self.seen_framed.lock().unwrap() = Some(task.framed_brief());
                if let Some(d) = task.dictionary.as_ref() {
                    assert_eq!(
                        d.name.as_str(),
                        "dictionary",
                        "delegated child must mount Taskmaster MCP under `dictionary` so prefixes match WorktreeGate"
                    );
                }
                let decision = gate
                    .decide_async(&tm_harness::PermissionRequest {
                        tool: "mcp_dictionary_browser_cdp_click".into(),
                        kind: tm_harness::ToolKind::Browser,
                        paths: Vec::new(),
                        command: None,
                        url: None,
                    })
                    .await;
                *self.browser_allowed.lock().unwrap() = decision == tm_harness::Decision::Allow;
                let _ = events.send(HarnessEvent::Text { text: "Configured portal".into() }).await;
                Ok(tm_harness::RunSummary::default())
            }
        }

        let dir = std::env::temp_dir().join(format!("tm-del-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = Arc::new(CaptureComputerHarness {
            seen_framed: Mutex::new(None),
            browser_allowed: Mutex::new(false),
        });
        let tools = AgentTools::new(dir.clone(), live.clone(), harness.clone(), Some("mock-1".into()));
        let grant = Grant { run: "r-comp".into(), page: "master".into(), unit: String::new() };

        // Disabled by default -> clear error telling agent to ask user or toggle Computer Access.
        let denied = tools
            .call(&grant, "delegate_task", &json!({ "type": "computer", "task": "Open dashboard" }))
            .await
            .unwrap();
        assert_eq!(denied["isError"], true, "{denied}");
        assert!(denied["content"][0]["text"].as_str().unwrap_or("").contains("Computer access is disabled"));

        // Enable Computer Access -> spawns Computer Operator with COMPUTER_SESSION_RULES & CDP gate.
        tools.set_computer_use(true);
        let ok_res = tools
            .call(&grant, "delegate_task", &json!({ "type": "computer", "task": "Sign into console" }))
            .await
            .unwrap();
        assert_ne!(ok_res["isError"], true, "{ok_res}");
        let payload: Value = serde_json::from_str(ok_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["type"], "computer");
        assert_eq!(payload["role"], "Computer Operator");

        let framed = harness.seen_framed.lock().unwrap().clone().unwrap();
        assert!(framed.starts_with("Rules: this is a Computer session"), "unexpected framed brief: {framed}");
        assert!(*harness.browser_allowed.lock().unwrap(), "expected Virtual Chrome CDP browser_cdp_click allowed");

        let del_grant = Grant { run: "r-comp".into(), page: "master".into(), unit: "delegate:1:d1-2".into() };
        assert_eq!(WebRole::agent_tag(&del_grant), json!({ "id": "delegate/d1-2", "role": "subagent" }));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn queue_control_lists_edits_reorders_promotes_and_cancels_notes() {
        let dir = std::env::temp_dir().join(format!("tm-qctl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live.clone(), harness, None);
        let grant = Grant { run: "r-q".into(), page: "master".into(), unit: String::new() };

        let n1 = live.add_note_full("r-q", "master", "first queued", None, true).unwrap();
        let n2 = live.add_note_full("r-q", "master", "second queued", None, true).unwrap();

        let listed = tools.call(&grant, "queue_control", &json!({ "action": "list" })).await.unwrap();
        assert_ne!(listed["isError"], true);
        let lval: Value = serde_json::from_str(listed["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(lval["notes"].as_array().unwrap().len(), 2);

        let reordered = tools
            .call(&grant, "queue_control", &json!({ "action": "reorder", "note_id": n2.id, "before_id": n1.id }))
            .await
            .unwrap();
        assert_ne!(reordered["isError"], true);
        let notes = live.notes("r-q");
        assert_eq!(notes[0].id, n2.id);

        let edited = tools
            .call(&grant, "queue_control", &json!({ "action": "edit", "note_id": n1.id, "text": "updated text" }))
            .await
            .unwrap();
        assert_ne!(edited["isError"], true);
        assert_eq!(live.notes("r-q").iter().find(|n| n.id == n1.id).unwrap().text, "updated text");

        let promoted = tools
            .call(&grant, "queue_control", &json!({ "action": "promote_to_steer", "note_id": n1.id }))
            .await
            .unwrap();
        assert_ne!(promoted["isError"], true);
        assert!(!live.notes("r-q").iter().find(|n| n.id == n1.id).unwrap().queued);

        let cancelled = tools
            .call(&grant, "queue_control", &json!({ "action": "cancel", "note_id": n2.id }))
            .await
            .unwrap();
        assert_ne!(cancelled["isError"], true);
        assert_eq!(live.notes("r-q").len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn assert_strict_gemini_schema_node(schema: &Value, path: &str) {
        let Some(obj) = schema.as_object() else {
            return;
        };
        if let Some(ty) = obj.get("type") {
            assert!(
                ty.is_string(),
                "{path}: Gemini strict schema requires string `type`, got {ty}"
            );
            if ty.as_str() == Some("array") {
                let items = obj.get("items").unwrap_or_else(|| panic!("{path}: array schema must define `items`"));
                assert_strict_gemini_schema_node(items, &format!("{path}[]"));
            }
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                let prop_ty = v.get("type").unwrap_or_else(|| panic!("{path}.properties.{k}: missing `type`"));
                assert!(
                    prop_ty.is_string(),
                    "{path}.properties.{k}: expected string `type`, got {prop_ty}"
                );
                assert_strict_gemini_schema_node(v, &format!("{path}.{k}"));
            }
        }
    }

    #[test]
    fn agent_tools_schemas_pass_strict_gemini_validation() {
        let dir = std::env::temp_dir().join(format!("tm-agent-schema-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live, harness, None);
        let grant = Grant { run: "r-schema".into(), page: "master".into(), unit: String::new() };
        let list = tools.tools(&grant);
        for name in ["thread_launch", "thread_organize", "environment_links", "environment_handoff"] {
            assert!(
                list.iter().any(|t| t["name"].as_str() == Some(name)),
                "missing expected tool schema `{name}`"
            );
        }
        for tool in list {
            let tname = tool["name"].as_str().unwrap_or("<unnamed>");
            assert_strict_gemini_schema_node(&tool["inputSchema"], tname);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn thread_launch_validates_and_invokes_launcher() {
        let dir = std::env::temp_dir().join(format!("tm-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live.clone(), harness, None);
        let grant = Grant { run: "r-main".into(), page: "master".into(), unit: String::new() };

        // Without daemon launcher, reports clear error.
        let no_daemon = tools
            .call(&grant, "thread_launch", &json!({ "prompt": "Build auth" }))
            .await
            .unwrap();
        assert_eq!(no_daemon["isError"], true);

        // With launcher attached, forwards fields and emits live event.
        let captured = Arc::new(Mutex::new(None));
        let cap_ref = Arc::clone(&captured);
        tools.attach_run_launcher(Arc::new(move |req| {
            let cap = Arc::clone(&cap_ref);
            Box::pin(async move {
                *cap.lock().unwrap() = Some(req);
                Ok("run-child-99".to_string())
            })
        }));

        let res = tools
            .call(
                &grant,
                "thread_launch",
                &json!({
                    "prompt": "Audit API rate limiter",
                    "mode": "agent",
                    "harness": "codex",
                    "model": "gpt-5.2-codex",
                    "workspace": "worktree",
                    "base_ref": "main",
                    "yes": true
                }),
            )
            .await
            .unwrap();
        assert_ne!(res["isError"], true, "{res}");
        let payload: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["run"], "run-child-99");
        assert_eq!(payload["url"], "/runs/run-child-99");
        let sent = captured.lock().unwrap().take().unwrap();
        assert_eq!(sent.prompt, "Audit API rate limiter");
        assert_eq!(sent.mode.as_deref(), Some("agent"));
        assert_eq!(sent.harness.as_deref(), Some("codex"));
        assert_eq!(sent.workspace.as_deref(), Some("worktree"));

        let (_, entries) = live.read("r-main", 0);
        assert!(entries.iter().any(|e| e["kind"] == "thread_launched" && e["launched_run"] == "run-child-99"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn thread_organize_persists_flags_and_snooze_hours() {
        let dir = std::env::temp_dir().join(format!("tm-org-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.clone()));
        let records = crate::store::Records::new(Arc::clone(&store));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live, harness, None);
        let inv_count = Arc::new(AtomicU64::new(0));
        let inv_ref = Arc::clone(&inv_count);
        tools.attach_flags_invalidator(Arc::new(move |_| {
            inv_ref.fetch_add(1, Ordering::Relaxed);
        }));
        let grant = Grant { run: "r-org".into(), page: "master".into(), unit: String::new() };

        for (args, check) in [
            (json!({ "action": "pin" }), "pin"),
            (json!({ "action": "snooze", "snooze_hours": 12 }), "snooze"),
            (json!({ "action": "settle", "reason": "Merged cleanly" }), "settle"),
        ] {
            let res = tools.call(&grant, "thread_organize", &args).await.unwrap();
            assert_ne!(res["isError"], true, "{check}: {res}");
        }
        let flags = records.flags("r-org").unwrap().unwrap();
        assert!(flags.pinned);
        assert!(flags.settled);
        assert_eq!(flags.settled_reason.as_deref(), Some("Merged cleanly"));
        assert!(flags.snoozed_until.is_some());
        assert_eq!(inv_count.load(Ordering::Relaxed), 3);

        let _ = tools.call(&grant, "thread_organize", &json!({ "action": "unsnooze" })).await.unwrap();
        let _ = tools.call(&grant, "thread_organize", &json!({ "action": "mark_unread" })).await.unwrap();
        let _ = tools.call(&grant, "thread_organize", &json!({ "action": "archive" })).await.unwrap();
        let flags = records.flags("r-org").unwrap().unwrap();
        assert!(flags.snoozed_until.is_none());
        assert!(flags.unread);
        assert!(flags.archived);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn environment_links_and_handoff_queue_and_redact_secrets() {
        let dir = std::env::temp_dir().join(format!("tm-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live.clone(), harness, None);
        let grant = Grant { run: "r-env".into(), page: "master".into(), unit: String::new() };

        // Register an enrolled runner and enqueue a continuation handoff without exposing tokens.
        let enroll = crate::mesh::create_enrollment(&dir, "buildbox", vec!["linux".into()], Some(2), None).unwrap();
        let (runner, runner_token) = crate::mesh::register_runner(
            &dir,
            crate::mesh::RegisterRunnerRequest {
                enrollment_token: enroll.token,
                name: "buildbox".into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                cpus: 8,
                harnesses: vec!["claude".into()],
                labels: vec!["linux".into()],
                max_parallel: Some(2),
                public_url: None,
            },
        )
        .unwrap();

        let links_res = tools.call(&grant, "environment_links", &json!({ "probe": false })).await.unwrap();
        assert_ne!(links_res["isError"], true, "{links_res}");
        let links_txt = links_res["content"][0]["text"].as_str().unwrap();
        assert!(!links_txt.contains(&runner_token), "runner secret token must never leak");
        let links_json: Value = serde_json::from_str(links_txt).unwrap();
        assert_eq!(links_json["enrolled_runners"][0]["id"], runner.id);

        let handoff_res = tools
            .call(
                &grant,
                "environment_handoff",
                &json!({
                    "environment_id": runner.id,
                    "prompt": "Continue GPU benchmark suite"
                }),
            )
            .await
            .unwrap();
        assert_ne!(handoff_res["isError"], true, "{handoff_res}");
        let h_json: Value = serde_json::from_str(handoff_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(h_json["transport"], "runner_queue");
        assert_eq!(h_json["job"]["prompt"], "Continue GPU benchmark suite");

        let jobs = crate::mesh::list_jobs(&dir, Some(&runner.id));
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].kind, "handoff");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_pty_prompt_recognizes_passwords_otp_and_confirmations() {
        let sudo = detect_pty_prompt("[sudo] password for alice:").expect("sudo prompt");
        assert!(matches!(sudo.kind, PtyPromptKind::Secret { key: "SUDO_PASSWORD", .. }));

        let otp = detect_pty_prompt("Publishing pkg@1.0.0\nEnter OTP:").expect("otp prompt");
        assert!(matches!(otp.kind, PtyPromptKind::Secret { key: "HOST_OTP_CODE", .. }));

        let confirm = detect_pty_prompt("Proceed with release? [y/N]").expect("confirm prompt");
        assert!(matches!(confirm.kind, PtyPromptKind::Confirm { .. }));

        assert!(detect_pty_prompt("Compiled tm-daemon v2.1.0\nFinished release target").is_none());
    }

    #[tokio::test]
    async fn host_exec_rejects_blocked_and_handles_interactive_pty_prompt() {
        let dir = std::env::temp_dir().join(format!("tm-host-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::new(dir.join("runs")));
        let live = Arc::new(Live::new(store));
        let harness = tm_harness::harness("claude").unwrap();
        let tools = AgentTools::new(dir.clone(), live.clone(), harness, None);
        let run_id = format!("r-host-exec-{}", std::process::id());
        let grant = Grant { run: run_id.clone(), page: "master".into(), unit: String::new() };

        // 1. Blocked catastrophic command is rejected before approval or spawning.
        let blocked = tools.call(&grant, "host_exec", &json!({ "command": "rm -rf /" })).await.unwrap();
        assert_eq!(blocked["isError"], true);
        assert!(blocked["content"][0]["text"].as_str().unwrap().contains("blocked"));

        // 2. Interactive OTP prompt on host PTY pauses for InteractionBroker, feeds stdin, and scrubs OTP.
        if tm_harness::pty::AVAILABLE {
            live.approvals.set_run_mode(&run_id, Some(PermissionMode::FullAccess));
            let run_for_responder = run_id.clone();
            let responder = tokio::spawn(async move {
                for _ in 0..80 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let pending = InteractionBroker::global().pending(Some(&run_for_responder));
                    if let Some(item) = pending.into_iter().next() {
                        let _ = InteractionBroker::global().respond(&item.id, "492817".into());
                        return;
                    }
                }
            });
            let cmd = "printf 'Enter OTP: '; IFS= read -r otp; printf 'otp_len=%s ok\\n' \"${#otp}\"";
            let res = tools.call(&grant, "host_exec", &json!({ "command": cmd, "timeout_secs": 15 })).await.unwrap();
            let _ = responder.await;
            assert_ne!(res["isError"], true, "{res}");
            let payload: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(payload["ok"], true, "{payload}");
            assert_eq!(payload["prompts_answered"], 1, "{payload}");
            let out = payload["output"].as_str().unwrap();
            assert!(out.contains("otp_len=6 ok"), "{out}");
            assert!(!out.contains("492817"), "OTP secret must be scrubbed from output: {out}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
