//! Native desktop sandbox frame and thick streaming overlay.
//!
//! Renders a 22px matte-black edge frame (click-through, so the desktop still receives
//! clicks), a thick top-right card with the live reply and the current act, and a
//! monochrome Taskmaster cursor offset +12px from the click hotspot `(x, y)`.
//!
//! There is no full-screen window over the center of the display, so Wayland RemoteDesktop
//! clicks and human login/2FA inputs hit the apps underneath. Only the card and its Stop
//! button take clicks.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

const OVERLAY_SCRIPT: &str = r#"
import cairo, json, math, os, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk, GLib

BORDER = 22
CARD_H = 118
CARD_W = 640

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
        self.connect('realize', self.on_realize)
        self.show_all()
        self.move(x, y)

    def on_realize(self, *_):
        # The frame is paint only. Clicks fall through to the desktop.
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region(), 0, 0)

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.96)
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
        self.phase = 'Live'
        self.act_text = 'Starting'
        self.stream_text = ''
        self.step = None
        self.dock = 'right'
        self.custom_x = None
        self.px = 0
        self.py = 0
        self.dragging = False
        self.drag_origin_root_x = 0.0
        self.drag_origin_px = 0
        self._last_emitted_rect = None
        self.pulse = 0.0
        self.btn_hover = False
        self.pad = 16
        self.pw = CARD_W
        self.ph = CARD_H
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        self.btn_rect = (0, 0, 58, 26)
        self._measure_surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, 1, 1)
        self._measure_cr = cairo.Context(self._measure_surf)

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
            | Gdk.EventMask.BUTTON_RELEASE_MASK
            | Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.LEAVE_NOTIFY_MASK
        )
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('button-release-event', self.on_release)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.relayout()
        self.show_all()

    def _face(self, cr, size, weight):
        cr.select_font_face('Ubuntu Mono', cairo.FONT_SLANT_NORMAL, weight)
        cr.set_font_size(size)

    def _measure(self, size, weight, text):
        self._face(self._measure_cr, size, weight)
        return self._measure_cr.text_extents(text).x_advance

    def _ellipsize(self, size, weight, text, max_w):
        if self._measure(size, weight, text) <= max_w:
            return text
        lo, hi = 0, len(text)
        best = '…'
        while lo <= hi:
            mid = (lo + hi) // 2
            cand = text[:mid].rstrip() + '…'
            if self._measure(size, weight, cand) <= max_w:
                best = cand
                lo = mid + 1
            else:
                hi = mid - 1
        return best

    def _kicker(self):
        if self.mode == 'needs_human':
            return 'HUMAN NEEDED'
        step_part = f"  ·  STEP {self.step}" if self.step else ""
        phase = (self.phase or 'Live').strip().upper()
        act = ' '.join((self.act_text or '').split())
        stream = ' '.join((self.stream_text or '').split())
        if stream and act and act.lower() not in stream.lower():
            return f"TASKMASTER  ·  {phase}{step_part}  ·  {act}"
        return f"TASKMASTER  ·  {phase}{step_part}"

    def _body(self):
        if self.mode == 'needs_human':
            return ' '.join((self.reason or 'Waiting for you').split())
        stream = ' '.join((self.stream_text or '').split())
        if stream:
            return stream
        return ' '.join((self.act_text or 'Starting').split()) or 'Starting'

    def _two_lines(self, text, size, weight, max_w):
        text = text or ''
        if self._measure(size, weight, text) <= max_w:
            return text, ''
        budget = max_w * 1.9
        lo, hi = 0, len(text)
        start = len(text)
        while lo <= hi:
            mid = (lo + hi) // 2
            cand = text[mid:].lstrip()
            if mid > 0:
                cand = '…' + cand
            if self._measure(size, weight, cand) <= budget:
                start = mid
                hi = mid - 1
            else:
                lo = mid + 1
        shown = text[start:].lstrip()
        if start > 0:
            shown = '…' + shown
        lo, hi = 0, len(shown)
        best = 0
        while lo <= hi:
            mid = (lo + hi) // 2
            if self._measure(size, weight, shown[:mid]) <= max_w:
                best = mid
                lo = mid + 1
            else:
                hi = mid - 1
        if best >= len(shown):
            return shown, ''
        sp = shown.rfind(' ', 0, best)
        cut = sp if sp >= 8 else best
        line2 = shown[cut:].strip()
        return shown[:cut].rstrip(), self._ellipsize(size, weight, line2, max_w)

    def relayout(self):
        self.pw = int(min(CARD_W, max(460, self.sw - 2 * BORDER - 48)))
        self.ph = CARD_H
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        btn_w = 108
        btn_h = 40
        self.btn_rect = (
            self.pad + self.pw - btn_w - 18,
            self.pad + int((self.ph - btn_h) / 2),
            btn_w,
            btn_h,
        )
        left_px = max(0, BORDER + 16 - self.pad)
        right_px = max(0, self.sw - BORDER - 16 - self.pw - self.pad)
        if self.dock == 'left':
            px = left_px
        elif self.dock == 'custom' and self.custom_x is not None:
            px = max(left_px, min(right_px, int(self.custom_x)))
        else:
            px = right_px
        py = max(0, BORDER + 6 - self.pad)
        self.px = px
        self.py = py
        self.set_default_size(self.win_w, self.win_h)
        self.move(px, py)
        self.resize(self.win_w, self.win_h)
        self.move(px, py)
        self._emit_rect()
        self.queue_draw()

    def _emit_rect(self):
        rect = (self.px + self.pad, self.py + self.pad, self.pw, self.ph, self.sw)
        if rect != self._last_emitted_rect:
            self._last_emitted_rect = rect
            sys.stdout.write(json.dumps({
                'event': 'hud_rect',
                'x': rect[0],
                'y': rect[1],
                'w': rect[2],
                'h': rect[3],
                'sw': self.sw,
                'sh': self.sh_ref if hasattr(self, 'sh_ref') else 1080,
            }) + '\n')
            sys.stdout.flush()

    def dodge_from(self, x, y, src_w=None, src_h=None):
        lx = float(x) * (self.sw / float(src_w)) if src_w and float(src_w) > 0 else float(x)
        ly = float(y)
        hx = self.px + self.pad
        hy = self.py + self.pad
        if (hx - 28) <= lx <= (hx + self.pw + 28) and (hy - 16) <= ly <= (hy + self.ph + 28):
            center_x = hx + self.pw / 2.0
            self.dock = 'left' if center_x > (self.sw / 2.0) else 'right'
            self.custom_x = None
            self.relayout()
            return True
        return False

    def in_btn(self, x, y):
        bx, by, bw, bh = self.btn_rect
        return bx <= x <= bx + bw and by <= y <= by + bh

    def on_motion(self, _, ev):
        if self.dragging:
            dx = ev.x_root - self.drag_origin_root_x
            left_px = max(0, BORDER + 16 - self.pad)
            right_px = max(0, self.sw - BORDER - 16 - self.pw - self.pad)
            new_px = max(left_px, min(right_px, int(round(self.drag_origin_px + dx))))
            self.dock = 'custom'
            self.custom_x = new_px
            self.px = new_px
            self.move(new_px, self.py)
            return True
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
        if ev.button == 1:
            self.dragging = True
            self.drag_origin_root_x = ev.x_root
            self.drag_origin_px = self.px
            return True
        return False

    def on_release(self, _, ev):
        if ev.button == 1 and self.dragging:
            self.dragging = False
            left_px = max(0, BORDER + 16 - self.pad)
            right_px = max(0, self.sw - BORDER - 16 - self.pw - self.pad)
            if abs(self.px - left_px) <= 60:
                self.dock = 'left'
                self.custom_x = None
            elif abs(self.px - right_px) <= 60:
                self.dock = 'right'
                self.custom_x = None
            self.relayout()
            return True
        return False

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        ox, oy, pw, ph = self.pad, self.pad, self.pw, self.ph
        r = 16.0

        for spread, alpha in [(10, 0.18), (5, 0.28), (2, 0.36)]:
            rounded_rect(cr, ox - spread * 0.35, oy + spread * 0.7, pw + spread * 0.7, ph + spread * 0.45, r + spread * 0.3)
            cr.set_source_rgba(0.0, 0.0, 0.0, alpha)
            cr.fill()

        rounded_rect(cr, ox, oy, pw, ph, r)
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.94)
        cr.fill_preserve()
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.85, 0.48, 0.02, 0.85)
        else:
            cr.set_source_rgba(0.16, 0.16, 0.16, 1.0)
        cr.set_line_width(1.5)
        cr.stroke()

        wave = 0.5 + 0.5 * math.sin(self.pulse)
        dot_x = ox + 26.0
        dot_y = oy + 28.0
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.85, 0.48, 0.02, 0.22 + 0.16 * wave)
            cr.arc(dot_x, dot_y, 9.0, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(0.98, 0.62, 0.16, 0.95)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 + 0.10 * wave)
            cr.arc(dot_x, dot_y, 9.0, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(0.90, 0.90, 0.90, 0.92)
        cr.arc(dot_x, dot_y, 4.0, 0, 2.0 * math.pi)
        cr.fill()

        bx, by, bw, bh = self.btn_rect
        text_x = ox + 44.0
        max_text_w = max(120.0, (bx - 22.0) - text_x)
        kicker = self._ellipsize(12.0, cairo.FONT_WEIGHT_BOLD, self._kicker(), max_text_w)
        line1, line2 = self._two_lines(self._body(), 18.0, cairo.FONT_WEIGHT_BOLD, max_text_w)

        self._face(cr, 12.0, cairo.FONT_WEIGHT_BOLD)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.98, 0.72, 0.28, 0.96)
        else:
            cr.set_source_rgba(0.48, 0.48, 0.48, 1.0)
        cr.move_to(text_x, oy + 32.0)
        cr.show_text(kicker)

        self._face(cr, 18.0, cairo.FONT_WEIGHT_BOLD)
        cr.set_source_rgba(0.93, 0.93, 0.93, 1.0)
        cr.move_to(text_x, oy + 62.0)
        cr.show_text(line1)
        caret_x = text_x + self._measure(18.0, cairo.FONT_WEIGHT_BOLD, line1)
        caret_y = oy + 48.0
        if line2:
            cr.move_to(text_x, oy + 88.0)
            cr.show_text(line2)
            caret_x = text_x + self._measure(18.0, cairo.FONT_WEIGHT_BOLD, line2)
            caret_y = oy + 74.0
        if self.mode != 'needs_human' and wave > 0.45:
            cr.set_source_rgba(0.90, 0.90, 0.90, 0.9)
            cr.rectangle(caret_x + 3.0, caret_y, 9.0, 16.0)
            cr.fill()

        cr.set_source_rgba(0.16, 0.16, 0.16, 1.0)
        cr.set_line_width(1.0)
        cr.move_to(bx - 16.0, oy + 22)
        cr.line_to(bx - 16.0, oy + ph - 22)
        cr.stroke()

        rounded_rect(cr, bx, by, bw, bh, 8.0)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.93, 0.93, 0.93, 1.0 if self.btn_hover else 0.92)
            cr.fill()
            cr.set_source_rgba(0.0, 0.0, 0.0, 1.0)
            btn_text = 'Done'
        else:
            cr.set_source_rgba(0.10, 0.10, 0.10, 1.0 if self.btn_hover else 0.0)
            cr.fill_preserve()
            cr.set_source_rgba(0.23, 0.23, 0.23, 1.0)
            cr.set_line_width(1.5)
            cr.stroke()
            cr.set_source_rgba(0.93, 0.93, 0.93, 1.0)
            btn_text = 'Stop'

        self._face(cr, 14.0, cairo.FONT_WEIGHT_BOLD)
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

    def move_to(self, x, y, clicked=False, src_w=None, src_h=None):
        tx = float(x)
        ty = float(y)
        if src_w and src_h and float(src_w) > 0 and float(src_h) > 0:
            tx = tx * (self.sw / float(src_w))
            ty = ty * (self.sh / float(src_h))
        self.target_x = tx
        self.target_y = ty
        self.cur_x = self.target_x
        self.cur_y = self.target_y
        if not self.active:
            self.active = True
            self.show_all()
        if clicked:
            self.click_ts = time.time()
        self.place()

    def step_glide(self):
        if not self.active:
            return
        if (time.time() - self.click_ts) < 0.65:
            self.queue_draw()

    def place(self):
        wx = max(0, min(self.sw - 114, int(self.cur_x) + 12))
        wy = max(0, min(self.sh - 42, int(self.cur_y) + 12))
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

        cr.select_font_face('Ubuntu Mono', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(11.0)
        cr.set_source_rgba(0.93, 0.93, 0.93, 1.0)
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
pill.sh_ref = sh
pill._emit_rect()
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
        if 'phase' in msg and msg.get('phase') is not None:
            pill.phase = str(msg.get('phase'))
        if 'text' in msg and msg.get('text') is not None:
            pill.act_text = str(msg.get('text'))
        if 'step' in msg:
            s = msg.get('step')
            pill.step = int(s) if s is not None and int(s) > 0 else None
        pill.relayout()
        for e in edges:
            e.mode = mode
            e.queue_draw()
    elif cmd == 'act':
        pill.phase = str(msg.get('phase') or 'Next act')
        pill.act_text = str(msg.get('text') or '')
        if 'step' in msg:
            s = msg.get('step')
            pill.step = int(s) if s is not None and int(s) > 0 else None
        pill.relayout()
    elif cmd == 'stream':
        pill.stream_text = str(msg.get('text') or '')
        pill.queue_draw()
    elif cmd == 'dodge':
        x = msg.get('x')
        y = msg.get('y')
        if x is not None and y is not None:
            pill.dodge_from(x, y, msg.get('src_w'), msg.get('src_h'))
    elif cmd == 'cursor':
        x = msg.get('x')
        y = msg.get('y')
        if x is not None and y is not None:
            cursor_win.move_to(x, y, bool(msg.get('click')), msg.get('src_w'), msg.get('src_h'))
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

#[derive(Clone, Copy)]
struct HudRect {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    sw: i64,
    sh: i64,
}

static OVERLAY: OnceLock<Mutex<Option<OverlayHandle>>> = OnceLock::new();
static HUD_RECT: OnceLock<Mutex<Option<HudRect>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<OverlayHandle>> {
    OVERLAY.get_or_init(|| Mutex::new(None))
}

fn hud_slot() -> &'static Mutex<Option<HudRect>> {
    HUD_RECT.get_or_init(|| Mutex::new(None))
}

/// Current live floating HUD pill bounds `(x, y, w, h)` scaled to active screen dims, if active.
pub fn active_hud_rect() -> Option<(i64, i64, i64, i64)> {
    let r = *hud_slot().lock().unwrap();
    let r = r?;
    if let Some((fw, fh)) = crate::wayland_input::last_screen_dims()
        && r.sw > 0
        && r.sh > 0
    {
        let sx = fw as f64 / r.sw as f64;
        let sy = fh as f64 / r.sh as f64;
        return Some((
            (r.x as f64 * sx).round() as i64,
            (r.y as f64 * sy).round() as i64,
            (r.w as f64 * sx).round() as i64,
            (r.h as f64 * sy).round() as i64,
        ));
    }
    Some((r.x, r.y, r.w, r.h))
}

/// If the floating status pill overlaps frame coordinates `(x, y)`, dock it to the opposite
/// corner and wait briefly so the AI can click top-right/top-left app controls cleanly.
pub fn dodge_point_if_needed(x: i64, y: i64, src_w: u32, src_h: u32) -> bool {
    let Some((hx, hy, hw, hh)) = active_hud_rect() else {
        return false;
    };
    if x >= hx - 16 && x <= hx + hw + 16 && y >= hy - 10 && y <= hy + hh + 16 {
        send_json(json!({
            "cmd": "dodge",
            "x": x,
            "y": y,
            "src_w": src_w,
            "src_h": src_h,
        }));
        std::thread::sleep(std::time::Duration::from_millis(75));
        return true;
    }
    false
}

fn has_display() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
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
    if std::env::var("DISPLAY").ok().is_some_and(|v| !v.trim().is_empty()) {
        cmd.env("GDK_BACKEND", "x11");
    }
    cmd.args(["-u", "-c", OVERLAY_SCRIPT])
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
                    if ev == "hud_rect"
                        && let (Some(x), Some(y), Some(w), Some(h)) = (
                            val.get("x").and_then(Value::as_i64),
                            val.get("y").and_then(Value::as_i64),
                            val.get("w").and_then(Value::as_i64),
                            val.get("h").and_then(Value::as_i64),
                        )
                    {
                        *hud_slot().lock().unwrap() = Some(HudRect {
                            x,
                            y,
                            w,
                            h,
                            sw: val.get("sw").and_then(Value::as_i64).unwrap_or(1920),
                            sh: val.get("sh").and_then(Value::as_i64).unwrap_or(1080),
                        });
                    } else {
                        cb(ev);
                    }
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

pub fn is_running() -> bool {
    slot().lock().unwrap().is_some()
}

/// Replace the live reply shown in the thick card. The card keeps the tail.
pub fn set_stream_text(text: &str) {
    send_json(json!({ "cmd": "stream", "text": text }));
}

pub fn set_next_act(phase: &str, text: &str) {
    set_next_act_step(phase, text, None);
}

pub fn set_next_act_step(phase: &str, text: &str, step: Option<usize>) {
    let mut payload = json!({ "cmd": "act", "phase": phase, "text": text });
    if let Some(s) = step {
        payload["step"] = json!(s);
    }
    send_json(payload);
}

pub fn show_cursor(x: i64, y: i64, click: bool) {
    send_json(json!({ "cmd": "cursor", "x": x, "y": y, "click": click }));
}

/// Move the pointer overlay using coordinates measured in `(src_w, src_h)` frame space.
pub fn show_cursor_in_frame(x: i64, y: i64, src_w: u32, src_h: u32, click: bool) {
    send_json(json!({
        "cmd": "cursor",
        "x": x,
        "y": y,
        "src_w": src_w,
        "src_h": src_h,
        "click": click,
    }));
}

pub fn stop() {
    *hud_slot().lock().unwrap() = None;
    let mut guard = slot().lock().unwrap();
    if let Some(mut handle) = guard.take() {
        let _ = handle.stdin.write_all(b"{\"cmd\":\"close\"}\n");
        let _ = handle.stdin.flush();
        let _ = handle.child.kill();
        let _ = handle.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::OVERLAY_SCRIPT;

    #[test]
    fn status_bar_anchors_top_right_and_renders_next_act() {
        assert!(OVERLAY_SCRIPT.contains("BORDER = 22"));
        assert!(OVERLAY_SCRIPT.contains("CARD_H = 118"));
        assert!(OVERLAY_SCRIPT.contains("self.sw - BORDER - 16 - self.pw - self.pad"));
        assert!(!OVERLAY_SCRIPT.contains("int((self.sw - self.win_w) / 2)"));
        assert!(OVERLAY_SCRIPT.contains("elif cmd == 'act':"));
        assert!(OVERLAY_SCRIPT.contains("elif cmd == 'stream':"));
        assert!(OVERLAY_SCRIPT.contains("self.stream_text"));
        assert!(OVERLAY_SCRIPT.contains("Ubuntu Mono"));
        assert!(OVERLAY_SCRIPT.contains("self.act_text"));
        assert!(OVERLAY_SCRIPT.contains("self.phase"));
        assert!(OVERLAY_SCRIPT.contains("STEP {self.step}"));
        assert!(OVERLAY_SCRIPT.contains("msg.get('src_w')"));
        assert!(OVERLAY_SCRIPT.contains("def dodge_from"));
        assert!(OVERLAY_SCRIPT.contains("'event': 'hud_rect'"));
        assert!(OVERLAY_SCRIPT.contains("input_shape_combine_region(cairo.Region(), 0, 0)"));
    }
}
