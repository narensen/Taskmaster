//! Recovery and continuity for interrupted, paused, and waiting bot jobs.
//!
//! Keeps lifecycle decisions pure and testable so `computer_team.rs` stays focused on
//! driving sessions:
//! - Startup sweep of unfinished sessions (`running`, `paused`, `needs_human`)
//! - Conservative offline `may_have_sent` detection (when unsure, treat as sent)
//! - Paused-job retry scheduling, cancellation, and engine fallback (`next_engine`)
//! - Permission-denial recovery prompt naming the denied tool and real registered tools
//! - Plain one-sentence interrupted notices with "carry on"

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

use crate::bot_threads;
use crate::computer_team::{ComputerSession, HumanHandoff};
use crate::live::Live;
use crate::store::Records;

/// Unfinished sessions older than this are marked interrupted instead of auto-resumed.
pub const MAX_AUTO_RESUME_AGE_SECS: u64 = 7 * 24 * 3600;

/// Paused sessions older than this (from last activity) are marked interrupted on startup.
pub const MAX_PAUSED_AGE_SECS: u64 = 7 * 24 * 3600;

/// A job goes on after every restart, however many there are. Only one that comes down each time
/// before it has run for [`STEADY_SECS`] is left alone, or it could keep the app from ever starting.
pub const MAX_QUICK_CRASHES: u32 = 5;
pub const STEADY_SECS: u64 = 120;

/// How often in a row it was picked up and went down again at once.
pub fn quick_crashes(s: &ComputerSession) -> u32 {
    let r = &s.job.recovery;
    if session_last_activity(s).saturating_sub(r.resumed_at) > STEADY_SECS { 0 } else { r.recovery_attempts }
}

/// Upper bound on how many recovered jobs start concurrently on daemon boot.
pub const MAX_CONCURRENT_RECOVERIES: usize = 2;

/// Notice added to a session when it is automatically continued after a daemon restart.
pub const RESTART_NOTICE: &str = "Picked up where I left off after a restart.";

/// Runtime context attached when the daemon starts, allowing paused retries and restored
/// `needs_human` answers to relaunch jobs even after a restart.
#[derive(Clone)]
pub struct RecoveryLaunchCtx {
    pub project: PathBuf,
    pub live: Arc<Live>,
    pub records: Records,
    pub rt: tokio::runtime::Handle,
}

/// Per-manager in-memory state for job recovery, retry timers, and restored handoff listeners.
pub struct RecoveryState {
    default_ctx: Mutex<Option<RecoveryLaunchCtx>>,
    retry_timers: Mutex<HashMap<String, AbortHandle>>,
    resumed_this_boot: Mutex<HashSet<String>>,
    restored_handoffs: Mutex<HashSet<String>>,
    recovery_slots: Arc<Semaphore>,
}

impl Default for RecoveryState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecoveryState {
    pub fn new() -> Self {
        Self {
            default_ctx: Mutex::new(None),
            retry_timers: Mutex::new(HashMap::new()),
            resumed_this_boot: Mutex::new(HashSet::new()),
            restored_handoffs: Mutex::new(HashSet::new()),
            recovery_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERIES)),
        }
    }

    pub fn attach_launch_ctx(&self, ctx: RecoveryLaunchCtx) {
        *self.default_ctx.lock().unwrap() = Some(ctx);
    }

    pub fn launch_ctx(&self) -> Option<RecoveryLaunchCtx> {
        self.default_ctx.lock().unwrap().clone()
    }

    pub fn recovery_slots(&self) -> Arc<Semaphore> {
        Arc::clone(&self.recovery_slots)
    }

    pub fn set_retry_timer(&self, session_id: String, handle: AbortHandle) {
        if let Some(old) = self.retry_timers.lock().unwrap().insert(session_id, handle) {
            old.abort();
        }
    }

    pub fn cancel_retry_timer(&self, session_id: &str) -> bool {
        if let Some(handle) = self.retry_timers.lock().unwrap().remove(session_id) {
            handle.abort();
            true
        } else {
            false
        }
    }

    pub fn cancel_all_retry_timers(&self) {
        let handles: Vec<AbortHandle> = self
            .retry_timers
            .lock()
            .unwrap()
            .drain()
            .map(|(_, h)| h)
            .collect();
        for h in handles {
            h.abort();
        }
    }

    pub fn has_retry_timer(&self, session_id: &str) -> bool {
        self.retry_timers.lock().unwrap().contains_key(session_id)
    }

    pub fn retry_timer_ids(&self) -> HashSet<String> {
        self.retry_timers.lock().unwrap().keys().cloned().collect()
    }

    /// Record that `session_id` was auto-resumed during this daemon boot.
    /// Returns `false` if it was already resumed during this boot.
    pub fn mark_resumed_this_boot(&self, session_id: &str) -> bool {
        self.resumed_this_boot
            .lock()
            .unwrap()
            .insert(session_id.to_string())
    }

    pub fn resumed_this_boot_snapshot(&self) -> HashSet<String> {
        self.resumed_this_boot.lock().unwrap().clone()
    }

    pub fn register_restored_handoff(&self, session_id: String) {
        self.restored_handoffs.lock().unwrap().insert(session_id);
    }

    pub fn take_restored_handoff(&self, session_id: &str) -> bool {
        self.restored_handoffs.lock().unwrap().remove(session_id)
    }

    pub fn has_restored_handoff(&self, session_id: &str) -> bool {
        self.restored_handoffs.lock().unwrap().contains(session_id)
    }

    pub fn restored_handoff_ids(&self) -> HashSet<String> {
        self.restored_handoffs.lock().unwrap().clone()
    }

    pub fn clear_restored_handoffs(&self) {
        self.restored_handoffs.lock().unwrap().clear();
    }
}

/// Why an unfinished session was marked interrupted instead of automatically resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptReason {
    MayHaveSent,
    TooOld,
    NotPersonStarted,
    LoopLimitReached,
    SupersededByNewer,
    NoListener,
    UnknownEngine,
}

/// Decision made by the startup sweep for one unfinished session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SweepAction {
    ResumeRunning {
        session_id: String,
    },
    SchedulePausedRetry {
        session_id: String,
        retry_at_unix: u64,
    },
    KeepNeedsHuman {
        session_id: String,
    },
    MarkInterrupted {
        session_id: String,
        reason: InterruptReason,
    },
}

/// Last recorded activity timestamp for a session.
pub fn session_last_activity(s: &ComputerSession) -> u64 {
    let step = s.steps.last().map_or(0, |x| x.ts);
    let milestone = s.job.latest_milestone().map_or(0, |x| x.ts);
    s.created_at.max(step).max(milestone)
}

/// Conservative check for whether a saved session may already have sent, submitted,
/// paid for, or deleted something before a restart. When unsure, treat as sent.
pub fn may_have_sent_offline(session: &ComputerSession, base_may_have_sent: bool) -> bool {
    if base_may_have_sent || session.job.recovery.may_have_sent {
        return true;
    }

    let task_low = session.task.to_ascii_lowercase();
    let task_risky = [
        "send ", "submit ", "pay ", "buy ", "purchase ", "checkout", "delete ", "remove ",
        "transfer ", "post ", "publish ", "email ", "message ", "reply to ", "order ",
    ]
    .iter()
    .any(|kw| task_low.contains(kw));

    for step in &session.steps {
        let tool = normalize_tool(&step.tool);
        let sum_low = step.summary.to_ascii_lowercase();

        if crate::bot_cards::infer_outbound_by_name(tool) {
            return true;
        }
        if crate::t3_code::bot_tools::gives_work(tool)
            || crate::code_threads::bot_tools::gives_work(tool)
            || matches!(tool, "handoff_to_bot" | "use_terminal")
        {
            return true;
        }
        if tool == "computer_files"
            && ["delete", "remove", "rm ", "unlink", "trash", "move"]
                .iter()
                .any(|w| sum_low.contains(w))
        {
            return true;
        }
        if tool == "computer_schedule"
            && ["schedule_once", "create_routine", "delete", "run_now"]
                .iter()
                .any(|w| sum_low.contains(w))
        {
            return true;
        }
        if matches!(
            tool,
            "browser_click" | "browser_batch" | "browser_upload" | "browser_eval" | "computer_act"
        ) {
            let risky_summary = [
                "[send]", "send", "submit", "pay", "purchase", "checkout", "buy", "delete",
                "remove", "confirm", "post", "publish", "transfer", "order", "+enter",
                "press return", "press enter",
            ]
            .iter()
            .any(|w| sum_low.contains(w));
            if risky_summary || task_risky {
                return true;
            }
        }
    }

    for m in &session.job.milestones {
        let m_low = m.text.to_ascii_lowercase();
        if ["sent ", "submitted ", "paid ", "purchased ", "deleted ", "sent the "]
            .iter()
            .any(|w| m_low.contains(w))
        {
            return true;
        }
    }

    false
}

/// Normalize provider-prefixed tool names (e.g. `mcp_taskmaster_browser_click` -> `browser_click`).
fn normalize_tool(raw: &str) -> &str {
    let s = raw
        .strip_prefix("mcp__taskmaster__")
        .or_else(|| raw.strip_prefix("mcp_taskmaster_"))
        .or_else(|| raw.strip_prefix("taskmaster__"))
        .or_else(|| raw.strip_prefix("taskmaster_"))
        .or_else(|| raw.strip_prefix("taskmaster/"))
        .unwrap_or(raw);
    match s {
        "fs/read_text_file" => "read_file",
        "fs/write_text_file" => "write_file",
        "terminal/create" => "run_command",
        other => other,
    }
}

/// Plan what to do with every unfinished session loaded from disk on daemon startup.
///
/// `sessions` must be ordered newest-first (matching `ComputerTeamManager::order`).
/// Enforces:
/// - At most one resumed/active session per bot (older ones are marked interrupted)
/// - Under 6 hours for auto-resume, person-started (`origin == "user"`), not `may_have_sent`
/// - Loop limit: at most once per restart (`resumed_this_boot`) and at most twice in total
/// - Paused sessions re-schedule their retry timer if still eligible
/// - `needs_human` sessions stay open only if a runtime listener is attached and eligible
pub fn plan_startup_sweep(
    sessions: &[&ComputerSession],
    now: u64,
    has_runtime: bool,
    resumed_this_boot: &HashSet<String>,
    may_have_sent_fn: impl Fn(&ComputerSession) -> bool,
    harness_known: impl Fn(&str) -> bool,
) -> Vec<SweepAction> {
    let mut actions = Vec::new();
    let mut going: HashSet<String> = HashSet::new();
    let mut answered_since: HashSet<String> = HashSet::new();

    for s in sessions {
        // A background job is not replaced by a chat that went on beside it. A chat turn is.
        let mut claimed_bots = going.clone();
        // Work for someone who is away is not replaced either: nobody is there to start it again.
        if s.task_id.is_none() && !s.job.afk {
            claimed_bots.extend(answered_since.iter().cloned());
        }
        match s.status.as_str() {
            "running" => {
                if claimed_bots.contains(&s.bot_id) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::SupersededByNewer,
                    });
                    continue;
                }
                if !has_runtime {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NoListener,
                    });
                    continue;
                }
                if !matches!(s.origin.as_str(), "user" | "bot") {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NotPersonStarted,
                    });
                    continue;
                }
                let age = now.saturating_sub(session_last_activity(s));
                if age >= MAX_AUTO_RESUME_AGE_SECS {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::TooOld,
                    });
                    continue;
                }
                if resumed_this_boot.contains(&s.id)
                    || quick_crashes(s) >= MAX_QUICK_CRASHES
                {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::LoopLimitReached,
                    });
                    continue;
                }
                if may_have_sent_fn(s) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::MayHaveSent,
                    });
                    continue;
                }
                if !harness_known(&s.harness) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::UnknownEngine,
                    });
                    continue;
                }
                going.insert(s.bot_id.clone());
                actions.push(SweepAction::ResumeRunning {
                    session_id: s.id.clone(),
                });
            }
            "paused" => {
                if claimed_bots.contains(&s.bot_id) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::SupersededByNewer,
                    });
                    continue;
                }
                if !has_runtime {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NoListener,
                    });
                    continue;
                }
                if !matches!(s.origin.as_str(), "user" | "bot") {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NotPersonStarted,
                    });
                    continue;
                }
                if resumed_this_boot.contains(&s.id)
                    || quick_crashes(s) >= MAX_QUICK_CRASHES
                {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::LoopLimitReached,
                    });
                    continue;
                }
                if may_have_sent_fn(s) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::MayHaveSent,
                    });
                    continue;
                }
                let last_act = session_last_activity(s);
                let retry_at = s
                    .limit
                    .as_ref()
                    .and_then(|l| l.retry_at_unix)
                    .unwrap_or(now);
                let past_retry_age = now.saturating_sub(retry_at);
                let total_age = now.saturating_sub(last_act);
                if past_retry_age >= MAX_AUTO_RESUME_AGE_SECS || total_age >= MAX_PAUSED_AGE_SECS {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::TooOld,
                    });
                    continue;
                }
                if !harness_known(&s.harness) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::UnknownEngine,
                    });
                    continue;
                }
                going.insert(s.bot_id.clone());
                actions.push(SweepAction::SchedulePausedRetry {
                    session_id: s.id.clone(),
                    retry_at_unix: retry_at,
                });
            }
            "needs_human" => {
                if claimed_bots.contains(&s.bot_id) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::SupersededByNewer,
                    });
                    continue;
                }
                // A secret is only ever taken by the tool that asked, never put in a prompt.
                if !has_runtime || s.handoff.as_ref().is_none_or(|h| h.category == "secret") {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NoListener,
                    });
                    continue;
                }
                if !matches!(s.origin.as_str(), "user" | "bot") {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::NotPersonStarted,
                    });
                    continue;
                }
                if now.saturating_sub(session_last_activity(s)) >= MAX_AUTO_RESUME_AGE_SECS {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::TooOld,
                    });
                    continue;
                }
                if !harness_known(&s.harness) {
                    actions.push(SweepAction::MarkInterrupted {
                        session_id: s.id.clone(),
                        reason: InterruptReason::UnknownEngine,
                    });
                    continue;
                }
                going.insert(s.bot_id.clone());
                actions.push(SweepAction::KeepNeedsHuman {
                    session_id: s.id.clone(),
                });
            }
            _ => {
                // A newer finished user turn supersedes any older unfinished turn for the same bot.
                if s.origin == "user" {
                    answered_since.insert(s.bot_id.clone());
                }
            }
        }
    }

    actions
}

/// One plain sentence describing what is known about an interrupted job and telling the
/// person they can say "carry on".
pub fn interrupted_reply(session: &ComputerSession, reason: InterruptReason, cause: &str) -> String {
    let known = if let Some(ho) = session.handoff.as_ref() {
        let q = ho.reason.trim().trim_end_matches('.');
        if !q.is_empty() {
            format!("while waiting on your reply ({q})")
        } else {
            "while waiting on your reply".to_string()
        }
    } else if let Some(m) = session.job.latest_milestone() {
        format!("after \"{}\"", m.text.trim().trim_end_matches('.'))
    } else if let Some(st) = session.steps.last() {
        let summary: String = st.summary.trim().chars().take(80).collect();
        if !summary.is_empty() {
            format!("after \"{summary}\"")
        } else {
            "before the first checkpoint".to_string()
        }
    } else {
        "before the first checkpoint".to_string()
    };

    match reason {
        InterruptReason::MayHaveSent => format!(
            "{cause} {known}; something may already have gone out, so please check and say \"carry on\" if you want me to continue."
        ),
        _ => format!(
            "{cause} {known}; say \"carry on\" if you want me to continue."
        ),
    }
}

/// Build the handover note when a `needs_human` session is answered after a daemon restart.
pub fn handoff_answer_handover(
    base_handover: &str,
    handoff: Option<&HumanHandoff>,
    answer: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if !base_handover.trim().is_empty() {
        parts.push(base_handover.trim().to_string());
    }
    let question = handoff
        .map(|h| h.reason.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("your previous question");
    let reply = answer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Continue.");
    parts.push(format!(
        "THE PERSON ANSWERED YOUR WAITING QUESTION.\nQuestion: {question}\nPerson's answer: {reply}\nContinue this job from where you paused using their answer. Do not ask the same question again, and never repeat an action that already succeeded."
    ));
    format!("\n\n{}", parts.join("\n\n"))
}

/// Pick the engine to use when a paused job's retry timer fires.
/// First tries another allowed engine via `bot_threads::next_engine` (which never moves a
/// bot on a local or person-chosen engine). Otherwise retries `current_harness`.
/// Returns `(chosen_engine, switched)`.
pub fn pick_retry_engine(current_harness: &str, tried: &[String], now: u64) -> (String, bool) {
    let mut all_tried: Vec<String> = tried.to_vec();
    if !all_tried
        .iter()
        .any(|t| tm_harness::canonical_name(t) == tm_harness::canonical_name(current_harness))
    {
        all_tried.push(current_harness.to_string());
    }
    if let Some(next) = bot_threads::next_engine(&all_tried, now) {
        return (next, true);
    }
    (current_harness.to_string(), false)
}

/// Build a single-turn continuation prompt after a tool permission denial, naming the denied
/// tool(s) and the real registered Taskmaster tools for this session without widening permission.
pub fn permission_denial_continuation(
    denied_tools: &[String],
    registered_tools: &[String],
    prior_reply: &str,
) -> String {
    let denied_list = if denied_tools.is_empty() {
        "a tool".to_string()
    } else {
        denied_tools.join(", ")
    };

    let has = |name: &str| registered_tools.iter().any(|t| t == name);
    let mut suggestions: Vec<String> = Vec::new();

    let denied_file = denied_tools.iter().any(|t| {
        matches!(
            normalize_tool(t),
            "read_file" | "write_file" | "edit_file" | "list_dir" | "glob" | "grep" | "view_file"
        )
    });
    let denied_web = denied_tools.iter().any(|t| {
        matches!(
            normalize_tool(t),
            "web_fetch" | "fetch" | "webfetch" | "curl" | "web_search"
        )
    });
    let denied_shell = denied_tools.iter().any(|t| {
        matches!(
            normalize_tool(t),
            "run_command" | "bash" | "shell" | "terminal" | "execute"
        )
    });

    if denied_file {
        let mut alts = Vec::new();
        if has("computer_files") {
            alts.push("`computer_files` (read/list/write files)");
        }
        if has("doc_inspect") {
            alts.push("`doc_inspect` (inspect documents)");
        }
        if has("computer_pdf") {
            alts.push("`computer_pdf` (read PDFs)");
        }
        if !alts.is_empty() {
            suggestions.push(format!("For file access, use {}.", alts.join(", ")));
        }
    }
    if denied_web {
        let mut alts = Vec::new();
        if has("web_fetch") {
            alts.push("`web_fetch`");
        }
        if has("search_web") {
            alts.push("`search_web`");
        }
        if has("browser_dom") {
            alts.push("`browser_dom`");
        }
        if has("browser_extract") {
            alts.push("`browser_extract`");
        }
        if !alts.is_empty() {
            suggestions.push(format!("For web access, use {}.", alts.join(", ")));
        }
    }
    if denied_shell {
        let mut alts = Vec::new();
        if has("use_terminal") {
            alts.push("`use_terminal`");
        }
        if has("computer_files") {
            alts.push("`computer_files`");
        }
        if !alts.is_empty() {
            suggestions.push(format!("Instead of native shell, use {}.", alts.join(", ")));
        }
    }

    let allowed_line = if registered_tools.is_empty() {
        String::new()
    } else {
        format!(
            "\nAllowed Taskmaster MCP tools registered in this session: {}.",
            registered_tools.join(", ")
        )
    };
    let hint_line = if suggestions.is_empty() {
        String::new()
    } else {
        format!("\n{}", suggestions.join(" "))
    };
    let prior = prior_reply.trim();
    let prior_line = if prior.is_empty() {
        String::new()
    } else {
        format!(
            "\nPrior reply before stop: {}",
            prior.chars().take(800).collect::<String>()
        )
    };

    format!(
        "\n\nContinue this same run. Permission was denied for: {denied_list}. Do not call {denied_list} again, and do not ask for wider permissions.{hint_line}{allowed_line}{prior_line}\nUse only the allowed Taskmaster tools above to complete the request. Do not repeat any action that already succeeded. If the task cannot be completed with the allowed tools, say plainly what you could and could not do."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot_cards::BotTasksStore;
    use crate::bot_jobs::JobState;
    use crate::computer_team::{
        ComputerLimit, ComputerSession, ComputerStep, ComputerTeamManager, HumanHandoff, TeamAgent,
    };
    use crate::live::Live;
    use crate::store::{FileStore, Records};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-job-recovery-{tag}-{}",
            crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn now_unix() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn make_session(id: &str, bot_id: &str, status: &str, created_at: u64) -> ComputerSession {
        ComputerSession {
            id: id.into(),
            bot_id: bot_id.into(),
            bot_name: "Test Bot".into(),
            bot_avatar: String::new(),
            task: "Summarize the quarterly report".into(),
            harness: "claude".into(),
            model: None,
            status: status.into(),
            created_at,
            parent_session_id: None,
            agents: vec![TeamAgent {
                id: "main".into(),
                name: "Main Agent".into(),
                role: "coordinator".into(),
                task: "Summarize the quarterly report".into(),
                harness: "claude".into(),
                model: None,
                status: "working".into(),
                activity: Vec::new(),
                report: String::new(),
            }],
            steps: Vec::new(),
            handoff: None,
            latest_screen: None,
            final_reply: String::new(),
            error: None,
            limit: None,
            verification: None,
            attachments: Vec::new(),
            artifacts: Vec::new(),
            ui_previews: Vec::new(),
            stream_text: String::new(),
            stream_thought: String::new(),
            chain_depth: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: None,
            ack_line: None,
            is_inline: false,
            task_id: Some(format!("task-{id}")),
            job: JobState::default(),
            origin: "user".into(),
            title: None,
            notices: Vec::new(),
            finished_at: None,
        }
    }

    fn test_launch_ctx(dir: &std::path::Path) -> RecoveryLaunchCtx {
        let store: Arc<dyn crate::store::Store> = Arc::new(FileStore::new(dir.join("store")));
        RecoveryLaunchCtx {
            project: dir.to_path_buf(),
            live: Arc::new(Live::new(Arc::clone(&store))),
            records: Records::new(store),
            rt: tokio::runtime::Handle::current(),
        }
    }

    fn save_sessions(path: &std::path::Path, sessions: &[ComputerSession]) {
        let json = serde_json::to_string_pretty(sessions).unwrap();
        std::fs::write(path, json).unwrap();
    }

    #[tokio::test]
    async fn restart_sweep_resumes_recent_safe_user_job_with_notice() {
        let dir = temp_dir("resume-safe");
        let hist = dir.join("computer-sessions.json");
        let tasks = Arc::new(BotTasksStore::for_test(dir.join("bot-tasks.json")));
        let now = now_unix();

        let mut s = make_session("s-safe", "bot-1", "running", now.saturating_sub(60));
        s.steps.push(ComputerStep {
            seq: 1,
            ts: now.saturating_sub(30),
            agent: "Main Agent".into(),
            tool: "search_web".into(),
            summary: "search_web \"Q4 report\"".into(),
            ok: true,
            result_received: true,
        });
        save_sessions(&hist, &[s]);
        tasks.create_for_session("bot-1", "s-safe", "Summarize", "working");

        let mgr = Arc::new(
            ComputerTeamManager::new_with_history_path(Some(hist.clone())).with_tasks_store(Arc::clone(&tasks)),
        );
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert_eq!(
            actions,
            vec![SweepAction::ResumeRunning {
                session_id: "s-safe".into()
            }]
        );

        let loaded = mgr.get("s-safe").unwrap();
        assert_eq!(loaded.job.recovery.recovery_attempts, 1);
        assert!(
            loaded.notices.iter().any(|n| n.text == RESTART_NOTICE),
            "expected restart notice, got {:?}",
            loaded.notices
        );

        // Stop spawned background task cleanly before removing temp dir.
        mgr.graceful_shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn restart_sweep_no_resend_marks_interrupted_with_carry_on() {
        let dir = temp_dir("no-resend");
        let hist = dir.join("computer-sessions.json");
        let tasks = Arc::new(BotTasksStore::for_test(dir.join("bot-tasks.json")));
        let now = now_unix();

        // Case 1: persisted may_have_sent flag
        let mut s1 = make_session("s-sent-flag", "bot-1", "running", now.saturating_sub(60));
        s1.job.recovery.may_have_sent = true;
        s1.job.push_milestone(now.saturating_sub(30), "Opened mail.google.com", "progress");

        // Case 2: outbound browser click step (no flag, inferred conservatively)
        let mut s2 = make_session("s-sent-step", "bot-2", "running", now.saturating_sub(60));
        s2.task = "Send the invoice email to Alice".into();
        s2.steps.push(ComputerStep {
            seq: 1,
            ts: now.saturating_sub(20),
            agent: "Main Agent".into(),
            tool: "browser_click".into(),
            summary: "click \"Send\"".into(),
            ok: true,
            result_received: true,
        });

        save_sessions(&hist, &[s1, s2]);
        tasks.create_for_session("bot-1", "s-sent-flag", "Send", "working");
        tasks.create_for_session("bot-2", "s-sent-step", "Send", "working");

        let mgr = Arc::new(
            ComputerTeamManager::new_with_history_path(Some(hist)).with_tasks_store(Arc::clone(&tasks)),
        );
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert_eq!(
            actions,
            vec![
                SweepAction::MarkInterrupted {
                    session_id: "s-sent-flag".into(),
                    reason: InterruptReason::MayHaveSent,
                },
                SweepAction::MarkInterrupted {
                    session_id: "s-sent-step".into(),
                    reason: InterruptReason::MayHaveSent,
                },
            ]
        );

        for sid in ["s-sent-flag", "s-sent-step"] {
            let s = mgr.get(sid).unwrap();
            assert_eq!(s.status, "interrupted");
            assert_eq!(s.job.recovery.recovery_attempts, 0, "must never rerun");
            assert!(
                s.final_reply.contains("carry on"),
                "expected 'carry on' in reply: {}",
                s.final_reply
            );
            assert_eq!(tasks.get_for_session(sid).unwrap().status, "stopped");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn restart_sweep_enforces_age_origin_loop_limit_and_one_per_bot() {
        let dir = temp_dir("limits");
        let hist = dir.join("computer-sessions.json");
        let now = now_unix();

        let old = make_session("s-old", "bot-old", "running", now.saturating_sub(8 * 24 * 3600));
        let mut promise = make_session("s-promise", "bot-prom", "running", now.saturating_sub(60));
        promise.origin = "promise".into();
        let mut looped = make_session("s-loop", "bot-loop", "running", now.saturating_sub(60));
        looped.job.recovery.recovery_attempts = MAX_QUICK_CRASHES;
        looped.job.recovery.resumed_at = now.saturating_sub(70);

        // Two running sessions for the same bot: only newest is resumed, older is superseded.
        let newer = make_session("s-b1-new", "bot-same", "running", now.saturating_sub(30));
        let older = make_session("s-b1-old", "bot-same", "running", now.saturating_sub(90));

        // For someone who is away, a newer finished note from another bot does not end the older work.
        let mut away = make_session("s-away", "bot-away", "running", now.saturating_sub(90));
        away.job.afk = true;
        let mut note = make_session("s-note", "bot-away", "done", now.saturating_sub(20));
        note.origin = "bot".into();

        save_sessions(&hist, &[old, promise, looped, newer, older, note, away]);

        let mgr = Arc::new(ComputerTeamManager::new_with_history_path(Some(hist)));
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));

        assert!(actions.contains(&SweepAction::MarkInterrupted {
            session_id: "s-old".into(),
            reason: InterruptReason::TooOld,
        }));
        assert!(actions.contains(&SweepAction::MarkInterrupted {
            session_id: "s-promise".into(),
            reason: InterruptReason::NotPersonStarted,
        }));
        assert!(actions.contains(&SweepAction::MarkInterrupted {
            session_id: "s-loop".into(),
            reason: InterruptReason::LoopLimitReached,
        }));
        assert!(actions.contains(&SweepAction::ResumeRunning {
            session_id: "s-b1-new".into(),
        }));
        assert!(actions.contains(&SweepAction::MarkInterrupted {
            session_id: "s-b1-old".into(),
            reason: InterruptReason::SupersededByNewer,
        }));

        assert!(actions.contains(&SweepAction::ResumeRunning { session_id: "s-away".into() }));

        // Calling recover_on_startup again in the same boot must NOT resume s-b1-new a second time.
        let second = mgr.recover_on_startup(None);
        assert!(
            !second.iter().any(|a| matches!(a, SweepAction::ResumeRunning { session_id } if session_id == "s-b1-new")),
            "must resume at most once per restart"
        );

        mgr.graceful_shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn paused_job_schedules_retry_after_restart_and_cancel_clears_timer() {
        let dir = temp_dir("paused-cancel");
        let hist = dir.join("computer-sessions.json");
        let tasks = Arc::new(BotTasksStore::for_test(dir.join("bot-tasks.json")));
        let now = now_unix();

        let mut paused = make_session("s-paused", "bot-1", "paused", now.saturating_sub(60));
        paused.limit = Some(ComputerLimit {
            kind: "quota".into(),
            provider: "claude".into(),
            sentence: "Claude Code reached its limit.".into(),
            reset: Some("in 1m".into()),
            retry_at_unix: Some(now + 60),
            disposition: Some("retryable".into()),
        });
        save_sessions(&hist, &[paused]);
        tasks.create_for_session("bot-1", "s-paused", "Quota job", "waiting");

        let mgr = Arc::new(
            ComputerTeamManager::new_with_history_path(Some(hist)).with_tasks_store(Arc::clone(&tasks)),
        );
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert_eq!(
            actions,
            vec![SweepAction::SchedulePausedRetry {
                session_id: "s-paused".into(),
                retry_at_unix: now + 60,
            }]
        );
        assert_eq!(tasks.get_for_session("s-paused").unwrap().status, "waiting");

        // Cancel before retry must cancel the pending timer, mark session cancelled, and stop task.
        assert!(mgr.has_retry_timer("s-paused"));
        assert!(mgr.cancel("s-paused"));
        assert!(!mgr.has_retry_timer("s-paused"));
        assert_eq!(mgr.get("s-paused").unwrap().status, "cancelled");
        assert_eq!(tasks.get_for_session("s-paused").unwrap().status, "stopped");

        // Local / person-chosen engines never move to a cloud engine on their own.
        for own in ["ollama", "openrouter", "opencode"] {
            let (chosen, switched) = pick_retry_engine(own, &[own.into()], now);
            assert_eq!(chosen, own);
            assert!(!switched);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn paused_job_auto_retries_at_reset_time_without_click_after_restart() {
        let dir = temp_dir("paused-auto-retry");
        let hist = dir.join("computer-sessions.json");
        let now = now_unix();

        let mut paused = make_session("s-due", "bot-1", "paused", now.saturating_sub(120));
        paused.limit = Some(ComputerLimit {
            kind: "quota".into(),
            provider: "claude".into(),
            sentence: "Claude Code reached its limit.".into(),
            reset: Some("now".into()),
            retry_at_unix: Some(now),
            disposition: Some("retryable".into()),
        });
        save_sessions(&hist, &[paused]);

        let mgr = Arc::new(ComputerTeamManager::new_with_history_path(Some(hist)));
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert_eq!(
            actions,
            vec![SweepAction::SchedulePausedRetry {
                session_id: "s-due".into(),
                retry_at_unix: now,
            }]
        );

        // Wait briefly for the due retry timer to fire on its own (no button click).
        let mut fired = false;
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            let s = mgr.get("s-due").unwrap();
            if s.status != "paused"
                || s.job
                    .milestones
                    .iter()
                    .any(|m| m.text.contains("Retrying after provider quota pause"))
            {
                fired = true;
                break;
            }
        }
        assert!(fired, "paused job should auto-retry at its reset time without a click");

        mgr.graceful_shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_background_job_outlives_a_chat_beside_it_and_a_risky_pause_waits_for_the_person() {
        let dir = temp_dir("beside");
        let hist = dir.join("computer-sessions.json");
        let now = now_unix();
        let limit = ComputerLimit {
            kind: "quota".into(),
            provider: "claude".into(),
            sentence: "Claude Code reached its limit.".into(),
            reset: None,
            retry_at_unix: Some(now + 600),
            disposition: Some("retryable".into()),
        };
        let chat = make_session("s-chat", "bot-1", "done", now.saturating_sub(10));
        let job = make_session("s-job", "bot-1", "running", now.saturating_sub(60));
        let mut turn = make_session("s-turn", "bot-2", "running", now.saturating_sub(60));
        turn.task_id = None;
        let chat2 = make_session("s-chat2", "bot-2", "done", now.saturating_sub(10));
        save_sessions(&hist, &[chat, chat2, job, turn]);
        let mgr = Arc::new(ComputerTeamManager::new_with_history_path(Some(hist)));
        let actions = mgr.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert!(actions.contains(&SweepAction::ResumeRunning { session_id: "s-job".into() }), "{actions:?}");
        assert!(actions.contains(&SweepAction::MarkInterrupted {
            session_id: "s-turn".into(),
            reason: InterruptReason::SupersededByNewer,
        }));
        mgr.graceful_shutdown();

        let hist = dir.join("risky.json");
        let mut safe = make_session("s-safe", "bot-1", "paused", now);
        safe.limit = Some(limit.clone());
        let mut risky = make_session("s-risky", "bot-2", "paused", now);
        risky.limit = Some(limit);
        risky.job.recovery.may_have_sent = true;
        save_sessions(&hist, &[safe, risky]);
        let mgr = ComputerTeamManager::new_with_history_path(Some(hist));
        assert_eq!(mgr.settle_paused("s-safe"), Some(now + 600));
        assert_eq!(mgr.settle_paused("s-risky"), None);
        let risky = mgr.get("s-risky").unwrap();
        assert_eq!(risky.status, "paused");
        assert_eq!(risky.limit.unwrap().retry_at_unix, None, "nothing promises a retry that won't come");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn needs_human_not_answerable_without_listener_and_continues_after_restart() {
        let dir = temp_dir("needs-human");
        let hist = dir.join("computer-sessions.json");
        let now = now_unix();

        let mut waiting = make_session("s-wait", "bot-1", "needs_human", now.saturating_sub(60));
        waiting.handoff = Some(HumanHandoff {
            id: "ho-1".into(),
            agent_name: "Main Agent".into(),
            category: "confirmation".into(),
            reason: "Use the Q4 draft folder?".into(),
            instructions: "Confirm which folder to read.".into(),
            options: vec!["Yes".into(), "No".into()],
        });
        save_sessions(&hist, &[waiting]);

        // 1. Nothing can carry the answer: it must not look answerable.
        let alone = dir.join("alone.json");
        std::fs::copy(&hist, &alone).unwrap();
        let unattended = Arc::new(ComputerTeamManager::new_with_history_path(Some(alone)));
        unattended.recover_on_startup(None);
        let view = unattended.get("s-wait").unwrap();
        assert_eq!(view.status, "interrupted");
        assert!(view.handoff.is_none());
        assert!(!unattended.resume_handoff("s-wait", Some("Yes".into())));

        // 2. Loaded WITH daemon runtime (recover_on_startup called): stays answerable, and
        // answering continues the job with that answer.
        let restarted = Arc::new(ComputerTeamManager::new_with_history_path(Some(hist)));
        let actions = restarted.recover_on_startup(Some(test_launch_ctx(&dir)));
        assert_eq!(
            actions,
            vec![SweepAction::KeepNeedsHuman {
                session_id: "s-wait".into()
            }]
        );
        let live_view = restarted.get("s-wait").unwrap();
        assert_eq!(live_view.status, "needs_human");
        assert!(live_view.handoff.is_some());

        assert!(restarted.resume_handoff("s-wait", Some("Yes, use Q4".into())));
        let resumed = restarted.get("s-wait").unwrap();
        assert_eq!(resumed.status, "running");
        assert!(resumed.handoff.is_none());

        // Verify handover builder includes both the waiting question and the person's answer.
        let handover = handoff_answer_handover(
            "",
            Some(&HumanHandoff {
                id: "ho-1".into(),
                agent_name: "Main Agent".into(),
                category: "confirmation".into(),
                reason: "Use the Q4 draft folder?".into(),
                instructions: String::new(),
                options: Vec::new(),
            }),
            Some("Yes, use Q4"),
        );
        assert!(handover.contains("Use the Q4 draft folder?"));
        assert!(handover.contains("Yes, use Q4"));

        restarted.graceful_shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn bot_tasks_store_reconciles_on_start_and_delete() {
        let dir = temp_dir("tasks-reconcile");
        let hist = dir.join("computer-sessions.json");
        let tasks = Arc::new(BotTasksStore::for_test(dir.join("bot-tasks.json")));
        let now = now_unix();

        let done = make_session("s-done", "bot-1", "done", now.saturating_sub(120));
        let running = make_session("s-del", "bot-1", "running", now.saturating_sub(60));
        save_sessions(&hist, &[running, done]);

        tasks.create_for_session("bot-1", "s-done", "Finished job", "working");
        tasks.create_for_session("bot-1", "s-orphan", "Orphan job", "working");
        tasks.create_for_session("bot-1", "s-del", "Delete me", "working");

        let mgr = Arc::new(
            ComputerTeamManager::new_with_history_path(Some(hist)).with_tasks_store(Arc::clone(&tasks)),
        );
        // Reconcile with no runtime: s-done -> done, s-orphan -> stopped, s-del -> stopped (no listener).
        mgr.recover_on_startup(None);
        assert_eq!(tasks.get_for_session("s-done").unwrap().status, "done");
        assert_eq!(tasks.get_for_session("s-orphan").unwrap().status, "stopped");
        assert_eq!(tasks.get_for_session("s-del").unwrap().status, "stopped");

        // Deleting a thread stops any working task for it.
        tasks.create_for_session("bot-1", "s-del", "Delete me again", "working");
        assert_eq!(mgr.delete_thread("s-del"), 1);
        assert_eq!(tasks.get_for_session("s-del").unwrap().status, "stopped");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_denial_continuation_names_denied_tool_and_registered_tools() {
        let registered = vec![
            "computer_files".to_string(),
            "doc_inspect".to_string(),
            "search_web".to_string(),
        ];
        let prompt = permission_denial_continuation(&["read_file".into()], &registered, "Tried reading file.");
        assert!(prompt.contains("read_file"));
        assert!(prompt.contains("Do not call read_file again"));
        assert!(prompt.contains("computer_files"));
        assert!(prompt.contains("doc_inspect"));
        assert!(prompt.contains("search_web"));
        assert!(!prompt.contains("use_terminal"), "must not suggest unregistered tools");
    }

    #[test]
    fn graceful_shutdown_saves_unfinished_session_with_latest_steps_first() {
        let dir = temp_dir("shutdown-save");
        let hist = dir.join("computer-sessions.json");
        let now = now_unix();

        let s = make_session("s-live", "bot-1", "running", now);
        save_sessions(&hist, &[s]);

        let mgr = ComputerTeamManager::new_with_history_path(Some(hist.clone()));
        // Record a fresh step immediately (within the 5s throttle window so it isn't yet on disk)
        // and call graceful_shutdown().
        mgr.record_step_for_test("s-live", "search_web", "search_web \"latest numbers\"");
        mgr.graceful_shutdown();

        // Reload from disk: the unfinished session must still be "running" with its latest step!
        let reloaded = ComputerTeamManager::new_with_history_path(Some(hist));
        let raw = reloaded.get("s-live").unwrap();
        assert_eq!(raw.status, "running");
        assert_eq!(raw.steps.len(), 1);
        assert_eq!(raw.steps[0].summary, "search_web \"latest numbers\"");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
