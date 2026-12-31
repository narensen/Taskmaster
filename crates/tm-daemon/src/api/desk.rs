//! The parts of the API the web control surface uses beside runs: the agent transcript,
//! notes, the run's terminal, diffs, opening a file in an editor on this machine, a file
//! preview, completions, and the GitHub CLI.
//!
//! ```text
//! GET  /api/runs/{id}/agents      ?after=<n> -> {next, entries}: text, thoughts, tool calls, commands
//! GET  /api/runs/{id}/notes       notes queued for the run's agents
//! POST /api/runs/{id}/notes       {to, text}: the master reads it before any worker, reviewer or verifier
//! POST /api/runs/{id}/notes/{note}  {text} changes a note not yet delivered; {} removes it
//! POST /api/runs/{id}/terminal    {command}: run it in the project as the daemon's user
//! GET  /api/runs/{id}/diff        ?scope=run|page&page=<id>
//! POST /api/runs/{id}/pr          push the run's branch and open a draft pull request
//! GET  /api/runs/{id}/preview     the run's live preview: whether the project has a dev server, and its url
//! POST /api/runs/{id}/preview     start the run's dev server (once; it listens on this machine only)
//! POST /api/runs/{id}/preview/stop
//! GET  /api/approvals             ?run=<id> risky tool calls waiting for a person
//! POST /api/approvals/{id}/{approve|deny}   answer one
//! GET  /api/settings              where this daemon keeps things, the roles the person chose,
//!                                 and what this machine can run at once (`machine.max_parallel`)
//! POST /api/settings              {approvals?: always|risky|never, approval_timeout_secs?, editor?,
//!                                 roles?: {role: harness | ""}, models?, checker?, code_mode?, telemetry?}
//! GET  /api/settings/export       the settings file, with tokens removed
//! POST /api/settings/import       {settings: {...}} replace the saved choices
//! POST /api/settings/reset        forget role, editor, approval, checker, code mode and telemetry choices
//! GET  /api/logs                  the daemon log: path and the last lines
//! GET  /api/editors               the editors this machine can launch, and the default
//! POST /api/open                  {path, line?, column?, editor?, reveal?}
//! POST /api/paths                 {paths: [..]} -> {paths: {raw: full path or null}}
//! GET  /api/file                  ?path=<p> a file's text, for a read-only preview
//! GET  /api/files                 files git knows in the project
//! GET  /api/grep                  ?q=<text> lines in the project's files that contain it
//! GET  /api/gh                    whether gh is installed and signed in, and as whom
//! GET  /api/gh/pr/{number}        one pull request of the project's repository
//! ```
//!
//! A path is relative to the project, or starts with `~/` for this machine's home, or is
//! absolute. Only files under the project or the home directory are opened, previewed or
//! reported as real.

use tm_harness::paths::RealPath as _;
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response, sse::{Event as SseEvent, KeepAlive, Sse}};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tm_core::{RunPhase, valid_key};

use super::{ApiError, App, Reply, accepted, fail, ok};

const PERSON: &str = "person";
/// How long a command typed into the terminal may run.
const TERMINAL_TIMEOUT: Duration = Duration::from_secs(300);
const KEEP: usize = 64 * 1024;
const PREVIEW_LIMIT: u64 = 512 * 1024;

/// The longest path or command-line value the API accepts.
const MAX_PATH: usize = 4096;

/// Files a preview never shows, wherever they are: keys, credentials, environment files
/// and git's own directory (whose config can hold a token in a remote's address).
pub fn sensitive(path: &Path) -> bool {
    const DIRS: &[&str] = &[".ssh", ".aws", ".gnupg", ".kube", ".docker", ".git", ".password-store", ".azure"];
    const NAMES: &[&str] = &[
        ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".pgpass", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials",
        "credentials.json", "secrets.env", "taskmaster-credentials.tgz",
    ];
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    if parts.iter().any(|part| DIRS.contains(&part.as_str())) {
        return true;
    }
    // GitHub CLI's own login.
    if parts.windows(2).any(|pair| pair[0] == ".config" && pair[1] == "gh") {
        return true;
    }
    let Some(name) = parts.last() else { return false };
    if NAMES.contains(&name.as_str()) || [".pem", ".key", ".p12", ".pfx", ".keystore", ".kdbx"].iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    let template = [".example", ".sample", ".template", ".dist"].iter().any(|ext| name.ends_with(ext));
    (name == ".env" || name.starts_with(".env.") || name.ends_with(".env")) && !template
}

/// Hide a password or token in an address (`https://user:secret@host/..`) in text that is
/// about to be shown, as git and gh print the remote they could not reach.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(i) => {
                out.push_str("***@");
                rest = &tail[i + 1..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The file `raw` names, if it is a real file this daemon may show. A line suffix is
/// the caller's to strip. A path inside one of the project's run worktrees means the same
/// file in the project; while the run still has its worktree, a file that is not in the
/// project yet is found there.
pub fn resolve(project: &Path, raw: &str) -> Option<PathBuf> {
    resolve_with(project, raw, false)
}

/// Resolve a file or directory target for `POST /api/open`. When `run` is given and `raw`
/// is empty or `.`, opens the run's active worktree if present, else the project root.
pub fn resolve_open_target(project: &Path, raw: &str, run: Option<&str>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if let Some(run_id) = run.filter(|id| valid_key(id))
        && (trimmed.is_empty() || trimmed == ".")
    {
        let tree = crate::git::worktree_dir(project, run_id, "tree");
        if tree.is_dir()
            && let Ok(full) = tree.real_path()
        {
            return Some(full);
        }
        return project.real_path().ok().filter(|p| p.is_dir());
    }
    resolve_with(project, raw, true)
}

fn resolve_with(project: &Path, raw: &str, allow_dir: bool) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_PATH || raw.contains('\0') {
        return None;
    }
    let path = if let Some(rest) = raw.strip_prefix("~/") {
        home()?.join(rest)
    } else if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        project.join(raw.strip_prefix("./").unwrap_or(raw))
    };
    // `..` is resolved by the filesystem below, so a path cannot leave by it.
    let lexical = normalize(&path);
    if let Some((tree, inner)) = crate::git::in_worktree(project, &lexical) {
        let valid = |p: &Path| p.is_file() || (allow_dir && p.is_dir());
        let in_project = project
            .join(&inner)
            .real_path()
            .ok()
            .filter(|full| valid(full) && full.starts_with(project));
        let in_tree = || {
            let tree_root = tree.real_path().unwrap_or(tree.clone());
            tree.join(&inner)
                .real_path()
                .ok()
                .filter(|full| valid(full) && full.starts_with(&tree_root))
        };
        return in_project.or_else(in_tree);
    }
    let full = path.real_path().ok()?;
    if !(full.is_file() || (allow_dir && full.is_dir())) {
        return None;
    }
    let allowed = full.starts_with(project) || home().and_then(|h| h.real_path().ok()).is_some_and(|h| full.starts_with(h));
    allowed.then_some(full)
}

/// `.` and `..` folded away without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The project-relative form of a file `resolve` found, or its full path when it is outside the project.
pub fn relative(project: &Path, full: &Path) -> String {
    if let Ok(rest) = full.strip_prefix(project) {
        return rest.display().to_string();
    }
    if let Some((_, inner)) = crate::git::in_worktree(project, full) {
        return inner.display().to_string();
    }
    full.display().to_string()
}

// Agents and notes.

/// Output bodies larger than this leave the wire as `{id, bytes}` and load on demand (P5).
pub const LARGE_BODY_BYTES: usize = 2048;
/// Settled `thought` bodies longer than this are preview-compacted on wire (`#48506` pattern).
pub const THOUGHT_PREVIEW_BYTES: usize = 360;
const THOUGHT_PREVIEW_CHARS: usize = 200;
/// Target byte budget for `?window=recent` cold-open responses (never splits a call).
const RECENT_WINDOW_BYTES: usize = 900 * 1024;
/// Throttle interval for per-row live command output SSE frames.
const CMD_OUTPUT_THROTTLE: Duration = Duration::from_millis(100);

fn json_etag_reply(headers: &HeaderMap, value: Value) -> Result<Response, ApiError> {
    let bytes = serde_json::to_vec(&value).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let etag = format!("W/\"{hex}\"");
    let cache_ctrl = "private, no-cache";
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && inm.split(',').map(str::trim).any(|tag| tag == etag || tag == "*")
    {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag), (header::CACHE_CONTROL, cache_ctrl.to_string())]).into_response());
    }
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_ctrl.to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// Replace oversized `output`/`tool_diff` bodies (> 2 KiB) with a stub and preview-compact
/// long `thought` entries (> 360 B -> <= 200-char headline), pointing to
/// `GET /api/runs/{id}/agents/{index}` for on-demand hydration.
pub fn stub_large_output(entry: &Value, index: usize) -> Value {
    let kind = entry["kind"].as_str();
    if kind == Some("thought") {
        let raw = entry["text"].as_str().unwrap_or("");
        if raw.len() <= THOUGHT_PREVIEW_BYTES {
            return entry.clone();
        }
        let head: String = raw.chars().take(THOUGHT_PREVIEW_CHARS).collect();
        let preview = format!("{}…", head.trim_end());
        let mut out = entry.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.insert("text".into(), json!(preview));
            obj.insert("text_bytes".into(), json!(raw.len()));
            obj.insert("bytes".into(), json!(raw.len()));
            obj.insert("body_omitted".into(), json!(true));
            obj.insert("body_index".into(), json!(index));
        }
        return out;
    }
    if !matches!(kind, Some("output" | "tool_diff")) {
        return entry.clone();
    }
    let text_len = entry["text"].as_str().map(str::len).unwrap_or(0);
    let diff_len = entry["diff"].as_str().map(str::len).unwrap_or(0);
    if text_len <= LARGE_BODY_BYTES && diff_len <= LARGE_BODY_BYTES {
        return entry.clone();
    }
    let mut out = entry.clone();
    if let Some(obj) = out.as_object_mut() {
        if text_len > LARGE_BODY_BYTES {
            obj.remove("text");
            obj.insert("text_bytes".into(), json!(text_len));
        }
        if diff_len > LARGE_BODY_BYTES {
            obj.remove("diff");
            obj.insert("diff_bytes".into(), json!(diff_len));
        }
        obj.insert("bytes".into(), json!(text_len + diff_len));
        obj.insert("body_omitted".into(), json!(true));
        obj.insert("body_index".into(), json!(index));
    }
    out
}

fn call_key(entry: &Value) -> Option<String> {
    let id = entry["agent"]["id"].as_str()?;
    let call = entry["agent"]["call"].as_u64()?;
    if id.is_empty() || id == "runtime" || id == "person" {
        return None;
    }
    Some(format!("{id}#{call}"))
}

/// Cheap byte-length estimate of a stubbed transcript entry without cloning or serializing it.
fn approx_stubbed_entry_bytes(entry: &Value) -> usize {
    let Some(obj) = entry.as_object() else {
        return 64;
    };
    let kind = obj.get("kind").and_then(Value::as_str);
    let mut bytes = 2usize;
    for (k, v) in obj {
        bytes += k.len() + 4;
        if kind == Some("thought") && k == "text" {
            let len = v.as_str().map(str::len).unwrap_or(0);
            bytes += if len > THOUGHT_PREVIEW_BYTES { THOUGHT_PREVIEW_CHARS + 64 } else { len + 2 };
            continue;
        }
        if matches!(kind, Some("output" | "tool_diff")) && (k == "text" || k == "diff") {
            let len = v.as_str().map(str::len).unwrap_or(0);
            bytes += if len > LARGE_BODY_BYTES { 64 } else { len + 2 };
            continue;
        }
        bytes += approx_json_value_bytes(v);
    }
    bytes + 2
}

fn approx_json_value_bytes(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 12,
        Value::String(s) => s.len() + 2,
        Value::Array(arr) => 2 + arr.iter().map(|x| approx_json_value_bytes(x) + 1).sum::<usize>(),
        Value::Object(map) => {
            2 + map
                .iter()
                .map(|(k, x)| k.len() + 4 + approx_json_value_bytes(x))
                .sum::<usize>()
        }
    }
}

fn summarize_older_calls(entries: &[Value], before: usize) -> Vec<Value> {
    struct Acc {
        agent: Value,
        call: u64,
        start_index: usize,
        end_index: usize,
        entries: usize,
        ok: Option<bool>,
        seconds: Option<f64>,
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, Acc> = HashMap::new();
    for (idx, entry) in entries.iter().enumerate().take(before) {
        let Some(key) = call_key(entry) else { continue };
        let call_num = entry["agent"]["call"].as_u64().unwrap_or(0);
        let acc = by_key.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            Acc {
                agent: entry["agent"].clone(),
                call: call_num,
                start_index: idx,
                end_index: idx,
                entries: 0,
                ok: None,
                seconds: None,
            }
        });
        // Prefer the fuller tag from the call's `start` entry when present.
        if entry["kind"] == "start" {
            acc.agent = entry["agent"].clone();
        }
        acc.end_index = idx;
        acc.entries += 1;
        if entry["kind"] == "end" {
            acc.ok = entry["ok"].as_bool();
            acc.seconds = entry["seconds"].as_f64();
        }
    }
    order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .map(|a| {
            json!({
                "agent": a.agent,
                "call": a.call,
                "start_index": a.start_index,
                "end_index": a.end_index,
                "entries": a.entries,
                "ok": a.ok,
                "seconds": a.seconds,
            })
        })
        .collect()
}

/// Choose a start index within `0..end` whose stubbed entries fit in `budget` bytes without
/// ever splitting an agent call across the boundary.
fn bounded_window_start(entries: &[Value], end: usize, budget: usize) -> usize {
    if end == 0 {
        return 0;
    }
    // Map each call to its earliest entry index so including any entry of a call pulls in its start.
    let mut call_first: HashMap<String, usize> = HashMap::new();
    for (i, e) in entries.iter().enumerate().take(end) {
        if let Some(k) = call_key(e) {
            call_first.entry(k).or_insert(i);
        }
    }
    let mut used = 0usize;
    let mut start = end;
    let mut i = end;
    while i > 0 {
        i -= 1;
        let group_start = call_key(&entries[i])
            .and_then(|k| call_first.get(&k).copied())
            .unwrap_or(i)
            .min(i);
        // Compute the byte cost of pulling in `[group_start..=i]` together without cloning or serializing.
        let mut chunk_bytes = 0usize;
        for raw in entries.iter().take(i + 1).skip(group_start) {
            chunk_bytes += approx_stubbed_entry_bytes(raw);
        }
        if used > 0 && used + chunk_bytes > budget {
            break;
        }
        used += chunk_bytes;
        start = group_start;
        i = group_start;
        if used >= budget {
            break;
        }
    }
    start
}

pub async fn agents_cached(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let val = agents_value(&app, &id, &query)?;
    json_etag_reply(&headers, val)
}

fn agents_value(app: &Arc<App>, id: &str, query: &HashMap<String, String>) -> Result<Value, ApiError> {
    app.known(id)?;
    let window = query.get("window").map(String::as_str);
    let before = query.get("before").and_then(|n| n.parse::<usize>().ok());

    if window == Some("recent") || before.is_some() {
        let (next, all) = app.live().read(id, 0);
        let end = before.map(|b| b.min(all.len())).unwrap_or(all.len());
        let budget = query
            .get("bytes")
            .and_then(|n| n.parse::<usize>().ok())
            .map(|b| b.clamp(16 * 1024, RECENT_WINDOW_BYTES))
            .unwrap_or(RECENT_WINDOW_BYTES);
        let start = bounded_window_start(&all, end, budget);
        let older_calls = if start > 0 {
            summarize_older_calls(&all, start)
        } else {
            Vec::new()
        };
        let slice: Vec<Value> = all
            .iter()
            .enumerate()
            .take(end)
            .skip(start)
            .map(|(idx, e)| stub_large_output(e, idx))
            .collect();
        return Ok(json!({
            "next": next,
            "window_start": start,
            "window_end": end,
            "has_older": start > 0,
            "older_calls": older_calls,
            "entries": slice,
        }));
    }

    let after = query.get("after").and_then(|n| n.parse().ok()).unwrap_or(0);
    let stub = query.get("stub").map(String::as_str) == Some("1");
    let (next, entries) = app.live().read(id, after);
    let entries = if stub {
        entries
            .iter()
            .enumerate()
            .map(|(offset, e)| stub_large_output(e, after + offset))
            .collect()
    } else {
        entries
    };
    Ok(json!({ "next": next, "entries": entries }))
}

/// On-demand full body of a single transcript entry (`GET /api/runs/{id}/agents/{index}`, P5).
pub async fn agent_entry(
    State(app): State<Arc<App>>,
    UrlPath((id, index)): UrlPath<(String, usize)>,
) -> Reply {
    app.known(&id)?;
    let Some(entry) = app.live().read_at(&id, index) else {
        return Err(fail(StatusCode::NOT_FOUND, "transcript entry not found"));
    };
    ok(json!({
        "index": index,
        "text": entry.get("text").cloned().unwrap_or(Value::Null),
        "diff": entry.get("diff").cloned().unwrap_or(Value::Null),
        "entry": entry,
    }))
}

/// Per-row throttled SSE stream for a running command's live output (P5).
/// Sends at most one frame every 100 ms; appends up to 16 KiB, then switches to tail replace.
pub async fn command_output_stream(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    app.known(&id)?;
    let tool_id = query
        .get("tool_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "missing tool_id"))?;
    let ctx = app.ctx();
    let rx = ctx.live.subscribe_command_output(&id, &tool_id);
    struct StateFeed {
        ctx: Arc<crate::api::ProjectCtx>,
        run: String,
        tool_id: String,
        rx: tokio::sync::watch::Receiver<u64>,
        sent_offset: usize,
        sent_seq: u64,
        done: bool,
    }
    let state = StateFeed {
        ctx,
        run: id,
        tool_id,
        rx,
        sent_offset: 0,
        sent_seq: 0,
        done: false,
    };
    let stream = stream::unfold(state, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            if let Some((seq, frame)) = st.ctx.live.command_output_frame(&st.run, &st.tool_id, st.sent_offset, st.sent_seq) {
                st.sent_seq = seq;
                st.sent_offset = match &frame {
                    crate::live::CommandOutputFrame::Append { next_offset, .. }
                    | crate::live::CommandOutputFrame::Replace { next_offset, .. } => *next_offset,
                };
                let data = serde_json::to_string(&frame).unwrap_or_default();
                tokio::time::sleep(CMD_OUTPUT_THROTTLE).await;
                return Some((Ok(SseEvent::default().event("output").data(data)), st));
            }
            if !st.ctx.active.lock().unwrap().contains_key(&st.run) {
                st.done = true;
                return Some((Ok(SseEvent::default().event("done").data("{}")), st));
            }
            tokio::select! {
                changed = st.rx.changed() => {
                    if changed.is_err() {
                        st.done = true;
                        return Some((Ok(SseEvent::default().event("done").data("{}")), st));
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

pub async fn notes(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(json!({ "notes": app.live().notes(&id) }))
}

#[derive(Deserialize)]
pub struct NoteBody {
    to: String,
    text: String,
    /// On a finished run: `agent`, `code` or `auto` for the turn this note starts.
    #[serde(default)]
    mode: Option<String>,
    /// Queue until the active run settles instead of steering the running master (A1).
    #[serde(default)]
    queued: bool,
    /// Structured feedback attachments (diff, terminal, preview, subagent).
    #[serde(default)]
    context: Vec<tm_core::FeedbackContext>,
    /// Client-generated idempotency key so retries never deliver the same feedback twice.
    #[serde(default)]
    client_id: Option<String>,
}

pub fn valid_recipient(to: &str) -> bool {
    matches!(to, "master" | "workers" | "reviewer" | "verifier") || to.strip_prefix("page:").or_else(|| to.strip_prefix("unit:")).is_some_and(valid_key)
}

pub async fn add_note(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<NoteBody>) -> Reply {
    app.known(&id)?;
    if !valid_recipient(&body.to) {
        return Err(fail(StatusCode::BAD_REQUEST, "a note goes to master, workers, page:<id>, reviewer or verifier"));
    }
    if body.text.trim().is_empty() && body.context.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "a note needs text or attached context"));
    }
    let mode = body.mode.as_deref().map(str::trim).filter(|m| !m.is_empty());
    if let Some(mode) = mode
        && crate::RunMode::parse(mode).is_none()
    {
        return Err(fail(StatusCode::BAD_REQUEST, format!("unknown mode `{mode}`: use `auto`, `code` or `agent`")));
    }
    let (note, created) = app.live().add_note_with_context(
        &id,
        &body.to,
        body.text.trim(),
        mode,
        body.queued,
        body.context,
        body.client_id.as_deref(),
    )?;
    if created {
        app.live().notify_events(&id);
        if !body.queued {
            app.wake_for_note(&id)?;
        }
    }
    ok(json!(note))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct BatchCommentItem {
    file: String,
    line: u32,
    text: String,
    to: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct BatchNoteItem {
    to: String,
    text: String,
    #[serde(default)]
    context: Vec<tm_core::FeedbackContext>,
    #[serde(default)]
    client_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct BatchNotesBody {
    /// Optional pre-grouped notes (`{ to, text, context?, client_id? }`).
    notes: Vec<BatchNoteItem>,
    /// Optional diff line comments (`{ file, line, text, to? }`) automatically grouped by owning worker.
    comments: Vec<BatchCommentItem>,
    mode: Option<String>,
    queued: bool,
    #[serde(default)]
    client_id: Option<String>,
}

/// O3: Batched diff review — groups comments by owning worker (one note per worker carrying every
/// line anchor) and wakes the run once so all comments become a single turn.
pub async fn add_notes_batch(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<BatchNotesBody>,
) -> Reply {
    let run = app.known(&id)?;
    let mode = body.mode.as_deref().map(str::trim).filter(|m| !m.is_empty());
    if let Some(mode) = mode
        && crate::RunMode::parse(mode).is_none()
    {
        return Err(fail(StatusCode::BAD_REQUEST, format!("unknown mode `{mode}`: use `auto`, `code` or `agent`")));
    }

    let mut to_send: Vec<(String, String, Vec<tm_core::FeedbackContext>, Option<String>)> = Vec::new();
    for (idx, item) in body.notes.into_iter().enumerate() {
        let to = item.to.trim();
        let text = item.text.trim();
        if !valid_recipient(to) {
            return Err(fail(StatusCode::BAD_REQUEST, format!("invalid note recipient `{to}`")));
        }
        if !text.is_empty() || !item.context.is_empty() {
            let cid = item.client_id.or_else(|| {
                body.client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|base| format!("{base}:n{idx}"))
            });
            to_send.push((to.to_string(), text.to_string(), item.context, cid));
        }
    }

    if !body.comments.is_empty() {
        let mut grouped: std::collections::BTreeMap<String, (Vec<String>, Vec<tm_core::FeedbackContext>)> =
            std::collections::BTreeMap::new();
        for c in body.comments {
            let text = c.text.trim();
            if text.is_empty() {
                continue;
            }
            let target = c
                .to
                .as_deref()
                .map(str::trim)
                .filter(|t| valid_recipient(t))
                .map(str::to_string)
                .unwrap_or_else(|| owner_for_file(&run, c.file.trim()));
            let anchor = if c.file.trim().is_empty() {
                text.to_string()
            } else if c.line > 0 {
                format!("- {}:{} — {}", c.file.trim(), c.line, text)
            } else {
                format!("- {} — {}", c.file.trim(), text)
            };
            let entry = grouped.entry(target.clone()).or_default();
            entry.0.push(anchor);
            if !c.file.trim().is_empty() {
                entry.1.push(tm_core::FeedbackContext::Diff {
                    path: c.file.trim().to_string(),
                    repo_id: None,
                    repo_name: None,
                    revision: None,
                    side: Some("new".into()),
                    start_line: (c.line > 0).then_some(c.line),
                    end_line: (c.line > 0).then_some(c.line),
                    excerpt: None,
                    note: Some(text.to_string()),
                    owner: Some(target),
                });
            }
        }
        for (idx, (target, (lines, ctx))) in grouped.into_iter().enumerate() {
            let combined = format!("Review comments ({}):\n{}", lines.len(), lines.join("\n"));
            let cid = body
                .client_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|base| format!("{base}:c{idx}:{target}"));
            to_send.push((target, combined, ctx, cid));
        }
    }

    if to_send.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "batch requires at least one note or comment"));
    }

    let mut created = Vec::with_capacity(to_send.len());
    let mut any_new = false;
    for (to, text, context, client_id) in to_send {
        let (note, is_new) = app.live().add_note_with_context(
            &id,
            &to,
            &text,
            mode,
            body.queued,
            context,
            client_id.as_deref(),
        )?;
        any_new |= is_new;
        created.push(note);
    }
    if any_new {
        app.live().notify_events(&id);
        if !body.queued {
            app.wake_for_note(&id)?;
        }
    }
    ok(json!({ "count": created.len(), "notes": created, "deduplicated": !any_new }))
}

fn is_single_direct_agent_plan(plan: &tm_core::Plan) -> bool {
    plan.pages.len() == 1
        && (plan.pages[0].id == "agent" || plan.pages[0].id.starts_with("agent-"))
}

fn owners_for_file(run: &tm_core::Run, file: &str) -> Vec<String> {
    let mut owners = Vec::new();
    let Some(plan) = &run.plan else {
        return owners;
    };
    if is_single_direct_agent_plan(plan) {
        return vec!["master".to_string()];
    }
    for page in &plan.pages {
        if let Ok(glob) = globset::Glob::new(&page.owned_glob)
            && glob.compile_matcher().is_match(file)
        {
            let id = plan.agent_id(page, None);
            if !owners.contains(&id) {
                owners.push(id);
            }
        }
    }
    if owners.is_empty() {
        for page in &plan.pages {
            let prefix = page.owned_glob.split('*').next().unwrap_or("").trim_end_matches('/');
            if !prefix.is_empty() && file.starts_with(prefix) {
                let id = plan.agent_id(page, None);
                if !owners.contains(&id) {
                    owners.push(id);
                }
            }
        }
    }
    owners
}

fn owners_for_route(run: &tm_core::Run, route: &str) -> Vec<String> {
    let mut owners = Vec::new();
    let Some(plan) = &run.plan else {
        return owners;
    };
    if is_single_direct_agent_plan(plan) {
        return vec!["master".to_string()];
    }
    let target = route.split(['?', '#']).next().unwrap_or(route).trim();
    let norm = if target.len() > 1 {
        target.trim_end_matches('/')
    } else {
        target
    };
    for page in &plan.pages {
        let page_route = page.route.trim();
        let page_norm = if page_route.len() > 1 {
            page_route.trim_end_matches('/')
        } else {
            page_route
        };
        if !page_norm.is_empty() && page_norm == norm {
            let id = plan.agent_id(page, None);
            if !owners.contains(&id) {
                owners.push(id);
            }
        }
    }
    owners
}

fn owner_for_file(run: &tm_core::Run, file: &str) -> String {
    owners_for_file(run, file)
        .into_iter()
        .next()
        .unwrap_or_else(|| "master".to_string())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct FeedbackCheckBody {
    context: Vec<tm_core::FeedbackContext>,
}

fn current_run_revision(
    project: &Path,
    run_id: &str,
    meta: Option<&crate::store::Meta>,
    status: Option<&Value>,
) -> Option<String> {
    let tree = crate::git::worktree_dir(project, run_id, "tree");
    if tree.is_dir()
        && let Ok(head) = crate::git::head(&tree)
        && !head.trim().is_empty()
    {
        return Some(head.trim().to_string());
    }
    if let Some(branch) = meta.and_then(|m| m.branch.as_deref())
        && let Ok(rev) = crate::git::git(project, &["rev-parse", branch])
        && !rev.trim().is_empty()
    {
        return Some(rev.trim().to_string());
    }
    if let Some(head) = status
        .and_then(|s| s["merged_head"].as_str().or_else(|| s["merge_commit"].as_str()))
        .filter(|s| !s.trim().is_empty())
    {
        return Some(head.trim().to_string());
    }
    crate::git::head(project).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn check_diff_anchor_staleness(
    project: &Path,
    run_id: &str,
    path: &str,
    revision: Option<&str>,
    end_line: Option<u32>,
    current_rev: Option<&str>,
) -> (bool, Option<String>) {
    if let (Some(rev), Some(cur)) = (
        revision.map(str::trim).filter(|s| !s.is_empty()),
        current_rev.map(str::trim).filter(|s| !s.is_empty()),
    ) && !cur.starts_with(rev)
        && !rev.starts_with(cur)
    {
        let short_rev: String = rev.chars().take(8).collect();
        let short_cur: String = cur.chars().take(8).collect();
        return (
            true,
            Some(format!(
                "Captured at revision {short_rev}, but the run is now at {short_cur}. Re-check line numbers before sending."
            )),
        );
    }
    if !path.trim().is_empty() && !path.contains("..") {
        let tree = crate::git::worktree_dir(project, run_id, "tree");
        let candidate = if tree.is_dir() { tree.join(path) } else { project.join(path) };
        if let Ok(content) = std::fs::read_to_string(&candidate) {
            if let Some(end) = end_line {
                let line_count = content.lines().count() as u32;
                if end > line_count && line_count > 0 {
                    return (
                        true,
                        Some(format!(
                            "`{path}` now has {line_count} lines, so line {end} may no longer match."
                        )),
                    );
                }
            }
        } else if end_line.is_some() {
            return (
                true,
                Some(format!("`{path}` is not present in the active tree; the anchor may be stale.")),
            );
        }
    }
    (false, None)
}

/// `POST /api/runs/{id}/feedback/check`: resolve owning worker(s), ambiguity, and anchor staleness
/// for every attached feedback item before sending.
pub async fn check_feedback(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<FeedbackCheckBody>,
) -> Reply {
    let run = app.known(&id)?;
    let project = app.project();
    let meta = app.records().meta(&id).ok().flatten();
    let status = app.records().status(&id).ok().flatten();
    let current_rev = current_run_revision(&project, &id, meta.as_ref(), status.as_ref());

    let available_workers: Vec<String> = run
        .plan
        .as_ref()
        .map(|plan| {
            let mut ids: Vec<String> = plan.pages.iter().map(|p| plan.agent_id(p, None)).collect();
            ids.insert(0, "master".to_string());
            ids
        })
        .unwrap_or_else(|| vec!["master".to_string()]);

    let mut items = Vec::with_capacity(body.context.len());
    for (index, item) in body.context.iter().enumerate() {
        let (owners, explicit_owner, stale, stale_reason) = match item {
            tm_core::FeedbackContext::Diff {
                path,
                revision,
                end_line,
                owner,
                ..
            } => {
                let owners = owners_for_file(&run, path.trim());
                let (stale, stale_reason) = check_diff_anchor_staleness(
                    &project,
                    &id,
                    path.trim(),
                    revision.as_deref(),
                    *end_line,
                    current_rev.as_deref(),
                );
                (owners, owner.clone(), stale, stale_reason)
            }
            tm_core::FeedbackContext::Preview {
                route,
                source_file,
                owner,
                ..
            } => {
                let mut owners = source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|f| owners_for_file(&run, f))
                    .unwrap_or_default();
                if owners.is_empty() {
                    owners = owners_for_route(&run, route);
                }
                (owners, owner.clone(), false, None)
            }
            tm_core::FeedbackContext::Terminal { worker_id, .. } => {
                let owners = worker_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|w| valid_recipient(w))
                    .map(|w| vec![w.to_string()])
                    .unwrap_or_default();
                (owners, None, false, None)
            }
            tm_core::FeedbackContext::Subagent { .. } => (vec!["master".to_string()], None, false, None),
        };

        let valid_override = explicit_owner
            .as_deref()
            .map(str::trim)
            .filter(|o| valid_recipient(o))
            .map(str::to_string);

        let ambiguous = owners.len() > 1 && valid_override.is_none();
        let resolved_owner = if let Some(ov) = valid_override {
            Some(ov)
        } else if owners.len() == 1 {
            Some(owners[0].clone())
        } else if owners.is_empty() {
            Some("master".to_string())
        } else {
            None
        };

        let all_owners = if owners.is_empty() {
            vec!["master".to_string()]
        } else {
            owners
        };

        items.push(json!({
            "index": index,
            "owner": resolved_owner,
            "owners": all_owners,
            "ambiguous": ambiguous,
            "stale": stale,
            "stale_reason": stale_reason,
            "current_revision": current_rev,
        }));
    }

    ok(json!({
        "current_revision": current_rev,
        "available_workers": available_workers,
        "items": items,
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct EditNote {
    text: Option<String>,
    queued: Option<bool>,
    #[serde(default)]
    context: Option<Vec<tm_core::FeedbackContext>>,
}

pub async fn edit_note(
    State(app): State<Arc<App>>,
    UrlPath((id, note)): UrlPath<(String, String)>,
    body: Option<Json<EditNote>>,
) -> Reply {
    app.known(&id)?;
    let (text, queued, context) = match body {
        Some(Json(b)) => (b.text.filter(|t| !t.trim().is_empty()), b.queued, b.context),
        None => (None, None, None),
    };
    if app.live().edit_note_with_context(&id, &note, text.as_deref(), queued, context)? {
        app.live().notify_events(&id);
        if queued == Some(false) {
            app.wake_for_note(&id)?;
        }
        ok(json!({ "notes": app.live().notes(&id) }))
    } else {
        Err(fail(StatusCode::CONFLICT, "that note was delivered or does not exist"))
    }
}

/// Promote a queued follow-up note so the running turn reads it immediately as an active steer.
pub async fn promote_note(
    State(app): State<Arc<App>>,
    UrlPath((id, note)): UrlPath<(String, String)>,
) -> Reply {
    app.known(&id)?;
    if app.live().edit_note_full(&id, &note, None, Some(false))? {
        app.live().notify_events(&id);
        app.wake_for_note(&id)?;
        ok(json!({ "ok": true, "notes": app.live().notes(&id) }))
    } else {
        Err(fail(StatusCode::CONFLICT, "that note was delivered or does not exist"))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ReorderNoteBody {
    before_id: Option<String>,
}

pub async fn reorder_note(
    State(app): State<Arc<App>>,
    UrlPath((id, note)): UrlPath<(String, String)>,
    body: Option<Json<ReorderNoteBody>>,
) -> Reply {
    app.known(&id)?;
    let before = body.and_then(|Json(b)| b.before_id).filter(|s| !s.trim().is_empty());
    if app.live().reorder_note(&id, &note, before.as_deref())? {
        app.live().notify_events(&id);
        ok(json!({ "ok": true, "notes": app.live().notes(&id) }))
    } else {
        Err(fail(StatusCode::CONFLICT, "that note was delivered or does not exist"))
    }
}

pub async fn get_swarm(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(json!(crate::swarm::load_board(&app.project(), &id)))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct SwarmActionBody {
    action: String,
    title: Option<String>,
    author: Option<String>,
    message: Option<String>,
    worker: Option<String>,
    name: Option<String>,
    brief: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    workspace: Option<String>,
    n: Option<usize>,
    tasks: Vec<String>,
}

pub async fn post_swarm(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<SwarmActionBody>,
) -> Reply {
    app.known(&id)?;
    let action = body.action.trim().to_ascii_lowercase();
    let project = app.project();
    match action.as_str() {
        "title" => {
            let Some(title) = body.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                return Err(fail(StatusCode::BAD_REQUEST, "`title` is required"));
            };
            let mut board = crate::swarm::load_board(&project, &id);
            board.title = Some(title.to_string());
            crate::swarm::save_board(&project, &id, &board);
            app.live().notify_events(&id);
            ok(json!(board))
        }
        "post" => {
            let Some(msg) = body.message.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                return Err(fail(StatusCode::BAD_REQUEST, "`message` is required"));
            };
            let author = body
                .author
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(PERSON)
                .to_string();
            let mut board = crate::swarm::load_board(&project, &id);
            let seq = board.posts.len() + 1;
            board.posts.push(crate::swarm::SwarmPost {
                seq,
                author: author.clone(),
                message: msg.to_string(),
                at: crate::time::rfc3339_now(),
            });
            crate::swarm::save_board(&project, &id, &board);
            app.live().push(
                &id,
                &json!({ "id": author, "role": "swarm" }),
                "swarm_post",
                json!({ "seq": seq, "author": author, "message": msg }),
            );
            app.live().notify_events(&id);
            ok(json!(board))
        }
        "add" => {
            let name = body
                .name
                .as_deref()
                .or(body.worker.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "`name` is required"))?;
            let brief = body
                .brief
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "`brief` is required"))?;
            let req = app.request_for(&id).ok();
            let chosen_harness_id = body
                .harness
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| req.as_ref().map(|r| r.roles.worker.as_str()))
                .unwrap_or("claude");
            let resolved_harness = (app.harness)(chosen_harness_id)
                .or_else(|_| tm_harness::harness(chosen_harness_id))
                .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
            let default_model = req.and_then(|r| r.models.worker);
            let tools = crate::swarm::SwarmTools::new(project.clone(), app.live(), resolved_harness, default_model);
            let grant = tm_dictionary::Grant {
                run: id.clone(),
                page: "master".into(),
                unit: String::new(),
            };
            let args = json!({
                "name": name,
                "brief": brief,
                "workspace": body.workspace.as_deref().unwrap_or("worktree"),
                "model": body.model,
                "n": body.n,
                "tasks": body.tasks,
            });
            let author = body.author.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(PERSON);
            tools.spawn_from_args(&grant, author, &args).map_err(|msg| fail(StatusCode::BAD_REQUEST, msg))?;
            app.live().notify_events(&id);
            ok(json!(crate::swarm::load_board(&project, &id)))
        }
        "merge" => {
            let worker = body
                .worker
                .as_deref()
                .or(body.name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "`worker` is required"))?;
            let board = crate::swarm::merge_worker_branch(&project, &project, &app.live(), &id, worker)
                .map_err(|err| fail(StatusCode::CONFLICT, format!("{err:#}")))?;
            ok(json!(board))
        }
        "kill" => {
            let worker = body
                .worker
                .as_deref()
                .or(body.name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "`worker` is required"))?;
            let mut board = crate::swarm::load_board(&project, &id);
            let wt_path = if let Some(entry) = board.workers.get_mut(worker) {
                entry.state = "killed".into();
                entry.updated_at = crate::time::rfc3339_now();
                entry.worktree_path.clone()
            } else {
                return Err(fail(StatusCode::NOT_FOUND, format!("unknown swarm worker `{worker}`")));
            };
            let _ = crate::swarm::abort_worker_task(&id, worker);
            if let Some(wt) = wt_path {
                let _ = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&project)
                    .args(["worktree", "remove", "--force", &wt])
                    .status();
            }
            crate::swarm::save_board(&project, &id, &board);
            app.live().push(
                &id,
                &json!({ "id": format!("swarm/{worker}"), "role": "swarm" }),
                "swarm_worker_done",
                json!({ "worker": worker, "state": "killed" }),
            );
            app.live().notify_events(&id);
            ok(json!(board))
        }
        other => Err(fail(
            StatusCode::BAD_REQUEST,
            format!("unsupported swarm action `{other}` (expected 'title', 'post', 'add', 'merge', or 'kill')"),
        )),
    }
}

// The terminal.

#[derive(Deserialize)]
pub struct TerminalBody {
    command: String,
}

/// A value from a request, cut short before it goes into a message.
fn clip_text(text: &str) -> String {
    text.chars().take(200).collect()
}

fn tail(text: &str) -> String {
    if text.len() <= KEEP {
        return text.to_string();
    }
    let mut start = text.len() - KEEP;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…\n{}", &text[start..])
}

/// A command a person typed. It runs in the project as the daemon's user, which is the
/// person who started the daemon. Page workers never reach this: their shell stays denied.
pub async fn terminal(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<TerminalBody>) -> Reply {
    app.known(&id)?;
    let command = body.command.trim().to_string();
    if command.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "type a command"));
    }
    let agent = json!({ "id": PERSON, "role": PERSON });
    let cwd = app.project().display().to_string();
    app.live().push(&id, &agent, "command", json!({ "command": command, "cwd": cwd, "typed": true }));
    let child = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(&command)
        .current_dir(app.project())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let (code, text) = match tokio::time::timeout(TERMINAL_TIMEOUT, child).await {
        Ok(Ok(out)) => {
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            (out.status.code(), tail(text.trim_end()))
        }
        Ok(Err(err)) => (None, format!("could not start the command: {err}")),
        Err(_) => (None, format!("stopped after {} seconds", TERMINAL_TIMEOUT.as_secs())),
    };
    let ok_ = code == Some(0);
    app.live().push(&id, &agent, "output", json!({ "ok": ok_, "code": code, "text": text, "typed": true }));
    ok(json!({ "ok": ok_, "code": code, "output": text }))
}

// Diffs.

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|err| format!("cannot run git: {err}"))?;
    if !out.status.success() {
        return Err(redact(String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn diff(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Reply {
    diff_value(&app, &id, &query).and_then(ok)
}

/// Cheaply resolve a local branch ref SHA by reading `.git/refs/heads/<branch>` when present.
fn quick_branch_sha(project: &Path, branch: &str) -> Option<String> {
    let ref_path = project.join(".git/refs/heads").join(branch);
    let raw = std::fs::read_to_string(ref_path).ok()?;
    let sha = raw.trim();
    if !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(sha.to_string())
    } else {
        None
    }
}

fn quick_file_stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), mtime))
}

pub async fn diff_cached(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let scope = query.get("scope").map(String::as_str).unwrap_or("run");
    // Fast-path ETag check for run/page/worker diffs using `(base, head_sha)` so 304 returns in <1 ms
    // without spawning `git diff`.
    let pre_etag = if scope != "turn"
        && let Ok(Some(meta)) = app.records().meta(&id)
        && let (Some(ref base), Some(ref branch)) = (meta.base, meta.branch)
    {
        let head_sha = quick_branch_sha(&app.project(), branch).or_else(|| app.live().tip(&id));
        if let Some(sha) = head_sha {
            let page_key = query
                .get("page")
                .or_else(|| query.get("worker"))
                .map(String::as_str)
                .unwrap_or("");
            let seed = format!("diff:{id}:{scope}:{page_key}:{base}:{sha}");
            Some(super::content_etag(seed.as_bytes()))
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ref etag) = pre_etag
        && super::etag_matches(&headers, etag)
    {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, etag.clone()),
                (header::CACHE_CONTROL, "private, no-cache".to_string()),
            ],
        )
            .into_response());
    }

    let ctx = app.ctx();
    let app_bg = app.clone();
    let id_bg = id.clone();
    let val = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || diff_value(&app_bg, &id_bg, &query))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    if let Some(etag) = pre_etag {
        let bytes = serde_json::to_vec(&val)
            .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok((
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json".to_string()),
                (header::ETAG, etag),
                (header::CACHE_CONTROL, "private, no-cache".to_string()),
            ],
            bytes,
        )
            .into_response());
    }
    json_etag_reply(&headers, val)
}

fn diff_value(app: &Arc<App>, id: &str, query: &HashMap<String, String>) -> Result<Value, ApiError> {
    app.known(id)?;
    let scope = query.get("scope").map(String::as_str).unwrap_or("run");
    let meta = app.records().meta(id)?;

    if scope == "turn" {
        let turns = crate::checkpoints::list(&app.project(), id);
        let events = app.records().events(id).unwrap_or_default();
        let latest_turn = events
            .iter()
            .filter(|e| matches!(e, tm_core::Event::FollowUp | tm_core::Event::AgentTurn { .. }))
            .count()
            + 1;
        let requested_turn = match query.get("turn") {
            Some(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|&t| t >= 1)
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "turn must be a positive integer"))?,
            None => turns
                .iter()
                .rev()
                .find(|c| c.has_turn_diff)
                .map(|c| c.turn)
                .unwrap_or(latest_turn),
        };
        let base = meta.as_ref().and_then(|m| m.base.clone()).unwrap_or_default();
        let branch = meta.as_ref().and_then(|m| m.branch.clone()).unwrap_or_default();
        return match crate::checkpoints::turn_range(&app.project(), id, requested_turn) {
            crate::checkpoints::TurnDiffRange::Available { before, after, source } => {
                let text = crate::git::project_diff(&app.project(), &["--no-color", &before, &after], &[])
                    .map_err(|err| fail(StatusCode::CONFLICT, redact(&err.to_string())))?;
                let text = crate::git::unroot_worktrees(&app.project(), &text);
                Ok(json!({
                    "scope": "turn",
                    "turn": requested_turn,
                    "available": true,
                    "source": source,
                    "before": before,
                    "after": after,
                    "revision": after,
                    "base": base,
                    "branch": branch,
                    "diff": text,
                    "turns": turns,
                }))
            }
            crate::checkpoints::TurnDiffRange::Unavailable { reason } => Ok(json!({
                "scope": "turn",
                "turn": requested_turn,
                "available": false,
                "reason": reason,
                "base": base,
                "branch": branch,
                "diff": "",
                "turns": turns,
            })),
        };
    }

    let meta = meta.ok_or_else(|| fail(StatusCode::NOT_FOUND, "this run has not started building"))?;
    let (Some(base), Some(branch)) = (meta.base.clone(), meta.branch.clone()) else {
        return Err(fail(StatusCode::CONFLICT, "this run built in the project's own working tree, so it has no branch to compare"));
    };
    // After a merge the branch is gone; its last commit was kept.
    let head = run_head(app, id, &branch).ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{branch}` is gone and its last commit was not kept")))?;
    let head_rev = crate::git::git(&app.project(), &["rev-parse", "--verify", "--quiet", &head])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| head.clone());
    let files = match scope {
        "run" => Vec::new(),
        "page" | "worker" => {
            let raw = query
                .get("page")
                .or_else(|| query.get("worker"))
                .map(|s| s.strip_prefix("page:").or_else(|| s.strip_prefix("unit:")).unwrap_or(s))
                .filter(|page| valid_key(page))
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "name a page or worker"))?;
            let files = app.records().page_files(id, raw)?;
            if files.is_empty() {
                return Ok(json!({ "scope": scope, "available": true, "revision": head_rev, "base": base, "branch": branch, "diff": "" }));
            }
            files
        }
        _ => return Err(fail(StatusCode::BAD_REQUEST, "scope is run, page, worker, or turn; an attempt's diff is in its attempts")),
    };
    let text = crate::git::project_diff(&app.project(), &["--no-color", &base, &head], &files)
        .map_err(|err| fail(StatusCode::CONFLICT, redact(&err.to_string())))?;
    let text = crate::git::unroot_worktrees(&app.project(), &text);
    Ok(json!({ "scope": scope, "available": true, "revision": head_rev, "base": base, "branch": branch, "diff": text }))
}

/// Fast per-page `+added / -removed` line counts for a run branch using `git diff --numstat`.
pub async fn diff_stats(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let payload = tokio::task::spawn_blocking(move || -> Result<Value, ApiError> {
        super::SCOPED_PROJECT.sync_scope(ctx, || {
            let run = app_bg.known(&id)?;
            let Some(meta) = app_bg.records().meta(&id)? else {
                return Ok(json!({ "pages": {}, "total": { "added": 0, "removed": 0, "files": 0 } }));
            };
            let (Some(base), Some(branch)) = (meta.base.clone(), meta.branch.clone()) else {
                return Ok(json!({ "pages": {}, "total": { "added": 0, "removed": 0, "files": 0 } }));
            };
            let Some(head) = run_head(&app_bg, &id, &branch) else {
                return Ok(json!({ "pages": {}, "total": { "added": 0, "removed": 0, "files": 0 } }));
            };
            let Ok(stats) = crate::git::project_numstat(&app_bg.project(), &[&base, &head]) else {
                return Ok(json!({ "pages": {}, "total": { "added": 0, "removed": 0, "files": 0 } }));
            };
            // Map each file path to the page that changed it (from change records, falling back to plan globs).
            let mut file_owner: HashMap<String, String> = HashMap::new();
            if let Ok(changes) = app_bg.records().changes(&id) {
                for change in changes {
                    if let Some(page) = change.page {
                        for file in change.files {
                            file_owner.insert(file, page.clone());
                        }
                    }
                }
            }
            let owners = run.plan.as_ref().and_then(|p| tm_verify::ownership::Owners::from_plan(p).ok());
            let mut pages: HashMap<String, (usize, usize, usize)> = HashMap::new();
            let mut total_add = 0;
            let mut total_del = 0;
            let total_files = stats.len();
            for (path, add, del) in stats {
                total_add += add;
                total_del += del;
                let owner = file_owner
                    .get(&path)
                    .cloned()
                    .or_else(|| owners.as_ref().and_then(|o| o.owner(&path).cloned()));
                if let Some(page) = owner {
                    let entry = pages.entry(page).or_default();
                    entry.0 += add;
                    entry.1 += del;
                    entry.2 += 1;
                }
            }
            let pages_json: serde_json::Map<String, serde_json::Value> = pages
                .into_iter()
                .map(|(k, (added, removed, files))| (k, json!({ "added": added, "removed": removed, "files": files })))
                .collect();
            Ok(json!({
                "pages": pages_json,
                "total": { "added": total_add, "removed": total_del, "files": total_files },
            }))
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    ok(payload)
}

/// What to compare against: the run branch while it exists, else the commit it ended on.
pub fn resolve_head(project: &Path, live: &crate::live::Live, id: &str, branch: &str) -> Option<String> {
    if git(project, &["rev-parse", "--verify", "--quiet", &format!("{branch}^{{commit}}")]).is_ok() {
        return Some(branch.to_string());
    }
    live.tip(id)
}

/// What to compare against: the run branch while it exists, else the commit it ended on.
pub fn run_head(app: &App, id: &str, branch: &str) -> Option<String> {
    resolve_head(&app.project(), &app.live(), id, branch)
}

// The GitHub CLI. `TASKMASTER_GH` names another program, for tests.

fn gh_program() -> String {
    std::env::var("TASKMASTER_GH").unwrap_or_else(|_| "gh".into())
}

pub fn gh(project: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(gh_program())
        .args(args)
        .current_dir(project)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "gh is not installed".to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        return Err(redact(text.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `{installed, account}`. The account is `None` when gh is not signed in.
pub fn gh_account(project: &Path) -> Value {
    if which(&gh_program()).is_none() {
        return json!({ "installed": false, "account": null });
    }
    match gh(project, &["api", "user", "--jq", ".login"]) {
        Ok(login) if !login.trim().is_empty() => json!({ "installed": true, "account": login.trim() }),
        Ok(_) => json!({ "installed": true, "account": null }),
        Err(err) => json!({ "installed": true, "account": null, "error": err }),
    }
}

pub async fn gh_status(State(app): State<Arc<App>>) -> Reply {
    let project = app.project().clone();
    let status = tokio::task::spawn_blocking(move || gh_account(&project)).await.unwrap_or(Value::Null);
    ok(status)
}

pub async fn gh_pr(State(app): State<Arc<App>>, UrlPath(number): UrlPath<u64>) -> Reply {
    let project = app.project().clone();
    let found = tokio::task::spawn_blocking(move || {
        gh(&project, &["pr", "view", &number.to_string(), "--json", "number,title,url,state"])
    })
    .await
    .unwrap_or_else(|_| Err("gh stopped".into()));
    match found {
        Ok(text) => ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
        Err(err) if err.contains("not installed") => Err(fail(StatusCode::FAILED_DEPENDENCY, err)),
        Err(err) => Err(fail(StatusCode::NOT_FOUND, err)),
    }
}

/// The title and body of a run's pull request, from its locked plan.
pub fn pr_text(id: &str, prompt: Option<&str>, plan: &tm_core::Plan) -> (String, String) {
    let first = prompt.and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty())).unwrap_or("");
    let pages: Vec<&str> = plan.pages.iter().map(|page| page.id.as_str()).collect();
    let mut title = if first.is_empty() { format!("Taskmaster {id}: {}", pages.join(", ")) } else { first.to_string() };
    if title.chars().count() > 72 {
        title = title.chars().take(71).collect::<String>() + "…";
    }
    let mut body = format!("Built by Taskmaster run `{id}` from its locked plan.\n\n");
    if !first.is_empty() {
        body.push_str(&format!("> {first}\n\n"));
    }
    body.push_str("| Page | Route | Owns | Cites |\n| --- | --- | --- | --- |\n");
    for page in &plan.pages {
        let cites = if page.cites.is_empty() { "none".to_string() } else { page.cites.join(", ") };
        body.push_str(&format!("| `{}` | `{}` | `{}` | {} |\n", page.id, page.route, page.owned_glob, cites));
    }
    if !plan.contracts.is_empty() {
        body.push_str("\nContracts:\n");
        for contract in &plan.contracts {
            body.push_str(&format!("- `{}`\n", contract.path));
        }
    }
    body.push_str(&format!("\nEstimate: about {} tokens, ${:.2}.\n", plan.estimate.tokens, plan.estimate.usd));
    (title, body)
}

#[derive(Debug, Clone, serde::Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PrPreparation {
    /// Target repository identifier (resolved from `git remote get-url <remote>` or explicit override).
    pub target_repo: String,
    pub remote: String,
    pub base_branch: String,
    /// Local source branch name for the run/repo.
    pub branch: String,
    /// Destination branch name on `remote` (defaults to `branch`).
    pub destination_branch: String,
    pub reviewed_head_sha: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_target_repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_base_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_target_repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_destination_branch: Option<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub reviewed_at: String,
}

fn pr_prep_path(project: &Path, run_id: &str) -> std::path::PathBuf {
    project.join(".taskmaster").join("runs").join(run_id).join("pr_prep.json")
}

fn load_pr_prep_at(path: &Path) -> Option<PrPreparation> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

fn save_pr_prep_at(path: &Path, prep: &PrPreparation) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create pr_prep dir: {e}"))?;
    }
    let data = serde_json::to_string_pretty(prep).map_err(|e| format!("cannot serialize pr_prep: {e}"))?;
    std::fs::write(path, data).map_err(|e| format!("cannot write pr_prep: {e}"))
}

fn load_pr_prep(project: &Path, run_id: &str) -> Option<PrPreparation> {
    load_pr_prep_at(&pr_prep_path(project, run_id))
}

fn remote_target_repo(repo_dir: &Path, remote: &str) -> String {
    let url = git(repo_dir, &["remote", "get-url", remote]).unwrap_or_default();
    let trimmed = url.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Some(rest) = trimmed.strip_prefix("git@")
        && let Some((_, path)) = rest.split_once(':')
    {
        return path.trim_start_matches('/').to_string();
    }
    if let Some((_, after_scheme)) = trimmed.split_once("://")
        && let Some((_, path)) = after_scheme.split_once('/')
        && !path.is_empty()
    {
        return path.to_string();
    }
    trimmed.to_string()
}

fn is_host_repo_slug(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty()).collect();
    parts.len() == 2 && !s.starts_with('/') && !s.contains('\\') && !s.contains(':')
}

fn verify_remote_ref_sha(repo_dir: &Path, remote: &str, dest_branch: &str, expected_sha: &str) -> Result<(), String> {
    let ref_name = format!("refs/heads/{dest_branch}");
    let out = git(repo_dir, &["ls-remote", remote, &ref_name])?;
    let remote_sha = out
        .lines()
        .find_map(|line| {
            let mut cols = line.split_whitespace();
            let sha = cols.next()?;
            let r = cols.next()?;
            (r == ref_name).then_some(sha.trim().to_string())
        })
        .ok_or_else(|| {
            format!("remote `{remote}` does not show `{ref_name}` after push; refusing to report success")
        })?;
    if remote_sha != expected_sha {
        return Err(format!(
            "remote `{remote}` ref `{ref_name}` is at `{remote_sha}`, expected reviewed SHA `{expected_sha}`"
        ));
    }
    Ok(())
}

fn list_git_remotes(project: &Path) -> Vec<String> {
    git(project, &["remote"])
        .ok()
        .map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

fn list_git_branches(project: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(raw) = git(project, &["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"]) {
        for line in raw.lines().map(str::trim).filter(|l| !l.is_empty() && !l.ends_with("/HEAD")) {
            let clean = line
                .split_once('/')
                .filter(|(prefix, _)| !prefix.eq_ignore_ascii_case("taskmaster"))
                .map(|(_, rest)| rest)
                .unwrap_or(line);
            if !clean.starts_with("taskmaster/") && !out.iter().any(|b| b == clean) {
                out.push(clean.to_string());
            }
        }
    }
    out
}

fn resolve_full_sha(project: &Path, rev: &str) -> Option<String> {
    git(project, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn default_base_branch(project: &Path, remote: &str, branches: &[String]) -> Option<String> {
    if !remote.is_empty()
        && let Ok(sym) = git(project, &["symbolic-ref", "--short", &format!("refs/remotes/{remote}/HEAD")])
    {
        let trimmed = sym.trim();
        let name = trimmed.strip_prefix(&format!("{remote}/")).unwrap_or(trimmed);
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    if let Ok(cur) = git(project, &["symbolic-ref", "--short", "HEAD"]) {
        let cur = cur.trim();
        if !cur.is_empty() && !cur.starts_with("taskmaster/") {
            return Some(cur.to_string());
        }
    }
    for cand in ["main", "master", "develop"] {
        if branches.iter().any(|b| b == cand) {
            return Some(cand.to_string());
        }
    }
    branches.first().cloned()
}

/// `GET /api/runs/{id}/pr/prepare` — inspect git remotes, base branches, target repo,
/// current vs reviewed head SHA, and saved PR preparation before publishing.
pub async fn get_pr_prepare(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let run = app.known(&id)?;
    let plan = run.plan.clone().unwrap_or_default();
    let meta = app.records().meta(&id)?;
    let branch = meta
        .as_ref()
        .and_then(|m| m.branch.clone())
        .ok_or_else(|| fail(StatusCode::CONFLICT, "this run has no branch"))?;
    let prompt = app.request_for(&id).ok().and_then(|r| r.prompt);
    let (default_title, default_body) = pr_text(&id, prompt.as_deref(), &plan);
    let head_ref = run_head(&app, &id, &branch);
    let project = app.project();
    let id_c = id.clone();
    let branch_c = branch.clone();
    let info = tokio::task::spawn_blocking(move || {
        let remotes = list_git_remotes(&project);
        let branches = list_git_branches(&project);
        let current_head_sha = head_ref
            .as_deref()
            .and_then(|r| resolve_full_sha(&project, r))
            .unwrap_or_default();
        let prep = load_pr_prep(&project, &id_c);
        let suggested_remote = prep
            .as_ref()
            .map(|p| p.remote.clone())
            .filter(|r| remotes.iter().any(|x| x == r))
            .or_else(|| if remotes.len() == 1 { remotes.first().cloned() } else { None })
            .or_else(|| remotes.iter().find(|r| r.as_str() == "origin").cloned());
        let suggested_target_repo = prep
            .as_ref()
            .map(|p| p.target_repo.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| suggested_remote.as_deref().map(|r| remote_target_repo(&project, r)).filter(|s| !s.is_empty()));
        let suggested_base = prep
            .as_ref()
            .map(|p| p.base_branch.clone())
            .filter(|b| !b.is_empty())
            .or_else(|| default_base_branch(&project, suggested_remote.as_deref().unwrap_or(""), &branches));
        let stale_head = prep
            .as_ref()
            .is_some_and(|p| !p.reviewed_head_sha.is_empty() && !current_head_sha.is_empty() && p.reviewed_head_sha != current_head_sha);
        json!({
            "run_id": id_c,
            "branch": branch_c,
            "remotes": remotes,
            "branches": branches,
            "current_head_sha": current_head_sha,
            "suggested_remote": suggested_remote,
            "suggested_target_repo": suggested_target_repo,
            "suggested_base": suggested_base,
            "default_title": default_title,
            "default_body": default_body,
            "prep": prep,
            "stale_head": stale_head,
        })
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?;
    ok(info)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SavePrPrepBody {
    remote: Option<String>,
    target_repo: Option<String>,
    base_branch: Option<String>,
    destination_branch: Option<String>,
    title: Option<String>,
    body: Option<String>,
    draft: Option<bool>,
}

fn save_pr_prep_blocking(
    repo_dir: &Path,
    prep_file: &Path,
    branch: &str,
    head_ref: &str,
    default_title: &str,
    default_body: &str,
    body: SavePrPrepBody,
) -> Result<PrPreparation, String> {
    let remotes = list_git_remotes(repo_dir);
    let remote = body
        .remote
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "choose a git remote before preparing a pull request".to_string())?;
    if !remotes.iter().any(|r| r == &remote) {
        return Err(format!("git remote `{remote}` is not configured on this repository"));
    }
    let base_branch = body
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "choose a target base branch before preparing a pull request".to_string())?;
    let target_repo = body
        .target_repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| remote_target_repo(repo_dir, &remote));
    let destination_branch = body
        .destination_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| branch.to_string());
    let current_head_sha = resolve_full_sha(repo_dir, head_ref)
        .ok_or_else(|| format!("could not resolve HEAD commit for `{branch}`"))?;
    let existing = load_pr_prep_at(prep_file);
    let prep = PrPreparation {
        target_repo,
        remote,
        base_branch,
        branch: branch.to_string(),
        destination_branch,
        reviewed_head_sha: current_head_sha,
        pushed_head_sha: existing.as_ref().and_then(|e| e.pushed_head_sha.clone()),
        pushed_remote: existing.as_ref().and_then(|e| e.pushed_remote.clone()),
        pushed_target_repo: existing.as_ref().and_then(|e| e.pushed_target_repo.clone()),
        pushed_branch: existing.as_ref().and_then(|e| e.pushed_branch.clone()),
        pr_url: existing.as_ref().and_then(|e| e.pr_url.clone()),
        pr_base_branch: existing.as_ref().and_then(|e| e.pr_base_branch.clone()),
        pr_target_repo: existing.as_ref().and_then(|e| e.pr_target_repo.clone()),
        pr_remote: existing.as_ref().and_then(|e| e.pr_remote.clone()),
        pr_destination_branch: existing.as_ref().and_then(|e| e.pr_destination_branch.clone()),
        title: body
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_title)
            .to_string(),
        body: body
            .body
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_body)
            .to_string(),
        draft: body.draft.unwrap_or(true),
        reviewed_at: crate::time::rfc3339_now(),
    };
    save_pr_prep_at(prep_file, &prep)?;
    Ok(prep)
}

/// `POST /api/runs/{id}/pr/prepare` — persist user-confirmed target repo, remote, base branch,
/// destination branch, and exact reviewed HEAD SHA.
pub async fn save_pr_prepare(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<SavePrPrepBody>,
) -> Reply {
    let run = app.known(&id)?;
    let plan = run.plan.clone().unwrap_or_default();
    let meta = app.records().meta(&id)?;
    let branch = meta
        .as_ref()
        .and_then(|m| m.branch.clone())
        .ok_or_else(|| fail(StatusCode::CONFLICT, "this run has no branch"))?;
    let head_ref = run_head(&app, &id, &branch)
        .ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{branch}` is gone and its last commit was not kept")))?;
    let prompt = app.request_for(&id).ok().and_then(|r| r.prompt);
    let (default_title, default_body) = pr_text(&id, prompt.as_deref(), &plan);
    let project = app.project();
    let prep_file = pr_prep_path(&project, &id);
    let saved = tokio::task::spawn_blocking(move || {
        save_pr_prep_blocking(&project, &prep_file, &branch, &head_ref, &default_title, &default_body, body)
    })
    .await
    .unwrap_or_else(|_| Err("stopped".into()));
    match saved {
        Ok(prep) => ok(json!({ "prep": prep, "stale_head": false })),
        Err(err) => Err(fail(StatusCode::BAD_REQUEST, err)),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct OpenPrBody {
    title: Option<String>,
    body: Option<String>,
    draft: Option<bool>,
    remote: Option<String>,
    target_repo: Option<String>,
    base_branch: Option<String>,
    destination_branch: Option<String>,
    expected_head_sha: Option<String>,
    re_reviewed: bool,
}

enum ExactPrOutcome {
    Ok {
        url: String,
        reused: bool,
        remote: String,
        target_repo: String,
        base_branch: String,
        destination_branch: String,
        head_sha: String,
    },
    StaleHead {
        reviewed_head_sha: String,
        current_head_sha: String,
    },
    Err(String),
}

fn publish_exact_pr_blocking(
    repo_dir: &Path,
    prep_file: &Path,
    branch: &str,
    head_ref: &str,
    default_title: &str,
    default_body: &str,
    custom: OpenPrBody,
) -> ExactPrOutcome {
    let remotes = list_git_remotes(repo_dir);
    let branches = list_git_branches(repo_dir);
    let mut prep = load_pr_prep_at(prep_file);
    let current_head_sha = match resolve_full_sha(repo_dir, head_ref) {
        Some(sha) => sha,
        None => return ExactPrOutcome::Err(format!("could not resolve commit for `{branch}`")),
    };

    // Refuse whenever HEAD changed after review!
    let reviewed_sha = custom
        .expected_head_sha
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| prep.as_ref().map(|p| p.reviewed_head_sha.clone()).filter(|s| !s.is_empty()));
    if let Some(ref rev_sha) = reviewed_sha
        && rev_sha != &current_head_sha
        && !custom.re_reviewed
    {
        return ExactPrOutcome::StaleHead {
            reviewed_head_sha: rev_sha.clone(),
            current_head_sha,
        };
    }

    // Resolve remote without blindly assuming `origin`.
    let remote = custom
        .remote
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| prep.as_ref().map(|p| p.remote.clone()).filter(|s| !s.is_empty()))
        .or_else(|| if remotes.len() == 1 { remotes.first().cloned() } else { None });
    let Some(remote) = remote else {
        return ExactPrOutcome::Err(if remotes.is_empty() {
            "no git remote is configured on this repository".into()
        } else {
            format!(
                "multiple git remotes exist ({}); confirm the target remote in PR preparation before publishing",
                remotes.join(", ")
            )
        });
    };
    if !remotes.iter().any(|r| r == &remote) {
        return ExactPrOutcome::Err(format!("git remote `{remote}` is not configured on this repository"));
    }

    // Resolve target repository identifier (explicit override or remote URL; never assume another remote's target).
    let remote_changed = prep.as_ref().is_some_and(|p| !p.remote.is_empty() && p.remote != remote);
    let target_repo = custom
        .target_repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| (!remote_changed).then(|| prep.as_ref().map(|p| p.target_repo.clone())).flatten().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| remote_target_repo(repo_dir, &remote));

    // Resolve base branch explicitly (never silently assume host default).
    let base_branch = custom
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| prep.as_ref().map(|p| p.base_branch.clone()).filter(|s| !s.is_empty()))
        .or_else(|| default_base_branch(repo_dir, &remote, &branches));
    let Some(base_branch) = base_branch else {
        return ExactPrOutcome::Err("choose a target base branch before publishing".into());
    };

    let destination_branch = custom
        .destination_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| prep.as_ref().map(|p| p.destination_branch.clone()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| branch.to_string());

    let title = custom
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| prep.as_ref().map(|p| p.title.as_str()).filter(|s| !s.is_empty()))
        .unwrap_or(default_title)
        .to_string();
    let body_text = custom
        .body
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| prep.as_ref().map(|p| p.body.as_str()).filter(|s| !s.is_empty()))
        .unwrap_or(default_body)
        .to_string();
    let draft = custom.draft.or_else(|| prep.as_ref().map(|p| p.draft)).unwrap_or(true);

    if gh_account(repo_dir)["account"].is_null() {
        return ExactPrOutcome::Err("gh is not signed in on this machine".into());
    }

    let mut active_prep = prep.take().unwrap_or_else(|| PrPreparation {
        target_repo: target_repo.clone(),
        remote: remote.clone(),
        base_branch: base_branch.clone(),
        branch: branch.to_string(),
        destination_branch: destination_branch.clone(),
        reviewed_head_sha: current_head_sha.clone(),
        pushed_head_sha: None,
        pushed_remote: None,
        pushed_target_repo: None,
        pushed_branch: None,
        pr_url: None,
        pr_base_branch: None,
        pr_target_repo: None,
        pr_remote: None,
        pr_destination_branch: None,
        title: title.clone(),
        body: body_text.clone(),
        draft,
        reviewed_at: crate::time::rfc3339_now(),
    });
    active_prep.target_repo = target_repo.clone();
    active_prep.remote = remote.clone();
    active_prep.base_branch = base_branch.clone();
    active_prep.destination_branch = destination_branch.clone();
    active_prep.title = title.clone();
    active_prep.body = body_text.clone();
    active_prep.draft = draft;
    if custom.re_reviewed || active_prep.reviewed_head_sha.is_empty() {
        active_prep.reviewed_head_sha = current_head_sha.clone();
        active_prep.reviewed_at = crate::time::rfc3339_now();
    }
    let publish_sha = active_prep.reviewed_head_sha.clone();

    // Reuse existing PR ONLY when head SHA, remote, target_repo, base_branch, AND destination_branch ALL match!
    if let Some(existing_url) = active_prep.pr_url.clone()
        && active_prep.pushed_head_sha.as_deref() == Some(publish_sha.as_str())
        && active_prep.pr_remote.as_deref().or(active_prep.pushed_remote.as_deref()) == Some(remote.as_str())
        && active_prep.pr_target_repo.as_deref().unwrap_or("") == target_repo.as_str()
        && active_prep.pr_base_branch.as_deref() == Some(base_branch.as_str())
        && active_prep.pr_destination_branch.as_deref().unwrap_or(branch) == destination_branch.as_str()
    {
        if let Err(err) = verify_remote_ref_sha(repo_dir, &remote, &destination_branch, &publish_sha) {
            return ExactPrOutcome::Err(err);
        }
        return ExactPrOutcome::Ok {
            url: existing_url,
            reused: true,
            remote,
            target_repo,
            base_branch,
            destination_branch,
            head_sha: publish_sha,
        };
    }

    // Re-check branch head right before push to ensure it has not moved during preparation.
    let head_now = resolve_full_sha(repo_dir, head_ref).unwrap_or_default();
    if head_now != publish_sha {
        return ExactPrOutcome::StaleHead {
            reviewed_head_sha: publish_sha,
            current_head_sha: head_now,
        };
    }

    // Skip redundant git push ONLY when this exact immutable SHA was already pushed to the same
    // remote + target_repo + destination_branch AND the remote ref is confirmed to still match!
    let recorded_push_matches = active_prep.pushed_head_sha.as_deref() == Some(publish_sha.as_str())
        && active_prep.pushed_remote.as_deref() == Some(remote.as_str())
        && active_prep.pushed_target_repo.as_deref().unwrap_or("") == target_repo.as_str()
        && active_prep.pushed_branch.as_deref().unwrap_or(branch) == destination_branch.as_str();
    let already_verified = recorded_push_matches
        && verify_remote_ref_sha(repo_dir, &remote, &destination_branch, &publish_sha).is_ok();

    if !already_verified {
        // Push the EXACT immutable reviewed commit SHA to `refs/heads/<destination_branch>`, NEVER a movable branch name and NEVER force-push!
        let immutable_refspec = format!("{publish_sha}:refs/heads/{destination_branch}");
        if let Err(err) = git(repo_dir, &["push", &remote, &immutable_refspec]) {
            return ExactPrOutcome::Err(format!(
                "pushing exact reviewed SHA `{}` to `{remote}` (`refs/heads/{destination_branch}`) failed (force-push is disabled): {err}",
                &publish_sha[..publish_sha.len().min(12)]
            ));
        }
        if let Err(err) = verify_remote_ref_sha(repo_dir, &remote, &destination_branch, &publish_sha) {
            return ExactPrOutcome::Err(err);
        }
        active_prep.pushed_head_sha = Some(publish_sha.clone());
        active_prep.pushed_remote = Some(remote.clone());
        active_prep.pushed_target_repo = Some(target_repo.clone());
        active_prep.pushed_branch = Some(destination_branch.clone());
        let _ = save_pr_prep_at(prep_file, &active_prep);
    }

    // Check host for an existing open PR matching BOTH `(destination_branch, base_branch, target_repo)`.
    let mut list_args: Vec<&str> = vec!["pr", "list"];
    if is_host_repo_slug(&target_repo) {
        list_args.extend(["--repo", &target_repo]);
    }
    list_args.extend(["--head", &destination_branch, "--base", &base_branch, "--json", "url,state,baseRefName"]);
    if let Ok(list_raw) = gh(repo_dir, &list_args)
        && let Ok(items) = serde_json::from_str::<Vec<Value>>(&list_raw)
        && let Some(existing_url) = items
            .into_iter()
            .find(|v| {
                v["state"].as_str().is_none_or(|s| s.eq_ignore_ascii_case("open"))
                    && v["baseRefName"].as_str().is_none_or(|b| b == base_branch)
            })
            .and_then(|v| v["url"].as_str().map(str::to_string))
            .filter(|u| !u.is_empty())
    {
        active_prep.pr_url = Some(existing_url.clone());
        active_prep.pr_base_branch = Some(base_branch.clone());
        active_prep.pr_target_repo = Some(target_repo.clone());
        active_prep.pr_remote = Some(remote.clone());
        active_prep.pr_destination_branch = Some(destination_branch.clone());
        let _ = save_pr_prep_at(prep_file, &active_prep);
        return ExactPrOutcome::Ok {
            url: existing_url,
            reused: true,
            remote,
            target_repo,
            base_branch,
            destination_branch,
            head_sha: publish_sha,
        };
    }

    let mut args = vec!["pr", "create"];
    if is_host_repo_slug(&target_repo) {
        args.extend(["--repo", &target_repo]);
    }
    if draft {
        args.push("--draft");
    }
    args.extend(["--head", &destination_branch, "--base", &base_branch, "--title", &title, "--body", &body_text]);
    match gh(repo_dir, &args) {
        Ok(out) => {
            let url = out
                .lines()
                .map(str::trim)
                .rfind(|line| line.starts_with("http"))
                .unwrap_or(out.trim())
                .to_string();
            active_prep.pr_url = Some(url.clone());
            active_prep.pr_base_branch = Some(base_branch.clone());
            active_prep.pr_target_repo = Some(target_repo.clone());
            active_prep.pr_remote = Some(remote.clone());
            active_prep.pr_destination_branch = Some(destination_branch.clone());
            let _ = save_pr_prep_at(prep_file, &active_prep);
            ExactPrOutcome::Ok {
                url,
                reused: false,
                remote,
                target_repo,
                base_branch,
                destination_branch,
                head_sha: publish_sha,
            }
        }
        Err(err) => ExactPrOutcome::Err(format!(
            "Reviewed SHA `{}` was pushed to `{remote}` (`refs/heads/{destination_branch}`), but creating the PR failed (retry will reuse the verified push without duplicating push or PR): {err}",
            &publish_sha[..publish_sha.len().min(12)]
        )),
    }
}

pub async fn open_pr(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<OpenPrBody>>,
) -> Reply {
    let run = app.known(&id)?;
    if run.phase != RunPhase::Done {
        return Err(fail(StatusCode::CONFLICT, "a pull request is drafted once the run is done"));
    }
    let plan = run.plan.clone().unwrap_or_default();
    let meta = app.records().meta(&id)?;
    let branch = meta.and_then(|meta| meta.branch).ok_or_else(|| fail(StatusCode::CONFLICT, "this run has no branch"))?;
    let prompt = app.request_for(&id)?.prompt;
    let (default_title, default_body) = pr_text(&id, prompt.as_deref(), &plan);
    let custom = body.map(|b| b.0).unwrap_or_default();
    let head = run_head(&app, &id, &branch).ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{branch}` is gone and its last commit was not kept")))?;
    let project = app.project().clone();
    let prep_file = pr_prep_path(&project, &id);
    let branch_for_wf = branch.clone();

    let made = tokio::task::spawn_blocking(move || {
        publish_exact_pr_blocking(&project, &prep_file, &branch, &head, &default_title, &default_body, custom)
    })
    .await
    .unwrap_or_else(|_| ExactPrOutcome::Err("stopped".into()));

    match made {
        ExactPrOutcome::Ok { url, reused, remote, target_repo, base_branch, destination_branch, head_sha } => {
            app.remember_pr(&id, &url);
            super::ops::fire_event_workflows(
                &app,
                "pr_opened",
                &format!("pr_opened:{id}:{url}"),
                json!({
                    "run_id": id,
                    "pr_url": url,
                    "branch": branch_for_wf,
                    "destination_branch": destination_branch,
                    "remote": remote,
                    "target_repo": target_repo,
                    "base_branch": base_branch,
                    "head_sha": head_sha,
                }),
            )
            .await;
            ok(json!({
                "url": url,
                "reused": reused,
                "remote": remote,
                "target_repo": target_repo,
                "base_branch": base_branch,
                "destination_branch": destination_branch,
                "head_sha": head_sha,
            }))
        }
        ExactPrOutcome::StaleHead { reviewed_head_sha, current_head_sha } => Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "The branch head changed after review. Re-review the updated diff before publishing.",
                "code": "stale_head",
                "reviewed_head_sha": reviewed_head_sha,
                "current_head_sha": current_head_sha,
            })),
        )
            .into_response()),
        ExactPrOutcome::Err(err) => Err(fail(StatusCode::CONFLICT, err)),
    }
}

/// `GET /api/runs/{id}/tour` — Graph-backed PR Change-Stack Tour (`Contracts → Core → UI → Tests → Config`)
/// with `.flow` reverse-dependency blast radius, taint, and supply-chain risk badges.
pub async fn review_tour(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let run = app.known(&id)?;
    let meta = app
        .records()
        .meta(&id)?
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "this run has not started building"))?;
    let (Some(base), Some(branch)) = (meta.base.clone(), meta.branch.clone()) else {
        return Err(fail(
            StatusCode::CONFLICT,
            "this run built in the project's own working tree, so it has no branch to tour",
        ));
    };
    let head = run_head(&app, &id, &branch)
        .ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{branch}` is gone and its last commit was not kept")))?;
    let project = app.project();
    let plan = run.plan.clone();
    let tour = tokio::task::spawn_blocking(move || -> Result<crate::review_tour::ReviewTour, String> {
        let diff_text = crate::git::project_diff(&project, &["--no-color", &base, &head], &[])
            .map_err(|err| redact(&err.to_string()))?;
        let diff_text = crate::git::unroot_worktrees(&project, &diff_text);
        let stats = crate::git::project_numstat(&project, &[&base, &head]).unwrap_or_default();
        Ok(crate::review_tour::build_review_tour(&project, &diff_text, stats, plan.as_ref()))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| fail(StatusCode::CONFLICT, e))?;
    ok(json!(tour))
}

#[derive(Deserialize)]
pub struct RunHunkBody {
    pub patch: String,
    /// `"accept"` or `"revert"`.
    pub action: String,
    #[serde(default)]
    pub path: Option<String>,
}

/// `POST /api/runs/{id}/hunk` — accept or revert a single diff hunk from ReviewLens 2.0.
pub async fn apply_run_hunk(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<RunHunkBody>,
) -> Reply {
    app.known(&id)?;
    let action = body.action.trim().to_string();
    if !matches!(action.as_str(), "accept" | "revert") {
        return Err(fail(StatusCode::BAD_REQUEST, "action must be `accept` or `revert`"));
    }
    if action == "accept" {
        return ok(json!({ "ok": true, "action": "accept", "path": body.path }));
    }
    if app.is_active(&id) {
        return Err(fail(StatusCode::CONFLICT, "cannot revert a hunk while this run is active"));
    }
    let meta = app.records().meta(&id)?;
    let status = app.records().status(&id)?.unwrap_or(Value::Null);
    let merged = status["merged"].as_bool().unwrap_or(false);
    let branch = meta.and_then(|m| m.branch);
    let project = app.project();
    let patch = body.patch;
    let label_path = body.path.clone().unwrap_or_else(|| "file".into());
    let run_id = id.clone();

    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let lock = crate::engine::project_lock(&project);
        let _guard = lock.lock().unwrap();
        if merged || branch.is_none() || !branch.as_deref().is_some_and(|b| crate::git::branch_exists(&project, b)) {
            crate::git::apply_hunk_patch(&project, &patch, true, false)
                .map_err(|e| format!("{e:#}"))?;
            return Ok(json!({ "ok": true, "action": "revert", "target": "working_tree", "path": label_path }));
        }
        let branch_name = branch.unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "tm-hunk-{}-{}",
            std::process::id(),
            crate::secret::random_hex(3).unwrap_or_else(|_| "wt".into())
        ));
        let add_res = crate::git::add_worktree(&project, &tmp, &branch_name);
        if let Err(err) = add_res {
            return Err(format!("could not open worktree for `{branch_name}`: {err:#}"));
        }
        let work = (|| -> Result<String, String> {
            crate::git::apply_hunk_patch(&tmp, &patch, true, false).map_err(|e| format!("{e:#}"))?;
            crate::git::git(&tmp, &["add", "-A"]).map_err(|e| format!("{e:#}"))?;
            let msg = format!("review({run_id}): revert hunk in {label_path}");
            crate::git::git(&tmp, &["commit", "-q", "-m", &msg]).map_err(|e| format!("{e:#}"))?;
            let new_head = crate::git::head(&tmp).map_err(|e| format!("{e:#}"))?;
            crate::git::git(&project, &["branch", "-f", &branch_name, &new_head])
                .map_err(|e| format!("{e:#}"))?;
            Ok(new_head)
        })();
        let _ = crate::git::remove_worktree(&project, &tmp);
        let new_head = work?;
        Ok(json!({ "ok": true, "action": "revert", "target": "branch", "branch": branch_name, "commit": new_head, "path": label_path }))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| fail(StatusCode::CONFLICT, e))?;

    if let Some(commit) = result["commit"].as_str() {
        let _ = app.live().set_tip(&id, commit);
        app.live().notify_events(&id);
    }
    ok(result)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct StackedPrBody {
    pub draft: Option<bool>,
    pub dry_run: bool,
}

#[derive(serde::Serialize)]
struct StackLayerPlan {
    index: usize,
    name: String,
    branch: String,
    base: String,
    files: Vec<String>,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

/// `POST /api/runs/{id}/pr/stack` — partition a finished run into chained phase/layer stack
/// branches (`base → stack-1 → stack-2 → ...`) and open cross-linked stacked PRs via `gh`.
pub async fn open_stacked_prs(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<StackedPrBody>>,
) -> Reply {
    let run = app.known(&id)?;
    if run.phase != RunPhase::Done {
        return Err(fail(StatusCode::CONFLICT, "stacked PRs can be opened once the run is done"));
    }
    let meta = app
        .records()
        .meta(&id)?
        .ok_or_else(|| fail(StatusCode::CONFLICT, "this run has no branch"))?;
    let (Some(base_sha), Some(run_branch)) = (meta.base.clone(), meta.branch.clone()) else {
        return Err(fail(StatusCode::CONFLICT, "this run has no branch to stack"));
    };
    let head = run_head(&app, &id, &run_branch)
        .ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{run_branch}` is gone and its last commit was not kept")))?;
    let plan = run.plan.clone();
    let prompt = app.request_for(&id)?.prompt;
    let opts = body.map(|b| b.0).unwrap_or_default();
    let draft = opts.draft.unwrap_or(true);
    let dry_run = opts.dry_run;
    let project = app.project();
    let run_id = id.clone();

    let stacked = tokio::task::spawn_blocking(move || -> Result<Vec<StackLayerPlan>, String> {
        // A stack must remove the old path as well as adding the destination of a rename.
        let stats = crate::git::project_numstat(&project, &["--no-renames", &base_sha, &head])
            .map_err(|err| redact(&err.to_string()))?;
        if stats.is_empty() {
            return Err("this run has no file changes to stack".into());
        }

        // Partition by Plan phases when multi-phase, otherwise by Review Tour layers (Contracts -> Core -> UI -> Tests -> Config).
        let mut buckets: Vec<(String, Vec<String>)> = Vec::new();
        if let Some(ref p) = plan
            && p.phases.len() > 1
        {
            let mut by_phase: std::collections::BTreeMap<usize, Vec<String>> = std::collections::BTreeMap::new();
            for (file, _, _) in &stats {
                let mut assigned = None;
                for page in &p.pages {
                    if let Ok(g) = globset::Glob::new(&page.owned_glob)
                        && g.compile_matcher().is_match(file)
                    {
                        assigned = Some(page.phase);
                        break;
                    }
                }
                by_phase.entry(assigned.unwrap_or(0)).or_default().push(file.clone());
            }
            for (phase_idx, files) in by_phase {
                let name = p
                    .phases
                    .get(phase_idx)
                    .map(|ph| ph.id.clone())
                    .unwrap_or_else(|| format!("phase-{}", phase_idx + 1));
                buckets.push((name, files));
            }
        } else {
            let mut by_layer: std::collections::BTreeMap<crate::review_tour::ReviewLayer, Vec<String>> =
                std::collections::BTreeMap::new();
            for (file, _, _) in &stats {
                let layer = crate::review_tour::classify_layer(file, plan.as_ref());
                by_layer.entry(layer).or_default().push(file.clone());
            }
            for (layer, files) in by_layer {
                buckets.push((layer.id().to_string(), files));
            }
        }

        let base_branch = crate::git::current_branch(&project).unwrap_or_else(|| "main".into());
        let title_prefix = prompt
            .as_deref()
            .and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(|l| l.chars().take(52).collect::<String>())
            .unwrap_or_else(|| run_id.clone());

        let total = buckets.len();
        let mut layers: Vec<StackLayerPlan> = Vec::with_capacity(total);
        let mut prev_base = base_branch.clone();
        for (i, (name, files)) in buckets.into_iter().enumerate() {
            let slug: String = name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' })
                .collect();
            let branch = format!("tm/{run_id}/stack-{}-{slug}", i + 1);
            let title = format!("[{}/{}] {title_prefix} ({name})", i + 1, total);
            layers.push(StackLayerPlan {
                index: i + 1,
                name,
                branch: branch.clone(),
                base: prev_base,
                files,
                title,
                url: None,
            });
            prev_base = branch;
        }

        if dry_run {
            return Ok(layers);
        }

        if gh_account(&project)["account"].is_null() {
            return Err("gh is not signed in on this machine".into());
        }

        let lock = crate::engine::project_lock(&project);
        let _guard = lock.lock().unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "tm-stack-{}-{}",
            std::process::id(),
            crate::secret::random_hex(3).unwrap_or_else(|_| "st".into())
        ));
        crate::git::add_worktree(&project, &tmp, &base_sha).map_err(|e| format!("{e:#}"))?;

        let build_result = (|| -> Result<(), String> {
            let mut prev_ref = base_sha.clone();
            for layer in &mut layers {
                crate::git::git(&tmp, &["checkout", "-q", "-B", &layer.branch, &prev_ref])
                    .map_err(|e| format!("{e:#}"))?;
                for file in &layer.files {
                    // Check if file exists in `head`; if deleted in `head`, remove it from stack layer.
                    let exists_in_head = crate::git::git(&tmp, &["cat-file", "-e", &format!("{head}:{file}")]).is_ok();
                    if exists_in_head {
                        crate::git::git(&tmp, &["--literal-pathspecs", "checkout", &head, "--", file])
                            .map_err(|e| format!("{e:#}"))?;
                    } else {
                        let _ = crate::git::git(&tmp, &["--literal-pathspecs", "rm", "-f", "--quiet", "--", file]);
                    }
                }
                crate::git::git(&tmp, &["add", "-A"]).map_err(|e| format!("{e:#}"))?;
                if !crate::git::git(&tmp, &["diff", "--cached", "--name-only"])
                    .unwrap_or_default()
                    .trim()
                    .is_empty()
                {
                    let msg = format!("{} (stack {}/{})", layer.title, layer.index, total);
                    crate::git::git(&tmp, &["commit", "-q", "-m", &msg]).map_err(|e| format!("{e:#}"))?;
                }
                let tip = crate::git::head(&tmp).map_err(|e| format!("{e:#}"))?;
                crate::git::git(&project, &["branch", "-f", &layer.branch, &tip])
                    .map_err(|e| format!("{e:#}"))?;
                git(&project, &["push", "-u", "origin", &layer.branch])?;
                prev_ref = tip;
            }
            Ok(())
        })();

        let _ = crate::git::remove_worktree(&project, &tmp);
        build_result?;

        let stack_table: String = layers
            .iter()
            .map(|l| format!("- Layer {}/{}: `{}` ({} files)", l.index, total, l.branch, l.files.len()))
            .collect::<Vec<_>>()
            .join("\n");

        for layer in &mut layers {
            let pr_body = format!(
                "Part {}/{} of stacked run `{run_id}` (`{}`).\n\n### Stack\n{stack_table}\n",
                layer.index, total, layer.name
            );
            let mut args = vec!["pr", "create"];
            if draft {
                args.push("--draft");
            }
            args.extend([
                "--base",
                &layer.base,
                "--head",
                &layer.branch,
                "--title",
                &layer.title,
                "--body",
                &pr_body,
            ]);
            let out = gh(&project, &args)?;
            let url = out
                .lines()
                .map(str::trim)
                .rfind(|line| line.starts_with("http"))
                .unwrap_or(out.trim())
                .to_string();
            layer.url = Some(url);
        }
        Ok(layers)
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| fail(StatusCode::CONFLICT, e))?;

    if let Some(first_url) = stacked.first().and_then(|l| l.url.as_deref()) {
        app.remember_pr(&id, first_url);
    }
    ok(json!({ "ok": true, "dry_run": dry_run, "layers": stacked }))
}

// Editors.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    /// `code -g file:line:column` and the editors built on it.
    Goto,
    /// `zed file:line:column`.
    Suffix,
    /// `idea --line L --column C file`.
    JetBrains,
    /// `program file`, for an editor this daemon knows nothing more about.
    Plain,
    /// The file manager, at the folder.
    Files,
}

pub struct Editor {
    pub id: &'static str,
    pub name: &'static str,
    pub command: &'static str,
    pub style: Style,
}

const fn editor(id: &'static str, name: &'static str, command: &'static str, style: Style) -> Editor {
    Editor { id, name, command, style }
}

pub const EDITORS: &[Editor] = &[
    editor("cursor", "Cursor", "cursor", Style::Goto),
    editor("trae", "Trae", "trae", Style::Goto),
    editor("kiro", "Kiro", "kiro", Style::Goto),
    editor("vscode", "VS Code", "code", Style::Goto),
    editor("vscode-insiders", "VS Code Insiders", "code-insiders", Style::Goto),
    editor("vscodium", "VSCodium", "codium", Style::Goto),
    editor("zed", "Zed", "zed", Style::Suffix),
    editor("antigravity", "Antigravity", "antigravity", Style::Goto),
    editor("idea", "IntelliJ IDEA", "idea", Style::JetBrains),
    editor("clion", "CLion", "clion", Style::JetBrains),
    editor("goland", "GoLand", "goland", Style::JetBrains),
    editor("pycharm", "PyCharm", "pycharm", Style::JetBrains),
    editor("rustrover", "RustRover", "rustrover", Style::JetBrains),
    editor("webstorm", "WebStorm", "webstorm", Style::JetBrains),
    editor("phpstorm", "PhpStorm", "phpstorm", Style::JetBrains),
    editor("rubymine", "RubyMine", "rubymine", Style::JetBrains),
    editor("rider", "Rider", "rider", Style::JetBrains),
    editor("datagrip", "DataGrip", "datagrip", Style::JetBrains),
    editor("dataspell", "DataSpell", "dataspell", Style::JetBrains),
    editor("aqua", "Aqua", "aqua", Style::JetBrains),
    editor("files", "File manager", if cfg!(target_os = "macos") { "open" } else { "xdg-open" }, Style::Files),
];

/// Where editors are usually installed that a daemon's own `PATH` may leave out.
fn extra_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["/usr/local/bin", "/opt/homebrew/bin", "/snap/bin", "/var/lib/flatpak/exports/bin"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = home() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join("bin"));
    }
    for app in [
        "/Applications/Cursor.app/Contents/Resources/app/bin",
        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin",
        "/Applications/Zed.app/Contents/MacOS",
        "/Applications/VSCodium.app/Contents/Resources/app/bin",
    ] {
        dirs.push(PathBuf::from(app));
    }
    dirs
}

/// A program by name: on `PATH` first, then where editors usually are. A name with a
/// slash is a path (`~/` allowed).
pub fn which(program: &str) -> Option<PathBuf> {
    if let Some(rest) = program.strip_prefix("~/") {
        let path = home()?.join(rest);
        return path.is_file().then_some(path);
    }
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    let on_path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    let names = tm_harness::sandbox::program_names(program);
    on_path.into_iter().chain(extra_dirs()).flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

/// Editors that need a terminal of their own, which a daemon cannot give them.
const TERMINAL_EDITORS: &[&str] = &["vi", "vim", "nvim", "nano", "emacs", "pico", "micro", "hx", "helix", "kak", "ed", "joe", "mcedit"];

/// An editor to launch: where it is, how to give it a file, and why it was chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    pub id: String,
    pub name: String,
    pub program: PathBuf,
    /// Arguments that came with it, such as `$EDITOR`'s `--reuse-window`.
    pub extra: Vec<String>,
    pub style: Style,
    pub terminal: bool,
    /// `settings`, `$VISUAL`, `$EDITOR`, `installed` or `files`.
    pub source: &'static str,
}

fn known(editor: &Editor, program: PathBuf, source: &'static str) -> Chosen {
    Chosen { id: editor.id.into(), name: editor.name.into(), program, extra: vec![], style: editor.style, terminal: false, source }
}

/// An editor named by the settings file, `$VISUAL` or `$EDITOR`: a known id (`cursor`), a
/// command line (`code --reuse-window`), or any program, by name or by path.
pub fn editor_from_value(value: &str, source: &'static str) -> Option<Chosen> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(char::is_control) || value.len() > 300 {
        return None;
    }
    if let Some(editor) = EDITORS.iter().find(|e| e.id == value) {
        return which(editor.command).map(|program| known(editor, program, source));
    }
    let mut words = value.split_whitespace();
    let program_word = words.next()?;
    // Waiting for the editor to close would hold the daemon's request open.
    let extra: Vec<String> = words.filter(|w| !matches!(*w, "-w" | "--wait" | "-W")).map(str::to_string).collect();
    let program = which(program_word)?;
    let base = program.file_name()?.to_string_lossy().into_owned();
    let stem = base.strip_suffix(".exe").unwrap_or(&base);
    if let Some(editor) = EDITORS.iter().find(|e| e.command == stem || e.id == stem) {
        let mut chosen = known(editor, program, source);
        chosen.extra = extra;
        return Some(chosen);
    }
    Some(Chosen {
        id: "custom".into(),
        name: stem.to_string(),
        program,
        extra,
        style: Style::Plain,
        terminal: TERMINAL_EDITORS.contains(&stem),
        source,
    })
}

/// The editor to use when a request names none: the settings file's, then `$VISUAL`, then
/// `$EDITOR` (these two only when a window can open from them), then the first installed of
/// Cursor, VS Code and Zed, then the file manager.
pub fn choose_editor(setting: &str, visual: Option<&str>, editor: Option<&str>) -> Option<Chosen> {
    if let Some(chosen) = editor_from_value(setting, "settings") {
        return Some(chosen);
    }
    for (value, source) in [(visual, "$VISUAL"), (editor, "$EDITOR")] {
        if let Some(chosen) = value.and_then(|v| editor_from_value(v, source)).filter(|c| !c.terminal) {
            return Some(chosen);
        }
    }
    for id in ["cursor", "vscode", "zed"] {
        if let Some(editor) = EDITORS.iter().find(|e| e.id == id)
            && let Some(program) = which(editor.command)
        {
            return Some(known(editor, program, "installed"));
        }
    }
    let files = EDITORS.iter().find(|e| e.id == "files")?;
    which(files.command).map(|program| known(files, program, "files"))
}

fn env_editor(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn current_editor(app: &App) -> Option<Chosen> {
    let setting = app.editor.lock().unwrap().clone();
    choose_editor(&setting, env_editor("VISUAL").as_deref(), env_editor("EDITOR").as_deref())
}

/// The arguments that open `file` (or directory) at a line and column, or show it in its folder.
pub fn editor_args(style: Style, file: &Path, line: Option<u32>, column: Option<u32>, reveal: bool) -> Vec<String> {
    let path = file.display().to_string();
    let is_dir = file.is_dir();
    let at = match (line, column) {
        (Some(line), Some(column)) => format!("{path}:{line}:{column}"),
        (Some(line), None) => format!("{path}:{line}"),
        _ => path.clone(),
    };
    if reveal || style == Style::Files {
        if is_dir && !reveal {
            return vec![path];
        }
        return if cfg!(target_os = "macos") {
            vec!["-R".into(), path]
        } else {
            vec![file.parent().map(|dir| dir.display().to_string()).unwrap_or(path)]
        };
    }
    match style {
        Style::Goto if is_dir && line.is_none() => vec![path],
        Style::Goto => vec!["-g".into(), at],
        Style::Suffix => vec![at],
        Style::JetBrains => {
            let mut args = Vec::new();
            if let Some(line) = line {
                args.extend(["--line".to_string(), line.to_string()]);
            }
            if let Some(column) = column {
                args.extend(["--column".to_string(), column.to_string()]);
            }
            args.push(path);
            args
        }
        Style::Plain => vec![path],
        Style::Files => unreachable!(),
    }
}

pub async fn editors(State(app): State<Arc<App>>) -> Reply {
    let mut list: Vec<Value> = EDITORS
        .iter()
        .map(|e| json!({ "id": e.id, "name": e.name, "command": e.command, "installed": which(e.command).is_some() }))
        .collect();
    let chosen = current_editor(&app);
    // An editor that came from the settings or the environment and is not one of the above.
    if let Some(custom) = chosen.as_ref().filter(|c| c.id == "custom") {
        list.push(json!({ "id": "custom", "name": custom.name, "command": custom.program.display().to_string(), "installed": true, "terminal": custom.terminal }));
    }
    let setting = app.editor.lock().unwrap().clone();
    ok(json!({
        "editors": list,
        "default": chosen.as_ref().map(|c| c.id.as_str()).unwrap_or("files"),
        "source": chosen.as_ref().map(|c| c.source),
        "override": setting,
        "override_found": setting.is_empty() || editor_from_value(&setting, "settings").is_some(),
        "env": { "VISUAL": env_editor("VISUAL"), "EDITOR": env_editor("EDITOR") },
    }))
}

#[derive(Deserialize)]
pub struct OpenBody {
    #[serde(default)]
    path: String,
    #[serde(default)]
    run: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    editor: Option<String>,
    #[serde(default)]
    reveal: bool,
}

fn failed_dependency(message: String, command: &str, path: &str) -> Reply {
    let reply = json!({ "error": message, "command": command, "path": path });
    Ok(axum::response::IntoResponse::into_response((StatusCode::FAILED_DEPENDENCY, Json(reply))))
}

/// Open a file or workspace folder in an editor on this machine, the one that holds the project.
pub async fn open(State(app): State<Arc<App>>, Json(body): Json<OpenBody>) -> Reply {
    let Some(file) = resolve_open_target(&app.project(), &body.path, body.run.as_deref()) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("{} is not a path here", clip_text(&body.path))));
    };
    let full = file.display().to_string();
    let wanted = body.editor.as_deref().filter(|id| !id.is_empty());
    let chosen = if body.reveal {
        let files = EDITORS.iter().find(|e| e.id == "files").expect("the file manager is listed");
        which(files.command).map(|program| known(files, program, "files"))
    } else {
        match wanted {
            None | Some("custom") => current_editor(&app),
            Some(id) => match EDITORS.iter().find(|e| e.id == id) {
                Some(editor) => which(editor.command).map(|program| known(editor, program, "request")),
                None => return Err(fail(StatusCode::BAD_REQUEST, format!("unknown editor `{id}`"))),
            },
        }
    };
    let Some(chosen) = chosen else {
        let name = match wanted {
            Some(id) => EDITORS.iter().find(|e| e.id == id).map(|e| e.command).unwrap_or(id),
            None => "an editor",
        };
        return failed_dependency(format!("`{name}` is not installed on this machine"), name, &full);
    };
    let command = chosen.program.display().to_string();
    if chosen.terminal {
        return failed_dependency(format!("`{}` runs in a terminal; choose a window editor in Settings", chosen.name), &command, &full);
    }
    let mut args = chosen.extra.clone();
    args.extend(editor_args(chosen.style, &file, body.line, body.column, body.reveal));
    let spawned = std::process::Command::new(&chosen.program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            // Reap it whenever it exits, so it does not linger.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            accepted(json!({ "command": command, "editor": chosen.id, "source": chosen.source, "args": args, "path": full }))
        }
        Err(err) => failed_dependency(format!("`{command}` did not start: {err}"), &command, &full),
    }
}

#[derive(Deserialize)]
pub struct PathsBody {
    paths: Vec<String>,
}

pub async fn paths(State(app): State<Arc<App>>, Json(body): Json<PathsBody>) -> Reply {
    let (mut out, mut rel) = (serde_json::Map::new(), serde_json::Map::new());
    for raw in body.paths.into_iter().take(500) {
        let found = resolve(&app.project(), &raw);
        rel.insert(raw.clone(), json!(found.as_ref().map(|path| relative(&app.project(), path))));
        out.insert(raw, json!(found.map(|path| path.display().to_string())));
    }
    ok(json!({ "paths": out, "relative": rel, "project": app.project().display().to_string() }))
}

pub async fn file(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let raw = query.get("path").cloned().unwrap_or_default();
    let project = app.project();
    let payload = tokio::task::spawn_blocking(move || -> Result<Value, ApiError> {
        let Some(file) = resolve(&project, &raw) else {
            return Err(fail(StatusCode::NOT_FOUND, format!("{} is not a file here", clip_text(&raw))));
        };
        if sensitive(&file) {
            return Err(fail(StatusCode::FORBIDDEN, "keys, credentials, environment files and .git are never previewed"));
        }
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        // Only the part that is shown is read, however large the file is.
        let mut bytes = Vec::new();
        {
            use std::io::Read;
            std::fs::File::open(&file)
                .and_then(|f| f.take(PREVIEW_LIMIT).read_to_end(&mut bytes))
                .map_err(|err| fail(StatusCode::NOT_FOUND, err.to_string()))?;
        }
        let cut = &bytes[..];
        if cut.contains(&0) {
            return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "a binary file has no text preview"));
        }
        Ok(json!({
            "path": raw,
            "relative": relative(&project, &file),
            "full": file.display().to_string(),
            "content": String::from_utf8_lossy(cut),
            "truncated": size > PREVIEW_LIMIT,
        }))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    ok(payload)
}

const RAW_FILE_LIMIT: u64 = 16 * 1024 * 1024;

fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => "application/pdf",
        "epub" => "application/epub+zip",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "csv" => "text/csv; charset=utf-8",
        "tsv" => "text/tab-separated-values; charset=utf-8",
        "ipynb" | "json" => "application/json; charset=utf-8",
        "md" | "mdx" | "txt" | "mmd" | "mermaid" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// `GET /api/file/raw?path=<p>` — serves binary or rich media files safely for UI viewers.
pub async fn file_raw(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Response {
    let raw = query.get("path").cloned().unwrap_or_default();
    let project = app.project();
    let res = tokio::task::spawn_blocking(move || -> Result<(&'static str, Vec<u8>), ApiError> {
        let Some(file) = resolve(&project, &raw) else {
            return Err(fail(StatusCode::NOT_FOUND, format!("{} is not a file here", clip_text(&raw))));
        };
        if sensitive(&file) {
            return Err(fail(
                StatusCode::FORBIDDEN,
                "keys, credentials, environment files and .git are never previewed",
            ));
        }
        let meta = match std::fs::metadata(&file) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return Err(fail(StatusCode::BAD_REQUEST, "path is not a file")),
            Err(err) => return Err(fail(StatusCode::NOT_FOUND, err.to_string())),
        };
        if meta.len() > RAW_FILE_LIMIT {
            return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, "file exceeds 16 MiB raw preview limit"));
        }
        let bytes = std::fs::read(&file).map_err(|err| fail(StatusCode::NOT_FOUND, err.to_string()))?;
        Ok((mime_for_path(&file), bytes))
    })
    .await;
    match res {
        Ok(Ok((mime, bytes))) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(err)) => err.into_response(),
        Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub struct SaveFileBody {
    pub path: String,
    pub content: String,
}

/// `POST /api/file` — safe inline file edit restricted strictly to non-sensitive project files.
pub async fn save_file(State(app): State<Arc<App>>, Json(body): Json<SaveFileBody>) -> Reply {
    let raw = body.path.trim().replace('\\', "/");
    if !crate::git::safe_rel(&raw) {
        return Err(fail(StatusCode::BAD_REQUEST, "path must stay inside the project"));
    }
    if body.content.len() as u64 > PREVIEW_LIMIT {
        return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, "file content exceeds 512 KiB limit"));
    }
    if body.content.as_bytes().contains(&0) {
        return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "binary content is not supported"));
    }
    let project = app.project();
    let dest = project.join(&raw);
    if sensitive(&dest) {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "keys, credentials, environment files and .git cannot be edited inline",
        ));
    }
    let policy = crate::policy::Policy::load(&project);
    if let crate::policy::PathVerdict::Denied(reason) = policy.check_path(&raw) {
        return Err(fail(StatusCode::FORBIDDEN, format!("blocked by project policy: {reason}")));
    }
    let bytes_len = body.content.len();
    let rel_for_flow = raw.clone();
    let content = body.content;
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let canon_project = project.real_path().map_err(|e| e.to_string())?;
        let parent = dest.parent().ok_or_else(|| "invalid parent path".to_string())?;
        // Walk up to the nearest existing ancestor and verify no symlink escapes project root.
        let mut probe = parent.to_path_buf();
        while !probe.exists() {
            if let Ok(meta) = std::fs::symlink_metadata(&probe)
                && meta.file_type().is_symlink()
            {
                return Err("refusing to write through a symlink".into());
            }
            if !probe.pop() {
                return Err("path escapes project root".into());
            }
        }
        let canon_ancestor = probe.real_path().map_err(|e| e.to_string())?;
        if !canon_ancestor.starts_with(&canon_project) {
            return Err("path escapes project root".into());
        }
        if !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let canon_parent = parent.real_path().map_err(|e| e.to_string())?;
        if !canon_parent.starts_with(&canon_project) {
            return Err("path escapes project root".into());
        }
        if let Ok(meta) = std::fs::symlink_metadata(&dest)
            && meta.file_type().is_symlink()
        {
            return Err("refusing to write through a symlink".into());
        }
        std::fs::write(&dest, content.as_bytes()).map_err(|e| e.to_string())?;
        let _ = tm_flow::update_files(&project, &[rel_for_flow]);
        Ok(())
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;

    ok(json!({ "ok": true, "path": raw, "bytes": bytes_len }))
}

fn files_value(app: &Arc<App>) -> Value {
    let text = crate::git::git_readonly(&app.project(), &["ls-files", "--cached", "--others", "--exclude-standard"]).unwrap_or_default();
    let list: Vec<&str> = text.lines().take(20_000).collect();
    json!({ "files": list })
}

pub async fn files(State(app): State<Arc<App>>) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let val = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || files_value(&app_bg))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    ok(val)
}

pub async fn files_cached(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let project = app.project();
    // Fast-path ETag from `.git/HEAD` + `.git/index` stamps so 304 returns in <1 ms without spawning `git`.
    let pre_etag = if let (Some(head_st), Some(idx_st)) = (
        quick_file_stamp(&project.join(".git/HEAD")),
        quick_file_stamp(&project.join(".git/index")),
    ) {
        let seed = format!("files:{}:{}:{}:{}:{}", project.display(), head_st.0, head_st.1, idx_st.0, idx_st.1);
        Some(super::content_etag(seed.as_bytes()))
    } else {
        None
    };
    if let Some(ref etag) = pre_etag
        && super::etag_matches(&headers, etag)
    {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, etag.clone()),
                (header::CACHE_CONTROL, "private, no-cache".to_string()),
            ],
        )
            .into_response());
    }
    let ctx = app.ctx();
    let app_bg = app.clone();
    let val = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || files_value(&app_bg))
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some(etag) = pre_etag {
        let bytes = serde_json::to_vec(&val)
            .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok((
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json".to_string()),
                (header::ETAG, etag),
                (header::CACHE_CONTROL, "private, no-cache".to_string()),
            ],
            bytes,
        )
            .into_response());
    }
    json_etag_reply(&headers, val)
}

/// Search the text of the project's files: tracked and untracked, ignoring what git
/// ignores, binary files and anything `sensitive` would hide.
pub async fn grep(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let q = query.get("q").map(|q| q.trim()).unwrap_or("");
    if q.is_empty() {
        return ok(json!({ "hits": [], "truncated": false }));
    }
    if q.len() > 200 {
        return Err(fail(StatusCode::BAD_REQUEST, "search for at most 200 characters"));
    }
    let project = app.project();
    let q = q.to_string();
    let out = tokio::task::spawn_blocking(move || {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&project)
            .args(["grep", "--untracked", "--exclude-standard", "-I", "-n", "--column", "-i", "-F", "--no-color", "-e"])
            .arg(&q)
            .output()
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err}")))?
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot run git: {err}")))?;
    const LIMIT: usize = 400;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut hits = Vec::new();
    let mut truncated = false;
    for line in text.lines() {
        let mut parts = line.splitn(4, ':');
        let (Some(path), Some(n), Some(col), Some(body)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
        if sensitive(Path::new(path)) {
            continue;
        }
        if hits.len() == LIMIT {
            truncated = true;
            break;
        }
        let body: String = body.chars().take(240).collect();
        hits.push(json!({ "path": path, "line": n.parse::<u32>().unwrap_or(0), "column": col.parse::<u32>().unwrap_or(0), "text": redact(&body) }));
    }
    ok(json!({ "hits": hits, "truncated": truncated }))
}

// The live preview.

fn preview_view(app: &App, id: &str) -> Value {
    let status = app.ctx().previews.status(id);
    json!({
        "available": app.ctx().previews.available(),
        "state": status.as_ref().map(|s| s.state).unwrap_or("none"),
        "url": status.as_ref().filter(|s| matches!(s.state, "starting" | "running")).map(|s| s.url.clone()),
        "port": status.as_ref().map(|s| s.port),
        "command": status.as_ref().map(|s| s.command.clone()),
        "reason": status.as_ref().and_then(|s| s.reason.clone()),
        "output": status.as_ref().filter(|s| s.state == "failed").map(|_| app.ctx().previews.output(id)),
        "started": status.as_ref().map(|s| s.started.clone()),
    })
}

pub async fn preview(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(preview_view(&app, &id))
}

fn preview_branch_for_run(app: &App, id: &str, meta: Option<crate::store::Meta>) -> Option<String> {
    let merged = app
        .records()
        .status(id)
        .ok()
        .flatten()
        .and_then(|s| s["merged"].as_bool())
        .unwrap_or(false);
    crate::preview::Previews::resolve_run_branch(
        &app.project(),
        meta.as_ref().and_then(|m| m.branch.as_deref()),
        merged,
    )
}

pub async fn start_preview(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let run = app.known(&id)?;
    let meta = app.records().meta(&id)?;
    if meta.is_none() || matches!(run.phase, RunPhase::Planning | RunPhase::AwaitingApproval) && run.pages.values().all(|p| p.state != tm_core::PageState::Passed) {
        return Err(fail(StatusCode::CONFLICT, "there is nothing to preview until the run has started building"));
    }
    // A run still on its branch is previewed from that branch (a detached checkout, so it
    // works while the run builds: it shows what has passed so far); a merged one from the
    // project.
    let branch = preview_branch_for_run(&app, &id, meta);
    match app.ctx().previews.start(&id, branch.as_deref()).await {
        Ok(_) => accepted(preview_view(&app, &id)),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

pub async fn restart_preview(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let run = app.known(&id)?;
    let meta = app.records().meta(&id)?;
    if meta.is_none() || matches!(run.phase, RunPhase::Planning | RunPhase::AwaitingApproval) && run.pages.values().all(|p| p.state != tm_core::PageState::Passed) {
        return Err(fail(StatusCode::CONFLICT, "there is nothing to preview until the run has started building"));
    }
    let branch = preview_branch_for_run(&app, &id, meta);
    match app.ctx().previews.restart(&id, branch.as_deref()).await {
        Ok(_) => accepted(preview_view(&app, &id)),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

pub async fn stop_preview(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    app.ctx().previews.stop(&id);
    ok(preview_view(&app, &id))
}

fn server_view(app: &App) -> Value {
    let key = crate::preview::PROJECT_SERVER_KEY;
    let status = app.ctx().previews.status(key);
    let project = app.project();
    let detected = app.ctx().previews.detect_project_command().map(|(_, c)| c);
    let extras = crate::project_config::load_extras(&project);
    let running_or_failed = status
        .as_ref()
        .is_some_and(|s| matches!(s.state, "starting" | "running" | "failed"));
    json!({
        "available": app.ctx().previews.available(),
        "state": status.as_ref().map(|s| s.state).unwrap_or("none"),
        "url": status.as_ref().filter(|s| matches!(s.state, "starting" | "running")).map(|s| s.url.clone()),
        "proxy_url": status.as_ref().filter(|s| s.state == "running").map(|_| "/api/server/proxy/"),
        "port": status.as_ref().map(|s| s.port),
        "command": status.as_ref().map(|s| s.command.clone()),
        "detected_command": detected,
        "dir": status.as_ref().map(|s| s.dir.clone()).unwrap_or_else(|| project.display().to_string()),
        "started": status.as_ref().map(|s| s.started.clone()),
        "reason": status.as_ref().and_then(|s| s.reason.clone()),
        "output": if running_or_failed { app.ctx().previews.output(key) } else { String::new() },
        "actions": extras.actions,
        "t3_json_available": crate::project_config::find_t3_json(&project).is_some(),
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct StartServerBody {
    pub command: Option<String>,
    pub port: Option<u16>,
}

/// `GET /api/server` — inspect the workspace dev server status, detected command, and `t3.json`/project scripts.
pub async fn get_server(State(app): State<Arc<App>>) -> Reply {
    ok(server_view(&app))
}

/// `POST /api/server/start` — launch the project dev server (or a custom/script command) in the project root.
pub async fn start_server(
    State(app): State<Arc<App>>,
    body: Option<Json<StartServerBody>>,
) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let key = crate::preview::PROJECT_SERVER_KEY;
    let cmd = body.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let should_restart = cmd.is_some()
        && app
            .ctx()
            .previews
            .status(key)
            .is_some_and(|s| matches!(s.state, "starting" | "running"));
    let res = if should_restart {
        app.ctx().previews.restart_with_command(key, None, cmd, body.port).await
    } else {
        app.ctx().previews.start_with_command(key, None, cmd, body.port).await
    };
    match res {
        Ok(_) => accepted(server_view(&app)),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

/// `POST /api/server/restart` — restart the workspace dev server.
pub async fn restart_server(
    State(app): State<Arc<App>>,
    body: Option<Json<StartServerBody>>,
) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let key = crate::preview::PROJECT_SERVER_KEY;
    let cmd = body.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match app.ctx().previews.restart_with_command(key, None, cmd, body.port).await {
        Ok(_) => accepted(server_view(&app)),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

/// `POST /api/server/stop` — stop the workspace dev server.
pub async fn stop_server(State(app): State<Arc<App>>) -> Reply {
    app.ctx().previews.stop(crate::preview::PROJECT_SERVER_KEY);
    ok(server_view(&app))
}

#[derive(Deserialize, Default)]
pub struct ShipTargetBody {
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub otp: Option<String>,
    #[serde(default)]
    pub allow_dirty: bool,
}

/// `GET /api/ship` — inspect detected package/deploy targets and git readiness.
pub async fn get_ship(State(app): State<Arc<App>>) -> Reply {
    ok(crate::ship::inspect_ship_targets(&app.project()))
}

/// `POST /api/ship/dry-run` — run a non-mutating publish dry-run preflight.
pub async fn ship_dry_run(State(app): State<Arc<App>>, Json(body): Json<ShipTargetBody>) -> Reply {
    match crate::ship::run_ship_dry_run(&app.project(), &body.target).await {
        Ok(res) => ok(res),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

/// `POST /api/ship/publish` — execute an explicitly user-confirmed publish command.
pub async fn ship_publish(State(app): State<Arc<App>>, Json(body): Json<ShipTargetBody>) -> Reply {
    match crate::ship::run_ship_publish(&app.project(), &body.target, body.otp.as_deref(), body.allow_dirty).await {
        Ok(res) => ok(res),
        Err(err) => Err(fail(StatusCode::CONFLICT, format!("{err:#}"))),
    }
}

pub async fn server_proxy_root(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    preview_proxy_inner(app, crate::preview::PROJECT_SERVER_KEY.to_string(), String::new(), query, uri.query().map(str::to_string), headers).await
}

pub async fn server_proxy_path(
    State(app): State<Arc<App>>,
    UrlPath(path): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    preview_proxy_inner(app, crate::preview::PROJECT_SERVER_KEY.to_string(), path, query, uri.query().map(str::to_string), headers).await
}

/// O2: Same-origin proxy for the run's running preview server so Design Mode can inspect,
/// highlight, and capture DOM elements inside the iframe without cross-origin restrictions.
pub async fn preview_proxy_root(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    preview_proxy_inner(app, id, String::new(), query, uri.query().map(str::to_string), headers).await
}

pub async fn preview_proxy_path(
    State(app): State<Arc<App>>,
    UrlPath((id, path)): UrlPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    preview_proxy_inner(app, id, path, query, uri.query().map(str::to_string), headers).await
}

const PREVIEW_PROXY_COOKIE: &str = "tm_prev_proxy";

fn mint_preview_proxy_cookie(app: &App, run_id: &str) -> String {
    let exp = crate::owner_auth::unix_now().saturating_add(3600);
    let payload = format!("{run_id}.{exp}");
    let sig = app.owner_auth.sign_blob("tm-prev-proxy-v1", payload.as_bytes());
    let cookie_path = if run_id == crate::preview::PROJECT_SERVER_KEY {
        "/api/server/proxy".to_string()
    } else {
        format!("/api/runs/{run_id}/preview/proxy")
    };
    format!(
        "{PREVIEW_PROXY_COOKIE}=v1.{payload}.{sig}; Path={cookie_path}; HttpOnly; SameSite=Lax; Max-Age=3600"
    )
}

fn verify_preview_proxy_cookie(app: &App, run_id: &str, headers: &axum::http::HeaderMap) -> bool {
    let Some(hdr) = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(raw) = crate::owner_auth::extract_cookie(hdr, PREVIEW_PROXY_COOKIE) else {
        return false;
    };
    let mut parts = raw.split('.');
    let (Some("v1"), Some(cid), Some(exp_str), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if cid != run_id {
        return false;
    }
    let Ok(exp) = exp_str.parse::<u64>() else {
        return false;
    };
    if exp <= crate::owner_auth::unix_now() {
        return false;
    }
    let payload = format!("{cid}.{exp_str}");
    app.owner_auth.verify_blob("tm-prev-proxy-v1", payload.as_bytes(), sig)
}

async fn preview_proxy_inner(
    app: Arc<App>,
    id: String,
    rel_path: String,
    query: HashMap<String, String>,
    raw_query: Option<String>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let token = super::bearer(&headers).or(query.get("token").map(String::as_str));
    let authed_directly = app.identify_any(&headers, query.get("token").map(String::as_str)).is_some();
    let authed_cookie = verify_preview_proxy_cookie(&app, &id, &headers);
    if !authed_directly && !authed_cookie {
        return fail(StatusCode::UNAUTHORIZED, "a token is required").into_response();
    }
    let project_hint = headers
        .get("x-taskmaster-project")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| query.get("project").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let ctx = if let Some(raw) = project_hint {
        match app.resolve_project_ctx(&raw) {
            Ok(c) => c,
            Err(err) => return err.into_response(),
        }
    } else {
        let cur = app.ctx();
        if cur.previews.status(&id).is_some_and(|s| s.state == "running") {
            cur
        } else {
            app.all_ctxs()
                .into_iter()
                .find(|c| c.previews.status(&id).is_some_and(|s| s.state == "running"))
                .unwrap_or(cur)
        }
    };
    if id != crate::preview::PROJECT_SERVER_KEY
        && super::SCOPED_PROJECT.sync_scope(Arc::clone(&ctx), || app.known(&id)).is_err()
    {
        return fail(StatusCode::NOT_FOUND, "run not found").into_response();
    }
    let Some(status) = ctx.previews.status(&id).filter(|s| s.state == "running") else {
        return fail(StatusCode::CONFLICT, "the preview is not running").into_response();
    };
    let proxy_prefix = if id == crate::preview::PROJECT_SERVER_KEY {
        "/api/server/proxy".to_string()
    } else {
        format!("/api/runs/{id}/preview/proxy")
    };
    let mut response = proxy_to_local_port(
        status.port,
        "GET",
        rel_path,
        raw_query,
        &headers,
        Vec::new(),
        &proxy_prefix,
        token,
    )
    .await;
    if authed_directly
        && let Ok(val) = axum::http::HeaderValue::from_str(&mint_preview_proxy_cookie(&app, &id))
    {
        response.headers_mut().append(axum::http::header::SET_COOKIE, val);
    }
    response
}

#[allow(clippy::too_many_arguments)]
async fn proxy_to_local_port(
    port: u16,
    method: &str,
    rel_path: String,
    raw_query: Option<String>,
    headers: &axum::http::HeaderMap,
    req_body: Vec<u8>,
    proxy_prefix: &str,
    append_token: Option<&str>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let target_path = if rel_path.is_empty() {
        "/".to_string()
    } else if rel_path.starts_with('/') {
        rel_path
    } else {
        format!("/{rel_path}")
    };
    let forwarded_qs: Vec<&str> = raw_query
        .as_deref()
        .unwrap_or("")
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with("token=") && !part.starts_with("project="))
        .collect();
    let request_uri = if forwarded_qs.is_empty() {
        target_path
    } else {
        format!("{target_path}?{}", forwarded_qs.join("&"))
    };
    let mut stream = match tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    {
        Ok(Ok(s)) => s,
        _ => return fail(StatusCode::BAD_GATEWAY, "could not reach the preview server").into_response(),
    };
    let content_type_hdr = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| format!("Content-Type: {ct}\r\n"))
        .unwrap_or_default();
    let content_len_hdr = if !req_body.is_empty() || method == "POST" {
        format!("Content-Length: {}\r\n", req_body.len())
    } else {
        String::new()
    };
    let req_head = format!(
        "{method} {request_uri} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{content_type_hdr}{content_len_hdr}Accept-Encoding: identity\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req_head.as_bytes()).await.is_err()
        || (!req_body.is_empty() && stream.write_all(&req_body).await.is_err())
    {
        return fail(StatusCode::BAD_GATEWAY, "preview write failed").into_response();
    }
    let mut raw = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut raw)).await;
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return fail(StatusCode::BAD_GATEWAY, "malformed preview response").into_response();
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut body = raw[split + 4..].to_vec();
    let mut status_code = StatusCode::OK;
    let mut content_type = "text/html; charset=utf-8".to_string();
    let mut location: Option<String> = None;
    let mut chunked = false;
    for (idx, line) in head.lines().enumerate() {
        if idx == 0 {
            if let Some(code) = line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()) {
                status_code = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-type") {
                content_type = v.trim().to_string();
            } else if k.eq_ignore_ascii_case("location") {
                location = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
        }
    }
    if chunked {
        body = decode_chunked(&body);
    }
    if content_type.to_ascii_lowercase().starts_with("text/html") {
        let html = String::from_utf8_lossy(&body);
        let rewritten_attrs = rewrite_html_root_paths(&html, proxy_prefix);
        let with_base = if rewritten_attrs.contains("<base ") {
            rewritten_attrs
        } else {
            let base = format!("<base href=\"{proxy_prefix}/\">");
            let lower = rewritten_attrs.to_ascii_lowercase();
            if let Some(pos) = lower.find("<head>") {
                format!("{}{}{}", &rewritten_attrs[..pos + 6], base, &rewritten_attrs[pos + 6..])
            } else if let Some(head_start) = lower.find("<head ") {
                if let Some(rel_end) = rewritten_attrs[head_start..].find('>') {
                    let insert_at = head_start + rel_end + 1;
                    format!("{}{}{}", &rewritten_attrs[..insert_at], base, &rewritten_attrs[insert_at..])
                } else {
                    format!("{base}{rewritten_attrs}")
                }
            } else {
                format!("{base}{rewritten_attrs}")
            }
        };
        body = with_base.into_bytes();
    }
    let mut response = (status_code, [(axum::http::header::CONTENT_TYPE, content_type)], body).into_response();
    if let Some(loc) = location {
        let mut rewritten_loc = if loc.starts_with('/') && !loc.starts_with("//") && !loc.starts_with(proxy_prefix) {
            format!("{proxy_prefix}{loc}")
        } else {
            loc
        };
        if rewritten_loc.starts_with(proxy_prefix)
            && let Some(tok) = append_token.filter(|_| !rewritten_loc.contains("token="))
        {
            let sep = if rewritten_loc.contains('?') { '&' } else { '?' };
            rewritten_loc.push_str(&format!("{sep}token={tok}"));
        }
        if let Ok(val) = axum::http::HeaderValue::from_str(&rewritten_loc) {
            response.headers_mut().insert(axum::http::header::LOCATION, val);
        }
    }
    response
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CreatePortalBody {
    pub label: String,
    pub ttl_secs: Option<u64>,
}

/// `POST /api/runs/{id}/preview/portal` — mint an HMAC-signed, revocable preview portal URL.
pub async fn create_preview_portal(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<CreatePortalBody>>,
) -> Reply {
    app.known(&id)?;
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let created = crate::share::create_portal(
        &app.project(),
        &app.owner_auth,
        &id,
        &body.label,
        body.ttl_secs,
    )
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    let base = app
        .owner_auth
        .public_url()
        .unwrap_or_else(|| format!("http://{}", app.addr));
    let url = format!("{}{}", base.trim_end_matches('/'), created.path);
    ok(json!({
        "portal": created.portal,
        "token": created.token,
        "path": created.path,
        "url": url,
    }))
}

/// `GET /api/runs/{id}/preview/portals` — list active preview portals for a run.
pub async fn list_preview_portals(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    app.known(&id)?;
    ok(json!({ "portals": crate::share::list_portals(&app.project(), Some(&id)) }))
}

/// `POST /api/runs/{id}/preview/portals/{portal_id}/revoke` — revoke a preview portal.
pub async fn revoke_preview_portal(
    State(app): State<Arc<App>>,
    UrlPath((_run_id, portal_id)): UrlPath<(String, String)>,
) -> Reply {
    let revoked = crate::share::revoke_portal(&app.project(), &portal_id)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    if !revoked {
        return Err(fail(StatusCode::NOT_FOUND, format!("no active portal `{portal_id}`")));
    }
    ok(json!({ "ok": true, "id": portal_id }))
}

/// Public authenticated preview portal entrypoint (`GET`/`POST /portal/{token}` & `/portal/{token}/{*path}`).
pub async fn portal_proxy_root(
    State(app): State<Arc<App>>,
    UrlPath(token): UrlPath<String>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    portal_proxy_inner(app, token, String::new(), method, uri.query().map(str::to_string), headers, body.to_vec()).await
}

pub async fn portal_proxy_path(
    State(app): State<Arc<App>>,
    UrlPath((token, path)): UrlPath<(String, String)>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    portal_proxy_inner(app, token, path, method, uri.query().map(str::to_string), headers, body.to_vec()).await
}

async fn portal_proxy_inner(
    app: Arc<App>,
    token: String,
    rel_path: String,
    method: axum::http::Method,
    raw_query: Option<String>,
    headers: axum::http::HeaderMap,
    req_body: Vec<u8>,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let Some(portal) = crate::share::verify_portal(&app.project(), &app.owner_auth, &token) else {
        return fail(StatusCode::UNAUTHORIZED, "invalid, expired, or revoked preview portal").into_response();
    };
    let ctx = app
        .all_ctxs()
        .into_iter()
        .find(|c| c.previews.status(&portal.run_id).is_some_and(|s| s.state == "running"))
        .unwrap_or_else(|| app.ctx());
    let Some(status) = ctx.previews.status(&portal.run_id).filter(|s| s.state == "running") else {
        return fail(StatusCode::CONFLICT, "the preview server for this portal is not running").into_response();
    };
    let m = if method == axum::http::Method::POST { "POST" } else { "GET" };
    let prefix = format!("/portal/{token}");
    let mut resp = proxy_to_local_port(status.port, m, rel_path, raw_query, &headers, req_body, &prefix, None).await;
    resp.headers_mut().insert(
        axum::http::header::HeaderName::from_static("x-robots-tag"),
        axum::http::HeaderValue::from_static("noindex, nofollow"),
    );
    resp
}

fn rewrite_html_root_paths(html: &str, proxy_prefix: &str) -> String {
    let mut out = String::with_capacity(html.len() + 128);
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < html.len() {
        let mut matched = false;
        for attr in ["src=\"/", "href=\"/", "action=\"/", "src='/", "href='/", "action='/"] {
            if bytes[i..].starts_with(attr.as_bytes()) {
                let boundary_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'<';
                let after_slash = i + attr.len();
                let is_protocol_rel = html.as_bytes().get(after_slash) == Some(&b'/');
                let already_proxied = html[after_slash - 1..].starts_with("/api/");
                if boundary_ok && !is_protocol_rel && !already_proxied {
                    // Preserve original attribute casing + quote, then insert proxy_prefix before `/`.
                    out.push_str(&html[i..after_slash - 1]);
                    out.push_str(proxy_prefix);
                    out.push('/');
                    i = after_slash;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            if let Some(ch) = html[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    out
}

fn decode_chunked(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let Some(crlf) = input[i..].windows(2).position(|w| w == b"\r\n") else { break };
        let size_str = String::from_utf8_lossy(&input[i..i + crlf]);
        let size_hex = size_str.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else { break };
        i += crlf + 2;
        if size == 0 || i + size > input.len() {
            break;
        }
        out.extend_from_slice(&input[i..i + size]);
        i += size + 2;
    }
    out
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PreviewCaptureBody {
    selector: String,
    outer_html: String,
    #[serde(default)]
    styles: HashMap<String, String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    source_file: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    region: Option<Value>,
    #[serde(default)]
    screenshot_data_url: Option<String>,
}

/// O2: Receive a Design Mode element capture from the preview iframe, resolve its owning worker
/// (from `source_file`, `.map` source maps, route, and `owned_glob`), and return the capture chip.
pub async fn preview_capture(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<PreviewCaptureBody>,
) -> Reply {
    let run = app.known(&id)?;
    let selector = body.selector.trim().chars().take(240).collect::<String>();
    if selector.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "selector is required"));
    }
    let outer_html: String = body.outer_html.trim().chars().take(800).collect();
    let source_file = body
        .source_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_source_map_file(&app.project(), &body.path));
    let (owner, page) = resolve_preview_owner(
        &run,
        source_file.as_deref(),
        body.path.trim(),
        body.text.as_deref().unwrap_or(""),
    );
    ok(json!({
        "owner": owner,
        "page": page,
        "source_file": source_file,
        "selector": selector,
        "outer_html": outer_html,
        "styles": body.styles,
        "path": body.path,
        "note": body.note,
        "region": body.region,
        "screenshot_data_url": body.screenshot_data_url,
    }))
}

fn resolve_source_map_file(project: &Path, route_path: &str) -> Option<String> {
    let clean = route_path.trim_start_matches('/');
    if clean.is_empty() {
        return None;
    }
    let candidate = project.join(format!("{clean}.map"));
    let raw = std::fs::read_to_string(candidate).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    parsed["sources"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        .map(|s| s.trim_start_matches("../").trim_start_matches("./").to_string())
}

fn resolve_preview_owner(
    run: &tm_core::Run,
    source_file: Option<&str>,
    route_path: &str,
    _text: &str,
) -> (String, Option<String>) {
    let Some(plan) = &run.plan else {
        return ("master".to_string(), None);
    };
    if let Some(sf) = source_file {
        for page in &plan.pages {
            if let Ok(glob) = globset::Glob::new(&page.owned_glob)
                && glob.compile_matcher().is_match(sf)
            {
                return (plan.agent_id(page, None), Some(page.id.clone()));
            }
        }
    }
    let normalized_route = if route_path.is_empty() { "/" } else { route_path };
    for page in &plan.pages {
        if page.route == normalized_route || (!page.route.is_empty() && normalized_route.starts_with(&page.route) && page.route != "/") {
            return (plan.agent_id(page, None), Some(page.id.clone()));
        }
    }
    let seg = normalized_route.trim_matches('/').split('/').next().unwrap_or("");
    if !seg.is_empty()
        && let Some(page) = plan.pages.iter().find(|p| p.id.eq_ignore_ascii_case(seg))
    {
        return (plan.agent_id(page, None), Some(page.id.clone()));
    }
    if let Some(first) = plan.pages.first() {
        return (plan.agent_id(first, None), Some(first.id.clone()));
    }
    ("master".to_string(), None)
}

// Approvals.

pub async fn approvals(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let run = query.get("run").map(String::as_str);
    if let Some(run) = run
        && !valid_key(run)
    {
        return Err(fail(StatusCode::BAD_REQUEST, "run is not a run id"));
    }
    let live = app.live();
    let policy = live.approvals.policy();
    ok(json!({ "approvals": live.approvals.list(run), "mode": policy.mode.id(), "timeout_secs": policy.timeout.as_secs() }))
}

pub async fn decide(State(app): State<Arc<App>>, UrlPath((id, decision)): UrlPath<(String, String)>) -> Reply {
    let allow = match decision.as_str() {
        "approve" => true,
        "deny" => false,
        _ => return Err(fail(StatusCode::NOT_FOUND, "answer with approve or deny")),
    };
    let cur = app.live();
    if let Some(view) = cur.approvals.answer(&id, allow, "person") {
        if let Some(run) = view["run"].as_str() {
            cur.notify_events(run);
        }
        return ok(json!({ "id": id, "allowed": allow, "approval": view }));
    }
    for ctx in app.all_ctxs() {
        if let Some(view) = ctx.live.approvals.answer(&id, allow, "person") {
            if let Some(run) = view["run"].as_str() {
                ctx.live.notify_events(run);
            }
            return ok(json!({ "id": id, "allowed": allow, "approval": view }));
        }
    }
    Err(fail(StatusCode::CONFLICT, "that question was already answered, timed out, or its run ended"))
}

// Project worktree config (`taskmaster.yaml`, O1).

fn project_config_view(project: &Path) -> Value {
    let path = project.join(crate::project_config::CONFIG_FILE);
    let extras = crate::project_config::load_extras(project);
    let t3_json = crate::project_config::find_t3_json(project).is_some();
    match crate::project_config::load(project) {
        Ok(Some(loaded)) => json!({
            "exists": true,
            "path": path.display().to_string(),
            "raw": loaded.raw,
            "config": loaded.config,
            "hash": loaded.hash,
            "has_commands": loaded.has_commands,
            "trusted": loaded.trusted,
            "extras": extras,
            "t3_json_available": t3_json,
        }),
        Ok(None) => json!({
            "exists": false,
            "path": path.display().to_string(),
            "trusted": true,
            "has_commands": false,
            "extras": extras,
            "t3_json_available": t3_json,
        }),
        Err(err) => json!({
            "exists": path.is_file(),
            "path": path.display().to_string(),
            "trusted": false,
            "has_commands": true,
            "error": format!("{err:#}"),
            "extras": extras,
            "t3_json_available": t3_json,
        }),
    }
}

pub async fn project_config(State(app): State<Arc<App>>) -> Reply {
    ok(project_config_view(&app.project()))
}

pub async fn get_project_extras(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    ok(json!({
        "extras": crate::project_config::load_extras(&project),
        "t3_json_available": crate::project_config::find_t3_json(&project).is_some(),
    }))
}

pub async fn save_project_extras(
    State(app): State<Arc<App>>,
    Json(body): Json<crate::project_config::ProjectExtras>,
) -> Reply {
    let project = app.project();
    let saved = crate::project_config::save_extras(&project, &body)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!({ "extras": saved }))
}

pub async fn import_t3_actions_route(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let (extras, warnings) = crate::project_config::import_t3_actions_with_warnings(&project)
        .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    ok(json!({ "extras": extras, "warnings": warnings }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RunProjectActionBody {
    pub run_id: Option<String>,
    pub worker_id: Option<String>,
    pub fallback_project_root: bool,
    pub approved_hash: Option<String>,
}

pub async fn run_project_action(
    State(app): State<Arc<App>>,
    UrlPath(action_id): UrlPath<String>,
    body: Option<Json<RunProjectActionBody>>,
) -> Reply {
    let project = app.project();
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let extras = crate::project_config::load_extras(&project);
    let Some(action) = extras.actions.into_iter().find(|a| a.id == action_id) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("project action `{action_id}` not found")));
    };
    let resolved = match super::terms::resolve_terminal_cwd(
        &app,
        body.run_id.as_deref(),
        body.worker_id.as_deref(),
        body.fallback_project_root,
    )? {
        Ok(r) => r,
        Err(missing) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": missing.reason,
                    "code": "worktree_missing",
                    "run_id": missing.run_id,
                    "worker_id": missing.worker_id,
                    "expected_cwd": missing.expected_cwd.display().to_string(),
                    "project_root": missing.project_root.display().to_string(),
                })),
            )
                .into_response());
        }
    };
    let hash = crate::project_config::action_trust_hash(&action.id, &action.command);
    let mut trusted = crate::project_config::is_action_trusted(&project, &action.id, &action.command);
    if !trusted {
        if body.approved_hash.as_deref() == Some(hash.as_str()) {
            let _ = crate::project_config::trust_action(&project, &action.id, &action.command);
            trusted = true;
        } else if body.run_id.is_some() {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!("Approve `{}` before running in {}", action.name, resolved.cwd.display()),
                    "code": "approval_required",
                    "action_id": action.id,
                    "name": action.name,
                    "command": action.command,
                    "cwd": resolved.cwd.display().to_string(),
                    "hash": hash,
                })),
            )
                .into_response());
        }
    }
    let _ = trusted;
    let cwd = resolved.cwd;
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(&action.command)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| fail(StatusCode::GATEWAY_TIMEOUT, "action timed out after 120s"))?
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("failed to run action: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).chars().take(16_000).collect::<String>();
    let stderr = String::from_utf8_lossy(&out.stderr).chars().take(8_000).collect::<String>();
    ok(json!({
        "ok": out.status.success(),
        "exit_code": out.status.code(),
        "action": action.name,
        "cwd": cwd.display().to_string(),
        "stdout": stdout,
        "stderr": stderr,
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RunActionsQuery {
    pub worker_id: Option<String>,
    pub repo_id: Option<String>,
    pub fallback_project_root: bool,
}

fn append_multi_repo_actions(
    project: &Path,
    app: &App,
    run_id: &str,
    repo_id: Option<&str>,
    actions: &mut Vec<crate::project_config::ResolvedAction>,
) {
    let Some(rid) = repo_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let Some(tid) = app.request_for(run_id).ok().and_then(|r| r.multi_repo_task_id) else {
        return;
    };
    let Some(task) = crate::multi_repo::get_task(project, &tid) else {
        return;
    };
    let Some(entry) = task.repos.iter().find(|r| r.id == rid || r.name == rid) else {
        return;
    };
    if let Some(cmd) = entry.test_command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let aid = format!("repo-{}-test", entry.id);
        let hash = crate::project_config::action_trust_hash(&aid, cmd);
        let trusted = crate::project_config::is_action_trusted(project, &aid, cmd);
        actions.insert(
            0,
            crate::project_config::ResolvedAction {
                id: aid,
                name: format!("{} test", entry.name),
                command: cmd.to_string(),
                kind: "finite".into(),
                source: format!("multi_repo:{}", entry.name),
                hash,
                trusted,
                run_on_worktree_create: false,
                run_on_settle: false,
                stop_on_settle: false,
                async_run: false,
                preview_url: None,
                auto_open_preview: false,
            },
        );
    }
    if let Some(cmd) = entry.preview_command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let aid = format!("repo-{}-preview", entry.id);
        let hash = crate::project_config::action_trust_hash(&aid, cmd);
        let trusted = crate::project_config::is_action_trusted(project, &aid, cmd);
        actions.insert(
            0,
            crate::project_config::ResolvedAction {
                id: aid,
                name: format!("{} preview", entry.name),
                command: cmd.to_string(),
                kind: "long_lived".into(),
                source: format!("multi_repo:{}", entry.name),
                hash,
                trusted,
                run_on_worktree_create: false,
                run_on_settle: false,
                stop_on_settle: true,
                async_run: true,
                preview_url: None,
                auto_open_preview: false,
            },
        );
    }
}

/// `GET /api/runs/{id}/actions` — list Test, Preview, and Project Actions resolved against
/// the selected run/worker/repo worktree, plus live & recent PTY action processes.
pub async fn list_run_actions(
    State(app): State<Arc<App>>,
    UrlPath(run_id): UrlPath<String>,
    Query(query): Query<RunActionsQuery>,
) -> Reply {
    let _run = app.known(&run_id)?;
    let project = app.project();
    let resolution = super::terms::resolve_terminal_cwd_for_repo(
        &app,
        Some(&run_id),
        query.worker_id.as_deref(),
        query.repo_id.as_deref(),
        query.fallback_project_root,
    )?;
    let (cwd_opt, cwd_info, worktree_missing) = match resolution {
        Ok(r) => (
            Some(r.cwd.clone()),
            json!({
                "cwd": r.cwd.display().to_string(),
                "source": r.source,
                "fallback_used": r.fallback_used,
                "worker_id": r.worker_id,
                "repo_id": r.repo_id,
            }),
            Value::Null,
        ),
        Err(missing) => (
            None,
            Value::Null,
            json!({
                "code": "worktree_missing",
                "error": missing.reason,
                "run_id": missing.run_id,
                "worker_id": missing.worker_id,
                "expected_cwd": missing.expected_cwd.display().to_string(),
                "project_root": missing.project_root.display().to_string(),
            }),
        ),
    };
    let (mut actions, warnings) = crate::project_config::resolved_actions(&project, cwd_opt.as_deref());
    append_multi_repo_actions(&project, &app, &run_id, query.repo_id.as_deref(), &mut actions);
    let processes = app.terms.list_run_action_processes(&run_id);
    ok(json!({
        "run_id": run_id,
        "target": cwd_info,
        "worktree_missing": worktree_missing,
        "actions": actions,
        "processes": processes,
        "warnings": warnings,
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct TrustRunActionBody {
    pub hash: Option<String>,
    pub worker_id: Option<String>,
    pub repo_id: Option<String>,
}

/// `POST /api/runs/{id}/actions/{action_id}/trust` — approve a specific action command hash.
pub async fn trust_run_action(
    State(app): State<Arc<App>>,
    UrlPath((run_id, action_id)): UrlPath<(String, String)>,
    body: Option<Json<TrustRunActionBody>>,
) -> Reply {
    let _run = app.known(&run_id)?;
    let project = app.project();
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let cwd_opt = super::terms::resolve_terminal_cwd_for_repo(
        &app,
        Some(&run_id),
        body.worker_id.as_deref(),
        body.repo_id.as_deref(),
        true,
    )
        .ok()
        .and_then(Result::ok)
        .map(|r| r.cwd);
    let (mut actions, _) = crate::project_config::resolved_actions(&project, cwd_opt.as_deref());
    append_multi_repo_actions(&project, &app, &run_id, body.repo_id.as_deref(), &mut actions);
    let Some(action) = actions.into_iter().find(|a| a.id == action_id) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("action `{action_id}` not found")));
    };
    if let Some(expected) = body.hash.as_deref()
        && expected != action.hash
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "action command changed since it was inspected; review and approve again",
        ));
    }
    let hash = crate::project_config::trust_action(&project, &action.id, &action.command)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!({ "ok": true, "action_id": action.id, "hash": hash, "trusted": true }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RunRunActionBody {
    pub worker_id: Option<String>,
    pub repo_id: Option<String>,
    pub fallback_project_root: bool,
    pub approved_hash: Option<String>,
}

/// `POST /api/runs/{id}/actions/{action_id}/run` — execute a worktree-scoped Test, Preview,
/// or Project Action on a cancellable PTY after verifying worktree existence and command trust.
pub async fn run_run_action(
    State(app): State<Arc<App>>,
    UrlPath((run_id, action_id)): UrlPath<(String, String)>,
    body: Option<Json<RunRunActionBody>>,
) -> Reply {
    let _run = app.known(&run_id)?;
    let project = app.project();
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let resolved = match super::terms::resolve_terminal_cwd_for_repo(
        &app,
        Some(&run_id),
        body.worker_id.as_deref(),
        body.repo_id.as_deref(),
        body.fallback_project_root,
    )? {
        Ok(r) => r,
        Err(missing) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": missing.reason,
                    "code": "worktree_missing",
                    "run_id": missing.run_id,
                    "worker_id": missing.worker_id,
                    "expected_cwd": missing.expected_cwd.display().to_string(),
                    "project_root": missing.project_root.display().to_string(),
                })),
            )
                .into_response());
        }
    };
    let (mut actions, _) = crate::project_config::resolved_actions(&project, Some(&resolved.cwd));
    append_multi_repo_actions(&project, &app, &run_id, body.repo_id.as_deref(), &mut actions);
    let Some(action) = actions.into_iter().find(|a| a.id == action_id) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("action `{action_id}` not found")));
    };
    if !action.trusted {
        if body.approved_hash.as_deref() == Some(action.hash.as_str()) {
            crate::project_config::trust_action(&project, &action.id, &action.command)
                .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        } else {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!("Approve `{}` before running in {}", action.name, resolved.cwd.display()),
                    "code": "approval_required",
                    "action_id": action.id,
                    "name": action.name,
                    "command": action.command,
                    "cwd": resolved.cwd.display().to_string(),
                    "source": resolved.source,
                    "hash": action.hash,
                })),
            )
                .into_response());
        }
    }
    let kind: &'static str = if action.kind == "long_lived" { "long_lived" } else { "finite" };
    let proc_view = app.terms.spawn_action_pty(super::terms::SpawnActionSpec {
        resolved,
        action_id: action.id,
        action_name: action.name,
        command: action.command,
        kind,
        stop_on_settle: action.stop_on_settle,
        preview_url: action.preview_url,
        auto_open_preview: action.auto_open_preview,
        port: None,
    })?;
    ok(json!({ "process": proc_view }))
}

/// `POST /api/runs/{id}/actions/processes/{proc_id}/stop` — cancel/stop ONLY the targeted process.
pub async fn stop_run_action_process(
    State(app): State<Arc<App>>,
    UrlPath((run_id, proc_id)): UrlPath<(String, String)>,
) -> Reply {
    let _run = app.known(&run_id)?;
    let proc_view = app.terms.stop_run_process(&run_id, &proc_id)?;
    ok(json!({ "process": proc_view }))
}

// ---------------------------------------------------------------------------
// Phase 5: Explicit browser takeover, PR Hub, and Multi-Repo Tasks
// ---------------------------------------------------------------------------

pub async fn preview_control(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let _run = app.known(&id)?;
    ok(json!(app.ctx().previews.control_status(&id)))
}

pub async fn preview_takeover(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let _run = app.known(&id)?;
    let view = app.ctx().previews.request_takeover(&id, Duration::from_secs(3)).await;
    ok(json!(view))
}

pub async fn preview_return(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let _run = app.known(&id)?;
    let view = app.ctx().previews.return_to_agent(&id);
    ok(json!(view))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PreviewAgentActionBody {
    pub action: String,
    pub selector: Option<String>,
    pub expected_epoch: Option<u64>,
}

/// `POST /api/runs/{id}/preview/agent-action` — guarded agent browser action entry point.
/// Rejects stale or post-takeover actions with `409 { code: "user_takeover" }`.
pub async fn preview_agent_action(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<PreviewAgentActionBody>,
) -> Reply {
    let _run = app.known(&id)?;
    match app.ctx().previews.begin_agent_action(&id, body.expected_epoch) {
        Ok((epoch, _guard)) => ok(json!({
            "ok": true,
            "run_id": id,
            "action": body.action,
            "selector": body.selector,
            "epoch": epoch,
        })),
        Err(rej) => Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "error": rej.reason,
                "code": "user_takeover",
                "mode": rej.mode,
                "epoch": rej.epoch,
            })),
        )
            .into_response()),
    }
}

/// `GET /api/prs/hub` — aggregate runs with branches or pull requests, merge readiness
/// (unknown/missing checks are NEVER green), stale-head detection, and watch status.
pub async fn pr_hub(State(app): State<Arc<App>>) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let items = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || {
            let project = app_bg.project();
            let records = app_bg.records();
            let run_ids = records.run_ids().unwrap_or_default();
            let mut items = Vec::new();
            for rid in run_ids {
                let meta = records.meta(&rid).ok().flatten();
                let flags = app_bg.run_flags(&rid);
                let branch = meta.as_ref().and_then(|m| m.branch.clone());
                let prep = load_pr_prep(&project, &rid);
                if branch.is_none() && flags.pr_url.is_none() && prep.is_none() {
                    continue;
                }
                let replayed = app_bg.replay(&rid).ok().flatten();
                let phase = replayed
                    .as_ref()
                    .map(|r| format!("{:?}", r.phase).to_lowercase())
                    .unwrap_or_else(|| "unknown".into());
                let prompt = records.request(&rid).ok().flatten().and_then(|r| r.prompt);
                let title = prep
                    .as_ref()
                    .map(|p| p.title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| prompt.as_deref().and_then(|p| p.lines().next()).map(|l| l.chars().take(80).collect()))
                    .unwrap_or_else(|| rid.clone());
                let head_ref = branch.as_deref().and_then(|b| run_head(&app_bg, &rid, b));
                let current_head_sha = head_ref
                    .as_deref()
                    .and_then(|r| resolve_full_sha(&project, r));
                let stale_head = prep
                    .as_ref()
                    .zip(current_head_sha.as_deref())
                    .is_some_and(|(p, cur)| !p.reviewed_head_sha.is_empty() && p.reviewed_head_sha != cur);
                let watch = crate::pr_loop::get_watch(&rid);
                let readiness = if watch.failing_checks > 0 {
                    crate::pr_loop::MergeReadiness {
                        state: "blocked".into(),
                        passing: 0,
                        failing: watch.failing_checks,
                        pending_or_unknown: 0,
                        reasons: vec![format!("{} failing CI check(s)", watch.failing_checks)],
                    }
                } else {
                    // Never report green unless live checks were explicitly verified passing.
                    crate::pr_loop::evaluate_merge_readiness(&[], &[])
                };
                items.push(json!({
                    "run_id": rid,
                    "branch": branch,
                    "pr_url": flags.pr_url.or_else(|| prep.as_ref().and_then(|p| p.pr_url.clone())),
                    "remote": prep.as_ref().map(|p| p.remote.clone()),
                    "base_branch": prep.as_ref().map(|p| p.base_branch.clone()),
                    "head_sha": current_head_sha,
                    "reviewed_head_sha": prep.as_ref().map(|p| p.reviewed_head_sha.clone()),
                    "stale_head": stale_head,
                    "watching": watch.enabled,
                    "failing_checks": watch.failing_checks,
                    "merge_readiness": readiness,
                    "phase": phase,
                    "title": title,
                    "updated_at": watch.last_checked_at.or_else(|| prep.as_ref().map(|p| p.reviewed_at.clone())),
                }));
            }
            items
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    ok(json!({ "items": items }))
}

pub async fn list_multi_repo_tasks(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let tasks = tokio::task::spawn_blocking(move || crate::multi_repo::list_tasks(&project))
        .await
        .unwrap_or_default();
    ok(json!({ "tasks": tasks }))
}

#[derive(Deserialize)]
pub struct CreateMultiRepoBody {
    pub title: String,
    pub repos: Vec<crate::multi_repo::MultiRepoSpec>,
}

pub async fn create_multi_repo_task(
    State(app): State<Arc<App>>,
    Json(body): Json<CreateMultiRepoBody>,
) -> Reply {
    let project = app.project();
    let task = tokio::task::spawn_blocking(move || {
        crate::multi_repo::create_task(&project, body.title, body.repos)
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
    .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    ok(json!({ "task": task }))
}

pub async fn retry_multi_repo_task(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    let project = app.project();
    let res = tokio::task::spawn_blocking(move || crate::multi_repo::retry_task(&project, &id))
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let Some(task) = res else {
        return Err(fail(StatusCode::NOT_FOUND, "multi-repo task not found"));
    };
    ok(json!({ "task": task }))
}

#[derive(Deserialize)]
pub struct MultiRepoDiffQuery {
    pub repo: String,
}

pub async fn multi_repo_task_diff(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<MultiRepoDiffQuery>,
) -> Reply {
    let project = app.project();
    let repo_id = query.repo.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::multi_repo::repo_diff(&project, &id, &repo_id)
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
    .map_err(|e| fail(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    let status_code = match res.status.as_str() {
        "missing_worktree" => StatusCode::CONFLICT,
        "git_error" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::OK,
    };
    Ok((status_code, Json(json!(res))).into_response())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CleanupMultiRepoBody {
    pub force: bool,
}

pub async fn cleanup_multi_repo_task(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<CleanupMultiRepoBody>>,
) -> Reply {
    let project = app.project();
    let force = body.map(|Json(b)| b.force).unwrap_or(false);
    let res = tokio::task::spawn_blocking(move || crate::multi_repo::cleanup_task(&project, &id, force))
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let Some(result) = res else {
        return Err(fail(StatusCode::NOT_FOUND, "multi-repo task not found"));
    };
    if !result.ok {
        let code = if !result.blocked.is_empty() { "cleanup_blocked" } else { "cleanup_failed" };
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "code": code,
                "error": result
                    .blocked
                    .first()
                    .or_else(|| result.failed.first())
                    .and_then(|r| r.reason.clone())
                    .unwrap_or_else(|| "multi-repo cleanup could not remove all worktrees".into()),
                "task": result.task,
                "removed_worktrees": result.removed_worktrees,
                "removed_branches": result.removed_branches,
                "blocked": result.blocked,
                "failed": result.failed,
                "reports": result.reports,
            })),
        )
            .into_response());
    }
    ok(json!(result))
}

fn multi_repo_pr_prep_path(project: &Path, task_id: &str, repo_id: &str) -> std::path::PathBuf {
    project
        .join(".taskmaster/multi-repo/pr-prep")
        .join(format!("{task_id}-{repo_id}.json"))
}

fn resolve_multi_repo_entry(
    project: &Path,
    task_id: &str,
    repo_id: &str,
) -> Result<(crate::multi_repo::MultiRepoTask, crate::multi_repo::MultiRepoEntry), super::ApiError> {
    let Some(task) = crate::multi_repo::get_task(project, task_id) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("multi-repo task `{task_id}` not found")));
    };
    let Some(entry) = task
        .repos
        .iter()
        .find(|r| r.id == repo_id || r.name == repo_id)
        .cloned()
    else {
        return Err(fail(
            StatusCode::NOT_FOUND,
            format!("repo `{repo_id}` not found in multi-repo task `{task_id}`"),
        ));
    };
    Ok((task, entry))
}

/// `GET /api/multi-repo/tasks/{id}/repos/{repo_id}/pr/prepare` — inspect exact per-repo PR target & head SHA.
pub async fn multi_repo_get_pr_prepare(
    State(app): State<Arc<App>>,
    UrlPath((task_id, repo_id)): UrlPath<(String, String)>,
) -> Reply {
    let project = app.project();
    let (task, entry) = resolve_multi_repo_entry(&project, &task_id, &repo_id)?;
    let prep_file = multi_repo_pr_prep_path(&project, &task.id, &entry.id);
    let repo_dir = std::path::PathBuf::from(&entry.repo_path);
    let branch = entry.branch.clone();
    let suggested_remote = entry.remote.clone();
    let suggested_base = entry.publish_target.clone();
    let default_title = format!("{}: {}", entry.name, task.title);
    let default_body = format!(
        "Multi-repo task `{}` ({})\n- repo: `{}`\n- base: `{}` ({})\n- branch: `{}`\n",
        task.id,
        task.title,
        entry.name,
        entry.base_branch,
        if entry.base_sha.is_empty() { "unknown" } else { entry.base_sha.as_str() },
        entry.branch
    );
    let payload = tokio::task::spawn_blocking(move || {
        let remotes = list_git_remotes(&repo_dir);
        let branches = list_git_branches(&repo_dir);
        let current_head_sha = resolve_full_sha(&repo_dir, &branch).unwrap_or_default();
        let prep = load_pr_prep_at(&prep_file);
        let stale_head = prep
            .as_ref()
            .is_some_and(|p| !current_head_sha.is_empty() && p.reviewed_head_sha != current_head_sha);
        let remote_choice = prep
            .as_ref()
            .map(|p| p.remote.clone())
            .filter(|r| !r.is_empty())
            .or_else(|| suggested_remote.filter(|r| !r.trim().is_empty()))
            .or_else(|| if remotes.len() == 1 { remotes.first().cloned() } else { None });
        let suggested_target_repo = remote_choice
            .as_deref()
            .map(|r| remote_target_repo(&repo_dir, r))
            .filter(|s| !s.is_empty());
        json!({
            "task_id": task.id,
            "repo_id": entry.id,
            "repo_name": entry.name,
            "branch": branch,
            "base_sha": entry.base_sha,
            "remotes": remotes,
            "branches": branches,
            "current_head_sha": current_head_sha,
            "suggested_remote": remote_choice,
            "suggested_target_repo": suggested_target_repo,
            "suggested_base": suggested_base,
            "suggested_destination_branch": branch,
            "default_title": default_title,
            "default_body": default_body,
            "prep": prep,
            "stale_head": stale_head,
        })
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?;
    ok(payload)
}

/// `POST /api/multi-repo/tasks/{id}/repos/{repo_id}/pr/prepare` — persist exact reviewed SHA & publish target for one repo.
pub async fn multi_repo_save_pr_prepare(
    State(app): State<Arc<App>>,
    UrlPath((task_id, repo_id)): UrlPath<(String, String)>,
    Json(mut body): Json<SavePrPrepBody>,
) -> Reply {
    let project = app.project();
    let (task, entry) = resolve_multi_repo_entry(&project, &task_id, &repo_id)?;
    if body.remote.as_deref().map(str::trim).unwrap_or("").is_empty()
        && let Some(rem) = entry.remote.as_deref().filter(|s| !s.trim().is_empty())
    {
        body.remote = Some(rem.to_string());
    }
    if body.base_branch.as_deref().map(str::trim).unwrap_or("").is_empty()
        && let Some(target) = entry.publish_target.as_deref().filter(|s| !s.trim().is_empty())
    {
        body.base_branch = Some(target.to_string());
    }
    let prep_file = multi_repo_pr_prep_path(&project, &task.id, &entry.id);
    let repo_dir = std::path::PathBuf::from(&entry.repo_path);
    let branch = entry.branch.clone();
    let default_title = format!("{}: {}", entry.name, task.title);
    let default_body = format!("Multi-repo task `{}` for repo `{}`", task.id, entry.name);
    let saved = tokio::task::spawn_blocking(move || {
        save_pr_prep_blocking(&repo_dir, &prep_file, &branch, &branch, &default_title, &default_body, body)
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
    .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    ok(json!({ "prep": saved, "stale_head": false, "repo_id": entry.id, "repo_name": entry.name }))
}

/// `POST /api/multi-repo/tasks/{id}/repos/{repo_id}/pr` — explicitly publish one repo's exact reviewed SHA!
pub async fn multi_repo_open_pr(
    State(app): State<Arc<App>>,
    UrlPath((task_id, repo_id)): UrlPath<(String, String)>,
    body: Option<Json<OpenPrBody>>,
) -> Reply {
    let project = app.project();
    let (task, entry) = resolve_multi_repo_entry(&project, &task_id, &repo_id)?;
    let custom = body.map(|Json(b)| b).unwrap_or_default();
    let prep_file = multi_repo_pr_prep_path(&project, &task.id, &entry.id);
    let repo_dir = std::path::PathBuf::from(&entry.repo_path);
    let branch = entry.branch.clone();
    let default_title = format!("{}: {}", entry.name, task.title);
    let default_body = format!("Multi-repo task `{}` for repo `{}`", task.id, entry.name);
    let outcome = tokio::task::spawn_blocking(move || {
        publish_exact_pr_blocking(
            &repo_dir,
            &prep_file,
            &branch,
            &branch,
            &default_title,
            &default_body,
            custom,
        )
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?;
    match outcome {
        ExactPrOutcome::Ok {
            url,
            reused,
            target_repo,
            remote,
            base_branch,
            destination_branch,
            head_sha,
        } => {
            if !reused {
                let dedupe = format!("pr_opened:{}:{}:{url}", task.id, entry.id);
                super::ops::fire_event_workflows(
                    &app,
                    "pr_opened",
                    &dedupe,
                    json!({
                        "task_id": task.id,
                        "repo_id": entry.id,
                        "repo_name": entry.name,
                        "url": url,
                        "target_repo": target_repo,
                        "remote": remote,
                        "base_branch": base_branch,
                        "destination_branch": destination_branch,
                        "head_sha": head_sha,
                    }),
                )
                .await;
            }
            ok(json!({
                "task_id": task.id,
                "repo_id": entry.id,
                "repo_name": entry.name,
                "url": url,
                "reused": reused,
                "target_repo": target_repo,
                "remote": remote,
                "base_branch": base_branch,
                "destination_branch": destination_branch,
                "head_sha": head_sha,
            }))
        }
        ExactPrOutcome::StaleHead {
            reviewed_head_sha,
            current_head_sha,
        } => Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "code": "stale_head",
                "error": format!(
                    "Head moved after review for `{}` ({} -> {}). Re-review the updated diff and re-confirm before publishing.",
                    entry.name,
                    &reviewed_head_sha[..reviewed_head_sha.len().min(8)],
                    &current_head_sha[..current_head_sha.len().min(8)],
                ),
                "task_id": task.id,
                "repo_id": entry.id,
                "branch": entry.branch,
                "reviewed_head_sha": reviewed_head_sha,
                "current_head_sha": current_head_sha,
            })),
        )
            .into_response()),
        ExactPrOutcome::Err(msg) => Err(fail(StatusCode::CONFLICT, msg)),
    }
}

#[derive(Deserialize, Default)]
pub struct TrustProjectBody {
    pub hash: Option<String>,
}

pub async fn trust_project_config(
    State(app): State<Arc<App>>,
    body: Option<Json<TrustProjectBody>>,
) -> Reply {
    let project = app.project();
    let Some(loaded) = crate::project_config::load(&project)
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?
    else {
        return Err(fail(StatusCode::NOT_FOUND, "taskmaster.yaml does not exist in this project"));
    };
    if let Some(expected) = body.and_then(|Json(b)| b.hash)
        && expected != loaded.hash
    {
        return Err(fail(StatusCode::CONFLICT, "taskmaster.yaml changed since it was read; review and approve again"));
    }
    crate::project_config::trust(&project, &loaded.hash)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    ok(project_config_view(&project))
}

#[derive(Deserialize, Default)]
pub struct GenerateProjectBody {
    #[serde(default)]
    pub overwrite: bool,
}

pub async fn generate_project_config(
    State(app): State<Arc<App>>,
    body: Option<Json<GenerateProjectBody>>,
) -> Reply {
    let project = app.project();
    let path = project.join(crate::project_config::CONFIG_FILE);
    let overwrite = body.map(|Json(b)| b.overwrite).unwrap_or(false);
    if path.is_file() && !overwrite {
        return Err(fail(StatusCode::CONFLICT, "taskmaster.yaml already exists"));
    }
    let content = crate::project_config::generate_from_project(&project);
    std::fs::write(&path, &content)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot write taskmaster.yaml: {err}")))?;
    if let Ok(Some(loaded)) = crate::project_config::load(&project)
        && loaded.has_commands
    {
        let _ = crate::project_config::trust(&project, &loaded.hash);
    }
    ok(project_config_view(&project))
}

/// `GET /api/hooks` — list deterministic lifecycle hooks declared in `taskmaster.yaml`.
pub async fn list_hooks(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    match crate::project_config::load(&project) {
        Ok(Some(loaded)) => ok(json!({
            "exists": true,
            "trusted": loaded.trusted,
            "hash": loaded.hash,
            "hooks": loaded.config.hooks,
        })),
        Ok(None) => ok(json!({
            "exists": false,
            "trusted": true,
            "hash": null,
            "hooks": [],
        })),
        Err(err) => Err(fail(StatusCode::BAD_REQUEST, format!("{err:#}"))),
    }
}

#[derive(Deserialize)]
pub struct TestHookBody {
    pub event: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
}

/// `POST /api/hooks/test` — execute matching trusted lifecycle hooks for one event against the project.
pub async fn test_hooks(State(app): State<Arc<App>>, Json(body): Json<TestHookBody>) -> Reply {
    let project = app.project();
    let loaded = crate::project_config::load(&project)
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "taskmaster.yaml not found"))?;
    let event = body.event.trim().to_string();
    let tool = body.tool.clone();
    let target = body.target.clone();
    let outcomes = tokio::task::spawn_blocking(move || {
        crate::hooks::run_hooks(
            &loaded,
            &crate::hooks::HookContext {
                worktree: &project,
                run_id: "hook-test",
                event: &event,
                tool: tool.as_deref(),
                target: target.as_deref(),
            },
        )
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
    .map_err(|err| fail(StatusCode::FORBIDDEN, format!("{err:#}")))?;
    let blocked = outcomes.iter().any(|o| o.blocked);
    ok(json!({ "blocked": blocked, "outcomes": outcomes }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SettingsBody {
    approvals: Option<String>,
    approval_timeout_secs: Option<u64>,
    /// O8: let the master answer a worker's low-risk question first.
    approvals_master_answers: Option<bool>,
    /// An editor id, a program name or path, or empty to go back to `$VISUAL`, `$EDITOR` and what is installed.
    editor: Option<String>,
    /// Role choices for new runs: any of `{worker, mid, master, reviewer, verifier}`, each a
    /// harness id. Roles left out keep what was saved; an empty string forgets a choice.
    roles: Option<serde_json::Map<String, Value>>,
    /// Model per role; `null` is the provider's default.
    models: Option<crate::Models>,
    /// The mid-tier checker on or off.
    checker: Option<bool>,
    /// Code Mode on or off.
    code_mode: Option<bool>,
    /// The workers' sandbox: `{shell?, package_indexes?}`.
    sandbox: Option<SandboxBody>,
    /// Anonymous counts. Off until set.
    telemetry: Option<bool>,
    /// Seconds one agent call may run; 0 is no limit.
    agent_timeout_secs: Option<u64>,
    /// Seconds an idle warm session is kept before detaching (O7); 0 disables idle release.
    warm_idle_secs: Option<u64>,
    /// Effort-based thinking routing on or off.
    effort_routing: Option<bool>,
    /// Opt-in OAuth usage polling (O4). Off by default.
    usage_oauth_polling: Option<bool>,
    /// A8: minutes a merged run stays out before it settles itself.
    settle_after_merge_mins: Option<u32>,
    /// A8: days with no activity before a finished run settles itself; 0 is off.
    settle_idle_days: Option<u32>,
    /// A5 (Labs): suggest the next message after a turn.
    labs_suggest_next: Option<bool>,
    /// Brownfield scope-scout extractor: `{enabled?, min_files?}`.
    scout: Option<ScoutBody>,
    /// True RSI: `{ask_on_error?, repo?}`.
    rsi: Option<RsiBody>,
}

#[derive(Deserialize)]
pub struct RsiBody {
    ask_on_error: Option<bool>,
    repo: Option<String>,
}

#[derive(Deserialize)]
pub struct ScoutBody {
    enabled: Option<bool>,
    min_files: Option<usize>,
}

#[derive(Deserialize)]
pub struct SandboxBody {
    shell: Option<bool>,
    package_indexes: Option<bool>,
}

/// Change the approval policy now and keep it in the settings file that is in use (or
/// the project's, when there is none), leaving every other part of that file alone.
pub async fn update_settings(State(app): State<Arc<App>>, Json(body): Json<SettingsBody>) -> Reply {
    let mut policy = app.live().approvals.policy();
    let mut changes = serde_json::Map::new();
    if let Some(mode) = &body.approvals {
        policy.mode = crate::approvals::Mode::parse(mode)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "approvals is always, risky or never"))?;
        changes.insert("mode".into(), json!(policy.mode.id()));
    }
    if let Some(secs) = body.approval_timeout_secs {
        if !(1..=86_400).contains(&secs) {
            return Err(fail(StatusCode::BAD_REQUEST, "approval_timeout_secs is between 1 and 86400"));
        }
        policy.timeout = Duration::from_secs(secs);
        changes.insert("timeout_secs".into(), json!(secs));
    }
    if let Some(on) = body.approvals_master_answers {
        changes.insert("master_answers".into(), json!(on));
    }
    if let Some(editor) = &body.editor {
        let editor = editor.trim();
        if !editor.is_empty() && editor_from_value(editor, "settings").is_none() {
            return Err(fail(StatusCode::BAD_REQUEST, format!("`{editor}` is not an editor installed on this machine")));
        }
        save_setting(&app.project(), "editor", json!(editor)).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        *app.editor.lock().unwrap() = editor.to_string();
    }
    if body.roles.is_some() || body.models.is_some() {
        let mut saved = crate::settings::Settings::load(&app.project()).unwrap_or_default();
        let mut roles = crate::settings::Settings::saved_roles(&app.project());
        if let Some(chosen) = body.roles {
            for (role, value) in chosen {
                if !crate::Roles::NAMES.contains(&role.as_str()) {
                    return Err(fail(StatusCode::BAD_REQUEST, format!("`{role}` is not a role: use one of {}", crate::Roles::NAMES.join(", "))));
                }
                let id = value.as_str().unwrap_or("").trim().to_string();
                if id.is_empty() {
                    roles.remove(&role);
                    continue;
                }
                if !tm_harness::HARNESSES.contains(&id.as_str()) {
                    return Err(fail(StatusCode::BAD_REQUEST, format!("unknown harness `{id}`: use one of {}", tm_harness::HARNESSES.join(", "))));
                }
                roles.insert(role, json!(id));
            }
        }
        if let Some(models) = body.models {
            saved.models = models;
        }
        // The roles object is written whole, so a forgotten choice is gone from the file.
        set_setting(&app.project(), "roles", Value::Object(roles))
            .and_then(|()| save_setting(&app.project(), "models", json!(saved.models)))
            .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(sandbox) = &body.sandbox {
        let mut changes = serde_json::Map::new();
        if let Some(on) = sandbox.shell {
            changes.insert("shell".into(), json!(on));
        }
        if let Some(on) = sandbox.package_indexes {
            changes.insert("package_indexes".into(), json!(on));
        }
        save_setting(&app.project(), "sandbox", Value::Object(changes)).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.code_mode {
        save_setting(&app.project(), "code_mode", json!({ "enabled": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.checker {
        save_setting(&app.project(), "checker", json!({ "enabled": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.telemetry {
        save_setting(&app.project(), "telemetry", json!({ "enabled": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(secs) = body.agent_timeout_secs {
        if secs != 0 && !(60..=24 * 3600).contains(&secs) {
            return Err(fail(StatusCode::BAD_REQUEST, "the agent time limit is 0 (no limit), or 60 to 86400 seconds"));
        }
        save_setting(&app.project(), "agents", json!({ "timeout_secs": secs })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(secs) = body.warm_idle_secs {
        if secs > 24 * 3600 {
            return Err(fail(StatusCode::BAD_REQUEST, "warm_idle_secs is at most 86400"));
        }
        save_setting(&app.project(), "agents", json!({ "warm_idle_secs": secs })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.effort_routing {
        save_setting(&app.project(), "agents", json!({ "effort_routing": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.labs_suggest_next {
        save_setting(&app.project(), "labs", json!({ "suggest_next": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(mins) = body.settle_after_merge_mins {
        if mins > 30 * 24 * 60 {
            return Err(fail(StatusCode::BAD_REQUEST, "settle_after_merge_mins is at most 43200 (30 days)"));
        }
        save_setting(&app.project(), "settle", json!({ "after_merge_mins": mins })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(days) = body.settle_idle_days {
        if days > 365 {
            return Err(fail(StatusCode::BAD_REQUEST, "settle_idle_days is at most 365"));
        }
        save_setting(&app.project(), "settle", json!({ "idle_days": days })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(on) = body.usage_oauth_polling {
        save_setting(&app.project(), "usage", json!({ "oauth_polling": on })).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    if let Some(scout) = &body.scout {
        let mut scout_changes = serde_json::Map::new();
        if let Some(on) = scout.enabled {
            scout_changes.insert("enabled".into(), json!(on));
        }
        if let Some(min_files) = scout.min_files {
            if !(1..=10_000).contains(&min_files) {
                return Err(fail(StatusCode::BAD_REQUEST, "scout.min_files is between 1 and 10000"));
            }
            scout_changes.insert("min_files".into(), json!(min_files));
        }
        if !scout_changes.is_empty() {
            save_setting(&app.project(), "scout", Value::Object(scout_changes))
                .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        }
    }
    if let Some(rsi) = &body.rsi {
        let mut rsi_changes = serde_json::Map::new();
        if let Some(on) = rsi.ask_on_error {
            rsi_changes.insert("ask_on_error".into(), json!(on));
        }
        if let Some(repo) = &rsi.repo {
            let trimmed = repo.trim();
            if trimmed.is_empty() {
                rsi_changes.insert("repo".into(), json!(""));
            } else {
                let clean = crate::rsi::validate_repo(trimmed)
                    .map_err(|msg| fail(StatusCode::BAD_REQUEST, msg))?;
                rsi_changes.insert("repo".into(), json!(clean));
            }
        }
        if !rsi_changes.is_empty() {
            save_setting(&app.project(), "rsi", Value::Object(rsi_changes))
                .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        }
    }
    if !changes.is_empty() {
        save_setting(&app.project(), "approvals", Value::Object(changes)).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        app.set_approvals_policy_all(policy);
    }
    settings(State(app)).await
}

pub(super) use crate::settings::{save_setting, set_setting, settings_file};

pub async fn settings(State(app): State<Arc<App>>) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let payload = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || {
            let project = app_bg.project();
            let project_config = project.join(".taskmaster/config.json");
            let home_config = home().map(|h| h.join(".taskmaster/config.json"));
            let config = [Some(project_config.clone()), home_config]
                .into_iter()
                .flatten()
                .find(|path| path.is_file())
                .map(|path| path.display().to_string());
            let role_defaults = crate::settings::Settings::load(&project).unwrap_or_default();
            json!({
                "project": project.display().to_string(),
                "workspace": app_bg.workspace.display().to_string(),
                "branch": crate::git::current_branch(&project),
                "dictionary": app_bg.dictionary().display().to_string(),
                "commons": app_bg.commons().display().to_string(),
                "commons_remote": app_bg.remote.is_some(),
                "config": config,
                "config_default": project_config.display().to_string(),
                "store": if app_bg.store.is_some() { "sqlite" } else { "files" },
                // Only what the person chose. A role missing here has no provider yet.
                "roles": crate::settings::Settings::saved_roles(&project),
                "models": role_defaults.models,
                "checker": { "enabled": role_defaults.checker.enabled },
                "computer_use": role_defaults.computer_use || crate::computer_use::computer_use_env_enabled(),
                "code_mode": { "enabled": role_defaults.code_mode.enabled },
                "sandbox": {
                    "shell": role_defaults.sandbox.shell,
                    "package_indexes": role_defaults.sandbox.package_indexes,
                    // Whether this machine can give a worker a sandboxed shell at all.
                    "available": tm_harness::sandbox::bwrap_usable(),
                },
                "telemetry": { "enabled": role_defaults.telemetry.enabled },
                "agents": {
                    "timeout_secs": role_defaults.agents.timeout_secs,
                    "warm_idle_secs": role_defaults.agents.warm_idle_secs,
                    "effort_routing": role_defaults.agents.effort_routing,
                },
                "usage": {
                    "oauth_polling": role_defaults.usage.oauth_polling,
                },
                "labs": { "suggest_next": role_defaults.labs.suggest_next },
                "settle": {
                    "after_merge_mins": role_defaults.settle.after_merge_mins,
                    "idle_days": role_defaults.settle.idle_days,
                },
                "web_access": {
                    "enabled": role_defaults.web_access.enabled,
                    "provider": role_defaults.web_access.provider_norm(),
                    "endpoint": role_defaults.web_access.endpoint,
                    "has_api_key": crate::web_access::load_api_key(&crate::web_access::default_vault(), &role_defaults.web_access.provider_norm()).is_some(),
                    "roles": role_defaults.web_access.roles,
                    "allowlist": role_defaults.web_access.allowlist,
                    "planner_max_searches": role_defaults.web_access.planner_max_searches,
                    "planner_max_fetches": role_defaults.web_access.planner_max_fetches,
                    "worker_max_fetches": role_defaults.web_access.worker_max_fetches,
                    "native_search_max_planner": role_defaults.web_access.native_search_max_planner,
                    "native_search_max_worker": role_defaults.web_access.native_search_max_worker,
                    "max_fetch_bytes": role_defaults.web_access.max_fetch_bytes,
                    "cache_ttl_secs": role_defaults.web_access.cache_ttl_secs,
                    "cache_max_mb": role_defaults.web_access.cache_max_mb,
                },
                "scout": {
                    "enabled": role_defaults.scout.enabled,
                    "min_files": role_defaults.scout.min_files,
                },
                "rsi": {
                    "ask_on_error": role_defaults.rsi.ask_on_error,
                    "repo": crate::rsi::target_repo(&role_defaults, None).unwrap_or_else(|_| crate::rsi::DEFAULT_REPO.into()),
                },
                "editor": *app_bg.editor.lock().unwrap(),
                "approvals": {
                    "mode": app_bg.live().approvals.policy().mode.id(),
                    "timeout_secs": app_bg.live().approvals.policy().timeout.as_secs(),
                    "master_answers": role_defaults.approvals.master_answers,
                },
                "machine": machine(),
                "version": env!("CARGO_PKG_VERSION"),
            })
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    ok(payload)
}

const SETTING_KEYS: &[&str] = &[
    "store", "auth", "commons", "approvals", "preview", "search", "editor", "roles", "models", "checker", "code_mode", "telemetry", "agents", "sandbox", "web_access", "scout", "rsi",
];

/// Tokens are not part of an export. Host connections live in another file and stay there.
fn redact_export(value: &mut Value) {
    if let Some(commons) = value.get_mut("commons").and_then(Value::as_object_mut)
        && commons.get("token").and_then(Value::as_str).is_some_and(|token| !token.is_empty())
    {
        commons.insert("token".into(), json!(""));
    }
    if let Some(web) = value.get_mut("web_access").and_then(Value::as_object_mut) {
        web.remove("api_key");
    }
}

pub async fn export_settings(State(app): State<Arc<App>>) -> Reply {
    let file = settings_file(&app.project());
    let mut value = std::fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_else(|| json!({}));
    if !value.is_object() {
        value = json!({});
    }
    redact_export(&mut value);
    ok(json!({
        "settings": value,
        "note": "Tokens are left out. Host connections are kept in their own file and are not here.",
    }))
}

pub async fn import_settings(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Reply {
    let incoming = body.get("settings").cloned().unwrap_or(body);
    let Some(object) = incoming.as_object() else {
        return Err(fail(StatusCode::BAD_REQUEST, "settings import is a JSON object"));
    };
    for key in object.keys() {
        if !SETTING_KEYS.contains(&key.as_str()) {
            return Err(fail(StatusCode::BAD_REQUEST, format!("`{key}` is not a settings field")));
        }
    }
    if let Some(mode) = object.get("approvals").and_then(|v| v.get("mode")).and_then(|v| v.as_str())
        && crate::approvals::Mode::parse(mode).is_none()
    {
        return Err(fail(StatusCode::BAD_REQUEST, "approvals.mode is always, risky or never"));
    }
    if let Some(roles) = object.get("roles").and_then(Value::as_object) {
        for (role, value) in roles {
            if !crate::Roles::NAMES.contains(&role.as_str()) {
                return Err(fail(StatusCode::BAD_REQUEST, format!("`{role}` is not a role")));
            }
            let id = value.as_str().unwrap_or("").trim();
            if !id.is_empty() && !tm_harness::HARNESSES.contains(&id) {
                return Err(fail(StatusCode::BAD_REQUEST, format!("unknown harness `{id}`")));
            }
        }
    }
    for (key, value) in object {
        set_setting(&app.project(), key, value.clone()).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    apply_live_settings(&app)?;
    settings(State(app)).await
}

pub async fn reset_settings(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let defaults = [
        ("roles", json!({})),
        ("models", json!({})),
        ("editor", json!("")),
        ("approvals", json!({ "mode": "never", "timeout_secs": 600 })),
        ("checker", json!({ "enabled": false })),
        ("code_mode", json!({ "enabled": true })),
        ("telemetry", json!({ "enabled": false })),
        ("agents", json!({ "timeout_secs": crate::settings::DEFAULT_AGENT_SECS })),
        ("sandbox", json!({ "shell": true, "package_indexes": true })),
        ("web_access", serde_json::to_value(crate::web_access::WebAccessSettings::default()).unwrap_or_else(|_| json!({}))),
    ];
    for (key, value) in defaults {
        set_setting(&project, key, value).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    apply_live_settings(&app)?;
    crate::log::note("settings reset");
    settings(State(app)).await
}

fn apply_live_settings(app: &App) -> Result<(), ApiError> {
    let loaded = crate::settings::Settings::load(&app.project()).unwrap_or_default();
    let policy = loaded.approval_policy().map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    app.set_approvals_policy_all(policy);
    *app.editor.lock().unwrap() = loaded.editor;
    Ok(())
}

pub async fn logs(State(_app): State<Arc<App>>) -> Reply {
    let (path, lines) = crate::log::tail(200);
    ok(json!({ "path": path, "lines": lines }))
}

/// What this machine can run at once. Every worker is a local agent CLI with its own
/// process tree, so the ceiling is the smaller of the cores and the free memory, at about
/// one gigabyte a worker.
pub fn machine() -> Value {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let free_gb = free_memory_bytes().map(|bytes| bytes / (1 << 30));
    let by_memory = free_gb.map(|gb| gb as usize).unwrap_or(cpus);
    let max_parallel = cpus.min(by_memory).clamp(1, 32);
    json!({ "cpus": cpus, "free_memory_gb": free_gb, "max_parallel": max_parallel })
}

fn free_memory_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|line| line.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

pub async fn get_trackers(State(app): State<Arc<App>>) -> Reply {
    ok(crate::issues::trackers_status(&app.project()))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct TrackerConnectBody {
    kind: String,
    api_key: Option<String>,
    base_url: Option<String>,
    email: Option<String>,
    api_token: Option<String>,
}

pub async fn save_tracker(State(app): State<Arc<App>>, Json(body): Json<TrackerConnectBody>) -> Reply {
    let mut store = crate::issues::load_trackers();
    match body.kind.trim().to_ascii_lowercase().as_str() {
        "linear" => {
            let key = body.api_key.or(body.api_token).unwrap_or_default().trim().to_string();
            if key.is_empty() {
                return Err(fail(StatusCode::BAD_REQUEST, "Linear `api_key` is required"));
            }
            store.linear = Some(crate::issues::LinearConfig { api_key: key });
        }
        "jira" => {
            let base = body.base_url.unwrap_or_default().trim().trim_end_matches('/').to_string();
            let tok = body.api_token.or(body.api_key).unwrap_or_default().trim().to_string();
            if !base.starts_with("https://") || tok.is_empty() {
                return Err(fail(StatusCode::BAD_REQUEST, "Jira requires `https://...` `base_url` and `api_token`"));
            }
            store.jira = Some(crate::issues::JiraConfig {
                base_url: base,
                email: body.email.unwrap_or_default().trim().to_string(),
                api_token: tok,
            });
        }
        other => return Err(fail(StatusCode::BAD_REQUEST, format!("unknown tracker `{other}`"))),
    }
    crate::issues::save_trackers(&store)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(crate::issues::trackers_status(&app.project()))
}

pub async fn delete_tracker(State(app): State<Arc<App>>, UrlPath(kind): UrlPath<String>) -> Reply {
    let mut store = crate::issues::load_trackers();
    match kind.trim().to_ascii_lowercase().as_str() {
        "linear" => store.linear = None,
        "jira" => store.jira = None,
        other => return Err(fail(StatusCode::BAD_REQUEST, format!("unknown tracker `{other}`"))),
    }
    crate::issues::save_trackers(&store)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(crate::issues::trackers_status(&app.project()))
}

pub async fn list_tracker_issues(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
) -> Reply {
    let tracker = query.get("tracker").map(String::as_str).filter(|s| !s.is_empty());
    let state = query.get("state").map(String::as_str).filter(|s| !s.is_empty());
    let q = query.get("q").map(String::as_str).filter(|s| !s.is_empty());
    let limit = query.get("limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(25);
    match crate::issues::list_issues(&app.project(), tracker, state, q, limit).await {
        Ok(items) => ok(json!({ "issues": items })),
        Err(err) => Err(fail(StatusCode::BAD_GATEWAY, format!("{err:#}"))),
    }
}

pub async fn read_tracker_issue(Query(query): Query<HashMap<String, String>>) -> Reply {
    let raw = query.get("url").or_else(|| query.get("key")).map(String::as_str).unwrap_or("").trim();
    if raw.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "`url` or `key` is required"));
    }
    match crate::issues::fetch_issue(raw).await {
        Ok(details) => {
            let prompt = crate::issues::issue_to_prompt(&details);
            ok(json!({ "details": details, "prompt": prompt }))
        }
        Err(err) => Err(fail(StatusCode::BAD_GATEWAY, format!("{err:#}"))),
    }
}

pub async fn run_links(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(json!(crate::issues::load_links(&app.project(), &id)))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct LinkIssueBody {
    url: String,
}

pub async fn link_run_issue(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkIssueBody>,
) -> Reply {
    app.known(&id)?;
    let raw = body.url.trim();
    if raw.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "`url` is required"));
    }
    let parsed = crate::issues::parse_issue_url(raw).map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let fetched = crate::issues::fetch_issue(raw).await.ok();
    let linked = crate::issues::LinkedIssue {
        url: fetched.as_ref().map(|d| d.issue.url.clone()).unwrap_or(parsed.url),
        key: fetched.as_ref().and_then(|d| d.issue.key.clone()).or(parsed.key).unwrap_or_else(|| format!("#{}", parsed.number)),
        host: parsed.host.as_str().to_string(),
        title: fetched.as_ref().map(|d| d.title.clone()),
        state: fetched.and_then(|d| d.state),
    };
    let links = crate::issues::link_issue_to_run(&app.project(), &id, linked)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

pub async fn unlink_run_issue(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkIssueBody>,
) -> Reply {
    app.known(&id)?;
    let (_, links) = crate::issues::unlink_issue_from_run(&app.project(), &id, body.url.trim())
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct LinkPrBody {
    url: Option<String>,
    number: Option<u64>,
    title: Option<String>,
    state: Option<String>,
}

pub async fn link_run_pr(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkPrBody>,
) -> Reply {
    app.known(&id)?;
    let raw_url = body.url.clone().unwrap_or_default().trim().to_string();
    let num = body.number.unwrap_or_else(|| {
        raw_url.trim_end_matches('/').rsplit('/').next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)
    });
    if raw_url.is_empty() && num == 0 {
        return Err(fail(StatusCode::BAD_REQUEST, "`url` or `number` is required"));
    }
    let linked = crate::issues::LinkedPullRequest {
        url: if raw_url.is_empty() { format!("pr:{num}") } else { raw_url },
        number: num,
        host: None,
        repository: None,
        title: body.title,
        state: body.state,
        base: None,
        head: None,
        stack_order: 0,
        watching: false,
        until: None,
    };
    let links = crate::issues::link_pr_to_run(&app.project(), &id, linked)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

pub async fn unlink_run_pr(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkPrBody>,
) -> Reply {
    app.known(&id)?;
    let key = body.url.unwrap_or_else(|| body.number.map(|n| n.to_string()).unwrap_or_default());
    let (_, links) = crate::issues::unlink_pr_from_run(&app.project(), &id, &key)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct LinkRunBody {
    target_run: String,
    relation: Option<String>,
    title: Option<String>,
}

pub async fn link_run_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkRunBody>,
) -> Reply {
    app.known(&id)?;
    let target = body.target_run.trim();
    if target.is_empty() || !valid_key(target) {
        return Err(fail(StatusCode::BAD_REQUEST, "valid `target_run` is required"));
    }
    app.known(target)?;
    let linked = crate::issues::LinkedRun {
        run_id: target.to_string(),
        relation: body
            .relation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("relates_to")
            .to_string(),
        title: body.title,
        created_at: Some(crate::time::rfc3339_now()),
    };
    let links = crate::issues::link_run_to_run(&app.project(), &id, linked)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

pub async fn unlink_run_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<LinkRunBody>,
) -> Reply {
    app.known(&id)?;
    let (_, links) = crate::issues::unlink_run_from_run(&app.project(), &id, body.target_run.trim())
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!(links))
}

// ---------------------------------------------------------------------------
// Mobile Simulators / Devices HTTP endpoints (shared logic with DevTools)
// ---------------------------------------------------------------------------

pub async fn simulators_list() -> Reply {
    ok(crate::dev_tools::DevTools::list_devices_json().await)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SimulatorOpenBody {
    platform: String,
    target: Option<String>,
}

pub async fn simulators_open(Json(body): Json<SimulatorOpenBody>) -> Reply {
    let platform = if body.platform.is_empty() { "android" } else { &body.platform };
    let res = crate::dev_tools::DevTools::open_device_json(platform, body.target.as_deref())
        .await
        .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    ok(res)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SimulatorCloseBody {
    platform: String,
    device_id: Option<String>,
}

pub async fn simulators_close(Json(body): Json<SimulatorCloseBody>) -> Reply {
    let platform = if body.platform.is_empty() { "android" } else { &body.platform };
    let res = crate::dev_tools::DevTools::close_device_json(platform, body.device_id.as_deref())
        .await
        .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    ok(res)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SimulatorShotBody {
    platform: String,
    device_id: Option<String>,
}

pub async fn simulators_screenshot(Json(body): Json<SimulatorShotBody>) -> Reply {
    let platform = if body.platform.is_empty() { "android" } else { &body.platform };
    let res = crate::dev_tools::DevTools::screenshot_device_json(platform, body.device_id.as_deref())
        .await
        .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    ok(res)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SimulatorActBody {
    action: String,
    device_id: Option<String>,
    x: Option<i64>,
    y: Option<i64>,
    text: Option<String>,
    key: Option<String>,
    url: Option<String>,
}

pub async fn simulators_act(Json(body): Json<SimulatorActBody>) -> Reply {
    let res = crate::dev_tools::DevTools::act_device_json(
        &body.action,
        body.device_id.as_deref(),
        body.x,
        body.y,
        body.text.as_deref(),
        body.key.as_deref(),
        body.url.as_deref(),
    )
    .await
    .map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    ok(res)
}

// ---------------------------------------------------------------------------
// Live Preview Enhancements: Recording, Cookie Injection, & SSH Port Forwards
// ---------------------------------------------------------------------------

static PREVIEW_RECORDER: std::sync::OnceLock<Arc<crate::browser_cdp::BrowserCdpTools>> =
    std::sync::OnceLock::new();

fn preview_recorder() -> &'static Arc<crate::browser_cdp::BrowserCdpTools> {
    PREVIEW_RECORDER.get_or_init(crate::browser_cdp::BrowserCdpTools::new)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PreviewRecordBody {
    action: String,
    fps: Option<u64>,
}

pub async fn preview_record(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<PreviewRecordBody>,
) -> Reply {
    app.known(&id)?;
    let action = if body.action.is_empty() { "start" } else { body.action.as_str() };
    let args = json!({ "action": action, "fps": body.fps.unwrap_or(2) });
    match preview_recorder().record_action(&args).await {
        Ok(val) => ok(val),
        Err(err) => Err(fail(StatusCode::BAD_REQUEST, format!("{err:#}"))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PreviewCookiesBody {
    cookies: Vec<Value>,
}

pub async fn preview_cookies(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<PreviewCookiesBody>,
) -> Reply {
    app.known(&id)?;
    let dir = crate::run_directory(&app.project(), &id);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("preview-cookies.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&body.cookies).unwrap_or_else(|_| "[]".into()),
    )
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let cdp_injected = if crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::virtual_cdp_port()) {
        preview_recorder().inject_cookies(&body.cookies).await.unwrap_or(0)
    } else {
        0
    };
    ok(json!({
        "ok": true,
        "saved": body.cookies.len(),
        "cdp_injected": cdp_injected,
    }))
}

#[derive(Clone, serde::Serialize)]
struct SshForwardRecord {
    id: String,
    run: String,
    host: String,
    local_port: u16,
    remote_port: u16,
    pid: u32,
}

static SSH_FORWARDS: std::sync::Mutex<Vec<SshForwardRecord>> = std::sync::Mutex::new(Vec::new());

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PreviewForwardBody {
    host: String,
    local_port: u16,
    remote_port: u16,
}

pub async fn preview_forwards_list(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    app.known(&id)?;
    let list: Vec<SshForwardRecord> = SSH_FORWARDS
        .lock()
        .unwrap()
        .iter()
        .filter(|f| f.run == id)
        .cloned()
        .collect();
    ok(json!({ "forwards": list }))
}

pub async fn preview_forwards_start(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<PreviewForwardBody>,
) -> Reply {
    app.known(&id)?;
    let host = body.host.trim();
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
    {
        return Err(fail(StatusCode::BAD_REQUEST, "invalid SSH host specification"));
    }
    if body.local_port == 0 || body.remote_port == 0 {
        return Err(fail(StatusCode::BAD_REQUEST, "local_port and remote_port must be > 0"));
    }
    let spec = format!("127.0.0.1:{}:127.0.0.1:{}", body.local_port, body.remote_port);
    let child = std::process::Command::new("ssh")
        .args(["-N", "-o", "ExitOnForwardFailure=yes", "-o", "BatchMode=yes", "-L", &spec, host])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("ssh forward failed: {e}")))?;

    let fid = format!("fwd-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0".into()));
    let rec = SshForwardRecord {
        id: fid,
        run: id,
        host: host.to_string(),
        local_port: body.local_port,
        remote_port: body.remote_port,
        pid: child.id(),
    };
    std::mem::forget(child);
    SSH_FORWARDS.lock().unwrap().push(rec.clone());
    ok(json!({ "forward": rec }))
}

pub async fn preview_forwards_stop(
    State(app): State<Arc<App>>,
    UrlPath((id, fid)): UrlPath<(String, String)>,
) -> Reply {
    app.known(&id)?;
    let mut guard = SSH_FORWARDS.lock().unwrap();
    let Some(pos) = guard.iter().position(|f| f.run == id && f.id == fid) else {
        return Err(fail(StatusCode::NOT_FOUND, "unknown forward id"));
    };
    let rec = guard.remove(pos);
    let _ = crate::desktop_capture::signal_process(rec.pid, "TERM");
    ok(json!({ "stopped": fid }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_drops_a_commons_token() {
        let mut value = json!({
            "commons": { "token": "secret-token", "remote": "https://commons.example" },
            "roles": { "master": "grok" }
        });
        redact_export(&mut value);
        assert_eq!(value["commons"]["token"], "");
        assert_eq!(value["commons"]["remote"], "https://commons.example");
        assert_eq!(value["roles"]["master"], "grok");
    }

    #[test]
    fn editors_open_at_the_line_and_column() {
        let file = Path::new("/p/src/main.rs");
        assert_eq!(editor_args(Style::Goto, file, Some(42), Some(5), false), vec!["-g", "/p/src/main.rs:42:5"]);
        assert_eq!(editor_args(Style::Goto, file, None, None, false), vec!["-g", "/p/src/main.rs"]);
        assert_eq!(editor_args(Style::Suffix, file, Some(42), None, false), vec!["/p/src/main.rs:42"]);
        assert_eq!(
            editor_args(Style::JetBrains, file, Some(42), Some(5), false),
            vec!["--line", "42", "--column", "5", "/p/src/main.rs"]
        );
        if !cfg!(target_os = "macos") {
            assert_eq!(editor_args(Style::Goto, file, Some(1), None, true), vec!["/p/src"]);
        }
        assert_eq!(EDITORS.len(), 21);
    }

    #[test]
    fn only_real_files_under_the_project_resolve() {
        let dir = std::env::temp_dir().join(format!("tm-desk-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        let project = dir.real_path().unwrap();
        assert_eq!(resolve(&project, "src/main.rs"), Some(project.join("src/main.rs")));
        assert_eq!(resolve(&project, "./src/main.rs"), Some(project.join("src/main.rs")));
        assert_eq!(resolve(&project, "src/missing.rs"), None);
        assert_eq!(resolve(&project, "src"), None);
        assert_eq!(resolve_open_target(&project, "src", None), Some(project.join("src")));
        assert_eq!(resolve_open_target(&project, ".", Some("r1")), Some(project.clone()));
        let tree = crate::git::worktree_dir(&project, "r1", "tree");
        std::fs::create_dir_all(&tree).unwrap();
        assert_eq!(resolve_open_target(&project, ".", Some("r1")), Some(tree.real_path().unwrap()));
        assert_eq!(editor_args(Style::Goto, &project, None, None, false), vec![project.display().to_string()]);
        assert_eq!(resolve(&project, "/etc/hostname"), None);
        assert!(valid_recipient("page:a") && valid_recipient("workers") && !valid_recipient("page:../x"));
    }

    #[test]
    fn a_pull_request_is_written_from_the_plan() {
        let plan = tm_core::Plan {
            contracts: vec![tm_core::ContractFile { path: "app/types.ts".into(), content: "x".into(), phase: 0 }],
            pages: vec![tm_core::PagePlan {
                id: "home".into(),
                route: "/".into(),
                owned_glob: "app/home/**".into(),
                cites: vec!["theme".into()],
                brief: "b".into(),
                ..Default::default()
            }],
            estimate: tm_core::Estimate { tokens: 1000, usd: 0.5, ..Default::default() },
            ..Default::default()
        };
        let (title, body) = pr_text("r1", Some("\nA bookshop with a cart\nmore"), &plan);
        assert_eq!(title, "A bookshop with a cart");
        assert!(body.contains("| `home` | `/` | `app/home/**` | theme |") && body.contains("`app/types.ts`"), "{body}");
    }

    #[test]
    fn tb18_settings_body_accepts_scout_patch_fields() {
        let parsed: SettingsBody =
            serde_json::from_str(r#"{"scout":{"enabled":false,"min_files":40}}"#).unwrap();
        let scout = parsed.scout.expect("scout patch object");
        assert_eq!(scout.enabled, Some(false));
        assert_eq!(scout.min_files, Some(40));
    }

    #[test]
    fn raw_file_mime_types_cover_rich_formats() {
        assert_eq!(mime_for_path(Path::new("a.png")), "image/png");
        assert_eq!(mime_for_path(Path::new("report.pdf")), "application/pdf");
        assert_eq!(mime_for_path(Path::new("book.epub")), "application/epub+zip");
        assert_eq!(
            mime_for_path(Path::new("sheet.xlsx")),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(mime_for_path(Path::new("font.woff2")), "font/woff2");
        assert_eq!(mime_for_path(Path::new("clip.mp4")), "video/mp4");
        assert_eq!(mime_for_path(Path::new("blob.bin")), "application/octet-stream");
    }

    #[test]
    fn feedback_ownership_and_staleness_surface_ambiguity_and_drift() {
        let plan = tm_core::Plan {
            contracts: vec![],
            pages: vec![
                tm_core::PagePlan {
                    id: "home".into(),
                    route: "/".into(),
                    owned_glob: "app/shared/**".into(),
                    brief: "home".into(),
                    ..Default::default()
                },
                tm_core::PagePlan {
                    id: "settings".into(),
                    route: "/settings".into(),
                    owned_glob: "app/shared/**".into(),
                    brief: "settings".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut run = tm_core::Run::new(2);
        run.plan = Some(plan);

        let owners = owners_for_file(&run, "app/shared/Button.tsx");
        assert_eq!(owners.len(), 2);
        assert!(owners.contains(&"page:home".to_string()));
        assert!(owners.contains(&"page:settings".to_string()));

        let route_owners = owners_for_route(&run, "/settings?tab=general");
        assert_eq!(route_owners, vec!["page:settings".to_string()]);

        let dir = std::env::temp_dir().join(format!("tm-feedback-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app/shared")).unwrap();
        std::fs::write(dir.join("app/shared/Button.tsx"), "line1\nline2\n").unwrap();

        let (stale_rev, reason_rev) = check_diff_anchor_staleness(
            &dir,
            "r1",
            "app/shared/Button.tsx",
            Some("11111111"),
            Some(1),
            Some("22222222"),
        );
        assert!(stale_rev);
        assert!(reason_rev.unwrap().contains("11111111"));

        let (stale_line, reason_line) = check_diff_anchor_staleness(
            &dir,
            "r1",
            "app/shared/Button.tsx",
            Some("22222222"),
            Some(99),
            Some("22222222"),
        );
        assert!(stale_line);
        assert!(reason_line.unwrap().contains("2 lines"));

        let (fresh, _) = check_diff_anchor_staleness(
            &dir,
            "r1",
            "app/shared/Button.tsx",
            Some("22222222"),
            Some(2),
            Some("22222222"),
        );
        assert!(!fresh);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
