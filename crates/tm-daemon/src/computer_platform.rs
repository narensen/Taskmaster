//! Cross-OS native computer-use backends for macOS and Windows (complementing Linux X11/Wayland).
//!
//! All helpers compile on every OS so pure command/script builders can be unit-tested on Linux CI
//! while dispatching natively on `#[cfg(target_os = "macos")]` and `#[cfg(target_os = "windows")]`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, bail};

/// Cross-platform home directory (`HOME` on Unix, `USERPROFILE` / `HOMEDRIVE+HOMEPATH` on Windows).
pub fn home_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(h);
    }
    if let Some(h) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(h);
    }
    if let (Some(drive), Some(path)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
        let mut combined = drive;
        combined.push(path);
        if !combined.is_empty() {
            return PathBuf::from(combined);
        }
    }
    std::env::temp_dir()
}

/// What the rest of the daemon expects of its surroundings, set once before any thread starts: `HOME`,
/// and an `sh` for project commands. Git for Windows ships one but leaves it off `PATH`; its folders go
/// last, so nothing of Windows is replaced.
#[cfg(windows)]
pub fn prepare_windows() {
    let set = |name: &str, value: &std::ffi::OsStr| {
        // SAFETY: called first thing in `main`, while this is the only thread.
        unsafe { std::env::set_var(name, value) }
    };
    if std::env::var_os("HOME").is_none_or(|h| h.is_empty()) {
        set("HOME", home_dir().as_os_str());
    }
    let mut path: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if path.iter().any(|dir| dir.join("sh.exe").is_file()) {
        return;
    }
    let beside_git = path.iter().filter(|dir| dir.join("git.exe").is_file()).filter_map(|dir| dir.parent()).map(Path::to_path_buf);
    let usual = [("ProgramFiles", "Git"), ("LOCALAPPDATA", r"Programs\Git")]
        .into_iter()
        .filter_map(|(var, rest)| std::env::var_os(var).map(|base| PathBuf::from(base).join(rest)));
    let Some(git) = beside_git.chain(usual).find(|root| root.join(r"bin\sh.exe").is_file()) else { return };
    path.extend([git.join("bin"), git.join(r"usr\bin")]);
    if let Ok(joined) = std::env::join_paths(path) {
        set("PATH", &joined);
    }
}

/// Cross-platform sensitive path segment check (normalizes both `/` and `\` separators).
pub fn is_sensitive_path(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        base.as_str(),
        ".env" | "hosts.json" | "vault.json" | "id_rsa" | "id_ed25519" | "owner_auth.json" | "sessions.json"
    ) || base.starts_with(".env.")
    {
        return true;
    }
    norm.contains("/.ssh/")
        || norm.contains("/.gnupg/")
        || norm.contains("/.aws/")
        || norm.contains("/.kube/")
        || norm.contains("/.taskmaster/vault")
}

/// Discover a Chrome / Chromium / Edge binary across Linux, macOS, and Windows.
pub fn find_chrome_binary() -> Option<String> {
    let path_candidates = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
        "chrome.exe",
        "msedge.exe",
    ];
    for bin in path_candidates {
        if crate::computer_use::has_bin(bin) {
            return Some(bin.to_string());
        }
    }
    let abs_candidates: Vec<PathBuf> = vec![
        // macOS app bundles
        PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        home_dir().join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        // Windows standard installs
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
    ];
    for p in abs_candidates {
        if p.is_file() {
            return Some(p.display().to_string());
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let user_chrome = local.join(r"Google\Chrome\Application\chrome.exe");
        if user_chrome.is_file() {
            return Some(user_chrome.display().to_string());
        }
    }
    None
}

/// Find a working Python executable across Linux, macOS, and Windows (`python3`, `python`, `py`).
pub fn find_python_executable() -> &'static str {
    if crate::computer_use::has_bin("python3") {
        "python3"
    } else if crate::computer_use::has_bin("python") {
        "python"
    } else {
        "python3"
    }
}

/// Detect the user's real default browser display name across Linux, macOS, and Windows.
pub fn detect_default_browser_name() -> Option<String> {
    if cfg!(target_os = "linux")
        && let Ok(out) = Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase();
        if raw.contains("google-chrome") || raw.contains("chrome") && !raw.contains("chromium") {
            return Some("Google Chrome".into());
        }
        if raw.contains("brave") {
            return Some("Brave".into());
        }
        if raw.contains("firefox") {
            return Some("Firefox".into());
        }
        if raw.contains("edge") {
            return Some("Microsoft Edge".into());
        }
        if raw.contains("chromium") {
            return Some("Chromium".into());
        }
    }
    if let Some(bin) = find_chrome_binary() {
        let low = bin.to_ascii_lowercase();
        if low.contains("google-chrome") || low.contains("google chrome") || low.ends_with("chrome.exe") {
            return Some("Google Chrome".into());
        }
        if low.contains("brave") {
            return Some("Brave".into());
        }
        if low.contains("edge") || low.contains("msedge") {
            return Some("Microsoft Edge".into());
        }
        return Some("Chromium".into());
    }
    if crate::computer_use::has_bin("firefox") {
        return Some("Firefox".into());
    }
    None
}

/// Cached one-time inventory of the user's laptop environment (default browser, installed apps,
/// available CLI tools, and personal folders) so bots know the machine's real reach immediately
/// without guessing (e.g., never searching for "Chromium" when Google Chrome is installed).
pub fn laptop_reach_summary() -> &'static str {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut lines = Vec::new();
        lines.push(format!(
            "Machine: {} ({}) · Home: {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            home_dir().display()
        ));
        if let Some(browser) = detect_default_browser_name() {
            lines.push(format!("Default browser: {browser} (use `open_url` or `switch_app` with this browser — do NOT search for other browsers like Chromium)"));
        }
        let app_names: Vec<String> = if cfg!(target_os = "macos") {
            macos_list_apps().into_iter().take(28).collect()
        } else if cfg!(target_os = "windows") {
            windows_list_apps().into_iter().take(28).collect()
        } else {
            crate::virtual_desktop::scan_desktop_apps()
                .into_iter()
                .map(|a| a.name)
                .filter(|n| !n.trim().is_empty())
                .take(28)
                .collect()
        };
        if !app_names.is_empty() {
            lines.push(format!("Installed desktop apps: {}", app_names.join(", ")));
        }
        let cli_candidates = [
            "git", "gh", "python3", "python", "node", "npm", "pnpm", "cargo", "rustc",
            "docker", "curl", "jq", "rg", "fd", "ffmpeg", "pandoc", "pdftotext",
            "libreoffice", "tesseract", "wpctl", "adb", "ssh",
        ];
        let clis: Vec<&str> = cli_candidates
            .into_iter()
            .filter(|c| crate::computer_use::has_bin(c))
            .collect();
        if !clis.is_empty() {
            lines.push(format!("Available local CLIs (via `use_terminal`): {}", clis.join(", ")));
        }
        let h = home_dir();
        let folders: Vec<&str> = ["Documents", "Downloads", "Desktop", "Pictures", "Music", "Videos", "Projects", "Taskmaster"]
            .into_iter()
            .filter(|f| h.join(f).is_dir())
            .collect();
        if !folders.is_empty() {
            lines.push(format!("Personal folders: ~/{}", folders.join(", ~/")));
        }
        lines.join("\n")
    })
}

// ============================================================================
// macOS Native Helpers (JXA CoreGraphics + osascript System Events + pbcopy)
// ============================================================================

/// Map a normalized key chord (e.g. `"ctrl+c"`, `"cmd+l"`, `"Return"`) into AppleScript
/// `(modifiers, key_or_code, is_key_code)`.
pub fn macos_applescript_key_spec(chord: &str) -> (Vec<&'static str>, String, bool) {
    let parts: Vec<&str> = chord.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
    let mut mods = Vec::new();
    let mut main_key = chord.trim();
    if parts.len() > 1 {
        for p in &parts[..parts.len() - 1] {
            match p.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" => mods.push("command down"),
                "ctrl" | "control" => mods.push("control down"),
                "alt" | "option" => mods.push("option down"),
                "shift" => mods.push("shift down"),
                _ => {}
            }
        }
        main_key = parts[parts.len() - 1];
    }
    let code: Option<u16> = match main_key.to_ascii_lowercase().as_str() {
        "return" | "enter" => Some(36),
        "tab" => Some(48),
        "space" => Some(49),
        "backspace" | "bs" => Some(51),
        "escape" | "esc" => Some(53),
        "delete" | "del" => Some(117),
        "left" => Some(123),
        "right" => Some(124),
        "down" => Some(125),
        "up" => Some(126),
        "home" => Some(115),
        "end" => Some(119),
        "pageup" | "prior" => Some(116),
        "pagedown" | "next" => Some(121),
        "f1" => Some(122),
        "f2" => Some(120),
        "f3" => Some(99),
        "f4" => Some(118),
        "f5" => Some(96),
        "f6" => Some(97),
        "f7" => Some(98),
        "f8" => Some(100),
        "f9" => Some(101),
        "f10" => Some(109),
        "f11" => Some(103),
        "f12" => Some(111),
        _ => None,
    };
    if let Some(c) = code {
        (mods, c.to_string(), true)
    } else {
        (mods, main_key.to_string(), false)
    }
}

fn escape_applescript(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn run_osascript(lang: Option<&str>, script: &str) -> anyhow::Result<String> {
    let mut cmd = Command::new("osascript");
    if let Some(l) = lang {
        cmd.args(["-l", l]);
    }
    cmd.args(["-e", script]);
    let out = cmd.output().context("failed to run osascript")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("osascript failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Build the zero-dependency JXA CoreGraphics script for macOS mouse events.
pub fn macos_jxa_mouse_script(
    action: &str,
    x: i64,
    y: i64,
    end_x: i64,
    end_y: i64,
    clicks: i64,
    dy: i64,
) -> String {
    match action {
        "move" => format!(
            "ObjC.import('CoreGraphics'); var p=$.CGPointMake({x},{y}); var e=$.CGEventCreateMouseEvent($(), $.kCGEventMouseMoved, p, 0); $.CGEventPost($.kCGHIDEventTap, e);"
        ),
        "click" | "double_click" => format!(
            "ObjC.import('CoreGraphics'); var p=$.CGPointMake({x},{y}); for (var i=1;i<={clicks};i++) {{ var d=$.CGEventCreateMouseEvent($(), $.kCGEventLeftMouseDown, p, 0); $.CGEventSetIntegerValueField(d, $.kCGMouseEventClickState, i); $.CGEventPost($.kCGHIDEventTap, d); var u=$.CGEventCreateMouseEvent($(), $.kCGEventLeftMouseUp, p, 0); $.CGEventSetIntegerValueField(u, $.kCGMouseEventClickState, i); $.CGEventPost($.kCGHIDEventTap, u); }}"
        ),
        "right_click" => format!(
            "ObjC.import('CoreGraphics'); var p=$.CGPointMake({x},{y}); var d=$.CGEventCreateMouseEvent($(), $.kCGEventRightMouseDown, p, 1); $.CGEventPost($.kCGHIDEventTap, d); var u=$.CGEventCreateMouseEvent($(), $.kCGEventRightMouseUp, p, 1); $.CGEventPost($.kCGHIDEventTap, u);"
        ),
        "middle_click" => format!(
            "ObjC.import('CoreGraphics'); var p=$.CGPointMake({x},{y}); var d=$.CGEventCreateMouseEvent($(), $.kCGEventOtherMouseDown, p, 2); $.CGEventPost($.kCGHIDEventTap, d); var u=$.CGEventCreateMouseEvent($(), $.kCGEventOtherMouseUp, p, 2); $.CGEventPost($.kCGHIDEventTap, u);"
        ),
        "drag" => format!(
            "ObjC.import('CoreGraphics'); var p1=$.CGPointMake({x},{y}); var p2=$.CGPointMake({end_x},{end_y}); $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateMouseEvent($(), $.kCGEventLeftMouseDown, p1, 0)); delay(0.05); $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateMouseEvent($(), $.kCGEventLeftMouseDragged, p2, 0)); delay(0.05); $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateMouseEvent($(), $.kCGEventLeftMouseUp, p2, 0));"
        ),
        "scroll" => {
            let delta = -dy; // CGEvent positive = scroll up
            format!(
                "ObjC.import('CoreGraphics'); var p=$.CGPointMake({x},{y}); $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateMouseEvent($(), $.kCGEventMouseMoved, p, 0)); var e=$.CGEventCreateScrollWheelEvent($(), $.kCGScrollEventUnitLine, 1, {delta}); $.CGEventPost($.kCGHIDEventTap, e);"
            )
        }
        _ => String::new(),
    }
}

pub fn macos_mouse_action(
    action: &str,
    x: i64,
    y: i64,
    end_x: i64,
    end_y: i64,
    clicks: i64,
    dy: i64,
) -> anyhow::Result<String> {
    if crate::computer_use::has_bin("cliclick") && matches!(action, "move" | "click" | "double_click" | "right_click" | "drag") {
        let arg = match action {
            "move" => format!("m:{x},{y}"),
            "click" => format!("c:{x},{y}"),
            "double_click" => format!("dc:{x},{y}"),
            "right_click" => format!("rc:{x},{y}"),
            "drag" => format!("dd:{x},{y} du:{end_x},{end_y}"),
            _ => unreachable!(),
        };
        let parts: Vec<&str> = arg.split_whitespace().collect();
        let out = Command::new("cliclick").args(&parts).output().context("cliclick failed")?;
        if out.status.success() {
            return Ok(format!("{action} at ({x}, {y}) via cliclick"));
        }
    }
    let script = macos_jxa_mouse_script(action, x, y, end_x, end_y, clicks.max(1), dy);
    run_osascript(Some("JavaScript"), &script)?;
    Ok(format!("{action} at ({x}, {y}) via macOS CoreGraphics"))
}

pub fn macos_cursor_pos() -> anyhow::Result<(i64, i64)> {
    let out = run_osascript(
        Some("JavaScript"),
        "ObjC.import('CoreGraphics'); var e=$.CGEventCreate($()); var p=$.CGEventGetLocation(e); Math.round(p.x)+','+Math.round(p.y);",
    )?;
    let (xs, ys) = out.split_once(',').context("unexpected macOS cursor output")?;
    Ok((xs.trim().parse()?, ys.trim().parse()?))
}

pub fn macos_clipboard_read() -> anyhow::Result<String> {
    let out = Command::new("pbpaste").output().context("pbpaste failed")?;
    if !out.status.success() {
        bail!("pbpaste exited with {}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn macos_clipboard_write(text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("pbcopy failed")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("pbcopy exited with {}", out.status);
    }
    Ok(())
}

pub fn macos_type_text(text: &str) -> anyhow::Result<String> {
    if text.is_ascii() && !text.contains('\n') && text.len() <= 80 {
        let esc = escape_applescript(text);
        run_osascript(
            None,
            &format!("tell application \"System Events\" to keystroke \"{esc}\""),
        )?;
        return Ok(format!("typed {} chars via macOS System Events", text.len()));
    }
    macos_clipboard_write(text)?;
    run_osascript(
        None,
        "tell application \"System Events\" to keystroke \"v\" using {command down}",
    )?;
    Ok(format!("pasted {} chars via macOS clipboard", text.len()))
}

pub fn macos_press_key(chord: &str) -> anyhow::Result<String> {
    let (mods, key, is_code) = macos_applescript_key_spec(chord);
    let using = if mods.is_empty() {
        String::new()
    } else {
        format!(" using {{{}}}", mods.join(", "))
    };
    let script = if is_code {
        format!("tell application \"System Events\" to key code {key}{using}")
    } else {
        let esc = escape_applescript(&key);
        format!("tell application \"System Events\" to keystroke \"{esc}\"{using}")
    };
    run_osascript(None, &script)?;
    Ok(format!("pressed {chord} via macOS System Events"))
}

pub fn macos_list_windows() -> anyhow::Result<String> {
    let script = r#"tell application "System Events"
set out to ""
repeat with p in (application processes whose visible is true)
  set pname to name of p
  try
    repeat with w in windows of p
      set out to out & pname & " — " & (name of w) & linefeed
    end repeat
  end try
end repeat
return out
end tell"#;
    run_osascript(None, script)
}

pub fn macos_focus_window(target: &str) -> anyhow::Result<String> {
    let esc = escape_applescript(target);
    let script = format!("tell application \"{esc}\" to activate");
    if run_osascript(None, &script).is_ok() {
        return Ok(format!("focused `{target}` via macOS AppleScript"));
    }
    let out = Command::new("open").args(["-a", target]).output().context("open -a failed")?;
    if out.status.success() {
        return Ok(format!("opened/focused `{target}` via macOS `open -a`"));
    }
    bail!("could not focus or open macOS application `{target}`")
}

pub fn macos_list_apps() -> Vec<String> {
    let mut apps = Vec::new();
    for dir in [
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        home_dir().join("Applications"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(stem) = name.strip_suffix(".app") {
                    apps.push(stem.to_string());
                }
            }
        }
    }
    apps.sort();
    apps.dedup();
    apps
}

pub fn macos_notify(title: &str, body: &str) -> anyhow::Result<()> {
    let t = escape_applescript(title);
    let b = escape_applescript(body);
    run_osascript(None, &format!("display notification \"{b}\" with title \"{t}\""))?;
    Ok(())
}

pub fn macos_set_volume(mute: Option<bool>, percent: Option<u8>) -> anyhow::Result<String> {
    if let Some(m) = mute {
        run_osascript(None, &format!("set volume output muted {}", if m { "true" } else { "false" }))?;
        return Ok(if m { "muted macOS audio".into() } else { "unmuted macOS audio".into() });
    }
    if let Some(p) = percent {
        let clamped = p.min(100);
        run_osascript(None, &format!("set volume output volume {clamped}"))?;
        return Ok(format!("set macOS volume to {clamped}%"));
    }
    Ok("no volume change requested".into())
}

// ============================================================================
// Windows Native Helpers (PowerShell + user32.dll P/Invoke + System.Windows.Forms)
// ============================================================================

fn escape_ps_single(s: &str) -> String {
    s.replace('\'', "''")
}

/// Map a normalized key chord (e.g. `"ctrl+c"`, `"Return"`) into a Windows `SendKeys` sequence.
pub fn windows_sendkeys_chord(chord: &str) -> String {
    let parts: Vec<&str> = chord.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
    let mut prefix = String::new();
    let mut main_key = chord.trim();
    if parts.len() > 1 {
        for p in &parts[..parts.len() - 1] {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => prefix.push('^'),
                "alt" | "option" => prefix.push('%'),
                "shift" => prefix.push('+'),
                _ => {}
            }
        }
        main_key = parts[parts.len() - 1];
    }
    let mapped = match main_key.to_ascii_lowercase().as_str() {
        "return" | "enter" => "{ENTER}".to_string(),
        "tab" => "{TAB}".to_string(),
        "escape" | "esc" => "{ESC}".to_string(),
        "backspace" | "bs" => "{BS}".to_string(),
        "delete" | "del" => "{DEL}".to_string(),
        "space" => " ".to_string(),
        "up" => "{UP}".to_string(),
        "down" => "{DOWN}".to_string(),
        "left" => "{LEFT}".to_string(),
        "right" => "{RIGHT}".to_string(),
        "home" => "{HOME}".to_string(),
        "end" => "{END}".to_string(),
        "pageup" | "prior" => "{PGUP}".to_string(),
        "pagedown" | "next" => "{PGDN}".to_string(),
        "f1" => "{F1}".to_string(),
        "f2" => "{F2}".to_string(),
        "f3" => "{F3}".to_string(),
        "f4" => "{F4}".to_string(),
        "f5" => "{F5}".to_string(),
        "f6" => "{F6}".to_string(),
        "f7" => "{F7}".to_string(),
        "f8" => "{F8}".to_string(),
        "f9" => "{F9}".to_string(),
        "f10" => "{F10}".to_string(),
        "f11" => "{F11}".to_string(),
        "f12" => "{F12}".to_string(),
        other => other.to_string(),
    };
    format!("{prefix}{mapped}")
}

fn run_powershell(script: &str) -> anyhow::Result<String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .context("failed to execute powershell")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("powershell failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn windows_capture_screenshot(out_path: &Path) -> anyhow::Result<()> {
    let esc = escape_ps_single(&out_path.display().to_string());
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
         $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
         $bmp=New-Object System.Drawing.Bitmap $b.Width,$b.Height; \
         $g=[System.Drawing.Graphics]::FromImage($bmp); \
         $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); \
         $bmp.Save('{esc}',[System.Drawing.Imaging.ImageFormat]::Png); \
         $g.Dispose(); $bmp.Dispose()"
    );
    run_powershell(&script)?;
    Ok(())
}

pub fn windows_mouse_action(
    action: &str,
    x: i64,
    y: i64,
    end_x: i64,
    end_y: i64,
    clicks: i64,
    dy: i64,
) -> anyhow::Result<String> {
    let preamble = r#"Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class TmWin { [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y); [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, int dwData, UIntPtr dwExtraInfo); }'; "#;
    let body = match action {
        "move" => format!("[TmWin]::SetCursorPos({x},{y}) | Out-Null"),
        "click" | "double_click" => format!(
            "[TmWin]::SetCursorPos({x},{y}) | Out-Null; 1..{} | ForEach-Object {{ [TmWin]::mouse_event(0x0002,0,0,0,[UIntPtr]::Zero); [TmWin]::mouse_event(0x0004,0,0,0,[UIntPtr]::Zero); Start-Sleep -Milliseconds 35 }}",
            clicks.max(1)
        ),
        "right_click" => format!(
            "[TmWin]::SetCursorPos({x},{y}) | Out-Null; [TmWin]::mouse_event(0x0008,0,0,0,[UIntPtr]::Zero); [TmWin]::mouse_event(0x0010,0,0,0,[UIntPtr]::Zero)"
        ),
        "middle_click" => format!(
            "[TmWin]::SetCursorPos({x},{y}) | Out-Null; [TmWin]::mouse_event(0x0020,0,0,0,[UIntPtr]::Zero); [TmWin]::mouse_event(0x0040,0,0,0,[UIntPtr]::Zero)"
        ),
        "drag" => format!(
            "[TmWin]::SetCursorPos({x},{y}) | Out-Null; [TmWin]::mouse_event(0x0002,0,0,0,[UIntPtr]::Zero); Start-Sleep -Milliseconds 50; [TmWin]::SetCursorPos({end_x},{end_y}) | Out-Null; Start-Sleep -Milliseconds 50; [TmWin]::mouse_event(0x0004,0,0,0,[UIntPtr]::Zero)"
        ),
        "scroll" => {
            let wheel = -dy * 120;
            format!(
                "[TmWin]::SetCursorPos({x},{y}) | Out-Null; [TmWin]::mouse_event(0x0800,0,0,{wheel},[UIntPtr]::Zero)"
            )
        }
        other => bail!("unsupported Windows mouse action `{other}`"),
    };
    run_powershell(&format!("{preamble}{body}"))?;
    Ok(format!("{action} at ({x}, {y}) via Windows user32"))
}

pub fn windows_cursor_pos() -> anyhow::Result<(i64, i64)> {
    let out = run_powershell(
        "Add-Type -AssemblyName System.Windows.Forms; $p=[System.Windows.Forms.Cursor]::Position; \"$($p.X),$($p.Y)\"",
    )?;
    let (xs, ys) = out.split_once(',').context("unexpected Windows cursor output")?;
    Ok((xs.trim().parse()?, ys.trim().parse()?))
}

pub fn windows_clipboard_read() -> anyhow::Result<String> {
    run_powershell("Get-Clipboard -Raw")
}

pub fn windows_clipboard_write(text: &str) -> anyhow::Result<()> {
    let esc = escape_ps_single(text);
    run_powershell(&format!("Set-Clipboard -Value '{esc}'"))?;
    Ok(())
}

pub fn windows_type_text(text: &str) -> anyhow::Result<String> {
    windows_clipboard_write(text)?;
    run_powershell("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('^v')")?;
    Ok(format!("pasted {} chars via Windows clipboard", text.len()))
}

pub fn windows_press_key(chord: &str) -> anyhow::Result<String> {
    let seq = escape_ps_single(&windows_sendkeys_chord(chord));
    run_powershell(&format!(
        "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{seq}')"
    ))?;
    Ok(format!("pressed {chord} via Windows SendKeys"))
}

pub fn windows_list_windows() -> anyhow::Result<String> {
    run_powershell(
        "Get-Process | Where-Object { $_.MainWindowTitle } | ForEach-Object { \"$($_.ProcessName) — $($_.MainWindowTitle)\" }",
    )
}

pub fn windows_focus_window(target: &str) -> anyhow::Result<String> {
    let esc = escape_ps_single(target);
    let script = format!(
        "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class TmFocus {{ [DllImport(\"user32.dll\")] public static extern bool SetForegroundWindow(IntPtr hWnd); }}'; \
         $p=Get-Process | Where-Object {{ $_.ProcessName -like '*{esc}*' -or $_.MainWindowTitle -like '*{esc}*' }} | Select-Object -First 1; \
         if ($p -and $p.MainWindowHandle -ne 0) {{ [TmFocus]::SetForegroundWindow($p.MainWindowHandle) | Out-Null; $p.MainWindowTitle }} else {{ exit 1 }}"
    );
    let title = run_powershell(&script)?;
    Ok(format!("focused `{title}` via Windows user32"))
}

pub fn windows_open_target(target: &str) -> anyhow::Result<String> {
    Command::new("cmd")
        .args(["/C", "start", "", target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to open `{target}` on Windows"))?;
    Ok(format!("opened `{target}` via Windows start"))
}

pub fn windows_notify(title: &str, body: &str) -> anyhow::Result<()> {
    let t = escape_ps_single(title);
    let b = escape_ps_single(body);
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $n=New-Object System.Windows.Forms.NotifyIcon; \
         $n.Icon=[System.Drawing.SystemIcons]::Information; \
         $n.Visible=$true; \
         $n.ShowBalloonTip(4000, '{t}', '{b}', [System.Windows.Forms.ToolTipIcon]::Info); \
         Start-Sleep -Milliseconds 300; $n.Dispose()"
    );
    run_powershell(&script)?;
    Ok(())
}

pub fn windows_set_mute(muted: bool) -> anyhow::Result<String> {
    // Toggle via virtual key VK_VOLUME_MUTE (0xAD) through PowerShell COM WScript.Shell
    // when explicit mute control is requested without extra native crates.
    let _ = muted;
    run_powershell("(New-Object -ComObject WScript.Shell).SendKeys([char]173)")?;
    Ok(if muted { "toggled Windows audio mute".into() } else { "toggled Windows audio unmute".into() })
}

pub fn windows_list_apps() -> Vec<String> {
    let mut apps = Vec::new();
    let mut dirs = vec![PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs")];
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        dirs.push(appdata.join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(stem) = name.strip_suffix(".lnk") {
                    apps.push(stem.to_string());
                }
            }
        }
    }
    apps.sort();
    apps.dedup();
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_macos_and_windows_key_chords_accurately() {
        let (mods, key, is_code) = macos_applescript_key_spec("cmd+shift+Return");
        assert_eq!(mods, vec!["command down", "shift down"]);
        assert_eq!(key, "36");
        assert!(is_code);

        let (mods2, key2, is_code2) = macos_applescript_key_spec("ctrl+c");
        assert_eq!(mods2, vec!["control down"]);
        assert_eq!(key2, "c");
        assert!(!is_code2);

        assert_eq!(windows_sendkeys_chord("ctrl+c"), "^c");
        assert_eq!(windows_sendkeys_chord("alt+F4"), "%{F4}");
        assert_eq!(windows_sendkeys_chord("Return"), "{ENTER}");
    }

    #[test]
    fn builds_valid_macos_jxa_mouse_scripts_and_checks_sensitive_paths() {
        let s = macos_jxa_mouse_script("click", 120, 340, 0, 0, 2, 0);
        assert!(s.contains("CGPointMake(120,340)"));
        assert!(s.contains("kCGEventLeftMouseDown"));

        assert!(is_sensitive_path(Path::new(r"C:\Users\naren\.ssh\id_rsa")));
        assert!(is_sensitive_path(Path::new("/home/naren/.taskmaster/owner_auth.json")));
        assert!(!is_sensitive_path(Path::new("/home/naren/project/src/main.rs")));
    }
}
