//! Native full-screen desktop sandbox overlay for Computer Team sessions.
//!
//! Draws solid black borders around the user's laptop display with a top-center HUD pill:
//! - Running: `● Taskmaster Running` + single `Stop` button
//! - Human needed: `● Human Needed · <reason>` + single `Done` button
//!
//! Also renders a crisp monochrome cursor/click ring whenever Taskmaster moves or clicks
//! so the user can clearly follow every desktop action. The inner viewport is click-through
//! (`input_shape_combine_region`) so Wayland RemoteDesktop clicks and human login/2FA inputs
//! pass straight to the apps underneath while the top pill remains clickable.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

const OVERLAY_SCRIPT: &str = r#"
import cairo, json, math, os, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk, GLib

class SandboxOverlay(Gtk.Window):
    def __init__(self):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.mode = 'running'
        self.reason = ''
        self.pulse = 0.0
        self.cursor_x = None
        self.cursor_y = None
        self.cursor_ts = 0.0
        self.click_ts = 0.0
        self.pill_rect = (0, 0, 0, 0)
        self.btn_rect = (0, 0, 0, 0)
        self.btn_hover = False

        screen = self.get_screen()
        self.sw = screen.get_width()
        self.sh = screen.get_height()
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
        self.set_default_size(self.sw, self.sh)
        self.move(0, 0)

        self.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.LEAVE_NOTIFY_MASK
        )
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.connect('realize', self.on_realize)

        self.show_all()
        GLib.timeout_add(45, self.on_tick)

    def on_realize(self, *_):
        self.update_input_shape()

    def update_input_shape(self):
        # Compute centered top pill bounds so ONLY the top pill captures clicks;
        # the entire rest of the laptop screen is 100% click-through.
        pill_w = 340 if self.mode == 'running' else min(560, max(360, 240 + len(self.reason) * 7))
        pill_h = 38
        px = int((self.sw - pill_w) / 2)
        py = 0
        self.pill_rect = (px, py, pill_w, pill_h)
        btn_w = 68
        btn_h = 24
        bx = px + pill_w - btn_w - 10
        by = py + int((pill_h - btn_h) / 2)
        self.btn_rect = (bx, by, btn_w, btn_h)

        win = self.get_window()
        if win is not None:
            reg = cairo.Region(cairo.RectangleInt(px, py, pill_w, pill_h))
            win.input_shape_combine_region(reg, 0, 0)

    def on_tick(self):
        self.pulse = (self.pulse + 0.14) % (2.0 * math.pi)
        self.queue_draw()
        return True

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

        w, h = self.sw, self.sh
        b = 12

        # Solid black borders around all 4 edges of the laptop screen
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.98)
        cr.rectangle(0, 0, w, b)
        cr.rectangle(0, h - b, w, b)
        cr.rectangle(0, 0, b, h)
        cr.rectangle(w - b, 0, b, h)
        cr.fill()

        # Subtle crisp inner hairline
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 if self.mode == 'running' else 0.45)
        cr.set_line_width(1.0)
        cr.rectangle(b + 0.5, b + 0.5, w - 2 * b - 1.0, h - 2 * b - 1.0)
        cr.stroke()

        # Top center status pill fused into the top black border
        px, py, pw, ph = self.pill_rect
        r = 10
        cr.new_sub_path()
        cr.move_to(px, py)
        cr.line_to(px + pw, py)
        cr.line_to(px + pw, py + ph - r)
        cr.arc(px + pw - r, py + ph - r, r, 0, math.pi / 2)
        cr.line_to(px + r, py + ph)
        cr.arc(px + r, py + ph - r, r, math.pi / 2, math.pi)
        cr.close_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.96)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22)
        cr.set_line_width(1.0)
        cr.stroke()

        # Pulsing status dot
        dot_alpha = 0.45 + 0.55 * (0.5 + 0.5 * math.sin(self.pulse))
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.72, 0.22, dot_alpha)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, dot_alpha)
        cr.arc(px + 20, py + ph / 2.0, 4.5, 0, 2.0 * math.pi)
        cr.fill()

        # Label text
        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(12.5)
        cr.set_source_rgba(0.96, 0.96, 0.96, 1.0)
        if self.mode == 'needs_human':
            short_reason = (self.reason or 'Action required')[:42]
            label = f'Human Needed · {short_reason}'
        else:
            label = 'Taskmaster Running'
        cr.move_to(px + 33, py + ph / 2.0 + 4.5)
        cr.show_text(label)

        # Single action button: Stop (when running) or Done (when human needed)
        bx, by, bw, bh = self.btn_rect
        cr.new_sub_path()
        br = 5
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
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 if self.btn_hover else 0.13)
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

        # Visible cursor target ring & click ripple
        now = time.time()
        if self.cursor_x is not None and self.cursor_y is not None and (now - self.cursor_ts) < 2.2:
            fade = max(0.0, 1.0 - (now - self.cursor_ts) / 2.2)
            cx, cy = float(self.cursor_x), float(self.cursor_y)
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.7 * fade)
            cr.set_line_width(4.0)
            cr.arc(cx, cy, 13.0, 0, 2.0 * math.pi)
            cr.stroke()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.95 * fade)
            cr.set_line_width(2.0)
            cr.arc(cx, cy, 13.0, 0, 2.0 * math.pi)
            cr.stroke()
            if (now - self.click_ts) < 0.65:
                prog = (now - self.click_ts) / 0.65
                rad = 14.0 + prog * 28.0
                cr.set_source_rgba(1.0, 1.0, 1.0, (1.0 - prog) * 0.9)
                cr.set_line_width(2.5)
                cr.arc(cx, cy, rad, 0, 2.0 * math.pi)
                cr.stroke()

        return False

    def apply_cmd(self, msg):
        cmd = msg.get('cmd')
        if cmd == 'close':
            Gtk.main_quit()
            return False
        if cmd == 'state':
            self.mode = msg.get('mode', 'running')
            self.reason = msg.get('reason', '') or ''
            self.update_input_shape()
            self.queue_draw()
        elif cmd == 'cursor':
            self.cursor_x = msg.get('x')
            self.cursor_y = msg.get('y')
            now = time.time()
            self.cursor_ts = now
            if msg.get('click'):
                self.click_ts = now
            self.queue_draw()
        return False

overlay = SandboxOverlay()

def reader():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
            GLib.idle_add(overlay.apply_cmd, msg)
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

/// Start the native laptop black-border overlay for a Computer session.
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
