//! The files of a thread: where it works, what it changed, the way back, and how the work gets home.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Thread;
use crate::{checkpoints, git};

/// More of a diff than anyone reads in one go. The app says when it was cut.
pub(super) const DIFF: usize = 1_500_000;

type Place = (PathBuf, Option<String>, Option<String>);

/// The folder a new thread works in.
#[cfg(test)]
pub fn place(project: &Path, root: &Path, id: &str, title: &str, own_branch: bool, from: Option<&str>) -> anyhow::Result<Place> {
    place_with_fetch(project, root, id, title, own_branch, from, false).map(|(p, _)| p)
}

/// Like [`place`], optionally fetching `from` (or the local branch's upstream) first with a 20 s timeout.
pub fn place_with_fetch(
    project: &Path,
    root: &Path,
    id: &str,
    title: &str,
    own_branch: bool,
    from: Option<&str>,
    fetch: bool,
) -> anyhow::Result<(Place, Option<String>)> {
    if !own_branch {
        return Ok(((project.to_path_buf(), None, None), None));
    }
    let Some((top, prefix)) = git::repo_prefix(project) else {
        bail!("a branch of its own needs a git project with at least one commit");
    };
    if !git::has_head(&top) {
        bail!("a branch of its own needs a git project with at least one commit");
    }
    let from = from.map(str::trim).filter(|f| !f.is_empty());
    if from.is_some_and(|f| f.starts_with('-')) {
        bail!("that is not a branch");
    }
    let base = from.map(str::to_string).or_else(|| git::current_branch(&top));
    let (start_ref, note) = if fetch
        && let Some(ref b) = base
    {
        super::scopes::fetch_for_base(&top, b)
    } else {
        (base.clone().unwrap_or_else(|| "HEAD".to_string()), None)
    };
    let slug: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.split('-').filter(|w| !w.is_empty()).take(6).collect::<Vec<_>>().join("-");
    let tail = id.rsplit('-').next().unwrap_or(id);
    let branch = format!("tm/{}{}", if slug.is_empty() { String::new() } else { format!("{slug}-") }, tail);
    let tree = root.join("trees").join(id);
    std::fs::create_dir_all(root.join("trees"))?;
    git::open_branch(&top, &tree, &branch, &start_ref)?;
    git::borrow_node_modules(&top, &tree);
    let cwd = if prefix.is_empty() {
        tree
    } else {
        let sub = tree.join(prefix.trim_end_matches('/'));
        // Not there when nothing in it was ever committed.
        std::fs::create_dir_all(&sub)?;
        git::borrow_node_modules(project, &sub);
        sub
    };
    Ok(((cwd, Some(branch), base), note))
}

/// A folder on the branch of an open pull request, so that what is pushed from it goes there. `gh` knows how, also for one
/// that comes from a fork. Says also where the pull request is.
pub fn place_pull(project: &Path, root: &Path, id: &str, number: u64) -> anyhow::Result<(Place, String)> {
    let Some((top, prefix)) = git::repo_prefix(project).filter(|(top, _)| git::has_head(top)) else {
        bail!("a pull request needs a git project");
    };
    let (gh, number) = (gh_program(), number.to_string());
    let about = gh_bin(&gh, &top, &["pr", "view", &number, "--json", "url,baseRefName"])?;
    let about: Value = serde_json::from_str(&about).context("GitHub's answer could not be read")?;
    let url = about["url"].as_str().filter(|u| u.starts_with("https://")).context("GitHub did not say where the pull request is")?;
    let base = about["baseRefName"].as_str().unwrap_or_default();
    let tree = root.join("trees").join(id);
    std::fs::create_dir_all(root.join("trees"))?;
    let _ = git::git(&top, &["worktree", "prune"]);
    git::git(&top, &["worktree", "add", "--quiet", "--detach", tree.to_str().context("the folder's name is not text")?, "HEAD"])?;
    let there = || -> anyhow::Result<Place> {
        gh_bin(&gh, &tree, &["pr", "checkout", &number])?;
        let branch = git::current_branch(&tree).context("the branch of the pull request could not be opened")?;
        let remote = pick_push_remote(&top, &branch).unwrap_or_else(|_| "origin".into());
        let far = format!("{remote}/{base}");
        let _ = super::scopes::fetch_branch(&top, &remote, base);
        let base = if commit_at(&top, &format!("refs/remotes/{far}")).is_some() { far } else { base.to_string() };
        git::borrow_node_modules(&top, &tree);
        let cwd = if prefix.is_empty() { tree.clone() } else { tree.join(prefix.trim_end_matches('/')) };
        std::fs::create_dir_all(&cwd)?;
        Ok((cwd, Some(branch), Some(base).filter(|b| !b.is_empty())))
    };
    match there() {
        Ok(place) => Ok((place, url.to_string())),
        Err(err) => {
            unlink_borrowed_links(&tree);
            let _ = git::remove_worktree(&top, &tree);
            Err(err)
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Touched {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
}

pub(super) fn safe_commit(rev: &str) -> bool {
    !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b)) && !rev.starts_with('-')
}

pub(super) fn strip_prefix_str<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(prefix)
    }
}

fn strip_prefix_bytes<'a>(path: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if prefix.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(prefix)
    }
}

pub fn files_between(cwd: &Path, a: &str, b: &str) -> Vec<Touched> {
    super::scopes::files_detailed(cwd, a, b, false, false)
}

fn files_between_raw(top: &Path, prefix: &str, a: &str, b: &str) -> Vec<Vec<u8>> {
    if a == b || !safe_commit(a) || !safe_commit(b) {
        return Vec::new();
    }
    let scope = prefix.trim_end_matches('/');
    let mut args = vec!["diff", "--name-only", "--no-renames", "-z", a, b, "--"];
    if !scope.is_empty() {
        args.push(scope);
    }
    let out = git::git_bytes_readonly(top, &args).unwrap_or_default();
    out.split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .filter_map(|raw| strip_prefix_bytes(raw, prefix.as_bytes()))
        .filter(|rel| !git::is_artifact(&String::from_utf8_lossy(rel)))
        .map(|rel| rel.to_vec())
        .collect()
}

/// Where the thread began and where it is after its last turn.
pub(super) fn ends(cwd: &Path, id: &str, turns: usize) -> Option<(String, String)> {
    let known = |r: String| git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &r]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Some((known(checkpoints::turn_ref(id, 1))?, known(checkpoints::after_ref(id, turns)).or_else(|| known(checkpoints::turn_ref(id, turns)))?))
}

/// The files as they are when some were put back after the last turn. `None` when none were.
fn now_of(id: &str) -> String {
    format!("{id}-now")
}

/// What is left of the thread's change, and where it ends. Files that came up after the last turn are not its work.
pub(super) fn files_now(cwd: &Path, id: &str, turns: usize, a: &str, b: &str) -> (String, Vec<Touched>) {
    let files = files_between(cwd, a, b);
    let Some(now) = commit_at(cwd, &checkpoints::turn_ref(&now_of(id), turns)) else { return (b.to_string(), files) };
    let left = files_between(cwd, a, &now).into_iter().filter(|f| files.iter().any(|g| g.path == f.path)).collect();
    (now, left)
}

/// Lines added and removed since the thread began, without the files that are only the person's.
pub fn total(thread: &Thread) -> (usize, usize) {
    let Some((a, b)) = ends(&thread.cwd, &thread.id, thread.turns) else { return (0, 0) };
    let a = thread.began.clone().unwrap_or(a);
    files_now(&thread.cwd, &thread.id, thread.turns, &a, &b).1.iter().filter(|f| !thread.theirs.contains(&f.path)).fold((0, 0), |sum, f| (sum.0 + f.added, sum.1 + f.removed))
}

#[derive(Debug, Serialize)]
pub struct Diffed {
    pub files: Vec<Touched>,
    pub patch: String,
    pub cut: bool,
    /// Why there is nothing to show, when that is not because nothing changed.
    pub why: Option<String>,
    pub mark: String,
}

/// Verify that current HEAD is still a continuation of `checkpoint` (same branch, no history rewrite).
/// Returns one plain sentence explaining why when it is not.
pub(super) fn check_continuation(cwd: &Path, checkpoint: &str, where_ran: &str) -> Result<(), String> {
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
    super::scopes::diff_with_opts(thread, &super::scopes::DiffOpts::thread(turn, path))
}

/// Give the files this thread changed since `turn` began their old content. A file somebody else has changed since
/// stays as it is and is returned: in the project itself the person works beside the agent.
pub fn restore(thread: &Thread, turn: usize) -> anyhow::Result<Vec<String>> {
    if turn == 0 || turn > thread.turns {
        bail!("there is no such turn");
    }
    let cwd = &thread.cwd;
    let Some((top, prefix)) = git::repo_prefix(cwd) else {
        bail!("this folder is not a git repository");
    };
    let before = commit_at(cwd, &checkpoints::turn_ref(&thread.id, turn)).context("the files were not saved before that turn")?;
    let after = ends(cwd, &thread.id, thread.turns).context("the files were not saved after the last turn")?.1;
    if let Err(why) = check_continuation(cwd, &before, &format!("turn {turn}")) {
        bail!("{why}");
    }
    checkpoints::capture(cwd, &undo_of(thread), turn)?;
    let (theirs, paths): (Vec<_>, Vec<_>) = files_between_raw(&top, &prefix, &before, &after).into_iter().partition(|p| thread.theirs.iter().any(|t| t.as_bytes() == p));
    let mut kept = put_back(&top, &prefix, &before, &after, &paths)?;
    checkpoints::capture(cwd, &now_of(&thread.id), thread.turns)?;
    kept.extend(theirs.iter().map(|p| String::from_utf8_lossy(p).into_owned()));
    Ok(kept)
}

/// Undo a [`restore`], again only for files nobody touched in between.
pub fn unrestore(thread: &Thread, turn: usize) -> anyhow::Result<Vec<String>> {
    let Some((top, prefix)) = git::repo_prefix(&thread.cwd) else {
        bail!("this folder is not a git repository");
    };
    let saved = commit_at(&thread.cwd, &checkpoints::turn_ref(&undo_of(thread), turn)).context("there is nothing to undo")?;
    let before = commit_at(&thread.cwd, &checkpoints::turn_ref(&thread.id, turn)).context("there is nothing to undo")?;
    if let Err(why) = check_continuation(&thread.cwd, &saved, "the restore") {
        bail!("{why}");
    }
    let paths = files_between_raw(&top, &prefix, &before, &saved);
    let kept = put_back(&top, &prefix, &saved, &before, &paths)?;
    checkpoints::capture(&thread.cwd, &now_of(&thread.id), thread.turns)?;
    Ok(kept)
}

fn undo_of(thread: &Thread) -> String {
    format!("{}-undo", thread.id)
}

pub(super) fn commit_at(cwd: &Path, name: &str) -> Option<String> {
    git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", name]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn bytes_to_path(raw: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(raw))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(raw).into_owned())
    }
}

fn bytes_to_os(raw: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(raw).to_os_string()
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(raw).into_owned())
    }
}

fn safe_rel_bytes(raw: &[u8]) -> bool {
    if raw.is_empty() || raw.contains(&0) || raw[0] == b'/' || raw[0] == b'\\' {
        return false;
    }
    for comp in raw.split(|&b| b == b'/' || b == b'\\') {
        if comp.is_empty() || comp == b"." || comp == b".." {
            return false;
        }
    }
    raw != b".git" && !raw.starts_with(b".git/")
}

/// Read `(mode, oid)` for `repo_paths` from `commit` in a single `ls-tree` call.
fn tree_entries(top: &Path, commit: &str, repo_paths: &[Vec<u8>]) -> HashMap<Vec<u8>, (String, String)> {
    let mut map = HashMap::new();
    if repo_paths.is_empty() {
        return map;
    }
    let mut args: Vec<OsString> = vec![
        OsString::from("-c"),
        OsString::from("core.fsmonitor=false"),
        OsString::from("--literal-pathspecs"),
        OsString::from("ls-tree"),
        OsString::from("-r"),
        OsString::from("-z"),
        OsString::from(commit),
        OsString::from("--"),
    ];
    for p in repo_paths {
        args.push(bytes_to_os(p));
    }
    let Ok(out) = git::run_git_os_with_stdin(top, &args, &[("GIT_OPTIONAL_LOCKS", "0")], None, git::TIMEOUT_DEFAULT) else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    for rec in out.stdout.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let Some(tab) = rec.iter().position(|&b| b == b'\t') else { continue };
        let header = String::from_utf8_lossy(&rec[..tab]);
        let mut parts = header.split(' ');
        let Some(mode) = parts.next() else { continue };
        let _kind = parts.next();
        let Some(oid) = parts.next() else { continue };
        if !mode.is_empty() && !oid.is_empty() {
            map.insert(rec[tab + 1..].to_vec(), (mode.to_string(), oid.to_string()));
        }
    }
    map
}

#[derive(Debug, PartialEq, Eq)]
enum DiskState {
    Missing,
    Dir,
    Entry { mode: String, oid: String },
}

/// Returns the first ancestor component (as repo-relative bytes) that is a symlink on disk.
fn symlink_ancestor(top: &Path, repo_path: &[u8]) -> Option<Vec<u8>> {
    let mut cur = top.to_path_buf();
    let mut acc = Vec::new();
    let parts: Vec<&[u8]> = repo_path.split(|&b| b == b'/').collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        if !acc.is_empty() {
            acc.push(b'/');
        }
        acc.extend_from_slice(part);
        cur.push(bytes_to_path(part));
        if let Ok(meta) = std::fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Some(acc);
        }
    }
    None
}

fn hash_bytes_as_blob(top: &Path, bytes: &[u8]) -> anyhow::Result<String> {
    let out = git::run_git_with_stdin(
        top,
        &["-c", "core.fsmonitor=false", "hash-object", "--stdin"],
        &[("GIT_OPTIONAL_LOCKS", "0")],
        Some(bytes),
        git::TIMEOUT_DEFAULT,
    )?;
    if !out.status.success() {
        bail!("git hash-object failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn inspect_disk(top: &Path, repo_path: &[u8]) -> anyhow::Result<DiskState> {
    let full = top.join(bytes_to_path(repo_path));
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(m) => m,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                return Ok(DiskState::Missing);
            }
            #[cfg(unix)]
            if err.raw_os_error() == Some(libc::ENOTDIR) {
                return Ok(DiskState::Missing);
            }
            return Err(err.into());
        }
    };
    if meta.file_type().is_dir() {
        return Ok(DiskState::Dir);
    }
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full)?;
        #[cfg(unix)]
        let raw_target = {
            use std::os::unix::ffi::OsStrExt;
            target.as_os_str().as_bytes().to_vec()
        };
        #[cfg(not(unix))]
        let raw_target = target.to_string_lossy().as_bytes().to_vec();
        let oid = hash_bytes_as_blob(top, &raw_target)?;
        return Ok(DiskState::Entry { mode: "120000".into(), oid });
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 { "100755" } else { "100644" }
    };
    #[cfg(not(unix))]
    let mode = "100644";
    // `git hash-object -- <path>` applies clean filters and CRLF normalization matching the tree.
    let args = vec![
        OsString::from("-c"),
        OsString::from("core.fsmonitor=false"),
        OsString::from("hash-object"),
        OsString::from("--"),
        bytes_to_os(repo_path),
    ];
    let out = git::run_git_os_with_stdin(top, &args, &[("GIT_OPTIONAL_LOCKS", "0")], None, git::TIMEOUT_DEFAULT)?;
    if !out.status.success() {
        bail!("git hash-object failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
    }
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(DiskState::Entry { mode: mode.into(), oid })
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

struct TmpIndex(PathBuf);
impl Drop for TmpIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// Plan every change first, then apply deletes and `git checkout-index` via a temporary
/// `GIT_INDEX_FILE` so the person's real index is never touched and one bad path never aborts
/// the rest.
fn put_back(top: &Path, prefix: &str, to: &str, expected: &str, rel_paths: &[Vec<u8>]) -> anyhow::Result<Vec<String>> {
    let prefix_bytes = prefix.as_bytes();
    let valid: Vec<(&[u8], Vec<u8>)> = rel_paths
        .iter()
        .filter(|rel| safe_rel_bytes(rel))
        .map(|rel| {
            let mut full = Vec::with_capacity(prefix_bytes.len() + rel.len());
            full.extend_from_slice(prefix_bytes);
            full.extend_from_slice(rel);
            (rel.as_slice(), full)
        })
        .collect();
    let repo_paths: Vec<Vec<u8>> = valid.iter().map(|(_, r)| r.clone()).collect();
    let to_map = tree_entries(top, to, &repo_paths);
    let exp_map = tree_entries(top, expected, &repo_paths);

    // Phase 1: decide everything before writing a single byte.
    let mut kept = Vec::new();
    let mut failed = Vec::new();
    let mut to_delete: Vec<(String, Vec<u8>)> = Vec::new();
    let mut to_checkout: Vec<(String, Vec<u8>)> = Vec::new();

    // Pre-identify symlink paths scheduled for deletion so replacing a symlink with a dir/file works.
    let mut deleting_symlinks: HashSet<Vec<u8>> = HashSet::new();
    for (_, repo_path) in &valid {
        let target = to_map.get(repo_path);
        let exp = exp_map.get(repo_path);
        if target.is_none()
            && exp.is_some_and(|(m, _)| m == "120000")
            && symlink_ancestor(top, repo_path).is_none()
            && let Ok(DiskState::Entry { mode, oid }) = inspect_disk(top, repo_path)
            && exp.is_some_and(|(em, eo)| *em == mode && *eo == oid)
        {
            deleting_symlinks.insert(repo_path.clone());
        }
    }

    for (rel_bytes, repo_path) in &valid {
        let rel_str = String::from_utf8_lossy(rel_bytes).into_owned();
        let target = to_map.get(repo_path);
        let exp = exp_map.get(repo_path);

        // Leave submodule gitlinks alone and report them in kept.
        if target.is_some_and(|(m, _)| m == "160000") || exp.is_some_and(|(m, _)| m == "160000") {
            kept.push(rel_str);
            continue;
        }

        // Never traverse a symlinked parent directory unless that symlink itself is being replaced.
        if let Some(anc) = symlink_ancestor(top, repo_path)
            && !deleting_symlinks.contains(&anc)
        {
            failed.push(format!("{rel_str} (parent folder is a symlink)"));
            continue;
        }

        let disk = match inspect_disk(top, repo_path) {
            Ok(d) => d,
            Err(err) => {
                failed.push(format!("{rel_str} ({err})"));
                continue;
            }
        };

        let at_target = match (&disk, target) {
            (DiskState::Missing, None) => true,
            (DiskState::Entry { mode, oid }, Some((tm, toid))) => mode == tm && oid == toid,
            _ => false,
        };
        if at_target {
            continue;
        }

        let matches_expected = match (&disk, exp) {
            (DiskState::Missing, None) => true,
            // File replaced by a directory in `expected`: directory itself is not an entry in `expected`.
            (DiskState::Dir, None) if target.is_some() => true,
            (DiskState::Entry { mode, oid }, Some((em, eoid))) => mode == em && oid == eoid,
            _ => false,
        };
        if !matches_expected {
            kept.push(rel_str);
            continue;
        }

        if target.is_none() {
            to_delete.push((rel_str, repo_path.clone()));
        } else {
            to_checkout.push((rel_str, repo_path.clone()));
        }
    }

    // Phase 2a: apply deletions first (frees paths for file<->dir swaps).
    for (rel_str, repo_path) in &to_delete {
        if symlink_ancestor(top, repo_path).is_some() {
            failed.push(format!("{rel_str} (parent folder is a symlink)"));
            continue;
        }
        let full = top.join(bytes_to_path(repo_path));
        if let Err(err) = std::fs::remove_file(&full) {
            failed.push(format!("{rel_str} ({err})"));
        } else {
            prune_empty_parents(top, full.parent());
        }
    }

    // Phase 2b: check out target entries via a temporary GIT_INDEX_FILE.
    let mut ready_checkout: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel_str, repo_path) in to_checkout {
        if symlink_ancestor(top, &repo_path).is_some() {
            failed.push(format!("{rel_str} (parent folder is a symlink)"));
            continue;
        }
        let full = top.join(bytes_to_path(&repo_path));
        if let Ok(meta) = std::fs::symlink_metadata(&full)
            && meta.file_type().is_dir()
        {
            // Only replace the directory if deletions emptied it; otherwise user files live inside.
            if std::fs::remove_dir(&full).is_err() {
                kept.push(rel_str);
                continue;
            }
        }
        ready_checkout.push((rel_str, repo_path));
    }

    if !ready_checkout.is_empty() {
        let rand = crate::secret::random_hex(4).unwrap_or_else(|_| "0".into());
        let tmp_idx = std::env::temp_dir().join(format!("tm-putback-{}-{rand}.idx", std::process::id()));
        let _ = std::fs::remove_file(&tmp_idx);
        let _guard = TmpIndex(tmp_idx.clone());
        let idx_str = tmp_idx.to_string_lossy().into_owned();
        let idx_env = [("GIT_INDEX_FILE", idx_str.as_str())];

        let read_out = git::run_git_timeout(
            top,
            &["-c", "core.fsmonitor=false", "read-tree", to],
            &idx_env,
            git::TIMEOUT_DEFAULT,
        )?;
        if !read_out.status.success() {
            bail!("git read-tree failed: {}", git::tail_output(&read_out.stdout, &read_out.stderr, 2048));
        }

        let mut batch = Vec::new();
        for (_, repo_path) in &ready_checkout {
            batch.extend_from_slice(repo_path);
            batch.push(0);
        }
        let batch_out = git::run_git_with_stdin(
            top,
            &["-c", "core.fsmonitor=false", "checkout-index", "-f", "-z", "--stdin"],
            &idx_env,
            Some(&batch),
            git::TIMEOUT_DEFAULT,
        )?;
        if !batch_out.status.success() {
            // Fall back to per-path checkout so one bad path never prevents the rest.
            for (rel_str, repo_path) in &ready_checkout {
                let mut single = repo_path.clone();
                single.push(0);
                match git::run_git_with_stdin(
                    top,
                    &["-c", "core.fsmonitor=false", "checkout-index", "-f", "-z", "--stdin"],
                    &idx_env,
                    Some(&single),
                    git::TIMEOUT_DEFAULT,
                ) {
                    Ok(o) if o.status.success() => {}
                    Ok(o) => failed.push(format!("{rel_str} ({})", git::tail_output(&o.stdout, &o.stderr, 256))),
                    Err(err) => failed.push(format!("{rel_str} ({err})")),
                }
            }
        }
    }

    if !failed.is_empty() {
        bail!("Could not restore some files: {}.", failed.join(", "));
    }
    Ok(kept)
}

/// Files that are not committed (within `cwd` when inside a subfolder), without build artifacts.
pub(super) fn loose(cwd: &Path) -> Vec<String> {
    let Some((top, prefix)) = git::repo_prefix(cwd) else {
        return Vec::new();
    };
    let scope = prefix.trim_end_matches('/');
    let mut args = vec!["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all"];
    if !scope.is_empty() {
        args.push("--");
        args.push(scope);
    }
    git::git_readonly(&top, &args)
        .unwrap_or_default()
        .split('\0')
        .filter_map(|l| strip_prefix_str(l.get(3..)?, &prefix).map(str::to_string))
        .filter(|p| !git::is_artifact(p))
        .collect()
}

/// Files with unstaged or untracked working-tree changes in `cwd` (excluding already-staged-only paths).
fn unstaged_or_untracked(cwd: &Path) -> Vec<String> {
    let Some((top, prefix)) = git::repo_prefix(cwd) else {
        return Vec::new();
    };
    let scope = prefix.trim_end_matches('/');
    let mut args = vec!["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all"];
    if !scope.is_empty() {
        args.push("--");
        args.push(scope);
    }
    git::git_readonly(&top, &args)
        .unwrap_or_default()
        .split('\0')
        .filter_map(|l| {
            let bytes = l.as_bytes();
            if bytes.len() < 4 {
                return None;
            }
            let (x, y) = (bytes[0], bytes[1]);
            if (x == b'?' && y == b'?') || (y != b' ' && y != b'?') {
                strip_prefix_str(l.get(3..)?, &prefix).map(str::to_string)
            } else {
                None
            }
        })
        .filter(|p| !git::is_artifact(p))
        .collect()
}

/// What git says about the folder now.
pub fn status(thread: &Thread) -> Value {
    if !git::in_repo(&thread.cwd) {
        return json!({ "git": false });
    }
    let count = |range: String| git::git_readonly(&thread.cwd, &["rev-list", "--count", &range, "--"]).ok().and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(0);
    let branch = git::current_branch(&thread.cwd);
    let changed = loose(&thread.cwd);
    let up = git::git_readonly(&thread.cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).ok().map(|s| s.trim().to_string());
    let base_exists = thread.base.as_ref().is_some_and(|b| {
        !b.starts_with('-')
            && git::git_readonly(&thread.cwd, &["rev-parse", "--verify", "--quiet", &format!("{b}^{{commit}}")]).is_ok()
    });
    let base_missing = thread.base.is_some() && !base_exists;
    let ahead = if base_exists { thread.base.as_ref().map(|b| count(format!("{b}..HEAD"))) } else { None };
    let behind = if base_exists { thread.base.as_ref().map(|b| count(format!("HEAD..{b}"))) } else { None };
    let mut val = json!({
        "git": true,
        "branch": branch,
        "base": thread.base,
        "changed": changed,
        "ahead": ahead,
        "behind": behind,
        "unpushed": up.as_ref().map(|u| count(format!("{u}..HEAD"))),
        "remote": git::remotes(&thread.cwd).ok().and_then(|r| r.first().map(|r| r.0.clone())),
        "pr": thread.pr,
    });
    if base_missing {
        val["base_missing"] = json!(true);
    }
    val
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Commit {
    pub message: String,
    /// The files to commit; those this thread changed when empty.
    pub paths: Vec<String>,
    /// Commit everything loose in the folder, also what is not the thread's.
    pub all: bool,
    /// Amend the last commit instead of making a new one.
    pub amend: bool,
}

pub(super) fn mid_operation_name(gdir: &Path) -> Option<&'static str> {
    if gdir.join("rebase-merge").exists() || gdir.join("rebase-apply").exists() {
        Some("rebase")
    } else if gdir.join("CHERRY_PICK_HEAD").exists() {
        Some("cherry-pick")
    } else if gdir.join("REVERT_HEAD").exists() {
        Some("revert")
    } else {
        None
    }
}

pub(super) fn restore_index_backup(real_index: &Option<PathBuf>, backup: &Option<Vec<u8>>) {
    let Some(idx_path) = real_index else { return };
    match backup {
        Some(bytes) => {
            let tmp = idx_path.with_file_name(format!(
                "index.tm-restore-{}-{}",
                std::process::id(),
                crate::secret::random_hex(3).unwrap_or_else(|_| "0".into())
            ));
            if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, idx_path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
        None => {
            let _ = std::fs::remove_file(idx_path);
        }
    }
}

/// What to stage, and the `git commit` that goes with it.
pub(super) struct PreparedCommit {
    pub to_stage: Vec<String>,
    pub args: Vec<String>,
}

/// Look whether a commit can be made, and choose exactly what goes into it. `None` when nothing is left to commit.
pub(super) fn prepare_commit(thread: &Thread, commit: &Commit) -> anyhow::Result<Option<PreparedCommit>> {
    let gdir = git::git_dir_path(&thread.cwd);
    if let Some(op) = mid_operation_name(&gdir) {
        bail!("Cannot commit while a {op} is in progress.");
    }
    git::require_identity(&thread.cwd)?;
    let merging = gdir.join("MERGE_HEAD").exists();
    if commit.amend {
        if merging {
            bail!("Cannot amend while a merge is in progress.");
        }
        super::scopes::amend_allowed(thread)?;
    }
    let said = commit.message.trim();
    let message = if said.is_empty() { thread.title.as_str() } else { said };
    let dirty = loose(&thread.cwd);
    let to_stage: Vec<String> = if commit.all {
        dirty
    } else {
        let paths: Vec<String> = if commit.paths.is_empty() {
            diff(thread, None, None).files.into_iter().map(|f| f.path).collect()
        } else {
            commit.paths.clone()
        };
        if paths.iter().any(|p| !git::safe_rel(p)) {
            bail!("a path leaves the project");
        }
        if merging {
            let allowed: HashSet<&str> = paths.iter().map(String::as_str).collect();
            let wt_dirty = unstaged_or_untracked(&thread.cwd);
            let unrelated: Vec<&str> = wt_dirty.iter().map(String::as_str).filter(|p| !allowed.contains(p)).collect();
            if !unrelated.is_empty() {
                bail!("Cannot commit the merge because unrelated files have uncommitted changes: {}.", unrelated.join(", "));
            }
        }
        paths.into_iter().filter(|p| dirty.contains(p)).collect()
    };
    // New words alone are enough to amend, and a merge may have nothing left but itself.
    if to_stage.is_empty() && !merging && !(commit.amend && !said.is_empty()) {
        return Ok(None);
    }
    let mut args: Vec<String> = ["--literal-pathspecs", "commit"].map(str::to_string).to_vec();
    if commit.amend {
        args.push("--amend".into());
    }
    if commit.amend && said.is_empty() {
        args.push("--no-edit".into());
    } else {
        args.extend(["-m".into(), message.into()]);
    }
    if !merging && !commit.all {
        // What the person has staged for a commit of their own stays staged.
        args.push("--only".into());
        if !to_stage.is_empty() {
            args.push("--".into());
            args.extend(to_stage.iter().cloned());
        }
    }
    Ok(Some(PreparedCommit { to_stage, args }))
}

/// Commit what the thread changed, and nothing else that lies around in the folder.
pub fn commit(thread: &Thread, commit: &Commit) -> anyhow::Result<String> {
    let Some(plan) = prepare_commit(thread, commit)? else {
        bail!("nothing of this thread is left to commit");
    };
    let to_stage: Vec<&str> = plan.to_stage.iter().map(String::as_str).collect();

    // Back up the real index so a failing hook, signing failure, or add error leaves it byte-for-byte intact.
    let real_index = git::git_path(&thread.cwd, "index");
    let index_backup = real_index.as_ref().and_then(|p| std::fs::read(p).ok());

    let res: anyhow::Result<()> = (|| {
        if !to_stage.is_empty() {
            let add_args = [&["--literal-pathspecs", "add", "--"], to_stage.as_slice()].concat();
            let out = git::run_git_timeout(&thread.cwd, &add_args, &[], git::TIMEOUT_DEFAULT)?;
            if !out.status.success() {
                bail!("git add failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
            }
        }
        let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
        let out = git::run_git_timeout(&thread.cwd, &args, &[], git::TIMEOUT_COMMIT)?;
        if !out.status.success() {
            let detail = git::tail_output(&out.stdout, &out.stderr, 2048);
            if detail.is_empty() {
                bail!("git commit failed");
            }
            bail!("{detail}");
        }
        Ok(())
    })();

    if let Err(err) = res {
        restore_index_backup(&real_index, &index_backup);
        return Err(err);
    }
    git::head(&thread.cwd)
}

/// Bring the thread's branch into the branch it came from, in the project the person has open.
pub fn merge(thread: &Thread) -> anyhow::Result<()> {
    let (branch, base) = (thread.branch.as_deref().context("this thread works in the project itself")?, thread.base.as_deref().context("the thread does not know its branch")?);
    if super::scopes::remote_branch_parts(&thread.cwd, base).is_some() {
        bail!("This thread is based on remote branch `{base}`. Open a pull request to bring its changes in.");
    }
    let project_top = git::repo_root(&thread.project).unwrap_or_else(|| thread.project.clone());
    let gdir = git::git_dir_path(&project_top);
    if gdir.join("MERGE_HEAD").exists() {
        bail!("The project has a merge in progress. Finish or abort it before merging.");
    }
    if let Some(op) = mid_operation_name(&gdir) {
        bail!("The project has a {op} in progress. Finish or abort it before merging.");
    }
    let here = git::current_branch(&project_top);
    if here.as_deref() != Some(base) {
        bail!("the project is on `{}`, and this work goes to `{base}`. Switch the project to `{base}` first.", here.unwrap_or_else(|| "no branch".into()));
    }
    if !loose(&project_top).is_empty() {
        bail!("The project has uncommitted changes. Commit or stash them before merging.");
    }
    git::require_identity(&project_top)?;
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }

    let ff = git::run_git_timeout(&project_top, &["merge", "--ff-only", "--quiet", branch], &[], git::TIMEOUT_COMMIT)?;
    if ff.status.success() {
        return Ok(());
    }
    let msg = format!("taskmaster: merge {branch}");
    let out = git::run_git_timeout(&project_top, &["merge", "--no-edit", "--quiet", "-m", &msg, branch], &[], git::TIMEOUT_COMMIT)?;
    if out.status.success() {
        return Ok(());
    }
    let conflicts = git::git_readonly(&project_top, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    let has_conflicts = !conflicts.trim().is_empty();
    let reason = git::tail_output(&out.stdout, &out.stderr, 2048);
    if gdir.join("MERGE_HEAD").exists() {
        let _ = git::git(&project_top, &["merge", "--abort"]);
    }
    if has_conflicts {
        bail!("`{branch}` does not go into `{base}` cleanly. Nothing was changed. Ask the agent to bring `{base}` into its branch and settle the conflicts.");
    }
    if reason.is_empty() {
        bail!("Could not merge `{branch}` into `{base}`.");
    }
    bail!("Could not merge `{branch}` into `{base}`: {reason}");
}

/// Bring what is new on the base branch into the thread's branch. Conflicts stay in the files for the agent. Also says
/// which commit of the base that was.
pub fn update(thread: &Thread) -> anyhow::Result<(bool, String)> {
    let base = thread.base.as_deref().context("this thread works in the project itself")?;
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }
    git::require_identity(&thread.cwd)?;
    if base.starts_with('-') {
        bail!("that is not a branch");
    }
    if let Some((remote, remote_branch)) = super::scopes::remote_branch_parts(&thread.cwd, base) {
        let _ = super::scopes::fetch_branch(&thread.cwd, &remote, &remote_branch);
    }
    let at = commit_at(&thread.cwd, &format!("{base}^{{commit}}")).with_context(|| format!("`{base}` is not there any more"))?;
    if git::git(&thread.cwd, &["merge", "--no-edit", base]).is_ok() {
        return Ok((true, at));
    }
    let left = git::git_readonly(&thread.cwd, &["diff", "--name-only", "--diff-filter=U"])?;
    if left.trim().is_empty() {
        bail!("`{base}` could not be brought in");
    }
    Ok((false, at))
}

fn gh_bin(bin: &str, cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let mut cmd = Command::new(bin);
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

/// Prefer the branch's configured upstream remote, then `origin`, then the first remote.
pub(crate) fn pick_push_remote(cwd: &Path, branch: &str) -> anyhow::Result<String> {
    if let Ok(up) = git::git_readonly(cwd, &["config", "--get", &format!("branch.{branch}.remote")]) {
        let up = up.trim();
        if !up.is_empty() {
            return Ok(up.to_string());
        }
    }
    let remotes = git::remotes(cwd)?;
    if let Some((name, _)) = remotes.iter().find(|(n, _)| n == "origin") {
        return Ok(name.clone());
    }
    remotes.first().map(|r| r.0.clone()).context("the project has no remote to push to")
}

pub(super) fn gh_program() -> String {
    std::env::var("TASKMASTER_GH").unwrap_or_else(|_| "gh".into())
}

pub(super) fn pr_create_args(thread: &Thread, branch: &str, base: &str, title: &str, body: &str, draft: bool) -> Vec<String> {
    let title = if title.trim().is_empty() { thread.title.as_str() } else { title.trim() };
    let mut args = vec![
        "pr".into(),
        "create".into(),
        "--head".into(),
        branch.into(),
        "--title".into(),
        title.into(),
        "--body".into(),
        body.into(),
    ];
    // GitHub knows its branches without the name this computer has for the server.
    let base = super::scopes::remote_branch_parts(&thread.cwd, base).map_or_else(|| base.to_string(), |(_, branch)| branch);
    if !base.is_empty() {
        args.extend(["--base".into(), base]);
    }
    if draft {
        args.push("--draft".into());
    }
    args
}

pub(super) fn parse_pr_url(out: &str) -> anyhow::Result<String> {
    out.lines()
        .rev()
        .find(|l| l.starts_with("https://"))
        .map(str::to_string)
        .context("GitHub did not say where the pull request is")
}

/// Push the thread's branch and open a pull request for it. Called only when the person pressed the button.
pub fn pull_request(thread: &Thread, title: &str, body: &str, draft: bool) -> anyhow::Result<String> {
    pull_request_with_gh(thread, title, body, draft, &gh_program())
}

pub(crate) fn pull_request_with_gh(thread: &Thread, title: &str, body: &str, draft: bool, gh_program: &str) -> anyhow::Result<String> {
    let branch = git::current_branch(&thread.cwd).context("there is no branch to push")?;
    let base = thread.base.clone().unwrap_or_default();
    if thread.branch.is_none() || branch == base {
        bail!("a pull request needs a thread on a branch of its own");
    }
    if !loose(&thread.cwd).is_empty() {
        bail!("commit the changes of this thread first");
    }
    let remote = pick_push_remote(&thread.cwd, &branch)?;
    // Check `gh` is installed and signed in before pushing anything to the remote.
    if let Err(err) = gh_bin(gh_program, &thread.cwd, &["auth", "status"]) {
        let msg = err.to_string();
        if msg.contains("not installed") || msg.contains("timed out") {
            return Err(err);
        }
        bail!("GitHub's program `gh` is not signed in. Run `gh auth login` first.");
    }
    git::push(&thread.cwd, &remote, &branch, None)?;
    if let Some(pr) = &thread.pr {
        return Ok(pr.clone());
    }
    let args = pr_create_args(thread, &branch, &base, title, body, draft);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = gh_bin(gh_program, &thread.cwd, &arg_refs)?;
    parse_pr_url(&out)
}

/// Unlink borrowed dependency symlinks (`node_modules`, `.venv`, `venv`) at any depth inside
/// `dir`, without descending into symlinks or `.git`.
pub(super) fn unlink_borrowed_links(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        let path = entry.path();
        if ft.is_symlink() {
            if matches!(name.to_str(), Some("node_modules" | ".venv" | "venv")) {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        if ft.is_dir() && name != ".git" {
            unlink_borrowed_links(&path);
        }
    }
}

/// Remove a thread's own folder and its saved files. Work that is nowhere else is kept unless `sure`.
pub fn clear(thread: &Thread, sure: bool) -> anyhow::Result<()> {
    let proj_top = git::repo_root(&thread.project).unwrap_or_else(|| thread.project.clone());
    if let Some(branch) = &thread.branch
        && thread.cwd.is_dir()
    {
        if !sure {
            if !loose(&thread.cwd).is_empty() {
                bail!("this thread has changes that are not committed");
            }
            // With a pull request the work is on the server, as far as it was pushed.
            let base = if thread.pr.is_some() { "@{upstream}" } else { thread.base.as_deref().unwrap_or("HEAD") };
            let left = git::git_readonly(&thread.cwd, &["rev-list", "--count", &format!("{base}..HEAD"), "--"]).unwrap_or_default();
            if !matches!(left.trim(), "0" | "") && thread.pr.is_some() {
                bail!("`{branch}` has commits that are not pushed yet");
            }
            if left.trim() != "0" && thread.pr.is_none() {
                bail!("`{branch}` has commits that are not in `{base}` yet");
            }
        }
        let wt_root = git::repo_root(&thread.cwd).unwrap_or_else(|| thread.cwd.clone());
        // Installed packages are borrowed through links, which are not work.
        unlink_borrowed_links(&wt_root);
        git::remove_worktree(&proj_top, &wt_root)?;
        // The branch itself stays when its commits are nowhere else, even when the person is sure: git can still find them.
        // One that was not made here is the person's.
        if branch.starts_with("tm/") {
            let _ = git::git(&proj_top, &["branch", "-d", branch]);
        }
    }
    checkpoints::prune_run(&proj_top, &thread.id);
    checkpoints::prune_run(&proj_top, &undo_of(thread));
    checkpoints::prune_run(&proj_top, &now_of(&thread.id));
    Ok(())
}
