//! Native desktop sandbox border & dedicated Taskmaster Agent Cursor overlay.
//!
//! Renders 4 crisp 8px matte-black edge borders with a subtle inner hairline, a floating
//! Dynamic-Island-style top HUD capsule (`● Taskmaster Running | Stop` or
//! `● Human Needed · <reason> | Done`), and a dedicated monochrome `Taskmaster` Agent
//! Cursor offset +4px from the click hotspot `(x, y)`.
//!
//! There is NO full-screen window over the center of the display, so Wayland RemoteDesktop
//! clicks and human login/2FA inputs always hit underlying apps directly.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

const OVERLAY_SCRIPT: &str = r#"
import cairo, json, math, os, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk, GLib

BORDER = 8

def rounded_rect(cr, x, y, w, h, r):
    r = min(r, w / 2.0, h / 2.0)
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()


class EdgeBorder(Gtk.Window):
    def __init__(self, side, x, y, w, h):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.side = side
        self.w = w
        self.h = h
        self.mode = 'running'

        screen = self.get_screen()
        vis = screen.get_rgba_visual()
        if vis:
            self.set_visual(vis)
        self.set_app_paintable(True)
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.stick()
        self.set_default_size(w, h)
        self.resize(w, h)
        self.move(x, y)
        self.connect('draw', self.on_draw)
        self.show_all()
        self.move(x, y)

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.03, 0.03, 0.035, 0.96)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        # Crisp 1px inner hairline separating the black frame from the live desktop
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.96, 0.72, 0.24, 0.55)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16)
        cr.set_line_width(1.0)
        if self.side == 'top':
            cr.move_to(0, self.h - 0.5)
            cr.line_to(self.w, self.h - 0.5)
        elif self.side == 'bottom':
            cr.move_to(0, 0.5)
            cr.line_to(self.w, 0.5)
        elif self.side == 'left':
            cr.move_to(self.w - 0.5, 0)
            cr.line_to(self.w - 0.5, self.h)
        elif self.side == 'right':
            cr.move_to(0.5, 0)
            cr.line_to(0.5, self.h)
        cr.stroke()
        return False


class TopPill(Gtk.Window):
    def __init__(self, sw):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.mode = 'running'
        self.reason = ''
        self.pulse = 0.0
        self.btn_hover = False
        self.pad = 10
        self.pw = 254
        self.ph = 36
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        self.btn_rect = (0, 0, 58, 24)

        screen = self.get_screen()
        vis = screen.get_rgba_visual()
        if vis:
            self.set_visual(vis)
        self.set_app_paintable(True)
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.stick()
        self.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.LEAVE_NOTIFY_MASK
        )
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.relayout()
        self.show_all()

    def relayout(self):
        if self.mode == 'running':
            self.pw = 248
        else:
            short = (self.reason or 'Action required')[:38]
            self.pw = min(520, max(300, 200 + len(short) * 7))
        self.ph = 36
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        btn_w = 58
        btn_h = 24
        self.btn_rect = (
            self.pad + self.pw - btn_w - 7,
            self.pad + int((self.ph - btn_h) / 2),
            btn_w,
            btn_h,
        )
        px = int((self.sw - self.win_w) / 2)
        py = BORDER + 4 - self.pad
        self.set_default_size(self.win_w, self.win_h)
        self.resize(self.win_w, self.win_h)
        self.move(px, max(0, py))
        self.queue_draw()

    def in_btn(self, x, y):
        bx, by, bw, bh = self.btn_rect
        return bx <= x <= bx + bw and by <= y <= by + bh

    def on_motion(self, _, ev):
        h = self.in_btn(ev.x, ev.y)
        if h != self.btn_hover:
            self.btn_hover = h
            self.queue_draw()
        return False

    def on_leave(self, *_):
        if self.btn_hover:
            self.btn_hover = False
            self.queue_draw()
        return False

    def on_click(self, _, ev):
        if ev.button == 1 and self.in_btn(ev.x, ev.y):
            action = 'done' if self.mode == 'needs_human' else 'stop'
            sys.stdout.write(json.dumps({'event': action}) + '\n')
            sys.stdout.flush()
            return True
        return False

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        ox, oy, pw, ph = self.pad, self.pad, self.pw, self.ph
        r = ph / 2.0

        # Soft layered shadow under the floating capsule
        for spread, alpha in [(5, 0.14), (3, 0.22), (1.5, 0.30)]:
            rounded_rect(cr, ox - spread * 0.4, oy + spread * 0.55, pw + spread * 0.8, ph + spread * 0.4, r + spread * 0.4)
            cr.set_source_rgba(0.0, 0.0, 0.0, alpha)
            cr.fill()

        # Capsule body (deep obsidian matte)
        rounded_rect(cr, ox, oy, pw, ph, r)
        cr.set_source_rgba(0.04, 0.04, 0.045, 0.96)
        cr.fill_preserve()
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.96, 0.72, 0.24, 0.55)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.18)
        cr.set_line_width(1.0)
        cr.stroke()

        # Breathing status dot + subtle halo
        wave = 0.5 + 0.5 * math.sin(self.pulse)
        dot_x = ox + 17.5
        dot_y = oy + ph / 2.0
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.96, 0.72, 0.24, 0.18 + 0.16 * wave)
            cr.arc(dot_x, dot_y, 7.0, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(0.98, 0.76, 0.28, 0.82 + 0.18 * wave)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 + 0.12 * wave)
            cr.arc(dot_x, dot_y, 7.0, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.65 + 0.35 * wave)
        cr.arc(dot_x, dot_y, 3.6, 0, 2.0 * math.pi)
        cr.fill()

        # Crisp status label
        cr.select_font_face('Inter', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(12.0)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.98, 0.98, 0.98, 0.98)
            cr.move_to(ox + 30, dot_y + 4.0)
            cr.show_text('Human Needed')
            ext = cr.text_extents('Human Needed')
            if self.reason:
                cr.select_font_face('Inter', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_NORMAL)
                cr.set_font_size(11.5)
                cr.set_source_rgba(0.72, 0.72, 0.76, 0.92)
                cr.move_to(ox + 30 + ext.x_advance + 7, dot_y + 4.0)
                cr.show_text(f'· {self.reason[:36]}')
        else:
            cr.set_source_rgba(0.96, 0.96, 0.97, 0.96)
            cr.move_to(ox + 30, dot_y + 4.0)
            cr.show_text('Taskmaster Running')

        # Subtle vertical divider before action button
        bx, by, bw, bh = self.btn_rect
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
        cr.set_line_width(1.0)
        cr.move_to(bx - 8.5, oy + 9)
        cr.line_to(bx - 8.5, oy + ph - 9)
        cr.stroke()

        # Single pill action button: Stop (running) or Done (needs_human)
        rounded_rect(cr, bx, by, bw, bh, bh / 2.0)
        if self.mode == 'needs_human':
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0 if self.btn_hover else 0.90)
            cr.fill()
            cr.set_source_rgba(0.04, 0.04, 0.05, 1.0)
            btn_text = 'Done'
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 if self.btn_hover else 0.11)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.28 if self.btn_hover else 0.18)
            cr.set_line_width(1.0)
            cr.stroke()
            cr.set_source_rgba(0.96, 0.96, 0.97, 0.98)
            btn_text = 'Stop'

        cr.select_font_face('Inter', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(11.0)
        ext = cr.text_extents(btn_text)
        cr.move_to(bx + (bw - ext.width) / 2.0 - ext.x_bearing, by + (bh - ext.height) / 2.0 - ext.y_bearing)
        cr.show_text(btn_text)
        return False


class AgentCursor(Gtk.Window):
    """Sleek dedicated Taskmaster cursor window, offset +4px from the click hotspot (x,y)
    so it NEVER blocks Wayland RemoteDesktop clicks at (x,y)."""
    def __init__(self, sw, sh):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.sh = sh
        self.cur_x = sw / 2.0
        self.cur_y = sh / 2.0
        self.target_x = self.cur_x
        self.target_y = self.cur_y
        self.click_ts = 0.0
        self.active = False

        screen = self.get_screen()
        vis = screen.get_rgba_visual()
        if vis:
            self.set_visual(vis)
        self.set_app_paintable(True)
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.stick()
        self.set_default_size(114, 42)
        self.resize(114, 42)
        self.connect('draw', self.on_draw)
        self.connect('realize', self.on_realize)

    def on_realize(self, *_):
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region(), 0, 0)

    def move_to(self, x, y, clicked=False):
        self.target_x = float(x)
        self.target_y = float(y)
        if not self.active:
            self.cur_x = self.target_x
            self.cur_y = self.target_y
            self.active = True
            self.show_all()
        if clicked:
            self.click_ts = time.time()
        self.place()

    def step_glide(self):
        if not self.active:
            return
        dx = self.target_x - self.cur_x
        dy = self.target_y - self.cur_y
        if abs(dx) > 0.8 or abs(dy) > 0.8:
            self.cur_x += dx * 0.42
            self.cur_y += dy * 0.42
            self.place()
        if (time.time() - self.click_ts) < 0.65:
            self.queue_draw()

    def place(self):
        wx = max(0, min(self.sw - 114, int(self.cur_x) + 4))
        wy = max(0, min(self.sh - 42, int(self.cur_y) + 4))
        self.move(wx, wy)
        self.queue_draw()

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        # Dual-ring click pulse near tip
        now = time.time()
        if (now - self.click_ts) < 0.55:
            prog = (now - self.click_ts) / 0.55
            ease = 1.0 - (1.0 - prog) ** 2
            cr.set_source_rgba(1.0, 1.0, 1.0, (1.0 - prog) * 0.92)
            cr.set_line_width(1.8)
            cr.arc(4, 4, 3.0 + ease * 13.0, 0, 2.0 * math.pi)
            cr.stroke()

        # Subtle drop shadow under pointer
        cr.save()
        cr.translate(1.2, 1.8)
        cr.new_sub_path()
        cr.move_to(2, 2)
        cr.line_to(2, 20.5)
        cr.line_to(7.0, 16.0)
        cr.line_to(10.6, 23.2)
        cr.line_to(13.2, 21.8)
        cr.line_to(9.6, 14.8)
        cr.line_to(15.8, 14.8)
        cr.close_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35)
        cr.fill()
        cr.restore()

        # Sleek vector pointer
        cr.new_sub_path()
        cr.move_to(2, 2)
        cr.line_to(2, 20.5)
        cr.line_to(7.0, 16.0)
        cr.line_to(10.6, 23.2)
        cr.line_to(13.2, 21.8)
        cr.line_to(9.6, 14.8)
        cr.line_to(15.8, 14.8)
        cr.close_path()
        cr.set_source_rgba(0.04, 0.04, 0.05, 0.98)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.98)
        cr.set_line_width(1.5)
        cr.stroke()

        # Refined pill badge beside cursor
        bx, by, bw, bh = 18, 16, 78, 19
        rounded_rect(cr, bx, by, bw, bh, bh / 2.0)
        cr.set_source_rgba(0.04, 0.04, 0.05, 0.94)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.28)
        cr.set_line_width(1.0)
        cr.stroke()

        cr.select_font_face('Inter', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(9.5)
        cr.set_source_rgba(0.96, 0.96, 0.97, 0.98)
        ext = cr.text_extents('Taskmaster')
        cr.move_to(bx + (bw - ext.width) / 2.0 - ext.x_bearing, by + (bh - ext.height) / 2.0 - ext.y_bearing)
        cr.show_text('Taskmaster')
        return False


screen = Gdk.Screen.get_default()
sw = screen.get_width()
sh = screen.get_height()

edges = [
    EdgeBorder('top', 0, 0, sw, BORDER),
    EdgeBorder('bottom', 0, sh - BORDER, sw, BORDER),
    EdgeBorder('left', 0, BORDER, BORDER, sh - 2 * BORDER),
    EdgeBorder('right', sw - BORDER, BORDER, BORDER, sh - 2 * BORDER),
]
pill = TopPill(sw)
cursor_win = AgentCursor(sw, sh)

def on_tick():
    pill.pulse = (pill.pulse + 0.11) % (2.0 * math.pi)
    pill.queue_draw()
    cursor_win.step_glide()
    return True

GLib.timeout_add(30, on_tick)

def apply_cmd(msg):
    cmd = msg.get('cmd')
    if cmd == 'close':
        Gtk.main_quit()
        return False
    if cmd == 'state':
        mode = msg.get('mode', 'running')
        pill.mode = mode
        pill.reason = msg.get('reason', '') or ''
        pill.relayout()
        for e in edges:
            e.mode = mode
            e.queue_draw()
    elif cmd == 'cursor':
        x = msg.get('x')
        y = msg.get('y')
        if x is not None and y is not None:
            cursor_win.move_to(x, y, bool(msg.get('click')))
    return False

def reader():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
            GLib.idle_add(apply_cmd, msg)
        except Exception:
            pass
    GLib.idle_add(Gtk.main_quit)

threading.Thread(target=reader, daemon=True).start()
Gtk.main()
"#;

struct OverlayHandle {
    child: Child,
    stdin: ChildStdin,
}

static OVERLAY: OnceLock<Mutex<Option<OverlayHandle>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<OverlayHandle>> {
    OVERLAY.get_or_init(|| Mutex::new(None))
}

fn has_display() -> bool {
    std::env::var("DISPLAY").ok().is_some_and(|v| !v.trim().is_empty())
        || std::env::var("WAYLAND_DISPLAY").ok().is_some_and(|v| !v.trim().is_empty())
}

/// Start the native laptop edge-border & Agent Cursor overlay for a Computer session.
/// `on_event` receives `"stop"` or `"done"` when the user clicks the top pill button.
pub fn start<F>(on_event: F)
where
    F: Fn(&str) + Send + Sync + 'static,
{
    if !has_display() {
        return;
    }
    stop();
    let mut cmd = Command::new("python3");
    cmd.env("GDK_BACKEND", "x11")
        .args(["-u", "-c", OVERLAY_SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        return;
    };
    let stdout = child.stdout.take();
    *slot().lock().unwrap() = Some(OverlayHandle { child, stdin });

    if let Some(stdout) = stdout {
        let cb = Arc::new(on_event);
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(val) = serde_json::from_str::<Value>(&line)
                    && let Some(ev) = val.get("event").and_then(Value::as_str)
                {
                    cb(ev);
                }
            }
        });
    }
}

fn send_json(val: Value) {
    let mut guard = slot().lock().unwrap();
    if let Some(handle) = guard.as_mut() {
        let payload = format!("{val}\n");
        if handle.stdin.write_all(payload.as_bytes()).is_err() || handle.stdin.flush().is_err() {
            let _ = handle.child.kill();
            *guard = None;
        }
    }
}

pub fn set_state(mode: &str, reason: &str) {
    send_json(json!({ "cmd": "state", "mode": mode, "reason": reason }));
}

pub fn show_cursor(x: i64, y: i64, click: bool) {
    send_json(json!({ "cmd": "cursor", "x": x, "y": y, "click": click }));
}

pub fn stop() {
    let mut guard = slot().lock().unwrap();
    if let Some(mut handle) = guard.take() {
        let _ = handle.stdin.write_all(b"{\"cmd\":\"close\"}\n");
        let _ = handle.stdin.flush();
        let _ = handle.child.kill();
        let _ = handle.child.wait();
    }
}
