//! An agent's process, started here or by the holder (H3), and its lines in and out.
//!
//! Every adapter reads its agent line by line and writes to it line by line, so the same
//! handle serves a child of this process and an agent the holder owns. A held agent is
//! started by the holder when the task names one, and here when the holder cannot be reached.

use std::collections::VecDeque;
use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};

use crate::hold::{HoldSpec, Logged};
use crate::{Freed, GroupGuard};

/// Maximum bytes of stderr retained per engine process.
pub const STDERR_TAIL_BYTES: usize = 8 * 1024;

/// Bounded ring buffer holding the last [`STDERR_TAIL_BYTES`] of an engine's stderr.
#[derive(Default)]
pub(crate) struct StderrTail {
    bytes: VecDeque<u8>,
}

impl StderrTail {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if chunk.len() >= STDERR_TAIL_BYTES {
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - STDERR_TAIL_BYTES..]);
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(STDERR_TAIL_BYTES);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
        self.bytes.extend(chunk);
    }

    pub(crate) fn snapshot(&self) -> String {
        if self.bytes.is_empty() {
            return String::new();
        }
        let (a, b) = self.bytes.as_slices();
        let mut raw = Vec::with_capacity(self.bytes.len());
        raw.extend_from_slice(a);
        raw.extend_from_slice(b);
        // Drop leading UTF-8 continuation bytes if the ring cut a multibyte char in half.
        let start = raw.iter().position(|&byte| (byte & 0xC0) != 0x80).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[start..]).into_owned()
    }
}

/// Concurrent stderr reader state for a locally spawned engine.
pub struct StderrCapture {
    buf: Arc<Mutex<StderrTail>>,
    done: Arc<tokio::sync::Notify>,
    finished: Arc<AtomicBool>,
    env_secrets: Arc<Vec<String>>,
}

impl StderrCapture {
    async fn tail(&self) -> Option<String> {
        if !self.finished.load(Ordering::Acquire) {
            let _ = tokio::time::timeout(Duration::from_millis(100), self.done.notified()).await;
        }
        let raw = self.buf.lock().unwrap().snapshot();
        format_stderr_tail(&raw, &self.env_secrets)
    }
}

fn is_secret_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY",
        "AUTH", "CREDENTIAL", "PRIVATE_KEY", "ACCESS_KEY", "COOKIE", "BEARER",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

fn is_benign_env_name(name: &str) -> bool {
    matches!(
        name,
        "PATH" | "HOME" | "USER" | "LOGNAME" | "SHELL" | "TERM" | "PWD" | "OLDPWD"
            | "LANG" | "LC_ALL" | "TMPDIR" | "TEMP" | "TMP" | "NO_COLOR" | "CI"
            | "CARGO_TARGET_DIR" | "npm_config_cache" | "PIP_CACHE_DIR" | "UV_CACHE_DIR"
            | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" | "XDG_STATE_HOME" | "XDG_CACHE_HOME"
    )
}

/// Collect literal environment values that must never appear in surfaced stderr errors.
pub(crate) fn collect_env_secrets(cmd: Option<&Command>) -> Vec<String> {
    let mut secrets: Vec<String> = Vec::new();
    let mut push = |val: &str| {
        let trimmed = val.trim();
        if trimmed.len() >= 6 && !secrets.iter().any(|s| s == trimmed) {
            secrets.push(trimmed.to_string());
        }
    };
    if let Some(cmd) = cmd {
        for (k, v) in cmd.as_std().get_envs() {
            let name = k.to_string_lossy();
            if let Some(val) = v
                && !is_benign_env_name(&name)
            {
                push(&val.to_string_lossy());
            }
        }
    }
    for (k, v) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if is_secret_env_name(&name) {
            push(&v.to_string_lossy());
        }
    }
    // Scrub longer secrets first so a shorter substring never leaves a tail behind.
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=' | b':' | b'~')
}

/// Redact environment values, bearer tokens, API keys, auth headers, and URL credentials.
pub(crate) fn redact_stderr(text: &str, env_secrets: &[String]) -> String {
    let mut s = text.to_string();
    for secret in env_secrets {
        if s.contains(secret.as_str()) {
            s = s.replace(secret.as_str(), "[redacted]");
        }
    }
    // Line-by-line pass for headers, bearer tokens, URL credentials, key=val, and token prefixes.
    let mut out = String::with_capacity(s.len());
    for (idx, line) in s.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&redact_line(line));
    }
    out
}

fn redact_line(line: &str) -> String {
    let mut cur = line.to_string();
    // 1. Bearer <token>
    let mut search_from = 0;
    while let Some(rel) = cur[search_from..].to_ascii_lowercase().find("bearer ") {
        let pos = search_from + rel + "bearer ".len();
        let bytes = cur.as_bytes();
        let mut end = pos;
        while end < bytes.len() && is_token_byte(bytes[end]) {
            end += 1;
        }
        if end > pos && &cur[pos..end] != "[redacted]" {
            cur.replace_range(pos..end, "[redacted]");
            search_from = pos + "[redacted]".len();
        } else {
            search_from = end.max(pos + 1).min(cur.len());
        }
    }
    // 2. Auth headers (`Authorization:`, `x-api-key:`, `api-key:`)
    for header in ["authorization:", "x-api-key:", "api-key:"] {
        let lower = cur.to_ascii_lowercase();
        if let Some(at) = lower.find(header) {
            let val_start = at + header.len();
            let rest = cur[val_start..].trim_start();
            let ws = cur[val_start..].len() - rest.len();
            if !rest.is_empty() && !rest.to_ascii_lowercase().starts_with("bearer [redacted]") && !rest.starts_with("[redacted]") {
                cur.replace_range(val_start + ws.., "[redacted]");
            }
        }
    }
    // 3. URL credentials `://user:pass@`
    let mut from = 0;
    while let Some(rel) = cur[from..].find("://") {
        let scheme_end = from + rel + 3;
        let tail = &cur[scheme_end..];
        let stop = tail.find(['/', ' ', '\t', '"', '\'']).unwrap_or(tail.len());
        if let Some(at) = tail[..stop].rfind('@') {
            cur.replace_range(scheme_end..scheme_end + at, "[redacted]");
            from = scheme_end + "[redacted]@".len();
        } else {
            from = scheme_end;
        }
    }
    // 4. Known secret prefixes (`sk-`, `xai-`, `AIza`, `ghp_`, `gho_`, `github_pat_`, `glpat-`, `ya29.`, `eyJ`)
    for prefix in ["sk-ant-", "sk-", "xai-", "AIza", "ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-", "ya29.", "eyJ"] {
        let mut from = 0;
        while let Some(rel) = cur[from..].find(prefix) {
            let start = from + rel;
            let bytes = cur.as_bytes();
            let boundary_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let mut end = start + prefix.len();
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            if boundary_ok && end - start >= 12 {
                cur.replace_range(start..end, "[redacted]");
                from = start + "[redacted]".len();
            } else {
                from = (start + prefix.len()).min(cur.len());
            }
        }
    }
    // 5. `SECRET_VAR=value` assignments
    let mut from = 0;
    while let Some(rel) = cur[from..].find('=') {
        let eq = from + rel;
        let bytes = cur.as_bytes();
        let mut key_start = eq;
        while key_start > 0 && (bytes[key_start - 1].is_ascii_alphanumeric() || bytes[key_start - 1] == b'_') {
            key_start -= 1;
        }
        let key = &cur[key_start..eq];
        if !key.is_empty() && is_secret_env_name(key) {
            let val_start = eq + 1;
            let mut val_end = val_start;
            while val_end < bytes.len() && !bytes[val_end].is_ascii_whitespace() && !matches!(bytes[val_end], b'"' | b'\'' | b',' | b';') {
                val_end += 1;
            }
            if val_end > val_start && &cur[val_start..val_end] != "[redacted]" {
                cur.replace_range(val_start..val_end, "[redacted]");
                from = val_start + "[redacted]".len();
                continue;
            }
        }
        from = eq + 1;
    }
    cur
}

/// Extract the useful last lines from a stderr tail and redact secrets.
pub(crate) fn format_stderr_tail(raw: &str, env_secrets: &[String]) -> Option<String> {
    const MAX_LINES: usize = 8;
    const MAX_CHARS: usize = 1000;
    let clean = strip_ansi(raw);
    let lines: Vec<&str> = clean
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(MAX_LINES);
    let joined = lines[start..].join("\n");
    let redacted = redact_stderr(&joined, env_secrets);
    let out = if redacted.chars().count() > MAX_CHARS {
        let skip = redacted.chars().count() - MAX_CHARS;
        let tail: String = redacted.chars().skip(skip).collect();
        format!("…{tail}")
    } else {
        redacted
    };
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The agent's output, and its input when it takes one.
pub enum AgentIo {
    Local { lines: Lines<BufReader<ChildStdout>>, stdin: Option<ChildStdin>, stderr: StderrCapture },
    #[cfg(unix)]
    Held(crate::hold::HeldIo),
}

impl AgentIo {
    /// The next line the agent printed; `None` once its output is closed. Safe to cancel.
    pub async fn next_line(&mut self) -> io::Result<Option<String>> {
        let res = match self {
            AgentIo::Local { lines, .. } => lines.next_line().await,
            #[cfg(unix)]
            AgentIo::Held(held) => held.next_line().await,
        };
        if matches!(res, Ok(Some(_))) {
            crate::note_first_byte();
        }
        res
    }

    /// Write one line to the agent's input.
    pub async fn write_line(&mut self, line: &str) -> io::Result<()> {
        match self {
            AgentIo::Local { stdin, .. } => {
                let stdin = stdin.as_mut().ok_or_else(|| io::Error::other("the agent takes no input"))?;
                stdin.write_all(line.as_bytes()).await?;
                stdin.write_all(b"\n").await?;
                stdin.flush().await
            }
            #[cfg(unix)]
            AgentIo::Held(held) => held.write_line(line).await,
        }
    }

    /// Whether the agent is inside a turn. A held agent kept open between turns is not
    /// handed off to the next daemon.
    pub fn set_in_turn(&self, on: bool) {
        match self {
            AgentIo::Local { .. } => {
                let _ = on;
            }
            #[cfg(unix)]
            AgentIo::Held(held) => held.set_in_turn(on),
        }
    }

    /// Whether the holder owns this agent.
    pub fn is_held(&self) -> bool {
        !matches!(self, AgentIo::Local { .. })
    }

    /// True if a held agent has already exited.
    pub fn is_dead(&self) -> bool {
        match self {
            AgentIo::Local { .. } => false,
            #[cfg(unix)]
            AgentIo::Held(held) => held.is_dead(),
        }
    }

    /// Redacted last lines of the engine's stderr, if any were written.
    pub async fn stderr_tail(&self) -> Option<String> {
        match self {
            AgentIo::Local { stderr, .. } => stderr.tail().await,
            #[cfg(unix)]
            AgentIo::Held(held) => held.stderr_tail().await,
        }
    }

    /// Attach any redacted stderr tail lines to `base` when reporting an engine failure.
    pub async fn with_stderr(&self, base: impl std::fmt::Display) -> anyhow::Error {
        match self.stderr_tail().await {
            Some(tail) => anyhow::anyhow!("{base}\n{tail}"),
            None => anyhow::anyhow!("{base}"),
        }
    }
}

/// What frees the agent when its turn is over.
pub enum AgentProc {
    Local { child: tokio::process::Child, group: GroupGuard },
    #[cfg(unix)]
    Held { holder: crate::hold::Holder, key: String },
}

impl AgentProc {
    /// True if the engine process has already exited (non-blocking check).
    pub fn is_dead(&mut self) -> bool {
        match self {
            AgentProc::Local { child, .. } => matches!(child.try_wait(), Ok(Some(_))),
            #[cfg(unix)]
            AgentProc::Held { .. } => false,
        }
    }

    /// Free the agent and everything it started, and say what that freed.
    pub async fn release(self) -> Freed {
        match self {
            AgentProc::Local { mut child, group } => group.release(&mut child).await,
            #[cfg(unix)]
            AgentProc::Held { holder, key } => holder.kill(&key).await.unwrap_or_default(),
        }
    }
}

/// Start `cmd` with its output piped, and its input with `stdin`. With a [`HoldSpec`] the
/// holder starts it, so it can outlive this daemon; when the holder cannot be reached it
/// starts here, as before.
pub async fn start(cmd: &mut Command, stdin: bool, hold: Option<&HoldSpec>) -> io::Result<(AgentProc, AgentIo)> {
    #[cfg(unix)]
    if let Some(spec) = hold {
        match spec.holder.spawn(&spec.key, cmd, stdin, spec.meta.clone()).await {
            Ok(held) => {
                crate::note_engine_spawned();
                let proc = AgentProc::Held { holder: spec.holder.clone(), key: spec.key.clone() };
                return Ok((proc, AgentIo::Held(held)));
            }
            Err(err) => eprintln!("taskmaster: the holder did not start {} ({err}); starting it here", spec.key),
        }
    }
    #[cfg(not(unix))]
    let _ = hold;
    let env_secrets = Arc::new(collect_env_secrets(Some(cmd)));
    cmd.stdin(if stdin { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, group) = crate::spawn_grouped(cmd)?;
    crate::note_engine_spawned();
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("the agent's output was not captured"))?;
    let input = child.stdin.take();
    if stdin && input.is_none() {
        return Err(io::Error::other("the agent's input was not captured"));
    }
    let buf = Arc::new(Mutex::new(StderrTail::default()));
    let done = Arc::new(tokio::sync::Notify::new());
    let finished = Arc::new(AtomicBool::new(false));
    if let Some(mut err_pipe) = child.stderr.take() {
        let buf_bg = Arc::clone(&buf);
        let done_bg = Arc::clone(&done);
        let fin_bg = Arc::clone(&finished);
        // Drain stderr concurrently so a chatty engine never blocks on a full pipe.
        tokio::spawn(async move {
            let mut chunk = [0u8; 4096];
            loop {
                match err_pipe.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf_bg.lock().unwrap().push(&chunk[..n]),
                }
            }
            fin_bg.store(true, Ordering::Release);
            done_bg.notify_waiters();
        });
    } else {
        finished.store(true, Ordering::Release);
    }
    let stderr = StderrCapture { buf, done, finished, env_secrets };
    Ok((AgentProc::Local { child, group }, AgentIo::Local { lines: BufReader::new(stdout).lines(), stdin: input, stderr }))
}

/// An agent the holder kept through a daemon update, taken over by this daemon: its
/// connection, which reads on where the last daemon stopped, and the log up to there.
pub struct Attached {
    pub io: AgentIo,
    pub proc: AgentProc,
    pub history: Vec<Logged>,
    /// The turn was started to keep its session open afterwards (`run_kept`).
    pub keep: bool,
}

impl Attached {
    /// What the agent printed that the last daemon already read, in order.
    pub fn outputs(&self) -> impl Iterator<Item = &str> {
        self.history.iter().filter_map(|entry| match entry {
            Logged::Out(line) => Some(line.as_str()),
            Logged::In(_) => None,
        })
    }
}

/// Take over the agent the holder kept under `spec`'s key.
#[cfg(unix)]
pub async fn attach(spec: &HoldSpec, keep: bool) -> io::Result<Attached> {
    let (io, history) = spec.holder.attach(&spec.key).await?;
    Ok(Attached {
        io: AgentIo::Held(io),
        proc: AgentProc::Held { holder: spec.holder.clone(), key: spec.key.clone() },
        history,
        keep,
    })
}

#[cfg(not(unix))]
pub async fn attach(_spec: &HoldSpec, _keep: bool) -> io::Result<Attached> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "the holder needs a Unix system"))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use tokio::sync::mpsc;

    use crate::claude::ClaudeCode;
    use crate::codex::Codex;
    use crate::{Harness, PermissionGate, WorkerTask};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tm-child-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn engine_exit_without_result_includes_redacted_stderr_tail() {
        let dir = temp_dir("redact");
        let bin = write_script(
            &dir,
            "fake-codex",
            "#!/bin/sh\n\
             echo 'Authorization: Bearer secret-bearer-token-99999' >&2\n\
             echo 'api key sk-ant-api03-verysecretvalue123456 failed' >&2\n\
             echo \"env leaked: $TASKMASTER_DICTIONARY_TOKEN\" >&2\n\
             echo 'Error: Not logged in. Run codex login.' >&2\n\
             exit 1\n",
        );
        let harness = Codex { binary: bin.display().to_string() };
        let mut task = WorkerTask {
            brief: "hi".into(),
            cwd: dir.clone(),
            timeout: Duration::from_secs(10),
            dictionary: Some(crate::DictionaryAccess {
                name: "dictionary".into(),
                url: "http://127.0.0.1:43210/mcp".into(),
                bearer_token: "dict-super-secret-token-777".into(),
            }),
            ..WorkerTask::default()
        };
        task.read_only = true;
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));
        let (tx, _rx) = mpsc::channel(8);
        let err = harness.run(task, gate, tx).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("Not logged in"), "expected stderr error line in: {msg}");
        assert!(!msg.contains("secret-bearer-token-99999"), "bearer token leaked: {msg}");
        assert!(!msg.contains("sk-ant-api03-verysecretvalue123456"), "api key leaked: {msg}");
        assert!(!msg.contains("dict-super-secret-token-777"), "env token leaked: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn chatty_stderr_does_not_block_and_keeps_only_tail() {
        let dir = temp_dir("chatty");
        let bin = write_script(
            &dir,
            "chatty-claude",
            "#!/bin/sh\n\
             echo 'VERY_FIRST_LINE_SHOULD_BE_DROPPED' >&2\n\
             i=0\n\
             while [ $i -lt 1500 ]; do\n\
               echo '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' >&2\n\
               i=$((i + 1))\n\
             done\n\
             echo 'FINAL_USEFUL_STDERR_LINE' >&2\n\
             exit 1\n",
        );
        let harness = ClaudeCode { binary: bin.display().to_string(), sandbox: None };
        let task = WorkerTask {
            brief: "hi".into(),
            cwd: dir.clone(),
            timeout: Duration::from_secs(10),
            ..WorkerTask::default()
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));
        let (tx, _rx) = mpsc::channel(8);
        let err = harness.run(task, gate, tx).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("FINAL_USEFUL_STDERR_LINE"), "expected final stderr line: {msg}");
        assert!(!msg.contains("VERY_FIRST_LINE_SHOULD_BE_DROPPED"), "start of chatty stderr should be evicted: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn held_engine_exit_without_result_includes_stderr_tail() {
        let dir = temp_dir("held-stderr");
        let bin = write_script(
            &dir,
            "held-claude",
            "#!/bin/sh\n\
             echo 'Bearer held-secret-token-88888' >&2\n\
             echo 'Fatal: held engine auth failed' >&2\n\
             exit 1\n",
        );
        let holder = crate::hold::in_process(&dir.join("hold")).unwrap();
        let spec = crate::hold::HoldSpec { holder, key: "p/r/stderr-test".into(), meta: json!({}) };
        let harness = ClaudeCode { binary: bin.display().to_string(), sandbox: None };
        let task = WorkerTask {
            brief: "hi".into(),
            cwd: dir.clone(),
            timeout: Duration::from_secs(10),
            hold: Some(spec),
            ..WorkerTask::default()
        };
        let gate: Arc<dyn PermissionGate> = Arc::new(crate::gate::WorktreeGate::new(&dir, vec![]));
        let (tx, _rx) = mpsc::channel(8);
        let err = harness.run(task, gate, tx).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("held engine auth failed"), "expected held stderr in: {msg}");
        assert!(!msg.contains("held-secret-token-88888"), "held bearer token leaked: {msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
