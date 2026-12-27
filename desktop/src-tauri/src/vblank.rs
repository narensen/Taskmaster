//! WebKit paces every page by `drmWaitVBlank`. NVIDIA's driver answers "not supported", and WebKit then
//! falls back to a fixed 60 Hz timer, whatever the screen can do. The app exports the same function, so
//! WebKit calls this one: it asks the driver first and only keeps time itself when the driver will not.

use std::ffi::{c_int, c_void};
use std::num::NonZeroU64;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use gtk::glib::translate::ToGlibPtr;

/// Thousandths of a hertz of the screen each window is on.
/// Main and orb are tracked separately so a secondary window on a slower monitor (e.g. 144 Hz)
/// can never overwrite the main window's faster refresh rate (e.g. 200 Hz).
static MAIN_RATE: AtomicU32 = AtomicU32::new(60_000);
static ORB_RATE: AtomicU32 = AtomicU32::new(0);
/// Whether each window is currently hidden/withdrawn.
static MAIN_HIDDEN: AtomicBool = AtomicBool::new(false);
static ORB_VISIBLE: AtomicBool = AtomicBool::new(false);
/// Guard disabling GdkFrameTimings refresh-interval backfill if the runtime ABI ever differs.
static TIMINGS_LAYOUT_OK: AtomicBool = AtomicBool::new(true);
/// Slow fallback cadence (2 Hz) while hidden so WebKit does not wake 60-240 times/sec.
const HIDDEN_RATE_MHZ: u32 = 2_000;

/// Mirror of GTK 3.24's ABI-frozen `struct _GdkFrameTimings` (`gdk/gdkframetimings.c`).
/// Every write is preceded by runtime verification against all five public C getters.
#[repr(C)]
struct GdkFrameTimingsLayout {
    ref_count: u32,
    _pad: u32,
    frame_counter: i64,
    cookie: u64,
    frame_time: i64,
    drawn_time: i64,
    request_time: i64,
    presentation_time: i64,
    refresh_interval: i64,
    predicted_presentation_time: i64,
}

pub fn set_rate_for(is_main: bool, millihertz: i32) {
    if (24_000..=1_000_000).contains(&millihertz) {
        let slot = if is_main { &MAIN_RATE } else { &ORB_RATE };
        slot.store(millihertz as u32, Ordering::Relaxed);
    }
}

pub fn set_visible_for(is_main: bool, visible: bool) {
    if is_main {
        MAIN_HIDDEN.store(!visible, Ordering::Relaxed);
    } else {
        ORB_VISIBLE.store(visible, Ordering::Relaxed);
    }
}

pub fn set_hidden(hidden: bool) {
    set_visible_for(true, !hidden);
}

/// Enable zero-copy hardware DMA-BUF presentation on NVIDIA Wayland unless the user overrode it.
/// Without this, WebKitGTK 2.52 falls back to Shared Memory (`wl_shm`) on NVIDIA and copies the
/// entire framebuffer through the CPU every frame. Pairing with `GDK_GL=always` keeps the Wayland
/// surface on EGL from frame 0 so GTK3 never mixes `wl_shm` commits with explicit syncobj state.
pub fn should_enable_nvidia_wayland_dmabuf(
    has_nvidia: bool,
    wayland_display: Option<&str>,
    gdk_backend: Option<&str>,
    disable_dmabuf: Option<&str>,
    force_dmabuf: Option<&str>,
) -> bool {
    if !has_nvidia {
        return false;
    }
    if wayland_display.is_none_or(|v| v.trim().is_empty()) {
        return false;
    }
    if gdk_backend.is_some_and(|b| b.split(',').next().is_some_and(|first| first.trim().eq_ignore_ascii_case("x11"))) {
        return false;
    }
    if disable_dmabuf.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
        return false;
    }
    force_dmabuf.is_none()
}

fn rate_to_interval_us(rate_mhz: u32, hidden: bool) -> Option<i64> {
    if hidden || rate_mhz <= 60_000 {
        return None;
    }
    Some(1_000_000_000i64 / i64::from(rate_mhz))
}

/// On Wayland with EGL (`GDK_GL=always` / `gdk_cairo_draw_from_gl`), GTK 3.24 commits via
/// `eglSwapBuffers` without attaching a `wl_surface.frame` callback, leaving
/// `GdkFrameTimings.refresh_interval == 0` so `GdkFrameClockIdle` caps presentation at 60 Hz
/// (16667 us). Backfilling the window's own monitor interval after paint unlocks native
/// high-refresh pacing (e.g. 120-240 Hz) independently per monitor.
/// Frequency x cardinality: 1 window x painted frames, O(1).
pub fn sync_frame_clock_interval_for(clock: &gtk::gdk::FrameClock, rate_mhz: u32, hidden: bool) {
    if !TIMINGS_LAYOUT_OK.load(Ordering::Relaxed) {
        return;
    }
    let Some(interval_us) = rate_to_interval_us(rate_mhz, hidden) else {
        return;
    };
    let Some(timings) = clock.current_timings() else {
        return;
    };
    if timings.refresh_interval().is_some() {
        return;
    }
    let fc = timings.frame_counter();
    let ft = timings.frame_time();
    if fc <= 0 || ft <= 0 {
        return;
    }
    let pt = timings.presentation_time().map_or(0, NonZeroU64::get) as i64;
    let ppt = timings.predicted_presentation_time().map_or(0, NonZeroU64::get) as i64;

    let raw_ptr: *mut gtk::gdk::ffi::GdkFrameTimings = timings.to_glib_none().0;
    let ptr = raw_ptr.cast::<GdkFrameTimingsLayout>();
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` is valid for the lifetime of `timings` (ref-counted GdkFrameTimings), and we
    // verify all five public getter fields match before writing `refresh_interval`.
    unsafe {
        let layout = &mut *ptr;
        if layout.frame_counter != fc
            || layout.frame_time != ft
            || layout.presentation_time != pt
            || layout.refresh_interval != 0
            || layout.predicted_presentation_time != ppt
        {
            TIMINGS_LAYOUT_OK.store(false, Ordering::Relaxed);
            return;
        }
        layout.refresh_interval = interval_us;
    }
    if timings.refresh_interval().map(NonZeroU64::get) != Some(interval_us as u64) {
        TIMINGS_LAYOUT_OK.store(false, Ordering::Relaxed);
    }
}

fn effective_vblank_rate(main_rate: u32, main_hidden: bool, orb_rate: u32, orb_visible: bool) -> u32 {
    let orb = if orb_visible && orb_rate > 0 { Some(orb_rate) } else { None };
    match (main_hidden, orb) {
        (false, Some(o)) => main_rate.max(o),
        (false, None) => main_rate,
        (true, Some(o)) => o,
        (true, None) => HIDDEN_RATE_MHZ,
    }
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
        let rate = effective_vblank_rate(
            MAIN_RATE.load(Ordering::Relaxed),
            MAIN_HIDDEN.load(Ordering::Relaxed),
            ORB_RATE.load(Ordering::Relaxed),
            ORB_VISIBLE.load(Ordering::Relaxed),
        );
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
    fn hidden_window_uses_slow_cadence_and_orb_cannot_clobber_main() {
        assert_eq!(super::effective_vblank_rate(200_000, false, 0, false), 200_000);
        assert_eq!(super::effective_vblank_rate(200_000, false, 144_420, true), 200_000);
        assert_eq!(super::effective_vblank_rate(144_420, false, 200_000, true), 200_000);
        assert_eq!(super::effective_vblank_rate(200_000, true, 144_420, true), 144_420);
        assert_eq!(super::effective_vblank_rate(200_000, true, 144_420, false), super::HIDDEN_RATE_MHZ);
    }

    #[test]
    fn set_rate_for_isolates_main_and_orb_and_ignores_invalid() {
        super::set_rate_for(true, 200_000);
        super::set_rate_for(false, 144_420);
        assert_eq!(super::MAIN_RATE.load(super::Ordering::Relaxed), 200_000);
        assert_eq!(super::ORB_RATE.load(super::Ordering::Relaxed), 144_420);
        super::set_rate_for(true, 0);
        super::set_rate_for(false, -1);
        assert_eq!(super::MAIN_RATE.load(super::Ordering::Relaxed), 200_000);
        assert_eq!(super::ORB_RATE.load(super::Ordering::Relaxed), 144_420);
    }

    #[test]
    fn rate_to_interval_us_only_backfills_above_60hz_when_visible() {
        assert_eq!(super::rate_to_interval_us(60_000, false), None);
        assert_eq!(super::rate_to_interval_us(144_000, false), Some(6_944));
        assert_eq!(super::rate_to_interval_us(200_000, false), Some(5_000));
        assert_eq!(super::rate_to_interval_us(200_000, true), None);
    }

    #[test]
    fn nvidia_wayland_dmabuf_respects_backend_and_user_overrides() {
        assert!(super::should_enable_nvidia_wayland_dmabuf(true, Some("wayland-0"), None, None, None));
        assert!(super::should_enable_nvidia_wayland_dmabuf(true, Some("wayland-0"), Some("wayland,x11"), None, None));
        assert!(!super::should_enable_nvidia_wayland_dmabuf(false, Some("wayland-0"), None, None, None));
        assert!(!super::should_enable_nvidia_wayland_dmabuf(true, None, None, None, None));
        assert!(!super::should_enable_nvidia_wayland_dmabuf(true, Some("wayland-0"), Some("x11"), None, None));
        assert!(!super::should_enable_nvidia_wayland_dmabuf(true, Some("wayland-0"), None, Some("1"), None));
        assert!(!super::should_enable_nvidia_wayland_dmabuf(true, Some("wayland-0"), None, None, Some("0")));
    }
}
