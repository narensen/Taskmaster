//! One turn: save the files, give the message to the agent, write down what it does, save the files again.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use async_trait::async_trait;
use serde_json::{Value, json};
use tm_harness::live::Question;
use tm_harness::{Decision, Harness, HarnessEvent, PermissionGate, PermissionMode, PermissionRequest, RunSummary, Session, ToolKind, WorkerTask, WorktreeGate};
use tokio::sync::mpsc;

use super::share::{Hold, Marks};
use super::{Mode, Open, Resume, Said, State, Threads, find, live, tools};
use crate::time::rfc3339_now;
use crate::{checkpoints, reply};

/// A provider that stays running between turns answers at once, but holds memory.
const REST_AFTER: Duration = Duration::from_secs(8 * 60);
/// How long a turn that was stopped may take to end by itself.
const ENDS_IN: Duration = Duration::from_secs(5);
/// What a new session hears of an old conversation, from the end back.
const RETOLD: usize = 14_000;
/// Arguments of a tool call kept for the screen. A whole new file is longer than anyone reads there.
const ARGS: usize = 12_000;

/// A provider session that is still open, and what it was opened for.
pub struct Kept {
    pub(super) session: Box<dyn Session>,
    pub(super) fits: Fits,
    pub(super) used: Instant,
}

type Fits = (String, Option<String>, Option<String>, Mode);

pub(super) fn fits(thread: &super::Thread) -> Fits {
    (thread.engine.clone(), thread.model.clone(), thread.effort.clone(), thread.mode)
}

/// End the engine when nothing was said for a while.
pub(super) fn rest_later(open: Arc<Open>) {
    tokio::spawn(async move {
        tokio::time::sleep(REST_AFTER + Duration::from_secs(1)).await;
        let mut kept = open.kept.lock().await;
        if kept.as_ref().is_some_and(|k| k.used.elapsed() >= REST_AFTER)
            && let Some(kept) = kept.take()
        {
            open.let_go(kept.session);
        }
    });
}

struct Over {
    result: anyhow::Result<RunSummary>,
    said: String,
}

impl Threads {
    /// Say something in a thread. While a turn is on it waits, or with `now` stops the turn and goes first.
    pub fn say(self: &Arc<Self>, id: &str, said: Said, now: bool) -> anyhow::Result<()> {
        self.put(id, said, now, now)
    }

    pub(super) fn put(self: &Arc<Self>, id: &str, said: Said, first: bool, stop: bool) -> anyhow::Result<()> {
        let open = self.get(id).context("there is no such thread")?;
        let mut gear = open.gear.lock().unwrap();
        open.edit(|t| {
            if first {
                t.queue.insert(0, said);
            } else {
                t.queue.push(said);
            }
            t.done = false;
            t.unread = false;
            t.later = None;
            t.sleeps = None;
            t.changed = rfc3339_now();
        });
        gear.fresh = true;
        if std::mem::replace(&mut gear.busy, true) {
            drop(gear);
            if stop {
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
        let asked = thread.parent.is_some()
            && open.log().entries.iter().rev().find(|e| e["kind"] == "person").is_some_and(|e| e["by"].as_str() == thread.parent.as_deref());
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
                // What helpers reported goes together, with the person's next message after it. Bot messages are not helper reports.
                let reports = t.queue.iter().take_while(|s| s.by.is_some() && !super::bot_tools::is_bot_by(s.by.as_deref())).count();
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
        rest_later(open);
    }

    async fn turn(self: &Arc<Self>, open: &Arc<Open>, said: Vec<Said>) {
        let began = Instant::now();
        // A stop that arrived between two turns must not end this one.
        let _ = futures_util::FutureExt::now_or_never(open.stop.notified());
        open.trusted.store(false, Ordering::Release);
        open.cut.store(false, Ordering::Release);
        open.mark.lock().unwrap().take();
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
                entry["from"] = json!(match by.strip_prefix("bot:") {
                    Some(bot) => self.door.get().and_then(|d| (d.bot_name)(bot)),
                    None => self.get(by).map(|t| t.view().title),
                });
            }
            open.write(entry);
        }
        // A turn another agent asked for is that agent's to read, not the person's.
        let asked = thread.parent.is_some() && said.iter().all(|s| s.by == thread.parent);
        self.tell(open);

        // Before anything can touch the files. Where there is no git there is no way back, and the app says so.
        let before = checkpoints::capture_async(&thread.cwd, &thread.id, thread.turns).await;

        let over = {
            let asking = self.ask_agent(open, &thread, &said);
            tokio::pin!(asking);
            tokio::select! {
                over = &mut asking => Some(over),
                () = open.stop.notified() => {
                    // An engine that ends the turn by itself keeps all it knows. One that does not is ended.
                    if let Some(live) = open.line.get() {
                        open.cut.store(true, Ordering::Release);
                        let _ = tokio::time::timeout(ENDS_IN, async {
                            let mut told = live.interrupt();
                            let mut waits = true;
                            loop {
                                tokio::select! {
                                    done = &mut told, if waits => { if done.is_err() { return } waits = false; }
                                    _ = &mut asking => return,
                                }
                            }
                        }).await;
                    }
                    None
                }
            }
        };
        if open.kept.try_lock().is_ok_and(|k| k.is_none()) {
            open.line.set(None);
        }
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
        let (cwd, turn) = (thread.cwd.clone(), thread.turns);
        let files = match (before, after) {
            (Some(a), Some(b)) => tokio::task::spawn_blocking(move || super::work::files_between(&cwd, &a, &b)).await.unwrap_or_default(),
            _ => Vec::new(),
        };
        let marks = std::mem::take(&mut *open.marks.lock().unwrap());
        let files = open.sort_out(&marks, files);
        let now = open.view();
        let total = tokio::task::spawn_blocking(move || super::work::total(&now)).await.unwrap_or_default();

        let mut end = json!({ "kind": "end", "secs": began.elapsed().as_secs(), "files": files, "turn": turn });
        if let (Some(at), Some(session)) = (open.mark.lock().unwrap().take(), open.view().session) {
            end["mark"] = json!({ "engine": session.engine, "session": session.id, "at": at });
        }
        let mut used = 0;
        let mut last = None;
        let state = match over {
            None => {
                end["text"] = json!("Stopped.");
                State::Stopped
            }
            Some(Over { result: Ok(summary), said }) => {
                used = summary.usage.total();
                last = Some(crate::notify::first_sentence(&crate::redact::redact(&said), 160)).filter(|s| !s.is_empty());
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
            t.last = last.or(t.last.take());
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
        let listening = self.listen(open, rx);
        let running = self.run(open, thread, said, tx);
        let (result, said) = tokio::join!(running, listening);
        Over { result, said }
    }

    async fn run(self: &Arc<Self>, open: &Arc<Open>, thread: &super::Thread, said: &[Said], tx: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        let harness = self.engine(thread)?;
        let mut message = said.iter().map(|s| message(thread, s, s.by.as_deref().and_then(|by| self.get(by)).map(|t| t.view()).as_ref())).collect::<Vec<_>>().join("\n\n");
        // An engine knows its own commands only when nothing stands before them.
        let command = harness.has_live() && live::is_command(&message);
        let session = thread.session.as_ref().filter(|s| s.engine == thread.engine);
        if command {
        } else if session.is_some_and(|s| s.bare) {
            message = framed(thread, message);
            open.edit(|t| if let Some(s) = &mut t.session { s.bare = false });
        } else if let Some(old) = session.filter(|s| s.mode != thread.mode) {
            message = format!("{}{message}", allowed_now(old.mode, thread.mode));
        }
        let fits = fits(thread);
        let gate = self.gate(open, thread, harness.as_ref());

        let mut kept = open.kept.lock().await;
        if let Some(mut warm) = kept.take() {
            if warm.fits == fits {
                warm.session.rebind_gate(Arc::clone(&gate));
                let result = warm.session.follow_up(message.clone(), tx.clone(), crate::settings::NO_LIMIT).await;
                if result.as_ref().is_ok_and(|r| r.ok) || (open.cut.load(Ordering::Acquire) && open.line.get().is_some()) {
                    warm.used = Instant::now();
                    *kept = Some(warm);
                    return result;
                }
                open.let_go(warm.session);
                // It died between two messages, as after a night with the lid closed. Nobody heard this one, so start it again.
                if result.is_ok() || !open.silent(thread.turns) || result.as_ref().err().and_then(reply::limit_from_error).is_some() {
                    return result;
                }
            } else {
                open.let_go(warm.session);
            }
        }

        let (root, find) = (thread.cwd.clone(), said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n"));
        let task = |message| self.task(open, thread, harness.as_ref(), message);
        let me = Arc::clone(self);
        let resume = thread.session.clone().filter(|s| s.engine == thread.engine);
        let first = thread.turns == 1;
        let places = match first && self.hints && !command {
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
            None if command => {
                // The rules would stand before it, so they go with the next message.
                let (began, session) = harness.run_kept(task(String::new()), gate, tx.clone()).await;
                match (began, session) {
                    (Ok(_), Some(mut session)) => {
                        // Its name may come over the channel a moment later, and then keeps this.
                        open.edit(|t| t.session = session.session_id().map(|id| Resume { engine: t.engine.clone(), id: id.into(), mode: t.mode, bare: true }));
                        (session.follow_up(message, tx, crate::settings::NO_LIMIT).await, Some(session))
                    }
                    other => other,
                }
            }
            None => harness.run_kept(task(fresh), gate, tx).await,
        };
        if let Some(session) = session {
            if harness.can_ask() || open.line.get().is_some() {
                *kept = Some(Kept { session, fits, used: Instant::now() });
            } else {
                // Claude Code and Codex start again for each turn, and would delete their record of it when dropped.
                session.detach();
            }
        }
        result
    }

    pub(super) fn gate(self: &Arc<Self>, open: &Arc<Open>, thread: &super::Thread, harness: &dyn Harness) -> Arc<dyn PermissionGate> {
        Arc::new(Gate { inner: gate(thread, harness, self.attached(open)), open: Arc::clone(open), threads: Arc::clone(self), mode: thread.mode, boxed: harness.sandboxed_shell() })
    }

    /// `brief` is empty to open the engine only.
    pub(super) fn task(&self, open: &Open, thread: &super::Thread, harness: &dyn Harness, brief: String) -> WorkerTask {
        // Claude reads the file itself. Codex starts servers outside its sandbox, so it has only those of its own settings.
        let user_mcp_servers = if matches!(thread.engine.as_str(), "claude" | "codex") { Vec::new() } else { super::setup::servers(&thread.cwd) };
        WorkerTask { user_mcp_servers, dictionary: self.access(open), live: harness.has_live().then(|| open.line.clone()), ..task(thread, harness, brief) }
    }


    /// Write down what the agent says and does, and return its words.
    async fn listen(self: &Arc<Self>, open: &Arc<Open>, mut rx: mpsc::Receiver<HarnessEvent>) -> String {
        let mut ear = Ear::default();
        while let Some(event) = rx.recv().await {
            self.take_in(open, &mut ear, None, event);
        }
        for (n, _) in ear.at.into_values() {
            open.close_entry(n);
        }
        ear.said
    }

    /// One event. `under` is the tool call whose subagent it comes from.
    fn take_in(&self, open: &Arc<Open>, ear: &mut Ear, under: Option<&str>, event: HarnessEvent) {
        let who = under.unwrap_or_default();
        let words = match &event {
            HarnessEvent::Text { text } => Some(("text", text)),
            HarnessEvent::Thought { text } => Some(("thought", text)),
            _ => None,
        };
        let put = |mut entry: Value| {
            if let Some(under) = under {
                entry["under"] = json!(under);
            }
            open.write(entry)
        };
        if let Some((kind, mut words)) = words.map(|(kind, words)| (kind, words.as_str())) {
            if kind == "text" && under.is_none() {
                ear.said.push_str(words);
            }
            // What the person said in between stands between, at the end of the line that was being written.
            if let Some((n, _)) = ear.at.get(who)
                && under.is_none()
                && let Some(done) = open.line_ends(*n, words)
            {
                open.append(*n, &words[..done]);
                open.close_entry(*n);
                ear.at.remove(who);
                words = &words[done..];
            }
            match ear.at.get(who) {
                Some((n, same)) if *same == kind => open.append(*n, words),
                was => {
                    if words.trim().is_empty() {
                        return;
                    }
                    if let Some((n, _)) = was {
                        open.close_entry(*n);
                    }
                    let n = put(json!({ "kind": kind, "text": words.trim_start() }));
                    ear.at.insert(who.to_string(), (n, kind));
                }
            }
            return;
        }
        match event {
            HarnessEvent::ToolCall { id, name, input } => {
                open.marks.lock().unwrap().call(&id, &name, &input);
                if let Some((n, _)) = ear.at.remove(who) {
                    open.close_entry(n);
                }
                match open.tool(&id) {
                    // Some engines name a call first and send its arguments after it.
                    Some(n) => open.rewrite(n, |e| e["input"] = clip(input)),
                    None => {
                        put(json!({ "kind": "tool", "id": id, "name": name, "input": clip(input) }));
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
            HarnessEvent::Inside { under, event } => self.take_in(open, ear, Some(&under), *event),
            // The rest is about the conversation as a whole, which a subagent does not speak for.
            _ if under.is_some() => {}
            HarnessEvent::SessionStarted { session_id } => {
                open.edit(|t| {
                    let bare = t.session.as_ref().is_some_and(|s| s.bare && s.id == session_id);
                    t.session = Some(Resume { engine: t.engine.clone(), id: session_id, mode: t.mode, bare });
                });
                // The screen learns here what this engine can do.
                self.tell(open);
            }
            HarnessEvent::ModelSelected { used, .. } => open.used_model(&used),
            // One entry for each turn, written anew: steps of a list × changes to it, a few dozen in a long turn.
            HarnessEvent::Steps(steps) => match ear.steps {
                Some(n) => open.rewrite(n, |e| e["steps"] = json!(steps)),
                None => ear.steps = Some(open.write(json!({ "kind": "steps", "steps": steps }))),
            },
            // Once for each answer of the model, not for each word.
            HarnessEvent::Context(now) => {
                if open.view().context.as_ref() != Some(&now) {
                    open.edit(|t| t.context = Some(now));
                    self.tell(open);
                }
            }
            HarnessEvent::Compacted => {
                open.write(json!({ "kind": "compacted" }));
            }
            HarnessEvent::Mark(at) => *open.mark.lock().unwrap() = Some(at),
            HarnessEvent::RateLimit(report) if !report.is_empty() => {
                if let Some(door) = self.door.get() {
                    (door.limits)(&open.view().engine, &report);
                }
                *open.limits.lock().unwrap() = Some(report);
                self.tell(open);
            }
            _ => {}
        }
    }
}

/// What is being written while the agent talks. A subagent may talk at the same time, so each has its own place.
#[derive(Default)]
struct Ear {
    said: String,
    at: HashMap<String, (usize, &'static str)>,
    steps: Option<usize>,
}

impl Open {
    /// Where in `words` the line that entry `n` is writing ends, when the person has said something since it began.
    fn line_ends(&self, n: usize, words: &str) -> Option<usize> {
        let log = self.log();
        if !log.entries[n + 1..].iter().any(|e| e["mid"] == true && e["kind"] == "person") {
            return None;
        }
        if log.entries[n]["text"].as_str().is_none_or(|t| t.ends_with('\n')) { Some(0) } else { words.find('\n').map(|i| i + 1) }
    }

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
            self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == k && e["under"].is_null()).and_then(|e| e[field].as_str().map(str::to_string))
        };
        let limit = || {
            let log = self.log();
            log.entries.last().and_then(|e| e["limit"]["text"].as_str().map(str::to_string))
        };
        let words = match kind {
            "needs" => wants.unwrap_or("Open the thread to see it.").to_string(),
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
        let at = self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).find(|e| e["kind"] == "person" && e["mid"] != true).and_then(|e| e["n"].as_u64());
        if let Some(n) = at {
            self.rewrite(n as usize, |e| e["used"] = json!(used));
        }
    }

    /// Nothing has come from the agent in this turn yet.
    pub(super) fn silent(&self, turn: usize) -> bool {
        let turn = json!(turn);
        !self.log().entries.iter().rev().take_while(|e| e["turn"] == turn).any(|e| matches!(e["kind"].as_str(), Some("text" | "tool" | "thought")))
    }

    /// The conversation before this turn, for a session that was not there.
    pub(super) fn retold(&self, turn: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        let thread = self.view();
        let mut room = RETOLD;
        for entry in self.log().entries.iter().rev().filter(|e| e["turn"].as_u64().is_some_and(|t| (t as usize) < turn && !thread.was_cut(t as usize)) && e["under"].is_null()) {
            let part = match entry["kind"].as_str() {
                Some("person") => format!(
                    "{}: {}\n",
                    entry["from"].as_str().unwrap_or(
                        if entry["by"] == json!(super::tools::TASKMASTER) || super::bot_tools::is_bot_by(entry["by"].as_str()) {
                            "Taskmaster"
                        } else {
                            "Person"
                        }
                    ),
                    entry["text"].as_str().unwrap_or_default()
                ),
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
        (_, Mode::Plan) => "(From now on only read and plan. Change nothing until told.)\n\n",
        (Mode::Plan, _) => "(You may edit files and run commands now.)\n\n",
        _ => "",
    }
}

/// The message with the rules of a coding thread in front.
fn framed(thread: &super::Thread, message: String) -> String {
    let mut task = WorkerTask { brief: message, read_only: thread.mode == Mode::Plan, ..WorkerTask::default() };
    task.act_as_partner();
    task.framed_brief()
}

pub(super) fn message(thread: &super::Thread, said: &Said, from: Option<&super::Thread>) -> String {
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

/// The sentence in an error that came as JSON.
fn plain(raw: &str) -> String {
    let words = serde_json::from_str::<Value>(raw).ok().and_then(|v| v["message"].as_str().or_else(|| v["error"]["message"].as_str()).map(str::to_string));
    words.map_or_else(|| raw.to_string(), |w| w.trim_start_matches("Internal error:").trim().to_string())
}

fn limit(engine: &str, hit: reply::ProviderLimit) -> Value {
    let now = live::now_unix();
    let when = hit.retry_after_secs.map(|s| now + s).or_else(|| live::reset_time(hit.reset.as_deref()?, now, crate::scheduler::local_clock_now().offset_secs));
    json!({ "engine": engine, "kind": hit.kind, "reset": hit.reset, "after": hit.retry_after_secs, "when": when, "text": plain(&hit.raw) })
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
        // With full access the terminal is the person's own.
        shell: (thread.mode != Mode::Full && harness.sandboxed_shell()).then(|| super::setup::shell(thread)),
        permission_mode: Some(match thread.mode {
            Mode::Full => PermissionMode::FullAccess,
            Mode::Ask => PermissionMode::AutoEdits,
            _ => PermissionMode::Auto,
        }),
        native_search: harness.has_native_search(),
        ..WorkerTask::default()
    };
    if !task.brief.is_empty() {
        task.act_as_partner();
    }
    task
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
    /// Its commands run in the sandbox.
    boxed: bool,
}

#[async_trait]
impl PermissionGate for Gate {
    fn decide(&self, request: &PermissionRequest) -> Decision {
        let base = self.inner.decide(request);
        // A file that came along while the agent was at work.
        if base == Decision::Deny && request.kind == ToolKind::Read && !request.paths.is_empty() {
            let given = self.threads.attached(&self.open);
            if request.paths.iter().all(|p| p.canonicalize().is_ok_and(|p| given.iter().any(|dir| p.starts_with(dir)))) {
                return Decision::Allow;
            }
        }
        base
    }

    async fn decide_async(&self, request: &PermissionRequest) -> Decision {
        self.answer(request).await.0
    }

    async fn answer(&self, request: &PermissionRequest) -> (Decision, Option<String>) {
        let base = self.decide(request);
        let risky = matches!(request.kind, ToolKind::Execute | ToolKind::Fetch);
        // A server of the person's own acts with their accounts, outside of any sandbox and of what a plan holds back.
        let theirs = request.kind == ToolKind::Other && request.tool.starts_with("mcp__");
        if base == Decision::Deny && request.kind == ToolKind::Other && request.tool == "Skill" {
            // It only reads how something is done here. What it then does is asked for by itself.
            return (Decision::Allow, None);
        }
        // The folder is mounted so that nothing can be written, so a command can look at the history and no more.
        if self.mode == Mode::Plan && self.boxed && request.kind == ToolKind::Execute {
            return (Decision::Allow, None);
        }
        // Without a sandbox a command is refused by the rules, and only a person can allow it.
        let ask = match self.mode {
            Mode::Full => false,
            _ if theirs => true,
            // An address on this computer or in the house is refused, and no yes changes that.
            Mode::Ask => risky && !(request.kind == ToolKind::Fetch && base == Decision::Deny),
            Mode::Free => base == Decision::Deny && request.kind == ToolKind::Execute && !self.inner.allows_shell(),
            Mode::Plan => false,
        };
        if !ask {
            return (base, (base == Decision::Deny).then(|| tm_harness::NO_BY_RULE.to_string()));
        }
        if self.open.trusted.load(Ordering::Acquire) || self.threads.allowed(&self.open.view().project, theirs.then_some(request.tool.as_str()).or(request.command.as_deref())) {
            return (Decision::Allow, None);
        }
        let about = format!("May I run this? {}", request.command.as_deref().or(request.url.as_deref()).unwrap_or(&request.tool));
        let view = if theirs {
            // The call and the question about it come by different ways, and the question may be first.
            let mut with = self.open.last_input(&request.tool);
            for _ in 0..20 {
                if with.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
                with = self.open.last_input(&request.tool);
            }
            json!({ "tool": request.tool, "with": with.unwrap_or_else(|| json!({})) })
        } else {
            json!({ "tool": request.tool, "command": request.command, "url": request.url, "paths": request.paths })
        };
        match self.threads.ask(&self.open, view, &about).await {
            Some(answer) if answer.yes => (Decision::Allow, None),
            answer => (Decision::Deny, answer.and_then(|a| a.why).map(|w| w.trim().to_string()).filter(|w| !w.is_empty())),
        }
    }

    async fn question(&self, questions: &[Question]) -> Option<Vec<live::Word>> {
        self.threads.ask_all(&self.open, questions).await
    }
}

#[cfg(test)]
mod says {
    #[test]
    fn a_limit_is_a_sentence_and_not_json() {
        assert_eq!(super::plain(r#"{"code":-32603,"message":"Internal error: Monthly limit reached."}"#), "Monthly limit reached.");
        assert_eq!(super::plain("Limit reached"), "Limit reached");
    }
}
