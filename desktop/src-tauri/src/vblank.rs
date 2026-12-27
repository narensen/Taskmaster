//! WebKit paces every page by `drmWaitVBlank`. NVIDIA's driver answers "not supported", and WebKit then
//! falls back to a fixed 60 Hz timer, whatever the screen can do. The app exports the same function, so
//! WebKit calls this one: it asks the driver first and only keeps time itself when the driver will not.

use std::ffi::{c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Thousandths of a hertz of the screen the window is on.
static RATE: AtomicU32 = AtomicU32::new(60_000);
/// Whether the main window is currently hidden in the background.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Slow fallback cadence (2 Hz) while hidden so WebKit does not wake 60-240 times/sec.
const HIDDEN_RATE_MHZ: u32 = 2_000;

pub fn set_rate(millihertz: i32) {
    if (24_000..=1_000_000).contains(&millihertz) {
        RATE.store(millihertz as u32, Ordering::Relaxed);
    }
}

pub fn set_hidden(hidden: bool) {
    HIDDEN.store(hidden, Ordering::Relaxed);
}

fn effective_rate(rate_mhz: u32, hidden: bool) -> u32 {
    if hidden { HIDDEN_RATE_MHZ } else { rate_mhz }
}

fn next_tick(now_ns: i64, millihertz: u32) -> i64 {
    let period = 1_000_000_000_000 / i64::from(millihertz.max(1));
    (now_ns / period + 1) * period
}

type Wait = unsafe extern "C" fn(c_int, *mut c_void) -> c_int;

/// # Safety
/// Called by WebKit with libdrm's own arguments, which are only passed on.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drmWaitVBlank(fd: c_int, request: *mut c_void) -> c_int {
    static REAL: OnceLock<Option<Wait>> = OnceLock::new();
    let real = REAL.get_or_init(|| {
        // SAFETY: a lookup by name; the signature is libdrm's.
        let found = unsafe { libc::dlsym(libc::RTLD_NEXT, c"drmWaitVBlank".as_ptr()) };
        (!found.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, Wait>(found) })
    });
    // SAFETY: the caller's arguments, unchanged.
    if real.is_some_and(|wait| unsafe { wait(fd, request) } == 0) {
        return 0;
    }
    // SAFETY: plain clock calls on a local timespec.
    unsafe {
        let mut at: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut at);
        let rate = effective_rate(RATE.load(Ordering::Relaxed), HIDDEN.load(Ordering::Relaxed));
        let tick = next_tick(at.tv_sec * 1_000_000_000 + at.tv_nsec, rate);
        at.tv_sec = tick / 1_000_000_000;
        at.tv_nsec = tick % 1_000_000_000;
        while libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &at, std::ptr::null_mut()) == libc::EINTR {}
    }
    0
}

/// Keeps the exported function in the program: nothing in Rust calls it.
#[used]
static KEEP: Wait = drmWaitVBlank;

#[cfg(test)]
mod tests {
    #[test]
    fn a_tick_is_the_next_whole_period() {
        assert_eq!(super::next_tick(0, 200_000), 5_000_000);
        assert_eq!(super::next_tick(5_000_000, 200_000), 10_000_000);
        assert_eq!(super::next_tick(12_345_678, 200_000), 15_000_000);
    }

    #[test]
    fn hidden_window_uses_slow_cadence() {
        assert_eq!(super::effective_rate(144_000, false), 144_000);
        assert_eq!(super::effective_rate(144_000, true), super::HIDDEN_RATE_MHZ);
    }

    #[test]
    fn set_rate_tracks_monitor_changes_and_ignores_invalid() {
        super::set_rate(144_000);
        assert_eq!(super::RATE.load(super::Ordering::Relaxed), 144_000);
        super::set_rate(200_000);
        assert_eq!(super::RATE.load(super::Ordering::Relaxed), 200_000);
        super::set_rate(0);
        assert_eq!(super::RATE.load(super::Ordering::Relaxed), 200_000);
    }
}
