//! Native Wayland pointer & keyboard control via `org.freedesktop.portal.RemoteDesktop`.
//!
//! On GNOME/Wayland (`WAYLAND_DISPLAY` set), X11 tools like `xdotool` only reach XWayland
//! windows and misalign on scaled monitors. This module maintains a single persistent
//! Python D-Bus helper bound to `org.freedesktop.portal.RemoteDesktop` + `ScreenCast`
//! (with `persist_mode: 2` restore-token persistence in `~/.taskmaster/wayland-remote.token`)
//! so cursor motion, clicks, drags, scrolls, and keystrokes drive the real Wayland cursor
//! at exact screen coordinates across every window.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HELPER_SCRIPT: &str = r#"
import dbus, json, os, shutil, subprocess, sys, time
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
sender_token = bus.get_unique_name()[1:].replace('.', '_')
rd = None
sc = None
ss = None

TOKEN_PATH = os.environ.get('TM_WAYLAND_TOKEN_PATH', '')

def ensure_portal():
    global rd, sc, ss
    try:
        bus.start_service_by_name('org.freedesktop.portal.Desktop')
    except Exception:
        pass
    portal = bus.get_object(
        'org.freedesktop.portal.Desktop',
        '/org/freedesktop/portal/desktop',
        follow_name_owner_changes=True,
    )
    rd = dbus.Interface(portal, 'org.freedesktop.portal.RemoteDesktop')
    sc = dbus.Interface(portal, 'org.freedesktop.portal.ScreenCast')
    ss = dbus.Interface(portal, 'org.freedesktop.portal.Screenshot')

def open_pipewire_fd(session_path):
    """Borrow the already-approved screencast node. One frame, no shutter, no flash."""
    from gi.repository import Gio, GLib
    gbus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    variant, fd_list = gbus.call_with_unix_fd_list_sync(
        'org.freedesktop.portal.Desktop',
        '/org/freedesktop/portal/desktop',
        'org.freedesktop.portal.ScreenCast',
        'OpenPipeWireRemote',
        GLib.Variant('(oa{sv})', (session_path, {})),
        GLib.VariantType.new('(h)'),
        Gio.DBusCallFlags.NONE,
        -1,
        None,
        None,
    )
    idx = variant.get_child_value(0).get_handle()
    return fd_list.get(idx)

def grab_pipewire_frame(fd, node_id, out_path):
    from gi.repository import Gst
    Gst.init(None)
    pipeline = Gst.Pipeline.new('tm-silent-shot')
    src = Gst.ElementFactory.make('pipewiresrc', 'src')
    conv = Gst.ElementFactory.make('videoconvert', 'conv')
    enc = Gst.ElementFactory.make('pngenc', 'enc')
    sink = Gst.ElementFactory.make('filesink', 'sink')
    if not all((src, conv, enc, sink)):
        return False
    src.set_property('fd', int(fd))
    src.set_property('path', str(int(node_id)))
    src.set_property('num-buffers', 1)
    sink.set_property('location', out_path)
    for el in (src, conv, enc, sink):
        pipeline.add(el)
    if not (src.link(conv) and conv.link(enc) and enc.link(sink)):
        pipeline.set_state(Gst.State.NULL)
        return False
    pipeline.set_state(Gst.State.PLAYING)
    bus_g = pipeline.get_bus()
    msg = bus_g.timed_pop_filtered(8 * Gst.SECOND, Gst.MessageType.EOS | Gst.MessageType.ERROR)
    pipeline.set_state(Gst.State.NULL)
    return bool(msg and msg.type == Gst.MessageType.EOS and os.path.isfile(out_path) and os.path.getsize(out_path) > 64)

def take_portal_screenshot():
    # org.freedesktop.portal.Screenshot on GNOME calls gnome-shell with flash=true,
    # which paints a white blink and plays the camera shutter. Never use it.
    # Frames come from the screencast the user already approved for cursor control.
    global session_handle, stream_id
    if session_handle is None or stream_id is None:
        if load_token():
            res = connect()
            if not res.get('ok'):
                return {'ok': False, 'error': res.get('error') or 'Wayland session is not connected'}
        else:
            return {
                'ok': False,
                'error': 'Refusing to screenshot: the GNOME portal flashes the screen and plays a shutter. Grant Wayland cursor access once; later frames are silent.',
            }
    out = f"/tmp/tm-silent-{os.getpid()}-{time.time_ns()}.png"
    try:
        fd = open_pipewire_fd(str(session_handle))
        if not grab_pipewire_frame(fd, stream_id, out):
            try:
                os.remove(out)
            except Exception:
                pass
            return {'ok': False, 'error': 'silent screen grab failed'}
        return {'ok': True, 'path': out}
    except Exception as exc:
        try:
            os.remove(out)
        except Exception:
            pass
        return {'ok': False, 'error': f'silent screen grab failed: {exc}'}

def get_active_window_rect(app_hint=''):
    """Query GNOME AT-SPI2 for the active (or matching app) top-level window geometry (~20ms)."""
    try:
        import gi
        gi.require_version('Atspi', '2.0')
        from gi.repository import Atspi
        desk = Atspi.get_desktop(0)
        hint = (app_hint or '').strip().lower()
        fallback = None
        for i in range(desk.get_child_count()):
            app = desk.get_child_at_index(i)
            aname = (app.get_name() or '').lower()
            if aname in ('gnome-shell', 'taskmaster-desktop', 'update-notifier', 'ibus-extension-gtk3', 'gjs'):
                continue
            for j in range(min(4, app.get_child_count())):
                win = app.get_child_at_index(j)
                comp = win.get_component_iface()
                if not comp:
                    continue
                ext = comp.get_extents(Atspi.CoordType.SCREEN)
                if ext.width < 120 or ext.height < 120:
                    continue
                states = [s.value_nick for s in win.get_state_set().get_states()]
                info = (aname, win.get_name() or '', ext.x, ext.y, ext.width, ext.height)
                if 'active' in states:
                    return info
                if hint and (hint in aname or hint in (win.get_name() or '').lower()):
                    if fallback is None or (ext.width * ext.height > fallback[4] * fallback[5]):
                        fallback = info
        return fallback
    except Exception:
        return None

def is_rect_maximized(rect, full_w, full_h):
    if not rect or not full_w or not full_h:
        return False
    _, _, x, y, w, h = rect
    if x > 14:
        return False
    # Account for GNOME fractional scaling (100%, 125%, 150%, 175%, 200%).
    for scale in (1.0, 1.25, 1.5, 1.75, 2.0):
        lw = full_w / scale
        lh = full_h / scale
        if w >= lw * 0.95 and w <= lw * 1.03 and h >= lh * 0.87:
            return True
    return False

def ensure_maximized(app_hint, full_w, full_h):
    """Idempotently maximize the active window without ever toggling an already-maximized
    window back into an edged-out floating state (Ubuntu tiling-assistant Super+Up trap)."""
    rect = get_active_window_rect(app_hint)
    if rect is not None and is_rect_maximized(rect, full_w, full_h):
        return f'already maximized ({rect[4]}x{rect[5]})'
    # Not maximized (or geometry unknown): try Super+Up once, then verify via AT-SPI2.
    press_evdev_chord(['super', 'up'])
    time.sleep(0.24)
    rect2 = get_active_window_rect(app_hint)
    if rect2 is not None and is_rect_maximized(rect2, full_w, full_h):
        return f'maximized via Super+Up ({rect2[4]}x{rect2[5]})'
    # If tiling-assistant snapped to half-screen or missed, use GNOME's Alt+F10 maximize.
    if rect2 is not None:
        press_evdev_chord(['alt', 'f10'])
        time.sleep(0.22)
        rect3 = get_active_window_rect(app_hint)
        if rect3 is not None and is_rect_maximized(rect3, full_w, full_h):
            return f'maximized via Alt+F10 ({rect3[4]}x{rect3[5]})'
    return 'maximize attempted'

def paste_via_clipboard(text):
    """Instant clipboard paste for long/Unicode/multiline text (0.06s vs 9.4s key-by-key)."""
    wl_copy = shutil.which('wl-copy')
    wl_paste = shutil.which('wl-paste')
    xclip = shutil.which('xclip')
    prev = None
    try:
        if wl_paste:
            p = subprocess.run([wl_paste, '--no-newline'], capture_output=True, timeout=0.35)
            if p.returncode == 0:
                prev = p.stdout
        elif xclip:
            p = subprocess.run([xclip, '-o', '-selection', 'clipboard'], capture_output=True, timeout=0.35)
            if p.returncode == 0:
                prev = p.stdout
    except Exception:
        prev = None

    copied = False
    try:
        if wl_copy:
            p = subprocess.run([wl_copy], input=text.encode('utf-8'), timeout=0.6)
            copied = (p.returncode == 0)
        elif xclip:
            p = subprocess.run([xclip, '-i', '-selection', 'clipboard'], input=text.encode('utf-8'), timeout=0.6)
            copied = (p.returncode == 0)
    except Exception:
        copied = False
    if not copied:
        return False

    time.sleep(0.025)
    ok = press_evdev_chord(['ctrl', 'v'])
    time.sleep(0.045)
    # Restore user's previous clipboard in background best-effort.
    if prev is not None:
        try:
            if wl_copy:
                subprocess.Popen([wl_copy], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).communicate(prev, timeout=0.3)
            elif xclip:
                subprocess.Popen([xclip, '-i', '-selection', 'clipboard'], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).communicate(prev, timeout=0.3)
        except Exception:
            pass
    return ok

def call_portal(fn, handle_token, *args, timeout_sec=60):
    loop = GLib.MainLoop()
    holder = {'code': -1, 'results': {}}
    req_path = f'/org/freedesktop/portal/desktop/request/{sender_token}/{handle_token}'
    def on_resp(response, results):
        holder['code'] = int(response)
        holder['results'] = results
        loop.quit()
    sig = bus.add_signal_receiver(
        on_resp,
        signal_name='Response',
        dbus_interface='org.freedesktop.portal.Request',
        path=req_path,
    )
    try:
        fn(*args)
    except Exception:
        try:
            sig.remove()
        except Exception:
            pass
        raise
    tid = GLib.timeout_add_seconds(timeout_sec, loop.quit)
    loop.run()
    try:
        GLib.source_remove(tid)
    except Exception:
        pass
    try:
        sig.remove()
    except Exception:
        pass
    return holder['code'], holder['results']

session_handle = None
stream_id = None
stream_w = 0
stream_h = 0
cur_x = 0.0
cur_y = 0.0

def load_token():
    if TOKEN_PATH and os.path.isfile(TOKEN_PATH):
        try:
            t = open(TOKEN_PATH, 'r').read().strip()
            return t or None
        except Exception:
            return None
    return None

def save_token(tok):
    if not TOKEN_PATH or not tok:
        return
    try:
        os.makedirs(os.path.dirname(TOKEN_PATH), exist_ok=True)
        with open(TOKEN_PATH, 'w') as f:
            f.write(str(tok).strip() + '\n')
        os.chmod(TOKEN_PATH, 0o600)
    except Exception:
        pass

def connect():
    global session_handle, stream_id, stream_w, stream_h, cur_x, cur_y
    if session_handle is not None and stream_id is not None:
        return {'ok': True, 'connected': True, 'stream': int(stream_id), 'width': int(stream_w), 'height': int(stream_h)}

    ensure_portal()
    tok_suffix = f"tm_{os.getpid()}_{int(time.time() * 1000) % 100000}"
    h_create = f'h_create_{tok_suffix}'
    code, res = call_portal(rd.CreateSession, h_create, {
        'handle_token': dbus.String(h_create),
        'session_handle_token': dbus.String(f's_{tok_suffix}'),
    })
    if code != 0 or 'session_handle' not in res:
        return {'ok': False, 'error': f'CreateSession failed (code={code})'}
    sh = str(res['session_handle'])

    h_dev = f'h_dev_{tok_suffix}'
    sel_opts = {
        'handle_token': dbus.String(h_dev),
        'types': dbus.UInt32(3), # Keyboard (1) | Pointer (2)
        'persist_mode': dbus.UInt32(2),
    }
    saved = load_token()
    if saved:
        sel_opts['restore_token'] = dbus.String(saved)
    code, _ = call_portal(rd.SelectDevices, h_dev, dbus.ObjectPath(sh), sel_opts)
    if code != 0:
        return {'ok': False, 'error': f'SelectDevices failed (code={code})'}

    # NOTE: Do NOT pass `persist_mode` to ScreenCast.SelectSources on a combined
    # RemoteDesktop session — xdg-desktop-portal 1.18 segfaults when both set it.
    h_sc = f'h_sc_{tok_suffix}'
    sc_opts = {
        'handle_token': dbus.String(h_sc),
        'types': dbus.UInt32(1), # Monitor
        'multiple': dbus.Boolean(False),
    }
    code, _ = call_portal(sc.SelectSources, h_sc, dbus.ObjectPath(sh), sc_opts)
    if code != 0:
        return {'ok': False, 'error': f'SelectSources failed (code={code})'}

    h_start = f'h_start_{tok_suffix}'
    code, res = call_portal(rd.Start, h_start, dbus.ObjectPath(sh), '', {
        'handle_token': dbus.String(h_start),
    }, timeout_sec=90)
    if code != 0:
        if saved and TOKEN_PATH:
            try:
                os.remove(TOKEN_PATH)
            except Exception:
                pass
        return {'ok': False, 'error': 'Remote Desktop permission was cancelled or denied in the system dialog.'}

    new_tok = res.get('restore_token')
    if new_tok:
        save_token(str(new_tok))

    streams = res.get('streams', [])
    if not streams:
        return {'ok': False, 'error': 'Remote Desktop started with no monitor stream.'}
    node_id, props = streams[0]
    size = props.get('size', (0, 0))
    session_handle = dbus.ObjectPath(sh)
    stream_id = dbus.UInt32(int(node_id))
    stream_w = int(size[0]) if len(size) >= 2 else 0
    stream_h = int(size[1]) if len(size) >= 2 else 0
    cur_x = stream_w / 2.0 if stream_w else 0.0
    cur_y = stream_h / 2.0 if stream_h else 0.0
    return {'ok': True, 'connected': True, 'stream': int(stream_id), 'width': stream_w, 'height': stream_h}

def scale_xy(x, y, sw, sh):
    fx, fy = float(x), float(y)
    if stream_w > 0 and stream_h > 0 and sw and sh and (sw != stream_w or sh != stream_h):
        fx = fx * (stream_w / float(sw))
        fy = fy * (stream_h / float(sh))
    if stream_w > 0:
        fx = max(0.0, min(float(stream_w - 1), fx))
    if stream_h > 0:
        fy = max(0.0, min(float(stream_h - 1), fy))
    return fx, fy

def snap_to(tx, ty):
    """Move directly to the exact target pixel (tx, ty) without sweeping intermediate
    hover points from any previous cursor state, then settle before clicking."""
    global cur_x, cur_y
    rd.NotifyPointerMotionAbsolute(session_handle, {}, stream_id, dbus.Double(tx), dbus.Double(ty))
    time.sleep(0.038)
    # Re-assert exact target pixel so GNOME Mutter / Chrome hit-test is locked onto (tx, ty)
    # even if a frame coalesced or the previous cursor state differed.
    rd.NotifyPointerMotionAbsolute(session_handle, {}, stream_id, dbus.Double(tx), dbus.Double(ty))
    time.sleep(0.015)
    cur_x, cur_y = tx, ty

def drag_glide(sx, sy, tx, ty):
    global cur_x, cur_y
    dx, dy = tx - sx, ty - sy
    steps = 10
    for i in range(1, steps):
        ix = sx + dx * (i / float(steps))
        iy = sy + dy * (i / float(steps))
        rd.NotifyPointerMotionAbsolute(session_handle, {}, stream_id, dbus.Double(ix), dbus.Double(iy))
        time.sleep(0.015)
    rd.NotifyPointerMotionAbsolute(session_handle, {}, stream_id, dbus.Double(tx), dbus.Double(ty))
    time.sleep(0.030)
    cur_x, cur_y = tx, ty

EVDEV_KEYCODES = {
    'esc': 1, 'escape': 1,
    '1': 2, '2': 3, '3': 4, '4': 5, '5': 6, '6': 7, '7': 8, '8': 9, '9': 10, '0': 11,
    'minus': 12, 'equal': 13, 'backspace': 14, 'tab': 15,
    'q': 16, 'w': 17, 'e': 18, 'r': 19, 't': 20, 'y': 21, 'u': 22, 'i': 23, 'o': 24, 'p': 25,
    'return': 28, 'enter': 28,
    'ctrl': 29, 'control': 29, 'control_l': 29,
    'a': 30, 's': 31, 'd': 32, 'f': 33, 'g': 34, 'h': 35, 'j': 36, 'k': 37, 'l': 38,
    'shift': 42, 'shift_l': 42,
    'z': 44, 'x': 45, 'c': 46, 'v': 47, 'b': 48, 'n': 49, 'm': 50,
    'alt': 56, 'alt_l': 56,
    'space': 57,
    'f1': 59, 'f2': 60, 'f3': 61, 'f4': 62, 'f5': 63, 'f6': 64,
    'f7': 65, 'f8': 66, 'f9': 67, 'f10': 68, 'f11': 87, 'f12': 88,
    'home': 102, 'up': 103, 'page_up': 104, 'prior': 104,
    'left': 105, 'right': 106, 'end': 107, 'down': 108, 'page_down': 109, 'next': 109,
    'delete': 111, 'del': 111,
    'super': 125, 'super_l': 125, 'win': 125, 'windows': 125, 'meta': 125,
}

def press_evdev_chord(parts):
    codes = []
    for p in parts:
        c = EVDEV_KEYCODES.get(p.lower())
        if c is None:
            return False
        codes.append(c)
    mods = codes[:-1]
    main = codes[-1]
    for m in mods:
        rd.NotifyKeyboardKeycode(session_handle, {}, dbus.Int32(m), dbus.UInt32(1))
        time.sleep(0.025)
    rd.NotifyKeyboardKeycode(session_handle, {}, dbus.Int32(main), dbus.UInt32(1))
    time.sleep(0.035)
    rd.NotifyKeyboardKeycode(session_handle, {}, dbus.Int32(main), dbus.UInt32(0))
    time.sleep(0.025)
    for m in reversed(mods):
        rd.NotifyKeyboardKeycode(session_handle, {}, dbus.Int32(m), dbus.UInt32(0))
        time.sleep(0.02)
    return True

KEYSYMS = {
    'return': 0xff0d, 'enter': 0xff0d,
    'escape': 0xff1b, 'esc': 0xff1b,
    'tab': 0xff09,
    'backspace': 0xff08,
    'delete': 0xffff, 'del': 0xffff,
    'space': 0x0020,
    'up': 0xff52, 'down': 0xff54, 'left': 0xff51, 'right': 0xff53,
    'home': 0xff50, 'end': 0xff57,
    'page_up': 0xff55, 'prior': 0xff55, 'page_down': 0xff56, 'next': 0xff56,
    'ctrl': 0xffe3, 'control': 0xffe3, 'control_l': 0xffe3,
    'shift': 0xffe1, 'shift_l': 0xffe1,
    'alt': 0xffe9, 'alt_l': 0xffe9,
    'super': 0xffeb, 'win': 0xffeb, 'windows': 0xffeb, 'meta': 0xffeb, 'super_l': 0xffeb,
}
for i in range(1, 13):
    KEYSYMS[f'f{i}'] = 0xffbd + i

def char_to_keysym(ch):
    code = ord(ch)
    if ch == '\n':
        return 0xff0d
    if ch == '\t':
        return 0xff09
    if 0x20 <= code <= 0x7e:
        return code
    return 0x01000000 | code

def press_keysym(ks):
    rd.NotifyKeyboardKeysym(session_handle, {}, dbus.Int32(ks), dbus.UInt32(1))
    time.sleep(0.005)
    rd.NotifyKeyboardKeysym(session_handle, {}, dbus.Int32(ks), dbus.UInt32(0))

def handle(req):
    cmd = req.get('cmd')
    if cmd == 'screenshot':
        return take_portal_screenshot()
    if cmd == 'status':
        return {
            'ok': True,
            'connected': session_handle is not None and stream_id is not None,
            'width': stream_w,
            'height': stream_h,
            'has_saved_token': load_token() is not None,
        }
    if cmd == 'connect':
        return connect()
    if session_handle is None or stream_id is None:
        if load_token() is not None:
            res = connect()
            if not res.get('ok'):
                return res
        else:
            return {'ok': False, 'error': 'Wayland Remote Desktop is not connected yet. Click "Grant Wayland cursor" on the Computer page once to approve system cursor control.'}

    sw = req.get('screen_w') or 0
    sh = req.get('screen_h') or 0
    if cmd == 'move':
        tx, ty = scale_xy(req['x'], req['y'], sw, sh)
        snap_to(tx, ty)
        return {'ok': True, 'result': f'moved Wayland cursor to ({int(tx)}, {int(ty)})'}
    if cmd == 'click':
        if req.get('x') is not None and req.get('y') is not None:
            tx, ty = scale_xy(req['x'], req['y'], sw, sh)
            snap_to(tx, ty)
        btn_name = req.get('button', 'left')
        btn = 0x111 if btn_name == 'right' else (0x112 if btn_name == 'middle' else 0x110)
        clicks = max(1, min(3, int(req.get('clicks', 1))))
        for _ in range(clicks):
            rd.NotifyPointerButton(session_handle, {}, dbus.Int32(btn), dbus.UInt32(1))
            time.sleep(0.035)
            rd.NotifyPointerButton(session_handle, {}, dbus.Int32(btn), dbus.UInt32(0))
            time.sleep(0.035)
        return {'ok': True, 'result': f'clicked {btn_name} x{clicks} at ({int(cur_x)}, {int(cur_y)}) via Wayland RemoteDesktop'}
    if cmd == 'drag':
        sx, sy = scale_xy(req['x'], req['y'], sw, sh)
        tx, ty = scale_xy(req['to_x'], req['to_y'], sw, sh)
        snap_to(sx, sy)
        rd.NotifyPointerButton(session_handle, {}, dbus.Int32(0x110), dbus.UInt32(1))
        time.sleep(0.03)
        drag_glide(sx, sy, tx, ty)
        rd.NotifyPointerButton(session_handle, {}, dbus.Int32(0x110), dbus.UInt32(0))
        return {'ok': True, 'result': f'dragged ({int(sx)}, {int(sy)}) -> ({int(tx)}, {int(ty)}) via Wayland RemoteDesktop'}
    if cmd == 'scroll':
        if req.get('x') is not None and req.get('y') is not None:
            tx, ty = scale_xy(req['x'], req['y'], sw, sh)
            snap_to(tx, ty)
        dy = int(req.get('delta_y', 3))
        steps = max(-20, min(20, dy))
        rd.NotifyPointerAxisDiscrete(session_handle, {}, dbus.UInt32(0), dbus.Int32(steps))
        return {'ok': True, 'result': f'scrolled {steps} via Wayland RemoteDesktop'}
    if cmd == 'type':
        text = str(req.get('text', ''))
        needs_paste = len(text) > 16 or ('\n' in text) or any(ord(c) > 126 for c in text)
        if needs_paste and paste_via_clipboard(text):
            return {'ok': True, 'result': f'pasted {len(text)} chars via clipboard (Wayland)'}
        for ch in text:
            press_keysym(char_to_keysym(ch))
            time.sleep(0.004)
        return {'ok': True, 'result': f'typed {len(text)} chars via Wayland RemoteDesktop'}
    if cmd == 'press':
        chord = str(req.get('key', ''))
        parts = [p.strip() for p in chord.split('+') if p.strip()]
        # Prefer hardware evdev keycodes so GNOME Mutter compositor shortcuts
        # (Super/Win, Alt+Tab, Super+Up, Ctrl+L, Page_Down) always trigger natively.
        if parts and press_evdev_chord(parts):
            return {'ok': True, 'result': f'pressed {chord} (evdev) via Wayland RemoteDesktop'}
        mods = []
        main_ks = None
        for idx, p in enumerate(parts):
            low = p.lower()
            ks = KEYSYMS.get(low)
            if ks is None and len(p) == 1:
                ks = char_to_keysym(p)
            if ks is None:
                return {'ok': False, 'error': f'unsupported key `{p}`'}
            if idx < len(parts) - 1:
                mods.append(ks)
            else:
                main_ks = ks
        for m in mods:
            rd.NotifyKeyboardKeysym(session_handle, {}, dbus.Int32(m), dbus.UInt32(1))
            time.sleep(0.015)
        if main_ks is not None:
            press_keysym(main_ks)
        for m in reversed(mods):
            rd.NotifyKeyboardKeysym(session_handle, {}, dbus.Int32(m), dbus.UInt32(0))
            time.sleep(0.015)
        return {'ok': True, 'result': f'pressed {chord} via Wayland RemoteDesktop'}
    if cmd == 'switch_app':
        app = str(req.get('app', '')).strip()
        if not app:
            return {'ok': False, 'error': '`app` is required for switch_app'}
        maximize = bool(req.get('maximize', True))
        # Press Windows/Super key to open GNOME Activities Overview, type app name, press Enter.
        press_evdev_chord(['super'])
        time.sleep(0.28)
        for ch in app:
            press_keysym(char_to_keysym(ch))
            time.sleep(0.005)
        time.sleep(0.22)
        press_evdev_chord(['return'])
        time.sleep(0.58)
        max_note = 'skipped'
        if maximize:
            full_w = sw or stream_w or 1920
            full_h = sh or stream_h or 1080
            max_note = ensure_maximized(app, full_w, full_h)
        return {'ok': True, 'result': f'switched to `{app}` via Super launcher ({max_note})'}
    return {'ok': False, 'error': f'unknown command `{cmd}`'}

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        resp = handle(req)
    except Exception as e:
        resp = {'ok': False, 'error': str(e)}
    sys.stdout.write(json.dumps(resp) + '\n')
    sys.stdout.flush()
"#;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WaylandInputStatus {
    pub available: bool,
    pub connected: bool,
    pub width: u32,
    pub height: u32,
    pub has_saved_token: bool,
}

struct HelperProcess {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

static HELPER: OnceLock<Mutex<Option<HelperProcess>>> = OnceLock::new();
static LAST_SCREEN_DIMS: OnceLock<Mutex<Option<(u32, u32)>>> = OnceLock::new();

pub fn record_screen_dims(w: u32, h: u32) {
    *LAST_SCREEN_DIMS.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some((w, h));
}

pub fn last_screen_dims() -> Option<(u32, u32)> {
    *LAST_SCREEN_DIMS.get_or_init(|| Mutex::new(None)).lock().unwrap()
}

pub fn is_wayland() -> bool {
    std::env::var("WAYLAND_DISPLAY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

fn token_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".taskmaster").join("wayland-remote.token"))
}

fn send_req(req: Value) -> Result<Value> {
    let slot = HELPER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if guard.is_none() {
        let mut cmd = Command::new("python3");
        cmd.args(["-u", "-c", HELPER_SCRIPT])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(p) = token_path() {
            cmd.env("TM_WAYLAND_TOKEN_PATH", p);
        }
        let mut child = cmd.spawn().context("could not spawn Wayland RemoteDesktop helper")?;
        let stdin = child.stdin.take().context("helper missing stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("helper missing stdout")?);
        *guard = Some(HelperProcess { _child: child, stdin, stdout });
    }
    let helper = guard.as_mut().unwrap();
    let payload = format!("{}\n", req);
    if let Err(err) = helper.stdin.write_all(payload.as_bytes()).and_then(|_| helper.stdin.flush()) {
        *guard = None;
        bail!("Wayland helper write failed: {err}");
    }
    let mut line = String::new();
    match helper.stdout.read_line(&mut line) {
        Ok(0) => {
            *guard = None;
            bail!("Wayland RemoteDesktop helper exited unexpectedly");
        }
        Ok(_) => serde_json::from_str(&line).context("invalid JSON from Wayland helper"),
        Err(err) => {
            *guard = None;
            bail!("Wayland helper read failed: {err}");
        }
    }
}

pub fn status() -> WaylandInputStatus {
    if !is_wayland() {
        return WaylandInputStatus::default();
    }
    let slot = HELPER.get_or_init(|| Mutex::new(None));
    let has_running = slot.lock().unwrap().is_some();
    if !has_running {
        let has_saved = token_path().is_some_and(|p| p.is_file());
        return WaylandInputStatus {
            available: true,
            connected: false,
            width: 0,
            height: 0,
            has_saved_token: has_saved,
        };
    }
    match send_req(json!({ "cmd": "status" })) {
        Ok(v) => WaylandInputStatus {
            available: true,
            connected: v.get("connected").and_then(Value::as_bool).unwrap_or(false),
            width: v.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
            height: v.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
            has_saved_token: v.get("has_saved_token").and_then(Value::as_bool).unwrap_or(false),
        },
        Err(_) => WaylandInputStatus {
            available: true,
            connected: false,
            ..Default::default()
        },
    }
}

pub fn connect() -> Result<WaylandInputStatus> {
    if !is_wayland() {
        bail!("Not running in a Wayland session");
    }
    let resp = send_req(json!({ "cmd": "connect" }))?;
    if !resp.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let msg = resp
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Wayland RemoteDesktop connection failed");
        bail!("{msg}");
    }
    Ok(WaylandInputStatus {
        available: true,
        connected: true,
        width: resp.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
        height: resp.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
        has_saved_token: token_path().is_some_and(|p| p.is_file()),
    })
}

pub fn is_connected() -> bool {
    status().connected
}

/// Capture one Wayland frame from the approved screencast. Does not call the Screenshot
/// portal, which on GNOME flashes the display and plays the shutter.
pub fn capture_portal_screenshot() -> Result<Vec<u8>> {
    let resp = send_req(json!({ "cmd": "screenshot" }))?;
    if !resp.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let msg = resp
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("portal screenshot failed");
        bail!("{msg}");
    }
    let path = resp
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("portal screenshot returned empty path")?;
    let bytes = std::fs::read(path).with_context(|| format!("could not read portal screenshot `{path}`"))?;
    let _ = std::fs::remove_file(path);
    Ok(bytes)
}

pub fn execute(action: &str, args: &Value) -> Result<String> {
    let mut payload = args.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("cmd".into(), json!(action));
        if let Some((w, h)) = last_screen_dims() {
            obj.insert("screen_w".into(), json!(w));
            obj.insert("screen_h".into(), json!(h));
        }
    }
    let resp = send_req(payload)?;
    if resp.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        Ok(resp
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("ok")
            .to_string())
    } else {
        let msg = resp
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Wayland RemoteDesktop action failed");
        bail!("{msg}")
    }
}
