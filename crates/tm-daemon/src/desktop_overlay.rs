//! Native desktop sandbox border & dedicated Taskmaster Agent Cursor overlay.
//!
//! Uses 4 thin edge-border windows (top, bottom, left, right) + a top-center HUD pill
//! (`● Taskmaster Running [Stop]` / `● Human Needed [Done]`) + a small floating
//! Taskmaster Agent Cursor window offset 3px from the click hotspot `(x, y)`.
//!
//! Crucially, there is NO full-screen window covering the middle of the display, so
//! Wayland RemoteDesktop clicks and human login/2FA input ALWAYS hit the underlying
//! apps directly with zero interception.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

const OVERLAY_SCRIPT: &str = r#"
import cairo, json, math, os, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk, GLib

BORDER = 12

def make_edge_window(x, y, w, h):
    win = Gtk.Window(type=Gtk.WindowType.POPUP)
    screen = win.get_screen()
    vis = screen.get_rgba_visual()
    if vis:
        win.set_visual(vis)
    win.set_app_paintable(True)
    win.set_decorated(False)
    win.set_keep_above(True)
    win.set_skip_taskbar_hint(True)
    win.set_skip_pager_hint(True)
    win.set_accept_focus(False)
    win.stick()
    win.set_default_size(w, h)
    win.resize(w, h)
    win.move(x, y)

    def on_draw(_, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.98)
        cr.paint()
        return False

    win.connect('draw', on_draw)
    win.show_all()
    win.move(x, y)
    return win


class TopPill(Gtk.Window):
    def __init__(self, sw):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.mode = 'running'
        self.reason = ''
        self.pulse = 0.0
        self.btn_hover = False
        self.pw = 290
        self.ph = 38
        self.btn_rect = (0, 0, 68, 24)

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
        self.pw = 290 if self.mode == 'running' else min(540, max(340, 230 + len(self.reason) * 7))
        self.ph = 38
        px = int((self.sw - self.pw) / 2)
        self.btn_rect = (self.pw - 78, int((self.ph - 24) / 2), 68, 24)
        self.set_default_size(self.pw, self.ph)
        self.resize(self.pw, self.ph)
        self.move(px, 0)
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

        pw, ph, r = self.pw, self.ph, 10
        cr.new_sub_path()
        cr.move_to(0, 0)
        cr.line_to(pw, 0)
        cr.line_to(pw, ph - r)
        cr.arc(pw - r, ph - r, r, 0, math.pi / 2)
        cr.line_to(r, ph)
        cr.arc(r, ph - r, r, math.pi / 2, math.pi)
        cr.close_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.98)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.24)
        cr.set_line_width(1.0)
        cr.stroke()

        dot_alpha = 0.45 + 0.55 * (0.5 + 0.5 * math.sin(self.pulse))
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.72, 0.22, dot_alpha)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, dot_alpha)
        cr.arc(18, ph / 2.0, 4.5, 0, 2.0 * math.pi)
        cr.fill()

        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(12.5)
        cr.set_source_rgba(0.96, 0.96, 0.96, 1.0)
        if self.mode == 'needs_human':
            short_reason = (self.reason or 'Action required')[:40]
            label = f'Human Needed · {short_reason}'
        else:
            label = 'Taskmaster Running'
        cr.move_to(31, ph / 2.0 + 4.5)
        cr.show_text(label)

        bx, by, bw, bh = self.btn_rect
        br = 5
        cr.new_sub_path()
        cr.arc(bx + bw - br, by + br, br, -math.pi / 2, 0)
        cr.arc(bx + bw - br, by + bh - br, br, 0, math.pi / 2)
        cr.arc(bx + br, by + bh - br, br, math.pi / 2, math.pi)
        cr.arc(bx + br, by + br, br, math.pi, 3 * math.pi / 2)
        cr.close_path()
        if self.mode == 'needs_human':
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.96 if self.btn_hover else 0.88)
            cr.fill()
            cr.set_source_rgba(0.05, 0.05, 0.05, 1.0)
            btn_text = 'Done'
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24 if self.btn_hover else 0.14)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35)
            cr.set_line_width(1.0)
            cr.stroke()
            cr.set_source_rgba(0.96, 0.96, 0.96, 1.0)
            btn_text = 'Stop'

        cr.set_font_size(11.5)
        ext = cr.text_extents(btn_text)
        cr.move_to(bx + (bw - ext.width) / 2.0, by + (bh + ext.height) / 2.0 - 1.0)
        cr.show_text(btn_text)
        return False


class AgentCursor(Gtk.Window):
    """Separate dedicated Taskmaster cursor window, offset +4px from click hotspot (x,y)
    so it NEVER intercepts Wayland RemoteDesktop clicks at (x,y)."""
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
        self.set_default_size(116, 42)
        self.resize(116, 42)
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
        if abs(dx) > 1.0 or abs(dy) > 1.0:
            self.cur_x += dx * 0.35
            self.cur_y += dy * 0.35
            self.place()
        if (time.time() - self.click_ts) < 0.7:
            self.queue_draw()

    def place(self):
        # Offset +4px down-right of the click hotspot so (x, y) is always unobstructed.
        wx = max(0, min(self.sw - 116, int(self.cur_x) + 4))
        wy = max(0, min(self.sh - 42, int(self.cur_y) + 4))
        self.move(wx, wy)
        self.queue_draw()

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        # Crisp custom monochrome Agent pointer arrow at top-left (pointing toward hotspot)
        cr.new_sub_path()
        cr.move_to(2, 2)
        cr.line_to(2, 22)
        cr.line_to(7.5, 17)
        cr.line_to(11.5, 25)
        cr.line_to(14.5, 23.5)
        cr.line_to(10.5, 15.5)
        cr.line_to(17, 15.5)
        cr.close_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.95)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.98)
        cr.set_line_width(1.6)
        cr.stroke()

        # Click pulse dot beside arrow tip
        now = time.time()
        if (now - self.click_ts) < 0.65:
            prog = (now - self.click_ts) / 0.65
            cr.set_source_rgba(1.0, 1.0, 1.0, (1.0 - prog) * 0.95)
            cr.set_line_width(2.0)
            cr.arc(4, 4, 3.0 + prog * 14.0, 0, 2.0 * math.pi)
            cr.stroke()

        # Compact "Taskmaster" badge beside the agent pointer
        bx, by, bw, bh, br = 20, 14, 88, 20, 5
        cr.new_sub_path()
        cr.arc(bx + bw - br, by + br, br, -math.pi / 2, 0)
        cr.arc(bx + bw - br, by + bh - br, br, 0, math.pi / 2)
        cr.arc(bx + br, by + bh - br, br, math.pi / 2, math.pi)
        cr.arc(bx + br, by + br, br, math.pi, 3 * math.pi / 2)
        cr.close_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.92)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.45)
        cr.set_line_width(1.0)
        cr.stroke()

        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(10.5)
        cr.set_source_rgba(0.98, 0.98, 0.98, 1.0)
        cr.move_to(bx + 8, by + 13.5)
        cr.show_text('Taskmaster')
        return False


screen = Gdk.Screen.get_default()
sw = screen.get_width()
sh = screen.get_height()

edges = [
    make_edge_window(0, 0, sw, BORDER),
    make_edge_window(0, sh - BORDER, sw, BORDER),
    make_edge_window(0, BORDER, BORDER, sh - 2 * BORDER),
    make_edge_window(sw - BORDER, BORDER, BORDER, sh - 2 * BORDER),
]
pill = TopPill(sw)
cursor_win = AgentCursor(sw, sh)

def on_tick():
    pill.pulse = (pill.pulse + 0.14) % (2.0 * math.pi)
    pill.queue_draw()
    cursor_win.step_glide()
    return True

GLib.timeout_add(35, on_tick)

def apply_cmd(msg):
    cmd = msg.get('cmd')
    if cmd == 'close':
        Gtk.main_quit()
        return False
    if cmd == 'state':
        pill.mode = msg.get('mode', 'running')
        pill.reason = msg.get('reason', '') or ''
        pill.relayout()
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
