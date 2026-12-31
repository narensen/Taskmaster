//! Tests for diff scopes, commits, branches, switching, fetching, own-branch move, and commit all/amend.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::scopes::{self, DiffOpts, DiffScope};
use super::work::{self, Commit};
use super::{Mode, New, Resume, State, Thread, Threads};
use crate::{checkpoints, git};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "tm-scope-test-{tag}-{}-{}",
            std::process::id(),
            crate::secret::random_hex(4).unwrap()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn init_empty_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "tester@example.invalid"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git::git(dir, args).unwrap();
    }
}

fn init_repo(dir: &Path) {
    init_empty_repo(dir);
    std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    git::git(dir, &["add", "a.txt"]).unwrap();
    git::git(dir, &["commit", "-q", "-m", "initial"]).unwrap();
}

fn init_bare(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git::git(dir, &["init", "--bare", "-q", "-b", "main"]).unwrap();
}

fn make_thread(id: &str, project: &Path, cwd: &Path, branch: Option<&str>, base: Option<&str>, turns: usize) -> Thread {
    Thread {
        named: false,
        sleeps: None, last: None,
        pr_mark: None,
        id: id.into(),
        title: "Test thread".into(),
        project: project.to_path_buf(),
        cwd: cwd.to_path_buf(),
        branch: branch.map(str::to_string),
        base: base.map(str::to_string),
        engine: "script".into(),
        model: None,
        effort: None,
        mode: Mode::Free,
        state: State::Idle,
        turns,
        queue: Vec::new(),
        session: None,
        pinned: false,
        done: false,
        unread: false,
        added: 0,
        removed: 0,
        tokens: 0,
        pr: None,
        made: "2026-01-01T00:00:00Z".into(),
        changed: "2026-01-01T00:00:00Z".into(),
        theirs: Vec::new(),
        parent: None,
        taken: 0,
        waits: Vec::new(),
        context: None,
        cuts: Vec::new(),
        later: None,
        pull_watch: Default::default(),
        began: None,
        rev: 0,
    }
}

fn test_threads(root: PathBuf) -> Arc<Threads> {
    let factory: crate::api::HarnessFactory = Arc::new(|_| tm_harness::harness("claude"));
    Threads::at(root, factory)
}

// ---------------------------------------------------------------------------
// Item 1: Diff scopes (loose, branch, commit, thread), space, around, binary, rename, mark
// ---------------------------------------------------------------------------

#[test]
fn diff_loose_empty_repo_and_full_status_without_touching_index() {
    let tmp = TempDir::new("loose");

    // 1. Empty repository (no commits yet) diffs against the empty tree.
    let empty = tmp.path().join("empty");
    init_empty_repo(&empty);
    std::fs::write(empty.join("staged.txt"), "s1\n").unwrap();
    git::git(&empty, &["add", "staged.txt"]).unwrap();
    std::fs::write(empty.join("untracked.txt"), "u1\nu2\n").unwrap();
    let idx_before = std::fs::read(empty.join(".git/index")).unwrap();

    let t_empty = make_thread("te", &empty, &empty, None, None, 0);
    let d_empty = scopes::diff_with_opts(
        &t_empty,
        &DiffOpts { of: DiffScope::Loose, around: 3, ..Default::default() },
    );
    assert!(d_empty.why.is_none(), "{:?}", d_empty.why);
    assert_eq!(d_empty.files.len(), 2);
    assert!(d_empty.files.iter().all(|f| f.status == "added"));
    assert!(!d_empty.mark.is_empty());
    assert_eq!(std::fs::read(empty.join(".git/index")).unwrap(), idx_before, "real index must not change");

    // 2. Repository with commits: rename, delete, binary, untracked, ignored.
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join(".gitignore"), "*.ignored\n").unwrap();
    std::fs::write(repo.join("old.txt"), "alpha\nbeta\ngamma\ndelta\n").unwrap();
    std::fs::write(repo.join("del.txt"), "bye\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "setup"]).unwrap();

    let idx_before = std::fs::read(repo.join(".git/index")).unwrap();
    std::fs::rename(repo.join("old.txt"), repo.join("new.txt")).unwrap();
    std::fs::write(repo.join("new.txt"), "alpha\nbeta\ngamma\ndelta\nepsilon\n").unwrap();
    std::fs::remove_file(repo.join("del.txt")).unwrap();
    std::fs::write(repo.join("img.bin"), [0u8, 1, 2, 0, 255, 42]).unwrap();
    std::fs::write(repo.join("skip.ignored"), "ignored\n").unwrap();

    let t = make_thread("tl", &repo, &repo, None, None, 0);
    let d = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Loose, around: 3, ..Default::default() },
    );
    assert!(d.why.is_none());
    assert_eq!(std::fs::read(repo.join(".git/index")).unwrap(), idx_before, "real index must not change");
    assert!(!d.files.iter().any(|f| f.path == "skip.ignored"), "ignored files must not appear");

    let renamed = d.files.iter().find(|f| f.path == "new.txt").expect("renamed file");
    assert_eq!(renamed.status, "renamed");
    assert_eq!(renamed.was.as_deref(), Some("old.txt"));

    let deleted = d.files.iter().find(|f| f.path == "del.txt").expect("deleted file");
    assert_eq!(deleted.status, "deleted");

    let bin = d.files.iter().find(|f| f.path == "img.bin").expect("binary file");
    assert!(bin.binary, "binary file should have binary=true");

    // Asking for the renamed file by its new path returns its rename patch.
    let d_ren = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Loose, path: Some("new.txt".into()), around: 3, ..Default::default() },
    );
    assert!(d_ren.patch.contains("rename from old.txt") && d_ren.patch.contains("rename to new.txt"), "{}", d_ren.patch);
}

#[test]
fn diff_branch_and_commit_scopes_and_unknown_rev() {
    let tmp = TempDir::new("branch-commit");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let root_sha = git::head(&repo).unwrap();

    // Create feature branch with one commit + one uncommitted file, while main advances.
    git::git(&repo, &["checkout", "-q", "-b", "feat"]).unwrap();
    std::fs::write(repo.join("feat.txt"), "from feat\n").unwrap();
    git::git(&repo, &["add", "feat.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "feat commit"]).unwrap();
    let feat_sha = git::head(&repo).unwrap();

    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(repo.join("main_only.txt"), "on main\n").unwrap();
    git::git(&repo, &["add", "main_only.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "main advance"]).unwrap();

    // Switch back to feat (not merged into main) and add an uncommitted file.
    git::git(&repo, &["checkout", "-q", "feat"]).unwrap();
    std::fs::write(repo.join("wip.txt"), "uncommitted\n").unwrap();

    let t = make_thread("tb", &repo, &repo, Some("feat"), Some("main"), 0);

    // Branch diff uses merge-base with main (includes feat.txt + wip.txt, NOT main_only.txt).
    let db = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Branch, around: 3, ..Default::default() },
    );
    assert!(db.why.is_none(), "{:?}", db.why);
    let names: Vec<&str> = db.files.iter().map(|f| f.path.as_str()).collect();
    assert!(names.contains(&"feat.txt") && names.contains(&"wip.txt"), "{names:?}");
    assert!(!names.contains(&"main_only.txt"), "main_only.txt must not appear in merge-base diff");

    // Unknown rev returns a plain sentence in `why`.
    let bad = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Branch, rev: Some("no-such-ref".into()), around: 3, ..Default::default() },
    );
    assert!(bad.why.as_deref().is_some_and(|w| w.contains("no-such-ref")));

    // Commit diff on root commit diffs against empty tree.
    let dc_root = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Commit, rev: Some(root_sha), around: 3, ..Default::default() },
    );
    assert_eq!(dc_root.files.len(), 1);
    assert_eq!(dc_root.files[0].path, "a.txt");
    assert_eq!(dc_root.files[0].status, "added");

    // Commit diff on ordinary commit.
    let dc_feat = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Commit, rev: Some(feat_sha), around: 3, ..Default::default() },
    );
    assert_eq!(dc_feat.files.len(), 1);
    assert_eq!(dc_feat.files[0].path, "feat.txt");

    // Merge feat into main to test merge-commit diff against its first parent (main).
    std::fs::remove_file(repo.join("wip.txt")).unwrap();
    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    git::git(&repo, &["merge", "--no-ff", "-q", "-m", "merge feat", "feat"]).unwrap();
    let merge_sha = git::head(&repo).unwrap();

    let dc_merge = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Commit, rev: Some(merge_sha), around: 3, ..Default::default() },
    );
    assert_eq!(dc_merge.files.len(), 1);
    assert_eq!(dc_merge.files[0].path, "feat.txt");
}

#[test]
fn diff_space_around_and_mark_work_for_thread_and_loose() {
    let tmp = TempDir::new("space-around");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join("long.txt"), (1..=20).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
    git::git(&repo, &["add", "long.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "add long"]).unwrap();

    checkpoints::capture(&repo, "ts", 1).unwrap();
    // Whitespace-only edit to a.txt, real edit to line 10 of long.txt.
    std::fs::write(repo.join("a.txt"), "one   \ntwo\nthree\nfour\nfive\n").unwrap();
    std::fs::write(
        repo.join("long.txt"),
        (1..=20)
            .map(|i| if i == 10 { "LINE TEN\n".to_string() } else { format!("line {i}\n") })
            .collect::<String>(),
    )
    .unwrap();
    checkpoints::capture_after(&repo, "ts", 1).unwrap();

    let t = make_thread("ts", &repo, &repo, None, None, 1);

    // space=true: a.txt stays in files with 0/0 and has no patch lines.
    let d_space = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Thread, space: true, around: 3, ..Default::default() },
    );
    let a = d_space.files.iter().find(|f| f.path == "a.txt").expect("a.txt stays in files");
    assert_eq!((a.added, a.removed), (0, 0));
    assert_eq!(a.status, "changed");
    assert!(!d_space.patch.contains("a.txt"), "whitespace-only file must have no patch lines");

    // around=100000 with path gives the whole file.
    let d_full = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Thread, path: Some("long.txt".into()), around: 100_000, ..Default::default() },
    );
    assert!(d_full.patch.contains(" line 1\n") && d_full.patch.contains(" line 20\n"), "{}", d_full.patch);

    // mark is stable for identical inputs and changes when options change.
    let d_full2 = scopes::diff_with_opts(
        &t,
        &DiffOpts { of: DiffScope::Thread, path: Some("long.txt".into()), around: 100_000, ..Default::default() },
    );
    assert_eq!(d_full.mark, d_full2.mark);
    assert_ne!(d_full.mark, d_space.mark);
}

// ---------------------------------------------------------------------------
// Item 2: Commits pagination, ours, pushed, stats
// ---------------------------------------------------------------------------

#[test]
fn commits_pagination_ours_pushed_and_stats() {
    let tmp = TempDir::new("commits");
    let bare = tmp.path().join("origin.git");
    let repo = tmp.path().join("repo");
    init_bare(&bare);
    init_repo(&repo);
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();

    // Create 52 additional commits (total 53): first 50 on main & pushed, last 3 on feat (2 pushed, 1 unpushed).
    for i in 1..=49 {
        std::fs::write(repo.join("a.txt"), format!("v{i}\n")).unwrap();
        git::git(&repo, &["commit", "-qam", &format!("commit {i}")]).unwrap();
    }
    git::git(&repo, &["push", "-u", "origin", "main", "--quiet"]).unwrap();

    git::git(&repo, &["checkout", "-q", "-b", "feat"]).unwrap();
    std::fs::write(repo.join("f1.txt"), "x\ny\n").unwrap();
    git::git(&repo, &["add", "f1.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "feat 1\n\nbody line"]).unwrap();
    git::git(&repo, &["push", "-u", "origin", "feat", "--quiet"]).unwrap();

    std::fs::write(repo.join("f2.txt"), "z\n").unwrap();
    git::git(&repo, &["add", "f2.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "feat 2"]).unwrap();

    let t = make_thread("tc", &repo, &repo, Some("feat"), Some("main"), 0);
    let p1 = scopes::commits(&t, None).unwrap();
    assert_eq!(p1.commits.len(), 50);
    assert!(p1.more, "52 commits total -> page 1 must have more=true");

    // Newest commit is feat 2: ours=true, pushed=false, added=1, removed=0.
    assert_eq!(p1.commits[0].title, "feat 2");
    assert!(p1.commits[0].ours);
    assert!(!p1.commits[0].pushed);
    assert_eq!((p1.commits[0].added, p1.commits[0].removed), (1, 0));
    assert!(!p1.commits[0].at.is_empty());

    // Second newest is feat 1: ours=true, pushed=true, body="body line", added=2.
    assert_eq!(p1.commits[1].title, "feat 1");
    assert_eq!(p1.commits[1].body, "body line");
    assert!(p1.commits[1].ours);
    assert!(p1.commits[1].pushed);
    assert_eq!(p1.commits[1].added, 2);

    // Third newest is on main: ours=false, pushed=true.
    assert!(!p1.commits[2].ours);
    assert!(p1.commits[2].pushed);

    // Page 2 starts strictly before the last commit of page 1.
    let last_id = p1.commits.last().unwrap().id.clone();
    let p2 = scopes::commits(&t, Some(&last_id)).unwrap();
    assert_eq!(p2.commits.len(), 2);
    assert!(!p2.more);
    assert!(!p2.commits.iter().any(|c| c.id == last_id));
    assert_eq!(p2.commits.last().unwrap().title, "initial");
}

// ---------------------------------------------------------------------------
// Item 3: Branches listing, dedup, origin/HEAD default, open_in
// ---------------------------------------------------------------------------

#[test]
fn branches_lists_dedup_default_and_open_in() {
    let tmp = TempDir::new("branches");
    let bare = tmp.path().join("origin.git");
    let repo = tmp.path().join("repo");
    let wt = tmp.path().join("wt");
    init_bare(&bare);
    init_repo(&repo);
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
    git::git(&repo, &["push", "-u", "origin", "main", "--quiet"]).unwrap();

    // Push a remote-only branch `topic` and a shared branch `shared`.
    git::git(&repo, &["checkout", "-q", "-b", "topic"]).unwrap();
    std::fs::write(repo.join("t.txt"), "topic\n").unwrap();
    git::git(&repo, &["add", "t.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "topic work"]).unwrap();
    git::git(&repo, &["push", "origin", "topic", "--quiet"]).unwrap();

    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    git::git(&repo, &["branch", "-D", "topic"]).unwrap();
    git::git(&repo, &["checkout", "-q", "-b", "shared"]).unwrap();
    git::git(&repo, &["push", "origin", "shared", "--quiet"]).unwrap();
    git::git(&repo, &["checkout", "-q", "main"]).unwrap();

    // Set origin/HEAD to origin/main.
    git::git(&repo, &["remote", "set-head", "origin", "main"]).unwrap();

    // Open a worktree on `wt-branch`.
    git::open_branch(&repo, &wt, "wt-branch", "main").unwrap();

    // A branch that begins at the server's does not follow it: a push would go there.
    git::open_branch(&repo, &tmp.path().join("wt2"), "from-server", "origin/main").unwrap();
    assert!(scopes::branches(&repo).unwrap().items.iter().find(|b| b.name == "from-server").unwrap().up.is_none());

    let view = scopes::branches(&repo).unwrap();
    assert_eq!(view.now.as_deref(), Some("main"));
    assert_eq!(view.main.as_deref(), Some("main"));

    assert!(view.items.iter().any(|b| b.name == "origin/topic" && b.remote));
    assert!(view.items.iter().any(|b| b.name == "shared" && !b.remote));
    // The server's own can be newer than the one here, so it can be chosen too.
    assert!(view.items.iter().any(|b| b.name == "origin/main" && b.remote));
    assert_eq!(view.items.iter().find(|b| b.name == "main").unwrap().up.as_deref(), Some("origin/main"));

    let wt_item = view.items.iter().find(|b| b.name == "wt-branch").expect("wt-branch");
    assert_eq!(
        wt_item.open_in.as_deref().and_then(|p| std::fs::canonicalize(p).ok()),
        std::fs::canonicalize(&wt).ok()
    );
    let main_item = view.items.iter().find(|b| b.name == "main").expect("main");
    assert!(main_item.open_in.is_none(), "current worktree must have open_in=None");
}

// ---------------------------------------------------------------------------
// Item 4: Switch / create branch, dirty refusal, remote tracking, open worktree, thread.branch follows
// ---------------------------------------------------------------------------

#[test]
fn switch_branch_create_remote_dirty_and_thread_follows() {
    let tmp = TempDir::new("switch");
    let bare = tmp.path().join("origin.git");
    let repo = tmp.path().join("repo");
    let wt = tmp.path().join("other-wt");
    init_bare(&bare);
    init_repo(&repo);
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
    git::git(&repo, &["push", "-u", "origin", "main", "--quiet"]).unwrap();

    // Create a branch `other` that modifies a.txt, push a remote-only branch `remote-feat`.
    git::git(&repo, &["checkout", "-q", "-b", "other"]).unwrap();
    std::fs::write(repo.join("a.txt"), "other-content\n").unwrap();
    git::git(&repo, &["commit", "-qam", "other"]).unwrap();

    git::git(&repo, &["checkout", "-q", "-b", "remote-feat", "main"]).unwrap();
    std::fs::write(repo.join("rf.txt"), "rf\n").unwrap();
    git::git(&repo, &["add", "rf.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "rf"]).unwrap();
    git::git(&repo, &["push", "origin", "remote-feat", "--quiet"]).unwrap();

    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    git::git(&repo, &["branch", "-D", "remote-feat"]).unwrap();

    // Open `busy-wt` in another worktree.
    git::open_branch(&repo, &wt, "busy-wt", "main").unwrap();
    let err = scopes::switch_branch_in_dir(&repo, "busy-wt", false, None).unwrap_err().to_string();
    assert!(err.contains("busy-wt") && err.contains("other-wt"), "must report where branch is open: {err}");

    // Dirty conflict refusal names the file and changes nothing.
    std::fs::write(repo.join("a.txt"), "local-dirty\n").unwrap();
    let err = scopes::switch_branch_in_dir(&repo, "other", false, None).unwrap_err().to_string();
    assert!(err.contains("a.txt"), "must name conflicting file: {err}");
    assert_eq!(git::current_branch(&repo).as_deref(), Some("main"));
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "local-dirty\n");

    // Compatible dirty file carries along when creating a new branch.
    let created = scopes::switch_branch_in_dir(&repo, "new-feat", true, Some("main")).unwrap();
    assert_eq!(created, "new-feat");
    assert_eq!(git::current_branch(&repo).as_deref(), Some("new-feat"));
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "local-dirty\n");
    git::git(&repo, &["checkout", "--", "a.txt"]).unwrap();

    // Switching to a remote branch creates a local tracking branch.
    let switched = scopes::switch_branch_in_dir(&repo, "origin/remote-feat", false, None).unwrap();
    assert_eq!(switched, "remote-feat");
    assert_eq!(git::current_branch(&repo).as_deref(), Some("remote-feat"));
    let upstream = git::git_readonly(&repo, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap();
    assert_eq!(upstream.trim(), "origin/remote-feat");
    git::git(&repo, &["checkout", "-q", "main"]).unwrap();

    // For an own-branch thread, `Threads::switch_branch` updates `thread.branch`, keeps old branch,
    // and whole-thread diff reports the branch change via `check_continuation`.
    let threads = test_threads(tmp.path().join("code"));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "work on feature".into(),
            engine: "script".into(),
            own_branch: true,
            ..Default::default()
        })
        .unwrap();
    let old_branch = open.view().branch.clone().unwrap();
    let cwd = open.view().cwd.clone();
    checkpoints::capture(&cwd, &open.view().id, 1).unwrap();
    std::fs::write(cwd.join("a.txt"), "edited\n").unwrap();
    checkpoints::capture_after(&cwd, &open.view().id, 1).unwrap();
    open.edit(|t| t.turns = 1);
    git::git(&cwd, &["checkout", "--", "a.txt"]).unwrap();

    let next_branch = threads.switch_branch(&open.view().id, "switched-b", true, None).unwrap();
    assert_eq!(next_branch, "switched-b");
    assert_eq!(open.view().branch.as_deref(), Some("switched-b"));
    assert!(git::branch_exists(&repo, &old_branch), "old branch must not be deleted");

    let d = work::diff(&open.view(), None, None);
    assert!(d.why.as_deref().is_some_and(|w| w.contains("switched-b") && w.contains(&old_branch)), "{:?}", d.why);
}

// ---------------------------------------------------------------------------
// Item 5: New.fetch and remote thread.base in status, merge, update, pull_request
// ---------------------------------------------------------------------------

#[test]
fn new_thread_fetch_and_remote_base_operations() {
    let tmp = TempDir::new("fetch-remote");
    let bare = tmp.path().join("origin.git");
    let repo = tmp.path().join("repo");
    let peer = tmp.path().join("peer");
    init_bare(&bare);
    init_repo(&repo);
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
    git::git(&repo, &["push", "-u", "origin", "main", "--quiet"]).unwrap();

    // Clone into peer and push a newer commit to origin/main.
    git::clone_repo(bare.to_str().unwrap(), &peer, None).unwrap();
    git::git(&peer, &["config", "user.name", "Peer"]).unwrap();
    git::git(&peer, &["config", "user.email", "peer@example.invalid"]).unwrap();
    git::git(&peer, &["config", "commit.gpgsign", "false"]).unwrap();
    std::fs::write(peer.join("from_peer.txt"), "v1\n").unwrap();
    git::git(&peer, &["add", "from_peer.txt"]).unwrap();
    git::git(&peer, &["commit", "-q", "-m", "peer v1"]).unwrap();
    git::git(&peer, &["push", "origin", "main", "--quiet"]).unwrap();
    let peer_v1 = git::head(&peer).unwrap();

    let threads = test_threads(tmp.path().join("code"));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "from remote main".into(),
            engine: "script".into(),
            own_branch: true,
            from: Some("origin/main".into()),
            fetch: true,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    assert_eq!(t.base.as_deref(), Some("origin/main"));
    assert_eq!(git::head(&t.cwd).unwrap(), peer_v1, "must start at fetched origin/main");

    // status works with remote base.
    let st = work::status(&t);
    assert_eq!(st["base"], "origin/main");
    assert_eq!(st["ahead"], 0);
    assert_eq!(st["behind"], 0);

    // Commit on the thread's branch.
    std::fs::write(t.cwd.join("mine.txt"), "mine\n").unwrap();
    git::git(&t.cwd, &["add", "mine.txt"]).unwrap();
    git::git(&t.cwd, &["commit", "-q", "-m", "mine"]).unwrap();

    // merge into remote base refuses and says to open a pull request.
    let err = work::merge(&t).unwrap_err().to_string();
    assert!(err.to_lowercase().contains("pull request"), "expected pull request error, got: {err}");

    // Peer pushes v2; update fetches origin/main first and merges it in!
    std::fs::write(peer.join("from_peer2.txt"), "v2\n").unwrap();
    git::git(&peer, &["add", "from_peer2.txt"]).unwrap();
    git::git(&peer, &["commit", "-q", "-m", "peer v2"]).unwrap();
    git::git(&peer, &["push", "origin", "main", "--quiet"]).unwrap();

    let clean = work::update(&t).unwrap();
    assert!(clean.0);
    assert!(t.cwd.join("from_peer2.txt").is_file(), "update must fetch and merge origin/main");

    // pull_request passes `--base main` (not `origin/main`).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let args_log = tmp.path().join("gh-args.txt");
        let fake_gh = tmp.path().join("fake-gh");
        std::fs::write(
            &fake_gh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"auth\" ]; then exit 0; fi\nprintf '%s\\n' \"$@\" > {}\necho https://example.invalid/pr/1\n",
                args_log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let url = work::pull_request_with_gh(&t, "My PR", "Body", false, fake_gh.to_str().unwrap()).unwrap();
        assert_eq!(url, "https://example.invalid/pr/1");
        let recorded = std::fs::read_to_string(&args_log).unwrap();
        assert!(recorded.contains("--base\nmain\n"), "expected --base main, got:\n{recorded}");
    }

    // Fetch failure falls back to local copy and writes a `{ "kind": "nothing", "text": "..." }` entry.
    git::git(&repo, &["remote", "set-url", "origin", "/nonexistent/tm-unreachable.git"]).unwrap();
    let fallback = threads
        .make(New {
            project: repo.clone(),
            text: "offline start".into(),
            engine: "script".into(),
            own_branch: true,
            from: Some("origin/main".into()),
            fetch: true,
            ..Default::default()
        })
        .unwrap();
    let page = fallback.page(None);
    let entries = page["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| e["kind"] == "nothing" && e["text"].as_str().is_some_and(|s| !s.is_empty())),
        "expected kind=nothing log entry on fetch failure: {entries:?}"
    );
}

// ---------------------------------------------------------------------------
// Item 6: POST /api/code/threads/{id}/own-branch
// ---------------------------------------------------------------------------

#[test]
fn own_branch_moves_only_thread_files_preserves_person_files_and_old_turn_diffs() {
    let tmp = TempDir::new("own-branch");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join("del.txt"), "to delete\n").unwrap();
    std::fs::write(repo.join("person.txt"), "person orig\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "setup"]).unwrap();

    let threads = test_threads(tmp.path().join("code"));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "in place thread".into(),
            engine: "script".into(),
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let other = threads
        .make(New {
            project: repo.clone(),
            text: "sibling thread".into(),
            engine: "script".into(),
            own_branch: false,
            ..Default::default()
        })
        .unwrap();

    // Simulate turn 1: thread edits a.txt, deletes del.txt, adds new_exec.sh (0755).
    let id = open.view().id;
    checkpoints::capture(&repo, &id, 1).unwrap();
    std::fs::write(repo.join("a.txt"), "thread edit\n").unwrap();
    std::fs::remove_file(repo.join("del.txt")).unwrap();
    std::fs::write(repo.join("new_exec.sh"), "#!/bin/sh\necho hi\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(repo.join("new_exec.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    checkpoints::capture_after(&repo, &id, 1).unwrap();
    open.edit(|t| {
        t.turns = 1;
        t.session = Some(Resume { engine: "script".into(), id: "sess-1".into(), mode: Mode::Free, bare: false });
    });

    // Person edits unrelated files after turn 1.
    std::fs::write(repo.join("person.txt"), "person edit\n").unwrap();
    std::fs::write(repo.join("notes.txt"), "personal note\n").unwrap();

    let moved_json = threads.own_branch(&id, Some("feat/moved")).unwrap();
    assert_eq!(moved_json["branch"], "feat/moved");
    assert_eq!(moved_json["base"], "main");
    assert!(moved_json["session"].is_null(), "session must be cleared");

    let moved = open.view();
    assert_ne!(moved.cwd, repo);
    assert_eq!(std::fs::read_to_string(moved.cwd.join("a.txt")).unwrap(), "thread edit\n");
    assert!(!moved.cwd.join("del.txt").exists());
    assert_eq!(std::fs::read_to_string(moved.cwd.join("new_exec.sh")).unwrap(), "#!/bin/sh\necho hi\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(moved.cwd.join("new_exec.sh")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "executable mode must be preserved");
    }
    assert!(!moved.cwd.join("notes.txt").exists(), "person untracked file must not be copied");
    assert_eq!(std::fs::read_to_string(moved.cwd.join("person.txt")).unwrap(), "person orig\n");

    // Project is restored to HEAD for thread's files, while person's files stay untouched.
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\ntwo\nthree\nfour\nfive\n");
    assert_eq!(std::fs::read_to_string(repo.join("del.txt")).unwrap(), "to delete\n");
    assert!(!repo.join("new_exec.sh").exists());
    assert_eq!(std::fs::read_to_string(repo.join("person.txt")).unwrap(), "person edit\n");
    assert_eq!(std::fs::read_to_string(repo.join("notes.txt")).unwrap(), "personal note\n");

    // Sibling thread in the same folder is untouched.
    assert_eq!(other.view().cwd, repo);
    assert!(other.view().branch.is_none());

    // Log contains `{ "kind": "moved", "branch": "feat/moved", "from": "main" }`.
    let entries = open.page(None)["entries"].as_array().unwrap().clone();
    assert!(
        entries.iter().any(|e| e["kind"] == "moved" && e["branch"] == "feat/moved" && e["from"] == "main"),
        "expected moved log entry: {entries:?}"
    );

    // Old turn diff still works; restore to a turn before the move is refused with a sentence.
    let old_turn_diff = work::diff(&moved, Some(1), None);
    assert!(old_turn_diff.why.is_none(), "{:?}", old_turn_diff.why);
    assert!(old_turn_diff.files.iter().any(|f| f.path == "a.txt"));

    // All of the thread's work is what it carried over, and nothing of the person's.
    let whole = work::diff(&moved, None, None);
    let mut names: Vec<&str> = whole.files.iter().map(|f| f.path.as_str()).collect();
    names.sort_unstable();
    assert_eq!((whole.why.as_deref(), names), (None, vec!["a.txt", "del.txt", "new_exec.sh"]));

    // What is new on the base comes in, and is not counted as the thread's.
    work::commit(&moved, &work::Commit::default()).unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "the person's"]).unwrap();
    assert!(threads.take_base(&id).unwrap());
    let moved = open.view();
    assert_eq!(std::fs::read_to_string(moved.cwd.join("notes.txt")).unwrap(), "personal note\n");
    assert_eq!(work::diff(&moved, None, None).files.len(), 3);

    let restore_err = work::restore(&moved, 1).unwrap_err().to_string();
    assert!(restore_err.contains("feat/moved") && restore_err.contains("main"), "{restore_err}");

    // Moving a thread that already has a branch is refused with a sentence.
    let again_err = threads.own_branch(&id, None).unwrap_err().to_string();
    assert!(again_err.to_lowercase().contains("already has a branch"), "{again_err}");
}

// ---------------------------------------------------------------------------
// Item 7: Commit `all`, `amend`, and `paths` keeping person's staged files staged
// ---------------------------------------------------------------------------

#[test]
fn commit_paths_keeps_staged_all_and_amend_rules() {
    let tmp = TempDir::new("commit-all-amend");
    let bare = tmp.path().join("origin.git");
    let repo = tmp.path().join("repo");
    init_bare(&bare);
    init_repo(&repo);
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
    git::git(&repo, &["push", "-u", "origin", "main", "--quiet"]).unwrap();

    git::git(&repo, &["checkout", "-q", "-b", "feat"]).unwrap();
    let t = make_thread("tca", &repo, &repo, Some("feat"), Some("main"), 0);

    // Cannot amend a commit that is already on `main` (and pushed).
    let err = work::commit(&t, &Commit { message: "reword".into(), amend: true, ..Default::default() })
        .unwrap_err()
        .to_string();
    assert!(err.contains("pushed") || err.contains("main"), "{err}");

    // Person stages `staged.txt`; thread commits only `p1.txt` via `paths` -> `staged.txt` stays staged!
    std::fs::write(repo.join("staged.txt"), "keep staged\n").unwrap();
    git::git(&repo, &["add", "staged.txt"]).unwrap();
    std::fs::write(repo.join("p1.txt"), "p1\n").unwrap();
    work::commit(&t, &Commit { message: "add p1".into(), paths: vec!["p1.txt".into()], ..Default::default() }).unwrap();

    let still_staged = git::git_readonly(&repo, &["diff", "--cached", "--name-only"]).unwrap();
    assert_eq!(still_staged.trim(), "staged.txt", "person's staged file must stay staged");

    // Amend with empty message keeps "add p1" and adds p2.txt while keeping staged.txt staged!
    std::fs::write(repo.join("p2.txt"), "p2\n").unwrap();
    work::commit(
        &t,
        &Commit { message: String::new(), paths: vec!["p2.txt".into()], amend: true, ..Default::default() },
    )
    .unwrap();
    let msg = git::git_readonly(&repo, &["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(msg.trim(), "add p1", "empty message on amend must keep old message");
    let committed = git::git_readonly(&repo, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(committed.contains("p1.txt") && committed.contains("p2.txt") && !committed.contains("staged.txt"), "{committed}");
    let still_staged2 = git::git_readonly(&repo, &["diff", "--cached", "--name-only"]).unwrap();
    assert_eq!(still_staged2.trim(), "staged.txt", "amend --only must keep staged.txt staged");

    // Commit `all: true` sweeps everything loose (staged.txt + extra.txt).
    std::fs::write(repo.join("extra.txt"), "extra\n").unwrap();
    work::commit(&t, &Commit { message: "commit all".into(), all: true, ..Default::default() }).unwrap();
    let committed_all = git::git_readonly(&repo, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(committed_all.contains("staged.txt") && committed_all.contains("extra.txt"), "{committed_all}");

    // Push feat; amending a pushed commit must now be refused.
    git::git(&repo, &["push", "-u", "origin", "feat", "--quiet"]).unwrap();
    let err = work::commit(&t, &Commit { message: "nope".into(), amend: true, ..Default::default() })
        .unwrap_err()
        .to_string();
    assert!(err.contains("pushed"), "expected pushed error, got: {err}");
}
