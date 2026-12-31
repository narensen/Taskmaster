//! Focused tests for safe git operations in coding threads, checkpoints, and git helpers.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::work::{self, Commit};
use super::{Mode, State, Thread};
use crate::{checkpoints, git};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "tm-work-test-{tag}-{}-{}",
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

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "tester@example.invalid"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git::git(dir, args).unwrap();
    }
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git::git(dir, &["add", "a.txt"]).unwrap();
    git::git(dir, &["commit", "-q", "-m", "initial"]).unwrap();
}

fn make_thread(id: &str, project: &Path, cwd: &Path, branch: Option<&str>, base: Option<&str>, turns: usize) -> Thread {
    Thread {
        id: id.into(),
        title: "Test thread".into(),
        named: false,
        sleeps: None, last: None,
        pr_mark: None,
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
        waits: Vec::new(), context: None, cuts: Vec::new(), later: None, pull_watch: Default::default(),
        began: None,
        rev: 0,
    }
}

// ---------------------------------------------------------------------------
// Item 5: Non-interactive git env, SSH batch mode, timeout & process group kill
// ---------------------------------------------------------------------------

#[test]
fn item5_git_sets_noninteractive_env_and_respects_user_ssh_command() {
    let tmp = TempDir::new("item5-env");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Run a git alias that prints the environment variables git actually sees.
    let out = git::git(
        &repo,
        &[
            "-c",
            "alias.showenv=!printf 'PROMPT=%s|ASKPASS=%s|SSH=%s' \"$GIT_TERMINAL_PROMPT\" \"$GIT_ASKPASS\" \"$GIT_SSH_COMMAND\"",
            "showenv",
        ],
    )
    .unwrap();
    assert!(out.contains("PROMPT=0"), "expected GIT_TERMINAL_PROMPT=0, got: {out}");
    assert!(out.contains("ASKPASS=|"), "expected empty GIT_ASKPASS, got: {out}");
    if std::env::var_os("GIT_SSH_COMMAND").is_none_or(|v| v.is_empty()) {
        assert!(out.contains("BatchMode=yes"), "expected BatchMode=yes in GIT_SSH_COMMAND, got: {out}");
    }
}

#[cfg(unix)]
#[test]
fn item5_git_timeout_kills_process_group_and_reports_timeout() {
    let tmp = TempDir::new("item5-timeout");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let pid_file = tmp.path().join("child.pid");

    // Spawn a git alias that spawns a grandchild sleep and writes its PID, then sleeps.
    let alias_cmd = format!(
        "alias.hang=!sh -c 'sleep 30 & echo $! > {}; sleep 30'",
        pid_file.display()
    );
    let started = Instant::now();
    let err = git::run_git_timeout(
        &repo,
        &["-c", &alias_cmd, "hang"],
        &[],
        Duration::from_millis(300),
    )
    .unwrap_err()
    .to_string();
    assert!(started.elapsed() < Duration::from_secs(5), "took too long: {:?}", started.elapsed());
    assert!(
        err.to_lowercase().contains("timed out") || err.to_lowercase().contains("timeout"),
        "expected timeout error, got: {err}"
    );

    // Give the OS a moment to reap, then verify the grandchild in the process group was killed too.
    if let Ok(pid_str) = std::fs::read_to_string(&pid_file)
        && let Ok(pid) = pid_str.trim().parse::<i32>()
    {
        std::thread::sleep(Duration::from_millis(100));
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "grandchild process {pid} should have been killed with process group");
    }
}

// ---------------------------------------------------------------------------
// Item 3 benchmark (20,000 files) — ignored by default
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn item3_benchmark_capture_20000_files() {
    let tmp = TempDir::new("item3-bench");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Generate 20,000 tracked files across 100 directories.
    for d in 0..100 {
        let dir = repo.join(format!("dir_{d:03}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..200 {
            std::fs::write(dir.join(format!("file_{f:03}.txt")), format!("content {d}-{f}\n")).unwrap();
        }
    }
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "20k files"]).unwrap();

    // Mutate a single file and time capture.
    std::fs::write(repo.join("dir_050/file_050.txt"), "changed\n").unwrap();
    let t0 = Instant::now();
    let sha = checkpoints::capture(&repo, "bench", 1).unwrap().unwrap();
    let elapsed = t0.elapsed();
    assert!(!sha.is_empty());
    eprintln!("BENCHMARK 20,000 files capture: {:?}", elapsed);
}

// ---------------------------------------------------------------------------
// Item 3: Seeded capture, split index, mid-merge, >50 MB untracked, linked wt exclude
// ---------------------------------------------------------------------------

#[test]
fn item3_ensure_exclude_works_in_linked_worktree() {
    let tmp = TempDir::new("item3-exclude-wt");
    let repo = tmp.path().join("repo");
    let wt = tmp.path().join("wt");
    init_repo(&repo);
    git::open_branch(&repo, &wt, "feat/wt", "main").unwrap();

    git::ensure_exclude(&wt).expect("ensure_exclude must work in linked worktrees");
    let exclude = std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains(".taskmaster/runs/"), "expected exclude entry in common git dir, got: {exclude}");
}

#[test]
fn item3_capture_handles_split_index_and_mid_merge() {
    let tmp = TempDir::new("item3-split-merge");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Split index enabled: capture must succeed and include working tree edits.
    git::git(&repo, &["config", "core.splitIndex", "true"]).unwrap();
    std::fs::write(repo.join("a.txt"), "split-edit\n").unwrap();
    let c1 = checkpoints::capture(&repo, "split", 1).unwrap().expect("checkpoint with split index");
    let blob = git::git_readonly(&repo, &["show", &format!("{c1}:a.txt")]).unwrap();
    assert_eq!(blob, "split-edit\n");

    // Mid-merge with unmerged conflict entries: capture must still succeed.
    git::git(&repo, &["checkout", "--", "a.txt"]).unwrap();
    git::git(&repo, &["checkout", "-q", "-b", "side"]).unwrap();
    std::fs::write(repo.join("a.txt"), "side\n").unwrap();
    git::git(&repo, &["commit", "-qam", "side"]).unwrap();
    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(repo.join("a.txt"), "main-edit\n").unwrap();
    git::git(&repo, &["commit", "-qam", "main"]).unwrap();
    let _ = git::git(&repo, &["merge", "side"]); // leaves unmerged conflict in index
    assert!(git::git_dir_path(&repo).join("MERGE_HEAD").exists());
    let c2 = checkpoints::capture(&repo, "midmerge", 1).unwrap().expect("checkpoint mid-merge");
    assert!(!c2.is_empty());
}

#[test]
fn item3_capture_skips_untracked_over_50mb_and_restore_preserves_it() {
    let tmp = TempDir::new("item3-big");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Sparse 51 MiB untracked file before turn 1.
    let big1 = repo.join("big1.bin");
    std::fs::File::create(&big1).unwrap().set_len(51 * 1024 * 1024).unwrap();

    let before = checkpoints::capture(&repo, "tbig", 1).unwrap().unwrap();
    std::fs::write(repo.join("a.txt"), "after-turn\n").unwrap();
    let big2 = repo.join("big2.bin");
    std::fs::File::create(&big2).unwrap().set_len(51 * 1024 * 1024).unwrap();
    let after = checkpoints::capture_after(&repo, "tbig", 1).unwrap().unwrap();

    let tree_before = git::git_readonly(&repo, &["ls-tree", "-r", "--name-only", &before]).unwrap();
    let tree_after = git::git_readonly(&repo, &["ls-tree", "-r", "--name-only", &after]).unwrap();
    assert!(!tree_before.contains("big1.bin"), "big1.bin should be excluded from checkpoint");
    assert!(!tree_after.contains("big2.bin"), "big2.bin should be excluded from checkpoint");

    let thread = make_thread("tbig", &repo, &repo, None, None, 1);
    let diff = work::diff(&thread, None, None);
    assert_eq!(diff.files.len(), 1, "big untracked files must not be counted: {:?}", diff.files);
    assert_eq!(diff.files[0].path, "a.txt");

    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.is_empty(), "big untracked files must not be reported in kept: {kept:?}");
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n");
    assert!(big1.exists(), "big1.bin must not be deleted by work::restore");
    assert!(big2.exists(), "big2.bin must not be deleted by work::restore");

    // Also verify checkpoints::restore (used by Runs) never deletes >50 MB untracked files.
    checkpoints::restore(&repo, "tbig", 1).unwrap();
    assert!(big2.exists(), "big2.bin must not be deleted by checkpoints::restore");
}

// ---------------------------------------------------------------------------
// Item 1: restore() refuses branch switch & rewritten history; diff() sets why
// ---------------------------------------------------------------------------

#[test]
fn item1_restore_refuses_branch_switch_and_diff_sets_why() {
    let tmp = TempDir::new("item1-branch");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    checkpoints::capture(&repo, "t1", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "edited-on-main\n").unwrap();
    checkpoints::capture_after(&repo, "t1", 1).unwrap();
    let thread = make_thread("t1", &repo, &repo, None, None, 1);

    // Switch to another branch and commit something different.
    git::git(&repo, &["checkout", "-q", "-b", "other-branch"]).unwrap();
    std::fs::write(repo.join("a.txt"), "on-other-branch\n").unwrap();
    git::git(&repo, &["commit", "-qam", "other work"]).unwrap();

    let err = work::restore(&thread, 1).unwrap_err().to_string();
    assert!(err.contains("main") && err.contains("other-branch"), "error should name both branches: {err}");
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "on-other-branch\n");

    let diff = work::diff(&thread, None, None);
    assert!(diff.files.is_empty(), "whole-thread diff should not show files from another branch");
    let why = diff.why.expect("whole-thread diff should set why on branch switch");
    assert!(why.contains("main") && why.contains("other-branch"), "why should name both branches: {why}");
}

#[test]
fn item1_restore_refuses_rewritten_history_amend_and_reset() {
    let tmp = TempDir::new("item1-rewrite");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    std::fs::write(repo.join("b.txt"), "b1\n").unwrap();
    git::git(&repo, &["add", "b.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "second"]).unwrap();

    checkpoints::capture(&repo, "t2", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "turn1\n").unwrap();
    checkpoints::capture_after(&repo, "t2", 1).unwrap();
    let thread = make_thread("t2", &repo, &repo, None, None, 1);

    // Amend HEAD: history rewritten on same branch.
    git::git(&repo, &["commit", "--amend", "--allow-empty", "-q", "-m", "amended"]).unwrap();
    let err = work::restore(&thread, 1).unwrap_err().to_string();
    assert!(err.contains("main"), "error should mention branch: {err}");
    let diff = work::diff(&thread, None, None);
    assert!(diff.why.is_some(), "diff should set why after amend");

    // Reset back to parent commit: also rewritten history.
    git::git(&repo, &["reset", "--hard", "HEAD~1"]).unwrap();
    assert!(work::restore(&thread, 1).is_err());
}

#[test]
fn item1_restore_allows_plain_new_commit_on_same_branch() {
    let tmp = TempDir::new("item1-forward");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    checkpoints::capture(&repo, "t3", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "turn1\n").unwrap();
    checkpoints::capture_after(&repo, "t3", 1).unwrap();
    let thread = make_thread("t3", &repo, &repo, None, None, 1);

    // Person makes a plain new commit on the same branch.
    std::fs::write(repo.join("other.txt"), "person\n").unwrap();
    git::git(&repo, &["add", "other.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "person commit"]).unwrap();

    let diff = work::diff(&thread, None, None);
    assert!(diff.why.is_none(), "diff should still work after plain new commit: {:?}", diff.why);
    assert_eq!(diff.files.len(), 1);

    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.is_empty());
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n");
    assert_eq!(std::fs::read_to_string(repo.join("other.txt")).unwrap(), "person\n");
}

// ---------------------------------------------------------------------------
// Item 2: put_back() via temp index (symlinks, modes, submodules, CRLF/filters, file<->dir, non-UTF-8)
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn item2_put_back_symlinks_broken_and_no_write_through() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new("item2-symlinks");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let outside = tmp.path().join("outside.txt");
    std::fs::write(&outside, "OUTSIDE\n").unwrap();

    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    std::fs::write(repo.join("c.txt"), "c\n").unwrap();
    std::fs::write(repo.join("was_file.txt"), "orig\n").unwrap();
    symlink("a.txt", repo.join("link_ok")).unwrap();
    symlink("does-not-exist", repo.join("link_broken")).unwrap();
    symlink("a.txt", repo.join("user_link")).unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "setup links"]).unwrap();

    let index_before = std::fs::read(repo.join(".git/index")).unwrap();

    checkpoints::capture(&repo, "tlink", 1).unwrap();
    // Agent mutates links and replaces was_file.txt with a symlink to outside.txt.
    std::fs::remove_file(repo.join("link_ok")).unwrap();
    symlink("b.txt", repo.join("link_ok")).unwrap();
    std::fs::remove_file(repo.join("link_broken")).unwrap();
    std::fs::remove_file(repo.join("was_file.txt")).unwrap();
    symlink(&outside, repo.join("was_file.txt")).unwrap();
    std::fs::remove_file(repo.join("user_link")).unwrap();
    symlink("b.txt", repo.join("user_link")).unwrap();
    checkpoints::capture_after(&repo, "tlink", 1).unwrap();

    // Person changes user_link after the turn.
    std::fs::remove_file(repo.join("user_link")).unwrap();
    symlink("c.txt", repo.join("user_link")).unwrap();

    let thread = make_thread("tlink", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert_eq!(kept, vec!["user_link".to_string()]);
    assert_eq!(std::fs::read_link(repo.join("link_ok")).unwrap(), PathBuf::from("a.txt"));
    assert_eq!(std::fs::read_link(repo.join("link_broken")).unwrap(), PathBuf::from("does-not-exist"));
    assert!(!std::fs::symlink_metadata(repo.join("was_file.txt")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(repo.join("was_file.txt")).unwrap(), "orig\n");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "OUTSIDE\n", "must never write through symlink");
    assert_eq!(std::fs::read_link(repo.join("user_link")).unwrap(), PathBuf::from("c.txt"));
    assert_eq!(std::fs::read(repo.join(".git/index")).unwrap(), index_before, "real index must be unchanged");
}

#[cfg(unix)]
#[test]
fn item2_put_back_refuses_symlinked_parent_leaving_repo_without_aborting_other_files() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new("item2-symlink-parent");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let outside_dir = tmp.path().join("outside_dir");
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(outside_dir.join("inner.txt"), "PRECIOUS\n").unwrap();

    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(repo.join("sub/inner.txt"), "v1\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "add sub"]).unwrap();

    checkpoints::capture(&repo, "tparent", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "agent-a\n").unwrap();
    std::fs::write(repo.join("sub/inner.txt"), "v2\n").unwrap();
    checkpoints::capture_after(&repo, "tparent", 1).unwrap();

    // Replace `sub` directory with a symlink pointing outside the repository.
    std::fs::remove_dir_all(repo.join("sub")).unwrap();
    symlink(&outside_dir, repo.join("sub")).unwrap();

    let thread = make_thread("tparent", &repo, &repo, None, None, 1);
    let res = work::restore(&thread, 1);
    // Must not write through `sub` into outside_dir, and must still restore `a.txt`.
    assert_eq!(std::fs::read_to_string(outside_dir.join("inner.txt")).unwrap(), "PRECIOUS\n");
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n", "other files must still be restored");
    assert!(res.is_err(), "symlinked parent refusal should be reported: {res:?}");
}

#[cfg(unix)]
#[test]
fn item2_put_back_exec_bit_both_ways_and_mode_only() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("item2-modes");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    std::fs::write(repo.join("to_exec.sh"), "#!/bin/sh\necho 1\n").unwrap();
    std::fs::set_permissions(repo.join("to_exec.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(repo.join("to_plain.sh"), "#!/bin/sh\necho 2\n").unwrap();
    std::fs::set_permissions(repo.join("to_plain.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(repo.join("user_mode.sh"), "#!/bin/sh\necho 3\n").unwrap();
    std::fs::set_permissions(repo.join("user_mode.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "scripts"]).unwrap();

    checkpoints::capture(&repo, "tmode", 1).unwrap();
    // Mode-only changes on to_exec.sh and to_plain.sh; content change on user_mode.sh.
    std::fs::set_permissions(repo.join("to_exec.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(repo.join("to_plain.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(repo.join("user_mode.sh"), "#!/bin/sh\necho 3b\n").unwrap();
    checkpoints::capture_after(&repo, "tmode", 1).unwrap();

    // User flips mode on user_mode.sh after turn.
    std::fs::set_permissions(repo.join("user_mode.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();

    let thread = make_thread("tmode", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert_eq!(kept, vec!["user_mode.sh".to_string()]);
    assert_eq!(std::fs::metadata(repo.join("to_exec.sh")).unwrap().permissions().mode() & 0o111, 0);
    assert_ne!(std::fs::metadata(repo.join("to_plain.sh")).unwrap().permissions().mode() & 0o111, 0);
    assert_ne!(std::fs::metadata(repo.join("user_mode.sh")).unwrap().permissions().mode() & 0o111, 0);
}

#[test]
fn item2_put_back_submodule_gitlink_left_alone_and_kept() {
    let tmp = TempDir::new("item2-submod");
    let sub = tmp.path().join("sub");
    init_repo(&sub);
    let c1 = git::head(&sub).unwrap();
    std::fs::write(sub.join("a.txt"), "sub2\n").unwrap();
    git::git(&sub, &["commit", "-qam", "sub2"]).unwrap();
    let c2 = git::head(&sub).unwrap();

    let repo = tmp.path().join("repo");
    init_repo(&repo);
    git::git(&repo, &["update-index", "--add", "--cacheinfo", &format!("160000,{c1},submod")]).unwrap();
    std::fs::create_dir_all(repo.join("submod")).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "add gitlink"]).unwrap();

    checkpoints::capture(&repo, "tsub", 1).unwrap();
    git::git(&repo, &["update-index", "--cacheinfo", &format!("160000,{c2},submod")]).unwrap();
    std::fs::write(repo.join("a.txt"), "changed\n").unwrap();
    checkpoints::capture_after(&repo, "tsub", 1).unwrap();

    let thread = make_thread("tsub", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.contains(&"submod".to_string()), "gitlink must be reported in kept: {kept:?}");
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n");
}

#[test]
fn item2_put_back_crlf_and_smudge_filter() {
    let tmp = TempDir::new("item2-filters");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    git::git(&repo, &["config", "filter.rot.clean", "tr a-z n-za-m"]).unwrap();
    git::git(&repo, &["config", "filter.rot.smudge", "tr a-z n-za-m"]).unwrap();
    std::fs::write(repo.join(".gitattributes"), "*.crlf text eol=crlf\n*.flt filter=rot\n").unwrap();
    std::fs::write(repo.join("win.crlf"), "line1\r\nline2\r\n").unwrap();
    std::fs::write(repo.join("secret.flt"), "hello\n").unwrap();
    std::fs::write(repo.join("user.flt"), "alpha\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "filters"]).unwrap();

    checkpoints::capture(&repo, "tflt", 1).unwrap();
    std::fs::write(repo.join("win.crlf"), "changed\r\n").unwrap();
    std::fs::write(repo.join("secret.flt"), "world\n").unwrap();
    std::fs::write(repo.join("user.flt"), "beta\n").unwrap();
    checkpoints::capture_after(&repo, "tflt", 1).unwrap();

    // User edits user.flt after the turn.
    std::fs::write(repo.join("user.flt"), "gamma\n").unwrap();

    let thread = make_thread("tflt", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert_eq!(kept, vec!["user.flt".to_string()]);
    assert_eq!(std::fs::read(repo.join("win.crlf")).unwrap(), b"line1\r\nline2\r\n");
    assert_eq!(std::fs::read_to_string(repo.join("secret.flt")).unwrap(), "hello\n");
    assert_eq!(std::fs::read_to_string(repo.join("user.flt")).unwrap(), "gamma\n");
}

#[test]
fn item2_put_back_file_replaced_by_folder_and_reverse() {
    let tmp = TempDir::new("item2-file-dir");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    std::fs::write(repo.join("was_file"), "file-body\n").unwrap();
    std::fs::create_dir_all(repo.join("was_dir")).unwrap();
    std::fs::write(repo.join("was_dir/child.txt"), "child-body\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "file and dir"]).unwrap();

    checkpoints::capture(&repo, "tfd", 1).unwrap();
    std::fs::remove_file(repo.join("was_file")).unwrap();
    std::fs::create_dir_all(repo.join("was_file")).unwrap();
    std::fs::write(repo.join("was_file/nested.txt"), "nested\n").unwrap();

    std::fs::remove_dir_all(repo.join("was_dir")).unwrap();
    std::fs::write(repo.join("was_dir"), "now-a-file\n").unwrap();
    checkpoints::capture_after(&repo, "tfd", 1).unwrap();

    let thread = make_thread("tfd", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.is_empty(), "expected no kept files, got {kept:?}");
    assert!(repo.join("was_file").is_file());
    assert_eq!(std::fs::read_to_string(repo.join("was_file")).unwrap(), "file-body\n");
    assert!(repo.join("was_dir").is_dir());
    assert_eq!(std::fs::read_to_string(repo.join("was_dir/child.txt")).unwrap(), "child-body\n");
}

#[cfg(unix)]
#[test]
fn item2_put_back_non_utf8_filename() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let tmp = TempDir::new("item2-nonutf8");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    let bad_name = OsStr::from_bytes(b"bad-\xff-name.txt");
    std::fs::write(repo.join(bad_name), "orig\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "non-utf8"]).unwrap();

    checkpoints::capture(&repo, "tnonutf8", 1).unwrap();
    std::fs::write(repo.join(bad_name), "edited\n").unwrap();
    checkpoints::capture_after(&repo, "tnonutf8", 1).unwrap();

    let thread = make_thread("tnonutf8", &repo, &repo, None, None, 1);
    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.is_empty());
    assert_eq!(std::fs::read_to_string(repo.join(bad_name)).unwrap(), "orig\n");
}

// ---------------------------------------------------------------------------
// Item 4: commit() index preservation, mid-rebase/cherry-pick/revert, MERGE_HEAD
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn item4_commit_failing_hook_preserves_partial_hunks_and_returns_output() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("item4-hook");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Prepare a file with two separate hunks; partially stage only the first hunk.
    std::fs::write(repo.join("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n").unwrap();
    git::git(&repo, &["add", "a.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "lines"]).unwrap();

    std::fs::write(repo.join("a.txt"), "1-staged\n2\n3\n4\n5\n6\n7\n8\n9\n10-unstaged\n").unwrap();
    let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-1\n+1-staged\n";
    git::apply_hunk_patch(&repo, patch, false, true).unwrap();
    let cached_before = git::git_readonly(&repo, &["diff", "--cached"]).unwrap();
    assert!(cached_before.contains("+1-staged") && !cached_before.contains("10-unstaged"));

    // Thread writes agent.txt.
    checkpoints::capture(&repo, "thook", 1).unwrap();
    std::fs::write(repo.join("agent.txt"), "from agent\n").unwrap();
    checkpoints::capture_after(&repo, "thook", 1).unwrap();

    // Failing pre-commit hook prints diagnostic to stdout.
    let hook = repo.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho HOOK_FAILED_DETAIL_XYZ\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let thread = make_thread("thook", &repo, &repo, None, None, 1);
    let err = work::commit(&thread, &Commit { message: "add agent".into(), paths: vec![], ..Default::default() })
        .unwrap_err()
        .to_string();
    assert!(err.contains("HOOK_FAILED_DETAIL_XYZ"), "hook output must be returned in error: {err}");

    let cached_after = git::git_readonly(&repo, &["diff", "--cached"]).unwrap();
    assert_eq!(cached_after, cached_before, "real index (including partial hunks) must be unchanged");
    let staged_names = git::git_readonly(&repo, &["diff", "--cached", "--name-only"]).unwrap();
    assert!(!staged_names.contains("agent.txt"), "agent.txt must not remain staged after failed commit");
}

#[test]
fn item4_commit_refuses_mid_rebase_cherry_pick_and_revert() {
    let tmp = TempDir::new("item4-midop");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    checkpoints::capture(&repo, "tmid", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "edited\n").unwrap();
    checkpoints::capture_after(&repo, "tmid", 1).unwrap();
    let thread = make_thread("tmid", &repo, &repo, None, None, 1);

    let gdir = git::git_dir_path(&repo);
    std::fs::create_dir_all(gdir.join("rebase-merge")).unwrap();
    let err = work::commit(&thread, &Commit::default()).unwrap_err().to_string();
    assert!(err.to_lowercase().contains("rebase"), "expected rebase refusal, got: {err}");
    std::fs::remove_dir_all(gdir.join("rebase-merge")).unwrap();

    std::fs::write(gdir.join("CHERRY_PICK_HEAD"), "0000000000000000000000000000000000000000\n").unwrap();
    let err = work::commit(&thread, &Commit::default()).unwrap_err().to_string();
    assert!(err.to_lowercase().contains("cherry-pick"), "expected cherry-pick refusal, got: {err}");
    std::fs::remove_file(gdir.join("CHERRY_PICK_HEAD")).unwrap();

    std::fs::write(gdir.join("REVERT_HEAD"), "0000000000000000000000000000000000000000\n").unwrap();
    let err = work::commit(&thread, &Commit::default()).unwrap_err().to_string();
    assert!(err.to_lowercase().contains("revert"), "expected revert refusal, got: {err}");
    std::fs::remove_file(gdir.join("REVERT_HEAD")).unwrap();
}

#[test]
fn item4_commit_merge_head_refuses_unrelated_dirty_unless_explicit() {
    let tmp = TempDir::new("item4-merge-head");
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    git::git(&repo, &["checkout", "-q", "-b", "side"]).unwrap();
    std::fs::write(repo.join("a.txt"), "side\n").unwrap();
    git::git(&repo, &["commit", "-qam", "side"]).unwrap();
    git::git(&repo, &["checkout", "-q", "main"]).unwrap();
    std::fs::write(repo.join("a.txt"), "main\n").unwrap();
    git::git(&repo, &["commit", "-qam", "main"]).unwrap();

    // Start conflicting merge, resolve a.txt in turn 1, and leave an unrelated dirty file.
    let _ = git::git(&repo, &["merge", "side"]);
    checkpoints::capture(&repo, "tmh", 1).unwrap();
    std::fs::write(repo.join("a.txt"), "resolved\n").unwrap();
    checkpoints::capture_after(&repo, "tmh", 1).unwrap();
    std::fs::write(repo.join("unrelated.txt"), "do not sweep\n").unwrap();

    let thread = make_thread("tmh", &repo, &repo, None, None, 1);
    let err = work::commit(&thread, &Commit { message: "finish merge".into(), paths: vec![], ..Default::default() })
        .unwrap_err()
        .to_string();
    assert!(err.contains("unrelated.txt"), "must refuse and name unrelated dirty file: {err}");
    assert!(git::git_dir_path(&repo).join("MERGE_HEAD").exists(), "merge must still be open");

    // Passing unrelated.txt explicitly allows committing the merge.
    work::commit(
        &thread,
        &Commit { message: "finish merge".into(), paths: vec!["a.txt".into(), "unrelated.txt".into()], ..Default::default() },
    )
    .unwrap();
    assert!(!git::git_dir_path(&repo).join("MERGE_HEAD").exists());
}

// ---------------------------------------------------------------------------
// Item 6: merge() checks dirty/mid-op/identity, honest non-conflict vs conflict errors
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn item6_merge_checks_dirty_mid_op_and_honest_errors() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("item6-merge");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let root = tmp.path().join("code");
    let (cwd, branch, base) = work::place(&repo, &root, "m1", "Feature", true, None).unwrap();
    let thread = make_thread("m1", &repo, &cwd, branch.as_deref(), base.as_deref(), 1);

    std::fs::write(cwd.join("feat.txt"), "feat\n").unwrap();
    git::git(&cwd, &["add", "feat.txt"]).unwrap();
    git::git(&cwd, &["commit", "-q", "-m", "feat"]).unwrap();

    // Dirty project checkout must give a true sentence, not "does not go in cleanly".
    std::fs::write(repo.join("a.txt"), "dirty\n").unwrap();
    let err = work::merge(&thread).unwrap_err().to_string();
    assert!(!err.contains("does not go in"), "dirty error should not claim conflict: {err}");
    assert!(err.to_lowercase().contains("uncommitted") || err.to_lowercase().contains("dirty"), "{err}");
    git::git(&repo, &["checkout", "--", "a.txt"]).unwrap();

    // Mid-rebase project checkout must give a true sentence.
    let gdir = git::git_dir_path(&repo);
    std::fs::create_dir_all(gdir.join("rebase-merge")).unwrap();
    let err = work::merge(&thread).unwrap_err().to_string();
    assert!(err.to_lowercase().contains("rebase"), "expected rebase error, got: {err}");
    std::fs::remove_dir_all(gdir.join("rebase-merge")).unwrap();

    // Non-conflict merge failure (failing pre-merge-commit hook) passes on git's reason and does not say conflict.
    std::fs::write(repo.join("other.txt"), "main-advance\n").unwrap();
    git::git(&repo, &["add", "other.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "advance main"]).unwrap();
    let hook = repo.join(".git/hooks/pre-merge-commit");
    std::fs::write(&hook, "#!/bin/sh\necho MERGE_HOOK_BOOM\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let err = work::merge(&thread).unwrap_err().to_string();
    assert!(err.contains("MERGE_HOOK_BOOM"), "must pass on hook reason: {err}");
    assert!(!err.contains("does not go in"), "non-conflict failure must not say conflict: {err}");
    assert!(!gdir.join("MERGE_HEAD").exists(), "failed merge must leave checkout clean");
    std::fs::remove_file(&hook).unwrap();

    // Real conflict says "does not go in cleanly" and leaves checkout as it was.
    std::fs::write(cwd.join("a.txt"), "branch-version\n").unwrap();
    git::git(&cwd, &["commit", "-qam", "branch a"]).unwrap();
    std::fs::write(repo.join("a.txt"), "main-version\n").unwrap();
    git::git(&repo, &["commit", "-qam", "main a"]).unwrap();
    let err = work::merge(&thread).unwrap_err().to_string();
    assert!(err.contains("does not go into"), "real conflict should say so: {err}");
    assert!(!gdir.join("MERGE_HEAD").exists(), "aborted conflict must leave checkout clean");
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "main-version\n");
}

// ---------------------------------------------------------------------------
// Item 7: Project in a subfolder of a repository
// ---------------------------------------------------------------------------

#[test]
fn item7_subfolder_project_works_end_to_end() {
    let tmp = TempDir::new("item7-subfolder");
    let mono = tmp.path().join("mono");
    init_repo(&mono);
    let sub = mono.join("apps/web");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("app.txt"), "v1\n").unwrap();
    std::fs::write(mono.join("outside.txt"), "out1\n").unwrap();
    git::git(&mono, &["add", "-A"]).unwrap();
    git::git(&mono, &["commit", "-q", "-m", "monorepo"]).unwrap();

    checkpoints::capture(&sub, "tsubf", 1).unwrap();
    std::fs::write(sub.join("app.txt"), "v2\n").unwrap();
    std::fs::write(mono.join("outside.txt"), "out2\n").unwrap();
    checkpoints::capture_after(&sub, "tsubf", 1).unwrap();

    let thread = make_thread("tsubf", &sub, &sub, None, None, 1);

    // diff() shows only subfolder files, relative to cwd.
    let d = work::diff(&thread, None, None);
    assert!(d.why.is_none(), "diff should work in subfolder: {:?}", d.why);
    assert_eq!(d.files.len(), 1, "outside.txt must not appear: {:?}", d.files);
    assert_eq!(d.files[0].path, "app.txt");

    // status() reports git=true and only subfolder changed files relative to cwd.
    let st = work::status(&thread);
    assert_eq!(st["git"], true);
    let changed: Vec<&str> = st["changed"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert_eq!(changed, vec!["app.txt"]);

    // restore() restores only subfolder files and leaves outside.txt untouched.
    let kept = work::restore(&thread, 1).unwrap();
    assert!(kept.is_empty());
    assert_eq!(std::fs::read_to_string(sub.join("app.txt")).unwrap(), "v1\n");
    assert_eq!(std::fs::read_to_string(mono.join("outside.txt")).unwrap(), "out2\n");

    // commit() commits only subfolder files and leaves outside.txt uncommitted.
    checkpoints::capture(&sub, "tsubf", 2).unwrap();
    std::fs::write(sub.join("app.txt"), "v3\n").unwrap();
    checkpoints::capture_after(&sub, "tsubf", 2).unwrap();
    let thread = make_thread("tsubf", &sub, &sub, None, None, 2);
    work::commit(&thread, &Commit { message: "web change".into(), paths: vec![], ..Default::default() }).unwrap();
    let committed = git::git_readonly(&mono, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(committed.contains("apps/web/app.txt") && !committed.contains("outside.txt"), "{committed}");
    assert_eq!(std::fs::read_to_string(mono.join("outside.txt")).unwrap(), "out2\n");

    // own-branch worktree places cwd at the same subfolder inside the new worktree.
    let root = tmp.path().join("code");
    let (wt_cwd, branch, base) = work::place(&sub, &root, "subwt", "Sub feature", true, None).unwrap();
    assert!(wt_cwd.ends_with("apps/web"), "own-branch cwd should be subfolder: {}", wt_cwd.display());
    assert!(wt_cwd.join("app.txt").is_file());
    let wt_thread = make_thread("subwt", &sub, &wt_cwd, branch.as_deref(), base.as_deref(), 0);
    work::clear(&wt_thread, true).unwrap();
    assert!(!wt_cwd.exists());
}

// ---------------------------------------------------------------------------
// Item 8: pull_request remote & gh check, .env gitignore, deep clear, missing base status
// ---------------------------------------------------------------------------

#[test]
fn item8_env_copy_only_when_gitignored() {
    let tmp = TempDir::new("item8-env");
    let repo = tmp.path().join("repo");
    let tree = tmp.path().join("tree");
    init_repo(&repo);
    std::fs::create_dir_all(&tree).unwrap();

    std::fs::write(repo.join(".gitignore"), ".env.ignored\n").unwrap();
    git::git(&repo, &["add", ".gitignore"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "ignore env"]).unwrap();

    std::fs::write(repo.join(".env.ignored"), "SECRET=1\n").unwrap();
    std::fs::write(repo.join(".env.notignored"), "PUBLIC=1\n").unwrap();

    let copied = git::copy_env_files(&repo, &tree);
    assert_eq!(copied, 1, "only gitignored .env* files should be copied");
    assert!(tree.join(".env.ignored").exists());
    assert!(!tree.join(".env.notignored").exists());
}

#[cfg(unix)]
#[test]
fn item8_clear_unlinks_borrowed_node_modules_at_any_depth() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new("item8-clear");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    std::fs::create_dir_all(repo.join("packages/ui/node_modules/pkg")).unwrap();
    std::fs::write(repo.join("packages/ui/node_modules/pkg/index.js"), "ok\n").unwrap();
    std::fs::write(repo.join("packages/ui/pkg.json"), "{}\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git::git(&repo, &["add", "-A"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "ui"]).unwrap();

    let root = tmp.path().join("code");
    let (cwd, branch, base) = work::place(&repo, &root, "clr1", "Deep", true, None).unwrap();
    // Simulate a deep borrowed node_modules symlink.
    symlink(repo.join("packages/ui/node_modules"), cwd.join("packages/ui/node_modules")).unwrap();
    assert!(cwd.join("packages/ui/node_modules").is_symlink());

    let thread = make_thread("clr1", &repo, &cwd, branch.as_deref(), base.as_deref(), 0);
    work::clear(&thread, true).unwrap();
    assert!(!cwd.exists());
    assert!(repo.join("packages/ui/node_modules/pkg/index.js").is_file(), "real node_modules must survive");
}

#[test]
fn item8_status_reports_missing_base_branch() {
    let tmp = TempDir::new("item8-status");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let thread = make_thread("st1", &repo, &repo, Some("main"), Some("gone-branch"), 0);
    let st = work::status(&thread);
    assert_eq!(st["base_missing"], true, "expected base_missing=true, got: {st}");
    assert!(st["ahead"].is_null() && st["behind"].is_null(), "expected null ahead/behind, got: {st}");
}

#[test]
fn item8_pull_request_prefers_upstream_then_origin_and_checks_gh_before_push() {
    let tmp = TempDir::new("item8-pr");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let bare_a = tmp.path().join("aaa.git");
    let bare_origin = tmp.path().join("origin.git");
    let bare_up = tmp.path().join("upstream.git");
    for b in [&bare_a, &bare_origin, &bare_up] {
        std::fs::create_dir_all(b).unwrap();
        git::git(b, &["init", "--bare", "-q"]).unwrap();
    }
    git::git(&repo, &["remote", "add", "aaa", bare_a.to_str().unwrap()]).unwrap();
    git::git(&repo, &["remote", "add", "origin", bare_origin.to_str().unwrap()]).unwrap();
    git::git(&repo, &["remote", "add", "upstream", bare_up.to_str().unwrap()]).unwrap();

    let root = tmp.path().join("code");
    let (cwd, branch, base) = work::place(&repo, &root, "pr1", "PR test", true, None).unwrap();
    let branch_name = branch.as_deref().unwrap();
    // Without branch upstream configured, prefer `origin` over alphabetically first `aaa`.
    assert_eq!(work::pick_push_remote(&cwd, branch_name).unwrap(), "origin");
    // With branch upstream configured, prefer that upstream remote.
    git::git(&cwd, &["config", &format!("branch.{branch_name}.remote"), "upstream"]).unwrap();
    assert_eq!(work::pick_push_remote(&cwd, branch_name).unwrap(), "upstream");

    // Must check `gh` exists and is signed in BEFORE pushing anything to the remote.
    let thread = make_thread("pr1", &repo, &cwd, branch.as_deref(), base.as_deref(), 0);
    let err = work::pull_request_with_gh(&thread, "T", "B", false, "/nonexistent/tm-no-gh")
        .unwrap_err()
        .to_string();
    assert!(err.contains("not installed"), "expected not installed error, got: {err}");
    assert!(git::git_readonly(&bare_up, &["for-each-ref"]).unwrap().trim().is_empty(), "must not push when gh is missing");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fake_gh = tmp.path().join("fake-gh");
        std::fs::write(&fake_gh, "#!/bin/sh\necho 'not logged in' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&fake_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = work::pull_request_with_gh(&thread, "T", "B", false, fake_gh.to_str().unwrap())
            .unwrap_err()
            .to_string();
        assert!(err.contains("not signed in"), "expected not signed in error, got: {err}");
        assert!(git::git_readonly(&bare_up, &["for-each-ref"]).unwrap().trim().is_empty(), "must not push when gh is not signed in");
    }
}
