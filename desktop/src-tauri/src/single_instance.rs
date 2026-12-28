//! Single-instance lock and "show existing window" IPC for the desktop app.
//!
//! On Unix, binds a per-user Unix domain socket under `$XDG_RUNTIME_DIR` (or
//! `$XDG_STATE_HOME/taskmaster`). Windows has no such sockets in std, so there it is a port of this
//! computer only, and the file at that path holds its number. If another instance is already listening, the new
//! process sends `SHOW` (`TALK` with `--talk`, nothing to show with `--hidden`), waits briefly for an ack,
//! and exits so only one desktop shell and one daemon ever run.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(unix)]
mod wire {
    pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
    use std::path::Path;

    pub fn connect(path: &Path) -> std::io::Result<Stream> {
        Stream::connect(path)
    }
    pub fn bind(path: &Path) -> std::io::Result<Listener> {
        Listener::bind(path)
    }
}

#[cfg(not(unix))]
mod wire {
    pub use std::net::{TcpListener as Listener, TcpStream as Stream};
    use std::path::Path;

    pub fn connect(path: &Path) -> std::io::Result<Stream> {
        let port: u16 = std::fs::read_to_string(path)?.trim().parse().map_err(std::io::Error::other)?;
        Stream::connect_timeout(&([127, 0, 0, 1], port).into(), std::time::Duration::from_secs(1))
    }
    pub fn bind(path: &Path) -> std::io::Result<Listener> {
        let listener = Listener::bind(("127.0.0.1", 0))?;
        std::fs::write(path, listener.local_addr()?.port().to_string())?;
        Ok(listener)
    }
}

const SOCKET_NAME: &str = "taskmaster-desktop.sock";

fn non_empty_env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

pub fn socket_path_from(
    xdg_runtime_dir: Option<&Path>,
    xdg_state_home: Option<&Path>,
    home: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = xdg_runtime_dir.filter(|p| !p.as_os_str().is_empty()) {
        return dir.join(SOCKET_NAME);
    }
    if let Some(dir) = xdg_state_home.filter(|p| !p.as_os_str().is_empty()) {
        return dir.join("taskmaster").join(SOCKET_NAME);
    }
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        return h.join(".local").join("state").join("taskmaster").join(SOCKET_NAME);
    }
    std::env::temp_dir().join(SOCKET_NAME)
}

pub fn socket_path() -> PathBuf {
    let runtime = non_empty_env("XDG_RUNTIME_DIR").map(PathBuf::from);
    let state = non_empty_env("XDG_STATE_HOME").map(PathBuf::from);
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from);
    socket_path_from(runtime.as_deref(), state.as_deref(), home.as_deref())
}

/// The app's program file as it was when this process started. An update puts another file at the
/// same path, and the app now lives on after its window closes, so opening the icon would otherwise
/// keep showing the old version for days.
pub struct ProgramStamp {
    path: PathBuf,
    stamp: Option<(u64, std::time::SystemTime)>,
}

impl ProgramStamp {
    pub fn now() -> Self {
        Self::of(std::env::current_exe().unwrap_or_default())
    }

    fn of(path: PathBuf) -> Self {
        let stamp = stamp_of(&path);
        Self { path, stamp }
    }

    /// Whether another program file is in place. A missing one (half way through an install) is not.
    pub fn replaced(&self) -> bool {
        stamp_of(&self.path).is_some_and(|now| self.stamp.is_some_and(|then| then != now))
    }
}

fn stamp_of(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// What the running app answers when it leaves so that a newer version can start.
const REPLACED: &str = "REPLACED";
/// Stopping the daemon with its jobs may take a while.
const LEAVE_WITHIN: Duration = Duration::from_secs(45);

/// What a second launch asks of the app that is already open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Nothing,
    Show,
    Talk,
}

impl Ask {
    const fn word(self) -> &'static str {
        match self {
            Self::Nothing => "PING",
            Self::Show => "SHOW",
            Self::Talk => "TALK",
        }
    }
}

/// Result of attempting to acquire the single-instance lock.
pub enum AcquireResult {
    /// We are the primary instance.
    Primary(InstanceGuard),
    /// Another instance is already running and was notified.
    Secondary,
}

/// Held by the primary instance until the listener is started (or dropped on early exit).
pub struct InstanceGuard {
    listener: Option<wire::Listener>,
    path: PathBuf,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if self.listener.is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Keeps the background listener alive and cleans up the socket file on drop.
pub struct ListenerHandle {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    path: PathBuf,
}

impl Drop for ListenerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn notify_existing(path: &Path, ask: Ask) -> bool {
    let Ok(mut stream) = wire::connect(path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    if stream.write_all(format!("{}\n", ask.word()).as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();
    let mut ack = String::new();
    let mut reader = BufReader::new(stream);
    let _ = reader.read_line(&mut ack);
    if ack.trim() != REPLACED {
        // After a crash, another program may have been given the port. It does not know the answer.
        return cfg!(unix) || ack.trim() == "OK";
    }
    let deadline = std::time::Instant::now() + LEAVE_WITHIN;
    while path.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    path.exists()
}

/// Acquire the single-instance socket at `path`.
/// If a primary instance is already running, notifies it and returns `AcquireResult::Secondary`.
pub fn acquire_at(path: PathBuf, ask: Ask) -> std::io::Result<AcquireResult> {
    if notify_existing(&path, ask) {
        return Ok(AcquireResult::Secondary);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Remove a stale socket left behind by a crashed process.
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    match wire::bind(&path) {
        Ok(listener) => {
            listener.set_nonblocking(true)?;
            Ok(AcquireResult::Primary(InstanceGuard { listener: Some(listener), path }))
        }
        // Another instance won the bind race.
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse && notify_existing(&path, ask) => Ok(AcquireResult::Secondary),
        Err(err) => Err(err),
    }
}

impl InstanceGuard {
    /// `on_ask` hears `Ask::Show` or `Ask::Talk`. It returns whether this app stays; `false` means it is leaving for a newer version.
    /// Start accepting activation requests from future launches.
    pub fn spawn_listener(
        mut self,
        on_ask: impl Fn(Ask) -> bool + Send + 'static,
    ) -> ListenerHandle {
        let path = self.path.clone();
        let listener = self.listener.take().expect("listener already taken");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Windows hands the listener's mode on to its connections.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let mut line = String::new();
                        let mut reader = BufReader::new(&stream);
                        if reader.read_line(&mut line).is_ok() {
                            let stays = match line.trim() {
                                "SHOW" => on_ask(Ask::Show),
                                "TALK" => on_ask(Ask::Talk),
                                _ => true,
                            };
                            let _ = stream.write_all(if stays { "OK\n".into() } else { format!("{REPLACED}\n") }.as_bytes());
                            let _ = stream.flush();
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
                }
            }
        });
        ListenerHandle { stop, thread: Some(thread), path }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_prefers_runtime_dir_then_state_then_home() {
        let rt = Path::new("/run/user/1000");
        let st = Path::new("/tmp/xdg-state");
        let home = Path::new("/tmp/fake-home");

        assert_eq!(
            socket_path_from(Some(rt), Some(st), Some(home)),
            PathBuf::from("/run/user/1000/taskmaster-desktop.sock")
        );
        assert_eq!(
            socket_path_from(None, Some(st), Some(home)),
            PathBuf::from("/tmp/xdg-state/taskmaster/taskmaster-desktop.sock")
        );
        assert_eq!(
            socket_path_from(None, None, Some(home)),
            PathBuf::from("/tmp/fake-home/.local/state/taskmaster/taskmaster-desktop.sock")
        );
    }

    #[test]
    fn second_instance_activates_first_and_stale_socket_is_recovered() {
        use std::sync::atomic::AtomicUsize;

        let dir = std::env::temp_dir().join(format!("tm-single-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sock = dir.join("test.sock");

        let guard = match acquire_at(sock.clone(), Ask::Show).unwrap() {
            AcquireResult::Primary(g) => g,
            AcquireResult::Secondary => panic!("first instance must be primary"),
        };

        let shown = Arc::new(AtomicUsize::new(0));
        let shown_cb = Arc::clone(&shown);
        let talks = Arc::new(AtomicUsize::new(0));
        let talks_cb = Arc::clone(&talks);
        let handle = guard.spawn_listener(move |ask| {
            if ask == Ask::Talk { &talks_cb } else { &shown_cb }.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert!(matches!(acquire_at(sock.clone(), Ask::Talk).unwrap(), AcquireResult::Secondary));
        assert_eq!((talks.load(Ordering::SeqCst), shown.load(Ordering::SeqCst)), (1, 0));

        // Second launch with `Show` activates the primary.
        assert!(matches!(
            acquire_at(sock.clone(), Ask::Show).unwrap(),
            AcquireResult::Secondary
        ));
        assert_eq!(shown.load(Ordering::SeqCst), 1);

        // Second launch with --hidden (`Nothing`) does not show the window.
        assert!(matches!(
            acquire_at(sock.clone(), Ask::Nothing).unwrap(),
            AcquireResult::Secondary
        ));
        assert_eq!(shown.load(Ordering::SeqCst), 1);

        drop(handle);
        assert!(!sock.exists());

        // Stale socket file left on disk is cleaned up and recovered.
        let stale = wire::bind(&sock).unwrap();
        drop(stale);
        assert!(sock.exists());
        let recovered = acquire_at(sock.clone(), Ask::Show).unwrap();
        assert!(matches!(recovered, AcquireResult::Primary(_)));
        drop(recovered);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_newer_program_takes_over_from_the_one_still_running() {
        let dir = std::env::temp_dir().join(format!("tm-single-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("app");
        std::fs::write(&program, "old").unwrap();
        let stamp = ProgramStamp::of(program.clone());
        assert!(!stamp.replaced());
        std::fs::remove_file(&program).unwrap();
        assert!(!stamp.replaced(), "half way through an install");
        std::fs::write(&program, "newer").unwrap();
        assert!(stamp.replaced());

        let sock = dir.join("test.sock");
        let AcquireResult::Primary(guard) = acquire_at(sock.clone(), Ask::Show).unwrap() else { panic!("first") };
        let (leave, left) = std::sync::mpsc::channel();
        let handle = guard.spawn_listener(move |_| {
            leave.send(()).unwrap();
            !stamp.replaced()
        });
        let old = std::thread::spawn(move || {
            left.recv().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            drop(handle);
        });
        assert!(matches!(acquire_at(sock.clone(), Ask::Show).unwrap(), AcquireResult::Primary(_)), "the new one opens");
        old.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
