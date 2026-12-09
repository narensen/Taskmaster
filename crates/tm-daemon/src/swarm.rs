//! Multi-agent Swarm board & Python DAG workflow runner (`swarm` + `run_workflow` MCP tools).
//!
//! - `swarm`: spawn named or sharded parallel workers (`inherit` or isolated `worktree`),
//!   post status updates to the run's shared message board, switch models, and retire workers cleanly.
//! - `run_workflow`: execute Python orchestration scripts using a lightweight local `tm_workflow` SDK
//!   (`agent`, `parallel`, `pipeline`, `phase`) backed by Taskmaster's MCP & recursive delegate runtime.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use axum::{Json, Router, extract::State, routing::post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant, McpState};
use tm_harness::{DictionaryAccess, Harness, HarnessEvent, PermissionGate, PermissionMode, WorkerTask, WorktreeGate};
use tokio::sync::mpsc;

use crate::live::Live;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmWorker {
    pub name: String,
    pub role: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub merged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<String>,
    /// `"working" | "waiting" | "done" | "failed" | "killed"`
    pub state: String,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmPost {
    pub seq: usize,
    pub author: String,
    pub message: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SwarmBoard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub workers: BTreeMap<String, SwarmWorker>,
    #[serde(default)]
    pub posts: Vec<SwarmPost>,
}

fn live_handles() -> &'static Mutex<HashMap<(String, String), tokio::task::AbortHandle>> {
    static HANDLES: OnceLock<Mutex<HashMap<(String, String), tokio::task::AbortHandle>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn board_cache() -> &'static Mutex<HashMap<(PathBuf, String), SwarmBoard>> {
    static BOARDS: OnceLock<Mutex<HashMap<(PathBuf, String), SwarmBoard>>> = OnceLock::new();
    BOARDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn board_path(project: &Path, run: &str) -> PathBuf {
    project.join(".taskmaster").join("runs").join(run).join("swarm.json")
}

pub fn load_board(project: &Path, run: &str) -> SwarmBoard {
    let key = (project.to_path_buf(), run.to_string());
    if let Some(cached) = board_cache().lock().unwrap().get(&key).cloned() {
        return cached;
    }
    std::fs::read(board_path(project, run))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_board(project: &Path, run: &str, board: &SwarmBoard) {
    let key = (project.to_path_buf(), run.to_string());
    board_cache().lock().unwrap().insert(key, board.clone());
    if cfg!(test) {
        return;
    }
    let path = board_path(project, run);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(board) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn abort_worker_task(run: &str, name: &str) -> bool {
    if let Some(handle) = live_handles().lock().unwrap().remove(&(run.to_string(), name.to_string())) {
        handle.abort();
        true
    } else {
        false
    }
}

/// Merge an isolated swarm worker's branch back into `target_root` (usually the run tree or project root).
pub fn merge_worker_branch(
    project: &Path,
    target_root: &Path,
    live: &Live,
    run: &str,
    name: &str,
) -> anyhow::Result<SwarmBoard> {
    let mut board = load_board(project, run);
    let branch = board
        .workers
        .get(name)
        .and_then(|w| w.branch.clone())
        .ok_or_else(|| anyhow::anyhow!("swarm worker `{name}` has no isolated branch to merge"))?;
    let wt_path = board
        .workers
        .get(name)
        .and_then(|w| w.worktree_path.clone());
    let ok = crate::git::merge_branch(target_root, &branch, &[".taskmaster/", "ARCHITECTURE.md", "CHANGES.md"]);
    if !ok {
        anyhow::bail!("merge conflict merging swarm branch `{branch}` for @{name}");
    }
    if let Some(wt) = wt_path {
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(project)
            .args(["worktree", "remove", "--force", &wt])
            .status();
    }
    let now = crate::time::rfc3339_now();
    if let Some(w) = board.workers.get_mut(name) {
        w.merged = true;
        w.updated_at = now.clone();
    }
    let seq = board.posts.len() + 1;
    let msg = format!("Merged @{name} branch `{branch}`.");
    board.posts.push(SwarmPost {
        seq,
        author: "runtime".into(),
        message: msg.clone(),
        at: now,
    });
    save_board(project, run, &board);
    live.push(run, &json!({ "id": "runtime", "role": "runtime" }), "swarm_post", json!({ "seq": seq, "author": "runtime", "message": msg }));
    live.notify_events(run);
    Ok(board)
}

pub struct SwarmTools {
    project: PathBuf,
    root: RwLock<PathBuf>,
    live: Arc<Live>,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    mcp_ctx: RwLock<Option<(Arc<McpState>, String)>>,
    self_arc: RwLock<std::sync::Weak<Self>>,
}

impl SwarmTools {
    pub fn new(
        project: PathBuf,
        live: Arc<Live>,
        default_harness: Arc<dyn Harness>,
        default_model: Option<String>,
    ) -> Arc<Self> {
        let arc = Arc::new(Self {
            project,
            root: RwLock::new(PathBuf::new()),
            live,
            default_harness,
            default_model,
            mcp_ctx: RwLock::new(None),
            self_arc: RwLock::new(std::sync::Weak::new()),
        });
        *arc.self_arc.write().unwrap() = Arc::downgrade(&arc);
        arc
    }

    pub fn attach_runtime(&self, root: PathBuf, mcp: Arc<McpState>, url: String) {
        *self.root.write().unwrap() = root;
        *self.mcp_ctx.write().unwrap() = Some((mcp, url));
    }

    fn effective_root(&self) -> PathBuf {
        let r = self.root.read().unwrap().clone();
        if r.as_os_str().is_empty() {
            self.project.clone()
        } else {
            r
        }
    }

    fn with_board<F, R>(&self, run: &str, f: F) -> R
    where
        F: FnOnce(&mut SwarmBoard) -> R,
    {
        let mut board = load_board(&self.project, run);
        let res = f(&mut board);
        save_board(&self.project, run, &board);
        res
    }

    pub fn snapshot(&self, run: &str) -> SwarmBoard {
        self.with_board(run, |b| b.clone())
    }

    pub fn post_message(&self, run: &str, author: &str, message: &str) -> SwarmPost {
        let post = self.with_board(run, |b| {
            let seq = b.posts.len() + 1;
            let p = SwarmPost {
                seq,
                author: author.to_string(),
                message: message.to_string(),
                at: crate::time::rfc3339_now(),
            };
            b.posts.push(p.clone());
            if b.posts.len() > 200 {
                let drain = b.posts.len() - 200;
                b.posts.drain(..drain);
            }
            p
        });
        self.live.push(
            run,
            &json!({ "id": author, "role": "swarm" }),
            "swarm_post",
            json!({
                "seq": post.seq,
                "author": post.author,
                "message": post.message,
            }),
        );
        post
    }

    async fn run_worker_brief(
        self: &Arc<Self>,
        grant: &Grant,
        name: String,
        brief: String,
        harness: Arc<dyn Harness>,
        model: Option<String>,
        use_worktree: bool,
    ) {
        let root = self.effective_root();
        let safe_run: String = grant.run.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let safe_name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let branch_name = format!("tm-swarm/{safe_run}/{safe_name}");
        let (wt_path, created_branch) = if use_worktree && crate::git::has_head(&root) {
            let path = root.join(".taskmaster").join("swarm").join(&safe_name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if !path.exists() {
                let _ = crate::git::git(&root, &["worktree", "prune"]);
                if crate::git::branch_exists(&root, &branch_name) {
                    let ok = crate::git::open_branch(&root, &path, &branch_name, "HEAD").is_ok();
                    (ok.then_some(path), ok.then(|| branch_name.clone()))
                } else {
                    let ok = std::process::Command::new("git")
                        .arg("-C")
                        .arg(&root)
                        .args(["worktree", "add", "--quiet", "-b", &branch_name])
                        .arg(&path)
                        .arg("HEAD")
                        .status()
                        .is_ok_and(|s| s.success());
                    (ok.then_some(path), ok.then(|| branch_name.clone()))
                }
            } else {
                (Some(path), crate::git::current_branch(&root.join(".taskmaster").join("swarm").join(&safe_name)))
            }
        } else {
            (None, None)
        };
        self.with_board(&grant.run, |b| {
            if let Some(w) = b.workers.get_mut(&name) {
                w.worktree_path = wt_path.as_ref().map(|p| p.display().to_string());
                w.branch = created_branch.clone();
            }
        });
        self.live.push(
            &grant.run,
            &json!({ "id": format!("swarm/{name}"), "role": "swarm", "harness": harness.id(), "model": model }),
            "swarm_worker_start",
            json!({ "worker": name, "harness": harness.id(), "model": model, "workspace": if wt_path.is_some() { "worktree" } else { "inherit" }, "branch": created_branch }),
        );
        self.live.notify_events(&grant.run);

        let cwd = wt_path.clone().unwrap_or_else(|| root.clone());
        let child_dict = self.mcp_ctx.read().unwrap().as_ref().map(|(mcp, url)| {
            let tok = format!(
                "tok-swm-{}",
                crate::secret::random_hex(6).unwrap_or_else(|_| name.clone())
            );
            mcp.grant(
                &tok,
                Grant {
                    run: grant.run.clone(),
                    page: "worker".into(),
                    unit: format!("swarm:{name}"),
                },
            );
            DictionaryAccess {
                name: "dictionary".into(),
                url: url.clone(),
                bearer_token: tok,
            }
        });

        let full_brief = format!(
            "[Swarm worker @{name} | workspace: {}]\n\
             Own your assigned volume slice cohesively (implementation + related tests), read/edit only what belongs to your slice, \
             verify with relevant tests before stopping, and post a crisp handoff via `swarm(action='post', message=...)` or your final reply \
             noting what changed, what checks passed/failed, and anything still pending.\n\n\
             Assignment:\n{brief}",
            if wt_path.is_some() { "isolated-worktree" } else { "shared-root" }
        );

        let worker_task = WorkerTask {
            brief: full_brief,
            cwd: cwd.clone(),
            model: model.clone(),
            effort: None,
            dictionary: child_dict,
            timeout: Duration::from_secs(300),
            stall: Some(Duration::from_secs(90)),
            read_only: wt_path.is_none(),
            code_mode: false,
            shell: None,
            permission_mode: Some(PermissionMode::Auto),
            native_search: harness.has_native_search(),
            hold: None,
            output_schema: None,
            user_mcp_servers: Vec::new(),
        };
        let dict_prefixes = vec![
            "dictionary__".into(),
            "mcp__dictionary__".into(),
            "mcp_dictionary_".into(),
            "dictionary_".into(),
        ];
        let mut wgate = WorktreeGate::new(&cwd, dict_prefixes).with_public_https_fetch();
        if wt_path.is_none() {
            wgate = wgate.read_only();
        }
        if harness.has_native_search() {
            wgate = wgate.with_native_search();
        }
        let gate: Arc<dyn PermissionGate> = Arc::new(wgate);
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let live_stream = self.live.clone();
        let run_id = grant.run.clone();
        let tag_val = json!({ "id": format!("swarm/{name}"), "role": "swarm" });
        let harness_id = harness.id().to_string();
        let collector = tokio::spawn(async move {
            let mut text = String::new();
            while let Some(ev) = rx.recv().await {
                match ev {
                    HarnessEvent::Text { text: chunk } => text.push_str(&chunk),
                    HarnessEvent::ToolCall { name: tool, .. } => {
                        live_stream.push(&run_id, &tag_val, "tool_call", json!({ "tool": tool }));
                    }
                    HarnessEvent::RateLimit(ref report) => {
                        live_stream.usage.record_report(&harness_id, report);
                    }
                    _ => {}
                }
            }
            text
        });

        let res = harness.run(worker_task, gate, tx).await;
        live_handles().lock().unwrap().remove(&(grant.run.clone(), name.clone()));
        let reply = collector.await.unwrap_or_default();
        let summary_text: String = reply.trim().chars().take(600).collect();

        // Commit isolated worktree edits onto the worker's named branch so diffs & 1-click merge work cleanly.
        let mut diff_stat: Option<String> = None;
        if let Some(ref wt) = wt_path {
            let dirty = std::process::Command::new("git")
                .arg("-C")
                .arg(wt)
                .args(["status", "--porcelain"])
                .output()
                .ok()
                .is_some_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty());
            if dirty {
                let _ = std::process::Command::new("git").arg("-C").arg(wt).args(["add", "-A", "--", "."]).status();
                let _ = std::process::Command::new("git")
                    .arg("-C")
                    .arg(wt)
                    .args(["commit", "--quiet", "--no-verify", "-m", &format!("swarm: @{name}")])
                    .status();
            }
            if let Some(ref br) = created_branch
                && let Ok(stat) = crate::git::git(&root, &["diff", "--shortstat", &format!("HEAD..{br}")])
            {
                let trimmed = stat.trim().to_string();
                if !trimmed.is_empty() {
                    diff_stat = Some(trimmed);
                }
            }
        }

        match res {
            Ok(summary) => {
                let state = if summary.ok { "done" } else { "failed" };
                self.with_board(&grant.run, |b| {
                    if let Some(w) = b.workers.get_mut(&name) {
                        w.state = state.into();
                        w.tokens = summary.usage.total();
                        w.cost_usd = summary.cost_usd;
                        w.summary = Some(summary_text.clone());
                        if diff_stat.is_some() {
                            w.diff_stat = diff_stat.clone();
                        }
                        w.updated_at = crate::time::rfc3339_now();
                    }
                });
                self.live.push(
                    &grant.run,
                    &json!({ "id": format!("swarm/{name}"), "role": "swarm" }),
                    "swarm_worker_done",
                    json!({ "worker": name, "state": state, "diff_stat": diff_stat }),
                );
                self.live.notify_events(&grant.run);
                let msg = if summary_text.is_empty() {
                    format!("Finished ({state}).")
                } else {
                    summary_text
                };
                self.post_message(&grant.run, &name, &msg);
            }
            Err(err) => {
                let msg = format!("Failed: {err:#}");
                self.with_board(&grant.run, |b| {
                    if let Some(w) = b.workers.get_mut(&name) {
                        w.state = "failed".into();
                        w.summary = Some(msg.clone());
                        w.updated_at = crate::time::rfc3339_now();
                    }
                });
                self.live.push(
                    &grant.run,
                    &json!({ "id": format!("swarm/{name}"), "role": "swarm" }),
                    "swarm_worker_done",
                    json!({ "worker": name, "state": "failed" }),
                );
                self.live.notify_events(&grant.run);
                self.post_message(&grant.run, &name, &msg);
            }
        }
    }

    pub fn spawn_from_args(&self, grant: &Grant, author: &str, args: &Value) -> Result<Value, String> {
        let Some(this_arc) = self.self_arc.read().unwrap().upgrade() else {
            return Err("swarm tools unavailable".into());
        };
        let Some(base_name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("`name` is required for swarm action=add".into());
        };
        let Some(brief) = args.get("brief").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("`brief` is required for swarm action=add".into());
        };
        let workspace = args.get("workspace").and_then(Value::as_str).unwrap_or("worktree");
        let use_worktree = matches!(workspace, "share" | "branch" | "worktree");
        let harness = match args.get("harness").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => tm_harness::harness(id).map_err(|err| format!("{err:#}"))?,
            None => self.default_harness.clone(),
        };
        let model = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_model.clone());

        let tasks: Vec<String> = args
            .get("tasks")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let n = args.get("n").and_then(Value::as_u64).unwrap_or(1).clamp(1, 8) as usize;

        let mut spawned = Vec::new();
        let targets: Vec<(String, String)> = if !tasks.is_empty() {
            tasks
                .into_iter()
                .take(8)
                .enumerate()
                .map(|(i, target)| {
                    (
                        format!("{base_name}-{}", i + 1),
                        format!("Target slice: {target}\n\n{brief}"),
                    )
                })
                .collect()
        } else if n > 1 {
            (1..=n)
                .map(|i| (format!("{base_name}-{i}"), brief.to_string()))
                .collect()
        } else {
            vec![(base_name.to_string(), brief.to_string())]
        };

        for (wname, wbrief) in targets {
            let wt_hint = if use_worktree {
                Some(self.effective_root().join(".taskmaster").join("swarm").join(&wname).display().to_string())
            } else {
                None
            };
            let now = crate::time::rfc3339_now();
            self.with_board(&grant.run, |b| {
                b.workers.insert(
                    wname.clone(),
                    SwarmWorker {
                        name: wname.clone(),
                        role: "swarm".into(),
                        harness: harness.id().to_string(),
                        model: model.clone(),
                        workspace: if use_worktree { "worktree".into() } else { "inherit".into() },
                        worktree_path: wt_hint,
                        branch: None,
                        merged: false,
                        diff_stat: None,
                        state: "working".into(),
                        tokens: 0,
                        cost_usd: None,
                        summary: None,
                        started_at: Some(now.clone()),
                        updated_at: now,
                    },
                );
            });
            self.post_message(&grant.run, author, &format!("Assigned @{wname}: {}", wbrief.lines().next().unwrap_or("")));
            let this = Arc::clone(&this_arc);
            let g_clone = grant.clone();
            let h_clone = harness.clone();
            let m_clone = model.clone();
            let wn = wname.clone();
            let run_key = grant.run.clone();
            let wn_key = wn.clone();
            let join = tokio::spawn(async move {
                this.run_worker_brief(&g_clone, wn, wbrief, h_clone, m_clone, use_worktree).await;
            });
            live_handles().lock().unwrap().insert((run_key, wn_key), join.abort_handle());
            spawned.push(wname);
        }

        Ok(json!({ "ok": true, "spawned": spawned, "workspace": if use_worktree { "worktree" } else { "inherit" } }))
    }

    async fn handle_swarm(&self, grant: &Grant, args: &Value) -> Value {
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`action` is required (title | add | status | post | model | merge | kill)");
        };
        let author = WebRole::agent_tag_str(grant);

        match action {
            "title" => {
                let title = args.get("title").and_then(Value::as_str).unwrap_or("").trim().to_string();
                self.with_board(&grant.run, |b| {
                    b.title = (!title.is_empty()).then_some(title.clone());
                });
                mcp_ok(&json!({ "ok": true, "title": title }).to_string())
            }
            "status" => {
                let snap = self.snapshot(&grant.run);
                mcp_ok(&serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".into()))
            }
            "post" => {
                let Some(message) = args.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`message` is required for swarm action=post");
                };
                let p = self.post_message(&grant.run, &author, message);
                mcp_ok(&serde_json::to_string(&p).unwrap_or_default())
            }
            "kill" => {
                let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`name` is required for swarm action=kill");
                };
                let _aborted = abort_worker_task(&grant.run, name);
                let root = self.effective_root();
                let removed_wt = self.with_board(&grant.run, |b| {
                    if let Some(w) = b.workers.get_mut(name) {
                        w.state = "killed".into();
                        w.updated_at = crate::time::rfc3339_now();
                        w.worktree_path.clone()
                    } else {
                        None
                    }
                });
                if let Some(wt) = removed_wt {
                    let _ = std::process::Command::new("git")
                        .arg("-C")
                        .arg(&root)
                        .args(["worktree", "remove", "--force", &wt])
                        .status();
                }
                self.live.push(
                    &grant.run,
                    &json!({ "id": format!("swarm/{name}"), "role": "swarm" }),
                    "swarm_worker_done",
                    json!({ "worker": name, "state": "killed" }),
                );
                self.live.notify_events(&grant.run);
                mcp_ok(&json!({ "ok": true, "killed": name }).to_string())
            }
            "merge" => {
                let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`name` is required for swarm action=merge");
                };
                let root = self.effective_root();
                match merge_worker_branch(&self.project, &root, &self.live, &grant.run, name) {
                    Ok(board) => mcp_ok(&serde_json::to_string(&board).unwrap_or_default()),
                    Err(err) => mcp_err(&format!("{err:#}")),
                }
            }
            "add" => match self.spawn_from_args(grant, &author, args) {
                Ok(v) => mcp_ok(&v.to_string()),
                Err(msg) => mcp_err(&msg),
            },
            "model" => {
                let target_name = args.get("name").and_then(Value::as_str).unwrap_or("").trim();
                let next_model = args.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                if let (false, Some(m)) = (target_name.is_empty(), next_model) {
                    self.with_board(&grant.run, |b| {
                        if let Some(w) = b.workers.get_mut(target_name) {
                            w.model = Some(m.to_string());
                            w.updated_at = crate::time::rfc3339_now();
                        }
                    });
                }
                mcp_ok(&json!({ "ok": true, "updated": target_name, "model": next_model }).to_string())
            }
            other => mcp_err(&format!("unknown swarm action `{other}`")),
        }
    }

    async fn handle_run_workflow(&self, grant: &Grant, args: &Value) -> Value {
        let Some(this_arc) = self.self_arc.read().unwrap().upgrade() else {
            return mcp_err("swarm tools unavailable");
        };
        let Some(script) = args.get("script").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`script` (Python workflow source) is required");
        };
        let description = args.get("description").and_then(Value::as_str).unwrap_or("Workflow run");

        #[derive(Clone)]
        struct WfBridge {
            swarm: Arc<SwarmTools>,
            grant: Grant,
        }

        async fn bridge_agent(State(st): State<WfBridge>, Json(body): Json<Value>) -> Json<Value> {
            let task = body["task"].as_str().unwrap_or("").trim().to_string();
            if task.is_empty() {
                return Json(json!({ "ok": false, "error": "task is required" }));
            }
            let harness = match body["harness"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(id) => tm_harness::harness(id).unwrap_or_else(|_| st.swarm.default_harness.clone()),
                None => st.swarm.default_harness.clone(),
            };
            let model = body["model"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| st.swarm.default_model.clone());
            let root = st.swarm.effective_root();
            let worker_task = WorkerTask {
                brief: task,
                cwd: root.clone(),
                model,
                effort: None,
                dictionary: st.swarm.mcp_ctx.read().unwrap().as_ref().map(|(mcp, url)| {
                    let tok = format!("tok-wf-{}", crate::secret::random_hex(5).unwrap_or_else(|_| "0".into()));
                    mcp.grant(
                        &tok,
                        Grant {
                            run: st.grant.run.clone(),
                            page: "master".into(),
                            unit: "workflow".into(),
                        },
                    );
                    DictionaryAccess {
                        name: "dictionary".into(),
                        url: url.clone(),
                        bearer_token: tok,
                    }
                }),
                timeout: Duration::from_secs(180),
                stall: Some(Duration::from_secs(75)),
                read_only: true,
                code_mode: false,
                shell: None,
                permission_mode: Some(PermissionMode::Auto),
                native_search: harness.has_native_search(),
                hold: None,
                output_schema: None,
                user_mcp_servers: Vec::new(),
            };
            let wf_prefixes = vec![
                "dictionary__".into(),
                "mcp__dictionary__".into(),
                "mcp_dictionary_".into(),
                "dictionary_".into(),
            ];
            let gate: Arc<dyn PermissionGate> = Arc::new(WorktreeGate::new(&root, wf_prefixes).read_only());
            let (tx, mut rx) = mpsc::channel::<HarnessEvent>(64);
            let collector = tokio::spawn(async move {
                let mut text = String::new();
                while let Some(ev) = rx.recv().await {
                    if let HarnessEvent::Text { text: c } = ev {
                        text.push_str(&c);
                    }
                }
                text
            });
            let res = harness.run(worker_task, gate, tx).await;
            let text = collector.await.unwrap_or_default();
            match res {
                Ok(s) => Json(json!({ "ok": s.ok, "reply": text, "tokens": s.usage.total() })),
                Err(e) => Json(json!({ "ok": false, "error": format!("{e:#}") })),
            }
        }

        async fn bridge_phase(State(st): State<WfBridge>, Json(body): Json<Value>) -> Json<Value> {
            let name = body["name"].as_str().unwrap_or("phase");
            st.swarm.live.push(
                &st.grant.run,
                &json!("workflow"),
                "workflow_phase",
                json!({ "phase": name }),
            );
            Json(json!({ "ok": true }))
        }

        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(err) => return mcp_err(&format!("workflow bridge bind failed: {err}")),
        };
        let addr = listener.local_addr().unwrap();
        let router = Router::new()
            .route("/agent", post(bridge_agent))
            .route("/phase", post(bridge_phase))
            .with_state(WfBridge {
                swarm: Arc::clone(&this_arc),
                grant: grant.clone(),
            });
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let wf_dir = std::env::temp_dir().join(format!(
            "tm-wf-{}",
            crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())
        ));
        let _ = std::fs::create_dir_all(&wf_dir);
        let sdk_path = wf_dir.join("tm_workflow.py");
        let main_path = wf_dir.join("run.py");
        let args_json = serde_json::to_string(args.get("args").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".into());

        let sdk = format!(
            r#"import concurrent.futures, json, os, urllib.request
_BRIDGE = "http://127.0.0.1:{}"
args = json.loads(os.environ.get("TM_WF_ARGS", "{{}}"))

def _post(path, payload):
    req = urllib.request.Request(_BRIDGE + path, data=json.dumps(payload).encode(), headers={{"Content-Type": "application/json"}})
    with urllib.request.urlopen(req, timeout=300) as r:
        return json.loads(r.read().decode())

def phase(name, fn=None):
    _post("/phase", {{"name": name}})
    return fn() if fn else None

def agent(task, harness=None, model=None, role="general"):
    res = _post("/agent", {{"task": task, "harness": harness, "model": model, "role": role}})
    return res.get("reply") if res.get("ok") else res.get("error", "")

def parallel(fns):
    with concurrent.futures.ThreadPoolExecutor(max_workers=min(8, max(1, len(fns)))) as pool:
        return list(pool.map(lambda fn: fn(), fns))

def pipeline(fns, initial=None):
    val = initial
    for fn in fns:
        val = fn(val)
    return val
"#,
            addr.port()
        );
        let preamble = "from tm_workflow import args, phase, agent, parallel, pipeline\n";
        let full_script = format!("{preamble}\n{script}\n");
        if std::fs::write(&sdk_path, sdk).is_err() || std::fs::write(&main_path, full_script).is_err() {
            srv.abort();
            let _ = std::fs::remove_dir_all(&wf_dir);
            return mcp_err("failed to write temporary workflow script");
        }

        self.live.push(
            &grant.run,
            &json!("workflow"),
            "workflow_start",
            json!({ "description": description }),
        );

        let root = self.effective_root();
        let output = tokio::time::timeout(
            Duration::from_secs(300),
            tokio::process::Command::new("python3")
                .arg(&main_path)
                .current_dir(&root)
                .env("PYTHONPATH", &wf_dir)
                .env("TM_WF_ARGS", &args_json)
                .stdin(Stdio::null())
                .output(),
        )
        .await;

        srv.abort();
        let _ = std::fs::remove_dir_all(&wf_dir);

        match output {
            Ok(Ok(out)) => {
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                if out.status.success() {
                    mcp_ok(&json!({ "ok": true, "stdout": stdout, "stderr": stderr }).to_string())
                } else {
                    mcp_err(&format!("workflow failed ({}):\n{}\n{}", out.status, stdout, stderr))
                }
            }
            Ok(Err(err)) => mcp_err(&format!("failed to start python3 workflow: {err}")),
            Err(_) => mcp_err("workflow timed out after 300s"),
        }
    }
}

trait WebRoleExt {
    fn agent_tag_str(grant: &Grant) -> String;
}

impl WebRoleExt for WebRole {
    fn agent_tag_str(grant: &Grant) -> String {
        if grant.page == "master" {
            "master".into()
        } else if !grant.unit.is_empty() {
            grant.unit.clone()
        } else {
            grant.page.clone()
        }
    }
}

#[async_trait::async_trait]
impl Extension for SwarmTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        vec![
            json!({
                "name": "swarm",
                "description": "Optional multi-agent swarm coordination (title | add | status | post | model | merge | kill). Use ONLY when high workload volume justifies parallel isolated worktrees — shard by substantive work volume (subsystems + tests), never 1 worker per file.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["title", "add", "status", "post", "model", "merge", "kill"] },
                        "title": { "type": "string", "description": "Swarm title when action=title" },
                        "name": { "type": "string", "description": "Worker roster name (or base name with n/tasks)" },
                        "brief": { "type": "string", "description": "Assignment brief when action=add" },
                        "n": { "type": "integer", "description": "Spawn n workers <name>-1..<name>-n based on workload volume" },
                        "tasks": { "type": "array", "items": { "type": "string" }, "description": "Substantive volume-based slices across <name>-1..<name>-k (avoid per-file slicing)" },
                        "workspace": { "type": "string", "enum": ["inherit", "worktree"], "description": "inherit root or create isolated worktree per worker" },
                        "harness": { "type": "string" },
                        "model": { "type": "string" },
                        "message": { "type": "string", "description": "Board update when action=post" }
                    }
                }
            }),
            json!({
                "name": "run_workflow",
                "description": "Run a Python orchestration script using `tm_workflow` primitives (`agent`, `parallel`, `pipeline`, `phase`, `args`) for multi-stage research, synthesis, and verification pipelines.",
                "inputSchema": {
                    "type": "object",
                    "required": ["script"],
                    "properties": {
                        "description": { "type": "string" },
                        "script": { "type": "string", "description": "Python code importing nothing extra needed; `args`, `phase`, `agent`, `parallel`, `pipeline` are pre-imported." },
                        "args": { "type": "object" }
                    }
                }
            }),
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "swarm" => Some(self.handle_swarm(grant, args).await),
            "run_workflow" => Some(self.handle_run_workflow(grant, args).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileStore;

    #[test]
    fn swarm_board_tracks_posts_and_snapshots() {
        let dir = std::env::temp_dir().join(format!("tm-swarm-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let live = Arc::new(Live::new(Arc::new(FileStore::in_project(&dir))));
        let tools = SwarmTools::new(
            dir.clone(),
            live,
            tm_harness::harness("claude").unwrap(),
            None,
        );
        tools.post_message("r1", "worker-1", "Finished API module");
        let snap = tools.snapshot("r1");
        assert_eq!(snap.posts.len(), 1);
        assert_eq!(snap.posts[0].author, "worker-1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
