//! One turn: save the files, give the message to the agent, write down what it does, save the files again.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use async_trait::async_trait;
use serde_json::{Value, json};
use tm_harness::{Decision, Harness, HarnessEvent, PermissionGate, PermissionMode, PermissionRequest, RunSummary, Session, ShellScope, ToolKind, WorkerTask, WorktreeGate};
use tokio::sync::{mpsc, oneshot};

use super::share::{Hold, Marks};
use super::{Ask, Mode, Open, Resume, Said, State, Threads, find, tools};
use crate::secret::random_hex;
use crate::time::rfc3339_now;
use crate::{checkpoints, reply};

/// A provider that stays running between turns answers at once, but holds memory.
const REST_AFTER: Duration = Duration::from_secs(8 * 60);
/// What a new session hears of an old conversation, from the end back.
const RETOLD: usize = 14_000;
/// Arguments of a tool call kept for the screen. A whole new file is longer than anyone reads there.
const ARGS: usize = 12_000;

/// A provider session that is still open, and what it was opened for.
pub struct Kept {
    session: Box<dyn Session>,
    fits: (String, Option<String>, Option<String>, Mode),
    used: Instant,
}

struct Over {
    result: anyhow::Result<RunSummary>,
    said: String,
}

impl Threads {
    /// Say something in a thread. While a turn is on it waits, or with `now` stops the turn and goes first.
    pub fn say(self: &Arc<Self>, id: &str, said: Said, now: bool) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let mut gear = open.gear.lock().unwrap();
        open.edit(|t| {
            if now {
                t.queue.insert(0, said);
            } else {
                t.queue.push(said);
            }
            t.done = false;
            t.unread = false;
            t.changed = rfc3339_now();
        });
        gear.fresh = true;
        if std::mem::replace(&mut gear.busy, true) {
            drop(gear);
            if now {
                self.stop_turn(&open);
            }
            self.tell(&open);
            return Ok(());
        }
        drop(gear);
        let me = Arc::clone(self);
        tokio::spawn(async move { me.drive(open).await });
        Ok(())
    }

    /// The files are back, or an old turn is closed. What was said meanwhile goes on now.
    pub(super) fn release(self: &Arc<Self>, open: &Arc<Open>) {
        let mut gear = open.gear.lock().unwrap();
        gear.busy = gear.fresh && !open.view().queue.is_empty() && tokio::runtime::Handle::try_current().is_ok();
        if gear.busy {
            let (me, open) = (Arc::clone(self), Arc::clone(open));
            tokio::spawn(async move { me.drive(open).await });
        }
    }

    /// The service ended in the middle of a turn. Save the files as they are, so that what it did can be seen and taken back.
    pub(super) fn mend(self: &Arc<Self>, open: &Arc<Open>) {
        let thread = open.view();
        let mut marks = Marks::default();
        for n in open.unfinished() {
            open.rewrite(n, |e| e["ok"] = json!(false));
        }
        for e in open.log().entries.iter().filter(|e| e["turn"] == json!(thread.turns) && e["kind"] == "tool") {
            marks.call(e["id"].as_str().unwrap_or_default(), e["name"].as_str().unwrap_or_default(), &e["input"]);
            marks.result(e["id"].as_str().unwrap_or_default(), e["diff"].as_str());
        }
        marks.until(std::fs::metadata(open.dir.join("log.jsonl")).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now()));
        let mut end = json!({ "kind": "end", "state": "stopped", "text": "Taskmaster was closed in the middle of this. Send a message to go on." });
        let before = checkpoints::turn_ref(&thread.id, thread.turns);
        if thread.mode != Mode::Plan
            && let Ok(Some(after)) = checkpoints::capture_after(&thread.cwd, &thread.id, thread.turns)
        {
            end["files"] = open.sort_out(&marks, super::work::files_between(&thread.cwd, &before, &after));
        }
        open.write(end);
        let asked = thread.parent.is_some() && open.log().entries.iter().rev().find(|e| e["kind"] == "person").is_some_and(|e| !e["by"].is_null());
        self.release(open);
        self.tell(open);
        if asked {
            self.hand_back(open);
        }
        open.rest();
    }

    /// Wait until no other thread changes files in this folder. `None` when the person pressed Stop meanwhile.
    async fn my_turn(&self, open: &Arc<Open>) -> Option<Option<Hold>> {
        let thread = open.view();
        if thread.mode == Mode::Plan {
            return Some(None);
        }
        let folder = self.folders.of(&thread.cwd);
        let by = match folder.try_take(&thread.title) {
            Ok(hold) => return Some(Some(hold)),
            Err(by) => by,
        };
        *open.behind.lock().unwrap() = Some(by);
        open.edit(|t| t.state = State::Working);
        self.tell(open);
        let hold = loop {
            tokio::select! {
                hold = folder.take(&thread.title) => break Some(Some(hold)),
                () = open.stop.notified() => if open.gear.lock().unwrap().halt { break None },
            }
        };
        *open.behind.lock().unwrap() = None;
        if hold.is_none() {
            open.edit(|t| t.state = State::Stopped);
        }
        hold
    }

    /// End the turn. What waits in the queue stays there until the person says something again.
    pub fn stop(&self, id: &str) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let busy = {
            let mut gear = open.gear.lock().unwrap();
            gear.halt = gear.busy;
            gear.fresh = false;
            gear.busy
        };
        if busy {
            self.stop_turn(&open);
        }
        self.admin.cancel(&tools::owner(id));
        // Whoever stops the agent stops what it started.
        let helpers: Vec<_> = self.helpers(id).into_iter().filter(|h| tools::busy(&h.view())).collect();
        if !busy && !helpers.is_empty() {
            open.edit(|t| t.state = State::Stopped);
            self.tell(&open);
        }
        for helper in helpers {
            self.stop(&helper.view().id)?;
        }
        Ok(())
    }

    fn stop_turn(&self, open: &Open) {
        open.asks.lock().unwrap().clear();
        open.stop.notify_one();
    }

    pub(super) async fn drive(self: Arc<Self>, open: Arc<Open>) {
        let at_work = &crate::phone_notes::feed().threads;
        at_work.fetch_add(1, Ordering::Relaxed);
        loop {
            {
                let mut gear = open.gear.lock().unwrap();
                let now = open.view();
                if now.queue.is_empty() || ((gear.halt || now.state == State::Failed) && !gear.fresh) {
                    gear.busy = false;
                    break;
                }
                (gear.halt, gear.fresh) = (false, false);
            }
            let Some(_folder) = self.my_turn(&open).await else { continue };
            // It may have been taken back while it waited.
            let said = open.edit(|t| {
                // What helpers reported goes together, with the person's next message after it.
                let reports = t.queue.iter().take_while(|s| s.by.is_some()).count();
                let end = (reports + 1).min(t.queue.len());
                t.queue.drain(..end).collect::<Vec<_>>()
            });
            if !said.is_empty() {
                self.turn(&open, said).await;
            } else {
                open.edit(|t| t.state = State::Idle);
            }
        }
        at_work.fetch_sub(1, Ordering::Relaxed);
        self.tell(&open);
        open.rest();
        tokio::spawn(async move {
            tokio::time::sleep(REST_AFTER + Duration::from_secs(1)).await;
            let mut kept = open.kept.lock().await;
            if kept.as_ref().is_some_and(|k| k.used.elapsed() >= REST_AFTER)
                && let Some(kept) = kept.take()
            {
                kept.session.detach();
            }
        });
    }

    async fn turn(self: &Arc<Self>, open: &Arc<Open>, said: Vec<Said>) {
        let began = Instant::now();
        // A stop that arrived between two turns must not end this one.
        let _ = futures_util::FutureExt::now_or_never(open.stop.notified());
        open.trusted.store(false, Ordering::Release);
        let thread = open.edit(|t| {
            t.turns += 1;
            t.state = State::Working;
            t.changed = rfc3339_now();
            t.clone()
        });
        for said in &said {
            let mut entry = json!({ "kind": "person", "text": said.text, "files": said.files, "engine": thread.engine, "model": thread.model, "mode": thread.mode });
            if let Some(by) = &said.by {
                entry["by"] = json!(by);
                entry["from"] = json!(self.get(by).map(|t| t.view().title));
            }
            open.write(entry);
        }
        // A turn another agent asked for is that agent's to read, not the person's.
        let asked = thread.parent.is_some() && said.iter().all(|s| s.by == thread.parent);
        self.tell(open);

        // Before anything can touch the files. Where there is no git there is no way back, and the app says so.
        let before = checkpoints::capture_async(&thread.cwd, &thread.id, thread.turns).await;

        let over = tokio::select! {
            over = self.ask_agent(open, &thread, &said) => Some(over),
            () = open.stop.notified() => None,
        };
        open.asks.lock().unwrap().clear();
        crate::phone_notes::feed().clear(open.tag());
        for n in open.unfinished() {
            open.rewrite(n, |e| e["ok"] = json!(over.is_some()));
        }

        // An agent that only reads changed nothing. What did change is somebody else's.
        let after = match thread.mode {
            Mode::Plan => None,
            _ => checkpoints::capture_after_async(&thread.cwd, &thread.id, thread.turns).await,
        };
        let (cwd, id, turn) = (thread.cwd.clone(), thread.id.clone(), thread.turns);
        let files = match (before, after) {
            (Some(a), Some(b)) => tokio::task::spawn_blocking(move || super::work::files_between(&cwd, &a, &b)).await.unwrap_or_default(),
            _ => Vec::new(),
        };
        let marks = std::mem::take(&mut *open.marks.lock().unwrap());
        let files = open.sort_out(&marks, files);
        let (cwd2, turns, theirs) = (thread.cwd.clone(), thread.turns, open.view().theirs);
        let total = tokio::task::spawn_blocking(move || super::work::total(&cwd2, &id, turns, &theirs)).await.unwrap_or_default();

        let mut end = json!({ "kind": "end", "secs": began.elapsed().as_secs(), "files": files, "turn": turn });
        let mut used = 0;
        let state = match over {
            None => {
                end["text"] = json!("Stopped.");
                State::Stopped
            }
            Some(Over { result: Ok(summary), said }) => {
                used = summary.usage.total();
                end["tokens"] = json!({ "input": summary.usage.input, "output": summary.usage.output, "cached": summary.usage.cache_read });
                // Code about rate limits, or a word on a login page, is an answer like any other.
                let worked = open.log().entries.iter().rev().take_while(|e| e["turn"] == turn).any(|e| e["kind"] == "tool");
                match reply::limit_of_answer(&said, worked) {
                    Some(hit) => {
                        end["limit"] = limit(&thread.engine, hit);
                        State::Failed
                    }
                    None if summary.ok => State::Idle,
                    None => {
                        end["text"] = json!("The engine ended this turn without finishing.");
                        State::Failed
                    }
                }
            }
            Some(Over { result: Err(err), .. }) => {
                match reply::limit_from_error(&err) {
                    Some(hit) => end["limit"] = limit(&thread.engine, hit),
                    None => end["text"] = json!(crate::redact::redact(&format!("{err:#}"))),
                }
                State::Failed
            }
        };
        end["state"] = json!(state);
        open.write(end);
        let (me, root) = (Arc::clone(self), thread.cwd.clone());
        // Not waited for: somebody may be asking just now, and holds the index.
        tokio::task::spawn_blocking(move || me.finder.look_again(&root));
        open.gear.lock().unwrap().fresh = false;
        open.edit(|t| {
            t.state = state;
            t.tokens += used;
            (t.added, t.removed) = total;
            t.unread = !asked && open.frames.receiver_count() == 0;
            t.changed = rfc3339_now();
        });
        self.tell(open);
        if asked {
            return self.hand_back(open);
        }
        let after = open.view();
        // With helpers still at work it only pauses, and goes on when they report.
        if state == State::Idle && self.helpers(&after.id).iter().any(|h| tools::busy(&h.view())) {
            return;
        }
        // With more in the queue it is not over yet, and the one who pressed Stop knows.
        if after.unread && state != State::Stopped && (after.queue.is_empty() || state == State::Failed) {
            open.call_over(&after, if state == State::Failed { "failed" } else { "done" }, None);
        }
    }

    async fn ask_agent(self: &Arc<Self>, open: &Arc<Open>, thread: &super::Thread, said: &[Said]) -> Over {
        let (tx, rx) = mpsc::channel(256);
        let listening = listen(open, rx);
        let running = self.run(open, thread, said, tx);
        let (result, said) = tokio::join!(running, listening);
        Over { result, said }
    }

    async fn run(self: &Arc<Self>, open: &Arc<Open>, thread: &super::Thread, said: &[Said], tx: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        let mut harness = (self.harness)(&thread.engine)?;
        if thread.mode == Mode::Full {
            harness = harness.unboxed().unwrap_or(harness);
        }
        let mut message = said.iter().map(|s| message(thread, s, s.by.as_deref().and_then(|by| self.get(by)).map(|t| t.view()).as_ref())).collect::<Vec<_>>().join("\n\n");
        if let Some(old) = thread.session.as_ref().filter(|s| s.engine == thread.engine && s.mode != thread.mode) {
            message = format!("{}{message}", allowed_now(old.mode, thread.mode));
        }
        let fits = (thread.engine.clone(), thread.model.clone(), thread.effort.clone(), thread.mode);
        let gate: Arc<dyn PermissionGate> = Arc::new(Gate { inner: gate(thread, harness.as_ref(), self.attached(open)), open: Arc::clone(open), threads: Arc::clone(self), mode: thread.mode });

        let mut kept = open.kept.lock().await;
        if let Some(mut warm) = kept.take() {
            if warm.fits == fits {
                warm.session.rebind_gate(Arc::clone(&gate));
                let result = warm.session.follow_up(message.clone(), tx.clone(), crate::settings::NO_LIMIT).await;
                if result.as_ref().is_ok_and(|r| r.ok) {
                    warm.used = Instant::now();
                    *kept = Some(warm);
                    return result;
                }
                warm.session.detach();
                // It died between two messages, as after a night with the lid closed. Nobody heard this one, so start it again.
                if result.is_ok() || !open.silent(thread.turns) || result.as_ref().err().and_then(reply::limit_from_error).is_some() {
                    return result;
                }
            } else {
                warm.session.detach();
            }
        }

        let (root, find) = (thread.cwd.clone(), said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n"));
        let tools = self.access(open);
        let task = |message| WorkerTask { dictionary: tools.clone(), ..task(thread, harness.as_ref(), message) };
        let me = Arc::clone(self);
        let resume = thread.session.clone().filter(|s| s.engine == thread.engine);
        let first = thread.turns == 1;
        let places = match first && self.hints {
            true => tokio::task::spawn_blocking(move || me.finder.locate(&root, &find, 6)).await.unwrap_or_default(),
            false => Vec::new(),
        };
        if !places.is_empty() {
            open.write(json!({ "kind": "places", "places": places }));
        }
        let fresh = format!("{}{}{message}", find::hint(&places), open.retold(thread.turns));
        let (result, session) = match resume {
            Some(old) => {
                let (result, session) = harness.resume_kept(&old.id, message.clone(), task(message), Arc::clone(&gate), tx.clone()).await;
                // A session the provider no longer has fails before a word is said. Then the conversation is told again.
                if result.is_err() && open.silent(thread.turns) && result.as_ref().err().and_then(reply::limit_from_error).is_none() {
                    open.edit(|t| t.session = None);
                    harness.run_kept(task(fresh), gate, tx).await
                } else {
                    (result, session)
                }
            }
            None => harness.run_kept(task(fresh), gate, tx).await,
        };
        if let Some(session) = session {
            if harness.can_ask() {
                *kept = Some(Kept { session, fits, used: Instant::now() });
            } else {
                // Claude Code and Codex start again for each turn, and would delete their record of it when dropped.
                session.detach();
            }
        }
        result
    }
}

/// Write down what the agent says and does, and return its words.
async fn listen(open: &Arc<Open>, mut rx: mpsc::Receiver<HarnessEvent>) -> String {
    let mut said = String::new();
    let mut at: Option<(usize, &'static str)> = None;
    while let Some(event) = rx.recv().await {
        let words = match &event {
            HarnessEvent::Text { text } => Some(("text", text)),
            HarnessEvent::Thought { text } => Some(("thought", text)),
            _ => None,
        };
        if let Some((kind, words)) = words {
            if kind == "text" {
                said.push_str(words);
            }
            match at {
                Some((n, same)) if same == kind => open.append(n, words),
                _ => {
                    if words.trim().is_empty() {
                        continue;
                    }
                    if let Some((n, _)) = at {
                        open.close_entry(n);
                    }
                    at = Some((open.write(json!({ "kind": kind, "text": words.trim_start() })), kind));
                }
            }
            continue;
        }
        match event {
            HarnessEvent::ToolCall { id, name, input } => {
                open.marks.lock().unwrap().call(&id, &name, &input);
                if let Some((n, _)) = at.take() {
                    open.close_entry(n);
                }
                match open.tool(&id) {
                    // Some engines name a call first and send its arguments after it.
                    Some(n) => open.rewrite(n, |e| e["input"] = clip(input)),
                    None => {
                        open.write(json!({ "kind": "tool", "id": id, "name": name, "input": clip(input) }));
                    }
                }
            }
            HarnessEvent::ToolResult { id, text, diff } => {
                open.marks.lock().unwrap().result(&id, diff.as_deref());
                if let Some(n) = open.tool(&id) {
                    let text = crate::redact::redact(&text).into_owned();
                    open.rewrite(n, |e| {
                        e["ok"] = json!(e["ok"] != json!(false));
                        if !text.is_empty() {
                            e["out"] = json!(text);
                        }
                        if let Some(diff) = diff {
                            e["diff"] = json!(diff);
                        }
                    });
                }
            }
            HarnessEvent::ToolDiff { id, diff, .. } => {
                open.marks.lock().unwrap().result(&id, Some(&diff));
                if let Some(n) = open.tool(&id) {
                    open.rewrite(n, |e| e["diff"] = json!(diff));
                }
            }
            HarnessEvent::PermissionDecided { tool, allowed: false } => open.refused(&tool),
            HarnessEvent::SessionStarted { session_id } => open.edit(|t| t.session = Some(Resume { engine: t.engine.clone(), id: session_id, mode: t.mode })),
            HarnessEvent::ModelSelected { used, .. } => open.used_model(&used),
            _ => {}
        }
    }
    if let Some((n, _)) = at {
        open.close_entry(n);
    }
    said
}

impl Open {
    /// The entry of a tool call in this turn. Looks back from the end, over this turn only.
    fn tool(&self, id: &str) -> Option<usize> {
        let turn = json!(self.view().turns);
        self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == "tool" && e["id"] == id).and_then(|e| e["n"].as_u64()).map(|n| n as usize)
    }

    /// Say of each file whether the agent changed it, and remember the ones it did not.
    fn sort_out(&self, marks: &Marks, files: Vec<super::work::Touched>) -> Value {
        let cwd = self.view().cwd;
        let files: Vec<(bool, super::work::Touched)> = files.into_iter().map(|f| (marks.made(&cwd, &f.path), f)).collect();
        // What the agent changed in any turn stays part of the work, whoever changed it after that.
        let mut its: HashSet<String> = files.iter().filter(|(made, _)| *made).map(|(_, f)| f.path.clone()).collect();
        for e in self.log().entries.iter().filter(|e| e["kind"] == "end") {
            its.extend(e["files"].as_array().into_iter().flatten().filter(|f| f["theirs"] != true).filter_map(|f| f["path"].as_str()).map(str::to_string));
        }
        self.edit(|t| {
            t.theirs.extend(files.iter().filter(|(made, _)| !made).map(|(_, f)| f.path.clone()));
            t.theirs.retain(|p| !its.contains(p));
            t.theirs.sort();
            t.theirs.dedup();
        });
        files
            .into_iter()
            .map(|(made, f)| {
                let mut file = json!(f);
                if !made {
                    file["theirs"] = json!(true);
                }
                file
            })
            .collect()
    }

    fn unfinished(&self) -> Vec<usize> {
        let turn = json!(self.view().turns);
        self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).filter(|e| e["kind"] == "tool" && e["ok"].is_null()).filter_map(|e| e["n"].as_u64()).map(|n| n as usize).collect()
    }

    fn refused(&self, tool: &str) {
        let turn = json!(self.view().turns);
        let at = self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == "tool" && e["ok"].is_null() && e["name"] == tool).and_then(|e| e["n"].as_u64());
        if let Some(n) = at {
            self.rewrite(n as usize, |e| {
                e["ok"] = json!(false);
                e["refused"] = json!(true);
            });
        }
    }

    pub(super) fn tag(&self) -> String {
        format!("code-{}", self.view().id)
    }

    /// Nobody has this thread on a screen: say it on the desktop and on the phone, in the agent's own words.
    /// Once per message or question, so its cost does not grow with the length of a turn.
    pub(super) fn call_over(&self, thread: &super::Thread, kind: &str, wants: Option<&str>) {
        let last = |k: &str, field: &str| {
            let turn = json!(thread.turns);
            self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == k).and_then(|e| e[field].as_str().map(str::to_string))
        };
        let limit = || {
            let log = self.log();
            log.entries.last().and_then(|e| e["limit"]["text"].as_str().map(str::to_string))
        };
        let words = match kind {
            "needs" => format!("May I run this? {}", wants.unwrap_or("Open the thread to see it.")),
            "failed" => limit().or_else(|| last("end", "text")).unwrap_or_else(|| "It stopped before it was done.".into()),
            _ => last("text", "text").unwrap_or_else(|| "It is done.".into()),
        };
        let title = match kind {
            "needs" => format!("Waiting for you: {}", thread.title),
            "failed" => format!("Stopped: {}", thread.title),
            _ => thread.title.clone(),
        };
        let words = crate::redact::redact(&words).into_owned();
        crate::notify::try_send_desktop(&title, &crate::notify::first_sentence(&words, 180));
        crate::phone_notes::feed().push(crate::phone_notes::PhoneNote {
            kind: kind.into(),
            title,
            body: crate::notify::phone_text(&words, 600),
            path: format!("/code/{}", thread.id),
            tag: self.tag(),
            about: thread.title.clone(),
            ..Default::default()
        });
    }

    fn used_model(&self, used: &str) {
        let turn = json!(self.view().turns);
        let at = self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == "person").and_then(|e| e["n"].as_u64());
        if let Some(n) = at {
            self.rewrite(n as usize, |e| e["used"] = json!(used));
        }
    }

    /// Nothing has come from the agent in this turn yet.
    fn silent(&self, turn: usize) -> bool {
        let turn = json!(turn);
        !self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).any(|e| matches!(e["kind"].as_str(), Some("text" | "tool" | "thought")))
    }

    /// The conversation before this turn, for a session that was not there.
    pub(super) fn retold(&self, turn: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut room = RETOLD;
        for entry in self.log().entries.iter().rev().filter(|e| e["turn"].as_u64().is_some_and(|t| (t as usize) < turn)) {
            let part = match entry["kind"].as_str() {
                Some("person") => format!("{}: {}\n", entry["from"].as_str().unwrap_or("Person"), entry["text"].as_str().unwrap_or_default()),
                Some("text") => format!("You: {}\n", entry["text"].as_str().unwrap_or_default()),
                Some("end") => {
                    let files: Vec<&str> = entry["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).take(20).collect();
                    if files.is_empty() { continue } else { format!("(You changed {})\n", files.join(", ")) }
                }
                _ => continue,
            };
            if part.len() > room {
                break;
            }
            room -= part.len();
            parts.push(part);
        }
        if parts.is_empty() {
            return String::new();
        }
        parts.reverse();
        format!("What was said in this thread before, oldest first. The files are as they are now:\n{}\nThe person says now:\n", parts.concat())
    }
}

/// The rules came with the first message. When they change, the agent is told.
fn allowed_now(was: Mode, is: Mode) -> &'static str {
    match (was, is) {
        (_, Mode::Plan) => "(From now on only read and plan. Do not edit files or run commands until told.)\n\n",
        (Mode::Plan, _) => "(You may edit files and run commands now.)\n\n",
        _ => "",
    }
}

fn message(thread: &super::Thread, said: &Said, from: Option<&super::Thread>) -> String {
    let text = tools::framed(thread, said, from);
    if said.files.is_empty() {
        return text;
    }
    format!("{text}\n\nAttached, to be opened from disk:\n{}", said.files.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n"))
}

fn clip(mut input: Value) -> Value {
    if let Some(map) = input.as_object_mut() {
        for value in map.values_mut() {
            if let Some(text) = value.as_str() {
                let mut text = crate::redact::redact(text).into_owned();
                if text.len() > ARGS {
                    let mut end = ARGS;
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    text.truncate(end);
                    text.push('…');
                }
                *value = json!(text);
            }
        }
    }
    input
}

fn limit(engine: &str, hit: reply::ProviderLimit) -> Value {
    json!({ "engine": engine, "kind": hit.kind, "reset": hit.reset, "after": hit.retry_after_secs, "text": hit.raw })
}

fn task(thread: &super::Thread, harness: &dyn Harness, brief: String) -> WorkerTask {
    let read_only = thread.mode == Mode::Plan;
    let mut task = WorkerTask {
        brief,
        cwd: thread.cwd.clone(),
        model: thread.model.clone(),
        effort: thread.effort.clone(),
        // The work takes the time it takes. The person's Stop ends it.
        timeout: crate::settings::NO_LIMIT,
        read_only,
        shell: (!read_only && harness.sandboxed_shell()).then(|| shell(thread)),
        permission_mode: Some(match thread.mode {
            Mode::Full => PermissionMode::FullAccess,
            Mode::Ask => PermissionMode::AutoEdits,
            _ => PermissionMode::Auto,
        }),
        native_search: harness.has_native_search(),
        ..WorkerTask::default()
    };
    task.act_as_partner();
    task
}

/// What a command may touch besides the folder the agent works in. The rest of the home folder is not there for it.
fn shell(thread: &super::Thread) -> ShellScope {
    let home = crate::settings::home_dir().unwrap_or_default();
    let cache = home.join(".taskmaster/code/cache");
    let text = |p: PathBuf| p.display().to_string();
    let mut scope = ShellScope {
        writable: vec![cache.clone()],
        readable: Vec::new(),
        env: vec![
            ("npm_config_cache".into(), text(cache.join("npm"))),
            ("PIP_CACHE_DIR".into(), text(cache.join("pip"))),
            ("UV_CACHE_DIR".into(), text(cache.join("uv"))),
        ],
    };
    for dir in [".cargo/registry", ".cargo/git"].map(|d| home.join(d)) {
        if dir.is_dir() {
            scope.writable.push(dir);
        }
    }
    if thread.cwd != thread.project {
        // A branch in its own folder shares what is slow to make again: git's objects, installed packages, built crates.
        scope.readable.push(thread.project.join(".git"));
        for name in ["node_modules", ".venv", "venv", "web/node_modules"] {
            let dir = thread.project.join(name);
            if dir.is_dir() {
                scope.readable.push(dir);
            }
        }
        if thread.project.join("Cargo.toml").is_file() {
            let target = thread.project.join("target");
            scope.env.push(("CARGO_TARGET_DIR".into(), text(target.clone())));
            scope.writable.push(target);
        }
    }
    scope
}

fn gate(thread: &super::Thread, harness: &dyn Harness, attached: Vec<PathBuf>) -> WorktreeGate {
    let mut gate = WorktreeGate::new(&thread.cwd, Vec::new()).with_public_https_fetch();
    if harness.has_native_search() {
        gate = gate.with_native_search();
    }
    match thread.mode {
        Mode::Plan => gate = gate.read_only(),
        Mode::Full => gate = gate.with_full_access(),
        _ if harness.sandboxed_shell() => gate = gate.with_shell(),
        _ => {}
    }
    if let Some(home) = crate::settings::home_dir() {
        for dir in tm_harness::HARNESS_STATE_DIRS {
            gate = gate.with_readable(home.join(dir));
        }
    }
    for dir in attached {
        gate = gate.with_readable(dir);
    }
    gate
}

/// The sandbox's rules, with the person in front of commands when the thread says so.
struct Gate {
    inner: WorktreeGate,
    open: Arc<Open>,
    threads: Arc<Threads>,
    mode: Mode,
}

#[async_trait]
impl PermissionGate for Gate {
    fn decide(&self, request: &PermissionRequest) -> Decision {
        self.inner.decide(request)
    }

    async fn decide_async(&self, request: &PermissionRequest) -> Decision {
        let base = self.inner.decide(request);
        let risky = matches!(request.kind, ToolKind::Execute | ToolKind::Fetch);
        // Without a sandbox a command is refused by the rules, and only a person can allow it.
        let ask = match self.mode {
            // An address on this computer or in the house is refused, and no yes changes that.
            Mode::Ask => risky && !(request.kind == ToolKind::Fetch && base == Decision::Deny),
            Mode::Free => base == Decision::Deny && request.kind == ToolKind::Execute && !self.inner.allows_shell(),
            Mode::Plan | Mode::Full => false,
        };
        if !ask || self.open.trusted.load(Ordering::Acquire) {
            return if ask { Decision::Allow } else { base };
        }
        let Ok(id) = random_hex(6) else { return Decision::Deny };
        let (tx, rx) = oneshot::channel();
        let view = json!({ "id": id, "tool": request.tool, "command": request.command, "url": request.url, "paths": request.paths, "at": rfc3339_now() });
        self.open.asks.lock().unwrap().insert(id, Ask { view, answer: tx });
        self.open.edit(|t| t.state = State::Asking);
        self.threads.tell(&self.open);
        if self.open.frames.receiver_count() == 0 {
            self.open.call_over(&self.open.view(), "needs", request.command.as_deref().or(request.url.as_deref()));
        }
        // It waits as long as the person needs. Stopping the turn drops the question.
        let yes = rx.await.unwrap_or(false);
        if self.open.asks.lock().unwrap().is_empty() {
            crate::phone_notes::feed().clear(self.open.tag());
            self.open.edit(|t| {
                if t.state == State::Asking {
                    t.state = State::Working;
                }
            });
        }
        self.threads.tell(&self.open);
        if yes { Decision::Allow } else { Decision::Deny }
    }
}
