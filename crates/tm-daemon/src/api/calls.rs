//! A phone call with a bot.
//!
//! The phone rings by itself when a note asks for it (`phone_notes`). Once the person picks up, the phone sends
//! one request per thing they say and speaks the answer:
//!
//! ```text
//! POST /api/phone/call {session, start: true, open?}              what the bot says first
//! POST /api/phone/call {session, question?, pending?, audio_base64|text}   one turn
//! -> {heard, say, question, pending, options, settled, end}
//! ```
//!
//! The phone gives `question` and `pending` back as they were, so nothing about a call is kept here. The words are
//! heard by Cohere Transcribe on this computer. A payment, a sign-in or a secret is never settled in a call, and
//! anything that is not plainly one of the bot's own choices is read back before it counts.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{App, Reply, fail, ok, ops};
use crate::computer_team::{ComputerSession, HumanHandoff};
use crate::notify::{plain_text, trim_readable};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CallBody {
    /// Empty for a call that only tries it out.
    session: String,
    start: bool,
    /// The bot's message, when it called to tell something.
    open: String,
    text: String,
    audio_base64: String,
    question: String,
    pending: Option<Pending>,
}

/// What the person said and has still to say yes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pending {
    /// "answer" to the open question, or "task" for new work.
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
    end: bool,
}

const BYE: &str = "Okay. Bye.";
const MISSED: &str = "Sorry, I didn’t catch that.";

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
    matches!(
        n,
        "bye" | "bye bye" | "goodbye" | "thanks" | "thank you" | "thanks bye" | "thank you bye" | "okay bye" | "ok bye" | "thats all" | "thats it" | "no thats all" | "no thats it" | "nothing"
            | "nothing else" | "hang up" | "end the call" | "all good" | "no all good" | "im good" | "no im good" | "okay thanks" | "ok thanks"
    )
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

fn asking(ho: &HumanHandoff) -> String {
    let mut say = spoken(&ho.reason, 240);
    let more = spoken(&ho.instructions, 200);
    if !more.is_empty() && more != say {
        say += " ";
        say += &more;
    }
    if !ho.by_phone() {
        return if ho.category == "secret" { "I need a password or key. Please enter it on your computer, never in a call.".into() } else { format!("{say} That one needs you in Taskmaster. I can’t take it on a call.") };
    }
    if ho.options.len() > 1 && ho.options.len() <= 6 {
        say += &format!(" You can say {}.", listed(&ho.options));
    }
    say
}

fn open_question(s: &ComputerSession) -> Option<&HumanHandoff> {
    s.handoff.as_ref().filter(|_| s.status == "needs_human")
}

fn opening(s: &ComputerSession, open: &str) -> Turn {
    let hello = format!("Hi, it’s {}.", s.bot_name);
    if let Some(ho) = open_question(s) {
        return Turn {
            say: format!("{hello} {}", asking(ho)),
            question: ho.id.clone(),
            options: if ho.by_phone() { ho.options.clone() } else { Vec::new() },
            ..Turn::default()
        };
    }
    let news = if !open.trim().is_empty() {
        spoken(open, 400)
    } else {
        match s.status.as_str() {
            "done" => format!("I’m done. {}", spoken(&s.final_reply, 400)),
            "failed" => format!("I couldn’t finish. {}", spoken(s.error.as_deref().unwrap_or(&s.final_reply), 300)),
            "running" => "That question is settled, and I’m back at work.".into(),
            _ => "I have news for you in the chat.".into(),
        }
    };
    Turn { say: format!("{hello} {news} Anything you want me to do?"), ..Turn::default() }
}

#[derive(Debug, PartialEq, Eq)]
enum Meant {
    Settle(String),
    ReadBack(String),
    Refused,
    Ask,
    Later,
}

/// What an answer to an open question comes to. `sort` asks the small local model and is only called when plain rules don't tell.
fn meant(heard: &str, options: &[String], pending: Option<&Pending>, sort: impl FnOnce() -> Option<String>) -> Meant {
    let n = norm(heard);
    if let Some(p) = pending {
        if is_yes(&n) {
            return Meant::Settle(p.words.clone());
        }
        if is_no(&n) {
            return Meant::Refused;
        }
    }
    match chosen(heard, options) {
        Some((i, true)) => return Meant::Settle(options[i].clone()),
        Some((_, false)) => return Meant::ReadBack(heard.trim().to_string()),
        None => {}
    }
    if is_later(&n) || is_bye(&n) {
        return Meant::Later;
    }
    match sort().as_deref() {
        Some("answer") => Meant::ReadBack(heard.trim().to_string()),
        Some("question") => Meant::Ask,
        Some("later") => Meant::Later,
        _ if heard.trim_end().ends_with('?') || crate::computer_team::is_question(heard) => Meant::Ask,
        _ => Meant::ReadBack(heard.trim().to_string()),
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

/// Only words come back from this. It has no tools.
async fn talk_about(s: &ComputerSession, heard: &str) -> Option<String> {
    let cfg = crate::computer_team::load_computer_settings();
    if !cfg.fast_chat_enabled {
        return None;
    }
    let mut facts = format!("Your task: {}\n", trim_readable(&s.task, 500));
    if let Some(ho) = open_question(s) {
        facts += &format!("You wait for the user to decide: {}\n{}\n", ho.reason, trim_readable(&ho.instructions, 800));
        if !ho.options.is_empty() {
            facts += &format!("The choices: {}\n", ho.options.join(", "));
        }
    }
    for m in s.job.milestones.iter().rev().take(6).rev() {
        facts += &format!("Done so far: {}\n", trim_readable(&m.text, 160));
    }
    if !s.final_reply.trim().is_empty() {
        facts += &format!("Your result: {}\n", trim_readable(&plain_text(&s.final_reply), 1600));
    }
    let (reply, _) = crate::computer_team::fast_local_ollama_chat(
        &crate::bot_jobs::talk_system(&s.bot_name),
        &format!("{facts}\nThe user now says on the phone: {heard}"),
        &cfg.fast_chat_model,
        |_, _| {},
    )
    .await?;
    let clean = crate::bot_jobs::without_promises(&crate::computer_team::sanitize_final_reply(reply.trim()));
    let clean = trim_readable(&plain_text(&clean), 500);
    (!clean.is_empty()).then_some(clean)
}

async fn json_of(reply: Reply) -> Result<Value, super::ApiError> {
    let bytes = axum::body::to_bytes(reply?.into_body(), 8 * 1024 * 1024).await.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// `POST /api/phone/call`: one turn of a call.
pub(super) async fn call(State(app): State<Arc<App>>, Json(body): Json<CallBody>) -> Reply {
    if body.start {
        // It still rings. The ears are ready by the time someone speaks.
        crate::voice::warm_resident_background();
    }
    if body.session.is_empty() {
        return try_out(&app, &body).await;
    }
    let s = app.computer_team.get(&body.session).ok_or_else(|| fail(StatusCode::NOT_FOUND, "This work is not on the computer any more."))?;
    if body.start {
        return ok(json!(opening(&s, &body.open)));
    }
    let heard = heard_in(&app, &body).await?;
    let asked = open_question(&s).filter(|h| h.id == body.question);
    let mut turn = Turn {
        heard: heard.clone(),
        question: asked.map(|h| h.id.clone()).unwrap_or_default(),
        options: asked.filter(|h| h.by_phone()).map(|h| h.options.clone()).unwrap_or_default(),
        pending: body.pending.clone(),
        ..Turn::default()
    };
    let n = norm(&heard);
    if n.is_empty() {
        turn.say = MISSED.into();
        return ok(json!(turn));
    }
    if let Some(ho) = asked {
        on_question(&app, &s, ho, &heard, &mut turn).await?;
        return ok(json!(turn));
    }
    if !body.question.is_empty() && body.pending.as_ref().is_some_and(|p| p.kind == "answer") {
        turn.pending = None;
        turn.say = "That was settled in the meantime. Anything else?".into();
        return ok(json!(turn));
    }
    after_question(&app, &s, &heard, &mut turn).await?;
    ok(json!(turn))
}

async fn on_question(app: &Arc<App>, s: &ComputerSession, ho: &HumanHandoff, heard: &str, turn: &mut Turn) -> Result<(), super::ApiError> {
    let about = format!("[{}] {heard}", trim_readable(&plain_text(&ho.reason), 160));
    let cfg = crate::computer_team::load_computer_settings();
    let (words, options, pending) = (heard.to_string(), turn.options.clone(), turn.pending.take());
    let mut what = tokio::task::spawn_blocking(move || {
        meant(&words, &options, pending.as_ref(), || {
            let file = crate::computer_team::triage_messages(include_str!("../call_triage.txt"), &about);
            cfg.fast_chat_enabled.then(|| crate::computer_team::local_label_blocking(file, &cfg.fast_chat_model)).flatten()
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if !ho.by_phone() && matches!(what, Meant::Settle(_) | Meant::ReadBack(_) | Meant::Refused) {
        turn.say = "I can’t take that on a call. Please settle it in Taskmaster. It waits for you there.".into();
        turn.end = true;
        return Ok(());
    }
    if let Meant::Settle(answer) = &what {
        let note = ops::ResumeComputerSessionBody { handoff_id: Some(ho.id.clone()), note: Some(answer.clone()), harness: None, model: None };
        match ops::resume_computer_session(State(app.clone()), Path(s.id.clone()), Json(note)).await {
            Ok(_) => {
                turn.settled = true;
                turn.question.clear();
                turn.options.clear();
                turn.say = format!("Got it: {} I’ll carry on. Anything else?", spoken(answer, 160));
                return Ok(());
            }
            Err(_) => what = Meant::Later,
        }
        turn.question.clear();
        turn.options.clear();
        turn.say = "That was settled in the meantime. Anything else?".into();
    }
    match what {
        Meant::ReadBack(words) => {
            turn.say = format!("I understood: {} Shall I go with that?", spoken(&words, 300));
            turn.pending = Some(Pending { kind: "answer".into(), words });
        }
        Meant::Refused => turn.say = "Okay, not that. What should I do instead?".into(),
        Meant::Ask => {
            turn.say = match talk_about(s, heard).await {
                Some(answer) => format!("{answer} So, what shall I do?"),
                None => format!("I can only tell you this much: {}", asking(ho)),
            };
        }
        Meant::Later if turn.say.is_empty() => {
            turn.say = "Okay. The question waits for you in the chat. Bye.".into();
            turn.end = true;
        }
        _ => {}
    }
    Ok(())
}

/// The question is settled, or there was none. Words go to the work that runs, or become new work after a yes.
async fn after_question(app: &Arc<App>, s: &ComputerSession, heard: &str, turn: &mut Turn) -> Result<(), super::ApiError> {
    let n = norm(heard);
    let task = turn.pending.take().filter(|p| p.kind == "task");
    if let Some(p) = task {
        if is_yes(&n) {
            let start = serde_json::from_value(json!({ "task": p.words, "bot_id": s.bot_id, "parent_session_id": s.id })).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let begun = json_of(ops::start_computer_session(State(app.clone()), Json(start)).await).await;
            turn.say = if begun.is_ok_and(|b| b["id"].is_string()) { "I’m on it. You’ll hear from me. Bye.".into() } else { "I couldn’t start that. Please try it in the chat. Bye.".into() };
            turn.end = true;
            return Ok(());
        }
        if is_no(&n) {
            turn.say = "Okay, I’ll leave it. Anything else?".into();
            return Ok(());
        }
    }
    if is_bye(&n) || is_no(&n) || is_later(&n) {
        turn.say = BYE.into();
        turn.end = true;
        return Ok(());
    }
    if is_yes(&n) {
        turn.say = "What is it?".into();
        return Ok(());
    }
    if s.status == "running"
        && let Some((_, say)) = app.computer_team.talk(&s.id, heard).await
    {
        app.supabase.wake_sync();
        turn.say = say;
        return Ok(());
    }
    if heard.trim_end().ends_with('?') || crate::computer_team::is_question(heard) {
        turn.say = talk_about(s, heard).await.unwrap_or_else(|| "I can’t tell you that here. Look into the chat, or ask me to find out.".into());
        return Ok(());
    }
    turn.say = format!("So I should do this: {} Right?", spoken(heard, 300));
    turn.pending = Some(Pending { kind: "task".into(), words: heard.trim().to_string() });
    Ok(())
}

async fn try_out(app: &Arc<App>, body: &CallBody) -> Reply {
    if body.start {
        return ok(json!(Turn { say: "Hi, it’s Taskmaster. When a bot needs you, it calls like this. Say something, and I’ll tell you what I heard.".into(), ..Turn::default() }));
    }
    let heard = heard_in(app, body).await?;
    let (say, end) = if norm(&heard).is_empty() { (MISSED.to_string(), false) } else { (format!("I heard: {} So we understand each other. Bye.", spoken(&heard, 200)), true) };
    ok(json!(Turn { heard, say, end, ..Turn::default() }))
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

    #[test]
    fn free_words_are_read_back_and_a_yes_takes_them() {
        let none: Vec<String> = Vec::new();
        let answer = || Some("answer".to_string());
        assert_eq!(meant("Make it the same as last year", &none, None, answer), Meant::ReadBack("Make it the same as last year".into()));
        let held = Pending { kind: "answer".into(), words: "Same as last year".into() };
        assert_eq!(meant("Yes, that's right.", &none, Some(&held), || panic!("no model for a yes")), Meant::Settle("Same as last year".into()));
        assert_eq!(meant("No.", &none, Some(&held), || panic!("no model for a no")), Meant::Refused);
        assert_eq!(meant("No, take the blue one", &none, Some(&held), answer), Meant::ReadBack("No, take the blue one".into()));
        assert_eq!(meant("why do you need it", &none, None, || None), Meant::Ask);
        assert_eq!(meant("not now", &none, None, || panic!("plain")), Meant::Later);
        assert_eq!(meant("yes", &none, None, || None), Meant::ReadBack("yes".into()));
    }

    #[test]
    fn a_payment_or_a_secret_is_told_but_never_asked_for() {
        let ho = |category: &str| HumanHandoff { id: "h".into(), agent_name: "a".into(), category: category.into(), reason: "Pay 40 euros to the printer".into(), instructions: String::new(), options: list(&["Pay", "Stop"]) };
        assert!(asking(&ho("payment")).contains("can’t take it on a call"));
        assert!(!asking(&ho("secret")).contains("40 euros"));
        assert!(asking(&ho("clarification")).ends_with("You can say Pay or Stop."));
    }

    #[test]
    fn the_examples_are_read_as_turns() {
        let sorted = crate::computer_team::triage_messages(include_str!("../call_triage.txt"), "x");
        assert!(sorted.len() > 30);
        assert!(sorted.iter().filter(|m| m["role"] == "assistant").all(|m| matches!(m["content"].as_str(), Some("answer" | "question" | "later"))));
    }
}
