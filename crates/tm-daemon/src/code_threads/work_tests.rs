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
