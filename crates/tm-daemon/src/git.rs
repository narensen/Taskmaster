//! Git operations the daemon needs. Identity is never written; a repository without a
//! local `user.name` and `user.email` is refused rather than given one.

use tm_harness::paths::RealPath as _;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
pub use tm_review::git::{project_args, project_diff};

/// NUL termination keeps filenames literal for page ownership and review layers.
pub fn project_numstat(repo: &Path, options: &[&str]) -> anyhow::Result<Vec<(String, usize, usize)>> {
    let mut args = vec!["diff", "--numstat", "-z"];
    args.extend(project_args(options));
    Ok(crate::review_tour::parse_numstat(&git_readonly(repo, &args)?))
}

/// Network commands (fetch/push/pull/clone) time out after 2 minutes.
pub const TIMEOUT_NETWORK: Duration = Duration::from_secs(120);
/// Commits may run test hooks, so allow up to 10 minutes.
pub const TIMEOUT_COMMIT: Duration = Duration::from_secs(600);
/// Default timeout for local git commands.
pub const TIMEOUT_DEFAULT: Duration = Duration::from_secs(120);

/// Configure a `git` subprocess so it never blocks on terminal prompts, askpass dialogs,
/// or interactive SSH prompts, while preserving a `GIT_SSH_COMMAND` the user already set.
pub(crate) fn apply_noninteractive_git_env(cmd: &mut Command) {
    cmd.stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GCM_INTERACTIVE", "never");
    if std::env::var_os("GIT_SSH_COMMAND").is_none_or(|v| v.is_empty()) {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
}

/// Keep the last `max_bytes` of combined command output, aligned on a UTF-8 boundary.
pub(crate) fn tail_output(stdout: &[u8], stderr: &[u8], max_bytes: usize) -> String {
    let out = String::from_utf8_lossy(stdout);
    let err = String::from_utf8_lossy(stderr);
    let (out, err) = (out.trim(), err.trim());
    let combined = match (out.is_empty(), err.is_empty()) {
        (true, true) => String::new(),
        (true, false) => err.to_string(),
        (false, true) => out.to_string(),
        (false, false) => format!("{out}\n{err}"),
    };
    if combined.len() <= max_bytes {
        return combined;
    }
    let mut start = combined.len() - max_bytes;
    while start < combined.len() && !combined.is_char_boundary(start) {
        start += 1;
    }
    combined[start..].to_string()
}

fn timeout_for_args(args: &[&str]) -> Duration {
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if matches!(a, "-c" | "-C" | "--git-dir" | "--work-tree") {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return match a {
            "commit" => TIMEOUT_COMMIT,
            "fetch" | "push" | "pull" | "clone" | "ls-remote" => TIMEOUT_NETWORK,
            _ => TIMEOUT_DEFAULT,
        };
    }
    TIMEOUT_DEFAULT
}

/// Run `cmd` in its own process group with a wall-clock timeout, killing the entire
/// process group if the limit is reached.
pub(crate) fn run_cmd_with_timeout(
    cmd: &mut Command,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    label: &str,
) -> anyhow::Result<std::process::Output> {
    use std::io::{Read, Write};
    if stdin_bytes.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().with_context(|| format!("failed to run {label}"))?;
    let stdin_thread = if let Some(bytes) = stdin_bytes {
        let owned = bytes.to_vec();
        child.stdin.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let _ = pipe.write_all(&owned);
            })
        })
    } else {
        None
    };
    let stdout_thread = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_thread = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let started = Instant::now();
    let deadline = started + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().with_context(|| format!("waiting for {label}"))? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        let elapsed = started.elapsed();
        let step = if elapsed < Duration::from_millis(100) {
            Duration::from_millis(10)
        } else if elapsed < Duration::from_secs(1) {
            Duration::from_millis(25)
        } else {
            Duration::from_millis(50)
        };
        std::thread::sleep(step.min(deadline.saturating_duration_since(Instant::now())));
    };

    if let Some(status) = status {
        if let Some(t) = stdin_thread {
            let _ = t.join();
        }
        let stdout = stdout_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        let stderr = stderr_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        return Ok(std::process::Output { status, stdout, stderr });
    }

    // Kill the entire process group so hooks or SSH helpers do not linger.
    #[cfg(unix)]
    {
        let pgid = -(child.id() as libc::pid_t);
        unsafe {
            libc::kill(pgid, libc::SIGTERM);
        }
        let grace = Instant::now() + Duration::from_millis(200);
        while Instant::now() < grace {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe {
            libc::kill(pgid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Some(t) = stdin_thread {
        let _ = t.join();
    }
    let stdout = stdout_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let stderr = stderr_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let tail = tail_output(&stdout, &stderr, 2048);
    if tail.is_empty() {
        bail!("{label} timed out after {}s and was killed", timeout.as_secs());
    }
    bail!("{label} timed out after {}s and was killed: {tail}", timeout.as_secs());
}

pub(crate) fn run_git_os_with_stdin(
    repo: &Path,
    args: &[std::ffi::OsString],
    envs: &[(&str, &str)],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> anyhow::Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(["-c", "core.askPass="]).args(args);
    apply_noninteractive_git_env(&mut cmd);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    run_cmd_with_timeout(&mut cmd, stdin_bytes, timeout, "git")
}

pub(crate) fn run_git_with_stdin(
    repo: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> anyhow::Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(["-c", "core.askPass="]).args(args);
    apply_noninteractive_git_env(&mut cmd);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    run_cmd_with_timeout(&mut cmd, stdin_bytes, timeout, "git")
}

pub(crate) fn run_git_timeout(
    repo: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> anyhow::Result<std::process::Output> {
    run_git_with_stdin(repo, args, envs, None, timeout)
}

/// [`git`], with the output as bytes: a file's content, which need not be text.
pub fn git_bytes(repo: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let out = run_git_timeout(repo, args, &[], timeout_for_args(args))?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(out.stdout)
}

/// Passive read-only `git` invocation with `GIT_OPTIONAL_LOCKS=0` and `core.fsmonitor=false`
/// so status polls never contend for `index.lock` with active agent/user git operations.
pub fn git_readonly(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.extend(["-c", "core.fsmonitor=false"]);
    full.extend_from_slice(args);
    let out = run_git_timeout(repo, &full, &[("GIT_OPTIONAL_LOCKS", "0")], timeout_for_args(args))?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Byte variant of [`git_readonly`].
pub fn git_bytes_readonly(repo: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.extend(["-c", "core.fsmonitor=false"]);
    full.extend_from_slice(args);
    let out = run_git_timeout(repo, &full, &[("GIT_OPTIONAL_LOCKS", "0")], timeout_for_args(args))?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(out.stdout)
}

pub fn git(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = run_git_timeout(repo, args, &[], timeout_for_args(args))?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn is_repo(path: &Path) -> bool {
    path.join(".git").exists()
}

/// Top-level working tree and relative subfolder prefix (with trailing `/` when non-empty)
/// for `path` inside a git repository.
pub fn repo_prefix(path: &Path) -> Option<(PathBuf, String)> {
    let out = git_readonly(path, &["rev-parse", "--show-toplevel", "--show-prefix"]).ok()?;
    let mut lines = out.split('\n');
    let top = lines.next()?.trim();
    if top.is_empty() {
        return None;
    }
    let prefix = lines.next().unwrap_or("").trim_end_matches('\r').to_string();
    Some((PathBuf::from(top), prefix))
}

/// Top-level working tree of the git repository containing `path`, if any.
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    repo_prefix(path).map(|(top, _)| top)
}

/// True when `path` is a git repository or a subfolder inside one.
pub fn in_repo(path: &Path) -> bool {
    repo_root(path).is_some()
}

/// Refuse to commit into a repository that has no author. This does not set one.
pub fn require_identity(repo: &Path) -> anyhow::Result<()> {
    let ok = |key: &str| git(repo, &["config", key]).ok().is_some_and(|v| !v.trim().is_empty());
    if ok("user.name") && ok("user.email") {
        return Ok(());
    }
    bail!(
        "this repository has no git user.name and user.email; set them locally (`git config user.name` \
         and `git config user.email`) before running the daemon"
    )
}

pub fn head(repo: &Path) -> anyhow::Result<String> {
    Ok(git(repo, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// Resolve a path inside the git directory (`git rev-parse --git-path <rel>`),
/// handling linked worktrees and subdirectories.
pub(crate) fn git_path(repo: &Path, rel: &str) -> Option<PathBuf> {
    let raw = git_readonly(repo, &["rev-parse", "--git-path", rel]).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    Some(if p.is_absolute() { p } else { repo.join(p) })
}

/// Active `.git` directory of `repo` (`git rev-parse --git-dir`), resolved against `repo`.
pub fn git_dir_path(repo: &Path) -> PathBuf {
    if let Ok(raw) = git_readonly(repo, &["rev-parse", "--git-dir"]) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            return if p.is_absolute() { p } else { repo.join(p) };
        }
    }
    repo.join(".git")
}

/// Human-readable file list and `(+ins -del)` diffstat for `changes` in `worktree` without
/// mutating the index (counts tracked `diff --numstat` plus untracked added files).
pub fn summarize_changes(worktree: &Path, changes: &[Change]) -> String {
    if changes.is_empty() {
        return "0 files changed".to_string();
    }
    let mut numstat: std::collections::HashMap<String, (usize, usize)> = std::collections::HashMap::new();
    if let Ok(stats) = project_numstat(worktree, &["--no-renames", "HEAD"]) {
        for (path, ins, del) in stats {
            numstat.insert(path, (ins, del));
        }
    }
    let mut total_ins = 0usize;
    let mut total_del = 0usize;
    let mut names: Vec<&str> = Vec::new();
    for c in changes {
        if let Some((ins, del)) = numstat.get(&c.path) {
            total_ins += ins;
            total_del += del;
        } else if c.status != 'D'
            && let Ok(text) = std::fs::read_to_string(worktree.join(&c.path))
        {
            total_ins += text.lines().count();
        }
        names.push(&c.path);
    }
    const MAX_SHOWN: usize = 5;
    let shown = if names.len() <= MAX_SHOWN {
        names.join(", ")
    } else {
        format!("{}, +{} more", names[..MAX_SHOWN].join(", "), names.len() - MAX_SHOWN)
    };
    format!("{} file(s) changed (+{total_ins} -{total_del}): {shown}", changes.len())
}

pub fn has_head(repo: &Path) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok()
}

/// True when `rev` resolves to a git object inside `repo` (read-only).
pub fn has_object(repo: &Path, rev: &str) -> bool {
    let trimmed = rev.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return false;
    }
    git_readonly(repo, &["cat-file", "-e", &format!("{trimmed}^{{object}}")]).is_ok()
}

/// The checked-out branch name, if the project is a git repo and HEAD is not detached.
pub fn current_branch(repo: &Path) -> Option<String> {
    let name = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok()?.trim().to_string();
    if name.is_empty() || name == "HEAD" {
        None
    } else {
        Some(name)
    }
}

static INDEX_REFRESH_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempIndexGuard(PathBuf);
impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn index_stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Safely save Git's stat-cache refresh without acquiring `index.lock` during polling.
/// Hard-links `.git/index`, runs `git update-index -q --ignore-submodules --refresh` against
/// the link, and swaps it back only when no `index.lock` exists, the index did not change in
/// the meantime, and the refreshed file kept the exact same byte length (preserving extensions).
pub fn save_index_refresh(repo: &Path) -> bool {
    let Ok(raw_index) = git_readonly(repo, &["rev-parse", "--git-path", "index"]) else {
        return false;
    };
    let trimmed = raw_index.trim();
    if trimmed.is_empty() {
        return false;
    }
    let index_path = {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() { p } else { repo.join(p) }
    };
    if !index_path.is_file() {
        return false;
    }
    let lock_path = index_path.with_file_name("index.lock");
    if lock_path.exists() {
        return false;
    }
    let Some(before) = index_stamp(&index_path) else {
        return false;
    };
    let seq = INDEX_REFRESH_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = index_path.with_file_name(format!("index.tm-refresh-{}-{seq}", std::process::id()));
    if std::fs::hard_link(&index_path, &tmp_path).is_err() {
        return false;
    }
    let guard = TempIndexGuard(tmp_path.clone());
    // Note: `--refresh` exits non-zero (1) when tracked files have real modifications, even though
    // it still updates stat entries for unchanged files; only bail on lock/race/size mismatch.
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=keep",
            "-c",
            "splitIndex.sharedIndexExpire=never",
            "update-index",
            "-q",
            "--ignore-submodules",
            "--refresh",
        ])
        .env("GIT_INDEX_FILE", &tmp_path)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if status.is_err() || lock_path.exists() {
        return false;
    }
    let Some(after_orig) = index_stamp(&index_path) else {
        return false;
    };
    if after_orig != before {
        return false;
    }
    let Ok(refreshed_meta) = std::fs::metadata(&tmp_path) else {
        return false;
    };
    if refreshed_meta.len() != before.0 {
        return false;
    }
    if refreshed_meta.modified().ok() == Some(before.1) {
        return true;
    }
    if std::fs::rename(&tmp_path, &index_path).is_ok() {
        std::mem::forget(guard);
        true
    } else {
        false
    }
}

static LAST_INDEX_REFRESH: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();
const INDEX_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

fn maybe_save_index_refresh(repo: &Path) {
    let cache = LAST_INDEX_REFRESH.get_or_init(|| Mutex::new(HashMap::new()));
    let should_refresh = {
        let mut map = cache.lock().unwrap();
        let now = Instant::now();
        let stale = map
            .get(repo)
            .is_none_or(|prev| now.saturating_duration_since(*prev) >= INDEX_REFRESH_INTERVAL);
        if stale {
            if map.len() >= 256 {
                map.clear();
            }
            map.insert(repo.to_path_buf(), now);
            true
        } else {
            false
        }
    };
    if should_refresh {
        let _ = save_index_refresh(repo);
    }
}

/// Inspect current branch, detached-HEAD state, and dirty status in a single `git status` call.
pub fn head_and_dirty(repo: &Path) -> Option<(Option<String>, bool, bool)> {
    let out = git_readonly(repo, &["status", "--porcelain=v2", "--branch"]).ok()?;
    maybe_save_index_refresh(repo);
    let mut head_name: Option<String> = None;
    let mut oid: Option<String> = None;
    let mut dirty = false;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            oid = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            head_name = Some(rest.trim().to_string());
        } else if !line.starts_with('#') && !line.trim().is_empty() {
            dirty = true;
            break;
        }
    }
    let head = head_name.as_deref().unwrap_or("");
    let detached = head == "(detached)" && oid.as_deref() != Some("(initial)");
    let branch = if head.is_empty() || head == "(detached)" || head == "(unknown)" {
        None
    } else {
        Some(head.to_string())
    };
    Some((branch, detached, dirty))
}

/// Keep the daemon's own run state and dictionary out of `git status`. Local exclude only;
/// the project's committed gitignore is left alone. Architecture and change docs stay visible.
pub fn ensure_exclude(repo: &Path) -> anyhow::Result<()> {
    let path = git_path(repo, "info/exclude").unwrap_or_else(|| repo.join(".git/info/exclude"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    let mut changed = false;
    for line in [
        ".taskmaster/runs/",
        ".taskmaster/races/",
        ".taskmaster/dictionary/",
        ".taskmaster/commons/",
        ".taskmaster/evals/",
        ".taskmaster/skills/",
        ".taskmaster/errorography.json",
        ".taskmaster/citations.json",
        ".taskmaster/pairing.json",
        ".taskmaster/devices.json",
        ".taskmaster/config.json",
        ".taskmaster/hosts.json",
        ".taskmaster/env.local.json",
        ".taskmaster/taskmaster.db*",
        ".taskmaster/reviews/jobs/",
        ".flow/index.sqlite*",
    ] {
        if !next.lines().any(|have| have == line) {
            if !changed {
                next.push_str("# taskmaster\n");
                changed = true;
            }
            next.push_str(line);
            next.push('\n');
        }
    }
    if changed {
        std::fs::write(path, next)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// `A` added, `M` modified, `D` deleted.
    pub status: char,
    pub path: String,
}

/// Every file committed in the worktree's index, relative to its root.
pub fn tracked_files(repo: &Path) -> anyhow::Result<Vec<String>> {
    Ok(git_readonly(repo, &["ls-files", "-z"])?.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
}

/// Staged and unstaged edits plus untracked files, against the worktree's `HEAD`.
pub fn worktree_changes(repo: &Path) -> anyhow::Result<Vec<Change>> {
    let mut changes = parse_name_status(&git_readonly(repo, &["diff", "--no-renames", "--name-status", "-z", "HEAD"])?);
    let mut args = vec!["ls-files".to_string(), "--others".into(), "--exclude-standard".into(), "-z".into()];
    args.extend(ARTIFACTS.iter().map(|pattern| format!("--exclude={pattern}")));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let untracked = git_readonly(repo, &refs)?;
    let mut seen: HashSet<String> = changes.iter().map(|c| c.path.clone()).collect();
    for path in untracked.split('\0').filter(|p| !p.is_empty()) {
        if seen.insert(path.to_string()) {
            changes.push(Change { status: 'A', path: path.into() });
        }
    }
    changes.retain(|c| c.status != 'A' || !is_artifact(&c.path));
    Ok(changes)
}

/// A worker that moved its worktree's `.git` somewhere else (see [`restore_worktree_git`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Relocated {
    /// The git dir (or foreign `.git` directory) the worktree pointed at.
    pub foreign: PathBuf,
    /// Commits found there that are not in the worktree's own history (best effort).
    pub commits: usize,
}

fn gitdir_of(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let target = PathBuf::from(text.lines().next()?.strip_prefix("gitdir:")?.trim());
    Some(if target.is_absolute() { target } else { worktree.join(target) })
}

/// A sandboxed worker cannot write to the project's `.git`, so one may copy it, point the
/// worktree's `.git` file at the copy and commit there (or run `git init`). Collecting
/// changes would then diff against that moved HEAD and see nothing. This puts the `.git`
/// file back at the worktree's own admin dir under the project, so the next diff is against
/// the unit base and holds the worker's files, committed or not.
///
/// Returns `None` when the worktree is intact or is not a linked worktree of `project`.
pub fn restore_worktree_git(project: &Path, worktree: &Path) -> anyhow::Result<Option<Relocated>> {
    let canon = |p: &Path| tm_harness::paths::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if canon(worktree) == canon(project) {
        return Ok(None);
    }
    let common = git_readonly(project, &["rev-parse", "--git-common-dir"])?;
    let common = PathBuf::from(common.trim());
    let common = canon(&if common.is_absolute() { common } else { project.join(common) });
    let admin_root = common.join("worktrees");
    let dot_git = worktree.join(".git");
    if let Some(current) = gitdir_of(worktree)
        && canon(&current).starts_with(&admin_root)
        && current.join("HEAD").exists()
    {
        return Ok(None);
    }
    // Find this worktree's own admin dir: its `gitdir` file names `<worktree>/.git`.
    let ours = canon(worktree).join(".git");
    let Some(admin) = std::fs::read_dir(&admin_root)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|dir| {
            std::fs::read_to_string(dir.join("gitdir"))
                .map(|t| {
                    let p = PathBuf::from(t.trim());
                    p.parent().map(canon).map(|d| d.join(".git")) == Some(ours.clone())
                })
                .unwrap_or(false)
        })
    else {
        return Ok(None);
    };
    let base = std::fs::read_to_string(admin.join("HEAD")).unwrap_or_default();
    let base = base.trim();
    let meta = std::fs::symlink_metadata(&dot_git).ok();
    let foreign = if meta.as_ref().is_some_and(|m| m.is_dir()) {
        dot_git.clone()
    } else {
        gitdir_of(worktree).unwrap_or_else(|| dot_git.clone())
    };
    let commits = if base.is_empty() || !foreign.exists() {
        0
    } else {
        git_readonly(&foreign, &["rev-list", "--count", "HEAD", "--not", base])
            .ok()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0)
    };
    if let Some(m) = meta {
        if m.file_type().is_symlink() {
            let _ = std::fs::remove_file(&dot_git);
        } else if m.is_dir() {
            std::fs::remove_dir_all(&dot_git)
                .with_context(|| format!("could not remove relocated {}", dot_git.display()))?;
        }
    }
    std::fs::write(&dot_git, format!("gitdir: {}\n", admin.display()))
        .context("could not restore the worktree's .git file")?;
    Ok(Some(Relocated { foreign, commits }))
}

/// Whether a change in `worktree` leaves the file as it already is in `tree`: the same
/// bytes, or deleted where `tree` does not have it either.
pub fn same_as(worktree: &Path, tree: &Path, change: &Change) -> bool {
    let theirs = std::fs::read(tree.join(&change.path));
    if change.status == 'D' {
        return theirs.is_err();
    }
    match (std::fs::read(worktree.join(&change.path)), theirs) {
        (Ok(mine), Ok(theirs)) => mine == theirs,
        _ => false,
    }
}

/// One file updated or deleted in a worktree by [`sync_worktree_excluding`], together with the
/// SHA-256 digest of the bytes written (or `None` for a deletion) so downstream ownership checks
/// can distinguish daemon-synced sibling files from worker edits even if `tree` later moves on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedFile {
    pub path: String,
    pub deleted: bool,
    pub sha256: Option<[u8; 32]>,
}

/// Summary of a [`sync_worktree_excluding`] pass.
#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    /// Relative paths whose on-disk content changed during this sync pass.
    pub updated: Vec<String>,
    /// All non-excluded files represented in `base..HEAD` with their synced content digests.
    pub snapshots: Vec<SyncedFile>,
}

static SYNC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn compile_exclude_globs(globs: &[String]) -> Option<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    let mut any = false;
    for glob in globs {
        for alt in tm_core::glob_alternatives(glob) {
            let pat = alt.trim().trim_start_matches("./");
            if pat.is_empty() {
                continue;
            }
            if let Ok(compiled) = globset::Glob::new(pat) {
                builder.add(compiled);
                any = true;
            }
        }
    }
    if any { builder.build().ok() } else { None }
}

fn is_flow_sqlite(path: &str) -> bool {
    let norm = path.trim_start_matches("./");
    norm.starts_with(".flow/index.sqlite")
        || Path::new(norm)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("index.sqlite") && norm.starts_with(".flow/"))
}

fn atomic_write_bytes(src: &Path, dest: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let seq = SYNC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".tm-sync-{}-{seq}.tmp", std::process::id()));
    let write_res = (|| -> anyhow::Result<()> {
        std::fs::write(&tmp, bytes)?;
        if let Ok(meta) = std::fs::metadata(src) {
            let _ = std::fs::set_permissions(&tmp, meta.permissions());
        }
        std::fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

/// Bring `worktree` up to date with `tree` by atomically copying every file that changed in
/// `tree` since `worktree`'s commit, skipping `.flow/index.sqlite*` and any path matching
/// `exclude_globs` (e.g. an active worker's `owned_glob` plus independent same/later-phase
/// sibling globs). Files whose on-disk bytes already match `tree` are left untouched so
/// timestamps and test caches are preserved.
pub fn sync_worktree_excluding_globs(
    worktree: &Path,
    tree: &Path,
    exclude_globs: &[String],
) -> anyhow::Result<SyncReport> {
    let base = head(worktree)?;
    let exclude = compile_exclude_globs(exclude_globs);
    let changed = git(tree, &["diff", "--no-renames", "--name-status", "-z", &base, "HEAD"])?;
    let mut report = SyncReport::default();
    for change in parse_name_status(&changed) {
        if !safe_rel(&change.path) || is_flow_sqlite(&change.path) {
            continue;
        }
        if exclude.as_ref().is_some_and(|set| set.is_match(&change.path)) {
            continue;
        }
        let dest = worktree.join(&change.path);
        if change.status == 'D' {
            if dest.exists() {
                let _ = std::fs::remove_file(&dest);
                report.updated.push(change.path.clone());
            }
            report.snapshots.push(SyncedFile { path: change.path, deleted: true, sha256: None });
            continue;
        }
        let src = tree.join(&change.path);
        let src_bytes = match std::fs::read(&src) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let digest: [u8; 32] = Sha256::digest(&src_bytes).into();
        let already_same = std::fs::read(&dest).ok().as_deref() == Some(src_bytes.as_slice());
        if !already_same {
            atomic_write_bytes(&src, &dest, &src_bytes)
                .with_context(|| format!("cannot sync {}", change.path))?;
            report.updated.push(change.path.clone());
        }
        report.snapshots.push(SyncedFile { path: change.path, deleted: false, sha256: Some(digest) });
    }
    Ok(report)
}

/// Convenience wrapper around [`sync_worktree_excluding_globs`] for a single optional exclude glob.
pub fn sync_worktree_excluding(
    worktree: &Path,
    tree: &Path,
    exclude_glob: Option<&str>,
) -> anyhow::Result<SyncReport> {
    let globs: Vec<String> = exclude_glob.into_iter().map(str::to_string).collect();
    sync_worktree_excluding_globs(worktree, tree, &globs)
}

/// Bring a worktree kept open for a follow-up up to date with `tree`: every file that
/// changed in `tree` since the worktree's commit is copied over (or removed). The worktree's
/// own edits to other files stay. Only plain file writes; nothing in git moves.
pub fn sync_worktree(worktree: &Path, tree: &Path) -> anyhow::Result<()> {
    sync_worktree_excluding(worktree, tree, None).map(|_| ())
}

/// Reset a reusable worktree cleanly to `tree`'s exact `HEAD` commit and remove any untracked
/// files left by the previous unit, so a warm ACP session can safely build a subsequent unit
/// without inheriting stale edits or stray files.
pub fn reset_worktree(worktree: &Path, tree: &Path) -> anyhow::Result<()> {
    if worktree == tree {
        bail!("cannot reset the main run tree as a reusable worker worktree");
    }
    let target = head(tree)?;
    git(worktree, &["reset", "--hard", &target])?;
    git(worktree, &["clean", "-fd"])?;
    // Drop any derived `.flow/index.sqlite*` left behind so nothing reads a stale index.
    let flow_dir = worktree.join(".flow");
    if flow_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(&flow_dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with("index.sqlite") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// What running a project's tests or installing its packages leaves in a worktree. A worker
/// with a shell makes these; they are never its work, so they are never merged or counted.
pub const ARTIFACTS: [&str; 15] = [
    "__pycache__/",
    "*.pyc",
    ".pytest_cache/",
    ".mypy_cache/",
    ".ruff_cache/",
    ".hypothesis/",
    ".tox/",
    ".nox/",
    ".venv/",
    "venv/",
    "*.egg-info/",
    ".coverage",
    "htmlcov/",
    "node_modules/",
    "target/",
];

/// Whether a new file is a build or test leftover (see [`ARTIFACTS`]).
pub fn is_artifact(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let dirs = &parts[..parts.len().saturating_sub(1)];
    let name = parts.last().copied().unwrap_or("");
    // A symlink such as `web/node_modules` is a single path with no parent directory to match.
    if ["node_modules", "target", ".venv", "venv"].contains(&name) {
        return true;
    }
    dirs.iter().any(|d| {
        ["__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".hypothesis", ".tox", ".nox", ".venv", "venv", "htmlcov", "node_modules", "target"].contains(d)
            || d.ends_with(".egg-info")
    }) || name.ends_with(".pyc")
        || name == ".coverage"
}

/// Everything changed in a scratch worktree as one diff, new files included. Stages the
/// changes, so call it only on a worktree that is about to be thrown away.
pub fn worktree_diff(repo: &Path) -> anyhow::Result<String> {
    git(repo, &["add", "-A"])?;
    project_diff(repo, &["--cached", "--no-color", "--no-ext-diff", "HEAD"], &[])
}

fn parse_name_status(out: &str) -> Vec<Change> {
    let mut parts = out.split('\0').filter(|p| !p.is_empty());
    let mut changes = Vec::new();
    while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
        changes.push(Change { status: status.chars().next().unwrap_or('M'), path: path.into() });
    }
    changes
}

pub fn add_worktree(repo: &Path, path: &Path, head: &str) -> anyhow::Result<()> {
    let path = path.to_str().context("worktree path is not valid UTF-8")?;
    if head.starts_with('-') {
        bail!("invalid revision");
    }
    // A directory that is gone (a cleared `/tmp`, a thrown-away worktree) leaves its
    // registration behind, and `worktree add` refuses the same path. Prune drops only
    // registrations whose directory is missing and leaves locked ones, so it is safe
    // beside another run of the same project.
    let _ = git(repo, &["worktree", "prune"]);
    let add = || git(repo, &["worktree", "add", "--detach", "--quiet", path, head]).map(|_| ());
    match add() {
        Err(err) if err.to_string().contains("already registered") => {
            let _ = git(repo, &["worktree", "prune"]);
            add()
        }
        done => done,
    }
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// Check `branch` out at `path`, creating it at `base` when it does not exist yet.
pub fn open_branch(repo: &Path, path: &Path, branch: &str, base: &str) -> anyhow::Result<()> {
    if base.starts_with('-') || branch.starts_with('-') {
        bail!("invalid revision");
    }
    // A checkout that was deleted from disk still holds its branch until it is pruned.
    let _ = git(repo, &["worktree", "prune"]);
    let path = path.to_str().context("worktree path is not valid UTF-8")?;
    if branch_exists(repo, branch) {
        git(repo, &["worktree", "add", "--quiet", path, branch]).map(|_| ())
    } else {
        git(repo, &["worktree", "add", "--quiet", "--no-track", "-b", branch, path, base]).map(|_| ())
    }
}

/// Bring `branch` into whatever the project has checked out. Fast-forward when the
/// project has not moved, a merge commit when it has. `false` when git refused, which
/// leaves the project exactly as it was.
pub fn merge_branch(repo: &Path, branch: &str, generated: &[&str]) -> bool {
    if git(repo, &["merge", "--ff-only", "--quiet", branch]).is_ok() {
        return true;
    }
    let message = format!("taskmaster: merge {branch}");
    if git(repo, &["merge", "--no-edit", "--quiet", "-m", &message, branch]).is_ok() {
        return true;
    }
    if settle_generated(repo, generated) {
        return true;
    }
    let _ = git(repo, &["merge", "--abort"]);
    false
}

/// Two runs that finish side by side both rewrite the generated documents, and git sees
/// that as a conflict. When those are the only conflicts, the incoming copy is taken:
/// it describes the run being merged, which is what the files are for.
fn settle_generated(repo: &Path, generated: &[&str]) -> bool {
    let Ok(unmerged) = git(repo, &["diff", "--name-only", "--diff-filter=U", "-z"]) else { return false };
    let paths: Vec<&str> = unmerged.split('\0').filter(|path| !path.is_empty()).collect();
    let is_gen = |path: &str| {
        generated.iter().any(|g| if g.ends_with('/') { path.starts_with(g) } else { path == *g })
    };
    if paths.is_empty() || !paths.iter().all(|path| is_gen(path)) {
        return false;
    }
    let mut take = vec!["checkout", "--theirs", "--"];
    take.extend(&paths);
    let mut add = vec!["add", "--"];
    add.extend(&paths);
    git(repo, &take).is_ok() && git(repo, &add).is_ok() && git(repo, &["commit", "-q", "--no-edit"]).is_ok()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeDirtyStatus {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

impl WorktreeDirtyStatus {
    pub fn is_dirty(&self) -> bool {
        !self.staged.is_empty() || !self.unstaged.is_empty() || !self.untracked.is_empty()
    }

    pub fn all_entries(&self) -> Vec<String> {
        let mut out = Vec::new();
        for p in &self.staged {
            out.push(format!("staged: {p}"));
        }
        for p in &self.unstaged {
            out.push(format!("unstaged: {p}"));
        }
        for p in &self.untracked {
            out.push(format!("untracked: {p}"));
        }
        out
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.staged.is_empty() {
            parts.push(format!("{} staged", self.staged.len()));
        }
        if !self.unstaged.is_empty() {
            parts.push(format!("{} unstaged", self.unstaged.len()));
        }
        if !self.untracked.is_empty() {
            parts.push(format!("{} untracked", self.untracked.len()));
        }
        parts.join(", ")
    }
}

#[derive(Debug, Clone)]
pub enum WorktreeRemoveError {
    Dirty(WorktreeDirtyStatus),
    GitError(String),
    IoError(String),
}

impl std::fmt::Display for WorktreeRemoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorktreeRemoveError::Dirty(st) => {
                write!(f, "worktree has uncommitted changes ({})", st.summary())
            }
            WorktreeRemoveError::GitError(msg) => write!(f, "git worktree removal failed: {msg}"),
            WorktreeRemoveError::IoError(msg) => write!(f, "filesystem removal failed: {msg}"),
        }
    }
}

/// Inspect staged, unstaged, and untracked changes inside `worktree`.
/// Never swallows git errors.
pub fn worktree_dirty_status(worktree: &Path) -> Result<WorktreeDirtyStatus, String> {
    let out = Command::new("git")
        .args(["status", "--porcelain=v1", "-uall"])
        .current_dir(worktree)
        .output()
        .map_err(|e| format!("failed to run git status in `{}`: {e}", worktree.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git status failed in `{}`", worktree.display())
        } else {
            stderr
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut status = WorktreeDirtyStatus::default();
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = line[3..].trim().to_string();
        if path.is_empty() {
            continue;
        }
        if x == '?' && y == '?' {
            status.untracked.push(path);
        } else {
            if x != ' ' && x != '?' {
                status.staged.push(path.clone());
            }
            if y != ' ' && y != '?' {
                status.unstaged.push(path);
            }
        }
    }
    Ok(status)
}

/// Remove a git worktree safely: when `force` is false, refuses to remove a worktree with
/// staged, unstaged, or untracked changes and never swallows git or filesystem errors.
pub fn remove_worktree_safe(repo: &Path, path: &Path, force: bool) -> Result<bool, WorktreeRemoveError> {
    if !path.exists() {
        let _ = git(repo, &["worktree", "prune"]);
        return Ok(false);
    }
    if !force {
        let dirty = worktree_dirty_status(path).map_err(WorktreeRemoveError::GitError)?;
        if dirty.is_dirty() {
            return Err(WorktreeRemoveError::Dirty(dirty));
        }
    }
    let Some(path_str) = path.to_str() else {
        return Err(WorktreeRemoveError::IoError("non-UTF-8 worktree path".into()));
    };
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path_str);
    git(repo, &args).map_err(|e| WorktreeRemoveError::GitError(format!("{e:#}")))?;
    if path.exists() {
        std::fs::remove_dir_all(path)
            .map_err(|e| WorktreeRemoveError::IoError(format!("cannot remove `{}`: {e}", path.display())))?;
    }
    if path.exists() {
        return Err(WorktreeRemoveError::IoError(format!(
            "worktree directory `{}` still exists after removal",
            path.display()
        )));
    }
    Ok(true)
}

pub fn remove_worktree(repo: &Path, path: &Path) -> anyhow::Result<()> {
    let Some(path) = path.to_str() else { return Ok(()) };
    git(repo, &["worktree", "remove", "--force", path]).map(|_| ())
}

/// Stage `paths` and commit them. `Ok(None)` when there is nothing new to commit.
pub fn commit_paths(repo: &Path, message: &str, paths: &[String]) -> anyhow::Result<Option<String>> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut add = vec!["add".to_string(), "--".to_string()];
    add.extend(paths.iter().cloned());
    let add_ref: Vec<&str> = add.iter().map(String::as_str).collect();
    git(repo, &add_ref)?;
    let staged = git(repo, &["diff", "--cached", "--name-only"])?;
    if staged.trim().is_empty() {
        return Ok(None);
    }
    git(repo, &["commit", "-q", "-m", message])?;
    Ok(Some(head(repo)?))
}

/// A relative path that cannot climb out of the project.
pub fn safe_rel(path: &str) -> bool {
    tm_core::safe_rel(path)
}

fn link_dir(src: &Path, dst: &Path) {
    if !src.is_dir() || dst.exists() || dst.symlink_metadata().is_ok() {
        return;
    }
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(src, dst);
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_dir(src, dst);
}

#[cfg(target_os = "linux")]
static REFLINK_CAP_CACHE: OnceLock<Mutex<HashMap<(u64, u64), bool>>> = OnceLock::new();
#[cfg(target_os = "linux")]
static REFLINK_PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "linux")]
fn supports_reflink(src: &Path, dst: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(src_dev) = std::fs::metadata(src).map(|m| m.dev()) else {
        return false;
    };
    let Some(dst_parent) = dst.parent() else {
        return false;
    };
    let Ok(dst_dev) = std::fs::metadata(dst_parent).map(|m| m.dev()) else {
        return false;
    };
    let key = (src_dev, dst_dev);
    let cache = REFLINK_CAP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&supported) = cache.lock().unwrap().get(&key) {
        return supported;
    }
    if src_dev != dst_dev {
        cache.lock().unwrap().insert(key, false);
        return false;
    }
    let seq = REFLINK_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let probe_src = dst_parent.join(format!(".tm-reflink-src-{pid}-{seq}"));
    let probe_dst = dst_parent.join(format!(".tm-reflink-dst-{pid}-{seq}"));
    let supported = if std::fs::write(&probe_src, b"x").is_ok() {
        Command::new("cp")
            .args(["--reflink=always", "--"])
            .arg(&probe_src)
            .arg(&probe_dst)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    } else {
        false
    };
    let _ = std::fs::remove_file(&probe_src);
    let _ = std::fs::remove_file(&probe_dst);
    cache.lock().unwrap().insert(key, supported);
    supported
}

/// Zero-copy Copy-on-Write directory clone when supported by the underlying filesystem:
/// - macOS APFS: `clonefile(src, dst, CLONE_NOFOLLOW)`
/// - Linux Btrfs / XFS reflink / bcachefs: `cp -a --reflink=always -- src dst`
///
/// Returns `true` only when a true CoW clone succeeded; never falls back to a slow full byte copy.
pub fn cow_clone_dir(src: &Path, dst: &Path) -> bool {
    if !src.is_dir() || dst.exists() || dst.symlink_metadata().is_ok() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> std::ffi::c_int;
        }
        const CLONE_NOFOLLOW: u32 = 0x0001;
        let (Ok(c_src), Ok(c_dst)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else {
            return false;
        };
        let rc = unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), CLONE_NOFOLLOW) };
        if rc == 0 {
            return true;
        }
        if dst.symlink_metadata().is_ok() {
            let _ = std::fs::remove_dir_all(dst);
        }
        false
    }
    #[cfg(target_os = "linux")]
    {
        if !supports_reflink(src, dst) {
            return false;
        }
        let ok = Command::new("cp")
            .args(["-a", "--reflink=always", "--"])
            .arg(src)
            .arg(dst)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return true;
        }
        if dst.symlink_metadata().is_ok() {
            let _ = std::fs::remove_dir_all(dst);
        }
        false
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (src, dst);
        false
    }
}

/// Zero-copy Copy-on-Write single-file clone (APFS `clonefile` or Linux `--reflink=always`).
pub fn cow_clone_file(src: &Path, dst: &Path) -> bool {
    if !src.is_file() || dst.exists() || dst.symlink_metadata().is_ok() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> std::ffi::c_int;
        }
        const CLONE_NOFOLLOW: u32 = 0x0001;
        let (Ok(c_src), Ok(c_dst)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else {
            return false;
        };
        let rc = unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), CLONE_NOFOLLOW) };
        if rc == 0 {
            return true;
        }
        if dst.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(dst);
        }
        false
    }
    #[cfg(target_os = "linux")]
    {
        let ok = Command::new("cp")
            .args(["-a", "--reflink=always", "--"])
            .arg(src)
            .arg(dst)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return true;
        }
        if dst.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(dst);
        }
        false
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (src, dst);
        false
    }
}

/// Provision a heavy dependency directory into a worktree: prefer a zero-copy CoW snapshot
/// (so parallel workers cannot mutate each other's caches), falling back to a symlink when the
/// filesystem does not support reflinks.
fn provision_dep_dir(src: &Path, dst: &Path) {
    if !src.is_dir() || dst.exists() || dst.symlink_metadata().is_ok() {
        return;
    }
    if !cow_clone_dir(src, dst) {
        link_dir(src, dst);
    }
}

/// True for runtime dotenv files (`.env`, `.env.local`, `.env.development`, etc.), excluding
/// checked-in templates like `.env.example`, `.env.sample`, `.env.template`, and `.env.dist`.
pub fn is_copyable_env_filename(name: &str) -> bool {
    if name == ".env" {
        return true;
    }
    if !name.starts_with(".env.") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !lower.ends_with(".example")
        && !lower.ends_with(".sample")
        && !lower.ends_with(".template")
        && !lower.ends_with(".dist")
        && !lower.ends_with(".bak")
        && !lower.ends_with(".orig")
}

fn copy_env_files_in_dir(check_git_ignore: bool, src_dir: &Path, dst_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return 0;
    };
    let mut copied = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        if !is_copyable_env_filename(name_str) {
            continue;
        }
        let src = entry.path();
        // Refuse symlinks so a symlinked `.env` cannot pull arbitrary host files into a worktree.
        let Ok(meta) = std::fs::symlink_metadata(&src) else { continue };
        if !meta.file_type().is_file() {
            continue;
        }
        if check_git_ignore
            && !run_git_timeout(
                src_dir,
                &["check-ignore", "-q", "--", name_str],
                &[("GIT_OPTIONAL_LOCKS", "0")],
                TIMEOUT_DEFAULT,
            )
            .is_ok_and(|o| o.status.success())
        {
            continue;
        }
        let dst = dst_dir.join(name_str);
        if dst.exists() || dst.symlink_metadata().is_ok() {
            continue;
        }
        let ok = cow_clone_file(&src, &dst) || std::fs::copy(&src, &dst).is_ok();
        if ok {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600));
            }
            copied += 1;
        }
    }
    copied
}

/// Copy host `.env` / `.env.*` runtime files into a worktree with `0600` permissions (never
/// following symlinks, never overwriting files already tracked in git, and in a git repo
/// only copying files that git ignores).
pub fn copy_env_files(project: &Path, tree: &Path) -> usize {
    let check_ignore = in_repo(project);
    let mut total = copy_env_files_in_dir(check_ignore, project, tree);
    let Ok(entries) = std::fs::read_dir(project) else {
        return total;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if s.starts_with('.') || matches!(s, "node_modules" | "target" | "venv" | "dist" | "build") {
            continue;
        }
        let sub_src = entry.path();
        let sub_dst = tree.join(s);
        if sub_src.is_dir() && sub_dst.is_dir() {
            total += copy_env_files_in_dir(check_ignore, &sub_src, &sub_dst);
        }
    }
    total
}

/// Let a checkout use the project's installed packages and runtime `.env` files in sub-second
/// time: tries zero-copy Copy-on-Write clones (`clonefile` on APFS, `cp --reflink=always` on
/// Btrfs/XFS) first, falling back to symlinks for `node_modules`/`.venv`/`venv` when the
/// filesystem does not support reflinks. `target/` is only CoW-cloned (never symlinked, so
/// parallel `cargo` invocations never collide on build locks).
pub fn borrow_node_modules(project: &Path, tree: &Path) {
    for name in ["node_modules", ".venv", "venv"] {
        provision_dep_dir(&project.join(name), &tree.join(name));
    }
    // Only CoW-clone Rust's `target/` directory; symlinking it causes lock contention across workers.
    let _ = cow_clone_dir(&project.join("target"), &tree.join("target"));
    // Monorepos often keep frontend/backend packages one level down (e.g. `web/node_modules`).
    if let Ok(entries) = std::fs::read_dir(project) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            if s.starts_with('.') || matches!(s, "node_modules" | "target" | "venv" | "dist" | "build") {
                continue;
            }
            let sub_src = entry.path().join("node_modules");
            let sub_tree = tree.join(s);
            if sub_src.is_dir() && sub_tree.is_dir() {
                provision_dep_dir(&sub_src, &sub_tree.join("node_modules"));
            }
        }
    }
    let _ = copy_env_files(project, tree);
}

pub fn worktree_dir(project: &Path, run_id: &str, label: &str) -> PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    project.hash(&mut hasher);
    let slug: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    std::env::temp_dir().join(format!("tm-daemon-{:x}-{}-{}", hasher.finish(), run_id, slug))
}

/// The directory every worktree of `project` is made in: `<temp>/tm-daemon-<hash>-`
/// followed by the run and the label.
fn worktree_prefix(project: &Path) -> String {
    let dir = worktree_dir(project, "", "");
    dir.file_name().map(|n| n.to_string_lossy().trim_end_matches('-').to_string() + "-").unwrap_or_default()
}

/// If `path` is inside one of this project's run worktrees, the worktree's directory and
/// the path inside it. Agents see their worktree as the whole project, so the paths they
/// report are absolute paths in it, and mean the same file in the project.
pub fn in_worktree(project: &Path, path: &Path) -> Option<(PathBuf, PathBuf)> {
    let prefix = worktree_prefix(project);
    let temp = std::env::temp_dir();
    // The temp directory may itself be reached through a link (`/tmp` on a Mac).
    for base in [Some(temp.clone()), temp.real_path().ok()].into_iter().flatten() {
        let Ok(rest) = path.strip_prefix(&base) else { continue };
        let mut parts = rest.components();
        let Some(first) = parts.next() else { continue };
        let name = first.as_os_str().to_string_lossy();
        if !name.starts_with(&prefix) {
            continue;
        }
        let inner: PathBuf = parts.collect();
        if inner.as_os_str().is_empty() || !inner.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return None;
        }
        return Some((base.join(first.as_os_str()), inner));
    }
    None
}

/// `text` with every absolute worktree path of this project cut back to a path in the
/// project, for output an agent or a tool produced inside a worktree.
pub fn unroot_worktrees(project: &Path, text: &str) -> String {
    let prefix = worktree_prefix(project);
    let temp = std::env::temp_dir();
    let mut bases = vec![temp.display().to_string()];
    if let Ok(real) = temp.real_path() {
        bases.push(real.display().to_string());
    }
    let mut out = text.to_string();
    for base in bases {
        let needle = format!("{}/{prefix}", base.trim_end_matches('/'));
        while let Some(at) = out.find(&needle) {
            let after = at + needle.len();
            let end = out[after..].find('/').map(|i| after + i + 1).unwrap_or(out.len());
            out.replace_range(at..end, "");
        }
    }
    out
}

/// Create a new git repository at `path` and make an empty initial commit so later
/// runs have a `HEAD` to branch from. Identity is copied from `from` when that
/// repository (or the process's git config) has one; this never invents a name.
pub fn init_repo(path: &Path, from: Option<&Path>) -> anyhow::Result<()> {
    if path.join(".git").exists() {
        bail!("{} is already a git repository", path.display());
    }
    git(path, &["init", "-q", "-b", "main"])?;
    if let Some(from) = from {
        if let Ok(name) = git(from, &["config", "user.name"]) {
            let name = name.trim();
            if !name.is_empty() {
                git(path, &["config", "user.name", name])?;
            }
        }
        if let Ok(email) = git(from, &["config", "user.email"]) {
            let email = email.trim();
            if !email.is_empty() {
                git(path, &["config", "user.email", email])?;
            }
        }
    }
    git(path, &["commit", "--allow-empty", "-q", "-m", "Start of the project."])?;
    let _ = ensure_exclude(path);
    Ok(())
}

/// A remote address this daemon will store. An `https` address with a user or token in it
/// is refused, so a secret is never written into git config.
pub fn check_remote_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() || url.len() > 300 || url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.contains(['?', '#', '\\']) {
        return Err("a remote address is one line, up to 300 characters, with no query or spaces".into());
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        if host.is_empty() || host.contains('@') {
            return Err("paste the address without a token in it".into());
        }
        return Ok(());
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        if rest.is_empty() {
            return Err("that is not a git address".into());
        }
        return Ok(());
    }
    if url.starts_with("git@") && url.contains(':') {
        return Ok(());
    }
    // A folder on this machine. The daemon already reads the disk it is running on.
    if url.starts_with('/') && !url.contains("..") && is_repo(Path::new(url)) {
        return Ok(());
    }
    Err("a remote address starts with https://, ssh://, or git@, or is a folder on this machine".into())
}

pub fn check_remote_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with(['.', '-'])
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err("a remote name uses letters, digits, `.`, `_` and `-`".into());
    }
    Ok(())
}

/// A branch name that can be given to `git push` without being read as a flag.
pub fn check_branch_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 128
        || name.starts_with('-')
        || name.ends_with(['/', '.'])
        || name.contains("..")
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\@".contains(c))
    {
        return Err("that is not a branch name".into());
    }
    Ok(())
}

/// `origin` and the rest, as `(name, url)`.
pub fn remotes(repo: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let text = git_readonly(repo, &["remote", "-v"])?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(url)) = (parts.next(), parts.next()) else { continue };
        if parts.next() == Some("(push)") || !out.iter().any(|(have, _)| have == name) {
            if let Some(slot) = out.iter_mut().find(|(have, _)| have == name) {
                slot.1 = url.to_string();
            } else {
                out.push((name.to_string(), url.to_string()));
            }
        }
    }
    Ok(out)
}

pub fn dirty(repo: &Path) -> bool {
    git_readonly(repo, &["status", "--porcelain"]).ok().is_some_and(|text| !text.trim().is_empty())
}

/// Add `name` at `url`, or leave it when it already points there.
pub fn ensure_remote(repo: &Path, name: &str, url: &str) -> anyhow::Result<()> {
    match remotes(repo)?.into_iter().find(|(have, _)| have == name) {
        Some((_, current)) if current == url => Ok(()),
        Some((_, current)) => bail!("remote `{name}` already points at {current}"),
        None => {
            git(repo, &["remote", "add", name, url])?;
            Ok(())
        }
    }
}

/// Push `branch` to `remote`. `basic` is sent as one request header for this push
/// and is not written into the repository.
pub fn push(repo: &Path, remote: &str, branch: &str, basic: Option<&str>) -> anyhow::Result<()> {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args(["-c", "core.askPass="]);
    if let Some(header) = basic {
        command.arg("-c").arg(format!("http.extraHeader=Authorization: Basic {header}"));
    }
    command.args(["push", "-u", remote, branch]);
    apply_noninteractive_git_env(&mut command);
    let out = run_cmd_with_timeout(&mut command, None, TIMEOUT_NETWORK, "git push")?;
    if !out.status.success() {
        let err = tail_output(&out.stdout, &out.stderr, 2048);
        let err = match basic {
            Some(secret) => err.replace(secret, "***"),
            None => err,
        };
        bail!("git push failed: {}", err.trim());
    }
    Ok(())
}

/// Clone `url` into `dest`. `basic` is a one-shot request header, not stored.
pub fn clone_repo(url: &str, dest: &Path, basic: Option<&str>) -> anyhow::Result<()> {
    let mut command = Command::new("git");
    command.args(["-c", "core.askPass="]);
    if let Some(header) = basic {
        command.arg("-c").arg(format!("http.extraHeader=Authorization: Basic {header}"));
    }
    command.args(["clone", "--quiet", url]).arg(dest);
    apply_noninteractive_git_env(&mut command);
    let out = run_cmd_with_timeout(&mut command, None, TIMEOUT_NETWORK, "git clone")?;
    if !out.status.success() {
        let err = tail_output(&out.stdout, &out.stderr, 2048);
        let err = match basic {
            Some(secret) => err.replace(secret, "***"),
            None => err,
        };
        bail!("git clone failed: {}", err.trim());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Phase 3: Interactive Git Workbench & Hunk Patch Primitives
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct StatusEntry {
    pub path: String,
    pub index: String,
    pub worktree: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DetailedStatus {
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub merging: bool,
    pub rebasing: bool,
    pub staged: Vec<StatusEntry>,
    pub unstaged: Vec<StatusEntry>,
    pub untracked: Vec<String>,
    pub conflicted: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BranchInfo {
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub last_commit: String,
    pub subject: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StashEntry {
    pub index: usize,
    pub reference: String,
    pub message: String,
}

fn git_dir(repo: &Path) -> PathBuf {
    git_readonly(repo, &["rev-parse", "--git-dir"])
        .map(|raw| {
            let p = PathBuf::from(raw.trim());
            if p.is_absolute() { p } else { repo.join(p) }
        })
        .unwrap_or_else(|_| repo.join(".git"))
}

/// Structured working-tree status splitting staged, unstaged, untracked, and conflicted files,
/// plus upstream ahead/behind and merge/rebase state.
pub fn detailed_status(repo: &Path) -> anyhow::Result<DetailedStatus> {
    let raw = git_bytes_readonly(repo, &["status", "--porcelain=v2", "--branch", "-z"])?;
    let mut branch: Option<String> = None;
    let mut detached = false;
    let mut upstream: Option<String> = None;
    let mut ahead: u32 = 0;
    let mut behind: u32 = 0;
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicted = Vec::new();

    let mut records = raw.split(|&b| b == 0).peekable();
    while let Some(rec) = records.next() {
        if rec.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(rec);
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let name = rest.trim();
            if name == "(detached)" {
                detached = true;
                branch = None;
            } else {
                branch = Some(name.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            upstream = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    behind = n.parse().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            if !rest.is_empty() {
                untracked.push(rest.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("u ") {
            // Unmerged entry: `u <xy> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`
            let parts: Vec<&str> = rest.splitn(10, ' ').collect();
            if let Some(path) = parts.get(9) {
                conflicted.push((*path).to_string());
            }
        } else if let Some(rest) = line.strip_prefix("1 ") {
            // Ordinary changed entry: `1 <xy> <sub> <mH> <mI> <mW> <hH> <hI> <path>`
            let parts: Vec<&str> = rest.splitn(8, ' ').collect();
            if let (Some(xy), Some(path)) = (parts.first(), parts.get(7)) {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                if x != '.' {
                    staged.push(StatusEntry {
                        path: (*path).to_string(),
                        index: x.to_string(),
                        worktree: y.to_string(),
                    });
                }
                if y != '.' {
                    unstaged.push(StatusEntry {
                        path: (*path).to_string(),
                        index: x.to_string(),
                        worktree: y.to_string(),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("2 ") {
            // Rename/copy entry: `2 <xy> <sub> <mH> <mI> <mW> <hH> <hI> <Xscore> <path>\0<origPath>`
            let _orig = records.next();
            let parts: Vec<&str> = rest.splitn(9, ' ').collect();
            if let (Some(xy), Some(path)) = (parts.first(), parts.get(8)) {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                if x != '.' {
                    staged.push(StatusEntry {
                        path: (*path).to_string(),
                        index: x.to_string(),
                        worktree: y.to_string(),
                    });
                }
                if y != '.' {
                    unstaged.push(StatusEntry {
                        path: (*path).to_string(),
                        index: x.to_string(),
                        worktree: y.to_string(),
                    });
                }
            }
        }
    }

    let gdir = git_dir(repo);
    let merging = gdir.join("MERGE_HEAD").exists();
    let rebasing = gdir.join("rebase-merge").exists() || gdir.join("rebase-apply").exists();

    Ok(DetailedStatus {
        branch,
        detached,
        upstream,
        ahead,
        behind,
        merging,
        rebasing,
        staged,
        unstaged,
        untracked,
        conflicted,
    })
}

pub fn list_branches(repo: &Path) -> anyhow::Result<Vec<BranchInfo>> {
    let fmt = "%(HEAD)\t%(refname:short)\t%(upstream:short)\t%(upstream:track)\t%(objectname:short)\t%(contents:subject)";
    let out = git_readonly(repo, &["for-each-ref", "--sort=-committerdate", &format!("--format={fmt}"), "refs/heads"])?;
    let mut list = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.splitn(6, '\t').collect();
        if parts.len() < 6 {
            continue;
        }
        let current = parts[0].trim() == "*";
        let name = parts[1].trim().to_string();
        let upstream = (!parts[2].trim().is_empty()).then(|| parts[2].trim().to_string());
        let track = parts[3];
        let mut ahead = 0u32;
        let mut behind = 0u32;
        for chunk in track.trim_matches(|c| c == '[' || c == ']').split(',') {
            let chunk = chunk.trim();
            if let Some(n) = chunk.strip_prefix("ahead ") {
                ahead = n.trim().parse().unwrap_or(0);
            } else if let Some(n) = chunk.strip_prefix("behind ") {
                behind = n.trim().parse().unwrap_or(0);
            }
        }
        list.push(BranchInfo {
            name,
            current,
            upstream,
            ahead,
            behind,
            last_commit: parts[4].trim().to_string(),
            subject: parts[5].trim().to_string(),
        });
    }
    Ok(list)
}

pub fn checkout_branch(repo: &Path, name: &str, create: bool) -> anyhow::Result<()> {
    check_branch_name(name).map_err(|e| anyhow::anyhow!(e))?;
    if create {
        git(repo, &["checkout", "-b", name])?;
    } else {
        git(repo, &["checkout", name])?;
    }
    Ok(())
}

pub fn delete_branch(repo: &Path, name: &str, force: bool) -> anyhow::Result<()> {
    check_branch_name(name).map_err(|e| anyhow::anyhow!(e))?;
    if current_branch(repo).as_deref() == Some(name) {
        bail!("cannot delete the currently checked-out branch `{name}`");
    }
    let flag = if force { "-D" } else { "-d" };
    git(repo, &["branch", flag, name])?;
    Ok(())
}

pub fn stage_paths(repo: &Path, paths: &[String], all: bool) -> anyhow::Result<()> {
    if all {
        git(repo, &["add", "-A"])?;
        return Ok(());
    }
    if paths.is_empty() {
        bail!("choose at least one path to stage");
    }
    for p in paths {
        if !safe_rel(p) {
            bail!("refusing unsafe path `{p}`");
        }
    }
    let mut args = vec!["add", "--"];
    args.extend(paths.iter().map(String::as_str));
    git(repo, &args)?;
    Ok(())
}

pub fn unstage_paths(repo: &Path, paths: &[String], all: bool) -> anyhow::Result<()> {
    if all {
        if has_head(repo) {
            git(repo, &["reset", "HEAD", "--"])?;
        } else {
            git(repo, &["rm", "--cached", "-r", "--quiet", "."])?;
        }
        return Ok(());
    }
    if paths.is_empty() {
        bail!("choose at least one path to unstage");
    }
    for p in paths {
        if !safe_rel(p) {
            bail!("refusing unsafe path `{p}`");
        }
    }
    if has_head(repo) {
        let mut args = vec!["reset", "HEAD", "--"];
        args.extend(paths.iter().map(String::as_str));
        git(repo, &args)?;
    } else {
        let mut args = vec!["rm", "--cached", "--quiet", "--"];
        args.extend(paths.iter().map(String::as_str));
        git(repo, &args)?;
    }
    Ok(())
}

pub fn discard_paths(repo: &Path, paths: &[String]) -> anyhow::Result<()> {
    if paths.is_empty() {
        bail!("choose at least one path to discard");
    }
    let st = detailed_status(repo)?;
    let untracked_set: std::collections::HashSet<&str> = st.untracked.iter().map(String::as_str).collect();
    let mut tracked_to_restore: Vec<&str> = Vec::new();
    for p in paths {
        if !safe_rel(p) {
            bail!("refusing unsafe path `{p}`");
        }
        if untracked_set.contains(p.as_str()) {
            let full = repo.join(p);
            if full.is_dir() {
                let _ = std::fs::remove_dir_all(&full);
            } else if full.exists() || full.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&full);
            }
        } else {
            tracked_to_restore.push(p.as_str());
        }
    }
    if !tracked_to_restore.is_empty() {
        let mut args = vec!["checkout", "--"];
        args.extend(tracked_to_restore);
        git(repo, &args)?;
    }
    Ok(())
}

pub fn commit_staged(repo: &Path, message: &str, amend: bool) -> anyhow::Result<String> {
    let msg = message.trim();
    if msg.is_empty() {
        bail!("a commit message is required");
    }
    require_identity(repo)?;
    let mut args = vec!["commit", "-q", "-m", msg];
    if amend {
        args.push("--amend");
    }
    git(repo, &args)?;
    head(repo)
}

pub fn stash_list(repo: &Path) -> anyhow::Result<Vec<StashEntry>> {
    let out = git(repo, &["stash", "list", "--format=%gd\t%s"])?;
    let mut entries = Vec::new();
    for (idx, line) in out.lines().enumerate() {
        let mut parts = line.splitn(2, '\t');
        let reference = parts.next().unwrap_or("").trim().to_string();
        let message = parts.next().unwrap_or("").trim().to_string();
        if !reference.is_empty() {
            entries.push(StashEntry { index: idx, reference, message });
        }
    }
    Ok(entries)
}

pub fn stash_push(repo: &Path, message: Option<&str>, include_untracked: bool) -> anyhow::Result<String> {
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("-u");
    }
    if let Some(m) = message.map(str::trim).filter(|m| !m.is_empty()) {
        args.push("-m");
        args.push(m);
    }
    git(repo, &args)
}

pub fn stash_apply(repo: &Path, index: usize, pop: bool) -> anyhow::Result<String> {
    let stash_ref = format!("stash@{{{index}}}");
    let sub = if pop { "pop" } else { "apply" };
    git(repo, &["stash", sub, &stash_ref])
}

pub fn stash_drop(repo: &Path, index: usize) -> anyhow::Result<String> {
    let stash_ref = format!("stash@{{{index}}}");
    git(repo, &["stash", "drop", &stash_ref])
}

pub fn resolve_conflict(repo: &Path, path: &str, strategy: &str) -> anyhow::Result<()> {
    if !safe_rel(path) {
        bail!("refusing unsafe path `{path}`");
    }
    match strategy {
        "ours" => {
            git(repo, &["checkout", "--ours", "--", path])?;
            git(repo, &["add", "--", path])?;
        }
        "theirs" => {
            git(repo, &["checkout", "--theirs", "--", path])?;
            git(repo, &["add", "--", path])?;
        }
        "mark" => {
            git(repo, &["add", "--", path])?;
        }
        other => bail!("unknown conflict strategy `{other}`: use `ours`, `theirs`, or `mark`"),
    }
    Ok(())
}

pub fn abort_merge_or_rebase(repo: &Path) -> anyhow::Result<String> {
    let gdir = git_dir(repo);
    if gdir.join("MERGE_HEAD").exists() {
        git(repo, &["merge", "--abort"])?;
        return Ok("merge".into());
    }
    if gdir.join("rebase-merge").exists() || gdir.join("rebase-apply").exists() {
        git(repo, &["rebase", "--abort"])?;
        return Ok("rebase".into());
    }
    bail!("no merge or rebase is currently in progress")
}

pub fn working_diff(repo: &Path, staged: bool, path: Option<&str>) -> anyhow::Result<String> {
    let mut args = vec!["--no-color"];
    if staged {
        args.push("--cached");
    }
    let mut paths = Vec::new();
    if let Some(p) = path.filter(|s| !s.trim().is_empty()) {
        if !safe_rel(p) {
            bail!("refusing unsafe path `{p}`");
        }
        paths.push(p.to_string());
    }
    project_diff(repo, &args, &paths)
}

/// Apply or reverse a single-hunk unified patch against `repo` (index when `cached`, working tree otherwise).
pub fn apply_hunk_patch(repo: &Path, patch: &str, reverse: bool, cached: bool) -> anyhow::Result<()> {
    use std::io::Write;
    if patch.trim().is_empty() {
        bail!("patch is empty");
    }
    if patch.len() > 512 * 1024 {
        bail!("patch exceeds 512 KiB limit");
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["apply", "--unidiff-zero", "--whitespace=nowarn"]);
    if cached {
        cmd.arg("--cached");
    }
    if reverse {
        cmd.arg("-R");
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to run git apply")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(patch.as_bytes());
        if !patch.ends_with('\n') {
            let _ = stdin.write_all(b"\n");
        }
    }
    let out = child.wait_with_output().context("git apply failed")?;
    if !out.status.success() {
        bail!("git apply failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symlinked_node_modules_is_an_artifact() {
        assert!(is_artifact("web/node_modules"));
        assert!(is_artifact("node_modules"));
        assert!(is_artifact("web/node_modules/x/index.js"));
        assert!(!is_artifact("web/src/node_modules_list.ts"));
    }

    fn relocation_repo(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("tm-git-reloc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&repo).status().unwrap();
        git(&repo, &["config", "user.name", "Test"]).unwrap();
        git(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-q", "-m", "start"]).unwrap();
        let wt = root.join("wt");
        add_worktree(&repo, &wt, &head(&repo).unwrap()).unwrap();
        (repo, wt)
    }

    /// What the trial worker did: copy the git dirs into scratch, repoint `.git`, commit there.
    fn relocate_and_commit(repo: &Path, wt: &Path) -> PathBuf {
        let own = gitdir_of(wt).unwrap();
        let scratch = wt.parent().unwrap().join("scratch");
        let common = repo.join(".git");
        std::fs::create_dir_all(&scratch).unwrap();
        let copy = |from: &Path, to: &Path| {
            assert!(std::process::Command::new("cp").arg("-a").arg(from).arg(to).status().unwrap().success());
        };
        copy(&common, &scratch.join("git-common"));
        copy(&own, &scratch.join("git-wt"));
        std::fs::write(scratch.join("git-wt/commondir"), "../git-common\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", scratch.join("git-wt").display())).unwrap();
        std::fs::write(wt.join("feature.txt"), "feature\n").unwrap();
        git(wt, &["add", "feature.txt"]).unwrap();
        git(wt, &["commit", "-q", "-m", "worker commit"]).unwrap();
        scratch.join("git-wt")
    }

    #[test]
    fn a_worktree_registered_but_missing_can_be_added_again() {
        let (repo, wt) = relocation_repo("missing");
        std::fs::remove_dir_all(&wt).unwrap();
        // The registration is still there; the directory is not.
        add_worktree(&repo, &wt, &head(&repo).unwrap()).unwrap();
        assert!(wt.join("base.txt").exists());
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn has_object_detects_missing_and_present_commits() {
        let (repo, wt) = relocation_repo("has-obj");
        let base_sha = head(&repo).unwrap();
        assert!(has_object(&repo, &base_sha));
        relocate_and_commit(&repo, &wt);
        let foreign_sha = head(&wt).unwrap();
        assert_ne!(foreign_sha, base_sha);
        assert!(!has_object(&repo, &foreign_sha));
        assert!(!has_object(&repo, "-bad"));
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn summarize_changes_reports_files_and_diffstat_without_mutating_index() {
        let (repo, wt) = relocation_repo("diffstat");
        assert_eq!(summarize_changes(&wt, &[]), "0 files changed");
        std::fs::write(wt.join("base.txt"), "base\nmore\n").unwrap();
        std::fs::write(wt.join("added.txt"), "one\ntwo\nthree\n").unwrap();
        let changes = worktree_changes(&wt).unwrap();
        let summary = summarize_changes(&wt, &changes);
        assert!(summary.contains("2 file(s) changed (+4 -0)"), "{summary}");
        assert!(summary.contains("base.txt") && summary.contains("added.txt"), "{summary}");
        assert!(git_dir_path(&wt).ends_with("worktrees/wt"));
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn a_worker_that_repoints_git_loses_nothing() {
        let (repo, wt) = relocation_repo("commit");
        assert_eq!(restore_worktree_git(&repo, &wt).unwrap(), None);
        let foreign = relocate_and_commit(&repo, &wt);
        // The bug: against the moved HEAD there is nothing to collect.
        assert!(worktree_changes(&wt).unwrap().is_empty());
        let found = restore_worktree_git(&repo, &wt).unwrap().expect("relocation is seen");
        assert_eq!(found.foreign, foreign);
        assert_eq!(found.commits, 1);
        let changes = worktree_changes(&wt).unwrap();
        assert_eq!(changes, vec![Change { status: 'A', path: "feature.txt".into() }]);
        // Restored once, then intact.
        assert_eq!(restore_worktree_git(&repo, &wt).unwrap(), None);
        assert!(!repo.join("feature.txt").exists());
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn uncommitted_edits_after_a_relocated_commit_are_kept_too() {
        let (repo, wt) = relocation_repo("extra");
        relocate_and_commit(&repo, &wt);
        std::fs::write(wt.join("base.txt"), "edited\n").unwrap();
        std::fs::write(wt.join("later.txt"), "later\n").unwrap();
        restore_worktree_git(&repo, &wt).unwrap().unwrap();
        let mut paths: Vec<(char, String)> = worktree_changes(&wt).unwrap().into_iter().map(|c| (c.status, c.path)).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec![('A', "feature.txt".into()), ('A', "later.txt".into()), ('M', "base.txt".into())]
        );
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn a_deleted_foreign_git_dir_still_restores() {
        let (repo, wt) = relocation_repo("gone");
        let foreign = relocate_and_commit(&repo, &wt);
        let _ = std::fs::remove_dir_all(foreign.parent().unwrap());
        let found = restore_worktree_git(&repo, &wt).unwrap().unwrap();
        assert_eq!(found.commits, 0);
        assert_eq!(worktree_changes(&wt).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn a_worker_that_runs_git_init_in_worktree_is_restored() {
        let (repo, wt) = relocation_repo("init");
        std::fs::remove_file(wt.join(".git")).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&wt).status().unwrap();
        git(&wt, &["config", "user.name", "Test"]).unwrap();
        git(&wt, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(wt.join("feature.txt"), "init-feature\n").unwrap();
        git(&wt, &["add", "."]).unwrap();
        git(&wt, &["commit", "-q", "-m", "local init"]).unwrap();
        let found = restore_worktree_git(&repo, &wt).unwrap().unwrap();
        assert_eq!(found.foreign, wt.join(".git"));
        assert_eq!(worktree_changes(&wt).unwrap(), vec![Change { status: 'A', path: "feature.txt".into() }]);
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn a_remote_is_added_once_and_a_token_in_the_address_is_refused() {
        let root = std::env::temp_dir().join(format!("tm-git-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&root).status().unwrap();
        git(&root, &["config", "user.name", "Test"]).unwrap();
        git(&root, &["config", "user.email", "test@example.com"]).unwrap();
        git(&root, &["commit", "--allow-empty", "-q", "-m", "start"]).unwrap();
        assert!(!dirty(&root));
        std::fs::write(root.join("note.txt"), "hi").unwrap();
        assert!(dirty(&root));
        ensure_remote(&root, "origin", "https://github.com/ada/shop.git").unwrap();
        ensure_remote(&root, "origin", "https://github.com/ada/shop.git").unwrap();
        let err = ensure_remote(&root, "origin", "https://gitlab.com/ada/shop.git").unwrap_err().to_string();
        assert!(err.contains("already points"), "{err}");
        assert!(!err.contains("secret"));
        assert_eq!(remotes(&root).unwrap(), vec![("origin".into(), "https://github.com/ada/shop.git".into())]);
        assert!(check_remote_url("https://user:secret@github.com/ada/shop.git").is_err());
        assert!(check_remote_url("git@github.com:ada/shop.git").is_ok());
        assert!(check_remote_url("ssh://git@github.com/ada/shop.git").is_ok());
        assert!(check_remote_url("http://github.com/ada/shop.git").is_err());
        let local = root.real_path().unwrap();
        assert!(check_remote_url(&local.display().to_string()).is_ok());
        // Not the shared temp folder itself: an agent's sandbox may have left a `.git` there.
        let plain = root.with_extension("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(check_remote_url(&plain.display().to_string()).is_err());
        let _ = std::fs::remove_dir_all(&plain);
        assert!(check_branch_name("-main").is_err());
        assert!(check_remote_name(".origin").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_runs_and_installs_leave_nothing_a_worker_is_charged_with() {
        let root = std::env::temp_dir().join(format!("tm-git-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&root).status().unwrap();
        git(&root, &["config", "user.name", "Test"]).unwrap();
        git(&root, &["config", "user.email", "test@example.com"]).unwrap();
        git(&root, &["commit", "--allow-empty", "-q", "-m", "start"]).unwrap();
        for (path, body) in [
            ("db/engine.py", "x = 1\n"),
            ("db/__pycache__/engine.cpython-312.pyc", "\0"),
            ("tests/test_engine.py", "def test(): pass\n"),
            (".pytest_cache/v/cache/lastfailed", "{}"),
            (".venv/bin/python", ""),
            ("pkg.egg-info/PKG-INFO", ""),
            ("node_modules/x/index.js", ""),
            (".coverage", ""),
        ] {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        }
        let mut found: Vec<String> = worktree_changes(&root).unwrap().into_iter().map(|c| c.path).collect();
        found.sort();
        assert_eq!(found, vec!["db/engine.py".to_string(), "tests/test_engine.py".to_string()]);
        assert!(is_artifact("a/b/__pycache__/c.pyc") && is_artifact("target/debug/x") && !is_artifact("src/target.rs"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reset_worktree_brings_reused_worktree_to_clean_head_and_drops_prior_unit_files() {
        let root = std::env::temp_dir().join(format!("tm-git-reset-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let wt = root.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&repo).status().unwrap();
        git(&repo, &["config", "user.name", "Test"]).unwrap();
        git(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(repo.join("base.py"), "BASE = 1\n").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-q", "-m", "init"]).unwrap();
        let h1 = head(&repo).unwrap();
        add_worktree(&repo, &wt, &h1).unwrap();

        // Simulate unit 1 editing a tracked file, writing an untracked file, and leaving a derived .flow sqlite.
        std::fs::write(wt.join("base.py"), "BASE = 999\n").unwrap();
        std::fs::write(wt.join("stray_unit1.py"), "X = 1\n").unwrap();
        std::fs::create_dir_all(wt.join(".flow")).unwrap();
        std::fs::write(wt.join(".flow/index.sqlite"), "stale").unwrap();

        // Meanwhile main tree merges unit 1's real file at a newer commit.
        std::fs::write(repo.join("unit1.py"), "U1 = 1\n").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-q", "-m", "unit 1"]).unwrap();

        reset_worktree(&wt, &repo).unwrap();
        assert_eq!(head(&wt).unwrap(), head(&repo).unwrap());
        assert_eq!(std::fs::read_to_string(wt.join("base.py")).unwrap(), "BASE = 1\n");
        assert_eq!(std::fs::read_to_string(wt.join("unit1.py")).unwrap(), "U1 = 1\n");
        assert!(!wt.join("stray_unit1.py").exists());
        assert!(!wt.join(".flow/index.sqlite").exists());
        assert!(worktree_changes(&wt).unwrap().is_empty());
        assert!(reset_worktree(&repo, &repo).is_err());

        let _ = remove_worktree(&repo, &wt);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tb18_sync_worktree_excluding_preserves_owned_files_atomically() {
        let root = std::env::temp_dir().join(format!("tm-git-sync-excl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let wt = root.join("wt");
        std::fs::create_dir_all(repo.join("pkg")).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&repo).status().unwrap();
        git(&repo, &["config", "user.name", "Test"]).unwrap();
        git(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(repo.join("pkg/__init__.py"), "").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["commit", "-q", "-m", "init"]).unwrap();
        let h1 = head(&repo).unwrap();
        add_worktree(&repo, &wt, &h1).unwrap();

        // Active worker owns `pkg/cli.py` and `tests/test_cli.py`, and writes local work.
        std::fs::write(wt.join("pkg/cli.py"), "MY_WIP = 42\n").unwrap();

        // Meanwhile sibling lands `pkg/parser.py`, `pkg/cli.py` (hypothetically), and `.flow/index.sqlite`.
        std::fs::write(repo.join("pkg/parser.py"), "def parse(s): return s\n").unwrap();
        std::fs::write(repo.join("pkg/cli.py"), "SHOULD_NOT_OVERWRITE = 1\n").unwrap();
        std::fs::create_dir_all(repo.join(".flow")).unwrap();
        std::fs::write(repo.join(".flow/index.sqlite"), "binary").unwrap();
        git(&repo, &["add", "pkg/parser.py", "pkg/cli.py", "-f", ".flow/index.sqlite"]).unwrap();
        git(&repo, &["commit", "-q", "-m", "sibling landed"]).unwrap();

        let report = sync_worktree_excluding(&wt, &repo, Some("{pkg/cli.py,tests/test_cli.py}")).unwrap();
        assert_eq!(report.updated, vec!["pkg/parser.py".to_string()]);
        assert_eq!(std::fs::read_to_string(wt.join("pkg/parser.py")).unwrap(), "def parse(s): return s\n");
        assert_eq!(std::fs::read_to_string(wt.join("pkg/cli.py")).unwrap(), "MY_WIP = 42\n");
        assert!(!wt.join(".flow/index.sqlite").exists());

        // Second sync with identical bytes is a no-op (no updated paths, snapshots retained).
        let report2 = sync_worktree_excluding(&wt, &repo, Some("{pkg/cli.py,tests/test_cli.py}")).unwrap();
        assert!(report2.updated.is_empty());
        assert_eq!(report2.snapshots.len(), 1);
        assert_eq!(report2.snapshots[0].path, "pkg/parser.py");
        assert!(report2.snapshots[0].sha256.is_some());

        let _ = remove_worktree(&repo, &wt);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn head_and_dirty_reads_branch_detached_and_dirty_in_one_call() {
        let root = std::env::temp_dir().join(format!("tm-git-hdd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&root).status().unwrap();
        git(&root, &["config", "user.name", "Test"]).unwrap();
        git(&root, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "."]).unwrap();
        git(&root, &["commit", "-q", "-m", "init"]).unwrap();

        assert_eq!(head_and_dirty(&root), Some((Some("main".into()), false, false)));

        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        assert_eq!(head_and_dirty(&root), Some((Some("main".into()), false, true)));

        git(&root, &["add", "."]).unwrap();
        git(&root, &["commit", "-q", "-m", "second"]).unwrap();
        let sha = head(&root).unwrap();
        git(&root, &["checkout", "-q", "--detach", &sha]).unwrap();
        assert_eq!(head_and_dirty(&root), Some((None, true, false)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_env_files_sets_0600_skips_templates_and_symlinks() {
        let root = std::env::temp_dir().join(format!("tm-git-env-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let tree = root.join("tree");
        std::fs::create_dir_all(proj.join("web")).unwrap();
        std::fs::create_dir_all(tree.join("web")).unwrap();

        std::fs::write(proj.join(".env"), "API_KEY=secret123\n").unwrap();
        std::fs::write(proj.join(".env.local"), "DEBUG=1\n").unwrap();
        std::fs::write(proj.join(".env.example"), "API_KEY=placeholder\n").unwrap();
        std::fs::write(proj.join(".env.sample"), "SAMPLE=1\n").unwrap();
        std::fs::write(proj.join("web/.env.development"), "VITE_PORT=3000\n").unwrap();
        // Pre-existing file in tree must not be clobbered.
        std::fs::write(tree.join(".env.local"), "EXISTING=keep\n").unwrap();

        #[cfg(unix)]
        {
            let outside = root.join("outside.txt");
            std::fs::write(&outside, "DO_NOT_EXFILTRATE\n").unwrap();
            std::os::unix::fs::symlink(&outside, proj.join(".env.symlink")).unwrap();
        }

        let copied = copy_env_files(&proj, &tree);
        assert_eq!(copied, 2, "expected .env and web/.env.development to be copied");
        assert_eq!(std::fs::read_to_string(tree.join(".env")).unwrap(), "API_KEY=secret123\n");
        assert_eq!(std::fs::read_to_string(tree.join(".env.local")).unwrap(), "EXISTING=keep\n");
        assert_eq!(std::fs::read_to_string(tree.join("web/.env.development")).unwrap(), "VITE_PORT=3000\n");
        assert!(!tree.join(".env.example").exists());
        assert!(!tree.join(".env.sample").exists());
        assert!(!tree.join(".env.symlink").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tree.join(".env")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "copied .env must have 0600 permissions");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn borrow_node_modules_provisions_deps_and_env_without_symlinking_target() {
        let root = std::env::temp_dir().join(format!("tm-git-cow-borrow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let tree = root.join("tree");
        std::fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
        std::fs::write(proj.join("node_modules/pkg/index.js"), "module.exports = 1;\n").unwrap();
        std::fs::create_dir_all(proj.join("target/debug")).unwrap();
        std::fs::write(proj.join("target/debug/stamp"), "ok").unwrap();
        std::fs::write(proj.join(".env"), "TOKEN=abc\n").unwrap();
        std::fs::create_dir_all(&tree).unwrap();

        borrow_node_modules(&proj, &tree);

        assert!(tree.join("node_modules/pkg/index.js").is_file());
        assert_eq!(std::fs::read_to_string(tree.join(".env")).unwrap(), "TOKEN=abc\n");
        // If `target` exists in `tree`, it MUST be a real CoW directory clone, never a symlink.
        if let Ok(meta) = std::fs::symlink_metadata(tree.join("target")) {
            assert!(!meta.file_type().is_symlink(), "target/ must never be symlinked");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workbench_status_branches_stage_commit_stash_and_hunk_revert_roundtrip() {
        let root = std::env::temp_dir().join(format!("tm-git-workbench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&root).status().unwrap();
        git(&root, &["config", "user.name", "Test"]).unwrap();
        git(&root, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(root.join("app.txt"), "line1\nline2\nline3\n").unwrap();
        git(&root, &["add", "."]).unwrap();
        git(&root, &["commit", "-q", "-m", "init"]).unwrap();

        // Create and switch branch.
        checkout_branch(&root, "feat/wb", true).unwrap();
        let branches = list_branches(&root).unwrap();
        assert!(branches.iter().any(|b| b.name == "feat/wb" && b.current));

        // Modify tracked file and create untracked file.
        std::fs::write(root.join("app.txt"), "line1\nline2-edited\nline3\n").unwrap();
        std::fs::write(root.join("extra.txt"), "hello\n").unwrap();
        let st = detailed_status(&root).unwrap();
        assert_eq!(st.branch.as_deref(), Some("feat/wb"));
        assert_eq!(st.unstaged.len(), 1);
        assert_eq!(st.untracked, vec!["extra.txt".to_string()]);

        // Test hunk revert on working tree.
        let diff = working_diff(&root, false, Some("app.txt")).unwrap();
        assert!(diff.contains("line2-edited"));
        apply_hunk_patch(&root, &diff, true, false).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("app.txt")).unwrap(), "line1\nline2\nline3\n");

        // Re-edit, stash, verify clean, pop stash, stage & commit.
        std::fs::write(root.join("app.txt"), "line1\nline2-v2\nline3\n").unwrap();
        stash_push(&root, Some("wip-edit"), true).unwrap();
        assert_eq!(stash_list(&root).unwrap().len(), 1);
        assert!(detailed_status(&root).unwrap().unstaged.is_empty());
        stash_apply(&root, 0, true).unwrap();
        assert!(stash_list(&root).unwrap().is_empty());

        stage_paths(&root, &["app.txt".into(), "extra.txt".into()], false).unwrap();
        let st2 = detailed_status(&root).unwrap();
        assert_eq!(st2.staged.len(), 2);
        let sha = commit_staged(&root, "workbench commit", false).unwrap();
        assert!(!sha.is_empty());

        // Switch back and delete feature branch.
        checkout_branch(&root, "main", false).unwrap();
        delete_branch(&root, "feat/wb", true).unwrap();
        assert!(!list_branches(&root).unwrap().iter().any(|b| b.name == "feat/wb"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_index_refresh_updates_stat_cache_and_respects_index_lock() {
        let root = std::env::temp_dir().join(format!("tm-git-idx-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&root).status().unwrap();
        git(&root, &["config", "user.name", "Test"]).unwrap();
        git(&root, &["config", "user.email", "test@example.com"]).unwrap();
        std::fs::write(root.join("a.txt"), "hello world\n").unwrap();
        git(&root, &["add", "a.txt"]).unwrap();
        git(&root, &["commit", "-q", "-m", "init"]).unwrap();

        // Touch the tracked file so its mtime/inode stat differs while contents stay identical.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join("a.txt"), "hello world\n").unwrap();

        // When index.lock exists, refresh must abort without touching .git/index.
        let lock = root.join(".git/index.lock");
        std::fs::write(&lock, "").unwrap();
        assert!(!save_index_refresh(&root));
        std::fs::remove_file(&lock).unwrap();

        // With no lock, refresh updates the stat cache cleanly and leaves `diff-files` empty.
        assert!(save_index_refresh(&root));
        let stale = git_readonly(&root, &["diff-files", "--name-only"]).unwrap();
        assert!(stale.trim().is_empty(), "expected clean stat cache after refresh, got {stale:?}");
        assert_eq!(head_and_dirty(&root), Some((Some("main".into()), false, false)));

        let _ = std::fs::remove_dir_all(&root);
    }
}
