"""What the person does in the apps on their own desktop, told by the apps over the accessibility bus.
One JSON line for each thing. Only listens. The content of a password field is never read."""
import json, os, signal, sys, threading, time
import gi
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi, GLib

SKIP = ('gnome-shell', 'taskmaster', 'mutter', 'ibus-', 'gjs', 'xdg-desktop-portal', 'update-notifier', 'gsd-', 'tm-overlay')
PRESS = ('push button', 'button', 'toggle button', 'menu item', 'check menu item', 'radio menu item', 'link', 'page tab', 'check box', 'radio button', 'switch', 'icon', 'table cell', 'list item', 'tree item', 'combo box')
_NON_EDITABLE_ROLES = frozenset((
    Atspi.Role.TERMINAL, Atspi.Role.LABEL, Atspi.Role.PANEL, Atspi.Role.FILLER,
    Atspi.Role.FRAME, Atspi.Role.MENU, Atspi.Role.MENU_ITEM, Atspi.Role.PUSH_BUTTON,
    Atspi.Role.SCROLL_BAR, Atspi.Role.STATUS_BAR, Atspi.Role.LIST_ITEM,
    Atspi.Role.TREE_ITEM, Atspi.Role.ICON, Atspi.Role.IMAGE, Atspi.Role.SEPARATOR,
    Atspi.Role.TOOL_BAR,
))
Atspi.set_timeout(200, 400)
last = {}
field = None
_text_debounce = {}


def say(**what):
    print(json.dumps(what), flush=True)


ours = {}


def is_ours(pid):
    """Taskmaster's own window and the light around the screen, by who started them."""
    if pid not in ours:
        at, found = pid, False
        for _ in range(12):
            try:
                stat = open(f'/proc/{at}/stat').read()
            except OSError:
                break
            if at == os.getppid() or stat[stat.index('(') + 1:].startswith(('taskmaster', 'tm-daemon')):
                found = True
                break
            at = int(stat[stat.rindex(')') + 2:].split()[1])
            if at <= 1:
                break
        ours[pid] = found
    return ours[pid]


def app_of(node):
    try:
        app = node.get_application()
        name = (app.get_name() or '').strip()
        if not name or name.lower().startswith(SKIP) or is_ours(app.get_process_id()):
            return None
        return name
    except Exception:
        return None


def called(node):
    """A thing's own name, or that of the label beside it."""
    try:
        name = (node.get_name() or '').strip()
        if not name:
            for rel in node.get_relation_set() or []:
                if rel.get_relation_type() == Atspi.RelationType.LABELLED_BY and rel.get_n_targets():
                    name = (rel.get_target(0).get_name() or '').strip()
        return (name or (node.get_description() or '').strip())[:160]
    except Exception:
        return ''


def close_field():
    """The words are told once, when the person is done with the field."""
    global field
    if not field:
        return
    node, app, name, secret, before = field
    field = None
    if secret:
        return say(kind='secret', app=app, name=name)
    try:
        t = node.get_text_iface()
        text = Atspi.Text.get_text(t, 0, min(2000, Atspi.Text.get_character_count(t))) or ''
    except Exception:
        text = ''
    text = text.replace('\ufffc', ' ').strip()
    if text and text != before:
        say(kind='type', app=app, name=name, text=text)


def on_event(event):
    global field
    try:
        node, kind = event.source, event.type
        if kind.startswith('object:text-changed'):
            if field and field[0] == node:
                return
            role_enum = node.get_role()
            if role_enum in _NON_EDITABLE_ROLES:
                return
            now = time.monotonic()
            prev_ts = _text_debounce.get(node, 0.0)
            if now - prev_ts < 0.15:
                return
            if len(_text_debounce) > 64:
                _text_debounce.clear()
            _text_debounce[node] = now
            state = node.get_state_set()
            is_pwd = role_enum == Atspi.Role.PASSWORD_TEXT
            if not state.contains(Atspi.StateType.FOCUSED) or not (state.contains(Atspi.StateType.EDITABLE) or is_pwd):
                return
            app = app_of(node)
            if not app:
                return
            close_field()
            field = (node, app, called(node), is_pwd, None)
            return
        app = app_of(node)
        if not app:
            return
        role = (node.get_role_name() or '').lower()
        if kind.startswith('window:activate'):
            close_field()
            title = (node.get_name() or '').strip()[:200]
            if last.get('window') != (app, title):
                last['window'] = (app, title)
                say(kind='open', app=app, title=title)
        elif event.detail1 and (kind.startswith('object:state-changed:armed') or kind.startswith('object:state-changed:pressed') or kind.startswith('object:state-changed:focused') or kind.startswith('object:state-changed:checked') or kind.startswith('object:state-changed:selected')):
            if field and field[0] != node and kind.endswith('focused'):
                close_field()
            name = called(node)
            if name and role in PRESS and last.get('press') != (app, role, name):
                last['press'] = (app, role, name)
                close_field()
                say(kind='press', app=app, role=role, name=name)
    except Exception:
        pass


def until_closed():
    sys.stdin.read()
    GLib.idle_add(finish)


def finish(*_):
    close_field()
    Atspi.event_quit()
    return False


listener = Atspi.EventListener.new(on_event)
for name in ('window:activate', 'object:text-changed', 'object:state-changed:focused', 'object:state-changed:armed', 'object:state-changed:pressed', 'object:state-changed:checked', 'object:state-changed:selected'):
    listener.register(name)
threading.Thread(target=until_closed, daemon=True).start()
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, finish)
say(kind='ready')
Atspi.event_main()
