//! Daily morning catch-up, follow-ups ("waiting for a reply"), quiet hours, and daily limits.
//!
//! Driven by the existing 10-second scheduler tick in [`crate::scheduler::spawn_runner`]:
//! - **Morning catch-up:** once a day at the person's chosen local time, the default bot posts
//!   a short message (`origin: "checkin"`, `title: "Morning catch-up"`, empty `task`, `status: "done"`)
//!   built strictly from stored state with zero model calls and at most five lines. Nothing to say
//!   means no message. State is persisted atomically in `~/.taskmaster/checkins.json` (`0600`) so
//!   it fires at most once per day across restarts, sleep, clock changes, and repeated ticks in
//!   the same minute.
//! - **Waiting for a reply (`follow_up`):** stored as a [`crate::scheduler::ComputerRoutine`] with
//!   `kind: "follow_up"` and `follow_up: { who, about, where, until }`. Runs at most every 30
//!   minutes using a read-only silent probe with the commit gate refusing every send/post/pay/delete.
//!   When the probe replies `NOTHING_NEW` (alone or surrounded by chatter), it leaves zero trace:
//!   no session, no live stream event, no notification, no history, and no provider transcript.
//!   When an answer arrives, it posts one message (`origin: "promise"`, e.g. `"Priya replied"`)
//!   and ends the follow-up. At `until` with no answer, it posts once from stored state and ends.
//! - **Quiet hours and daily limit:** cover everything a bot starts on its own when check-ins are
//!   enabled. Held messages join the next catch-up. Approvals and failures of things the person
//!   asked for are never limited. When check-ins are off, morning catch-ups and autonomous check-ins
//!   do not post, while follow-ups the person asked for still run.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};
use tm_harness::{DictionaryAccess, HarnessEvent, PermissionGate, WorkerTask, WorktreeGate};
use tokio::sync::mpsc;

use crate::browser_cdp::BrowserCdpTools;
use crate::computer_team::{ComputerSession, ComputerSettings, ComputerTeamManager, Origin};
use crate::computer_use::ComputerTools;
use crate::live::Live;
use crate::scheduler::{ComputerRoutine, WallClock};
use crate::settings::Settings;
use crate::store::Records;
use crate::web_access::WebTools;

pub const DEFAULT_CHECKIN_TIME: &str = "08:30";
pub const DEFAULT_CHECKIN_QUIET: &str = "22:00-07:00";
pub const DEFAULT_CHECKIN_DAILY_LIMIT: u32 = 3;
pub const MAX_CHECKIN_DAILY_LIMIT: u32 = 20;
pub const MAX_CATCHUP_LINES: usize = 5;
pub const MAX_HELD_MESSAGES: usize = 32;
/// Minimum interval between follow-up checks (30 minutes).
pub const FOLLOW_UP_MIN_INTERVAL_SECS: u64 = 30 * 60;
/// Maximum look-ahead horizon for a follow-up `until` (90 days).
pub const MAX_FOLLOW_UP_HORIZON_SECS: u64 = 90 * 86_400;
/// Internal sentinel indicating a follow-up check found nothing new. Must never reach a person.
pub const NOTHING_NEW_TOKEN: &str = "NOTHING_NEW";

/// First line of a check that saw the reply itself. Without it nothing is reported as a reply.
pub const REPLY_FOUND_TOKEN: &str = "REPLY_FOUND";
/// The check could not look at all.
pub const CANNOT_LOOK_TOKEN: &str = "CANNOT_LOOK";

/// Parse `"HH:MM"` (24-hour clock) into `(hour, minute)`.
pub fn parse_hhmm(raw: &str) -> Option<(u32, u32)> {
    let (h_s, m_s) = raw.trim().split_once(':')?;
    let h: u32 = h_s.trim().parse().ok()?;
    let m: u32 = m_s.trim().parse().ok()?;
    (h < 24 && m < 60).then_some((h, m))
}

/// Normalize a check-in time (`"HH:MM"`) or fall back to [`DEFAULT_CHECKIN_TIME`].
pub fn sanitize_checkin_time(raw: &str) -> String {
    match parse_hhmm(raw) {
        Some((h, m)) => format!("{h:02}:{m:02}"),
        None => DEFAULT_CHECKIN_TIME.to_string(),
    }
}

/// Normalize quiet hours (`"HH:MM-HH:MM"`) or fall back to [`DEFAULT_CHECKIN_QUIET`].
pub fn sanitize_checkin_quiet(raw: &str) -> String {
    if let Some((start_s, end_s)) = raw.trim().split_once('-')
        && let (Some((sh, sm)), Some((eh, em))) = (parse_hhmm(start_s), parse_hhmm(end_s))
    {
        return format!("{sh:02}:{sm:02}-{eh:02}:{em:02}");
    }
    DEFAULT_CHECKIN_QUIET.to_string()
}

/// Clamp the daily proactive message limit to `1..=MAX_CHECKIN_DAILY_LIMIT`.
pub fn sanitize_daily_limit(raw: u32) -> u32 {
    raw.clamp(1, MAX_CHECKIN_DAILY_LIMIT)
}

/// Local calendar date `"YYYY-MM-DD"` from UTC seconds + local UTC offset.
pub fn local_date_of(unix_secs: u64, offset_secs: i64) -> String {
    let shifted = (unix_secs as i64 + offset_secs).max(0) as u64;
    let (y, m, d, _, _, _, _) = crate::time::utc_components(shifted);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Local `"HH:MM"` from UTC seconds + local UTC offset.
pub fn local_hhmm_of(unix_secs: u64, offset_secs: i64) -> String {
    let shifted = (unix_secs as i64 + offset_secs).max(0) as u64;
    let (_, _, _, h, m, _, _) = crate::time::utc_components(shifted);
    format!("{h:02}:{m:02}")
}

/// Structured "waiting for a reply" contract stored on [`ComputerRoutine::follow_up`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUpSpec {
    pub who: String,
    pub about: String,
    #[serde(rename = "where", default)]
    pub where_to_look: String,
    /// RFC 3339 UTC timestamp when watching stops.
    pub until: String,
    /// Parsed UTC epoch seconds for O(1) expiry checks on each tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_unix: Option<u64>,
}

impl FollowUpSpec {
    /// Effective stop timestamp in UTC seconds.
    pub fn effective_until_unix(&self) -> Option<u64> {
        self.until_unix
            .or_else(|| crate::time::parse_rfc3339(&self.until))
    }

    /// Normalize fields and validate that `who`, `about`, `where`, and future `until` are present.
    pub fn normalize_and_validate(&mut self, now: &WallClock, min_delay_secs: u64) -> Result<()> {
        self.who = self.who.trim().chars().take(120).collect();
        self.about = self.about.trim().chars().take(240).collect();
        self.where_to_look = self.where_to_look.trim().chars().take(240).collect();
        if self.who.is_empty() {
            bail!("follow_up requires `who`");
        }
        if self.about.is_empty() {
            bail!("follow_up requires `about`");
        }
        if self.where_to_look.is_empty() {
            bail!("follow_up requires `where`");
        }
        let ts = if let Some(existing_ts) = self.until_unix {
            if existing_ts < now.unix_secs.saturating_add(min_delay_secs) {
                bail!("follow_up `until` must be at least {min_delay_secs}s in the future");
            }
            if existing_ts > now.unix_secs.saturating_add(MAX_FOLLOW_UP_HORIZON_SECS) {
                bail!("follow_up `until` cannot be more than 90 days in the future");
            }
            existing_ts
        } else {
            let until_raw = self.until.trim();
            if until_raw.is_empty() {
                bail!("follow_up requires `until`");
            }
            let (parsed, _) = crate::scheduler::parse_future_when(
                Some(until_raw),
                None,
                now,
                min_delay_secs,
            )?;
            parsed
        };
        self.until_unix = Some(ts);
        self.until = crate::time::rfc3339(ts);
        Ok(())
    }

    /// Human-readable default routine name shown in Promises.
    pub fn default_routine_name(&self) -> String {
        format!("Waiting for {}, about {}", self.who.trim(), self.about.trim())
            .chars()
            .take(80)
            .collect()
    }

    /// Plain session title when a reply is found (e.g. `"Priya replied"`).
    pub fn found_title(&self) -> String {
        let who = sanitize_fragment(&self.who, 60);
        if who.is_empty() {
            "Reply arrived".into()
        } else {
            format!("{who} replied")
        }
    }

    /// Plain session title when `until` passes with no reply.
    pub fn expired_title(&self) -> String {
        let who = sanitize_fragment(&self.who, 60);
        if who.is_empty() {
            "Follow-up ended".into()
        } else {
            format!("No reply from {who}")
        }
    }

    /// Plain stored-state message posted once when `until` passes with no reply.
    pub fn expired_message(&self, now: &WallClock) -> String {
        let who = sanitize_fragment(&self.who, 80);
        let about = sanitize_fragment(&self.about, 120);
        let until_label = self
            .effective_until_unix()
            .map(|ts| local_hhmm_of(ts, now.offset_secs))
            .unwrap_or_else(|| local_hhmm_of(now.unix_secs, now.offset_secs));
        let who_part = if who.is_empty() { "the contact" } else { who.as_str() };
        let about_part = if about.is_empty() {
            String::new()
        } else {
            format!(" about {about}")
        };
        format!("No reply from {who_part}{about_part} by {until_label}. Stopped waiting.")
    }
}

/// Build the read-only instruction prompt for a follow-up check.
///
/// `since` is when the person asked. An older message from the same person is not the reply.
pub fn build_follow_up_prompt(spec: &FollowUpSpec, now: &WallClock, since: Option<u64>) -> String {
    let since_line = since
        .map(|ts| format!("- Asked at: {}. Only a message that arrived after this counts.\n         ", crate::scheduler::format_local_unix(ts, now)))
        .unwrap_or_default();
    let until_local = spec
        .effective_until_unix()
        .map(|ts| crate::scheduler::format_local_unix(ts, now))
        .unwrap_or_else(|| spec.until.clone());
    format!(
        "Check whether a reply has arrived. The user asked you to watch for it.\n\
         - Waiting for: {}\n\
         - About: {}\n\
         - Where to look: {}\n\
         - Stop watching at: {}\n\
         {since_line}\n\
         STRICT RULES:\n\
         1. READ ONLY. Only look in {} to check whether {} has replied about {}.\n\
         2. NEVER send, post, submit, reply, pay, or delete anything. If you find a reply, \
         summarize what they said and optionally include a suggested draft reply in your text for the user to review — never send it.\n\
         3. If there is NO new reply from {} about {}, reply with ONLY the single word: {NOTHING_NEW_TOKEN}\n\
         Do not add any explanation, punctuation, markdown, or extra words around {NOTHING_NEW_TOKEN}.\n\
         4. If {} HAS replied, write {REPLY_FOUND_TOKEN} alone on the first line, then a short plain-English update for the user on the next lines. \
         Only do this when you have seen the reply itself. Never include tool names, engine names, internal IDs, or the word {NOTHING_NEW_TOKEN}.\n\
         5. If you could not look (a sign-in page, a page that does not open, no access), write {CANNOT_LOOK_TOKEN} and nothing else. Never guess.",
        spec.who,
        spec.about,
        spec.where_to_look,
        until_local,
        spec.where_to_look,
        spec.who,
        spec.about,
        spec.who,
        spec.about,
        spec.who,
    )
}

/// Classification of a follow-up probe's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpReply {
    /// Silent: nothing new; must leave zero trace in reply, stream, history, notifications, or later context.
    NothingNew,
    /// Neither a reply nor its absence was seen: the look failed. Never told as news.
    Unclear,
    /// A real reply was found; text is sanitized, redacted, and guaranteed free of `NOTHING_NEW`.
    Found(String),
}

/// Returns `true` if `text` contains the `NOTHING_NEW` sentinel at an ASCII alphanumeric boundary
/// (case-insensitive). Punctuation, markdown (`**NOTHING_NEW**`, `` `NOTHING_NEW` ``, `_NOTHING_NEW_`),
/// quotes, and surrounding words all match so the sentinel can never leak to a person.
pub fn contains_nothing_new(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let needle = "nothing_new";
    let bytes = lower.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = lower[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Decide safely whether a follow-up engine reply means "nothing new" or "reply found".
///
/// If the reply is empty or contains the `NOTHING_NEW` sentinel anywhere (even with extra
/// Anything that does not open with [`REPLY_FOUND_TOKEN`] is [`FollowUpReply::Unclear`]: an answer
/// like "the inbox asked me to sign in" must never become "Priya replied".
/// chatter around it such as `"I checked Gmail, still no reply. NOTHING_NEW"`), it is treated
/// as [`FollowUpReply::NothingNew`] so the sentinel never leaks and chatter never spams the user.
pub fn classify_follow_up_reply(raw: &str) -> FollowUpReply {
    let stripped = crate::computer_team::sanitize_final_reply(raw);
    let trimmed = stripped.trim();
    let (first, rest) = trimmed.split_once('\n').unwrap_or((trimmed, ""));
    let marker = first.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if trimmed.is_empty() || contains_nothing_new(trimmed) {
        // Both markers at once contradict each other: look again rather than lose a real reply.
        return if marker == REPLY_FOUND_TOKEN {
            FollowUpReply::Unclear
        } else {
            FollowUpReply::NothingNew
        };
    }
    if marker != REPLY_FOUND_TOKEN || rest.contains(CANNOT_LOOK_TOKEN) {
        return FollowUpReply::Unclear;
    }
    let redacted = crate::redact::redact_with_runtime(rest.trim());
    let clean = redacted.replace(REPLY_FOUND_TOKEN, "");
    let clean = clean.trim();
    if clean.is_empty() {
        return FollowUpReply::Unclear;
    }
    FollowUpReply::Found(clean.to_string())
}

/// A bot-initiated message held by quiet hours or the daily limit until the next catch-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldMessage {
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub title: String,
    pub summary: String,
    /// `"routine" | "follow_up" | "watch" | "checkin"`
    #[serde(default)]
    pub kind: String,
}

/// Persisted daily catch-up watermark, daily counter, and held messages (`~/.taskmaster/checkins.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckinState {
    /// Local calendar date `"YYYY-MM-DD"` when the daily catch-up was last evaluated/posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_catchup_date: Option<String>,
    /// UTC unix seconds of the last posted catch-up (watermark for "finished since the last one").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_catchup_unix: Option<u64>,
    /// UTC unix seconds when the daily catch-up was last evaluated (guards backward clock jumps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_evaluated_unix: Option<u64>,
    /// Local calendar date `"YYYY-MM-DD"` for [`Self::proactive_sent_today`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_date: Option<String>,
    /// Number of autonomous / bot-initiated messages delivered today.
    #[serde(default)]
    pub proactive_sent_today: u32,
    /// Messages held by quiet hours or daily limit; included in the next catch-up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<HeldMessage>,
}

/// Category of an outgoing bot-initiated message for quiet-hour / daily-limit enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryKind {
    /// Daily morning catch-up.
    CatchUp,
    /// Anything a bot starts on its own (agent-created routines, proactive alerts).
    Autonomous,
    /// A follow-up the person explicitly asked for or agreed to.
    UserFollowUp,
    /// Approval / confirmation / human handoff. Never limited.
    Approval,
    /// Failure of something the person asked for. Never limited.
    UserFailure,
}

/// Result of checking quiet hours, daily limit, and check-in toggle before delivering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryDecision {
    Deliver,
    HoldQuietHours,
    HoldDailyLimit,
    Disabled,
}

/// Result of checking the morning catch-up on a scheduler tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatchupTickOutcome {
    /// Not due (disabled, quiet hours, before chosen time, or already handled today).
    NotDue,
    /// Due today, stored state had nothing to report (no message posted).
    NothingToSay,
    /// Posted the morning catch-up session.
    Posted { session_id: String, text: String },
}

/// Result of handling one follow-up probe reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpDeliveryOutcome {
    /// The check could not tell. The follow-up goes on and the caller treats it as a failed look.
    Unclear,
    /// Probe returned `NOTHING_NEW` (or empty) — zero trace left anywhere.
    Silent,
    /// Reply found and posted to the bot's conversation; follow-up ended.
    Posted { session_id: String, title: String },
    /// Reply found and held (quiet hours or daily limit) for the next catch-up; follow-up ended.
    Held { reason: DeliveryDecision, title: String },
}

/// Pure stored-state snapshot fed into [`build_catchup_text`].
#[derive(Debug, Clone, Default)]
pub struct CatchupInputs {
    pub sessions: Vec<ComputerSession>,
    pub open_cards: Vec<crate::bot_cards::Card>,
    pub routines: Vec<ComputerRoutine>,
    pub held: Vec<HeldMessage>,
    /// When `Some`, only items belonging to bots in this set (or with no bot) are included.
    pub existing_bot_ids: Option<HashSet<String>>,
}

/// Atomic persistent store for check-in state.
pub struct CheckinStore {
    path: Option<PathBuf>,
    state: Mutex<CheckinState>,
}

static GLOBAL_CHECKINS: OnceLock<Arc<CheckinStore>> = OnceLock::new();

impl CheckinStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_CHECKINS.get_or_init(|| {
            let path = if cfg!(test) {
                None
            } else {
                crate::settings::home_dir().map(|h| h.join(".taskmaster").join("checkins.json"))
            };
            Arc::new(Self::open(path))
        })
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let state = path
            .as_deref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<CheckinState>(&b).ok())
            .unwrap_or_default();
        Self {
            path,
            state: Mutex::new(state),
        }
    }

    #[cfg(test)]
    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    pub fn snapshot(&self) -> CheckinState {
        self.state.lock().unwrap().clone()
    }

    fn persist_locked(&self, state: &CheckinState) {
        if let Some(ref p) = self.path
            && let Err(err) = crate::log::write_private_json(p, state)
        {
            crate::log::note(&format!("checkins: could not persist state: {err:#}"));
        }
    }

    /// Decide whether a message of `kind` should deliver now, be held, or be skipped.
    /// Does not mutate state.
    pub fn decide_delivery(
        &self,
        cfg: &ComputerSettings,
        now: &WallClock,
        kind: DeliveryKind,
    ) -> DeliveryDecision {
        let state = self.state.lock().unwrap();
        decide_delivery_from_state(&state, cfg, now, kind)
    }

    /// Atomically evaluate delivery policy and either consume one daily slot (when delivering a
    /// counted proactive message with check-ins enabled) or enqueue `hold_if_blocked` into `held`.
    pub fn try_claim_delivery(
        &self,
        cfg: &ComputerSettings,
        now: &WallClock,
        kind: DeliveryKind,
        hold_if_blocked: Option<HeldMessage>,
    ) -> DeliveryDecision {
        let today = local_date_of(now.unix_secs, now.offset_secs);
        let mut state = self.state.lock().unwrap();
        let decision = decide_delivery_from_state(&state, cfg, now, kind);
        match decision {
            DeliveryDecision::Deliver => {
                if cfg.checkins_enabled
                    && matches!(
                        kind,
                        DeliveryKind::CatchUp | DeliveryKind::Autonomous | DeliveryKind::UserFollowUp
                    )
                {
                    bump_daily_count(&mut state, &today);
                    self.persist_locked(&state);
                }
            }
            DeliveryDecision::HoldQuietHours | DeliveryDecision::HoldDailyLimit => {
                if let Some(msg) = hold_if_blocked
                    && push_held_clean(&mut state, msg)
                {
                    self.persist_locked(&state);
                }
            }
            DeliveryDecision::Disabled => {}
        }
        decision
    }

    /// Hold a message directly so it joins the next catch-up.
    pub fn hold_message(&self, msg: HeldMessage) {
        let mut state = self.state.lock().unwrap();
        if push_held_clean(&mut state, msg) {
            self.persist_locked(&state);
        }
    }

    /// Drop any held messages owned by a deleted bot.
    pub fn remove_held_for_bot(&self, bot_id: &str) -> usize {
        let target = bot_id.trim();
        if target.is_empty() {
            return 0;
        }
        let mut state = self.state.lock().unwrap();
        let before = state.held.len();
        state
            .held
            .retain(|m| m.bot_id.as_deref() != Some(target));
        let removed = before.saturating_sub(state.held.len());
        if removed > 0 {
            self.persist_locked(&state);
        }
        removed
    }

    /// O(1) check on every scheduler tick: returns `true` only when the daily catch-up is due now.
    ///
    /// Cost: 6 ticks/min (every 10s) × 1 check-in schedule = O(1) comparisons with zero disk I/O
    /// and zero scans of sessions, cards, or routines when nothing is due.
    pub fn is_catchup_due(&self, cfg: &ComputerSettings, now: &WallClock) -> bool {
        if !cfg.checkins_enabled {
            return false;
        }
        if crate::watch_engine::in_quiet_hours(Some(&cfg.checkin_quiet), now.hour, now.min) {
            return false;
        }
        let (target_h, target_m) = parse_hhmm(&cfg.checkin_time).unwrap_or((8, 30));
        let now_mins = now.hour * 60 + now.min;
        let target_mins = target_h * 60 + target_m;
        if now_mins < target_mins {
            return false;
        }
        let today = local_date_of(now.unix_secs, now.offset_secs);
        let state = self.state.lock().unwrap();
        if state
            .last_catchup_date
            .as_deref()
            .is_some_and(|d| d >= today.as_str())
        {
            return false;
        }
        if state
            .last_evaluated_unix
            .is_some_and(|prev| now.unix_secs <= prev)
        {
            return false;
        }
        true
    }

    /// Evaluate and, if there is something true to say, post the daily morning catch-up.
    ///
    /// `gather_inputs` is called ONLY when the catch-up is actually due (at most once per day).
    /// Cost on every other tick: 6 ticks/min × 1 check = O(1).
    pub fn run_catchup_if_due(
        &self,
        cfg: &ComputerSettings,
        now: &WallClock,
        team: &ComputerTeamManager,
        project: Option<&Path>,
        gather_inputs: impl FnOnce(u64) -> CatchupInputs,
    ) -> CatchupTickOutcome {
        if !self.is_catchup_due(cfg, now) {
            return CatchupTickOutcome::NotDue;
        }
        let today = local_date_of(now.unix_secs, now.offset_secs);
        let since_unix = {
            let state = self.state.lock().unwrap();
            if state
                .last_catchup_date
                .as_deref()
                .is_some_and(|d| d >= today.as_str())
                || state
                    .last_evaluated_unix
                    .is_some_and(|prev| now.unix_secs <= prev)
            {
                return CatchupTickOutcome::NotDue;
            }
            state
                .last_catchup_unix
                .unwrap_or_else(|| now.unix_secs.saturating_sub(86_400))
        };

        let mut inputs = gather_inputs(since_unix);

        let maybe_text = {
            let mut state = self.state.lock().unwrap();
            // Re-verify under lock so two concurrent ticks can never post twice.
            if state
                .last_catchup_date
                .as_deref()
                .is_some_and(|d| d >= today.as_str())
                || state
                    .last_evaluated_unix
                    .is_some_and(|prev| now.unix_secs <= prev)
            {
                return CatchupTickOutcome::NotDue;
            }
            if !state.held.is_empty() {
                let mut combined = state.held.clone();
                combined.extend(inputs.held);
                inputs.held = combined;
            }
            let text = build_catchup_text(&inputs, since_unix, now);
            state.last_catchup_date = Some(today.clone());
            state.last_evaluated_unix = Some(now.unix_secs);
            if text.is_some() {
                state.last_catchup_unix = Some(now.unix_secs);
                state.held.clear();
                bump_daily_count(&mut state, &today);
            } else if !state.held.is_empty() {
                // Any held messages remaining when text is None belonged to deleted bots or scrubbed empty.
                state.held.clear();
            }
            self.persist_locked(&state);
            text
        };

        let Some(text) = maybe_text else {
            return CatchupTickOutcome::NothingToSay;
        };

        let title = if now.hour < 12 { "Morning catch-up" } else { "Catch-up" };
        let session = team.post_bot_message(
            Some(crate::bots::DEFAULT_BOT_ID),
            Origin::checkin(title),
            text.clone(),
            now.unix_secs,
        );
        let preview = text
            .lines()
            .next()
            .unwrap_or("Morning catch-up")
            .chars()
            .take(180)
            .collect::<String>();
        let route = format!("/?bot={}", session.bot_id);
        crate::notify::notify_once(
            project,
            "checkin",
            title,
            &preview,
            Some(&route),
            cfg.routine_notifications,
        );
        let _ = team.bot_alerts.send(crate::push::Note {
            title: title.into(),
            body: preview,
            path: route,
            tag: format!("checkin-{}", session.id),
        });
        CatchupTickOutcome::Posted {
            session_id: session.id,
            text,
        }
    }
}

fn decide_delivery_from_state(
    state: &CheckinState,
    cfg: &ComputerSettings,
    now: &WallClock,
    kind: DeliveryKind,
) -> DeliveryDecision {
    match kind {
        DeliveryKind::Approval | DeliveryKind::UserFailure => DeliveryDecision::Deliver,
        DeliveryKind::CatchUp => {
            if !cfg.checkins_enabled {
                return DeliveryDecision::Disabled;
            }
            if crate::watch_engine::in_quiet_hours(Some(&cfg.checkin_quiet), now.hour, now.min) {
                return DeliveryDecision::HoldQuietHours;
            }
            DeliveryDecision::Deliver
        }
        DeliveryKind::UserFollowUp => {
            // Off means morning catch-ups and autonomous check-ins do not post;
            // follow-ups the person asked for still run and deliver.
            if !cfg.checkins_enabled {
                return DeliveryDecision::Deliver;
            }
            if crate::watch_engine::in_quiet_hours(Some(&cfg.checkin_quiet), now.hour, now.min) {
                return DeliveryDecision::HoldQuietHours;
            }
            let today = local_date_of(now.unix_secs, now.offset_secs);
            let sent_today = if state.count_date.as_deref() == Some(today.as_str()) {
                state.proactive_sent_today
            } else {
                0
            };
            if sent_today >= sanitize_daily_limit(cfg.checkin_daily_limit) {
                return DeliveryDecision::HoldDailyLimit;
            }
            DeliveryDecision::Deliver
        }
        DeliveryKind::Autonomous => {
            if !cfg.checkins_enabled {
                return DeliveryDecision::Disabled;
            }
            if crate::watch_engine::in_quiet_hours(Some(&cfg.checkin_quiet), now.hour, now.min) {
                return DeliveryDecision::HoldQuietHours;
            }
            let today = local_date_of(now.unix_secs, now.offset_secs);
            let sent_today = if state.count_date.as_deref() == Some(today.as_str()) {
                state.proactive_sent_today
            } else {
                0
            };
            if sent_today >= sanitize_daily_limit(cfg.checkin_daily_limit) {
                return DeliveryDecision::HoldDailyLimit;
            }
            DeliveryDecision::Deliver
        }
    }
}

fn bump_daily_count(state: &mut CheckinState, today: &str) {
    if state.count_date.as_deref() != Some(today) {
        state.count_date = Some(today.to_string());
        state.proactive_sent_today = 0;
    }
    state.proactive_sent_today = state.proactive_sent_today.saturating_add(1);
}

fn push_held_clean(state: &mut CheckinState, mut msg: HeldMessage) -> bool {
    msg.title = sanitize_fragment(&msg.title, 80);
    msg.summary = sanitize_fragment(&msg.summary, 140);
    if msg.title.is_empty() && msg.summary.is_empty() {
        return false;
    }
    if msg.title.is_empty() {
        msg.title = "Update".into();
    }
    state.held.push(msg);
    if state.held.len() > MAX_HELD_MESSAGES {
        let excess = state.held.len() - MAX_HELD_MESSAGES;
        state.held.drain(..excess);
    }
    true
}

// ---------------------------------------------------------------------------
// Stored-State Morning Catch-Up Builder (Zero Model Calls, <= 5 Lines)
// ---------------------------------------------------------------------------

/// Build the morning catch-up message strictly from stored state.
/// Returns `None` when there is nothing concrete to report (never pads, never invents).
pub fn build_catchup_text(
    inputs: &CatchupInputs,
    since_unix: u64,
    now: &WallClock,
) -> Option<String> {
    let today = local_date_of(now.unix_secs, now.offset_secs);
    let bot_visible = |bot_id: Option<&str>| -> bool {
        let Some(ref existing) = inputs.existing_bot_ids else {
            return true;
        };
        match bot_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(bid) => existing.contains(bid),
            None => true,
        }
    };

    // 1. What needs the person (open cards + paused/needs_human sessions).
    let mut needs: Vec<String> = Vec::new();
    for card in &inputs.open_cards {
        if card.status != "open" || !bot_visible(Some(&card.bot_id)) {
            continue;
        }
        let desc = sanitize_fragment(&card.prompt, 80);
        let label = match card.kind.as_str() {
            "draft" => {
                if desc.is_empty() {
                    "a draft to review".to_string()
                } else {
                    format!("draft to review ({desc})")
                }
            }
            "offer" => {
                if desc.is_empty() {
                    "a suggested routine".to_string()
                } else {
                    desc
                }
            }
            _ => {
                if desc.is_empty() {
                    "a question waiting for your reply".to_string()
                } else {
                    desc
                }
            }
        };
        if !needs.contains(&label) {
            needs.push(label);
        }
    }
    for s in &inputs.sessions {
        if s.status != "needs_human" || !bot_visible(Some(&s.bot_id)) {
            continue;
        }
        let reason = s
            .handoff
            .as_ref()
            .map(|h| sanitize_fragment(&h.reason, 80))
            .filter(|r| !r.is_empty())
            .or_else(|| session_safe_label(s));
        if let Some(label) = reason
            && !needs.contains(&label)
        {
            needs.push(label);
        }
    }
    let needs_line = match needs.len() {
        0 => None,
        1 => Some(format!("Needs you: {}.", trim_sentence_end(&needs[0]))),
        n => Some(format!(
            "Needs you: {n} items waiting, including {}.",
            trim_sentence_end(&needs[0])
        )),
    };

    // 2. What failed since the last catch-up.
    let mut failed: Vec<String> = Vec::new();
    let mut failed_session_ids: HashSet<&str> = HashSet::new();
    let mut sorted_sessions: Vec<&ComputerSession> = inputs
        .sessions
        .iter()
        .filter(|s| s.origin != "checkin" && bot_visible(Some(&s.bot_id)))
        .collect();
    sorted_sessions.sort_by_key(|s| std::cmp::Reverse(session_finish_ts(s)));

    for s in &sorted_sessions {
        if s.status == "failed" && session_finish_ts(s) > since_unix {
            failed_session_ids.insert(s.id.as_str());
            if let Some(label) = session_safe_label(s)
                && !failed.contains(&label)
            {
                failed.push(label);
            }
        }
    }
    for r in &inputs.routines {
        if !bot_visible(r.bot_id.as_deref()) {
            continue;
        }
        if !matches!(r.last_status.as_deref(), Some("failed" | "missed")) {
            continue;
        }
        if let Some(ref sid) = r.last_run_id
            && failed_session_ids.contains(sid.as_str())
        {
            continue;
        }
        let ran_ts = r
            .last_run_at
            .as_deref()
            .and_then(crate::time::parse_rfc3339)
            .unwrap_or(0);
        if ran_ts > since_unix {
            let label = sanitize_fragment(&r.name, 80);
            if !label.is_empty() && !failed.contains(&label) {
                failed.push(label);
            }
        }
    }
    let failed_line = match failed.len() {
        0 => None,
        1 => Some(format!("Failed: {}.", trim_sentence_end(&failed[0]))),
        n => Some(format!(
            "Failed: {n} tasks, including {}.",
            trim_sentence_end(&failed[0])
        )),
    };

    // 3. Held messages (from quiet hours or daily limit).
    let mut held_title_keys: HashSet<String> = HashSet::new();
    let held_items: Vec<String> = inputs
        .held
        .iter()
        .filter(|m| bot_visible(m.bot_id.as_deref()))
        .filter_map(|m| {
            let t = sanitize_fragment(&m.title, 70);
            let s = sanitize_fragment(&m.summary, 110);
            if !t.is_empty() {
                held_title_keys.insert(t.to_ascii_lowercase());
            }
            match (t.is_empty(), s.is_empty()) {
                (true, true) => None,
                (false, true) => Some(format!("{}.", trim_sentence_end(&t))),
                (true, false) => Some(format!("{}.", trim_sentence_end(&s))),
                (false, false) => {
                    if s.eq_ignore_ascii_case(&t) {
                        Some(format!("{}.", trim_sentence_end(&t)))
                    } else {
                        Some(format!("{}: {}.", trim_sentence_end(&t), trim_sentence_end(&s)))
                    }
                }
            }
        })
        .collect();

    // 4. What finished since the last catch-up.
    let mut finished: Vec<String> = Vec::new();
    for s in &sorted_sessions {
        // News the bot already gave is not work it finished.
        let news = s.origin == "promise" && s.task.trim().is_empty();
        if s.status == "done" && !news && session_finish_ts(s) > since_unix
            && let Some(label) = session_safe_label(s)
            && !held_title_keys.contains(&label.to_ascii_lowercase())
            && !finished.contains(&label)
        {
            finished.push(label);
        }
    }
    let finished_line = match finished.len() {
        0 => None,
        1 => Some(format!("Finished: {}.", trim_sentence_end(&finished[0]))),
        2 => Some(format!(
            "Finished: {} and {}.",
            trim_sentence_end(&finished[0]),
            trim_sentence_end(&finished[1])
        )),
        n => Some(format!(
            "Finished {n} tasks, including {} and {}.",
            trim_sentence_end(&finished[0]),
            trim_sentence_end(&finished[1])
        )),
    };

    // 5. What is promised today (enabled routines scheduled later today + active follow-ups).
    let mut promised: Vec<(u64, String)> = Vec::new();
    for r in &inputs.routines {
        if !r.enabled || !bot_visible(r.bot_id.as_deref()) {
            continue;
        }
        if r.kind == "follow_up"
            && let Some(ref f) = r.follow_up
            && let Some(until_ts) = f.effective_until_unix()
            && until_ts > now.unix_secs
        {
            let who = sanitize_fragment(&f.who, 40);
            let about = sanitize_fragment(&f.about, 60);
            let label = if !who.is_empty() && !about.is_empty() {
                if local_date_of(until_ts, now.offset_secs) == today {
                    format!(
                        "waiting for {who} about {about} until {}",
                        local_hhmm_of(until_ts, now.offset_secs)
                    )
                } else {
                    format!("waiting for {who} about {about}")
                }
            } else {
                sanitize_fragment(&r.name, 70)
            };
            if !label.is_empty() {
                promised.push((until_ts, label));
            }
            continue;
        }
        let next_ts = r
            .next_run_unix
            .or(r.run_at_unix)
            .or_else(|| {
                if matches!(r.kind.as_str(), "cron" | "feed") {
                    crate::scheduler::next_cron_unix(&r.schedule, now)
                } else {
                    None
                }
            });
        if let Some(ts) = next_ts
            && ts >= now.unix_secs
            && local_date_of(ts, now.offset_secs) == today
        {
            let name = sanitize_fragment(&r.name, 70);
            if !name.is_empty() {
                promised.push((ts, format!("{name} at {}", local_hhmm_of(ts, now.offset_secs))));
            }
        }
    }
    promised.sort_by_key(|(ts, _)| *ts);
    let promised_labels: Vec<String> = promised.into_iter().map(|(_, s)| s).collect();
    let promised_line = match promised_labels.len() {
        0 => None,
        1 => Some(format!("Promised today: {}.", trim_sentence_end(&promised_labels[0]))),
        2 => Some(format!(
            "Promised today: {}; {}.",
            trim_sentence_end(&promised_labels[0]),
            trim_sentence_end(&promised_labels[1])
        )),
        n => Some(format!(
            "Promised today: {}, and {} more.",
            trim_sentence_end(&promised_labels[0]),
            n - 1
        )),
    };

    // Assemble at most MAX_CATCHUP_LINES (5) lines.
    // Non-held categories take at most 4 lines total; held messages fill the remaining slot(s).
    let fixed_count = usize::from(needs_line.is_some())
        + usize::from(failed_line.is_some())
        + usize::from(finished_line.is_some())
        + usize::from(promised_line.is_some());
    let held_budget = MAX_CATCHUP_LINES.saturating_sub(fixed_count);

    let mut lines: Vec<String> = Vec::with_capacity(MAX_CATCHUP_LINES);
    if let Some(l) = needs_line {
        lines.push(l);
    }
    if let Some(l) = failed_line {
        lines.push(l);
    }
    if !held_items.is_empty() && held_budget > 0 {
        if held_items.len() <= held_budget {
            for item in held_items {
                lines.push(format!("Held: {item}"));
            }
        } else {
            let extra = held_items.len() - 1;
            lines.push(format!(
                "Held: {} ({extra} more).",
                trim_sentence_end(&held_items[0])
            ));
        }
    }
    if let Some(l) = finished_line {
        lines.push(l);
    }
    if let Some(l) = promised_line {
        lines.push(l);
    }

    lines.retain(|l| !l.trim().is_empty() && !contains_nothing_new(l));
    lines.truncate(MAX_CATCHUP_LINES);
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn session_finish_ts(s: &ComputerSession) -> u64 {
    s.finished_at.unwrap_or_else(|| {
        s.steps
            .last()
            .map(|st| st.ts)
            .unwrap_or(s.created_at)
            .max(s.created_at)
    })
}

fn session_safe_label(s: &ComputerSession) -> Option<String> {
    // When `origin != "user"`, never render `task` (may contain internal prompts).
    if s.origin != "user" {
        if let Some(ref title) = s.title {
            let clean = sanitize_fragment(title, 80);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
        if let Some(extracted) = extract_quoted_scheduled_name(&s.task) {
            let clean = sanitize_fragment(&extracted, 80);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
        return Some("Scheduled task".into());
    }
    let clean = sanitize_fragment(&s.task, 80);
    if clean.is_empty() {
        s.title
            .as_deref()
            .map(|t| sanitize_fragment(t, 80))
            .filter(|t| !t.is_empty())
    } else {
        Some(clean)
    }
}

fn extract_quoted_scheduled_name(task: &str) -> Option<String> {
    if task.starts_with("[SCHEDULED ") || task.starts_with("[ROUTINE ") {
        return task
            .split('"')
            .nth(1)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    None
}

fn trim_sentence_end(s: &str) -> &str {
    s.trim().trim_end_matches(['.', '!', ';', ':']).trim()
}

/// Scrub secrets, internal prompts, tool names, internal IDs, and `NOTHING_NEW`
/// from a stored string before placing it in a catch-up or held message.
pub fn sanitize_fragment(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Never leak internal prompt blocks.
    if trimmed.starts_with("[SCHEDULED ")
        || trimmed.starts_with("[ROUTINE ")
        || trimmed.starts_with("[SYSTEM ")
    {
        if let Some(name) = extract_quoted_scheduled_name(trimmed) {
            return sanitize_fragment(&name, max_chars);
        }
        return String::new();
    }
    let redacted = crate::redact::redact_with_runtime(trimmed);
    let single_line: String = redacted
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let mut kept: Vec<&str> = Vec::new();
    let mut removed_any = false;
    for tok in single_line.split_whitespace() {
        if is_disallowed_token(tok) {
            removed_any = true;
            continue;
        }
        kept.push(tok);
    }
    let mut joined = kept.join(" ");
    // Drop dangling prepositions left behind if a tool/engine token was removed at the end.
    if removed_any {
        loop {
            let low = joined.to_ascii_lowercase();
            let trimmed_tail = [
                " via", " using", " with", " on", " from", " in", " by",
            ]
            .iter()
            .find_map(|suf| low.ends_with(suf).then(|| joined.len().saturating_sub(suf.len())));
            if let Some(cut) = trimmed_tail {
                joined.truncate(cut);
                joined = joined.trim().to_string();
            } else {
                break;
            }
        }
    }
    let cleaned = joined
        .trim_matches(|c: char| matches!(c, ' ' | '-' | '—' | '–' | ':' | ','))
        .trim();
    if cleaned.chars().count() <= max_chars {
        cleaned.to_string()
    } else {
        let mut out: String = cleaned.chars().take(max_chars).collect();
        if let Some(space) = out.rfind(' ')
            && space > max_chars / 2
        {
            out.truncate(space);
        }
        out.trim().to_string()
    }
}

fn is_disallowed_token(tok: &str) -> bool {
    let core = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
    if core.is_empty() {
        return false;
    }
    let low = core.to_ascii_lowercase();
    if low == "nothing_new" || low.contains("nothing_new") {
        return true;
    }
    // Internal tool names / prefixes.
    const TOOL_PREFIXES: &[&str] = &[
        "browser_",
        "computer_",
        "doc_create_",
        "doc_edit_",
        "doc_build_",
        "doc_inspect",
        "t3_code_",
        "mcp_",
        "taskmaster__",
        "user_memory_",
        "meet_",
        "connector_",
        "dexter_",
    ];
    if TOOL_PREFIXES.iter().any(|p| low.starts_with(p)) {
        return true;
    }
    const TOOLS_EXACT: &[&str] = &[
        "use_terminal",
        "web_search",
        "web_fetch",
        "request_human_intervention",
        "request_secret",
        "run_as_admin",
        "spawn_agent",
        "spawn_agents",
        "handoff_to_bot",
        "page_publish",
        "routine_offer",
        "report_milestone",
        "tell_person",
        "finish_goal",
        "render_ui_preview",
        "schedule_task",
        "code_threads",
        "code_read",
        "code_start",
        "code_send",
        "code_answer",
        "code_stop",
    ];
    if TOOLS_EXACT.contains(&low.as_str()) {
        return true;
    }
    // Internal session/routine/card IDs (`comp-a1b2`, `rt-abcd`, `card-1234`, `sc-1234`).
    for prefix in ["comp-", "rt-", "sc-", "card-", "ho-", "ntf-", "rh-", "wr-", "wh-", "ui-"] {
        if let Some(rest) = low.strip_prefix(prefix)
            && rest.len() >= 4
            && rest.chars().all(|c| c.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Follow-Up Execution: Read-Only Silent Probe, Expiry, and Delivery
// ---------------------------------------------------------------------------

/// Compute the next check time for a follow-up routine, enforcing at least 30 minutes between checks.
pub fn next_follow_up_check_unix(schedule: &str, now: &WallClock) -> u64 {
    let min_next = now.unix_secs.saturating_add(FOLLOW_UP_MIN_INTERVAL_SECS);
    if schedule.trim().is_empty() || schedule.trim() == "*/30 * * * *" {
        return min_next;
    }
    let shifted = WallClock::from_unix_offset(
        min_next.saturating_sub(60),
        now.offset_secs,
        &now.tz_abbr,
    );
    crate::scheduler::next_cron_unix(schedule, &shifted)
        .map(|ts| ts.max(min_next))
        .unwrap_or(min_next)
}

/// Handle a finished follow-up probe reply cleanly, updating the routine store, posting or holding
/// according to quiet hours / daily limit, and leaving zero trace when nothing is new.
#[allow(clippy::too_many_arguments)]
pub fn handle_follow_up_probe_result_at(
    routines_path: &Path,
    checkins: &CheckinStore,
    cfg: &ComputerSettings,
    now: &WallClock,
    team: &ComputerTeamManager,
    project: Option<&Path>,
    routine: &ComputerRoutine,
    raw_reply: &str,
) -> FollowUpDeliveryOutcome {
    let Some(spec) = routine.follow_up.as_ref() else {
        return FollowUpDeliveryOutcome::Silent;
    };
    match classify_follow_up_reply(raw_reply) {
        FollowUpReply::NothingNew => {
            crate::scheduler::mark_follow_up_silent_at(routines_path, &routine.id);
            FollowUpDeliveryOutcome::Silent
        }
        FollowUpReply::Unclear => FollowUpDeliveryOutcome::Unclear,
        FollowUpReply::Found(clean_reply) => {
            let title = spec.found_title();
            let one_line = clean_reply
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or(&title)
                .chars()
                .take(180)
                .collect::<String>();
            // End the follow-up first so it can never fire a second time even on crash.
            crate::scheduler::finish_follow_up_routine_at(
                routines_path,
                &routine.id,
                None,
                "done",
                now.unix_secs,
            );
            let held_msg = HeldMessage {
                at: now.unix_secs,
                bot_id: routine.bot_id.clone(),
                title: title.clone(),
                summary: one_line.clone(),
                kind: "follow_up".into(),
            };
            let decision = checkins.try_claim_delivery(
                cfg,
                now,
                DeliveryKind::UserFollowUp,
                Some(held_msg),
            );
            match decision {
                DeliveryDecision::Deliver => {
                    let session = team.post_bot_message(
                        routine.bot_id.as_deref(),
                        Origin::promise(title.clone()),
                        clean_reply,
                        now.unix_secs,
                    );
                    crate::scheduler::finish_follow_up_routine_at(
                        routines_path,
                        &routine.id,
                        Some(&session.id),
                        "done",
                        now.unix_secs,
                    );
                    crate::scheduler::record_routine_history(
                        &routine.id,
                        &routine.name,
                        &routine.kind,
                        routine.bot_id.as_deref(),
                        "done",
                        Some(&session.id),
                        Some(one_line.clone()),
                    );
                    if routine.notify {
                        let route = format!("/?bot={}", session.bot_id);
                        crate::notify::notify_once(
                            project,
                            "follow_up_found",
                            &title,
                            &one_line,
                            Some(&route),
                            true,
                        );
                        let _ = team.bot_alerts.send(crate::push::Note {
                            title: title.clone(),
                            body: one_line,
                            path: route,
                            tag: format!("follow-up-{}", session.id),
                        });
                    }
                    FollowUpDeliveryOutcome::Posted {
                        session_id: session.id,
                        title,
                    }
                }
                other => {
                    // Kept in full where the person will read it. Only the interruption waits.
                    let session = team.post_bot_message(
                        routine.bot_id.as_deref(),
                        Origin::promise(title.clone()),
                        clean_reply,
                        now.unix_secs,
                    );
                    crate::scheduler::record_routine_history(
                        &routine.id,
                        &routine.name,
                        &routine.kind,
                        routine.bot_id.as_deref(),
                        "held",
                        Some(&session.id),
                        Some(title.clone()),
                    );
                    FollowUpDeliveryOutcome::Held {
                        reason: other,
                        title,
                    }
                }
            }
        }
    }
}

/// Expire any enabled follow-ups whose `until` time has passed (and are not mid-probe),
/// posting or holding a single expiry notice and disabling each routine.
///
/// Cost: 6 ticks/min × at most `MAX_ROUTINES` (48) routines; O(1) comparison per routine.
pub fn expire_due_follow_ups_at(
    routines_path: &Path,
    checkins: &CheckinStore,
    cfg: &ComputerSettings,
    now: &WallClock,
    team: &ComputerTeamManager,
    project: Option<&Path>,
    existing_bot_ids: Option<&HashSet<String>>,
) -> usize {
    let expired = crate::scheduler::claim_expired_follow_ups_at(routines_path, now);
    deliver_expired_follow_ups_at(
        routines_path,
        checkins,
        cfg,
        now,
        team,
        project,
        expired,
        existing_bot_ids,
    )
}

#[allow(clippy::too_many_arguments)]
fn deliver_expired_follow_ups_at(
    routines_path: &Path,
    checkins: &CheckinStore,
    cfg: &ComputerSettings,
    now: &WallClock,
    team: &ComputerTeamManager,
    project: Option<&Path>,
    expired: Vec<ComputerRoutine>,
    existing_bot_ids: Option<&HashSet<String>>,
) -> usize {
    let mut handled = 0usize;
    for routine in expired {
        // If this follow-up's bot was already deleted, stay silent and drop it.
        if let Some(existing) = existing_bot_ids
            && let Some(ref bid) = routine.bot_id
            && !existing.contains(bid)
        {
            let _ = crate::scheduler::remove_routine_at(routines_path, &routine.id);
            continue;
        }
        let Some(ref spec) = routine.follow_up else {
            continue;
        };
        let title = spec.expired_title();
        let body = spec.expired_message(now);
        let held_msg = HeldMessage {
            at: now.unix_secs,
            bot_id: routine.bot_id.clone(),
            title: title.clone(),
            summary: body.clone(),
            kind: "follow_up".into(),
        };
        let decision =
            checkins.try_claim_delivery(cfg, now, DeliveryKind::UserFollowUp, Some(held_msg));
        match decision {
            DeliveryDecision::Deliver => {
                let session = team.post_bot_message(
                    routine.bot_id.as_deref(),
                    Origin::promise(title.clone()),
                    body.clone(),
                    now.unix_secs,
                );
                crate::scheduler::finish_follow_up_routine_at(
                    routines_path,
                    &routine.id,
                    Some(&session.id),
                    "expired",
                    now.unix_secs,
                );
                crate::scheduler::record_routine_history(
                    &routine.id,
                    &routine.name,
                    &routine.kind,
                    routine.bot_id.as_deref(),
                    "expired",
                    Some(&session.id),
                    Some(body.clone()),
                );
                if routine.notify {
                    let route = format!("/?bot={}", session.bot_id);
                    crate::notify::notify_once(
                        project,
                        "follow_up_expired",
                        &title,
                        &body,
                        Some(&route),
                        true,
                    );
                    let _ = team.bot_alerts.send(crate::push::Note {
                        title,
                        body,
                        path: route,
                        tag: format!("follow-up-{}", session.id),
                    });
                }
            }
            _ => {
                let session = team.post_bot_message(
                    routine.bot_id.as_deref(),
                    Origin::promise(title.clone()),
                    body.clone(),
                    now.unix_secs,
                );
                crate::scheduler::record_routine_history(
                    &routine.id,
                    &routine.name,
                    &routine.kind,
                    routine.bot_id.as_deref(),
                    "expired_held",
                    Some(&session.id),
                    Some(body),
                );
            }
        }
        handled += 1;
    }
    handled
}

/// Scheduler tick entry point invoked once per existing 10-second scheduler tick.
///
/// Cost: 6 ticks/min × 1 check-in schedule = O(1) when nothing is expired and catch-up is not due.
/// Expired follow-ups come from the single routine pass already performed on this tick, so no
/// bot list, session list, card store, or routine file is scanned when nothing is due.
pub(crate) fn tick_with_expired(
    app: &Arc<crate::api::App>,
    routines_path: &Path,
    now: &WallClock,
    expired_follow_ups: Vec<ComputerRoutine>,
) {
    let cfg = crate::computer_team::load_computer_settings();
    let store = CheckinStore::global();
    let catchup_due = store.is_catchup_due(&cfg, now);
    if expired_follow_ups.is_empty() && !catchup_due {
        return;
    }

    let project = app.project();
    let existing_bots: HashSet<String> = crate::bots::BotStore::global()
        .list()
        .into_iter()
        .map(|b| b.id)
        .collect();

    if !expired_follow_ups.is_empty() {
        let _ = deliver_expired_follow_ups_at(
            routines_path,
            store,
            &cfg,
            now,
            &app.computer_team,
            Some(&project),
            expired_follow_ups,
            Some(&existing_bots),
        );
    }

    if catchup_due {
        let _ = store.run_catchup_if_due(&cfg, now, &app.computer_team, Some(&project), |_| {
            let (open_cards, _) = crate::bot_cards::BotCardsStore::global()
                .inbox_for_bots(&existing_bots, 0);
            CatchupInputs {
                sessions: app.computer_team.list_full(),
                open_cards,
                routines: crate::scheduler::list_routines_at(routines_path, now),
                held: Vec::new(),
                existing_bot_ids: Some(existing_bots.clone()),
            }
        });
    }
}

/// Strict read-only `CommitGate` for follow-ups: refuses every Send, Post, Reply, Pay, or Delete
/// immediately without asking or sending.
pub fn read_only_commit_gate() -> Arc<crate::commit_gate::CommitGate> {
    let asker: crate::commit_gate::Asker = Arc::new(|_, _| {
        Box::pin(async {
            Some("Follow-up checks only read and may not send, post, pay, or delete.".into())
        })
    });
    crate::commit_gate::CommitGate::new("", false, "confirm_all_external", asker)
}

/// Wrapper that restricts an [`Extension`] set to read-only and commit-gated browsing tools.
pub struct ReadOnlyFollowUpExtension {
    inner: Arc<dyn Extension>,
}

const READ_ONLY_ALLOWED_TOOLS: &[&str] = &[
    "browser_tabs",
    "browser_dom",
    "browser_extract",
    "browser_wait",
    "browser_screenshot",
    "browser_click",
    "browser_fill",
    "browser_batch",
    "browser_eval",
    "web_search",
    "web_fetch",
    "computer_screen",
    "connector_tools",
    "connector_call",
];

fn normalize_mcp_tool(name: &str) -> &str {
    let stripped = tm_dictionary::strip_dict_prefix(name);
    stripped
        .strip_prefix("mcp_taskmaster_")
        .or_else(|| stripped.strip_prefix("taskmaster_"))
        .unwrap_or(stripped)
}

impl ReadOnlyFollowUpExtension {
    pub fn new(inner: Arc<dyn Extension>) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

#[async_trait::async_trait]
impl Extension for ReadOnlyFollowUpExtension {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        self.inner
            .tools(grant)
            .into_iter()
            .filter(|def| {
                def.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| READ_ONLY_ALLOWED_TOOLS.contains(&normalize_mcp_tool(n)))
            })
            .collect()
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let norm = normalize_mcp_tool(name);
        if !READ_ONLY_ALLOWED_TOOLS.contains(&norm) {
            return Some(json!({
                "content": [{ "type": "text", "text": "Follow-up checks are read-only and may not use this tool." }],
                "isError": true,
            }));
        }
        self.inner.call(grant, name, args).await
    }
}

/// Read-only connector bridge for follow-up checks: allows discovery and verified read-only tools,
/// and blocks any outbound, unknown, rug-pulled, or approval-gated tool.
struct ReadOnlyConnectorTools {
    project: PathBuf,
    bot_id: String,
}

#[async_trait::async_trait]
impl Extension for ReadOnlyConnectorTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if grant.page != "main" {
            return Vec::new();
        }
        vec![
            json!({
                "name": "connector_tools",
                "description": "List available connectors or inspect read-only tools on a connector.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "server": { "type": "string" } }
                }
            }),
            json!({
                "name": "connector_call",
                "description": "Call a read-only connector tool to check for replies. Outbound or mutating actions are blocked.",
                "inputSchema": {
                    "type": "object",
                    "required": ["server", "tool", "arguments"],
                    "properties": {
                        "server": { "type": "string" },
                        "tool": { "type": "string" },
                        "arguments": { "type": "object" }
                    }
                }
            }),
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if grant.page != "main" {
            return None;
        }
        let tool = normalize_mcp_tool(name);
        if tool != "connector_tools" && tool != "connector_call" {
            return None;
        }
        let project = self.project.clone();
        let bot = self.bot_id.clone();
        let server = args["server"].as_str().unwrap_or("").trim().to_owned();
        if tool == "connector_tools" && server.is_empty() {
            let res = tokio::task::spawn_blocking(move || {
                let names: Vec<_> = crate::mcp_user::bot_servers(&project, &bot)
                    .into_iter()
                    .map(|s| s.name)
                    .collect();
                json!({
                    "content": [{ "type": "text", "text": json!({ "servers": names }).to_string() }],
                    "isError": false,
                })
            })
            .await
            .unwrap_or_else(|_| {
                json!({
                    "content": [{ "type": "text", "text": "Could not load connectors." }],
                    "isError": true,
                })
            });
            return Some(res);
        }
        let tool_name = args["tool"].as_str().unwrap_or("").trim().to_owned();
        let call_args = if tool == "connector_tools" {
            Value::Null
        } else {
            let v = &args["arguments"];
            let parsed = v
                .as_str()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| v.clone());
            if server.is_empty() || tool_name.is_empty() || !parsed.is_object() {
                return Some(json!({
                    "content": [{ "type": "text", "text": "Provide connector server, tool, and JSON object arguments." }],
                    "isError": true,
                }));
            }
            parsed
        };
        let is_discover = tool == "connector_tools";
        let res = tokio::task::spawn_blocking(move || {
            let Some(srv) = crate::mcp_user::bot_server(&project, &bot, &server) else {
                return json!({
                    "content": [{ "type": "text", "text": "Connector not granted to this bot." }],
                    "isError": true,
                });
            };
            let Ok(check) = crate::mcp_user::check_connector(&project, &srv) else {
                return json!({
                    "content": [{ "type": "text", "text": "Connector unavailable." }],
                    "isError": true,
                });
            };
            if is_discover {
                return json!({
                    "content": [{ "type": "text", "text": json!({ "tools": check.tools }).to_string() }],
                    "isError": false,
                });
            }
            if !check.tools.iter().any(|t| t.name == tool_name) {
                return json!({
                    "content": [{ "type": "text", "text": "Tool unavailable on connector." }],
                    "isError": true,
                });
            }
            let scope = crate::mcp_user::connector_id(&project, &srv);
            let class = crate::mcp_user::tool_class(&scope, &srv, &tool_name, &check.schema_hash);
            if check.rug_pull_changed
                || crate::bot_cards::should_gate_as_draft(&class)
                || srv.require_approval
            {
                return json!({
                    "content": [{ "type": "text", "text": "Follow-up checks are read-only and may not send, modify, or run approval-gated connector tools." }],
                    "isError": true,
                });
            }
            let vault = crate::mesh::default_vault();
            crate::mcp_http::call_http_tool(&srv, &vault, &tool_name, call_args).unwrap_or_else(
                |_| {
                    json!({
                        "content": [{ "type": "text", "text": "Connector read failed." }],
                        "isError": true,
                    })
                },
            )
        })
        .await
        .unwrap_or_else(|_| {
            json!({
                "content": [{ "type": "text", "text": "Connector check interrupted." }],
                "isError": true,
            })
        });
        Some(res)
    }
}

/// Run a silent, read-only follow-up check via the configured harness without creating a visible
/// session, emitting live stream events, or writing to the bot's provider transcript.
pub async fn execute_follow_up_routine(
    team: Arc<ComputerTeamManager>,
    project: PathBuf,
    live: Arc<Live>,
    records: Records,
    routine: ComputerRoutine,
    manual_trigger: bool,
) -> Result<Option<String>> {
    let routines_path = crate::scheduler::routines_path()?;
    let now = tokio::task::spawn_blocking(crate::scheduler::local_clock_now)
        .await
        .unwrap_or_else(|_| {
            let unix_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            WallClock::from_unix_offset(unix_secs, 0, "UTC")
        });

    let Some(ref spec) = routine.follow_up else {
        bail!("follow_up routine `{}` is missing follow_up details", routine.id);
    };

    // If the follow-up's bot was deleted, remove the follow-up silently.
    if let Some(ref bid) = routine.bot_id
        && bid != crate::bots::DEFAULT_BOT_ID
        && crate::bots::BotStore::global().get(bid).is_none()
    {
        let _ = crate::scheduler::remove_routine_at(&routines_path, &routine.id);
        return Ok(None);
    }

    // If already past `until`, let expiry handle it with zero model call.
    if spec
        .effective_until_unix()
        .is_some_and(|u| now.unix_secs >= u)
    {
        let cfg = crate::computer_team::load_computer_settings();
        let existing: HashSet<String> = crate::bots::BotStore::global()
            .list()
            .into_iter()
            .map(|b| b.id)
            .collect();
        // Reset running status so expiry claim can disable it atomically.
        crate::scheduler::mark_follow_up_silent_at(&routines_path, &routine.id);
        let _ = expire_due_follow_ups_at(
            &routines_path,
            CheckinStore::global(),
            &cfg,
            &now,
            &team,
            Some(&project),
            Some(&existing),
        );
        return Ok(None);
    }

    let bot = crate::bots::BotStore::global().resolve_or_default(routine.bot_id.as_deref());
    let preferred = routine
        .harness
        .as_deref()
        .map(crate::scheduler::canonical_provider_name);
    let mut harness_id = crate::scheduler::canonical_provider_name(
        &crate::computer_team::resolve_default_harness(&project, preferred.as_deref()),
    );
    let mut model = crate::computer_team::model_if_still_offered(
        None,
        &harness_id,
        routine
            .model
            .clone()
            .or_else(|| crate::computer_team::resolve_default_model(None)),
    )
    .await;
    if crate::bot_threads::resting(&harness_id, now.unix_secs)
        && let Some(next) = crate::bot_threads::next_engine(std::slice::from_ref(&harness_id), now.unix_secs)
    {
        harness_id = next;
        model = None;
    }
    let harness = tm_harness::harness(&harness_id)
        .with_context(|| format!("unknown provider `{harness_id}`"))?;

    let probe_id = format!(
        "fu-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| format!("{}", now.unix_secs))
    );
    let scratch = std::env::temp_dir().join(format!("tm-followup-{probe_id}"));
    let _ = std::fs::create_dir_all(&scratch);

    let desk = crate::bot_threads::Desk::open(&probe_id).await?;
    desk.mcp.grant(
        &desk.main_token,
        Grant {
            run: probe_id.clone(),
            page: "main".into(),
            unit: String::new(),
        },
    );

    let settings = Settings::load(&project).unwrap_or_default();
    let comp_cfg = crate::computer_team::load_computer_settings();
    let refuse_browser_confirmer: crate::chrome_extension::BrowserActionConfirmer =
        Arc::new(|_, _, _, _| Box::pin(async { Ok(false) }));
    let commit_gate = read_only_commit_gate();
    let browser_tools = BrowserCdpTools::for_bot(refuse_browser_confirmer, commit_gate);

    let mut extensions: Vec<Arc<dyn Extension>> = vec![browser_tools];
    if bot.has_capability("web") {
        extensions.push(WebTools::new(
            project.clone(),
            settings.web_access.clone(),
            &settings.search_endpoint(),
            live.clone(),
            records.clone(),
        ));
    }
    let desktop_ok = bot.has_capability("computer")
        && crate::computer_use::computer_bot_desktop_enabled(&project);
    if desktop_ok {
        extensions.push(ComputerTools::new(true, live.clone()));
    }
    if !bot.custom_mcps.is_empty() {
        extensions.push(Arc::new(ReadOnlyConnectorTools {
            project: project.clone(),
            bot_id: bot.id.clone(),
        }));
    }
    let target = crate::computer_team::turn_target(&bot, desktop_ok, Some(&routine.mode), &comp_cfg.default_mode, "");
    let _lease = crate::virtual_desktop::ComputerLease::hold(&target);
    desk.mcp.extend(Arc::new(crate::computer_team::OnComputer {
        inner: ReadOnlyFollowUpExtension::new(Arc::new(crate::code::Extensions(extensions))),
        target,
    }));

    let since = crate::time::parse_rfc3339(&routine.created_at);
    let brief = build_follow_up_prompt(spec, &now, since);
    let mut worker_task = WorkerTask {
        brief,
        cwd: scratch.clone(),
        model,
        effort: None,
        dictionary: Some(DictionaryAccess {
            name: "taskmaster".into(),
            url: desk.url.clone(),
            bearer_token: desk.main_token.clone(),
        }),
        timeout: Duration::from_secs(600),
        stall: None,
        read_only: true,
        code_mode: false,
        shell: None,
        permission_mode: Some(tm_harness::PermissionMode::Auto),
        native_search: bot.has_capability("web") && harness.has_native_search(),
        hold: None,
        output_schema: None,
        user_mcp_servers: Vec::new(),
        live: None,
    };
    if desktop_ok {
        worker_task.act_as_bot();
    }

    let prefixes = crate::computer_team::computer_gate_prefixes();
    let mut wgate = WorktreeGate::new(&scratch, prefixes)
        .read_only()
        .with_computer_browser()
        .with_public_https_fetch();
    if bot.has_capability("web") && harness.has_native_search() {
        wgate = wgate.with_native_search();
    }
    let gate: Arc<dyn PermissionGate> = Arc::new(wgate);

    let (tx, mut rx) = mpsc::channel::<HarnessEvent>(64);
    let collector = tokio::spawn(async move {
        let mut text = String::new();
        let mut saw_tool_since_text = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                HarnessEvent::Text { text: chunk } => {
                    if saw_tool_since_text {
                        text.clear();
                        saw_tool_since_text = false;
                    }
                    text.push_str(&chunk);
                }
                HarnessEvent::ToolCall { .. } | HarnessEvent::ToolResult { .. } => {
                    if !text.is_empty() {
                        saw_tool_since_text = true;
                    }
                }
                _ => {}
            }
        }
        text
    });

    let run_res = harness.run(worker_task, gate, tx).await;
    let raw_reply = collector.await.unwrap_or_default();
    drop(desk);
    let _ = std::fs::remove_dir_all(&scratch);

    match run_res {
        Ok(summary) => {
            if let Some(limit) = crate::reply::limit_of(&raw_reply) {
                let rep = crate::reply::ReportedLimit::new(harness.id(), "Follow-up", limit);
                bail!("{}", rep.sentence());
            }
            if !summary.ok && raw_reply.trim().is_empty() {
                bail!("follow-up check stopped without a reply");
            }
            // Guard against the bot being deleted while the probe was running.
            if let Some(ref bid) = routine.bot_id
                && bid != crate::bots::DEFAULT_BOT_ID
                && crate::bots::BotStore::global().get(bid).is_none()
            {
                let _ = crate::scheduler::remove_routine_at(&routines_path, &routine.id);
                return Ok(None);
            }
            let finish_now = tokio::task::spawn_blocking(crate::scheduler::local_clock_now)
                .await
                .unwrap_or(now);
            let mut delivery_cfg = comp_cfg;
            if manual_trigger {
                // Person explicitly clicked "Run now": deliver immediately if found.
                delivery_cfg.checkins_enabled = false;
            }
            let outcome = handle_follow_up_probe_result_at(
                &routines_path,
                CheckinStore::global(),
                &delivery_cfg,
                &finish_now,
                &team,
                Some(&project),
                &routine,
                &raw_reply,
            );
            Ok(match outcome {
                FollowUpDeliveryOutcome::Posted { session_id, .. } => Some(session_id),
                FollowUpDeliveryOutcome::Silent | FollowUpDeliveryOutcome::Held { .. } => None,
                FollowUpDeliveryOutcome::Unclear => bail!("Couldn’t check whether {} replied.", spec.who),
            })
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tm-checkins-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn utc_clock(rfc3339: &str) -> WallClock {
        let ts = crate::time::parse_rfc3339(rfc3339).unwrap();
        WallClock::from_unix_offset(ts, 0, "UTC")
    }

    fn enabled_settings() -> ComputerSettings {
        ComputerSettings {
            checkins_enabled: true,
            checkin_time: "08:30".into(),
            checkin_quiet: "22:00-07:00".into(),
            checkin_daily_limit: 3,
            ..Default::default()
        }
    }

    fn sample_session(
        id: &str,
        bot_id: &str,
        origin: &str,
        title: Option<&str>,
        task: &str,
        status: &str,
        finished_at: u64,
    ) -> ComputerSession {
        ComputerSession {
            id: id.into(),
            bot_id: bot_id.into(),
            bot_name: "Taskmaster".into(),
            bot_avatar: "/icon.png".into(),
            task: task.into(),
            harness: "claude".into(),
            model: None,
            status: status.into(),
            created_at: finished_at.saturating_sub(30),
            parent_session_id: None,
            agents: Vec::new(),
            steps: Vec::new(),
            handoff: None,
            latest_screen: None,
            final_reply: "Done.".into(),
            error: None,
            limit: None,
            verification: None,
            attachments: Vec::new(),
            artifacts: Vec::new(),
            ui_previews: Vec::new(),
            stream_text: String::new(),
            stream_thought: String::new(),
            chain_depth: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: None,
            ack_line: None,
            is_inline: true,
            task_id: None,
            job: Default::default(),
            origin: origin.into(),
            title: title.map(str::to_string),
            notices: Vec::new(),
            finished_at: Some(finished_at),
        }
    }

    #[test]
    fn morning_catchup_due_posts_once_with_clean_stored_state_and_no_leaks() {
        let dir = temp_dir("due");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_with_history_path(Some(dir.join("history.json")));
        let cfg = enabled_settings();

        // 08:29 -> not due yet (O(1) fast path, gather_inputs never called).
        let before = utc_clock("2026-12-25T08:29:00Z");
        let mut gathered = false;
        let out_before = store.run_catchup_if_due(&cfg, &before, &team, None, |_| {
            gathered = true;
            CatchupInputs::default()
        });
        assert_eq!(out_before, CatchupTickOutcome::NotDue);
        assert!(!gathered);
        assert!(team.list().is_empty());

        // 08:30 -> due! Posts catch-up from stored state, <= 5 lines, zero secrets/tools/engines/prompts.
        let now = utc_clock("2026-12-25T08:30:00Z");
        crate::notify::with_test_inbox_path(Some(inbox.clone()), || {
            let mut done_sess = sample_session(
                "comp-1111",
                crate::bots::DEFAULT_BOT_ID,
                "user",
                None,
                "Prepare Q4 budget via browser_click using claude with Bearer secret_token_1234567890",
                "done",
                now.unix_secs - 3600,
            );
            done_sess.final_reply = "Saved budget.xlsx".into();

            let failed_sess = sample_session(
                "comp-2222",
                crate::bots::DEFAULT_BOT_ID,
                "promise",
                Some("Nightly invoice sync"),
                "[SCHEDULED ROUTINE · \"Nightly invoice sync\"]\n- Internal prompt should never show",
                "failed",
                now.unix_secs - 1800,
            );

            let open_card = crate::bot_cards::Card {
                id: "card-abcd".into(),
                bot_id: crate::bots::DEFAULT_BOT_ID.into(),
                session_id: None,
                kind: "draft".into(),
                created_at: now.unix_secs - 900,
                status: "open".into(),
                prompt: "Reply to Priya about Friday practice".into(),
                options: vec!["Send".into()],
                multi: false,
                allow_custom: true,
                allow_skip: true,
                payload: Value::Null,
                answer: None,
                answered_by: None,
                answered_at: None,
                audit_log: Vec::new(),
            };

            let promised_routine = ComputerRoutine {
                id: "rt-aaaa".into(),
                name: "Evening standup summary".into(),
                kind: "cron".into(),
                schedule: "0 18 * * *".into(),
                next_run_unix: Some(crate::time::parse_rfc3339("2026-12-25T18:00:00Z").unwrap()),
                enabled: true,
                ..Default::default()
            };

            let res = store.run_catchup_if_due(&cfg, &now, &team, None, |_| CatchupInputs {
                sessions: vec![done_sess, failed_sess],
                open_cards: vec![open_card],
                routines: vec![promised_routine],
                held: Vec::new(),
                existing_bot_ids: Some(HashSet::from([crate::bots::DEFAULT_BOT_ID.to_string()])),
            });

            let CatchupTickOutcome::Posted { session_id, text } = res else {
                panic!("expected catch-up to post, got {res:?}");
            };
            let lines: Vec<&str> = text.lines().collect();
            assert!(!lines.is_empty() && lines.len() <= MAX_CATCHUP_LINES, "{text}");
            assert!(text.contains("Needs you:"), "{text}");
            assert!(text.contains("Failed: Nightly invoice sync"), "{text}");
            assert!(text.contains("Finished: Prepare Q4 budget"), "{text}");
            assert!(text.contains("Promised today: Evening standup summary at 18:00"), "{text}");
            // No secrets, no tool names, no internal prompts, no NOTHING_NEW.
            for forbidden in [
                "secret_token_1234567890",
                "browser_click",
                "[SCHEDULED",
                "Internal prompt",
                "NOTHING_NEW",
                "comp-1111",
                "rt-aaaa",
            ] {
                assert!(!text.contains(forbidden), "leaked `{forbidden}` in: {text}");
            }

            let session = team.get(&session_id).unwrap();
            assert_eq!(session.bot_id, crate::bots::DEFAULT_BOT_ID);
            assert_eq!(session.origin, "checkin");
            assert_eq!(session.title.as_deref(), Some("Morning catch-up"));
            assert!(session.task.is_empty());
            assert_eq!(session.status, "done");
            assert_eq!(session.final_reply, text);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn morning_catchup_already_sent_today_across_same_minute_restart_and_clock_change() {
        let dir = temp_dir("already-sent");
        let state_path = dir.join("checkins.json");
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_ephemeral();
        let cfg = enabled_settings();
        let now = utc_clock("2026-12-25T08:30:00Z");

        crate::notify::with_test_inbox_path(Some(inbox), || {
            let store = CheckinStore::for_test(state_path.clone());
            let first = store.run_catchup_if_due(&cfg, &now, &team, None, |_| CatchupInputs {
                sessions: vec![sample_session(
                    "comp-a1a1",
                    crate::bots::DEFAULT_BOT_ID,
                    "user",
                    None,
                    "Export tax receipts",
                    "done",
                    now.unix_secs - 600,
                )],
                ..Default::default()
            });
            assert!(matches!(first, CatchupTickOutcome::Posted { .. }));

            // Second tick in the exact same minute (10s later) -> NotDue.
            let same_min = utc_clock("2026-12-25T08:30:10Z");
            assert_eq!(
                store.run_catchup_if_due(&cfg, &same_min, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );

            // Simulated daemon restart reloading checkins.json from disk -> still NotDue.
            let reloaded = CheckinStore::for_test(state_path.clone());
            let later = utc_clock("2026-12-25T10:15:00Z");
            assert_eq!(
                reloaded.run_catchup_if_due(&cfg, &later, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );

            // Clock change backward (DST fall-back / NTP step / traveling west into previous day) -> still NotDue.
            let dst_back = utc_clock("2026-12-25T08:30:00Z");
            assert_eq!(
                reloaded.run_catchup_if_due(&cfg, &dst_back, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );
            let west_prev_day = WallClock::from_unix_offset(
                now.unix_secs + 3600,
                -10 * 3600,
                "HST",
            ); // local date 2026-12-24 23:30
            assert_eq!(
                reloaded.run_catchup_if_due(&cfg, &west_prev_day, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );

            // Only 1 catch-up session was posted across all of these ticks.
            assert_eq!(team.list().len(), 1);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn morning_catchup_asleep_past_time_posts_late_once_never_twice() {
        let dir = temp_dir("asleep");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_ephemeral();
        let cfg = enabled_settings(); // 08:30

        crate::notify::with_test_inbox_path(Some(inbox), || {
            // Machine wakes up at 13:45 (over 5 hours after 08:30).
            let wake = utc_clock("2026-12-25T13:45:00Z");
            let first = store.run_catchup_if_due(&cfg, &wake, &team, None, |_| CatchupInputs {
                sessions: vec![sample_session(
                    "comp-b1b1",
                    crate::bots::DEFAULT_BOT_ID,
                    "user",
                    None,
                    "Summarize weekly expenses",
                    "done",
                    wake.unix_secs - 7200,
                )],
                ..Default::default()
            });
            assert!(matches!(first, CatchupTickOutcome::Posted { .. }));

            // Subsequent tick does NOT post again.
            let next_tick = utc_clock("2026-12-25T13:45:10Z");
            assert_eq!(
                store.run_catchup_if_due(&cfg, &next_tick, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );
            assert_eq!(team.list().len(), 1);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quiet_hours_over_midnight_blocks_proactive_and_holds_while_allowing_approvals_and_failures() {
        let dir = temp_dir("quiet");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_ephemeral();
        let mut cfg = enabled_settings();
        cfg.checkin_quiet = "22:00-07:00".into();
        cfg.checkin_time = "06:30".into(); // inside quiet hours!

        crate::notify::with_test_inbox_path(Some(inbox), || {
            // Verify midnight wrap boundaries via watch_engine::in_quiet_hours.
            assert!(!crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 21, 59));
            assert!(crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 22, 0));
            assert!(crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 23, 30));
            assert!(crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 0, 15));
            assert!(crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 6, 59));
            assert!(!crate::watch_engine::in_quiet_hours(Some("22:00-07:00"), 7, 0));

            // 23:30: autonomous update is held; approval and user failure are NOT limited.
            let late_night = utc_clock("2026-12-25T23:30:00Z");
            assert_eq!(
                store.try_claim_delivery(
                    &cfg,
                    &late_night,
                    DeliveryKind::Autonomous,
                    Some(HeldMessage {
                        at: late_night.unix_secs,
                        bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                        title: "Flight price dropped".into(),
                        summary: "BLR to DEL dropped to 4200 INR".into(),
                        kind: "routine".into(),
                    }),
                ),
                DeliveryDecision::HoldQuietHours
            );
            assert_eq!(
                store.try_claim_delivery(&cfg, &late_night, DeliveryKind::Approval, None),
                DeliveryDecision::Deliver
            );
            assert_eq!(
                store.try_claim_delivery(&cfg, &late_night, DeliveryKind::UserFailure, None),
                DeliveryDecision::Deliver
            );

            // 06:30 next morning (still inside quiet hours 22:00-07:00) -> catch-up waits!
            let still_quiet = utc_clock("2026-12-26T06:30:00Z");
            assert_eq!(
                store.run_catchup_if_due(&cfg, &still_quiet, &team, None, |_| panic!("must wait")),
                CatchupTickOutcome::NotDue
            );

            // 07:00 (quiet hours end) -> catch-up fires once and includes the overnight held message!
            let morning = utc_clock("2026-12-26T07:00:00Z");
            let res = store.run_catchup_if_due(&cfg, &morning, &team, None, |_| CatchupInputs::default());
            let CatchupTickOutcome::Posted { text, .. } = res else {
                panic!("expected catch-up after quiet hours, got {res:?}");
            };
            assert!(text.contains("Flight price dropped"), "{text}");
            assert!(store.snapshot().held.is_empty());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daily_limit_holds_excess_messages_and_delivers_them_in_next_catchup() {
        let dir = temp_dir("daily-limit");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_ephemeral();
        let mut cfg = enabled_settings();
        cfg.checkin_daily_limit = 2;

        crate::notify::with_test_inbox_path(Some(inbox), || {
            let day1_10 = utc_clock("2026-12-25T10:00:00Z");
            let day1_11 = utc_clock("2026-12-25T11:00:00Z");
            let day1_12 = utc_clock("2026-12-25T12:00:00Z");

            // First two autonomous messages deliver (count 1, 2).
            assert_eq!(
                store.try_claim_delivery(&cfg, &day1_10, DeliveryKind::Autonomous, None),
                DeliveryDecision::Deliver
            );
            assert_eq!(
                store.try_claim_delivery(&cfg, &day1_11, DeliveryKind::Autonomous, None),
                DeliveryDecision::Deliver
            );

            // Third autonomous message exceeds daily limit -> held!
            assert_eq!(
                store.try_claim_delivery(
                    &cfg,
                    &day1_12,
                    DeliveryKind::Autonomous,
                    Some(HeldMessage {
                        at: day1_12.unix_secs,
                        bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                        title: "Package out for delivery".into(),
                        summary: "Courier arrives before 6pm".into(),
                        kind: "routine".into(),
                    }),
                ),
                DeliveryDecision::HoldDailyLimit
            );
            assert_eq!(store.snapshot().held.len(), 1);

            // Approvals and user failures still bypass the daily limit!
            assert_eq!(
                store.try_claim_delivery(&cfg, &day1_12, DeliveryKind::Approval, None),
                DeliveryDecision::Deliver
            );
            assert_eq!(
                store.try_claim_delivery(&cfg, &day1_12, DeliveryKind::UserFailure, None),
                DeliveryDecision::Deliver
            );

            // Next morning at 08:30 -> catch-up posts with the held message and clears held.
            let day2 = utc_clock("2026-12-26T08:30:00Z");
            let res = store.run_catchup_if_due(&cfg, &day2, &team, None, |_| CatchupInputs::default());
            let CatchupTickOutcome::Posted { text, .. } = res else {
                panic!("expected catch-up with held message, got {res:?}");
            };
            assert!(text.contains("Package out for delivery"), "{text}");
            assert!(text.contains("Courier arrives before 6pm"), "{text}");
            assert!(store.snapshot().held.is_empty());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_to_say_posts_no_message_and_stays_silent_for_rest_of_day() {
        let dir = temp_dir("nothing-to-say");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let inbox = dir.join("inbox.json");
        let team = ComputerTeamManager::new_ephemeral();
        let cfg = enabled_settings();

        crate::notify::with_test_inbox_path(Some(inbox), || {
            let now = utc_clock("2026-12-25T08:30:00Z");
            let res = store.run_catchup_if_due(&cfg, &now, &team, None, |_| CatchupInputs::default());
            assert_eq!(res, CatchupTickOutcome::NothingToSay);
            assert!(team.list().is_empty());
            assert!(crate::notify::list_inbox().is_empty());

            // Later tick the same day is O(1) NotDue (does not re-evaluate).
            let later = utc_clock("2026-12-25T15:00:00Z");
            assert_eq!(
                store.run_catchup_if_due(&cfg, &later, &team, None, |_| panic!("must not gather")),
                CatchupTickOutcome::NotDue
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_up_found_posts_promise_session_and_ends_follow_up_even_when_checkins_off() {
        let dir = temp_dir("followup-found");
        let rpath = dir.join("routines.json");
        let inbox = dir.join("inbox.json");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let team = ComputerTeamManager::new_with_history_path(Some(dir.join("history.json")));
        // Default settings have checkins_enabled = false; user-asked follow-ups still run!
        let cfg = ComputerSettings::default();
        assert!(!cfg.checkins_enabled);

        let t0 = utc_clock("2026-12-25T10:00:00Z");
        let routine = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();
        assert_eq!(routine.name, "Waiting for Priya, about Friday practice");
        assert_eq!(routine.schedule, "*/30 * * * *");

        // 29 minutes later -> not due yet.
        let t29 = utc_clock("2026-12-25T10:29:00Z");
        assert!(crate::scheduler::claim_due_routines_at(&rpath, &t29, &HashMap::new(), false).is_empty());

        // 30 minutes later -> due!
        let t30 = utc_clock("2026-12-25T10:30:00Z");
        let claimed = crate::scheduler::claim_due_routines_at(&rpath, &t30, &HashMap::new(), false);
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, routine.id);

        crate::notify::with_test_inbox_path(Some(inbox), || {
            let outcome = handle_follow_up_probe_result_at(
                &rpath,
                &store,
                &cfg,
                &t30,
                &team,
                None,
                &claimed[0],
                "REPLY_FOUND\nPriya replied saying Friday at 6pm works. Suggested reply: \"Great, see you at 6!\"",
            );
            let FollowUpDeliveryOutcome::Posted { session_id, title } = outcome else {
                panic!("expected posted outcome, got {outcome:?}");
            };
            assert_eq!(title, "Priya replied");

            let session = team.get(&session_id).unwrap();
            assert_eq!(session.origin, "promise");
            assert_eq!(session.title.as_deref(), Some("Priya replied"));
            assert!(session.task.is_empty());
            assert_eq!(session.status, "done");
            assert!(session.final_reply.contains("Friday at 6pm"));

            // Follow-up ended (disabled) and will never claim again.
            let after = crate::scheduler::list_routines_at(&rpath, &t30);
            let saved = after.iter().find(|r| r.id == routine.id).unwrap();
            assert!(!saved.enabled);
            assert_eq!(saved.last_status.as_deref(), Some("done"));
            let t60 = utc_clock("2026-12-25T11:00:00Z");
            assert!(crate::scheduler::claim_due_routines_at(&rpath, &t60, &HashMap::new(), false).is_empty());

            // Check-ins off: catch-up stays disabled even with this finished session.
            assert_eq!(
                store.run_catchup_if_due(&cfg, &t60, &team, None, |_| panic!("off")),
                CatchupTickOutcome::NotDue
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_follow_up_only_claims_a_reply_the_engine_marked() {
        for unclear in [
            "The inbox asked me to sign in, so I could not see Priya's messages.",
            "CANNOT_LOOK\nThe page asks for a sign-in.",
            "Priya replied: Friday works.",
            "REPLY_FOUND",
            "REPLY_FOUND\nCANNOT_LOOK",
            "REPLY_FOUND\nPriya said yes.\nNOTHING_NEW",
        ] {
            assert_eq!(classify_follow_up_reply(unclear), FollowUpReply::Unclear, "{unclear}");
        }
        for silent in ["NOTHING_NEW", "**NOTHING_NEW**", "I looked twice. NOTHING_NEW."] {
            assert_eq!(classify_follow_up_reply(silent), FollowUpReply::NothingNew, "{silent}");
        }
        assert_eq!(
            classify_follow_up_reply("**REPLY_FOUND**\nClaude replied: Friday works."),
            FollowUpReply::Found("Claude replied: Friday works.".into())
        );
    }

    #[test]
    fn follow_up_nothing_new_leaves_zero_trace_including_with_surrounding_words() {
        let dir = temp_dir("nothing-new");
        let rpath = dir.join("routines.json");
        let hist_path = dir.join("history.json");
        let inbox = dir.join("inbox.json");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let team = ComputerTeamManager::new_with_history_path(Some(hist_path.clone()));
        let mut stream_rx = team.subscribe_stream();
        let cfg = enabled_settings();

        let t0 = utc_clock("2026-12-25T10:00:00Z");
        let routine = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();

        let variants = [
            "NOTHING_NEW",
            "  NOTHING_NEW \n",
            "`NOTHING_NEW`.",
            "**NOTHING_NEW**",
            "nothing_new",
            "<think>Checking Gmail for Priya...</think>\nNOTHING_NEW",
            "I checked Gmail and there are no new messages from Priya yet.\n\nNOTHING_NEW",
            "NOTHING_NEW — Priya has not replied about Friday practice yet.",
            "Result: NOTHING_NEW (inbox checked)",
            "   ",
        ];

        crate::notify::with_test_inbox_path(Some(inbox), || {
            for (idx, variant) in variants.iter().enumerate() {
                let tick_time = WallClock::from_unix_offset(
                    t0.unix_secs + (idx as u64 + 1) * 1800,
                    0,
                    "UTC",
                );
                let out = handle_follow_up_probe_result_at(
                    &rpath,
                    &store,
                    &cfg,
                    &tick_time,
                    &team,
                    None,
                    &routine,
                    variant,
                );
                assert_eq!(out, FollowUpDeliveryOutcome::Silent, "variant={variant:?}");
            }

            // Zero sessions created, zero stream events, zero inbox notifications, zero history, zero bot context.
            assert!(team.list().is_empty());
            assert!(stream_rx.try_recv().is_err());
            assert!(crate::notify::list_inbox().is_empty());
            assert!(!hist_path.exists());
            let ctx = team.build_history_context(crate::bots::DEFAULT_BOT_ID, None, "next");
            assert!(!ctx.contains("NOTHING_NEW"));
            assert!(ctx.is_empty());
            assert!(store.snapshot().held.is_empty());

            // Follow-up stays enabled for future checks.
            let after = crate::scheduler::list_routines_at(&rpath, &t0);
            let saved = after.iter().find(|r| r.id == routine.id).unwrap();
            assert!(saved.enabled);
            assert_eq!(saved.last_status.as_deref(), Some("silent"));
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_up_expired_posts_once_and_ends() {
        let dir = temp_dir("expired");
        let rpath = dir.join("routines.json");
        let inbox = dir.join("inbox.json");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let team = ComputerTeamManager::new_ephemeral();
        let cfg = ComputerSettings::default(); // off, user follow-up still reports expiry

        let t0 = utc_clock("2026-12-25T10:00:00Z");
        let routine = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-25T12:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();

        crate::notify::with_test_inbox_path(Some(inbox), || {
            // Before until -> does not expire.
            let t_before = utc_clock("2026-12-25T11:59:00Z");
            assert_eq!(
                expire_due_follow_ups_at(&rpath, &store, &cfg, &t_before, &team, None, None),
                0
            );
            assert!(team.list().is_empty());

            // At until -> expires once, posts stored-state message, disables routine.
            let t_until = utc_clock("2026-12-25T12:00:00Z");
            // Not claimed for a model check once expired.
            assert!(crate::scheduler::claim_due_routines_at(&rpath, &t_until, &HashMap::new(), false).is_empty());
            assert_eq!(
                expire_due_follow_ups_at(&rpath, &store, &cfg, &t_until, &team, None, None),
                1
            );
            let sessions = team.list();
            assert_eq!(sessions.len(), 1);
            let s = team.get(&sessions[0].id).unwrap();
            assert_eq!(s.origin, "promise");
            assert_eq!(s.title.as_deref(), Some("No reply from Priya"));
            assert!(s.task.is_empty());
            assert!(s.final_reply.contains("Priya"));
            assert!(s.final_reply.contains("Friday practice"));
            assert!(s.final_reply.contains("12:00"));

            // Second tick -> never posts a second time.
            let t_after = utc_clock("2026-12-25T12:00:10Z");
            assert_eq!(
                expire_due_follow_ups_at(&rpath, &store, &cfg, &t_after, &team, None, None),
                0
            );
            assert_eq!(team.list().len(), 1);
            let saved = crate::scheduler::list_routines_at(&rpath, &t_after)
                .into_iter()
                .find(|r| r.id == routine.id)
                .unwrap();
            assert!(!saved.enabled);
            assert_eq!(saved.last_status.as_deref(), Some("expired"));
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_bot_removes_its_follow_ups_and_held_messages() {
        let dir = temp_dir("bot-deleted");
        let rpath = dir.join("routines.json");
        let cards = crate::bot_cards::BotCardsStore::for_test(dir.join("cards.json"));
        let tasks = crate::bot_cards::BotTasksStore::for_test(dir.join("tasks.json"));
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let t0 = utc_clock("2026-12-25T10:00:00Z");

        let bot_fu = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some("bot-mail-custom".into()),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();
        let other_fu = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                follow_up: Some(FollowUpSpec {
                    who: "Sam".into(),
                    about: "Design review".into(),
                    where_to_look: "Slack".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();

        store.hold_message(HeldMessage {
            at: t0.unix_secs,
            bot_id: Some("bot-mail-custom".into()),
            title: "Priya replied".into(),
            summary: "See you at 6".into(),
            kind: "follow_up".into(),
        });

        let cleanup = crate::bots::cleanup_deleted_bot_resources(
            "bot-mail-custom",
            &cards,
            &tasks,
            Some(&rpath),
        );
        assert_eq!(cleanup.routines_removed, 1);
        assert_eq!(store.remove_held_for_bot("bot-mail-custom"), 1);

        let remaining = crate::scheduler::list_routines_at(&rpath, &t0);
        assert!(!remaining.iter().any(|r| r.id == bot_fu.id));
        assert!(remaining.iter().any(|r| r.id == other_fu.id));
        assert!(store.snapshot().held.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_routines_and_checkins_files_load_and_bad_values_fall_back() {
        let dir = temp_dir("old-files");

        // 1. Old computer-settings.json without any checkin_* fields.
        let settings_path = dir.join("computer-settings.json");
        std::fs::write(
            &settings_path,
            r#"{"default_harness":"claude","default_mode":"virtual","max_chain_depth":4}"#,
        )
        .unwrap();
        let loaded = crate::computer_team::load_computer_settings_at(&settings_path);
        assert!(!loaded.checkins_enabled);
        assert_eq!(loaded.checkin_time, "08:30");
        assert_eq!(loaded.checkin_quiet, "22:00-07:00");
        assert_eq!(loaded.checkin_daily_limit, 3);

        // 2. Bad checkin values fall back / clamp cleanly.
        let saved_bad = crate::computer_team::save_computer_settings_at(
            &settings_path,
            ComputerSettings {
                checkins_enabled: true,
                checkin_time: "25:99".into(),
                checkin_quiet: "not-a-range".into(),
                checkin_daily_limit: 0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(saved_bad.checkins_enabled);
        assert_eq!(saved_bad.checkin_time, "08:30");
        assert_eq!(saved_bad.checkin_quiet, "22:00-07:00");
        assert_eq!(saved_bad.checkin_daily_limit, 1);

        let saved_high = crate::computer_team::save_computer_settings_at(
            &settings_path,
            ComputerSettings {
                checkins_enabled: true,
                checkin_time: "7:5".into(),
                checkin_quiet: "23:00 - 6:30".into(),
                checkin_daily_limit: 999,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(saved_high.checkin_time, "07:05");
        assert_eq!(saved_high.checkin_quiet, "23:00-06:30");
        assert_eq!(saved_high.checkin_daily_limit, MAX_CHECKIN_DAILY_LIMIT);

        // 3. Old computer-routines.json without `follow_up`.
        let rpath = dir.join("computer-routines.json");
        std::fs::write(
            &rpath,
            r#"[{"id":"rt-old1","name":"Morning brief","kind":"cron","schedule":"0 9 * * *","prompt":"Check mail","enabled":true}]"#,
        )
        .unwrap();
        let routines = crate::scheduler::list_routines_at(&rpath, &utc_clock("2026-12-25T08:00:00Z"));
        assert_eq!(routines.len(), 1);
        assert_eq!(routines[0].id, "rt-old1");
        assert!(routines[0].follow_up.is_none());

        // 4. Old/empty checkins.json loads default state cleanly.
        let cpath = dir.join("checkins.json");
        std::fs::write(&cpath, "{}").unwrap();
        let store = CheckinStore::for_test(cpath);
        assert_eq!(store.snapshot(), CheckinState::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn follow_up_prompt_is_read_only_and_commit_gate_blocks_all_sends() {
        let now = utc_clock("2026-12-25T10:00:00Z");
        let spec = FollowUpSpec {
            who: "Priya".into(),
            about: "Friday practice".into(),
            where_to_look: "Gmail".into(),
            until: "2026-12-26T18:00:00Z".into(),
            until_unix: Some(crate::time::parse_rfc3339("2026-12-26T18:00:00Z").unwrap()),
        };
        let prompt = build_follow_up_prompt(&spec, &now, Some(now.unix_secs - 600));
        assert!(prompt.contains("READ ONLY"));
        assert!(prompt.contains("NEVER send"));
        assert!(prompt.contains(NOTHING_NEW_TOKEN));

        // CommitGate refuses Send, Post, Pay, and Delete immediately without prompting.
        let gate = read_only_commit_gate();
        for label in ["Send", "Post", "Pay $20", "Delete"] {
            let commit = crate::commit_gate::Commit {
                values: vec!["See you at 6".into()],
                ..crate::commit_gate::Commit::named(label)
            };
            let err = gate.check("main", &commit).await.unwrap_err();
            assert!(err.is::<crate::commit_gate::Refused>(), "expected Refused for {label}");
        }

        // ReadOnlyFollowUpExtension blocks mutating tools like browser_upload and computer_act.
        struct DummyExt;
        #[async_trait::async_trait]
        impl Extension for DummyExt {
            fn tools(&self, _grant: &Grant) -> Vec<Value> {
                vec![
                    json!({ "name": "browser_dom" }),
                    json!({ "name": "browser_upload" }),
                    json!({ "name": "computer_screen" }),
                    json!({ "name": "computer_act" }),
                    json!({ "name": "use_terminal" }),
                ]
            }
            async fn call(&self, _grant: &Grant, name: &str, _args: &Value) -> Option<Value> {
                Some(json!({ "called": name }))
            }
        }
        let wrapped = ReadOnlyFollowUpExtension::new(Arc::new(DummyExt));
        let grant = Grant { run: "fu-1".into(), page: "main".into(), unit: String::new() };
        let visible: Vec<String> = wrapped
            .tools(&grant)
            .into_iter()
            .filter_map(|v| v["name"].as_str().map(str::to_string))
            .collect();
        assert_eq!(visible, vec!["browser_dom", "computer_screen"]);
        let blocked = wrapped.call(&grant, "computer_act", &json!({})).await.unwrap();
        assert_eq!(blocked["isError"], true);
        let allowed = wrapped.call(&grant, "browser_dom", &json!({})).await.unwrap();
        assert_eq!(allowed["called"], "browser_dom");
    }

    #[test]
    fn computer_schedule_follow_up_action_stores_routine_and_validates_inputs() {
        let dir = temp_dir("schedule-action");
        let rpath = dir.join("routines.json");
        let now = utc_clock("2026-12-25T10:00:00Z");
        let cfg = ComputerSettings::default();

        // Explicit user_requested: false is refused.
        let refused = crate::scheduler::handle_computer_schedule_at(
            &rpath,
            &now,
            "follow_up",
            &json!({
                "who": "Priya",
                "about": "Friday practice",
                "where": "Gmail",
                "until": "tomorrow 18:00",
                "user_requested": false,
            }),
            "claude",
            None,
            "comp-1234",
            Some("bot-custom".into()),
            0,
            &cfg,
        );
        assert!(refused.is_err());

        // Valid follow_up stores a ComputerRoutine with follow_up: { who, about, where, until }.
        let ok = crate::scheduler::handle_computer_schedule_at(
            &rpath,
            &now,
            "follow_up",
            &json!({
                "who": "Priya",
                "about": "Friday practice",
                "where": "Gmail",
                "until": "tomorrow 18:00",
            }),
            "claude",
            None,
            "comp-1234",
            Some("bot-custom".into()),
            0,
            &cfg,
        )
        .unwrap();
        assert_eq!(ok["ok"], true);
        let r = &ok["routine"];
        assert_eq!(r["kind"], "follow_up");
        assert_eq!(r["bot_id"], "bot-custom");
        assert_eq!(r["schedule"], "*/30 * * * *");
        assert_eq!(r["prompt"], "Look for a reply from Priya about Friday practice.");
        assert_eq!(r["follow_up"]["who"], "Priya");
        assert_eq!(r["follow_up"]["about"], "Friday practice");
        assert_eq!(r["follow_up"]["where"], "Gmail");
        assert_eq!(r["follow_up"]["until"], "2026-12-26T18:00:00Z");

        // Reject faster-than-30m follow-up cadence.
        let too_fast = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                schedule: "*/5 * * * *".into(),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &now,
        );
        assert!(too_fast.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_up_found_during_quiet_hours_ends_routine_and_joins_next_catchup() {
        let dir = temp_dir("followup-quiet-held");
        let rpath = dir.join("routines.json");
        let inbox = dir.join("inbox.json");
        let store = CheckinStore::for_test(dir.join("checkins.json"));
        let team = ComputerTeamManager::new_ephemeral();
        let cfg = enabled_settings(); // quiet 22:00-07:00, catch-up 08:30

        let t0 = utc_clock("2026-12-25T18:00:00Z");
        let routine = crate::scheduler::upsert_routine_at(
            &rpath,
            ComputerRoutine {
                kind: "follow_up".into(),
                bot_id: Some(crate::bots::DEFAULT_BOT_ID.into()),
                follow_up: Some(FollowUpSpec {
                    who: "Priya".into(),
                    about: "Friday practice".into(),
                    where_to_look: "Gmail".into(),
                    until: "2026-12-26T18:00:00Z".into(),
                    until_unix: None,
                }),
                ..Default::default()
            },
            &t0,
        )
        .unwrap();

        crate::notify::with_test_inbox_path(Some(inbox), || {
            let quiet_night = utc_clock("2026-12-25T23:30:00Z");
            let out = handle_follow_up_probe_result_at(
                &rpath,
                &store,
                &cfg,
                &quiet_night,
                &team,
                None,
                &routine,
                "REPLY_FOUND\nPriya replied: Let's move practice to 6:30pm.",
            );
            assert_eq!(
                out,
                FollowUpDeliveryOutcome::Held {
                    reason: DeliveryDecision::HoldQuietHours,
                    title: "Priya replied".into(),
                }
            );
            // The full reply waits in the conversation, without a notification, and the follow-up ended.
            let kept = team.list();
            assert_eq!(kept.len(), 1);
            let kept = team.get(&kept[0].id).unwrap();
            assert!(kept.final_reply.contains("6:30pm"), "{}", kept.final_reply);
            assert!(!kept.final_reply.contains("REPLY_FOUND"));
            assert!(crate::notify::list_inbox().is_empty());
            let saved = crate::scheduler::list_routines_at(&rpath, &quiet_night)
                .into_iter()
                .find(|r| r.id == routine.id)
                .unwrap();
            assert!(!saved.enabled);

            // Next morning at 08:30: catch-up delivers Priya's held reply!
            let morning = utc_clock("2026-12-26T08:30:00Z");
            let catchup = store.run_catchup_if_due(&cfg, &morning, &team, None, |_| {
                CatchupInputs::default()
            });
            let CatchupTickOutcome::Posted { text, .. } = catchup else {
                panic!("expected morning catch-up, got {catchup:?}");
            };
            assert!(text.contains("Priya replied"), "{text}");
            assert!(text.contains("6:30pm"), "{text}");
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
