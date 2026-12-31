//! A scripted agent does what the message says, line by line:
//! `write <file> <text>`, `run <command>`, `say <text>`, `flood <n>`, `hang`, `limit`, `lose`.

use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tm_harness::{Decision, Freed, Harness, HarnessEvent, PermissionGate, PermissionRequest, RunSummary, Session, ToolKind, WorkerTask};
use tokio::sync::mpsc;

use std::sync::atomic::Ordering;

use tm_harness::live::{Offers, Question, Step, StepState};

use super::*;
use crate::git;

impl Open {
    fn answer(&self, id: &str, yes: bool, all: bool) -> bool {
        let Some(ask) = self.asks.lock().unwrap().remove(id) else { return false };
        self.trusted.store(yes && all, std::sync::atomic::Ordering::Release);
        ask.answer.send(Answer { yes, all, ..Default::default() }).is_ok()
    }
}

#[derive(Clone, Default)]
struct Script {
    heard: Arc<Mutex<Vec<String>>>,
    sessions: Arc<AtomicUsize>,
    /// Sessions the provider has forgotten.
    lost: Arc<AtomicBool>,
    /// Has a live line, and what came over it.
    live: Arc<AtomicBool>,
    line: Arc<Wire>,
}

/// The live line of the scripted engine.
#[derive(Default)]
struct Wire {
    /// What was said in the middle of a turn, while one listens.
    mid: Mutex<Option<mpsc::UnboundedSender<String>>>,
    halt: tokio::sync::Notify,
    did: Mutex<Vec<String>>,
}

#[async_trait]
impl tm_harness::live::Live for Wire {
    fn offers(&self) -> Offers {
        Offers { steer: true, questions: true, approvals: true, compact: true, fork: true }
    }
    async fn steer(&self, text: String) -> anyhow::Result<()> {
        self.mid.lock().unwrap().as_ref().context("no turn")?.send(text)?;
        Ok(())
    }
    async fn interrupt(&self) -> anyhow::Result<()> {
        self.halt.notify_one();
        Ok(())
    }
    async fn compact(&self) -> anyhow::Result<()> {
        self.did.lock().unwrap().push("compact".into());
        Ok(())
    }
    async fn context(&self) -> anyhow::Result<ContextUse> {
        Ok(ContextUse { used: 10, window: Some(100) })
    }
    async fn commands(&self) -> anyhow::Result<Vec<tm_harness::live::Command>> {
        self.did.lock().unwrap().push("commands".into());
        Ok(vec![tm_harness::live::Command { name: "review".into(), ..Default::default() }])
    }
    async fn models(&self) -> anyhow::Result<Vec<tm_harness::live::Model>> {
        Ok(Vec::new())
    }
    async fn fork(&self, mark: &str) -> anyhow::Result<String> {
        self.did.lock().unwrap().push(format!("fork {mark}"));
        Ok(format!("fork-of-{mark}"))
    }
    async fn limits(&self) -> anyhow::Result<Value> {
        Ok(Value::Null)
    }
}

impl Script {
    async fn act(&self, brief: &str, cwd: &Path, gate: &Arc<dyn PermissionGate>, tx: &mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        if !self.live.load(Ordering::SeqCst) {
            return self.steps(brief, cwd, gate, tx).await;
        }
        if brief.is_empty() {
            return Ok(RunSummary { ok: true, ..Default::default() });
        }
        let _ = futures_util::FutureExt::now_or_never(self.line.halt.notified());
        let done = tokio::select! {
            done = self.steps(brief, cwd, gate, tx) => done?,
            () = self.line.halt.notified() => return Ok(RunSummary { ok: false, ..Default::default() }),
        };
        tx.send(HarnessEvent::Mark(format!("m{}", self.heard.lock().unwrap().len()))).await?;
        Ok(done)
    }

    async fn steps(&self, brief: &str, cwd: &Path, gate: &Arc<dyn PermissionGate>, tx: &mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        self.heard.lock().unwrap().push(brief.to_string());
        for (i, line) in brief.lines().enumerate() {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let id = format!("c{i}");
            match word {
                "write" => {
                    let (file, text) = rest.split_once(' ').unwrap();
                    tx.send(HarnessEvent::ToolCall { id: id.clone(), name: "edit_file".into(), input: json!({ "path": file }) }).await?;
                    std::fs::write(cwd.join(file), text)?;
                    tx.send(HarnessEvent::ToolResult { id, text: "ok".into(), diff: None }).await?;
                }
                "run" => {
                    tx.send(HarnessEvent::ToolCall { id: id.clone(), name: "shell".into(), input: json!({ "command": rest }) }).await?;
                    let ask = PermissionRequest { tool: "shell".into(), kind: ToolKind::Execute, paths: vec![], command: Some(rest.into()), url: None };
                    let yes = gate.decide_async(&ask).await == Decision::Allow;
                    tx.send(HarnessEvent::PermissionDecided { tool: "shell".into(), allowed: yes }).await?;
                    if yes {
                        tx.send(HarnessEvent::ToolResult { id, text: format!("ran {rest}"), diff: None }).await?;
                    }
                }
                "theirs" => {
                    tx.send(HarnessEvent::ToolCall { id: id.clone(), name: rest.into(), input: json!({ "title": "Broken" }) }).await?;
                    let ask = PermissionRequest { tool: rest.into(), kind: ToolKind::Other, paths: vec![], command: None, url: None };
                    tx.send(HarnessEvent::Text { text: format!("{:?}\n", gate.decide_async(&ask).await) }).await?;
                }
                "say" => tx.send(HarnessEvent::Text { text: rest.into() }).await?,
                "flood" => {
                    for n in 0..rest.parse::<usize>().unwrap() {
                        tx.send(HarnessEvent::Text { text: format!("w{n} ") }).await?;
                    }
                }
                // Somebody else's hand, not the agent's.
                "person" => {
                    let (file, text) = rest.split_once(' ').unwrap();
                    std::fs::write(cwd.join(file), text)?;
                }
                "wait" => while !cwd.join(rest).exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                },
                "listen" => {
                    let (say, mut hear) = mpsc::unbounded_channel();
                    *self.line.mid.lock().unwrap() = Some(say);
                    let word = hear.recv().await.unwrap();
                    self.line.mid.lock().unwrap().take();
                    tx.send(HarnessEvent::Text { text: format!("heard {word}\n") }).await?;
                }
                "ask" => {
                    let question = |id: &str, secret| Question { id: id.into(), text: rest.into(), secret, ..Default::default() };
                    let said = gate.question(&[question("q", false), question("s", true)]).await;
                    tx.send(HarnessEvent::Text { text: format!("{:?}", said.map(|all| all.into_iter().map(|s| s.words.join("+")).collect::<Vec<_>>())) }).await?;
                }
                "choice" => {
                    let q = Question {
                        id: "c".into(),
                        text: rest.into(),
                        choices: vec![
                            tm_harness::live::Choice { label: "Red".into(), about: "Warm".into() },
                            tm_harness::live::Choice { label: "Blue".into(), about: "Cool".into() },
                        ],
                        ..Default::default()
                    };
                    let said = gate.question(&[q]).await;
                    tx.send(HarnessEvent::Text { text: format!("{:?}", said.map(|all| all.into_iter().map(|s| s.words.join("+")).collect::<Vec<_>>())) }).await?;
                }
                "why" => {
                    let ask = PermissionRequest { tool: "shell".into(), kind: ToolKind::Execute, paths: vec![], command: Some(rest.into()), url: None };
                    let (yes, why) = gate.answer(&ask).await;
                    tx.send(HarnessEvent::Text { text: format!("{yes:?} {why:?}\n") }).await?;
                }
                "read" => {
                    let ask = PermissionRequest { tool: "read".into(), kind: ToolKind::Read, paths: vec![rest.into()], command: None, url: None };
                    tx.send(HarnessEvent::Text { text: format!("{:?}\n", gate.decide(&ask)) }).await?;
                }
                "list" => {
                    let steps = |done| vec![Step { text: rest.into(), state: if done { StepState::Done } else { StepState::Doing } }];
                    tx.send(HarnessEvent::Steps(steps(false))).await?;
                    tx.send(HarnessEvent::Steps(steps(true))).await?;
                    tx.send(HarnessEvent::Context(ContextUse { used: 40, window: Some(100) })).await?;
                }
                "inside" => {
                    tx.send(HarnessEvent::ToolCall { id: "sub".into(), name: "Task".into(), input: json!({}) }).await?;
                    for event in [HarnessEvent::Text { text: "a sub".into() }, HarnessEvent::ToolCall { id: "sub1".into(), name: "Read".into(), input: json!({}) }, HarnessEvent::Steps(vec![])] {
                        tx.send(HarnessEvent::Inside { under: "sub".into(), event: Box::new(event) }).await?;
                        tx.send(HarnessEvent::Text { text: "main ".into() }).await?;
                    }
                }
                "hang" => std::future::pending::<()>().await,
                "limit" => anyhow::bail!("You've hit your usage limit. Your limit resets at 5pm."),
                _ => {}
            }
        }
        Ok(RunSummary { ok: true, ..Default::default() })
    }
}

struct Warm(Script, String, PathBuf, Arc<dyn PermissionGate>);

#[async_trait]
impl Session for Warm {
    async fn follow_up(&mut self, text: String, tx: mpsc::Sender<HarnessEvent>, _: Duration) -> anyhow::Result<RunSummary> {
        self.0.act(&text, &self.2, &self.3, &tx).await
    }
    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        self.3 = gate;
    }
    fn session_id(&self) -> Option<&str> {
        Some(&self.1)
    }
    async fn close(self: Box<Self>) -> Freed {
        Freed::default()
    }
}

#[async_trait]
impl Harness for Script {
    fn id(&self) -> &'static str {
        "script"
    }
    fn sandboxed_shell(&self) -> bool {
        true
    }
    fn has_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }
    async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, tx: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        self.run_kept(task, gate, tx).await.0
    }
    async fn run_kept(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, tx: mpsc::Sender<HarnessEvent>) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        let id = format!("s{}", self.sessions.fetch_add(1, Ordering::SeqCst));
        if let Some(line) = &task.live {
            line.set(Some(self.line.clone()));
        }
        let _ = tx.send(HarnessEvent::SessionStarted { session_id: id.clone() }).await;
        let brief = if task.live.is_some() && task.brief.is_empty() { String::new() } else { task.framed_brief() };
        let result = self.act(&brief, &task.cwd, &gate, &tx).await;
        let kept = result.is_ok().then(|| Box::new(Warm(self.clone(), id, task.cwd, gate)) as Box<dyn Session>);
        (result, kept)
    }
    async fn resume_kept(&self, id: &str, prompt: String, task: WorkerTask, gate: Arc<dyn PermissionGate>, tx: mpsc::Sender<HarnessEvent>) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        if self.lost.load(Ordering::SeqCst) {
            return (Err(anyhow::anyhow!("no conversation found with session id {id}")), None);
        }
        if let Some(line) = &task.live {
            line.set(Some(self.line.clone()));
        }
        let prompt = if task.live.is_some() && prompt.is_empty() { prompt } else { format!("[resumed {id}] {prompt}") };
        let result = self.act(&prompt, &task.cwd, &gate, &tx).await;
        let kept = result.is_ok().then(|| Box::new(Warm(self.clone(), id.into(), task.cwd, gate)) as Box<dyn Session>);
        (result, kept)
    }
}

pub(super) struct Desk {
    pub(super) dir: PathBuf,
    pub(super) threads: Arc<Threads>,
    script: Script,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn threads_of(dir: &Path, script: &Script) -> Arc<Threads> {
    let script = script.clone();
    Threads::at(dir.join("code"), Arc::new(move |name| if name == "nobody" { anyhow::bail!("unknown") } else { Ok(Arc::new(script.clone()) as Arc<dyn Harness>) }))
}

pub(super) fn desk() -> Desk {
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("tm-code-{}", random_hex(6).unwrap()));
    let project = dir.join("shop");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    std::fs::write(project.join("src/basket.rs"), "/// Adds up the prices.\npub fn total_price(items: &[u32]) -> u32 {\n    items.iter().sum()\n}\n").unwrap();
    std::fs::write(project.join("src/mail.rs"), "pub fn send_receipt(to: &str) {}\n").unwrap();
    for args in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "T"], &["config", "user.email", "t@example.invalid"], &["add", "-A"], &["commit", "-qm", "first"]] {
        git::git(&project, args).unwrap();
    }
    let script = Script::default();
    Desk { threads: threads_of(&dir, &script), dir, script }
}

impl Desk {
    fn about(&self, text: &str) -> New {
        New { project: self.dir.join("shop"), text: text.into(), engine: "script".into(), ..Default::default() }
    }

    async fn start(&self, new: New) -> Arc<Open> {
        let text = new.text.clone();
        let open = self.threads.make(new).unwrap();
        self.say(&open, &text, false);
        open
    }

    fn say(&self, open: &Open, text: &str, now: bool) {
        self.threads.say(&open.view().id, Said { text: text.into(), ..Default::default() }, now).unwrap();
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join("shop").join(name)).unwrap_or_default()
    }
}

pub(super) async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let began = Instant::now();
    while !f() {
        assert!(began.elapsed() < Duration::from_secs(20), "waited for: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

pub(super) async fn rest(open: &Open) {
    until("the thread to rest", || !open.gear.lock().unwrap().busy).await;
}

fn kinds(open: &Open) -> Vec<String> {
    open.log().entries.iter().map(|e| e["kind"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn a_thread_answers_shows_its_change_and_goes_on_in_the_same_session() {
    let desk = desk();
    let open = desk.start(desk.about("say Hello\nwrite a.txt two")).await;
    rest(&open).await;
    let thread = open.view();
    assert_eq!((thread.state, thread.turns, thread.added, thread.removed), (State::Idle, 1, 1, 1));
    assert_eq!(kinds(&open), ["person", "text", "tool", "end"]);
    let diff = diff(&thread, Some(1), None);
    assert!(diff.patch.contains("-one") && diff.patch.contains("+two"), "{}", diff.patch);
    assert_eq!(diff.files.len(), 1);

    desk.say(&open, "write b.txt new", false);
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().clone();
    assert!(heard[0].contains("together with a person"), "the rules come first: {}", heard[0]);
    assert_eq!(heard[1], "write b.txt new", "the second message goes as it is to the session that is still open");
    assert_eq!(super::diff(&open.view(), Some(2), None).files[0].path, "b.txt");
    assert_eq!(super::diff(&open.view(), None, None).files.len(), 2, "the whole thread");

    // After a restart the thread is there, and carries on in the provider's session.
    let again = threads_of(&desk.dir, &desk.script);
    let open = again.get(&thread.id).unwrap();
    assert_eq!(kinds(&open), ["person", "text", "tool", "end", "person", "tool", "end"]);
    again.say(&thread.id, Said { text: "say back".into(), ..Default::default() }, false).unwrap();
    rest(&open).await;
    assert_eq!(desk.script.heard.lock().unwrap().last().unwrap(), "[resumed s0] say back");
}

#[tokio::test]
async fn a_lost_session_and_a_new_engine_hear_the_conversation_again() {
    let desk = desk();
    let open = desk.start(desk.about("say The basket is wrong")).await;
    rest(&open).await;
    open.kept.lock().await.take();
    desk.script.lost.store(true, Ordering::SeqCst);
    desk.say(&open, "say and now?", false);
    rest(&open).await;
    let last = desk.script.heard.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("You: The basket is wrong") && last.ends_with("say and now?"), "{last}");
    assert_eq!(open.view().state, State::Idle);

    let id = open.view().id;
    desk.threads.change(&id, Change { engine: Some("other".into()), ..Default::default() }).unwrap();
    desk.say(&open, "say hello other", false);
    rest(&open).await;
    let last = desk.script.heard.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("Person: say and now?") && last.contains("together with a person"), "{last}");
    assert!(desk.threads.change(&id, Change { engine: Some("nobody".into()), ..Default::default() }).is_err());
}

#[tokio::test]
async fn stop_ends_the_turn_keeps_the_queue_and_send_now_goes_first() {
    let desk = desk();
    let open = desk.start(desk.about("write a.txt half\nhang")).await;
    until("the edit", || desk.file("a.txt") == "half").await;
    desk.say(&open, "say later", false);
    assert_eq!(open.view().queue.len(), 1);
    desk.threads.stop(&open.view().id).unwrap();
    rest(&open).await;
    let thread = open.view();
    assert_eq!((thread.state, thread.queue.len()), (State::Stopped, 1), "what waits does not start by itself after Stop");
    assert_eq!(super::diff(&thread, Some(1), None).files.len(), 1, "a stopped turn also shows its change");

    desk.say(&open, "hang", true);
    until("the turn", || open.view().state == State::Working && open.view().turns == 2).await;
    desk.say(&open, "say first", true);
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().clone();
    let said: Vec<&str> = heard.iter().filter_map(|h| h.lines().last()).map(|l| l.trim_start_matches("[resumed s0] ")).collect();
    assert_eq!(said[said.len() - 3..], ["hang", "say first", "say later"], "{said:?}");
    assert_eq!(open.view().state, State::Idle);

    // Stop with nothing going on changes nothing and does not swallow the next message.
    desk.threads.stop(&open.view().id).unwrap();
    desk.say(&open, "say still here", false);
    rest(&open).await;
    assert_eq!(open.view().state, State::Idle);
}

#[tokio::test]
async fn a_command_waits_for_a_yes_and_yes_to_all_covers_the_turn_only() {
    let desk = desk();
    let open = desk.start(New { mode: Mode::Ask, ..desk.about("run rm x\nrun ls\nrun pwd") }).await;
    let ask = || open.shown()["asks"].as_array().unwrap().first().cloned();
    until("a question", || ask().is_some()).await;
    assert_eq!(open.view().state, State::Asking);
    assert_eq!(ask().unwrap()["command"], "rm x");
    assert!(open.answer(ask().unwrap()["id"].as_str().unwrap(), false, false));
    until("the next question", || ask().is_some_and(|a| a["command"] == "ls")).await;
    assert!(open.answer(ask().unwrap()["id"].as_str().unwrap(), true, true));
    rest(&open).await;
    let tools: Vec<Value> = open.log().entries.iter().filter(|e| e["kind"] == "tool").cloned().collect();
    assert_eq!(tools.iter().map(|t| t["ok"].as_bool().unwrap()).collect::<Vec<_>>(), [false, true, true]);
    assert_eq!(tools[0]["refused"], true);
    assert!(!open.answer("gone", true, false));

    desk.say(&open, "run date", false);
    until("it asks again in the next turn", || ask().is_some()).await;
    desk.threads.stop(&open.view().id).unwrap();
    rest(&open).await;
    assert!(ask().is_none(), "a stopped turn leaves no question behind");
}

#[tokio::test]
async fn going_back_leaves_alone_what_the_person_changed_since() {
    let desk = desk();
    let open = desk.start(desk.about("write a.txt two\nwrite b.txt mine")).await;
    rest(&open).await;
    desk.say(&open, "write c.txt three\nwrite a.txt three", false);
    rest(&open).await;
    std::fs::write(desk.dir.join("shop/b.txt"), "the person's").unwrap();
    std::fs::write(desk.dir.join("shop/notes.txt"), "own notes").unwrap();
    let id = open.view().id;
    let kept = desk.threads.restore(&id, 1, false).unwrap();
    assert_eq!(kept, ["b.txt"]);
    assert_eq!((desk.file("a.txt").as_str(), desk.file("b.txt").as_str(), desk.file("c.txt").as_str(), desk.file("notes.txt").as_str()), ("one\n", "the person's", "", "own notes"));
    assert!(desk.threads.restore(&id, 1, true).unwrap().is_empty());
    assert_eq!((desk.file("a.txt").as_str(), desk.file("c.txt").as_str()), ("three", "three"), "and forward again");
    assert!(desk.threads.restore(&id, 9, false).is_err());
}

#[tokio::test]
async fn a_branch_of_its_own_goes_home_only_when_it_is_clean() {
    let desk = desk();
    std::fs::write(desk.dir.join("shop/a.txt"), "not committed").unwrap();
    let open = desk.start(New { own_branch: true, ..desk.about("write b.txt new\nwrite a.txt two") }).await;
    rest(&open).await;
    let thread = open.view();
    assert_eq!(desk.file("b.txt"), "", "the project itself is untouched");
    assert_eq!(desk.file("a.txt"), "not committed");
    assert_eq!(thread.base.as_deref(), Some("main"));
    assert!(merge(&thread).unwrap_err().to_string().contains("commit"));
    assert!(desk.threads.delete(&thread.id, false).is_err(), "unsaved work is not thrown away by accident");
    commit(&thread, &Commit::default()).unwrap();
    assert_eq!(status(&thread)["ahead"], 1);
    assert!(merge(&thread).is_err(), "the person's own change to a.txt is in the way");
    assert_eq!(desk.file("a.txt"), "not committed");
    std::fs::write(desk.dir.join("shop/a.txt"), "one\n").unwrap();
    merge(&thread).unwrap();
    assert_eq!((desk.file("a.txt").as_str(), desk.file("b.txt").as_str()), ("two", "new"));
    desk.threads.delete(&thread.id, false).unwrap();
    assert!(!thread.cwd.exists() && !git::branch_exists(&thread.project, thread.branch.as_deref().unwrap()));
}

#[tokio::test]
async fn a_commit_takes_only_what_the_thread_changed_and_conflicts_are_for_the_agent() {
    let desk = desk();
    let open = desk.start(desk.about("write b.txt agent")).await;
    rest(&open).await;
    std::fs::write(desk.dir.join("shop/own.txt"), "mine").unwrap();
    git::git(&desk.dir.join("shop"), &["add", "own.txt"]).unwrap();
    commit(&open.view(), &Commit { message: "Add b".into(), ..Default::default() }).unwrap();
    assert_eq!(git::git(&desk.dir.join("shop"), &["show", "--name-only", "--format=%s", "HEAD"]).unwrap().split_whitespace().collect::<Vec<_>>(), ["Add", "b", "b.txt"]);
    assert_eq!(git::git(&desk.dir.join("shop"), &["diff", "--cached", "--name-only"]).unwrap().trim(), "own.txt", "still staged for the person");

    let own = desk.start(New { own_branch: true, ..desk.about("write a.txt theirs") }).await;
    rest(&own).await;
    commit(&own.view(), &Commit::default()).unwrap();
    std::fs::write(desk.dir.join("shop/a.txt"), "ours\n").unwrap();
    git::git(&desk.dir.join("shop"), &["commit", "-qam", "ours"]).unwrap();
    assert!(!desk.threads.take_base(&own.view().id).unwrap(), "a conflict is said, not hidden");
    desk.say(&own, "write a.txt both", false);
    rest(&own).await;
    commit(&own.view(), &Commit { message: "Bring in main".into(), ..Default::default() }).unwrap();
    merge(&own.view()).unwrap();
    assert_eq!(desk.file("a.txt"), "both");
}

#[tokio::test]
async fn a_limit_is_said_with_its_reset_and_the_next_message_still_works() {
    let desk = desk();
    let open = desk.start(desk.about("say working on it\nlimit")).await;
    rest(&open).await;
    assert_eq!(open.view().state, State::Failed);
    let end = open.log().entries.last().unwrap().clone();
    assert!(end["limit"]["reset"].as_str().unwrap().contains("5pm"), "{end}");
    desk.say(&open, "say again", false);
    rest(&open).await;
    assert_eq!(open.view().state, State::Idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_threads_and_a_flood_of_words_arrive_whole() {
    let desk = desk();
    let mut all = Vec::new();
    for n in 0..12 {
        all.push(desk.threads.make(New { own_branch: n % 2 == 0, ..desk.about(&format!("say thread {n}")) }).unwrap());
    }
    let began = Instant::now();
    let mut screens = Vec::new();
    for open in &all {
        let (_, mut rx) = open.watch();
        let viewer = Arc::clone(open);
        // A screen that puts the text together from what it is sent, and starts over when it falls behind.
        screens.push(tokio::spawn(async move {
            let mut text = String::new();
            let mut resynced = 0;
            loop {
                let frame = match rx.recv().await {
                    Ok(frame) => frame.to_string(),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (page, again) = viewer.watch();
                        rx = again;
                        resynced += 1;
                        page
                    }
                    Err(_) => return (text, resynced),
                };
                let frame: Value = serde_json::from_str(&frame).unwrap();
                if let Some(all) = frame["all"].as_array() {
                    text = all.iter().filter(|e| e["kind"] == "text").filter_map(|e| e["text"].as_str()).collect();
                    if all.last().is_some_and(|e| e["kind"] == "end") {
                        return (text, resynced);
                    }
                } else if frame["set"]["kind"] == "text" {
                    text = frame["set"]["text"].as_str().unwrap().into();
                } else if frame["add"].is_u64() {
                    text.push_str(frame["text"].as_str().unwrap());
                } else if frame["set"]["kind"] == "end" {
                    return (text, resynced);
                }
            }
        }));
    }
    for open in &all {
        desk.say(open, "flood 20000", false);
    }
    let whole: String = (0..20_000).map(|n| format!("w{n} ")).collect();
    let mut resynced = 0;
    for screen in screens {
        let (text, times) = tokio::time::timeout(Duration::from_secs(60), screen).await.unwrap().unwrap();
        assert!(text == whole, "a word was lost: {} of {} letters", text.len(), whole.len());
        resynced += times;
    }
    println!("240,000 words to 12 screens in {:?}, {resynced} screens caught up", began.elapsed());
    for open in &all {
        rest(open).await;
        assert_eq!(read_log(&open.dir.join("log.jsonl")).0.iter().find(|e| e["kind"] == "text").unwrap()["text"].as_str().unwrap().len(), whole.len());
    }
}

#[test]
fn the_right_file_is_found_and_a_changed_one_is_read_again() {
    let desk = desk();
    let shop = desk.dir.join("shop");
    let finder = find::Finder::default();
    let found = finder.locate(&shop, "The sum of prices in the basket is wrong, look at total_price", 3);
    assert_eq!((found[0].path.as_str(), found[0].names[0].0.as_str()), ("src/basket.rs", "total_price"), "{found:?}");
    assert_eq!(finder.mention(&shop, "send_rec", 5)[0].names[0], ("send_receipt".into(), 1));
    assert_eq!(finder.mention(&shop, "a.t", 5)[0].path, "a.txt");
    std::fs::write(shop.join("src/mail.rs"), "pub fn refund_customer() {}\n").unwrap();
    std::fs::remove_file(shop.join("src/basket.rs")).unwrap();
    assert_eq!(finder.locate(&shop, "refund_customer", 3)[0].path, "src/mail.rs");
    finder.look_again(&shop);
    assert!(finder.mention(&shop, "total_price", 5).is_empty());
    assert!(!shop.join(".flow").exists(), "nothing is written into the project");
    assert_eq!(find::terms("Why does the parser fail when total_price is called by Basket::sum in src/a.rs?").split(' ').take(3).collect::<Vec<_>>(), ["total_price", "Basket::sum", "src/a.rs"]);
}

#[tokio::test]
async fn a_thread_nobody_looks_at_calls_the_person_over() {
    let desk = desk();
    let feed = crate::phone_notes::feed();
    let (from, _) = feed.after(0, Duration::ZERO).await;
    let notes = |id: String| async move {
        let mut all = feed.after(from, Duration::ZERO).await.1;
        all.retain(|n| n.tag == format!("code-{id}"));
        all
    };

    let open = desk.start(New { mode: Mode::Ask, ..desk.about("run make") }).await;
    until("a question", || !open.shown()["asks"].as_array().unwrap().is_empty()).await;
    let id = open.view().id;
    let asked = notes(id.clone()).await;
    assert_eq!((asked.len(), asked[0].kind.as_str()), (1, "needs"));
    assert!(asked[0].body.contains("make"), "{}", asked[0].body);
    let ask = open.shown()["asks"][0]["id"].as_str().unwrap().to_string();
    open.answer(&ask, true, false);
    rest(&open).await;
    let kinds: Vec<String> = notes(id.clone()).await.into_iter().map(|n| n.kind).collect();
    assert_eq!(kinds, ["needs", "clear", "done"], "an answered question leaves the phone");

    // Someone has it on the screen, so nothing rings.
    let watching = open.frames.subscribe();
    desk.say(&open, "run date", false);
    until("a question", || !open.shown()["asks"].as_array().unwrap().is_empty()).await;
    let ask = open.shown()["asks"][0]["id"].as_str().unwrap().to_string();
    open.answer(&ask, true, false);
    rest(&open).await;
    assert_eq!(notes(id).await.len(), 3);
    drop(watching);
}

#[tokio::test]
async fn two_threads_in_one_folder_go_one_after_the_other() {
    let desk = desk();
    let first = desk.start(desk.about("write one.txt 1\nwait go")).await;
    until("the first to work", || desk.file("one.txt") == "1").await;
    let second = desk.start(desk.about("write two.txt 2")).await;
    until("the second to say what it waits for", || second.shown()["behind"].is_string()).await;
    assert_eq!(second.view().queue.len(), 1, "it can still be taken back");
    assert!(desk.file("two.txt").is_empty());
    let busy = desk.threads.restore(&second.view().id, 1, false).unwrap_err().to_string();
    assert!(busy.contains("is working in this folder"), "{busy}");

    // Reading goes on beside it.
    let reader = desk.start(New { mode: Mode::Plan, ..desk.about("say hello") }).await;
    rest(&reader).await;
    assert_eq!(reader.view().state, State::Idle);

    // Stop takes it out of the line and keeps the message.
    desk.threads.stop(&second.view().id).unwrap();
    rest(&second).await;
    assert_eq!((second.view().state, second.view().queue.len()), (State::Stopped, 1));
    assert!(second.shown()["behind"].is_null());
    desk.say(&second, "write three.txt 3", false);

    std::fs::write(desk.dir.join("shop/go"), "").unwrap();
    rest(&first).await;
    rest(&second).await;
    assert_eq!((desk.file("two.txt"), desk.file("three.txt")), ("2".into(), "3".into()));
    let files = |open: &Open| -> Vec<String> { open.log().entries.iter().filter(|e| e["kind"] == "end").flat_map(|e| e["files"].as_array().unwrap().clone()).filter(|f| f["theirs"].is_null()).map(|f| f["path"].as_str().unwrap().to_string()).collect() };
    assert_eq!(files(&first), ["one.txt"]);
    assert_eq!(files(&second), ["two.txt", "three.txt"]);
}

#[tokio::test]
async fn what_the_person_changes_while_the_agent_works_is_not_the_agents() {
    let desk = desk();
    let open = desk.start(desk.about("write mine.txt agent\nperson notes.txt person\nperson a.txt person")).await;
    rest(&open).await;
    let mut theirs = open.view().theirs;
    theirs.sort();
    assert_eq!(theirs, ["a.txt", "notes.txt"]);
    assert_eq!(work::diff(&open.view(), None, None).files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["mine.txt"]);
    assert_eq!((open.view().added, open.view().removed), (1, 0));
    // Once the agent edits it too, it is part of the work.
    desk.say(&open, "write a.txt agent", false);
    rest(&open).await;
    assert_eq!(open.view().theirs, ["notes.txt"]);
    // And stays part of it, whoever changes it last.
    desk.say(&open, "person mine.txt person", false);
    rest(&open).await;
    assert_eq!(open.view().theirs, ["notes.txt"]);
    // Going back leaves alone what is only theirs.
    assert_eq!(work::restore(&open.view(), 1).unwrap(), ["notes.txt"]);
    assert_eq!((desk.file("notes.txt"), desk.file("mine.txt")), ("person".into(), String::new()));
}

#[tokio::test]
async fn a_helper_of_a_project_inside_a_repository_brings_its_changes_to_the_right_folder() {
    let desk = desk();
    let sub = desk.dir.join("shop/src");
    let open = desk.start(New { project: sub.clone(), ..desk.about("write draft.txt mine\nsay Begun") }).await;
    rest(&open).await;
    let one = helper(&desk, &open, json!({ "place": "own_branch", "task": "write fresh.txt new\nsay Done" })).await;
    let it = one.view();
    assert!(it.cwd.ends_with("src") && it.cwd.join("draft.txt").exists(), "{}", it.cwd.display());
    until("the report", || open.view().turns == 2).await;
    rest(&open).await;
    let (text, bad) = tool(&desk, &open, "helper_take", json!({ "id": it.id })).await;
    assert!(!bad && text.contains("fresh.txt (+1 −0)"), "{text}");
    assert_eq!(std::fs::read_to_string(sub.join("fresh.txt")).unwrap(), "new");
    assert!(!desk.dir.join("shop/fresh.txt").exists());
}

#[tokio::test]
async fn a_turn_cut_off_by_a_crash_can_be_seen_and_taken_back() {
    let desk = desk();
    let open = desk.start(desk.about("write a.txt half done\nrun make\nhang")).await;
    let id = open.view().id;
    until("the change", || desk.file("a.txt") == "half done" && open.log().entries.iter().any(|e| e["name"] == "shell")).await;
    open.write(json!({ "kind": "tool", "id": "last", "name": "shell", "input": { "command": "sleep 99" } }));
    // A new service on the same folder, while the old one never said goodbye.
    let again = threads_of(&desk.dir, &desk.script);
    let open = again.get(&id).unwrap();
    rest(&open).await;
    assert_eq!(open.view().state, State::Stopped);
    let log = open.log().entries.clone();
    assert_eq!(log.last().unwrap()["files"][0]["path"], "a.txt");
    assert!(log.iter().filter(|e| e["kind"] == "tool").all(|e| e["ok"].is_boolean()), "no step runs for ever");
    assert_eq!(again.restore(&id, 1, false).unwrap(), Vec::<String>::new());
    assert_eq!(desk.file("a.txt"), "one\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_as_a_turn_ends_is_never_left_behind() {
    let desk = desk();
    let open = desk.start(New { mode: Mode::Plan, ..desk.about("say 0") }).await;
    for n in 1..40 {
        let end = if n % 3 == 0 { "limit" } else { "say x" };
        desk.say(&open, end, false);
        tokio::time::sleep(Duration::from_micros(150 * (n % 9))).await;
        if n % 4 == 0 {
            let _ = desk.threads.stop(&open.view().id);
        }
        // The person sees the end of a turn and writes at once.
        until("an end", || !matches!(open.view().state, State::Working | State::Asking)).await;
        desk.say(&open, &format!("say last {n}"), false);
        rest(&open).await;
        let view = open.view();
        assert!(view.queue.is_empty() || view.state == State::Failed, "{n}: {:?} {:?}", view.state, view.queue);
        if view.state == State::Failed {
            desk.say(&open, "say on", false);
            rest(&open).await;
        }
    }
}

#[tokio::test]
async fn a_thread_reads_only_the_files_given_to_it() {
    let desk = desk();
    let mine = desk.threads.attach("mine.txt", b"x").unwrap();
    // A picture can be looked at again. Nothing else on the computer can, by whatever name.
    let shot = desk.threads.attach("shot.png", b"png").unwrap();
    assert_eq!(desk.threads.picture(&shot).unwrap(), ("image/png", b"png".to_vec()));
    assert!(desk.threads.picture(&mine).is_err());
    let outside = desk.threads.root.join("own.png");
    std::fs::write(&outside, b"x").unwrap();
    assert!(desk.threads.picture(&outside).is_err());
    assert!(desk.threads.picture(&shot.parent().unwrap().join("../../own.png")).is_err());
    let other = desk.threads.attach("other.txt", b"x").unwrap();
    let open = desk.threads.make(desk.about("say hello")).unwrap();
    desk.threads.say(&open.view().id, Said { text: "say hello".into(), files: vec![mine.display().to_string(), "/etc/passwd".into(), format!("{}/../../thread.json", other.display())], ..Default::default() }, false).unwrap();
    rest(&open).await;
    assert_eq!(desk.threads.attached(&open), [mine.parent().unwrap()]);
}

#[tokio::test]
async fn a_log_is_packed_when_nobody_looks_and_reads_the_same() {
    let desk = desk();
    let open = desk.start(desk.about("say hello")).await;
    rest(&open).await;
    for i in 0..500 {
        open.rewrite(0, |e| e["seen"] = json!(i));
    }
    let (before, path) = (open.log().entries.clone(), open.dir.join("log.jsonl"));
    let long = std::fs::metadata(&path).unwrap().len();
    open.rest();
    assert!(std::fs::metadata(&path).unwrap().len() * 20 < long);
    assert_eq!(open.log().entries, before);
    open.write(json!({ "kind": "text", "text": "after" }));
    assert_eq!(read_log(&path).0.len(), before.len() + 1);
}

/// Uses a tool the way an engine does.
async fn tool(desk: &Desk, open: &Open, name: &str, args: Value) -> (String, bool) {
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
    let answer = desk.threads.mcp(&open.pass, &ask).await.expect("the token is known").expect("an answer");
    (answer["result"]["content"][0]["text"].as_str().unwrap().to_string(), answer["result"]["isError"] == true)
}

async fn helper(desk: &Desk, open: &Open, args: Value) -> Arc<Open> {
    let (text, bad) = tool(desk, open, "delegate", args).await;
    assert!(!bad, "{text}");
    desk.threads.helpers(&open.view().id).pop().unwrap()
}

#[tokio::test]
async fn a_helper_works_on_the_files_as_they_are_and_its_changes_come_over() {
    let desk = desk();
    let open = desk.start(desk.about("write draft.txt mine\nsay Begun")).await;
    rest(&open).await;
    let helper = helper(&desk, &open, json!({ "place": "own_branch", "title": "The other file", "task": "write b.txt theirs\nsay Wrote it" })).await;
    let it = helper.view();
    assert_eq!(it.title, "The other file");
    assert!(it.cwd != open.view().cwd && it.cwd.join("draft.txt").exists(), "what is not committed is there too");
    until("the report to arrive", || open.view().turns == 2).await;
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().last().unwrap().clone();
    assert!(heard.contains("your helper “The other file”") && heard.contains("Wrote it") && heard.contains("b.txt (+1 −0)"), "{heard}");
    assert!(!heard.contains("draft.txt"), "what was there before is not its change: {heard}");
    assert!(!helper.view().unread, "the person has nothing to read there");
    assert_eq!(desk.file("b.txt"), "", "it stays in its own copy until it is taken");

    let id = json!({ "id": it.id });
    assert_eq!(tool(&desk, &open, "helper_take", id.clone()).await.0, "Here now, not committed: b.txt (+1 −0). Check that it works together with yours.");
    assert_eq!(desk.file("b.txt"), "theirs");
    assert_eq!(tool(&desk, &open, "helper_take", id.clone()).await.0, "There is nothing to bring over.");

    // It remembers, and what does not fit touches nothing.
    std::fs::write(desk.dir.join("shop/b.txt"), "changed here").unwrap();
    assert!(!tool(&desk, &open, "helper_say", json!({ "id": it.id, "text": "write b.txt again" })).await.1);
    until("the second report", || open.view().turns == 3).await;
    rest(&open).await;
    let (text, bad) = tool(&desk, &open, "helper_take", id).await;
    assert!(bad && text.contains("nothing was touched") && text.contains("+again"), "{text}");
    assert_eq!(desk.file("b.txt"), "changed here");
}

#[tokio::test]
async fn a_report_that_was_waited_for_does_not_come_twice_and_stop_ends_the_helpers() {
    let desk = desk();
    let open = desk.start(desk.about("say Begun")).await;
    rest(&open).await;
    let one = helper(&desk, &open, json!({ "place": "read_only", "task": "wait go.txt\nsay Seen" })).await;
    assert_eq!(one.view().mode, Mode::Plan);
    let id = json!({ "id": one.view().id });
    assert!(tool(&desk, &open, "helper_result", id.clone()).await.0.contains("at work"), "it gives up waiting before the engine does");
    let go = desk.dir.join("shop/go.txt");
    let (text, ()) = tokio::join!(tool(&desk, &open, "helper_result", id), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        std::fs::write(&go, "").unwrap();
    });
    assert_eq!(text.0, "Seen");
    rest(&one).await;
    assert_eq!((open.view().turns, open.view().queue.len()), (1, 0));

    let two = helper(&desk, &open, json!({ "place": "read_only", "task": "hang" })).await;
    until("the helper to begin", || two.view().turns == 1).await;
    desk.threads.stop(&open.view().id).unwrap();
    rest(&two).await;
    assert_eq!((two.view().state, open.view().state, open.view().turns), (State::Stopped, State::Stopped, 1), "the stopped agent is not woken");
}

#[tokio::test]
async fn a_helper_may_not_do_more_than_its_agent_and_has_no_helpers() {
    let desk = desk();
    let open = desk.start(New { mode: Mode::Plan, ..desk.about("say Reading") }).await;
    rest(&open).await;
    let (text, bad) = tool(&desk, &open, "delegate", json!({ "place": "this_folder", "task": "write a.txt x" })).await;
    assert!(bad && text.contains("only read"), "{text}");
    let one = helper(&desk, &open, json!({ "place": "read_only", "task": "say Hi" })).await;
    let (text, bad) = tool(&desk, &one, "delegate", json!({ "place": "read_only", "task": "say Hi" })).await;
    assert!(bad, "{text}");
    assert!(desk.threads.mcp("somebody", &json!({ "id": 1, "method": "ping" })).await.is_none());
    assert!(desk.threads.mcp("", &json!({ "id": 1, "method": "ping" })).await.is_none());
    let other = desk.start(desk.about("say Other")).await;
    assert!(tool(&desk, &other, "helper_result", json!({ "id": one.view().id })).await.1, "the helpers of others are not its own");
}

/// A desk whose `sudo` is a script that takes the password "good".
#[cfg(unix)]
fn desk_with_sudo() -> Desk {
    use std::os::unix::fs::PermissionsExt;
    let mut desk = desk();
    let sudo = desk.dir.join("sudo");
    std::fs::write(&sudo, "#!/bin/sh\nfor a; do case $a in --) break;; -n) exit 1;; esac; done\nread -r pw\n[ \"$pw\" = good ] || { echo 'Sorry, try again.' >&2; exit 1; }\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = desk.script.clone();
    desk.threads = Threads::with_admin(desk.dir.join("code"), Arc::new(move |_| Ok(Arc::new(script.clone()) as Arc<dyn Harness>)), Admin::with_sudo(desk.dir.clone(), sudo));
    desk
}

#[cfg(unix)]
fn password(text: &str) -> crate::admin::Answer {
    crate::admin::Answer { yes: true, password: Some(crate::admin::Secret::new(text)), keep_minutes: 0, always: false }
}

#[cfg(unix)]
#[tokio::test]
async fn an_agent_runs_a_command_as_administrator_only_after_the_password() {
    let desk = desk_with_sudo();
    let open = desk.start(desk.about("say Begun")).await;
    rest(&open).await;
    let admin = Arc::clone(&desk.threads.admin);
    let (done, ()) = tokio::join!(tool(&desk, &open, "run_as_admin", json!({ "command": "sudo echo installed", "reason": "It needs a library." })), async {
        until("the question", || open.shown()["admin"][0]["command"] == "echo installed").await;
        let shown = open.shown();
        assert_eq!((shown["admin"][0]["reason"].as_str(), shown["admin"][0]["needs_password"].as_bool()), (Some("It needs a library."), Some(true)));
        admin.answer(shown["admin"][0]["id"].as_str().unwrap(), password("bad")).unwrap();
        until("it to ask again", || open.shown()["admin"][0]["tries_left"] == 2).await;
        admin.answer(shown["admin"][0]["id"].as_str().unwrap(), password("good")).unwrap();
    });
    assert_eq!(done, ("installed\n".into(), false));
    assert!(open.shown()["admin"].is_null() && open.view().waits.is_empty());

    let reader = desk.start(New { mode: Mode::Plan, ..desk.about("say Hi") }).await;
    assert!(tool(&desk, &reader, "run_as_admin", json!({ "command": "echo no", "reason": "" })).await.1, "one that only reads has no such tool");
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_runs_as_the_person_after_a_yes_and_again_without_one() {
    let desk = desk_with_sudo();
    let open = desk.start(desk.about("say Begun")).await;
    rest(&open).await;
    let admin = Arc::clone(&desk.threads.admin);
    let yes = |always| crate::admin::Answer { yes: true, password: None, keep_minutes: 0, always };
    let ask = json!({ "command": "echo $HOME; exit 3", "reason": "To push." });
    let (done, ()) = tokio::join!(tool(&desk, &open, "run_as_me", ask.clone()), async {
        until("the question", || open.shown()["admin"][0]["kind"] == "outside").await;
        admin.answer(open.shown()["admin"][0]["id"].as_str().unwrap(), yes(true)).unwrap();
    });
    let home = std::env::var("HOME").unwrap();
    assert_eq!(done, (format!("It ended with code 3.\n{home}\n"), false));

    // The same one runs by itself from now on, also after a restart. Another one is asked about.
    assert_eq!(tool(&desk, &open, "run_as_me", ask.clone()).await, done);
    let again = threads_of(&desk.dir, &desk.script);
    assert!(again.outside.lock().unwrap().has(&open.view().project, "echo $HOME; exit 3"));
    assert!(!desk.threads.allowed(&open.view().project, Some("echo $HOME; exit 3")), "it says nothing about the sandbox");
    let (done, ()) = tokio::join!(tool(&desk, &open, "run_as_me", json!({ "command": "echo other", "reason": "" })), async {
        until("the question", || open.shown()["admin"][0]["command"] == "echo other").await;
        admin.answer(open.shown()["admin"][0]["id"].as_str().unwrap(), crate::admin::Answer { yes: false, ..yes(false) }).unwrap();
    });
    assert!(done.1 && done.0.contains("said no"), "{done:?}");

    // With full access its own terminal is that already.
    let full = desk.start(New { mode: Mode::Full, ..desk.about("say Hi") }).await;
    assert!(tool(&desk, &full, "run_as_me", ask).await.1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_late_password_comes_back_as_a_message_and_a_restart_says_so() {
    let desk = desk_with_sudo();
    let open = desk.start(desk.about("say Begun")).await;
    rest(&open).await;
    let ask = json!({ "command": "echo late", "reason": "Because." });
    let (text, bad) = tool(&desk, &open, "run_as_admin", ask.clone()).await;
    assert!(!bad && text.starts_with("Nothing yet"), "{text}");
    let id = desk.threads.admin.pending()[0].id.clone();
    desk.threads.admin.answer(&id, password("good")).unwrap();
    until("the outcome", || open.view().turns == 2).await;
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().last().unwrap().clone();
    assert!(heard.starts_with("(From Taskmaster, not from the person.)") && heard.contains("It is done:\nlate"), "{heard}");

    tool(&desk, &open, "run_as_admin", ask).await;
    let again = threads_of(&desk.dir, &desk.script);
    let there = again.get(&open.view().id).unwrap();
    until("the agent to hear of it", || there.view().turns == 3).await;
    rest(&there).await;
    assert!(desk.script.heard.lock().unwrap().last().unwrap().contains("Taskmaster was closed before `echo late` as administrator"));
    assert!(there.view().waits.is_empty());
    let log = std::fs::read_to_string(desk.dir.join("admin.log")).unwrap();
    assert!(!log.contains("good"), "{log}");
}

#[tokio::test]
async fn a_tool_of_the_persons_own_server_asks_in_every_mode_but_full() {
    let desk = desk();
    for (mode, always) in [(Mode::Free, false), (Mode::Plan, true)] {
        let open = desk.start(New { mode, ..desk.about("theirs mcp__linear__create_issue") }).await;
        until("the question", || open.shown()["asks"][0]["tool"] == "mcp__linear__create_issue").await;
        let ask = open.shown()["asks"][0].clone();
        assert_eq!(ask["with"]["title"], "Broken", "{ask}");
        desk.threads.reply(&open.view().id, ask["id"].as_str().unwrap(), Answer { yes: true, always, ..Answer::default() }).unwrap();
        rest(&open).await;
        assert!(texts(&open).contains(&"Allow".to_string()));
    }
    // From now on without a question. One that nobody set up is refused as before.
    for (mode, tool, is) in [(Mode::Free, "mcp__linear__create_issue", "Allow"), (Mode::Full, "mcp__linear__delete", "Allow"), (Mode::Free, "Skill", "Allow"), (Mode::Free, "Strange", "Deny")] {
        let open = desk.start(New { mode, ..desk.about(&format!("theirs {tool}")) }).await;
        rest(&open).await;
        assert_eq!(texts(&open), [is], "{tool}");
    }
}

fn live_desk() -> Desk {
    let desk = desk();
    desk.script.live.store(true, Ordering::SeqCst);
    desk
}

fn said(text: &str) -> Said {
    Said { text: text.into(), ..Default::default() }
}

fn texts(open: &Open) -> Vec<String> {
    open.log().entries.iter().filter(|e| e["kind"] == "text" && e["under"].is_null()).map(|e| e["text"].as_str().unwrap().trim().to_string()).collect()
}

#[tokio::test]
async fn what_is_said_now_reaches_the_agent_while_it_works_or_comes_next() {
    let desk = live_desk();
    let open = desk.start(desk.about("say one\nlisten\nsay more\nwait go")).await;
    let id = open.view().id;
    until("the agent to listen", || desk.script.line.mid.lock().unwrap().is_some()).await;
    desk.threads.say_now(&id, said("use tabs")).unwrap();
    until("the word", || texts(&open).iter().any(|t| t.contains("heard use tabs"))).await;
    assert_eq!(open.view().turns, 1, "in the same turn");
    until("it to be told", || open.log().entries.iter().any(|e| e["mid"] == true && e["sent"].is_null())).await;
    let mid = open.log().entries.iter().find(|e| e["mid"] == true).cloned().unwrap();
    until("the rest", || texts(&open).iter().any(|t| t == "more")).await;
    let order: Vec<_> = open.log().entries.iter().filter(|e| e["mid"] == true || e["kind"] == "text").map(|e| e["text"].as_str().unwrap().trim().to_string()).collect();
    assert_eq!(order.last().unwrap(), "more", "what comes after it stands after it: {order:?}");
    assert_eq!((&mid["kind"], &mid["text"], mid["sent"].is_null()), (&json!("person"), &json!("use tabs"), true));

    // Nobody listens now. It is not lost, not said twice, and the turn is not stopped for it.
    desk.threads.say_now(&id, said("say next")).unwrap();
    until("it to wait", || open.view().queue.len() == 1).await;
    assert_eq!(open.view().turns, 1);
    std::fs::write(desk.dir.join("shop/go"), "").unwrap();
    rest(&open).await;
    assert_eq!((open.view().turns, open.view().state), (2, State::Idle));
    assert_eq!(texts(&open).last().unwrap(), "next");
    assert_eq!(open.said_in(1).text, "say one\nlisten\nsay more\nwait go", "what came in between did not begin the turn");
}

#[tokio::test]
async fn stop_keeps_a_live_session_and_the_next_message_goes_to_it() {
    let desk = live_desk();
    let open = desk.start(desk.about("say one\nhang")).await;
    until("a word", || !texts(&open).is_empty()).await;
    desk.threads.stop(&open.view().id).unwrap();
    rest(&open).await;
    assert_eq!(open.view().state, State::Stopped);
    desk.say(&open, "say on", false);
    rest(&open).await;
    assert_eq!(desk.script.heard.lock().unwrap().last().unwrap(), "say on", "not resumed: it never went away");
}

#[tokio::test]
async fn questions_are_answered_and_a_no_carries_its_reason() {
    let desk = live_desk();
    let open = desk.start(New { mode: Mode::Ask, ..desk.about("ask Which one?\nwhy rm x\nwhy ls\nwhy ls") }).await;
    let id = open.view().id;
    let ask = || open.shown()["asks"].as_array().unwrap().first().cloned();
    let next = |command: &'static str| { let ask = &ask; async move { until(command, || ask().is_some_and(|a| a["command"] == command)).await; ask().unwrap()["id"].as_str().unwrap().to_string() } };
    until("a question", || ask().is_some()).await;
    assert_eq!(ask().unwrap()["questions"][0]["text"], "Which one?");
    let word = |id: &str, words: &[&str]| tm_harness::live::Said { id: id.into(), words: words.iter().map(|w| w.to_string()).collect() };
    let answer = Answer { said: Some(vec![word("q", &["red", "blue"]), word("s", &["hunter2"])]), ..Default::default() };
    assert!(desk.threads.reply(&id, ask().unwrap()["id"].as_str().unwrap(), answer).unwrap());
    let it = next("rm x").await;
    desk.threads.reply(&id, &it, Answer { why: Some(" it is still used ".into()), ..Default::default() }).unwrap();
    let it = next("ls").await;
    desk.threads.reply(&id, &it, Answer { yes: true, always: true, ..Default::default() }).unwrap();
    rest(&open).await;
    let all = texts(&open).concat();
    assert!(all.contains("red+blue") && all.contains("hunter2"), "the agent has both: {all}");
    assert!(all.contains(r#"Deny Some("it is still used")"#) && all.matches("Allow None").count() == 2, "{all}");
    let asked = open.log().entries.iter().find(|e| e["kind"] == "asked").cloned().unwrap();
    assert_eq!(asked["questions"][0]["said"], json!(["red", "blue"]));
    assert!(!asked.to_string().contains("hunter2"), "a secret is not kept");

    // For good means in this project, after a restart too, and only this command.
    let again = threads_of(&desk.dir, &desk.script);
    let shop = desk.dir.join("shop");
    assert!(again.allowed(&shop, Some("ls")) && !again.allowed(&shop, Some("ls; rm x")) && !again.allowed(&desk.dir, Some("ls")));
}

#[tokio::test]
async fn a_stopped_question_is_not_answered_and_the_list_the_context_and_subagents_are_kept() {
    let desk = live_desk();
    let open = desk.start(desk.about("list Fix it\ninside x\nask Which?")).await;
    until("a question", || !open.shown()["asks"].as_array().unwrap().is_empty()).await;
    assert_eq!(open.view().context, Some(ContextUse { used: 40, window: Some(100) }));
    assert_eq!(open.shown()["offers"]["steer"], true);
    let entries = open.log().entries.clone();
    let steps: Vec<&Value> = entries.iter().filter(|e| e["kind"] == "steps").collect();
    assert_eq!((steps.len(), &steps[0]["steps"][0]["state"]), (1, &json!("done")), "one list, written anew");
    assert_eq!(texts(&open), ["main main main"], "a subagent does not cut the agent's words");
    let under: Vec<&str> = entries.iter().filter(|e| e["under"] == "sub").map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(under, ["text", "tool"]);
    desk.threads.stop(&open.view().id).unwrap();
    rest(&open).await;
    assert!(!kinds(&open).contains(&"asked".to_string()));
}

#[tokio::test]
async fn a_message_is_taken_back_with_what_the_agent_remembers_and_that_is_undone() {
    let desk = live_desk();
    let open = desk.start(desk.about("say one\nwrite a.txt two")).await;
    rest(&open).await;
    let id = open.view().id;
    for text in ["say second\nwrite a.txt three", "say third"] {
        desk.say(&open, text, false);
        rest(&open).await;
    }
    let before = open.view().session.clone();
    let shown = || (open.view().added, work::diff(&open.view(), None, None).patch.contains("+three"));
    assert_eq!(shown(), (1, true));
    std::fs::write(desk.dir.join("shop/mine.txt"), "a person made this\n").unwrap();
    let (words, kept) = desk.threads.rewind(&id, 2, true).await.unwrap();
    assert_eq!((words.text.as_str(), kept.len(), desk.file("a.txt").as_str()), ("say second\nwrite a.txt three", 0, "two"));
    assert_eq!(open.view().session.unwrap().id, "fork-of-m1");
    assert_eq!(open.view().cuts, [(2, 3)]);
    assert_eq!(shown(), (1, false), "what was taken back is no change any more, and a file of the person is not the agent's");
    assert!(work::diff(&open.view(), None, None).patch.contains("+two"));
    assert!(desk.threads.rewind(&id, 3, false).await.is_err(), "it is gone already");

    desk.threads.unwind(&id).await.unwrap();
    assert_eq!((open.view().session, open.view().cuts.len(), desk.file("a.txt").as_str()), (before, 0, "three"));
    assert_eq!(shown(), (1, true));
    desk.threads.rewind(&id, 2, true).await.unwrap();
    desk.say(&open, "say other", false);
    rest(&open).await;
    assert_eq!(desk.script.heard.lock().unwrap().last().unwrap(), "[resumed fork-of-m1] say other");
    assert!(desk.threads.unwind(&id).await.is_err(), "something was said since");
    assert_eq!(open.view().turns, 4);

    // An engine that cannot go back hears what still counts.
    desk.script.live.store(false, Ordering::SeqCst);
    open.kept.lock().await.take();
    open.line.set(None);
    desk.threads.rewind(&id, 4, false).await.unwrap();
    desk.say(&open, "say last", false);
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().last().unwrap().clone();
    assert!(heard.contains("You: one") && !heard.contains("third") && !heard.contains("other"), "{heard}");
}

#[tokio::test]
async fn a_thread_goes_on_in_a_second_one_and_each_can_be_deleted() {
    let desk = live_desk();
    let open = desk.start(New { own_branch: true, ..desk.about("say one\nwrite a.txt two") }).await;
    rest(&open).await;
    desk.say(&open, "say second", false);
    rest(&open).await;
    let new = desk.threads.split(&open.view().id, 1).await.unwrap();
    let it = new.view();
    assert_eq!((it.turns, it.session.unwrap().id.as_str(), &it.cwd), (1, "fork-of-m1", &open.view().cwd));
    assert_eq!(kinds(&new), ["person", "text", "tool", "end", "split"]);
    assert_eq!(super::diff(&new.view(), Some(1), None).files.len(), 1, "it knows what the first message changed");
    desk.threads.say(&it.id, said("say apart"), false).unwrap();
    rest(&new).await;
    assert_eq!((new.view().turns, open.view().turns), (2, 2));
    desk.threads.delete(&open.view().id, false).unwrap();
    assert!(it.cwd.is_dir(), "the other one still works there");
}

#[tokio::test]
async fn an_engine_that_rests_is_woken_to_compact_and_tells_what_it_offers_once() {
    let desk = live_desk();
    let open = desk.start(desk.about("say one")).await;
    rest(&open).await;
    open.kept.lock().await.take();
    open.line.set(None);
    desk.threads.compact(&open.view().id).await.unwrap();
    assert_eq!((open.view().context.unwrap().used, open.view().state), (10, State::Idle));
    assert_eq!(kinds(&open).last().unwrap(), "compacted");
    assert_eq!(desk.script.heard.lock().unwrap().len(), 1, "nothing was said to the model for it");
    let shop = desk.dir.join("shop");
    for _ in 0..2 {
        assert_eq!(desk.threads.catalog("script", &shop).await.unwrap()["commands"][0]["name"], "review");
    }
    assert_eq!(desk.script.line.did.lock().unwrap().iter().filter(|d| *d == "commands").count(), 1);
    desk.say(&open, "/review the basket", false);
    rest(&open).await;
    assert_eq!(desk.script.heard.lock().unwrap().last().unwrap(), "/review the basket");
}

#[tokio::test]
async fn a_command_can_come_first_and_the_rules_follow() {
    let desk = live_desk();
    let open = desk.start(desk.about("/review it")).await;
    rest(&open).await;
    desk.say(&open, "say more", false);
    rest(&open).await;
    let heard = desk.script.heard.lock().unwrap().clone();
    assert_eq!(heard[0], "/review it");
    assert!(heard[1].contains("together with a person") && heard[1].ends_with("say more"), "{}", heard[1]);
    assert!(live::is_command("/plugin:do x") && !live::is_command("/home/me is full") && !live::is_command("/ 2") && !live::is_command("a /b"));
}

#[tokio::test]
async fn a_file_given_while_it_works_may_be_read_and_no_other() {
    let desk = live_desk();
    let given = desk.threads.attach("note.txt", b"hi").unwrap();
    let other = desk.threads.attach("other.txt", b"no").unwrap();
    let open = desk.start(desk.about(&format!("listen\nread {}\nread {}", given.display(), other.display()))).await;
    until("the agent to listen", || desk.script.line.mid.lock().unwrap().is_some()).await;
    desk.threads.say_now(&open.view().id, Said { text: "look".into(), files: vec![given.display().to_string()], by: None }).unwrap();
    rest(&open).await;
    assert!(texts(&open).concat().contains("Allow\nDeny"), "{:?}", texts(&open));
}

#[tokio::test]
async fn after_a_limit_it_goes_on_by_itself_when_the_person_wants_that() {
    let desk = desk();
    let open = desk.start(desk.about("limit")).await;
    rest(&open).await;
    let id = open.view().id;
    let when = open.log().entries.last().unwrap()["limit"]["when"].as_u64().unwrap();
    assert!(when > live::now_unix());
    desk.threads.later(&id, true).unwrap();
    assert_eq!(open.view().later, Some(when));
    desk.threads.later(&id, false).unwrap();
    assert_eq!(open.view().later, None);

    // The time has come. The message never reached the engine, so it is the message that goes again.
    open.edit(|t| t.later = Some(live::now_unix()));
    desk.threads.wait_for(Arc::clone(&open));
    until("a second try", || open.view().turns == 2).await;
    rest(&open).await;
    assert_eq!((open.said_in(2).text.as_str(), open.view().later), ("limit", None));
}

#[test]
fn the_end_of_a_limit_is_read_only_when_it_is_clear() {
    let at = |t: &str| crate::time::parse_rfc3339(t).unwrap();
    let now = at("2026-12-31T15:00:00Z");
    // An hour east of Greenwich it is 16:00.
    let read = |words: &str| live::reset_time(words, now, 3600);
    assert_eq!(read("6:30 PM"), Some(at("2026-12-31T17:30:00Z")));
    assert_eq!(read("5pm (Europe/Berlin)"), Some(at("2026-12-31T16:00:00Z")));
    assert_eq!(read("3 pm"), Some(at("2027-01-01T14:00:00Z")), "tomorrow");
    assert_eq!(read("12am"), Some(at("2026-12-31T23:00:00Z")));
    assert_eq!(read("18:30"), Some(at("2026-12-31T17:30:00Z")));
    assert_eq!(read("Jan 4 at 5pm"), Some(at("2027-01-04T16:00:00Z")));
    assert_eq!(read("Jan 4, 5:15pm"), Some(at("2027-01-04T16:15:00Z")));
    assert_eq!(read("2027-01-01T00:00:00Z"), Some(at("2027-01-01T00:00:00Z")));
    assert_eq!(read(&(now + 60).to_string()), Some(now + 60));
    for unclear in ["", "soon", "Monday", "Jan 4", "25:00", "13pm", "2020-01-01T00:00:00Z", "in a while at 5"] {
        assert_eq!(read(unclear), None, "{unclear}");
    }
}

#[tokio::test]
async fn a_thread_that_sleeps_comes_back_in_time_or_with_a_question() {
    let desk = desk();
    let open = desk.start(desk.about("say hello")).await;
    rest(&open).await;
    let sleep = |at: u64| desk.threads.change(&open.view().id, Change { sleeps: Some(Some(at)), ..Default::default() }).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    open.edit(|t| t.unread = false);
    sleep(now + 1);
    assert!(open.view().sleeps.is_some());
    until("the time to come", || open.view().sleeps.is_none()).await;
    assert!(open.view().unread);
    sleep(now + 9000);
    open.edit(|t| t.state = State::Working);
    assert!(open.view().sleeps.is_some(), "work alone wakes nobody");
    open.edit(|t| t.state = State::Asking);
    assert!(open.view().sleeps.is_none());
}

#[tokio::test]
async fn waiting_messages_change_places_only_as_they_were_seen() {
    let desk = desk();
    let open = desk.start(desk.about("hang")).await;
    let id = open.view().id;
    until("work", || open.view().state == State::Working).await;
    for text in ["say a", "say b", "say c"] {
        desk.threads.say(&id, Said { text: text.into(), ..Default::default() }, false).unwrap();
    }
    desk.threads.arrange(&id, 2, 0, "say c").unwrap();
    assert!(desk.threads.arrange(&id, 0, 1, "say a").is_err(), "something else stands there now");
    assert_eq!(open.view().queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["say c", "say a", "say b"]);
}

#[tokio::test]
async fn a_long_request_gets_a_name_and_a_chosen_name_stays() {
    let desk = desk();
    let long = "say Basket rounding fixed\nplease look at why the basket is off by one cent when three things are in it";
    let open = desk.start(desk.about(long)).await;
    rest(&open).await;
    let id = open.view().id;
    // The scripted engine says what the request in the question tells it to say.
    desk.threads.name_it(&id).await;
    assert_eq!(open.view().title, "Basket rounding fixed");
    desk.threads.change(&id, Change { title: Some("Mine".into()), ..Default::default() }).unwrap();
    desk.threads.name_it(&id).await;
    assert_eq!(open.view().title, "Mine");
}

/// A phone asks for the last message again and again. It gets no more than that, and never a whole long log.
#[tokio::test]
async fn a_log_can_be_read_from_one_entry_on() {
    let d = desk();
    let open = d.start(d.about("say one")).await;
    rest(&open).await;
    let all = open.page_from(0);
    let count = all["entries"].as_array().unwrap().len();
    assert_eq!((all["from"].as_u64(), count), (Some(0), open.log().entries.len()));
    let end = open.page_from(count - 1);
    assert_eq!((end["from"].as_u64(), end["entries"].as_array().unwrap().len()), (Some(count as u64 - 1), 1));
    assert!(open.page_from(count + 50)["entries"].as_array().unwrap().is_empty());
    for n in 0..PAGE + 5 {
        open.write(json!({ "kind": "text", "text": n.to_string() }));
    }
    let long = open.page_from(0);
    assert_eq!(long["entries"].as_array().unwrap().len(), PAGE);
    assert!(long["from"].as_u64().unwrap() > 0);
}
