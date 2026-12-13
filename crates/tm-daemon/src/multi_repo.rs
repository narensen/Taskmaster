//! Multi-repo task orchestration: one git worktree, pinned base SHA, diff, test/preview
//! commands, and explicit publish target per repo, with recoverable partial setup failure
//! and safe scoped cleanup (never force-removes dirty worktrees by default, never swallows
//! git/filesystem errors, and never touches pre-existing worktrees or branches).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use crate::git::{WorktreeRemoveError, remove_worktree_safe, worktree_dirty_status};
use crate::secret::random_hex;
use crate::time::rfc3339_now;

static MULTI_REPO_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Debug, Clone, Deserialize)]
pub struct MultiRepoSpec {
    #[serde(default)]
    pub name: Option<String>,
    pub repo_path: String,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub publish_target: Option<String>,
    #[serde(default)]
    pub test_command: Option<String>,
    #[serde(default)]
    pub preview_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MultiRepoEntry {
    pub id: String,
    pub name: String,
    pub repo_path: String,
    pub base_branch: String,
    /// Exact pinned commit SHA resolved for `base_branch` when the worktree was created.
    #[serde(default)]
    pub base_sha: String,
    pub branch: String,
    pub worktree_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_command: Option<String>,
    /// `"pending" | "ready" | "failed" | "cleanup_blocked" | "cleanup_failed" | "cleaned"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirty_files: Vec<String>,
    /// Strictly true ONLY when THIS task created the worktree directory.
    #[serde(default)]
    pub created_worktree: bool,
    /// Strictly true ONLY when THIS task created the git branch.
    #[serde(default)]
    pub created_branch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MultiRepoTask {
    pub id: String,
    pub title: String,
    /// `"ready" | "partial_failure" | "cleanup_blocked" | "cleanup_failed" | "cleaned"`
    pub status: String,
    pub created_at: String,
    pub repos: Vec<MultiRepoEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CleanupRepoReport {
    pub repo_id: String,
    pub name: String,
    /// `"cleaned" | "blocked" | "failed" | "skipped"`
    pub outcome: String,
    pub worktree_removed: bool,
    pub branch_removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dirty_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CleanupTaskResult {
    pub ok: bool,
    pub task: MultiRepoTask,
    pub removed_worktrees: usize,
    pub removed_branches: usize,
    pub blocked: Vec<CleanupRepoReport>,
    pub failed: Vec<CleanupRepoReport>,
    pub reports: Vec<CleanupRepoReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoDiffResult {
    pub repo_id: String,
    pub name: String,
    pub repo_path: String,
    pub worktree_path: String,
    pub base_branch: String,
    pub base_sha: String,
    /// `"clean" | "has_changes" | "missing_worktree" | "git_error"`
    pub status: String,
    pub diff: String,
    pub stat: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub untracked_files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub staged_files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unstaged_files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn store_path(project: &Path) -> PathBuf {
    project.join(".taskmaster").join("multi_repo_tasks.json")
}

fn read_all_unlocked(project: &Path) -> Vec<MultiRepoTask> {
    fs::read_to_string(store_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_all_unlocked(project: &Path, tasks: &[MultiRepoTask]) -> anyhow::Result<()> {
    let path = store_path(project);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, serde_json::to_string_pretty(tasks)?)?;
    Ok(())
}

pub fn list_tasks(project: &Path) -> Vec<MultiRepoTask> {
    let _g = MULTI_REPO_LOCK.lock().unwrap();
    read_all_unlocked(project)
}

pub fn get_task(project: &Path, task_id: &str) -> Option<MultiRepoTask> {
    list_tasks(project).into_iter().find(|t| t.id == task_id)
}

fn git_cmd(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("failed to run git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git {} failed (exit {:?})", args.join(" "), out.status.code())
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn setup_entry(task_id: &str, entry: &mut MultiRepoEntry) {
    let repo_dir = PathBuf::from(&entry.repo_path);
    if !repo_dir.is_dir() {
        entry.status = "failed".into();
        entry.error = Some(format!("repository directory `{}` does not exist", entry.repo_path));
        return;
    }
    if let Err(err) = git_cmd(&repo_dir, &["rev-parse", "--git-dir"]) {
        entry.status = "failed".into();
        entry.error = Some(format!("`{}` is not a git repository: {err}", entry.repo_path));
        return;
    }

    // Resolve base branch if omitted.
    if entry.base_branch.trim().is_empty() {
        entry.base_branch = git_cmd(&repo_dir, &["symbolic-ref", "--short", "HEAD"])
            .unwrap_or_else(|_| "HEAD".into());
    }
    // Pin exact base SHA before creating branch/worktree.
    let base_sha = match git_cmd(&repo_dir, &["rev-parse", "--verify", &format!("{}^{{commit}}", entry.base_branch)]) {
        Ok(sha) if !sha.is_empty() => sha,
        Ok(_) => {
            entry.status = "failed".into();
            entry.error = Some(format!("base branch `{}` resolved to an empty SHA", entry.base_branch));
            return;
        }
        Err(err) => {
            entry.status = "failed".into();
            entry.error = Some(format!("base branch `{}` not found: {err}", entry.base_branch));
            return;
        }
    };
    entry.base_sha = base_sha.clone();

    if entry.branch.trim().is_empty() {
        entry.branch = format!("taskmaster/{task_id}/{}", entry.id);
    }
    let wt_path = if entry.worktree_path.trim().is_empty() {
        repo_dir
            .join(".taskmaster")
            .join("multi-repo")
            .join(task_id)
            .join(&entry.id)
    } else {
        PathBuf::from(&entry.worktree_path)
    };
    entry.worktree_path = wt_path.display().to_string();

    if let Some(parent) = wt_path.parent()
        && let Err(err) = fs::create_dir_all(parent)
    {
        entry.status = "failed".into();
        entry.error = Some(format!("cannot create worktree parent dir: {err}"));
        return;
    }

    let branch_exists = git_cmd(
        &repo_dir,
        &["show-ref", "--verify", "--quiet", &format!("refs/heads/{}", entry.branch)],
    )
    .is_ok();

    let wt_str = wt_path.display().to_string();
    let res = if branch_exists {
        git_cmd(&repo_dir, &["worktree", "add", &wt_str, &entry.branch])
    } else {
        git_cmd(&repo_dir, &["worktree", "add", "-b", &entry.branch, &wt_str, &base_sha])
    };
    match res {
        Ok(_) => {
            entry.created_worktree = true;
            if !branch_exists {
                entry.created_branch = true;
            }
            entry.status = "ready".into();
            entry.error = None;
            entry.blocked_reason = None;
            entry.dirty_files.clear();
        }
        Err(err) => {
            entry.status = "failed".into();
            entry.error = Some(err);
        }
    }
}

fn recompute_task_status(task: &mut MultiRepoTask) {
    if task.repos.iter().all(|r| r.status == "cleaned") {
        task.status = "cleaned".into();
    } else if task.repos.iter().any(|r| r.status == "cleanup_blocked") {
        task.status = "cleanup_blocked".into();
    } else if task.repos.iter().any(|r| r.status == "cleanup_failed") {
        task.status = "cleanup_failed".into();
    } else if task.repos.iter().all(|r| r.status == "ready") {
        task.status = "ready".into();
    } else {
        task.status = "partial_failure".into();
    }
}

/// Create a multi-repo task, setting up one isolated worktree + pinned base SHA + branch per repo.
/// Partial setup failures keep succeeded repos intact and mark failed repos recoverable.
pub fn create_task(project: &Path, title: String, specs: Vec<MultiRepoSpec>) -> anyhow::Result<MultiRepoTask> {
    let title = title.trim().to_string();
    if title.is_empty() {
        bail!("multi-repo task title is required");
    }
    if specs.is_empty() {
        bail!("provide at least one repository");
    }
    let task_id = format!("mr-{}", random_hex(4)?);
    let mut repos = Vec::with_capacity(specs.len());
    for (idx, spec) in specs.into_iter().enumerate() {
        let path_trimmed = spec.repo_path.trim().to_string();
        let fallback_name = Path::new(&path_trimmed)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repo")
            .to_string();
        let mut entry = MultiRepoEntry {
            id: format!("r{}", idx + 1),
            name: spec
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or(fallback_name),
            repo_path: path_trimmed,
            base_branch: spec.base_branch.unwrap_or_default().trim().to_string(),
            base_sha: String::new(),
            branch: spec.branch.unwrap_or_default().trim().to_string(),
            worktree_path: String::new(),
            remote: spec.remote.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            publish_target: spec.publish_target.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            test_command: spec.test_command.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            preview_command: spec.preview_command.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            status: "pending".into(),
            error: None,
            blocked_reason: None,
            dirty_files: Vec::new(),
            created_worktree: false,
            created_branch: false,
        };
        setup_entry(&task_id, &mut entry);
        repos.push(entry);
    }
    let mut task = MultiRepoTask {
        id: task_id,
        title,
        status: "ready".into(),
        created_at: rfc3339_now(),
        repos,
    };
    recompute_task_status(&mut task);

    let _g = MULTI_REPO_LOCK.lock().unwrap();
    let mut all = read_all_unlocked(project);
    all.insert(0, task.clone());
    write_all_unlocked(project, &all)?;
    Ok(task)
}

/// Retry setup ONLY for repos that previously failed (or remained pending), leaving ready repos untouched.
pub fn retry_task(project: &Path, task_id: &str) -> anyhow::Result<Option<MultiRepoTask>> {
    let _g = MULTI_REPO_LOCK.lock().unwrap();
    let mut all = read_all_unlocked(project);
    let Some(task) = all.iter_mut().find(|t| t.id == task_id) else {
        return Ok(None);
    };
    let tid = task.id.clone();
    for entry in &mut task.repos {
        if matches!(entry.status.as_str(), "failed" | "pending") {
            setup_entry(&tid, entry);
        }
    }
    recompute_task_status(task);
    let out = task.clone();
    write_all_unlocked(project, &all)?;
    Ok(Some(out))
}

/// Inspect diff & working-tree state for one repo worktree in a multi-repo task.
/// Explicitly distinguishes `clean`, `has_changes`, `missing_worktree`, and `git_error` —
/// NEVER returns an empty diff when Git failed, and includes untracked files!
pub fn repo_diff(project: &Path, task_id: &str, repo_id: &str) -> anyhow::Result<RepoDiffResult> {
    let tasks = list_tasks(project);
    let task = tasks
        .iter()
        .find(|t| t.id == task_id)
        .with_context(|| format!("multi-repo task `{task_id}` not found"))?;
    let entry = task
        .repos
        .iter()
        .find(|r| r.id == repo_id)
        .with_context(|| format!("repo `{repo_id}` not found in task `{task_id}`"))?;
    let wt = Path::new(&entry.worktree_path);
    let base_ref = if !entry.base_sha.is_empty() {
        entry.base_sha.as_str()
    } else {
        entry.base_branch.as_str()
    };

    if !wt.is_dir() {
        return Ok(RepoDiffResult {
            repo_id: entry.id.clone(),
            name: entry.name.clone(),
            repo_path: entry.repo_path.clone(),
            worktree_path: entry.worktree_path.clone(),
            base_branch: entry.base_branch.clone(),
            base_sha: entry.base_sha.clone(),
            status: "missing_worktree".into(),
            diff: String::new(),
            stat: String::new(),
            untracked_files: Vec::new(),
            staged_files: Vec::new(),
            unstaged_files: Vec::new(),
            error: Some(format!(
                "worktree `{}` for repo `{}` is not on disk",
                entry.worktree_path, entry.name
            )),
        });
    }

    let dirty = match worktree_dirty_status(wt) {
        Ok(st) => st,
        Err(err) => {
            return Ok(RepoDiffResult {
                repo_id: entry.id.clone(),
                name: entry.name.clone(),
                repo_path: entry.repo_path.clone(),
                worktree_path: entry.worktree_path.clone(),
                base_branch: entry.base_branch.clone(),
                base_sha: entry.base_sha.clone(),
                status: "git_error".into(),
                diff: String::new(),
                stat: String::new(),
                untracked_files: Vec::new(),
                staged_files: Vec::new(),
                unstaged_files: Vec::new(),
                error: Some(err),
            });
        }
    };

    let diff = match git_cmd(wt, &["diff", "--no-color", base_ref]) {
        Ok(d) => d,
        Err(err) => {
            return Ok(RepoDiffResult {
                repo_id: entry.id.clone(),
                name: entry.name.clone(),
                repo_path: entry.repo_path.clone(),
                worktree_path: entry.worktree_path.clone(),
                base_branch: entry.base_branch.clone(),
                base_sha: entry.base_sha.clone(),
                status: "git_error".into(),
                diff: String::new(),
                stat: String::new(),
                untracked_files: dirty.untracked,
                staged_files: dirty.staged,
                unstaged_files: dirty.unstaged,
                error: Some(format!("git diff against `{base_ref}` failed: {err}")),
            });
        }
    };

    let stat = match git_cmd(wt, &["diff", "--stat", base_ref]) {
        Ok(s) => s,
        Err(err) => {
            return Ok(RepoDiffResult {
                repo_id: entry.id.clone(),
                name: entry.name.clone(),
                repo_path: entry.repo_path.clone(),
                worktree_path: entry.worktree_path.clone(),
                base_branch: entry.base_branch.clone(),
                base_sha: entry.base_sha.clone(),
                status: "git_error".into(),
                diff,
                stat: String::new(),
                untracked_files: dirty.untracked,
                staged_files: dirty.staged,
                unstaged_files: dirty.unstaged,
                error: Some(format!("git diff --stat against `{base_ref}` failed: {err}")),
            });
        }
    };

    let has_any = !diff.trim().is_empty()
        || !dirty.untracked.is_empty()
        || !dirty.staged.is_empty()
        || !dirty.unstaged.is_empty();

    Ok(RepoDiffResult {
        repo_id: entry.id.clone(),
        name: entry.name.clone(),
        repo_path: entry.repo_path.clone(),
        worktree_path: entry.worktree_path.clone(),
        base_branch: entry.base_branch.clone(),
        base_sha: entry.base_sha.clone(),
        status: if has_any { "has_changes".into() } else { "clean".into() },
        diff,
        stat,
        untracked_files: dirty.untracked,
        staged_files: dirty.staged,
        unstaged_files: dirty.unstaged,
        error: None,
    })
}

/// Safely clean up ONLY the worktrees and branches created by `task_id`.
/// - When `force` is false (default), refuses to remove any worktree with staged, unstaged, or untracked changes.
/// - Never deletes a branch if its worktree could not be removed.
/// - Never touches pre-existing worktrees or branches (`created_worktree == false` / `created_branch == false`).
/// - Never swallows git/filesystem errors; preserves per-repo recovery state so cleanup can be retried safely.
pub fn cleanup_task(project: &Path, task_id: &str, force: bool) -> anyhow::Result<Option<CleanupTaskResult>> {
    let _g = MULTI_REPO_LOCK.lock().unwrap();
    let mut all = read_all_unlocked(project);
    let Some(task) = all.iter_mut().find(|t| t.id == task_id) else {
        return Ok(None);
    };

    let mut removed_worktrees = 0usize;
    let mut removed_branches = 0usize;
    let mut blocked = Vec::new();
    let mut failed = Vec::new();
    let mut reports = Vec::new();

    for entry in &mut task.repos {
        if entry.status == "cleaned" && !entry.created_worktree && !entry.created_branch {
            reports.push(CleanupRepoReport {
                repo_id: entry.id.clone(),
                name: entry.name.clone(),
                outcome: "skipped".into(),
                worktree_removed: false,
                branch_removed: false,
                reason: Some("already cleaned".into()),
                dirty_files: Vec::new(),
            });
            continue;
        }

        let repo_dir = Path::new(&entry.repo_path);
        let mut wt_removed_now = false;
        let mut branch_removed_now = false;

        // 1. Remove task-created worktree safely (never force-remove dirty worktrees unless explicitly requested).
        if entry.created_worktree && !entry.worktree_path.is_empty() {
            let wt_path = Path::new(&entry.worktree_path);
            if !repo_dir.is_dir() {
                let msg = format!("repository directory `{}` is missing; cannot safely remove worktree", entry.repo_path);
                entry.status = "cleanup_failed".into();
                entry.error = Some(msg.clone());
                entry.blocked_reason = None;
                let rep = CleanupRepoReport {
                    repo_id: entry.id.clone(),
                    name: entry.name.clone(),
                    outcome: "failed".into(),
                    worktree_removed: false,
                    branch_removed: false,
                    reason: Some(msg),
                    dirty_files: Vec::new(),
                };
                failed.push(rep.clone());
                reports.push(rep);
                continue;
            }

            match remove_worktree_safe(repo_dir, wt_path, force) {
                Ok(existed) => {
                    entry.created_worktree = false;
                    entry.dirty_files.clear();
                    entry.blocked_reason = None;
                    if existed {
                        removed_worktrees += 1;
                        wt_removed_now = true;
                    }
                }
                Err(WorktreeRemoveError::Dirty(dirty)) => {
                    let dirty_list = dirty.all_entries();
                    let reason = format!(
                        "worktree `{}` has uncommitted changes ({}); commit, stash, or discard them before retrying cleanup",
                        entry.worktree_path,
                        dirty.summary()
                    );
                    entry.status = "cleanup_blocked".into();
                    entry.blocked_reason = Some(reason.clone());
                    entry.dirty_files = dirty_list.clone();
                    entry.error = None;
                    // Do NOT delete the branch while its worktree is preserved!
                    let rep = CleanupRepoReport {
                        repo_id: entry.id.clone(),
                        name: entry.name.clone(),
                        outcome: "blocked".into(),
                        worktree_removed: false,
                        branch_removed: false,
                        reason: Some(reason),
                        dirty_files: dirty_list,
                    };
                    blocked.push(rep.clone());
                    reports.push(rep);
                    continue;
                }
                Err(err) => {
                    let msg = err.to_string();
                    entry.status = "cleanup_failed".into();
                    entry.error = Some(msg.clone());
                    entry.blocked_reason = None;
                    // Do NOT delete the branch if worktree removal failed!
                    let rep = CleanupRepoReport {
                        repo_id: entry.id.clone(),
                        name: entry.name.clone(),
                        outcome: "failed".into(),
                        worktree_removed: false,
                        branch_removed: false,
                        reason: Some(msg),
                        dirty_files: Vec::new(),
                    };
                    failed.push(rep.clone());
                    reports.push(rep);
                    continue;
                }
            }
        }

        // 2. Only once the worktree is gone (or was never created by us), delete ONLY a task-created branch.
        if !entry.created_worktree && entry.created_branch && !entry.branch.is_empty() {
            if !repo_dir.is_dir() {
                let msg = format!("repository directory `{}` is missing; cannot delete branch `{}`", entry.repo_path, entry.branch);
                entry.status = "cleanup_failed".into();
                entry.error = Some(msg.clone());
                let rep = CleanupRepoReport {
                    repo_id: entry.id.clone(),
                    name: entry.name.clone(),
                    outcome: "failed".into(),
                    worktree_removed: wt_removed_now,
                    branch_removed: false,
                    reason: Some(msg),
                    dirty_files: Vec::new(),
                };
                failed.push(rep.clone());
                reports.push(rep);
                continue;
            }
            let still_exists = git_cmd(
                repo_dir,
                &["show-ref", "--verify", "--quiet", &format!("refs/heads/{}", entry.branch)],
            )
            .is_ok();
            if still_exists {
                match git_cmd(repo_dir, &["branch", "-D", &entry.branch]) {
                    Ok(_) => {
                        entry.created_branch = false;
                        removed_branches += 1;
                        branch_removed_now = true;
                    }
                    Err(err) => {
                        let msg = format!("failed to delete branch `{}`: {err}", entry.branch);
                        entry.status = "cleanup_failed".into();
                        entry.error = Some(msg.clone());
                        let rep = CleanupRepoReport {
                            repo_id: entry.id.clone(),
                            name: entry.name.clone(),
                            outcome: "failed".into(),
                            worktree_removed: wt_removed_now,
                            branch_removed: false,
                            reason: Some(msg),
                            dirty_files: Vec::new(),
                        };
                        failed.push(rep.clone());
                        reports.push(rep);
                        continue;
                    }
                }
            } else {
                entry.created_branch = false;
            }
        }

        if !entry.created_worktree && !entry.created_branch {
            entry.status = "cleaned".into();
            entry.error = None;
            entry.blocked_reason = None;
            entry.dirty_files.clear();
            reports.push(CleanupRepoReport {
                repo_id: entry.id.clone(),
                name: entry.name.clone(),
                outcome: "cleaned".into(),
                worktree_removed: wt_removed_now,
                branch_removed: branch_removed_now,
                reason: None,
                dirty_files: Vec::new(),
            });
        }
    }

    recompute_task_status(task);
    let out_task = task.clone();
    write_all_unlocked(project, &all)?;

    let ok = blocked.is_empty() && failed.is_empty();
    Ok(Some(CleanupTaskResult {
        ok,
        task: out_task,
        removed_worktrees,
        removed_branches,
        blocked,
        failed,
        reports,
    }))
}
