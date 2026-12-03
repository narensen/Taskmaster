//! Standalone Computer Team runner — NOT a coding orchestrator run.
//!
//! A Computer session runs a Main Agent that coordinates a team of specialist subagents
//! (`spawn_agent`, `spawn_agents`). Each specialist does one focused job (desktop control,
//! browser/web lookup, app inspection, verification) using the shared local MCP tools
//! (`computer_screen`, `computer_act`, `web_search`, `web_fetch`) and reports back to the
//! Main Agent, which synthesizes the final answer for the user.
//!
//! No git worktrees, no contracts, no file-diff checks, no code preview server.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant, LocalStore, McpState};
use tm_harness::{DictionaryAccess, Harness, HarnessEvent, PermissionGate, WorkerTask, WorktreeGate};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::browser_cdp::BrowserCdpTools;
use crate::computer_use::ComputerTools;
use crate::doc_tools::{DocArtifact, DocTools};
use crate::live::Live;
use crate::reply;
use crate::settings::Settings;
use crate::store::Records;
use crate::web_access::WebTools;

const MAX_SESSIONS: usize = 30;
const MAX_ACTIVITY_PER_AGENT: usize = 40;
const MAX_STEPS_PER_SESSION: usize = 80;
const MAX_SPECIALISTS_PER_SESSION: usize = 4;

fn history_file_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".taskmaster").join("computer-history.json"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerStep {
    pub seq: usize,
    pub ts: u64,
    pub agent: String,
    pub tool: String,
    pub summary: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamAgent {
    pub id: String,
    pub name: String,
    pub role: String,
    pub task: String,
    pub harness: String,
    pub model: Option<String>,
    /// "working" | "reported" | "failed"
    pub status: String,
    pub activity: Vec<String>,
    pub report: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanHandoff {
    pub id: String,
    pub agent_name: String,
    /// "clarification" | "confirm_target" | "login" | "payment" | "captcha" | "confirmation" | "blocked"
    pub category: String,
    pub reason: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HumanHandoffPrompt {
    pub agent_name: String,
    pub category: String,
    pub reason: String,
    pub instructions: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HandoffDecision {
    pub resume: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenSnapshot {
    pub mime: String,
    pub data: String,
    pub info: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerLimit {
    /// "auth" | "rate_limit" | "quota" | "balance"
    pub kind: String,
    pub provider: String,
    pub sentence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
}

impl ComputerLimit {
    fn from_reported(r: &reply::ReportedLimit) -> Self {
        let kind = match r.kind {
            reply::LimitKind::Auth => "auth",
            reply::LimitKind::RateLimit => "rate_limit",
            reply::LimitKind::Quota => "quota",
            reply::LimitKind::Balance => "balance",
        };
        Self {
            kind: kind.into(),
            provider: r.provider.clone(),
            sentence: r.sentence(),
            reset: r.reset.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerVerification {
    pub verified: bool,
    pub action_count: usize,
    pub mutating_actions: usize,
    pub typed_or_sent: bool,
    pub post_action_screen: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerSession {
    pub id: String,
    pub task: String,
    pub harness: String,
    pub model: Option<String>,
    /// "running" | "needs_human" | "done" | "failed" | "cancelled"
    pub status: String,
    pub created_at: u64,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    pub agents: Vec<TeamAgent>,
    #[serde(default)]
    pub steps: Vec<ComputerStep>,
    pub handoff: Option<HumanHandoff>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub latest_screen: Option<ScreenSnapshot>,
    pub final_reply: String,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<ComputerLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<ComputerVerification>,
    #[serde(default)]
    pub attachments: Vec<DocArtifact>,
    #[serde(default)]
    pub artifacts: Vec<DocArtifact>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputerSessionSummary {
    pub id: String,
    pub task: String,
    pub harness: String,
    pub model: Option<String>,
    pub status: String,
    pub created_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub agent_count: usize,
    pub step_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct ComputerTeamManager {
    sessions: Mutex<HashMap<String, ComputerSession>>,
    order: Mutex<Vec<String>>,
    handles: Mutex<HashMap<String, AbortHandle>>,
    handoffs: Mutex<HashMap<String, oneshot::Sender<HandoffDecision>>>,
}

impl Default for ComputerTeamManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ComputerTeamManager {
    pub fn new() -> Self {
        let mut sessions = HashMap::new();
        let mut order = Vec::new();
        if let Some(path) = history_file_path()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(saved) = serde_json::from_str::<Vec<ComputerSession>>(&text)
        {
            for mut s in saved.into_iter().take(MAX_SESSIONS) {
                if s.status == "running" || s.status == "needs_human" {
                    s.status = "cancelled".into();
                    s.handoff = None;
                }
                s.latest_screen = None;
                order.push(s.id.clone());
                sessions.insert(s.id.clone(), s);
            }
        }
        Self {
            sessions: Mutex::new(sessions),
            order: Mutex::new(order),
            handles: Mutex::new(HashMap::new()),
            handoffs: Mutex::new(HashMap::new()),
        }
    }

    fn persist_history(&self) {
        let Some(path) = history_file_path() else { return };
        let order = self.order.lock().unwrap().clone();
        let sessions = self.sessions.lock().unwrap();
        let mut list = Vec::with_capacity(order.len());
        for id in &order {
            if let Some(s) = sessions.get(id) {
                let mut clean = s.clone();
                clean.latest_screen = None;
                list.push(clean);
            }
        }
        drop(sessions);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn clear_history(&self) {
        let active: Vec<String> = self.handles.lock().unwrap().keys().cloned().collect();
        {
            let mut sessions = self.sessions.lock().unwrap();
            let mut order = self.order.lock().unwrap();
            sessions.retain(|id, _| active.contains(id));
            order.retain(|id| active.contains(id));
        }
        self.persist_history();
    }

    /// Delete one conversation thread (the session `id` plus its root and any follow-up turns
    /// in the same chain). Cancels any running session in that thread first.
    pub fn delete_thread(&self, id: &str) -> usize {
        let to_delete: Vec<String> = {
            let sessions = self.sessions.lock().unwrap();
            if !sessions.contains_key(id) {
                return 0;
            }
            // Walk up to the thread root.
            let mut root = id.to_string();
            let mut seen = std::collections::HashSet::new();
            while seen.insert(root.clone()) {
                if let Some(pid) = sessions.get(&root).and_then(|s| s.parent_session_id.as_ref())
                    && sessions.contains_key(pid)
                {
                    root = pid.clone();
                } else {
                    break;
                }
            }
            // Collect every session whose ancestor chain reaches `root`.
            let mut group = Vec::new();
            for sid in sessions.keys() {
                let mut cur = sid.as_str();
                let mut visited = std::collections::HashSet::new();
                while visited.insert(cur) {
                    if cur == root {
                        group.push(sid.clone());
                        break;
                    }
                    if let Some(pid) = sessions.get(cur).and_then(|s| s.parent_session_id.as_deref()) {
                        cur = pid;
                    } else {
                        break;
                    }
                }
            }
            group
        };
        for sid in &to_delete {
            self.cancel(sid);
        }
        {
            let mut sessions = self.sessions.lock().unwrap();
            let mut order = self.order.lock().unwrap();
            for sid in &to_delete {
                sessions.remove(sid);
            }
            order.retain(|oid| !to_delete.contains(oid));
        }
        self.persist_history();
        crate::log::note(&format!("computer: deleted thread `{id}` ({} turn(s))", to_delete.len()));
        to_delete.len()
    }

    pub fn list(&self) -> Vec<ComputerSessionSummary> {
        let order = self.order.lock().unwrap().clone();
        let sessions = self.sessions.lock().unwrap();
        order
            .into_iter()
            .filter_map(|id| {
                sessions.get(&id).map(|s| ComputerSessionSummary {
                    id: s.id.clone(),
                    task: s.task.clone(),
                    harness: s.harness.clone(),
                    model: s.model.clone(),
                    status: s.status.clone(),
                    created_at: s.created_at,
                    parent_session_id: s.parent_session_id.clone(),
                    agent_count: s.agents.len(),
                    step_count: s.steps.len(),
                    error: s.error.clone(),
                })
            })
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<ComputerSession> {
        let mut s = self.sessions.lock().unwrap().get(id).cloned()?;
        if let Some((b64, info)) = crate::computer_use::last_capture() {
            s.latest_screen = Some(ScreenSnapshot {
                mime: "image/png".into(),
                data: b64,
                info,
            });
        }
        Some(s)
    }

    pub fn cancel(&self, id: &str) -> bool {
        crate::desktop_overlay::stop();
        if let Some(tx) = self.handoffs.lock().unwrap().remove(id) {
            let _ = tx.send(HandoffDecision { resume: false, note: Some("Cancelled by user".into()) });
        }
        if let Some(handle) = self.handles.lock().unwrap().remove(id) {
            handle.abort();
        }
        let mut cancelled_any = false;
        let mut cancelled_snapshot: Option<ComputerSession> = None;
        {
            let mut sessions = self.sessions.lock().unwrap();
            if let Some(session) = sessions.get_mut(id) {
                if session.status == "running" || session.status == "needs_human" {
                    session.status = "cancelled".into();
                    session.handoff = None;
                    for agent in &mut session.agents {
                        if agent.status == "working" || agent.status == "waiting_for_human" {
                            agent.status = "failed".into();
                            if agent.report.is_empty() {
                                agent.report = "Cancelled by user.".into();
                            }
                        }
                    }
                    cancelled_snapshot = Some(session.clone());
                }
                cancelled_any = true;
            }
        }
        if let Some(snap) = cancelled_snapshot {
            let elapsed_ms = unix_now().saturating_sub(snap.created_at).saturating_mul(1000);
            let mode = if crate::virtual_desktop::active_virtual_display().is_some() {
                "virtual"
            } else {
                "host"
            };
            crate::computer_logs::record_session(crate::computer_logs::SessionLogEntry {
                ts: crate::time::rfc3339_now(),
                session_id: snap.id,
                task: snap.task,
                mode: mode.into(),
                harness: snap.harness,
                model: snap.model,
                status: "cancelled".into(),
                duration_ms: elapsed_ms,
                step_count: snap.steps.len(),
                screen_count: snap
                    .steps
                    .iter()
                    .filter(|s| normalize_tool_name(&s.tool) == "computer_screen" || s.summary.contains("[+screen]"))
                    .count(),
                act_count: snap
                    .steps
                    .iter()
                    .filter(|s| normalize_tool_name(&s.tool) == "computer_act")
                    .count(),
                read_file_count: snap
                    .steps
                    .iter()
                    .filter(|s| normalize_tool_name(&s.tool) == "read_file")
                    .count(),
                error_count: snap.steps.iter().filter(|s| !s.ok).count(),
                ocr_miss_count: 0,
                circuit_breaker_count: 0,
                verified: None,
                verification_note: None,
                limit_kind: None,
                error: Some("Cancelled by user.".into()),
                final_reply_preview: snap.final_reply,
                issues: Vec::new(),
            });
        }
        if cancelled_any {
            self.persist_history();
        }
        cancelled_any
    }

    /// Resume a session paused for human intervention (login, credit card, CAPTCHA, etc.).
    pub fn resume_handoff(&self, id: &str, note: Option<String>) -> bool {
        let tx = self.handoffs.lock().unwrap().remove(id);
        crate::desktop_overlay::set_state("running", "");
        self.update_session(id, |s| {
            if s.status == "needs_human" {
                s.status = "running".into();
                s.handoff = None;
                for agent in &mut s.agents {
                    if agent.status == "waiting_for_human" {
                        agent.status = "working".into();
                    }
                }
            }
        });
        if let Some(tx) = tx {
            let _ = tx.send(HandoffDecision { resume: true, note });
            true
        } else {
            false
        }
    }

    pub async fn wait_for_human(
        &self,
        session_id: &str,
        agent_id: &str,
        prompt: HumanHandoffPrompt,
    ) -> HandoffDecision {
        let handoff_id = format!("ho-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into()));
        let (tx, rx) = oneshot::channel::<HandoffDecision>();
        self.handoffs.lock().unwrap().insert(session_id.to_string(), tx);
        crate::desktop_overlay::set_state("needs_human", &prompt.reason);
        let category = prompt.category;
        let reason = prompt.reason;
        self.update_session(session_id, |s| {
            s.status = "needs_human".into();
            s.handoff = Some(HumanHandoff {
                id: handoff_id,
                agent_name: prompt.agent_name,
                category: category.clone(),
                reason: reason.clone(),
                instructions: prompt.instructions,
                options: prompt.options,
            });
            if let Some(a) = s.agents.iter_mut().find(|a| a.id == agent_id) {
                a.status = "waiting_for_human".into();
                a.activity.push(format!("Paused for human ({category}): {reason}"));
            }
        });
        match tokio::time::timeout(Duration::from_secs(15 * 60), rx).await {
            Ok(Ok(decision)) => decision,
            _ => {
                self.handoffs.lock().unwrap().remove(session_id);
                HandoffDecision {
                    resume: false,
                    note: Some("Human intervention timed out after 15 minutes.".into()),
                }
            }
        }
    }

    fn update_session(&self, id: &str, f: impl FnOnce(&mut ComputerSession)) {
        if let Some(session) = self.sessions.lock().unwrap().get_mut(id) {
            f(session);
        }
    }

    fn push_activity(&self, session_id: &str, agent_id: &str, line: String) {
        self.update_session(session_id, |s| {
            if let Some(agent) = s.agents.iter_mut().find(|a| a.id == agent_id) {
                if agent.activity.len() >= MAX_ACTIVITY_PER_AGENT {
                    agent.activity.remove(0);
                }
                agent.activity.push(line);
            }
        });
    }

    fn record_step(&self, session_id: &str, agent: &str, tool: &str, summary: String, ok: bool) {
        self.update_session(session_id, |s| {
            let seq = s.steps.len() + 1;
            if s.steps.len() >= MAX_STEPS_PER_SESSION {
                s.steps.remove(0);
            }
            s.steps.push(ComputerStep {
                seq,
                ts: unix_now(),
                agent: agent.to_string(),
                tool: tool.to_string(),
                summary,
                ok,
            });
        });
        self.persist_history();
    }

    fn mark_step_failed(&self, session_id: &str, seq: usize) {
        self.update_session(session_id, |s| {
            if let Some(st) = s.steps.iter_mut().find(|st| st.seq == seq) {
                st.ok = false;
            }
        });
    }

    fn attach_artifact(&self, session_id: &str, art: DocArtifact) {
        self.update_session(session_id, |s| {
            s.artifacts.retain(|existing| existing.id != art.id);
            s.artifacts.push(art);
        });
        self.persist_history();
    }

    fn build_history_context(&self, parent_session_id: Option<&str>, current_id: &str) -> String {
        let order = self.order.lock().unwrap().clone();
        let sessions = self.sessions.lock().unwrap();
        let mut lines = Vec::new();
        if let Some(pid) = parent_session_id
            && let Some(prev) = sessions.get(pid)
        {
            lines.push(format!("CONTINUATION OF PRIOR COMPUTER SESSION `{}`:", prev.id));
            lines.push(format!("- Previous task: {}", prev.task));
            lines.push(format!("- Previous status: {}", prev.status));
            if !prev.steps.is_empty() {
                lines.push("- Actions already performed on this computer:".into());
                for st in prev.steps.iter().rev().take(12).rev() {
                    lines.push(format!("  {}. [{}] {}: {}", st.seq, st.agent, st.tool, st.summary));
                }
            }
            if !prev.artifacts.is_empty() {
                lines.push("- Documents/presentations already generated in this thread (pass `doc_id` to `doc_inspect`, `doc_edit_pptx`, or `doc_edit_docx`):".into());
                for art in &prev.artifacts {
                    lines.push(format!(
                        "  • doc_id=`{}` file=`{}` kind={} pages={} path=`{}`",
                        art.id,
                        art.filename,
                        art.kind,
                        art.page_count,
                        art.desktop_path.as_deref().unwrap_or(&art.path)
                    ));
                }
            }
            if !prev.attachments.is_empty() {
                lines.push("- Files uploaded earlier in this thread:".into());
                for att in &prev.attachments {
                    lines.push(format!(
                        "  • doc_id=`{}` file=`{}` kind={} pages={}",
                        att.id, att.filename, att.kind, att.page_count
                    ));
                }
            }
            if !prev.final_reply.is_empty() {
                let clip: String = prev.final_reply.chars().take(500).collect();
                lines.push(format!("- Previous result: {clip}"));
            }
            lines.push("Continue from the current desktop state — do NOT re-open apps or repeat steps that are already done unless needed.".into());
            return lines.join("\n");
        }
        // Otherwise include a brief summary of the last 3 completed sessions so the agent
        // knows what apps/pages were already opened recently on this computer.
        let recent: Vec<&ComputerSession> = order
            .iter()
            .filter(|id| id.as_str() != current_id)
            .filter_map(|id| sessions.get(id))
            .take(3)
            .collect();
        if recent.is_empty() {
            return String::new();
        }
        lines.push("Recent Computer History on this PC (for context — avoid duplicating already-open apps):".into());
        for s in recent {
            let last_steps: Vec<String> = s
                .steps
                .iter()
                .rev()
                .take(4)
                .rev()
                .map(|st| format!("{}({})", st.tool, st.summary))
                .collect();
            let steps_str = if last_steps.is_empty() {
                String::new()
            } else {
                format!(" | steps: {}", last_steps.join(" -> "))
            };
            lines.push(format!("- [{}] \"{}\" ({}){}", s.id, s.task, s.status, steps_str));
        }
        lines.join("\n")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        self: &Arc<Self>,
        task: String,
        harness_id: String,
        model: Option<String>,
        parent_session_id: Option<String>,
        attachment_ids: Vec<String>,
        project: PathBuf,
        live: Arc<Live>,
        records: Records,
    ) -> Result<ComputerSession> {
        let harness = tm_harness::harness(&harness_id)
            .with_context(|| format!("unknown provider `{harness_id}`"))?;
        let attachments: Vec<DocArtifact> = attachment_ids
            .iter()
            .filter_map(|aid| crate::doc_tools::get_artifact(aid))
            .collect();
        let id = format!("comp-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into()));
        let now = unix_now();
        let session = ComputerSession {
            id: id.clone(),
            task: task.clone(),
            harness: harness.id().to_string(),
            model: model.clone(),
            status: "running".into(),
            created_at: now,
            parent_session_id: parent_session_id.clone(),
            agents: vec![TeamAgent {
                id: "main".into(),
                name: "Main Agent".into(),
                role: "coordinator".into(),
                task: task.clone(),
                harness: harness.id().to_string(),
                model: model.clone(),
                status: "working".into(),
                activity: vec!["Starting Computer Team session…".into()],
                report: String::new(),
            }],
            steps: Vec::new(),
            handoff: None,
            latest_screen: None,
            final_reply: String::new(),
            error: None,
            limit: None,
            verification: None,
            attachments: attachments.clone(),
            artifacts: Vec::new(),
        };
        crate::log::note(&format!(
            "computer {id}: start harness={} model={} parent={}",
            session.harness,
            session.model.as_deref().unwrap_or("default"),
            session.parent_session_id.as_deref().unwrap_or("none"),
        ));
        {
            let mut sessions = self.sessions.lock().unwrap();
            let mut order = self.order.lock().unwrap();
            sessions.insert(id.clone(), session.clone());
            order.insert(0, id.clone());
            while order.len() > MAX_SESSIONS {
                if let Some(old) = order.pop() {
                    sessions.remove(&old);
                }
            }
        }
        self.persist_history();
        let history_ctx = self.build_history_context(parent_session_id.as_deref(), &id);
        let mgr = Arc::clone(self);
        let run_id = id.clone();
        let is_virtual = crate::virtual_desktop::active_virtual_display().is_some();
        // Launch the native laptop black-border overlay ONLY in Host mode; in Virtual
        // Computer mode the user's real laptop screen stays completely untouched.
        if !is_virtual {
            let ov_mgr = Arc::clone(self);
            let ov_id = id.clone();
            crate::desktop_overlay::start(move |ev| match ev {
                "stop" => {
                    ov_mgr.cancel(&ov_id);
                }
                "done" => {
                    ov_mgr.resume_handoff(&ov_id, Some("Completed by user".into()));
                }
                _ => {}
            });
        }
        let join = tokio::spawn(async move {
            if let Err(err) = mgr
                .drive_session(&run_id, task, history_ctx, attachments, harness, model, project, live, records)
                .await
            {
                let msg = format!("{err:#}");
                mgr.update_session(&run_id, |s| {
                    if s.status == "running" || s.status == "needs_human" {
                        s.status = "failed".into();
                        s.handoff = None;
                        s.error = Some(msg.clone());
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "failed".into();
                        }
                    }
                });
            }
            mgr.persist_history();
            if !is_virtual {
                crate::desktop_overlay::stop();
            }
            mgr.handles.lock().unwrap().remove(&run_id);
        });
        self.handles.lock().unwrap().insert(id, join.abort_handle());
        Ok(session)
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive_session(
        self: &Arc<Self>,
        session_id: &str,
        task: String,
        history_ctx: String,
        attachments: Vec<DocArtifact>,
        harness: Arc<dyn Harness>,
        model: Option<String>,
        project: PathBuf,
        live: Arc<Live>,
        records: Records,
    ) -> Result<()> {
        let settings = Settings::load(&project).unwrap_or_default();
        let scratch = std::env::temp_dir().join(format!("tm-computer-{session_id}"));
        let _ = std::fs::create_dir_all(&scratch);
        let dict_dir = scratch.join("dict");
        let commons_dir = scratch.join("commons");
        let _ = std::fs::create_dir_all(&dict_dir);
        let _ = std::fs::create_dir_all(&commons_dir);

        let mcp = McpState::with_commons(LocalStore::open(&dict_dir)?, LocalStore::open(&commons_dir)?);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .context("cannot bind computer team MCP server")?;
        let addr = listener.local_addr()?;
        let mcp_url = format!("http://{addr}/mcp");

        let main_token = crate::secret::random_hex(16)?;
        let worker_token = crate::secret::random_hex(16)?;
        mcp.grant(
            &main_token,
            Grant {
                run: session_id.to_string(),
                page: "main".into(),
                unit: String::new(),
            },
        );
        mcp.grant(
            &worker_token,
            Grant {
                run: session_id.to_string(),
                page: "worker".into(),
                unit: String::new(),
            },
        );

        let session_started_at = Instant::now();
        let mode_label = if crate::virtual_desktop::active_virtual_display().is_some() {
            "virtual".to_string()
        } else {
            "host".to_string()
        };
        let log_tracker = Arc::new(Mutex::new(SessionLogTracker::new(session_id.to_string())));

        let web_tools = WebTools::new(
            project.clone(),
            settings.web_access.clone(),
            &settings.search_endpoint(),
            live.clone(),
            records.clone(),
        );
        let computer_tools = ComputerTools::new(settings.computer_use, live.clone());
        let browser_cdp_tools = BrowserCdpTools::new();
        let doc_mgr = Arc::clone(self);
        let doc_sid = session_id.to_string();
        let doc_tools = DocTools::new(Some(Arc::new(move |art| {
            doc_mgr.attach_artifact(&doc_sid, art);
        })));
        let team_tools = Arc::new(TeamTools {
            manager: Arc::clone(self),
            session_id: session_id.to_string(),
            default_harness: harness.clone(),
            default_model: model.clone(),
            cwd: scratch.clone(),
            mcp_url: mcp_url.clone(),
            worker_token: worker_token.clone(),
            next_idx: Arc::new(Mutex::new(1)),
            log_tracker: Arc::clone(&log_tracker),
        });

        let extensions: Vec<Arc<dyn Extension>> = vec![web_tools, computer_tools, browser_cdp_tools, doc_tools, team_tools];
        mcp.extend(Arc::new(crate::code::Extensions(extensions)));

        let served = mcp.clone();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, tm_dictionary::router(served)).await;
        });

        let history_block = if history_ctx.trim().is_empty() {
            String::new()
        } else {
            format!("\n\n{history_ctx}")
        };
        let mode_block = if let Some(vdisp) = crate::virtual_desktop::active_virtual_display() {
            format!(
                "\n\nENVIRONMENT: You are running inside an isolated 1920x1080 Virtual Computer ({vdisp}), completely separate from the user's real laptop screen. \
                 `open_url` and `switch_app` launch and control apps strictly inside this virtual desktop.\n\
                 **NATIVE CHROME CDP DOM TOOLS ENABLED (`browser_dom`, `browser_click`, `browser_fill`, `browser_eval`, `browser_tabs`)**: \
                 For ANY web app (LinkedIn, Gmail, YouTube, WhatsApp Web, GitHub, forms, search), ALWAYS use `browser_tabs` + `browser_dom` + `browser_fill` + `browser_click` FIRST (~15ms per call, 100% DOM accuracy, works on React/contenteditable/Unicode/newlines with zero OCR misses!). Only use `computer_screen`/`computer_act` for non-browser desktop apps or visual verification. Because `browser_click` and `browser_fill` do not capture screenshots automatically, ALWAYS finish with a fresh `browser_dom` or `computer_screen` after your final click/fill to inspect and confirm the result on screen."
            )
        } else {
            String::new()
        };
        let attachments_block = if attachments.is_empty() {
            String::new()
        } else {
            let mut lines = vec!["\n\nUPLOADED FILES ATTACHED TO THIS REQUEST (inspect with `doc_inspect(doc_id=...)` before editing!):".to_string()];
            for att in &attachments {
                lines.push(format!(
                    "- doc_id=`{}` | filename=`{}` | kind=`{}` | pages={} | path=`{}`",
                    att.id, att.filename, att.kind, att.page_count, att.path
                ));
            }
            lines.join("\n")
        };
        let brief = format!(
            "You are Taskmaster's Main Computer Agent coordinating a team of specialist agents on the user's local computer.\n\
             This is NOT a software repository or code-generation task. Never create or edit project files.{mode_block}{attachments_block}\n\n\
             Available tools:\n\
             - **Document & Presentation Studio (USE THESE FOR ALL PPTX / DOCX CREATION & EDITING — NEVER click LibreOffice GUI to make decks/docs!):**\n\
               • `doc_build_script(format='pptx'|'docx', filename, title, script, doc_id?)`: **PREFERRED FOR ORIGINAL, HIGH-CRAFT DECKS & DOCS!** Runs your custom Python script in Taskmaster's pre-installed `doc-venv` (`python-pptx`, `python-docx`, `matplotlib`, `PIL`, `numpy`, `lxml`, `openpyxl`, `pypdf`; fonts installed: `Lato`, `Liberation Serif`, `DejaVu Sans`) writing to `os.environ['OUTPUT_PATH']` (and reading optional `os.environ['SOURCE_PATH']` for uploaded templates). Automatically renders every slide/page via LibreOffice, displays an interactive slide/page preview + download card inline to the user, and returns a visual contact sheet so you can critique & polish your design!\n\
               • `doc_create_pptx(title, theme, slides, filename?)`: fast declarative 16:9 PowerPoint builder (supports per-slide `theme` / `bg` / `accent` overrides so every page can still have its own visual mood!).\n\
               • `doc_create_docx(title, theme, sections, subtitle?, kicker?, meta?, filename?)`: fast declarative executive Word doc builder.\n\
               • `doc_inspect(doc_id? | path?)`: inspects any uploaded or local `.pptx`, `.docx`, `.pdf`, `.xlsx`, `.md`, or `.txt` to read exact slide/shape indices, styles, theme colors, tables, and text.\n\
               • `doc_edit_pptx` / `doc_edit_docx`: quick structured format-preserving edits on uploaded or existing files (or use `doc_build_script(doc_id=...)` for richer custom edits that still preserve the uploaded template's Slide Master & styles!).\n\
             - `computer_screen`: capture the desktop screen overlaid with a **normalized 0–1000 coordinate grid** (`(0,0)` top-left, `(500,500)` center, `(999,999)` bottom-right) PLUS a `Visible UI elements` text map with exact `0–1000` click coordinates. Use SPARINGLY.\n\
             - `computer_act`: physically drive the desktop using **normalized 0–1000 coordinates** (automatically scaled to the real monitor pixels):\n\
               • `switch_app(app, maximize=true, wait_after=0.8, capture_after=true)`: BEST WAY to focus/unminimize/open ANY app (e.g. `chrome`, `cursor`, `code`, `firefox`, `files`, `terminal`)! Presses the Windows/Super key, searches the app, focuses it cleanly, and maximizes it (`Super+Up`) so it is NEVER minimized or misaligned.\n\
               • `press(key)`: hardware OS keys & shortcuts (`Enter`/`Return`, `Esc`/`Escape`, `Ctrl+Enter`, `Tab`, `Super`/`Win`, `Alt+Tab`, `Super+Up`, `Super+d`, `Ctrl+l`, `Ctrl+t`, `Ctrl+w`, `Page_Down`).\n\
               • `click_text(text, prefer?, near_x?, near_y?, wait_after?, capture_after?)`: EXACT OCR-grounded optical-center click on any visible button/link label (instant `<1ms` on cached frame, auto-refreshes stale frames!).\n\
               • `click(x, y)` or `click(box=[left,top,right,bottom])` in **0–1000 normalized units**, `move`, `drag`, `type(text, press_enter?)`, `scroll(delta_y)`, `open_url(url)`, `batch(steps)`, `wait(seconds)`.\n\
             - `request_human_intervention(category, reason, instructions, options?)`: pause and ask the human cleanly whenever you need clarification, target confirmation (e.g. which contact/recipient to message, whether a video/file/chat is the right one, missing message content, ambiguous match), or human help (login/2FA/CAPTCHA/payment). Passing `options` gives the user one-click choice buttons plus a free-text reply.\n\
             - `spawn_agent` / `spawn_agents`: delegate genuinely parallel independent subtasks (up to {MAX_SPECIALISTS_PER_SESSION}).\n\
             - `web_search` / `web_fetch`: look up public URLs or info when needed.\n\n\
             Strict operating, execution & anti-lying verification rules:\n\
             1. FOCUS / UNMINIMIZE FIRST: NEVER click blindly if the target app might be minimized, behind Taskmaster, or half-screen! Start by bringing the app cleanly to the foreground with `computer_act(action='switch_app', app='chrome', maximize=true, wait_after=0.8, capture_after=true)` or `open_url` + `press(key='Super+Up')`.\n\
             2. COMPLETE UNAMBIGUOUS REQUESTS END-TO-END: When the target recipient/video/action is clear and unambiguous, finish the full workflow cleanly — including typing the message and sending/submitting.\n\
             3. ASK IMMEDIATELY WHEN CONFUSED OR AMBIGUOUS (NEVER GUESS!): Call `request_human_intervention` right away whenever you are uncertain about user intent or face multiple matches — for example:\n\
                • Multiple people/chats/accounts match a name (`'Which Alex should I message?'` with `options` listing each contact).\n\
                • Unsure whether the video, channel, link, file, or chat currently on screen is the exact right one (`category='confirm_target'`, e.g. `'Is this the right video?'` with `options=['Yes, play this one', 'No, pick another']`).\n\
                • Unclear message wording, missing parameters, or irreversible external actions where confirmation avoids mistakes.\n\
                • Login blockers: try saved browser autofill, cookies, or one-click SSO first; call `request_human_intervention` for 2FA/OTP/passkey, CAPTCHA, payment details, or blank un-prefilled passwords.\n\
             4. INSTANT SPEED — USE `Enter`/`Esc`, RECALL SEEN BUTTONS, & BATCH: Every `computer_screen` or `capture_after: true` reply ALREADY includes a `Visible UI elements` text map with exact `0–1000` coordinates for every visible label! Read that map FIRST and click those exact coordinates (or `click_text`) — NEVER guess by eye, and DO NOT waste a turn calling `read_file` on the saved screenshot when the element is already in `Visible UI elements`. \n\
                • **Prefer keyboard (`Enter` & `Esc`) when faster:** After typing in a search box, URL bar, login form, or chat composer, pass `press_enter: true` on `type` (or `press('Enter')`, or `press('Ctrl+Enter')` if `Enter` adds a newline) to submit/send immediately instead of taking another screenshot to hunt for a Send/Search button! Use `press('Esc')` to instantly dismiss popups, modals, dropdowns, cookie banners, or overlays instead of hunting for a tiny `×` button.\n\
                • **Recall already-seen button coordinates:** If you ALREADY saw where a button (e.g. `Send`, `Post`, `Search`, `Next`) sits in an earlier screenshot or `Visible UI elements` map and the page layout has not changed, reuse those exact `0–1000` coordinates directly (e.g. chain `[click(input), type('...'), click(send_x, send_y)]` or `[click(input), type('...', press_enter=true)]` in ONE `batch` with `capture_after: true`) — do NOT waste an extra screenshot just to re-locate a button you already know! For unlabeled icons you haven't seen yet, inspect the screenshot and pass `box: [left, top, right, bottom]`.\n\
             5. STRICT ANTI-LYING & MANDATORY VISUAL PROOF: You are STRICTLY FORBIDDEN from claiming you sent a message, submitted a form, or completed a task unless you BOTH (a) executed the final action (`type(..., press_enter=true)` / `press('Enter')` / `click_text('Send')` / clicking the recalled Send button), AND (b) captured a post-action screenshot (`capture_after: true` or `computer_screen`) and VISUALLY CONFIRMED the completed result on screen (e.g. seeing your sent message inside the conversation history, NOT just in the draft input or inbox list). When examining multi-page docs/PDFs, scroll through every relevant page and cite concrete details you saw. If anything stopped you before completion, report honestly what is currently on screen and why — NEVER pretend it succeeded.\n\
             6. BESPOKE 3-STEP FLOW FOR GREAT PRESENTATIONS & DOCUMENTS: Never recycle repetitive preset templates! Follow this creative flow for every PPTX or DOCX:\n\
                (a) **Art Direction & Per-Page Rhythm:** Invent a fresh topic-specific visual identity (custom color palette, typography pairing using `Lato` & `Liberation Serif`, and **distinct per-slide visual themes/moods** — e.g. dramatic dark hero → crisp bright data/chart slide → tinted editorial split → custom visual diagram/timeline → high-contrast closing!).\n\
                (b) **Code & Build with `doc_build_script`:** Write clean, custom Python (`python-pptx` / `python-docx` + `matplotlib`/`PIL` for crisp charts, custom vector-style graphics, diagrams, and clean grids with generous margins and `word_wrap = True`) saving to `os.environ['OUTPUT_PATH']`. When the user uploaded a `.pptx` or `.docx` template, ALWAYS call `doc_inspect` first, then load `os.environ['SOURCE_PATH']` in `doc_build_script` (or use `doc_edit_pptx`/`doc_edit_docx`) so the uploaded template's exact Slide Master, logos, fonts, and styles stay intact!\n\
                (c) **Visual Critique & Polish:** Inspect the rendered slide/page contact sheet returned by `doc_build_script`. Check for clipped text, overlapping shapes, cramped margins, or bland slides — if anything isn't studio-grade, refine the script once and re-run before finishing. Always mention the saved path (`~/Documents/Taskmaster/...`) and note that the interactive preview & download card is ready above.{history_block}\n\n\
             User request:\n{task}"
        );

        let run_once = |chosen_model: Option<String>| {
            let brief_c = brief.clone();
            let scratch_c = scratch.clone();
            let mcp_url_c = mcp_url.clone();
            let main_token_c = main_token.clone();
            let harness_c = Arc::clone(&harness);
            let mgr_stream = Arc::clone(self);
            let sid_stream = session_id.to_string();
            let tracker_stream = Arc::clone(&log_tracker);
            async move {
                let worker_task = WorkerTask {
                    brief: brief_c,
                    cwd: scratch_c.clone(),
                    model: chosen_model,
                    effort: None,
                    dictionary: Some(DictionaryAccess {
                        name: "taskmaster".into(),
                        url: mcp_url_c,
                        bearer_token: main_token_c,
                    }),
                    timeout: Duration::from_secs(600),
                    stall: Some(Duration::from_secs(75)),
                    read_only: true,
                    code_mode: false,
                    shell: None,
                    permission_mode: Some(tm_harness::PermissionMode::Auto),
                    native_search: harness_c.has_native_search(),
                    hold: None,
                    output_schema: None,
                    user_mcp_servers: Vec::new(),
                };

                let gate: Arc<dyn PermissionGate> =
                    Arc::new(WorktreeGate::new(&scratch_c, Vec::new()).read_only().with_computer_browser());
                let (tx, rx) = mpsc::channel::<HarnessEvent>(128);
                let collector = spawn_agent_event_collector(
                    Arc::clone(&mgr_stream),
                    sid_stream,
                    "main".to_string(),
                    "Main Agent".to_string(),
                    Arc::clone(&tracker_stream),
                    rx,
                );

                let res = harness_c.run(worker_task, gate, tx).await;
                let (text, denied_tools) = collector.await.unwrap_or_default();
                (res, text, denied_tools)
            }
        };

        let (mut run_res, mut reply_text, mut denied_tools) = run_once(model.clone()).await;

        // Pillar 5: If a stale/removed model ID fails immediately (e.g. `Unknown model ID`),
        // transparently retry once with the provider's default model instead of crashing.
        if let Err(ref err) = run_res
            && model.is_some()
            && is_unknown_model_error(err)
        {
            let stale = model.as_deref().unwrap_or("");
            crate::log::note(&format!(
                "computer {session_id}: stale model `{stale}` rejected by `{}` — auto-retrying with provider default",
                harness.id()
            ));
            self.push_activity(
                session_id,
                "main",
                format!("Model `{stale}` is no longer available — retrying with {} default model…", harness.id()),
            );
            self.update_session(session_id, |s| {
                s.model = None;
                if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                    main.model = None;
                }
            });
            let retry = run_once(None).await;
            run_res = retry.0;
            reply_text = retry.1;
            denied_tools = retry.2;
        }

        server_task.abort();
        let _ = std::fs::remove_dir_all(&scratch);

        // Keep the session card thumbnail synced with the latest screen after fast CDP actions.
        let needs_ui_screen_refresh = matches!(&run_res, Ok(s) if s.ok)
            && self
                .get(session_id)
                .map(|s| {
                    s.steps.iter().any(|st| {
                        matches!(
                            normalize_tool_name(&st.tool),
                            "browser_click" | "browser_fill" | "browser_tabs" | "browser_dom"
                        )
                    })
                })
                .unwrap_or(false);
        if needs_ui_screen_refresh {
            let _ = tokio::task::spawn_blocking(crate::computer_use::capture_screen_now).await;
        }

        match run_res {
            Ok(summary) => {
                if let Some(limit) = reply::limit_of(&reply_text) {
                    let reported = reply::ReportedLimit::new(harness.id(), "Main Agent", limit);
                    let sentence = reported.sentence();
                    let typed_limit = ComputerLimit::from_reported(&reported);
                    crate::log::note(&format!(
                        "computer {session_id}: limit ({}) — {sentence} | raw={}",
                        typed_limit.kind,
                        reported.raw.chars().take(240).collect::<String>()
                    ));
                    self.update_session(session_id, |s| {
                        s.status = "failed".into();
                        s.error = Some(sentence.clone());
                        s.limit = Some(typed_limit);
                        s.final_reply = reply_text.trim().to_string();
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "failed".into();
                            main.report = sentence;
                        }
                    });
                } else if summary.ok && !reply_text.trim().is_empty() {
                    let trimmed = reply_text.trim().to_string();
                    self.update_session(session_id, |s| {
                        let ver = compute_verification(&s.task, &s.steps);
                        crate::log::note(&format!(
                            "computer {session_id}: done ({} chars) verified={} note={}",
                            trimmed.len(),
                            ver.verified,
                            ver.note
                        ));
                        s.verification = Some(ver);
                        s.status = "done".into();
                        s.final_reply = trimmed.clone();
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "reported".into();
                            main.report = trimmed;
                        }
                    });
                } else {
                    let trimmed = reply_text.trim().to_string();
                    let err_msg = if !denied_tools.is_empty() || summary.denied > 0 {
                        if denied_tools.is_empty() {
                            "Stopped because a tool permission was denied.".to_string()
                        } else {
                            format!(
                                "Stopped because permission was denied for {}.",
                                denied_tools.join(", ")
                            )
                        }
                    } else if trimmed.is_empty() {
                        "Main Agent stopped before completing the task.".to_string()
                    } else {
                        trimmed.chars().take(600).collect()
                    };
                    crate::log::note(&format!("computer {session_id}: failed — {err_msg}"));
                    self.update_session(session_id, |s| {
                        let ver = compute_verification(&s.task, &s.steps);
                        s.verification = Some(ver);
                        s.status = "failed".into();
                        s.error = Some(err_msg.clone());
                        s.final_reply = trimmed;
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "failed".into();
                            main.report = err_msg;
                        }
                    });
                }
            }
            Err(err) => {
                let raw_err = format!("{err:#}");
                let (err_msg, typed_limit) = if let Some(limit) = reply::limit_from_error(&err) {
                    let reported = reply::ReportedLimit::new(harness.id(), "Main Agent", limit);
                    (reported.sentence(), Some(ComputerLimit::from_reported(&reported)))
                } else {
                    (raw_err.clone(), None)
                };
                crate::log::note(&format!(
                    "computer {session_id}: error — {err_msg} | detail={}",
                    raw_err.chars().take(320).collect::<String>()
                ));
                self.update_session(session_id, |s| {
                    s.status = "failed".into();
                    s.error = Some(err_msg.clone());
                    s.limit = typed_limit;
                    if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                        main.status = "failed".into();
                        main.report = err_msg;
                    }
                });
            }
        }
        // Emit structured session log summary to the Computer Use logs collector.
        if let Some(snap) = self.get(session_id) {
            let tr = log_tracker.lock().unwrap();
            crate::computer_logs::record_session(crate::computer_logs::SessionLogEntry {
                ts: crate::time::rfc3339_now(),
                session_id: snap.id,
                task: snap.task,
                mode: mode_label,
                harness: snap.harness,
                model: snap.model,
                status: snap.status,
                duration_ms: session_started_at.elapsed().as_millis() as u64,
                step_count: tr.total_steps.max(snap.steps.len()),
                screen_count: tr.screen_count,
                act_count: tr.act_count,
                read_file_count: tr.read_file_count,
                error_count: tr.error_count,
                ocr_miss_count: tr.ocr_miss_count,
                circuit_breaker_count: tr.circuit_breaker_count,
                verified: snap.verification.as_ref().map(|v| v.verified),
                verification_note: snap.verification.as_ref().map(|v| v.note.clone()),
                limit_kind: snap.limit.as_ref().map(|l| l.kind.clone()),
                error: snap.error,
                final_reply_preview: snap.final_reply,
                issues: Vec::new(),
            });
        }
        Ok(())
    }
}

#[derive(Clone)]
struct TeamTools {
    manager: Arc<ComputerTeamManager>,
    session_id: String,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    cwd: PathBuf,
    mcp_url: String,
    worker_token: String,
    next_idx: Arc<Mutex<usize>>,
    log_tracker: Arc<Mutex<SessionLogTracker>>,
}

impl TeamTools {
    async fn run_one_specialist(
        &self,
        name: String,
        role: String,
        task_brief: String,
        harness_opt: Option<&str>,
        model_opt: Option<&str>,
    ) -> Value {
        let harness = match harness_opt.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => match tm_harness::harness(id) {
                Ok(h) => h,
                Err(err) => return json!({ "ok": false, "name": name, "role": role, "error": format!("{err:#}") }),
            },
            None => self.default_harness.clone(),
        };
        let model = model_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_model.clone());

        let idx = {
            let mut n = self.next_idx.lock().unwrap();
            if *n > MAX_SPECIALISTS_PER_SESSION {
                return json!({
                    "ok": false,
                    "name": name,
                    "role": role,
                    "error": format!("Specialist limit ({MAX_SPECIALISTS_PER_SESSION}) reached for this session. Stop spawning agents and synthesize your final reply to the user now."),
                });
            }
            let cur = *n;
            *n += 1;
            cur
        };
        let agent_id = format!("agent-{idx}");
        self.manager.update_session(&self.session_id, |s| {
            s.agents.push(TeamAgent {
                id: agent_id.clone(),
                name: name.clone(),
                role: role.clone(),
                task: task_brief.clone(),
                harness: harness.id().to_string(),
                model: model.clone(),
                status: "working".into(),
                activity: vec!["Assigned by Main Agent".into()],
                report: String::new(),
            });
        });

        let cdp_hint = if crate::virtual_desktop::active_virtual_display().is_some() {
            " For web pages in Virtual Chrome, prefer `browser_tabs`, `browser_dom`, `browser_fill`, `browser_click`, and `browser_eval`, then finish with a fresh `browser_dom` or `computer_screen` to verify."
        } else {
            ""
        };
        let brief = format!(
            "You are `{name}` (role: {role}), a specialist agent on Taskmaster's Computer Team.\n\
             Complete ONLY your assigned task using `computer_screen`, `computer_act` (`move`, `click`, `type`, `press`, `scroll`, `open_url`, `open_app`, `focus_window`, `windows`), `request_human_intervention`, `web_search`, or `web_fetch`.{cdp_hint}\n\
             ASK THE HUMAN WHENEVER UNCERTAIN OR BLOCKED: Never guess when multiple contacts, chats, accounts, videos, links, or files match (e.g. unsure who to message, whether the video/person on screen is the right one), or when encountering login/2FA/CAPTCHA/payment. Call `request_human_intervention(category='clarification'|'confirm_target'|'login', reason=..., instructions=..., options=[...])` immediately and wait for the human's answer.\n\
             When desktop interaction is part of your task, use the `0–1000` normalized coordinates from `Visible UI elements` or `computer_act(action='click_text', text='<exact button label>')` (with optional `prefer='right'` or `near_x`/`near_y`). Prefer `type(..., press_enter=true)` / `press('Enter')` to submit/send, `press('Esc')` to dismiss popups/modals, and reuse already-seen button coordinates in a single `batch` instead of taking extra screenshots; capture one final `capture_after: true` screenshot to visually verify completion.\n\
             STOP immediately once your single task is done (target 1–4 tool calls, never loop) and return a short, factual report to the Main Agent.\n\n\
             Assigned task:\n{task_brief}"
        );

        let worker_task = WorkerTask {
            brief,
            cwd: self.cwd.clone(),
            model: model.clone(),
            effort: None,
            dictionary: Some(DictionaryAccess {
                name: "taskmaster".into(),
                url: self.mcp_url.clone(),
                bearer_token: self.worker_token.clone(),
            }),
            timeout: Duration::from_secs(600),
            stall: Some(Duration::from_secs(60)),
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: Some(tm_harness::PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
        };

        let gate: Arc<dyn PermissionGate> =
            Arc::new(WorktreeGate::new(&self.cwd, Vec::new()).read_only().with_computer_browser());
        let (tx, rx) = mpsc::channel::<HarnessEvent>(128);
        let collector = spawn_agent_event_collector(
            Arc::clone(&self.manager),
            self.session_id.clone(),
            agent_id.clone(),
            agent_id.clone(),
            Arc::clone(&self.log_tracker),
            rx,
        );

        let res = harness.run(worker_task, gate, tx).await;
        let (raw_report, denied_tools) = collector.await.unwrap_or_default();
        let report_text = raw_report.trim().to_string();

        match res {
            Ok(summary) if summary.ok && !report_text.is_empty() && reply::limit_of(&report_text).is_none() => {
                self.manager.update_session(&self.session_id, |s| {
                    if let Some(a) = s.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.status = "reported".into();
                        a.report = report_text.clone();
                    }
                });
                json!({
                    "ok": true,
                    "agent_id": agent_id,
                    "name": name,
                    "role": role,
                    "report": report_text,
                })
            }
            Ok(_) => {
                let err_msg = reply::limit_of(&report_text)
                    .map(|l| reply::ReportedLimit::new(harness.id(), &name, l).sentence())
                    .unwrap_or_else(|| {
                        if !denied_tools.is_empty() {
                            format!("Permission denied for {}.", denied_tools.join(", "))
                        } else if report_text.is_empty() {
                            "Specialist stopped before reporting.".into()
                        } else {
                            report_text.clone()
                        }
                    });
                self.manager.update_session(&self.session_id, |s| {
                    if let Some(a) = s.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.status = "failed".into();
                        a.report = err_msg.clone();
                    }
                });
                json!({
                    "ok": false,
                    "agent_id": agent_id,
                    "name": name,
                    "role": role,
                    "error": err_msg,
                })
            }
            Err(err) => {
                let err_msg = reply::limit_from_error(&err)
                    .map(|l| reply::ReportedLimit::new(harness.id(), &name, l).sentence())
                    .unwrap_or_else(|| format!("{err:#}"));
                self.manager.update_session(&self.session_id, |s| {
                    if let Some(a) = s.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.status = "failed".into();
                        a.report = err_msg.clone();
                    }
                });
                json!({
                    "ok": false,
                    "agent_id": agent_id,
                    "name": name,
                    "role": role,
                    "error": err_msg,
                })
            }
        }
    }
}

fn request_human_intervention_tool() -> Value {
    json!({
        "name": "request_human_intervention",
        "description": "Pause execution and ask the human user a question, confirm a target/person/video/action when anything is ambiguous or uncertain, or hand over control for login, 2FA, password, payment, or CAPTCHA. Waits until the user replies or clicks Resume/Done.",
        "inputSchema": {
            "type": "object",
            "required": ["category", "reason", "instructions"],
            "properties": {
                "category": {
                    "type": "string",
                    "enum": ["clarification", "confirm_target", "login", "payment", "captcha", "confirmation", "blocked"]
                },
                "reason": { "type": "string", "description": "Short question or headline, e.g. 'Which Alex should I message?', 'Is this the right video?', or 'GitHub login required'" },
                "instructions": { "type": "string", "description": "Clear question, context from screen, or instructions for what the human should confirm, answer, or complete" },
                "options": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional clickable quick-reply choices for the human (e.g. matching contact names, video titles, or ['Yes', 'No'])"
                }
            }
        }
    })
}

#[async_trait::async_trait]
impl Extension for TeamTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let mut out = vec![request_human_intervention_tool()];
        if grant.page != "main" {
            return out;
        }
        out.extend([
            json!({
                "name": "spawn_agent",
                "description": "Spawn one specialist agent to perform a focused task on the user's computer or the web and report back to the Main Agent.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name", "role", "task"],
                    "properties": {
                        "name": { "type": "string", "description": "Short display name, e.g. 'Browser Agent' or 'Desktop Agent'" },
                        "role": { "type": "string", "description": "Specialist role, e.g. 'browser', 'desktop', 'research', 'verifier'" },
                        "task": { "type": "string", "description": "Self-contained instructions for this specialist" },
                        "harness": { "type": "string", "description": "Optional provider id" },
                        "model": { "type": "string", "description": "Optional model id" }
                    }
                }
            }),
            json!({
                "name": "spawn_agents",
                "description": "Spawn multiple specialist agents in parallel — each doing one focused job and reporting back to the Main Agent.",
                "inputSchema": {
                    "type": "object",
                    "required": ["agents"],
                    "properties": {
                        "agents": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["name", "role", "task"],
                                "properties": {
                                    "name": { "type": "string" },
                                    "role": { "type": "string" },
                                    "task": { "type": "string" },
                                    "harness": { "type": "string" },
                                    "model": { "type": "string" }
                                }
                            }
                        }
                    }
                }
            }),
        ]);
        out
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let stripped = tm_dictionary::strip_dict_prefix(name);
        if stripped == "request_human_intervention" {
            let category = args.get("category").and_then(Value::as_str).unwrap_or("clarification").trim().to_string();
            let reason = args.get("reason").and_then(Value::as_str).unwrap_or("Computer needs your input").trim().to_string();
            let instructions = args
                .get("instructions")
                .and_then(Value::as_str)
                .unwrap_or("Answer this question or complete this step on your computer, then click Done in Taskmaster.")
                .trim()
                .to_string();
            let options: Vec<String> = args
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(6)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let agent_id = if grant.page == "main" { "main" } else { "worker" };
            let agent_name = if grant.page == "main" { "Main Agent".to_string() } else { "Specialist Agent".to_string() };
            let decision = self
                .manager
                .wait_for_human(
                    &self.session_id,
                    agent_id,
                    HumanHandoffPrompt {
                        agent_name,
                        category,
                        reason,
                        instructions,
                        options,
                    },
                )
                .await;
            if decision.resume {
                let note = decision.note.unwrap_or_default();
                return Some(mcp_ok(
                    &json!({
                        "resumed": true,
                        "human_note": note,
                        "instruction": "The human answered / completed the requested step and handed control back. Use their answer in `human_note` if provided, take one fresh `computer_screen` if screen state changed, and finish the task."
                    })
                    .to_string(),
                ));
            } else {
                return Some(mcp_err(
                    decision
                        .note
                        .as_deref()
                        .unwrap_or("Human cancelled the intervention. Stop now."),
                ));
            }
        }
        if grant.page != "main" {
            return None;
        }
        match stripped {
            "spawn_agent" => {
                let agent_name = args.get("name").and_then(Value::as_str).unwrap_or("Specialist").trim().to_string();
                let role = args.get("role").and_then(Value::as_str).unwrap_or("specialist").trim().to_string();
                let Some(task_brief) = args.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return Some(mcp_err("`task` is required"));
                };
                let res = self
                    .run_one_specialist(
                        agent_name,
                        role,
                        task_brief.to_string(),
                        args.get("harness").and_then(Value::as_str),
                        args.get("model").and_then(Value::as_str),
                    )
                    .await;
                Some(mcp_ok(
                    &json!({
                        "report": res,
                        "instruction": "Specialist report received. If the user's request is now answered, STOP calling tools and reply to the user now."
                    })
                    .to_string(),
                ))
            }
            "spawn_agents" => {
                let Some(items) = args.get("agents").and_then(Value::as_array) else {
                    return Some(mcp_err("`agents` array is required"));
                };
                let mut set = tokio::task::JoinSet::new();
                for item in items.iter().take(MAX_SPECIALISTS_PER_SESSION) {
                    let agent_name = item.get("name").and_then(Value::as_str).unwrap_or("Specialist").trim().to_string();
                    let role = item.get("role").and_then(Value::as_str).unwrap_or("specialist").trim().to_string();
                    let Some(task_brief) = item.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let h = item.get("harness").and_then(Value::as_str).map(str::to_string);
                    let m = item.get("model").and_then(Value::as_str).map(str::to_string);
                    let task_owned = task_brief.to_string();
                    let tools = self.clone();
                    set.spawn(async move {
                        tools
                            .run_one_specialist(agent_name, role, task_owned, h.as_deref(), m.as_deref())
                            .await
                    });
                }
                let mut results = Vec::new();
                while let Some(res) = set.join_next().await {
                    if let Ok(val) = res {
                        results.push(val);
                    }
                }
                Some(mcp_ok(
                    &json!({
                        "reports": results,
                        "instruction": "All specialist reports are in. STOP calling tools and give your concise final answer to the user now."
                    })
                    .to_string(),
                ))
            }
            _ => None,
        }
    }
}

fn normalize_tool_name(name: &str) -> &str {
    let stripped = tm_dictionary::strip_dict_prefix(name);
    stripped
        .strip_prefix("mcp_taskmaster_")
        .or_else(|| stripped.strip_prefix("taskmaster_"))
        .unwrap_or(stripped)
}

fn summarize_tool_call(name: &str, input: &Value) -> String {
    let stripped = normalize_tool_name(name);
    if stripped == "computer_act" {
        let act = input.get("action").and_then(Value::as_str).unwrap_or("act");
        let detail = input
            .get("app")
            .or_else(|| input.get("text"))
            .or_else(|| input.get("url"))
            .or_else(|| input.get("key"))
            .or_else(|| input.get("title"))
            .and_then(Value::as_str)
            .map(|s| format!(" \"{s}\""))
            .or_else(|| {
                let x = input.get("x").and_then(Value::as_i64)?;
                let y = input.get("y").and_then(Value::as_i64)?;
                Some(format!(" ({x}, {y})"))
            })
            .unwrap_or_default();
        let enter = if act == "type"
            && input
                .get("press_enter")
                .or_else(|| input.get("submit"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            " +Enter"
        } else {
            ""
        };
        let cap = if input.get("capture_after").and_then(Value::as_bool) == Some(true) {
            " [+screen]"
        } else {
            ""
        };
        return format!("{act}{detail}{enter}{cap}");
    }
    if stripped == "request_human_intervention" {
        let cat = input.get("category").and_then(Value::as_str).unwrap_or("human");
        let reason = input.get("reason").and_then(Value::as_str).unwrap_or("");
        return format!("human({cat}): {reason}");
    }
    if matches!(
        stripped,
        "doc_build_script" | "doc_create_pptx" | "doc_create_docx" | "doc_edit_pptx" | "doc_edit_docx" | "doc_inspect"
    ) {
        let label = input
            .get("filename")
            .or_else(|| input.get("title"))
            .or_else(|| input.get("doc_id"))
            .or_else(|| input.get("path"))
            .and_then(Value::as_str)
            .map(|s| format!(" \"{s}\""))
            .unwrap_or_default();
        return format!("{stripped}{label}");
    }
    if matches!(
        stripped,
        "browser_dom" | "browser_click" | "browser_fill" | "browser_eval" | "browser_tabs"
    ) {
        let detail = input
            .get("action")
            .or_else(|| input.get("url"))
            .or_else(|| input.get("label"))
            .or_else(|| input.get("text"))
            .or_else(|| input.get("selector"))
            .or_else(|| input.get("filter"))
            .and_then(Value::as_str)
            .map(|s| {
                let clip: String = s.chars().take(48).collect();
                format!(" \"{clip}\"")
            })
            .or_else(|| input.get("idx").and_then(Value::as_u64).map(|i| format!(" #{i}")))
            .unwrap_or_default();
        return format!("{stripped}{detail}");
    }
    stripped.to_string()
}

fn is_unknown_model_error(err: &anyhow::Error) -> bool {
    let low = format!("{err:#}").to_ascii_lowercase();
    low.contains("unknown model")
        || low.contains("invalid model")
        || low.contains("model not found")
        || (low.contains("set_config_option") && low.contains("model"))
        || (low.contains("model") && low.contains("does not exist"))
}

/// Deterministic post-run audit so an agent cannot silently claim it sent a message or
/// finished an action when it only opened a page or never verified the screen afterwards.
fn compute_verification(task: &str, steps: &[ComputerStep]) -> ComputerVerification {
    let low = task.to_ascii_lowercase();
    let expects_delivery = [
        "send ", "message ", "say ", "reply", "dm ", "text ", "post ", "submit", "comment", "email ",
    ]
    .iter()
    .any(|kw| low.contains(kw));

    let mut action_count = 0usize;
    let mut mutating_actions = 0usize;
    let mut typed_or_sent = false;
    let mut last_mut_idx: Option<usize> = None;
    let mut last_screen_idx: Option<usize> = None;

    for (idx, st) in steps.iter().enumerate() {
        let tool = normalize_tool_name(&st.tool);
        if tool == "computer_screen" {
            if st.ok {
                last_screen_idx = Some(idx);
            }
            continue;
        }
        if matches!(
            tool,
            "doc_build_script" | "doc_create_pptx" | "doc_create_docx" | "doc_edit_pptx" | "doc_edit_docx"
        ) {
            action_count += 1;
            if st.ok {
                mutating_actions += 1;
                last_mut_idx = Some(idx);
                last_screen_idx = Some(idx);
            }
            continue;
        }
        if matches!(tool, "browser_dom" | "browser_eval") {
            if st.ok {
                last_screen_idx = Some(idx);
            }
            continue;
        }
        if matches!(tool, "browser_click" | "browser_fill" | "browser_tabs") {
            action_count += 1;
            if tool != "browser_tabs" {
                mutating_actions += 1;
                last_mut_idx = Some(idx);
            }
            if st.ok
                && (tool == "browser_fill"
                    || (tool == "browser_click" && st.summary.to_ascii_lowercase().contains("send")))
            {
                typed_or_sent = true;
            }
            continue;
        }
        if tool == "computer_act" {
            action_count += 1;
            let verb = st.summary.split_whitespace().next().unwrap_or("");
            if matches!(verb, "click" | "click_text" | "type" | "press" | "drag" | "scroll" | "batch") {
                mutating_actions += 1;
                last_mut_idx = Some(idx);
            }
            if st.ok
                && (matches!(verb, "type" | "press" | "batch")
                    || (verb == "click_text" && st.summary.to_ascii_lowercase().contains("send")))
            {
                typed_or_sent = true;
            }
            if st.ok && st.summary.contains("[+screen]") {
                last_screen_idx = Some(idx);
            }
        }
    }

    let post_action_screen = match (last_mut_idx, last_screen_idx) {
        (Some(m), Some(s)) => s >= m,
        (None, Some(_)) => true,
        _ => false,
    };

    if expects_delivery && (!typed_or_sent || mutating_actions == 0) {
        return ComputerVerification {
            verified: false,
            action_count,
            mutating_actions,
            typed_or_sent,
            post_action_screen,
            note: "Unverified: task asked to send/submit, but no typing or send action was executed.".into(),
        };
    }
    if mutating_actions > 0 && !post_action_screen {
        return ComputerVerification {
            verified: false,
            action_count,
            mutating_actions,
            typed_or_sent,
            post_action_screen,
            note: "Unverified: no screenshot was captured after the last action to confirm the result on screen.".into(),
        };
    }
    let note = if mutating_actions > 0 {
        format!("Verified on screen after {mutating_actions} action(s).")
    } else if last_screen_idx.is_some() {
        "Verified via desktop screenshot.".into()
    } else {
        "Completed without desktop mutations.".into()
    };
    ComputerVerification {
        verified: true,
        action_count,
        mutating_actions,
        typed_or_sent,
        post_action_screen,
        note,
    }
}

fn mcp_ok(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
}

fn mcp_err(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

struct PendingLogStep {
    seq: usize,
    started_at: Instant,
    agent: String,
    tool: String,
    action: String,
    summary: String,
    input: Value,
    denied_reason: Option<String>,
}

struct SessionLogTracker {
    session_id: String,
    total_steps: usize,
    screen_count: usize,
    act_count: usize,
    read_file_count: usize,
    error_count: usize,
    ocr_miss_count: usize,
    circuit_breaker_count: usize,
    pending: HashMap<String, PendingLogStep>,
    last_pending_id: Option<String>,
}

impl SessionLogTracker {
    fn new(session_id: String) -> Self {
        Self {
            session_id,
            total_steps: 0,
            screen_count: 0,
            act_count: 0,
            read_file_count: 0,
            error_count: 0,
            ocr_miss_count: 0,
            circuit_breaker_count: 0,
            pending: HashMap::new(),
            last_pending_id: None,
        }
    }

    fn on_call(&mut self, id: String, agent: &str, raw_tool: &str, summary: String, input: Value) {
        self.total_steps += 1;
        let seq = self.total_steps;
        let tool = normalize_tool_name(raw_tool).to_string();
        let action = if tool == "computer_act" {
            input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("act")
                .to_string()
        } else {
            tool.clone()
        };
        if tool == "computer_screen"
            || (tool == "computer_act" && input.get("capture_after").and_then(Value::as_bool) == Some(true))
        {
            self.screen_count += 1;
        }
        if tool == "computer_act" {
            self.act_count += 1;
        } else if tool == "read_file" {
            self.read_file_count += 1;
        }
        let key = if id.is_empty() { format!("step-{seq}") } else { id };
        self.last_pending_id = Some(key.clone());
        self.pending.insert(
            key,
            PendingLogStep {
                seq,
                started_at: Instant::now(),
                agent: agent.to_string(),
                tool,
                action,
                summary,
                input,
                denied_reason: None,
            },
        );
    }

    fn on_permission_denied(&mut self, agent: &str, raw_tool: &str) -> Option<usize> {
        let tool = normalize_tool_name(raw_tool);
        let key = self
            .pending
            .iter()
            .filter(|(_, p)| p.agent == agent && p.tool == tool)
            .max_by_key(|(_, p)| p.seq)
            .map(|(k, _)| k.clone())
            .or_else(|| {
                self.pending
                    .iter()
                    .filter(|(_, p)| p.agent == agent)
                    .max_by_key(|(_, p)| p.seq)
                    .map(|(k, _)| k.clone())
            })?;
        let pending = self.pending.get_mut(&key)?;
        pending.denied_reason = Some(format!("Permission denied for {tool}"));
        Some(pending.seq)
    }

    fn on_result(&mut self, id: &str, out: &str) -> Option<(usize, bool)> {
        let pending = self
            .pending
            .remove(id)
            .or_else(|| self.last_pending_id.take().and_then(|k| self.pending.remove(&k)))?;
        if self.last_pending_id.as_deref() == Some(id) {
            self.last_pending_id = None;
        }
        let duration_ms = pending.started_at.elapsed().as_millis() as u64;
        let ok = pending.denied_reason.is_none() && !result_looks_failed(out);
        let effective_out = if out.trim().is_empty()
            && let Some(reason) = pending.denied_reason.as_deref()
        {
            reason
        } else {
            out
        };
        let issue_tag = crate::computer_logs::classify_step_issue(&pending.tool, ok, duration_ms, effective_out);
        if !ok {
            self.error_count += 1;
        }
        if issue_tag.as_deref() == Some("ocr_miss") {
            self.ocr_miss_count += 1;
        } else if issue_tag.as_deref() == Some("circuit_breaker") {
            self.circuit_breaker_count += 1;
        }
        let seq = pending.seq;
        crate::computer_logs::record_step(crate::computer_logs::StepLogEntry {
            ts: crate::time::rfc3339_now(),
            session_id: self.session_id.clone(),
            agent: pending.agent,
            seq,
            tool: pending.tool,
            action: pending.action,
            summary: pending.summary,
            input: pending.input,
            ok,
            duration_ms,
            result_preview: effective_out.to_string(),
            issue_tag,
        });
        Some((seq, ok))
    }

    fn flush_pending(&mut self) {
        let mut leftover: Vec<PendingLogStep> = self.pending.drain().map(|(_, v)| v).collect();
        self.last_pending_id = None;
        leftover.sort_by_key(|p| p.seq);
        for pending in leftover {
            let denied = pending.denied_reason;
            let ok = denied.is_none();
            let preview = denied.unwrap_or_default();
            let issue_tag = if ok { None } else { Some("tool_error".to_string()) };
            if !ok {
                self.error_count += 1;
            }
            // Native provider tools that don't emit a matching ToolResult event are flushed
            // only when the session finishes; do not misattribute the entire session duration.
            crate::computer_logs::record_step(crate::computer_logs::StepLogEntry {
                ts: crate::time::rfc3339_now(),
                session_id: self.session_id.clone(),
                agent: pending.agent,
                seq: pending.seq,
                tool: pending.tool,
                action: pending.action,
                summary: pending.summary,
                input: pending.input,
                ok,
                duration_ms: 0,
                result_preview: preview,
                issue_tag,
            });
        }
    }
}

fn spawn_agent_event_collector(
    mgr_stream: Arc<ComputerTeamManager>,
    sid_stream: String,
    activity_agent: String,
    step_agent: String,
    tracker_stream: Arc<std::sync::Mutex<SessionLogTracker>>,
    mut rx: mpsc::Receiver<HarnessEvent>,
) -> tokio::task::JoinHandle<(String, Vec<String>)> {
    tokio::spawn(async move {
        let mut text = String::new();
        let mut denied_tools = Vec::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                HarnessEvent::Text { text: chunk } => {
                    text.push_str(&chunk);
                }
                HarnessEvent::ToolCall { id, name, input } => {
                    let summary = summarize_tool_call(&name, &input);
                    mgr_stream.push_activity(&sid_stream, &activity_agent, summary.clone());
                    mgr_stream.record_step(&sid_stream, &step_agent, &name, summary.clone(), true);
                    tracker_stream.lock().unwrap().on_call(id, &step_agent, &name, summary, input);
                }
                HarnessEvent::ToolResult { id, text: out, .. } => {
                    let snippet: String = out.trim().chars().take(90).collect();
                    if !snippet.is_empty() {
                        mgr_stream.push_activity(&sid_stream, &activity_agent, format!("Result: {snippet}"));
                    }
                    if let Some((seq, ok)) = tracker_stream.lock().unwrap().on_result(&id, &out)
                        && !ok
                    {
                        mgr_stream.mark_step_failed(&sid_stream, seq);
                    }
                }
                HarnessEvent::PermissionDecided { tool, allowed: false } => {
                    let short = normalize_tool_name(&tool).to_string();
                    if !denied_tools.contains(&short) {
                        denied_tools.push(short.clone());
                    }
                    mgr_stream.push_activity(
                        &sid_stream,
                        &activity_agent,
                        format!("Permission denied for `{short}`"),
                    );
                    if let Some(seq) = tracker_stream.lock().unwrap().on_permission_denied(&step_agent, &tool) {
                        mgr_stream.mark_step_failed(&sid_stream, seq);
                    }
                }
                _ => {}
            }
        }
        tracker_stream.lock().unwrap().flush_pending();
        (text, denied_tools)
    })
}

fn result_looks_failed(out: &str) -> bool {
    let low = out.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    low.contains("circuit_breaker:")
        || low.contains("permission check failed")
        || low.contains("user denied permission")
        || low.contains("permission denied for ")
        || low.contains("chrome cdp not reachable")
        || low.contains("element not found in active tab")
        || low.contains("input element not found in active tab")
        || (low.starts_with("computer_act(") && low.contains("failed:"))
        || (low.starts_with("computer_screen") && low.contains("failed:"))
        || low.starts_with("unknown tool:")
        || low.contains("refused to click")
        || low.contains("wayland remote desktop is not connected")
        || low.contains("\"iserror\":true")
        || low.contains("\"iserror\": true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_handoff_supports_clarification_options_and_legacy_deserialization() {
        let legacy: HumanHandoff = serde_json::from_value(json!({
            "id": "ho-1",
            "agent_name": "Main Agent",
            "category": "login",
            "reason": "Sign in required",
            "instructions": "Log in"
        }))
        .unwrap();
        assert!(legacy.options.is_empty());

        let hi = request_human_intervention_tool();
        let cats = hi["inputSchema"]["properties"]["category"]["enum"].as_array().unwrap();
        assert!(cats.iter().any(|v| v == "clarification"));
        assert!(cats.iter().any(|v| v == "confirm_target"));
        assert_eq!(hi["inputSchema"]["properties"]["options"]["type"], "array");
    }

    #[test]
    fn result_looks_failed_detects_permission_and_cdp_errors() {
        assert!(result_looks_failed(
            "permission check failed for mcp \"taskmaster/browser_click\": user denied permission for mcp(taskmaster/browser_click)"
        ));
        assert!(result_looks_failed("Chrome CDP not reachable on 127.0.0.1:9222"));
        assert!(result_looks_failed("Element not found in active tab (`Supabase`)."));
        assert!(!result_looks_failed("{\"ok\":true,\"clicked\":{\"found\":true}}"));
    }

    #[test]
    fn failed_steps_do_not_count_as_verified_delivery() {
        let steps = vec![
            ComputerStep {
                seq: 1,
                ts: 0,
                agent: "Main Agent".into(),
                tool: "browser_dom".into(),
                summary: "browser_dom".into(),
                ok: true,
            },
            ComputerStep {
                seq: 2,
                ts: 0,
                agent: "Main Agent".into(),
                tool: "browser_click".into(),
                summary: "browser_click #10".into(),
                ok: false,
            },
        ];
        let ver = compute_verification("Click BePro organization", &steps);
        assert!(!ver.verified);
    }
}
