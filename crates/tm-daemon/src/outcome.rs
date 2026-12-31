//! Is it really done? What a run touched is written down while it happens, and looked at again
//! when the bot says it has finished. No model is asked.
//!
//! Each thing ends as confirmed, missing or unknown. In doubt it is unknown: a false "missing"
//! makes the bot do something twice, a false "confirmed" is a lie. A send, a payment or a
//! deletion is only ever reported here. Nothing in this file asks for one to be repeated.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commit_gate::{Commit, Kind, words};
use crate::computer_team::{ComputerStep, normalize_tool_name};
use crate::scheduler::{ComputerRoutine, WallClock};

/// The most sentences a person is shown.
const MAX_CHECKED: usize = 6;
/// Claims, folders and presses kept per run, so the check is bounded by this and not by history.
const MAX_CLAIMS: usize = 12;
const MAX_KEPT: usize = 64;
/// Directory entries read in one check, over all folders.
const MAX_ENTRIES: usize = 4000;
/// With the last look at the page (150 ms, 600 ms in the person's Chrome) and the spare below, a
/// check of the bot's own browser stays under 300 ms.
const LOOK_BUDGET: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Confirmed,
    Missing,
    Unknown,
}

/// One thing that was looked at, in one plain sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub text: String,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub text: String,
    pub state: State,
    /// Making a file or setting a promise again is safe. Sending, paying and deleting never are.
    pub repairable: bool,
}

impl Finding {
    fn new(state: State, repairable: bool, text: String) -> Self {
        let clean = crate::redact::redact_with_runtime(&text).into_owned();
        Self { text: clean, state, repairable: repairable && state == State::Missing }
    }
}

/// What the person sees: what is missing first, then what could not be told.
pub fn checked(findings: &[Finding]) -> Vec<Checked> {
    let mut out: Vec<Checked> = Vec::new();
    for state in [State::Missing, State::Unknown, State::Confirmed] {
        for f in findings.iter().filter(|f| f.state == state) {
            if out.len() < MAX_CHECKED && !out.iter().any(|c| c.text == f.text) {
                out.push(Checked { text: f.text.clone(), state });
            }
        }
    }
    out
}

/// Exactly what one more turn should finish, or nothing.
pub fn gap(findings: &[Finding]) -> Option<String> {
    let left: Vec<&str> = findings.iter().filter(|f| f.repairable).map(|f| f.text.as_str()).take(MAX_CHECKED).collect();
    (!left.is_empty()).then(|| left.join(" "))
}

/// Added to a reply that sounds finished while something is missing.
pub fn correction(reply: &str, findings: &[Finding]) -> Option<String> {
    let honest: Vec<String> = sentences(reply)
        .iter()
        .map(|s| words(s))
        .filter(|s| {
            [" couldn t ", " could not ", " wasn t ", " was not ", " unable ", " not sent ", " isn t ", " is not ", " didn t ", " did not ", " failed ", " can t ", " cannot ", " error "]
                .iter()
                .any(|p| s.contains(p))
        })
        .collect();
    let admitted = |f: &Finding| {
        let name = words(f.text.split(" is ").next().unwrap_or("").split(" was ").next().unwrap_or(""));
        honest.iter().any(|s| !f.repairable || s.contains(name.as_str()) || (f.text.contains("set") && s.contains(" remind")))
    };
    let join = |state: State| findings.iter().filter(|f| f.state == state && !(state == State::Missing && admitted(f))).map(|f| f.text.as_str()).take(MAX_CHECKED).collect::<Vec<_>>().join(" ");
    let (missing, done) = (join(State::Missing), join(State::Confirmed));
    match (missing.is_empty(), done.is_empty()) {
        (true, _) => None,
        (_, true) => Some(format!("I checked, and this is not done: {missing}")),
        _ => Some(format!("I checked, and this is not done: {missing} This is done: {done}")),
    }
}

// ---------------------------------------------------------------------------------------------
// What the run touched
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Made {
    path: PathBuf,
    /// Its name before a move, so a reply that uses the old name still finds it.
    was: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct Promise {
    id: String,
    name: String,
    kind: String,
    schedule: String,
    run_at_unix: Option<u64>,
    /// The bot took it away again in the same run.
    removed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receipt {
    Confirmed,
    /// The page itself shows an error.
    Failed,
    /// The text still sits in the box and nothing on the page moved.
    Stuck,
    Unknown,
}

impl Receipt {
    /// Told to the bot with the result of its press. Never an invitation to press again.
    pub fn hint(self) -> &'static str {
        match self {
            Receipt::Confirmed => "The page shows that it went through.",
            Receipt::Failed => "The page shows an error. Do not press again. Tell the person.",
            Receipt::Stuck | Receipt::Unknown => "No receipt yet. It may have gone through. Do not press again. Look at the page.",
        }
    }
}

#[derive(Debug, Clone)]
struct Press {
    kind: Kind,
    text: String,
    host: String,
    before: Option<PageView>,
    receipt: Receipt,
}

/// What a call to a connected account does, read from the tool's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Press(Kind),
    /// An event, a page, a row: something is made or altered there.
    Change,
}

/// A send, payment, deletion or change through a connected account, and what the service answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    act: Act,
    server: String,
    what: String,
    receipt: Receipt,
}

/// How a connector call ended. The service's own answer is the receipt.
pub enum Answer<'a> {
    Result(&'a Value),
    /// It answered with an error of its own, so it did not do it.
    Refused,
    /// The line broke. It may have been done.
    Lost,
}

/// Marks a connector's result for [`Evidence::note`]: `answered`, `refused` or `lost`.
pub const CALL_MARK: &str = "taskmaster/call";
pub const DRAFTED: &str = "Draft created in Inbox. Nothing was sent. Wait for the user to review it.";

fn act_of(tool: &str) -> Option<Act> {
    let mut spaced = String::new();
    let mut lower = false;
    for c in tool.chars() {
        if c.is_uppercase() && lower {
            spaced.push(' ');
        }
        lower = c.is_lowercase();
        spaced.push(c);
    }
    let low = words(&spaced);
    if low.contains(" draft ") || low.contains(" drafts ") {
        return None;
    }
    // The first verb decides: "get_post" reads, "post_message" sends.
    low.split_whitespace().find_map(|w| match w {
        "get" | "list" | "search" | "read" | "find" | "fetch" | "query" | "lookup" | "describe" | "download" | "export" | "check" | "count" | "view" => Some(None),
        "send" | "post" | "reply" | "respond" | "publish" | "forward" | "submit" | "tweet" | "invite" => Some(Some(Act::Press(Kind::Send))),
        "pay" | "purchase" | "buy" | "transfer" | "checkout" | "refund" | "donate" => Some(Some(Act::Press(Kind::Money))),
        "delete" | "trash" | "remove" | "erase" => Some(Some(Act::Press(Kind::Delete))),
        "create" | "add" | "update" | "edit" | "insert" | "set" | "move" | "schedule" | "upload" | "write" | "append" | "rename" | "share" | "cancel" => Some(Some(Act::Change)),
        _ => None,
    })?
}

fn reads_only(tool: &str) -> bool {
    let low = words(&tool.replace(['_', '-', '.'], " "));
    ["get", "list", "search", "read", "find", "fetch", "query", "lookup", "describe", "view"].iter().any(|v| low.contains(&format!(" {v} ")))
}

/// `None` for a call that only reads.
pub fn call(server: &str, tool: &str, args: &Value, answer: Answer) -> Option<Call> {
    let act = act_of(tool)?;
    let keys: &[&str] = if act == Act::Change {
        &["title", "summary", "name", "subject", "text", "content"]
    } else {
        &["body", "message", "text", "content", "comment", "status", "subject", "title"]
    };
    let what = keys.iter().find_map(|k| args.get(*k).and_then(Value::as_str).filter(|v| !v.trim().is_empty())).unwrap_or("").chars().take(200).collect();
    let mut name = server.trim().chars();
    let server = name.next().map(|c| c.to_uppercase().collect::<String>() + name.as_str()).unwrap_or_else(|| "The account".into());
    let receipt = match answer {
        Answer::Result(result) => answered(act, result),
        Answer::Refused => Receipt::Failed,
        Answer::Lost => Receipt::Unknown,
    };
    Some(Call { act, server, what, receipt })
}

/// Read a tool's result. Anything short of a plain yes stays unknown.
fn answered(act: Act, result: &Value) -> Receipt {
    let text: String = result["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n").chars().take(20_000).collect();
    let low = words(&text.chars().take(600).collect::<String>());
    if result["isError"] == true {
        // A service that gave up waiting does not know either.
        let gave_up = [" timeout ", " timed out ", " may have ", " unknown whether "].iter().any(|p| low.contains(p));
        return if gave_up { Receipt::Unknown } else { Receipt::Failed };
    }
    if result.get("pendingElicitation").is_some() || result.pointer("/_meta/elicitation").is_some() {
        return Receipt::Unknown;
    }
    let data = result.get("structuredContent").cloned().filter(Value::is_object).or_else(|| serde_json::from_str(text.trim()).ok()).unwrap_or(Value::Null);
    if data.is_object() {
        let no = |k: &str| data[k] == false;
        let error = ["error", "errors"].iter().any(|k| match &data[*k] {
            Value::Null | Value::Bool(false) => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(list) => !list.is_empty(),
            Value::Object(map) => !map.is_empty(),
            _ => true,
        });
        let state = data["status"].as_str().unwrap_or("").to_ascii_lowercase();
        if no("ok") || no("success") || error || matches!(state.as_str(), "failed" | "error" | "rejected" | "declined") {
            return Receipt::Failed;
        }
        if matches!(state.as_str(), "draft" | "pending" | "queued" | "processing" | "requires_action") {
            return Receipt::Unknown;
        }
        return Receipt::Confirmed;
    }
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let unsure = first.is_empty() || is_error(first) || low.starts_with(" error ") || (act == Act::Press(Kind::Send) && low.contains(" draft "));
    if unsure { Receipt::Unknown } else { Receipt::Confirmed }
}

impl Call {
    pub fn finding(&self) -> Finding {
        let s = &self.server;
        let quoted = quote(&self.what).map(|q| format!("“{q}”"));
        let what = quoted.clone().unwrap_or_else(|| if self.act == Act::Change { "the change".into() } else { "the message".into() });
        let start = quoted.unwrap_or_else(|| "The message".into());
        let (state, text) = match (self.receipt, self.act) {
            (Receipt::Confirmed, Act::Press(Kind::Send)) => (State::Confirmed, format!("{s} answered that {what} was sent.")),
            (Receipt::Confirmed, Act::Press(Kind::Money)) => (State::Confirmed, format!("{s} answered that the payment or order went through.")),
            (Receipt::Confirmed, Act::Press(Kind::Delete)) => (State::Confirmed, format!("{s} answered that it was deleted.")),
            (Receipt::Confirmed, Act::Change) => (State::Confirmed, format!("{s} answered that {what} was saved.")),
            (Receipt::Failed, Act::Press(Kind::Send)) => (State::Missing, format!("{start} was not sent. {s} answered with an error.")),
            (Receipt::Failed, Act::Press(Kind::Money)) => (State::Missing, format!("The payment or order did not go through. {s} answered with an error.")),
            (Receipt::Failed, Act::Press(Kind::Delete)) => (State::Missing, format!("Nothing was deleted. {s} answered with an error.")),
            (Receipt::Failed, Act::Change) => (State::Missing, format!("{s} answered with an error, so {what} was not saved.")),
            (_, Act::Change) => (State::Unknown, format!("{s} did not say whether {what} was saved. Look there before trying again.")),
            (_, Act::Press(Kind::Send)) => (State::Unknown, format!("{s} did not say whether {what} was sent. Look there before sending it again.")),
            (_, Act::Press(Kind::Money)) => (State::Unknown, format!("{s} did not say whether the payment or order went through. Look there before trying again.")),
            (_, Act::Press(Kind::Delete)) => (State::Unknown, format!("{s} did not say whether it was deleted.")),
        };
        Finding::new(state, false, text)
    }
}

#[derive(Default)]
struct Touched {
    calls: Vec<Call>,
    /// Messages put in the Inbox for a yes. Nothing left with them.
    drafts: usize,
    made: Vec<Made>,
    folders: Vec<PathBuf>,
    promises: Vec<Promise>,
    presses: Vec<Press>,
    downloads_ok: usize,
    downloads_failed: usize,
    /// What T3 Code answered to each piece of work it was given.
    t3: Vec<Receipt>,
    /// A command or desktop action ran, which can move files without saying where.
    loose: bool,
    outbound: bool,
}

/// Written while the run goes on. One entry per tool call, each O(1).
#[derive(Default)]
pub struct Evidence(Mutex<Touched>);

fn push_capped<T>(list: &mut Vec<T>, item: T) {
    if list.len() >= MAX_KEPT {
        list.remove(0);
    }
    list.push(item);
}

impl Touched {
    fn folder(&mut self, dir: &Path) {
        self.folders.retain(|d| d != dir);
        push_capped(&mut self.folders, dir.to_path_buf());
    }

    fn made(&mut self, path: PathBuf, was: Option<PathBuf>) {
        if let Some(parent) = path.parent() {
            self.folder(parent);
        }
        // What was there before is gone from its old name, on purpose.
        self.made.retain(|m| m.path != path && Some(&m.path) != was.as_ref());
        push_capped(&mut self.made, Made { path, was });
    }
}

impl Evidence {
    /// Record a finished tool call. `out` is the tool's own answer.
    pub fn note(&self, tool: &str, args: &Value, out: &Value) {
        let failed = out.get("isError").and_then(Value::as_bool) == Some(true);
        let answer: Value = out.pointer("/content/0/text").and_then(Value::as_str).and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        let failed = failed || answer["ok"] == false;
        let arg = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").trim();
        let path = |k: &str| answer.get(k).and_then(Value::as_str).filter(|p| Path::new(p).is_absolute()).map(PathBuf::from);
        let mut t = self.0.lock().unwrap();
        match tool {
            "computer_files" if !failed => match arg("action").to_ascii_lowercase().as_str() {
                "write" | "edit" => {
                    if let Some(p) = path("path") {
                        t.made(p, None);
                    }
                }
                "mkdir" => {
                    if let Some(p) = path("created") {
                        t.folder(&p);
                        t.made(p, None);
                    }
                }
                "move" => {
                    if let (Some(from), Some(to)) = (path("from"), path("to")) {
                        t.made(to, Some(from));
                    }
                }
                "copy" => {
                    if let Some(p) = path("to") {
                        t.made(p, None);
                    }
                }
                "zip" => {
                    if let Some(p) = path("zip") {
                        let named = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                        t.made(if named { p } else { PathBuf::from(format!("{}.zip", p.display())) }, None);
                    }
                }
                "unzip" => {
                    if let Some(p) = path("extracted_to") {
                        t.folder(&p);
                    }
                }
                "list" => {
                    if let Some(p) = path("dir") {
                        t.folder(&p);
                    }
                }
                _ => {}
            },
            "browser_download" => match (failed, path("path")) {
                (false, Some(p)) => {
                    t.downloads_ok += 1;
                    t.made(p, None);
                }
                (true, _) => t.downloads_failed += 1,
                _ => {
                    if let Some(p) = path("download_dir") {
                        t.folder(&p);
                    }
                }
            },
            "use_terminal" => {
                t.loose = true;
                if let Some(p) = path("cwd") {
                    t.folder(&p);
                }
                t.outbound |= command_leaves(arg("command"));
            }
            "computer_schedule" if !failed => match arg("action").to_ascii_lowercase().as_str() {
                "delete" => {
                    let id = arg("id");
                    t.promises.iter_mut().filter(|p| p.id == id).for_each(|p| p.removed = true);
                }
                "schedule_once" | "create_routine" => {
                    if let Ok(r) = serde_json::from_value::<ComputerRoutine>(answer["routine"].clone()) {
                        t.promises.retain(|p| p.id != r.id);
                        push_capped(&mut t.promises, Promise { id: r.id, name: r.name, kind: r.kind, schedule: r.schedule, run_at_unix: r.run_at_unix, removed: false });
                    }
                }
                // Switched off on purpose is not a broken promise.
                "toggle" => {
                    let id = arg("id");
                    let off = args.get("enabled").and_then(Value::as_bool) != Some(true);
                    t.promises.iter_mut().filter(|p| p.id == id).for_each(|p| p.removed = off);
                }
                "run_now" => t.outbound = true,
                _ => {}
            },
            _ if !failed && (tool.starts_with("doc_") || tool == "computer_pdf") => {
                if let Some(p) = path("path").filter(|_| answer.get("doc_id").is_some()) {
                    t.made(p, None);
                }
            }
            "computer_macro" => {
                if arg("action") == "run" {
                    t.loose = true;
                    t.outbound = true;
                }
            }
            "connector_call" => {
                let mark = out.pointer("/_meta").and_then(|m| m.get(CALL_MARK)).and_then(Value::as_str);
                let answer = match mark {
                    Some("answered") => Answer::Result(out),
                    Some("refused") => Answer::Refused,
                    Some(_) => Answer::Lost,
                    // Stopped before it reached the service.
                    None => {
                        t.drafts += usize::from(out.pointer("/content/0/text").and_then(Value::as_str) == Some(DRAFTED));
                        return;
                    }
                };
                let input = args["arguments"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| args["arguments"].clone());
                match call(arg("server"), arg("tool"), &input, answer) {
                    Some(c) => push_capped(&mut t.calls, c),
                    // Nothing known that it reads: count it as something that may have left.
                    None => t.outbound |= !reads_only(arg("tool")),
                }
            }
            _ if crate::t3_code::bot_tools::gives_work(tool)
                || crate::code_threads::bot_tools::gives_work(tool) =>
            {
                t.outbound = true;
                let said = words(out.pointer("/content/0/text").and_then(Value::as_str).unwrap_or(""));
                let lost = [" unconfirmed ", " timed out ", " timeout "].iter().any(|p| said.contains(p));
                push_capped(&mut t.t3, if !failed { Receipt::Confirmed } else if lost { Receipt::Unknown } else { Receipt::Failed });
            }
            "handoff_to_bot" | "meet_chat" | "meet_speak" => t.outbound = true,
            "computer_act" | "dexter" | "dexter_act" => {
                t.loose = true;
                t.outbound |= desktop_leaves(args);
            }
            _ => {}
        }
    }

    /// Something was sent, paid or deleted through the gate, or an attempt was made to.
    pub fn pressed(&self) -> bool {
        let t = self.0.lock().unwrap();
        !t.presses.is_empty() || !t.calls.is_empty()
    }

    pub fn press_count(&self) -> usize {
        self.0.lock().unwrap().presses.len()
    }

    /// Something may have left this computer, so this run must never be repeated.
    pub fn may_have_left(&self) -> bool {
        let t = self.0.lock().unwrap();
        t.outbound || !t.presses.is_empty() || !t.calls.is_empty()
    }

    /// Called just before the button goes down: from here on it may have happened.
    pub fn pressing(&self, commit: &Commit, before: Option<PageView>) -> Option<usize> {
        let kind = commit.kind()?;
        let text = needle(commit);
        let host = match commit.page.strip_prefix("app://") {
            Some(app) => app.to_string(),
            None => crate::chrome_extension::extract_host(&commit.page).unwrap_or_default(),
        };
        let mut t = self.0.lock().unwrap();
        t.presses.push(Press { kind, text, host, before, receipt: Receipt::Unknown });
        Some(t.presses.len() - 1)
    }

    /// There was nothing to press after all.
    pub fn never_pressed(&self, press: usize) {
        let mut t = self.0.lock().unwrap();
        if press + 1 == t.presses.len() {
            t.presses.pop();
        }
    }

    /// What the page shows after the press.
    pub fn saw(&self, press: usize, after: &PageView) -> Receipt {
        let mut t = self.0.lock().unwrap();
        let Some(p) = t.presses.get_mut(press) else { return Receipt::Unknown };
        p.receipt = judge(p.kind, &p.text, p.before.as_ref(), after);
        p.receipt
    }

    /// The last press, with the text to look for, when a second look can still tell something.
    pub fn last_press(&self) -> Option<(usize, String)> {
        let t = self.0.lock().unwrap();
        t.presses.last().map(|p| (t.presses.len() - 1, p.text.clone()))
    }

    pub fn last_press_in_app(&self) -> bool {
        self.0.lock().unwrap().presses.last().and_then(|p| p.before.as_ref()).is_some_and(|b| b.url.starts_with("app://"))
    }

    /// The page at the end of the run. Text still in the box counts as unsent only if it is
    /// there both times.
    pub fn saw_again(&self, press: usize, after: &PageView) {
        let mut t = self.0.lock().unwrap();
        let Some(p) = t.presses.get_mut(press) else { return };
        let Some(before) = &p.before else { return };
        if !same_place(&before.url, &after.url) {
            if p.receipt == Receipt::Stuck {
                p.receipt = Receipt::Unknown;
            }
            return;
        }
        let now = judge(p.kind, &p.text, p.before.as_ref(), after);
        p.receipt = match (p.receipt, now) {
            (Receipt::Confirmed, Receipt::Failed) => Receipt::Failed,
            (Receipt::Confirmed, _) => Receipt::Confirmed,
            (_, Receipt::Confirmed) => Receipt::Confirmed,
            (Receipt::Failed, _) | (_, Receipt::Failed) => Receipt::Failed,
            (Receipt::Stuck, _) if after.boxed && !after.busy && after.shown <= before.shown => Receipt::Stuck,
            _ => Receipt::Unknown,
        };
    }

    /// No second look was possible, so text that sat in the box may have gone since.
    pub fn could_not_look_again(&self) {
        for p in &mut self.0.lock().unwrap().presses {
            if p.receipt == Receipt::Stuck {
                p.receipt = Receipt::Unknown;
            }
        }
    }

    pub fn press_findings(&self) -> Vec<Finding> {
        let t = self.0.lock().unwrap();
        let last = t.presses.len().saturating_sub(1);
        t.presses
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // Only the last press was looked at twice. The same words confirmed later are
                // either a second person or the bot's own second press; nobody can tell which.
                let later = t.presses[i + 1..].iter().any(|q| q.kind == p.kind && q.text == p.text && q.receipt == Receipt::Confirmed);
                let receipt = match p.receipt {
                    Receipt::Stuck if i != last => Receipt::Unknown,
                    Receipt::Failed if later => Receipt::Unknown,
                    r => r,
                };
                press_finding(p, receipt)
            })
            .chain(t.calls.iter().map(Call::finding))
            .collect()
    }
}

fn press_finding(p: &Press, receipt: Receipt) -> Finding {
    let place = if p.host.is_empty() { "the page".to_string() } else { p.host.clone() };
    let start = if p.host.is_empty() { "The page".to_string() } else { p.host.clone() };
    let what = match quote(&p.text) {
        Some(q) => format!("“{q}”"),
        None => "the message".into(),
    };
    let first = if what.starts_with('“') { what.clone() } else { "The message".into() };
    let (state, text) = match (receipt, p.kind) {
        (Receipt::Confirmed, Kind::Send) => (State::Confirmed, format!("{start} showed that {what} was sent.")),
        (Receipt::Confirmed, Kind::Money) => (State::Confirmed, format!("{start} showed that the payment or order went through.")),
        (Receipt::Confirmed, Kind::Delete) => (State::Confirmed, format!("{start} showed that it was deleted.")),
        (Receipt::Failed, Kind::Send) => (State::Missing, format!("{first} was not sent. {start} showed an error.")),
        (Receipt::Failed, Kind::Money) => (State::Missing, format!("The payment or order did not go through. {start} showed an error.")),
        (Receipt::Failed, Kind::Delete) => (State::Missing, format!("Nothing was deleted. {start} showed an error.")),
        (Receipt::Stuck, _) => (State::Missing, format!("{first} was not sent. It is still in the box on {place}.")),
        (Receipt::Unknown, Kind::Send) => (State::Unknown, format!("{start} did not show whether {what} was sent. Look there before sending it again.")),
        (Receipt::Unknown, Kind::Money) => (State::Unknown, format!("{start} did not show whether the payment or order went through. Look there before trying again.")),
        (Receipt::Unknown, Kind::Delete) => (State::Unknown, format!("{start} did not show whether it was deleted.")),
    };
    Finding::new(state, false, text)
}

fn quote(text: &str) -> Option<String> {
    let clean = crate::redact::redact_with_runtime(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = clean.chars().take(40).collect();
    (!short.is_empty()).then(|| if short.len() < clean.len() { format!("{}…", short.trim_end()) } else { short })
}

/// Commands that reach other people or destroy something.
fn command_leaves(command: &str) -> bool {
    let low = words(command);
    ["mail", "sendmail", "mutt", "msmtp", "ssh", "scp", "rsync", "sftp", "gh", "rm", "rmdir", "trash", "git push", "npm publish", "cargo publish", "telegram", "signal"]
        .iter()
        .any(|w| low.contains(&format!(" {w} ")))
        || (["curl", "wget", "http", "https"].iter().any(|w| low.contains(&format!(" {w} ")))
            && command.split_whitespace().any(|w| {
                matches!(w, "-d" | "-F" | "-T" | "--json" | "--upload-file" | "--form" | "POST" | "PUT" | "DELETE" | "PATCH")
                    || ["-X", "--request", "--data", "--post", "--method"].iter().any(|p| w.starts_with(p))
            }))
}

/// A desktop step that could press Send without the browser telling.
fn desktop_leaves(args: &Value) -> bool {
    let one = [args.clone()];
    let steps = args.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&one);
    steps.iter().any(|s| {
        let part = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        let enter = ["press_enter", "submit"].iter().any(|k| s.get(*k).and_then(Value::as_bool) == Some(true));
        let instruction = words(&part("instruction"));
        enter
            || part("key").contains("enter")
            || part("key").contains("return")
            || (part("action") == "click_text" && Commit::named(&part("text")).kind().is_some())
            || ["send", "post", "submit", "pay", "buy", "delete", "enter"].iter().any(|w| instruction.contains(&format!(" {w} ")))
    })
}

// ---------------------------------------------------------------------------------------------
// The receipt on the page
// ---------------------------------------------------------------------------------------------

/// What [`look_js`] reads. Kept in memory for the run, never written down.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PageView {
    pub url: String,
    /// The text sits in something a person can type in.
    pub boxed: bool,
    /// How often the text is on the page outside such a box.
    pub shown: u32,
    /// Short lines that speak of sending, paying, deleting or failing.
    pub lines: Vec<String>,
    /// The same, from elements made for notices and errors.
    pub alerts: Vec<String>,
    pub busy: bool,
    pub hash: String,
}

/// The longest thing that was typed. It is the message, not the address.
pub(crate) fn needle(commit: &Commit) -> String {
    let longest = commit.values.iter().map(|v| v.split_whitespace().collect::<Vec<_>>().join(" ")).max_by_key(|v| v.chars().count()).unwrap_or_default();
    longest.chars().take(200).collect()
}

/// Read the page once: one pass over its text, no change to it.
pub fn look_js(collect_roots: &str, text: &str) -> String {
    let needle = serde_json::to_string(&text.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!("(function() {{\n{collect_roots}\n{LOOK_JS}\nreturn lookAtPage({needle}, collectRoots());\n}})()")
}

const LOOK_JS: &str = include_str!("../../../extension/look.js");

fn same_place(a: &str, b: &str) -> bool {
    let bare = |u: &str| u.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').to_string();
    !a.is_empty() && bare(a) == bare(b)
}

/// Lines in `after` that were not in `before`, counting repeats.
fn fresh<'a>(before: &[String], after: &'a [String]) -> Vec<&'a str> {
    let mut old: Vec<&str> = before.iter().map(String::as_str).collect();
    after
        .iter()
        .map(String::as_str)
        .filter(|line| match old.iter().position(|o| o == line) {
            Some(i) => {
                old.swap_remove(i);
                false
            }
            None => true,
        })
        .collect()
}

fn judge(kind: Kind, text: &str, before: Option<&PageView>, after: &PageView) -> Receipt {
    let Some(before) = before else { return Receipt::Unknown };
    let same = same_place(&before.url, &after.url);
    let own = words(text);
    // The message itself may say "sent" or "error".
    let foreign = |line: &&str| own.trim().is_empty() || !own.contains(words(line).as_str());
    let alerts: Vec<&str> = fresh(&before.alerts, &after.alerts).into_iter().filter(foreign).collect();
    let lines: Vec<&str> = fresh(&before.lines, &after.lines).into_iter().filter(foreign).collect();
    if alerts.iter().any(|l| is_error(l) || (after.boxed && is_refusal(l))) {
        return Receipt::Failed;
    }
    if after.busy || lines.iter().any(|l| is_error(l)) {
        return Receipt::Unknown;
    }
    let notice = alerts.iter().chain(&lines).any(|l| is_receipt(kind, l, same));
    if kind != Kind::Send {
        return if notice { Receipt::Confirmed } else { Receipt::Unknown };
    }
    if !after.boxed && (notice || (same && after.shown > before.shown)) {
        return Receipt::Confirmed;
    }
    if after.boxed && same && !notice && before.hash == after.hash {
        return Receipt::Stuck;
    }
    Receipt::Unknown
}

const SENT_WORDS: [&str; 8] = ["sent", "submitted", "posted", "published", "delivered", "received", "tweeted", "scheduled"];

fn is_error(line: &str) -> bool {
    let low = words(line);
    let has = |p: &str| low.contains(&format!(" {p} "));
    if has("no error") || has("no errors") {
        return false;
    }
    if ["went wrong", "error occurred", "error has occurred", "try again", "network error", "unexpected error"].iter().any(|p| has(p)) {
        return true;
    }
    let list: Vec<&str> = low.split_whitespace().collect();
    let done = |w: &str| {
        matches!(w, "sent" | "send" | "delivered" | "deliver" | "posted" | "post" | "published" | "publish" | "submitted" | "submit" | "processed" | "process" | "completed" | "complete" | "placed" | "deleted" | "delete" | "removed" | "accepted")
    };
    let topic = |w: &str| {
        done(w) || matches!(w, "sending" | "delivery" | "message" | "email" | "submission" | "payment" | "order" | "transaction" | "card" | "upload" | "request" | "posting" | "comment" | "reply")
    };
    list.iter().enumerate().any(|(i, w)| match *w {
        "not" | "t" | "cannot" | "never" => list[i + 1..].iter().take(3).any(|n| done(n)),
        "unable" | "failed" | "failure" | "fail" | "error" | "declined" | "rejected" | "undelivered" | "unsuccessful" => *w == "undelivered" || list.iter().any(|n| topic(n)),
        _ => false,
    })
}

/// The page asks for something before it will send.
fn is_refusal(line: &str) -> bool {
    let low = words(line);
    [" is required ", " are required ", " required field ", " invalid ", " please enter ", " please fill ", " please select ", " please choose ", " please add ", " can t be blank "].iter().any(|p| low.contains(p))
}

fn is_receipt(kind: Kind, line: &str, same_page: bool) -> bool {
    let low = words(line);
    let has = |p: &str| low.contains(&format!(" {p} "));
    if line.contains('?') || low.split_whitespace().count() > 24 || is_error(line) || ["not", "will", "when", "if", "to be", "before", "recently", "can", "draft"].iter().any(|p| has(p)) {
        return false;
    }
    let list: Vec<&str> = low
        .split_whitespace()
        .skip_while(|w| matches!(*w, "your" | "the" | "a" | "success" | "successfully" | "done" | "great" | "ok" | "all" | "1"))
        .collect();
    let thanks = low.starts_with(" thank you ") || low.starts_with(" thanks ");
    let near = |nouns: &[&str], verbs: &[&str]| list.first().is_some_and(|w| nouns.contains(w)) && list.iter().skip(1).take(5).any(|w| verbs.contains(w));
    match kind {
        Kind::Send => {
            let nouns = [
                "message", "email", "e", "mail", "reply", "comment", "post", "tweet", "invitation", "invite", "form", "application", "response", "feedback", "review", "request",
                "submission", "enquiry", "inquiry", "report", "story", "letter", "note", "file", "photo", "answer", "entry",
            ];
            let bare = same_page && list.first().is_some_and(|w| SENT_WORDS[..7].contains(w)) && list[1..].iter().all(|w| matches!(*w, "just" | "now" | "successfully"));
            near(&nouns, &SENT_WORDS)
                || (nouns.contains(list.first().unwrap_or(&"")) && list.len() == 2 && list[1] == "successful")
                || bare
                || has("received your")
                || has("got your message")
                || (thanks && nouns.iter().chain(&["contacting", "submitting", "reaching", "applying", "registering", "touch", "writing", "order"]).any(|n| has(n)))
        }
        Kind::Money => {
            let nouns = ["order", "payment", "purchase", "donation", "transfer", "booking", "transaction"];
            near(&nouns, &["placed", "confirmed", "successful", "succeeded", "complete", "completed", "received", "accepted", "sent", "approved"]) || (thanks && nouns.iter().any(|n| has(n)))
        }
        Kind::Delete => {
            has("moved to trash")
                || has("moved to the trash")
                || has("moved to bin")
                || (list.len() <= 10
                    && list.iter().position(|w| matches!(*w, "deleted" | "removed" | "erased")).is_some_and(|i| i > 0 || (same_page && list.len() == 1)))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What the bot says it did
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileClaim {
    /// As the reply names it, without folders.
    name: String,
    /// Where it must be: the tool's own answer, or a full path in the reply.
    exact: Vec<PathBuf>,
    /// The reply names this folder.
    folder: Option<PathBuf>,
    /// Folders this run used.
    known: Vec<PathBuf>,
    said: bool,
    /// "I saved it" and not "it was saved", which may be old news.
    sure: bool,
    /// Only a tool named the path, and a later command may have moved it.
    drifted: bool,
    /// Nothing in this run could have put it anywhere else.
    nowhere_else: bool,
    may_be_empty: bool,
}

#[derive(Debug, Clone)]
pub struct Claims {
    files: Vec<FileClaim>,
    promises: Vec<Promise>,
    /// A reminder the reply speaks of that no tool of ours set. True when nothing else could have.
    loose_promise: Option<bool>,
    said_sent: Option<Kind>,
    /// All that happened is a draft waiting for the person's yes.
    only_drafted: bool,
    /// The person asked to give work to T3 Code and the reply sounds as if that was done. The
    /// newest answer of T3 Code, or none when it was never asked.
    t3: Option<Option<Receipt>>,
}

impl Claims {
    /// It says T3 Code has the work, and nothing was ever sent there.
    pub fn owes_t3(&self) -> bool {
        self.t3 == Some(None)
    }

    /// The reply says something was sent, paid or deleted.
    pub fn says_sent(&self) -> bool {
        self.said_sent.is_some()
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.promises.is_empty() && self.loose_promise.is_none() && self.said_sent.is_none() && self.t3.is_none()
    }
}

#[derive(Debug, Clone)]
struct Tok {
    text: String,
    quoted: bool,
}

const DOC_EXT: &[&str] = &[
    "xlsx", "xls", "csv", "tsv", "docx", "doc", "pdf", "pptx", "ppt", "txt", "md", "rtf", "odt", "ods", "odp", "png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "mp3", "wav", "m4a", "mp4",
    "mov", "mkv", "webm", "zip", "tar", "gz", "7z", "rar", "json", "xml", "yaml", "yml", "html", "epub", "ics", "log",
];
const CODE_EXT: &[&str] = &["py", "rs", "js", "ts", "tsx", "jsx", "css", "sh", "toml", "ini", "sql", "ipynb", "go", "java", "c", "h", "cpp", "rb", "php"];

impl Tok {
    fn is_file(&self) -> bool {
        let t = &self.text;
        if t.contains("://") || t.contains('@') || t.contains('*') || t.starts_with("www.") || t.ends_with('/') {
            return false;
        }
        let base = t.rsplit(['/', '\\']).next().unwrap_or("");
        let Some((stem, ext)) = base.rsplit_once('.') else { return false };
        let ext = ext.to_ascii_lowercase();
        !stem.is_empty() && (DOC_EXT.contains(&ext.as_str()) || ((self.quoted || t.contains('/')) && CODE_EXT.contains(&ext.as_str())))
    }

    fn word(&self) -> String {
        if self.is_file() {
            return "\u{1}".into();
        }
        let low = self.text.to_lowercase().replace('’', "'");
        match low.trim_matches(|c: char| !c.is_alphanumeric()) {
            "i've" | "we've" => "i".into(),
            "i'll" | "we'll" => "will".into(),
            "i'd" => "would".into(),
            "cannot" => "not".into(),
            w if w.ends_with("n't") => "not".into(),
            w => w.to_string(),
        }
    }
}

/// Words and names of one sentence. Text in backticks or quotes, and link targets, stay whole.
fn tokens(sentence: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<Tok>| {
        for w in plain.split_whitespace() {
            let t = w.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '*' | '_' | ',' | ';' | ':' | '!' | '?' | '“' | '”' | '<' | '>')).trim_end_matches('.');
            if !t.is_empty() {
                out.push(Tok { text: t.to_string(), quoted: false });
            }
        }
        plain.clear();
    };
    let mut rest = sentence;
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        if c == '[' && let Some(mid) = tail.find("](") && let Some(end) = tail[mid..].find(')') {
            flush(&mut plain, &mut out);
            let target = tail[mid + 2..mid + end].trim_start_matches("file://").replace("%20", " ");
            let local = target.starts_with('/') || target.starts_with("~/");
            out.push(Tok { text: if local { target } else { tail[..mid].trim_matches(['`', '*']).to_string() }, quoted: true });
            rest = &tail[mid + end + 1..];
            continue;
        }
        let close = match c {
            '`' | '"' => Some(c.to_string()),
            '“' => Some("”".into()),
            '*' if tail.starts_with('*') => Some("**".into()),
            _ => None,
        };
        if let Some(close) = close {
            let inner = if c == '*' { &tail[1..] } else { tail };
            if let Some(end) = inner.find(&close) {
                let span = Tok { text: inner[..end].trim().trim_matches('`').to_string(), quoted: true };
                if span.is_file() || span.text.starts_with("~/") || span.text.starts_with('/') {
                    flush(&mut plain, &mut out);
                    out.push(span);
                } else {
                    plain.push(' ');
                    plain.push_str(&span.text);
                    plain.push(' ');
                }
                rest = &inner[end + close.len()..];
                continue;
            }
        }
        plain.push(c);
        rest = tail;
    }
    flush(&mut plain, &mut out);
    out
}

const MADE: &[&str] = &["saved", "created", "made", "wrote", "written", "exported", "downloaded", "moved", "copied", "renamed", "generated", "zipped", "converted", "built", "placed", "put", "stored"];
const SENT: &[&str] = &["sent", "emailed", "messaged", "texted", "posted", "submitted", "published", "replied", "paid", "ordered", "bought", "purchased", "deleted"];
const SET: &[&str] = &["set", "scheduled", "created", "added"];
const DOUBT: &[&str] = &["not", "no", "could", "would", "will", "should", "might", "may", "can", "if", "when", "once", "until", "unless", "never", "nothing", "nor", "failed", "try", "tried", "asked", "to"];
const OLD_NEWS: &[&str] = &["already", "earlier", "yesterday", "previously", "last", "ago"];

/// Where in `list` the bot says it did one of `verbs` itself: the word's place, and whether it is
/// in the bot's own voice.
fn did(list: &[String], verbs: &[&str]) -> Option<(usize, bool)> {
    if list.iter().any(|w| OLD_NEWS.contains(&w.as_str())) {
        return None;
    }
    let doubt = |from: usize, to: usize| list[from..to].iter().any(|w| DOUBT.contains(&w.as_str()));
    (0..list.len()).filter(|&i| verbs.contains(&list[i].as_str())).find_map(|i| {
        let own = (i.saturating_sub(4)..i).rev().find(|&j| matches!(list[j].as_str(), "i" | "we"));
        if let Some(j) = own {
            // "the one you saved" sits after the bot's own "I" too.
            return (!doubt(j, i) && !list[j..i].iter().any(|w| matches!(w.as_str(), "you" | "they" | "that"))).then_some((i, true));
        }
        if list[..i].iter().all(|w| matches!(w.as_str(), "done" | "also" | "successfully" | "and" | "then" | "finally" | "ok" | "okay" | "")) {
            return Some((i, true));
        }
        if i > 0 && list[i - 1] == "\u{1}" && !doubt(0, i) {
            return Some((i, false));
        }
        let passive = list[..i].iter().rev().find(|w| !matches!(w.as_str(), "successfully" | "now" | "also"));
        let by_other = list.get(i + 1).is_some_and(|w| w == "by");
        (passive.is_some_and(|w| matches!(w.as_str(), "been" | "is" | "are" | "was" | "were")) && !by_other && !doubt(0, i)).then_some((i, false))
    })
}

/// Sentences, with the opening line of a list repeated in front of each of its items.
fn sentences(reply: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lead: Option<String> = None;
    let mut fenced = false;
    for line in reply.lines().take(400) {
        let line = line.trim();
        if line.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.is_empty() || line.starts_with('>') {
            continue;
        }
        let item = line.trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | '+') || c.is_ascii_digit()).trim_start_matches(['.', ')']);
        let bullet = item.len() < line.len() && item.starts_with(' ');
        if !bullet {
            lead = line.strip_suffix(':').map(str::to_string);
        }
        let body = if bullet { item.trim() } else { line };
        let mut start = 0;
        let bytes = body.as_bytes();
        for i in 0..bytes.len() {
            let end = i + 1 == bytes.len();
            if end || (matches!(bytes[i], b'.' | b'!' | b'?') && bytes[i + 1] == b' ') {
                let part = &body[start..=i];
                start = i + 1;
                if part.trim_end().ends_with('?') || part.trim().is_empty() {
                    continue;
                }
                out.push(match (&lead, bullet) {
                    (Some(lead), true) => format!("{lead} {part}"),
                    _ => part.trim().to_string(),
                });
            }
        }
    }
    out
}

/// Tools that only look, or only talk to the person.
fn only_looks(step: &ComputerStep) -> bool {
    let tool = normalize_tool_name(&step.tool);
    let acts = |list: &[&str]| list.iter().any(|a| step.summary.starts_with(&format!("{tool} {a}")));
    match tool {
        "computer_files" => !acts(&["write", "edit", "move", "copy", "mkdir", "zip", "unzip"]),
        "computer_schedule" => acts(&["list"]),
        "report_milestone" | "tell_person" | "finish_goal" | "request_human_intervention" | "request_secret" | "computer_screen" | "browser_dom" | "browser_extract" | "computer_inspect_point" | "list_bots" | "connector_tools"
        | "t3_code_status" | "t3_code_threads" | "t3_code_read" | "t3_code_environments" | "code_threads" | "code_read" | "web_search" | "web_fetch" | "read_file" | "doc_inspect" | "routine_offer" | "render_ui_preview" => true,
        _ => tool.starts_with("user_memory"),
    }
}

/// The person asked to give work to T3 Code: "queue it", "add this in queue as well", "send this to T3".
fn asks_for_t3(request: &str) -> bool {
    let low = words(request);
    let mut rest = low.trim();
    for lead in ["please ", "can you ", "could you ", "ok ", "okay ", "yes ", "now ", "then ", "also ", "just "] {
        rest = rest.strip_prefix(lead).unwrap_or(rest);
    }
    let mut first = rest.split_whitespace();
    let verb = first.next().is_some_and(|w| matches!(w, "add" | "put" | "queue" | "send" | "give" | "tell" | "start" | "delegate" | "launch" | "prompt" | "submit" | "hand" | "pass"));
    verb && !first.next().is_some_and(|w| matches!(w, "me" | "us")) && [" queue ", " t3 ", " thread "].iter().any(|w| low.contains(w))
}

/// A sentence says, or lets one believe, that the work is with T3 Code.
fn sounds_given(reply: &str) -> bool {
    sentences(reply).iter().map(|s| words(s)).any(|s| {
        let has = |list: &[&str]| s.split_whitespace().any(|w| list.contains(&w));
        has(&["queue", "queued", "added", "sent", "submitted", "started", "delegated", "processed", "launched", "scheduled", "delivered", "handed", "active"])
            && !has(&["not", "nothing", "cannot", "t", "failed", "denied", "unable", "which"])
    })
}

/// The person asked for something to be made, sent or set now.
fn asks_for_work(request: &str) -> bool {
    let low = words(request);
    let mut rest = low.trim();
    for lead in ["please ", "can you ", "could you ", "would you ", "hey ", "ok ", "now "] {
        rest = rest.strip_prefix(lead).unwrap_or(rest);
    }
    let first = rest.split_whitespace().next().unwrap_or("");
    matches!(
        first,
        "make" | "create" | "save" | "write" | "download" | "move" | "rename" | "copy" | "export" | "generate" | "put" | "zip" | "convert" | "remind" | "schedule" | "set" | "build" | "send" | "email" | "message"
            | "text" | "post" | "submit" | "reply" | "tell" | "pay" | "order" | "buy" | "wake"
    )
}

const HOME_FOLDERS: [&str; 6] = ["Documents", "Downloads", "Desktop", "Pictures", "Music", "Videos"];

/// Fold `..` and `.` away without asking the disk.
fn plain_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn full_path(raw: &str, home: &Path) -> Option<PathBuf> {
    if let Some(rest) = raw.strip_prefix("~/") {
        return Some(plain_path(&home.join(rest)));
    }
    Path::new(raw).is_absolute().then(|| plain_path(Path::new(raw)))
}

fn folder_of(tok: &Tok, home: &Path) -> Option<PathBuf> {
    let t = tok.text.trim_end_matches('/');
    if t.starts_with("~/") || (t.starts_with('/') && t.len() > 1) {
        return full_path(t, home);
    }
    let first = t.split('/').next().unwrap_or("");
    HOME_FOLDERS.contains(&first).then(|| plain_path(&home.join(t)))
}

impl Evidence {
    /// What has to be true if the reply is. Reads text only; the disk is not touched.
    pub fn claims(&self, request: &str, reply: &str, steps: &[ComputerStep], home: &Path) -> Claims {
        let t = self.0.lock().unwrap();
        let acted = steps.iter().any(|s| !only_looks(s));
        let mut out = Claims { files: Vec::new(), promises: Vec::new(), loose_promise: None, said_sent: None, only_drafted: false, t3: None };
        // Something done on the screen or elsewhere may be another queue.
        let only_t3 = !t.loose && t.presses.is_empty() && t.calls.is_empty() && (!t.outbound || !t.t3.is_empty());
        let near_t3 = steps.iter().any(|s| {
            let n = normalize_tool_name(&s.tool);
            n.starts_with("t3_code_") || matches!(n, "code_threads" | "code_read" | "code_start" | "code_send" | "code_answer" | "code_stop")
        }) || words(request).contains(" t3 ");
        if only_t3 && near_t3 && asks_for_t3(request) && sounds_given(reply) {
            out.t3 = Some(t.t3.last().copied());
        }
        // Talk about earlier work is not a claim about this run.
        if !acted && !asks_for_work(request) {
            return out;
        }
        let may_be_empty = [" empty ", " blank "].iter().any(|w| words(request).contains(w));
        let base = FileClaim {
            name: String::new(),
            exact: Vec::new(),
            folder: None,
            known: t.folders.iter().rev().take(8).cloned().collect(),
            said: true,
            sure: true,
            drifted: false,
            nowhere_else: !acted,
            may_be_empty,
        };
        let mut says_reminder = false;
        for sentence in sentences(reply) {
            let toks = tokens(&sentence);
            let list: Vec<String> = toks.iter().map(Tok::word).collect();
            if let Some((i, _)) = did(&list, SENT)
                && !list.get(i + 1).is_some_and(|w| matches!(w.as_str(), "you" | "below" | "here"))
            {
                out.said_sent = Some(match list[i].as_str() {
                    "paid" | "ordered" | "bought" | "purchased" => Kind::Money,
                    "deleted" => Kind::Delete,
                    _ => Kind::Send,
                });
            }
            says_reminder |= did(&list, SET).is_some() && list.iter().any(|w| matches!(w.as_str(), "reminder" | "reminders" | "routine" | "alarm"));
            let Some((verb, sure)) = did(&list, MADE) else { continue };
            // Only the part of the sentence that belongs to the verb.
            let stop = (verb + 1..toks.len()).find(|&i| matches!(list[i].as_str(), "but" | "while" | "which" | "instead" | "without" | "because")).unwrap_or(toks.len());
            let range = if sure { verb + 1..stop } else { 0..stop };
            let folder = toks[range.clone()].iter().filter(|t| !t.is_file()).find_map(|t| folder_of(t, home));
            for i in range.clone() {
                if !toks[i].is_file() || out.files.len() >= MAX_CLAIMS {
                    continue;
                }
                let source = list[i.saturating_sub(2)..i].iter().any(|w| matches!(w.as_str(), "from" | "using" | "replacing" | "on" | "of" | "deleted" | "removed" | "opened" | "read" | "original" | "like"))
                    || (i + 2 < stop + 1 && matches!(list.get(i + 1).map(String::as_str), Some("to" | "as" | "into" | "" | "→")) && (i + 2..stop.min(i + 5)).any(|j| toks[j].is_file()));
                if source {
                    continue;
                }
                let raw = toks[i].text.as_str();
                let name = raw.rsplit('/').next().unwrap_or(raw).to_string();
                let mut claim = FileClaim { name: name.clone(), folder: folder.clone(), sure, ..base.clone() };
                let by_tool = t.made.iter().rev().find(|m| [Some(&m.path), m.was.as_ref()].into_iter().flatten().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name))));
                if let Some(path) = full_path(raw, home) {
                    claim.exact.push(path);
                } else if let Some(m) = by_tool {
                    claim.name = m.path.file_name().map_or(name, |n| n.to_string_lossy().into_owned());
                    claim.exact.push(m.path.clone());
                    claim.drifted = t.loose;
                } else if raw.contains('/') {
                    let (dir, _) = raw.rsplit_once('/').unwrap_or(("", raw));
                    match folder_of(&Tok { text: dir.into(), quoted: true }, home) {
                        Some(dir) => claim.exact.push(dir.join(&claim.name)),
                        None => claim.known = claim.known.iter().map(|k| plain_path(&k.join(dir))).collect(),
                    }
                }
                let download = list[verb] == "downloaded" && t.downloads_failed > 0 && t.downloads_ok == 0;
                claim.nowhere_else |= download && !t.loose;
                if !out.files.iter().any(|c| c.name == claim.name && c.exact == claim.exact) {
                    out.files.push(claim);
                }
            }
        }
        // Made by a tool but not mentioned: worth showing when it is there, never worth an alarm.
        for m in t.made.iter().rev() {
            if out.files.len() < MAX_CLAIMS && !out.files.iter().any(|c| c.exact.contains(&m.path)) {
                let name = m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                out.files.push(FileClaim { name, exact: vec![m.path.clone()], said: false, ..base.clone() });
            }
        }
        let gone = words(reply);
        let says_gone = ["removed", "deleted", "cancelled", "canceled", "stopped", "off", "undone"].iter().any(|w| gone.contains(&format!(" {w} ")));
        out.promises = t.promises.iter().filter(|p| !p.removed || (says_reminder && !says_gone && t.promises.iter().all(|p| p.removed))).take(MAX_CLAIMS).cloned().collect();
        if says_reminder && t.promises.is_empty() {
            out.loose_promise = Some(!acted);
        }
        if !t.presses.is_empty() || t.calls.iter().any(|c| matches!(c.act, Act::Press(_))) {
            out.said_sent = None;
        }
        out.only_drafted = t.drafts > 0 && !t.outbound;
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Looking
// ---------------------------------------------------------------------------------------------

/// Where the check may look, and since when a change counts.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    pub work: PathBuf,
    /// Unix seconds.
    pub started: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    Fresh(u64),
    Folder,
    Empty,
    Stale,
    Absent,
    /// Outside the person's home and the bot's folder, or private, or not readable.
    Closed,
}

struct Looker<'a> {
    at: &'a Places,
    until: Instant,
    entries: usize,
}

impl Looker<'_> {
    fn inside(&self, path: &Path) -> bool {
        let real = |root: &Path| tm_harness::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        [&self.at.home, &self.at.work].into_iter().any(|root| path.starts_with(root) || path.starts_with(real(root)))
    }

    fn probe(&self, path: &Path) -> Probe {
        if !self.inside(path) || crate::computer_platform::is_sensitive_path(path) {
            return Probe::Closed;
        }
        // Follow links one step at a time, so a link never leads the check out of the home folder.
        let mut real = path.to_path_buf();
        for _ in 0..4 {
            let Some(parent) = real.parent() else { return Probe::Closed };
            match tm_harness::paths::canonicalize(parent) {
                Ok(dir) if self.inside(&dir) => real = dir.join(real.file_name().unwrap_or_default()),
                Ok(_) => return Probe::Closed,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Probe::Absent,
                Err(_) => return Probe::Closed,
            }
            let meta = match std::fs::symlink_metadata(&real) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Probe::Absent,
                Err(_) => return Probe::Closed,
            };
            if !meta.file_type().is_symlink() {
                return if meta.is_dir() {
                    Probe::Folder
                } else if !self.changed(&meta) {
                    Probe::Stale
                } else if meta.len() == 0 {
                    Probe::Empty
                } else {
                    Probe::Fresh(meta.len())
                };
            }
            let Ok(target) = std::fs::read_link(&real) else { return Probe::Closed };
            real = plain_path(&real.parent().unwrap_or(Path::new("/")).join(target));
            if !self.inside(&real) {
                return Probe::Closed;
            }
        }
        Probe::Closed
    }

    /// Changed since the run began. A move keeps the old writing time, so the inode's own time
    /// counts too. Whole seconds are compared, with one to spare.
    fn changed(&self, meta: &std::fs::Metadata) -> bool {
        let secs = |t: std::io::Result<std::time::SystemTime>| t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        #[cfg(unix)]
        let inode = u64::try_from(std::os::unix::fs::MetadataExt::ctime(meta)).unwrap_or(0);
        #[cfg(not(unix))]
        let inode = secs(meta.created());
        secs(meta.modified()).max(inode) + 1 >= self.at.started
    }

    fn list(&mut self, dir: &Path) -> Option<Vec<(String, bool)>> {
        if !self.inside(dir) || !tm_harness::paths::canonicalize(dir).is_ok_and(|d| self.inside(&d)) {
            return None;
        }
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            self.entries += 1;
            if self.entries > MAX_ENTRIES || Instant::now() > self.until {
                return None;
            }
            out.push((entry.file_name().to_string_lossy().into_owned(), entry.file_type().is_ok_and(|t| t.is_dir())));
        }
        Some(out)
    }

    /// Look for `name` in `dir` and two levels below. `None` when not everything could be read.
    fn search(&mut self, dir: &Path, name: &str) -> Option<Vec<PathBuf>> {
        let mut found = Vec::new();
        let mut whole = true;
        let mut queue = vec![(dir.to_path_buf(), 0)];
        while let Some((dir, depth)) = queue.pop() {
            let Some(entries) = self.list(&dir) else {
                whole &= !dir.exists();
                continue;
            };
            for (entry, is_dir) in entries {
                if entry.eq_ignore_ascii_case(name) {
                    found.push(dir.join(&entry));
                } else if is_dir && !entry.starts_with('.') {
                    if depth < 2 { queue.push((dir.join(entry), depth + 1)) } else { whole = false }
                }
            }
        }
        (whole || !found.is_empty()).then_some(found)
    }

    /// A download still on its way, or a file whose name only differs a little: "report (1).pdf".
    fn nearly(&mut self, dir: &Path, name: &str) -> Option<String> {
        let simple = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        let stem = simple(stem);
        let entries = self.list(dir)?;
        entries.into_iter().filter(|(_, is_dir)| !is_dir).map(|(n, _)| n).find(|other| {
            let (s, e) = other.rsplit_once('.').unwrap_or((other, ""));
            let partial = matches!(e, "crdownload" | "part" | "tmp");
            let close = !stem.is_empty() && e.eq_ignore_ascii_case(ext) && !simple(s).is_empty() && (simple(s).contains(&stem) || stem.contains(&simple(s)));
            (partial || close) && matches!(self.probe(&dir.join(other)), Probe::Fresh(_) | Probe::Empty)
        })
    }

    fn folder_name(&self, dir: &Path) -> String {
        if dir == self.at.home {
            return "your home folder".into();
        }
        match dir.strip_prefix(&self.at.home) {
            Ok(rest) if !dir.starts_with(&self.at.work) => rest.display().to_string(),
            _ => "the bot's own folder".into(),
        }
    }

    fn file(&mut self, c: &FileClaim) -> Option<Finding> {
        let say = |state, text: String| Some(Finding::new(state, true, text));
        let name = &c.name;
        let mut unsure: Option<String> = None;
        let mut closed = false;
        for path in &c.exact {
            let place = self.folder_name(path.parent().unwrap_or(Path::new("/")));
            match self.probe(path) {
                Probe::Fresh(size) if c.said || !path.starts_with(&self.at.work) => return say(State::Confirmed, format!("{name} is in {place}, {}.", size_text(size))),
                Probe::Folder => return say(State::Confirmed, format!("The folder {name} is in {place}.")),
                Probe::Empty if c.said && c.may_be_empty => return say(State::Confirmed, format!("{name} is in {place}, and it is empty.")),
                Probe::Empty if c.said => return say(State::Missing, format!("{name} is in {place}, but it is empty.")),
                Probe::Stale if c.said && c.sure => return say(State::Missing, format!("{name} is in {place}, but it did not change during this job.")),
                Probe::Stale => unsure = Some(format!("{name} is in {place}, but it is older than this job.")),
                Probe::Closed => closed = true,
                _ => {}
            }
        }
        if !c.said {
            return None;
        }
        if closed {
            return say(State::Unknown, format!("{name} is outside your home folder, so it was not looked at."));
        }
        let mut dirs: Vec<PathBuf> = c.folder.iter().chain(&c.known).cloned().collect();
        if c.exact.is_empty() || c.drifted {
            dirs.extend(["Documents", "Downloads", "Desktop", "Documents/Taskmaster", "Downloads/Taskmaster"].iter().map(|d| self.at.home.join(d)));
        }
        for dir in &dirs {
            let place = self.folder_name(dir);
            let named = c.folder.as_ref() == Some(dir);
            match self.probe(&dir.join(name)) {
                Probe::Fresh(size) => return say(State::Confirmed, format!("{name} is in {place}, {}.", size_text(size))),
                Probe::Empty if c.may_be_empty => return say(State::Confirmed, format!("{name} is in {place}, and it is empty.")),
                Probe::Empty => return say(State::Missing, format!("{name} is in {place}, but it is empty.")),
                Probe::Stale if named && c.sure => return say(State::Missing, format!("{name} is in {place}, but it did not change during this job.")),
                Probe::Stale => unsure = Some(format!("{name} is in {place}, but it is older than this job.")),
                _ => {}
            }
        }
        let mut searched = false;
        if let Some(dir) = &c.folder
            && let Some(found) = self.search(dir, name)
        {
            for path in &found {
                if let Probe::Fresh(size) = self.probe(path) {
                    let place = self.folder_name(path.parent().unwrap_or(dir));
                    return say(State::Confirmed, format!("{name} is in {place}, {}.", size_text(size)));
                }
            }
            searched = found.is_empty();
        }
        if let Some(text) = unsure {
            return say(State::Unknown, text);
        }
        let expected: Option<PathBuf> = c.exact.first().and_then(|p| p.parent()).map(Path::to_path_buf).or_else(|| c.folder.clone());
        for dir in expected.iter().chain(&dirs) {
            if let Some(other) = self.nearly(dir, name) {
                return say(State::Unknown, format!("{name} was not found, but {other} is in {}.", self.folder_name(dir)));
            }
        }
        let certain = (!c.exact.is_empty() && !c.drifted) || searched || c.nowhere_else;
        match (certain && Instant::now() <= self.until, expected) {
            (true, Some(dir)) => say(State::Missing, format!("{name} is not in {}.", self.folder_name(&dir))),
            (true, None) => say(State::Missing, format!("{name} was not found.")),
            (false, _) => say(State::Unknown, format!("{name} was not found in the folders this job used.")),
        }
    }
}

fn size_text(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", (bytes + 512) / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn when_text(unix: u64, now: &WallClock) -> String {
    let local = |t: u64| crate::time::utc_components((t as i64 + now.offset_secs).max(0) as u64);
    let (_, month, day, hour, min, _, dow) = local(unix);
    let clock = format!("{hour:02}:{min:02}");
    if (month, day) == (local(now.unix_secs).1, local(now.unix_secs).2) && unix < now.unix_secs + 86_400 {
        return format!("today at {clock}");
    }
    let days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    format!("{}, {day} {} at {clock}", days[dow as usize % 7], months[(month as usize).saturating_sub(1) % 12])
}

fn promise(p: &Promise, store: &[ComputerRoutine], now: &WallClock) -> Finding {
    let name = quote(&p.name).map_or("The promise".to_string(), |n| format!("“{n}”"));
    let say = |state, text| Finding::new(state, true, text);
    let due = p.run_at_unix.is_some_and(|t| t <= now.unix_secs + 60);
    let Some(r) = store.iter().find(|r| r.id == p.id) else {
        // A finished one-shot may be cleared away by itself.
        return if due { say(State::Unknown, format!("{name} was due and is no longer listed.")) } else { say(State::Missing, format!("{name} is not set.")) };
    };
    if r.kind == "once" && r.run_count > 0 {
        return say(State::Confirmed, format!("{name} was set and has run."));
    }
    if !r.enabled {
        return if due { say(State::Unknown, format!("{name} was due and is no longer waiting.")) } else { say(State::Missing, format!("{name} is saved but turned off.")) };
    }
    if r.kind != p.kind || r.schedule != p.schedule || r.run_at_unix != p.run_at_unix {
        return say(State::Missing, format!("{name} is set, but for another time."));
    }
    let next = r.run_at_unix.or(r.next_run_unix).or_else(|| (r.kind == "cron").then(|| crate::scheduler::next_cron_unix(&r.schedule, now)).flatten());
    let when = next.map(|t| when_text(t, now));
    say(
        State::Confirmed,
        match when {
            Some(when) if r.kind == "once" => format!("{name} is set for {when}."),
            Some(when) => format!("{name} is set. It next runs {}{when}.", if when.starts_with("today") { "" } else { "on " }),
            None => format!("{name} is set."),
        },
    )
}

/// Look at the world. Blocking, and bounded by [`LOOK_BUDGET`] and the claims.
fn look(evidence: &Evidence, claims: &Claims, at: &Places, routines: impl FnOnce() -> (Vec<ComputerRoutine>, WallClock)) -> Vec<Finding> {
    let mut out = evidence.press_findings();
    match claims.t3 {
        Some(None) => out.push(Finding::new(State::Missing, true, "Nothing was sent to T3 Code in this turn, and nothing was put in a queue.".into())),
        Some(Some(Receipt::Confirmed)) => out.push(Finding::new(State::Confirmed, false, "T3 Code answered that it has the message.".into())),
        Some(Some(Receipt::Failed)) => out.push(Finding::new(State::Missing, false, "T3 Code answered with an error, so nothing was sent.".into())),
        Some(Some(_)) => out.push(Finding::new(State::Unknown, false, "T3 Code did not say whether the message arrived. Look there before sending it again.".into())),
        None => {}
    }
    match claims.said_sent.filter(|_| claims.t3.is_none()) {
        Some(_) if claims.only_drafted => out.push(Finding::new(State::Missing, false, "Nothing was sent yet. The draft waits in your Inbox for your yes.".into())),
        Some(Kind::Send) => out.push(Finding::new(State::Unknown, false, "No receipt was seen for what was sent.".into())),
        Some(Kind::Money) => out.push(Finding::new(State::Unknown, false, "No receipt was seen for the payment or order.".into())),
        _ => {}
    }
    if !claims.promises.is_empty() || claims.loose_promise.is_some() {
        let (store, now) = routines();
        out.extend(claims.promises.iter().map(|p| promise(p, &store, &now)));
        if let Some(nothing_else) = claims.loose_promise {
            let since = |r: &ComputerRoutine| crate::time::parse_rfc3339(&r.created_at).is_none_or(|t| t + 1 >= at.started);
            match store.iter().find(|r| r.enabled && since(r)) {
                Some(r) => out.push(promise(&Promise { id: r.id.clone(), name: r.name.clone(), kind: r.kind.clone(), schedule: r.schedule.clone(), run_at_unix: r.run_at_unix, removed: false }, &store, &now)),
                None if nothing_else => out.push(Finding::new(State::Missing, true, "The reminder is not set.".into())),
                None => out.push(Finding::new(State::Unknown, false, "The reminder is not in Promises. It may be set somewhere else.".into())),
            }
        }
    }
    let mut looker = Looker { at, until: Instant::now() + LOOK_BUDGET, entries: 0 };
    out.extend(claims.files.iter().filter_map(|c| looker.file(c)));
    out
}

/// Check a finished turn. `owed` is what the turn before left missing: a second reply that no
/// longer mentions it does not make it done.
pub async fn check(evidence: &std::sync::Arc<Evidence>, mut claims: Claims, owed: &mut Option<Claims>, at: Places) -> Vec<Finding> {
    if let Some(before) = owed.take() {
        for old in before.files {
            if old.said && !claims.files.iter().any(|c| c.said && c.name == old.name) {
                claims.files.push(old);
            }
        }
        let known = |id: &str| claims.promises.iter().any(|p| p.id == id);
        let old: Vec<Promise> = before.promises.into_iter().filter(|p| !known(&p.id)).collect();
        // One that was set again has a new id. The old one is then not owed any more.
        if claims.promises.is_empty() {
            claims.promises = old;
        } else {
            let again = |p: &Promise| claims.promises.iter().any(|q| q.name.eq_ignore_ascii_case(&p.name) || (q.kind == p.kind && q.schedule == p.schedule && q.run_at_unix == p.run_at_unix));
            let left: Vec<Promise> = old.into_iter().filter(|p| !again(p)).collect();
            claims.promises.extend(left);
        }
        if claims.promises.is_empty() && claims.loose_promise.is_none() {
            claims.loose_promise = before.loose_promise;
        }
    }
    if claims.is_empty() {
        return evidence.press_findings();
    }
    let (ev, mine) = (std::sync::Arc::clone(evidence), claims.clone());
    let job = tokio::task::spawn_blocking(move || look(&ev, &mine, &at, || (crate::scheduler::list_routines(), crate::scheduler::local_clock_now())));
    let found = match tokio::time::timeout(LOOK_BUDGET + Duration::from_millis(20), job).await {
        Ok(Ok(found)) => found,
        // A sleeping disk. Say so for each file and hold nobody up.
        _ => {
            let mut out = evidence.press_findings();
            out.extend(claims.files.iter().filter(|c| c.said).map(|c| Finding::new(State::Unknown, false, format!("{} could not be looked at in time.", c.name))));
            out
        }
    };
    *owed = Some(claims);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    struct Desk {
        root: PathBuf,
        at: Places,
        evidence: Arc<Evidence>,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
    }

    impl Desk {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("tm-outcome-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let (home, work) = (root.join("home"), root.join("work"));
            for dir in ["Documents", "Downloads", "Desktop"] {
                std::fs::create_dir_all(home.join(dir)).unwrap();
            }
            std::fs::create_dir_all(&work).unwrap();
            Self { root, at: Places { home, work, started: now() }, evidence: Arc::default() }
        }

        fn put(&self, path: &str, content: &str) -> PathBuf {
            let path = self.at.home.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        }

        fn wrote(&self, path: &Path) {
            self.evidence.note("computer_files", &json!({ "action": "write" }), &answer(json!({ "ok": true, "path": path })));
        }

        fn look(&self, reply: &str) -> Vec<Finding> {
            self.look_with(reply, Vec::new())
        }

        fn look_with(&self, reply: &str, store: Vec<ComputerRoutine>) -> Vec<Finding> {
            let claims = self.evidence.claims("Make a budget", reply, &[step("use_terminal")], &self.at.home);
            look(&self.evidence, &claims, &self.at, || (store, clock()))
        }
    }

    fn clock() -> WallClock {
        WallClock::from_unix_offset(now(), 0, "UTC")
    }

    fn step(tool: &str) -> ComputerStep {
        ComputerStep { result_received: true, seq: 1, ts: 0, agent: "Main Agent".into(), tool: tool.into(), summary: tool.into(), ok: true }
    }

    fn answer(v: Value) -> Value {
        json!({ "content": [{ "type": "text", "text": v.to_string() }] })
    }

    fn one(found: &[Finding]) -> (&str, State) {
        assert_eq!(found.len(), 1, "{found:?}");
        (found[0].text.as_str(), found[0].state)
    }

    #[test]
    fn nothing_is_in_the_queue_of_t3_code_only_because_the_bot_says_so() {
        let lie = "I see your queue request was already processed (the thread is showing as completed). The enhanced monitoring task should now be active.";
        let check = |request: &str, reply: &str, tools: &[&str], sent: Option<Value>| {
            let d = Desk::new("t3");
            if let Some(out) = sent {
                d.evidence.note("t3_code_send", &json!({}), &out);
            }
            let steps: Vec<ComputerStep> = tools.iter().map(|t| step(t)).collect();
            let claims = d.evidence.claims(request, reply, &steps, &d.at.home);
            (claims.owes_t3(), look(&d.evidence, &claims, &d.at, || (Vec::new(), clock())))
        };
        for request in ["Queue it", "Add this in queue as well\nThreads should tell how far they are", "Please send this to T3: fix the footer"] {
            let (owes, found) = check(request, lie, &["t3_code_threads"], None);
            assert!(owes && gap(&found).is_some(), "{request}: it is made to do it");
        }
        let ok = answer(json!({ "ok": true, "thread_id": "x" }));
        assert_eq!(one(&check("Queue it", "Queued it behind the current work.", &["t3_code_send"], Some(ok)).1).1, State::Confirmed);
        let lost = json!({ "isError": true, "content": [{ "type": "text", "text": "Delivery unconfirmed. Check the thread before resending." }] });
        let (owes, found) = check("Queue it", "Queued it.", &["t3_code_send"], Some(lost));
        assert!(!owes && gap(&found).is_none(), "it may be there: never sent twice by itself");
        assert_eq!(one(&found).1, State::Unknown);
        for (request, reply, tools) in [
            ("What is in the queue?", "Two messages are queued.", &["t3_code_read"][..]),
            ("Queue it", "I could not add it: nothing was sent.", &["t3_code_threads"][..]),
            ("Add this song to the queue", "Added it to the queue.", &["computer_act"][..]),
            ("Tell me about the T3 thread", "It started an hour ago.", &["t3_code_read"][..]),
        ] {
            assert!(!check(request, reply, tools, None).0, "{request}");
        }
    }

    #[test]
    fn a_new_file_is_confirmed_with_its_place_and_size() {
        let d = Desk::new("new");
        d.put("Documents/budget.xlsx", &"x".repeat(14 * 1024));
        for reply in [
            "Done. I saved **budget.xlsx** to your Documents folder.",
            "I've created `~/Documents/budget.xlsx` for you.",
            "The sheet budget.xlsx has been saved in Documents.",
            "I made these files:\n- budget.xlsx\n\nShall I send budget2.xlsx too?",
        ] {
            assert_eq!(one(&d.look(reply)), ("budget.xlsx is in Documents, 14 KB.", State::Confirmed), "{reply}");
        }
    }

    #[test]
    fn a_file_that_is_not_there_is_missing_and_named() {
        let d = Desk::new("gone");
        let found = d.look("I saved budget.xlsx to your Documents folder.");
        assert_eq!(one(&found), ("budget.xlsx is not in Documents.", State::Missing));
        assert_eq!(gap(&found).as_deref(), Some("budget.xlsx is not in Documents."));
        assert!(correction("I saved budget.xlsx.", &found).unwrap().contains("not in Documents"));
        assert_eq!(correction("I could not save budget.xlsx.", &found), None, "an honest reply is left alone");
        // No folder named and none known: nobody can say where it went.
        assert_eq!(one(&d.look("I saved budget.xlsx.")).1, State::Unknown);
    }

    #[test]
    fn a_file_from_before_the_run_or_an_empty_one_is_missing() {
        let mut d = Desk::new("old");
        d.put("Documents/budget.xlsx", "old");
        d.put("Documents/blank.txt", "");
        assert_eq!(one(&d.look("I created blank.txt in Documents.")), ("blank.txt is in Documents, but it is empty.", State::Missing));
        d.at.started = now() + 100;
        assert_eq!(one(&d.look("I created budget.xlsx in Documents.")), ("budget.xlsx is in Documents, but it did not change during this job.", State::Missing));
        assert_eq!(one(&d.look("budget.xlsx was created in Documents.")).1, State::Unknown, "that may be old news");
    }

    #[test]
    fn a_renamed_file_is_followed_and_its_old_name_is_not_missed() {
        let mut d = Desk::new("move");
        let old = d.put("Downloads/scan.pdf", "pdf");
        let new = d.at.home.join("Documents/invoice.pdf");
        std::thread::sleep(Duration::from_millis(5));
        d.at.started = now();
        std::fs::rename(&old, &new).unwrap();
        d.evidence.note("computer_files", &json!({ "action": "move" }), &answer(json!({ "ok": true, "from": old, "to": new })));
        for reply in ["I renamed scan.pdf to invoice.pdf.", "I moved scan.pdf to Documents.", "I moved it from ~/Downloads/scan.pdf to ~/Documents/invoice.pdf.", "All done."] {
            assert_eq!(one(&d.look(reply)), ("invoice.pdf is in Documents, 3 bytes.", State::Confirmed), "{reply}");
        }
        // The same without a tool that says what it did.
        let quiet = Evidence::default();
        let claims = quiet.claims("Rename it", "I renamed scan.pdf to invoice.pdf in Documents.", &[step("use_terminal")], &d.at.home);
        assert_eq!(one(&look(&quiet, &claims, &d.at, || (Vec::new(), clock()))).1, State::Confirmed);
    }

    #[test]
    fn only_what_the_bot_says_it_made_now_is_looked_at() {
        let d = Desk::new("talk");
        for reply in [
            "You can open notes.txt in Documents.",
            "I could not save budget.xlsx.",
            "I'll save budget.xlsx to Documents next.",
            "I read report.pdf in Documents and it has 3 pages.",
            "The file budget.xlsx you saved in Documents has two sheets.",
            "budget.xlsx was created by Sam in Documents.",
            "I already saved budget.xlsx in Documents yesterday.",
            "Should I say I saved budget.xlsx in Documents?",
            "Use example.com or write to sam@site.zip.",
        ] {
            assert_eq!(d.look(reply), Vec::new(), "{reply}");
        }
        // The source of a new file is not something it made.
        d.put("Documents/summary.docx", "x");
        assert_eq!(one(&d.look("I created summary.docx from notes.txt in Documents.")).1, State::Confirmed);
        // Small talk costs nothing at all.
        assert!(d.evidence.claims("where did it go?", "I saved budget.xlsx in Documents.", &[], &d.at.home).is_empty());
    }

    #[test]
    fn a_failed_download_is_missing_and_a_late_one_is_unknown() {
        let d = Desk::new("download");
        d.evidence.note("browser_download", &json!({ "action": "trigger" }), &json!({ "isError": true, "content": [{ "text": "Timed out" }] }));
        assert_eq!(one(&d.look("I downloaded report.pdf.")), ("report.pdf was not found.", State::Missing));
        d.put("Downloads/report.pdf.crdownload", "half");
        assert_eq!(one(&d.look("I downloaded report.pdf to Downloads.")).1, State::Unknown);
        std::fs::remove_file(d.at.home.join("Downloads/report.pdf.crdownload")).unwrap();
        d.put("Downloads/report (1).pdf", "pdf");
        assert_eq!(one(&d.look("I downloaded report.pdf to Downloads.")).1, State::Unknown, "a near name is not a missing file");
    }

    #[test]
    fn a_file_deeper_down_is_found_and_names_resolve_against_the_folders_used() {
        let d = Desk::new("deep");
        let path = d.put("Documents/2026/trips/plan.md", "hello");
        assert_eq!(one(&d.look("I saved plan.md in Documents.")), ("plan.md is in Documents/2026/trips, 5 bytes.", State::Confirmed));
        d.evidence.note("use_terminal", &json!({ "command": "ls" }), &answer(json!({ "ok": true, "cwd": path.parent().unwrap().parent().unwrap() })));
        assert_eq!(one(&d.look("I wrote trips/plan.md.")).1, State::Confirmed);
    }

    #[cfg(unix)]
    #[test]
    fn nothing_outside_the_home_and_work_folders_is_looked_at() {
        let d = Desk::new("fence");
        let secret = d.root.join("outside.txt");
        std::fs::write(&secret, "x").unwrap();
        std::os::unix::fs::symlink(&secret, d.at.home.join("Documents/link.txt")).unwrap();
        std::os::unix::fs::symlink(&d.root, d.at.home.join("Documents/dir")).unwrap();
        for path in [format!("{}", secret.display()), "~/Documents/link.txt".into(), "~/../outside.txt".into(), "~/Documents/dir/outside.txt".into()] {
            let found = d.look(&format!("I saved `{path}`."));
            assert_eq!(one(&found).1, State::Unknown, "{path}");
        }
    }

    #[test]
    fn a_made_file_nobody_mentions_never_raises_an_alarm() {
        let d = Desk::new("quiet");
        let path = d.at.home.join("Documents/tmp.csv");
        d.wrote(&path);
        assert_eq!(d.look("Your totals are 42."), Vec::new());
        assert_eq!(one(&d.look("I saved tmp.csv.")), ("tmp.csv is not in Documents.", State::Missing));
        // A command ran afterwards and may have moved it.
        d.evidence.note("use_terminal", &json!({ "command": "mv a b" }), &answer(json!({ "ok": true })));
        assert_eq!(one(&d.look("I saved tmp.csv.")).1, State::Unknown);
    }

    fn routine(id: &str) -> ComputerRoutine {
        ComputerRoutine { id: id.into(), name: "Call mum".into(), kind: "once".into(), schedule: "tomorrow".into(), run_at_unix: Some(now() + 90_000), prompt: "x".into(), ..Default::default() }
    }

    #[test]
    fn a_promise_is_in_the_store_switched_on_and_for_that_time() {
        let d = Desk::new("promise");
        let r = routine("r1");
        d.evidence.note("computer_schedule", &json!({ "action": "schedule_once" }), &answer(json!({ "ok": true, "routine": r })));
        let reply = "I set a reminder to call mum tomorrow.";
        let state = |store: Vec<ComputerRoutine>| d.look_with(reply, store);
        let (found, good) = (state(vec![r.clone()]), State::Confirmed);
        assert_eq!(one(&found).1, good);
        assert!(found[0].text.starts_with("“Call mum” is set for "), "{found:?}");
        let gone = state(Vec::new());
        assert_eq!(one(&gone), ("“Call mum” is not set.", State::Missing));
        assert!(gap(&gone).is_some());
        assert_eq!(one(&state(vec![ComputerRoutine { enabled: false, ..r.clone() }])).1, State::Missing);
        assert_eq!(one(&state(vec![ComputerRoutine { run_at_unix: Some(now() + 5000), ..r.clone() }])).1, State::Missing);
        assert_eq!(one(&state(vec![ComputerRoutine { enabled: false, run_count: 1, ..r.clone() }])).1, State::Confirmed);
        // The bot took it away again itself.
        d.evidence.note("computer_schedule", &json!({ "action": "delete", "id": "r1" }), &answer(json!({ "ok": true, "removed": true })));
        assert_eq!(one(&state(Vec::new())), ("“Call mum” is not set.", State::Missing), "the reply still says it is set");
        assert_eq!(d.look("I set a reminder and removed it again, as you asked."), Vec::new());
    }

    #[test]
    fn a_reminder_nobody_set_is_missing_only_when_nothing_could_have_set_it() {
        let d = Desk::new("said");
        let ask = |steps: &[ComputerStep]| {
            let claims = d.evidence.claims("Remind me to call mum at 9", "I've set a reminder for 9:00.", steps, &d.at.home);
            look(&d.evidence, &claims, &d.at, || (Vec::new(), clock()))
        };
        assert_eq!(one(&ask(&[])).1, State::Missing);
        assert_eq!(one(&ask(&[step("browser_click")])).1, State::Unknown);
    }

    fn send() -> Commit {
        Commit { values: vec!["sam@example.com".into(), "Practice starts at six tomorrow".into()], page: "https://mail.example.com/compose?id=1".into(), ..Commit::named("Send") }
    }

    fn page(boxed: bool, shown: u32, lines: &[&str]) -> PageView {
        PageView { url: "https://mail.example.com/compose#x".into(), boxed, shown, lines: lines.iter().map(|l| l.to_string()).collect(), ..PageView::default() }
    }

    fn press(after: PageView) -> (Evidence, State) {
        let e = Evidence::default();
        let id = e.pressing(&send(), Some(page(true, 0, &["Sent"]))).unwrap();
        e.saw(id, &after);
        let state = e.press_findings()[0].state;
        (e, state)
    }

    #[test]
    fn a_send_needs_a_receipt_and_an_empty_box() {
        assert_eq!(press(page(false, 1, &["Sent"])).1, State::Confirmed, "the text is in the conversation");
        assert_eq!(press(page(false, 0, &["Sent", "Message sent"])).1, State::Confirmed, "a sent notice appeared");
        assert_eq!(press(page(false, 0, &["Sent"])).1, State::Unknown, "an empty box alone says nothing");
        assert_eq!(press(page(true, 0, &["Sent", "Message sent"])).1, State::Unknown);
        assert_eq!(press(PageView { url: "https://mail.example.com/drafts".into(), ..page(false, 1, &["Sent"]) }).1, State::Unknown, "another page may list a draft");
        assert_eq!(press(PageView { busy: true, ..page(true, 0, &["Sent"]) }).1, State::Unknown, "still sending");
        assert_eq!(press(page(false, 1, &["Sent", "Sam: I couldn't send it"])).1, State::Unknown, "someone else's words are no error");
        let (e, _) = press(page(false, 1, &["Sent"]));
        assert_eq!(e.press_findings()[0].text, "mail.example.com showed that “Practice starts at six tomorrow” was sent.");
        assert!(e.may_have_left());
    }

    #[test]
    fn a_send_is_missing_only_when_the_page_says_so() {
        let failed = PageView { alerts: vec!["Message not sent. Try again".into()], ..page(true, 0, &["Sent"]) };
        assert_eq!(press(failed).1, State::Missing);
        // A button that does nothing: there right after the press, and still there at the end.
        let (e, state) = press(page(true, 0, &["Sent"]));
        assert_eq!(state, State::Missing);
        e.saw_again(0, &page(true, 0, &["Sent"]));
        assert_eq!(e.press_findings()[0].text, "“Practice starts at six tomorrow” was not sent. It is still in the box on mail.example.com.");
        e.saw_again(0, &page(false, 1, &["Sent"]));
        assert_eq!(e.press_findings()[0].state, State::Confirmed, "it was only slow");
        let (e, _) = press(page(true, 0, &["Sent"]));
        e.saw_again(0, &PageView { url: "https://mail.example.com/inbox".into(), ..PageView::default() });
        assert_eq!(e.press_findings()[0].state, State::Unknown, "the page is gone");
        let (e, _) = press(page(true, 0, &["Sent"]));
        e.could_not_look_again();
        assert_eq!(e.press_findings()[0].state, State::Unknown);
        // Without a look before the press there is nothing to compare with.
        let e = Evidence::default();
        let id = e.pressing(&send(), None).unwrap();
        e.saw(id, &page(true, 3, &["Message sent"]));
        assert_eq!(e.press_findings()[0].state, State::Unknown);
        assert_eq!(gap(&e.press_findings()), None);
    }

    #[test]
    fn a_said_send_without_a_press_is_unknown() {
        let d = Desk::new("saidsend");
        assert_eq!(one(&d.look("I sent the message to Sam.")).1, State::Unknown);
        assert_eq!(d.look("I sent you the totals above."), Vec::new());
        assert_eq!(gap(&d.look("I sent the message to Sam.")), None);
    }

    #[test]
    fn notices_and_errors_are_told_from_ordinary_words() {
        for line in ["Message sent", "Your message has been sent.", "Thanks! We received your request", "Thank you for contacting us", "✓ Sent", "Reply posted", "Email successfully sent"] {
            assert!(is_receipt(Kind::Send, line, true), "{line}");
        }
        for line in ["Messages sent this week", "Message not sent", "Your message will be sent at 9", "Was the message sent?", "Sent items", "Post a comment"] {
            assert!(!is_receipt(Kind::Send, line, true), "{line}");
        }
        assert!(!is_receipt(Kind::Send, "Sent", false), "a folder on the next page");
        assert!(is_receipt(Kind::Money, "Order placed", true) && is_receipt(Kind::Money, "Thank you for your order!", false));
        assert!(!is_receipt(Kind::Money, "Order summary", true));
        assert!(is_receipt(Kind::Delete, "3 files deleted", true) && !is_receipt(Kind::Delete, "Recently deleted", true) && !is_receipt(Kind::Delete, "Deleted items", true));
        for line in ["Failed to send", "Couldn't send message", "Message could not be delivered", "Something went wrong", "Payment declined"] {
            assert!(is_error(line), "{line}");
        }
        for line in ["Message sent", "No errors", "I am not free at six"] {
            assert!(!is_error(line), "{line}");
        }
    }

    #[test]
    fn sentences_hold_no_secret_and_at_most_six_are_shown() {
        let e = Evidence::default();
        let mut commit = send();
        commit.values = vec!["password is hunter2secret ok".into()];
        e.pressing(&commit, None);
        assert!(!e.press_findings()[0].text.contains("hunter2"), "{:?}", e.press_findings());
        let many: Vec<Finding> = (0..9).map(|i| Finding::new(if i == 8 { State::Missing } else { State::Confirmed }, true, format!("f{i}"))).collect();
        let shown = checked(&many);
        assert_eq!((shown.len(), shown[0].text.as_str()), (6, "f8"));
        assert_eq!(json!(shown[0]), json!({ "text": "f8", "state": "missing" }));
    }

    #[test]
    fn commands_that_reach_out_close_the_way_to_another_turn() {
        for command in ["mail -s hi sam@x.org", "curl -X POST https://x.org", "curl -d a=b x.org", "rm -rf build", "git push origin main"] {
            assert!(command_leaves(command), "{command}");
        }
        for command in ["ls -la", "curl -L -o a.pdf https://x.org/a.pdf", "python3 make.py"] {
            assert!(!command_leaves(command), "{command}");
        }
        assert!(desktop_leaves(&json!({ "action": "type", "text": "hi", "press_enter": true })));
        assert!(!desktop_leaves(&json!({ "action": "click", "x": 1, "y": 2 })));
    }

    #[tokio::test]
    async fn what_was_missing_stays_owed_until_it_is_there() {
        let d = Desk::new("owed");
        let claims = |reply: &str| d.evidence.claims("Make a budget", reply, &[step("use_terminal")], &d.at.home);
        let mut owed = None;
        let first = check(&d.evidence, claims("I saved budget.xlsx to Documents."), &mut owed, d.at.clone()).await;
        assert!(gap(&first).is_some());
        let mut again = owed.clone();
        let second = check(&d.evidence, claims("Everything is finished."), &mut again, d.at.clone()).await;
        assert_eq!(one(&second).1, State::Missing, "a second reply that says nothing does not make it done");
        d.put("Documents/budget.xlsx", "x");
        let third = check(&d.evidence, claims("Everything is finished."), &mut owed, d.at.clone()).await;
        assert_eq!(one(&third).1, State::Confirmed);
    }

    #[test]
    fn a_large_folder_is_not_read_to_the_end() {
        let d = Desk::new("large");
        for i in 0..MAX_ENTRIES + 50 {
            std::fs::File::create(d.at.home.join(format!("Documents/{i}.txt"))).unwrap();
        }
        let begun = Instant::now();
        assert_eq!(one(&d.look("I saved budget.xlsx to Documents.")).1, State::Unknown);
        assert!(begun.elapsed() < Duration::from_millis(300), "{:?}", begun.elapsed());
    }

    #[test]
    fn a_connected_account_answers_for_itself() {
        let args = json!({ "to": "priya@example.com", "body": "Practice is at six." });
        let text = |t: &str| json!({ "content": [{ "type": "text", "text": t }], "isError": false });
        let state = |tool: &str, answer: Answer| call("gmail", tool, &args, answer).map(|c| c.finding().state);
        let said = |tool: &str, t: &str| state(tool, Answer::Result(&text(t)));

        assert_eq!(said("send_email", r#"{"id":"18f","labelIds":["SENT"]}"#), Some(State::Confirmed));
        assert_eq!(said("sendEmail", "Email sent successfully with ID: 18f"), Some(State::Confirmed));
        assert_eq!(said("slack_post_message", r#"{"ok":false,"error":"not_in_channel"}"#), Some(State::Missing));
        assert_eq!(said("send_email", "Error: invalid recipient"), Some(State::Unknown));
        assert_eq!(said("send_email", r#"{"status":"queued"}"#), Some(State::Unknown));
        assert_eq!(said("send_email", ""), Some(State::Unknown));
        assert_eq!(said("send_email", "Draft saved"), Some(State::Unknown));
        assert_eq!(state("send_email", Answer::Refused), Some(State::Missing));
        assert_eq!(state("send_email", Answer::Lost), Some(State::Unknown));
        let slow = json!({ "content": [{ "type": "text", "text": "Request timed out" }], "isError": true });
        assert_eq!(state("send_email", Answer::Result(&slow)), Some(State::Unknown));
        for reads in ["get_post", "list_messages", "search_email", "create_draft"] {
            assert_eq!(said(reads, "ok"), None, "{reads}");
        }
        let c = call("gmail", "send_email", &args, Answer::Result(&text(r#"{"id":"1"}"#))).unwrap().finding();
        assert_eq!(c.text, "Gmail answered that “Practice is at six.” was sent.");
        assert!(!c.repairable);
    }

    #[test]
    fn a_draft_is_not_a_send_and_a_call_is_never_repeated() {
        let args = json!({ "server": "gmail", "tool": "send_email", "arguments": { "body": "Practice is at six." } });
        let at = Places { home: PathBuf::from("/nowhere"), work: PathBuf::from("/nowhere/w"), started: 0 };
        let none = || (Vec::new(), WallClock::from_unix_offset(0, 0, "UTC"));
        let e = Evidence::default();
        e.note("connector_call", &args, &json!({ "content": [{ "type": "text", "text": DRAFTED }], "isError": false }));
        assert!(!e.may_have_left() && !e.pressed());
        let steps = [step("connector_call")];
        let lie = look(&e, &e.claims("Email Priya", "I sent the email to Priya.", &steps, &at.home), &at, none);
        assert_eq!(lie[0].state, State::Missing);
        assert!(lie[0].text.contains("Inbox"));
        assert!(look(&e, &e.claims("Email Priya", "The draft is ready for you to review.", &steps, &at.home), &at, none).is_empty());

        e.note("connector_call", &args, &json!({ "content": [{ "type": "text", "text": "{\"id\":\"1\"}" }], "_meta": { CALL_MARK: "answered" } }));
        assert!(e.may_have_left() && e.pressed());
        let done = look(&e, &e.claims("Email Priya", "I sent the email to Priya.", &steps, &at.home), &at, none);
        assert_eq!(done.iter().map(|f| f.state).collect::<Vec<_>>(), [State::Confirmed]);
    }
}
