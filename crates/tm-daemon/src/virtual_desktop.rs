//! Isolated Virtual Computer (`Xvfb` + lightweight WM + separate Chrome profile).
//!
//! Lets Taskmaster run an entire separate 1920×1080 Linux desktop on a hidden X11 display
//! (e.g. `DISPLAY=:99`) so agents can browse, click, type, and inspect apps in parallel
//! while the user continues using their real laptop screen uninterrupted.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

const DEFAULT_WIDTH: u32 = 1920;
const DEFAULT_HEIGHT: u32 = 1080;

/// Maximum number of concurrent per-bot virtual computers (bounded for 14 GB RAM).
pub const MAX_VIRTUAL_COMPUTERS: usize = 3;

/// Idle duration after which an unused per-bot virtual computer is automatically stopped.
pub const IDLE_SHUTDOWN_SECS: u64 = 10 * 60;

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

/// First loopback Chrome DevTools Protocol port used by this daemon.
/// `TASKMASTER_CDP_PORT` moves it, so two daemons on one machine never drive the same Chrome.
fn base_cdp_port() -> u16 {
    std::env::var("TASKMASTER_CDP_PORT")
        .ok()
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or(9222)
}

/// The CDP port of the computer the current work targets. `0`, which nothing can listen on, while
/// that bot's own computer is off: another bot's Chrome must never answer in its place.
pub fn virtual_cdp_port() -> u16 {
    match scoped_target() {
        Some(ComputerTarget::Virtual { bot_id }) => bot_computer_info(&bot_id).map_or(0, |i| i.cdp_port),
        Some(ComputerTarget::Host) => {
            let base = base_cdp_port();
            let taken = state().lock().unwrap().computers.values().any(|c| c.cdp_port == base);
            if taken { base.saturating_add(HOST_CDP_OFFSET) } else { base }
        }
        None => base_cdp_port(),
    }
}

/// Where the person's own CDP Chrome goes while a bot's computer has the first port.
const HOST_CDP_OFFSET: u16 = 100;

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

/// Per-session / per-turn target computer: either the person's real Host screen or a
/// bot's own isolated Virtual Computer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum ComputerTarget {
    #[default]
    Host,
    Virtual { bot_id: String },
}

impl ComputerTarget {
    pub fn virtual_for(bot_id: &str) -> Self {
        Self::Virtual {
            bot_id: canonical_bot_id(bot_id),
        }
    }

    pub fn from_mode_and_bot(mode: DesktopMode, bot_id: &str) -> Self {
        match mode {
            DesktopMode::Host => Self::Host,
            DesktopMode::Virtual => Self::virtual_for(bot_id),
        }
    }

    pub fn is_virtual(&self) -> bool {
        matches!(self, Self::Virtual { .. })
    }

    pub fn bot_id(&self) -> Option<&str> {
        match self {
            Self::Host => None,
            Self::Virtual { bot_id } => Some(bot_id.as_str()),
        }
    }

    pub fn mode_str(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Virtual { .. } => "virtual",
        }
    }

    /// This target's running X11 display. Never starts one.
    pub fn active_display(&self) -> Option<String> {
        match self {
            Self::Host => None,
            Self::Virtual { bot_id } => bot_computer_info(bot_id).map(|i| i.display),
        }
    }

    /// Start this target's computer if it has one of its own and it is off.
    pub fn ensure(&self) -> anyhow::Result<()> {
        match self {
            Self::Host => Ok(()),
            Self::Virtual { bot_id } => ensure_bot_computer(bot_id).map(|_| ()),
        }
    }
}

tokio::task_local! {
    static TARGET: ComputerTarget;
}

/// A display that cannot exist. Work scoped to a bot's own computer gets it while that computer is
/// off, so a tool fails instead of falling through to the person's real screen.
pub const NO_DISPLAY: &str = ":taskmaster-off";

/// The computer the current work was told to use, if it was told.
pub fn scoped_target() -> Option<ComputerTarget> {
    TARGET.try_with(Clone::clone).ok()
}

/// The computer the current work uses: the scoped one, else what the older whole-daemon switch says.
pub fn current_target() -> ComputerTarget {
    scoped_target().unwrap_or_else(legacy_default_target)
}

/// Run `fut` against `target`. The scope does not follow onto other tasks or threads by itself:
/// use [`spawn_blocking`] and [`in_current_target`] there.
pub async fn with_target<F: std::future::Future>(target: ComputerTarget, fut: F) -> F::Output {
    TARGET.scope(target, fut).await
}

pub fn with_target_sync<R>(target: ComputerTarget, f: impl FnOnce() -> R) -> R {
    TARGET.sync_scope(target, f)
}

/// `tokio::task::spawn_blocking` that keeps the caller's target.
pub fn spawn_blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> tokio::task::JoinHandle<R> {
    let target = scoped_target();
    tokio::task::spawn_blocking(move || match target {
        Some(target) => with_target_sync(target, f),
        None => f(),
    })
}

/// Carry the caller's target into a future that will run as its own task.
pub fn in_current_target<F: std::future::Future>(fut: F) -> impl std::future::Future<Output = F::Output> {
    let target = scoped_target();
    async move {
        match target {
            Some(target) => with_target(target, fut).await,
            None => fut.await,
        }
    }
}

/// Canonical bot id used for virtual computer pooling. Empty / `"default"` map to `DEFAULT_BOT_ID`.
pub fn canonical_bot_id(bot_id: &str) -> String {
    let trimmed = bot_id.trim();
    if trimmed.is_empty() || trimmed == crate::bots::DEFAULT_BOT_ID || trimmed == "default" {
        crate::bots::DEFAULT_BOT_ID.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn is_default_bot(bot_id: &str) -> bool {
    canonical_bot_id(bot_id) == crate::bots::DEFAULT_BOT_ID
}

fn sanitize_bot_slug(bot_id: &str) -> String {
    let id = bot_id.trim();
    let slug: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .take(64)
        .collect();
    if slug == id && !slug.is_empty() {
        return slug;
    }
    // Two ids may flatten to one name. Sign-ins must not be shared, so the id itself goes in too.
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{slug}-{hash:016x}")
}

/// Whether this message asks the bot to work on the person's own screen or in their own Chrome.
/// "Save it to my desktop" and "my browser is slow" do not.
pub fn person_asks_for_host_screen(task: &str) -> bool {
    let low = task.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<&str> = low
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .filter(|w| !w.is_empty())
        .collect();
    let any = |w: Option<&&str>, set: &[&str]| w.is_some_and(|w| set.contains(w));
    words.iter().enumerate().any(|(i, noun)| {
        let (seen, moved) = match *noun {
            "screen" | "chrome" | "browser" | "monitor" => (true, true),
            "desktop" | "laptop" | "computer" | "pc" => (false, true),
            _ => return false,
        };
        let mut start = i;
        let mut own = false;
        while start > 0 && any(words.get(start - 1), &["own", "real", "actual", "personal", "signed-in", "host", "laptop", "desktop", "main", "google"]) {
            start -= 1;
            own |= any(words.get(start), &["own", "real", "actual", "personal", "signed-in", "host"]);
        }
        // "my local pc" is still "my pc", but "the local browser" is nobody's in particular.
        if start > 1 && words[start - 1] == "local" && words[start - 2] == "my" {
            start -= 1;
        }
        let mine = start > 0 && words[start - 1] == "my";
        let the = start > 0 && words[start - 1] == "the";
        if mine || the {
            start -= 1;
        }
        // "the real screen" and "host screen" mean the person's; "the screen" may be the bot's.
        if !mine && !own {
            return false;
        }
        if any(words.get(i + 1), &["extension", "extensions", "plugin", "app", "game", "project", "code", "recording", "recorder", "time", "size", "file", "files", "folder", "folders"]) {
            return false;
        }
        let before = start.checked_sub(1).and_then(|n| words.get(n));
        let taken = |w: Option<&&str>| any(w, &["use", "using", "control", "controlling", "access", "accessing"]);
        // "access to my pc", "control of my laptop".
        let linked = any(before, &["to", "of", "over"]) && taken(start.checked_sub(2).and_then(|n| words.get(n)));
        let asked = taken(before)
            || linked
            || (seen && any(before, &["on", "in", "inside", "with", "via", "through", "at", "see"]))
            || (moved && own && any(before, &["on", "in", "inside", "with", "via", "through"]));
        let refused = words[start.saturating_sub(4)..start]
            .iter()
            .any(|w| matches!(*w, "not" | "don't" | "dont" | "never" | "without" | "avoid" | "no" | "stop" | "isn't"));
        asked && !refused
    })
}

/// The person sends the bot back to its own computer, or off theirs.
pub fn person_asks_for_the_bots_computer(task: &str) -> bool {
    let low = task.to_lowercase().replace('\u{2019}', "'");
    if low.contains("virtual") || ["your", " ur"].iter().any(|your| {
        ["", " own"].iter().any(|own| ["browser", "chrome", "computer", "screen", "desktop", "pc", "laptop"].iter().any(|w| low.contains(&format!("{your}{own} {w}"))))
    }) {
        return true;
    }
    ["not", "don't", "dont", "stop", "off", "leave", "without"].iter().any(|no| {
        ["", " use", " using", " touch", " touching", " on"].iter().any(|verb| {
            ["screen", "browser", "chrome", "computer", "desktop", "pc", "laptop", "mouse"].iter().any(|w| low.contains(&format!("{no}{verb} my {w}")))
        })
    })
}

/// Decide the desktop mode once per turn:
/// 1. Explicit routine mode (`"virtual"` or `"host"`),
/// 2. Else `Host` when the person clearly asks for their own screen or own Chrome in that message,
/// 3. Else `bot_desktop_mode` (`"virtual"` or `"host"`),
/// 4. Else `settings_default_mode` (`"virtual"` or `"host"`),
/// 5. Else `DesktopMode::Virtual`.
pub fn resolve_turn_desktop_mode(
    routine_mode: Option<&str>,
    bot_desktop_mode: &str,
    settings_default_mode: &str,
    task: &str,
) -> DesktopMode {
    if let Some(rm) = routine_mode.map(str::trim).filter(|s| !s.is_empty()) {
        if rm.eq_ignore_ascii_case("virtual") {
            return DesktopMode::Virtual;
        }
        if rm.eq_ignore_ascii_case("host") {
            return DesktopMode::Host;
        }
    }
    if person_asks_for_host_screen(task) {
        return DesktopMode::Host;
    }
    let b = bot_desktop_mode.trim();
    if b.eq_ignore_ascii_case("virtual") {
        return DesktopMode::Virtual;
    }
    if b.eq_ignore_ascii_case("host") {
        return DesktopMode::Host;
    }
    let s = settings_default_mode.trim();
    if s.eq_ignore_ascii_case("host") {
        return DesktopMode::Host;
    }
    DesktopMode::Virtual
}

#[derive(Debug, Clone, Serialize)]
pub struct VirtualComputerInfo {
    pub bot_id: String,
    pub display: String,
    pub cdp_port: u16,
    pub chrome_profile: PathBuf,
    pub apps_profile_root: PathBuf,
    pub width: u32,
    pub height: u32,
    pub wm: Option<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PidLedgerEntry {
    bot_id: String,
    display_num: u32,
    xvfb_pid: u32,
    wm_pid: Option<u32>,
    child_pids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PidLedger {
    daemon_pid: u32,
    entries: Vec<PidLedgerEntry>,
}

fn spawn_in_own_pgrp(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if pid == 0 {
            return;
        }
        let pg = format!("-{pid}");
        let _ = Command::new("kill").args(["-TERM", &pg]).status();
        let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

fn force_kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if pid == 0 {
            return;
        }
        let pg = format!("-{pid}");
        let _ = Command::new("kill").args(["-KILL", &pg]).status();
        let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Signal every process whose command line has `pattern`. True if there was one. Run by name:
/// `pkill` is a link to `pgrep`, and following it gives a program that only lists.
fn stop_matching(signal: &str, pattern: &str) -> bool {
    Command::new("pkill")
        .args([signal, "-f", "--", pattern])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

struct BotVirtualComputer {
    bot_id: String,
    display_num: u32,
    display: String,
    cdp_port: u16,
    chrome_profile: PathBuf,
    apps_profile_root: PathBuf,
    width: u32,
    height: u32,
    xvfb: Child,
    wm: Option<Child>,
    wm_name: Option<String>,
    children: Vec<Child>,
    last_used: Instant,
}

impl BotVirtualComputer {
    fn info(&self) -> VirtualComputerInfo {
        VirtualComputerInfo {
            bot_id: self.bot_id.clone(),
            display: self.display.clone(),
            cdp_port: self.cdp_port,
            chrome_profile: self.chrome_profile.clone(),
            apps_profile_root: self.apps_profile_root.clone(),
            width: self.width,
            height: self.height,
            wm: self.wm_name.clone(),
        }
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.xvfb.try_wait(), Ok(None))
    }

    fn reap_finished_children(&mut self) {
        self.children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
    }

    /// Only what this daemon started here. The person may have the same profile open on their own
    /// screen to sign in, and that window is theirs.
    fn shutdown_chrome_children(&mut self) {
        self.reap_finished_children();
        let launched = !self.children.is_empty();
        for child in self.children.drain(..) {
            let pid = child.id();
            kill_process_group(pid);
            let mut c = child;
            let deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < deadline {
                if matches!(c.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            if matches!(c.try_wait(), Ok(None)) {
                force_kill_process_group(pid);
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        if !launched {
            return;
        }
        let pattern = format!("--user-data-dir={}", self.chrome_profile.display());
        if stop_matching("-TERM", &pattern) {
            let lock = self.chrome_profile.join("SingletonLock");
            let deadline = Instant::now() + Duration::from_millis(800);
            while lock.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(40));
            }
            if lock.exists() {
                stop_matching("-KILL", &pattern);
            }
        }
    }

    fn shutdown(&mut self) {
        self.shutdown_chrome_children();
        if let Some(ref mut wm) = self.wm {
            let pid = wm.id();
            kill_process_group(pid);
            let _ = wm.kill();
            let _ = wm.wait();
        }
        // Xvfb removes its lock and socket only when it is asked to stop.
        kill_process_group(self.xvfb.id());
        let deadline = Instant::now() + Duration::from_millis(1_500);
        while self.is_alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
    }

    fn ledger_entry(&self) -> PidLedgerEntry {
        PidLedgerEntry {
            bot_id: self.bot_id.clone(),
            display_num: self.display_num,
            xvfb_pid: self.xvfb.id(),
            wm_pid: self.wm.as_ref().map(Child::id),
            child_pids: self.children.iter().map(Child::id).collect(),
        }
    }
}

impl Drop for BotVirtualComputer {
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
    computers: HashMap<String, BotVirtualComputer>,
    audio: Option<RunningAudio>,
    reaper_running: bool,
    /// Turns using each bot's computer right now. Those computers are not stopped to save memory.
    leases: HashMap<String, usize>,
}

/// Held while a turn works, so its computer is neither idle nor given away.
#[derive(Debug)]
pub struct ComputerLease {
    bot_id: String,
}

impl ComputerLease {
    pub fn hold(target: &ComputerTarget) -> Option<Self> {
        let bot_id = target.bot_id()?.to_string();
        *state().lock().unwrap().leases.entry(bot_id.clone()).or_default() += 1;
        Some(Self { bot_id })
    }
}

impl Drop for ComputerLease {
    fn drop(&mut self) {
        let mut guard = state().lock().unwrap();
        if let Some(n) = guard.leases.get_mut(&self.bot_id) {
            *n -= 1;
            if *n == 0 {
                guard.leases.remove(&self.bot_id);
            }
        }
        if let Some(c) = guard.computers.get_mut(&self.bot_id) {
            c.last_used = Instant::now();
        }
    }
}

/// One computer starts or stops at a time, apart from [`STATE`], which every tool call reads.
static CHANGING: Mutex<()> = Mutex::new(());

static STATE: OnceLock<Mutex<VirtualState>> = OnceLock::new();
static CLEANED_STALE_ONCE: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<VirtualState> {
    STATE.get_or_init(|| {
        Mutex::new(VirtualState {
            mode: DesktopMode::Host,
            computers: HashMap::new(),
            audio: None,
            reaper_running: false,
            leases: HashMap::new(),
        })
    })
}

fn pid_ledger_path() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("tm-virtual-pids-{}.json", std::process::id()));
    }
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("virtual-pids.json")
}

fn persist_pid_ledger_locked(computers: &HashMap<String, BotVirtualComputer>) {
    let path = pid_ledger_path();
    if computers.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let ledger = PidLedger {
        daemon_pid: std::process::id(),
        entries: computers.values().map(BotVirtualComputer::ledger_entry).collect(),
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec(&ledger)
        && std::fs::write(&tmp, bytes).is_ok()
    {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(target_os = "linux")]
fn pid_is_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(not(target_os = "linux"))]
fn pid_is_alive(_pid: u32) -> bool {
    true
}

/// Whether `pid` is still what the ledger recorded: a process on that display. Process ids are
/// reused, and the person's own Chrome must not be mistaken for a bot's.
#[cfg(target_os = "linux")]
fn pid_belongs_to_display(pid: u32, display_num: u32) -> bool {
    let read = |what: &str| std::fs::read(format!("/proc/{pid}/{what}")).unwrap_or_default();
    let display = format!(":{display_num}");
    let cmdline = read("cmdline");
    let mut args = cmdline.split(|b| *b == 0);
    if args.next().is_some_and(|prog| prog.ends_with(b"Xvfb")) {
        return args.next() == Some(display.as_bytes());
    }
    let wanted = format!("DISPLAY={display}");
    read("environ").split(|b| *b == 0).any(|var| var == wanted.as_bytes())
}

#[cfg(not(target_os = "linux"))]
fn pid_belongs_to_display(_pid: u32, _display_num: u32) -> bool {
    false
}

/// Clean up orphaned virtual desktop processes recorded by an earlier crashed daemon.
pub fn cleanup_stale_virtual_processes() {
    let path = pid_ledger_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(ledger) = serde_json::from_str::<PidLedger>(&text) else {
        return;
    };
    let daemon_lives = std::fs::read(format!("/proc/{}/cmdline", ledger.daemon_pid))
        .is_ok_and(|raw| String::from_utf8_lossy(&raw).contains("tm-daemon"));
    if ledger.daemon_pid == std::process::id() || daemon_lives {
        return;
    }
    let mut killed = 0usize;
    for entry in &ledger.entries {
        for &pid in entry
            .child_pids
            .iter()
            .chain(entry.wm_pid.iter())
            .chain(std::iter::once(&entry.xvfb_pid))
        {
            if pid_belongs_to_display(pid, entry.display_num) {
                kill_process_group(pid);
                killed += 1;
            }
        }
    }
    if killed > 0 {
        std::thread::sleep(Duration::from_millis(250));
        for entry in &ledger.entries {
            for &pid in entry
                .child_pids
                .iter()
                .chain(entry.wm_pid.iter())
                .chain(std::iter::once(&entry.xvfb_pid))
            {
                if pid_belongs_to_display(pid, entry.display_num) {
                    force_kill_process_group(pid);
                }
            }
        }
        crate::log::note(&format!(
            "virtual-desktop: cleaned up {killed} orphaned process(es) from crashed daemon {}",
            ledger.daemon_pid
        ));
    }
    let _ = std::fs::remove_file(&path);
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

fn find_free_display(used: &HashSet<u32>) -> Option<u32> {
    (99..=199).filter(|n| !used.contains(n)).find(|n| {
        let sock = format!("/tmp/.X11-unix/X{n}");
        let lock = format!("/tmp/.X{n}-lock");
        // A killed Xvfb leaves both behind. Only its owner may remove them.
        if let Ok(pid) = std::fs::read_to_string(&lock)
            && pid.trim().parse().is_ok_and(|pid| !pid_is_alive(pid))
        {
            let _ = std::fs::remove_file(&sock);
            let _ = std::fs::remove_file(&lock);
        }
        !Path::new(&sock).exists() && !Path::new(&lock).exists()
    })
}

fn port_is_free(port: u16) -> bool {
    port >= 1024 && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn allocate_cdp_port(bot_id: &str, used_ports: &HashSet<u16>) -> anyhow::Result<u16> {
    let base = base_cdp_port();
    let mut candidates: Vec<u16> = Vec::with_capacity(66);
    if is_default_bot(bot_id) {
        candidates.push(base);
        for offset in 1..=64u16 {
            if let Some(p) = base.checked_add(offset) {
                candidates.push(p);
            }
        }
    } else {
        for offset in 1..=64u16 {
            if let Some(p) = base.checked_add(offset) {
                candidates.push(p);
            }
        }
        candidates.push(base);
    }
    for p in candidates {
        if !used_ports.contains(&p) && port_is_free(p) {
            return Ok(p);
        }
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .context("could not allocate a free loopback CDP port")?;
    Ok(listener.local_addr()?.port())
}

pub fn virtual_chrome_profile_dir() -> PathBuf {
    crate::computer_platform::home_dir()
        .join(".taskmaster")
        .join("virtual-chrome")
}

/// Persistent Chrome profile directory for `bot_id`.
/// The default bot keeps `~/.taskmaster/virtual-chrome` so existing sign-ins survive;
/// other bots get their own isolated folder under `~/.taskmaster/virtual-bots/<bot>/chrome`.
pub fn virtual_chrome_profile_dir_for(bot_id: &str) -> PathBuf {
    if is_default_bot(bot_id) {
        virtual_chrome_profile_dir()
    } else {
        crate::computer_platform::home_dir()
            .join(".taskmaster")
            .join("virtual-bots")
            .join(sanitize_bot_slug(bot_id))
            .join("chrome")
    }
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

/// Per-bot isolated app profile root. Default bot keeps `~/.taskmaster/virtual-apps`.
pub fn virtual_apps_profile_root_for(bot_id: &str) -> PathBuf {
    if is_default_bot(bot_id) {
        virtual_apps_profile_root()
    } else {
        crate::computer_platform::home_dir()
            .join(".taskmaster")
            .join("virtual-bots")
            .join(sanitize_bot_slug(bot_id))
            .join("apps")
    }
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

pub fn is_xvfb_installed() -> bool {
    cfg!(target_os = "linux") && has_bin("Xvfb")
}

/// Whether the current work targets the person's screen or a bot's own computer.
pub fn current_mode() -> DesktopMode {
    match scoped_target() {
        Some(target) if target.is_virtual() => DesktopMode::Virtual,
        Some(_) => DesktopMode::Host,
        None => state().lock().unwrap().mode,
    }
}

/// What a caller that names no session gets: the older whole-daemon switch, where Virtual means the
/// main bot's computer.
pub fn legacy_default_target() -> ComputerTarget {
    ComputerTarget::from_mode_and_bot(state().lock().unwrap().mode, crate::bots::DEFAULT_BOT_ID)
}

/// `None` when the current work targets the person's real screen. Otherwise the `DISPLAY` of the
/// bot's own computer, or [`NO_DISPLAY`] while it is off.
pub fn active_virtual_display() -> Option<String> {
    let target = current_target();
    target.is_virtual().then(|| target.active_display().unwrap_or_else(|| NO_DISPLAY.to_string()))
}

/// Return the running virtual computer info for `bot_id`, if it is currently alive.
pub fn bot_computer_info(bot_id: &str) -> Option<VirtualComputerInfo> {
    let key = canonical_bot_id(bot_id);
    let mut guard = state().lock().unwrap();
    if let Some(c) = guard.computers.get_mut(&key) {
        if c.is_alive() {
            c.reap_finished_children();
            return Some(c.info());
        }
        guard.computers.remove(&key);
        persist_pid_ledger_locked(&guard.computers);
    }
    None
}

/// Mark `bot_id`'s virtual computer as recently used so it stays alive while active.
pub fn touch_bot_computer(bot_id: &str) {
    let key = canonical_bot_id(bot_id);
    let mut guard = state().lock().unwrap();
    if let Some(c) = guard.computers.get_mut(&key) {
        c.last_used = Instant::now();
    }
}

/// Take `ids` out of the pool, then stop them without holding the lock every tool call needs.
fn stop_computers(ids: &[String], why: &str) -> usize {
    let gone: Vec<BotVirtualComputer> = {
        let mut guard = state().lock().unwrap();
        let gone = ids.iter().filter_map(|id| guard.computers.remove(id)).collect();
        persist_pid_ledger_locked(&guard.computers);
        gone
    };
    let n = gone.len();
    for c in gone {
        crate::log::note(&format!("virtual-desktop: stopping {} of bot `{}` ({why})", c.display, c.bot_id));
        let target = ComputerTarget::virtual_for(&c.bot_id);
        drop(c);
        crate::computer_use::reset_capture_session_for(&target);
    }
    n
}

/// Stop computers nobody has used for `idle_limit`. One a turn still holds is never idle.
pub fn reap_idle_computers(now: Instant, idle_limit: Duration) -> usize {
    let _changing = CHANGING.lock().unwrap();
    let expired: Vec<String> = {
        let mut guard = state().lock().unwrap();
        let VirtualState { computers, leases, .. } = &mut *guard;
        computers
            .iter_mut()
            .filter_map(|(id, c)| {
                let idle = !leases.contains_key(id) && now.saturating_duration_since(c.last_used) >= idle_limit;
                (idle || !c.is_alive()).then(|| id.clone())
            })
            .collect()
    };
    if expired.is_empty() { 0 } else { stop_computers(&expired, "idle") }
}

fn ensure_reaper_thread_locked(guard: &mut VirtualState) {
    if guard.reaper_running || cfg!(test) {
        return;
    }
    guard.reaper_running = true;
    std::thread::Builder::new()
        .name("tm-virtual-reaper".into())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(60));
                reap_idle_computers(Instant::now(), Duration::from_secs(IDLE_SHUTDOWN_SECS));
                let mut guard = state().lock().unwrap();
                if guard.computers.is_empty() {
                    guard.reaper_running = false;
                    break;
                }
            }
        })
        .ok();
}

pub fn status() -> VirtualDesktopStatus {
    let xvfb_installed = has_bin("Xvfb");
    let detected_wm = detect_wm().map(str::to_string);
    let target = scoped_target();
    let running = bot_computer_info(target.as_ref().and_then(ComputerTarget::bot_id).unwrap_or_default());
    let install_hint = if !cfg!(target_os = "linux") {
        Some("Virtual isolated display uses Linux Xvfb; Host Screen + Chrome CDP works natively on this OS.".into())
    } else if !xvfb_installed {
        Some("sudo apt install -y xvfb openbox".into())
    } else if detected_wm.is_none() {
        Some("sudo apt install -y openbox".into())
    } else {
        None
    };
    VirtualDesktopStatus {
        available: xvfb_installed,
        xvfb_installed,
        wm: running.as_ref().and_then(|r| r.wm.clone()).or(detected_wm),
        running: running.is_some(),
        width: running.as_ref().map_or(DEFAULT_WIDTH, |r| r.width),
        height: running.as_ref().map_or(DEFAULT_HEIGHT, |r| r.height),
        display: running.map(|r| r.display),
        install_hint,
    }
}

/// Start (or return the running) computer of `bot_id`. At most [`MAX_VIRTUAL_COMPUTERS`] run at
/// once: the one used longest ago makes room, unless a turn is still working on every one of them.
pub fn ensure_bot_computer(bot_id: &str) -> anyhow::Result<VirtualComputerInfo> {
    let key = canonical_bot_id(bot_id);
    let running = || {
        let mut guard = state().lock().unwrap();
        let c = guard.computers.get_mut(&key)?;
        if !c.is_alive() {
            return None;
        }
        c.last_used = Instant::now();
        c.reap_finished_children();
        Some(c.info())
    };
    if let Some(info) = running() {
        return Ok(info);
    }
    let _changing = CHANGING.lock().unwrap();
    if let Some(info) = running() {
        return Ok(info);
    }
    if !CLEANED_STALE_ONCE.swap(true, Ordering::Relaxed) {
        cleanup_stale_virtual_processes();
    }
    let gone: Vec<String> = {
        let mut guard = state().lock().unwrap();
        let mut gone: Vec<String> = guard.computers.iter_mut().filter_map(|(id, c)| (!c.is_alive()).then(|| id.clone())).collect();
        if guard.computers.len() - gone.len() >= MAX_VIRTUAL_COMPUTERS {
            let oldest = guard
                .computers
                .iter()
                .filter(|(id, _)| !guard.leases.contains_key(*id) && !gone.contains(id))
                .min_by_key(|(_, c)| c.last_used)
                .map(|(id, _)| id.clone());
            let Some(oldest) = oldest else {
                bail!(
                    "All {MAX_VIRTUAL_COMPUTERS} bot computers are in use, which is the most this machine runs at once. Wait for a bot to finish, or stop one, then try again."
                );
            };
            gone.push(oldest);
        }
        gone
    };
    if !gone.is_empty() {
        stop_computers(&gone, "making room");
    }

    let xvfb_bin = tm_harness::sandbox::resolve_binary("Xvfb").context(
        "This bot works on its own computer, which needs `Xvfb`, and that is not installed here. Install it with `sudo apt install -y xvfb openbox`, or set this bot to use your screen",
    )?;
    let (used_displays, used_ports): (HashSet<u32>, HashSet<u16>) = {
        let guard = state().lock().unwrap();
        guard.computers.values().map(|c| (c.display_num, c.cdp_port)).unzip()
    };
    let num = find_free_display(&used_displays)
        .context("no free X11 display number available (:99..:199)")?;
    let cdp_port = allocate_cdp_port(&key, &used_ports)?;
    let display = format!(":{num}");
    let spec = format!("{DEFAULT_WIDTH}x{DEFAULT_HEIGHT}x24");
    let chrome_profile = virtual_chrome_profile_dir_for(&key);
    let apps_profile_root = virtual_apps_profile_root_for(&key);

    let mut xvfb_cmd = Command::new(xvfb_bin);
    spawn_in_own_pgrp(&mut xvfb_cmd);
    let mut xvfb = xvfb_cmd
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
        std::thread::sleep(Duration::from_millis(20));
    }
    if !Path::new(&sock_path).exists() {
        let _ = xvfb.kill();
        let _ = xvfb.wait();
        bail!("Xvfb display {display} did not become ready within 3s");
    }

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

    let wm_name = detect_wm().map(str::to_string);
    let wm = wm_name.as_deref().and_then(|name| {
        let bin = tm_harness::sandbox::resolve_binary(name).ok()?;
        let mut cmd = Command::new(bin);
        apply_virtual_env(&mut cmd, &display);
        spawn_in_own_pgrp(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    });

    crate::log::note(&format!(
        "virtual-desktop: started Xvfb {display} for bot `{key}` ({DEFAULT_WIDTH}x{DEFAULT_HEIGHT}) cdp={cdp_port} wm={}",
        wm_name.as_deref().unwrap_or("none")
    ));

    let comp = BotVirtualComputer {
        bot_id: key.clone(),
        display_num: num,
        display,
        cdp_port,
        chrome_profile,
        apps_profile_root,
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
        xvfb,
        wm,
        wm_name,
        children: Vec::new(),
        last_used: Instant::now(),
    };
    let info = comp.info();
    let mut guard = state().lock().unwrap();
    guard.computers.insert(key.clone(), comp);
    persist_pid_ledger_locked(&guard.computers);
    ensure_reaper_thread_locked(&mut guard);
    drop(guard);

    crate::computer_use::reset_capture_session_for(&ComputerTarget::Virtual { bot_id: key });
    Ok(info)
}

/// Start the isolated 1920×1080 virtual desktop (`Xvfb` + lightweight WM) for the default bot
/// if not running, and return its status.
pub fn start() -> anyhow::Result<VirtualDesktopStatus> {
    ensure_bot_computer(crate::bots::DEFAULT_BOT_ID)?;
    state().lock().unwrap().mode = DesktopMode::Virtual;
    Ok(status())
}

/// Set the older whole-daemon switch between the person's screen and the main bot's computer. A
/// turn has its own target and does not read it.
pub fn set_mode(mode: DesktopMode) -> anyhow::Result<VirtualDesktopStatus> {
    if mode == DesktopMode::Virtual {
        return start();
    }
    state().lock().unwrap().mode = DesktopMode::Host;
    crate::log::note("virtual-desktop: switched target mode to host");
    Ok(status())
}

/// Stop one bot's computer and everything running on it.
pub fn stop_bot_computer(bot_id: &str) -> bool {
    let _changing = CHANGING.lock().unwrap();
    stop_computers(&[canonical_bot_id(bot_id)], "asked to stop") > 0
}

/// Stop every computer and the virtual audio bridges. Used when the daemon stops.
pub fn stop_all() {
    let _changing = CHANGING.lock().unwrap();
    let all: Vec<String> = state().lock().unwrap().computers.keys().cloned().collect();
    if !all.is_empty() {
        stop_computers(&all, "daemon stopping");
    }
    stop_virtual_audio();
}

/// Turn off the main bot's computer and point the older whole-daemon switch at the person's screen.
pub fn stop() -> VirtualDesktopStatus {
    stop_bot_computer(crate::bots::DEFAULT_BOT_ID);
    let audio = {
        let mut guard = state().lock().unwrap();
        guard.mode = DesktopMode::Host;
        if guard.computers.is_empty() { guard.audio.take() } else { None }
    };
    drop(audio);
    status()
}

fn register_bot_child(bot_id: &str, child: Child) {
    let key = canonical_bot_id(bot_id);
    let mut guard = state().lock().unwrap();
    if let Some(c) = guard.computers.get_mut(&key) {
        c.reap_finished_children();
        c.children.push(child);
        c.last_used = Instant::now();
        persist_pid_ledger_locked(&guard.computers);
    }
}

/// Bring back a bot's Chrome, and its display if that died too. Waits up to 6 s for the CDP port.
pub fn restart_bot_virtual_chrome(bot_id: &str, url: Option<&str>) -> anyhow::Result<VirtualComputerInfo> {
    let key = canonical_bot_id(bot_id);
    // Taken out while it stops: other bots' tool calls read the pool.
    let mut old = state().lock().unwrap().computers.get_mut(&key).map(|c| std::mem::take(&mut c.children)).unwrap_or_default();
    for child in &mut old {
        kill_process_group(child.id());
    }
    let deadline = Instant::now() + Duration::from_millis(1_500);
    while old.iter_mut().any(|c| matches!(c.try_wait(), Ok(None))) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    for child in &mut old {
        if matches!(child.try_wait(), Ok(None)) {
            force_kill_process_group(child.id());
            let _ = child.wait();
        }
    }
    let info = ensure_bot_computer(&key)?;
    launch_browser_in_bot_virtual(&key, url)?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if crate::browser_cdp::is_cdp_reachable(info.cdp_port) {
            return Ok(info);
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    bail!("Chrome was restarted on {} but did not answer within 6s", info.display)
}

/// Launch a browser (Chrome/Chromium/Firefox) strictly inside `bot_id`'s isolated virtual display
/// with its own persistent profile and CDP port.
pub fn launch_browser_in_bot_virtual(bot_id: &str, url: Option<&str>) -> anyhow::Result<String> {
    let info = ensure_bot_computer(bot_id)?;
    let _ = std::fs::create_dir_all(&info.chrome_profile);
    let audio = ensure_virtual_audio();

    for bin_name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
        if let Ok(bin) = tm_harness::sandbox::resolve_binary(bin_name) {
            let mut cmd = Command::new(bin);
            apply_virtual_env(&mut cmd, &info.display);
            spawn_in_own_pgrp(&mut cmd);
            if audio.active {
                cmd.env("PULSE_SINK", MEET_SINK_NAME)
                    .env("PULSE_SOURCE", MEET_MIC_SOURCE_NAME);
            }
            let mut args = vec![
                format!("--user-data-dir={}", info.chrome_profile.display()),
                "--ozone-platform=x11".into(),
                "--window-position=0,0".into(),
                format!("--window-size={DEFAULT_WIDTH},{DEFAULT_HEIGHT}"),
                "--start-maximized".into(),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                // Both open over the page and take the keyboard: "Restore pages?" after a crash, and
                // "Can't update Chrome", where Enter would press "Reinstall Chrome".
                "--hide-crash-restore-bubble".into(),
                "--disable-features=OutdatedBuildDetector".into(),
                "--disable-dev-shm-usage".into(),
                "--force-renderer-accessibility".into(),
                "--disable-background-timer-throttling".into(),
                "--disable-renderer-backgrounding".into(),
                format!("--remote-debugging-port={}", info.cdp_port),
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
            let child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed to launch `{bin_name}` inside virtual {}", info.display))?;
            register_bot_child(&info.bot_id, child);
            return Ok(match url {
                Some(u) => format!("opened {u} in virtual {bin_name} ({})", info.display),
                None => format!("launched virtual {bin_name} ({})", info.display),
            });
        }
    }
    if let Ok(bin) = tm_harness::sandbox::resolve_binary("firefox") {
        let ff_profile = info.chrome_profile.with_file_name("virtual-firefox");
        let _ = std::fs::create_dir_all(&ff_profile);
        let mut cmd = Command::new(bin);
        apply_virtual_env(&mut cmd, &info.display);
        spawn_in_own_pgrp(&mut cmd);
        cmd.args(["--no-remote", "--profile", &ff_profile.display().to_string()]);
        if let Some(u) = url {
            cmd.arg(u);
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch firefox inside virtual {}", info.display))?;
        register_bot_child(&info.bot_id, child);
        return Ok(match url {
            Some(u) => format!("opened {u} in virtual firefox ({})", info.display),
            None => format!("launched virtual firefox ({})", info.display),
        });
    }
    bail!("no browser installed (install google-chrome, chromium, or firefox)")
}

/// The bot whose computer shows `display`, else the one the current work targets.
fn bot_on_display(display: &str) -> String {
    let known = state().lock().unwrap().computers.values().find(|c| c.display == display).map(|c| c.bot_id.clone());
    known.unwrap_or_else(|| canonical_bot_id(current_target().bot_id().unwrap_or_default()))
}

/// Launch a browser on the bot computer that shows `display`.
pub fn launch_browser_in_virtual(display: &str, url: Option<&str>) -> anyhow::Result<String> {
    launch_browser_in_bot_virtual(&bot_on_display(display), url)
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
pub fn launch_virtual_chrome_login(bot_id: &str, url: Option<&str>) -> anyhow::Result<String> {
    let target = validate_login_url(url)?;
    let profile = virtual_chrome_profile_dir_for(bot_id);
    let _ = std::fs::create_dir_all(&profile);

    // If Virtual Chrome is currently running headless inside Xvfb, close it so the Host window
    // opens visibly on the user's screen instead of forwarding a hidden tab into Xvfb.
    if bot_computer_info(bot_id).is_some() {
        let pattern = format!("--user-data-dir={}", profile.display());
        if stop_matching("-TERM", &pattern) {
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
            "Opened Virtual Chrome (`{bin}`) on your screen for one-time sign-in ({target}). Your login stays saved in {}.",
            profile.display()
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
            &format!("--remote-debugging-port={port}"),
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

/// Launch any requested app strictly inside `bot_id`'s isolated virtual display, isolating
/// Electron user-data directories and D-Bus desktop apps per bot so they never forward to the
/// Host session or collide with another bot's profiles.
pub fn launch_app_in_bot_virtual_detailed(bot_id: &str, app: &str) -> anyhow::Result<VirtualAppLaunch> {
    let info = ensure_bot_computer(bot_id)?;
    launch_app_in_virtual_for_bot(&info.bot_id, &info.display, &info.apps_profile_root, app)
}

/// Launch any requested app strictly inside the isolated virtual display (`Xvfb :99`), isolating
/// Electron user-data directories and D-Bus desktop apps so they never forward to the Host session.
pub fn launch_app_in_virtual_detailed(display: &str, app: &str) -> anyhow::Result<VirtualAppLaunch> {
    launch_app_in_bot_virtual_detailed(&bot_on_display(display), app)
}

fn launch_app_in_virtual_for_bot(
    bot_id: &str,
    display: &str,
    apps_profile_root: &Path,
    app: &str,
) -> anyhow::Result<VirtualAppLaunch> {
    let trimmed = app.trim();
    let low = trimmed.to_ascii_lowercase();
    if matches!(low.as_str(), "chrome" | "google-chrome" | "chromium" | "browser") {
        let msg = launch_browser_in_bot_virtual(bot_id, None)?;
        return Ok(VirtualAppLaunch {
            message: msg,
            window_terms: vec!["Google Chrome".into(), "Chromium".into(), "Chrome".into()],
        });
    }
    if low == "firefox" {
        let msg = launch_browser_in_bot_virtual(bot_id, None)?;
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
        spawn_in_own_pgrp(&mut cmd);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = cmd.spawn().with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
        register_bot_child(bot_id, child);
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
        spawn_in_own_pgrp(&mut cmd);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = cmd.spawn().with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
        register_bot_child(bot_id, child);
        return Ok(VirtualAppLaunch {
            message: format!("launched `{display_label}` inside virtual desktop {display}"),
            window_terms: terms,
        });
    }

    let mut cmd = Command::new(&bin_path);
    apply_virtual_env(&mut cmd, display);
    spawn_in_own_pgrp(&mut cmd);

    // Electron / Chromium single-instance apps exit or focus the Host window unless given an
    // isolated X11 profile + `--ozone-platform=x11 --disable-gpu` (and T3CODE_HOME for t3code).
    if is_electron_single_instance(&bin_path.display().to_string(), &app_id, &wm_class) {
        let slug = app_slug(&base_name);
        let root = apps_profile_root.join(&slug);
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
    let child = cmd
        .spawn()
        .with_context(|| format!("failed to launch `{display_label}` inside virtual {display}"))?;
    register_bot_child(bot_id, child);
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
        let st = with_target_sync(ComputerTarget::Host, || {
            assert_eq!(current_mode(), DesktopMode::Host);
            assert_eq!(active_virtual_display(), None);
            status()
        });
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

    #[test]
    fn a_turn_picks_its_computer_in_order() {
        use DesktopMode::{Host, Virtual};
        let pick = resolve_turn_desktop_mode;
        assert_eq!(pick(None, "", "virtual", "check my mail"), Virtual);
        assert_eq!(pick(None, "", "host", "check my mail"), Host);
        assert_eq!(pick(None, "virtual", "host", "check my mail"), Virtual, "the bot's own setting wins over the default");
        assert_eq!(pick(None, "host", "virtual", "check my mail"), Host);
        assert_eq!(pick(None, "virtual", "virtual", "use my screen"), Host, "asking for it wins over both");
        assert_eq!(pick(Some("virtual"), "host", "host", "use my screen"), Virtual, "a routine that names one wins over all");
        assert_eq!(pick(Some("keep"), "host", "virtual", ""), Host, "a routine that names none leaves it to the bot");
    }

    #[test]
    fn only_a_clear_request_gets_the_persons_screen() {
        for yes in [
            "use my screen", "Open it on my screen please", "do this in my Chrome", "reply in my own browser", "use my real desktop",
            "What's on my screen?", "check gmail using my signed-in Chrome", "use my laptop", "do it on the real screen", "in my browser, open the PR",
            "Please do computer access my pc", "can you access my local pc?", "take control of my computer", "do you have access to my PC",
        ] {
            assert!(person_asks_for_host_screen(yes), "{yes}");
        }
        for no in [
            "save the file to my desktop", "my browser is slow, find out why", "don't use my screen", "Do this without using my chrome", "find a new screen for my laptop",
            "fix the bug in my browser extension", "what is the best computer for my mother", "never open it on my screen", "read the screen", "send my desktop wallpaper",
            "check my mail", "zip the folder on my desktop", "access my desktop folder", "my pc is slow", "don't access my pc", "find a monitor for my pc",
            "test it in the local browser",
        ] {
            assert!(!person_asks_for_host_screen(no), "{no}");
        }
    }

    #[test]
    fn the_person_can_send_a_bot_back_to_its_own_computer() {
        for yes in ["use your browser", "do that in your own Chrome", "use the virtual one", "stop using my screen", "don't touch my mouse", "get off my computer"] {
            assert!(person_asks_for_the_bots_computer(yes), "{yes}");
        }
        for no in ["just check that out its already logged in", "yes do it", "open the second tab", "after that paste your answer there"] {
            assert!(!person_asks_for_the_bots_computer(no), "{no}");
        }
    }

    #[test]
    fn two_bot_ids_never_share_a_profile() {
        assert_eq!(sanitize_bot_slug("t3-0c655d"), "t3-0c655d");
        assert_ne!(sanitize_bot_slug("a/b"), sanitize_bot_slug("a b"));
        assert_ne!(sanitize_bot_slug("Mail"), sanitize_bot_slug("mail"));
        assert!(!sanitize_bot_slug("../../x").contains('/') && !sanitize_bot_slug("..").contains('.'));
        assert!(virtual_chrome_profile_dir_for("default").ends_with(".taskmaster/virtual-chrome"), "the main bot keeps its sign-ins");
    }

    #[tokio::test]
    async fn a_computer_that_is_off_never_becomes_the_persons_screen() {
        let bot = ComputerTarget::virtual_for("never-started");
        with_target(bot.clone(), async {
            assert_eq!(active_virtual_display().as_deref(), Some(NO_DISPLAY));
            assert_eq!(virtual_cdp_port(), 0, "no other Chrome answers for it");
            assert_eq!(current_mode(), DesktopMode::Virtual);
            // On other threads and tasks too.
            assert_eq!(spawn_blocking(active_virtual_display).await.unwrap().as_deref(), Some(NO_DISPLAY));
            let task = tokio::spawn(in_current_target(async { scoped_target() }));
            assert_eq!(task.await.unwrap(), Some(ComputerTarget::virtual_for("never-started")));
        })
        .await;
        assert_eq!(with_target_sync(ComputerTarget::Host, active_virtual_display), None);
        assert_eq!(scoped_target(), None);
    }

    /// The pool is one per process, so everything about running computers is in this one test.
    #[test]
    fn bots_have_separate_computers_and_a_working_one_is_not_taken_away() {
        if !is_xvfb_installed() {
            eprintln!("skipped: Xvfb is not installed");
            return;
        }
        let (a, b) = (ensure_bot_computer("pool-a").unwrap(), ensure_bot_computer("pool-b").unwrap());
        assert!(a.display != b.display && a.cdp_port != b.cdp_port);
        assert!(a.chrome_profile != b.chrome_profile && a.apps_profile_root != b.apps_profile_root);
        assert_eq!(ensure_bot_computer("pool-a").unwrap().display, a.display, "the same one each time");
        let on = |bot: &str| ComputerTarget::virtual_for(bot);
        assert_eq!(with_target_sync(on("pool-a"), active_virtual_display), Some(a.display.clone()));
        assert_eq!(with_target_sync(on("pool-b"), active_virtual_display), Some(b.display.clone()));

        // What one bot saw is not what the other clicks by.
        with_target_sync(on("pool-a"), || crate::wayland_input::record_screen_dims(111, 222));
        assert_eq!(with_target_sync(on("pool-b"), crate::wayland_input::last_screen_dims), None);
        assert_eq!(with_target_sync(on("pool-a"), crate::wayland_input::last_screen_dims), Some((111, 222)));

        // A turn on `a` holds it: neither time nor other bots take it, though it was used first.
        let lease = ComputerLease::hold(&on("pool-a")).unwrap();
        ensure_bot_computer("pool-c").unwrap();
        ensure_bot_computer("pool-d").unwrap();
        assert!(bot_computer_info("pool-a").is_some(), "held");
        assert!(bot_computer_info("pool-b").is_none(), "used longest ago, so it made room");
        let others = [ComputerLease::hold(&on("pool-c")), ComputerLease::hold(&on("pool-d"))];
        let full = ensure_bot_computer("pool-e").unwrap_err().to_string();
        assert!(full.contains("in use"), "{full}");
        drop(others);
        let later = Instant::now() + Duration::from_secs(IDLE_SHUTDOWN_SECS + 1);
        assert_eq!(reap_idle_computers(later, Duration::from_secs(IDLE_SHUTDOWN_SECS)), 2);
        assert!(bot_computer_info("pool-a").is_some());
        drop(lease);
        assert_eq!(reap_idle_computers(later + Duration::from_secs(60), Duration::from_secs(IDLE_SHUTDOWN_SECS)), 1);
        assert!(!pid_ledger_path().exists());
        assert!(!Path::new(&format!("/tmp/.X{}-lock", &a.display[1..])).exists(), "nothing left behind");
        assert_eq!(with_target_sync(on("pool-a"), crate::wayland_input::last_screen_dims), None, "forgotten with the computer");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_browser_is_found_by_its_profile_and_stopped() {
        let mark = format!("--user-data-dir=/tmp/tm-none-{}", std::process::id());
        let mut child = Command::new("sh").args(["-c", "sleep 30; true", &mark]).spawn().unwrap();
        assert!(stop_matching("-TERM", &mark));
        assert!(!child.wait().unwrap().success());
        assert!(!stop_matching("-TERM", &mark));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_process_id_is_not_taken_for_a_bots() {
        let mut child = Command::new("sleep").arg("30").env("DISPLAY", ":150").spawn().unwrap();
        let settled = Instant::now() + Duration::from_secs(5);
        while !pid_belongs_to_display(child.id(), 150) && Instant::now() < settled {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(pid_belongs_to_display(child.id(), 150));
        assert!(!pid_belongs_to_display(child.id(), 151));
        assert!(!pid_belongs_to_display(child.id(), 15));
        let _ = child.kill();
        let _ = child.wait();
    }
}
