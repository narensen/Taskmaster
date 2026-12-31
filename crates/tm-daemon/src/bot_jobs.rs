//! Background bot jobs: the pieces that let a bot's chat stay responsive while its worker
//! runs.
//!
//! - **Milestones**: short checkpoints ("Opened mail.google.com", "Waiting on you: sign in")
//!   that the worker reports itself (`report_milestone`) or that are derived from its actions.
//!   Progress answers and the job card read these, never every click or token.
//! - **Ask**: a question sent mid-run is answered from the job's live state (status,
//!   milestones, recent actions, screen info) without touching the worker.
//! - **Steer**: an instruction queued for the running worker and delivered with its next
//!   Taskmaster tool result, so the run keeps its progress instead of restarting.
//!
//! Everything here is pure so it can be tested without a harness.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_MILESTONES: usize = 40;
pub const MAX_ASIDES: usize = 30;
const MAX_SAID: usize = 60;
const MAX_SAID_CHARS: usize = 2000;
const MAX_MILESTONE_CHARS: usize = 96;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Milestone {
    pub seq: usize,
    pub ts: u64,
    pub text: String,
    /// "progress" | "blocked" | "steer" | "done" | "failed" | "stopped"
    #[serde(default)]
    pub kind: String,
}

/// A question asked while the job ran, and the answer the chat side gave.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Aside {
    pub ts: u64,
    pub question: String,
    pub answer: String,
    /// "digest" (answered from live state, no model call) | "model"
    #[serde(default)]
    pub source: String,
}

/// A short message the bot left while it worked, in its own words.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Said {
    pub ts: u64,
    pub text: String,
}

/// What the bot said about the goal when it stopped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Verdict {
    pub met: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// An instruction sent to the running worker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteerNote {
    pub ts: u64,
    pub text: String,
    /// "queued" | "delivered" | "restarted" | "resumed" | "later" (waits for this job to end) | "next" (is the turn after it)
    #[serde(default)]
    pub state: String,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// Persisted recovery metadata for a bot job across daemon restarts and quota pauses.
/// Never stores secrets.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobRecoveryMeta {
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub recovery_attempts: u32,
    /// When it was last picked up after a restart.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub resumed_at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_have_sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tried_engines: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub quota_attempt: u32,
    /// Which computer this turn was given: `virtual` for the bot's own, `host` for the person's.
    /// Decided once, so a turn continued after a restart does not change screens.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub desktop: String,
}

impl JobRecoveryMeta {
    pub fn is_empty(&self) -> bool {
        self.recovery_attempts == 0
            && self.resumed_at == 0
            && !self.may_have_sent
            && self.project_path.is_none()
            && self.tried_engines.is_empty()
            && self.quota_attempt == 0
            && self.desktop.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobState {
    #[serde(default)]
    pub milestones: Vec<Milestone>,
    #[serde(default)]
    pub asides: Vec<Aside>,
    #[serde(default)]
    pub steers: Vec<SteerNote>,
    /// The person is away: the bot answers its own questions and goes on until the goal is reached.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub afk: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said: Vec<Said>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Verdict>,
    /// Sign-ins and captchas met while the person was away.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub walls: u32,
    /// Lessons the bot kept from this turn, by their id in the person's memory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learned: Vec<Learned>,
    /// Plain-text status line, recomputed whenever the session is read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status_line: String,
    /// Ids the app gave to the messages this job took, so one sent again after a lost answer is not taken twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "JobRecoveryMeta::is_empty")]
    pub recovery: JobRecoveryMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Learned {
    pub id: String,
    pub text: String,
}

const MAX_CLIENT_IDS: usize = 40;

impl JobState {
    pub fn took(&mut self, client_id: &str) {
        self.client_ids.push(client_id.chars().take(64).collect());
        let extra = self.client_ids.len().saturating_sub(MAX_CLIENT_IDS);
        self.client_ids.drain(..extra);
    }

    /// Add a checkpoint. Consecutive duplicates are dropped; returns the new one when added.
    pub fn push_milestone(&mut self, ts: u64, text: &str, kind: &str) -> Option<Milestone> {
        let text = clean_milestone(text)?;
        if self.milestones.last().is_some_and(|m| m.text == text) {
            return None;
        }
        let seq = self.milestones.last().map(|m| m.seq + 1).unwrap_or(1);
        let m = Milestone { seq, ts, text, kind: if kind.is_empty() { "progress".into() } else { kind.into() } };
        self.milestones.push(m.clone());
        if self.milestones.len() > MAX_MILESTONES {
            let drop = self.milestones.len() - MAX_MILESTONES;
            self.milestones.drain(..drop);
        }
        Some(m)
    }

    pub fn latest_milestone(&self) -> Option<&Milestone> {
        self.milestones.last()
    }

    /// The last thing that was reached. What was decided on the way is not a place it got to.
    pub fn got_to(&self) -> Option<&Milestone> {
        self.milestones.iter().rev().find(|m| m.kind != "steer" && !m.text.starts_with(WENT_ON))
    }

    pub fn push_said(&mut self, ts: u64, text: &str) {
        self.said.push(Said { ts, text: text.trim().chars().take(MAX_SAID_CHARS).collect() });
        let extra = self.said.len().saturating_sub(MAX_SAID);
        self.said.drain(..extra);
    }

    pub fn push_aside(&mut self, aside: Aside) {
        self.asides.push(aside);
        if self.asides.len() > MAX_ASIDES {
            let drop = self.asides.len() - MAX_ASIDES;
            self.asides.drain(..drop);
        }
    }

    pub fn queued_steers(&self) -> Vec<&SteerNote> {
        self.steers.iter().filter(|s| s.state == "queued").collect()
    }
}

fn clean_milestone(raw: &str) -> Option<String> {
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = one_line.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out: String = trimmed.chars().take(MAX_MILESTONE_CHARS).collect();
    if trimmed.chars().count() > MAX_MILESTONE_CHARS {
        out.push('…');
    }
    let mut chars = out.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().collect::<String>() + chars.as_str())
}

/// `https://www.mail.google.com/u/1/#inbox` -> `mail.google.com`.
pub fn url_host(url: &str) -> String {
    let no_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = no_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    host.trim_start_matches("www.").to_string()
}

/// The first `"quoted"` value in a step summary such as `open_url "https://x" [+screen]`.
fn quoted(summary: &str) -> Option<&str> {
    let start = summary.find('"')? + 1;
    let len = summary[start..].find('"')?;
    Some(&summary[start..start + len]).filter(|s| !s.trim().is_empty())
}

/// A checkpoint worth showing for one worker step, or `None` for routine clicks, typing,
/// screenshots and reads. `tool` is the normalized tool name, `summary` the step summary.
pub fn milestone_for_step(tool: &str, summary: &str) -> Option<String> {
    let verb = summary.split_whitespace().next().unwrap_or("");
    match (tool, verb) {
        (_, "open_url") => quoted(summary).map(|u| format!("Opened {}", url_host(u))),
        (_, "switch_app" | "open_app") => quoted(summary).map(|a| format!("Switched to {a}")),
        ("browser_batch", _) if summary.contains("[send]") => Some("Sent the message".into()),
        ("browser_batch", _) if summary.contains("open") || summary.contains("navigate") => {
            Some("Opened a page in the browser".into())
        }
        ("browser_download", _) => Some("Downloaded a file".into()),
        ("browser_upload", _) => Some("Uploaded a file".into()),
        ("doc_create_pptx" | "doc_create_docx" | "doc_create_xlsx", _) => Some(match quoted(summary) {
            Some(name) => format!("Created {name}"),
            None => "Created the document".into(),
        }),
        ("doc_edit_pptx" | "doc_edit_docx", _) => Some("Edited the document".into()),
        ("search_web" | "web_search", _) => Some("Searched the web".into()),
        ("web_fetch", _) => Some("Read a web page".into()),
        ("handoff_to_bot", _) => Some("Asked another bot for help".into()),
        ("t3_code_start", _) => Some("Gave T3 Code a new piece of work".into()),
        ("t3_code_send", _) => Some("Told T3 Code to go on".into()),
        ("t3_code_answer", _) => Some("Answered a question from T3 Code".into()),
        ("t3_code_stop", _) => Some("Stopped a T3 Code thread".into()),
        ("code_start", _) => Some("Started a new coding thread".into()),
        ("code_send", _) => Some("Told a coding thread to go on".into()),
        ("code_answer", _) => Some("Answered a question from a coding thread".into()),
        ("code_stop", _) => Some("Stopped a coding thread".into()),
        ("spawn_agent" | "spawn_agents", _) => Some("Started helper agents".into()),
        ("computer_files", _) => {
            let act = summary.split_whitespace().nth(1).unwrap_or("");
            match act {
                "mkdir" => Some(match quoted(summary) {
                    Some(dir) => format!("Created folder {dir}"),
                    None => "Created a folder".into(),
                }),
                "move" | "copy" | "write" | "save" => Some("Saved files".into()),
                _ => None,
            }
        }
        ("meet_join", _) => Some("Joined the meeting".into()),
        _ => None,
    }
}

/// What the worker is doing, in plain words, from its latest step summary.
pub fn humanize_action(tool: &str, summary: &str) -> String {
    let verb = summary.split_whitespace().next().unwrap_or("");
    match (tool, verb) {
        (_, "open_url") => match quoted(summary) {
            Some(u) => format!("opening {}", url_host(u)),
            None => "opening a page".into(),
        },
        (_, "click" | "click_text" | "double_click") => "clicking on the page".into(),
        (_, "type") => "typing".into(),
        (_, "press") => "pressing keys".into(),
        (_, "scroll") => "scrolling".into(),
        (_, "batch") => "running a short batch of actions".into(),
        (_, "switch_app" | "open_app" | "focus_window") => "switching windows".into(),
        (_, "wait") => "waiting for the page".into(),
        ("computer_screen" | "computer_inspect_point", _) => "looking at the screen".into(),
        (t, _) if t.starts_with("browser_") => "working in the browser".into(),
        ("search_web" | "web_search", _) => "searching the web".into(),
        ("web_fetch", _) => "reading a web page".into(),
        ("use_terminal", _) => "running a terminal command".into(),
        ("read_file", _) => "reading its notes".into(),
        (t, _) if t.starts_with("t3_code_") => "looking at T3 Code".into(),
        ("code_threads" | "code_read" | "code_start" | "code_send" | "code_answer" | "code_stop", _) => "working in Code".into(),
        (t, _) if t.starts_with("doc_") => "working on the document".into(),
        ("request_human_intervention", _) => "waiting on you".into(),
        _ => "working".into(),
    }
}

pub fn fmt_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// The live facts a status line or progress answer is built from.
#[derive(Debug, Clone, Default)]
pub struct JobView<'a> {
    pub status: &'a str,
    pub elapsed_secs: u64,
    pub action_count: usize,
    pub handoff_reason: Option<&'a str>,
    pub error: Option<&'a str>,
    /// Latest step as `(normalized tool, summary)`.
    pub last_step: Option<(&'a str, &'a str)>,
    pub screen_info: Option<&'a str>,
    /// Optional quota reset/retry time string shown on `"paused"` jobs.
    pub limit_reset: Option<&'a str>,
}

/// One plain-text line for the job card: no pills, no emoji.
pub fn status_line(view: &JobView<'_>) -> String {
    let actions = match view.action_count {
        0 => String::new(),
        1 => ", 1 action".into(),
        n => format!(", {n} actions"),
    };
    match view.status {
        "running" => format!("Working for {}{actions}", fmt_elapsed(view.elapsed_secs)),
        "paused" => match view.limit_reset.filter(|s| !s.trim().is_empty()) {
            Some(at) => format!("Paused: provider quota, retrying at {at}"),
            None => "Paused: provider quota".into(),
        },
        "needs_human" => format!("Waiting on you: {}", view.handoff_reason.unwrap_or("needs your input")),
        "done" => format!("Done in {}", fmt_elapsed(view.elapsed_secs)),
        "failed" => match view.error {
            Some(e) if !e.trim().is_empty() => {
                let short: String = e.trim().chars().take(90).collect();
                format!("Failed: {short}")
            }
            _ => "Failed".into(),
        },
        "cancelled" => "Stopped".into(),
        "interrupted" => "Interrupted".into(),
        other => other.to_string(),
    }
}

/// True for "progress?", "status", "what are you doing", "how far" and the like: questions
/// answered straight from live state, with no model call.
pub fn is_progress_question(q: &str) -> bool {
    let low = q.trim().to_ascii_lowercase();
    let low = low.trim_end_matches(['?', '!', '.']).trim();
    if low.is_empty() {
        return true;
    }
    const CUES: [&str; 22] = [
        "progress", "progresd", "status", "update", "what are you doing", "what r u doing", "wyd",
        "where are you", "how far", "how's it going", "hows it going", "how is it going", "eta",
        "done yet", "are you done", "still working", "what's happening", "whats happening",
        "what are you on", "what step", "stuck", "yo",
    ];
    CUES.iter().any(|c| {
        if c.len() <= 3 {
            low.split(|ch: char| !ch.is_alphanumeric()).any(|w| w == *c)
        } else {
            low.contains(c)
        }
    })
}

/// Answer a mid-run question from the job's live state. Never touches the worker.
pub fn digest_answer(view: &JobView<'_>, job: &JobState) -> String {
    let mut parts: Vec<String> = Vec::new();
    match view.status {
        "running" => {
            let mut lead = format!("Still working ({}", fmt_elapsed(view.elapsed_secs));
            if view.action_count > 0 {
                lead.push_str(&format!(", {} action{}", view.action_count, if view.action_count == 1 { "" } else { "s" }));
            }
            lead.push_str(").");
            parts.push(lead);
        }
        "needs_human" => parts.push(format!(
            "Paused and waiting on you: {}.",
            view.handoff_reason.unwrap_or("it needs your input").trim_end_matches('.')
        )),
        "paused" => parts.push(match view.limit_reset.filter(|s| !s.trim().is_empty()) {
            Some(at) => format!("Paused due to provider quota, retrying at {at}."),
            None => "Paused due to provider quota; ready to resume or switch provider.".into(),
        }),
        "done" => parts.push(format!("Finished in {}.", fmt_elapsed(view.elapsed_secs))),
        "failed" => parts.push(match view.error {
            Some(e) if !e.trim().is_empty() => format!("It stopped with an error: {}", e.trim()),
            _ => "It stopped with an error.".into(),
        }),
        "cancelled" => parts.push("It was stopped.".into()),
        "interrupted" => parts.push("It was interrupted before finishing. Say \"carry on\" to continue it.".into()),
        _ => {}
    }
    let recent: Vec<&Milestone> = job.milestones.iter().rev().take(3).collect();
    if let Some(latest) = recent.first() {
        parts.push(format!("Latest checkpoint: {}.", latest.text.trim_end_matches('.')));
        if recent.len() > 1 {
            let earlier: Vec<&str> = recent[1..].iter().rev().map(|m| m.text.as_str()).collect();
            parts.push(format!("Before that: {}.", earlier.join(", then ")));
        }
    } else if view.status == "running" {
        parts.push("No checkpoints yet.".into());
    }
    if view.status == "running"
        && let Some((tool, summary)) = view.last_step
    {
        parts.push(format!("Right now it's {}.", humanize_action(tool, summary)));
    }
    let queued = job.queued_steers();
    if let Some(last) = queued.last() {
        parts.push(format!("Your steer \"{}\" goes in with its next step.", last.text));
    }
    parts.join(" ")
}

/// Prompt for a free-form mid-run question, answered by a small model call from the same
/// live facts. The worker never sees it.
pub fn ask_prompt(task: &str, question: &str, view: &JobView<'_>, job: &JobState, recent_actions: &[String]) -> String {
    let milestones: Vec<String> = job.milestones.iter().rev().take(8).rev().map(|m| format!("- {}", m.text)).collect();
    let actions: Vec<String> = recent_actions.iter().map(|a| format!("- {a}")).collect();
    format!(
        "You are the chat side of a background assistant. A worker is doing the task below on the user's computer; you only report on it.\n\
         Answer the user's question in at most three short sentences, from the facts below only. If the facts don't say, say you can't tell yet. Don't claim to take any action, and don't mention tools.\n\n\
         Task: {task}\n\
         Status: {}\n\
         Checkpoints:\n{}\n\
         Recent actions:\n{}\n\
         Screen: {}\n\n\
         User question: {question}",
        status_line(view),
        if milestones.is_empty() { "- none yet".to_string() } else { milestones.join("\n") },
        if actions.is_empty() { "- none yet".to_string() } else { actions.join("\n") },
        view.screen_info.unwrap_or("not captured"),
    )
}

/// Who the bot is while someone talks to it and its worker goes on.
pub fn talk_system(bot: &str) -> String {
    format!(
        "You are {bot}, in a live spoken conversation with the user. In the background you are also busy with a task on their computer. \
         Talk like a warm, quick-witted friend: answer what was just said in one or two short natural sentences, as spoken, with no markdown. \
         It may have nothing to do with the task; then don't bring the task up. \
         When asked about the task, use only the facts below; if they don't tell, say you can't tell yet. \
         If you don't know something, say so. Never say that you will do, check, send or change anything, or that you did something the facts don't show."
    )
}

/// What the bot knows while it talks: its work, and the last things said.
pub fn talk_facts(task: &str, view: &JobView<'_>, job: &JobState, recent_actions: &[String], before: Option<(&str, &str)>) -> String {
    let clip = |text: &str, n: usize| text.chars().take(n).collect::<String>();
    let list = |items: Vec<String>| if items.is_empty() { "- none yet".to_string() } else { items.join("\n") };
    let later: Vec<String> = job.steers.iter().filter(|n| n.state == "later").map(|n| clip(&n.text, 160)).collect();
    let mut said: Vec<(u64, String)> = job.asides.iter().map(|a| (a.ts, format!("User: {}\nYou: {}", clip(&a.question, 300), clip(&a.answer, 300)))).collect();
    said.extend(job.steers.iter().map(|n| (n.ts, {
        let state = if n.state == "later" { "Okay, right after this. (Not started yet)" } else { "Okay, I passed that on. (The task includes this now)" };
        format!("User: {}\nYou: {state}", clip(&n.text, 300))
    })));
    said.sort_by_key(|(ts, _)| *ts);
    let mut talk: Vec<String> = before.iter().map(|(asked, reply)| format!("User: {}\nYou: {}", clip(asked, 300), clip(reply, 500))).collect();
    talk.push(format!("User: {}\nYou: On it.", clip(task, 600)));
    talk.extend(said.iter().rev().take(6).rev().map(|(_, t)| t.clone()));
    format!(
        "Task: {}\nStatus: {}\nCheckpoints:\n{}\nRecent actions:\n{}\nAsked for after this task, not started: {}\n\nThe conversation so far:\n{}",
        clip(task, 600),
        status_line(view),
        list(job.milestones.iter().rev().take(8).rev().map(|m| format!("- {}", m.text)).collect()),
        list(recent_actions.iter().map(|a| format!("- {}", clip(a, 160))).collect()),
        if later.is_empty() { "nothing".to_string() } else { later.join("; ") },
        talk.join("\n"),
    )
}

/// The talking side has no hands, so a sentence that promises something is left out.
pub fn without_promises(reply: &str) -> String {
    const PROMISES: [&str; 6] = ["i'll ", "i will ", "let me ", "i'm going to ", "i can do that", "give me a "];
    const HARMLESS: [&str; 4] = ["i'll be ", "let me know", "i will be ", "let me think"];
    let mut kept = String::new();
    for sentence in reply.split_inclusive(['.', '!', '?']) {
        let low = sentence.to_lowercase().replace('’', "'");
        if PROMISES.iter().any(|p| low.contains(p)) && !HARMLESS.iter().any(|h| low.contains(h)) {
            continue;
        }
        kept.push_str(sentence);
    }
    kept.trim().to_string()
}

/// How a note begins that came from another bot and not from the person.
pub const FROM_A_BOT: &str = "[from another bot] ";
/// How a milestone begins that says what AFK Mode answered for the person.
pub const WENT_ON: &str = "Went on while you were away: ";

/// Append queued steers to an MCP tool result so the worker reads them on its next step.
pub fn inject_steers(result: &mut Value, steers: &[String]) {
    if steers.is_empty() {
        return;
    }
    let (heard, said): (Vec<&str>, Vec<&str>) = steers.iter().map(String::as_str).partition(|s| s.starts_with(FROM_A_BOT));
    let mut parts: Vec<String> = Vec::new();
    if !said.is_empty() {
        parts.push(format!(
            "USER STEER (sent while you were working; follow it from your next step, keep the progress you already made, don't restart): {}",
            said.join(" | ")
        ));
    }
    if !heard.is_empty() {
        parts.push(format!("NOTE (information for the work you are doing, not an order from the person; keep going): {}", heard.join(" | ")));
    }
    let text = parts.join("\n");
    match result.get_mut("content").and_then(Value::as_array_mut) {
        Some(content) => content.push(json!({ "type": "text", "text": text })),
        None => {
            if let Some(obj) = result.as_object_mut() {
                obj.insert("content".into(), json!([{ "type": "text", "text": text }]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_that_talks_never_promises_what_nobody_will_do() {
        assert_eq!(without_promises("Rust is a fine first language. I'll look up a course for you."), "Rust is a fine first language.");
        assert_eq!(without_promises("Let me know how it goes!"), "Let me know how it goes!");
        assert_eq!(without_promises("I’ll send it now."), "");
        let mut job = JobState::default();
        job.push_aside(Aside { ts: 5, question: "do you like jazz".into(), answer: "I do.".into(), source: String::new() });
        job.steers.push(SteerNote { ts: 3, text: "with breakfast".into(), state: "delivered".into() });
        let view = JobView { status: "running", elapsed_secs: 5, action_count: 0, handoff_reason: None, error: None, last_step: None, screen_info: None, limit_reset: None };
        let facts = talk_facts("Find a hotel", &view, &job, &[], Some(("hi", "Hello!")));
        let at = |t: &str| facts.find(t).unwrap_or_else(|| panic!("{t} is missing: {facts}"));
        assert!(at("Hello!") < at("On it.") && at("On it.") < at("with breakfast") && at("with breakfast") < at("jazz"));
    }

    #[test]
    fn milestones_are_deduped_capped_and_cleaned() {
        let mut job = JobState::default();
        assert!(job.push_milestone(1, "  logged   in. ", "").is_some());
        assert!(job.push_milestone(2, "Logged in", "").is_none(), "consecutive duplicate dropped");
        assert_eq!(job.latest_milestone().unwrap().text, "Logged in");
        assert_eq!(job.latest_milestone().unwrap().kind, "progress");
        assert!(job.push_milestone(3, "", "").is_none());
        for i in 0..100 {
            job.push_milestone(10 + i, &format!("step {i}"), "progress");
        }
        assert_eq!(job.milestones.len(), MAX_MILESTONES);
        assert_eq!(job.latest_milestone().unwrap().text, "Step 99");
        let long = "x".repeat(400);
        let m = job.push_milestone(999, &long, "progress").unwrap();
        assert!(m.text.chars().count() <= MAX_MILESTONE_CHARS + 1);
    }

    #[test]
    fn steps_map_to_milestones_only_when_meaningful() {
        assert_eq!(
            milestone_for_step("computer_act", "open_url \"https://www.classroom.google.com/u/1/\" [+screen]").as_deref(),
            Some("Opened classroom.google.com")
        );
        assert_eq!(milestone_for_step("computer_act", "switch_app \"chrome\"").as_deref(), Some("Switched to chrome"));
        assert_eq!(milestone_for_step("browser_batch", "browser_batch (3: fill->click->wait) [send]").as_deref(), Some("Sent the message"));
        assert_eq!(milestone_for_step("computer_files", "computer_files mkdir \"IPR PPTs\"").as_deref(), Some("Created folder IPR PPTs"));
        assert_eq!(milestone_for_step("computer_act", "click (478, 651) [+screen]"), None);
        assert_eq!(milestone_for_step("computer_act", "type \"secret text\" +Enter"), None, "typed text never becomes a milestone");
        assert_eq!(milestone_for_step("computer_screen", "computer_screen"), None);
        assert_eq!(milestone_for_step("read_file", "read_file"), None);
    }

    #[test]
    fn status_line_is_plain_text_per_state() {
        let mut v = JobView { status: "running", elapsed_secs: 134, action_count: 18, ..Default::default() };
        assert_eq!(status_line(&v), "Working for 2m 14s, 18 actions");
        v.status = "needs_human";
        v.handoff_reason = Some("Sign in to Google");
        assert_eq!(status_line(&v), "Waiting on you: Sign in to Google");
        v.status = "done";
        assert_eq!(status_line(&v), "Done in 2m 14s");
        v.status = "cancelled";
        assert_eq!(status_line(&v), "Stopped");
        v.status = "failed";
        v.error = Some("Stopped because permission was denied for call_mcp_tool.");
        assert!(status_line(&v).starts_with("Failed: Stopped because permission"));
    }

    #[test]
    fn progress_questions_are_recognized() {
        for q in ["progress?", "Progresd", "yo?", "what are you doing rn?", "status", "how far are you", "ETA?", ""] {
            assert!(is_progress_question(q), "{q:?}");
        }
        for q in ["which account did you pick?", "did it find the IPR folder", "you know what, use my other email"] {
            assert!(!is_progress_question(q), "{q:?}");
        }
    }

    #[test]
    fn digest_answer_uses_milestones_and_current_action() {
        let mut job = JobState::default();
        job.push_milestone(1, "Opened mail.google.com", "progress");
        job.push_milestone(2, "Searched the web", "progress");
        job.push_milestone(3, "Opened classroom.google.com", "progress");
        job.steers.push(SteerNote { ts: 4, text: "use the /u/1 account".into(), state: "queued".into() });
        let v = JobView {
            status: "running",
            elapsed_secs: 87,
            action_count: 15,
            last_step: Some(("computer_act", "click (300, 500) [+screen]")),
            ..Default::default()
        };
        let a = digest_answer(&v, &job);
        assert!(a.starts_with("Still working (1m 27s, 15 actions)."), "{a}");
        assert!(a.contains("Latest checkpoint: Opened classroom.google.com."), "{a}");
        assert!(a.contains("Before that: Opened mail.google.com, then Searched the web."), "{a}");
        assert!(a.contains("Right now it's clicking on the page."), "{a}");
        assert!(a.contains("use the /u/1 account"), "{a}");

        let waiting = JobView { status: "needs_human", handoff_reason: Some("Pick the Google account"), ..Default::default() };
        assert!(digest_answer(&waiting, &JobState::default()).starts_with("Paused and waiting on you: Pick the Google account."));
    }

    #[test]
    fn steers_are_appended_to_tool_results() {
        let mut r = json!({ "content": [{ "type": "text", "text": "clicked" }], "isError": false });
        inject_steers(&mut r, &["stop after the first PDF".into()]);
        let content = r["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert!(content[1]["text"].as_str().unwrap().contains("stop after the first PDF"));
        let mut bare = json!({});
        inject_steers(&mut bare, &["x".into()]);
        assert!(bare["content"][0]["text"].as_str().unwrap().contains("USER STEER"));
        let mut untouched = json!({ "content": [] });
        inject_steers(&mut untouched, &[]);
        assert!(untouched["content"].as_array().unwrap().is_empty());
    }

    #[test]
    fn url_host_strips_scheme_www_and_path() {
        assert_eq!(url_host("https://www.linkedin.com/messaging/"), "linkedin.com");
        assert_eq!(url_host("mail.google.com/u/1#inbox"), "mail.google.com");

        let paused = JobView {
            status: "paused",
            limit_reset: Some("in 2m"),
            ..Default::default()
        };
        assert_eq!(status_line(&paused), "Paused: provider quota, retrying at in 2m");
        assert!(digest_answer(&paused, &JobState::default()).contains("Paused due to provider quota, retrying at in 2m"));
    }
}
