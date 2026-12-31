//! Coding threads: one person and one agent in one project, turn after turn.
//!
//! A run (`engine.rs`) plans, splits the work and builds it with many agents. Most coding is not that: somebody
//! says what is wrong, reads the answer, looks at the diff and says the next thing. A thread is only that, and
//! is made to be quick. It works in the project itself or on a branch in a folder of its own.
//!
//! `~/.taskmaster/code/<id>/thread.json` is what the thread is, `log.jsonl` what was said and done. A line of
//! the log is one entry with its number `n`; a later line with the same number replaces it. The files are
//! saved before and after each turn as hidden git refs (`checkpoints.rs`), which gives the diff of a turn
//! and the way back. The provider keeps its own session; when it cannot be resumed, or the person changes the
//! engine, the next turn starts with what was said so far.
//!
//! Costs: a word from the model is appended to one string and sent to the open viewers of that thread (usually
//! one). The list of threads is sent only when a thread changes state, never per word.

pub(crate) mod bot_tools;
pub mod files;
pub mod pull;
pub mod ship;
pub mod scopes;
pub mod tools;
pub mod find;
mod live;
mod setup;
mod share;
mod turn;
mod work;
#[cfg(test)]
mod pull_tests;
#[cfg(test)]
mod ship_tests;
#[cfg(test)]
mod scopes_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod work_tests;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_harness::RateLimitReport;
use tm_harness::live::{ContextUse, Line};
use tokio::sync::{Notify, broadcast, oneshot};

use crate::api::HarnessFactory;
use crate::admin::Admin;
use crate::secret::random_hex;
use crate::time::rfc3339_now;

pub use bot_tools::CodeThreadTools;
pub use live::Answer;
pub use scopes::{BranchesView, CommitPage, DiffOpts, DiffScope, branches, commits, diff_with_opts};
pub use work::{Commit, Diffed, commit, diff, merge, status};

/// What a viewer gets when it opens a thread. Older entries are fetched when it scrolls up.
pub const PAGE: usize = 240;
/// Longer outputs are cut for the viewer, who can ask for the rest.
const WIRE_TEXT: usize = 2_400;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Reads and answers with a plan. Nothing on disk changes.
    Plan,
    /// Edits freely, and waits for a yes before it runs a command or fetches something.
    Ask,
    /// Edits and runs commands inside the sandbox, without questions.
    #[default]
    Free,
    /// No sandbox: whatever the person could do in a terminal.
    Full,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Idle,
    Working,
    /// Waits for a yes or no.
    Asking,
    Failed,
    Stopped,
}

/// A message that waits for the turn in progress.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Said {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The thread whose agent said it. Nobody when it was the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    /// The person chose the name, and nothing else changes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    /// Out of the way until then, in seconds since 1970. A question or a failure brings it back at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleeps: Option<u64>,
    /// The first sentence of the last answer, for the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// The project as the person knows it.
    pub project: PathBuf,
    /// Where the agent works: the project, or a folder with a branch of its own.
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The branch it left from, and goes back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub engine: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub turns: usize,
    #[serde(default)]
    pub queue: Vec<Said>,
    /// The provider's session, with the engine it belongs to and what it was started for.
    #[serde(default)]
    pub session: Option<Resume>,
    #[serde(default)]
    pub pinned: bool,
    /// Put away by the person. It comes back when they write in it.
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub added: usize,
    #[serde(default)]
    pub removed: usize,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// How that stood when it was last asked for: open, going, ok, bad, merged or closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_mark: Option<String>,
    pub made: String,
    pub changed: String,
    /// Files somebody else changed while the agent worked. They are not the thread's to put back or to commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub theirs: Vec<String>,
    /// The thread whose agent asked for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The last turn whose changes went over to the parent.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub taken: usize,
    /// What an agent asked the person for and is not back yet. After a restart it is told that nobody answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<String>,
    /// How full the engine's memory of this conversation is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUse>,
    /// Turns the person took back, from the first to the last of each time. The agent does not know of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<(usize, usize)>,
    /// When it goes on by itself after a limit, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<u64>,
    /// Pull request watch state, persisted across restarts.
    #[serde(default, skip_serializing_if = "pull::PullWatch::is_empty")]
    pub pull_watch: pull::PullWatch,
    /// The commit all of the thread's work comes after, when that is not where its first turn began: it moved to a
    /// folder of its own, or took in what is new on its base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub began: Option<String>,
    /// Counts every change, so that a late answer never replaces what is newer.
    #[serde(default)]
    pub rev: u64,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Resume {
    pub engine: String,
    pub id: String,
    /// What it was allowed when it last heard from us.
    #[serde(default)]
    pub mode: Mode,
    /// It has not heard the rules yet, because its first message was a command of the engine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
}

/// What a new thread needs to know.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct New {
    pub project: PathBuf,
    pub text: String,
    pub files: Vec<String>,
    pub engine: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Mode,
    /// Work on a branch in a folder of its own, away from what the person has open.
    pub own_branch: bool,
    /// The branch or commit to start from; the current one when empty.
    pub from: Option<String>,
    /// Fetch the base branch from its remote before creating the worktree.
    pub fetch: bool,
    /// Work on the branch of this open pull request instead of a new one.
    pub pull: Option<u64>,
    /// Only the agent of another thread has one, so it cannot be asked for from outside.
    #[serde(skip)]
    pub parent: Option<String>,
}

/// What can be changed about a thread between two turns.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Change {
    pub title: Option<String>,
    pub engine: Option<String>,
    #[serde(deserialize_with = "given")]
    pub model: Option<Option<String>>,
    #[serde(deserialize_with = "given")]
    pub effort: Option<Option<String>>,
    pub mode: Option<Mode>,
    pub pinned: Option<bool>,
    pub done: Option<bool>,
    pub unread: Option<bool>,
    #[serde(deserialize_with = "given_time")]
    pub sleeps: Option<Option<u64>>,
}

fn given_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<u64>>, D::Error> {
    Option::<u64>::deserialize(d).map(Some)
}

/// Tells `"model": null` (go back to the engine's own choice) from no `model` at all.
fn given<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// Where threads are kept. Tests make their own place, so none of them can touch a real one.
pub fn home() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::settings::home_dir()?.join(".taskmaster/code"))
}

struct Ask {
    view: Value,
    answer: oneshot::Sender<Answer>,
}

#[derive(Default)]
struct Log {
    entries: Vec<Value>,
    file: Option<std::fs::File>,
    loaded: bool,
    lines: usize,
}

/// Whether something works on the thread. One lock for all of it, so that no message falls between two of them.
#[derive(Default)]
struct Gear {
    /// A turn is on, or the files are being put back.
    busy: bool,
    /// The person pressed Stop, so what waits does not start by itself.
    halt: bool,
    /// Something was said since the last turn ended or Stop was pressed.
    fresh: bool,
}

pub struct Open {
    dir: PathBuf,
    meta: Mutex<Thread>,
    log: Mutex<Log>,
    frames: broadcast::Sender<Arc<str>>,
    asks: Mutex<BTreeMap<String, Ask>>,
    /// "Yes to everything like this" for the rest of the turn.
    trusted: AtomicBool,
    stop: Notify,
    gear: Mutex<Gear>,
    marks: Mutex<share::Marks>,
    /// The thread that works in this folder now, while this one waits for it.
    behind: Mutex<Option<String>>,
    /// A provider session that is still running between two turns.
    kept: tokio::sync::Mutex<Option<turn::Kept>>,
    /// The handle to that session, for engines that have one.
    line: Line,
    /// The person pressed Stop, and the engine was asked to end the turn by itself.
    cut: AtomicBool,
    /// The engine's name for the end of the last turn.
    mark: Mutex<Option<String>>,
    /// What the account has left, as the engine said last.
    limits: Mutex<Option<RateLimitReport>>,
    /// Something that is not a turn is going on.
    doing: Mutex<Option<&'static str>>,
    /// Active or finished ship job, in memory only.
    ship: Mutex<Option<ship::ShipSlot>>,
    /// What the thread's own agent shows to use Taskmaster's tools.
    pass: String,
    /// Commands of the project that run in its terminals now.
    runs: AtomicUsize,
    admin: Arc<Admin>,
    waiting: Mutex<Waiting>,
}

/// The agent that asked for this thread, while it waits for the end of a turn.
#[derive(Default)]
struct Waiting {
    on: Vec<oneshot::Sender<String>>,
    /// The turn it has heard about.
    told: usize,
}

pub struct Threads {
    root: PathBuf,
    harness: HarnessFactory,
    open: Mutex<HashMap<String, Arc<Open>>>,
    list: broadcast::Sender<Arc<str>>,
    projects: Mutex<Vec<PathBuf>>,
    pub finder: find::Finder,
    folders: share::Folders,
    allowed: Mutex<live::Allowed>,
    outside: Arc<Mutex<live::Allowed>>,
    /// What engines offer in a project, and when they were asked.
    catalogs: tokio::sync::Mutex<HashMap<(String, PathBuf), (std::time::Instant, Value)>>,
    door: std::sync::OnceLock<tools::Door>,
    pub admin: Arc<Admin>,
    /// Pull request caches and the single background watcher for all watched threads.
    pulls: pull::PullStore,
    /// Tell the agent where to look first. Off only to measure what it is worth.
    hints: bool,
    /// Ask the engine for a name when the first words are too many. Off where every call of the engine is counted.
    names: bool,
}

impl Open {
    pub fn view(&self) -> Thread {
        self.meta.lock().unwrap().clone()
    }

    fn edit<T>(&self, change: impl FnOnce(&mut Thread) -> T) -> T {
        let mut meta = self.meta.lock().unwrap();
        let was = meta.state;
        let out = change(&mut meta);
        if meta.state != was && matches!(meta.state, State::Asking | State::Failed) {
            meta.sleeps = None;
        }
        meta.rev += 1;
        if let Err(err) = save(&self.dir.join("thread.json"), &*meta) {
            eprintln!("taskmaster: thread {} could not be saved: {err:#}", meta.id);
        }
        out
    }

    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        let mut log = self.log.lock().unwrap();
        if !log.loaded {
            (log.entries, log.lines) = read_log(&self.dir.join("log.jsonl"));
            log.loaded = true;
        }
        log
    }

    /// Count anew what the thread changed, after files were put back.
    fn recount(&self) {
        let t = self.view();
        let total = work::total(&t);
        self.edit(|t| (t.added, t.removed) = total);
    }

    /// Put an entry in the log, on disk and on the screens that show this thread.
    fn write(&self, mut entry: Value) -> usize {
        let mut log = self.log();
        let n = log.entries.len();
        entry["n"] = json!(n);
        entry["at"] = json!(rfc3339_now());
        entry["turn"] = json!(self.meta.lock().unwrap().turns);
        self.keep(&mut log, &entry);
        let _ = self.frames.send(json!({ "set": wire(&entry) }).to_string().into());
        log.entries.push(entry);
        n
    }

    /// Change an entry that is already there.
    fn rewrite(&self, n: usize, change: impl FnOnce(&mut Value)) {
        let mut log = self.log();
        let Some(entry) = log.entries.get_mut(n) else { return };
        change(entry);
        let entry = entry.clone();
        self.keep(&mut log, &entry);
        let _ = self.frames.send(json!({ "set": wire(&entry) }).to_string().into());
    }

    /// Words as they arrive: to the screens now, to the disk when the paragraph is over.
    /// What a tool was called with last. The call is written down before the engine asks whether it may.
    fn last_input(&self, tool: &str) -> Option<Value> {
        // Looked for from the end, where it is, and not further than one turn's worth.
        self.log().entries.iter().rev().take(200).find(|e| e["kind"] == "tool" && e["name"].as_str().is_some_and(|n| n == tool || tool.strip_prefix("mcp__") == Some(n))).map(|e| e["input"].clone())
    }

    fn append(&self, n: usize, words: &str) {
        let mut log = self.log();
        let Some(Value::String(text)) = log.entries.get_mut(n).and_then(|e| e.get_mut("text")) else { return };
        text.push_str(words);
        let _ = self.frames.send(json!({ "add": n, "text": words }).to_string().into());
    }

    fn close_entry(&self, n: usize) {
        let mut log = self.log();
        let Some(entry) = log.entries.get(n).cloned() else { return };
        self.keep(&mut log, &entry);
    }

    fn keep(&self, log: &mut Log, entry: &Value) {
        if log.file.is_none() {
            log.file = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("log.jsonl")).ok();
        }
        log.lines += 1;
        let mut line = entry.to_string();
        line.push('\n');
        if let Some(Err(err)) = log.file.as_mut().map(|f| f.write_all(line.as_bytes())) {
            eprintln!("taskmaster: a coding thread could not be written down: {err}");
        }
    }

    pub fn entry(&self, n: usize) -> Option<Value> {
        self.log().entries.get(n).cloned()
    }

    /// The entries before `before`, the last ones when it is `None`, with what is on the way after them.
    pub fn page(&self, before: Option<usize>) -> Value {
        let log = self.log();
        let end = before.unwrap_or(log.entries.len()).min(log.entries.len());
        let start = end.saturating_sub(PAGE);
        json!({ "from": start, "entries": log.entries[start..end].iter().map(wire).collect::<Vec<_>>() })
    }

    /// What there is from one entry on, for somebody who has the ones before. A phone asks again every two seconds.
    pub fn page_from(&self, first: usize) -> Value {
        let log = self.log();
        let start = first.min(log.entries.len()).max(log.entries.len().saturating_sub(PAGE));
        json!({ "from": start, "entries": log.entries[start..].iter().map(wire).collect::<Vec<_>>() })
    }

    /// Everything there is now, and whatever comes after it, with nothing between the two.
    pub fn watch(&self) -> (String, broadcast::Receiver<Arc<str>>) {
        let thread = self.shown();
        // Nothing is sent while the log is held, so no frame falls between the page and the subscription.
        let log = self.log();
        let frames = self.frames.subscribe();
        let start = log.entries.len().saturating_sub(PAGE);
        let page = json!({ "all": log.entries[start..].iter().map(wire).collect::<Vec<_>>(), "from": start, "thread": thread });
        (page.to_string(), frames)
    }

    /// The thread as the app shows it, with the questions that wait.
    pub fn shown(&self) -> Value {
        let mut view = json!(self.view());
        if let Some(title) = &*self.behind.lock().unwrap() {
            view["behind"] = json!(title);
        }
        let admin = self.admin.pending_for(&tools::owner(view["id"].as_str().unwrap_or_default()));
        if !admin.is_empty() {
            view["admin"] = json!(admin);
        }
        if let Some(live) = self.line.get() {
            view["offers"] = json!(live.offers());
        }
        if let Some(limits) = &*self.limits.lock().unwrap() {
            view["limits"] = json!(limits);
        }
        if let Some(doing) = &*self.doing.lock().unwrap() {
            view["doing"] = json!(doing);
        }
        let runs = self.runs.load(Ordering::Acquire);
        if runs > 0 {
            view["runs"] = json!(runs);
        }
        if let Some(slot) = &*self.ship.lock().unwrap() {
            view["ship"] = json!(slot.progress);
        }
        view["asks"] = self.asks.lock().unwrap().values().map(|a| a.view.clone()).collect();
        view
    }
}

/// The entries, and how many lines it took to write them.
fn read_log(path: &Path) -> (Vec<Value>, usize) {
    let mut entries: Vec<Value> = Vec::new();
    let mut lines = 0;
    for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
        lines += 1;
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        match entry["n"].as_u64().map(|n| n as usize) {
            Some(n) if n < entries.len() => entries[n] = entry,
            Some(n) if n == entries.len() => entries.push(entry),
            _ => {}
        }
    }
    (entries, lines)
}

/// An entry without the parts nobody reads before they open it.
fn wire(entry: &Value) -> Value {
    let long = |v: &Value| v.as_str().is_some_and(|t| t.len() > WIRE_TEXT);
    if !["out", "diff"].iter().any(|k| long(&entry[*k])) {
        return entry.clone();
    }
    let mut entry = entry.clone();
    for key in ["out", "diff"] {
        if long(&entry[key]) {
            let text = entry[key].as_str().unwrap_or_default();
            let mut end = WIRE_TEXT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            entry[key] = json!(text[..end]);
            entry["more"] = json!(true);
        }
    }
    entry
}

/// Each entry once. A step is written again whenever it changes, and all but the last are of no use.
fn pack(path: &Path, entries: &[Value]) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let mut out = std::io::BufWriter::new(std::fs::File::create(&new)?);
    for entry in entries {
        writeln!(out, "{entry}")?;
    }
    out.into_inner()?.sync_all()?;
    std::fs::rename(&new, path)
}

fn save(path: &Path, what: &impl Serialize) -> anyhow::Result<()> {
    let new = path.with_extension("new");
    std::fs::write(&new, serde_json::to_vec_pretty(what)?)?;
    std::fs::rename(&new, path)?;
    Ok(())
}

/// A line without its Markdown: `[the basket](src/basket.ts)` is "the basket".
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find('[') {
        let link = rest[at + 1..].split_once("](").and_then(|(name, after)| Some((name, after.split_once(')')?.1))).filter(|(name, _)| !name.is_empty() && !name.contains(['[', ']']));
        let Some((name, after)) = link else {
            out.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
            continue;
        };
        out.push_str(&rest[..at]);
        out.push_str(name);
        rest = after;
    }
    out.push_str(rest);
    out.replace(['`'], "").replace("**", "")
}

/// The first line of a request, short enough for a list.
fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New thread").trim_start_matches(['#', '-', '*', ' ']);
    let line = &plain(line);
    if line.chars().count() <= 64 {
        return line.to_string();
    }
    let cut: String = line.chars().take(62).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a))
}

impl Threads {
    pub fn at(root: PathBuf, harness: HarnessFactory) -> Arc<Self> {
        let admin = Admin::new(root.parent().unwrap_or(&root).to_path_buf());
        Self::with_admin(root, harness, admin)
    }

    fn with_admin(root: PathBuf, harness: HarnessFactory, admin: Arc<Admin>) -> Arc<Self> {
        let mut open = HashMap::new();
        let mut torn = Vec::new();
        for dir in std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()) {
            let Some(mut thread) = std::fs::read(dir.join("thread.json")).ok().and_then(|b| serde_json::from_slice::<Thread>(&b).ok()) else { continue };
            // The service went away in the middle of a turn. What the provider heard is still in its session.
            let cut = matches!(thread.state, State::Working | State::Asking);
            if cut {
                thread.state = State::Stopped;
            }
            let one = Open::new(dir, thread, Arc::clone(&admin));
            one.gear.lock().unwrap().busy = cut;
            let one = Arc::new(one);
            if cut {
                torn.push(Arc::clone(&one));
            }
            open.insert(one.view().id, one);
        }
        let projects = std::fs::read(root.join("projects.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let allowed = Mutex::new(live::Allowed::read(&root.join(live::ALLOWED)));
        let outside = Arc::new(Mutex::new(live::Allowed::read(&root.join(live::OUTSIDE))));
        let me = Arc::new(Self { allowed, outside, catalogs: Default::default(), root, harness, open: Mutex::new(open), list: broadcast::channel(256).0, projects: Mutex::new(projects), finder: find::Finder::default(), folders: share::Folders::default(), door: Default::default(), admin, pulls: pull::PullStore::default(), hints: std::env::var_os("TM_CODE_NO_HINTS").is_none(), names: std::env::var_os("TM_CODE_NO_NAMES").is_none() });
        me.follow_admin();
        if me.open.lock().unwrap().values().any(|t| t.view().pull_watch.on) {
            me.ensure_pull_watcher();
        }
        let waiting: Vec<Arc<Open>> = me.open.lock().unwrap().values().filter(|t| !t.view().waits.is_empty()).cloned().collect();
        let later: Vec<Arc<Open>> = me.open.lock().unwrap().values().filter(|t| t.view().later.is_some()).cloned().collect();
        later.into_iter().for_each(|open| me.wait_for(open));
        let asleep: Vec<Arc<Open>> = me.open.lock().unwrap().values().filter(|t| t.view().sleeps.is_some()).cloned().collect();
        asleep.into_iter().for_each(|open| me.wake_later(open));
        // One after the other: each reads a repository.
        if !torn.is_empty() || !waiting.is_empty() {
            let me = Arc::clone(&me);
            let hand = tokio::runtime::Handle::try_current().ok();
            std::thread::spawn(move || {
                let _inside = hand.as_ref().map(|h| h.enter());
                torn.iter().for_each(|open| me.mend(open));
                waiting.iter().for_each(|open| me.never_answered(open));
            });
        }
        me
    }

    pub fn get(&self, id: &str) -> Option<Arc<Open>> {
        self.open.lock().unwrap().get(id).cloned()
    }

    pub fn all(&self) -> Vec<Value> {
        let mut all: Vec<(String, Value)> = self.open.lock().unwrap().values().map(|t| (t.view().changed, t.shown())).collect();
        all.sort_by(|a, b| b.0.cmp(&a.0));
        all.into_iter().map(|(_, t)| t).collect()
    }

    pub fn watch(&self) -> broadcast::Receiver<Arc<str>> {
        self.list.subscribe()
    }

    /// Tell the lists and the open screens what the thread is now.
    fn tell(&self, thread: &Open) {
        let view = thread.shown();
        let _ = self.list.send(json!({ "thread": view }).to_string().into());
        let _ = thread.frames.send(json!({ "thread": view }).to_string().into());
    }

    /// A command of the project began or ended in a terminal of the thread, which its line in the list shows.
    pub fn running(&self, id: &str, began: bool) {
        let Some(open) = self.get(id) else { return };
        if began {
            open.runs.fetch_add(1, Ordering::AcqRel);
        } else {
            open.runs.fetch_sub(1, Ordering::AcqRel);
        }
        self.tell(&open);
    }

    /// Folders the person works in: those they added and those that have threads.
    pub fn projects(&self) -> Vec<PathBuf> {
        let mut all = self.projects.lock().unwrap().clone();
        for thread in self.open.lock().unwrap().values() {
            let project = thread.view().project;
            if !all.contains(&project) {
                all.push(project);
            }
        }
        all
    }

    pub fn add_project(&self, path: &Path) -> anyhow::Result<PathBuf> {
        let path = std::fs::canonicalize(path).with_context(|| format!("{} is not there", path.display()))?;
        if !path.is_dir() {
            bail!("{} is not a folder", path.display());
        }
        let mut all = self.projects.lock().unwrap();
        if !all.contains(&path) {
            all.push(path.clone());
            std::fs::create_dir_all(&self.root)?;
            save(&self.root.join("projects.json"), &*all)?;
        }
        Ok(path)
    }

    /// Take a project off the list. Its files stay, and so do its threads.
    pub fn drop_project(&self, path: &Path) -> anyhow::Result<()> {
        let mut all = self.projects.lock().unwrap();
        all.retain(|p| p != path);
        std::fs::create_dir_all(&self.root)?;
        save(&self.root.join("projects.json"), &*all)
    }

    /// Blocking: may make a worktree.
    pub fn make(&self, new: New) -> anyhow::Result<Arc<Open>> {
        if new.text.trim().is_empty() && new.files.is_empty() {
            bail!("say what the thread is about");
        }
        (self.harness)(&new.engine)?;
        let project = self.add_project(&new.project)?;
        let id = format!("{}-{}", crate::time::rfc3339_now().get(..10).unwrap_or("day"), random_hex(4)?);
        let dir = self.root.join(&id);
        std::fs::create_dir_all(&dir)?;
        let title = title_of(&new.text);
        let place = match new.pull {
            Some(number) => work::place_pull(&project, &self.root, &id, number).map(|(place, url)| (place, None, Some(url))),
            None => work::place_with_fetch(&project, &self.root, &id, &title, new.own_branch, new.from.as_deref(), new.fetch).map(|(place, note)| (place, note, None)),
        };
        let ((cwd, branch, base), fetch_note, pr) = match place {
            Ok(place) => place,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(err);
            }
        };
        let now = rfc3339_now();
        let thread = Thread {
            id: id.clone(), title, named: false, sleeps: None, last: None, project, cwd, branch, base,
            engine: tm_harness::canonical_name(&new.engine).to_string(), model: new.model, effort: new.effort, mode: new.mode,
            state: State::Idle, turns: 0, queue: Vec::new(), session: None, pinned: false, done: false, unread: false,
            added: 0, removed: 0, tokens: 0, pr, pr_mark: None, made: now.clone(), changed: now, theirs: Vec::new(), parent: new.parent, taken: 0, waits: Vec::new(), context: None, cuts: Vec::new(), later: None, pull_watch: pull::PullWatch::default(), began: None, rev: 0,
        };
        let open = Arc::new(Open::new(dir, thread, Arc::clone(&self.admin)));
        open.edit(|_| ());
        if let Some(text) = fetch_note {
            open.write(json!({ "kind": "nothing", "text": text }));
        }
        self.open.lock().unwrap().insert(id, Arc::clone(&open));
        Ok(open)
    }

    pub fn change(self: &Arc<Self>, id: &str, change: Change) -> anyhow::Result<Arc<Open>> {
        let open = self.get(id).context("there is no such thread")?;
        if let Some(engine) = &change.engine {
            (self.harness)(engine)?;
        }
        if change.engine.as_deref().is_some_and(|e| tm_harness::canonical_name(e) != open.view().engine) {
            open.limits.lock().unwrap().take();
        }
        open.edit(|t| {
            if let Some(title) = change.title.filter(|t| !t.trim().is_empty()) {
                t.title = title.trim().chars().take(120).collect();
                t.named = true;
            }
            if let Some(engine) = change.engine {
                let engine = tm_harness::canonical_name(&engine).to_string();
                if engine != t.engine {
                    t.context = None;
                    t.later = None;
                    t.engine = engine;
                    t.model = None;
                    t.effort = None;
                }
            }
            if let Some(model) = change.model {
                t.model = model;
            }
            if let Some(effort) = change.effort {
                t.effort = effort;
            }
            t.mode = change.mode.unwrap_or(t.mode);
            t.pinned = change.pinned.unwrap_or(t.pinned);
            t.done = change.done.unwrap_or(t.done);
            t.unread = change.unread.unwrap_or(t.unread);
            t.sleeps = change.sleeps.unwrap_or(t.sleeps);
            if t.done {
                t.sleeps = None;
            }
        });
        if change.sleeps.flatten().is_some() {
            self.wake_later(Arc::clone(&open));
        }
        self.tell(&open);
        Ok(open)
    }

    /// Forget a thread. Work on a branch of its own that is not merged stays, unless `sure`.
    pub fn delete(&self, id: &str, sure: bool) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        if std::mem::replace(&mut open.gear.lock().unwrap().busy, true) {
            bail!("stop it first");
        }
        // A thread that was split off works in the same folder, which stays for it.
        let shared = thread.branch.is_some() && self.open.lock().unwrap().values().any(|t| { let t = t.view(); t.id != thread.id && t.cwd == thread.cwd });
        if let Err(err) = work::clear(&if shared { Thread { branch: None, ..thread.clone() } } else { thread }, sure) {
            open.gear.lock().unwrap().busy = false;
            return Err(err);
        }
        // An engine that stayed for the next message has no next message.
        if let Ok(mut kept) = open.kept.try_lock() {
            kept.take();
        }
        self.admin.cancel(&tools::owner(id));
        self.open.lock().unwrap().remove(id);
        std::fs::remove_dir_all(&open.dir)?;
        let _ = self.list.send(json!({ "gone": id }).to_string().into());
        Ok(())
    }

    /// Bring the files back to before a turn, or undo that. Returns the files that stayed as somebody else left them.
    pub fn restore(self: &Arc<Self>, id: &str, turn: usize, undo: bool) -> anyhow::Result<Vec<String>> {
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        // Held for the whole of it, so no turn begins on files that are being put back.
        let folder = self.folders.of(&thread.cwd).try_take(&thread.title).map_err(|by| anyhow::anyhow!("“{by}” is working in this folder; stop it or wait for it"))?;
        {
            let mut gear = open.gear.lock().unwrap();
            if std::mem::replace(&mut gear.busy, true) {
                bail!("stop the agent first");
            }
            gear.fresh = false;
        }
        let kept = if undo { work::unrestore(&thread, turn) } else { work::restore(&thread, turn) };
        if let Ok(kept) = &kept {
            open.write(json!({ "kind": "restored", "to": turn, "undo": undo, "kept": kept }));
        }
        open.recount();
        drop(folder);
        self.release(&open);
        self.tell(&open);
        kept
    }

    /// Do something with git while no agent changes files there. `project` is the folder a merge goes into.
    pub fn quietly<T>(&self, thread: &Thread, project: bool, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
        let busy = |by: String| anyhow::anyhow!("“{by}” is working in this folder; stop it or wait for it");
        let _own = self.folders.of(&thread.cwd).try_take(&thread.title).map_err(busy)?;
        let _main = (project && thread.cwd != thread.project).then(|| self.folders.of(&thread.project).try_take(&thread.title).map_err(busy)).transpose()?;
        f()
    }

    pub fn pull_request(&self, id: &str, title: &str, body: &str, draft: bool) -> anyhow::Result<String> {
        let open = self.get(id).context("there is no such thread")?;
        let url = work::pull_request(&open.view(), title, body, draft)?;
        open.edit(|t| t.pr = Some(url.clone()));
        self.tell(&open);
        Ok(url)
    }

    /// Take in what is new on the base. That is not the thread's work, which from now on is counted from there.
    pub fn take_base(&self, id: &str) -> anyhow::Result<bool> {
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        let (clean, began) = self.quietly(&thread, false, || work::update(&thread))?;
        open.edit(|t| t.began = Some(began));
        Ok(clean)
    }

    /// Switch the folder of `id` to another branch, or create one and switch to it.
    pub fn switch_branch(&self, id: &str, name: &str, create: bool, from: Option<&str>) -> anyhow::Result<String> {
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        let branch = self.quietly(&thread, false, || {
            scopes::switch_branch_in_dir(&thread.cwd, name, create, from)
        })?;
        if thread.branch.is_some() {
            open.edit(|t| t.branch = Some(branch.clone()));
            self.tell(&open);
        }
        Ok(branch)
    }

    /// Move an in-place thread onto a branch in a worktree of its own between turns.
    pub fn own_branch(self: &Arc<Self>, id: &str, name: Option<&str>) -> anyhow::Result<Value> {
        let open = self.get(id).context("there is no such thread")?;
        let thread = open.view();
        if thread.branch.is_some() {
            bail!("This thread already has a branch of its own.");
        }
        let folder = self
            .folders
            .of(&thread.cwd)
            .try_take(&thread.title)
            .map_err(|by| anyhow::anyhow!("“{by}” is working in this folder; stop it or wait for it"))?;
        {
            let mut gear = open.gear.lock().unwrap();
            if std::mem::replace(&mut gear.busy, true) {
                bail!("stop the agent first");
            }
            gear.fresh = false;
        }
        let res = scopes::move_to_own_branch_fs(&thread, &self.root, name);
        let shown = match res {
            Ok((new_cwd, branch, from_branch)) => {
                if let Ok(mut kept) = open.kept.try_lock() {
                    kept.take();
                }
                let began = crate::git::head(&new_cwd).ok();
                open.edit(|t| {
                    t.began = began;
                    t.cwd = new_cwd;
                    t.branch = Some(branch.clone());
                    t.base = from_branch.clone();
                    t.session = None;
                });
                open.write(json!({
                    "kind": "moved",
                    "branch": branch,
                    "from": from_branch.unwrap_or_else(|| "HEAD".into()),
                }));
                Ok(open.shown())
            }
            Err(err) => Err(err),
        };
        drop(folder);
        self.release(&open);
        self.tell(&open);
        shown
    }

    /// Write a file the person changed by hand, and look at the project anew.
    pub fn save_file(&self, thread: &Thread, path: &str, text: &str, was: &str) -> anyhow::Result<String> {
        let mark = files::save(&thread.cwd, path, text, was)?;
        self.finder.look_again(&thread.cwd);
        Ok(mark)
    }

    /// An attached picture, to look at again. Only pictures, and only from where attached files are kept.
    pub fn picture(&self, path: &Path) -> anyhow::Result<(&'static str, Vec<u8>)> {
        let path = path.canonicalize().context("the picture is gone")?;
        if !path.starts_with(self.root.join("attached").canonicalize()?) {
            bail!("that file was not attached here");
        }
        files::shown(&path)
    }

    /// Keep a file the person attached, where the agent may read it.
    pub fn attach(&self, name: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        let dir = self.root.join("attached").join(random_hex(5)?);
        std::fs::create_dir_all(&dir)?;
        let name: String = name.rsplit(['/', '\\']).next().unwrap_or("file").chars().filter(|c| !c.is_control()).take(100).collect();
        let path = dir.join(if name.trim_matches('.').is_empty() { "file" } else { &name });
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    /// The files the person gave to this thread. Those of other threads are not its business.
    fn attached(&self, open: &Open) -> Vec<PathBuf> {
        let root = self.root.join("attached");
        let mut dirs: Vec<PathBuf> = open.log().entries.iter().filter(|e| e["kind"] == "person").filter_map(|e| e["files"].as_array()).flatten().filter_map(|f| Path::new(f.as_str()?).parent().map(Path::to_path_buf)).filter(|d| d.starts_with(&root) && *d != root && !d.components().any(|c| c == std::path::Component::ParentDir)).collect();
        dirs.sort();
        dirs.dedup();
        dirs
    }

    /// Take a message that waits back out of the queue.
    pub fn unqueue(&self, id: &str, at: usize) -> anyhow::Result<Said> {
        let open = self.get(id).context("there is no such thread")?;
        let said = open.edit(|t| (at < t.queue.len()).then(|| t.queue.remove(at))).context("it was already sent")?;
        self.tell(&open);
        Ok(said)
    }

    /// Put a waiting message somewhere else in the queue. `was` is what stood there on the screen: the queue may have moved on.
    pub fn arrange(&self, id: &str, at: usize, to: usize, was: &str) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        open.edit(|t| {
            t.queue.get(at).filter(|q| q.text == was)?;
            let said = t.queue.remove(at);
            t.queue.insert(to.min(t.queue.len()), said);
            Some(())
        })
        .context("it was already sent")?;
        self.tell(&open);
        Ok(())
    }

    /// Search what was said in every thread. Reads the logs from disk, newest thread first, and stops at `limit`.
    pub fn search(&self, words: &str, limit: usize) -> Vec<Value> {
        let words = words.trim().to_lowercase();
        if words.len() < 2 {
            return Vec::new();
        }
        let mut threads: Vec<(Thread, PathBuf)> = self.open.lock().unwrap().values().map(|t| (t.view(), t.dir.clone())).collect();
        threads.sort_by(|a, b| b.0.changed.cmp(&a.0.changed));
        let mut out = Vec::new();
        for (thread, dir) in threads {
            let Ok(file) = std::fs::File::open(dir.join("log.jsonl")) else { continue };
            for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
                // Steps with their output are most of a log. They are not read.
                if !line.contains(r#""kind":"person""#) && !line.contains(r#""kind":"text""#) {
                    continue;
                }
                let Ok(entry) = serde_json::from_str::<Value>(&line) else { continue };
                if !matches!(entry["kind"].as_str(), Some("person" | "text")) {
                    continue;
                }
                if entry["kind"] == "person" && !entry["by"].is_null() {
                    continue;
                }
                let text = entry["text"].as_str().unwrap_or_default();
                let low = text.to_lowercase();
                let Some(at) = low.find(&words) else { continue };
                let near: String = low[..at].chars().rev().take(50).collect::<Vec<_>>().into_iter().rev().chain(low[at..].chars().take(110)).collect();
                out.push(json!({ "id": thread.id, "title": thread.title, "n": entry["n"], "near": near.split_whitespace().collect::<Vec<_>>().join(" ") }));
                if out.len() == limit {
                    return out;
                }
                break;
            }
        }
        out
    }
}

impl Open {
    fn new(dir: PathBuf, thread: Thread, admin: Arc<Admin>) -> Self {
        Self {
            dir,
            meta: Mutex::new(thread),
            log: Mutex::default(),
            frames: broadcast::channel(1024).0,
            asks: Mutex::default(),
            trusted: AtomicBool::new(false),
            stop: Notify::new(),
            gear: Mutex::default(),
            marks: Mutex::default(),
            behind: Mutex::default(),
            kept: tokio::sync::Mutex::new(None),
            line: Line::default(),
            cut: AtomicBool::new(false),
            mark: Mutex::default(),
            limits: Mutex::default(),
            doing: Mutex::default(),
            ship: Mutex::default(),
            pass: random_hex(24).unwrap_or_default(),
            runs: AtomicUsize::new(0),
            admin,
            waiting: Mutex::default(),
        }
    }

    /// Give the memory back when nobody looks and nothing runs. The log is read again when it is opened.
    pub fn rest(&self) {
        let mut log = self.log.lock().unwrap();
        // Asked with the log held: a turn that begins now has not written a word yet.
        if !log.loaded || self.frames.receiver_count() > 0 || self.gear.lock().unwrap().busy {
            return;
        }
        if log.lines > 200 && log.lines > 2 * log.entries.len() {
            let _ = pack(&self.dir.join("log.jsonl"), &log.entries);
        }
        *log = Log::default();
    }
}
