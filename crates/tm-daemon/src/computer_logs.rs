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
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Rotate `computer-logs.jsonl` to `computer-logs.jsonl.1` past 16 MiB.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Tail window read from disk so querying stays O(1) bounded even across huge histories.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
std::thread_local! {
    static TEST_COMPUTER_LOG_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_log_path<R>(override_path: Option<PathBuf>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_COMPUTER_LOG_PATH.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_COMPUTER_LOG_PATH.with(|cell| cell.replace(override_path));
    let _guard = Guard(prev);
    f()
}

/// Resolve the default session log path from explicit XDG state / HOME inputs.
pub fn default_log_path_from(xdg_state: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let base = xdg_state
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| home.filter(|p| !p.as_os_str().is_empty()).map(|h| h.join(".local/state")))?;
    Some(base.join("taskmaster").join("computer-logs.jsonl"))
}

pub fn log_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        TEST_COMPUTER_LOG_PATH.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        let xdg = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        default_log_path_from(xdg.as_deref(), home.as_deref())
    }
}

pub fn playbooks_path() -> Option<PathBuf> {
    log_path().map(|p| p.with_file_name("computer-playbooks.json"))
}

const CLEANUP_MARKER_NAME: &str = "log-redaction-v1.done";

/// Count-only summary returned by the one-time startup log redaction cleanup pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupCounts {
    pub files_scanned: usize,
    pub files_updated: usize,
    pub lines_redacted: usize,
}

impl CleanupCounts {
    pub fn summary_line(&self) -> String {
        format!(
            "log redaction cleanup: scanned {} file(s), updated {}, redacted {} line(s)",
            self.files_scanned, self.files_updated, self.lines_redacted
        )
    }
}

fn redact_log_file_in_place(path: &Path, is_jsonl: bool) -> anyhow::Result<(bool, usize)> {
    let src = crate::log::open_private_read(path)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    crate::log::ensure_private_dir(parent)?;

    let suffix = crate::secret::random_hex(6).unwrap_or_else(|_| format!("{}", std::process::id()));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("log");
    let tmp = path.with_file_name(format!(".{file_name}.{suffix}.redact.tmp"));

    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut lines_redacted = 0usize;
    let write_res = (|| -> anyhow::Result<()> {
        let tmp_file = opts.open(&tmp)?;
        #[cfg(unix)]
        crate::log::tighten_open_file(&tmp_file);
        let mut reader = BufReader::new(src);
        let mut writer = BufWriter::new(tmp_file);
        let mut raw_line = String::new();
        loop {
            raw_line.clear();
            let n = reader.read_line(&mut raw_line)?;
            if n == 0 {
                break;
            }
            let had_newline = raw_line.ends_with('\n');
            let line = raw_line.trim_end_matches(['\r', '\n']);

            let maybe_json = is_jsonl || line.trim_start().starts_with('{');
            let replaced: Option<String> = if maybe_json {
                if let Ok(mut val) = serde_json::from_str::<Value>(line) {
                    if crate::redact::redact_json(&mut val) {
                        lines_redacted += 1;
                        Some(serde_json::to_string(&val)?)
                    } else {
                        None
                    }
                } else {
                    match crate::redact::redact_with_runtime(line) {
                        std::borrow::Cow::Owned(clean) => {
                            lines_redacted += 1;
                            Some(clean)
                        }
                        std::borrow::Cow::Borrowed(_) => None,
                    }
                }
            } else {
                match crate::redact::redact_with_runtime(line) {
                    std::borrow::Cow::Owned(clean) => {
                        lines_redacted += 1;
                        Some(clean)
                    }
                    std::borrow::Cow::Borrowed(_) => None,
                }
            };

            match replaced {
                Some(clean) => {
                    writer.write_all(clean.as_bytes())?;
                    if had_newline {
                        writer.write_all(b"\n")?;
                    }
                }
                None => {
                    writer.write_all(raw_line.as_bytes())?;
                }
            }
        }
        writer.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if lines_redacted > 0 {
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        crate::log::tighten_file_mode(path);
        Ok((true, lines_redacted))
    } else {
        let _ = std::fs::remove_file(&tmp);
        Ok((false, 0))
    }
}

/// One-time atomic redaction cleanup of existing session and daemon logs in `state_dir`.
/// Returns `Ok(None)` when the marker file is already present. Reports counts only.
pub fn cleanup_logs_in_dir(state_dir: &Path) -> anyhow::Result<Option<CleanupCounts>> {
    let marker = state_dir.join(CLEANUP_MARKER_NAME);
    if marker.exists() {
        return Ok(None);
    }

    let mut counts = CleanupCounts::default();

    // Clean session log and its rotated copy under WRITE_LOCK.
    for name in ["computer-logs.jsonl", "computer-logs.jsonl.1"] {
        let target = state_dir.join(name);
        if target.is_file() {
            let _guard = WRITE_LOCK.lock().unwrap();
            counts.files_scanned += 1;
            let (updated, redacted) = redact_log_file_in_place(&target, true)?;
            if updated {
                counts.files_updated += 1;
                counts.lines_redacted += redacted;
            }
        }
    }

    // Clean daemon log and its rotated copy under daemon log's write lock.
    for name in ["daemon.log", "daemon.log.1"] {
        let target = state_dir.join(name);
        if target.is_file() {
            let _guard = crate::log::lock_write();
            counts.files_scanned += 1;
            let (updated, redacted) = redact_log_file_in_place(&target, false)?;
            if updated {
                counts.files_updated += 1;
                counts.lines_redacted += redacted;
            }
        }
    }

    let marker_body = serde_json::json!({
        "at": crate::time::rfc3339_now(),
        "files_scanned": counts.files_scanned,
        "files_updated": counts.files_updated,
        "lines_redacted": counts.lines_redacted,
    });
    crate::log::write_private_json(&marker, &marker_body)?;
    Ok(Some(counts))
}

/// Run the one-time startup redaction pass against the active state directory, logging counts only.
pub fn run_one_time_log_redaction_cleanup() -> Option<CleanupCounts> {
    let state_dir = log_path()?.parent().map(Path::to_path_buf)?;
    match cleanup_logs_in_dir(&state_dir) {
        Ok(Some(counts)) => {
            crate::log::note(&counts.summary_line());
            Some(counts)
        }
        Ok(None) => None,
        Err(err) => {
            crate::log::note(&format!("log redaction cleanup failed: {err}"));
            None
        }
    }
}

const MAX_PLAYBOOKS: usize = 64;
static PLAYBOOK_LOCK: Mutex<()> = Mutex::new(());

/// Learned execution hints per web domain or desktop app across Computer sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerPlaybook {
    pub key: String,
    pub preferred_path: String,
    #[serde(default)]
    pub working_patterns: Vec<String>,
    #[serde(default)]
    pub pitfalls: Vec<String>,
    pub successes: u32,
    pub failures: u32,
    pub updated_at: String,
}

fn extract_playbook_keys(text: &str) -> Vec<String> {
    let low = text.to_ascii_lowercase();
    let mut keys = Vec::new();
    // Extract explicit domain hosts from URLs or bare hostnames (e.g. linkedin.com, web.whatsapp.com).
    for raw in low.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '<' | '>')) {
        let stripped = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or(raw);
        let host = stripped.split(['/', '?', '#']).next().unwrap_or("").trim_start_matches("www.");
        let host = host.split(':').next().unwrap_or("");
        if host.contains('.')
            && host.len() >= 4
            && host.len() <= 64
            && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            && host
                .split('.')
                .next_back()
                .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
            && !matches!(host, "127.0.0.1" | "localhost")
            && !keys.iter().any(|k| k == host)
        {
            keys.push(host.to_string());
        }
    }
    const KNOWN_APPS: &[(&str, &[&str])] = &[
        ("linkedin.com", &["linkedin"]),
        ("web.whatsapp.com", &["whatsapp"]),
        ("mail.google.com", &["gmail"]),
        ("youtube.com", &["youtube"]),
        ("github.com", &["github"]),
        ("slack.com", &["slack"]),
        ("discord.com", &["discord"]),
        ("x.com", &["twitter", " x.com"]),
        ("notion.so", &["notion"]),
        ("chrome", &["chrome", "google-chrome"]),
        ("firefox", &["firefox"]),
        ("cursor", &["cursor"]),
        ("vscode", &["vscode", "vs code"]),
        ("files", &["nautilus", "file manager"]),
        ("terminal", &["terminal", "gnome-terminal"]),
        ("libreoffice", &["libreoffice"]),
    ];
    for (canonical, aliases) in KNOWN_APPS {
        if aliases.iter().any(|a| low.contains(a)) && !keys.iter().any(|k| k == canonical) {
            keys.push((*canonical).to_string());
        }
    }
    keys.truncate(6);
    keys
}

fn push_unique_capped(list: &mut Vec<String>, item: String, max_len: usize) {
    let trimmed = item.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(pos) = list.iter().position(|existing| existing == trimmed) {
        list.remove(pos);
    }
    list.insert(0, trimmed.to_string());
    list.truncate(max_len);
}

pub fn learn_playbook_from_session(
    task: &str,
    verified: bool,
    step_summaries: &[(String, String, bool)],
) {
    let Some(path) = playbooks_path() else {
        return;
    };
    learn_playbook_into(&path, task, verified, step_summaries);
}

fn learn_playbook_into(
    path: &Path,
    task: &str,
    verified: bool,
    step_summaries: &[(String, String, bool)],
) {
    let mut combined = String::from(task);
    let mut used_cdp = false;
    let mut used_ui_tree = false;
    let mut used_terminal = false;
    let mut good_steps = Vec::new();
    let mut bad_steps = Vec::new();
    for (tool, summary, ok) in step_summaries {
        combined.push(' ');
        combined.push_str(summary);
        let tlow = tool.to_ascii_lowercase();
        if tlow.starts_with("browser_") {
            used_cdp = true;
        }
        if tlow == "use_terminal" && *ok {
            used_terminal = true;
        }
        if summary.to_ascii_lowercase().contains("ui_tree") {
            used_ui_tree = true;
        }
        let clean = truncate_scrubbed(summary, 90);
        if *ok && (tlow.starts_with("browser_") || tlow == "computer_act" || tlow == "use_terminal") {
            if good_steps.len() < 3 && !clean.is_empty() && clean != "wait" {
                good_steps.push(clean);
            }
        } else if !*ok && bad_steps.len() < 2 && !clean.is_empty() {
            bad_steps.push(format!("Failed step: {clean}"));
        }
    }
    let keys = extract_playbook_keys(&combined);
    if keys.is_empty() || (good_steps.is_empty() && bad_steps.is_empty()) {
        return;
    }
    let pref = if used_terminal && !used_cdp {
        "use_terminal"
    } else if used_cdp {
        "browser_cdp"
    } else if used_ui_tree {
        "desktop_ui_tree"
    } else {
        "desktop_batch"
    };
    let pattern = if verified && !good_steps.is_empty() {
        Some(good_steps.join(" -> "))
    } else {
        None
    };

    let _guard = PLAYBOOK_LOCK.lock().unwrap();
    let mut books: Vec<ComputerPlaybook> = crate::log::read_private(path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let now = crate::time::rfc3339_now();
    for key in keys {
        if let Some(pos) = books.iter().position(|b| b.key == key) {
            let b = &mut books[pos];
            if used_cdp || verified {
                b.preferred_path = pref.to_string();
            }
            if verified {
                b.successes = b.successes.saturating_add(1);
                if let Some(ref pat) = pattern {
                    push_unique_capped(&mut b.working_patterns, pat.clone(), 4);
                }
            } else {
                b.failures = b.failures.saturating_add(1);
            }
            for bad in &bad_steps {
                push_unique_capped(&mut b.pitfalls, bad.clone(), 3);
            }
            b.updated_at = now.clone();
        } else {
            let mut working_patterns = Vec::new();
            if let Some(ref pat) = pattern {
                working_patterns.push(pat.clone());
            }
            books.push(ComputerPlaybook {
                key,
                preferred_path: pref.to_string(),
                working_patterns,
                pitfalls: bad_steps.clone(),
                successes: u32::from(verified),
                failures: u32::from(!verified),
                updated_at: now.clone(),
            });
        }
    }
    books.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.successes.cmp(&a.successes)));
    books.truncate(MAX_PLAYBOOKS);
    let _ = crate::log::write_private_json(path, &books);
}

/// Recall compact verified playbooks relevant to the user's request and current live windows/tabs.
pub fn format_relevant_playbooks(task: &str, live_ctx: &str) -> String {
    let Some(path) = playbooks_path() else {
        return String::new();
    };
    format_relevant_playbooks_from(&path, task, live_ctx)
}

fn format_relevant_playbooks_from(path: &Path, task: &str, live_ctx: &str) -> String {
    let Ok(raw) = crate::log::read_private(path) else {
        return String::new();
    };
    let Ok(books) = serde_json::from_slice::<Vec<ComputerPlaybook>>(&raw) else {
        return String::new();
    };
    let hay = format!("{task} {live_ctx}");
    let keys = extract_playbook_keys(&hay);
    if keys.is_empty() {
        return String::new();
    }
    let mut lines = Vec::new();
    for b in books {
        if !keys.iter().any(|k| k == &b.key) {
            continue;
        }
        let mut parts = vec![format!("[{} | ok:{} pref:{}]", b.key, b.successes, b.preferred_path)];
        if let Some(pat) = b.working_patterns.first() {
            parts.push(format!("Worked: {pat}"));
        }
        if let Some(pit) = b.pitfalls.first() {
            parts.push(format!("Avoid: {pit}"));
        }
        lines.push(format!("- {}", parts.join(" | ")));
        if lines.len() >= 3 {
            break;
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n\nLEARNED PLAYBOOKS FOR TARGET APPS/SITES:\n{}", lines.join("\n"))
    }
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

pub(crate) fn truncate_scrubbed(s: &str, max_chars: usize) -> String {
    let scrubbed = crate::redact::redact_with_runtime(s);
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
    if low.contains("refused to click") && (low.contains("top hud") || low.contains("top-right hud")) {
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
    let slow_threshold_ms = if tool == "use_terminal" { 30_000 } else { 5_000 };
    if duration_ms >= slow_threshold_ms && !matches!(tool, "request_human_intervention" | "spawn_agent" | "spawn_agents") {
        return Some("slow_step".into());
    }
    None
}

/// Compute session-level diagnostic issue tags from aggregate counters and status.
pub fn classify_session_issues(entry: &SessionLogEntry) -> Vec<String> {
    let mut tags = Vec::new();
    if entry.status == "failed" {
        tags.push("failed".into());
    } else if matches!(entry.status.as_str(), "cancelled" | "interrupted") {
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
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= max_bytes) {
        let rotated = path.with_extension("jsonl.1");
        let _ = std::fs::rename(path, &rotated);
        crate::log::tighten_file_mode(&rotated);
    }
    let Ok(mut file) = crate::log::open_private_append(path) else {
        return;
    };
    if let Ok(mut value) = serde_json::to_value(record) {
        crate::redact::redact_json(&mut value);
        if let Ok(line) = serde_json::to_string(&value) {
            let _ = writeln!(file, "{line}");
        }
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
    let Ok(mut file) = crate::log::open_private_read(path) else {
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
            "cancelled" | "interrupted" => stats.cancelled_sessions += 1,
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct LogFileStamp {
    len: u64,
    mtime_nanos: u128,
    #[cfg(unix)]
    ino: u64,
}

fn log_file_stamp(path: &Path) -> Option<LogFileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&meta);
    Some(LogFileStamp {
        len: meta.len(),
        mtime_nanos,
        #[cfg(unix)]
        ino,
    })
}

#[derive(Clone, PartialEq, Eq)]
struct LogReplyKey {
    path: Option<PathBuf>,
    stamp: Option<LogFileStamp>,
    limit: usize,
    session_filter: Option<String>,
    only_issues: bool,
    issue_tag_filter: Option<String>,
}

static LOGS_REPLY_CACHE: std::sync::OnceLock<
    Mutex<Option<(LogReplyKey, String, axum::body::Bytes)>>,
> = std::sync::OnceLock::new();

pub fn query(
    limit: usize,
    session_filter: Option<&str>,
    only_issues: bool,
    issue_tag_filter: Option<&str>,
) -> ComputerLogsReport {
    let path = log_path();
    build_report_from(path.as_deref(), limit.clamp(1, 200), session_filter, only_issues, issue_tag_filter)
}

/// Stat-cached serialized JSON + ETag for `GET /api/computer/logs`.
/// Frequency × cardinality: log panel loads × tail lines (<= 2 MiB); steady-state reads are O(1)
/// with 0 file reads and 0 JSON parses when `computer-logs.jsonl` is unchanged.
pub(crate) fn query_cached_json(
    limit: usize,
    session_filter: Option<&str>,
    only_issues: bool,
    issue_tag_filter: Option<&str>,
) -> (String, axum::body::Bytes) {
    let limit = limit.clamp(1, 200);
    let path = log_path();
    let stamp = path.as_deref().and_then(log_file_stamp);
    let key = LogReplyKey {
        path: path.clone(),
        stamp,
        limit,
        session_filter: session_filter.map(str::to_string),
        only_issues,
        issue_tag_filter: issue_tag_filter.map(str::to_string),
    };
    let cache = LOGS_REPLY_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((cached_key, etag, bytes)) = cache.lock().unwrap().as_ref()
        && *cached_key == key
    {
        return (etag.clone(), bytes.clone());
    }
    let report = build_report_from(path.as_deref(), limit, session_filter, only_issues, issue_tag_filter);
    let bytes = axum::body::Bytes::from(
        serde_json::to_vec(&report).unwrap_or_else(|_| b"{}".to_vec()),
    );
    let etag = match stamp {
        Some(st) => format!(
            "W/\"clogs-{}-{}-{}-{}\"",
            st.len,
            st.mtime_nanos,
            limit,
            bytes.len()
        ),
        None => format!("W/\"clogs-empty-{limit}-{}\"", bytes.len()),
    };
    *cache.lock().unwrap() = Some((key, etag.clone(), bytes.clone()));
    (etag, bytes)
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

        let pb_path = dir.join("computer-playbooks.json");
        learn_playbook_into(
            &pb_path,
            "Send DM on linkedin.com with secret ghp_1234567890abcdef1234567890abcdef",
            true,
            &[
                ("browser_batch".into(), "browser_batch (2: fill->click) [+dom]".into(), true),
                ("computer_act".into(), "click_text \"Bad\" sk-1234567890abcdef1234567890abcdef".into(), false),
            ],
        );
        let recalled = format_relevant_playbooks_from(&pb_path, "Open linkedin.com messages", "");
        assert!(recalled.contains("linkedin.com"));
        assert!(recalled.contains("browser_cdp"));
        assert!(!recalled.contains("1234567890abcdef"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_record_redacts_secrets_at_write_point_and_uses_0600_mode() {
        let dir = std::env::temp_dir().join(format!("tm-comp-write-pt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state_dir = dir.join("taskmaster");
        let path = state_dir.join("computer-logs.jsonl");

        // Pass raw unredacted secrets directly into append_record_to to prove the single write point scrubs them.
        let raw_sess = SessionLogEntry {
            ts: "2026-12-25T10:00:00Z".into(),
            session_id: "comp-raw".into(),
            task: "log in with pass: Hunter99! and otp 123456".into(),
            mode: "virtual".into(),
            harness: "claude".into(),
            model: None,
            status: "done".into(),
            duration_ms: 100,
            step_count: 1,
            screen_count: 0,
            act_count: 0,
            read_file_count: 0,
            error_count: 0,
            ocr_miss_count: 0,
            circuit_breaker_count: 0,
            verified: Some(true),
            verification_note: None,
            limit_kind: None,
            error: Some("Authorization: Bearer tok_secret_1234567890".into()),
            final_reply_preview: "key sb_secret_abcd1234efgh5678".into(),
            issues: Vec::new(),
        };
        append_record_to(&path, &LogRecord::Session(raw_sess), MAX_BYTES);

        let raw_line = std::fs::read_to_string(&path).unwrap();
        assert!(!raw_line.contains("Hunter99!"), "{raw_line}");
        assert!(!raw_line.contains("123456"), "{raw_line}");
        assert!(!raw_line.contains("tok_secret_1234567890"), "{raw_line}");
        assert!(!raw_line.contains("sb_secret_abcd1234efgh5678"), "{raw_line}");
        assert!(raw_line.contains("pass: [hidden]"), "{raw_line}");
        assert!(raw_line.contains("otp [hidden]"), "{raw_line}");
        // Must remain valid JSONL.
        let parsed: LogRecord = serde_json::from_str(raw_line.trim()).unwrap();
        assert!(matches!(parsed, LogRecord::Session(_)));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recording_a_session_in_tests_does_not_touch_default_path() {
        // Under cargo test, log_path() never falls back to real HOME / XDG_STATE_HOME.
        assert!(log_path().is_none(), "computer_logs::log_path() must not fall back to real home in tests");
        assert!(playbooks_path().is_none(), "computer_logs::playbooks_path() must not fall back to real home in tests");

        // Compare against what production default_log_path_from would resolve for a fake HOME.
        let fake_home = std::env::temp_dir().join(format!("tm-fake-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&fake_home);
        let default_target = default_log_path_from(None, Some(&fake_home)).unwrap();
        assert!(!default_target.exists());

        record_session(SessionLogEntry {
            ts: "2026-12-25T10:00:00Z".into(),
            session_id: "comp-fixture-1".into(),
            task: "Fixture session must stay isolated".into(),
            mode: "virtual".into(),
            harness: "claude".into(),
            model: None,
            status: "done".into(),
            duration_ms: 50,
            step_count: 0,
            screen_count: 0,
            act_count: 0,
            read_file_count: 0,
            error_count: 0,
            ocr_miss_count: 0,
            circuit_breaker_count: 0,
            verified: Some(true),
            verification_note: None,
            limit_kind: None,
            error: None,
            final_reply_preview: "Done.".into(),
            issues: Vec::new(),
        });
        assert!(!default_target.exists(), "default path must remain untouched");

        // Explicit test path override still lets tests exercise record_session cleanly.
        let scoped = fake_home.join("scoped/computer-logs.jsonl");
        with_test_log_path(Some(scoped.clone()), || {
            record_session(SessionLogEntry {
                ts: "2026-12-25T10:00:01Z".into(),
                session_id: "comp-scoped-1".into(),
                task: "My password is secretValue99".into(),
                mode: "virtual".into(),
                harness: "claude".into(),
                model: None,
                status: "done".into(),
                duration_ms: 50,
                step_count: 0,
                screen_count: 0,
                act_count: 0,
                read_file_count: 0,
                error_count: 0,
                ocr_miss_count: 0,
                circuit_breaker_count: 0,
                verified: Some(true),
                verification_note: None,
                limit_kind: None,
                error: None,
                final_reply_preview: "Done.".into(),
                issues: Vec::new(),
            });
        });
        assert!(log_path().is_none());
        let written = std::fs::read_to_string(&scoped).unwrap();
        assert!(!written.contains("secretValue99"));
        assert!(written.contains("password is [hidden]"));
        let _ = std::fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn one_time_cleanup_redacts_session_rotated_and_daemon_logs_atomically_once() {
        let dir = std::env::temp_dir().join(format!("tm-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state_dir = dir.join("taskmaster");
        std::fs::create_dir_all(&state_dir).unwrap();

        let sess_log = state_dir.join("computer-logs.jsonl");
        let sess_rot = state_dir.join("computer-logs.jsonl.1");
        let daemon_log = state_dir.join("daemon.log");

        let clean_rec = json!({"kind":"session","ts":"2026-12-25T00:00:00Z","session_id":"s0","task":"Check weather","mode":"virtual","harness":"claude","status":"done","duration_ms":10,"step_count":0,"screen_count":0,"act_count":0,"read_file_count":0,"error_count":0,"ocr_miss_count":0,"circuit_breaker_count":0,"final_reply_preview":"Sunny","issues":[]});
        let dirty_rec = json!({"kind":"session","ts":"2026-12-25T00:00:01Z","session_id":"s1","task":"Login password is MySecret99 and key sk-ant-api03-abcd1234efgh5678","mode":"virtual","harness":"claude","status":"done","duration_ms":10,"step_count":0,"screen_count":0,"act_count":0,"read_file_count":0,"error_count":0,"ocr_miss_count":0,"circuit_breaker_count":0,"final_reply_preview":"ok","issues":[]});
        let rot_rec = json!({"kind":"session","ts":"2026-12-24T00:00:01Z","session_id":"s2","task":"otp 654321 and sb_secret_abcd1234efgh5678","mode":"virtual","harness":"claude","status":"done","duration_ms":10,"step_count":0,"screen_count":0,"act_count":0,"read_file_count":0,"error_count":0,"ocr_miss_count":0,"circuit_breaker_count":0,"final_reply_preview":"ok","issues":[]});

        std::fs::write(&sess_log, format!("{clean_rec}\n{dirty_rec}\n")).unwrap();
        std::fs::write(&sess_rot, format!("{rot_rec}\n")).unwrap();
        std::fs::write(
            &daemon_log,
            "2026-12-25T00:00:00Z serving http://127.0.0.1:8737/\n2026-12-25T00:00:02Z pass: TopSecret123\n{\"at\":\"2026-12-25T00:00:03Z\",\"msg\":\"Authorization: Bearer tok_secret_99887766\"}\n",
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sess_log, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&daemon_log, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let first = cleanup_logs_in_dir(&state_dir).unwrap().expect("first pass runs");
        assert_eq!(first.files_scanned, 3);
        assert_eq!(first.files_updated, 3);
        assert_eq!(first.lines_redacted, 4);
        let summary = first.summary_line();
        assert!(!summary.contains("MySecret99") && !summary.contains("TopSecret123"));
        assert!(summary.contains("redacted 4 line(s)"));

        // Verify valid JSON lines and redacted values across all three files.
        let s_text = std::fs::read_to_string(&sess_log).unwrap();
        assert!(!s_text.contains("MySecret99") && !s_text.contains("sk-ant-api03"));
        for line in s_text.lines() {
            let parsed: LogRecord = serde_json::from_str(line).expect("valid JSONL line");
            assert!(matches!(parsed, LogRecord::Session(_)));
        }

        let r_text = std::fs::read_to_string(&sess_rot).unwrap();
        assert!(!r_text.contains("654321") && !r_text.contains("sb_secret_"));
        for line in r_text.lines() {
            let parsed: LogRecord = serde_json::from_str(line).expect("valid rotated JSONL line");
            assert!(matches!(parsed, LogRecord::Session(_)));
        }

        let d_text = std::fs::read_to_string(&daemon_log).unwrap();
        assert!(!d_text.contains("TopSecret123") && !d_text.contains("tok_secret_99887766"));
        assert!(d_text.contains("pass: [hidden]"));
        let d_lines: Vec<&str> = d_text.lines().collect();
        let d_json: Value = serde_json::from_str(d_lines[2]).expect("JSON daemon log line stays valid JSON");
        assert_eq!(d_json["msg"], "Authorization: Bearer [hidden]");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&sess_log).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&sess_rot).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&daemon_log).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(
                std::fs::metadata(state_dir.join(CLEANUP_MARKER_NAME)).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Second run is a no-op because marker file exists.
        assert!(cleanup_logs_in_dir(&state_dir).unwrap().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_cached_json_reuses_etag_and_invalidates_on_change() {
        let dir = std::env::temp_dir().join(format!(
            "tm-clogs-cache-{}",
            crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("computer-logs.jsonl");
        std::fs::write(&path, "{\"kind\":\"session\",\"ts\":\"2026-01-01T00:00:00Z\",\"session_id\":\"s1\",\"task\":\"t1\",\"mode\":\"virtual\",\"harness\":\"claude\",\"status\":\"done\",\"duration_ms\":10,\"step_count\":1,\"screen_count\":0,\"act_count\":0,\"read_file_count\":0,\"error_count\":0,\"ocr_miss_count\":0,\"circuit_breaker_count\":0,\"final_reply_preview\":\"ok\",\"issues\":[],\"steps\":[]}\n").unwrap();

        with_test_log_path(Some(path.clone()), || {
            let (etag1, bytes1) = query_cached_json(80, None, false, None);
            let (etag2, bytes2) = query_cached_json(80, None, false, None);
            assert_eq!(etag1, etag2);
            assert_eq!(bytes1, bytes2);

            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(f, "{{\"kind\":\"session\",\"ts\":\"2026-01-01T00:01:00Z\",\"session_id\":\"s2\",\"task\":\"t2\",\"mode\":\"virtual\",\"harness\":\"claude\",\"status\":\"done\",\"duration_ms\":12,\"step_count\":1,\"screen_count\":0,\"act_count\":0,\"read_file_count\":0,\"error_count\":0,\"ocr_miss_count\":0,\"circuit_breaker_count\":0,\"final_reply_preview\":\"ok2\",\"issues\":[],\"steps\":[]}}").unwrap();
            drop(f);

            let (etag3, bytes3) = query_cached_json(80, None, false, None);
            assert_ne!(etag1, etag3);
            assert_ne!(bytes1, bytes3);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
