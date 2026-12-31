//! Live handle and protocol helpers for ACP engines (`agy`, `grok`, `opencode`).
//!
//! Used only when [`crate::WorkerTask::live`] is `Some`. The session loop itself stays in `acp.rs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{anyhow, bail};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::gate::{Decision, PermissionRequest, ToolKind};
use crate::live::{Command as LiveCommand, ContextUse, Line, Live, Model, Offers, Step, StepState};

pub(super) enum LiveAction {
    Interrupt(oneshot::Sender<anyhow::Result<()>>),
}

pub(super) struct OpenGate {
    pub(super) req_id: Value,
    pub(super) tool_call_id: Option<String>,
    pub(super) tool: String,
    pub(super) what: String,
    pub(super) options: Value,
    pub(super) abort: tokio::task::AbortHandle,
}

pub(super) struct GateOutcome {
    pub(super) seq: u64,
    pub(super) decision: Decision,
    pub(super) reason: Option<String>,
}

pub(super) struct LiveState {
    closed: AtomicBool,
    in_turn: AtomicBool,
    offers: Offers,
    session_id: StdMutex<Option<String>>,
    models: StdMutex<Vec<Model>>,
    commands: StdMutex<Vec<LiveCommand>>,
    context: StdMutex<Option<ContextUse>>,
    action_tx: mpsc::Sender<LiveAction>,
    line: Line,
    handle: StdMutex<Option<Arc<dyn Live>>>,
}

impl LiveState {
    pub(super) fn new(line: Line, action_tx: mpsc::Sender<LiveAction>) -> Arc<Self> {
        Arc::new(Self {
            closed: AtomicBool::new(false),
            in_turn: AtomicBool::new(false),
            offers: Offers {
                steer: false,
                questions: false,
                approvals: true,
                compact: false,
                fork: false,
            },
            session_id: StdMutex::new(None),
            models: StdMutex::new(Vec::new()),
            commands: StdMutex::new(Vec::new()),
            context: StdMutex::new(None),
            action_tx,
            line,
            handle: StdMutex::new(None),
        })
    }

    pub(super) fn publish(self: &Arc<Self>, session_id: String) {
        *self.session_id.lock().unwrap() = Some(session_id);
        let handle: Arc<dyn Live> = Arc::new(AcpLiveHandle { state: Arc::clone(self) });
        *self.handle.lock().unwrap() = Some(Arc::clone(&handle));
        self.line.set(Some(handle));
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.in_turn.store(false, Ordering::Release);
        if let Some(ours) = self.handle.lock().unwrap().as_ref()
            && let Some(current) = self.line.get()
            && Arc::ptr_eq(&current, ours)
        {
            self.line.set(None);
        }
    }

    pub(super) fn set_in_turn(&self, active: bool) {
        self.in_turn.store(active, Ordering::Release);
    }

    pub(super) fn set_models(&self, models: Vec<Model>) {
        if !models.is_empty() {
            *self.models.lock().unwrap() = models;
        }
    }

    pub(super) fn set_commands(&self, commands: Vec<LiveCommand>) {
        *self.commands.lock().unwrap() = commands;
    }

    pub(super) fn set_context(&self, ctx: ContextUse) {
        *self.context.lock().unwrap() = Some(ctx);
    }
}

pub(super) struct LiveSession {
    pub(super) state: Arc<LiveState>,
    pub(super) action_rx: mpsc::Receiver<LiveAction>,
    pub(super) gate_tx: mpsc::Sender<GateOutcome>,
    pub(super) gate_rx: mpsc::Receiver<GateOutcome>,
    pub(super) open_gates: HashMap<u64, OpenGate>,
    pub(super) next_gate_seq: u64,
    pub(super) pending_reasons: Vec<String>,
    /// Servers of the person's own or the project's that this session was given.
    pub(super) servers: Vec<String>,
}

impl LiveSession {
    pub(super) fn new(line: Line, servers: Vec<String>) -> Self {
        let (action_tx, action_rx) = mpsc::channel(16);
        let (gate_tx, gate_rx) = mpsc::channel(64);
        Self {
            state: LiveState::new(line, action_tx),
            action_rx,
            gate_tx,
            gate_rx,
            open_gates: HashMap::new(),
            next_gate_seq: 0,
            pending_reasons: Vec::new(),
            servers,
        }
    }

    pub(super) fn abort_open_gates(&mut self) {
        for (_, open) in self.open_gates.drain() {
            open.abort.abort();
        }
    }

    pub(super) fn drain_actions_as_idle(&mut self) {
        while let Ok(action) = self.action_rx.try_recv() {
            match action {
                LiveAction::Interrupt(reply) => {
                    let _ = reply.send(Err(anyhow!("no turn is currently running")));
                }
            }
        }
    }
}

struct AcpLiveHandle {
    state: Arc<LiveState>,
}

impl AcpLiveHandle {
    fn ensure_open(&self) -> anyhow::Result<()> {
        if self.state.closed.load(Ordering::Acquire) {
            bail!("the live ACP session is closed");
        }
        Ok(())
    }
}

#[async_trait]
impl Live for AcpLiveHandle {
    fn offers(&self) -> Offers {
        self.state.offers
    }

    async fn steer(&self, _text: String) -> anyhow::Result<()> {
        bail!("this ACP engine does not support steering a running turn")
    }

    async fn interrupt(&self) -> anyhow::Result<()> {
        self.ensure_open()?;
        if !self.state.in_turn.load(Ordering::Acquire) {
            bail!("no turn is currently running");
        }
        let (tx, rx) = oneshot::channel();
        self.state
            .action_tx
            .send(LiveAction::Interrupt(tx))
            .await
            .map_err(|_| anyhow!("the live ACP session is closed"))?;
        rx.await.map_err(|_| anyhow!("the live ACP session is closed"))?
    }

    async fn compact(&self) -> anyhow::Result<()> {
        bail!("this ACP engine does not support compacting the session")
    }

    async fn context(&self) -> anyhow::Result<ContextUse> {
        self.ensure_open()?;
        self.state
            .context
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("the engine has not reported context usage yet"))
    }

    async fn commands(&self) -> anyhow::Result<Vec<LiveCommand>> {
        self.ensure_open()?;
        Ok(self.state.commands.lock().unwrap().clone())
    }

    async fn models(&self) -> anyhow::Result<Vec<Model>> {
        self.ensure_open()?;
        Ok(self.state.models.lock().unwrap().clone())
    }

    async fn fork(&self, _mark: &str) -> anyhow::Result<String> {
        bail!("this ACP engine does not support forking a session")
    }

    async fn limits(&self) -> anyhow::Result<Value> {
        self.ensure_open()?;
        Ok(Value::Null)
    }
}

/// The name `mcp__server__tool` for a call to a server that is not Taskmaster's. Every engine writes it its own way.
pub(super) fn their_tool(request: &PermissionRequest, servers: &[String]) -> Option<String> {
    if request.kind == ToolKind::Dictionary || request.kind == ToolKind::Browser {
        return None;
    }
    let name = request.tool.as_str();
    let bare = name.strip_prefix("mcp__").or_else(|| name.strip_prefix("mcp_")).unwrap_or(name);
    for server in servers {
        if let Some(tool) = bare.strip_prefix(server.as_str()).and_then(|rest| rest.strip_prefix("__").or_else(|| rest.strip_prefix('_'))).filter(|t| !t.is_empty()) {
            return Some(format!("mcp__{server}__{tool}"));
        }
    }
    // One from the engine's own settings, which nobody told us of.
    let (server, tool) = bare.split_once("__").filter(|(s, t)| !s.is_empty() && !t.is_empty() && !s.contains(char::is_whitespace))?;
    (request.kind == ToolKind::Other).then(|| format!("mcp__{server}__{tool}"))
}

/// Format a refusal reason as one plain sentence to prepend before the next prompt.
pub(super) fn format_refusal_sentence(what: &str, reason: &str) -> String {
    let trimmed = reason.trim().trim_end_matches('.');
    format!("I said no to {what}: {trimmed}.")
}

/// Parse ACP `sessionUpdate: "plan"` into [`Step`]s.
pub(super) fn parse_plan(update: &Value) -> Option<Vec<Step>> {
    if update["sessionUpdate"].as_str() != Some("plan") {
        return None;
    }
    let entries = update["entries"].as_array()?;
    let steps = entries
        .iter()
        .filter_map(|entry| {
            let text = entry["content"].as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            let state = match entry["status"].as_str().unwrap_or("pending") {
                "in_progress" => StepState::Doing,
                "completed" => StepState::Done,
                _ => StepState::Waiting,
            };
            Some(Step { text: text.to_string(), state })
        })
        .collect();
    Some(steps)
}

/// Parse ACP `sessionUpdate: "available_commands_update"` into [`LiveCommand`]s.
pub(super) fn parse_commands(update: &Value) -> Option<Vec<LiveCommand>> {
    if update["sessionUpdate"].as_str() != Some("available_commands_update") {
        return None;
    }
    let list = update["availableCommands"].as_array()?;
    let out = list
        .iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let about = item["description"].as_str().unwrap_or_default().trim().to_string();
            let hint = item["input"]["hint"]
                .as_str()
                .or_else(|| item["input"].as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            Some(LiveCommand { name: name.to_string(), about, hint, skill: false })
        })
        .collect();
    Some(out)
}

/// Parse ACP `sessionUpdate: "usage_update"` into [`ContextUse`]. Never guesses a window.
pub(super) fn parse_context(update: &Value) -> Option<ContextUse> {
    if update["sessionUpdate"].as_str() != Some("usage_update") {
        return None;
    }
    let used = update["used"].as_u64()?;
    let window = update["size"].as_u64().filter(|&n| n > 0);
    Some(ContextUse { used, window })
}

fn effort_values_from_config(opts: &[Value]) -> (Vec<String>, Option<String>) {
    let Some(opt) = opts.iter().find(|o| {
        matches!(
            o["category"].as_str().unwrap_or(""),
            "thought_level" | "reasoning_effort" | "effort" | "thinking"
        ) || matches!(
            o["id"].as_str().unwrap_or(""),
            "effort" | "reasoning_effort" | "thought_level" | "thinking_level"
        )
    }) else {
        return (Vec::new(), None);
    };
    let mut vals = Vec::new();
    if let Some(arr) = opt["options"].as_array() {
        for item in arr {
            if let Some(v) = item
                .as_str()
                .or_else(|| item["value"].as_str())
                .or_else(|| item["id"].as_str())
                .filter(|s| !s.is_empty())
            {
                vals.push(v.to_string());
            }
        }
    }
    let default_effort = opt["currentValue"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (vals, default_effort)
}

fn item_efforts(item: &Value) -> (Vec<String>, Option<String>) {
    let meta = &item["_meta"];
    let efforts = item["supportedEffortLevels"]
        .as_array()
        .or_else(|| item["efforts"].as_array())
        .or_else(|| item["reasoningEfforts"].as_array())
        .or_else(|| meta["supportedEffortLevels"].as_array())
        .or_else(|| meta["reasoningEfforts"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v["value"].as_str())
                        .or_else(|| v["id"].as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let default_effort = item["defaultEffortLevel"]
        .as_str()
        .or_else(|| item["defaultEffort"].as_str())
        .or_else(|| meta["defaultEffortLevel"].as_str())
        .or_else(|| meta["reasoningEffort"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (efforts, default_effort)
}

fn push_config_model_items(
    items: &[Value],
    current: Option<&str>,
    session_efforts: &[String],
    session_default_effort: Option<&str>,
    out: &mut Vec<Model>,
) {
    for item in items {
        if let Some(grouped) = item["options"].as_array() {
            push_config_model_items(grouped, current, session_efforts, session_default_effort, out);
            continue;
        }
        let id = item
            .as_str()
            .or_else(|| item["value"].as_str())
            .or_else(|| item["id"].as_str());
        let Some(id) = id.filter(|s| !s.is_empty()) else { continue };
        if out.iter().any(|m| m.id == id) {
            continue;
        }
        let name = item["name"]
            .as_str()
            .or_else(|| item["displayName"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        let about = item["description"].as_str().unwrap_or_default().to_string();
        let (own_efforts, own_default) = item_efforts(item);
        let efforts = if !own_efforts.is_empty() { own_efforts } else { session_efforts.to_vec() };
        let default_effort = own_default.or_else(|| session_default_effort.map(str::to_string));
        let standard = current == Some(id) || item["isDefault"].as_bool().unwrap_or(false);
        out.push(Model { id: id.to_string(), name, about, efforts, default_effort, standard });
    }
}

/// Extract advertised models from ACP `session/new` or `session/load`, with efforts where named.
pub(super) fn parse_models(session: &Value) -> Vec<Model> {
    let config_opts = session["configOptions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let (session_efforts, session_default_effort) = effort_values_from_config(config_opts);
    let current_model = session["models"]["currentModelId"]
        .as_str()
        .filter(|s| !s.is_empty());

    let mut out: Vec<Model> = Vec::new();
    if let Some(arr) = session["models"]["availableModels"].as_array() {
        for item in arr {
            let id = item
                .as_str()
                .or_else(|| item["modelId"].as_str())
                .or_else(|| item["id"].as_str());
            let Some(id) = id.filter(|s| !s.is_empty()) else { continue };
            if out.iter().any(|m| m.id == id) {
                continue;
            }
            let name = item["name"]
                .as_str()
                .or_else(|| item["displayName"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let about = item["description"].as_str().unwrap_or_default().to_string();
            let (own_efforts, own_default) = item_efforts(item);
            let efforts = if !own_efforts.is_empty() { own_efforts } else { session_efforts.clone() };
            let default_effort = own_default.or_else(|| session_default_effort.clone());
            let standard = current_model == Some(id) || item["isDefault"].as_bool().unwrap_or(false);
            out.push(Model { id: id.to_string(), name, about, efforts, default_effort, standard });
        }
    }

    for opt in config_opts {
        if (opt["category"] == "model" || opt["id"] == "model")
            && let Some(values) = opt["options"].as_array()
        {
            let opt_current = opt["currentValue"].as_str().filter(|s| !s.is_empty()).or(current_model);
            push_config_model_items(values, opt_current, &session_efforts, session_default_effort.as_deref(), &mut out);
        }
    }

    out
}

/// Extract advertised models from a `config_option_update` `configOptions` array, if it lists them.
pub(super) fn parse_models_from_config_options(opts: &[Value]) -> Vec<Model> {
    let (session_efforts, session_default_effort) = effort_values_from_config(opts);
    let mut out = Vec::new();
    for opt in opts {
        if (opt["category"] == "model" || opt["id"] == "model")
            && let Some(values) = opt["options"].as_array()
        {
            let current = opt["currentValue"].as_str().filter(|s| !s.is_empty());
            push_config_model_items(values, current, &session_efforts, session_default_effort.as_deref(), &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::*;
    use crate::acp::{AcpClientCaps, AcpHarness};
    use crate::gate::{PermissionGate, PermissionRequest};
    use crate::{Harness, HarnessEvent, WorkerTask};

    fn fake_python_harness(script: &str) -> AcpHarness {
        AcpHarness {
            id: "fake-acp",
            binary: "python3".into(),
            args: vec!["-u".into(), "-c".into(), script.into()],
            sandbox: None,
            mcp_tool_prefix: "{server}__",
            effort_flag: None,
            client_caps: AcpClientCaps::default(),
            env: Vec::new(),
        }
    }

    fn base_task(brief: &str, line: Option<Line>) -> WorkerTask {
        WorkerTask {
            brief: brief.into(),
            cwd: std::env::temp_dir(),
            model: None,
            effort: None,
            dictionary: None,
            timeout: Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: line,
        }
    }

    struct AllowGate;

    #[test]
    fn a_tool_of_another_server_has_one_name() {
        let ask = |tool: &str, kind| PermissionRequest { tool: tool.into(), kind, paths: vec![], command: None, url: None };
        let servers = ["my_db".to_string()];
        for name in ["mcp_my_db_query", "my_db__query", "my_db_query", "mcp__my_db__query"] {
            assert_eq!(their_tool(&ask(name, ToolKind::Execute), &servers).as_deref(), Some("mcp__my_db__query"), "{name}");
        }
        assert_eq!(their_tool(&ask("linear__create", ToolKind::Other), &servers).as_deref(), Some("mcp__linear__create"));
        for (name, kind) in [("run_command", ToolKind::Execute), ("strange", ToolKind::Other), ("taskmaster__delegate", ToolKind::Dictionary)] {
            assert_eq!(their_tool(&ask(name, kind), &servers), None, "{name}");
        }
    }

    #[async_trait]
    impl PermissionGate for AllowGate {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Allow
        }
    }

    #[tokio::test]
    async fn live_offers_order_models_commands_plan_context_and_unsupported_calls() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{
            "sessionId":"s-live-1",
            "models":{
                "currentModelId":"m-fast",
                "availableModels":[
                    {"modelId":"m-fast","name":"Fast Model","description":"Quick"},
                    {"modelId":"m-smart","name":"Smart Model","description":"Deep"}
                ]
            },
            "configOptions":[
                {"id":"effort","category":"thought_level","currentValue":"medium","options":[
                    {"value":"low"},{"value":"medium"},{"value":"high"}
                ]}
            ]
        }}), flush=True)
    elif m == "session/prompt":
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"available_commands_update",
            "availableCommands":[
                {"name":"web","description":"Search the web","input":{"hint":"query"}}
            ]
        }}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"plan",
            "entries":[
                {"content":"Read code","status":"completed"},
                {"content":"Edit file","status":"in_progress"},
                {"content":"Run tests","status":"pending"}
            ]
        }}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"usage_update","used":1234,"size":200000
        }}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello live"}
        }}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;
        let harness = fake_python_harness(script);
        assert!(harness.has_live());

        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(32);
        let task = base_task("say hi", Some(line.clone()));

        let line_reader = line.clone();
        let reader = tokio::spawn(async move {
            let mut events = Vec::new();
            let mut handle_seen_before_session_started = false;
            while let Some(ev) = rx.recv().await {
                if matches!(ev, HarnessEvent::SessionStarted { .. }) {
                    handle_seen_before_session_started = line_reader.get().is_some();
                }
                events.push(ev);
            }
            (events, handle_seen_before_session_started)
        });

        let (res, kept) = harness.run_kept(task, Arc::new(AllowGate), tx).await;
        assert!(res.unwrap().ok);
        let (events, handle_before) = reader.await.unwrap();
        assert!(handle_before, "handle must be in Line BEFORE SessionStarted");

        let handle = line.get().expect("handle stays open while session is kept");
        assert_eq!(
            handle.offers(),
            Offers {
                steer: false,
                questions: false,
                approvals: true,
                compact: false,
                fork: false,
            }
        );
        assert!(handle.steer("x".into()).await.is_err());
        assert!(handle.compact().await.is_err());
        assert!(handle.fork("m1").await.is_err());
        assert_eq!(handle.limits().await.unwrap(), Value::Null);

        let models = handle.models().await.unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "m-fast");
        assert!(models[0].standard);
        assert_eq!(models[0].efforts, vec!["low", "medium", "high"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("medium"));
        assert_eq!(models[1].id, "m-smart");
        assert!(!models[1].standard);

        let cmds = handle.commands().await.unwrap();
        assert_eq!(
            cmds,
            vec![LiveCommand {
                name: "web".into(),
                about: "Search the web".into(),
                hint: "query".into(),
                skill: false,
            }]
        );

        let ctx = handle.context().await.unwrap();
        assert_eq!(ctx, ContextUse { used: 1234, window: Some(200_000) });

        assert!(events.contains(&HarnessEvent::Steps(vec![
            Step { text: "Read code".into(), state: StepState::Done },
            Step { text: "Edit file".into(), state: StepState::Doing },
            Step { text: "Run tests".into(), state: StepState::Waiting },
        ])));
        assert!(events.contains(&HarnessEvent::Context(ContextUse { used: 1234, window: Some(200_000) })));

        kept.unwrap().close().await;
        assert!(line.get().is_none());

        // Without `live`, `plan` and `usage_update` do not emit `Steps` or `Context`.
        let (tx2, mut rx2) = mpsc::channel(32);
        let res2 = harness.run(base_task("say hi", None), Arc::new(AllowGate), tx2).await.unwrap();
        assert!(res2.ok);
        let mut plain_events = Vec::new();
        while let Some(ev) = rx2.recv().await {
            plain_events.push(ev);
        }
        assert!(!plain_events.iter().any(|e| matches!(e, HarnessEvent::Steps(_) | HarnessEvent::Context(_))));
    }

    #[tokio::test]
    async fn live_empty_open_and_empty_resume() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-empty"}}), flush=True)
    elif m == "session/load":
        sid = msg["params"]["sessionId"]
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":sid}}), flush=True)
    elif m == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"echo:"+txt}
        }}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;
        let harness = fake_python_harness(script);

        // Empty brief opens only.
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(16);
        let (res, kept) = harness.run_kept(base_task("", Some(line.clone())), Arc::new(AllowGate), tx).await;
        assert!(res.unwrap().ok);
        let mut kept = kept.expect("kept session");
        assert_eq!(kept.session_id(), Some("s-empty"));
        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert_eq!(events, vec![HarnessEvent::SessionStarted { session_id: "s-empty".into() }]);

        // Context before any usage_update is an error.
        let handle = line.get().expect("handle open");
        assert!(handle.context().await.is_err());

        // Follow-up works on the opened session.
        let (tx2, mut rx2) = mpsc::channel(16);
        let r2 = kept.follow_up("hello".into(), tx2, Duration::from_secs(5)).await.unwrap();
        assert!(r2.ok);
        assert_eq!(rx2.recv().await, Some(HarnessEvent::Text { text: "echo:hello".into() }));
        let detached_id = kept.detach();
        assert_eq!(detached_id.as_deref(), Some("s-empty"));
        assert!(line.get().is_none());

        // Empty prompt on resume_kept loads only.
        let line2 = Line::default();
        let (tx3, mut rx3) = mpsc::channel(16);
        let (res3, kept3) = harness
            .resume_kept("s-empty", String::new(), base_task("", Some(line2.clone())), Arc::new(AllowGate), tx3)
            .await;
        assert!(res3.unwrap().ok);
        let mut ev3 = Vec::new();
        while let Some(ev) = rx3.recv().await {
            ev3.push(ev);
        }
        assert_eq!(ev3, vec![HarnessEvent::SessionStarted { session_id: "s-empty".into() }]);
        assert!(line2.get().is_some());
        kept3.unwrap().close().await;
    }

    struct TwoGate {
        seen: AtomicUsize,
        both_arrived: Notify,
        release: Notify,
    }

    #[async_trait]
    impl PermissionGate for TwoGate {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Deny
        }
        async fn answer(&self, _request: &PermissionRequest) -> (Decision, Option<String>) {
            if self.seen.fetch_add(1, Ordering::AcqRel) + 1 >= 2 {
                self.both_arrived.notify_waiters();
            }
            self.release.notified().await;
            (Decision::Allow, None)
        }
    }

    #[tokio::test]
    async fn live_two_approvals_at_once_while_text_streams_without_timeout() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-two"}}), flush=True)
    elif m == "session/prompt":
        opts = [{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]
        print(json.dumps({"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"t1","name":"run_command","kind":"execute","rawInput":{"command":"echo 1"}},"options":opts}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":11,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"t2","name":"run_command","kind":"execute","rawInput":{"command":"echo 2"}},"options":opts}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"still-streaming"}}}}), flush=True)
        got = set()
        for r in sys.stdin:
            ans = json.loads(r)
            if ans.get("id") in (10, 11):
                got.add(ans["id"])
                if len(got) == 2:
                    break
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;
        let harness = fake_python_harness(script);
        let gate = Arc::new(TwoGate {
            seen: AtomicUsize::new(0),
            both_arrived: Notify::new(),
            release: Notify::new(),
        });
        let line = Line::default();
        let mut task = base_task("go", Some(line));
        // Short timeout and stall: must pause while gates are open.
        task.timeout = Duration::from_millis(200);
        task.stall = Some(Duration::from_millis(80));

        let (tx, mut rx) = mpsc::channel(32);
        let gate_for_test = Arc::clone(&gate);
        let driver = tokio::spawn(async move {
            // Wait until BOTH permission requests are open simultaneously.
            tokio::time::timeout(Duration::from_secs(5), gate_for_test.both_arrived.notified())
                .await
                .expect("both permission requests should be open at once");
            // Text must arrive while both gates are still blocked!
            let mut saw_text = false;
            while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
                if ev == (HarnessEvent::Text { text: "still-streaming".into() }) {
                    saw_text = true;
                    break;
                }
            }
            assert!(saw_text, "text must keep arriving while permissions are open");
            // Sleep longer than timeout + stall to prove timers are paused.
            tokio::time::sleep(Duration::from_millis(300)).await;
            gate_for_test.release.notify_waiters();
            while rx.recv().await.is_some() {}
        });

        let (res, kept) = harness.run_kept(task, gate, tx).await;
        driver.await.unwrap();
        assert!(res.unwrap().ok);
        kept.unwrap().close().await;
    }

    struct BlockOnceGate {
        entered: Notify,
    }

    #[async_trait]
    impl PermissionGate for BlockOnceGate {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Deny
        }
        async fn answer(&self, _request: &PermissionRequest) -> (Decision, Option<String>) {
            self.entered.notify_waiters();
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn live_cancel_with_open_permission_then_another_turn() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-cancel"}}), flush=True)
    elif m == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "first" in txt:
            opts = [{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]
            print(json.dumps({"jsonrpc":"2.0","id":20,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"t1","name":"run_command","kind":"execute","rawInput":{"command":"sleep 9"}},"options":opts}}), flush=True)
            saw_perm_cancel = False
            saw_session_cancel = False
            for r in sys.stdin:
                m2 = json.loads(r)
                if m2.get("id") == 20 and m2.get("result", {}).get("outcome", {}).get("outcome") == "cancelled":
                    saw_perm_cancel = True
                elif m2.get("method") == "session/cancel":
                    saw_session_cancel = True
                if saw_perm_cancel and saw_session_cancel:
                    break
            print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"cancelled"}}), flush=True)
        else:
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"after-cancel"}}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;
        let harness = fake_python_harness(script);
        let gate = Arc::new(BlockOnceGate { entered: Notify::new() });
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(32);

        let gate_wait = Arc::clone(&gate);
        let line_int = line.clone();
        let interrupter = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(5), gate_wait.entered.notified())
                .await
                .expect("gate should be entered");
            let handle = line_int.get().expect("handle must be open");
            handle.interrupt().await.expect("interrupt should succeed");
        });

        let (res, kept) = harness
            .run_kept(base_task("first turn", Some(line.clone())), gate, tx)
            .await;
        interrupter.await.unwrap();
        let summary = res.expect("cancelled turn returns Ok with ok=false");
        assert!(!summary.ok);

        // Session stays open and takes the next message.
        let mut kept = kept.expect("session must stay kept after cancel");
        assert!(line.get().is_some());
        let (tx2, mut rx2) = mpsc::channel(16);
        let r2 = kept.follow_up("second turn".into(), tx2, Duration::from_secs(5)).await.unwrap();
        assert!(r2.ok);
        assert_eq!(rx2.recv().await, Some(HarnessEvent::Text { text: "after-cancel".into() }));
        kept.close().await;
    }

    struct DenyWithReason(&'static str);

    #[async_trait]
    impl PermissionGate for DenyWithReason {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Deny
        }
        async fn answer(&self, _request: &PermissionRequest) -> (Decision, Option<String>) {
            (Decision::Deny, Some(self.0.to_string()))
        }
    }

    #[tokio::test]
    async fn live_refusal_reason_reaches_next_prompt() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-reason"}}), flush=True)
    elif m == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "turn1" in txt:
            opts = [{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]
            print(json.dumps({"jsonrpc":"2.0","id":30,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"t1","name":"run_command","kind":"execute","rawInput":{"command":"rm -rf /tmp/x"}},"options":opts}}), flush=True)
            sys.stdin.readline()
            print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
        else:
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":txt}}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
"#;
        let harness = fake_python_harness(script);
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(16);
        let (res, kept) = harness
            .run_kept(base_task("turn1", Some(line)), Arc::new(DenyWithReason("keep that folder")), tx)
            .await;
        let summary = res.unwrap();
        assert!(summary.ok);
        assert_eq!(summary.denied, 1);

        let mut kept = kept.unwrap();
        let (tx2, mut rx2) = mpsc::channel(16);
        let r2 = kept.follow_up("try safely".into(), tx2, Duration::from_secs(5)).await.unwrap();
        assert!(r2.ok);
        let echoed = match rx2.recv().await {
            Some(HarnessEvent::Text { text }) => text,
            other => panic!("unexpected event: {other:?}"),
        };
        assert!(echoed.contains("I said no to rm -rf /tmp/x: keep that folder."), "{echoed}");
        assert!(echoed.ends_with("try safely"), "{echoed}");
        kept.close().await;
    }

    #[tokio::test]
    async fn live_death_mid_turn_and_between_turns() {
        // 1. Death mid-turn with stderr.
        let die_mid = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-die"}}), flush=True)
    elif m == "session/prompt":
        print("fatal boom in engine", file=sys.stderr, flush=True)
        sys.exit(1)
"#;
        let harness = fake_python_harness(die_mid);
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(16);
        let (res, kept) = harness.run_kept(base_task("go", Some(line.clone())), Arc::new(AllowGate), tx).await;
        let err = format!("{:#}", res.unwrap_err());
        assert!(err.contains("fatal boom in engine"), "{err}");
        assert!(kept.is_none());
        assert!(line.get().is_none());

        // 2. Death between turns gives WarmSessionDead.
        let die_idle = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-idle"}}), flush=True)
    elif m == "session/prompt":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"stopReason":"end_turn"}}), flush=True)
        sys.exit(0)
"#;
        let harness2 = fake_python_harness(die_idle);
        let line2 = Line::default();
        let (tx2, _rx2) = mpsc::channel(16);
        let (res2, kept2) = harness2.run_kept(base_task("go", Some(line2.clone())), Arc::new(AllowGate), tx2).await;
        assert!(res2.unwrap().ok);
        let mut kept2 = kept2.unwrap();
        // Give the fake engine a moment to exit.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (tx3, _rx3) = mpsc::channel(16);
        let err2 = kept2.follow_up("next".into(), tx3, Duration::from_secs(5)).await.unwrap_err();
        assert!(err2.downcast_ref::<crate::WarmSessionDead>().is_some(), "{err2:#}");
        assert!(line2.get().is_none());
    }

    #[tokio::test]
    async fn live_dropped_session_clears_only_own_handle_and_handle_fails_quickly() {
        let script = r#"
import json, sys
for raw in sys.stdin:
    msg = json.loads(raw)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"sessionId":"s-drop"}}), flush=True)
"#;
        let harness = fake_python_harness(script);
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(8);
        let (res, kept) = harness.run_kept(base_task("", Some(line.clone())), Arc::new(AllowGate), tx).await;
        assert!(res.unwrap().ok);
        let handle1 = line.get().expect("handle1");

        // Another session replaces the handle in the line before kept is dropped.
        let (tx2, _rx2) = mpsc::channel(8);
        let (res2, kept2) = harness.run_kept(base_task("", Some(line.clone())), Arc::new(AllowGate), tx2).await;
        assert!(res2.unwrap().ok);
        let handle2 = line.get().expect("handle2");
        assert!(!Arc::ptr_eq(&handle1, &handle2));

        // Dropping kept1 must NOT clear handle2 from `line`, and handle1 must fail quickly.
        drop(kept);
        let still = line.get().expect("handle2 must remain in line");
        assert!(Arc::ptr_eq(&still, &handle2));
        assert!(handle1.models().await.is_err());
        assert!(handle1.commands().await.is_err());
        assert!(handle1.context().await.is_err());
        assert!(handle1.interrupt().await.is_err());
        assert!(handle1.limits().await.is_err());

        // Dropping kept2 clears `line` because it is still ours.
        drop(kept2);
        assert!(line.get().is_none());
        assert!(handle2.models().await.is_err());
    }

    async fn run_real_acp_live_smoke(harness: AcpHarness, model: Option<&str>) {
        let dir = std::env::temp_dir().join(format!("tm-acp-real-{}-{}", harness.id, std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let line = Line::default();
        let mut task = base_task("", Some(line.clone()));
        task.cwd = dir.clone();
        task.model = model.map(str::to_string);
        task.read_only = true;
        task.timeout = Duration::from_secs(60);

        let (tx, mut rx) = mpsc::channel(64);
        let (open_res, kept) = harness.run_kept(task, Arc::new(AllowGate), tx).await;
        let open_summary = open_res.expect("open session");
        assert!(open_summary.ok);
        let mut kept = kept.expect("kept session");
        let sid = kept.session_id().map(str::to_string);
        println!("[{}] opened session={sid:?} model={:?}", harness.id, kept.model_used());
        while let Some(ev) = rx.recv().await {
            println!("[{}] open event: {ev:?}", harness.id);
        }

        let handle = line.get().expect("live handle");
        let models = handle.models().await.unwrap_or_default();
        let cmds = handle.commands().await.unwrap_or_default();
        println!(
            "[{}] offers={:?} models={} commands={} first_model={:?}",
            harness.id,
            handle.offers(),
            models.len(),
            cmds.len(),
            models.first()
        );

        // Turn 1: short reply.
        let (tx1, mut rx1) = mpsc::channel(64);
        let r1 = kept
            .follow_up("Reply with the single word: pong".into(), tx1, Duration::from_secs(60))
            .await
            .expect("turn 1");
        let mut t1 = String::new();
        while let Some(ev) = rx1.recv().await {
            if let HarnessEvent::Text { text } = &ev {
                t1.push_str(text);
            } else {
                println!("[{}] turn1 event: {ev:?}", harness.id);
            }
        }
        println!("[{}] turn1 ok={} text={:?} context={:?}", harness.id, r1.ok, t1.trim(), handle.context().await);

        // Turn 2: cancel mid-turn.
        let (tx2, mut rx2) = mpsc::channel(64);
        let handle_cancel = Arc::clone(&handle);
        let cancel_task = tokio::spawn(async move {
            let mut got_any = false;
            while let Some(ev) = rx2.recv().await {
                if !got_any && matches!(ev, HarnessEvent::Text { .. } | HarnessEvent::Thought { .. }) {
                    got_any = true;
                    let res = handle_cancel.interrupt().await;
                    println!("interrupt() -> {res:?}");
                }
            }
        });
        let r2 = kept
            .follow_up(
                "Count slowly from 1 to 200, one number per line, with no other text.".into(),
                tx2,
                Duration::from_secs(60),
            )
            .await
            .expect("turn 2");
        let _ = cancel_task.await;
        println!("[{}] turn2 (cancelled) ok={}", harness.id, r2.ok);

        // Turn 3: another turn on the same session.
        let (tx3, mut rx3) = mpsc::channel(64);
        let r3 = kept
            .follow_up("Reply with the single word: ok".into(), tx3, Duration::from_secs(60))
            .await
            .expect("turn 3");
        let mut t3 = String::new();
        while let Some(ev) = rx3.recv().await {
            if let HarnessEvent::Text { text } = &ev {
                t3.push_str(text);
            }
        }
        println!("[{}] turn3 ok={} text={:?}", harness.id, r3.ok, t3.trim());
        kept.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_agy_live_open_turn_cancel_turn() {
        let acp = AcpHarness { sandbox: None, ..AcpHarness::antigravity().unwrap() };
        run_real_acp_live_smoke(acp, Some("gemini-3.8-flash-low")).await;
    }

    #[tokio::test]
    #[ignore]
    async fn real_grok_live_open_turn_cancel_turn() {
        let acp = AcpHarness { sandbox: None, ..AcpHarness::grok().unwrap() };
        run_real_acp_live_smoke(acp, Some("grok-4.7-build-fast")).await;
    }

    #[tokio::test]
    #[ignore]
    async fn real_opencode_live_open_turn_cancel_turn() {
        let acp = AcpHarness { sandbox: None, ..AcpHarness::opencode().unwrap() };
        run_real_acp_live_smoke(acp, None).await;
    }
}
