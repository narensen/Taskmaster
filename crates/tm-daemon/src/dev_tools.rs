//! Developer & computer-access MCP tools: LSP code intelligence (`lsp_symbols`,
//! `lsp_definition`, `lsp_references`, `lsp_diagnostics`), GitHub/GitLab PR/CI/Issue
//! inspection (`pr_read`, `ci_logs`, `issue_read`), and a managed background process
//! runner (`proc_start`, `proc_status`, `proc_list`, `proc_kill`).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::lsp::LspManager;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

const MAX_LOG_LINES: usize = 200;
const MAX_MANAGED_PROCS: usize = 8;

struct ManagedProc {
    id: String,
    command: String,
    cwd: PathBuf,
    logs: Arc<Mutex<VecDeque<String>>>,
    exited: Arc<Mutex<Option<i32>>>,
    child: Arc<tokio::sync::Mutex<tokio::process::Child>>,
    guard: Option<tm_harness::GroupGuard>,
}

impl Drop for ManagedProc {
    fn drop(&mut self) {
        self.guard.take();
    }
}

/// Daemon MCP extension exposing LSP, PR/CI/Issue, and background process tools.
pub struct DevTools {
    root: RwLock<PathBuf>,
    lsp: Arc<LspManager>,
    procs: Mutex<HashMap<String, ManagedProc>>,
    next_proc_id: AtomicU64,
}

impl DevTools {
    pub fn new(project: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root: RwLock::new(project),
            lsp: Arc::new(LspManager::new()),
            procs: Mutex::new(HashMap::new()),
            next_proc_id: AtomicU64::new(1),
        })
    }

    pub fn set_root(&self, root: PathBuf) {
        *self.root.write().unwrap() = root;
    }

    fn active_root(&self) -> PathBuf {
        self.root.read().unwrap().clone()
    }

    fn handle_lsp_symbols(&self, args: &Value) -> Value {
        let Some(path) = args.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`path` is required");
        };
        if !tm_core::safe_rel(path) {
            return mcp_err("`path` must be relative to the project root");
        }
        let root = self.active_root();
        let symbols = crate::lsp::outline_file(&root, path);
        mcp_ok(&serde_json::to_string_pretty(&symbols).unwrap_or_else(|_| "[]".into()))
    }

    fn handle_lsp_definition(&self, args: &Value) -> Value {
        let Some(symbol) = args.get("symbol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`symbol` is required");
        };
        let root = self.active_root();
        let defs = crate::lsp::find_definitions(&root, symbol);
        mcp_ok(&serde_json::to_string_pretty(&defs).unwrap_or_else(|_| "[]".into()))
    }

    fn handle_lsp_references(&self, args: &Value) -> Value {
        let Some(symbol) = args.get("symbol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`symbol` is required");
        };
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as usize;
        let root = self.active_root();
        let refs = crate::lsp::find_references(&root, symbol, limit);
        mcp_ok(&serde_json::to_string_pretty(&refs).unwrap_or_else(|_| "[]".into()))
    }

    async fn handle_lsp_diagnostics(&self, args: &Value) -> Value {
        let paths: Vec<String> = args
            .get("paths")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|p| !p.is_empty() && tm_core::safe_rel(p))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            return mcp_err("`paths` must be a non-empty array of relative file paths");
        }
        let root = self.active_root();
        let lsp = self.lsp.clone();
        let diags = tokio::task::spawn_blocking(move || lsp.diagnostics_for_files(&root, &paths))
            .await
            .unwrap_or_default();
        mcp_ok(&serde_json::to_string_pretty(&diags).unwrap_or_else(|_| "[]".into()))
    }

    async fn run_gh(&self, args: &[&str]) -> anyhow::Result<String> {
        let root = self.active_root();
        let mut cmd = Command::new("gh");
        cmd.args(args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
            .await
            .map_err(|_| anyhow::anyhow!("`gh` timed out after 20s"))??;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            anyhow::bail!("{}", stderr.trim().if_empty_then(stdout.trim()));
        }
        Ok(stdout)
    }

    async fn handle_pr_read(&self, args: &Value) -> Value {
        let mut gh_args = vec![
            "pr",
            "view",
            "--json",
            "number,title,state,url,headRefName,baseRefName,mergeable,reviewDecision,statusCheckRollup,comments",
        ];
        let num_str = args.get("number").and_then(Value::as_u64).map(|n| n.to_string());
        if let Some(ref n) = num_str {
            gh_args.insert(2, n.as_str());
        }
        match self.run_gh(&gh_args).await {
            Ok(out) => mcp_ok(&out),
            Err(err) => mcp_err(&format!("pr_read failed: {err:#}")),
        }
    }

    async fn handle_ci_logs(&self, args: &Value) -> Value {
        let tail = args.get("tail_lines").and_then(Value::as_u64).unwrap_or(120).clamp(10, 400) as usize;
        if let Some(run_id) = args.get("run_id").and_then(Value::as_u64) {
            let id_str = run_id.to_string();
            return match self.run_gh(&["run", "view", &id_str, "--log-failed"]).await {
                Ok(out) => {
                    let lines: Vec<&str> = out.lines().collect();
                    let start = lines.len().saturating_sub(tail);
                    mcp_ok(&lines[start..].join("\n"))
                }
                Err(err) => mcp_err(&format!("ci_logs failed: {err:#}")),
            };
        }
        let mut gh_args = vec!["pr", "checks"];
        let num_str = args.get("number").and_then(Value::as_u64).map(|n| n.to_string());
        if let Some(ref n) = num_str {
            gh_args.push(n.as_str());
        }
        match self.run_gh(&gh_args).await {
            Ok(out) => mcp_ok(&out),
            Err(err) => mcp_err(&format!("ci_logs failed: {err:#}")),
        }
    }

    async fn handle_issue_read(&self, args: &Value) -> Value {
        let Some(url) = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`url` is required");
        };
        let issue = match crate::issues::parse_issue_url(url) {
            Ok(r) => r,
            Err(err) => return mcp_err(&format!("{err:#}")),
        };
        let num = issue.number.to_string();
        let repo = format!("{}/{}", issue.owner, issue.repo);
        match self
            .run_gh(&["issue", "view", &num, "--repo", &repo, "--json", "number,title,state,body,labels,comments,url"])
            .await
        {
            Ok(out) => mcp_ok(&out),
            Err(err) => mcp_err(&format!("issue_read failed: {err:#}")),
        }
    }

    async fn handle_proc_start(&self, args: &Value) -> Value {
        let Some(command) = args.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`command` is required");
        };
        if self.procs.lock().unwrap().len() >= MAX_MANAGED_PROCS {
            return mcp_err(&format!("maximum of {MAX_MANAGED_PROCS} background processes already active; kill one first"));
        }
        let root = self.active_root();
        let cwd = match args.get("cwd").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(rel) if tm_core::safe_rel(rel) => root.join(rel),
            Some(_) => return mcp_err("`cwd` must be relative to the project root"),
            None => root,
        };
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", command])
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, guard) = match tm_harness::spawn_grouped(&mut cmd) {
            Ok(pair) => pair,
            Err(err) => return mcp_err(&format!("could not start process: {err}")),
        };
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)));
        let exited = Arc::new(Mutex::new(None));
        if let Some(stdout) = child.stdout.take() {
            let logs_c = logs.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    push_capped(&logs_c, line);
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let logs_c = logs.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    push_capped(&logs_c, format!("[stderr] {line}"));
                }
            });
        }
        let id = format!("proc-{}", self.next_proc_id.fetch_add(1, Ordering::Relaxed));
        let proc_entry = ManagedProc {
            id: id.clone(),
            command: command.to_string(),
            cwd: cwd.clone(),
            logs,
            exited,
            child: Arc::new(tokio::sync::Mutex::new(child)),
            guard: Some(guard),
        };
        self.procs.lock().unwrap().insert(id.clone(), proc_entry);
        mcp_ok(
            &json!({
                "proc_id": id,
                "command": command,
                "cwd": cwd.display().to_string(),
                "status": "running",
            })
            .to_string(),
        )
    }

    async fn handle_proc_status(&self, args: &Value) -> Value {
        let Some(id) = args.get("proc_id").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`proc_id` is required");
        };
        let tail = args.get("tail_lines").and_then(Value::as_u64).unwrap_or(50).clamp(1, MAX_LOG_LINES as u64) as usize;
        let (child_arc, logs_arc, exited_arc, command) = {
            let guard = self.procs.lock().unwrap();
            let Some(p) = guard.get(id) else {
                return mcp_err(&format!("unknown proc_id `{id}`"));
            };
            (p.child.clone(), p.logs.clone(), p.exited.clone(), p.command.clone())
        };
        {
            let mut ch = child_arc.lock().await;
            if let Ok(Some(status)) = ch.try_wait() {
                *exited_arc.lock().unwrap() = Some(status.code().unwrap_or(-1));
            }
        }
        let code = *exited_arc.lock().unwrap();
        let lines: Vec<String> = {
            let l = logs_arc.lock().unwrap();
            let skip = l.len().saturating_sub(tail);
            l.iter().skip(skip).cloned().collect()
        };
        mcp_ok(
            &json!({
                "proc_id": id,
                "command": command,
                "running": code.is_none(),
                "exit_code": code,
                "output": lines.join("\n"),
            })
            .to_string(),
        )
    }

    fn handle_proc_list(&self) -> Value {
        let guard = self.procs.lock().unwrap();
        let list: Vec<Value> = guard
            .values()
            .map(|p| {
                let code = *p.exited.lock().unwrap();
                json!({
                    "proc_id": p.id,
                    "command": p.command,
                    "cwd": p.cwd.display().to_string(),
                    "running": code.is_none(),
                    "exit_code": code,
                })
            })
            .collect();
        mcp_ok(&serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()))
    }

    async fn handle_proc_kill(&self, args: &Value) -> Value {
        let Some(id) = args.get("proc_id").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`proc_id` is required");
        };
        let removed = self.procs.lock().unwrap().remove(id);
        match removed {
            Some(mut p) => {
                if let Some(guard) = p.guard.take() {
                    let mut ch = p.child.lock().await;
                    let _ = guard.release(&mut ch).await;
                }
                mcp_ok(&format!("killed {id}"))
            }
            None => mcp_err(&format!("unknown proc_id `{id}`")),
        }
    }
}

fn push_capped(logs: &Arc<Mutex<VecDeque<String>>>, line: String) {
    let mut guard = logs.lock().unwrap();
    if guard.len() >= MAX_LOG_LINES {
        guard.pop_front();
    }
    guard.push_back(line);
}

trait StrFallback {
    fn if_empty_then<'a>(&'a self, other: &'a str) -> &'a str;
}

impl StrFallback for str {
    fn if_empty_then<'a>(&'a self, other: &'a str) -> &'a str {
        if self.is_empty() { other } else { self }
    }
}

#[async_trait::async_trait]
impl Extension for DevTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        let mut out = vec![
            json!({
                "name": "lsp_symbols",
                "description": "List symbol definitions (functions, structs, classes, types) in a project file.",
                "inputSchema": {
                    "type": "object",
                    "required": ["path"],
                    "properties": { "path": { "type": "string", "description": "Relative file path" } }
                }
            }),
            json!({
                "name": "lsp_definition",
                "description": "Find workspace-wide definitions of a symbol by name.",
                "inputSchema": {
                    "type": "object",
                    "required": ["symbol"],
                    "properties": { "symbol": { "type": "string" } }
                }
            }),
            json!({
                "name": "lsp_references",
                "description": "Find workspace-wide references to a symbol by name.",
                "inputSchema": {
                    "type": "object",
                    "required": ["symbol"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "limit": { "type": "integer", "description": "Max hits (default 50)" }
                    }
                }
            }),
            json!({
                "name": "lsp_diagnostics",
                "description": "Run warm language-server or structural syntax diagnostics on one or more project files.",
                "inputSchema": {
                    "type": "object",
                    "required": ["paths"],
                    "properties": {
                        "paths": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            json!({
                "name": "pr_read",
                "description": "Read the current branch's (or numbered) pull request state, review decision, checks, and comments.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "number": { "type": "integer" } }
                }
            }),
            json!({
                "name": "ci_logs",
                "description": "Read PR check status or tail failing CI logs for a GitHub Actions run.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "number": { "type": "integer" },
                        "run_id": { "type": "integer" },
                        "tail_lines": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "issue_read",
                "description": "Read a GitHub or GitLab issue's title, body, labels, and comments from its HTTPS URL.",
                "inputSchema": {
                    "type": "object",
                    "required": ["url"],
                    "properties": { "url": { "type": "string" } }
                }
            }),
        ];

        if matches!(role, WebRole::Worker | WebRole::Planner) {
            out.extend([
                json!({
                    "name": "proc_start",
                    "description": "Start a managed background process (e.g. dev server or test watcher) inside the workspace.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["command"],
                        "properties": {
                            "command": { "type": "string" },
                            "cwd": { "type": "string", "description": "Optional relative subdirectory" }
                        }
                    }
                }),
                json!({
                    "name": "proc_status",
                    "description": "Check whether a managed background process is running and tail its recent output.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["proc_id"],
                        "properties": {
                            "proc_id": { "type": "string" },
                            "tail_lines": { "type": "integer" }
                        }
                    }
                }),
                json!({
                    "name": "proc_list",
                    "description": "List all managed background processes for this run.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "proc_kill",
                    "description": "Stop a managed background process and its entire process group.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["proc_id"],
                        "properties": { "proc_id": { "type": "string" } }
                    }
                }),
            ]);
        }
        out
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        match tm_dictionary::strip_dict_prefix(name) {
            "lsp_symbols" => Some(self.handle_lsp_symbols(args)),
            "lsp_definition" => Some(self.handle_lsp_definition(args)),
            "lsp_references" => Some(self.handle_lsp_references(args)),
            "lsp_diagnostics" => Some(self.handle_lsp_diagnostics(args).await),
            "pr_read" => Some(self.handle_pr_read(args).await),
            "ci_logs" => Some(self.handle_ci_logs(args).await),
            "issue_read" => Some(self.handle_issue_read(args).await),
            "proc_start" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_start(args).await),
            "proc_status" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_status(args).await),
            "proc_list" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_list()),
            "proc_kill" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_kill(args).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lsp_and_process_tools_work_and_cleanup_cleanly() {
        let dir = std::env::temp_dir().join(format!("tm-dev-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn hello_world() -> i32 { 42 }\n").unwrap();

        let tools = DevTools::new(dir.clone());
        let worker = Grant { run: "r1".into(), page: "app".into(), unit: String::new() };
        let verifier = Grant { run: "r1".into(), page: "verifier".into(), unit: String::new() };

        // Verifier gets LSP/PR tools but never proc_* tools
        let v_names: Vec<String> = tools.tools(&verifier).into_iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
        assert!(v_names.contains(&"lsp_symbols".into()));
        assert!(!v_names.contains(&"proc_start".into()));

        // LSP symbols finds hello_world
        let syms = tools.call(&worker, "lsp_symbols", &json!({ "path": "src/lib.rs" })).await.unwrap();
        assert!(syms["content"][0]["text"].as_str().unwrap().contains("hello_world"));

        // Managed background process lifecycle
        let started = tools.call(&worker, "proc_start", &json!({ "command": "echo hi_from_proc && sleep 5" })).await.unwrap();
        let meta: Value = serde_json::from_str(started["content"][0]["text"].as_str().unwrap()).unwrap();
        let proc_id = meta["proc_id"].as_str().unwrap().to_string();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let status = tools.call(&worker, "proc_status", &json!({ "proc_id": proc_id })).await.unwrap();
        assert!(status["content"][0]["text"].as_str().unwrap().contains("hi_from_proc"));
        let killed = tools.call(&worker, "proc_kill", &json!({ "proc_id": proc_id })).await.unwrap();
        assert!(killed["content"][0]["text"].as_str().unwrap().contains("killed"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
