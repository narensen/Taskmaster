//! Hidden git checkpoints for rewinding a run turn without polluting branch history (A2).
//!
//! Before each turn starts, Taskmaster captures the checkout (including untracked files)
//! using a temporary `GIT_INDEX_FILE` (`git add -A`, `write-tree`, `commit-tree`) and
//! writes the commit to `refs/taskmaster/checkpoints/<run>/turn/<n>`. Restoring a turn
//! updates the working tree to match that snapshot without making a branch commit, and
//! removing a run prunes all of its hidden refs.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, bail};
use serde::Serialize;

use crate::git;

#[derive(Debug, Clone, Serialize)]
pub struct CheckpointInfo {
    pub turn: usize,
    pub commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    pub has_turn_diff: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnDiffRange {
    Available {
        before: String,
        after: String,
        source: &'static str,
    },
    Unavailable {
        reason: String,
    },
}

pub fn turn_ref(run: &str, turn: usize) -> String {
    format!("refs/taskmaster/checkpoints/{run}/turn/{turn}")
}

pub fn after_ref(run: &str, turn: usize) -> String {
    format!("refs/taskmaster/checkpoints/{run}/after/{turn}")
}

pub fn branch_ref(run: &str, turn: usize) -> String {
    format!("refs/taskmaster/checkpoints/{run}/branch/{turn}")
}

pub fn branch_after_ref(run: &str, turn: usize) -> String {
    format!("refs/taskmaster/checkpoints/{run}/branch-after/{turn}")
}

fn ref_prefix(run: &str) -> String {
    format!("refs/taskmaster/checkpoints/{run}/")
}

fn git_with_env(repo: &Path, args: &[&str], envs: &[(&str, &str)]) -> anyhow::Result<String> {
    let out = git::run_git_timeout(repo, args, envs, git::TIMEOUT_DEFAULT)?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            git::tail_output(&out.stdout, &out.stderr, 2048)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_bytes_with_env(repo: &Path, args: &[&str], envs: &[(&str, &str)]) -> anyhow::Result<Vec<u8>> {
    let out = git::run_git_timeout(repo, args, envs, git::TIMEOUT_DEFAULT)?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            git::tail_output(&out.stdout, &out.stderr, 2048)
        );
    }
    Ok(out.stdout)
}

/// True when a checkpoint ref already exists for `(run, turn)`.
pub fn exists(repo: &Path, run: &str, turn: usize) -> bool {
    if !git::in_repo(repo) {
        return false;
    }
    git::git(repo, &["rev-parse", "--verify", "--quiet", &turn_ref(run, turn)]).is_ok()
}

/// True when a branch checkpoint ref already exists for `(run, turn)`.
pub fn branch_exists(repo: &Path, run: &str, turn: usize) -> bool {
    if !git::in_repo(repo) {
        return false;
    }
    git::git(repo, &["rev-parse", "--verify", "--quiet", &branch_ref(run, turn)]).is_ok()
}

/// Async wrapper: git subprocesses run on the blocking pool, never on a Tokio worker.
pub async fn capture_async(repo: &Path, run: &str, turn: usize) -> Option<String> {
    let (repo, run) = (repo.to_path_buf(), run.to_string());
    tokio::task::spawn_blocking(move || capture(&repo, &run, turn).ok().flatten())
        .await
        .ok()
        .flatten()
}

pub async fn capture_after_async(repo: &Path, run: &str, turn: usize) -> Option<String> {
    let (repo, run) = (repo.to_path_buf(), run.to_string());
    tokio::task::spawn_blocking(move || capture_after(&repo, &run, turn).ok().flatten())
        .await
        .ok()
        .flatten()
}

pub async fn capture_branch_async(repo: &Path, run: &str, turn: usize, branch: &str) -> Option<String> {
    let (repo, run, branch) = (repo.to_path_buf(), run.to_string(), branch.to_string());
    tokio::task::spawn_blocking(move || capture_branch(&repo, &run, turn, &branch).ok().flatten())
        .await
        .ok()
        .flatten()
}

pub async fn capture_branch_after_async(repo: &Path, run: &str, turn: usize, branch: &str) -> Option<String> {
    let (repo, run, branch) = (repo.to_path_buf(), run.to_string(), branch.to_string());
    tokio::task::spawn_blocking(move || capture_branch_after(&repo, &run, turn, &branch).ok().flatten())
        .await
        .ok()
        .flatten()
}

pub async fn restore_async(repo: &Path, run: &str, turn: usize) -> anyhow::Result<String> {
    let (repo, run) = (repo.to_path_buf(), run.to_string());
    tokio::task::spawn_blocking(move || restore(&repo, &run, turn))
        .await
        .map_err(|e| anyhow::anyhow!("checkpoint restore interrupted: {e}"))?
}

pub async fn restore_branch_async(repo: &Path, run: &str, turn: usize, branch: &str) -> anyhow::Result<bool> {
    let (repo, run, branch) = (repo.to_path_buf(), run.to_string(), branch.to_string());
    tokio::task::spawn_blocking(move || restore_branch(&repo, &run, turn, &branch))
        .await
        .map_err(|e| anyhow::anyhow!("checkpoint restore interrupted: {e}"))?
}

pub async fn list_async(repo: &Path, run: &str) -> Vec<CheckpointInfo> {
    let (repo, run) = (repo.to_path_buf(), run.to_string());
    tokio::task::spawn_blocking(move || list(&repo, &run))
        .await
        .unwrap_or_default()
}

/// Capture the checkout (tracked + untracked non-ignored files) into a hidden checkpoint ref
/// using a temporary `GIT_INDEX_FILE`. Never writes a commit onto the user's branch.
pub fn capture(repo: &Path, run: &str, turn: usize) -> anyhow::Result<Option<String>> {
    capture_into_ref(repo, run, turn, &turn_ref(run, turn), "before")
}

/// Capture the checkout state right after `turn` completes so turn-scoped diffs can isolate
/// only edits attributable to `turn`.
pub fn capture_after(repo: &Path, run: &str, turn: usize) -> anyhow::Result<Option<String>> {
    capture_into_ref(repo, run, turn, &after_ref(run, turn), "after")
}

/// Untracked regular files larger than 50 MiB are omitted from checkpoints and never removed on restore.
pub const MAX_UNTRACKED_BYTES: u64 = 50 * 1024 * 1024;

struct TmpIndexGuard(std::path::PathBuf);

impl Drop for TmpIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

fn capture_into_ref(
    repo: &Path,
    run: &str,
    turn: usize,
    ref_name: &str,
    stage: &str,
) -> anyhow::Result<Option<String>> {
    let Some(top) = git::repo_root(repo) else {
        return Ok(None);
    };
    let repo = top.as_path();
    let _ = git::ensure_exclude(repo);
    let rand = crate::secret::random_hex(4).unwrap_or_else(|_| "0".into());
    let real_index = git::git_path(repo, "index");
    let idx_dir = real_index
        .as_deref()
        .and_then(|p| p.parent())
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let tmp_idx = idx_dir.join(format!(
        "tm-ckpt-{}-{}-{}-{stage}-{rand}.idx",
        std::process::id(),
        run.replace('/', "_"),
        turn
    ));
    let _ = std::fs::remove_file(&tmp_idx);
    let _guard = TmpIndexGuard(tmp_idx.clone());

    // Seed from the real index so git's stat cache makes capture O(changed files).
    if let Some(ref real) = real_index
        && real.is_file()
    {
        // The copy keeps the age of the original. Git looks again at a file that changed in the second its index was
        // written, and with a younger index it would take such a file for unchanged.
        let age = std::fs::metadata(real).and_then(|m| m.modified());
        let _ = std::fs::copy(real, &tmp_idx);
        if let (Ok(age), Ok(copy)) = (age, std::fs::File::options().write(true).open(&tmp_idx)) {
            let _ = copy.set_modified(age);
        }
    }

    let idx_str = tmp_idx.to_string_lossy().into_owned();
    let idx_env = [("GIT_INDEX_FILE", idx_str.as_str())];

    // Stage tracked edits and resolve any unmerged entries in the temp index.
    git_with_env(
        repo,
        &["-c", "core.fsmonitor=false", "-c", "splitIndex.sharedIndexExpire=never", "add", "-u"],
        &idx_env,
    )?;

    // Stage untracked non-ignored files, skipping regular files larger than 50 MiB.
    let untracked_raw = git_bytes_with_env(
        repo,
        &["-c", "core.fsmonitor=false", "ls-files", "--others", "--exclude-standard", "-z"],
        &[],
    )?;
    let mut small_untracked = Vec::new();
    for entry in untracked_raw.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        #[cfg(unix)]
        let rel_path = {
            use std::os::unix::ffi::OsStrExt;
            Path::new(std::ffi::OsStr::from_bytes(entry))
        };
        #[cfg(not(unix))]
        let rel_path_owned = std::path::PathBuf::from(String::from_utf8_lossy(entry).into_owned());
        #[cfg(not(unix))]
        let rel_path = rel_path_owned.as_path();

        let full = repo.join(rel_path);
        if let Ok(meta) = std::fs::symlink_metadata(&full)
            && meta.file_type().is_file()
            && meta.len() > MAX_UNTRACKED_BYTES
        {
            continue;
        }
        small_untracked.extend_from_slice(entry);
        small_untracked.push(0);
    }
    if !small_untracked.is_empty() {
        let out = git::run_git_with_stdin(
            repo,
            &[
                "-c",
                "core.fsmonitor=false",
                "-c",
                "splitIndex.sharedIndexExpire=never",
                "add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &idx_env,
            Some(&small_untracked),
            git::TIMEOUT_DEFAULT,
        )?;
        if !out.status.success() {
            bail!("git add untracked failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
        }
    }

    let tree = git_with_env(
        repo,
        &["-c", "core.fsmonitor=false", "-c", "splitIndex.sharedIndexExpire=never", "write-tree"],
        &idx_env,
    )?
    .trim()
    .to_string();

    let branch_line = match git::current_branch(repo) {
        Some(b) => format!("Branch: {b}"),
        None => "Branch: (detached)".to_string(),
    };
    let msg = format!("taskmaster checkpoint {run} turn {turn} ({stage})\n\n{branch_line}");
    let mut args = vec!["commit-tree", &tree];
    let head_sha = git::head(repo).ok();
    if let Some(ref parent) = head_sha {
        args.push("-p");
        args.push(parent);
    }
    args.push("-m");
    args.push(&msg);

    // Supply fallback identity solely for the hidden checkpoint commit so capture works
    // even if global git user.name/email isn't configured in a test/temp repo.
    let commit = git_with_env(
        repo,
        &args,
        &[
            ("GIT_AUTHOR_NAME", "Taskmaster Checkpoint"),
            ("GIT_AUTHOR_EMAIL", "checkpoint@taskmaster.local"),
            ("GIT_COMMITTER_NAME", "Taskmaster Checkpoint"),
            ("GIT_COMMITTER_EMAIL", "checkpoint@taskmaster.local"),
        ],
    )?
    .trim()
    .to_string();

    git::git(repo, &["update-ref", ref_name, &commit])?;
    Ok(Some(commit))
}

/// Branch recorded in a checkpoint commit's message, if present (None for older checkpoints).
pub fn checkpoint_branch(repo: &Path, commit: &str) -> Option<String> {
    let body = git::git_readonly(repo, &["log", "-1", "--format=%B", commit]).ok()?;
    body.lines()
        .find_map(|line| line.strip_prefix("Branch: "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Also record a run branch's commit SHA before `turn` so branched runs restore cleanly.
pub fn capture_branch(repo: &Path, run: &str, turn: usize, branch: &str) -> anyhow::Result<Option<String>> {
    capture_branch_into_ref(repo, &branch_ref(run, turn), branch)
}

/// Record a run branch's commit SHA right after `turn` completes, before delivery/merge.
pub fn capture_branch_after(repo: &Path, run: &str, turn: usize, branch: &str) -> anyhow::Result<Option<String>> {
    capture_branch_into_ref(repo, &branch_after_ref(run, turn), branch)
}

fn capture_branch_into_ref(repo: &Path, ref_name: &str, branch: &str) -> anyhow::Result<Option<String>> {
    if !git::in_repo(repo) {
        return Ok(None);
    }
    let full = format!("refs/heads/{branch}");
    let Ok(sha) = git::git(repo, &["rev-parse", "--verify", "--quiet", &full]) else {
        return Ok(None);
    };
    let sha = sha.trim().to_string();
    if sha.is_empty() {
        return Ok(None);
    }
    git::git(repo, &["update-ref", ref_name, &sha])?;
    Ok(Some(sha))
}

fn rev_verify(repo: &Path, r: &str) -> Option<String> {
    git::git(repo, &["rev-parse", "--verify", "--quiet", r])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> bool {
    if ancestor == descendant {
        return true;
    }
    git::run_git_timeout(
        repo,
        &["merge-base", "--is-ancestor", ancestor, descendant],
        &[("GIT_OPTIONAL_LOCKS", "0")],
        git::TIMEOUT_DEFAULT,
    )
    .is_ok_and(|o| o.status.success())
}

/// Resolve the exact before/after commit pair for a turn-scoped diff.
/// Never falls back to the whole-run diff when checkpoints are missing or history diverged.
pub fn turn_range(repo: &Path, run: &str, turn: usize) -> TurnDiffRange {
    if !git::in_repo(repo) {
        return TurnDiffRange::Unavailable {
            reason: "This project is not a git repository, so turn-scoped diffs are unavailable.".into(),
        };
    }

    // Prefer branch before/after commits when both were recorded for this turn (isolated from
    // unrelated files in the user's working tree).
    let b_before = rev_verify(repo, &branch_ref(run, turn));
    let b_after = rev_verify(repo, &branch_after_ref(run, turn));
    if let (Some(before), Some(after)) = (b_before, b_after) {
        if !is_ancestor(repo, &before, &after) {
            return TurnDiffRange::Unavailable {
                reason: format!(
                    "Turn {turn} branch history diverged between checkpoints, so edits cannot be reliably attributed to this turn alone."
                ),
            };
        }
        return TurnDiffRange::Available {
            before,
            after,
            source: "branch",
        };
    }

    // Otherwise use working-tree checkpoints captured immediately before and after the turn.
    let t_before = rev_verify(repo, &turn_ref(run, turn));
    let t_after = rev_verify(repo, &after_ref(run, turn));
    match (t_before, t_after) {
        (Some(before), Some(after)) => {
            // Verify the underlying HEAD did not diverge/rebase out from under this turn.
            let before_head = rev_verify(repo, &format!("{before}^1"));
            let after_head = rev_verify(repo, &format!("{after}^1"));
            if let (Some(bh), Some(ah)) = (before_head, after_head)
                && !is_ancestor(repo, &bh, &ah)
            {
                return TurnDiffRange::Unavailable {
                    reason: format!(
                        "Branch history changed or was rewritten during turn {turn}, so edits cannot be safely attributed to this turn alone."
                    ),
                };
            }
            TurnDiffRange::Available {
                before,
                after,
                source: "checkpoint",
            }
        }
        (Some(_), None) => TurnDiffRange::Unavailable {
            reason: format!(
                "Turn {turn} has a start checkpoint but no completion checkpoint yet (the turn may still be running or finished before turn diffs were recorded)."
            ),
        },
        (None, Some(_)) => TurnDiffRange::Unavailable {
            reason: format!(
                "Turn {turn} is missing its starting checkpoint, so its edits cannot be isolated from earlier changes."
            ),
        },
        (None, None) => TurnDiffRange::Unavailable {
            reason: format!(
                "No before/after checkpoints were recorded for turn {turn}. Whole-run diff is available separately."
            ),
        },
    }
}

/// Restore the working tree of `repo` to match `refs/taskmaster/checkpoints/<run>/turn/<turn>`.
/// Removes non-ignored files created after the checkpoint and restores modified/deleted files,
/// while leaving `HEAD` and branch commits untouched.
pub fn restore(repo: &Path, run: &str, turn: usize) -> anyhow::Result<String> {
    let Some(top) = git::repo_root(repo) else {
        bail!("project is not a git repository");
    };
    let repo = top.as_path();
    let r = turn_ref(run, turn);
    let commit = git::git(repo, &["rev-parse", "--verify", "--quiet", &r])
        .with_context(|| format!("no checkpoint saved for turn {turn}"))?
        .trim()
        .to_string();

    // 1. Collect files present in the checkpoint tree.
    let ckpt_bytes = git::git_bytes(repo, &["ls-tree", "-r", "--name-only", "-z", &commit])?;
    let ckpt_files: HashSet<String> = ckpt_bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();

    // 2. Collect current tracked and untracked (non-ignored) files in the checkout.
    let tracked_bytes = git::git_bytes(repo, &["ls-files", "--cached", "-z"])?;
    for raw in tracked_bytes.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let rel = String::from_utf8_lossy(raw);
        if rel == ".git" || rel.starts_with(".git/") || rel == ".taskmaster" || rel.starts_with(".taskmaster/") {
            continue;
        }
        if !ckpt_files.contains(rel.as_ref()) {
            let full = repo.join(rel.as_ref());
            if full.is_file() || full.is_symlink() {
                let _ = std::fs::remove_file(&full);
                prune_empty_parents(repo, full.parent());
            }
        }
    }
    let untracked_bytes = git::git_bytes(repo, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for raw in untracked_bytes.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let rel = String::from_utf8_lossy(raw);
        if rel == ".git" || rel.starts_with(".git/") || rel == ".taskmaster" || rel.starts_with(".taskmaster/") {
            continue;
        }
        if !ckpt_files.contains(rel.as_ref()) {
            let full = repo.join(rel.as_ref());
            if let Ok(meta) = std::fs::symlink_metadata(&full) {
                if meta.file_type().is_file() && meta.len() > MAX_UNTRACKED_BYTES {
                    continue;
                }
                if meta.file_type().is_file() || meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(&full);
                    prune_empty_parents(repo, full.parent());
                }
            }
        }
    }

    // 3. Extract all files from the checkpoint tree into the working tree using a temp index,
    //    so the real git index stays aligned with HEAD.
    if !ckpt_files.is_empty() {
        let rand = crate::secret::random_hex(4).unwrap_or_else(|_| "0".into());
        let tmp_idx = std::env::temp_dir().join(format!(
            "tm-restore-{}-{}-{}-{rand}.idx",
            std::process::id(),
            run.replace('/', "_"),
            turn
        ));
        let _ = std::fs::remove_file(&tmp_idx);
        let idx_str = tmp_idx.to_string_lossy().into_owned();
        let idx_env = [("GIT_INDEX_FILE", idx_str.as_str())];
        let res = (|| -> anyhow::Result<()> {
            git_with_env(repo, &["read-tree", &commit], &idx_env)?;
            git_bytes_with_env(repo, &["checkout-index", "-a", "-f"], &idx_env)?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&tmp_idx);
        res?;
    }

    Ok(commit)
}

/// Restore a run's branch ref to its checkpoint before `turn`, if one was captured.
pub fn restore_branch(repo: &Path, run: &str, turn: usize, branch: &str) -> anyhow::Result<bool> {
    if !git::in_repo(repo) {
        return Ok(false);
    }
    let r = branch_ref(run, turn);
    let Ok(sha) = git::git(repo, &["rev-parse", "--verify", "--quiet", &r]) else {
        return Ok(false);
    };
    let sha = sha.trim();
    if sha.is_empty() {
        return Ok(false);
    }
    let full = format!("refs/heads/{branch}");
    git::git(repo, &["update-ref", &full, sha])?;
    Ok(true)
}

fn prune_empty_parents(root: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) {
            break;
        }
        let is_empty = std::fs::read_dir(d).ok().and_then(|mut it| it.next()).is_none();
        if !is_empty {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// List all turn checkpoints currently saved for `run`, sorted by turn ascending.
/// Parses all refs under `refs/taskmaster/checkpoints/<run>/` in a single `git for-each-ref` call.
pub fn list(repo: &Path, run: &str) -> Vec<CheckpointInfo> {
    if !git::in_repo(repo) {
        return Vec::new();
    }
    let prefix = ref_prefix(run);
    let Ok(out) = git::git(
        repo,
        &["for-each-ref", "--format=%(refname)\t%(objectname)\t%(parent)", &prefix],
    ) else {
        return Vec::new();
    };
    let mut turn_before: std::collections::BTreeMap<usize, (String, Option<String>)> =
        std::collections::BTreeMap::new();
    let mut turn_after: std::collections::HashMap<usize, (String, Option<String>)> =
        std::collections::HashMap::new();
    let mut branch_before: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    let mut branch_after: std::collections::HashMap<usize, String> = std::collections::HashMap::new();

    for line in out.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(refname) = parts.next() else { continue };
        let Some(sha) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let first_parent = parts
            .next()
            .and_then(|p| p.split_whitespace().next())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let Some(rest) = refname.strip_prefix(&prefix) else { continue };
        let Some((kind, num_str)) = rest.split_once('/') else { continue };
        let Ok(turn) = num_str.parse::<usize>() else { continue };
        match kind {
            "turn" => {
                turn_before.insert(turn, (sha.to_string(), first_parent));
            }
            "after" => {
                turn_after.insert(turn, (sha.to_string(), first_parent));
            }
            "branch" => {
                branch_before.insert(turn, sha.to_string());
            }
            "branch-after" => {
                branch_after.insert(turn, sha.to_string());
            }
            _ => {}
        }
    }

    turn_before
        .into_iter()
        .map(|(turn, (commit, before_head))| {
            let after = turn_after
                .get(&turn)
                .map(|(c, _)| c.clone())
                .or_else(|| branch_after.get(&turn).cloned());
            let has_turn_diff = if let (Some(bb), Some(ba)) =
                (branch_before.get(&turn), branch_after.get(&turn))
            {
                bb == ba || is_ancestor(repo, bb, ba)
            } else if let Some((_, after_head)) = turn_after.get(&turn) {
                match (before_head.as_deref(), after_head.as_deref()) {
                    (Some(bh), Some(ah)) => bh == ah || is_ancestor(repo, bh, ah),
                    _ => true,
                }
            } else {
                false
            };
            CheckpointInfo {
                turn,
                commit,
                after,
                has_turn_diff,
            }
        })
        .collect()
}

/// Delete checkpoint refs for `run` whose turn number is `>= from_turn`.
pub fn prune_from(repo: &Path, run: &str, from_turn: usize) {
    if !git::in_repo(repo) {
        return;
    }
    let prefix = ref_prefix(run);
    let Ok(out) = git::git(repo, &["for-each-ref", "--format=%(refname)", &prefix]) else {
        return;
    };
    for r in out.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let turn_num = r
            .rsplit('/')
            .next()
            .and_then(|s| s.parse::<usize>().ok());
        if let Some(n) = turn_num
            && n >= from_turn
        {
            let _ = git::git(repo, &["update-ref", "-d", r]);
        }
    }
}

/// Give `to` the checkpoints `from` has up to `turns`. Refs only; the commits are shared.
pub fn copy_run(repo: &Path, from: &str, to: &str, turns: usize) -> anyhow::Result<()> {
    for turn in 1..=turns {
        for name in [turn_ref, after_ref] {
            if let Ok(commit) = git::git_readonly(repo, &["rev-parse", "--verify", "--quiet", &name(from, turn)]) {
                git::git(repo, &["update-ref", &name(to, turn), commit.trim()])?;
            }
        }
    }
    Ok(())
}

/// Delete all hidden checkpoint refs belonging to `run` (called when a run is removed).
pub fn prune_run(repo: &Path, run: &str) {
    if !git::in_repo(repo) {
        return;
    }
    let prefix = ref_prefix(run);
    let Ok(out) = git::git(repo, &["for-each-ref", "--format=%(refname)", &prefix]) else {
        return;
    };
    for r in out.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let _ = git::git(repo, &["update-ref", "-d", r]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-ckpt-test-{name}-{}-{}",
            std::process::id(),
            crate::secret::random_hex(3).unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        git::git(&dir, &["init", "-q"]).unwrap();
        git::git(&dir, &["config", "user.name", "Tester"]).unwrap();
        git::git(&dir, &["config", "user.email", "t@example.com"]).unwrap();
        std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
        git::git(&dir, &["add", "a.txt"]).unwrap();
        git::git(&dir, &["commit", "-q", "-m", "init"]).unwrap();
        dir
    }

    #[test]
    fn captures_untracked_files_restores_cleanly_and_prunes() {
        let repo = temp_repo("roundtrip");
        let head_before = git::head(&repo).unwrap();
        // Add an untracked file before turn 2.
        std::fs::write(repo.join("untracked.txt"), "keep-me\n").unwrap();
        let c2 = capture(&repo, "r1", 2).unwrap().expect("checkpoint created");
        assert!(!c2.is_empty());
        // Branch HEAD must not move!
        assert_eq!(git::head(&repo).unwrap(), head_before);

        // Turn 2 mutates a.txt, deletes untracked.txt, and adds extra.txt.
        std::fs::write(repo.join("a.txt"), "v2-bad\n").unwrap();
        std::fs::remove_file(repo.join("untracked.txt")).unwrap();
        std::fs::write(repo.join("extra.txt"), "remove-me\n").unwrap();

        restore(&repo, "r1", 2).unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "v1\n");
        assert_eq!(std::fs::read_to_string(repo.join("untracked.txt")).unwrap(), "keep-me\n");
        assert!(!repo.join("extra.txt").exists(), "post-checkpoint file should be removed");
        assert_eq!(git::head(&repo).unwrap(), head_before);

        assert_eq!(list(&repo, "r1").len(), 1);
        prune_run(&repo, "r1");
        assert!(list(&repo, "r1").is_empty());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn turn_range_isolates_turn_edits_and_rejects_missing_or_diverged_checkpoints() {
        let repo = temp_repo("turn-range");

        // Turn 1 writes turn1.txt and commits.
        capture(&repo, "r2", 1).unwrap();
        std::fs::write(repo.join("turn1.txt"), "from turn 1\n").unwrap();
        git::git(&repo, &["add", "turn1.txt"]).unwrap();
        git::git(&repo, &["commit", "-q", "-m", "turn 1"]).unwrap();
        capture_after(&repo, "r2", 1).unwrap();

        // Unrelated commit happens on branch between turn 1 and turn 2.
        std::fs::write(repo.join("unrelated.txt"), "outside update\n").unwrap();
        git::git(&repo, &["add", "unrelated.txt"]).unwrap();
        git::git(&repo, &["commit", "-q", "-m", "unrelated"]).unwrap();

        // Turn 2 writes turn2.txt only.
        capture(&repo, "r2", 2).unwrap();
        std::fs::write(repo.join("turn2.txt"), "from turn 2\n").unwrap();
        git::git(&repo, &["add", "turn2.txt"]).unwrap();
        git::git(&repo, &["commit", "-q", "-m", "turn 2"]).unwrap();
        capture_after(&repo, "r2", 2).unwrap();

        let range2 = turn_range(&repo, "r2", 2);
        let TurnDiffRange::Available { before, after, .. } = range2 else {
            panic!("expected available turn 2 range, got {range2:?}");
        };
        let diff2 = git::project_diff(&repo, &["--no-color", &before, &after], &[]).unwrap();
        assert!(diff2.contains("turn2.txt"), "turn 2 diff should contain turn2.txt: {diff2}");
        assert!(!diff2.contains("turn1.txt"), "turn 2 diff must NOT contain turn 1 edits: {diff2}");
        assert!(!diff2.contains("unrelated.txt"), "turn 2 diff must NOT contain unrelated branch updates: {diff2}");

        // Missing turn 3 checkpoint returns Unavailable instead of falling back.
        assert!(matches!(turn_range(&repo, "r2", 3), TurnDiffRange::Unavailable { .. }));

        // Diverged branch history during turn 4 returns Unavailable instead of guessing.
        capture(&repo, "r2", 4).unwrap();
        git::git(&repo, &["reset", "--hard", "HEAD~2"]).unwrap();
        std::fs::write(repo.join("diverged.txt"), "rewritten\n").unwrap();
        git::git(&repo, &["add", "diverged.txt"]).unwrap();
        git::git(&repo, &["commit", "-q", "-m", "diverged"]).unwrap();
        capture_after(&repo, "r2", 4).unwrap();
        assert!(matches!(turn_range(&repo, "r2", 4), TurnDiffRange::Unavailable { .. }));

        prune_run(&repo, "r2");
        let _ = std::fs::remove_dir_all(&repo);
    }
}
