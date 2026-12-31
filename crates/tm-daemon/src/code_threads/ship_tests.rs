//! Tests for ship (commit, push, PR in one go, streaming hooks, cancellation) and words.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tm_harness::{Harness, HarnessEvent, PermissionGate, RunSummary, Usage, WorkerTask};
use tokio::sync::mpsc;

use super::pull::GH_ENV_LOCK;
use super::ship::{ShipRequest, WordsRequest, parse_words_json, strip_ansi};
use super::{Mode, New, Threads};
use crate::git;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "tm-ship-test-{tag}-{}-{}",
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

struct GhEnvGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    prev: Option<std::ffi::OsString>,
}

impl GhEnvGuard {
    fn set(path: &Path) -> Self {
        let lock = GH_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("TASKMASTER_GH");
        unsafe {
            std::env::set_var("TASKMASTER_GH", path);
        }
        Self { _lock: lock, prev }
    }
}

impl Drop for GhEnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var("TASKMASTER_GH", v),
                None => std::env::remove_var("TASKMASTER_GH"),
            }
        }
    }
}

#[derive(Clone)]
struct FakeHarness {
    reply: String,
    tokens: u64,
}

#[async_trait]
impl Harness for FakeHarness {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn run(
        &self,
        _task: WorkerTask,
        _gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary> {
        let _ = events.send(HarnessEvent::Text { text: self.reply.clone() }).await;
        Ok(RunSummary {
            ok: true,
            usage: Usage { input: self.tokens, output: 0, cache_read: 0, cache_write: 0 },
            ..Default::default()
        })
    }
}

fn factory(reply: &str, tokens: u64) -> crate::api::HarnessFactory {
    let h = Arc::new(FakeHarness { reply: reply.to_string(), tokens });
    Arc::new(move |_| Ok(Arc::clone(&h) as Arc<dyn Harness>))
}

fn init_repo_with_bare_remote(base: &Path) -> (PathBuf, PathBuf) {
    let bare = base.join("remote.git");
    let repo = base.join("repo");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git::git(&bare, &["init", "--bare", "-q", "-b", "main"]).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "tester@example.invalid"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git::git(&repo, args).unwrap();
    }
    std::fs::write(repo.join("a.txt"), "initial\n").unwrap();
    git::git(&repo, &["add", "a.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "initial"]).unwrap();
    git::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
    git::git(&repo, &["push", "-q", "-u", "origin", "main"]).unwrap();
    (repo, bare)
}

#[cfg(unix)]
fn write_hook(repo: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hooks_dir = git::git_path(repo, "hooks").unwrap();
    std::fs::create_dir_all(&hooks_dir).unwrap();
    let path = hooks_dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
}

#[cfg(unix)]
fn write_fake_gh(dir: &Path, args_log: &Path, pr_url: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-gh.sh");
    let body = format!(
        "#!/bin/sh\n\
         echo \"$*\" >> \"{}\"\n\
         if [ \"$1\" = \"auth\" ] && [ \"$2\" = \"status\" ]; then\n\
           echo \"Logged in\"\n\
           exit 0\n\
         fi\n\
         if [ \"$1\" = \"pr\" ] && [ \"$2\" = \"create\" ]; then\n\
           echo \"Creating pull request...\"\n\
           echo \"{pr_url}\"\n\
           exit 0\n\
         fi\n\
         exit 0\n",
        args_log.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script
}

fn wait_ship_done(threads: &Threads, id: &str, timeout: Duration) -> serde_json::Value {
    let deadline = Instant::now() + timeout;
    loop {
        let open = threads.get(id).unwrap();
        let ship = open.shown()["ship"].clone();
        if ship["state"].as_str().is_some_and(|s| s != "going") {
            return ship;
        }
        assert!(Instant::now() < deadline, "ship did not finish in time: {ship}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn ship_all_in_one_go_against_local_bare_repo() {
    let tmp = TempDir::new("all-in-one");
    let (repo, bare) = init_repo_with_bare_remote(tmp.path());
    let args_log = tmp.path().join("gh-args.log");
    let pr_url = "https://github.com/example/demo/pull/7";
    let fake_gh = write_fake_gh(tmp.path(), &args_log, pr_url);
    let _gh = GhEnvGuard::set(&fake_gh);

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Add greeting".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: true,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "hello world\n").unwrap();

    threads
        .ship(
            &t.id,
            ShipRequest {
                commit: true,
                push: true,
                pull: true,
                message: "add greeting".into(),
                paths: vec!["a.txt".into()],
                title: "Add greeting".into(),
                body: "Adds a greeting.".into(),
                draft: true,
                ..Default::default()
            },
        )
        .unwrap();

    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(10));
    assert_eq!(ship["state"], "done", "unexpected ship result: {ship}");
    assert_eq!(ship["url"], pr_url);
    let sha = ship["commit"].as_str().expect("commit sha");
    assert!(!sha.is_empty());

    // Thread metadata updated and shipped log entry recorded.
    assert_eq!(open.view().pr.as_deref(), Some(pr_url));
    let entries = open.page(None)["entries"].as_array().unwrap().clone();
    let shipped = entries.iter().find(|e| e["kind"] == "shipped").expect("shipped log entry");
    assert_eq!(shipped["commit"], sha);
    assert_eq!(shipped["url"], pr_url);
    assert_eq!(shipped["branch"], t.branch.as_deref().unwrap());

    // Branch was actually pushed to the local bare repository.
    let remote_sha = git::git(&bare, &["rev-parse", t.branch.as_deref().unwrap()]).unwrap();
    assert_eq!(remote_sha.trim(), sha);

    // gh received `--draft` and `--title`.
    let logged = std::fs::read_to_string(&args_log).unwrap();
    assert!(logged.contains("auth status"), "expected auth status check: {logged}");
    assert!(logged.contains("pr create") && logged.contains("--draft"), "expected pr create --draft: {logged}");

    // Clearing finished ship removes `ship` from the view.
    threads.clear_or_stop_ship(&t.id).unwrap();
    assert!(open.shown().get("ship").is_none());
}

#[cfg(unix)]
#[test]
fn ship_streams_slow_hook_output_before_it_ends() {
    let tmp = TempDir::new("slow-hook");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    write_hook(
        &repo,
        "pre-commit",
        "printf '\\033[32mstep1-progress\\rstep1-done\\033[0m\\n'\n\
         sleep 0.6\n\
         echo 'step2-done'",
    );

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Slow hook test".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "hooked\n").unwrap();

    threads
        .ship(
            &t.id,
            ShipRequest { commit: true, message: "hook commit".into(), paths: vec!["a.txt".into()], ..Default::default() },
        )
        .unwrap();

    // Observe `step1-done` while ship is STILL `going`, before `step2-done` finishes.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_mid_stream = false;
    while Instant::now() < deadline {
        let ship = open.shown()["ship"].clone();
        let state = ship["state"].as_str().unwrap_or("");
        let lines = ship["lines"].as_str().unwrap_or("");
        if state == "going" && lines.contains("step1-done") {
            assert!(!lines.contains("\x1b["), "ANSI must be stripped: {lines:?}");
            assert!(!lines.contains("step1-progress"), "\\r progress line must be overwritten: {lines:?}");
            saw_mid_stream = true;
            break;
        }
        if state != "going" {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(saw_mid_stream, "expected to observe hook output before commit ended");

    let final_ship = wait_ship_done(&threads, &t.id, Duration::from_secs(5));
    assert_eq!(final_ship["state"], "done");
    assert!(final_ship["lines"].as_str().unwrap().contains("step2-done"));
}

#[cfg(unix)]
#[test]
fn ship_failing_hook_restores_index_and_reports_words() {
    let tmp = TempDir::new("fail-hook");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    write_hook(&repo, "pre-commit", "echo 'lint check exploded on a.txt' >&2\nexit 1");

    // Stage an unrelated file beforehand so we can verify the index is restored byte-for-byte.
    std::fs::write(repo.join("keep.txt"), "staged by person\n").unwrap();
    git::git(&repo, &["add", "keep.txt"]).unwrap();
    let idx_path = git::git_path(&repo, "index").unwrap();
    let idx_before = std::fs::read(&idx_path).unwrap();

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Fail hook".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "bad code\n").unwrap();

    threads
        .ship(
            &t.id,
            ShipRequest { commit: true, message: "should fail".into(), paths: vec!["a.txt".into()], ..Default::default() },
        )
        .unwrap();

    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(5));
    assert_eq!(ship["state"], "failed");
    let err = ship["error"].as_str().unwrap_or("");
    assert!(err.contains("lint check exploded on a.txt"), "error must include hook words: {err}");
    let idx_after = std::fs::read(&idx_path).unwrap();
    assert_eq!(idx_before, idx_after, "index must be restored byte-for-byte after hook failure");
}

#[cfg(unix)]
#[test]
fn ship_stop_in_middle_of_hook_kills_group_and_restores_index() {
    let tmp = TempDir::new("stop-hook");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    let pid_file = tmp.path().join("hook-child.pid");
    let ready_file = tmp.path().join("hook.ready");
    write_hook(
        &repo,
        "pre-commit",
        &format!(
            "sleep 30 &\n\
             echo $! > \"{}\"\n\
             touch \"{}\"\n\
             echo 'hook started'\n\
             sleep 30",
            pid_file.display(),
            ready_file.display()
        ),
    );

    let idx_path = git::git_path(&repo, "index").unwrap();
    let idx_before = std::fs::read(&idx_path).unwrap();

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Stop hook".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "stopping\n").unwrap();

    threads
        .ship(
            &t.id,
            ShipRequest { commit: true, message: "stopped".into(), paths: vec!["a.txt".into()], ..Default::default() },
        )
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready_file.exists() {
        assert!(Instant::now() < deadline, "hook never started");
        std::thread::sleep(Duration::from_millis(20));
    }

    threads.clear_or_stop_ship(&t.id).unwrap();
    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(5));
    assert_eq!(ship["state"], "stopped");

    let idx_after = std::fs::read(&idx_path).unwrap();
    assert_eq!(idx_before, idx_after, "index must be restored byte-for-byte after stop");

    if let Ok(pid_str) = std::fs::read_to_string(&pid_file)
        && let Ok(pid) = pid_str.trim().parse::<i32>()
    {
        std::thread::sleep(Duration::from_millis(100));
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "grandchild process {pid} should have been killed");
    }
}

#[test]
fn ship_rejected_push_explains_non_fast_forward() {
    let tmp = TempDir::new("rejected-push");
    let (repo, bare) = init_repo_with_bare_remote(tmp.path());

    // Push a conflicting commit to `origin/main` from a second clone.
    let other = tmp.path().join("other");
    git::clone_repo(bare.to_str().unwrap(), &other, None).unwrap();
    for args in [
        &["config", "user.name", "Other"][..],
        &["config", "user.email", "other@example.invalid"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git::git(&other, args).unwrap();
    }
    std::fs::write(other.join("other.txt"), "from server\n").unwrap();
    git::git(&other, &["add", "other.txt"]).unwrap();
    git::git(&other, &["commit", "-q", "-m", "server commit"]).unwrap();
    git::git(&other, &["push", "-q", "origin", "main"]).unwrap();

    // Make a local commit on `repo` main so push is non-fast-forward.
    std::fs::write(repo.join("a.txt"), "local commit\n").unwrap();
    git::git(&repo, &["add", "a.txt"]).unwrap();
    git::git(&repo, &["commit", "-q", "-m", "local"]).unwrap();

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Rejected push".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();

    threads
        .ship(&t.id, ShipRequest { push: true, ..Default::default() })
        .unwrap();

    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(5));
    assert_eq!(ship["state"], "failed");
    let err = ship["error"].as_str().unwrap_or("");
    assert!(
        err.contains("commits that are not here") && err.contains("Bring them in"),
        "expected friendly non-fast-forward message, got: {err}"
    );
}

#[test]
fn ship_pull_on_default_branch_refuses_before_committing() {
    let tmp = TempDir::new("default-branch");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    let head_before = git::head(&repo).unwrap();

    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Main PR attempt".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "should not commit\n").unwrap();

    threads
        .ship(
            &t.id,
            ShipRequest {
                commit: true,
                push: true,
                pull: true,
                message: "nope".into(),
                paths: vec!["a.txt".into()],
                ..Default::default()
            },
        )
        .unwrap();

    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(5));
    assert_eq!(ship["state"], "failed");
    assert_eq!(git::head(&repo).unwrap(), head_before, "preflight must fail before committing");
}

#[tokio::test]
async fn words_drafts_json_counts_tokens_and_falls_back_when_unreadable() {
    let tmp = TempDir::new("words");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    std::fs::write(repo.join("a.txt"), "updated line\n").unwrap();

    let threads = Threads::at(
        tmp.path().join("state1"),
        factory("```json\n{\"title\": \"Update a.txt\", \"body\": \"Replaces initial text.\"}\n```", 123),
    );
    let open = threads
        .make(New {
            project: repo.clone(),
            text: "Update greeting".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let id = open.view().id;

    let reply = threads
        .words(&id, WordsRequest { kind: "commit".into(), paths: vec!["a.txt".into()] })
        .await
        .unwrap();
    assert_eq!(reply.title, "Update a.txt");
    assert_eq!(reply.body, "Replaces initial text.");
    assert!(!reply.plain);
    assert_eq!(open.view().tokens, 123);
    // Nothing written into the thread's log.
    assert!(open.page(None)["entries"].as_array().unwrap().is_empty());

    // Unparseable response falls back to thread title + empty body + plain: true.
    let threads2 = Threads::at(tmp.path().join("state2"), factory("not json at all", 10));
    let open2 = threads2
        .make(New {
            project: repo.clone(),
            text: "Fallback title".into(),
            engine: "fake".into(),
            mode: Mode::Free,
            own_branch: false,
            ..Default::default()
        })
        .unwrap();
    let reply2 = threads2
        .words(&open2.view().id, WordsRequest { kind: "commit".into(), paths: vec![] })
        .await
        .unwrap();
    assert_eq!(reply2.title, "Fallback title");
    assert_eq!(reply2.body, "");
    assert!(reply2.plain);
}

#[test]
fn strip_ansi_and_lenient_words_json_helpers() {
    assert_eq!(strip_ansi("\x1b[31merror\x1b[0m ok"), "error ok");
    let parsed = parse_words_json("Here you go:\n{\"title\": \"Fix bug\", \"body\": \"Details\"}\n").unwrap();
    assert_eq!(parsed.title, "Fix bug");
    assert_eq!(parsed.body, "Details");
    assert!(!parsed.plain);
}

#[cfg(unix)]
#[test]
fn ship_does_not_wait_for_what_a_hook_left_running() {
    let tmp = TempDir::new("left-running");
    let (repo, _) = init_repo_with_bare_remote(tmp.path());
    write_hook(&repo, "pre-commit", "sleep 20 &\necho checked");
    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads.make(New { project: repo.clone(), text: "Left".into(), engine: "fake".into(), mode: Mode::Free, ..Default::default() }).unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "left\n").unwrap();
    let began = Instant::now();
    threads.ship(&t.id, ShipRequest { commit: true, message: "left".into(), paths: vec!["a.txt".into()], ..Default::default() }).unwrap();
    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(10));
    assert_eq!(ship["state"], "done", "{ship}");
    assert!(began.elapsed() < Duration::from_secs(8));
}

#[cfg(unix)]
#[test]
fn a_branch_that_follows_the_base_is_pushed_under_its_own_name() {
    let tmp = TempDir::new("follows");
    let (repo, bare) = init_repo_with_bare_remote(tmp.path());
    git::git(&repo, &["fetch", "-q", "origin"]).unwrap();
    git::git(&repo, &["checkout", "-q", "-b", "work", "--track", "origin/main"]).unwrap();
    let before = git::git(&bare, &["rev-parse", "main"]).unwrap();
    let threads = Threads::at(tmp.path().join("state"), factory("{}", 0));
    let open = threads.make(New { project: repo.clone(), text: "Follow".into(), engine: "fake".into(), mode: Mode::Free, ..Default::default() }).unwrap();
    let t = open.view();
    std::fs::write(t.cwd.join("a.txt"), "mine\n").unwrap();
    threads.ship(&t.id, ShipRequest { commit: true, push: true, message: "mine".into(), paths: vec!["a.txt".into()], ..Default::default() }).unwrap();
    let ship = wait_ship_done(&threads, &t.id, Duration::from_secs(10));
    assert_eq!(ship["state"], "done", "{ship}");
    assert_eq!(git::git(&bare, &["rev-parse", "main"]).unwrap(), before);
    assert!(git::git(&bare, &["rev-parse", "--verify", "work"]).is_ok());
}

#[test]
fn words_are_about_the_chosen_files_only() {
    let patch = "diff --git a/a.txt b/a.txt\n+one\ndiff --git a/new b/new\n+two\ndiff --git a/theirs b/theirs\n+three\n";
    let out = super::ship::only_files(patch, &["a.txt".into(), "new".into()]);
    assert!(out.contains("+one") && out.contains("+two") && !out.contains("+three"));
}
