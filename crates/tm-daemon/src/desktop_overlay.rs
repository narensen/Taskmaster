//! Native desktop sandbox frame, fitted rounded viewport bezel, status capsule, and bottom steering dock.
//!
//! Renders a sleek 14px matte-obsidian bezel with sculpted 20px rounded inner corners
//! (100% click-through — 4 edge strips + 4 tiny corner caps, zero window over the desktop center),
//! a compact top-right status capsule with Stop/Done + auto-dodge, a fleeting click-ripple
//! indicator (NO duplicate second mouse cursor!), and a focus-on-click bottom prompt bar so the
//! user can steer Taskmaster directly on top of their live screen.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayEvent {
    Stop,
    Done,
    Steer(String),
    MediaKey(String),
}

type OverlayCallback = Arc<dyn Fn(OverlayEvent) + Send + Sync>;

const OVERLAY_SCRIPT: &str = r#"
import cairo, json, math, os, subprocess, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gio', '2.0')
from gi.repository import Gtk, Gdk, Gio, GLib

BORDER = 14
CORNER_R = 20
CARD_H = 58
CARD_W = 440
PROMPT_W = 540
PROMPT_H = 46
MEDIA_W = 300

def rounded_rect(cr, x, y, w, h, r):
    r = min(r, w / 2.0, h / 2.0)
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()


class EdgeBorder(Gtk.Window):
    """Slim click-through matte obsidian bezel strip with soft inner vignette lip."""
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
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region(), 0, 0)

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.035, 0.035, 0.043, 0.97)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        # Precision 1px inner hairline meeting the 4 sculpted CornerCap arcs seamlessly
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.96, 0.72, 0.24, 0.72)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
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


class CornerCap(Gtk.Window):
    """Click-through sculpted rounded bezel corner so the live screen looks fitted inside the frame."""
    def __init__(self, corner, x, y, size):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.corner = corner
        self.size = size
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
        self.set_default_size(size, size)
        self.resize(size, size)
        self.move(x, y)
        self.connect('draw', self.on_draw)
        self.connect('realize', self.on_realize)
        self.show_all()
        self.move(x, y)

    def on_realize(self, *_):
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region(), 0, 0)

    def on_draw(self, _, cr):
        s = float(self.size)
        b = float(BORDER)
        r = float(CORNER_R)

        # Fill entire corner tile with the matching matte obsidian bezel color
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.035, 0.035, 0.043, 0.97)
        cr.paint()

        # Carve out the rounded inner desktop quadrant so the screen fits seamlessly inside
        cr.set_operator(cairo.OPERATOR_CLEAR)
        cr.new_sub_path()
        if self.corner == 'tl':
            cx, cy = b + r, b + r
            cr.move_to(s, b)
            cr.line_to(cx, b)
            cr.arc_negative(cx, cy, r, -math.pi / 2.0, math.pi)
            cr.line_to(b, s)
            cr.line_to(s, s)
            cr.close_path()
            cr.fill()
            arc_args = (cx, cy, r - 0.5, math.pi, 1.5 * math.pi)
        elif self.corner == 'tr':
            cx, cy = s - b - r, b + r
            cr.move_to(0, b)
            cr.line_to(cx, b)
            cr.arc(cx, cy, r, -math.pi / 2.0, 0.0)
            cr.line_to(s - b, s)
            cr.line_to(0, s)
            cr.close_path()
            cr.fill()
            arc_args = (cx, cy, r - 0.5, -math.pi / 2.0, 0.0)
        elif self.corner == 'bl':
            cx, cy = b + r, s - b - r
            cr.move_to(b, 0)
            cr.line_to(b, cy)
            cr.arc_negative(cx, cy, r, math.pi, math.pi / 2.0)
            cr.line_to(s, s - b)
            cr.line_to(s, 0)
            cr.close_path()
            cr.fill()
            arc_args = (cx, cy, r - 0.5, math.pi / 2.0, math.pi)
        else:  # 'br'
            cx, cy = s - b - r, s - b - r
            cr.move_to(s - b, 0)
            cr.line_to(s - b, cy)
            cr.arc(cx, cy, r, 0.0, math.pi / 2.0)
            cr.line_to(0, s - b)
            cr.line_to(0, 0)
            cr.close_path()
            cr.fill()
            arc_args = (cx, cy, r - 0.5, 0.0, math.pi / 2.0)

        # Draw precision inner corner arc hairline matching EdgeBorder
        cr.set_operator(cairo.OPERATOR_OVER)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.96, 0.72, 0.24, 0.72)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
        cr.set_line_width(1.0)
        cr.new_sub_path()
        cr.arc(*arc_args)
        cr.stroke()
        return False


class TopPill(Gtk.Window):
    """Compact Operate-mode floating status capsule tucked cleanly inside the bezel."""
    def __init__(self, sw):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.mode = 'running'
        self.reason = ''
        self.phase = 'Live'
        self.act_text = 'Working'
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
        self.pad = 14
        self.pw = CARD_W
        self.ph = CARD_H
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        self.btn_rect = (0, 0, 72, 30)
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
        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, weight)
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

    def _primary_line(self):
        if self.mode == 'needs_human':
            return ' '.join((self.reason or 'Waiting for your input').split())
        stream = ' '.join((self.stream_text or '').split())
        if stream:
            return stream[-120:] if len(stream) > 120 else stream
        return ' '.join((self.act_text or 'Working').split()) or 'Working'

    def _secondary_line(self):
        if self.mode == 'needs_human':
            return 'Human needed · Reply below or click Done'
        phase = (self.phase or 'Live').strip()
        step_part = f"Step {self.step}" if self.step else ""
        act = ' '.join((self.act_text or '').split())
        stream = ' '.join((self.stream_text or '').split())
        parts = ['Taskmaster']
        if step_part:
            parts.append(step_part)
        elif phase:
            parts.append(phase)
        if stream and act and act.lower() not in stream.lower():
            parts.append(act)
        return ' · '.join(parts)

    def relayout(self):
        self.pw = int(min(CARD_W, max(320, self.sw - 2 * BORDER - 48)))
        self.ph = CARD_H
        self.win_w = self.pw + self.pad * 2
        self.win_h = self.ph + self.pad * 2
        btn_w = 72
        btn_h = 30
        self.btn_rect = (
            self.pad + self.pw - btn_w - 14,
            self.pad + int((self.ph - btn_h) / 2),
            btn_w,
            btn_h,
        )
        left_px = max(0, BORDER + 14 - self.pad)
        right_px = max(0, self.sw - BORDER - 14 - self.pw - self.pad)
        if self.dock == 'left':
            px = left_px
        elif self.dock == 'custom' and self.custom_x is not None:
            px = max(left_px, min(right_px, int(self.custom_x)))
        else:
            px = right_px
        py = max(0, BORDER + 12 - self.pad)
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
        if (hx - 24) <= lx <= (hx + self.pw + 24) and (hy - 14) <= ly <= (hy + self.ph + 24):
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
            left_px = max(0, BORDER + 14 - self.pad)
            right_px = max(0, self.sw - BORDER - 14 - self.pw - self.pad)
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
            left_px = max(0, BORDER + 14 - self.pad)
            right_px = max(0, self.sw - BORDER - 14 - self.pw - self.pad)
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
        r = 14.0

        # Soft layered shadow with vertical offset
        for spread, alpha in [(8, 0.16), (4, 0.24), (1.5, 0.30)]:
            rounded_rect(cr, ox - spread * 0.25, oy + spread * 0.65, pw + spread * 0.5, ph + spread * 0.35, r + spread * 0.2)
            cr.set_source_rgba(0.0, 0.0, 0.0, alpha)
            cr.fill()

        # Matte obsidian capsule surface + crisp hairline border
        rounded_rect(cr, ox, oy, pw, ph, r)
        cr.set_source_rgba(0.043, 0.043, 0.052, 0.95)
        cr.fill_preserve()
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.66, 0.18, 0.85)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.13)
        cr.set_line_width(1.0)
        cr.stroke()

        # Calm breathing status indicator
        wave = 0.5 + 0.5 * math.sin(self.pulse)
        dot_x = ox + 20.0
        dot_y = oy + ph / 2.0
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.66, 0.18, 0.20 + 0.16 * wave)
            cr.arc(dot_x, dot_y, 7.5, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(0.98, 0.72, 0.28, 0.96)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.09 + 0.09 * wave)
            cr.arc(dot_x, dot_y, 7.5, 0, 2.0 * math.pi)
            cr.fill()
            cr.set_source_rgba(0.93, 0.93, 0.96, 0.94)
        cr.arc(dot_x, dot_y, 3.3, 0, 2.0 * math.pi)
        cr.fill()

        bx, by, bw, bh = self.btn_rect
        text_x = ox + 36.0
        max_text_w = max(120.0, (bx - 16.0) - text_x)

        primary = self._ellipsize(13.0, cairo.FONT_WEIGHT_BOLD, self._primary_line(), max_text_w)
        secondary = self._ellipsize(11.0, cairo.FONT_WEIGHT_NORMAL, self._secondary_line(), max_text_w)

        self._face(cr, 13.0, cairo.FONT_WEIGHT_BOLD)
        cr.set_source_rgba(0.95, 0.95, 0.97, 1.0)
        cr.move_to(text_x, oy + 25.0)
        cr.show_text(primary)

        self._face(cr, 11.0, cairo.FONT_WEIGHT_NORMAL)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.98, 0.76, 0.34, 0.92)
        else:
            cr.set_source_rgba(0.62, 0.62, 0.67, 1.0)
        cr.move_to(text_x, oy + 43.0)
        cr.show_text(secondary)

        # Action pill button (Stop / Done)
        rounded_rect(cr, bx, by, bw, bh, 8.0)
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.95, 0.97, 1.0 if self.btn_hover else 0.92)
            cr.fill()
            cr.set_source_rgba(0.04, 0.04, 0.05, 1.0)
            btn_text = 'Done'
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 if self.btn_hover else 0.04)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24 if self.btn_hover else 0.14)
            cr.set_line_width(1.0)
            cr.stroke()
            cr.set_source_rgba(0.94, 0.94, 0.96, 1.0)
            btn_text = 'Stop'

        self._face(cr, 12.0, cairo.FONT_WEIGHT_BOLD)
        ext = cr.text_extents(btn_text)
        cr.move_to(bx + (bw - ext.width) / 2.0 - ext.x_bearing, by + (bh - ext.height) / 2.0 - ext.y_bearing)
        cr.show_text(btn_text)
        return False


class BottomPromptBar(Gtk.Window):
    """Focus-on-click bottom steering prompt dock inside the bezel.
    Never steals focus on map; click to type a live steer or handoff reply and press Enter."""
    def __init__(self, sw, sh, min_left=None):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.sw = sw
        self.sh = sh
        self.mode = 'running'
        self.focused = False
        avail = sw - 2 * BORDER - 48
        if min_left is not None:
            avail = min(avail, sw - BORDER - 14 - min_left)
        self.pw = int(min(PROMPT_W, max(280, avail)))
        self.ph = PROMPT_H

        screen = self.get_screen()
        vis = screen.get_rgba_visual()
        if vis:
            self.set_visual(vis)
        self.set_app_paintable(True)
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        self.set_accept_focus(True)
        self.set_focus_on_map(False)
        self.stick()

        css = Gtk.CssProvider()
        css.load_from_data(b"""
        window.tm-prompt-win {
            background-color: transparent;
        }
        entry.tm-prompt-entry {
            background-color: transparent;
            background-image: none;
            border: none;
            box-shadow: none;
            color: #F4F4F6;
            caret-color: #F4F4F6;
            font-size: 13px;
            padding: 0 6px;
            min-height: 28px;
        }
        entry.tm-prompt-entry:focus {
            outline: none;
            box-shadow: none;
        }
        button.tm-prompt-send {
            background-color: rgba(255, 255, 255, 0.92);
            background-image: none;
            color: #09090B;
            border: none;
            border-radius: 8px;
            font-size: 12px;
            font-weight: 600;
            padding: 4px 12px;
            min-height: 28px;
            box-shadow: none;
        }
        button.tm-prompt-send:hover {
            background-color: #FFFFFF;
        }
        button.tm-prompt-send:disabled {
            background-color: rgba(255, 255, 255, 0.10);
            color: rgba(255, 255, 255, 0.42);
        }
        """)
        Gtk.StyleContext.add_provider_for_screen(
            screen, css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )
        self.get_style_context().add_class('tm-prompt-win')

        box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.set_margin_start(14)
        box.set_margin_end(10)
        box.set_margin_top(8)
        box.set_margin_bottom(8)

        self.entry = Gtk.Entry()
        self.entry.get_style_context().add_class('tm-prompt-entry')
        self.entry.set_has_frame(False)
        self.entry.set_hexpand(True)
        self.entry.set_placeholder_text('Steer Taskmaster… (Enter to send)')
        self.entry.connect('activate', self.on_submit)
        self.entry.connect('changed', self.on_changed)
        self.entry.connect('focus-in-event', self.on_focus_in)
        self.entry.connect('focus-out-event', self.on_focus_out)
        self.entry.connect('key-press-event', self.on_key_press)

        self.send_btn = Gtk.Button(label='Steer')
        self.send_btn.get_style_context().add_class('tm-prompt-send')
        self.send_btn.set_sensitive(False)
        self.send_btn.set_can_focus(False)
        self.send_btn.connect('clicked', self.on_submit)

        box.pack_start(self.entry, True, True, 0)
        box.pack_end(self.send_btn, False, False, 0)
        self.add(box)

        self.connect('draw', self.on_draw)
        centered = int((self.sw - self.pw) / 2)
        left_floor = min_left if min_left is not None else (BORDER + 16)
        right_ceil = max(left_floor, self.sw - BORDER - 14 - self.pw)
        self.px = max(left_floor, min(right_ceil, centered))
        self.py = max(BORDER + 16, self.sh - BORDER - self.ph - 14)
        self.set_default_size(self.pw, self.ph)
        self.resize(self.pw, self.ph)
        self.move(self.px, self.py)
        self.show_all()
        self.move(self.px, self.py)
        self._emit_rect()

    def _emit_rect(self):
        sys.stdout.write(json.dumps({
            'event': 'prompt_rect',
            'x': self.px,
            'y': self.py,
            'w': self.pw,
            'h': self.ph,
            'sw': self.sw,
            'sh': self.sh,
        }) + '\n')
        sys.stdout.flush()

    def set_mode(self, mode):
        self.mode = mode
        if mode == 'needs_human':
            self.entry.set_placeholder_text('Reply to Taskmaster… (Enter to continue)')
            self.send_btn.set_label('Reply')
        else:
            self.entry.set_placeholder_text('Steer Taskmaster… (Enter to send)')
            self.send_btn.set_label('Steer')
        self.queue_draw()

    def on_changed(self, *_):
        has_text = bool((self.entry.get_text() or '').strip())
        self.send_btn.set_sensitive(has_text)

    def on_focus_in(self, *_):
        self.focused = True
        self.queue_draw()
        return False

    def on_focus_out(self, *_):
        self.focused = False
        self.queue_draw()
        return False

    def on_key_press(self, _, ev):
        if ev.keyval == Gdk.KEY_Escape:
            self.set_focus(None)
            self.focused = False
            self.queue_draw()
            return True
        return False

    def on_submit(self, *_):
        text = (self.entry.get_text() or '').strip()
        if not text:
            return
        self.entry.set_text('')
        self.send_btn.set_sensitive(False)
        self.entry.set_placeholder_text('Steering sent…')
        sys.stdout.write(json.dumps({'event': 'steer', 'text': text}) + '\n')
        sys.stdout.flush()
        GLib.timeout_add(1400, self._restore_placeholder)

    def _restore_placeholder(self):
        self.set_mode(self.mode)
        return False

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        w = float(self.get_allocated_width())
        h = float(self.get_allocated_height())
        r = 13.0

        rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, r)
        cr.set_source_rgba(0.043, 0.043, 0.052, 0.96)
        cr.fill_preserve()
        if self.mode == 'needs_human':
            cr.set_source_rgba(0.95, 0.66, 0.18, 0.85)
        elif self.focused:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.34)
        else:
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.15)
        cr.set_line_width(1.0)
        cr.stroke()
        return False


class MediaPill(Gtk.Window):
    """Zero-focus bottom-left Spotify / MPRIS media & audio utility dock inside the bezel.
    Clicks never steal keyboard focus from Taskmaster; scroll adjusts volume."""
    def __init__(self, sw, sh):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.sh = sh
        self.pw = int(min(MEDIA_W, max(230, int(sw * 0.22))))
        self.ph = PROMPT_H
        self.px = BORDER + 14
        self.py = max(BORDER + 16, sh - BORDER - self.ph - 14)
        self.player_bus = None
        self.title = 'Audio'
        self.subtitle = ''
        self.playing = False
        self.muted = False
        self.hover_btn = None
        self._bus = None
        try:
            self._bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        except Exception:
            self._bus = None
        self._measure_surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, 1, 1)
        self._measure_cr = cairo.Context(self._measure_surf)

        # 4 right-aligned vector icon buttons: prev, play, next, mute
        btn_s = 26
        gap = 3
        right_pad = 10
        by = int((self.ph - btn_s) / 2)
        self.btns = {}
        names = ['prev', 'play', 'next', 'mute']
        total_w = len(names) * btn_s + (len(names) - 1) * gap
        start_x = self.pw - right_pad - total_w
        for idx, name in enumerate(names):
            self.btns[name] = (start_x + idx * (btn_s + gap), by, btn_s, btn_s)
        self.text_max_w = max(60, start_x - 20)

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
            | Gdk.EventMask.SCROLL_MASK
        )
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.connect('scroll-event', self.on_scroll)
        self.set_default_size(self.pw, self.ph)
        self.resize(self.pw, self.ph)
        self.move(self.px, self.py)
        self.show_all()
        self.move(self.px, self.py)
        self._emit_rect()
        self.refresh_mpris()

    def _emit_rect(self):
        sys.stdout.write(json.dumps({
            'event': 'media_rect',
            'x': self.px,
            'y': self.py,
            'w': self.pw,
            'h': self.ph,
            'sw': self.sw,
            'sh': self.sh,
        }) + '\n')
        sys.stdout.flush()

    def _hit(self, x, y):
        for name, (bx, by, bw, bh) in self.btns.items():
            if bx <= x <= bx + bw and by <= y <= by + bh:
                return name
        return None

    def _ellipsize(self, size, weight, text, max_w):
        cr = self._measure_cr
        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, weight)
        cr.set_font_size(size)
        if cr.text_extents(text).x_advance <= max_w:
            return text
        lo, hi = 0, len(text)
        best = '…'
        while lo <= hi:
            mid = (lo + hi) // 2
            cand = text[:mid].rstrip() + '…'
            if cr.text_extents(cand).x_advance <= max_w:
                best = cand
                lo = mid + 1
            else:
                hi = mid - 1
        return best

    def _read_player(self, dest):
        if self._bus is None:
            return None
        try:
            st = self._bus.call_sync(
                dest, '/org/mpris/MediaPlayer2', 'org.freedesktop.DBus.Properties', 'Get',
                GLib.Variant('(ss)', ('org.mpris.MediaPlayer2.Player', 'PlaybackStatus')),
                None, Gio.DBusCallFlags.NONE, 250, None,
            ).unpack()[0]
            meta = self._bus.call_sync(
                dest, '/org/mpris/MediaPlayer2', 'org.freedesktop.DBus.Properties', 'Get',
                GLib.Variant('(ss)', ('org.mpris.MediaPlayer2.Player', 'Metadata')),
                None, Gio.DBusCallFlags.NONE, 250, None,
            ).unpack()[0] or {}
            title = str(meta.get('xesam:title') or '').strip()
            artists = meta.get('xesam:artist') or []
            artist = ', '.join(str(a) for a in artists if a).strip() if isinstance(artists, (list, tuple)) else str(artists).strip()
            return (st == 'Playing', title, artist)
        except Exception:
            return None

    def refresh_mpris(self):
        clock = time.strftime('%H:%M')
        picked_bus = None
        picked_title = None
        picked_sub = None
        picked_playing = False
        spotify_seen = False

        if self._bus is not None:
            try:
                names = self._bus.call_sync(
                    'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', 'ListNames',
                    None, None, Gio.DBusCallFlags.NONE, 300, None,
                ).unpack()[0]
                players = [n for n in names if n.startswith('org.mpris.MediaPlayer2.')]
                spotify_seen = any('spotify' in p.lower() for p in players)
                players.sort(key=lambda p: (0 if 'spotify' in p.lower() else 1, p))
                fallback = None
                for dest in players:
                    info = self._read_player(dest)
                    if info is None:
                        continue
                    is_playing, t, a = info
                    if not t:
                        t = 'Spotify' if 'spotify' in dest.lower() else dest.split('.')[-1].capitalize()
                    if is_playing:
                        picked_bus, picked_playing, picked_title, picked_sub = dest, True, t, a
                        break
                    if fallback is None:
                        fallback = (dest, is_playing, t, a)
                if picked_bus is None and fallback is not None:
                    picked_bus, picked_playing, picked_title, picked_sub = fallback
            except Exception:
                pass

        if picked_title:
            self.player_bus = picked_bus
            self.playing = picked_playing
            self.title = picked_title
            self.subtitle = f"{picked_sub} · {clock}" if picked_sub else clock
        elif spotify_seen:
            self.player_bus = 'org.mpris.MediaPlayer2.spotify'
            self.title = 'Spotify'
            self.subtitle = f"{clock} · Media keys"
        else:
            self.player_bus = None
            self.playing = False
            self.title = 'Audio'
            self.subtitle = f"{clock} · Scroll vol"

        self._poll_mute()
        self.queue_draw()
        return True

    def _poll_mute(self):
        try:
            out = subprocess.check_output(
                ['wpctl', 'get-volume', '@DEFAULT_AUDIO_SINK@'],
                stderr=subprocess.DEVNULL, timeout=0.3,
            ).decode('utf-8', 'ignore')
            self.muted = 'MUTED' in out.upper()
        except Exception:
            pass

    def _mpris_action(self, method, fallback_key):
        if self._bus is not None and self.player_bus:
            try:
                self._bus.call_sync(
                    self.player_bus, '/org/mpris/MediaPlayer2', 'org.mpris.MediaPlayer2.Player', method,
                    None, None, Gio.DBusCallFlags.NONE, 350, None,
                )
                if method == 'PlayPause':
                    self.playing = not self.playing
                GLib.timeout_add(220, self.refresh_mpris)
                self.queue_draw()
                return
            except Exception:
                pass
        if method == 'PlayPause':
            self.playing = not self.playing
            self.queue_draw()
        sys.stdout.write(json.dumps({'event': 'media_key', 'key': fallback_key}) + '\n')
        sys.stdout.flush()

    def _toggle_mute(self):
        try:
            subprocess.Popen(['wpctl', 'set-mute', '@DEFAULT_AUDIO_SINK@', 'toggle'],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            self.muted = not self.muted
            self.queue_draw()
        except Exception:
            try:
                subprocess.Popen(['pactl', 'set-sink-mute', '@DEFAULT_SINK@', 'toggle'],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                self.muted = not self.muted
                self.queue_draw()
            except Exception:
                pass

    def on_scroll(self, _, ev):
        step = '5%+' if ev.direction == Gdk.ScrollDirection.UP else '5%-'
        try:
            subprocess.Popen(['wpctl', 'set-volume', '-l', '1.0', '@DEFAULT_AUDIO_SINK@', step],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except Exception:
            pass
        return True

    def on_motion(self, _, ev):
        h = self._hit(ev.x, ev.y)
        if h != self.hover_btn:
            self.hover_btn = h
            self.queue_draw()
        return False

    def on_leave(self, *_):
        if self.hover_btn is not None:
            self.hover_btn = None
            self.queue_draw()
        return False

    def on_click(self, _, ev):
        if ev.button != 1:
            return False
        hit = self._hit(ev.x, ev.y)
        if hit == 'prev':
            self._mpris_action('Previous', 'XF86AudioPrev')
            return True
        if hit == 'play':
            self._mpris_action('PlayPause', 'XF86AudioPlay')
            return True
        if hit == 'next':
            self._mpris_action('Next', 'XF86AudioNext')
            return True
        if hit == 'mute':
            self._toggle_mute()
            return True
        return False

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        w = float(self.pw)
        h = float(self.ph)
        rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 13.0)
        cr.set_source_rgba(0.043, 0.043, 0.052, 0.96)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.15)
        cr.set_line_width(1.0)
        cr.stroke()

        # Track title + artist/clock
        title_txt = self._ellipsize(12.0, cairo.FONT_WEIGHT_BOLD, self.title, self.text_max_w)
        sub_txt = self._ellipsize(10.5, cairo.FONT_WEIGHT_NORMAL, self.subtitle, self.text_max_w)
        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
        cr.set_font_size(12.0)
        cr.set_source_rgba(0.95, 0.95, 0.97, 1.0)
        cr.move_to(13.0, 20.5)
        cr.show_text(title_txt)

        cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_NORMAL)
        cr.set_font_size(10.5)
        cr.set_source_rgba(0.60, 0.60, 0.65, 1.0)
        cr.move_to(13.0, 35.5)
        cr.show_text(sub_txt)

        # Crisp geometric Cairo vector media icons
        for name, (bx, by, bw, bh) in self.btns.items():
            if self.hover_btn == name:
                rounded_rect(cr, bx, by, bw, bh, 7.0)
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.11)
                cr.fill()
            cx = bx + bw / 2.0
            cy = by + bh / 2.0
            cr.set_source_rgba(0.94, 0.94, 0.96, 1.0 if self.hover_btn == name else 0.84)
            if name == 'prev':
                cr.rectangle(cx - 5.2, cy - 4.2, 1.6, 8.4)
                cr.fill()
                cr.move_to(cx + 4.8, cy - 4.4)
                cr.line_to(cx - 2.6, cy)
                cr.line_to(cx + 4.8, cy + 4.4)
                cr.close_path()
                cr.fill()
            elif name == 'play':
                if self.playing:
                    cr.rectangle(cx - 4.0, cy - 4.6, 2.8, 9.2)
                    cr.rectangle(cx + 1.2, cy - 4.6, 2.8, 9.2)
                    cr.fill()
                else:
                    cr.move_to(cx - 3.6, cy - 4.8)
                    cr.line_to(cx + 5.0, cy)
                    cr.line_to(cx - 3.6, cy + 4.8)
                    cr.close_path()
                    cr.fill()
            elif name == 'next':
                cr.move_to(cx - 4.8, cy - 4.4)
                cr.line_to(cx + 2.6, cy)
                cr.line_to(cx - 4.8, cy + 4.4)
                cr.close_path()
                cr.fill()
                cr.rectangle(cx + 3.6, cy - 4.2, 1.6, 8.4)
                cr.fill()
            elif name == 'mute':
                cr.move_to(cx - 5.2, cy - 2.2)
                cr.line_to(cx - 2.4, cy - 2.2)
                cr.line_to(cx + 1.0, cy - 5.0)
                cr.line_to(cx + 1.0, cy + 5.0)
                cr.line_to(cx - 2.4, cy + 2.2)
                cr.line_to(cx - 5.2, cy + 2.2)
                cr.close_path()
                cr.fill()
                cr.set_line_width(1.3)
                if self.muted:
                    cr.move_to(cx + 2.8, cy - 2.6)
                    cr.line_to(cx + 6.4, cy + 2.6)
                    cr.move_to(cx + 6.4, cy - 2.6)
                    cr.line_to(cx + 2.8, cy + 2.6)
                    cr.stroke()
                else:
                    cr.arc(cx + 1.4, cy, 3.2, -0.8, 0.8)
                    cr.stroke()
        return False


class ClickRipple(Gtk.Window):
    """Fleeting click-through concentric ring shown ONLY on clicks — never draws a second cursor arrow."""
    def __init__(self, sw, sh):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.sw = sw
        self.sh = sh
        self.click_ts = 0.0
        self.visible_ring = False
        self.size = 48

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
        self.set_default_size(self.size, self.size)
        self.resize(self.size, self.size)
        self.connect('draw', self.on_draw)
        self.connect('realize', self.on_realize)

    def on_realize(self, *_):
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region(), 0, 0)

    def pulse_at(self, x, y, clicked=False, src_w=None, src_h=None):
        if not clicked:
            return
        tx = float(x)
        ty = float(y)
        if src_w and src_h and float(src_w) > 0 and float(src_h) > 0:
            tx = tx * (self.sw / float(src_w))
            ty = ty * (self.sh / float(src_h))
        half = self.size // 2
        wx = max(0, min(self.sw - self.size, int(round(tx)) - half))
        wy = max(0, min(self.sh - self.size, int(round(ty)) - half))
        self.click_ts = time.time()
        self.move(wx, wy)
        if not self.visible_ring:
            self.visible_ring = True
            self.show_all()
        self.queue_draw()

    def step(self):
        if not self.visible_ring:
            return
        if (time.time() - self.click_ts) >= 0.42:
            self.visible_ring = False
            self.hide()
        else:
            self.queue_draw()

    def on_draw(self, _, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)

        prog = min(1.0, max(0.0, (time.time() - self.click_ts) / 0.42))
        ease = 1.0 - (1.0 - prog) ** 3
        cx = self.size / 2.0
        cy = self.size / 2.0
        cr.set_source_rgba(1.0, 1.0, 1.0, (1.0 - prog) * 0.85)
        cr.set_line_width(1.6)
        cr.arc(cx, cy, 4.0 + ease * 16.0, 0, 2.0 * math.pi)
        cr.stroke()
        return False


screen = Gdk.Screen.get_default()
sw = screen.get_width()
sh = screen.get_height()
cap = BORDER + CORNER_R

edges = [
    EdgeBorder('top', cap, 0, max(1, sw - 2 * cap), BORDER),
    EdgeBorder('bottom', cap, sh - BORDER, max(1, sw - 2 * cap), BORDER),
    EdgeBorder('left', 0, cap, BORDER, max(1, sh - 2 * cap)),
    EdgeBorder('right', sw - BORDER, cap, BORDER, max(1, sh - 2 * cap)),
]
corners = [
    CornerCap('tl', 0, 0, cap),
    CornerCap('tr', sw - cap, 0, cap),
    CornerCap('bl', 0, sh - cap, cap),
    CornerCap('br', sw - cap, sh - cap, cap),
]
pill = TopPill(sw)
pill.sh_ref = sh
pill._emit_rect()
media_pill = MediaPill(sw, sh)
prompt_bar = BottomPromptBar(sw, sh, min_left=media_pill.px + media_pill.pw + 14)
ripple_win = ClickRipple(sw, sh)

def on_tick():
    pill.pulse = (pill.pulse + 0.11) % (2.0 * math.pi)
    pill.queue_draw()
    ripple_win.step()
    return True

GLib.timeout_add(30, on_tick)
GLib.timeout_add(2000, media_pill.refresh_mpris)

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
        prompt_bar.set_mode(mode)
        for e in edges:
            e.mode = mode
            e.queue_draw()
        for c in corners:
            c.mode = mode
            c.queue_draw()
    elif cmd == 'act':
        pill.phase = str(msg.get('phase') or 'Live')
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
            ripple_win.pulse_at(x, y, bool(msg.get('click')), msg.get('src_w'), msg.get('src_h'))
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
static PROMPT_RECT: OnceLock<Mutex<Option<HudRect>>> = OnceLock::new();
static MEDIA_RECT: OnceLock<Mutex<Option<HudRect>>> = OnceLock::new();
static HANDLER: OnceLock<Mutex<Option<OverlayCallback>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<OverlayHandle>> {
    OVERLAY.get_or_init(|| Mutex::new(None))
}

fn hud_slot() -> &'static Mutex<Option<HudRect>> {
    HUD_RECT.get_or_init(|| Mutex::new(None))
}

fn prompt_slot() -> &'static Mutex<Option<HudRect>> {
    PROMPT_RECT.get_or_init(|| Mutex::new(None))
}

fn media_slot() -> &'static Mutex<Option<HudRect>> {
    MEDIA_RECT.get_or_init(|| Mutex::new(None))
}

fn handler_slot() -> &'static Mutex<Option<OverlayCallback>> {
    HANDLER.get_or_init(|| Mutex::new(None))
}

fn scale_rect(r: HudRect) -> (i64, i64, i64, i64) {
    if let Some((fw, fh)) = crate::wayland_input::last_screen_dims()
        && r.sw > 0
        && r.sh > 0
    {
        let sx = fw as f64 / r.sw as f64;
        let sy = fh as f64 / r.sh as f64;
        return (
            (r.x as f64 * sx).round() as i64,
            (r.y as f64 * sy).round() as i64,
            (r.w as f64 * sx).round() as i64,
            (r.h as f64 * sy).round() as i64,
        );
    }
    (r.x, r.y, r.w, r.h)
}

/// Current live floating HUD pill bounds `(x, y, w, h)` scaled to active screen dims, if active.
pub fn active_hud_rect() -> Option<(i64, i64, i64, i64)> {
    let r = (*hud_slot().lock().unwrap())?;
    Some(scale_rect(r))
}

/// Current bottom steering prompt bar bounds `(x, y, w, h)` scaled to active screen dims, if active.
pub fn active_prompt_rect() -> Option<(i64, i64, i64, i64)> {
    let r = (*prompt_slot().lock().unwrap())?;
    Some(scale_rect(r))
}

/// Current bottom-left media/Spotify utility dock bounds `(x, y, w, h)` scaled to active screen dims.
pub fn active_media_rect() -> Option<(i64, i64, i64, i64)> {
    let r = (*media_slot().lock().unwrap())?;
    Some(scale_rect(r))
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

/// Parse a JSON event line emitted by the GTK overlay helper process.
pub fn parse_overlay_event(val: &Value) -> Option<OverlayEvent> {
    match val.get("event").and_then(Value::as_str)? {
        "stop" => Some(OverlayEvent::Stop),
        "done" => Some(OverlayEvent::Done),
        "steer" => {
            let text = val.get("text").and_then(Value::as_str)?.trim();
            if text.is_empty() {
                None
            } else {
                Some(OverlayEvent::Steer(text.to_string()))
            }
        }
        "media_key" => {
            let key = val.get("key").and_then(Value::as_str)?.trim();
            if matches!(key, "XF86AudioPlay" | "XF86AudioNext" | "XF86AudioPrev") {
                Some(OverlayEvent::MediaKey(key.to_string()))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Start (or re-bind without flickering if already running) the native fitted desktop bezel,
/// status capsule, and bottom steering prompt dock for a Computer session.
pub fn start<F>(on_event: F)
where
    F: Fn(OverlayEvent) + Send + Sync + 'static,
{
    if !has_display() {
        return;
    }
    *handler_slot().lock().unwrap() = Some(Arc::new(on_event));
    if slot().lock().unwrap().is_some() {
        return;
    }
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
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(val) = serde_json::from_str::<Value>(&line)
                    && let Some(ev) = val.get("event").and_then(Value::as_str)
                {
                    if (ev == "hud_rect" || ev == "prompt_rect" || ev == "media_rect")
                        && let (Some(x), Some(y), Some(w), Some(h)) = (
                            val.get("x").and_then(Value::as_i64),
                            val.get("y").and_then(Value::as_i64),
                            val.get("w").and_then(Value::as_i64),
                            val.get("h").and_then(Value::as_i64),
                        )
                    {
                        let rect = HudRect {
                            x,
                            y,
                            w,
                            h,
                            sw: val.get("sw").and_then(Value::as_i64).unwrap_or(1920),
                            sh: val.get("sh").and_then(Value::as_i64).unwrap_or(1080),
                        };
                        if ev == "hud_rect" {
                            *hud_slot().lock().unwrap() = Some(rect);
                        } else if ev == "prompt_rect" {
                            *prompt_slot().lock().unwrap() = Some(rect);
                        } else {
                            *media_slot().lock().unwrap() = Some(rect);
                        }
                    } else if let Some(parsed) = parse_overlay_event(&val) {
                        let cb = handler_slot().lock().unwrap().clone();
                        if let Some(cb) = cb {
                            cb(parsed);
                        }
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

/// Replace the live reply shown in the status capsule.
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
    if !click {
        return;
    }
    send_json(json!({ "cmd": "cursor", "x": x, "y": y, "click": true }));
}

/// Emit a fleeting click ripple using coordinates measured in `(src_w, src_h)` frame space.
/// Never draws a duplicate pointer arrow during mouse movement.
pub fn show_cursor_in_frame(x: i64, y: i64, src_w: u32, src_h: u32, click: bool) {
    if !click {
        return;
    }
    send_json(json!({
        "cmd": "cursor",
        "x": x,
        "y": y,
        "src_w": src_w,
        "src_h": src_h,
        "click": true,
    }));
}

pub fn stop() {
    *hud_slot().lock().unwrap() = None;
    *prompt_slot().lock().unwrap() = None;
    *media_slot().lock().unwrap() = None;
    *handler_slot().lock().unwrap() = None;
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
    use super::{OVERLAY_SCRIPT, OverlayEvent, parse_overlay_event};
    use serde_json::json;

    #[test]
    fn overlay_fits_screen_with_rounded_corners_bottom_prompt_and_no_double_cursor() {
        assert!(OVERLAY_SCRIPT.contains("BORDER = 14"));
        assert!(OVERLAY_SCRIPT.contains("CORNER_R = 20"));
        assert!(OVERLAY_SCRIPT.contains("class CornerCap"));
        assert!(OVERLAY_SCRIPT.contains("class BottomPromptBar"));
        assert!(OVERLAY_SCRIPT.contains("class MediaPill"));
        assert!(OVERLAY_SCRIPT.contains("org.mpris.MediaPlayer2."));
        assert!(OVERLAY_SCRIPT.contains("'event': 'media_rect'"));
        assert!(OVERLAY_SCRIPT.contains("'event': 'media_key'"));
        assert!(OVERLAY_SCRIPT.contains("set_focus_on_map(False)"));
        assert!(OVERLAY_SCRIPT.contains("'event': 'steer'"));
        assert!(OVERLAY_SCRIPT.contains("'event': 'prompt_rect'"));
        assert!(OVERLAY_SCRIPT.contains("'event': 'hud_rect'"));
        assert!(OVERLAY_SCRIPT.contains("def dodge_from"));
        assert!(OVERLAY_SCRIPT.contains("class ClickRipple"));
        assert!(!OVERLAY_SCRIPT.contains("class AgentCursor"));

        assert_eq!(parse_overlay_event(&json!({ "event": "stop" })), Some(OverlayEvent::Stop));
        assert_eq!(parse_overlay_event(&json!({ "event": "done" })), Some(OverlayEvent::Done));
        assert_eq!(
            parse_overlay_event(&json!({ "event": "steer", "text": "  click the second tab  " })),
            Some(OverlayEvent::Steer("click the second tab".into()))
        );
        assert_eq!(parse_overlay_event(&json!({ "event": "steer", "text": "   " })), None);
        assert_eq!(
            parse_overlay_event(&json!({ "event": "media_key", "key": "XF86AudioPlay" })),
            Some(OverlayEvent::MediaKey("XF86AudioPlay".into()))
        );
        assert_eq!(parse_overlay_event(&json!({ "event": "media_key", "key": "Return" })), None);
    }
}
