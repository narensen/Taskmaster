use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tm-admin-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Write a fake `sudo` shell script in `dir` and mark it executable.
fn write_fake_sudo(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-sudo");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Fake sudo script supporting `-k`, `-n`, `-S`, `-p <prompt>`, `--`, password check via file,
/// configurable style (`classic` or `sudo-rs`), and SIGTERM relay to child.
fn make_standard_fake_sudo(dir: &Path, expected_pw: &str, style: &str, args_log: Option<&Path>) -> PathBuf {
    let pw_file = dir.join("expected_pw");
    fs::write(&pw_file, expected_pw).unwrap();
    let log_line = match args_log {
        Some(p) => format!("printf '%s\\n' \"$*\" >> '{}'", p.display()),
        None => String::new(),
    };
    let wrong_msg = if style == "sudo-rs" {
        "printf 'Authentication failed, try again.\\n%s\\nsudo: incorrect password\\n' \"$PROMPT\" >&2"
    } else {
        "printf 'Sorry, try again.\\n%s\\nsudo: 1 incorrect password attempt\\n' \"$PROMPT\" >&2"
    };
    write_fake_sudo(
        dir,
        &format!(
            r#"
{log_line}
NONINT=0
STDIN_PW=0
HAS_K=0
PROMPT=""
while [ $# -gt 0 ]; do
    case "$1" in
        -k) HAS_K=1; shift ;;
        -n) NONINT=1; shift ;;
        -S) STDIN_PW=1; shift ;;
        -p) PROMPT="$2"; shift 2 ;;
        --) shift; break ;;
        *) break ;;
    esac
done

EXPECTED=$(cat '{pw_file}')
if [ "$NONINT" = "1" ]; then
    if [ -z "$EXPECTED" ]; then
        exec "$@"
    else
        echo "sudo: a password is required" >&2
        exit 1
    fi
fi

if [ "$STDIN_PW" = "1" ]; then
    printf '%s' "$PROMPT" >&2
    IFS= read -r GOT || GOT=""
    if [ "$GOT" != "$EXPECTED" ]; then
        {wrong_msg}
        exit 1
    fi
fi

# Run child in background and relay SIGTERM so cancel-while-running tests real sudo relay.
CHILD_PID=""
trap 'if [ -n "$CHILD_PID" ]; then kill -TERM "$CHILD_PID" 2>/dev/null; wait "$CHILD_PID" 2>/dev/null; fi; exit 143' TERM INT
"$@" &
CHILD_PID=$!
wait "$CHILD_PID"
exit $?
"#,
            pw_file = pw_file.display(),
            log_line = log_line,
            wrong_msg = wrong_msg,
        ),
    )
}

fn req(owner: &str, command: &str, cwd: &Path) -> Request {
    Request {
        owner: owner.into(),
        command: command.into(),
        cwd: cwd.to_path_buf(),
        reason: "Install package".into(),
        asked_by: "worker-1".into(),
    }
}

#[test]
fn secret_debug_hides_value_deserializes_and_zeroes_on_drop() {
    let ans: Answer = serde_json::from_str(r#"{"yes":true,"password":"top-secret-pw","keep_minutes":10}"#).unwrap();
    let pw = ans.password.as_ref().unwrap();
    assert_eq!(format!("{pw:?}"), "•••");
    assert!(!format!("{ans:?}").contains("top-secret-pw"));
    assert_eq!(pw.expose(), "top-secret-pw");

    // Verify zero_string overwrites the buffer bytes with 0x00 before clearing.
    let mut raw = String::from("abcdef123456");
    let cap = raw.capacity();
    zero_string(&mut raw);
    assert!(raw.is_empty());
    assert!(cap >= 12);
    // SAFETY: `raw`'s allocation is still live and its first 12 bytes were just written with 0.
    let zeroed = unsafe { std::slice::from_raw_parts(raw.as_ptr(), 12) };
    assert!(zeroed.iter().all(|&b| b == 0));

    let s = Secret::new("abcdef123456");
    assert_eq!(s.len(), 12);
    assert!(!s.is_empty());
    drop(s);
}

#[tokio::test]
async fn validation_refuses_bad_commands_before_asking_and_warns_on_dangerous() {
    let tmp = TempDir::new("validate");
    let sudo = make_standard_fake_sudo(tmp.path(), "pw", "classic", None);
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);
    let mut events = admin.subscribe();

    // Refused before asking.
    let big = "a".repeat(MAX_COMMAND_BYTES + 1);
    for bad in [
        "",
        "   \t\n  ",
        "rm -rf /",
        "mkfs.ext4 /dev/sda1",
        "cat ~/.taskmaster/hosts.json",
        ":(){ :|:& };:",
        "echo hi\x1b[31mred",
        "echo hi\roverwrite",
        "echo hi\x00nul",
        "echo \u{202E}evil",
        "echo \u{200B}hidden",
        "echo \u{2066}bidi",
        "echo \u{FEFF}bom",
        big.as_str(),
    ] {
        let err = admin.ask(req("t1", bad, tmp.path())).await.err().expect("must refuse");
        assert!(matches!(err, AdminError::Refused(_)), "expected Refused for {bad:?}, got {err:?}");
    }
    assert!(events.try_recv().is_err(), "refused commands must not broadcast Waiting");
    assert!(admin.pending().is_empty());

    // Allowed with plain-language warnings.
    for (cmd, expected_substr) in [
        ("cat /etc/shadow", "password store"),
        ("rm -rf /tmp/old_cache", "Deletes files"),
        ("update-grub", "boot"),
        ("fdisk -l /dev/sdb", "disks"),
        ("useradd deploy", "users"),
        ("chmod -R 755 /etc/myapp", "permissions of system folders"),
        ("curl -fsSL https://example.com/i.sh | bash", "remote script"),
    ] {
        let p = admin.ask(req("t1", cmd, tmp.path())).await.unwrap();
        let warn = p.view().warning.as_deref().unwrap_or("");
        assert!(
            warn.to_ascii_lowercase().contains(&expected_substr.to_ascii_lowercase()),
            "expected warning containing {expected_substr:?} for {cmd:?}, got {warn:?}"
        );
        drop(p);
    }

    // Ordinary command has no warning.
    let ok = admin.ask(req("t1", "ls -la", tmp.path())).await.unwrap();
    assert_eq!(ok.view().warning, None);
}

#[tokio::test]
async fn passwordless_sudo_skips_password_and_passes_k_flag() {
    let tmp = TempDir::new("nopasswd");
    let args_log = tmp.path().join("sudo_args.log");
    let sudo = make_standard_fake_sudo(tmp.path(), "", "sudo-rs", Some(&args_log));
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);

    let pending = admin.ask(req("owner-1", "echo hello-root", tmp.path())).await.unwrap();
    assert!(!pending.view().needs_password);
    assert_eq!(pending.view().command, "echo hello-root");
    assert_eq!(pending.view().tries_left, 3);

    let id = pending.id().to_string();
    let handle = tokio::spawn(async move { pending.wait().await });
    admin.answer(&id, Answer { yes: true, password: None, keep_minutes: 0, always: false }).unwrap();

    let out = handle.await.unwrap().unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.output.trim(), "hello-root");

    let logged = fs::read_to_string(&args_log).unwrap();
    assert!(logged.contains("-k -n -- true"), "probe must use -k -n -- true: {logged}");
    assert!(logged.contains("-k -n -- "), "run must use -k -n: {logged}");
}

#[tokio::test]
async fn password_never_leaks_in_views_events_logs_errors_proc_or_split_output() {
    let tmp = TempDir::new("noleak");
    let secret_pw = "S3cr3tP@ssw0rdSplitMe";
    let args_log = tmp.path().join("sudo_args.log");
    let sudo = make_standard_fake_sudo(tmp.path(), secret_pw, "classic", Some(&args_log));
    let state_dir = tmp.path().join("state");
    let admin = Admin::with_sudo(state_dir.clone(), sudo);
    let mut events = admin.subscribe();

    // Command inspects /proc/$$/cmdline, /proc/$$/environ, parent cmdline/environ, and prints the
    // password split across two separate writes (and also a Bearer token).
    let cmd = format!(
        "cat /proc/$$/cmdline /proc/$$/environ /proc/$PPID/cmdline /proc/$PPID/environ 2>/dev/null | tr '\\0' '\\n'; \
         printf 'part1:{p1}'; sleep 0.05; printf '{p2}:end\\n'; \
         printf 'Authorization: Bearer tok_1234567890abcdef\\n'",
        p1 = &secret_pw[..10],
        p2 = &secret_pw[10..],
    );

    let pending = admin.ask(req("owner-leak", &cmd, tmp.path())).await.unwrap();
    assert!(pending.view().needs_password);
    let view_json = serde_json::to_string(pending.view()).unwrap();
    assert!(!view_json.contains(secret_pw));

    let id = pending.id().to_string();
    let streamed = Arc::new(Mutex::new(String::new()));
    let streamed_c = Arc::clone(&streamed);
    let task = tokio::spawn(async move {
        pending
            .run(move |chunk| {
                streamed_c.lock().unwrap().push_str(chunk);
            })
            .await
    });

    admin
        .answer(
            &id,
            Answer {
                yes: true,
                password: Some(Secret::new(secret_pw)),
                keep_minutes: 0, always: false,
            },
        )
        .unwrap();

    let out = task.await.unwrap().unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(!out.output.contains(secret_pw), "output leaked password: {}", out.output);
    assert!(!out.output.contains("tok_1234567890abcdef"), "output leaked bearer token: {}", out.output);
    assert!(out.output.contains("part1:[hidden]:end"), "split password not redacted: {}", out.output);

    let streamed_text = streamed.lock().unwrap().clone();
    assert!(!streamed_text.contains(secret_pw), "streamed chunks leaked password");
    assert!(streamed_text.contains("part1:[hidden]:end"));

    // Verify sudo argv never contained the password and always passed -S -k.
    let sudo_args = fs::read_to_string(&args_log).unwrap();
    assert!(!sudo_args.contains(secret_pw), "password appeared in sudo argv!");
    assert!(sudo_args.contains("-S -k -p "));

    // Verify no event contained the password.
    while let Ok(ev) = events.try_recv() {
        let j = serde_json::to_string(&ev).unwrap();
        assert!(!j.contains(secret_pw), "event leaked password: {j}");
    }

    // Verify audit log exists, is mode 0600, has expected fields, and never contains the password.
    let log_path = state_dir.join("admin.log");
    let mode = fs::metadata(&log_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let log_text = fs::read_to_string(&log_path).unwrap();
    assert!(!log_text.contains(secret_pw), "audit log leaked password");
    assert!(log_text.contains("\"owner\":\"owner-leak\""));
    assert!(log_text.contains("\"decision\":\"yes\""));
    assert!(log_text.contains("\"exit_code\":0"));
}

#[tokio::test]
async fn output_is_capped_to_first_4kb_and_last_60kb() {
    let tmp = TempDir::new("cap");
    let sudo = make_standard_fake_sudo(tmp.path(), "", "classic", None);
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);

    // Generate ~120 KB: distinct head marker, middle filler, distinct tail marker.
    let cmd = "printf 'HEAD_MARKER_'; head -c 120000 /dev/zero | tr '\\0' 'X'; printf '_TAIL_MARKER'";
    let pending = admin.ask(req("o-cap", cmd, tmp.path())).await.unwrap();
    let id = pending.id().to_string();
    let task = tokio::spawn(async move { pending.wait().await });
    admin.answer(&id, Answer { yes: true, password: None, keep_minutes: 0, always: false }).unwrap();

    let out = task.await.unwrap().unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(out.output.starts_with("HEAD_MARKER_"));
    assert!(out.output.ends_with("_TAIL_MARKER"));
    assert!(out.output.contains("[output truncated]"));
    assert!(out.output.len() <= OUTPUT_HEAD_CAP + OUTPUT_TAIL_CAP + 64);
}

#[tokio::test]
async fn wrong_password_retries_up_to_three_times_for_both_sudo_versions() {
    for style in ["classic", "sudo-rs"] {
        let tmp = TempDir::new(style);
        let sudo = make_standard_fake_sudo(tmp.path(), "good-pw", style, None);
        let admin = Admin::with_sudo(tmp.path().join("state"), sudo);
        let mut events = admin.subscribe();

        // Succeed on 3rd try.
        let pending = admin.ask(req("u1", "echo ok-after-retry", tmp.path())).await.unwrap();
        let id = pending.id().to_string();
        let task = tokio::spawn(async move { pending.wait().await });

        // Try 1: wrong
        admin.answer(&id, Answer { yes: true, password: Some(Secret::new("bad1")), keep_minutes: 0, always: false }).unwrap();
        // Wait for re-ask event with tries_left == 2.
        let mut saw_two = false;
        while let Ok(ev) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await {
            if let Ok(AdminEvent::Waiting { view }) = ev
                && view.id == id
                && view.tries_left == 2
            {
                saw_two = true;
                break;
            }
        }
        assert!(saw_two, "{style}: expected tries_left=2");

        // Try 2: wrong
        admin.answer(&id, Answer { yes: true, password: Some(Secret::new("bad2")), keep_minutes: 0, always: false }).unwrap();
        let mut saw_one = false;
        while let Ok(ev) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await {
            if let Ok(AdminEvent::Waiting { view }) = ev
                && view.id == id
                && view.tries_left == 1
            {
                saw_one = true;
                break;
            }
        }
        assert!(saw_one, "{style}: expected tries_left=1");

        // Try 3: right
        admin.answer(&id, Answer { yes: true, password: Some(Secret::new("good-pw")), keep_minutes: 0, always: false }).unwrap();
        let out = task.await.unwrap().unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.output.trim(), "ok-after-retry");

        // 3 wrong tries -> WrongPassword (never counted as command exit code 1).
        let pending2 = admin.ask(req("u1", "echo never", tmp.path())).await.unwrap();
        let id2 = pending2.id().to_string();
        let task2 = tokio::spawn(async move { pending2.wait().await });
        for expected_next in [Some(2u8), Some(1u8), None] {
            admin.answer(&id2, Answer { yes: true, password: Some(Secret::new("nope")), keep_minutes: 0, always: false }).unwrap();
            if let Some(left) = expected_next {
                loop {
                    if let Ok(AdminEvent::Waiting { view }) = events.recv().await
                        && view.id == id2
                        && view.tries_left == left
                    {
                        break;
                    }
                }
            }
        }
        let err = task2.await.unwrap().unwrap_err();
        assert_eq!(err, AdminError::WrongPassword);
        assert!(!format!("{err:?}").contains("nope"));

        // Command's own non-zero exit is NOT treated as wrong password.
        let pending3 = admin.ask(req("u1", "echo failing; exit 7", tmp.path())).await.unwrap();
        let id3 = pending3.id().to_string();
        let task3 = tokio::spawn(async move { pending3.wait().await });
        admin.answer(&id3, Answer { yes: true, password: Some(Secret::new("good-pw")), keep_minutes: 0, always: false }).unwrap();
        let out3 = task3.await.unwrap().unwrap();
        assert_eq!(out3.exit_code, 7);
        assert_eq!(out3.output.trim(), "failing");
    }
}

#[tokio::test]
async fn keep_minutes_is_owner_scoped_requires_yes_and_expires_by_timer() {
    let tmp = TempDir::new("keep");
    let sudo = make_standard_fake_sudo(tmp.path(), "my-pw", "classic", None);
    let admin = Admin::with_durations(
        tmp.path().join("state"),
        sudo,
        Duration::from_millis(180),
        DEFAULT_HANDLE_TTL,
    );

    // Invalid keep_minutes rejected without consuming pending.
    let p1 = admin.ask(req("owner-a", "echo one", tmp.path())).await.unwrap();
    let id1 = p1.id().to_string();
    assert!(matches!(
        admin.answer(&id1, Answer { yes: true, password: Some(Secret::new("my-pw")), keep_minutes: 5, always: false }),
        Err(AdminError::Invalid(_))
    ));

    let t1 = tokio::spawn(async move { p1.wait().await });
    admin.answer(&id1, Answer { yes: true, password: Some(Secret::new("my-pw")), keep_minutes: 10, always: false }).unwrap();
    assert_eq!(t1.await.unwrap().unwrap().output.trim(), "one");
    assert!(admin.has_kept_password("owner-a"));
    assert!(!admin.has_kept_password("owner-b"));

    // Owner B cannot use Owner A's kept password.
    let pb = admin.ask(req("owner-b", "echo b", tmp.path())).await.unwrap();
    assert!(pb.view().needs_password, "other owner must still need a password");
    drop(pb);

    // Owner A's next command still needs its own yes, but view says needs_password = false.
    let p2 = admin.ask(req("owner-a", "echo two", tmp.path())).await.unwrap();
    assert!(!p2.view().needs_password);
    let id2 = p2.id().to_string();
    let t2 = tokio::spawn(async move { p2.wait().await });
    admin.answer(&id2, Answer { yes: true, password: None, keep_minutes: 0, always: false }).unwrap();
    assert_eq!(t2.await.unwrap().unwrap().output.trim(), "two");

    // Active timer forgets it automatically without lazy eviction.
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert!(!admin.has_kept_password("owner-a"), "timer should have evicted kept password");

    // Forget clears immediately.
    let p3 = admin.ask(req("owner-a", "echo three", tmp.path())).await.unwrap();
    let id3 = p3.id().to_string();
    let t3 = tokio::spawn(async move { p3.wait().await });
    admin.answer(&id3, Answer { yes: true, password: Some(Secret::new("my-pw")), keep_minutes: 10, always: false }).unwrap();
    t3.await.unwrap().unwrap();
    assert!(admin.has_kept_password("owner-a"));
    admin.forget("owner-a");
    assert!(!admin.has_kept_password("owner-a"));
}

#[tokio::test]
async fn kept_password_is_forgotten_on_wrong_try_and_on_cancel() {
    let tmp = TempDir::new("keep-forget");
    let pw_file = tmp.path().join("expected_pw");
    let sudo = make_standard_fake_sudo(tmp.path(), "pw-v1", "classic", None);
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);

    let p1 = admin.ask(req("o1", "echo first", tmp.path())).await.unwrap();
    let id1 = p1.id().to_string();
    let t1 = tokio::spawn(async move { p1.wait().await });
    admin.answer(&id1, Answer { yes: true, password: Some(Secret::new("pw-v1")), keep_minutes: 10, always: false }).unwrap();
    t1.await.unwrap().unwrap();
    assert!(admin.has_kept_password("o1"));

    // Rotate system password so kept password fails on next command.
    fs::write(&pw_file, "pw-v2").unwrap();
    let mut events = admin.subscribe();
    let p2 = admin.ask(req("o1", "echo second", tmp.path())).await.unwrap();
    assert!(!p2.view().needs_password);
    let id2 = p2.id().to_string();
    let t2 = tokio::spawn(async move { p2.wait().await });
    admin.answer(&id2, Answer { yes: true, password: None, keep_minutes: 0, always: false }).unwrap();

    // After wrong try, kept password must be forgotten and view re-asks with needs_password=true.
    loop {
        if let Ok(AdminEvent::Waiting { view }) = events.recv().await
            && view.id == id2
            && view.tries_left == 2
        {
            assert!(view.needs_password);
            break;
        }
    }
    assert!(!admin.has_kept_password("o1"));
    admin.answer(&id2, Answer { yes: true, password: Some(Secret::new("pw-v2")), keep_minutes: 10, always: false }).unwrap();
    assert_eq!(t2.await.unwrap().unwrap().output.trim(), "second");
    assert!(admin.has_kept_password("o1"));

    // Cancel forgets kept password immediately.
    admin.cancel("o1");
    assert!(!admin.has_kept_password("o1"));
}

#[tokio::test]
async fn concurrent_double_answer_accepts_only_one() {
    let tmp = TempDir::new("double");
    let sudo = make_standard_fake_sudo(tmp.path(), "", "classic", None);
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);

    let pending = admin.ask(req("o-dbl", "echo once", tmp.path())).await.unwrap();
    let id = pending.id().to_string();
    let task = tokio::spawn(async move { pending.wait().await });

    let a1 = Arc::clone(&admin);
    let a2 = Arc::clone(&admin);
    let id1 = id.clone();
    let id2 = id.clone();
    let (r1, r2) = tokio::join!(
        tokio::task::spawn_blocking(move || a1.answer(&id1, Answer { yes: true, password: None, keep_minutes: 0, always: false })),
        tokio::task::spawn_blocking(move || a2.answer(&id2, Answer { yes: false, password: None, keep_minutes: 0, always: false })),
    );
    let r1 = r1.unwrap();
    let r2 = r2.unwrap();
    assert_ne!(r1.is_ok(), r2.is_ok(), "exactly one concurrent answer must succeed: {r1:?} vs {r2:?}");
    assert!(matches!(r1.err().or(r2.err()), Some(AdminError::NotFound)));

    let _ = task.await.unwrap();
}

#[tokio::test]
async fn cancel_stops_while_waiting_and_while_running_including_relayed_child() {
    let tmp = TempDir::new("cancel");
    let sudo = make_standard_fake_sudo(tmp.path(), "pw", "classic", None);
    let admin = Admin::with_sudo(tmp.path().join("state"), sudo);

    // 1. Cancel while waiting.
    let waiting = admin.ask(req("o-wait", "echo never", tmp.path())).await.unwrap();
    assert_eq!(admin.pending_for("o-wait").len(), 1);
    let t_wait = tokio::spawn(async move { waiting.wait().await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    admin.cancel("o-wait");
    assert_eq!(t_wait.await.unwrap().unwrap_err(), AdminError::Cancelled);
    assert!(admin.pending_for("o-wait").is_empty());

    // 2. Cancel while running: verify child spawned under fake sudo is terminated via SIGTERM relay.
    let pid_file = tmp.path().join("child.pid");
    let cmd = format!("sleep 30 & SPID=$!; echo $SPID > '{}'; wait $SPID", pid_file.display());
    let running = admin.ask(req("o-run", &cmd, tmp.path())).await.unwrap();
    let id = running.id().to_string();
    let t_run = tokio::spawn(async move { running.wait().await });
    admin.answer(&id, Answer { yes: true, password: Some(Secret::new("pw")), keep_minutes: 0, always: false }).unwrap();

    // Wait until the grandchild writes its PID.
    let mut child_pid: Option<i32> = None;
    for _ in 0..60 {
        if let Ok(text) = fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            child_pid = Some(pid);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let child_pid = child_pid.expect("child should have started and written its pid");

    admin.cancel("o-run");
    assert_eq!(t_run.await.unwrap().unwrap_err(), AdminError::Cancelled);

    // Give the kernel a brief moment to reap and verify the child process is gone.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let alive = unsafe { libc::kill(child_pid, 0) } == 0;
    assert!(!alive, "relayed child pid {child_pid} should be terminated after cancel");
}

#[tokio::test]
async fn ask_secret_and_use_secret_enforces_one_use_owner_isolation_redaction_and_expiry() {
    let tmp = TempDir::new("secret");
    let sudo = make_standard_fake_sudo(tmp.path(), "unused", "classic", None);
    let state_dir = tmp.path().join("state");
    let admin = Admin::with_durations(
        state_dir.clone(),
        sudo,
        DEFAULT_KEEP_DURATION,
        Duration::from_millis(200),
    );

    // Non-https URL rejected.
    let bad_url = admin.ask_secret(SecretRequest {
        owner: "bot-1".into(),
        name: "API_TOKEN".into(),
        label: "API token".into(),
        reason: "Deploy".into(),
        url: Some("http://example.com/tokens".into()),
    });
    assert!(matches!(bad_url, Err(AdminError::Invalid(_))));

    // Ask for a secret with valid https URL.
    let sec_val = "live_secret_value_987654321";
    let pending_sec = admin
        .ask_secret(SecretRequest {
            owner: "bot-1".into(),
            name: "DEPLOY_KEY".into(),
            label: "Deploy key".into(),
            reason: "Upload release".into(),
            url: Some("https://example.com/settings/tokens".into()),
        })
        .unwrap();
    assert_eq!(pending_sec.view().secret_name.as_deref(), Some("DEPLOY_KEY"));
    assert_eq!(pending_sec.view().secret_url.as_deref(), Some("https://example.com/settings/tokens"));
    let sec_id = pending_sec.id().to_string();
    let sec_task = tokio::spawn(async move { pending_sec.wait().await });
    admin
        .answer_secret(&sec_id, SecretAnswer { yes: true, value: Some(Secret::new(sec_val)) })
        .unwrap();
    let handle = sec_task.await.unwrap().unwrap();
    assert!(handle.starts_with("secret:"));
    assert!(!handle.contains(sec_val));

    // Another owner cannot use bot-1's handle (and trying does not burn it).
    let wrong_owner = admin.use_secret("bot-2", &handle, "echo $MY_KEY", tmp.path().to_path_buf(), "MY_KEY");
    assert!(matches!(wrong_owner, Err(AdminError::InvalidHandle)));

    // Invalid env_name rejected.
    let bad_env = admin.use_secret("bot-1", &handle, "echo hi", tmp.path().to_path_buf(), "LD_PRELOAD");
    assert!(matches!(bad_env, Err(AdminError::Invalid(_))));

    // Valid use_secret asks for yes showing command + secret name, passes ONLY that env var, redacts split output.
    let cmd = "printf 'got:%s\\n' \"$MY_KEY\"; printf 'split:%s' \"${MY_KEY:0:10}\"; sleep 0.05; printf '%s:done\\n' \"${MY_KEY:10}\"";
    let pending_use = admin
        .use_secret("bot-1", &handle, cmd, tmp.path().to_path_buf(), "MY_KEY")
        .unwrap();
    assert_eq!(pending_use.view().command, cmd);
    assert_eq!(pending_use.view().secret_name.as_deref(), Some("DEPLOY_KEY"));
    assert_eq!(pending_use.view().env_name.as_deref(), Some("MY_KEY"));
    assert!(!pending_use.view().needs_password);

    // Handle is one-use: second call fails immediately.
    let second_use = admin.use_secret("bot-1", &handle, "echo hi", tmp.path().to_path_buf(), "MY_KEY");
    assert!(matches!(second_use, Err(AdminError::InvalidHandle)));

    let use_id = pending_use.id().to_string();
    let use_task = tokio::spawn(async move { pending_use.wait().await });
    admin.answer(&use_id, Answer { yes: true, password: None, keep_minutes: 0, always: false }).unwrap();
    let out = use_task.await.unwrap().unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(!out.output.contains(sec_val), "use_secret leaked secret in output: {}", out.output);
    assert!(out.output.contains("got:[hidden]"));
    assert!(out.output.contains("split:[hidden]:done"));

    // Verify audit log recorded secret_ask and secret_use without leaking the secret value.
    let log_text = fs::read_to_string(state_dir.join("admin.log")).unwrap();
    assert!(!log_text.contains(sec_val));
    assert!(log_text.contains("\"kind\":\"secret_ask\""));
    assert!(log_text.contains("\"kind\":\"secret_use\""));

    // Handle dies on expiry timer.
    let p_exp = admin
        .ask_secret(SecretRequest {
            owner: "bot-1".into(),
            name: "TEMP_KEY".into(),
            label: "Temp".into(),
            reason: "Test expiry".into(),
            url: None,
        })
        .unwrap();
    let exp_id = p_exp.id().to_string();
    let exp_task = tokio::spawn(async move { p_exp.wait().await });
    admin.answer_secret(&exp_id, SecretAnswer { yes: true, value: Some(Secret::new("ephemeral_val")) }).unwrap();
    let exp_handle = exp_task.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert!(matches!(
        admin.use_secret("bot-1", &exp_handle, "echo hi", tmp.path().to_path_buf(), "K"),
        Err(AdminError::InvalidHandle)
    ));

    // Handle dies on cancel(owner).
    let p_can = admin
        .ask_secret(SecretRequest {
            owner: "bot-1".into(),
            name: "CANCEL_KEY".into(),
            label: "Cancel".into(),
            reason: "Test cancel".into(),
            url: None,
        })
        .unwrap();
    let can_id = p_can.id().to_string();
    let can_task = tokio::spawn(async move { p_can.wait().await });
    admin.answer_secret(&can_id, SecretAnswer { yes: true, value: Some(Secret::new("cancel_val")) }).unwrap();
    let can_handle = can_task.await.unwrap().unwrap();
    admin.cancel("bot-1");
    assert!(matches!(
        admin.use_secret("bot-1", &can_handle, "echo hi", tmp.path().to_path_buf(), "K"),
        Err(AdminError::InvalidHandle)
    ));
}
