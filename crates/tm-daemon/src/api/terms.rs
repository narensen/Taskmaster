//! Terminals a person opens from the app: a login shell on a pseudo-terminal in the
//! project, kept alive while the drawer that shows it is hidden.
//!
//! ```text
//! GET  /api/terminals                 the open terminals
//! POST /api/terminals                 {cols?, rows?, run_id?, worker_id?, fallback_project_root?}
//! GET  /api/terminals/{id}/stream     ?from=<offset>&token=<t> output as server-sent events
//! POST /api/terminals/{id}/input      {data}: what was typed, as text
//! POST /api/terminals/{id}/resize     {cols, rows}
//! POST /api/terminals/{id}/close      end the shell and everything it started
//! ```
//!
//! Output is kept as raw bytes in a ring of `SCROLLBACK` bytes. A `data` event carries
//! `{at, b64}`, the offset of its first byte and the bytes in base64, so a client that
//! reconnects with `from` gets what it missed and nothing twice. `exit` ends the stream.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use base64::Engine;
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{Value, json};
use tm_core::valid_key;
use tm_harness::GroupGuard;
use tm_harness::pty::{self, PtyWriter};
use tokio::sync::watch;

use super::{App, ApiError, Reply, fail, ok};

const SCROLLBACK: usize = 512 * 1024;
/// A person rarely needs more; a runaway script opening shells is stopped here.
const MAX_OPEN: usize = 24;

#[derive(Default)]
pub struct Terminals {
    open: Mutex<HashMap<String, Arc<Term>>>,
    next: Mutex<u64>,
}

struct Output {
    bytes: VecDeque<u8>,
    /// Offset just past the last byte ever written.
    end: u64,
    exit: Option<Option<i32>>,
}

pub struct Term {
    id: String,
    cwd: PathBuf,
    shell: String,
    started: String,
    run_id: Option<String>,
    worker_id: Option<String>,
    repo_id: Option<String>,
    source: &'static str,
    fallback_used: bool,
    /// `"shell"` | `"finite"` (test/action) | `"long_lived"` (preview/async service)
    kind: &'static str,
    action_id: Option<String>,
    action_name: Option<String>,
    command: Option<String>,
    stop_on_settle: bool,
    configured_preview_url: Option<String>,
    detected_url: Mutex<Option<String>>,
    verified_ready_url: Mutex<Option<String>>,
    auto_open_preview: bool,
    writer: PtyWriter,
    output: Mutex<Output>,
    changed: watch::Sender<u64>,
    guard: Mutex<Option<GroupGuard>>,
}

fn detect_local_url(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | ',')) {
        let clean = token.trim_end_matches(['.', ';', ')']);
        if (clean.starts_with("http://127.0.0.1:")
            || clean.starts_with("http://localhost:")
            || clean.starts_with("http://0.0.0.0:")
            || clean.starts_with("https://127.0.0.1:")
            || clean.starts_with("https://localhost:"))
            && clean.len() > 16
        {
            return Some(clean.replace("http://0.0.0.0:", "http://127.0.0.1:"));
        }
    }
    None
}

fn parse_probe_target(url: &str) -> Option<(String, u16, String, bool)> {
    let (is_https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (h, tail) = stripped.split_once(']')?;
        let p = tail
            .strip_prefix(':')
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(if is_https { 443 } else { 80 });
        (h.to_string(), p)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        (h.to_string(), p_str.parse::<u16>().ok()?)
    } else {
        (authority.to_string(), if is_https { 443 } else { 80 })
    };
    if host.is_empty() || port == 0 {
        return None;
    }
    let connect_host = if host == "0.0.0.0" { "127.0.0.1".to_string() } else { host };
    Some((connect_host, port, path.to_string(), is_https))
}

async fn probe_url_reachable(url: &str) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some((host, port, path, is_https)) = parse_probe_target(url) else {
        return false;
    };
    let Ok(Ok(mut stream)) = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        tokio::net::TcpStream::connect((host.as_str(), port)),
    )
    .await
    else {
        return false;
    };
    if is_https {
        return true;
    }
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    if tokio::time::timeout(
        std::time::Duration::from_millis(250),
        stream.write_all(req.as_bytes()),
    )
    .await
    .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 16];
    matches!(
        tokio::time::timeout(std::time::Duration::from_millis(350), stream.read(&mut buf)).await,
        Ok(Ok(n)) if n >= 5 && buf[..n].starts_with(b"HTTP/")
    )
}

impl Term {
    pub(crate) fn view(&self) -> Value {
        let out = self.output.lock().unwrap();
        let alive = out.exit.is_none();
        let detected = self.detected_url.lock().unwrap().clone();
        let target_url = detected.or_else(|| self.configured_preview_url.clone());
        let verified_ready = if alive {
            self.verified_ready_url.lock().unwrap().clone()
        } else {
            None
        };
        let url_ready = verified_ready.is_some();
        json!({
            "id": self.id,
            "cwd": self.cwd.display().to_string(),
            "shell": self.shell,
            "started": self.started,
            "alive": alive,
            "code": out.exit.flatten(),
            "run_id": self.run_id,
            "worker_id": self.worker_id,
            "repo_id": self.repo_id,
            "source": self.source,
            "fallback_used": self.fallback_used,
            "kind": self.kind,
            "action_id": self.action_id,
            "action_name": self.action_name,
            "command": self.command,
            "stop_on_settle": self.stop_on_settle,
            "target_url": target_url,
            "ready_url": verified_ready,
            "url_ready": url_ready,
            "auto_open_preview": self.auto_open_preview,
        })
    }

    fn push(&self, chunk: &[u8]) {
        if self.kind == "long_lived" && self.detected_url.lock().unwrap().is_none() {
            let snippet = String::from_utf8_lossy(chunk);
            if let Some(url) = detect_local_url(&snippet) {
                *self.detected_url.lock().unwrap() = Some(url);
            }
        }
        let mut out = self.output.lock().unwrap();
        out.bytes.extend(chunk);
        let over = out.bytes.len().saturating_sub(SCROLLBACK);
        out.bytes.drain(..over);
        out.end += chunk.len() as u64;
        let end = out.end;
        drop(out);
        self.changed.send_replace(end);
    }

    /// Bytes from `from` on, with the offset they start at (later than `from` when the
    /// ring has dropped the start).
    fn since(&self, from: u64) -> (u64, Vec<u8>, Option<Option<i32>>) {
        let out = self.output.lock().unwrap();
        let start = out.end - out.bytes.len() as u64;
        let at = from.clamp(start, out.end);
        let skip = (at - start) as usize;
        (at, out.bytes.iter().skip(skip).copied().collect(), out.exit)
    }
}

impl Terminals {
    fn get(&self, id: &str) -> Result<Arc<Term>, ApiError> {
        self.open.lock().unwrap().get(id).cloned().ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("no terminal `{id}`")))
    }

    pub(crate) fn list_run_action_processes(&self, run_id: &str) -> Vec<Value> {
        let open = self.open.lock().unwrap();
        let mut list: Vec<Value> = open
            .values()
            .filter(|t| t.run_id.as_deref() == Some(run_id) && t.action_id.is_some())
            .map(|t| t.view())
            .collect();
        list.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
        list
    }

    /// Stop ONLY the specified process id (leaving all other run processes untouched).
    pub(crate) fn stop_run_process(&self, run_id: &str, proc_id: &str) -> Result<Value, ApiError> {
        let term = self.get(proc_id)?;
        if term.run_id.as_deref() != Some(run_id) {
            return Err(fail(StatusCode::NOT_FOUND, format!("process `{proc_id}` does not belong to run `{run_id}`")));
        }
        term.guard.lock().unwrap().take();
        let mut out = term.output.lock().unwrap();
        if out.exit.is_none() {
            out.exit = Some(None);
        }
        let end = out.end;
        drop(out);
        term.changed.send_replace(end + 1);
        Ok(term.view())
    }

    /// Stop all live processes for `run_id` that requested `stop_on_settle`.
    pub(crate) fn stop_run_settle_actions(&self, run_id: &str) -> usize {
        let targets: Vec<Arc<Term>> = self
            .open
            .lock()
            .unwrap()
            .values()
            .filter(|t| t.run_id.as_deref() == Some(run_id) && t.stop_on_settle)
            .cloned()
            .collect();
        let mut stopped = 0usize;
        for term in targets {
            let had_guard = term.guard.lock().unwrap().take().is_some();
            if had_guard {
                stopped += 1;
                let mut out = term.output.lock().unwrap();
                if out.exit.is_none() {
                    out.exit = Some(None);
                }
                let end = out.end;
                drop(out);
                term.changed.send_replace(end + 1);
            }
        }
        stopped
    }
}

fn shell() -> String {
    #[cfg(windows)]
    {
        if let Ok(comspec) = std::env::var("COMSPEC")
            && !comspec.trim().is_empty()
        {
            return comspec;
        }
        return "powershell.exe".into();
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|path| !path.is_empty() && std::path::Path::new(path).is_file())
            .or_else(|| ["/bin/bash", "/bin/zsh", "/bin/sh"].iter().find(|p| std::path::Path::new(p).is_file()).map(|p| p.to_string()))
            .unwrap_or_else(|| "/bin/sh".into())
    }
}

pub async fn list(State(app): State<Arc<App>>) -> Reply {
    let open = app.terms.open.lock().unwrap();
    let mut list: Vec<Value> = open.values().map(|t| t.view()).collect();
    list.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    ok(json!({ "terminals": list }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct OpenBody {
    cols: Option<u16>,
    rows: Option<u16>,
    run_id: Option<String>,
    worker_id: Option<String>,
    repo_id: Option<String>,
    fallback_project_root: bool,
    /// A coding thread: the shell opens where its agent works.
    thread_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ResolvedCwd {
    pub cwd: PathBuf,
    pub run_id: Option<String>,
    pub worker_id: Option<String>,
    pub repo_id: Option<String>,
    pub source: &'static str,
    pub fallback_used: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorktreeMissing {
    pub run_id: String,
    pub worker_id: Option<String>,
    pub expected_cwd: PathBuf,
    pub project_root: PathBuf,
    pub reason: String,
}

fn resolve_cwd_for_run(
    project: &Path,
    run_id: &str,
    has_branch: bool,
    recorded_unit_worktree: Option<&str>,
    worker_id: Option<&str>,
    fallback_project_root: bool,
) -> Result<Result<ResolvedCwd, WorktreeMissing>, ApiError> {
    let worker_id = worker_id.map(str::trim).filter(|s| !s.is_empty());
    let (expected, source, label_desc) = match worker_id {
        None => {
            if has_branch {
                (crate::git::worktree_dir(project, run_id, "tree"), "run_worktree", format!("run `{run_id}`"))
            } else {
                (project.to_path_buf(), "project", format!("run `{run_id}`"))
            }
        }
        Some("master" | "agent" | "direct" | "run") => {
            if has_branch {
                (crate::git::worktree_dir(project, run_id, "tree"), "run_worktree", format!("run `{run_id}`"))
            } else {
                (project.to_path_buf(), "project", format!("run `{run_id}`"))
            }
        }
        Some(wid) if wid.starts_with("delegate/") => {
            let child_id = wid.strip_prefix("delegate/").unwrap_or("");
            if !valid_key(child_id) {
                return Err(fail(StatusCode::BAD_REQUEST, "invalid worker_id"));
            }
            let base = if has_branch {
                crate::git::worktree_dir(project, run_id, "tree")
            } else {
                project.to_path_buf()
            };
            (
                base.join(".taskmaster").join("delegates").join(child_id),
                "worker_worktree",
                format!("worker `{wid}` in run `{run_id}`"),
            )
        }
        Some(wid) => {
            let key = wid
                .strip_prefix("page:")
                .or_else(|| wid.strip_prefix("unit:"))
                .unwrap_or(wid);
            if !valid_key(key) {
                return Err(fail(StatusCode::BAD_REQUEST, "invalid worker_id"));
            }
            let wt_root = crate::git::worktree_dir(project, "", "");
            let recorded = recorded_unit_worktree
                .map(PathBuf::from)
                .filter(|p| p.starts_with(&wt_root));
            let expected = recorded.unwrap_or_else(|| {
                let label = if matches!(key, "plan" | "review" | "verify" | "notes" | "shared" | "unowned" | "arbitrate") {
                    key.to_string()
                } else {
                    format!("page-{key}")
                };
                crate::git::worktree_dir(project, run_id, &label)
            });
            (expected, "worker_worktree", format!("worker `{wid}` in run `{run_id}`"))
        }
    };

    if expected.is_dir() {
        return Ok(Ok(ResolvedCwd {
            cwd: expected,
            run_id: Some(run_id.to_string()),
            worker_id: worker_id.map(str::to_string),
            repo_id: None,
            source,
            fallback_used: false,
        }));
    }

    if fallback_project_root {
        return Ok(Ok(ResolvedCwd {
            cwd: project.to_path_buf(),
            run_id: Some(run_id.to_string()),
            worker_id: worker_id.map(str::to_string),
            repo_id: None,
            source: "project_fallback",
            fallback_used: true,
        }));
    }

    Ok(Err(WorktreeMissing {
        run_id: run_id.to_string(),
        worker_id: worker_id.map(str::to_string),
        expected_cwd: expected,
        project_root: project.to_path_buf(),
        reason: format!(
            "The worktree for {label_desc} is not on disk (it may have been merged or cleaned up). Confirm if you want to open in the project root instead."
        ),
    }))
}

pub(crate) fn resolve_terminal_cwd(
    app: &App,
    run_id: Option<&str>,
    worker_id: Option<&str>,
    fallback_project_root: bool,
) -> Result<Result<ResolvedCwd, WorktreeMissing>, ApiError> {
    resolve_terminal_cwd_for_repo(app, run_id, worker_id, None, fallback_project_root)
}

pub(crate) fn resolve_terminal_cwd_for_repo(
    app: &App,
    run_id: Option<&str>,
    worker_id: Option<&str>,
    repo_id: Option<&str>,
    fallback_project_root: bool,
) -> Result<Result<ResolvedCwd, WorktreeMissing>, ApiError> {
    let project = app.project();
    let run_id = run_id.map(str::trim).filter(|s| !s.is_empty());
    let worker_id = worker_id.map(str::trim).filter(|s| !s.is_empty());
    let repo_id = repo_id.map(str::trim).filter(|s| !s.is_empty());
    let Some(rid) = run_id else {
        if worker_id.is_some() || repo_id.is_some() {
            return Err(fail(StatusCode::BAD_REQUEST, "worker_id and repo_id require run_id"));
        }
        return Ok(Ok(ResolvedCwd {
            cwd: project,
            run_id: None,
            worker_id: None,
            repo_id: None,
            source: "project",
            fallback_used: false,
        }));
    };
    let _run = app.known(rid)?;
    if let Some(target_repo) = repo_id {
        let task_id = app
            .request_for(rid)
            .ok()
            .and_then(|r| r.multi_repo_task_id);
        let Some(tid) = task_id else {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                format!("run `{rid}` is not linked to a multi-repo task"),
            ));
        };
        let Some(task) = crate::multi_repo::get_task(&project, &tid) else {
            return Err(fail(
                StatusCode::NOT_FOUND,
                format!("multi-repo task `{tid}` not found"),
            ));
        };
        let Some(entry) = task
            .repos
            .iter()
            .find(|r| r.id == target_repo || r.name == target_repo)
        else {
            return Err(fail(
                StatusCode::NOT_FOUND,
                format!("repo `{target_repo}` not found in multi-repo task `{tid}`"),
            ));
        };
        let expected = if !entry.worktree_path.is_empty() {
            PathBuf::from(&entry.worktree_path)
        } else {
            PathBuf::from(&entry.repo_path)
        };
        if !entry.worktree_path.is_empty() && expected.is_dir() {
            return Ok(Ok(ResolvedCwd {
                cwd: expected,
                run_id: Some(rid.to_string()),
                worker_id: worker_id.map(str::to_string),
                repo_id: Some(entry.id.clone()),
                source: "multi_repo_worktree",
                fallback_used: false,
            }));
        }
        // Never silently fall back to the main project for a missing multi-repo worktree!
        return Ok(Err(WorktreeMissing {
            run_id: rid.to_string(),
            worker_id: worker_id.map(str::to_string),
            expected_cwd: expected,
            project_root: PathBuf::from(&entry.repo_path),
            reason: format!(
                "The worktree for repo `{}` ({}) in multi-repo task `{tid}` is not on disk. Retry repo setup before running commands in it.",
                entry.name, entry.id
            ),
        }));
    }
    let has_branch = app
        .records()
        .meta(rid)
        .ok()
        .flatten()
        .and_then(|m| m.branch)
        .is_some();
    let recorded_unit_worktree = worker_id.and_then(|wid| {
        let key = wid
            .strip_prefix("page:")
            .or_else(|| wid.strip_prefix("unit:"))
            .unwrap_or(wid);
        app.records()
            .run_state(rid)
            .ok()
            .flatten()
            .and_then(|st| st.units.get(key).and_then(|u| u.worktree.clone()))
    });
    resolve_cwd_for_run(
        &project,
        rid,
        has_branch,
        recorded_unit_worktree.as_deref(),
        worker_id,
        fallback_project_root,
    )
}

pub(crate) fn thread_place(app: &App, id: &str) -> Result<Result<ResolvedCwd, WorktreeMissing>, ApiError> {
    let thread = app.code.as_ref().and_then(|c| c.get(id)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "There is no such thread."))?.view();
    if !thread.cwd.is_dir() {
        return Err(fail(StatusCode::CONFLICT, format!("{} is no longer there.", thread.cwd.display())));
    }
    Ok(Ok(ResolvedCwd { cwd: thread.cwd, run_id: None, worker_id: Some(format!("thread/{id}")), repo_id: None, source: "thread", fallback_used: false }))
}

pub async fn open(State(app): State<Arc<App>>, body: Option<Json<OpenBody>>) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    if !pty::AVAILABLE {
        return Err(fail(StatusCode::NOT_IMPLEMENTED, pty::UNAVAILABLE));
    }
    {
        let mut open = app.terms.open.lock().unwrap();
        if open.len() >= MAX_OPEN {
            // A shell that ended keeps its last words, but not at the cost of a new one.
            open.retain(|_, t| t.output.lock().unwrap().exit.is_none());
        }
        if open.len() >= MAX_OPEN {
            return Err(fail(StatusCode::CONFLICT, format!("{MAX_OPEN} terminals are open; close one first")));
        }
    }
    let resolved = match body.thread_id.as_deref().map(|id| thread_place(&app, id)).unwrap_or_else(|| resolve_terminal_cwd_for_repo(
        &app,
        body.run_id.as_deref(),
        body.worker_id.as_deref(),
        body.repo_id.as_deref(),
        body.fallback_project_root,
    ))? {
        Ok(resolved) => resolved,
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
    let cwd = resolved.cwd;
    let shell = shell();
    let rows = body.rows.unwrap_or(24).clamp(2, 500);
    let cols = body.cols.unwrap_or(80).clamp(10, 1000);
    let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TASKMASTER_TERMINAL", "1")];
    let args: &[&str] = if cfg!(windows) { &[] } else { &["-l"] };
    let child = pty::spawn(std::path::Path::new(&shell), args, &cwd, env, rows, cols)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    let id = {
        let mut next = app.terms.next.lock().unwrap();
        *next += 1;
        format!("term-{}", *next)
    };
    let (changed, _) = watch::channel(0);
    let pty::PtyChild { mut child, guard, writer, mut output } = child;
    let term = Arc::new(Term {
        id: id.clone(),
        cwd,
        shell,
        started: crate::time::rfc3339_now(),
        run_id: resolved.run_id,
        worker_id: resolved.worker_id,
        repo_id: resolved.repo_id,
        source: resolved.source,
        fallback_used: resolved.fallback_used,
        kind: "shell",
        action_id: None,
        action_name: None,
        command: None,
        stop_on_settle: false,
        configured_preview_url: None,
        detected_url: Mutex::new(None),
        verified_ready_url: Mutex::new(None),
        auto_open_preview: false,
        writer,
        output: Mutex::new(Output { bytes: VecDeque::new(), end: 0, exit: None }),
        changed,
        guard: Mutex::new(Some(guard)),
    });
    app.terms.open.lock().unwrap().insert(id.clone(), term.clone());
    let reading = term.clone();
    tokio::spawn(async move {
        while let Some(chunk) = output.recv().await {
            reading.push(&chunk);
        }
        let code = child.wait().await.ok().and_then(|status| status.code());
        reading.output.lock().unwrap().exit = Some(code);
        reading.guard.lock().unwrap().take();
        let end = reading.output.lock().unwrap().end;
        reading.changed.send_replace(end + 1);
    });
    ok(term.view())
}

pub(crate) struct SpawnActionSpec {
    pub resolved: ResolvedCwd,
    pub action_id: String,
    pub action_name: String,
    pub command: String,
    pub kind: &'static str,
    pub stop_on_settle: bool,
    pub preview_url: Option<String>,
    pub auto_open_preview: bool,
    /// `$PORT` of the command, so that two folders of one project can run side by side.
    pub port: Option<u16>,
}

impl Terminals {
    /// The thread is gone, and what ran in its folder ends with it.
    pub(crate) fn close_thread(&self, id: &str) {
        let me = format!("thread/{id}");
        self.open.lock().unwrap().retain(|_, t| {
            let mine = t.worker_id.as_deref() == Some(&me);
            if mine {
                t.guard.lock().unwrap().take();
            }
            !mine
        });
    }

    /// Wait until a command is over, or its terminal is gone.
    pub(crate) async fn over(&self, id: &str) {
        let Some(term) = self.open.lock().unwrap().get(id).cloned() else { return };
        let mut changed = term.changed.subscribe();
        while term.output.lock().unwrap().exit.is_none() {
            if changed.changed().await.is_err() {
                return;
            }
        }
    }

    /// The shells and commands of a coding thread, oldest first.
    pub(crate) fn of_thread(&self, id: &str) -> Vec<Value> {
        let me = format!("thread/{id}");
        let mut list: Vec<(String, Value)> = self.open.lock().unwrap().values().filter(|t| t.worker_id.as_deref() == Some(&me)).map(|t| (t.started.clone(), t.view())).collect();
        list.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1["id"].as_str().cmp(&b.1["id"].as_str())));
        list.into_iter().map(|(_, view)| view).collect()
    }

    /// Spawn a cancellable PTY process for a worktree-scoped Test, Preview, or Project Action.
    /// Streams output over `/api/terminals/{id}/stream` and tracks actual exit status + ready URL.
    pub(crate) fn spawn_action_pty(&self, spec: SpawnActionSpec) -> Result<Value, ApiError> {
        if !pty::AVAILABLE {
            return Err(fail(StatusCode::NOT_IMPLEMENTED, pty::UNAVAILABLE));
        }
        // Evict finished action processes if we hit MAX_OPEN so new runs aren't blocked by old logs.
        {
            let mut open = self.open.lock().unwrap();
            if open.len() >= MAX_OPEN {
                let finished_ids: Vec<String> = open
                    .iter()
                    .filter(|(_, t)| t.action_id.is_some() && t.output.lock().unwrap().exit.is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in finished_ids {
                    open.remove(&k);
                    if open.len() < MAX_OPEN {
                        break;
                    }
                }
            }
            if open.len() >= MAX_OPEN {
                return Err(fail(
                    StatusCode::CONFLICT,
                    format!("{MAX_OPEN} terminals/actions are active; stop one first"),
                ));
            }
        }
        let cwd = spec.resolved.cwd;
        let shell_bin = if cfg!(windows) { shell() } else { "/bin/sh".to_string() };
        let args_owned: Vec<String> = if cfg!(windows) {
            vec!["/C".into(), spec.command.clone()]
        } else {
            vec!["-c".into(), spec.command.clone()]
        };
        let args: Vec<&str> = args_owned.iter().map(String::as_str).collect();
        let port = spec.port.map(|p| p.to_string());
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TASKMASTER_ACTION", "1")].into_iter().chain(port.as_deref().map(|p| ("PORT", p)));
        let child = pty::spawn(std::path::Path::new(&shell_bin), &args, &cwd, env, 24, 100)
            .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        let id = {
            let mut next = self.next.lock().unwrap();
            *next += 1;
            format!("act-{}", *next)
        };
        let (changed, _) = watch::channel(0);
        let pty::PtyChild { mut child, guard, writer, mut output } = child;
        let term = Arc::new(Term {
            id: id.clone(),
            cwd,
            shell: shell_bin,
            started: crate::time::rfc3339_now(),
            run_id: spec.resolved.run_id,
            worker_id: spec.resolved.worker_id,
            repo_id: spec.resolved.repo_id,
            source: spec.resolved.source,
            fallback_used: spec.resolved.fallback_used,
            kind: spec.kind,
            action_id: Some(spec.action_id),
            action_name: Some(spec.action_name),
            command: Some(spec.command),
            stop_on_settle: spec.stop_on_settle,
            configured_preview_url: spec.preview_url,
            detected_url: Mutex::new(None),
            verified_ready_url: Mutex::new(None),
            auto_open_preview: spec.auto_open_preview,
            writer,
            output: Mutex::new(Output { bytes: VecDeque::new(), end: 0, exit: None }),
            changed,
            guard: Mutex::new(Some(guard)),
        });
        self.open.lock().unwrap().insert(id, term.clone());
        let reading = term.clone();
        tokio::spawn(async move {
            while let Some(chunk) = output.recv().await {
                reading.push(&chunk);
            }
            let code = child.wait().await.ok().and_then(|status| status.code());
            {
                let mut out = reading.output.lock().unwrap();
                if out.exit.is_none() {
                    out.exit = Some(code);
                }
            }
            *reading.verified_ready_url.lock().unwrap() = None;
            reading.guard.lock().unwrap().take();
            let end = reading.output.lock().unwrap().end;
            reading.changed.send_replace(end + 1);
        });
        if spec.kind == "long_lived" {
            let probing = term.clone();
            tokio::spawn(async move {
                loop {
                    let alive = probing.output.lock().unwrap().exit.is_none();
                    if !alive {
                        *probing.verified_ready_url.lock().unwrap() = None;
                        break;
                    }
                    let candidate = probing
                        .detected_url
                        .lock()
                        .unwrap()
                        .clone()
                        .or_else(|| probing.configured_preview_url.clone());
                    if let Some(url) = candidate {
                        let reachable = probe_url_reachable(&url).await;
                        let still_alive = probing.output.lock().unwrap().exit.is_none();
                        if reachable && still_alive {
                            let prev = probing.verified_ready_url.lock().unwrap().clone();
                            if prev.as_deref() != Some(url.as_str()) {
                                *probing.verified_ready_url.lock().unwrap() = Some(url);
                                let end = probing.output.lock().unwrap().end;
                                probing.changed.send_replace(end + 1);
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                            continue;
                        } else if !reachable {
                            *probing.verified_ready_url.lock().unwrap() = None;
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
            });
        }
        Ok(term.view())
    }
}

#[derive(Deserialize)]
pub struct InputBody {
    data: String,
}

pub async fn input(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<InputBody>) -> Reply {
    let term = app.terms.get(&id)?;
    if body.data.len() > 64 * 1024 {
        return Err(fail(StatusCode::BAD_REQUEST, "send at most 64 KiB at a time"));
    }
    term.writer.write(body.data.as_bytes()).map_err(|err| fail(StatusCode::GONE, format!("the shell has ended: {err}")))?;
    ok(json!({ "ok": true }))
}

#[derive(Deserialize)]
pub struct ResizeBody {
    cols: u16,
    rows: u16,
}

pub async fn resize(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<ResizeBody>) -> Reply {
    let term = app.terms.get(&id)?;
    term.writer
        .resize(body.rows.clamp(2, 500), body.cols.clamp(10, 1000))
        .map_err(|err| fail(StatusCode::GONE, format!("the shell has ended: {err}")))?;
    ok(json!({ "ok": true }))
}

pub async fn close(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let term = app.terms.get(&id)?;
    // Dropping the guard ends the shell's whole process group.
    term.guard.lock().unwrap().take();
    app.terms.open.lock().unwrap().remove(&id);
    ok(json!({ "closed": id }))
}

pub async fn stream(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    if app.identify_any(&headers, query.get("token").map(String::as_str)).is_none() {
        return Err(fail(StatusCode::UNAUTHORIZED, "a token is required"));
    }
    let term = app.terms.get(&id)?;
    let from = query.get("from").and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
    let changed = term.changed.subscribe();
    let events = stream::unfold((term, changed, from, false), |(term, mut changed, from, over)| async move {
        if over {
            return None;
        }
        loop {
            let (at, bytes, exit) = term.since(from);
            if !bytes.is_empty() {
                let next = at + bytes.len() as u64;
                let data = json!({ "at": at, "b64": base64::engine::general_purpose::STANDARD.encode(&bytes) });
                let event = SseEvent::default().event("data").id(next.to_string()).data(data.to_string());
                return Some((Ok(event), (term, changed, next, false)));
            }
            if let Some(code) = exit {
                let event = SseEvent::default().event("exit").data(json!({ "code": code }).to_string());
                return Some((Ok(event), (term, changed, from, true)));
            }
            // A frame's worth of output goes as one event rather than one per read.
            let _ = tokio::time::timeout(Duration::from_secs(15), changed.changed()).await;
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
    });
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_run_and_worker_worktrees_without_silent_fallback() {
        let base = std::env::temp_dir().join(format!("tm-terms-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let project = base.canonicalize().unwrap();

        let run_tree = crate::git::worktree_dir(&project, "run-1", "tree");
        let page_tree = crate::git::worktree_dir(&project, "run-1", "page-home");

        // Missing run worktree must NOT silently fall back to project root.
        let missing = resolve_cwd_for_run(&project, "run-1", true, None, None, false)
            .unwrap()
            .unwrap_err();
        assert_eq!(missing.expected_cwd, run_tree);
        assert_eq!(missing.project_root, project);
        assert_eq!(missing.run_id, "run-1");

        // Explicit project-root fallback succeeds and records fallback_used=true.
        let fallback = resolve_cwd_for_run(&project, "run-1", true, None, None, true)
            .unwrap()
            .unwrap();
        assert_eq!(fallback.cwd, project);
        assert_eq!(fallback.source, "project_fallback");
        assert!(fallback.fallback_used);

        // Existing run worktree resolves directly.
        std::fs::create_dir_all(&run_tree).unwrap();
        let ok_run = resolve_cwd_for_run(&project, "run-1", true, None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(ok_run.cwd, run_tree);
        assert_eq!(ok_run.source, "run_worktree");
        assert!(!ok_run.fallback_used);

        // Missing worker worktree does not silently drop to run tree or project root.
        let missing_worker = resolve_cwd_for_run(&project, "run-1", true, None, Some("page:home"), false)
            .unwrap()
            .unwrap_err();
        assert_eq!(missing_worker.expected_cwd, page_tree);
        assert_eq!(missing_worker.worker_id.as_deref(), Some("page:home"));

        // Existing worker worktree resolves to that worker's worktree.
        std::fs::create_dir_all(&page_tree).unwrap();
        let ok_worker = resolve_cwd_for_run(&project, "run-1", true, None, Some("page:home"), false)
            .unwrap()
            .unwrap();
        assert_eq!(ok_worker.cwd, page_tree);
        assert_eq!(ok_worker.source, "worker_worktree");

        // Invalid worker_id (path traversal attempt) is rejected.
        assert!(resolve_cwd_for_run(&project, "run-1", true, None, Some("../etc"), false).is_err());

        // Local-checkout run (no branch) resolves directly to project root.
        let local_run = resolve_cwd_for_run(&project, "run-2", false, None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(local_run.cwd, project);
        assert_eq!(local_run.source, "project");
        assert!(!local_run.fallback_used);

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(crate::git::worktree_dir(&project, "run-1", ""));
    }
}
