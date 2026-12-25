//! Isolated Virtual Computer (`Xvfb` + lightweight WM + separate Chrome profile).
//!
//! Lets Taskmaster run an entire separate 1920×1080 Linux desktop on a hidden X11 display
//! (e.g. `DISPLAY=:99`) so agents can browse, click, type, and inspect apps in parallel
//! while the user continues using their real laptop screen uninterrupted.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

const DEFAULT_WIDTH: u32 = 1920;
const DEFAULT_HEIGHT: u32 = 1080;

/// PipeWire virtual speaker sink name where Virtual Chrome sends incoming call audio
/// (silent on the user's physical headphones/speakers).
pub const MEET_SINK_NAME: &str = "tm_meet_spk_in";
/// PipeWire monitor source mirroring `MEET_SINK_NAME` for `pw-record`.
pub const MEET_MONITOR_NAME: &str = "tm_meet_spk_mon";
/// PipeWire input sink where `pw-play` sends Taskmaster's synthesized speech.
pub const MEET_MIC_IN_NAME: &str = "tm_meet_mic_in";
/// PipeWire virtual microphone source read by Chrome/WebRTC (`PULSE_SOURCE`).
pub const MEET_MIC_SOURCE_NAME: &str = "tm_meet_mic";

#[derive(Debug, Clone, Serialize)]
pub struct VirtualAudioStatus {
    pub active: bool,
    pub available: bool,
    pub sink: String,
    pub monitor: String,
    pub mic_in: String,
    pub mic_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Loopback Chrome DevTools Protocol port exposed by Virtual Computer Chrome instances.
/// `TASKMASTER_CDP_PORT` moves it, so two daemons on one machine never drive the same Chrome.
pub fn virtual_cdp_port() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| std::env::var("TASKMASTER_CDP_PORT").ok().and_then(|p| p.trim().parse().ok()).unwrap_or(9222))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DesktopMode {
    #[default]
    Host,
    Virtual,
}

impl DesktopMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Virtual => "virtual",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VirtualDesktopStatus {
    pub available: bool,
    pub xvfb_installed: bool,
    pub wm: Option<String>,
    pub running: bool,
    pub display: Option<String>,
    pub width: u32,
    pub height: u32,
    pub install_hint: Option<String>,
}

struct RunningVirtual {
    display: String,
    width: u32,
    height: u32,
    xvfb: Child,
    wm: Option<Child>,
    wm_name: Option<String>,
}

impl RunningVirtual {
    fn is_alive(&mut self) -> bool {
        matches!(self.xvfb.try_wait(), Ok(None))
    }

    fn shutdown(&mut self) {
        if let Some(ref mut wm) = self.wm {
            let _ = wm.kill();
            let _ = wm.wait();
        }
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
    }
}

impl Drop for RunningVirtual {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct RunningAudio {
    spk_bridge: Child,
    mic_bridge: Child,
}

impl RunningAudio {
    fn is_alive(&mut self) -> bool {
        matches!(self.spk_bridge.try_wait(), Ok(None)) && matches!(self.mic_bridge.try_wait(), Ok(None))
    }

    fn shutdown(&mut self) {
        let _ = self.spk_bridge.kill();
        let _ = self.spk_bridge.wait();
        let _ = self.mic_bridge.kill();
        let _ = self.mic_bridge.wait();
    }
}

impl Drop for RunningAudio {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct VirtualState {
    mode: DesktopMode,
    running: Option<RunningVirtual>,
    audio: Option<RunningAudio>,
}

static STATE: OnceLock<Mutex<VirtualState>> = OnceLock::new();

fn state() -> &'static Mutex<VirtualState> {
    STATE.get_or_init(|| {
        Mutex::new(VirtualState {
            mode: DesktopMode::Host,
            running: None,
            audio: None,
        })
    })
}

/// Start isolated PipeWire virtual speaker+monitor and virtual mic bridges so Chrome/WebRTC
/// can receive meeting audio cleanly without leaking to physical speakers and speak via `pw-play`.
pub fn ensure_virtual_audio() -> VirtualAudioStatus {
    let available = has_bin("pw-loopback") && has_bin("pw-play") && has_bin("pw-record");
    if cfg!(test) || !available {
        return VirtualAudioStatus {
            active: false,
            available,
            sink: MEET_SINK_NAME.into(),
            monitor: MEET_MONITOR_NAME.into(),
            mic_in: MEET_MIC_IN_NAME.into(),
            mic_source: MEET_MIC_SOURCE_NAME.into(),
            error: (!available).then(|| "pw-loopback / pw-play / pw-record not found on PATH".into()),
        };
    }

    let mut guard = state().lock().unwrap();
    if let Some(ref mut a) = guard.audio {
        if a.is_alive() {
            return VirtualAudioStatus {
                active: true,
                available: true,
                sink: MEET_SINK_NAME.into(),
                monitor: MEET_MONITOR_NAME.into(),
                mic_in: MEET_MIC_IN_NAME.into(),
                mic_source: MEET_MIC_SOURCE_NAME.into(),
                error: None,
            };
        }
        a.shutdown();
        guard.audio = None;
    }

    let Ok(pw_loopback) = tm_harness::sandbox::resolve_binary("pw-loopback") else {
        return VirtualAudioStatus {
            active: false,
            available: false,
            sink: MEET_SINK_NAME.into(),
            monitor: MEET_MONITOR_NAME.into(),
            mic_in: MEET_MIC_IN_NAME.into(),
            mic_source: MEET_MIC_SOURCE_NAME.into(),
            error: Some("pw-loopback not installed".into()),
        };
    };

    let spk = Command::new(&pw_loopback)
        .args([
            "-n",
            "tm-meet-spk",
            "--capture-props",
            &format!("media.class=Audio/Sink node.name={MEET_SINK_NAME} node.description=\"Taskmaster Meet Speaker\""),
            "--playback-props",
            &format!("media.class=Audio/Source node.name={MEET_MONITOR_NAME} node.description=\"Taskmaster Meet Monitor\""),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    let mic = Command::new(&pw_loopback)
        .args([
            "-n",
            "tm-meet-mic",
            "--capture-props",
            &format!("media.class=Audio/Sink node.name={MEET_MIC_IN_NAME} node.description=\"Taskmaster Virtual Mic Input\""),
            "--playback-props",
            &format!("media.class=Audio/Source node.name={MEET_MIC_SOURCE_NAME} node.description=\"Taskmaster Virtual Mic\""),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    match (spk, mic) {
        (Ok(s), Ok(m)) => {
            guard.audio = Some(RunningAudio {
                spk_bridge: s,
                mic_bridge: m,
            });
            drop(guard);
            std::thread::sleep(Duration::from_millis(450));
            ensure_virtual_audio_nodes_unmuted();
            crate::log::note("virtual-desktop: started isolated PipeWire virtual mic + speaker bridges");
            VirtualAudioStatus {
                active: true,
                available: true,
                sink: MEET_SINK_NAME.into(),
                monitor: MEET_MONITOR_NAME.into(),
                mic_in: MEET_MIC_IN_NAME.into(),
                mic_source: MEET_MIC_SOURCE_NAME.into(),
                error: None,
            }
        }
        (s, m) => {
            if let Ok(mut child) = s {
                let _ = child.kill();
                let _ = child.wait();
            }
            if let Ok(mut child) = m {
                let _ = child.kill();
                let _ = child.wait();
            }
            VirtualAudioStatus {
                active: false,
                available: true,
                sink: MEET_SINK_NAME.into(),
                monitor: MEET_MONITOR_NAME.into(),
                mic_in: MEET_MIC_IN_NAME.into(),
                mic_source: MEET_MIC_SOURCE_NAME.into(),
                error: Some("failed spawning pw-loopback virtual audio bridges".into()),
            }
        }
    }
}

/// Tear down the isolated PipeWire virtual mic and speaker bridges cleanly.
pub fn stop_virtual_audio() {
    let mut guard = state().lock().unwrap();
    if let Some(mut a) = guard.audio.take() {
        a.shutdown();
        crate::log::note("virtual-desktop: stopped isolated PipeWire virtual audio bridges");
    }
}

fn ensure_virtual_audio_nodes_unmuted() {
    let Ok(pw_cli) = tm_harness::sandbox::resolve_binary("pw-cli") else {
        return;
    };
    let Ok(wpctl) = tm_harness::sandbox::resolve_binary("wpctl") else {
        return;
    };
    let Ok(out) = Command::new(pw_cli).args(["ls", "Node"]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for block in text.split("\tid ") {
        if block.contains("tm_meet_")
            && let Some(nid) = block.split(',').next().map(str::trim).filter(|s| s.chars().all(|c| c.is_ascii_digit()))
        {
            let _ = Command::new(&wpctl).args(["set-mute", nid, "0"]).status();
            let _ = Command::new(&wpctl).args(["set-volume", nid, "1.0"]).status();
        }
    }
}

fn has_bin(name: &str) -> bool {
    tm_harness::sandbox::resolve_binary(name).is_ok()
}

fn detect_wm() -> Option<&'static str> {
    ["openbox", "fluxbox", "xfwm4", "icewm", "metacity"]
        .into_iter()
        .find(|candidate| has_bin(candidate))
}

fn find_free_display() -> Option<u32> {
    for n in 99..=129 {
        let sock = format!("/tmp/.X11-unix/X{n}");
        let lock = format!("/tmp/.X{n}-lock");
        if !Path::new(&sock).exists() && !Path::new(&lock).exists() {
            return Some(n);
        }
    }
    None
}

pub fn virtual_chrome_profile_dir() -> PathBuf {
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("virtual-chrome")
}

pub fn host_cdp_chrome_profile_dir() -> PathBuf {
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("host-cdp-chrome")
}

/// Directory where isolated per-app Virtual Computer profiles live (`~/.taskmaster/virtual-apps`).
pub fn virtual_apps_profile_root() -> PathBuf {
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("virtual-apps")
}

/// Configure a child command so X11/GTK/Qt/Electron/Chrome apps render strictly inside
/// the isolated virtual Xvfb display and never leak onto the user's host Wayland screen.
pub fn apply_virtual_env(cmd: &mut Command, display: &str) {
    cmd.env("DISPLAY", display)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env_remove("EGL_PLATFORM")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("XAUTHORITY")
        .env("XDG_SESSION_TYPE", "x11")
        .env("GDK_BACKEND", "x11")
        .env("QT_QPA_PLATFORM", "xcb")
        .env("ELECTRON_OZONE_PLATFORM_HINT", "x11");
}

pub fn current_mode() -> DesktopMode {
    let mut guard = state().lock().unwrap();
    if guard.mode == DesktopMode::Virtual {
        let alive = guard.running.as_mut().is_some_and(RunningVirtual::is_alive);
        if !alive {
            guard.running = None;
        }
    }
    guard.mode
}

/// If the active mode is `Virtual` and the virtual Xvfb display is alive, return its `DISPLAY`
/// string (e.g. `":99"`). Returns `None` in `Host` mode.
pub fn active_virtual_display() -> Option<String> {
    let mut guard = state().lock().unwrap();
    if guard.mode != DesktopMode::Virtual {
        return None;
    }
    if let Some(ref mut r) = guard.running {
        if r.is_alive() {
            return Some(r.display.clone());
        }
        guard.running = None;
    }
    None
}

pub fn status() -> VirtualDesktopStatus {
    let xvfb_installed = has_bin("Xvfb");
    let detected_wm = detect_wm().map(str::to_string);
    let mut guard = state().lock().unwrap();
    if let Some(ref mut r) = guard.running
        && !r.is_alive()
    {
        guard.running = None;
    }
    let install_hint = if !cfg!(target_os = "linux") {
        Some("Virtual isolated display uses Linux Xvfb; Host Screen + Chrome CDP works natively on this OS.".into())
    } else if !xvfb_installed {
        Some("sudo apt install -y xvfb openbox".into())
    } else if detected_wm.is_none() {
        Some("sudo apt install -y openbox".into())
    } else {
        None
    };
    if let Some(ref r) = guard.running {
        VirtualDesktopStatus {
            available: xvfb_installed,
            xvfb_installed,
            wm: r.wm_name.clone().or(detected_wm),
            running: true,
            display: Some(r.display.clone()),
            width: r.width,
            height: r.height,
            install_hint,
        }
    } else {
        VirtualDesktopStatus {
            available: xvfb_installed,
            xvfb_installed,
            wm: detected_wm,
            running: false,
            display: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            install_hint,
        }
    }
}

/// Start the isolated 1920×1080 virtual desktop (`Xvfb` + lightweight WM) if not running,
/// and return its status.
pub fn start() -> anyhow::Result<VirtualDesktopStatus> {
    let mut guard = state().lock().unwrap();
    if let Some(ref mut r) = guard.running {
        if r.is_alive() {
            let snap = VirtualDesktopStatus {
                available: true,
                xvfb_installed: true,
                wm: r.wm_name.clone(),
                running: true,
                display: Some(r.display.clone()),
                width: r.width,
                height: r.height,
                install_hint: None,
            };
            guard.mode = DesktopMode::Virtual;
            return Ok(snap);
        }
        guard.running = None;
    }

    let xvfb_bin = tm_harness::sandbox::resolve_binary("Xvfb")
        .context("Virtual Computer requires `Xvfb`. Install it once with: sudo apt install -y xvfb openbox")?;
    let num = find_free_display().context("no free X11 display number available (:99..:129)")?;
    let display = format!(":{num}");
    let spec = format!("{DEFAULT_WIDTH}x{DEFAULT_HEIGHT}x24");

    let mut xvfb = Command::new(xvfb_bin)
        .args([
            &display,
            "-screen",
            "0",
            &spec,
            "-ac",
            "+extension",
            "RANDR",
            "-nolisten",
            "tcp",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to spawn Xvfb virtual display")?;

    let sock_path = format!("/tmp/.X11-unix/X{num}");
    let deadline = Instant::now() + Duration::from_millis(3000);
    while Instant::now() < deadline {
        if Path::new(&sock_path).exists() {
            break;
        }
        if let Ok(Some(exit)) = xvfb.try_wait() {
            bail!("Xvfb exited immediately with {exit}");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if !Path::new(&sock_path).exists() {
        let _ = xvfb.kill();
        let _ = xvfb.wait();
        bail!("Xvfb display {display} did not become ready within 3s");
    }

    // Paint a dark matte graphite background so the empty virtual desktop looks clean.
    if let Ok(xsetroot) = tm_harness::sandbox::resolve_binary("xsetroot") {
        let mut bg = Command::new(xsetroot);
        apply_virtual_env(&mut bg, &display);
        let _ = bg
            .args(["-solid", "#0e0e11"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    // Start a lightweight window manager inside the virtual display if installed.
    let wm_name = detect_wm().map(str::to_string);
    let wm = wm_name.as_deref().and_then(|name| {
        let bin = tm_harness::sandbox::resolve_binary(name).ok()?;
        let mut cmd = Command::new(bin);
        apply_virtual_env(&mut cmd, &display);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    });

    crate::log::note(&format!(
        "virtual-desktop: started Xvfb {display} ({DEFAULT_WIDTH}x{DEFAULT_HEIGHT}) wm={}",
        wm_name.as_deref().unwrap_or("none")
    ));

    guard.mode = DesktopMode::Virtual;
    guard.running = Some(RunningVirtual {
        display: display.clone(),
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
        xvfb,
        wm,
        wm_name: wm_name.clone(),
    });
    drop(guard);

    sync_clipboard_to_virtual(&display);
    crate::computer_use::mark_capture_stale();
    Ok(status())
}

/// Switch between `Host` (real screen) and `Virtual` (isolated Xvfb computer).
/// Switching to `Virtual` starts the virtual display automatically if needed.
pub fn set_mode(mode: DesktopMode) -> anyhow::Result<VirtualDesktopStatus> {
    match mode {
        DesktopMode::Host => {
            state().lock().unwrap().mode = DesktopMode::Host;
            crate::computer_use::reset_capture_session();
            crate::log::note("virtual-desktop: switched target mode to host");
            Ok(status())
        }
        DesktopMode::Virtual => {
            let res = start();
            crate::computer_use::reset_capture_session();
            res
        }
    }
}

/// Power off the virtual desktop (`Xvfb` + WM + virtual audio bridges) and switch back to `Host` mode.
pub fn stop() -> VirtualDesktopStatus {
    let mut guard = state().lock().unwrap();
    if let Some(mut r) = guard.running.take() {
        crate::log::note(&format!("virtual-desktop: stopping Xvfb {}", r.display));
        r.shutdown();
    }
    if let Some(mut a) = guard.audio.take() {
        a.shutdown();
    }
    guard.mode = DesktopMode::Host;
    drop(guard);
    crate::computer_use::mark_capture_stale();
    status()
}

/// Launch a browser (Chrome/Chromium/Firefox) strictly inside the isolated virtual display
/// with its own persistent profile (`~/.taskmaster/virtual-chrome`) so it never touches the
/// user's host browser.
pub fn launch_browser_in_virtual(display: &str, url: Option<&str>) -> anyhow::Result<String> {
    let profile = virtual_chrome_profile_dir();
    let _ = std::fs::create_dir_all(&profile);
    let audio = ensure_virtual_audio();

    for bin_name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
        if let Ok(bin) = tm_harness::sandbox::resolve_binary(bin_name) {
            let mut cmd = Command::new(bin);
            apply_virtual_env(&mut cmd, display);
            if audio.active {
                cmd.env("PULSE_SINK", MEET_SINK_NAME)
                    .env("PULSE_SOURCE", MEET_MIC_SOURCE_NAME);
            }
            let mut args = vec![
                format!("--user-data-dir={}", profile.display()),
                "--ozone-platform=x11".into(),
                "--window-position=0,0".into(),
                format!("--window-size={DEFAULT_WIDTH},{DEFAULT_HEIGHT}"),
                "--start-maximized".into(),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                "--disable-dev-shm-usage".into(),
                "--force-renderer-accessibility".into(),
                "--disable-background-timer-throttling".into(),
                "--disable-renderer-backgrounding".into(),
                format!("--remote-debugging-port={}", virtual_cdp_port()),
                "--remote-debugging-address=127.0.0.1".into(),
                "--remote-allow-origins=*".into(),
            ];
            if audio.active {
                args.push("--use-fake-ui-for-media-stream".into());
                args.push("--autoplay-policy=no-user-gesture-required".into());
            } else {
                args.push("--mute-audio".into());
            }
            cmd.args(&args);
            if let Some(u) = url {
                cmd.arg(u);
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed to launch `{bin_name}` inside virtual {display}"))?;
            return Ok(match url {
                Some(u) => format!("opened {u} in virtual {bin_name} ({display})"),
                None => format!("launched virtual {bin_name} ({display})"),
            });
        }
    }
    if let Ok(bin) = tm_harness::sandbox::resolve_binary("firefox") {
        let ff_profile = profile.with_file_name("virtual-firefox");
        let _ = std::fs::create_dir_all(&ff_profile);
        let mut cmd = Command::new(bin);
        apply_virtual_env(&mut cmd, display);
        cmd.args(["--no-remote", "--profile", &ff_profile.display().to_string()]);
        if let Some(u) = url {
            cmd.arg(u);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch firefox inside virtual {display}"))?;
        return Ok(match url {
            Some(u) => format!("opened {u} in virtual firefox ({display})"),
            None => format!("launched virtual firefox ({display})"),
        });
    }
    bail!("no browser installed (install google-chrome, chromium, or firefox)")
}

/// Sync current host clipboard text (if <=64KB) into the isolated Xvfb display.
pub fn sync_clipboard_to_virtual(display: &str) {
    let Ok(xclip_bin) = tm_harness::sandbox::resolve_binary("xclip") else {
        return;
    };
    let host_text = if crate::wayland_input::is_wayland()
        && let Ok(wl_paste) = tm_harness::sandbox::resolve_binary("wl-paste")
        && let Ok(out) = Command::new(wl_paste).args(["--no-newline"]).output()
        && out.status.success()
        && !out.stdout.is_empty()
        && out.stdout.len() <= 64 * 1024
    {
        Some(out.stdout)
    } else if let Ok(out) = Command::new(&xclip_bin).args(["-o", "-selection", "clipboard"]).output()
        && out.status.success()
        && !out.stdout.is_empty()
        && out.stdout.len() <= 64 * 1024
    {
        Some(out.stdout)
    } else {
        None
    };
    let Some(bytes) = host_text else {
        return;
    };
    let mut cmd = Command::new(xclip_bin);
    apply_virtual_env(&mut cmd, display);
    if let Ok(mut child) = cmd
        .args(["-i", "-selection", "clipboard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write as _;
            let _ = stdin.write_all(&bytes);
        }
        let _ = child.wait();
    }
}

/// Copy current isolated Xvfb clipboard text (<=64KB) back onto the Host clipboard.
pub fn sync_clipboard_from_virtual(display: &str) -> bool {
    let Ok(xclip_bin) = tm_harness::sandbox::resolve_binary("xclip") else {
        return false;
    };
    let mut cmd = Command::new(&xclip_bin);
    apply_virtual_env(&mut cmd, display);
    let Ok(out) = cmd.args(["-o", "-selection", "clipboard"]).output() else {
        return false;
    };
    if !out.status.success() || out.stdout.is_empty() || out.stdout.len() > 64 * 1024 {
        return false;
    }
    let (prog, prog_args): (PathBuf, &[&str]) = if crate::wayland_input::is_wayland()
        && let Ok(wl) = tm_harness::sandbox::resolve_binary("wl-copy")
    {
        (wl, &[])
    } else {
        (xclip_bin, &["-i", "-selection", "clipboard"])
    };
    if let Ok(mut child) = Command::new(prog)
        .args(prog_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write as _;
            let _ = stdin.write_all(&out.stdout);
        }
        return child.wait().is_ok_and(|s| s.success());
    }
    false
}

fn validate_login_url(url: Option<&str>) -> anyhow::Result<&str> {
    let target = url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("https://accounts.google.com");
    if !(target.starts_with("https://") || target.starts_with("http://")) {
        bail!("invalid login URL: must start with http:// or https://");
    }
    Ok(target)
}

/// Launch the dedicated Virtual Chrome profile (`~/.taskmaster/virtual-chrome`) on the user's
/// visible Host screen so any user can complete a one-time Google/SSO sign-in (with passkeys/2FA)
/// without copying personal Host cookies. Later Virtual Computer runs reuse this signed-in profile.
pub fn launch_virtual_chrome_login(url: Option<&str>) -> anyhow::Result<String> {
    let target = validate_login_url(url)?;
    let profile = virtual_chrome_profile_dir();
    let _ = std::fs::create_dir_all(&profile);

    // If Virtual Chrome is currently running headless inside Xvfb, close it so the Host window
    // opens visibly on the user's screen instead of forwarding a hidden tab into Xvfb.
    let virtual_browser_running =
        active_virtual_display().is_some() || crate::browser_cdp::is_cdp_reachable(virtual_cdp_port());
    if virtual_browser_running {
        let pattern = format!("--user-data-dir={}", profile.display());
        if let Ok(pkill) = tm_harness::sandbox::resolve_binary("pkill") {
            let _ = Command::new(pkill).args(["-TERM", "-f", "--", &pattern]).status();
            let lock = profile.join("SingletonLock");
            let deadline = Instant::now() + Duration::from_millis(1200);
            while lock.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }

    if let Some(bin) = crate::computer_platform::find_chrome_binary() {
        let mut cmd = Command::new(&bin);
        cmd.args([
            &format!("--user-data-dir={}", profile.display()),
            "--no-first-run",
            "--no-default-browser-check",
            "--new-window",
            target,
        ]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch `{bin}` for Virtual Chrome sign-in"))?;
        crate::log::note(&format!(
            "virtual-desktop: opened `{bin}` on host display for Virtual Chrome sign-in ({target})"
        ));
        return Ok(format!(
            "Opened Virtual Chrome (`{bin}`) on your screen for one-time sign-in ({target}). Your login stays saved in ~/.taskmaster/virtual-chrome."
        ));
    }
    bail!("no Chrome/Chromium/Edge binary found on this system")
}

/// Launch a dedicated Host Chrome instance with loopback CDP (`--remote-debugging-port=9222`)
/// and accessibility enabled, using its own profile directory so the user's personal Chrome
/// stays untouched and CDP always binds cleanly.
pub fn launch_cdp_chrome_host(url: Option<&str>) -> anyhow::Result<String> {
    let port = virtual_cdp_port();
    if crate::browser_cdp::is_cdp_reachable(port) {
        if let Some(u) = url {
            let enc = crate::search::build_url("", u);
            let enc_url = enc.strip_prefix("?q=").unwrap_or(u);
            let endpoint = format!("http://127.0.0.1:{port}/json/new?{enc_url}");
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(2500)).build();
            let _ = agent.put(&endpoint).call().or_else(|_| agent.get(&endpoint).call());
            return Ok(format!("opened {u} in CDP Chrome on 127.0.0.1:{port}"));
        }
        return Ok(format!("CDP Chrome already active on 127.0.0.1:{port}"));
    }
    let profile = host_cdp_chrome_profile_dir();
    let _ = std::fs::create_dir_all(&profile);
    if let Some(bin) = crate::computer_platform::find_chrome_binary() {
        let mut cmd = Command::new(&bin);
        cmd.args([
            &format!("--user-data-dir={}", profile.display()),
            "--no-first-run",
            "--no-default-browser-check",
            "--force-renderer-accessibility",
            &format!("--remote-debugging-port={}", virtual_cdp_port()),
            "--remote-debugging-address=127.0.0.1",
            "--remote-allow-origins=*",
        ]);
        if let Some(u) = url {
            cmd.arg(u);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch `{bin}` with CDP"))?;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if crate::browser_cdp::is_cdp_reachable(port) {
                return Ok(format!("launched {bin} with CDP on 127.0.0.1:{port}"));
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        bail!("Launched `{bin}` but CDP port {port} did not open within 6s");
    }
    bail!("no Chrome/Chromium/Edge binary found on this system")
}

#[derive(Debug, Clone)]
pub struct DesktopAppEntry {
    pub id: String,
    pub name: String,
    pub exec_prog: String,
    pub exec_args: Vec<String>,
    pub wm_class: String,
    pub terminal: bool,
}

#[derive(Debug, Clone)]
pub struct VirtualAppLaunch {
    pub message: String,
    pub window_terms: Vec<String>,
}

fn desktop_app_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/var/lib/snapd/desktop/applications"),
    ];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.insert(0, home.join(".local/share/applications"));
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }
    dirs
}

/// Split an XDG `Exec=` line handling double/single quotes and stripping `%u`/`%f`/etc. field codes.
fn parse_desktop_exec(raw: &str) -> Option<(String, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in raw.trim().chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                escape = true;
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '\\' => escape = true,
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let filtered: Vec<String> = tokens
        .into_iter()
        .filter(|t| !matches!(t.as_str(), "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%i" | "%c" | "%k" | "%v" | "%m"))
        .collect();
    let prog = filtered.first()?.clone();
    if prog == "true" || prog.is_empty() {
        return None;
    }
    Some((prog, filtered[1..].to_vec()))
}

fn parse_desktop_file(path: &Path) -> Option<DesktopAppEntry> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_main = false;
    let mut app_type = String::new();
    let mut name = String::new();
    let mut exec_raw = String::new();
    let mut wm_class = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut terminal = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_main = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim();
        match k {
            "Type" => app_type = v.to_string(),
            "Name" => name = v.to_string(),
            "Exec" => exec_raw = v.to_string(),
            "StartupWMClass" => wm_class = v.to_string(),
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            "Terminal" => terminal = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    if app_type != "Application" || no_display || hidden || name.is_empty() {
        return None;
    }
    let (exec_prog, exec_args) = parse_desktop_exec(&exec_raw)?;
    let id = path.file_stem()?.to_string_lossy().to_string();
    Some(DesktopAppEntry { id, name, exec_prog, exec_args, wm_class, terminal })
}

/// Discover installed Linux desktop GUI applications via standard `.desktop` entries.
pub fn scan_desktop_apps() -> Vec<DesktopAppEntry> {
    let mut seen_ids = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in desktop_app_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            if let Some(app) = parse_desktop_file(&p)
                && seen_ids.insert(app.id.to_ascii_lowercase())
            {
                out.push(app);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out
}

fn canonical_app_aliases(query: &str) -> (Vec<&'static str>, Vec<String>) {
    let low = query.trim().to_ascii_lowercase();
    let mut bins = Vec::new();
    let mut terms = Vec::new();
    match low.as_str() {
        "t3" | "t3code" | "t3 code" | "t3-code" | "t3 code (beta)" | "com.t3tools.t3code" => {
            bins.extend(["t3code", "com.t3tools.T3Code"]);
            terms.extend(["T3 Code".to_string(), "t3code".to_string()]);
        }
        "vscode" | "vs code" | "visual studio code" | "code" => {
            bins.push("code");
            terms.extend(["Visual Studio Code".to_string(), "Code".to_string()]);
        }
        "cursor" => {
            bins.push("cursor");
            terms.push("Cursor".to_string());
        }
        "opencode" | "open code" | "opencode desktop" | "ai.opencode" | "ai.opencode.desktop" | "opencode-desktop" => {
            bins.extend(["ai.opencode", "opencode-desktop", "ai.opencode.desktop"]);
            terms.push("OpenCode".to_string());
        }
        "antigravity" | "agy" => {
            bins.extend(["antigravity", "agy"]);
            terms.push("Antigravity".to_string());
        }
        "claude" | "claude desktop" | "claude-desktop" | "com.anthropic.claude" => {
            bins.extend(["claude-desktop", "com.anthropic.Claude"]);
            terms.push("Claude".to_string());
        }
        "files" | "file manager" | "nautilus" | "org.gnome.nautilus" => {
            bins.extend(["nautilus", "thunar", "pcmanfm", "nemo"]);
            terms.extend(["Files".to_string(), "Home".to_string(), "nautilus".to_string()]);
        }
        "terminal" | "gnome-terminal" | "org.gnome.terminal" | "shell" => {
            bins.extend(["gnome-terminal", "kitty", "alacritty", "xfce4-terminal", "konsole", "xterm"]);
            terms.extend(["Terminal".to_string(), "bash".to_string()]);
        }
        _ => {
            terms.push(query.trim().to_string());
        }
    }
    (bins, terms)
}

/// Candidate window title / WMClass fragments for `switch_app` / `focus_window` matching on X11.
pub fn virtual_window_terms(query: &str) -> Vec<String> {
    let low = query.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "chrome" | "google-chrome" | "chromium" | "browser") {
        return vec!["Google Chrome".into(), "Chromium".into(), "Chrome".into()];
    }
    if low == "firefox" {
        return vec!["Firefox".into()];
    }
    let (bins, mut terms) = canonical_app_aliases(query);
    if let Some(entry) = find_matching_desktop_app(query, &bins) {
        if !entry.name.is_empty() {
            terms.push(entry.name);
        }
        if !entry.wm_class.is_empty() {
            terms.push(entry.wm_class);
        }
    }
    terms.sort();
    terms.dedup();
    terms
}

fn find_matching_desktop_app(query: &str, alias_bins: &[&str]) -> Option<DesktopAppEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let apps = scan_desktop_apps();
    let score = |app: &DesktopAppEntry| -> Option<u8> {
        let id = app.id.to_ascii_lowercase();
        let name = app.name.to_ascii_lowercase();
        let base = Path::new(&app.exec_prog)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let wm = app.wm_class.to_ascii_lowercase();
        if id == q || name == q || base == q || wm == q {
            return Some(0);
        }
        if alias_bins.iter().any(|b| {
            let bl = b.to_ascii_lowercase();
            id == bl || base == bl || wm == bl
        }) {
            return Some(1);
        }
        if name.starts_with(&q) || id.contains(&q) || base.contains(&q) {
            return Some(2);
        }
        None
    };
    apps.into_iter()
        .filter_map(|app| score(&app).map(|s| (s, app)))
        .min_by_key(|(s, _)| *s)
        .map(|(_, app)| app)
}

fn resolve_executable(prog: &str) -> Option<PathBuf> {
    let p = Path::new(prog);
    if p.is_absolute() && p.is_file() {
        return Some(p.to_path_buf());
    }
    tm_harness::sandbox::resolve_binary(prog).ok()
}

fn is_electron_single_instance(prog: &str, id: &str, wm_class: &str) -> bool {
    let joined = format!("{prog} {id} {wm_class}").to_ascii_lowercase();
    [
        "t3code", "t3tools", "/code", "vscode", "cursor", "opencode", "antigravity",
        "claude-desktop", "anthropic.claude", "obsidian", "slack", "discord", "spotify", "postman",
    ]
    .iter()
    .any(|kw| joined.contains(kw))
}

fn app_slug(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-');
    if trimmed.is_empty() { "app".into() } else { trimmed.to_string() }
}

/// Format installed desktop GUI applications for the `computer_act(action='list_apps')` tool.
pub fn format_installed_apps_summary() -> String {
    if cfg!(target_os = "macos") {
        let apps = crate::computer_platform::macos_list_apps();
        if apps.is_empty() {
            return "No macOS .app bundles found in /Applications; pass an application name to open_app/switch_app.".into();
        }
        let lines: Vec<String> = apps.into_iter().take(65).map(|a| format!("- {a} (app=`{a}`)")).collect();
        return format!(
            "Installed macOS applications ({} shown — launch with `switch_app` or `open_app`):\n{}",
            lines.len(),
            lines.join("\n")
        );
    }
    if cfg!(target_os = "windows") {
        let apps = crate::computer_platform::windows_list_apps();
        if apps.is_empty() {
            return "No Start Menu shortcuts found; pass an executable or app name to open_app/switch_app.".into();
        }
        let lines: Vec<String> = apps.into_iter().take(65).map(|a| format!("- {a} (app=`{a}`)")).collect();
        return format!(
            "Installed Windows applications ({} shown — launch with `switch_app` or `open_app`):\n{}",
            lines.len(),
            lines.join("\n")
        );
    }
    let apps = scan_desktop_apps();
    if apps.is_empty() {
        return "No desktop .desktop applications found; pass a binary name on PATH to open_app/switch_app.".into();
    }
    let lines: Vec<String> = apps
        .into_iter()
        .take(65)
        .map(|a| {
            let cmd_name = Path::new(&a.exec_prog)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&a.id);
            format!("- {} (app=`{}`)", a.name, cmd_name)
        })
        .collect();
    format!("Installed desktop applications ({} shown — launch with `switch_app` or `open_app`):\n{}", lines.len(), lines.join("\n"))
}

/// Launch a resolved desktop app cleanly inside Host mode without forcing an isolated Virtual profile.
pub fn launch_host_desktop_app(query: &str) -> anyhow::Result<String> {
    if cfg!(target_os = "macos") {
        return crate::computer_platform::macos_focus_window(query);
    }
    if cfg!(target_os = "windows") {
        return crate::computer_platform::windows_open_target(query);
    }
    let (bins, _) = canonical_app_aliases(query);
    if let Some(entry) = find_matching_desktop_app(query, &bins)
        && let Some(bin) = resolve_executable(&entry.exec_prog)
    {
        let mut cmd = Command::new(&bin);
        cmd.args(&entry.exec_args);
        cmd.env_remove("ELECTRON_RUN_AS_NODE");
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().with_context(|| format!("failed to launch `{}`", entry.name))?;
        return Ok(format!("launched `{}`", entry.name));
    }
    for cand in bins.iter().copied().chain(std::iter::once(query.trim())) {
        if let Ok(bin) = tm_harness::sandbox::resolve_binary(cand) {
            let mut cmd = Command::new(bin);
            cmd.env_remove("ELECTRON_RUN_AS_NODE");
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            cmd.spawn().with_context(|| format!("failed to launch `{query}`"))?;
            return Ok(format!("launched `{query}`"));
        }
    }
    bail!("application `{query}` is not installed (run `computer_act(action='list_apps')` to inspect installed apps)")
}

/// Launch any requested app strictly inside the isolated virtual display (`Xvfb :99`), isolating
/// Electron user-data directories and D-Bus desktop apps so they never forward to the Host session.
pub fn launch_app_in_virtual_detailed(display: &str, app: &str) -> anyhow::Result<VirtualAppLaunch> {
    let trimmed = app.trim();
    let low = trimmed.to_ascii_lowercase();
    if matches!(low.as_str(), "chrome" | "google-chrome" | "chromium" | "browser") {
        let msg = launch_browser_in_virtual(display, None)?;
        return Ok(VirtualAppLaunch {
            message: msg,
            window_terms: vec!["Google Chrome".into(), "Chromium".into(), "Chrome".into()],
        });
    }
    if low == "firefox" {
        let msg = launch_browser_in_virtual(display, None)?;
        return Ok(VirtualAppLaunch {
            message: msg,
            window_terms: vec!["Firefox".into()],
        });
    }

    let (alias_bins, mut terms) = canonical_app_aliases(trimmed);
    let desktop_match = find_matching_desktop_app(trimmed, &alias_bins);
    let (display_label, bin_path, mut extra_args, app_id, wm_class, is_terminal_app) =
        if let Some(ref entry) = desktop_match
            && let Some(resolved) = resolve_executable(&entry.exec_prog)
        {
            if !entry.name.is_empty() {
                terms.push(entry.name.clone());
            }
            if !entry.wm_class.is_empty() {
                terms.push(entry.wm_class.clone());
            }
            (
                entry.name.clone(),
                resolved,
                entry.exec_args.clone(),
                entry.id.clone(),
                entry.wm_class.clone(),
                entry.terminal,
            )
        } else {
            let mut found = None;
            for cand in alias_bins.iter().copied().chain(std::iter::once(trimmed)) {
                if let Ok(resolved) = tm_harness::sandbox::resolve_binary(cand) {
                    found = Some((cand.to_string(), resolved));
                    break;
                }
            }
            let Some((matched_name, resolved)) = found else {
                bail!("application `{trimmed}` is not installed (call `computer_act(action='list_apps')` to see installed apps)");
            };
            terms.push(matched_name.clone());
            (matched_name.clone(), resolved, Vec::new(), matched_name, String::new(), false)
        };

    let base_name = bin_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&app_id)
        .to_ascii_lowercase();
    terms.sort();
    terms.dedup();

    // Terminal=true CLI apps run inside an isolated virtual terminal window.
    if is_terminal_app {
        let term_bin = tm_harness::sandbox::resolve_binary("gnome-terminal")
            .or_else(|_| tm_harness::sandbox::resolve_binary("xterm"))
            .context("terminal app requires gnome-terminal or xterm")?;
        let use_dbus = term_bin.file_name().and_then(|s| s.to_str()) == Some("gnome-terminal")
            && tm_harness::sandbox::resolve_binary("dbus-run-session").is_ok();
        let mut cmd = if use_dbus {
            let mut c = Command::new(tm_harness::sandbox::resolve_binary("dbus-run-session")?);
            c.args(["--", term_bin.to_str().unwrap_or("gnome-terminal"), "--wait", "--"]);
            c.arg(&bin_path);
            c
        } else {
            let mut c = Command::new(&term_bin);
            c.args(["-e", bin_path.to_str().unwrap_or(trimmed)]);
            c
        };
        cmd.args(&extra_args);
        apply_virtual_env(&mut cmd, display);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
        terms.push("Terminal".into());
        return Ok(VirtualAppLaunch {
            message: format!("launched `{display_label}` in virtual terminal ({display})"),
            window_terms: terms,
        });
    }

    // D-Bus single-instance GNOME apps (gnome-terminal, nautilus) forward to Host unless
    // given an isolated session bus via `dbus-run-session`.
    let needs_isolated_dbus = matches!(base_name.as_str(), "gnome-terminal" | "gnome-terminal.wrapper" | "nautilus" | "kgx");
    if needs_isolated_dbus && let Ok(dbus_sess) = tm_harness::sandbox::resolve_binary("dbus-run-session") {
        let mut cmd = Command::new(dbus_sess);
        cmd.arg("--").arg(&bin_path);
        if base_name.starts_with("gnome-terminal") {
            cmd.arg("--wait");
        } else if base_name == "nautilus" {
            cmd.arg("--new-window");
        }
        cmd.args(&extra_args);
        apply_virtual_env(&mut cmd, display);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
        return Ok(VirtualAppLaunch {
            message: format!("launched `{display_label}` inside virtual desktop {display}"),
            window_terms: terms,
        });
    }

    let mut cmd = Command::new(&bin_path);
    apply_virtual_env(&mut cmd, display);

    // Electron / Chromium single-instance apps exit or focus the Host window unless given an
    // isolated X11 profile + `--ozone-platform=x11 --disable-gpu` (and T3CODE_HOME for t3code).
    if is_electron_single_instance(&bin_path.display().to_string(), &app_id, &wm_class) {
        let slug = app_slug(&base_name);
        let root = virtual_apps_profile_root().join(&slug);
        let user_data = root.join("user-data");
        let _ = std::fs::create_dir_all(&user_data);
        if !extra_args.iter().any(|a| a.starts_with("--ozone-platform")) {
            cmd.arg("--ozone-platform=x11");
        }
        if !extra_args.iter().any(|a| a == "--disable-gpu") {
            cmd.arg("--disable-gpu");
        }
        if !extra_args.iter().any(|a| a.starts_with("--user-data-dir")) {
            cmd.arg(format!("--user-data-dir={}", user_data.display()));
        }
        if matches!(base_name.as_str(), "code" | "cursor" | "antigravity")
            && !extra_args.iter().any(|a| a == "--new-window")
        {
            cmd.arg("--new-window");
        }
        if base_name == "t3code" || app_id.to_ascii_lowercase().contains("t3code") {
            let t3_home = root.join("t3");
            let cfg_home = root.join("cfg");
            let data_home = root.join("data");
            let _ = std::fs::create_dir_all(&t3_home);
            let _ = std::fs::create_dir_all(&cfg_home);
            let _ = std::fs::create_dir_all(&data_home);
            cmd.env("T3CODE_HOME", &t3_home)
                .env("XDG_CONFIG_HOME", &cfg_home)
                .env("XDG_DATA_HOME", &data_home);
        }
    }

    cmd.args(extra_args.drain(..));
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.spawn()
        .with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
    Ok(VirtualAppLaunch {
        message: format!("launched `{display_label}` inside virtual desktop {display}"),
        window_terms: terms,
    })
}

/// Launch any requested app strictly inside the isolated virtual display.
pub fn launch_app_in_virtual(display: &str, app: &str) -> anyhow::Result<String> {
    launch_app_in_virtual_detailed(display, app).map(|l| l.message)
}

/// Normalize key chord names (e.g. `Super+Up`, `Ctrl+l`, `Enter`, `Esc`) to `xdotool key` syntax.
pub fn normalize_xdotool_key(chord: &str) -> String {
    chord
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "super" | "win" | "windows" | "meta" | "super_l" => "Super_L".to_string(),
            "ctrl" | "control" | "control_l" => "ctrl".to_string(),
            "alt" | "alt_l" => "alt".to_string(),
            "shift" | "shift_l" => "shift".to_string(),
            "enter" | "return" => "Return".to_string(),
            "esc" | "escape" => "Escape".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "BackSpace".to_string(),
            "delete" | "del" => "Delete".to_string(),
            "space" => "space".to_string(),
            "up" => "Up".to_string(),
            "down" => "Down".to_string(),
            "left" => "Left".to_string(),
            "right" => "Right".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "page_down" | "pagedown" | "next" => "Page_Down".to_string(),
            "page_up" | "pageup" | "prior" => "Page_Up".to_string(),
            "/" | "slash" => "slash".to_string(),
            "?" | "question" => "question".to_string(),
            "." | "period" => "period".to_string(),
            "," | "comma" => "comma".to_string(),
            ";" | "semicolon" => "semicolon".to_string(),
            "'" | "apostrophe" => "apostrophe".to_string(),
            "[" | "bracketleft" => "bracketleft".to_string(),
            "]" | "bracketright" => "bracketright".to_string(),
            "\\" | "backslash" => "backslash".to_string(),
            "`" | "grave" => "grave".to_string(),
            "-" | "minus" => "minus".to_string(),
            "=" | "equal" => "equal".to_string(),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_os_key_chords_for_xdotool() {
        assert_eq!(normalize_xdotool_key("Super+Up"), "Super_L+Up");
        assert_eq!(normalize_xdotool_key("Win"), "Super_L");
        assert_eq!(normalize_xdotool_key("Ctrl+l"), "ctrl+l");
        assert_eq!(normalize_xdotool_key("Alt+Left"), "alt+Left");
        assert_eq!(normalize_xdotool_key("Enter"), "Return");
        assert_eq!(normalize_xdotool_key("Esc"), "Escape");
        assert_eq!(normalize_xdotool_key("Page_Down"), "Page_Down");
        assert_eq!(normalize_xdotool_key("/"), "slash");
        assert_eq!(normalize_xdotool_key("slash"), "slash");
        assert_eq!(normalize_xdotool_key("?"), "question");
        assert_eq!(normalize_xdotool_key("Ctrl+/"), "ctrl+slash");
    }

    #[test]
    fn parses_desktop_exec_and_identifies_electron_isolation() {
        let (prog, args) = parse_desktop_exec(r#""/opt/T3 Code (Beta)/t3code" %U"#).unwrap();
        assert_eq!(prog, "/opt/T3 Code (Beta)/t3code");
        assert!(args.is_empty());

        let (c_prog, c_args) = parse_desktop_exec("/usr/share/cursor/cursor --new-window %F").unwrap();
        assert_eq!(c_prog, "/usr/share/cursor/cursor");
        assert_eq!(c_args, vec!["--new-window"]);

        assert!(is_electron_single_instance("/opt/T3 Code (Beta)/t3code", "t3code", "com.t3tools.T3Code"));
        assert!(is_electron_single_instance("/opt/OpenCode/ai.opencode", "ai.opencode.desktop", "ai.opencode.desktop"));
        assert!(!is_electron_single_instance("/usr/bin/gnome-terminal", "org.gnome.Terminal", "Gnome-terminal"));

        let terms = virtual_window_terms("T3 Code");
        assert!(terms.iter().any(|t| t.eq_ignore_ascii_case("T3 Code")));
    }

    #[test]
    fn host_mode_reports_no_active_virtual_display() {
        let _ = set_mode(DesktopMode::Host);
        assert_eq!(current_mode(), DesktopMode::Host);
        assert_eq!(active_virtual_display(), None);
        let st = status();
        assert_eq!(st.width, 1920);
        assert_eq!(st.height, 1080);
    }

    #[test]
    fn validate_login_url_rejects_non_http_schemes() {
        assert_eq!(validate_login_url(None).unwrap(), "https://accounts.google.com");
        assert_eq!(validate_login_url(Some("   ")).unwrap(), "https://accounts.google.com");
        assert_eq!(
            validate_login_url(Some("https://meet.google.com/abc-defg-hij")).unwrap(),
            "https://meet.google.com/abc-defg-hij"
        );
        assert!(validate_login_url(Some("file:///etc/passwd")).is_err());
        assert!(validate_login_url(Some("javascript:alert(1)")).is_err());
    }
}
