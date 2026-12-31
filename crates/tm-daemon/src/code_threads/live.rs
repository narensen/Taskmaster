//! What a person can do with the agent beside sending a message and waiting: reach it while it works, answer what it
//! asks, make the conversation shorter, go back in it, carry it on in a second thread, and wait for a limit to end.
//! The engine's part of this is `tm_harness::live`. What an engine cannot do is done without it, or not offered.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Value, json};
pub(super) use tm_harness::live::Said as Word;
use tm_harness::live::{Line, Live, Question};
use tm_harness::{Harness, PermissionGate, WorkerTask};
use tokio::sync::{mpsc, oneshot};

use super::turn::{self, Kept};
use super::{Ask, Mode, Open, Resume, Said, State, Thread, Threads, save, tools, work};
use crate::secret::random_hex;
use crate::time::rfc3339_now;

/// Engines answer these at once. One that does not is stuck.
const SOON: Duration = Duration::from_secs(20);
/// What an engine offers changes when it is updated or the project gets a new skill, which is not often.
const CATALOG: Duration = Duration::from_secs(10 * 60);

/// The person's answer to a question of the agent.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Answer {
    pub yes: bool,
    /// Also to what else it asks in this turn.
    pub all: bool,
    /// Also to this very command, in this project, from now on.
    pub always: bool,
    /// Why not. The agent reads it.
    pub why: Option<String>,
    /// The answers to its questions.
    pub said: Option<Vec<Word>>,
}

pub(super) const ALLOWED: &str = "allowed.json";
/// Apart from the others: a yes to a command in the sandbox is no yes to the same one with the person's sign-ins.
pub(super) const OUTSIDE: &str = "allowed-outside.json";

/// Commands and tools the person allowed for good, word for word, for each project.
#[derive(Default)]
pub struct Allowed(BTreeMap<PathBuf, BTreeSet<String>>);

impl Allowed {
    pub fn read(file: &Path) -> Self {
        Self(std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    pub(super) fn has(&self, project: &Path, command: &str) -> bool {
        self.0.get(project).is_some_and(|all| all.contains(command))
    }

    pub(super) fn add(&mut self, file: &Path, project: PathBuf, what: &str) -> anyhow::Result<()> {
        self.0.entry(project).or_default().insert(what.to_string());
        save(file, &self.0)
    }
}

/// Holds a thread still: no turn begins until it is dropped. What was said meanwhile begins then.
struct Held(Arc<Threads>, Arc<Open>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.release(&self.1);
        self.0.tell(&self.1);
    }
}

/// A place in the conversation, as the end of a turn keeps it.
struct Mark {
    session: String,
    at: String,
}

impl Threads {
    fn hold(self: &Arc<Self>, open: &Arc<Open>) -> anyhow::Result<Held> {
        let mut gear = open.gear.lock().unwrap();
        if std::mem::replace(&mut gear.busy, true) {
            bail!("stop the agent first");
        }
        gear.fresh = false;
        Ok(Held(Arc::clone(self), Arc::clone(open)))
    }

    /// Say something that should be read now. It reaches the agent while it works when the engine can do that, else the
    /// turn is stopped and this goes first.
    pub fn say_now(self: &Arc<Self>, id: &str, said: Said) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        if open.gear.lock().unwrap().busy
            && let Some(live) = open.line.get().filter(|l| l.offers().steer)
        {
            // Written down first, so that it stands before what the agent does about it.
            let mut entry = json!({ "kind": "person", "text": said.text, "files": said.files, "mid": true, "sent": false });
            if let Some(by) = &said.by {
                entry["by"] = json!(by);
            }
            let n = open.write(entry);
            let (me, id) = (Arc::clone(self), id.to_string());
            // An engine says that it has it when the agent reads it, which may be after a long command.
            tokio::spawn(async move {
                match live.steer(turn::message(&open.view(), &said, None)).await {
                    Ok(()) => open.rewrite(n, |e| { e.as_object_mut().map(|e| e.remove("sent")); }),
                    // It did not get it, so it is an ordinary message and comes next.
                    Err(_) => {
                        open.rewrite(n, |e| e["kind"] = json!("nothing"));
                        let _ = me.put(&id, said, true, false);
                    }
                }
            });
            return Ok(());
        }
        self.say(id, said, true)
    }

    pub fn reply(&self, id: &str, ask: &str, answer: Answer) -> anyhow::Result<bool> {
        let open = self.get(id).context("there is no such thread")?;
        let Some(asked) = open.asks.lock().unwrap().remove(ask) else { return Ok(false) };
        if answer.yes && answer.all {
            open.trusted.store(true, Ordering::Release);
        }
        if answer.yes && answer.always
            && let Some(what) = asked.view["command"].as_str().or(asked.view["with"].is_object().then(|| asked.view["tool"].as_str()).flatten())
        {
            self.allowed.lock().unwrap().add(&self.root.join(ALLOWED), open.view().project, what)?;
        }
        Ok(asked.answer.send(answer).is_ok())
    }

    pub(super) fn allowed(&self, project: &Path, command: Option<&str>) -> bool {
        command.is_some_and(|c| self.allowed.lock().unwrap().has(project, c))
    }

    /// Put a question where the thread is shown and wait for the person, as long as they need. `None` when the turn ended.
    pub(super) async fn ask(&self, open: &Arc<Open>, mut view: Value, about: &str) -> Option<Answer> {
        let id = random_hex(6).ok()?;
        let (tx, rx) = oneshot::channel();
        view["id"] = json!(id);
        view["at"] = json!(rfc3339_now());
        open.asks.lock().unwrap().insert(id, Ask { view, answer: tx });
        open.edit(|t| t.state = State::Asking);
        self.tell(open);
        if open.frames.receiver_count() == 0 {
            open.call_over(&open.view(), "needs", Some(about));
        }
        let answer = rx.await.ok();
        if open.asks.lock().unwrap().is_empty() {
            crate::phone_notes::feed().clear(open.tag());
            open.edit(|t| {
                if t.state == State::Asking {
                    t.state = State::Working;
                }
            });
        }
        self.tell(open);
        answer
    }

    /// Questions with choices. What was asked and answered stays in the thread, except a secret.
    pub(super) async fn ask_all(&self, open: &Arc<Open>, questions: &[Question]) -> Option<Vec<Word>> {
        let about = questions.first().map(|q| q.text.clone()).unwrap_or_default();
        let said = self.ask(open, json!({ "tool": "question", "questions": questions }), &about).await?.said;
        let kept: Vec<Value> = questions
            .iter()
            .map(|q| {
                let words = said.iter().flatten().find(|s| s.id == q.id).map(|s| s.words.clone()).unwrap_or_default();
                json!({ "title": q.title, "text": q.text, "said": if q.secret && !words.is_empty() { vec!["(kept private)".to_string()] } else { words } })
            })
            .collect();
        open.write(json!({ "kind": "asked", "questions": kept, "ok": said.is_some() }));
        said
    }

    /// The handle to an engine that rests, or is not there any more. Costs a start of the engine, but no model call.
    async fn awake(self: &Arc<Self>, open: &Arc<Open>) -> anyhow::Result<Arc<dyn Live>> {
        if let Some(live) = open.line.get() {
            return Ok(live);
        }
        let mut kept = open.kept.lock().await;
        if let Some(live) = open.line.get() {
            return Ok(live);
        }
        let thread = open.view();
        let session = thread.session.as_ref().filter(|s| s.engine == thread.engine).context("nothing was said to this engine here yet")?;
        let harness = self.engine(&thread)?;
        if !harness.has_live() {
            bail!("{} cannot do that", thread.engine);
        }
        let gate = self.gate(open, &thread, harness.as_ref());
        let session = open_only(harness.as_ref(), Some(&session.id), self.task(open, &thread, harness.as_ref(), String::new()), gate).await?;
        let live = open.line.get();
        *kept = Some(Kept { session, fits: turn::fits(&thread), used: Instant::now() });
        drop(kept);
        turn::rest_later(Arc::clone(open));
        live.with_context(|| format!("{} cannot do that", thread.engine))
    }

    /// Make the conversation shorter, between two turns.
    pub async fn compact(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let _held = self.hold(&open)?;
        let was = open.edit(|t| std::mem::replace(&mut t.state, State::Working));
        *open.doing.lock().unwrap() = Some("Making the conversation shorter");
        self.tell(&open);
        let done = async {
            let live = self.awake(&open).await?;
            if !live.offers().compact {
                bail!("{} cannot do that", open.view().engine);
            }
            tokio::select! {
                done = live.compact() => done?,
                () = open.stop.notified() => bail!("stopped"),
            }
            Ok(tokio::time::timeout(SOON, live.context()).await.ok().and_then(Result::ok))
        }
        .await;
        *open.doing.lock().unwrap() = None;
        open.edit(|t| {
            t.state = was;
            if let Ok(context) = &done {
                t.context.clone_from(context);
            }
        });
        if done.is_ok() {
            open.write(json!({ "kind": "compacted", "asked": true }));
        }
        done.map(|_| ())
    }

    /// What an engine offers in a project: its commands, skills and models, as it says itself.
    pub async fn catalog(self: &Arc<Self>, engine: &str, root: &Path) -> anyhow::Result<Value> {
        let engine = tm_harness::canonical_name(engine).to_string();
        let key = (engine.clone(), root.to_path_buf());
        // One at a time: a screen may ask twice, and an engine takes a second to start.
        let mut known = self.catalogs.lock().await;
        if let Some((at, value)) = known.get(&key)
            && at.elapsed() < CATALOG
        {
            return Ok(value.clone());
        }
        let harness = (self.harness)(&engine)?;
        let value = if harness.has_live() {
            let line = Line::default();
            let task = WorkerTask { cwd: root.to_path_buf(), read_only: true, timeout: SOON, live: Some(line.clone()), ..WorkerTask::default() };
            let gate = Arc::new(tm_harness::WorktreeGate::new(root, Vec::new()).read_only());
            let session = tokio::time::timeout(2 * SOON, open_only(harness.as_ref(), None, task, gate)).await.context("it did not answer")??;
            let live = line.get().context("it did not answer")?;
            let (commands, models, limits) = tokio::join!(tokio::time::timeout(SOON, live.commands()), tokio::time::timeout(SOON, live.models()), tokio::time::timeout(SOON, live.limits()));
            let value = json!({
                "offers": live.offers(),
                "commands": commands.ok().and_then(Result::ok).unwrap_or_default(),
                "models": models.ok().and_then(Result::ok).unwrap_or_default(),
                "limits": limits.ok().and_then(Result::ok).unwrap_or_default(),
            });
            session.close().await;
            value
        } else {
            json!({ "offers": null, "commands": [], "models": [], "limits": null })
        };
        known.insert(key, (Instant::now(), value.clone()));
        Ok(value)
    }

    /// Take a message back with everything after it: from the agent's memory, and with `files` from the disk too.
    /// Returns what the message said, to write it anew, and the files that stayed as somebody else left them.
    pub async fn rewind(self: &Arc<Self>, id: &str, turn: usize, files: bool) -> anyhow::Result<(Said, Vec<String>)> {
        let open = self.get(id).context("there is no such thread")?;
        let _held = self.hold(&open)?;
        let thread = open.view();
        if turn == 0 || turn > thread.turns || thread.was_cut(turn) {
            bail!("there is no such message");
        }
        let kept = if files { self.files_back(&open, turn, false).await? } else { Vec::new() };
        let session = self.session_at(&open, &thread, turn - 1).await;
        if let Some(kept) = open.kept.lock().await.take() {
            open.let_go(kept.session);
        }
        open.edit(|t| {
            t.cuts.push((turn, t.turns));
            t.session = session;
            t.context = None;
            t.state = State::Idle;
        });
        let said = open.said_in(turn);
        open.write(json!({ "kind": "rewound", "to": turn, "until": thread.turns, "files": files, "kept": kept, "was": thread.session }));
        Ok((said, kept))
    }

    /// Undo a [`Self::rewind`], as long as nothing was said since.
    pub async fn unwind(self: &Arc<Self>, id: &str) -> anyhow::Result<Vec<String>> {
        let open = self.get(id).context("there is no such thread")?;
        let _held = self.hold(&open)?;
        let last = open.log().entries.last().cloned().filter(|e| e["kind"] == "rewound" && e["undo"] != true).context("something was said since")?;
        let turn = last["to"].as_u64().unwrap_or_default() as usize;
        let kept = if last["files"] == true { self.files_back(&open, turn, true).await? } else { Vec::new() };
        if let Some(kept) = open.kept.lock().await.take() {
            open.let_go(kept.session);
        }
        open.edit(|t| {
            t.cuts.pop();
            t.session = serde_json::from_value(last["was"].clone()).ok().flatten();
        });
        open.write(json!({ "kind": "rewound", "undo": true, "to": turn, "kept": kept }));
        Ok(kept)
    }

    async fn files_back(self: &Arc<Self>, open: &Arc<Open>, turn: usize, undo: bool) -> anyhow::Result<Vec<String>> {
        let thread = open.view();
        let folder = self.folders.of(&thread.cwd).try_take(&thread.title).map_err(|by| anyhow::anyhow!("“{by}” is working in this folder; stop it or wait for it"))?;
        let open = Arc::clone(open);
        let kept = tokio::task::spawn_blocking(move || {
            let kept = if undo { work::unrestore(&thread, turn) } else { work::restore(&thread, turn) };
            open.recount();
            kept
        })
        .await?;
        drop(folder);
        kept
    }

    /// A session that remembers the conversation up to the end of `turn`. `None` when the engine cannot go back: the next
    /// message then tells it what was said, as after a change of engine.
    async fn session_at(self: &Arc<Self>, open: &Arc<Open>, thread: &Thread, turn: usize) -> Option<Resume> {
        let mark = open.mark_at(thread, turn)?;
        let harness = self.engine(thread).ok().filter(|h| h.has_live())?;
        let own = open.line.get().filter(|_| thread.session.as_ref().is_some_and(|s| s.id == mark.session));
        let id = match own {
            Some(live) => tokio::time::timeout(SOON, live.fork(&mark.at)).await.ok()?.ok()?,
            // The mark is from an older session, or the engine rests.
            None => {
                let line = Line::default();
                let task = WorkerTask { live: Some(line.clone()), ..self.task(open, thread, harness.as_ref(), String::new()) };
                let session = tokio::time::timeout(2 * SOON, open_only(harness.as_ref(), Some(&mark.session), task, self.gate(open, thread, harness.as_ref()))).await.ok()?.ok()?;
                let id = match line.get() {
                    Some(live) => tokio::time::timeout(SOON, live.fork(&mark.at)).await.ok().and_then(Result::ok),
                    None => None,
                };
                session.detach();
                id?
            }
        };
        Some(Resume { engine: thread.engine.clone(), id, mode: thread.mode, bare: false })
    }

    /// Carry the conversation on from the end of `turn` in a thread of its own, in the same folder.
    pub async fn split(self: &Arc<Self>, id: &str, turn: usize) -> anyhow::Result<Arc<Open>> {
        let from = self.get(id).context("there is no such thread")?;
        let old = from.view();
        if turn == 0 || turn > old.turns || old.was_cut(turn) || (turn == old.turns && from.gear.lock().unwrap().busy) {
            bail!("there is nothing to go on from yet");
        }
        let session = self.session_at(&from, &old, turn).await;
        let new = format!("{}-{}", rfc3339_now().get(..10).unwrap_or("day"), random_hex(4)?);
        let dir = self.root.join(&new);
        std::fs::create_dir_all(&dir)?;
        let now = rfc3339_now();
        let title: String = format!("{} (2)", old.title.trim_end_matches(" (2)")).chars().take(120).collect();
        let thread = Thread {
            id: new.clone(), title, session, sleeps: None, last: None, turns: turn, state: State::Idle, queue: Vec::new(), pinned: false, done: false, unread: false,
            parent: None, taken: 0, waits: Vec::new(), context: None, later: None, pr_mark: None, made: now.clone(), changed: now, rev: 0,
            cuts: old.cuts.iter().copied().filter(|c| c.1 <= turn).collect(), ..old.clone()
        };
        let open = Arc::new(Open::new(dir, thread, Arc::clone(&self.admin)));
        open.edit(|_| ());
        {
            let source = from.log();
            let mut log = open.log();
            for entry in source.entries.iter().filter(|e| e["turn"].as_u64().is_some_and(|t| t as usize <= turn) && e["kind"] != "helper") {
                let mut entry = entry.clone();
                entry["n"] = json!(log.entries.len());
                open.keep(&mut log, &entry);
                log.entries.push(entry);
            }
        }
        // The files as they were before and after each message, so that going back works there too.
        let (cwd, a, b) = (old.cwd.clone(), old.id.clone(), new.clone());
        let _ = tokio::task::spawn_blocking(move || crate::checkpoints::copy_run(&cwd, &a, &b, turn)).await;
        self.open.lock().unwrap().insert(new, Arc::clone(&open));
        open.write(json!({ "kind": "split", "id": old.id, "title": old.title }));
        self.tell(&open);
        Ok(open)
    }

    /// Go on by itself when the limit that ended the last turn is over, or not after all.
    pub fn later(self: &Arc<Self>, id: &str, on: bool) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let at = on.then(|| open.log().entries.iter().rev().find(|e| e["kind"] == "end").and_then(|e| e["limit"]["when"].as_u64()).context("nobody said when the limit ends")).transpose()?;
        open.edit(|t| t.later = at);
        self.tell(&open);
        if at.is_some() {
            self.wait_for(open);
        }
        Ok(())
    }

    /// One sleeping task for each thread that waits for a limit. It looks at the clock on the wall once a minute, because
    /// a computer that slept would otherwise wait that much longer.
    pub(super) fn wait_for(self: &Arc<Self>, open: Arc<Open>) {
        let Ok(hand) = tokio::runtime::Handle::try_current() else { return };
        let Some(at) = open.view().later else { return };
        let me = Arc::downgrade(self);
        hand.spawn(async move {
            loop {
                let left = at.saturating_sub(now_unix());
                if left == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(left.min(60))).await;
            }
            let Some(me) = me.upgrade() else { return };
            // Taken back, said something else, or asked for a later time.
            if open.edit(|t| (t.later == Some(at)).then(|| t.later = None)).is_none() {
                return;
            }
            let thread = open.view();
            let said = match open.silent(thread.turns) {
                true => open.said_in(thread.turns),
                false => Said { text: "The limit is over. Go on where you stopped.".into(), by: Some(tools::TASKMASTER.into()), ..Default::default() },
            };
            let _ = me.say(&thread.id, said, false);
        });
    }
}

impl Threads {
    /// Bring a thread back at the time the person chose. One look at the clock a minute for each that sleeps.
    pub(super) fn wake_later(self: &Arc<Self>, open: Arc<Open>) {
        let Ok(hand) = tokio::runtime::Handle::try_current() else { return };
        let Some(at) = open.view().sleeps else { return };
        let me = Arc::downgrade(self);
        hand.spawn(async move {
            loop {
                let left = at.saturating_sub(now_unix());
                if left == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(left.min(60))).await;
            }
            let Some(me) = me.upgrade() else { return };
            let woke = open.edit(|t| {
                (t.sleeps == Some(at)).then(|| {
                    t.sleeps = None;
                    t.unread = true;
                    t.changed = crate::time::rfc3339_now();
                })
            });
            if woke.is_some() {
                me.tell(&open);
            }
        });
    }
}

/// Start or resume a session without saying anything to the model.
async fn open_only(harness: &dyn Harness, id: Option<&str>, task: WorkerTask, gate: Arc<dyn PermissionGate>) -> anyhow::Result<Box<dyn tm_harness::Session>> {
    let (tx, mut rx) = mpsc::channel(64);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let (result, session) = match id {
        Some(id) => harness.resume_kept(id, String::new(), task, gate, tx).await,
        None => harness.run_kept(task, gate, tx).await,
    };
    drain.abort();
    result?;
    session.context("the engine did not stay open")
}

impl Thread {
    /// Whether the person took this turn back.
    pub(super) fn was_cut(&self, turn: usize) -> bool {
        self.cuts.iter().any(|(a, b)| (*a..=*b).contains(&turn))
    }
}

impl Open {
    pub(super) fn let_go(&self, session: Box<dyn tm_harness::Session>) {
        session.detach();
        self.line.set(None);
    }

    /// What the person said to begin this turn.
    pub(super) fn said_in(&self, turn: usize) -> Said {
        let turn = json!(turn);
        let log = self.log();
        let mine: Vec<&Value> = log.entries.iter().filter(|e| e["turn"] == turn && e["kind"] == "person" && e["by"].is_null() && e["mid"] != true).collect();
        Said {
            text: mine.iter().filter_map(|e| e["text"].as_str()).collect::<Vec<_>>().join("\n\n"),
            files: mine.iter().filter_map(|e| e["files"].as_array()).flatten().filter_map(|f| f.as_str().map(str::to_string)).collect(),
            by: None,
        }
    }

    /// The engine's name for the end of the last turn up to `turn` that still counts, when that is one of this engine.
    fn mark_at(&self, thread: &Thread, turn: usize) -> Option<Mark> {
        let turn = (1..=turn).rev().find(|t| !thread.was_cut(*t))?;
        let log = self.log();
        let mark = &log.entries.iter().rev().find(|e| e["turn"] == turn && e["kind"] == "end")?["mark"];
        (mark["engine"] == json!(thread.engine)).then_some(())?;
        Some(Mark { session: mark["session"].as_str()?.into(), at: mark["at"].as_str()?.into() })
    }
}

/// `/review` or `/skill:name with words`, which an engine only knows at the very beginning. `/home/x is full` is not one.
pub(super) fn is_command(text: &str) -> bool {
    text.strip_prefix('/').and_then(|t| t.split_whitespace().next()).is_some_and(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')))
}

pub(super) fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// When a limit ends, from the words the engine used: "6:30 PM", "18:30", "Jan 4 at 5pm", a timestamp, seconds since 1970.
/// `None` when that is not clear. A guess would let somebody wait for nothing.
pub(super) fn reset_time(words: &str, now: u64, offset: i64) -> Option<u64> {
    let words = words.trim().trim_end_matches('.');
    if let Some(at) = crate::time::parse_rfc3339(words).or_else(|| words.parse::<u64>().ok().filter(|n| *n > 1_000_000_000)) {
        return (at > now).then_some(at);
    }
    // "5pm (Europe/Berlin)" is in the person's own time.
    let low = words.split('(').next().unwrap_or_default().to_lowercase().replace(',', " ");
    let mut clock = None;
    let mut month = None;
    let mut day = None;
    let mut parts = low.split_whitespace().peekable();
    while let Some(word) = parts.next() {
        if matches!(word, "at" | "on" | "today") {
            continue;
        }
        const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
        if let Some(m) = word.get(..3).and_then(|w| MONTHS.iter().position(|m| *m == w)).filter(|_| word.chars().all(char::is_alphabetic)) {
            month = Some(m as i64 + 1);
            continue;
        }
        let half = ["am", "pm"].into_iter().find(|h| word.ends_with(h)).or_else(|| parts.next_if(|w| matches!(*w, "am" | "pm")).map(|w| if w == "am" { "am" } else { "pm" }));
        let digits = word.trim_end_matches(['a', 'p', 'm']);
        if half.is_none() && !digits.contains(':') {
            day = Some(digits.trim_end_matches(char::is_alphabetic).parse::<i64>().ok().filter(|d| (1..=31).contains(d))?);
            continue;
        }
        let (h, m) = digits.split_once(':').unwrap_or((digits, "0"));
        let (h, m) = (h.parse::<u64>().ok()?, m.split(':').next()?.parse::<u64>().ok()?);
        let h = match half {
            Some(_) if !(1..=12).contains(&h) => return None,
            Some("am") => h % 12,
            Some(_) => h % 12 + 12,
            None => h,
        };
        if h > 23 || m > 59 {
            return None;
        }
        clock = Some(h * 3600 + m * 60);
    }
    let clock = clock?;
    let here = now.checked_add_signed(offset)?;
    let at = match (month, day) {
        (Some(month), Some(day)) => {
            let year: i64 = crate::time::rfc3339(here).get(..4)?.parse().ok()?;
            let on = |y| crate::time::parse_naive_datetime_parts(&format!("{y:04}-{month:02}-{day:02}"), "00:00").map(|d| d + clock);
            on(year).filter(|at| at + 86_400 > here).or_else(|| on(year + 1))?
        }
        (None, None) => {
            let today = here - here % 86_400 + clock;
            if today > here { today } else { today + 86_400 }
        }
        _ => return None,
    };
    at.checked_add_signed(-offset).filter(|at| *at > now)
}

impl Threads {
    pub(super) fn engine(&self, thread: &Thread) -> anyhow::Result<Arc<dyn Harness>> {
        let harness = (self.harness)(&thread.engine)?;
        Ok(if thread.mode == Mode::Full { harness.unboxed().unwrap_or(harness) } else { harness })
    }
}
