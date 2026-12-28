//! A phone call with a bot.
//!
//! Two sides share a call. The **talker** is the small local model: it has no tools, it answers at once and it never
//! stops talking. The **worker** is the bot itself: whatever the person asks for goes to it in their own words and it
//! gets on with it behind the talk. What it finishes, or needs to know, is said in the same call.
//!
//! The phone rings by itself when a note asks for it (`phone_notes`). Once the person picks up:
//!
//! ```text
//! POST /api/phone/call {session, start: true, open?}               what the bot says first
//! POST /api/phone/call {session, n, question?, pending?, told?, audio_base64|text}   one thing the person said
//! POST /api/phone/call {session, listen: true, told?}              waits until the worker has something to say
//! -> {heard, say, question, pending, options, settled, working, news, end, phone}
//! ```
//!
//! Talk is a call the person starts: its `session` is any name that begins with `talk:`, and `bot` says who it is with.
//! It goes on in the bot's one chat, and it may begin with no work at all.
//!
//! `n` counts the person's turns. A phone that lost the line asks for the same one again and gets the same answer,
//! so nothing that was asked for is done twice.
//!
//! `news` names what the worker said, and the phone gives it back in `told` once it was heard. The words are heard by
//! Cohere Transcribe on this computer. A payment, a sign-in or a secret is never settled in a call, and an approval
//! only by a clear yes or no: the code that asked for it takes anything but a no as a go.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::call_clock::{self, Clock};
use super::{App, Reply, fail, ok, ops};
use crate::computer_team::{ComputerSession, HumanHandoff, SaidMidRun, SteerOutcome};
use crate::notify::{plain_text, trim_readable};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CallBody {
    /// Empty for a call that only tries it out.
    session: String,
    /// Who a talk is with.
    bot: String,
    start: bool,
    /// Which turn of the person this is. 0 from an app that does not ask twice.
    n: u64,
    /// This phone sets alarms and timers when a call asks for one.
    clock: bool,
    /// Why the phone used its own voice for what was said last.
    spare: String,
    /// Wait for the worker to have something to say.
    listen: bool,
    /// The worker's news the phone has spoken.
    told: Vec<String>,
    /// The bot's message, when it called to tell something.
    open: String,
    text: String,
    audio_base64: String,
    question: String,
    pending: Option<Pending>,
}

/// Words that were no clear yes or no to an approval. The worker reads them once it has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pending {
    kind: String,
    words: String,
}

#[derive(Default, Serialize)]
struct Turn {
    heard: String,
    say: String,
    question: String,
    pending: Option<Pending>,
    options: Vec<String>,
    settled: bool,
    /// The worker is busy with something the person will want to hear about.
    working: bool,
    news: String,
    end: bool,
    /// Something only the phone can do: an alarm or a timer.
    #[serde(skip_serializing_if = "Option::is_none")]
    phone: Option<Value>,
}

const MISSED: &str = "Sorry, I didn’t catch that.";
/// How the check of a result begins when it does not hold.
const NOT_DONE: &str = "I checked, and this is not done:";
const ON_IT: [&str; 4] = ["On it.", "Sure, I’m doing that now.", "Okay, starting on that.", "Alright, I’m on it."];
const GOING_ON: [&str; 3] = ["Perfect, I’ll carry on.", "Great, that’s all I needed.", "Good, then I’ll go on."];

/// One call, from picking up to an hour after its last word.
#[derive(Clone)]
struct Live {
    /// The work this call is about now.
    at: String,
    talk: Vec<(bool, String)>,
    /// What needs no more telling: "end:{session}", "ask:{handoff}", "paused:{session}".
    told: HashSet<String>,
    /// The beginning of a sentence the person broke off.
    held: String,
    acks: usize,
    last: Instant,
    /// The bot of a talk the person started. Empty when the bot called.
    bot: String,
    /// The turn that came last, and its answer once there is one.
    turn: (u64, Option<Value>),
}

static LIVE: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(Mutex::default);

impl Live {
    fn new(at: String) -> Self {
        Self { at, talk: Vec::new(), told: HashSet::new(), held: String::new(), acks: 0, last: Instant::now(), bot: String::new(), turn: (0, None) }
    }

    fn said(&mut self, person: bool, words: &str) {
        if !words.is_empty() {
            self.talk.push((person, words.chars().take(500).collect()));
            let over = self.talk.len().saturating_sub(16);
            self.talk.drain(..over);
        }
        self.last = Instant::now();
    }

    fn last_say(&self) -> &str {
        self.talk.iter().rev().find(|(person, _)| !person).map(|(_, w)| w.as_str()).unwrap_or_default()
    }

    fn one_of(&mut self, all: &[&str]) -> String {
        self.acks += 1;
        all[(self.acks - 1) % all.len()].to_string()
    }
}

/// Changes what is known of a call. `None` when it did not begin on this daemon.
fn with<T>(call: &str, change: impl FnOnce(&mut Live) -> T) -> Option<T> {
    LIVE.lock().unwrap().get_mut(call).map(change)
}

fn norm(text: &str) -> String {
    let flat: String = text.to_lowercase().replace(['’', '\''], "").chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every word is one of `known`, so nothing else was said along with it.
fn only_of(n: &str, known: &[&str]) -> bool {
    !n.is_empty() && n.split(' ').all(|w| known.contains(&w))
}

/// "Yes, that is right", "okay, go ahead with that". A "yes, but …" is not a yes.
fn is_yes(n: &str) -> bool {
    const SURE: [&str; 17] = ["yes", "yeah", "yep", "yup", "sure", "ok", "okay", "right", "correct", "exactly", "perfect", "great", "good", "fine", "absolutely", "definitely", "confirm"];
    const ALONG: [&str; 18] = ["that", "thats", "is", "it", "its", "this", "please", "go", "ahead", "with", "do", "of", "course", "sounds", "all", "very", "thanks", "just"];
    let asks = n.starts_with("is ");
    let clear = n.split(' ').any(|w| SURE.contains(&w)) || ["go ahead", "do it", "do that", "please do", "of course", "go with that", "go with it"].iter().any(|w| has_words(n, w));
    clear && !asks && only_of(n, &[&SURE[..], &ALONG[..]].concat())
}

/// "No, that is wrong", "don't do that". A "no, that's right" is neither.
fn is_no(n: &str) -> bool {
    const NOT: [&str; 6] = ["no", "nope", "nah", "not", "dont", "wrong"];
    const ALONG: [&str; 13] = ["that", "thats", "is", "it", "its", "this", "do", "please", "thanks", "thank", "you", "one", "the"];
    let turned = has_words(n, "not") && has_words(n, "wrong");
    let not_right = ["not right", "not correct", "isnt right"].iter().any(|w| n.ends_with(w)) && only_of(n, &["no", "that", "thats", "is", "isnt", "it", "its", "not", "right", "correct"]);
    n == "no wait" || not_right || (!turned && !n.starts_with("is ") && n.split(' ').any(|w| NOT.contains(&w)) && only_of(n, &[&NOT[..], &ALONG[..]].concat()))
}

fn is_bye(n: &str) -> bool {
    let short = n.split(' ').count() <= 7;
    let leaves = ["bye", "goodbye", "talk later", "talk to you later", "hang up", "end the call", "gotta go", "have to go", "see you"].iter().any(|w| has_words(n, w));
    (short && leaves && !["dont", "not", "tell", "say", "write", "send"].iter().any(|w| has_words(n, w)))
        || matches!(n, "thats all" | "thats it" | "no thats all" | "no thats it" | "nothing" | "nothing else" | "no nothing" | "im good" | "no im good" | "all good thanks" | "no thanks" | "no thank you")
}

fn is_stop(n: &str) -> bool {
    matches!(n, "stop" | "stop it" | "stop that" | "stop working" | "cancel" | "cancel it" | "cancel that" | "stop the work" | "please stop" | "stop please")
}

fn is_later(n: &str) -> bool {
    matches!(n, "later" | "not now" | "ask me later" | "call me later" | "call me back" | "call me back later" | "i dont know" | "im busy" | "maybe later")
}

fn has_words(text: &str, part: &str) -> bool {
    !part.is_empty() && format!(" {text} ").contains(&format!(" {part} "))
}

/// Which of the bot's choices was meant, and whether that is beyond doubt.
fn chosen(heard: &str, options: &[String]) -> Option<(usize, bool)> {
    let said = norm(heard);
    let names: Vec<String> = options.iter().map(|o| norm(o)).collect();
    if let Some(i) = names.iter().position(|n| *n == said) {
        return Some((i, true));
    }
    let only = |word: &str| names.iter().position(|n| n == word);
    if is_yes(&said) && let Some(i) = only("yes") {
        return Some((i, true));
    }
    if is_no(&said) && let Some(i) = only("no") {
        return Some((i, true));
    }
    // "I would take the second one please" says no more than "the second".
    let filler = ["i", "id", "ill", "im", "would", "will", "think", "guess", "like", "want", "take", "go", "going", "with", "for", "lets", "let", "us", "the", "one", "please", "um", "uh", "so", "well", "okay", "ok", "yes", "yeah", "to", "just"];
    let short = said.split(' ').filter(|w| !filler.contains(w)).count() <= 3;
    let turned = |name: &str| ["not", "dont", "no", "never", "except", "instead", "but"].iter().any(|w| has_words(&said, w) && !has_words(name, w));
    let named: Vec<usize> = (0..names.len())
        .filter(|&i| has_words(&said, &names[i]))
        // "Dark teal" also contains "teal": the longer name is the one that was said.
        .filter(|&i| !(0..names.len()).any(|j| j != i && has_words(&said, &names[j]) && has_words(&names[j], &names[i])))
        .collect();
    if let [i] = named[..] {
        return Some((i, short && !turned(&names[i])));
    }
    if named.is_empty() && short && !turned("") {
        let places = [["first", "number one", "option one", "option 1"], ["second", "number two", "option two", "option 2"], ["third", "number three", "option three", "option 3"]];
        let hit: Vec<usize> = (0..places.len()).filter(|&i| places[i].iter().any(|w| has_words(&said, w))).collect();
        if let [i] = hit[..] && i < options.len() {
            return Some((i, true));
        }
        if has_words(&said, "last") && options.len() > 1 {
            return Some((options.len() - 1, true));
        }
    }
    None
}

fn listed(options: &[String]) -> String {
    match options {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} or {last}", most.join(", ")),
    }
}

/// As it is said, not written.
fn spoken(text: &str, most: usize) -> String {
    let text = trim_readable(&plain_text(text), most);
    if text.is_empty() || text.ends_with(['.', '?', '!', '…']) { text } else { text + "." }
}

/// "Hi, it's Taskmaster, ringing you again. The page is ready." becomes "The page is ready.": the call has greeted already.
fn without_hello(text: &str, bot: &str) -> String {
    const HELLO: [&str; 45] = [
        "hi", "hey", "hello", "there", "good", "morning", "afternoon", "evening", "its", "it", "is", "this", "im", "i", "am", "here", "speaking", "your", "bot", "assistant", "from", "again", "ringing", "calling", "you",
        "as", "asked", "requested", "wanted", "me", "to", "call", "ring", "phone", "just", "now", "back", "on", "the", "a", "test", "like", "for", "with", "taskmaster",
    ];
    let name = norm(bot);
    let known: Vec<&str> = HELLO.iter().copied().chain(name.split(' ')).collect();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest.char_indices().find(|(i, c)| matches!(c, ',' | '.' | '!' | '?' | ':' | ';' | '—' | '–' | '\n') && rest[i + c.len_utf8()..].chars().next().is_none_or(char::is_whitespace)).map(|(i, c)| i + c.len_utf8());
        let part = norm(&rest[..end.unwrap_or(rest.len())]);
        // "Hi Naren," is a hello too, whoever that is.
        let greets = part.split(' ').count() <= 3 && ["hi", "hey", "hello"].iter().any(|h| part == *h || part.starts_with(&format!("{h} "))) && end.is_some();
        if !(part.is_empty() || greets || only_of(&part, &known)) {
            break;
        }
        rest = rest[end.unwrap_or(rest.len())..].trim_start();
    }
    let mut chars = rest.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The "." in 3.5 ends nothing.
fn sentences(text: &str) -> Vec<&str> {
    let ends = |i: usize, c: char| matches!(c, '.' | '!' | '?') && text[i + 1..].chars().next().is_none_or(char::is_whitespace);
    let mut all = Vec::new();
    let mut from = 0;
    for (i, c) in text.char_indices().filter(|&(i, c)| ends(i, c)) {
        all.push(&text[from..i + c.len_utf8()]);
        from = i + c.len_utf8();
    }
    if !text[from..].trim().is_empty() {
        all.push(&text[from..]);
    }
    all
}

/// A talker that says the person's words back sounds like a machine, so such a sentence is left out.
fn without_echo(say: &str, heard: &str) -> String {
    let said = norm(heard);
    let mut kept = String::new();
    for part in sentences(say) {
        let n = norm(part);
        if n.split(' ').count() >= 3 && has_words(&said, &n) {
            continue;
        }
        kept.push_str(part);
    }
    kept.trim().to_string()
}

/// The talker has no hands, so a sentence that says it is doing something is untrue. Two sentences are enough on the phone.
fn only_talk(say: &str, notes: &str) -> String {
    const DOING: [&str; 9] = ["sending", "starting", "doing", "changing", "fixing", "opening", "writing", "adding", "getting on"];
    let done = ["Done so far:", "Did just now:", "The result:"].iter().any(|k| notes.contains(k));
    let say = crate::bot_jobs::without_promises(say);
    let kept: Vec<&str> = sentences(&say)
        .into_iter()
        .filter(|part| {
            let n = norm(part);
            let doing = (n.ends_with(" now") || n.contains("right away")) && !part.contains('?') && DOING.iter().any(|w| has_words(&n, w));
            !doing && (done || !crate::computer_team::local_reply_claims_action(part))
        })
        .take(2)
        .collect();
    kept.concat().trim().to_string()
}

fn asking(ho: &HumanHandoff, bot: &str) -> String {
    let mut say = spoken(&without_hello(&ho.reason, bot), 240);
    let more = spoken(&ho.instructions, 200);
    if !more.is_empty() && more != say {
        say += " ";
        say += &more;
    }
    if !ho.by_phone() {
        return if ho.category == "secret" { "I need a password or key. Please type it in on your computer, never say it on the phone.".into() } else { format!("{say} That one I can only take in Taskmaster, not on the phone.") };
    }
    // "Teal or dark teal?" does not need its choices read out again.
    if ho.options.len() > 1 && ho.options.len() <= 6 && !ho.options.iter().all(|o| has_words(&norm(&say), &norm(o))) && !is_yes_no(&ho.options) {
        say += &format!(" {}?", listed(&ho.options));
    }
    say
}

/// Nobody reads out "yes or no" on the phone.
fn is_yes_no(options: &[String]) -> bool {
    matches!(options, [a, b] if norm(a) == "yes" && norm(b) == "no")
}

fn open_question(s: &ComputerSession) -> Option<&HumanHandoff> {
    s.handoff.as_ref().filter(|_| s.status == "needs_human")
}

fn opening(s: &ComputerSession, open: &str) -> Turn {
    let hello = format!("Hey, it’s {}.", s.bot_name);
    if let Some(ho) = open_question(s) {
        return Turn {
            say: format!("{hello} {}", asking(ho, &s.bot_name)),
            question: ho.id.clone(),
            options: if ho.by_phone() { ho.options.clone() } else { Vec::new() },
            news: format!("ask:{}", ho.id),
            ..Turn::default()
        };
    }
    let news = if !open.trim().is_empty() {
        without_hello(open, &s.bot_name)
    } else {
        match s.status.as_str() {
            "done" => without_hello(&s.final_reply, &s.bot_name),
            "failed" => format!("That didn’t work. {}", s.error.as_deref().unwrap_or(&s.final_reply)),
            "running" => "That question is settled, and I’m back at work.".into(),
            _ => String::new(),
        }
    };
    let news = if news.is_empty() || norm(&news) == "you wanted me to call" { "You wanted me to call. What’s up?".into() } else { spoken(&news, 400) };
    Turn { say: format!("{hello} {news}"), news: if s.status == "running" && open.trim().is_empty() { String::new() } else { format!("end:{}", s.id) }, ..Turn::default() }
}

fn refuses(option: &str) -> bool {
    ["no", "not", "dont", "deny", "cancel", "stop", "keep", "reject", "never", "leave", "skip"].contains(&norm(option).split(' ').next().unwrap_or_default())
}

#[derive(Debug, PartialEq, Eq)]
enum Meant {
    Settle(String),
    /// No clear yes or no to an approval.
    Unsure,
    Ask,
    Later,
}

/// What an answer to an open question comes to. `sort` asks the small local model and is only called when plain rules don't tell.
fn meant(heard: &str, ho: &HumanHandoff, sort: impl FnOnce() -> Option<String>) -> Meant {
    let (n, options) = (norm(heard), &ho.options);
    // Whoever asked for an approval reads the words with a rule of thumb, so only one of its own choices may reach it.
    let strict = matches!(ho.category.as_str(), "confirmation" | "confirm_target");
    let free = || if strict { Meant::Unsure } else { Meant::Settle(heard.trim().to_string()) };
    let named = chosen(heard, options);
    if let Some((i, true)) = named {
        return Meant::Settle(options[i].clone());
    }
    if let [a, b] = &options[..] {
        let pair = match (refuses(a), refuses(b)) {
            (false, true) => Some((a, b)),
            (true, false) => Some((b, a)),
            _ => None,
        };
        if let Some((go, no)) = pair {
            if is_yes(&n) {
                return Meant::Settle(go.clone());
            }
            if is_no(&n) {
                return Meant::Settle(no.clone());
            }
        }
    }
    if named.is_some() {
        return free();
    }
    if is_later(&n) || is_bye(&n) {
        return Meant::Later;
    }
    match sort().as_deref() {
        Some("answer") => free(),
        Some("question") => Meant::Ask,
        Some("later") => Meant::Later,
        _ if heard.trim_end().ends_with('?') || crate::computer_team::is_question(heard) => Meant::Ask,
        _ => free(),
    }
}

async fn heard_in(app: &Arc<App>, body: &CallBody) -> Result<String, super::ApiError> {
    if body.audio_base64.is_empty() {
        return Ok(body.text.trim().chars().take(2000).collect());
    }
    let ask = ops::VoiceTranscribeBody {
        audio_base64: body.audio_base64.clone(),
        mime: Some("audio/wav".into()),
        filename: Some("call.wav".into()),
        ground: Some(false),
        cloud_fallback: None,
        pre_trimmed: Some(true),
    };
    let got = ops::computer_voice_transcribe(State(app.clone()), Json(ask)).await?;
    let bytes = axum::body::to_bytes(got.into_body(), 1024 * 1024).await.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let got: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    Ok(got["text"].as_str().unwrap_or_default().trim().to_string())
}

/// The talker. It has no tools, so only words come back from it.
async fn talker(bot: &str, notes: &str, talk: &[(bool, String)], heard: &str) -> Option<String> {
    let cfg = crate::computer_team::load_computer_settings();
    if !cfg.fast_chat_enabled {
        return None;
    }
    let clock = crate::scheduler::format_local_clock(&crate::scheduler::local_clock_now());
    let system = format!("{}\nIt is {clock}.\nNotes about the work, only for when they ask:\n{notes}", include_str!("../call_talk.txt").replace("{bot}", bot));
    let mut messages = vec![json!({ "role": "system", "content": system }), json!({ "role": "user", "content": "(picks up the phone)" })];
    messages.extend(talk.iter().map(|(person, words)| json!({ "role": if *person { "user" } else { "assistant" }, "content": words })));
    messages.push(json!({ "role": "user", "content": heard }));
    let asked = crate::computer_team::fast_local_talk(messages, &cfg.fast_chat_model, 120, |_, _| {});
    let (reply, _) = tokio::time::timeout(Duration::from_secs(12), asked).await.ok()??;
    let clean = plain_text(&crate::computer_team::sanitize_final_reply(reply.trim()));
    let clean = trim_readable(&only_talk(&without_echo(&without_hello(&clean, bot), heard), notes), 300);
    Some(if clean.is_empty() { "Okay.".into() } else { clean })
}

/// A long result, as someone would tell it on the phone.
async fn retold(bot: &str, task: &str, result: &str) -> String {
    // The check of the work comes last in the text and first in what matters.
    if let Some((claimed, check)) = result.split_once(NOT_DONE) {
        let check = spoken(check, 200);
        return format!("I’m not all the way there yet. {check} {}", Box::pin(retold(bot, task, claimed)).await).trim().to_string();
    }
    let plain = plain_text(&without_hello(result, bot));
    if plain.chars().count() <= 220 {
        return spoken(&plain, 240);
    }
    let cfg = crate::computer_team::load_computer_settings();
    if cfg.fast_chat_enabled {
        let system = "Someone asked for something, and here is the written result. Tell them the outcome on the phone in one or two short spoken sentences: what matters most first, with its exact names and numbers. Only what the text says. No greeting, no lists, no links, no markdown.";
        let messages = vec![json!({ "role": "system", "content": system }), json!({ "role": "user", "content": format!("They asked: {}\n\nThe result:\n{}", trim_readable(task, 300), trim_readable(&plain, 3000)) })];
        let asked = crate::computer_team::fast_local_talk(messages, &cfg.fast_chat_model, 120, |_, _| {});
        if let Ok(Some((reply, _))) = tokio::time::timeout(Duration::from_secs(12), asked).await {
            let clean = plain_text(&crate::computer_team::sanitize_final_reply(reply.trim()));
            if !clean.is_empty() {
                return spoken(&clean, 400);
            }
        }
    }
    spoken(&plain, 260)
}

/// What the person's words are, when no question is open: "work", "talk", "bye" or "unclear".
async fn sorted(last_say: &str, heard: &str) -> &'static str {
    let n = norm(heard);
    if is_bye(&n) || is_later(&n) {
        return "bye";
    }
    let cfg = crate::computer_team::load_computer_settings();
    let line = format!("[{}] {n}", trim_readable(last_say, 160));
    let label = tokio::task::spawn_blocking(move || {
        let file = crate::computer_team::triage_messages(include_str!("../call_sort.txt"), &line);
        cfg.fast_chat_enabled.then(|| crate::computer_team::local_label_blocking(file, &cfg.fast_chat_model)).flatten()
    })
    .await
    .ok()
    .flatten();
    match label.as_deref() {
        Some("work") => "work",
        Some("bye") => "bye",
        Some("unclear") => "unclear",
        Some("talk") => "talk",
        // Without a model nothing that was asked for may be lost.
        _ if heard.trim_end().ends_with('?') || crate::computer_team::is_question(heard) || is_yes(&n) || is_no(&n) => "talk",
        _ => "work",
    }
}

async fn json_of(reply: Reply) -> Result<Value, super::ApiError> {
    let bytes = axum::body::to_bytes(reply?.into_body(), 8 * 1024 * 1024).await.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// What the worker has that the person has not heard: the key of it, without making the words yet.
fn unheard(app: &App, at: &str, told: &HashSet<String>) -> Option<(String, String)> {
    let (id, status, handoff) = app.computer_team.newest_after(at)?;
    let key = match (status.as_str(), handoff) {
        ("needs_human", Some(ho)) => format!("ask:{ho}"),
        ("paused", _) => format!("paused:{id}"),
        ("done" | "failed" | "interrupted", _) => format!("end:{id}"),
        _ => return None,
    };
    (!told.contains(&key)).then_some((id, key))
}

/// The worker's news in words.
async fn news(app: &App, id: &str, key: String) -> Option<Turn> {
    let s = app.computer_team.get(id)?;
    let mut turn = Turn { news: key, ..Turn::default() };
    turn.say = match open_question(&s) {
        Some(ho) => {
            turn.question = ho.id.clone();
            turn.options = if ho.by_phone() { ho.options.clone() } else { Vec::new() };
            format!("Quick question. {}", asking(ho, &s.bot_name))
        }
        None => match s.status.as_str() {
            "done" if s.final_reply.contains(NOT_DONE) => retold(&s.bot_name, &s.task, &s.final_reply).await,
            "done" => match retold(&s.bot_name, &s.task, &s.final_reply).await {
                told if told.is_empty() => "Okay, that’s done.".into(),
                told => format!("Okay, that’s done. {told}"),
            },
            "paused" => "I’ve hit a usage limit, so the work has to wait for a bit. The chat shows when it goes on.".into(),
            _ => format!("That didn’t work. {}", retold(&s.bot_name, &s.task, s.error.as_deref().unwrap_or(&s.final_reply)).await),
        },
    };
    Some(turn)
}

/// `POST /api/phone/call`: one turn of a call.
pub(super) async fn call(State(app): State<Arc<App>>, Json(body): Json<CallBody>) -> Reply {
    if body.start {
        // It still rings. The ears are ready by the time someone speaks.
        crate::voice::warm_resident_background();
        tokio::task::spawn_blocking(crate::computer_team::warm_local_model_blocking);
    }
    if body.session.is_empty() {
        return try_out(&app, &body).await;
    }
    let own = body.session.starts_with("talk:");
    let s = if own { last_of(&app, &body.bot) } else { app.computer_team.get(&body.session).ok_or_else(|| fail(StatusCode::NOT_FOUND, "This work is not on the computer any more."))? };
    if body.start {
        let turn = if own { hello(&s) } else { opening(&s, &body.open) };
        let mut live = Live::new(s.id.clone());
        if own {
            live.bot = s.bot_id.clone();
            live.told.extend(past(&s));
        }
        live.said(false, &turn.say);
        // What it called to say is said, so the end of that job is no news. Work it only went back to is.
        if !turn.news.is_empty() {
            live.told.insert(turn.news.clone());
        }
        let mut calls = LIVE.lock().unwrap();
        calls.retain(|_, l| l.last.elapsed() < Duration::from_secs(3600));
        calls.insert(body.session.clone(), live);
        return ok(json!(turn));
    }
    {
        let mut calls = LIVE.lock().unwrap();
        // The daemon was restarted while they talked. What it ended with was not asked for in this call.
        let live = calls.entry(body.session.clone()).or_insert_with(|| {
            let mut live = Live::new(s.id.clone());
            if own {
                live.bot = s.bot_id.clone();
            }
            live.told.insert(format!("end:{}", s.id));
            live
        });
        live.told.extend(body.told.iter().take(50).cloned());
        if !body.question.is_empty() {
            live.told.insert(format!("ask:{}", body.question));
        }
    }
    if body.listen {
        return listen(&app, &body.session).await;
    }
    if !body.spare.is_empty() {
        crate::log::note(&format!("call {}: the phone spoke with its own voice: {}", body.session, trim_readable(&body.spare, 160)));
    }
    if body.n > 0 && let Some(before) = answered(&body.session, body.n).await {
        return ok(before);
    }
    // On its own: when the phone loses the line, this still runs to its end and the answer waits for it.
    tokio::spawn(async move {
        let done = async {
            let heard = heard_in(&app, &body).await?;
            let mut turn = Turn { heard: heard.clone(), ..Turn::default() };
            turn.pending = body.pending.clone();
            answer(&app, &body.session, &heard, body.clock, &mut turn).await?;
            finish(&app, &body.session, &heard, &mut turn);
            Ok(json!(turn))
        }
        .await;
        with(&body.session, |live| live.turn = if let Ok(turn) = &done { (body.n, Some(turn.clone())) } else { (0, None) });
        done.and_then(ok)
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
}

/// The answer to a turn that came before. `None` when it is new, and then it counts as begun.
async fn answered(call: &str, n: u64) -> Option<Value> {
    let began = Instant::now();
    loop {
        let known = with(call, |live| {
            let known = live.turn.0 == n;
            if !known {
                live.turn = (n, None);
            }
            known.then(|| live.turn.1.clone())
        })??;
        if known.is_some() || began.elapsed() > Duration::from_secs(50) {
            return known;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// The newest work in a bot's chat, or an empty one that stands for a chat with nothing in it.
fn last_of(app: &App, bot: &str) -> ComputerSession {
    let bot = crate::bots::BotStore::global().resolve_or_default(Some(bot));
    app.computer_team.latest_session_id_for_bot(&bot.id).and_then(|id| app.computer_team.get(&id)).unwrap_or_else(|| {
        serde_json::from_value(json!({ "id": "", "bot_id": bot.id, "bot_name": bot.name, "task": "", "harness": "", "status": "done", "created_at": 0, "agents": [], "final_reply": "" })).expect("every other field has a default")
    })
}

/// What is no news to someone who opens a talk: how the last work ended, and the question they are asked right away.
fn past(s: &ComputerSession) -> Vec<String> {
    match (s.status.as_str(), &s.handoff) {
        ("running", _) => Vec::new(),
        ("needs_human", Some(ho)) => vec![format!("ask:{}", ho.id)],
        ("paused", _) => vec![format!("paused:{}", s.id)],
        _ => vec![format!("end:{}", s.id)],
    }
}

/// The first words of a talk the person started.
fn hello(s: &ComputerSession) -> Turn {
    if let Some(ho) = open_question(s) {
        return Turn {
            say: format!("Hey, good that you’re here. {}", asking(ho, &s.bot_name)),
            question: ho.id.clone(),
            options: if ho.by_phone() { ho.options.clone() } else { Vec::new() },
            ..Turn::default()
        };
    }
    if s.status == "running" {
        return Turn { say: "Hey! I’m still busy with your last one, but go ahead.".into(), working: true, ..Turn::default() };
    }
    const HELLO: [&str; 4] = ["Hey, what’s up?", "Hey! What can I do for you?", "Hi, I’m listening.", "Hey, what do you need?"];
    Turn { say: HELLO[(crate::scheduler::local_clock_now().unix_secs % 4) as usize].into(), ..Turn::default() }
}

/// Whether the worker is at something the person has not heard the end of.
fn working(app: &App, live: &Live) -> bool {
    app.computer_team.newest_after(&live.at).is_some_and(|(id, status, _)| status == "running" && !live.told.contains(&format!("end:{id}")))
}

/// What the phone needs beside the words, and what the next turn has to know.
fn finish(app: &App, call: &str, heard: &str, turn: &mut Turn) {
    let Some(live) = with(call, |live| {
        live.said(true, heard);
        live.said(false, &turn.say);
        if !turn.news.is_empty() {
            live.told.insert(turn.news.clone());
        }
        live.clone()
    }) else {
        return;
    };
    turn.working = working(app, &live);
    let Some(s) = app.computer_team.newest_after(&live.at).and_then(|(id, _, _)| app.computer_team.get(&id)) else { return };
    // The question the person has heard stays open until it is settled.
    if let Some(ho) = open_question(&s).filter(|ho| live.told.contains(&format!("ask:{}", ho.id))) {
        turn.question = ho.id.clone();
        turn.options = if ho.by_phone() { ho.options.clone() } else { Vec::new() };
    }
}

/// Holds the phone's second line until the worker has something to say. One call asks 3 times a second.
async fn listen(app: &Arc<App>, call: &str) -> Reply {
    let began = Instant::now();
    loop {
        let Some(live) = with(call, |live| {
            live.last = Instant::now();
            live.clone()
        }) else {
            return ok(json!(Turn { end: true, ..Turn::default() }));
        };
        if let Some((id, key)) = unheard(app, &live.at, &live.told)
            && let Some(mut turn) = news(app, &id, key.clone()).await
        {
            // It is only told once the phone says so. The talker knows of it right away.
            let fresh = with(call, |live| {
                let fresh = !live.told.contains(&key);
                if fresh && live.last_say() != turn.say {
                    live.said(false, &turn.say);
                }
                fresh
            });
            if fresh == Some(true) {
                turn.working = false;
                return ok(json!(turn));
            }
        }
        if began.elapsed() > Duration::from_secs(25) {
            return ok(json!(Turn { working: working(app, &live), ..Turn::default() }));
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
}

/// One thing the person said, and what comes back at once.
async fn answer(app: &Arc<App>, call: &str, heard: &str, clock: bool, turn: &mut Turn) -> Result<(), super::ApiError> {
    let waited = turn.pending.take();
    if norm(heard).is_empty() {
        turn.say = MISSED.into();
        turn.pending = waited;
        return Ok(());
    }
    let Some(live) = with(call, |live| live.clone()) else { return Ok(()) };
    let id = app.computer_team.newest_after(&live.at).map(|(id, _, _)| id).unwrap_or_else(|| live.at.clone());
    let s = match app.computer_team.get(&id) {
        Some(s) => s,
        None if !live.bot.is_empty() => last_of(app, &live.bot),
        None => return Err(fail(StatusCode::NOT_FOUND, "This work is not on the computer any more.")),
    };
    // "I was thinking" … "about the header, make it darker" is one sentence.
    let whole = if live.held.is_empty() { heard.to_string() } else { format!("{} {heard}", live.held) };
    let now = crate::scheduler::local_clock_now();
    if clock && let Some(set) = call_clock::read(&whole, (now.hour, now.min)) {
        with(call, |live| live.held = if set == Clock::When { whole.clone() } else { String::new() });
        turn.say = set.say();
        turn.phone = Some(set.for_phone()).filter(|p| !p.is_null());
        turn.pending = waited;
        return Ok(());
    }
    let fresh = unheard(app, &live.at, &live.told);
    if let Some(ho) = open_question(&s) {
        // Words are only an answer to a question the person has heard.
        if fresh.is_some() {
            return tell(app, fresh, turn, "").await;
        }
        if ho.by_phone() {
            return on_question(app, call, &live, &s, ho, heard, waited, turn).await;
        }
    }
    with(call, |live| live.held.clear());
    let n = norm(&whole);
    if is_stop(&n) && s.status == "running" {
        app.computer_team.cancel(&s.id);
        app.supabase.wake_sync();
        with(call, |live| live.told.insert(format!("end:{}", s.id)));
        turn.say = "Okay, stopped.".into();
        return Ok(());
    }
    match sorted(live.last_say(), &whole).await {
        "bye" => {
            turn.say = if working(app, &live) { "Alright, I’ll keep at it and tell you in the chat. Bye.".into() } else { "Alright, talk soon. Bye.".into() };
            turn.end = true;
        }
        "unclear" if live.held.is_empty() => {
            with(call, |live| live.held = whole.clone());
            turn.say = with(call, |live| live.one_of(&["Mm-hm?", "Go on.", "I’m listening."])).unwrap_or_default();
        }
        "talk" => {
            if fresh.is_some() {
                // They most likely ask about just that, and it is news either way.
                return tell(app, fresh, turn, "").await;
            }
            let notes = app.computer_team.notes_for_a_call(&s.id).unwrap_or_default();
            turn.say = match talker(&s.bot_name, &notes, &live.talk, &whole).await {
                Some(say) => say,
                // Without the small model the worker answers, a little later.
                None if matches!(s.status.as_str(), "done" | "failed" | "cancelled" | "interrupted") => {
                    turn.say = hand_over(app, call, &live, &s, &whole).await;
                    return Ok(());
                }
                None if s.status == "running" => app.computer_team.ask(&s.id, &whole, false).await.map(|a| a.answer).unwrap_or_else(|| "I can’t tell yet.".into()),
                None => "I can’t tell you that from here.".into(),
            };
            // The chat shows what was talked about, and the next piece of work knows it.
            if !s.id.is_empty() {
                app.computer_team.record_aside(&s.id, &whole, turn.say.clone(), "call");
                app.supabase.wake_sync();
            }
        }
        _ => {
            let ack = hand_over(app, call, &live, &s, &whole).await;
            return tell(app, fresh, turn, &ack).await;
        }
    }
    Ok(())
}

/// Says the worker's news, if there is some, and `then` after it.
async fn tell(app: &App, fresh: Option<(String, String)>, turn: &mut Turn, then: &str) -> Result<(), super::ApiError> {
    let Turn { heard, pending, .. } = std::mem::take(turn);
    if let Some((id, key)) = fresh
        && let Some(said) = news(app, &id, key).await
    {
        *turn = said;
    }
    turn.heard = heard;
    turn.pending = pending;
    turn.say = format!("{} {then}", turn.say).trim().to_string();
    Ok(())
}

/// Gives the person's own words to the worker. Nothing is added to them: what stands in a task counts as said by the person.
async fn hand_over(app: &Arc<App>, call: &str, live: &Live, s: &ComputerSession, words: &str) -> String {
    match s.status.as_str() {
        "running" => {
            let (task, said, cfg) = (s.task.clone(), words.to_string(), crate::computer_team::load_computer_settings());
            let kind = tokio::task::spawn_blocking(move || crate::computer_team::sort_said_blocking(&task, &said, &cfg)).await.unwrap_or(SaidMidRun::Change);
            let kept = match kind {
                SaidMidRun::Later => app.computer_team.keep_for_later(&s.id, words).then_some("Sure, right after this."),
                // Between the two the worker may have come to a question, and a note would answer it.
                _ if app.computer_team.newest_after(&s.id).is_some_and(|(_, status, _)| status == "running") => {
                    let note = if words.split_whitespace().count() <= 4 { format!("{words} (On the phone, after you said: “{}”)", trim_readable(live.last_say(), 200)) } else { words.to_string() };
                    (app.computer_team.steer(&s.id, note) != SteerOutcome::Rejected).then_some("Okay, I’ll work that in.")
                }
                _ => None,
            };
            if let Some(say) = kept {
                app.supabase.wake_sync();
                // The person has asked for something in this work, so now its end is news.
                with(call, |live| live.told.remove(&format!("end:{}", s.id)));
                return say.into();
            }
            if app.computer_team.newest_after(&s.id).is_some_and(|(_, status, _)| !matches!(status.as_str(), "done" | "failed" | "cancelled" | "interrupted")) {
                return "Hold that thought, something just came up with the work.".into();
            }
        }
        "needs_human" => return "I can’t go on before you’ve settled that one in Taskmaster. Then I’ll do it.".into(),
        "paused" => return "I can’t start that yet, I’ve hit a usage limit. Send it in the chat and it goes on from there.".into(),
        _ => {}
    }
    let mut start = json!({ "task": words, "bot_id": s.bot_id });
    if !s.id.is_empty() {
        start["parent_session_id"] = json!(s.id);
    }
    // In a talk the bot's own engine is asked, as in its chat. A call goes on with the engine that rang.
    if live.bot.is_empty() {
        start["harness"] = json!(s.harness);
        start["model"] = json!(s.model);
    }
    let start = match serde_json::from_value(start) {
        Ok(start) => start,
        Err(_) => return "That didn’t go through. Please send it in the chat.".into(),
    };
    match json_of(ops::start_computer_session(State(app.clone()), Json(start)).await).await {
        Ok(begun) if begun["id"].is_string() => with(call, |live| {
            live.at = begun["id"].as_str().unwrap_or_default().to_string();
            live.one_of(&ON_IT)
        })
        .unwrap_or_else(|| ON_IT[0].into()),
        Ok(_) => "That didn’t go through. Please send it in the chat.".into(),
        Err(why) => {
            crate::log::note(&format!("call {call}: what was asked for did not start: {}", why.1));
            "I couldn’t start that. Please send it in the chat.".into()
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn on_question(app: &Arc<App>, call: &str, live: &Live, s: &ComputerSession, ho: &HumanHandoff, heard: &str, waited: Option<Pending>, turn: &mut Turn) -> Result<(), super::ApiError> {
    let about = format!("[{}] {heard}", trim_readable(&plain_text(&ho.reason), 160));
    let cfg = crate::computer_team::load_computer_settings();
    let (words, open) = (heard.to_string(), ho.clone());
    let what = tokio::task::spawn_blocking(move || {
        meant(&words, &open, || {
            let file = crate::computer_team::triage_messages(include_str!("../call_triage.txt"), &about);
            cfg.fast_chat_enabled.then(|| crate::computer_team::local_label_blocking(file, &cfg.fast_chat_model)).flatten()
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    turn.pending = waited;
    match what {
        Meant::Settle(answer) => {
            let note = ops::ResumeComputerSessionBody { handoff_id: Some(ho.id.clone()), note: Some(answer.clone()), harness: None, model: None };
            if ops::resume_computer_session(State(app.clone()), Path(s.id.clone()), Json(note)).await.is_err() {
                turn.pending = None;
                turn.say = "Ah, that got settled in the meantime.".into();
                return Ok(());
            }
            turn.settled = true;
            // "Yes, but use the other account", then "yes": the worker hears the first half too.
            if let Some(more) = turn.pending.take() {
                app.computer_team.steer(&s.id, more.words);
            }
            let going = with(call, |live| {
                live.told.remove(&format!("end:{}", s.id));
                live.one_of(&GOING_ON)
            })
            .unwrap_or_default();
            // "The second one" is named once, so a wrong ear is noticed. A plain yes or the name itself is not said back.
            let n = norm(heard);
            turn.say = if ho.options.contains(&answer) && refuses(&answer) { "Okay, I won’t.".into() } else if answer == heard.trim() || is_yes(&n) || is_no(&n) || has_words(&n, &norm(&answer)) { going } else { format!("{} it is. {going}", answer.trim_end_matches(['.', '!'])) };
        }
        Meant::Unsure => {
            turn.say = if is_yes_no(&ho.options) || ho.options.len() < 2 { "I need a clear yes or no for that one.".into() } else { format!("I need a clear answer for that one. {}?", listed(&ho.options)) };
            turn.pending = Some(Pending { kind: "answer".into(), words: heard.trim().to_string() });
        }
        Meant::Ask => {
            let mut notes = app.computer_team.notes_for_a_call(&s.id).unwrap_or_default();
            notes += &format!("You wait for them to decide this: {}\n{}\n", ho.reason, trim_readable(&ho.instructions, 800));
            if !ho.options.is_empty() {
                notes += &format!("The choices: {}\n", ho.options.join(", "));
            }
            turn.say = match talker(&s.bot_name, &notes, &live.talk, heard).await {
                Some(say) if say.ends_with('?') => say,
                Some(say) => format!("{say} So, what do you say?"),
                None => asking(ho, &s.bot_name),
            };
        }
        Meant::Later => {
            // Only a goodbye ends the call: "wait until Monday with it" is easily taken for one.
            turn.end = is_bye(&norm(heard));
            turn.say = if turn.end { "No problem, it waits for you in the chat. Bye." } else { "No rush, I’ll leave that one open. It’s in the chat as well." }.into();
        }
    }
    Ok(())
}

async fn try_out(app: &Arc<App>, body: &CallBody) -> Reply {
    if body.listen {
        return ok(json!(Turn { end: true, ..Turn::default() }));
    }
    if body.start {
        return ok(json!(Turn { say: "Hey, it’s Taskmaster. This is what it’s like when a bot calls you. Say something, so I know you hear me.".into(), ..Turn::default() }));
    }
    let heard = heard_in(app, body).await?;
    let (say, end) = if norm(&heard).is_empty() { (MISSED, false) } else { ("Loud and clear. The next time I ring, it’s about something. Bye.", true) };
    ok(json!(Turn { heard, say: say.into(), end, ..Turn::default() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_choice_counts_at_once_only_when_it_is_beyond_doubt() {
        let greens = list(&["Teal", "Dark teal", "Forest"]);
        assert_eq!(chosen("Forest.", &greens), Some((2, true)));
        assert_eq!(chosen("I'd take dark teal", &greens), Some((1, true)));
        assert_eq!(chosen("the second one", &greens), Some((1, true)));
        assert_eq!(chosen("the last one please", &greens), Some((2, true)));
        assert_eq!(chosen("I would take the second one, please.", &greens), Some((1, true)));
        assert_eq!(chosen("I think I'd like to go with forest, please", &greens), Some((2, true)));
        assert_eq!(chosen("forest for the header and something lighter below", &greens), Some((2, false)));
        assert_eq!(chosen("the second page is broken since this morning", &greens), None);
        assert_eq!(chosen("not forest", &greens), Some((2, false)), "read back, never taken");
        assert_eq!(chosen("teal or forest", &greens), None);
        assert_eq!(chosen("the fourth", &greens), None);
        let yes_no = list(&["Yes", "No"]);
        assert_eq!(chosen("Yeah, go ahead.", &yes_no), Some((0, true)));
        assert_eq!(chosen("Don't do it!", &yes_no), Some((1, true)));
        assert_eq!(chosen("yes but use the other account", &yes_no), Some((0, false)));
        assert_eq!(chosen("Don't send it", &list(&["Send it", "Don't send it"])), Some((1, true)));
    }

    #[test]
    fn a_yes_and_a_no_are_heard_however_they_are_said() {
        for yes in ["Yes, that is right.", "Yeah, go ahead with that.", "Okay, do it please.", "That’s right.", "Go ahead", "Sounds good.", "Of course.", "All right.", "Yes yes, perfect"] {
            assert!(is_yes(&norm(yes)) && !is_no(&norm(yes)), "{yes}");
        }
        for no in ["No, that is wrong.", "No, don’t do that.", "Nope.", "Not that one.", "No, that’s not right.", "No thank you.", "That isn’t right."] {
            assert!(is_no(&norm(no)) && !is_yes(&norm(no)), "{no}");
        }
        for open in ["Yes, but shorter.", "No, that’s right.", "Is that right?", "Not wrong.", "That.", "It is", "", "Yes, tomorrow.", "Okay wait"] {
            assert!(!is_yes(&norm(open)) && !is_no(&norm(open)), "{open}");
        }
    }

    fn ho(category: &str, reason: &str, options: &[&str]) -> HumanHandoff {
        HumanHandoff { id: "h".into(), agent_name: "a".into(), category: category.into(), reason: reason.into(), instructions: String::new(), options: list(options) }
    }

    #[test]
    fn free_words_settle_a_question_and_go_on_as_they_were_said() {
        let year = ho("clarification", "Which list?", &[]);
        let answer = || Some("answer".to_string());
        assert_eq!(meant("Make it the same as last year", &year, answer), Meant::Settle("Make it the same as last year".into()));
        assert_eq!(meant("why do you need it", &year, || None), Meant::Ask);
        assert_eq!(meant("not now", &year, || panic!("plain")), Meant::Later);
        let greens = ho("clarification", "Which green?", &["Teal", "Forest"]);
        assert_eq!(meant("the second one", &greens, || panic!("plain")), Meant::Settle("Forest".into()));
        assert_eq!(meant("forest for the header and something lighter below", &greens, || panic!("plain")), Meant::Settle("forest for the header and something lighter below".into()));
    }

    /// The code behind an approval lets everything pass that does not begin with a no.
    #[test]
    fn an_approval_is_only_settled_by_a_clear_yes_or_no() {
        for (options, go, no) in [(["Approve", "Deny"], "Approve", "Deny"), (["Approve & run", "Deny"], "Approve & run", "Deny"), (["Yes", "No"], "Yes", "No"), (["Deny", "Allow once"], "Allow once", "Deny"), (["Send it", "Don’t send"], "Send it", "Don’t send")] {
            let ask = ho("confirmation", "Approve terminal command?", &options);
            for yes in ["Yes.", "Yeah, go ahead.", "Okay, do it please."] {
                assert_eq!(meant(yes, &ask, || panic!("plain")), Meant::Settle(go.into()), "{yes}");
            }
            for nope in ["No.", "No, don’t do that.", "Nope."] {
                assert_eq!(meant(nope, &ask, || panic!("plain")), Meant::Settle(no.into()), "{nope}");
            }
            for loose in ["Wait until Monday with it", "Yes, but use the other account", "No, send it to Ben instead", "Hmm, whatever you think", "Not yet, let me read it first"] {
                assert!(!matches!(meant(loose, &ask, || Some("answer".into())), Meant::Settle(_)), "{loose}");
                assert!(!matches!(meant(loose, &ask, || None), Meant::Settle(_)), "{loose}");
            }
        }
    }

    #[test]
    fn a_payment_or_a_secret_is_told_but_never_asked_for() {
        let pay = |category: &str| ho(category, "Pay 40 euros to the printer", &["Pay", "Stop"]);
        assert!(asking(&pay("payment"), "Scout").contains("not on the phone"));
        assert!(!asking(&pay("secret"), "Scout").contains("40 euros"));
        assert!(asking(&pay("clarification"), "Scout").ends_with("Pay or Stop?"));
        assert_eq!(asking(&ho("confirmation", "Send the mail to Lena?", &["Yes", "No"]), "Scout"), "Send the mail to Lena?");
        assert_eq!(asking(&ho("clarification", "Do you want teal or forest?", &["Teal", "Forest"]), "Scout"), "Do you want teal or forest?");
    }

    #[test]
    fn a_call_says_hello_once() {
        for (open, left) in [
            ("Hi, it's Taskmaster, ringing you again.", ""),
            ("Hi! This is Taskmaster calling. Your build is done.", "Your build is done."),
            ("Hey Sam, it’s Taskmaster. The page is ready, all links work.", "The page is ready, all links work."),
            ("Hello, just calling as you asked: the tests pass.", "The tests pass."),
            ("The page is ready.", "The page is ready."),
            ("It is 3.5 degrees outside.", "It is 3.5 degrees outside."),
            ("You asked for the best flight. It leaves at nine.", "You asked for the best flight. It leaves at nine."),
            ("Calling Lena did not work.", "Calling Lena did not work."),
        ] {
            assert_eq!(without_hello(open, "Taskmaster"), left, "{open}");
        }
    }

    #[test]
    fn the_persons_words_are_not_said_back() {
        assert_eq!(without_echo("Make the header darker. Nice idea.", "please make the header darker"), "Nice idea.");
        assert_eq!(without_echo("Loud and clear.", "can you hear me"), "Loud and clear.");
        assert_eq!(without_echo("Yes!", "yes"), "Yes!");
    }

    #[test]
    fn the_talker_does_not_say_that_it_does_something() {
        assert_eq!(only_talk("Alright, sending it out now.", "The work: a mail"), "");
        assert_eq!(only_talk("Got it. I'll send that to Lena. No rush.", ""), "Got it. No rush.");
        assert_eq!(only_talk("I've sent the mail.", "The work: a mail"), "");
        assert_eq!(only_talk("I've sent the mail.", "Done so far: Sent the mail"), "I've sent the mail.");
        assert_eq!(only_talk("Electric blue. No contest. What about you?", ""), "Electric blue. No contest.");
        assert_eq!(only_talk("It grew by 3.5 percent. May was best. June too.", "The result: x"), "It grew by 3.5 percent. May was best.");
        assert_eq!(only_talk("How are you doing now?", ""), "How are you doing now?");
    }

    #[test]
    fn a_goodbye_ends_the_call_and_a_thanks_does_not() {
        for bye in ["Bye.", "Okay, thanks, bye!", "Alright, talk later.", "I gotta go", "Hang up.", "No, that’s all.", "Nothing."] {
            assert!(is_bye(&norm(bye)), "{bye}");
        }
        for stay in ["Thanks.", "Tell Lena I have to go", "Write bye at the end", "Don’t hang up", "Great.", "The goodbye page needs a button and a nicer picture at the top"] {
            assert!(!is_bye(&norm(stay)), "{stay}");
        }
    }

    #[test]
    fn the_examples_are_read_as_turns() {
        let sorted = crate::computer_team::triage_messages(include_str!("../call_triage.txt"), "x");
        assert!(sorted.len() > 30);
        assert!(sorted.iter().filter(|m| m["role"] == "assistant").all(|m| matches!(m["content"].as_str(), Some("answer" | "question" | "later"))));
        let sorted = crate::computer_team::triage_messages(include_str!("../call_sort.txt"), "x");
        assert!(sorted.len() > 50);
        assert!(sorted.iter().filter(|m| m["role"] == "assistant").all(|m| matches!(m["content"].as_str(), Some("work" | "talk" | "bye" | "unclear"))));
    }
}
