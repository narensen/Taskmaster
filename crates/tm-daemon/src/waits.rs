//! Durable background waits for T3 Code threads, coding runs, and bot jobs.
//!
//! Replaces model-turn polling chains (`schedule_once` loops) with a single daemon loop that
//! watches due targets without calling any LLM while waiting, deduplicates probes per unique
//! target, persists state privately (0600), and reports outcomes exactly once across restarts.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
#[cfg(not(test))]
use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_WAITS: usize = 64;
pub const DEFAULT_DEADLINE_SECS: u64 = 24 * 3600;
pub const INITIAL_POLL_SECS: u64 = 20;
pub const MAX_POLL_SECS: u64 = 120;
pub const UNREACHABLE_NOTIFY_SECS: u64 = 15 * 60;
/// A thread that is watched says how far it is at most this often, and only when it has new words.
pub const PROGRESS_SECS: u64 = 10 * 60;
const PROGRESS: &str = "wait_progress";
const LOOP_TICK_SECS: u64 = 5;
const IDLE_TICK_SECS: u64 = 30;
const MAX_OUTCOME_CHARS: usize = 260;
/// The part of another bot's answer that starts the next job.
const MAX_ANSWER_CHARS: usize = 12_000;
const MAX_CONCURRENT_REMOTE_PROBES: usize = 8;

struct CachedWaits {
    stamp: Option<FileStamp>,
    items: Arc<Vec<WaitEntry>>,
    has_open: bool,
    /// Earliest unix timestamp when any open wait becomes due (`Some(0)` if any local-state
    /// `coding_run`/`bot_job` wait is open; `None` if no open waits exist).
    earliest_due_at: Option<u64>,
}

type WaitsCacheMap = HashMap<PathBuf, CachedWaits>;

static WAIT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static WAITS_REV: AtomicU64 = AtomicU64::new(1);
static WAITS_WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
static WAITS_CACHE: OnceLock<Mutex<WaitsCacheMap>> = OnceLock::new();

pub(crate) fn waits_wake() -> &'static tokio::sync::Notify {
    WAITS_WAKE.get_or_init(tokio::sync::Notify::new)
}

fn waits_cache() -> &'static Mutex<WaitsCacheMap> {
    WAITS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime_nanos: u128,
    #[cfg(unix)]
    ino: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct WaitsReplyKey {
    path: PathBuf,
    rev: u64,
    stamp: Option<FileStamp>,
}

static WAITS_REPLY_CACHE: OnceLock<Mutex<Option<(WaitsReplyKey, String, axum::body::Bytes)>>> =
    OnceLock::new();

fn wait_lock() -> &'static Mutex<()> {
    WAIT_LOCK.get_or_init(|| Mutex::new(()))
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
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

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
std::thread_local! {
    static TEST_WAITS_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_waits_path<R>(override_path: Option<PathBuf>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_WAITS_PATH.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_WAITS_PATH.with(|cell| cell.replace(override_path));
    let _guard = Guard(prev);
    f()
}

pub fn waits_path() -> Result<PathBuf> {
    #[cfg(test)]
    {
        if let Some(p) = TEST_WAITS_PATH.with(|cell| cell.borrow().clone()) {
            return Ok(p);
        }
        Ok(std::env::temp_dir()
            .join(format!("tm-test-state-{}", std::process::id()))
            .join("computer-waits.json"))
    }
    #[cfg(not(test))]
    {
        let home = std::env::var_os("HOME").context("HOME is not set")?;
        Ok(PathBuf::from(home)
            .join(".taskmaster")
            .join("computer-waits.json"))
    }
}

/// Durable wait record stored on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitEntry {
    pub id: String,
    pub bot_id: String,
    pub session_id: String,
    /// `"t3_thread"` | `"coding_run"` | `"bot_job"`
    pub kind: String,
    pub target_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    pub title: String,
    pub created_at: u64,
    #[serde(default)]
    pub last_checked_at: Option<u64>,
    #[serde(default)]
    pub last_state: String,
    pub deadline: u64,
    /// `"waiting"` | `"finished"` | `"failed"` | `"needs_you"` | `"expired"` | `"cancelled"` | `"unreachable"`
    pub status: String,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub link: Option<String>,
    /// Set once the final outcome has been persisted for reporting; guarantees exactly-once across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_at: Option<u64>,
    #[serde(default)]
    pub next_check_at: u64,
    #[serde(default = "default_poll_secs")]
    pub check_interval_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreachable_since: Option<u64>,
    #[serde(default)]
    pub unreachable_notified: bool,
    /// The person was already told that this one needs them. Cleared when it runs again, so each
    /// new question is reported once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// When the chat last heard how far it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_at: Option<u64>,
    /// The words it was told then.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub told: String,
    /// What the bot promised to do once it ends. Empty: the person is only told.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub then: String,
}

fn default_poll_secs() -> u64 {
    INITIAL_POLL_SECS
}

impl WaitEntry {
    pub fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "waiting" | "unreachable" | "needs_you")
    }

    pub fn to_api_item(&self) -> WaitApiItem {
        WaitApiItem {
            id: self.id.clone(),
            bot_id: self.bot_id.clone(),
            session_id: self.session_id.clone(),
            kind: self.kind.clone(),
            target_id: self.target_id.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            last_state: self.last_state.clone(),
            outcome: self.outcome.clone(),
            created_at: self.created_at,
            last_checked_at: self.last_checked_at,
            deadline: self.deadline,
            link: self.link.clone(),
            then: self.then.clone(),
        }
    }
}

/// Exact HTTP API contract for `GET /api/computer/waits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitApiItem {
    pub id: String,
    pub bot_id: String,
    pub session_id: String,
    pub kind: String,
    pub target_id: String,
    pub title: String,
    pub status: String,
    pub last_state: String,
    pub outcome: String,
    pub created_at: u64,
    pub last_checked_at: Option<u64>,
    pub deadline: u64,
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub then: String,
}

/// Parameters to register a new durable wait.
#[derive(Debug, Clone)]
pub struct NewWait {
    pub bot_id: String,
    pub session_id: String,
    pub kind: String,
    pub target_id: String,
    pub environment_id: Option<String>,
    pub title: String,
    pub link: Option<String>,
    pub deadline: Option<u64>,
    pub then: Option<String>,
}

/// Result of probing a target once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeResult {
    Running {
        state: String,
        /// The newest words of the work itself, for a line of progress.
        last_message: Option<String>,
        link: Option<String>,
    },
    Finished {
        state: String,
        last_message: Option<String>,
        link: Option<String>,
    },
    Failed {
        state: String,
        last_message: Option<String>,
        link: Option<String>,
    },
    NeedsYou {
        state: String,
        last_message: Option<String>,
        link: Option<String>,
    },
    Unreachable {
        reason: String,
    },
}

/// Deduplication key so multiple waits watching the same target share a single probe request.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetKey {
    pub kind: String,
    pub target_id: String,
    pub environment_id: Option<String>,
}

/// A report emitted by a wait tick (already persisted as reported so restarts never duplicate it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitReport {
    pub wait_id: String,
    pub bot_id: String,
    pub session_id: String,
    pub kind: String,
    pub target_id: String,
    pub title: String,
    pub status: String,
    pub notify_kind: String,
    pub message: String,
    pub short_detail: String,
    pub link: Option<String>,
    pub then: String,
}

pub fn normalize_kind(raw: &str) -> Result<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "t3_thread" | "t3" | "t3_code" | "t3code" | "thread" => Ok("t3_thread".into()),
        "code_thread" | "code" => Ok("code_thread".into()),
        "coding_run" | "coding" | "run" => Ok("coding_run".into()),
        "bot_job" | "job" | "bot" | "session" => Ok("bot_job".into()),
        other => bail!("wait kind must be `t3_thread`, `code_thread`, `coding_run`, or `bot_job` (got `{other}`)"),
    }
}

#[cfg(test)]
std::thread_local! {
    static DISK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn disk_reads_for_test() -> usize {
    DISK_READS.with(|c| c.get())
}

fn summarize_waits(items: &[WaitEntry]) -> (bool, Option<u64>) {
    let mut has_open = false;
    let mut earliest: Option<u64> = None;
    for w in items {
        if !w.is_open() {
            continue;
        }
        has_open = true;
        let due = if w.kind == "coding_run" || w.kind == "bot_job" {
            0
        } else if w.kind == "code_thread" {
            w.deadline
        } else {
            w.next_check_at.min(w.deadline)
        };
        earliest = Some(earliest.map_or(due, |cur| cur.min(due)));
    }
    (has_open, earliest)
}

fn store_cached_waits(
    path: &Path,
    mut items: Vec<WaitEntry>,
    stamp: Option<FileStamp>,
) -> Arc<Vec<WaitEntry>> {
    sort_waits(&mut items);
    let (has_open, earliest_due_at) = summarize_waits(&items);
    let arc = Arc::new(items);
    waits_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(
            path.to_path_buf(),
            CachedWaits {
                stamp,
                items: Arc::clone(&arc),
                has_open,
                earliest_due_at,
            },
        );
    arc
}

fn read_waits_from_disk(path: &Path) -> Vec<WaitEntry> {
    #[cfg(test)]
    DISK_READS.with(|c| c.set(c.get() + 1));
    crate::log::read_private(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<WaitEntry>>(&bytes).ok())
        .unwrap_or_default()
}

fn read_waits_locked(path: &Path) -> Vec<WaitEntry> {
    let Some(st) = file_stamp(path) else {
        waits_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
        return Vec::new();
    };
    if let Some(cached) = waits_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        && cached.stamp == Some(st)
    {
        return (*cached.items).clone();
    }
    let items = read_waits_from_disk(path);
    let arc = store_cached_waits(path, items, file_stamp(path));
    (*arc).clone()
}

fn write_waits_locked(path: &Path, items: &[WaitEntry]) -> Result<()> {
    crate::log::write_private_json(path, &items)?;
    WAITS_REV.fetch_add(1, Ordering::Release);
    store_cached_waits(path, items.to_vec(), file_stamp(path));
    waits_wake().notify_one();
    Ok(())
}

/// O(1) stat-cached snapshot of `path` (sorted waits, `has_open`, `earliest_due_at`).
/// Frequency × cardinality: wait-runner ticks + AFK `still_asked` polls × 1 waits file;
/// steady-state reads are 1 `stat` with 0 disk reads, 0 JSON parses, and 0 `WAIT_LOCK`.
fn cached_waits_fast(path: &Path) -> Option<(Arc<Vec<WaitEntry>>, bool, Option<u64>)> {
    let st = file_stamp(path)?;
    if let Some(cached) = waits_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        && cached.stamp == Some(st)
    {
        return Some((
            Arc::clone(&cached.items),
            cached.has_open,
            cached.earliest_due_at,
        ));
    }
    let _g = wait_lock().lock().unwrap();
    let st = file_stamp(path)?;
    if let Some(cached) = waits_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        && cached.stamp == Some(st)
    {
        return Some((
            Arc::clone(&cached.items),
            cached.has_open,
            cached.earliest_due_at,
        ));
    }
    let items = read_waits_from_disk(path);
    let arc = store_cached_waits(path, items, file_stamp(path));
    let (has_open, earliest_due_at) = summarize_waits(&arc);
    Some((arc, has_open, earliest_due_at))
}

/// O(1) stat-cached check for whether `path` contains any open wait.
/// Frequency × cardinality: wait-runner ticks × 1 waits file; avoids reading/parsing JSON when idle.
pub(crate) fn has_open_waits_fast(path: &Path) -> bool {
    cached_waits_fast(path).is_some_and(|(_, has_open, _)| has_open)
}

fn earliest_due_at_fast(path: &Path) -> Option<u64> {
    cached_waits_fast(path).and_then(|(_, _, earliest)| earliest)
}

fn sort_waits(items: &mut [WaitEntry]) {
    items.sort_by(|a, b| {
        b.is_open()
            .cmp(&a.is_open())
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.id.cmp(&a.id))
    });
}

fn trim_waits(items: &mut Vec<WaitEntry>) {
    if items.len() <= MAX_WAITS {
        return;
    }
    sort_waits(items);
    items.truncate(MAX_WAITS);
}

fn next_backoff_interval(current: u64) -> u64 {
    match current {
        0..=20 => 30,
        21..=35 => 45,
        36..=55 => 60,
        56..=85 => 90,
        _ => MAX_POLL_SECS,
    }
}

fn shorten(raw: &str, max_chars: usize) -> String {
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = one_line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The address in a link, whether it came plain or as `[title](address)`, when it is of a kind the
/// app can open.
pub(crate) fn link_target(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let url = match raw.rfind("](") {
        Some(at) if raw.starts_with('[') && raw.ends_with(')') => raw[at + 2..raw.len() - 1].trim(),
        _ => raw,
    };
    let known = ["https://", "http://", "t3://", "t3-thread://"].iter().any(|k| url.starts_with(k))
        || (url.starts_with('/') && !url.starts_with("//"));
    (known && !url.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '(' | ')')))
        .then(|| url.to_string())
}

fn format_title_with_link(title: &str, link: Option<&str>) -> String {
    let clean_title = title.replace(['\n', '\r', '[', ']'], " ").trim().to_string();
    let label = if clean_title.is_empty() {
        "Background run".to_string()
    } else {
        clean_title
    };
    if let Some(url) = link.and_then(link_target).filter(|u| !u.starts_with('/')) {
        format!("[{label}]({url})")
    } else {
        label
    }
}

fn report(w: &WaitEntry, notify_kind: &str, label: &str, text: Option<&str>) -> WaitReport {
    let (message, short_detail) = build_report_message(&w.title, w.link.as_deref(), label, text);
    WaitReport {
        wait_id: w.id.clone(),
        bot_id: w.bot_id.clone(),
        session_id: w.session_id.clone(),
        kind: w.kind.clone(),
        target_id: w.target_id.clone(),
        title: w.title.clone(),
        status: w.status.clone(),
        notify_kind: notify_kind.into(),
        message,
        short_detail,
        link: w.link.clone(),
        then: w.then.clone(),
    }
}

fn build_report_message(
    title: &str,
    link: Option<&str>,
    status_label: &str,
    last_message: Option<&str>,
) -> (String, String) {
    let linked = format_title_with_link(title, link);
    let snippet = last_message
        .map(|m| shorten(m, MAX_OUTCOME_CHARS))
        .filter(|s| !s.is_empty());
    let message = match &snippet {
        Some(text) => format!("{linked} {status_label}.\n\n{text}"),
        None => format!("{linked} {status_label}."),
    };
    let short_detail = match &snippet {
        Some(text) => format!("{status_label}: {text}"),
        None => status_label.to_string(),
    };
    (message, short_detail)
}

/// Register a new durable wait (or return an existing open wait for the same bot + target).
pub fn register_wait(req: NewWait) -> Result<WaitEntry> {
    let path = waits_path()?;
    register_wait_at(&path, req, unix_now())
}

pub fn register_wait_at(path: &Path, req: NewWait, now_unix: u64) -> Result<WaitEntry> {
    let kind = normalize_kind(&req.kind)?;
    let target_id = req.target_id.trim().to_string();
    if target_id.is_empty() {
        bail!("`target_id` is required to register a wait");
    }
    let bot_id = if req.bot_id.trim().is_empty() {
        crate::bots::DEFAULT_BOT_ID.to_string()
    } else {
        req.bot_id.trim().to_string()
    };
    let env_id = req
        .environment_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let title = {
        let t = req.title.trim();
        if t.is_empty() {
            target_id.clone()
        } else {
            shorten(t, 120)
        }
    };
    let deadline = req
        .deadline
        .filter(|&d| d > now_unix)
        .unwrap_or_else(|| now_unix.saturating_add(DEFAULT_DEADLINE_SECS));

    let link = req.link.as_deref().and_then(link_target);
    let then = req.then.as_deref().map(str::trim).unwrap_or_default().to_string();
    let _g = wait_lock().lock().unwrap();
    let mut items = read_waits_locked(path);
    if let Some(existing) = items.iter_mut().find(|w| {
        w.is_open()
            && w.bot_id == bot_id
            && w.kind == kind
            && w.target_id == target_id
            && w.environment_id == env_id
    }) {
        if title != existing.target_id {
            existing.title = title;
        }
        // The job that asked last is the one the answer is for.
        if !req.session_id.trim().is_empty() {
            existing.session_id = req.session_id.trim().to_string();
        }
        if link.is_some() {
            existing.link = link;
        }
        if !then.is_empty() {
            existing.then = then;
        }
        if deadline > existing.deadline {
            existing.deadline = deadline;
        }
        // It was answered or got more work: it is at work again, and may ask again.
        if existing.status == "needs_you" {
            existing.status = "waiting".into();
            existing.asked = false;
        }
        if existing.kind == "t3_thread" {
            existing.check_interval_secs = INITIAL_POLL_SECS;
            existing.next_check_at = now_unix.saturating_add(INITIAL_POLL_SECS);
        }
        let cloned = existing.clone();
        write_waits_locked(path, &items)?;
        return Ok(cloned);
    }

    let id = format!(
        "wait-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| format!("{now_unix}"))
    );
    let entry = WaitEntry {
        id,
        bot_id,
        session_id: req.session_id.trim().to_string(),
        kind,
        target_id,
        environment_id: env_id,
        title,
        created_at: now_unix,
        last_checked_at: None,
        last_state: "waiting".into(),
        deadline,
        status: "waiting".into(),
        outcome: String::new(),
        link,
        reported_at: None,
        next_check_at: now_unix.saturating_add(INITIAL_POLL_SECS),
        check_interval_secs: INITIAL_POLL_SECS,
        unreachable_since: None,
        unreachable_notified: false,
        asked: false,
        told_at: None,
        told: String::new(),
        then,
    };
    items.push(entry.clone());
    trim_waits(&mut items);
    write_waits_locked(path, &items)?;
    Ok(entry)
}

/// Cancel a wait by ID (marks an open wait as `"cancelled"` so it stops polling and never reports).
pub fn cancel_wait(id: &str) -> Result<Option<WaitEntry>> {
    let path = waits_path()?;
    cancel_wait_at(&path, id, unix_now())
}

pub fn cancel_wait_at(path: &Path, id: &str, now_unix: u64) -> Result<Option<WaitEntry>> {
    let target = id.trim();
    if target.is_empty() {
        return Ok(None);
    }
    let _g = wait_lock().lock().unwrap();
    let mut items = read_waits_locked(path);
    let Some(entry) = items.iter_mut().find(|w| w.id == target) else {
        return Ok(None);
    };
    if entry.is_open() {
        entry.status = "cancelled".into();
        entry.outcome = "Cancelled".into();
        entry.reported_at = Some(now_unix);
    }
    let cloned = entry.clone();
    write_waits_locked(path, &items)?;
    Ok(Some(cloned))
}

/// Cancel an open wait or remove an already-closed wait (used by `DELETE /api/computer/waits/{id}`).
pub fn delete_or_cancel_wait(id: &str) -> Result<bool> {
    let path = waits_path()?;
    delete_or_cancel_wait_at(&path, id, unix_now())
}

pub fn delete_or_cancel_wait_at(path: &Path, id: &str, now_unix: u64) -> Result<bool> {
    let target = id.trim();
    if target.is_empty() {
        return Ok(false);
    }
    let _g = wait_lock().lock().unwrap();
    let mut items = read_waits_locked(path);
    let Some(pos) = items.iter().position(|w| w.id == target) else {
        return Ok(false);
    };
    if items[pos].is_open() {
        items[pos].status = "cancelled".into();
        items[pos].outcome = "Cancelled".into();
        items[pos].reported_at = Some(now_unix);
    } else {
        items.remove(pos);
    }
    write_waits_locked(path, &items)?;
    Ok(true)
}

pub fn list_waits() -> Vec<WaitEntry> {
    let Ok(path) = waits_path() else {
        return Vec::new();
    };
    list_waits_at(&path)
}

pub fn list_waits_at(path: &Path) -> Vec<WaitEntry> {
    cached_waits_fast(path)
        .map(|(items, _, _)| (*items).clone())
        .unwrap_or_default()
}

/// Stat-cached lookup of only the open waits belonging to `session_id` (avoids cloning closed waits).
pub(crate) fn open_waits_for_session(session_id: &str) -> Vec<WaitEntry> {
    let Ok(path) = waits_path() else {
        return Vec::new();
    };
    let Some((items, has_open, _)) = cached_waits_fast(&path) else {
        return Vec::new();
    };
    if !has_open {
        return Vec::new();
    }
    items
        .iter()
        .filter(|w| w.is_open() && w.session_id == session_id)
        .cloned()
        .collect()
}

/// Serialized `{ waits }` payload with an ETag, cached by revision and file stamp.
/// Six app polls/min × at most MAX_WAITS (64) waits; steady-state reads are O(1) with a single stat check.
pub(crate) fn list_waits_cached_json() -> (String, axum::body::Bytes) {
    let Ok(path) = waits_path() else {
        let body = b"{\"waits\":[]}".to_vec();
        return ("\"wt-empty\"".into(), axum::body::Bytes::from(body));
    };
    let rev = WAITS_REV.load(Ordering::Acquire);
    let stamp = file_stamp(&path);
    let key = WaitsReplyKey {
        path: path.clone(),
        rev,
        stamp,
    };
    let cache = WAITS_REPLY_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((ref cached_key, ref etag, ref bytes)) = *cache.lock().unwrap()
        && *cached_key == key
    {
        return (etag.clone(), bytes.clone());
    }
    let waits: Vec<WaitApiItem> = list_waits_at(&path)
        .into_iter()
        .map(|w| w.to_api_item())
        .collect();
    #[derive(Serialize)]
    struct WaitsPayload<'a> {
        waits: &'a [WaitApiItem],
    }
    let bytes = axum::body::Bytes::from(
        serde_json::to_vec(&WaitsPayload { waits: &waits }).unwrap_or_else(|_| b"{\"waits\":[]}".to_vec()),
    );
    let (slen, smtime) = stamp.map(|s| (s.len, s.mtime_nanos)).unwrap_or((0, 0));
    let etag = format!("\"wt-{rev}-{slen}-{smtime}\"");
    if WAITS_REV.load(Ordering::Acquire) == rev && file_stamp(&path) == stamp {
        *cache.lock().unwrap() = Some((key, etag.clone(), bytes.clone()));
    }
    (etag, bytes)
}

/// HTTP handler for `GET /api/computer/waits`.
pub(crate) async fn api_list_waits(headers: axum::http::HeaderMap) -> crate::api::Reply {
    let (etag, bytes) = list_waits_cached_json();
    crate::api::json_bytes_reply(&headers, Some(&etag), bytes)
}

/// HTTP handler for `DELETE /api/computer/waits/{id}`.
pub(crate) async fn api_delete_wait(
    axum::extract::Path(id): axum::extract::Path<String>,
) -> crate::api::Reply {
    let _ = tokio::task::spawn_blocking(move || delete_or_cancel_wait(&id)).await;
    Ok(axum::response::IntoResponse::into_response(axum::Json(json!({ "ok": true }))))
}

/// Phase 1: Expire past-deadline waits and collect unique due targets.
fn collect_due_waits_at(path: &Path, now_unix: u64) -> Result<(Vec<TargetKey>, Vec<WaitReport>)> {
    let Some(earliest) = earliest_due_at_fast(path) else {
        return Ok((Vec::new(), Vec::new()));
    };
    if now_unix < earliest {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut reports = Vec::new();
    let _g = wait_lock().lock().unwrap();
    let mut items = read_waits_locked(path);
    let mut changed = false;
    let mut keys = BTreeMap::<TargetKey, ()>::new();
    for w in &mut items {
        if !w.is_open() {
            continue;
        }
        if now_unix >= w.deadline {
            w.status = "expired".into();
            w.last_checked_at = Some(now_unix);
            w.outcome = "Expired without finishing.".into();
            if w.reported_at.is_none() {
                w.reported_at = Some(now_unix);
                reports.push(report(w, "wait_expired", "is still not finished", Some("I stopped watching it.")));
            }
            changed = true;
            continue;
        }
        if w.kind == "code_thread" {
            // Event-driven via a single Threads::watch() subscription in code_threads::bot_tools.
            continue;
        }
        let is_local_state = w.kind == "coding_run" || w.kind == "bot_job";
        if is_local_state || now_unix >= w.next_check_at {
            keys.insert(
                TargetKey {
                    kind: w.kind.clone(),
                    target_id: w.target_id.clone(),
                    environment_id: w.environment_id.clone(),
                },
                (),
            );
        }
    }
    if changed {
        write_waits_locked(path, &items)?;
    }
    Ok((keys.into_keys().collect(), reports))
}

/// Phase 3: Apply probe results under lock and persist BEFORE returning reports.
pub(crate) fn apply_probe_results_at(
    path: &Path,
    now_unix: u64,
    probe_results: &HashMap<TargetKey, ProbeResult>,
) -> Result<Vec<WaitReport>> {
    let mut reports = Vec::new();
    if probe_results.is_empty() {
        return Ok(reports);
    }
    let _g = wait_lock().lock().unwrap();
    let mut items = read_waits_locked(path);
    let mut changed = false;
    for w in &mut items {
        if !w.is_open() {
            continue;
        }
        let key = TargetKey {
            kind: w.kind.clone(),
            target_id: w.target_id.clone(),
            environment_id: w.environment_id.clone(),
        };
        let Some(result) = probe_results.get(&key) else {
            continue;
        };
        // Given new work or an answer while this look was under way: what it saw is out of date.
        if w.kind == "t3_thread" && w.next_check_at > now_unix {
            continue;
        }
        let before = w.clone();
        w.last_checked_at = Some(now_unix);
        if !matches!(result, ProbeResult::Unreachable { .. }) {
            w.unreachable_since = None;
            w.unreachable_notified = false;
        }
        if let ProbeResult::Running { link: Some(u), .. }
        | ProbeResult::Finished { link: Some(u), .. }
        | ProbeResult::Failed { link: Some(u), .. }
        | ProbeResult::NeedsYou { link: Some(u), .. } = result
        {
            w.link = Some(u.clone());
        }
        let outcome = |said: &Option<String>, other: &str| {
            said.as_deref()
                .map(|m| shorten(m, MAX_OUTCOME_CHARS))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| other.to_string())
        };
        match result {
            ProbeResult::Running { state, last_message, .. } => {
                let state_changed = w.last_state != *state || w.status != "waiting";
                w.status = "waiting".into();
                w.last_state = state.clone();
                w.asked = false;
                w.check_interval_secs = if state_changed {
                    INITIAL_POLL_SECS
                } else {
                    next_backoff_interval(w.check_interval_secs)
                };
                w.next_check_at = now_unix.saturating_add(w.check_interval_secs);
                if w.kind == "t3_thread" {
                    // The first look only learns where it stands: those words are older than the wait.
                    let now = last_message.as_deref().map(|m| shorten(m, MAX_OUTCOME_CHARS)).unwrap_or_default();
                    if w.told_at.is_none() {
                        w.told_at = Some(now_unix);
                        w.told = now.clone();
                    } else if !now.is_empty() && now != w.told {
                        w.outcome = now.clone();
                        if w.told_at.is_some_and(|at| now_unix.saturating_sub(at) >= PROGRESS_SECS) {
                            w.told_at = Some(now_unix);
                            w.told = now.clone();
                            reports.push(report(w, PROGRESS, "is still at work", Some(&now)));
                        }
                    }
                }
            }
            ProbeResult::Finished { state, last_message, .. } => {
                w.status = "finished".into();
                w.last_state = state.clone();
                w.outcome = outcome(last_message, state);
                if w.reported_at.is_none() {
                    w.reported_at = Some(now_unix);
                    reports.push(report(w, "run_finished", "finished", last_message.as_deref()));
                }
            }
            ProbeResult::Failed { state, last_message, .. } => {
                w.status = "failed".into();
                w.last_state = state.clone();
                w.outcome = outcome(last_message, state);
                if w.reported_at.is_none() {
                    w.reported_at = Some(now_unix);
                    let label = match state.as_str() {
                        "interrupted" | "cancelled" | "stopped" | "rolled_back" => "stopped",
                        "removed" => "is gone",
                        _ => "failed",
                    };
                    reports.push(report(w, "promise_failed", label, last_message.as_deref()));
                }
            }
            // Still watched: once the person has answered, the end of it is reported too.
            ProbeResult::NeedsYou { state, last_message, .. } => {
                w.status = "needs_you".into();
                w.last_state = state.clone();
                w.outcome = outcome(last_message, "Needs your input.");
                w.check_interval_secs = next_backoff_interval(w.check_interval_secs);
                w.next_check_at = now_unix.saturating_add(w.check_interval_secs);
                if !w.asked {
                    w.asked = true;
                    reports.push(report(w, "human_needed", "needs your input", last_message.as_deref()));
                }
            }
            ProbeResult::Unreachable { reason } => {
                w.status = "unreachable".into();
                w.last_state = "unreachable".into();
                w.outcome = shorten(reason, MAX_OUTCOME_CHARS);
                let since = *w.unreachable_since.get_or_insert(now_unix);
                w.check_interval_secs = next_backoff_interval(w.check_interval_secs);
                w.next_check_at = now_unix.saturating_add(w.check_interval_secs);
                if !w.unreachable_notified
                    && now_unix.saturating_sub(since) >= UNREACHABLE_NOTIFY_SECS
                {
                    w.unreachable_notified = true;
                    reports.push(report(
                        w,
                        "wait_unreachable",
                        "can't be reached",
                        Some("I haven't been able to reach it for 15 minutes. I'm still watching and will tell you when it answers."),
                    ));
                }
            }
        }
        // Daemon state is looked at every tick; the file is written only when something
        // changed, or once a minute to keep "last checked" honest.
        let same = WaitEntry {
            last_checked_at: before.last_checked_at,
            next_check_at: before.next_check_at,
            check_interval_secs: before.check_interval_secs,
            ..w.clone()
        } == before;
        if same && before.last_checked_at.is_some_and(|at| now_unix.saturating_sub(at) < 60) && w.kind != "t3_thread" {
            *w = before;
        } else {
            changed = true;
        }
    }
    if changed {
        write_waits_locked(path, &items)?;
    }
    Ok(reports)
}

/// Evaluate all due waits at `path`, probing each unique due target at most once, persisting
/// state transitions (including `reported_at`) BEFORE returning reports so restarts never duplicate.
pub fn tick_due_waits_at<F>(
    path: &Path,
    now_unix: u64,
    mut probe: F,
) -> Result<Vec<WaitReport>>
where
    F: FnMut(&TargetKey) -> ProbeResult,
{
    let (due_keys, mut reports) = collect_due_waits_at(path, now_unix)?;
    if due_keys.is_empty() {
        return Ok(reports);
    }
    // Phase 2: Probe each unique target ONCE outside the store lock.
    let mut probe_results: HashMap<TargetKey, ProbeResult> = HashMap::with_capacity(due_keys.len());
    for key in due_keys {
        let res = probe(&key);
        probe_results.insert(key, res);
    }
    reports.extend(apply_probe_results_at(path, now_unix, &probe_results)?);
    Ok(reports)
}

/// Dispatch due waits without letting a slow remote probe (e.g. a 15 s T3 Code timeout) delay
/// local waits, other remote targets, or subsequent 5 s ticks. Deduplicates in-flight remote
/// probes per `TargetKey` so a hanging target never piles up concurrent probes.
async fn dispatch_due_waits_at<P, D>(
    path: PathBuf,
    now_unix: u64,
    in_flight: Arc<Mutex<HashSet<TargetKey>>>,
    remote_permits: Arc<tokio::sync::Semaphore>,
    probe: Arc<P>,
    deliver: Arc<D>,
) where
    P: Fn(&TargetKey) -> ProbeResult + Send + Sync + 'static,
    D: Fn(&[WaitReport], u64) + Send + Sync + 'static,
{
    let Some(earliest) = earliest_due_at_fast(&path) else {
        return;
    };
    if now_unix < earliest {
        return;
    }
    let path_c = path.clone();
    let Ok(Ok((due_keys, expired_reports))) =
        tokio::task::spawn_blocking(move || collect_due_waits_at(&path_c, now_unix)).await
    else {
        return;
    };
    if !expired_reports.is_empty() {
        deliver(&expired_reports, now_unix);
    }
    if due_keys.is_empty() {
        return;
    }
    let (local_keys, remote_keys): (Vec<TargetKey>, Vec<TargetKey>) = due_keys
        .into_iter()
        .partition(|k| k.kind == "coding_run" || k.kind == "bot_job");

    // Local-state waits are in-memory and fast: probe and deliver immediately before any remote I/O.
    if !local_keys.is_empty() {
        let path_c = path.clone();
        let probe_c = Arc::clone(&probe);
        let res = tokio::task::spawn_blocking(move || {
            let mut results = HashMap::with_capacity(local_keys.len());
            for key in local_keys {
                let r = probe_c(&key);
                results.insert(key, r);
            }
            apply_probe_results_at(&path_c, now_unix, &results)
        })
        .await;
        if let Ok(Ok(reports)) = res
            && !reports.is_empty()
        {
            deliver(&reports, now_unix);
        }
    }

    // Remote waits (t3_thread) run concurrently in independent tasks so one slow target never
    // blocks another target or the 5 s runner loop.
    for key in remote_keys {
        {
            let mut guard = in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.insert(key.clone()) {
                continue;
            }
        }
        let Ok(permit) = remote_permits.clone().try_acquire_owned() else {
            in_flight.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
            continue;
        };
        let path_c = path.clone();
        let in_flight_c = Arc::clone(&in_flight);
        let probe_c = Arc::clone(&probe);
        let deliver_c = Arc::clone(&deliver);
        tokio::spawn(async move {
            struct InFlightGuard {
                set: Arc<Mutex<HashSet<TargetKey>>>,
                key: Option<TargetKey>,
            }
            impl Drop for InFlightGuard {
                fn drop(&mut self) {
                    if let Some(k) = self.key.take() {
                        self.set.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
                    }
                }
            }
            let _permit = permit;
            let _guard = InFlightGuard {
                set: in_flight_c,
                key: Some(key.clone()),
            };
            let key_for_probe = key.clone();
            let res = tokio::task::spawn_blocking(move || {
                let result = probe_c(&key_for_probe);
                let mut map = HashMap::with_capacity(1);
                map.insert(key_for_probe, result);
                apply_probe_results_at(&path_c, now_unix, &map)
            })
            .await;
            if let Ok(Ok(reports)) = res
                && !reports.is_empty()
            {
                deliver_c(&reports, now_unix);
            }
        });
    }
}

fn probe_coding_run(app: &crate::api::App, run_id: &str) -> ProbeResult {
    for ctx in app.all_ctxs() {
        if let Ok(Some(status_val)) = ctx.records.status(run_id) {
            let state = status_val
                .get("state")
                .or_else(|| status_val.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("running")
                .to_ascii_lowercase();
            let detail = status_val
                .get("summary")
                .or_else(|| status_val.get("error"))
                .or_else(|| status_val.get("reason"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let link = Some(format!("/runs/{run_id}"));
            return match state.as_str() {
                "done" | "finished" | "completed" | "shipped" => ProbeResult::Finished {
                    state,
                    last_message: detail,
                    link,
                },
                "failed" | "error" | "stopped" | "cancelled" | "aborted" => ProbeResult::Failed {
                    state,
                    last_message: detail,
                    link,
                },
                "approval" | "waiting_approval" | "needs_approval" | "limit" | "paused" => {
                    ProbeResult::NeedsYou {
                        state,
                        last_message: detail,
                        link,
                    }
                }
                _ => ProbeResult::Running { state, last_message: None, link },
            };
        }
    }
    ProbeResult::Unreachable {
        reason: "Coding run state not found in open projects.".into(),
    }
}

fn probe_bot_job(app: &crate::api::App, session_id: &str) -> ProbeResult {
    let Some(session) = app.computer_team.get(session_id) else {
        return ProbeResult::Failed {
            state: "removed".into(),
            last_message: Some("That chat turn was deleted.".into()),
            link: None,
        };
    };
    let state = session.status.to_ascii_lowercase();
    let link = Some(format!("/?bot={}&turn={}", session.bot_id, session.id));
    match state.as_str() {
        "done" | "finished" | "completed" => ProbeResult::Finished {
            state,
            last_message: (!session.final_reply.trim().is_empty())
                .then(|| session.final_reply.clone()),
            link,
        },
        "failed" | "error" | "stopped" | "cancelled" => ProbeResult::Failed {
            state,
            last_message: session.error.clone(),
            link,
        },
        // A paused job with a time goes on by itself; one without waits for the person.
        "paused" if session.limit.as_ref().is_some_and(|l| l.retry_at_unix.is_some()) => {
            ProbeResult::Running { state, last_message: None, link }
        }
        "interrupted" => ProbeResult::NeedsYou { state, last_message: Some(session.final_reply.clone()), link },
        "needs_human" | "paused" => {
            let reason = session
                .handoff
                .as_ref()
                .map(|h| h.reason.clone())
                .or_else(|| session.limit.as_ref().map(|l| l.sentence.clone()));
            ProbeResult::NeedsYou {
                state,
                last_message: reason,
                link,
            }
        }
        _ => ProbeResult::Running { state, last_message: None, link },
    }
}

/// A report as the bot needs it: with the thread's id and the tool that comes next.
fn for_the_bot(report: &WaitReport) -> String {
    let (id, said) = (&report.target_id, &report.message);
    match (report.kind.as_str(), report.status.as_str()) {
        ("t3_thread", "needs_you") => format!("{said}\n\nThis is T3 Code thread `{id}`. `t3_code_read` shows its questions and choices; answer with `t3_code_answer`."),
        ("t3_thread", "finished" | "failed") => format!("{said}\n\nThis is T3 Code thread `{id}`. `t3_code_read` shows the whole answer; `t3_code_send` goes on in it."),
        ("code_thread", "needs_you") => format!("{said}\n\nThis is Code thread `{id}`. `code_read` shows its questions and choices; answer with `code_answer`."),
        ("code_thread", "finished" | "failed") => format!("{said}\n\nThis is Code thread `{id}`. `code_read` shows the whole answer; `code_send` goes on in it."),
        _ => said.clone(),
    }
}

/// What a tool that gives work to a coding thread says about its `then`.
pub(crate) const THEN: &str = "What YOU do once this work is done, as complete instructions for yourself: check the result, send the next part to the same thread, start what comes after. Required whenever anything of the person's request is left after this piece. Left out, the person gets the result and you do nothing more.";

/// The words that start the job after a wait. `whole` is the other bot's full answer.
fn next_step(report: &WaitReport, whole: Option<&str>, open_goal: bool) -> String {
    let mut task = for_the_bot(report);
    if let Some(answer) = whole.map(str::trim).filter(|a| !a.is_empty()) {
        task = format!("{} has ended ({}). Its whole answer:\n\n{}", report.title, report.status, answer.chars().take(MAX_ANSWER_CHARS).collect::<String>());
    }
    task.push_str("\n\nThis is what you were waiting for.");
    if !report.then.is_empty() {
        task.push_str(&format!(" You promised the person to do this now, so do it, all of it:\n{}", report.then));
        if report.status == "failed" {
            task.push_str("\n\nWhat you waited for did not succeed. If the step makes no sense without it, tell the person what went wrong instead.");
        }
    }
    if open_goal {
        task.push_str("\n\nThe goal from before is still open: look at the result, and go on until all of it is done.");
    }
    task
}

pub(crate) fn deliver_report(app: &crate::api::App, report: &WaitReport, now_unix: u64) {
    if report.notify_kind == PROGRESS {
        // A quiet line in the chat. No sound for it, and no word into a job that is still going.
        if app.computer_team.get(&report.session_id).is_none_or(|s| s.status != "running") {
            app.computer_team.post_bot_message(Some(&report.bot_id), crate::computer_team::Origin::promise(report.title.clone()), report.message.clone(), now_unix);
        }
        return;
    }
    // A bot that asked another bot gets the whole answer, with a card that leads to the other chat.
    let ended = matches!(report.status.as_str(), "finished" | "failed");
    // The work it was asked for is still going: the answer belongs there, not beside it.
    if report.kind == "bot_job" && ended && app.computer_team.tell_running_job(&report.session_id, &report.target_id) {
        return;
    }
    if report.kind != "bot_job" && app.computer_team.tell_waiting_job(&report.session_id, &for_the_bot(report)) {
        // The bot may be able to answer it. If not, only the person can, so they hear of it too.
        if report.status == "needs_you" {
            let route = format!("/?bot={}&turn={}", report.bot_id, report.session_id);
            crate::notify::notify_once(Some(&app.project()), &report.notify_kind, &report.title, &report.short_detail, Some(&route), true);
        }
        return;
    }
    // The bot promised to do something with it, or the job had to end with its goal open and this is
    // what it was missing.
    let open_goal = ended && app.computer_team.goal_left_open(&report.session_id, &report.bot_id);
    if open_goal || (ended && !report.then.is_empty()) {
        let bot = crate::bots::BotStore::global().resolve_or_default(Some(&report.bot_id));
        let whole = (report.kind == "bot_job").then(|| app.computer_team.get(&report.target_id)).flatten().map(|s| s.final_reply);
        let task = next_step(report, whole.as_deref(), open_goal);
        let started = app.computer_team.start_for_bot_from(
            crate::computer_team::Origin::promise(report.title.clone()).while_away(open_goal),
            task,
            crate::computer_team::resolve_default_harness(&app.project(), Some(bot.harness.as_str()).filter(|h| !h.trim().is_empty())),
            Some(bot.model.clone()).filter(|m| !m.trim().is_empty()),
            Some(report.session_id.clone()),
            Vec::new(),
            app.project(),
            app.live(),
            app.records(),
            0,
            Some(bot.id),
        );
        match started {
            Ok(_) => return,
            Err(err) => crate::log::note(&format!("waits: could not go on with {}: {err:#}", report.session_id)),
        }
    }
    // Of a coding thread the person reads the whole answer, under the name the thread has now.
    let told = (report.kind == "code_thread" && report.status == "finished")
        .then(|| app.code.as_ref().and_then(|code| crate::code_threads::bot_tools::whole_answer(code, &report.target_id)))
        .flatten()
        .map_or_else(|| report.message.clone(), |(title, answer)| format!("{} is done.\n\n{answer}", format_title_with_link(&title, report.link.as_deref())));
    let posted = (report.kind == "bot_job" && ended)
        .then(|| app.computer_team.post_peer_reply(&report.bot_id, &report.session_id, &report.target_id, now_unix))
        .flatten()
        .unwrap_or_else(|| {
            app.computer_team.post_bot_message(
                Some(&report.bot_id),
                crate::computer_team::Origin::promise(report.title.clone()),
                told,
                now_unix,
            )
        });
    let route = format!("/?bot={}&turn={}", report.bot_id, posted.id);
    let project = app.project();
    crate::notify::notify_once(
        Some(&project),
        &report.notify_kind,
        &report.title,
        &report.short_detail,
        Some(&route),
        true,
    );
}

/// Spawn the single daemon wait loop.
/// Frequency × cardinality: 2 ticks/min (30 s, or immediate wake on write) when 0 waits are open;
/// 12 ticks/min (5 s) × at most MAX_WAITS (64) waits when open waits exist, deduplicated to at most
/// 1 probe per unique due target.
pub(crate) fn spawn_runner(app: Weak<crate::api::App>) {
    crate::code_threads::bot_tools::spawn_watcher(app.clone());
    tokio::spawn(async move {
        let in_flight: Arc<Mutex<HashSet<TargetKey>>> = Arc::new(Mutex::new(HashSet::new()));
        let remote_permits = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_REMOTE_PROBES));
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(4)) => {}
            _ = waits_wake().notified() => {}
        }
        loop {
            let Some(app) = app.upgrade() else { return };
            let mut has_open = false;
            if let Ok(path) = waits_path() {
                has_open = has_open_waits_fast(&path);
                if has_open {
                    let now_unix = unix_now();
                    let app_probe = Arc::clone(&app);
                    let app_deliver = Arc::clone(&app);
                    dispatch_due_waits_at(
                        path.clone(),
                        now_unix,
                        Arc::clone(&in_flight),
                        Arc::clone(&remote_permits),
                        Arc::new(move |key: &TargetKey| match key.kind.as_str() {
                            "coding_run" => probe_coding_run(&app_probe, &key.target_id),
                            "bot_job" => probe_bot_job(&app_probe, &key.target_id),
                            "t3_thread" => crate::t3_code::probe_thread(
                                &key.target_id,
                                key.environment_id.as_deref(),
                            ),
                            _ => ProbeResult::Unreachable {
                                reason: format!("Unknown wait kind `{}`", key.kind),
                            },
                        }),
                        Arc::new(move |reports: &[WaitReport], ts: u64| {
                            for report in reports {
                                deliver_report(&app_deliver, report, ts);
                            }
                        }),
                    )
                    .await;
                    has_open = has_open_waits_fast(&path);
                }
            }
            drop(app);
            if has_open {
                // Not woken by a save: each look saves the file, and the loop would never rest.
                tokio::time::sleep(Duration::from_secs(LOOP_TICK_SECS)).await;
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(IDLE_TICK_SECS)) => {}
                    _ = waits_wake().notified() => {}
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn temp_waits_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tm-waits-test-{tag}-{}.json",
            crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into())
        ))
    }

    #[test]
    fn exactly_once_report_across_restart() {
        let path = temp_waits_file("once");
        let w = register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "comp-1".into(),
                kind: "t3_thread".into(),
                target_id: "th-123".into(),
                environment_id: None,
                title: "Fix build".into(),
                link: Some("t3://thread/th-123".into()),
                deadline: None,
                then: None,
            },
            1_000,
        )
        .unwrap();
        assert_eq!(w.status, "waiting");

        // First tick after 20s: target finishes -> 1 report emitted and persisted.
        let reports1 = tick_due_waits_at(&path, 1_025, |_| ProbeResult::Finished {
            state: "completed".into(),
            last_message: Some("All 42 tests passed.".into()),
            link: Some("t3://thread/th-123".into()),
        })
        .unwrap();
        assert_eq!(reports1.len(), 1);
        assert_eq!(reports1[0].status, "finished");
        assert!(reports1[0].message.contains("[Fix build](t3://thread/th-123)"));
        assert!(reports1[0].message.contains("All 42 tests passed."));

        // Simulate daemon restart: reload from disk and tick again -> 0 reports!
        let reloaded = list_waits_at(&path);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].status, "finished");
        assert!(reloaded[0].reported_at.is_some());

        let reports2 = tick_due_waits_at(&path, 1_100, |_| {
            panic!("closed wait must not be probed again after restart")
        })
        .unwrap();
        assert!(reports2.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn what_was_promised_for_the_end_is_kept_and_started() {
        let path = temp_waits_file("then");
        let ask = |then: Option<&str>| NewWait {
            bot_id: "chad".into(),
            session_id: "comp-1".into(),
            kind: "bot_job".into(),
            target_id: "comp-code".into(),
            environment_id: None,
            title: "Code Man's run".into(),
            link: None,
            deadline: None,
            then: then.map(str::to_string),
        };
        register_wait_at(&path, ask(Some("Paste the results into the Duet chat.")), 1_000).unwrap();
        // Watching the same job again without a next step does not drop the promise.
        register_wait_at(&path, ask(None), 1_010).unwrap();
        let reports = tick_due_waits_at(&path, 1_030, |_| ProbeResult::Finished { state: "done".into(), last_message: Some("short".into()), link: None }).unwrap();
        assert_eq!(reports.len(), 1);
        let long = format!("MRR 0.77 {}", "row ".repeat(200));
        let task = next_step(&reports[0], Some(&long), false);
        assert!(task.contains(long.trim()), "the whole answer, not the short line");
        assert!(task.contains("Paste the results into the Duet chat."));
        assert!(!task.contains("did not succeed") && !task.contains("goal from before"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unreachable_then_recovered() {
        let path = temp_waits_file("unreach");
        register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "comp-2".into(),
                kind: "t3_thread".into(),
                target_id: "th-unreach".into(),
                environment_id: None,
                title: "Deploy check".into(),
                link: None,
                deadline: None,
                then: None,
            },
            10_000,
        )
        .unwrap();

        // First unreachable probe at t+20s: stays open, status "unreachable", NO report yet.
        let r1 = tick_due_waits_at(&path, 10_020, |_| ProbeResult::Unreachable {
            reason: "connection refused".into(),
        })
        .unwrap();
        assert!(r1.is_empty());
        let state1 = list_waits_at(&path);
        assert_eq!(state1[0].status, "unreachable");
        assert!(state1[0].is_open());

        // After 15 minutes unreachable (t+925s): tells person ONCE, wait stays open.
        let r2 = tick_due_waits_at(&path, 10_925, |_| ProbeResult::Unreachable {
            reason: "connection refused".into(),
        })
        .unwrap();
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].status, "unreachable");

        // Another unreachable tick later: does NOT notify again.
        let r3 = tick_due_waits_at(&path, 11_200, |_| ProbeResult::Unreachable {
            reason: "connection refused".into(),
        })
        .unwrap();
        assert!(r3.is_empty());

        // Target recovers and finishes: transitions to "finished" and reports once!
        let r4 = tick_due_waits_at(&path, 11_500, |_| ProbeResult::Finished {
            state: "completed".into(),
            last_message: Some("Deploy succeeded.".into()),
            link: Some("t3://thread/th-unreach".into()),
        })
        .unwrap();
        assert_eq!(r4.len(), 1);
        assert_eq!(r4[0].status, "finished");
        assert!(r4[0].message.contains("Deploy succeeded."));

        let final_state = list_waits_at(&path);
        assert_eq!(final_state[0].status, "finished");
        assert!(!final_state[0].is_open());
        let _ = std::fs::remove_file(&path);
    }

    fn job_wait(path: &Path, now: u64) {
        register_wait_at(
            path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "comp-1".into(),
                kind: "bot_job".into(),
                target_id: "comp-9".into(),
                environment_id: None,
                title: "Book dinner".into(),
                link: Some("[Book dinner](/?bot=muse&turn=comp-9)".into()),
                deadline: None,
                then: None,
            },
            now,
        )
        .unwrap();
    }

    #[test]
    fn a_question_is_reported_once_and_the_end_is_still_reported() {
        let path = temp_waits_file("asks");
        job_wait(&path, 1_000);
        let asks = |_: &TargetKey| ProbeResult::NeedsYou { state: "needs_human".into(), last_message: Some("Which table?".into()), link: None };
        let runs = |_: &TargetKey| ProbeResult::Running { state: "running".into(), last_message: None, link: None };
        let kinds = |r: Vec<WaitReport>| r.into_iter().map(|r| r.status).collect::<Vec<_>>();
        assert_eq!(kinds(tick_due_waits_at(&path, 1_005, asks).unwrap()), ["needs_you"]);
        assert!(tick_due_waits_at(&path, 1_010, asks).unwrap().is_empty());
        assert!(list_waits_at(&path)[0].is_open());
        assert!(tick_due_waits_at(&path, 1_015, runs).unwrap().is_empty());
        assert_eq!(kinds(tick_due_waits_at(&path, 1_020, asks).unwrap()), ["needs_you"], "a second question is told too");
        let done = |_: &TargetKey| ProbeResult::Finished { state: "done".into(), last_message: Some("Booked.".into()), link: None };
        assert_eq!(kinds(tick_due_waits_at(&path, 1_025, done).unwrap()), ["finished"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn watching_a_running_job_does_not_rewrite_the_file_every_tick() {
        let path = temp_waits_file("quiet");
        job_wait(&path, 1_000);
        let runs = |_: &TargetKey| ProbeResult::Running { state: "running".into(), last_message: None, link: None };
        tick_due_waits_at(&path, 1_005, runs).unwrap();
        for at in (1_010..1_060).step_by(5) {
            tick_due_waits_at(&path, at, runs).unwrap();
            assert_eq!(list_waits_at(&path)[0].last_checked_at, Some(1_005));
        }
        tick_due_waits_at(&path, 1_070, runs).unwrap();
        assert_eq!(list_waits_at(&path)[0].last_checked_at, Some(1_070));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn links_come_plain_or_as_markdown_and_unknown_kinds_are_dropped() {
        assert_eq!(link_target("[Fix [it]](t3-thread://local/th-1)").as_deref(), Some("t3-thread://local/th-1"));
        assert_eq!(link_target(" https://app.t3.codes/threads/1 ").as_deref(), Some("https://app.t3.codes/threads/1"));
        assert_eq!(link_target("/?bot=muse&turn=comp-9").as_deref(), Some("/?bot=muse&turn=comp-9"));
        for bad in ["javascript:alert(1)", "[x](javascript:alert)", "//evil.example", "file:///etc/passwd", ""] {
            assert_eq!(link_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn two_waits_sharing_one_target_make_one_request() {
        let path = temp_waits_file("dedup");
        register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "comp-a".into(),
                kind: "t3_thread".into(),
                target_id: "th-shared".into(),
                environment_id: None,
                title: "Shared thread".into(),
                link: None,
                deadline: None,
                then: None,
            },
            5_000,
        )
        .unwrap();
        register_wait_at(
            &path,
            NewWait {
                bot_id: "muse".into(),
                session_id: "comp-b".into(),
                kind: "t3_thread".into(),
                target_id: "th-shared".into(),
                environment_id: None,
                title: "Shared thread".into(),
                link: None,
                deadline: None,
                then: None,
            },
            5_001,
        )
        .unwrap();

        let calls = AtomicUsize::new(0);
        let reports = tick_due_waits_at(&path, 5_030, |key| {
            assert_eq!(key.target_id, "th-shared");
            calls.fetch_add(1, Ordering::SeqCst);
            ProbeResult::Finished {
                state: "completed".into(),
                last_message: Some("Done".into()),
                link: None,
            }
        })
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "two waits on the same target must share one probe");
        assert_eq!(reports.len(), 2, "both waiting bots should receive their report");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wait_expires_at_deadline_and_orders_open_first_newest_first() {
        let path = temp_waits_file("order");
        let w_old = register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "s1".into(),
                kind: "t3_thread".into(),
                target_id: "t1".into(),
                environment_id: None,
                title: "Old open".into(),
                link: None,
                deadline: Some(1_050),
                then: None,
            },
            1_000,
        )
        .unwrap();
        let w_new = register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "s2".into(),
                kind: "t3_thread".into(),
                target_id: "t2".into(),
                environment_id: None,
                title: "New open".into(),
                link: None,
                deadline: Some(5_000),
                then: None,
            },
            1_010,
        )
        .unwrap();

        // Expire w_old at t=1060
        let reports = tick_due_waits_at(&path, 1_060, |_| ProbeResult::Running {
            last_message: None,
            state: "running".into(),
            link: None,
        })
        .unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].wait_id, w_old.id);
        assert_eq!(reports[0].status, "expired");

        let ordered = list_waits_at(&path);
        assert_eq!(ordered[0].id, w_new.id, "open wait must come before expired wait");
        assert_eq!(ordered[1].id, w_old.id);
        assert_eq!(ordered[1].status, "expired");

        // Verify exact API payload contract & ETag
        with_test_waits_path(Some(path.clone()), || {
            let (etag1, bytes1) = list_waits_cached_json();
            // The revision is shared by every test in the process, so another one may write in between.
            assert!((0..50).any(|_| list_waits_cached_json().0 == list_waits_cached_json().0));
            let parsed: Value = serde_json::from_slice(&bytes1).unwrap();
            let arr = parsed["waits"].as_array().unwrap();
            assert_eq!(arr.len(), 2);
            for key in [
                "id",
                "bot_id",
                "session_id",
                "kind",
                "target_id",
                "title",
                "status",
                "last_state",
                "outcome",
                "created_at",
                "last_checked_at",
                "deadline",
                "link",
            ] {
                assert!(arr[0].get(key).is_some(), "missing key `{key}` in API contract");
            }
            assert!(delete_or_cancel_wait(&w_new.id).unwrap());
            let (etag3, _) = list_waits_cached_json();
            assert_ne!(etag1, etag3);
        });
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn has_open_waits_fast_tracks_open_and_closed_waits() {
        let path = temp_waits_file("open-fast");
        let _ = std::fs::remove_file(&path);
        assert!(!has_open_waits_fast(&path));

        let w = register_wait_at(
            &path,
            NewWait {
                bot_id: "bot-a".into(),
                session_id: "sess-1".into(),
                kind: "bot_job".into(),
                target_id: "sess-1".into(),
                environment_id: None,
                title: "Check build".into(),
                link: None,
                deadline: None,
                then: None,
            },
            1_700_000_000,
        )
        .unwrap();
        assert!(has_open_waits_fast(&path));

        with_test_waits_path(Some(path.clone()), || {
            assert!(delete_or_cancel_wait(&w.id).unwrap());
        });
        assert!(!has_open_waits_fast(&path));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_look_that_began_before_the_answer_does_not_count() {
        let path = std::env::temp_dir().join(format!("tm-waits-late-{}.json", crate::secret::random_hex(4).unwrap()));
        let wait = || NewWait {
            bot_id: "taskmaster-pa".into(), session_id: "s".into(), kind: "t3_thread".into(), target_id: "th".into(),
            environment_id: None, title: "Boss".into(), link: None, deadline: None, then: None,
        };
        register_wait_at(&path, wait(), 1_000).unwrap();
        // The bot answers while the look at 1030 is still under way.
        let late = tick_due_waits_at(&path, 1_030, |_| {
            register_wait_at(&path, wait(), 1_031).unwrap();
            ProbeResult::NeedsYou { state: "waiting".into(), last_message: None, link: None }
        }).unwrap();
        assert!(late.is_empty());
        assert_eq!(list_waits_at(&path)[0].status, "waiting");
        let done = tick_due_waits_at(&path, 1_060, |_| ProbeResult::Finished { state: "completed".into(), last_message: None, link: None }).unwrap();
        assert_eq!(done.len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn measure_waits_idle_polling_and_list_cost() {
        for total in [1usize, 10, 50] {
            let path = temp_waits_file(&format!("perf-{total}"));
            let mut items = Vec::with_capacity(total);
            // 1 open t3_thread wait at steady-state 120s backoff, due at t=1120
            items.push(WaitEntry {
                id: "wait-open".into(),
                bot_id: "chad".into(),
                session_id: "sess-afk".into(),
                kind: "t3_thread".into(),
                target_id: "th-open".into(),
                environment_id: None,
                title: "Open T3 Code thread".into(),
                created_at: 1_000,
                last_checked_at: Some(1_000),
                last_state: "running".into(),
                deadline: 100_000,
                status: "waiting".into(),
                outcome: String::new(),
                link: Some("https://app.t3.codes/threads/th-open".into()),
                reported_at: None,
                next_check_at: 1_120,
                check_interval_secs: MAX_POLL_SECS,
                unreachable_since: None,
                unreachable_notified: false,
                asked: false,
                told_at: None,
                told: String::new(),
                then: String::new(),
            });
            for i in 1..total {
                items.push(WaitEntry {
                    id: format!("wait-closed-{i}"),
                    bot_id: "chad".into(),
                    session_id: format!("sess-{i}"),
                    kind: "t3_thread".into(),
                    target_id: format!("th-{i}"),
                    environment_id: None,
                    title: format!("Closed thread {i} with a typical descriptive title"),
                    created_at: 500 + i as u64,
                    last_checked_at: Some(600 + i as u64),
                    last_state: "completed".into(),
                    deadline: 90_000,
                    status: "finished".into(),
                    outcome: "All tests passed and changes committed cleanly.".into(),
                    link: Some(format!("https://app.t3.codes/threads/th-{i}")),
                    reported_at: Some(600 + i as u64),
                    next_check_at: 600 + i as u64,
                    check_interval_secs: MAX_POLL_SECS,
                    unreachable_since: None,
                    unreachable_notified: false,
                    asked: false,
                    told_at: None,
                    told: String::new(),
                    then: String::new(),
                });
            }
            {
                let _g = wait_lock().lock().unwrap();
                write_waits_locked(&path, &items).unwrap();
            }
            let file_bytes = std::fs::metadata(&path).unwrap().len();

            // Simulate 1 hour of 5s ticks (720 ticks) where open wait is at 120s backoff (30 probes)
            let reads_before = disk_reads_for_test();
            let t0 = std::time::Instant::now();
            let mut probes = 0usize;
            for tick in 0..720u64 {
                let now = 1_005 + tick * 5;
                let _ = tick_due_waits_at(&path, now, |_| {
                    probes += 1;
                    ProbeResult::Running { state: "running".into(), last_message: None, link: None }
                })
                .unwrap();
            }
            let tick_ms = t0.elapsed().as_secs_f64() * 1e3;
            let tick_reads = disk_reads_for_test() - reads_before;

            // Simulate 1 hour of AFK still_asked polling (2400 calls/hr before, 1200 after)
            let reads_before_list = disk_reads_for_test();
            let t1 = std::time::Instant::now();
            for _ in 0..2400 {
                let _ = list_waits_at(&path);
            }
            let list_ms = t1.elapsed().as_secs_f64() * 1e3;
            let list_reads = disk_reads_for_test() - reads_before_list;

            eprintln!(
                "N={total:2} ({file_bytes:5} B) | 720 ticks: {tick_ms:6.2} ms, {tick_reads:4} disk_reads, {probes:2} probes | 2400 list_waits: {list_ms:6.2} ms, {list_reads:4} disk_reads"
            );
            assert_eq!(probes, 30, "all 30 due probes over 1h must still run");
            assert_eq!(tick_reads, 0, "cached ticks must not re-read unchanged waits file from disk");
            assert_eq!(list_reads, 0, "cached list_waits must not re-read unchanged waits file from disk");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[tokio::test]
    async fn slow_remote_probe_does_not_delay_fast_wait_or_double_probe() {
        let path = temp_waits_file("concurrent-probe");
        register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "s-slow".into(),
                kind: "t3_thread".into(),
                target_id: "th-hang".into(),
                environment_id: None,
                title: "Hanging T3 thread".into(),
                link: None,
                deadline: None,
                then: None,
            },
            1_000,
        )
        .unwrap();
        register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "s-fast-t3".into(),
                kind: "t3_thread".into(),
                target_id: "th-fast".into(),
                environment_id: None,
                title: "Fast T3 thread".into(),
                link: None,
                deadline: None,
                then: None,
            },
            1_000,
        )
        .unwrap();
        register_wait_at(
            &path,
            NewWait {
                bot_id: "chad".into(),
                session_id: "s-local".into(),
                kind: "bot_job".into(),
                target_id: "job-fast".into(),
                environment_id: None,
                title: "Fast bot job".into(),
                link: None,
                deadline: None,
                then: None,
            },
            1_000,
        )
        .unwrap();

        let in_flight: Arc<Mutex<HashSet<TargetKey>>> = Arc::new(Mutex::new(HashSet::new()));
        let permits = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_REMOTE_PROBES));
        let slow_calls = Arc::new(AtomicUsize::new(0));
        let delivered: Arc<Mutex<Vec<(String, Duration)>>> = Arc::new(Mutex::new(Vec::new()));
        let started = std::time::Instant::now();

        let slow_calls_c = Arc::clone(&slow_calls);
        let probe = Arc::new(move |key: &TargetKey| match key.target_id.as_str() {
            "th-hang" => {
                slow_calls_c.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(300));
                ProbeResult::Finished {
                    state: "completed".into(),
                    last_message: Some("Slow finished".into()),
                    link: None,
                }
            }
            "th-fast" | "job-fast" => ProbeResult::Finished {
                state: "completed".into(),
                last_message: Some("Fast finished".into()),
                link: None,
            },
            other => panic!("unexpected target {other}"),
        });

        let delivered_c = Arc::clone(&delivered);
        let deliver = Arc::new(move |reports: &[WaitReport], _ts: u64| {
            let elapsed = started.elapsed();
            let mut guard = delivered_c.lock().unwrap();
            for r in reports {
                guard.push((r.target_id.clone(), elapsed));
            }
        });

        // Tick 1: all 3 targets are due at t=1030.
        dispatch_due_waits_at(
            path.clone(),
            1_030,
            Arc::clone(&in_flight),
            Arc::clone(&permits),
            Arc::clone(&probe),
            Arc::clone(&deliver),
        )
        .await;

        // Wait briefly for the fast remote probe task to complete, well before the 300ms slow probe.
        tokio::time::sleep(Duration::from_millis(40)).await;
        {
            let got = delivered.lock().unwrap();
            assert!(
                got.iter().any(|(id, t)| id == "job-fast" && *t < Duration::from_millis(150)),
                "fast local wait must not be delayed by slow remote probe: {got:?}"
            );
            assert!(
                got.iter().any(|(id, t)| id == "th-fast" && *t < Duration::from_millis(150)),
                "fast remote wait must not be delayed by slow remote probe: {got:?}"
            );
        }

        // Tick 2 while `th-hang` is still in flight: must NOT start a second probe for `th-hang`.
        dispatch_due_waits_at(
            path.clone(),
            1_035,
            Arc::clone(&in_flight),
            Arc::clone(&permits),
            Arc::clone(&probe),
            Arc::clone(&deliver),
        )
        .await;
        assert_eq!(
            slow_calls.load(Ordering::SeqCst),
            1,
            "in-flight slow target must not be probed again on the next tick"
        );

        // Wait for the slow probe to finish; its report must never be dropped.
        tokio::time::sleep(Duration::from_millis(350)).await;
        let got = delivered.lock().unwrap();
        assert!(
            got.iter().any(|(id, _)| id == "th-hang"),
            "slow target report must still be delivered: {got:?}"
        );
        assert_eq!(got.len(), 3);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_watched_thread_tells_how_far_it_is_and_never_the_same_twice() {
        let dir = std::env::temp_dir().join(format!("tm-waits-progress-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("w.json");
        let req = NewWait { bot_id: "t3".into(), session_id: "s".into(), kind: "t3_thread".into(), target_id: "th".into(), environment_id: None, title: "Boss".into(), link: None, deadline: None, then: None };
        register_wait_at(&path, req, 1_000).unwrap();
        let look = |now: u64, said: &str| {
            let said = said.to_string();
            tick_due_waits_at(&path, now, |_| ProbeResult::Running { state: "running".into(), last_message: Some(said.clone()), link: None }).unwrap()
        };
        assert!(look(1_100, "Old words").is_empty(), "words from before the wait are no news");
        assert!(look(1_300, "Tests run").is_empty(), "not more than one line in ten minutes");
        assert_eq!(list_waits_at(&path)[0].outcome, "Tests run", "the strip above the chat has it at once");
        let told = look(1_800, "Tests pass");
        assert_eq!((told.len(), told[0].notify_kind.as_str()), (1, PROGRESS));
        assert!(told[0].message.contains("Tests pass"));
        assert!(look(4_000, "Tests pass").is_empty());
        assert!(list_waits_at(&path)[0].is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
