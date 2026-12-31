//! Commit, push, and open a pull request in one go, plus AI-drafted commit/PR words.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_harness::{HarnessEvent, PermissionMode, WorkerTask, WorktreeGate};
use tokio::sync::mpsc;

use super::scopes::{self, DiffOpts, DiffScope};
use super::{Commit, Open, Thread, Threads, work};
use crate::git;
use crate::time::rfc3339_now;

/// Last 16 KB of git, hook, and gh output kept in memory for the live ship view.
const SHIP_LINES_MAX: usize = 16 * 1024;
/// At most 5 stream updates per second while hooks print.
const STREAM_MIN_GAP: Duration = Duration::from_millis(200);
/// Hard cap for a commit hook that keeps printing (brief allows 30-minute hooks).
const COMMIT_HARD_CAP: Duration = Duration::from_secs(45 * 60);
/// Hard cap for network commands (push / gh) that keep printing.
const NETWORK_HARD_CAP: Duration = Duration::from_secs(10 * 60);
/// Max diff bytes sent to the engine when drafting commit/PR words.
const WORDS_DIFF_MAX: usize = 60 * 1024;
/// Max bytes of the person's messages included in the words brief.
const WORDS_MESSAGES_MAX: usize = 4 * 1024;
/// Max bytes of a PR template included in the words brief.
const WORDS_TEMPLATE_MAX: usize = 8 * 1024;
/// Timeout for drafting commit or PR words before falling back to the thread title.
const NAME_TIMEOUT: Duration = Duration::from_secs(60);
const WORDS_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ShipRequest {
    pub commit: bool,
    pub push: bool,
    pub pull: bool,
    pub message: String,
    pub paths: Vec<String>,
    pub all: bool,
    pub amend: bool,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShipProgress {
    pub step: String,
    pub steps: Vec<String>,
    pub state: String,
    pub lines: String,
    pub error: Option<String>,
    pub url: Option<String>,
    pub commit: Option<String>,
    pub since: String,
}

pub(super) struct ShipCancel {
    cancelled: AtomicBool,
    pgid: Mutex<Option<u32>>,
}

impl ShipCancel {
    fn new() -> Self {
        Self { cancelled: AtomicBool::new(false), pgid: Mutex::new(None) }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        let pid = *self.pgid.lock().unwrap();
        if let Some(pid) = pid {
            kill_process_group(pid);
        }
    }
}

pub(super) struct ShipSlot {
    pub(super) progress: ShipProgress,
    cancel: Arc<ShipCancel>,
}

/// Strip ANSI escape sequences (CSI, OSC, and 2-byte escapes) from terminal output.
pub(crate) fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: ESC [ ... final byte in 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: ESC ] ... BEL or ST (ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    // 2-byte escape sequence
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Rolling line buffer that strips ANSI codes, collapses `\r` progress lines, and keeps the last 16 KB.
struct LineBuffer {
    text: String,
    pending_cr: bool,
    ansi_carry: Vec<u8>,
}

impl LineBuffer {
    fn new() -> Self {
        Self { text: String::new(), pending_cr: false, ansi_carry: Vec::new() }
    }

    fn push_bytes(&mut self, chunk: &[u8]) {
        let mut combined = Vec::with_capacity(self.ansi_carry.len() + chunk.len());
        combined.extend_from_slice(&self.ansi_carry);
        combined.extend_from_slice(chunk);
        self.ansi_carry.clear();

        // Hold back an incomplete trailing ESC sequence until the next chunk arrives.
        if let Some(esc) = combined.iter().rposition(|&b| b == 0x1b) {
            let tail = &combined[esc..];
            let incomplete = tail.len() == 1
                || (tail[1] == b'[' && !tail[2..].iter().any(|&b| (0x40..=0x7e).contains(&b)))
                || (tail[1] == b']' && !tail[2..].contains(&0x07) && !tail[2..].windows(2).any(|w| w == [0x1b, b'\\']));
            if incomplete && tail.len() < 64 {
                self.ansi_carry.extend_from_slice(tail);
                combined.truncate(esc);
            }
        }

        let clean = strip_ansi(&String::from_utf8_lossy(&combined));
        for ch in clean.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    self.text.push('\n');
                    continue;
                }
                // Bare `\r` overwrites the current line (progress bars, git percentages).
                if let Some(nl) = self.text.rfind('\n') {
                    self.text.truncate(nl + 1);
                } else {
                    self.text.clear();
                }
            }
            if ch == '\r' {
                self.pending_cr = true;
            } else {
                self.text.push(ch);
            }
        }
        if self.text.len() > SHIP_LINES_MAX {
            let mut start = self.text.len() - SHIP_LINES_MAX;
            while start < self.text.len() && !self.text.is_char_boundary(start) {
                start += 1;
            }
            self.text.drain(..start);
        }
    }

    fn as_str(&self) -> &str {
        &self.text
    }
}

fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        let pgid = -(pid as libc::pid_t);
        unsafe {
            libc::kill(pgid, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(200));
        unsafe {
            libc::kill(pgid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

struct StreamResult {
    success: bool,
    cancelled: bool,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

/// Run `cmd` in its own process group, streaming stdout and stderr as they arrive.
/// Idle timeout resets whenever output arrives; `hard_cap` bounds total wall time.
fn run_streaming(
    cmd: &mut Command,
    cancel: &Arc<ShipCancel>,
    idle_timeout: Duration,
    hard_cap: Duration,
    label: &str,
    mut on_chunk: impl FnMut(&[u8]) + Send,
) -> anyhow::Result<StreamResult> {
    if cancel.is_cancelled() {
        return Ok(StreamResult { success: false, cancelled: true, timed_out: false, stdout: String::new(), stderr: String::new() });
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().with_context(|| format!("failed to run {label}"))?;
    let pid = child.id();
    *cancel.pgid.lock().unwrap() = Some(pid);

    if cancel.is_cancelled() {
        kill_process_group(pid);
        let _ = child.kill();
        let _ = child.wait();
        *cancel.pgid.lock().unwrap() = None;
        return Ok(StreamResult { success: false, cancelled: true, timed_out: false, stdout: String::new(), stderr: String::new() });
    }

    let (tx, rx) = std::sync::mpsc::channel::<(bool, Vec<u8>)>();
    let spawn_reader = |mut pipe: Box<dyn Read + Send>, is_err: bool, tx: std::sync::mpsc::Sender<(bool, Vec<u8>)>| {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send((is_err, buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    };

    if let Some(p) = child.stdout.take() {
        spawn_reader(Box::new(p), false, tx.clone());
    }
    if let Some(p) = child.stderr.take() {
        spawn_reader(Box::new(p), true, tx.clone());
    }
    drop(tx);

    let started = Instant::now();
    let mut last_output = Instant::now();
    let mut said = [Vec::new(), Vec::new()];
    let mut pipes_open = true;
    let mut take = |(is_err, chunk): (bool, Vec<u8>)| {
        let all = &mut said[usize::from(is_err)];
        if all.len() < 64 * 1024 {
            all.extend_from_slice(&chunk);
        }
        on_chunk(&chunk);
    };
    let (success, cancelled, timed_out) = loop {
        if pipes_open {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(chunk) => {
                    last_output = Instant::now();
                    take(chunk);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => pipes_open = false,
            }
        } else {
            std::thread::sleep(Duration::from_millis(25));
        }
        if cancel.is_cancelled() {
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break (false, true, false);
        }
        if let Some(status) = child.try_wait().with_context(|| format!("waiting for {label}"))? {
            // What is still in the pipes. A process the hook left behind may hold them open for ever, so not to their end.
            while let Ok(chunk) = rx.recv_timeout(Duration::from_millis(150)) {
                take(chunk);
                if last_output.elapsed() > Duration::from_secs(5) {
                    break;
                }
            }
            break (status.success(), false, false);
        }
        if last_output.elapsed() >= idle_timeout || started.elapsed() >= hard_cap {
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break (false, false, true);
        }
    };
    *cancel.pgid.lock().unwrap() = None;
    let [stdout, stderr] = said;
    Ok(StreamResult { success, cancelled, timed_out, stdout: String::from_utf8_lossy(&stdout).into_owned(), stderr: String::from_utf8_lossy(&stderr).into_owned() })
}

fn default_branch_of(cwd: &Path, remote: &str) -> Option<String> {
    if let Ok(raw) = git::git_readonly(cwd, &["symbolic-ref", "--short", &format!("refs/remotes/{remote}/HEAD")]) {
        let trimmed = raw.trim();
        if let Some(name) = trimmed.strip_prefix(&format!("{remote}/"))
            && !name.is_empty()
        {
            return Some(name.to_string());
        }
    }
    for cand in ["main", "master"] {
        if git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{cand}")]).is_ok() {
            return Some(cand.to_string());
        }
    }
    None
}

fn check_gh_ready(gh_program: &str, cwd: &Path) -> anyhow::Result<()> {
    let mut cmd = Command::new(gh_program);
    cmd.args(["auth", "status"]).current_dir(cwd).env("GH_PROMPT_DISABLED", "1");
    let out = git::run_cmd_with_timeout(&mut cmd, None, git::TIMEOUT_NETWORK, "gh").map_err(|err| {
        if err.to_string().contains("timed out") {
            anyhow::anyhow!("GitHub's program `gh` timed out while checking sign-in.")
        } else {
            anyhow::anyhow!("GitHub's program `gh` is not installed. Install it to open a pull request.")
        }
    })?;
    if !out.status.success() {
        bail!("GitHub's program `gh` is not signed in. Run `gh auth login` first.");
    }
    Ok(())
}

fn is_push_rejected(stdout: &str, stderr: &str) -> bool {
    let combined = format!("{stdout}\n{stderr}").to_lowercase();
    combined.contains("non-fast-forward")
        || combined.contains("fetch first")
        || combined.contains("[rejected]")
        || combined.contains("updates were rejected")
}

impl Threads {
    /// Start shipping (commit, push, pull request) in the background. One at a time per thread.
    pub fn ship(self: &Arc<Self>, id: &str, req: ShipRequest) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let mut steps = Vec::new();
        if req.commit {
            steps.push("commit".to_string());
        }
        if req.push {
            steps.push("push".to_string());
        }
        if req.pull {
            steps.push("pull".to_string());
        }
        if steps.is_empty() {
            bail!("Choose at least one step to ship.");
        }
        if req.paths.iter().any(|p| !git::safe_rel(p)) {
            bail!("A path leaves the project folder.");
        }
        let thread = open.view();
        if !git::in_repo(&thread.cwd) {
            bail!("This folder is not a git repository.");
        }

        let cancel = Arc::new(ShipCancel::new());
        {
            let mut slot = open.ship.lock().unwrap();
            if slot.as_ref().is_some_and(|s| s.progress.state == "going") {
                bail!("This thread is already shipping.");
            }
            *slot = Some(ShipSlot {
                progress: ShipProgress {
                    step: steps[0].clone(),
                    steps: steps.clone(),
                    state: "going".into(),
                    lines: String::new(),
                    error: None,
                    url: thread.pr.clone(),
                    commit: None,
                    since: rfc3339_now(),
                },
                cancel: Arc::clone(&cancel),
            });
        }
        self.tell(&open);

        let me = Arc::clone(self);
        let open_bg = Arc::clone(&open);
        std::thread::spawn(move || {
            me.run_ship(open_bg, req, steps, cancel);
        });
        Ok(())
    }

    /// Clear a finished ship status, or stop a running ship (killing its whole process group).
    pub fn clear_or_stop_ship(&self, id: &str) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let running = {
            let mut slot = open.ship.lock().unwrap();
            match slot.as_ref() {
                None => return Ok(()),
                Some(s) if s.progress.state == "going" => Some(Arc::clone(&s.cancel)),
                Some(_) => {
                    *slot = None;
                    None
                }
            }
        };
        if let Some(cancel) = running {
            cancel.stop();
        } else {
            self.tell(&open);
        }
        Ok(())
    }

    fn update_ship(&self, open: &Open, f: impl FnOnce(&mut ShipProgress)) {
        if let Some(slot) = open.ship.lock().unwrap().as_mut() {
            f(&mut slot.progress);
        }
        self.tell(open);
    }

    fn run_ship(self: Arc<Self>, open: Arc<Open>, req: ShipRequest, steps: Vec<String>, cancel: Arc<ShipCancel>) {
        let thread = open.view();
        let gh_program = work::gh_program();
        let line_buf = Arc::new(Mutex::new(LineBuffer::new()));
        let last_sent = Arc::new(Mutex::new(Instant::now() - STREAM_MIN_GAP));

        // Frequency x cardinality: at most 5 updates/sec per active ship across its open stream viewers.
        let push_chunk = |chunk: &[u8]| {
            let text = {
                let mut buf = line_buf.lock().unwrap();
                buf.push_bytes(chunk);
                buf.as_str().to_string()
            };
            if let Some(slot) = open.ship.lock().unwrap().as_mut() {
                slot.progress.lines = text;
            }
            let mut last = last_sent.lock().unwrap();
            if last.elapsed() >= STREAM_MIN_GAP {
                *last = Instant::now();
                drop(last);
                self.tell(&open);
            }
        };

        let result: anyhow::Result<(Option<String>, String, Option<String>)> = (|| {
            // Preflight checks: validate everything possible before committing or pushing anything.
            let branch = git::current_branch(&thread.cwd);
            if req.push || req.pull {
                let Some(ref b) = branch else {
                    bail!("Cannot push from a detached HEAD. Switch to a branch first.");
                };
                if let Err(msg) = git::check_branch_name(b) {
                    bail!("{msg}");
                }
            }
            let branch_name = branch.clone().unwrap_or_default();

            if req.commit {
                let gdir = git::git_dir_path(&thread.cwd);
                if let Some(op) = work::mid_operation_name(&gdir) {
                    bail!("Cannot commit while a {op} is in progress. Finish or abort it first.");
                }
                git::require_identity(&thread.cwd)?;
            }

            let remote = if req.push || req.pull {
                Some(work::pick_push_remote(&thread.cwd, &branch_name)?)
            } else {
                None
            };

            let base = if req.pull {
                let b = thread
                    .base
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or_else(|| remote.as_deref().and_then(|r| default_branch_of(&thread.cwd, r)));
                match b {
                    Some(ref base_name) if base_name == &branch_name => {
                        bail!("A pull request needs a branch other than `{base_name}`. Switch to a feature branch first.");
                    }
                    None if matches!(branch_name.as_str(), "main" | "master") => {
                        bail!("A pull request needs a branch other than `{branch_name}`. Switch to a feature branch first.");
                    }
                    Some(base_name) => {
                        if let Err(msg) = git::check_branch_name(&base_name) {
                            bail!("{msg}");
                        }
                        base_name
                    }
                    None => bail!("Could not find a base branch for the pull request."),
                }
            } else {
                String::new()
            };

            if req.pull {
                check_gh_ready(&gh_program, &thread.cwd)?;
            }

            if cancel.is_cancelled() {
                return Ok((None, branch_name, thread.pr.clone()));
            }

            // Step 1: Commit (folder is held ONLY for the commit step).
            let mut commit_sha: Option<String> = None;
            if req.commit {
                self.update_ship(&open, |p| p.step = "commit".into());
                let busy = |by: String| anyhow::anyhow!("“{by}” is working in this folder; stop it or wait for it.");
                let _hold = self.folders.of(&thread.cwd).try_take(&thread.title).map_err(busy)?;

                let commit_req = Commit { message: req.message.clone(), paths: req.paths.clone(), all: req.all, amend: req.amend };
                if let Some(plan) = work::prepare_commit(&thread, &commit_req)? {
                    let real_index = git::git_path(&thread.cwd, "index");
                    let index_backup = real_index.as_ref().and_then(|p| std::fs::read(p).ok());

                    let step_res: anyhow::Result<bool> = (|| {
                        let to_stage: Vec<&str> = plan.to_stage.iter().map(String::as_str).collect();
                        if !to_stage.is_empty() {
                            let add_args = [&["--literal-pathspecs", "add", "--"], to_stage.as_slice()].concat();
                            let out = git::run_git_timeout(&thread.cwd, &add_args, &[], git::TIMEOUT_DEFAULT)?;
                            if !out.status.success() {
                                bail!("git add failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
                            }
                        }
                        let mut cmd = Command::new("git");
                        cmd.arg("-C").arg(&thread.cwd).args(["-c", "core.askPass="]);
                        cmd.args(&plan.args);
                        git::apply_noninteractive_git_env(&mut cmd);
                        let res = run_streaming(&mut cmd, &cancel, git::TIMEOUT_COMMIT, COMMIT_HARD_CAP, "git commit", |c| {
                            push_chunk(c);
                        })?;
                        if res.cancelled {
                            return Ok(false);
                        }
                        if res.timed_out {
                            bail!("git commit timed out waiting for output and was stopped.");
                        }
                        if !res.success {
                            let detail = git::tail_output(res.stdout.as_bytes(), res.stderr.as_bytes(), 2048);
                            let clean = strip_ansi(&detail);
                            if clean.trim().is_empty() {
                                bail!("git commit failed.");
                            }
                            bail!("{}", clean.trim());
                        }
                        Ok(true)
                    })();

                    match step_res {
                        Ok(true) => {
                            commit_sha = Some(git::head(&thread.cwd)?);
                            self.update_ship(&open, |p| p.commit = commit_sha.clone());
                        }
                        Ok(false) => {
                            // Stopped mid-hook: leave the index exactly as it was.
                            work::restore_index_backup(&real_index, &index_backup);
                            return Ok((None, branch_name, thread.pr.clone()));
                        }
                        Err(err) => {
                            work::restore_index_backup(&real_index, &index_backup);
                            return Err(err);
                        }
                    }
                }
                // `_hold` is dropped here before push/pull begin.
            }

            if cancel.is_cancelled() {
                return Ok((commit_sha, branch_name, thread.pr.clone()));
            }

            // Step 2: Push (never a force push).
            if req.push {
                self.update_ship(&open, |p| p.step = "push".into());
                let remote_name = remote.as_deref().context("the project has no remote to push to")?;
                let upstream = git::git_readonly(&thread.cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).unwrap_or_default();

                let mut cmd = Command::new("git");
                cmd.arg("-C").arg(&thread.cwd).args(["-c", "core.askPass=", "-c", "push.default=simple"]);
                // A branch made from `origin/main` may follow that one. It must never be pushed there.
                if upstream.trim().ends_with(&format!("/{branch_name}")) {
                    cmd.arg("push");
                } else {
                    cmd.args(["push", "-u", remote_name, &branch_name]);
                }
                git::apply_noninteractive_git_env(&mut cmd);
                let res = run_streaming(&mut cmd, &cancel, git::TIMEOUT_NETWORK, NETWORK_HARD_CAP, "git push", |c| {
                    push_chunk(c);
                })?;
                if res.cancelled {
                    return Ok((commit_sha, branch_name, thread.pr.clone()));
                }
                if res.timed_out {
                    bail!("git push timed out and was stopped.");
                }
                if !res.success {
                    if is_push_rejected(&res.stdout, &res.stderr) {
                        bail!("The branch on the server has commits that are not here. Bring them in before pushing.");
                    }
                    let detail = strip_ansi(&git::tail_output(res.stdout.as_bytes(), res.stderr.as_bytes(), 2048));
                    if detail.trim().is_empty() {
                        bail!("git push failed.");
                    }
                    bail!("git push failed: {}", detail.trim());
                }
            }

            if cancel.is_cancelled() {
                return Ok((commit_sha, branch_name, thread.pr.clone()));
            }

            // Step 3: Pull request (if one already exists, it was only pushed to).
            let mut pr_url = thread.pr.clone();
            if req.pull {
                self.update_ship(&open, |p| p.step = "pull".into());
                if pr_url.is_none() {
                    let args = work::pr_create_args(&thread, &branch_name, &base, &req.title, &req.body, req.draft);
                    let mut cmd = Command::new(&gh_program);
                    cmd.args(&args).current_dir(&thread.cwd).env("GH_PROMPT_DISABLED", "1");
                    let res = run_streaming(&mut cmd, &cancel, git::TIMEOUT_NETWORK, NETWORK_HARD_CAP, "gh pr create", |c| {
                        push_chunk(c);
                    })?;
                    if res.cancelled {
                        return Ok((commit_sha, branch_name, pr_url));
                    }
                    if res.timed_out {
                        bail!("gh pr create timed out and was stopped.");
                    }
                    if !res.success {
                        let detail = strip_ansi(&git::tail_output(res.stdout.as_bytes(), res.stderr.as_bytes(), 2048));
                        if detail.trim().is_empty() {
                            bail!("Could not open the pull request.");
                        }
                        bail!("{}", detail.trim());
                    }
                    let url = work::parse_pr_url(&res.stdout)?;
                    pr_url = Some(url);
                }
            }

            Ok((commit_sha, branch_name, pr_url))
        })();

        let final_lines = line_buf.lock().unwrap().as_str().to_string();
        if cancel.is_cancelled() {
            self.update_ship(&open, |p| {
                p.state = "stopped".into();
                p.lines = final_lines;
                p.error = None;
            });
            return;
        }

        match result {
            Ok((commit_sha, branch_name, pr_url)) => {
                if let Some(ref url) = pr_url {
                    open.edit(|t| t.pr = Some(url.clone()));
                }
                open.write(json!({
                    "kind": "shipped",
                    "commit": commit_sha,
                    "branch": branch_name,
                    "url": pr_url,
                    "steps": steps,
                }));
                self.update_ship(&open, |p| {
                    p.state = "done".into();
                    p.lines = final_lines;
                    p.error = None;
                    p.commit = commit_sha;
                    p.url = pr_url;
                });
            }
            Err(err) => {
                let msg = format!("{err:#}");
                self.update_ship(&open, |p| {
                    p.state = "failed".into();
                    p.lines = final_lines;
                    p.error = Some(msg);
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Item 2: POST /api/code/threads/{id}/words
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WordsRequest {
    #[serde(rename = "for")]
    pub kind: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WordsReply {
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plain: bool,
}

/// A name is one short line. Anything else is an answer to something we did not ask.
fn clean_name(said: &str) -> Option<String> {
    let mut lines = said.lines().map(str::trim).filter(|l| !l.is_empty());
    let name = lines.next()?.trim_matches(['"', '“', '”', '\'', '`', '*', '#', ' ']).trim_end_matches('.').trim();
    let fits = lines.next().is_none() && (2..=64).contains(&name.chars().count()) && name.split_whitespace().count() <= 9 && !name.contains(['{', '<', '\n']);
    fits.then(|| name.to_string())
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

fn clip_utf8(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Clip a unified diff to `max_bytes`, keeping whole file patches first and listing any omitted files.
fn clip_diff_whole_files(diff: &str, max_bytes: usize) -> String {
    if diff.len() <= max_bytes {
        return diff.to_string();
    }
    let mut sections: Vec<&str> = Vec::new();
    let mut start = 0;
    for (idx, _) in diff.match_indices("\ndiff --git ") {
        sections.push(&diff[start..idx]);
        start = idx + 1;
    }
    if start < diff.len() {
        sections.push(&diff[start..]);
    }

    let mut kept = String::new();
    let mut omitted = Vec::new();
    for sec in sections {
        let header = sec.lines().next().unwrap_or("");
        let name = header
            .strip_prefix("diff --git a/")
            .and_then(|s| s.split(" b/").nth(1))
            .unwrap_or(header)
            .to_string();
        if kept.len() + sec.len() < max_bytes {
            if !kept.is_empty() {
                kept.push('\n');
            }
            kept.push_str(sec);
        } else if !name.is_empty() {
            omitted.push(name);
        }
    }
    if kept.is_empty() {
        kept = clip_utf8(diff, max_bytes);
    }
    if !omitted.is_empty() {
        kept.push_str("\n\nOther changed files (diff omitted):\n");
        for f in omitted {
            kept.push_str("- ");
            kept.push_str(&f);
            kept.push('\n');
        }
    }
    kept
}

fn find_pr_template(cwd: &Path) -> Option<String> {
    let top = git::repo_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    for rel in [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        "docs/pull_request_template.md",
        "docs/PULL_REQUEST_TEMPLATE.md",
        "pull_request_template.md",
        "PULL_REQUEST_TEMPLATE.md",
    ] {
        if let Ok(text) = std::fs::read_to_string(top.join(rel))
            && !text.trim().is_empty()
        {
            return Some(clip_utf8(&text, WORDS_TEMPLATE_MAX));
        }
    }
    let dir = top.join(".github/PULL_REQUEST_TEMPLATE");
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")))
            .collect();
        files.sort();
        if let Some(first) = files.first()
            && let Ok(text) = std::fs::read_to_string(first)
            && !text.trim().is_empty()
        {
            return Some(clip_utf8(&text, WORDS_TEMPLATE_MAX));
        }
    }
    None
}

/// Leniently extract `{title, body}` JSON from a model's response.
pub(crate) fn parse_words_json(raw: &str) -> Option<WordsReply> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let try_parse = |s: &str| -> Option<WordsReply> {
        let v: Value = serde_json::from_str(s.trim()).ok()?;
        let title = v["title"].as_str()?.trim();
        if title.is_empty() {
            return None;
        }
        let body = v["body"].as_str().unwrap_or("").trim().to_string();
        Some(WordsReply { title: first_line(title), body, plain: false })
    };
    if let Some(ok) = try_parse(trimmed) {
        return Some(ok);
    }
    // Strip ```json ... ``` or ``` ... ``` fences.
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let after = after.split_once('\n').map_or(after, |(_, rest)| rest);
        if let Some(end) = after.rfind("```")
            && let Some(ok) = try_parse(&after[..end])
        {
            return Some(ok);
        }
    }
    // Last resort: first `{` to last `}`.
    let open = trimmed.find('{')?;
    let close = trimmed.rfind('}')?;
    if close > open {
        return try_parse(&trimmed[open..=close]);
    }
    None
}

/// The parts of a patch that are about `paths`.
pub(super) fn only_files(patch: &str, paths: &[String]) -> String {
    let start = "diff --git ";
    let mut out = String::new();
    let mut keep = false;
    for line in patch.split_inclusive('\n') {
        if line.starts_with(start) {
            let head = line.trim_end();
            keep = paths.iter().any(|p| head.ends_with(&format!(" b/{p}")));
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}

fn build_words_brief(thread: &Thread, person_messages: &str, kind: &str, paths: &[String]) -> String {
    let recent_log = git::git_readonly(&thread.cwd, &["log", "-15", "--format=%s"]).unwrap_or_default();
    let (commits, template, raw_diff) = if kind == "pull" {
        let base = thread
            .base
            .clone()
            .filter(|b| !b.is_empty() && work::safe_commit(b))
            .or_else(|| {
                git::current_branch(&thread.cwd)
                    .and_then(|b| work::pick_push_remote(&thread.cwd, &b).ok())
                    .and_then(|r| default_branch_of(&thread.cwd, &r))
            });
        let commits = base
            .as_deref()
            .and_then(|b| git::git_readonly(&thread.cwd, &["log", "--format=%h %s", &format!("{b}..HEAD"), "--"]).ok())
            .unwrap_or_default();
        let diff = base
            .as_deref()
            .and_then(|b| {
                git::git_readonly(
                    &thread.cwd,
                    &["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff", "--no-renames", &format!("{b}...HEAD")],
                )
                .ok()
            })
            .unwrap_or_default();
        (commits, find_pr_template(&thread.cwd), diff)
    } else {
        // Also files git does not know yet; the thread's own when the person did not choose.
        let own: Vec<String> = if paths.is_empty() { work::diff(thread, None, None).files.into_iter().map(|f| f.path).collect() } else { paths.to_vec() };
        let loose = scopes::diff_with_opts(thread, &DiffOpts { of: DiffScope::Loose, around: 3, ..Default::default() });
        (String::new(), None, only_files(&loose.patch, &own))
    };

    let clipped_diff = clip_diff_whole_files(&raw_diff, WORDS_DIFF_MAX);
    let mut brief = String::new();
    brief.push_str(&format!(
        "Draft a {kind} title and body. Reply with ONLY a single JSON object `{{\"title\": \"...\", \"body\": \"...\"}}`.\n\
         Rules:\n\
         - Write ONLY what the diff and commits directly show.\n\
         - Never invent claims, and never claim tests or builds were run.\n\
         - Match the style of recent commit subjects in this repository.\n\n"
    ));
    brief.push_str(&format!("Thread title: {}\n\n", thread.title));
    if !person_messages.trim().is_empty() {
        brief.push_str("What the person asked:\n");
        brief.push_str(person_messages);
        brief.push_str("\n\n");
    }
    if !recent_log.trim().is_empty() {
        brief.push_str("Recent commit subjects:\n");
        brief.push_str(recent_log.trim());
        brief.push_str("\n\n");
    }
    if kind == "pull" {
        if let Some(tpl) = template {
            brief.push_str("Repository pull request template:\n");
            brief.push_str(&tpl);
            brief.push_str("\n\n");
        }
        if !commits.trim().is_empty() {
            brief.push_str("Commits in this branch:\n");
            brief.push_str(commits.trim());
            brief.push_str("\n\n");
        }
    }
    brief.push_str("Diff:\n");
    brief.push_str(&clipped_diff);
    brief
}

impl Threads {
    async fn lowest_effort(&self, thread: &Thread) -> Option<String> {
        let catalogs = self.catalogs.lock().await;
        let entry = catalogs
            .get(&(thread.engine.clone(), thread.project.clone()))
            .or_else(|| catalogs.get(&(thread.engine.clone(), thread.cwd.clone())));
        if let Some((_, val)) = entry
            && let Some(models) = val["models"].as_array()
        {
            let target = thread.model.as_deref();
            let model = models
                .iter()
                .find(|m| target.is_some_and(|t| m["id"].as_str() == Some(t)))
                .or_else(|| models.first());
            if let Some(efforts) = model.and_then(|m| m["efforts"].as_array()) {
                let list: Vec<&str> = efforts.iter().filter_map(|e| e.as_str()).collect();
                for pref in ["minimal", "none", "low"] {
                    if let Some(&found) = list.iter().find(|&&e| e.eq_ignore_ascii_case(pref)) {
                        return Some(found.to_string());
                    }
                }
                if let Some(&first) = list.first() {
                    return Some(first.to_string());
                }
            }
        }
        Some("low".to_string())
    }

    /// Ask the thread's engine in a separate read-only session to draft a commit or PR title and body.
    pub async fn words(self: &Arc<Self>, id: &str, req: WordsRequest) -> anyhow::Result<WordsReply> {
        let kind = req.kind.trim();
        if kind != "commit" && kind != "pull" {
            bail!("Choose `commit` or `pull` for words.");
        }
        if req.paths.iter().any(|p| !git::safe_rel(p)) {
            bail!("A path leaves the project folder.");
        }
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        let fallback = WordsReply { title: first_line(&thread.title), body: String::new(), plain: true };

        let person_messages: String = {
            let log = open.log();
            let mut out = String::new();
            for e in log.entries.iter().filter(|e| e["kind"] == "person" && e["by"].is_null()) {
                if let Some(t) = e["text"].as_str() {
                    if !out.is_empty() {
                        out.push_str("\n---\n");
                    }
                    out.push_str(t);
                    if out.len() >= WORDS_MESSAGES_MAX {
                        break;
                    }
                }
            }
            clip_utf8(&out, WORDS_MESSAGES_MAX)
        };

        let thread_clone = thread.clone();
        let kind_owned = kind.to_string();
        let paths = req.paths;
        let brief = tokio::task::spawn_blocking(move || build_words_brief(&thread_clone, &person_messages, &kind_owned, &paths))
            .await
            .unwrap_or_default();

        let said = self.aside(&open, &thread, &thread.cwd, thread.model.clone(), brief, WORDS_TIMEOUT).await;
        Ok(said.as_deref().and_then(parse_words_json).unwrap_or(fallback))
    }

    /// Give a new thread the name of its work instead of its first words. A short request is its own best name, and
    /// a name the person chose stays.
    pub async fn name_it(self: &Arc<Self>, id: &str) {
        let Some(open) = self.get(id) else { return };
        let thread = open.view();
        let Some(first) = open
            .log()
            .entries
            .iter()
            .find(|e| e["kind"] == "person" && (e["by"].is_null() || super::bot_tools::is_bot_by(e["by"].as_str())))
            .and_then(|e| e["text"].as_str().map(str::to_string))
            .or_else(|| thread.queue.iter().find(|s| s.by.is_none() || super::bot_tools::is_bot_by(s.by.as_deref())).map(|s| s.text.clone()))
        else {
            return;
        };
        if thread.named || !self.names || first.split_whitespace().count() <= 8 || first.starts_with('/') {
            return;
        }
        let brief = format!(
            "Name this piece of work for a list, as a person would: two to six words in the language of the request, no quotes, no full stop. Do not do the work, use no tools, and answer with the name alone. The request:\n\n{}",
            clip_utf8(&first, WORDS_MESSAGES_MAX)
        );
        // The smallest model is enough for this.
        let model = if thread.engine == "claude" { Some("haiku".to_string()) } else { thread.model.clone() };
        // In an empty folder: the rules of the project are about its code, and reading them costs more than the name.
        let nowhere = self.root.join("aside");
        if std::fs::create_dir_all(&nowhere).is_err() {
            return;
        }
        let Some(name) = self.aside(&open, &thread, &nowhere, model, brief, NAME_TIMEOUT).await.as_deref().and_then(clean_name) else { return };
        // It may have been named or put into other words meanwhile.
        if open.edit(|t| (!t.named && t.title == thread.title).then(|| t.title = name)).is_some() {
            self.tell(&open);
        }
    }

    /// Ask the thread's engine something small in a session of its own that can only read.
    async fn aside(self: &Arc<Self>, open: &Arc<Open>, thread: &Thread, cwd: &Path, model: Option<String>, brief: String, patience: Duration) -> Option<String> {
        let harness = self.engine(thread).ok()?;
        let effort = self.lowest_effort(thread).await;
        let task = WorkerTask {
            brief,
            cwd: cwd.to_path_buf(),
            model,
            effort,
            timeout: patience,
            read_only: true,
            permission_mode: Some(PermissionMode::Auto),
            ..WorkerTask::default()
        };
        let gate = Arc::new(WorktreeGate::new(cwd, Vec::new()).read_only());
        let (tx, mut rx) = mpsc::channel(128);
        let reader = tokio::spawn(async move {
            let mut said = String::new();
            while let Some(ev) = rx.recv().await {
                if let HarnessEvent::Text { text } = ev {
                    said.push_str(&text);
                }
            }
            said
        });

        let run_res = tokio::time::timeout(patience, harness.run(task, gate, tx)).await;
        let said = reader.await.unwrap_or_default();
        let Ok(Ok(summary)) = run_res else { return None };
        let used = summary.usage.total();
        if used > 0 {
            open.edit(|t| t.tokens += used);
            self.tell(open);
        }
        Some(said)
    }
}
