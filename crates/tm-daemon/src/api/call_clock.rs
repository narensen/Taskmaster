//! "Set an alarm for half past… no, 7:30": the phone's own clock, asked for in a call. The computer only reads the
//! words. The phone sets it, and says so itself when Android does not let it.

use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Clock {
    Alarm { hour: u32, minute: u32 },
    Timer { seconds: u32 },
    /// "Set an alarm", and no word of when.
    When,
}

impl Clock {
    pub(super) fn for_phone(&self) -> Value {
        match self {
            Clock::Alarm { hour, minute } => json!({ "kind": "alarm", "hour": hour, "minute": minute }),
            Clock::Timer { seconds } => json!({ "kind": "timer", "seconds": seconds }),
            Clock::When => Value::Null,
        }
    }

    pub(super) fn say(&self) -> String {
        match self {
            Clock::Alarm { hour, minute } => format!("Okay, alarm at {}:{minute:02} {}.", (hour + 11) % 12 + 1, if *hour < 12 { "AM" } else { "PM" }),
            Clock::Timer { seconds } => {
                let part = |n: u32, name: &str| (n > 0).then(|| format!("{n} {name}{}", if n == 1 { "" } else { "s" }));
                let all: Vec<String> = [part(seconds / 3600, "hour"), part(seconds / 60 % 60, "minute"), part(seconds % 60, "second")].into_iter().flatten().collect();
                format!("Okay, a timer for {}.", all.join(" and "))
            }
            Clock::When => "For when?".into(),
        }
    }
}

fn number(word: &str) -> Option<u32> {
    const ONES: [&str; 20] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
    const TENS: [&str; 4] = ["twenty", "thirty", "forty", "fifty"];
    if let Ok(n) = word.parse() {
        return Some(n);
    }
    if matches!(word, "a" | "an") {
        return Some(1);
    }
    let one = |w: &str| ONES.iter().position(|o| *o == w).map(|n| n as u32);
    let ten = |w: &str| TENS.iter().position(|t| *t == w).map(|n| n as u32 * 10 + 20);
    match word.split_once('-') {
        Some((a, b)) => Some(ten(a)? + one(b).filter(|n| (1..10).contains(n))?),
        None => one(word).or_else(|| ten(word)),
    }
}

/// "7", "7:30 am", "seven thirty in the evening". Without a word for the half of the day it is the next time the clock shows that.
fn time(words: &[&str], now: (u32, u32)) -> Option<Clock> {
    let words: Vec<&str> = words.iter().copied().filter(|w| !matches!(*w, "tomorrow" | "oclock" | "sharp" | "please")).collect();
    let (first, mut rest) = words.split_first()?;
    let (hour, mut minute, exact) = match first.split_once(':') {
        Some((h, m)) => (h.parse().ok()?, m.parse().ok()?, true),
        None => (number(first).filter(|_| !matches!(*first, "a" | "an"))?, 0, false),
    };
    if !exact && let Some(m) = rest.first().and_then(|w| number(w)).filter(|m| *m >= 10) {
        minute = m;
        rest = &rest[1..];
    }
    let half = match rest {
        [] => None,
        ["am"] | ["in", "the", "morning"] | ["morning"] => Some(0),
        ["pm"] | ["in", "the", "afternoon" | "evening"] | ["at", "night"] | ["tonight"] | ["evening"] => Some(12),
        _ => return None,
    };
    if minute > 59 || hour > 23 || (half.is_some() && !(1..=12).contains(&hour)) {
        return None;
    }
    let hour = match half {
        Some(half) => hour % 12 + half,
        None if (1..=12).contains(&hour) => {
            let morning = hour % 12;
            let ahead = |h: u32| (h * 60 + minute + 1440 - (now.0 * 60 + now.1 + 1)) % 1440;
            if ahead(morning) <= ahead(morning + 12) { morning } else { morning + 12 }
        }
        None => hour,
    };
    Some(Clock::Alarm { hour, minute })
}

fn length(words: &[&str]) -> Option<Clock> {
    let words: Vec<&str> = words.iter().copied().filter(|w| !matches!(*w, "and" | "please")).collect();
    if words.is_empty() || words.len() % 2 == 1 {
        return None;
    }
    let mut seconds = 0;
    for pair in words.chunks(2) {
        let unit = match pair[1].trim_end_matches('s') {
            "second" => 1,
            "minute" => 60,
            "hour" => 3600,
            _ => return None,
        };
        seconds += number(pair[0])?.checked_mul(unit)?;
    }
    (1..86_400).contains(&seconds).then_some(Clock::Timer { seconds })
}

/// Only what is clearly for the phone's clock. "Wake me when it is done" is for the bot.
pub(super) fn read(heard: &str, now: (u32, u32)) -> Option<Clock> {
    let text = heard.to_lowercase().replace("a.m.", "am").replace("p.m.", "pm").replace("a.m", "am").replace("p.m", "pm").replace(['’', '\''], "").replace("wake me up", "wake me");
    let flat: String = text.chars().map(|c| if c.is_alphanumeric() || c == ':' || c == '-' { c } else { ' ' }).collect();
    // "7am" and "7:30pm" are two words.
    let split = |w: &str| -> Vec<String> {
        for half in ["am", "pm"] {
            if let Some(n) = w.strip_suffix(half).filter(|n| n.starts_with(|c: char| c.is_ascii_digit())) {
                return vec![n.into(), half.into()];
            }
        }
        // "10-minute timer"
        match w.split_once('-') {
            Some((n, unit)) if ["second", "minute", "hour"].contains(&unit) => vec![n.into(), unit.into()],
            _ => vec![w.into()],
        }
    };
    let owned: Vec<String> = flat.split_whitespace().flat_map(split).collect();
    let mut words: Vec<&str> = owned.iter().map(String::as_str).collect();
    while words.first().is_some_and(|w| matches!(*w, "please" | "can" | "could" | "would" | "you" | "okay" | "ok" | "hey" | "and" | "also")) {
        words.remove(0);
    }
    let wakes = words.starts_with(&["wake", "me"]);
    if !wakes && matches!(words.first(), Some(&("set" | "start" | "create" | "make"))) {
        words.remove(0);
    }
    if !wakes && matches!(words.first(), Some(&("a" | "an" | "the" | "my"))) {
        words.remove(0);
    }
    let after = |n: usize| {
        let rest = &words[n..];
        if matches!(rest.first(), Some(&("for" | "at"))) { &rest[1..] } else { rest }
    };
    if wakes {
        return time(after(2), now);
    }
    match words[..] {
        ["alarm" | "timer"] => Some(Clock::When),
        ["alarm", ..] => time(after(1), now),
        ["timer", ..] => length(after(1)),
        [ref many @ .., "timer"] => length(many),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phones_clock_is_set_by_plain_words_and_nothing_else_is_taken_for_it() {
        let evening = (22, 10);
        let alarm = |hour, minute| Some(Clock::Alarm { hour, minute });
        for (said, want) in [
            ("Set an alarm for 7:30.", alarm(7, 30)),
            ("Can you set an alarm for 7 a.m. please?", alarm(7, 0)),
            ("Set an alarm for 7:30 PM", alarm(19, 30)),
            ("Wake me up at seven thirty tomorrow", alarm(7, 30)),
            ("wake me at six in the morning", alarm(6, 0)),
            ("Alarm for 11", alarm(23, 0)),
            ("set an alarm for 18:45", alarm(18, 45)),
            ("Set a timer for 10 minutes.", Some(Clock::Timer { seconds: 600 })),
            ("set a ten-minute timer", Some(Clock::Timer { seconds: 600 })),
            ("Start a timer for an hour and 5 minutes", Some(Clock::Timer { seconds: 3900 })),
            ("timer for forty-five seconds", Some(Clock::Timer { seconds: 45 })),
            ("Set an alarm.", Some(Clock::When)),
            ("Wake me up when it’s done", None),
            ("Make a timer page for my site", None),
            ("Build an alarm clock app", None),
            ("Set an alarm for 25:00", None),
            ("What time is it?", None),
            ("Remind me at 7 to call Lena", None),
        ] {
            assert_eq!(read(said, evening), want, "{said}");
        }
        assert_eq!(read("set an alarm for 7", (9, 0)), alarm(19, 0));
        assert_eq!(Clock::Alarm { hour: 0, minute: 5 }.say(), "Okay, alarm at 12:05 AM.");
        assert_eq!(Clock::Timer { seconds: 3900 }.say(), "Okay, a timer for 1 hour and 5 minutes.");
    }
}
