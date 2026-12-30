//! Optional local Vision-Language-Action desktop motor backend for Steelman Labs'
//! `Dexter-1-0.8B` (Apache 2.0, `Steelman-Labs/dexter`).
//!
//! Speaks `dexter-server`'s native MessagePack-over-WebSocket protocol (`ws://127.0.0.1:8765/ws`)
//! through a resident Python bridge (`dexter_bridge.py`) running inside
//! `~/.taskmaster/dexter/server/.venv`, and can auto-start `dexter-server` on demand.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DEFAULT_DEXTER_URL: &str = "ws://127.0.0.1:8765/ws";
const DEXTER_MODEL_ID: &str = "SteelmanLabs/Dexter-1-0.8B";
const DEXTER_REPO_URL: &str = "https://github.com/Steelman-Labs/dexter.git";
const DEXTER_BRIDGE_PY: &str = include_str!("dexter_bridge.py");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DexterInstallStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Default for DexterInstallStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            message: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DexterStatus {
    pub installed: bool,
    pub running: bool,
    pub server_url: String,
    pub model: String,
    pub install_dir: String,
    pub install: DexterInstallStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DexterChunkResult {
    /// Each row is `[x, y, left_btn, right_btn, scroll]` with `x, y` in `[0.0, 1.0]`.
    pub rows: Vec<[f64; 5]>,
    /// `"none"`, `"complete"`, or `"impossible"`.
    pub step_status: String,
    pub inference_ms: f64,
    pub frame_id: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DexterMotorEvent {
    Move { x: f64, y: f64 },
    LeftClick { x: f64, y: f64 },
    RightClick { x: f64, y: f64 },
    Drag { x1: f64, y1: f64, x2: f64, y2: f64 },
    Scroll { dy: i64 },
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DexterButtonState {
    pub left_down: bool,
    pub right_down: bool,
    pub drag_start: Option<(f64, f64)>,
}

struct DexterBridgeProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    url: String,
}

static DEXTER_INSTALL: OnceLock<Mutex<DexterInstallStatus>> = OnceLock::new();
static DEXTER_SERVER: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
static DEXTER_BRIDGE: OnceLock<Mutex<Option<DexterBridgeProcess>>> = OnceLock::new();
static LAST_DEXTER_USE: OnceLock<Mutex<Instant>> = OnceLock::new();
static IDLE_REAPER_STARTED: OnceLock<()> = OnceLock::new();
const SERVER_PROBE_TTL: Duration = Duration::from_secs(10);
static SERVER_PROBE_CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();

fn touch_last_use() {
    let slot = LAST_DEXTER_USE.get_or_init(|| Mutex::new(Instant::now()));
    *slot.lock().unwrap() = Instant::now();
}

fn ensure_idle_reaper() {
    if cfg!(test) {
        return;
    }
    IDLE_REAPER_STARTED.get_or_init(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(30));
                let idle_secs = std::env::var("TM_DEXTER_IDLE_SECS")
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(480);
                if idle_secs == 0 {
                    continue;
                }
                let has_managed = server_slot().lock().unwrap().is_some();
                if !has_managed {
                    continue;
                }
                let elapsed = LAST_DEXTER_USE
                    .get_or_init(|| Mutex::new(Instant::now()))
                    .lock()
                    .unwrap()
                    .elapsed();
                if elapsed >= Duration::from_secs(idle_secs) {
                    let _ = stop_server();
                }
            }
        });
    });
}

fn install_slot() -> &'static Mutex<DexterInstallStatus> {
    DEXTER_INSTALL.get_or_init(|| Mutex::new(DexterInstallStatus::default()))
}

fn server_slot() -> &'static Mutex<Option<Child>> {
    DEXTER_SERVER.get_or_init(|| Mutex::new(None))
}

fn bridge_slot() -> &'static Mutex<Option<DexterBridgeProcess>> {
    DEXTER_BRIDGE.get_or_init(|| Mutex::new(None))
}

pub fn install_status() -> DexterInstallStatus {
    install_slot().lock().unwrap().clone()
}

fn set_install_status(state: &str, message: Option<String>) {
    let mut g = install_slot().lock().unwrap();
    g.state = state.to_string();
    g.message = message;
}

pub fn server_url() -> String {
    let raw = std::env::var("TM_DEXTER_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_DEXTER_URL.to_string());
    normalize_ws_url(&raw)
}

pub(crate) fn normalize_ws_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let mut url = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        trimmed.to_string()
    } else {
        format!("ws://{trimmed}")
    };
    if !url.ends_with("/ws") {
        url.push_str("/ws");
    }
    url
}

pub(crate) fn parse_host_port(url: &str) -> Option<(String, u16)> {
    let stripped = url
        .trim()
        .strip_prefix("ws://")
        .or_else(|| url.trim().strip_prefix("wss://"))
        .or_else(|| url.trim().strip_prefix("http://"))
        .or_else(|| url.trim().strip_prefix("https://"))
        .unwrap_or(url.trim());
    let authority = stripped.split('/').next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str.parse::<u16>().ok()?;
        let host = host.trim_matches(|c| c == '[' || c == ']').to_string();
        if host.is_empty() {
            return None;
        }
        Some((host, port))
    } else {
        Some((authority.to_string(), 8765))
    }
}

pub fn install_dir() -> PathBuf {
    crate::settings::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".taskmaster")
        .join("dexter")
}

pub fn server_dir() -> PathBuf {
    install_dir().join("server")
}

pub fn venv_python() -> PathBuf {
    server_dir().join(".venv").join("bin").join("python")
}

pub fn venv_server_bin() -> PathBuf {
    server_dir().join(".venv").join("bin").join("dexter-server")
}

pub fn is_installed() -> bool {
    venv_server_bin().is_file() && venv_python().is_file()
}

fn probe_server_running_uncached() -> bool {
    if cfg!(test) || !is_installed() {
        return false;
    }
    let Some((host, port)) = parse_host_port(&server_url()) else {
        return false;
    };
    let Ok(mut addrs) = (host.as_str(), port).to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    let running = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok();
    let cache = SERVER_PROBE_CACHE.get_or_init(|| Mutex::new(None));
    *cache.lock().unwrap() = Some((Instant::now(), running));
    running
}

pub fn is_server_running() -> bool {
    if cfg!(test) || !is_installed() {
        return false;
    }
    let cache = SERVER_PROBE_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, running)) = *cache.lock().unwrap()
        && at.elapsed() < SERVER_PROBE_TTL
    {
        return running;
    }
    probe_server_running_uncached()
}

pub fn status() -> DexterStatus {
    let dir = install_dir();
    DexterStatus {
        installed: is_installed(),
        running: is_server_running(),
        server_url: server_url(),
        model: DEXTER_MODEL_ID.to_string(),
        install_dir: dir.display().to_string(),
        install: install_status(),
    }
}

fn has_cuda_gpu() -> bool {
    Command::new("nvidia-smi")
        .arg("--query-gpu=name")
        .arg("--format=csv,noheader")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn dexter_log_path() -> PathBuf {
    if let Some(home) = crate::settings::home_dir() {
        let dir = home.join(".local").join("state").join("taskmaster");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("dexter-server.log");
    }
    std::env::temp_dir().join("tm-dexter-server.log")
}

/// Ensure the local `dexter-server` daemon is listening on `server_url()`.
/// Auto-launches `~/.taskmaster/dexter/server/.venv/bin/dexter-server` when installed.
pub fn ensure_server_running() -> Result<()> {
    touch_last_use();
    ensure_idle_reaper();
    if is_server_running() {
        return Ok(());
    }
    if !is_installed() {
        bail!(
            "Dexter-1 is not installed in {}. Run POST /api/dexter/install (or `cd {}/server && uv sync`).",
            install_dir().display(),
            install_dir().display()
        );
    }

    let (host, port) = parse_host_port(&server_url()).unwrap_or_else(|| ("127.0.0.1".into(), 8765));
    let device = std::env::var("TM_DEXTER_DEVICE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if has_cuda_gpu() {
                "cuda:0".to_string()
            } else {
                "cpu".to_string()
            }
        });

    let log_path = dexter_log_path();
    {
        let mut slot = server_slot().lock().unwrap();
        let still_alive = slot
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_none());
        if !still_alive {
            let log_file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&log_path)
                .ok();
            let stdout_cfg = log_file
                .as_ref()
                .and_then(|f| f.try_clone().ok())
                .map(Stdio::from)
                .unwrap_or_else(Stdio::null);
            let stderr_cfg = log_file.map(Stdio::from).unwrap_or_else(Stdio::null);

            let child = Command::new(venv_server_bin())
                .args([
                    "serve",
                    "--host",
                    &host,
                    "--port",
                    &port.to_string(),
                    "--device",
                    &device,
                ])
                .current_dir(server_dir())
                .stdin(Stdio::null())
                .stdout(stdout_cfg)
                .stderr(stderr_cfg)
                .spawn()
                .with_context(|| {
                    format!(
                        "failed to launch dexter-server ({})",
                        venv_server_bin().display()
                    )
                })?;
            *slot = Some(child);
        }
    }

    let deadline = Instant::now() + Duration::from_secs(35);
    while Instant::now() < deadline {
        if probe_server_running_uncached() {
            return Ok(());
        }
        {
            let mut slot = server_slot().lock().unwrap();
            if let Some(child) = slot.as_mut()
                && let Ok(Some(exit)) = child.try_wait()
            {
                *slot = None;
                let tail = std::fs::read_to_string(&log_path)
                    .ok()
                    .and_then(|s| {
                        s.lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| format!("exit status {exit}"));
                bail!("dexter-server exited before becoming ready: {tail}");
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    bail!(
        "Timed out waiting for dexter-server on {host}:{port} (see {})",
        log_path.display()
    )
}

/// Stop the managed `dexter-server` child process and resident bridge (frees GPU VRAM).
pub fn stop_server() -> bool {
    if let Some(cache) = SERVER_PROBE_CACHE.get() {
        *cache.lock().unwrap() = Some((Instant::now(), false));
    }
    {
        let mut bg = bridge_slot().lock().unwrap();
        if let Some(mut b) = bg.take() {
            let _ = writeln!(b.stdin, "{{\"cmd\":\"quit\"}}");
            let _ = b.stdin.flush();
            let _ = b.child.kill();
            let _ = b.child.wait();
        }
    }
    let mut slot = server_slot().lock().unwrap();
    if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
        return true;
    }
    false
}

/// Clone and sync `Steelman-Labs/dexter` into `~/.taskmaster/dexter` in the background.
pub fn start_local_install() -> DexterInstallStatus {
    {
        let mut g = install_slot().lock().unwrap();
        if g.state == "installing" {
            return g.clone();
        }
        g.state = "installing".to_string();
        g.message = Some("Cloning Steelman-Labs/dexter into ~/.taskmaster/dexter…".to_string());
    }
    std::thread::spawn(|| {
        if !crate::computer_use::has_bin("git") {
            set_install_status(
                "failed",
                Some("git is required to install Dexter-1".to_string()),
            );
            return;
        }
        if !crate::computer_use::has_bin("uv") {
            set_install_status(
                "failed",
                Some("uv is required to install Dexter-1 (https://docs.astral.sh/uv/)".to_string()),
            );
            return;
        }
        let dir = install_dir();
        if let Some(parent) = dir.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !dir.join(".git").exists() {
            let out = Command::new("git")
                .args(["clone", "--depth", "1", DEXTER_REPO_URL])
                .arg(&dir)
                .output();
            match out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    set_install_status(
                        "failed",
                        Some(if err.is_empty() {
                            "git clone failed".into()
                        } else {
                            err
                        }),
                    );
                    return;
                }
                Err(e) => {
                    set_install_status("failed", Some(format!("git clone failed: {e}")));
                    return;
                }
            }
        }
        set_install_status(
            "installing",
            Some("Installing Dexter-1 server dependencies with uv sync…".to_string()),
        );
        let srv = server_dir();
        let sync = Command::new("uv").args(["sync"]).current_dir(&srv).output();
        match sync {
            Ok(o) if o.status.success() => {
                set_install_status(
                    "ready",
                    Some(format!(
                        "Installed in {}. Taskmaster will auto-start dexter-server when needed.",
                        srv.display()
                    )),
                );
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                let tail = err
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("uv sync failed")
                    .trim()
                    .to_string();
                set_install_status("failed", Some(tail));
            }
            Err(e) => {
                set_install_status("failed", Some(format!("uv sync failed: {e}")));
            }
        }
    });
    install_status()
}

fn ensure_bridge_script() -> Result<PathBuf> {
    let dir = install_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(".tm_dexter_bridge.py");
    let needs_write = std::fs::read_to_string(&path)
        .map(|existing| existing != DEXTER_BRIDGE_PY)
        .unwrap_or(true);
    if needs_write {
        std::fs::write(&path, DEXTER_BRIDGE_PY)
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(path)
}

fn spawn_bridge(url: &str) -> Result<DexterBridgeProcess> {
    let py = venv_python();
    if !py.is_file() {
        bail!(
            "Dexter Python venv missing at {} (install Dexter first)",
            py.display()
        );
    }
    let script = ensure_bridge_script()?;
    let mut child = Command::new(&py)
        .arg("-u")
        .arg(&script)
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to spawn Dexter bridge ({})", py.display()))?;
    let stdin = child.stdin.take().context("Dexter bridge missing stdin")?;
    let stdout = child
        .stdout
        .take()
        .context("Dexter bridge missing stdout")?;
    Ok(DexterBridgeProcess {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        url: url.to_string(),
    })
}

fn bridge_call(payload: &Value) -> Result<Value> {
    let url = server_url();
    let mut slot = bridge_slot().lock().unwrap();

    let needs_spawn = match slot.as_mut() {
        None => true,
        Some(proc) => proc.url != url || proc.child.try_wait().ok().flatten().is_some(),
    };
    if needs_spawn {
        if let Some(mut old) = slot.take() {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
        *slot = Some(spawn_bridge(&url)?);
    }

    let proc = slot.as_mut().unwrap();
    let line = serde_json::to_string(payload)?;
    if writeln!(proc.stdin, "{line}").is_err() || proc.stdin.flush().is_err() {
        if let Some(mut old) = slot.take() {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
        bail!("Dexter bridge stdin closed");
    }

    let mut reply_line = String::new();
    let n = proc
        .stdout
        .read_line(&mut reply_line)
        .context("failed reading Dexter bridge response")?;
    if n == 0 {
        if let Some(mut old) = slot.take() {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
        bail!("Dexter bridge exited unexpectedly");
    }
    let parsed: Value =
        serde_json::from_str(reply_line.trim()).context("invalid JSON from Dexter bridge")?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("unknown Dexter bridge error");
        bail!("Dexter bridge error: {err}");
    }
    Ok(parsed)
}

fn write_temp_frame(frame_bytes: &[u8]) -> Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("tm-dexter-frame-{}.img", std::process::id()));
    std::fs::write(&path, frame_bytes)
        .with_context(|| format!("failed writing Dexter frame {}", path.display()))?;
    Ok(path)
}

/// Begin a new Dexter-1 visual-motor episode on the resident WebSocket connection.
pub fn begin_session(
    session_id: &str,
    instruction: &str,
    width: u32,
    height: u32,
    warmup_frame: Option<&[u8]>,
) -> Result<()> {
    ensure_server_running()?;
    let frame_path = match warmup_frame {
        Some(bytes) => Some(write_temp_frame(bytes)?.display().to_string()),
        None => None,
    };
    bridge_call(&json!({
        "cmd": "begin",
        "session_id": session_id,
        "instruction": instruction,
        "width": width,
        "height": height,
        "frame_path": frame_path,
    }))?;
    Ok(())
}

/// Send one live screen observation + normalized cursor state `[x, y, left, right, scroll]`
/// and receive the predicted trajectory chunk + `step_status`.
pub fn step_session(
    session_id: &str,
    frame_bytes: &[u8],
    cursor: [f64; 5],
) -> Result<DexterChunkResult> {
    touch_last_use();
    let frame_path = write_temp_frame(frame_bytes)?;
    let reply = bridge_call(&json!({
        "cmd": "step",
        "session_id": session_id,
        "frame_path": frame_path.display().to_string(),
        "cursor": cursor,
    }))?;
    parse_chunk_response(&reply)
}

/// End an active Dexter-1 episode cleanly.
pub fn end_session(session_id: &str) {
    let _ = bridge_call(&json!({
        "cmd": "end",
        "session_id": session_id,
    }));
}

pub(crate) fn parse_chunk_response(val: &Value) -> Result<DexterChunkResult> {
    let rows_val = val
        .get("rows")
        .and_then(Value::as_array)
        .context("Dexter chunk response missing `rows`")?;
    let mut rows = Vec::with_capacity(rows_val.len());
    for row in rows_val {
        let Some(arr) = row.as_array() else { continue };
        if arr.len() < 5 {
            continue;
        }
        rows.push([
            arr[0].as_f64().unwrap_or(0.5).clamp(0.0, 1.0),
            arr[1].as_f64().unwrap_or(0.5).clamp(0.0, 1.0),
            arr[2].as_f64().unwrap_or(0.0),
            arr[3].as_f64().unwrap_or(0.0),
            arr[4].as_f64().unwrap_or(0.0),
        ]);
    }
    let step_status = val
        .get("step_status")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .trim()
        .to_ascii_lowercase();
    let inference_ms = val
        .get("inference_ms")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let frame_id = val.get("frame_id").and_then(Value::as_u64).unwrap_or(0);
    Ok(DexterChunkResult {
        rows,
        step_status,
        inference_ms,
        frame_id,
    })
}

/// Translate a chunk of 30 Hz Dexter rows `[x, y, left, right, scroll]` into discrete
/// desktop motor events (edge-triggered clicks, hold-and-drag, scroll, or final cursor move).
pub fn extract_motor_events(
    rows: &[[f64; 5]],
    buttons: &mut DexterButtonState,
) -> Vec<DexterMotorEvent> {
    const BTN_THRESHOLD: f64 = 0.5;
    const SCROLL_THRESHOLD: f64 = 0.35;
    const DRAG_MIN_DIST: f64 = 0.025;

    let mut events = Vec::new();
    let mut scroll_acc = 0.0_f64;

    for row in rows {
        let [x, y, left, right, scroll] = *row;
        let left_now = left >= BTN_THRESHOLD;
        let right_now = right >= BTN_THRESHOLD;

        if left_now && !buttons.left_down {
            buttons.drag_start = Some((x, y));
        } else if !left_now
            && buttons.left_down
            && let Some((sx, sy)) = buttons.drag_start.take()
        {
            if (x - sx).hypot(y - sy) >= DRAG_MIN_DIST {
                events.push(DexterMotorEvent::Drag {
                    x1: sx,
                    y1: sy,
                    x2: x,
                    y2: y,
                });
            } else {
                events.push(DexterMotorEvent::LeftClick { x: sx, y: sy });
            }
        }
        buttons.left_down = left_now;

        if right_now && !buttons.right_down {
            events.push(DexterMotorEvent::RightClick { x, y });
        }
        buttons.right_down = right_now;

        if scroll.abs() >= SCROLL_THRESHOLD {
            scroll_acc += scroll;
        }
    }

    // If left button is still held at the end of the chunk, flush either a drag or a click.
    if buttons.left_down
        && let (Some((sx, sy)), Some(last)) = (buttons.drag_start, rows.last())
    {
        let (ex, ey) = (last[0], last[1]);
        if (ex - sx).hypot(ey - sy) >= DRAG_MIN_DIST {
            events.push(DexterMotorEvent::Drag {
                x1: sx,
                y1: sy,
                x2: ex,
                y2: ey,
            });
            buttons.drag_start = Some((ex, ey));
        } else {
            events.push(DexterMotorEvent::LeftClick { x: sx, y: sy });
            buttons.drag_start = None;
        }
    }

    if scroll_acc.abs() >= SCROLL_THRESHOLD {
        let dy = (scroll_acc * 2.0).round() as i64;
        if dy != 0 {
            events.push(DexterMotorEvent::Scroll { dy: dy.clamp(-12, 12) });
        }
    }

    if events.is_empty()
        && let Some(last) = rows.last()
    {
        events.push(DexterMotorEvent::Move {
            x: last[0],
            y: last[1],
        });
    }

    events
}

/// Fast O(1) sampled FNV-1a fingerprint over raw frame bytes (samples up to 512 evenly spaced
/// bytes so it never scans megabytes on every loop step).
pub fn fast_frame_fingerprint(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    h ^= bytes.len() as u64;
    h = h.wrapping_mul(0x100000001b3);
    if bytes.is_empty() {
        return h;
    }
    let step = (bytes.len() / 512).max(1);
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += step;
    }
    h
}

/// Returns true when a click at `(px, py)` falls within the same-spot cooldown (`20px`, `650ms`)
/// of the previous click, preventing Dexter from double-toggling buttons/sections.
pub fn is_duplicate_click(
    last: Option<(i64, i64, Instant)>,
    px: i64,
    py: i64,
    now: Instant,
) -> bool {
    let Some((lx, ly, at)) = last else {
        return false;
    };
    (px - lx).abs() <= 20
        && (py - ly).abs() <= 20
        && now.saturating_duration_since(at) < Duration::from_millis(650)
}

/// Returns true for single-click instructions (where a visual UI change right after the first
/// click means the action succeeded and we should stop immediately rather than re-clicking).
pub fn is_single_click_instruction(instruction: &str) -> bool {
    let lower = instruction.to_ascii_lowercase();
    for multi in ["double", "drag", "scroll", "swipe", " then ", " and ", "hold"] {
        if lower.contains(multi) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_ws_urls_and_parses_host_port() {
        assert_eq!(
            normalize_ws_url("http://127.0.0.1:8765"),
            "ws://127.0.0.1:8765/ws"
        );
        assert_eq!(
            normalize_ws_url("ws://127.0.0.1:8765/ws"),
            "ws://127.0.0.1:8765/ws"
        );
        assert_eq!(
            normalize_ws_url("127.0.0.1:9000"),
            "ws://127.0.0.1:9000/ws"
        );
        assert_eq!(
            parse_host_port("ws://127.0.0.1:8765/ws"),
            Some(("127.0.0.1".to_string(), 8765))
        );
    }

    #[test]
    fn parses_chunk_response_and_extracts_edge_triggered_clicks() {
        let chunk = parse_chunk_response(&json!({
            "ok": true,
            "frame_id": 4,
            "inference_ms": 158.4,
            "step_status": "complete",
            "rows": [
                [0.40, 0.25, 0.02, 0.0, 0.0],
                [0.69, 0.14, 0.94, 0.0, 0.0],
                [0.69, 0.14, 0.91, 0.0, 0.0],
                [0.69, 0.14, 0.05, 0.0, 0.0]
            ]
        }))
        .unwrap();
        assert_eq!(chunk.step_status, "complete");
        assert_eq!(chunk.rows.len(), 4);

        let mut btns = DexterButtonState::default();
        let events = extract_motor_events(&chunk.rows, &mut btns);
        assert_eq!(
            events,
            vec![DexterMotorEvent::LeftClick { x: 0.69, y: 0.14 }]
        );
        assert!(!btns.left_down);

        // Move-only chunk emits final position.
        let move_events = extract_motor_events(
            &[
                [0.20, 0.20, 0.0, 0.0, 0.0],
                [0.55, 0.30, 0.0, 0.0, 0.0],
            ],
            &mut btns,
        );
        assert_eq!(
            move_events,
            vec![DexterMotorEvent::Move { x: 0.55, y: 0.30 }]
        );
    }

    #[test]
    fn status_reports_default_model_and_url() {
        let st = status();
        assert_eq!(st.model, "SteelmanLabs/Dexter-1-0.8B");
        assert!(st.server_url.starts_with("ws://"));
    }

    #[test]
    fn click_cooldown_and_single_click_detection_work() {
        let t0 = Instant::now();
        assert!(!is_duplicate_click(None, 100, 200, t0));
        assert!(is_duplicate_click(
            Some((100, 200, t0)),
            112,
            195,
            t0 + Duration::from_millis(300)
        ));
        assert!(!is_duplicate_click(
            Some((100, 200, t0)),
            112,
            195,
            t0 + Duration::from_millis(700)
        ));
        assert!(!is_duplicate_click(
            Some((100, 200, t0)),
            150,
            200,
            t0 + Duration::from_millis(100)
        ));

        assert!(is_single_click_instruction("Click ADE Studio in the left sidebar"));
        assert!(!is_single_click_instruction("Double click the folder icon"));
        assert!(!is_single_click_instruction("Scroll down and click Submit"));
        assert_ne!(
            fast_frame_fingerprint(b"frame-before-click"),
            fast_frame_fingerprint(b"frame-after-click!")
        );

        let mut drag_btns = DexterButtonState::default();
        let drag_events = extract_motor_events(
            &[
                [0.20, 0.30, 0.95, 0.0, 0.0],
                [0.45, 0.30, 0.95, 0.0, 0.0],
                [0.60, 0.30, 0.05, 0.0, 0.0],
            ],
            &mut drag_btns,
        );
        assert_eq!(
            drag_events,
            vec![DexterMotorEvent::Drag {
                x1: 0.20,
                y1: 0.30,
                x2: 0.60,
                y2: 0.30,
            }]
        );
    }
}
