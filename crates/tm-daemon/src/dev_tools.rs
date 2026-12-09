//! Developer & computer-access MCP tools: LSP code intelligence (`lsp_symbols`,
//! `lsp_definition`, `lsp_references`, `lsp_diagnostics`), GitHub/GitLab PR/CI/Issue
//! inspection (`pr_read`, `ci_logs`, `issue_read`), and a managed background process
//! runner (`proc_start`, `proc_status`, `proc_list`, `proc_kill`).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::live::Live;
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
    pgid: u32,
    persist: bool,
    needs_user_action: Arc<Mutex<bool>>,
    action_hint: Arc<Mutex<Option<String>>>,
}

impl Drop for ManagedProc {
    fn drop(&mut self) {
        if !self.persist {
            self.guard.take();
        }
    }
}

/// Daemon MCP extension exposing LSP, PR/CI/Issue, and background process tools.
pub struct DevTools {
    root: RwLock<PathBuf>,
    live: RwLock<Option<Arc<Live>>>,
    lsp: Arc<LspManager>,
    procs: Mutex<HashMap<String, ManagedProc>>,
    pr_watches: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    next_proc_id: AtomicU64,
}

impl DevTools {
    pub fn new(project: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root: RwLock::new(project),
            live: RwLock::new(None),
            lsp: Arc::new(LspManager::new()),
            procs: Mutex::new(HashMap::new()),
            pr_watches: Mutex::new(HashMap::new()),
            next_proc_id: AtomicU64::new(1),
        })
    }

    pub fn attach_live(&self, live: Arc<Live>) {
        *self.live.write().unwrap() = Some(live);
    }

    pub fn set_root(&self, root: PathBuf) {
        *self.root.write().unwrap() = root;
    }

    pub fn lsp_manager(&self) -> Arc<LspManager> {
        Arc::clone(&self.lsp)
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

    async fn run_gh_in(&self, cwd: &PathBuf, args: &[&str]) -> anyhow::Result<String> {
        let mut cmd = Command::new("gh");
        cmd.args(args)
            .current_dir(cwd)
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

    async fn run_gh(&self, args: &[&str]) -> anyhow::Result<String> {
        let root = self.active_root();
        self.run_gh_in(&root, args).await
    }

    async fn handle_pr_read(&self, args: &Value) -> Value {
        if let Some(url) = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
            && !url.contains("github.com")
        {
            return match crate::pr_loop::fetch_forge_pr_by_url(url).await {
                Ok(val) => mcp_ok(&val.to_string()),
                Err(err) => mcp_err(&format!("pr_read failed: {err:#}")),
            };
        }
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
        let Some(raw) = args
            .get("url")
            .or_else(|| args.get("key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return mcp_err("`url` or `key` is required");
        };
        match crate::issues::fetch_issue(raw).await {
            Ok(details) => mcp_ok(&serde_json::to_string_pretty(&details).unwrap_or_default()),
            Err(err) => mcp_err(&format!("issue_read failed: {err:#}")),
        }
    }

    async fn handle_issue_list(&self, args: &Value) -> Value {
        let tracker = args.get("tracker").and_then(Value::as_str);
        let state = args.get("state").and_then(Value::as_str);
        let query = args.get("query").and_then(Value::as_str);
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
        let root = self.active_root();
        match crate::issues::list_issues(&root, tracker, state, query, limit).await {
            Ok(items) => mcp_ok(&json!({ "issues": items }).to_string()),
            Err(err) => mcp_err(&format!("issue_list failed: {err:#}")),
        }
    }

    async fn handle_link_issue(&self, grant: &Grant, args: &Value) -> Value {
        let Some(raw) = args
            .get("url")
            .or_else(|| args.get("key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return mcp_err("`url` or `key` is required");
        };
        let parsed = match crate::issues::parse_issue_url(raw) {
            Ok(r) => r,
            Err(err) => return mcp_err(&format!("{err:#}")),
        };
        let fetched = crate::issues::fetch_issue(raw).await.ok();
        let linked = crate::issues::LinkedIssue {
            url: fetched.as_ref().map(|d| d.issue.url.clone()).unwrap_or(parsed.url),
            key: fetched
                .as_ref()
                .and_then(|d| d.issue.key.clone())
                .or(parsed.key)
                .unwrap_or_else(|| format!("#{}", parsed.number)),
            host: parsed.host.as_str().to_string(),
            title: fetched.as_ref().map(|d| d.title.clone()),
            state: fetched.and_then(|d| d.state),
        };
        let root = self.active_root();
        match crate::issues::link_issue_to_run(&root, &grant.run, linked.clone()) {
            Ok(links) => mcp_ok(&json!({ "ok": true, "issue": linked, "count": links.issues.len() }).to_string()),
            Err(err) => mcp_err(&format!("link_issue failed: {err:#}")),
        }
    }

    fn handle_unlink_issue(&self, grant: &Grant, args: &Value) -> Value {
        let Some(raw) = args
            .get("url")
            .or_else(|| args.get("key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return mcp_err("`url` or `key` is required");
        };
        let root = self.active_root();
        match crate::issues::unlink_issue_from_run(&root, &grant.run, raw) {
            Ok((removed, links)) => mcp_ok(&json!({ "ok": true, "removed": removed, "count": links.issues.len() }).to_string()),
            Err(err) => mcp_err(&format!("unlink_issue failed: {err:#}")),
        }
    }

    fn handle_list_run_issues(&self, grant: &Grant) -> Value {
        let links = crate::issues::load_links(&self.active_root(), &grant.run);
        mcp_ok(&json!({ "issues": links.issues }).to_string())
    }

    async fn handle_link_pr(&self, grant: &Grant, args: &Value) -> Value {
        let num = args.get("number").and_then(Value::as_u64).unwrap_or(0);
        let raw_url = args.get("url").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if num == 0 && raw_url.is_empty() {
            return mcp_err("`url` or `number` is required");
        }
        let parsed_num = if num > 0 {
            num
        } else {
            raw_url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let linked = crate::issues::LinkedPullRequest {
            url: if raw_url.is_empty() { format!("pr:{parsed_num}") } else { raw_url.to_string() },
            number: parsed_num,
            host: args.get("host").and_then(Value::as_str).map(str::to_string),
            repository: args.get("repository").and_then(Value::as_str).map(str::to_string),
            title: args.get("title").and_then(Value::as_str).map(str::to_string),
            state: args.get("state").and_then(Value::as_str).map(str::to_string),
            base: None,
            head: None,
            stack_order: 0,
            watching: false,
            until: None,
        };
        let root = self.active_root();
        match crate::issues::link_pr_to_run(&root, &grant.run, linked.clone()) {
            Ok(links) => mcp_ok(&json!({ "ok": true, "pull_request": linked, "count": links.pull_requests.len() }).to_string()),
            Err(err) => mcp_err(&format!("link_pull_request failed: {err:#}")),
        }
    }

    fn handle_unlink_pr(&self, grant: &Grant, args: &Value) -> Value {
        let key = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| args.get("number").and_then(Value::as_u64).map(|n| n.to_string()))
            .unwrap_or_default();
        if key.is_empty() {
            return mcp_err("`url` or `number` is required");
        }
        let root = self.active_root();
        match crate::issues::unlink_pr_from_run(&root, &grant.run, &key) {
            Ok((removed, links)) => mcp_ok(&json!({ "ok": true, "removed": removed, "count": links.pull_requests.len() }).to_string()),
            Err(err) => mcp_err(&format!("unlink_pull_request failed: {err:#}")),
        }
    }

    fn handle_list_run_prs(&self, grant: &Grant) -> Value {
        let links = crate::issues::load_links(&self.active_root(), &grant.run);
        mcp_ok(&json!({ "pull_requests": links.pull_requests }).to_string())
    }

    fn handle_run_link(&self, grant: &Grant, args: &Value) -> Value {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
        let root = self.active_root();
        match action {
            "list" => {
                let links = crate::issues::load_links(&root, &grant.run);
                mcp_ok(&json!({ "runs": links.runs }).to_string())
            }
            "link" => {
                let Some(target) = args.get("target_run").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`target_run` is required for action='link'");
                };
                let relation = args.get("relation").and_then(Value::as_str).unwrap_or("relates_to").to_string();
                let title = args.get("title").and_then(Value::as_str).map(str::to_string);
                let linked = crate::issues::LinkedRun {
                    run_id: target.to_string(),
                    relation,
                    title,
                    created_at: Some(crate::time::rfc3339_now()),
                };
                match crate::issues::link_run_to_run(&root, &grant.run, linked) {
                    Ok(links) => mcp_ok(&json!({ "ok": true, "runs": links.runs }).to_string()),
                    Err(err) => mcp_err(&format!("run_link failed: {err:#}")),
                }
            }
            "unlink" => {
                let Some(target) = args.get("target_run").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`target_run` is required for action='unlink'");
                };
                match crate::issues::unlink_run_from_run(&root, &grant.run, target) {
                    Ok((removed, links)) => mcp_ok(&json!({ "ok": true, "removed": removed, "runs": links.runs }).to_string()),
                    Err(err) => mcp_err(&format!("run_link unlink failed: {err:#}")),
                }
            }
            other => mcp_err(&format!("unknown run_link action `{other}`")),
        }
    }

    fn handle_write_pr_guide(&self, grant: &Grant, args: &Value) -> Value {
        let root = self.active_root();
        let diff_text = crate::git::working_diff(&root, false, None).unwrap_or_default();
        let numstat = crate::git::git_readonly(&root, &["diff", "--numstat"]).unwrap_or_default();
        let stats = crate::review_tour::parse_numstat(&numstat);
        let tour = crate::review_tour::build_review_tour(&root, &diff_text, stats, None);
        let key = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| args.get("number").and_then(Value::as_u64).map(|n| format!("pr:{n}")))
            .unwrap_or_else(|| format!("run:{}", grant.run));
        let summary = args
            .get("summary")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Review tour covering {} file(s) across {} layers.", tour.files.len(), tour.layers.len()));
        let mut links = crate::issues::load_links(&root, &grant.run);
        links.pr_guides.retain(|g| g.key != key);
        let rec = crate::issues::PrGuideRecord {
            key,
            url: args.get("url").and_then(Value::as_str).map(str::to_string),
            number: args.get("number").and_then(Value::as_u64),
            summary,
            layers: serde_json::to_value(&tour).unwrap_or(Value::Null),
            updated_at: crate::time::rfc3339_now(),
        };
        links.pr_guides.push(rec.clone());
        match crate::issues::save_links(&root, &grant.run, &links) {
            Ok(()) => mcp_ok(&json!({ "ok": true, "guide": rec }).to_string()),
            Err(err) => mcp_err(&format!("write_pr_guide failed: {err:#}")),
        }
    }

    fn handle_read_pr_guide(&self, grant: &Grant, args: &Value) -> Value {
        let key = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| args.get("number").and_then(Value::as_u64).map(|n| format!("pr:{n}")));
        let links = crate::issues::load_links(&self.active_root(), &grant.run);
        let guide = match key {
            Some(k) => links.pr_guides.into_iter().find(|g| g.key == k),
            None => links.pr_guides.into_iter().last(),
        };
        mcp_ok(&json!({ "guide": guide }).to_string())
    }

    async fn handle_proc_start(&self, grant: &Grant, args: &Value) -> Value {
        let Some(command) = args.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`command` is required");
        };
        if self.procs.lock().unwrap().len() >= MAX_MANAGED_PROCS {
            return mcp_err(&format!("maximum of {MAX_MANAGED_PROCS} background processes already active; kill one first"));
        }
        let persist = args.get("persist").and_then(Value::as_bool).unwrap_or(false);
        let needs_user_action = args.get("needs_user_action").and_then(Value::as_bool).unwrap_or(false);
        let action_hint = args
            .get("action_hint")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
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
        let (mut child, guard, pgid) = if persist {
            match tm_harness::spawn_detached(&mut cmd) {
                Ok((ch, pgid)) => (ch, None, pgid),
                Err(err) => return mcp_err(&format!("could not start persistent process: {err}")),
            }
        } else {
            match tm_harness::spawn_grouped(&mut cmd) {
                Ok((ch, guard)) => {
                    let pgid = ch.id().unwrap_or(0);
                    (ch, Some(guard), pgid)
                }
                Err(err) => return mcp_err(&format!("could not start process: {err}")),
            }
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
        let needs_arc = Arc::new(Mutex::new(needs_user_action));
        let hint_arc = Arc::new(Mutex::new(action_hint.clone()));
        let child_arc = Arc::new(tokio::sync::Mutex::new(child));
        if needs_user_action {
            self.emit_background_input(grant, &id, command, action_hint.as_deref());
            self.spawn_exit_clear_watcher(
                grant.run.clone(),
                WebRole::agent_tag(grant),
                id.clone(),
                child_arc.clone(),
                exited.clone(),
                needs_arc.clone(),
            );
        }
        let proc_entry = ManagedProc {
            id: id.clone(),
            command: command.to_string(),
            cwd: cwd.clone(),
            logs,
            exited,
            child: child_arc,
            guard,
            pgid,
            persist,
            needs_user_action: needs_arc,
            action_hint: hint_arc,
        };
        self.procs.lock().unwrap().insert(id.clone(), proc_entry);
        mcp_ok(
            &json!({
                "proc_id": id,
                "command": command,
                "cwd": cwd.display().to_string(),
                "status": "running",
                "persist": persist,
                "needs_user_action": needs_user_action,
            })
            .to_string(),
        )
    }

    fn emit_background_input(&self, grant: &Grant, proc_id: &str, command: &str, hint: Option<&str>) {
        if let Some(live) = self.live.read().unwrap().as_ref() {
            let prompt = hint
                .map(str::to_string)
                .unwrap_or_else(|| format!("Background command `{command}` needs user input"));
            live.push(
                &grant.run,
                &WebRole::agent_tag(grant),
                "interaction_requested",
                json!({
                    "id": proc_id,
                    "run": grant.run,
                    "kind": "background_input",
                    "prompt": prompt,
                }),
            );
        }
    }

    fn spawn_exit_clear_watcher(
        &self,
        run: String,
        agent_tag: Value,
        proc_id: String,
        child: Arc<tokio::sync::Mutex<tokio::process::Child>>,
        exited: Arc<Mutex<Option<i32>>>,
        needs: Arc<Mutex<bool>>,
    ) {
        let live_opt = self.live.read().unwrap().clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let done_code = {
                    let mut ch = child.lock().await;
                    match ch.try_wait() {
                        Ok(Some(st)) => Some(st.code().unwrap_or(-1)),
                        Ok(None) => None,
                        Err(_) => Some(-1),
                    }
                };
                if let Some(code) = done_code {
                    *exited.lock().unwrap() = Some(code);
                    let was_waiting = std::mem::replace(&mut *needs.lock().unwrap(), false);
                    if was_waiting && let Some(ref live) = live_opt {
                        live.push(
                            &run,
                            &agent_tag,
                            "interaction_resolved",
                            json!({ "id": proc_id, "exit_code": code }),
                        );
                    }
                    break;
                }
            }
        });
    }

    async fn handle_proc_status(&self, grant: &Grant, args: &Value) -> Value {
        let Some(id) = args.get("proc_id").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`proc_id` is required");
        };
        let tail = args.get("tail_lines").and_then(Value::as_u64).unwrap_or(50).clamp(1, MAX_LOG_LINES as u64) as usize;
        let (child_arc, logs_arc, exited_arc, command, persist, needs_arc, hint_arc) = {
            let guard = self.procs.lock().unwrap();
            let Some(p) = guard.get(id) else {
                return mcp_err(&format!("unknown proc_id `{id}`"));
            };
            (
                p.child.clone(),
                p.logs.clone(),
                p.exited.clone(),
                p.command.clone(),
                p.persist,
                p.needs_user_action.clone(),
                p.action_hint.clone(),
            )
        };
        {
            let mut ch = child_arc.lock().await;
            if let Ok(Some(status)) = ch.try_wait() {
                *exited_arc.lock().unwrap() = Some(status.code().unwrap_or(-1));
            }
        }
        let code = *exited_arc.lock().unwrap();
        if code.is_some() {
            let was_waiting = std::mem::replace(&mut *needs_arc.lock().unwrap(), false);
            if was_waiting && let Some(live) = self.live.read().unwrap().as_ref() {
                live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "interaction_resolved",
                    json!({ "id": id, "exit_code": code }),
                );
            }
        } else if let Some(req_needs) = args.get("needs_user_action").and_then(Value::as_bool) {
            let hint_arg = args
                .get("action_hint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(ref h) = hint_arg {
                *hint_arc.lock().unwrap() = Some(h.clone());
            }
            let prev = std::mem::replace(&mut *needs_arc.lock().unwrap(), req_needs);
            if req_needs && !prev {
                let effective_hint = hint_arc.lock().unwrap().clone();
                self.emit_background_input(grant, id, &command, effective_hint.as_deref());
                self.spawn_exit_clear_watcher(
                    grant.run.clone(),
                    WebRole::agent_tag(grant),
                    id.to_string(),
                    child_arc,
                    exited_arc,
                    needs_arc.clone(),
                );
            } else if !req_needs && prev && let Some(live) = self.live.read().unwrap().as_ref() {
                live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "interaction_resolved",
                    json!({ "id": id }),
                );
            }
        }
        let needs_user_action = *needs_arc.lock().unwrap();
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
                "persist": persist,
                "needs_user_action": needs_user_action,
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
                    "persist": p.persist,
                    "needs_user_action": *p.needs_user_action.lock().unwrap(),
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
                } else {
                    tm_harness::kill_group(p.pgid);
                    let mut ch = p.child.lock().await;
                    let _ = ch.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), ch.wait()).await;
                }
                mcp_ok(&format!("killed {id}"))
            }
            None => mcp_err(&format!("unknown proc_id `{id}`")),
        }
    }

    async fn handle_git_tool(&self, args: &Value) -> Value {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("status");
        let root = self.active_root();
        let path_arg = args.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if let Some(p) = path_arg
            && !tm_core::safe_rel(p)
        {
            return mcp_err("`path` must be relative to the project root");
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(15).clamp(1, 50);
        let mut git_args: Vec<String> = match action {
            "status" => vec!["status".into(), "--short".into(), "--branch".into()],
            "diff" => {
                let mut v = vec!["diff".into(), "--stat".into()];
                if args.get("full").and_then(Value::as_bool).unwrap_or(false) {
                    v = vec!["diff".into()];
                }
                if let Some(p) = path_arg {
                    v.push("--".into());
                    v.push(p.to_string());
                }
                v
            }
            "log" => vec!["log".into(), format!("-n{limit}"), "--oneline".into(), "--decorate".into()],
            "branches" => vec!["branch".into(), "-a".into(), "--no-color".into()],
            "blame" => {
                let Some(p) = path_arg else {
                    return mcp_err("`path` is required for git_tool(action=\"blame\")");
                };
                vec!["blame".into(), "-L".into(), format!("1,{limit}"), "--".into(), p.to_string()]
            }
            other => return mcp_err(&format!("unknown git_tool action `{other}`")),
        };
        let mut cmd = Command::new("git");
        cmd.args(&git_args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let _ = &mut git_args;
        match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let clipped: String = text.chars().take(16_000).collect();
                mcp_ok(if clipped.trim().is_empty() { "(clean / empty)" } else { &clipped })
            }
            Ok(Ok(out)) => mcp_err(&format!("git {action} failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
            Ok(Err(err)) => mcp_err(&format!("could not run git: {err}")),
            Err(_) => mcp_err("git timed out"),
        }
    }

    async fn handle_pr_tool(&self, args: &Value) -> Value {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return mcp_err("`action` is required (create | comment | ci_rerun)");
        };
        match action {
            "create" => {
                let Some(title) = args.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`title` is required for pr_tool(create)");
                };
                let body = args.get("body").and_then(Value::as_str).unwrap_or("");
                let head = args.get("head").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                let labels: Vec<String> = args
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
                    .unwrap_or_default();
                let root = self.active_root();
                let (cwd, resolved_head) = if let Some(branch) = head {
                    match resolve_worktree_for_branch(&root, branch) {
                        Ok(wt) => (wt, Some(branch.to_string())),
                        Err(reason) => return mcp_err(&format!("[worktree_missing] {reason}")),
                    }
                } else {
                    let cur = crate::git::current_branch(&root);
                    (root, cur)
                };
                if let Some(ref expected) = resolved_head
                    && crate::git::current_branch(&cwd).as_deref() != Some(expected.as_str())
                {
                    return mcp_err(&format!(
                        "[worktree_missing] worktree `{}` switched away from branch `{expected}` before PR creation",
                        cwd.display()
                    ));
                }
                let mut gh_args: Vec<String> = vec![
                    "pr".into(),
                    "create".into(),
                    "--title".into(),
                    title.into(),
                    "--body".into(),
                    body.into(),
                ];
                if let Some(ref h) = resolved_head {
                    gh_args.extend(["--head".into(), h.clone()]);
                }
                if args.get("draft").and_then(Value::as_bool).unwrap_or(false) {
                    gh_args.push("--draft".into());
                }
                for label in &labels {
                    gh_args.extend(["--label".into(), label.clone()]);
                }
                let refs: Vec<&str> = gh_args.iter().map(String::as_str).collect();
                match self.run_gh_in(&cwd, &refs).await {
                    Ok(out) => {
                        let url = out.lines().map(str::trim).rfind(|l| l.starts_with("http")).unwrap_or(out.trim());
                        mcp_ok(&json!({ "ok": true, "url": url, "head_branch": resolved_head }).to_string())
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        let kind = classify_pr_error(&msg);
                        mcp_err(&format!("[{kind}] pr create failed: {msg}"))
                    }
                }
            }
            "comment" => {
                let Some(body) = args.get("body").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`body` is required for pr_tool(comment)");
                };
                let num_str = args.get("number").and_then(Value::as_u64).map(|n| n.to_string());
                let mut gh_args = vec!["pr", "comment"];
                if let Some(ref n) = num_str {
                    gh_args.push(n.as_str());
                }
                gh_args.extend(["--body", body]);
                match self.run_gh(&gh_args).await {
                    Ok(out) => mcp_ok(if out.trim().is_empty() { "comment posted" } else { &out }),
                    Err(err) => {
                        let msg = format!("{err:#}");
                        mcp_err(&format!("[{}] pr comment failed: {msg}", classify_pr_error(&msg)))
                    }
                }
            }
            "ci_rerun" => {
                let Some(run_id) = args.get("run_id").and_then(Value::as_u64) else {
                    return mcp_err("`run_id` is required for pr_tool(ci_rerun)");
                };
                let id_str = run_id.to_string();
                match self.run_gh(&["run", "rerun", &id_str, "--failed"]).await {
                    Ok(out) => mcp_ok(if out.trim().is_empty() { "re-triggered failed CI jobs" } else { &out }),
                    Err(err) => {
                        let msg = format!("{err:#}");
                        mcp_err(&format!("[{}] ci_rerun failed: {msg}", classify_pr_error(&msg)))
                    }
                }
            }
            other => mcp_err(&format!("unknown pr_tool action `{other}`")),
        }
    }

    async fn handle_http_probe(&self, args: &Value) -> Value {
        let Some(raw_url) = args.get("url").and_then(Value::as_str).map(str::trim) else {
            return mcp_err("`url` is required (must be http://127.0.0.1:<port>/... or http://localhost:<port>/...)");
        };
        if !is_loopback_http_url(raw_url) {
            return mcp_err("http_probe is strictly confined to local loopback URLs (http://127.0.0.1:<port>/... or http://localhost:<port>/...); use web_fetch for external HTTPS URLs");
        }
        let method = args.get("method").and_then(Value::as_str).unwrap_or("GET").to_ascii_uppercase();
        let url = raw_url.to_string();
        let body = args.get("body").cloned();
        let headers: Vec<(String, String)> = args
            .get("headers")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default();
        let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
            let mut req = agent.request(&method, &url);
            let has_ct = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            for (k, v) in headers {
                req = req.set(&k, &v);
            }
            let resp = match body {
                Some(Value::String(s)) => {
                    let trimmed = s.trim_start();
                    if !has_ct && (trimmed.starts_with('{') || trimmed.starts_with('[')) {
                        req = req.set("Content-Type", "application/json");
                    }
                    req.send_string(&s)
                }
                Some(v) if !v.is_null() => req.send_json(v),
                _ => req.call(),
            };
            let resp = match resp {
                Ok(r) => r,
                Err(ureq::Error::Status(_, r)) => r,
                Err(err) => anyhow::bail!("http_probe failed: {err}"),
            };
            let status = resp.status();
            let content_type = resp.header("content-type").unwrap_or("").to_string();
            let text = resp.into_string().unwrap_or_default();
            let clipped: String = text.chars().take(12_000).collect();
            Ok(json!({ "status": status, "content_type": content_type, "body": clipped }))
        })
        .await;
        match res {
            Ok(Ok(val)) => mcp_ok(&serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())),
            Ok(Err(err)) => mcp_err(&format!("{err:#}")),
            Err(err) => mcp_err(&format!("http_probe panicked: {err}")),
        }
    }

    async fn handle_port_inspect(&self) -> Value {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "command -v ss >/dev/null && ss -tlnp || (command -v lsof >/dev/null && lsof -nP -iTCP -sTCP:LISTEN) || echo 'neither ss nor lsof available'"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
            Ok(Ok(out)) => {
                let text = String::from_utf8_lossy(&out.stdout);
                let clipped: String = text.chars().take(8000).collect();
                mcp_ok(clipped.trim())
            }
            Ok(Err(err)) => mcp_err(&format!("port_inspect failed: {err}")),
            Err(_) => mcp_err("port_inspect timed out"),
        }
    }

    fn handle_memory_tool(&self, args: &Value) -> Value {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("read");
        let path = self.active_root().join(".taskmaster").join("memory.md");
        match action {
            "read" => match std::fs::read_to_string(&path) {
                Ok(text) if !text.trim().is_empty() => mcp_ok(&text),
                _ => mcp_ok("(no project memory recorded yet)"),
            },
            "append" => {
                let Some(note) = args.get("note").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return mcp_err("`note` is required for memory_tool(append)");
                };
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
                if !existing.is_empty() && !existing.ends_with('\n') {
                    existing.push('\n');
                }
                existing.push_str("- ");
                existing.push_str(note);
                existing.push('\n');
                match std::fs::write(&path, existing) {
                    Ok(()) => mcp_ok("Appended note to .taskmaster/memory.md"),
                    Err(err) => mcp_err(&format!("could not write memory.md: {err}")),
                }
            }
            other => mcp_err(&format!("unknown memory_tool action `{other}`")),
        }
    }
}

pub fn resolve_worktree_for_branch(repo: &Path, branch: &str) -> Result<PathBuf, String> {
    let branch_ref = format!("refs/heads/{branch}");
    let out = crate::git::git_readonly(repo, &["worktree", "list", "--porcelain"])
        .map_err(|e| format!("failed to list git worktrees: {e:#}"))?;
    let mut cur_path: Option<PathBuf> = None;
    let mut cur_branch: Option<String> = None;
    for line in out.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if let (Some(p), Some(b)) = (cur_path.take(), cur_branch.take())
                && b == branch_ref
            {
                return Ok(p);
            }
            cur_path = None;
            cur_branch = None;
        } else if let Some(rest) = line.strip_prefix("worktree ") {
            cur_path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = line.strip_prefix("branch ") {
            cur_branch = Some(rest.trim().to_string());
        }
    }
    Err(format!(
        "no worktree has branch `{branch}` checked out; check it out in a worktree before creating a PR"
    ))
}

fn classify_pr_error(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("not logged") || lower.contains("authentication") || lower.contains("gh auth login") || lower.contains("401") {
        "auth"
    } else if lower.contains("no commits between") || lower.contains("head sha can't be blank") {
        "no_commits"
    } else if lower.contains("already exists") {
        "already_exists"
    } else if lower.contains("not a git repository") || lower.contains("could not resolve to a repository") {
        "repo_missing"
    } else {
        "provider_error"
    }
}

pub fn is_loopback_http_url(url: &str) -> bool {
    let Some(rest) = url.trim().strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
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
                "description": "Read the current branch's (or numbered/URL) pull request state, review decision, checks, and comments across GitHub/GitLab/Bitbucket/Gitea.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "number": { "type": "integer" },
                        "url": { "type": "string" }
                    }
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
                "description": "Read a GitHub, GitLab, Linear, or Jira issue's title, body, labels, and comments from its HTTPS URL or key.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "key": { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "issue_list",
                "description": "List open/closed issues in the project's configured tracker (Linear, Jira, or GitHub).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "tracker": { "type": "string", "enum": ["linear", "jira", "github"] },
                        "state": { "type": "string", "enum": ["open", "closed", "all"] },
                        "query": { "type": "string" },
                        "limit": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "list_run_issues",
                "description": "List all issues linked to this run.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "list_run_pull_requests",
                "description": "List pull requests linked to this run in stack order.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "read_pr_guide",
                "description": "Read a stored graph-backed PR change-stack review guide.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "number": { "type": "integer" }, "url": { "type": "string" } }
                }
            }),
            json!({
                "name": "git_tool",
                "description": "Structured git inspection without shell: status, diff, log, branches, or blame.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["status", "diff", "log", "branches", "blame"] },
                        "path": { "type": "string", "description": "Optional relative file path (required for blame)" },
                        "full": { "type": "boolean", "description": "Full patch diff instead of --stat" },
                        "limit": { "type": "integer", "description": "Max commits or lines (default 15)" }
                    }
                }
            }),
            json!({
                "name": "memory_tool",
                "description": "Read or append durable project conventions and gotchas in .taskmaster/memory.md.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["read", "append"] },
                        "note": { "type": "string", "description": "One-line convention or pitfall to append" }
                    }
                }
            }),
        ];

        if matches!(role, WebRole::Worker | WebRole::Planner) {
            out.extend([
                json!({
                    "name": "pr_tool",
                    "description": "Write-side PR & CI actions: open a PR (supports sibling worktree `head` and `labels`), post a PR comment, or re-run failed CI jobs.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["action"],
                        "properties": {
                            "action": { "type": "string", "enum": ["create", "comment", "ci_rerun"] },
                            "title": { "type": "string" },
                            "body": { "type": "string" },
                            "head": { "type": "string", "description": "Optional branch name checked out in another worktree" },
                            "labels": { "type": "array", "items": { "type": "string" } },
                            "draft": { "type": "boolean" },
                            "number": { "type": "integer" },
                            "run_id": { "type": "integer" }
                        }
                    }
                }),
                json!({
                    "name": "http_probe",
                    "description": "Test a local dev API server on http://127.0.0.1:<port> or http://localhost:<port> (GET/POST/PUT/PATCH/DELETE + headers + JSON body).",
                    "inputSchema": {
                        "type": "object",
                        "required": ["url"],
                        "properties": {
                            "url": { "type": "string" },
                            "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"] },
                            "headers": { "type": "object" },
                            "body": { "type": "string", "description": "Optional JSON or raw text request body" }
                        }
                    }
                }),
                json!({
                    "name": "port_inspect",
                    "description": "List listening TCP ports on this machine and the processes holding them.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "proc_start",
                    "description": "Start a managed background process (e.g. dev server or CLI login) inside the workspace.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["command"],
                        "properties": {
                            "command": { "type": "string" },
                            "cwd": { "type": "string", "description": "Optional relative subdirectory" },
                            "persist": { "type": "boolean", "description": "Keep running after the run/turn settles (for dev servers)" },
                            "needs_user_action": { "type": "boolean", "description": "Alert user that this background command awaits human sign-in or input" },
                            "action_hint": { "type": "string" }
                        }
                    }
                }),
                json!({
                    "name": "proc_status",
                    "description": "Check whether a managed background process is running, tail its recent output, or update `needs_user_action`.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["proc_id"],
                        "properties": {
                            "proc_id": { "type": "string" },
                            "tail_lines": { "type": "integer" },
                            "needs_user_action": { "type": "boolean" },
                            "action_hint": { "type": "string" }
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
                json!({
                    "name": "watch_pull_request",
                    "description": "Watch an open PR in the background and wake the run (via follow-up note + live event) when checks fail, pass, merge, or new reviews arrive.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "number": { "type": "integer" },
                            "url": { "type": "string" },
                            "until": { "type": "string", "enum": ["checks", "merged"] }
                        }
                    }
                }),
                json!({
                    "name": "unwatch_pull_request",
                    "description": "Stop background watching on a pull request.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["number"],
                        "properties": { "number": { "type": "integer" } }
                    }
                }),
                json!({
                    "name": "link_issue",
                    "description": "Link a GitHub, GitLab, Linear, or Jira issue to this run.",
                    "inputSchema": { "type": "object", "properties": { "url": { "type": "string" }, "key": { "type": "string" } } }
                }),
                json!({
                    "name": "unlink_issue",
                    "description": "Unlink an issue from this run.",
                    "inputSchema": { "type": "object", "properties": { "url": { "type": "string" }, "key": { "type": "string" } } }
                }),
                json!({
                    "name": "link_pull_request",
                    "description": "Link a pull request URL or number to this run.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "url": { "type": "string" },
                            "number": { "type": "integer" },
                            "title": { "type": "string" },
                            "state": { "type": "string" }
                        }
                    }
                }),
                json!({
                    "name": "unlink_pull_request",
                    "description": "Remove a pull request link from this run.",
                    "inputSchema": { "type": "object", "properties": { "url": { "type": "string" }, "number": { "type": "integer" } } }
                }),
                json!({
                    "name": "run_link",
                    "description": "Link, unlink, or list cross-run dependencies and related runs.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string", "enum": ["list", "link", "unlink"] },
                            "target_run": { "type": "string", "description": "Related run id" },
                            "relation": { "type": "string", "enum": ["depends_on", "follows", "relates_to"] },
                            "title": { "type": "string" }
                        }
                    }
                }),
                json!({
                    "name": "write_pr_guide",
                    "description": "Build and save a graph-backed PR change-stack review tour guide for this run.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "number": { "type": "integer" },
                            "url": { "type": "string" },
                            "summary": { "type": "string" }
                        }
                    }
                }),
                json!({
                    "name": "device_open",
                    "description": "Boot an Android AVD emulator or iOS Simulator (or inspect available simulators).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "platform": { "type": "string", "enum": ["android", "ios"] },
                            "target": { "type": "string", "description": "AVD name (Android) or simulator UDID/name (iOS)" }
                        }
                    }
                }),
                json!({
                    "name": "device_close",
                    "description": "Stop a running Android emulator or iOS simulator.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "platform": { "type": "string", "enum": ["android", "ios"] },
                            "device_id": { "type": "string" }
                        }
                    }
                }),
                json!({
                    "name": "device_list",
                    "description": "List connected Android (adb) devices/emulators and iOS simulators.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "device_screenshot",
                    "description": "Capture a PNG screenshot of a connected Android emulator/device or iOS simulator.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "device_id": { "type": "string" },
                            "platform": { "type": "string", "enum": ["android", "ios"] }
                        }
                    }
                }),
                json!({
                    "name": "device_act",
                    "description": "Send tap, text, keyevent, or URL open actions to a connected Android/iOS device.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["action"],
                        "properties": {
                            "action": { "type": "string", "enum": ["tap", "type", "key", "open_url"] },
                            "device_id": { "type": "string" },
                            "platform": { "type": "string", "enum": ["android", "ios"] },
                            "x": { "type": "integer" },
                            "y": { "type": "integer" },
                            "text": { "type": "string" },
                            "key": { "type": "string" },
                            "url": { "type": "string" }
                        }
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
            "issue_list" => Some(self.handle_issue_list(args).await),
            "list_run_issues" => Some(self.handle_list_run_issues(grant)),
            "list_run_pull_requests" => Some(self.handle_list_run_prs(grant)),
            "read_pr_guide" => Some(self.handle_read_pr_guide(grant, args)),
            "git_tool" => Some(self.handle_git_tool(args).await),
            "memory_tool" => Some(self.handle_memory_tool(args)),
            "pr_tool" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_pr_tool(args).await),
            "http_probe" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_http_probe(args).await),
            "port_inspect" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_port_inspect().await),
            "proc_start" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_start(grant, args).await),
            "proc_status" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_status(grant, args).await),
            "proc_list" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_list()),
            "proc_kill" if matches!(role, WebRole::Worker | WebRole::Planner) => Some(self.handle_proc_kill(args).await),
            _ => self.call_dev_ext(grant, name, args).await,
        }
    }
}

impl DevTools {
    async fn handle_watch_pr(&self, grant: &Grant, args: &Value) -> Value {
        let url_arg = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let num = args.get("number").and_then(Value::as_u64).unwrap_or_else(|| {
            url_arg
                .as_deref()
                .and_then(|u| u.trim_end_matches('/').rsplit('/').next())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        });
        if num == 0 && url_arg.is_none() {
            return mcp_err("`number` or `url` is required");
        }
        let key = if num > 0 { num.to_string() } else { url_arg.clone().unwrap_or_default() };
        let until = args.get("until").and_then(Value::as_str).unwrap_or("checks").to_string();
        let root = self.active_root();
        let live_opt = self.live.read().unwrap().clone();
        let run_id = grant.run.clone();
        let agent_tag = WebRole::agent_tag(grant);
        let _ = crate::issues::link_pr_to_run(
            &root,
            &run_id,
            crate::issues::LinkedPullRequest {
                url: url_arg.clone().unwrap_or_else(|| format!("pr:{key}")),
                number: num,
                host: None,
                repository: None,
                title: None,
                state: None,
                base: None,
                head: None,
                stack_order: 0,
                watching: true,
                until: Some(until.clone()),
            },
        );
        if let Some(ref live) = live_opt {
            live.push(
                &run_id,
                &agent_tag,
                "watch_pull_request",
                json!({ "number": num, "url": url_arg, "until": until }),
            );
        }
        let watch_target = url_arg.clone().unwrap_or_else(|| key.clone());
        let watch_key = key.clone();
        let watch_url = url_arg.clone();
        let handle = tokio::spawn(async move {
            let mut last_state = String::new();
            for _ in 0..120 {
                let out = tokio::process::Command::new("gh")
                    .current_dir(&root)
                    .args(["pr", "view", &watch_target, "--json", "state,mergeStateStatus,statusCheckRollup,reviewDecision,url"])
                    .output()
                    .await;
                if let Ok(o) = out
                    && o.status.success()
                {
                    let cur = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if !last_state.is_empty() && cur != last_state {
                        let summary: String = cur.chars().take(280).collect();
                        crate::notify::send_desktop(&format!("PR #{watch_key} update"), &summary);
                        if let Some(ref live) = live_opt {
                            live.push(
                                &run_id,
                                &agent_tag,
                                "pr_watch_wake",
                                json!({ "number": num, "url": watch_url, "state": summary }),
                            );
                            let _ = live.add_note_full(
                                &run_id,
                                "master",
                                &format!("PR #{watch_key} state updated: {summary}"),
                                None,
                                false,
                            );
                            live.notify_events(&run_id);
                        }
                        if cur.contains("\"MERGED\"") || cur.contains("\"CLOSED\"") || until == "checks" {
                            break;
                        }
                    }
                    last_state = cur;
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        if let Some(prev) = self.pr_watches.lock().unwrap().insert(key, handle.abort_handle()) {
            prev.abort();
        }
        mcp_ok(&json!({ "watching": true, "number": num, "url": url_arg }).to_string())
    }

    fn handle_unwatch_pr(&self, args: &Value) -> Value {
        let key = args.get("number").and_then(Value::as_u64).map(|n| n.to_string()).unwrap_or_default();
        let removed = self.pr_watches.lock().unwrap().remove(&key).map(|h| {
            h.abort();
            true
        }).unwrap_or(false);
        mcp_ok(&json!({ "unwatched": removed, "number": key }).to_string())
    }

    pub async fn list_devices_json() -> Value {
        let mut devices = Vec::new();
        let mut available = Vec::new();
        if let Ok(out) = tokio::process::Command::new("adb").args(["devices", "-l"]).output().await
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
                let t = line.trim();
                if !t.is_empty() {
                    let id = t.split_whitespace().next().unwrap_or("").to_string();
                    devices.push(json!({ "platform": "android", "id": id, "raw": t }));
                }
            }
        }
        if let Ok(out) = tokio::process::Command::new("emulator").arg("-list-avds").output().await
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let t = line.trim();
                if !t.is_empty() {
                    available.push(json!({ "platform": "android", "name": t }));
                }
            }
        }
        if cfg!(target_os = "macos")
            && let Ok(out) = tokio::process::Command::new("xcrun").args(["simctl", "list", "devices", "booted"]).output().await
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let t = line.trim();
                if t.contains("(Booted)") {
                    devices.push(json!({ "platform": "ios", "id": t, "raw": t }));
                }
            }
        }
        json!({ "devices": devices, "available": available })
    }

    pub async fn open_device_json(platform: &str, target: Option<&str>) -> Result<Value, String> {
        let target = target.map(str::trim).filter(|s| !s.is_empty());
        if platform == "ios" {
            let Some(dev) = target else {
                return Err("`target` simulator UDID or name is required for iOS".into());
            };
            let out = tokio::process::Command::new("xcrun")
                .args(["simctl", "boot", dev])
                .output()
                .await
                .map_err(|e| format!("xcrun failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            return Ok(json!({ "ok": true, "platform": "ios", "target": dev }));
        }
        let Some(avd) = target else {
            return Err("`target` AVD name is required to boot Android emulator".into());
        };
        let mut cmd = tokio::process::Command::new("emulator");
        cmd.args(["-avd", avd, "-no-snapshot-save"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn().map_err(|e| format!("emulator launch failed: {e}"))?;
        Ok(json!({ "ok": true, "platform": "android", "target": avd, "booting": true }))
    }

    pub async fn close_device_json(platform: &str, dev_id: Option<&str>) -> Result<Value, String> {
        let dev_id = dev_id.map(str::trim).filter(|s| !s.is_empty());
        if platform == "ios" {
            let out = tokio::process::Command::new("xcrun")
                .args(["simctl", "shutdown", dev_id.unwrap_or("booted")])
                .output()
                .await
                .map_err(|e| format!("xcrun failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            return Ok(json!({ "ok": true, "platform": "ios" }));
        }
        let mut cmd = tokio::process::Command::new("adb");
        if let Some(id) = dev_id {
            cmd.args(["-s", id]);
        }
        cmd.args(["emu", "kill"]);
        let out = cmd.output().await.map_err(|e| format!("adb failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(json!({ "ok": true, "platform": "android" }))
    }

    pub async fn screenshot_device_json(platform: &str, dev_id: Option<&str>) -> Result<Value, String> {
        use base64::Engine as _;
        let dir = std::env::temp_dir().join("tm-devices");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!(
            "dev-{}.png",
            crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())
        ));
        let dev_id = dev_id.map(str::trim).filter(|s| !s.is_empty());
        if platform == "ios" {
            let mut cmd = tokio::process::Command::new("xcrun");
            cmd.args(["simctl", "io", dev_id.unwrap_or("booted"), "screenshot"]).arg(&path);
            let out = cmd.output().await.map_err(|e| format!("xcrun failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            return Ok(json!({
                "ok": true,
                "path": path.display().to_string(),
                "bytes": bytes.len(),
                "data_url": format!("data:image/png;base64,{b64}")
            }));
        }
        let mut cmd = tokio::process::Command::new("adb");
        if let Some(id) = dev_id {
            cmd.args(["-s", id]);
        }
        cmd.args(["exec-out", "screencap", "-p"]);
        let out = cmd.output().await.map_err(|e| format!("adb not found or failed: {e}"))?;
        if !out.status.success() {
            return Err(format!("adb screencap failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        std::fs::write(&path, &out.stdout).map_err(|e| format!("failed to write screenshot: {e}"))?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&out.stdout);
        Ok(json!({
            "ok": true,
            "path": path.display().to_string(),
            "bytes": out.stdout.len(),
            "data_url": format!("data:image/png;base64,{b64}")
        }))
    }

    pub async fn act_device_json(
        action: &str,
        dev_id: Option<&str>,
        x: Option<i64>,
        y: Option<i64>,
        text: Option<&str>,
        key: Option<&str>,
        url: Option<&str>,
    ) -> Result<Value, String> {
        let dev_id = dev_id.map(str::trim).filter(|s| !s.is_empty());
        let mut cmd = tokio::process::Command::new("adb");
        if let Some(id) = dev_id {
            cmd.args(["-s", id]);
        }
        cmd.arg("shell");
        match action {
            "tap" => {
                let x = x.unwrap_or(0).to_string();
                let y = y.unwrap_or(0).to_string();
                cmd.args(["input", "tap", &x, &y]);
            }
            "type" => {
                cmd.args(["input", "text", text.unwrap_or("")]);
            }
            "key" => {
                cmd.args(["input", "keyevent", key.unwrap_or("KEYCODE_ENTER")]);
            }
            "open_url" => {
                cmd.args(["am", "start", "-a", "android.intent.action.VIEW", "-d", url.unwrap_or("")]);
            }
            other => return Err(format!("unknown device_act `{other}`")),
        }
        let out = cmd.output().await.map_err(|e| format!("adb failed: {e}"))?;
        if !out.status.success() {
            return Err(format!("adb action failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(json!({ "ok": true, "action": action }))
    }

    async fn handle_device_list(&self) -> Value {
        mcp_ok(&Self::list_devices_json().await.to_string())
    }

    async fn handle_device_open(&self, args: &Value) -> Value {
        let platform = args.get("platform").and_then(Value::as_str).unwrap_or("android");
        let target = args.get("target").and_then(Value::as_str);
        match Self::open_device_json(platform, target).await {
            Ok(v) => mcp_ok(&v.to_string()),
            Err(e) => mcp_err(&e),
        }
    }

    async fn handle_device_close(&self, args: &Value) -> Value {
        let platform = args.get("platform").and_then(Value::as_str).unwrap_or("android");
        let dev_id = args.get("device_id").and_then(Value::as_str);
        match Self::close_device_json(platform, dev_id).await {
            Ok(v) => mcp_ok(&v.to_string()),
            Err(e) => mcp_err(&e),
        }
    }

    async fn handle_device_screenshot(&self, args: &Value) -> Value {
        let platform = args.get("platform").and_then(Value::as_str).unwrap_or("android");
        let dev_id = args.get("device_id").and_then(Value::as_str);
        match Self::screenshot_device_json(platform, dev_id).await {
            Ok(v) => mcp_ok(&v.to_string()),
            Err(e) => mcp_err(&e),
        }
    }

    async fn handle_device_act(&self, args: &Value) -> Value {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return mcp_err("`action` is required");
        };
        match Self::act_device_json(
            action,
            args.get("device_id").and_then(Value::as_str),
            args.get("x").and_then(Value::as_i64),
            args.get("y").and_then(Value::as_i64),
            args.get("text").and_then(Value::as_str),
            args.get("key").and_then(Value::as_str),
            args.get("url").and_then(Value::as_str),
        )
        .await
        {
            Ok(v) => mcp_ok(&v.to_string()),
            Err(e) => mcp_err(&e),
        }
    }

    async fn call_dev_ext(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Worker | WebRole::Planner) {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "watch_pull_request" => Some(self.handle_watch_pr(grant, args).await),
            "unwatch_pull_request" => Some(self.handle_unwatch_pr(args)),
            "link_issue" => Some(self.handle_link_issue(grant, args).await),
            "unlink_issue" => Some(self.handle_unlink_issue(grant, args)),
            "link_pull_request" => Some(self.handle_link_pr(grant, args).await),
            "unlink_pull_request" => Some(self.handle_unlink_pr(grant, args)),
            "run_link" => Some(self.handle_run_link(grant, args)),
            "write_pr_guide" => Some(self.handle_write_pr_guide(grant, args)),
            "device_open" => Some(self.handle_device_open(args).await),
            "device_close" => Some(self.handle_device_close(args).await),
            "device_list" => Some(self.handle_device_list().await),
            "device_screenshot" => Some(self.handle_device_screenshot(args).await),
            "device_act" => Some(self.handle_device_act(args).await),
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

        // Memory tool round-trip & loopback HTTP probe guard
        let mem_w = tools.call(&worker, "memory_tool", &json!({ "action": "append", "note": "Always run cargo clippy -D warnings" })).await.unwrap();
        assert_ne!(mem_w["isError"], true);
        let mem_r = tools.call(&verifier, "memory_tool", &json!({ "action": "read" })).await.unwrap();
        assert!(mem_r["content"][0]["text"].as_str().unwrap().contains("Always run cargo clippy"));
        let blocked_probe = tools.call(&worker, "http_probe", &json!({ "url": "https://example.com" })).await.unwrap();
        assert_eq!(blocked_probe["isError"], true);
        assert!(is_loopback_http_url("http://127.0.0.1:8737/api/health"));
        assert!(!is_loopback_http_url("http://169.254.169.254/latest"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_worktree_for_branch_finds_sibling_checkout_and_rejects_missing() {
        let root = std::env::temp_dir().join(format!("tm-dev-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main_repo = root.join("main");
        let wt_repo = root.join("wt-feat");
        std::fs::create_dir_all(&main_repo).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&main_repo).status().unwrap();
        crate::git::git(&main_repo, &["config", "user.name", "Test"]).unwrap();
        crate::git::git(&main_repo, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(main_repo.join("a.txt"), "hi\n").unwrap();
        crate::git::git(&main_repo, &["add", "."]).unwrap();
        crate::git::git(&main_repo, &["commit", "-q", "-m", "init"]).unwrap();
        crate::git::git(
            &main_repo,
            &["worktree", "add", "-q", "-b", "feat/sibling", &wt_repo.display().to_string(), "main"],
        )
        .unwrap();

        let found = resolve_worktree_for_branch(&main_repo, "feat/sibling").unwrap();
        assert_eq!(found.canonicalize().unwrap(), wt_repo.canonicalize().unwrap());

        let err = resolve_worktree_for_branch(&main_repo, "feat/not-checked-out").unwrap_err();
        assert!(err.contains("no worktree has branch `feat/not-checked-out` checked out"));

        let _ = crate::git::remove_worktree(&main_repo, &wt_repo);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn persistent_proc_survives_devtools_drop_and_role_tool_budget_stays_bounded() {
        let dir = std::env::temp_dir().join(format!("tm-dev-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let tools = DevTools::new(dir.clone());
        let worker = Grant { run: "r-persist".into(), page: "app".into(), unit: String::new() };
        let verifier = Grant { run: "r-persist".into(), page: "verifier".into(), unit: String::new() };

        // Role-based MCP context budget guard (T3 agentContextBudget pattern).
        let worker_bytes = serde_json::to_vec(&tools.tools(&worker)).unwrap().len();
        let verifier_bytes = serde_json::to_vec(&tools.tools(&verifier)).unwrap().len();
        assert!(worker_bytes < 10_000, "DevTools worker schema grew too large: {worker_bytes} bytes");
        assert!(verifier_bytes < worker_bytes, "verifier must receive a smaller tool list than worker");

        let started = tools
            .call(&worker, "proc_start", &json!({ "command": "sleep 15", "persist": true }))
            .await
            .unwrap();
        let meta: Value = serde_json::from_str(started["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta["persist"], true);
        let proc_id = meta["proc_id"].as_str().unwrap().to_string();
        let pgid = tools.procs.lock().unwrap().get(&proc_id).unwrap().pgid;
        assert!(pgid > 1);

        // Drop DevTools and confirm the detached persistent process group stays alive until killed.
        drop(tools);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(tm_harness::group_members(pgid) >= 1, "persistent process must survive DevTools drop");
        tm_harness::kill_group(pgid);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
