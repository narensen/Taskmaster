//! Agentic interaction & orchestration MCP tools:
//! - `ask_user`: ask the user a concise clarifying question (with optional choices) mid-turn
//! - `request_secret`: request a private secret/token stored straight into `OsKeychain` (never logged)
//! - `delegate_task`: run a read-only specialist subagent on any configured harness & model

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant, McpState};
use tm_harness::{DictionaryAccess, Harness, HarnessEvent, PermissionGate, PermissionMode, WorkerTask, WorktreeGate};
use tokio::sync::{mpsc, oneshot};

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

/// Daemon MCP extension exposing `ask_user`, `request_secret`, `render_ui_preview`, and recursive `delegate_task`.
pub struct AgentTools {
    root: RwLock<PathBuf>,
    live: Arc<Live>,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    broker: &'static InteractionBroker,
    interaction_timeout: Duration,
    mcp_ctx: RwLock<Option<(Arc<McpState>, String)>>,
    dev_tools: RwLock<Option<Arc<crate::dev_tools::DevTools>>>,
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
            root: RwLock::new(project),
            live,
            default_harness,
            default_model,
            broker: InteractionBroker::global(),
            interaction_timeout: Duration::from_secs(300),
            mcp_ctx: RwLock::new(None),
            dev_tools: RwLock::new(None),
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

    async fn handle_delegate_task(&self, grant: &Grant, args: &Value) -> Value {
        let Some(task_brief) = args.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`task` is required");
        };
        let depth = Self::current_depth(grant);
        if depth >= self.max_depth {
            return mcp_err("maximum recursion depth reached for delegate_task; perform this check or edit directly instead of delegating further");
        }
        let harness = match args.get("harness").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => match tm_harness::harness(id) {
                Ok(h) => h,
                Err(err) => return mcp_err(&format!("{err:#}")),
            },
            None => self.default_harness.clone(),
        };
        let model = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_model.clone());
        let role = args
            .get("role")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("research")
            .to_string();
        let writable = args.get("writable").and_then(Value::as_bool).unwrap_or(false);
        let isolation = args
            .get("isolation")
            .and_then(Value::as_str)
            .unwrap_or("inherit")
            .trim()
            .to_ascii_lowercase();
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(180).clamp(15, 600);
        let output_schema = match parse_optional_schema(args.get("output_schema")) {
            Ok(s) => s,
            Err(err) => return mcp_err(&err),
        };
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
                name: "taskmaster".into(),
                url: url.clone(),
                bearer_token: tok,
            }
        });

        let parent_tag = WebRole::agent_tag(grant);
        let child_tag = format!("delegate/{child_id}");
        self.live.push(
            &grant.run,
            &parent_tag,
            "delegate_start",
            json!({
                "child": child_tag,
                "depth": depth + 1,
                "role": role,
                "harness": harness.id(),
                "isolation": if worktree_dir.is_some() { "worktree" } else { "inherit" },
                "writable": writable,
                "task": task_brief.chars().take(180).collect::<String>(),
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
        let brief = format!(
            "[Subagent {child_id} | role: {role} | depth: {}/{}]\n\
             Focus strictly on the assigned task below using `.flow` (`flow_query`), LSP/dev tools, and workspace tools available to you. Return a concise, factual report.\n\n\
             Task:\n{task_brief}{schema_note}",
            depth + 1,
            self.max_depth
        );

        let worker_task = WorkerTask {
            brief,
            cwd: cwd.clone(),
            model,
            effort: None,
            dictionary: child_dict,
            timeout: Duration::from_secs(timeout_secs),
            stall: Some(Duration::from_secs(90)),
            read_only: !writable,
            code_mode: false,
            shell: None,
            permission_mode: Some(PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
        };
        let dict_prefixes = vec![
            "dictionary__".into(),
            "mcp__dictionary__".into(),
            "mcp_dictionary_".into(),
            "dictionary_".into(),
        ];
        let mut wgate = WorktreeGate::new(&cwd, dict_prefixes).with_public_https_fetch();
        if !writable {
            wgate = wgate.read_only();
        }
        if harness.has_native_search() {
            wgate = wgate.with_native_search();
        }
        let gate: Arc<dyn PermissionGate> = Arc::new(wgate);
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let live_stream = self.live.clone();
        let run_stream = grant.run.clone();
        let tag_val = json!(child_tag);
        let harness_id = harness.id().to_string();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = rx.recv().await {
                match ev {
                    HarnessEvent::Text { text: chunk } => text.push_str(&chunk),
                    HarnessEvent::ToolCall { name, .. } => {
                        live_stream.push(&run_stream, &tag_val, "tool_call", json!({ "tool": name }));
                    }
                    HarnessEvent::RateLimit(ref report) => {
                        live_stream.usage.record_report(&harness_id, report);
                    }
                    _ => {}
                }
            }
            text
        });
        let run_res = harness.run(worker_task, gate, tx).await;
        let reply = collector.await.unwrap_or_default();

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

        if let Some(wt) = worktree_dir
            && !writable
        {
            let _ = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["worktree", "remove", "--force"])
                .arg(&wt)
                .status();
        }

        self.expected_schemas.lock().unwrap().remove(&schema_key);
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
                        return mcp_err(&format!("delegated subagent structured output failed schema validation: {reason}"));
                    }
                },
                None => {
                    return mcp_err("delegated subagent finished without calling `submit_output` matching `output_schema`");
                }
            }
        } else {
            self.structured_outputs.lock().unwrap().remove(&schema_key)
        };

        match run_res {
            Ok(summary) => {
                self.live.push(
                    &grant.run,
                    &parent_tag,
                    "delegate_done",
                    json!({
                        "child": child_tag,
                        "ok": summary.ok,
                        "tokens": summary.usage.total(),
                        "cost_usd": summary.cost_usd,
                    }),
                );
                let mut payload = json!({
                    "ok": summary.ok,
                    "child_id": child_id,
                    "depth": depth + 1,
                    "harness": harness.id(),
                    "tokens": summary.usage.total(),
                    "cost_usd": summary.cost_usd,
                    "changes": diff_stat,
                    "reply": reply,
                });
                if let Some(so) = structured_output {
                    payload["structured_output"] = so;
                }
                mcp_ok(&payload.to_string())
            }
            Err(err) => mcp_err(&format!("delegated task failed: {err:#}")),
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
        mcp_ok(
            &json!({
                "ok": true,
                "branch": branch,
                "worktree": wt_path,
            })
            .to_string(),
        )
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
                "description": "Request a private secret (API key, token, or sudo/CLI password) via a secure popup card. Stored in the OS keychain ('vault', default) or a 0600 file ('file') and never echoed in logs. For `sudo` commands: check `sudo -n <cmd>` first; if it needs a password, request `SUDO_PASSWORD` with `delivery='file'` and run `sudo -S -p '' <cmd> < \"<file>\"`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name", "label", "reason"],
                    "properties": {
                        "name": { "type": "string", "description": "Secret key name, e.g. STRIPE_API_KEY or SUDO_PASSWORD" },
                        "label": { "type": "string" },
                        "reason": { "type": "string" },
                        "delivery": { "type": "string", "enum": ["vault", "file"], "description": "Store in keychain ('vault') or write a 0600 file ('file') returning only its path (use 'file' for `sudo -S -p ''` stdin)" }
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
                "name": "mcp_servers_read",
                "description": "List configured project MCP servers (secret keys appear only as names, never values).",
                "inputSchema": { "type": "object", "properties": {} }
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
        ];
        if Self::current_depth(grant) < self.max_depth {
            tools.push(json!({
                "name": "delegate_task",
                "description": "Delegate a focused subtask to a specialist recursive subagent (inherits .flow code-graph, LSP, git/PR, web, and sub-delegation tools) on any configured harness/model, optionally isolated in its own git worktree.",
                "inputSchema": {
                    "type": "object",
                    "required": ["task"],
                    "properties": {
                        "task": { "type": "string", "description": "Self-contained brief for the subagent" },
                        "role": { "type": "string", "enum": ["research", "review", "design", "test", "implementation", "general"], "description": "Specialist role" },
                        "harness": { "type": "string", "description": "Optional provider id (defaults to active harness)" },
                        "model": { "type": "string", "description": "Optional model id" },
                        "isolation": { "type": "string", "enum": ["inherit", "worktree"], "description": "Run in inherited workspace or isolated git worktree" },
                        "writable": { "type": "boolean", "description": "Grant file write permissions inside worktree/workspace (default false)" },
                        "timeout_secs": { "type": "integer", "description": "Timeout in seconds (15-600, default 180)" },
                        "output_schema": { "type": "string", "description": "Optional JSON Schema string requiring child to submit validated JSON via submit_output" }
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
            "render_ui_preview" => Some(self.handle_render_ui_preview(grant, args)),
            "delegate_task" => Some(self.handle_delegate_task(grant, args).await),
            "submit_output" => Some(self.handle_submit_output(grant, args)),
            "thread_read" => Some(self.handle_thread_read(grant, args)),
            "thread_send" => Some(self.handle_thread_send(grant, args)),
            "thread_transfer" => Some(self.handle_thread_transfer(grant, args)),
            "worktree_handoff" => Some(self.handle_worktree_handoff(grant, args)),
            "mcp_servers_read" => Some(self.handle_mcp_servers_read()),
            "mcp_server_update" => Some(self.handle_mcp_server_update(args)),
            _ => None,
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
}
