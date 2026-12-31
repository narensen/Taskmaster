//! Two-way live line to Claude Code over `stream-json` stdio.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::child::{AgentIo, AgentProc};
use crate::live::{Choice, Command as LiveCommand, ContextUse, Line, Live, Model, Offers, Question, Said, Step, StepState};
use crate::{Decision, Freed, HarnessEvent, PermissionGate, PermissionMode, PermissionRequest, RunSummary, ToolKind, Usage, WorkerTask};

use super::{ClaudeCode, WRITING_TOOLS, content_events, denials, summary, tool_results};

/// How long the engine may take to go on by itself after an agent in the background reported.
const GOES_ON_IN: Duration = Duration::from_secs(3);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_uuid() -> String {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let pid = std::process::id() as u64;
    let a = (nanos ^ (seq.wrapping_mul(0x9e37_79b9))) as u32;
    let b = ((nanos >> 32) ^ pid) as u16;
    let c: u16 = 0x4000 | ((seq as u16) & 0x0fff);
    let d: u16 = 0x8000 | (((nanos >> 16) ^ seq) as u16 & 0x3fff);
    let e = ((nanos.wrapping_mul(0x517c_c1b7)) ^ (pid << 24) ^ seq) & 0xffff_ffff_ffff;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

fn next_request_id(prefix: &str) -> String {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{seq}")
}

/// Split a fork reference `<session_id>@<mark>` into its base session and mark.
fn split_fork_ref(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once('@') {
        Some((id, mark)) if !id.is_empty() && !mark.is_empty() => (id, Some(mark)),
        _ => (raw, None),
    }
}

/// Rules longer than this are read by the agent itself. One argument of a program has a limit.
const RULES: usize = 48 * 1024;

/// Claude Code reads `CLAUDE.md` and not `AGENTS.md`, where many projects keep the same rules for every agent.
fn agents_md(cwd: &Path) -> Option<String> {
    let rules = std::fs::read_to_string(cwd.join("AGENTS.md")).ok().filter(|t| !t.trim().is_empty())?;
    for own in ["CLAUDE.md", ".claude/CLAUDE.md"] {
        if let Ok(said) = std::fs::read_to_string(cwd.join(own))
            && (said.contains("AGENTS.md") || said == rules)
        {
            return None;
        }
    }
    let head = "The project's rules for agents, from AGENTS.md. A folder below may have its own AGENTS.md; read it before you work there.";
    Some(if rules.len() > RULES { format!("{head} It is long: read the file AGENTS.md before you begin.") } else { format!("{head}\n\n{rules}") })
}

/// CLI arguments for a live two-way Claude Code session.
pub(super) fn live_args(
    harness: &ClaudeCode,
    task: &WorkerTask,
    resume: Option<&str>,
    resume_at: Option<&str>,
    fork: bool,
    session_id: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--include-partial-messages".into(),
        "--replay-user-messages".into(),
        "--forward-subagent-text".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
        // No `--strict-mcp-config`: a person's thread has their own servers and the project's, and each call of one is asked about.
    ];
    if let Some(id) = resume {
        args.extend(["--resume".into(), id.to_string()]);
        if let Some(mark) = resume_at {
            args.extend(["--resume-session-at".into(), mark.to_string()]);
        }
        if fork {
            args.push("--fork-session".into());
        }
    } else if let Some(id) = session_id {
        args.extend(["--session-id".into(), id.to_string()]);
    }

    let full_access = !task.read_only && task.permission_mode == Some(PermissionMode::FullAccess);
    let commands_need_ask = matches!(
        task.permission_mode,
        Some(PermissionMode::Supervised | PermissionMode::AutoEdits)
    );
    // In live mode the gate can answer prompts, so Supervised and AutoEdits keep Bash available.
    let shell = ((harness.sandbox.is_some() && task.shell.is_some()) || full_access) && !task.read_only;

    let mut denied: Vec<&str> = if task.read_only && harness.sandbox.is_some() && task.shell.is_some() {
        // To plan one looks at the history. The files cannot be changed there, and what Claude does not know as harmless goes to the gate.
        vec!["Edit", "Write", "MultiEdit", "NotebookEdit"]
    } else if task.read_only {
        vec!["Bash", "Edit", "Write", "MultiEdit", "NotebookEdit"]
    } else if task.code_mode {
        WRITING_TOOLS.to_vec()
    } else if shell {
        Vec::new()
    } else {
        vec!["Bash"]
    };
    if task.native_search && !full_access {
        denied.push("WebFetch");
    }
    denied.dedup();

    let permission = if task.read_only {
        "default"
    } else {
        match task.permission_mode {
            // With `acceptEdits` Claude also runs `rm`, `mv` and `touch` unasked. So all of it comes to the gate, which lets edits pass.
            Some(PermissionMode::Supervised | PermissionMode::AutoEdits) => "default",
            Some(PermissionMode::FullAccess) => "bypassPermissions",
            Some(PermissionMode::Auto) | None => "acceptEdits",
        }
    };
    args.extend(["--permission-mode".into(), permission.into()]);
    if !denied.is_empty() {
        args.push("--disallowedTools".into());
        args.extend(denied.iter().map(|t| t.to_string()));
    }

    let mut allowed: Vec<String> = Vec::new();
    if shell && !task.code_mode && !commands_need_ask {
        allowed.push("Bash".into());
    }
    if task.native_search {
        allowed.push("WebSearch".into());
    }
    if let Some(model) = &task.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &task.effort {
        args.extend(["--effort".into(), effort.clone()]);
    }
    if let Some(rules) = agents_md(&task.cwd) {
        args.extend(["--append-system-prompt".into(), rules]);
    }
    if let Some(schema) = &task.output_schema {
        args.extend(["--json-schema".into(), schema.to_string()]);
    }
    if task.dictionary.is_some() || !task.user_mcp_servers.is_empty() {
        let mut servers = serde_json::Map::new();
        if let Some(dict) = &task.dictionary {
            servers.insert(
                dict.name.clone(),
                json!({
                    "type": "http",
                    "url": dict.url,
                    "headers": { "Authorization": format!("Bearer {}", dict.bearer_token) },
                }),
            );
            allowed.push(format!("mcp__{}", dict.name));
        }
        for srv in &task.user_mcp_servers {
            let env_map: serde_json::Map<String, Value> = srv
                .env
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            servers.insert(
                srv.name.clone(),
                json!({
                    "command": srv.command,
                    "args": srv.args,
                    "env": env_map,
                }),
            );
            allowed.push(format!("mcp__{}", srv.name));
        }
        let config = json!({ "mcpServers": servers });
        args.extend(["--mcp-config".into(), config.to_string()]);
    }
    if !allowed.is_empty() {
        args.push("--allowedTools".into());
        args.extend(allowed);
    }
    args
}

fn live_command(
    harness: &ClaudeCode,
    task: &WorkerTask,
    resume: Option<&str>,
    resume_at: Option<&str>,
    fork: bool,
    session_id: Option<&str>,
) -> anyhow::Result<Command> {
    let program = crate::sandbox::resolve_binary(&harness.binary)
        .with_context(|| format!("`{}` is not installed", harness.binary))?;
    let args = live_args(harness, task, resume, resume_at, fork, session_id);
    Ok(match &harness.sandbox {
        Some(sandbox) => {
            let mut cmd = Command::new("bwrap");
            cmd.args(sandbox.bwrap_args_with(&program, &args, &task.cwd, task.read_only, task.shell.as_ref()));
            cmd
        }
        None => {
            let mut cmd = Command::new(program);
            cmd.args(&args).current_dir(&task.cwd);
            cmd
        }
    })
}

struct SharedState {
    closed: bool,
    dead_reason: Option<String>,
    session_id: Option<String>,
    model_used: Option<String>,
    commands: Vec<LiveCommand>,
    models: Vec<Model>,
    limits: Value,
    context_window: Option<u64>,
    line: Option<Line>,
    handle: Option<Arc<dyn Live>>,
}

impl SharedState {
    fn clear_line_if_ours(&mut self) {
        if let (Some(line), Some(ours)) = (&self.line, &self.handle)
            && let Some(current) = line.get()
            && Arc::ptr_eq(&current, ours)
        {
            line.set(None);
        }
    }

    fn mark_dead(&mut self, reason: String) {
        self.closed = true;
        if self.dead_reason.is_none() {
            self.dead_reason = Some(reason);
        }
        self.clear_line_if_ours();
    }
}

enum Cmd {
    StartTurn {
        text: String,
        uuid: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
        reply: oneshot::Sender<anyhow::Result<RunSummary>>,
    },
    Steer {
        text: String,
        uuid: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    Control {
        subtype: &'static str,
        payload: Value,
        reply: oneshot::Sender<anyhow::Result<Value>>,
    },
    Compact {
        uuid: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    Close {
        reply: oneshot::Sender<Freed>,
    },
    Detach,
}

struct GateResponse {
    request_id: String,
    tool: String,
    tool_use_id: Option<String>,
    allowed: Option<bool>,
    response: Value,
}

struct ActiveTurn {
    /// The message that began it, as the engine lists it in the result that answers it.
    uuid: String,
    answered: bool,
    /// Between two answers, while agents in the background still work: nothing of the engine runs that could be stopped.
    resting: bool,
    /// An agent in the background reported since the last answer, so the engine may go on by itself in a moment.
    reported: bool,
    said: HashMap<String, String>,
    /// Words were written and no tool was used since, and a new message has begun.
    wrote: bool,
    anew: bool,
    events: mpsc::Sender<HarnessEvent>,
    reply: oneshot::Sender<anyhow::Result<RunSummary>>,
    timeout: Duration,
    remaining_budget: Duration,
    budget_started: Option<Instant>,
    stall_deadline: Option<Instant>,
    tools: BTreeSet<String>,
    pending_steers: HashSet<String>,
    echoed_steers: HashSet<String>,
    accumulated: Option<RunSummary>,
    last_assistant_uuid: Option<String>,
    streamed_text: HashSet<Option<String>>,
    streamed_thinking: HashSet<Option<String>>,
    denied: u32,
    decided_tool_use_ids: HashSet<String>,
    interrupted: bool,
    emitted_session: Option<String>,
    emitted_model: Option<String>,
}

impl ActiveTurn {
    fn new(
        (uuid, text): (String, String),
        events: mpsc::Sender<HarnessEvent>,
        reply: oneshot::Sender<anyhow::Result<RunSummary>>,
        timeout: Duration,
        stall: Option<Duration>,
        emitted_session: Option<String>,
        emitted_model: Option<String>,
    ) -> Self {
        let now = Instant::now();
        Self {
            said: HashMap::from([(uuid.clone(), text)]),
            uuid,
            answered: false,
            resting: false,
            reported: false,
            wrote: false,
            anew: false,
            events,
            reply,
            timeout,
            remaining_budget: timeout,
            budget_started: Some(now),
            stall_deadline: stall.map(|d| now + d),
            tools: BTreeSet::new(),
            pending_steers: HashSet::new(),
            echoed_steers: HashSet::new(),
            accumulated: None,
            last_assistant_uuid: None,
            streamed_text: HashSet::new(),
            streamed_thinking: HashSet::new(),
            denied: 0,
            decided_tool_use_ids: HashSet::new(),
            interrupted: false,
            emitted_session,
            emitted_model,
        }
    }

    fn pause_timers(&mut self) {
        if let Some(started) = self.budget_started.take() {
            self.remaining_budget = self.remaining_budget.saturating_sub(started.elapsed());
        }
        self.stall_deadline = None;
    }

    fn resume_timers(&mut self, stall: Option<Duration>) {
        let now = Instant::now();
        if self.budget_started.is_none() {
            self.budget_started = Some(now);
        }
        self.stall_deadline = if self.tools.is_empty() {
            stall.map(|d| now + d)
        } else {
            None
        };
    }

    fn touch_activity(&mut self, stall: Option<Duration>, open_gates: usize) {
        if open_gates > 0 {
            return;
        }
        self.stall_deadline = if self.tools.is_empty() {
            stall.map(|d| Instant::now() + d)
        } else {
            None
        };
    }

    fn next_deadline(&self, open_gates: usize) -> Option<(Instant, bool)> {
        if open_gates > 0 {
            return None;
        }
        let turn_dl = self.budget_started.map(|s| s + self.remaining_budget);
        match (turn_dl, self.stall_deadline) {
            (Some(t), Some(s)) if s < t => Some((s, true)),
            (Some(t), _) => Some((t, false)),
            (None, Some(s)) => Some((s, true)),
            (None, None) => None,
        }
    }

    fn absorb_result(&mut self, next: RunSummary) {
        let merged = match self.accumulated.take() {
            None => next,
            Some(prev) => merge_summaries(prev, next),
        };
        self.accumulated = Some(merged);
    }

    fn finalize(&mut self, mut last: RunSummary) -> RunSummary {
        last.denied = last.denied.max(self.denied);
        match self.accumulated.take() {
            None => last,
            Some(prev) => merge_summaries(prev, last),
        }
    }
}

fn merge_summaries(a: RunSummary, b: RunSummary) -> RunSummary {
    RunSummary {
        ok: b.ok,
        usage: Usage {
            input: a.usage.input.saturating_add(b.usage.input),
            output: a.usage.output.saturating_add(b.usage.output),
            cache_read: a.usage.cache_read.saturating_add(b.usage.cache_read),
            cache_write: a.usage.cache_write.saturating_add(b.usage.cache_write),
        },
        cost_usd: match (a.cost_usd, b.cost_usd) {
            (Some(x), Some(y)) => Some(x + y),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        },
        denied: a.denied.saturating_add(b.denied),
        freed: b.freed.or(a.freed),
        requests: match (a.requests, b.requests) {
            (Some(x), Some(y)) => Some(x.saturating_add(y)),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        },
    }
}

#[derive(Default)]
struct TaskTracker {
    tasks: Vec<(String, Step)>,
    pending_creates: HashMap<String, String>,
    pending_updates: HashMap<String, (String, Option<String>, Option<String>)>,
    pending_lists: HashSet<String>,
}

impl TaskTracker {
    fn on_tool_use(&mut self, id: &str, name: &str, input: &Value) -> Option<Vec<Step>> {
        match name {
            "TodoWrite" => parse_todo_steps(input),
            "TaskCreate" => {
                if let Some(subject) = input["subject"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    self.pending_creates.insert(id.to_string(), subject.to_string());
                }
                None
            }
            "TaskUpdate" => {
                if let Some(task_id) = input["taskId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let subject = input["subject"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                    let status = input["status"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                    self.pending_updates.insert(id.to_string(), (task_id.to_string(), subject, status));
                }
                None
            }
            "TaskList" => {
                self.pending_lists.insert(id.to_string());
                None
            }
            _ => None,
        }
    }

    fn on_tool_result(&mut self, block: &Value, structured: Option<&Value>) -> Option<Vec<Step>> {
        let id = block["tool_use_id"].as_str()?;
        let is_error = block["is_error"].as_bool().unwrap_or(false);
        if let Some(fallback_subject) = self.pending_creates.remove(id) {
            if is_error {
                return None;
            }
            let (task_id, subject) = extract_created_task(block, structured, &fallback_subject)?;
            self.upsert(task_id, subject, StepState::Waiting);
            return Some(self.snapshot());
        }
        if let Some((task_id, subject, status)) = self.pending_updates.remove(id) {
            if is_error {
                return None;
            }
            if status.as_deref() == Some("deleted") {
                self.tasks.retain(|(tid, _)| tid != &task_id);
                return Some(self.snapshot());
            }
            if let Some((_, step)) = self.tasks.iter_mut().find(|(tid, _)| tid == &task_id) {
                if let Some(text) = subject {
                    step.text = text;
                }
                if let Some(st) = status.as_deref().and_then(parse_step_state) {
                    step.state = st;
                }
                return Some(self.snapshot());
            }
            return None;
        }
        if self.pending_lists.remove(id) {
            if is_error {
                return None;
            }
            let list = structured.and_then(|s| s["tasks"].as_array())?;
            let mut next = Vec::new();
            for item in list {
                let Some(tid) = item["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
                let Some(text) = item["subject"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
                let state = item["status"].as_str().and_then(parse_step_state).unwrap_or(StepState::Waiting);
                next.push((tid.to_string(), Step { text: text.to_string(), state }));
            }
            self.tasks = next;
            return Some(self.snapshot());
        }
        None
    }

    fn upsert(&mut self, id: String, text: String, state: StepState) {
        if let Some((_, existing)) = self.tasks.iter_mut().find(|(tid, _)| tid == &id) {
            existing.text = text;
            existing.state = state;
        } else {
            self.tasks.push((id, Step { text, state }));
        }
    }

    fn snapshot(&self) -> Vec<Step> {
        self.tasks.iter().map(|(_, s)| s.clone()).collect()
    }
}

fn parse_step_state(raw: &str) -> Option<StepState> {
    match raw {
        "pending" | "waiting" => Some(StepState::Waiting),
        "in_progress" | "running" | "doing" => Some(StepState::Doing),
        "completed" | "done" => Some(StepState::Done),
        _ => None,
    }
}

fn parse_todo_steps(input: &Value) -> Option<Vec<Step>> {
    let todos = input["todos"].as_array()?;
    let steps: Vec<Step> = todos
        .iter()
        .filter_map(|item| {
            let text = item["content"].as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            let state = item["status"].as_str().and_then(parse_step_state).unwrap_or(StepState::Waiting);
            Some(Step { text: text.to_string(), state })
        })
        .collect();
    Some(steps)
}

fn extract_created_task(block: &Value, structured: Option<&Value>, fallback_subject: &str) -> Option<(String, String)> {
    if let Some(task) = structured.and_then(|s| s.get("task"))
        && let Some(id) = task["id"].as_str().map(str::trim).filter(|s| !s.is_empty())
    {
        let subject = task["subject"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_subject);
        return Some((id.to_string(), subject.to_string()));
    }
    let text = super::result_text(&block["content"]);
    let rest = text.trim().strip_prefix("Task #")?;
    let (id, tail) = rest.split_once(" created successfully:")?;
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    let subject = tail.trim();
    Some((
        id.to_string(),
        if subject.is_empty() { fallback_subject.to_string() } else { subject.to_string() },
    ))
}

fn parse_commands(resp: &Value) -> Vec<LiveCommand> {
    let Some(list) = resp["commands"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let about = item["description"].as_str().unwrap_or_default().to_string();
            let hint = item["argumentHint"].as_str().unwrap_or_default().to_string();
            let builtin = item["builtin"].as_bool().unwrap_or(false);
            let skill = !builtin && item.get("source").and_then(Value::as_str).is_some();
            Some(LiveCommand { name: name.to_string(), about, hint, skill })
        })
        .collect()
}

fn parse_models(resp: &Value) -> Vec<Model> {
    let Some(list) = resp["models"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            let value = item["value"].as_str()?.trim();
            if value.is_empty() {
                return None;
            }
            let name = item["displayName"].as_str().unwrap_or(value).to_string();
            let about = item["description"].as_str().unwrap_or_default().to_string();
            let efforts = item["supportedEffortLevels"]
                .as_array()
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let default_effort = item["defaultEffortLevel"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let standard = value == "default";
            Some(Model { id: value.to_string(), name, about, efforts, default_effort, standard })
        })
        .collect()
}

fn parse_context_response(resp: &Value) -> anyhow::Result<ContextUse> {
    let used = resp["totalTokens"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("engine did not report context token count"))?;
    let window = resp["maxTokens"].as_u64().or_else(|| resp["rawMaxTokens"].as_u64());
    Ok(ContextUse { used, window })
}

fn parse_questions(input: &Value) -> Vec<Question> {
    let Some(list) = input["questions"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            let text = item["question"].as_str()?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let id = item["id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| text.clone());
            let title = item["header"].as_str().unwrap_or_default().trim().to_string();
            let several = item["multiSelect"].as_bool().unwrap_or(false);
            let choices = item["options"]
                .as_array()
                .map(|opts| {
                    opts.iter()
                        .filter_map(|opt| {
                            let label = opt["label"].as_str()?.trim();
                            if label.is_empty() {
                                return None;
                            }
                            let about = opt["description"].as_str().unwrap_or_default().trim().to_string();
                            Some(Choice { label: label.to_string(), about })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Question { id, title, text, choices, several, free: true, secret: false })
        })
        .collect()
}

fn answers_object(saids: &[Said]) -> Value {
    let mut map = serde_json::Map::new();
    for said in saids {
        map.insert(said.id.clone(), Value::String(said.words.join(", ")));
    }
    Value::Object(map)
}

fn permission_request_from_tool(tool_name: &str, input: &Value, dictionary_name: Option<&str>) -> PermissionRequest {
    let kind = match tool_name {
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => ToolKind::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ToolKind::Edit,
        "Bash" => ToolKind::Execute,
        "WebFetch" | "WebSearch" => ToolKind::Fetch,
        name if dictionary_name.is_some_and(|d| name.starts_with(&format!("mcp__{d}__"))) => ToolKind::Dictionary,
        _ => ToolKind::Other,
    };
    let mut paths = Vec::new();
    for key in ["file_path", "path", "notebook_path"] {
        if let Some(p) = input[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            paths.push(PathBuf::from(p));
        }
    }
    let command = input["command"].as_str().map(str::to_string);
    let url = input["url"].as_str().map(str::to_string);
    PermissionRequest { tool: tool_name.to_string(), kind, paths, command, url }
}

fn usage_tokens(usage: &Value) -> u64 {
    usage["input_tokens"].as_u64().unwrap_or(0)
        + usage["cache_read_input_tokens"].as_u64().unwrap_or(0)
        + usage["cache_creation_input_tokens"].as_u64().unwrap_or(0)
        + usage["output_tokens"].as_u64().unwrap_or(0)
}

/// The window of the model that answers. Smaller ones that helped are listed beside it.
fn model_context_window(result: &Value, model: Option<&str>) -> Option<u64> {
    let all = result["modelUsage"].as_object()?;
    let window = |entry: &Value| entry["contextWindow"].as_u64().filter(|&n| n > 0);
    model.and_then(|m| all.get(m).and_then(window)).or_else(|| all.values().filter_map(window).max())
}

fn wrap_inside(parent: Option<&str>, events: Vec<HarnessEvent>) -> Vec<HarnessEvent> {
    match parent {
        Some(under) => events
            .into_iter()
            .map(|event| HarnessEvent::Inside { under: under.to_string(), event: Box::new(event) })
            .collect(),
        None => events,
    }
}

fn note_steer_progress(turn: &mut ActiveTurn, msg: &Value) {
    if msg["type"].as_str() == Some("user")
        && let Some(uuid) = msg["uuid"].as_str()
        && turn.pending_steers.contains(uuid)
    {
        turn.echoed_steers.insert(uuid.to_string());
    }
    if msg["type"].as_str() == Some("result") {
        let mut had_uuids = false;
        if let Some(arr) = msg["user_message_uuids"].as_array() {
            had_uuids = true;
            for v in arr {
                if let Some(uuid) = v.as_str() {
                    turn.pending_steers.remove(uuid);
                    turn.echoed_steers.remove(uuid);
                }
            }
        }
        if let Some(uuid) = msg["user_message_uuid"].as_str() {
            had_uuids = true;
            turn.pending_steers.remove(uuid);
            turn.echoed_steers.remove(uuid);
        }
        // Fallback when a result does not list user_message_uuids: treat echoed steers as handled.
        if !had_uuids {
            for uuid in turn.echoed_steers.drain() {
                turn.pending_steers.remove(&uuid);
            }
        }
    }
}

fn user_message_json(text: &str, uuid: &str) -> String {
    json!({
        "type": "user",
        "message": { "role": "user", "content": text },
        "uuid": uuid,
        "parent_tool_use_id": Value::Null,
    })
    .to_string()
}

fn control_request_json(request_id: &str, subtype: &str, payload: Value) -> String {
    let mut req = match payload {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    req.insert("subtype".into(), Value::String(subtype.into()));
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": Value::Object(req),
    })
    .to_string()
}

fn control_response_json(request_id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response,
        }
    })
    .to_string()
}

struct ClaudeLiveHandle {
    cmd_tx: mpsc::Sender<Cmd>,
    shared: Arc<Mutex<SharedState>>,
}

impl ClaudeLiveHandle {
    fn ensure_open(&self) -> anyhow::Result<()> {
        let guard = self.shared.lock().unwrap();
        if guard.closed {
            bail!("the live Claude Code session is closed");
        }
        Ok(())
    }
}

#[async_trait]
impl Live for ClaudeLiveHandle {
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
        self.ensure_open()?;
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Steer { text, uuid: next_uuid(), reply: tx })
            .await
            .map_err(|_| anyhow::anyhow!("the live Claude Code session is closed"))?;
        rx.await.map_err(|_| anyhow::anyhow!("the live Claude Code session closed before answering"))?
    }

    async fn interrupt(&self) -> anyhow::Result<()> {
        self.ensure_open()?;
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Control { subtype: "interrupt", payload: json!({}), reply: tx })
            .await
            .map_err(|_| anyhow::anyhow!("the live Claude Code session is closed"))?;
        rx.await.map_err(|_| anyhow::anyhow!("the live Claude Code session closed before answering"))??;
        Ok(())
    }

    async fn compact(&self) -> anyhow::Result<()> {
        self.ensure_open()?;
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Compact { uuid: next_uuid(), reply: tx })
            .await
            .map_err(|_| anyhow::anyhow!("the live Claude Code session is closed"))?;
        rx.await.map_err(|_| anyhow::anyhow!("the live Claude Code session closed before answering"))?
    }

    async fn context(&self) -> anyhow::Result<ContextUse> {
        self.ensure_open()?;
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(Cmd::Control { subtype: "get_context_usage", payload: json!({}), reply: tx })
            .await
            .map_err(|_| anyhow::anyhow!("the live Claude Code session is closed"))?;
        let resp = rx.await.map_err(|_| anyhow::anyhow!("the live Claude Code session closed before answering"))??;
        let ctx = parse_context_response(&resp)?;
        if let Some(window) = ctx.window {
            self.shared.lock().unwrap().context_window = Some(window);
        }
        Ok(ctx)
    }

    async fn commands(&self) -> anyhow::Result<Vec<LiveCommand>> {
        let guard = self.shared.lock().unwrap();
        if guard.closed {
            bail!("the live Claude Code session is closed");
        }
        Ok(guard.commands.clone())
    }

    async fn models(&self) -> anyhow::Result<Vec<Model>> {
        let guard = self.shared.lock().unwrap();
        if guard.closed {
            bail!("the live Claude Code session is closed");
        }
        Ok(guard.models.clone())
    }

    async fn fork(&self, mark: &str) -> anyhow::Result<String> {
        let mark = mark.trim();
        if mark.is_empty() {
            bail!("fork requires a non-empty mark");
        }
        let guard = self.shared.lock().unwrap();
        if guard.closed {
            bail!("the live Claude Code session is closed");
        }
        let Some(session_id) = guard.session_id.as_deref().filter(|s| !s.is_empty()) else {
            bail!("the session has no id to fork from yet");
        };
        let (base, _) = split_fork_ref(session_id);
        Ok(format!("{base}@{mark}"))
    }

    async fn limits(&self) -> anyhow::Result<Value> {
        let guard = self.shared.lock().unwrap();
        if guard.closed {
            bail!("the live Claude Code session is closed");
        }
        Ok(guard.limits.clone())
    }
}

struct ClaudeLiveSession {
    cmd_tx: mpsc::Sender<Cmd>,
    shared: Arc<Mutex<SharedState>>,
    gate: Arc<Mutex<Arc<dyn PermissionGate>>>,
    default_model: Option<String>,
    closed: bool,
}

impl Drop for ClaudeLiveSession {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            let _ = self.cmd_tx.try_send(Cmd::Detach);
            self.shared.lock().unwrap().clear_line_if_ours();
        }
    }
}

#[async_trait]
impl crate::Session for ClaudeLiveSession {
    async fn follow_up(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        {
            let guard = self.shared.lock().unwrap();
            if guard.closed {
                let reason = guard.dead_reason.clone().unwrap_or_default();
                return Err(crate::WarmSessionDead { reason }.into());
            }
        }
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(Cmd::StartTurn { text, uuid: next_uuid(), events, timeout, reply: tx })
            .await
            .is_err()
        {
            let reason = self.shared.lock().unwrap().dead_reason.clone().unwrap_or_default();
            return Err(crate::WarmSessionDead { reason }.into());
        }
        match rx.await {
            Ok(result) => result,
            Err(_) => {
                let reason = self.shared.lock().unwrap().dead_reason.clone().unwrap_or_default();
                Err(crate::WarmSessionDead { reason }.into())
            }
        }
    }

    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        *self.gate.lock().unwrap() = gate;
    }

    fn session_id(&self) -> Option<&str> {
        // Kept by `KeptLiveSession`, which can lend it.
        None
    }

    fn model_used(&self) -> Option<&str> {
        self.default_model.as_deref()
    }

    fn detach(mut self: Box<Self>) -> Option<String> {
        self.closed = true;
        let _ = self.cmd_tx.try_send(Cmd::Detach);
        let mut guard = self.shared.lock().unwrap();
        guard.clear_line_if_ours();
        guard.session_id.clone()
    }

    async fn close(mut self: Box<Self>) -> Freed {
        self.closed = true;
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(Cmd::Close { reply: tx }).await.is_ok() {
            let freed = rx.await.unwrap_or_default();
            self.shared.lock().unwrap().clear_line_if_ours();
            return freed;
        }
        self.shared.lock().unwrap().clear_line_if_ours();
        Freed::default()
    }
}

/// Wrapper that keeps borrowed `session_id` and `model_used` strings synced after each turn.
struct KeptLiveSession {
    inner: ClaudeLiveSession,
    cached_session_id: Option<String>,
    cached_model_used: Option<String>,
}

impl KeptLiveSession {
    fn sync_cached(&mut self) {
        let guard = self.inner.shared.lock().unwrap();
        self.cached_session_id = guard.session_id.clone();
        self.cached_model_used = guard.model_used.clone();
    }
}

#[async_trait]
impl crate::Session for KeptLiveSession {
    async fn follow_up(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        let res = self.inner.follow_up(text, events, timeout).await;
        self.sync_cached();
        res
    }

    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        self.inner.rebind_gate(gate);
    }

    fn session_id(&self) -> Option<&str> {
        self.cached_session_id.as_deref()
    }

    fn model_used(&self) -> Option<&str> {
        self.cached_model_used.as_deref().or(self.inner.default_model.as_deref())
    }

    fn detach(self: Box<Self>) -> Option<String> {
        Box::new(self.inner).detach()
    }

    async fn close(self: Box<Self>) -> Freed {
        Box::new(self.inner).close().await
    }
}

struct IoContext {
    io: AgentIo,
    proc: Option<AgentProc>,
    shared: Arc<Mutex<SharedState>>,
    gate: Arc<Mutex<Arc<dyn PermissionGate>>>,
    dictionary_name: Option<String>,
    requested_model: Option<String>,
    stall: Option<Duration>,
    cmd_rx: mpsc::Receiver<Cmd>,
    gate_tx: mpsc::Sender<GateResponse>,
    gate_rx: mpsc::Receiver<GateResponse>,
    pending_controls: HashMap<String, oneshot::Sender<anyhow::Result<Value>>>,
    active_turn: Option<ActiveTurn>,
    active_compact: Option<oneshot::Sender<anyhow::Result<()>>>,
    open_gates: usize,
    tasks: TaskTracker,
    /// Agents in the background. What they report is a part of the turn that called them.
    agents: HashSet<String>,
    /// Messages taken back on a stop, by the request that did it, and the words of those the engine had not read.
    withdrawn: HashMap<String, String>,
    unheard: Vec<String>,
    /// This version names the messages a result answers.
    names_messages: bool,
    /// The engine counts the cost of the whole session. `None` until it is known where this process began.
    spent: Option<f64>,
    grace: Option<tokio::time::Instant>,
    last_used: Option<u64>,
}

impl IoContext {
    /// `last` is the answer that ends it, without those absorbed before.
    async fn end_turn(&mut self, mut last: RunSummary) {
        self.grace = None;
        let Some(mut turn) = self.active_turn.take() else { return };
        self.io.set_in_turn(false);
        last.ok &= !turn.interrupted;
        if last.ok
            && let Some(mark) = turn.last_assistant_uuid.clone()
        {
            let _ = turn.events.send(HarnessEvent::Mark(mark)).await;
        }
        let whole = turn.finalize(last);
        let _ = turn.reply.send(Ok(whole));
    }

    fn note_agents(&mut self, msg: &Value) {
        let Some(id) = msg["task_id"].as_str() else { return };
        match msg["subtype"].as_str() {
            // A foreground one ends before its caller goes on, and a shell may run for good.
            Some("task_started") if msg["task_type"] == "local_agent" && msg["is_backgrounded"] == true && msg["parent_task_id"].is_null() => {
                self.agents.insert(id.to_string());
            }
            Some("task_notification") => {
                if self.agents.remove(id)
                    && let Some(turn) = self.active_turn.as_mut()
                {
                    turn.reported = true;
                    if turn.resting {
                        self.grace = Some(tokio::time::Instant::now() + GOES_ON_IN);
                    }
                }
            }
            _ => {}
        }
    }

    async fn run(mut self) {
        loop {
            let deadline = self.active_turn.as_ref().and_then(|t| t.next_deadline(self.open_gates));
            tokio::select! {
                biased;
                Some(resp) = self.gate_rx.recv() => {
                    self.handle_gate_response(resp).await;
                }
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(Cmd::Close { reply }) => {
                            self.fail_pending("the live Claude Code session was closed");
                            drop(self.io);
                            let freed = match self.proc.take() {
                                Some(proc) => proc.release().await,
                                None => Freed::default(),
                            };
                            self.shared.lock().unwrap().mark_dead("closed".into());
                            let _ = reply.send(freed);
                            return;
                        }
                        Some(Cmd::Detach) | None => {
                            self.fail_pending("the live Claude Code session was detached");
                            self.shared.lock().unwrap().mark_dead("detached".into());
                            return;
                        }
                        Some(other) => {
                            if self.handle_cmd(other).await {
                                return;
                            }
                        }
                    }
                }
                _ = async { tokio::time::sleep_until(self.grace.unwrap()).await }, if self.grace.is_some() => {
                    let whole = self.active_turn.as_mut().and_then(|t| t.accumulated.take()).unwrap_or_default();
                    self.end_turn(whole).await;
                }
                line = self.io.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            self.handle_line(&line).await;
                        }
                        Ok(None) => {
                            self.handle_eof("claude exited without a result event").await;
                            return;
                        }
                        Err(err) => {
                            self.handle_eof(&format!("failed reading claude output: {err}")).await;
                            return;
                        }
                    }
                }
                _ = async {
                    if let Some((at, _)) = deadline {
                        tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                }, if deadline.is_some() => {
                    if let Some((_, is_stall)) = deadline {
                        self.handle_timeout(is_stall).await;
                        return;
                    }
                }
            }
        }
    }

    async fn handle_cmd(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::StartTurn { text, uuid, events, timeout, reply } => {
                if self.active_turn.is_some() || self.active_compact.is_some() {
                    let _ = reply.send(Err(anyhow::anyhow!("another turn or compaction is already running")));
                    return false;
                }
                if self.io.is_dead() || self.proc.as_mut().is_some_and(AgentProc::is_dead) {
                    let reason = self.io.stderr_tail().await.unwrap_or_default();
                    self.shared.lock().unwrap().mark_dead(reason.clone());
                    let _ = reply.send(Err(crate::WarmSessionDead { reason }.into()));
                    return true;
                }
                // A command has to stand alone, so what was not heard waits for an ordinary message.
                let text = if self.unheard.is_empty() || text.starts_with('/') {
                    text
                } else {
                    format!("{text}\n\nBefore I stopped you I also said this, and you did not get it:\n{}", std::mem::take(&mut self.unheard).join("\n\n"))
                };
                let line = user_message_json(&text, &uuid);
                if let Err(err) = self.io.write_line(&line).await {
                    let tail = self.io.stderr_tail().await;
                    let reason = match tail {
                        Some(t) => format!("{err}\n{t}"),
                        None => err.to_string(),
                    };
                    self.shared.lock().unwrap().mark_dead(reason.clone());
                    let _ = reply.send(Err(crate::WarmSessionDead { reason }.into()));
                    return true;
                }
                self.io.set_in_turn(true);
                let (emitted_session, emitted_model) = {
                    let g = self.shared.lock().unwrap();
                    (g.session_id.clone(), g.model_used.clone())
                };
                self.active_turn = Some(ActiveTurn::new(
                    (uuid, text),
                    events,
                    reply,
                    timeout,
                    self.stall,
                    emitted_session,
                    emitted_model,
                ));
                false
            }
            Cmd::Steer { text, uuid, reply } => {
                let Some(turn) = self.active_turn.as_mut() else {
                    let _ = reply.send(Err(anyhow::anyhow!("no turn is running to steer")));
                    return false;
                };
                if turn.interrupted {
                    let _ = reply.send(Err(anyhow::anyhow!("the turn is stopping and cannot be steered")));
                    return false;
                }
                let line = user_message_json(&text, &uuid);
                if let Err(err) = self.io.write_line(&line).await {
                    let _ = reply.send(Err(anyhow::anyhow!("failed to send steer: {err}")));
                    return false;
                }
                turn.said.insert(uuid.clone(), text);
                turn.pending_steers.insert(uuid);
                turn.resting = false;
                self.grace = None;
                let _ = reply.send(Ok(()));
                false
            }
            Cmd::Control { subtype, payload, reply } => {
                if subtype == "interrupt"
                    && let Some(turn) = self.active_turn.as_mut()
                {
                    turn.interrupted = true;
                    // The engine would go on with whatever still waits, in a turn nobody listens to.
                    let waiting: Vec<String> = turn.pending_steers.iter().chain((!turn.answered).then_some(&turn.uuid)).cloned().collect();
                    let resting = turn.resting;
                    for uuid in waiting {
                        let id = next_request_id("cancel");
                        let _ = self.io.write_line(&control_request_json(&id, "cancel_async_message", json!({ "message_uuid": uuid }))).await;
                        self.withdrawn.insert(id, uuid);
                    }
                    for agent in std::mem::take(&mut self.agents) {
                        let _ = self.io.write_line(&control_request_json(&next_request_id("stop"), "stop_task", json!({ "task_id": agent }))).await;
                    }
                    if resting {
                        self.end_turn(RunSummary::default()).await;
                    }
                }
                let req_id = next_request_id(subtype);
                let line = control_request_json(&req_id, subtype, payload);
                if let Err(err) = self.io.write_line(&line).await {
                    let _ = reply.send(Err(anyhow::anyhow!("failed to send `{subtype}`: {err}")));
                    return false;
                }
                self.pending_controls.insert(req_id, reply);
                false
            }
            Cmd::Compact { uuid, reply } => {
                if self.active_turn.is_some() {
                    let _ = reply.send(Err(anyhow::anyhow!("cannot compact while a turn is running")));
                    return false;
                }
                if self.active_compact.is_some() {
                    let _ = reply.send(Err(anyhow::anyhow!("compaction is already running")));
                    return false;
                }
                let line = user_message_json("/compact", &uuid);
                if let Err(err) = self.io.write_line(&line).await {
                    let _ = reply.send(Err(anyhow::anyhow!("failed to start compaction: {err}")));
                    return false;
                }
                self.active_compact = Some(reply);
                false
            }
            Cmd::Close { .. } | Cmd::Detach => true,
        }
    }

    async fn handle_gate_response(&mut self, resp: GateResponse) {
        self.open_gates = self.open_gates.saturating_sub(1);
        if self.open_gates == 0
            && let Some(turn) = self.active_turn.as_mut()
        {
            turn.resume_timers(self.stall);
        }
        if let Some(allowed) = resp.allowed
            && let Some(turn) = self.active_turn.as_mut()
        {
            if let Some(id) = resp.tool_use_id {
                turn.decided_tool_use_ids.insert(id);
            }
            if !allowed {
                turn.denied = turn.denied.saturating_add(1);
            }
            let _ = turn.events.send(HarnessEvent::PermissionDecided { tool: resp.tool, allowed }).await;
        }
        let line = control_response_json(&resp.request_id, resp.response);
        let _ = self.io.write_line(&line).await;
    }

    async fn handle_line(&mut self, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else { return };

        if let Some(turn) = self.active_turn.as_mut() {
            turn.touch_activity(self.stall, self.open_gates);
            note_steer_progress(turn, &msg);
        }

        // Control responses resolve pending Live calls regardless of turn state.
        if msg["type"].as_str() == Some("control_response") {
            self.handle_control_response(&msg);
            return;
        }

        // Inbound control requests (can_use_tool, AskUserQuestion) run concurrently so stdout reading continues.
        if msg["type"].as_str() == Some("control_request") {
            self.handle_control_request(&msg).await;
            return;
        }

        let parent = msg["parent_tool_use_id"].as_str().filter(|s| !s.is_empty());
        let parent_key = parent.map(str::to_string);

        // Track session id and model across all messages.
        let mut out: Vec<HarnessEvent> = Vec::new();
        if let Some(id) = msg["session_id"].as_str().filter(|s| !s.is_empty()) {
            let mut guard = self.shared.lock().unwrap();
            let changed = guard.session_id.as_deref() != Some(id);
            guard.session_id = Some(id.to_string());
            drop(guard);
            if let Some(turn) = self.active_turn.as_mut()
                && (changed || turn.emitted_session.as_deref() != Some(id))
            {
                turn.emitted_session = Some(id.to_string());
                out.push(HarnessEvent::SessionStarted { session_id: id.to_string() });
            }
        }

        let reported_model = msg["model"]
            .as_str()
            .or_else(|| msg["message"]["model"].as_str())
            .filter(|s| !s.is_empty());
        if let Some(used) = reported_model
            && parent.is_none()
        {
            let mut guard = self.shared.lock().unwrap();
            let changed = guard.model_used.as_deref() != Some(used);
            guard.model_used = Some(used.to_string());
            drop(guard);
            if let Some(turn) = self.active_turn.as_mut()
                && (changed || turn.emitted_model.as_deref() != Some(used))
            {
                turn.emitted_model = Some(used.to_string());
                out.push(HarnessEvent::ModelSelected {
                    requested: self.requested_model.clone(),
                    used: used.to_string(),
                });
            }
        }

        if msg["type"].as_str() == Some("rate_limit_event")
            || msg.get("rate_limit_info").is_some()
            || msg.get("rate_limits").is_some()
        {
            let raw_limit = msg
                .get("rate_limit_info")
                .or_else(|| msg.get("rate_limits"))
                .cloned()
                .unwrap_or_else(|| msg.clone());
            self.shared.lock().unwrap().limits = raw_limit;
            if let Some(report) = crate::parse_rate_limit_value(&msg, "claude-cli") {
                out.push(HarnessEvent::RateLimit(report));
            }
        }

        // The engine goes on by itself.
        if parent.is_none()
            && (matches!(msg["type"].as_str(), Some("stream_event" | "assistant")) || msg["subtype"] == "init")
            && let Some(turn) = self.active_turn.as_mut()
        {
            turn.resting = false;
            self.grace = None;
        }

        match msg["type"].as_str() {
            Some("stream_event") => {
                let ev = &msg["event"];
                match ev["type"].as_str() {
                    Some("message_start") => {
                        if let Some(turn) = self.active_turn.as_mut() {
                            turn.streamed_text.remove(&parent_key);
                            turn.streamed_thinking.remove(&parent_key);
                            turn.anew |= parent.is_none();
                        }
                    }
                    Some("content_block_delta") => {
                        let delta = &ev["delta"];
                        let mut delta_events = Vec::new();
                        match delta["type"].as_str() {
                            Some("text_delta") => {
                                if let Some(text) = delta["text"].as_str().filter(|s| !s.is_empty()) {
                                    if let Some(turn) = self.active_turn.as_mut() {
                                        turn.streamed_text.insert(parent_key.clone());
                                    }
                                    // A second message of its own begins a new paragraph.
                                    let gap = parent.is_none() && self.active_turn.as_mut().is_some_and(|t| std::mem::take(&mut t.anew) & std::mem::replace(&mut t.wrote, true));
                                    delta_events.push(HarnessEvent::Text { text: if gap { format!("\n\n{text}") } else { text.to_string() } });
                                }
                            }
                            Some("thinking_delta") => {
                                if let Some(text) = delta["thinking"].as_str().filter(|s| !s.is_empty()) {
                                    if let Some(turn) = self.active_turn.as_mut() {
                                        turn.streamed_thinking.insert(parent_key.clone());
                                    }
                                    delta_events.push(HarnessEvent::Thought { text: text.to_string() });
                                }
                            }
                            _ => {}
                        }
                        out.extend(wrap_inside(parent, delta_events));
                    }
                    _ => {}
                }
            }
            Some("assistant") => {
                if parent.is_none()
                    && let Some(uuid) = msg["uuid"].as_str().filter(|s| !s.is_empty())
                    && let Some(turn) = self.active_turn.as_mut()
                {
                    turn.last_assistant_uuid = Some(uuid.to_string());
                }
                let (skip_text, skip_thought) = match self.active_turn.as_mut() {
                    Some(turn) => (
                        turn.streamed_text.remove(&parent_key),
                        turn.streamed_thinking.remove(&parent_key),
                    ),
                    None => (false, false),
                };
                let mut block_events = Vec::new();
                for ev in content_events(&msg["message"]["content"]) {
                    match &ev {
                        HarnessEvent::Text { .. } if skip_text => continue,
                        HarnessEvent::Thought { .. } if skip_thought => continue,
                        HarnessEvent::ToolCall { id, name, input } => {
                            if parent.is_none() && !id.is_empty()
                                && let Some(turn) = self.active_turn.as_mut()
                            {
                                turn.tools.insert(id.clone());
                                turn.wrote = false;
                            }
                            if let Some(steps) = self.tasks.on_tool_use(id, name, input) {
                                block_events.push(HarnessEvent::Steps(steps));
                            }
                        }
                        _ => {}
                    }
                    block_events.push(ev);
                }
                out.extend(wrap_inside(parent, block_events));
                if parent.is_none() {
                    let used = usage_tokens(&msg["message"]["usage"]);
                    if used > 0 {
                        self.last_used = Some(used);
                        let window = self.shared.lock().unwrap().context_window;
                        out.push(HarnessEvent::Context(ContextUse { used, window }));
                    }
                }
            }
            Some("user") => {
                let mut res_events = tool_results(&msg["message"]["content"]);
                let structured = msg.get("tool_use_result");
                if let Some(blocks) = msg["message"]["content"].as_array() {
                    for block in blocks.iter().filter(|b| b["type"] == "tool_result") {
                        if parent.is_none()
                            && let Some(id) = block["tool_use_id"].as_str()
                            && let Some(turn) = self.active_turn.as_mut()
                        {
                            turn.tools.remove(id);
                        }
                        if let Some(steps) = self.tasks.on_tool_result(block, structured) {
                            res_events.push(HarnessEvent::Steps(steps));
                        }
                    }
                }
                out.extend(wrap_inside(parent, res_events));
            }
            Some("system") => {
                self.note_agents(&msg);
                if msg["subtype"].as_str() == Some("compact_boundary") {
                    out.push(HarnessEvent::Compacted);
                }
            }
            Some("result") => {
                {
                    let mut shared = self.shared.lock().unwrap();
                    if let Some(window) = model_context_window(&msg, shared.model_used.as_deref()) {
                        shared.context_window = Some(window);
                    }
                }
                if let Some(reply) = self.active_compact.take() {
                    let s = summary(&msg);
                    if s.ok {
                        let _ = reply.send(Ok(()));
                    } else {
                        let err = msg["result"]
                            .as_str()
                            .or_else(|| msg["errors"].as_array().and_then(|a| a.first()).and_then(Value::as_str))
                            .unwrap_or("compaction failed");
                        let _ = reply.send(Err(anyhow::anyhow!("{err}")));
                    }
                    return;
                }
                let mut res_summary = summary(&msg);
                let total = res_summary.cost_usd;
                res_summary.cost_usd = total.zip(self.spent).map(|(all, before)| (all - before).max(0.0));
                self.spent = total.or(self.spent);
                let already_decided = self
                    .active_turn
                    .as_ref()
                    .map(|t| &t.decided_tool_use_ids);
                let mut skip_next_decision = false;
                for ev in denials(&msg) {
                    match &ev {
                        HarnessEvent::ToolCall { id, .. }
                            if already_decided.is_some_and(|set| set.contains(id)) =>
                        {
                            skip_next_decision = true;
                        }
                        HarnessEvent::PermissionDecided { .. } if skip_next_decision => {
                            skip_next_decision = false;
                        }
                        _ => {
                            skip_next_decision = false;
                            out.push(ev);
                        }
                    }
                }
                // The usage of a result is the sum of all its calls. The last call says how full the context is.
                let window = self.shared.lock().unwrap().context_window;
                if let Some(used) = self.last_used.filter(|_| window.is_some()) {
                    out.push(HarnessEvent::Context(ContextUse { used, window }));
                }
                let answers = msg["user_message_uuids"].as_array();
                self.names_messages |= answers.is_some();
                if let Some(turn) = self.active_turn.as_mut() {
                    for ev in out.drain(..) {
                        let _ = turn.events.send(ev).await;
                    }
                    turn.answered |= !self.names_messages || answers.is_some_and(|all| all.iter().any(|u| *u == *turn.uuid));
                    // Claude goes on by itself with a message that came as this answer ended, and when an agent in the
                    // background reports. All of it is one turn here.
                    let more = !turn.answered || (res_summary.ok && (!turn.pending_steers.is_empty() || !self.agents.is_empty()));
                    if !turn.interrupted && (more || (res_summary.ok && turn.reported)) {
                        turn.absorb_result(res_summary);
                        turn.resting = turn.answered && turn.pending_steers.is_empty();
                        turn.reported = false;
                        turn.touch_activity(None, self.open_gates);
                        if !more {
                            self.grace = Some(tokio::time::Instant::now() + GOES_ON_IN);
                        }
                        return;
                    }
                }
                self.end_turn(res_summary).await;
                return;
            }
            _ => {}
        }

        if !out.is_empty()
            && let Some(turn) = self.active_turn.as_mut()
        {
            turn.touch_activity(self.stall, self.open_gates);
            for ev in out {
                let _ = turn.events.send(ev).await;
            }
        }
    }

    fn handle_control_response(&mut self, msg: &Value) {
        let resp = &msg["response"];
        let Some(req_id) = resp["request_id"].as_str() else { return };
        if let Some(uuid) = self.withdrawn.remove(req_id) {
            if resp["response"]["cancelled"] == true
                && let Some(text) = self.active_turn.as_mut().and_then(|t| t.said.remove(&uuid))
            {
                self.unheard.push(text);
            }
            return;
        }
        let Some(reply) = self.pending_controls.remove(req_id) else { return };
        if resp["subtype"].as_str() == Some("success") {
            let _ = reply.send(Ok(resp["response"].clone()));
        } else {
            let err = resp["error"].as_str().unwrap_or("control request failed");
            let _ = reply.send(Err(anyhow::anyhow!("{err}")));
        }
    }

    async fn handle_control_request(&mut self, msg: &Value) {
        let Some(request_id) = msg["request_id"].as_str().map(str::to_string) else { return };
        let req = &msg["request"];
        if req["subtype"].as_str() != Some("can_use_tool") {
            // Said, or the engine would wait for good.
            let _ = self.io.write_line(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": request_id, "error": "not supported here" } }).to_string()).await;
            return;
        }
        let tool_name = req["tool_name"].as_str().unwrap_or("tool").to_string();
        let input = req["input"].clone();
        let tool_use_id = req["tool_use_id"].as_str().map(str::to_string);
        let gate = Arc::clone(&self.gate.lock().unwrap());
        let gate_tx = self.gate_tx.clone();
        let dict_name = self.dictionary_name.clone();

        if self.open_gates == 0
            && let Some(turn) = self.active_turn.as_mut()
        {
            turn.pause_timers();
        }
        self.open_gates += 1;

        tokio::spawn(async move {
            let tid_for_resp = tool_use_id.clone();
            let (allowed, response) = if tool_name == "AskUserQuestion" {
                let questions = parse_questions(&input);
                let resp = match gate.question(&questions).await {
                    Some(saids) => {
                        let mut updated = input.clone();
                        if let Some(obj) = updated.as_object_mut() {
                            obj.insert("answers".into(), answers_object(&saids));
                        } else {
                            updated = json!({
                                "questions": input["questions"],
                                "answers": answers_object(&saids),
                            });
                        }
                        let mut body = json!({ "behavior": "allow", "updatedInput": updated });
                        if let Some(id) = tool_use_id {
                            body["toolUseID"] = Value::String(id);
                        }
                        body
                    }
                    None => {
                        let mut body = json!({
                            "behavior": "deny",
                            "message": "No one is available to answer this question.",
                        });
                        if let Some(id) = tool_use_id {
                            body["toolUseID"] = Value::String(id);
                        }
                        body
                    }
                };
                (None, resp)
            } else {
                let perm_req = permission_request_from_tool(&tool_name, &input, dict_name.as_deref());
                let (decision, reason) = gate.answer(&perm_req).await;
                let (allowed_bool, mut body) = match decision {
                    Decision::Allow => (true, json!({ "behavior": "allow", "updatedInput": input })),
                    Decision::Deny => {
                        let message = reason
                            .map(|r| r.trim().to_string())
                            .filter(|r| !r.is_empty())
                            // Said as what it is, or the model takes it for an error of the program.
                            .map_or_else(|| "The user said no to this.".to_string(), |r| match r.as_str() {
                                crate::NO_BY_RULE => "This is outside what this conversation may touch by itself. The user was not asked. If you need it, use the tool run_as_me when you have it, or say so.".to_string(),
                                r => format!("The user said no to this and wrote to you: {r}"),
                            });
                        (false, json!({ "behavior": "deny", "message": message }))
                    }
                };
                if let Some(id) = tool_use_id {
                    body["toolUseID"] = Value::String(id);
                }
                (Some(allowed_bool), body)
            };
            let _ = gate_tx
                .send(GateResponse { request_id, tool: tool_name, tool_use_id: tid_for_resp, allowed, response })
                .await;
        });
    }

    async fn handle_eof(&mut self, base: &str) {
        let tail = self.io.stderr_tail().await;
        let full_err = match &tail {
            Some(t) => anyhow::anyhow!("{base}\n{t}"),
            None => anyhow::anyhow!("{base}"),
        };
        let reason = tail.unwrap_or_else(|| base.to_string());
        self.shared.lock().unwrap().mark_dead(reason);
        if let Some(turn) = self.active_turn.take() {
            self.io.set_in_turn(false);
            let _ = turn.reply.send(Err(full_err));
        }
        if let Some(reply) = self.active_compact.take() {
            let _ = reply.send(Err(anyhow::anyhow!("{base}")));
        }
        for (_, reply) in self.pending_controls.drain() {
            let _ = reply.send(Err(anyhow::anyhow!("{base}")));
        }
    }

    async fn handle_timeout(&mut self, is_stall: bool) {
        let err: anyhow::Error = if is_stall {
            crate::Stalled(self.stall.unwrap_or_default()).into()
        } else {
            let timeout = self.active_turn.as_ref().map_or(Duration::ZERO, |t| t.timeout);
            anyhow::anyhow!("claude timed out after {:?}", timeout)
        };
        self.shared.lock().unwrap().mark_dead(err.to_string());
        if let Some(turn) = self.active_turn.take() {
            self.io.set_in_turn(false);
            let _ = turn.reply.send(Err(err));
        }
        self.fail_pending("claude session timed out");
        if let Some(proc) = self.proc.take() {
            let _ = proc.release().await;
        }
    }

    fn fail_pending(&mut self, msg: &str) {
        if let Some(turn) = self.active_turn.take() {
            self.io.set_in_turn(false);
            let _ = turn.reply.send(Err(anyhow::anyhow!("{msg}")));
        }
        if let Some(reply) = self.active_compact.take() {
            let _ = reply.send(Err(anyhow::anyhow!("{msg}")));
        }
        for (_, reply) in self.pending_controls.drain() {
            let _ = reply.send(Err(anyhow::anyhow!("{msg}")));
        }
    }
}

async fn open_live_session(
    harness: ClaudeCode,
    task: &WorkerTask,
    gate: Arc<dyn PermissionGate>,
    resume: Option<&str>,
) -> anyhow::Result<KeptLiveSession> {
    let (resume_id, resume_at, fork) = match resume {
        Some(raw) => {
            let (id, mark) = split_fork_ref(raw);
            (Some(id), mark, mark.is_some())
        }
        None => (None, None, false),
    };
    let generated_id = if resume_id.is_none() { Some(next_uuid()) } else { None };
    let mut cmd = live_command(&harness, task, resume_id, resume_at, fork, generated_id.as_deref())?;
    let (proc, mut io) = crate::child::start(&mut cmd, true, task.hold.as_ref())
        .await
        .with_context(|| format!("failed to start `{}`", harness.binary))?;

    let init_id = next_request_id("init");
    let init_line = control_request_json(&init_id, "initialize", json!({ "hooks": {} }));
    if let Err(err) = io.write_line(&init_line).await {
        let full = io.with_stderr(format!("failed to send initialize: {err}")).await;
        drop(io);
        let _ = proc.release().await;
        return Err(full);
    }

    let init_timeout = task.timeout.min(Duration::from_secs(30)).max(Duration::from_secs(5));
    let mut initial_session_id = if fork {
        None
    } else {
        resume_id.map(str::to_string).or(generated_id)
    };
    let mut initial_model = None;
    let mut initial_limits = Value::Null;

    let init_resp = tokio::time::timeout(init_timeout, async {
        loop {
            let Some(line) = io.next_line().await? else {
                return Err(io.with_stderr("claude exited before initialize completed").await);
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if let Some(id) = msg["session_id"].as_str().filter(|s| !s.is_empty()) {
                initial_session_id = Some(id.to_string());
            }
            if let Some(m) = msg["model"].as_str().filter(|s| !s.is_empty()) {
                initial_model = Some(m.to_string());
            }
            if msg["type"].as_str() == Some("rate_limit_event") || msg.get("rate_limit_info").is_some() {
                initial_limits = msg.get("rate_limit_info").cloned().unwrap_or_else(|| msg.clone());
            }
            if msg["type"].as_str() == Some("control_response")
                && msg["response"]["request_id"].as_str() == Some(init_id.as_str())
            {
                if msg["response"]["subtype"].as_str() == Some("success") {
                    return Ok(msg["response"]["response"].clone());
                }
                let err = msg["response"]["error"].as_str().unwrap_or("initialize failed");
                return Err(anyhow::anyhow!("{err}"));
            }
        }
    })
    .await;

    let init_payload = match init_resp {
        Ok(Ok(payload)) => payload,
        Ok(Err(err)) => {
            drop(io);
            let _ = proc.release().await;
            return Err(err);
        }
        Err(_) => {
            drop(io);
            let _ = proc.release().await;
            bail!("claude initialize timed out after {:?}", init_timeout);
        }
    };

    let commands = parse_commands(&init_payload);
    let models = parse_models(&init_payload);
    let shared = Arc::new(Mutex::new(SharedState {
        closed: false,
        dead_reason: None,
        session_id: initial_session_id.clone(),
        model_used: initial_model.clone(),
        commands,
        models,
        limits: initial_limits,
        context_window: None,
        line: task.live.clone(),
        handle: None,
    }));

    let (cmd_tx, cmd_rx) = mpsc::channel(64);
    let (gate_tx, gate_rx) = mpsc::channel(64);
    let gate_slot = Arc::new(Mutex::new(gate));

    let handle: Arc<dyn Live> = Arc::new(ClaudeLiveHandle {
        cmd_tx: cmd_tx.clone(),
        shared: Arc::clone(&shared),
    });
    {
        let mut g = shared.lock().unwrap();
        g.handle = Some(Arc::clone(&handle));
    }
    if let Some(line) = &task.live {
        line.set(Some(handle));
    }

    let ctx = IoContext {
        io,
        proc: Some(proc),
        shared: Arc::clone(&shared),
        gate: Arc::clone(&gate_slot),
        dictionary_name: task.dictionary.as_ref().map(|d| d.name.clone()),
        requested_model: task.model.clone(),
        stall: task.stall,
        cmd_rx,
        gate_tx,
        gate_rx,
        pending_controls: HashMap::new(),
        active_turn: None,
        active_compact: None,
        open_gates: 0,
        tasks: TaskTracker::default(),
        agents: HashSet::new(),
        withdrawn: HashMap::new(),
        unheard: Vec::new(),
        names_messages: false,
        spent: resume.is_none().then_some(0.0),
        grace: None,
        last_used: None,
    };
    tokio::spawn(ctx.run());

    Ok(KeptLiveSession {
        inner: ClaudeLiveSession {
            cmd_tx,
            shared,
            gate: gate_slot,
            default_model: task.model.clone(),
            closed: false,
        },
        cached_session_id: initial_session_id,
        cached_model_used: initial_model,
    })
}

pub(super) async fn run_kept(
    harness: ClaudeCode,
    task: WorkerTask,
    gate: Arc<dyn PermissionGate>,
    events: mpsc::Sender<HarnessEvent>,
) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
    let empty_brief = task.brief.trim().is_empty();
    let prompt = task.framed_brief_for(&ClaudeCode::run_code_tool(&task));
    let mut session = match open_live_session(harness, &task, gate, None).await {
        Ok(s) => s,
        Err(err) => return (Err(err), None),
    };
    if let Some(id) = session.cached_session_id.clone() {
        let _ = events.send(HarnessEvent::SessionStarted { session_id: id }).await;
    }
    if empty_brief {
        return (Ok(RunSummary { ok: true, ..Default::default() }), Some(Box::new(session)));
    }
    let result = crate::Session::follow_up(&mut session, prompt, events, task.timeout).await;
    let alive = !session.inner.shared.lock().unwrap().closed;
    match result {
        Ok(summary) if alive => (Ok(summary), Some(Box::new(session))),
        Ok(summary) => (Ok(summary), None),
        Err(err) => (Err(err), None),
    }
}

pub(super) async fn resume_kept(
    harness: ClaudeCode,
    session_id: &str,
    prompt: String,
    task: WorkerTask,
    gate: Arc<dyn PermissionGate>,
    events: mpsc::Sender<HarnessEvent>,
) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
    let empty_prompt = prompt.trim().is_empty();
    let mut session = match open_live_session(harness, &task, gate, Some(session_id)).await {
        Ok(s) => s,
        Err(err) => return (Err(err), None),
    };
    if let Some(id) = session.cached_session_id.clone() {
        let _ = events.send(HarnessEvent::SessionStarted { session_id: id }).await;
    }
    if empty_prompt {
        return (Ok(RunSummary { ok: true, ..Default::default() }), Some(Box::new(session)));
    }
    let result = crate::Session::follow_up(&mut session, prompt, events, task.timeout).await;
    let alive = !session.inner.shared.lock().unwrap().closed;
    match result {
        Ok(summary) if alive => (Ok(summary), Some(Box::new(session))),
        Ok(summary) => (Ok(summary), None),
        Err(err) => (Err(err), None),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::Harness;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    const FAKE_CLAUDE_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os, select, time

args = sys.argv[1:]
def flag_val(name):
    if name in args:
        i = args.index(name)
        if i + 1 < len(args):
            return args[i + 1]
    return ""

resume_id = flag_val("--resume")
resume_at = flag_val("--resume-session-at")
fork_flag = "--fork-session" in args
session_arg = flag_val("--session-id")

if fork_flag and resume_id:
    session_id = f"forked-{resume_id}-{resume_at or 'head'}"
elif resume_id:
    session_id = resume_id
elif session_arg:
    session_id = session_arg
else:
    session_id = f"sess-{os.getpid()}"

turn_n = 0
context_tokens = 1200

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def handle_control(msg):
    req_id = msg.get("request_id", "")
    req = msg.get("request", {})
    sub = req.get("subtype", "")
    if sub == "initialize":
        emit({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": req_id,
                "response": {
                    "commands": [
                        {"name": "compact", "description": "Compact conversation", "argumentHint": "<note>", "builtin": True},
                        {"name": "review", "description": "Review code", "argumentHint": "", "source": "project"},
                    ],
                    "models": [
                        {"value": "default", "displayName": "Default", "description": "Default model", "supportedEffortLevels": ["low", "high"]},
                        {"value": "haiku", "displayName": "Haiku", "description": "Fast model", "supportedEffortLevels": ["low"]},
                    ],
                },
            },
        })
        return True
    if sub == "get_context_usage":
        emit({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": req_id,
                "response": {"totalTokens": context_tokens, "maxTokens": 200000},
            },
        })
        return True
    if sub == "interrupt":
        emit({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": req_id, "response": {}},
        })
        return "interrupt"
    emit({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": req_id, "error": f"unknown subtype {sub}"},
    })
    return True

def read_next_msg(timeout=None):
    if timeout is not None:
        r, _, _ = select.select([sys.stdin], [], [], timeout)
        if not r:
            return None
    line = sys.stdin.readline()
    if not line:
        return "EOF"
    try:
        return json.loads(line)
    except Exception:
        return {}

def wait_control_responses(expected_ids):
    got = {}
    while len(got) < len(expected_ids):
        msg = read_next_msg()
        if msg == "EOF":
            sys.exit(0)
        if msg.get("type") == "control_request":
            handle_control(msg)
        elif msg.get("type") == "control_response":
            resp = msg.get("response", {})
            rid = resp.get("request_id")
            if rid in expected_ids:
                got[rid] = resp.get("response", {})
    return got

while True:
    msg = read_next_msg()
    if msg == "EOF":
        break
    if not isinstance(msg, dict):
        continue
    mtype = msg.get("type")
    if mtype == "control_request":
        handle_control(msg)
        continue
    if mtype != "user":
        continue

    prompt = msg.get("message", {}).get("content", "")
    puuid = msg.get("uuid", "")
    turn_n += 1
    context_tokens += 250

    if prompt == "/compact":
        context_tokens = 400
        emit({"type": "system", "subtype": "compact_boundary", "session_id": session_id})
        emit({
            "type": "result", "subtype": "success", "is_error": False,
            "session_id": session_id, "num_turns": 1, "total_cost_usd": 0.0,
            "usage": {"input_tokens": 10, "output_tokens": 5},
        })
        continue

    if "DIE_MID_TURN" in prompt:
        sys.stderr.write("fatal mid-turn stderr line\n")
        sys.stderr.flush()
        sys.exit(1)

    if "APPROVAL_YES" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({
            "type": "control_request", "request_id": "perm-1",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "tu-1", "input": {"command": "echo ok"}},
        })
        res = wait_control_responses({"perm-1"})["perm-1"]
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": f"perm:{res.get('behavior')}"}], "usage": {"input_tokens": 10, "output_tokens": 5}},
        })
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 10, "output_tokens": 5},
        })
        continue

    if "APPROVAL_NO" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({
            "type": "control_request", "request_id": "perm-2",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "tu-2", "input": {"command": "rm -rf /"}},
        })
        res = wait_control_responses({"perm-2"})["perm-2"]
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": f"denied:{res.get('behavior')}:{res.get('message')}"}], "usage": {"input_tokens": 10, "output_tokens": 5}},
        })
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 10, "output_tokens": 5},
        })
        continue

    if "APPROVAL_TWO" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({
            "type": "control_request", "request_id": "perm-a",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "tu-a", "input": {"command": "cmd-a"}},
        })
        emit({
            "type": "control_request", "request_id": "perm-b",
            "request": {"subtype": "can_use_tool", "tool_name": "Edit", "tool_use_id": "tu-b", "input": {"file_path": "a.rs"}},
        })
        # Emit output while both gates are still open to prove stdout keeps being read.
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}-mid", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": "waiting-for-two"}]},
        })
        res = wait_control_responses({"perm-a", "perm-b"})
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": f"two:{res['perm-a'].get('behavior')},{res['perm-b'].get('behavior')}"}], "usage": {"input_tokens": 10, "output_tokens": 5}},
        })
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 10, "output_tokens": 5},
        })
        continue

    if "QUESTION" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({
            "type": "control_request", "request_id": "q-1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "tool_use_id": "tu-q",
                "input": {
                    "questions": [{
                        "header": "Color",
                        "question": "Pick a color?",
                        "multiSelect": False,
                        "options": [
                            {"label": "Red", "description": "Warm"},
                            {"label": "Blue", "description": "Cool"},
                        ],
                    }]
                },
            },
        })
        res = wait_control_responses({"q-1"})["q-1"]
        ans = res.get("updatedInput", {}).get("answers", {})
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": f"answered:{ans.get('Pick a color?', '')}"}], "usage": {"input_tokens": 10, "output_tokens": 5}},
        })
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 10, "output_tokens": 5},
        })
        continue

    if "SLOW_STEER" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({"type": "assistant", "uuid": f"mark-{turn_n}-a", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": "started"}]}})
        steered = ""
        suuid = ""
        while True:
            nxt = read_next_msg(timeout=5.0)
            if nxt is None or nxt == "EOF":
                break
            if nxt.get("type") == "control_request":
                handle_control(nxt)
            elif nxt.get("type") == "user":
                steered = nxt.get("message", {}).get("content", "")
                suuid = nxt.get("uuid", "")
                emit({"type": "user", "uuid": suuid, "session_id": session_id, "message": {"role": "user", "content": steered}})
                break
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {"model": "haiku", "content": [{"type": "text", "text": f"steered:{steered}"}], "usage": {"input_tokens": 12, "output_tokens": 6}},
        })
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "user_message_uuids": [puuid, suuid] if suuid else [puuid],
            "num_turns": 1, "total_cost_usd": 0.002, "usage": {"input_tokens": 12, "output_tokens": 6},
        })
        continue

    if "RACE_STEER" in prompt:
        # Simulate the race: announce started, wait briefly so the caller writes steer right
        # as result #1 is emitted without having read the steer yet; then read the steer and emit result #2.
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({"type": "assistant", "uuid": f"mark-{turn_n}-a", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": "race-ready"}]}})
        time.sleep(0.15)
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "user_message_uuids": [puuid],
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 5, "output_tokens": 2},
        })
        # Now the main loop picks up the queued steer as the next user message and emits result #2.
        continue

    if "BACKGROUND" in prompt:
        # As 2.1.358 does it: an answer, an agent that goes on, and another answer of its own that names no message.
        def answer(text, uuids, cost):
            emit({"type": "assistant", "uuid": f"mark-{text}", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": text}], "usage": {"input_tokens": 100, "output_tokens": 1}}})
            emit({"type": "result", "subtype": "success", "is_error": False, "session_id": session_id, "num_turns": 1, "total_cost_usd": cost, "user_message_uuids": uuids,
                "usage": {"input_tokens": 9999, "output_tokens": 1}, "modelUsage": {"helper": {"contextWindow": 7}, "haiku": {"contextWindow": 1000}}})
        emit({"type": "system", "subtype": "task_started", "task_id": "shell", "task_type": "local_bash", "is_backgrounded": True})
        emit({"type": "system", "subtype": "task_started", "task_id": "bg", "task_type": "local_agent", "is_backgrounded": True})
        answer("started", [puuid], 0.01)
        if "FOREVER" in prompt:
            continue
        time.sleep(0.2)
        emit({"type": "system", "subtype": "task_notification", "task_id": "bg", "status": "completed"})
        time.sleep(0.2)
        answer("reported", None, 0.03)
        continue

    if "QUEUED_AT_STOP" in prompt:
        emit({"type": "assistant", "uuid": "m", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": "working"}]}})
        waiting = []
        while True:
            m = read_next_msg()
            if m.get("type") == "user":
                waiting.append(m["uuid"])
                emit({"type": "assistant", "uuid": "m2", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": "queued"}]}})
                continue
            req = m.get("request", {})
            if req.get("subtype") == "cancel_async_message":
                gone = req["message_uuid"] in waiting
                emit({"type": "control_response", "response": {"subtype": "success", "request_id": m["request_id"], "response": {"cancelled": gone}}})
            elif req.get("subtype") == "interrupt":
                handle_control(m)
                emit({"type": "result", "subtype": "error_during_execution", "is_error": True, "session_id": session_id, "num_turns": 1, "user_message_uuids": [puuid]})
                break
        continue

    if "SLOW_INTERRUPT" in prompt:
        emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
        emit({"type": "assistant", "uuid": f"mark-{turn_n}-a", "session_id": session_id, "message": {"model": "haiku", "content": [{"type": "text", "text": "working"}]}})
        while True:
            nxt = read_next_msg(timeout=5.0)
            if nxt is None or nxt == "EOF":
                break
            if nxt.get("type") == "control_request":
                res = handle_control(nxt)
                if res == "interrupt":
                    break
        emit({
            "type": "result", "subtype": "interrupted", "is_error": False, "session_id": session_id,
            "num_turns": 1, "total_cost_usd": 0.001, "usage": {"input_tokens": 5, "output_tokens": 2},
        })
        continue

    if "RICH_EVENTS" in prompt:
        sys.stdout.write("not json at all\n")
        sys.stdout.flush()
        emit({"type": "unknown_future_event", "payload": 123})
        emit({"type": "rate_limit_event", "rate_limit_info": {"five_hour": {"used_percent": 42.0, "resets_at": "18:00"}}})
        emit({"type": "stream_event", "event": {"type": "message_start"}})
        emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "hmm"}}})
        emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "hel"}}})
        emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "lo"}}})
        emit({
            "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
            "message": {
                "model": "haiku",
                "content": [
                    {"type": "thinking", "thinking": "hmm"},
                    {"type": "text", "text": "hello"},
                    {"type": "tool_use", "id": "td-1", "name": "TodoWrite", "input": {"todos": [{"content": "Step A", "status": "completed"}, {"content": "Step B", "status": "in_progress"}]}},
                    {"type": "tool_use", "id": "tc-1", "name": "TaskCreate", "input": {"subject": "Build widget"}},
                ],
                "usage": {"input_tokens": 100, "output_tokens": 20},
            },
        })
        emit({
            "type": "user", "session_id": session_id,
            "tool_use_result": {"task": {"id": "1", "subject": "Build widget"}},
            "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tc-1", "content": "Task #1 created successfully: Build widget"}]},
        })
        emit({
            "type": "assistant", "uuid": "sub-1", "session_id": session_id, "parent_tool_use_id": "agent-7",
            "message": {"model": "haiku", "content": [{"type": "text", "text": "subagent-hi"}]},
        })
        emit({"type": "system", "subtype": "compact_boundary", "session_id": session_id})
        emit({
            "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
            "modelUsage": {"haiku": {"contextWindow": 200000}},
            "num_turns": 1, "total_cost_usd": 0.005, "usage": {"input_tokens": 100, "output_tokens": 20},
        })
        continue

    emit({"type": "user", "uuid": puuid, "session_id": session_id, "message": {"role": "user", "content": prompt}})
    emit({
        "type": "assistant", "uuid": f"mark-{turn_n}", "session_id": session_id,
        "message": {
            "model": "haiku",
            "content": [{"type": "text", "text": f"reply:{os.getpid()}:{turn_n}:{session_id}:{resume_at}:{int(fork_flag)}:{prompt}"}],
            "usage": {"input_tokens": 15, "output_tokens": 7},
        },
    })
    emit({
        "type": "result", "subtype": "success", "is_error": False, "session_id": session_id,
        "num_turns": 1, "total_cost_usd": 0.002, "usage": {"input_tokens": 15, "output_tokens": 7},
        "user_message_uuids": [puuid],
    })

    if "DIE_AFTER_TURN" in prompt:
        time.sleep(0.05)
        sys.stderr.write("idle crash stderr\n")
        sys.stderr.flush()
        sys.exit(1)
"#;

    fn make_fake_claude(name: &str) -> (PathBuf, ClaudeCode) {
        static COUNTER: AtomicUsize = AtomicUsize::new(1);
        let n = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tm-claude-live-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fake-claude");
        std::fs::write(&bin, FAKE_CLAUDE_PY).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, ClaudeCode { binary: bin.display().to_string(), sandbox: None })
    }

    fn live_task(cwd: &std::path::Path, brief: &str, line: Line) -> WorkerTask {
        WorkerTask {
            brief: brief.into(),
            cwd: cwd.to_path_buf(),
            model: Some("haiku".into()),
            effort: None,
            dictionary: None,
            timeout: Duration::from_secs(15),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: Some(PermissionMode::Supervised),
            native_search: false,
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: Some(line),
        }
    }

    type AnswerFn = Box<dyn Fn(&PermissionRequest) -> (Decision, Option<String>, Duration) + Send + Sync>;
    type QuestionFn = Box<dyn Fn(&[Question]) -> Option<Vec<Said>> + Send + Sync>;

    struct ScriptedGate {
        answer_fn: AnswerFn,
        question_fn: QuestionFn,
    }

    #[async_trait]
    impl PermissionGate for ScriptedGate {
        fn decide(&self, req: &PermissionRequest) -> Decision {
            (self.answer_fn)(req).0
        }

        async fn answer(&self, req: &PermissionRequest) -> (Decision, Option<String>) {
            let (d, reason, delay) = (self.answer_fn)(req);
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            (d, reason)
        }

        async fn question(&self, questions: &[Question]) -> Option<Vec<Said>> {
            (self.question_fn)(questions)
        }
    }

    fn allow_all_gate() -> Arc<dyn PermissionGate> {
        Arc::new(ScriptedGate {
            answer_fn: Box::new(|_| (Decision::Allow, None, Duration::ZERO)),
            question_fn: Box::new(|_| None),
        })
    }

    fn collect_text(events: &[HarnessEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn drain_events(rx: &mut mpsc::Receiver<HarnessEvent>) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    #[test]
    fn live_args_allow_bash_in_asking_modes_and_respect_read_only() {
        let harness = ClaudeCode {
            binary: "claude".into(),
            sandbox: Some(crate::sandbox::Sandbox { home: "/h".into(), state_dirs: vec!["/h/.claude".into()] }),
        };
        let after = |args: &[String], flag: &str| -> Vec<String> {
            let Some(at) = args.iter().position(|a| a == flag) else { return Vec::new() };
            args[at + 1..].iter().take_while(|a| !a.starts_with("--")).cloned().collect()
        };
        for (mode, expected_perm) in [
            (PermissionMode::Supervised, "default"),
            (PermissionMode::AutoEdits, "default"),
        ] {
            let mut t = live_task(std::path::Path::new("/w"), "hi", Line::default());
            t.shell = Some(crate::ShellScope::default());
            t.permission_mode = Some(mode);
            let args = live_args(&harness, &t, None, None, false, None);
            assert_eq!(after(&args, "--permission-mode"), [expected_perm]);
            assert!(!after(&args, "--disallowedTools").contains(&"Bash".to_string()));
            assert!(!after(&args, "--allowedTools").contains(&"Bash".to_string()));
        }
        let mut ro = live_task(std::path::Path::new("/w"), "hi", Line::default());
        ro.read_only = true;
        ro.shell = Some(crate::ShellScope::default());
        let args = live_args(&harness, &ro, None, None, false, None);
        // To plan it may look at the history: no rule gives it the shell, so what is not harmless asks the gate.
        assert!(!after(&args, "--disallowedTools").contains(&"Bash".to_string()) && after(&args, "--disallowedTools").contains(&"Write".to_string()));
        assert!(!after(&args, "--allowedTools").contains(&"Bash".to_string()));
        assert!(!args.contains(&"--strict-mcp-config".to_string()), "the person's own servers are there");
        ro.shell = None;
        assert!(after(&live_args(&harness, &ro, None, None, false, None), "--disallowedTools").contains(&"Bash".to_string()));
    }

    #[test]
    fn claude_hears_the_rules_of_agents_md_once() {
        let dir = std::env::temp_dir().join(format!("tm-agents-md-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(agents_md(&dir), None);
        std::fs::write(dir.join("AGENTS.md"), "Use tabs.").unwrap();
        assert!(agents_md(&dir).unwrap().ends_with("\n\nUse tabs."));
        std::fs::write(dir.join("CLAUDE.md"), "Be kind.").unwrap();
        assert!(agents_md(&dir).is_some());
        std::fs::write(dir.join("CLAUDE.md"), "@AGENTS.md").unwrap();
        assert_eq!(agents_md(&dir), None, "it is read from there");
        std::fs::remove_file(dir.join("CLAUDE.md")).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "x".repeat(RULES + 1)).unwrap();
        assert!(agents_md(&dir).unwrap().len() < 300);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn first_turn_follow_up_same_process_and_resume_by_id() {
        let (dir, harness) = make_fake_claude("turns");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(live_task(&dir, "alpha", line.clone()), allow_all_gate(), tx).await;
        let summary = res.unwrap();
        assert!(summary.ok);
        let mut sess = sess.expect("kept session");
        let sid = sess.session_id().expect("session id").to_string();
        let evs1 = drain_events(&mut rx);
        let t1 = collect_text(&evs1);
        assert!(t1.contains("alpha"), "t1={t1}");
        assert!(evs1.contains(&HarnessEvent::Mark("mark-1".into())), "evs1={evs1:?}");

        // Follow-up in the exact same process (same pid, turn 2).
        let (tx2, mut rx2) = mpsc::channel(64);
        let s2 = sess.follow_up("beta".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(s2.ok);
        let evs2 = drain_events(&mut rx2);
        let t2 = collect_text(&evs2);
        assert!(t2.contains(":2:") && t2.contains("beta"), "t2={t2}");
        assert!(evs2.contains(&HarnessEvent::Mark("mark-2".into())));
        let pid1 = t1.split(':').nth(1).unwrap();
        let pid2 = t2.split(':').nth(1).unwrap();
        assert_eq!(pid1, pid2, "follow-up must stay in the same process");

        // Detach and resume by id.
        let detached_id = sess.detach().expect("detached id");
        assert_eq!(detached_id, sid);
        assert!(line.get().is_none(), "detach clears line");

        let line2 = Line::default();
        let (tx3, mut rx3) = mpsc::channel(64);
        let (res3, sess3) = harness
            .resume_kept(&detached_id, "gamma".into(), live_task(&dir, "", line2.clone()), allow_all_gate(), tx3)
            .await;
        assert!(res3.unwrap().ok);
        let evs3 = drain_events(&mut rx3);
        let t3 = collect_text(&evs3);
        assert!(t3.contains(&detached_id) && t3.contains("gamma"), "t3={t3}");
        sess3.unwrap().close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_brief_and_empty_prompt_open_without_model_call_and_support_live_queries() {
        let (dir, harness) = make_fake_claude("empty-open");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(32);
        let (res, sess) = harness.run_kept(live_task(&dir, "   ", line.clone()), allow_all_gate(), tx).await;
        let s = res.unwrap();
        assert!(s.ok);
        assert_eq!(s.usage.total(), 0);
        let mut sess = sess.expect("kept session");
        let live = line.get().expect("handle in line");

        let offers = live.offers();
        assert!(offers.steer && offers.questions && offers.approvals && offers.compact && offers.fork);
        let cmds = live.commands().await.unwrap();
        assert_eq!(cmds.len(), 2);
        assert!(!cmds[0].skill && cmds[1].skill);
        let models = live.models().await.unwrap();
        assert_eq!(models.len(), 2);
        assert!(models[0].standard && !models[1].standard);
        let ctx = live.context().await.unwrap();
        assert_eq!(ctx, ContextUse { used: 1200, window: Some(200000) });
        assert_eq!(live.limits().await.unwrap(), Value::Null);
        live.compact().await.unwrap();
        assert_eq!(live.context().await.unwrap().used, 400);

        // No model turn ran yet.
        assert!(collect_text(&drain_events(&mut rx)).is_empty());

        // A turn after empty open works.
        let (tx2, mut rx2) = mpsc::channel(32);
        let s2 = sess.follow_up("hello".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(s2.ok && s2.usage.total() > 0);
        assert!(collect_text(&drain_events(&mut rx2)).contains("hello"));

        let sid = sess.detach().unwrap();

        // Empty prompt on resume_kept also opens without a model call.
        let line2 = Line::default();
        let (tx3, mut rx3) = mpsc::channel(32);
        let (res3, sess3) = harness
            .resume_kept(&sid, "".into(), live_task(&dir, "", line2.clone()), allow_all_gate(), tx3)
            .await;
        let s3 = res3.unwrap();
        assert!(s3.ok && s3.usage.total() == 0);
        assert!(collect_text(&drain_events(&mut rx3)).is_empty());
        let live2 = line2.get().expect("handle on resumed empty open");
        assert_eq!(live2.models().await.unwrap().len(), 2);

        sess3.unwrap().close().await;
        // After close, Live calls fail quickly.
        assert!(live2.models().await.is_err());
        assert!(live2.commands().await.is_err());
        assert!(live2.context().await.is_err());
        assert!(live2.compact().await.is_err());
        assert!(live2.steer("x".into()).await.is_err());
        assert!(live2.interrupt().await.is_err());
        assert!(live2.fork("mark-1").await.is_err());
        assert!(live2.limits().await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn approvals_yes_no_with_reason_two_at_once_and_question() {
        let (dir, harness) = make_fake_claude("approvals");
        let line = Line::default();
        let gate: Arc<dyn PermissionGate> = Arc::new(ScriptedGate {
            answer_fn: Box::new(|req| match req.command.as_deref() {
                Some("echo ok") => (Decision::Allow, None, Duration::ZERO),
                Some("rm -rf /") => (Decision::Deny, Some("too dangerous".into()), Duration::ZERO),
                Some("cmd-a") => (Decision::Allow, None, Duration::from_millis(120)),
                _ => (Decision::Deny, Some("no edit".into()), Duration::from_millis(60)),
            }),
            question_fn: Box::new(|qs| {
                assert_eq!(qs.len(), 1);
                assert_eq!(qs[0].title, "Color");
                assert_eq!(qs[0].choices.len(), 2);
                Some(vec![Said { id: qs[0].id.clone(), words: vec!["Blue".into()] }])
            }),
        });

        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(live_task(&dir, "APPROVAL_YES", line.clone()), gate, tx).await;
        assert!(res.unwrap().ok);
        let mut sess = sess.unwrap();
        let evs = drain_events(&mut rx);
        assert!(collect_text(&evs).contains("perm:allow"));
        assert!(evs.contains(&HarnessEvent::PermissionDecided { tool: "Bash".into(), allowed: true }));

        let (tx, mut rx) = mpsc::channel(64);
        let s = sess.follow_up("APPROVAL_NO".into(), tx, Duration::from_secs(10)).await.unwrap();
        assert!(s.ok && s.denied == 1);
        let evs = drain_events(&mut rx);
        assert!(collect_text(&evs).contains("denied:deny:The user said no to this and wrote to you: too dangerous"));
        assert!(evs.contains(&HarnessEvent::PermissionDecided { tool: "Bash".into(), allowed: false }));

        // Two requests open at once; also set a very short stall timeout to prove open gates pause timers.
        let (tx, mut rx) = mpsc::channel(64);
        let s = sess.follow_up("APPROVAL_TWO".into(), tx, Duration::from_secs(10)).await.unwrap();
        assert!(s.ok && s.denied == 1);
        let txt = collect_text(&drain_events(&mut rx));
        assert!(txt.contains("waiting-for-two") && txt.contains("two:allow,deny"), "txt={txt}");

        let (tx, mut rx) = mpsc::channel(64);
        let s = sess.follow_up("QUESTION".into(), tx, Duration::from_secs(10)).await.unwrap();
        assert!(s.ok);
        assert!(collect_text(&drain_events(&mut rx)).contains("answered:Blue"));

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn steer_mid_turn_steer_after_end_and_steer_result_race() {
        let (dir, harness) = make_fake_claude("steer");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let mut watch = line.watch();
        let run_handle = tokio::spawn({
            let (h, t) = (harness.clone(), live_task(&dir, "SLOW_STEER", line.clone()));
            async move { h.run_kept(t, allow_all_gate(), tx).await }
        });
        while watch.borrow().is_none() {
            watch.changed().await.unwrap();
        }
        let live = watch.borrow().clone().unwrap();
        // Wait for "started" text so we know the turn is active, then steer.
        let mut seen = Vec::new();
        while let Some(ev) = rx.recv().await {
            let hit = matches!(&ev, HarnessEvent::Text { text } if text == "started");
            seen.push(ev);
            if hit {
                break;
            }
        }
        // compact must fail while a turn is running.
        assert!(live.compact().await.is_err());
        live.steer("turn left".into()).await.unwrap();
        let (res, sess) = run_handle.await.unwrap();
        assert!(res.unwrap().ok);
        seen.extend(drain_events(&mut rx));
        assert!(collect_text(&seen).contains("steered:turn left"));
        let mut sess = sess.unwrap();

        // Steer after the turn has ended must fail.
        assert!(live.steer("too late".into()).await.is_err());

        // Steer vs result race: result #1 arrives before the steer is read, so the engine
        // carries on with the steer and emits result #2, and our turn covers both.
        let (tx2, mut rx2) = mpsc::channel(64);
        let follow = tokio::spawn(async move {
            let r = sess.follow_up("RACE_STEER".into(), tx2, Duration::from_secs(10)).await;
            (r, sess)
        });
        while let Some(ev) = rx2.recv().await {
            if matches!(&ev, HarnessEvent::Text { text } if text == "race-ready") {
                break;
            }
        }
        live.steer("caught-in-race".into()).await.unwrap();
        let (r, sess) = follow.await.unwrap();
        let s = r.unwrap();
        assert!(s.ok);
        let rest = collect_text(&drain_events(&mut rx2));
        assert!(rest.contains("caught-in-race"), "race steer must not vanish: {rest}");
        // Usage combined across both results (5+15 input, 2+7 output).
        assert_eq!(s.usage.input, 20);
        assert_eq!(s.usage.output, 9);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn interrupt_and_then_another_turn() {
        let (dir, harness) = make_fake_claude("interrupt");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let mut watch = line.watch();
        let run_handle = tokio::spawn({
            let (h, t) = (harness.clone(), live_task(&dir, "SLOW_INTERRUPT", line.clone()));
            async move { h.run_kept(t, allow_all_gate(), tx).await }
        });
        while watch.borrow().is_none() {
            watch.changed().await.unwrap();
        }
        let live = watch.borrow().clone().unwrap();
        while let Some(ev) = rx.recv().await {
            if matches!(&ev, HarnessEvent::Text { text } if text == "working") {
                break;
            }
        }
        live.interrupt().await.unwrap();
        let (res, sess) = run_handle.await.unwrap();
        let summary = res.unwrap();
        assert!(!summary.ok, "interrupted turn must report ok: false");
        let mut sess = sess.expect("session stays usable after interrupt");

        let (tx2, mut rx2) = mpsc::channel(64);
        let s2 = sess.follow_up("after-stop".into(), tx2, Duration::from_secs(10)).await.unwrap();
        assert!(s2.ok);
        assert!(collect_text(&drain_events(&mut rx2)).contains("after-stop"));

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_agent_in_the_background_is_a_part_of_the_turn() {
        let (dir, harness) = make_fake_claude("background");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(live_task(&dir, "BACKGROUND", line.clone()), allow_all_gate(), tx).await;
        let done = res.unwrap();
        assert!(done.ok);
        // The engine counts the whole session: 0.01, then 0.03.
        assert!((done.cost_usd.unwrap() - 0.03).abs() < 1e-9, "{done:?}");
        let evs = drain_events(&mut rx);
        assert!(matches!(evs[0], HarnessEvent::SessionStarted { .. }), "{evs:?}");
        assert!(collect_text(&evs).contains("startedreported"), "{evs:?}");
        let marks: Vec<_> = evs.iter().filter_map(|e| if let HarnessEvent::Mark(m) = e { Some(m.as_str()) } else { None }).collect();
        assert_eq!(marks, ["mark-reported"]);
        // How full it is comes from the last call and the model that answers, not from the sum of all.
        let last = evs.iter().rev().find_map(|e| if let HarnessEvent::Context(c) = e { Some(c.clone()) } else { None });
        assert_eq!(last, Some(ContextUse { used: 101, window: Some(1000) }));

        // Stopped while only the agent works: no answer comes, and the turn ends all the same.
        let mut sess = sess.unwrap();
        let (tx, mut rx) = mpsc::channel(64);
        let turn = tokio::spawn(async move { (sess.follow_up("BACKGROUND FOREVER".into(), tx, Duration::from_secs(20)).await, sess) });
        while !matches!(rx.recv().await, Some(HarnessEvent::Text { text }) if text == "started") {}
        tokio::time::sleep(Duration::from_millis(200)).await;
        line.get().unwrap().interrupt().await.unwrap();
        let (res, sess) = tokio::time::timeout(Duration::from_secs(5), turn).await.unwrap().unwrap();
        assert!(!res.unwrap().ok);
        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn what_was_said_just_before_a_stop_comes_with_the_next_message() {
        let (dir, harness) = make_fake_claude("queued");
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(64);
        let mut sess = harness.run_kept(live_task(&dir, "", line.clone()), allow_all_gate(), tx).await.1.unwrap();
        let live = line.get().unwrap();
        let (tx, mut rx) = mpsc::channel(64);
        let turn = tokio::spawn(async move { (sess.follow_up("QUEUED_AT_STOP".into(), tx, Duration::from_secs(20)).await, sess) });
        while !matches!(rx.recv().await, Some(HarnessEvent::Text { text }) if text == "working") {}
        live.steer("use tabs".into()).await.unwrap();
        while !matches!(rx.recv().await, Some(HarnessEvent::Text { text }) if text == "queued") {}
        live.interrupt().await.unwrap();
        let (res, mut sess) = turn.await.unwrap();
        assert!(!res.unwrap().ok);
        for (text, heard) in [("/first", false), ("go on", true), ("again", false)] {
            let (tx, mut rx) = mpsc::channel(64);
            assert!(sess.follow_up(text.into(), tx, Duration::from_secs(10)).await.unwrap().ok);
            let said = collect_text(&drain_events(&mut rx));
            assert_eq!(said.contains("use tabs"), heard, "{text}: {said}");
        }
        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fork_at_mark_works_even_after_restart() {
        let (dir, harness) = make_fake_claude("fork");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(live_task(&dir, "first", line.clone()), allow_all_gate(), tx).await;
        assert!(res.unwrap().ok);
        let sess = sess.unwrap();
        let evs = drain_events(&mut rx);
        let mark = evs
            .iter()
            .find_map(|e| match e {
                HarnessEvent::Mark(m) => Some(m.clone()),
                _ => None,
            })
            .expect("mark emitted");
        let sid = sess.detach().unwrap();

        // Restart the session by id with empty prompt, then fork at the earlier mark.
        let line2 = Line::default();
        let (tx2, _rx2) = mpsc::channel(32);
        let (_, sess2) = harness
            .resume_kept(&sid, "".into(), live_task(&dir, "", line2.clone()), allow_all_gate(), tx2)
            .await;
        let live2 = line2.get().unwrap();
        let forked_id = live2.fork(&mark).await.unwrap();
        assert_ne!(forked_id, sid);
        sess2.unwrap().close().await;

        let line3 = Line::default();
        let (tx3, mut rx3) = mpsc::channel(64);
        let (res3, sess3) = harness
            .resume_kept(&forked_id, "branch".into(), live_task(&dir, "", line3.clone()), allow_all_gate(), tx3)
            .await;
        assert!(res3.unwrap().ok);
        let evs3 = drain_events(&mut rx3);
        let txt3 = collect_text(&evs3);
        assert!(txt3.contains(&format!("forked-{sid}-{mark}:{mark}:1:branch")), "txt3={txt3}");
        sess3.unwrap().close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn death_mid_turn_has_stderr_and_death_between_turns_gives_warm_session_dead() {
        let (dir, harness) = make_fake_claude("death");
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(32);
        let (res, sess) = harness.run_kept(live_task(&dir, "DIE_MID_TURN", line.clone()), allow_all_gate(), tx).await;
        assert!(sess.is_none());
        let err = res.unwrap_err().to_string();
        assert!(err.contains("fatal mid-turn stderr line"), "err={err}");
        assert!(line.get().is_none());

        let line2 = Line::default();
        let (tx2, _rx2) = mpsc::channel(32);
        let (res2, sess2) = harness.run_kept(live_task(&dir, "DIE_AFTER_TURN", line2.clone()), allow_all_gate(), tx2).await;
        assert!(res2.unwrap().ok);
        let mut sess2 = sess2.unwrap();
        tokio::time::sleep(Duration::from_millis(180)).await;
        let (tx3, _rx3) = mpsc::channel(32);
        let err = sess2.follow_up("next".into(), tx3, Duration::from_secs(5)).await.unwrap_err();
        let dead = err.downcast_ref::<crate::WarmSessionDead>().expect("expected WarmSessionDead");
        assert!(dead.reason.contains("idle crash stderr"), "reason={}", dead.reason);
        assert!(line2.get().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn translates_steps_inside_context_compacted_rate_limits_and_skips_garbage() {
        let (dir, harness) = make_fake_claude("rich");
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(live_task(&dir, "RICH_EVENTS", line.clone()), allow_all_gate(), tx).await;
        assert!(res.unwrap().ok);
        let live = line.get().unwrap();
        let limits = live.limits().await.unwrap();
        assert_eq!(limits["five_hour"]["used_percent"], 42.0);
        let evs = drain_events(&mut rx);
        // Streamed deltas must not be duplicated by the final assistant message.
        assert_eq!(collect_text(&evs), "hello");
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Thought { text } if text == "hmm")));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Steps(s) if s.len() == 2 && s[0].state == StepState::Done && s[1].state == StepState::Doing)));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Steps(s) if s.len() == 1 && s[0].text == "Build widget")));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Inside { under, event } if under == "agent-7" && matches!(**event, HarnessEvent::Text { ref text } if text == "subagent-hi"))));
        assert!(evs.contains(&HarnessEvent::Compacted));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Context(c) if c.used == 120 && c.window == Some(200000))));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::RateLimit(r) if r.window_5h_pct == Some(42.0))));

        // Replacing the line with another handle prevents our close from clobbering it.
        struct DummyLive;
        #[async_trait]
        impl Live for DummyLive {
            fn offers(&self) -> Offers { Offers::default() }
            async fn steer(&self, _: String) -> anyhow::Result<()> { bail!("no") }
            async fn interrupt(&self) -> anyhow::Result<()> { bail!("no") }
            async fn compact(&self) -> anyhow::Result<()> { bail!("no") }
            async fn context(&self) -> anyhow::Result<ContextUse> { bail!("no") }
            async fn commands(&self) -> anyhow::Result<Vec<LiveCommand>> { bail!("no") }
            async fn models(&self) -> anyhow::Result<Vec<Model>> { bail!("no") }
            async fn fork(&self, _: &str) -> anyhow::Result<String> { bail!("no") }
            async fn limits(&self) -> anyhow::Result<Value> { bail!("no") }
        }
        let other: Arc<dyn Live> = Arc::new(DummyLive);
        line.set(Some(Arc::clone(&other)));
        sess.unwrap().close().await;
        assert!(Arc::ptr_eq(&line.get().unwrap(), &other));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Real Claude Code integration tests (run ONCE each with `--ignored --nocapture`) ----

    fn real_claude_task(cwd: &std::path::Path, brief: &str, line: Line) -> WorkerTask {
        WorkerTask {
            brief: brief.into(),
            cwd: cwd.to_path_buf(),
            model: Some("haiku".into()),
            effort: None,
            dictionary: None,
            timeout: Duration::from_secs(60),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: Some(crate::ShellScope::default()),
            permission_mode: Some(PermissionMode::Supervised),
            native_search: false,
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: Some(line),
        }
    }

    #[tokio::test]
    #[ignore]
    async fn real_claude_empty_open_metadata_and_turns() {
        let dir = std::env::temp_dir().join(format!("tm-real-claude-1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let harness = ClaudeCode { binary: "claude".into(), sandbox: None };
        let line = Line::default();
        let (tx, _rx) = mpsc::channel(64);
        let (res, sess) = harness.run_kept(real_claude_task(&dir, "", line.clone()), allow_all_gate(), tx).await;
        let s = res.unwrap();
        println!("EMPTY_OPEN summary={s:?}");
        assert!(s.ok && s.usage.total() == 0);
        let mut sess = sess.unwrap();
        let live = line.get().unwrap();
        let models = live.models().await.unwrap();
        let cmds = live.commands().await.unwrap();
        let ctx = live.context().await.unwrap();
        println!("MODELS count={} first={:?}", models.len(), models.first());
        println!("COMMANDS count={} sample={:?}", cmds.len(), cmds.iter().take(3).collect::<Vec<_>>());
        println!("CONTEXT={ctx:?}");
        assert!(!models.is_empty());
        assert!(!cmds.is_empty());
        assert!(ctx.used > 0);

        let (tx1, mut rx1) = mpsc::channel(128);
        let s1 = sess.follow_up("Reply with only the word: ALPHA".into(), tx1, Duration::from_secs(60)).await.unwrap();
        let evs1 = drain_events(&mut rx1);
        println!("TURN1 summary={s1:?} text={:?} marks={:?}", collect_text(&evs1), evs1.iter().filter(|e| matches!(e, HarnessEvent::Mark(_))).collect::<Vec<_>>());
        assert!(s1.ok);
        assert!(evs1.iter().any(|e| matches!(e, HarnessEvent::Mark(_))));

        let (tx2, mut rx2) = mpsc::channel(128);
        let s2 = sess.follow_up("Reply with only the word: BETA".into(), tx2, Duration::from_secs(60)).await.unwrap();
        let evs2 = drain_events(&mut rx2);
        println!("TURN2 summary={s2:?} text={:?}", collect_text(&evs2));
        assert!(s2.ok);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_claude_approval_and_interrupt() {
        let dir = std::env::temp_dir().join(format!("tm-real-claude-2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let harness = ClaudeCode::default();
        let line = Line::default();
        let asked = Arc::new(AtomicUsize::new(0));
        let asked_c = Arc::clone(&asked);
        let gate: Arc<dyn PermissionGate> = Arc::new(ScriptedGate {
            answer_fn: Box::new(move |req| {
                asked_c.fetch_add(1, AtomicOrdering::Relaxed);
                println!("GATE_ASK tool={} kind={:?} paths={:?} cmd={:?}", req.tool, req.kind, req.paths, req.command);
                (Decision::Deny, Some("blocked by test policy".into()), Duration::ZERO)
            }),
            question_fn: Box::new(|_| None),
        });
        let prompt = if harness.sandbox.is_some() {
            "Run the bash command `touch probe.txt` now."
        } else {
            "Use the Write tool to create note.txt containing hello."
        };
        let (tx, mut rx) = mpsc::channel(128);
        let (res, sess) = harness
            .run_kept(real_claude_task(&dir, prompt, line.clone()), gate, tx)
            .await;
        let s = res.unwrap();
        let evs = drain_events(&mut rx);
        println!("APPROVAL summary={s:?} asked={} text={:?}", asked.load(AtomicOrdering::Relaxed), collect_text(&evs));
        assert!(asked.load(AtomicOrdering::Relaxed) >= 1, "expected can_use_tool prompt");
        let mut sess = sess.unwrap();
        let live = line.get().unwrap();

        // Interrupt a turn and then run a follow-up on the same session.
        let (tx2, mut rx2) = mpsc::channel(256);
        let mut sess_task = tokio::spawn(async move {
            let r = sess
                .follow_up("Count from 1 to 100, one number per line, no skipping.".into(), tx2, Duration::from_secs(60))
                .await;
            (r, sess)
        });
        tokio::select! {
            _ = async {
                while let Some(ev) = rx2.recv().await {
                    if matches!(ev, HarnessEvent::Text { .. }) {
                        break;
                    }
                }
            } => {}
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }
        let int_res = live.interrupt().await;
        println!("INTERRUPT_CALL={int_res:?}");
        let (r2, mut sess) = (&mut sess_task).await.unwrap();
        println!("AFTER_INTERRUPT turn_res={r2:?}");

        let (tx3, mut rx3) = mpsc::channel(128);
        let s3 = sess.follow_up("Reply with only: RESUMED".into(), tx3, Duration::from_secs(60)).await.unwrap();
        let evs3 = drain_events(&mut rx3);
        println!("POST_INTERRUPT_FOLLOWUP summary={s3:?} text={:?}", collect_text(&evs3));
        assert!(s3.ok);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_claude_agent_in_the_background() {
        let dir = std::env::temp_dir().join(format!("tm-real-claude-bg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(512);
        let ask = "Use the Agent tool once, general-purpose, run_in_background true, with the prompt: `Think for a moment, then answer PEAR.` Say that it is running, and when it reports, say its word in lower case.";
        let (res, sess) = ClaudeCode::default().run_kept(real_claude_task(&dir, ask, line.clone()), allow_all_gate(), tx).await;
        let evs = drain_events(&mut rx);
        println!("BACKGROUND {res:?} {:?}", collect_text(&evs));
        println!("CONTEXT {:?}", evs.iter().filter(|e| matches!(e, HarnessEvent::Context(_))).collect::<Vec<_>>());
        assert!(res.unwrap().ok && collect_text(&evs).contains("pear"));
        sess.unwrap().close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_claude_steer() {
        let dir = std::env::temp_dir().join(format!("tm-real-claude-4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let harness = ClaudeCode { binary: "claude".into(), sandbox: None };
        let line = Line::default();
        let (tx, mut rx) = mpsc::channel(256);
        let mut watch = line.watch();
        let run_handle = tokio::spawn({
            let (h, t) = (harness.clone(), real_claude_task(&dir, "Count from 1 to 60, one number per line.", line.clone()));
            async move { h.run_kept(t, allow_all_gate(), tx).await }
        });
        while watch.borrow().is_none() {
            watch.changed().await.unwrap();
        }
        let live = watch.borrow().clone().unwrap();
        let mut seen = Vec::new();
        tokio::select! {
            _ = async {
                while let Some(ev) = rx.recv().await {
                    let is_text = matches!(ev, HarnessEvent::Text { .. });
                    seen.push(ev);
                    if is_text {
                        break;
                    }
                }
            } => {}
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }
        let steer_res = live.steer("Stop counting now and reply with STEERED_OK.".into()).await;
        println!("STEER_CALL={steer_res:?}");
        let (res, sess) = run_handle.await.unwrap();
        let s = res.unwrap();
        seen.extend(drain_events(&mut rx));
        println!("STEER_TURN summary={s:?} text={:?}", collect_text(&seen));
        assert!(s.ok);
        if let Some(sess) = sess {
            sess.close().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn real_claude_compact_and_fork() {
        let dir = std::env::temp_dir().join(format!("tm-real-claude-3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let harness = ClaudeCode { binary: "claude".into(), sandbox: None };
        let line = Line::default();
        let (tx1, mut rx1) = mpsc::channel(128);
        let (res1, sess) = harness
            .run_kept(
                real_claude_task(&dir, "Remember the secret word: MANGO. Reply only OK.", line.clone()),
                allow_all_gate(),
                tx1,
            )
            .await;
        assert!(res1.unwrap().ok);
        let mut sess = sess.unwrap();
        let evs1 = drain_events(&mut rx1);
        let mark1 = evs1
            .iter()
            .find_map(|e| match e {
                HarnessEvent::Mark(m) => Some(m.clone()),
                _ => None,
            })
            .expect("mark1");
        println!("MARK1={mark1}");

        let (tx2, mut rx2) = mpsc::channel(128);
        let s2 = sess
            .follow_up("Now forget MANGO and remember the secret word: PLUM. Reply only OK.".into(), tx2, Duration::from_secs(60))
            .await
            .unwrap();
        assert!(s2.ok);
        let _ = drain_events(&mut rx2);

        let live = line.get().unwrap();
        let compact_res = live.compact().await;
        println!("COMPACT={compact_res:?}");

        let forked_id = live.fork(&mark1).await.unwrap();
        println!("FORKED_ID={forked_id}");
        sess.close().await;

        let line2 = Line::default();
        let (tx3, mut rx3) = mpsc::channel(128);
        let (res3, sess3) = harness
            .resume_kept(
                &forked_id,
                "What secret word did I ask you to remember? Reply with one word only.".into(),
                real_claude_task(&dir, "", line2.clone()),
                allow_all_gate(),
                tx3,
            )
            .await;
        let s3 = res3.unwrap();
        let evs3 = drain_events(&mut rx3);
        let txt3 = collect_text(&evs3);
        println!("FORK_TURN summary={s3:?} text={txt3:?} new_sid={:?}", sess3.as_ref().and_then(|s| s.session_id()));
        assert!(s3.ok);
        assert!(txt3.to_ascii_uppercase().contains("MANGO"), "expected MANGO from forked session, got: {txt3}");

        sess3.unwrap().close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
