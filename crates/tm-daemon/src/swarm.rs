//! Multi-agent Swarm board & Python DAG workflow runner (`swarm` + `run_workflow` MCP tools).
//!
//! - `swarm`: spawn named or sharded parallel workers (`inherit` or isolated `worktree`),
//!   post status updates to the run's shared message board, switch models, and retire workers cleanly.
//! - `run_workflow`: execute Python orchestration scripts using a lightweight local `tm_workflow` SDK
//!   (`agent`, `parallel`, `pipeline`, `phase`) backed by Taskmaster's MCP & recursive delegate runtime.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock};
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
    /// `"working" | "waiting" | "done" | "failed" | "killed"`
    pub state: String,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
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

fn board_path(project: &Path, run: &str) -> PathBuf {
    project.join(".taskmaster").join("runs").join(run).join("swarm.json")
}

pub fn load_board(project: &Path, run: &str) -> SwarmBoard {
    std::fs::read(board_path(project, run))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_board(project: &Path, run: &str, board: &SwarmBoard) {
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

pub struct SwarmTools {
    project: PathBuf,
    root: RwLock<PathBuf>,
    live: Arc<Live>,
    default_harness: Arc<dyn Harness>,
    default_model: Option<String>,
    mcp_ctx: RwLock<Option<(Arc<McpState>, String)>>,
    boards: Mutex<BTreeMap<String, SwarmBoard>>,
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
            boards: Mutex::new(BTreeMap::new()),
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
        let mut map = self.boards.lock().unwrap();
        let board = map
            .entry(run.to_string())
            .or_insert_with(|| load_board(&self.project, run));
        let res = f(board);
        save_board(&self.project, run, board);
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
            &json!(author),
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
        let wt_path = if use_worktree && root.join(".git").exists() {
            let path = root.join(".taskmaster").join("swarm").join(&name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if !path.exists() {
                let ok = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(["worktree", "add", "--detach"])
                    .arg(&path)
                    .status()
                    .is_ok_and(|s| s.success());
                ok.then_some(path)
            } else {
                Some(path)
            }
        } else {
            None
        };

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
                name: "taskmaster".into(),
                url: url.clone(),
                bearer_token: tok,
            }
        });

        let full_brief = format!(
            "[Swarm worker @{name} | workspace: {}]\n\
             Read/edit only what your brief owns. Post concise completion findings via `swarm(action='post', message=...)` or return them cleanly in your final reply.\n\n\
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
        let gate: Arc<dyn PermissionGate> = if wt_path.is_some() {
            Arc::new(WorktreeGate::new(&cwd, Vec::new()))
        } else {
            Arc::new(WorktreeGate::new(&cwd, Vec::new()).read_only())
        };
        let (tx, mut rx) = mpsc::channel::<HarnessEvent>(128);
        let live_stream = self.live.clone();
        let run_id = grant.run.clone();
        let tag_val = json!(format!("swarm/{name}"));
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
        let reply = collector.await.unwrap_or_default();
        let summary_text: String = reply.trim().chars().take(600).collect();

        match res {
            Ok(summary) => {
                let state = if summary.ok { "done" } else { "failed" };
                self.with_board(&grant.run, |b| {
                    if let Some(w) = b.workers.get_mut(&name) {
                        w.state = state.into();
                        w.tokens = summary.usage.total();
                        w.cost_usd = summary.cost_usd;
                        w.summary = Some(summary_text.clone());
                        w.updated_at = crate::time::rfc3339_now();
                    }
                });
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
                self.post_message(&grant.run, &name, &msg);
            }
        }
    }

    async fn handle_swarm(&self, grant: &Grant, args: &Value) -> Value {
        let Some(this_arc) = self.self_arc.read().unwrap().upgrade() else {
            return mcp_err("swarm tools unavailable");
        };
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`action` is required (title | add | status | post | model | kill)");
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
                mcp_ok(&json!({ "ok": true, "killed": name }).to_string())
            }
            "add" => {
                let Some(base_name) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`name` is required for swarm action=add");
                };
                let Some(brief) = args.get("brief").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`brief` is required for swarm action=add");
                };
                let workspace = args.get("workspace").and_then(Value::as_str).unwrap_or("inherit");
                let use_worktree = matches!(workspace, "share" | "branch" | "worktree");
                let harness = match args.get("harness").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    Some(id) => match tm_harness::harness(id) {
                        Ok(h) => h,
                        Err(err) => return mcp_err(&format!("{err:#}")),
                    },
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
                                state: "working".into(),
                                tokens: 0,
                                cost_usd: None,
                                summary: None,
                                updated_at: crate::time::rfc3339_now(),
                            },
                        );
                    });
                    self.post_message(&grant.run, &author, &format!("Assigned @{wname}: {}", wbrief.lines().next().unwrap_or("")));
                    let this = Arc::clone(&this_arc);
                    let g_clone = grant.clone();
                    let h_clone = harness.clone();
                    let m_clone = model.clone();
                    let wn = wname.clone();
                    tokio::spawn(async move {
                        this.run_worker_brief(&g_clone, wn, wbrief, h_clone, m_clone, use_worktree).await;
                    });
                    spawned.push(wname);
                }

                mcp_ok(&json!({ "ok": true, "spawned": spawned, "workspace": if use_worktree { "worktree" } else { "inherit" } }).to_string())
            }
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
                        name: "taskmaster".into(),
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
            let gate: Arc<dyn PermissionGate> = Arc::new(WorktreeGate::new(&root, Vec::new()).read_only());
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
                "description": "Coordinate a multi-agent swarm on a shared message board (title | add | status | post | model | kill) with optional worktree isolation and sharded tasks.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["title", "add", "status", "post", "model", "kill"] },
                        "title": { "type": "string", "description": "Swarm title when action=title" },
                        "name": { "type": "string", "description": "Worker roster name (or base name with n/tasks)" },
                        "brief": { "type": "string", "description": "Assignment brief when action=add" },
                        "n": { "type": "integer", "description": "Spawn n workers <name>-1..<name>-n" },
                        "tasks": { "type": "array", "items": { "type": "string" }, "description": "Shard targets across <name>-1..<name>-k" },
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
