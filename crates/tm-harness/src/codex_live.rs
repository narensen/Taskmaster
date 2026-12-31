//! Live two-way line to Codex via `codex app-server` (JSON-RPC over stdio).
//!
//! Used only when `WorkerTask::live` is `Some`. Reuses `child::start` and `codex.rs` item/usage
//! translation helpers so event shapes stay identical to `codex exec`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{Codex, TOKEN_ENV, codex_result, error_message, item_events};
use crate::child::{AgentIo, AgentProc};
use crate::gate::{Decision, PermissionGate, PermissionRequest, ToolKind};
use crate::live::{Choice, Command as LiveCommand, ContextUse, Line, Live, Model, Offers, Question, Said, Step, StepState};
use crate::{Freed, HarnessEvent, PermissionMode, RunSummary, Session, Usage, WorkerTask};

#[derive(Debug, Clone, Copy, Default)]
struct TokenTotals {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
}

impl TokenTotals {
    fn from_breakdown(v: &Value) -> Self {
        Self {
            input: v["inputTokens"].as_u64().unwrap_or(0),
            cached: v["cachedInputTokens"].as_u64().unwrap_or(0),
            cache_write: v["cacheWriteInputTokens"].as_u64().unwrap_or(0),
            output: v["outputTokens"].as_u64().unwrap_or(0),
        }
    }

    fn regressed(&self, prev: &Self) -> bool {
        self.input < prev.input || self.cached < prev.cached || self.output < prev.output
    }

    fn delta_since(&self, prev: Option<&Self>, last: &Self) -> Self {
        match prev {
            Some(p) if !self.regressed(p) => Self {
                input: self.input.saturating_sub(p.input),
                cached: self.cached.saturating_sub(p.cached),
                cache_write: self.cache_write.saturating_sub(p.cache_write),
                output: self.output.saturating_sub(p.output),
            },
            _ => *last,
        }
    }

    fn to_usage(self) -> Usage {
        Usage {
            input: self.input.saturating_sub(self.cached),
            output: self.output,
            cache_read: self.cached,
            cache_write: self.cache_write,
        }
    }
}

struct PendingSteer {
    text: String,
    tx: oneshot::Sender<anyhow::Result<()>>,
}

struct ActiveTurn {
    turn_id: Option<String>,
    events: mpsc::Sender<HarnessEvent>,
    done_tx: Option<oneshot::Sender<anyhow::Result<RunSummary>>>,
    activity: Arc<Notify>,
    usage: Usage,
    latest_total: Option<TokenTotals>,
    requests: u32,
    saw_tool: bool,
    denied: u32,
    streamed_text_items: HashSet<String>,
    streamed_thought_items: HashSet<String>,
    started_tool_items: HashSet<String>,
    pending_steers: HashMap<String, PendingSteer>,
    /// Tracks whether `turn/completed` was already handled for this turn.
    finished: bool,
}

impl ActiveTurn {
    fn new(events: mpsc::Sender<HarnessEvent>, done_tx: oneshot::Sender<anyhow::Result<RunSummary>>) -> Self {
        Self {
            turn_id: None,
            events,
            done_tx: Some(done_tx),
            activity: Arc::new(Notify::new()),
            usage: Usage::default(),
            latest_total: None,
            requests: 0,
            saw_tool: false,
            denied: 0,
            streamed_text_items: HashSet::new(),
            streamed_thought_items: HashSet::new(),
            started_tool_items: HashSet::new(),
            pending_steers: HashMap::new(),
            finished: false,
        }
    }
}

struct LiveState {
    write_tx: mpsc::Sender<String>,
    next_id: AtomicU64,
    pending_rpc: Mutex<HashMap<u64, oneshot::Sender<anyhow::Result<Value>>>>,
    active_turn: Mutex<Option<ActiveTurn>>,
    thread_id: Mutex<Option<String>>,
    cwd: PathBuf,
    requested_model: Option<String>,
    model_used: Mutex<Option<String>>,
    latest_context: Mutex<Option<ContextUse>>,
    usage_baseline: Mutex<Option<TokenTotals>>,
    gate: Mutex<Arc<dyn PermissionGate>>,
    open_gates: AtomicUsize,
    gate_notify: Notify,
    closed: AtomicBool,
    death_reason: Mutex<Option<String>>,
    compact_waiter: Mutex<Option<oneshot::Sender<anyhow::Result<()>>>>,
    item_paths: Mutex<HashMap<String, Vec<PathBuf>>>,
    subagent_parents: Mutex<HashMap<String, String>>,
    line: Line,
}

impl LiveState {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn death_message(&self) -> String {
        self.death_reason
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "codex app-server closed".into())
    }

    fn notify_activity(&self) {
        if let Some(turn) = self.active_turn.lock().unwrap().as_ref() {
            turn.activity.notify_waiters();
        }
    }

    async fn rpc(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        if self.is_closed() {
            anyhow::bail!("{}", self.death_message());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending_rpc.lock().unwrap().insert(id, tx);
        let msg = json!({ "id": id, "method": method, "params": params });
        let serialized = serde_json::to_string(&msg)?;
        if self.write_tx.send(serialized).await.is_err() {
            self.pending_rpc.lock().unwrap().remove(&id);
            anyhow::bail!("{}", self.death_message());
        }
        match rx.await {
            Ok(res) => res,
            Err(_) => Err(anyhow::anyhow!("{}", self.death_message())),
        }
    }

    async fn notify(&self, method: &str, params: Option<Value>) -> anyhow::Result<()> {
        if self.is_closed() {
            anyhow::bail!("{}", self.death_message());
        }
        let msg = match params {
            Some(p) => json!({ "method": method, "params": p }),
            None => json!({ "method": method }),
        };
        let serialized = serde_json::to_string(&msg)?;
        self.write_tx
            .send(serialized)
            .await
            .map_err(|_| anyhow::anyhow!("{}", self.death_message()))
    }

    async fn send_response(&self, id: Value, result: Value) {
        let _ = self.write_tx.send(json!({ "id": id, "result": result }).to_string()).await;
    }

    async fn send_error(&self, id: Value, code: i64, message: &str) {
        let _ = self.write_tx.send(json!({ "id": id, "error": { "code": code, "message": message } }).to_string()).await;
    }

    /// The answer to a request has no room for words, so the reason follows as a message in the same turn.
    async fn say_why(&self, what: &str, reason: Option<String>) {
        let Some(reason) = reason.filter(|r| r != crate::NO_BY_RULE) else { return };
        let turn = self.active_turn.lock().unwrap().as_ref().and_then(|t| t.turn_id.clone());
        let thread = self.thread_id.lock().unwrap().clone();
        let text = format!("I said no to {what}: {reason}");
        let _ = self.rpc("turn/steer", json!({ "threadId": thread, "expectedTurnId": turn, "input": [{ "type": "text", "text": text, "text_elements": [] }] })).await;
    }

    fn fail_all(&self, reason: String) {
        self.closed.store(true, Ordering::Release);
        {
            let mut d = self.death_reason.lock().unwrap();
            if d.is_none() {
                *d = Some(reason.clone());
            }
        }
        let pending: Vec<_> = self.pending_rpc.lock().unwrap().drain().collect();
        for (_, tx) in pending {
            let _ = tx.send(Err(anyhow::anyhow!("{reason}")));
        }
        if let Some(tx) = self.compact_waiter.lock().unwrap().take() {
            let _ = tx.send(Err(anyhow::anyhow!("{reason}")));
        }
        if let Some(mut turn) = self.active_turn.lock().unwrap().take() {
            for (_, steer) in turn.pending_steers.drain() {
                let _ = steer.tx.send(Err(anyhow::anyhow!("{reason}")));
            }
            if let Some(done) = turn.done_tx.take() {
                let _ = done.send(Err(anyhow::anyhow!("{reason}")));
            }
        }
        self.gate_notify.notify_waiters();
    }
}

struct GateGuard {
    state: Arc<LiveState>,
}

impl GateGuard {
    fn enter(state: Arc<LiveState>) -> Self {
        state.open_gates.fetch_add(1, Ordering::AcqRel);
        state.gate_notify.notify_waiters();
        Self { state }
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.state.open_gates.fetch_sub(1, Ordering::AcqRel);
        self.state.notify_activity();
        self.state.gate_notify.notify_waiters();
    }
}

/// Build `codex app-server` command with MCP servers, web search, and code-mode config matching `codex.rs`.
fn build_app_server_cmd(codex: &Codex, task: &WorkerTask) -> Command {
    let mut args: Vec<String> = vec!["app-server".into()];
    let enforce_code_mode = task.code_mode && !task.read_only && task.dictionary.is_some();
    if enforce_code_mode {
        args.extend(["--disable".into(), "shell_tool".into()]);
    }
    if task.native_search {
        args.extend(["-c".into(), "web_search=\"live\"".into()]);
    }
    if let Some(dict) = &task.dictionary {
        args.extend(["-c".into(), format!("mcp_servers.{}.url={:?}", dict.name, dict.url)]);
        args.extend(["-c".into(), format!("mcp_servers.{}.bearer_token_env_var={TOKEN_ENV:?}", dict.name)]);
        args.extend(["-c".into(), format!("mcp_servers.{}.tool_timeout_sec=86400", dict.name)]);
        // Ours ask the person by themselves where it is needed. Codex would refuse them without a word.
        args.extend(["-c".into(), format!("mcp_servers.{}.default_tools_approval_mode=\"approve\"", dict.name)]);
    }
    for srv in &task.user_mcp_servers {
        args.extend(["-c".into(), format!("mcp_servers.{}.command={:?}", srv.name, srv.command)]);
        if !srv.args.is_empty() {
            let rendered = serde_json::to_string(&srv.args).unwrap_or_else(|_| "[]".into());
            args.extend(["-c".into(), format!("mcp_servers.{}.args={rendered}", srv.name)]);
        }
        for (k, v) in &srv.env {
            args.extend(["-c".into(), format!("mcp_servers.{}.env.{k}={v:?}", srv.name)]);
        }
    }
    if let Some(shell) = &task.shell {
        // Its own sandbox has no network and nowhere to keep packages, so that `npm install` or `cargo build` would fail.
        args.extend(["-c".into(), "sandbox_workspace_write.network_access=true".into()]);
        let roots: Vec<String> = shell.writable.iter().map(|d| { let _ = std::fs::create_dir_all(d); d.display().to_string() }).collect();
        args.extend(["-c".into(), format!("sandbox_workspace_write.writable_roots={}", serde_json::to_string(&roots).unwrap_or_else(|_| "[]".into()))]);
    }
    let mut cmd = Command::new(&codex.binary);
    cmd.args(args).current_dir(&task.cwd);
    if let Some(shell) = &task.shell {
        cmd.envs(shell.env.iter().map(|(k, v)| (k, v)));
    }
    if let Some(dict) = &task.dictionary {
        cmd.env(TOKEN_ENV, &dict.bearer_token);
    }
    cmd
}

fn sandbox_mode_for(task: &WorkerTask) -> &'static str {
    let enforce_code_mode = task.code_mode && !task.read_only && task.dictionary.is_some();
    if task.read_only || enforce_code_mode {
        "read-only"
    } else if task.permission_mode == Some(PermissionMode::FullAccess) {
        "danger-full-access"
    } else {
        "workspace-write"
    }
}

fn approval_policy_for(task: &WorkerTask) -> (Value, Option<&'static str>) {
    match task.permission_mode {
        // `on-request` runs a command in the sandbox without a word. Everything comes to the gate, which lets edits pass.
        Some(PermissionMode::Supervised | PermissionMode::AutoEdits) => (json!("untrusted"), Some("user")),
        Some(PermissionMode::FullAccess) => (json!("never"), None),
        // With `never` it also refuses the tools of the person's own servers. Those come to the gate, and nothing else does.
        Some(PermissionMode::Auto) | None => (json!({ "granular": { "mcp_elicitations": true, "rules": false, "sandbox_approval": false } }), Some("user")),
    }
}

async fn io_loop(mut io: AgentIo, mut write_rx: mpsc::Receiver<String>, state: Arc<LiveState>) {
    let exit_reason = loop {
        tokio::select! {
            biased;
            out = write_rx.recv() => {
                match out {
                    Some(line) => {
                        if let Err(err) = io.write_line(&line).await {
                            break format!("codex app-server write failed: {err}");
                        }
                    }
                    None => break "codex app-server closed".into(),
                }
            }
            line = io.next_line() => {
                match line {
                    Ok(Some(raw)) => {
                        handle_incoming_line(&raw, &state).await;
                    }
                    Ok(None) => {
                        break format!("{:#}", io.with_stderr("codex app-server exited unexpectedly").await);
                    }
                    Err(err) => {
                        break format!("{:#}", io.with_stderr(format!("codex app-server read failed: {err}")).await);
                    }
                }
            }
        }
    };
    state.fail_all(exit_reason);
}

async fn handle_incoming_line(raw: &str, state: &Arc<LiveState>) {
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let has_method = msg.get("method").and_then(|v| v.as_str()).is_some();
    let has_id = msg.get("id").is_some() && !msg["id"].is_null();

    match (has_method, has_id) {
        // Response to one of our RPC requests.
        (false, true) => {
            let Some(id) = msg["id"].as_u64() else { return };
            let tx = state.pending_rpc.lock().unwrap().remove(&id);
            if let Some(tx) = tx {
                if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                    let text = err["message"].as_str().unwrap_or("unknown rpc error");
                    let _ = tx.send(Err(anyhow::anyhow!("codex: {text}")));
                } else {
                    let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                }
            }
        }
        // Server request (approvals, user input). Spawn so reading never blocks on a gate.
        (true, true) => {
            let method = msg["method"].as_str().unwrap_or_default().to_string();
            let id = msg["id"].clone();
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let state = Arc::clone(state);
            tokio::spawn(async move {
                handle_server_request(state, id, method, params).await;
            });
        }
        // Server notification.
        (true, false) => {
            let method = msg["method"].as_str().unwrap_or_default();
            let params = msg.get("params").unwrap_or(&Value::Null);
            handle_notification(state, method, params).await;
        }
        (false, false) => {}
    }
}

async fn handle_server_request(state: Arc<LiveState>, id: Value, method: String, params: Value) {
    let _guard = GateGuard::enter(Arc::clone(&state));
    let gate = state.gate.lock().unwrap().clone();

    match method.as_str() {
        "item/commandExecution/requestApproval" | "execCommandApproval" => {
            let command = params["command"]
                .as_str()
                .map(str::to_string)
                .or_else(|| {
                    params["command"]
                        .as_array()
                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                });
            let url = params["networkApprovalContext"]["host"]
                .as_str()
                .map(|h| format!("https://{h}"));
            let kind = if url.is_some() { ToolKind::Fetch } else { ToolKind::Execute };
            let req = PermissionRequest {
                tool: "shell".into(),
                kind,
                paths: Vec::new(),
                command,
                url,
            };
            let (decision, reason) = gate.answer(&req).await;
            let allowed = decision == Decision::Allow;
            record_permission_decision(&state, "shell", allowed).await;
            state.send_response(id, json!({ "decision": if allowed { "accept" } else { "decline" } })).await;
            state.say_why(req.command.as_deref().unwrap_or("that"), reason).await;
        }
        "item/fileChange/requestApproval" | "applyPatchApproval" => {
            let item_id = params["itemId"].as_str().unwrap_or_default();
            let mut paths = state.item_paths.lock().unwrap().get(item_id).cloned().unwrap_or_default();
            if let Some(root) = params["grantRoot"].as_str().filter(|s| !s.is_empty()) {
                let p = PathBuf::from(root);
                if !paths.contains(&p) {
                    paths.push(p);
                }
            }
            if paths.is_empty()
                && let Some(obj) = params["fileChanges"].as_object()
            {
                paths.extend(obj.keys().map(PathBuf::from));
            }
            let req = PermissionRequest {
                tool: "edit".into(),
                kind: ToolKind::Edit,
                paths,
                command: None,
                url: None,
            };
            let (decision, reason) = gate.answer(&req).await;
            let allowed = decision == Decision::Allow;
            record_permission_decision(&state, "edit", allowed).await;
            state.send_response(id, json!({ "decision": if allowed { "accept" } else { "decline" } })).await;
            state.say_why(req.command.as_deref().unwrap_or("that"), reason).await;
        }
        "item/permissions/requestApproval" => {
            let perms = &params["permissions"];
            let (tool, kind, paths) = if !perms["network"].is_null() {
                ("permissions.network", ToolKind::Fetch, Vec::new())
            } else if !perms["fileSystem"].is_null() {
                let mut paths = Vec::new();
                if let Some(writes) = perms["fileSystem"]["write"].as_array() {
                    paths.extend(writes.iter().filter_map(|v| v.as_str()).map(PathBuf::from));
                }
                if let Some(reads) = perms["fileSystem"]["read"].as_array() {
                    paths.extend(reads.iter().filter_map(|v| v.as_str()).map(PathBuf::from));
                }
                ("permissions.filesystem", ToolKind::Edit, paths)
            } else {
                ("permissions", ToolKind::Other, Vec::new())
            };
            let req = PermissionRequest {
                tool: tool.into(),
                kind,
                paths,
                command: None,
                url: None,
            };
            let (decision, reason) = gate.answer(&req).await;
            let allowed = decision == Decision::Allow;
            record_permission_decision(&state, tool, allowed).await;
            let resp = if allowed {
                json!({ "permissions": perms, "scope": "turn" })
            } else {
                json!({ "permissions": {}, "scope": "turn" })
            };
            state.send_response(id, resp).await;
            state.say_why("that", reason).await;
        }
        "mcpServer/elicitation/request" => {
            let server = params["serverName"].as_str().unwrap_or_default();
            // Only the question whether a tool may run is a yes or no. A form of the server's own has nowhere to be filled in.
            let Some(tool) = elicited_tool(&params) else {
                return state.send_response(id, json!({ "action": "decline", "content": null })).await;
            };
            let req = PermissionRequest { tool: format!("mcp__{server}__{tool}"), kind: ToolKind::Other, paths: Vec::new(), command: None, url: None };
            let (decision, reason) = gate.answer(&req).await;
            let allowed = decision == Decision::Allow;
            record_permission_decision(&state, &req.tool, allowed).await;
            state.send_response(id, if allowed { json!({ "action": "accept", "content": {} }) } else { json!({ "action": "decline", "content": null }) }).await;
            state.say_why(&tool, reason).await;
        }
        "item/tool/requestUserInput" => {
            let questions: Vec<Question> = params["questions"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|q| Question {
                            id: q["id"].as_str().unwrap_or_default().to_string(),
                            title: q["header"].as_str().unwrap_or_default().to_string(),
                            text: q["question"].as_str().unwrap_or_default().to_string(),
                            choices: q["options"]
                                .as_array()
                                .map(|opts| {
                                    opts.iter()
                                        .map(|o| Choice {
                                            label: o["label"].as_str().unwrap_or_default().to_string(),
                                            about: o["description"].as_str().unwrap_or_default().to_string(),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default(),
                            several: false,
                            free: q["isOther"].as_bool().unwrap_or(false),
                            secret: q["isSecret"].as_bool().unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let said = gate.question(&questions).await;
            let mut answers = serde_json::Map::new();
            if let Some(saids) = said {
                for Said { id: qid, words } in saids {
                    answers.insert(qid, json!({ "answers": words }));
                }
            }
            state.send_response(id, json!({ "answers": Value::Object(answers) })).await;
        }
        _ => {
            state.send_error(id, -32601, &format!("unsupported server request: {method}")).await;
        }
    }
}

/// The tool Codex asks about, from its own words when it does not name it apart.
fn elicited_tool(params: &Value) -> Option<String> {
    let meta = &params["_meta"];
    if meta["codex_approval_kind"] != "mcp_tool_call" {
        return None;
    }
    let named = meta["tool_name"].as_str().or_else(|| params["message"].as_str()?.split('"').nth(1));
    Some(named.or(meta["tool_title"].as_str()).unwrap_or("a tool").to_string())
}

async fn record_permission_decision(state: &Arc<LiveState>, tool: &str, allowed: bool) {
    let tx = {
        let mut guard = state.active_turn.lock().unwrap();
        if let Some(turn) = guard.as_mut() {
            if !allowed {
                turn.denied = turn.denied.saturating_add(1);
            }
            Some(turn.events.clone())
        } else {
            None
        }
    };
    if let Some(tx) = tx {
        let _ = tx
            .send(HarnessEvent::PermissionDecided {
                tool: tool.to_string(),
                allowed,
            })
            .await;
    }
}

fn wrap_if_subagent(state: &LiveState, notif_thread_id: Option<&str>, event: HarnessEvent) -> HarnessEvent {
    let main_id = state.thread_id.lock().unwrap().clone();
    if let (Some(tid), Some(main)) = (notif_thread_id, main_id.as_deref())
        && !tid.is_empty()
        && tid != main
    {
        let under = state
            .subagent_parents
            .lock()
            .unwrap()
            .get(tid)
            .cloned()
            .unwrap_or_else(|| tid.to_string());
        return HarnessEvent::Inside {
            under,
            event: Box::new(event),
        };
    }
    event
}

fn is_main_thread(state: &LiveState, notif_thread_id: Option<&str>) -> bool {
    let main_id = state.thread_id.lock().unwrap().clone();
    match (notif_thread_id, main_id.as_deref()) {
        (Some(tid), Some(main)) => tid == main,
        _ => true,
    }
}

async fn emit_active(state: &LiveState, notif_thread_id: Option<&str>, events: Vec<HarnessEvent>) {
    if events.is_empty() {
        return;
    }
    let tx = state.active_turn.lock().unwrap().as_ref().map(|t| t.events.clone());
    let Some(tx) = tx else { return };
    for ev in events {
        let wrapped = wrap_if_subagent(state, notif_thread_id, ev);
        let _ = tx.send(wrapped).await;
    }
}

async fn handle_notification(state: &Arc<LiveState>, method: &str, params: &Value) {
    state.notify_activity();
    let notif_thread_id = params["threadId"].as_str();
    let main_thread = is_main_thread(state, notif_thread_id);

    match method {
        "turn/started" if main_thread => {
            if let Some(tid) = params["turn"]["id"].as_str().filter(|s| !s.is_empty()) {
                let mut guard = state.active_turn.lock().unwrap();
                if let Some(turn) = guard.as_mut()
                    && turn.turn_id.is_none()
                {
                    turn.turn_id = Some(tid.to_string());
                }
            }
        }
        "item/agentMessage/delta" => {
            let delta = params["delta"].as_str().unwrap_or_default();
            let item_id = params["itemId"].as_str().unwrap_or_default();
            if !delta.is_empty() {
                if main_thread
                    && !item_id.is_empty()
                    && let Some(turn) = state.active_turn.lock().unwrap().as_mut()
                {
                    turn.streamed_text_items.insert(item_id.to_string());
                }
                emit_active(state, notif_thread_id, vec![HarnessEvent::Text { text: delta.to_string() }]).await;
            }
        }
        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
            let delta = params["delta"].as_str().unwrap_or_default();
            let item_id = params["itemId"].as_str().unwrap_or_default();
            if !delta.is_empty() {
                if main_thread
                    && !item_id.is_empty()
                    && let Some(turn) = state.active_turn.lock().unwrap().as_mut()
                {
                    turn.streamed_thought_items.insert(item_id.to_string());
                }
                emit_active(state, notif_thread_id, vec![HarnessEvent::Thought { text: delta.to_string() }]).await;
            }
        }
        "item/started" => {
            let item = &params["item"];
            let out = translate_item_started(state, item, main_thread);
            emit_active(state, notif_thread_id, out).await;
        }
        "item/completed" => {
            let item = &params["item"];
            let (out, compacted) = translate_item_completed(state, item, main_thread);
            emit_active(state, notif_thread_id, out).await;
            if compacted && let Some(tx) = state.compact_waiter.lock().unwrap().take() {
                let _ = tx.send(Ok(()));
            }
        }
        "turn/plan/updated" => {
            let steps: Vec<Step> = params["plan"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let text = s["step"].as_str()?.to_string();
                            let state = match s["status"].as_str().unwrap_or("pending") {
                                "inProgress" | "in_progress" => StepState::Doing,
                                "completed" | "done" => StepState::Done,
                                _ => StepState::Waiting,
                            };
                            Some(Step { text, state })
                        })
                        .collect()
                })
                .unwrap_or_default();
            emit_active(state, notif_thread_id, vec![HarnessEvent::Steps(steps)]).await;
        }
        "thread/tokenUsage/updated" if main_thread => {
            let tu = &params["tokenUsage"];
            let total = TokenTotals::from_breakdown(&tu["total"]);
            let last = TokenTotals::from_breakdown(&tu["last"]);
            let used = tu["last"]["totalTokens"]
                .as_u64()
                .filter(|&n| n > 0)
                .unwrap_or_else(|| last.input.saturating_add(last.output));
            let window = tu["modelContextWindow"].as_u64();
            let ctx = ContextUse { used, window };
            *state.latest_context.lock().unwrap() = Some(ctx.clone());

            let turn_usage = {
                let baseline = state.usage_baseline.lock().unwrap();
                total.delta_since(baseline.as_ref(), &last).to_usage()
            };
            if let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
                turn.usage = turn_usage;
                turn.latest_total = Some(total);
            }
            emit_active(state, notif_thread_id, vec![HarnessEvent::Context(ctx)]).await;
        }
        "thread/compacted" if main_thread => {
            emit_active(state, notif_thread_id, vec![HarnessEvent::Compacted]).await;
            if let Some(tx) = state.compact_waiter.lock().unwrap().take() {
                let _ = tx.send(Ok(()));
            }
        }
        "account/rateLimits/updated" => {
            if let Some(report) = crate::parse_rate_limit_value(params, "codex-cli") {
                emit_active(state, notif_thread_id, vec![HarnessEvent::RateLimit(report)]).await;
            }
        }
        "model/rerouted" if main_thread => {
            if let Some(used) = params["toModel"].as_str().filter(|s| !s.is_empty()) {
                let changed = {
                    let mut m = state.model_used.lock().unwrap();
                    let diff = m.as_deref() != Some(used);
                    if diff {
                        *m = Some(used.to_string());
                    }
                    diff
                };
                if changed {
                    emit_active(
                        state,
                        notif_thread_id,
                        vec![HarnessEvent::ModelSelected {
                            requested: state.requested_model.clone(),
                            used: used.to_string(),
                        }],
                    )
                    .await;
                }
            }
        }
        "turn/completed" if main_thread => {
            // If a compact() call was waiting for a compaction turn to finish, unblock it.
            if let Some(tx) = state.compact_waiter.lock().unwrap().take() {
                let _ = tx.send(Ok(()));
            }
            let turn_obj = &params["turn"];
            let turn_id = turn_obj["id"].as_str().unwrap_or_default().to_string();
            let status = turn_obj["status"].as_str().unwrap_or("completed");

            // Update baseline for the next turn from the latest observed total if available.
            let taken = {
                let mut guard = state.active_turn.lock().unwrap();
                match guard.as_mut() {
                    Some(t) if !t.finished => {
                        t.finished = true;
                        guard.take()
                    }
                    _ => None,
                }
            };
            let Some(mut turn) = taken else { return };

            if let Some(total) = turn.latest_total {
                *state.usage_baseline.lock().unwrap() = Some(total);
            }

            // Any pending steer whose userMessage was never recorded did NOT reach the agent in this turn.
            for (_, steer) in turn.pending_steers.drain() {
                let _ = steer.tx.send(Err(anyhow::anyhow!("turn ended before the steer was read")));
            }

            let effective_id = if !turn_id.is_empty() {
                turn_id
            } else {
                turn.turn_id.clone().unwrap_or_default()
            };

            let requests = (turn.requests > 0).then_some(turn.requests).or(Some(1));
            let result = match status {
                "completed" => {
                    if !effective_id.is_empty() {
                        let _ = turn.events.send(HarnessEvent::Mark(effective_id)).await;
                    }
                    Ok(RunSummary {
                        ok: true,
                        usage: turn.usage,
                        cost_usd: None,
                        denied: turn.denied,
                        freed: None,
                        requests,
                    })
                }
                "interrupted" => Ok(RunSummary {
                    ok: false,
                    usage: turn.usage,
                    cost_usd: None,
                    denied: turn.denied,
                    freed: None,
                    requests,
                }),
                "failed" => {
                    let msg = error_message(&turn_obj["error"]);
                    Err(anyhow::anyhow!("codex: {msg}"))
                }
                other => Err(anyhow::anyhow!("codex: unexpected turn status `{other}`")),
            };
            if let Some(done) = turn.done_tx.take() {
                let _ = done.send(result);
            }
        }
        _ => {}
    }
}

fn confirm_steer(state: &LiveState, item: &Value) {
    let mut guard = state.active_turn.lock().unwrap();
    let Some(turn) = guard.as_mut() else { return };
    if turn.pending_steers.is_empty() {
        return;
    }
    if let Some(client_id) = item["clientId"].as_str().filter(|s| !s.is_empty())
        && let Some(steer) = turn.pending_steers.remove(client_id)
    {
        let _ = steer.tx.send(Ok(()));
        return;
    }
    // Fallback when a server omits `clientId`: match exact text of the userMessage.
    let text: String = item["content"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if !text.is_empty()
        && let Some(key) = turn
            .pending_steers
            .iter()
            .find(|(_, s)| s.text == text)
            .map(|(k, _)| k.clone())
        && let Some(steer) = turn.pending_steers.remove(&key)
    {
        let _ = steer.tx.send(Ok(()));
    }
}

fn translate_item_started(state: &LiveState, item: &Value, main_thread: bool) -> Vec<HarnessEvent> {
    let id = item["id"].as_str().unwrap_or_default().to_string();
    match item["type"].as_str() {
        Some("userMessage") if main_thread => {
            confirm_steer(state, item);
            Vec::new()
        }
        Some("commandExecution") => {
            if main_thread && let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
                turn.started_tool_items.insert(id.clone());
            }
            vec![HarnessEvent::ToolCall {
                id,
                name: "shell".into(),
                input: item["command"].clone(),
            }]
        }
        Some("fileChange") => {
            let paths: Vec<PathBuf> = item["changes"]
                .as_array()
                .map(|arr| arr.iter().filter_map(|c| c["path"].as_str()).map(PathBuf::from).collect())
                .unwrap_or_default();
            if !id.is_empty() && !paths.is_empty() {
                state.item_paths.lock().unwrap().insert(id.clone(), paths);
            }
            if main_thread && let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
                turn.started_tool_items.insert(id.clone());
            }
            vec![HarnessEvent::ToolCall {
                id,
                name: "edit".into(),
                input: item["changes"].clone(),
            }]
        }
        Some("mcpToolCall") => {
            let server = item["server"].as_str().unwrap_or_default();
            let tool = item["tool"].as_str().unwrap_or_default();
            if main_thread && let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
                turn.started_tool_items.insert(id.clone());
            }
            vec![HarnessEvent::ToolCall {
                id,
                name: format!("{server}__{tool}"),
                input: item["arguments"].clone(),
            }]
        }
        Some("collabAgentToolCall") => {
            if let Some(receivers) = item["receiverThreadIds"].as_array() {
                let mut map = state.subagent_parents.lock().unwrap();
                for r in receivers {
                    if let Some(rtid) = r.as_str().filter(|s| !s.is_empty()) {
                        map.insert(rtid.to_string(), id.clone());
                    }
                }
            }
            if main_thread && let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
                turn.started_tool_items.insert(id.clone());
            }
            let tool = item["tool"].as_str().unwrap_or("agent");
            vec![HarnessEvent::ToolCall {
                id,
                name: format!("subagent__{tool}"),
                input: item.clone(),
            }]
        }
        Some("subAgentActivity") => translate_subagent_activity(state, item),
        _ => Vec::new(),
    }
}

fn translate_subagent_activity(state: &LiveState, item: &Value) -> Vec<HarnessEvent> {
    let id = item["id"].as_str().unwrap_or_default().to_string();
    let kind = item["kind"].as_str().unwrap_or("activity");
    let agent_tid = item["agentThreadId"].as_str().unwrap_or_default();
    let under = state
        .subagent_parents
        .lock()
        .unwrap()
        .get(agent_tid)
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if !agent_tid.is_empty() { agent_tid.to_string() } else { id.clone() });
    vec![HarnessEvent::Inside {
        under,
        event: Box::new(HarnessEvent::ToolCall {
            id,
            name: format!("subagent.{kind}"),
            input: json!({
                "agentThreadId": item["agentThreadId"],
                "agentPath": item["agentPath"],
                "kind": kind,
            }),
        }),
    }]
}

/// Convert a v2 camelCase item into `codex.rs` `item_events` / `codex_result` shape without duplicating logic.
fn normalize_v2_item(item: &Value) -> Option<Value> {
    match item["type"].as_str()? {
        "agentMessage" => Some(json!({
            "id": item["id"],
            "type": "agent_message",
            "text": item["text"],
        })),
        "reasoning" => {
            let text = join_reasoning_text(item);
            (!text.is_empty()).then(|| {
                json!({
                    "id": item["id"],
                    "type": "reasoning",
                    "text": text,
                })
            })
        }
        "commandExecution" => Some(json!({
            "id": item["id"],
            "type": "command_execution",
            "command": item["command"],
            "aggregated_output": item["aggregatedOutput"],
            "exit_code": item["exitCode"],
        })),
        "fileChange" => Some(json!({
            "id": item["id"],
            "type": "file_change",
            "changes": item["changes"],
        })),
        "mcpToolCall" => {
            let mut obj = json!({
                "id": item["id"],
                "type": "mcp_tool_call",
                "server": item["server"],
                "tool": item["tool"],
                "arguments": item["arguments"],
            });
            if !item["result"].is_null() {
                obj["result"] = item["result"].clone();
            } else if let Some(msg) = item["error"]["message"].as_str() {
                obj["output"] = Value::String(msg.to_string());
            }
            Some(obj)
        }
        _ => None,
    }
}

fn join_reasoning_text(item: &Value) -> String {
    let join = |key: &str| {
        item[key]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    };
    let content = join("content");
    if !content.is_empty() {
        content
    } else {
        join("summary")
    }
}

fn translate_item_completed(state: &LiveState, item: &Value, main_thread: bool) -> (Vec<HarnessEvent>, bool) {
    let id = item["id"].as_str().unwrap_or_default().to_string();
    let item_type = item["type"].as_str().unwrap_or_default();

    if item_type == "userMessage" {
        if main_thread {
            confirm_steer(state, item);
        }
        return (Vec::new(), false);
    }
    if item_type == "contextCompaction" {
        return (vec![HarnessEvent::Compacted], true);
    }
    if item_type == "fileChange" && !id.is_empty() {
        state.item_paths.lock().unwrap().remove(&id);
    }
    if item_type == "collabAgentToolCall" {
        if let Some(receivers) = item["receiverThreadIds"].as_array() {
            let mut map = state.subagent_parents.lock().unwrap();
            for r in receivers {
                if let Some(rtid) = r.as_str().filter(|s| !s.is_empty()) {
                    map.insert(rtid.to_string(), id.clone());
                }
            }
        }
        let already_started = main_thread
            && state
                .active_turn
                .lock()
                .unwrap()
                .as_mut()
                .is_some_and(|t| t.started_tool_items.remove(&id));
        let mut out = Vec::new();
        if !already_started {
            let tool = item["tool"].as_str().unwrap_or("agent");
            out.push(HarnessEvent::ToolCall {
                id: id.clone(),
                name: format!("subagent__{tool}"),
                input: item.clone(),
            });
        }
        if !item["agentsStates"].is_null() {
            out.push(HarnessEvent::ToolResult {
                id,
                text: crate::clip_result(&item["agentsStates"].to_string()),
                diff: None,
            });
        }
        return (out, false);
    }
    if item_type == "subAgentActivity" {
        return (translate_subagent_activity(state, item), false);
    }

    if main_thread {
        let is_tool = matches!(item_type, "commandExecution" | "fileChange" | "mcpToolCall");
        let is_model = matches!(item_type, "agentMessage" | "reasoning") || is_tool;
        if let Some(turn) = state.active_turn.lock().unwrap().as_mut() {
            if is_model && (turn.requests == 0 || turn.saw_tool) {
                turn.requests = turn.requests.saturating_add(1);
                turn.saw_tool = false;
            }
            if is_tool {
                turn.saw_tool = true;
            }
        }
    }

    let Some(normalized) = normalize_v2_item(item) else {
        return (Vec::new(), false);
    };

    if main_thread {
        let mut guard = state.active_turn.lock().unwrap();
        if let Some(turn) = guard.as_mut() {
            if item_type == "agentMessage" && turn.streamed_text_items.remove(&id) {
                return (Vec::new(), false);
            }
            if item_type == "reasoning" && turn.streamed_thought_items.remove(&id) {
                return (Vec::new(), false);
            }
            if matches!(item_type, "commandExecution" | "fileChange" | "mcpToolCall")
                && turn.started_tool_items.remove(&id)
            {
                let res = codex_result(&id, &normalized).into_iter().collect();
                return (res, false);
            }
        }
    }

    (item_events(&normalized), false)
}

struct CodexLiveHandle {
    state: Arc<LiveState>,
}

#[async_trait]
impl Live for CodexLiveHandle {
    fn offers(&self) -> Offers {
        Offers {
            steer: true,
            questions: true,
            approvals: true,
            compact: true,
            fork: true,
        }
    }

    async fn steer(&self, text: String) -> anyhow::Result<()> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let thread_id = self
            .state
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("codex session has no thread id yet"))?;

        let client_id = format!("tm-steer-{}", self.state.next_id.fetch_add(1, Ordering::Relaxed));
        let (receipt_tx, receipt_rx) = oneshot::channel();

        let expected_turn_id = {
            let mut guard = self.state.active_turn.lock().unwrap();
            let Some(turn) = guard.as_mut() else {
                anyhow::bail!("no turn is currently running");
            };
            let Some(tid) = turn.turn_id.clone() else {
                anyhow::bail!("the turn has not started yet");
            };
            turn.pending_steers.insert(
                client_id.clone(),
                PendingSteer {
                    text: text.clone(),
                    tx: receipt_tx,
                },
            );
            tid
        };

        let rpc_res = self
            .state
            .rpc(
                "turn/steer",
                json!({
                    "threadId": thread_id,
                    "expectedTurnId": expected_turn_id,
                    "clientUserMessageId": client_id,
                    "input": [{ "type": "text", "text": text, "text_elements": [] }],
                }),
            )
            .await;

        if let Err(err) = rpc_res {
            if let Some(turn) = self.state.active_turn.lock().unwrap().as_mut() {
                turn.pending_steers.remove(&client_id);
            }
            return Err(err);
        }

        // Wait until the engine records the steered userMessage (Ok) or the turn ends without reading it (Err).
        match receipt_rx.await {
            Ok(res) => res,
            Err(_) => Err(anyhow::anyhow!("turn ended before the steer was read")),
        }
    }

    async fn interrupt(&self) -> anyhow::Result<()> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let thread_id = self
            .state
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("codex session has no thread id yet"))?;
        let turn_id = self
            .state
            .active_turn
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|t| t.turn_id.clone())
            .ok_or_else(|| anyhow::anyhow!("no turn is currently running"))?;

        self.state
            .rpc("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id }))
            .await?;
        Ok(())
    }

    async fn compact(&self) -> anyhow::Result<()> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        if self.state.active_turn.lock().unwrap().is_some() {
            anyhow::bail!("cannot compact while a turn is running");
        }
        let thread_id = self
            .state
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("codex session has no thread id yet"))?;

        let (tx, rx) = oneshot::channel();
        *self.state.compact_waiter.lock().unwrap() = Some(tx);

        if let Err(err) = self
            .state
            .rpc("thread/compact/start", json!({ "threadId": thread_id }))
            .await
        {
            self.state.compact_waiter.lock().unwrap().take();
            return Err(err);
        }

        match rx.await {
            Ok(res) => res,
            Err(_) => Err(anyhow::anyhow!("{}", self.state.death_message())),
        }
    }

    async fn context(&self) -> anyhow::Result<ContextUse> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        Ok(self.state.latest_context.lock().unwrap().clone().unwrap_or_default())
    }

    async fn commands(&self) -> anyhow::Result<Vec<LiveCommand>> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let res = self
            .state
            .rpc("skills/list", json!({ "cwds": [self.state.cwd.display().to_string()] }))
            .await?;
        let mut out = Vec::new();
        if let Some(entries) = res["data"].as_array() {
            for entry in entries {
                if let Some(skills) = entry["skills"].as_array() {
                    for s in skills {
                        if s["enabled"].as_bool() == Some(false) {
                            continue;
                        }
                        let name = s["name"].as_str().unwrap_or_default().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        let about = s["interface"]["shortDescription"]
                            .as_str()
                            .or_else(|| s["shortDescription"].as_str())
                            .or_else(|| s["description"].as_str())
                            .unwrap_or_default()
                            .to_string();
                        out.push(LiveCommand {
                            name,
                            about,
                            hint: String::new(),
                            skill: true,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    async fn models(&self) -> anyhow::Result<Vec<Model>> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..16 {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let res = self.state.rpc("model/list", params).await?;
            if let Some(data) = res["data"].as_array() {
                for m in data {
                    if m["hidden"].as_bool() == Some(true) {
                        continue;
                    }
                    let id = m["id"]
                        .as_str()
                        .or_else(|| m["model"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    if id.is_empty() {
                        continue;
                    }
                    let name = m["displayName"].as_str().unwrap_or(&id).to_string();
                    let about = m["description"].as_str().unwrap_or_default().to_string();
                    let efforts = m["supportedReasoningEfforts"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|e| e["reasoningEffort"].as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let default_effort = m["defaultReasoningEffort"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let standard = m["isDefault"].as_bool().unwrap_or(false);
                    out.push(Model {
                        id,
                        name,
                        about,
                        efforts,
                        default_effort,
                        standard,
                    });
                }
            }
            cursor = res["nextCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    async fn fork(&self, mark: &str) -> anyhow::Result<String> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let thread_id = self
            .state
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("codex session has no thread id yet"))?;
        let mut params = json!({
            "threadId": thread_id,
            "excludeTurns": true,
        });
        if !mark.is_empty() {
            params["lastTurnId"] = Value::String(mark.to_string());
        }
        let res = self.state.rpc("thread/fork", params).await?;
        let forked_id = res["thread"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("codex: thread/fork did not return a thread id"))?;
        Ok(forked_id.to_string())
    }

    async fn limits(&self) -> anyhow::Result<Value> {
        if self.state.is_closed() {
            anyhow::bail!("{}", self.state.death_message());
        }
        let thread_id = self.state.thread_id.lock().unwrap().clone();
        let params = match thread_id {
            Some(tid) => json!({ "threadId": tid }),
            None => json!({}),
        };
        self.state.rpc("account/rateLimits/read", params).await
    }
}

struct CodexLiveSession {
    state: Arc<LiveState>,
    handle: Arc<dyn Live>,
    proc: Option<AgentProc>,
    io_task: Option<JoinHandle<()>>,
    task: WorkerTask,
    thread_id: String,
    model_used: Option<String>,
}

impl CodexLiveSession {
    fn clear_line_if_ours(&self) {
        if let Some(current) = self.state.line.get()
            && Arc::ptr_eq(&current, &self.handle)
        {
            self.state.line.set(None);
        }
    }

    fn shutdown_io(&mut self) {
        self.state.closed.store(true, Ordering::Release);
        self.clear_line_if_ours();
        if let Some(task) = self.io_task.take() {
            task.abort();
        }
    }
}

impl Drop for CodexLiveSession {
    fn drop(&mut self) {
        // Never delete the persisted Codex thread so it can still be resumed by id.
        self.shutdown_io();
    }
}

#[async_trait]
impl crate::Session for CodexLiveSession {
    async fn follow_up(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        let dead = self.state.is_closed() || self.proc.as_mut().is_some_and(AgentProc::is_dead);
        if dead {
            let reason = self.state.death_message();
            self.clear_line_if_ours();
            return Err(crate::WarmSessionDead { reason }.into());
        }
        let res = run_turn(&self.state, &self.thread_id, &self.task, &text, events, timeout).await;
        self.model_used = self.state.model_used.lock().unwrap().clone();
        res
    }

    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        *self.state.gate.lock().unwrap() = gate;
    }

    fn session_id(&self) -> Option<&str> {
        Some(&self.thread_id)
    }

    fn model_used(&self) -> Option<&str> {
        self.model_used.as_deref().or(self.task.model.as_deref())
    }

    fn detach(mut self: Box<Self>) -> Option<String> {
        self.shutdown_io();
        Some(self.thread_id.clone())
    }

    async fn close(mut self: Box<Self>) -> Freed {
        self.shutdown_io();
        match self.proc.take() {
            Some(proc) => proc.release().await,
            None => Freed::default(),
        }
    }
}

/// Wait for `done_rx` while respecting `timeout` and `stall`, pausing both timers while a gate request is open.
async fn await_turn(
    state: &Arc<LiveState>,
    activity: Arc<Notify>,
    mut done_rx: oneshot::Receiver<anyhow::Result<RunSummary>>,
    timeout: Duration,
    stall: Option<Duration>,
) -> anyhow::Result<RunSummary> {
    let mut remaining_turn = timeout;
    let mut remaining_stall = stall;
    loop {
        if state.open_gates.load(Ordering::Acquire) > 0 {
            tokio::select! {
                res = &mut done_rx => {
                    return match res {
                        Ok(r) => r,
                        Err(_) => Err(anyhow::anyhow!("{}", state.death_message())),
                    };
                }
                _ = state.gate_notify.notified() => {
                    remaining_stall = stall;
                    continue;
                }
            }
        }

        let started = tokio::time::Instant::now();
        let step = match remaining_stall {
            Some(s) => remaining_turn.min(s),
            None => remaining_turn,
        };
        let sleep = tokio::time::sleep(step);
        tokio::pin!(sleep);

        tokio::select! {
            res = &mut done_rx => {
                return match res {
                    Ok(r) => r,
                    Err(_) => Err(anyhow::anyhow!("{}", state.death_message())),
                };
            }
            _ = activity.notified() => {
                let elapsed = started.elapsed();
                remaining_turn = remaining_turn.saturating_sub(elapsed);
                remaining_stall = stall;
            }
            _ = state.gate_notify.notified() => {
                let elapsed = started.elapsed();
                remaining_turn = remaining_turn.saturating_sub(elapsed);
                remaining_stall = stall;
            }
            _ = &mut sleep => {
                let elapsed = started.elapsed();
                remaining_turn = remaining_turn.saturating_sub(elapsed);
                if state.open_gates.load(Ordering::Acquire) > 0 {
                    remaining_stall = stall;
                    continue;
                }
                if let Some(s) = remaining_stall {
                    if s <= elapsed && remaining_turn > Duration::ZERO {
                        return Err(crate::Stalled(stall.unwrap_or(s)).into());
                    }
                    remaining_stall = Some(s.saturating_sub(elapsed));
                }
                if remaining_turn.is_zero() {
                    return Err(anyhow::anyhow!("codex timed out after {:?}", timeout));
                }
            }
        }
    }
}

async fn run_turn(
    state: &Arc<LiveState>,
    thread_id: &str,
    task: &WorkerTask,
    prompt: &str,
    events: mpsc::Sender<HarnessEvent>,
    timeout: Duration,
) -> anyhow::Result<RunSummary> {
    let (done_tx, done_rx) = oneshot::channel();
    let active = ActiveTurn::new(events, done_tx);
    let activity = Arc::clone(&active.activity);
    *state.active_turn.lock().unwrap() = Some(active);

    let mut params = json!({
        "threadId": thread_id,
        "input": [{ "type": "text", "text": prompt, "text_elements": [] }],
    });
    if let Some(effort) = &task.effort {
        params["effort"] = Value::String(effort.clone());
    }
    if let Some(schema) = &task.output_schema {
        params["outputSchema"] = schema.clone();
    }

    let start_res = state.rpc("turn/start", params).await;
    match start_res {
        Ok(val) => {
            if let Some(tid) = val["turn"]["id"].as_str().filter(|s| !s.is_empty())
                && let Some(turn) = state.active_turn.lock().unwrap().as_mut()
                && turn.turn_id.is_none()
            {
                turn.turn_id = Some(tid.to_string());
            }
        }
        Err(err) => {
            state.active_turn.lock().unwrap().take();
            return Err(err);
        }
    }

    let res = await_turn(state, activity, done_rx, timeout, task.stall).await;
    if res.is_err() {
        // Clear any leftover active_turn on timeout/stall.
        state.active_turn.lock().unwrap().take();
    }
    res
}

async fn open_session(
    codex: &Codex,
    task: WorkerTask,
    gate: Arc<dyn PermissionGate>,
    events: &mpsc::Sender<HarnessEvent>,
    resume_id: Option<&str>,
) -> anyhow::Result<CodexLiveSession> {
    let line = task.live.clone().unwrap_or_default();
    let mut cmd = build_app_server_cmd(codex, &task);
    let (proc, io) = crate::child::start(&mut cmd, true, task.hold.as_ref())
        .await
        .with_context(|| format!("failed to start `{}`", codex.binary))?;

    let (write_tx, write_rx) = mpsc::channel(256);
    let state = Arc::new(LiveState {
        write_tx,
        next_id: AtomicU64::new(1),
        pending_rpc: Mutex::new(HashMap::new()),
        active_turn: Mutex::new(None),
        thread_id: Mutex::new(resume_id.map(str::to_string)),
        cwd: task.cwd.clone(),
        requested_model: task.model.clone(),
        model_used: Mutex::new(None),
        latest_context: Mutex::new(None),
        usage_baseline: Mutex::new(None),
        gate: Mutex::new(gate),
        open_gates: AtomicUsize::new(0),
        gate_notify: Notify::new(),
        closed: AtomicBool::new(false),
        death_reason: Mutex::new(None),
        compact_waiter: Mutex::new(None),
        item_paths: Mutex::new(HashMap::new()),
        subagent_parents: Mutex::new(HashMap::new()),
        line: line.clone(),
    });

    let io_task = tokio::spawn(io_loop(io, write_rx, Arc::clone(&state)));

    let handle: Arc<dyn Live> = Arc::new(CodexLiveHandle {
        state: Arc::clone(&state),
    });

    let mut session = CodexLiveSession {
        state: Arc::clone(&state),
        handle: Arc::clone(&handle),
        proc: Some(proc),
        io_task: Some(io_task),
        task,
        thread_id: resume_id.unwrap_or_default().to_string(),
        model_used: None,
    };

    // Handshake: initialize -> initialized.
    state
        .rpc(
            "initialize",
            json!({
                "clientInfo": { "name": "taskmaster", "title": "Taskmaster", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": true, "requestAttestation": false },
            }),
        )
        .await?;
    state.notify("initialized", None).await?;

    let sandbox = sandbox_mode_for(&session.task);
    let (approval_policy, approvals_reviewer) = approval_policy_for(&session.task);

    let thread_res = match resume_id {
        Some(id) => {
            let mut params = json!({
                "threadId": id,
                "cwd": session.task.cwd.display().to_string(),
                "sandbox": sandbox,
                "approvalPolicy": approval_policy,
                "excludeTurns": true,
            });
            if let Some(rev) = approvals_reviewer {
                params["approvalsReviewer"] = Value::String(rev.into());
            }
            if let Some(model) = &session.task.model {
                params["model"] = Value::String(model.clone());
            }
            state.rpc("thread/resume", params).await?
        }
        None => {
            let mut params = json!({
                "cwd": session.task.cwd.display().to_string(),
                "sandbox": sandbox,
                "approvalPolicy": approval_policy,
                "ephemeral": false,
            });
            if let Some(rev) = approvals_reviewer {
                params["approvalsReviewer"] = Value::String(rev.into());
            }
            if let Some(model) = &session.task.model {
                params["model"] = Value::String(model.clone());
            }
            state.rpc("thread/start", params).await?
        }
    };

    let thread_id = thread_res["thread"]["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| resume_id.map(str::to_string))
        .ok_or_else(|| anyhow::anyhow!("codex: thread response did not include thread.id"))?;

    *state.thread_id.lock().unwrap() = Some(thread_id.clone());
    session.thread_id = thread_id.clone();
    // Before the first event, so that whoever hears it finds the handle.
    line.set(Some(handle));
    let _ = events
        .send(HarnessEvent::SessionStarted {
            session_id: thread_id,
        })
        .await;

    if let Some(used) = thread_res["model"].as_str().filter(|s| !s.is_empty()) {
        *state.model_used.lock().unwrap() = Some(used.to_string());
        session.model_used = Some(used.to_string());
        let _ = events
            .send(HarnessEvent::ModelSelected {
                requested: session.task.model.clone(),
                used: used.to_string(),
            })
            .await;
    }

    Ok(session)
}

pub(super) async fn run_kept(
    codex: &Codex,
    task: WorkerTask,
    gate: Arc<dyn PermissionGate>,
    events: mpsc::Sender<HarnessEvent>,
) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
    let empty_brief = task.brief.trim().is_empty();
    let prompt = if empty_brief {
        String::new()
    } else {
        task.framed_brief()
    };
    let timeout = task.timeout;

    let mut session = match open_session(codex, task, gate, &events, None).await {
        Ok(s) => s,
        Err(err) => return (Err(err), None),
    };

    if empty_brief {
        return (
            Ok(RunSummary {
                ok: true,
                ..Default::default()
            }),
            Some(Box::new(session)),
        );
    }

    match run_turn(&session.state, &session.thread_id, &session.task, &prompt, events, timeout).await {
        Ok(summary) => {
            session.model_used = session.state.model_used.lock().unwrap().clone();
            (Ok(summary), Some(Box::new(session)))
        }
        Err(err) => {
            let _ = Box::new(session).close().await;
            (Err(err), None)
        }
    }
}

pub(super) async fn resume_kept(
    codex: &Codex,
    session_id: &str,
    prompt: String,
    task: WorkerTask,
    gate: Arc<dyn PermissionGate>,
    events: mpsc::Sender<HarnessEvent>,
) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
    let empty_prompt = prompt.trim().is_empty();
    let timeout = task.timeout;

    let mut session = match open_session(codex, task, gate, &events, Some(session_id)).await {
        Ok(s) => s,
        Err(err) => return (Err(err), None),
    };

    if empty_prompt {
        return (
            Ok(RunSummary {
                ok: true,
                ..Default::default()
            }),
            Some(Box::new(session)),
        );
    }

    match run_turn(&session.state, &session.thread_id, &session.task, &prompt, events, timeout).await {
        Ok(summary) => {
            session.model_used = session.state.model_used.lock().unwrap().clone();
            (Ok(summary), Some(Box::new(session)))
        }
        Err(err) => {
            let _ = Box::new(session).close().await;
            (Err(err), None)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::Harness;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicUsize;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tm-codex-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_fake_codex(dir: &std::path::Path, script_body: &str) -> Codex {
        let path = dir.join("fake-codex");
        std::fs::write(&path, script_body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Codex {
            binary: path.display().to_string(),
        }
    }

    /// Reusable fake `codex app-server` in Python 3 covering the full JSON-RPC protocol.
    const FAKE_SERVER: &str = r#"#!/usr/bin/env python3
import json, os, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

thread_id = "thr-live-001"
turn_seq = 0
active_turn = None
req_seq = 100
mode = os.environ.get("FAKE_MODE", "normal")
log_path = os.environ.get("FAKE_LOG", "")

def log(msg):
    if log_path:
        with open(log_path, "a") as f:
            f.write(msg + "\n")

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if method == "initialize":
        send({"id": mid, "result": {"userAgent": "fake/0.179.0", "codexHome": "/tmp", "platformFamily": "unix", "platformOs": "linux"}})
    elif method == "initialized":
        # Non-JSON line and unknown notification must be skipped cleanly.
        sys.stdout.write("not-json-banner-line\n")
        sys.stdout.flush()
        send({"method": "unknown/notification", "params": {"foo": 1}})
    elif method == "thread/start":
        log(f"thread/start:{params.get('sandbox')}:{params.get('approvalPolicy')}")
        send({"id": mid, "result": {"thread": {"id": thread_id}, "model": params.get("model") or "gpt-test", "approvalPolicy": params.get("approvalPolicy", "never"), "sandbox": {"type": "workspaceWrite"}}})
    elif method == "thread/resume":
        thread_id = params.get("threadId", thread_id)
        log(f"thread/resume:{thread_id}")
        send({"id": mid, "result": {"thread": {"id": thread_id}, "model": params.get("model") or "gpt-test", "approvalPolicy": params.get("approvalPolicy", "never"), "sandbox": {"type": "workspaceWrite"}}})
    elif method == "thread/fork":
        last_turn = params.get("lastTurnId")
        log(f"thread/fork:{params.get('threadId')}:{last_turn}")
        send({"id": mid, "result": {"thread": {"id": f"thr-fork-{last_turn or 'all'}"}, "model": "gpt-test"}})
    elif method == "thread/compact/start":
        log(f"compact:{params.get('threadId')}")
        send({"id": mid, "result": {}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": "cmp-1", "item": {"type": "contextCompaction", "id": "cmp-item"}}})
    elif method == "model/list":
        send({"id": mid, "result": {"data": [
            {"id": "gpt-small", "model": "gpt-small", "displayName": "GPT Small", "description": "Fast", "hidden": False, "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": "Low"}], "defaultReasoningEffort": "low", "isDefault": True},
            {"id": "gpt-hidden", "model": "gpt-hidden", "displayName": "Hidden", "description": "No", "hidden": True, "supportedReasoningEfforts": [], "defaultReasoningEffort": "low", "isDefault": False}
        ], "nextCursor": None}})
    elif method == "skills/list":
        send({"id": mid, "result": {"data": [{"cwd": "/tmp", "skills": [
            {"name": "audit", "description": "Check secrets", "shortDescription": "Audit change", "enabled": True},
            {"name": "disabled-skill", "description": "Off", "enabled": False}
        ], "errors": []}]}})
    elif method == "account/rateLimits/read":
        send({"id": mid, "result": {"ordinaryUsageAllowed": True, "rateLimits": {"primary": {"usedPercent": 12, "resetsAt": 1700000000}}}})
    elif method == "turn/start":
        turn_seq += 1
        tid = f"turn-{turn_seq}"
        active_turn = tid
        prompt = params.get("input", [{}])[0].get("text", "")
        log(f"turn/start:{tid}:{prompt}")
        send({"id": mid, "result": {"turn": {"id": tid, "status": "inProgress", "items": []}}})
        send({"method": "turn/started", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "inProgress", "items": []}}})

        if "DIE_MID_TURN" in prompt:
            sys.stderr.write("Authorization: Bearer super-secret-tok-12345\n")
            sys.stderr.write("Fatal: simulated codex crash\n")
            sys.stderr.flush()
            sys.exit(2)

        if "APPROVAL_TWO" in prompt:
            # Fire two approval requests at once, plus an edit item first so paths are known.
            send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {
                "type": "fileChange", "id": "fc-1", "status": "inProgress",
                "changes": [{"path": "src/a.rs", "kind": {"type": "update", "move_path": None}, "diff": "+hi\n"}]
            }}})
            send({"id": 201, "method": "item/commandExecution/requestApproval", "params": {
                "kind": "command", "threadId": thread_id, "turnId": tid, "itemId": "cmd-1", "startedAtMs": 1, "command": "echo ok"
            }})
            send({"id": 202, "method": "item/fileChange/requestApproval", "params": {
                "threadId": thread_id, "turnId": tid, "itemId": "fc-1", "startedAtMs": 2
            }})
            continue

        if "ASK_QUESTION" in prompt:
            send({"id": 203, "method": "item/tool/requestUserInput", "params": {
                "threadId": thread_id, "turnId": tid, "itemId": "q-1", "isBlocking": True, "autoResolutionMs": None,
                "questions": [{
                    "id": "q_color", "header": "Color", "question": "Pick one", "isOther": True, "isSecret": False,
                    "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cool"}]
                }]
            }})
            continue

        if "WAIT_STEER" in prompt or "WAIT_INTERRUPT" in prompt or "STEER_RACE_DROP" in prompt:
            send({"method": "item/agentMessage/delta", "params": {"threadId": thread_id, "turnId": tid, "itemId": f"m-{tid}", "delta": "working..."}})
            continue

        # Rich standard turn: reasoning, plan, tools, subagent, usage, rate limit, text.
        send({"method": "item/reasoning/textDelta", "params": {"threadId": thread_id, "turnId": tid, "itemId": f"r-{tid}", "delta": "thinking", "contentIndex": 0}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "reasoning", "id": f"r-{tid}", "summary": [], "content": ["thinking"]}}})
        send({"method": "turn/plan/updated", "params": {"threadId": thread_id, "turnId": tid, "explanation": None, "plan": [
            {"step": "read code", "status": "completed"},
            {"step": "edit file", "status": "inProgress"},
            {"step": "run tests", "status": "pending"}
        ]}})
        send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "commandExecution", "id": f"c-{tid}", "command": "ls", "status": "inProgress"}}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "commandExecution", "id": f"c-{tid}", "command": "ls", "aggregatedOutput": "a.rs\n", "exitCode": 0, "status": "completed"}}})
        send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "fileChange", "id": f"f-{tid}", "changes": [{"path": "a.rs", "diff": "+x\n"}], "status": "inProgress"}}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "fileChange", "id": f"f-{tid}", "changes": [{"path": "a.rs", "diff": "+x\n"}], "status": "completed"}}})
        send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "mcpToolCall", "id": f"mcp-{tid}", "server": "dict", "tool": "cite", "arguments": {"k": 1}, "status": "inProgress"}}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "mcpToolCall", "id": f"mcp-{tid}", "server": "dict", "tool": "cite", "arguments": {"k": 1}, "result": {"content": [{"type": "text", "text": "ok"}]}, "status": "completed"}}})
        send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "collabAgentToolCall", "id": f"sub-{tid}", "tool": "spawnAgent", "receiverThreadIds": ["thr-child-1"], "status": "inProgress"}}})
        send({"method": "item/agentMessage/delta", "params": {"threadId": "thr-child-1", "turnId": "child-turn-1", "itemId": "cm-1", "delta": "child says hi"}})
        send({"method": "account/rateLimits/updated", "params": {"rateLimits": {"primary": {"usedPercent": 15, "resetsAt": 1700000000}}}})
        send({"method": "thread/tokenUsage/updated", "params": {"threadId": thread_id, "turnId": tid, "tokenUsage": {
            "total": {"totalTokens": 150 * turn_seq, "inputTokens": 100 * turn_seq, "cachedInputTokens": 20 * turn_seq, "cacheWriteInputTokens": 0, "outputTokens": 50 * turn_seq, "reasoningOutputTokens": 10},
            "last": {"totalTokens": 150, "inputTokens": 100, "cachedInputTokens": 20, "cacheWriteInputTokens": 0, "outputTokens": 50, "reasoningOutputTokens": 10},
            "modelContextWindow": 200000
        }}})
        send({"method": "item/agentMessage/delta", "params": {"threadId": thread_id, "turnId": tid, "itemId": f"m-{tid}", "delta": f"reply-{turn_seq}"}})
        send({"method": "item/completed", "params": {"threadId": thread_id, "turnId": tid, "item": {"type": "agentMessage", "id": f"m-{tid}", "text": f"reply-{turn_seq}"}}})
        send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "completed", "items": []}}})
        active_turn = None

        if "DIE_AFTER_TURN" in prompt:
            sys.stderr.write("idle exit\n")
            sys.stderr.flush()
            sys.exit(0)

    elif method == "turn/steer":
        expected = params.get("expectedTurnId")
        client_id = params.get("clientUserMessageId")
        text = params.get("input", [{}])[0].get("text", "")
        if active_turn is None or expected != active_turn:
            send({"id": mid, "error": {"code": -32000, "message": "turn is not active"}})
        elif text.startswith("I said no to"):
            # The reason of a no. The turn goes on.
            send({"id": mid, "result": {"turnId": active_turn}})
        elif "DROP_BEFORE_READ" in text:
            # Acknowledge RPC, then immediately finish the turn WITHOUT emitting userMessage!
            send({"id": mid, "result": {"turnId": active_turn}})
            tid = active_turn
            active_turn = None
            send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "completed", "items": []}}})
        else:
            send({"id": mid, "result": {"turnId": active_turn}})
            tid = active_turn
            send({"method": "item/started", "params": {"threadId": thread_id, "turnId": tid, "item": {
                "type": "userMessage", "id": "um-steer", "clientId": client_id, "content": [{"type": "text", "text": text}]
            }}})
            send({"method": "item/agentMessage/delta", "params": {"threadId": thread_id, "turnId": tid, "itemId": f"m-{tid}-2", "delta": f"steered:{text}"}})
            active_turn = None
            send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "completed", "items": []}}})

    elif method == "turn/interrupt":
        tid = active_turn
        send({"id": mid, "result": {}})
        if tid:
            active_turn = None
            send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "interrupted", "items": []}}})

    elif method is None and mid in (201, 202, 203):
        result = msg.get("result") or {}
        log(f"resp:{mid}:{json.dumps(result, sort_keys=True)}")
        if mid == 203:
            tid = active_turn
            active_turn = None
            send({"method": "item/agentMessage/delta", "params": {"threadId": thread_id, "turnId": tid, "itemId": "mq", "delta": f"answered:{json.dumps(result, sort_keys=True)}"}})
            send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "completed", "items": []}}})
        elif mid in (201, 202):
            # Wait until both 201 and 202 are answered.
            if not hasattr(send, "seen"):
                send.seen = set()
            send.seen.add(mid)
            if send.seen >= {201, 202}:
                tid = active_turn
                active_turn = None
                send({"method": "turn/completed", "params": {"threadId": thread_id, "turn": {"id": tid, "status": "completed", "items": []}}})
"#;

    fn base_task(dir: &std::path::Path, brief: &str, line: Line) -> WorkerTask {
        WorkerTask {
            brief: brief.into(),
            cwd: dir.to_path_buf(),
            timeout: Duration::from_secs(10),
            live: Some(line),
            ..WorkerTask::default()
        }
    }

    #[tokio::test]
    async fn first_turn_followup_queries_compact_fork_and_resume() {
        let dir = temp_dir("full-flow");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness
            .run_kept(base_task(&dir, "hello", line.clone()), gate.clone(), tx)
            .await;
        let summary = res.unwrap();
        assert!(summary.ok);
        assert_eq!((summary.usage.input, summary.usage.cache_read, summary.usage.output), (80, 20, 50));
        let mut session = sess.expect("kept live session");
        assert_eq!(session.session_id(), Some("thr-live-001"));

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.contains(&HarnessEvent::SessionStarted { session_id: "thr-live-001".into() }));
        assert!(events.contains(&HarnessEvent::Thought { text: "thinking".into() }));
        assert!(events.contains(&HarnessEvent::Text { text: "reply-1".into() }));
        // Text must not be duplicated by item/completed after delta.
        assert_eq!(events.iter().filter(|e| matches!(e, HarnessEvent::Text { text } if text == "reply-1")).count(), 1);
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::Steps(s) if s.len() == 3 && s[0].state == StepState::Done && s[1].state == StepState::Doing && s[2].state == StepState::Waiting)));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::ToolCall { name, .. } if name == "shell")));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::ToolResult { text, .. } if text == "a.rs\n")));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::ToolCall { name, .. } if name == "edit")));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::ToolResult { diff: Some(d), .. } if d.contains("+x"))));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::ToolCall { name, .. } if name == "dict__cite")));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::Inside { under, event } if under == "sub-turn-1" && matches!(event.as_ref(), HarnessEvent::Text { text } if text == "child says hi"))));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::Context(ContextUse { used: 150, window: Some(200000) }))));
        assert!(events.iter().any(|e| matches!(e, HarnessEvent::RateLimit(r) if r.window_5h_pct == Some(15.0))));
        assert!(events.contains(&HarnessEvent::Mark("turn-1".into())));

        // Live queries while idle.
        let live = line.get().expect("live handle set");
        assert_eq!(live.offers(), Offers { steer: true, questions: true, approvals: true, compact: true, fork: true });
        assert_eq!(live.context().await.unwrap(), ContextUse { used: 150, window: Some(200000) });

        let models = live.models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-small");
        assert!(models[0].standard);

        let commands = live.commands().await.unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "audit");
        assert!(commands[0].skill);

        let limits = live.limits().await.unwrap();
        assert_eq!(limits["ordinaryUsageAllowed"], json!(true));

        live.compact().await.unwrap();

        // Follow-up in the same process.
        let (tx2, mut rx2) = mpsc::channel(64);
        let sum2 = session.follow_up("second".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(sum2.ok);
        // Delta usage for turn 2 (300 - 150 = 150 total -> 80 input, 20 cached, 50 output).
        assert_eq!((sum2.usage.input, sum2.usage.cache_read, sum2.usage.output), (80, 20, 50));
        let mut ev2 = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            ev2.push(ev);
        }
        assert!(ev2.contains(&HarnessEvent::Text { text: "reply-2".into() }));
        assert!(ev2.contains(&HarnessEvent::Mark("turn-2".into())));

        // Fork at turn-1.
        let forked_id = live.fork("turn-1").await.unwrap();
        assert_eq!(forked_id, "thr-fork-turn-1");

        // Close clears line and makes live calls fail quickly.
        let _ = session.close().await;
        assert!(line.get().is_none());
        assert!(live.models().await.is_err());

        // Resume by id.
        let (tx3, mut rx3) = mpsc::channel(64);
        let (res3, sess3) = harness
            .resume_kept(&forked_id, "continue".into(), base_task(&dir, "", line.clone()), gate, tx3)
            .await;
        assert!(res3.unwrap().ok);
        let sess3 = sess3.unwrap();
        assert_eq!(sess3.session_id(), Some("thr-fork-turn-1"));
        let mut ev3 = Vec::new();
        while let Ok(ev) = rx3.try_recv() {
            ev3.push(ev);
        }
        assert!(ev3.contains(&HarnessEvent::Text { text: "reply-1".into() }));
        let _ = sess3.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_brief_and_empty_prompt_open_without_model_call_then_followup_works() {
        let dir = temp_dir("empty-open");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        let (tx, mut rx) = mpsc::channel(32);
        let (res, sess) = harness
            .run_kept(base_task(&dir, "", line.clone()), gate.clone(), tx)
            .await;
        let sum = res.unwrap();
        assert!(sum.ok);
        assert_eq!(sum.usage.total(), 0);
        let mut session = sess.expect("opened session");
        let live = line.get().expect("handle set on empty open");
        assert_eq!(live.models().await.unwrap().len(), 1);
        let mut evs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            evs.push(ev);
        }
        assert!(!evs.iter().any(|e| matches!(e, HarnessEvent::Text { .. } | HarnessEvent::Mark(_))));

        // A turn after empty open works.
        let (tx2, mut rx2) = mpsc::channel(32);
        let sum2 = session.follow_up("hi".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(sum2.ok);
        let mut evs2 = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            evs2.push(ev);
        }
        assert!(evs2.contains(&HarnessEvent::Text { text: "reply-1".into() }));
        let _ = session.close().await;

        // Empty prompt on resume_kept also opens without sending a turn.
        let (tx3, _rx3) = mpsc::channel(32);
        let (res3, sess3) = harness
            .resume_kept("thr-existing", String::new(), base_task(&dir, "", line.clone()), gate, tx3)
            .await;
        let sum3 = res3.unwrap();
        assert!(sum3.ok && sum3.usage.total() == 0);
        let sess3 = sess3.unwrap();
        assert_eq!(sess3.session_id(), Some("thr-existing"));
        assert!(line.get().is_some());
        let _ = sess3.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn concurrent_approvals_yes_and_no_and_question_with_choices() {
        struct TwoGate {
            in_flight: AtomicUsize,
            max_concurrent: AtomicUsize,
            barrier: tokio::sync::Barrier,
        }
        #[async_trait]
        impl PermissionGate for TwoGate {
            fn decide(&self, _req: &PermissionRequest) -> Decision {
                Decision::Allow
            }
            async fn answer(&self, req: &PermissionRequest) -> (Decision, Option<String>) {
                let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_concurrent.fetch_max(now, Ordering::SeqCst);
                // Both requests must arrive concurrently before either answers.
                self.barrier.wait().await;
                tokio::time::sleep(Duration::from_millis(80)).await;
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                if req.tool == "shell" {
                    (Decision::Allow, None)
                } else {
                    (Decision::Deny, Some("do not edit that file".into()))
                }
            }
            async fn question(&self, qs: &[Question]) -> Option<Vec<Said>> {
                assert_eq!(qs.len(), 1);
                assert_eq!(qs[0].id, "q_color");
                assert_eq!(qs[0].choices.len(), 2);
                assert!(qs[0].free);
                Some(vec![Said {
                    id: qs[0].id.clone(),
                    words: vec!["Blue".into()],
                }])
            }
        }

        let dir = temp_dir("approvals");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate = Arc::new(TwoGate {
            in_flight: AtomicUsize::new(0),
            max_concurrent: AtomicUsize::new(0),
            barrier: tokio::sync::Barrier::new(2),
        });

        // Use a very tight stall timeout (30ms) while gate takes 80ms to prove gate wait never times out!
        let mut task = base_task(&dir, "APPROVAL_TWO", line.clone());
        task.permission_mode = Some(PermissionMode::Supervised);
        task.stall = Some(Duration::from_millis(30));

        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(task, gate.clone(), tx).await;
        let sum = res.unwrap();
        assert!(sum.ok);
        assert_eq!(sum.denied, 1);
        assert_eq!(gate.max_concurrent.load(Ordering::SeqCst), 2, "both approval requests must run concurrently");
        let mut evs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            evs.push(ev);
        }
        assert!(evs.contains(&HarnessEvent::PermissionDecided { tool: "shell".into(), allowed: true }));
        assert!(evs.contains(&HarnessEvent::PermissionDecided { tool: "edit".into(), allowed: false }));

        // Now ask a question with choices on the same session.
        let mut session = sess.unwrap();
        let (tx2, mut rx2) = mpsc::channel(32);
        let sum2 = session.follow_up("ASK_QUESTION".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(sum2.ok);
        let mut evs2 = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            evs2.push(ev);
        }
        assert!(evs2.iter().any(|e| matches!(e, HarnessEvent::Text { text } if text.contains("\"Blue\""))));
        let _ = session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn steer_mid_turn_steer_after_end_and_steer_race_drop() {
        let dir = temp_dir("steer");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        // 1. Steer mid-turn -> Ok(()) and agent reads it.
        let (tx, mut rx) = mpsc::channel(32);
        let line_bg = line.clone();
        let steer_task = tokio::spawn(async move {
            let mut watch = line_bg.watch();
            let live = loop {
                if let Some(l) = watch.borrow().clone() {
                    break l;
                }
                watch.changed().await.unwrap();
            };
            // Wait until the turn starts streaming.
            tokio::time::sleep(Duration::from_millis(60)).await;
            live.steer("use rust".into()).await
        });
        let (res, sess) = harness
            .run_kept(base_task(&dir, "WAIT_STEER", line.clone()), gate.clone(), tx)
            .await;
        assert!(res.unwrap().ok);
        steer_task.await.unwrap().expect("mid-turn steer should succeed");
        let mut evs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            evs.push(ev);
        }
        assert!(evs.contains(&HarnessEvent::Text { text: "steered:use rust".into() }));

        // 2. Steer after turn ended -> Err.
        let live = line.get().unwrap();
        assert!(live.steer("too late".into()).await.is_err());

        // 3. Steer race: server acknowledges RPC, then ends turn WITHOUT reading the steer -> Err!
        let mut session = sess.unwrap();
        let (tx2, _rx2) = mpsc::channel(32);
        let live_race = live.clone();
        let race_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            live_race.steer("DROP_BEFORE_READ".into()).await
        });
        let sum2 = session.follow_up("STEER_RACE_DROP".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(sum2.ok);
        assert!(race_task.await.unwrap().is_err(), "steer dropped by turn/completed must return Err");

        let _ = session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn interrupt_ends_turn_and_session_takes_next_followup() {
        let dir = temp_dir("interrupt");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        let (tx, _rx) = mpsc::channel(32);
        let line_bg = line.clone();
        let intr_task = tokio::spawn(async move {
            let mut watch = line_bg.watch();
            let live = loop {
                if let Some(l) = watch.borrow().clone() {
                    break l;
                }
                watch.changed().await.unwrap();
            };
            tokio::time::sleep(Duration::from_millis(60)).await;
            live.interrupt().await
        });

        let (res, sess) = harness
            .run_kept(base_task(&dir, "WAIT_INTERRUPT", line.clone()), gate, tx)
            .await;
        intr_task.await.unwrap().unwrap();
        let sum = res.unwrap();
        assert!(!sum.ok, "interrupted turn should return ok: false");
        let mut session = sess.expect("session stays usable after interrupt");

        let (tx2, mut rx2) = mpsc::channel(32);
        let sum2 = session.follow_up("after interrupt".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(sum2.ok);
        let mut evs = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            evs.push(ev);
        }
        assert!(evs.contains(&HarnessEvent::Text { text: "reply-2".into() }));
        let _ = session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn death_mid_turn_includes_redacted_stderr_and_death_between_turns_is_warm_session_dead() {
        let dir = temp_dir("death");
        let harness = write_fake_codex(&dir, FAKE_SERVER);
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        // 1. Death mid-turn -> error with redacted stderr tail.
        let (tx, _rx) = mpsc::channel(32);
        let (res, sess) = harness
            .run_kept(base_task(&dir, "DIE_MID_TURN", line.clone()), gate.clone(), tx)
            .await;
        assert!(sess.is_none());
        let msg = format!("{:#}", res.unwrap_err());
        assert!(msg.contains("simulated codex crash"), "missing stderr line: {msg}");
        assert!(!msg.contains("super-secret-tok-12345"), "bearer token leaked: {msg}");

        // 2. Death between turns -> WarmSessionDead before sending anything.
        let (tx2, _rx2) = mpsc::channel(32);
        let (res2, sess2) = harness
            .run_kept(base_task(&dir, "DIE_AFTER_TURN", line.clone()), gate, tx2)
            .await;
        assert!(res2.unwrap().ok);
        let mut session = sess2.unwrap();
        // Give the child a moment to exit after completing the turn.
        tokio::time::sleep(Duration::from_millis(80)).await;
        let (tx3, _rx3) = mpsc::channel(32);
        let err = session
            .follow_up("next".into(), tx3, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.downcast_ref::<crate::WarmSessionDead>().is_some(), "expected WarmSessionDead, got: {err:#}");
        let _ = session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Real Codex app-server tests (run once with `--ignored --nocapture`) ----

    #[tokio::test]
    #[ignore]
    async fn real_codex_live_turn_followup_compact_fork_and_resume() {
        let dir = temp_dir("real-flow");
        let harness = Codex::default();
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));

        let mut task = WorkerTask {
            brief: String::new(),
            cwd: dir.clone(),
            model: Some("gpt-5.6-luna".into()),
            effort: Some("low".into()),
            timeout: Duration::from_secs(90),
            permission_mode: Some(PermissionMode::Auto),
            live: Some(line.clone()),
            ..WorkerTask::default()
        };
        task.read_only = true;

        // Open empty session first.
        let (tx, _rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(task.clone(), gate.clone(), tx).await;
        let open_sum = res.expect("open empty session");
        assert!(open_sum.ok && open_sum.usage.total() == 0);
        let mut session = sess.expect("live session");
        let thread_id = session.session_id().unwrap().to_string();
        let live = line.get().expect("live handle");

        let models = live.models().await.expect("models");
        let commands = live.commands().await.expect("commands");
        let limits = live.limits().await;
        println!("REAL_OPEN thread={thread_id} models={} commands={} limits={limits:?}", models.len(), commands.len());

        // Turn 1.
        let (tx1, mut rx1) = mpsc::channel(128);
        let sum1 = session.follow_up("Reply with only the word: alpha".into(), tx1, Duration::from_secs(90)).await.expect("turn 1");
        let mut ev1 = Vec::new();
        while let Ok(e) = rx1.try_recv() {
            ev1.push(e);
        }
        let mark1 = ev1.iter().find_map(|e| match e { HarnessEvent::Mark(m) => Some(m.clone()), _ => None });
        let ctx1 = live.context().await.expect("context");
        println!("REAL_TURN1 ok={} usage={:?} ctx={:?} mark={:?} events={:?}", sum1.ok, sum1.usage, ctx1, mark1, ev1);
        assert!(sum1.ok);
        let mark1 = mark1.expect("turn 1 mark");

        // Turn 2.
        let (tx2, mut rx2) = mpsc::channel(128);
        let sum2 = session.follow_up("Reply with only the word: beta".into(), tx2, Duration::from_secs(90)).await.expect("turn 2");
        let mut ev2 = Vec::new();
        while let Ok(e) = rx2.try_recv() {
            ev2.push(e);
        }
        println!("REAL_TURN2 ok={} usage={:?} events={:?}", sum2.ok, sum2.usage, ev2);
        assert!(sum2.ok);

        // Fork at mark1.
        let forked = live.fork(&mark1).await.expect("fork");
        println!("REAL_FORK forked_id={forked} from_mark={mark1}");

        // Compact between turns.
        let compact_res = live.compact().await;
        println!("REAL_COMPACT res={compact_res:?}");

        let _ = session.close().await;

        // Resume forked thread by id.
        let (tx3, mut rx3) = mpsc::channel(128);
        let (res3, sess3) = harness
            .resume_kept(&forked, "What was the one word you replied before?".into(), task, gate, tx3)
            .await;
        let sum3 = res3.expect("resume forked");
        let mut ev3 = Vec::new();
        while let Ok(e) = rx3.try_recv() {
            ev3.push(e);
        }
        println!("REAL_RESUME_FORK ok={} events={:?}", sum3.ok, ev3);
        if let Some(s) = sess3 {
            let _ = s.close().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_codex_live_approval_supervised() {
        struct RecordGate {
            seen: Mutex<Vec<(String, Option<String>)>>,
        }
        #[async_trait]
        impl PermissionGate for RecordGate {
            fn decide(&self, _req: &PermissionRequest) -> Decision {
                Decision::Allow
            }
            async fn answer(&self, req: &PermissionRequest) -> (Decision, Option<String>) {
                self.seen.lock().unwrap().push((req.tool.clone(), req.command.clone()));
                (Decision::Allow, None)
            }
        }

        let dir = temp_dir("real-approval");
        let harness = Codex::default();
        let line = Line::default();
        let gate = Arc::new(RecordGate { seen: Mutex::new(Vec::new()) });
        let mut task = WorkerTask {
            brief: "Run the shell command `python3 -c 'print(42)'` and reply with only its output.".into(),
            cwd: dir.clone(),
            model: Some("gpt-5.6-luna".into()),
            effort: Some("low".into()),
            timeout: Duration::from_secs(90),
            shell: Some(crate::ShellScope::default()),
            permission_mode: Some(PermissionMode::Supervised),
            live: Some(line),
            ..WorkerTask::default()
        };
        task.act_as_partner();
        let (tx, mut rx) = mpsc::channel(128);
        let (res, sess) = harness.run_kept(task, gate.clone(), tx).await;
        let mut evs = Vec::new();
        while let Ok(e) = rx.try_recv() {
            evs.push(e);
        }
        println!("REAL_APPROVAL res={res:?} gate_seen={:?} events={:?}", gate.seen.lock().unwrap(), evs);
        if let Some(s) = sess {
            let _ = s.close().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_codex_live_interrupt_and_followup() {
        let dir = temp_dir("real-interrupt");
        let harness = Codex::default();
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));
        let mut task = WorkerTask {
            brief: "Write a 300-word essay about trees.".into(),
            cwd: dir.clone(),
            model: Some("gpt-5.6-luna".into()),
            effort: Some("low".into()),
            timeout: Duration::from_secs(90),
            permission_mode: Some(PermissionMode::Auto),
            live: Some(line.clone()),
            ..WorkerTask::default()
        };
        task.read_only = true;

        let (tx, mut rx) = mpsc::channel(128);
        let line_bg = line.clone();
        let intr = tokio::spawn(async move {
            let mut watch = line_bg.watch();
            let live = loop {
                if let Some(l) = watch.borrow().clone() {
                    break l;
                }
                watch.changed().await.unwrap();
            };
            tokio::time::sleep(Duration::from_millis(1200)).await;
            live.interrupt().await
        });

        let (res, sess) = harness.run_kept(task, gate, tx).await;
        let intr_res = intr.await.unwrap();
        let mut evs = Vec::new();
        while let Ok(e) = rx.try_recv() {
            evs.push(e);
        }
        println!("REAL_INTERRUPT intr_res={intr_res:?} turn_res={res:?} ev_count={}", evs.len());
        if let Some(mut s) = sess {
            let (tx2, mut rx2) = mpsc::channel(64);
            let sum2 = s.follow_up("Reply with only: ok".into(), tx2, Duration::from_secs(90)).await;
            let mut evs2 = Vec::new();
            while let Ok(e) = rx2.try_recv() {
                evs2.push(e);
            }
            println!("REAL_AFTER_INTERRUPT res={sum2:?} events={:?}", evs2);
            let _ = s.close().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
