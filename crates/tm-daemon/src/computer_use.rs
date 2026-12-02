//! Opt-in Local Computer Use MCP extension (`computer_screen` and `computer_act`).
//!
//! Lets authorized agents (`master` / `worker`, never `reviewer` / `verifier`) see the
//! desktop screen and control the real cursor, keyboard, clipboard, and windows when
//! explicitly enabled via Settings (`computer_use: true`) or `TASKMASTER_COMPUTER_USE=1`.
//!
//! Automatically detects available Linux X11 (`xdotool`, `scrot`, `import`, `wmctrl`, `xclip`),
//! Linux Wayland (`ydotool`, `wtype`, `grim`, `wl-copy`/`wl-paste`), or macOS
//! (`screencapture`, `osascript`) backends without hardcoding one desktop stack.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, bail};
use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::live::Live;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

static LAST_CAPTURE: OnceLock<Mutex<Option<(String, String)>>> = OnceLock::new();

pub fn last_capture() -> Option<(String, String)> {
    LAST_CAPTURE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap()
        .clone()
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputerCapabilities {
    pub enabled: bool,
    pub display: Option<String>,
    pub wayland: Option<String>,
    pub wayland_remote_connected: bool,
    pub screenshot_backend: Option<String>,
    pub pointer_backend: Option<String>,
    pub keyboard_backend: Option<String>,
    pub window_backend: Option<String>,
    pub clipboard_backend: Option<String>,
    pub install_hint: Option<String>,
}

fn has_bin(name: &str) -> bool {
    tm_harness::sandbox::resolve_binary(name).is_ok()
}

/// Probe which desktop screenshot, pointer, keyboard, window, and clipboard backends are
/// installed on this machine.
pub fn detect_capabilities(enabled: bool) -> ComputerCapabilities {
    let display = std::env::var("DISPLAY").ok().filter(|s| !s.trim().is_empty());
    let wayland = std::env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.trim().is_empty());

    let screenshot_backend = if cfg!(target_os = "macos") && has_bin("screencapture") {
        Some("screencapture".into())
    } else if wayland.is_some() && has_bin("grim") {
        Some("grim".into())
    } else if wayland.is_some() && has_bin("python3") && has_bin("gdbus") {
        Some("xdg-desktop-portal".into())
    } else if has_bin("gnome-screenshot") {
        Some("gnome-screenshot".into())
    } else if has_bin("scrot") {
        Some("scrot".into())
    } else if has_bin("import") {
        Some("import".into())
    } else {
        None
    };

    let wayland_portal_ready = wayland.is_some() && has_bin("python3") && has_bin("gdbus");
    let wayland_remote_connected = wayland_portal_ready && crate::wayland_input::is_connected();

    let pointer_backend = if wayland_portal_ready {
        Some("wayland-portal".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else if has_bin("ydotool") {
        Some("ydotool".into())
    } else if cfg!(target_os = "macos") && has_bin("cliclick") {
        Some("cliclick".into())
    } else {
        None
    };

    let keyboard_backend = if wayland_portal_ready {
        Some("wayland-portal".into())
    } else if wayland.is_some() && has_bin("wtype") {
        Some("wtype".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else if has_bin("ydotool") {
        Some("ydotool".into())
    } else if cfg!(target_os = "macos") && has_bin("osascript") {
        Some("osascript".into())
    } else {
        None
    };

    let window_backend = if has_bin("wmctrl") {
        Some("wmctrl".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else if cfg!(target_os = "macos") && has_bin("osascript") {
        Some("osascript".into())
    } else {
        None
    };

    let clipboard_backend = if wayland.is_some() && has_bin("wl-copy") && has_bin("wl-paste") {
        Some("wl-clipboard".into())
    } else if has_bin("xclip") {
        Some("xclip".into())
    } else if has_bin("xsel") {
        Some("xsel".into())
    } else if cfg!(target_os = "macos") && has_bin("pbcopy") {
        Some("pbcopy".into())
    } else {
        None
    };

    let install_hint = if screenshot_backend.is_none() || pointer_backend.is_none() {
        if cfg!(target_os = "macos") {
            Some("brew install cliclick".into())
        } else if wayland.is_some() && display.is_none() {
            Some("sudo apt install grim ydotool wtype wl-clipboard".into())
        } else {
            Some("sudo apt install xdotool scrot wmctrl xclip".into())
        }
    } else {
        None
    };

    ComputerCapabilities {
        enabled,
        display,
        wayland,
        wayland_remote_connected,
        screenshot_backend,
        pointer_backend,
        keyboard_backend,
        window_backend,
        clipboard_backend,
        install_hint,
    }
}

pub fn computer_use_env_enabled() -> bool {
    std::env::var("TASKMASTER_COMPUTER_USE")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

const MAX_ACTS_PER_SESSION: usize = 24;
const MAX_SCREENS_PER_SESSION: usize = 12;

struct LastAction {
    action: String,
    x: Option<i64>,
    y: Option<i64>,
    text: Option<String>,
}

#[derive(Default)]
struct ActionGuard {
    acts: usize,
    screens: usize,
    consecutive_screens: usize,
    last_action: Option<LastAction>,
    repeat_count: usize,
}

/// Daemon MCP extension exposing `computer_screen` and `computer_act`.
pub struct ComputerTools {
    enabled: bool,
    live: Arc<Live>,
    guard: Mutex<ActionGuard>,
}

impl ComputerTools {
    pub fn new(enabled: bool, live: Arc<Live>) -> Arc<Self> {
        Arc::new(Self {
            enabled: enabled || computer_use_env_enabled(),
            live,
            guard: Mutex::new(ActionGuard::default()),
        })
    }

    fn audit(&self, grant: &Grant, action: &str, detail: Value) {
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "computer_use",
            json!({ "action": action, "detail": detail }),
        );
    }

    async fn handle_screen(&self, grant: &Grant, args: &Value) -> Value {
        {
            let mut g = self.guard.lock().unwrap();
            g.screens += 1;
            g.consecutive_screens += 1;
            if g.screens > MAX_SCREENS_PER_SESSION {
                return mcp_err(
                    "CIRCUIT_BREAKER: Screenshot limit reached for this session. STOP taking screenshots and either report your findings or call `request_human_intervention`.",
                );
            }
            if g.consecutive_screens >= 3 {
                return mcp_err(
                    "CIRCUIT_BREAKER: You took 3 screenshots in a row with no action in between. STOP looping — either perform a concrete action, call `request_human_intervention`, or give your final answer now.",
                );
            }
        }
        let region = args.get("region").and_then(|r| {
            let x = r.get("x").and_then(Value::as_i64)?;
            let y = r.get("y").and_then(Value::as_i64)?;
            let w = r.get("width").and_then(Value::as_i64)?;
            let h = r.get("height").and_then(Value::as_i64)?;
            (w > 40 && h > 40).then_some((x, y, w, h))
        });
        let caps = detect_capabilities(self.enabled);
        let Some(backend) = caps.screenshot_backend.clone() else {
            let hint = caps.install_hint.unwrap_or_else(|| "install scrot or grim".into());
            return mcp_err(&format!("No screenshot tool installed. Install with: {hint}"));
        };
        self.audit(grant, "screenshot", json!({ "backend": backend, "region": region }));
        let res = tokio::task::spawn_blocking(move || capture_screen_for_agent(&backend, region)).await;
        match res {
            Ok(Ok((b64, cursor))) => json!({
                "content": [
                    { "type": "image", "data": b64, "mimeType": "image/png" },
                    { "type": "text", "text": cursor }
                ],
                "isError": false
            }),
            Ok(Err(err)) => mcp_err(&format!("computer_screen failed: {err:#}")),
            Err(err) => mcp_err(&format!("computer_screen panicked: {err}")),
        }
    }

    async fn handle_act(&self, grant: &Grant, args: &Value) -> Value {
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`action` is required");
        };
        {
            let mut g = self.guard.lock().unwrap();
            g.consecutive_screens = 0;
            g.acts += 1;
            if g.acts > MAX_ACTS_PER_SESSION {
                return mcp_err(
                    "CIRCUIT_BREAKER: Action budget reached for this session. STOP calling `computer_act` and immediately report what you accomplished or call `request_human_intervention` if blocked.",
                );
            }
            let x = args.get("x").and_then(Value::as_i64);
            let y = args.get("y").and_then(Value::as_i64);
            let text_or_key = args
                .get("key")
                .or_else(|| args.get("text"))
                .or_else(|| args.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let repeated = if let Some(ref prev) = g.last_action {
                prev.action == action
                    && prev.text == text_or_key
                    && match (x, y, prev.x, prev.y) {
                        (Some(ax), Some(ay), Some(bx), Some(by)) => (ax - bx).abs() <= 14 && (ay - by).abs() <= 14,
                        (None, None, None, None) => true,
                        _ => false,
                    }
            } else {
                false
            };
            if repeated {
                g.repeat_count += 1;
                if g.repeat_count >= 2 {
                    return mcp_err(
                        "CIRCUIT_BREAKER: Repeated identical action with no progress. STOP clicking the same spot — try a keyboard shortcut / `open_url`, call `request_human_intervention` if a login/UI blocks you, or finish and report to the user.",
                    );
                }
            } else {
                g.repeat_count = 0;
                g.last_action = Some(LastAction { action: action.to_string(), x, y, text: text_or_key });
            }
        }
        self.audit(grant, action, args.clone());
        let args_owned = args.clone();
        let action_owned = action.to_string();
        let res = tokio::task::spawn_blocking(move || run_computer_action(&action_owned, &args_owned)).await;
        match res {
            Ok(Ok(msg)) => mcp_ok(&msg),
            Ok(Err(err)) => mcp_err(&format!("computer_act({action}) failed: {err:#}")),
            Err(err) => mcp_err(&format!("computer_act({action}) panicked: {err}")),
        }
    }
}

/// Capture the current desktop screen as `(base64_png, cursor_info)` using the first
/// detected screenshot backend.
pub fn capture_screen_now() -> anyhow::Result<(String, String)> {
    let caps = detect_capabilities(true);
    let Some(backend) = caps.screenshot_backend else {
        let hint = caps.install_hint.unwrap_or_else(|| "install scrot or grim".into());
        bail!("No screenshot tool installed. Install with: {hint}");
    };
    capture_screen(&backend)
}

/// Execute one validated [`computer_act`] action directly (used by both MCP and HTTP API).
pub fn execute_action(action: &str, args: &Value) -> anyhow::Result<String> {
    run_computer_action(action, args)
}

fn capture_screen_portal() -> anyhow::Result<Vec<u8>> {
    const SCRIPT: &str = r#"
import dbus, os, sys, urllib.parse
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
portal = bus.get_object('org.freedesktop.portal.Desktop', '/org/freedesktop/portal/desktop')
iface = dbus.Interface(portal, 'org.freedesktop.portal.Screenshot')

loop = GLib.MainLoop()
holder = {}
def on_resp(response, results):
    holder['code'] = int(response)
    holder['uri'] = str(results.get('uri', ''))
    loop.quit()

req_path = iface.Screenshot('', {'interactive': dbus.Boolean(False), 'modal': dbus.Boolean(False)})
bus.add_signal_receiver(on_resp, signal_name='Response', dbus_interface='org.freedesktop.portal.Request', path=req_path)
GLib.timeout_add_seconds(6, loop.quit)
loop.run()

if holder.get('code') != 0 or not holder.get('uri'):
    sys.stderr.write(f"portal screenshot failed: {holder}\n")
    sys.exit(1)

path = urllib.parse.unquote(urllib.parse.urlparse(holder['uri']).path)
sys.stdout.write(path)
"#;
    let out = Command::new("python3")
        .args(["-c", SCRIPT])
        .stdin(Stdio::null())
        .output()
        .context("could not run python3 for xdg-desktop-portal screenshot")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("xdg-desktop-portal screenshot failed: {stderr}");
    }
    let file_path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let bytes = std::fs::read(&file_path)
        .with_context(|| format!("could not read portal screenshot `{}`", file_path.display()))?;
    let _ = std::fs::remove_file(&file_path);
    Ok(bytes)
}

fn annotate_grid_png(raw_png: &[u8], region: Option<(i64, i64, i64, i64)>) -> Option<Vec<u8>> {
    const SCRIPT: &str = r#"
import cairo, io, json, sys

raw = sys.stdin.buffer.read()
region = json.loads(sys.argv[1]) if len(sys.argv) > 1 and sys.argv[1] else None

src = cairo.ImageSurface.create_from_png(io.BytesIO(raw))
sw, sh = src.get_width(), src.get_height()

if region:
    rx, ry, rw, rh = [int(v) for v in region]
    rx = max(0, min(sw - 40, rx))
    ry = max(0, min(sh - 40, ry))
    rw = max(40, min(sw - rx, rw))
    rh = max(40, min(sh - ry, rh))
    scale = 2.0 if rw <= 800 and rh <= 600 else 1.0
    out_w, out_h = int(rw * scale), int(rh * scale)
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, out_w, out_h)
    cr = cairo.Context(surf)
    cr.scale(scale, scale)
    cr.set_source_surface(src, -rx, -ry)
    cr.paint()
    step = 50
    ox, oy, span_w, span_h = rx, ry, rw, rh
else:
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, sw, sh)
    cr = cairo.Context(surf)
    cr.set_source_surface(src, 0, 0)
    cr.paint()
    scale = 1.0
    step = 200
    ox, oy, span_w, span_h = 0, 0, sw, sh

# Reset transform to draw crisp 1px coordinate grid in global screen pixel units
cr.identity_matrix()
cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
cr.set_font_size(12.0)

def draw_tag(tx, ty, text):
    ext = cr.text_extents(text)
    pad = 3
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.72)
    cr.rectangle(tx - 1, ty - ext.height - pad, ext.width + pad * 2, ext.height + pad * 2)
    cr.fill()
    cr.set_source_rgba(0.35, 0.92, 1.0, 0.96)
    cr.move_to(tx + pad - 1, ty)
    cr.show_text(text)

start_x = ((ox // step) + 1) * step
for gx in range(start_x, ox + span_w, step):
    lx = (gx - ox) * scale
    cr.set_source_rgba(0.25, 0.85, 1.0, 0.24)
    cr.set_line_width(1.0)
    cr.move_to(lx + 0.5, 0)
    cr.line_to(lx + 0.5, span_h * scale)
    cr.stroke()
    draw_tag(lx + 3, 16, str(gx))

start_y = ((oy // step) + 1) * step
for gy in range(start_y, oy + span_h, step):
    ly = (gy - oy) * scale
    cr.set_source_rgba(0.25, 0.85, 1.0, 0.24)
    cr.set_line_width(1.0)
    cr.move_to(0, ly + 0.5)
    cr.line_to(span_w * scale, ly + 0.5)
    cr.stroke()
    draw_tag(4, ly - 4 if ly > 20 else ly + 14, str(gy))

# Intersection coordinate labels every 2 steps for instant visual reading
label_step = step * 2
for gx in range(((ox // label_step) + 1) * label_step, ox + span_w, label_step):
    for gy in range(((oy // label_step) + 1) * label_step, oy + span_h, label_step):
        lx = (gx - ox) * scale
        ly = (gy - oy) * scale
        draw_tag(lx + 4, ly - 4, f"{gx},{gy}")

buf = io.BytesIO()
surf.write_to_png(buf)
sys.stdout.buffer.write(buf.getvalue())
"#;
    let region_arg = region
        .map(|(x, y, w, h)| json!([x, y, w, h]).to_string())
        .unwrap_or_default();
    let mut child = Command::new("python3")
        .args(["-c", SCRIPT, &region_arg])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write as _;
        let _ = stdin.write_all(raw_png);
    }
    let out = child.wait_with_output().ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn capture_screen_bytes(backend: &str) -> anyhow::Result<Vec<u8>> {
    if backend == "xdg-desktop-portal" {
        match capture_screen_portal() {
            Ok(b) => Ok(b),
            Err(portal_err) => {
                if has_bin("scrot") {
                    return capture_screen_bytes("scrot");
                }
                Err(portal_err)
            }
        }
    } else {
        let path: PathBuf = std::env::temp_dir().join(format!(
            "tm-screen-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        let path_str = path.display().to_string();
        let status = match backend {
            "screencapture" => Command::new("screencapture").args(["-x", &path_str]).status(),
            "grim" => Command::new("grim").arg(&path_str).status(),
            "scrot" => Command::new("scrot").args(["-o", &path_str]).status(),
            "gnome-screenshot" => Command::new("gnome-screenshot").args(["-f", &path_str]).status(),
            "import" => Command::new("import").args(["-window", "root", &path_str]).status(),
            other => bail!("unsupported screenshot backend `{other}`"),
        }
        .with_context(|| format!("could not run `{backend}`"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&path);
            bail!("`{backend}` exited with {status}");
        }
        let bytes = std::fs::read(&path).context("could not read captured screenshot")?;
        let _ = std::fs::remove_file(&path);
        Ok(bytes)
    }
}

fn capture_screen(backend: &str) -> anyhow::Result<(String, String)> {
    let bytes = capture_screen_bytes(backend)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let dims = png_dimensions(&bytes)
        .map(|(w, h)| {
            crate::wayland_input::record_screen_dims(w, h);
            format!("screen: {w}x{h} ")
        })
        .unwrap_or_default();
    let cursor = get_cursor_pos().unwrap_or_else(|_| "cursor: unknown".into());
    let info = format!("Captured screen via {backend} ({dims}{} bytes). {cursor}", bytes.len());
    *LAST_CAPTURE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some((b64.clone(), info.clone()));
    Ok((b64, info))
}

/// Capture desktop screen for an agent: caches clean image for the UI, and returns a
/// pixel-coordinate gridded image (or zoomed `region`) so the model clicks buttons accurately.
fn capture_screen_for_agent(
    backend: &str,
    region: Option<(i64, i64, i64, i64)>,
) -> anyhow::Result<(String, String)> {
    let raw_bytes = capture_screen_bytes(backend)?;
    let clean_b64 = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);
    let dims = png_dimensions(&raw_bytes)
        .map(|(w, h)| {
            crate::wayland_input::record_screen_dims(w, h);
            format!("screen: {w}x{h} ")
        })
        .unwrap_or_default();
    let cursor = get_cursor_pos().unwrap_or_else(|_| "cursor: unknown".into());
    let clean_info = format!("Captured screen via {backend} ({dims}{} bytes). {cursor}", raw_bytes.len());
    *LAST_CAPTURE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some((clean_b64, clean_info.clone()));

    let annotated = annotate_grid_png(&raw_bytes, region).unwrap_or(raw_bytes);
    let agent_b64 = base64::engine::general_purpose::STANDARD.encode(&annotated);
    let grid_note = if let Some((x, y, w, h)) = region {
        format!("Zoomed region ({x},{y} {w}x{h}) with 50px global-pixel coordinate grid.")
    } else {
        "Overlaid with 200px pixel coordinate grid (x,y labels match exact computer_act click coordinates). Click the CENTER of the actual button/control, not static heading text.".into()
    };
    Ok((agent_b64, format!("{clean_info} {grid_note}")))
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

fn current_mouse_xy() -> Option<(i64, i64)> {
    let out = Command::new("xdotool").args(["getmouselocation", "--shell"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut x = None;
    let mut y = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("X=") {
            x = v.trim().parse::<i64>().ok();
        } else if let Some(v) = line.strip_prefix("Y=") {
            y = v.trim().parse::<i64>().ok();
        }
    }
    Some((x?, y?))
}

/// Glide the X11 cursor smoothly in small steps so the user can visibly follow cursor movement.
fn smooth_move_xdotool(target_x: i64, target_y: i64) -> anyhow::Result<()> {
    if let Some((start_x, start_y)) = current_mouse_xy() {
        let dx = target_x - start_x;
        let dy = target_y - start_y;
        if dx.abs() + dy.abs() > 24 {
            const STEPS: i64 = 6;
            for step in 1..STEPS {
                let ix = start_x + (dx * step) / STEPS;
                let iy = start_y + (dy * step) / STEPS;
                let _ = run_cmd_checked("xdotool", &["mousemove".into(), "--sync".into(), ix.to_string(), iy.to_string()]);
                std::thread::sleep(std::time::Duration::from_millis(22));
            }
        }
    }
    run_cmd_checked("xdotool", &["mousemove".into(), "--sync".into(), target_x.to_string(), target_y.to_string()])?;
    Ok(())
}

fn get_cursor_pos() -> anyhow::Result<String> {
    if has_bin("xdotool") {
        let out = Command::new("xdotool").args(["getmouselocation"]).output()?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
    }
    bail!("cursor position unavailable (install xdotool)")
}

fn run_cmd_checked(program: &str, args: &[String]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("could not run `{program}`"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        bail!("{}", if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

fn mouse_button_code(button: &str) -> &'static str {
    match button.to_ascii_lowercase().as_str() {
        "right" => "3",
        "middle" => "2",
        _ => "1",
    }
}

fn validate_coords(x: i64, y: i64) -> anyhow::Result<()> {
    if !(0..=16384).contains(&x) || !(0..=16384).contains(&y) {
        bail!("coordinates ({x}, {y}) out of valid screen range 0..=16384");
    }
    Ok(())
}

fn validate_key_chord(key: &str) -> anyhow::Result<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        bail!("key chord must be 1..=64 characters");
    }
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '_' | '-')) {
        bail!("invalid key chord `{trimmed}`");
    }
    Ok(trimmed)
}

fn validate_open_url(url: &str) -> anyhow::Result<&str> {
    let trimmed = url.trim();
    if (!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
        || trimmed.len() > 2048
        || trimmed.chars().any(char::is_whitespace)
    {
        bail!("`url` must be a valid http(s):// URL without whitespace");
    }
    Ok(trimmed)
}

fn run_computer_action(action: &str, args: &Value) -> anyhow::Result<String> {
    if action == "wait" {
        let secs = args
            .get("seconds")
            .and_then(Value::as_f64)
            .unwrap_or(2.0)
            .clamp(0.2, 8.0);
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        return Ok(format!("waited {secs:.1}s"));
    }
    if matches!(action, "move" | "click" | "drag" | "scroll")
        && let (Some(x), Some(y)) = (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64))
    {
        crate::desktop_overlay::show_cursor(x, y, action == "click");
    }
    // On Wayland, route pointer & keyboard actions through the native RemoteDesktop portal
    // instead of XWayland-only xdotool (which misaligns coordinates and clicks wrong tabs).
    if crate::wayland_input::is_wayland()
        && matches!(action, "move" | "click" | "drag" | "scroll" | "type" | "press")
    {
        if let Some(x) = args.get("x").and_then(Value::as_i64)
            && let Some(y) = args.get("y").and_then(Value::as_i64)
        {
            validate_coords(x, y)?;
        }
        if let Some(tx) = args.get("to_x").and_then(Value::as_i64)
            && let Some(ty) = args.get("to_y").and_then(Value::as_i64)
        {
            validate_coords(tx, ty)?;
        }
        if action == "press" {
            let raw_key = args.get("key").and_then(Value::as_str).context("`key` is required")?;
            validate_key_chord(raw_key)?;
        }
        return crate::wayland_input::execute(action, args);
    }
    match action {
        "cursor_pos" => get_cursor_pos(),
        "move" => {
            let x = args.get("x").and_then(Value::as_i64).context("`x` is required")?;
            let y = args.get("y").and_then(Value::as_i64).context("`y` is required")?;
            validate_coords(x, y)?;
            if has_bin("xdotool") {
                smooth_move_xdotool(x, y)?;
                return Ok(format!("moved cursor to ({x}, {y})"));
            }
            if has_bin("ydotool") {
                run_cmd_checked("ydotool", &["mousemove".into(), "-a".into(), x.to_string(), y.to_string()])?;
                return Ok(format!("moved cursor to ({x}, {y})"));
            }
            bail!("no pointer tool installed (install xdotool or ydotool)")
        }
        "click" => {
            let x = args.get("x").and_then(Value::as_i64);
            let y = args.get("y").and_then(Value::as_i64);
            if let (Some(cx), Some(cy)) = (x, y) {
                validate_coords(cx, cy)?;
            }
            let button = args.get("button").and_then(Value::as_str).unwrap_or("left");
            let clicks = args.get("clicks").and_then(Value::as_u64).unwrap_or(1).clamp(1, 3);
            if has_bin("xdotool") {
                if let (Some(cx), Some(cy)) = (x, y) {
                    smooth_move_xdotool(cx, cy)?;
                }
                let cmd = vec![
                    "click".into(),
                    "--repeat".into(),
                    clicks.to_string(),
                    mouse_button_code(button).into(),
                ];
                run_cmd_checked("xdotool", &cmd)?;
                return Ok(format!("clicked {button} x{clicks}"));
            }
            if has_bin("ydotool") {
                if let (Some(x), Some(y)) = (x, y) {
                    run_cmd_checked("ydotool", &["mousemove".into(), "-a".into(), x.to_string(), y.to_string()])?;
                }
                let code = match button {
                    "right" => "0xC1",
                    "middle" => "0xC2",
                    _ => "0xC0",
                };
                for _ in 0..clicks {
                    run_cmd_checked("ydotool", &["click".into(), code.into()])?;
                }
                return Ok(format!("clicked {button} x{clicks}"));
            }
            bail!("no pointer tool installed (install xdotool or ydotool)")
        }
        "drag" => {
            let x = args.get("x").and_then(Value::as_i64).context("`x` is required")?;
            let y = args.get("y").and_then(Value::as_i64).context("`y` is required")?;
            let to_x = args.get("to_x").and_then(Value::as_i64).context("`to_x` is required")?;
            let to_y = args.get("to_y").and_then(Value::as_i64).context("`to_y` is required")?;
            validate_coords(x, y)?;
            validate_coords(to_x, to_y)?;
            if has_bin("xdotool") {
                run_cmd_checked(
                    "xdotool",
                    &[
                        "mousemove".into(),
                        "--sync".into(),
                        x.to_string(),
                        y.to_string(),
                        "mousedown".into(),
                        "1".into(),
                        "mousemove".into(),
                        "--sync".into(),
                        to_x.to_string(),
                        to_y.to_string(),
                        "mouseup".into(),
                        "1".into(),
                    ],
                )?;
                return Ok(format!("dragged ({x},{y}) -> ({to_x},{to_y})"));
            }
            bail!("drag requires xdotool")
        }
        "type" => {
            let text = args.get("text").and_then(Value::as_str).context("`text` is required")?;
            if has_bin("xdotool") {
                run_cmd_checked("xdotool", &["type".into(), "--clearmodifiers".into(), "--delay".into(), "12".into(), "--".into(), text.into()])?;
                return Ok(format!("typed {} chars", text.chars().count()));
            }
            if has_bin("wtype") {
                run_cmd_checked("wtype", &["--".into(), text.into()])?;
                return Ok(format!("typed {} chars", text.chars().count()));
            }
            if has_bin("ydotool") {
                run_cmd_checked("ydotool", &["type".into(), "--".into(), text.into()])?;
                return Ok(format!("typed {} chars", text.chars().count()));
            }
            bail!("no keyboard tool installed (install xdotool, wtype, or ydotool)")
        }
        "press" => {
            let raw_key = args.get("key").and_then(Value::as_str).context("`key` is required (e.g. Return, Escape, ctrl+s)")?;
            let key = validate_key_chord(raw_key)?;
            if has_bin("xdotool") {
                run_cmd_checked("xdotool", &["key".into(), "--clearmodifiers".into(), key.into()])?;
                return Ok(format!("pressed {key}"));
            }
            bail!("press requires xdotool")
        }
        "scroll" => {
            let dy = args.get("delta_y").and_then(Value::as_i64).unwrap_or(3);
            let steps = dy.unsigned_abs().clamp(1, 20);
            let btn = if dy >= 0 { "5" } else { "4" };
            if has_bin("xdotool") {
                let mut cmd = Vec::new();
                if let (Some(x), Some(y)) = (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64)) {
                    cmd.extend(["mousemove".into(), "--sync".into(), x.to_string(), y.to_string()]);
                }
                cmd.extend(["click".into(), "--repeat".into(), steps.to_string(), btn.into()]);
                run_cmd_checked("xdotool", &cmd)?;
                return Ok(format!("scrolled {}", if dy >= 0 { "down" } else { "up" }));
            }
            bail!("scroll requires xdotool")
        }
        "windows" => {
            if has_bin("wmctrl") {
                return run_cmd_checked("wmctrl", &["-l".into()]);
            }
            if has_bin("xdotool") {
                return run_cmd_checked("xdotool", &["search".into(), "--onlyvisible".into(), "--name".into(), ".".into()]);
            }
            bail!("window listing requires wmctrl or xdotool")
        }
        "focus_window" => {
            let title = args.get("title").and_then(Value::as_str).context("`title` is required")?;
            if has_bin("wmctrl") {
                run_cmd_checked("wmctrl", &["-a".into(), title.into()])?;
                return Ok(format!("focused window matching `{title}`"));
            }
            if has_bin("xdotool") {
                run_cmd_checked("xdotool", &["search".into(), "--name".into(), title.into(), "windowactivate".into()])?;
                return Ok(format!("focused window matching `{title}`"));
            }
            bail!("focus_window requires wmctrl or xdotool")
        }
        "open_app" => {
            let app = args.get("app").and_then(Value::as_str).map(str::trim).context("`app` is required")?;
            if !app.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) || app.is_empty() {
                bail!("invalid app name `{app}`");
            }
            let bin = tm_harness::sandbox::resolve_binary(app)
                .with_context(|| format!("application `{app}` is not installed on PATH"))?;
            Command::new(bin)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed to launch `{app}`"))?;
            Ok(format!("launched `{app}`"))
        }
        "open_url" => {
            let raw_url = args.get("url").and_then(Value::as_str).context("`url` is required")?;
            let url = validate_open_url(raw_url)?;
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else if has_bin("xdg-open") {
                "xdg-open"
            } else if has_bin("google-chrome") {
                "google-chrome"
            } else if has_bin("chromium") {
                "chromium"
            } else {
                bail!("no URL opener found (install xdg-open or google-chrome)");
            };
            Command::new(opener)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed to open `{url}` with `{opener}`"))?;
            Ok(format!("opened {url} via {opener}"))
        }
        "clipboard_read" => {
            if has_bin("wl-paste") {
                return run_cmd_checked("wl-paste", &["--no-newline".into()]);
            }
            if has_bin("xclip") {
                return run_cmd_checked("xclip", &["-o".into(), "-selection".into(), "clipboard".into()]);
            }
            if has_bin("xsel") {
                return run_cmd_checked("xsel", &["--clipboard".into(), "--output".into()]);
            }
            bail!("clipboard_read requires wl-paste, xclip, or xsel")
        }
        "clipboard_write" => {
            let text = args.get("text").and_then(Value::as_str).context("`text` is required")?;
            let (prog, prog_args): (&str, &[&str]) = if has_bin("wl-copy") {
                ("wl-copy", &[])
            } else if has_bin("xclip") {
                ("xclip", &["-i", "-selection", "clipboard"])
            } else if has_bin("xsel") {
                ("xsel", &["--clipboard", "--input"])
            } else {
                bail!("clipboard_write requires wl-copy, xclip, or xsel");
            };
            let mut child = Command::new(prog)
                .args(prog_args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write as _;
                let _ = stdin.write_all(text.as_bytes());
            }
            let status = child.wait()?;
            if !status.success() {
                bail!("`{prog}` exited with {status}");
            }
            Ok(format!("copied {} chars to clipboard", text.chars().count()))
        }
        other => bail!("unknown computer_act action `{other}`"),
    }
}

#[async_trait::async_trait]
impl Extension for ComputerTools {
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
                "name": "computer_screen",
                "description": "Capture a screenshot of the local desktop overlaid with an exact (x,y) pixel coordinate grid so you can read the exact center of clickable buttons. Optionally pass `region` to zoom into a tight area with a 50px grid.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "region": {
                            "type": "object",
                            "description": "Optional zoom crop in global screen pixels",
                            "required": ["x", "y", "width", "height"],
                            "properties": {
                                "x": { "type": "integer" },
                                "y": { "type": "integer" },
                                "width": { "type": "integer" },
                                "height": { "type": "integer" }
                            }
                        }
                    }
                }
            }),
            json!({
                "name": "computer_act",
                "description": "Control the local computer: move/click/drag the cursor, type text, press keys/hotkeys, scroll, list or focus windows (e.g. Cursor, VS Code), launch apps, or read/write the clipboard.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["move", "click", "drag", "type", "press", "scroll", "wait", "windows", "focus_window", "open_app", "open_url", "cursor_pos", "clipboard_read", "clipboard_write"]
                        },
                        "seconds": { "type": "number", "description": "Seconds to wait for action=wait (0.2 to 8, default 2)" },
                        "x": { "type": "integer", "description": "Screen X coordinate" },
                        "y": { "type": "integer", "description": "Screen Y coordinate" },
                        "to_x": { "type": "integer", "description": "Drag destination X" },
                        "to_y": { "type": "integer", "description": "Drag destination Y" },
                        "button": { "type": "string", "enum": ["left", "right", "middle"] },
                        "clicks": { "type": "integer", "minimum": 1, "maximum": 3 },
                        "text": { "type": "string", "description": "Text to type or copy to clipboard" },
                        "key": { "type": "string", "description": "Key or hotkey chord, e.g. Return, Escape, ctrl+s, alt+Tab" },
                        "delta_y": { "type": "integer", "description": "Scroll amount (positive down, negative up)" },
                        "title": { "type": "string", "description": "Window title substring for focus_window" },
                        "app": { "type": "string", "description": "Executable name for open_app, e.g. cursor, code, firefox" },
                        "url": { "type": "string", "description": "HTTP(S) URL to open in the browser for open_url" }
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
        match tm_dictionary::strip_dict_prefix(name) {
            "computer_screen" => Some(self.handle_screen(grant, args).await),
            "computer_act" => Some(self.handle_act(grant, args).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileStore;

    #[test]
    fn computer_tools_stay_off_until_enabled_and_hide_from_verifiers() {
        let dir = std::env::temp_dir().join(format!("tm-comp-{}", std::process::id()));
        let store = Arc::new(FileStore::in_project(&dir));
        let live = Arc::new(Live::new(store));

        let off = ComputerTools::new(false, live.clone());
        let master = Grant { run: "r1".into(), page: "master".into(), unit: String::new() };
        let verifier = Grant { run: "r1".into(), page: "verifier".into(), unit: String::new() };
        if !computer_use_env_enabled() {
            assert!(off.tools(&master).is_empty());
        }

        let on = ComputerTools::new(true, live);
        let names: Vec<String> = on.tools(&master).into_iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
        assert_eq!(names, vec!["computer_screen", "computer_act"]);
        assert!(on.tools(&verifier).is_empty());
    }

    #[test]
    fn validates_coords_keys_and_urls_strictly() {
        assert!(validate_coords(0, 0).is_ok());
        assert!(validate_coords(1920, 1080).is_ok());
        assert!(validate_coords(-1, 10).is_err());
        assert!(validate_coords(99999, 10).is_err());

        assert!(validate_key_chord("ctrl+s").is_ok());
        assert!(validate_key_chord("Return").is_ok());
        assert!(validate_key_chord("").is_err());
        assert!(validate_key_chord("ctrl+c; rm -rf /").is_err());

        assert!(validate_open_url("https://www.youtube.com/results?search_query=rust").is_ok());
        assert!(validate_open_url("file:///etc/passwd").is_err());
        assert!(validate_open_url("javascript:alert(1)").is_err());
        assert!(validate_open_url("https://example.com bad").is_err());
    }
}
