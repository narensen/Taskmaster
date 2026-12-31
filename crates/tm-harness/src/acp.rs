//! Agent Client Protocol adapter, used for Antigravity, Grok Build and Opencode.
//!
//! ACP is JSON-RPC over the agent's stdio. The session is created with its working
//! directory and MCP servers, so nothing is written to the user's global configuration.
//! The agent sends `session/request_permission` before shell commands and MCP calls; each
//! one is answered by the [`PermissionGate`]. File access is confined by the [`Sandbox`].

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::gate::{Decision, PermissionGate, PermissionRequest, ToolKind};
use crate::sandbox::{Sandbox, resolve_binary};
use crate::{Harness, HarnessEvent, RunSummary, Stalled, Usage, WorkerTask};

#[path = "acp_live.rs"]
mod acp_live;

/// Client-side ACP capabilities Taskmaster can broker on behalf of an ACP agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcpClientCaps {
    /// Handle incoming `fs/read_text_file` and `fs/write_text_file` calls through `PermissionGate`.
    pub fs: bool,
    /// Handle incoming `terminal/{create,output,wait_for_exit,kill,release}` calls through `PermissionGate`.
    pub terminal: bool,
}

#[derive(Clone)]
pub struct AcpHarness {
    pub id: &'static str,
    pub binary: String,
    pub args: Vec<String>,
    /// Required for agents that touch files without asking. `None` runs the agent unconfined.
    pub sandbox: Option<Sandbox>,
    /// How this harness names an MCP server's tools, with `{server}` for the server name.
    /// A tool whose name starts with this, for the Dictionary server, is a Dictionary call.
    pub mcp_tool_prefix: &'static str,
    /// The flag that sets reasoning effort, inserted after the first argument. `None` ignores effort.
    pub effort_flag: Option<&'static str>,
    /// Optional client-side ACP capability brokering (`fs/*`, `terminal/*`).
    pub client_caps: AcpClientCaps,
    /// Optional extra environment variables passed to the spawned ACP binary.
    pub env: Vec<(String, String)>,
}

impl AcpHarness {
    pub fn antigravity() -> anyhow::Result<Self> {
        Ok(AcpHarness {
            id: "antigravity",
            binary: "agy".into(),
            args: vec!["acp".into()],
            sandbox: Some(Sandbox::antigravity()?),
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            client_caps: AcpClientCaps::default(),
            env: Vec::new(),
        })
    }

    /// Grok Build (`grok agent stdio`).
    pub fn grok() -> anyhow::Result<Self> {
        Ok(AcpHarness {
            id: "grok-build",
            binary: "grok".into(),
            args: vec!["agent".into(), "stdio".into()],
            sandbox: Some(Sandbox::grok()?),
            mcp_tool_prefix: "{server}__",
            // `grok agent --reasoning-effort low stdio`
            effort_flag: Some("--reasoning-effort"),
            client_caps: AcpClientCaps::default(),
            env: Vec::new(),
        })
    }

    /// Opencode (`opencode acp`). It does not ask before file edits, so the sandbox is what
    /// confines it, as with Antigravity. Its model is a session option, not `set_model`.
    pub fn opencode() -> anyhow::Result<Self> {
        Ok(AcpHarness {
            id: "opencode",
            binary: "opencode".into(),
            args: vec!["acp".into()],
            sandbox: Some(Sandbox::opencode()?),
            mcp_tool_prefix: "{server}_",
            effort_flag: None,
            client_caps: AcpClientCaps::default(),
            env: Vec::new(),
        })
    }

    /// Enable or disable ACP client `fs/*` and `terminal/*` capability brokering.
    pub fn with_client_capabilities(mut self, fs: bool, terminal: bool) -> Self {
        self.client_caps = AcpClientCaps { fs, terminal };
        self
    }

    /// The agent's arguments, with the effort flag after the subcommand when one is asked for.
    fn args_for(&self, task: &WorkerTask) -> Vec<String> {
        let mut args = self.args.clone();
        if let (Some(flag), Some(effort)) = (self.effort_flag, &task.effort) {
            let at = args.len().min(1);
            args.splice(at..at, [flag.to_string(), effort.clone()]);
        }
        if self.id == "grok-build" && matches!(task.permission_mode, Some(crate::PermissionMode::Supervised | crate::PermissionMode::AutoEdits)) {
            // Whatever is saved as the person's usual mode, here they want to be asked.
            args.splice(0..0, ["--permission-mode".to_string(), "default".to_string()]);
        }
        args
    }

    fn command(&self, task: &WorkerTask) -> anyhow::Result<Command> {
        let args = self.args_for(task);
        let binary = resolve_binary(&self.binary)?;
        let Some(sandbox) = &self.sandbox else {
            let mut cmd = Command::new(binary);
            cmd.args(&args).current_dir(&task.cwd);
            for (k, v) in &self.env {
                cmd.env(k, v);
            }
            return Ok(cmd);
        };
        // When Code Mode is active with the daemon's MCP server attached, writes and shell
        // commands go through `run_code` (which has its own sandboxed worktree access), so the
        // agent's own sandbox stays read-only even for harnesses that edit without asking.
        //
        // Note on tool lists: unlike Claude Code (`--disallowedTools`), ACP servers (`agy acp`,
        // `grok agent stdio`, `opencode acp`) expose no CLI flag to remove built-in native tools
        // from their schema list, and `agy acp` auto-approves in-worktree `read_file`/`edit_file`
        // without sending `session/request_permission`. Keeping the mount read-only guarantees
        // native writes fail with `EROFS`/`EPERM`, which `Session::incoming` converts into a
        // `(use run_code)` refusal to redirect the worker back to `run_code`.
        let enforce_code_mode = task.code_mode && !task.read_only && task.dictionary.is_some();
        let read_only = task.read_only || enforce_code_mode;
        let shell = (!enforce_code_mode).then_some(task.shell.as_ref()).flatten();
        if crate::sandbox::bwrap_usable() {
            let mut cmd = Command::new("bwrap");
            cmd.args(sandbox.bwrap_args_with(&binary, &args, &task.cwd, read_only, shell));
            Ok(cmd)
        } else if crate::sandbox::seatbelt_usable() {
            let mut cmd = Command::new("sandbox-exec");
            cmd.args(sandbox.seatbelt_args_with(&binary, &args, &task.cwd, read_only, shell))
                .current_dir(&task.cwd);
            if let Some(shell) = shell {
                for name in crate::sandbox::LEAKY_VARS {
                    cmd.env_remove(name);
                }
                cmd.env("PATH", crate::sandbox::clean_path());
                for (key, value) in &shell.env {
                    cmd.env(key, value);
                }
            }
            Ok(cmd)
        } else {
            // Host has neither bubblewrap nor macOS Seatbelt (e.g. restricted container or Windows):
            // launch the binary directly in the worktree instead of hard-failing on missing `bwrap`.
            let mut cmd = Command::new(binary);
            cmd.args(&args).current_dir(&task.cwd);
            Ok(cmd)
        }
    }
}

#[async_trait]
impl Harness for AcpHarness {
    fn id(&self) -> &'static str {
        self.id
    }

    fn sandboxed_shell(&self) -> bool {
        self.sandbox.is_some() && crate::sandbox::sandbox_usable()
    }

    fn has_live(&self) -> bool {
        true
    }

    fn unboxed(&self) -> Option<Arc<dyn Harness>> {
        Some(Arc::new(AcpHarness { sandbox: None, ..self.clone() }))
    }

    async fn run(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary> {
        let (result, kept) = self.start(task, gate, events, false, None).await;
        debug_assert!(kept.is_none());
        result
    }

    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
        self.start(task, gate, events, true, None).await
    }

    async fn resume_kept(
        &self,
        session_id: &str,
        prompt: String,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
        self.start(task, gate, events, true, Some((session_id.to_string(), prompt))).await
    }

    async fn reattach(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
        attached: crate::child::Attached,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
        let rebuilt = Rebuilt::from(&attached.history);
        let crate::child::Attached { io, proc, keep, .. } = attached;
        let mut session = self.session(&task, io, gate, events);
        session.next_id = rebuilt.next_id;
        session.id = rebuilt.session.clone();
        session.model_used = rebuilt.model_used.or_else(|| task.model.clone());
        session.cost = rebuilt.cost;
        session.tools = rebuilt.tools.clone();
        session.denied = rebuilt.denied;
        session.requests = rebuilt.requests;
        session.saw_tool_finish = rebuilt.saw_tool_finish;
        if let (Some(live), Some(id)) = (session.live.as_ref(), session.id.clone()) {
            live.state.publish(id);
        }
        let is_live = session.live.is_some();
        let timeout = task.timeout;
        if is_live {
            session.turn_budget = Some(timeout);
            session.turn_timeout_orig = timeout;
        }
        let result = if is_live {
            let Some(prompt) = rebuilt.prompt else {
                let res = match &rebuilt.answered {
                    Some(result) => Ok(session.summary(result, rebuilt.cost_before)),
                    None => Err(anyhow!("the held agent is not inside a turn")),
                };
                return self.finish(session, proc, task, res, keep).await;
            };
            if let Some(live) = session.live.as_ref() {
                live.state.set_in_turn(true);
            }
            let turn_res = async {
                for msg in rebuilt.asked.clone() {
                    session.incoming(msg).await?;
                }
                let result = session.wait(prompt, "session/prompt").await?;
                Ok(session.summary(&result, rebuilt.cost_before))
            }
            .await;
            if let Some(live) = session.live.as_mut() {
                live.state.set_in_turn(false);
                live.drain_actions_as_idle();
            }
            turn_res
        } else {
            let turn = async {
                let Some(prompt) = rebuilt.prompt else {
                    // The turn ended before this daemon took over: its reply is in the log.
                    return match &rebuilt.answered {
                        Some(result) => Ok(session.summary(result, rebuilt.cost_before)),
                        None => Err(anyhow!("the held agent is not inside a turn")),
                    };
                };
                // What the agent asked that the last daemon never answered is asked again now.
                for msg in rebuilt.asked.clone() {
                    session.incoming(msg).await?;
                }
                let result = session.wait(prompt, "session/prompt").await?;
                Ok(session.summary(&result, rebuilt.cost_before))
            };
            match tokio::time::timeout(timeout, turn).await {
                Ok(result) => result,
                Err(_) => Err(anyhow!("{} timed out after {timeout:?}", self.id)),
            }
        };
        self.finish(session, proc, task, result, keep).await
    }
}

impl AcpHarness {
    /// Start the agent and run the first turn. With `keep`, a turn that finished leaves the
    /// agent running with its session open, for follow-up turns.
    async fn start(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
        keep: bool,
        resume: Option<(String, String)>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
        let mut command = match self.command(&task) {
            Ok(command) => command,
            Err(err) => return (Err(err), None),
        };
        let spawned = crate::child::start(&mut command, true, task.hold.as_ref())
            .await
            .with_context(|| format!("failed to start `{}` (is bubblewrap installed?)", self.binary));
        let (proc, io) = match spawned {
            Ok(spawned) => spawned,
            Err(err) => return (Err(err), None),
        };
        let mut session = self.session(&task, io, gate, events);
        let timeout = task.timeout;
        let saved_task = task.clone();
        let result = if session.live.is_some() {
            session.turn_budget = Some(timeout);
            session.turn_timeout_orig = timeout;
            session.drive(task, resume).await
        } else {
            match tokio::time::timeout(timeout, session.drive(task, resume)).await {
                Ok(result) => result,
                Err(_) => Err(anyhow!("{} timed out after {timeout:?}", self.id)),
            }
        };
        self.finish(session, proc, saved_task, result, keep).await
    }

    fn session(&self, task: &WorkerTask, io: crate::child::AgentIo, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> Session {
        Session {
            io,
            harness_id: self.id,
            next_id: 0,
            dictionary_prefix: task.dictionary.as_ref().map(|d| self.mcp_tool_prefix.replace("{server}", &d.name)),
            code_mode: task.code_mode && !task.read_only && task.dictionary.is_some(),
            cwd: task.cwd.clone(),
            read_only: task.read_only,
            client_caps: self.client_caps,
            terminals: HashMap::new(),
            next_term_id: 0,
            gate,
            events,
            denied: 0,
            stall: task.stall,
            tools: BTreeSet::new(),
            tool_names: HashMap::new(),
            id: None,
            loading: false,
            model_used: None,
            cost: None,
            requests: 0,
            saw_tool_finish: false,
            turn_text: String::new(),
            live: task.live.clone().map(|line| acp_live::LiveSession::new(line, task.user_mcp_servers.iter().map(|s| s.name.clone()).collect())),
            turn_budget: None,
            turn_timeout_orig: task.timeout,
        }
    }

    /// With `keep`, a turn that finished leaves the agent running with its session open;
    /// otherwise the agent and everything it started is freed.
    async fn finish(
        &self,
        mut session: Session,
        proc: crate::child::AgentProc,
        task: WorkerTask,
        result: anyhow::Result<RunSummary>,
        keep: bool,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn crate::Session>>) {
        let keep_ok = if session.live.is_some() {
            result.is_ok()
        } else {
            result.as_ref().is_ok_and(|summary| summary.ok)
        };
        if keep && keep_ok && session.id.is_some() {
            // The caller reads this turn's events until their channel closes: the kept session
            // must not hold its sender, or the turn never ends for the caller.
            session.events = closed_sender();
            // Between turns it is not handed off to a next daemon.
            session.io.set_in_turn(false);
            let kept = Kept { session, proc: Some(proc), harness: self.clone(), task };
            return (result, Some(Box::new(kept)));
        }
        // The turn is over, finished or not: send graceful ACP `session/cancel` before killing.
        if result.is_err() {
            session.cancel().await;
        }
        session.close_live();
        drop(session);
        (crate::released(result, proc.release().await), None)
    }
}

/// A sender whose receiver is already gone: events sent to it go nowhere.
fn closed_sender() -> mpsc::Sender<HarnessEvent> {
    mpsc::channel(1).0
}

/// An ACP agent left running after its turn, with its session open.
struct Kept {
    session: Session,
    proc: Option<crate::child::AgentProc>,
    harness: AcpHarness,
    task: WorkerTask,
}

impl Kept {
    fn is_dead(&mut self) -> bool {
        self.proc.as_mut().is_some_and(crate::child::AgentProc::is_dead) || self.session.io.is_dead()
    }

    /// Replace a warm process that died while idle by restarting the engine and loading its
    /// session via `session/load`. If loading fails before anything is sent, returns
    /// [`crate::WarmSessionDead`] so the caller can safely start fresh.
    async fn recover_and_prompt(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> anyhow::Result<RunSummary> {
        if let Some(proc) = self.proc.take() {
            proc.release().await;
        }
        let Some(session_id) = self.session.id.clone() else {
            return Err(crate::WarmSessionDead { reason: "no session id to reload".into() }.into());
        };
        let mut command = self.harness.command(&self.task).map_err(|e| crate::WarmSessionDead {
            reason: format!("{e:#}"),
        })?;
        let (proc, io) = crate::child::start(&mut command, true, self.task.hold.as_ref())
            .await
            .map_err(|e| crate::WarmSessionDead { reason: format!("{e}") })?;
        let mut fresh = self.harness.session(&self.task, io, Arc::clone(&self.session.gate), events);
        let load_res = tokio::time::timeout(timeout, fresh.load_session(&self.task, session_id)).await;
        match load_res {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                drop(fresh);
                proc.release().await;
                return Err(crate::WarmSessionDead { reason: format!("{err:#}") }.into());
            }
            Err(_) => {
                fresh.cancel().await;
                drop(fresh);
                proc.release().await;
                return Err(crate::WarmSessionDead {
                    reason: format!("{} timed out reloading session", self.harness.id),
                }
                .into());
            }
        }
        fresh.io.set_in_turn(true);
        let turn = fresh.prompt(text);
        let result = match tokio::time::timeout(timeout, turn).await {
            Ok(result) => result,
            Err(_) => {
                fresh.cancel().await;
                Err(anyhow!("{} timed out after {timeout:?}", self.harness.id))
            }
        };
        fresh.events = closed_sender();
        fresh.io.set_in_turn(false);
        self.session = fresh;
        self.proc = Some(proc);
        result
    }
}

#[async_trait]
impl crate::Session for Kept {
    async fn follow_up(&mut self, text: String, events: mpsc::Sender<HarnessEvent>, timeout: Duration) -> anyhow::Result<RunSummary> {
        if self.session.live.is_some() {
            if self.is_dead() {
                self.session.close_live();
                return Err(crate::WarmSessionDead {
                    reason: "the kept ACP session exited while idle".into(),
                }
                .into());
            }
            self.session.events = events;
            self.session.denied = 0;
            self.session.io.set_in_turn(true);
            self.session.turn_budget = Some(timeout);
            self.session.turn_timeout_orig = timeout;
            let result = self.session.prompt(text).await;
            self.session.events = closed_sender();
            self.session.io.set_in_turn(false);
            if result.as_ref().err().is_some_and(|e| e.downcast_ref::<crate::WarmSessionDead>().is_some()) {
                self.session.close_live();
            }
            return result;
        }
        if self.is_dead() {
            return self.recover_and_prompt(text, events, timeout).await;
        }
        self.session.events = events.clone();
        self.session.denied = 0;
        self.session.io.set_in_turn(true);
        let turn = self.session.prompt(text.clone());
        let result = match tokio::time::timeout(timeout, turn).await {
            Ok(result) => result,
            Err(_) => {
                self.session.cancel().await;
                Err(anyhow!("{} timed out after {timeout:?}", self.harness.id))
            }
        };
        // Let go of this turn's channel, so the caller's reader finishes.
        self.session.events = closed_sender();
        self.session.io.set_in_turn(false);
        if result.as_ref().err().is_some_and(|e| e.downcast_ref::<crate::WarmSessionDead>().is_some()) {
            return self.recover_and_prompt(text, events, timeout).await;
        }
        result
    }

    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        self.session.gate = gate;
    }

    fn session_id(&self) -> Option<&str> {
        self.session.id.as_deref()
    }

    fn model_used(&self) -> Option<&str> {
        self.session.model_used.as_deref()
    }

    fn detach(mut self: Box<Self>) -> Option<String> {
        self.session.close_live();
        self.session.id.clone()
    }

    async fn close(mut self: Box<Self>) -> crate::Freed {
        self.session.close_live();
        match self.proc.take() {
            Some(proc) => proc.release().await,
            None => crate::Freed::default(),
        }
    }
}

/// Verified Antigravity (`agy models`) model families that ship `-low`, `-medium`, and `-high`
/// thinking variants. Models without full tiered variants (e.g. `gpt-oss-120b-medium`,
/// `gemini-pro-orchestrator*`) are deliberately omitted so explicit `--worker-model` choices
/// are never rewritten to nonexistent ids.
///
/// Mapping when `effort_routing` is enabled and the session catalog confirms (or omits a list
/// for one of these verified families):
/// - `easy` (`effort = "low"`)    -> `*-low`
/// - `normal` (`effort = "medium"`) -> `*-medium`
/// - `hard` / repairs / planner / reviewer (`effort = "high"` or `None`) -> unchanged (`*-high` / `*-xhigh`)
pub const ANTIGRAVITY_EFFORT_FAMILIES: [&str; 7] = [
    "gemini-4-neon",
    "gemini-4-carbon",
    "gemini-4-argon",
    "gemini-4-hydrogen",
    "gemini-3.8-flash",
    "claude-opus-5-5",
    "claude-sonnet-5-5",
];

/// The id of the session option that chooses the model, when the agent has one.
fn model_option(session: &Value) -> Option<&str> {
    session["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["category"] == "model" || option["id"] == "model")
        .and_then(|option| option["id"].as_str())
}

/// Model ids advertised by `session/new` in `models.availableModels` or `configOptions[model].options`.
fn available_models(session: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = session["models"]["availableModels"].as_array() {
        for item in arr {
            let id = item
                .as_str()
                .or_else(|| item["modelId"].as_str())
                .or_else(|| item["id"].as_str());
            if let Some(id) = id
                && !id.is_empty()
                && !out.iter().any(|have| have == id)
            {
                out.push(id.to_string());
            }
        }
    }
    if let Some(opts) = session["configOptions"].as_array() {
        for opt in opts {
            if (opt["category"] == "model" || opt["id"] == "model")
                && let Some(values) = opt["options"].as_array()
            {
                for item in values {
                    let id = item
                        .as_str()
                        .or_else(|| item["value"].as_str())
                        .or_else(|| item["id"].as_str());
                    if let Some(id) = id
                        && !id.is_empty()
                        && !out.iter().any(|have| have == id)
                    {
                        out.push(id.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Session config option that controls thinking/reasoning effort, if the ACP server exposes one.
fn effort_option(session: &Value) -> Option<(&str, Vec<String>)> {
    let opts = session["configOptions"].as_array()?;
    let opt = opts.iter().find(|o| {
        matches!(
            o["category"].as_str().unwrap_or(""),
            "thought_level" | "reasoning_effort" | "effort" | "thinking"
        ) || matches!(
            o["id"].as_str().unwrap_or(""),
            "effort" | "reasoning_effort" | "thought_level" | "thinking_level"
        )
    })?;
    let id = opt["id"].as_str()?;
    let mut vals = Vec::new();
    if let Some(arr) = opt["options"].as_array() {
        for item in arr {
            if let Some(v) = item
                .as_str()
                .or_else(|| item["value"].as_str())
                .or_else(|| item["id"].as_str())
            {
                vals.push(v.to_string());
            }
        }
    }
    Some((id, vals))
}

fn split_effort_suffix(model: &str) -> Option<(&str, &'static str, u8)> {
    for (suffix, tier, rank) in [
        ("-xhigh", "xhigh", 4),
        ("-high", "high", 3),
        ("-medium", "medium", 2),
        ("-low", "low", 1),
    ] {
        if let Some(base) = model.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some((base, tier, rank));
        }
    }
    None
}

/// Resolve an Antigravity model id for `effort`, preserving explicit choices when the target
/// variant does not exist or would silently raise thinking cost above `requested`.
///
/// - `available` comes from ACP `session/new` (`models.availableModels` / `configOptions`).
/// - When `available` is non-empty, only a candidate present in `available` is chosen.
/// - When `available` is empty, only families in [`ANTIGRAVITY_EFFORT_FAMILIES`] are mapped.
pub fn resolve_antigravity_model(requested: &str, effort: Option<&str>, available: &[String]) -> String {
    let Some(raw_effort) = effort else {
        return requested.to_string();
    };
    let (target_tier, target_rank) = match raw_effort.trim().to_ascii_lowercase().as_str() {
        "low" | "easy" => ("low", 1u8),
        "medium" | "normal" => ("medium", 2u8),
        // High / hard always preserves the caller's configured tier (`-high`, `-xhigh`, etc.).
        "high" | "hard" => return requested.to_string(),
        _ => return requested.to_string(),
    };
    let Some((base, _current_tier, current_rank)) = split_effort_suffix(requested) else {
        return requested.to_string();
    };
    // Never silently raise effort above what the user explicitly configured (e.g. keep `-low` as `-low`
    // and keep `-xhigh` on `"high"`). Only step down to `-low` / `-medium` when requested is higher.
    if target_rank >= current_rank {
        return requested.to_string();
    }
    let candidate = format!("{base}-{target_tier}");
    if !available.is_empty() {
        if available.iter().any(|m| m == &candidate) {
            return candidate;
        }
        return requested.to_string();
    }
    if ANTIGRAVITY_EFFORT_FAMILIES.contains(&base) {
        return candidate;
    }
    requested.to_string()
}

struct AcpTerminalBuffer {
    output: Vec<u8>,
    truncated: bool,
    limit: usize,
    exit_code: Option<i32>,
    exited: bool,
}

struct AcpTerminal {
    pgid: u32,
    state: Arc<StdMutex<AcpTerminalBuffer>>,
    done: Arc<tokio::sync::Notify>,
}

impl AcpTerminal {
    fn kill(&self) {
        crate::kill_group(self.pgid);
    }
}

struct Session {
    io: crate::child::AgentIo,
    harness_id: &'static str,
    next_id: u64,
    dictionary_prefix: Option<String>,
    /// When Code Mode (`run_code`) is active on a builder, steer native shell/edit prompts to `run_code`.
    code_mode: bool,
    cwd: PathBuf,
    read_only: bool,
    client_caps: AcpClientCaps,
    terminals: HashMap<String, AcpTerminal>,
    next_term_id: u64,
    gate: Arc<dyn PermissionGate>,
    events: mpsc::Sender<HarnessEvent>,
    denied: u32,
    /// How long the agent may stay silent while it waits on its model.
    stall: Option<std::time::Duration>,
    /// Tool calls started and not yet finished. A running tool may be silent for a long time.
    tools: BTreeSet<String>,
    /// Tool call id -> tool name for the active prompt (used to map Code Mode `EROFS` tool results).
    tool_names: HashMap<String, String>,
    /// The ACP session, once `session/new` answered.
    id: Option<String>,
    /// While `session/load` runs the agent sends the old conversation again.
    loading: bool,
    /// The actual model id selected for this session (after effort routing / catalog check / fallback).
    model_used: Option<String>,
    /// The session's running cost, from the agent's `usage_update` events, when it sends one.
    cost: Option<f64>,
    /// Model requests / turns observed in the current `session/prompt`.
    requests: u32,
    /// True after a tool batch finishes so the next model emission counts as a new request turn.
    saw_tool_finish: bool,
    /// Leading text emitted during the current `session/prompt`, inspected for quota/429 errors.
    turn_text: String,
    /// Live handle and async gate state, present only when `WorkerTask::live` is `Some`.
    live: Option<acp_live::LiveSession>,
    /// Remaining turn timeout budget in live mode (paused while a gate request is open).
    turn_budget: Option<Duration>,
    turn_timeout_orig: Duration,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close_live();
        for term in self.terminals.values() {
            term.kill();
        }
    }
}

impl Session {
    fn close_live(&mut self) {
        if let Some(live) = self.live.as_mut() {
            live.abort_open_gates();
            live.state.close();
            live.drain_actions_as_idle();
        }
    }
    fn mcp_servers(task: &WorkerTask) -> Vec<Value> {
        let mut mcp_servers: Vec<Value> = task
            .dictionary
            .iter()
            .map(|d| {
                let auth = format!("Bearer {}", d.bearer_token);
                json!({
                    "type": "http",
                    "name": d.name,
                    "url": d.url,
                    "headers": [{ "name": "Authorization", "value": auth }],
                })
            })
            .collect();
        for srv in &task.user_mcp_servers {
            let env: Vec<Value> = srv
                .env
                .iter()
                .map(|(k, v)| json!({ "name": k, "value": v }))
                .collect();
            mcp_servers.push(json!({
                "name": srv.name,
                "command": srv.command,
                "args": srv.args,
                "env": env,
            }));
        }
        mcp_servers
    }

    async fn initialize(&mut self) -> anyhow::Result<()> {
        let can_write = self.client_caps.fs && !self.read_only && !self.code_mode;
        let can_term = self.client_caps.terminal && !self.read_only && !self.code_mode;
        let init = json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": self.client_caps.fs, "writeTextFile": can_write },
                "terminal": can_term
            },
            "clientInfo": { "name": "taskmaster", "version": env!("CARGO_PKG_VERSION") },
        });
        self.call("initialize", init).await?;
        Ok(())
    }

    async fn load_session(&mut self, task: &WorkerTask, session_id: String) -> anyhow::Result<()> {
        self.initialize().await?;
        let mcp_servers = Self::mcp_servers(task);
        let load = json!({ "sessionId": session_id, "cwd": task.cwd, "mcpServers": mcp_servers });
        // The agent replays the old conversation while it loads. That is not this turn's reply.
        self.loading = true;
        let loaded = self.call("session/load", load).await;
        self.loading = false;
        let loaded = loaded?;
        let selected_model = self.apply_model_and_effort(&loaded, &session_id, task).await?;
        self.model_used = selected_model.clone();
        self.id = Some(session_id.clone());
        if let Some(live) = self.live.as_ref() {
            live.state.set_models(acp_live::parse_models(&loaded));
            live.state.publish(session_id.clone());
        }
        let _ = self.events.send(HarnessEvent::SessionStarted { session_id }).await;
        if let Some(used) = selected_model {
            let _ = self
                .events
                .send(HarnessEvent::ModelSelected { requested: task.model.clone(), used })
                .await;
        }
        Ok(())
    }

    async fn drive(&mut self, task: WorkerTask, resume: Option<(String, String)>) -> anyhow::Result<RunSummary> {
        if let Some((session_id, prompt)) = resume {
            self.load_session(&task, session_id).await?;
            if self.live.is_some() && prompt.trim().is_empty() {
                return Ok(RunSummary { ok: true, ..Default::default() });
            }
            return self.prompt(prompt).await;
        }

        self.initialize().await?;
        let mcp_servers = Self::mcp_servers(&task);
        let new = json!({ "cwd": task.cwd, "mcpServers": mcp_servers });
        let session = self.call("session/new", new).await?;
        let session_id =
            session["sessionId"].as_str().context("session/new returned no sessionId")?.to_string();

        let selected_model = self.apply_model_and_effort(&session, &session_id, &task).await?;
        self.model_used = selected_model.clone();
        self.id = Some(session_id.clone());
        if let Some(live) = self.live.as_ref() {
            live.state.set_models(acp_live::parse_models(&session));
            live.state.publish(session_id.clone());
        }

        let _ = self.events.send(HarnessEvent::SessionStarted { session_id }).await;
        if let Some(used) = selected_model {
            let _ = self
                .events
                .send(HarnessEvent::ModelSelected { requested: task.model.clone(), used })
                .await;
        }
        if self.live.is_some() && task.brief.trim().is_empty() {
            return Ok(RunSummary { ok: true, ..Default::default() });
        }
        let run_code_tool = match &self.dictionary_prefix {
            Some(prefix) => format!("{prefix}run_code"),
            None => "run_code".to_string(),
        };
        self.prompt(task.framed_brief_for(&run_code_tool)).await
    }

    async fn apply_model_and_effort(
        &mut self,
        session: &Value,
        session_id: &str,
        task: &WorkerTask,
    ) -> anyhow::Result<Option<String>> {
        let avail = available_models(session);
        let current_model = session["models"]["currentModelId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut selected_model = current_model.clone();
        if let Some(requested_model) = &task.model {
            let effective = if self.harness_id == "antigravity" {
                resolve_antigravity_model(requested_model, task.effort.as_deref(), &avail)
            } else {
                requested_model.clone()
            };
            if current_model.as_deref() != Some(effective.as_str()) {
                match self.select_model(session, session_id, &effective).await {
                    Ok(()) => {
                        selected_model = Some(effective);
                    }
                    Err(err) => {
                        if effective != *requested_model {
                            // The effort-mapped variant was rejected by the live server: fall back cleanly
                            // to the caller's explicit model so `--worker-model` never breaks.
                            self.select_model(session, session_id, requested_model)
                                .await
                                .with_context(|| format!("could not select model `{requested_model}` (after effort variant `{effective}` failed: {err})"))?;
                            selected_model = Some(requested_model.clone());
                        } else {
                            return Err(err).with_context(|| format!("could not select model `{requested_model}`"));
                        }
                    }
                }
            } else {
                selected_model = Some(effective);
            }
        }
        if let Some(effort) = task.effort.as_deref() {
            if let Some((config_id, values)) = effort_option(session) {
                let norm = effort.trim().to_ascii_lowercase();
                if values.is_empty() || values.iter().any(|v| v.eq_ignore_ascii_case(&norm)) {
                    let _ = self
                        .call(
                            "session/set_config_option",
                            json!({ "sessionId": session_id, "configId": config_id, "value": norm }),
                        )
                        .await;
                }
            } else if task.model.is_none()
                && self.harness_id == "antigravity"
                && let Some(current) = session["models"]["currentModelId"].as_str()
            {
                let effective = resolve_antigravity_model(current, Some(effort), &avail);
                if effective != current && self.select_model(session, session_id, &effective).await.is_ok() {
                    selected_model = Some(effective);
                }
            }
        }
        Ok(selected_model)
    }

    async fn select_model(&mut self, session: &Value, session_id: &str, model: &str) -> anyhow::Result<()> {
        // Opencode offers the model as a session option. Antigravity and Grok Build
        // take `session/set_model`.
        let (method, params) = match model_option(session) {
            Some(option) => (
                "session/set_config_option",
                json!({ "sessionId": session_id, "configId": option, "value": model }),
            ),
            None => ("session/set_model", json!({ "sessionId": session_id, "modelId": model })),
        };
        self.call(method, params).await?;
        Ok(())
    }

    /// One turn in the open session.
    async fn prompt(&mut self, text: String) -> anyhow::Result<RunSummary> {
        let text = if let Some(live) = self.live.as_mut()
            && !live.pending_reasons.is_empty()
        {
            let prefix = live.pending_reasons.drain(..).collect::<Vec<_>>().join(" ");
            format!("{prefix}\n\n{text}")
        } else {
            text
        };
        self.tools.clear();
        self.tool_names.clear();
        self.turn_text.clear();
        self.requests = 0;
        self.saw_tool_finish = false;
        let session_id = self.id.clone().context("the session is not open")?;
        let prompt = json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": text }],
        });
        let before = self.cost;
        if let Some(live) = self.live.as_ref() {
            live.state.set_in_turn(true);
        }
        let call_res = self.call("session/prompt", prompt).await;
        if let Some(live) = self.live.as_mut() {
            live.state.set_in_turn(false);
            live.drain_actions_as_idle();
        }
        let result = call_res?;
        let summary = self.summary(&result, before);
        // Antigravity ACP often surfaces quota exhaustion / HTTP 429 as an agent message
        // (`⚠ Individual quota reached ... Resets in XhYmZs.`) followed by `stopReason: "end_turn"`.
        // Detect it directly in the harness so callers never treat it as a valid reply.
        if let Some(hit) = self.quota_error_in_turn_text() {
            self.emit_quota_rate_limit(&hit).await;
            return Err(hit.into());
        }
        Ok(summary)
    }

    async fn emit_quota_rate_limit(&self, hit: &crate::QuotaError) {
        let _ = self
            .events
            .send(HarnessEvent::RateLimit(crate::RateLimitReport {
                source: Some("acp".into()),
                window_5h_pct: Some(100.0),
                reset_5h: hit.reset.clone(),
                ..Default::default()
            }))
            .await;
    }

    fn quota_error_in_turn_text(&self) -> Option<crate::QuotaError> {
        let trimmed = self.turn_text.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Leave genuine structured replies (plans, findings, releases) alone even if prose quotes a limit.
        if trimmed.contains("RELEASE ")
            || (trimmed.contains('{')
                && (trimmed.contains("\"pages\"")
                    || trimmed.contains("\"units\"")
                    || trimmed.contains("\"contracts\"")
                    || trimmed.contains("\"resolution\"")))
        {
            return None;
        }
        crate::detect_quota_or_rate_limit(trimmed)
    }

    /// A turn's summary from its prompt reply, with `before` the running cost when it began.
    fn summary(&self, result: &Value, before: Option<f64>) -> RunSummary {
        // The reply's own price if it has one, else what the running cost grew by this turn.
        let cost = read_cost(result).or_else(|| self.cost.map(|now| (now - before.unwrap_or(0.0)).max(0.0)));
        let ok = result["stopReason"] == "end_turn";
        let reported_requests = result["num_turns"]
            .as_u64()
            .or_else(|| result["usage"]["requests"].as_u64())
            .or_else(|| result["_meta"]["usage"]["requests"].as_u64())
            .map(|n| n as u32);
        let requests = reported_requests.or(if self.requests > 0 {
            Some(self.requests)
        } else if ok {
            Some(1)
        } else {
            None
        });
        RunSummary {
            ok,
            usage: read_usage(result),
            cost_usd: cost,
            denied: self.denied,
            freed: None,
            requests,
        }
    }

    /// Best-effort ACP `session/cancel` notification so the agent can abort cleanly before shutdown.
    async fn cancel(&mut self) {
        let Some(session_id) = self.id.clone() else { return };
        let _ = tokio::time::timeout(
            Duration::from_millis(250),
            self.send(json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id }
            })),
        )
        .await;
    }

    /// Send a request and wait for its response, serving whatever the agent sends meanwhile.
    async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        if let Err(err) = self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await {
            if method == "session/prompt"
                && err.downcast_ref::<std::io::Error>().is_some_and(|io| {
                    matches!(
                        io.kind(),
                        std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::NotConnected
                    )
                })
            {
                return Err(crate::WarmSessionDead { reason: format!("{err}") }.into());
            }
            return Err(self.io.with_stderr(format!("failed sending `{method}`: {err}")).await);
        }
        self.wait(id, method).await
    }

    /// Wait for the response to request `id`, serving whatever the agent sends meanwhile.
    async fn wait(&mut self, id: u64, method: &str) -> anyhow::Result<Value> {
        if self.live.is_some() {
            return self.wait_live(id, method).await;
        }
        loop {
            let next = self.io.next_line();
            let line = match self.stall.filter(|_| self.tools.is_empty()) {
                Some(limit) => match tokio::time::timeout(limit, next).await {
                    Ok(line) => line,
                    Err(_) => return Err(Stalled(limit).into()),
                },
                None => next.await,
            };
            let Some(line) = line? else {
                return Err(self.io.with_stderr(format!("agent closed its output during `{method}`")).await);
            };
            trace("<", &line);
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if msg.get("method").is_some() {
                self.incoming(msg).await?;
            } else if msg["id"] == id {
                if let Some(error) = msg.get("error") {
                    let err_text = error.to_string();
                    if let Some(hit) = crate::detect_quota_or_rate_limit(&err_text) {
                        self.emit_quota_rate_limit(&hit).await;
                        return Err(hit.into());
                    }
                    bail!("`{method}` failed: {error}");
                }
                return Ok(msg["result"].clone());
            }
        }
    }

    async fn wait_live(&mut self, id: u64, method: &str) -> anyhow::Result<Value> {
        enum Tick {
            Action(Option<acp_live::LiveAction>),
            Gate(Option<acp_live::GateOutcome>),
            Line(std::io::Result<Option<String>>),
            Timer,
        }

        let mut stall_remaining = self.stall;
        loop {
            let gates_open = self.live.as_ref().is_some_and(|l| !l.open_gates.is_empty());
            let stall_active = !gates_open && self.tools.is_empty();
            let step = if gates_open {
                None
            } else {
                match (self.turn_budget, stall_active.then_some(stall_remaining).flatten()) {
                    (Some(t), Some(s)) => Some((t.min(s), s < t)),
                    (Some(t), None) => Some((t, false)),
                    (None, Some(s)) => Some((s, true)),
                    (None, None) => None,
                }
            };

            let started = tokio::time::Instant::now();
            let tick = {
                let live = self.live.as_mut().expect("wait_live requires live session");
                let io = &mut self.io;
                let action_rx = &mut live.action_rx;
                let gate_rx = &mut live.gate_rx;
                match step {
                    Some((dur, _)) => {
                        let sleep = tokio::time::sleep(dur);
                        tokio::pin!(sleep);
                        tokio::select! {
                            biased;
                            a = action_rx.recv() => Tick::Action(a),
                            g = gate_rx.recv() => Tick::Gate(g),
                            l = io.next_line() => Tick::Line(l),
                            () = &mut sleep => Tick::Timer,
                        }
                    }
                    None => {
                        tokio::select! {
                            biased;
                            a = action_rx.recv() => Tick::Action(a),
                            g = gate_rx.recv() => Tick::Gate(g),
                            l = io.next_line() => Tick::Line(l),
                        }
                    }
                }
            };

            let elapsed = started.elapsed();
            if !gates_open && let Some(budget) = self.turn_budget.as_mut() {
                *budget = budget.saturating_sub(elapsed);
            }

            match tick {
                Tick::Action(Some(acp_live::LiveAction::Interrupt(reply))) => {
                    let cancelled_gates: Vec<acp_live::OpenGate> = self
                        .live
                        .as_mut()
                        .map(|l| l.open_gates.drain().map(|(_, g)| g).collect())
                        .unwrap_or_default();
                    for open in cancelled_gates {
                        open.abort.abort();
                        if let Some(tcid) = open.tool_call_id.as_deref()
                            && self.tools.remove(tcid)
                            && self.tools.is_empty()
                        {
                            self.saw_tool_finish = true;
                        }
                        let resp = json!({
                            "jsonrpc": "2.0",
                            "id": open.req_id,
                            "result": { "outcome": { "outcome": "cancelled" } },
                        });
                        let _ = self.send(resp).await;
                    }
                    self.cancel().await;
                    let _ = reply.send(Ok(()));
                }
                Tick::Action(None) => {}
                Tick::Gate(Some(outcome)) => {
                    stall_remaining = self.stall;
                    self.finish_gate_outcome(outcome).await?;
                }
                Tick::Gate(None) => {}
                Tick::Line(line) => {
                    stall_remaining = self.stall;
                    let Some(line) = line? else {
                        self.close_live();
                        return Err(self.io.with_stderr(format!("agent closed its output during `{method}`")).await);
                    };
                    trace("<", &line);
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                    if msg.get("method").is_some() {
                        self.incoming(msg).await?;
                    } else if msg["id"] == id {
                        if let Some(live) = self.live.as_mut() {
                            live.abort_open_gates();
                        }
                        if let Some(error) = msg.get("error") {
                            let err_text = error.to_string();
                            if let Some(hit) = crate::detect_quota_or_rate_limit(&err_text) {
                                self.emit_quota_rate_limit(&hit).await;
                                return Err(hit.into());
                            }
                            // The engine's own sentence, when it wrote one.
                            match error["message"].as_str().map(|m| m.trim_start_matches("Internal error:").trim()).filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("internal error")) {
                                Some(said) => bail!("{said}"),
                                None => bail!("`{method}` failed: {error}"),
                            }
                        }
                        return Ok(msg["result"].clone());
                    }
                }
                Tick::Timer => {
                    let is_stall = step.is_some_and(|(_, s)| s);
                    if let Some(live) = self.live.as_mut() {
                        live.abort_open_gates();
                    }
                    if is_stall && self.turn_budget.is_none_or(|b| !b.is_zero()) {
                        return Err(Stalled(self.stall.unwrap_or(elapsed)).into());
                    }
                    self.cancel().await;
                    return Err(anyhow!("{} timed out after {:?}", self.harness_id, self.turn_timeout_orig));
                }
            }
        }
    }

    async fn finish_gate_outcome(&mut self, outcome: acp_live::GateOutcome) -> anyhow::Result<()> {
        let Some(open) = self.live.as_mut().and_then(|l| l.open_gates.remove(&outcome.seq)) else {
            return Ok(());
        };
        let allowed = outcome.decision == Decision::Allow;
        if !allowed {
            if let Some(tcid) = open.tool_call_id.as_deref()
                && self.tools.remove(tcid)
                && self.tools.is_empty()
            {
                self.saw_tool_finish = true;
            }
            self.denied += 1;
            if let Some(reason) = outcome.reason.as_deref().filter(|r| !r.trim().is_empty() && *r != crate::NO_BY_RULE)
                && let Some(live) = self.live.as_mut()
            {
                live.pending_reasons
                    .push(acp_live::format_refusal_sentence(&open.what, reason));
            }
        }
        let _ = self
            .events
            .send(HarnessEvent::PermissionDecided { tool: open.tool, allowed })
            .await;
        let result_outcome = match choose_option(&open.options, allowed) {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            None => json!({ "outcome": "cancelled" }),
        };
        let reply = json!({
            "jsonrpc": "2.0",
            "id": open.req_id,
            "result": { "outcome": result_outcome },
        });
        self.send(reply).await
    }

    async fn incoming(&mut self, msg: Value) -> anyhow::Result<()> {
        let params = &msg["params"];
        match msg["method"].as_str() {
            Some("session/update") if self.loading => {
                if let Some(live) = self.live.as_ref() {
                    let update = &params["update"];
                    if let Some(cmds) = acp_live::parse_commands(update) {
                        live.state.set_commands(cmds);
                    }
                    if let Some(ctx) = acp_live::parse_context(update) {
                        live.state.set_context(ctx);
                    }
                    if update["sessionUpdate"].as_str() == Some("config_option_update")
                        && let Some(opts) = update["configOptions"].as_array()
                    {
                        live.state.set_models(acp_live::parse_models_from_config_options(opts));
                    }
                }
            }
            Some("session/update") => {
                let update = &params["update"];
                if update["sessionUpdate"].as_str() == Some("config_option_update")
                    && let Some(opts) = update["configOptions"].as_array()
                {
                    if let Some(live) = self.live.as_ref() {
                        live.state.set_models(acp_live::parse_models_from_config_options(opts));
                    }
                    for opt in opts {
                        let is_model = opt["category"].as_str() == Some("model")
                            || opt["id"].as_str() == Some("model");
                        if is_model
                            && let Some(val) = opt["currentValue"].as_str().filter(|s| !s.is_empty())
                        {
                            self.model_used = Some(val.to_string());
                        }
                    }
                }
                if let Some(live) = self.live.as_ref() {
                    if let Some(cmds) = acp_live::parse_commands(update) {
                        live.state.set_commands(cmds);
                    }
                    if let Some(steps) = acp_live::parse_plan(update) {
                        let _ = self.events.send(HarnessEvent::Steps(steps)).await;
                    }
                    if let Some(ctx) = acp_live::parse_context(update) {
                        live.state.set_context(ctx.clone());
                        let _ = self.events.send(HarnessEvent::Context(ctx)).await;
                    }
                }
                observe_turn(&mut self.requests, &mut self.saw_tool_finish, &mut self.tools, &params["update"]);
                if let Some(cost) = running_cost(&params["update"]) {
                    self.cost = Some(cost);
                }
                let update_kind = params["update"]["sessionUpdate"].as_str();
                if !matches!(update_kind, Some("agent_message_chunk" | "agent_thought_chunk"))
                    && let Some(report) = crate::parse_rate_limit_value(&params["update"], "acp")
                {
                    let _ = self.events.send(HarnessEvent::RateLimit(report)).await;
                }
                for event in update_events(&params["update"]) {
                    let mut erofs_tool: Option<String> = None;
                    match &event {
                        HarnessEvent::Text { text } if self.turn_text.len() < 4096 => {
                            let avail = 4096 - self.turn_text.len();
                            if text.len() <= avail {
                                self.turn_text.push_str(text);
                            } else {
                                let mut cut = avail;
                                while cut > 0 && !text.is_char_boundary(cut) {
                                    cut -= 1;
                                }
                                self.turn_text.push_str(&text[..cut]);
                            }
                        }
                        HarnessEvent::ToolCall { id, name, .. } if !id.is_empty() => {
                            self.tool_names.insert(id.clone(), name.clone());
                        }
                        HarnessEvent::ToolResult { id, text, .. }
                            if self.code_mode && text.to_ascii_lowercase().contains("read-only file system") =>
                        {
                            let tool_name = self
                                .tool_names
                                .get(id)
                                .cloned()
                                .unwrap_or_else(|| "edit_file".to_string());
                            let is_dict_tool = self
                                .dictionary_prefix
                                .as_deref()
                                .is_some_and(|p| tool_name.starts_with(p));
                            if !is_dict_tool {
                                erofs_tool = Some(format!("{tool_name} (use run_code)"));
                            }
                        }
                        _ => {}
                    }
                    let _ = self.events.send(event).await;
                    if let Some(tool) = erofs_tool {
                        let _ = self
                            .events
                            .send(HarnessEvent::PermissionDecided { tool, allowed: false })
                            .await;
                    }
                }
            }
            Some("session/request_permission") => {
                let mut request = permission_request(&params["toolCall"]);
                if request.tool == "call_mcp_tool"
                    && let Some(id) = params["toolCall"]["toolCallId"].as_str()
                    && let Some(known) = self.tool_names.get(id)
                {
                    request.tool = known.clone();
                }
                let prefix = self.dictionary_prefix.as_deref();
                if prefix.is_some_and(|p| request.tool.starts_with(p)) {
                    request.kind = if is_browser_tool(&request.tool) { ToolKind::Browser } else { ToolKind::Dictionary };
                } else if is_browser_tool(&request.tool) {
                    request.kind = ToolKind::Browser;
                }
                let blocked_by_code_mode = self.code_mode && matches!(request.kind, ToolKind::Execute | ToolKind::Edit);
                if !blocked_by_code_mode && let Some(live) = self.live.as_mut() {
                    if let Some(tool) = acp_live::their_tool(&request, &live.servers) {
                        request.tool = tool;
                        request.kind = ToolKind::Other;
                        request.command = None;
                    }
                    live.next_gate_seq += 1;
                    let seq = live.next_gate_seq;
                    let gate = Arc::clone(&self.gate);
                    let gate_tx = live.gate_tx.clone();
                    let what = request
                        .command
                        .clone()
                        .or_else(|| request.paths.first().map(|p| p.display().to_string()))
                        .unwrap_or_else(|| request.tool.clone());
                    let tool = request.tool.clone();
                    let tool_call_id = params["toolCall"]["toolCallId"].as_str().map(str::to_string);
                    let options = params["options"].clone();
                    let req_id = msg["id"].clone();
                    let handle = tokio::spawn(async move {
                        let (decision, reason) = gate.answer(&request).await;
                        let _ = gate_tx
                            .send(acp_live::GateOutcome { seq, decision, reason })
                            .await;
                    });
                    live.open_gates.insert(
                        seq,
                        acp_live::OpenGate {
                            req_id,
                            tool_call_id,
                            tool,
                            what,
                            options,
                            abort: handle.abort_handle(),
                        },
                    );
                    return Ok(());
                }
                let allowed = !blocked_by_code_mode && self.gate.decide_async(&request).await == Decision::Allow;
                if !allowed {
                    if let Some(id) = params["toolCall"]["toolCallId"].as_str()
                        && self.tools.remove(id)
                        && self.tools.is_empty()
                    {
                        self.saw_tool_finish = true;
                    }
                    if !blocked_by_code_mode {
                        self.denied += 1;
                    }
                }
                let reported_tool = if blocked_by_code_mode {
                    format!("{} (use run_code)", request.tool)
                } else {
                    request.tool
                };
                let _ = self
                    .events
                    .send(HarnessEvent::PermissionDecided { tool: reported_tool, allowed })
                    .await;
                let outcome = match choose_option(&params["options"], allowed) {
                    Some(option) => json!({ "outcome": "selected", "optionId": option }),
                    // No matching option offered: cancelling is the safe answer either way.
                    None => json!({ "outcome": "cancelled" }),
                };
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": { "outcome": outcome },
                });
                self.send(reply).await?;
            }
            Some("fs/read_text_file") if self.client_caps.fs => {
                self.handle_fs_read(&msg["id"], params).await?;
            }
            Some("fs/write_text_file") if self.client_caps.fs => {
                self.handle_fs_write(&msg["id"], params).await?;
            }
            Some("terminal/create") if self.client_caps.terminal => {
                self.handle_terminal_create(&msg["id"], params).await?;
            }
            Some("terminal/output") if self.client_caps.terminal => {
                self.handle_terminal_output(&msg["id"], params).await?;
            }
            Some("terminal/wait_for_exit") if self.client_caps.terminal => {
                self.handle_terminal_wait(&msg["id"], params).await?;
            }
            Some("terminal/kill") if self.client_caps.terminal => {
                self.handle_terminal_kill(&msg["id"], params).await?;
            }
            Some("terminal/release") if self.client_caps.terminal => {
                self.handle_terminal_release(&msg["id"], params).await?;
            }
            _ => {
                // An unknown request still needs a reply, or the agent waits forever.
                if msg.get("id").is_some() {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": msg["id"],
                        "error": { "code": -32601, "message": "method not supported" },
                    });
                    self.send(reply).await?;
                }
            }
        }
        Ok(())
    }

    async fn send(&mut self, msg: Value) -> anyhow::Result<()> {
        let line = msg.to_string();
        trace(">", &line);
        self.io.write_line(&line).await?;
        Ok(())
    }

    async fn send_rpc_result(&mut self, id: &Value, result: Value) -> anyhow::Result<()> {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result })).await
    }

    async fn send_rpc_error(&mut self, id: &Value, code: i64, message: &str) -> anyhow::Result<()> {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }))
        .await
    }

    fn resolve_acp_path(&self, raw: &str) -> PathBuf {
        let p = Path::new(raw);
        if p.is_absolute() { p.to_path_buf() } else { self.cwd.join(p) }
    }

    async fn handle_fs_read(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        let Some(raw_path) = params["path"].as_str().filter(|s| !s.is_empty()) else {
            return self.send_rpc_error(id, -32602, "missing `path`").await;
        };
        let path = self.resolve_acp_path(raw_path);
        let req = PermissionRequest {
            tool: "fs/read_text_file".into(),
            kind: ToolKind::Read,
            paths: vec![path.clone()],
            command: None,
            url: None,
        };
        let allowed = self.gate.decide_async(&req).await == Decision::Allow;
        let _ = self
            .events
            .send(HarnessEvent::PermissionDecided { tool: "fs/read_text_file".into(), allowed })
            .await;
        if !allowed {
            self.denied += 1;
            return self.send_rpc_error(id, -32000, "permission denied for fs/read_text_file").await;
        }
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => return self.send_rpc_error(id, -32000, &format!("read failed: {e}")).await,
        };
        let start = params["line"].as_u64().map(|l| l.saturating_sub(1) as usize).unwrap_or(0);
        let limit = params["limit"].as_u64().map(|l| l as usize);
        let content = if start > 0 || limit.is_some() {
            let lines: Vec<&str> = text.lines().collect();
            let end = limit.map(|l| (start + l).min(lines.len())).unwrap_or(lines.len());
            if start >= lines.len() { String::new() } else { lines[start..end].join("\n") }
        } else {
            text
        };
        self.send_rpc_result(id, json!({ "content": content })).await
    }

    async fn handle_fs_write(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        if self.read_only || self.code_mode {
            let tool = if self.code_mode { "fs/write_text_file (use run_code)" } else { "fs/write_text_file" };
            if !self.code_mode {
                self.denied += 1;
            }
            let _ = self
                .events
                .send(HarnessEvent::PermissionDecided { tool: tool.into(), allowed: false })
                .await;
            return self.send_rpc_error(id, -32000, "writes are disabled in this session").await;
        }
        let Some(raw_path) = params["path"].as_str().filter(|s| !s.is_empty()) else {
            return self.send_rpc_error(id, -32602, "missing `path`").await;
        };
        let Some(content) = params["content"].as_str() else {
            return self.send_rpc_error(id, -32602, "missing `content`").await;
        };
        let path = self.resolve_acp_path(raw_path);
        let req = PermissionRequest {
            tool: "fs/write_text_file".into(),
            kind: ToolKind::Edit,
            paths: vec![path.clone()],
            command: None,
            url: None,
        };
        let allowed = self.gate.decide_async(&req).await == Decision::Allow;
        let _ = self
            .events
            .send(HarnessEvent::PermissionDecided { tool: "fs/write_text_file".into(), allowed })
            .await;
        if !allowed {
            self.denied += 1;
            return self.send_rpc_error(id, -32000, "permission denied for fs/write_text_file").await;
        }
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if let Err(e) = tokio::fs::write(&path, content).await {
            return self.send_rpc_error(id, -32000, &format!("write failed: {e}")).await;
        }
        self.send_rpc_result(id, json!({})).await
    }

    async fn handle_terminal_create(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        if self.read_only || self.code_mode {
            let tool = if self.code_mode { "terminal/create (use run_code)" } else { "terminal/create" };
            if !self.code_mode {
                self.denied += 1;
            }
            let _ = self
                .events
                .send(HarnessEvent::PermissionDecided { tool: tool.into(), allowed: false })
                .await;
            return self.send_rpc_error(id, -32000, "terminal execution is disabled in this session").await;
        }
        let Some(program) = params["command"].as_str().filter(|s| !s.trim().is_empty()) else {
            return self.send_rpc_error(id, -32602, "missing `command`").await;
        };
        let args: Vec<String> = params["args"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let full_cmd = if args.is_empty() {
            program.to_string()
        } else {
            format!("{program} {}", args.join(" "))
        };
        let cwd = params["cwd"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| self.resolve_acp_path(s))
            .unwrap_or_else(|| self.cwd.clone());
        let req = PermissionRequest {
            tool: "terminal/create".into(),
            kind: ToolKind::Execute,
            paths: vec![cwd.clone()],
            command: Some(full_cmd),
            url: None,
        };
        let allowed = self.gate.decide_async(&req).await == Decision::Allow;
        let _ = self
            .events
            .send(HarnessEvent::PermissionDecided { tool: "terminal/create".into(), allowed })
            .await;
        if !allowed {
            self.denied += 1;
            return self.send_rpc_error(id, -32000, "permission denied for terminal/create").await;
        }

        let mut cmd = Command::new(program);
        cmd.args(&args)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(envs) = params["env"].as_array() {
            for item in envs {
                if let (Some(k), Some(v)) = (item["name"].as_str(), item["value"].as_str()) {
                    cmd.env(k, v);
                }
            }
        }
        let (mut child, guard) = match crate::spawn_grouped(&mut cmd) {
            Ok(pair) => pair,
            Err(e) => return self.send_rpc_error(id, -32000, &format!("spawn failed: {e}")).await,
        };
        let pgid = guard.pgid();
        std::mem::forget(guard);
        let limit = params["outputByteLimit"].as_u64().unwrap_or(128 * 1024).clamp(1024, 1024 * 1024) as usize;
        let state = Arc::new(StdMutex::new(AcpTerminalBuffer {
            output: Vec::new(),
            truncated: false,
            limit,
            exit_code: None,
            exited: false,
        }));
        let done = Arc::new(tokio::sync::Notify::new());

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let st_out = Arc::clone(&state);
        let out_handle = tokio::spawn(async move {
            if let Some(mut r) = stdout {
                let mut buf = [0u8; 4096];
                while let Ok(n) = r.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut g = st_out.lock().unwrap();
                    if g.output.len() < g.limit {
                        let take = (g.limit - g.output.len()).min(n);
                        g.output.extend_from_slice(&buf[..take]);
                        if take < n {
                            g.truncated = true;
                        }
                    } else {
                        g.truncated = true;
                    }
                }
            }
        });
        let st_err = Arc::clone(&state);
        let err_handle = tokio::spawn(async move {
            if let Some(mut r) = stderr {
                let mut buf = [0u8; 4096];
                while let Ok(n) = r.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut g = st_err.lock().unwrap();
                    if g.output.len() < g.limit {
                        let take = (g.limit - g.output.len()).min(n);
                        g.output.extend_from_slice(&buf[..take]);
                        if take < n {
                            g.truncated = true;
                        }
                    } else {
                        g.truncated = true;
                    }
                }
            }
        });
        let st_wait = Arc::clone(&state);
        let done_wait = Arc::clone(&done);
        tokio::spawn(async move {
            let status = child.wait().await.ok();
            let _ = out_handle.await;
            let _ = err_handle.await;
            {
                let mut g = st_wait.lock().unwrap();
                g.exit_code = status.and_then(|s| s.code());
                g.exited = true;
            }
            done_wait.notify_waiters();
        });

        self.next_term_id += 1;
        let term_id = format!("term-{}", self.next_term_id);
        self.terminals.insert(term_id.clone(), AcpTerminal { pgid, state, done });
        self.send_rpc_result(id, json!({ "terminalId": term_id })).await
    }

    async fn handle_terminal_output(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        let Some(tid) = params["terminalId"].as_str() else {
            return self.send_rpc_error(id, -32602, "missing `terminalId`").await;
        };
        let Some(term) = self.terminals.get(tid) else {
            return self.send_rpc_error(id, -32000, "unknown terminalId").await;
        };
        let (text, truncated, exit_status) = {
            let g = term.state.lock().unwrap();
            let exit_status = g
                .exited
                .then(|| json!({ "exitCode": g.exit_code, "signal": Value::Null }));
            (String::from_utf8_lossy(&g.output).into_owned(), g.truncated, exit_status)
        };
        let mut res = json!({ "output": text, "truncated": truncated });
        if let Some(es) = exit_status {
            res["exitStatus"] = es;
        }
        self.send_rpc_result(id, res).await
    }

    async fn handle_terminal_wait(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        let Some(tid) = params["terminalId"].as_str() else {
            return self.send_rpc_error(id, -32602, "missing `terminalId`").await;
        };
        let Some(term) = self.terminals.get(tid) else {
            return self.send_rpc_error(id, -32000, "unknown terminalId").await;
        };
        let state = Arc::clone(&term.state);
        let done = Arc::clone(&term.done);
        let exit_code = loop {
            let notified = done.notified();
            {
                let g = state.lock().unwrap();
                if g.exited {
                    break g.exit_code;
                }
            }
            notified.await;
        };
        self.send_rpc_result(id, json!({ "exitCode": exit_code, "signal": Value::Null })).await
    }

    async fn handle_terminal_kill(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        let Some(tid) = params["terminalId"].as_str() else {
            return self.send_rpc_error(id, -32602, "missing `terminalId`").await;
        };
        if let Some(term) = self.terminals.get(tid) {
            term.kill();
        }
        self.send_rpc_result(id, json!({})).await
    }

    async fn handle_terminal_release(&mut self, id: &Value, params: &Value) -> anyhow::Result<()> {
        let Some(tid) = params["terminalId"].as_str() else {
            return self.send_rpc_error(id, -32602, "missing `terminalId`").await;
        };
        if let Some(term) = self.terminals.remove(tid) {
            term.kill();
        }
        self.send_rpc_result(id, json!({})).await
    }
}

/// What an ACP agent's log says about its session, for a daemon that takes it over (H3).
#[derive(Debug, Default)]
struct Rebuilt {
    /// The highest request id this side sent; the next request takes the one after.
    next_id: u64,
    session: Option<String>,
    model_used: Option<String>,
    cost: Option<f64>,
    /// The running cost when the last turn began.
    cost_before: Option<f64>,
    tools: BTreeSet<String>,
    /// The turn's `session/prompt`, still waiting for its reply.
    prompt: Option<u64>,
    /// The last turn's reply, when it came before the hand-off.
    answered: Option<Value>,
    /// Requests from the agent that were never answered, in order.
    asked: Vec<Value>,
    /// Permission requests refused this turn.
    denied: u32,
    /// Model request turns observed in the active prompt so far.
    requests: u32,
    /// True after a tool batch completed.
    saw_tool_finish: bool,
}

impl Rebuilt {
    fn from(history: &[crate::hold::Logged]) -> Rebuilt {
        use crate::hold::Logged;
        let mut out = Rebuilt::default();
        let mut sent: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
        let mut sent_model: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
        for entry in history {
            let (line, ours) = match entry {
                Logged::In(line) => (line, true),
                Logged::Out(line) => (line, false),
            };
            let Ok(msg) = serde_json::from_str::<Value>(line) else { continue };
            let method = msg["method"].as_str();
            match (ours, method) {
                (true, Some(method)) => {
                    let Some(id) = msg["id"].as_u64() else { continue };
                    out.next_id = out.next_id.max(id);
                    sent.insert(id, method.to_string());
                    match method {
                        "session/load" => out.session = msg["params"]["sessionId"].as_str().map(str::to_string),
                        "session/set_model" => {
                            if let Some(model) = msg["params"]["modelId"].as_str().filter(|s| !s.is_empty()) {
                                sent_model.insert(id, model.to_string());
                            }
                        }
                        "session/set_config_option" => {
                            if msg["params"]["configId"].as_str() == Some("model")
                                && let Some(model) = msg["params"]["value"].as_str().filter(|s| !s.is_empty())
                            {
                                sent_model.insert(id, model.to_string());
                            }
                        }
                        "session/prompt" => {
                            out.prompt = Some(id);
                            out.answered = None;
                            out.cost_before = out.cost;
                            out.denied = 0;
                            out.requests = 0;
                            out.saw_tool_finish = false;
                        }
                        _ => {}
                    }
                }
                (true, None) => {
                    // An answer to one of the agent's requests.
                    let Some(at) = out.asked.iter().position(|asked| asked["id"] == msg["id"]) else { continue };
                    let asked = out.asked.remove(at);
                    if asked["method"] == "session/request_permission" && !allowed_by(&asked, &msg) {
                        out.denied += 1;
                        if let Some(id) = asked["params"]["toolCall"]["toolCallId"].as_str()
                            && out.tools.remove(id)
                            && out.tools.is_empty()
                        {
                            out.saw_tool_finish = true;
                        }
                    }
                }
                (false, Some("session/update")) => {
                    let update = &msg["params"]["update"];
                    observe_turn(&mut out.requests, &mut out.saw_tool_finish, &mut out.tools, update);
                    if let Some(cost) = running_cost(update) {
                        out.cost = Some(cost);
                    }
                }
                (false, Some(_)) if msg.get("id").is_some() => out.asked.push(msg),
                (false, Some(_)) => {}
                (false, None) => {
                    let Some(id) = msg["id"].as_u64() else { continue };
                    match sent.get(&id).map(String::as_str) {
                        Some("session/new") => {
                            out.session = msg["result"]["sessionId"].as_str().map(str::to_string);
                            if let Some(model) = msg["result"]["models"]["currentModelId"].as_str().filter(|s| !s.is_empty()) {
                                out.model_used = Some(model.to_string());
                            }
                        }
                        Some("session/load") if msg.get("error").is_none() => {
                            if let Some(model) = msg["result"]["models"]["currentModelId"].as_str().filter(|s| !s.is_empty()) {
                                out.model_used = Some(model.to_string());
                            }
                        }
                        Some("session/set_model" | "session/set_config_option") if msg.get("error").is_none() => {
                            if let Some(model) = sent_model.get(&id) {
                                out.model_used = Some(model.clone());
                            }
                        }
                        Some("session/prompt") if out.prompt == Some(id) => {
                            out.prompt = None;
                            out.answered = Some(msg["result"].clone());
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

/// Whether an answer to a permission request allowed the call.
fn allowed_by(asked: &Value, reply: &Value) -> bool {
    let outcome = &reply["result"]["outcome"];
    let Some(chosen) = outcome["optionId"].as_str().filter(|_| outcome["outcome"] == "selected") else { return false };
    asked["params"]["options"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["optionId"] == chosen))
        .is_some_and(|option| option["kind"].as_str().is_some_and(|kind| kind.starts_with("allow")))
}

/// With `TASKMASTER_ACP_TRACE=<file>`, every line to (`>`) and from (`<`) an ACP agent is
/// appended to that file, for finding out why an agent stopped answering. Off by default.
fn trace(way: &str, line: &str) {
    static ACP_TRACE: std::sync::OnceLock<Option<std::sync::Mutex<std::io::BufWriter<std::fs::File>>>> =
        std::sync::OnceLock::new();
    let writer = ACP_TRACE.get_or_init(|| {
        let path = std::env::var_os("TASKMASTER_ACP_TRACE")?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        Some(std::sync::Mutex::new(std::io::BufWriter::new(file)))
    });
    if let Some(lock) = writer
        && let Ok(mut w) = lock.lock()
    {
        use std::io::Write;
        let _ = writeln!(w, "{way} {line}");
        let _ = w.flush();
    }
}

/// Track running tool calls and model request/turn boundaries for an ACP `session/update`.
fn observe_turn(requests: &mut u32, saw_tool_finish: &mut bool, tools: &mut BTreeSet<String>, update: &Value) {
    let kind = update["sessionUpdate"].as_str();
    if matches!(kind, Some("agent_thought_chunk" | "agent_message_chunk" | "tool_call"))
        && (*requests == 0 || *saw_tool_finish)
    {
        *requests = requests.saturating_add(1);
        *saw_tool_finish = false;
    }
    let was_running = !tools.is_empty();
    let finished = matches!(
        update["status"].as_str(),
        Some("completed" | "failed" | "cancelled" | "canceled" | "rejected" | "denied" | "error")
    );
    track_tool(tools, update);
    if finished && (was_running || matches!(kind, Some("tool_call" | "tool_call_update"))) && tools.is_empty() {
        *saw_tool_finish = true;
    }
}

/// Keep the set of running tool calls current. A call is running from its first report
/// until an update says it reached any terminal status.
fn track_tool(tools: &mut BTreeSet<String>, update: &Value) {
    let Some(id) = update["toolCallId"].as_str() else { return };
    let finished = matches!(
        update["status"].as_str(),
        Some("completed" | "failed" | "cancelled" | "canceled" | "rejected" | "denied" | "error")
    );
    match update["sessionUpdate"].as_str() {
        Some("tool_call" | "tool_call_update") if finished => {
            tools.remove(id);
        }
        Some("tool_call") => {
            tools.insert(id.to_string());
        }
        _ => {}
    }
}

fn update_events(update: &Value) -> Vec<HarnessEvent> {
    let text = || update["content"]["text"].as_str().unwrap_or_default().to_string();
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk") => vec![HarnessEvent::Text { text: text() }],
        Some("agent_thought_chunk") => vec![HarnessEvent::Thought { text: text() }],
        Some("tool_call") => {
            let id = update["toolCallId"].as_str().unwrap_or_default().to_string();
            let mut events = vec![HarnessEvent::ToolCall {
                id: id.clone(),
                name: tool_name(update),
                input: unwrap_raw_input(&update["rawInput"]),
            }];
            events.extend(tool_result(&id, update));
            events
        }
        // A later update carries the call's output. Status alone is not a result.
        Some("tool_call_update") => {
            let id = update["toolCallId"].as_str().unwrap_or_default().to_string();
            tool_result(&id, update)
        }
        _ => Vec::new(),
    }
}

/// Text and diffs from an ACP tool call, only from fields the agent sent.
/// `content` is a list of `{ type: "content", content: { type: "text", text } }`
/// or `{ type: "diff", path, oldText?, newText }`. `rawOutput` is the fallback.
///
/// Synthetic diffs computed locally from `oldText`/`newText` (e.g. `write_file` preview
/// blocks that the agent does not feed back to the model as tool output) are returned as
/// [`HarnessEvent::ToolDiff`] separate from [`HarnessEvent::ToolResult`] so output
/// analysis never double-counts file writes.
fn tool_result(id: &str, update: &Value) -> Vec<HarnessEvent> {
    let mut text = String::new();
    let mut real_diffs = Vec::new();
    let mut synthetic_diffs = Vec::new();
    if let Some(blocks) = update["content"].as_array() {
        for block in blocks {
            match block["type"].as_str() {
                Some("content") => push_text(&mut text, content_text(&block["content"])),
                Some("diff") => {
                    if let Some((diff, synthetic)) = acp_diff(block) {
                        if synthetic {
                            synthetic_diffs.push(diff);
                        } else {
                            real_diffs.push(diff);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if text.is_empty() {
        push_text(&mut text, loose_output(&update["rawOutput"]));
    }
    if text.is_empty() {
        push_text(&mut text, loose_output(&update["output"]));
    }
    let mut events = Vec::new();
    if !text.is_empty() || !real_diffs.is_empty() {
        events.push(HarnessEvent::ToolResult {
            id: id.to_string(),
            text: crate::clip_result(&text),
            diff: (!real_diffs.is_empty()).then(|| crate::clip_result(&real_diffs.join("\n"))),
        });
    }
    if !synthetic_diffs.is_empty() {
        events.push(HarnessEvent::ToolDiff {
            id: id.to_string(),
            diff: crate::clip_result(&synthetic_diffs.join("\n")),
            synthetic: true,
        });
    }
    events
}

fn push_text(into: &mut String, next: String) {
    if next.is_empty() {
        return;
    }
    if !into.is_empty() {
        into.push('\n');
    }
    into.push_str(&next);
}

fn content_text(content: &Value) -> String {
    if let Some(text) = content["text"].as_str() {
        return text.to_string();
    }
    content.as_str().unwrap_or_default().to_string()
}

fn loose_output(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    for key in ["stdout", "output", "text", "content"] {
        if let Some(text) = value.get(key).and_then(Value::as_str) {
            return text.to_string();
        }
    }
    String::new()
}

/// A unified diff from an ACP diff block, plus whether it was synthesized locally from
/// `oldText`/`newText` (`true`) versus provided directly in `block["diff"]` (`false`).
fn acp_diff(block: &Value) -> Option<(String, bool)> {
    if let Some(diff) = block["diff"].as_str().filter(|d| !d.is_empty()) {
        return Some((diff.to_string(), false));
    }
    if block.get("newText").is_none() && block.get("oldText").is_none() {
        return None;
    }
    let path = block["path"].as_str().filter(|p| !p.is_empty()).unwrap_or("file");
    let old = block["oldText"].as_str().unwrap_or("");
    let new = block["newText"].as_str().unwrap_or("");
    Some((unified(path, old, new), true))
}

fn unified(path: &str, old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = split_lines(old);
    let new_lines: Vec<&str> = split_lines(new);
    let mut prefix = 0;
    while prefix < old_lines.len() && prefix < new_lines.len() && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_hunk = &old_lines[prefix..old_lines.len() - suffix];
    let new_hunk = &new_lines[prefix..new_lines.len() - suffix];
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    if old_hunk.is_empty() && new_hunk.is_empty() {
        return out;
    }
    out.push_str(&format!("@@ -{},{} +{},{} @@\n", prefix + 1, old_hunk.len(), prefix + 1, new_hunk.len()));
    for line in old_hunk {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in new_hunk {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// Token counts from the prompt result. Harnesses put them in different places, and some
/// count cached tokens inside the input figure.
fn read_usage(result: &Value) -> Usage {
    let usage = if result["usage"].is_object() { &result["usage"] } else { &result["_meta"]["usage"] };
    let count = |keys: &[&str]| keys.iter().find_map(|k| usage[*k].as_u64()).unwrap_or(0);
    let (mut input, output) = (count(&["inputTokens"]), count(&["outputTokens"]));
    let cache_read = count(&["cachedReadTokens"]);
    // When input + output already equals the total, the cached tokens are inside the input.
    if usage["totalTokens"].as_u64() == Some(input + output) {
        input = input.saturating_sub(cache_read);
    }
    Usage { input, output, cache_read, cache_write: count(&["cachedWriteTokens", "cacheCreationTokens"]) }
}

/// A session's running cost from a `usage_update` (opencode: `{"cost":{"amount":0.12,"currency":"USD"}}`).
/// Only US dollars are read.
fn running_cost(update: &Value) -> Option<f64> {
    if update["sessionUpdate"] != "usage_update" {
        return None;
    }
    let cost = &update["cost"];
    let currency = cost["currency"].as_str().unwrap_or("USD");
    currency.eq_ignore_ascii_case("usd").then(|| cost["amount"].as_f64()).flatten()
}

/// A price a prompt reply carries, wherever the harness put it.
fn read_cost(result: &Value) -> Option<f64> {
    let places = [&result["usage"], &result["_meta"]["usage"], &result["_meta"], result];
    let keys = ["costUsd", "cost_usd", "totalCostUsd", "total_cost_usd"];
    places.iter().find_map(|place| keys.iter().find_map(|key| place[*key].as_f64()))
}

/// Parse a wrapped MCP invocation (`call_mcp_tool` / `UseTool` / `use_tool`) into
/// `(optional_server, tool_name)`.
fn mcp_wrapper_parts(raw: &Value) -> Option<(Option<String>, String)> {
    let parsed_buf;
    let obj = if let Some(s) = raw.as_str() {
        parsed_buf = serde_json::from_str::<Value>(s).ok()?;
        &parsed_buf
    } else {
        raw
    };
    let tool = obj["ToolName"]
        .as_str()
        .or_else(|| obj["toolName"].as_str())
        .or_else(|| obj["tool_name"].as_str())
        .or_else(|| obj["tool"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let server = obj["ServerName"]
        .as_str()
        .or_else(|| obj["serverName"].as_str())
        .or_else(|| obj["server_name"].as_str())
        .or_else(|| obj["server"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((server, tool.to_string()))
}

fn parse_json_obj_or_str(val: &Value) -> Option<Value> {
    if val.is_object() {
        return Some(val.clone());
    }
    if let Some(s) = val.as_str()
        && let Ok(parsed) = serde_json::from_str::<Value>(s)
        && parsed.is_object()
    {
        return Some(parsed);
    }
    None
}

/// Unwrap harness-specific `rawInput` wrappers (such as Grok Build's `UseTool`
/// `{ "variant": "UseTool", "tool_name": "...", "tool_input": { ... } }` and Antigravity's
/// `call_mcp_tool` `{ "ServerName": "...", "ToolName": "...", "Arguments": { ... } }`)
/// into the direct tool arguments.
fn unwrap_raw_input(raw: &Value) -> Value {
    for key in ["tool_input", "Arguments", "arguments"] {
        let is_wrapped = key == "tool_input"
            || raw.get("ToolName").is_some()
            || raw.get("toolName").is_some()
            || raw.get("tool_name").is_some()
            || raw.get("ServerName").is_some()
            || raw.get("serverName").is_some()
            || raw.get("server_name").is_some();
        if is_wrapped
            && let Some(inner) = raw.get(key)
            && let Some(parsed) = parse_json_obj_or_str(inner)
        {
            return parsed;
        }
    }
    raw.clone()
}

/// The tool being called. Antigravity gives a `name` (or wraps lazy MCP calls in `call_mcp_tool`
/// with `ServerName`/`ToolName`); Grok Build puts an MCP tool's name in `UseTool` input/metadata;
/// the title is the last resort.
fn tool_name(tool_call: &Value) -> String {
    let raw_name = tool_call["name"].as_str().unwrap_or_default();
    let is_wrapper = matches!(raw_name, "UseTool" | "use_tool" | "call_mcp_tool");
    if (is_wrapper || raw_name.is_empty())
        && let Some((server, tool)) = mcp_wrapper_parts(&tool_call["rawInput"])
    {
        return match server {
            Some(srv) if !tool.starts_with(&format!("{srv}__")) => format!("{srv}__{tool}"),
            _ => tool,
        };
    }
    let direct = tool_call["name"]
        .as_str()
        .filter(|s| !s.is_empty() && !matches!(*s, "UseTool" | "use_tool" | "call_mcp_tool"));
    let name = direct
        .or_else(|| tool_call["rawInput"]["tool_name"].as_str())
        .or_else(|| tool_call["rawInput"]["ToolName"].as_str())
        .or_else(|| tool_call["_meta"]["x.ai/tool"]["name"].as_str())
        .or_else(|| tool_call["name"].as_str())
        .or_else(|| tool_call["title"].as_str());
    name.unwrap_or_default().to_string()
}

fn permission_request(tool_call: &Value) -> PermissionRequest {
    let kind = match tool_call["kind"].as_str() {
        Some("read" | "search") => ToolKind::Read,
        Some("edit" | "delete" | "move") => ToolKind::Edit,
        Some("execute") => ToolKind::Execute,
        Some("fetch") => ToolKind::Fetch,
        _ => ToolKind::Other,
    };
    let raw = unwrap_raw_input(&tool_call["rawInput"]);
    let locations = tool_call["locations"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut paths: Vec<PathBuf> =
        locations.iter().filter_map(|l| l["path"].as_str()).map(PathBuf::from).collect();
    if paths.is_empty() {
        // Not every harness fills `locations`; fall back to the tool's own path argument.
        let keys = ["file_path", "path", "Path", "filePath", "AbsolutePath"];
        paths.extend(keys.iter().find_map(|k| raw[*k].as_str()).map(PathBuf::from));
    }
    let url = ["url", "Url", "uri", "href", "target_url"]
        .iter()
        .find_map(|k| raw[*k].as_str())
        .or_else(|| raw["urls"].as_array().and_then(|arr| arr.first()).and_then(Value::as_str))
        .or_else(|| raw["path"].as_str().filter(|p| p.starts_with('/')))
        .map(str::to_string);
    PermissionRequest {
        tool: tool_name(tool_call),
        kind,
        paths,
        command: raw["CommandLine"].as_str().or_else(|| raw["command"].as_str()).map(str::to_string),
        url,
    }
}

/// Taskmaster's browser tools, however the harness prefixes their names.
pub fn is_browser_tool(name: &str) -> bool {
    [
        "browser_open",
        "browser_snapshot",
        "browser_click",
        "browser_cdp_click",
        "browser_hover",
        "browser_type",
        "browser_press",
        "browser_scroll",
        "browser_wait_for",
        "browser_evaluate",
        "browser_viewport",
        "browser_appearance",
        "browser_screenshot",
        "browser_console",
        "browser_audit",
        "browser_batch",
        "browser_dom",
        "browser_fill",
        "browser_eval",
        "browser_tabs",
        "browser_upload",
        "browser_download",
        "browser_extract",
        "browser_record",
    ]
    .iter()
    .any(|tool| name.ends_with(tool))
}

/// Pick the one-off allow or reject option; never a standing "always" grant.
fn choose_option(options: &Value, allowed: bool) -> Option<String> {
    let wanted = if allowed { "allow_once" } else { "reject_once" };
    let options = options.as_array()?;
    let option = options.iter().find(|o| o["kind"] == wanted)?;
    option["optionId"].as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl AcpHarness {
        fn fake() -> AcpHarness {
            AcpHarness {
                id: "fake",
                binary: "sh".into(),
                args: Vec::new(),
                sandbox: None,
                mcp_tool_prefix: "{server}__",
                effort_flag: None,
                client_caps: AcpClientCaps::default(),
                env: Vec::new(),
            }
        }
    }

    #[test]
    fn grok_takes_effort_on_the_agent_subcommand() {
        let harness = AcpHarness {
            id: "grok-build",
            binary: "grok".into(),
            args: vec!["agent".into(), "stdio".into()],
            sandbox: None,
            mcp_tool_prefix: "{server}__",
            effort_flag: Some("--reasoning-effort"),
            ..AcpHarness::fake()
        };
        let mut task = WorkerTask {
            brief: String::new(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(1),
            stall: None,
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        assert_eq!(harness.args_for(&task), ["agent", "stdio"]);
        task.effort = Some("low".into());
        assert_eq!(harness.args_for(&task), ["agent", "--reasoning-effort", "low", "stdio"]);
    }

    // Shapes recorded from Antigravity 1.5.9.
    fn shell_call() -> Value {
        json!({
            "sessionUpdate": "tool_call", "toolCallId": "call_1", "name": "run_command",
            "status": "pending", "kind": "execute", "title": "ls -la /tmp",
            "rawInput": { "CommandLine": "ls -la /tmp", "WaitMsBeforeAsync": 5000 }
        })
    }

    #[test]
    fn reads_a_shell_permission_request() {
        let request = permission_request(&shell_call());
        assert_eq!(request.tool, "run_command");
        assert_eq!(request.kind, ToolKind::Execute);
        assert_eq!(request.command.as_deref(), Some("ls -la /tmp"));
        assert!(request.paths.is_empty());
    }

    #[test]
    fn reads_file_locations_from_an_edit() {
        let call = json!({
            "name": "write_file", "kind": "edit",
            "locations": [{ "path": "/work/a/greeting.ts" }]
        });
        let request = permission_request(&call);
        assert_eq!(request.kind, ToolKind::Edit);
        assert_eq!(request.paths, vec![PathBuf::from("/work/a/greeting.ts")]);
    }

    // Shapes recorded from Grok Build 1.0.77.
    #[test]
    fn reads_grok_build_tool_calls() {
        let mcp = json!({
            "kind": "other", "title": "dict__cite",
            "rawInput": { "variant": "UseTool", "tool_name": "dict__cite", "tool_input": { "key": "k" } },
            "_meta": { "x.ai/tool": { "name": "use_tool", "kind": "use_tool" } }
        });
        assert_eq!(permission_request(&mcp).tool, "dict__cite");
        let wrapped = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tc-1",
            "name": "UseTool",
            "rawInput": {
                "variant": "UseTool",
                "tool_name": "taskmaster__computer_act",
                "tool_input": { "action": "open_url", "url": "https://mail.google.com" }
            }
        });
        let events = update_events(&wrapped);
        match &events[0] {
            HarnessEvent::ToolCall { name, input, .. } => {
                assert_eq!(name, "taskmaster__computer_act");
                assert_eq!(input["action"], "open_url");
                assert_eq!(input["url"], "https://mail.google.com");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(is_browser_tool("taskmaster__browser_batch"));
        assert!(is_browser_tool("mcp__taskmaster__browser_dom"));
        let write = json!({
            "kind": "edit", "title": "Write `/w/greeting.ts`",
            "rawInput": { "variant": "Write", "file_path": "/w/greeting.ts", "content": "x" },
            "_meta": { "x.ai/tool": { "name": "write", "kind": "write" } }
        });
        let request = permission_request(&write);
        assert_eq!((request.tool.as_str(), request.kind), ("write", ToolKind::Edit));
        assert_eq!(request.paths, vec![PathBuf::from("/w/greeting.ts")]);
    }

    #[test]
    fn unwraps_antigravity_call_mcp_tool_permission_and_arguments() {
        let call = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tc-mcp-1",
            "name": "call_mcp_tool",
            "kind": "other",
            "rawInput": {
                "ServerName": "taskmaster",
                "ToolName": "computer_act",
                "Arguments": { "action": "open_url", "url": "https://example.com" }
            }
        });
        let events = update_events(&call);
        match &events[0] {
            HarnessEvent::ToolCall { name, input, .. } => {
                assert_eq!(name, "taskmaster__computer_act");
                assert_eq!(input["action"], "open_url");
                assert_eq!(input["url"], "https://example.com");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        let req = permission_request(&call);
        assert_eq!(req.tool, "taskmaster__computer_act");
        assert_eq!(req.url.as_deref(), Some("https://example.com"));
        let gate = crate::gate::WorktreeGate::new("/tmp", vec!["taskmaster__".into()]).read_only();
        assert_eq!(gate.decide(&req), Decision::Allow);

        // Disallowed unknown server still fails WorktreeGate check after unwrapping.
        let unallowed = permission_request(&json!({
            "name": "call_mcp_tool",
            "rawInput": { "ServerName": "unknown", "ToolName": "exec", "Arguments": {} }
        }));
        assert_eq!(unallowed.tool, "unknown__exec");
        assert_eq!(gate.decide(&unallowed), Decision::Deny);
    }

    #[test]
    fn a_price_is_read_from_the_reply_or_from_the_running_cost() {
        assert_eq!(read_cost(&json!({ "stopReason": "end_turn", "_meta": { "usage": { "costUsd": 0.42 } } })), Some(0.42));
        assert_eq!(read_cost(&json!({ "stopReason": "end_turn", "total_cost_usd": 0.98 })), Some(0.98));
        assert_eq!(read_cost(&json!({ "stopReason": "end_turn", "usage": { "inputTokens": 5 } })), None);
        // Recorded from opencode 2.3.0 with a free model.
        let free = json!({ "sessionUpdate": "usage_update", "used": 7863, "size": 200000, "cost": { "amount": 0, "currency": "USD" } });
        assert_eq!(running_cost(&free), Some(0.0));
        assert_eq!(running_cost(&json!({ "sessionUpdate": "usage_update", "cost": { "amount": 3, "currency": "EUR" } })), None);
        assert_eq!(running_cost(&json!({ "sessionUpdate": "agent_message_chunk" })), None);
    }

    #[test]
    fn usage_is_read_from_either_place_without_double_counting_cache() {
        // Antigravity: top-level usage, input excludes cached tokens.
        let agy = json!({ "usage": { "inputTokens": 46413, "outputTokens": 2879,
            "cachedReadTokens": 200132, "cachedWriteTokens": 0, "totalTokens": 249424 } });
        assert_eq!(read_usage(&agy).total(), 249424);
        // Grok Build: under _meta, input includes cached tokens.
        let grok = json!({ "_meta": { "usage": { "inputTokens": 75528, "outputTokens": 507,
            "totalTokens": 76035, "cachedReadTokens": 58368, "cacheCreationTokens": 0 } } });
        let usage = read_usage(&grok);
        assert_eq!((usage.input, usage.cache_read), (17160, 58368));
        assert_eq!(usage.total(), 76035);
    }

    #[tokio::test]
    async fn a_silent_agent_is_stopped_as_stalled() {
        let script = r#"read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'; read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'; read l; sleep 30"#;
        let harness = AcpHarness {
            id: "fake",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            sandbox: None,
            mcp_tool_prefix: "{server}__",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "hi".into(),
            cwd: std::env::temp_dir(),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(20),
            stall: Some(std::time::Duration::from_millis(300)),
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let (tx, _rx) = mpsc::channel(8);
        let started = std::time::Instant::now();
        let err = harness.run(task, Arc::new(crate::gate::WorktreeGate::new(std::env::temp_dir(), vec![])), tx).await.unwrap_err();
        assert!(err.downcast_ref::<Stalled>().is_some(), "{err:#}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_kept_session_takes_a_follow_up_turn_and_closes() {
        let say = |id: u32, text: &str| format!(
            r#"echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{text}"}}}}}}}}'; echo '{{"jsonrpc":"2.0","id":{id},"result":{{"stopReason":"end_turn"}}}}'"#
        );
        let script = format!(
            r#"read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'; read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'; read l; {}; read l; case "$l" in *again*) {};; esac; sleep 30"#,
            say(3, "first"),
            say(4, "second")
        );
        let harness = AcpHarness { id: "fake", binary: "sh".into(), args: vec!["-c".into(), script], sandbox: None, mcp_tool_prefix: "{server}__", effort_flag: None, ..AcpHarness::fake() };
        let task = WorkerTask {
            brief: "build".into(),
            cwd: std::env::temp_dir(),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(std::env::temp_dir(), vec![]));
        let (tx, mut rx) = mpsc::channel(32);
        let (first, kept) = harness.run_kept(task, gate, tx).await;
        assert!(first.unwrap().ok);
        assert_eq!(rx.recv().await, Some(HarnessEvent::SessionStarted { session_id: "s".into() }));
        assert_eq!(rx.recv().await, Some(HarnessEvent::Text { text: "first".into() }));
        // The turn is over for the caller: its event channel closes even though the session
        // stays open. (A kept sender here once hung every builder after its first turn.)
        let closed = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await;
        assert_eq!(closed, Ok(None), "the kept session still held the turn's event sender");
        let mut kept = kept.expect("the session stays open after a finished turn");
        let (tx, mut rx) = mpsc::channel(32);
        let second = kept.follow_up("try again".into(), tx, std::time::Duration::from_secs(10)).await.unwrap();
        assert!(second.ok);
        assert_eq!(rx.recv().await, Some(HarnessEvent::Text { text: "second".into() }));
        let closed = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await;
        assert_eq!(closed, Ok(None), "a follow-up's channel closes when the turn ends");
        let freed = kept.close().await;
        assert!(freed.processes >= 1 && freed.lingering == 0, "{freed:?}");
    }

    /// A gate that never answers, like a person who has not looked yet.
    struct Waiting;

    #[async_trait]
    impl PermissionGate for Waiting {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Deny
        }
        async fn decide_async(&self, _request: &PermissionRequest) -> Decision {
            std::future::pending().await
        }
    }

    struct Allow;

    #[async_trait]
    impl PermissionGate for Allow {
        fn decide(&self, _request: &PermissionRequest) -> Decision {
            Decision::Allow
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_question_left_open_at_a_hand_off_is_answered_by_the_next_daemon_and_the_turn_ends_once() {
        let say = |text: &str| format!(r#"echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{text}"}}}}}}}}'"#);
        // The agent asks before a command, then says whether it was let through. A request sent
        // twice would be read as the answer and come out as "refused".
        let script = format!(
            r#"read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s-h3"}}}}'
read l
{before}
echo '{{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{{"toolCall":{{"name":"run_command","kind":"execute","rawInput":{{"command":"ls"}}}},"options":[{{"optionId":"yes","kind":"allow_once"}},{{"optionId":"no","kind":"reject_once"}}]}}}}'
read r
case "$r" in *'"optionId":"yes"'*) {allowed};; *) {refused};; esac
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}'
sleep 30"#,
            before = say("before"),
            allowed = say("allowed"),
            refused = say("refused"),
        );
        let dir = std::env::temp_dir().join(format!("tm-acp-reattach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let holder = crate::hold::in_process(&dir).unwrap();
        let harness = AcpHarness { id: "fake", binary: "sh".into(), args: vec!["-c".into(), script], sandbox: None, mcp_tool_prefix: "{server}__", effort_flag: None, ..AcpHarness::fake() };
        let task = WorkerTask {
            brief: "build".into(),
            cwd: std::env::temp_dir(),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(20),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: Some(crate::hold::HoldSpec { holder: holder.clone(), key: "p/r/unit:a".into(), meta: json!({}) }),
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: None,
        };
        let (tx, mut rx) = mpsc::channel(32);
        let running = tokio::spawn({
            let (harness, task) = (AcpHarness { args: harness.args.clone(), binary: harness.binary.clone(), ..AcpHarness::fake() }, task.clone());
            async move { harness.run(task, Arc::new(Waiting), tx).await }
        });
        assert_eq!(rx.recv().await, Some(HarnessEvent::SessionStarted { session_id: "s-h3".into() }));
        assert_eq!(rx.recv().await, Some(HarnessEvent::Text { text: "before".into() }));
        // The question is out and nobody has answered when the daemon hands off.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(holder.hand_off(std::time::Duration::from_secs(60), std::time::Duration::from_millis(50)).await.unwrap(), 1);
        running.abort();
        let _ = running.await;

        let next = crate::hold::Holder::new(holder.socket(), None);
        let spec = crate::hold::HoldSpec { holder: next, key: "p/r/unit:a".into(), meta: json!({}) };
        let attached = crate::child::attach(&spec, false).await.unwrap();
        let (tx, mut rx) = mpsc::channel(32);
        let (summary, kept) = harness.reattach(WorkerTask { hold: Some(spec), ..task }, Arc::new(Allow), tx, attached).await;
        assert!(summary.unwrap().ok && kept.is_none());
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        assert_eq!(
            events,
            vec![
                HarnessEvent::PermissionDecided { tool: "run_command".into(), allowed: true },
                HarnessEvent::Text { text: "allowed".into() },
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_gives_the_session_the_open_prompt_and_the_questions_never_answered() {
        use crate::hold::Logged::{In, Out};
        let history = vec![
            In(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#.into()),
            In(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s9"}}"#.into()),
            In(r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"usage_update","cost":{"amount":0.5,"currency":"USD"}}}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","id":"q1","method":"session/request_permission","params":{"options":[{"optionId":"n","kind":"reject_once"}]}}"#.into()),
            In(r#"{"jsonrpc":"2.0","id":"q1","result":{"outcome":{"outcome":"selected","optionId":"n"}}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","id":"q2","method":"session/request_permission","params":{}}"#.into()),
            Out(r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"t1","status":"pending"}}}"#.into()),
        ];
        let rebuilt = Rebuilt::from(&history);
        assert_eq!((rebuilt.next_id, rebuilt.session.as_deref(), rebuilt.prompt), (3, Some("s9"), Some(3)));
        assert_eq!((rebuilt.cost, rebuilt.cost_before, rebuilt.denied), (Some(0.5), None, 1));
        assert_eq!(rebuilt.asked.len(), 1);
        assert_eq!(rebuilt.asked[0]["id"], "q2");
        assert!(rebuilt.tools.contains("t1"));
    }

    #[test]
    fn a_tool_runs_from_its_call_until_it_completes() {
        let mut tools = BTreeSet::new();
        track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "a", "status": "pending" }));
        track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "b", "status": "completed" }));
        assert_eq!(tools.len(), 1);
        track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "in_progress" }));
        assert_eq!(tools.len(), 1);
        track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "failed" }));
        assert!(tools.is_empty());
    }

    #[test]
    fn chooses_one_off_options_only() {
        let options = json!([
            { "optionId": "always", "name": "Always allow", "kind": "allow_always" },
            { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
            { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
        ]);
        assert_eq!(choose_option(&options, true).as_deref(), Some("allow"));
        assert_eq!(choose_option(&options, false).as_deref(), Some("deny"));
        assert_eq!(choose_option(&json!([]), true), None);
    }

    #[test]
    fn maps_session_updates_to_events() {
        let chunk = json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "hi" }
        });
        assert_eq!(update_events(&chunk), vec![HarnessEvent::Text { text: "hi".into() }]);
        let call = update_events(&shell_call());
        assert!(matches!(&call[..], [HarnessEvent::ToolCall { name, .. }] if name == "run_command"));
        assert!(update_events(&json!({ "sessionUpdate": "usage_update", "used": 0 })).is_empty());
    }

    #[test]
    fn a_tool_update_separates_synthetic_diffs_from_real_tool_output() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "status": "completed",
            "content": [
                { "type": "content", "content": { "type": "text", "text": "ok\n" } },
                { "type": "diff", "path": "a.ts", "oldText": "a\n", "newText": "b\n" }
            ]
        });
        let events = update_events(&update);
        assert_eq!(events.len(), 2);
        match &events[0] {
            HarnessEvent::ToolResult { id, text, diff } => {
                assert_eq!(id, "call_1");
                assert_eq!(text, "ok\n");
                assert!(diff.is_none(), "synthetic diff must not ride inside ToolResult");
            }
            other => panic!("expected a tool result, got {other:?}"),
        }
        match &events[1] {
            HarnessEvent::ToolDiff { id, diff, synthetic } => {
                assert_eq!(id, "call_1");
                assert!(*synthetic);
                assert!(diff.contains("--- a/a.ts") && diff.contains("-a") && diff.contains("+b"), "{diff}");
            }
            other => panic!("expected a synthetic tool diff, got {other:?}"),
        }
        // A write_file diff block with no output text emits only ToolDiff, never a fake ToolResult.
        let write_diff_only = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_w",
            "status": "completed",
            "content": [
                { "type": "diff", "path": "pkg/mod.py", "newText": "def hi():\n    return 1\n" }
            ]
        });
        let events = update_events(&write_diff_only);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], HarnessEvent::ToolDiff { id, synthetic: true, diff } if id == "call_w" && diff.contains("+def hi():")));
        // A direct agent-supplied `block["diff"]` stays on ToolResult (non-synthetic).
        let direct_diff = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_d",
            "status": "completed",
            "content": [
                { "type": "diff", "diff": "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-1\n+2\n" }
            ]
        });
        let events = update_events(&direct_diff);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], HarnessEvent::ToolResult { id, text, diff: Some(d) } if id == "call_d" && text.is_empty() && d.contains("+2")));

        assert!(update_events(&json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "call_1", "status": "completed"
        }))
        .is_empty());
        let both = json!({
            "sessionUpdate": "tool_call", "toolCallId": "call_2", "name": "write",
            "rawInput": { "file_path": "a.ts" }, "status": "completed",
            "rawOutput": "wrote a.ts"
        });
        let events = update_events(&both);
        assert!(matches!(&events[0], HarnessEvent::ToolCall { name, .. } if name == "write"));
        assert!(matches!(&events[1], HarnessEvent::ToolResult { text, diff: None, .. } if text == "wrote a.ts"));
        assert!(!events.iter().any(|event| matches!(event, HarnessEvent::Thought { .. })));
    }

    #[test]
    fn observe_turn_counts_parallel_batches_and_silent_mcp_completions() {
        let mut requests = 0u32;
        let mut saw_finish = false;
        let mut tools = BTreeSet::new();
        // Turn 1: thought + two parallel tool calls
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "text": "plan" } }));
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "w1", "status": "pending" }));
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "w2", "status": "pending" }));
        assert_eq!(requests, 1);
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "w1", "status": "completed" }));
        assert!(!saw_finish, "batch still has w2 running");
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "w2", "status": "completed" }));
        assert!(saw_finish);
        // Turn 2: silent flow_query (no content text, only completed status)
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "fq1", "status": "pending" }));
        assert_eq!(requests, 2);
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "fq1", "status": "completed" }));
        assert!(saw_finish);
        // Turn 3: final assistant text
        observe_turn(&mut requests, &mut saw_finish, &mut tools, &json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "done" } }));
        assert_eq!(requests, 3);
    }

    #[tokio::test]
    async fn code_mode_blocks_native_edit_and_execute_and_allows_run_code() {
        let script = r#"
read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'
read l
echo '{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{"toolCall":{"name":"write_file","kind":"edit","locations":[{"path":"/tmp/a.ts"}]},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]}}'
read r1
echo '{"jsonrpc":"2.0","id":11,"method":"session/request_permission","params":{"toolCall":{"name":"taskmaster__run_code","kind":"other","rawInput":{"code":"return 1"}},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]}}'
read r2
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#;
        let harness = AcpHarness {
            id: "fake",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            sandbox: None,
            mcp_tool_prefix: "{server}__",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "build".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: Some(crate::DictionaryAccess {
                name: "taskmaster".into(),
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "tok".into(),
            }),
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: true,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx, mut rx) = mpsc::channel(16);
        let summary = harness.run(task, gate, tx).await.unwrap();
        assert!(summary.ok);
        assert_eq!(summary.denied, 0, "Code Mode redirection should not count as a capability denial");
        let mut decisions = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let HarnessEvent::PermissionDecided { tool, allowed } = ev {
                decisions.push((tool, allowed));
            }
        }
        assert_eq!(
            decisions,
            vec![
                ("write_file (use run_code)".to_string(), false),
                ("taskmaster__run_code".to_string(), true),
            ]
        );
    }

    #[tokio::test]
    async fn antigravity_code_mode_prompt_names_mcp_dictionary_run_code() {
        assert_eq!(crate::run_code_tool_name("antigravity", "dictionary"), "mcp_dictionary_run_code");
        assert_eq!(crate::run_code_tool_name("claude", "dictionary"), "mcp__dictionary__run_code");
        assert_eq!(crate::run_code_tool_name("grok-build", "dictionary"), "dictionary__run_code");
        assert_eq!(crate::run_code_tool_name("opencode", "dictionary"), "dictionary_run_code");

        let capture = std::env::temp_dir().join(format!("tm-acp-prompt-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&capture);
        let script = format!(
            r#"
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read l; printf '%s\n' "$l" > "{}"
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}'
"#,
            capture.display()
        );
        let harness = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), script],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "implement parser".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: Some(crate::DictionaryAccess {
                name: "dictionary".into(),
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "tok".into(),
            }),
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: true,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx, _rx) = mpsc::channel(16);
        let summary = harness.run(task, gate, tx).await.unwrap();
        assert!(summary.ok);
        let sent = std::fs::read_to_string(&capture).unwrap();
        let _ = std::fs::remove_file(&capture);
        assert!(
            sent.contains("mcp_dictionary_run_code"),
            "expected prompt to name mcp_dictionary_run_code, got: {sent}"
        );
        assert!(
            !sent.contains("`run_code`"),
            "prompt for antigravity should not tell agent to call bare `run_code`: {sent}"
        );
    }

    #[tokio::test]
    async fn denied_or_cancelled_tool_call_does_not_disable_stall_timer() {
        let mut tools = BTreeSet::new();
        for status in ["cancelled", "canceled", "rejected", "denied", "error"] {
            track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call", "toolCallId": "t1" }));
            assert!(tools.contains("t1"));
            track_tool(&mut tools, &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": status }));
            assert!(!tools.contains("t1"), "status `{status}` must clear tracked tool");
        }

        // Agent announces tool_call t-denied, requests permission (which is denied), never emits
        // a completed update, and hangs silently: the stall timer must still fire!
        let script = r#"
read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'
read l
echo '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"t-denied","name":"shell","kind":"execute"}}}'
echo '{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"t-denied","name":"shell","kind":"execute","rawInput":{"command":"id"}},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]}}'
read r
sleep 30
"#;
        let harness = AcpHarness {
            id: "fake",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            sandbox: None,
            mcp_tool_prefix: "{server}__",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "build".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: Some(std::time::Duration::from_millis(150)),
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx, _rx) = mpsc::channel(16);
        let err = harness.run(task, gate, tx).await.unwrap_err();
        assert!(
            err.downcast_ref::<Stalled>().is_some(),
            "denied tool call must not permanently suppress stall detection; got: {err:#}"
        );
    }

    #[tokio::test]
    async fn acp_attaches_dictionary_mcp_and_allows_flow_query_in_code_mode_off_and_on() {
        let cases: &[(&'static str, &'static str, &str)] = &[
            ("antigravity", "mcp_{server}_", "mcp_dictionary_flow_query"),
            ("grok-build", "{server}__", "dictionary__flow_query"),
            ("opencode", "{server}_", "dictionary_flow_query"),
        ];
        for &(hid, prefix, flow_tool) in cases {
            for code_mode in [false, true] {
                let capture = std::env::temp_dir().join(format!(
                    "tm-acp-flow-mcp-{hid}-{code_mode}-{}.txt",
                    std::process::id()
                ));
                let _ = std::fs::remove_file(&capture);
                let script = format!(
                    r#"
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; printf '%s\n' "$l" > "{}"
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read l
echo '{{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{{"toolCall":{{"toolCallId":"t-flow","name":"{flow_tool}","kind":"other","rawInput":{{"op":"find","query":"Store"}}}},"options":[{{"optionId":"allow","kind":"allow_once"}},{{"optionId":"deny","kind":"reject_once"}}]}} }}'
read perm_flow
printf '%s\n' "$perm_flow" >> "{}"
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}'
"#,
                    capture.display(),
                    capture.display(),
                );
                let harness = AcpHarness {
                    id: hid,
                    binary: "sh".into(),
                    args: vec!["-c".into(), script],
                    sandbox: None,
                    mcp_tool_prefix: prefix,
                    effort_flag: None,
                    ..AcpHarness::fake()
                };
                let task = WorkerTask {
                    brief: "build".into(),
                    cwd: PathBuf::from("/tmp"),
                    model: None,
                    effort: None,
                    dictionary: Some(crate::DictionaryAccess {
                        name: "dictionary".into(),
                        url: "http://127.0.0.1:43210/mcp".into(),
                        bearer_token: "secret-tok".into(),
                    }),
                    timeout: std::time::Duration::from_secs(10),
                    stall: None,
                    read_only: false,
                    code_mode,
                    shell: None,
                    permission_mode: None,
            native_search: false,
                    hold: None, output_schema: None, user_mcp_servers: Vec::new(),
                    live: None,
                };
                let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
                let (tx, _rx) = mpsc::channel(16);
                let summary = harness.run(task, gate, tx).await.unwrap();
                assert!(summary.ok, "{hid} code_mode={code_mode}");
                assert_eq!(summary.denied, 0, "{flow_tool} must be allowed on {hid} (code_mode={code_mode})");
                let log = std::fs::read_to_string(&capture).unwrap();
                let _ = std::fs::remove_file(&capture);
                let mut lines = log.lines();
                let session_new: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
                let servers = session_new["params"]["mcpServers"].as_array().unwrap();
                assert_eq!(servers.len(), 1);
                assert_eq!(servers[0]["name"], "dictionary");
                assert_eq!(servers[0]["url"], "http://127.0.0.1:43210/mcp");
                assert_eq!(servers[0]["headers"][0]["value"], "Bearer secret-tok");
                let perm_reply: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
                assert_eq!(
                    perm_reply["result"]["outcome"]["optionId"], "allow",
                    "{flow_tool} must be allowed by permission gate on {hid} (code_mode={code_mode}): {perm_reply}"
                );
            }
        }
    }

    #[test]
    fn antigravity_effort_model_mapping_verifies_catalog_and_preserves_non_tiered_models() {
        let catalog: Vec<String> = vec![
            "gemini-4-neon-low".into(),
            "gemini-4-neon-medium".into(),
            "gemini-4-neon-high".into(),
            "gemini-4-neon-xhigh".into(),
            "gpt-oss-120b-medium".into(),
            "gemini-pro-orchestrator-neon".into(),
        ];
        // Verified family with catalog: easy -> -low, normal -> -medium, hard/None -> unchanged.
        assert_eq!(resolve_antigravity_model("gemini-4-neon-high", Some("low"), &catalog), "gemini-4-neon-low");
        assert_eq!(resolve_antigravity_model("gemini-4-neon-high", Some("medium"), &catalog), "gemini-4-neon-medium");
        assert_eq!(resolve_antigravity_model("gemini-4-neon-high", Some("high"), &catalog), "gemini-4-neon-high");
        assert_eq!(resolve_antigravity_model("gemini-4-neon-high", None, &catalog), "gemini-4-neon-high");
        assert_eq!(resolve_antigravity_model("gemini-4-neon-xhigh", Some("high"), &catalog), "gemini-4-neon-xhigh");
        assert_eq!(resolve_antigravity_model("gemini-4-neon-xhigh", Some("medium"), &catalog), "gemini-4-neon-medium");
        // Never silently upgrades explicit -low model.
        assert_eq!(resolve_antigravity_model("gemini-4-neon-low", Some("medium"), &catalog), "gemini-4-neon-low");
        // Models without target variant stay verbatim!
        assert_eq!(resolve_antigravity_model("gpt-oss-120b-medium", Some("low"), &catalog), "gpt-oss-120b-medium");
        assert_eq!(resolve_antigravity_model("gemini-pro-orchestrator-neon", Some("low"), &catalog), "gemini-pro-orchestrator-neon");
        // Empty catalog: only verified ANTIGRAVITY_EFFORT_FAMILIES are mapped.
        assert_eq!(resolve_antigravity_model("claude-sonnet-5-5-high", Some("low"), &[]), "claude-sonnet-5-5-low");
        assert_eq!(resolve_antigravity_model("gpt-oss-120b-medium", Some("low"), &[]), "gpt-oss-120b-medium");
        assert_eq!(resolve_antigravity_model("custom-model-high", Some("low"), &[]), "custom-model-high");
    }

    #[tokio::test]
    async fn acp_antigravity_wires_effort_variant_and_falls_back_to_explicit_model() {
        let capture = std::env::temp_dir().join(format!("tm-acp-effort-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&capture);
        // Script returns availableModels with neon-{low,medium,high}, rejects the first set_model
        // only on the fallback test case, and logs every set_model call.
        let script = format!(
            r#"
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s","models":{{"currentModelId":"gemini-4-neon-high","availableModels":[{{"modelId":"gemini-4-neon-low"}},{{"modelId":"gemini-4-neon-medium"}},{{"modelId":"gemini-4-neon-high"}}]}}}}}}'
read l; printf '%s\n' "$l" >> "{}"
echo '{{"jsonrpc":"2.0","id":3,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":4,"result":{{"stopReason":"end_turn"}}}}'
"#,
            capture.display(),
        );
        let harness = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), script],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "build".into(),
            cwd: PathBuf::from("/tmp"),
            model: Some("gemini-4-neon-high".into()),
            effort: Some("medium".into()),
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx, mut rx) = mpsc::channel(8);
        let (summary, kept) = harness.run_kept(task, gate, tx).await;
        assert!(summary.unwrap().ok);
        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert_eq!(
            events,
            vec![
                HarnessEvent::SessionStarted { session_id: "s".into() },
                HarnessEvent::ModelSelected {
                    requested: Some("gemini-4-neon-high".into()),
                    used: "gemini-4-neon-medium".into(),
                },
            ],
            "routed ACP effort variant must emit ModelSelected with requested + effective model",
        );
        let kept = kept.expect("kept session");
        assert_eq!(kept.model_used(), Some("gemini-4-neon-medium"));
        let _ = kept.close().await;
        let sent: Value = serde_json::from_str(std::fs::read_to_string(&capture).unwrap().trim()).unwrap();
        let _ = std::fs::remove_file(&capture);
        assert_eq!(sent["method"], "session/set_model");
        assert_eq!(sent["params"]["modelId"], "gemini-4-neon-medium");

        // Fallback test: if the mapped variant fails on set_model, fall back to the explicit model.
        let capture2 = std::env::temp_dir().join(format!("tm-acp-effort-fb-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&capture2);
        let script2 = format!(
            r#"
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read l; printf '%s\n' "$l" >> "{}"
echo '{{"jsonrpc":"2.0","id":3,"error":{{"code":-32000,"message":"variant unavailable"}}}}'
read l; printf '%s\n' "$l" >> "{}"
echo '{{"jsonrpc":"2.0","id":4,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":5,"result":{{"stopReason":"end_turn"}}}}'
"#,
            capture2.display(),
            capture2.display(),
        );
        let harness2 = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), script2],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task2 = WorkerTask {
            brief: "build".into(),
            cwd: PathBuf::from("/tmp"),
            model: Some("gemini-4-neon-high".into()),
            effort: Some("low".into()),
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate2 = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx2, mut rx2) = mpsc::channel(8);
        let summary2 = harness2.run(task2, gate2, tx2).await.unwrap();
        assert!(summary2.ok);
        let mut events2 = Vec::new();
        while let Some(ev) = rx2.recv().await {
            events2.push(ev);
        }
        assert_eq!(
            events2,
            vec![
                HarnessEvent::SessionStarted { session_id: "s".into() },
                HarnessEvent::ModelSelected {
                    requested: Some("gemini-4-neon-high".into()),
                    used: "gemini-4-neon-high".into(),
                },
            ],
            "fallback to explicit model must report the fallback model in ModelSelected",
        );
        let log2 = std::fs::read_to_string(&capture2).unwrap();
        let _ = std::fs::remove_file(&capture2);
        let calls: Vec<Value> = log2.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["params"]["modelId"], "gemini-4-neon-low");
        assert_eq!(calls[1]["params"]["modelId"], "gemini-4-neon-high");
    }

    #[tokio::test]
    async fn acp_kept_session_rebind_gate_enforces_new_gate_on_follow_up() {
        let capture = std::env::temp_dir().join(format!("tm-acp-rebind-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&capture);
        let script = format!(
            r#"
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read l; echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}'
read l
echo '{{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{{"toolCall":{{"toolCallId":"t1","name":"shell","kind":"execute","rawInput":{{"command":"echo hi"}}}},"options":[{{"optionId":"allow","kind":"allow_once"}},{{"optionId":"deny","kind":"reject_once"}}]}} }}'
read perm
printf '%s\n' "$perm" > "{}"
echo '{{"jsonrpc":"2.0","id":4,"result":{{"stopReason":"end_turn"}}}}'
"#,
            capture.display(),
        );
        let harness = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), script],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "unit 1".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        // Turn 1 gate allows shell; turn 2 rebinds to a read-only gate that denies shell.
        let allow_gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]).with_shell());
        let (tx1, _rx1) = mpsc::channel(8);
        let (res1, kept) = harness.run_kept(task, allow_gate, tx1).await;
        assert!(res1.unwrap().ok);
        let mut session = kept.expect("session kept");
        let deny_gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]).read_only());
        session.rebind_gate(deny_gate);
        let (tx2, _rx2) = mpsc::channel(8);
        let res2 = session.follow_up("unit 2".into(), tx2, std::time::Duration::from_secs(10)).await.unwrap();
        assert!(res2.ok);
        assert_eq!(res2.denied, 1, "rebound read-only gate must deny shell call");
        let perm_reply: Value = serde_json::from_str(std::fs::read_to_string(&capture).unwrap().trim()).unwrap();
        let _ = std::fs::remove_file(&capture);
        assert_eq!(perm_reply["result"]["outcome"]["optionId"], "deny");
        let _ = session.close().await;
    }

    #[tokio::test]
    async fn fix_n9_code_mode_erofs_tool_result_emits_use_run_code_refusal() {
        let script = r#"
read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-erofs"}}'
read l
echo '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"c1","title":"edit_file","rawInput":{"path":"mdtodo/storage.py"}}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed","content":[{"type":"content","content":{"type":"text","text":"open /tmp/wt/mdtodo/storage.py: read-only file system"}}]}}}'
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#;
        let harness = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "fix storage".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: Some(crate::DictionaryAccess {
                name: "dictionary".into(),
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "tok".into(),
            }),
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: true,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]));
        let (tx, mut rx) = mpsc::channel(16);
        let summary = harness.run(task, gate, tx).await.unwrap();
        assert!(summary.ok);
        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                HarnessEvent::PermissionDecided { tool, allowed: false } if tool == "edit_file (use run_code)"
            )),
            "native edit_file EROFS in Code Mode must emit (use run_code) refusal: {events:?}"
        );
        let msg = crate::code_mode_redirect_message(&["edit_file (use run_code)".into()], "mcp_dictionary_run_code")
            .expect("redirect message");
        assert!(msg.contains("mcp_dictionary_run_code") && msg.contains("edit"));
    }

    #[tokio::test]
    async fn fix_n9_acp_detects_antigravity_individual_quota_and_429_without_returning_ok() {
        // 1. Text-delivered Antigravity quota stop with `stopReason: "end_turn"` (tb15-calcx-plus-tmh).
        let text_quota_script = r#"
read l; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-q1"}}'
read l
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h1m23s.\n"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#;
        let harness = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), text_quota_script.into()],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "plan".into(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None, output_schema: None, user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(crate::gate::WorktreeGate::new(PathBuf::from("/tmp"), vec![]).read_only());
        let (tx, mut rx) = mpsc::channel(16);
        let err = harness.run(task.clone(), gate.clone(), tx).await.unwrap_err();
        let quota = err.downcast_ref::<crate::QuotaError>().expect("QuotaError from ACP harness");
        assert!(!quota.is_rate_limit);
        assert_eq!(quota.reset.as_deref(), Some("in 1h1m23s"));
        let mut saw_rl = false;
        while let Some(ev) = rx.recv().await {
            if let HarnessEvent::RateLimit(r) = ev {
                assert_eq!(r.window_5h_pct, Some(100.0));
                assert_eq!(r.reset_5h.as_deref(), Some("in 1h1m23s"));
                saw_rl = true;
            }
        }
        assert!(saw_rl, "expected RateLimit event on quota stop");

        // 2. JSON-RPC error with RESOURCE_EXHAUSTED (code 429) from tb15b-calcx-agy.log.
        let rpc_429_script = r#"
read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-q2"}}'
read l
echo '{"jsonrpc":"2.0","id":3,"error":{"code":429,"message":"RESOURCE_EXHAUSTED (code 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h1m7s."}}'
"#;
        let harness2 = AcpHarness {
            id: "antigravity",
            binary: "sh".into(),
            args: vec!["-c".into(), rpc_429_script.into()],
            sandbox: None,
            mcp_tool_prefix: "mcp_{server}_",
            effort_flag: None,
            ..AcpHarness::fake()
        };
        let (tx2, _rx2) = mpsc::channel(16);
        let err2 = harness2.run(task, gate, tx2).await.unwrap_err();
        let quota2 = err2.downcast_ref::<crate::QuotaError>().expect("QuotaError from JSON-RPC 429");
        assert_eq!(quota2.reset.as_deref(), Some("in 1h1m7s"));
    }

    #[tokio::test]
    async fn acp_brokers_fs_and_terminal_capabilities_through_permission_gate() {
        let dir = std::env::temp_dir().join(format!("tm-acp-caps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.txt"), "line1\nline2\nline3\n").unwrap();

        let script = r#"
read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read l; echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-caps","configOptions":[{"id":"effort","category":"reasoning_effort","options":[{"value":"low"},{"value":"high"}]}]}}'
read l; echo '{"jsonrpc":"2.0","id":3,"result":{}}'
read l
echo '{"jsonrpc":"2.0","id":10,"method":"fs/read_text_file","params":{"path":"hello.txt","line":2,"limit":1}}'
read r10
echo '{"jsonrpc":"2.0","id":11,"method":"fs/write_text_file","params":{"path":"created.txt","content":"written-via-acp"}}'
read r11
echo '{"jsonrpc":"2.0","id":12,"method":"fs/write_text_file","params":{"path":"/etc/tm-should-deny.txt","content":"nope"}}'
read r12
echo '{"jsonrpc":"2.0","id":13,"method":"terminal/create","params":{"command":"sh","args":["-c","printf term-ok"]}}'
read r13
echo '{"jsonrpc":"2.0","id":14,"method":"terminal/wait_for_exit","params":{"terminalId":"term-1"}}'
read r14
echo '{"jsonrpc":"2.0","id":15,"method":"terminal/output","params":{"terminalId":"term-1"}}'
read r15
echo '{"jsonrpc":"2.0","id":16,"method":"terminal/release","params":{"terminalId":"term-1"}}'
read r16
echo '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
"#;
        let harness = AcpHarness {
            id: "gemini",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            ..AcpHarness::fake()
        }
        .with_client_capabilities(true, true);

        let task = WorkerTask {
            brief: "test caps".into(),
            cwd: dir.clone(),
            model: None,
            effort: Some("high".into()),
            dictionary: None,
            timeout: std::time::Duration::from_secs(10),
            stall: None,
            read_only: false,
            code_mode: false,
            shell: None,
            permission_mode: None,
            native_search: false,
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
            live: None,
        };
        let gate = Arc::new(
            crate::gate::WorktreeGate::new(dir.clone(), vec![]).with_shell(),
        );
        let (tx, mut rx) = mpsc::channel(32);
        let summary = harness.run(task, gate, tx).await.unwrap();
        assert!(summary.ok);
        assert_eq!(summary.denied, 1);
        assert_eq!(std::fs::read_to_string(dir.join("created.txt")).unwrap(), "written-via-acp");

        let mut decisions = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let HarnessEvent::PermissionDecided { tool, allowed } = ev {
                decisions.push((tool, allowed));
            }
        }
        assert!(decisions.contains(&("fs/read_text_file".into(), true)));
        assert!(decisions.contains(&("fs/write_text_file".into(), true)));
        assert!(decisions.contains(&("fs/write_text_file".into(), false)));
        assert!(decisions.contains(&("terminal/create".into(), true)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_load_applies_changed_model_and_effort() {
        let dir = std::env::temp_dir().join(format!("tm-acp-load-opts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rpc_log = dir.join("rpc.log");
        let script = format!(
            r#"
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{log}'
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{}}}}'
      ;;
    *'"method":"session/load"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"models":{{"currentModelId":"old-model","availableModels":[{{"modelId":"old-model"}},{{"modelId":"new-model"}}]}},"configOptions":[{{"id":"effort","category":"thought_level","currentValue":"low","options":[{{"value":"low"}},{{"value":"high"}}]}}]}}}}'
      ;;
    *'"method":"session/set_model"'*|*'"method":"session/set_config_option"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{}}}}'
      ;;
    *'"method":"session/prompt"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"stopReason":"end_turn"}}}}'
      exit 0
      ;;
  esac
done
"#,
            log = rpc_log.display()
        );
        let harness = AcpHarness {
            id: "grok-build",
            binary: "sh".into(),
            args: vec!["-c".into(), script],
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "follow up".into(),
            cwd: dir.clone(),
            model: Some("new-model".into()),
            effort: Some("high".into()),
            timeout: std::time::Duration::from_secs(10),
            ..WorkerTask::default()
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(dir.clone(), vec![]));
        let (tx, mut rx) = mpsc::channel(32);
        let (res, kept) = harness.resume_kept("sess-1", "follow up".into(), task, gate, tx).await;
        assert!(res.unwrap().ok);
        if let Some(s) = kept {
            s.close().await;
        }
        let log = std::fs::read_to_string(&rpc_log).unwrap();
        assert!(log.contains("\"method\":\"session/set_model\""), "expected set_model after session/load:\n{log}");
        assert!(log.contains("\"modelId\":\"new-model\""), "expected new-model in set_model:\n{log}");
        assert!(log.contains("\"method\":\"session/set_config_option\""), "expected set_config_option for effort:\n{log}");
        assert!(log.contains("\"value\":\"high\""), "expected high effort:\n{log}");
        let mut selected = None;
        while let Some(ev) = rx.recv().await {
            if let HarnessEvent::ModelSelected { used, .. } = ev {
                selected = Some(used);
            }
        }
        assert_eq!(selected.as_deref(), Some("new-model"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn dead_warm_session_recovers_via_session_load_without_losing_message() {
        let dir = std::env::temp_dir().join(format!("tm-acp-dead-warm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prompts = dir.join("prompts.log");
        let script = format!(
            r#"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{}}}}'
      ;;
    *'"method":"session/new"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"sessionId":"sess-warm"}}}}'
      ;;
    *'"method":"session/load"'*)
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{}}}}'
      ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' "$line" >> '{prompts}'
      echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"reply-ok"}}}}}}}}'
      echo '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"stopReason":"end_turn"}}}}'
      # Exit immediately after finishing the turn so the warm process dies while idle.
      exit 0
      ;;
  esac
done
"#,
            prompts = prompts.display()
        );
        let harness = AcpHarness {
            id: "grok-build",
            binary: "sh".into(),
            args: vec!["-c".into(), script],
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "turn 1".into(),
            cwd: dir.clone(),
            timeout: std::time::Duration::from_secs(10),
            ..WorkerTask::default()
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(dir.clone(), vec![]));
        let (tx, _rx) = mpsc::channel(32);
        let (res, kept) = harness.run_kept(task, gate, tx).await;
        assert!(res.unwrap().ok);
        let mut session = kept.expect("kept session");
        // Give the fake engine a moment to finish exiting while idle.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;

        let (tx2, mut rx2) = mpsc::channel(32);
        let res2 = session
            .follow_up("turn 2".into(), tx2, std::time::Duration::from_secs(10))
            .await;
        let summary2 = res2.expect("dead warm session should recover via session/load");
        assert!(summary2.ok);
        let mut text = String::new();
        while let Some(ev) = rx2.recv().await {
            if let HarnessEvent::Text { text: t } = ev {
                text.push_str(&t);
            }
        }
        assert_eq!(text, "reply-ok");
        let count = std::fs::read_to_string(&prompts).unwrap().lines().count();
        assert_eq!(count, 2, "expected exactly 2 prompts (no lost or doubled message)");
        session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn dead_warm_session_returns_warm_session_dead_when_load_fails() {
        let dir = std::env::temp_dir().join(format!("tm-acp-dead-warm-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = r#"
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":'"$id"',"result":{}}'
      ;;
    *'"method":"session/new"'*)
      echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessionId":"sess-gone"}}'
      ;;
    *'"method":"session/load"'*)
      echo '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32001,"message":"session not found"}}'
      exit 1
      ;;
    *'"method":"session/prompt"'*)
      echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"stopReason":"end_turn"}}'
      exit 0
      ;;
  esac
done
"#;
        let harness = AcpHarness {
            id: "grok-build",
            binary: "sh".into(),
            args: vec!["-c".into(), script.into()],
            ..AcpHarness::fake()
        };
        let task = WorkerTask {
            brief: "turn 1".into(),
            cwd: dir.clone(),
            timeout: std::time::Duration::from_secs(10),
            ..WorkerTask::default()
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(dir.clone(), vec![]));
        let (tx, _rx) = mpsc::channel(32);
        let (res, kept) = harness.run_kept(task, gate, tx).await;
        assert!(res.unwrap().ok);
        let mut session = kept.expect("kept session");
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;

        let (tx2, _rx2) = mpsc::channel(32);
        let err = session
            .follow_up("turn 2".into(), tx2, std::time::Duration::from_secs(10))
            .await
            .unwrap_err();
        assert!(
            err.downcast_ref::<crate::WarmSessionDead>().is_some(),
            "expected WarmSessionDead when reload fails, got: {err:#}"
        );
        session.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
