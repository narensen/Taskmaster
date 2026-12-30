//! Desktop shell settings, token persistence, and XDG autostart entry management.
//!
//! All path resolution and file formatting live in pure functions so tests can run
//! against temporary directories without touching the user's real HOME or XDG paths.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const DESKTOP_SETTINGS_FILE: &str = "desktop.json";
const DESKTOP_TOKEN_FILE: &str = "desktop.token";
const WEBVIEW_LOG_FILE: &str = "webview.log";
const AUTOSTART_FILE: &str = "dev.taskmaster.desktop.desktop";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DesktopSettings {
    /// Hide the window instead of quitting when the user closes it.
    pub keep_working_on_close: bool,
    /// Start Taskmaster hidden when the user logs in (Linux XDG autostart).
    pub start_on_login: bool,
    /// Whether the one-time "still working in the background" notification was shown.
    pub hidden_notice_shown: bool,
    /// Automatically check for and stage desktop updates in the background.
    pub auto_update: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            keep_working_on_close: true,
            start_on_login: false,
            hidden_notice_shown: false,
            auto_update: true,
        }
    }
}

/// Whether "Start when I log in" is supported on this platform.
pub const fn autostart_supported() -> bool {
    cfg!(target_os = "linux")
}

fn non_empty_env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

fn config_root_from(xdg_config_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    if let Some(dir) = xdg_config_home.filter(|p| !p.as_os_str().is_empty()) {
        return dir.to_path_buf();
    }
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        return h.join(".config");
    }
    std::env::temp_dir().join("taskmaster-config")
}

fn state_root_from(xdg_state_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    if let Some(dir) = xdg_state_home.filter(|p| !p.as_os_str().is_empty()) {
        return dir.to_path_buf();
    }
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        return h.join(".local").join("state");
    }
    std::env::temp_dir().join("taskmaster-state")
}

fn cache_root_from(xdg_cache_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    if let Some(dir) = xdg_cache_home.filter(|p| !p.as_os_str().is_empty()) {
        return dir.to_path_buf();
    }
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        return h.join(".cache");
    }
    std::env::temp_dir().join("taskmaster-cache")
}

pub fn update_cache_dir_from(xdg_cache_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    cache_root_from(xdg_cache_home, home)
        .join("taskmaster")
        .join("updates")
}

pub fn update_cache_dir() -> PathBuf {
    let xdg = non_empty_env("XDG_CACHE_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    update_cache_dir_from(xdg.as_deref(), home.as_deref())
}

pub fn settings_path_from(xdg_config_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    config_root_from(xdg_config_home, home)
        .join("taskmaster")
        .join(DESKTOP_SETTINGS_FILE)
}

pub fn settings_path() -> PathBuf {
    let xdg = non_empty_env("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    settings_path_from(xdg.as_deref(), home.as_deref())
}

pub fn token_path_from(xdg_state_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    state_root_from(xdg_state_home, home)
        .join("taskmaster")
        .join(DESKTOP_TOKEN_FILE)
}

pub fn token_path() -> PathBuf {
    let xdg = non_empty_env("XDG_STATE_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    token_path_from(xdg.as_deref(), home.as_deref())
}

pub fn webview_log_path_from(xdg_state_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    state_root_from(xdg_state_home, home)
        .join("taskmaster")
        .join(WEBVIEW_LOG_FILE)
}

pub fn webview_log_path() -> PathBuf {
    let xdg = non_empty_env("XDG_STATE_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    webview_log_path_from(xdg.as_deref(), home.as_deref())
}

pub fn autostart_path_from(xdg_config_home: Option<&Path>, home: Option<&Path>) -> PathBuf {
    config_root_from(xdg_config_home, home)
        .join("autostart")
        .join(AUTOSTART_FILE)
}

pub fn autostart_path() -> PathBuf {
    let xdg = non_empty_env("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    autostart_path_from(xdg.as_deref(), home.as_deref())
}

/// Load settings from `path`, falling back to defaults if the file is missing or invalid.
pub fn load_from(path: &Path) -> DesktopSettings {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return DesktopSettings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Save settings atomically to `path`.
pub fn save_to(path: &Path, settings: &DesktopSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{body}\n")).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(())
}

/// Read a previously persisted daemon token (used only for attaching to an already-running
/// daemon on the preferred port).
pub fn read_saved_token(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Persist the paired daemon token with owner-only permissions on Unix.
pub fn write_saved_token(path: &Path, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("token.tmp");
    std::fs::write(&tmp, token).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(())
}

/// Escape an executable path for a `.desktop` `Exec=` field per the XDG Desktop Entry spec.
fn escape_desktop_exec(path: &Path) -> String {
    let s = path.to_string_lossy();
    let needs_quotes = s.is_empty()
        || s.chars().any(|c| {
            matches!(
                c,
                ' ' | '\t' | '\n' | '"' | '\'' | '\\' | '>' | '<' | '~' | '|' | '&' | ';' | '$' | '*' | '?' | '#' | '(' | ')' | '`'
            )
        });
    if !needs_quotes {
        return s.into_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Render the Linux XDG autostart `.desktop` entry that starts Taskmaster hidden.
pub fn render_autostart_entry(exec_path: &Path) -> String {
    let exec = escape_desktop_exec(exec_path);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Taskmaster\n\
         Comment=Personal bot app that keeps working in the background\n\
         Exec={exec} --hidden\n\
         Icon=taskmaster-desktop\n\
         Terminal=false\n\
         Categories=Development;Utility;\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Write or remove the XDG autostart entry. Never creates the file when `enabled` is false.
pub fn sync_autostart(path: &Path, enabled: bool, exec_path: &Path) -> Result<(), String> {
    if enabled {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let body = render_autostart_entry(exec_path);
        std::fs::write(path, body).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    } else if let Err(err) = std::fs::remove_file(path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("cannot remove {}: {err}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-desktop-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_keep_working_on_close_and_disable_autostart() {
        let d = DesktopSettings::default();
        assert!(d.keep_working_on_close);
        assert!(!d.start_on_login);
        assert!(!d.hidden_notice_shown);
        assert!(d.auto_update);
    }

    #[test]
    fn settings_round_trip_and_corrupt_fallback() {
        let dir = temp_dir("roundtrip");
        let path = settings_path_from(Some(&dir), None);

        // Missing file returns defaults.
        assert_eq!(load_from(&path), DesktopSettings::default());

        let custom = DesktopSettings {
            keep_working_on_close: false,
            start_on_login: true,
            hidden_notice_shown: true,
            auto_update: false,
        };
        save_to(&path, &custom).unwrap();
        assert_eq!(load_from(&path), custom);

        // Partial JSON fills missing fields from defaults.
        std::fs::write(&path, r#"{"hidden_notice_shown": true}"#).unwrap();
        let partial = load_from(&path);
        assert!(partial.keep_working_on_close);
        assert!(!partial.start_on_login);
        assert!(partial.hidden_notice_shown);
        assert!(partial.auto_update);

        // Corrupt JSON falls back cleanly to defaults.
        std::fs::write(&path, "{not valid json").unwrap();
        assert_eq!(load_from(&path), DesktopSettings::default());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn xdg_paths_prefer_xdg_over_home() {
        let xdg = Path::new("/tmp/xdg-cfg");
        let home = Path::new("/tmp/fake-home");
        assert_eq!(
            settings_path_from(Some(xdg), Some(home)),
            PathBuf::from("/tmp/xdg-cfg/taskmaster/desktop.json")
        );
        assert_eq!(
            settings_path_from(None, Some(home)),
            PathBuf::from("/tmp/fake-home/.config/taskmaster/desktop.json")
        );
        assert_eq!(
            autostart_path_from(Some(xdg), Some(home)),
            PathBuf::from("/tmp/xdg-cfg/autostart/dev.taskmaster.desktop.desktop")
        );
        assert_eq!(
            autostart_path_from(None, Some(home)),
            PathBuf::from("/tmp/fake-home/.config/autostart/dev.taskmaster.desktop.desktop")
        );
        assert_eq!(
            webview_log_path_from(Some(Path::new("/tmp/xdg-state")), Some(home)),
            PathBuf::from("/tmp/xdg-state/taskmaster/webview.log")
        );
        assert_eq!(
            webview_log_path_from(None, Some(home)),
            PathBuf::from("/tmp/fake-home/.local/state/taskmaster/webview.log")
        );
        assert_eq!(
            update_cache_dir_from(Some(Path::new("/tmp/xdg-cache")), Some(home)),
            PathBuf::from("/tmp/xdg-cache/taskmaster/updates")
        );
        assert_eq!(
            update_cache_dir_from(None, Some(home)),
            PathBuf::from("/tmp/fake-home/.cache/taskmaster/updates")
        );
        assert_eq!(
            update_cache_dir_from(None, None),
            std::env::temp_dir()
                .join("taskmaster-cache")
                .join("taskmaster")
                .join("updates")
        );
    }

    #[test]
    fn autostart_entry_text_starts_hidden_and_escapes_spaces() {
        let simple = render_autostart_entry(Path::new("/usr/bin/taskmaster-desktop"));
        assert!(simple.contains("[Desktop Entry]\n"));
        assert!(simple.contains("Type=Application\n"));
        assert!(simple.contains("Name=Taskmaster\n"));
        assert!(simple.contains("Exec=/usr/bin/taskmaster-desktop --hidden\n"));
        assert!(simple.contains("X-GNOME-Autostart-enabled=true\n"));

        let spaced = render_autostart_entry(Path::new("/opt/My Apps/taskmaster$1"));
        assert!(spaced.contains(r#"Exec="/opt/My Apps/taskmaster\$1" --hidden"#));
    }

    #[test]
    fn sync_autostart_never_creates_when_off_and_removes_when_turned_off() {
        let dir = temp_dir("autostart");
        let entry = autostart_path_from(Some(&dir), None);
        let exe = Path::new("/usr/bin/taskmaster-desktop");

        // Off from the start must not create the file or even the directory.
        sync_autostart(&entry, false, exe).unwrap();
        assert!(!entry.exists());

        // Turning on creates the entry with --hidden.
        sync_autostart(&entry, true, exe).unwrap();
        assert!(entry.is_file());
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.contains("--hidden"));

        // Turning off removes the entry cleanly.
        sync_autostart(&entry, false, exe).unwrap();
        assert!(!entry.exists());

        let _ = std::fs::remove_dir_all(dir);
    }
}
