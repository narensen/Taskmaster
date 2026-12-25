//! Taskmaster for the desktop: start tm-daemon (the bundled sidecar) on this machine, open
//! its app in a window already signed in, and stop the daemon when the window closes.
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

#[cfg(target_os = "linux")]
mod vblank;

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The port the daemon tries first, so the window's address (and what it keeps, such
/// as the theme) is the same every launch.
const PREFERRED_PORT: u16 = 47737;

#[derive(Default)]
struct AppState {
    daemon: Mutex<Option<tm_launcher::Daemon>>,
    update: Mutex<Option<Update>>,
    daemon_url: Mutex<String>,
    init_script: Mutex<String>,
}

#[derive(Serialize)]
struct UpdateInfo {
    version: String,
    current: String,
    date: Option<String>,
    notes: Option<String>,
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
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    // Builders at work go on in the holder; the restarted app's daemon picks them up (H3).
    let daemon = state.daemon.lock().unwrap().take();
    if let Some(daemon) = daemon {
        daemon.hand_off();
    }
    app.restart();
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
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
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
    lock_webview_zoom(&win);
    let _ = win.show();
    let _ = win.set_focus();
    Ok(true)
}

/// Lock native WebView magnification and zoom level across Linux WebKitGTK and macOS WKWebView,
/// and enable microphone permission requests on Linux WebKitGTK so Voice Mode works in-app.
fn lock_webview_zoom(win: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    {
        let _ = win.with_webview(|wv| {
            use webkit2gtk::glib::object::ObjectExt;
            use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, WebViewExt};
            let inner = wv.inner();
            inner.set_zoom_level(1.0);
            follow_screen_rate(&inner);
            inner.connect_zoom_level_notify(|view| {
                if (view.zoom_level() - 1.0).abs() > 0.001 {
                    view.set_zoom_level(1.0);
                }
            });
            if let Some(settings) = inner.settings() {
                settings.set_enable_media_stream(true);
                settings.set_enable_webaudio(true);
            }
            // A dead web process leaves an empty window. Load the page again, but not in a loop.
            let last = std::cell::Cell::new(None::<std::time::Instant>);
            inner.connect_web_process_terminated(move |view, why| {
                eprintln!("the web view stopped ({why:?})");
                // The next web process inherits this.
                let _ = webkit2gtk::glib::setenv("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1", true);
                let now = std::time::Instant::now();
                if last.replace(Some(now)).is_none_or(|t| now.duration_since(t).as_secs() > 5) {
                    view.reload();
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
        let _ = win.with_webview(|wv| {
            // SAFETY: `wv.inner()` is the window's `WKWebView` pointer on macOS.
            unsafe {
                let wk_webview: *mut objc2::runtime::AnyObject = wv.inner().cast();
                let _: () = objc2::msg_send![wk_webview, setAllowsMagnification: false];
            }
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = win;
}

/// Paces the pages at the rate of the screen the window is on, also after it moves to another one.
#[cfg(target_os = "linux")]
fn follow_screen_rate(view: &webkit2gtk::WebView) {
    use gtk::prelude::*;
    let read = |w: &gtk::Widget| {
        if let Some(win) = w.window()
            && let Some(screen) = win.display().monitor_at_window(&win)
        {
            vblank::set_rate(screen.refresh_rate());
        }
    };
    let widget: &gtk::Widget = view.upcast_ref();
    read(widget);
    widget.connect_realize(read);
    if let Some(top) = widget.toplevel() {
        top.connect_configure_event(move |w, _| {
            read(w);
            false
        });
    }
}

fn open_route_in_main(app: &tauri::AppHandle, route: &str) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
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

fn main() {
    // Ubuntu/GNOME often exports NO_AT_BRIDGE=1, which hides WebKitGTK windows from AT-SPI2
    // so Wayland helpers cannot detect when Taskmaster's own window covers the screen.
    // SAFETY: called once at startup before any threads or GTK are initialized.
    unsafe {
        std::env::remove_var("NO_AT_BRIDGE");
        // WebKit's Skia worker threads crash inside NVIDIA's EGL library, which leaves the window blank.
        // Without them WebKit still paints on the graphics card, from its own thread. After a crash the
        // app paints on the processor instead: slower, but it does not touch that library.
        #[cfg(target_os = "linux")]
        if std::path::Path::new("/proc/driver/nvidia/version").exists() && std::env::var_os("WEBKIT_SKIA_GPU_PAINTING_THREADS").is_none() {
            std::env::set_var("WEBKIT_SKIA_GPU_PAINTING_THREADS", "0");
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

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            check_update,
            install_update,
            app_version,
            toggle_orb_window,
            open_main_route,
            restore_main_window,
            snapshot_windows,
            capture_os_snapshot
        ])
        .setup(|app| {
            let program = sidecar()?;
            let web = app.path().resource_dir()?.join("web");
            let project = std::env::var_os("TASKMASTER_PROJECT").map(PathBuf::from).unwrap_or_else(tm_launcher::default_project);
            let daemon = tm_launcher::start(&tm_launcher::Launch {
                program: &program,
                project: &project,
                web: web.join("index.html").is_file().then_some(web.as_path()),
                port: Some(PREFERRED_PORT),
            })?;
            // The window opens signed in: the token goes where the app keeps it, and zoom
            // triggers are blocked in capture phase before any page script runs.
            let script = format!(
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
                serde_json::to_string(&daemon.token)?
            );
            let url = format!("{}/", daemon.url).parse()?;
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("Taskmaster")
                .inner_size(1360.0, 860.0)
                .min_inner_size(880.0, 600.0)
                .background_color(tauri::window::Color(7, 7, 9, 255))
                .zoom_hotkeys_enabled(false)
                .initialization_script(&script);
            // The app draws its own title bar on the same surface as everything else. macOS
            // keeps its traffic lights, over the app; elsewhere the app draws the controls.
            #[cfg(target_os = "macos")]
            let window = window.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
            #[cfg(not(target_os = "macos"))]
            let window = window.decorations(false);
            let built = window.build()?;
            lock_webview_zoom(&built);
            {
                let st = app.state::<AppState>();
                *st.daemon_url.lock().unwrap() = daemon.url.clone();
                *st.init_script.lock().unwrap() = script.clone();
                *st.daemon.lock().unwrap() = Some(daemon);
            }

            if let (Ok(show_item), Ok(comp_item), Ok(orb_item), Ok(quit_item)) = (
                MenuItemBuilder::with_id("show", "Show Main Window").build(app),
                MenuItemBuilder::with_id("computer", "Open Computer (/computer)").build(app),
                MenuItemBuilder::with_id("orb", "Toggle Floating Bot Orb").build(app),
                MenuItemBuilder::with_id("quit", "Quit Taskmaster").build(app),
            ) && let Ok(menu) = MenuBuilder::new(app)
                .items(&[&show_item, &comp_item, &orb_item, &quit_item])
                .build()
            {
                let mut tray = TrayIconBuilder::new()
                    .menu(&menu)
                    .tooltip("Taskmaster")
                    .on_menu_event(|app, ev| match ev.id().as_ref() {
                        "show" => {
                            let _ = open_route_in_main(app, "/");
                        }
                        "computer" => {
                            let _ = open_route_in_main(app, "/computer");
                        }
                        "orb" => {
                            let _ = toggle_orb_inner(app);
                        }
                        "quit" => app.exit(0),
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, ev| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            let _ = open_route_in_main(tray.app_handle(), "/");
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
        .run(|app, event| {
            if let RunEvent::Exit = event {
                // Stop the daemon and everything it started with the app.
                app.state::<AppState>().daemon.lock().unwrap().take();
            }
        });
}
