//! Structured logs collector for Computer Use sessions and desktop actions.
//!
//! Appends secret-scrubbed JSONL records to
//! `$XDG_STATE_HOME/taskmaster/computer-logs.jsonl` (or
//! `~/.local/state/taskmaster/computer-logs.jsonl`) with automatic rotation at
//! [`MAX_BYTES`]. Every desktop step records tool name, action verb, sanitized
//! input, execution latency (`duration_ms`), result preview, and an automatic
//! `issue_tag` (`ocr_miss`, `circuit_breaker`, `hud_blocked`, `offload_read`,
//! `tool_error`, `slow_step`). Completed sessions record aggregate metrics so
//! running many tasks highlights exact failure patterns and latency bottlenecks.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Rotate `computer-logs.jsonl` to `computer-logs.jsonl.1` past 16 MiB.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Tail window read from disk so querying stays O(1) bounded even across huge histories.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))?;
    Some(base.join("taskmaster").join("computer-logs.jsonl"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepLogEntry {
    pub ts: String,
    pub session_id: String,
    pub agent: String,
    pub seq: usize,
    pub tool: String,
    pub action: String,
    pub summary: String,
    pub input: Value,
    pub ok: bool,
    pub duration_ms: u64,
    pub result_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionLogEntry {
    pub ts: String,
    pub session_id: String,
    pub task: String,
    pub mode: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: String,
    pub duration_ms: u64,
    pub step_count: usize,
    pub screen_count: usize,
    pub act_count: usize,
    pub read_file_count: usize,
    pub error_count: usize,
    pub ocr_miss_count: usize,
    pub circuit_breaker_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub final_reply_preview: String,
    #[serde(default)]
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogRecord {
    Step(StepLogEntry),
    Session(SessionLogEntry),
}

#[derive(Debug, Clone, Serialize)]
pub struct TagCount {
    pub tag: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorCount {
    pub message: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ComputerLogStats {
    pub total_sessions: usize,
    pub done_sessions: usize,
    pub failed_sessions: usize,
    pub cancelled_sessions: usize,
    pub unverified_sessions: usize,
    pub avg_duration_ms: u64,
    pub avg_steps: f64,
    pub total_steps: usize,
    pub total_errors: usize,
    pub total_ocr_misses: usize,
    pub total_circuit_breakers: usize,
    pub total_read_file_offloads: usize,
    pub top_issues: Vec<TagCount>,
    pub top_errors: Vec<ErrorCount>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionTraceView {
    #[serde(flatten)]
    pub session: SessionLogEntry,
    pub steps: Vec<StepLogEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputerLogsReport {
    pub path: Option<String>,
    pub stats: ComputerLogStats,
    pub sessions: Vec<SessionTraceView>,
}

fn truncate_scrubbed(s: &str, max_chars: usize) -> String {
    let scrubbed = crate::secrets::redact_text(s);
    let compact: String = scrubbed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::new();
    for (idx, ch) in compact.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Sanitize tool input JSON before logging: keep structural fields (`action`, coordinates,
/// `box`, `key`, `app`, `press_enter`, `capture_after`, `steps`) while scrubbing secrets
/// and capping long string values so logs remain compact and safe.
pub fn sanitize_input(input: &Value) -> Value {
    match input {
        Value::String(s) => Value::String(truncate_scrubbed(s, 160)),
        Value::Array(items) => Value::Array(items.iter().take(12).map(sanitize_input).collect()),
        Value::Object(map) => {
            let mut clean = serde_json::Map::new();
            for (k, v) in map {
                let low = k.to_ascii_lowercase();
                if low.contains("password") || low.contains("secret") || low.contains("token") {
                    clean.insert(k.clone(), Value::String("[redacted]".into()));
                } else {
                    clean.insert(k.clone(), sanitize_input(v));
                }
            }
            Value::Object(clean)
        }
        other => other.clone(),
    }
}

/// Classify a single tool step into a failure or inefficiency tag when applicable.
pub fn classify_step_issue(
    tool: &str,
    ok: bool,
    duration_ms: u64,
    result_preview: &str,
) -> Option<String> {
    let low = result_preview.to_ascii_lowercase();
    if low.contains("circuit_breaker") {
        return Some("circuit_breaker".into());
    }
    if low.contains("refused to click") && low.contains("top hud") {
        return Some("hud_blocked".into());
    }
    if low.contains("no visible match found") {
        return Some("ocr_miss".into());
    }
    if !ok
        || low.starts_with("computer_act(") && low.contains("failed:")
        || low.contains("wayland remote desktop is not connected")
        || low.contains("command failed")
    {
        return Some("tool_error".into());
    }
    if tool == "read_file"
        && (low.contains("tool_output") || low.contains("jpeg") || low.contains("png") || low.contains("base64") || low.contains("image"))
    {
        return Some("offload_read".into());
    }
    if duration_ms >= 5000 && !matches!(tool, "request_human_intervention" | "spawn_agent" | "spawn_agents") {
        return Some("slow_step".into());
    }
    None
}

/// Compute session-level diagnostic issue tags from aggregate counters and status.
pub fn classify_session_issues(entry: &SessionLogEntry) -> Vec<String> {
    let mut tags = Vec::new();
    if entry.status == "failed" {
        tags.push("failed".into());
    } else if entry.status == "cancelled" {
        tags.push("cancelled".into());
    }
    if entry.limit_kind.is_some() {
        tags.push("provider_limit".into());
    }
    if entry.verified == Some(false) {
        tags.push("unverified".into());
    }
    if entry.ocr_miss_count > 0 {
        tags.push("ocr_miss".into());
    }
    if entry.circuit_breaker_count > 0 {
        tags.push("circuit_breaker".into());
    }
    if entry.error_count > 0 {
        tags.push("tool_error".into());
    }
    if entry.read_file_count >= 3 {
        tags.push("excessive_read_file".into());
    }
    if entry.step_count >= 16 {
        tags.push("high_step_count".into());
    }
    if entry.duration_ms >= 90_000 {
        tags.push("slow_session".into());
    }
    tags
}

fn append_record_to(path: &Path, record: &LogRecord, max_bytes: u64) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= max_bytes) {
        let rotated = path.with_extension("jsonl.1");
        let _ = std::fs::rename(path, rotated);
    }
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    if let Ok(line) = serde_json::to_string(record) {
        let _ = writeln!(file, "{line}");
    }
}

pub fn record_step(mut entry: StepLogEntry) {
    entry.input = sanitize_input(&entry.input);
    entry.summary = truncate_scrubbed(&entry.summary, 200);
    entry.result_preview = truncate_scrubbed(&entry.result_preview, 260);
    if entry.issue_tag.is_none() {
        entry.issue_tag = classify_step_issue(&entry.tool, entry.ok, entry.duration_ms, &entry.result_preview);
    }
    let Some(path) = log_path() else { return };
    let _guard = WRITE_LOCK.lock().unwrap();
    append_record_to(&path, &LogRecord::Step(entry), MAX_BYTES);
}

pub fn record_session(mut entry: SessionLogEntry) {
    entry.task = truncate_scrubbed(&entry.task, 240);
    entry.final_reply_preview = truncate_scrubbed(&entry.final_reply_preview, 260);
    entry.error = entry.error.as_deref().map(|e| truncate_scrubbed(e, 260));
    entry.verification_note = entry.verification_note.as_deref().map(|n| truncate_scrubbed(n, 220));
    entry.issues = classify_session_issues(&entry);
    let Some(path) = log_path() else { return };
    let _guard = WRITE_LOCK.lock().unwrap();
    append_record_to(&path, &LogRecord::Session(entry), MAX_BYTES);
}

fn read_records_from(path: &Path, window: u64) -> Vec<LogRecord> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(window);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut iter = text.lines();
    if start > 0 {
        // Drop partial first line when seeking mid-file.
        let _ = iter.next();
    }
    iter.filter_map(|line| serde_json::from_str::<LogRecord>(line).ok())
        .collect()
}

pub fn build_report_from(
    path: Option<&Path>,
    limit: usize,
    session_filter: Option<&str>,
    only_issues: bool,
    issue_tag_filter: Option<&str>,
) -> ComputerLogsReport {
    let records = path.map(|p| read_records_from(p, TAIL_BYTES)).unwrap_or_default();
    let mut steps_by_session: HashMap<String, Vec<StepLogEntry>> = HashMap::new();
    let mut sessions_raw: Vec<SessionLogEntry> = Vec::new();

    for rec in records {
        match rec {
            LogRecord::Step(st) => {
                steps_by_session.entry(st.session_id.clone()).or_default().push(st);
            }
            LogRecord::Session(sess) => {
                sessions_raw.push(sess);
            }
        }
    }

    // Aggregate stats over all collected sessions (newest first).
    sessions_raw.reverse();
    let mut stats = ComputerLogStats {
        total_sessions: sessions_raw.len(),
        ..Default::default()
    };
    let mut total_dur: u128 = 0;
    let mut issue_counts: HashMap<String, usize> = HashMap::new();
    let mut error_counts: HashMap<String, usize> = HashMap::new();

    for s in &sessions_raw {
        match s.status.as_str() {
            "done" => stats.done_sessions += 1,
            "failed" => stats.failed_sessions += 1,
            "cancelled" => stats.cancelled_sessions += 1,
            _ => {}
        }
        if s.verified == Some(false) {
            stats.unverified_sessions += 1;
        }
        total_dur += s.duration_ms as u128;
        stats.total_steps += s.step_count;
        stats.total_errors += s.error_count;
        stats.total_ocr_misses += s.ocr_miss_count;
        stats.total_circuit_breakers += s.circuit_breaker_count;
        stats.total_read_file_offloads += s.read_file_count;

        for tag in &s.issues {
            *issue_counts.entry(tag.clone()).or_insert(0) += 1;
        }
        if let Some(ref err) = s.error {
            let sig = truncate_scrubbed(err, 90);
            if !sig.is_empty() {
                *error_counts.entry(sig).or_insert(0) += 1;
            }
        }
        if let Some(steps) = steps_by_session.get(&s.session_id) {
            for st in steps {
                if let Some(ref tag) = st.issue_tag
                    && matches!(tag.as_str(), "hud_blocked" | "offload_read" | "slow_step")
                {
                    *issue_counts.entry(tag.clone()).or_insert(0) += 1;
                }
                if !st.ok && !st.result_preview.is_empty() {
                    let sig = truncate_scrubbed(&st.result_preview, 90);
                    *error_counts.entry(sig).or_insert(0) += 1;
                }
            }
        }
    }

    if stats.total_sessions > 0 {
        stats.avg_duration_ms = (total_dur / stats.total_sessions as u128) as u64;
        stats.avg_steps = (stats.total_steps as f64) / (stats.total_sessions as f64);
    }

    let mut top_issues: Vec<TagCount> = issue_counts
        .into_iter()
        .map(|(tag, count)| TagCount { tag, count })
        .collect();
    top_issues.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
    top_issues.truncate(10);
    stats.top_issues = top_issues;

    let mut top_errors: Vec<ErrorCount> = error_counts
        .into_iter()
        .map(|(message, count)| ErrorCount { message, count })
        .collect();
    top_errors.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.message.cmp(&b.message)));
    top_errors.truncate(8);
    stats.top_errors = top_errors;

    let mut views = Vec::new();
    for s in sessions_raw {
        if let Some(sf) = session_filter
            && s.session_id != sf
        {
            continue;
        }
        let steps = steps_by_session.remove(&s.session_id).unwrap_or_default();
        let has_step_issue = steps.iter().any(|st| st.issue_tag.is_some());
        if only_issues && s.issues.is_empty() && !has_step_issue {
            continue;
        }
        if let Some(tag) = issue_tag_filter {
            let matches_sess = s.issues.iter().any(|t| t == tag);
            let matches_step = steps.iter().any(|st| st.issue_tag.as_deref() == Some(tag));
            if !matches_sess && !matches_step {
                continue;
            }
        }
        views.push(SessionTraceView { session: s, steps });
        if views.len() >= limit {
            break;
        }
    }

    ComputerLogsReport {
        path: path.map(|p| p.display().to_string()),
        stats,
        sessions: views,
    }
}

pub fn query(
    limit: usize,
    session_filter: Option<&str>,
    only_issues: bool,
    issue_tag_filter: Option<&str>,
) -> ComputerLogsReport {
    let path = log_path();
    build_report_from(path.as_deref(), limit.clamp(1, 200), session_filter, only_issues, issue_tag_filter)
}

pub fn export_raw_jsonl() -> String {
    let Some(path) = log_path() else {
        return String::new();
    };
    let _guard = WRITE_LOCK.lock().unwrap();
    std::fs::read_to_string(&path).unwrap_or_default()
}

pub fn clear_logs() -> anyhow::Result<()> {
    let Some(path) = log_path() else {
        return Ok(());
    };
    let _guard = WRITE_LOCK.lock().unwrap();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let rotated = path.with_extension("jsonl.1");
    if rotated.exists() {
        let _ = std::fs::remove_file(&rotated);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collects_redacts_classifies_and_aggregates_computer_logs() {
        let dir = std::env::temp_dir().join(format!("tm-comp-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("computer-logs.jsonl");

        let step1 = StepLogEntry {
            ts: "2026-12-03T00:00:01Z".into(),
            session_id: "comp-aaa".into(),
            agent: "main".into(),
            seq: 1,
            tool: "computer_act".into(),
            action: "click_text".into(),
            summary: "click_text \"Send\"".into(),
            input: sanitize_input(&json!({ "action": "click_text", "text": "Send", "password": "hunter2" })),
            ok: true,
            duration_ms: 420,
            result_preview: "No visible match found for `Send` on the current screenshot.".into(),
            issue_tag: None,
        };
        assert_eq!(step1.input.get("password").and_then(Value::as_str), Some("[redacted]"));
        let mut s1 = step1;
        s1.issue_tag = classify_step_issue(&s1.tool, s1.ok, s1.duration_ms, &s1.result_preview);
        assert_eq!(s1.issue_tag.as_deref(), Some("ocr_miss"));
        append_record_to(&path, &LogRecord::Step(s1), MAX_BYTES);

        let mut sess1 = SessionLogEntry {
            ts: "2026-12-03T00:00:05Z".into(),
            session_id: "comp-aaa".into(),
            task: "Send Hi to Vishal with token sk-1234567890abcdef1234567890abcdef".into(),
            mode: "host".into(),
            harness: "antigravity".into(),
            model: Some("gemini-4-hydrogen-low".into()),
            status: "done".into(),
            duration_ms: 4200,
            step_count: 1,
            screen_count: 0,
            act_count: 1,
            read_file_count: 0,
            error_count: 0,
            ocr_miss_count: 1,
            circuit_breaker_count: 0,
            verified: Some(false),
            verification_note: Some("Unverified: no screenshot after last action.".into()),
            limit_kind: None,
            error: None,
            final_reply_preview: "Tried clicking Send.".into(),
            issues: Vec::new(),
        };
        sess1.task = truncate_scrubbed(&sess1.task, 240);
        sess1.issues = classify_session_issues(&sess1);
        assert!(!sess1.task.contains("sk-1234567890abcdef"), "secret must be scrubbed");
        assert!(sess1.issues.contains(&"ocr_miss".to_string()));
        assert!(sess1.issues.contains(&"unverified".to_string()));
        append_record_to(&path, &LogRecord::Session(sess1), MAX_BYTES);

        let report = build_report_from(Some(&path), 50, None, true, None);
        assert_eq!(report.stats.total_sessions, 1);
        assert_eq!(report.stats.unverified_sessions, 1);
        assert_eq!(report.stats.total_ocr_misses, 1);
        assert_eq!(report.sessions.len(), 1);
        assert_eq!(report.sessions[0].steps.len(), 1);
        assert_eq!(report.sessions[0].steps[0].issue_tag.as_deref(), Some("ocr_miss"));

        let filtered = build_report_from(Some(&path), 50, None, false, Some("ocr_miss"));
        assert_eq!(filtered.sessions.len(), 1);
        let empty = build_report_from(Some(&path), 50, None, false, Some("circuit_breaker"));
        assert!(empty.sessions.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
