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
