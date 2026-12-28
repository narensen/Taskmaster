//! What a paired phone should notify about. The phone asks this computer and holds the line open, so
//! nothing goes through a push service and the words can be the real ones.
//!
//! `GET /api/phone/notes?after=<id>&wait=<secs>` returns `{last, notes, busy}`. `after=0` only says where
//! "now" is. Ids are times in milliseconds, so they still grow after a restart.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;

const KEEP: usize = 60;
pub const MAX_WAIT: Duration = Duration::from_secs(55);

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct PhoneNote {
    pub id: u64,
    /// `needs` and `done` and `failed` make a sound. `said` does not. `clear` takes the ones with its tag away.
    pub kind: String,
    pub title: String,
    pub body: String,
    /// The chat it opens, such as `/?bot=..&turn=..`.
    pub path: String,
    pub tag: String,
    /// The job it can be answered for, with its short choices.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub question: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Whose words these are, for the face beside them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bot: String,
    /// Its name, for a phone that rings.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub who: String,
    /// What the work was, in a few words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// The job to talk about when a phone that takes calls rings for this.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub call: String,
}

pub struct Feed {
    notes: Mutex<VecDeque<PhoneNote>>,
    last: watch::Sender<u64>,
    asked: Mutex<Option<std::time::Instant>>,
    /// A coding thread is at work.
    pub coding: std::sync::atomic::AtomicBool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64)
}

impl Default for Feed {
    fn default() -> Self {
        Self { notes: Mutex::default(), last: watch::channel(now_ms()).0, asked: Mutex::default(), coding: Default::default() }
    }
}

pub fn feed() -> &'static Feed {
    static FEED: OnceLock<Feed> = OnceLock::new();
    FEED.get_or_init(Feed::default)
}

impl Feed {
    pub fn push(&self, mut note: PhoneNote) {
        let mut notes = self.notes.lock().unwrap();
        note.id = now_ms().max(*self.last.borrow() + 1);
        note.title = crate::secrets::redact_text(&note.title).chars().take(100).collect();
        note.body = crate::secrets::redact_text(&note.body).chars().take(600).collect();
        note.about = crate::secrets::redact_text(&note.about).chars().take(80).collect();
        if note.bot.is_empty() {
            note.bot = note.path.split_once("?bot=").map(|(_, rest)| rest.split('&').next().unwrap_or_default().to_string()).unwrap_or_default();
        }
        let id = note.id;
        if notes.len() == KEEP {
            notes.pop_front();
        }
        notes.push_back(note);
        self.last.send_replace(id);
    }

    pub fn clear(&self, tag: String) {
        if self.notes.lock().unwrap().iter().rev().find(|n| n.tag == tag).is_some_and(|n| n.kind == "needs") {
            self.push(PhoneNote { kind: "clear".into(), tag, ..Default::default() });
        }
    }

    /// A phone is listening, or was a moment ago.
    pub fn followed(&self) -> bool {
        self.asked.lock().unwrap().is_some_and(|at| at.elapsed() < Duration::from_secs(20 * 60))
    }

    /// At most [`KEEP`] notes are read once when something happens, for each phone that waits.
    pub async fn after(&self, id: u64, wait: Duration) -> (u64, Vec<PhoneNote>) {
        *self.asked.lock().unwrap() = Some(std::time::Instant::now());
        let mut last = self.last.subscribe();
        // A clock that went back, or a phone that has never asked: tell it where "now" is.
        if id == 0 || id > *last.borrow() {
            return (*last.borrow(), Vec::new());
        }
        let _ = tokio::time::timeout(wait.min(MAX_WAIT), last.wait_for(|now| *now > id)).await;
        let notes = self.notes.lock().unwrap();
        (*self.last.borrow(), notes.iter().filter(|n| n.id > id).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(tag: &str, kind: &str) -> PhoneNote {
        PhoneNote { kind: kind.into(), tag: tag.into(), title: "t".into(), ..Default::default() }
    }

    #[tokio::test]
    async fn a_waiting_phone_hears_at_once_and_never_twice() {
        let feed = std::sync::Arc::new(Feed::default());
        assert!(!feed.followed());
        let (start, none) = feed.after(0, MAX_WAIT).await;
        assert!(none.is_empty() && feed.followed());
        let waiting = tokio::spawn({
            let feed = feed.clone();
            async move { feed.after(start, MAX_WAIT).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        feed.push(note("a", "needs"));
        feed.push(note("b", "done"));
        let (first, got) = tokio::time::timeout(Duration::from_secs(2), waiting).await.unwrap().unwrap();
        assert_eq!(got[0].tag, "a");
        let (_, rest) = feed.after(got.last().unwrap().id, Duration::from_millis(10)).await;
        assert!(rest.iter().all(|n| n.id > got.last().unwrap().id));
        assert!(first > start);
    }

    #[tokio::test]
    async fn an_answered_question_goes_away_and_a_quiet_wait_ends() {
        let feed = Feed::default();
        let (start, _) = feed.after(0, MAX_WAIT).await;
        feed.clear("a".into());
        assert!(feed.after(start, Duration::from_millis(5)).await.1.is_empty(), "nothing was open");
        feed.push(note("a", "needs"));
        feed.clear("a".into());
        feed.clear("a".into());
        let kinds: Vec<_> = feed.after(start, Duration::from_millis(5)).await.1.into_iter().map(|n| n.kind).collect();
        assert_eq!(kinds, ["needs", "clear"]);
        assert!(feed.after(u64::MAX, MAX_WAIT).await.1.is_empty(), "a phone from the future starts at now");
    }
}
