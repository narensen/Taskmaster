//! Diff scopes, commit history, branches, switching, fetching, and moving a thread to its own branch.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::work::{
    self, DIFF, Diffed, Touched, check_continuation, commit_at, ends, files_now, loose, safe_commit,
    strip_prefix_str, unlink_borrowed_links,
};
use super::Thread;
use crate::{checkpoints, git};

/// Git's well-known empty tree object SHA-1, used when a repository has no commits yet
/// or when diffing a root commit against nothing.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Network fetch timeout for new threads and branch updates.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

const MAX_CONTEXT: usize = 100_000;
const COMMITS_PAGE: usize = 50;
const MAX_BRANCHES: usize = 500;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    #[default]
    Thread,
    Loose,
    Branch,
    Commit,
}

#[derive(Debug, Clone, Default)]
pub struct DiffOpts {
    pub of: DiffScope,
    pub rev: Option<String>,
    pub turn: Option<usize>,
    pub path: Option<String>,
    pub space: bool,
    pub around: usize,
}

impl DiffOpts {
    pub fn thread(turn: Option<usize>, path: Option<&str>) -> Self {
        Self {
            of: DiffScope::Thread,
            rev: None,
            turn,
            path: path.map(str::to_string),
            space: false,
            around: 3,
        }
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

/// Snapshot the working tree (staged, unstaged, and non-ignored untracked files <= 50 MiB)
/// into a git tree object using a temporary `GIT_INDEX_FILE`. Never touches the real index.
fn snapshot_worktree(top: &Path) -> anyhow::Result<String> {
    let rand = crate::secret::random_hex(4).unwrap_or_else(|_| "0".into());
    let real_index = git::git_path(top, "index");
    let idx_dir = real_index
        .as_deref()
        .and_then(|p| p.parent())
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let tmp_idx = idx_dir.join(format!("tm-scope-{}-{rand}.idx", std::process::id()));
    let _ = std::fs::remove_file(&tmp_idx);
    let _guard = TmpIndex(tmp_idx.clone());

    if let Some(ref real) = real_index
        && real.is_file()
    {
        let age = std::fs::metadata(real).and_then(|m| m.modified());
        let _ = std::fs::copy(real, &tmp_idx);
        if let (Ok(age), Ok(copy)) = (age, std::fs::File::options().write(true).open(&tmp_idx)) {
            let _ = copy.set_modified(age);
        }
    }

    let idx_str = tmp_idx.to_string_lossy().into_owned();
    let idx_env = [("GIT_INDEX_FILE", idx_str.as_str())];

    let out = git::run_git_timeout(
        top,
        &["-c", "core.fsmonitor=false", "-c", "splitIndex.sharedIndexExpire=never", "add", "-u"],
        &idx_env,
        git::TIMEOUT_DEFAULT,
    )?;
    if !out.status.success() {
        bail!("git add -u failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
    }

    let untracked_raw = git::git_bytes_readonly(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut small_untracked = Vec::new();
    for entry in untracked_raw.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        #[cfg(unix)]
        let rel_path = {
            use std::os::unix::ffi::OsStrExt;
            Path::new(std::ffi::OsStr::from_bytes(entry))
        };
        #[cfg(not(unix))]
        let rel_path_owned = PathBuf::from(String::from_utf8_lossy(entry).into_owned());
        #[cfg(not(unix))]
        let rel_path = rel_path_owned.as_path();

        let full = top.join(rel_path);
        if let Ok(meta) = std::fs::symlink_metadata(&full)
            && meta.file_type().is_file()
            && meta.len() > checkpoints::MAX_UNTRACKED_BYTES
        {
            continue;
        }
        small_untracked.extend_from_slice(entry);
        small_untracked.push(0);
    }
    if !small_untracked.is_empty() {
        let out = git::run_git_with_stdin(
            top,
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

    let out = git::run_git_timeout(
        top,
        &["-c", "core.fsmonitor=false", "-c", "splitIndex.sharedIndexExpire=never", "write-tree"],
        &idx_env,
        git::TIMEOUT_DEFAULT,
    )?;
    if !out.status.success() {
        bail!("git write-tree failed: {}", git::tail_output(&out.stdout, &out.stderr, 2048));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn safe_rev(rev: &str) -> bool {
    !rev.is_empty()
        && rev.len() <= 256
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-.+".contains(&b))
}

fn resolve_commit(cwd: &Path, rev: &str) -> Option<String> {
    let rev = rev.trim();
    if !safe_rev(rev) {
        return None;
    }
    commit_at(cwd, &format!("{rev}^{{commit}}"))
}

fn resolve_tree(cwd: &Path, rev: &str) -> String {
    if rev == EMPTY_TREE {
        return EMPTY_TREE.to_string();
    }
    commit_at(cwd, &format!("{rev}^{{tree}}")).unwrap_or_else(|| rev.to_string())
}

fn compute_mark(cwd: &Path, a: &str, b: &str, opts: &DiffOpts, renames: bool) -> String {
    let ta = resolve_tree(cwd, a);
    let tb = resolve_tree(cwd, b);
    let mut h = Sha256::new();
    h.update(ta.as_bytes());
    h.update(b"\0");
    h.update(tb.as_bytes());
    h.update(b"\0");
    h.update(if opts.space { b"1" } else { b"0" });
    h.update(b"\0");
    h.update(opts.around.to_string().as_bytes());
    h.update(b"\0");
    h.update(if renames { b"1" } else { b"0" });
    h.update(b"\0");
    if let Some(p) = &opts.path {
        h.update(p.as_bytes());
    }
    let digest = h.finalize();
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Collect changed files with `status`, `was`, `added`, `removed`, `binary` in two git calls
/// (`--name-status` without `-w` so whitespace-only files stay in `files` as 0/0, plus `--numstat`).
/// Cost: 2 git calls per diff request regardless of file count.
pub(super) fn files_detailed(
    cwd: &Path,
    a: &str,
    b: &str,
    renames: bool,
    ignore_space: bool,
) -> Vec<Touched> {
    if a == b || !safe_commit(a) || !safe_commit(b) {
        return Vec::new();
    }
    let Some((top, prefix)) = git::repo_prefix(cwd) else {
        return Vec::new();
    };
    let scope = prefix.trim_end_matches('/');

    // 1. --name-status (never -w, so whitespace-only files are preserved with 0/0).
    let mut ns_args = vec!["diff", "--name-status", "-z"];
    ns_args.push(if renames { "-M" } else { "--no-renames" });
    ns_args.push(a);
    ns_args.push(b);
    ns_args.push("--");
    if !scope.is_empty() {
        ns_args.push(scope);
    }
    let ns_raw = git::git_readonly(&top, &ns_args).unwrap_or_default();

    let mut entries: Vec<Touched> = Vec::new();
    let mut tokens = ns_raw.split('\0').filter(|s| !s.is_empty());
    while let Some(code) = tokens.next() {
        let first = code.as_bytes().first().copied().unwrap_or(b'M');
        if first == b'R' || first == b'C' {
            let Some(old_raw) = tokens.next() else { break };
            let Some(new_raw) = tokens.next() else { break };
            let Some(new_rel) = strip_prefix_str(new_raw, &prefix) else { continue };
            if git::is_artifact(new_rel) {
                continue;
            }
            let old_rel = strip_prefix_str(old_raw, &prefix).map(str::to_string);
            let (status, was) = if first == b'R' && old_rel.is_some() {
                ("renamed".to_string(), old_rel)
            } else {
                ("added".to_string(), None)
            };
            entries.push(Touched {
                path: new_rel.to_string(),
                added: 0,
                removed: 0,
                status,
                was,
                binary: false,
            });
        } else {
            let Some(path_raw) = tokens.next() else { break };
            let Some(rel) = strip_prefix_str(path_raw, &prefix) else { continue };
            if git::is_artifact(rel) {
                continue;
            }
            let status = match first {
                b'A' => "added",
                b'D' => "deleted",
                _ => "changed",
            };
            entries.push(Touched {
                path: rel.to_string(),
                added: 0,
                removed: 0,
                status: status.to_string(),
                was: None,
                binary: false,
            });
        }
    }

    if entries.is_empty() {
        return entries;
    }

    // 2. --numstat (with -w when ignore_space is set) to populate added/removed/binary.
    let mut st_args = vec!["diff", "--numstat", "-z"];
    st_args.push(if renames { "-M" } else { "--no-renames" });
    if ignore_space {
        st_args.push("-w");
    }
    st_args.push(a);
    st_args.push(b);
    st_args.push("--");
    if !scope.is_empty() {
        st_args.push(scope);
    }
    let st_raw = git::git_readonly(&top, &st_args).unwrap_or_default();

    let mut stats: HashMap<String, (usize, usize, bool)> = HashMap::new();
    let mut st_tokens = st_raw.split('\0');
    while let Some(tok) = st_tokens.next() {
        if tok.is_empty() {
            continue;
        }
        let mut parts = tok.splitn(3, '\t');
        let (Some(add_s), Some(rem_s), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let binary = add_s == "-" && rem_s == "-";
        let added = if binary { 0 } else { add_s.parse().unwrap_or(0) };
        let removed = if binary { 0 } else { rem_s.parse().unwrap_or(0) };
        let raw_path = if rest.is_empty() {
            // Rename format under -z: `<add>\t<rem>\t\0<old>\0<new>\0`
            let _old = st_tokens.next();
            match st_tokens.next() {
                Some(new_p) if !new_p.is_empty() => new_p,
                _ => continue,
            }
        } else {
            rest
        };
        if let Some(rel) = strip_prefix_str(raw_path, &prefix) {
            stats.insert(rel.to_string(), (added, removed, binary));
        }
    }

    for entry in &mut entries {
        if let Some(&(added, removed, binary)) = stats.get(&entry.path) {
            entry.added = added;
            entry.removed = removed;
            entry.binary = binary;
        }
    }
    entries
}

fn nothing(why: &str) -> Diffed {
    Diffed {
        files: Vec::new(),
        patch: String::new(),
        cut: false,
        why: Some(why.into()),
        mark: String::new(),
    }
}

/// Diff a thread across any supported scope (`thread`, `loose`, `branch`, `commit`).
pub fn diff_with_opts(thread: &Thread, opts: &DiffOpts) -> Diffed {
    if let Some(ref p) = opts.path
        && !git::safe_rel(p)
    {
        return nothing("That path leaves the project.");
    }
    if !git::in_repo(&thread.cwd) {
        return nothing("This folder is not a git repository, so changes cannot be shown or taken back.");
    }
    let Some((top, _)) = git::repo_prefix(&thread.cwd) else {
        return nothing("This folder is not a git repository, so changes cannot be shown or taken back.");
    };

    let (a, b, renames, files) = match opts.of {
        DiffScope::Thread => {
            if thread.turns == 0 {
                return nothing("Nothing has happened yet.");
            }
            if let (None, Some(began)) = (opts.turn, &thread.began) {
                // A folder of its own: what is in it and not in that commit is the thread's.
                let now = match snapshot_worktree(&top) {
                    Ok(tree) => tree,
                    Err(err) => return nothing(&format!("Could not read the files: {err}")),
                };
                let mut files = files_detailed(&thread.cwd, began, &now, false, opts.space);
                files.retain(|f| !thread.theirs.contains(&f.path));
                return patch_of(thread, opts, began.clone(), now, false, files);
            }
            let (a, b) = match opts.turn {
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
                            return nothing(&format!(
                                "The thread crossed from branch `{ab}` to `{bb}`, so its whole diff cannot be shown."
                            ));
                        }
                        if let (Some(ah), Some(bh)) = (
                            commit_at(&thread.cwd, &format!("{a}^1")),
                            commit_at(&thread.cwd, &format!("{b}^1")),
                        ) && !checkpoints::is_ancestor(&thread.cwd, &ah, &bh)
                        {
                            return nothing(
                                "Git history was rewritten during this thread, so its whole diff cannot be shown.",
                            );
                        }
                        (a, b)
                    }
                    None => return nothing("The files were not saved before this thread began."),
                },
            };
            let (b_end, allowed_paths): (String, Option<HashSet<String>>) = if opts.turn.is_some() {
                (b, None)
            } else {
                let (now, left) = files_now(&thread.cwd, &thread.id, thread.turns, &a, &b);
                let set = left.into_iter().map(|f| f.path).collect();
                (now, Some(set))
            };
            let mut files = files_detailed(&thread.cwd, &a, &b_end, false, opts.space);
            if let Some(allowed) = allowed_paths {
                files.retain(|f| allowed.contains(&f.path) && !thread.theirs.contains(&f.path));
            }
            (a, b_end, false, files)
        }
        DiffScope::Loose => {
            let work_tree = match snapshot_worktree(&top) {
                Ok(t) => t,
                Err(err) => return nothing(&format!("Could not read uncommitted changes: {err}")),
            };
            let base = commit_at(&top, "HEAD").unwrap_or_else(|| EMPTY_TREE.to_string());
            let files = files_detailed(&thread.cwd, &base, &work_tree, true, opts.space);
            (base, work_tree, true, files)
        }
        DiffScope::Branch => {
            let target = opts
                .rev
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(thread.base.as_deref());
            let Some(target) = target else {
                return nothing("No base branch is set for this thread.");
            };
            let Some(target_sha) = resolve_commit(&top, target) else {
                return nothing(&format!("Could not find revision `{target}`."));
            };
            let Some(head_sha) = commit_at(&top, "HEAD") else {
                return nothing("This repository has no commits yet.");
            };
            let Ok(mb_raw) = git::git_readonly(&top, &["merge-base", &target_sha, &head_sha]) else {
                return nothing(&format!("No common history between `{target}` and the current branch."));
            };
            let merge_base = mb_raw.trim().to_string();
            let work_tree = match snapshot_worktree(&top) {
                Ok(t) => t,
                Err(err) => return nothing(&format!("Could not read uncommitted changes: {err}")),
            };
            let files = files_detailed(&thread.cwd, &merge_base, &work_tree, true, opts.space);
            (merge_base, work_tree, true, files)
        }
        DiffScope::Commit => {
            let rev = opts.rev.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("HEAD");
            let Some(commit_sha) = resolve_commit(&top, rev) else {
                return nothing(&format!("Could not find commit `{rev}`."));
            };
            let parent = commit_at(&top, &format!("{commit_sha}^1")).unwrap_or_else(|| EMPTY_TREE.to_string());
            let files = files_detailed(&thread.cwd, &parent, &commit_sha, true, opts.space);
            (parent, commit_sha, true, files)
        }
    };

    patch_of(thread, opts, a, b, renames, files)
}

fn patch_of(thread: &Thread, opts: &DiffOpts, a: String, b: String, renames: bool, files: Vec<Touched>) -> Diffed {
    let around = opts.around.min(MAX_CONTEXT);
    let mut effective_opts = opts.clone();
    effective_opts.around = around;
    let mark = compute_mark(&thread.cwd, &a, &b, &effective_opts, renames);

    let wanted: Vec<&str> = match opts.path.as_deref() {
        Some(path) => {
            // For a renamed file asked by its new path, pass both old and new paths so git emits the rename patch.
            if let Some(entry) = files.iter().find(|f| f.path == path)
                && let Some(ref was) = entry.was
            {
                vec![was.as_str(), path]
            } else {
                vec![path]
            }
        }
        None => {
            let mut list: Vec<&str> = Vec::with_capacity(files.len());
            for f in &files {
                if let Some(ref was) = f.was {
                    list.push(was.as_str());
                }
                list.push(f.path.as_str());
            }
            list
        }
    };

    if wanted.is_empty() {
        return Diffed { files, patch: String::new(), cut: false, why: None, mark };
    }

    let u_flag = format!("-U{around}");
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--relative",
        "--no-color",
        "--no-ext-diff",
        if renames { "-M" } else { "--no-renames" },
        u_flag.as_str(),
    ];
    if opts.space {
        args.push("-w");
    }
    args.push(a.as_str());
    args.push(b.as_str());
    args.push("--");
    args.extend(wanted);

    let mut patch = git::git_readonly(&thread.cwd, &args).unwrap_or_default();
    let cut = opts.path.is_none() && patch.len() > DIFF;
    if cut {
        let mut end = DIFF;
        while !patch.is_char_boundary(end) {
            end -= 1;
        }
        let end = patch[..end].rfind("\ndiff --git ").unwrap_or(end);
        patch.truncate(end);
    }
    Diffed { files, patch, cut, why: None, mark }
}

// ---------------------------------------------------------------------------
// Item 2: Commit history
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct CommitEntry {
    pub id: String,
    pub short: String,
    pub title: String,
    pub body: String,
    pub who: String,
    pub at: String,
    pub ours: bool,
    pub pushed: bool,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitPage {
    pub commits: Vec<CommitEntry>,
    pub more: bool,
}

/// Recent commits on the thread's branch, newest first, 50 at a time.
/// Cost: 1-3 git calls per page (O(1) calls regardless of commit count).
pub fn commits(thread: &Thread, before: Option<&str>) -> anyhow::Result<CommitPage> {
    if !git::in_repo(&thread.cwd) || !git::has_head(&thread.cwd) {
        return Ok(CommitPage { commits: Vec::new(), more: false });
    }
    let before = before.map(str::trim).filter(|s| !s.is_empty());
    let skip_id = if let Some(b) = before {
        let Some(sha) = resolve_commit(&thread.cwd, b) else {
            bail!("Could not find commit `{b}`.");
        };
        Some(sha)
    } else {
        None
    };

    let start = skip_id.as_deref().unwrap_or("HEAD");
    // Ask for 1 extra to detect `more`, plus 1 when skipping `before` itself.
    let ask = COMMITS_PAGE + 1 + usize::from(skip_id.is_some());
    let ask_s = ask.to_string();
    let out = git::git_readonly(
        &thread.cwd,
        &[
            "log",
            "-n",
            &ask_s,
            "--diff-merges=first-parent",
            "--numstat",
            "--format=%x1e%H%x1f%h%x1f%s%x1f%b%x1f%an%x1f%aI%x1d",
            start,
            "--",
        ],
    )?;

    let mut list: Vec<CommitEntry> = Vec::new();
    for rec in out.split('\x1e').filter(|s| !s.is_empty()) {
        let Some((header, stat_part)) = rec.split_once('\x1d') else { continue };
        let mut fields = header.splitn(6, '\x1f');
        let (Some(id), Some(short), Some(title), Some(body), Some(who), Some(at)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        let id = id.trim();
        if skip_id.as_deref() == Some(id) {
            continue;
        }
        let mut added = 0usize;
        let mut removed = 0usize;
        for line in stat_part.lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(a), Some(r), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            if a != "-" && r != "-" {
                added += a.parse::<usize>().unwrap_or(0);
                removed += r.parse::<usize>().unwrap_or(0);
            }
        }
        list.push(CommitEntry {
            id: id.to_string(),
            short: short.trim().to_string(),
            title: title.to_string(),
            body: body.trim_end().to_string(),
            who: who.to_string(),
            at: at.trim().to_string(),
            ours: false,
            pushed: false,
            added,
            removed,
        });
    }

    let more = list.len() > COMMITS_PAGE;
    list.truncate(COMMITS_PAGE);

    if let Some(top_sha) = list.first().map(|c| c.id.clone()) {
        // Mark `ours`: commits not in `thread.base`.
        if let Some(base) = thread.base.as_deref().filter(|b| !b.is_empty())
            && let Some(base_sha) = resolve_commit(&thread.cwd, base)
        {
            let ours_out = git::git_readonly(
                &thread.cwd,
                &["rev-list", "--max-count=500", &top_sha, "--not", &base_sha],
            )
            .unwrap_or_default();
            let ours_set: HashSet<&str> = ours_out.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
            for c in &mut list {
                c.ours = ours_set.contains(c.id.as_str());
            }
        }

        // Mark `pushed`: commits contained in at least one remote branch.
        let unpushed_out = git::git_readonly(
            &thread.cwd,
            &["rev-list", "--max-count=500", &top_sha, "--not", "--remotes"],
        )
        .unwrap_or_default();
        let unpushed_set: HashSet<&str> = unpushed_out.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
        for c in &mut list {
            c.pushed = !unpushed_set.contains(c.id.as_str());
        }
    }

    Ok(CommitPage { commits: list, more })
}

// ---------------------------------------------------------------------------
// Item 3: Branches listing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct BranchItem {
    pub name: String,
    pub remote: bool,
    pub at: String,
    pub title: String,
    pub open_in: Option<PathBuf>,
    /// The branch on the server a local one follows.
    pub up: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchesView {
    pub now: Option<String>,
    pub main: Option<String>,
    pub items: Vec<BranchItem>,
}

/// Map local branch name -> worktree path for worktrees OTHER than `cwd`'s repo root.
/// Cost: 1 git call (`worktree list --porcelain`).
pub(super) fn other_worktree_branches(cwd: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let Some(here) = git::repo_root(cwd) else { return map };
    let here_canon = std::fs::canonicalize(&here).unwrap_or(here);
    let Ok(out) = git::git_readonly(cwd, &["worktree", "list", "--porcelain"]) else {
        return map;
    };
    let mut cur_path: Option<PathBuf> = None;
    for line in out.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            cur_path = None;
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            cur_path = Some(PathBuf::from(p.trim()));
        } else if let Some(b) = line.strip_prefix("branch refs/heads/")
            && let Some(ref wt) = cur_path
        {
            let wt_canon = std::fs::canonicalize(wt).unwrap_or_else(|_| wt.clone());
            if wt_canon != here_canon {
                map.insert(b.trim().to_string(), wt.clone());
            }
        }
    }
    map
}

fn default_branch(cwd: &Path) -> Option<String> {
    if let Ok(sym) = git::git_readonly(cwd, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]) {
        let trimmed = sym.trim();
        let name = trimmed.strip_prefix("origin/").unwrap_or(trimmed);
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    for candidate in ["main", "master"] {
        if git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{candidate}")]).is_ok() {
            return Some(candidate.to_string());
        }
    }
    None
}

/// List local and remote branches for a repository, newest first, at most 500.
/// Cost: 3 git calls total regardless of branch count.
pub fn branches(cwd: &Path) -> anyhow::Result<BranchesView> {
    if !git::in_repo(cwd) {
        return Ok(BranchesView { now: None, main: None, items: Vec::new() });
    }
    let now = git::current_branch(cwd);
    let main = default_branch(cwd);
    let open_map = other_worktree_branches(cwd);

    let out = git::git_readonly(
        cwd,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(refname:short)%09%(committerdate:iso-strict)%09%(upstream:short)%09%(contents:subject)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;

    let mut items = Vec::new();
    for line in out.lines() {
        if items.len() >= MAX_BRANCHES {
            break;
        }
        let mut parts = line.splitn(5, '\t');
        let (Some(refname), Some(short), Some(at), Some(up), Some(title)) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let remote = refname.starts_with("refs/remotes/");
        if remote && refname.ends_with("/HEAD") {
            continue;
        }
        items.push(BranchItem {
            name: short.to_string(),
            remote,
            at: at.trim().to_string(),
            title: title.to_string(),
            open_in: if remote { None } else { open_map.get(short).cloned() },
            up: Some(up.to_string()).filter(|u| !u.is_empty()),
        });
    }

    Ok(BranchesView { now, main, items })
}

// ---------------------------------------------------------------------------
// Item 4: Switch / create branch
// ---------------------------------------------------------------------------

/// Extract indented file names from git's checkout refusal output.
fn overwritten_files(stderr: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut collecting = false;
    for line in stderr.lines() {
        if line.contains("would be overwritten by checkout") {
            collecting = true;
            continue;
        }
        if collecting {
            if let Some(rest) = line.strip_prefix('\t') {
                let name = rest.trim();
                if !name.is_empty() {
                    files.push(name.to_string());
                }
            } else if !line.trim().is_empty() {
                collecting = false;
            }
        }
    }
    files
}

fn checkout_error(target: &str, out: &std::process::Output) -> anyhow::Error {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let files = overwritten_files(&stderr);
    if !files.is_empty() {
        return anyhow::anyhow!(
            "Cannot switch to `{target}` because uncommitted changes in {} would be overwritten. Commit or stash them first.",
            files.join(", ")
        );
    }
    let detail = git::tail_output(&out.stdout, &out.stderr, 1024);
    if detail.is_empty() {
        anyhow::anyhow!("Could not switch to `{target}`.")
    } else {
        anyhow::anyhow!("Could not switch to `{target}`: {detail}")
    }
}

/// If `name` resolves as a remote-tracking branch (`refs/remotes/<name>`) and not a local branch,
/// returns `(remote, branch_name)`.
pub(super) fn remote_branch_parts(cwd: &Path, name: &str) -> Option<(String, String)> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') || !name.contains('/') {
        return None;
    }
    if git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_ok() {
        return None;
    }
    if git::git_readonly(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{name}")]).is_err() {
        return None;
    }
    let remotes = git::remotes(cwd).unwrap_or_default();
    let mut best: Option<(String, String)> = None;
    for (remote, _) in remotes {
        if let Some(rest) = name.strip_prefix(&format!("{remote}/"))
            && !rest.is_empty()
            && best.as_ref().is_none_or(|(b, _)| remote.len() > b.len())
        {
            best = Some((remote, rest.to_string()));
        }
    }
    best.or_else(|| {
        name.split_once('/')
            .filter(|(r, b)| !r.is_empty() && !b.is_empty())
            .map(|(r, b)| (r.to_string(), b.to_string()))
    })
}

/// Switch `cwd` to `name`, or create `name` from `from` (or HEAD) and switch to it.
/// Returns the resulting local branch name.
pub fn switch_branch_in_dir(
    cwd: &Path,
    name: &str,
    create: bool,
    from: Option<&str>,
) -> anyhow::Result<String> {
    if !git::in_repo(cwd) {
        bail!("This folder is not a git repository.");
    }
    let name = name.trim();
    git::check_branch_name(name).map_err(|e| anyhow::anyhow!("{e}"))?;
    let open_map = other_worktree_branches(cwd);

    if create {
        if git::branch_exists(cwd, name) {
            bail!("Branch `{name}` already exists.");
        }
        let from = from.map(str::trim).filter(|s| !s.is_empty());
        let mut args = vec!["checkout", "--no-track", "-b", name];
        if let Some(start) = from {
            if resolve_commit(cwd, start).is_none() {
                bail!("Could not find starting point `{start}`.");
            }
            args.push(start);
        }
        args.push("--");
        let out = git::run_git_timeout(cwd, &args, &[], git::TIMEOUT_DEFAULT)?;
        if !out.status.success() {
            return Err(checkout_error(name, &out));
        }
        return Ok(name.to_string());
    }

    // Switching to an existing local or remote branch.
    if let Some(where_open) = open_map.get(name) {
        bail!("Branch `{name}` is already open in `{}`.", where_open.display());
    }
    if git::branch_exists(cwd, name) {
        let out = git::run_git_timeout(cwd, &["checkout", name, "--"], &[], git::TIMEOUT_DEFAULT)?;
        if !out.status.success() {
            return Err(checkout_error(name, &out));
        }
        return Ok(name.to_string());
    }

    if let Some((_, local_name)) = remote_branch_parts(cwd, name) {
        if let Some(where_open) = open_map.get(&local_name) {
            bail!("Branch `{local_name}` is already open in `{}`.", where_open.display());
        }
        let out = if git::branch_exists(cwd, &local_name) {
            git::run_git_timeout(cwd, &["checkout", &local_name, "--"], &[], git::TIMEOUT_DEFAULT)?
        } else {
            git::run_git_timeout(cwd, &["checkout", "-b", &local_name, "--track", name], &[], git::TIMEOUT_DEFAULT)?
        };
        if !out.status.success() {
            return Err(checkout_error(&local_name, &out));
        }
        return Ok(local_name);
    }

    bail!("Branch `{name}` does not exist.");
}

// ---------------------------------------------------------------------------
// Item 5: Single-branch fetch with 20s timeout
// ---------------------------------------------------------------------------

/// Fetch a single branch from its remote with a 20-second timeout.
pub(super) fn fetch_branch(top: &Path, remote: &str, branch: &str) -> anyhow::Result<()> {
    if remote.starts_with('-') || branch.starts_with('-') || remote.is_empty() || branch.is_empty() {
        bail!("Invalid remote or branch name.");
    }
    let out = git::run_git_timeout(top, &["fetch", "--quiet", remote, branch], &[], FETCH_TIMEOUT)?;
    if !out.status.success() {
        bail!("git fetch failed: {}", git::tail_output(&out.stdout, &out.stderr, 512));
    }
    Ok(())
}

/// Fetch the remote counterpart of `base` (either `origin/main` directly, or the upstream
/// of a local branch like `main`) within 20 seconds.
/// Returns `(start_ref, optional_note)`: if the fetch succeeds, `start_ref` points to the
/// fetched remote tracking ref; if it fails or times out, `start_ref` stays `base` and
/// `optional_note` explains what happened.
pub(super) fn fetch_for_base(top: &Path, base: &str) -> (String, Option<String>) {
    if let Some((remote, branch)) = remote_branch_parts(top, base) {
        return match fetch_branch(top, &remote, &branch) {
            Ok(()) => (base.to_string(), None),
            Err(err) => {
                let note = if err.to_string().contains("timed out") {
                    format!("Could not reach `{remote}` within 20 seconds; started from the local `{base}`.")
                } else {
                    format!("Could not fetch `{base}`; started from the local copy.")
                };
                (base.to_string(), Some(note))
            }
        };
    }

    // Local branch: look up its configured upstream (e.g. `origin/main`).
    let up_arg = format!("{base}@{{upstream}}");
    let Ok(up) = git::git_readonly(top, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &up_arg]) else {
        return (base.to_string(), None);
    };
    let up = up.trim().to_string();
    let Some((remote, branch)) = remote_branch_parts(top, &up) else {
        return (base.to_string(), None);
    };
    match fetch_branch(top, &remote, &branch) {
        Ok(()) => (up, None),
        Err(err) => {
            let note = if err.to_string().contains("timed out") {
                format!("Could not reach `{remote}` within 20 seconds; started from the local `{base}`.")
            } else {
                format!("Could not fetch `{up}`; started from the local `{base}`.")
            };
            (base.to_string(), Some(note))
        }
    }
}

// ---------------------------------------------------------------------------
// Item 6: Move an in-place thread to a branch in a folder of its own
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Carried {
    Deleted,
    Symlink(PathBuf),
    File { bytes: Vec<u8>, mode: u32 },
}

fn read_carried(path: &Path) -> anyhow::Result<Carried> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Carried::Deleted),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() {
        return Ok(Carried::Symlink(std::fs::read_link(path)?));
    }
    if meta.file_type().is_dir() {
        bail!("Cannot carry directory `{}`.", path.display());
    }
    let bytes = std::fs::read(path)?;
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    };
    #[cfg(not(unix))]
    let mode = 0o644;
    Ok(Carried::File { bytes, mode })
}

fn write_carried(dest: &Path, root: &Path, carried: &Carried) -> anyhow::Result<()> {
    match carried {
        Carried::Deleted => {
            if dest.symlink_metadata().is_ok() {
                std::fs::remove_file(dest)?;
                prune_empty_dirs(root, dest.parent());
            }
        }
        Carried::Symlink(target) => {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if dest.symlink_metadata().is_ok() {
                std::fs::remove_file(dest)?;
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, dest)?;
            #[cfg(not(unix))]
            std::fs::write(dest, target.to_string_lossy().as_bytes())?;
        }
        Carried::File { bytes, mode } => {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if dest.symlink_metadata().is_ok() {
                std::fs::remove_file(dest)?;
            }
            std::fs::write(dest, bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(dest, std::fs::Permissions::from_mode(*mode))?;
            }
            let _ = mode;
        }
    }
    Ok(())
}

fn prune_empty_dirs(root: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) {
            break;
        }
        if std::fs::read_dir(d).ok().and_then(|mut it| it.next()).is_some() {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn generated_branch_name(id: &str, title: &str) -> String {
    let slug: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.split('-').filter(|w| !w.is_empty()).take(6).collect::<Vec<_>>().join("-");
    let tail = id.rsplit('-').next().unwrap_or(id);
    format!("tm/{}{}", if slug.is_empty() { String::new() } else { format!("{slug}-") }, tail)
}

/// Move an in-place thread to a new branch in its own worktree, carrying over only this
/// thread's uncommitted files (copy first, verify, only then restore the project at HEAD).
pub(super) fn move_to_own_branch_fs(
    thread: &Thread,
    root: &Path,
    name: Option<&str>,
) -> anyhow::Result<(PathBuf, String, Option<String>)> {
    if thread.branch.is_some() {
        bail!("This thread already has a branch of its own.");
    }
    let Some((top, prefix)) = git::repo_prefix(&thread.cwd) else {
        bail!("A branch of its own needs a git project with at least one commit.");
    };
    if !git::has_head(&top) {
        bail!("A branch of its own needs a git project with at least one commit.");
    }

    let branch = match name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            git::check_branch_name(custom).map_err(|e| anyhow::anyhow!("{e}"))?;
            if git::branch_exists(&top, custom) {
                bail!("Branch `{custom}` already exists.");
            }
            custom.to_string()
        }
        None => {
            let candidate = generated_branch_name(&thread.id, &thread.title);
            if git::branch_exists(&top, &candidate) {
                format!("{candidate}-{}", crate::secret::random_hex(2).unwrap_or_else(|_| "1".into()))
            } else {
                candidate
            }
        }
    };
    let from_branch = git::current_branch(&top);

    // Determine this thread's own uncommitted files (same selection as `commit`).
    let thread_paths: Vec<String> = if thread.turns > 0 {
        let dirty: HashSet<String> = loose(&thread.cwd).into_iter().collect();
        work::diff(thread, None, None)
            .files
            .into_iter()
            .map(|f| f.path)
            .filter(|p| dirty.contains(p))
            .collect()
    } else {
        Vec::new()
    };
    for p in &thread_paths {
        if !git::safe_rel(p) {
            bail!("A path leaves the project.");
        }
    }

    let mut tree = root.join("trees").join(&thread.id);
    if tree.exists() {
        let suffix = crate::secret::random_hex(3).unwrap_or_else(|_| "1".into());
        tree = root.join("trees").join(format!("{}-{suffix}", thread.id));
    }
    std::fs::create_dir_all(root.join("trees"))?;
    git::open_branch(&top, &tree, &branch, "HEAD")?;

    let rollback = |top: &Path, tree: &Path, branch: &str| {
        unlink_borrowed_links(tree);
        let _ = git::remove_worktree(top, tree);
        let _ = git::git(top, &["branch", "-D", branch]);
    };

    let setup_res: anyhow::Result<(PathBuf, Vec<(String, Carried)>)> = (|| {
        git::borrow_node_modules(&top, &tree);
        let new_cwd = if prefix.is_empty() {
            tree.clone()
        } else {
            let sub = tree.join(prefix.trim_end_matches('/'));
            std::fs::create_dir_all(&sub)?;
            git::borrow_node_modules(&thread.cwd, &sub);
            sub
        };

        // 1. Copy every thread file to the new worktree.
        let mut snapshots: Vec<(String, Carried)> = Vec::with_capacity(thread_paths.len());
        for rel in &thread_paths {
            let carried = read_carried(&thread.cwd.join(rel))?;
            write_carried(&new_cwd.join(rel), &new_cwd, &carried)?;
            snapshots.push((rel.clone(), carried));
        }

        // 2. Verify every copied file in the new worktree matches what was copied.
        for (rel, carried) in &snapshots {
            let actual = read_carried(&new_cwd.join(rel))?;
            if actual != *carried {
                bail!("Verification failed for `{rel}` in the new worktree.");
            }
        }

        Ok((new_cwd, snapshots))
    })();

    let (new_cwd, snapshots) = match setup_res {
        Ok(ok) => ok,
        Err(err) => {
            rollback(&top, &tree, &branch);
            return Err(err);
        }
    };

    // 3. Clean up the project ONLY for carried files that still match what was copied.
    if !snapshots.is_empty() {
        // Check which carried paths exist in HEAD in one ls-tree call.
        let mut ls_args = vec!["--literal-pathspecs", "ls-tree", "-r", "--name-only", "-z", "HEAD", "--"];
        let repo_paths: Vec<String> = snapshots.iter().map(|(rel, _)| format!("{prefix}{rel}")).collect();
        for rp in &repo_paths {
            ls_args.push(rp.as_str());
        }
        let in_head_raw = git::git_readonly(&top, &ls_args).unwrap_or_default();
        let in_head: HashSet<&str> = in_head_raw.split('\0').filter(|s| !s.is_empty()).collect();

        let mut checkout_from_head: Vec<String> = Vec::new();
        let mut remove_added: Vec<(String, String)> = Vec::new();

        for ((rel, carried), rp) in snapshots.iter().zip(repo_paths.iter()) {
            let Ok(now) = read_carried(&thread.cwd.join(rel)) else { continue };
            if now != *carried {
                // Changed concurrently in the project; leave the project copy alone.
                continue;
            }
            if in_head.contains(rp.as_str()) {
                checkout_from_head.push(rp.clone());
            } else {
                remove_added.push((rel.clone(), rp.clone()));
            }
        }

        if !checkout_from_head.is_empty() {
            let mut args: Vec<&str> = vec!["--literal-pathspecs", "checkout", "HEAD", "--"];
            for rp in &checkout_from_head {
                args.push(rp.as_str());
            }
            let _ = git::run_git_timeout(&top, &args, &[], git::TIMEOUT_DEFAULT);
        }

        if !remove_added.is_empty() {
            let mut rm_args: Vec<&str> = vec!["--literal-pathspecs", "rm", "--cached", "--quiet", "--ignore-unmatch", "--"];
            for (_, rp) in &remove_added {
                rm_args.push(rp.as_str());
            }
            let _ = git::run_git_timeout(&top, &rm_args, &[], git::TIMEOUT_DEFAULT);
            for (rel, _) in &remove_added {
                let full = thread.cwd.join(rel);
                if full.symlink_metadata().is_ok() {
                    let _ = std::fs::remove_file(&full);
                    prune_empty_dirs(&thread.cwd, full.parent());
                }
            }
        }
    }

    Ok((new_cwd, branch, from_branch))
}

// ---------------------------------------------------------------------------
// Item 7: Amend eligibility check
// ---------------------------------------------------------------------------

/// Verify that `HEAD` can be safely amended: exists, not pushed to any remote branch,
/// and is `ours` (not in `thread.base`) when a base branch is set.
pub(super) fn amend_allowed(thread: &Thread) -> anyhow::Result<()> {
    if !git::has_head(&thread.cwd) {
        bail!("There is no commit to amend yet.");
    }
    let unpushed = git::git_readonly(&thread.cwd, &["rev-list", "-n", "1", "HEAD", "--not", "--remotes"])?;
    if unpushed.trim().is_empty() {
        bail!("Cannot amend the last commit because it has already been pushed.");
    }
    if let Some(base) = thread.base.as_deref().filter(|b| !b.is_empty())
        && let Some(base_sha) = resolve_commit(&thread.cwd, base)
    {
        let ours = git::git_readonly(&thread.cwd, &["rev-list", "-n", "1", "HEAD", "--not", &base_sha])?;
        if ours.trim().is_empty() {
            bail!("Cannot amend a commit that is already on `{base}`.");
        }
    }
    Ok(())
}
