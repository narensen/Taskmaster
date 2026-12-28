//! Taskmaster for the desktop: start tm-daemon (the bundled sidecar) on this machine, open
//! its app in a window already signed in, and keep working in the background when closed.
//!
//! The window has no system title bar (macOS keeps its traffic lights): the web app draws
//! its own, with its own window controls, and sends desktop notifications through the
//! notification plugin.
//!
//! Updates come from GitHub Releases through the Tauri updater: `check_update` reads
//! `latest.json`, and `install_update` downloads the installer, checks its signature
//! against the public key built into the app, installs it, hands the daemon's running
//! builders to the next daemon, and restarts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;
mod shortcut;
mod single_instance;
mod supervisor;
#[cfg(target_os = "linux")]
mod vblank;
mod webview_recovery;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Update, UpdaterExt};

/// The port the daemon tries first, so the window's address (and what it keeps, such
/// as the theme) is the same every launch.
const PREFERRED_PORT: u16 = 47737;

const FIRST_HIDE_NOTIFICATION: &str =
    "Taskmaster is still working in the background. Open it again from its icon.";

#[derive(Clone)]
struct LaunchSpec {
    program: PathBuf,
    project: PathBuf,
    web: Option<PathBuf>,
    port: u16,
}

#[derive(Clone)]
enum DaemonHealth {
    Running { port: Option<u16>, attached: bool },
    Restarting { attempt: usize, max_attempts: usize },
    Stopped { reason: String },
}

impl Default for DaemonHealth {
    fn default() -> Self {
        Self::Stopped { reason: "Not started yet.".into() }
    }
}

struct AppState {
    daemon: Mutex<Option<tm_launcher::Daemon>>,
    daemon_health: Mutex<DaemonHealth>,
    daemon_started_at: Mutex<Instant>,
    restart_tracker: Mutex<supervisor::RestartTracker>,
    launch_spec: Mutex<Option<LaunchSpec>>,
    update: Mutex<Option<Update>>,
    daemon_url: Mutex<String>,
    daemon_token: Mutex<String>,
    init_script: Mutex<String>,
    settings: Mutex<settings::DesktopSettings>,
    quitting: Arc<AtomicBool>,
    pending_reconnect: AtomicBool,
    instance_listener: Mutex<Option<single_instance::ListenerHandle>>,
    /// Recovery state for the main window only (reported in Settings -> Advanced).
    main_webview_recovery: Mutex<webview_recovery::WebviewRecovery>,
    /// Separate recovery state for the floating orb so orb crashes cannot push the main window to CPU mode.
    orb_webview_recovery: Mutex<webview_recovery::WebviewRecovery>,
    /// Tied strictly to the main window's webview; orb termination never consumes this flag.
    main_intentional_restart: AtomicBool,
}

impl Default for AppState {
    fn default() -> Self {
        let initial_cpu = std::env::var("WEBKIT_SKIA_ENABLE_CPU_RENDERING")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        Self {
            daemon: Mutex::new(None),
            daemon_health: Mutex::new(DaemonHealth::default()),
            daemon_started_at: Mutex::new(Instant::now()),
            restart_tracker: Mutex::new(supervisor::RestartTracker::default()),
            launch_spec: Mutex::new(None),
            update: Mutex::new(None),
            daemon_url: Mutex::new(String::new()),
            daemon_token: Mutex::new(String::new()),
            init_script: Mutex::new(String::new()),
            settings: Mutex::new(settings::DesktopSettings::default()),
            quitting: Arc::new(AtomicBool::new(false)),
            pending_reconnect: AtomicBool::new(false),
            instance_listener: Mutex::new(None),
            main_webview_recovery: Mutex::new(webview_recovery::WebviewRecovery::from_initial_env(
                initial_cpu,
            )),
            orb_webview_recovery: Mutex::new(webview_recovery::WebviewRecovery::from_initial_env(
                initial_cpu,
            )),
            main_intentional_restart: AtomicBool::new(false),
        }
    }
}

#[derive(Serialize)]
struct DrawingModeInfo {
    mode: &'static str,
    is_slow: bool,
    crashes_in_window: usize,
}

/// Sent to the main window as `update-progress` while an installer downloads.
#[derive(Clone, Serialize)]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
}

#[derive(Serialize)]
struct UpdateInfo {
    version: String,
    current: String,
    date: Option<String>,
    notes: Option<String>,
}

#[derive(Serialize)]
struct BackgroundState {
    keep_working_on_close: bool,
    start_on_login: bool,
    autostart_supported: bool,
    daemon_status: String,
    daemon_detail: String,
    daemon_attached: bool,
}

fn build_background_state(state: &AppState) -> BackgroundState {
    let cfg = state.settings.lock().unwrap().clone();
    let health = state.daemon_health.lock().unwrap().clone();
    let (daemon_status, daemon_detail, daemon_attached) = match health {
        DaemonHealth::Running { port, attached } => {
            let detail = match (port, attached) {
                (Some(p), true) => format!("Connected to existing service on port {p}."),
                (Some(p), false) => format!("Running on port {p}."),
                (None, true) => "Connected to existing service.".into(),
                (None, false) => "Running.".into(),
            };
            ("running".into(), detail, attached)
        }
        DaemonHealth::Restarting { attempt, max_attempts } => (
            "restarting".into(),
            format!("Restarting background service ({attempt} of {max_attempts})…"),
            false,
        ),
        DaemonHealth::Stopped { reason } => ("stopped".into(), reason, false),
    };
    BackgroundState {
        keep_working_on_close: cfg.keep_working_on_close,
        start_on_login: cfg.start_on_login,
        autostart_supported: settings::autostart_supported(),
        daemon_status,
        daemon_detail,
        daemon_attached,
    }
}

fn set_vblank_hidden(hidden: bool) {
    #[cfg(target_os = "linux")]
    vblank::set_hidden(hidden);
    #[cfg(not(target_os = "linux"))]
    let _ = hidden;
}

fn build_init_script(token: &str) -> Result<String, serde_json::Error> {
    Ok(format!(
        concat!(
            "try {{ localStorage.setItem('taskmaster.token', {}); localStorage.removeItem('taskmaster.server'); }} catch (e) {{}}\n",
            "if (!window.__tmZoomLocked) {{\n",
            "  window.__tmZoomLocked = true;\n",
            "  document.addEventListener('wheel', function(e) {{ if (e.ctrlKey || e.metaKey) e.preventDefault(); }}, {{ passive: false, capture: true }});\n",
            "  document.addEventListener('keydown', function(e) {{ if ((e.ctrlKey || e.metaKey) && (['+', '-', '=', '_', '0'].includes(e.key) || ['NumpadAdd', 'NumpadSubtract', 'Numpad0', 'Equal', 'Minus'].includes(e.code))) e.preventDefault(); }}, {{ capture: true }});\n",
            "  ['gesturestart','gesturechange','gestureend'].forEach(function(ev){{ document.addEventListener(ev, function(e){{ e.preventDefault(); }}, {{ passive: false, capture: true }}); }});\n",
            "  ['touchstart','touchmove'].forEach(function(ev){{ document.addEventListener(ev, function(e){{ if (e.touches && e.touches.length > 1 && e.cancelable) e.preventDefault(); }}, {{ passive: false, capture: true }}); }});\n",
            "}}"
        ),
        serde_json::to_string(token)?
    ))
}

fn reconnect_webview(win: &tauri::WebviewWindow, url: &str, token: &str) {
    let Ok(token_json) = serde_json::to_string(token) else { return };
    let Ok(url_json) = serde_json::to_string(url.trim_end_matches('/')) else { return };
    let js = format!(
        "try {{ localStorage.setItem('taskmaster.token', {token_json}); localStorage.removeItem('taskmaster.server'); }} catch (e) {{}}\n\
         if (window.location.origin !== {url_json}) {{\n\
           window.location.replace({url_json} + window.location.pathname + window.location.search + window.location.hash);\n\
         }} else {{\n\
           window.location.reload();\n\
         }}"
    );
    let _ = win.eval(js);
}

fn log_webview_event(line: &str) {
    let path = settings::webview_log_path();
    let _ = webview_recovery::append_log_line(&path, line, webview_recovery::MAX_WEBVIEW_LOG_BYTES);
}

#[cfg(target_os = "linux")]
fn apply_drawing_mode_env(mode: webview_recovery::DrawingMode) {
    let _ = webkit2gtk::glib::setenv(
        "WEBKIT_SKIA_ENABLE_CPU_RENDERING",
        mode.cpu_env_value(),
        true,
    );
}

fn check_stable_gpu_return(app: &tauri::AppHandle, restart_if_hidden: bool) {
    let state = app.state::<AppState>();
    let returned = {
        let mut rec = state.main_webview_recovery.lock().unwrap();
        rec.maybe_return_to_gpu(Instant::now())
    };
    if !returned {
        return;
    }
    #[cfg(target_os = "linux")]
    apply_drawing_mode_env(webview_recovery::DrawingMode::Gpu);
    let line = webview_recovery::format_mode_log(
        webview_recovery::unix_now_secs(),
        "mode_change",
        webview_recovery::DrawingMode::Gpu,
        "stable_period",
    );
    log_webview_event(&line);
    if restart_if_hidden {
        restart_main_webview_inner(app, false);
    }
}

fn restart_main_webview_inner(app: &tauri::AppHandle, record_user_restart: bool) {
    let state = app.state::<AppState>();
    {
        let mut rec = state.main_webview_recovery.lock().unwrap();
        rec.reset_to_gpu();
    }
    #[cfg(target_os = "linux")]
    apply_drawing_mode_env(webview_recovery::DrawingMode::Gpu);
    if record_user_restart {
        let line = webview_recovery::format_mode_log(
            webview_recovery::unix_now_secs(),
            "restart",
            webview_recovery::DrawingMode::Gpu,
            "user",
        );
        log_webview_event(&line);
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = handle.get_webview_window("main") else {
            return;
        };
        #[cfg(target_os = "linux")]
        {
            handle
                .state::<AppState>()
                .main_intentional_restart
                .store(true, Ordering::Release);
            let terminated = win
                .with_webview(|wv| {
                    use webkit2gtk::WebViewExt;
                    wv.inner().terminate_web_process();
                })
                .is_ok();
            if !terminated {
                handle
                    .state::<AppState>()
                    .main_intentional_restart
                    .store(false, Ordering::Release);
                let _ = win.eval("window.location.reload();");
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = win.eval("window.location.reload();");
        }
    });
}

fn show_main_window(app: &tauri::AppHandle) {
    set_vblank_hidden(false);
    check_stable_gpu_return(app, false);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        let state = app.state::<AppState>();
        let reopen_mode = state
            .main_webview_recovery
            .lock()
            .unwrap()
            .try_recover_on_reopen(Instant::now());
        if let Some(mode) = reopen_mode {
            #[cfg(target_os = "linux")]
            apply_drawing_mode_env(mode);
            let line = webview_recovery::format_mode_log(
                webview_recovery::unix_now_secs(),
                "reopen_retry",
                mode,
                "show_window",
            );
            log_webview_event(&line);
            #[cfg(target_os = "linux")]
            {
                let _ = win.with_webview(|wv| {
                    use webkit2gtk::WebViewExt;
                    wv.inner().reload();
                });
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = win.eval("window.location.reload();");
            }
            return;
        }
        if state.pending_reconnect.swap(false, Ordering::AcqRel) {
            let url = state.daemon_url.lock().unwrap().clone();
            let token = state.daemon_token.lock().unwrap().clone();
            if !url.is_empty() && !token.is_empty() {
                reconnect_webview(&win, &url, &token);
            }
        }
    }
}

fn hide_main_window(app: &tauri::AppHandle, win: &tauri::Window) {
    let _ = win.hide();
    set_vblank_hidden(true);
    check_stable_gpu_return(app, true);

    let state = app.state::<AppState>();
    let should_notify = {
        let mut cfg = state.settings.lock().unwrap();
        if !cfg.hidden_notice_shown {
            cfg.hidden_notice_shown = true;
            let _ = settings::save_to(&settings::settings_path(), &cfg);
            true
        } else {
            false
        }
    };
    if should_notify {
        let _ = app
            .notification()
            .builder()
            .title("Taskmaster")
            .body(FIRST_HIDE_NOTIFICATION)
            .show();
    }
}

fn install_daemon_state(state: &AppState, daemon: tm_launcher::Daemon) {
    let url = daemon.url.clone();
    let token = daemon.token.clone();
    let port = daemon.port();
    let attached = !daemon.owned();
    let _ = settings::write_saved_token(&settings::token_path(), &token);
    if let Ok(script) = build_init_script(&token) {
        *state.init_script.lock().unwrap() = script;
    }
    *state.daemon_url.lock().unwrap() = url;
    *state.daemon_token.lock().unwrap() = token;
    *state.daemon_health.lock().unwrap() = DaemonHealth::Running { port, attached };
    *state.daemon_started_at.lock().unwrap() = Instant::now();
    *state.daemon.lock().unwrap() = Some(daemon);
}

fn notify_webviews_reconnected(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    let url = state.daemon_url.lock().unwrap().clone();
    let token = state.daemon_token.lock().unwrap().clone();
    if url.is_empty() || token.is_empty() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let st = handle.state::<AppState>();
        if let Some(main_win) = handle.get_webview_window("main") {
            if main_win.is_visible().unwrap_or(false) {
                reconnect_webview(&main_win, &url, &token);
            } else {
                st.pending_reconnect.store(true, Ordering::Release);
            }
        }
        if let Some(orb_win) = handle.get_webview_window("orb")
            && orb_win.is_visible().unwrap_or(false)
        {
            reconnect_webview(&orb_win, &url, &token);
        }
    });
}

fn sleep_interruptible(duration: Duration, quitting: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if quitting.load(Ordering::Acquire) {
            return false;
        }
        let step = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(100));
        std::thread::sleep(step);
    }
    !quitting.load(Ordering::Acquire)
}

fn spawn_daemon_supervisor(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let quitting = Arc::clone(&app.state::<AppState>().quitting);
        while !quitting.load(Ordering::Acquire) {
            if !sleep_interruptible(Duration::from_secs(2), &quitting) {
                break;
            }
            let state = app.state::<AppState>();
            let died = {
                let mut guard = state.daemon.lock().unwrap();
                match guard.as_mut() {
                    Some(daemon) => {
                        if daemon.alive() {
                            false
                        } else {
                            // Drop the dead daemon handle before restarting on the same port.
                            guard.take();
                            true
                        }
                    }
                    None => false,
                }
            };
            if !died || quitting.load(Ordering::Acquire) {
                continue;
            }

            let mut uptime = state.daemon_started_at.lock().unwrap().elapsed();
            loop {
                if quitting.load(Ordering::Acquire) {
                    break;
                }
                let next_step = {
                    let mut tracker = state.restart_tracker.lock().unwrap();
                    let delay = tracker.on_exit(uptime);
                    delay.map(|d| (d, tracker.failures(), tracker.max_failures()))
                };
                let Some((delay, attempt, max_attempts)) = next_step else {
                    *state.daemon_health.lock().unwrap() = DaemonHealth::Stopped {
                        reason: "Background service stopped after repeated failures.".into(),
                    };
                    break;
                };
                *state.daemon_health.lock().unwrap() =
                    DaemonHealth::Restarting { attempt, max_attempts };

                if !sleep_interruptible(delay, &quitting) {
                    break;
                }

                let Some(spec) = state.launch_spec.lock().unwrap().clone() else {
                    *state.daemon_health.lock().unwrap() = DaemonHealth::Stopped {
                        reason: "Background service configuration unavailable.".into(),
                    };
                    break;
                };

                match tm_launcher::start(&tm_launcher::Launch {
                    program: &spec.program,
                    project: &spec.project,
                    web: spec.web.as_deref(),
                    port: Some(spec.port),
                    existing_token: None,
                }) {
                    Ok(new_daemon) => {
                        install_daemon_state(&state, new_daemon);
                        notify_webviews_reconnected(&app);
                        break;
                    }
                    Err(err) => {
                        eprintln!("failed to restart tm-daemon (attempt {attempt}/{max_attempts}): {err}");
                        uptime = Duration::ZERO;
                    }
                }
            }
        }
    });
}

#[tauri::command]
async fn check_update(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<Option<UpdateInfo>, String> {
    let found = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    let Some(update) = found else { return Ok(None) };
    let info = UpdateInfo {
        version: update.version.clone(),
        current: update.current_version.clone(),
        date: update.date.map(|d| d.to_string()),
        notes: update.body.clone(),
    };
    *state.update.lock().unwrap() = Some(update);
    Ok(Some(info))
}

#[tauri::command]
async fn install_update(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let update = state.update.lock().unwrap().take().ok_or("check for updates first")?;
    // The plugin refuses an installer whose signature does not match the built-in key.
    // Chunks are small and many: the page hears once per percent, or per megabyte when the size is unknown.
    let mut downloaded = 0u64;
    let mut last_step = None;
    let on_chunk = |chunk: usize, total: Option<u64>| {
        downloaded += chunk as u64;
        let step = match total {
            Some(total) if total > 0 => downloaded * 100 / total,
            _ => downloaded / 1_000_000,
        };
        if last_step.replace(step) != Some(step) {
            let _ = app.emit_to("main", "update-progress", UpdateProgress { downloaded, total });
        }
    };
    update.download_and_install(on_chunk, || {}).await.map_err(|e| e.to_string())?;
    state.quitting.store(true, Ordering::Release);
    // Builders at work go on in the holder; the restarted app's daemon picks them up (H3).
    let daemon = state.daemon.lock().unwrap().take();
    if let Some(daemon) = daemon {
        daemon.hand_off();
    }
    app.restart();
}

#[tauri::command]
fn get_background_state(state: tauri::State<'_, AppState>) -> BackgroundState {
    build_background_state(&state)
}

#[tauri::command]
fn get_drawing_mode(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> DrawingModeInfo {
    check_stable_gpu_return(&app, false);
    let mut rec = state.main_webview_recovery.lock().unwrap();
    let mode = rec.mode();
    let crashes_in_window = rec.crashes_in_window(Instant::now());
    DrawingModeInfo {
        mode: mode.as_str(),
        is_slow: mode.is_slow(),
        crashes_in_window,
    }
}

#[tauri::command]
fn restart_webview(app: tauri::AppHandle) -> Result<(), String> {
    restart_main_webview_inner(&app, true);
    Ok(())
}

#[tauri::command]
fn set_keep_working_on_close(
    enabled: bool,
    state: tauri::State<'_, AppState>,
) -> Result<BackgroundState, String> {
    {
        let mut cfg = state.settings.lock().unwrap();
        cfg.keep_working_on_close = enabled;
        settings::save_to(&settings::settings_path(), &cfg)?;
    }
    Ok(build_background_state(&state))
}

#[tauri::command]
async fn get_talk_shortcut() -> shortcut::TalkShortcut {
    shortcut::state(&shortcut::gsettings)
}

#[tauri::command]
async fn set_talk_shortcut(enabled: bool) -> Result<shortcut::TalkShortcut, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    shortcut::set(&shortcut::gsettings, enabled, &exe)
}

#[tauri::command]
fn set_start_on_login(
    enabled: bool,
    state: tauri::State<'_, AppState>,
) -> Result<BackgroundState, String> {
    if !settings::autostart_supported() {
        return Err("Start on login is not supported on this platform.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    settings::sync_autostart(&settings::autostart_path(), enabled, &exe)?;
    {
        let mut cfg = state.settings.lock().unwrap();
        cfg.start_on_login = enabled;
        settings::save_to(&settings::settings_path(), &cfg)?;
    }
    Ok(build_background_state(&state))
}

#[tauri::command]
async fn restart_daemon(app: tauri::AppHandle) -> Result<BackgroundState, String> {
    let spec = app
        .state::<AppState>()
        .launch_spec
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "Background service configuration unavailable.".to_string())?;
    {
        let state = app.state::<AppState>();
        state.restart_tracker.lock().unwrap().reset();
        state.daemon.lock().unwrap().take();
        *state.daemon_health.lock().unwrap() =
            DaemonHealth::Restarting { attempt: 1, max_attempts: 1 };
    }
    let started = tauri::async_runtime::spawn_blocking(move || {
        tm_launcher::start(&tm_launcher::Launch {
            program: &spec.program,
            project: &spec.project,
            web: spec.web.as_deref(),
            port: Some(spec.port),
            existing_token: None,
        })
    })
    .await
    .map_err(|e| e.to_string())?;

    let state = app.state::<AppState>();
    match started {
        Ok(new_daemon) => {
            install_daemon_state(&state, new_daemon);
            notify_webviews_reconnected(&app);
            Ok(build_background_state(&state))
        }
        Err(err) => {
            *state.daemon_health.lock().unwrap() =
                DaemonHealth::Stopped { reason: format!("Could not start background service: {err}") };
            Err(err.to_string())
        }
    }
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle, state: tauri::State<'_, AppState>) {
    state.quitting.store(true, Ordering::Release);
    app.exit(0);
}

#[tauri::command]
fn toggle_orb_window(app: tauri::AppHandle) -> Result<bool, String> {
    toggle_orb_inner(&app)
}

#[tauri::command]
fn open_main_route(app: tauri::AppHandle, route: String) -> Result<(), String> {
    open_route_in_main(&app, &route)
}

#[tauri::command]
fn restore_main_window(app: tauri::AppHandle) -> Result<(), String> {
    show_main_window(&app);
    Ok(())
}

#[tauri::command]
async fn snapshot_windows() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        if let Ok(out) = std::process::Command::new("wmctrl").arg("-lp").output()
            && out.status.success()
        {
            let wins = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            return Ok(wins);
        }
        Ok(Vec::new())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn capture_os_snapshot(target_path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out_path = PathBuf::from(&target_path);
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if cfg!(target_os = "macos") {
            let st = std::process::Command::new("screencapture")
                .args(["-x", &target_path])
                .status()
                .map_err(|e| e.to_string())?;
            if st.success() {
                return Ok(target_path);
            }
        } else {
            for (bin, args) in [
                ("import", vec!["-window", "root", target_path.as_str()]),
                ("scrot", vec![target_path.as_str()]),
                ("gnome-screenshot", vec!["-f", target_path.as_str()]),
            ] {
                if let Ok(st) = std::process::Command::new(bin).args(&args).status()
                    && st.success()
                {
                    return Ok(out_path.display().to_string());
                }
            }
        }
        Err("No OS screenshot command succeeded in this environment".into())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn toggle_orb_inner(app: &tauri::AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("orb") {
        let visible = win.is_visible().unwrap_or(false);
        if visible {
            win.hide().map_err(|e| e.to_string())?;
            return Ok(false);
        }
        win.show().map_err(|e| e.to_string())?;
        let _ = win.set_focus();
        return Ok(true);
    }
    let state = app.state::<AppState>();
    let base = state.daemon_url.lock().unwrap().clone();
    let script = state.init_script.lock().unwrap().clone();
    if base.is_empty() {
        return Err("daemon URL not ready".into());
    }
    let url: tauri::Url = format!("{}/orb", base.trim_end_matches('/'))
        .parse()
        .map_err(|e| format!("{e}"))?;
    let build_orb = |transparent: bool| {
        let mut b = WebviewWindowBuilder::new(app, "orb", WebviewUrl::External(url.clone()))
            .title("Taskmaster Orb")
            .inner_size(260.0, 320.0)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .zoom_hotkeys_enabled(false)
            .initialization_script(&script);
        if transparent {
            b = b.transparent(true);
        }
        b.build()
    };
    let win = build_orb(true)
        .or_else(|_| build_orb(false))
        .map_err(|e| e.to_string())?;
    lock_webview_zoom(app, &win);
    let _ = win.show();
    let _ = win.set_focus();
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminationOutcome {
    IntentionalReload,
    Crash {
        action: webview_recovery::RecoveryAction,
        mode: webview_recovery::DrawingMode,
        crashes: usize,
    },
}

fn decide_web_process_termination(
    state: &AppState,
    is_main: bool,
    now: Instant,
) -> TerminationOutcome {
    if is_main
        && state
            .main_intentional_restart
            .swap(false, Ordering::AcqRel)
    {
        return TerminationOutcome::IntentionalReload;
    }
    let mut rec = if is_main {
        state.main_webview_recovery.lock().unwrap()
    } else {
        state.orb_webview_recovery.lock().unwrap()
    };
    let action = rec.on_crash(now);
    let mode = rec.mode();
    let crashes = rec.crashes_in_window(now);
    TerminationOutcome::Crash { action, mode, crashes }
}

/// Lock native WebView magnification and zoom level across Linux WebKitGTK and macOS WKWebView,
/// and enable microphone permission requests on Linux WebKitGTK so Voice Mode works in-app.
fn lock_webview_zoom(app: &tauri::AppHandle, win: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    {
        let app_handle = app.clone();
        let is_main = win.label() == "main";
        let _ = win.with_webview(move |wv| {
            use webkit2gtk::glib::object::ObjectExt;
            use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, WebViewExt};
            let inner = wv.inner();
            inner.set_zoom_level(1.0);
            follow_screen_rate(&inner, is_main);
            inner.connect_zoom_level_notify(|view| {
                if (view.zoom_level() - 1.0).abs() > 0.001 {
                    view.set_zoom_level(1.0);
                }
            });
            if let Some(settings) = inner.settings() {
                settings.set_hardware_acceleration_policy(
                    webkit2gtk::HardwareAccelerationPolicy::Always,
                );
                settings.set_enable_webgl(true);
                settings.set_enable_smooth_scrolling(true);
                settings.set_enable_media_stream(true);
                settings.set_enable_webaudio(true);
            }
            // A dead web process leaves an empty window. Main and orb keep separate recovery
            // trackers and `main_intentional_restart` is tied strictly to the main window's view.
            // Note: `WEBKIT_SKIA_ENABLE_CPU_RENDERING` is process-wide, so only the main window
            // updates it (any newly spawned orb web process inherits the current value, while an
            // orb crash cannot force the main window into slow CPU drawing).
            inner.connect_web_process_terminated(move |view, why| {
                let state = app_handle.state::<AppState>();
                match decide_web_process_termination(&state, is_main, Instant::now()) {
                    TerminationOutcome::IntentionalReload => {
                        apply_drawing_mode_env(webview_recovery::DrawingMode::Gpu);
                        view.reload();
                    }
                    TerminationOutcome::Crash { action, mode, crashes } => {
                        if is_main {
                            apply_drawing_mode_env(mode);
                        }
                        let reason = if is_main {
                            format!("{why:?}")
                        } else {
                            format!("orb_{why:?}")
                        };
                        eprintln!(
                            "the web view stopped ({reason}); mode={} action={}",
                            mode.as_str(),
                            action.as_str()
                        );
                        let line = webview_recovery::format_crash_log(
                            webview_recovery::unix_now_secs(),
                            &reason,
                            mode,
                            action,
                            crashes,
                        );
                        log_webview_event(&line);
                        if matches!(action, webview_recovery::RecoveryAction::Reload(_)) {
                            view.reload();
                        }
                    }
                }
            });
            inner.connect_permission_request(|_view, req| {
                if req.is::<UserMediaPermissionRequest>() {
                    req.allow();
                    return true;
                }
                false
            });
        });
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        let _ = win.with_webview(|wv| {
            // SAFETY: `wv.inner()` is the window's `WKWebView` pointer on macOS.
            unsafe {
                let wk_webview: *mut objc2::runtime::AnyObject = wv.inner().cast();
                let _: () = objc2::msg_send![wk_webview, setAllowsMagnification: false];
            }
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (app, win);
    }
}

/// Paces each window independently at the rate of the monitor it is on, also after dragging between monitors.
#[cfg(target_os = "linux")]
fn follow_screen_rate(view: &webkit2gtk::WebView, is_main: bool) {
    use gtk::prelude::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use webkit2gtk::glib::object::ObjectExt;

    let attached_clock = Rc::new(Cell::new(0usize));
    let window_rate = Rc::new(Cell::new(60_000u32));
    let window_hidden = Rc::new(Cell::new(false));
    let read = {
        let attached_clock = Rc::clone(&attached_clock);
        let window_rate = Rc::clone(&window_rate);
        let window_hidden = Rc::clone(&window_hidden);
        move |w: &gtk::Widget| {
            let visible = w.is_visible() && !window_hidden.get();
            vblank::set_visible_for(is_main, visible);
            if let Some(win) = w.window() {
                if let Some(screen) = win.display().monitor_at_window(&win) {
                    let hz = screen.refresh_rate();
                    if (24_000..=1_000_000).contains(&hz) {
                        window_rate.set(hz as u32);
                        vblank::set_rate_for(is_main, hz);
                    }
                }
                if let Some(fc) = win.frame_clock() {
                    let ptr = fc.as_ptr() as usize;
                    if attached_clock.get() != ptr {
                        attached_clock.set(ptr);
                        let rate_cell = Rc::clone(&window_rate);
                        let hidden_cell = Rc::clone(&window_hidden);
                        fc.connect_after_paint(move |clock| {
                            vblank::sync_frame_clock_interval_for(
                                clock,
                                rate_cell.get(),
                                hidden_cell.get(),
                            );
                        });
                    }
                }
            }
        }
    };
    let widget: &gtk::Widget = view.upcast_ref();
    read(widget);
    widget.connect_realize({
        let read = read.clone();
        move |w| read(w)
    });
    widget.connect_screen_changed({
        let read = read.clone();
        move |w, _| read(w)
    });
    widget.connect_notify_local(Some("scale-factor"), {
        let read = read.clone();
        move |w, _| read(w)
    });
    if let Some(top) = widget.toplevel() {
        top.connect_hide({
            let window_hidden = Rc::clone(&window_hidden);
            move |_| {
                window_hidden.set(true);
                vblank::set_visible_for(is_main, false);
            }
        });
        top.connect_show({
            let read = read.clone();
            let window_hidden = Rc::clone(&window_hidden);
            move |w| {
                window_hidden.set(false);
                read(w);
            }
        });
        top.connect_configure_event({
            let read = read.clone();
            move |w, _| {
                read(w);
                false
            }
        });
        top.connect_window_state_event({
            let read = read.clone();
            let window_hidden = Rc::clone(&window_hidden);
            move |w, ev| {
                let state = ev.new_window_state();
                let hidden = state.contains(gtk::gdk::WindowState::ICONIFIED)
                    || state.contains(gtk::gdk::WindowState::WITHDRAWN);
                window_hidden.set(hidden);
                read(w);
                webkit2gtk::glib::Propagation::Proceed
            }
        });
        top.connect_focus_in_event({
            let read = read.clone();
            move |w, _| {
                read(w);
                webkit2gtk::glib::Propagation::Proceed
            }
        });
        let weak_top = top.downgrade();
        top.screen().inspect(|screen| {
            let w_ref = weak_top.clone();
            let read = read.clone();
            screen.connect_monitors_changed(move |_| {
                if let Some(w) = w_ref.upgrade() {
                    read(&w);
                }
            });
        });
    }
    // On Wayland, dragging a window between monitors with the same scale factor may not emit
    // configure-event. A 2 s timer on 1 window (skipped while hidden) keeps the rate in sync.
    let weak = widget.downgrade();
    webkit2gtk::glib::timeout_add_seconds_local(2, move || {
        let Some(w) = weak.upgrade() else {
            return webkit2gtk::glib::ControlFlow::Break;
        };
        if w.is_visible() {
            read(&w);
        }
        webkit2gtk::glib::ControlFlow::Continue
    });
}

fn open_route_in_main(app: &tauri::AppHandle, route: &str) -> Result<(), String> {
    show_main_window(app);
    if let Some(win) = app.get_webview_window("main") {
        let target = if route.starts_with('/') { route.to_string() } else { format!("/{route}") };
        let route_json = serde_json::to_string(&target).map_err(|e| e.to_string())?;
        let _ = win.eval(format!(
            "window.history.pushState(null,'',{route_json});window.dispatchEvent(new PopStateEvent('popstate'));"
        ));
    }
    Ok(())
}

#[tauri::command]
fn app_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

/// The sidecar sits next to the app's own executable.
fn sidecar() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = if cfg!(windows) { "tm-daemon.exe" } else { "tm-daemon" };
    Ok(exe.parent().ok_or("the app has no folder")?.join(name))
}

fn preferred_port() -> u16 {
    std::env::var("TASKMASTER_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(PREFERRED_PORT)
}

/// WebKitGTK counts every picture of the 3D world as tens of megabytes of new memory, though it allocates
/// none, and so it cleaned up fifty times a second, stopping the page for about a millisecond each time.
/// These let it wait for half a gigabyte of counted memory or a share of 0.5% of the time, whichever comes
/// first, so real leftovers are still gone within a second. `bench/fps` runs with the same three.
#[cfg(target_os = "linux")]
const CALM_COLLECTOR: [(&str, &str); 3] = [
    ("JSC_gcMaxHeapSize", "536870912"),
    ("JSC_collectionTimerMaxPercentCPU", "0.005"),
    ("JSC_numberOfGCMarkers", "3"),
];

fn main() {
    let start_hidden = std::env::args().any(|arg| arg == "--hidden");
    let start_talking = std::env::args().any(|arg| arg == "--talk");
    let ask = match (start_talking, start_hidden) {
        (true, _) => single_instance::Ask::Talk,
        (_, true) => single_instance::Ask::Nothing,
        _ => single_instance::Ask::Show,
    };
    let start_hidden = start_hidden && !start_talking;

    // Enforce a single desktop instance before touching GTK, WebKit, or tm-daemon.
    let instance_guard = match single_instance::acquire_at(single_instance::socket_path(), ask) {
        Ok(single_instance::AcquireResult::Primary(guard)) => Some(guard),
        Ok(single_instance::AcquireResult::Secondary) => return,
        Err(err) => {
            eprintln!("single-instance lock failed (continuing): {err}");
            None
        }
    };

    // Ubuntu/GNOME often exports NO_AT_BRIDGE=1, which hides WebKitGTK windows from AT-SPI2
    // so Wayland helpers cannot detect when Taskmaster's own window covers the screen.
    // SAFETY: called once at startup before any threads or GTK are initialized.
    unsafe {
        std::env::remove_var("NO_AT_BRIDGE");
        // WebKit's Skia worker threads crash inside NVIDIA's EGL library, which leaves the window blank.
        // Without them WebKit still paints on the graphics card, from its own thread. After a crash the
        // app paints on the processor instead: slower, but it does not touch that library.
        #[cfg(target_os = "linux")]
        {
            let has_nvidia = std::path::Path::new("/proc/driver/nvidia/version").exists();
            if has_nvidia && std::env::var_os("WEBKIT_SKIA_GPU_PAINTING_THREADS").is_none() {
                std::env::set_var("WEBKIT_SKIA_GPU_PAINTING_THREADS", "0");
            }
            for (name, value) in CALM_COLLECTOR {
                if std::env::var_os(name).is_none() {
                    std::env::set_var(name, value);
                }
            }
            let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
            let gdk_backend = std::env::var("GDK_BACKEND").ok();
            let disable_dmabuf = std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok();
            let force_dmabuf = std::env::var("WEBKIT_FORCE_DMABUF_RENDERER").ok();
            if vblank::should_enable_nvidia_wayland_dmabuf(
                has_nvidia,
                wayland_display.as_deref(),
                gdk_backend.as_deref(),
                disable_dmabuf.as_deref(),
                force_dmabuf.as_deref(),
            ) {
                std::env::set_var("WEBKIT_FORCE_DMABUF_RENDERER", "1");
                if std::env::var_os("GDK_GL").is_none() {
                    std::env::set_var("GDK_GL", "always");
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    // SAFETY: called once at startup before any threads are spawned.
    unsafe {
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        if !existing.contains("--disable-pinch") {
            let next = if existing.is_empty() {
                "--disable-pinch".to_string()
            } else {
                format!("{existing} --disable-pinch")
            };
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", next);
        }
    }

    let instance_guard = Mutex::new(instance_guard);
    let program_file = single_instance::ProgramStamp::now();

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            check_update,
            install_update,
            app_version,
            get_background_state,
            get_drawing_mode,
            restart_webview,
            set_keep_working_on_close,
            set_start_on_login,
            restart_daemon,
            quit_app,
            get_talk_shortcut,
            set_talk_shortcut,
            toggle_orb_window,
            open_main_route,
            restore_main_window,
            snapshot_windows,
            capture_os_snapshot
        ])
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let state = app.state::<AppState>();
                if state.quitting.load(Ordering::Acquire) {
                    return;
                }
                let keep_working = state.settings.lock().unwrap().keep_working_on_close;
                if keep_working {
                    api.prevent_close();
                    hide_main_window(app, window);
                } else {
                    state.quitting.store(true, Ordering::Release);
                }
            }
        })
        .setup(move |app| {
            let loaded_settings = settings::load_from(&settings::settings_path());
            let program = sidecar()?;
            let web = app.path().resource_dir()?.join("web");
            let web_dir = web.join("index.html").is_file().then_some(web);
            let project = std::env::var_os("TASKMASTER_PROJECT")
                .map(PathBuf::from)
                .unwrap_or_else(tm_launcher::default_project);
            let port = preferred_port();
            let existing_token = std::env::var("TASKMASTER_TOKEN")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| settings::read_saved_token(&settings::token_path()));

            let daemon = tm_launcher::start(&tm_launcher::Launch {
                program: &program,
                project: &project,
                web: web_dir.as_deref(),
                port: Some(port),
                existing_token: existing_token.as_deref(),
            })?;
            let bound_port = daemon.port().unwrap_or(port);
            let script = build_init_script(&daemon.token)?;
            let url = format!("{}/{}", daemon.url, if start_talking { "?talk=1" } else { "" }).parse()?;

            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("Taskmaster")
                .inner_size(1360.0, 860.0)
                .min_inner_size(880.0, 600.0)
                .visible(!start_hidden)
                .background_color(tauri::window::Color(21, 10, 25, 255))
                .zoom_hotkeys_enabled(false)
                .initialization_script(&script);
            // The app draws its own title bar on the same surface as everything else. macOS
            // keeps its traffic lights, over the app; elsewhere the app draws the controls.
            #[cfg(target_os = "macos")]
            let window = window.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
            #[cfg(not(target_os = "macos"))]
            let window = window.decorations(false);
            let built = window.build()?;
            lock_webview_zoom(app.handle(), &built);
            if start_hidden {
                set_vblank_hidden(true);
            }

            {
                let st = app.state::<AppState>();
                *st.settings.lock().unwrap() = loaded_settings;
                *st.launch_spec.lock().unwrap() = Some(LaunchSpec {
                    program,
                    project,
                    web: web_dir,
                    port: bound_port,
                });
                install_daemon_state(&st, daemon);
                if let Some(guard) = instance_guard.lock().unwrap().take() {
                    let handle = app.handle().clone();
                    let listener = guard.spawn_listener(move |ask| {
                        if program_file.replaced() {
                            handle.state::<AppState>().quitting.store(true, Ordering::Release);
                            handle.exit(0);
                            return false;
                        }
                        let h = handle.clone();
                        let _ = handle.run_on_main_thread(move || {
                            show_main_window(&h);
                            if ask == single_instance::Ask::Talk
                                && let Some(win) = h.get_webview_window("main")
                            {
                                let _ = win.eval("window.dispatchEvent(new Event('taskmaster:talk'));");
                            }
                        });
                        true
                    });
                    *st.instance_listener.lock().unwrap() = Some(listener);
                }
            }

            spawn_daemon_supervisor(app.handle().clone());

            if let (Ok(show_item), Ok(orb_item), Ok(quit_item)) = (
                MenuItemBuilder::with_id("show", "Show Taskmaster").build(app),
                MenuItemBuilder::with_id("orb", "Toggle Floating Bot Orb").build(app),
                MenuItemBuilder::with_id("quit", "Quit Taskmaster").build(app),
            ) && let Ok(menu) = MenuBuilder::new(app)
                .items(&[&show_item, &orb_item, &quit_item])
                .build()
            {
                let mut tray = TrayIconBuilder::new()
                    .menu(&menu)
                    .tooltip("Taskmaster")
                    .on_menu_event(|app, ev| match ev.id().as_ref() {
                        "show" => {
                            show_main_window(app);
                        }
                        "orb" => {
                            let _ = toggle_orb_inner(app);
                        }
                        "quit" => {
                            app.state::<AppState>().quitting.store(true, Ordering::Release);
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, ev| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            show_main_window(tray.app_handle());
                        }
                    });
                if let Some(icon) = app.default_window_icon().cloned() {
                    tray = tray.icon(icon);
                }
                let _ = tray.build(app);
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Taskmaster could not start")
        .run(|app, event| match event {
            RunEvent::ExitRequested { api, .. } => {
                let state = app.state::<AppState>();
                if !state.quitting.load(Ordering::Acquire)
                    && state.settings.lock().unwrap().keep_working_on_close
                {
                    api.prevent_exit();
                }
            }
            RunEvent::Exit => {
                let state = app.state::<AppState>();
                state.quitting.store(true, Ordering::Release);
                // Stop the daemon only if we started it; attached daemons stay running.
                state.daemon.lock().unwrap().take();
                state.instance_listener.lock().unwrap().take();
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orb_crashes_do_not_consume_main_restart_flag_or_push_main_to_cpu() {
        let state = AppState::default();
        let t0 = Instant::now();

        // Main window requests an intentional restart.
        state.main_intentional_restart.store(true, Ordering::Release);

        // Two orb crashes happen before main finishes terminating.
        let orb1 = decide_web_process_termination(&state, false, t0);
        let orb2 = decide_web_process_termination(&state, false, t0 + Duration::from_secs(1));
        assert!(matches!(
            orb1,
            TerminationOutcome::Crash {
                mode: webview_recovery::DrawingMode::Gpu,
                ..
            }
        ));
        assert!(matches!(
            orb2,
            TerminationOutcome::Crash {
                mode: webview_recovery::DrawingMode::Cpu,
                ..
            }
        ));

        // Main's intentional restart flag must still be intact, and main's recovery state must still be GPU with 0 crashes.
        assert!(state.main_intentional_restart.load(Ordering::Acquire));
        assert_eq!(
            state.main_webview_recovery.lock().unwrap().mode(),
            webview_recovery::DrawingMode::Gpu
        );
        assert_eq!(
            state
                .main_webview_recovery
                .lock()
                .unwrap()
                .crashes_in_window(t0 + Duration::from_secs(2)),
            0
        );

        // Main's own termination consumes the intentional restart flag cleanly.
        assert_eq!(
            decide_web_process_termination(&state, true, t0 + Duration::from_secs(2)),
            TerminationOutcome::IntentionalReload
        );
        assert!(!state.main_intentional_restart.load(Ordering::Acquire));
    }
}
