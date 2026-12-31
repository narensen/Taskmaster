//! A program run on a pseudo-terminal, for the CLIs that only show their sign-in screen
//! or their interactive mode to a terminal.
//!
//! The child is the leader of a new session, with the terminal as its controlling one, so
//! it and everything it starts can be killed as one group. Output arrives as raw bytes on
//! a channel; [`crate::screen::Screen`] turns them into text.
//!
//! Unix uses `openpty(3)` and Windows uses the native Win32 ConPTY (`CreatePseudoConsole`) API.

use std::ffi::OsStr;
use std::fs::File;
#[cfg(any(unix, windows))]
use std::io::Read;
use std::io::Write;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::{Arc, Mutex};

#[cfg(any(unix, windows))]
use anyhow::Context;
use tokio::sync::mpsc;

use crate::GroupGuard;

/// Whether this build can run a program on a terminal (Unix `openpty` or Windows ConPTY).
pub const AVAILABLE: bool = cfg!(any(unix, windows));

/// What a caller says when [`AVAILABLE`] is false.
pub const UNAVAILABLE: &str = "The terminal is not available on this platform.";

/// Keys a person can send to a terminal program besides plain text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Up,
    Down,
    Left,
    Right,
    Tab,
    Escape,
    Backspace,
    /// Ctrl-C.
    Interrupt,
}

impl Key {
    pub fn parse(name: &str) -> Option<Key> {
        Some(match name {
            "enter" => Key::Enter,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "tab" => Key::Tab,
            "escape" => Key::Escape,
            "backspace" => Key::Backspace,
            "interrupt" => Key::Interrupt,
            _ => return None,
        })
    }

    pub fn bytes(self) -> &'static [u8] {
        match self {
            Key::Enter => b"\r",
            Key::Up => b"\x1b[A",
            Key::Down => b"\x1b[B",
            Key::Right => b"\x1b[C",
            Key::Left => b"\x1b[D",
            Key::Tab => b"\t",
            Key::Escape => b"\x1b",
            Key::Backspace => b"\x7f",
            Key::Interrupt => b"\x03",
        }
    }
}

/// Exit status of a program run on a pseudo-terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtyStatus {
    code: Option<i32>,
}

impl PtyStatus {
    pub fn code(&self) -> Option<i32> {
        self.code
    }

    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Platform handle to the running terminal process.
pub struct PtyProcess {
    #[cfg(unix)]
    child: tokio::process::Child,
    #[cfg(windows)]
    win: Option<win_conpty::WinProcess>,
}

impl PtyProcess {
    pub async fn wait(&mut self) -> std::io::Result<PtyStatus> {
        #[cfg(unix)]
        {
            let status = self.child.wait().await?;
            Ok(PtyStatus { code: status.code() })
        }
        #[cfg(windows)]
        {
            let Some(proc) = self.win.take() else {
                return Ok(PtyStatus { code: None });
            };
            tokio::task::spawn_blocking(move || proc.wait())
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, UNAVAILABLE))
        }
    }
}

/// The writing end of a terminal: what is typed into the program.
#[derive(Clone)]
pub struct PtyWriter {
    file: Arc<Mutex<File>>,
    #[cfg(windows)]
    conpty: Arc<win_conpty::HpconHandle>,
}

impl PtyWriter {
    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = self.file.lock().unwrap();
        file.write_all(bytes)?;
        file.flush()
    }

    /// Change the terminal's size. The kernel tells the program with SIGWINCH (Unix) or
    /// `ResizePseudoConsole` (Windows ConPTY).
    #[cfg(unix)]
    pub fn resize(&self, rows: u16, cols: u16) -> std::io::Result<()> {
        let file = self.file.lock().unwrap();
        let size = libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: TIOCSWINSZ reads one winsize from the pointer; the descriptor is the open master.
        if unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCSWINSZ as _, &size) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn resize(&self, rows: u16, cols: u16) -> std::io::Result<()> {
        self.conpty.resize(rows.max(1), cols.max(1))
    }

    #[cfg(not(any(unix, windows)))]
    pub fn resize(&self, _rows: u16, _cols: u16) -> std::io::Result<()> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, UNAVAILABLE))
    }
}

/// A running program on a terminal. Dropping it kills the program's whole group.
pub struct PtyChild {
    pub child: PtyProcess,
    pub guard: GroupGuard,
    pub writer: PtyWriter,
    /// Raw output; closed when the program and everything holding the terminal are gone.
    pub output: mpsc::Receiver<Vec<u8>>,
}

/// Start `program` on a new terminal. Unsupported non-Unix/non-Windows platforms refuse cleanly.
#[cfg(not(any(unix, windows)))]
pub fn spawn<I, K, V>(_program: &Path, _args: &[&str], _cwd: &Path, _env: I, _rows: u16, _cols: u16) -> anyhow::Result<PtyChild>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    anyhow::bail!(UNAVAILABLE)
}

/// Start `program` on a new Windows ConPTY pseudo-console of `rows` by `cols` in `cwd`.
#[cfg(windows)]
pub fn spawn<I, K, V>(program: &Path, args: &[&str], cwd: &Path, env: I, rows: u16, cols: u16) -> anyhow::Result<PtyChild>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    win_conpty::spawn(program, args, cwd, env, rows, cols)
}

/// Start `program` on a new terminal of `rows` by `cols` in `cwd`, with `env` added.
#[cfg(unix)]
pub fn spawn<I, K, V>(program: &Path, args: &[&str], cwd: &Path, env: I, rows: u16, cols: u16) -> anyhow::Result<PtyChild>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let (master, slave) = open(rows, cols)?;
    let mut cmd = tokio::process::Command::new(program);
    for name in crate::parent_session_vars() {
        cmd.env_remove(name);
    }
    cmd.args(args)
        .current_dir(cwd)
        .envs(env)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave))
        .kill_on_drop(true);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().with_context(|| format!("could not start {}", program.display()))?;
    // The parent's copies of the terminal's far end close here, so a read sees the end
    // once the program exits.
    drop(cmd);
    let guard = GroupGuard::new(child.id().unwrap_or(0));
    let reader = File::from(master.try_clone()?);
    let writer = PtyWriter { file: Arc::new(Mutex::new(File::from(master))) };
    let (tx, output) = mpsc::channel(256);
    std::thread::spawn(move || read_loop(reader, tx));
    Ok(PtyChild { child: PtyProcess { child }, guard, writer, output })
}

#[cfg(any(unix, windows))]
fn read_loop(mut reader: File, tx: mpsc::Sender<Vec<u8>>) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            // EIO (Linux) or broken pipe (Windows ConPTY) means the far end closed.
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if tx.blocking_send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
        }
    }
}

/// Native Win32 ConPTY (`CreatePseudoConsole`) backend — zero extra crate dependencies.
#[cfg(windows)]
mod win_conpty {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr;

    type Handle = *mut c_void;
    type Hpcon = *mut c_void;
    const INVALID_HANDLE: Handle = -1isize as Handle;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
    const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
    const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_count_chars: u32,
        y_count_chars: u32,
        fill_attribute: u32,
        flags: u32,
        show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        std_input: Handle,
        std_output: Handle,
        std_error: Handle,
    }

    #[repr(C)]
    struct StartupInfoExW {
        startup_info: StartupInfoW,
        attribute_list: *mut c_void,
    }

    #[repr(C)]
    struct ProcessInformation {
        process: Handle,
        thread: Handle,
        process_id: u32,
        thread_id: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(read: *mut Handle, write: *mut Handle, sec: *mut c_void, size: u32) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn CreatePseudoConsole(size: Coord, input: Handle, output: Handle, flags: u32, phpc: *mut Hpcon) -> i32;
        fn ResizePseudoConsole(hpc: Hpcon, size: Coord) -> i32;
        fn ClosePseudoConsole(hpc: Hpcon);
        fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
        fn UpdateProcThreadAttribute(
            list: *mut c_void,
            flags: u32,
            attr: usize,
            value: *mut c_void,
            size: usize,
            prev: *mut c_void,
            ret_size: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(list: *mut c_void);
        fn CreateProcessW(
            app: *const u16,
            cmd: *mut u16,
            proc_attr: *mut c_void,
            thread_attr: *mut c_void,
            inherit: i32,
            flags: u32,
            env: *mut c_void,
            cwd: *const u16,
            startup: *mut StartupInfoW,
            info: *mut ProcessInformation,
        ) -> i32;
        fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
        fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
        fn TerminateProcess(h: Handle, exit_code: u32) -> i32;
    }

    pub struct HpconHandle(Mutex<Hpcon>);
    unsafe impl Send for HpconHandle {}
    unsafe impl Sync for HpconHandle {}

    impl HpconHandle {
        pub fn resize(&self, rows: u16, cols: u16) -> std::io::Result<()> {
            let guard = self.0.lock().unwrap();
            if guard.is_null() {
                return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pseudo-console closed"));
            }
            let size = Coord { x: cols.min(i16::MAX as u16) as i16, y: rows.min(i16::MAX as u16) as i16 };
            let hr = unsafe { ResizePseudoConsole(*guard, size) };
            if hr < 0 {
                return Err(std::io::Error::from_raw_os_error(hr));
            }
            Ok(())
        }
    }

    impl Drop for HpconHandle {
        fn drop(&mut self) {
            let mut guard = self.0.lock().unwrap();
            if !guard.is_null() {
                unsafe { ClosePseudoConsole(*guard) };
                *guard = ptr::null_mut();
            }
        }
    }

    pub struct WinProcess {
        process: Handle,
        _conpty: Arc<HpconHandle>,
    }
    unsafe impl Send for WinProcess {}

    impl WinProcess {
        pub fn wait(mut self) -> std::io::Result<PtyStatus> {
            unsafe {
                WaitForSingleObject(self.process, INFINITE);
                let mut code: u32 = 0;
                let ok = GetExitCodeProcess(self.process, &mut code) != 0;
                CloseHandle(self.process);
                self.process = ptr::null_mut();
                Ok(PtyStatus { code: ok.then_some(code as i32) })
            }
        }
    }

    impl Drop for WinProcess {
        fn drop(&mut self) {
            if !self.process.is_null() && self.process != INVALID_HANDLE {
                unsafe {
                    let _ = TerminateProcess(self.process, 1);
                    CloseHandle(self.process);
                }
                self.process = ptr::null_mut();
            }
        }
    }

    fn quote_arg(s: &str) -> String {
        if !s.is_empty() && !s.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
            return s.to_string();
        }
        let mut out = String::from("\"");
        let mut slashes = 0usize;
        for ch in s.chars() {
            match ch {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    out.push('"');
                    slashes = 0;
                }
                other => {
                    out.extend(std::iter::repeat_n('\\', slashes));
                    slashes = 0;
                    out.push(other);
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
        out
    }

    fn wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn spawn<I, K, V>(program: &Path, args: &[&str], cwd: &Path, env: I, rows: u16, cols: u16) -> anyhow::Result<PtyChild>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let (mut pty_in_read, mut pty_in_write) = (ptr::null_mut(), ptr::null_mut());
        let (mut pty_out_read, mut pty_out_write) = (ptr::null_mut(), ptr::null_mut());
        if unsafe { CreatePipe(&mut pty_in_read, &mut pty_in_write, ptr::null_mut(), 0) } == 0 {
            return Err(std::io::Error::last_os_error()).context("CreatePipe (ConPTY input) failed");
        }
        if unsafe { CreatePipe(&mut pty_out_read, &mut pty_out_write, ptr::null_mut(), 0) } == 0 {
            unsafe {
                CloseHandle(pty_in_read);
                CloseHandle(pty_in_write);
            }
            return Err(std::io::Error::last_os_error()).context("CreatePipe (ConPTY output) failed");
        }

        let mut hpcon: Hpcon = ptr::null_mut();
        let coord = Coord { x: cols.max(1).min(i16::MAX as u16) as i16, y: rows.max(1).min(i16::MAX as u16) as i16 };
        let hr = unsafe { CreatePseudoConsole(coord, pty_in_read, pty_out_write, 0, &mut hpcon) };
        unsafe {
            CloseHandle(pty_in_read);
            CloseHandle(pty_out_write);
        }
        if hr < 0 {
            unsafe {
                CloseHandle(pty_in_write);
                CloseHandle(pty_out_read);
            }
            return Err(std::io::Error::from_raw_os_error(hr)).context("CreatePseudoConsole failed");
        }
        let conpty = Arc::new(HpconHandle(Mutex::new(hpcon)));

        let mut attr_size: usize = 0;
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size) };
        let mut attr_buf = vec![0u8; attr_size.max(1)];
        let attr_ptr = attr_buf.as_mut_ptr() as *mut c_void;
        if unsafe { InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size) } == 0 {
            unsafe {
                CloseHandle(pty_in_write);
                CloseHandle(pty_out_read);
            }
            return Err(std::io::Error::last_os_error()).context("InitializeProcThreadAttributeList failed");
        }
        if unsafe {
            UpdateProcThreadAttribute(
                attr_ptr,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                hpcon,
                std::mem::size_of::<Hpcon>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            unsafe {
                DeleteProcThreadAttributeList(attr_ptr);
                CloseHandle(pty_in_write);
                CloseHandle(pty_out_read);
            }
            return Err(std::io::Error::last_os_error()).context("UpdateProcThreadAttribute(PSEUDOCONSOLE) failed");
        }

        let mut cmd_parts = vec![quote_arg(&program.to_string_lossy())];
        cmd_parts.extend(args.iter().map(|a| quote_arg(a)));
        let mut cmd_wide = wide_nul(OsStr::new(&cmd_parts.join(" ")));
        let cwd_wide = wide_nul(cwd.as_os_str());

        let mut merged: std::collections::BTreeMap<String, String> = std::env::vars()
            .filter(|(k, _)| !crate::parent_session_vars().iter().any(|skip| skip.eq_ignore_ascii_case(k)))
            .collect();
        for (k, v) in env {
            merged.insert(k.as_ref().to_string_lossy().into_owned(), v.as_ref().to_string_lossy().into_owned());
        }
        let mut env_block: Vec<u16> = Vec::new();
        for (k, v) in merged {
            env_block.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
            env_block.push(0);
        }
        env_block.push(0);

        let mut si = StartupInfoExW {
            startup_info: unsafe { std::mem::zeroed() },
            attribute_list: attr_ptr,
        };
        si.startup_info.cb = std::mem::size_of::<StartupInfoExW>() as u32;
        let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                ptr::null(),
                cmd_wide.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env_block.as_mut_ptr() as *mut c_void,
                cwd_wide.as_ptr(),
                &mut si.startup_info,
                &mut pi,
            )
        };
        unsafe { DeleteProcThreadAttributeList(attr_ptr) };
        if ok == 0 {
            unsafe {
                CloseHandle(pty_in_write);
                CloseHandle(pty_out_read);
            }
            return Err(std::io::Error::last_os_error()).with_context(|| format!("could not start {}", program.display()));
        }
        unsafe { CloseHandle(pi.thread) };

        let reader = unsafe { File::from_raw_handle(pty_out_read as RawHandle) };
        let writer_file = unsafe { File::from_raw_handle(pty_in_write as RawHandle) };
        let guard = GroupGuard(pi.process_id);
        let writer = PtyWriter { file: Arc::new(Mutex::new(writer_file)), conpty: conpty.clone() };
        let (tx, output) = mpsc::channel(256);
        std::thread::spawn(move || read_loop(reader, tx));
        Ok(PtyChild {
            child: PtyProcess { win: Some(WinProcess { process: pi.process, _conpty: conpty }) },
            guard,
            writer,
            output,
        })
    }
}

// Apple's openpty takes *mut termios and *mut winsize; Linux takes *const of both.
#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe fn call_openpty(master: &mut libc::c_int, slave: &mut libc::c_int, mut size: libc::winsize) -> libc::c_int {
    unsafe { libc::openpty(master, slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
unsafe fn call_openpty(master: &mut libc::c_int, slave: &mut libc::c_int, size: libc::winsize) -> libc::c_int {
    unsafe { libc::openpty(master, slave, std::ptr::null_mut(), std::ptr::null(), &size) }
}

#[cfg(unix)]
fn open(rows: u16, cols: u16) -> anyhow::Result<(OwnedFd, OwnedFd)> {
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: openpty writes two descriptors into the pointers given.
    // Apple takes *mut termios and *mut winsize; Linux takes *const of both.
    let rc = unsafe { call_openpty(&mut master, &mut slave, size) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("could not open a terminal");
    }
    // SAFETY: openpty succeeded, so both are open descriptors this process owns.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // SAFETY: FD_CLOEXEC only keeps the master out of other programs this process starts.
    unsafe {
        libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
    }
    Ok((master, slave))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    async fn collect(mut child: PtyChild) -> String {
        let mut text = Vec::new();
        while let Some(chunk) = child.output.recv().await {
            text.extend(chunk);
        }
        let _ = child.child.wait().await;
        String::from_utf8_lossy(&text).into_owned()
    }

    #[tokio::test]
    async fn a_program_sees_a_terminal_of_the_given_size() {
        let child = spawn(
            Path::new("/bin/sh"),
            &["-c", "test -t 1 && echo tty; stty size"],
            Path::new("/"),
            [("TERM", "dumb")],
            33,
            101,
        )
        .unwrap();
        let text = collect(child).await;
        assert!(text.contains("tty"), "{text:?}");
        assert!(text.contains("33 101"), "{text:?}");
    }

    #[tokio::test]
    async fn typed_text_reaches_the_program() {
        let child = spawn(Path::new("/bin/sh"), &["-c", "read line; echo got:$line"], Path::new("/"), [("TERM", "dumb")], 24, 80).unwrap();
        child.writer.write(b"hello").unwrap();
        child.writer.write(Key::Enter.bytes()).unwrap();
        let text = collect(child).await;
        assert!(text.contains("got:hello"), "{text:?}");
    }

    #[tokio::test]
    async fn a_terminal_can_be_resized() {
        let child = spawn(Path::new("/bin/sh"), &["-c", "read line; stty size"], Path::new("/"), [("TERM", "dumb")], 24, 80).unwrap();
        child.writer.resize(40, 120).unwrap();
        child.writer.write(b"go").unwrap();
        child.writer.write(Key::Enter.bytes()).unwrap();
        let text = collect(child).await;
        assert!(text.contains("40 120"), "{text:?}");
    }

    #[test]
    fn only_named_keys_parse() {
        assert_eq!(Key::parse("down"), Some(Key::Down));
        assert_eq!(Key::parse("rm -rf"), None);
    }
}
