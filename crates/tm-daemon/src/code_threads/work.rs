//! The files of a thread: where it works, what it changed, the way back, and how the work gets home.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Thread;
use crate::{checkpoints, git};

/// More of a diff than anyone reads in one go. The app says when it was cut.
const DIFF: usize = 1_500_000;

type Place = (PathBuf, Option<String>, Option<String>);

/// The folder a new thread works in.
pub fn place(project: &Path, root: &Path, id: &str, title: &str, own_branch: bool, from: Option<&str>) -> anyhow::Result<Place> {
    if !own_branch {
        return Ok((project.to_path_buf(), None, None));
    }
    if !git::is_repo(project) || !git::has_head(project) {
        bail!("a branch of its own needs a git project with at least one commit");
    }
    let from = from.map(str::trim).filter(|f| !f.is_empty());
    if from.is_some_and(|f| f.starts_with('-')) {
        bail!("that is not a branch");
    }
    let base = from.map(str::to_string).or_else(|| git::current_branch(project));
    let slug: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.split('-').filter(|w| !w.is_empty()).take(6).collect::<Vec<_>>().join("-");
    let tail = id.rsplit('-').next().unwrap_or(id);
    let branch = format!("tm/{}{}", if slug.is_empty() { String::new() } else { format!("{slug}-") }, tail);
    let tree = root.join("trees").join(id);
    std::fs::create_dir_all(root.join("trees"))?;
    git::open_branch(project, &tree, &branch, base.as_deref().unwrap_or("HEAD"))?;
    git::borrow_node_modules(project, &tree);
    Ok((tree, Some(branch), base))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Touched {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

fn safe_commit(rev: &str) -> bool {
    !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b)) && !rev.starts_with('-')
}

pub fn files_between(cwd: &Path, a: &str, b: &str) -> Vec<Touched> {
    if a == b || !safe_commit(a) || !safe_commit(b) {
        return Vec::new();
    }
    let out = git::git_readonly(cwd, &["diff", "--numstat", "--no-renames", "-z", a, b, "--"]).unwrap_or_default();
    out.split('\0')
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (added, removed) = (parts.next()?.parse().unwrap_or(0), parts.next()?.parse().unwrap_or(0));
            Some(Touched { path: parts.next()?.to_string(), added, removed })
        })
        .filter(|f| !git::is_artifact(&f.path))
        .collect()
}

/// Where the thread began and where it is after its last turn.
fn ends(cwd: &Path, id: &str, turns: usize) -> Option<(String, String)> {
    let known = |r: String| git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &r]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Some((known(checkpoints::turn_ref(id, 1))?, known(checkpoints::after_ref(id, turns)).or_else(|| known(checkpoints::turn_ref(id, turns)))?))
}

/// Lines added and removed since the thread began.
pub fn total(cwd: &Path, id: &str, turns: usize) -> (usize, usize) {
    let Some((a, b)) = ends(cwd, id, turns) else { return (0, 0) };
    files_between(cwd, &a, &b).iter().fold((0, 0), |sum, f| (sum.0 + f.added, sum.1 + f.removed))
}

#[derive(Debug, Serialize)]
pub struct Diffed {
    pub files: Vec<Touched>,
    pub patch: String,
    pub cut: bool,
    /// Why there is nothing to show, when that is not because nothing changed.
    pub why: Option<String>,
}

/// Verify that current HEAD is still a continuation of `checkpoint` (same branch, no history rewrite).
/// Returns one plain sentence explaining why when it is not.
fn check_continuation(cwd: &Path, checkpoint: &str, where_ran: &str) -> Result<(), String> {
    let was_branch = checkpoints::checkpoint_branch(cwd, checkpoint);
    let now_branch = git::current_branch(cwd);
    match (was_branch.as_deref(), now_branch.as_deref()) {
        (Some("(detached)"), Some(now)) => {
            return Err(format!("The repository is now on branch `{now}`, not the detached HEAD where {where_ran} ran."));
        }
        (Some(was), Some(now)) if was != "(detached)" && was != now => {
            return Err(format!("The repository is now on branch `{now}`, not `{was}` where {where_ran} ran."));
        }
        (Some(was), None) if was != "(detached)" => {
            return Err(format!("The repository is on a detached HEAD instead of branch `{was}` where {where_ran} ran."));
        }
        _ => {}
    }
    if let (Some(was_head), Ok(now_head)) = (commit_at(cwd, &format!("{checkpoint}^1")), git::head(cwd))
        && !checkpoints::is_ancestor(cwd, &was_head, &now_head)
    {
        return Err(match now_branch {
            Some(b) => format!("History on branch `{b}` was rewritten since {where_ran} ran."),
            None => format!("Git history was rewritten since {where_ran} ran."),
        });
    }
    Ok(())
}

/// The change of one turn, or of the whole thread. `path` narrows it to one file, whole.
pub fn diff(thread: &Thread, turn: Option<usize>, path: Option<&str>) -> Diffed {
    let nothing = |why: &str| Diffed { files: Vec::new(), patch: String::new(), cut: false, why: Some(why.into()) };
    if !git::is_repo(&thread.cwd) {
        return nothing("This folder is not a git repository, so changes cannot be shown or taken back.");
    }
    if thread.turns == 0 {
        return nothing("Nothing has happened yet.");
    }
    let (a, b) = match turn {
        Some(turn) => match checkpoints::turn_range(&thread.cwd, &thread.id, turn) {
            checkpoints::TurnDiffRange::Available { before, after, .. } => (before, after),
            checkpoints::TurnDiffRange::Unavailable { reason } => return nothing(&reason),
        },
        None => match ends(&thread.cwd, &thread.id, thread.turns) {
            Some((a, b)) => {
                if let Err(why) = check_continuation(&thread.cwd, &a, "this thread") {
                    return nothing(&why);
                }
                if let (Some(ab), Some(bb)) = (
                    checkpoints::checkpoint_branch(&thread.cwd, &a),
                    checkpoints::checkpoint_branch(&thread.cwd, &b),
                ) && ab != bb
                {
                    return nothing(&format!("The thread crossed from branch `{ab}` to `{bb}`, so its whole diff cannot be shown."));
                }
                if let (Some(ah), Some(bh)) = (commit_at(&thread.cwd, &format!("{a}^1")), commit_at(&thread.cwd, &format!("{b}^1")))
                    && !checkpoints::is_ancestor(&thread.cwd, &ah, &bh)
                {
                    return nothing("Git history was rewritten during this thread, so its whole diff cannot be shown.");
                }
                (a, b)
            }
            None => return nothing("The files were not saved before this thread began."),
        },
    };
    let files = files_between(&thread.cwd, &a, &b);
    let mut args = vec!["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff", "--no-renames", a.as_str(), b.as_str(), "--"];
    let wanted: Vec<&str> = match path {
        Some(path) => vec![path],
        None => files.iter().map(|f| f.path.as_str()).collect(),
    };
    if wanted.is_empty() {
        return Diffed { files, patch: String::new(), cut: false, why: None };
    }
    args.extend(wanted);
    let mut patch = git::git_readonly(&thread.cwd, &args).unwrap_or_default();
    let cut = path.is_none() && patch.len() > DIFF;
    if cut {
        // At a file, so what is shown is whole.
        let mut end = DIFF;
        while !patch.is_char_boundary(end) {
            end -= 1;
        }
        let end = patch[..end].rfind("\ndiff --git ").unwrap_or(end);
        patch.truncate(end);
    }
    Diffed { files, patch, cut, why: None }
}

/// Give the files this thread changed since `turn` began their old content. A file somebody else has changed since
/// stays as it is and is returned: in the project itself the person works beside the agent.
pub fn restore(thread: &Thread, turn: usize) -> anyhow::Result<Vec<String>> {
    if turn == 0 || turn > thread.turns {
        bail!("there is no such turn");
    }
    let cwd = &thread.cwd;
    let before = commit_at(cwd, &checkpoints::turn_ref(&thread.id, turn)).context("the files were not saved before that turn")?;
    let after = ends(cwd, &thread.id, thread.turns).context("the files were not saved after the last turn")?.1;
    if let Err(why) = check_continuation(cwd, &before, &format!("turn {turn}")) {
        bail!("{why}");
    }
    checkpoints::capture(cwd, &undo_of(thread), turn)?;
    let paths = files_between(cwd, &before, &after).into_iter().map(|f| f.path).collect::<Vec<_>>();
    put_back(cwd, &before, &after, &paths)
}

/// Undo a [`restore`], again only for files nobody touched in between.
pub fn unrestore(thread: &Thread, turn: usize) -> anyhow::Result<Vec<String>> {
    let saved = commit_at(&thread.cwd, &checkpoints::turn_ref(&undo_of(thread), turn)).context("there is nothing to undo")?;
    let before = commit_at(&thread.cwd, &checkpoints::turn_ref(&thread.id, turn)).context("there is nothing to undo")?;
    if let Err(why) = check_continuation(&thread.cwd, &saved, "the restore") {
        bail!("{why}");
    }
    let paths = files_between(&thread.cwd, &before, &saved).into_iter().map(|f| f.path).collect::<Vec<_>>();
    put_back(&thread.cwd, &saved, &before, &paths)
}

fn undo_of(thread: &Thread) -> String {
    format!("{}-undo", thread.id)
}

fn commit_at(cwd: &Path, name: &str) -> Option<String> {
    git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", name]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// What a file is in a commit: its mode and its hash. `None` when it is not there.
fn blob(cwd: &Path, commit: &str, path: &str) -> Option<(String, String)> {
    let line = git::git_readonly(cwd, &["--literal-pathspecs", "ls-tree", "-z", commit, "--", path]).ok()?;
    let mut parts = line.split('\t').next()?.split(' ');
    Some((parts.next()?.to_string(), parts.nth(1)?.to_string())).filter(|(mode, _)| !mode.is_empty())
}

fn put_back(cwd: &Path, to: &str, expected: &str, paths: &[String]) -> anyhow::Result<Vec<String>> {
    let mut kept = Vec::new();
    for path in paths.iter().filter(|p| git::safe_rel(p)) {
        let full = cwd.join(path);
        let now = if full.symlink_metadata().is_ok() {
            Some(git::git_readonly(cwd, &["hash-object", "--", path])?.trim().to_string())
        } else {
            None
        };
        let target = blob(cwd, to, path);
        if now == target.as_ref().map(|b| b.1.clone()) {
            continue;
        }
        if now != blob(cwd, expected, path).map(|b| b.1) {
            kept.push(path.clone());
            continue;
        }
        match target {
            None => std::fs::remove_file(&full).with_context(|| path.clone())?,
            Some((mode, hash)) => {
                let bytes = git::git_bytes_readonly(cwd, &["cat-file", "blob", &hash])?;
                if let Some(dir) = full.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&full, bytes)?;
                #[cfg(unix)]
                if mode == "100755" {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o755))?;
                }
                #[cfg(not(unix))]
                let _ = mode;
            }
        }
    }
    Ok(kept)
}

/// Files that are not committed, without what was only borrowed or built.
fn loose(cwd: &Path) -> Vec<String> {
    git::git_readonly(cwd, &["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all"])
        .unwrap_or_default()
        .split('\0')
        .filter_map(|l| l.get(3..).map(str::to_string))
        .filter(|p| !git::is_artifact(p))
        .collect()
}

/// What git says about the folder now.
pub fn status(thread: &Thread) -> Value {
    if !git::is_repo(&thread.cwd) {
        return json!({ "git": false });
    }
    let count = |range: String| git::git_readonly(&thread.cwd, &["rev-list", "--count", &range, "--"]).ok().and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(0);
    let branch = git::current_branch(&thread.cwd);
    let changed = loose(&thread.cwd);
    let up = git::git_readonly(&thread.cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).ok().map(|s| s.trim().to_string());
    json!({
        "git": true,
        "branch": branch,
        "base": thread.base,
        "changed": changed,
        "ahead": thread.base.as_ref().map(|b| count(format!("{b}..HEAD"))),
        "behind": thread.base.as_ref().map(|b| count(format!("HEAD..{b}"))),
        "unpushed": up.as_ref().map(|u| count(format!("{u}..HEAD"))),
        "remote": git::remotes(&thread.cwd).ok().and_then(|r| r.first().map(|r| r.0.clone())),
        "pr": thread.pr,
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Commit {
    pub message: String,
    /// The files to commit; those this thread changed when empty.
    pub paths: Vec<String>,
}

/// Commit what the thread changed, and nothing else that lies around in the folder.
pub fn commit(thread: &Thread, commit: &Commit) -> anyhow::Result<String> {
    git::require_identity(&thread.cwd)?;
    let message = commit.message.trim();
    let message = if message.is_empty() { thread.title.as_str() } else { message };
    let paths: Vec<String> = if commit.paths.is_empty() {
        diff(thread, None, None).files.into_iter().map(|f| f.path).collect()
    } else {
        commit.paths.clone()
    };
    if paths.iter().any(|p| !git::safe_rel(p)) {
        bail!("a path leaves the project");
    }
    let dirty = loose(&thread.cwd);
    let merging = git::git_dir_path(&thread.cwd).join("MERGE_HEAD").exists();
    let paths: Vec<&str> = if merging { dirty.iter().map(String::as_str).collect() } else { paths.iter().filter(|p| dirty.contains(p)).map(String::as_str).collect() };
    if paths.is_empty() {
        bail!("nothing of this thread is left to commit");
    }
    git::git(&thread.cwd, &[&["--literal-pathspecs", "add", "--"], paths.as_slice()].concat())?;
    if merging {
        git::git(&thread.cwd, &["commit", "-q", "-m", message])?;
    } else {
        // `--only`: what the person has staged for a commit of their own stays staged.
        git::git(&thread.cwd, &[&["--literal-pathspecs", "commit", "-q", "-m", message, "--only", "--"], paths.as_slice()].concat())?;
    }
    git::head(&thread.cwd)
}

/// Bring the thread's branch into the branch it came from, in the project the person has open.
pub fn merge(thread: &Thread) -> anyhow::Result<()> {
    let (branch, base) = (thread.branch.as_deref().context("this thread works in the project itself")?, thread.base.as_deref().context("the thread does not know its branch")?);
    let here = git::current_branch(&thread.project);
    if here.as_deref() != Some(base) {
        bail!("the project is on `{}`, and this work goes to `{base}`. Switch the project to `{base}` first.", here.unwrap_or_else(|| "no branch".into()));
    }
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }
    if !git::merge_branch(&thread.project, branch, &[]) {
        bail!("`{branch}` does not go into `{base}` cleanly. Nothing was changed. Ask the agent to bring `{base}` into its branch and settle the conflicts.");
    }
    Ok(())
}

/// Bring what is new on the base branch into the thread's branch. Conflicts stay in the files for the agent.
pub fn update(thread: &Thread) -> anyhow::Result<bool> {
    let base = thread.base.as_deref().context("this thread works in the project itself")?;
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }
    git::require_identity(&thread.cwd)?;
    if base.starts_with('-') {
        bail!("that is not a branch");
    }
    if git::git(&thread.cwd, &["merge", "--no-edit", base]).is_ok() {
        return Ok(true);
    }
    let left = git::git_readonly(&thread.cwd, &["diff", "--name-only", "--diff-filter=U"])?;
    if left.trim().is_empty() {
        bail!("`{base}` could not be brought in");
    }
    Ok(false)
}

fn gh(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let mut cmd = Command::new("gh");
    cmd.args(args).current_dir(cwd).env("GH_PROMPT_DISABLED", "1");
    let out = git::run_cmd_with_timeout(&mut cmd, None, git::TIMEOUT_NETWORK, "gh")
        .map_err(|err| {
            if err.to_string().contains("timed out") {
                err
            } else {
                anyhow::anyhow!("GitHub's program `gh` is not installed")
            }
        })?;
    if !out.status.success() {
        bail!("{}", git::tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Push the thread's branch and open a pull request for it. Called only when the person pressed the button.
pub fn pull_request(thread: &Thread, title: &str, body: &str, draft: bool) -> anyhow::Result<String> {
    let branch = git::current_branch(&thread.cwd).context("there is no branch to push")?;
    let base = thread.base.clone().unwrap_or_default();
    if thread.branch.is_none() || branch == base {
        bail!("a pull request needs a thread on a branch of its own");
    }
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }
    let remote = git::remotes(&thread.cwd)?.first().map(|r| r.0.clone()).context("the project has no remote to push to")?;
    git::push(&thread.cwd, &remote, &branch, None)?;
    if let Some(pr) = &thread.pr {
        return Ok(pr.clone());
    }
    let title = if title.trim().is_empty() { thread.title.as_str() } else { title.trim() };
    let mut args = vec!["pr", "create", "--head", branch.as_str(), "--title", title, "--body", body];
    if !base.is_empty() && !base.contains('/') {
        args.extend(["--base", base.as_str()]);
    }
    if draft {
        args.push("--draft");
    }
    let out = gh(&thread.cwd, &args)?;
    out.lines().rev().find(|l| l.starts_with("https://")).map(str::to_string).context("GitHub did not say where the pull request is")
}

/// Remove a thread's own folder and its saved files. Work that is nowhere else is kept unless `sure`.
pub fn clear(thread: &Thread, sure: bool) -> anyhow::Result<()> {
    if let Some(branch) = &thread.branch
        && thread.cwd.is_dir()
    {
        if !sure {
            if !loose(&thread.cwd).is_empty() {
                bail!("this thread has changes that are not committed");
            }
            let base = thread.base.as_deref().unwrap_or("HEAD");
            let left = git::git_readonly(&thread.cwd, &["rev-list", "--count", &format!("{base}..HEAD"), "--"]).unwrap_or_default();
            if left.trim() != "0" && thread.pr.is_none() {
                bail!("`{branch}` has commits that are not in `{base}` yet");
            }
        }
        // Installed packages are borrowed through links, which are not work.
        for name in ["node_modules", ".venv", "venv"] {
            let link = thread.cwd.join(name);
            if link.is_symlink() {
                let _ = std::fs::remove_file(link);
            }
        }
        git::remove_worktree(&thread.project, &thread.cwd)?;
        // The branch itself stays when its commits are nowhere else, even when the person is sure: git can still find them.
        let _ = git::git(&thread.project, &["branch", "-d", branch]);
    }
    checkpoints::prune_run(&thread.project, &thread.id);
    checkpoints::prune_run(&thread.project, &undo_of(thread));
    Ok(())
}
