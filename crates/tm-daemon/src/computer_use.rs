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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, bail};
use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::live::Live;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

#[derive(Debug, Clone)]
struct CachedOcrWord {
    text: String,
    norm: String,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    cy: f64,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct ScreenCoordSpace {
    pub image_w: u32,
    pub image_h: u32,
    pub screen_w: u32,
    pub screen_h: u32,
    pub scale: f64,
}

impl Default for ScreenCoordSpace {
    fn default() -> Self {
        Self {
            image_w: 1280,
            image_h: 720,
            screen_w: 1920,
            screen_h: 1080,
            scale: 1.0,
        }
    }
}

/// What was last seen on one computer. Each bot's computer and the person's screen has its own, so
/// one bot never clicks by the coordinates or the text of another's screen.
struct CaptureState {
    shot: Mutex<Option<(String, String)>>,
    raw: Mutex<Option<Vec<u8>>>,
    /// One recently encoded preview shared by viewers polling in the same frame window.
    preview: Mutex<Option<PreviewSlot>>,
    /// The last frame for a viewer: when, what was captured, and what was sent. They change together.
    watched: Mutex<Option<(std::time::Instant, Vec<u8>, ScreenPreview)>>,
    ocr: Mutex<Option<Vec<CachedOcrWord>>>,
    space: Mutex<Option<ScreenCoordSpace>>,
    agent_frame_hash: Mutex<Option<String>>,
    agent_luma_thumb: Mutex<Option<Vec<u8>>>,
    scale: Mutex<Option<(bool, f64)>>,
    dims: Mutex<Option<(u32, u32)>>,
    stale: AtomicBool,
    at_ms: AtomicU64,
}

/// The state of the computer the current work targets. One small record per computer ever used,
/// kept for the life of the daemon; the frames inside are dropped when that computer stops.
fn seen() -> &'static CaptureState {
    seen_on(&crate::virtual_desktop::current_target())
}

fn seen_on(target: &crate::virtual_desktop::ComputerTarget) -> &'static CaptureState {
    static ALL: OnceLock<Mutex<std::collections::HashMap<crate::virtual_desktop::ComputerTarget, &'static CaptureState>>> = OnceLock::new();
    let mut all = ALL.get_or_init(Mutex::default).lock().unwrap();
    if let Some(state) = all.get(target) {
        return state;
    }
    let state: &'static CaptureState = Box::leak(Box::new(CaptureState {
        shot: Mutex::default(),
        raw: Mutex::default(),
        preview: Mutex::default(),
        watched: Mutex::default(),
        ocr: Mutex::default(),
        space: Mutex::default(),
        agent_frame_hash: Mutex::default(),
        agent_luma_thumb: Mutex::default(),
        scale: Mutex::default(),
        dims: Mutex::default(),
        stale: AtomicBool::new(true),
        at_ms: AtomicU64::new(0),
    }));
    all.insert(target.clone(), state);
    state
}

/// The size of the screen last seen on the current computer.
pub(crate) fn screen_dims() -> &'static Mutex<Option<(u32, u32)>> {
    &seen().dims
}

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn last_coord_space() -> ScreenCoordSpace {
    seen().space
        .lock()
        .unwrap()
        .unwrap_or_else(|| {
            let (sw, sh) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
            let in_virt = crate::virtual_desktop::active_virtual_display().is_some();
            let (image_w, image_h) = crate::preview_codec::preview_dimensions(sw, sh);
            ScreenCoordSpace {
                image_w,
                image_h,
                screen_w: sw,
                screen_h: sh,
                scale: detect_session_scale(in_virt),
            }
        })
}

fn record_capture_coord_space(screen_w: u32, screen_h: u32, image_w: u32, image_h: u32) {
    let in_virt = crate::virtual_desktop::active_virtual_display().is_some();
    let space = ScreenCoordSpace {
        image_w: image_w.max(1),
        image_h: image_h.max(1),
        screen_w: screen_w.max(1),
        screen_h: screen_h.max(1),
        scale: detect_session_scale(in_virt),
    };
    *seen().space.lock().unwrap() = Some(space);
}

pub fn reset_capture_session() {
    reset_capture_session_for(&crate::virtual_desktop::current_target());
}

/// Forget everything seen on `target`: it started, stopped or was swapped for another.
pub fn reset_capture_session_for(target: &crate::virtual_desktop::ComputerTarget) {
    let s = seen_on(target);
    s.stale.store(true, Ordering::Relaxed);
    *s.shot.lock().unwrap() = None;
    *s.raw.lock().unwrap() = None;
    *s.preview.lock().unwrap() = None;
    *s.watched.lock().unwrap() = None;
    *s.ocr.lock().unwrap() = None;
    *s.space.lock().unwrap() = None;
    *s.agent_frame_hash.lock().unwrap() = None;
    *s.agent_luma_thumb.lock().unwrap() = None;
    *s.scale.lock().unwrap() = None;
    *s.dims.lock().unwrap() = None;
}

const NOTHING_CHANGED: &str = "\n[You have now done this twice and the screen did not change. Try another way: on a web page use `browser_dom` and then `browser_click` or `browser_fill`; in an app use `click_text`, `ui_tree` or a keyboard shortcut; check with `computer_screen` that the right window is in front or that nothing covers it; or ask the person.]";

fn epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn record_capture_time() {
    seen().at_ms.store(epoch_millis(), Ordering::Relaxed);
}

fn last_capture_age_ms() -> u64 {
    let ts = seen().at_ms.load(Ordering::Relaxed);
    if ts == 0 {
        return u64::MAX;
    }
    epoch_millis().saturating_sub(ts)
}

pub fn mark_capture_stale() {
    seen().stale.store(true, Ordering::Relaxed);
}

fn clear_cached_ocr() {
    *seen().ocr.lock().unwrap() = None;
}

fn set_cached_ocr(words: Vec<CachedOcrWord>) {
    *seen().ocr.lock().unwrap() = Some(words);
}

fn get_cached_ocr() -> Option<Vec<CachedOcrWord>> {
    seen().ocr
        .lock()
        .unwrap()
        .clone()
}

pub fn last_capture() -> Option<(String, String)> {
    seen().shot
        .lock()
        .unwrap()
        .clone()
}

fn last_capture_raw() -> Option<Vec<u8>> {
    seen().raw
        .lock()
        .unwrap()
        .clone()
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputerCapabilities {
    pub enabled: bool,
    /// Computer bots may drive the desktop. On until `computer_use` is explicitly saved false.
    /// Coding runs keep using [`ComputerCapabilities::enabled`].
    pub bot_desktop: bool,
    pub mode: String,
    pub display_scale: f64,
    pub virtual_desktop: crate::virtual_desktop::VirtualDesktopStatus,
    pub display: Option<String>,
    pub wayland: Option<String>,
    pub wayland_remote_connected: bool,
    pub screenshot_backend: Option<String>,
    pub pointer_backend: Option<String>,
    pub keyboard_backend: Option<String>,
    pub window_backend: Option<String>,
    pub clipboard_backend: Option<String>,
    pub install_hint: Option<String>,
    pub chrome_extension_connected: bool,
    pub chrome_extension_paused: bool,
    pub chrome_extension_tabs: usize,
    pub dexter: crate::dexter::DexterStatus,
}

pub(crate) fn parse_xrdb_dpi_scale(out: &str) -> Option<f64> {
    for line in out.lines() {
        let low = line.to_ascii_lowercase();
        if let Some(rest) = low.strip_prefix("xft.dpi:")
            && let Ok(dpi) = rest.trim().parse::<f64>()
            && dpi.is_finite()
            && (48.0..=480.0).contains(&dpi)
        {
            return Some((dpi / 96.0 * 100.0).round() / 100.0);
        }
    }
    None
}

pub(crate) fn parse_xrandr_scale(out: &str) -> Option<f64> {
    // Prefer primary connected output scale/mode check; fallback 1.0 when native.
    for line in out.lines() {
        if !line.contains(" connected") {
            continue;
        }
        // e.g. `eDP-1 connected primary 1920x1080+0+0` or transform/scale annotations
        if let Some(tok) = line.split_whitespace().find(|t| t.contains('x') && t.contains('+')) {
            let dims_part = tok.split('+').next().unwrap_or("");
            if let Some((w_str, _)) = dims_part.split_once('x')
                && let Ok(_w) = w_str.parse::<u32>()
            {
                return Some(1.0);
            }
        }
    }
    None
}

/// Detect and cache the display scale factor per session (`virtual` vs `host`).
pub fn detect_session_scale(in_virtual: bool) -> f64 {
    if in_virtual {
        return 1.0;
    }
    let cache = &seen().scale;
    if let Some((cached_virt, val)) = *cache.lock().unwrap()
        && cached_virt == in_virtual
    {
        return val;
    }
    let mut scale = 1.0_f64;
    if cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("osascript")
            .args([
                "-l",
                "JavaScript",
                "-e",
                "ObjC.import('AppKit'); var s=$.NSScreen.mainScreen; s ? Number(s.backingScaleFactor) : 1;",
            ])
            .output()
            && out.status.success()
            && let Ok(v) = String::from_utf8_lossy(&out.stdout).trim().parse::<f64>()
            && v.is_finite()
            && v > 0.0
        {
            scale = v;
        }
    } else if cfg!(target_os = "windows") {
        if let Ok(out) = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Add-Type -AssemblyName System.Drawing; $g=[System.Drawing.Graphics]::FromHwnd([IntPtr]::Zero); [math]::Round($g.DpiX/96,2)",
            ])
            .output()
            && out.status.success()
            && let Ok(v) = String::from_utf8_lossy(&out.stdout).trim().parse::<f64>()
            && v.is_finite()
            && v > 0.0
        {
            scale = v;
        }
    } else if crate::wayland_input::is_wayland() {
        if let Some(s) = crate::wayland_input::logical_scale_factor() {
            scale = s;
        }
    } else if let Ok(out) = make_cmd("xrdb").arg("-query").output()
        && out.status.success()
        && let Some(s) = parse_xrdb_dpi_scale(&String::from_utf8_lossy(&out.stdout))
    {
        scale = s;
    } else if let Ok(out) = make_cmd("xrandr").arg("--query").output()
        && out.status.success()
        && let Some(s) = parse_xrandr_scale(&String::from_utf8_lossy(&out.stdout))
    {
        scale = s;
    }
    if (scale - 1.0).abs() < 0.01
        && let Ok(raw) = std::env::var("GDK_SCALE").or_else(|_| std::env::var("QT_SCALE_FACTOR"))
        && let Ok(v) = raw.trim().parse::<f64>()
        && v.is_finite()
        && v > 0.0
    {
        scale = v;
    }
    crate::log::note(&format!(
        "computer-use: detected session display_scale={scale:.2}x (virtual={in_virtual})"
    ));
    *cache.lock().unwrap() = Some((in_virtual, scale));
    scale
}

pub(crate) fn has_bin(name: &str) -> bool {
    static BIN_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, bool>>> =
        std::sync::OnceLock::new();
    let cache = BIN_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(&found) = guard.get(name)
    {
        return found;
    }
    let found = tm_harness::sandbox::resolve_binary(name).is_ok();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(name.to_string(), found);
    }
    found
}

fn is_gnome_desktop() -> bool {
    let cur = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    let sess = std::env::var("DESKTOP_SESSION").unwrap_or_default().to_ascii_lowercase();
    cur.contains("gnome") || cur.contains("ubuntu") || sess.contains("gnome") || sess.contains("ubuntu")
}

/// Build a `Command` targeting the active display: if Virtual Computer mode is active,
/// pins `DISPLAY` to the virtual `Xvfb` display and strips `WAYLAND_DISPLAY` so nothing
/// ever leaks onto the user's host desktop.
fn make_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    if let Some(vdisp) = crate::virtual_desktop::active_virtual_display() {
        crate::virtual_desktop::apply_virtual_env(&mut cmd, &vdisp);
    }
    cmd
}

/// Lightweight cached screenshot backend probe (caches static binary/env probes in `OnceLock`
/// and only checks the active virtual desktop target dynamically).
fn detect_screenshot_backend() -> Option<String> {
    static VIRTUAL_BACKEND: OnceLock<Option<&'static str>> = OnceLock::new();
    static HOST_BACKEND: OnceLock<Option<&'static str>> = OnceLock::new();

    if crate::virtual_desktop::active_virtual_display().is_some() {
        let b = *VIRTUAL_BACKEND.get_or_init(|| {
            if has_bin("scrot") {
                Some("scrot")
            } else if has_bin("import") {
                Some("import")
            } else {
                None
            }
        });
        return b.map(str::to_string);
    }

    let b = *HOST_BACKEND.get_or_init(|| {
        let wayland = std::env::var("WAYLAND_DISPLAY")
            .ok()
            .filter(|s| !s.trim().is_empty());
        if cfg!(target_os = "macos") {
            Some("screencapture")
        } else if cfg!(target_os = "windows") {
            Some("powershell-gdi")
        } else if wayland.is_some() && has_bin("grim") {
            Some("grim")
        } else if wayland.is_some() && has_bin("python3") && has_bin("gdbus") {
            Some("xdg-desktop-portal")
        } else if has_bin("scrot") {
            Some("scrot")
        } else if has_bin("import") {
            Some("import")
        } else if !is_gnome_desktop() && has_bin("gnome-screenshot") {
            Some("gnome-screenshot")
        } else {
            None
        }
    });
    b.map(str::to_string)
}

/// Probe which desktop screenshot, pointer, keyboard, window, and clipboard backends are
/// installed on this machine.
pub fn detect_capabilities(enabled: bool) -> ComputerCapabilities {
    let vstatus = crate::virtual_desktop::status();
    let vdisp = crate::virtual_desktop::active_virtual_display();
    let mode = if vdisp.is_some() {
        crate::virtual_desktop::DesktopMode::Virtual
    } else {
        crate::virtual_desktop::current_mode()
    };
    let in_virtual = vdisp.is_some();

    let display = vdisp
        .clone()
        .or_else(|| std::env::var("DISPLAY").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            if cfg!(target_os = "macos") {
                Some("macOS".into())
            } else if cfg!(target_os = "windows") {
                Some("Windows".into())
            } else {
                None
            }
        });
    let wayland = if in_virtual {
        None
    } else {
        std::env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.trim().is_empty())
    };

    let screenshot_backend = if in_virtual {
        if has_bin("scrot") {
            Some("scrot".into())
        } else if has_bin("import") {
            Some("import".into())
        } else {
            None
        }
    } else if cfg!(target_os = "macos") {
        Some("screencapture".into())
    } else if cfg!(target_os = "windows") {
        Some("powershell-gdi".into())
    } else if wayland.is_some() && has_bin("grim") {
        Some("grim".into())
    } else if wayland.is_some() && has_bin("python3") && has_bin("gdbus") {
        // Silent screencast grab. The Screenshot portal flashes and plays a shutter on GNOME.
        Some("xdg-desktop-portal".into())
    } else if has_bin("scrot") {
        Some("scrot".into())
    } else if has_bin("import") {
        Some("import".into())
    } else if !is_gnome_desktop() && has_bin("gnome-screenshot") {
        // Never pick gnome-screenshot on GNOME: it flashes the screen white and plays a shutter.
        Some("gnome-screenshot".into())
    } else {
        None
    };

    let wayland_portal_ready = !in_virtual && wayland.is_some() && has_bin("python3") && has_bin("gdbus");
    let wayland_remote_connected = wayland_portal_ready && crate::wayland_input::is_connected();

    let pointer_backend = if in_virtual {
        if has_bin("xdotool") { Some("xdotool".into()) } else { None }
    } else if cfg!(target_os = "macos") {
        if has_bin("cliclick") {
            Some("cliclick".into())
        } else if has_bin("osascript") {
            Some("osascript-jxa".into())
        } else {
            None
        }
    } else if cfg!(target_os = "windows") {
        Some("powershell-user32".into())
    } else if wayland_portal_ready {
        Some("wayland-portal".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else if has_bin("ydotool") {
        Some("ydotool".into())
    } else {
        None
    };

    let keyboard_backend = if in_virtual {
        if has_bin("xdotool") { Some("xdotool".into()) } else { None }
    } else if cfg!(target_os = "macos") && has_bin("osascript") {
        Some("osascript".into())
    } else if cfg!(target_os = "windows") {
        Some("powershell-sendkeys".into())
    } else if wayland_portal_ready {
        Some("wayland-portal".into())
    } else if wayland.is_some() && has_bin("wtype") {
        Some("wtype".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else if has_bin("ydotool") {
        Some("ydotool".into())
    } else {
        None
    };

    let window_backend = if cfg!(target_os = "macos") && has_bin("osascript") {
        Some("osascript".into())
    } else if cfg!(target_os = "windows") {
        Some("powershell-user32".into())
    } else if !in_virtual && wayland_portal_ready {
        Some("wayland-atspi".into())
    } else if has_bin("wmctrl") {
        Some("wmctrl".into())
    } else if has_bin("xdotool") {
        Some("xdotool".into())
    } else {
        None
    };

    let clipboard_backend = if cfg!(target_os = "macos") && has_bin("pbcopy") {
        Some("pbcopy".into())
    } else if cfg!(target_os = "windows") {
        Some("powershell-clipboard".into())
    } else if !in_virtual && wayland.is_some() && has_bin("wl-copy") && has_bin("wl-paste") {
        Some("wl-clipboard".into())
    } else if has_bin("xclip") {
        Some("xclip".into())
    } else if has_bin("xsel") {
        Some("xsel".into())
    } else {
        None
    };

    let install_hint = if screenshot_backend.is_none() || pointer_backend.is_none() {
        if cfg!(target_os = "macos") {
            Some("Grant Screen Recording & Accessibility access in System Settings → Privacy & Security (optional: brew install cliclick)".into())
        } else if cfg!(target_os = "windows") {
            Some("Ensure Windows PowerShell (`powershell.exe`) is available on PATH".into())
        } else if !in_virtual && wayland.is_some() && display.is_none() {
            Some("sudo apt install grim ydotool wtype wl-clipboard".into())
        } else {
            Some("sudo apt install xdotool scrot wmctrl xclip".into())
        }
    } else {
        None
    };

    let display_scale = detect_session_scale(in_virtual);
    let ext = crate::chrome_extension::ChromeExtensionHub::global().status();
    ComputerCapabilities {
        enabled,
        bot_desktop: enabled,
        mode: mode.as_str().into(),
        display_scale,
        virtual_desktop: vstatus,
        display,
        wayland,
        wayland_remote_connected,
        screenshot_backend,
        pointer_backend,
        keyboard_backend,
        window_backend,
        clipboard_backend,
        install_hint,
        chrome_extension_connected: ext.connected,
        chrome_extension_paused: ext.paused,
        chrome_extension_tabs: ext.tab_count,
        dexter: crate::dexter::status(),
    }
}

pub fn computer_use_env_enabled() -> bool {
    std::env::var("TASKMASTER_COMPUTER_USE")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// Desktop tools for a bot that has the computer capability.
/// Both coding runs AND bot chats stay opt-in (default `false`) until the person explicitly
/// turns on Computer Access (`computer_use: true` or `TASKMASTER_COMPUTER_USE=1`).
pub fn computer_bot_desktop_enabled(project: &std::path::Path) -> bool {
    if computer_use_env_enabled() {
        return true;
    }
    crate::settings::computer_use_explicit(project).unwrap_or(false)
}

struct AgentShot {
    images: Vec<(String, &'static str)>,
    text: String,
}

struct LastAction {
    action: String,
    x: Option<i64>,
    y: Option<i64>,
    text: Option<String>,
    window: Option<String>,
}

#[derive(Default)]
struct ActionGuard {
    consecutive_screens: usize,
    last_action: Option<LastAction>,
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

    pub fn is_enabled(&self) -> bool {
        self.enabled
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
        let force_full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
        let region = args.get("region").and_then(|r| {
            let x = r.get("x").and_then(Value::as_f64)?;
            let y = r.get("y").and_then(Value::as_f64)?;
            let w = r.get("width").and_then(Value::as_f64)?;
            let h = r.get("height").and_then(Value::as_f64)?;
            if w <= 20.0 || h <= 20.0 {
                return None;
            }
            let space = last_coord_space();
            let coord_space = args.get("coord_space").and_then(Value::as_str);
            if coord_space == Some("image") {
                let ix = space.image_w.max(1) as f64;
                let iy = space.image_h.max(1) as f64;
                Some((
                    ((x / ix) * space.screen_w as f64).round() as i64,
                    ((y / iy) * space.screen_h as f64).round() as i64,
                    ((w / ix) * space.screen_w as f64).round() as i64,
                    ((h / iy) * space.screen_h as f64).round() as i64,
                ))
            } else if coord_space == Some("pixels")
                || x > 1000.0
                || y > 1000.0
                || w > 1000.0
                || h > 1000.0
            {
                Some((x.round() as i64, y.round() as i64, w.round() as i64, h.round() as i64))
            } else {
                Some((
                    ((x / 1000.0) * space.screen_w as f64).round() as i64,
                    ((y / 1000.0) * space.screen_h as f64).round() as i64,
                    ((w / 1000.0) * space.screen_w as f64).round() as i64,
                    ((h / 1000.0) * space.screen_h as f64).round() as i64,
                ))
            }
        });
        {
            let mut g = self.guard.lock().unwrap();
            if region.is_none()
                && !force_full
                && g.consecutive_screens >= 1
                && !seen().stale.load(Ordering::Relaxed)
                && last_capture_age_ms() < 2_000
            {
                return mcp_err(
                    "You already have the current full-screen screenshot with no action taken since. Act directly using those coordinates / `click_text`, pass `region` to zoom, or call `computer_act(action='wait', ...)` if waiting for a page to load.",
                );
            }
            g.consecutive_screens += 1;
        }
        if args.get("ask_permission").and_then(Value::as_bool) == Some(true)
            && crate::virtual_desktop::active_virtual_display().is_none()
            && crate::wayland_input::is_wayland()
        {
            self.audit(grant, "ask_permission", json!({}));
            match crate::virtual_desktop::spawn_blocking(|| crate::wayland_input::connect(45)).await {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => return mcp_err(&format!("No permission yet: {err:#}")),
                Err(err) => return mcp_err(&format!("computer_screen panicked: {err}")),
            }
        }
        let Some(backend) = detect_screenshot_backend() else {
            let hint = detect_capabilities(self.enabled)
                .install_hint
                .unwrap_or_else(|| "install scrot or grim".into());
            return mcp_err(&format!("No screenshot tool installed. Install with: {hint}"));
        };
        self.audit(grant, "screenshot", json!({ "backend": backend, "region": region, "full": force_full }));
        let res = crate::virtual_desktop::spawn_blocking(move || {
            capture_screen_for_agent_opts(&backend, region, force_full, None)
        })
        .await;
        match res {
            Ok(Ok(shot)) => {
                let mut content: Vec<Value> = shot
                    .images
                    .into_iter()
                    .map(|(data, mime)| json!({ "type": "image", "data": data, "mimeType": mime }))
                    .collect();
                content.push(json!({ "type": "text", "text": shot.text }));
                json!({ "content": content, "isError": false })
            }
            Ok(Err(err)) => mcp_err(&format!("computer_screen failed: {err:#}")),
            Err(err) => mcp_err(&format!("computer_screen panicked: {err}")),
        }
    }

    async fn handle_act(&self, grant: &Grant, args: &Value) -> Value {
        let Some(action) = args.get("action").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`action` is required");
        };
        let capture_after = args.get("capture_after").and_then(Value::as_bool).unwrap_or(false);
        let wait_after = args
            .get("wait_after")
            .and_then(Value::as_f64)
            .map(|s| s.clamp(0.0, 8.0))
            .unwrap_or(0.0);
        // The same action straight after itself. Only then are two extra screenshots worth it.
        let again;
        {
            let mut g = self.guard.lock().unwrap();
            if capture_after {
                g.consecutive_screens = 1;
            } else {
                g.consecutive_screens = 0;
            }
            let x = args.get("x").and_then(Value::as_i64);
            let y = args.get("y").and_then(Value::as_i64);
            let text_or_key = args
                .get("key")
                .or_else(|| args.get("text"))
                .or_else(|| args.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let current_window = if crate::virtual_desktop::active_virtual_display().is_none() {
                crate::wayland_input::active_window_summary()
            } else {
                None
            };
            let repeated = if !matches!(action, "batch" | "switch_app" | "wait") {
                if let Some(ref prev) = g.last_action {
                    let same_window = prev.window == current_window;
                    same_window
                        && prev.action == action
                        && prev.text == text_or_key
                        && match (x, y, prev.x, prev.y) {
                            (Some(ax), Some(ay), Some(bx), Some(by)) => (ax - bx).abs() <= 14 && (ay - by).abs() <= 14,
                            (None, None, None, None) => true,
                            _ => false,
                        }
                } else {
                    false
                }
            } else {
                false
            };
            again = repeated;
            if !repeated {
                g.last_action = Some(LastAction {
                    action: action.to_string(),
                    x,
                    y,
                    text: text_or_key,
                    window: current_window,
                });
            }
        }
        self.audit(grant, action, args.clone());
        // MCP agents operate in the native 0–1000 normalized coordinate space by default
        // (matching Gemini Computer Use / UI-TARS grounding) unless `coord_space: "pixels"` is set.
        let mut args_owned = args.clone();
        if let Some(obj) = args_owned.as_object_mut()
            && !obj.contains_key("coord_space")
            && obj.get("normalized").and_then(Value::as_bool) != Some(false)
        {
            obj.insert("coord_space".into(), json!("normalized"));
        }
        let action_owned = action.to_string();
        let settle_after = args_owned.get("settle").and_then(Value::as_bool).unwrap_or(wait_after >= 0.4);
        let force_full = args_owned.get("full").and_then(Value::as_bool).unwrap_or(false);
        let target_hint: Option<(i64, i64)> = if matches!(action, "click" | "move")
            && let (Some(nx), Some(ny)) = (
                args_owned.get("x").and_then(Value::as_f64),
                args_owned.get("y").and_then(Value::as_f64),
            )
        {
            let space = last_coord_space();
            let cs = args_owned.get("coord_space").and_then(Value::as_str).unwrap_or("normalized");
            convert_coord_space_xy(space, cs, nx, ny).ok()
        } else {
            None
        };
        // Only pay for before/after screenshot luma diffing when explicitly requested (`verify: true`)
        // or on `click_text`, avoiding two extra screenshot captures + 120ms sleep per keypress/scroll/click.
        let verify_change = args_owned.get("verify").and_then(Value::as_bool).unwrap_or(false);
        let res = crate::virtual_desktop::spawn_blocking(move || -> anyhow::Result<(String, Option<AgentShot>, Option<bool>)> {
            let backend_before = if verify_change || capture_after || again {
                detect_screenshot_backend()
            } else {
                None
            };
            let before_luma = if verify_change {
                backend_before.as_deref().and_then(sample_luma_vec)
            } else {
                None
            };
            let backend_now = || backend_before.as_deref();
            let before = if again { backend_now().and_then(|b| capture_screen_bytes_fast(b).ok()) } else { None };
            let mut msg = run_computer_action(&action_owned, &args_owned)?;
            if wait_after > 0.05 {
                if settle_after {
                    let _ = wait_until_visually_settled((wait_after * 1000.0) as u64);
                } else {
                    std::thread::sleep(std::time::Duration::from_secs_f64(wait_after));
                }
            } else if settle_after {
                let _ = wait_until_visually_settled(2200);
            } else if before_luma.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
            if let (Some(before), Some(backend)) = (
                before_luma.as_deref(),
                backend_before.as_deref(),
            ) && let Some(after) = sample_luma_vec(backend)
                && let Some(ver) = compute_luma_change_ratio(before, &after)
            {
                if ver.screen_changed {
                    msg.push_str(&format!(
                        " [verified: screen_changed=true, changed_cells={:.1}%, mean_delta={:.1}]",
                        ver.changed_ratio * 100.0,
                        ver.mean_luma_delta
                    ));
                } else {
                    msg.push_str(&format!(
                        " [warning: screen_changed=false, changed_cells={:.1}%, mean_delta={:.1} — action may have missed or window was unfocused; verify with computer_screen or computer_inspect_point]",
                        ver.changed_ratio * 100.0,
                        ver.mean_luma_delta
                    ));
                }
            }
            // Pixel for pixel. A blinking caret counts as a change, which only means no advice.
            let moved = before.and_then(|before| {
                std::thread::sleep(std::time::Duration::from_millis(300));
                Some(backend_now().and_then(|b| capture_screen_bytes_fast(b).ok())? != before)
            });
            let shot = if capture_after {
                let backend = backend_before.or_else(detect_screenshot_backend);
                if let Some(backend) = backend {
                    capture_screen_for_agent_opts(&backend, None, force_full, target_hint)
                        .map_err(|err| msg.push_str(&format!(" [no screenshot: {err:#}]")))
                        .ok()
                } else {
                    None
                }
            } else {
                None
            };
            Ok((msg, shot, moved))
        })
        .await;
        let res = res.map(|r| {
            r.map(|(mut msg, shot, moved)| {
                if moved == Some(false) {
                    msg.push_str(NOTHING_CHANGED);
                }
                (msg, shot)
            })
        });
        match res {
            Ok(Ok((msg, Some(shot)))) => {
                let mut content: Vec<Value> = shot
                    .images
                    .into_iter()
                    .map(|(data, mime)| json!({ "type": "image", "data": data, "mimeType": mime }))
                    .collect();
                content.push(json!({ "type": "text", "text": format!("{msg}\n{}", shot.text) }));
                json!({ "content": content, "isError": false })
            }
            Ok(Ok((msg, None))) => mcp_ok(&msg),
            Ok(Err(err)) => mcp_err(&format!("computer_act({action}) failed: {err:#}")),
            Err(err) => mcp_err(&format!("computer_act({action}) panicked: {err}")),
        }
    }
}

/// Capture the current desktop screen as `(base64_png, cursor_info)` using the first
/// detected screenshot backend.
/// Return RAM-backed `/dev/shm` on Linux when available so high-frequency captures & vision
/// temp files stay zero-disk-flush, falling back cleanly to the OS temp dir elsewhere.
fn fast_tmp_dir() -> PathBuf {
    let shm = std::path::Path::new("/dev/shm");
    if shm.is_dir() { shm.to_path_buf() } else { std::env::temp_dir() }
}

fn unique_tmp_png(prefix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    fast_tmp_dir().join(format!("{prefix}-{}-{nanos}-{seq}.png", std::process::id()))
}

fn capture_screen_with_backend_bytes() -> anyhow::Result<(&'static str, String, Vec<u8>)> {
    let Some(backend) = detect_screenshot_backend() else {
        let hint = detect_capabilities(true)
            .install_hint
            .unwrap_or_else(|| "install scrot or grim".into());
        bail!("No screenshot tool installed. Install with: {hint}");
    };
    let static_name = match backend.as_str() {
        "scrot" => "scrot",
        "import" => "import",
        "grim" => "grim",
        "screencapture" => "screencapture",
        "xdg-desktop-portal" => "xdg-desktop-portal",
        _ => "screen",
    };
    let bytes = capture_screen_bytes_fast(&backend)?;
    Ok((static_name, backend, bytes))
}

/// Fast screen capture helper: on Wayland portal, pulls raw P6 PPM via persistent PipeWire
/// `appsink` (~3–5ms) instead of single-shot PNG compression. Falls back cleanly to PNG bytes.
fn capture_screen_bytes_fast(backend: &str) -> anyhow::Result<Vec<u8>> {
    if backend == "xdg-desktop-portal" {
        return crate::wayland_input::capture_portal_frame_raw().and_then(seen_or_error);
    }
    capture_screen_bytes(backend)
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenPreview {
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    pub info: String,
    pub hash: String,
    pub unchanged: bool,
}

/// Whether every pixel of a PNG or P6 frame is black: what an X11 tool returns for a Wayland desktop,
/// and what a display with nothing open looks like.
/// Frequency × cardinality: once per capture. A picture stops at its first lit pixel, and a PNG is
/// only decoded when it is far too small to hold one.
pub(crate) fn is_black_frame(bytes: &[u8]) -> bool {
    let Some((w, h)) = image_dimensions(bytes) else { return false };
    let pixels = w as usize * h as usize;
    let dark = |rgb: &[u8]| !rgb.is_empty() && rgb.iter().all(|&c| c <= 2);
    if bytes.starts_with(b"P6") {
        return bytes.len().checked_sub(pixels * 3).is_some_and(|at| dark(&bytes[at..]));
    }
    bytes.len() <= 1024 + pixels / 50 && crate::preview_codec::decode_png(bytes).is_some_and(|(_, _, rgb)| dark(&rgb))
}

pub(crate) const BLACK_SCREEN: &str = "The capture of the person's screen came back completely black, so it shows nothing. Do not click or type from it. Ask the person to wake and unlock the screen, then try again.";
const EMPTY_BOT_SCREEN: &str = "Nothing is open on your own private computer, so its screen is all black. This is not the person's real screen. Open something first with `open_url` or `open_app`. If the person meant their real screen, tell them to say \"use my screen\".";

/// A black frame of the person's screen is a failed capture. A bot's own display may well be empty.
fn seen_or_error(bytes: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    if crate::virtual_desktop::active_virtual_display().is_none() && is_black_frame(&bytes) {
        bail!(BLACK_SCREEN);
    }
    Ok(bytes)
}

fn detect_raw_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        "application/octet-stream"
    }
}

fn encode_preview_from_bytes_with(
    bytes: &[u8],
    info: String,
    since_hash: Option<&str>,
    use_vision_worker: bool,
) -> (ScreenPreview, Option<(u32, u32)>) {
    if let Some(enc) = crate::preview_codec::encode_preview_fallback(bytes, since_hash) {
        return (
            ScreenPreview {
                mime: enc.mime,
                data: enc.data,
                info,
                hash: enc.hash,
                unchanged: enc.unchanged,
            },
            Some((enc.out_w, enc.out_h)),
        );
    }
    if use_vision_worker
        && let Some(res) = preview_via_vision_worker(bytes, since_hash)
    {
        let dims = image_dimensions(bytes).map(|(w, h)| crate::preview_codec::preview_dimensions(w, h));
        return (
            ScreenPreview {
                mime: res.mime,
                data: res.data,
                info,
                hash: res.hash,
                unchanged: res.unchanged,
            },
            dims,
        );
    }
    let hash = crate::preview_codec::sha256_short(bytes);
    let unchanged = since_hash.is_some_and(|s| s == hash);
    let dims = image_dimensions(bytes);
    (
        ScreenPreview {
            mime: detect_raw_image_mime(bytes).into(),
            data: (!unchanged).then(|| base64::engine::general_purpose::STANDARD.encode(bytes)),
            info,
            hash,
            unchanged,
        },
        dims,
    )
}

fn encode_preview_from_bytes(
    bytes: &[u8],
    info: String,
    since_hash: Option<&str>,
) -> ScreenPreview {
    encode_preview_from_bytes_with(bytes, info, since_hash, true).0
}

/// A frame made for viewers, with the capture it was made from. The bot's own looks replace `raw`
/// and `space` without making one, so neither can say whether this frame is still the newest.
struct PreviewSlot {
    at: std::time::Instant,
    source: (usize, u64),
    /// Unknown when the frame was made from a picture the bot had already taken.
    space: Option<ScreenCoordSpace>,
    /// Always holds its data, because the next viewer may not have the picture.
    frame: ScreenPreview,
}

fn capture_source(bytes: &[u8]) -> (usize, u64) {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(bytes);
    (bytes.len(), hasher.finish())
}

/// What a viewer that already has `since_hash` gets: the picture only when it differs.
fn preview_for(frame: &ScreenPreview, since_hash: Option<&str>) -> ScreenPreview {
    let unchanged = since_hash == Some(frame.hash.as_str());
    ScreenPreview {
        mime: frame.mime.clone(),
        data: if unchanged { None } else { frame.data.clone() },
        info: frame.info.clone(),
        hash: frame.hash.clone(),
        unchanged,
    }
}

/// Frequency × cardinality: live screen viewers (<= 5 fps) × 1 display capture.
/// Skips PNG decode, thumbnail resize, SHA-256, and JPEG encode when the capture is the one the
/// last frame was made from.
fn process_captured_preview_bytes(
    backend: &str,
    bytes: &[u8],
    since_hash: Option<&str>,
    use_vision_worker: bool,
) -> ScreenPreview {
    let dims_opt = image_dimensions(bytes);
    let dims = dims_opt
        .map(|(w, h)| {
            crate::wayland_input::record_screen_dims(w, h);
            format!("screen: {w}x{h} ")
        })
        .unwrap_or_default();
    let cursor = get_cursor_pos().unwrap_or_else(|_| "cursor: unknown".into());
    let info = format!("Captured screen via {backend} ({dims}{} bytes). {cursor}", bytes.len());
    *seen().raw.lock().unwrap() = Some(bytes.to_vec());
    seen().stale.store(false, Ordering::Relaxed);
    record_capture_time();

    let source = capture_source(bytes);
    let known = seen().preview.lock().unwrap().as_mut().and_then(|slot| {
        let space = slot.space.filter(|_| slot.source == source)?;
        slot.at = std::time::Instant::now();
        slot.frame.info = info.clone();
        Some((space, preview_for(&slot.frame, since_hash)))
    });
    if let Some((space, reply)) = known {
        *seen().space.lock().unwrap() = Some(space);
        return reply;
    }

    let (frame, preview_dims) = encode_preview_from_bytes_with(bytes, info, None, use_vision_worker);
    if let Some((sw, sh)) = dims_opt {
        let (iw, ih) = preview_dims.unwrap_or((sw, sh));
        record_capture_coord_space(sw, sh, iw, ih);
    }
    let reply = preview_for(&frame, since_hash);
    *seen().preview.lock().unwrap() = Some(PreviewSlot {
        at: std::time::Instant::now(),
        source,
        space: dims_opt.map(|_| last_coord_space()),
        frame,
    });
    reply
}

/// Build a lightweight live monitor preview purely from the most recent already-captured
/// frame in memory (0 OS screenshots). Used by background phone sync in Host mode so we
/// never poll or snapshot the user's screen between AI tool calls.
pub fn cached_screen_preview(since_hash: Option<&str>) -> Option<ScreenPreview> {
    let bytes = last_capture_raw()?;
    let source = capture_source(&bytes);
    if let Some(slot) = seen().preview.lock().unwrap().as_ref()
        && slot.source == source
    {
        return Some(preview_for(&slot.frame, since_hash));
    }
    let info = last_capture()
        .map(|(_, info)| info)
        .unwrap_or_else(|| format!("Cached screen ({} bytes).", bytes.len()));
    let frame = encode_preview_from_bytes(&bytes, info, None);
    let reply = preview_for(&frame, since_hash);
    *seen().preview.lock().unwrap() =
        Some(PreviewSlot { at: std::time::Instant::now(), source, space: None, frame });
    Some(reply)
}

/// Capture a lightweight live monitor preview (downscaled <=1280px JPEG + frame hash).
/// When `since_hash` matches the live frame, returns `unchanged: true` with `data: None` (0 bytes).
/// Concurrent viewers within one 200 ms frame window share the encoded preview and screenshot.
pub fn capture_screen_preview(since_hash: Option<&str>) -> anyhow::Result<ScreenPreview> {
    if let Some(slot) = seen().preview.lock().unwrap().as_ref()
        && slot.at.elapsed() < std::time::Duration::from_millis(180)
    {
        return Ok(preview_for(&slot.frame, since_hash));
    }
    let (_, backend, bytes) = capture_screen_with_backend_bytes()?;
    Ok(process_captured_preview_bytes(&backend, &bytes, since_hash, true))
}

/// A frame for someone watching a bot work. It leaves the bot's own idea of the screen alone (its
/// click coordinates, its cached text and whether it has a current screenshot), and it only ever
/// shows the bot's own display, never the person's desktop.
/// Frequency × cardinality: viewers × ~1-5 fps; lock is never held across OS capture or encode,
/// and identical raw bytes reuse the cached JPEG without re-encoding.
pub fn watch_frame(since_hash: Option<&str>) -> anyhow::Result<ScreenPreview> {
    if crate::virtual_desktop::current_target().active_display().is_none() {
        bail!("The bot has no screen of its own right now.");
    }
    if let Some((at, _, frame)) = seen().watched.lock().unwrap().as_ref()
        && at.elapsed() < std::time::Duration::from_millis(400)
    {
        return Ok(preview_for(frame, since_hash));
    }
    let (_, _, bytes) = capture_screen_with_backend_bytes()?;
    if let Some((at, raw, frame)) = seen().watched.lock().unwrap().as_mut()
        && *raw == bytes
    {
        *at = std::time::Instant::now();
        return Ok(preview_for(frame, since_hash));
    }
    // Encoded whole even when this viewer has it, because the next viewer may not.
    let frame = encode_preview_from_bytes(&bytes, String::new(), None);
    let reply = preview_for(&frame, since_hash);
    *seen().watched.lock().unwrap() = Some((std::time::Instant::now(), bytes, frame));
    Ok(reply)
}

/// When the bot last looked at the screen, in seconds since 1970.
pub fn last_capture_at() -> u64 {
    seen().at_ms.load(Ordering::Relaxed) / 1000
}

pub fn capture_screen_now() -> anyhow::Result<(String, String)> {
    let Some(backend) = detect_screenshot_backend() else {
        let hint = detect_capabilities(true)
            .install_hint
            .unwrap_or_else(|| "install scrot or grim".into());
        bail!("No screenshot tool installed. Install with: {hint}");
    };
    capture_screen(&backend)
}

/// Execute one validated [`computer_act`] action directly (used by both MCP and HTTP API).
pub fn execute_action(action: &str, args: &Value) -> anyhow::Result<String> {
    run_computer_action(action, args)
}

/// Execute one [`computer_act`] action plus optional `wait_after` and `capture_after`,
/// matching the MCP `computer_act` behavior for the HTTP `/api/computer/act` endpoint.
pub fn execute_action_with_capture(
    action: &str,
    args: &Value,
) -> anyhow::Result<(String, Option<ScreenPreview>)> {
    let wait_after = args
        .get("wait_after")
        .and_then(Value::as_f64)
        .map(|s| s.clamp(0.0, 8.0))
        .unwrap_or(0.0);
    let capture_after = args.get("capture_after").and_then(Value::as_bool).unwrap_or(false);
    let want_full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
    let since_hash = args.get("since_hash").and_then(Value::as_str);
    let mut msg = run_computer_action(action, args)?;
    if wait_after > 0.05 {
        std::thread::sleep(std::time::Duration::from_secs_f64(wait_after));
    }
    let shot = if capture_after {
        let shot = if want_full {
            capture_screen_now().map(|(data, info)| {
                let hash = last_capture_raw()
                    .map(|raw| crate::preview_codec::sha256_short(&raw))
                    .unwrap_or_else(|| crate::preview_codec::sha256_short(data.as_bytes()));
                ScreenPreview {
                    mime: "image/png".into(),
                    data: Some(data),
                    info,
                    hash,
                    unchanged: false,
                }
            })
        } else {
            capture_screen_preview(since_hash)
        };
        shot.map_err(|err| msg.push_str(&format!(" [no screenshot: {err:#}]"))).ok()
    } else {
        None
    };
    Ok((msg, shot))
}

fn capture_screen_portal() -> anyhow::Result<Vec<u8>> {
    // Strictly capture via the silent PipeWire screencast session in wayland_input.
    // Never fall back to `org.freedesktop.portal.Screenshot`, which on GNOME flashes
    // the whole screen white and plays the camera shutter sound.
    crate::wayland_input::capture_portal_screenshot()
}

struct GridAndOcrResult {
    jpeg_b64: String,
    jpeg_len: usize,
    out_w: u32,
    out_h: u32,
    frame_hash: String,
    thumb_b64: Option<String>,
    used_region: Option<(i64, i64, i64, i64)>,
    clean_b64: Option<String>,
    words: Vec<CachedOcrWord>,
    elements_text: String,
}

struct WorkerPreviewResult {
    mime: String,
    data: Option<String>,
    hash: String,
    unchanged: bool,
}

struct VisionWorker {
    _child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

static VISION_WORKER: OnceLock<Mutex<Option<VisionWorker>>> = OnceLock::new();

const VISION_WORKER_SCRIPT: &str = r#"
import base64, concurrent.futures, hashlib, io, json, os, re, subprocess, sys
try:
    import cairo
except Exception:
    cairo = None
from PIL import Image, ImageDraw, ImageOps, ImageStat

last_hash = None
last_words = []
last_elements = ''
last_luma_64 = None
_pool = concurrent.futures.ThreadPoolExecutor(max_workers=3)

def _clamp_region(im_rgb, region):
    sw, sh = im_rgb.size
    rx, ry, rw, rh = [int(v) for v in region]
    rx = max(0, min(sw - 40, rx))
    ry = max(0, min(sh - 40, ry))
    rw = max(40, min(sw - rx, rw))
    rh = max(40, min(sh - ry, rh))
    return rx, ry, rw, rh

def draw_grid_jpeg(im_rgb, region, force_full=False):
    sw, sh = im_rgb.size
    if region:
        rx, ry, rw, rh = _clamp_region(im_rgb, region)
        scale = 1.35 if rw <= 700 and rh <= 500 else 1.0
        out_w, out_h = int(round(rw * scale)), int(round(rh * scale))
        sub = im_rgb.crop((rx, ry, rx + rw, ry + rh))
        if abs(scale - 1.0) > 0.01:
            sub = sub.resize((out_w, out_h), Image.Resampling.LANCZOS)
        ox, oy, span_w, span_h = rx, ry, rw, rh
    else:
        # Downscale to <=1280px JPEG quality ~70 (or keep native res when force_full=True).
        target_w = sw if force_full else (1280 if sw > 1280 else sw)
        scale = target_w / float(sw)
        out_w, out_h = int(round(sw * scale)), int(round(sh * scale))
        sub = im_rgb.resize((out_w, out_h), Image.Resampling.BILINEAR) if out_w != sw else im_rgb
        ox, oy, span_w, span_h = 0, 0, sw, sh

    if cairo is not None:
        bgra_buf = bytearray(sub.convert('RGBA').tobytes('raw', 'BGRA'))
        surf = cairo.ImageSurface.create_for_data(bgra_buf, cairo.FORMAT_ARGB32, out_w, out_h, out_w * 4)
        cr = cairo.Context(surf)
        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(10.0)

        def draw_tag(tx, ty, text):
            ext = cr.text_extents(text)
            pad = 2
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.72)
            cr.rectangle(tx - 1, ty - ext.height - pad, ext.width + pad * 2, ext.height + pad * 2)
            cr.fill()
            cr.set_source_rgba(0.35, 0.92, 1.0, 0.96)
            cr.move_to(tx + pad - 1, ty)
            cr.show_text(text)

        n_step = 50 if region else 100
        nx_start = int(((ox / float(sw)) * 1000.0) // n_step + 1) * n_step
        nx_end = int(((ox + span_w) / float(sw)) * 1000.0)
        for nx in range(nx_start, min(1000, nx_end + 1), n_step):
            gx = (nx / 1000.0) * sw
            lx = (gx - ox) * scale
            if 0 <= lx <= out_w:
                cr.set_source_rgba(0.25, 0.85, 1.0, 0.24)
                cr.set_line_width(1.0)
                cr.move_to(lx + 0.5, 0)
                cr.line_to(lx + 0.5, out_h)
                cr.stroke()
                draw_tag(lx + 2, 13, str(nx))

        ny_start = int(((oy / float(sh)) * 1000.0) // n_step + 1) * n_step
        ny_end = int(((oy + span_h) / float(sh)) * 1000.0)
        for ny in range(ny_start, min(1000, ny_end + 1), n_step):
            gy = (ny / 1000.0) * sh
            ly = (gy - oy) * scale
            if 0 <= ly <= out_h:
                cr.set_source_rgba(0.25, 0.85, 1.0, 0.24)
                cr.set_line_width(1.0)
                cr.move_to(0, ly + 0.5)
                cr.line_to(out_w, ly + 0.5)
                cr.stroke()
                draw_tag(3, ly + 4, str(ny))

        label_step = n_step * 2
        lx_start = int(((ox / float(sw)) * 1000.0) // label_step + 1) * label_step
        ly_start = int(((oy / float(sh)) * 1000.0) // label_step + 1) * label_step
        for nx in range(lx_start, min(1000, nx_end + 1), label_step):
            for ny in range(ly_start, min(1000, ny_end + 1), label_step):
                lx = ((nx / 1000.0) * sw - ox) * scale
                ly = ((ny / 1000.0) * sh - oy) * scale
                if 16 <= lx <= out_w - 36 and 16 <= ly <= out_h - 14:
                    draw_tag(lx + 3, ly + 4, f"{nx},{ny}")

        surf.flush()
        im_grid = Image.frombuffer('RGB', (out_w, out_h), surf.get_data(), 'raw', 'BGRX', surf.get_stride(), 1)
    else:
        rgba = sub.convert('RGBA')
        overlay = Image.new('RGBA', (out_w, out_h), (0, 0, 0, 0))
        dr = ImageDraw.Draw(overlay)

        def draw_pil_tag(tx, ty, text):
            bbox = dr.textbbox((tx, ty), text)
            pad = 2
            dr.rectangle((bbox[0] - pad, bbox[1] - pad, bbox[2] + pad, bbox[3] + pad), fill=(0, 0, 0, 184))
            dr.text((tx, ty), text, fill=(89, 235, 255, 245))

        n_step = 50 if region else 100
        nx_start = int(((ox / float(sw)) * 1000.0) // n_step + 1) * n_step
        nx_end = int(((ox + span_w) / float(sw)) * 1000.0)
        for nx in range(nx_start, min(1000, nx_end + 1), n_step):
            lx = int(round(((nx / 1000.0) * sw - ox) * scale))
            if 0 <= lx <= out_w:
                dr.line([(lx, 0), (lx, out_h)], fill=(64, 217, 255, 62), width=1)
                draw_pil_tag(lx + 3, 2, str(nx))

        ny_start = int(((oy / float(sh)) * 1000.0) // n_step + 1) * n_step
        ny_end = int(((oy + span_h) / float(sh)) * 1000.0)
        for ny in range(ny_start, min(1000, ny_end + 1), n_step):
            ly = int(round(((ny / 1000.0) * sh - oy) * scale))
            if 0 <= ly <= out_h:
                dr.line([(0, ly), (out_w, ly)], fill=(64, 217, 255, 62), width=1)
                draw_pil_tag(3, max(0, ly - 6), str(ny))

        label_step = n_step * 2
        lx_start = int(((ox / float(sw)) * 1000.0) // label_step + 1) * label_step
        ly_start = int(((oy / float(sh)) * 1000.0) // label_step + 1) * label_step
        for nx in range(lx_start, min(1000, nx_end + 1), label_step):
            for ny in range(ly_start, min(1000, ny_end + 1), label_step):
                lx = int(round(((nx / 1000.0) * sw - ox) * scale))
                ly = int(round(((ny / 1000.0) * sh - oy) * scale))
                if 16 <= lx <= out_w - 36 and 16 <= ly <= out_h - 14:
                    draw_pil_tag(lx + 3, ly - 5, f"{nx},{ny}")

        im_grid = Image.alpha_composite(rgba, overlay).convert('RGB')
    jpg_buf = io.BytesIO()
    q = 88 if force_full else 70
    im_grid.save(jpg_buf, format='JPEG', quality=q, optimize=True)
    jpg_raw = jpg_buf.getvalue()
    return base64.b64encode(jpg_raw).decode('ascii'), len(jpg_raw), sw, sh, out_w, out_h

def tesseract_words(gray_img, inv_scale):
    obuf = io.BytesIO()
    gray_img.save(obuf, format='PPM')
    env = dict(os.environ)
    env.setdefault('OMP_THREAD_LIMIT', '1')
    p = subprocess.run(
        ['tesseract', 'stdin', 'stdout', '--oem', '1', '--psm', '11', '-c', 'tessedit_do_invert=0', 'tsv'],
        input=obuf.getvalue(),
        capture_output=True,
        timeout=2.8,
        env=env,
    )
    words = []
    if p.returncode != 0:
        return words
    for line in p.stdout.decode('utf-8', 'ignore').splitlines()[1:]:
        cols = line.split('\t')
        if len(cols) < 12:
            continue
        txt = cols[11].strip()
        if not txt:
            continue
        nt = re.sub(r'[^a-z0-9]+', '', txt.lower())
        if not nt:
            continue
        try:
            conf = float(cols[10])
            left = int(round(int(cols[6]) * inv_scale))
            top = int(round(int(cols[7]) * inv_scale))
            w = max(1, int(round(int(cols[8]) * inv_scale)))
            h = max(1, int(round(int(cols[9]) * inv_scale)))
        except ValueError:
            continue
        if conf < 28:
            continue
        words.append({'t': txt, 'n': nt, 'x': left, 'y': top, 'w': w, 'h': h, 'cy': top + h / 2.0})
    return words

def _build_ocr_elements(words, sw, sh, hud_rect=None, limit=55):
    elements = []
    if words:
        words_sorted = sorted(words, key=lambda item: (round(item['cy'] / 12.0), item['x']))
        rows = []
        for wd in words_sorted:
            placed = False
            for row in rows:
                if abs(wd['cy'] - row[0]['cy']) <= max(12.0, row[0]['h'] * 0.8):
                    row.append(wd)
                    placed = True
                    break
            if not placed:
                rows.append([wd])

        if hud_rect and len(hud_rect) == 4:
            hx, hy, hw, hh = [int(v) for v in hud_rect]
            pill_l, pill_r, pill_t, pill_b = hx - 6, hx + hw + 6, hy - 6, hy + hh + 6
        else:
            pill_l, pill_r, pill_t, pill_b = max(0, sw - 500), sw, 0, 66
        phrases = []
        for row in rows:
            row.sort(key=lambda item: item['x'])
            cur = []
            for wd in row:
                if cur and (wd['x'] - (cur[-1]['x'] + cur[-1]['w'])) > 26:
                    phrases.append(cur)
                    cur = [wd]
                else:
                    cur.append(wd)
            if cur:
                phrases.append(cur)

        for ph in phrases:
            x1 = min(w['x'] for w in ph)
            y1 = min(w['y'] for w in ph)
            x2 = max(w['x'] + w['w'] for w in ph)
            y2 = max(w['y'] + w['h'] for w in ph)
            cx = int(round((x1 + x2) / 2.0))
            cy = int(round((y1 + y2) / 2.0)) + 2
            if cx <= 26 or cx >= sw - 26 or cy <= 26 or cy >= sh - 26:
                continue
            if pill_t <= cy <= pill_b and pill_l <= cx <= pill_r:
                continue
            label = ' '.join(w['t'] for w in ph).strip()
            if len(label) < 2:
                continue
            if len(label) > 36:
                label = label[:35] + '…'
            nx = max(0, min(999, int(round((cx / float(sw)) * 1000.0))))
            ny = max(0, min(999, int(round((cy / float(sh)) * 1000.0))))
            elements.append((y1, x1, f'"{label}" ({nx},{ny})'))
        elements.sort(key=lambda item: (item[0] // 24, item[1]))
        elements = [e[2] for e in elements[:limit]]
    return ' | '.join(elements)

def _ocr_words_from_gray(gray_img, scale=1.0):
    target = gray_img.resize(
        (int(round(gray_img.width * scale)), int(round(gray_img.height * scale))),
        Image.Resampling.BILINEAR,
    ) if abs(scale - 1.0) > 0.01 else gray_img
    eff_scale = 1.0 if abs(scale - 1.0) <= 0.01 else scale
    is_dark = ImageStat.Stat(target).mean[0] < 128
    ocr_im = ImageOps.invert(target) if is_dark else target
    return tesseract_words(ocr_im, 1.0 / eff_scale)

def run_fast_ocr(im_rgb, sw, sh, hud_rect=None):
    global last_hash, last_words, last_elements
    orig = im_rgb.convert('L')
    # Frame-hash skip: if screen pixels are unchanged, reuse cached OCR in <1ms.
    thumb = orig.resize((64, 36), Image.Resampling.BILINEAR)
    hval = hashlib.md5(thumb.tobytes()).hexdigest()
    if hval == last_hash and last_words:
        return last_words, last_elements

    # Downscale to 1280px wide (~2.25x fewer pixels than 1080p) and feed uncompressed PGM
    # directly to Tesseract (--oem 1 --psm 11), cutting OCR time from ~3.2s to ~0.24s.
    ocr_scale = min(1.0, 1280.0 / float(max(1, sw)))
    words = _ocr_words_from_gray(orig, ocr_scale)
    elements_str = _build_ocr_elements(words, sw, sh, hud_rect, limit=55)
    if words:
        last_hash = hval
        last_words = words
        last_elements = elements_str
    return words, elements_str

def run_region_ocr(im_rgb, region, sw_hdr, sh_hdr, hud_rect=None):
    rx, ry, rw, rh = _clamp_region(im_rgb, region)
    sub = im_rgb.crop((rx, ry, rx + rw, ry + rh)).convert('L')
    ocr_scale = min(1.0, 1280.0 / float(max(1, rw))) if rw > 1280 else (1.35 if rw <= 700 and rh <= 500 else 1.0)
    words = _ocr_words_from_gray(sub, ocr_scale)
    for wd in words:
        wd['x'] += rx
        wd['y'] += ry
        wd['cy'] += ry
    elements_str = _build_ocr_elements(words, sw_hdr, sh_hdr, hud_rect, limit=65)
    return words, elements_str

def find_text_fast(img, query):
    def norm(s):
        return re.sub(r'[^a-z0-9]+', '', s.lower())
    q_tokens = [norm(t) for t in query.split() if norm(t)]
    if not q_tokens:
        return []
    sw, sh = img.size
    ocr_scale = min(1.0, 1280.0 / float(max(1, sw)))
    gray_full = img.convert('L')
    gray = gray_full.resize((int(round(sw * ocr_scale)), int(round(sh * ocr_scale))), Image.Resampling.BILINEAR) if ocr_scale < 0.99 else gray_full
    if ocr_scale >= 0.99:
        ocr_scale = 1.0
    inv_scale = 1.0 / ocr_scale
    is_dark = ImageStat.Stat(gray).mean[0] < 128

    def match_words(words):
        words_sorted = sorted(words, key=lambda item: (round(item['cy'] / 12.0), item['x']))
        rows = []
        for w in words_sorted:
            placed = False
            for row in rows:
                if abs(w['cy'] - row[0]['cy']) <= max(14.0, row[0]['h'] * 0.85):
                    row.append(w)
                    placed = True
                    break
            if not placed:
                rows.append([w])
        hits = []
        n = len(q_tokens)
        for row in rows:
            row.sort(key=lambda item: item['x'])
            for i in range(len(row)):
                if i + n <= len(row):
                    span = row[i:i+n]
                    if any(span[k+1]['x'] - (span[k]['x'] + span[k]['w']) > 90 for k in range(len(span) - 1)):
                        continue
                    norms = [s['n'] for s in span]
                    exact = (norms == q_tokens)
                    partial = (not exact) and all(qt in sn for qt, sn in zip(q_tokens, norms))
                    if exact or partial:
                        x1 = min(s['x'] for s in span)
                        y1 = min(s['y'] for s in span)
                        x2 = max(s['x'] + s['w'] for s in span)
                        y2 = max(s['y'] + s['h'] for s in span)
                        hits.append({
                            'cx': int(round((x1 + x2) / 2.0)),
                            'cy': int(round((y1 + y2) / 2.0)),
                            'x': int(x1), 'y': int(y1), 'w': int(x2 - x1), 'h': int(y2 - y1),
                            'matched': ' '.join(s['t'] for s in span),
                            'exact': bool(exact),
                        })
        return hits

    hits = match_words(tesseract_words(ImageOps.invert(gray) if is_dark else gray, inv_scale))
    if not hits:
        hits = match_words(tesseract_words(gray if is_dark else ImageOps.invert(gray), inv_scale))
    if not hits:
        r_full = img.split()[0]
        r_scaled = r_full.resize((int(round(sw * ocr_scale)), int(round(sh * ocr_scale))), Image.Resampling.BILINEAR) if ocr_scale < 0.99 else r_full
        hits = match_words(tesseract_words(ImageOps.autocontrast(ImageOps.invert(r_scaled) if is_dark else r_scaled), inv_scale))

    def refine(x1, y1, x2, y2):
        w, h = img.size
        cx, cy = int(round((x1 + x2) / 2.0)), int(round((y1 + y2) / 2.0))
        samps = [img.getpixel((sx, sy)) for sx, sy in [(max(0, x1 - 4), cy), (min(w - 1, x2 + 4), cy), (cx, min(h - 1, y2 + 3))]]
        bg = tuple(int(sum(c[i] for c in samps) / len(samps)) for i in range(3))
        px_x = max(0, min(w - 1, x1 - 3))
        btn_top = max(0, y1 - 6)
        for yy in range(max(0, y1 - 2), max(0, y1 - 26), -1):
            p = img.getpixel((px_x, yy))
            if abs(p[0]-bg[0]) + abs(p[1]-bg[1]) + abs(p[2]-bg[2]) > 42:
                btn_top = yy + 1
                break
        btn_bot = min(h - 1, y2 + 6)
        for yy in range(min(h - 1, y2 + 2), min(h - 1, y2 + 26)):
            p = img.getpixel((px_x, yy))
            if abs(p[0]-bg[0]) + abs(p[1]-bg[1]) + abs(p[2]-bg[2]) > 42:
                btn_bot = yy - 1
                break
        bh = btn_bot - btn_top
        cy = int(round((btn_top + btn_bot) / 2.0)) if 20 <= bh <= 72 else min(h - 1, cy + 2)
        return cx, cy

    dedup = []
    for h in hits:
        if not any(abs(h['cx'] - d['cx']) <= 12 and abs(h['cy'] - d['cy']) <= 12 for d in dedup):
            h['cx'], h['cy'] = refine(h['x'], h['y'], h['x'] + h['w'], h['y'] + h['h'])
            dedup.append(h)
    return dedup

def encode_clean_jpeg_b64(img):
    sw, sh = img.size
    out = img.resize((1280, int(round(sh * (1280.0 / sw)))), Image.Resampling.BILINEAR) if sw > 1280 else img
    jbuf = io.BytesIO()
    out.save(jbuf, format='JPEG', quality=82)
    return base64.b64encode(jbuf.getvalue()).decode('ascii')

def encode_preview_jpeg(img, since_hash):
    thumb = img.resize((160, 90), Image.Resampling.BILINEAR)
    hval = hashlib.md5(thumb.tobytes()).hexdigest()
    if since_hash and since_hash == hval:
        return {'ok': True, 'unchanged': True, 'hash': hval}
    sw, sh = img.size
    if sw > 1280:
        img = img.resize((1280, int(round(sh * (1280.0 / sw)))), Image.Resampling.LANCZOS)
    jbuf = io.BytesIO()
    img.save(jbuf, format='JPEG', quality=85, subsampling=0, optimize=True)
    return {
        'ok': True,
        'unchanged': False,
        'hash': hval,
        'mime': 'image/jpeg',
        'data': base64.b64encode(jbuf.getvalue()).decode('ascii'),
    }

def encode_thumb_jpeg_b64(img):
    sw, sh = img.size
    tw = 256 if sw > 256 else sw
    th = max(1, int(round(sh * (tw / float(max(1, sw))))))
    t = img.resize((tw, th), Image.Resampling.BILINEAR)
    jbuf = io.BytesIO()
    t.save(jbuf, format='JPEG', quality=60)
    return base64.b64encode(jbuf.getvalue()).decode('ascii')

def _without_own(im_rgb, own):
    """The picture in grey, with Taskmaster's own moving light and cards blanked."""
    grey = im_rgb.convert('L')
    for x, y, w, h in own or []:
        grey.paste(0, (max(0, x), max(0, y), min(grey.width, x + w), min(grey.height, y + h)))
    return grey

def _compute_frame_luma_and_hash(im_rgb, own=None):
    tiny = _without_own(im_rgb, own).resize((64, 36), Image.Resampling.BILINEAR)
    raw_bytes = tiny.tobytes()
    return raw_bytes, hashlib.md5(raw_bytes).hexdigest()

def _local_action_crop_if_contained(sw, sh, luma_now, target_xy):
    global last_luma_64
    if last_luma_64 is None or target_xy is None or len(last_luma_64) != len(luma_now):
        return None
    tx, ty = int(target_xy[0]), int(target_xy[1])
    cw, ch = min(640, sw), min(420, sh)
    rx = max(0, min(sw - cw, tx - cw // 2))
    ry = max(0, min(sh - ch, ty - ch // 2))
    # Expand tolerance band by 1 grid cell around crop when checking outside changes.
    gx0 = max(0, int((rx / float(sw)) * 64) - 1)
    gy0 = max(0, int((ry / float(sh)) * 36) - 1)
    gx1 = min(64, int(((rx + cw) / float(sw)) * 64) + 1)
    gy1 = min(36, int(((ry + ch) / float(sh)) * 36) + 1)
    outside_diff = 0
    outside_cnt = 0
    inside_diff = 0
    inside_cnt = 0
    for y in range(36):
        row = y * 64
        for x in range(64):
            d = abs(luma_now[row + x] - last_luma_64[row + x])
            if gx0 <= x < gx1 and gy0 <= y < gy1:
                if d > 8:
                    inside_diff += 1
                inside_cnt += 1
            else:
                if d > 8:
                    outside_diff += 1
                outside_cnt += 1
    # If dialogs/navigation altered the outside screen (>1.5% cells changed outside crop), use full capture.
    if outside_cnt > 0 and (outside_diff / float(outside_cnt)) > 0.015:
        return None
    # If nothing changed anywhere, return None so caller sees frame_hash unchanged check.
    if inside_diff == 0:
        return None
    return [rx, ry, cw, ch]

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        png_path = req['png_path']
        mode = req.get('mode', 'grid_ocr')
        with open(png_path, 'rb') as f:
            raw = f.read()
        im_rgb = Image.open(io.BytesIO(raw)).convert('RGB')
        if mode == 'preview':
            resp = encode_preview_jpeg(im_rgb, req.get('since_hash'))
        elif mode == 'luma_hash':
            tiny = _without_own(im_rgb, req.get('own')).resize((32, 18), Image.Resampling.BILINEAR)
            resp = {'ok': True, 'luma': list(tiny.tobytes())}
        elif mode == 'find_text':
            resp = {'ok': True, 'matches': find_text_fast(im_rgb, req.get('query', ''))}
        else:
            region = req.get('region')
            want_clean = bool(req.get('want_clean', False))
            force_full = bool(req.get('force_full', False))
            hud_rect = req.get('hud_rect')
            action_target = req.get('action_target')
            sw_hdr, sh_hdr = im_rgb.size
            luma_64, frame_hash = _compute_frame_luma_and_hash(im_rgb, req.get('own'))
            if not region and not force_full and action_target:
                region = _local_action_crop_if_contained(sw_hdr, sh_hdr, luma_64, action_target)
            last_luma_64 = luma_64
            fut_clean = _pool.submit(encode_clean_jpeg_b64, im_rgb) if want_clean else None
            fut_thumb = _pool.submit(encode_thumb_jpeg_b64, im_rgb) if (region and action_target) else None
            if region:
                fut_grid = _pool.submit(draw_grid_jpeg, im_rgb, region, force_full)
                fut_ocr = _pool.submit(run_region_ocr, im_rgb, region, sw_hdr, sh_hdr, hud_rect)
                jpeg_b64, jpeg_len, sw, sh, out_w, out_h = fut_grid.result()
                words, elements_text = fut_ocr.result()
            else:
                fut_grid = _pool.submit(draw_grid_jpeg, im_rgb, None, force_full)
                fut_ocr = _pool.submit(run_fast_ocr, im_rgb, sw_hdr, sh_hdr, hud_rect)
                jpeg_b64, jpeg_len, sw, sh, out_w, out_h = fut_grid.result()
                words, elements_text = fut_ocr.result()
            resp = {
                'ok': True,
                'jpeg_b64': jpeg_b64,
                'jpeg_len': jpeg_len,
                'out_w': out_w,
                'out_h': out_h,
                'frame_hash': frame_hash,
                'used_region': region,
                'words': words,
                'elements_text': elements_text,
            }
            if fut_thumb is not None:
                resp['thumb_b64'] = fut_thumb.result()
            if fut_clean is not None:
                resp['clean_b64'] = fut_clean.result()
    except Exception as e:
        resp = {'ok': False, 'error': str(e)}
    sys.stdout.write(json.dumps(resp) + '\n')
    sys.stdout.flush()
"#;

fn vision_worker_call(raw_png: &[u8], mut req: Value) -> Option<Value> {
    use std::io::{BufRead as _, Write as _};

    let tmp_png = unique_tmp_png("tm-vis");
    std::fs::write(&tmp_png, raw_png).ok()?;
    if let Some(obj) = req.as_object_mut() {
        obj.insert("png_path".into(), json!(tmp_png.display().to_string()));
    }
    let payload = format!("{req}\n");

    let slot = VISION_WORKER.get_or_init(|| Mutex::new(None));
    let parsed: Option<Value> = {
        let mut guard = slot.lock().unwrap();
        let mut attempt = 0;
        let mut out_val = None;
        while attempt < 2 {
            attempt += 1;
            if guard.is_none()
                && let Ok(mut child) = Command::new(crate::computer_platform::find_python_executable())
                    .args(["-u", "-c", VISION_WORKER_SCRIPT])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                && let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take())
            {
                *guard = Some(VisionWorker {
                    _child: child,
                    stdin,
                    stdout: std::io::BufReader::new(stdout),
                });
            }
            let Some(worker) = guard.as_mut() else { break };
            if worker.stdin.write_all(payload.as_bytes()).is_err() || worker.stdin.flush().is_err() {
                *guard = None;
                continue;
            }
            let mut line = String::new();
            match worker.stdout.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    if let Ok(val) = serde_json::from_str::<Value>(&line) {
                        out_val = Some(val);
                        break;
                    }
                    *guard = None;
                }
                _ => {
                    *guard = None;
                }
            }
        }
        out_val
    };
    let _ = std::fs::remove_file(&tmp_png);
    let parsed = parsed?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(parsed)
}

fn preview_via_vision_worker(raw_png: &[u8], since_hash: Option<&str>) -> Option<WorkerPreviewResult> {
    let parsed = vision_worker_call(
        raw_png,
        json!({ "mode": "preview", "since_hash": since_hash }),
    )?;
    let hash = parsed.get("hash").and_then(Value::as_str)?.to_string();
    let unchanged = parsed.get("unchanged").and_then(Value::as_bool).unwrap_or(false);
    if unchanged {
        return Some(WorkerPreviewResult {
            mime: "image/jpeg".into(),
            data: None,
            hash,
            unchanged: true,
        });
    }
    let mime = parsed.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg").to_string();
    let data = parsed.get("data").and_then(Value::as_str)?.to_string();
    Some(WorkerPreviewResult {
        mime,
        data: Some(data),
        hash,
        unchanged: false,
    })
}

/// Render a crisp 0–1000 coordinate grid onto `raw_png` (compact 960px JPEG) AND run
/// fast downscaled single-pass OCR using a persistent warm Python worker daemon
/// (zero startup latency + frame-hash OCR cache skip).
fn annotate_grid_and_ocr(
    raw_bytes: &[u8],
    region: Option<(i64, i64, i64, i64)>,
    want_clean: bool,
    force_full: bool,
    action_target: Option<(i64, i64)>,
) -> Option<GridAndOcrResult> {
    let mut payload = json!({
        "mode": "grid_ocr",
        "region": region.map(|(x, y, w, h)| json!([x, y, w, h])),
        "want_clean": want_clean,
        "force_full": force_full,
        "action_target": action_target.map(|(x, y)| json!([x, y])),
    });
    if let Some((hx, hy, hw, hh)) = crate::desktop_overlay::active_hud_rect() {
        payload["hud_rect"] = json!([hx, hy, hw, hh]);
        payload["own"] = json!(own_overlay_rects());
    }
    let parsed = vision_worker_call(raw_bytes, payload)?;
    let jpeg_b64 = parsed.get("jpeg_b64")?.as_str()?.to_string();
    let jpeg_len = parsed
        .get("jpeg_len")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or_else(|| (jpeg_b64.len() * 3) / 4);
    let out_w = parsed.get("out_w").and_then(Value::as_u64).unwrap_or(1280) as u32;
    let out_h = parsed.get("out_h").and_then(Value::as_u64).unwrap_or(720) as u32;
    let frame_hash = parsed
        .get("frame_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thumb_b64 = parsed.get("thumb_b64").and_then(Value::as_str).map(str::to_string);
    let used_region = parsed.get("used_region").and_then(Value::as_array).and_then(|arr| {
        if arr.len() == 4 {
            Some((
                arr[0].as_i64()?,
                arr[1].as_i64()?,
                arr[2].as_i64()?,
                arr[3].as_i64()?,
            ))
        } else {
            None
        }
    });
    let clean_b64 = parsed.get("clean_b64").and_then(Value::as_str).map(str::to_string);
    let mut words = Vec::new();
    if let Some(arr) = parsed.get("words").and_then(Value::as_array) {
        for item in arr {
            let (Some(text), Some(norm), Some(x), Some(y), Some(w), Some(h), Some(cy)) = (
                item.get("t").and_then(Value::as_str),
                item.get("n").and_then(Value::as_str),
                item.get("x").and_then(Value::as_i64),
                item.get("y").and_then(Value::as_i64),
                item.get("w").and_then(Value::as_i64),
                item.get("h").and_then(Value::as_i64),
                item.get("cy").and_then(Value::as_f64),
            ) else {
                continue;
            };
            words.push(CachedOcrWord {
                text: text.to_string(),
                norm: norm.to_string(),
                x,
                y,
                w,
                h,
                cy,
            });
        }
    }
    let elements_text = parsed
        .get("elements_text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(GridAndOcrResult {
        jpeg_b64,
        jpeg_len,
        out_w,
        out_h,
        frame_hash,
        thumb_b64,
        used_region,
        clean_b64,
        words,
        elements_text,
    })
}

/// macOS `screencapture` still pops the floating thumbnail (and, on some releases, the
/// shutter) when `-x` is the only flag. CoreGraphics grabs the display with none of that.
#[cfg(target_os = "macos")]
fn macos_cg_capture(path: &str) -> bool {
    use std::ffi::c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayCreateImage(display_id: u32) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            buf_len: isize,
            is_directory: u8,
        ) -> *mut c_void;
        fn CFStringCreateWithCString(allocator: *const c_void, c_str: *const u8, encoding: u32) -> *mut c_void;
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageDestinationCreateWithURL(
            url: *mut c_void,
            type_: *mut c_void,
            count: usize,
            options: *const c_void,
        ) -> *mut c_void;
        fn CGImageDestinationAddImage(dest: *mut c_void, image: *mut c_void, properties: *const c_void) -> bool;
        fn CGImageDestinationFinalize(dest: *mut c_void) -> bool;
    }
    const UTF8: u32 = 0x0800_0100;
    unsafe {
        let image = CGDisplayCreateImage(CGMainDisplayID());
        if image.is_null() {
            return false;
        }
        let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as isize, 0);
        let kind = CFStringCreateWithCString(std::ptr::null(), b"public.png\0".as_ptr(), UTF8);
        let dest = if url.is_null() || kind.is_null() {
            std::ptr::null_mut()
        } else {
            CGImageDestinationCreateWithURL(url, kind, 1, std::ptr::null())
        };
        let ok = !dest.is_null()
            && CGImageDestinationAddImage(dest, image, std::ptr::null())
            && CGImageDestinationFinalize(dest);
        if !dest.is_null() {
            CFRelease(dest);
        }
        if !url.is_null() {
            CFRelease(url);
        }
        if !kind.is_null() {
            CFRelease(kind);
        }
        CGImageRelease(image);
        ok && std::path::Path::new(path).is_file()
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_cg_capture(_path: &str) -> bool {
    false
}

/// `-x` skips the shutter sound. `show-thumbnail` is forced off for this one shot so
/// macOS does not leave the floating preview in the corner, then the previous value
/// is put back. Held across the call so two captures cannot restore the pref mid-shot.
fn macos_screencapture(path: &str) -> std::io::Result<std::process::ExitStatus> {
    if macos_cg_capture(path) {
        return Command::new("sh").args(["-c", "exit 0"]).status();
    }
    static PREF_LOCK: Mutex<()> = Mutex::new(());
    let _guard = PREF_LOCK.lock().unwrap();
    let prior = Command::new("defaults")
        .args(["read", "com.apple.screencapture", "show-thumbnail"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let already_off = matches!(prior.as_deref(), Some("0") | Some("false"));
    if !already_off {
        let _ = Command::new("defaults")
            .args(["write", "com.apple.screencapture", "show-thumbnail", "-bool", "false"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let status = make_cmd("screencapture").args(["-x", path]).stdin(Stdio::null()).status();
    if !already_off {
        let restore: &[&str] = if prior.is_none() {
            &["delete", "com.apple.screencapture", "show-thumbnail"]
        } else {
            &["write", "com.apple.screencapture", "show-thumbnail", "-bool", "true"]
        };
        let _ = Command::new("defaults")
            .args(restore)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    status
}

fn capture_screen_bytes(backend: &str) -> anyhow::Result<Vec<u8>> {
    if backend == "xdg-desktop-portal" {
        // Do not fall back to `scrot` here: on Wayland that captures a black X11 frame,
        // and the Screenshot portal flashes. The helper either returns a silent frame
        // or an error.
        capture_screen_portal().and_then(seen_or_error)
    } else {
        for attempt in 0..2 {
            let path: PathBuf = unique_tmp_png("tm-screen");
            let path_str = path.display().to_string();
            if backend == "powershell-gdi" {
                crate::computer_platform::windows_capture_screenshot(&path)?;
            } else {
                let status = match backend {
                    "screencapture" => macos_screencapture(&path_str),
                    "grim" => make_cmd("grim").arg(&path_str).status(),
                    "scrot" => make_cmd("scrot").args(["-o", &path_str]).status(),
                    "gnome-screenshot" => make_cmd("gnome-screenshot").args(["-f", &path_str]).status(),
                    "import" => make_cmd("import").args(["-window", "root", &path_str]).status(),
                    other => bail!("unsupported screenshot backend `{other}`"),
                }
                .with_context(|| format!("could not run `{backend}`"))?;
                if !status.success() {
                    let _ = std::fs::remove_file(&path);
                    bail!("`{backend}` exited with {status}");
                }
            }
            let bytes = std::fs::read(&path).context("could not read captured screenshot")?;
            let _ = std::fs::remove_file(&path);
            let valid_png = bytes.len() > 64 && bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]);
            if valid_png || attempt == 1 {
                return seen_or_error(bytes);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        bail!("screenshot capture returned an incomplete image")
    }
}

fn capture_screen(backend: &str) -> anyhow::Result<(String, String)> {
    let bytes = capture_screen_bytes(backend)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let dims = image_dimensions(&bytes)
        .map(|(w, h)| {
            crate::wayland_input::record_screen_dims(w, h);
            record_capture_coord_space(w, h, w, h);
            format!("screen: {w}x{h} ")
        })
        .unwrap_or_default();
    let cursor = get_cursor_pos().unwrap_or_else(|_| "cursor: unknown".into());
    let info = format!("Captured screen via {backend} ({dims}{} bytes). {cursor}", bytes.len());
    *seen().raw.lock().unwrap() = Some(bytes);
    *seen().shot.lock().unwrap() = Some((b64.clone(), info.clone()));
    clear_cached_ocr();
    seen().stale.store(false, Ordering::Relaxed);
    record_capture_time();
    Ok((b64, info))
}

fn capture_screen_for_agent(
    backend: &str,
    region: Option<(i64, i64, i64, i64)>,
) -> anyhow::Result<AgentShot> {
    capture_screen_for_agent_opts(backend, region, false, None)
}

/// Capture desktop screen for an agent: caches clean image for the UI, skips unchanged full
/// frames (with brief wait-and-retry so slow page transitions settle), supports localized post-action
/// region crops + thumbnails, and records exact `{image_w, image_h, screen_w, screen_h, scale}` metadata.
fn capture_screen_for_agent_opts(
    backend: &str,
    region: Option<(i64, i64, i64, i64)>,
    force_full: bool,
    action_target: Option<(i64, i64)>,
) -> anyhow::Result<AgentShot> {
    let mut raw_bytes = capture_screen_bytes_fast(backend)?;
    let in_virtual = crate::virtual_desktop::active_virtual_display().is_some();
    if in_virtual && is_black_frame(&raw_bytes) {
        bail!(EMPTY_BOT_SCREEN);
    }
    let scale = detect_session_scale(in_virtual);
    let own_rects = own_overlay_rects();
    let mut cur_luma = crate::preview_codec::fast_luma_thumb_32x18(&raw_bytes, &own_rects);

    // Pre-OCR native unchanged-frame short-circuit: avoids running 0.3-2.8s OCR twice on static frames.
    if region.is_none()
        && !force_full
        && let Some(ref luma) = cur_luma
    {
        let prev_luma = seen().agent_luma_thumb.lock().unwrap().clone();
        if prev_luma.as_deref() == Some(luma.as_slice()) {
            std::thread::sleep(std::time::Duration::from_millis(160));
            if let Ok(retry_bytes) = capture_screen_bytes_fast(backend) {
                let retry_luma = crate::preview_codec::fast_luma_thumb_32x18(&retry_bytes, &own_rects);
                if retry_luma.as_deref() == prev_luma.as_deref() {
                    let space = last_coord_space();
                    seen().stale.store(false, Ordering::Relaxed);
                    record_capture_time();
                    return Ok(AgentShot {
                        images: Vec::new(),
                        text: format!(
                            "No visual change since previous frame (image: {}x{}, screen: {}x{}, scale: {scale:.2}x). Pass `full: true` if you want a fresh frame.",
                            space.image_w, space.image_h, space.screen_w, space.screen_h
                        ),
                    });
                }
                raw_bytes = retry_bytes;
                cur_luma = retry_luma;
            }
        }
    }

    let mut res_opt = annotate_grid_and_ocr(&raw_bytes, region, !raw_bytes.starts_with(b"\x89PNG\r\n\x1a\n"), force_full, action_target);

    // Skip unchanged full frames cleanly — but retry once after 160ms so slow page transitions aren't missed.
    if region.is_none()
        && !force_full
        && let Some(ref res) = res_opt
        && !res.frame_hash.is_empty()
    {
        let prev_hash = seen().agent_frame_hash
            .lock()
            .unwrap()
            .clone();
        if prev_hash.as_deref() == Some(res.frame_hash.as_str()) {
            std::thread::sleep(std::time::Duration::from_millis(160));
            if let Ok(retry_bytes) = capture_screen_bytes_fast(backend)
                && let Some(retry_res) = annotate_grid_and_ocr(
                    &retry_bytes,
                    region,
                    !retry_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                    force_full,
                    action_target,
                )
            {
                raw_bytes = retry_bytes;
                let still_same = prev_hash.as_deref() == Some(retry_res.frame_hash.as_str());
                res_opt = Some(retry_res);
                if still_same {
                    let space = last_coord_space();
                    seen().stale.store(false, Ordering::Relaxed);
                    record_capture_time();
                    return Ok(AgentShot {
                        images: Vec::new(),
                        text: format!(
                            "No visual change since previous frame (image: {}x{}, screen: {}x{}, scale: {scale:.2}x). Pass `full: true` if you want a fresh frame.",
                            space.image_w, space.image_h, space.screen_w, space.screen_h
                        ),
                    });
                }
            }
        }
    }

    let is_png = raw_bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let (sw, sh) = image_dimensions(&raw_bytes).unwrap_or((1920, 1080));
    crate::wayland_input::record_screen_dims(sw, sh);
    let dims = format!("screen: {sw}x{sh} ");
    let cursor = get_cursor_pos().unwrap_or_else(|_| "cursor: unknown".into());
    let clean_info = format!("Captured screen via {backend} ({dims}{} bytes). {cursor}", raw_bytes.len());
    *seen().raw.lock().unwrap() = Some(raw_bytes.clone());
    seen().stale.store(false, Ordering::Relaxed);
    record_capture_time();

    if let Some(clean_j) = res_opt.as_ref().and_then(|r| r.clean_b64.clone()) {
        *seen().shot.lock().unwrap() = Some((clean_j, clean_info.clone()));
    } else if let Some(prev) = crate::preview_codec::encode_preview_fallback(&raw_bytes, None).and_then(|p| p.data) {
        *seen().shot.lock().unwrap() = Some((prev, clean_info.clone()));
    } else if is_png {
        let clean_b64 = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);
        *seen().shot.lock().unwrap() = Some((clean_b64, clean_info.clone()));
    }
    if cur_luma.is_some() {
        *seen().agent_luma_thumb.lock().unwrap() = cur_luma;
    }

    let (images, encoded_len, elements_text, out_w, out_h, used_region) = match res_opt {
        Some(res) => {
            if !res.words.is_empty() {
                set_cached_ocr(res.words);
            } else {
                clear_cached_ocr();
            }
            if !res.frame_hash.is_empty() {
                *seen().agent_frame_hash.lock().unwrap() = Some(res.frame_hash);
            }
            let space = ScreenCoordSpace {
                image_w: res.out_w,
                image_h: res.out_h,
                screen_w: sw,
                screen_h: sh,
                scale,
            };
            *seen().space.lock().unwrap() = Some(space);
            let mut imgs = vec![(res.jpeg_b64, "image/jpeg")];
            if let Some(thumb) = res.thumb_b64 {
                imgs.push((thumb, "image/jpeg"));
            }
            (imgs, res.jpeg_len, res.elements_text, res.out_w, res.out_h, res.used_region)
        }
        None => {
            clear_cached_ocr();
            let space = ScreenCoordSpace {
                image_w: sw,
                image_h: sh,
                screen_w: sw,
                screen_h: sh,
                scale,
            };
            *seen().space.lock().unwrap() = Some(space);
            if is_png {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);
                (vec![(b64, "image/png")], raw_bytes.len(), String::new(), sw, sh, region)
            } else {
                bail!("Vision worker failed to encode screen frame");
            }
        }
    };
    let win_ctx = if crate::virtual_desktop::active_virtual_display().is_none() {
        crate::wayland_input::active_window_summary()
            .map(|s| format!("\n{s}"))
            .unwrap_or_default()
    } else {
        "\nThis is your own private computer, not the person's real screen.".into()
    };
    let space_note = format!(
        "Coordinates are in {out_w}x{out_h} image (screen: {sw}x{sh}, scale: {scale:.2}x); send 0–1000 normalized (default) or image pixels with coord_space:'image'."
    );
    let eff_region = used_region.or(region);
    let grid_note = if let Some((x, y, w, h)) = eff_region {
        let thumb_note = if images.len() > 1 { " + full-screen thumbnail" } else { "" };
        if elements_text.is_empty() {
            format!("Focused region ({x},{y} {w}x{h} px{thumb_note}, 50-unit 0–1000 grid). {space_note}{win_ctx}")
        } else {
            format!(
                "Focused region ({x},{y} {w}x{h} px{thumb_note}, 50-unit 0–1000 grid). {space_note}{win_ctx}\nVisible UI elements (exact 0–1000 full-screen coordinates):\n{elements_text}"
            )
        }
    } else if !elements_text.is_empty() {
        format!(
            "Compact {}KB JPEG ({space_note}).{win_ctx}\nVisible UI elements (exact 0–1000 coordinates — pass directly to click(x,y) or batch; skip read_file unless visual layout is ambiguous):\n{elements_text}",
            encoded_len / 1024
        )
    } else {
        format!(
            "Compact {}KB JPEG ({space_note}).{win_ctx}\nPrefer computer_act(action='click_text', text='...', wait_after=1.0, capture_after=true) or pass 0–1000 coordinates to click(x,y).",
            encoded_len / 1024
        )
    };
    Ok(AgentShot {
        images,
        text: format!("{clean_info} {grid_note}"),
    })
}

fn parse_ocr_matches(arr: &[Value], query: &str) -> Vec<OcrMatch> {
    let mut matches = Vec::new();
    for item in arr {
        if let (Some(cx), Some(cy), Some(x), Some(y), Some(w), Some(h)) = (
            item.get("cx").and_then(Value::as_i64),
            item.get("cy").and_then(Value::as_i64),
            item.get("x").and_then(Value::as_i64),
            item.get("y").and_then(Value::as_i64),
            item.get("w").and_then(Value::as_i64),
            item.get("h").and_then(Value::as_i64),
        ) {
            matches.push(OcrMatch {
                cx,
                cy,
                x,
                y,
                w,
                h,
                matched: item.get("matched").and_then(Value::as_str).unwrap_or(query).to_string(),
                exact: item.get("exact").and_then(Value::as_bool).unwrap_or(false),
            });
        }
    }
    matches
}

#[derive(Debug, Clone)]
struct OcrMatch {
    cx: i64,
    cy: i64,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    matched: String,
    exact: bool,
}

/// Locate exact pixel bounding boxes of `query` on a PNG screenshot using the warm persistent
/// vision worker (1280px downscaled PPM -> Tesseract, ~0.35s) with cold subprocess fallback.
fn ocr_find_text(raw_png: &[u8], query: &str) -> anyhow::Result<Vec<OcrMatch>> {
    if !query.trim().is_empty()
        && let Some(parsed) = vision_worker_call(raw_png, json!({ "mode": "find_text", "query": query.trim() }))
        && let Some(arr) = parsed.get("matches").and_then(Value::as_array)
    {
        return Ok(parse_ocr_matches(arr, query));
    }
    const SCRIPT: &str = r#"
import io, json, re, subprocess, sys
from PIL import Image, ImageOps, ImageStat

raw = sys.stdin.buffer.read()
query = sys.argv[1].strip()
if not query:
    print("[]")
    sys.exit(0)

def norm(s):
    return re.sub(r'[^a-z0-9]+', '', s.lower())

q_tokens = [norm(t) for t in query.split() if norm(t)]
q_joined = ' '.join(q_tokens)
if not q_tokens:
    print("[]")
    sys.exit(0)

img = Image.open(io.BytesIO(raw)).convert('RGB')
gray = img.convert('L')
is_dark = ImageStat.Stat(gray).mean[0] < 128

def run_ocr(im):
    buf = io.BytesIO()
    im.save(buf, format='PNG')
    p = subprocess.run(
        ['tesseract', 'stdin', 'stdout', '--psm', '11', 'tsv'],
        input=buf.getvalue(),
        capture_output=True,
    )
    words = []
    if p.returncode != 0:
        return words
    for line in p.stdout.decode('utf-8', 'ignore').splitlines()[1:]:
        cols = line.split('\t')
        if len(cols) < 12:
            continue
        txt = cols[11].strip()
        if not txt:
            continue
        nt = norm(txt)
        if not nt:
            continue
        try:
            left, top, w, h = int(cols[6]), int(cols[7]), int(cols[8]), int(cols[9])
        except ValueError:
            continue
        if w <= 0 or h <= 0:
            continue
        words.append({
            'text': txt,
            'norm': nt,
            'x': left,
            'y': top,
            'w': w,
            'h': h,
            'cy': top + h / 2.0,
        })
    return words

def match_words(words):
    # Group words into visual rows (within +-14px vertical center) sorted left-to-right
    words_sorted = sorted(words, key=lambda item: (round(item['cy'] / 12.0), item['x']))
    rows = []
    for w in words_sorted:
        placed = False
        for row in rows:
            if abs(w['cy'] - row[0]['cy']) <= max(14.0, row[0]['h'] * 0.85):
                row.append(w)
                placed = True
                break
        if not placed:
            rows.append([w])
    hits = []
    n = len(q_tokens)
    for row in rows:
        row.sort(key=lambda item: item['x'])
        for i in range(len(row)):
            if i + n <= len(row):
                span = row[i:i+n]
                # Ensure words belong to the same UI element (no huge horizontal gap > 90px)
                contiguous = True
                for k in range(len(span) - 1):
                    gap = span[k+1]['x'] - (span[k]['x'] + span[k]['w'])
                    if gap > 90:
                        contiguous = False
                        break
                if not contiguous:
                    continue
                norms = [s['norm'] for s in span]
                exact = (norms == q_tokens)
                partial = (not exact) and all(qt in sn for qt, sn in zip(q_tokens, norms))
                if exact or partial:
                    x1 = min(s['x'] for s in span)
                    y1 = min(s['y'] for s in span)
                    x2 = max(s['x'] + s['w'] for s in span)
                    y2 = max(s['y'] + s['h'] for s in span)
                    hits.append({
                        'cx': int(round((x1 + x2) / 2.0)),
                        'cy': int(round((y1 + y2) / 2.0)),
                        'x': int(x1),
                        'y': int(y1),
                        'w': int(x2 - x1),
                        'h': int(y2 - y1),
                        'matched': ' '.join(s['text'] for s in span),
                        'exact': bool(exact),
                    })
    return hits

# Pass 1: invert if dark theme so Tesseract reads light text on dark background crisply
primary = ImageOps.invert(gray) if is_dark else gray
hits = match_words(run_ocr(primary))
# Pass 2: fallback to opposite polarity (handles light modal on dark page, or colored buttons)
if not hits:
    alt = gray if is_dark else ImageOps.invert(gray)
    hits = match_words(run_ocr(alt))
# Pass 3: high-contrast red/colored button boost (e.g. GitHub red Danger Zone button text on dark bg)
if not hits:
    r, g, b = img.split()
    max_ch = Image.fromarray(
        bytes(max(rv, gv, bv) for rv, gv, bv in zip(r.tobytes(), g.tobytes(), b.tobytes()))
    ) if False else ImageOps.autocontrast(ImageOps.invert(r) if is_dark else r)
    hits = match_words(run_ocr(max_ch))

def refine_button_center(rgb_img, x1, y1, x2, y2):
    """Expand from a text box to detect a surrounding padded button container so the click
    lands in the exact vertical & horizontal center of the button rather than on its top edge."""
    w, h = rgb_img.size
    cx = int(round((x1 + x2) / 2.0))
    cy = int(round((y1 + y2) / 2.0))
    # Sample background color just inside the padded button (2px below text bottom or 2px left of text)
    bg_samples = []
    for sx, sy in [(max(0, x1 - 4), cy), (min(w - 1, x2 + 4), cy), (cx, min(h - 1, y2 + 3))]:
        bg_samples.append(rgb_img.getpixel((sx, sy)))
    bg = tuple(int(sum(c[i] for c in bg_samples) / len(bg_samples)) for i in range(3))

    def dist(p1, p2):
        return abs(p1[0] - p2[0]) + abs(p1[1] - p2[1]) + abs(p1[2] - p2[2])

    # Scan vertically from just above/below the text to find the top & bottom edges of the button box
    btn_top = y1
    for yy in range(max(0, y1 - 2), max(0, y1 - 26), -1):
        p = rgb_img.getpixel((max(0, min(w - 1, x1 - 3)), yy))
        if dist(p, bg) > 42:
            btn_top = yy + 1
            break
    else:
        btn_top = max(0, y1 - 6)

    btn_bottom = y2
    for yy in range(min(h - 1, y2 + 2), min(h - 1, y2 + 26)):
        p = rgb_img.getpixel((max(0, min(w - 1, x1 - 3)), yy))
        if dist(p, bg) > 42:
            btn_bottom = yy - 1
            break
    else:
        btn_bottom = min(h - 1, y2 + 6)

    bh = btn_bottom - btn_top
    if 20 <= bh <= 72:
        cy = int(round((btn_top + btn_bottom) / 2.0))
    else:
        # Optical baseline nudge: Tesseract tight text boxes bias slightly toward ascenders (top)
        cy = min(h - 1, int(round((y1 + y2) / 2.0)) + 2)
    return cx, cy

# Deduplicate near-identical hits and refine centers into true button vertical middle
dedup = []
for h in hits:
    if not any(abs(h['cx'] - d['cx']) <= 12 and abs(h['cy'] - d['cy']) <= 12 for d in dedup):
        rcx, rcy = refine_button_center(img, h['x'], h['y'], h['x'] + h['w'], h['y'] + h['h'])
        h['cx'] = rcx
        h['cy'] = rcy
        dedup.append(h)

print(json.dumps(dedup))
"#;
    let mut child = Command::new(crate::computer_platform::find_python_executable())
        .args(["-c", SCRIPT, query])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not spawn OCR helper")?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write as _;
        let _ = stdin.write_all(raw_png);
    }
    let out = child.wait_with_output().context("OCR helper failed")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("OCR failed: {stderr}");
    }
    let arr: Vec<Value> = serde_json::from_slice(&out.stdout).context("invalid OCR JSON")?;
    let mut matches = Vec::new();
    for item in arr {
        if let (Some(cx), Some(cy), Some(x), Some(y), Some(w), Some(h)) = (
            item.get("cx").and_then(Value::as_i64),
            item.get("cy").and_then(Value::as_i64),
            item.get("x").and_then(Value::as_i64),
            item.get("y").and_then(Value::as_i64),
            item.get("w").and_then(Value::as_i64),
            item.get("h").and_then(Value::as_i64),
        ) {
            matches.push(OcrMatch {
                cx,
                cy,
                x,
                y,
                w,
                h,
                matched: item.get("matched").and_then(Value::as_str).unwrap_or(query).to_string(),
                exact: item.get("exact").and_then(Value::as_bool).unwrap_or(false),
            });
        }
    }
    Ok(matches)
}

fn norm_ocr_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Instant (<1ms) in-Rust lookup against the cached OCR word index produced during the last
/// `capture_screen_for_agent` call — avoids spawning Python/Tesseract again on hits.
fn match_cached_ocr_words(words: &[CachedOcrWord], query: &str) -> Vec<OcrMatch> {
    let q_tokens: Vec<String> = query
        .split_whitespace()
        .map(norm_ocr_token)
        .filter(|t| !t.is_empty())
        .collect();
    if q_tokens.is_empty() || words.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<&CachedOcrWord> = words.iter().collect();
    sorted.sort_by(|a, b| {
        let ra = (a.cy / 12.0).round() as i64;
        let rb = (b.cy / 12.0).round() as i64;
        ra.cmp(&rb).then(a.x.cmp(&b.x))
    });
    let mut rows: Vec<Vec<&CachedOcrWord>> = Vec::new();
    for w in sorted {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| (w.cy - r[0].cy).abs() <= (r[0].h as f64 * 0.85).max(14.0))
        {
            row.push(w);
        } else {
            rows.push(vec![w]);
        }
    }
    let n = q_tokens.len();
    let mut hits: Vec<OcrMatch> = Vec::new();
    for mut row in rows {
        row.sort_by_key(|w| w.x);
        if row.len() < n {
            continue;
        }
        for i in 0..=(row.len() - n) {
            let span = &row[i..i + n];
            let mut contiguous = true;
            for k in 0..(n - 1) {
                let gap = span[k + 1].x - (span[k].x + span[k].w);
                if gap > 90 {
                    contiguous = false;
                    break;
                }
            }
            if !contiguous {
                continue;
            }
            let exact = span.iter().zip(&q_tokens).all(|(s, qt)| s.norm == *qt);
            let partial = !exact && span.iter().zip(&q_tokens).all(|(s, qt)| s.norm.contains(qt.as_str()));
            if exact || partial {
                let x1 = span.iter().map(|s| s.x).min().unwrap();
                let y1 = span.iter().map(|s| s.y).min().unwrap();
                let x2 = span.iter().map(|s| s.x + s.w).max().unwrap();
                let y2 = span.iter().map(|s| s.y + s.h).max().unwrap();
                let cx = ((x1 + x2) as f64 / 2.0).round() as i64;
                let cy = ((y1 + y2) as f64 / 2.0).round() as i64 + 2;
                let matched = span.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
                if !hits.iter().any(|h| (h.cx - cx).abs() <= 12 && (h.cy - cy).abs() <= 12) {
                    hits.push(OcrMatch {
                        cx,
                        cy,
                        x: x1,
                        y: y1,
                        w: x2 - x1,
                        h: y2 - y1,
                        matched,
                        exact,
                    });
                }
            }
        }
    }
    hits
}

fn capture_fresh_raw_screenshot(settle_ms: u64) -> anyhow::Result<Vec<u8>> {
    if settle_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(settle_ms));
    }
    let backend = detect_screenshot_backend()
        .context("no screenshot backend available for OCR grounding")?;
    let raw = capture_screen_bytes_fast(&backend)?;
    let dims = image_dimensions(&raw)
        .map(|(w, h)| {
            crate::wayland_input::record_screen_dims(w, h);
            format!("screen: {w}x{h} ")
        })
        .unwrap_or_default();
    let info = format!("Captured fresh OCR frame via {backend} ({dims}{} bytes).", raw.len());
    *seen().raw.lock().unwrap() = Some(raw.clone());
    if raw.starts_with(b"\x89PNG\r\n\x1a\n") {
        let clean_b64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        *seen().shot.lock().unwrap() = Some((clean_b64, info));
    } else if let Some(prev) = crate::preview_codec::encode_preview_fallback(&raw, None).and_then(|p| p.data) {
        *seen().shot.lock().unwrap() = Some((prev, info));
    }
    clear_cached_ocr();
    seen().stale.store(false, Ordering::Relaxed);
    record_capture_time();
    Ok(raw)
}

/// Returns `(png_bytes, was_cached)`.
fn ensure_raw_screenshot() -> anyhow::Result<(Vec<u8>, bool)> {
    if !seen().stale.load(Ordering::Relaxed)
        && let Some(raw) = last_capture_raw()
    {
        return Ok((raw, true));
    }
    // Screen changed since the last screenshot — capture a fresh frame so OCR never uses
    // stale coordinates from a minimized or previous window.
    Ok((capture_fresh_raw_screenshot(150)?, false))
}

/// Run OCR lookup: first tries instant (<1ms) in-Rust match against cached OCR words,
/// then falls back to multi-pass Python OCR, and auto-refreshes once if a cached frame
/// returned zero matches and is older than 1.5s.
fn ocr_find_non_overlay_with_retry(query: &str) -> anyhow::Result<Vec<OcrMatch>> {
    if !seen().stale.load(Ordering::Relaxed)
        && let Some(cached_words) = get_cached_ocr()
    {
        let fast_hits = filter_non_overlay_matches(match_cached_ocr_words(&cached_words, query));
        if !fast_hits.is_empty() {
            return Ok(fast_hits);
        }
    }
    let (raw, was_cached) = ensure_raw_screenshot()?;
    let matches = filter_non_overlay_matches(ocr_find_text(&raw, query)?);
    if !matches.is_empty() || !was_cached || last_capture_age_ms() < 1_500 {
        return Ok(matches);
    }
    crate::log::note(&format!(
        "computer: ocr 0 matches for `{query}` on cached frame; capturing fresh screenshot"
    ));
    let fresh = capture_fresh_raw_screenshot(120)?;
    Ok(filter_non_overlay_matches(ocr_find_text(&fresh, query)?))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LumaVerification {
    pub screen_changed: bool,
    pub changed_ratio: f64,
    pub mean_luma_delta: f64,
}

/// Compare two downscaled luma grids captured before and after a desktop action.
/// Flags `screen_changed = true` if either >= 0.8% of grid cells shifted by >= 12 luma
/// units (catching focused buttons, text insertion, caret/menu changes) or the whole-frame
/// mean delta is >= 1.5.
pub(crate) fn compute_luma_change_ratio(before: &[u8], after: &[u8]) -> Option<LumaVerification> {
    if before.is_empty() || before.len() != after.len() {
        return None;
    }
    let mut sum_diff: u64 = 0;
    let mut changed_cells: usize = 0;
    for (&a, &b) in before.iter().zip(after.iter()) {
        let diff = (a as i32 - b as i32).unsigned_abs();
        sum_diff += diff as u64;
        if diff >= 12 {
            changed_cells += 1;
        }
    }
    let total = before.len() as f64;
    let changed_ratio = changed_cells as f64 / total;
    let mean_luma_delta = sum_diff as f64 / total;
    let screen_changed = changed_ratio >= 0.008 || mean_luma_delta >= 1.5;
    Some(LumaVerification {
        screen_changed,
        changed_ratio,
        mean_luma_delta,
    })
}

/// Query Linux AT-SPI2 directly over session D-Bus (for X11 desktops where the Wayland
/// RemoteDesktop portal helper is not used). Returns a concise UI tree string or matches.
#[cfg(target_os = "linux")]
fn query_linux_atspi_x11(mode: &str, query: &str, app_hint: &str) -> anyhow::Result<Value> {
    if !has_bin("python3") {
        bail!("python3 not installed for AT-SPI2 query");
    }
    const SCRIPT: &str = r#"
import json, sys
mode, query, app_hint = sys.argv[1], sys.argv[2].lower(), sys.argv[3].lower()
try:
    import pyatspi
except Exception as exc:
    print(json.dumps({"ok": False, "error": f"pyatspi unavailable: {exc}"}))
    sys.exit(0)
desktop = pyatspi.Registry.getDesktop(0)
items = []
def walk(node, app_name, depth=0):
    if depth > 9 or len(items) >= 120:
        return
    try:
        role = node.getRoleName()
        name = (node.name or "").strip()
        if name and role in ("push button", "menu item", "text", "entry", "link", "page tab", "check box", "radio button", "toggle button", "list item", "combo box", "label"):
            try:
                comp = node.queryComponent()
                ext = comp.getExtents(pyatspi.DESKTOP_COORDS)
                if ext.width >= 2 and ext.height >= 2:
                    px = int(ext.x + ext.width / 2)
                    py = int(ext.y + ext.height / 2)
                    if mode == "find":
                        if query in name.lower():
                            items.append({"app": app_name, "role": role, "name": name[:120], "px": px, "py": py})
                    else:
                        items.append({"app": app_name, "role": role, "name": name[:120], "px": px, "py": py})
            except Exception:
                pass
        for i in range(min(node.childCount, 40)):
            walk(node.getChildAtIndex(i), app_name, depth + 1)
    except Exception:
        return
for i in range(min(desktop.childCount, 24)):
    try:
        app = desktop.getChildAtIndex(i)
        aname = (app.name or "").strip()
        if app_hint and app_hint not in aname.lower():
            continue
        walk(app, aname, 0)
    except Exception:
        continue
print(json.dumps({"ok": True, "items": items}))
"#;
    let out = Command::new("python3")
        .args(["-c", SCRIPT, mode, query, app_hint])
        .output()
        .context("failed to run AT-SPI2 python3 helper")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: Value = serde_json::from_str(stdout.trim()).context("invalid JSON from AT-SPI2 helper")?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = parsed.get("error").and_then(Value::as_str).unwrap_or("AT-SPI2 query failed");
        bail!("{err}");
    }
    Ok(parsed)
}

#[cfg(not(target_os = "linux"))]
fn query_linux_atspi_x11(_mode: &str, _query: &str, _app_hint: &str) -> anyhow::Result<Value> {
    bail!("AT-SPI2 is only available on Linux desktops")
}

fn own_overlay_rects() -> Vec<[i64; 4]> {
    let (w, h) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
    crate::desktop_overlay::own_rects(w.into(), h.into())
}

fn sample_luma_vec(backend: &str) -> Option<Vec<u8>> {
    let bytes = capture_screen_bytes_fast(backend).ok()?;
    let own = own_overlay_rects();
    if let Some(native) = crate::preview_codec::fast_luma_thumb_32x18(&bytes, &own) {
        return Some(native);
    }
    let parsed = vision_worker_call(&bytes, json!({ "mode": "luma_hash", "own": own }))?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    parsed
        .get("luma")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as u8)).collect())
}

/// Wait until two consecutive downscaled desktop frames ~120ms apart stabilize
/// (mean luma delta <= 1.8), stopping early on fast screens or capping at `max_ms`.
fn wait_until_visually_settled(max_ms: u64) -> u64 {
    let Some(backend) = detect_screenshot_backend() else {
        std::thread::sleep(std::time::Duration::from_millis(max_ms.min(600)));
        return max_ms.min(600);
    };
    let start = std::time::Instant::now();
    let max_dur = std::time::Duration::from_millis(max_ms.clamp(110, 8000));
    let Some(mut prev) = sample_luma_vec(&backend) else {
        std::thread::sleep(std::time::Duration::from_millis(max_ms.min(600)));
        return start.elapsed().as_millis() as u64;
    };
    while start.elapsed() < max_dur {
        std::thread::sleep(std::time::Duration::from_millis(55));
        let Some(cur) = sample_luma_vec(&backend) else {
            break;
        };
        if !prev.is_empty() && prev.len() == cur.len() {
            let sum_diff: u64 = prev
                .iter()
                .zip(cur.iter())
                .map(|(&a, &b)| (a as i32 - b as i32).unsigned_abs() as u64)
                .sum();
            let mean_diff = sum_diff as f64 / cur.len() as f64;
            if mean_diff <= 1.8 {
                break;
            }
        }
        prev = cur;
    }
    start.elapsed().as_millis() as u64
}

fn is_in_top_hud(x: i64, y: i64, sw: u32) -> bool {
    if let Some((hx, hy, hw, hh)) = crate::desktop_overlay::active_hud_rect()
        && x >= hx - 4
        && x <= hx + hw + 4
        && y >= hy - 4
        && y <= hy + hh + 4
    {
        return true;
    }
    if let Some((px, py, pw, ph)) = crate::desktop_overlay::active_prompt_rect()
        && x >= px - 4
        && x <= px + pw + 4
        && y >= py - 4
        && y <= py + ph + 4
    {
        return true;
    }
    if let Some((mx, my, mw, mh)) = crate::desktop_overlay::active_media_rect()
        && x >= mx - 4
        && x <= mx + mw + 4
        && y >= my - 4
        && y <= my + mh + 4
    {
        return true;
    }
    if crate::desktop_overlay::active_hud_rect().is_some() {
        return false;
    }
    let sw_i = sw.max(1) as i64;
    let hud_left = (sw_i - 500).max(0);
    y <= 66 && x >= hud_left && x <= sw_i
}

/// Filter out OCR matches that fall inside Taskmaster's thick status card or 22px frame.
/// Where these words stand on the screen, outside Taskmaster's own overlay. Blocking.
pub(crate) fn find_on_screen(words: &str) -> Option<Vec<(i64, i64)>> {
    let shot = capture_fresh_raw_screenshot(0).ok()?;
    let found = filter_non_overlay_matches(ocr_find_text(&shot, words).ok()?);
    Some(found.into_iter().map(|m| (m.cx, m.cy)).collect())
}

fn filter_non_overlay_matches(matches: Vec<OcrMatch>) -> Vec<OcrMatch> {
    let (sw, sh) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
    let sw_i = sw as i64;
    let sh_i = sh as i64;
    matches
        .into_iter()
        .filter(|m| {
            let in_border = m.cx <= 26 || m.cx >= sw_i - 26 || m.cy <= 26 || m.cy >= sh_i - 26;
            !in_border && !is_in_top_hud(m.cx, m.cy, sw)
        })
        .collect()
}

fn pick_ocr_match<'a>(matches: &'a [OcrMatch], args: &Value) -> &'a OcrMatch {
    // Prefer exact matches if any exist.
    let exact_pool: Vec<&OcrMatch> = matches.iter().filter(|m| m.exact).collect();
    let pool: Vec<&OcrMatch> = if !exact_pool.is_empty() {
        exact_pool
    } else {
        matches.iter().collect()
    };
    if let (Some(nx), Some(ny)) = (
        args.get("near_x").and_then(Value::as_i64),
        args.get("near_y").and_then(Value::as_i64),
    ) {
        return pool
            .into_iter()
            .min_by_key(|m| (m.cx - nx).pow(2) + (m.cy - ny).pow(2))
            .unwrap();
    }
    if let Some(occ) = args.get("occurrence").and_then(Value::as_i64) {
        if occ < 0 {
            return pool[pool.len() - 1];
        }
        let idx = ((occ - 1) as usize).min(pool.len() - 1);
        return pool[idx];
    }
    match args.get("prefer").and_then(Value::as_str) {
        Some("right") => pool.into_iter().max_by_key(|m| m.cx).unwrap(),
        Some("left") => pool.into_iter().min_by_key(|m| m.cx).unwrap(),
        Some("bottom") => pool.into_iter().max_by_key(|m| m.cy).unwrap(),
        Some("top") => pool.into_iter().min_by_key(|m| m.cy).unwrap(),
        _ => pool[0],
    }
}

/// On a `click_text` miss, return the top visible UI labels (with `0–1000` normalized coords)
/// from the cached OCR word index, prioritizing phrases that share characters/tokens with `query`.
fn closest_visible_ocr_hints(query: &str, sw: u32, sh: u32) -> String {
    let Some(words) = get_cached_ocr() else {
        return String::new();
    };
    if words.is_empty() {
        return String::new();
    }
    let q_tokens: Vec<String> = query
        .split_whitespace()
        .map(norm_ocr_token)
        .filter(|t| !t.is_empty())
        .collect();
    let q_joined = q_tokens.join("");

    // Group words into horizontal UI phrases (same visual row, gap <= 32px).
    let mut sorted: Vec<&CachedOcrWord> = words.iter().collect();
    sorted.sort_by(|a, b| {
        let ra = (a.cy / 12.0).round() as i64;
        let rb = (b.cy / 12.0).round() as i64;
        ra.cmp(&rb).then(a.x.cmp(&b.x))
    });
    let mut rows: Vec<Vec<&CachedOcrWord>> = Vec::new();
    for w in sorted {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| (w.cy - r[0].cy).abs() <= (r[0].h as f64 * 0.85).max(14.0))
        {
            row.push(w);
        } else {
            rows.push(vec![w]);
        }
    }

    let sw_i = sw as i64;
    let sh_i = sh as i64;

    let mut phrases: Vec<(i32, String, i64, i64)> = Vec::new();
    for mut row in rows {
        row.sort_by_key(|w| w.x);
        let mut groups: Vec<Vec<&CachedOcrWord>> = Vec::new();
        for w in row {
            if let Some(last_g) = groups.last_mut()
                && let Some(prev) = last_g.last()
                && (w.x - (prev.x + prev.w)) <= 32
                && last_g.len() < 4
            {
                last_g.push(w);
            } else {
                groups.push(vec![w]);
            }
        }
        for g in groups {
            let x1 = g.iter().map(|w| w.x).min().unwrap_or(0);
            let y1 = g.iter().map(|w| w.y).min().unwrap_or(0);
            let x2 = g.iter().map(|w| w.x + w.w).max().unwrap_or(0);
            let y2 = g.iter().map(|w| w.y + w.h).max().unwrap_or(0);
            let cx = (x1 + x2) / 2;
            let cy = (y1 + y2) / 2;
            if cx <= 26 || cx >= sw_i - 26 || cy <= 26 || cy >= sh_i - 26 {
                continue;
            }
            if is_in_top_hud(cx, cy, sw) {
                continue;
            }
            let label = g.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            let norm_label = norm_ocr_token(&label);
            if norm_label.len() < 2 || label.len() > 42 {
                continue;
            }
            let mut score: i32 = 0;
            for qt in &q_tokens {
                if norm_label.contains(qt.as_str()) || qt.contains(norm_label.as_str()) {
                    score += 40;
                } else if qt.len() >= 3 && norm_label.starts_with(&qt[..3]) {
                    score += 20;
                }
            }
            if !q_joined.is_empty() && norm_label.len() >= 3 {
                // Character trigram / overlap similarity bonus for minor OCR typos.
                let common = q_joined
                    .bytes()
                    .filter(|b| norm_label.as_bytes().contains(b))
                    .count() as i32;
                score += (common * 2).min(18);
            }
            let (nx, ny) = norm_xy(cx, cy, sw, sh);
            phrases.push((score, label, nx, ny));
        }
    }

    phrases.sort_by(|a, b| b.0.cmp(&a.0).then(a.3.cmp(&b.3)).then(a.2.cmp(&b.2)));
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, label, nx, ny) in phrases {
        let key = format!("{}:{}:{}", label.to_ascii_lowercase(), nx / 15, ny / 15);
        if seen.insert(key) {
            out.push(format!("'{label}' ({nx}, {ny})"));
            if out.len() >= 8 {
                break;
            }
        }
    }
    out.join(", ")
}

/// Instant clipboard-assisted paste for X11 / Virtual Xvfb (`xclip` + `xdotool key ctrl+v`).
/// Handles long strings, newlines, and full Unicode (em-dashes, emojis) in ~60ms instead of
/// 5–15 seconds of character-by-character typing, and restores the prior clipboard afterward.
fn try_x11_clipboard_paste(text: &str) -> bool {
    use std::io::Write as _;
    if !has_bin("xclip") || !has_bin("xdotool") {
        return false;
    }
    // Best-effort read of prior clipboard (may fail if clipboard is empty — that's fine).
    let prev = make_cmd("xclip")
        .args(["-o", "-selection", "clipboard"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| o.stdout);

    // Write target text into clipboard. Close stdout/stderr so xclip's background selection
    // owner detaches cleanly instead of blocking `wait()`.
    let Ok(mut child) = make_cmd("xclip")
        .args(["-i", "-selection", "clipboard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        let _ = child.kill();
        return false;
    }
    let Ok(status) = child.wait() else {
        return false;
    };
    if !status.success() {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(25));
    if run_cmd_checked("xdotool", &["key".into(), "--clearmodifiers".into(), "ctrl+v".into()]).is_err() {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(55));

    // Restore prior clipboard if one existed.
    if let Some(old_bytes) = prev
        && let Ok(mut restore) = make_cmd("xclip")
            .args(["-i", "-selection", "clipboard"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        if let Some(mut stdin) = restore.stdin.take() {
            let _ = stdin.write_all(&old_bytes);
        }
        let _ = restore.wait();
    }
    true
}

/// Extract width & height from PNG IHDR or binary PPM (`P6`/`P5`) header.
fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"P6") || bytes.starts_with(b"P5")) {
        let head = std::str::from_utf8(&bytes[..bytes.len().min(96)]).ok()?;
        let mut tokens = Vec::with_capacity(4);
        for line in head.lines() {
            let trimmed = line.split('#').next().unwrap_or("").trim();
            for tok in trimmed.split_whitespace() {
                tokens.push(tok);
                if tokens.len() >= 3 {
                    let w: u32 = tokens[1].parse().ok()?;
                    let h: u32 = tokens[2].parse().ok()?;
                    return Some((w, h));
                }
            }
        }
    }
    None
}

/// Move the X11 cursor directly to the exact target pixel `(target_x, target_y)` without
/// sweeping across intermediate hover states from any prior cursor position.
fn smooth_move_xdotool(target_x: i64, target_y: i64) -> anyhow::Result<()> {
    run_cmd_checked("xdotool", &["mousemove".into(), "--sync".into(), target_x.to_string(), target_y.to_string()])?;
    std::thread::sleep(std::time::Duration::from_millis(35));
    Ok(())
}

fn get_cursor_pos() -> anyhow::Result<String> {
    if cfg!(target_os = "macos") {
        let (x, y) = crate::computer_platform::macos_cursor_pos()?;
        return Ok(format!("x:{x} y:{y}"));
    }
    if cfg!(target_os = "windows") {
        let (x, y) = crate::computer_platform::windows_cursor_pos()?;
        return Ok(format!("x:{x} y:{y}"));
    }
    if crate::virtual_desktop::active_virtual_display().is_none()
        && crate::wayland_input::is_connected()
        && let Ok(pos) = crate::wayland_input::cursor_pos()
    {
        return Ok(pos);
    }
    if has_bin("xdotool") {
        let out = make_cmd("xdotool").args(["getmouselocation"]).output()?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
    }
    bail!("cursor position unavailable (install xdotool on Linux, or grant Accessibility on macOS)")
}

fn run_cmd_checked(program: &str, args: &[String]) -> anyhow::Result<String> {
    let out = make_cmd(program)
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

fn is_safe_key_part(part: &str) -> bool {
    if part.is_empty() || part.len() > 24 {
        return false;
    }
    if part.len() == 1 {
        let ch = part.chars().next().unwrap();
        return ch.is_ascii_alphanumeric()
            || matches!(ch, '/' | '?' | '.' | ',' | ';' | '\'' | '[' | ']' | '\\' | '`' | '-' | '=');
    }
    part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn validate_key_chord(key: &str) -> anyhow::Result<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.chars().any(char::is_whitespace) {
        bail!("key chord must be 1..=64 non-whitespace characters");
    }
    let parts: Vec<&str> = trimmed.split('+').collect();
    if !(1..=4).contains(&parts.len()) || !parts.iter().all(|p| is_safe_key_part(p)) {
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

fn resolve_box_center(args: &Value) -> Option<(i64, i64)> {
    let arr = args.get("box")?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    let x1 = arr[0].as_f64()?;
    let y1 = arr[1].as_f64()?;
    let x2 = arr[2].as_f64()?;
    let y2 = arr[3].as_f64()?;
    if x2 <= x1 || y2 <= y1 {
        return None;
    }
    Some((((x1 + x2) / 2.0).round() as i64, ((y1 + y2) / 2.0).round() as i64))
}

fn is_normalized_coords(args: &Value) -> bool {
    args.get("coord_space").and_then(Value::as_str) == Some("normalized")
        || args.get("normalized").and_then(Value::as_bool) == Some(true)
}

pub(crate) fn denorm_point(nx: f64, ny: f64) -> (i64, i64, u32, u32) {
    let (sw, sh) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
    let (px, py) = denorm_xy(nx, ny, sw, sh);
    (px, py, sw, sh)
}

/// Capture a tight zoomed high-res crop around pixel coordinates `(px, py)` plus nearby OCR labels.
pub(crate) fn inspect_point_crop(
    px: i64,
    py: i64,
    crop_w: u32,
    crop_h: u32,
) -> anyhow::Result<(String, &'static str, String)> {
    let caps = detect_capabilities(true);
    let backend = caps
        .screenshot_backend
        .context("no screenshot backend installed")?;
    let (sw, sh) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
    let cw = (crop_w as i64).clamp(120, sw as i64);
    let ch = (crop_h as i64).clamp(80, sh as i64);
    let rx = (px - cw / 2).clamp(0, (sw as i64 - cw).max(0));
    let ry = (py - ch / 2).clamp(0, (sh as i64 - ch).max(0));
    let shot = capture_screen_for_agent(&backend, Some((rx, ry, cw, ch)))?;
    let (b64, mime) = shot.images.into_iter().next().context("inspect crop returned no image")?;
    let mut info = shot.text;
    if let Some(words) = get_cached_ocr() {
        let near: Vec<String> = words
            .iter()
            .filter(|w| {
                let cx = w.x + w.w / 2;
                let cy = w.cy as i64;
                (cx - px).abs() <= cw / 2 && (cy - py).abs() <= ch / 2
            })
            .take(12)
            .map(|w| format!("\"{}\"", w.text))
            .collect();
        if !near.is_empty() {
            info.push_str(&format!("\nNearby OCR words: {}", near.join(", ")));
        }
    }
    Ok((b64, mime, info))
}

/// Convert input coordinates from `"normalized"` (`0..=1000`), `"image"` (`0..image_w × 0..image_h`),
/// or `"pixels"` (`0..screen_w × 0..screen_h`) using the single-source-of-truth [`ScreenCoordSpace`],
/// rejecting out-of-range coordinates with a clear diagnostic error instead of silently clamping garbage.
pub(crate) fn convert_coord_space_xy(
    space: ScreenCoordSpace,
    coord_space: &str,
    x: f64,
    y: f64,
) -> anyhow::Result<(i64, i64)> {
    if !x.is_finite() || !y.is_finite() {
        bail!("coordinates ({x}, {y}) must be finite numbers");
    }
    let sw = space.screen_w.max(1) as f64;
    let sh = space.screen_h.max(1) as f64;
    let iw = space.image_w.max(1) as f64;
    let ih = space.image_h.max(1) as f64;
    let (raw_px, raw_py) = match coord_space {
        "normalized" => {
            if !(0.0..=1000.0).contains(&x) || !(0.0..=1000.0).contains(&y) {
                bail!(
                    "normalized coordinates ({x}, {y}) out of valid 0..=1000 range (image: {}x{}, screen: {}x{}, scale: {:.2}x)",
                    space.image_w,
                    space.image_h,
                    space.screen_w,
                    space.screen_h,
                    space.scale
                );
            }
            denorm_xy(x, y, space.screen_w, space.screen_h)
        }
        "image" => {
            if x < 0.0 || y < 0.0 || x > iw || y > ih {
                bail!(
                    "image coordinates ({x}, {y}) out of bounds for {}x{} image (screen: {}x{}, scale: {:.2}x)",
                    space.image_w,
                    space.image_h,
                    space.screen_w,
                    space.screen_h,
                    space.scale
                );
            }
            let px = ((x * sw) / iw).round() as i64;
            let py = ((y * sh) / ih).round() as i64;
            (
                px.clamp(0, space.screen_w.saturating_sub(1) as i64),
                py.clamp(0, space.screen_h.saturating_sub(1) as i64),
            )
        }
        _ => {
            if x < 0.0 || y < 0.0 || x > 16384.0 || y > 16384.0 {
                bail!("coordinates ({x}, {y}) out of valid screen range 0..=16384");
            }
            if space.screen_w > 0 && space.screen_h > 0 && (x > sw + 2.0 || y > sh + 2.0) {
                bail!(
                    "pixel coordinates ({x}, {y}) exceed screen {}x{} (image: {}x{}, scale: {:.2}x)",
                    space.screen_w,
                    space.screen_h,
                    space.image_w,
                    space.image_h,
                    space.scale
                );
            }
            (
                x.round().clamp(0.0, (space.screen_w.saturating_sub(1)) as f64) as i64,
                y.round().clamp(0.0, (space.screen_h.saturating_sub(1)) as f64) as i64,
            )
        }
    };
    Ok((raw_px, raw_py))
}

/// Convert captured screen pixel coordinates into logical OS pointer coordinates when the OS
/// capture API returns Retina physical pixels while the pointer injector expects logical points.
pub(crate) fn screen_to_os_pointer_xy(px: i64, py: i64, scale: f64) -> (i64, i64) {
    if cfg!(target_os = "macos") && scale > 1.01 {
        (
            (px as f64 / scale).round() as i64,
            (py as f64 / scale).round() as i64,
        )
    } else {
        (px, py)
    }
}

fn denorm_xy(nx: f64, ny: f64, sw: u32, sh: u32) -> (i64, i64) {
    let sw = sw.max(1) as f64;
    let sh = sh.max(1) as f64;
    let px = ((nx.clamp(0.0, 1000.0) / 1000.0) * sw).round() as i64;
    let py = ((ny.clamp(0.0, 1000.0) / 1000.0) * sh).round() as i64;
    (px.clamp(0, sw as i64 - 1), py.clamp(0, sh as i64 - 1))
}

fn norm_xy(px: i64, py: i64, sw: u32, sh: u32) -> (i64, i64) {
    let sw = sw.max(1) as f64;
    let sh = sh.max(1) as f64;
    let nx = ((px as f64 / sw) * 1000.0).round() as i64;
    let ny = ((py as f64 / sh) * 1000.0).round() as i64;
    (nx.clamp(0, 999), ny.clamp(0, 999))
}

/// Match an open window on the active X11/Virtual display by any title/WMClass fragment,
/// focus it by window ID (`wmctrl -i -a`), and optionally maximize it idempotently.
fn activate_virtual_window_matching(terms: &[String], maximize: bool) -> Option<String> {
    if has_bin("wmctrl")
        && let Ok(list) = run_cmd_checked("wmctrl", &["-l".into()])
    {
        let lowered: Vec<String> = terms.iter().map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect();
        for line in list.lines() {
            let mut parts = line.split_whitespace();
            let Some(win_id) = parts.next() else { continue };
            let _desktop = parts.next();
            let _host = parts.next();
            let title = parts.collect::<Vec<_>>().join(" ");
            let title_low = title.to_ascii_lowercase();
            if lowered.iter().any(|t| title_low.contains(t)) {
                let _ = run_cmd_checked("wmctrl", &["-i".into(), "-a".into(), win_id.into()]);
                if maximize {
                    std::thread::sleep(std::time::Duration::from_millis(90));
                    let _ = run_cmd_checked(
                        "wmctrl",
                        &["-i".into(), "-r".into(), win_id.into(), "-b".into(), "add,maximized_vert,maximized_horz".into()],
                    );
                }
                return Some(title);
            }
        }
    }
    if has_bin("xdotool") {
        for term in terms {
            if !term.trim().is_empty()
                && run_cmd_checked(
                    "xdotool",
                    &["search".into(), "--onlyvisible".into(), "--name".into(), term.trim().into(), "windowactivate".into()],
                )
                .is_ok()
            {
                if maximize && has_bin("wmctrl") {
                    std::thread::sleep(std::time::Duration::from_millis(90));
                    let _ = run_cmd_checked(
                        "wmctrl",
                        &["-r".into(), ":ACTIVE:".into(), "-b".into(), "add,maximized_vert,maximized_horz".into()],
                    );
                }
                return Some(term.clone());
            }
        }
    }
    None
}

fn wait_and_activate_virtual_window(terms: &[String], maximize: bool, timeout_ms: u64) -> Option<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    while std::time::Instant::now() < deadline {
        if let Some(title) = activate_virtual_window_matching(terms, maximize) {
            return Some(title);
        }
        std::thread::sleep(std::time::Duration::from_millis(160));
    }
    None
}

pub(crate) fn run_computer_action(action: &str, args: &Value) -> anyhow::Result<String> {
    let mut space = last_coord_space();
    if let (Some(iw), Some(ih)) = (
        args.get("image_w").and_then(Value::as_u64),
        args.get("image_h").and_then(Value::as_u64),
    ) && iw > 0
        && ih > 0
    {
        space.image_w = iw as u32;
        space.image_h = ih as u32;
    }
    let coord_space = if is_normalized_coords(args) {
        "normalized"
    } else if args.get("coord_space").and_then(Value::as_str) == Some("image") {
        "image"
    } else {
        "pixels"
    };
    let normalized = coord_space == "normalized";
    let (sw, sh) = (space.screen_w, space.screen_h);

    // Resolve `box: [left, top, right, bottom]` geometric center, validate bounds strictly, and
    // map normalized / image-space / scaled coordinates into real screen coordinates.
    let mut normalized_args = args.clone();
    if matches!(action, "click" | "move" | "scroll")
        && let Some((cx, cy)) = resolve_box_center(args)
        && let Some(obj) = normalized_args.as_object_mut()
    {
        obj.insert("x".into(), json!(cx));
        obj.insert("y".into(), json!(cy));
    }
    if matches!(action, "click" | "move" | "scroll" | "drag")
        && let Some(obj) = normalized_args.as_object_mut()
    {
        if let (Some(nx), Some(ny)) = (
            obj.get("x").and_then(Value::as_f64),
            obj.get("y").and_then(Value::as_f64),
        ) {
            let (px, py) = convert_coord_space_xy(space, coord_space, nx, ny)?;
            let (ox, oy) = screen_to_os_pointer_xy(px, py, space.scale);
            obj.insert("x".into(), json!(ox));
            obj.insert("y".into(), json!(oy));
        }
        if let (Some(tnx), Some(tny)) = (
            obj.get("to_x").and_then(Value::as_f64),
            obj.get("to_y").and_then(Value::as_f64),
        ) {
            let (tpx, tpy) = convert_coord_space_xy(space, coord_space, tnx, tny)?;
            let (tox, toy) = screen_to_os_pointer_xy(tpx, tpy, space.scale);
            obj.insert("to_x".into(), json!(tox));
            obj.insert("to_y".into(), json!(toy));
        }
    }
    let args = &normalized_args;
    if action == "batch" {
        let steps = args
            .get("steps")
            .and_then(Value::as_array)
            .context("`steps` array is required for action=batch")?;
        if steps.len() > 12 {
            bail!("batch supports up to 12 steps (got {})", steps.len());
        }
        let mut results = Vec::new();
        let mut prev_act = "";
        for (i, step) in steps.iter().enumerate() {
            let Some(sub_act) = step.get("action").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                bail!("batch step {} is missing `action`", i + 1);
            };
            if sub_act == "batch" {
                bail!("nested batch is not allowed");
            }
            // Brief focus-settle pause when typing right after a click, hotkey, or window focus.
            if sub_act == "type" && matches!(prev_act, "click" | "click_text" | "press" | "switch_app" | "focus_window") {
                std::thread::sleep(std::time::Duration::from_millis(55));
            }
            let mut sub_step = step.clone();
            if coord_space != "pixels"
                && let Some(obj) = sub_step.as_object_mut()
                && !obj.contains_key("coord_space")
                && obj.get("normalized").and_then(Value::as_bool) != Some(false)
            {
                obj.insert("coord_space".into(), json!(coord_space));
            }
            let r = run_computer_action(sub_act, &sub_step)?;
            results.push(format!("{}. {r}", i + 1));
            prev_act = sub_act;
        }
        return Ok(results.join(" | "));
    }
    if action == "dexter" {
        let instruction = args
            .get("instruction")
            .or_else(|| args.get("text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("`instruction` is required for action=dexter")?;
        let max_steps = args
            .get("max_steps")
            .and_then(Value::as_u64)
            .unwrap_or(12)
            .clamp(1, 25) as usize;
        if let Some(target_app) = args
            .get("app")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = run_computer_action("switch_app", &json!({ "app": target_app }));
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let caps = detect_capabilities(true);
        let backend = caps
            .screenshot_backend
            .as_deref()
            .context("no screenshot backend available for Dexter-1 motor loop")?;

        let first_frame = capture_screen_bytes_fast(backend)?;
        let session_id = format!(
            "tm{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                % 1_000_000_000
        );
        crate::dexter::begin_session(&session_id, instruction, sw, sh, Some(&first_frame))?;

        let (mut cursor_x, mut cursor_y) = get_cursor_pos()
            .ok()
            .and_then(|s| {
                let mut px: Option<f64> = None;
                let mut py: Option<f64> = None;
                for tok in s.split_whitespace() {
                    if let Some(v) = tok.strip_prefix("x:") {
                        px = v.parse::<f64>().ok();
                    } else if let Some(v) = tok.strip_prefix("y:") {
                        py = v.parse::<f64>().ok();
                    }
                }
                Some((
                    (px? / (sw.max(1) as f64)).clamp(0.0, 1.0),
                    (py? / (sh.max(1) as f64)).clamp(0.0, 1.0),
                ))
            })
            .unwrap_or((0.5, 0.5));
        let mut buttons = crate::dexter::DexterButtonState::default();
        let mut trace = Vec::new();
        let mut outcome_impossible = false;
        let single_click_goal = crate::dexter::is_single_click_instruction(instruction);
        let mut last_click: Option<(i64, i64, std::time::Instant)> = None;
        let mut next_frame_opt: Option<Vec<u8>> = Some(first_frame);

        let loop_res: anyhow::Result<()> = (|| {
            for step_idx in 0..max_steps {
                let frame = match next_frame_opt.take() {
                    Some(f) => f,
                    None => capture_screen_bytes_fast(backend)?,
                };
                let pre_fp = crate::dexter::fast_frame_fingerprint(&frame);
                let cursor_state = [
                    cursor_x,
                    cursor_y,
                    if buttons.left_down { 1.0 } else { 0.0 },
                    if buttons.right_down { 1.0 } else { 0.0 },
                    0.0,
                ];
                let chunk = crate::dexter::step_session(&session_id, &frame, cursor_state)?;
                let events = crate::dexter::extract_motor_events(&chunk.rows, &mut buttons);
                let mut clicked_this_step = false;

                for ev in events {
                    match ev {
                        crate::dexter::DexterMotorEvent::Move { x, y } => {
                            let px = (x * sw as f64).round() as i64;
                            let py = (y * sh as f64).round() as i64;
                            if !is_in_top_hud(px, py, sw) {
                                let _ = run_computer_action(
                                    "move",
                                    &json!({ "x": px, "y": py, "coord_space": "pixels" }),
                                )?;
                                cursor_x = x;
                                cursor_y = y;
                            }
                        }
                        crate::dexter::DexterMotorEvent::LeftClick { x, y } => {
                            let px = (x * sw as f64).round() as i64;
                            let py = (y * sh as f64).round() as i64;
                            let now = std::time::Instant::now();
                            if is_in_top_hud(px, py, sw) {
                                trace.push(format!("step {}: skipped HUD click ({px},{py})", step_idx + 1));
                            } else if crate::dexter::is_duplicate_click(last_click, px, py, now) {
                                cursor_x = x;
                                cursor_y = y;
                            } else {
                                let res = run_computer_action(
                                    "click",
                                    &json!({ "x": px, "y": py, "coord_space": "pixels" }),
                                )?;
                                cursor_x = x;
                                cursor_y = y;
                                last_click = Some((px, py, now));
                                clicked_this_step = true;
                                trace.push(format!("step {}: {res}", step_idx + 1));
                            }
                        }
                        crate::dexter::DexterMotorEvent::RightClick { x, y } => {
                            let px = (x * sw as f64).round() as i64;
                            let py = (y * sh as f64).round() as i64;
                            let now = std::time::Instant::now();
                            if is_in_top_hud(px, py, sw) {
                                trace.push(format!("step {}: skipped HUD right-click ({px},{py})", step_idx + 1));
                            } else if crate::dexter::is_duplicate_click(last_click, px, py, now) {
                                cursor_x = x;
                                cursor_y = y;
                            } else {
                                let res = run_computer_action(
                                    "click",
                                    &json!({ "x": px, "y": py, "button": "right", "coord_space": "pixels" }),
                                )?;
                                cursor_x = x;
                                cursor_y = y;
                                last_click = Some((px, py, now));
                                clicked_this_step = true;
                                trace.push(format!("step {}: {res}", step_idx + 1));
                            }
                        }
                        crate::dexter::DexterMotorEvent::Drag { x1, y1, x2, y2 } => {
                            let px1 = (x1 * sw as f64).round() as i64;
                            let py1 = (y1 * sh as f64).round() as i64;
                            let px2 = (x2 * sw as f64).round() as i64;
                            let py2 = (y2 * sh as f64).round() as i64;
                            if is_in_top_hud(px1, py1, sw) {
                                trace.push(format!("step {}: skipped HUD drag ({px1},{py1})", step_idx + 1));
                            } else {
                                let res = run_computer_action(
                                    "drag",
                                    &json!({
                                        "x": px1,
                                        "y": py1,
                                        "to_x": px2,
                                        "to_y": py2,
                                        "coord_space": "pixels"
                                    }),
                                )?;
                                cursor_x = x2;
                                cursor_y = y2;
                                trace.push(format!("step {}: {res}", step_idx + 1));
                            }
                        }
                        crate::dexter::DexterMotorEvent::Scroll { dy } => {
                            let res = run_computer_action("scroll", &json!({ "dy": dy }))?;
                            trace.push(format!("step {}: {res}", step_idx + 1));
                        }
                    }
                }

                if chunk.step_status == "complete" {
                    trace.push(format!(
                        "step {}: complete ({:.0}ms)",
                        step_idx + 1,
                        chunk.inference_ms
                    ));
                    break;
                }
                if chunk.step_status == "impossible" {
                    outcome_impossible = true;
                    break;
                }
                if clicked_this_step && single_click_goal {
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    if let Ok(post_frame) = capture_screen_bytes_fast(backend) {
                        if crate::dexter::fast_frame_fingerprint(&post_frame) != pre_fp {
                            trace.push(format!(
                                "step {}: settled after click ({:.0}ms)",
                                step_idx + 1,
                                chunk.inference_ms
                            ));
                            break;
                        }
                        next_frame_opt = Some(post_frame);
                        continue;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Ok(())
        })();

        crate::dexter::end_session(&session_id);
        loop_res?;

        if outcome_impossible {
            return Ok(format!(
                "dexter impossible: target not visible for `{instruction}`"
            ));
        }
        return Ok(if trace.is_empty() {
            format!("dexter ({instruction}): moved to ({:.2}, {:.2})", cursor_x, cursor_y)
        } else {
            format!("dexter ({instruction}): {}", trace.join(" -> "))
        });
    }
    if action == "wait" {
        if args.get("settled").and_then(Value::as_bool) == Some(true) {
            let max_ms = args
                .get("seconds")
                .and_then(Value::as_f64)
                .map(|s| (s.clamp(0.3, 8.0) * 1000.0).round() as u64)
                .unwrap_or(2500);
            let elapsed = wait_until_visually_settled(max_ms);
            return Ok(format!("screen settled in {elapsed}ms"));
        }
        let secs = args
            .get("seconds")
            .and_then(Value::as_f64)
            .unwrap_or(2.0)
            .clamp(0.2, 8.0);
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        return Ok(format!("waited {secs:.1}s"));
    }
    let virtual_display = crate::virtual_desktop::active_virtual_display();
    let in_virtual = virtual_display.is_some();

    if action == "ui_tree" {
        if !in_virtual && crate::wayland_input::is_wayland() {
            return crate::wayland_input::execute("ui_tree", args);
        }
        if !in_virtual && cfg!(target_os = "linux") {
            let app_hint = args.get("app").and_then(Value::as_str).unwrap_or("");
            let res = query_linux_atspi_x11("tree", "", app_hint)?;
            let lines: Vec<String> = res
                .get("items")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .take(80)
                        .filter_map(|it| {
                            let app = it.get("app").and_then(Value::as_str).unwrap_or("");
                            let role = it.get("role").and_then(Value::as_str).unwrap_or("");
                            let name = it.get("name").and_then(Value::as_str).unwrap_or("");
                            let px = it.get("px").and_then(Value::as_i64)?;
                            let py = it.get("py").and_then(Value::as_i64)?;
                            let (nx, ny) = norm_xy(px, py, sw, sh);
                            Some(format!("[{app}] {role} `{name}` norm=({nx},{ny}) [px {px},{py}]"))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if lines.is_empty() {
                return Ok("AT-SPI2 tree returned no visible interactive widgets.".into());
            }
            return Ok(lines.join("\n"));
        }
        bail!("`ui_tree` requires Linux AT-SPI2 on Host desktop; in Chrome use `browser_dom` or `computer_screen`.");
    }
    if action == "find_text" {
        let query = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).context("`text` is required for find_text")?;
        let mut matches = Vec::new();
        let ui_hits_opt: Option<Vec<Value>> = if !in_virtual && crate::wayland_input::is_wayland() {
            crate::wayland_input::find_ui_elements(query, args.get("app").and_then(Value::as_str)).ok()
        } else if !in_virtual && cfg!(target_os = "linux") {
            query_linux_atspi_x11("find", query, args.get("app").and_then(Value::as_str).unwrap_or(""))
                .ok()
                .and_then(|v| v.get("items").and_then(Value::as_array).cloned())
        } else {
            None
        };
        if let Some(ui_hits) = ui_hits_opt {
            for item in ui_hits {
                if let (Some(px), Some(py), Some(name)) = (
                    item.get("px").and_then(Value::as_i64),
                    item.get("py").and_then(Value::as_i64),
                    item.get("name").and_then(Value::as_str),
                ) {
                    let qlow = query.to_ascii_lowercase();
                    matches.push(OcrMatch {
                        cx: px,
                        cy: py,
                        x: px,
                        y: py,
                        w: 20,
                        h: 20,
                        matched: name.to_string(),
                        exact: name.trim().to_ascii_lowercase() == qlow,
                    });
                }
            }
            matches = filter_non_overlay_matches(matches);
        }
        if matches.is_empty() {
            matches = ocr_find_non_overlay_with_retry(query)?;
        }
        if matches.is_empty() {
            return Ok(format!("No visible match found for `{query}` via AT-SPI2 or OCR."));
        }
        let (cur_sw, cur_sh) = crate::wayland_input::last_screen_dims().unwrap_or((sw, sh));
        let summary: Vec<String> = matches
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if normalized {
                    let (nx, ny) = norm_xy(m.cx, m.cy, cur_sw, cur_sh);
                    format!("#{} `{}` norm=({}, {}) [px {},{}]", i + 1, m.matched, nx, ny, m.cx, m.cy)
                } else {
                    format!("#{} `{}` center=({}, {}) box=({},{} {}x{})", i + 1, m.matched, m.cx, m.cy, m.x, m.y, m.w, m.h)
                }
            })
            .collect();
        return Ok(format!("Found {} match(es) for `{query}`: {}", matches.len(), summary.join("; ")));
    }
    if action == "click_text" {
        let query = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).context("`text` is required for click_text")?;
        let mut grounded_via = "OCR";
        let mut matches = Vec::new();
        let ui_hits_opt: Option<Vec<Value>> = if !in_virtual && crate::wayland_input::is_wayland() {
            crate::wayland_input::find_ui_elements(query, args.get("app").and_then(Value::as_str)).ok()
        } else if !in_virtual && cfg!(target_os = "linux") {
            query_linux_atspi_x11("find", query, args.get("app").and_then(Value::as_str).unwrap_or(""))
                .ok()
                .and_then(|v| v.get("items").and_then(Value::as_array).cloned())
        } else {
            None
        };
        if let Some(ui_hits) = ui_hits_opt {
            for item in ui_hits {
                if let (Some(px), Some(py), Some(name)) = (
                    item.get("px").and_then(Value::as_i64),
                    item.get("py").and_then(Value::as_i64),
                    item.get("name").and_then(Value::as_str),
                ) {
                    let qlow = query.to_ascii_lowercase();
                    matches.push(OcrMatch {
                        cx: px,
                        cy: py,
                        x: px,
                        y: py,
                        w: 20,
                        h: 20,
                        matched: name.to_string(),
                        exact: name.trim().to_ascii_lowercase() == qlow,
                    });
                }
            }
            matches = filter_non_overlay_matches(matches);
            if !matches.is_empty() {
                grounded_via = "AT-SPI2";
            }
        }
        if matches.is_empty() {
            matches = ocr_find_non_overlay_with_retry(query)?;
        }
        let (cur_sw, cur_sh) = crate::wayland_input::last_screen_dims().unwrap_or((sw, sh));
        if matches.is_empty() {
            crate::log::note(&format!("computer: click_text missed `{query}` after AT-SPI2 + OCR"));
            let hints = closest_visible_ocr_hints(query, cur_sw, cur_sh);
            if hints.is_empty() {
                bail!("Could not find `{query}` on the current screen via AT-SPI2 or OCR. Switch/focus the target app (`switch_app`) or scroll so `{query}` is visible.");
            }
            bail!(
                "Could not find `{query}` on the current screen via AT-SPI2 or OCR. Visible nearby labels (0–1000 coords): {hints}. Click one directly or scroll so `{query}` is visible."
            );
        }
        let mut pick_args = args.clone();
        if normalized
            && let Some(obj) = pick_args.as_object_mut()
            && let (Some(nx), Some(ny)) = (
                obj.get("near_x").and_then(Value::as_f64),
                obj.get("near_y").and_then(Value::as_f64),
            )
        {
            let (px, py) = denorm_xy(nx, ny, cur_sw, cur_sh);
            obj.insert("near_x".into(), json!(px));
            obj.insert("near_y".into(), json!(py));
        }
        let best = pick_ocr_match(&matches, &pick_args);
        let click_args = json!({
            "action": "click",
            "x": best.cx,
            "y": best.cy,
            "coord_space": "pixels",
            "button": args.get("button").and_then(Value::as_str).unwrap_or("left"),
            "clicks": args.get("clicks").and_then(Value::as_u64).unwrap_or(1),
        });
        let click_res = run_computer_action("click", &click_args)?;
        let (nx, ny) = norm_xy(best.cx, best.cy, cur_sw, cur_sh);
        return Ok(format!(
            "{grounded_via} grounded `{}` at norm ({nx}, {ny}) [px ({}, {}), {} total match(es)] -> {}",
            best.matched, best.cx, best.cy, matches.len(), click_res
        ));
    }

    if action == "switch_app" {
        let app = args
            .get("app")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("`app` is required for switch_app (e.g. 'chrome', 'cursor', 'firefox', 'files')")?;
        let maximize = args.get("maximize").and_then(Value::as_bool).unwrap_or(false);
        mark_capture_stale();
        if let Some(ref vdisp) = virtual_display {
            let terms = crate::virtual_desktop::virtual_window_terms(app);
            if let Some(title) = activate_virtual_window_matching(&terms, maximize) {
                return Ok(format!("switched to `{title}` in virtual desktop {vdisp}"));
            }
            let launched = crate::virtual_desktop::launch_app_in_virtual_detailed(vdisp, app)?;
            if let Some(title) = wait_and_activate_virtual_window(&launched.window_terms, maximize, 5_500) {
                return Ok(format!("{} (focused window `{title}`)", launched.message));
            }
            return Ok(launched.message);
        }
        if cfg!(target_os = "macos") {
            return crate::computer_platform::macos_focus_window(app);
        }
        if cfg!(target_os = "windows") {
            return crate::computer_platform::windows_focus_window(app)
                .or_else(|_| crate::computer_platform::windows_open_target(app));
        }
        if crate::wayland_input::is_wayland() {
            return crate::wayland_input::execute("switch_app", args);
        }
        // X11 fallback: activate matching window via wmctrl/xdotool or launch app, then maximize idempotently.
        let mut msg = None;
        if has_bin("wmctrl") && run_cmd_checked("wmctrl", &["-a".into(), app.into()]).is_ok() {
            msg = Some(format!("switched to `{app}` via wmctrl"));
        } else if has_bin("xdotool")
            && run_cmd_checked("xdotool", &["search".into(), "--name".into(), app.into(), "windowactivate".into()]).is_ok()
        {
            msg = Some(format!("switched to `{app}` via xdotool"));
        }
        let final_msg = match msg {
            Some(m) => m,
            None => run_computer_action("open_app", &json!({ "app": app }))?,
        };
        if maximize && has_bin("wmctrl") {
            std::thread::sleep(std::time::Duration::from_millis(120));
            let _ = run_cmd_checked(
                "wmctrl",
                &["-r".into(), ":ACTIVE:".into(), "-b".into(), "add,maximized_vert,maximized_horz".into()],
            );
        }
        return Ok(final_msg);
    }
    // Guard: automatically slide the floating HUD off the target corner when active; refuse if still inside.
    if !in_virtual
        && action == "click"
        && let (Some(x), Some(y)) = (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64))
    {
        let (sw, sh) = crate::wayland_input::last_screen_dims().unwrap_or((1920, 1080));
        crate::desktop_overlay::dodge_point_if_needed(x, y, sw, sh);
        if is_in_top_hud(x, y, sw) {
            bail!("Refused to click ({x}, {y}): that coordinate is inside Taskmaster's own top-right HUD status bar.");
        }
    }
    if matches!(
        action,
        "move" | "click" | "drag" | "scroll" | "type" | "press" | "open_url" | "open_app" | "focus_window"
    ) {
        mark_capture_stale();
    }
    if !in_virtual
        && action == "click"
        && let (Some(x), Some(y)) = (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64))
    {
        if let Some((fw, fh)) = crate::wayland_input::last_screen_dims() {
            crate::desktop_overlay::show_cursor_in_frame(x, y, fw, fh, true);
        } else {
            crate::desktop_overlay::show_cursor(x, y, true);
        }
    }
    // On Wayland (host screen only), route pointer & keyboard actions through the native
    // RemoteDesktop portal instead of XWayland-only xdotool.
    if !in_virtual
        && crate::wayland_input::is_wayland()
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
        let msg = crate::wayland_input::execute(action, args)?;
        if action == "type"
            && args
                .get("press_enter")
                .or_else(|| args.get("submit"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            std::thread::sleep(std::time::Duration::from_millis(60));
            crate::wayland_input::execute("press", &json!({ "key": "Return" }))?;
            return Ok(format!("{msg} + pressed Enter"));
        }
        return Ok(msg);
    }
    match action {
        "cursor_pos" => get_cursor_pos(),
        "move" => {
            let x = args.get("x").and_then(Value::as_i64).context("`x` is required")?;
            let y = args.get("y").and_then(Value::as_i64).context("`y` is required")?;
            validate_coords(x, y)?;
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_mouse_action("move", x, y, 0, 0, 1, 0);
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_mouse_action("move", x, y, 0, 0, 1, 0);
            }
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
            if cfg!(target_os = "macos") {
                let (cx, cy) = match (x, y) {
                    (Some(cx), Some(cy)) => (cx, cy),
                    _ => crate::computer_platform::macos_cursor_pos().unwrap_or((0, 0)),
                };
                let act = match button {
                    "right" => "right_click",
                    "middle" => "middle_click",
                    _ if clicks >= 2 => "double_click",
                    _ => "click",
                };
                return crate::computer_platform::macos_mouse_action(act, cx, cy, 0, 0, clicks as i64, 0);
            }
            if cfg!(target_os = "windows") {
                let (cx, cy) = match (x, y) {
                    (Some(cx), Some(cy)) => (cx, cy),
                    _ => crate::computer_platform::windows_cursor_pos().unwrap_or((0, 0)),
                };
                let act = match button {
                    "right" => "right_click",
                    "middle" => "middle_click",
                    _ if clicks >= 2 => "double_click",
                    _ => "click",
                };
                return crate::computer_platform::windows_mouse_action(act, cx, cy, 0, 0, clicks as i64, 0);
            }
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
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_mouse_action("drag", x, y, to_x, to_y, 1, 0);
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_mouse_action("drag", x, y, to_x, to_y, 1, 0);
            }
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
            let press_enter = args
                .get("press_enter")
                .or_else(|| args.get("submit"))
                .and_then(Value::as_bool)
                == Some(true);
            if cfg!(target_os = "macos") {
                let msg = crate::computer_platform::macos_type_text(text)?;
                if press_enter {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    crate::computer_platform::macos_press_key("Return")?;
                    return Ok(format!("{msg} + pressed Enter"));
                }
                return Ok(msg);
            }
            if cfg!(target_os = "windows") {
                let msg = crate::computer_platform::windows_type_text(text)?;
                if press_enter {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    crate::computer_platform::windows_press_key("Return")?;
                    return Ok(format!("{msg} + pressed Enter"));
                }
                return Ok(msg);
            }
            let needs_paste = text.chars().count() > 16 || !text.is_ascii() || text.contains('\n');
            let mut pasted = false;
            let typed = if has_bin("xdotool") {
                if needs_paste && try_x11_clipboard_paste(text) {
                    pasted = true;
                } else {
                    run_cmd_checked("xdotool", &["type".into(), "--clearmodifiers".into(), "--delay".into(), "4".into(), "--".into(), text.into()])?;
                }
                if press_enter {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    run_cmd_checked("xdotool", &["key".into(), "--clearmodifiers".into(), "Return".into()])?;
                }
                true
            } else if has_bin("wtype") {
                run_cmd_checked("wtype", &["--".into(), text.into()])?;
                if press_enter {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    run_cmd_checked("wtype", &["-k".into(), "Return".into()])?;
                }
                true
            } else if has_bin("ydotool") {
                run_cmd_checked("ydotool", &["type".into(), "--".into(), text.into()])?;
                if press_enter {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    run_cmd_checked("ydotool", &["key".into(), "28:1".into(), "28:0".into()])?;
                }
                true
            } else {
                false
            };
            if typed {
                let n = text.chars().count();
                let verb = if pasted { "pasted" } else { "typed" };
                return Ok(if press_enter {
                    format!("{verb} {n} chars + pressed Enter")
                } else {
                    format!("{verb} {n} chars")
                });
            }
            bail!("no keyboard tool installed (install xdotool, wtype, or ydotool)")
        }
        "press" => {
            let raw_key = args.get("key").and_then(Value::as_str).context("`key` is required (e.g. Return, Escape, ctrl+s)")?;
            let key = validate_key_chord(raw_key)?;
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_press_key(key);
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_press_key(key);
            }
            if has_bin("xdotool") {
                let xkey = crate::virtual_desktop::normalize_xdotool_key(key);
                run_cmd_checked("xdotool", &["key".into(), "--clearmodifiers".into(), xkey])?;
                return Ok(format!("pressed {key}"));
            }
            bail!("press requires xdotool")
        }
        "scroll" => {
            let dy = args.get("delta_y").and_then(Value::as_i64).unwrap_or(3);
            let steps = dy.unsigned_abs().clamp(1, 20);
            let btn = if dy >= 0 { "5" } else { "4" };
            if cfg!(target_os = "macos") {
                let (cx, cy) = match (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64)) {
                    (Some(x), Some(y)) => (x, y),
                    _ => crate::computer_platform::macos_cursor_pos().unwrap_or((500, 500)),
                };
                return crate::computer_platform::macos_mouse_action("scroll", cx, cy, 0, 0, 1, dy);
            }
            if cfg!(target_os = "windows") {
                let (cx, cy) = match (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64)) {
                    (Some(x), Some(y)) => (x, y),
                    _ => crate::computer_platform::windows_cursor_pos().unwrap_or((500, 500)),
                };
                return crate::computer_platform::windows_mouse_action("scroll", cx, cy, 0, 0, 1, dy);
            }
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
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_list_windows();
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_list_windows();
            }
            if !in_virtual && crate::wayland_input::is_wayland() {
                return crate::wayland_input::execute("windows", args);
            }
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
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_focus_window(title);
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_focus_window(title);
            }
            if !in_virtual && crate::wayland_input::is_wayland() {
                return crate::wayland_input::execute("focus_window", args);
            }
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
        "list_apps" => Ok(crate::virtual_desktop::format_installed_apps_summary()),
        "open_app" => {
            let app = args.get("app").and_then(Value::as_str).map(str::trim).context("`app` is required")?;
            if app.is_empty()
                || app.len() > 64
                || app.starts_with('-')
                || !app.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
            {
                bail!("invalid app name `{app}`");
            }
            if let Some(ref vdisp) = virtual_display {
                let launched = crate::virtual_desktop::launch_app_in_virtual_detailed(vdisp, app)?;
                if let Some(title) = wait_and_activate_virtual_window(&launched.window_terms, false, 4_500) {
                    return Ok(format!("{} (window `{title}` ready)", launched.message));
                }
                return Ok(launched.message);
            }
            crate::virtual_desktop::launch_host_desktop_app(app)
        }
        "open_url" => {
            let raw_url = args.get("url").and_then(Value::as_str).context("`url` is required")?;
            let url = validate_open_url(raw_url)?;
            if let Some(ref vdisp) = virtual_display {
                return crate::virtual_desktop::launch_browser_in_virtual(vdisp, Some(url));
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_open_target(url);
            }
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
            if crate::wayland_input::is_wayland() {
                std::thread::sleep(std::time::Duration::from_millis(180));
                if let Some(summary) = crate::wayland_input::active_window_summary() {
                    let low = summary.to_ascii_lowercase();
                    let active_is_browser = low.starts_with("active window: google chrome")
                        || low.starts_with("active window: chromium")
                        || low.starts_with("active window: firefox");
                    if !active_is_browser {
                        let target_app = if low.contains("firefox") { "firefox" } else { "chrome" };
                        let _ = crate::wayland_input::execute(
                            "switch_app",
                            &json!({ "app": target_app, "maximize": false }),
                        );
                    }
                }
            }
            Ok(format!("opened {url} via {opener}"))
        }
        "open_chrome_cdp" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(validate_open_url)
                .transpose()?;
            if let Some(ref vdisp) = virtual_display {
                return crate::virtual_desktop::launch_browser_in_virtual(vdisp, url);
            }
            if !crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::virtual_cdp_port()) {
                bail!(
                    "`open_chrome_cdp` is disabled in My Screen (Host) mode because it launches a separate unsigned-in Chrome profile that covers your signed-in browser. Use the user's open Chrome directly via `switch_app` ('chrome'), `open_url`, `computer_screen`, and `click_text`, or switch to Virtual mode."
                );
            }
            crate::virtual_desktop::launch_cdp_chrome_host(url)
        }
        "clipboard_read" => {
            if cfg!(target_os = "macos") {
                return crate::computer_platform::macos_clipboard_read();
            }
            if cfg!(target_os = "windows") {
                return crate::computer_platform::windows_clipboard_read();
            }
            if !in_virtual && has_bin("wl-paste") {
                return run_cmd_checked("wl-paste", &["--no-newline".into()]).or_else(|_| {
                    run_cmd_checked("wl-paste", &["--no-newline".into(), "--type".into(), "text/plain".into()])
                });
            }
            if has_bin("xclip") {
                return run_cmd_checked("xclip", &["-o".into(), "-selection".into(), "clipboard".into()]);
            }
            if has_bin("xsel") {
                return run_cmd_checked("xsel", &["--clipboard".into(), "--output".into()]);
            }
            bail!("clipboard_read requires wl-paste, xclip, or xsel on Linux")
        }
        "clipboard_write" => {
            let text = args.get("text").and_then(Value::as_str).context("`text` is required")?;
            if cfg!(target_os = "macos") {
                crate::computer_platform::macos_clipboard_write(text)?;
                return Ok(format!("copied {} chars to macOS clipboard", text.chars().count()));
            }
            if cfg!(target_os = "windows") {
                crate::computer_platform::windows_clipboard_write(text)?;
                return Ok(format!("copied {} chars to Windows clipboard", text.chars().count()));
            }
            let (prog, prog_args): (&str, &[&str]) = if !in_virtual && has_bin("wl-copy") {
                ("wl-copy", &[])
            } else if has_bin("xclip") {
                ("xclip", &["-i", "-selection", "clipboard"])
            } else if has_bin("xsel") {
                ("xsel", &["--clipboard", "--input"])
            } else {
                bail!("clipboard_write requires wl-copy, xclip, or xsel on Linux");
            };
            let mut child = make_cmd(prog)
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
        let dexter_ready = crate::dexter::is_server_running() || crate::dexter::is_installed();
        let mut act_enum = Vec::new();
        if dexter_ready {
            act_enum.push("dexter");
        }
        act_enum.extend([
            "switch_app", "click_text", "find_text", "ui_tree", "batch", "move", "click", "drag",
            "type", "press", "scroll", "wait", "windows", "focus_window", "open_app", "list_apps", "open_url",
        ]);
        if crate::virtual_desktop::active_virtual_display().is_some()
            || crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::virtual_cdp_port())
        {
            act_enum.push("open_chrome_cdp");
        }
        act_enum.extend(["cursor_pos", "clipboard_read", "clipboard_write"]);
        let mut tools = Vec::new();
        if dexter_ready {
            tools.push(json!({
                "name": "dexter_act",
                "description": "PRIMARY native desktop motor control powered by SteelmanLabs Dexter-1 0.8B local GPU (~1.2s closed-loop). Use for NATIVE desktop apps (NOT websites when Chrome Extension `browser_*` is connected!). ALWAYS pass `app` (e.g. 'Google Chrome', 'T3 Code', 'Slack') or focus the target window first so Dexter never clicks the wrong foreground app (like File Explorer).",
                "inputSchema": {
                    "type": "object",
                    "required": ["instruction"],
                    "properties": {
                        "instruction": {
                            "type": "string",
                            "description": "Short, concrete visual-motor instruction for a visible target on screen (e.g. 'Click the Settings button', 'Click the Send icon', 'Drag the slider right')"
                        },
                        "app": {
                            "type": "string",
                            "description": "Target application/window name to focus before Dexter acts (e.g. 'Google Chrome', 'T3 Code') so Dexter acts on the right window"
                        },
                        "max_steps": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 25,
                            "description": "Optional max closed-loop motor steps (default 12)"
                        }
                    }
                }
            }));
        }
        tools.extend([
            json!({
                "name": "computer_screen",
                "description": "Capture the desktop screen overlaid with a normalized 0–1000 coordinate grid (0,0 top-left -> 500,500 center -> 999,999 bottom-right) plus a text map of visible UI labels & exact 0–1000 coordinates. Do NOT call before `open_url` or `switch_app` when the target app/URL is known, and do NOT call again if `capture_after` already returned the latest frame. Optionally pass `region` in 0–1000 units to zoom with a 50-unit grid.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "full": {
                            "type": "boolean",
                            "description": "Optional: pass true only when tiny text requires full native resolution instead of fast 1280px JPEG or skipping unchanged frames"
                        },
                        "ask_permission": {
                            "type": "boolean",
                            "description": "Only when told the screen is not allowed yet, and the person just said they are at the computer: opens the system dialog and waits 45s"
                        },
                        "region": {
                            "type": "object",
                            "description": "Optional zoom crop in normalized 0–1000 screen units",
                            "required": ["x", "y", "width", "height"],
                            "properties": {
                                "x": { "type": "integer", "minimum": 0, "maximum": 999 },
                                "y": { "type": "integer", "minimum": 0, "maximum": 999 },
                                "width": { "type": "integer", "minimum": 20, "maximum": 1000 },
                                "height": { "type": "integer", "minimum": 20, "maximum": 1000 }
                            }
                        }
                    }
                }
            }),
            json!({
                "name": "computer_act",
                "description": "Control the local computer using normalized 0–1000 coordinates (0,0 top-left -> 500,500 center -> 999,999 bottom-right, automatically scaled to the real screen): move/click/drag, type text, press keys/hotkeys, scroll, switch apps, open URLs, or read/write the clipboard.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": act_enum
                        },
                        "instruction": { "type": "string", "description": "Short visual-motor instruction for a target currently visible on screen when action=dexter (SteelmanLabs Dexter-1 0.8B local motor model; use only when the target is visible)" },
                        "maximize": { "type": "boolean", "description": "For switch_app: whether to maximize the focused window via Super+Up (default true) so buttons are unclipped and full-screen" },
                        "steps": {
                            "type": "array",
                            "description": "Up to 12 sequential action objects to execute in one fast turn when action=batch (all coordinates in normalized 0–1000 space)",
                            "items": { "type": "object" }
                        },
                        "settle": { "type": "boolean", "description": "Set true to return early as soon as the screen visually stops changing instead of waiting the full wait_after timeout" },
                        "settled": { "type": "boolean", "description": "For action=wait: stop waiting early as soon as UI pixels settle (0.3s to `seconds` max)" },
                        "wait_after": { "type": "number", "description": "Optional seconds (0-8) to wait right after this action before returning/capturing (saves an extra wait turn)" },
                        "capture_after": { "type": "boolean", "description": "Set true ONLY when you need to inspect changed UI after completing a step or batch; leave false (default) when chaining intermediate actions" },
                        "seconds": { "type": "number", "description": "Seconds to wait for action=wait (0.2 to 8, default 2)" },
                        "near_x": { "type": "integer", "description": "Optional approximate normalized X (0–999) to disambiguate multiple matches for click_text" },
                        "near_y": { "type": "integer", "description": "Optional approximate normalized Y (0–999) to disambiguate multiple matches for click_text" },
                        "prefer": { "type": "string", "enum": ["right", "left", "top", "bottom"], "description": "Optional tie-breaker when click_text matches multiple spots (e.g. 'right' for right-aligned action buttons)" },
                        "occurrence": { "type": "integer", "description": "Optional 1-based occurrence index (or -1 for last) for click_text" },
                        "coord_space": {
                            "type": "string",
                            "enum": ["normalized", "image", "pixels"],
                            "description": "Coordinate space for x/y/to_x/to_y: `normalized` 0..1000 (default), `image` pixels matching returned image WxH, or raw `pixels` matching screen WxH"
                        },
                        "x": { "type": "integer", "minimum": 0, "maximum": 16384, "description": "Coordinate X in selected coord_space (default normalized 0–999)" },
                        "y": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "Normalized Y coordinate in 0–999 (0=top edge, 500=center, 999=bottom edge)" },
                        "box": {
                            "type": "array",
                            "description": "Optional button bounding box [left, top, right, bottom] in normalized 0–1000 coordinates; Taskmaster computes the exact center and scales to real screen pixels",
                            "items": { "type": "number" },
                            "minItems": 4,
                            "maxItems": 4
                        },
                        "to_x": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "Drag destination normalized X (0–999)" },
                        "to_y": { "type": "integer", "minimum": 0, "maximum": 1000, "description": "Drag destination normalized Y (0–999)" },
                        "button": { "type": "string", "enum": ["left", "right", "middle"] },
                        "clicks": { "type": "integer", "minimum": 1, "maximum": 3 },
                        "text": { "type": "string", "description": "Text to type or copy to clipboard" },
                        "press_enter": { "type": "boolean", "description": "For action=type: automatically press Enter right after typing (fast submit/send for search bars, URLs, forms, and chat boxes without needing a separate screenshot or Send click)" },
                        "key": { "type": "string", "description": "Key or OS shortcut chord, e.g. Enter, Return, Esc, Escape, Ctrl+Enter, Tab, Super, Win, Alt+Tab, Super+Up, Super+d, Ctrl+l, Ctrl+t, Page_Down" },
                        "delta_y": { "type": "integer", "description": "Vertical scroll amount (positive down, negative up)" },
                        "delta_x": { "type": "integer", "description": "Horizontal scroll amount (positive right, negative left, Wayland)" },
                        "title": { "type": "string", "description": "Window title substring for focus_window" },
                        "app": { "type": "string", "description": "App name for switch_app or open_app, e.g. chrome, cursor, code, firefox, files, terminal" },
                        "url": { "type": "string", "description": "HTTP(S) URL to open in the browser for open_url" }
                    }
                }
            }),
        ]);
        tools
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
            "dexter_act" => {
                let mut merged = args.clone();
                if let Some(obj) = merged.as_object_mut() {
                    obj.insert("action".into(), json!("dexter"));
                } else {
                    merged = json!({ "action": "dexter" });
                }
                Some(self.handle_act(grant, &merged).await)
            }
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
        let expected = if crate::dexter::is_installed() {
            vec!["dexter_act", "computer_screen", "computer_act"]
        } else {
            vec!["computer_screen", "computer_act"]
        };
        assert_eq!(names, expected);
        assert!(on.tools(&verifier).is_empty());
    }

    #[test]
    fn a_black_frame_is_never_the_persons_screen() {
        use crate::virtual_desktop::{ComputerTarget, with_target_sync};
        let ppm = |lit: bool| {
            let mut f = b"P6\n64 48\n255\n".to_vec();
            f.extend(std::iter::repeat_n(0u8, 64 * 48 * 3));
            if lit {
                *f.last_mut().unwrap() = 200;
            }
            f
        };
        assert!(is_black_frame(&ppm(true)) != is_black_frame(&ppm(false)) && is_black_frame(&ppm(false)));
        assert!(!is_black_frame(b"") && !is_black_frame(b"P6\n64 48\n255\n"), "cut short is not black");
        with_target_sync(ComputerTarget::Host, || {
            assert!(seen_or_error(ppm(true)).is_ok());
            assert!(seen_or_error(ppm(false)).unwrap_err().to_string().contains("completely black"));
        });
        with_target_sync(ComputerTarget::virtual_for("never-started"), || assert!(seen_or_error(ppm(false)).is_ok()));
    }

    /// An empty display of its own, captured as the bot does it.
    #[test]
    fn an_empty_bot_screen_says_whose_it_is() {
        if !crate::virtual_desktop::is_xvfb_installed() || !has_bin("scrot") {
            eprintln!("skipped: Xvfb or scrot is not installed");
            return;
        }
        let num = 170 + std::process::id() % 20;
        let mut x = Command::new("Xvfb").args([&format!(":{num}"), "-screen", "0", "1920x1080x24"]).stderr(Stdio::null()).spawn().unwrap();
        let path = unique_tmp_png("tm-test-black");
        let mut png = Vec::new();
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = Command::new("scrot").env("DISPLAY", format!(":{num}")).args(["-o", &path.display().to_string()]).stderr(Stdio::null()).status();
            png = std::fs::read(&path).unwrap_or_default();
            if !png.is_empty() {
                break;
            }
        }
        let _ = x.kill();
        let _ = x.wait();
        let _ = std::fs::remove_file(&path);
        assert!(!png.is_empty(), "no picture");
        assert!(is_black_frame(&png), "{} bytes", png.len());
    }

    #[test]
    fn computer_bots_require_explicit_opt_in_for_desktop_control() {
        if computer_use_env_enabled() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-bot-desktop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".taskmaster")).unwrap();
        std::fs::write(dir.join(".taskmaster/config.json"), "{}\n").unwrap();
        assert!(!computer_bot_desktop_enabled(&dir), "an unset flag keeps bots off the desktop by default");
        crate::settings::write_setting_at(
            &dir.join(".taskmaster/config.json"),
            "computer_use",
            serde_json::json!(true),
            false,
        )
        .unwrap();
        assert!(computer_bot_desktop_enabled(&dir), "an explicit opt-in enables desktop control");
        crate::settings::write_setting_at(
            &dir.join(".taskmaster/config.json"),
            "computer_use",
            serde_json::json!(false),
            false,
        )
        .unwrap();
        assert!(!computer_bot_desktop_enabled(&dir), "an explicit pause stays off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_coords_keys_and_urls_strictly() {
        assert!(validate_coords(0, 0).is_ok());
        assert!(validate_coords(1920, 1080).is_ok());
        assert!(validate_coords(-1, 10).is_err());
        assert!(validate_coords(99999, 10).is_err());

        assert!(validate_key_chord("ctrl+s").is_ok());
        assert!(validate_key_chord("Return").is_ok());
        assert!(validate_key_chord("/").is_ok());
        assert!(validate_key_chord("slash").is_ok());
        assert!(validate_key_chord("Ctrl+/").is_ok());
        assert!(validate_key_chord("?").is_ok());
        assert!(validate_key_chord(".").is_ok());
        assert!(validate_key_chord("").is_err());
        assert!(validate_key_chord("ctrl+c; rm -rf /").is_err());
        assert!(validate_key_chord("ctrl+c;rm").is_err());

        assert!(validate_open_url("https://www.youtube.com/results?search_query=rust").is_ok());
        assert!(validate_open_url("file:///etc/passwd").is_err());
        assert!(validate_open_url("javascript:alert(1)").is_err());
        assert!(validate_open_url("https://example.com bad").is_err());
    }

    #[test]
    fn resolves_exact_box_center_and_blocks_top_hud_pill_clicks() {
        assert_eq!(resolve_box_center(&json!({ "box": [600, 400, 720, 460] })), Some((660, 430)));
        assert_eq!(resolve_box_center(&json!({ "box": [100, 100, 50, 150] })), None);
        assert_eq!(resolve_box_center(&json!({ "box": [1, 2, 3] })), None);

        let err_xy = run_computer_action("click", &json!({ "x": 1760, "y": 24 })).unwrap_err();
        assert!(err_xy.to_string().contains("top-right HUD status bar"), "{err_xy:#}");
        let err_box = run_computer_action("click", &json!({ "box": [1680, 12, 1840, 48] })).unwrap_err();
        assert!(err_box.to_string().contains("top-right HUD status bar"), "{err_box:#}");
        assert!(!is_in_top_hud(960, 20, 1920));
        assert!(is_in_top_hud(1760, 24, 1920));
    }

    #[test]
    fn maps_normalized_0_to_1000_coordinates_to_real_pixels_and_guards_hud() {
        assert_eq!(denorm_xy(0.0, 0.0, 1920, 1080), (0, 0));
        assert_eq!(denorm_xy(500.0, 500.0, 1920, 1080), (960, 540));
        assert_eq!(denorm_xy(999.0, 999.0, 1920, 1080), (1918, 1079));
        assert_eq!(norm_xy(960, 540, 1920, 1080), (500, 500));

        // Normalized (900, 22) -> (1728, 24) px on 1920x1080, which must trigger the Top-Right HUD guard.
        let err_norm = run_computer_action(
            "click",
            &json!({ "x": 900, "y": 22, "coord_space": "normalized" }),
        )
        .unwrap_err();
        assert!(err_norm.to_string().contains("top-right HUD status bar"), "{err_norm:#}");

        let err_norm_box = run_computer_action(
            "click",
            &json!({ "box": [860, 10, 940, 40], "coord_space": "normalized" }),
        )
        .unwrap_err();
        assert!(err_norm_box.to_string().contains("top-right HUD status bar"), "{err_norm_box:#}");
    }

    #[tokio::test]
    async fn handle_screen_refuses_immediate_duplicate_capture_after_act_screen() {
        let dir = std::env::temp_dir().join(format!("tm-comp-dup-{}", std::process::id()));
        let store = Arc::new(FileStore::in_project(&dir));
        let live = Arc::new(Live::new(store));
        let tools = ComputerTools::new(true, live);
        let grant = Grant { run: "r-dup".into(), page: "main".into(), unit: String::new() };

        *seen().raw.lock().unwrap() = Some(vec![0u8; 8]);
        seen().stale.store(false, Ordering::Relaxed);
        record_capture_time();
        {
            let mut g = tools.guard.lock().unwrap();
            g.consecutive_screens = 1;
        }

        let res = tools.handle_screen(&grant, &json!({})).await;
        assert_eq!(res["isError"], true);
        let msg = res["content"][0]["text"].as_str().unwrap_or("");
        assert!(msg.contains("Already") || msg.contains("already have the current full-screen screenshot"), "{msg}");
    }

    #[test]
    fn rejects_oversized_batch_and_exposes_ui_tree_schema() {
        let too_many: Vec<Value> = (0..13).map(|_| json!({ "action": "wait", "seconds": 0.2 })).collect();
        let err = run_computer_action("batch", &json!({ "steps": too_many })).unwrap_err();
        assert!(err.to_string().contains("up to 12 steps"), "{err:#}");

        let dir = std::env::temp_dir().join(format!("tm-comp-ui-{}", std::process::id()));
        let store = Arc::new(FileStore::in_project(&dir));
        let live = Arc::new(Live::new(store));
        let on = ComputerTools::new(true, live);
        let master = Grant { run: "r-ui".into(), page: "main".into(), unit: String::new() };
        let tools = on.tools(&master);
        let act_tool = tools.iter().find(|t| t["name"] == "computer_act").unwrap();
        let actions = act_tool["inputSchema"]["properties"]["action"]["enum"].as_array().unwrap();
        assert!(actions.iter().any(|v| v == "ui_tree"));
        assert!(act_tool["inputSchema"]["properties"]["delta_x"].is_object());
    }

    #[test]
    fn region_ocr_and_host_open_chrome_cdp_guard() {
        assert!(VISION_WORKER_SCRIPT.contains("def run_region_ocr"));
        assert!(VISION_WORKER_SCRIPT.contains("def _build_ocr_elements"));

        if crate::virtual_desktop::active_virtual_display().is_none()
            && !crate::browser_cdp::is_cdp_reachable(crate::virtual_desktop::virtual_cdp_port())
        {
            let dir = std::env::temp_dir().join(format!("tm-comp-nocdp-{}", std::process::id()));
            let store = Arc::new(FileStore::in_project(&dir));
            let live = Arc::new(Live::new(store));
            let on = ComputerTools::new(true, live);
            let master = Grant { run: "r-nocdp".into(), page: "main".into(), unit: String::new() };
            let tools = on.tools(&master);
            let act_tool = tools.iter().find(|t| t["name"] == "computer_act").unwrap();
            let actions = act_tool["inputSchema"]["properties"]["action"]["enum"].as_array().unwrap();
            assert!(!actions.iter().any(|v| v == "open_chrome_cdp"));

            let err = run_computer_action("open_chrome_cdp", &json!({})).unwrap_err();
            assert!(err.to_string().contains("My Screen (Host) mode"), "{err:#}");
        }
    }

    #[test]
    fn vision_worker_region_ocr_returns_global_coords() {
        let _guard = VISION_TEST_LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        if !has_bin("python3") || !has_bin("tesseract") {
            return;
        }
        // Build a 1000x1000 white PNG with dark text placed cleanly at region ~(720, 420)
        // via Python Pillow so we exercise VISION_WORKER_SCRIPT end-to-end when PIL & cairo exist.
        let rendered = Command::new("python3")
            .args([
                "-c",
                "import base64, io; from PIL import Image, ImageDraw, ImageFont; import cairo; \
                 im = Image.new('RGB', (1000, 1000), (255, 255, 255)); d = ImageDraw.Draw(im); \
                 f = ImageFont.load_default(size=36); \
                 d.text((660, 420), 'UMass Admit', fill=(10, 10, 10), font=f); \
                 buf = io.BytesIO(); im.save(buf, format='PNG'); print(base64.b64encode(buf.getvalue()).decode())",
            ])
            .output();
        let Ok(out) = rendered else { return };
        if !out.status.success() {
            return;
        }
        let b64 = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let Ok(png) = base64::engine::general_purpose::STANDARD.decode(&b64) else { return };
        let res = annotate_grid_and_ocr(&png, Some((600, 350, 380, 220)), false, false, None)
            .expect("vision worker region OCR result");
        assert!(
            res.elements_text.contains("UMass") || res.elements_text.contains("Admit"),
            "expected region OCR text, got: {}",
            res.elements_text
        );
        assert!(!res.words.is_empty(), "expected word boxes mapped into full screen");
        let w = &res.words[0];
        assert!(w.x >= 600 && w.x < 980, "expected global X inside region, got {}", w.x);
        assert!(w.y >= 350 && w.y < 570, "expected global Y inside region, got {}", w.y);
    }

    #[test]
    fn regression_click_scales_from_1536x864_and_image_space_to_1920x1080() {
        // Reproduces 1536x864 (1.25x scaled desktop) -> 1920x1080 physical screen click scaling bug.
        let space_scaled = ScreenCoordSpace {
            image_w: 1536,
            image_h: 864,
            screen_w: 1920,
            screen_h: 1080,
            scale: 1.25,
        };
        let (px, py) = convert_coord_space_xy(space_scaled, "image", 768.0, 432.0).unwrap();
        assert_eq!((px, py), (960, 540));
        let (qx, qy) = convert_coord_space_xy(space_scaled, "image", 1200.0, 600.0).unwrap();
        assert_eq!((qx, qy), (1500, 750));

        // 1280px downscaled model image -> 1920x1080 physical screen.
        let space_1280 = ScreenCoordSpace {
            image_w: 1280,
            image_h: 720,
            screen_w: 1920,
            screen_h: 1080,
            scale: 1.0,
        };
        assert_eq!(convert_coord_space_xy(space_1280, "image", 640.0, 360.0).unwrap(), (960, 540));

        // Out-of-range coordinates are strictly rejected instead of silently clamping garbage.
        assert!(convert_coord_space_xy(space_1280, "normalized", 1500.0, 500.0).is_err());
        assert!(convert_coord_space_xy(space_1280, "normalized", -5.0, 500.0).is_err());
        assert!(convert_coord_space_xy(space_1280, "image", 1900.0, 500.0).is_err());

        // XRDB DPI / xrandr scale parsing.
        assert_eq!(parse_xrdb_dpi_scale("Xft.dpi:\t120\n"), Some(1.25));
        assert_eq!(parse_xrdb_dpi_scale("Xft.dpi: 192\n"), Some(2.0));
        assert_eq!(parse_xrandr_scale("eDP-1 connected primary 1920x1080+0+0"), Some(1.0));
    }

    static VISION_TEST_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

    #[test]
    fn vision_worker_downscales_and_localizes_crop() {
        let _guard = VISION_TEST_LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        let render = |cmd: &str| -> Option<Vec<u8>> {
            let out = Command::new("python3").args(["-c", cmd]).output().ok()?;
            if !out.status.success() {
                return None;
            }
            let b64 = String::from_utf8_lossy(&out.stdout).trim().to_string();
            base64::engine::general_purpose::STANDARD.decode(&b64).ok()
        };
        let Some(png1) = render(
            "import base64, io; from PIL import Image; import cairo; \
             im = Image.new('RGB', (1920, 1080), (240, 240, 240)); \
             buf = io.BytesIO(); im.save(buf, format='PNG'); print(base64.b64encode(buf.getvalue()).decode())",
        ) else {
            return;
        };
        let Some(png2) = render(
            "import base64, io; from PIL import Image, ImageDraw; import cairo; \
             im = Image.new('RGB', (1920, 1080), (240, 240, 240)); \
             ImageDraw.Draw(im).rectangle([860, 480, 980, 560], fill=(20, 20, 20)); \
             buf = io.BytesIO(); im.save(buf, format='PNG'); print(base64.b64encode(buf.getvalue()).decode())",
        ) else {
            return;
        };
        let Some(png3) = render(
            "import base64, io; from PIL import Image, ImageDraw; import cairo; \
             im = Image.new('RGB', (1920, 1080), (20, 20, 20)); \
             ImageDraw.Draw(im).rectangle([860, 480, 980, 560], fill=(240, 240, 240)); \
             buf = io.BytesIO(); im.save(buf, format='PNG'); print(base64.b64encode(buf.getvalue()).decode())",
        ) else {
            return;
        };

        // Default frame: 1920x1080 capture is downscaled to 1280x720 JPEG with frame hash.
        let r0 = annotate_grid_and_ocr(&png1, None, true, false, None).expect("frame 0");
        assert_eq!((r0.out_w, r0.out_h), (1280, 720));
        assert!(!r0.frame_hash.is_empty());
        assert!(r0.used_region.is_none());

        // On-demand full-resolution capture keeps 1920x1080 native pixels.
        let r1 = annotate_grid_and_ocr(&png1, None, true, true, None).expect("frame 1");
        assert_eq!((r1.out_w, r1.out_h), (1920, 1080));
        assert_eq!(r1.frame_hash, r0.frame_hash);

        // Frame 2: only the area around (920, 520) changed -> localized 640x420 crop + 256px thumb.
        let r2 = annotate_grid_and_ocr(&png2, None, true, false, Some((920, 520))).expect("frame 2");
        assert_ne!(r2.frame_hash, r1.frame_hash);
        let (_, _, cw, ch) = r2.used_region.expect("localized crop expected when outside unchanged");
        assert_eq!((cw, ch), (640, 420));
        assert!(r2.thumb_b64.is_some());

        // Frame 3: widespread visual change outside target crop -> automatic fallback to full frame.
        let r3 = annotate_grid_and_ocr(&png3, None, true, false, Some((920, 520))).expect("frame 3");
        assert!(r3.used_region.is_none(), "expected full capture fallback on outside change");
    }

    #[test]
    fn fallback_preview_downscales_updates_coord_space_and_tracks_since_hash() {
        let _guard = VISION_TEST_LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        let mut ppm = b"P6\n1920 1080\n255\n".to_vec();
        ppm.reserve(1920 * 1080 * 3);
        for y in 0..1080u32 {
            for x in 0..1920u32 {
                ppm.push(((x * 255) / 1920) as u8);
                ppm.push(((y * 255) / 1080) as u8);
                ppm.push(140);
            }
        }

        let preview = process_captured_preview_bytes("test-backend", &ppm, None, false);
        assert_eq!(preview.mime, "image/jpeg");
        assert!(!preview.unchanged);
        assert_eq!(preview.hash.len(), 32);
        let b64 = preview.data.as_deref().expect("fallback jpeg data");
        let jpg = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(jpg.ends_with(&[0xFF, 0xD9]));
        assert!(jpg.len() < 300_000, "expected compressed preview JPEG, got {} bytes", jpg.len());

        let preview_space = last_coord_space();
        assert_eq!((preview_space.image_w, preview_space.image_h), (1280, 720));
        assert_eq!((preview_space.screen_w, preview_space.screen_h), (1920, 1080));
        assert_eq!(
            convert_coord_space_xy(preview_space, "image", 640.0, 360.0).unwrap(),
            (960, 540)
        );

        // Matching `since_hash` short-circuits to zero-payload unchanged preview while keeping space aligned.
        let unchanged = process_captured_preview_bytes("test-backend", &ppm, Some(&preview.hash), false);
        assert_eq!(unchanged.mime, "image/jpeg");
        assert!(unchanged.unchanged);
        assert!(unchanged.data.is_none());
        assert_eq!(unchanged.hash, preview.hash);

        // Full native captures reset coordinate space back to 1:1 physical screen dimensions.
        record_capture_coord_space(1920, 1080, 1920, 1080);
        let full_space = last_coord_space();
        assert_eq!((full_space.image_w, full_space.image_h), (1920, 1080));
        assert_eq!(
            convert_coord_space_xy(full_space, "image", 960.0, 540.0).unwrap(),
            (960, 540)
        );

        let (msg, shot) = execute_action_with_capture(
            "wait",
            &json!({ "seconds": 0.01, "capture_after": false }),
        )
        .unwrap();
        assert_eq!(msg, "waited 0.2s");
        assert!(shot.is_none());
    }

    #[test]
    fn luma_change_verification_distinguishes_missed_and_effective_actions() {
        let frame = vec![100u8; 256];
        // Identical frame => no change (missed click / unfocused window).
        let same = compute_luma_change_ratio(&frame, &frame).unwrap();
        assert!(!same.screen_changed);
        assert_eq!(same.changed_ratio, 0.0);

        // Localized click effect (3 cells out of 256 = 1.17% shifted by +40) => verified change.
        let mut clicked = frame.clone();
        clicked[10] = 140;
        clicked[11] = 140;
        clicked[12] = 140;
        let changed = compute_luma_change_ratio(&frame, &clicked).unwrap();
        assert!(changed.screen_changed);
        assert!(changed.changed_ratio > 0.008);

        // Empty or mismatched grids safely return None.
        assert!(compute_luma_change_ratio(&[], &[]).is_none());
        assert!(compute_luma_change_ratio(&frame, &frame[..10]).is_none());
    }

    #[test]
    fn unchanged_raw_capture_reuses_cached_preview_and_preserves_data() {
        let _guard = VISION_TEST_LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        // A computer of its own, so the other tests never see this screen.
        let own = crate::virtual_desktop::ComputerTarget::virtual_for("preview-test");
        crate::virtual_desktop::with_target_sync(own, || {
            let screen = |shade: u8| {
                let mut ppm = b"P6\n320 180\n255\n".to_vec();
                ppm.resize(ppm.len() + 320 * 180 * 3, shade);
                ppm
            };
            let ppm = &screen(40)[..];
            let first = process_captured_preview_bytes("test", ppm, None, false);
            assert!(!first.unchanged);
            assert!(first.data.is_some());
            let hash = first.hash.clone();

            // Same raw bytes with matching since_hash -> unchanged with no payload.
            let second = process_captured_preview_bytes("test", ppm, Some(&hash), false);
            assert!(second.unchanged);
            assert!(second.data.is_none());
            assert_eq!(second.hash, hash);

            // A new viewer with since_hash = None still gets the cached image data.
            let third = process_captured_preview_bytes("test", ppm, None, false);
            assert!(!third.unchanged);
            assert_eq!(third.data, first.data);
            assert_eq!(third.hash, hash);

            // A zoomed look moves the coordinates. The same full screen afterwards puts them back.
            let full = last_coord_space();
            record_capture_coord_space(1920, 1080, 640, 360);
            process_captured_preview_bytes("test", ppm, Some(&hash), false);
            assert_eq!(last_coord_space(), full);

            // The bot looked for itself since then. Its picture is the newest one, for every viewer.
            let other = &screen(200)[..];
            *seen().raw.lock().unwrap() = Some(other.to_vec());
            let phone = cached_screen_preview(Some(&hash)).unwrap();
            assert!(!phone.unchanged && phone.data.is_some());
            assert_ne!(phone.hash, hash);
            let fourth = process_captured_preview_bytes("test", other, Some(&hash), false);
            assert_ne!(fourth.hash, hash);
            assert!(fourth.data.is_some());
        });
    }
}
