//! Rich local Computer Access MCP tools complementing physical screen actions.
//!
//! Exposes five high-leverage tools to active Computer Team coordinators and workers:
//! - [`computer_files`]: fast bounded local file operations (`list`, `search`, `read`, `move`,
//!   `copy`, `mkdir`, `zip`, `unzip`, `open`) strictly confined to safe user directories.
//! - [`computer_inspect_point`]: zoomed crop + AT-SPI2/OCR inspection around a `(x, y)` coordinate.
//! - [`computer_macro`]: save and replay deterministic `computer_act` or `browser_batch` macros
//!   with `{var}` substitutions in zero extra LLM turns.
//! - [`computer_clipboard_history`]: read, write, track scrubbed clipboard history, and sync
//!   between Host and Virtual Xvfb displays.
//! - [`computer_system`]: system telemetry (`status`), safe audio mute (`mute`), and desktop alerts (`notify`).

use std::collections::VecDeque;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::browser_cdp::BrowserCdpTools;
use crate::web_access::WebRole;

const MAX_CLIPBOARD_HISTORY: usize = 15;
const MAX_MACROS: usize = 48;
const MAX_MACRO_STEPS: usize = 12;

static CLIP_HISTORY: OnceLock<Mutex<VecDeque<ClipboardEntry>>> = OnceLock::new();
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
}

impl ComputerAccessTools {
    pub fn new(enabled: bool, cdp: Arc<BrowserCdpTools>) -> Arc<Self> {
        Arc::new(Self { enabled, cdp })
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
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
        PathBuf::from("/tmp"),
    ];
    let xdg_data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| h.join(".local/share"));
    roots.push(xdg_data.join("taskmaster").join("docs"));
    roots
}

fn is_sensitive_segment(path: &Path) -> bool {
    let low = path.to_string_lossy().to_ascii_lowercase();
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    low.contains("/.ssh")
        || low.contains("/.gnupg")
        || low.contains("/.aws")
        || low.contains("/.kube")
        || low.ends_with("/.taskmaster/hosts.json")
        || low.ends_with("/.taskmaster/supabase.json")
        || fname == ".env"
        || fname.starts_with(".env.")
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
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        h.join(rest)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() { p } else { h.join("Downloads").join(p) }
    };
    let clean = normalize_lexical(&joined)?;
    let target = if must_exist {
        std::fs::canonicalize(&clean)
            .with_context(|| format!("path does not exist: {}", clean.display()))?
    } else {
        let parent = clean.parent().context("path must have a parent directory")?;
        if parent.exists() {
            let canon_parent = std::fs::canonicalize(parent)?;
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
        let rc = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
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

fn clip_history_slot() -> &'static Mutex<VecDeque<ClipboardEntry>> {
    CLIP_HISTORY.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_CLIPBOARD_HISTORY)))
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
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || is_sensitive_segment(&p) {
            continue;
        }
        let is_dir = p.is_dir();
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

fn handle_files_sync(args: &Value) -> Result<Value> {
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
    let venv_py = home_dir().join(".taskmaster").join("doc-venv").join("bin").join("python");
    if venv_py.is_file() {
        venv_py
    } else {
        PathBuf::from("python3")
    }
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
    let mem_info = std::fs::read_to_string("/proc/meminfo").ok().map(|txt| {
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
    });
    let df_line = Command::new("df")
        .args(["-h", &home_dir().display().to_string()])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .nth(1)
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        });
    let muted = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
        .ok()
        .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()));
    let cdp_up = crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::VIRTUAL_CDP_PORT);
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
                bail!("could not set audio mute (requires wpctl or pactl)");
            }
            Ok(json!({ "ok": true, "muted": muted }))
        }
        "notify" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("Taskmaster");
            let body = args.get("body").and_then(Value::as_str).context("`body` required for notify")?;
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
        if !self.enabled {
            return Vec::new();
        }
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        vec![
            json!({
                "name": "computer_files",
                "description": "Instant local filesystem access (~2ms, no GUI file manager needed!) inside user folders (~/Downloads, ~/Documents, ~/Desktop, ~/Pictures, ~/Music, ~/Videos, /tmp): `list`, `search`, `read`, `move`, `copy`, `mkdir`, `zip`, `unzip`, `open`.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "search", "read", "move", "copy", "mkdir", "zip", "unzip", "open"] },
                        "path": { "type": "string", "description": "Source path (supports ~/Downloads/...)" },
                        "dest": { "type": "string", "description": "Destination path for move/copy/zip/unzip" },
                        "query": { "type": "string", "description": "Case-insensitive filename substring for search" },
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
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if !self.enabled {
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
        match tool {
            "computer_files" => {
                let a = args.clone();
                let res = tokio::task::spawn_blocking(move || handle_files_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_clipboard_history" => {
                let a = args.clone();
                let res = tokio::task::spawn_blocking(move || handle_clipboard_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_system" => {
                let a = args.clone();
                let res = tokio::task::spawn_blocking(move || handle_system_sync(&a)).await;
                Some(to_mcp_json(res))
            }
            "computer_inspect_point" => {
                let a = args.clone();
                let res = tokio::task::spawn_blocking(move || -> Result<(String, &'static str, String)> {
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
        let msg = tokio::task::spawn_blocking(move || {
            crate::computer_use::execute_action("batch", &json!({ "steps": resolved, "coord_space": "normalized" }))
        })
        .await
        .map_err(|e| anyhow::anyhow!("macro `{name}` panicked: {e}"))?
        .with_context(|| format!("macro `{name}` failed"))?;
        Ok(json!({ "ok": true, "macro": mac.name, "kind": "computer_act", "result": msg }))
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
}
