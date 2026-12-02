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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant, LocalStore, McpState};
use tm_harness::{DictionaryAccess, Harness, HarnessEvent, PermissionGate, WorkerTask, WorktreeGate};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::computer_use::ComputerTools;
use crate::live::Live;
use crate::reply;
use crate::settings::Settings;
use crate::store::Records;
use crate::web_access::WebTools;

const MAX_SESSIONS: usize = 30;
const MAX_ACTIVITY_PER_AGENT: usize = 40;
const MAX_SPECIALISTS_PER_SESSION: usize = 4;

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
    /// "login" | "payment" | "captcha" | "confirmation" | "blocked"
    pub category: String,
    pub reason: String,
    pub instructions: String,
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
pub struct ComputerSession {
    pub id: String,
    pub task: String,
    pub harness: String,
    pub model: Option<String>,
    /// "running" | "needs_human" | "done" | "failed" | "cancelled"
    pub status: String,
    pub created_at: u64,
    pub agents: Vec<TeamAgent>,
    pub handoff: Option<HumanHandoff>,
    pub latest_screen: Option<ScreenSnapshot>,
    pub final_reply: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputerSessionSummary {
    pub id: String,
    pub task: String,
    pub harness: String,
    pub model: Option<String>,
    pub status: String,
    pub created_at: u64,
    pub agent_count: usize,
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
        Self {
            sessions: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            handles: Mutex::new(HashMap::new()),
            handoffs: Mutex::new(HashMap::new()),
        }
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
                    agent_count: s.agents.len(),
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
            }
            return true;
        }
        false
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
        agent_name: String,
        category: String,
        reason: String,
        instructions: String,
    ) -> HandoffDecision {
        let handoff_id = format!("ho-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into()));
        let (tx, rx) = oneshot::channel::<HandoffDecision>();
        self.handoffs.lock().unwrap().insert(session_id.to_string(), tx);
        crate::desktop_overlay::set_state("needs_human", &reason);
        self.update_session(session_id, |s| {
            s.status = "needs_human".into();
            s.handoff = Some(HumanHandoff {
                id: handoff_id,
                agent_name: agent_name.clone(),
                category: category.clone(),
                reason: reason.clone(),
                instructions: instructions.clone(),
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

    pub fn start(
        self: &Arc<Self>,
        task: String,
        harness_id: String,
        model: Option<String>,
        project: PathBuf,
        live: Arc<Live>,
        records: Records,
    ) -> Result<ComputerSession> {
        let harness = tm_harness::harness(&harness_id)
            .with_context(|| format!("unknown provider `{harness_id}`"))?;
        let id = format!("comp-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into()));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let session = ComputerSession {
            id: id.clone(),
            task: task.clone(),
            harness: harness.id().to_string(),
            model: model.clone(),
            status: "running".into(),
            created_at: now,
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
            handoff: None,
            latest_screen: None,
            final_reply: String::new(),
            error: None,
        };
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
        let mgr = Arc::clone(self);
        let run_id = id.clone();
        // Launch the native laptop black-border overlay (`● Taskmaster Running [Stop]` / `● Human Needed [Done]`).
        {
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
                .drive_session(&run_id, task, harness, model, project, live, records)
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
            crate::desktop_overlay::stop();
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

        let web_tools = WebTools::new(
            project.clone(),
            settings.web_access.clone(),
            &settings.search_endpoint(),
            live.clone(),
            records.clone(),
        );
        let computer_tools = ComputerTools::new(settings.computer_use, live.clone());
        let team_tools = Arc::new(TeamTools {
            manager: Arc::clone(self),
            session_id: session_id.to_string(),
            default_harness: harness.clone(),
            default_model: model.clone(),
            cwd: scratch.clone(),
            mcp_url: mcp_url.clone(),
            worker_token: worker_token.clone(),
            next_idx: Arc::new(Mutex::new(1)),
        });

        let extensions: Vec<Arc<dyn Extension>> = vec![web_tools, computer_tools, team_tools];
        mcp.extend(Arc::new(crate::code::Extensions(extensions)));

        let served = mcp.clone();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, tm_dictionary::router(served)).await;
        });

        let brief = format!(
            "You are Taskmaster's Main Computer Agent coordinating a team of specialist agents on the user's local computer.\n\
             This is NOT a software repository or code-generation task. Never create or edit project files.\n\n\
             Available tools:\n\
             - `computer_screen`: capture the desktop screen (returns PNG image + exact `screen: WxH` resolution). Use SPARINGLY — each screenshot flashes the screen.\n\
             - `computer_act`: physically drive the user's desktop with your dedicated Taskmaster cursor — `click_text(text, prefer?, near_x?, near_y?)` (EXACT OCR-grounded pixel-center click on any visible button/link label!), `find_text(text)`, `move(x, y)`, `click(x, y)`, `drag`, `type(text)`, `press(key)`, `scroll(delta_y)`, `open_url(url)`, `wait(seconds)`, `open_app(app)`, `windows`, `focus_window(title)`.\n\
             - `request_human_intervention(category, reason, instructions)`: pause and hand control to the user for sensitive or blocked steps (login, password, GitHub sudo/passkey/2FA confirmation, credit card / payment, CAPTCHA). The user completes it and clicks `Done`.\n\
             - `spawn_agent(name, role, task, harness?, model?)` / `spawn_agents(agents: [...])`: delegate focused jobs to up to {MAX_SPECIALISTS_PER_SESSION} specialist agents who execute them and report back to you.\n\
             - `web_search` / `web_fetch`: look up public URLs or info when needed.\n\n\
             Strict operating, safety & stopping rules:\n\
             1. HUMAN INTERVENTION: Whenever you see a login page, GitHub sudo/password confirmation, 2FA/passkey prompt, CAPTCHA, credit card / billing / checkout form, or irreversible confirmation requiring user approval, NEVER guess passwords or try to bypass it — immediately call `request_human_intervention` and wait for the user to click `Done`.\n\
             2. DEAD-CENTER CLICKING & FAST SINGLE-TURN ACTIONS: NEVER rush a single top-edge point! For any labeled button/tab/link (like `Change visibility`, `Change to public`, `Settings`, `Cleave`), ALWAYS use `computer_act(action='click_text', text='<exact button label>', prefer='right', wait_after=1.0, capture_after=true)` which OCR-grounds and optically centers inside the button container with 0px error. Whenever you click by coordinates (unlabeled icons or custom widgets), ALWAYS locate the full button bounding box `[left, top, right, bottom]` using the 100px grid and pass `box: [left, top, right, bottom]` so Taskmaster clicks the EXACT geometric centermost pixel (never the top edge). Always combine `wait_after` + `capture_after: true` (or `action='batch'`) to avoid separate wait/screenshot turns.\n\
             3. ACT DIRECTLY & VERIFY VISIBLY ON SCREEN: For sequential desktop workflows on one screen, execute directly with `computer_act` instead of spawning a subagent (avoids CLI startup latency). Only call `spawn_agents` when there are genuinely independent parallel subtasks. When asked to examine a multi-page PDF (e.g. Overleaf), document, feed, or long page, ACTUALLY focus the viewer and scroll through it (`click`/`scroll`/`press Page_Down` with `capture_after: true`) so you visibly inspect every relevant page on screen — never stop after 1 static screenshot claiming completion if more pages exist, and cite concrete headings/page details from what you actually saw. Once the goal is truly done and verified on screen, STOP calling tools immediately and return a concise final reply.\n\n\
             User request:\n{task}"
        );

        let worker_task = WorkerTask {
            brief,
            cwd: scratch.clone(),
            model: model.clone(),
            effort: None,
            dictionary: Some(DictionaryAccess {
                name: "taskmaster".into(),
                url: mcp_url,
                bearer_token: main_token,
            }),
            timeout: Duration::from_secs(600),
            stall: Some(Duration::from_secs(75)),
            read_only: true,
            code_mode: false,
            shell: None,
            permission_mode: Some(tm_harness::PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
        };

        let gate: Arc<dyn PermissionGate> = Arc::new(WorktreeGate::new(&scratch, Vec::new()).read_only());
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let mgr_stream = Arc::clone(self);
        let sid_stream = session_id.to_string();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = rx.recv().await {
                match ev {
                    HarnessEvent::Text { text: chunk } => {
                        text.push_str(&chunk);
                    }
                    HarnessEvent::ToolCall { name, .. } => {
                        mgr_stream.push_activity(&sid_stream, "main", format!("Calling {name}"));
                    }
                    HarnessEvent::ToolResult { text: out, .. } => {
                        let snippet: String = out.trim().chars().take(90).collect();
                        if !snippet.is_empty() {
                            mgr_stream.push_activity(&sid_stream, "main", format!("Result: {snippet}"));
                        }
                    }
                    _ => {}
                }
            }
            text
        });

        let run_res = harness.run(worker_task, gate, tx).await;
        let reply_text = collector.await.unwrap_or_default();
        server_task.abort();
        let _ = std::fs::remove_dir_all(&scratch);

        match run_res {
            Ok(summary) => {
                if let Some(limit) = reply::limit_of(&reply_text) {
                    let reported = reply::ReportedLimit::new(harness.id(), "Main Agent", limit);
                    let sentence = reported.sentence();
                    self.update_session(session_id, |s| {
                        s.status = "failed".into();
                        s.error = Some(sentence.clone());
                        s.final_reply = reply_text.trim().to_string();
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "failed".into();
                            main.report = sentence;
                        }
                    });
                } else if summary.ok {
                    let trimmed = reply_text.trim().to_string();
                    self.update_session(session_id, |s| {
                        s.status = "done".into();
                        s.final_reply = trimmed.clone();
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "reported".into();
                            main.report = trimmed;
                        }
                    });
                } else {
                    let err_msg = if reply_text.trim().is_empty() {
                        "Main Agent stopped before finishing.".to_string()
                    } else {
                        reply_text.trim().chars().take(600).collect()
                    };
                    self.update_session(session_id, |s| {
                        s.status = "failed".into();
                        s.error = Some(err_msg.clone());
                        s.final_reply = reply_text.trim().to_string();
                        if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                            main.status = "failed".into();
                            main.report = err_msg;
                        }
                    });
                }
            }
            Err(err) => {
                let err_msg = if let Some(limit) = reply::limit_from_error(&err) {
                    reply::ReportedLimit::new(harness.id(), "Main Agent", limit).sentence()
                } else {
                    format!("{err:#}")
                };
                self.update_session(session_id, |s| {
                    s.status = "failed".into();
                    s.error = Some(err_msg.clone());
                    if let Some(main) = s.agents.iter_mut().find(|a| a.id == "main") {
                        main.status = "failed".into();
                        main.report = err_msg;
                    }
                });
            }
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

        let brief = format!(
            "You are `{name}` (role: {role}), a specialist agent on Taskmaster's Computer Team.\n\
             Complete ONLY your assigned task using `computer_screen`, `computer_act` (`move`, `click`, `type`, `press`, `scroll`, `open_url`, `open_app`, `focus_window`, `windows`), `request_human_intervention`, `web_search`, or `web_fetch`.\n\
             SAFETY: If you encounter a login page, password, 2FA, CAPTCHA, or credit card / payment form, NEVER enter secrets or bypass it — immediately call `request_human_intervention` and wait for the human to resume you.\n\
             When desktop interaction is part of your task, ALWAYS prefer `computer_act(action='click_text', text='<exact button label>')` (with optional `prefer='right'` or `near_x`/`near_y`) for any labeled button/link so the Taskmaster cursor hits the exact OCR pixel center with 0px error; use raw `click(x, y)` from the 100px grid only for unlabeled icons, then `wait(1.5)` and verify once with `computer_screen`.\n\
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

        let gate: Arc<dyn PermissionGate> = Arc::new(WorktreeGate::new(&self.cwd, Vec::new()).read_only());
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let mgr_stream = Arc::clone(&self.manager);
        let sid_stream = self.session_id.clone();
        let aid_stream = agent_id.clone();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = rx.recv().await {
                match ev {
                    HarnessEvent::Text { text: chunk } => text.push_str(&chunk),
                    HarnessEvent::ToolCall { name: tool, .. } => {
                        mgr_stream.push_activity(&sid_stream, &aid_stream, format!("Calling {tool}"));
                    }
                    HarnessEvent::ToolResult { text: out, .. } => {
                        let snippet: String = out.trim().chars().take(90).collect();
                        if !snippet.is_empty() {
                            mgr_stream.push_activity(&sid_stream, &aid_stream, format!("Result: {snippet}"));
                        }
                    }
                    _ => {}
                }
            }
            text
        });

        let res = harness.run(worker_task, gate, tx).await;
        let report_text = collector.await.unwrap_or_default().trim().to_string();

        match res {
            Ok(summary) if summary.ok && reply::limit_of(&report_text).is_none() => {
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
                        if report_text.is_empty() {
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

#[async_trait::async_trait]
impl Extension for TeamTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let mut out = vec![json!({
            "name": "request_human_intervention",
            "description": "Pause execution and hand control to the human user whenever login, 2FA, password, credit card / payment details, CAPTCHA, or sensitive confirmation is required. Waits until the user clicks Resume.",
            "inputSchema": {
                "type": "object",
                "required": ["category", "reason", "instructions"],
                "properties": {
                    "category": {
                        "type": "string",
                        "enum": ["login", "payment", "captcha", "confirmation", "blocked"]
                    },
                    "reason": { "type": "string", "description": "Short headline, e.g. 'GitHub login required' or 'Credit card details needed'" },
                    "instructions": { "type": "string", "description": "Clear instructions for what the human should do before clicking Resume" }
                }
            }
        })];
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
            let category = args.get("category").and_then(Value::as_str).unwrap_or("blocked").trim().to_string();
            let reason = args.get("reason").and_then(Value::as_str).unwrap_or("Human action needed").trim().to_string();
            let instructions = args
                .get("instructions")
                .and_then(Value::as_str)
                .unwrap_or("Complete this step on your computer, then click Resume in Taskmaster.")
                .trim()
                .to_string();
            let agent_id = if grant.page == "main" { "main" } else { "worker" };
            let agent_name = if grant.page == "main" { "Main Agent".to_string() } else { "Specialist Agent".to_string() };
            let decision = self
                .manager
                .wait_for_human(&self.session_id, agent_id, agent_name, category, reason, instructions)
                .await;
            if decision.resume {
                let note = decision.note.unwrap_or_default();
                return Some(mcp_ok(
                    &json!({
                        "resumed": true,
                        "human_note": note,
                        "instruction": "The human completed the requested step and handed control back. Take one fresh `computer_screen` to inspect the updated screen and finish the task."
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
