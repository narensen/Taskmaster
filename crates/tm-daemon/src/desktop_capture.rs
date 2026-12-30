//! OS desktop snapshot capture, live `/proc` process diagnostics, and storage audit/cleanup.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::time::rfc3339_now;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsWindowInfo {
    pub id: String,
    pub desktop: String,
    pub pid: u32,
    pub host: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotResult {
    pub ok: bool,
    pub mode: String,
    pub path: Option<String>,
    pub relative: Option<String>,
    pub bytes: usize,
    pub window_title: Option<String>,
    pub captured_at: String,
    pub data_url: Option<String>,
    pub windows: Vec<OsWindowInfo>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub state: String,
    pub command: String,
    pub rss_kb: u64,
    pub threads: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub related: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageEntry {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub orphaned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageReport {
    pub worktrees_bytes: u64,
    pub runs_bytes: u64,
    pub logs_bytes: u64,
    pub db_bytes: u64,
    pub snapshots_bytes: u64,
    pub total_bytes: u64,
    pub orphaned_worktrees: Vec<String>,
    pub items: Vec<StorageEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CleanupReport {
    pub pruned_worktrees: usize,
    pub vacuumed_dbs: usize,
    pub trimmed_logs: usize,
    pub reclaimed_bytes: u64,
}

pub fn parse_wmctrl_windows(raw: &str) -> Vec<OsWindowInfo> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let id = parts[0].to_string();
        let desktop = parts[1].to_string();
        let pid = parts[2].parse::<u32>().unwrap_or(0);
        let host = parts[3].to_string();
        let title = parts[4..].join(" ");
        out.push(OsWindowInfo {
            id,
            desktop,
            pid,
            host,
            title,
        });
    }
    out
}

pub async fn list_os_windows() -> Vec<OsWindowInfo> {
    if let Ok(out) = tokio::process::Command::new("wmctrl")
        .arg("-lp")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        && out.status.success()
    {
        return parse_wmctrl_windows(&String::from_utf8_lossy(&out.stdout));
    }
    if let Ok(Ok(out)) = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::process::Command::new("xdotool")
            .args(["search", "--onlyvisible", "--name", "."])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output(),
    )
    .await
        && out.status.success()
    {
        let wids: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .take(8)
            .map(str::to_string)
            .collect();
        let mut wins = Vec::with_capacity(wids.len());
        for wid in wids {
            let name_fut = tokio::time::timeout(
                Duration::from_millis(400),
                tokio::process::Command::new("xdotool")
                    .args(["getwindowname", &wid])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .output(),
            );
            let pid_fut = tokio::time::timeout(
                Duration::from_millis(400),
                tokio::process::Command::new("xdotool")
                    .args(["getwindowpid", &wid])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .output(),
            );
            let (name_res, pid_res) = tokio::join!(name_fut, pid_fut);
            let title = name_res
                .ok()
                .and_then(Result::ok)
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Window {wid}"));
            let pid = pid_res
                .ok()
                .and_then(Result::ok)
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
                .unwrap_or(0);
            wins.push(OsWindowInfo {
                id: wid,
                desktop: "0".into(),
                pid,
                host: "local".into(),
                title,
            });
        }
        return wins;
    }
    Vec::new()
}

pub async fn capture_os_snapshot(
    project: &Path,
    mode: &str,
    window_id: Option<&str>,
    title_query: Option<&str>,
    attach_data_url: bool,
) -> SnapshotResult {
    let windows = if mode == "window" {
        list_os_windows().await
    } else {
        Vec::new()
    };
    let target_win = window_id
        .and_then(|wid| windows.iter().find(|w| w.id == wid))
        .or_else(|| {
            title_query.and_then(|q| {
                let ql = q.to_ascii_lowercase();
                windows.iter().find(|w| w.title.to_ascii_lowercase().contains(&ql))
            })
        });

    let snap_dir = project.join(".taskmaster").join("snapshots");
    let _ = std::fs::create_dir_all(&snap_dir);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let out_file = snap_dir.join(format!("snap-{stamp}.png"));
    let rel = out_file
        .strip_prefix(project)
        .ok()
        .map(|p| p.display().to_string());

    let mut notes = Vec::new();

    if cfg!(target_os = "macos") {
        let mut cmd = tokio::process::Command::new("screencapture");
        cmd.arg("-x");
        if mode == "window" {
            cmd.arg("-w");
        }
        cmd.arg(&out_file);
        let _ = tokio::time::timeout(Duration::from_secs(5), cmd.status()).await;
    } else {
        // Linux: try ImageMagick `import` (the window, then the root), `scrot`, `gnome-screenshot`.
        // On Wayland those see only a black X11 root, so the screen comes from the approved screencast.
        let wayland = crate::wayland_input::is_wayland();
        let out = out_file.display().to_string();
        let mut attempts: Vec<(&str, Vec<String>)> = Vec::new();
        if mode == "window"
            && let Some(w) = target_win
        {
            attempts.push(("import", vec!["-window".into(), w.id.clone(), out.clone()]));
        }
        if !wayland {
            attempts.push(("import", vec!["-window".into(), "root".into(), out.clone()]));
            attempts.push(("scrot", vec![out.clone()]));
            attempts.push(("gnome-screenshot", vec!["-f".into(), out.clone()]));
        }
        let mut captured = false;
        for (bin, args) in attempts {
            let run = tokio::process::Command::new(bin)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if let Ok(Ok(st)) = tokio::time::timeout(Duration::from_secs(5), run).await
                && st.success()
            {
                captured = true;
                break;
            }
        }
        if !captured && wayland {
            let shot = tokio::task::spawn_blocking(crate::wayland_input::capture_portal_screenshot).await;
            let saved = shot
                .map_err(anyhow::Error::from)
                .and_then(|r| r)
                .and_then(|png| Ok(std::fs::write(&out_file, png)?));
            if let Err(err) = saved {
                notes.push(format!("{err:#}"));
            }
        } else if !captured {
            notes.push("No X11/Wayland screenshot CLI (`import`, `scrot`, or `gnome-screenshot`) succeeded in this display session.".to_string());
        }
    }

    let out_file_read = out_file.clone();
    let (bytes_len, is_black, data_url) = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&out_file_read).unwrap_or_default();
        if bytes.is_empty() {
            let _ = std::fs::remove_file(&out_file_read);
            return (0usize, false, None);
        }
        if crate::computer_use::is_black_frame(&bytes) {
            let _ = std::fs::remove_file(&out_file_read);
            return (0usize, true, None);
        }
        let data_url = if attach_data_url {
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Some(format!("data:image/png;base64,{encoded}"))
        } else {
            None
        };
        if let Some(dir) = out_file_read.parent() {
            prune_old_snapshots(dir, 20);
        }
        (bytes.len(), false, data_url)
    })
    .await
    .unwrap_or((0, false, None));

    if is_black {
        notes.push(crate::computer_use::BLACK_SCREEN.into());
    }
    if bytes_len == 0 {
        return SnapshotResult {
            ok: false,
            mode: mode.to_string(),
            path: None,
            relative: None,
            bytes: 0,
            window_title: target_win.map(|w| w.title.clone()),
            captured_at: rfc3339_now(),
            data_url: None,
            windows,
            note: Some(if notes.is_empty() {
                "Screen capture unavailable in current display environment.".into()
            } else {
                notes.join(" ")
            }),
        };
    }

    SnapshotResult {
        ok: true,
        mode: mode.to_string(),
        path: Some(out_file.display().to_string()),
        relative: rel,
        bytes: bytes_len,
        window_title: target_win.map(|w| w.title.clone()),
        captured_at: rfc3339_now(),
        data_url,
        windows,
        note: None,
    }
}

/// Parse `/proc/<pid>/stat` (plus `statm`, `cmdline`, `io`) safely without panicking on spaces/parens in comm.
pub fn parse_proc_stat_fields(
    pid: u32,
    stat: &str,
    statm: Option<&str>,
    cmdline: Option<&str>,
    io_text: Option<&str>,
    project_hint: &str,
) -> Option<ProcessEntry> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = stat[open + 1..close].to_string();
    let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
    if rest.len() < 18 {
        return None;
    }
    let state = rest[0].to_string();
    let ppid = rest[1].parse::<u32>().unwrap_or(0);
    let threads = rest[17].parse::<u64>().unwrap_or(1);

    let rss_pages = statm
        .and_then(|m| m.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let rss_kb = rss_pages.saturating_mul(4);

    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    if let Some(io) = io_text {
        for line in io.lines() {
            if let Some(v) = line.strip_prefix("read_bytes:") {
                read_bytes = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("write_bytes:") {
                write_bytes = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let command = cmdline
        .map(|c| c.replace('\0', " ").trim().to_string())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| name.clone());

    let lower_cmd = command.to_ascii_lowercase();
    let lower_proj = project_hint.to_ascii_lowercase();
    let related = (!lower_proj.is_empty() && lower_cmd.contains(&lower_proj))
        || name.contains("tm-daemon")
        || lower_cmd.contains("taskmaster")
        || lower_cmd.contains("vite")
        || lower_cmd.contains("next")
        || lower_cmd.contains("playwright")
        || lower_cmd.contains("chromium")
        || lower_cmd.contains("cargo");

    Some(ProcessEntry {
        pid,
        ppid,
        name,
        state,
        command: command.chars().take(240).collect(),
        rss_kb,
        threads,
        read_bytes,
        write_bytes,
        related,
    })
}

pub fn list_processes(project: &Path, query: Option<&str>, limit: usize) -> Vec<ProcessEntry> {
    let project_str = project.display().to_string();
    let q = query.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let mut entries = Vec::new();

    if cfg!(target_os = "linux")
        && let Ok(read_dir) = std::fs::read_dir("/proc")
    {
        for item in read_dir.flatten() {
            let fname = item.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let dir = item.path();
            let Ok(stat) = std::fs::read_to_string(dir.join("stat")) else {
                continue;
            };
            let statm = std::fs::read_to_string(dir.join("statm")).ok();
            let cmdline = std::fs::read(dir.join("cmdline"))
                .ok()
                .map(|b| String::from_utf8_lossy(&b).to_string());
            let io_text = std::fs::read_to_string(dir.join("io")).ok();
            if let Some(proc_entry) = parse_proc_stat_fields(
                pid,
                &stat,
                statm.as_deref(),
                cmdline.as_deref(),
                io_text.as_deref(),
                &project_str,
            ) {
                if let Some(ref filter) = q
                    && !proc_entry.name.to_ascii_lowercase().contains(filter)
                    && !proc_entry.command.to_ascii_lowercase().contains(filter)
                    && !proc_entry.pid.to_string().contains(filter)
                {
                    continue;
                }
                entries.push(proc_entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        b.related
            .cmp(&a.related)
            .then_with(|| b.rss_kb.cmp(&a.rss_kb))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    entries.truncate(limit.clamp(1, 200));
    entries
}

pub fn signal_process(pid: u32, signal: &str) -> Result<(), String> {
    if pid <= 1 || pid == std::process::id() {
        return Err("refusing to signal PID 0/1 or daemon self".into());
    }
    let sig = match signal.trim().to_ascii_uppercase().as_str() {
        "" | "TERM" | "SIGTERM" => "TERM",
        "KILL" | "SIGKILL" => "KILL",
        "INT" | "SIGINT" => "INT",
        "HUP" | "SIGHUP" => "HUP",
        other => return Err(format!("unsupported signal `{other}`; allowed: TERM, KILL, INT, HUP")),
    };
    let mut stop = std::process::Command::new(if cfg!(windows) { "taskkill" } else { "kill" });
    if cfg!(windows) {
        // Windows has no signals: a plain request to close, or the end of the process.
        stop.args(["/PID", &pid.to_string()]).args((sig == "KILL").then_some("/F"));
    } else {
        stop.args(["-s", sig, &pid.to_string()]);
    }
    let status = stop
        .status()
        .map_err(|e| format!("failed to invoke kill: {e}"))?;
    if !status.success() {
        return Err(format!("kill -s {sig} {pid} exited with {}", status));
    }
    Ok(())
}

fn prune_old_snapshots(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut snaps: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("snap-") && name.ends_with(".png") {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    if snaps.len() <= keep {
        return;
    }
    snaps.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in snaps.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

fn dir_size(path: &Path) -> u64 {
    dir_size_bounded(path, 32)
}

fn dir_size_bounded(path: &Path, depth: usize) -> u64 {
    if depth == 0 {
        return 0;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if meta.is_dir() {
        let Ok(rd) = std::fs::read_dir(path) else {
            return 0;
        };
        let mut total = 0u64;
        for entry in rd.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                "node_modules" | "target" | ".git" | ".venv" | "venv"
            ) {
                continue;
            }
            total = total.saturating_add(dir_size_bounded(&entry.path(), depth - 1));
        }
        return total;
    }
    0
}

fn daemon_state_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("taskmaster"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state/taskmaster"))
}

pub fn inspect_storage(project: &Path, active_runs: &BTreeSet<String>) -> StorageReport {
    let tm_dir = project.join(".taskmaster");
    let wt_dir = tm_dir.join("worktrees");
    let runs_dir = tm_dir.join("runs");
    let snap_dir = tm_dir.join("snapshots");

    let mut worktrees_bytes = 0u64;
    let mut orphaned_worktrees = Vec::new();
    let mut items = Vec::new();

    if let Ok(rd) = std::fs::read_dir(&wt_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let sz = dir_size(&p);
            worktrees_bytes = worktrees_bytes.saturating_add(sz);
            let orphaned = !active_runs.contains(&name);
            if orphaned {
                orphaned_worktrees.push(name.clone());
            }
            items.push(StorageEntry {
                kind: "worktree".into(),
                name,
                path: p.display().to_string(),
                bytes: sz,
                orphaned,
            });
        }
    }

    let runs_bytes = dir_size(&runs_dir);
    let snapshots_bytes = dir_size(&snap_dir);

    let mut db_bytes = 0u64;
    if let Ok(rd) = std::fs::read_dir(&tm_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("db") {
                let sz = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                db_bytes = db_bytes.saturating_add(sz);
                items.push(StorageEntry {
                    kind: "sqlite".into(),
                    name: entry.file_name().to_string_lossy().to_string(),
                    path: p.display().to_string(),
                    bytes: sz,
                    orphaned: false,
                });
            }
        }
    }

    let mut logs_bytes = 0u64;
    if let Some(state_dir) = daemon_state_dir()
        && let Ok(rd) = std::fs::read_dir(&state_dir)
    {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("log") {
                let sz = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                logs_bytes = logs_bytes.saturating_add(sz);
                items.push(StorageEntry {
                    kind: "log".into(),
                    name: entry.file_name().to_string_lossy().to_string(),
                    path: p.display().to_string(),
                    bytes: sz,
                    orphaned: false,
                });
            }
        }
    }

    items.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let total_bytes = worktrees_bytes
        .saturating_add(runs_bytes)
        .saturating_add(logs_bytes)
        .saturating_add(db_bytes)
        .saturating_add(snapshots_bytes);

    StorageReport {
        worktrees_bytes,
        runs_bytes,
        logs_bytes,
        db_bytes,
        snapshots_bytes,
        total_bytes,
        orphaned_worktrees,
        items,
    }
}

pub fn cleanup_storage(project: &Path, active_runs: &BTreeSet<String>, actions: &[String]) -> CleanupReport {
    let tm_dir = project.join(".taskmaster");
    let wt_dir = tm_dir.join("worktrees");
    let want_prune = actions.is_empty() || actions.iter().any(|a| a == "prune_worktrees");
    let want_vacuum = actions.iter().any(|a| a == "vacuum_db");
    let want_trim = actions.iter().any(|a| a == "trim_logs");

    let mut pruned_worktrees = 0usize;
    let mut vacuumed_dbs = 0usize;
    let mut trimmed_logs = 0usize;
    let mut reclaimed_bytes = 0u64;

    if want_prune && let Ok(rd) = std::fs::read_dir(&wt_dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if active_runs.contains(&name) {
                continue;
            }
            let p = entry.path();
            let sz = dir_size(&p);
            if matches!(crate::git::remove_worktree_safe(project, &p, false), Ok(true)) {
                pruned_worktrees += 1;
                reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
            }
        }
    }

    if want_vacuum && let Ok(rd) = std::fs::read_dir(&tm_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("db") {
                let before = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                if let Ok(conn) = rusqlite::Connection::open(&p)
                    && conn.execute_batch("VACUUM;").is_ok()
                {
                    let after = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(before);
                    reclaimed_bytes = reclaimed_bytes.saturating_add(before.saturating_sub(after));
                    vacuumed_dbs += 1;
                }
            }
        }
    }

    if want_trim && let Some(state_dir) = daemon_state_dir()
        && let Ok(rd) = std::fs::read_dir(&state_dir)
    {
        const KEEP: usize = 256 * 1024;
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("log")
                && let Ok(bytes) = std::fs::read(&p)
                && bytes.len() > KEEP * 2
            {
                let cut = bytes.len() - KEEP;
                if std::fs::write(&p, &bytes[cut..]).is_ok() {
                    reclaimed_bytes = reclaimed_bytes.saturating_add(cut as u64);
                    trimmed_logs += 1;
                }
            }
        }
    }

    CleanupReport {
        pruned_worktrees,
        vacuumed_dbs,
        trimmed_logs,
        reclaimed_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wmctrl_windows_and_proc_stat_entries() {
        let wm = "0x03800003  0 1234 myhost Taskmaster — Workspace\n0x04000001 -1 88 myhost Top Bar\n";
        let wins = parse_wmctrl_windows(wm);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].pid, 1234);
        assert_eq!(wins[0].title, "Taskmaster — Workspace");

        let stat = "4242 (tm-daemon) S 100 4242 4242 0 -1 4194304 100 0 0 0 12 3 0 0 20 0 8 0 1000 0 0 0";
        let proc = parse_proc_stat_fields(
            4242,
            stat,
            Some("1000 512 0 0 0 0 0"),
            Some("tm-daemon\0--project\0/tmp/demo"),
            Some("read_bytes: 4096\nwrite_bytes: 1024\n"),
            "/tmp/demo",
        )
        .unwrap();
        assert_eq!(proc.pid, 4242);
        assert_eq!(proc.name, "tm-daemon");
        assert_eq!(proc.rss_kb, 2048);
        assert_eq!(proc.threads, 8);
        assert_eq!(proc.read_bytes, 4096);
        assert_eq!(proc.write_bytes, 1024);
        assert!(proc.related);

        assert!(signal_process(1, "TERM").is_err());
        assert!(signal_process(std::process::id(), "TERM").is_err());
    }

    #[test]
    fn audits_and_cleans_orphaned_worktrees_and_sqlite_dbs() {
        let dir = std::env::temp_dir().join(format!("tm-stor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "t@example.com"]);
        run_git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("seed.txt"), vec![b'y'; 1024]).unwrap();
        run_git(&["add", "seed.txt"]);
        run_git(&["commit", "-m", "init"]);

        let wt_active = dir.join(".taskmaster/worktrees/run-live");
        let wt_orphan = dir.join(".taskmaster/worktrees/run-old");
        let wt_dirty = dir.join(".taskmaster/worktrees/run-dirty");
        std::fs::create_dir_all(dir.join(".taskmaster/worktrees")).unwrap();
        run_git(&["worktree", "add", "-b", "tm/live", wt_active.to_str().unwrap(), "HEAD"]);
        run_git(&["worktree", "add", "-b", "tm/old", wt_orphan.to_str().unwrap(), "HEAD"]);
        run_git(&["worktree", "add", "-b", "tm/dirty", wt_dirty.to_str().unwrap(), "HEAD"]);
        std::fs::write(wt_dirty.join("unsaved.txt"), "keep me\n").unwrap();

        let active = BTreeSet::from(["run-live".to_string()]);
        let rep = inspect_storage(&dir, &active);
        assert!(rep.orphaned_worktrees.contains(&"run-old".to_string()));
        assert!(rep.orphaned_worktrees.contains(&"run-dirty".to_string()));
        assert!(rep.worktrees_bytes >= 1024);

        let clean = cleanup_storage(&dir, &active, &["prune_worktrees".into()]);
        assert_eq!(clean.pruned_worktrees, 1, "only clean orphan worktree should be pruned");
        assert!(clean.reclaimed_bytes >= 1024);
        assert!(wt_active.exists(), "active worktree must stay");
        assert!(!wt_orphan.exists(), "clean orphan worktree should be removed");
        assert!(wt_dirty.exists(), "dirty orphan worktree must be preserved");
        assert_eq!(std::fs::read_to_string(wt_dirty.join("unsaved.txt")).unwrap(), "keep me\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
