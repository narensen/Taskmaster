//! Multi-repo task orchestration: one git worktree, base branch, diff, and publish target per repo,
//! with recoverable partial setup failure and strict scoped cleanup (only removes resources
//! created by the task itself).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MultiRepoEntry {
    pub id: String,
    pub name: String,
    pub repo_path: String,
    pub base_branch: String,
    pub branch: String,
    pub worktree_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_target: Option<String>,
    /// `"pending" | "ready" | "failed" | "cleaned"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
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
    /// `"ready" | "partial_failure" | "cleaned"`
    pub status: String,
    pub created_at: String,
    pub repos: Vec<MultiRepoEntry>,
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

fn git_cmd(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("failed to run git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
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
    if git_cmd(&repo_dir, &["rev-parse", "--git-dir"]).is_err() {
        entry.status = "failed".into();
        entry.error = Some(format!("`{}` is not a git repository", entry.repo_path));
        return;
    }

    // Resolve base branch if omitted.
    if entry.base_branch.trim().is_empty() {
        entry.base_branch = git_cmd(&repo_dir, &["symbolic-ref", "--short", "HEAD"])
            .unwrap_or_else(|_| "HEAD".into());
    }
    // Verify base ref exists before creating branch/worktree.
    if let Err(err) = git_cmd(&repo_dir, &["rev-parse", "--verify", &format!("{}^{{commit}}", entry.base_branch)]) {
        entry.status = "failed".into();
        entry.error = Some(format!("base branch `{}` not found: {err}", entry.base_branch));
        return;
    }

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
        git_cmd(&repo_dir, &["worktree", "add", "-b", &entry.branch, &wt_str, &entry.base_branch])
    };
    match res {
        Ok(_) => {
            entry.created_worktree = true;
            if !branch_exists {
                entry.created_branch = true;
            }
            entry.status = "ready".into();
            entry.error = None;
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
    } else if task.repos.iter().all(|r| r.status == "ready") {
        task.status = "ready".into();
    } else {
        task.status = "partial_failure".into();
    }
}

/// Create a multi-repo task, setting up one isolated worktree + branch per repo.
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
            branch: spec.branch.unwrap_or_default().trim().to_string(),
            worktree_path: String::new(),
            remote: spec.remote.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            publish_target: spec.publish_target.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            status: "pending".into(),
            error: None,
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
        if entry.status != "ready" && entry.status != "cleaned" {
            setup_entry(&tid, entry);
        }
    }
    recompute_task_status(task);
    let out = task.clone();
    write_all_unlocked(project, &all)?;
    Ok(Some(out))
}

/// Compute unified diff and `--stat` for one repo worktree in a multi-repo task against its base branch.
pub fn repo_diff(project: &Path, task_id: &str, repo_id: &str) -> anyhow::Result<(String, String)> {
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
    if !wt.is_dir() {
        bail!("worktree `{}` for repo `{}` is not on disk", entry.worktree_path, entry.name);
    }
    let diff = git_cmd(wt, &["diff", "--no-color", &entry.base_branch]).unwrap_or_default();
    let stat = git_cmd(wt, &["diff", "--stat", &entry.base_branch]).unwrap_or_default();
    Ok((diff, stat))
}

/// Clean up ONLY the worktrees and branches created by `task_id` (never touching pre-existing resources!).
pub fn cleanup_task(project: &Path, task_id: &str) -> anyhow::Result<Option<(MultiRepoTask, usize, usize)>> {
    let _g = MULTI_REPO_LOCK.lock().unwrap();
    let mut all = read_all_unlocked(project);
    let Some(task) = all.iter_mut().find(|t| t.id == task_id) else {
        return Ok(None);
    };
    let mut removed_worktrees = 0usize;
    let mut removed_branches = 0usize;
    for entry in &mut task.repos {
        let repo_dir = Path::new(&entry.repo_path);
        if entry.created_worktree && !entry.worktree_path.is_empty() {
            if repo_dir.is_dir() {
                let _ = git_cmd(repo_dir, &["worktree", "remove", "--force", &entry.worktree_path]);
            }
            if Path::new(&entry.worktree_path).exists() {
                let _ = fs::remove_dir_all(&entry.worktree_path);
            }
            entry.created_worktree = false;
            removed_worktrees += 1;
        }
        if entry.created_branch && !entry.branch.is_empty() && repo_dir.is_dir() {
            let _ = git_cmd(repo_dir, &["branch", "-D", &entry.branch]);
            entry.created_branch = false;
            removed_branches += 1;
        }
        entry.status = "cleaned".into();
        entry.error = None;
    }
    recompute_task_status(task);
    let out = task.clone();
    write_all_unlocked(project, &all)?;
    Ok(Some((out, removed_worktrees, removed_branches)))
}
