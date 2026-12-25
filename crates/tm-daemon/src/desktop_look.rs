//! What an app on the person's own desktop shows, for the yes before a send and the check after.
//!
//! The window in front is read once over the accessibility bus. An app that says nothing there
//! (many Electron apps) is read off the screen instead, and only for the few words that were
//! typed. Nothing is stored. Cost: one read per desktop call that clicks or presses Enter.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::commit_gate::Commit;
use crate::outcome::PageView;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Node {
    pub role: String,
    /// Its text, or its name when it has none. Never the content of a password field.
    pub text: String,
    /// What the field is called.
    pub name: String,
    pub editable: bool,
    pub focused: bool,
    /// Left, top, width, height in screen pixels.
    pub rect: [f64; 4],
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Window {
    pub app: String,
    pub nodes: Vec<Node>,
}

const READ: &str = r#"
import json, sys, time
import gi
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi
Atspi.set_timeout(150, 400)
SKIP = ('gnome-shell', 'taskmaster', 'update-notifier', 'ibus-', 'gjs', 'xdg-desktop-portal')
end = time.time() + 0.6
desk = Atspi.get_desktop(0)
front = None
for i in range(desk.get_child_count()):
    app = desk.get_child_at_index(i)
    name = (app.get_name() or '').strip() if app else ''
    if not app or name.lower().startswith(SKIP):
        continue
    for j in range(min(8, app.get_child_count())):
        win = app.get_child_at_index(j)
        if win and win.get_state_set().contains(Atspi.StateType.ACTIVE):
            front = (name, win)
nodes = []
if front:
    stack = [front[1]]
    while stack and len(nodes) < 1500 and time.time() < end:
        n = stack.pop()
        try:
            st = n.get_state_set()
            role = n.get_role_name() or ''
            if st.contains(Atspi.StateType.SHOWING) or role in ('alert', 'notification'):
                name = (n.get_name() or '').strip()
                text = ''
                t = None if 'password' in role else n.get_text_iface()
                if t:
                    text = (Atspi.Text.get_text(t, 0, min(4000, Atspi.Text.get_character_count(t))) or '').replace('\ufffc', ' ').strip()
                if text or name:
                    c = n.get_component_iface()
                    e = c.get_extents(Atspi.CoordType.SCREEN) if c else None
                    nodes.append({'role': role, 'text': text or ('' if st.contains(Atspi.StateType.EDITABLE) else name), 'name': name[:200],
                                  'editable': st.contains(Atspi.StateType.EDITABLE), 'focused': st.contains(Atspi.StateType.FOCUSED),
                                  'rect': [e.x, e.y, e.width, e.height] if e else [0, 0, 0, 0]})
            for k in range(min(200, n.get_child_count()) - 1, -1, -1):
                ch = n.get_child_at_index(k)
                if ch:
                    stack.append(ch)
        except Exception:
            continue
print(json.dumps({'app': front[0] if front else '', 'nodes': nodes}))
"#;

/// The window in front. Blocking, at most a second and a half.
pub fn window() -> Option<Window> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mut child = Command::new("python3").args(["-I", "-c", READ]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut out, &mut text).ok().map(|_| text)
    });
    let end = Instant::now() + Duration::from_millis(1500);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let found: Window = serde_json::from_str(reader.join().ok()??.trim()).ok()?;
    (!found.app.is_empty()).then_some(found)
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn is_button(role: &str) -> bool {
    role.contains("button") || matches!(role, "menu item" | "link")
}

impl Window {
    /// The app says enough about itself to be judged by it.
    pub fn speaks(&self) -> bool {
        self.nodes.iter().any(|n| n.editable) && self.nodes.len() > 3
    }

    fn place(&self) -> String {
        format!("app://{}", self.app.replace(['/', '?', '#', '@', ':'], " ").trim())
    }

    fn written(&self) -> Vec<String> {
        self.nodes.iter().filter(|n| n.editable && !n.text.trim().is_empty()).map(|n| n.text.chars().take(4000).collect()).take(10).collect()
    }

    /// What a click on this point presses. The smallest button there is.
    pub fn at(&self, x: f64, y: f64) -> Option<Commit> {
        let inside = |r: &[f64; 4]| r[2] > 0.0 && x >= r[0] && y >= r[1] && x <= r[0] + r[2] && y <= r[1] + r[3];
        let hit = self.nodes.iter().filter(|n| is_button(&n.role) && inside(&n.rect)).min_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))?;
        Some(self.press(if hit.name.is_empty() { &hit.text } else { &hit.name }))
    }

    pub fn press(&self, label: &str) -> Commit {
        Commit { labels: vec![label.to_string()], values: self.written(), page: self.place(), ..Commit::default() }
    }

    /// What Enter would send from the field that has the cursor. `typed` is on its way into it.
    pub fn enter(&self, typed: Option<&str>) -> Option<Commit> {
        let field = self.nodes.iter().find(|n| n.focused && n.editable)?;
        let values = typed.map(|t| vec![t.to_string()]).unwrap_or_else(|| vec![field.text.clone()]);
        let search = squash(&field.name).contains("search") || field.role.contains("search");
        let terminal = field.role.contains("terminal");
        Some(Commit {
            labels: vec![field.name.clone()],
            enter: true,
            buttons: if terminal { Vec::new() } else { self.nodes.iter().filter(|n| n.role.contains("button")).map(|n| n.name.clone()).filter(|n| !n.is_empty()).take(30).collect() },
            values,
            harmless: search || terminal,
            page: self.place(),
            ..Commit::default()
        })
    }

    /// The same view a web page gives, so the same rules judge it.
    pub fn view(&self, needle: &str) -> PageView {
        let needle = squash(needle);
        let has = |t: &str| !needle.is_empty() && squash(t).contains(&needle);
        let mut v = PageView { url: self.place(), ..PageView::default() };
        let mut hash: u64 = 7;
        for n in &self.nodes {
            for b in n.text.bytes() {
                hash = hash.wrapping_mul(31).wrapping_add(u64::from(b));
            }
            if n.editable {
                v.boxed |= has(&n.text);
                continue;
            }
            v.shown += u32::from(has(&n.text));
            let notice = matches!(n.role.as_str(), "alert" | "notification" | "info bar" | "status bar");
            for line in n.text.lines().map(str::trim).filter(|l| (3..=160).contains(&l.chars().count())) {
                let low = line.to_lowercase();
                v.busy |= ["sending", "posting", "uploading", "publishing"].iter().any(|w| low.starts_with(w));
                let list = if notice { &mut v.alerts } else { &mut v.lines };
                if list.len() < 300 {
                    list.push(line.to_string());
                }
            }
        }
        v.hash = hash.to_string();
        v
    }
}

/// The first words of what was typed: enough to find it on the screen, short enough for one line.
pub fn opening(text: &str) -> Option<String> {
    let mut out = String::new();
    for w in text.split_whitespace() {
        if !out.is_empty() && out.chars().count() + w.chars().count() > 26 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    (out.chars().count() >= 8 && out.contains(' ')).then_some(out)
}

/// The same view, from where the words stand on the screen. `typed_at` is where they were typed.
pub fn screen_view(spots: &[(i64, i64)], typed_at: Option<(i64, i64)>) -> PageView {
    let near = |a: &(i64, i64), b: &(i64, i64)| (a.0 - b.0).abs() < 60 && (a.1 - b.1).abs() < 14;
    let boxed = typed_at.is_some_and(|t| spots.iter().any(|s| near(s, &t)));
    PageView {
        url: "app://The app".into(),
        boxed,
        shown: (spots.len() - usize::from(boxed)) as u32,
        // Never the same twice: from pixels alone, "still in the box" is not certain enough to say.
        hash: format!("{spots:?}{:?}", Instant::now()),
        ..PageView::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit_gate::Kind;

    fn node(role: &str, name: &str, text: &str, rect: [f64; 4]) -> Node {
        Node { role: role.into(), name: name.into(), text: text.into(), editable: role == "entry", focused: role == "entry", rect }
    }

    fn chat(box_text: &str, log: &[&str]) -> Window {
        let mut nodes = vec![
            node("entry", "Message", box_text, [100.0, 900.0, 600.0, 40.0]),
            node("push button", "Send", "Send", [720.0, 900.0, 80.0, 40.0]),
            node("panel", "", "", [0.0, 0.0, 1000.0, 1000.0]),
        ];
        nodes.extend(log.iter().map(|t| node("label", t, t, [100.0, 100.0, 300.0, 20.0])));
        Window { app: "Signal".into(), nodes }
    }

    #[test]
    fn a_send_in_a_desktop_app_is_seen_before_and_after() {
        let words = "Practice starts at six";
        let before = chat(words, &["Hello"]);
        assert!(before.speaks());
        let commit = before.at(750.0, 915.0).unwrap();
        assert_eq!((commit.kind(), commit.values.as_slice()), (Some(Kind::Send), &[words.to_string()][..]));
        assert_eq!(before.enter(None).unwrap().kind(), Some(Kind::Send));
        assert!(before.at(10.0, 10.0).is_none());

        for (after, state) in [
            (chat("", &["Hello", words]), crate::outcome::State::Confirmed),
            (chat(words, &["Hello"]), crate::outcome::State::Missing),
            (chat(words, &["Hello", "Message could not be sent"]), crate::outcome::State::Unknown),
            (chat("", &["Hello"]), crate::outcome::State::Unknown),
        ] {
            let e = crate::outcome::Evidence::default();
            let press = e.pressing(&commit, Some(before.view(words))).unwrap();
            e.saw(press, &after.view(words));
            let found = &e.press_findings()[0];
            assert_eq!(found.state, state, "{}", found.text);
            assert!(found.text.contains("Signal"), "{}", found.text);
        }
    }

    #[test]
    fn a_terminal_or_a_search_box_is_not_a_send() {
        let mut w = chat("ls -la", &[]);
        w.nodes[0].role = "terminal".into();
        assert_eq!(w.enter(None).unwrap().kind(), None);
        let mut w = chat("cats", &[]);
        w.nodes[0].name = "Search messages".into();
        assert_eq!(w.enter(None).unwrap().kind(), None);
    }

    #[test]
    fn words_that_left_the_box_on_the_screen_were_sent() {
        assert_eq!(opening("Practice starts at six tomorrow evening").as_deref(), Some("Practice starts at six"));
        assert_eq!(opening("ok"), None);
        let send = Commit { labels: vec!["Send".into()], values: vec!["Practice starts at six".into()], page: "app://The app".into(), ..Commit::default() };
        let typed = Some((400, 900));
        for (after, state) in [
            (vec![(400, 700)], crate::outcome::State::Confirmed),
            (vec![(400, 902)], crate::outcome::State::Unknown),
            (vec![], crate::outcome::State::Unknown),
        ] {
            let e = crate::outcome::Evidence::default();
            let press = e.pressing(&send, Some(screen_view(&[(400, 900)], typed))).unwrap();
            e.saw(press, &screen_view(&after, typed));
            assert_eq!(e.press_findings()[0].state, state, "{after:?}");
        }
    }

    /// A small chat in a real window. Run it away from the person's screen:
    /// `dbus-run-session -- xvfb-run -a cargo test -p tm-daemon --lib a_real_window -- --ignored`
    #[test]
    #[ignore = "opens a window"]
    fn a_real_window_is_read() {
        const APP: &str = r#"
import sys, gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, GLib
w = Gtk.Window(title='Little Chat'); GLib.set_prgname('LittleChat')
b = Gtk.Box(orientation=1); w.add(b)
log = Gtk.Box(orientation=1); b.pack_start(log, True, True, 0); log.add(Gtk.Label(label='Earlier line'))
e = Gtk.Entry(); e.get_accessible().set_name('Message'); e.set_text('Practice starts at six'); b.add(e)
p = Gtk.Entry(); p.set_visibility(False); p.set_text('hunter22'); b.add(p)
s = Gtk.Button(label='Send'); b.add(s)
def send(*_):
    log.add(Gtk.Label(label=e.get_text())); e.set_text(''); log.show_all()
s.connect('clicked', send)
w.set_default_size(500, 400); w.show_all(); w.present(); e.grab_focus()
GLib.io_add_watch(0, GLib.IO_IN, lambda *_: (sys.stdin.readline(), s.clicked(), True)[2])
GLib.timeout_add_seconds(20, Gtk.main_quit)
Gtk.main()
"#;
        let mut wm = Command::new("openbox").spawn().ok();
        let mut app = Command::new("python3").args(["-c", APP]).stdin(Stdio::piped()).spawn().unwrap();
        let words = "Practice starts at six";
        let find = |ok: &dyn Fn(&Window) -> bool| (0..60).find_map(|_| {
            std::thread::sleep(Duration::from_millis(150));
            window().filter(|w| ok(w))
        });
        let before = find(&|w| w.view(words).boxed).expect("the window is read");
        let begun = Instant::now();
        window();
        eprintln!("one read took {:?}, app `{}`, {} nodes", begun.elapsed(), before.app, before.nodes.len());
        assert!(before.speaks());
        assert!(!format!("{before:?}").contains("hunter22"), "a password was read");
        let commit = before.enter(None).expect("the field has the cursor");
        assert_eq!(commit.kind(), Some(Kind::Send));
        let e = crate::outcome::Evidence::default();
        let press = e.pressing(&commit, Some(before.view(words))).unwrap();
        std::io::Write::write_all(app.stdin.as_mut().unwrap(), b"go\n").unwrap();
        let after = find(&|w| !w.view(words).boxed).expect("the box is empty");
        e.saw(press, &after.view(words));
        let _ = app.kill();
        let _ = app.wait();
        if let Some(wm) = wm.as_mut() {
            let _ = wm.kill();
            let _ = wm.wait();
        }
        assert_eq!(e.press_findings()[0].state, crate::outcome::State::Confirmed);
    }
}
