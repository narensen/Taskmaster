//! Bidirectional Agent Client Protocol (ACP v1) stdio server (`taskmaster acp` / `tm-daemon acp`).
//!
//! Exposes Taskmaster as a native ACP coding agent over newline-delimited JSON-RPC 2.0 on
//! stdin/stdout so Zed, JetBrains, Neovim, VS Code, and Android Studio can run Taskmaster
//! directly inside the editor. All diagnostics stay on stderr; stdout carries pure JSON-RPC.

use tm_harness::paths::RealPath as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_harness::{HarnessEvent, PermissionGate, WorkerTask, WorktreeGate};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, watch};

use crate::secret::random_hex;
use crate::settings::Settings;

/// CLI options for `tm-daemon acp` / `taskmaster acp`.
#[derive(Debug, Clone, Default)]
pub struct AcpServerOptions {
    pub default_cwd: Option<PathBuf>,
    pub default_harness: Option<String>,
    pub default_model: Option<String>,
    pub default_mode: Option<String>,
}

/// Persisted turn entry written to `<cwd>/.taskmaster/acp-sessions/<session_id>.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedTurn {
    role: String,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

#[derive(Debug, Clone)]
struct AcpSessionState {
    id: String,
    cwd: PathBuf,
    mode: String,
    harness: String,
    model: Option<String>,
    history: Vec<PersistedTurn>,
    user_mcp_servers: Vec<tm_harness::UserMcpSpec>,
}

impl AcpSessionState {
    fn session_file(&self) -> PathBuf {
        session_file_path(&self.cwd, &self.id)
    }

    fn config_options(&self) -> Value {
        let mut harness_opts: Vec<Value> = tm_harness::HARNESSES
            .iter()
            .map(|h| json!({ "value": h, "name": crate::reply::provider_label(h) }))
            .collect();
        for custom in tm_harness::acp_registry::load_custom_agents() {
            if custom.enabled {
                harness_opts.push(json!({ "value": custom.id, "name": custom.name }));
            }
        }
        let mut opts = vec![
            json!({
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": self.mode,
                "options": [
                    { "value": "auto", "name": "Auto (Taskmaster orchestrator)" },
                    { "value": "code", "name": "Plan & parallel worktrees" },
                    { "value": "agent", "name": "Direct single agent" }
                ]
            }),
            json!({
                "id": "harness",
                "name": "Provider Harness",
                "category": "provider",
                "type": "select",
                "currentValue": self.harness,
                "options": harness_opts,
            }),
        ];
        if let Some(model) = &self.model {
            opts.push(json!({
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": model,
                "options": [{ "value": model, "name": model }],
            }));
        }
        Value::Array(opts)
    }
}

fn session_file_path(cwd: &Path, session_id: &str) -> PathBuf {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let name = if safe.is_empty() { "session".to_string() } else { safe };
    cwd.join(".taskmaster").join("acp-sessions").join(format!("{name}.jsonl"))
}

fn append_turn_jsonl(path: &Path, turn: &PersistedTurn) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(line) = serde_json::to_string(turn)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        use std::io::Write as _;
        let _ = writeln!(f, "{line}");
    }
}

fn load_turns_jsonl(path: &Path) -> Vec<PersistedTurn> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| serde_json::from_str::<PersistedTurn>(l).ok())
        .collect()
}

/// Request handed to the pluggable prompt execution backend.
#[derive(Debug, Clone)]
pub struct AcpPromptRequest {
    pub session_id: String,
    pub cwd: PathBuf,
    pub mode: String,
    pub harness: String,
    pub model: Option<String>,
    pub prompt: String,
    pub history_context: String,
    pub user_mcp_servers: Vec<tm_harness::UserMcpSpec>,
}

/// Outcome of one ACP `session/prompt` turn.
#[derive(Debug, Clone)]
pub struct AcpPromptOutcome {
    pub stop_reason: String,
    pub final_text: String,
    pub usage: tm_harness::Usage,
    pub cost_usd: Option<f64>,
}

/// Abstraction over running a prompt turn (real Taskmaster harness in production, fake in tests).
#[async_trait]
pub trait AcpPromptRunner: Send + Sync {
    async fn run_prompt(
        &self,
        req: AcpPromptRequest,
        events: mpsc::Sender<HarnessEvent>,
        cancel: watch::Receiver<bool>,
    ) -> Result<AcpPromptOutcome>;
}

/// Production runner backed by Taskmaster's [`tm_harness::harness`] & [`WorktreeGate`].
pub struct TaskmasterPromptRunner;

#[async_trait]
impl AcpPromptRunner for TaskmasterPromptRunner {
    async fn run_prompt(
        &self,
        req: AcpPromptRequest,
        events: mpsc::Sender<HarnessEvent>,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<AcpPromptOutcome> {
        let harness = tm_harness::harness(&req.harness)?;
        let brief = if req.history_context.trim().is_empty() {
            req.prompt.clone()
        } else {
            format!("Previous conversation context:\n{}\n\nCurrent request:\n{}", req.history_context, req.prompt)
        };
        let worker_task = WorkerTask {
            brief,
            cwd: req.cwd.clone(),
            model: req.model.clone(),
            effort: None,
            dictionary: None,
            timeout: Duration::from_secs(600),
            stall: Some(Duration::from_secs(120)),
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: Some(tm_harness::PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: req.user_mcp_servers.clone(),
            live: None,
        };
        let mut wgate = WorktreeGate::new(&req.cwd, Vec::new()).with_shell();
        if harness.has_native_search() {
            wgate = wgate.with_native_search();
        }
        let gate: Arc<dyn PermissionGate> = Arc::new(wgate);

        let (inner_tx, mut inner_rx) = mpsc::channel::<HarnessEvent>(128);
        let forward_tx = events.clone();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = inner_rx.recv().await {
                if let HarnessEvent::Text { text: ref chunk } = ev {
                    text.push_str(chunk);
                }
                let _ = forward_tx.send(ev).await;
            }
            text
        });

        let fut = harness.run(worker_task, gate, inner_tx);
        tokio::pin!(fut);
        let res = tokio::select! {
            r = &mut fut => Some(r),
            _ = async {
                while !*cancel.borrow() {
                    if cancel.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            } => None,
        };
        let final_text = collector.await.unwrap_or_default();
        match res {
            None => Ok(AcpPromptOutcome {
                stop_reason: "cancelled".into(),
                final_text,
                usage: tm_harness::Usage::default(),
                cost_usd: None,
            }),
            Some(Ok(summary)) => Ok(AcpPromptOutcome {
                stop_reason: if summary.ok { "end_turn".into() } else { "error".into() },
                final_text,
                usage: summary.usage,
                cost_usd: summary.cost_usd,
            }),
            Some(Err(err)) => Err(err),
        }
    }
}

/// Serve ACP v1 over standard input/output (the entrypoint for `taskmaster acp` / `tm-daemon acp`).
pub async fn serve_stdio(opts: AcpServerOptions) -> Result<()> {
    let (mut in_w, in_r) = tokio::io::duplex(64 * 1024);
    let (out_w, mut out_r) = tokio::io::duplex(64 * 1024);
    let rt = tokio::runtime::Handle::current();
    // Bridge blocking stdio through async duplex pipes without requiring tokio's `io-std` feature.
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            let bytes = format!("{line}\n").into_bytes();
            if rt.block_on(in_w.write_all(&bytes)).is_err() {
                break;
            }
        }
    });
    let out_task = tokio::spawn(async move {
        use std::io::Write as _;
        use tokio::io::AsyncReadExt as _;
        let mut buf = [0u8; 8192];
        loop {
            match out_r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let chunk = buf[..n].to_vec();
                    let _ = tokio::task::spawn_blocking(move || {
                        let mut stdout = std::io::stdout().lock();
                        let _ = stdout.write_all(&chunk);
                        let _ = stdout.flush();
                    })
                    .await;
                }
            }
        }
    });
    let res = serve_io(BufReader::new(in_r), out_w, opts, Arc::new(TaskmasterPromptRunner)).await;
    let _ = out_task.await;
    res
}

async fn write_json_line<W: AsyncWrite + Unpin>(writer: &Arc<Mutex<W>>, msg: &Value) -> Result<()> {
    let mut line = msg.to_string();
    line.push('\n');
    let mut w = writer.lock().await;
    w.write_all(line.as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

fn extract_prompt_text(params: &Value) -> String {
    if let Some(s) = params["prompt"].as_str() {
        return s.to_string();
    }
    let Some(blocks) = params["prompt"].as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in blocks {
        match block["type"].as_str().unwrap_or("text") {
            "text" => {
                if let Some(t) = block["text"].as_str() {
                    parts.push(t.to_string());
                }
            }
            "resource" => {
                let uri = block["resource"]["uri"].as_str().unwrap_or("");
                if let Some(t) = block["resource"]["text"].as_str() {
                    if uri.is_empty() {
                        parts.push(t.to_string());
                    } else {
                        parts.push(format!("[File: {uri}]\n{t}"));
                    }
                }
            }
            "resource_link" => {
                if let Some(uri) = block["uri"].as_str() {
                    parts.push(format!("[Link: {uri}]"));
                }
            }
            _ => {}
        }
    }
    parts.join("\n\n")
}

fn pick_default_harness(cwd: &Path, opts: &AcpServerOptions) -> (String, Option<String>) {
    if let Some(h) = opts.default_harness.as_deref().filter(|s| !s.trim().is_empty()) {
        return (h.trim().to_string(), opts.default_model.clone());
    }
    if let Ok(settings) = Settings::load(cwd) {
        let pick = if !settings.roles.worker.trim().is_empty() {
            Some(settings.roles.worker.as_str())
        } else if !settings.roles.master.trim().is_empty() {
            Some(settings.roles.master.as_str())
        } else {
            None
        };
        if let Some(h) = pick {
            let model = opts
                .default_model
                .clone()
                .or_else(|| settings.models.worker.clone())
                .or_else(|| settings.models.master.clone());
            return (h.to_string(), model);
        }
    }
    for candidate in tm_harness::HARNESSES {
        if candidate == "openrouter" {
            if tm_harness::openrouter::has_api_key() {
                return (candidate.to_string(), opts.default_model.clone());
            }
        } else if tm_harness::sandbox::resolve_binary(match candidate {
            "agy" => "agy",
            other => other,
        })
        .is_ok()
        {
            return (candidate.to_string(), opts.default_model.clone());
        }
    }
    ("claude".to_string(), opts.default_model.clone())
}

fn parse_mcp_servers(params: &Value) -> Vec<tm_harness::UserMcpSpec> {
    let Some(arr) = params["mcpServers"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(name) = item["name"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(command) = item["command"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let args = item["args"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let env = item["env"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let k = e["name"].as_str()?.to_string();
                        let v = e["value"].as_str()?.to_string();
                        Some((k, v))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(tm_harness::UserMcpSpec {
            name: name.to_string(),
            command: command.to_string(),
            args,
            env,
        });
    }
    out
}

/// Core JSON-RPC 2.0 ACP server loop over arbitrary async streams.
pub async fn serve_io<R, W>(
    mut reader: R,
    writer: W,
    opts: AcpServerOptions,
    runner: Arc<dyn AcpPromptRunner>,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let writer = Arc::new(Mutex::new(writer));
    let sessions: Arc<Mutex<HashMap<String, AcpSessionState>>> = Arc::new(Mutex::new(HashMap::new()));
    let active_cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let _ = write_json_line(
                    &writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {err}") }
                    }),
                )
                .await;
                continue;
            }
        };
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "initialize" => {
                if let Some(req_id) = id {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "protocolVersion": 1,
                            "agentInfo": {
                                "name": "taskmaster",
                                "title": "Taskmaster",
                                "version": env!("CARGO_PKG_VERSION"),
                            },
                            "agentCapabilities": {
                                "loadSession": true,
                                "promptCapabilities": {
                                    "image": false,
                                    "audio": false,
                                    "embeddedContext": true,
                                },
                                "mcpCapabilities": {
                                    "http": true,
                                    "sse": false,
                                }
                            }
                        }
                    });
                    write_json_line(&writer, &reply).await?;
                }
            }
            "authenticate" => {
                if let Some(req_id) = id {
                    write_json_line(&writer, &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })).await?;
                }
            }
            "session/new" => {
                let Some(req_id) = id else { continue };
                let cwd = params["cwd"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .or_else(|| opts.default_cwd.clone())
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
                let cwd = cwd.real_path().unwrap_or(cwd);
                let sid = format!("acp-{}", random_hex(6).unwrap_or_else(|_| "000000".into()));
                let (harness, model) = pick_default_harness(&cwd, &opts);
                let mode = opts
                    .default_mode
                    .clone()
                    .unwrap_or_else(|| "auto".to_string());
                let state = AcpSessionState {
                    id: sid.clone(),
                    cwd,
                    mode,
                    harness,
                    model: model.clone(),
                    history: Vec::new(),
                    user_mcp_servers: parse_mcp_servers(&params),
                };
                let config_options = state.config_options();
                sessions.lock().await.insert(sid.clone(), state);
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "sessionId": sid,
                        "models": {
                            "currentModelId": model.unwrap_or_default(),
                            "availableModels": [],
                        },
                        "configOptions": config_options,
                    }
                });
                write_json_line(&writer, &reply).await?;
            }
            "session/load" => {
                let Some(req_id) = id else { continue };
                let Some(sid) = params["sessionId"].as_str().filter(|s| !s.trim().is_empty()) else {
                    write_json_line(
                        &writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32602, "message": "missing sessionId" } }),
                    )
                    .await?;
                    continue;
                };
                let cwd = params["cwd"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .or_else(|| opts.default_cwd.clone())
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
                let cwd = cwd.real_path().unwrap_or(cwd);

                let (history, config_options, current_model) = {
                    let mut guard = sessions.lock().await;
                    if let Some(existing) = guard.get(sid) {
                        (
                            existing.history.clone(),
                            existing.config_options(),
                            existing.model.clone().unwrap_or_default(),
                        )
                    } else {
                        let loaded_turns = load_turns_jsonl(&session_file_path(&cwd, sid));
                        let (mut harness, mut model) = pick_default_harness(&cwd, &opts);
                        if let Some(last) = loaded_turns.iter().rev().find(|t| t.harness.is_some()) {
                            if let Some(h) = &last.harness {
                                harness = h.clone();
                            }
                            if let Some(m) = &last.model {
                                model = Some(m.clone());
                            }
                        }
                        let st = AcpSessionState {
                            id: sid.to_string(),
                            cwd,
                            mode: opts.default_mode.clone().unwrap_or_else(|| "auto".into()),
                            harness,
                            model: model.clone(),
                            history: loaded_turns.clone(),
                            user_mcp_servers: parse_mcp_servers(&params),
                        };
                        let co = st.config_options();
                        guard.insert(sid.to_string(), st);
                        (loaded_turns, co, model.unwrap_or_default())
                    }
                };
                for turn in &history {
                    let kind = if turn.role == "user" {
                        "user_message_chunk"
                    } else {
                        "agent_message_chunk"
                    };
                    let _ = write_json_line(
                        &writer,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "sessionId": sid,
                                "update": {
                                    "sessionUpdate": kind,
                                    "content": { "type": "text", "text": turn.text }
                                }
                            }
                        }),
                    )
                    .await;
                }
                write_json_line(
                    &writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "sessionId": sid,
                            "models": { "currentModelId": current_model, "availableModels": [] },
                            "configOptions": config_options,
                        }
                    }),
                )
                .await?;
            }
            "session/set_config_option" => {
                let Some(req_id) = id else { continue };
                let sid = params["sessionId"].as_str().unwrap_or("");
                let config_id = params["configId"].as_str().unwrap_or("");
                let value = params["value"].as_str().unwrap_or("").trim().to_string();
                let mut guard = sessions.lock().await;
                let Some(sess) = guard.get_mut(sid) else {
                    write_json_line(
                        &writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32000, "message": "unknown sessionId" } }),
                    )
                    .await?;
                    continue;
                };
                match config_id {
                    "mode" => {
                        if matches!(value.as_str(), "auto" | "code" | "agent") {
                            sess.mode = value;
                        }
                    }
                    "harness" | "provider" => {
                        if !value.is_empty() {
                            sess.harness = value;
                        }
                    }
                    "model" => {
                        sess.model = if value.is_empty() { None } else { Some(value) };
                    }
                    _ => {}
                }
                let co = sess.config_options();
                drop(guard);
                write_json_line(
                    &writer,
                    &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "configOptions": co } }),
                )
                .await?;
            }
            "session/set_model" => {
                let Some(req_id) = id else { continue };
                let sid = params["sessionId"].as_str().unwrap_or("");
                let model = params["modelId"].as_str().unwrap_or("").trim().to_string();
                let mut guard = sessions.lock().await;
                let Some(sess) = guard.get_mut(sid) else {
                    write_json_line(
                        &writer,
                        &json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32000, "message": "unknown sessionId" } }),
                    )
                    .await?;
                    continue;
                };
                sess.model = if model.is_empty() { None } else { Some(model) };
                drop(guard);
                write_json_line(&writer, &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })).await?;
            }
            "session/cancel" => {
                let sid = params["sessionId"].as_str().unwrap_or("");
                if let Some(tx) = active_cancels.lock().await.get(sid) {
                    let _ = tx.send(true);
                }
                if let Some(req_id) = id {
                    write_json_line(&writer, &json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })).await?;
                }
            }
            "session/prompt" => {
                let Some(req_id) = id else { continue };
                let sid = params["sessionId"].as_str().unwrap_or("").to_string();
                let prompt_text = extract_prompt_text(&params);
                let snap = {
                    let mut guard = sessions.lock().await;
                    let Some(sess) = guard.get_mut(&sid) else {
                        drop(guard);
                        write_json_line(
                            &writer,
                            &json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32000, "message": "unknown sessionId" } }),
                        )
                        .await?;
                        continue;
                    };
                    let history_context = sess
                        .history
                        .iter()
                        .rev()
                        .take(8)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|t| format!("{}: {}", t.role, t.text))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let user_turn = PersistedTurn {
                        role: "user".into(),
                        text: prompt_text.clone(),
                        harness: Some(sess.harness.clone()),
                        model: sess.model.clone(),
                    };
                    append_turn_jsonl(&sess.session_file(), &user_turn);
                    sess.history.push(user_turn);
                    (
                        AcpPromptRequest {
                            session_id: sid.clone(),
                            cwd: sess.cwd.clone(),
                            mode: sess.mode.clone(),
                            harness: sess.harness.clone(),
                            model: sess.model.clone(),
                            prompt: prompt_text,
                            history_context,
                            user_mcp_servers: sess.user_mcp_servers.clone(),
                        },
                        sess.session_file(),
                    )
                };

                let (cancel_tx, cancel_rx) = watch::channel(false);
                active_cancels.lock().await.insert(sid.clone(), cancel_tx);

                let writer_c = Arc::clone(&writer);
                let sessions_c = Arc::clone(&sessions);
                let cancels_c = Arc::clone(&active_cancels);
                let runner_c = Arc::clone(&runner);
                let (req, session_file) = snap;

                tokio::spawn(async move {
                    let (ev_tx, mut ev_rx) = mpsc::channel::<HarnessEvent>(128);
                    let w_ev = Arc::clone(&writer_c);
                    let sid_ev = sid.clone();
                    let pump = tokio::spawn(async move {
                        while let Some(ev) = ev_rx.recv().await {
                            let update = match ev {
                                HarnessEvent::Text { text } => Some(json!({
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": { "type": "text", "text": text }
                                })),
                                HarnessEvent::Thought { text } => Some(json!({
                                    "sessionUpdate": "agent_thought_chunk",
                                    "content": { "type": "text", "text": text }
                                })),
                                HarnessEvent::ToolCall { id, name, input } => Some(json!({
                                    "sessionUpdate": "tool_call",
                                    "toolCallId": id,
                                    "title": name,
                                    "rawInput": input,
                                })),
                                HarnessEvent::ToolResult { id, text, .. } => Some(json!({
                                    "sessionUpdate": "tool_call_update",
                                    "toolCallId": id,
                                    "status": "completed",
                                    "content": [{ "type": "content", "content": { "type": "text", "text": text } }]
                                })),
                                _ => None,
                            };
                            if let Some(upd) = update {
                                let _ = write_json_line(
                                    &w_ev,
                                    &json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": { "sessionId": sid_ev, "update": upd }
                                    }),
                                )
                                .await;
                            }
                        }
                    });

                    let outcome = runner_c.run_prompt(req.clone(), ev_tx, cancel_rx).await;
                    let _ = pump.await;
                    cancels_c.lock().await.remove(&sid);

                    match outcome {
                        Ok(out) => {
                            if !out.final_text.trim().is_empty() {
                                let turn = PersistedTurn {
                                    role: "assistant".into(),
                                    text: out.final_text.clone(),
                                    harness: Some(req.harness.clone()),
                                    model: req.model.clone(),
                                };
                                append_turn_jsonl(&session_file, &turn);
                                if let Some(s) = sessions_c.lock().await.get_mut(&sid) {
                                    s.history.push(turn);
                                }
                            }
                            if let Some(cost) = out.cost_usd {
                                let _ = write_json_line(
                                    &writer_c,
                                    &json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": {
                                            "sessionId": sid,
                                            "update": {
                                                "sessionUpdate": "usage_update",
                                                "cost": { "amount": cost, "currency": "USD" }
                                            }
                                        }
                                    }),
                                )
                                .await;
                            }
                            let _ = write_json_line(
                                &writer_c,
                                &json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": {
                                        "stopReason": out.stop_reason,
                                        "usage": {
                                            "inputTokens": out.usage.input,
                                            "outputTokens": out.usage.output,
                                            "cachedReadTokens": out.usage.cache_read,
                                            "cachedWriteTokens": out.usage.cache_write,
                                        }
                                    }
                                }),
                            )
                            .await;
                        }
                        Err(err) => {
                            let _ = write_json_line(
                                &writer_c,
                                &json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "error": { "code": -32000, "message": format!("{err:#}") }
                                }),
                            )
                            .await;
                        }
                    }
                });
            }
            other => {
                if let Some(req_id) = id {
                    write_json_line(
                        &writer,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": { "code": -32601, "message": format!("method `{other}` not supported") }
                        }),
                    )
                    .await?;
                }
            }
        }
    }

    // Cancel any still-running prompts when stdin closes.
    for (_, tx) in active_cancels.lock().await.drain() {
        let _ = tx.send(true);
    }
    Ok(())
}

/// Parse CLI flags for `tm-daemon acp` / `taskmaster acp`.
pub fn parse_acp_args(argv: &[String]) -> Result<AcpServerOptions> {
    let usage = "usage: taskmaster acp [--cwd <dir>] [--harness <name>] [--model <id>] [--mode auto|code|agent]";
    let mut opts = AcpServerOptions::default();
    let mut rest = argv.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--cwd" => {
                let v = rest.next().with_context(|| usage.to_string())?;
                opts.default_cwd = Some(PathBuf::from(v));
            }
            "--harness" => {
                opts.default_harness = Some(rest.next().cloned().with_context(|| usage.to_string())?);
            }
            "--model" => {
                opts.default_model = Some(rest.next().cloned().with_context(|| usage.to_string())?);
            }
            "--mode" => {
                let m = rest.next().with_context(|| usage.to_string())?;
                if !matches!(m.as_str(), "auto" | "code" | "agent") {
                    bail!("--mode must be auto, code, or agent\n{usage}");
                }
                opts.default_mode = Some(m.clone());
            }
            flag if flag.starts_with('-') => bail!("unknown option `{flag}`\n{usage}"),
            path if opts.default_cwd.is_none() => opts.default_cwd = Some(PathBuf::from(path)),
            extra => bail!("unexpected argument `{extra}`\n{usage}"),
        }
    }
    Ok(opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeRunner;

    #[async_trait]
    impl AcpPromptRunner for FakeRunner {
        async fn run_prompt(
            &self,
            req: AcpPromptRequest,
            events: mpsc::Sender<HarnessEvent>,
            mut cancel: watch::Receiver<bool>,
        ) -> Result<AcpPromptOutcome> {
            if req.prompt.contains("WAIT_CANCEL") {
                while !*cancel.borrow() {
                    if cancel.changed().await.is_err() {
                        break;
                    }
                }
                return Ok(AcpPromptOutcome {
                    stop_reason: "cancelled".into(),
                    final_text: String::new(),
                    usage: tm_harness::Usage::default(),
                    cost_usd: None,
                });
            }
            let _ = events
                .send(HarnessEvent::Thought { text: "checking files".into() })
                .await;
            let _ = events
                .send(HarnessEvent::ToolCall {
                    id: "t1".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "README.md" }),
                })
                .await;
            let _ = events
                .send(HarnessEvent::ToolResult {
                    id: "t1".into(),
                    text: "ok".into(),
                    diff: None,
                })
                .await;
            let reply = format!("[{}:{}] echo {}", req.mode, req.harness, req.prompt);
            let _ = events.send(HarnessEvent::Text { text: reply.clone() }).await;
            Ok(AcpPromptOutcome {
                stop_reason: "end_turn".into(),
                final_text: reply,
                usage: tm_harness::Usage { input: 100, output: 25, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
            })
        }
    }

    #[tokio::test]
    async fn acp_server_roundtrips_initialize_prompt_cancel_and_session_load() {
        let dir = std::env::temp_dir().join(format!("tm-acp-srv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (mut client_w, server_r) = tokio::io::duplex(16 * 1024);
        let (server_w, client_r) = tokio::io::duplex(16 * 1024);
        let mut client_lines = BufReader::new(client_r).lines();

        let srv = tokio::spawn(serve_io(
            BufReader::new(server_r),
            server_w,
            AcpServerOptions {
                default_cwd: Some(dir.clone()),
                default_harness: Some("claude".into()),
                default_model: Some("sonnet".into()),
                default_mode: Some("auto".into()),
            },
            Arc::new(FakeRunner),
        ));

        async fn send(w: &mut tokio::io::DuplexStream, v: Value) {
            let mut s = v.to_string();
            s.push('\n');
            w.write_all(s.as_bytes()).await.unwrap();
            w.flush().await.unwrap();
        }

        // 1. initialize
        send(&mut client_w, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": 1 } })).await;
        let r1: Value = serde_json::from_str(&client_lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(r1["result"]["protocolVersion"], 1);
        assert_eq!(r1["result"]["agentInfo"]["name"], "taskmaster");
        assert_eq!(r1["result"]["agentCapabilities"]["loadSession"], true);

        // 2. session/new
        send(&mut client_w, json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": { "cwd": dir } })).await;
        let r2: Value = serde_json::from_str(&client_lines.next_line().await.unwrap().unwrap()).unwrap();
        let sid = r2["result"]["sessionId"].as_str().unwrap().to_string();
        assert!(sid.starts_with("acp-"));
        assert!(r2["result"]["configOptions"].as_array().unwrap().len() >= 2);

        // 3. session/set_config_option (mode -> agent)
        send(&mut client_w, json!({ "jsonrpc": "2.0", "id": 3, "method": "session/set_config_option", "params": { "sessionId": sid, "configId": "mode", "value": "agent" } })).await;
        let r3: Value = serde_json::from_str(&client_lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(r3["result"]["configOptions"][0]["currentValue"], "agent");

        // 4. session/prompt -> streams thought, tool_call, tool_call_update, text, usage_update, then response
        send(&mut client_w, json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "hello IDE" }] }
        })).await;
        let mut saw_text = false;
        let mut saw_tool = false;
        let mut final_r4 = None;
        for _ in 0..12 {
            let msg: Value = serde_json::from_str(&client_lines.next_line().await.unwrap().unwrap()).unwrap();
            if msg["method"] == "session/update" {
                let kind = msg["params"]["update"]["sessionUpdate"].as_str().unwrap_or("");
                if kind == "agent_message_chunk"
                    && msg["params"]["update"]["content"]["text"].as_str() == Some("[agent:claude] echo hello IDE")
                {
                    saw_text = true;
                }
                if kind == "tool_call" {
                    saw_tool = true;
                }
            } else if msg["id"] == 4 {
                final_r4 = Some(msg);
                break;
            }
        }
        assert!(saw_text, "expected streamed agent_message_chunk");
        assert!(saw_tool, "expected streamed tool_call");
        assert_eq!(final_r4.unwrap()["result"]["stopReason"], "end_turn");

        // 5. session/prompt + concurrent session/cancel
        send(&mut client_w, json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "WAIT_CANCEL" }] }
        })).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        send(&mut client_w, json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": sid }
        })).await;
        let r5: Value = serde_json::from_str(&client_lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(r5["id"], 5);
        assert_eq!(r5["result"]["stopReason"], "cancelled");

        // 6. Close client -> server shuts down cleanly, and persisted JSONL loads in a fresh server!
        drop(client_w);
        srv.await.unwrap().unwrap();
        let saved = load_turns_jsonl(&session_file_path(&dir, &sid));
        assert!(saved.iter().any(|t| t.role == "user" && t.text == "hello IDE"));
        assert!(saved.iter().any(|t| t.role == "assistant" && t.text.contains("echo hello IDE")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
