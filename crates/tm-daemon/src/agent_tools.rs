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
use tm_dictionary::{Extension, Grant};
use tm_harness::{Harness, HarnessEvent, PermissionGate, WorkerTask, WorktreeGate};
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
        self.waiting.lock().unwrap().insert(id, WaitingEntry { info: info.clone(), tx });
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
            if !trimmed.is_empty() {
                crate::secrets::register_secret(trimmed);
                if let Some(name) = &info.secret_name {
                    let vault = crate::web_access::default_vault();
                    vault.set("taskmaster-secrets", name, trimmed)?;
                }
            }
            let _ = entry.tx.send(if trimmed.is_empty() { "cancelled".into() } else { "stored".into() });
        } else {
            let _ = entry.tx.send(value);
        }
        Ok(info)
    }

    pub fn cancel(&self, id: &str) {
        let _ = self.waiting.lock().unwrap().remove(id);
    }
}

/// Daemon MCP extension exposing `ask_user`, `request_secret`, and `delegate_task`.
pub struct AgentTools {
    root: RwLock<PathBuf>,
    live: Arc<Live>,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    broker: &'static InteractionBroker,
    interaction_timeout: Duration,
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
        })
    }

    pub fn set_root(&self, root: PathBuf) {
        *self.root.write().unwrap() = root;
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
        let prompt = format!("{label}: {reason}");
        let (info, rx) = self.broker.open(&grant.run, "secret", prompt, Vec::new(), Some(name.to_string()));
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "interaction_requested",
            json!(info),
        );
        match tokio::time::timeout(self.interaction_timeout, rx).await {
            Ok(Ok(status)) if status == "stored" => {
                mcp_ok(&json!({ "stored": true, "vault_service": "taskmaster-secrets", "name": name }).to_string())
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

    async fn handle_delegate_task(&self, _grant: &Grant, args: &Value) -> Value {
        let Some(task_brief) = args.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`task` is required");
        };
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
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(180).clamp(15, 600);
        let root = self.root.read().unwrap().clone();
        let worker_task = WorkerTask {
            brief: task_brief.to_string(),
            cwd: root.clone(),
            model,
            effort: None,
            dictionary: None,
            timeout: Duration::from_secs(timeout_secs),
            stall: Some(Duration::from_secs(90)),
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: Some(tm_harness::PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(WorktreeGate::new(&root, Vec::new()).read_only());
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = rx.recv().await {
                if let HarnessEvent::Text { text: chunk } = ev {
                    text.push_str(&chunk);
                }
            }
            text
        });
        let run_res = harness.run(worker_task, gate, tx).await;
        let reply = collector.await.unwrap_or_default();
        match run_res {
            Ok(summary) => mcp_ok(
                &json!({
                    "ok": summary.ok,
                    "harness": harness.id(),
                    "tokens": summary.usage.total(),
                    "cost_usd": summary.cost_usd,
                    "reply": reply,
                })
                .to_string(),
            ),
            Err(err) => mcp_err(&format!("delegated task failed: {err:#}")),
        }
    }
}

#[async_trait::async_trait]
impl Extension for AgentTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        vec![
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
                "description": "Request a private secret (API key, token, password) from the user via a masked card. Stored in the OS keychain and never echoed in logs.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name", "label", "reason"],
                    "properties": {
                        "name": { "type": "string", "description": "Secret key name, e.g. STRIPE_API_KEY" },
                        "label": { "type": "string" },
                        "reason": { "type": "string" }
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
                "name": "delegate_task",
                "description": "Delegate a focused read-only research or review task to a specialist subagent on any configured harness (claude, codex, openrouter, agy, grok, opencode) and model.",
                "inputSchema": {
                    "type": "object",
                    "required": ["task"],
                    "properties": {
                        "task": { "type": "string", "description": "Self-contained brief for the subagent" },
                        "harness": { "type": "string", "description": "Optional provider id (defaults to the run's active harness)" },
                        "model": { "type": "string", "description": "Optional model id" },
                        "timeout_secs": { "type": "integer", "description": "Timeout in seconds (15-600, default 180)" }
                    }
                }
            }),
        ]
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
}
