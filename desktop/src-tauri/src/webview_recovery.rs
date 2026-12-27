//! WebView crash-recovery policy and bounded drawing-mode log.
//!
//! After a first web-process crash, reload on the graphics card again so a transient hiccup
//! does not trap the app in slow CPU rendering for the rest of the session. Switch to CPU
//! drawing only after repeated crashes in a short window, return to the graphics card after
//! a stable period (or on next launch), and never loop on rapid consecutive crashes.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Rolling window in which repeated crashes trigger CPU fallback.
pub const CRASH_WINDOW: Duration = Duration::from_secs(10 * 60);
/// Number of crashes within `CRASH_WINDOW` that switches to CPU drawing.
pub const CPU_FALLBACK_THRESHOLD: usize = 2;
/// Minimum gap between reloads when already in CPU mode, preventing crash loops.
pub const MIN_CPU_RELOAD_GAP: Duration = Duration::from_secs(5);
/// Maximum reloads allowed within `CRASH_WINDOW` before stopping to avoid looping.
pub const MAX_CRASHES_IN_WINDOW: usize = 4;
/// Stable duration in CPU mode with no crashes before returning to the graphics card.
pub const STABLE_GPU_RETURN: Duration = Duration::from_secs(30 * 60);
/// Size cap for `webview.log` (64 KiB).
pub const MAX_WEBVIEW_LOG_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawingMode {
    Gpu,
    Cpu,
}

impl DrawingMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }

    pub const fn is_slow(self) -> bool {
        matches!(self, Self::Cpu)
    }

    pub const fn cpu_env_value(self) -> &'static str {
        match self {
            Self::Gpu => "0",
            Self::Cpu => "1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    Reload(DrawingMode),
    Stop,
}

impl RecoveryAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reload(_) => "reload",
            Self::Stop => "stop",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WebviewRecovery {
    mode: DrawingMode,
    crashes: VecDeque<Instant>,
    last_crash: Option<Instant>,
    cpu_since: Option<Instant>,
    stopped: bool,
    window: Duration,
    cpu_threshold: usize,
    min_cpu_reload_gap: Duration,
    max_crashes: usize,
    stable_return: Duration,
}

impl Default for WebviewRecovery {
    fn default() -> Self {
        Self::new(
            CRASH_WINDOW,
            CPU_FALLBACK_THRESHOLD,
            MIN_CPU_RELOAD_GAP,
            MAX_CRASHES_IN_WINDOW,
            STABLE_GPU_RETURN,
        )
    }
}

impl WebviewRecovery {
    pub fn new(
        window: Duration,
        cpu_threshold: usize,
        min_cpu_reload_gap: Duration,
        max_crashes: usize,
        stable_return: Duration,
    ) -> Self {
        Self {
            mode: DrawingMode::Gpu,
            crashes: VecDeque::new(),
            last_crash: None,
            cpu_since: None,
            stopped: false,
            window,
            cpu_threshold: cpu_threshold.max(1),
            min_cpu_reload_gap,
            max_crashes: max_crashes.max(cpu_threshold.max(1)),
            stable_return,
        }
    }

    pub fn from_initial_env(cpu_env_enabled: bool) -> Self {
        let mut s = Self::default();
        if cpu_env_enabled {
            s.mode = DrawingMode::Cpu;
            s.cpu_since = Some(Instant::now());
        }
        s
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&oldest) = self.crashes.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.crashes.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn mode(&self) -> DrawingMode {
        self.mode
    }

    #[cfg(test)]
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub fn crashes_in_window(&mut self, now: Instant) -> usize {
        self.prune(now);
        self.crashes.len()
    }

    /// Record a web-process crash at `now` and return what the shell should do next.
    pub fn on_crash(&mut self, now: Instant) -> RecoveryAction {
        self.prune(now);
        let prev_mode = self.mode;
        let prev_crash = self.last_crash;
        self.crashes.push_back(now);
        self.last_crash = Some(now);
        let count = self.crashes.len();

        if count > self.max_crashes {
            self.mode = DrawingMode::Cpu;
            if self.cpu_since.is_none() {
                self.cpu_since = Some(now);
            }
            self.stopped = true;
            return RecoveryAction::Stop;
        }

        if count >= self.cpu_threshold {
            self.mode = DrawingMode::Cpu;
            if self.cpu_since.is_none() {
                self.cpu_since = Some(now);
            }
            // Allow an immediate reload when transitioning from GPU -> CPU (e.g. NVIDIA EGL crash),
            // but stop if we were already on CPU and crashed again within `min_cpu_reload_gap`.
            if prev_mode == DrawingMode::Cpu
                && prev_crash.is_some_and(|t| now.saturating_duration_since(t) < self.min_cpu_reload_gap)
            {
                self.stopped = true;
                return RecoveryAction::Stop;
            }
            self.stopped = false;
            return RecoveryAction::Reload(DrawingMode::Cpu);
        }

        self.mode = DrawingMode::Gpu;
        self.cpu_since = None;
        self.stopped = false;
        RecoveryAction::Reload(DrawingMode::Gpu)
    }

    /// If automatic reloads stopped after repeated crashes, allow one reload when the person
    /// explicitly opens the window again (tray click or second launch) without resetting the
    /// crash count so a subsequent crash still stops instead of looping.
    pub fn try_recover_on_reopen(&mut self, now: Instant) -> Option<DrawingMode> {
        if !self.stopped {
            return None;
        }
        self.stopped = false;
        self.prune(now);
        Some(self.mode)
    }

    /// Return to the graphics card once CPU mode has stayed crash-free for `stable_return`.
    /// Returns `true` when the mode changed from `Cpu` back to `Gpu`.
    pub fn maybe_return_to_gpu(&mut self, now: Instant) -> bool {
        if self.mode != DrawingMode::Cpu {
            return false;
        }
        let anchor = self.last_crash.or(self.cpu_since);
        if anchor.is_some_and(|t| now.saturating_duration_since(t) >= self.stable_return) {
            self.mode = DrawingMode::Gpu;
            self.cpu_since = None;
            self.prune(now);
            return true;
        }
        false
    }

    /// Reset to the graphics card (for example when the person clicks "Restart the window").
    pub fn reset_to_gpu(&mut self) {
        self.mode = DrawingMode::Gpu;
        self.crashes.clear();
        self.last_crash = None;
        self.cpu_since = None;
        self.stopped = false;
    }
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Format a crash log line with no page content or user data.
pub fn format_crash_log(
    unix_secs: u64,
    reason: &str,
    mode: DrawingMode,
    action: RecoveryAction,
    crashes_in_window: usize,
) -> String {
    let clean_reason = sanitize_token(reason);
    format!(
        "{unix_secs} event=crash reason={clean_reason} mode={} action={} crashes_in_window={crashes_in_window}",
        mode.as_str(),
        action.as_str(),
    )
}

/// Format a mode-change or restart log line with no page content or user data.
pub fn format_mode_log(unix_secs: u64, event: &str, mode: DrawingMode, reason: &str) -> String {
    format!(
        "{unix_secs} event={} mode={} reason={}",
        sanitize_token(event),
        mode.as_str(),
        sanitize_token(reason),
    )
}

fn sanitize_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('_');
        }
    }
    if out.is_empty() {
        "unknown".into()
    } else {
        out
    }
}

/// Append one line to `path`, keeping the file at or below `max_bytes`.
pub fn append_log_line(path: &Path, line: &str, max_bytes: usize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let entry = format!("{}\n", line.trim_end_matches(['\r', '\n']));
    let cap = max_bytes.max(entry.len());
    let mut existing = std::fs::read(path).unwrap_or_default();
    existing.extend_from_slice(entry.as_bytes());
    if existing.len() > cap {
        let drop_at = existing.len() - cap;
        let cut = existing[drop_at..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|offset| drop_at + offset + 1)
            .unwrap_or(drop_at);
        let tail = if cut < existing.len() {
            existing[cut..].to_vec()
        } else {
            entry.into_bytes()
        };
        existing = tail;
    }
    let tmp = path.with_extension("log.tmp");
    std::fs::write(&tmp, &existing)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_log(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-webview-recovery-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("webview.log")
    }

    #[test]
    fn first_crash_reloads_on_gpu_second_in_window_switches_to_cpu() {
        let t0 = Instant::now();
        let mut rec = WebviewRecovery::default();
        assert_eq!(rec.mode(), DrawingMode::Gpu);

        // First crash stays on GPU.
        assert_eq!(rec.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        assert_eq!(rec.mode(), DrawingMode::Gpu);

        // Second crash 1s later (e.g. NVIDIA EGL crash) switches to CPU and reloads immediately.
        assert_eq!(
            rec.on_crash(t0 + Duration::from_secs(1)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        assert_eq!(rec.mode(), DrawingMode::Cpu);
    }

    #[test]
    fn never_loops_when_already_on_cpu_or_over_budget() {
        let t0 = Instant::now();
        let mut rec = WebviewRecovery::default();

        assert_eq!(rec.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        assert_eq!(
            rec.on_crash(t0 + Duration::from_secs(1)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        // Immediate crash while already on CPU stops reloading instead of looping.
        assert_eq!(rec.on_crash(t0 + Duration::from_secs(2)), RecoveryAction::Stop);

        // Crashes spaced apart still hit the hard window cap and stop.
        let mut rec2 = WebviewRecovery::default();
        assert_eq!(rec2.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        assert_eq!(
            rec2.on_crash(t0 + Duration::from_secs(10)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        assert_eq!(
            rec2.on_crash(t0 + Duration::from_secs(20)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        assert_eq!(
            rec2.on_crash(t0 + Duration::from_secs(30)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        assert_eq!(rec2.on_crash(t0 + Duration::from_secs(40)), RecoveryAction::Stop);
    }

    #[test]
    fn crashes_outside_window_expire_and_stay_on_gpu() {
        let t0 = Instant::now();
        let mut rec = WebviewRecovery::default();

        assert_eq!(rec.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        // Over 10 minutes later, the first crash has expired, so this is again a first crash on GPU.
        assert_eq!(
            rec.on_crash(t0 + CRASH_WINDOW + Duration::from_secs(1)),
            RecoveryAction::Reload(DrawingMode::Gpu)
        );
        assert_eq!(rec.mode(), DrawingMode::Gpu);
    }

    #[test]
    fn returns_to_gpu_after_stable_period_or_manual_reset() {
        let t0 = Instant::now();
        let mut rec = WebviewRecovery::default();

        assert_eq!(rec.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        assert_eq!(
            rec.on_crash(t0 + Duration::from_secs(1)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        assert_eq!(rec.mode(), DrawingMode::Cpu);

        // Not yet stable.
        assert!(!rec.maybe_return_to_gpu(t0 + Duration::from_secs(60)));
        assert_eq!(rec.mode(), DrawingMode::Cpu);

        // After stable period, returns to GPU.
        assert!(rec.maybe_return_to_gpu(t0 + Duration::from_secs(1) + STABLE_GPU_RETURN));
        assert_eq!(rec.mode(), DrawingMode::Gpu);
        assert!(!rec.maybe_return_to_gpu(t0 + Duration::from_secs(1) + STABLE_GPU_RETURN));

        // Manual reset also restores GPU and clears crash budget.
        assert_eq!(
            rec.on_crash(t0 + STABLE_GPU_RETURN + Duration::from_secs(2)),
            RecoveryAction::Reload(DrawingMode::Gpu)
        );
        assert_eq!(
            rec.on_crash(t0 + STABLE_GPU_RETURN + Duration::from_secs(3)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        rec.reset_to_gpu();
        assert_eq!(rec.mode(), DrawingMode::Gpu);
        assert_eq!(
            rec.crashes_in_window(t0 + STABLE_GPU_RETURN + Duration::from_secs(4)),
            0
        );
    }

    #[test]
    fn bounded_log_respects_size_limit_and_contains_no_page_content() {
        let log = temp_log("bounded");
        for i in 0..40 {
            let line = format_crash_log(1_700_000_000 + i, "Crashed", DrawingMode::Gpu, RecoveryAction::Reload(DrawingMode::Gpu), 1);
            append_log_line(&log, &line, 512).unwrap();
        }
        let body = std::fs::read_to_string(&log).unwrap();
        assert!(body.len() <= 512, "log exceeded size cap: {} bytes", body.len());
        assert!(body.contains("event=crash"));
        assert!(body.contains("mode=gpu"));
        assert!(body.ends_with('\n'));
        // Oldest lines were trimmed while newest survived.
        assert!(body.contains("1700000039"));
        assert!(!body.contains("1700000000"));

        let _ = std::fs::remove_dir_all(log.parent().unwrap());
    }

    #[test]
    fn reopen_after_stop_tries_once_without_resetting_crash_count() {
        let t0 = Instant::now();
        let mut rec = WebviewRecovery::default();

        assert_eq!(rec.on_crash(t0), RecoveryAction::Reload(DrawingMode::Gpu));
        assert_eq!(
            rec.on_crash(t0 + Duration::from_secs(1)),
            RecoveryAction::Reload(DrawingMode::Cpu)
        );
        // Rapid third crash stops automatic reloads.
        assert_eq!(rec.on_crash(t0 + Duration::from_secs(2)), RecoveryAction::Stop);
        assert!(rec.is_stopped());
        assert_eq!(rec.crashes_in_window(t0 + Duration::from_secs(2)), 3);

        // Reopening the window allows one retry, preserving the crash count and CPU mode.
        assert_eq!(
            rec.try_recover_on_reopen(t0 + Duration::from_secs(3)),
            Some(DrawingMode::Cpu)
        );
        assert!(!rec.is_stopped());
        assert_eq!(rec.crashes_in_window(t0 + Duration::from_secs(3)), 3);

        // Calling reopen again while not stopped is a no-op.
        assert_eq!(rec.try_recover_on_reopen(t0 + Duration::from_secs(4)), None);

        // If that retry immediately crashes again, crash count was NOT reset so it stops again.
        assert_eq!(rec.on_crash(t0 + Duration::from_secs(4)), RecoveryAction::Stop);
        assert!(rec.is_stopped());
        assert_eq!(rec.crashes_in_window(t0 + Duration::from_secs(4)), 4);
    }
}
