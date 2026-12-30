//! One log for this daemon.
//!
//! Lines go to `$XDG_STATE_HOME/taskmaster/daemon.log`, or
//! `~/.local/state/taskmaster/daemon.log` when that variable is unset. The Settings
//! page reads the same file. A terminal the daemon was started from still shows
//! what it prints there; this file is the copy that stays after the terminal is gone.
//!
//! The file is kept under [`MAX_BYTES`]: past that it becomes `daemon.log.1`, replacing
//! the one before, and a new file is started.

use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

struct CachedLogWriter {
    path: PathBuf,
    writer: BufWriter<std::fs::File>,
    bytes: u64,
}

static WRITE: Mutex<()> = Mutex::new(());
static CACHED_WRITER: Mutex<Option<CachedLogWriter>> = Mutex::new(None);
static LOG_FORMAT_JSON: OnceLock<bool> = OnceLock::new();

fn log_format_is_json() -> bool {
    *LOG_FORMAT_JSON.get_or_init(|| {
        std::env::var("TASKMASTER_LOG_FORMAT").is_ok_and(|v| v.eq_ignore_ascii_case("json"))
    })
}

/// The size the log grows to before it is rotated.
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// How much of the end of the file [`tail`] reads.
const TAIL_BYTES: u64 = 256 * 1024;

#[cfg(unix)]
fn is_shared_parent_dir(dir: &Path) -> bool {
    if dir == Path::new("/") || dir == Path::new("/tmp") || dir == Path::new("/var/tmp") {
        return true;
    }
    if dir == std::env::temp_dir() {
        return true;
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && (dir == home
            || dir == home.join(".local")
            || dir == home.join(".local/state")
            || dir == home.join(".local/share")
            || dir == home.join(".config"))
    {
        return true;
    }
    for var in ["XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty())
            && dir == Path::new(&val)
        {
            return true;
        }
    }
    false
}

/// Ensure a daemon config/state directory exists with mode `0700` on Unix.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let mut cur = Some(dir);
        while let Some(d) = cur {
            if is_shared_parent_dir(d) {
                break;
            }
            if let Ok(meta) = std::fs::metadata(d)
                && (meta.permissions().mode() & 0o077) != 0
            {
                let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
            }
            let is_tm_root = d
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == ".taskmaster" || n == "taskmaster");
            if is_tm_root {
                break;
            }
            let has_tm_ancestor = d.parent().is_some_and(|p| {
                p.ancestors().any(|a| {
                    a.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n == ".taskmaster" || n == "taskmaster")
                })
            });
            if !has_tm_ancestor {
                break;
            }
            cur = d.parent();
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Tighten an open file's permissions to `0600` on Unix if group/other bits are set.
#[cfg(unix)]
pub(crate) fn tighten_open_file(file: &std::fs::File) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = file.metadata()
        && meta.is_file()
        && (meta.permissions().mode() & 0o077) != 0
    {
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
}

/// Tighten an existing file's permissions to `0600` on Unix if wider.
pub(crate) fn tighten_file_mode(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.is_file()
            && (meta.permissions().mode() & 0o077) != 0
        {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Open a daemon file for appending, creating parent dirs `0700` and file `0600` (and tightening if wider).
pub(crate) fn open_private_append(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    tighten_open_file(&file);
    Ok(file)
}

/// Open an existing daemon file for reading, tightening its permissions to `0600` if wider.
pub(crate) fn open_private_read(path: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::File::open(path)?;
    #[cfg(unix)]
    tighten_open_file(&file);
    Ok(file)
}

/// Read an existing daemon file, tightening its permissions to `0600` if wider.
pub(crate) fn read_private(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = open_private_read(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Atomically write `bytes` to `path` with mode `0600` and private `0700` parent directory.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let suffix = crate::secret::random_hex(6).unwrap_or_else(|_| format!("{}", std::process::id()));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!(".{file_name}.{suffix}.tmp"));
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        tighten_open_file(&f);
        f.write_all(bytes)?;
        f.flush()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Serialize `value` as pretty JSON and write it atomically with mode `0600`.
pub(crate) fn write_private_json<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_private_atomic(path, &bytes)?;
    Ok(())
}

pub(crate) fn lock_write() -> std::sync::MutexGuard<'static, ()> {
    WRITE.lock().unwrap()
}

#[cfg(test)]
std::thread_local! {
    static TEST_LOG_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn with_test_log_path<R>(override_path: Option<PathBuf>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_LOG_PATH.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_LOG_PATH.with(|cell| cell.replace(override_path));
    let _guard = Guard(prev);
    f()
}

/// Resolve the default daemon log path from explicit XDG state / HOME inputs.
pub fn default_path_from(xdg_state: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let base = xdg_state
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| home.filter(|p| !p.as_os_str().is_empty()).map(|h| h.join(".local/state")))?;
    Some(base.join("taskmaster/daemon.log"))
}

pub fn path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        TEST_LOG_PATH.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        let xdg = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        default_path_from(xdg.as_deref(), home.as_deref())
    }
}

pub fn note(line: &str) {
    let Some(path) = path() else { return };
    let _guard = WRITE.lock().unwrap();
    let mut slot = CACHED_WRITER.lock().unwrap();
    append_cached(&mut slot, &path, line, MAX_BYTES);
}

fn format_log_line(line: &str) -> String {
    let scrubbed = crate::redact::redact_with_runtime(line);
    let ts = crate::time::rfc3339_now();
    if log_format_is_json() {
        let obj = serde_json::json!({ "at": ts, "level": "info", "msg": scrubbed });
        format!("{obj}\n")
    } else {
        format!("{ts} {scrubbed}\n")
    }
}

fn append_cached(slot: &mut Option<CachedLogWriter>, path: &Path, line: &str, max_bytes: u64) {
    if slot
        .as_ref()
        .is_some_and(|w| w.path == path && w.bytes >= max_bytes)
    {
        *slot = None;
        let rotated = path.with_extension("log.1");
        let _ = std::fs::rename(path, &rotated);
        tighten_file_mode(&rotated);
    }

    if slot.as_ref().is_none_or(|w| w.path != path) {
        *slot = None;
        if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= max_bytes) {
            let rotated = path.with_extension("log.1");
            let _ = std::fs::rename(path, &rotated);
            tighten_file_mode(&rotated);
        }
        let Ok(file) = open_private_append(path) else { return };
        let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        *slot = Some(CachedLogWriter {
            path: path.to_path_buf(),
            writer: BufWriter::new(file),
            bytes,
        });
    }

    let formatted = format_log_line(line);
    if let Some(cached) = slot.as_mut() {
        if cached.writer.write_all(formatted.as_bytes()).is_ok()
            && cached.writer.flush().is_ok()
        {
            cached.bytes = cached.bytes.saturating_add(formatted.len() as u64);
        } else {
            *slot = None;
        }
    }
}

#[cfg(test)]
fn append(path: &Path, line: &str, max_bytes: u64) {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= max_bytes) {
        let rotated = path.with_extension("log.1");
        let _ = std::fs::rename(path, &rotated);
        tighten_file_mode(&rotated);
    }
    let Ok(mut file) = open_private_append(path) else { return };
    let formatted = format_log_line(line);
    let _ = file.write_all(formatted.as_bytes());
}

/// The last `max_lines` lines, and the path they were read from. Only the end of the file
/// is read, however large it has grown.
pub fn tail(max_lines: usize) -> (Option<String>, Vec<String>) {
    let Some(path) = path() else { return (None, Vec::new()) };
    let lines = tail_of(&path, max_lines, TAIL_BYTES);
    (Some(path.display().to_string()), lines)
}

fn tail_of(path: &Path, max_lines: usize, window: u64) -> Vec<String> {
    let Ok(mut file) = open_private_read(path) else { return Vec::new() };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let start = len.saturating_sub(window);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    // Reading from the middle of the file starts part way through a line.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rotates_past_its_size_and_the_tail_reads_only_the_end() {
        let dir = std::env::temp_dir().join(format!("tm-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("daemon.log");
        for n in 0..40 {
            append(&path, &format!("line {n}"), 400);
        }
        let current = std::fs::metadata(&path).unwrap().len();
        assert!(current < 400 + 64, "the current file stays near its limit: {current}");
        let old = std::fs::read_to_string(path.with_extension("log.1")).unwrap();
        assert!(old.contains("line "), "the previous file is kept once");
        let last = tail_of(&path, 3, 120);
        assert_eq!(last.len(), 3);
        assert!(last[2].ends_with("line 39"), "{last:?}");
        assert!(last.iter().all(|l| l.contains(" line ")), "no partial first line: {last:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn daemon_log_redacts_secrets_and_enforces_private_modes() {
        let dir = std::env::temp_dir().join(format!("tm-log-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state_dir = dir.join("taskmaster");
        let path = state_dir.join("daemon.log");

        append(&path, "user typed my password is superSecret99 and otp 482910", MAX_BYTES);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(!content.contains("superSecret99"), "{content}");
        assert!(!content.contains("482910"), "{content}");
        assert!(content.contains("my password is [hidden]"), "{content}");
        assert!(content.contains("otp [hidden]"), "{content}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700, "state dir must be 0700");
            assert_eq!(file_mode, 0o600, "daemon log must be 0600");

            // Pre-existing wider file and dir are tightened when opened/written again.
            std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            let _ = tail_of(&path, 5, TAIL_BYTES);
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600,
                "opening wider file for read must tighten it to 0600"
            );

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            append(&path, "second line", MAX_BYTES);
            assert_eq!(
                std::fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777,
                0o700,
                "wider state dir must be tightened to 0700"
            );
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600,
                "wider log file must be tightened to 0600 on append"
            );

            let json_path = state_dir.join("store.json");
            std::fs::write(&json_path, b"{}").unwrap();
            std::fs::set_permissions(&json_path, std::fs::Permissions::from_mode(0o644)).unwrap();
            write_private_json(&json_path, &serde_json::json!({ "ok": true })).unwrap();
            assert_eq!(
                std::fs::metadata(&json_path).unwrap().permissions().mode() & 0o777,
                0o600,
                "atomic write must produce 0600 file"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_log_in_tests_does_not_resolve_to_real_home() {
        assert!(path().is_none(), "daemon log path must stay isolated under cargo test");
        // Calling note() without a test override must be a silent no-op.
        note("test message that must never touch real daemon.log");
        let dir = std::env::temp_dir().join(format!("tm-log-override-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let custom = dir.join("taskmaster/daemon.log");
        with_test_log_path(Some(custom.clone()), || {
            assert_eq!(path().as_deref(), Some(custom.as_path()));
            note("scoped test line");
        });
        assert!(path().is_none());
        let text = std::fs::read_to_string(&custom).unwrap();
        assert!(text.contains("scoped test line"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
