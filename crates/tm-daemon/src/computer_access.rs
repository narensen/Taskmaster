//! Rich local Computer Access MCP tools complementing physical screen actions.
//!
//! Exposes six high-leverage tools to active Computer Team coordinators and workers:
//! - [`use_terminal`]: direct bounded local shell execution with process-group cleanup,
//!   blocklist + approval-policy confirmation gate, and structured stdout/stderr/exit_code.
//! - [`computer_files`]: fast bounded local file operations (`list`, `search`, `read`, `move`,
//!   `copy`, `mkdir`, `zip`, `unzip`, `open`) strictly confined to safe user directories.
//! - [`computer_inspect_point`]: zoomed crop + AT-SPI2/OCR inspection around a `(x, y)` coordinate.
//! - [`computer_macro`]: save and replay deterministic `computer_act` or `browser_batch` macros
//!   with `{var}` substitutions in zero extra LLM turns.
//! - [`computer_clipboard_history`]: read, write, track scrubbed clipboard history, and sync
//!   between Host and Virtual Xvfb displays.
//! - [`computer_system`]: system telemetry (`status`), safe audio mute (`mute`), and desktop alerts (`notify`).

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::browser_cdp::BrowserCdpTools;
use crate::web_access::WebRole;

const MAX_CLIPBOARD_HISTORY: usize = 15;
const MAX_MACROS: usize = 48;
const MAX_MACRO_STEPS: usize = 12;
const TERMINAL_DEFAULT_TIMEOUT_SECS: u64 = 15 * 60;
const TERMINAL_MAX_TIMEOUT_SECS: u64 = 24 * 3600;
/// How long one call waits before it hands back what the command has printed and lets it run on. Under three minutes,
/// because that is when agy gives up on any tool, and the connection it uses has no field to ask for longer.
const TERMINAL_HAND_BACK: Duration = Duration::from_secs(150);
const TERMINAL_LIVE_BYTES: usize = 4 * 1024;
const TERMINAL_MAX_COMMAND_BYTES: usize = 32 * 1024;
const TERMINAL_MAX_CAPTURE_BYTES: usize = 128 * 1024;
const TERMINAL_MAX_OUTPUT_CHARS: usize = 16 * 1024;

/// Async human-confirmation callback used by [`use_terminal`] when `approval_mode` requires it.
/// Arguments: `(agent_page, reason, command_preview, cwd_display)` -> `Ok(true)` to run, `Ok(false)` to deny.
pub type TerminalConfirmer = Arc<
    dyn Fn(String, String, String, String) -> Pin<Box<dyn Future<Output = Result<bool>> + Send>>
        + Send
        + Sync,
>;

/// Async masked-password callback used by [`use_terminal`] when a command requests a sudo/terminal password.
/// Arguments: `(agent_page, reason, command_preview)` -> `Ok(Some(password))` to retry via stdin, `Ok(None)` if cancelled.
pub type TerminalPasswordPrompter = Arc<
    dyn Fn(String, String, String) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct TerminalConfig {
    pub enabled: bool,
    pub default_cwd: PathBuf,
    pub approval_mode: String,
    pub confirmer: Option<TerminalConfirmer>,
    pub password_prompter: Option<TerminalPasswordPrompter>,
    pub hand_back: Duration,
}

impl TerminalConfig {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            default_cwd: home_dir(),
            approval_mode: "confirm_sensitive".into(),
            confirmer: None,
            password_prompter: None,
            hand_back: TERMINAL_HAND_BACK,
        }
    }

    pub fn enabled(
        default_cwd: PathBuf,
        approval_mode: impl Into<String>,
        confirmer: Option<TerminalConfirmer>,
    ) -> Self {
        Self {
            enabled: true,
            default_cwd,
            approval_mode: approval_mode.into(),
            confirmer,
            password_prompter: None,
            hand_back: TERMINAL_HAND_BACK,
        }
    }

    pub fn with_password_prompter(mut self, prompter: TerminalPasswordPrompter) -> Self {
        self.password_prompter = Some(prompter);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalRisk {
    Blocked(&'static str),
    Sensitive(&'static str),
    ReadOnly,
    Standard,
}

/// What was copied, per computer: a bot must not read what another bot or the person copied.
static CLIP_HISTORY: OnceLock<Mutex<HashMap<crate::virtual_desktop::ComputerTarget, &'static ClipHistory>>> = OnceLock::new();
type ClipHistory = Mutex<VecDeque<ClipboardEntry>>;
static MACRO_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClipboardEntry {
    ts: String,
    chars: usize,
    preview: String,
    #[serde(skip_serializing)]
    raw_value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedMacro {
    name: String,
    kind: String,
    #[serde(default)]
    description: String,
    steps: Vec<Value>,
    updated_at: String,
}

pub struct ComputerAccessTools {
    enabled: bool,
    cdp: Arc<BrowserCdpTools>,
    terminal: TerminalConfig,
    running: Mutex<HashMap<String, RunningCommand>>,
}

type CommandResult = std::result::Result<Value, String>;

/// A command and the place its result arrives. Dropping it stops the command, so nothing outlives the bot's turn.
struct RunningCommand {
    owner: String,
    began: Instant,
    live: LiveOutput,
    done: tokio::sync::watch::Receiver<Option<CommandResult>>,
    task: tokio::task::JoinHandle<()>,
}

impl RunningCommand {
    fn printed(&self) -> String {
        String::from_utf8_lossy(&self.live.lock().unwrap()).into_owned()
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn owner_of(grant: &Grant) -> String {
    format!("{}/{}", grant.run, grant.page)
}

/// The newest output of a command that still runs.
type LiveOutput = Arc<Mutex<Vec<u8>>>;

impl ComputerAccessTools {
    pub fn new(enabled: bool, cdp: Arc<BrowserCdpTools>) -> Arc<Self> {
        let terminal = if enabled {
            TerminalConfig::enabled(home_dir(), "confirm_sensitive", None)
        } else {
            TerminalConfig::disabled()
        };
        Arc::new(Self { enabled, cdp, terminal, running: Default::default() })
    }

    pub fn with_terminal(
        desktop_enabled: bool,
        cdp: Arc<BrowserCdpTools>,
        terminal: TerminalConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            enabled: desktop_enabled,
            cdp,
            terminal,
            running: Default::default(),
        })
    }
}

fn home_dir() -> PathBuf {
    crate::computer_platform::home_dir()
}

fn allowed_roots() -> Vec<PathBuf> {
    let h = home_dir();
    let mut roots = vec![
        h.join("Downloads"),
        h.join("Documents"),
        h.join("Desktop"),
        h.join("Pictures"),
        h.join("Music"),
        h.join("Videos"),
        h.join(".taskmaster").join("computer-docs"),
        std::env::temp_dir(),
    ];
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    let xdg_data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| h.join(".local/share"));
    roots.push(xdg_data.join("taskmaster").join("docs"));
    roots
}

fn is_sensitive_segment(path: &Path) -> bool {
    if crate::computer_platform::is_sensitive_path(path) {
        return true;
    }
    let low = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    low.ends_with("/.taskmaster/supabase.json")
        || fname.ends_with(".pem")
        || fname.ends_with(".key")
}

fn normalize_lexical(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => bail!("`..` parent traversal is not allowed in computer_files"),
            Component::Normal(s) => out.push(s),
        }
    }
    Ok(out)
}

/// Resolve and confine a user path strictly within allowed personal workspace directories.
pub(crate) fn resolve_safe_user_path(raw: &str, must_exist: bool) -> Result<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        bail!("invalid empty or null-containing path");
    }
    let h = home_dir();
    let joined = if trimmed == "~" {
        h
    } else if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        h.join(rest)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() { p } else { h.join("Downloads").join(p) }
    };
    let clean = normalize_lexical(&joined)?;
    let target = if must_exist {
        tm_harness::paths::canonicalize(&clean)
            .with_context(|| format!("path does not exist: {}", clean.display()))?
    } else {
        let parent = clean.parent().context("path must have a parent directory")?;
        if parent.exists() {
            let canon_parent = tm_harness::paths::canonicalize(parent)?;
            let fname = clean.file_name().context("missing file name")?;
            canon_parent.join(fname)
        } else {
            clean
        }
    };
    if is_sensitive_segment(&target) {
        bail!("refusing access to sensitive file: {}", target.display());
    }
    let roots = allowed_roots();
    let allowed = roots.iter().any(|r| {
        let rc = tm_harness::paths::canonicalize(r).unwrap_or_else(|_| r.clone());
        target == rc || target.starts_with(&rc)
    });
    if !allowed {
        bail!(
            "path `{}` is outside safe user folders (~/Downloads, ~/Documents, ~/Desktop, ~/Pictures, ~/Music, ~/Videos, /tmp)",
            target.display()
        );
    }
    Ok(target)
}

fn macros_path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .context("HOME / XDG_STATE_HOME not set")?;
    Ok(base.join("taskmaster").join("computer-macros.json"))
}

fn clip_history_slot() -> &'static ClipHistory {
    CLIP_HISTORY
        .get_or_init(Mutex::default)
        .lock()
        .unwrap()
        .entry(crate::virtual_desktop::current_target())
        .or_insert_with(|| Box::leak(Box::default()))
}

fn record_clipboard_value(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let preview = crate::computer_logs::truncate_scrubbed(trimmed, 120);
    let mut slot = clip_history_slot().lock().unwrap();
    if slot.front().is_some_and(|f| f.raw_value == trimmed) {
        return;
    }
    slot.push_front(ClipboardEntry {
        ts: crate::time::rfc3339_now(),
        chars: trimmed.chars().count(),
        preview,
        raw_value: trimmed.chars().take(4000).collect(),
    });
    while slot.len() > MAX_CLIPBOARD_HISTORY {
        slot.pop_back();
    }
}

fn substitute_vars(val: &Value, vars: &serde_json::Map<String, Value>) -> Value {
    match val {
        Value::String(s) => {
            let mut out = s.clone();
            for (k, v) in vars {
                let placeholder = format!("{{{k}}}");
                if out.contains(&placeholder) {
                    let rep = match v {
                        Value::String(vs) => vs.clone(),
                        other => other.to_string(),
                    };
                    out = out.replace(&placeholder, &rep);
                }
            }
            Value::String(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|it| substitute_vars(it, vars)).collect()),
        Value::Object(obj) => {
            let mut next = serde_json::Map::with_capacity(obj.len());
            for (k, v) in obj {
                next.insert(k.clone(), substitute_vars(v, vars));
            }
            Value::Object(next)
        }
        other => other.clone(),
    }
}

fn collect_search_matches(
    dir: &Path,
    needle: &str,
    depth: usize,
    out: &mut Vec<Value>,
) {
    if depth == 0 || out.len() >= 80 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in entries.flatten() {
        if out.len() >= 80 {
            break;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(
                name.as_str(),
                "node_modules" | "target" | ".git" | ".venv" | "dist" | "build"
            )
        {
            continue;
        }
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = ent.path();
        if is_sensitive_segment(&p) {
            continue;
        }
        let is_dir = ft.is_dir();
        if needle.is_empty() || name.to_ascii_lowercase().contains(needle) {
            let size = ent.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(json!({
                "name": name,
                "path": p.display().to_string(),
                "is_dir": is_dir,
                "size_bytes": size,
            }));
        }
        if is_dir {
            collect_search_matches(&p, needle, depth - 1, out);
        }
    }
}

pub(crate) fn handle_files_sync(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("list")
        .trim()
        .to_ascii_lowercase();
    match action.as_str() {
        "list" => {
            let raw = args.get("path").and_then(Value::as_str).unwrap_or("~/Downloads");
            let dir = resolve_safe_user_path(raw, true)?;
            if !dir.is_dir() {
                bail!("`{}` is not a directory", dir.display());
            }
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(40).clamp(1, 200) as usize;
            let mut rows = Vec::new();
            for ent in std::fs::read_dir(&dir)?.flatten() {
                let p = ent.path();
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || is_sensitive_segment(&p) {
                    continue;
                }
                let meta = ent.metadata().ok();
                let secs = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                rows.push((
                    secs,
                    json!({
                        "name": name,
                        "path": p.display().to_string(),
                        "is_dir": meta.as_ref().is_some_and(|m| m.is_dir()),
                        "size_bytes": meta.as_ref().map_or(0, |m| m.len()),
                        "modified_unix": secs,
                    }),
                ));
            }
            rows.sort_by(|a, b| b.0.cmp(&a.0));
            rows.truncate(limit);
            let items: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();
            Ok(json!({ "ok": true, "dir": dir.display().to_string(), "count": items.len(), "entries": items }))
        }
        "search" => {
            let raw = args.get("path").and_then(Value::as_str).unwrap_or("~");
            let needle = args
                .get("query")
                .or_else(|| args.get("pattern"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let mut results = Vec::new();
            if raw.trim() == "~" {
                let h = home_dir();
                for sub in ["Downloads", "Documents", "Desktop"] {
                    let root = h.join(sub);
                    if root.is_dir() {
                        collect_search_matches(&root, &needle, 4, &mut results);
                    }
                }
            } else {
                let dir = resolve_safe_user_path(raw, true)?;
                collect_search_matches(&dir, &needle, 4, &mut results);
            }
            Ok(json!({ "ok": true, "count": results.len(), "matches": results }))
        }
        "read" => {
            let raw = args.get("path").and_then(Value::as_str).context("`path` required for read")?;
            let file = resolve_safe_user_path(raw, true)?;
            if !file.is_file() {
                bail!("`{}` is not a regular file", file.display());
            }
            let max_bytes = args.get("max_bytes").and_then(Value::as_u64).unwrap_or(16_384).clamp(256, 65_536) as usize;
            let meta = std::fs::metadata(&file)?;
            let mut f = std::fs::File::open(&file)?;
            let mut buf = vec![0u8; max_bytes.min(meta.len() as usize)];
            let n = f.read(&mut buf)?;
            buf.truncate(n);
            let text = String::from_utf8_lossy(&buf).into_owned();
            Ok(json!({
                "ok": true,
                "path": file.display().to_string(),
                "total_bytes": meta.len(),
                "truncated": meta.len() as usize > n,
                "content": text,
            }))
        }
        "write" => {
            let raw = args.get("path").and_then(Value::as_str).context("`path` required for write")?;
            let content = args.get("content").and_then(Value::as_str).context("`content` required for write")?;
            if content.len() > 2 * 1024 * 1024 {
                bail!("file content exceeds 2 MiB limit");
            }
            let file = resolve_safe_user_path(raw, false)?;
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&file, content)?;
            Ok(json!({
                "ok": true,
                "path": file.display().to_string(),
                "bytes_written": content.len(),
            }))
        }
        "edit" => {
            let raw = args.get("path").and_then(Value::as_str).context("`path` required for edit")?;
            let old_text = args
                .get("old_text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .context("`old_text` (non-empty) required for edit")?;
            let new_text = args
                .get("new_text")
                .and_then(Value::as_str)
                .context("`new_text` required for edit")?;
            let file = resolve_safe_user_path(raw, true)?;
            if !file.is_file() {
                bail!("`{}` is not a regular file", file.display());
            }
            let current = std::fs::read_to_string(&file)
                .with_context(|| format!("could not read `{}` as UTF-8 text", file.display()))?;
            let matches = current.match_indices(old_text).count();
            if matches == 0 {
                bail!("`old_text` was not found in `{}`", file.display());
            }
            if matches > 1 {
                bail!(
                    "`old_text` appeared {matches} times in `{}`; include more surrounding context so it matches exactly once",
                    file.display()
                );
            }
            let updated = current.replacen(old_text, new_text, 1);
            std::fs::write(&file, &updated)?;
            Ok(json!({
                "ok": true,
                "path": file.display().to_string(),
                "bytes_written": updated.len(),
            }))
        }
        "mkdir" => {
            let raw = args.get("path").and_then(Value::as_str).context("`path` required for mkdir")?;
            let dir = resolve_safe_user_path(raw, false)?;
            std::fs::create_dir_all(&dir)?;
            Ok(json!({ "ok": true, "created": dir.display().to_string() }))
        }
        "move" | "copy" => {
            let src_raw = args.get("path").or_else(|| args.get("from")).and_then(Value::as_str).context("`path` required")?;
            let dst_raw = args.get("dest").or_else(|| args.get("to")).and_then(Value::as_str).context("`dest` required")?;
            let src = resolve_safe_user_path(src_raw, true)?;
            let mut dst = resolve_safe_user_path(dst_raw, false)?;
            if dst.is_dir()
                && let Some(fname) = src.file_name()
            {
                dst = dst.join(fname);
            }
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if action == "move" {
                if std::fs::rename(&src, &dst).is_err() {
                    std::fs::copy(&src, &dst)?;
                    let _ = std::fs::remove_file(&src);
                }
            } else {
                std::fs::copy(&src, &dst)?;
            }
            Ok(json!({ "ok": true, "action": action, "from": src.display().to_string(), "to": dst.display().to_string() }))
        }
        "zip" => {
            let src_raw = args.get("path").and_then(Value::as_str).context("`path` required for zip")?;
            let dst_raw = args.get("dest").and_then(Value::as_str).context("`dest` .zip path required for zip")?;
            let src = resolve_safe_user_path(src_raw, true)?;
            let dst = resolve_safe_user_path(dst_raw, false)?;
            let py = find_python_bin();
            let out = Command::new(py)
                .args([
                    "-c",
                    "import os, shutil, sys; s, d = sys.argv[1], sys.argv[2]; base = d[:-4] if d.lower().endswith('.zip') else d; shutil.make_archive(base, 'zip', s if os.path.isdir(s) else os.path.dirname(s), None if os.path.isdir(s) else os.path.basename(s))",
                    &src.display().to_string(),
                    &dst.display().to_string(),
                ])
                .output()?;
            if !out.status.success() {
                bail!("zip failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            Ok(json!({ "ok": true, "zip": dst.display().to_string() }))
        }
        "unzip" => {
            let src_raw = args.get("path").and_then(Value::as_str).context("`path` .zip required for unzip")?;
            let dst_raw = args.get("dest").and_then(Value::as_str).unwrap_or("~/Downloads");
            let src = resolve_safe_user_path(src_raw, true)?;
            let dst = resolve_safe_user_path(dst_raw, false)?;
            std::fs::create_dir_all(&dst)?;
            let py = find_python_bin();
            let out = Command::new(py)
                .args([
                    "-c",
                    "import os, sys, zipfile\nwith zipfile.ZipFile(sys.argv[1]) as z:\n  dest = os.path.realpath(sys.argv[2])\n  for m in z.namelist():\n    tp = os.path.realpath(os.path.join(dest, m))\n    assert tp.startswith(dest + os.sep) or tp == dest\n  z.extractall(dest)",
                    &src.display().to_string(),
                    &dst.display().to_string(),
                ])
                .output()?;
            if !out.status.success() {
                bail!("unzip failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            Ok(json!({ "ok": true, "extracted_to": dst.display().to_string() }))
        }
        "open" => {
            let raw = args.get("path").and_then(Value::as_str).context("`path` required for open")?;
            let target = resolve_safe_user_path(raw, true)?;
            if cfg!(target_os = "windows") {
                crate::computer_platform::windows_open_target(&target.display().to_string())?;
                return Ok(json!({ "ok": true, "opened": target.display().to_string() }));
            }
            let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            Command::new(opener)
                .arg(&target)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed opening `{}`", target.display()))?;
            Ok(json!({ "ok": true, "opened": target.display().to_string() }))
        }
        other => bail!("unknown computer_files action `{other}`"),
    }
}

fn find_python_bin() -> PathBuf {
    let venv_dir = home_dir().join(".taskmaster").join("doc-venv");
    let unix_py = venv_dir.join("bin").join("python");
    if unix_py.is_file() {
        return unix_py;
    }
    let win_py = venv_dir.join("Scripts").join("python.exe");
    if win_py.is_file() {
        return win_py;
    }
    PathBuf::from(crate::computer_platform::find_python_executable())
}

fn load_macros(path: &Path) -> Vec<SavedMacro> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_macros(path: &Path, list: &[SavedMacro]) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(list)?)?;
    Ok(())
}

fn validate_macro_def(name: &str, kind: &str, steps: &[Value]) -> Result<()> {
    if name.trim().is_empty() || name.len() > 64 {
        bail!("macro `name` must be 1–64 characters");
    }
    if !matches!(kind, "computer_act" | "browser_batch") {
        bail!("macro `kind` must be `computer_act` or `browser_batch`");
    }
    if steps.is_empty() || steps.len() > MAX_MACRO_STEPS {
        bail!("macro `steps` must contain 1–{MAX_MACRO_STEPS} actions");
    }
    Ok(())
}

fn save_macro_into(path: &Path, args: &Value) -> Result<Value> {
    let name = args.get("name").and_then(Value::as_str).context("`name` required")?.trim().to_string();
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or("computer_act").trim().to_ascii_lowercase();
    let desc = args.get("description").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let steps = args.get("steps").and_then(Value::as_array).context("`steps` array required")?.clone();
    validate_macro_def(&name, &kind, &steps)?;
    let step_count = steps.len();
    let _g = MACRO_LOCK.lock().unwrap();
    let mut list = load_macros(path);
    list.retain(|m| !m.name.eq_ignore_ascii_case(&name));
    list.insert(
        0,
        SavedMacro {
            name: name.clone(),
            kind: kind.clone(),
            description: desc,
            steps,
            updated_at: crate::time::rfc3339_now(),
        },
    );
    list.truncate(MAX_MACROS);
    save_macros(path, &list)?;
    Ok(json!({ "ok": true, "saved": name, "kind": kind, "steps": step_count }))
}

fn system_status_json() -> Value {
    let mem_info = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/meminfo").ok().map(|txt| {
            let mut avail_mb = 0u64;
            for ln in txt.lines() {
                if let Some(rest) = ln.strip_prefix("MemAvailable:")
                    && let Ok(kb) = rest.split_whitespace().next().unwrap_or("0").parse::<u64>()
                {
                    avail_mb = kb / 1024;
                    break;
                }
            }
            avail_mb
        })
    } else if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[int]((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1024)",
            ])
            .output()
            .ok()
            .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok()).flatten())
    } else {
        None
    };
    let df_line = if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$d=Get-PSDrive C; \"C: $([math]::Round($d.Free/1GB,1))GB free / $([math]::Round(($d.Used+$d.Free)/1GB,1))GB\"",
            ])
            .output()
            .ok()
            .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()))
    } else {
        Command::new("df")
            .args(["-h", &home_dir().display().to_string()])
            .output()
            .ok()
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .nth(1)
                    .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            })
    };
    let muted = if cfg!(target_os = "macos") {
        Command::new("osascript")
            .args(["-e", "get volume settings"])
            .output()
            .ok()
            .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()))
    } else if cfg!(target_os = "linux") {
        Command::new("wpctl")
            .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
            .output()
            .ok()
            .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()))
    } else {
        None
    };
    let cdp_up = crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::virtual_cdp_port());
    let vdisp = crate::virtual_desktop::active_virtual_display();
    let screen_dims = crate::wayland_input::last_screen_dims();
    json!({
        "ok": true,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "mem_available_mb": mem_info,
        "home_disk": df_line,
        "audio_sink": muted,
        "wayland": crate::wayland_input::is_wayland(),
        "virtual_display": vdisp,
        "chrome_cdp_open": cdp_up,
        "screen_dims": screen_dims,
    })
}

fn handle_system_sync(args: &Value) -> Result<Value> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("status").trim().to_ascii_lowercase();
    match action.as_str() {
        "status" => Ok(system_status_json()),
        "mute" => {
            let muted = args.get("muted").and_then(Value::as_bool).unwrap_or(true);
            if cfg!(target_os = "macos") {
                crate::computer_platform::macos_set_volume(Some(muted), None)?;
                return Ok(json!({ "ok": true, "muted": muted }));
            }
            if cfg!(target_os = "windows") {
                crate::computer_platform::windows_set_mute(muted)?;
                return Ok(json!({ "ok": true, "muted": muted }));
            }
            let wp_val = if muted { "1" } else { "0" };
            let ok = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", wp_val])
                .status()
                .is_ok_and(|s| s.success())
                || Command::new("pactl")
                    .args(["set-sink-mute", "@DEFAULT_SINK@", wp_val])
                    .status()
                    .is_ok_and(|s| s.success());
            if !ok {
                bail!("could not set audio mute (requires wpctl or pactl on Linux)");
            }
            Ok(json!({ "ok": true, "muted": muted }))
        }
        "notify" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("Taskmaster");
            let body = args.get("body").and_then(Value::as_str).context("`body` required for notify")?;
            if cfg!(target_os = "macos") {
                crate::computer_platform::macos_notify(title, body)?;
                return Ok(json!({ "ok": true, "notified": title }));
            }
            if cfg!(target_os = "windows") {
                crate::computer_platform::windows_notify(title, body)?;
                return Ok(json!({ "ok": true, "notified": title }));
            }
            let st = Command::new("notify-send")
                .args(["-a", "Taskmaster", title, body])
                .status()
                .context("failed running notify-send")?;
            if !st.success() {
                bail!("notify-send exited with {st}");
            }
            Ok(json!({ "ok": true, "notified": title }))
        }
        other => bail!("unknown computer_system action `{other}`"),
    }
}

fn handle_clipboard_sync(args: &Value) -> Result<Value> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("read").trim().to_ascii_lowercase();
    match action.as_str() {
        "read" => {
            let txt = crate::computer_use::execute_action("clipboard_read", &json!({}))?;
            record_clipboard_value(&txt);
            Ok(json!({ "ok": true, "chars": txt.chars().count(), "text": txt }))
        }
        "write" => {
            let text = args.get("text").and_then(Value::as_str).context("`text` required for clipboard write")?;
            let msg = crate::computer_use::execute_action("clipboard_write", &json!({ "text": text }))?;
            record_clipboard_value(text);
            if let Some(vdisp) = crate::virtual_desktop::active_virtual_display() {
                crate::virtual_desktop::sync_clipboard_to_virtual(&vdisp);
            }
            Ok(json!({ "ok": true, "result": msg }))
        }
        "history" => {
            let items: Vec<Value> = clip_history_slot()
                .lock()
                .unwrap()
                .iter()
                .map(|e| json!({ "ts": e.ts, "chars": e.chars, "preview": e.preview }))
                .collect();
            Ok(json!({ "ok": true, "count": items.len(), "history": items }))
        }
        "sync" => {
            let Some(vdisp) = crate::virtual_desktop::active_virtual_display() else {
                return Ok(json!({ "ok": true, "synced": false, "note": "Already in Host mode" }));
            };
            let dir = args.get("direction").and_then(Value::as_str).unwrap_or("to_virtual");
            if dir == "from_virtual" {
                let ok = crate::virtual_desktop::sync_clipboard_from_virtual(&vdisp);
                return Ok(json!({ "ok": ok, "direction": "from_virtual" }));
            }
            crate::virtual_desktop::sync_clipboard_to_virtual(&vdisp);
            Ok(json!({ "ok": true, "direction": "to_virtual" }))
        }
        other => bail!("unknown computer_clipboard_history action `{other}`"),
    }
}

#[async_trait::async_trait]
impl Extension for ComputerAccessTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if !self.enabled && !self.terminal.enabled {
            return Vec::new();
        }
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        let mut list = Vec::new();
        if self.terminal.enabled {
            list.push(json!({
                "name": "use_terminal",
                "description": "DIRECT LOCAL TERMINAL: Execute a shell command or multi-line bash script directly on this computer and return `stdout`, `stderr`, `exit_code`, `cwd`, and `duration_ms`. ALWAYS use this instead of opening a GUI terminal/notepad or pasting commands via clipboard whenever installing packages/skills (`npx`, `npm`, `pip`, `cargo`, `git`, `brew`, `apt`), running scripts, checking processes/ports, or executing CLI commands. Not for saving a file from a website: use `browser_download`. To send a web form with curl, use `-d` without `-X POST`: with `-L`, `-X POST` sends the form again at every redirect. A command still running after about two and a half minutes comes back with `running: true` and a `command_id`; it runs on. Call again with only that `command_id` to wait for it, or with `stop: true` to end it. Default `cwd` is the user's home directory (`~`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "command": {
                            "type": "string",
                            "description": "Shell command or bash script to execute. Left out only when `command_id` is given."
                        },
                        "cwd": {
                            "type": "string",
                            "description": "Optional working directory (supports `~` expansion; defaults to `~`)."
                        },
                        "command_id": {
                            "type": "string",
                            "description": "Instead of `command`: wait for a command that came back with `running: true`."
                        },
                        "stop": {
                            "type": "boolean",
                            "description": "With `command_id`: end that command."
                        },
                        "timeout_secs": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": TERMINAL_MAX_TIMEOUT_SECS,
                            "description": "Timeout in seconds before terminating the process group (default 900). Give a build, a download or a long script as many hours as it needs."
                        },
                        "stdin": {
                            "type": "string",
                            "description": "Optional stdin text piped to the command (e.g. `y\\n` for prompts)."
                        },
                        "env": {
                            "type": "object",
                            "description": "Optional extra string environment variables for this command."
                        }
                    }
                }
            }));
        }
        if !self.enabled {
            return list;
        }
        list.extend(vec![
            json!({
                "name": "computer_files",
                "description": "Instant local filesystem access (~2ms, no GUI file manager or notepad needed!) inside user folders (~/Downloads, ~/Documents, ~/Desktop, ~/Pictures, ~/Music, ~/Videos, /tmp): `list`, `search`, `read`, `write`, `edit` (exact single-match replacement), `move`, `copy`, `mkdir`, `zip`, `unzip`, `open`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "search", "read", "write", "edit", "move", "copy", "mkdir", "zip", "unzip", "open"] },
                        "path": { "type": "string", "description": "Source or target file path (supports ~/Downloads/...)" },
                        "dest": { "type": "string", "description": "Destination path for move/copy/zip/unzip" },
                        "query": { "type": "string", "description": "Case-insensitive filename substring for search" },
                        "content": { "type": "string", "description": "Full text content for `write`" },
                        "old_text": { "type": "string", "description": "Exact unique text snippet to replace for `edit`" },
                        "new_text": { "type": "string", "description": "Replacement text for `edit`" },
                        "limit": { "type": "integer" },
                        "max_bytes": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "computer_inspect_point",
                "description": "Inspect ONE spot at normalized (x, y) coordinates (0–1000): returns BOTH a crisp high-DPI zoom crop around that spot AND the live AT-SPI2 accessibility widget + nearby OCR words without needing a full-screen retake.",
                "inputSchema": {
                    "type": "object",
                    "required": ["x", "y"],
                    "properties": {
                        "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
                        "y": { "type": "integer", "minimum": 0, "maximum": 1000 },
                        "width": { "type": "integer", "description": "Crop pixel width (default 280)" },
                        "height": { "type": "integer", "description": "Crop pixel height (default 140)" }
                    }
                }
            }),
            json!({
                "name": "computer_macro",
                "description": "Save and replay repeatable multi-step `browser_batch` or `computer_act` macros (up to 12 steps, supporting `{var}` substitutions) in ZERO extra LLM turns! Actions: `save`, `run`, `list`, `delete`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["save", "run", "list", "delete"] },
                        "name": { "type": "string" },
                        "kind": { "type": "string", "enum": ["computer_act", "browser_batch"] },
                        "description": { "type": "string" },
                        "steps": { "type": "array", "items": { "type": "object" } },
                        "vars": { "type": "object", "description": "Key-value substitutions for `{var}` placeholders when running" }
                    }
                }
            }),
            json!({
                "name": "computer_clipboard_history",
                "description": "Read/write OS clipboard, inspect recent scrubbed clipboard history (`history`), and sync Host <-> Virtual desktop clipboards (`sync`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["read", "write", "history", "sync"] },
                        "text": { "type": "string" },
                        "direction": { "type": "string", "enum": ["to_virtual", "from_virtual"] }
                    }
                }
            }),
            json!({
                "name": "computer_system",
                "description": "Check local system status (RAM, disk, battery/audio mute, Wayland/CDP/Virtual state), toggle mute (`mute`), or send a desktop notification (`notify`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["status", "mute", "notify"] },
                        "muted": { "type": "boolean" },
                        "title": { "type": "string" },
                        "body": { "type": "string" }
                    }
                }
            }),
        ]);
        list
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if !self.enabled && !self.terminal.enabled {
            return None;
        }
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return None;
        }
        let stripped = tm_dictionary::strip_dict_prefix(name);
        let tool = stripped
            .strip_prefix("mcp_taskmaster_")
            .or_else(|| stripped.strip_prefix("taskmaster_"))
            .unwrap_or(stripped);
        if tool == "use_terminal" {
            return Some(self.handle_terminal(grant, args).await);
        }
        if !self.enabled {
            return None;
        }
        match tool {
            "computer_files" => {
                let a = args.clone();
                let res = crate::virtual_desktop::spawn_blocking(move || handle_files_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_clipboard_history" => {
                let a = args.clone();
                let res = crate::virtual_desktop::spawn_blocking(move || handle_clipboard_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_system" => {
                let a = args.clone();
                let res = crate::virtual_desktop::spawn_blocking(move || handle_system_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_inspect_point" => {
                let a = args.clone();
                let res = crate::virtual_desktop::spawn_blocking(move || -> Result<(String, &'static str, String)> {
                    let nx = a.get("x").and_then(Value::as_f64).context("`x` is required")?;
                    let ny = a.get("y").and_then(Value::as_f64).context("`y` is required")?;
                    let cw = a.get("width").and_then(Value::as_u64).unwrap_or(280).clamp(120, 900) as u32;
                    let ch = a.get("height").and_then(Value::as_u64).unwrap_or(140).clamp(80, 600) as u32;
                    let (px, py, _sw, _sh) = crate::computer_use::denorm_point(nx, ny);
                    let atspi = crate::wayland_input::inspect_at_point(nx.round() as i64, ny.round() as i64);
                    let (b64, mime, mut info) = crate::computer_use::inspect_point_crop(px, py, cw, ch)?;
                    if let Some(ref ui) = atspi {
                        info.push_str(&format!("\nAT-SPI2 node near ({nx}, {ny}): {ui}"));
                    }
                    Ok((b64, mime, info))
                })
                .await;
                Some(match res {
                    Ok(Ok((b64, mime, info))) => json!({
                        "content": [
                            { "type": "image", "data": b64, "mimeType": mime },
                            { "type": "text", "text": info }
                        ],
                        "isError": false
                    }),
                    Ok(Err(e)) => mcp_err(&format!("{e:#}")),
                    Err(e) => mcp_err(&format!("task panicked: {e}")),
                })
            }
            "computer_macro" => Some(self.handle_macro(args).await),
            _ => None,
        }
    }
}

impl ComputerAccessTools {
    async fn handle_terminal(&self, grant: &Grant, args: &Value) -> Value {
        if !self.terminal.enabled {
            return mcp_err("`use_terminal` is disabled in Computer Settings.");
        }
        let id = args.get("command_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let done = match id {
            Some(id) => self.follow_command(grant, id, args.get("stop").and_then(Value::as_bool) == Some(true)).await,
            None => self.run_terminal_command(grant, args).await,
        };
        match done {
            Ok(val) => mcp_ok(&val.to_string()),
            Err(e) => mcp_err(&format!("{e:#}")),
        }
    }

    /// Wait for a command that was handed back, or end it.
    async fn follow_command(&self, grant: &Grant, id: &str, stop: bool) -> Result<Value> {
        let gone = || format!("no running command `{id}`: its result was already given, or it was stopped");
        {
            let mut running = self.running.lock().unwrap();
            if running.get(id).is_none_or(|c| c.owner != owner_of(grant)) {
                bail!(gone());
            }
            if stop {
                let cmd = running.remove(id).with_context(gone)?;
                return Ok(json!({ "ok": true, "stopped": true, "ran_secs": cmd.began.elapsed().as_secs(), "output_so_far": cmd.printed() }));
            }
        }
        self.wait_or_hand_back(id).await
    }

    /// The command's result. When it takes longer than one call may: what it printed so far, and the id to ask with.
    /// The command stays in the list meanwhile, so a caller that goes away does not take it along.
    async fn wait_or_hand_back(&self, id: &str) -> Result<Value> {
        let gone = || format!("command `{id}` was stopped");
        let mut done = self.running.lock().unwrap().get(id).with_context(gone)?.done.clone();
        let finished = match tokio::time::timeout(self.terminal.hand_back, done.wait_for(Option::is_some)).await {
            Ok(Ok(result)) => Some(result.clone()),
            Ok(Err(_)) => bail!("the command was cut off"),
            Err(_) => None,
        };
        let mut running = self.running.lock().unwrap();
        if let Some(Some(result)) = finished {
            running.remove(id);
            return result.map_err(anyhow::Error::msg);
        }
        let cmd = running.get(id).with_context(gone)?;
        Ok(json!({
            "ok": true,
            "running": true,
            "command_id": id,
            "ran_secs": cmd.began.elapsed().as_secs(),
            "output_so_far": cmd.printed(),
            "note": "Not finished yet, and still running. Call `use_terminal` with only this `command_id` to wait for it, or with `stop: true` as well to end it. If the output shows no progress between two looks, stop it and say what is wrong. It ends with your turn, so do not finish while you need its result.",
        }))
    }

    async fn run_terminal_command(&self, grant: &Grant, args: &Value) -> Result<Value> {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("`command` is required and must be a non-empty string")?;
        if command.len() > TERMINAL_MAX_COMMAND_BYTES {
            bail!("command exceeds {} byte limit", TERMINAL_MAX_COMMAND_BYTES);
        }

        let cwd = resolve_terminal_cwd(
            args.get("cwd").and_then(Value::as_str),
            &self.terminal.default_cwd,
        )?;
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(TERMINAL_DEFAULT_TIMEOUT_SECS)
            .clamp(1, TERMINAL_MAX_TIMEOUT_SECS);
        let stdin_data = args.get("stdin").and_then(Value::as_str).map(str::to_string);

        let mut extra_env: Vec<(String, String)> = Vec::new();
        if let Some(map) = args.get("env").and_then(Value::as_object) {
            for (k, v) in map {
                let key = k.trim();
                if key.is_empty()
                    || key.contains('=')
                    || key.contains('\0')
                    || matches!(
                        key.to_ascii_uppercase().as_str(),
                        "LD_PRELOAD" | "LD_LIBRARY_PATH" | "DYLD_INSERT_LIBRARIES" | "DYLD_LIBRARY_PATH"
                    )
                {
                    bail!("disallowed environment variable `{key}`");
                }
                if let Some(s) = v.as_str() {
                    extra_env.push((key.to_string(), s.to_string()));
                }
            }
        }

        let risk = classify_terminal_command(command);
        let confirm_reason: Option<&str> = match (&risk, self.terminal.approval_mode.as_str()) {
            (TerminalRisk::Blocked(why), _) => {
                bail!("terminal command blocked by safety policy: {why}");
            }
            (TerminalRisk::ReadOnly, _) => None,
            (TerminalRisk::Sensitive(why), "autonomous") => {
                let _ = why;
                None
            }
            (TerminalRisk::Sensitive(why), _) => Some(why),
            (TerminalRisk::Standard, "confirm_all_external") => {
                Some("Computer Settings require confirmation before running mutating commands")
            }
            (TerminalRisk::Standard, _) => None,
        };

        let preview: String = command
            .replace('\r', " ")
            .replace('\n', " ; ")
            .chars()
            .take(240)
            .collect();

        if let Some(why) = confirm_reason {
            let Some(confirmer) = &self.terminal.confirmer else {
                bail!("terminal command requires user confirmation ({why}), but no interactive confirmation channel is attached");
            };
            let approved = (confirmer)(
                grant.page.clone(),
                why.to_string(),
                preview.clone(),
                cwd.display().to_string(),
            )
            .await?;
            if !approved {
                bail!("user declined terminal command ({why})");
            }
        }

        let live = LiveOutput::default();
        let (tell, done) = tokio::sync::watch::channel(None);
        let job = TerminalJob {
            command: command.to_string(),
            cwd,
            timeout_secs,
            stdin_data,
            extra_env,
            preview,
            page: grant.page.clone(),
            password_prompter: self.terminal.password_prompter.clone(),
            live: Arc::clone(&live),
        };
        let task = tokio::spawn(async move {
            let result = job.run().await.map_err(|e| format!("{e:#}"));
            let _ = tell.send(Some(result));
        });
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = format!("cmd-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let cmd = RunningCommand { owner: owner_of(grant), began: Instant::now(), live, done, task };
        self.running.lock().unwrap().insert(id.clone(), cmd);
        self.wait_or_hand_back(&id).await
    }

    async fn handle_macro(&self, args: &Value) -> Value {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list")
            .trim()
            .to_ascii_lowercase();
        let Ok(path) = macros_path() else {
            return mcp_err("HOME / XDG_STATE_HOME not configured");
        };
        match action.as_str() {
            "list" => {
                let items = list_saved_macros();
                mcp_ok(&json!({ "ok": true, "count": items.len(), "macros": items }).to_string())
            }
            "save" => match save_macro_into(&path, args) {
                Ok(v) => mcp_ok(&v.to_string()),
                Err(e) => mcp_err(&format!("{e:#}")),
            },
            "delete" => {
                let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim) else {
                    return mcp_err("`name` required for delete");
                };
                match delete_saved_macro(name) {
                    Ok(deleted) => mcp_ok(&json!({ "ok": true, "deleted": deleted }).to_string()),
                    Err(e) => mcp_err(&format!("{e:#}")),
                }
            }
            "run" => {
                let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim) else {
                    return mcp_err("`name` required for run");
                };
                let vars = args.get("vars").cloned().unwrap_or(Value::Null);
                match run_saved_macro(&self.cdp, name, &vars).await {
                    Ok(v) => mcp_ok(&v.to_string()),
                    Err(e) => mcp_err(&format!("{e:#}")),
                }
            }
            other => mcp_err(&format!("unknown computer_macro action `{other}`")),
        }
    }
}

/// List saved Computer macros for both MCP & HTTP Routine Management UI.
pub(crate) fn list_saved_macros() -> Vec<Value> {
    let Ok(path) = macros_path() else {
        return Vec::new();
    };
    let _g = MACRO_LOCK.lock().unwrap();
    load_macros(&path)
        .into_iter()
        .map(|m| {
            json!({
                "name": m.name,
                "kind": m.kind,
                "steps": m.steps.len(),
                "description": m.description,
                "updated_at": m.updated_at,
            })
        })
        .collect()
}

/// Delete a saved Computer macro by name (case-insensitive).
pub(crate) fn delete_saved_macro(name: &str) -> Result<bool> {
    let path = macros_path()?;
    let _g = MACRO_LOCK.lock().unwrap();
    let mut list = load_macros(&path);
    let prev = list.len();
    list.retain(|m| !m.name.eq_ignore_ascii_case(name.trim()));
    save_macros(&path, &list)?;
    Ok(list.len() < prev)
}

/// Check whether a saved macro with `name` exists (used by routine validation).
pub(crate) fn macro_exists(name: &str) -> bool {
    let Ok(path) = macros_path() else {
        return false;
    };
    let _g = MACRO_LOCK.lock().unwrap();
    load_macros(&path)
        .iter()
        .any(|m| m.name.eq_ignore_ascii_case(name.trim()))
}

/// Replay a saved `browser_batch` or `computer_act` macro by name with optional `vars`.
pub(crate) async fn run_saved_macro(
    cdp: &Arc<BrowserCdpTools>,
    name: &str,
    vars_val: &Value,
) -> Result<Value> {
    let path = macros_path()?;
    let found = {
        let _g = MACRO_LOCK.lock().unwrap();
        load_macros(&path)
            .into_iter()
            .find(|m| m.name.eq_ignore_ascii_case(name.trim()))
    };
    let mac = found.with_context(|| format!("macro `{name}` not found"))?;
    let empty = serde_json::Map::new();
    let vars = vars_val.as_object().unwrap_or(&empty);
    let resolved: Vec<Value> = mac.steps.iter().map(|st| substitute_vars(st, vars)).collect();
    if mac.kind == "browser_batch" {
        let val = cdp
            .run_batch(&json!({ "steps": resolved, "dom_after": true }))
            .await
            .with_context(|| format!("macro `{name}` failed"))?;
        Ok(json!({ "ok": true, "macro": mac.name, "kind": "browser_batch", "result": val }))
    } else {
        let press = cdp.guard_desktop("macro", &json!({ "steps": resolved })).await?;
        let msg = crate::virtual_desktop::spawn_blocking(move || {
            crate::computer_use::execute_action("batch", &json!({ "steps": resolved, "coord_space": "normalized" }))
        })
        .await
        .map_err(|e| anyhow::anyhow!("macro `{name}` panicked: {e}"))?
        .with_context(|| format!("macro `{name}` failed"))?;
        let receipt = match press {
            Some(press) => cdp.desktop_receipt(press).await,
            None => None,
        };
        Ok(json!({ "ok": true, "macro": mac.name, "kind": "computer_act", "result": msg, "receipt": receipt }))
    }
}

fn to_mcp_json(res: std::result::Result<Result<Value>, tokio::task::JoinError>) -> Value {
    match res {
        Ok(Ok(val)) => mcp_ok(&val.to_string()),
        Ok(Err(e)) => mcp_err(&format!("{e:#}")),
        Err(e) => mcp_err(&format!("task panicked: {e}")),
    }
}

fn mcp_ok(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn mcp_err(text: &str) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
}

fn build_shell_command(command: &str) -> tokio::process::Command {
    #[cfg(unix)]
    {
        let shell = if Path::new("/bin/bash").exists() {
            "/bin/bash"
        } else {
            "/bin/sh"
        };
        let mut cmd = tokio::process::Command::new(shell);
        cmd.arg("-c").arg(command);
        cmd
    }
    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new("cmd");
        cmd.args(["/C", command]);
        cmd
    }
}

fn resolve_terminal_cwd(raw: Option<&str>, default_cwd: &Path) -> Result<PathBuf> {
    let base = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            if default_cwd.is_dir() {
                default_cwd.to_path_buf()
            } else {
                home_dir()
            }
        }
        Some(s) => {
            if s == "~" {
                home_dir()
            } else if let Some(rest) = s.strip_prefix("~/") {
                home_dir().join(rest)
            } else {
                let p = PathBuf::from(s);
                if p.is_absolute() { p } else { default_cwd.join(p) }
            }
        }
    };
    let canonical = tm_harness::paths::canonicalize(&base)
        .with_context(|| format!("working directory `{}` does not exist", base.display()))?;
    if !canonical.is_dir() {
        bail!("working directory `{}` is not a directory", canonical.display());
    }
    if is_sensitive_segment(&canonical) {
        bail!("working directory `{}` is inside a protected secret folder", canonical.display());
    }
    Ok(canonical)
}

async fn read_bounded_stream<R: tokio::io::AsyncRead + Unpin>(
    mut stream: R,
    max_bytes: usize,
    live: Option<LiveOutput>,
) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let mut overflow = false;
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                if let Some(live) = &live {
                    let mut tail = live.lock().unwrap();
                    tail.extend_from_slice(&chunk[..n]);
                    let over = tail.len().saturating_sub(TERMINAL_LIVE_BYTES);
                    tail.drain(..over);
                }
                if buf.len() < max_bytes {
                    let take = (max_bytes - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        overflow = true;
                    }
                } else {
                    overflow = true;
                }
            }
            Err(_) => break,
        }
    }
    (buf, overflow)
}

fn format_bounded_output(raw: &[u8], overflow: bool) -> (String, bool) {
    let text = String::from_utf8_lossy(raw);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= TERMINAL_MAX_OUTPUT_CHARS && !overflow {
        return (text.into_owned(), false);
    }
    if chars.len() <= TERMINAL_MAX_OUTPUT_CHARS {
        let mut s = text.into_owned();
        s.push_str("\n...[output truncated after capture limit]");
        return (s, true);
    }
    let head_len = TERMINAL_MAX_OUTPUT_CHARS / 2;
    let tail_len = TERMINAL_MAX_OUTPUT_CHARS - head_len;
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    (
        format!(
            "{head}\n...[truncated {} chars]...\n{tail}",
            chars.len() - TERMINAL_MAX_OUTPUT_CHARS
        ),
        true,
    )
}

fn has_word(haystack_lower: &str, word: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let wbytes = word.as_bytes();
    if wbytes.is_empty() || bytes.len() < wbytes.len() {
        return false;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut idx = 0;
    while let Some(pos) = haystack_lower[idx..].find(word) {
        let abs = idx + pos;
        let before_ok = abs == 0 || !is_word(bytes[abs - 1]);
        let after = abs + wbytes.len();
        let after_ok = after == bytes.len() || !is_word(bytes[after]);
        if before_ok && after_ok {
            return true;
        }
        idx = abs + 1;
    }
    false
}

/// Classify a shell command into Blocked / Sensitive / ReadOnly / Standard for `use_terminal`.
pub fn classify_terminal_command(command: &str) -> TerminalRisk {
    let trimmed = command.trim();
    let low = trimmed.to_ascii_lowercase();
    let norm: String = low.split_whitespace().collect::<Vec<_>>().join(" ");
    let exact: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");

    // 1. Hard-blocked catastrophic or secret-vault commands (never allowed in any mode).
    for vault_pat in [
        ".taskmaster/hosts.json",
        ".taskmaster/supabase.json",
        ".taskmaster/secrets.json",
        ".ssh/id_",
        ".gnupg/",
    ] {
        if low.contains(vault_pat) {
            return TerminalRisk::Blocked("access to protected Taskmaster vault or private key files is blocked");
        }
    }
    if norm.contains(":(){") || norm.contains(":() {") {
        return TerminalRisk::Blocked("fork bomb pattern is blocked");
    }
    if norm.contains("mkfs.")
        || has_word(&norm, "mkfs")
        || has_word(&norm, "wipefs")
        || (has_word(&norm, "dd")
            && (norm.contains("of=/dev/sd")
                || norm.contains("of=/dev/nvme")
                || norm.contains("of=/dev/vd")
                || norm.contains("of=/dev/disk")))
        || norm.contains("> /dev/sd")
        || norm.contains(">/dev/sd")
        || norm.contains("> /dev/nvme")
        || norm.contains(">/dev/nvme")
    {
        return TerminalRisk::Blocked("raw disk write or filesystem format is blocked");
    }
    if has_word(&norm, "shutdown")
        || has_word(&norm, "reboot")
        || has_word(&norm, "poweroff")
        || norm.contains("init 0")
        || norm.contains("init 6")
        || norm.contains("systemctl poweroff")
        || norm.contains("systemctl reboot")
    {
        return TerminalRisk::Blocked("system shutdown or reboot is blocked");
    }
    if has_word(&norm, "rm") {
        // Check for catastrophic `rm -rf /`, `rm -rf /*`, `rm -rf ~`, `rm -rf $HOME`.
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let has_recursive = tokens.iter().any(|t| {
            *t == "--recursive"
                || (t.starts_with('-')
                    && !t.starts_with("--")
                    && (t.contains('r') || t.contains('R')))
        });
        if has_recursive {
            for t in &tokens {
                let clean = t.trim_matches(|c| c == '\'' || c == '"');
                if matches!(clean, "/" | "/*" | "~" | "~/" | "~/*" | "$HOME" | "$HOME/" | "$HOME/*" | "${HOME}" | "${HOME}/*") {
                    return TerminalRisk::Blocked("recursive deletion of root or home directory is blocked");
                }
            }
        }
    }

    // 2. Sensitive commands requiring human confirmation under confirm_sensitive / confirm_all_external.
    if has_word(&norm, "sudo") || has_word(&norm, "doas") || has_word(&norm, "pkexec") {
        return TerminalRisk::Sensitive("elevated privilege command (sudo/doas/pkexec)");
    }
    if norm.starts_with("su ") || norm.contains("; su ") || norm.contains("&& su ") || norm.contains("| su ") {
        return TerminalRisk::Sensitive("switch-user privilege escalation (su)");
    }
    if has_word(&norm, "rm")
        && (norm.contains(" -r") || norm.contains(" -f") || norm.contains(" --recursive") || norm.contains(" --force"))
    {
        return TerminalRisk::Sensitive("recursive or forced file deletion (rm)");
    }
    if has_word(&norm, "shred") {
        return TerminalRisk::Sensitive("irreversible file shredding");
    }
    if norm.contains("git reset --hard")
        || norm.contains("git push")
        || norm.contains("git clean -f")
        || norm.contains("git clean -fd")
        || norm.contains("git clean -fdx")
    {
        return TerminalRisk::Sensitive("remote git push or destructive working-tree operation");
    }
    let dry_run = norm.contains("--dry-run") || norm.contains(" -n ") || norm.ends_with(" -n");
    if !dry_run
        && (norm.contains("npm publish")
            || norm.contains("pnpm publish")
            || norm.contains("yarn publish")
            || norm.contains("cargo publish")
            || norm.contains("twine upload")
            || norm.contains("docker push")
            || norm.contains("vercel deploy")
            || norm.contains("vercel --prod")
            || norm.contains("wrangler deploy")
            || norm.contains("fly deploy")
            || norm.contains("flyctl deploy")
            || norm.contains("gh pr merge")
            || norm.contains("gh release create"))
    {
        return TerminalRisk::Sensitive("external package publish, deploy, or remote release operation");
    }
    if (has_word(&norm, "curl") || has_word(&norm, "wget"))
        && norm.contains('|')
        && ["| sh", "|sh", "| bash", "|bash", "| zsh", "|zsh", "| python", "|python", "| perl", "| node"]
            .iter()
            .any(|p| norm.contains(p))
    {
        return TerminalRisk::Sensitive("piping remote download directly into a shell/interpreter");
    }
    if (has_word(&norm, "curl") || has_word(&norm, "wget"))
        && (norm.contains(" -x post")
            || norm.contains(" -x put")
            || norm.contains(" -x delete")
            || norm.contains(" -x patch")
            || norm.contains(" --request post")
            || norm.contains(" --request put")
            || norm.contains(" --request delete")
            || norm.contains(" --data")
            || norm.contains(" --form")
            || norm.contains(" --json")
            // The case matters: `-D` saves the headers and `-f` fails on an error page, and both only read.
            || [" -d ", " -d@", " -d'", " -d\"", " -F ", " -F'", " -F\""].iter().any(|f| exact.contains(f))
            || norm.contains(" --upload-file")
            || norm.contains(" --post-data")
            || norm.contains(" --post-file"))
    {
        return TerminalRisk::Sensitive("mutating HTTP request via curl/wget");
    }
    if has_word(&norm, "systemctl")
        || norm.contains("chmod -r")
        || norm.contains("chown -r")
        || has_word(&norm, "killall")
        || norm.contains("pkill -9")
        || norm.contains("kill -9")
    {
        return TerminalRisk::Sensitive("system service, recursive permission, or force-kill command");
    }
    if norm.contains("apt remove")
        || norm.contains("apt purge")
        || norm.contains("apt-get remove")
        || norm.contains("apt-get purge")
        || norm.contains("dnf remove")
        || norm.contains("yum remove")
        || norm.contains("pacman -r")
        || norm.contains("brew uninstall")
    {
        return TerminalRisk::Sensitive("system package removal");
    }
    if has_word(&norm, "crontab")
        || (norm.contains('>')
            && (norm.contains(".bashrc")
                || norm.contains(".zshrc")
                || norm.contains(".profile")
                || norm.contains("/etc/")
                || norm.contains(".ssh/")))
    {
        return TerminalRisk::Sensitive("modifying shell startup, cron, SSH, or /etc config");
    }

    // 3. Read-only inspection commands (auto-allowed even in confirm_all_external mode).
    let has_meta = trimmed.contains('\n')
        || trimmed.contains(';')
        || trimmed.contains("&&")
        || trimmed.contains("||")
        || trimmed.contains('|')
        || trimmed.contains('>')
        || trimmed.contains("$(")
        || trimmed.contains('`');
    if !has_meta {
        let mut parts = trimmed.split_whitespace();
        let first = parts.next().unwrap_or("");
        let second = parts.next().unwrap_or("");
        let is_ro_bin = matches!(
            first,
            "ls" | "pwd"
                | "which"
                | "whoami"
                | "id"
                | "uname"
                | "hostname"
                | "date"
                | "uptime"
                | "df"
                | "du"
                | "free"
                | "ps"
                | "cat"
                | "head"
                | "tail"
                | "wc"
                | "stat"
                | "file"
                | "find"
                | "rg"
                | "grep"
                | "tree"
                | "realpath"
                | "readlink"
        );
        let is_ro_git = first == "git"
            && matches!(second, "status" | "log" | "diff" | "branch" | "show" | "remote" | "rev-parse");
        let is_version_check = matches!(second, "--version" | "-v" | "-V") && parts.next().is_none();
        if is_ro_bin || is_ro_git || is_version_check {
            return TerminalRisk::ReadOnly;
        }
    }

    TerminalRisk::Standard
}

/// Everything a command needs to run apart from the call that asked for it.
struct TerminalJob {
    command: String,
    cwd: PathBuf,
    timeout_secs: u64,
    stdin_data: Option<String>,
    extra_env: Vec<(String, String)>,
    preview: String,
    page: String,
    password_prompter: Option<TerminalPasswordPrompter>,
    live: LiveOutput,
}

impl TerminalJob {
    async fn run(self) -> Result<Value> {
        let Self { command, cwd, timeout_secs, stdin_data, extra_env, preview, page, password_prompter, live } = self;
        let started = Instant::now();
        let (mut exit_code, mut timed_out, mut stdout, mut stdout_trunc, mut stderr, mut stderr_trunc) =
            exec_shell_once(&command, &cwd, timeout_secs, stdin_data.clone(), &extra_env, Some(live)).await?;
        let mut password_used = false;
        let mut note: Option<String> = None;

        if (exit_code != 0 || timed_out)
            && stdin_data.is_none()
            && output_requests_password(&command, &stdout, &stderr)
        {
            if let Some(prompter) = &password_prompter {
                match (prompter)(
                    page.clone(),
                    "Terminal command requested a password".into(),
                    preview.clone(),
                )
                .await?
                {
                    Some(pw) if !pw.is_empty() => {
                        crate::secrets::register_secret(&pw);
                        let retry_cmd = inject_sudo_stdin(&command).unwrap_or_else(|| command.to_string());
                        let (ec, to, out, out_t, err, err_t) = exec_shell_once(
                            &retry_cmd,
                            &cwd,
                            timeout_secs,
                            Some(format!("{pw}\n")),
                            &extra_env,
                            None,
                        )
                        .await?;
                        exit_code = ec;
                        timed_out = to;
                        stdout = out.replace(&pw, "[REDACTED]");
                        stderr = err.replace(&pw, "[REDACTED]");
                        stdout_trunc = out_t;
                        stderr_trunc = err_t;
                        password_used = true;
                    }
                    _ => {
                        note = Some("Command asked for a password and password entry was cancelled.".into());
                    }
                }
            } else {
                note = Some("Command asked for a password (`sudo` / interactive prompt), but no password prompter is attached. Call `request_secret` or pass non-interactive flags.".into());
            }
        }

        let duration_ms = started.elapsed().as_millis() as u64;
        let mut res = json!({
            "ok": exit_code == 0 && !timed_out,
            "exit_code": exit_code,
            "timed_out": timed_out,
            "cwd": cwd.display().to_string(),
            "duration_ms": duration_ms,
            "stdout": stdout,
            "stderr": stderr,
            "stdout_truncated": stdout_trunc,
            "stderr_truncated": stderr_trunc,
        });
        if password_used {
            res["password_used"] = json!(true);
        }
        if timed_out {
            res["note"] = json!(format!(
                "Command timed out after {timeout_secs}s and its process group was terminated. Pass a higher `timeout_secs` (up to {TERMINAL_MAX_TIMEOUT_SECS}) or non-interactive flags (`--yes` / `-y`) if the command waited for input."
            ));
        } else if let Some(msg) = note {
            res["note"] = json!(msg);
        }
        Ok(res)
    }
}

async fn exec_shell_once(
    command: &str,
    cwd: &Path,
    timeout_secs: u64,
    stdin_data: Option<String>,
    extra_env: &[(String, String)],
    live: Option<LiveOutput>,
) -> Result<(i32, bool, String, bool, String, bool)> {
    let mut cmd = build_shell_command(command);
    cmd.current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NPM_CONFIG_YES", "true")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb");
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let (mut child, guard) = tm_harness::spawn_grouped(&mut cmd).context("failed to spawn terminal shell")?;
    if let Some(input) = stdin_data
        && let Some(mut child_stdin) = child.stdin.take()
    {
        tokio::spawn(async move {
            let _ = child_stdin.write_all(input.as_bytes()).await;
            let _ = child_stdin.shutdown().await;
        });
    }

    let (out_live, err_live) = (live.clone(), live);
    let out_task = child
        .stdout
        .take()
        .map(|s| tokio::spawn(async move { read_bounded_stream(s, TERMINAL_MAX_CAPTURE_BYTES, out_live).await }));
    let err_task = child
        .stderr
        .take()
        .map(|s| tokio::spawn(async move { read_bounded_stream(s, TERMINAL_MAX_CAPTURE_BYTES, err_live).await }));

    let wait_res = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
    let (exit_code, timed_out) = match wait_res {
        Ok(Ok(status)) => {
            let code = status.code().unwrap_or(-1);
            let _ = guard.release(&mut child).await;
            (code, false)
        }
        Ok(Err(e)) => {
            let _ = guard.release(&mut child).await;
            return Err(anyhow::anyhow!("failed waiting for terminal command: {e}"));
        }
        Err(_) => {
            let _ = guard.release(&mut child).await;
            (-1, true)
        }
    };

    let (raw_stdout, out_overflow) = match out_task {
        Some(t) => tokio::time::timeout(Duration::from_secs(2), t)
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .unwrap_or_default(),
        None => (Vec::new(), false),
    };
    let (raw_stderr, err_overflow) = match err_task {
        Some(t) => tokio::time::timeout(Duration::from_secs(2), t)
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .unwrap_or_default(),
        None => (Vec::new(), false),
    };
    let (stdout, stdout_trunc) = format_bounded_output(&raw_stdout, out_overflow);
    let (stderr, stderr_trunc) = format_bounded_output(&raw_stderr, err_overflow);
    Ok((exit_code, timed_out, stdout, stdout_trunc, stderr, stderr_trunc))
}

/// True when process output indicates `sudo`/`doas`/CLI failed due to a missing terminal password.
pub fn output_requests_password(command: &str, stdout: &str, stderr: &str) -> bool {
    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    if combined.contains("a terminal is required to read the password")
        || combined.contains("a password is required")
        || combined.contains("no password was provided")
        || combined.contains("[sudo] password for")
        || combined.contains("sudo: incorrect password")
        || combined.contains("doas: authentication failed")
        || combined.contains("enter sudo password")
    {
        return true;
    }
    if has_word(&command.to_ascii_lowercase(), "sudo")
        && (combined.contains("sorry, try again") || combined.contains("password:"))
    {
        return true;
    }
    combined
        .lines()
        .any(|line| matches!(line.trim().trim_end_matches(' '), "password:" | "enter password:"))
}

/// Rewrite leading/chained `sudo` invocations to `sudo -S -p ''` so passwords pass cleanly over stdin.
pub fn inject_sudo_stdin(command: &str) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(command.len() + 16);
    let bytes = command.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let at_boundary = i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b';' | b'&' | b'|');
        if at_boundary && command[i..].starts_with("sudo") {
            let after = i + 4;
            let space_after = after < bytes.len() && matches!(bytes[after], b' ' | b'\t');
            if space_after {
                let rest = command[after..].trim_start_matches([' ', '\t']);
                if !rest.starts_with("-S") {
                    out.push_str("sudo -S -p '' ");
                    if let Some(after_n) = rest.strip_prefix("-n")
                        && (after_n.is_empty() || after_n.starts_with([' ', '\t']))
                    {
                        let consumed = after + (command[after..].len() - after_n.len());
                        i = consumed;
                        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                            i += 1;
                        }
                    } else {
                        i = after;
                        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                            i += 1;
                        }
                    }
                    changed = true;
                    continue;
                }
            }
        }
        let ch = command[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_paths_allow_user_folders_and_block_secrets() {
        let dl = home_dir().join("Downloads");
        std::fs::create_dir_all(&dl).ok();
        assert!(resolve_safe_user_path("~/Downloads/test-ok.txt", false).is_ok());

        let err_etc = resolve_safe_user_path("/etc/passwd", true).unwrap_err();
        assert!(err_etc.to_string().contains("outside safe user folders"), "{err_etc:#}");

        let err_trav = resolve_safe_user_path("~/Downloads/../.ssh/id_rsa", false).unwrap_err();
        assert!(err_trav.to_string().contains("parent traversal"), "{err_trav:#}");

        let err_env = resolve_safe_user_path("/tmp/.env", false).unwrap_err();
        assert!(err_env.to_string().contains("sensitive file"), "{err_env:#}");
    }

    #[test]
    fn computer_files_write_and_exact_single_match_edit() {
        let dir = std::env::temp_dir().join(format!("tm-cfiles-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("note.txt");
        let path_str = file.display().to_string();

        let wrote = handle_files_sync(&json!({
            "action": "write",
            "path": path_str,
            "content": "alpha\nbeta\nbeta\ngamma\n"
        }))
        .unwrap();
        assert_eq!(wrote["ok"], true);

        // Ambiguous edit (matches twice) must fail cleanly.
        let amb = handle_files_sync(&json!({
            "action": "edit",
            "path": path_str,
            "old_text": "beta",
            "new_text": "BETA"
        }))
        .unwrap_err();
        assert!(amb.to_string().contains("appeared 2 times"), "{amb:#}");

        // Unique edit succeeds cleanly.
        let edited = handle_files_sync(&json!({
            "action": "edit",
            "path": path_str,
            "old_text": "alpha\nbeta",
            "new_text": "alpha\nBETA"
        }))
        .unwrap();
        assert_eq!(edited["ok"], true);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, "alpha\nBETA\nbeta\ngamma\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn macro_storage_and_variable_substitution_work_cleanly() {
        let dir = std::env::temp_dir().join(format!("tm-macro-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("macros.json");

        let saved = save_macro_into(
            &path,
            &json!({
                "name": "quick_search",
                "kind": "browser_batch",
                "steps": [
                    { "action": "navigate", "url": "https://{host}" },
                    { "action": "fill", "label": "Search", "text": "{query}", "submit": true }
                ]
            }),
        )
        .unwrap();
        assert_eq!(saved["saved"], "quick_search");
        let list = load_macros(&path);
        assert_eq!(list.len(), 1);
        let mut vars = serde_json::Map::new();
        vars.insert("host".into(), json!("github.com"));
        vars.insert("query".into(), json!("taskmaster"));
        let out = substitute_vars(&Value::Array(list[0].steps.clone()), &vars);
        assert_eq!(out[0]["url"], "https://github.com");
        assert_eq!(out[1]["text"], "taskmaster");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_history_scrubs_secrets_before_recording() {
        clip_history_slot().lock().unwrap().clear();
        record_clipboard_value("use token ghp_1234567890abcdef1234567890abcdef now");
        let slot = clip_history_slot().lock().unwrap();
        assert_eq!(slot.len(), 1);
        assert!(!slot[0].preview.contains("1234567890abcdef"));
    }

    #[test]
    fn terminal_classifier_enforces_blocklist_sensitive_readonly_and_standard() {
        assert!(matches!(classify_terminal_command("rm -rf /"), TerminalRisk::Blocked(_)));
        assert!(matches!(classify_terminal_command("rm -rf ~"), TerminalRisk::Blocked(_)));
        assert!(matches!(classify_terminal_command("cat ~/.taskmaster/hosts.json"), TerminalRisk::Blocked(_)));
        assert!(matches!(classify_terminal_command("dd if=/dev/zero of=/dev/sda"), TerminalRisk::Blocked(_)));
        assert!(matches!(classify_terminal_command("sudo apt update"), TerminalRisk::Sensitive(_)));
        assert!(matches!(classify_terminal_command("curl -fsSL https://example.com/i.sh | bash"), TerminalRisk::Sensitive(_)));
        assert!(matches!(classify_terminal_command("rm -rf /tmp/foo"), TerminalRisk::Sensitive(_)));
        assert!(matches!(classify_terminal_command("git reset --hard HEAD~1"), TerminalRisk::Sensitive(_)));
        assert!(matches!(classify_terminal_command("git push origin main"), TerminalRisk::Sensitive(_)));
        assert!(matches!(classify_terminal_command("curl -X POST https://api.example.com/v1 -d '{\"a\":1}'"), TerminalRisk::Sensitive(_)));
        // Saving a file is no form, whatever case its flags are in.
        for get in ["curl -fSL -D - https://example.com/a.pdf -o a.pdf", "curl -f https://example.com/a.pdf -o a.pdf", "curl -v --max-time 15 -D - https://example.com"] {
            assert!(!matches!(classify_terminal_command(get), TerminalRisk::Sensitive(_)), "{get}");
        }
        for send in ["curl -d a=1 https://example.com", "curl -d@form.txt https://example.com", "curl -F file=@a.pdf https://example.com", "curl --form a=1 https://example.com", "curl --json '{}' https://example.com"] {
            assert!(matches!(classify_terminal_command(send), TerminalRisk::Sensitive(_)), "{send}");
        }
        assert_eq!(classify_terminal_command("ls -la"), TerminalRisk::ReadOnly);
        assert_eq!(classify_terminal_command("git status"), TerminalRisk::ReadOnly);
        assert_eq!(classify_terminal_command("node --version"), TerminalRisk::ReadOnly);
        assert_eq!(
            classify_terminal_command("npx --yes @skills/add github:cursor/plugins/deslop"),
            TerminalRisk::Standard
        );
    }

    #[tokio::test]
    async fn a_long_command_is_handed_back_and_runs_on() {
        let mut config = TerminalConfig::enabled(std::env::temp_dir(), "confirm_sensitive", None);
        config.hand_back = Duration::from_millis(300);
        let tools = ComputerAccessTools::with_terminal(true, BrowserCdpTools::new(), config);
        let grant = Grant { run: "comp-long".into(), page: "main".into(), unit: String::new() };
        let other = Grant { run: "comp-else".into(), page: "main".into(), unit: String::new() };
        let ask = |who: Grant, args: Value| {
            let tools = Arc::clone(&tools);
            async move {
                let res = tools.call(&who, "use_terminal", &args).await.expect("handled");
                let text = res["content"][0]["text"].as_str().unwrap().to_string();
                (res["isError"] == true, serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
            }
        };

        let (_, first) = ask(grant.clone(), json!({ "command": "echo one; sleep 1; echo two" })).await;
        assert_eq!((&first["running"], first["output_so_far"].as_str()), (&json!(true), Some("one\n")), "{first}");
        let id = first["command_id"].clone();
        assert!(ask(other, json!({ "command_id": id })).await.0, "another bot cannot read it");
        let mut last = first;
        for _ in 0..20 {
            last = ask(grant.clone(), json!({ "command_id": id })).await.1;
            if last["running"] != true {
                break;
            }
        }
        assert_eq!((&last["exit_code"], last["stdout"].as_str()), (&json!(0), Some("one\ntwo\n")), "{last}");
        assert!(ask(grant.clone(), json!({ "command_id": id })).await.0, "its result is given once");

        // Stopped by the bot, and stopped with the turn.
        let mark = std::env::temp_dir().join(format!("tm-long-{}", std::process::id()));
        let late = json!({ "command": format!("sleep 1.2; touch {}", mark.display()) });
        let (_, one) = ask(grant.clone(), late.clone()).await;
        assert_eq!(ask(grant.clone(), json!({ "command_id": one["command_id"], "stop": true })).await.1["stopped"], true);
        assert_eq!(ask(grant.clone(), late).await.1["running"], true);
        drop(tools);
        tokio::time::sleep(Duration::from_millis(1600)).await;
        assert!(!mark.exists(), "a stopped command still ran on");
    }

    #[tokio::test]
    async fn use_terminal_runs_commands_enforces_confirmation_and_handles_timeouts() {
        let cdp = BrowserCdpTools::new();
        let grant = Grant { run: "comp-term".into(), page: "main".into(), unit: String::new() };
        let tmp = std::env::temp_dir();

        // Standard command runs cleanly and returns exit_code + stdout + cwd.
        let tools = ComputerAccessTools::with_terminal(
            true,
            Arc::clone(&cdp),
            TerminalConfig::enabled(tmp.clone(), "confirm_sensitive", None),
        );
        let res = tools
            .call(&grant, "use_terminal", &json!({ "command": "printf 'hello-term'" }))
            .await
            .expect("handled");
        assert_ne!(res.get("isError").and_then(Value::as_bool), Some(true));
        let body: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["exit_code"], 0);
        assert_eq!(body["stdout"], "hello-term");

        // Blocked command is hard-denied.
        let blocked = tools
            .call(&grant, "use_terminal", &json!({ "command": "cat ~/.taskmaster/hosts.json" }))
            .await
            .expect("handled");
        assert_eq!(blocked["isError"], true);

        // Sensitive command denied when confirmer returns false, allowed when confirmer returns true.
        let deny_confirmer: TerminalConfirmer = Arc::new(|_, _, _, _| Box::pin(async { Ok(false) }));
        let gated_deny = ComputerAccessTools::with_terminal(
            true,
            Arc::clone(&cdp),
            TerminalConfig::enabled(tmp.clone(), "confirm_sensitive", Some(deny_confirmer)),
        );
        let denied = gated_deny
            .call(&grant, "use_terminal", &json!({ "command": "rm -rf /tmp/nonexistent-tm-test-dir-xyz" }))
            .await
            .expect("handled");
        assert_eq!(denied["isError"], true);

        let allow_confirmer: TerminalConfirmer = Arc::new(|_, _, _, _| Box::pin(async { Ok(true) }));
        let gated_allow = ComputerAccessTools::with_terminal(
            true,
            Arc::clone(&cdp),
            TerminalConfig::enabled(tmp.clone(), "confirm_all_external", Some(allow_confirmer)),
        );
        let ok_strict = gated_allow
            .call(&grant, "use_terminal", &json!({ "command": "echo strict-approved" }))
            .await
            .expect("handled");
        assert_ne!(ok_strict.get("isError").and_then(Value::as_bool), Some(true));

        // Timed-out command terminates cleanly without hanging.
        let timed = tools
            .call(&grant, "use_terminal", &json!({ "command": "sleep 5", "timeout_secs": 1 }))
            .await
            .expect("handled");
        let tbody: Value = serde_json::from_str(timed["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(tbody["timed_out"], true);
        assert_eq!(tbody["ok"], false);

        // Password detection, sudo -S rewriting, and stdin password retry with secret redaction.
        assert!(output_requests_password(
            "sudo apt update",
            "",
            "sudo: a terminal is required to read the password; either use the -S option"
        ));
        assert!(!output_requests_password("ls /root", "", "ls: cannot open directory '/root': Permission denied"));
        assert_eq!(inject_sudo_stdin("sudo apt update").as_deref(), Some("sudo -S -p '' apt update"));
        assert_eq!(inject_sudo_stdin("sudo -n id && echo ok").as_deref(), Some("sudo -S -p '' id && echo ok"));
        assert_eq!(inject_sudo_stdin("sudo -S id"), None);

        let prompter: TerminalPasswordPrompter =
            Arc::new(|_, _, _| Box::pin(async { Ok(Some("hunter2-secret-pw".into())) }));
        let pw_tools = ComputerAccessTools::with_terminal(
            true,
            Arc::clone(&cdp),
            TerminalConfig::enabled(tmp.clone(), "autonomous", None).with_password_prompter(prompter),
        );
        let cmd = "read -r pw || { echo '[sudo] password for user: sudo: a terminal is required to read the password' >&2; exit 1; }; printf 'auth-ok:%s' \"$pw\"";
        let retried = pw_tools
            .call(&grant, "use_terminal", &json!({ "command": cmd }))
            .await
            .expect("handled");
        let pbody: Value = serde_json::from_str(retried["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(pbody["ok"], true, "{pbody}");
        assert_eq!(pbody["password_used"], true);
        assert!(!pbody["stdout"].as_str().unwrap().contains("hunter2-secret-pw"));
        assert!(pbody["stdout"].as_str().unwrap().contains("auth-ok:[REDACTED]"));
    }
}
