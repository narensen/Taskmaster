//! Harness adapters: run a coding agent headless inside one directory and report what it did.
//!
//! Two shapes of harness exist. Claude Code is a one-way event stream whose permissions are
//! fixed by launch flags. Antigravity speaks the Agent Client Protocol, where the agent asks
//! before shell commands and the daemon answers through a [`PermissionGate`]; its file access
//! is confined by an OS sandbox, because it does not ask before reading or writing files.

pub mod acp;
pub mod acp_registry;
pub mod child;
pub mod claude;
pub mod codex;
pub mod gate;
pub mod hold;
pub mod live;
pub mod native_agent;
pub mod openrouter;
pub mod paths;
pub mod providers;
pub mod pty;
pub mod sandbox;
pub mod screen;
pub mod setup;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

pub use gate::{Decision, NO_BY_RULE, PermissionGate, PermissionRequest, ToolKind, WorktreeGate, host_of};
pub use providers::{ModelChoice, ProviderReport, provider_report, provider_reports, require_model, slow_report};

/// Kills a spawned agent's whole process group and any Linux descendants (including
/// `setsid` children) when dropped, so a cancelled, timed-out or finished run leaves no
/// grandchildren (language servers, shells, browsers) behind.
pub struct GroupGuard {
    pgid: u32,
    start_time: Option<u64>,
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if self.pgid > 1 {
            kill_tree(self.pgid, self.start_time);
        }
    }
}

/// What releasing a finished agent freed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Freed {
    /// Live processes in the agent's group when it was released: the agent and anything it started.
    pub processes: usize,
    /// Processes of the group still running after the kill. Zero means nothing lingers.
    pub lingering: usize,
}

impl GroupGuard {
    pub(crate) fn new(pgid: u32) -> Self {
        Self { pgid, start_time: proc_start_time(pgid) }
    }

    pub(crate) fn pgid(&self) -> u32 {
        self.pgid
    }

    /// Free the agent and everything it started: walk descendants, kill the whole tree, reap
    /// the leader, and check that no process of the tree is still running.
    pub async fn release(mut self, child: &mut tokio::process::Child) -> Freed {
        let pgid = std::mem::take(&mut self.pgid);
        let start_time = self.start_time.take();
        let targets = kill_tree(pgid, start_time);
        let processes = targets.len().max(group_members(pgid));
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let mut lingering = 0usize;
        for attempt in 0..20 {
            let alive_targets = count_alive_targets(&targets);
            if !group_alive(pgid) && alive_targets == 0 {
                lingering = 0;
                break;
            }
            if attempt == 19 {
                lingering = group_members(pgid).max(alive_targets);
            } else {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        Freed { processes, lingering }
    }
}

#[derive(Clone, Copy)]
struct ProcEntry {
    pid: u32,
    ppid: u32,
    pgrp: u32,
    start_time: u64,
    zombie: bool,
}

fn parse_proc_stat(pid: u32, stat: &str) -> Option<ProcEntry> {
    // `pid (comm) state ppid pgrp ... starttime`; comm may hold spaces or `)`, so split after the last `)`.
    let rest = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() <= 19 {
        return None;
    }
    Some(ProcEntry {
        pid,
        ppid: fields[1].parse().ok()?,
        pgrp: fields[2].parse().ok()?,
        start_time: fields[19].parse().ok()?,
        zombie: fields[0] == "Z",
    })
}

/// Process start time in Linux clock ticks from `/proc/<pid>/stat`, used to guard against PID reuse.
pub(crate) fn proc_start_time(pid: u32) -> Option<u64> {
    if pid <= 1 {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat(pid, &stat).map(|p| p.start_time)
}

fn proc_alive_with_start(pid: u32, expected_start: u64) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    parse_proc_stat(pid, &stat).is_some_and(|p| !p.zombie && p.start_time == expected_start)
}

pub(crate) fn count_alive_targets(targets: &[(u32, u64)]) -> usize {
    targets.iter().filter(|&&(pid, start)| proc_alive_with_start(pid, start)).count()
}

/// Walk `/proc` to collect `(pid, start_time)` for all non-zombie processes in `pgid`'s
/// process group or descended from it (including children that called `setsid`).
/// Guards against PID reuse via `start_time` and never includes our own PID.
fn collect_descendants(pgid: u32, root_start: Option<u64>) -> Vec<(u32, u64)> {
    if pgid <= 1 {
        return Vec::new();
    }
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    let self_pid = std::process::id();
    let entries: Vec<ProcEntry> = dir
        .flatten()
        .filter_map(|e| {
            let pid = e.file_name().to_str()?.parse::<u32>().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            parse_proc_stat(pid, &stat)
        })
        .collect();

    if let Some(expected) = root_start
        && let Some(root) = entries.iter().find(|p| p.pid == pgid)
        && root.start_time != expected
    {
        // Root PID was reused by an unrelated process; refuse to touch it.
        return Vec::new();
    }

    let mut included: std::collections::HashMap<u32, ProcEntry> = std::collections::HashMap::new();
    for &p in &entries {
        if p.pid <= 1 || p.pid == self_pid {
            continue;
        }
        let is_root = p.pid == pgid && root_start.is_none_or(|rs| p.start_time == rs);
        let in_group = p.pgrp == pgid && root_start.is_none_or(|rs| p.start_time >= rs);
        if is_root || in_group {
            included.insert(p.pid, p);
        }
    }

    loop {
        let mut added = false;
        for &p in &entries {
            if p.pid <= 1 || p.pid == self_pid || included.contains_key(&p.pid) {
                continue;
            }
            // A real child cannot have started before its parent.
            if let Some(parent) = included.get(&p.ppid)
                && p.start_time >= parent.start_time
            {
                included.insert(p.pid, p);
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    included
        .into_values()
        .filter(|p| !p.zombie)
        .map(|p| (p.pid, p.start_time))
        .collect()
}

/// Walk descendants before killing so `setsid` children are captured before reparenting,
/// then SIGKILL the process group and each verified `(pid, start_time)` descendant.
pub(crate) fn kill_tree(pgid: u32, root_start: Option<u64>) -> Vec<(u32, u64)> {
    if pgid <= 1 {
        return Vec::new();
    }
    #[cfg(unix)]
    {
        // Guard against root PID reuse before sending killpg.
        if let Some(expected) = root_start
            && let Some(actual) = proc_start_time(pgid)
            && actual != expected
        {
            return Vec::new();
        }
        let targets = collect_descendants(pgid, root_start);
        // SAFETY: killpg only sends SIGKILL to our verified process group.
        unsafe {
            libc::killpg(pgid as libc::pid_t, libc::SIGKILL);
        }
        let self_pid = std::process::id();
        for &(pid, expected_start) in &targets {
            if pid <= 1 || pid == self_pid {
                continue;
            }
            // Re-verify start_time immediately before killing to guard against PID reuse.
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
            let Some(cur) = parse_proc_stat(pid, &stat) else { continue };
            if cur.start_time != expected_start {
                continue;
            }
            // SAFETY: pid's start_time matched our recorded descendant.
            unsafe {
                if cur.pgrp == pid {
                    libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                }
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        targets
    }
    #[cfg(windows)]
    {
        let _ = root_start;
        kill_group(pgid);
        Vec::new()
    }
}

/// Fast O(1) check whether any process in process group `pgid` is still alive.
pub(crate) fn group_alive(pgid: u32) -> bool {
    if pgid <= 1 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: kill(-pgid, 0) only probes existence without sending a signal.
        let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        group_members(pgid) > 0
    }
}

/// A finished turn's summary with what releasing its agent freed.
pub fn released(result: anyhow::Result<RunSummary>, freed: Freed) -> anyhow::Result<RunSummary> {
    result.map(|summary| RunSummary { freed: Some(freed), ..summary })
}

/// Running (not zombie) processes whose process group is `pgid`, read from `/proc`.
pub fn group_members(pgid: u32) -> usize {
    if pgid <= 1 {
        return 0;
    }
    let Ok(dir) = std::fs::read_dir("/proc") else { return 0 };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
        .filter(|stat| {
            // `pid (comm) state ppid pgrp ...`; comm may hold spaces, so split after the last `)`.
            let rest = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
            let fields: Vec<&str> = rest.split_whitespace().collect();
            fields.len() > 2 && fields[0] != "Z" && fields[2].parse::<u32>().ok() == Some(pgid)
        })
        .count()
}

/// Send SIGKILL to every process in the group led by `pgid` and its Linux descendants (Unix),
/// or terminate the process tree rooted at `pgid` via `taskkill /T /F /PID` (Windows).
pub fn kill_group(pgid: u32) {
    if pgid > 1 {
        #[cfg(unix)]
        {
            let _ = kill_tree(pgid, None);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pgid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

/// Spawn `cmd` as the leader of its own process group. Keep the guard as long as the child
/// should live: dropping it kills the whole group.
pub fn spawn_grouped(cmd: &mut tokio::process::Command) -> std::io::Result<(tokio::process::Child, GroupGuard)> {
    #[cfg(unix)]
    cmd.process_group(0).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .kill_on_drop(true);
    }
    for name in parent_session_vars() {
        cmd.env_remove(name);
    }
    let child = cmd.spawn()?;
    let pgid = child.id().unwrap_or(0);
    let guard = GroupGuard { pgid, start_time: proc_start_time(pgid) };
    Ok((child, guard))
}

/// Spawn `cmd` in its own detached process group with `kill_on_drop(false)` so long-lived
/// agent-started dev servers can survive session/turn release until explicitly stopped.
pub fn spawn_detached(cmd: &mut tokio::process::Command) -> std::io::Result<(tokio::process::Child, u32)> {
    #[cfg(unix)]
    cmd.process_group(0).kill_on_drop(false);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .kill_on_drop(false);
    }
    for name in parent_session_vars() {
        cmd.env_remove(name);
    }
    let child = cmd.spawn()?;
    let pgid = child.id().unwrap_or(0);
    Ok((child, pgid))
}

/// Whether an environment variable belongs to a Claude Code session this process was
/// started from. An agent must not inherit them: they tie it to that session (a nested
/// session keeps no transcript) and carry its messaging token.
pub fn is_parent_session_var(name: &str) -> bool {
    name.starts_with("CLAUDE_CODE_") || matches!(name, "CLAUDECODE" | "CLAUDE_PID" | "CLAUDE_AGENT_SDK_VERSION" | "CLAUDE_EFFORT")
}

/// The names to remove from a child's environment, from this process's own.
pub fn parent_session_vars() -> Vec<String> {
    std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|k| is_parent_session_var(k)).collect()
}

/// Every harness Taskmaster can drive, by the name used on the command line.
pub const HARNESSES: [&str; 6] = ["claude", "agy", "grok", "codex", "opencode", "openrouter"];

/// Local LLM servers that Taskmaster probes and exposes as engines when reachable.
pub const LOCAL_PROVIDERS: [&str; 3] = ["ollama", "lmstudio", "vllm"];

/// True when `id` is one of the built-in local LLM servers.
pub fn is_local_provider(id: &str) -> bool {
    LOCAL_PROVIDERS.contains(&id)
}

/// True when `id` is either a built-in CLI/API harness or a built-in local LLM server.
pub fn is_known_provider(id: &str) -> bool {
    HARNESSES.contains(&id) || LOCAL_PROVIDERS.contains(&id)
}

/// The one name a built-in provider is stored and looked up by. An adapter's own `id` is
/// spelled differently, and saving that once sent a scheduled job to the wrong program.
pub fn canonical_name(name: &str) -> &str {
    match name {
        "antigravity" => "agy",
        "grok-build" => "grok",
        "claude-code" => "claude",
        other => other,
    }
}

/// Build the adapter for a built-in harness in [`HARNESSES`], or an enabled custom/preset
/// ACP agent from [`acp_registry`].
pub fn harness(name: &str) -> anyhow::Result<Arc<dyn Harness>> {
    Ok(match canonical_name(name) {
        "claude" => Arc::new(claude::ClaudeCode::default()),
        "agy" => Arc::new(acp::AcpHarness::antigravity()?),
        "grok" => Arc::new(acp::AcpHarness::grok()?),
        "opencode" => Arc::new(acp::AcpHarness::opencode()?),
        "codex" => Arc::new(codex::Codex::default()),
        "openrouter" => Arc::new(openrouter::OpenRouter::default()),
        other => {
            if let Some(custom) = acp_registry::resolve_harness(other) {
                return Ok(Arc::new(custom?));
            }
            if let Some(native) = native_agent::resolve_harness(other) {
                return Ok(Arc::new(native));
            }
            anyhow::bail!("unknown harness `{other}`: use one of {}", HARNESSES.join(", "))
        }
    })
}

/// Directories under the home directory that harnesses keep their own state in. Reads
/// there are allowed, because an agent consults its own session files.
pub const HARNESS_STATE_DIRS: [&str; 3] = [".gemini", ".grok", ".opencode"];

/// Rules for a worker with no shell (its harness cannot be sandboxed here). Harnesses that
/// end their turn on the first refused call need to know up front which tools do not exist.
pub const WORKER_RULES: &str = "Rules: you have no shell in this run, so do not try to run commands; use \
your file reading and editing tools and the Dictionary tools. Work only inside the current directory. \
If a call is refused, say which one in your reply and carry on without it.\n\nTask: ";

/// Rules for a worker whose shell runs inside the sandbox.
pub const SHELL_WORKER_RULES: &str = "Rules: you have a shell, confined to a sandbox. Only the current directory, \
/tmp and $TASKMASTER_SCRATCH can be written. If $TASKMASTER_SHARED_VENV is set, reuse it to run tests \
(for example `$TASKMASTER_SHARED_VENV/bin/python -m pytest -q -x --tb=short`) and do NOT create your own venv; only create a venv in \
`$TASKMASTER_SCRATCH/venv` if no shared venv is provided or an extra package must be installed (package indexes can be reached when needed). \
Work only inside the current directory. Run the tests for your files before you say you are done, and fix what fails. \
Leave no server or watcher running when you finish. If a call is refused, say which one in your reply and carry on without it.\n\nTask: ";

/// What a worker's shell may write besides its worktree, and the environment it sees there.
/// Only honoured by a harness that runs inside the sandbox ([`Harness::sandboxed_shell`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellScope {
    /// Writable directories: the agent's scratch and the run's package caches.
    pub writable: Vec<PathBuf>,
    /// Extra read-only directories mounted into the sandbox (e.g. a shared verified Python venv).
    pub readable: Vec<PathBuf>,
    /// Set for every command the agent runs, after the daemon's Python variables are removed.
    pub env: Vec<(String, String)>,
}

/// Hosts a worker may fetch from when the package-index setting is on: what `pip`, `npm`
/// and `cargo` need to install, and nothing else.
pub const PACKAGE_INDEXES: [&str; 6] = ["pypi.org", "files.pythonhosted.org", "registry.npmjs.org", "crates.io", "static.crates.io", "index.crates.io"];

/// Rules for agents that only read: reviewers and verifiers.
pub const REVIEWER_RULES: &str = "Rules: you can only read files in the current directory. You have \
no shell and cannot edit, create or delete anything; do not try. Answer from what you read.\n\n\
Task: ";

/// Hidden prefix [`WorkerTask::act_as_bot`] writes. [`WorkerTask::framed_brief_for`]
/// strips it and swaps in [`COMPUTER_SESSION_RULES`]. Reviewers never carry it.
const COMPUTER_SESSION_MARK: &str = "[[taskmaster-desktop-tools]]\n";

/// Opening rules for a bot. The provider's own shell and file editing stay closed, so all work goes through
/// Taskmaster's tools and its approvals. The rules have to say both halves: told only what is closed, a model
/// answers that it cannot make a folder, with `use_terminal` in its list.
pub const COMPUTER_SESSION_RULES: &str = "Rules: this is a Computer session. You work for the person on their \
own computer, and you do the work yourself. Your command-line program's built-in shell and file editing are closed, \
because everything goes through Taskmaster's own tools instead. Use the ones the task below names: `use_terminal` \
runs commands and scripts, and so reads, makes, changes and deletes files; `computer_files` handles files and \
folders; `computer_screen` and `computer_act` use the desktop; and there are browser, docs, memory, and web tools. \
When those tools are not already in your tool list, call `search_tool` for `taskmaster` (and for the tool's name) \
and then `use_tool`, passing the parameters in `tool_input`. Never say that you have no access, or that a file is \
missing, before one of these tools has told you so. `~` is the person's home folder; the scratch folder you start \
in is not where their files are, and reading it does not finish the task.\n\nTask: ";

/// Hidden prefix [`WorkerTask::act_as_partner`] writes, replaced by [`PARTNER_RULES`] or [`PARTNER_PLAN_RULES`].
const PARTNER_MARK: &str = "[[taskmaster-code-thread]]\n";

/// Opening rules for a coding thread: a person and one agent in one project, turn after turn.
pub const PARTNER_RULES: &str = "Rules: you are working on code together with a person, in their project, which is the \
current directory. Do what they ask and no more. Look at the code before you change it, follow the way it is already \
written, and check your work with the project's own tests or build when there are any: the part you touched first, and \
all of it before you call the work done when that takes no more than a few minutes. Look for the cause of a fault, not \
for a way around it, and never weaken or skip a test to make it pass. The person sees every edit and \
command as you make it, and a full diff afterwards, so do not repeat code in your reply: say in a few plain sentences \
what you did, what you checked and how it went, and what is left. If a check failed or was not run, say so. Do not \
commit, push or switch branches unless they ask. Taskmaster saves the files before every turn and can bring them \
back. Leave no server or watcher running when you finish. What needs the person's own sign-ins or keys, such as a push, \
gh or a deploy, goes through the tool run_as_me when you have it; what needs root goes through the tool run_as_admin, and a \
key or token through ask_for_secret, when you have them; never ask for a password in writing.\n\n";

/// The same, for a turn that only thinks: nothing may change on disk.
pub const PARTNER_PLAN_RULES: &str = "Rules: you are planning a change to code together with a person, in their project, \
which is the current directory. In this turn you can only read: do not try to change files; a command that only looks, such as git \
log, is fine. Read what matters, then answer with a short plan: what changes in which files, what could go wrong, and how to check it. Ask \
when something important is open. They will tell you to start.\n\n";

/// The Dictionary MCP server a worker may read from, with its run-scoped token.
#[derive(Debug, Clone)]
pub struct DictionaryAccess {
    /// MCP server name as the harness will see it.
    pub name: String,
    pub url: String,
    pub bearer_token: String,
}

/// Per-run permission mode chosen in the composer or inherited from Settings (A3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Ask before every tool call (except Dictionary).
    Supervised,
    /// Auto-accept edits in the worktree, still ask for shell commands, fetches, and out-of-glob writes.
    AutoEdits,
    /// Standard Taskmaster confinement without interactive prompts (worktree edits + sandboxed shell allowed).
    #[default]
    Auto,
    /// Bypass prompts and worktree shell/network refusals for non-read-only tasks.
    FullAccess,
}

impl PermissionMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
            "supervised" | "always" | "always-ask" | "ask" => Some(Self::Supervised),
            "auto-edits" | "auto-accept-edits" | "accept-edits" | "risky" | "ask-risky" => Some(Self::AutoEdits),
            "auto" | "never" | "default" | "" => Some(Self::Auto),
            "full-access" | "full" | "bypass" | "bypass-permissions" => Some(Self::FullAccess),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::AutoEdits => "auto_edits",
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }
}

/// A user-configured stdio MCP server passed into a harness launch (wired from `mcp_user`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserMcpSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkerTask {
    pub brief: String,
    /// The worker's worktree. It is the only place the worker may read or write.
    pub cwd: PathBuf,
    pub model: Option<String>,
    /// Reasoning effort (`low`, `medium`, `high`) for harnesses that take one. `None` keeps the default.
    pub effort: Option<String>,
    pub dictionary: Option<DictionaryAccess>,
    pub timeout: Duration,
    /// Give up on the agent when it sends nothing for this long while no tool of its is
    /// running: the provider has stalled. `None` waits for the whole `timeout`.
    pub stall: Option<Duration>,
    /// Reviewers and verifiers: the worktree is mounted read-only and edit tools are removed.
    pub read_only: bool,
    /// Use the harness's native code mode where it has one (Claude Code, interactive).
    pub code_mode: bool,
    /// A sandboxed shell for a builder. `None` keeps the shell off.
    pub shell: Option<ShellScope>,
    /// Optional per-run permission mode mapped onto provider flags and the daemon gate (A3).
    pub permission_mode: Option<PermissionMode>,
    /// Allow the harness's built-in web search tool when Web access provider is `native`.
    pub native_search: bool,
    /// Start the agent in the holder, so it can outlive a daemon update (H3). `None` starts it here.
    pub hold: Option<hold::HoldSpec>,
    /// Optional JSON Schema enforced on the agent's final output (Claude `--json-schema`,
    /// Codex `--output-schema`, OpenRouter `response_format`).
    pub output_schema: Option<Value>,
    /// User-configured stdio MCP servers enabled for this role.
    pub user_mcp_servers: Vec<UserMcpSpec>,
    /// Asks for the two-way protocol of the engine, and is where its handle is found. See [`live`].
    pub live: Option<live::Line>,
}

/// Standing instruction added when Code Mode (`run_code`) is active for a read-only agent.
pub const CODE_MODE_READ_RULES: &str = "Code Mode is active: prefer batching file reads, searches, symbol/graph lookups, and diffs in a single `run_code` script (`flow`, `readMany`, `grep`, `ls`, `symbols`, `diff`) instead of serial tool calls.\n\n";

/// Standing instruction added when Code Mode (`run_code`) is active for a builder.
pub const CODE_MODE_WRITE_RULES: &str = "Code Mode is active — batch related writes in 1-2 `run_code` calls: write your implementation + concise unit tests via the `files` or `writeFile` JSON args (or `String.raw` with `write(path, { raw })`) and end the last write call with `return await test(\"tests/test_<unit>.py\")` or `return await test()`. Only if tests fail, follow up with targeted `edit`/`patch`/`applyPatch` (no whole-file rewrites) and re-run `return await test()`. Always `await` every helper call. If `run_code` returns an error or aborts mid-script, check which partial edits landed, fix the script, and retry `run_code`. If a native shell/edit tool (`run_command`, `write_file`, `edit_file`) is refused with a permission-denied message, that is only Code Mode routing (NOT a user denial): ignore any generic \"proceed without performing\" text and immediately call `run_code` (`return await test()`, `return await sh(...)`, `files`, or `edit`) instead of ending your turn. Never spend a call probing Python/venv or running trailing `git status`.\n\n";

/// Map a Code Mode-refused native tool (such as `run_command (use run_code)` or `write_file`)
/// to its exact actionable `run_code` equivalent.
pub fn code_mode_fallback_hint(tool: &str, run_code_tool: &str) -> String {
    let base = tool
        .trim()
        .strip_suffix("(use run_code)")
        .unwrap_or(tool)
        .trim();
    let lower = base.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "run_command" | "bash" | "shell" | "exec" | "terminal" | "command" | "run_shell_command" | "sh"
    ) || lower.contains("command")
        || lower.contains("shell")
        || lower.contains("bash")
    {
        format!(
            "call `{run_code_tool}` with `return await test()` (to run the project's tests) or `return await sh(\"...\")` (for shell commands)"
        )
    } else if matches!(
        lower.as_str(),
        "write_file"
            | "edit_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "write"
            | "edit"
            | "apply_patch"
            | "notebookedit"
            | "create_file"
            | "delete_file"
    ) || lower.contains("write")
        || lower.contains("edit")
        || lower.contains("replace")
    {
        format!(
            "call `{run_code_tool}` passing `files: {{\"path\": \"content\"}}`, `await writeFile(path, text)`, or `await edit(path, find, replace)` and end with `return await test()`"
        )
    } else if matches!(
        lower.as_str(),
        "read_file" | "view_file" | "read" | "grep_search" | "grep" | "list_dir" | "find_by_name" | "glob"
    ) || lower.contains("read")
        || lower.contains("grep")
        || lower.contains("list_dir")
    {
        format!(
            "call `{run_code_tool}` using `await readMany([\"...\"])`, `await read(path)`, `await grep(pattern)`, or `await flow(\"batch\", {{ queries: [...] }})` to batch reads in one call"
        )
    } else {
        format!(
            "use `{run_code_tool}` (`readMany`, `files`, `writeFile`, `edit`, `return await test()`, `return await sh(...)`) instead of `{base}`"
        )
    }
}

/// Build an actionable Code Mode recovery message when one or more native tools were refused
/// with `(use run_code)`. Returns `None` when `refused` contains no Code Mode refusals.
pub fn code_mode_redirect_message(refused: &[String], run_code_tool: &str) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for entry in refused {
        if !entry.contains("(use run_code)") {
            continue;
        }
        let base = entry
            .trim()
            .strip_suffix("(use run_code)")
            .unwrap_or(entry)
            .trim()
            .to_string();
        if seen.contains(&base) {
            continue;
        }
        seen.push(base.clone());
        let hint = code_mode_fallback_hint(&base, run_code_tool);
        lines.push(format!("- `{base}` -> {hint}"));
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "Code Mode is active: native shell/edit tools are intentionally disabled (that permission denial was Code Mode routing, NOT a user refusal). \
         Do NOT stop without finishing and verifying your changes.\n\
         Use `{run_code_tool}` instead:\n{}\n\
         Apply any remaining edits and run `return await test()` inside `{run_code_tool}` now, then emit your `RELEASE` line once tests pass.",
        lines.join("\n")
    ))
}

/// The MCP tool name exposed to an agent for `tool` on MCP server `server` (typically `"dictionary"`)
/// under `harness_id`.
pub fn mcp_tool_name(harness_id: &str, server: &str, tool: &str) -> String {
    match harness_id {
        "antigravity" | "agy" => format!("mcp_{server}_{tool}"),
        "claude" => format!("mcp__{server}__{tool}"),
        "grok-build" | "grok" => format!("{server}__{tool}"),
        "opencode" => format!("{server}_{tool}"),
        _ => tool.to_string(),
    }
}

/// The MCP tool name exposed to an agent for Code Mode's `run_code` tool on `harness_id`
/// (with MCP server name `server`, typically `"dictionary"`).
pub fn run_code_tool_name(harness_id: &str, server: &str) -> String {
    mcp_tool_name(harness_id, server, "run_code")
}

impl WorkerTask {
    /// The brief with the standing rules for this kind of task in front of it.
    pub fn framed_brief(&self) -> String {
        self.framed_brief_for("run_code")
    }

    /// This is a bot at work, not a reviewer. The provider's own edits and shell stay off (`read_only`
    /// is unchanged), but without this the opening rules say it can only read, and it gives up.
    pub fn act_as_bot(&mut self) {
        if !self.brief.starts_with(COMPUTER_SESSION_MARK) {
            self.brief.insert_str(0, COMPUTER_SESSION_MARK);
        }
    }

    /// This is a coding thread with a person, not one worker of many.
    pub fn act_as_partner(&mut self) {
        if !self.brief.starts_with(PARTNER_MARK) {
            self.brief.insert_str(0, PARTNER_MARK);
        }
    }

    /// The brief with the standing rules in front of it, naming `run_code_tool` (e.g.
    /// `mcp_dictionary_run_code` for Antigravity) when Code Mode is active.
    pub fn framed_brief_for(&self, run_code_tool: &str) -> String {
        if let Some(brief) = self.brief.strip_prefix(PARTNER_MARK) {
            return format!("{}{brief}", if self.read_only { PARTNER_PLAN_RULES } else { PARTNER_RULES });
        }
        let desktop = self.read_only && self.brief.starts_with(COMPUTER_SESSION_MARK);
        let brief = self.brief.strip_prefix(COMPUTER_SESSION_MARK).unwrap_or(self.brief.as_str());
        let rules = if desktop {
            COMPUTER_SESSION_RULES
        } else if self.read_only {
            REVIEWER_RULES
        } else if self.shell.is_some() {
            SHELL_WORKER_RULES
        } else {
            WORKER_RULES
        };
        if self.code_mode {
            // Avoid duplicating Code Mode write rules when the daemon's `shared_prefix` already
            // embedded `CODE_MODE_GUIDE` with the harness-exact tool name.
            if !self.read_only && brief.contains("Code Mode is on") {
                return format!("{rules}{brief}");
            }
            let template = if self.read_only { CODE_MODE_READ_RULES } else { CODE_MODE_WRITE_RULES };
            let code = if run_code_tool == "run_code" || run_code_tool.is_empty() {
                template.to_string()
            } else {
                template.replace("`run_code`", &format!("`{run_code_tool}`"))
            };
            format!("{code}{rules}{brief}")
        } else {
            format!("{rules}{brief}")
        }
    }
}

/// The agent went silent while waiting on its model, so it was stopped. A fresh agent
/// usually gets an answer at once: the provider queued this request, not the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stalled(pub Duration);

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the agent sent nothing for {}s while waiting on its model", self.0.as_secs())
    }
}

impl std::error::Error for Stalled {}

/// A kept (warm) engine process died while idle before the next turn's message was sent.
/// Callers can safely start a fresh session without losing or doubling the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmSessionDead {
    pub reason: String,
}

impl std::fmt::Display for WarmSessionDead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.reason.is_empty() {
            write!(f, "the kept engine session ended while idle")
        } else {
            write!(f, "the kept engine session ended while idle: {}", self.reason)
        }
    }
}

impl std::error::Error for WarmSessionDead {}

/// A provider quota exhaustion or HTTP 429 rate-limit error detected directly inside a harness
/// (for example Antigravity's `Individual quota reached ... Resets in XhYmZs.` or
/// `RESOURCE_EXHAUSTED (code 429)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaError {
    pub is_rate_limit: bool,
    pub reset: Option<String>,
    pub retry_after_secs: Option<u64>,
    pub raw: String,
}

impl std::fmt::Display for QuotaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if self.is_rate_limit {
            "provider rate limit reached (HTTP 429)"
        } else {
            "provider quota reached"
        };
        match &self.reset {
            Some(reset) => write!(f, "{what}. Resets {reset}."),
            None => write!(f, "{what}."),
        }
    }
}

impl std::error::Error for QuotaError {}

/// Parse a `Retry-After` HTTP header (integer seconds or IMF-fixdate HTTP date) or natural-language
/// reset phrase (`"in 1h2m3s"`, `"try again in 45 seconds"`, `"retry after 90s"`) into seconds.
pub fn parse_retry_after_secs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs.clamp(1, 86_400));
    }
    if let Some(target_unix) = parse_http_date_unix(trimmed) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        return Some(target_unix.saturating_sub(now).clamp(1, 86_400));
    }
    parse_relative_duration_secs(trimmed)
}

fn parse_http_date_unix(raw: &str) -> Option<u64> {
    // Expect IMF-fixdate like "Wed, 21 Oct 2026 07:28:00 GMT"
    let s = raw.split(',').nth(1)?.trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 5 {
        return None;
    }
    let day: i64 = parts[0].parse().ok()?;
    let month: i64 = match parts[1].to_ascii_lowercase().as_str() {
        "jan" => 1, "feb" => 2, "mar" => 3, "apr" => 4, "may" => 5, "jun" => 6,
        "jul" => 7, "aug" => 8, "sep" => 9, "oct" => 10, "nov" => 11, "dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[2].parse().ok()?;
    let hms: Vec<&str> = parts[3].split(':').collect();
    if hms.len() != 3 {
        return None;
    }
    let hour: i64 = hms[0].parse().ok()?;
    let min: i64 = hms[1].parse().ok()?;
    let sec: i64 = hms[2].parse().ok()?;
    if !(1..=31).contains(&day) || !(0..=23).contains(&hour) || !(0..=59).contains(&min) || !(0..=60).contains(&sec) {
        return None;
    }
    // Howard Hinnant civil-from-days inverted (days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total = days * 86_400 + hour * 3600 + min * 60 + sec;
    (total >= 0).then_some(total as u64)
}

fn parse_relative_duration_secs(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let window = [
        "retry-after:",
        "retry_after:",
        "retry after ",
        "try again in ",
        "in ",
    ]
    .iter()
    .find_map(|m| lower.find(m).map(|idx| &lower[idx + m.len()..]))
    .unwrap_or(&lower);
    let mut total: u64 = 0;
    let mut found = false;
    let bytes = window.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let val: u64 = window[start..i].parse().unwrap_or(0);
        let rest = window[i..].trim_start();
        let mult = if rest.starts_with("hour") || rest.starts_with("hr") || rest.starts_with('h') {
            Some(3600)
        } else if rest.starts_with("minute") || rest.starts_with("min") || rest.starts_with('m') {
            Some(60)
        } else if rest.starts_with("second") || rest.starts_with("sec") || rest.starts_with('s') {
            Some(1)
        } else {
            None
        };
        if let Some(m) = mult {
            total = total.saturating_add(val.saturating_mul(m));
            found = true;
            // Advance past unit token so "1h2m3s" continues parsing seamlessly.
            while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i].is_ascii_alphabetic()) {
                i += 1;
                if bytes[i - 1].is_ascii_alphabetic() && (i >= bytes.len() || !bytes[i].is_ascii_alphabetic()) {
                    break;
                }
            }
        } else if lower.contains("retry after") || lower.contains("retry-after") || lower.contains("retry_after") {
            return Some(val.clamp(1, 86_400));
        } else if found {
            break;
        }
    }
    found.then(|| total.clamp(1, 86_400))
}

/// Extract a short reset-time phrase (e.g. `"in 1h1m23s"`, `"6:30 PM"`, `"4:00 PM"`) from a
/// provider quota or rate-limit message.
pub fn extract_reset_time(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for marker in [
        "resets at ",
        "reset at ",
        "resets ",
        "try again at ",
        "try again in ",
        "retry after ",
        "available again at ",
    ] {
        let Some(at) = lower.find(marker) else { continue };
        let start = if marker == "try again in " {
            at + "try again ".len()
        } else {
            at + marker.len()
        };
        let rest = text[start..].trim();
        let end = rest.find(['.', '\n', '"']).unwrap_or(rest.len());
        let phrase = rest[..end].trim().trim_matches(|c: char| c == ',' || c == ';');
        if phrase.is_empty() || phrase.chars().count() > 40 {
            continue;
        }
        return Some(phrase.to_string());
    }
    None
}

/// Detect a provider quota or HTTP 429 / `RESOURCE_EXHAUSTED` message in raw harness text or
/// JSON-RPC error output. Shared by both harness adapters and daemon reply parsing.
pub fn detect_quota_or_rate_limit(text: &str) -> Option<QuotaError> {
    const QUOTA_PHRASES: &[&str] = &[
        "individual quota reached",
        "quota reached",
        "quota exceeded",
        "quota exhausted",
        "quota_exhausted",
        "quota has been reached",
        "quota has been exceeded",
        "usage limit",
        "usage_limit",
        "you've hit your usage",
        "you have hit your usage",
        "hit your limit",
        "insufficient_quota",
        "credit balance is too low",
        "out of credits",
        "spend limit",
        "exceeded your current quota",
    ];
    const RATE_PHRASES: &[&str] = &[
        "rate limit",
        "rate_limit",
        "too many requests",
        "429 too many",
        "resource_exhausted",
        "code 429",
        "\"error_code\":429",
        "\"error_code\": 429",
        "status 429",
        "status: 429",
        "http 429",
    ];
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let head = raw.lines().find(|line| !line.trim().is_empty()).unwrap_or(raw);
    // A harness appends its limit notice after whatever the agent already said, so a multi-line
    // reply is judged by its first non-empty line and by its last (never middle prose bullets).
    let tail = raw.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or(raw);
    let non_empty_lines = raw.lines().filter(|line| !line.trim().is_empty()).count();
    let classify = |window: &str| {
        let lower = window.to_ascii_lowercase();
        let is_quota = QUOTA_PHRASES.iter().any(|p| lower.contains(p));
        let is_rate = RATE_PHRASES.iter().any(|p| lower.contains(p));
        (is_quota || is_rate).then_some((is_quota, is_rate))
    };
    let (is_quota, is_rate, window) = if non_empty_lines <= 2 && raw.chars().count() <= 1200 {
        let (q, r) = classify(raw)?;
        (q, r, raw)
    } else if let Some((q, r)) = classify(head) {
        (q, r, head)
    } else {
        let (q, r) = classify(tail)?;
        (q, r, tail)
    };
    let mut clipped: String = raw.chars().take(2000).collect();
    if raw.chars().count() > 2000 {
        clipped.push('…');
    }
    let reset = extract_reset_time(window);
    let retry_after_secs = reset
        .as_deref()
        .and_then(parse_retry_after_secs)
        .or_else(|| parse_retry_after_secs(window))
        .or_else(|| parse_retry_after_secs(raw));
    Some(QuotaError {
        // When both a quota phrase and 429/RESOURCE_EXHAUSTED appear (e.g. Antigravity's
        // `RESOURCE_EXHAUSTED (code 429): Individual quota reached`), treat it as Quota.
        is_rate_limit: !is_quota && is_rate,
        reset,
        retry_after_secs,
        raw: clipped,
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// Rate-limit / usage window reported by a provider CLI (O4).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimitReport {
    /// Utilization percentage (0.0..=100.0) of the 5-hour rolling window, if reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_5h_pct: Option<f64>,
    /// Reset time of the 5-hour window (ISO-8601 or CLI label), if reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_5h: Option<String>,
    /// Utilization percentage (0.0..=100.0) of the 7-day rolling window, if reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_7d_pct: Option<f64>,
    /// Reset time of the 7-day window (ISO-8601 or CLI label), if reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_7d: Option<String>,
    /// Source label (`"cli"`, `"event"`, `"oauth"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl RateLimitReport {
    pub fn is_empty(&self) -> bool {
        self.window_5h_pct.is_none() && self.window_7d_pct.is_none()
    }
}

/// Normalize a utilization ratio (0..=1) or percentage (0..=100) into 0..=100.
fn normalize_pct(v: f64, is_ratio_hint: bool) -> Option<f64> {
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    let pct = if is_ratio_hint && v <= 1.0 { v * 100.0 } else { v };
    Some(pct.clamp(0.0, 100.0))
}

fn read_window(obj: &Value) -> (Option<f64>, Option<String>) {
    let pct = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .or_else(|| obj.get("percent"))
        .or_else(|| obj.get("pct"))
        .and_then(|v| v.as_f64())
        .and_then(|v| normalize_pct(v, false))
        .or_else(|| {
            obj.get("utilization")
                .and_then(|v| v.as_f64())
                .and_then(|v| normalize_pct(v, true))
        });
    let reset = obj
        .get("resets_at")
        .or_else(|| obj.get("resetsAt"))
        .or_else(|| obj.get("reset_at"))
        .or_else(|| obj.get("reset"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
        .filter(|s| !s.trim().is_empty());
    (pct, reset)
}

/// Extract rate-limit / usage window data from a CLI JSON event (Claude, Codex, or ACP).
pub fn parse_rate_limit_value(val: &Value, source: &str) -> Option<RateLimitReport> {
    let container = val
        .get("rate_limit_info")
        .or_else(|| val.get("rate_limits"))
        .or_else(|| val.get("rateLimits"))
        .or_else(|| val.get("rateLimit"))
        .or_else(|| val.get("info").and_then(|i| i.get("rate_limits")))
        .or_else(|| val.get("usage").and_then(|u| u.get("rate_limits")))
        .unwrap_or(val);

    let mut report = RateLimitReport { source: Some(source.to_string()), ..Default::default() };

    if let Some(w5) = container
        .get("five_hour")
        .or_else(|| container.get("fiveHour"))
        .or_else(|| container.get("primary"))
        .or_else(|| container.get("window_5h"))
    {
        let (pct, reset) = read_window(w5);
        report.window_5h_pct = pct;
        report.reset_5h = reset;
    }
    if let Some(w7) = container
        .get("seven_day")
        .or_else(|| container.get("sevenDay"))
        .or_else(|| container.get("weekly"))
        .or_else(|| container.get("secondary"))
        .or_else(|| container.get("window_7d"))
    {
        let (pct, reset) = read_window(w7);
        report.window_7d_pct = pct;
        report.reset_7d = reset;
    }

    // Single-window flat shape (e.g. Claude `rate_limit_info: { rateLimitType: "five_hour", utilization: 0.85, resetsAt: ... }`).
    if report.is_empty() {
        let (pct, reset) = read_window(container);
        if let Some(pct) = pct {
            let kind = container
                .get("rateLimitType")
                .or_else(|| container.get("rate_limit_type"))
                .or_else(|| container.get("window"))
                .and_then(|v| v.as_str())
                .unwrap_or("five_hour");
            if kind.contains("seven") || kind.contains("week") || kind.contains("7d") {
                report.window_7d_pct = Some(pct);
                report.reset_7d = reset;
            } else {
                report.window_5h_pct = Some(pct);
                report.reset_5h = reset;
            }
        }
    }

    if let Some(pct) = container.get("window_5h_pct").and_then(|v| v.as_f64()) {
        report.window_5h_pct = normalize_pct(pct, false);
    }
    if let Some(pct) = container.get("window_7d_pct").and_then(|v| v.as_f64()) {
        report.window_7d_pct = normalize_pct(pct, false);
    }
    if let Some(r) = container.get("reset_5h").and_then(|v| v.as_str()) {
        report.reset_5h = Some(r.to_string());
    }
    if let Some(r) = container.get("reset_7d").and_then(|v| v.as_str()) {
        report.reset_7d = Some(r.to_string());
    }

    (!report.is_empty()).then_some(report)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    Text { text: String },
    Thought { text: String },
    ToolCall { id: String, name: String, input: Value },
    /// Output a harness attached to a tool call. `diff` is set only when the harness sent one directly.
    /// An empty `text` with a `diff` is still a result. This is never a substitute for a thought.
    ToolResult { id: String, text: String, diff: Option<String> },
    /// Locally synthesized diff from an ACP `oldText`/`newText` block (such as a `write_file`
    /// preview not fed back to the model), kept separate from model-visible [`HarnessEvent::ToolResult`].
    ToolDiff { id: String, diff: String, synthetic: bool },
    PermissionDecided { tool: String, allowed: bool },
    /// The provider assigned or resumed a session id for this call (H2 / O7).
    SessionStarted { session_id: String },
    /// The model requested and the effective model actually selected for this call
    /// (after effort routing, catalog verification, or fallback).
    ModelSelected { requested: Option<String>, used: String },
    /// Rate-limit / usage window reported by the provider CLI (O4).
    RateLimit(RateLimitReport),
    /// The agent's own to-do list, whole, each time it changes.
    Steps(Vec<live::Step>),
    /// How full the context is now.
    Context(live::ContextUse),
    /// The engine made the conversation shorter, by itself or because it was asked.
    Compacted,
    /// The engine's name for this place in the conversation, at the end of a turn. [`live::Live::fork`] goes back to it.
    Mark(String),
    /// Something a subagent of the engine did, under the tool call `under` that started it.
    Inside { under: String, event: Box<HarnessEvent> },
}

/// Keep a tool result small enough for the transcript. The cut is marked, and nothing is added.
pub(crate) fn clip_result(text: &str) -> String {
    const MAX: usize = 16_000;
    if text.len() <= MAX {
        return text.to_string();
    }
    let mut end = MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Lock-free per-turn latency checkpoints (ms since the turn message was received).
/// O(1) per turn, always local, holds no message text, names, or paths.
#[derive(Debug)]
pub struct TurnTiming {
    received_at: std::time::Instant,
    prompt_built_ms: std::sync::atomic::AtomicU64,
    spawned_ms: std::sync::atomic::AtomicU64,
    first_byte_ms: std::sync::atomic::AtomicU64,
    first_word_ms: std::sync::atomic::AtomicU64,
    done_ms: std::sync::atomic::AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnTimingSnapshot {
    pub prompt_built_ms: Option<u64>,
    pub spawned_ms: Option<u64>,
    pub first_byte_ms: Option<u64>,
    pub first_word_ms: Option<u64>,
    pub done_ms: Option<u64>,
}

impl TurnTiming {
    const UNSET: u64 = u64::MAX;

    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            received_at: std::time::Instant::now(),
            prompt_built_ms: std::sync::atomic::AtomicU64::new(Self::UNSET),
            spawned_ms: std::sync::atomic::AtomicU64::new(Self::UNSET),
            first_byte_ms: std::sync::atomic::AtomicU64::new(Self::UNSET),
            first_word_ms: std::sync::atomic::AtomicU64::new(Self::UNSET),
            done_ms: std::sync::atomic::AtomicU64::new(Self::UNSET),
        })
    }

    fn elapsed_ms(&self) -> u64 {
        self.received_at.elapsed().as_millis().min(u64::MAX as u128 - 1) as u64
    }

    fn record_once(&self, slot: &std::sync::atomic::AtomicU64) {
        use std::sync::atomic::Ordering;
        if slot.load(Ordering::Relaxed) == Self::UNSET {
            let ms = self.elapsed_ms();
            let _ = slot.compare_exchange(Self::UNSET, ms, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    pub fn note_prompt_built(&self) {
        self.record_once(&self.prompt_built_ms);
    }

    pub fn note_spawned(&self) {
        self.record_once(&self.spawned_ms);
    }

    pub fn note_first_byte(&self) {
        self.record_once(&self.first_byte_ms);
    }

    pub fn note_first_word(&self) {
        self.record_once(&self.first_word_ms);
    }

    pub fn note_done(&self) {
        use std::sync::atomic::Ordering;
        self.done_ms.store(self.elapsed_ms(), Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> TurnTimingSnapshot {
        use std::sync::atomic::Ordering;
        let get = |a: &std::sync::atomic::AtomicU64| {
            let v = a.load(Ordering::Relaxed);
            (v != Self::UNSET).then_some(v)
        };
        TurnTimingSnapshot {
            prompt_built_ms: get(&self.prompt_built_ms),
            spawned_ms: get(&self.spawned_ms),
            first_byte_ms: get(&self.first_byte_ms),
            first_word_ms: get(&self.first_word_ms),
            done_ms: get(&self.done_ms),
        }
    }
}

tokio::task_local! {
    static ACTIVE_TURN_TIMING: Arc<TurnTiming>;
}

/// Run `fut` with `timing` attached so harness spawn and first-byte reads record into it.
pub async fn with_turn_timing<F: std::future::Future>(timing: Arc<TurnTiming>, fut: F) -> F::Output {
    ACTIVE_TURN_TIMING.scope(timing, fut).await
}

pub fn current_turn_timing() -> Option<Arc<TurnTiming>> {
    ACTIVE_TURN_TIMING.try_with(Arc::clone).ok()
}

pub fn note_engine_spawned() {
    if let Some(t) = current_turn_timing() {
        t.note_spawned();
    }
}

pub fn note_first_byte() {
    if let Some(t) = current_turn_timing() {
        t.note_first_byte();
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RunSummary {
    pub ok: bool,
    pub usage: Usage,
    /// Only some harnesses report a price.
    pub cost_usd: Option<f64>,
    /// Tool calls the gate refused.
    pub denied: u32,
    /// What was freed when the agent was released after its turn. `None` before release.
    pub freed: Option<Freed>,
    /// Number of model requests / turns taken during this call, when observable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u32>,
}

/// A session kept open after its first turn, so a repair can be sent to the same agent as
/// a follow-up turn: it keeps everything it read and did, and the provider's prompt cache.
#[async_trait]
pub trait Session: Send + Sync {
    /// Send one more turn. Events go to `events` until the turn ends.
    async fn follow_up(&mut self, text: String, events: mpsc::Sender<HarnessEvent>, timeout: Duration) -> anyhow::Result<RunSummary>;

    /// Replace the active [`PermissionGate`] before reusing this session for a subsequent unit.
    fn rebind_gate(&mut self, _gate: Arc<dyn PermissionGate>) {}

    /// The provider's resumable session id, if this session can be resumed later by id (H2 / O7).
    fn session_id(&self) -> Option<&str> {
        None
    }

    /// The effective model id selected for this session, when known.
    fn model_used(&self) -> Option<&str> {
        None
    }

    /// Release the in-memory session/process while leaving any on-disk provider session intact
    /// so it can be resumed later by id (O7). Returns the resumable session id, if any.
    fn detach(self: Box<Self>) -> Option<String> {
        self.session_id().map(str::to_string)
    }

    /// End the session and free the agent and everything it started.
    async fn close(self: Box<Self>) -> Freed;
}

#[async_trait]
pub trait Harness: Send + Sync {
    fn id(&self) -> &'static str;

    /// [`Harness::run`], keeping the session open afterwards when the harness can. `None`
    /// when it cannot: the agent was released as usual.
    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        (self.run(task, gate, events).await, None)
    }

    /// Resume a previously recorded provider session by id with a short follow-up prompt
    /// (H2 restart resume and O7 hibernated warm-session resume). Returns an error when the
    /// harness does not support session resume so the caller can fall back to a fresh brief.
    async fn resume_kept(
        &self,
        _session_id: &str,
        _prompt: String,
        _task: WorkerTask,
        _gate: Arc<dyn PermissionGate>,
        _events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        (Err(anyhow::anyhow!("{} does not support resuming a session by id", self.id())), None)
    }

    /// H3: carry on with an agent the holder kept through a daemon update. The last daemon
    /// read `attached.history`; the adapter rebuilds what it knew from it (sending nothing
    /// again), answers whatever the agent is still waiting on, and reads on to the end of the
    /// turn. An error leaves the caller to resume the session or start afresh.
    async fn reattach(
        &self,
        _task: WorkerTask,
        _gate: Arc<dyn PermissionGate>,
        _events: mpsc::Sender<HarnessEvent>,
        attached: child::Attached,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        let _ = attached.proc.release().await;
        (Err(anyhow::anyhow!("{} cannot pick up a held agent", self.id())), None)
    }

    /// Whether a command this agent runs stays inside an OS sandbox confined to its worktree
    /// and [`ShellScope`]. Only then is it given a shell.
    fn sandboxed_shell(&self) -> bool {
        false
    }

    /// The same agent without the OS sandbox, for a person who chose to give it the whole
    /// computer. `None` when it has no sandbox of ours to leave.
    fn unboxed(&self) -> Option<Arc<dyn Harness>> {
        None
    }

    /// Whether [`WorkerTask::live`] does something here. See [`live`].
    fn has_live(&self) -> bool {
        false
    }

    /// Whether a call can wait for a person's answer. False when the program only streams.
    fn can_ask(&self) -> bool {
        true
    }

    /// Whether this harness has a built-in web search tool when `native_search` is enabled.
    /// Harnesses returning `false` automatically receive the daemon's MCP `web_search` tool.
    fn has_native_search(&self) -> bool {
        false
    }

    /// Run one task to completion, streaming events as they happen.
    async fn run(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary>;
}

#[cfg(all(test, unix))]
mod group_tests {
    use super::*;

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[tokio::test]
    async fn dropping_the_guard_kills_a_grandchild() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "sleep 300 & echo $!; wait"]).stdout(std::process::Stdio::piped());
        let (mut child, guard) = spawn_grouped(&mut cmd).unwrap();
        let mut line = String::new();
        let out = child.stdout.take().unwrap();
        tokio::io::AsyncBufReadExt::read_line(&mut tokio::io::BufReader::new(out), &mut line).await.unwrap();
        let sleeper: i32 = line.trim().parse().unwrap();
        assert!(alive(sleeper));
        drop(guard);
        let _ = child.wait().await;
        for _ in 0..50 {
            if !alive(sleeper) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the grandchild survived the group kill");
    }

    #[tokio::test]
    async fn release_frees_the_agent_and_what_it_started() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "sleep 300 & sleep 300 & echo go; wait"]).stdout(std::process::Stdio::piped());
        let (mut child, guard) = spawn_grouped(&mut cmd).unwrap();
        let mut line = String::new();
        let out = child.stdout.take().unwrap();
        tokio::io::AsyncBufReadExt::read_line(&mut tokio::io::BufReader::new(out), &mut line).await.unwrap();
        let freed = guard.release(&mut child).await;
        assert_eq!(freed, Freed { processes: 3, lingering: 0 });
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn release_kills_setsid_descendant_without_killing_unrelated_process() {
        let mut bystander = std::process::Command::new("sleep")
            .arg("300")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let bystander_pid = bystander.id() as i32;

        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "setsid sh -c 'echo $$; exec sleep 300' </dev/null & wait"])
            .stdout(std::process::Stdio::piped());
        let (mut child, guard) = spawn_grouped(&mut cmd).unwrap();
        let root_pid = child.id().unwrap();
        let mut line = String::new();
        let out = child.stdout.take().unwrap();
        tokio::io::AsyncBufReadExt::read_line(&mut tokio::io::BufReader::new(out), &mut line).await.unwrap();
        let setsid_pid: i32 = line.trim().parse().expect("setsid child pid");
        assert!(alive(setsid_pid));
        // Confirm the child actually left the parent's process group via setsid.
        let stat = std::fs::read_to_string(format!("/proc/{setsid_pid}/stat")).unwrap();
        let pgrp: u32 = stat.rsplit_once(')').unwrap().1.split_whitespace().nth(2).unwrap().parse().unwrap();
        assert_ne!(pgrp, root_pid, "child did not start a new session/process group");

        let freed = guard.release(&mut child).await;
        let mut setsid_dead = false;
        for _ in 0..30 {
            if !alive(setsid_pid) {
                setsid_dead = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let bystander_alive = alive(bystander_pid);
        let _ = bystander.kill();
        let _ = bystander.wait();
        if !setsid_dead {
            unsafe {
                libc::kill(setsid_pid, libc::SIGKILL);
            }
        }
        assert!(bystander_alive, "unrelated process must never be killed");
        assert!(setsid_dead, "setsid descendant survived release");
        assert_eq!(freed.lingering, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kill_tree_refuses_to_kill_when_root_start_time_does_not_match() {
        let mut child = std::process::Command::new("sleep")
            .arg("300")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let actual_start = proc_start_time(pid).expect("proc start time");
        // Simulate PID reuse: wrong start_time must leave the live process untouched.
        let targets = kill_tree(pid, Some(actual_start.wrapping_add(1)));
        assert!(targets.is_empty());
        assert!(alive(pid as i32), "process with mismatched start_time must not be killed");
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod code_mode_fallback_tests {
    use super::*;

    #[test]
    fn code_mode_redirect_message_maps_native_tools_to_exact_run_code_equivalents() {
        assert!(code_mode_redirect_message(&["Bash poetry lock".into()], "mcp_dictionary_run_code").is_none());
        let msg = code_mode_redirect_message(
            &[
                "run_command (use run_code)".into(),
                "write_file (use run_code)".into(),
                "run_command (use run_code)".into(),
            ],
            "mcp_dictionary_run_code",
        )
        .expect("redirect message");
        assert!(msg.contains("NOT a user refusal"), "{msg}");
        assert!(msg.contains("`run_command` -> call `mcp_dictionary_run_code` with `return await test()`"), "{msg}");
        assert!(msg.contains("`write_file` -> call `mcp_dictionary_run_code` passing `files:"), "{msg}");
        assert_eq!(msg.matches("`run_command` ->").count(), 1, "duplicates must be collapsed: {msg}");
    }

    #[test]
    fn fix_n9_run_summary_default_is_zeroed() {
        let summary = RunSummary::default();
        assert!(!summary.ok);
        assert_eq!(summary.usage, Usage::default());
        assert!(summary.cost_usd.is_none());
        assert_eq!(summary.denied, 0);
        assert!(summary.freed.is_none());
        assert!(summary.requests.is_none());
    }
}

#[cfg(test)]
mod computer_session_rules_tests {
    use super::*;

    fn task(brief: &str, read_only: bool) -> WorkerTask {
        WorkerTask {
            brief: brief.into(),
            read_only,
            ..WorkerTask::default()
        }
    }

    #[test]
    fn a_bot_is_told_what_it_works_with_and_not_only_what_is_closed() {
        let mut task = task("Open Gmail and locate the letter.", true);
        task.act_as_bot();
        task.act_as_bot();
        let framed = task.framed_brief();
        assert!(task.read_only, "the worktree gate stays read-only");
        assert!(!framed.contains("you can only read files"), "{framed}");
        assert!(!framed.contains("Answer from what you read"), "{framed}");
        assert!(!framed.contains("[[taskmaster-desktop-tools]]"), "{framed}");
        assert!(!framed.contains("no shell") && !framed.contains("cannot edit"), "{framed}");
        assert!(framed.contains("`use_terminal` runs commands"), "{framed}");
        assert!(framed.contains("`computer_files`"), "{framed}");
        assert!(framed.contains("`computer_screen`"), "{framed}");
        assert!(framed.contains("`computer_act`"), "{framed}");
        assert!(framed.contains("`search_tool`"), "{framed}");
        assert!(framed.contains("`use_tool`"), "{framed}");
        assert!(framed.contains("Open Gmail and locate the letter."), "{framed}");
        assert_eq!(task.brief.matches("[[taskmaster-desktop-tools]]").count(), 1);
    }

    #[test]
    fn a_reviewer_is_still_told_to_only_read_files() {
        let framed = task("Review the diff.", true).framed_brief();
        assert!(framed.starts_with(REVIEWER_RULES), "{framed}");
        assert!(framed.contains("you can only read files"), "{framed}");
        assert!(framed.contains("Answer from what you read"), "{framed}");
    }

    #[test]
    fn desktop_mark_does_not_replace_shell_worker_rules() {
        let mut task = task("Build the page.", false);
        task.shell = Some(ShellScope::default());
        task.act_as_bot();
        let framed = task.framed_brief();
        assert!(framed.contains("you have a shell"), "{framed}");
        assert!(!framed.contains("this is a Computer session"), "{framed}");
        assert!(!framed.contains("[[taskmaster-desktop-tools]]"), "{framed}");
    }

    #[test]
    fn parses_retry_after_headers_and_phrases() {
        assert_eq!(parse_retry_after_secs("45"), Some(45));
        assert_eq!(parse_retry_after_secs("try again in 1h2m3s"), Some(3723));
        assert_eq!(parse_retry_after_secs("retry after 30 seconds"), Some(30));
        assert_eq!(parse_retry_after_secs("Retry-After: 90"), Some(90));
        // Future HTTP date in 2099 parses as clamped positive delay.
        assert_eq!(parse_retry_after_secs("Wed, 21 Oct 2099 07:28:00 GMT"), Some(86_400));

        let hit = detect_quota_or_rate_limit("HTTP 429 too many requests, try again in 25s").unwrap();
        assert!(hit.is_rate_limit);
        assert_eq!(hit.retry_after_secs, Some(25));
    }
}
