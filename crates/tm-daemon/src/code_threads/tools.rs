//! What Taskmaster itself offers the agent of a thread, as an MCP server: other agents that work for it.
//!
//! A helper is a thread like any other, with a `parent`. The person can open it, read along, answer its questions,
//! talk to it and stop it. Its last message goes back to the agent that asked.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use tm_harness::{DictionaryAccess, RateLimitReport};
use tm_harness::providers::ProviderReport;
use tokio::sync::oneshot;

use super::{Mode, New, Open, Said, State, Thread, Threads, live, work};
use crate::admin::{command_warning, AdminError, AdminEvent, PendingKind, Request, RunOutput, SecretRequest};
use crate::{checkpoints, git};

/// The name the engines know the server by.
pub const NAME: &str = "taskmaster";
/// Helpers of one thread that may be at work together. More would only wait for the same processor.
const AT_ONCE: usize = 6;
/// Engines give up on a tool that is silent for a minute. What takes longer comes back as a message.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 45 });
/// A report longer than this would push the agent's own work out of its memory.
const REPORT: usize = 24_000;

/// Who says what no thread said.
pub const TASKMASTER: &str = "taskmaster";

/// The name of a thread where passwords and secrets are kept apart.
pub fn owner(id: &str) -> String {
    format!("code:{id}")
}

type HearLimits = Box<dyn Fn(&str, &RateLimitReport) + Send + Sync>;

/// How an agent reaches this service, and what the service knows that threads do not.
pub struct Door {
    pub url: String,
    /// What a bot is called, by its id.
    pub bot_name: fn(&str) -> Option<String>,
    pub engines: Box<dyn Fn() -> BoxFuture<'static, Vec<ProviderReport>> + Send + Sync>,
    /// Hears what an engine says is left of the account, for the page about usage.
    pub limits: HearLimits,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Place {
    ReadOnly,
    OwnBranch,
    ThisFolder,
}

#[derive(Deserialize)]
struct Delegate {
    task: String,
    place: Place,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
}

fn tools(thread: &Thread) -> Vec<Value> {
    let id = json!({ "type": "string", "description": "The helper's id, as `delegate` returned it." });
    let tool = |name: &str, about: &str, props: Value, need: &[&str]| json!({ "name": name, "description": about, "inputSchema": { "type": "object", "properties": props, "required": need } });
    let mut all = Vec::new();
    if thread.mode != Mode::Plan && cfg!(unix) {
        let command = json!({ "type": "string", "description": "The exact command. The person reads it." });
        let why = json!({ "type": "string", "description": "Why it is needed, in one plain sentence for the person." });
        if thread.mode != Mode::Full {
            all.push(tool(
                "run_as_me",
                "Run one command outside the sandbox, as the person, with their sign-ins and keys. Your own commands have none of these: \
                 use this for git push and private remotes, a commit that is signed, gh, cloud and deploy tools, private packages, or anything \
                 that fails in the sandbox because something of the home folder is missing. The person reads the command and your reason and \
                 says yes. Try a command by yourself first when it needs none of that.",
                json!({ "command": command, "reason": why }),
                &["command", "reason"],
            ));
        }
        all.extend([
            tool(
                "run_as_admin",
                "Run one command as administrator of this computer, outside the sandbox, in your folder. Leave out `sudo`. The person sees it \
                 with your reason and types the password if one is needed; you never see it. Use this whenever something needs root, \
                 such as installing a system package, instead of asking the person to run it or for the password.",
                json!({ "command": command, "reason": why }),
                &["command", "reason"],
            ),
            tool(
                "ask_for_secret",
                "Ask the person for a key, a token or a password in a private card. You get a handle for run_with_secret, never the value. \
                 Never ask for a secret in your reply.",
                json!({ "name": { "type": "string", "description": "Such as NPM_TOKEN." }, "label": { "type": "string", "description": "What the person knows it as." }, "reason": why, "url": { "type": "string", "description": "The https page where they get it, if there is one." } }),
                &["name", "label", "reason"],
            ),
            tool(
                "run_with_secret",
                "Run one command, outside the sandbox, with a secret in one environment variable. The person sees the command and says yes. \
                 A handle works once.",
                json!({ "secret": { "type": "string", "description": "The handle from ask_for_secret." }, "env": { "type": "string", "description": "The variable the command reads." }, "command": command }),
                &["secret", "env", "command"],
            ),
        ]);
    }
    // A helper does its task itself. Helpers of helpers would be a crowd that nobody watches.
    if thread.parent.is_some() {
        return all;
    }
    all.extend([
        tool("engines", "The coding engines on this computer and their models, for `delegate`. Needed only to pick another engine or model than your own.", json!({}), &[]),
        tool(
            "delegate",
            "Give a task to a helper: a second agent that works beside you while you go on. Returns its id at once. The person sees \
             it and can step in. Use it when the person asks for helpers or for another engine, or for work that splits into parts \
             which do not depend on each other. It knows nothing of this conversation: say what to do, where, and what to report. \
             When it is done its report comes to you by itself, as a message if your turn is over. So go on with your own part, or \
             end your turn; do not wait in a loop.",
            json!({
                "task": { "type": "string", "description": "Everything it needs to know." },
                "place": { "type": "string", "enum": ["read_only", "own_branch", "this_folder"], "description": "read_only: looks and reports, changes nothing. own_branch: works in its own copy of the files as they are now; bring the result over with helper_take. this_folder: changes these files, and begins when your turn is over." },
                "title": { "type": "string", "description": "A few words for the list." },
                "engine": { "type": "string", "description": "An id from `engines`. Yours when left out." },
                "model": { "type": "string" },
                "effort": { "type": "string", "description": "low, medium or high, where the engine has it." },
            }),
            &["task", "place"],
        ),
        tool("helper_result", "What a helper reported, or how far it is. Waits up to 45 seconds for one that still works. Without an id: all your helpers.", json!({ "id": id }), &[]),
        tool("helper_say", "Tell a helper something more, or give it the next task. It remembers its work. If it is busy it hears this after its turn.", json!({ "id": id, "text": { "type": "string" } }), &["id", "text"]),
        tool("helper_take", "Bring what a helper with its own branch changed into this folder, as changes that are not committed. Nothing is touched when they do not fit; then you get the diff.", json!({ "id": id }), &["id"]),
        tool("helper_stop", "Stop a helper.", json!({ "id": id }), &["id"]),
    ]);
    all
}

fn ran(done: Result<RunOutput, AdminError>) -> anyhow::Result<String> {
    let done = done?;
    let said = if done.output.trim().is_empty() { "It printed nothing.".to_string() } else { done.output };
    Ok(if done.exit_code == 0 { said } else { format!("It ended with code {}.\n{said}", done.exit_code) })
}

fn helper_line(t: &Thread) -> String {
    let state = match t.state {
        State::Working if t.turns == 0 => "waits for this folder",
        State::Working => "at work",
        State::Asking => "waits for the person's yes",
        State::Idle if t.turns == 0 => "about to begin",
        State::Idle => "done",
        State::Failed => "failed",
        State::Stopped => "stopped",
    };
    format!("{} “{}” ({}): {state}", t.id, t.title, t.engine)
}

impl Threads {
    /// Agents can use the tools from now on.
    pub fn open_door(&self, door: Door) {
        let _ = self.door.set(door);
    }

    /// What the engine of this thread needs to reach its tools.
    pub(super) fn access(&self, open: &Open) -> Option<DictionaryAccess> {
        let door = self.door.get()?;
        (!tools(&open.view()).is_empty()).then(|| DictionaryAccess { name: NAME.into(), url: door.url.clone(), bearer_token: open.pass.clone() })
    }

    fn who(&self, pass: &str) -> Option<Arc<Open>> {
        (!pass.is_empty()).then(|| self.open.lock().unwrap().values().find(|t| t.pass == pass).cloned())?
    }

    /// One request of the MCP protocol. `None` when the token is nobody's; `Some(None)` when there is nothing to answer.
    pub async fn mcp(self: &Arc<Self>, pass: &str, message: &Value) -> Option<Option<Value>> {
        let open = self.who(pass)?;
        let Some(id) = message.get("id") else { return Some(None) };
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": NAME, "version": env!("CARGO_PKG_VERSION") },
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools(&open.view()) }),
            "tools/call" => {
                let (text, bad) = match self.use_tool(&open, params["name"].as_str().unwrap_or_default(), &params["arguments"]).await {
                    Ok(text) => (text, false),
                    Err(err) => (format!("{err:#}"), true),
                };
                json!({ "content": [{ "type": "text", "text": text }], "isError": bad })
            }
            other => return Some(Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("no method {other}") } }))),
        };
        Some(Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })))
    }

    async fn use_tool(self: &Arc<Self>, open: &Arc<Open>, name: &str, args: &Value) -> anyhow::Result<String> {
        let me = open.view();
        if !tools(&me).iter().any(|t| t["name"] == name) {
            bail!("there is no tool named {name}");
        }
        let mine = || {
            let id = args["id"].as_str().context("say which helper, by its id")?;
            self.get(id).filter(|h| h.view().parent.as_deref() == Some(&me.id)).with_context(|| format!("you have no helper {id}"))
        };
        match name {
            "run_as_admin" => {
                let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_string();
                let command = text("command");
                let command = command.strip_prefix("sudo ").map(str::trim).filter(|c| !c.starts_with('-')).unwrap_or(&command).to_string();
                let ask = self.admin.ask(Request { owner: owner(&me.id), command: command.clone(), cwd: me.cwd.clone(), reason: text("reason"), asked_by: me.title.clone() }).await?;
                self.soon(open, format!("`{command}` as administrator"), async move { ran(ask.wait().await) }).await
            }
            "run_as_me" => {
                let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_string();
                let command = text("command");
                // What warns is asked each time.
                let known = self.outside.lock().unwrap().has(&me.project, &command) && command_warning(&command).is_none();
                let ask = self.admin.ask_outside(Request { owner: owner(&me.id), command: command.clone(), cwd: me.cwd.clone(), reason: text("reason"), asked_by: me.title.clone() }, known)?;
                let (keep, file, project, what) = (Arc::clone(&self.outside), self.root.join(live::OUTSIDE), me.project.clone(), command.clone());
                self.soon(open, format!("`{command}` outside the sandbox"), async move {
                    ran(ask.run(|_| {}, |yes| if yes.always && let Err(err) = keep.lock().unwrap().add(&file, project, &what) { eprintln!("taskmaster: an allowed command was not kept: {err:#}") }).await)
                }).await
            }
            "ask_for_secret" => {
                let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_string();
                let label = text("label");
                let ask = self.admin.ask_secret(SecretRequest { owner: owner(&me.id), name: text("name"), label: label.clone(), reason: text("reason"), url: Some(text("url")).filter(|u| !u.is_empty()) })?;
                self.soon(open, format!("the secret “{label}”"), async move { Ok(format!("The person gave it. Its handle, for one use of run_with_secret: {}", ask.wait().await?)) }).await
            }
            "run_with_secret" => {
                let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_string();
                let command = text("command");
                let ask = self.admin.use_secret(owner(&me.id), &text("secret"), command.clone(), me.cwd.clone(), text("env"))?;
                self.soon(open, format!("`{command}` with the secret"), async move { ran(ask.wait().await) }).await
            }
            "engines" => Ok(self.engines_text(&me).await),
            "delegate" => self.delegate(open, &me, serde_json::from_value(args.clone()).context("that is not a task")?).await,
            "helper_result" if args["id"].is_null() => {
                let all: Vec<String> = self.helpers(&me.id).iter().map(|h| helper_line(&h.view())).collect();
                Ok(if all.is_empty() { "You have no helpers.".into() } else { all.join("\n") })
            }
            "helper_result" => self.result(open, &*mine()?).await,
            "helper_say" => {
                let (helper, text) = (mine()?, args["text"].as_str().unwrap_or_default().trim());
                if text.is_empty() {
                    bail!("say something");
                }
                self.say(&helper.view().id, Said { text: text.into(), by: Some(me.id.clone()), ..Default::default() }, false)?;
                Ok("It has your message. Its answer comes to you by itself.".into())
            }
            "helper_take" => {
                let helper = mine()?;
                if me.mode == Mode::Plan {
                    bail!("you may only read in this turn, so nothing can be brought over");
                }
                if busy(&helper.view()) {
                    bail!("it is still at work; take its changes when it is done");
                }
                tokio::task::spawn_blocking(move || take(&me, &helper)).await?
            }
            "helper_stop" => {
                let helper = mine()?;
                let it = helper.view();
                // It knows, so it need not hear of it.
                helper.waiting.lock().unwrap().told = it.turns;
                self.stop(&it.id)?;
                Ok("Stopped.".into())
            }
            _ => bail!("there is no tool named {name}"),
        }
    }

    /// What waits for the person takes as long as they need. It is answered here when that is soon, else as a message.
    async fn soon(self: &Arc<Self>, open: &Arc<Open>, what: String, work: impl Future<Output = anyhow::Result<String>> + Send + 'static) -> anyhow::Result<String> {
        let (tx, rx) = oneshot::channel();
        open.edit(|t| t.waits.push(what.clone()));
        let (me, there, about) = (Arc::clone(self), Arc::clone(open), what.clone());
        tokio::spawn(async move {
            let done = work.await;
            there.edit(|t| {
                if let Some(at) = t.waits.iter().position(|w| *w == about) {
                    t.waits.remove(at);
                }
            });
            if let Err(done) = tx.send(done) {
                let stopped = done.as_ref().err().and_then(|e| e.downcast_ref::<AdminError>()) == Some(&AdminError::Cancelled);
                let text = match done {
                    Ok(text) => format!("You asked for {about}. It is done:\n{text}"),
                    Err(err) => format!("You asked for {about}. It was not done: {err:#}"),
                };
                me.hear(&there, Said { text, by: Some(TASKMASTER.into()), ..Default::default() }, stopped);
            }
        });
        match tokio::time::timeout(PATIENCE, rx).await {
            Ok(done) => done.context("it was given up")?,
            Err(_) => Ok(format!("Nothing yet about {what}: the person has not answered, or it still runs. Go on with something else, or end your turn. The outcome comes to you by itself as a message. Do not ask again.")),
        }
    }

    /// Taskmaster was closed while the agent waited for the person. The question is gone with it.
    pub(super) fn never_answered(self: &Arc<Self>, open: &Arc<Open>) {
        let waits = open.edit(|t| std::mem::take(&mut t.waits));
        // A turn that was cut off begins again only when the person says so, and the agent sees then that it has no answer.
        if open.view().state == State::Stopped {
            return;
        }
        let text = format!("Taskmaster was closed before {} was answered or done. Look whether it is still needed, and ask again if it is.", waits.join(" and "));
        self.hear(open, Said { text, by: Some(TASKMASTER.into()), ..Default::default() }, false);
    }

    /// Show the question where the thread is shown, and call the person over when nobody looks at it.
    pub(super) fn follow_admin(self: &Arc<Self>) {
        let Ok(hand) = tokio::runtime::Handle::try_current() else { return };
        let (me, mut events) = (Arc::downgrade(self), self.admin.subscribe());
        hand.spawn(async move {
            while let Ok(event) = events.recv().await {
                let Some(me) = me.upgrade() else { return };
                let whose = match &event {
                    AdminEvent::Waiting { view } => &view.owner,
                    AdminEvent::Taken { owner, .. } | AdminEvent::Resolved { owner, .. } => owner,
                };
                let Some(open) = whose.strip_prefix("code:").and_then(|id| me.get(id)) else { continue };
                me.tell(&open);
                match event {
                    AdminEvent::Waiting { view } if open.frames.receiver_count() == 0 => {
                        let what = view.secret_label.filter(|_| view.command.is_empty()).map_or_else(|| if view.kind == PendingKind::Outside { format!("May I run this? {}", view.command) } else { format!("{} (as administrator, or with a secret)", view.command) }, |label| format!("It needs {label}"));
                        open.call_over(&open.view(), "needs", Some(&what));
                    }
                    AdminEvent::Waiting { .. } => {}
                    _ => crate::phone_notes::feed().clear(open.tag()),
                }
            }
        });
    }

    async fn engines_text(&self, me: &Thread) -> String {
        let Some(door) = self.door.get() else { return "Only your own engine is known.".into() };
        let all = (door.engines)().await;
        let lines: Vec<String> = all
            .iter()
            .filter(|e| e.installed)
            .map(|e| {
                let models: Vec<String> = e.models.iter().take(40).map(|m| if m.default { format!("{} (its own choice)", m.id) } else { m.id.clone() }).collect();
                let own = if tm_harness::canonical_name(&e.id) == me.engine { ", which is yours" } else { "" };
                format!("{} — {}{own}. Models: {}", e.id, e.name, if models.is_empty() { "not known; leave the model out".into() } else { models.join(", ") })
            })
            .collect();
        if lines.is_empty() { "No engine is installed.".into() } else { lines.join("\n") }
    }

    /// The threads that work for this one.
    pub fn helpers(&self, id: &str) -> Vec<Arc<Open>> {
        let mut all: Vec<(String, Arc<Open>)> = self.open.lock().unwrap().values().filter_map(|t| {
            let view = t.view();
            (view.parent.as_deref() == Some(id)).then(|| (view.made, Arc::clone(t)))
        }).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all.into_iter().map(|(_, t)| t).collect()
    }

    async fn delegate(self: &Arc<Self>, open: &Arc<Open>, me: &Thread, ask: Delegate) -> anyhow::Result<String> {
        if ask.task.trim().is_empty() {
            bail!("say what the helper should do");
        }
        if me.mode == Mode::Plan && ask.place != Place::ReadOnly {
            bail!("you may only read in this turn, so a helper may only read too: use place read_only");
        }
        if self.helpers(&me.id).iter().filter(|h| busy(&h.view())).count() >= AT_ONCE {
            bail!("{AT_ONCE} helpers are at work already. Wait for one of them");
        }
        let engine = match ask.engine.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
            Some(name) => tm_harness::canonical_name(name).to_string(),
            None => me.engine.clone(),
        };
        let own = engine == me.engine;
        let model = ask.model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
        if let Some(door) = self.door.get().filter(|_| !own || model.is_some()) {
            let all = (door.engines)().await;
            let Some(report) = all.iter().find(|e| e.installed && tm_harness::canonical_name(&e.id) == engine) else { bail!("{engine} is not installed here. These are:\n{}", self.engines_text(me).await) };
            if let Some(model) = &model
                && !report.models.is_empty()
                && !report.models.iter().any(|m| m.id == *model)
            {
                bail!("{engine} has no model {model}. It has: {}", report.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", "));
            }
        }
        let title = ask.title.map(|t| t.trim().chars().take(80).collect::<String>()).filter(|t| !t.is_empty());
        let new = New {
            project: me.project.clone(),
            text: title.unwrap_or_else(|| ask.task.clone()),
            engine,
            model: model.or_else(|| own.then(|| me.model.clone()).flatten()),
            effort: ask.effort.filter(|e| !e.trim().is_empty()).or_else(|| own.then(|| me.effort.clone()).flatten()),
            mode: if ask.place == Place::ReadOnly { Mode::Plan } else { me.mode },
            own_branch: ask.place == Place::OwnBranch,
            from: me.branch.clone(),
            parent: Some(me.id.clone()),
            ..Default::default()
        };
        let (threads, from) = (Arc::clone(self), me.clone());
        let (helper, same) = tokio::task::spawn_blocking(move || {
            let helper = threads.make(new)?;
            let same = helper.view().cwd == from.cwd || same_files(&from, &helper.view()).inspect_err(|err| eprintln!("taskmaster: a helper starts from the last commit: {err:#}")).is_ok();
            anyhow::Ok((helper, same))
        })
        .await??;
        let it = helper.view();
        open.write(json!({ "kind": "helper", "id": it.id, "title": it.title, "engine": it.engine, "model": it.model, "mode": it.mode, "branch": it.branch }));
        self.say(&it.id, Said { text: ask.task, by: Some(me.id.clone()), ..Default::default() }, false)?;
        let place = match ask.place {
            Place::ReadOnly => "It reads and reports.",
            Place::OwnBranch if same => "It works in its own copy of the files as they are now. When it is done, helper_take brings its changes here.",
            Place::OwnBranch => "It works in its own copy, from the last commit: what is not committed here is not there. When it is done, helper_take brings its changes here.",
            Place::ThisFolder => "It begins when your turn is over, so end your turn when your own part is done.",
        };
        Ok(format!("Helper {} has begun. {place} Its report comes to you by itself.", it.id))
    }

    async fn result(&self, open: &Open, helper: &Open) -> anyhow::Result<String> {
        let wait = {
            let mut waiting = helper.waiting.lock().unwrap();
            let it = helper.view();
            if !busy(&it) {
                // Read now, so it need not come as a message too.
                waiting.told = it.turns;
                open.edit(|t| t.queue.retain(|s| s.by.as_deref() != Some(&it.id)));
                return Ok(helper.report());
            }
            let (tx, rx) = oneshot::channel();
            waiting.on.push(tx);
            rx
        };
        match tokio::time::timeout(PATIENCE, wait).await {
            Ok(Ok(report)) => Ok(report),
            _ => {
                let it = helper.view();
                let hint = if it.cwd == open.view().cwd && it.mode != Mode::Plan { "It can only begin when your turn is over. End your turn." } else { "Go on with something else, or end your turn: its report comes to you by itself." };
                Ok(format!("{}. {hint}", helper_line(&it)))
            }
        }
    }

    /// A turn that another agent asked for is over. It hears how it went: now if it waits, else as a message.
    pub(super) fn hand_back(self: &Arc<Self>, helper: &Open) {
        let it = helper.view();
        let Some(parent) = it.parent.as_deref().and_then(|p| self.get(p)) else { return };
        let report = helper.report();
        {
            let mut waiting = helper.waiting.lock().unwrap();
            let mut heard = waiting.told == it.turns;
            for tx in std::mem::take(&mut waiting.on) {
                heard |= tx.send(report.clone()).is_ok();
            }
            waiting.told = it.turns;
            if heard {
                return;
            }
        }
        self.hear(&parent, Said { text: report, by: Some(it.id), ..Default::default() }, it.state == State::Stopped);
    }

    /// A message from Taskmaster itself. It starts a turn, except in a thread the person stopped or that failed: there it
    /// waits for them. `quiet` ones are not even kept there.
    pub(super) fn hear(self: &Arc<Self>, open: &Arc<Open>, said: Said, quiet: bool) {
        let mut gear = open.gear.lock().unwrap();
        let parked = gear.halt || matches!(open.view().state, State::Stopped | State::Failed) || tokio::runtime::Handle::try_current().is_err();
        if parked && quiet {
            return;
        }
        open.edit(|t| {
            t.queue.push(said);
            t.changed = crate::time::rfc3339_now();
        });
        if !parked {
            gear.fresh = true;
            if !std::mem::replace(&mut gear.busy, true) {
                let (me, open) = (Arc::clone(self), Arc::clone(open));
                tokio::spawn(async move { me.drive(open).await });
            }
        }
        drop(gear);
        self.tell(open);
    }
}

/// Whether it has something to do. One that was just made has not begun, but will.
pub(super) fn busy(t: &Thread) -> bool {
    matches!(t.state, State::Working | State::Asking) || (t.state == State::Idle && (t.turns == 0 || !t.queue.is_empty()))
}

impl Open {
    /// What the last turn came to, for the agent that asked for it.
    fn report(&self) -> String {
        let it = self.view();
        let log = self.log();
        let turn = json!(it.turns);
        let entries: Vec<&Value> = log.entries.iter().rev().take_while(|e| e["turn"] == turn).filter(|e| e["under"].is_null()).collect();
        // The words after the last step are its answer. Those before it were said along the way.
        let mut words: Vec<&str> = entries.iter().filter(|e| e["kind"] != "end").take_while(|e| e["kind"] != "tool").filter(|e| e["kind"] == "text").filter_map(|e| e["text"].as_str()).collect();
        if words.is_empty() {
            words = entries.iter().find(|e| e["kind"] == "text").and_then(|e| e["text"].as_str()).into_iter().collect();
        }
        words.reverse();
        let mut said = words.concat();
        if let Some((at, _)) = said.char_indices().nth(REPORT) {
            said.truncate(at);
            said.push_str("\n… (cut)");
        }
        let end = entries.iter().find(|e| e["kind"] == "end");
        let why = end.and_then(|e| e["limit"]["text"].as_str().or(e["text"].as_str())).unwrap_or_default();
        let mut out = match it.state {
            State::Failed => format!("It failed: {why}\n\n{said}"),
            State::Stopped => format!("It was stopped before it was done.\n\n{said}"),
            _ if said.is_empty() => "It ended without a word.".into(),
            _ => said,
        };
        let files: Vec<&Value> = end.and_then(|e| e["files"].as_array()).into_iter().flatten().filter(|f| f["theirs"] != true).collect();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().take(40).map(|f| format!("{} (+{} −{})", f["path"].as_str().unwrap_or_default(), f["added"], f["removed"])).collect();
            out.push_str(&format!("\n\nChanged {}: {}{}", if it.branch.is_some() { "in its own copy" } else { "in this folder" }, names.join(", "), if files.len() > 40 { " and more" } else { "" }));
            if it.branch.is_some() {
                out.push_str(". helper_take brings this over.");
            }
        }
        out.trim().to_string()
    }
}

/// What the agent reads. The entry in the log keeps the plain words, for the person.
pub(super) fn framed(thread: &Thread, said: &Said, from: Option<&Thread>) -> String {
    let (text, Some(from)) = (&said.text, from) else {
        return if said.by.is_some() { format!("(From Taskmaster, not from the person.)\n{}", said.text) } else { said.text.clone() };
    };
    if thread.parent.as_deref() != Some(&from.id) {
        return format!("(From Taskmaster, not from the person: your helper “{}”, id {}, reports.)\n{text}", from.title, from.id);
    }
    if thread.turns > 1 {
        return format!("(From the agent you help.)\n{text}");
    }
    let place = match (thread.mode, &thread.branch) {
        (Mode::Plan, _) => " You only read. Answer what is asked; no plan is needed unless the task asks for one.",
        (_, Some(_)) => " You work in your own copy of the project, which nobody else changes. Leave your changes uncommitted.",
        _ => "",
    };
    format!(
        "You are a helper. The agent of the thread “{}” gave you the task below and gets your last message as the result. It does \
         not see your steps, so put everything it needs in that message: what you found or changed, with paths and line numbers, \
         what you checked and how that went. Do only this task. If something is unclear, choose, and say what you chose.{place}\n\nThe task:\n{text}",
        from.title
    )
}

/// Give a helper's fresh copy the files as they are in the folder of the agent that asked, uncommitted work included.
fn same_files(from: &Thread, helper: &Thread) -> anyhow::Result<()> {
    let now = checkpoints::capture(&from.cwd, &helper.id, 0)?.context("the folder could not be saved")?;
    let top = git::repo_root(&helper.cwd).context("the copy is not a git repository")?;
    git::git(&top, &["read-tree", "-u", "--reset", &now])?;
    git::git(&top, &["reset", "-q"])?;
    Ok(())
}

/// Bring over what the helper changed since it began, or since the last time. All of it or nothing.
fn take(me: &Thread, helper: &Arc<Open>) -> anyhow::Result<String> {
    let it = helper.view();
    if it.cwd == me.cwd || it.branch.is_none() {
        bail!("it has no copy of its own: what it changed is already here");
    }
    let since = if it.taken == 0 { checkpoints::turn_ref(&it.id, 1) } else { checkpoints::after_ref(&it.id, it.taken) };
    let now = checkpoints::after_ref(&it.id, it.turns);
    let files = work::files_between(&it.cwd, &since, &now);
    if files.is_empty() {
        return Ok("There is nothing to bring over.".into());
    }
    let mut args = vec!["--literal-pathspecs", "diff", "--binary", "--no-color", "--no-ext-diff", "--no-renames", &since, &now, "--"];
    args.extend(files.iter().map(|f| f.path.as_str()));
    // Bytes: a file need not be UTF-8.
    let patch = git::git_bytes(&it.cwd, &args)?;
    let at = helper.dir.join("take.patch");
    std::fs::write(&at, &patch)?;
    // The patch names files from the top of the repository, of which the project may be a folder.
    let top = git::repo_root(&me.cwd).context("this folder is not a git repository")?;
    let done = git::git(&top, &["apply", "--whitespace=nowarn", &at.display().to_string()]);
    let _ = std::fs::remove_file(&at);
    if let Err(err) = done {
        let mut patch = String::from_utf8_lossy(&patch).into_owned();
        if let Some((end, _)) = patch.char_indices().nth(2 * REPORT) {
            patch.truncate(end);
            patch.push_str("\n… (cut)");
        }
        bail!("Its changes do not fit the files as they are here now, so nothing was touched. {err:#}\nPut them in by hand. This is its diff:\n{patch}");
    }
    helper.edit(|t| t.taken = t.turns);
    let names: Vec<String> = files.iter().take(60).map(|f| format!("{} (+{} −{})", f.path, f.added, f.removed)).collect();
    Ok(format!("Here now, not committed: {}{}. Check that it works together with yours.", names.join(", "), if files.len() > 60 { " and more" } else { "" }))
}
