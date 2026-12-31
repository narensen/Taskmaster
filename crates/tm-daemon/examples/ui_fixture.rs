//! The daemon's API with a scripted harness behind it, for working on the web UI.
//! No model is started: every agent is a script that streams text, thoughts and tool
//! calls with a pause between them, so planning, building and review can be watched.
//!
//! ```text
//! cargo run -p tm-daemon --example ui_fixture -- <project> <port> [web dir]
//! ```
//!
//! It prints the pairing code. `FIXTURE_DELAY_MS` sets the pause (default 350).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tm_daemon::{PairingAuth, Records, Server, ServerOptions};
use tm_harness::live::{Choice, Command, ContextUse, Live, Model, Offers, Question, Step, StepState};
use tm_harness::{Decision, Freed, Harness, RateLimitReport, Session, HarnessEvent, PermissionGate, PermissionRequest, ToolKind, RunSummary, Usage, WorkerTask};
use tokio::sync::mpsc;

/// Create this file to make the next plan carry a page that asks for two risky tool calls.
const ASK_FLAG: [&str; 1] = ["/workspace/t3setup/fixture-ask-tools"];

static SESSIONS: AtomicUsize = AtomicUsize::new(0);

struct Scripted {
    id: &'static str,
    cart: Arc<AtomicUsize>,
    reviews: Arc<AtomicUsize>,
}

fn pause() -> Duration {
    Duration::from_millis(std::env::var("FIXTURE_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(350))
}

async fn say(events: &mpsc::Sender<HarnessEvent>, event: HarnessEvent) {
    tokio::time::sleep(pause()).await;
    let _ = events.send(event).await;
}

fn text(t: &str) -> HarnessEvent {
    HarnessEvent::Text { text: t.into() }
}

fn thought(t: &str) -> HarnessEvent {
    HarnessEvent::Thought { text: t.into() }
}

async fn tool(events: &mpsc::Sender<HarnessEvent>, name: &str, input: serde_json::Value, allowed: bool) {
    say(events, HarnessEvent::ToolCall { id: format!("call-{name}"), name: name.into(), input }).await;
    say(events, HarnessEvent::PermissionDecided { tool: name.into(), allowed }).await;
}

const PLAN: &str = r##"{"contracts":[{"path":"contracts/types.ts","content":"export type Book = { id: string; title: string; price: number };\n"}],
"pages":[
 {"id":"home","route":"/","owned_glob":"app/home/**","cites":["shop-theme"],"brief":"The front page: a hero and three featured books."},
 {"id":"books","route":"/books","owned_glob":"app/books/**","cites":["shop-theme"],"brief":"A searchable list of books.","units":[{"id":"list","owned_glob":"app/books/page.tsx","brief":"The list component."},{"id":"styles","owned_glob":"app/books/styles.css","brief":"Its styles."}]},
 {"id":"cart","route":"/cart","owned_glob":"app/cart/**","cites":["shop-theme"],"brief":"The cart with a total and a checkout button."}],
"estimate":{"tokens":0,"usd":0},
"dictionary":[{"key":"shop-theme","kind":"hint","summary":"black and white theme","content":"export const theme = { ink: \"#000\", paper: \"#fff\" };\n","stack":"next"}]}"##;

/// The live line of `claude` and `codex` here: as much of one as the screens need.
#[derive(Default)]
struct Wire {
    /// Said while a turn runs.
    mid: Mutex<Option<mpsc::UnboundedSender<String>>>,
    halt: tokio::sync::Notify,
    used: AtomicU64,
    marks: AtomicUsize,
}

#[async_trait]
impl Live for Wire {
    fn offers(&self) -> Offers {
        Offers { steer: true, questions: true, approvals: true, compact: true, fork: true }
    }
    async fn steer(&self, text: String) -> anyhow::Result<()> {
        self.mid.lock().unwrap().as_ref().ok_or_else(|| anyhow::anyhow!("no turn"))?.send(text)?;
        Ok(())
    }
    async fn interrupt(&self) -> anyhow::Result<()> {
        self.halt.notify_one();
        Ok(())
    }
    async fn compact(&self) -> anyhow::Result<()> {
        tokio::time::sleep(pause() * 4).await;
        self.used.store(9_000, Ordering::SeqCst);
        Ok(())
    }
    async fn context(&self) -> anyhow::Result<ContextUse> {
        Ok(ContextUse { used: self.used.load(Ordering::SeqCst), window: Some(200_000) })
    }
    async fn commands(&self) -> anyhow::Result<Vec<Command>> {
        let of = |name: &str, about: &str, hint: &str, skill| Command { name: name.into(), about: about.into(), hint: hint.into(), skill };
        Ok(vec![
            of("review", "Read the changes of this branch and say what is wrong with them", "[pull request]", false),
            of("init", "Write down how this project is built and tested", "", false),
            of("write-tests", "Tests for what changed, in the style of the ones that are there", "<file>", true),
        ])
    }
    async fn models(&self) -> anyhow::Result<Vec<Model>> {
        let of = |id: &str, name: &str, standard| Model { id: id.into(), name: name.into(), efforts: ["low", "medium", "high"].map(String::from).into(), default_effort: Some("medium".into()), standard, ..Default::default() };
        Ok(vec![of("default", "Default", true), of("quick", "Quick", false)])
    }
    async fn fork(&self, mark: &str) -> anyhow::Result<String> {
        Ok(format!("from-{mark}"))
    }
    async fn limits(&self) -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::Value::Null)
    }
}

/// An agent that stays open between messages.
struct Kept {
    id: String,
    wire: Arc<Wire>,
    cwd: PathBuf,
    tools: Option<tm_harness::DictionaryAccess>,
    gate: Arc<dyn PermissionGate>,
}

#[async_trait]
impl Session for Kept {
    async fn follow_up(&mut self, text: String, events: mpsc::Sender<HarnessEvent>, _: Duration) -> anyhow::Result<RunSummary> {
        let (tx, mut heard) = mpsc::unbounded_channel();
        *self.wire.mid.lock().unwrap() = Some(tx);
        let _ = tokio::time::timeout(Duration::ZERO, self.wire.halt.notified()).await;
        let brief = text.strip_prefix("[[taskmaster-code-thread]]\n").unwrap_or(&text);
        let done = tokio::select! {
            done = partner(brief, self.tools.as_ref(), &self.cwd, &self.gate, &events, Some((&self.wire, &mut heard))) => done,
            () = self.wire.halt.notified() => Ok(RunSummary::default()),
        };
        self.wire.mid.lock().unwrap().take();
        if done.as_ref().is_ok_and(|d| d.ok) {
            let used = self.wire.used.fetch_add(5_200, Ordering::SeqCst) + 5_200;
            let _ = events.send(HarnessEvent::Context(ContextUse { used, window: Some(200_000) })).await;
            let _ = events.send(HarnessEvent::Mark(format!("m{}", self.wire.marks.fetch_add(1, Ordering::SeqCst)))).await;
        }
        done
    }
    fn rebind_gate(&mut self, gate: Arc<dyn PermissionGate>) {
        self.gate = gate;
    }
    fn session_id(&self) -> Option<&str> {
        Some(&self.id)
    }
    async fn close(self: Box<Self>) -> Freed {
        Freed::default()
    }
}

/// A coding thread's agent does what the message says, line by line: `think <text>`, `read <file>`, `write <file> <text>`
/// (`\\n` is a new line), `run <command>`, `tool <name> <json>` one of Taskmaster's own tools, `slow <n>` for n words with a pause between them, `wait <seconds>`, `limit`.
/// With a live line also `ask <json>` for questions, `list -a|*b|+c` its to-do list, `inside <text>` a subagent, `listen` until something is said
/// to it, `fill <tokens>` and `left <percent>`. Other lines are said.
async fn partner(brief: &str, tools: Option<&tm_harness::DictionaryAccess>, cwd: &std::path::Path, gate: &Arc<dyn PermissionGate>, events: &mpsc::Sender<HarnessEvent>, mut live: Option<(&Wire, &mut mpsc::UnboundedReceiver<String>)>) -> anyhow::Result<RunSummary> {
    let brief = brief.strip_prefix("Rules:").and_then(|b| b.split_once("\n\n")).map_or(brief, |(_, b)| b);
    let brief = brief.strip_prefix("Files whose words match").and_then(|b| b.split_once("\n\n")).map_or(brief, |(_, b)| b);
    for (i, line) in brief.rsplit("The person says now:\n").next().unwrap_or(brief).rsplit("The task:\n").next().unwrap_or(brief).lines().enumerate() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let id = format!("part-{i}");
        match word {
            "think" => say(events, thought(rest)).await,
            "read" => {
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: "Read".into(), input: json!({ "file_path": cwd.join(rest) }) }).await;
                let text = std::fs::read_to_string(cwd.join(rest)).unwrap_or_else(|_| "There is no such file.".into());
                say(events, HarnessEvent::ToolResult { id, text, diff: None }).await;
            }
            "write" => {
                let (file, text) = rest.split_once(' ').unwrap_or((rest, ""));
                let new = text.replace("\\n", "\n");
                let old = std::fs::read_to_string(cwd.join(file)).unwrap_or_default();
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: "Edit".into(), input: json!({ "file_path": cwd.join(file) }) }).await;
                if let Some(dir) = cwd.join(file).parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(cwd.join(file), format!("{new}\n"))?;
                let lines = |t: &str, sign: &str| t.lines().map(|l| format!("{sign}{l}\n")).collect::<String>();
                let diff = format!("--- a/{file}\n+++ b/{file}\n@@ -1,{} +1,{} @@\n{}{}", old.lines().count(), new.lines().count(), lines(&old, "-"), lines(&new, "+"));
                say(events, HarnessEvent::ToolResult { id, text: "Done".into(), diff: Some(diff) }).await;
            }
            "run" => {
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: "Bash".into(), input: json!({ "command": rest }) }).await;
                let ask = PermissionRequest { tool: "Bash".into(), kind: ToolKind::Execute, paths: vec![], command: Some(rest.into()), url: None };
                let allowed = gate.decide_async(&ask).await == Decision::Allow;
                say(events, HarnessEvent::PermissionDecided { tool: "Bash".into(), allowed }).await;
                if allowed {
                    say(events, HarnessEvent::ToolResult { id, text: format!("$ {rest}\n12 passed"), diff: None }).await;
                }
            }
            "tool" => {
                let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
                let args: serde_json::Value = serde_json::from_str(args)?;
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: format!("mcp__taskmaster__{name}"), input: args.clone() }).await;
                let door = tools.expect("the thread has tools").clone();
                let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
                let answer: serde_json::Value = tokio::task::spawn_blocking(move || anyhow::Ok(ureq::post(&door.url).set("Authorization", &format!("Bearer {}", door.bearer_token)).send_json(ask)?.into_json()?)).await??;
                say(events, HarnessEvent::ToolResult { id, text: answer["result"]["content"][0]["text"].as_str().unwrap_or_default().into(), diff: None }).await;
            }
            "theirs" => {
                let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: name.into(), input: serde_json::from_str(args)? }).await;
                let ask = PermissionRequest { tool: name.into(), kind: ToolKind::Other, paths: vec![], command: None, url: None };
                let allowed = gate.decide_async(&ask).await == Decision::Allow;
                say(events, HarnessEvent::PermissionDecided { tool: name.into(), allowed }).await;
                if allowed {
                    say(events, HarnessEvent::ToolResult { id, text: "Found 2 issues.".into(), diff: None }).await;
                }
            }
            "slow" => {
                for n in 0..rest.parse::<usize>().unwrap_or(10) {
                    say(events, text(&format!("word {n}, "))).await;
                }
            }
            "ask" => {
                let asked: Vec<serde_json::Value> = serde_json::from_str(rest)?;
                let word = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
                let questions: Vec<Question> = asked.iter().enumerate().map(|(i, q)| Question {
                    id: format!("q{i}"), title: word(&q["title"]), text: word(&q["text"]),
                    choices: q["choices"].as_array().into_iter().flatten().map(|c| Choice { label: word(&c[0]), about: word(&c[1]) }).collect(),
                    several: q["several"] == true, free: q["free"] != false, secret: q["secret"] == true,
                }).collect();
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: "AskUserQuestion".into(), input: json!({ "questions": asked }) }).await;
                let said = gate.question(&questions).await;
                let words = said.map_or("Nobody answered.".to_string(), |all| all.iter().zip(&questions).map(|(s, q)| if q.secret { format!("a secret of {} letters", s.words.concat().len()) } else { s.words.join(" and ") }).collect::<Vec<_>>().join("; "));
                say(events, HarnessEvent::ToolResult { id, text: "Answered".into(), diff: None }).await;
                say(events, text(&format!("You said: {words}.\n"))).await;
            }
            "list" => {
                let steps = rest.split('|').map(|s| Step { text: s[1..].into(), state: match &s[..1] { "+" => StepState::Done, "*" => StepState::Doing, _ => StepState::Waiting } }).collect();
                say(events, HarnessEvent::Steps(steps)).await;
            }
            "inside" => {
                say(events, HarnessEvent::ToolCall { id: id.clone(), name: "Task".into(), input: json!({ "description": rest, "subagent_type": "general-purpose" }) }).await;
                for event in [
                    HarnessEvent::ToolCall { id: format!("{id}-r"), name: "Read".into(), input: json!({ "file_path": cwd.join("README.md") }) },
                    HarnessEvent::ToolResult { id: format!("{id}-r"), text: "A shop.".into(), diff: None },
                    text(&format!("I looked into it: {rest}.")),
                ] {
                    say(events, HarnessEvent::Inside { under: id.clone(), event: Box::new(event) }).await;
                }
                say(events, HarnessEvent::ToolResult { id, text: format!("Done: {rest}"), diff: None }).await;
            }
            "listen" => {
                if let Some((_, heard)) = live.as_mut()
                    && let Some(said) = heard.recv().await
                {
                    say(events, text(&format!("I heard: {}\n", said.lines().last().unwrap_or_default()))).await;
                }
            }
            "fill" => if let Some((wire, _)) = &live { wire.used.store(rest.parse()?, Ordering::SeqCst) },
            "left" => say(events, HarnessEvent::RateLimit(RateLimitReport { window_7d_pct: rest.parse().ok(), reset_7d: Some("1900000000".into()), window_5h_pct: Some(12.0), ..Default::default() })).await,
            "wait" => tokio::time::sleep(Duration::from_secs(rest.parse().unwrap_or(1))).await,
            "limit" => anyhow::bail!("You've hit your usage limit. Resets 6:30 PM."),
            _ => say(events, text(&format!("{line}\n"))).await,
        }
    }
    Ok(RunSummary { ok: true, usage: Usage { input: 5200, output: 340, cache_read: 4100, cache_write: 0 }, ..Default::default() })
}

#[async_trait]
impl Harness for Scripted {
    fn id(&self) -> &'static str {
        self.id
    }

    fn has_live(&self) -> bool {
        matches!(self.id, "claude" | "codex")
    }

    async fn run_kept(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        if task.live.is_none() {
            return (self.run(task, gate, events).await, None);
        }
        let id = format!("s{}", SESSIONS.fetch_add(1, Ordering::SeqCst));
        let brief = if task.brief.is_empty() { String::new() } else { task.brief.clone() };
        self.resume_kept(&id, brief, task, gate, events).await
    }

    async fn resume_kept(&self, id: &str, prompt: String, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
        let Some(line) = &task.live else { return (Err(anyhow::anyhow!("only a live session goes on")), None) };
        let wire = Arc::new(Wire::default());
        wire.marks.store(SESSIONS.fetch_add(100, Ordering::SeqCst), Ordering::SeqCst);
        line.set(Some(wire.clone()));
        let _ = events.send(HarnessEvent::SessionStarted { session_id: id.into() }).await;
        let mut kept = Box::new(Kept { id: id.into(), wire, cwd: task.cwd, tools: task.dictionary, gate });
        if prompt.is_empty() {
            return (Ok(RunSummary { ok: true, ..Default::default() }), Some(kept));
        }
        let done = kept.follow_up(prompt, events, task.timeout).await;
        let keep = done.is_ok();
        (done, keep.then_some(kept as Box<dyn Session>))
    }

    async fn run(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary> {
        if task.brief.starts_with("[[taskmaster-code-thread]]") {
            return partner(&task.brief["[[taskmaster-code-thread]]\n".len()..], task.dictionary.as_ref(), &task.cwd, &gate, &events, None).await;
        }
        let brief = task.brief.clone();
        // A prompt that says so stops before any plan, so the UI can show a typed limit.
        if brief.contains("USAGE LIMIT") {
            say(&events, text("You've hit your usage limit. Resets 6:30 PM.")).await;
        } else if brief.contains("Plan this product and lock its contracts.") || brief.contains("Plan this small product quickly.") || brief.contains("Repair this plan.") {
            say(&events, thought("The request names three pages. I will look for a theme in the Dictionary first.")).await;
            tool(&events, "Read", json!({ "file_path": "README.md" }), true).await;
            tool(&events, "dictionary__search", json!({ "query": "theme" }), true).await;
            for chunk in [
                "Three pages share one contract, ",
                "`contracts/types.ts`. ",
                "The home page lives in app/home/page.tsx and the list in app/books/page.tsx:1; ",
                "both read src/main.rs:2:5 for nothing at all, ",
                "which is only here to show a path word.\n\n",
            ] {
                say(&events, text(chunk)).await;
            }
            let plan = if ASK_FLAG.iter().any(|f| std::fs::remove_file(f).is_ok()) {
                PLAN.replace(r#"{"id":"books","route":"/books","owned_glob":"app/books/**""#, r#"{"id":"shelf","route":"/shelf","owned_glob":"app/shelf/**""#).replace("app/books/", "app/shelf/").replace("A searchable list of books.", "A shelf of books (asks the person).")
            } else {
                PLAN.to_string()
            };
            for part in plan.as_bytes().chunks(160) {
                say(&events, text(&String::from_utf8_lossy(part))).await;
            }
        } else if let Some(id) = brief.split("Build page `").nth(1).and_then(|rest| rest.split('`').next()) {
            let id = id.to_string();
            say(&events, thought(&format!("Page `{id}` owns app/{id}/**. I read the contract first."))).await;
            tool(&events, "Read", json!({ "file_path": "contracts/types.ts" }), true).await;
            tool(&events, "Bash", json!({ "command": "npm test" }), false).await;
            // `FIXTURE_STREAM=<n>` streams n thought and n text fragments, a few words each, the
            // way a real harness sends its tokens, so the run view can be profiled under load.
            let fragments: usize = std::env::var("FIXTURE_STREAM").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            for i in 0..fragments {
                say(&events, thought(&format!("weighing step {i} of `{id}`, "))).await;
                say(&events, text(&format!("line {i}: checked app/{id}/page.tsx:{} and moved on. ", i % 40 + 1))).await;
            }
            // A page whose brief says it asks the person waits on two risky calls (see the plan).
            if brief.contains("(asks the person)") && !brief.contains("You are unit `styles`") {
                let shell = PermissionRequest { tool: "Bash".into(), kind: ToolKind::Execute, paths: vec![], command: Some("npm install left-pad".into()), url: None };
                let outside = PermissionRequest { tool: "Write".into(), kind: ToolKind::Edit, paths: vec!["/etc/hosts".into()], command: None, url: None };
                for request in [shell, outside] {
                    let allowed = gate.decide_async(&request).await == Decision::Allow;
                    let _ = events.send(HarnessEvent::PermissionDecided { tool: request.tool, allowed }).await;
                }
            }
            let first_cart = id == "cart" && self.cart.fetch_add(1, Ordering::SeqCst) == 0;
            let styles = brief.contains("You are unit `styles`");
            let file = if styles { format!("app/{id}/styles.css") } else { format!("app/{id}/page.tsx") };
            let body = if styles { "main { padding: 1rem; }\n".to_string() } else { format!(
                "import type {{ Book }} from \"../../contracts/types\";\n\nexport default function Page() {{\n  const books: Book[] = [];\n  return <main>{id}: {{books.length}} books</main>;\n}}\n"
            ) };
            std::fs::create_dir_all(task.cwd.join(format!("app/{id}")))?;
            std::fs::write(task.cwd.join(&file), body)?;
            tool(&events, "Write", json!({ "file_path": file, "content": "…" }), true).await;
            if first_cart {
                // The first try at the cart edits a file it does not own, so it fails.
                std::fs::create_dir_all(task.cwd.join("app/home"))?;
                std::fs::write(task.cwd.join("app/home/page.tsx"), "broken\n")?;
                tool(&events, "Edit", json!({ "file_path": "app/home/page.tsx" }), true).await;
            }
            say(&events, text(&format!("Wrote {file}:3 against contracts/types.ts#L1. "))).await;
            say(&events, text("The key sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWx was in an env file; it stays masked.\n")).await;
            say(&events, text("Done.")).await;
        } else if brief.contains("You are reviewing a code change") {
            // The on-demand review: one combined reviewer, slow enough to see "in progress".
            say(&events, thought("Reading the whole diff once.")).await;
            tool(&events, "Read", json!({ "file_path": "app/home/page.tsx" }), true).await;
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            say(&events, text("[{\"file\":\"app/home/page.tsx\",\"line\":5,\"failure\":\"the count is not labelled\"}]")).await;
        } else if brief.contains("reviewing one connection") || brief.contains("security problems") {
            say(&events, thought("Following each import from page to contract.")).await;
            tool(&events, "Read", json!({ "file_path": "app/home/page.tsx" }), true).await;
            let first = self.reviews.fetch_add(1, Ordering::SeqCst) == 0;
            say(&events, text("Checked app/home/page.tsx:5 against contracts/types.ts.\n")).await;
            if first && !brief.contains("security problems") {
                say(&events, text("[{\"page\":\"home\",\"file\":\"app/home/page.tsx\",\"line\":5,\"failure\":\"the count is not labelled\"}]")).await;
            } else {
                say(&events, text("[]")).await;
            }
        } else if brief.contains("Decide whether it is real") {
            tool(&events, "Read", json!({ "file_path": "app/home/page.tsx" }), true).await;
            say(&events, text("app/home/page.tsx:5 renders a number with a word next to it. ")).await;
            say(&events, text("{\"real\": true}")).await;
        } else {
            say(&events, text("Nothing to do.")).await;
        }
        // agy reports no usage; grok reports tokens but no price (subscription CLI).
        // The rest report all four counts; a plan writes more than a page, a review less.
        let output = if brief.contains("Plan this") { 1900 } else if brief.contains("Build page") { 640 } else { 180 };
        let usage = if self.id == "agy" {
            Usage::default()
        } else {
            let claude = self.id == "claude";
            Usage { input: 600 + brief.len() as u64 / 4, output, cache_read: 4200, cache_write: if claude { 2600 } else { 0 } }
        };
        let cost = if self.id == "agy" || self.id == "grok" { None } else { Some(0.012) };
        Ok(RunSummary { ok: true, usage, cost_usd: cost, denied: 1, freed: None, requests: Some(1) })
    }
}

/// A `sudo` that takes the password "good" and gives no rights, so the administrator card can be tried without any.
#[cfg(unix)]
fn harmless_sudo() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = PathBuf::from(std::env::args().nth(1).expect("a project directory")).with_file_name("admin-bin");
    std::fs::create_dir_all(&dir)?;
    let sudo = dir.join("sudo");
    std::fs::write(&sudo, "#!/bin/sh\nfor a; do case $a in --) break;; -n) exit 1;; esac; done\nread -r pw\n[ \"$pw\" = good ] || { echo 'Sorry, try again.' >&2; exit 1; }\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n")?;
    std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o755))?;
    let path = std::env::var("PATH").unwrap_or_default();
    // SAFETY: nothing else runs yet.
    unsafe { std::env::set_var("PATH", format!("{}:{path}", dir.display())) };
    Ok(())
}

fn main() -> anyhow::Result<()> {
    #[cfg(unix)]
    harmless_sudo()?;
    tokio::runtime::Runtime::new()?.block_on(serve())
}

async fn serve() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let project = PathBuf::from(args.next().expect("a project directory"));
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(8737);
    let web = args.next().map(PathBuf::from);
    let auth = Arc::new(PairingAuth::new(Records::files(&project))?);
    println!("code {}", auth.code());
    let mut options = ServerOptions::new(&project, ([127, 0, 0, 1], port).into(), auth);
    options.web = web;
    options.browser = false;
    // A harmless dev server for the live preview: a static file server on the given port.
    options.preview_command = std::env::var("FIXTURE_PREVIEW").unwrap_or_else(|_| "python3 -m http.server {port} --bind 127.0.0.1".into());
    let (cart, reviews) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    options.harness = Arc::new(move |name: &str| {
        let id: &'static str = match name {
            "claude" => "claude",
            "agy" => "agy",
            "grok" => "grok",
            "opencode" => "opencode",
            "codex" => "codex",
            other => anyhow::bail!("unknown harness `{other}`"),
        };
        Ok(Arc::new(Scripted { id, cart: cart.clone(), reviews: reviews.clone() }) as Arc<dyn Harness>)
    });
    let server = Server::serve(options).await?;
    println!("api {}", server.url);
    tokio::signal::ctrl_c().await?;
    Ok(())
}
