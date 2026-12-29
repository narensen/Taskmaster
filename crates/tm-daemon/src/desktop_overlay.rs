//! What the person sees on their own screen while a bot works on it.
//!
//! Living light in the bot's own colour runs around the edge (`overlay/frame.py`), the bot itself sits in
//! a card at the top with what it is doing and Stop, and a line at the bottom steers it. Clicks go
//! through the light, no window stands over the middle of the desktop, and there is never a second
//! mouse pointer: a click is shown by rings that fade.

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

/// The bot whose colour, face and name the overlay wears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    pub shape: String,
    pub color: String,
}

impl Who {
    /// The same choice of colour as `botPalette` in the app: a grey bot gets its character's own.
    pub fn of(bot: &crate::bots::Bot) -> Self {
        let shape = if bot.model_3d.trim().is_empty() { "chad" } else { bot.model_3d.trim() }.to_ascii_lowercase();
        let own = match shape.as_str() {
            "lumi" => "#2563EB", "pip" => "#D9531E", "nova" => "#7C4DFF", "bolt" => "#C99600", "hex" => "#159957", "rex" => "#D62E49",
            "orb" => "#0F9680", "milo" => "#4C6A7B", "ink" => "#D6336C", "cap" => "#C2410C", "fin" => "#1C7ED6", "dune" => "#2B8A3E",
            _ => "#FF692C",
        };
        let chosen = bot.colors.primary.trim();
        let parts: Option<Vec<u8>> = chosen.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())
            .and_then(|h| (0..3).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect());
        let colorful = parts.is_some_and(|p| p.iter().max().zip(p.iter().min()).is_some_and(|(hi, lo)| hi - lo >= 14));
        let color = if shape != "chad" && colorful { chosen } else { own };
        Self { name: bot.name.trim().to_string(), shape, color: color.to_string() }
    }

    fn to_arg(&self) -> String {
        let faces: Value = serde_json::from_str(FACES).unwrap_or_default();
        json!({ "name": self.name, "color": self.color, "face": faces.get(&self.shape) }).to_string()
    }
}

/// `GLOW` in `overlay/frame.py`.
const OWN_BAND: i64 = 30;

type OverlayCallback = Arc<dyn Fn(OverlayEvent) + Send + Sync>;

const OVERLAY_SCRIPT: &str = include_str!("overlay/frame.py");
const FACES: &str = include_str!("overlay/faces.json");

struct OverlayHandle {
    child: Child,
    stdin: ChildStdin,
    who: Who,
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

/// Start the overlay for a job on the person's screen. One that already shows this bot only gets the new
/// callback, so nothing flickers.
pub fn start<F>(who: Who, on_event: F)
where
    F: Fn(OverlayEvent) + Send + Sync + 'static,
{
    if !has_display() {
        return;
    }
    *handler_slot().lock().unwrap() = Some(Arc::new(on_event));
    let other = slot().lock().unwrap().as_ref().map(|on| on.who != who);
    match other {
        Some(false) => return,
        Some(true) => take_down(),
        None => {}
    }
    let mut cmd = Command::new("python3");
    if std::env::var("DISPLAY").ok().is_some_and(|v| !v.trim().is_empty()) {
        cmd.env("GDK_BACKEND", "x11");
    }
    cmd.args(["-u", "-c", OVERLAY_SCRIPT, &who.to_arg()])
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
    *slot().lock().unwrap() = Some(OverlayHandle { child, stdin, who });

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
    take_down();
}

/// The light runs back and the process ends by itself. One that hangs is ended after a second.
fn take_down() {
    let Some(mut handle) = slot().lock().unwrap().take() else { return };
    let _ = handle.stdin.write_all(b"{\"cmd\":\"close\"}\n");
    let _ = handle.stdin.flush();
    std::thread::spawn(move || {
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if matches!(handle.child.try_wait(), Ok(Some(_))) {
                return;
            }
        }
        let _ = handle.child.kill();
        let _ = handle.child.wait();
    });
}

/// Where the overlay itself is on a picture of the screen: its cards, and the band of light around the
/// edge. It moves all the time, so it must not count when asking whether the screen has changed.
pub fn own_rects(w: i64, h: i64) -> Vec<[i64; 4]> {
    let slots = [hud_slot(), prompt_slot(), media_slot()];
    let cards: Vec<HudRect> = slots.iter().filter_map(|s| *s.lock().unwrap()).collect();
    let Some(screen) = cards.first().copied() else { return Vec::new() };
    let (sx, sy) = (w as f64 / screen.sw.max(1) as f64, h as f64 / screen.sh.max(1) as f64);
    let at = |r: &HudRect, room: i64| [
        ((r.x - room) as f64 * sx) as i64, ((r.y - room) as f64 * sy) as i64,
        ((r.w + 2 * room) as f64 * sx).ceil() as i64, ((r.h + 2 * room) as f64 * sy).ceil() as i64,
    ];
    let (bx, by) = ((OWN_BAND as f64 * sx).ceil() as i64, (OWN_BAND as f64 * sy).ceil() as i64);
    let mut out: Vec<[i64; 4]> = cards.iter().map(|r| at(r, 18)).collect();
    out.extend([[0, 0, w, by], [0, h - by, w, by], [0, 0, bx, h], [w - bx, 0, bx, h]]);
    out
}

#[cfg(test)]
mod tests {
    use super::{FACES, OVERLAY_SCRIPT, OWN_BAND, OverlayEvent, Who, parse_overlay_event};
    use serde_json::json;

    #[test]
    fn the_overlay_wears_the_bots_colour_and_reports_where_it_is() {
        for part in ["class Light", "class TopPill", "class Face", "class BottomPromptBar", "class MediaPill", "class ClickRipple", "org.mpris.MediaPlayer2.",
            "'event': 'media_rect'", "'event': 'media_key'", "set_focus_on_map(False)", "'event': 'steer'", "'event': 'prompt_rect'", "'event': 'hud_rect'", "def dodge_from"] {
            assert!(OVERLAY_SCRIPT.contains(part), "{part}");
        }
        assert!(!OVERLAY_SCRIPT.contains("class AgentCursor"), "never a second pointer");
        assert!(OVERLAY_SCRIPT.contains(&format!("GLOW = {OWN_BAND}\n")));

        let mut bot = crate::bots::BotStore::global().resolve_or_default(None);
        (bot.name, bot.model_3d) = ("Taskmaster".into(), "chad".into());
        bot.colors.primary = "#F2F2F6".into();
        assert_eq!(Who::of(&bot).color, "#FF692C");
        (bot.name, bot.model_3d) = ("Social \"Man\"".into(), "rex".into());
        assert_eq!(Who::of(&bot).color, "#D62E49", "grey says nothing, so the character's own colour");
        bot.colors.primary = "#4C6A7B".into();
        let who = Who::of(&bot);
        assert_eq!(who.color, "#4C6A7B");
        let arg: serde_json::Value = serde_json::from_str(&who.to_arg()).unwrap();
        assert_eq!(arg["name"], "Social \"Man\"");
        let faces: serde_json::Value = serde_json::from_str(FACES).unwrap();
        for shape in ["chad", "lumi", "pip", "nova", "bolt", "hex", "rex", "orb", "milo", "ink", "cap", "fin", "dune"] {
            assert!(faces[shape]["svg"].as_str().is_some_and(|s| s.contains("@body") && !s.contains("var(")), "{shape}");
        }
    }

    #[test]
    fn overlay_events_are_read() {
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
