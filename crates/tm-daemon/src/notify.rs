//! Desktop and webhook notifications for approvals, limits, and finished runs (Item 4.5).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxNotification {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub read: bool,
}

/// Strip markdown formatting into clean plain text (links become their label),
/// collapse whitespace, and redact any secrets.
pub fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_fence = false;
    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let mut line = if in_fence {
            trimmed
        } else {
            let mut s = trimmed;
            while let Some(rest) = s.strip_prefix('>') {
                s = rest.trim_start();
            }
            if s.starts_with('#') {
                let hashes = s.bytes().take_while(|&b| b == b'#').count();
                if hashes <= 6 && s[hashes..].starts_with(' ') {
                    s = s[hashes..].trim_start();
                }
            }
            if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("• ")) {
                s = rest.trim_start();
            } else {
                let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
                if digits > 0 && digits <= 3 && s[digits..].starts_with(". ") {
                    s = s[digits + 2..].trim_start();
                }
            }
            s
        };
        line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&strip_inline_markdown(line));
    }
    let collapsed: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::redact::redact_with_runtime(&collapsed).into_owned()
}

fn strip_inline_markdown(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < len {
        // Image `![alt](url)` or link `[label](url)` -> keep label/alt only.
        let is_img = chars[i] == '!' && i + 1 < len && chars[i + 1] == '[';
        if is_img || chars[i] == '[' {
            let start = if is_img { i + 2 } else { i + 1 };
            if let Some(close_bracket) = (start..len).find(|&j| chars[j] == ']')
                && close_bracket + 1 < len
                && chars[close_bracket + 1] == '('
                && let Some(close_paren) = (close_bracket + 2..len).find(|&j| chars[j] == ')')
            {
                let label: String = chars[start..close_bracket].iter().collect();
                out.push_str(&strip_inline_markdown(&label));
                i = close_paren + 1;
                continue;
            }
        }
        // Inline code `` `text` `` -> `text`.
        if chars[i] == '`' {
            let ticks = (i..len).take_while(|&j| chars[j] == '`').count();
            i += ticks;
            continue;
        }
        // Bold / strikethrough markers `**`, `__`, `~~`.
        if i + 1 < len && ((chars[i] == '*' && chars[i + 1] == '*') || (chars[i] == '_' && chars[i + 1] == '_') || (chars[i] == '~' && chars[i + 1] == '~')) {
            i += 2;
            continue;
        }
        // Single `*` or boundary `_` italic markers.
        if chars[i] == '*' {
            i += 1;
            continue;
        }
        if chars[i] == '_' {
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let next_alnum = i + 1 < len && chars[i + 1].is_alphanumeric();
            if !(prev_alnum && next_alnum) {
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// What a bot said, ready for a phone's notification: the outcome comes first, because one line is all that shows
/// until it is opened, and lists keep their lines.
pub fn phone_text(raw: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        // Rules between parts, and the line under a table's head.
        if line.is_empty() || line.len() > 2 && line.chars().all(|c| matches!(c, '-' | '=' | '*' | '_' | '|' | ':' | ' ')) {
            continue;
        }
        if in_fence {
            lines.push(line.to_string());
            continue;
        }
        let item = ["- ", "* ", "• "].iter().any(|m| line.starts_with(m));
        let number: String = line.chars().take_while(char::is_ascii_digit).collect();
        let number = (matches!(number.len(), 1..=3) && line[number.len()..].starts_with(". ")).then_some(number);
        let text = if line.starts_with('|') {
            line.trim_matches('|').split('|').map(plain_text).filter(|c| !c.is_empty()).collect::<Vec<_>>().join(" · ")
        } else {
            plain_text(line)
        };
        let text = text.trim();
        if text.chars().any(char::is_alphanumeric) {
            lines.push(match number {
                Some(n) => format!("{n}. {text}"),
                None if item => format!("• {text}"),
                None => text.to_string(),
            });
        } else if !text.is_empty() && lines.is_empty() {
            lines.push(text.to_string());
        }
    }
    if let Some(first) = lines.first() {
        let rest = without_opener(first);
        if !rest.is_empty() {
            lines[0] = rest;
        } else if lines.len() > 1 {
            lines.remove(0);
        }
    }
    trim_readable(&crate::redact::redact_with_runtime(&lines.join("\n")), max_chars)
}

/// "Done! I sent the mail." says it with "I sent the mail."
fn without_opener(line: &str) -> String {
    const OPENERS: [&str; 13] =
        ["all done", "done", "great news", "good news", "got it", "sure thing", "sure", "okay", "ok", "of course", "absolutely", "certainly", "perfect"];
    let lower = line.to_ascii_lowercase();
    for opener in OPENERS {
        let Some(after) = lower.strip_prefix(opener) else { continue };
        let rest = &line[line.len() - after.len()..];
        let said = rest.trim_start();
        // Only where the word stands alone: "Done with two of three" says something.
        if !said.is_empty() && !said.starts_with(['.', '!', ':', '—', '–']) {
            continue;
        }
        let said = said.trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '“' | '(' | '$' | '€' | '₹' | '£' | '#' | '@'));
        let mut chars = said.chars();
        return chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    }
    line.to_string()
}

/// Trim text to at most `max_chars` at a word boundary, appending `…` when cut.
pub fn trim_readable(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 || trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let budget = max_chars.saturating_sub(1);
    let prefix: String = trimmed.chars().take(budget).collect();
    let cut = prefix
        .rfind(char::is_whitespace)
        .filter(|&idx| idx > prefix.len() / 2)
        .map(|idx| prefix[..idx].trim_end_matches([',', ';', ':', '-', '—']))
        .unwrap_or_else(|| prefix.trim_end());
    format!("{cut}…")
}

/// Return the first full plain-text sentence (up to `max_chars`), rather than cutting mid-sentence.
pub fn first_sentence(raw: &str, max_chars: usize) -> String {
    let clean = plain_text(raw);
    if clean.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = clean.chars().collect();
    let len = chars.len();
    for i in 0..len {
        let c = chars[i];
        if !matches!(c, '.' | '!' | '?') {
            continue;
        }
        // Skip decimal numbers like 3.5 or version strings like v1.2.
        if c == '.' && i > 0 && i + 1 < len && chars[i - 1].is_ascii_digit() && chars[i + 1].is_ascii_digit() {
            continue;
        }
        // Must end the string or be followed by whitespace / closing quote / paren.
        let at_end = i + 1 == len;
        let next_is_sep = !at_end && (chars[i + 1].is_whitespace() || matches!(chars[i + 1], '"' | '\'' | ')' | '”' | '’'));
        if !at_end && !next_is_sep {
            continue;
        }
        // Avoid splitting on single-letter abbreviations like "e.g." or "U.S."
        if c == '.' && i >= 1 && chars[i - 1].is_ascii_alphabetic() && (i == 1 || !chars[i - 2].is_ascii_alphabetic()) {
            continue;
        }
        let end = if !at_end && matches!(chars[i + 1], '"' | '\'' | ')' | '”' | '’') {
            i + 2
        } else {
            i + 1
        };
        let sentence: String = chars[..end].iter().collect();
        if sentence.chars().count() <= max_chars {
            return sentence;
        }
        return trim_readable(&sentence, max_chars);
    }
    trim_readable(&clean, max_chars)
}

/// Clean a person's request into a readable task title without boilerplate prefixes.
pub fn clean_task_title(raw: &str) -> String {
    let mut s = plain_text(raw);
    for prefix in [
        "On it — handling ",
        "On it - handling ",
        "On it, handling ",
        "On it — ",
        "On it - ",
        "Queued task:",
        "Queued task :",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim().to_string();
            for suffix in [" now.", " now"] {
                if let Some(inner) = s.strip_suffix(suffix) {
                    s = inner.trim().to_string();
                }
            }
            if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
                || (s.starts_with('“') && s.ends_with('”') && s.chars().count() >= 2)
            {
                let mut cs = s.chars();
                cs.next();
                cs.next_back();
                s = cs.as_str().trim().to_string();
            }
            break;
        }
    }
    trim_readable(&s, 72)
}

/// Formatted alert ready for inbox, desktop, and privacy-safe phone push delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotAlert {
    pub kind: &'static str,
    pub title: String,
    pub push_title: String,
    pub body: String,
    pub push_body: &'static str,
    pub route: String,
    pub dedup_key: String,
}

/// Build an honest, plain-text alert from a bot session's status and verification outcome.
/// Never claims "Done" or "finished" when verification failed (`verified == Some(false)`).
pub fn format_bot_alert(
    bot_id: &str,
    bot_name: &str,
    session_id: &str,
    status: &str,
    verified: Option<bool>,
    task: &str,
    reply_or_error: &str,
) -> Option<BotAlert> {
    let (kind, prefix, push_body) = match (status, verified) {
        // It ended normally, but nothing on screen confirmed the result.
        ("done", Some(false)) => (
            "bot_done",
            "Please check",
            "Open Taskmaster to check the result.",
        ),
        ("done", _) => (
            "bot_done",
            "Done",
            "Open Taskmaster to see the result.",
        ),
        ("needs_human" | "paused", _) => (
            "bot_needs_human",
            "Needs you",
            "Needs your input. Open Taskmaster to reply.",
        ),
        ("failed", _) => (
            "bot_failed",
            "Could not finish",
            "Open Taskmaster to see what happened.",
        ),
        _ => return None,
    };
    let clean_bot = plain_text(bot_name);
    let subject = clean_task_title(task);
    let title = if subject.is_empty() {
        format!("{prefix}: {clean_bot}")
    } else {
        format!("{prefix}: {subject}")
    };
    let push_title = format!("{prefix}: {clean_bot}");
    let body_src = if reply_or_error.trim().is_empty() { task } else { reply_or_error };
    let body = first_sentence(body_src, 200);
    let route = format!("/?bot={bot_id}&turn={session_id}");
    let dedup_key = format!("bot:{session_id}:{kind}");
    Some(BotAlert {
        kind,
        title,
        push_title,
        body,
        push_body,
        route,
        dedup_key,
    })
}

const ALERT_DEDUP_CAP: usize = 512;

struct AlertDedup {
    seen: HashSet<String>,
    order: VecDeque<String>,
}

fn alert_dedup() -> &'static Mutex<AlertDedup> {
    static DEDUP: OnceLock<Mutex<AlertDedup>> = OnceLock::new();
    DEDUP.get_or_init(|| {
        Mutex::new(AlertDedup {
            seen: HashSet::new(),
            order: VecDeque::new(),
        })
    })
}

/// Record `dedup_key` if it has not alerted yet. Returns `true` on the first call
/// and `false` on duplicates. Bounded to 512 keys in O(1).
pub fn mark_alert_once(dedup_key: &str) -> bool {
    let key = dedup_key.trim();
    if key.is_empty() {
        return true;
    }
    let mut guard = alert_dedup().lock().unwrap();
    if guard.seen.contains(key) {
        return false;
    }
    if guard.order.len() >= ALERT_DEDUP_CAP
        && let Some(oldest) = guard.order.pop_front()
    {
        guard.seen.remove(&oldest);
    }
    guard.seen.insert(key.to_string());
    guard.order.push_back(key.to_string());
    true
}

/// Push an inbox notification at most once per `dedup_key`.
pub fn push_inbox_once(
    dedup_key: &str,
    kind: &str,
    title: &str,
    detail: &str,
    route: Option<&str>,
) -> bool {
    if !mark_alert_once(dedup_key) {
        return false;
    }
    push_inbox(kind, title, detail, route);
    true
}

#[cfg(test)]
type DesktopHook = Box<dyn FnMut(&str, &str) -> bool>;

#[cfg(test)]
std::thread_local! {
    static TEST_DESKTOP_HOOK: std::cell::RefCell<Option<DesktopHook>> =
        const { std::cell::RefCell::new(None) };
    static TEST_DESKTOP_AVAILABLE: std::cell::RefCell<Option<bool>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_desktop_sink<R>(
    available: bool,
    sink: impl FnMut(&str, &str) -> bool + 'static,
    f: impl FnOnce() -> R,
) -> R {
    struct Guard(Option<bool>, Option<DesktopHook>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_DESKTOP_AVAILABLE.with(|c| *c.borrow_mut() = self.0.take());
            TEST_DESKTOP_HOOK.with(|c| *c.borrow_mut() = self.1.take());
        }
    }
    let prev_avail = TEST_DESKTOP_AVAILABLE.with(|c| c.replace(Some(available)));
    let prev_hook = TEST_DESKTOP_HOOK.with(|c| c.replace(Some(Box::new(sink))));
    let _guard = Guard(prev_avail, prev_hook);
    f()
}

/// Whether OS desktop notifications can be delivered on this machine right now.
/// Zero network calls; cached for the process lifetime outside tests.
pub fn desktop_available() -> bool {
    #[cfg(test)]
    {
        if let Some(v) = TEST_DESKTOP_AVAILABLE.with(|c| *c.borrow()) {
            return v;
        }
        false
    }
    #[cfg(not(test))]
    {
        static AVAIL: OnceLock<bool> = OnceLock::new();
        *AVAIL.get_or_init(|| {
            #[cfg(target_os = "linux")]
            {
                let has_display = std::env::var_os("DISPLAY").is_some()
                    || std::env::var_os("WAYLAND_DISPLAY").is_some();
                let has_bin = std::env::var_os("PATH").is_some_and(|paths| {
                    std::env::split_paths(&paths).any(|dir| dir.join("notify-send").is_file())
                });
                has_display && has_bin
            }
            #[cfg(target_os = "macos")]
            {
                Path::new("/usr/bin/osascript").is_file()
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                false
            }
        })
    }
}

/// Try to deliver an OS desktop notification. Returns `true` only if delivery was actually
/// accepted/spawned (never spawns a real OS command in `#[cfg(test)]`).
pub fn try_send_desktop(title: &str, detail: &str) -> bool {
    let clean_title = plain_text(title);
    let clean_detail = plain_text(detail);
    #[cfg(test)]
    {
        let avail = TEST_DESKTOP_AVAILABLE.with(|c| *c.borrow()).unwrap_or(false);
        if !avail {
            return false;
        }
        TEST_DESKTOP_HOOK.with(|c| {
            if let Some(ref mut hook) = *c.borrow_mut() {
                hook(&clean_title, &clean_detail)
            } else {
                false
            }
        })
    }
    #[cfg(not(test))]
    {
        if !desktop_available() {
            return false;
        }
        send_desktop_os_only(&clean_title, &clean_detail)
    }
}

/// Extract a bot ID from a notification route such as `/?bot=<id>`, `/inbox?bot=<id>&card=...`,
/// `/bots?bot=<id>`, or `/bots/<id>`.
pub fn bot_id_from_route(route: &str) -> Option<String> {
    let trimmed = route.trim();
    if let Some((_, query)) = trimmed.split_once('?') {
        let query = query.split('#').next().unwrap_or(query);
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "bot"
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_string());
            }
        }
    }
    let path = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    if let Some(rest) = path.strip_prefix("/bots/") {
        let seg = rest.split('/').next().unwrap_or("").trim();
        if !seg.is_empty() {
            return Some(seg.to_string());
        }
    }
    None
}

/// Effective bot ID associated with a notification, from `bot_id` or its `route`.
pub fn notification_bot_id(item: &InboxNotification) -> Option<String> {
    if let Some(ref bid) = item.bot_id {
        let trimmed = bid.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    item.route.as_deref().and_then(bot_id_from_route)
}

/// Filter notifications to exclude deleted bots and compute the unread count
/// from that exact visible list.
pub fn visible_feed(
    mut items: Vec<InboxNotification>,
    existing_bot_ids: &HashSet<String>,
) -> (Vec<InboxNotification>, usize) {
    items.retain(|item| match notification_bot_id(item) {
        Some(bid) => existing_bot_ids.contains(&bid),
        None => true,
    });
    let unread = items.iter().filter(|i| !i.read).count();
    (items, unread)
}

fn inbox_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn memory_inbox() -> &'static std::sync::Mutex<Vec<InboxNotification>> {
    static MEM: std::sync::OnceLock<std::sync::Mutex<Vec<InboxNotification>>> = std::sync::OnceLock::new();
    MEM.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(test)]
std::thread_local! {
    static TEST_INBOX_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn with_test_inbox_path<R>(override_path: Option<PathBuf>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_INBOX_PATH.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_INBOX_PATH.with(|cell| cell.replace(override_path));
    let _guard = Guard(prev);
    f()
}

fn inbox_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        TEST_INBOX_PATH.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".taskmaster").join("notifications-feed.json"))
    }
}

static INBOX_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

type InboxCacheEntry = (PathBuf, Option<(u64, u128)>, Vec<InboxNotification>);
static INBOX_CACHE: OnceLock<Mutex<Option<InboxCacheEntry>>> = OnceLock::new();

fn inbox_file_stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), mtime))
}

/// Monotonic revision bumped on every inbox mutation, for cheap ETag / cache validation.
pub fn inbox_rev() -> u64 {
    INBOX_REV.load(std::sync::atomic::Ordering::Acquire)
}

fn load_inbox_locked(path: Option<&Path>) -> Vec<InboxNotification> {
    if let Some(p) = path {
        let stamp = inbox_file_stamp(p);
        let cache = INBOX_CACHE.get_or_init(|| Mutex::new(None));
        if let Some((ref cp, cstamp, ref items)) = *cache.lock().unwrap()
            && cp == p
            && cstamp == stamp
        {
            return items.clone();
        }
        let items: Vec<InboxNotification> = crate::log::read_private(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        *cache.lock().unwrap() = Some((p.to_path_buf(), stamp, items.clone()));
        items
    } else {
        memory_inbox().lock().unwrap().clone()
    }
}

fn save_inbox_locked(path: Option<&Path>, items: &[InboxNotification]) {
    if let Some(p) = path {
        let _ = crate::log::write_private_json(p, &items);
        let stamp = inbox_file_stamp(p);
        let cache = INBOX_CACHE.get_or_init(|| Mutex::new(None));
        *cache.lock().unwrap() = Some((p.to_path_buf(), stamp, items.to_vec()));
    } else {
        *memory_inbox().lock().unwrap() = items.to_vec();
    }
    INBOX_REV.fetch_add(1, std::sync::atomic::Ordering::Release);
}

pub fn push_inbox(kind: &str, title: &str, detail: &str, route: Option<&str>) {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    let mut items = load_inbox_locked(path.as_deref());
    let id = format!(
        "ntf-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
                .to_string()
        })
    );
    items.insert(
        0,
        InboxNotification {
            id,
            kind: kind.to_string(),
            title: crate::redact::redact_with_runtime(title).into_owned(),
            detail: crate::redact::redact_with_runtime(detail).into_owned(),
            route: route.map(str::to_string),
            bot_id: route.and_then(bot_id_from_route),
            created_at: crate::time::rfc3339_now(),
            read: false,
        },
    );
    items.truncate(60);
    save_inbox_locked(path.as_deref(), &items);
}

/// Remove all inbox notifications pointing to a deleted bot.
pub fn remove_for_bot(bot_id: &str) -> usize {
    let target = bot_id.trim();
    if target.is_empty() {
        return 0;
    }
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    let mut items = load_inbox_locked(path.as_deref());
    let before = items.len();
    items.retain(|item| notification_bot_id(item).as_deref() != Some(target));
    let removed = before.saturating_sub(items.len());
    if removed > 0 {
        save_inbox_locked(path.as_deref(), &items);
    }
    removed
}

pub fn list_inbox() -> Vec<InboxNotification> {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    load_inbox_locked(path.as_deref())
}

pub fn mark_inbox_read(id: Option<&str>) -> Vec<InboxNotification> {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    let mut items = load_inbox_locked(path.as_deref());
    for item in &mut items {
        if id.is_none_or(|target| target == item.id) {
            item.read = true;
        }
    }
    save_inbox_locked(path.as_deref(), &items);
    items
}

pub fn clear_inbox() {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    save_inbox_locked(path.as_deref(), &[]);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub desktop: bool,
    /// Optional HTTPS webhook URL (localhost permitted in tests).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub on_approval: bool,
    pub on_limit: bool,
    pub on_finish: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            desktop: false,
            webhook_url: None,
            on_approval: true,
            on_limit: true,
            on_finish: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    ApprovalWaiting,
    LimitHit,
    RunFinished,
}

impl NotifyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApprovalWaiting => "approval_waiting",
            Self::LimitHit => "limit_hit",
            Self::RunFinished => "run_finished",
        }
    }
}

fn config_path(project: &Path) -> PathBuf {
    project.join(".taskmaster").join("notifications.json")
}

pub fn load(project: &Path) -> NotificationConfig {
    std::fs::read(config_path(project))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(project: &Path, cfg: &NotificationConfig) -> anyhow::Result<()> {
    if let Some(ref url) = cfg.webhook_url {
        let u = url.trim();
        if !(u.is_empty()
            || u.starts_with("https://")
            || u.starts_with("http://127.0.0.1")
            || u.starts_with("http://localhost"))
        {
            anyhow::bail!("webhook_url must start with https://");
        }
    }
    let path = config_path(project);
    crate::log::write_private_json(&path, cfg)?;
    Ok(())
}

/// Dispatch desktop and/or webhook notification if enabled for `kind`.
pub async fn dispatch(
    cfg: &NotificationConfig,
    kind: NotifyKind,
    run_id: &str,
    title: &str,
    detail: &str,
) -> anyhow::Result<bool> {
    let enabled = match kind {
        NotifyKind::ApprovalWaiting => cfg.on_approval,
        NotifyKind::LimitHit => cfg.on_limit,
        NotifyKind::RunFinished => cfg.on_finish,
    };
    if !enabled {
        return Ok(false);
    }
    let mut sent = false;
    let route = if run_id.starts_with("comp-") {
        Some(format!("/computer?session={run_id}"))
    } else if !run_id.is_empty() && run_id != "test" {
        Some(format!("/runs/{run_id}"))
    } else {
        None
    };
    push_inbox(kind.as_str(), title, detail, route.as_deref());
    if cfg.desktop {
        send_desktop_os_only(title, detail);
        sent = true;
    }
    if let Some(url) = cfg.webhook_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        let payload = json!({
            "event": kind.as_str(),
            "run_id": run_id,
            "title": title,
            "detail": crate::secrets::redact_text(detail),
            "at": crate::time::rfc3339_now(),
        });
        let url = url.to_string();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
            agent.post(&url).send_json(payload).map_err(|err| match err {
                ureq::Error::Status(code, _) => anyhow::anyhow!("webhook returned HTTP {code}"),
                ureq::Error::Transport(t) => anyhow::anyhow!("webhook request failed: {t}"),
            })?;
            Ok(())
        })
        .await??;
        sent = true;
    }
    Ok(sent)
}

pub(crate) fn send_desktop(title: &str, detail: &str) {
    push_inbox("desktop", title, detail, Some("/computer"));
    if !cfg!(test) {
        send_desktop_os_only(title, detail);
    }
}

/// Record a single inbox notification and optionally deliver OS desktop / webhook alerts
/// without duplicating the inbox entry.
pub fn notify_once(
    project: Option<&Path>,
    kind: &str,
    title: &str,
    detail: &str,
    route: Option<&str>,
    send_desktop_os: bool,
) {
    push_inbox(kind, title, detail, route);
    if send_desktop_os && !cfg!(test) {
        send_desktop_os_only(title, detail);
    }
    if let Some(proj) = project {
        let cfg = load(proj);
        if let Some(url) = cfg.webhook_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let payload = json!({
                "event": kind,
                "title": crate::redact::redact_with_runtime(title),
                "detail": crate::redact::redact_with_runtime(detail),
                "route": route,
                "at": crate::time::rfc3339_now(),
            });
            let url = url.to_string();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
                    let _ = agent.post(&url).send_json(payload);
                });
            }
        }
    }
}

fn send_desktop_os_only(title: &str, detail: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        Command::new("notify-send")
            .args([title, detail])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification {:?} with title {:?}",
            detail, title
        );
        Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (title, detail);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn webhook_receives_redacted_notification_payload() {
        let received: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let slot = received.clone();
        let app = Router::new().route(
            "/hook",
            post(move |Json(body): Json<serde_json::Value>| async move {
                slot.lock().unwrap().push(body);
                "ok"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let cfg = NotificationConfig {
            desktop: false,
            webhook_url: Some(format!("http://{addr}/hook")),
            on_approval: true,
            on_limit: true,
            on_finish: true,
        };
        let sent = dispatch(
            &cfg,
            NotifyKind::RunFinished,
            "run-7",
            "Run finished",
            "Completed with token Bearer secret_token_1234567890",
        )
        .await
        .unwrap();
        assert!(sent);

        let items = received.lock().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["event"], "run_finished");
        assert_eq!(items[0]["run_id"], "run-7");
        assert!(!items[0]["detail"].as_str().unwrap().contains("secret_token_1234567890"));
        srv.abort();
    }

    #[test]
    fn visible_feed_computes_unread_from_same_list_and_drops_deleted_bots() {
        let dir = std::env::temp_dir().join(format!("tm-notify-feed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("notifications-feed.json");

        with_test_inbox_path(Some(path.clone()), || {
            push_inbox("bot_done", "Alive finished", "All set", Some("/?bot=bot-alive"));
            push_inbox("draft_ready", "Deleted draft", "Draft ready", Some("/inbox?bot=bot-gone&card=c1"));
            push_inbox("watch_paused", "Deleted watch", "Paused", Some("/bots?bot=bot-gone"));
            push_inbox("run_finished", "Global run", "Built cleanly", Some("/runs/r1"));

            let all = list_inbox();
            assert_eq!(all.len(), 4);

            let existing = HashSet::from(["bot-alive".to_string()]);
            let (visible, unread) = visible_feed(all, &existing);
            assert_eq!(visible.len(), 2);
            assert_eq!(unread, 2);
            assert_eq!(unread, visible.iter().filter(|i| !i.read).count());
            assert!(visible.iter().all(|i| notification_bot_id(i).as_deref() != Some("bot-gone")));

            // Marking one visible item read reduces unread on the exact same visible list.
            let after_read = mark_inbox_read(Some(&visible[0].id));
            let (vis2, unread2) = visible_feed(after_read, &existing);
            assert_eq!(vis2.len(), 2);
            assert_eq!(unread2, 1);

            // Deleting a bot removes its persisted notifications.
            assert_eq!(remove_for_bot("bot-gone"), 2);
            assert_eq!(list_inbox().len(), 2);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_text_strips_markdown_and_keeps_link_labels() {
        let raw = "## **I couldn't confirm** [the report](https://example.com/r) with `curl`.\n- Second item";
        let clean = plain_text(raw);
        assert_eq!(clean, "I couldn't confirm the report with curl. Second item");
        assert!(!clean.contains("**"));
        assert!(!clean.contains("https://example.com/r"));
        // Preserves underscores inside identifiers.
        assert_eq!(plain_text("check _this_ `foo_bar` now"), "check this foo_bar now");
    }

    #[test]
    fn a_phone_shows_the_outcome_first_and_keeps_the_lines() {
        let raw = "Done! ✅ **There's mail from UMass.**\n\n---\n### Two mails\n- **Visa office:** your [I-20](https://e.com/x) is fine\n- Admissions: check the portal\n\n| Day | Time |\n|---|---|\n| Mon | 9:00 |\n1. Reply";
        assert_eq!(phone_text(raw, 600), "There's mail from UMass.\nTwo mails\n• Visa office: your I-20 is fine\n• Admissions: check the portal\nDay · Time\nMon · 9:00\n1. Reply");
        assert_eq!(phone_text("All done!\n\nThe file is on your desktop.", 600), "The file is on your desktop.");
        assert_eq!(phone_text("Done.", 600), "Done.");
        assert_eq!(phone_text("Done with two of three.", 600), "Done with two of three.");
        assert_eq!(phone_text("Surely it rains.", 600), "Surely it rains.");
        assert_eq!(phone_text("Great news — the build is green", 600), "The build is green");
        assert_eq!(phone_text("Sure", 600), "Sure");
        assert_eq!(phone_text("👍", 600), "👍");
        assert_eq!(phone_text("İstanbul is sunny", 600), "İstanbul is sunny");
        assert!(phone_text(&"word ".repeat(300), 100).ends_with('…'));
        let once = phone_text(raw, 600);
        assert_eq!(phone_text(&once, 600), once, "a second pass changes nothing");
    }

    #[test]
    fn first_sentence_returns_complete_first_sentence_not_mid_cut() {
        let raw = "**I couldn't confirm the booking.** The airline site timed out after 3.5 seconds. Try again later.";
        assert_eq!(first_sentence(raw, 200), "I couldn't confirm the booking.");
        let decimal = "Latency dropped to 3.5 seconds on the server. Everything else is steady.";
        assert_eq!(first_sentence(decimal, 200), "Latency dropped to 3.5 seconds on the server.");
    }

    #[test]
    fn clean_task_title_removes_on_it_handling_and_trims_cleanly() {
        assert_eq!(
            clean_task_title("On it — handling \"yo open my calendar and check tomorrow\" now."),
            "yo open my calendar and check tomorrow"
        );
        let long = "Please summarize the quarterly engineering report and compare it with last year's targets for every team";
        let title = clean_task_title(long);
        assert!(title.chars().count() <= 72);
        assert!(title.ends_with('…'));
        assert!(!title.contains("On it"));
    }

    #[test]
    fn format_bot_alert_reflects_status_and_verification_with_turn_route() {
        let unverified = format_bot_alert(
            "taskmaster-pa",
            "Taskmaster",
            "comp-a1b2",
            "done",
            Some(false),
            "Book dinner",
            "**I couldn't confirm** the reservation. Please check OpenTable.",
        )
        .unwrap();
        assert_eq!(unverified.kind, "bot_done");
        assert!(unverified.title.starts_with("Please check:"));
        assert!(!unverified.title.to_ascii_lowercase().contains("finished"));
        assert_eq!(unverified.body, "I couldn't confirm the reservation.");
        assert_eq!(unverified.route, "/?bot=taskmaster-pa&turn=comp-a1b2");
        assert_eq!(unverified.push_body, "Open Taskmaster to check the result.");

        let done = format_bot_alert(
            "taskmaster-pa",
            "Taskmaster",
            "comp-c3d4",
            "done",
            Some(true),
            "Check inbox",
            "Found 2 urgent emails from [Alex](https://mail.example.com/1). Nothing else.",
        )
        .unwrap();
        assert_eq!(done.kind, "bot_done");
        assert_eq!(done.title, "Done: Check inbox");
        assert_eq!(done.body, "Found 2 urgent emails from Alex.");
        assert_eq!(done.route, "/?bot=taskmaster-pa&turn=comp-c3d4");
        assert_eq!(done.push_body, "Open Taskmaster to see the result.");

        let waiting = format_bot_alert(
            "taskmaster-pa",
            "Taskmaster",
            "comp-e5f6",
            "needs_human",
            None,
            "Sign in to Gmail",
            "Please complete 2FA in Chrome.",
        )
        .unwrap();
        assert_eq!(waiting.kind, "bot_needs_human");
        assert_eq!(waiting.title, "Needs you: Sign in to Gmail");
        assert_eq!(waiting.route, "/?bot=taskmaster-pa&turn=comp-e5f6");
        assert_eq!(waiting.push_body, "Needs your input. Open Taskmaster to reply.");
    }

    #[test]
    fn same_alert_event_never_fires_twice() {
        let dir = std::env::temp_dir().join(format!("tm-notify-dedup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("notifications-feed.json");
        with_test_inbox_path(Some(path), || {
            let key = format!("test-dedup-{}", std::process::id());
            assert!(push_inbox_once(&key, "bot_done", "Done: X", "All set.", Some("/?bot=b&turn=t1")));
            assert!(!push_inbox_once(&key, "bot_done", "Done: X", "All set.", Some("/?bot=b&turn=t1")));
            assert_eq!(list_inbox().len(), 1);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
