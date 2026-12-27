//! Durable custom workflows engine: stores multi-step workflows (run, shell, notify)
//! under `.taskmaster/workflows.json` with HMAC-SHA256 webhook triggers and persisted run logs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::secret::random_hex;
use crate::secrets::SecretVault;

static WORKFLOW_IO_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
static WORKFLOW_WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime_nanos: u128,
    #[cfg(unix)]
    ino: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&meta);
    Some(FileStamp {
        len: meta.len(),
        mtime_nanos,
        #[cfg(unix)]
        ino,
    })
}

type PendingWorkflowCache =
    std::collections::HashMap<PathBuf, (Option<FileStamp>, Option<FileStamp>, bool)>;

static PENDING_CACHE: LazyLock<Mutex<PendingWorkflowCache>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

/// Notify the workflow supervisor immediately when workflows or executions change.
pub fn wake_supervisor() {
    WORKFLOW_WAKE.notify_one();
}

/// Future resolved whenever workflows or executions are persisted.
pub fn supervisor_notified() -> impl std::future::Future<Output = ()> {
    WORKFLOW_WAKE.notified()
}

/// O(1) stat-cached check for whether `project` has any enabled scheduled workflow or active
/// execution (`waiting_child`, `waiting_approval`, `running`).
/// Frequency × cardinality: supervisor ticks × open projects; avoids reading/parsing JSON when idle.
pub fn has_pending_work(project: &Path) -> bool {
    let wf_stamp = file_stamp(&workflows_path(project));
    let log_stamp = file_stamp(&workflow_runs_path(project));
    if wf_stamp.is_none() && log_stamp.is_none() {
        return false;
    }
    if let Some(&(cw, cl, pending)) = PENDING_CACHE.lock().unwrap().get(project)
        && cw == wf_stamp
        && cl == log_stamp
    {
        return pending;
    }
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let has_sched = wf_stamp.is_some()
        && read_workflows_unlocked(project)
            .iter()
            .any(|w| w.enabled && w.trigger == "schedule" && w.schedule_interval_secs.is_some_and(|s| s >= 1));
    let has_active = log_stamp.is_some()
        && read_logs_unlocked(project)
            .iter()
            .any(|e| matches!(e.status.as_str(), "waiting_child" | "waiting_approval" | "running"));
    let pending = has_sched || has_active;
    PENDING_CACHE
        .lock()
        .unwrap()
        .insert(project.to_path_buf(), (wf_stamp, log_stamp, pending));
    pending
}

pub const SUPPORTED_TRIGGERS: &[&str] = &["manual", "webhook", "run_done", "pr_opened", "schedule"];

pub fn is_supported_trigger(trigger: &str) -> bool {
    SUPPORTED_TRIGGERS.contains(&trigger)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkflowStep {
    pub id: String,
    pub name: String,
    /// `run` | `shell` | `notify`
    pub kind: String,
    pub command_or_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default)]
    pub auto_approve: bool,
}

impl Default for WorkflowStep {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "run".into(),
            command_or_prompt: String::new(),
            condition: None,
            auto_approve: false,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_version() -> u64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkflowDef {
    pub id: String,
    pub name: String,
    /// `manual` | `webhook` | `run_done` | `pr_opened` | `schedule`
    pub trigger: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_version")]
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_interval_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default)]
    pub webhook_secret_hint: String,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
    #[serde(default)]
    pub run_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
}

impl Default for WorkflowDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            trigger: "manual".into(),
            enabled: true,
            version: 1,
            max_concurrency: None,
            schedule_interval_secs: None,
            next_run_at: None,
            webhook_secret_hint: String::new(),
            steps: Vec::new(),
            run_count: 0,
            last_run_at: None,
            last_status: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowStepRecord {
    pub step_id: String,
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// `pending` | `running` | `waiting_child` | `waiting_approval` | `ok` | `failed` | `cancelled` | `blocked` | `skipped` | `uncertain`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

fn default_exec_status() -> String {
    "ok".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowExecutionLog {
    pub id: String,
    pub workflow_id: String,
    #[serde(default)]
    pub workflow_name: String,
    #[serde(default = "default_version")]
    pub definition_version: u64,
    #[serde(default)]
    pub steps_snapshot: Vec<WorkflowStep>,
    #[serde(default)]
    pub checkpointed_steps: Vec<usize>,
    pub trigger: String,
    /// `running` | `waiting_child` | `waiting_approval` | `waiting_human_approval` | `needs_recovery` | `ok` | `failed` | `cancelled` | `blocked`
    #[serde(default = "default_exec_status")]
    pub status: String,
    pub ok: bool,
    pub started_at: String,
    #[serde(default)]
    pub finished_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub current_step: usize,
    #[serde(default)]
    pub steps: Vec<WorkflowStepRecord>,
    #[serde(default)]
    pub step_outputs: Vec<Value>,
}

impl WorkflowExecutionLog {
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), "ok" | "failed" | "cancelled" | "blocked")
    }

    pub fn checkpoint_step(&mut self, idx: usize) {
        if !self.checkpointed_steps.contains(&idx) {
            self.checkpointed_steps.push(idx);
            self.checkpointed_steps.sort_unstable();
        }
    }

    pub fn sync_legacy_step_outputs(&mut self) {
        self.step_outputs = self
            .steps
            .iter()
            .map(|s| {
                json!({
                    "step": s.step_id,
                    "name": s.name,
                    "kind": s.kind,
                    "condition": s.condition,
                    "status": s.status,
                    "skipped": s.status == "skipped",
                    "child_run_id": s.child_run_id,
                    "child_outcome": s.child_outcome,
                    "exit_code": s.exit_code,
                    "error": s.error,
                    "result": s.output.clone().unwrap_or_else(|| json!({
                        "ok": s.status == "ok",
                        "status": s.status,
                        "run_id": s.child_run_id,
                        "error": s.error,
                    })),
                })
            })
            .collect();
    }
}

fn workflows_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/workflows.json")
}

fn workflow_runs_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/workflow-runs.json")
}

pub fn list_workflows(project: &Path) -> Vec<WorkflowDef> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    read_workflows_unlocked(project)
}

fn read_workflows_unlocked(project: &Path) -> Vec<WorkflowDef> {
    std::fs::read_to_string(workflows_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_workflows(project: &Path, items: &[WorkflowDef]) -> anyhow::Result<()> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    save_workflows_unlocked(project, items)
}

fn save_workflows_unlocked(project: &Path, items: &[WorkflowDef]) -> anyhow::Result<()> {
    let path = workflows_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(items)?)?;
    std::fs::rename(&tmp, &path)?;
    PENDING_CACHE.lock().unwrap().remove(project);
    wake_supervisor();
    Ok(())
}

pub fn list_workflow_logs(project: &Path) -> Vec<WorkflowExecutionLog> {
    if !workflow_runs_path(project).is_file() {
        return Vec::new();
    }
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    read_logs_unlocked(project)
}

fn read_logs_unlocked(project: &Path) -> Vec<WorkflowExecutionLog> {
    std::fs::read_to_string(workflow_runs_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_logs_unlocked(project: &Path, logs: &[WorkflowExecutionLog]) -> anyhow::Result<()> {
    let path = workflow_runs_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(logs)?)?;
    std::fs::rename(&tmp, &path)?;
    PENDING_CACHE.lock().unwrap().remove(project);
    wake_supervisor();
    Ok(())
}

pub fn get_execution(project: &Path, exec_id: &str) -> Option<WorkflowExecutionLog> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    read_logs_unlocked(project).into_iter().find(|e| e.id == exec_id)
}

pub enum BeginExecutionOutcome {
    Started(WorkflowExecutionLog),
    Deduplicated(WorkflowExecutionLog),
    ConcurrencyLimit { active: usize, max_concurrency: usize },
}

/// Start a new durable workflow execution with deduplication, bounded concurrency checks,
/// and definition version/step snapshotting.
pub fn begin_execution_checked(
    project: &Path,
    wf: &WorkflowDef,
    trigger: &str,
    payload: Value,
    dedupe_key: Option<String>,
) -> anyhow::Result<BeginExecutionOutcome> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut logs = read_logs_unlocked(project);
    let clean_key = dedupe_key
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref key) = clean_key
        && let Some(existing) = logs
            .iter()
            .find(|e| e.workflow_id == wf.id && e.dedupe_key.as_deref() == Some(key.as_str()))
    {
        return Ok(BeginExecutionOutcome::Deduplicated(existing.clone()));
    }
    if let Some(limit) = wf.max_concurrency.filter(|&n| n > 0) {
        let active = logs
            .iter()
            .filter(|e| e.workflow_id == wf.id && !e.is_terminal())
            .count();
        if active >= limit {
            return Ok(BeginExecutionOutcome::ConcurrencyLimit {
                active,
                max_concurrency: limit,
            });
        }
    }
    let started_at = crate::time::rfc3339_now();
    let steps = wf
        .steps
        .iter()
        .enumerate()
        .map(|(idx, s)| WorkflowStepRecord {
            step_id: if s.id.trim().is_empty() {
                format!("step-{}", idx + 1)
            } else {
                s.id.clone()
            },
            name: if s.name.trim().is_empty() {
                format!("Step {}", idx + 1)
            } else {
                s.name.clone()
            },
            kind: s.kind.clone(),
            condition: s.condition.clone(),
            status: "pending".into(),
            child_run_id: None,
            child_outcome: None,
            exit_code: None,
            error: None,
            output: None,
            approval_decision: None,
            approval_note: None,
            approved_at: None,
            started_at: None,
            finished_at: None,
        })
        .collect();
    let mut exec = WorkflowExecutionLog {
        id: format!("wfr-{}", random_hex(4)?),
        workflow_id: wf.id.clone(),
        workflow_name: wf.name.clone(),
        definition_version: wf.version.max(1),
        steps_snapshot: wf.steps.clone(),
        checkpointed_steps: Vec::new(),
        trigger: trigger.to_string(),
        status: "running".into(),
        ok: false,
        started_at,
        finished_at: String::new(),
        dedupe_key: clean_key,
        payload,
        current_step: 0,
        steps,
        step_outputs: Vec::new(),
    };
    exec.sync_legacy_step_outputs();
    logs.insert(0, exec.clone());
    logs.truncate(150);
    write_logs_unlocked(project, &logs)?;
    Ok(BeginExecutionOutcome::Started(exec))
}

/// Start a new durable workflow execution. If `dedupe_key` matches an already recorded execution
/// for the same workflow, returns `(existing, false)` without launching a duplicate.
pub fn begin_execution(
    project: &Path,
    wf: &WorkflowDef,
    trigger: &str,
    payload: Value,
    dedupe_key: Option<String>,
) -> anyhow::Result<(WorkflowExecutionLog, bool)> {
    match begin_execution_checked(project, wf, trigger, payload, dedupe_key)? {
        BeginExecutionOutcome::Started(exec) => Ok((exec, true)),
        BeginExecutionOutcome::Deduplicated(exec) => Ok((exec, false)),
        BeginExecutionOutcome::ConcurrencyLimit {
            active,
            max_concurrency,
        } => anyhow::bail!(
            "workflow `{}` reached concurrency limit ({active}/{max_concurrency})",
            wf.id
        ),
    }
}

/// Persist an updated workflow execution record atomically (inserting if missing).
pub fn save_execution(project: &Path, mut entry: WorkflowExecutionLog) -> anyhow::Result<()> {
    entry.sync_legacy_step_outputs();
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut logs = read_logs_unlocked(project);
    let mut changed = false;
    if let Some(slot) = logs.iter_mut().find(|e| e.id == entry.id) {
        if *slot != entry {
            *slot = entry;
            changed = true;
        }
    } else {
        logs.insert(0, entry);
        logs.truncate(150);
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    write_logs_unlocked(project, &logs)
}

/// Update workflow summary metadata (`run_count`, `last_run_at`, `last_status`) when an execution settles.
pub fn record_workflow_outcome(
    project: &Path,
    workflow_id: &str,
    status: &str,
    finished_at: &str,
) -> anyhow::Result<()> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut list = read_workflows_unlocked(project);
    if let Some(wf) = list.iter_mut().find(|w| w.id == workflow_id) {
        wf.run_count = wf.run_count.saturating_add(1);
        wf.last_run_at = Some(finished_at.to_string());
        wf.last_status = Some(status.to_string());
        save_workflows_unlocked(project, &list)?;
    }
    Ok(())
}

/// Called on daemon startup:
/// - Any shell step left in `running` when the daemon crashed is marked `uncertain` and its
///   execution moves to `needs_recovery` instead of blindly re-executing side effects.
/// - Returns IDs of executions that can be safely resumed (e.g. `waiting_child`, `waiting_approval`,
///   or `running` at a non-shell step).
pub fn recover_interrupted_on_startup(project: &Path) -> Vec<String> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut logs = read_logs_unlocked(project);
    let mut changed = false;
    let mut resumable = Vec::new();
    for exec in logs.iter_mut() {
        if exec.is_terminal()
            || exec.status == "needs_recovery"
            || exec.status == "waiting_human_approval"
        {
            continue;
        }
        let mut uncertain = false;
        for step in exec.steps.iter_mut() {
            if step.status == "running" && step.kind == "shell" {
                step.status = "uncertain".into();
                step.error = Some(
                    "Daemon restarted while this shell command was running; its outcome is uncertain. Choose Retry or Skip to recover.".into(),
                );
                uncertain = true;
                changed = true;
            }
        }
        if uncertain {
            exec.status = "needs_recovery".into();
            exec.ok = false;
            exec.sync_legacy_step_outputs();
        } else {
            resumable.push(exec.id.clone());
        }
    }
    if changed {
        let _ = write_logs_unlocked(project, &logs);
    }
    resumable
}

/// Apply an explicit user recovery decision (`retry` | `skip` | `cancel`) to an execution in
/// `needs_recovery` or `blocked`. Returns the updated execution ready to advance (or cancelled).
pub fn resolve_recovery(
    project: &Path,
    exec_id: &str,
    action: &str,
) -> anyhow::Result<Option<WorkflowExecutionLog>> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut logs = read_logs_unlocked(project);
    let Some(exec) = logs.iter_mut().find(|e| e.id == exec_id) else {
        return Ok(None);
    };
    if !matches!(exec.status.as_str(), "needs_recovery" | "blocked") {
        anyhow::bail!("execution `{exec_id}` is `{}` and does not need recovery", exec.status);
    }
    let idx = exec
        .steps
        .iter()
        .position(|s| matches!(s.status.as_str(), "uncertain" | "blocked"))
        .unwrap_or(exec.current_step.min(exec.steps.len().saturating_sub(1)));
    match action {
        "retry" => {
            if let Some(step) = exec.steps.get_mut(idx) {
                step.status = "pending".into();
                step.error = None;
                step.exit_code = None;
                step.child_run_id = None;
                step.child_outcome = None;
                step.output = None;
                step.started_at = None;
                step.finished_at = None;
            }
            exec.current_step = idx;
            exec.status = "running".into();
            exec.finished_at.clear();
        }
        "skip" => {
            if let Some(step) = exec.steps.get_mut(idx) {
                step.status = "skipped".into();
                step.error = Some("Skipped during crash recovery".into());
                step.finished_at = Some(crate::time::rfc3339_now());
            }
            exec.current_step = idx + 1;
            exec.status = "running".into();
            exec.finished_at.clear();
        }
        "cancel" => {
            if let Some(step) = exec.steps.get_mut(idx) {
                step.status = "cancelled".into();
                step.finished_at = Some(crate::time::rfc3339_now());
            }
            exec.status = "cancelled".into();
            exec.ok = false;
            exec.finished_at = crate::time::rfc3339_now();
        }
        other => anyhow::bail!("unknown recovery action `{other}`: use retry, skip, or cancel"),
    }
    exec.sync_legacy_step_outputs();
    let updated = exec.clone();
    write_logs_unlocked(project, &logs)?;
    Ok(Some(updated))
}

/// Persist an explicit human decision (`approve` | `reject`) for a workflow paused at an `approval` step.
pub fn resolve_approval(
    project: &Path,
    exec_id: &str,
    decision: &str,
    note: Option<&str>,
) -> anyhow::Result<Option<WorkflowExecutionLog>> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut logs = read_logs_unlocked(project);
    let Some(exec) = logs.iter_mut().find(|e| e.id == exec_id) else {
        return Ok(None);
    };
    if exec.status != "waiting_human_approval" {
        anyhow::bail!(
            "execution `{exec_id}` is `{}` and is not awaiting human approval",
            exec.status
        );
    }
    let idx = exec
        .steps
        .iter()
        .position(|s| s.kind == "approval" && s.status == "waiting_approval")
        .unwrap_or(exec.current_step.min(exec.steps.len().saturating_sub(1)));
    let now = crate::time::rfc3339_now();
    let clean_note = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    match decision {
        "approve" | "approved" => {
            if let Some(step) = exec.steps.get_mut(idx) {
                step.status = "ok".into();
                step.approval_decision = Some("approved".into());
                step.approval_note = clean_note.clone();
                step.approved_at = Some(now.clone());
                step.finished_at = Some(now.clone());
                step.output = Some(json!({
                    "ok": true,
                    "decision": "approved",
                    "note": clean_note,
                    "approved_at": now,
                }));
            }
            exec.checkpoint_step(idx);
            exec.current_step = idx + 1;
            exec.status = "running".into();
            exec.finished_at.clear();
        }
        "reject" | "rejected" => {
            let reason = clean_note
                .clone()
                .map(|n| format!("Approval rejected: {n}"))
                .unwrap_or_else(|| "Approval rejected by user".into());
            if let Some(step) = exec.steps.get_mut(idx) {
                step.status = "failed".into();
                step.approval_decision = Some("rejected".into());
                step.approval_note = clean_note.clone();
                step.approved_at = Some(now.clone());
                step.error = Some(reason.clone());
                step.finished_at = Some(now.clone());
                step.output = Some(json!({
                    "ok": false,
                    "decision": "rejected",
                    "note": clean_note,
                    "approved_at": now,
                }));
            }
            exec.checkpoint_step(idx);
            exec.current_step = idx + 1;
            exec.status = "running".into();
            exec.finished_at.clear();
        }
        other => anyhow::bail!("unknown approval decision `{other}`: use approve or reject"),
    }
    exec.sync_legacy_step_outputs();
    let updated = exec.clone();
    write_logs_unlocked(project, &logs)?;
    Ok(Some(updated))
}

/// Atomically claim scheduled workflows due at or before `now_secs`, advancing `next_run_at`
/// and returning `(workflow, dedupe_key)` pairs so each scheduled slot runs at most once.
pub fn claim_due_scheduled_workflows(project: &Path, now_secs: u64) -> Vec<(WorkflowDef, String)> {
    if !workflows_path(project).is_file() {
        return Vec::new();
    }
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut list = read_workflows_unlocked(project);
    let mut due = Vec::new();
    let mut changed = false;
    for wf in list.iter_mut() {
        if !wf.enabled || wf.trigger != "schedule" {
            continue;
        }
        let Some(interval) = wf.schedule_interval_secs.filter(|&s| s >= 1) else {
            continue;
        };
        let next_secs = wf
            .next_run_at
            .as_deref()
            .and_then(crate::time::parse_rfc3339);
        let is_due = match next_secs {
            Some(ts) => now_secs >= ts,
            None => true,
        };
        if !is_due {
            continue;
        }
        let slot = next_secs.unwrap_or(now_secs);
        wf.next_run_at = Some(crate::time::rfc3339(now_secs.saturating_add(interval)));
        changed = true;
        due.push((wf.clone(), format!("schedule:{}:{}", wf.id, slot)));
    }
    if changed {
        let _ = save_workflows_unlocked(project, &list);
    }
    due
}

pub fn record_workflow_log(project: &Path, entry: WorkflowExecutionLog) -> anyhow::Result<()> {
    save_execution(project, entry)
}

pub fn upsert_workflow(
    project: &Path,
    mut def: WorkflowDef,
    webhook_secret: Option<&str>,
) -> anyhow::Result<WorkflowDef> {
    if def.name.trim().is_empty() {
        anyhow::bail!("workflow `name` is required");
    }
    let trigger = def.trigger.trim();
    if !is_supported_trigger(trigger) {
        anyhow::bail!(
            "unsupported workflow trigger `{trigger}`: use manual, webhook, run_done, pr_opened, or schedule"
        );
    }
    def.trigger = trigger.to_string();
    if def.trigger == "schedule" {
        let interval = def.schedule_interval_secs.unwrap_or(0);
        if interval == 0 {
            anyhow::bail!("scheduled workflow requires `schedule_interval_secs` >= 1");
        }
        if def.next_run_at.as_deref().map(str::trim).unwrap_or("").is_empty() {
            def.next_run_at = Some(crate::time::rfc3339_after(Duration::from_secs(interval)));
        }
    }
    if let Some(0) = def.max_concurrency {
        def.max_concurrency = None;
    }
    if def.id.trim().is_empty() {
        def.id = format!("wf-{}", random_hex(4)?);
    } else {
        def.id = def
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(48)
            .collect();
    }
    for (idx, step) in def.steps.iter_mut().enumerate() {
        if step.id.trim().is_empty() {
            step.id = format!("step-{}", idx + 1);
        }
        if step.name.trim().is_empty() {
            step.name = format!("Step {}", idx + 1);
        }
        if !matches!(step.kind.as_str(), "run" | "shell" | "notify" | "approval") {
            anyhow::bail!(
                "unsupported step kind `{}`: use run, shell, notify, or approval",
                step.kind
            );
        }
    }
    if let Some(sec) = webhook_secret.map(str::trim).filter(|s| !s.is_empty()) {
        crate::web_access::default_vault().set("taskmaster-wf-webhook", &def.id, sec)?;
        def.webhook_secret_hint = "configured".into();
    }
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut list = read_workflows_unlocked(project);
    if let Some(existing) = list.iter_mut().find(|w| w.id == def.id) {
        if def.webhook_secret_hint.is_empty() {
            def.webhook_secret_hint = existing.webhook_secret_hint.clone();
        }
        def.version = existing.version.max(1).saturating_add(1);
        def.run_count = existing.run_count;
        def.last_run_at = existing.last_run_at.clone();
        def.last_status = existing.last_status.clone();
        *existing = def.clone();
    } else {
        def.version = 1;
        list.push(def.clone());
    }
    save_workflows_unlocked(project, &list)?;
    Ok(def)
}

pub fn delete_workflow(project: &Path, id: &str) -> anyhow::Result<bool> {
    let _g = WORKFLOW_IO_LOCK.lock().unwrap();
    let mut list = read_workflows_unlocked(project);
    let before = list.len();
    list.retain(|w| w.id != id);
    if list.len() == before {
        return Ok(false);
    }
    let _ = crate::web_access::default_vault().delete("taskmaster-wf-webhook", id);
    save_workflows_unlocked(project, &list)?;
    Ok(true)
}

/// Verify GitHub-style `sha256=<hex>` HMAC-SHA256 signature against `body`.
pub fn verify_webhook_hmac(secret: &str, body: &[u8], header_sig: &str) -> bool {
    let hex_part = header_sig.trim().strip_prefix("sha256=").unwrap_or(header_sig.trim());
    let Ok(sig_bytes) = decode_hex(hex_part) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, body, &sig_bytes).is_ok()
}

pub fn sign_webhook_hmac(secret: &str, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, body);
    let mut hex = String::with_capacity(tag.as_ref().len() * 2 + 7);
    hex.push_str("sha256=");
    for b in tag.as_ref() {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn decode_hex(raw: &str) -> Result<Vec<u8>, ()> {
    if !raw.len().is_multiple_of(2) || raw.is_empty() {
        return Err(());
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for i in (0..raw.len()).step_by(2) {
        let byte = u8::from_str_radix(&raw[i..i + 2], 16).map_err(|_| ())?;
        out.push(byte);
    }
    Ok(out)
}

pub fn condition_matches(condition: Option<&str>, prev_ok: bool, payload: &Value) -> bool {
    let Some(cond) = condition.map(str::trim).filter(|s| !s.is_empty()) else {
        return prev_ok;
    };
    match cond {
        "always" => true,
        "on_failure" => !prev_ok,
        "on_success" => prev_ok,
        other => payload.to_string().contains(other),
    }
}

pub async fn run_shell_step(project: &Path, command: &str) -> Value {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };
    cmd.current_dir(project)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = crate::secrets::redact_text(&String::from_utf8_lossy(&out.stdout));
            let stderr = crate::secrets::redact_text(&String::from_utf8_lossy(&out.stderr));
            json!({
                "ok": out.status.success(),
                "exit_code": out.status.code(),
                "stdout": stdout.chars().take(4000).collect::<String>(),
                "stderr": stderr.chars().take(4000).collect::<String>(),
            })
        }
        Ok(Err(e)) => json!({ "ok": false, "error": e.to_string() }),
        Err(_) => json!({ "ok": false, "error": "shell step timed out after 60s" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_crud_and_hmac_webhook_verification_work() {
        let dir = std::env::temp_dir().join(format!("tm-wf-test-{}", random_hex(4).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wf = WorkflowDef {
            id: String::new(),
            name: "PR Audit Workflow".into(),
            trigger: "webhook".into(),
            enabled: true,
            webhook_secret_hint: String::new(),
            steps: vec![WorkflowStep {
                id: "s1".into(),
                name: "Run cargo test".into(),
                kind: "shell".into(),
                command_or_prompt: "echo ok".into(),
                condition: Some("always".into()),
                auto_approve: false,
            }],
            ..Default::default()
        };
        let saved = upsert_workflow(&dir, wf, None).unwrap();
        assert!(saved.id.starts_with("wf-"));
        assert_eq!(list_workflows(&dir).len(), 1);

        let payload = br#"{"action":"opened"}"#;
        let sig = sign_webhook_hmac("topsecret", payload);
        assert!(verify_webhook_hmac("topsecret", payload, &sig));
        assert!(!verify_webhook_hmac("wrong", payload, &sig));

        assert!(condition_matches(Some("always"), false, &json!({})));
        assert!(condition_matches(Some("on_failure"), false, &json!({})));
        assert!(!condition_matches(Some("on_success"), false, &json!({})));

        assert!(delete_workflow(&dir, &saved.id).unwrap());
        assert!(list_workflows(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workflow_dedupes_triggers_and_flags_interrupted_shell_for_recovery() {
        let dir = std::env::temp_dir().join(format!("tm-wf-recover-{}", random_hex(4).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wf = upsert_workflow(
            &dir,
            WorkflowDef {
                name: "Deploy after run".into(),
                trigger: "run_done".into(),
                enabled: true,
                steps: vec![
                    WorkflowStep {
                        id: "s1".into(),
                        name: "Child build".into(),
                        kind: "run".into(),
                        command_or_prompt: "Build it".into(),
                        condition: None,
                        auto_approve: true,
                    },
                    WorkflowStep {
                        id: "s2".into(),
                        name: "Post deploy".into(),
                        kind: "shell".into(),
                        command_or_prompt: "echo deployed".into(),
                        condition: Some("on_success".into()),
                        auto_approve: false,
                    },
                ],
                ..Default::default()
            },
            None,
        )
        .unwrap();

        // Trigger deduplication prevents duplicate executions for the same event key.
        let (mut exec1, created1) =
            begin_execution(&dir, &wf, "run_done", json!({"run_id":"r1"}), Some("run_done:r1".into())).unwrap();
        assert!(created1);
        let (exec_dup, created2) =
            begin_execution(&dir, &wf, "run_done", json!({"run_id":"r1"}), Some("run_done:r1".into())).unwrap();
        assert!(!created2);
        assert_eq!(exec_dup.id, exec1.id);

        // Simulate daemon crash mid-shell-step (step 1 ok, step 2 running).
        exec1.steps[0].status = "ok".into();
        exec1.steps[1].status = "running".into();
        exec1.current_step = 1;
        exec1.status = "running".into();
        save_execution(&dir, exec1.clone()).unwrap();

        // Startup recovery MUST surface uncertain shell step as needs_recovery rather than resuming blindly.
        let resumable = recover_interrupted_on_startup(&dir);
        assert!(resumable.is_empty());
        let recovered = get_execution(&dir, &exec1.id).unwrap();
        assert_eq!(recovered.status, "needs_recovery");
        assert_eq!(recovered.steps[1].status, "uncertain");

        // Explicit skip resolves recovery and advances cleanly.
        let skipped = resolve_recovery(&dir, &exec1.id, "skip").unwrap().unwrap();
        assert_eq!(skipped.status, "running");
        assert_eq!(skipped.steps[1].status, "skipped");
        assert_eq!(skipped.current_step, 2);

        // Unsupported trigger is rejected.
        assert!(upsert_workflow(
            &dir,
            WorkflowDef {
                name: "Bad".into(),
                trigger: "nonexistent_trigger".into(),
                ..Default::default()
            },
            None,
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn has_pending_work_tracks_scheduled_and_manual_workflows() {
        let dir = std::env::temp_dir().join(format!(
            "tm-wf-pending-{}",
            random_hex(4).unwrap_or_else(|_| "0000".into())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(!has_pending_work(&dir));
        let manual = upsert_workflow(
            &dir,
            WorkflowDef {
                name: "Manual".into(),
                trigger: "manual".into(),
                enabled: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(!has_pending_work(&dir));

        let sched = upsert_workflow(
            &dir,
            WorkflowDef {
                id: manual.id,
                name: "Scheduled".into(),
                trigger: "schedule".into(),
                enabled: true,
                schedule_interval_secs: Some(60),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(has_pending_work(&dir));

        let _ = delete_workflow(&dir, &sched.id).unwrap();
        assert!(!has_pending_work(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
