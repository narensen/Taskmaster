//! The yes before something leaves this computer.
//!
//! A prompt can ask a model to check first; it cannot make it. Every way a bot can press a
//! button (its own browser, a batch, a macro, a pixel click, Enter, the person's Chrome) comes
//! through here with the real button and the real text on the page. Paying and deleting always
//! ask. Sending asks unless the person already dictated, or was already shown, those words.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde::Deserialize;

use crate::outcome::Evidence;

/// What a press would do, read from the page. Built by [`COMMIT_JS`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Commit {
    /// Names of the control, most specific first.
    pub labels: Vec<String>,
    /// A plain link: it opens something, it does not send.
    pub link: bool,
    /// Enter in a field, not a press on a button.
    pub enter: bool,
    /// Buttons beside the field Enter was pressed in.
    pub buttons: Vec<String>,
    /// Text about to go out, and the names of attached files.
    pub values: Vec<String>,
    /// A search or a sign-in form.
    pub harmless: bool,
    /// An unnamed submit button beside a written message.
    pub unnamed_submit: bool,
    pub page: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Money,
    Delete,
    Send,
}

/// `(agent_page, question)`: `None` when the person said yes, else what they said instead.
pub struct Question {
    pub reason: String,
    pub instructions: String,
    pub yes: String,
    pub no: String,
}
pub type Asker = Arc<dyn Fn(String, Question) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

/// The person said no, or the page changed after they said yes. Never retried by itself.
#[derive(Debug)]
pub struct Refused(pub String);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Refused {}

pub(crate) fn words(text: &str) -> String {
    let mut out = String::from(" ");
    for word in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        out.push_str(&word.to_lowercase());
        out.push(' ');
    }
    out
}

fn kind_of_label(label: &str, has_text: bool) -> Option<Kind> {
    let low = words(label);
    let count = low.split_whitespace().count();
    if count == 0 || count > 8 {
        return None;
    }
    let starts = |list: &[&str]| list.iter().any(|p| low.starts_with(&format!(" {p} ")));
    if starts(&[
        "pay", "buy", "purchase", "donate", "transfer", "order now", "place order", "place your order", "place my order", "complete order",
        "complete purchase", "complete payment", "confirm order", "confirm purchase", "confirm payment", "confirm and pay", "submit order",
        "submit payment", "send money", "send payment", "wire",
    ]) {
        return Some(Kind::Money);
    }
    if starts(&["delete", "permanently delete", "erase", "empty trash", "empty bin", "close account", "deactivate account", "remove account"]) {
        return Some(Kind::Delete);
    }
    if starts(&["send", "post", "publish", "tweet", "submit", "share now", "schedule send"]) || (has_text && starts(&["reply", "comment"])) {
        return Some(Kind::Send);
    }
    None
}

impl Commit {
    pub fn named(label: &str) -> Self {
        Commit { labels: vec![label.to_string()], ..Commit::default() }
    }

    pub fn kind(&self) -> Option<Kind> {
        let has_text = self.values.iter().any(|v| !v.trim().is_empty());
        let kinds = |names: &[String]| {
            let found: Vec<Kind> = names.iter().filter_map(|l| kind_of_label(l, has_text)).collect();
            [Kind::Money, Kind::Delete, Kind::Send].into_iter().find(|k| found.contains(k))
        };
        let kind = if self.enter {
            // Enter submits a form or sends a chat; it never presses a Delete beside it.
            let field = self.labels.iter().map(|l| words(l)).collect::<String>();
            let chat = ["message", "reply", "comment", "chat", "tweet"].iter().any(|w| field.contains(&format!(" {w} ")));
            let beside = |k: Kind| self.buttons.iter().any(|l| kind_of_label(l, has_text) == Some(k));
            if beside(Kind::Money) {
                Some(Kind::Money)
            } else {
                (chat || beside(Kind::Send)).then_some(Kind::Send)
            }
            .filter(|_| has_text)
        } else {
            kinds(&self.labels).or(self.unnamed_submit.then_some(Kind::Send))
        };
        kind.filter(|k| *k != Kind::Send || !(self.harmless || self.link))
    }

    fn key(&self) -> String {
        format!("{:?}|{}", self.kind(), self.values.iter().map(|v| words(v)).collect::<Vec<_>>().join("|"))
    }
}

#[derive(Default)]
struct Seen {
    /// Questions the person said yes to in this job.
    approved: Vec<String>,
    /// Commits allowed but not pressed yet.
    granted: Vec<String>,
    /// Dictated messages already used: the second recipient of the same words is asked about.
    used: Vec<String>,
}

pub struct CommitGate {
    /// The person's own words, or nothing when a schedule or another bot started the job.
    dictated: String,
    mode: String,
    asker: Asker,
    seen: Mutex<Seen>,
    /// Every press that goes through is written here, with what the page showed after it.
    pub(crate) evidence: Arc<Evidence>,
}

impl CommitGate {
    pub fn new(task: &str, from_person: bool, mode: &str, asker: Asker) -> Arc<Self> {
        Self::recording(task, from_person, mode, asker, Arc::default())
    }

    pub fn recording(task: &str, from_person: bool, mode: &str, asker: Asker, evidence: Arc<Evidence>) -> Arc<Self> {
        let said = words(task);
        let hold = ["draft", "check with me", "before you send", "before sending", "ask me", "ask first", "confirm", "don t send", "do not send", "show me"]
            .iter()
            .any(|p| said.contains(&format!(" {p} ")));
        let dictated = if from_person && !hold { said } else { String::new() };
        Arc::new(Self { dictated, mode: mode.to_string(), asker, seen: Mutex::default(), evidence })
    }

    /// The person said yes to a question the bot asked by itself.
    pub fn approved(&self, question: &str) {
        self.seen.lock().unwrap().approved.push(words(question));
    }

    fn allowed(&self, commit: &Commit, kind: Kind) -> bool {
        let key = commit.key();
        let mut seen = self.seen.lock().unwrap();
        if seen.granted.contains(&key) {
            return true;
        }
        if kind != Kind::Send {
            return false;
        }
        if self.mode == "autonomous" {
            return true;
        }
        let values: Vec<String> = commit.values.iter().map(|v| words(v)).filter(|v| v.trim() != "").collect();
        if values.is_empty() {
            return false;
        }
        if let Some(i) = seen.approved.iter().position(|q| values.iter().all(|v| q.contains(v.as_str()))) {
            seen.approved.remove(i);
            seen.granted.push(key);
            return true;
        }
        if self.mode != "confirm_all_external" && !seen.used.contains(&key) && values.iter().all(|v| self.dictated.contains(v.as_str())) {
            seen.used.push(key.clone());
            seen.granted.push(key);
            return true;
        }
        false
    }

    /// Returns true when the person was asked, so the caller reads the page again before pressing.
    pub async fn check(&self, agent_page: &str, commit: &Commit) -> Result<bool> {
        let Some(kind) = commit.kind() else { return Ok(false) };
        if self.allowed(commit, kind) {
            return Ok(false);
        }
        let label = if commit.enter { "Enter" } else { commit.labels.iter().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("Submit") };
        let (reason, yes, no) = match kind {
            Kind::Money => ("Make this payment or order?", "Yes, go ahead", "Don't"),
            Kind::Delete => ("Delete this?", "Delete", "Keep it"),
            Kind::Send => ("Send this?", "Send", "Don't send"),
        };
        let host = crate::chrome_extension::extract_host(&commit.page).map(|h| format!(" on {h}")).unwrap_or_default();
        let mut instructions = format!("Button: {}{host}", label.chars().take(80).collect::<String>());
        for value in commit.values.iter().map(|v| v.trim()).filter(|v| !v.is_empty()) {
            instructions.push_str("\n\n");
            instructions.extend(value.chars().take(1200));
        }
        let question = Question { reason: reason.into(), instructions, yes: yes.into(), no: no.into() };
        match (self.asker)(agent_page.to_string(), question).await {
            None => {
                self.seen.lock().unwrap().granted.push(commit.key());
                Ok(true)
            }
            Some(said) => Err(Refused(format!(
                "The person said no, so nothing was sent, bought or deleted. Do not try another way. {}",
                if said.trim().is_empty() || said == no { String::new() } else { format!("They said: {said}") }
            ))
            .into()),
        }
    }

    /// The press happened: the next one needs its own yes.
    pub fn done(&self) {
        self.seen.lock().unwrap().granted.clear();
    }
}

/// A yes is the yes button or a plain yes. Anything else is an instruction, not consent.
pub fn is_yes(note: &str, yes: &str) -> bool {
    let note = note.trim();
    note.eq_ignore_ascii_case(yes) || matches!(words(note).trim(), "yes" | "y" | "ok" | "okay" | "approve" | "send it" | "go ahead" | "yes send it")
}

/// Scripts read pages; pressing and posting go through the tools that can ask.
pub fn script_acts(js: &str) -> bool {
    let low: String = js.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    [".click(", ".click?.(", "[\"click\"]", "['click']", ".submit(", "requestsubmit", "dispatchevent(", "sendbeacon", "xmlhttprequest"].iter().any(|p| low.contains(p))
        || (low.contains("fetch(") && low.contains("method:"))
}

/// `commitOf(el, enter, text)`: `text` is what is about to be typed into `el`.
pub const COMMIT_JS: &str = r#"
  function commitOf(el, enter, text) {
    const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim();
    const up = (n) => n.parentElement || (n.getRootNode && n.getRootNode().host) || null;
    const names = (b) => [b.getAttribute('aria-label'), b.innerText || b.textContent, b.tagName === 'INPUT' && !/^(text|email|tel|url|number|password|search|)$/.test(b.getAttribute('type') || '') ? b.value : '', b.getAttribute('title'), b.getAttribute('data-tooltip')].map(clean).filter((s) => s && s.length < 200);
    const BTN = 'button,input[type="submit"],input[type="image"],input[type="button"],[role="button"],[role="menuitem"]';
    const FIELD = 'textarea,input,[contenteditable="true"],[contenteditable=""],[contenteditable="plaintext-only"]';
    const isWrite = (f) => {
      if (f.tagName === 'INPUT' && !/^(text|email|tel|url|number|file|)$/.test((f.getAttribute('type') || '').toLowerCase())) return false;
      if (/searchbox/.test(f.getAttribute('role') || '') || f.getAttribute('name') === 'q' || /search/i.test((f.getAttribute('aria-label') || '') + (f.getAttribute('placeholder') || ''))) return false;
      return !(f.parentElement && f.parentElement.closest('[contenteditable="true"],[contenteditable=""]'));
    };
    const b = enter ? el : (el.closest(BTN + ',a') || el);
    let scope = b.closest('form,[role="dialog"],dialog');
    let whole = false;
    if (!scope) {
      scope = up(b) || b;
      while (up(scope) && !Array.from(scope.querySelectorAll(FIELD)).some(isWrite)) scope = up(scope);
      if (enter) { let n = scope; for (let i = 0; i < 4 && up(n) && !n.querySelector(BTN); i++) n = up(n); scope = n; }
      whole = scope === document.body || scope === document.documentElement;
    }
    const fields = Array.from(scope.querySelectorAll(FIELD)).filter(isWrite);
    if (enter && isWrite(el) && !fields.includes(el)) fields.push(el);
    const values = [];
    let wrote = false;
    for (const f of fields.slice(0, 40)) {
      if (f.type === 'file') { for (const x of Array.from(f.files || [])) { values.push(x.name); wrote = true; } continue; }
      const v = f === el && typeof text === 'string' ? text : ('value' in f && f.tagName !== 'DIV' ? f.value : f.innerText);
      if (!clean(v)) continue;
      values.push(String(v).slice(0, 4000));
      if (f.tagName !== 'INPUT') wrote = true;
    }
    const form = scope.tagName === 'FORM' ? scope : null;
    const labels = enter ? [el.getAttribute('aria-label'), el.getAttribute('placeholder'), el.getAttribute('data-placeholder')].map(clean).filter(Boolean) : names(b);
    const password = Boolean(scope.querySelector('input[type="password"]'));
    return {
      labels, enter: Boolean(enter), values, page: location.href,
      link: b.tagName === 'A' && b.getAttribute('role') !== 'button',
      buttons: enter && !whole ? Array.from(scope.querySelectorAll(BTN)).slice(0, 30).flatMap(names) : [],
      harmless: password || Boolean(form && ((form.getAttribute('method') || '').toLowerCase() === 'get' || form.getAttribute('role') === 'search')) || (enter && !isWrite(el)),
      unnamed_submit: !enter && !labels.length && wrote && Boolean(form) && (b.type === 'submit' || b.type === 'image'),
    };
  }
  function deepActive() {
    let el = document.activeElement;
    for (let i = 0; el && i < 8; i++) {
      let sub = el.shadowRoot && el.shadowRoot.activeElement;
      if (!sub && el.tagName === 'IFRAME') { try { sub = el.contentDocument && el.contentDocument.activeElement; } catch (e) {} }
      if (!sub) break;
      el = sub;
    }
    return el;
  }
  function pressOf(el, text) {
    if (!el || el === document.body) return null;
    const field = el.isContentEditable || el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && !/^(submit|button|image|checkbox|radio|file)$/.test(el.type));
    return commitOf(el, field, text);
  }
"#;

/// What Enter would do to the focused element. `text` replaces its content first.
pub fn enter_js(text: Option<&str>) -> String {
    format!("(function(){{{COMMIT_JS} return pressOf(deepActive(), {});}})()", serde_json::to_string(&text).unwrap_or_else(|_| "null".into()))
}

/// What a click at a point on the screen would press. `scale` is true for 0-1000 coordinates.
pub fn point_js(x: f64, y: f64, scale: bool) -> String {
    let (sx, sy) = if scale { (format!("{x}/1000*screen.width"), format!("{y}/1000*screen.height")) } else { (x.to_string(), y.to_string()) };
    format!(
        "(function(){{{COMMIT_JS} let x={sx}-window.screenX-(window.outerWidth-window.innerWidth)/2, y={sy}-window.screenY-(window.outerHeight-window.innerHeight), el=document.elementFromPoint(x,y); \
         for(let i=0;el&&i<8;i++){{let s=null; if(el.shadowRoot)s=el.shadowRoot.elementFromPoint(x,y); else if(el.tagName==='IFRAME'){{try{{const r=el.getBoundingClientRect(); x-=r.left; y-=r.top; s=el.contentDocument.elementFromPoint(x,y);}}catch(e){{}}}} if(!s||s===el)break; el=s;}} \
         return el ? commitOf(el, false) : null;}})()"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn gate(task: &str, person: bool, mode: &str, answer: Option<&'static str>) -> (Arc<CommitGate>, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let asker: Asker = Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { answer.map(str::to_string) })
        });
        (CommitGate::new(task, person, mode, asker), asked)
    }

    fn send(text: &str) -> Commit {
        Commit { values: vec![text.into()], ..Commit::named("Send") }
    }

    #[test]
    fn labels_say_what_a_press_does() {
        for (label, kind) in [
            ("Send \u{202a}(Ctrl-Enter)\u{202c}", Some(Kind::Send)), ("Post", Some(Kind::Send)), ("Pay $20.00", Some(Kind::Money)), ("Place your order", Some(Kind::Money)),
            ("Delete", Some(Kind::Delete)), ("Posts", None), ("Payments", None), ("Sent", None), ("Search", None), ("Next", None), ("Reply", None), ("", None),
        ] {
            assert_eq!(Commit::named(label).kind(), kind, "{label}");
        }
        assert_eq!(Commit { values: vec!["hi".into()], ..Commit::named("Reply") }.kind(), Some(Kind::Send));
        assert_eq!(Commit { link: true, ..Commit::named("Post") }.kind(), None);
        assert_eq!(Commit { harmless: true, ..Commit::named("Submit") }.kind(), None);
        let enter = Commit { enter: true, values: vec!["hi".into()], ..Commit::named("Type a message") };
        assert_eq!(enter.kind(), Some(Kind::Send));
        assert_eq!(Commit { enter: true, values: vec!["hi".into()], ..Commit::named("Title") }.kind(), None);
        assert_eq!(Commit { buttons: vec!["Delete".into(), "Send".into()], ..Commit { enter: true, ..send("hi") } }.kind(), Some(Kind::Send));
    }

    #[tokio::test]
    async fn dictated_words_go_once_and_anything_else_asks() {
        let (g, asked) = gate("Send Shyam this message: Practice starts at 6 tomorrow.", true, "confirm_sensitive", None);
        let exact = send("practice starts at 6 tomorrow");
        g.check("main", &exact).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        g.done();
        g.check("main", &exact).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 1, "a second recipient is a new question");
        g.done();
        g.check("main", &send("Practice starts at 7 tomorrow")).await.unwrap();
        g.check("main", &Commit::named("Send")).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 3, "changed or unseen words are asked about");
    }

    #[tokio::test]
    async fn schedules_drafts_and_strict_mode_always_ask() {
        for (task, person, mode) in [
            ("Send Mum: happy birthday", false, "confirm_sensitive"),
            ("Draft a note to Priya that happy birthday and check with me", true, "confirm_sensitive"),
            ("Send Mum: happy birthday", true, "confirm_all_external"),
        ] {
            let (g, asked) = gate(task, person, mode, Some("Don't send"));
            let err = g.check("main", &send("happy birthday")).await.unwrap_err();
            assert!(err.is::<Refused>());
            assert_eq!(asked.load(Ordering::SeqCst), 1, "{task} {mode}");
        }
    }

    #[tokio::test]
    async fn a_yes_covers_only_the_words_that_were_shown() {
        let (g, asked) = gate("Tell Priya I resign, ask me first", true, "confirm_sensitive", None);
        g.approved("Send this to Priya? I resign from Friday.");
        g.check("main", &send("I resign from Friday")).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        g.done();
        g.check("main", &send("I resign from Friday")).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn money_and_deletes_ask_even_when_told_to_go_ahead() {
        let (g, asked) = gate("Buy now and delete it", true, "autonomous", None);
        g.check("main", &Commit::named("Buy now")).await.unwrap();
        g.check("main", &Commit::named("Delete")).await.unwrap();
        g.check("main", &send("anything")).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn scripts_may_read_but_not_press() {
        assert!(script_acts("document.querySelector('button') . click()"));
        assert!(script_acts("fetch('/send', { method: 'POST' })"));
        assert!(!script_acts("document.querySelectorAll('.click').length"));
        assert!(!script_acts("fetch('/data.json').then(r => r.json())"));
        assert!(is_yes("Send", "Send") && is_yes("yes", "Send"));
        assert!(!is_yes("", "Send") && !is_yes("Send it at 7 instead", "Send"));
    }
}
