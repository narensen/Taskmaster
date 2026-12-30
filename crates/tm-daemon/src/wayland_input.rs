//! Native Wayland pointer & keyboard control via `org.freedesktop.portal.RemoteDesktop`.
//!
//! On GNOME/Wayland (`WAYLAND_DISPLAY` set), X11 tools like `xdotool` only reach XWayland
//! windows and misalign on scaled monitors. This module maintains a single persistent
//! Python D-Bus helper bound to `org.freedesktop.portal.RemoteDesktop` + `ScreenCast`
//! (with `persist_mode: 2` restore-data persistence in `~/.taskmaster/wayland-remote.token`)
//! so cursor motion, clicks, drags, scrolls, and keystrokes drive the real Wayland cursor
//! at exact screen coordinates across every window.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HELPER_SCRIPT: &str = r#"
import dbus, json, os, shutil, subprocess, sys, threading, time, uuid
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
sender_token = bus.get_unique_name()[1:].replace('.', '_')
rd = None
sc = None
_gst_inited = False

TOKEN_PATH = os.environ.get('TM_WAYLAND_TOKEN_PATH', '')

# The dialog only counts while it is open, so it is opened when the person says they are there.
NEEDS_APPROVAL = (
    "The person has not allowed Taskmaster to see and control this screen yet. No dialog is open, so there is nothing "
    "for them to approve until you open it: 1. call `request_human_intervention(category='blocked')` asking them to say when they are at this "
    "computer; 2. right after they answer, call `computer_screen(ask_permission=true)`. GNOME then shows a Remote Desktop "
    "dialog for 45 seconds: they click their display card, turn on Allow Remote Interaction, and click Share. If they do not want to be asked "
    "at all, they can turn on Settings > Advanced > Your screen > Use it without asking."
)
APP_ID = 'Taskmaster'
_registered = False

def register_app():
    """GNOME keeps a grant for one app, and guesses the app from how the process was started. Say it, so
    a grant holds whether Taskmaster came from its icon, a terminal or a service. Must be this
    connection's first call to the portal. Older portals, or no launcher entry: keep the guess."""
    global _registered
    if _registered:
        return
    _registered = True
    try:
        portal = bus.get_object('org.freedesktop.portal.Desktop', '/org/freedesktop/portal/desktop', introspect=False)
        dbus.Interface(portal, 'org.freedesktop.host.portal.Registry').Register(APP_ID, dbus.Dictionary({}, signature='sv'))
    except Exception as exc:
        print(f'wayland: could not register as {APP_ID}: {exc}', file=sys.stderr)

def ensure_portal():
    global rd, sc
    try:
        bus.start_service_by_name('org.freedesktop.portal.Desktop')
    except Exception:
        pass
    register_app()
    portal = bus.get_object(
        'org.freedesktop.portal.Desktop',
        '/org/freedesktop/portal/desktop',
        follow_name_owner_changes=True,
    )
    rd = dbus.Interface(portal, 'org.freedesktop.portal.RemoteDesktop')
    sc = dbus.Interface(portal, 'org.freedesktop.portal.ScreenCast')

FRONT = 'org.freedesktop.portal.Desktop'
GNOME_BACK = 'org.freedesktop.impl.portal.desktop.gnome'

def portal_offers(dest, iface, prop):
    """What a portal service says it can do. None when it does not answer."""
    try:
        obj = bus.get_object(dest, '/org/freedesktop/portal/desktop', introspect=False)
        return int(dbus.Interface(obj, 'org.freedesktop.DBus.Properties').Get(iface, prop, timeout=4))
    except Exception:
        return None

def mend_portal():
    """GNOME's part of the portal can crash and come back while the part in front of it goes on saying
    that there are no screens, for days, to every app. Only a restart of the front makes it look again.
    Nothing can be sharing a screen through it in that state, so nothing is cut off."""
    global _registered
    source = 'org.freedesktop.portal.ScreenCast', 'AvailableSourceTypes'
    if portal_offers(FRONT, *source) != 0:
        return True
    if not portal_offers(GNOME_BACK, 'org.freedesktop.impl.portal.ScreenCast', 'AvailableSourceTypes'):
        return False
    print('wayland: the screen sharing service offers no screens, restarting it', file=sys.stderr)
    try:
        subprocess.run(['systemctl', '--user', 'restart', 'xdg-desktop-portal.service'], timeout=15,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except Exception:
        return False
    _registered = False
    ensure_portal()
    for _ in range(30):
        if portal_offers(FRONT, *source):
            return True
        time.sleep(0.2)
    return False

def cursor_mode():
    """The pointer drawn into the picture (2), or none (1) where that is not offered."""
    offered = portal_offers(FRONT, 'org.freedesktop.portal.ScreenCast', 'AvailableCursorModes')
    return 1 if offered and not offered & 2 else 2

# The person turned on "without asking": GNOME's own service is used, the one its Remote Desktop runs on.
DIRECT = False
# They pressed GNOME's sharing mark. Nothing takes the screen again until a request made on purpose.
stopped_by_person = False
STOPPED = (
    "The person stopped screen control with GNOME's sharing mark in the top bar. Leave their screen alone and say so. "
    "Only when they ask for it again, call `computer_screen(ask_permission=true)` first."
)
LOCKED = "This computer's screen is locked, so its screen cannot be used until the person unlocks it."

def screen_locked():
    try:
        obj = bus.get_object('org.gnome.ScreenSaver', '/org/gnome/ScreenSaver', introspect=False)
        return bool(dbus.Interface(obj, 'org.gnome.ScreenSaver').GetActive(timeout=2))
    except Exception:
        return False

class DirectRemote:
    """GNOME's compositor service behind the portal's own method names. It has no dialog, so it is used only
    when the person chose that. GNOME still shows its sharing mark in the top bar, and pressing it ends this."""
    BASE = 'org.gnome.Mutter.'

    def __init__(self):
        self.session = self.obj = self.path = self.node = None
        self.size = (0, 0)

    def start(self):
        def service(kind):
            obj = bus.get_object(self.BASE + kind, '/org/gnome/Mutter/' + kind, introspect=False)
            return dbus.Interface(obj, self.BASE + kind)
        def at(kind, path):
            return bus.get_object(self.BASE + kind.split('.')[0], path, introspect=False)
        dc = bus.get_object('org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig', introspect=False)
        _serial, _monitors, logical, _props = dbus.Interface(dc, 'org.gnome.Mutter.DisplayConfig').GetCurrentState()
        main = next((m for m in logical if bool(m[4])), logical[0])
        path = service('RemoteDesktop').CreateSession()
        obj = self.obj = at('RemoteDesktop', path)
        self.session = dbus.Interface(obj, self.BASE + 'RemoteDesktop.Session')
        try:
            sid = dbus.Interface(obj, 'org.freedesktop.DBus.Properties').Get(self.BASE + 'RemoteDesktop.Session', 'SessionId')
            cast_path = service('ScreenCast').CreateSession({'remote-desktop-session-id': dbus.String(str(sid), variant_level=1)})
            cast = dbus.Interface(at('ScreenCast', cast_path), self.BASE + 'ScreenCast.Session')
            self.path = cast.RecordMonitor(str(main[5][0][0]), {'cursor-mode': dbus.UInt32(1, variant_level=1)})
            stream = at('ScreenCast', self.path)
            loop = GLib.MainLoop()
            def added(node):
                self.node = int(node)
                loop.quit()
            sig = dbus.Interface(stream, self.BASE + 'ScreenCast.Stream').connect_to_signal('PipeWireStreamAdded', added)
            timer = GLib.timeout_add_seconds(8, loop.quit)
            self.session.Start()
            if self.node is None:
                loop.run()
            sig.remove()
            if self.node is None:
                raise RuntimeError('GNOME started no picture of the screen')
            GLib.source_remove(timer)
            params = dbus.Interface(stream, 'org.freedesktop.DBus.Properties').Get(self.BASE + 'ScreenCast.Stream', 'Parameters')
            self.size = tuple(int(x) for x in params.get('size', (0, 0)))
        except Exception:
            self.close()
            raise

    def close(self):
        try:
            self.session.Stop()
        except Exception:
            pass

    def ended(self):
        """Why GNOME ended this session, or None while it runs."""
        global stopped_by_person
        try:
            dbus.Interface(self.obj, 'org.freedesktop.DBus.Properties').Get(self.BASE + 'RemoteDesktop.Session', 'SessionId', timeout=3)
            return None
        except dbus.DBusException as exc:
            # Only a session that is gone while GNOME itself answers was ended on purpose.
            gone = exc.get_dbus_name().rsplit('.', 1)[-1] in ('UnknownObject', 'UnknownMethod', 'UnknownInterface')
        drop_session()
        if screen_locked():
            return LOCKED
        stopped_by_person = gone
        return STOPPED if gone else 'GNOME ended screen control. Try once more.'

    def call(self, name, *args):
        try:
            getattr(self.session, name)(*args)
        except dbus.DBusException as exc:
            raise RuntimeError(self.ended() or exc.get_dbus_message())

    def NotifyPointerMotionAbsolute(self, _s, _o, _stream, x, y):
        self.call('NotifyPointerMotionAbsolute', dbus.String(self.path), x, y)

    def NotifyPointerButton(self, _s, _o, button, state):
        self.call('NotifyPointerButton', button, dbus.Boolean(bool(state)))

    def NotifyPointerAxisDiscrete(self, _s, _o, axis, steps):
        self.call('NotifyPointerAxisDiscrete', axis, steps)

    def NotifyKeyboardKeycode(self, _s, _o, code, state):
        self.call('NotifyKeyboardKeycode', dbus.UInt32(int(code)), dbus.Boolean(bool(state)))

    def NotifyKeyboardKeysym(self, _s, _o, sym, state):
        self.call('NotifyKeyboardKeysym', dbus.UInt32(int(sym)), dbus.Boolean(bool(state)))

def connect_direct():
    """None where this desktop has no such service; the portal is asked then."""
    global rd, session_handle, stream_id, stream_w, stream_h, cur_x, cur_y
    direct = DirectRemote()
    try:
        direct.start()
    except Exception as exc:
        print(f'wayland: no direct control, asking the portal: {exc}', file=sys.stderr)
        return None
    _pw_grabber.stop()
    rd = direct
    session_handle, stream_id = 'direct', dbus.UInt32(direct.node)
    stream_w, stream_h = direct.size
    cur_x, cur_y = stream_w / 2.0, stream_h / 2.0
    return {'ok': True, 'connected': True, 'stream': direct.node, 'width': stream_w, 'height': stream_h}

def drop_session():
    global session_handle, stream_id
    _pw_grabber.stop()
    if isinstance(rd, DirectRemote):
        rd.close()
    elif session_handle is not None:
        close_portal_session(str(session_handle))
    session_handle = stream_id = None

def may_connect():
    return DIRECT or load_saved() is not None

def open_pipewire_fd(session_path):
    """Borrow the already-approved screencast node on the same D-Bus connection.
    Must use `bus` (the SessionBus that created `session_path`) — a separate Gio
    bus connection has a different unique sender name and is rejected by the portal.
    A direct session has no fd of its own (-1): its picture is on the person's PipeWire."""
    if isinstance(rd, DirectRemote):
        return -1
    ufd = sc.OpenPipeWireRemote(
        dbus.ObjectPath(str(session_path)),
        dbus.Dictionary({}, signature='sv'),
    )
    return ufd.take()

class PipeWireGrabber:
    """Persistent GStreamer PipeWire appsink for ~2ms damage-driven silent screen grabs."""
    IDLE_PAUSE_SECS = 15.0

    def __init__(self):
        self._lock = threading.RLock()
        self.pipeline = None
        self.sink = None
        self.session_path = None
        self.node_id = None
        self.last_sample = None
        self._paused = False
        self._last_grab = 0.0
        self._idle_timer = None

    def _cancel_idle_timer(self):
        timer = self._idle_timer
        self._idle_timer = None
        if timer is not None:
            try:
                timer.cancel()
            except Exception:
                pass

    def _arm_idle_timer(self):
        self._cancel_idle_timer()
        timer = threading.Timer(self.IDLE_PAUSE_SECS, self._pause_if_idle)
        timer.daemon = True
        self._idle_timer = timer
        timer.start()

    def _pause_if_idle(self):
        with self._lock:
            if self.pipeline is None or self._paused:
                return
            if (time.monotonic() - self._last_grab) < (self.IDLE_PAUSE_SECS - 0.5):
                return
            try:
                from gi.repository import Gst
                self.pipeline.set_state(Gst.State.PAUSED)
                self._paused = True
                self.last_sample = None
            except Exception:
                pass

    def stop(self):
        with self._lock:
            self._cancel_idle_timer()
            self._paused = False
            self.last_sample = None
            self.sink = None
            if self.pipeline is not None:
                try:
                    # Without this import the stop failed silently, and letting go of a running pipeline
                    # crashed the helper on every reconnect.
                    from gi.repository import Gst
                    self.pipeline.set_state(Gst.State.NULL)
                except Exception:
                    pass
                self.pipeline = None
            self.session_path = None
            self.node_id = None

    def _ensure(self, sess_path, node_id):
        from gi.repository import Gst
        global _gst_inited
        if not _gst_inited:
            Gst.init(None)
            _gst_inited = True
        sess_s = str(sess_path)
        nid = int(node_id)
        if self.pipeline is not None and self.session_path == sess_s and self.node_id == nid:
            bus_g = self.pipeline.get_bus()
            if bus_g and bus_g.pop_filtered(Gst.MessageType.ERROR | Gst.MessageType.EOS):
                self.stop()
            else:
                if self._paused:
                    ret = self.pipeline.set_state(Gst.State.PLAYING)
                    if ret == Gst.StateChangeReturn.FAILURE:
                        self.stop()
                    else:
                        self._paused = False
                        first = self.sink.emit('try-pull-sample', 2 * Gst.SECOND)
                        if first is not None:
                            self.last_sample = first
                        return True
                else:
                    return False
        self.stop()
        fd = open_pipewire_fd(sess_path)
        pipeline = Gst.Pipeline.new('tm-persistent-pw')
        src = Gst.ElementFactory.make('pipewiresrc', 'src')
        conv = Gst.ElementFactory.make('videoconvert', 'conv')
        capsf = Gst.ElementFactory.make('capsfilter', 'capsf')
        sink = Gst.ElementFactory.make('appsink', 'sink')
        if not all((src, conv, capsf, sink)):
            try:
                os.close(int(fd))
            except Exception:
                pass
            raise RuntimeError('missing GStreamer appsink elements')
        capsf.set_property('caps', Gst.Caps.from_string('video/x-raw,format=BGRx'))
        src.set_property('path', str(nid))
        src.set_property('do-timestamp', True)
        sink.set_property('emit-signals', False)
        sink.set_property('sync', False)
        sink.set_property('max-buffers', 1)
        sink.set_property('drop', True)
        sink.set_property('enable-last-sample', True)
        for el in (src, conv, capsf, sink):
            pipeline.add(el)
        if not (src.link(conv) and conv.link(capsf) and capsf.link(sink)):
            pipeline.set_state(Gst.State.NULL)
            try:
                os.close(int(fd))
            except Exception:
                pass
            raise RuntimeError('failed to link persistent PipeWire pipeline')
        if int(fd) >= 0:
            src.set_property('fd', int(fd))
        ret = pipeline.set_state(Gst.State.PLAYING)
        if ret == Gst.StateChangeReturn.FAILURE:
            pipeline.set_state(Gst.State.NULL)
            raise RuntimeError('pipewiresrc failed to enter PLAYING state')
        self.pipeline = pipeline
        self.sink = sink
        self.session_path = sess_s
        self.node_id = nid
        self._paused = False
        first = sink.emit('try-pull-sample', 3 * Gst.SECOND)
        if first is not None:
            self.last_sample = first
        return True

    def grab(self, sess_path, node_id, out_path, fmt='ppm', wait_ms=0):
        from gi.repository import Gst
        from PIL import Image
        with self._lock:
            self._cancel_idle_timer()
            was_new = self._ensure(sess_path, node_id)
            pulled = None
            for _ in range(4):
                s = self.sink.emit('try-pull-sample', 0)
                if s is None:
                    break
                pulled = s
            if pulled is None and not was_new and wait_ms > 0:
                pulled = self.sink.emit('try-pull-sample', int(wait_ms) * Gst.MSECOND)
            if pulled is not None:
                self.last_sample = pulled
            sample = pulled or self.last_sample or self.sink.get_property('last-sample')
            if sample is None:
                raise RuntimeError('no PipeWire sample available')
            caps = sample.get_caps()
            st = caps.get_structure(0) if caps else None
            w = int(st.get_value('width')) if st else 0
            h = int(st.get_value('height')) if st else 0
            buf = sample.get_buffer()
            if not buf or w <= 0 or h <= 0:
                raise RuntimeError('invalid PipeWire sample buffer')
            ok, mapinfo = buf.map(Gst.MapFlags.READ)
            if not ok:
                raise RuntimeError('failed to map PipeWire buffer')
            try:
                stride = max(w * 4, len(mapinfo.data) // h)
                img = Image.frombuffer('RGB', (w, h), mapinfo.data, 'raw', 'BGRX', stride, 1)
                if fmt == 'ppm':
                    img.save(out_path, format='PPM')
                else:
                    img.save(out_path, format='PNG', compress_level=1)
            finally:
                buf.unmap(mapinfo)
            self._last_grab = time.monotonic()
            self._arm_idle_timer()
            return w, h

_pw_grabber = PipeWireGrabber()
_pw_action_ts = 0.0

def grab_pipewire_frame(fd, node_id, out_path):
    from gi.repository import Gst
    global _gst_inited
    if not _gst_inited:
        Gst.init(None)
        _gst_inited = True
    pipeline = Gst.Pipeline.new('tm-silent-shot')
    src = Gst.ElementFactory.make('pipewiresrc', 'src')
    conv = Gst.ElementFactory.make('videoconvert', 'conv')
    enc = Gst.ElementFactory.make('pngenc', 'enc')
    sink = Gst.ElementFactory.make('filesink', 'sink')
    if not all((src, conv, enc, sink)):
        try:
            os.close(int(fd))
        except Exception:
            pass
        return False, 'missing GStreamer plugins (pipewiresrc/videoconvert/pngenc/filesink)'
    src.set_property('path', str(int(node_id)))
    src.set_property('num-buffers', 1)
    try:
        enc.set_property('compression-level', 1)
    except Exception:
        pass
    sink.set_property('location', out_path)
    for el in (src, conv, enc, sink):
        pipeline.add(el)
    if not (src.link(conv) and conv.link(enc) and enc.link(sink)):
        pipeline.set_state(Gst.State.NULL)
        try:
            os.close(int(fd))
        except Exception:
            pass
        return False, 'failed to link GStreamer pipeline'
    # Hand ownership of fd to pipewiresrc (`pw_context_connect_fd` closes it on NULL).
    if int(fd) >= 0:
        src.set_property('fd', int(fd))
    ret = pipeline.set_state(Gst.State.PLAYING)
    if ret == Gst.StateChangeReturn.FAILURE:
        pipeline.set_state(Gst.State.NULL)
        return False, 'pipewiresrc failed to enter PLAYING state'
    bus_g = pipeline.get_bus()
    msg = bus_g.timed_pop_filtered(5 * Gst.SECOND, Gst.MessageType.EOS | Gst.MessageType.ERROR)
    err_detail = ''
    if msg is None:
        err_detail = 'timed out waiting for PipeWire frame'
    elif msg.type == Gst.MessageType.ERROR:
        err, _dbg = msg.parse_error()
        err_detail = str(err)
    pipeline.set_state(Gst.State.NULL)
    ok = bool(msg and msg.type == Gst.MessageType.EOS and os.path.isfile(out_path) and os.path.getsize(out_path) > 64)
    if not ok and not err_detail:
        err_detail = 'empty PNG frame from PipeWire stream'
    return ok, err_detail

def take_portal_screenshot(fmt='png', wait_ms=0):
    # org.freedesktop.portal.Screenshot on GNOME calls gnome-shell with flash=true,
    # which paints a white blink and plays the camera shutter. Never use it.
    # Frames come from the screencast the user already approved for cursor control.
    global session_handle, stream_id
    if session_handle is None or stream_id is None:
        if may_connect():
            res = connect()
            if not res.get('ok'):
                return {'ok': False, 'error': res.get('error') or 'Wayland session is not connected'}
        else:
            return {'ok': False, 'error': NEEDS_APPROVAL}
    # Never minimize or shift the user's window automatically during screen capture.
    if os.environ.get('TASKMASTER_LOWER_OWN_CHAT') == '1':
        lower_own_chat()
    tmp_dir = '/dev/shm' if os.path.isdir('/dev/shm') else '/tmp'
    use_ppm = fmt == 'ppm'
    ext = 'ppm' if use_ppm else 'png'
    out = f"{tmp_dir}/tm-silent-{os.getpid()}-{time.time_ns()}.{ext}"
    recent_act = (time.time() - _pw_action_ts) < 0.35
    eff_wait = int(wait_ms) if (recent_act and wait_ms > 0) else 0
    last_err = 'silent screen grab failed'
    for attempt in range(2):
        try:
            w, h = _pw_grabber.grab(session_handle, stream_id, out, fmt=('ppm' if use_ppm else 'png'), wait_ms=eff_wait)
            return {'ok': True, 'path': out, 'format': ext, 'width': w, 'height': h}
        except Exception:
            _pw_grabber.stop()
        # Fallback to single-shot PNG pipeline if persistent appsink / PIL failed.
        png_out = out if ext == 'png' else f"{tmp_dir}/tm-silent-{os.getpid()}-{time.time_ns()}.png"
        try:
            fd = open_pipewire_fd(session_handle)
            ok, detail = grab_pipewire_frame(fd, stream_id, png_out)
            if ok:
                return {'ok': True, 'path': png_out, 'format': 'png'}
            last_err = f'silent screen grab failed: {detail}'
        except Exception as exc:
            last_err = f'silent screen grab failed: {exc}'
        for p in (out, png_out):
            try:
                if os.path.exists(p):
                    os.remove(p)
            except Exception:
                pass
        if attempt == 0 and may_connect():
            drop_session()
            res = connect()
            if res.get('ok'):
                continue
        break
    return {'ok': False, 'error': last_err}

_SKIP_ATSPI_APPS = frozenset((
    'gnome-shell', 'taskmaster-desktop', 'update-notifier', 'ibus-extension-gtk3', 'gjs',
))
_OWN_APP_NAMES = frozenset(('taskmaster-desktop', 'taskmaster'))
_capture_note = ''

_BROWSER_OR_IDE_APPS = (
    'google-chrome', 'google chrome', 'chromium', 'chromium-browser',
    'firefox', 'brave', 'microsoft edge', 't3code', 'code', 'cursor',
)

def _is_own_window(aname, title):
    an = (aname or '').strip().lower()
    tn = (title or '').strip().lower()
    if an in _OWN_APP_NAMES or an.startswith('taskmaster'):
        return True
    # Never minimize the user's browser or editor just because a tab/workspace title starts with "Taskmaster".
    if any(b in an for b in _BROWSER_OR_IDE_APPS):
        return False
    return tn == 'taskmaster' or tn.startswith('taskmaster ')

def own_window_nodes():
    """Taskmaster's own top-level windows, including ones the agent window list skips."""
    try:
        Atspi, desk = _atspi_desktop()
    except Exception:
        return []
    found = []
    n_apps = desk.get_child_count()
    for i in range(n_apps):
        app = desk.get_child_at_index(i)
        if not app:
            continue
        aname = (app.get_name() or '').strip()
        n_wins = min(6, app.get_child_count())
        for j in range(n_wins):
            win = app.get_child_at_index(j)
            if not win:
                continue
            title = (win.get_name() or '').strip()
            if not _is_own_window(aname, title):
                continue
            try:
                states = [s.value_nick for s in win.get_state_set().get_states()]
            except Exception:
                states = []
            found.append({
                'app': aname,
                'title': title,
                'active': ('active' in states) or ('focused' in states),
                '_node': win,
            })
    return found

def _grab_focus(node):
    try:
        comp = node.get_component_iface()
        if comp is not None and comp.grab_focus():
            return True
    except Exception:
        return False
    return False

def lower_own_chat():
    """Minimize Taskmaster when it is the focused window.

    GNOME's default minimize chord is Super+h (`org.gnome.desktop.wm.keybindings minimize`).
    It is sent only when Taskmaster itself is focused, so another app is never minimized.
    """
    global _capture_note
    _capture_note = ''
    if session_handle is None:
        return
    focused = [w for w in own_window_nodes() if w['active']]
    if not focused:
        return
    if not press_evdev_chord(['super', 'h']):
        _capture_note = "Taskmaster's own chat is the focused window. This frame may be that chat, not the desktop."
        return
    time.sleep(0.16)
    if any(w['active'] for w in own_window_nodes()):
        _capture_note = "Taskmaster's own chat is still the focused window. This frame is that chat, not the desktop. Switch to the target app before clicking."
    else:
        _capture_note = "Taskmaster's own chat was minimized so this frame is the desktop."
_TERMINAL_APPS = frozenset((
    'gnome-terminal', 'gnome-terminal-server', 'kgx', 'kitty', 'alacritty', 'wezterm', 'tilix', 'konsole',
))
_scale_cache = {'ts': 0.0, 'scale': 1.0}

def get_logical_scale():
    """Return GNOME Mutter primary monitor logical scale (e.g. 1.0, 1.25, 1.5, 2.0), cached 5s."""
    now = time.time()
    if (now - _scale_cache['ts']) < 5.0:
        return _scale_cache['scale']
    scale = 1.0
    try:
        dc = bus.get_object('org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig')
        iface = dbus.Interface(dc, 'org.gnome.Mutter.DisplayConfig')
        _serial, _monitors, logical_monitors, _props = iface.GetCurrentState()
        for lm in logical_monitors:
            if bool(lm[4]):
                scale = max(0.5, float(lm[2]))
                break
        else:
            if logical_monitors:
                scale = max(0.5, float(logical_monitors[0][2]))
    except Exception:
        scale = 1.0
    _scale_cache['ts'] = now
    _scale_cache['scale'] = scale
    return scale

def _atspi_desktop():
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    return Atspi, Atspi.get_desktop(0)

def _app_matches(hint, aname, wname):
    if not hint:
        return False
    h = hint.strip().lower()
    aliases = [h]
    if h in ('chrome', 'google-chrome', 'chromium', 'browser'):
        aliases.extend(['chrome', 'google chrome', 'chromium'])
    elif h in ('vscode', 'vs code', 'code'):
        aliases.extend(['code', 'visual studio code'])
    elif h in ('files', 'nautilus'):
        aliases.extend(['files', 'nautilus', 'org.gnome.nautilus'])
    elif h in ('terminal', 'gnome-terminal'):
        aliases.extend(['terminal', 'gnome-terminal', 'kgx'])
    an = (aname or '').lower()
    wn = (wname or '').lower()
    return any(a in an or a in wn for a in aliases)

def list_atspi_windows():
    """Return visible top-level windows across Wayland & XWayland via AT-SPI2 (~20ms)."""
    try:
        Atspi, desk = _atspi_desktop()
        full_w = stream_w or 1920
        full_h = stream_h or 1080
        out = []
        n_apps = desk.get_child_count()
        for i in range(n_apps):
            app = desk.get_child_at_index(i)
            if not app:
                continue
            aname = (app.get_name() or '').strip()
            alow = aname.lower()
            if alow in _SKIP_ATSPI_APPS:
                continue
            n_wins = min(6, app.get_child_count())
            for j in range(n_wins):
                win = app.get_child_at_index(j)
                if not win:
                    continue
                comp = win.get_component_iface()
                if not comp:
                    continue
                ext = comp.get_extents(Atspi.CoordType.SCREEN)
                if ext.width < 120 or ext.height < 120:
                    continue
                states = [s.value_nick for s in win.get_state_set().get_states()]
                title = (win.get_name() or '').strip()
                disp_app = aname or alow
                if alow in ('chromium', 'electron') and title:
                    tlow = title.lower()
                    for known in ('spotify', 'discord', 'slack', 'obsidian', 'notion', 'whatsapp', 'telegram', 'cursor', 'visual studio code', 't3code'):
                        if known in tlow:
                            disp_app = known.title()
                            break
                rect_t = (disp_app.lower(), title, ext.x, ext.y, ext.width, ext.height)
                out.append({
                    'app': disp_app,
                    'title': title,
                    'active': ('active' in states),
                    'x': int(ext.x),
                    'y': int(ext.y),
                    'w': int(ext.width),
                    'h': int(ext.height),
                    'maximized': is_rect_maximized(rect_t, full_w, full_h),
                    '_node': win,
                })
        return out
    except Exception:
        return []

def get_active_window_rect(app_hint=''):
    """Query GNOME AT-SPI2 for the active (or matching app) top-level window geometry (~20ms)."""
    wins = list_atspi_windows()
    fallback = None
    for w in wins:
        info = (w['app'].lower(), w['title'], w['x'], w['y'], w['w'], w['h'])
        if w['active']:
            return info
        if app_hint and _app_matches(app_hint, w['app'], w['title']):
            if fallback is None or (w['w'] * w['h'] > fallback[4] * fallback[5]):
                fallback = info
    return fallback

def active_window_summary():
    wins = list_atspi_windows()
    if not wins:
        return ''
    active = next((w for w in wins if w['active']), None)
    parts = []
    if active:
        mx = ' [maximized]' if active['maximized'] else ''
        title = active['title'][:64]
        parts.append(f"Active window: {active['app']} — \"{title}\"{mx}")
    others = [
        f"{w['app']}" + (f" ({w['title'][:28]})" if w['title'] else '')
        for w in wins if not w['active']
    ][:5]
    if others:
        parts.append('Open windows: ' + ', '.join(others))
    if _capture_note:
        parts.append(_capture_note)
    return ' | '.join(parts)

_INTERACTIVE_ROLES = frozenset((
    'push button', 'toggle button', 'radio button', 'check box',
    'menu item', 'check menu item', 'radio menu item', 'page tab',
    'combo box', 'link', 'entry', 'text', 'password text',
    'spin button', 'slider', 'switch', 'list item', 'tab',
))

def collect_atspi_ui_tree(app_hint='', limit=65):
    """Walk the active (or matching) window's AT-SPI2 tree for interactive controls (~25-60ms)."""
    wins = list_atspi_windows()
    if not wins:
        return None, []
    target = None
    if app_hint:
        target = next((w for w in wins if w['active'] and _app_matches(app_hint, w['app'], w['title'])), None)
        if target is None:
            target = next((w for w in wins if _app_matches(app_hint, w['app'], w['title'])), None)
    if target is None:
        target = next((w for w in wins if w['active']), wins[0])
    try:
        Atspi, _ = _atspi_desktop()
    except Exception:
        return target, []
    full_w = float(stream_w or 1920)
    full_h = float(stream_h or 1080)
    scale = get_logical_scale()
    stack = [(target['_node'], 0)]
    visited = 0
    seen_coords = set()
    items = []
    while stack and visited < 450 and len(items) < limit:
        node, depth = stack.pop()
        if node is None:
            continue
        visited += 1
        try:
            role = (node.get_role_name() or '').lower()
            name = (node.get_name() or '').strip()
            if role in _INTERACTIVE_ROLES and (name or role in ('entry', 'text', 'password text', 'combo box')):
                st_set = node.get_state_set()
                states = [s.value_nick for s in st_set.get_states()] if st_set else []
                if 'showing' in states or 'visible' in states:
                    comp = node.get_component_iface()
                    if comp:
                        ext = comp.get_extents(Atspi.CoordType.SCREEN)
                        if ext.width >= 6 and ext.height >= 6:
                            px = int(round((ext.x + ext.width / 2.0) * scale))
                            py = int(round((ext.y + ext.height / 2.0) * scale))
                            if 0 <= px < int(full_w) and 0 <= py < int(full_h):
                                key = (px // 10, py // 10, name[:20].lower())
                                if key not in seen_coords:
                                    seen_coords.add(key)
                                    nx = max(0, min(999, int(round((px / full_w) * 1000.0))))
                                    ny = max(0, min(999, int(round((py / full_h) * 1000.0))))
                                    items.append({
                                        'role': role,
                                        'name': name[:60],
                                        'px': px,
                                        'py': py,
                                        'nx': nx,
                                        'ny': ny,
                                        'focused': ('focused' in states),
                                    })
            if depth < 14:
                n_ch = min(45, node.get_child_count())
                for idx in range(n_ch - 1, -1, -1):
                    ch = node.get_child_at_index(idx)
                    if ch is not None:
                        stack.append((ch, depth + 1))
        except Exception:
            continue
    return target, items

def find_atspi_element(query, app_hint=''):
    q = (query or '').strip().lower()
    if not q:
        return []
    _target, items = collect_atspi_ui_tree(app_hint=app_hint, limit=100)
    hits = []
    for it in items:
        nm = it['name'].lower()
        if not nm:
            continue
        if nm == q:
            score = 0
        elif nm.startswith(q):
            score = 1
        elif q in nm:
            score = 2
        else:
            continue
        hits.append((score, it))
    hits.sort(key=lambda pair: (pair[0], pair[1]['ny'], pair[1]['nx']))
    return [pair[1] for pair in hits]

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
    time.sleep(0.20)
    rect2 = get_active_window_rect(app_hint)
    if rect2 is not None and is_rect_maximized(rect2, full_w, full_h):
        return f'maximized via Super+Up ({rect2[4]}x{rect2[5]})'
    # If tiling-assistant snapped to half-screen or missed, use GNOME's Alt+F10 maximize.
    if rect2 is not None:
        press_evdev_chord(['alt', 'f10'])
        time.sleep(0.18)
        rect3 = get_active_window_rect(app_hint)
        if rect3 is not None and is_rect_maximized(rect3, full_w, full_h):
            return f'maximized via Alt+F10 ({rect3[4]}x{rect3[5]})'
    return 'maximize attempted'

def _set_clipboard_bg(cmd_args, data_bytes):
    try:
        p = subprocess.Popen(
            cmd_args,
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        if p.stdin:
            p.stdin.write(data_bytes)
            p.stdin.close()
        return True
    except Exception:
        return False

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

    raw = text.encode('utf-8')
    copied = False
    if wl_copy:
        copied = _set_clipboard_bg([wl_copy], raw)
    elif xclip:
        copied = _set_clipboard_bg([xclip, '-i', '-selection', 'clipboard'], raw)
    if not copied:
        return False

    time.sleep(0.035)
    active = get_active_window_rect()
    in_terminal = bool(active and active[0] in _TERMINAL_APPS)
    chord = ['ctrl', 'shift', 'v'] if in_terminal else ['ctrl', 'v']
    ok = press_evdev_chord(chord)
    time.sleep(0.055)
    # Restore user's previous clipboard in background best-effort without blocking.
    if prev is not None:
        if wl_copy:
            _set_clipboard_bg([wl_copy], prev)
        elif xclip:
            _set_clipboard_bg([xclip, '-i', '-selection', 'clipboard'], prev)
    return ok

def portal_dialog_visible():
    try:
        Atspi, desk = _atspi_desktop()
    except Exception:
        return None
    try:
        for i in range(desk.get_child_count()):
            app = desk.get_child_at_index(i)
            if not app or (app.get_name() or '').strip() != 'xdg-desktop-portal-gnome':
                continue
            for j in range(min(10, app.get_child_count())):
                win = app.get_child_at_index(j)
                if not win or (win.get_name() or '').strip() != 'Remote Desktop':
                    continue
                states = [s.value_nick for s in win.get_state_set().get_states()]
                if 'showing' in states or 'visible' in states:
                    return True
        return False
    except Exception:
        return None

def call_portal(fn, handle_token, *args, timeout_sec=60, watch_dialog=False):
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
    watch_tid = None
    if watch_dialog:
        state = {'seen': False, 'gone_since': None}
        def check_dialog():
            vis = portal_dialog_visible()
            if vis is None:
                return True
            if vis:
                state['seen'] = True
                state['gone_since'] = None
            elif state['seen']:
                now = time.monotonic()
                if state['gone_since'] is None:
                    state['gone_since'] = now
                elif now - state['gone_since'] >= 1.5:
                    holder['code'] = -2
                    loop.quit()
            return True
        watch_tid = GLib.timeout_add(250, check_dialog)
    loop.run()
    for source in (tid, watch_tid):
        if source is not None:
            try:
                GLib.source_remove(source)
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

def load_saved():
    if not (TOKEN_PATH and os.path.isfile(TOKEN_PATH)):
        return None
    try:
        t = open(TOKEN_PATH, 'r').read().strip()
    except Exception:
        return None
    if not t:
        return None
    try:
        obj = json.loads(t)
        if isinstance(obj, dict) and obj.get('kind') == 'restore_data' and isinstance(obj.get('data'), dict):
            return obj
        if isinstance(obj, dict) and obj.get('kind') == 'restore_token':
            t = str(obj.get('token') or '')
    except Exception:
        pass
    # The portal refuses the whole session over a token that is not a UUID, so asking again is
    # the only way out of a damaged file. Older versions saved the bare token.
    try:
        return {'kind': 'restore_token', 'token': str(uuid.UUID(t))}
    except ValueError:
        return None

def save_saved(saved):
    if not TOKEN_PATH or not saved:
        return
    try:
        os.makedirs(os.path.dirname(TOKEN_PATH), exist_ok=True)
        with open(TOKEN_PATH, 'w') as f:
            json.dump(saved, f, separators=(',', ':'))
            f.write('\n')
        os.chmod(TOKEN_PATH, 0o600)
    except Exception:
        pass

def restore_data_to_json(value):
    try:
        provider, version, inner = value[0], value[1], value[2]
        creation, last_used, devices, clipboard, streams = inner[0], inner[1], inner[2], inner[3], inner[4]
        items = []
        for item in streams:
            sid, stype, data = item[0], item[1], item[2]
            if isinstance(data, dbus.Boolean):
                kind, payload = 'b', bool(data)
            elif isinstance(data, dbus.Struct):
                kind, payload = 'w', [str(data[0]), str(data[1])]
            else:
                kind, payload = 's', str(data)
            items.append([int(sid), int(stype), kind, payload])
        return {
            'provider': str(provider),
            'version': int(version),
            'creation': int(creation),
            'last_used': int(last_used),
            'devices': int(devices),
            'clipboard': bool(clipboard),
            'streams': items,
        }
    except Exception:
        return None

def restore_data_from_json(saved):
    try:
        j = saved['data']
        items = []
        for sid, stype, kind, payload in j.get('streams', []):
            if kind == 'b':
                data = dbus.Boolean(bool(payload), variant_level=1)
            elif kind == 'w':
                data = dbus.Struct((dbus.String(str(payload[0])), dbus.String(str(payload[1]))), signature='ss', variant_level=1)
            else:
                data = dbus.String(str(payload), variant_level=1)
            items.append(dbus.Struct((dbus.UInt32(int(sid)), dbus.UInt32(int(stype)), data), signature='uuv'))
        streams = dbus.Array(items, signature='(uuv)')
        inner = dbus.Struct((
            dbus.Int64(int(j.get('creation', 0))),
            dbus.Int64(int(j.get('last_used', 0))),
            dbus.UInt32(int(j.get('devices', 0))),
            dbus.Boolean(bool(j.get('clipboard', False))),
            streams,
        ), signature='xxuba(uuv)', variant_level=1)
        return dbus.Struct((dbus.String(str(j.get('provider', 'GNOME'))), dbus.UInt32(int(j.get('version', 1))), inner), signature='suv', variant_level=1)
    except Exception:
        return None

def close_portal_session(path):
    try:
        obj = bus.get_object('org.freedesktop.portal.Desktop', path)
        dbus.Interface(obj, 'org.freedesktop.portal.Session').Close()
    except Exception:
        pass

def connect(wait_sec=45):
    # A bot's tool call is given up after 60 seconds, so its dialog has to be answered before that.
    global session_handle, stream_id, stream_w, stream_h, cur_x, cur_y
    if session_handle is not None and stream_id is not None:
        return {'ok': True, 'connected': True, 'stream': int(stream_id), 'width': int(stream_w), 'height': int(stream_h)}

    if DIRECT:
        if stopped_by_person:
            return {'ok': False, 'error': STOPPED}
        if screen_locked():
            return {'ok': False, 'error': LOCKED}
        res = connect_direct()
        if res:
            return res
    ensure_portal()
    if not mend_portal():
        return {'ok': False, 'error': "This computer's screen sharing service offers no screens to any app, and restarting it did not help. The person has to log out and in again. Nothing they can click in a dialog fixes it."}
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
    saved = load_saved()
    if saved:
        if saved.get('kind') == 'restore_data':
            restored = restore_data_from_json(saved)
            if restored is not None:
                sel_opts['restore_data'] = restored
        elif saved.get('kind') == 'restore_token':
            sel_opts['restore_token'] = dbus.String(saved.get('token', ''))
    code, _ = call_portal(rd.SelectDevices, h_dev, dbus.ObjectPath(sh), sel_opts)
    if code != 0:
        close_portal_session(sh)
        return {'ok': False, 'error': f'SelectDevices failed (code={code})'}

    # NOTE: Do NOT pass `persist_mode` to ScreenCast.SelectSources on a combined
    # RemoteDesktop session — xdg-desktop-portal 1.18 segfaults when both set it.
    h_sc = f'h_sc_{tok_suffix}'
    sc_opts = {
        'handle_token': dbus.String(h_sc),
        'types': dbus.UInt32(1), # Monitor
        'multiple': dbus.Boolean(False),
        'cursor_mode': dbus.UInt32(cursor_mode()),
    }
    code, _ = call_portal(sc.SelectSources, h_sc, dbus.ObjectPath(sh), sc_opts)
    if code != 0:
        close_portal_session(sh)
        return {'ok': False, 'error': f'SelectSources failed (code={code})'}

    h_start = f'h_start_{tok_suffix}'
    code, res = call_portal(rd.Start, h_start, dbus.ObjectPath(sh), '', {
        'handle_token': dbus.String(h_start),
    }, timeout_sec=wait_sec, watch_dialog=True)
    if code != 0:
        close_portal_session(sh)
        if saved and TOKEN_PATH:
            try:
                os.remove(TOKEN_PATH)
            except Exception:
                pass
        if code == -2:
            return {'ok': False, 'error': 'The Remote Desktop dialog closed without a screen selected. Ask again, then click your display card, turn on "Allow Remote Interaction", then click Share.'}
        if code < 0:
            return {'ok': False, 'error': 'Timed out waiting for the Remote Desktop dialog. Ask again, then click your display card, turn on "Allow Remote Interaction", then click Share.'}
        return {'ok': False, 'error': 'Remote Desktop permission was cancelled or denied in the system dialog.'}

    restore = res.get('restore_data')
    encoded = restore_data_to_json(restore) if restore else None
    if encoded:
        save_saved({'kind': 'restore_data', 'data': encoded})
    else:
        new_tok = res.get('restore_token')
        if new_tok:
            save_saved({'kind': 'restore_token', 'token': str(new_tok)})
        elif saved:
            # The portal takes each token once, and gave no other: this one is spent.
            try:
                os.remove(TOKEN_PATH)
            except OSError:
                pass

    # Selecting a monitor is not enough on GNOME: the dialog's "Allow Remote
    # Interaction" switch defaults off, so Share can return devices=0 and the
    # session silently ignores pointer and keyboard events.
    devices = int(res.get('devices', 0) or 0)
    if (devices & 3) != 3:
        close_portal_session(sh)
        # GNOME gives a kept permission back as it was, without a dialog. Kept, this one would answer
        # every later request with "no control" and the person could never turn it on.
        if TOKEN_PATH and os.path.exists(TOKEN_PATH):
            os.remove(TOKEN_PATH)
        return {'ok': False, 'error': 'Screen sharing started without remote control. Ask again, then click your display card, turn on "Allow Remote Interaction", then click Share.'}

    _pw_grabber.stop()
    streams = res.get('streams', [])
    if not streams:
        close_portal_session(sh)
        return {'ok': False, 'error': 'Remote Desktop started with no monitor stream. Ask again, then click your display card, then click Share.'}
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
    'minus': 12, '-': 12, 'equal': 13, '=': 13, 'backspace': 14, 'tab': 15,
    'q': 16, 'w': 17, 'e': 18, 'r': 19, 't': 20, 'y': 21, 'u': 22, 'i': 23, 'o': 24, 'p': 25,
    'bracketleft': 26, '[': 26, 'bracketright': 27, ']': 27,
    'return': 28, 'enter': 28,
    'ctrl': 29, 'control': 29, 'control_l': 29,
    'a': 30, 's': 31, 'd': 32, 'f': 33, 'g': 34, 'h': 35, 'j': 36, 'k': 37, 'l': 38,
    'semicolon': 39, ';': 39, 'apostrophe': 40, "'": 40, 'grave': 41, '`': 41,
    'shift': 42, 'shift_l': 42,
    'backslash': 43, '\\': 43,
    'z': 44, 'x': 45, 'c': 46, 'v': 47, 'b': 48, 'n': 49, 'm': 50,
    'comma': 51, ',': 51, 'period': 52, '.': 52, 'slash': 53, '/': 53,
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
    expanded = []
    for p in parts:
        low = p.lower()
        if low in ('?', 'question'):
            if 'shift' not in [e for e in expanded]:
                expanded.append('shift')
            expanded.append('slash')
        else:
            expanded.append(low)
    codes = []
    for low in expanded:
        c = EVDEV_KEYCODES.get(low)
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
    'slash': 0x002f, 'question': 0x003f, 'period': 0x002e, 'comma': 0x002c,
    'semicolon': 0x003b, 'apostrophe': 0x0027, 'grave': 0x0060,
    'backslash': 0x005c, 'bracketleft': 0x005b, 'bracketright': 0x005d,
    'minus': 0x002d, 'equal': 0x003d,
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
    global _pw_action_ts, DIRECT, stopped_by_person
    cmd = req.get('cmd')
    if bool(req.get('direct')) != DIRECT:
        DIRECT = bool(req.get('direct'))
        # Turned off: the control taken without asking ends now, not at the next start.
        stopped_by_person = False
        if not DIRECT and isinstance(rd, DirectRemote):
            drop_session()
    if session_handle is not None and isinstance(rd, DirectRemote):
        why = rd.ended()
        if why and cmd not in ('status', 'connect'):
            return {'ok': False, 'error': why}
    if cmd == 'screenshot':
        fmt = str(req.get('format') or 'png').lower()
        wait_ms = int(req.get('wait_ms') or 0)
        return take_portal_screenshot(fmt=fmt, wait_ms=wait_ms)
    if cmd == 'windows':
        wins = list_atspi_windows()
        if not wins:
            return {'ok': True, 'result': 'No desktop windows detected via AT-SPI2.'}
        lines = []
        for w in wins:
            tag = '[ACTIVE] ' if w['active'] else ''
            mx = ' [maximized]' if w['maximized'] else ''
            lines.append(f"{tag}{w['app']} — {w['title']} ({w['w']}x{w['h']}){mx}")
        return {'ok': True, 'result': '\n'.join(lines)}
    if cmd == 'active_window':
        return {'ok': True, 'result': active_window_summary()}
    if cmd == 'cursor_pos':
        aw = active_window_summary()
        suffix = f' | {aw}' if aw else ''
        return {'ok': True, 'result': f'x:{int(cur_x)} y:{int(cur_y)} (Wayland){suffix}'}
    if cmd == 'ui_tree':
        app_hint = str(req.get('app', '') or req.get('title', '')).strip()
        limit = max(10, min(100, int(req.get('limit', 65))))
        target, items = collect_atspi_ui_tree(app_hint=app_hint, limit=limit)
        if target is None:
            return {'ok': False, 'error': 'No active desktop window accessible via AT-SPI2.'}
        if not items:
            return {
                'ok': True,
                'result': f"Window `{target['app']}` ({target['title'][:50]}) exposes no interactive AT-SPI2 subtree (e.g. Chromium without accessibility flag or canvas app); use `computer_screen` / `click_text`.",
            }
        lines = [f"UI controls for {target['app']} — \"{target['title'][:60]}\" (0–1000 normalized coords):"]
        for it in items:
            foc = ' [focused]' if it['focused'] else ''
            lines.append(f"• [{it['role']}] \"{it['name']}\" ({it['nx']}, {it['ny']}){foc}")
        return {'ok': True, 'result': '\n'.join(lines)}
    if cmd == 'find_ui':
        query = str(req.get('text', '')).strip()
        app_hint = str(req.get('app', '')).strip()
        hits = find_atspi_element(query, app_hint=app_hint)
        return {'ok': True, 'matches': hits}
    if cmd == 'inspect_point':
        nx = float(req.get('nx', 500))
        ny = float(req.get('ny', 500))
        target, items = collect_atspi_ui_tree(limit=100)
        best = None
        best_dist = 1e9
        for it in items:
            d = ((it['nx'] - nx) ** 2 + (it['ny'] - ny) ** 2) ** 0.5
            if d < best_dist and d <= 90.0:
                best_dist = d
                best = dict(it)
                best['dist_norm'] = round(d, 1)
        return {'ok': True, 'window': target, 'nearest': best}
    if cmd == 'status':
        return {
            'ok': True,
            'connected': session_handle is not None and stream_id is not None,
            'width': stream_w,
            'height': stream_h,
            'scale': get_logical_scale(),
            'has_saved_token': may_connect(),
        }
    if cmd == 'connect':
        stopped_by_person = False
        return connect(int(req.get('wait_sec') or 45))
    if session_handle is None or stream_id is None:
        if may_connect():
            res = connect()
            if not res.get('ok'):
                return res
        else:
            return {'ok': False, 'error': NEEDS_APPROVAL}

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
        dy = int(req.get('delta_y', 0 if req.get('delta_x') is not None else 3))
        dx = int(req.get('delta_x', 0))
        if dy != 0:
            steps_y = max(-20, min(20, dy))
            rd.NotifyPointerAxisDiscrete(session_handle, {}, dbus.UInt32(0), dbus.Int32(steps_y))
        if dx != 0:
            steps_x = max(-20, min(20, dx))
            rd.NotifyPointerAxisDiscrete(session_handle, {}, dbus.UInt32(1), dbus.Int32(steps_x))
        return {'ok': True, 'result': f'scrolled dy={dy} dx={dx} via Wayland RemoteDesktop'}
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
    if cmd in ('switch_app', 'focus_window'):
        target = str(req.get('app') or req.get('title') or '').strip()
        if not target:
            return {'ok': False, 'error': '`app` or `title` is required'}
        maximize = bool(req.get('maximize', False))
        full_w = sw or stream_w or 1920
        full_h = sh or stream_h or 1080
        query_map = {
            'google chrome': 'chrome',
            'google-chrome': 'chrome',
            'chromium-browser': 'chromium',
            'vscode': 'code',
            'vs code': 'code',
            'visual studio code': 'code',
            'nautilus': 'files',
            'gnome-terminal-server': 'terminal',
        }
        def app_search_query(name):
            return query_map.get((name or '').strip().lower(), name)

        wins = list_atspi_windows()
        already_active = next((w for w in wins if w['active'] and _app_matches(target, w['app'], w['title'])), None)
        if already_active is not None:
            _grab_focus(already_active['_node'])
            max_note = ensure_maximized(target, full_w, full_h) if maximize else 'kept window geometry'
            return {
                'ok': True,
                'result': f"`{target}` is already active ({already_active['title'][:50]}; {max_note})",
            }

        match = next((w for w in wins if _app_matches(target, w['app'], w['title'])), None)
        if match is not None:
            if _grab_focus(match['_node']):
                time.sleep(0.12)
                wins = list_atspi_windows()
                now_active = next((w for w in wins if w['active'] and _app_matches(target, w['app'], w['title'])), None)
                if now_active is not None:
                    max_note = ensure_maximized(target, full_w, full_h) if maximize else 'kept window geometry'
                    return {
                        'ok': True,
                        'result': f"focused `{target}` ({now_active['title'][:50]}; {max_note})",
                    }
            # AT-SPI grab_focus alone is often ignored by GNOME Mutter on Wayland: activate
            # the window's application via Super launcher using the canonical app name (NEVER the
            # window title, which turns into a GNOME Google Search tab), then cycle same-app windows.
            search_app = app_search_query(match['app'] or target)
            press_evdev_chord(['super'])
            time.sleep(0.24)
            for ch in search_app:
                press_keysym(char_to_keysym(ch))
                time.sleep(0.004)
            time.sleep(0.18)
            press_evdev_chord(['return'])
            deadline = time.time() + 1.4
            time.sleep(0.22)
            while time.time() < deadline:
                cur_wins = list_atspi_windows()
                if any(w['active'] and _app_matches(match['app'], w['app'], w['title']) for w in cur_wins):
                    break
                time.sleep(0.07)
            if cmd == 'focus_window':
                for _ in range(4):
                    cur_wins = list_atspi_windows()
                    if any(w['active'] and _app_matches(target, w['app'], w['title']) for w in cur_wins):
                        break
                    press_evdev_chord(['alt', 'grave'])
                    time.sleep(0.18)
            max_note = ensure_maximized(match['app'] or target, full_w, full_h) if maximize else 'skipped'
            return {'ok': True, 'result': f"focused `{target}` via `{search_app}` ({max_note})"}

        # Never type an arbitrary window title into GNOME's Super launcher (that opens a web search!).
        if cmd == 'focus_window':
            open_summary = ', '.join(f"{w['app']} ({w['title'][:32]})" for w in wins[:5]) or 'none'
            return {
                'ok': False,
                'error': f"no open window matching `{target}` (open windows: {open_summary}). Use `switch_app` with an application name or `open_url`.",
            }

        search_q = app_search_query(target)
        # The shell search must not run while the chat window is in front.
        lower_own_chat()
        press_evdev_chord(['super'])
        time.sleep(0.24)
        for ch in search_q:
            press_keysym(char_to_keysym(ch))
            time.sleep(0.004)
        time.sleep(0.18)
        press_evdev_chord(['return'])
        deadline = time.time() + 1.8
        time.sleep(0.22)
        while time.time() < deadline:
            cur_wins = list_atspi_windows()
            if any(w['active'] and _app_matches(target, w['app'], w['title']) for w in cur_wins):
                break
            time.sleep(0.07)
        max_note = ensure_maximized(target, full_w, full_h) if maximize else 'skipped'
        return {'ok': True, 'result': f'switched to `{target}` via Super launcher ({max_note})'}
    return {'ok': False, 'error': f'unknown command `{cmd}`'}

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        resp = handle(req)
        if req.get('cmd') in ('move', 'click', 'drag', 'scroll', 'type', 'press', 'switch_app', 'focus_window'):
            _pw_action_ts = time.time()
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

pub fn record_screen_dims(w: u32, h: u32) {
    *crate::computer_use::screen_dims().lock().unwrap() = Some((w, h));
}

pub fn last_screen_dims() -> Option<(u32, u32)> {
    *crate::computer_use::screen_dims().lock().unwrap()
}

pub fn clear_screen_dims() {
    *crate::computer_use::screen_dims().lock().unwrap() = None;
}

/// Query GNOME Mutter's logical output scale factor when a Wayland helper is active or reachable.
pub fn logical_scale_factor() -> Option<f64> {
    if !is_wayland() {
        return None;
    }
    let resp = send_req(json!({ "cmd": "status" })).ok()?;
    resp.get("scale").and_then(Value::as_f64).filter(|&s| s.is_finite() && s > 0.0)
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

/// The person chose control of their screen without GNOME's dialog.
static DIRECT: AtomicBool = AtomicBool::new(false);

pub fn set_direct(on: bool) {
    // Read with every settings load, so it does nothing but when it changes.
    let was = DIRECT.swap(on, Ordering::Relaxed);
    if was && !on && HELPER.get().is_some_and(|h| h.lock().unwrap().is_some()) {
        let _ = send_req(json!({ "cmd": "status" }));
    }
}

fn may_connect() -> bool {
    DIRECT.load(Ordering::Relaxed) || token_path().is_some_and(|p| p.is_file())
}

fn send_req(mut req: Value) -> Result<Value> {
    req["direct"] = json!(DIRECT.load(Ordering::Relaxed));
    let slot = HELPER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if guard.is_none() {
        let mut cmd = Command::new("python3");
        cmd.args(["-u", "-c", HELPER_SCRIPT])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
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
        let has_saved = may_connect();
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

/// Opens GNOME's dialog unless a saved permission makes it unnecessary, and waits `wait_sec` for it.
pub fn connect(wait_sec: u32) -> Result<WaylandInputStatus> {
    if !is_wayland() {
        bail!("Not running in a Wayland session");
    }
    let resp = send_req(json!({ "cmd": "connect", "wait_sec": wait_sec }))?;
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
        has_saved_token: may_connect(),
    })
}

pub fn is_connected() -> bool {
    status().connected
}

/// Capture one Wayland frame from the approved screencast. Does not call the Screenshot
/// portal, which on GNOME flashes the display and plays the shutter.
pub fn capture_portal_screenshot() -> Result<Vec<u8>> {
    capture_portal_frame_fmt("png", 65)
}

/// Capture raw P6 PPM bytes via persistent PipeWire `appsink` (~3–5ms in `/dev/shm` RAM,
/// falling back to PNG bytes if `appsink` / PIL is unavailable).
pub fn capture_portal_frame_raw() -> Result<Vec<u8>> {
    capture_portal_frame_fmt("ppm", 65)
}

fn capture_portal_frame_fmt(fmt: &str, wait_ms: u64) -> Result<Vec<u8>> {
    let resp = send_req(json!({ "cmd": "screenshot", "format": fmt, "wait_ms": wait_ms }))?;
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

/// Return one-line active + open windows summary via AT-SPI2 when Wayland helper is active.
pub fn active_window_summary() -> Option<String> {
    if !is_wayland() {
        return None;
    }
    let has_running = HELPER.get_or_init(|| Mutex::new(None)).lock().unwrap().is_some();
    if !has_running {
        return None;
    }
    let resp = send_req(json!({ "cmd": "active_window" })).ok()?;
    let txt = resp.get("result").and_then(Value::as_str)?.trim();
    (!txt.is_empty()).then(|| txt.to_string())
}

/// Query tracked Wayland cursor position + active window summary from the live helper.
pub fn cursor_pos() -> Result<String> {
    let resp = send_req(json!({ "cmd": "cursor_pos" }))?;
    if resp.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        Ok(resp
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("x:0 y:0 (Wayland)")
            .to_string())
    } else {
        bail!("Wayland cursor position unavailable")
    }
}

/// Search interactive AT-SPI2 UI elements in the active window matching `query`.
pub fn find_ui_elements(query: &str, app_hint: Option<&str>) -> Result<Vec<Value>> {
    let resp = send_req(json!({
        "cmd": "find_ui",
        "text": query,
        "app": app_hint.unwrap_or(""),
    }))?;
    if resp.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        Ok(resp
            .get("matches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    } else {
        Ok(Vec::new())
    }
}

/// Inspect the nearest AT-SPI2 UI node near normalized `(nx, ny)` coordinates (0..1000).
pub fn inspect_at_point(nx: i64, ny: i64) -> Option<Value> {
    if !is_wayland() {
        return None;
    }
    let has_running = HELPER.get_or_init(|| Mutex::new(None)).lock().unwrap().is_some();
    if !has_running {
        return None;
    }
    send_req(json!({ "cmd": "inspect_point", "nx": nx, "ny": ny })).ok()
}

#[cfg(test)]
mod tests {
    use super::HELPER_SCRIPT;

    #[test]
    fn wayland_helper_uses_same_dbus_connection_and_never_uses_screenshot_portal() {
        assert!(HELPER_SCRIPT.contains("sc.OpenPipeWireRemote"));
        assert!(!HELPER_SCRIPT.contains("Gio.bus_get_sync"));
        assert!(!HELPER_SCRIPT.contains("iface.Screenshot"));
        assert!(!HELPER_SCRIPT.contains("dbus.Interface(portal, 'org.freedesktop.portal.Screenshot')"));
        assert!(HELPER_SCRIPT.contains("collect_atspi_ui_tree"));
        assert!(HELPER_SCRIPT.contains("def lower_own_chat"));
        assert!(HELPER_SCRIPT.contains("press_evdev_chord(['super', 'h'])"));
        assert!(HELPER_SCRIPT.contains("Taskmaster's own chat was minimized"));
        assert!(HELPER_SCRIPT.contains("_BROWSER_OR_IDE_APPS"));
        assert!(HELPER_SCRIPT.contains("'slash': 53, '/': 53"));
        assert!(HELPER_SCRIPT.contains("no open window matching"));
        assert!(HELPER_SCRIPT.contains("['alt', 'grave']"));
        assert!(HELPER_SCRIPT.contains("compression-level"));
        assert!(HELPER_SCRIPT.contains("PipeWireGrabber"));
        assert!(HELPER_SCRIPT.contains("appsink"));
        assert!(HELPER_SCRIPT.contains("'restore_data'"));
        assert!(HELPER_SCRIPT.contains("'cursor_mode': dbus.UInt32(cursor_mode())"));
        // The front of the portal can go on saying "no screens" after GNOME's part came back.
        assert!(HELPER_SCRIPT.contains("    ensure_portal()\n    if not mend_portal():"));
        assert!(HELPER_SCRIPT.contains("Allow Remote Interaction"));
        assert!(HELPER_SCRIPT.contains("devices = int(res.get('devices', 0) or 0)"));
        assert!(HELPER_SCRIPT.contains("portal_dialog_visible"));
        assert!(HELPER_SCRIPT.contains("watch_dialog=True"));
        assert!(HELPER_SCRIPT.contains("click your display card"));
    }

    /// A saved permission that is read back wrong locks the person's screen away for good.
    #[test]
    fn the_saved_permission_is_read_back_as_it_was_given() {
        let start = HELPER_SCRIPT.find("def load_saved():").unwrap();
        let end = HELPER_SCRIPT.find("def restore_data_to_json").unwrap();
        let script = format!(
            r#"import json, os, sys, tempfile, uuid
TOKEN_PATH = os.path.join(tempfile.mkdtemp(), 'token')
{}
def raw(text):
    with open(TOKEN_PATH, 'w') as f:
        f.write(text)
    return load_saved()
token = str(uuid.uuid4())
want = {{'kind': 'restore_token', 'token': token}}
save_saved(want)
assert load_saved() == want, load_saved()
assert raw(token + '\n') == want, 'older versions saved the bare token'
data = {{'kind': 'restore_data', 'data': {{'version': 1}}}}
save_saved(data)
assert load_saved() == data
for bad in ('', 'nonsense', '{{"kind":"restore_token"}}', '[1]'):
    assert raw(bad) is None, bad
os.remove(TOKEN_PATH)
os.rmdir(os.path.dirname(TOKEN_PATH))
"#,
            &HELPER_SCRIPT[start..end]
        );
        let Ok(out) = std::process::Command::new("python3").args(["-c", &script]).output() else {
            eprintln!("skipped: python3 is not installed");
            return;
        };
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// Without the dialog only when the person chose it, and a grant without control is not kept.
    #[test]
    fn control_without_asking_is_a_choice_and_a_useless_grant_is_forgotten() {
        assert!(!crate::computer_team::ComputerSettings::default().screen_without_asking);
        assert!(HELPER_SCRIPT.contains("\nDIRECT = False\n"));
        // Never after the person stopped the bot, and never behind a locked screen.
        let direct = &HELPER_SCRIPT[HELPER_SCRIPT.find("\n    if DIRECT:\n").unwrap()..];
        let ways = ["if stopped_by_person:", "if screen_locked():", "res = connect_direct()", "\n    ensure_portal()"].map(|w| direct.find(w).unwrap());
        assert!(ways.is_sorted(), "{ways:?}");
        let refused = &HELPER_SCRIPT[HELPER_SCRIPT.find("if (devices & 3) != 3:").unwrap()..];
        assert!(refused.find("os.remove(TOKEN_PATH)").unwrap() < refused.find("return {'ok': False").unwrap());
        // A pipeline let go while it runs takes the helper down with it.
        let stop = &HELPER_SCRIPT[HELPER_SCRIPT.find("    def stop(self):").unwrap()..];
        assert!(stop.find("from gi.repository import Gst").unwrap() < stop.find("set_state(Gst.State.NULL)").unwrap());
    }

    /// A grant belongs to one app. Without a name it is lost whenever Taskmaster is started another way.
    #[test]
    fn the_portal_is_told_who_is_asking_before_anything_else() {
        let ensure = &HELPER_SCRIPT[HELPER_SCRIPT.find("def ensure_portal():").unwrap()..];
        assert!(ensure.find("register_app()").unwrap() < ensure.find("bus.get_object(").unwrap());
        assert!(HELPER_SCRIPT.contains("APP_ID = 'Taskmaster'"), "the name of the launcher entry");
        // A bot's tool call ends at 60 seconds. A dialog that outlives it is answered to nobody.
        assert!(HELPER_SCRIPT.contains("def connect(wait_sec=45)"));
        assert!(HELPER_SCRIPT.contains("computer_screen(ask_permission=true)"));
    }
}
