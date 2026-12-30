//! Bot cards, private Pages, tracked Tasks, and generic MCP outbound/tool classification.
//!
//! Covers Phases 2, 3, 4, 5, and 10 of `docs/bots-end-goal-plan.md`:
//! - `Card` (`question | draft | offer | result | team | connect`) with persistent store & audit trail
//! - `BotPage` private local markdown reports with citations (`page_publish`, no public routes)
//! - `BotTask` resume-body task tracking per bot
//! - `ToolClass` table & deterministic outbound classifier (custom tools default to outbound until marked read-only;
//!   schema hash changes reset classification to `unknown`; voice sends enforce Section 7.2 confirmation rules)

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn state_root() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    crate::settings::home_dir().map(|h| h.join(".taskmaster"))
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) {
    let _ = crate::log::write_private_json(path, val);
}

// ---------------------------------------------------------------------------
// Cards (Phases 2, 4, 6, 10)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftAuditEntry {
    pub at: u64,
    /// `"created" | "edited" | "discarded" | "sent" | "send_blocked" | "expired"`
    pub action: String,
    /// `"tap" | "voice" | "typed" | "system"`
    pub via: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Card {
    pub id: String,
    pub bot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `"question" | "draft" | "offer" | "result" | "team" | "connect"`
    pub kind: String,
    pub created_at: u64,
    /// `"open" | "answered" | "expired" | "cancelled"`
    pub status: String,
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub allow_custom: bool,
    #[serde(default = "default_true")]
    pub allow_skip: bool,
    #[serde(default)]
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Value>,
    /// `"tap" | "voice" | "typed"`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audit_log: Vec<DraftAuditEntry>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CardAnswerRequest {
    pub choice: Vec<String>,
    pub text: Option<String>,
    pub skipped: bool,
    /// `"tap" | "voice" | "typed"`
    pub via: Option<String>,
    pub action: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct DraftSendRequest {
    /// `"tap" | "voice" | "typed"`
    pub via: String,
    pub transcript: Option<String>,
    pub via_push_to_talk: bool,
    pub ms_since_readback: Option<u64>,
    pub draft_changed_since_readback: bool,
    pub reviewed_payload: Option<Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CardsDisk {
    #[serde(default)]
    cards: Vec<Card>,
}

pub struct BotCardsStore {
    path: Option<PathBuf>,
    cards: Mutex<Vec<Card>>,
    persist_lock: Mutex<()>,
    rev: AtomicU64,
}

static GLOBAL_CARDS: OnceLock<Arc<BotCardsStore>> = OnceLock::new();

impl BotCardsStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_CARDS.get_or_init(|| {
            Arc::new(Self::open(state_root().map(|r| r.join("bot-cards.json"))))
        })
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let cards = path
            .as_deref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<CardsDisk>(&b).ok())
            .map(|d| d.cards)
            .unwrap_or_default();
        Self {
            path,
            cards: Mutex::new(cards),
            persist_lock: Mutex::new(()),
            rev: AtomicU64::new(1),
        }
    }

    pub fn rev(&self) -> u64 {
        self.rev.load(Ordering::Acquire)
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_snapshot(&self, list: Vec<Card>) {
        self.rev.fetch_add(1, Ordering::Release);
        if let Some(ref path) = self.path {
            let _io = self.persist_lock.lock().unwrap();
            write_json_atomic(path, &CardsDisk { cards: list });
        }
    }

    pub fn list_for_bot(&self, bot_id: &str, status: Option<&str>) -> Vec<Card> {
        let guard = self.cards.lock().unwrap();
        guard
            .iter()
            .filter(|c| c.bot_id == bot_id && status.is_none_or(|st| c.status == st))
            .cloned()
            .collect()
    }

    /// One snapshot per Inbox open. Count and page under the same lock so a
    /// concurrent answer cannot change the total halfway through a read.
    pub fn inbox(&self, offset: usize) -> (Vec<Card>, usize) {
        Self::open_page(&self.cards.lock().unwrap(), None, offset)
    }

    /// Inbox snapshot filtered to bots that currently exist so deleted bots never appear.
    pub fn inbox_for_bots(&self, existing_bots: &HashSet<String>, offset: usize) -> (Vec<Card>, usize) {
        Self::open_page(&self.cards.lock().unwrap(), Some(existing_bots), offset)
    }

    fn open_page(cards: &[Card], existing_bots: Option<&HashSet<String>>, offset: usize) -> (Vec<Card>, usize) {
        let mut page = Vec::new();
        let mut total = 0;
        for card in cards
            .iter()
            .rev()
            .filter(|c| c.status == "open" && existing_bots.is_none_or(|set| set.contains(&c.bot_id)))
        {
            if total >= offset && page.len() < 80 {
                page.push(card.clone());
            }
            total += 1;
        }
        (page, total)
    }

    /// Close all open or in-flight cards owned by a deleted bot.
    pub fn close_for_bot(&self, bot_id: &str) -> usize {
        let target = bot_id.trim();
        if target.is_empty() {
            return 0;
        }
        let now = unix_now();
        let mut closed = 0usize;
        let mut guard = self.cards.lock().unwrap();
        for card in guard.iter_mut() {
            if card.bot_id == target && matches!(card.status.as_str(), "open" | "sending") {
                card.status = "cancelled".into();
                card.answered_by = Some("system".into());
                card.answered_at = Some(now);
                card.answer = Some(json!({ "bot_deleted": true }));
                if card.kind == "draft" {
                    card.audit_log.push(DraftAuditEntry {
                        at: now,
                        action: "discarded".into(),
                        via: "system".into(),
                        channel: card.payload["server"].as_str().unwrap_or("mcp").to_string(),
                        text: card.payload["preview"].as_str().unwrap_or(&card.prompt).to_string(),
                        transcript: None,
                    });
                }
                closed += 1;
            }
        }
        let snapshot = (closed > 0).then(|| guard.clone());
        drop(guard);
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        closed
    }

    /// Keep pending decisions ahead of completed activity in the relay snapshot.
    pub fn relay_cards(&self) -> (Vec<Card>, usize) {
        let cards = self.cards.lock().unwrap();
        let (mut page, total) = Self::open_page(&cards, None, 0);
        let remaining = 80 - page.len();
        if remaining > 0 {
            page.extend(cards.iter().rev().filter(|c| c.status != "open").take(remaining).cloned());
        }
        (page, total)
    }

    pub fn get(&self, card_id: &str) -> Option<Card> {
        self.cards
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == card_id)
            .cloned()
    }

    pub fn create(&self, mut card: Card) -> Card {
        if card.id.trim().is_empty() {
            card.id = format!(
                "card-{}",
                crate::secret::random_hex(4).unwrap_or_else(|_| format!("{}", unix_now()))
            );
        }
        if card.created_at == 0 {
            card.created_at = unix_now();
        }
        if card.status.trim().is_empty() {
            card.status = if card.kind == "result" || card.kind == "team" {
                "answered".into()
            } else {
                "open".into()
            };
        }
        if card.kind == "draft" && card.audit_log.is_empty() {
            let preview = card.payload["preview"]
                .as_str()
                .unwrap_or(&card.prompt)
                .to_string();
            let channel = card.payload["server"].as_str().unwrap_or("mcp").to_string();
            card.audit_log.push(DraftAuditEntry {
                at: card.created_at,
                action: "created".into(),
                via: "system".into(),
                channel,
                text: preview,
                transcript: None,
            });
        }
        let mut guard = self.cards.lock().unwrap();
        guard.push(card.clone());
        // One insertion × the retained history. Never evict pending work
        // because a later team update or result consumed a history slot.
        if guard.len() > 500 {
            let mut excess = guard.len() - 500;
            guard.retain(|c| {
                if excess == 0 || matches!(c.status.as_str(), "open" | "sending") {
                    return true;
                }
                excess -= 1;
                false
            });
        }
        let snapshot = guard.clone();
        drop(guard);
        self.persist_snapshot(snapshot);
        card
    }

    /// Answer any card except sending a draft (drafts must go through `send_draft`).
    pub fn answer(&self, bot_id: &str, card_id: &str, req: CardAnswerRequest) -> Result<Card> {
        let via = normalize_via(req.via.as_deref());
        let action = req.action.as_deref().unwrap_or("").trim().to_ascii_lowercase();
        let mut guard = self.cards.lock().unwrap();
        let card = guard
            .iter_mut()
            .find(|c| c.id == card_id && c.bot_id == bot_id)
            .context("card not found")?;

        if card.kind == "draft" {
            if action == "edit" {
                let Some(next_text) = req.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                    bail!("edited draft text is required");
                };
                if card.status != "open" {
                    bail!("draft card is no longer open ({})", card.status);
                }
                let args = card.payload.get_mut("arguments").and_then(Value::as_object_mut)
                    .context("This draft has no editable message.")?;
                let key = ["text", "body", "message", "content", "status", "title", "subject"]
                    .into_iter()
                    .find(|key| args.get(*key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()))
                    .context("This draft has no editable message.")?;
                args.insert(key.into(), Value::String(next_text.to_string()));
                card.payload["preview"] = json!(next_text);
                card.payload["edited_at"] = json!(unix_now());
                card.prompt = next_text.to_string();
                card.audit_log.push(DraftAuditEntry {
                    at: unix_now(),
                    action: "edited".into(),
                    via: via.clone(),
                    channel: card.payload["server"].as_str().unwrap_or("mcp").to_string(),
                    text: next_text.to_string(),
                    transcript: None,
                });
                let out = card.clone();
                let snapshot = guard.clone();
                drop(guard);
                self.persist_snapshot(snapshot);
                return Ok(out);
            }
            if req.skipped || action == "discard" || action == "cancel" {
                if card.status != "open" {
                    bail!("draft card is already {}", card.status);
                }
                card.status = "cancelled".into();
                card.answered_by = Some(via.clone());
                card.answered_at = Some(unix_now());
                card.answer = Some(json!({ "discarded": true }));
                card.audit_log.push(DraftAuditEntry {
                    at: unix_now(),
                    action: "discarded".into(),
                    via,
                    channel: card.payload["server"].as_str().unwrap_or("mcp").to_string(),
                    text: card.payload["preview"].as_str().unwrap_or(&card.prompt).to_string(),
                    transcript: None,
                });
                let out = card.clone();
                let snapshot = guard.clone();
                drop(guard);
                self.persist_snapshot(snapshot);
                return Ok(out);
            }
            bail!("draft cards cannot be sent via `answer`; use `POST /api/bots/{bot_id}/cards/{card_id}/send`");
        }

        if card.status != "open" {
            bail!("card is already {}", card.status);
        }

        let declined_choice = req
            .choice
            .iter()
            .any(|c| matches!(c.trim().to_ascii_lowercase().as_str(), "not now" | "skip" | "cancel" | "no"));
        card.status = if req.skipped || action == "skip" || action == "not_now" || (card.kind == "offer" && declined_choice) {
            "cancelled".into()
        } else {
            "answered".into()
        };
        card.answered_by = Some(via);
        card.answered_at = Some(unix_now());
        card.answer = Some(json!({
            "choice": req.choice,
            "text": req.text,
            "skipped": req.skipped,
            "action": (!action.is_empty()).then_some(action),
        }));
        let out = card.clone();
        let snapshot = guard.clone();
        drop(guard);
        self.persist_snapshot(snapshot);
        Ok(out)
    }

    /// Enforce Safety Sections 7.1 & 7.2 before executing a stored draft call.
    pub fn authorize_draft_send(
        &self,
        bot_id: &str,
        card_id: &str,
        req: &DraftSendRequest,
        voice_send_enabled: bool,
    ) -> Result<Card> {
        let via = req.via.trim().to_ascii_lowercase();
        let mut guard = self.cards.lock().unwrap();
        let card = guard
            .iter_mut()
            .find(|c| c.id == card_id && c.bot_id == bot_id)
            .context("draft card not found")?;
        if card.kind != "draft" {
            bail!("only `draft` cards can be sent");
        }
        if card.status != "open" {
            bail!("draft card cannot be sent in status `{}`", card.status);
        }

        // Compare while holding the same lock that claims the draft for delivery.
        if req.reviewed_payload.as_ref() != Some(&card.payload) {
            bail!("Review the current draft before sending.");
        }

        let channel = card.payload["server"].as_str().unwrap_or("mcp").to_string();
        let preview = card.payload["preview"].as_str().unwrap_or(&card.prompt).to_string();
        let multi_or_money = card.payload["multi_recipient_or_money"].as_bool().unwrap_or(false);

        if via != "tap" && via != "voice" {
            card.audit_log.push(DraftAuditEntry {
                at: unix_now(),
                action: "send_blocked".into(),
                via: if via.is_empty() { "unknown".into() } else { via },
                channel,
                text: preview,
                transcript: None,
            });
            let snapshot = guard.clone();
            drop(guard);
            self.persist_snapshot(snapshot);
            bail!("Sending needs a tap on the card or verified voice");
        }

        if via == "voice" {
            let transcript = req.transcript.as_deref().unwrap_or("").trim();
            let low = transcript
                .to_ascii_lowercase()
                .trim_end_matches(['.', '!', '?'])
                .trim()
                .to_string();
            let within_window = req.ms_since_readback.is_some_and(|ms| ms <= 15_000);
            let allowed = voice_send_enabled
                && req.via_push_to_talk
                && !multi_or_money
                && !req.draft_changed_since_readback
                && within_window
                && low == "send it now";
            if !allowed {
                card.audit_log.push(DraftAuditEntry {
                    at: unix_now(),
                    action: "send_blocked".into(),
                    via,
                    channel,
                    text: preview,
                    transcript: (!transcript.is_empty()).then(|| transcript.to_string()),
                });
                let snapshot = guard.clone();
                drop(guard);
                self.persist_snapshot(snapshot);
                bail!("Sending needs a tap on the card");
            }
        }
        card.status = "sending".into();
        let out = card.clone();
        let snapshot = guard.clone();
        drop(guard);
        self.persist_snapshot(snapshot);
        Ok(out)
    }

    pub fn cancel_draft_sending(&self, bot_id: &str, card_id: &str) {
        let snapshot = {
            let mut guard = self.cards.lock().unwrap();
            if let Some(card) = guard.iter_mut().find(|c| c.id == card_id && c.bot_id == bot_id)
                && card.status == "sending"
            {
                card.status = "open".into();
                Some(guard.clone())
            } else {
                None
            }
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
    }

    pub fn complete_draft_send(
        &self,
        bot_id: &str,
        card_id: &str,
        req: &DraftSendRequest,
        result_summary: &str,
    ) -> Result<Card> {
        let via = normalize_via(Some(req.via.as_str()));
        let mut guard = self.cards.lock().unwrap();
        let card = guard
            .iter_mut()
            .find(|c| c.id == card_id && c.bot_id == bot_id)
            .context("draft card not found")?;
        if card.status != "sending" && card.status != "open" {
            bail!("draft card is no longer sendable (`{}`)", card.status);
        }
        let now = unix_now();
        card.status = "answered".into();
        card.answered_by = Some(via.clone());
        card.answered_at = Some(now);
        card.answer = Some(json!({
            "sent": true,
            "result": result_summary,
        }));
        let channel = card.payload["server"].as_str().unwrap_or("mcp").to_string();
        let preview = card.payload["preview"].as_str().unwrap_or(&card.prompt).to_string();
        card.audit_log.push(DraftAuditEntry {
            at: now,
            action: "sent".into(),
            via,
            channel,
            text: preview,
            transcript: req.transcript.clone(),
        });
        let out = card.clone();
        let snapshot = guard.clone();
        drop(guard);
        self.persist_snapshot(snapshot);
        Ok(out)
    }

    /// Expire old open drafts (Section 7.1 invariant: drafts expire WITHOUT sending).
    pub fn expire_old_drafts(&self, max_age_secs: u64) -> usize {
        let now = unix_now();
        let mut expired = 0usize;
        let snapshot = {
            let mut guard = self.cards.lock().unwrap();
            for card in guard.iter_mut() {
                if card.kind == "draft"
                    && card.status == "open"
                    && now.saturating_sub(card.created_at) > max_age_secs
                {
                    card.status = "expired".into();
                    card.audit_log.push(DraftAuditEntry {
                        at: now,
                        action: "expired".into(),
                        via: "system".into(),
                        channel: card.payload["server"].as_str().unwrap_or("mcp").to_string(),
                        text: card.payload["preview"].as_str().unwrap_or(&card.prompt).to_string(),
                        transcript: None,
                    });
                    expired += 1;
                }
            }
            (expired > 0).then(|| guard.clone())
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        expired
    }
}

fn normalize_via(raw: Option<&str>) -> String {
    match raw.unwrap_or("tap").trim().to_ascii_lowercase().as_str() {
        "voice" => "voice".into(),
        "typed" => "typed".into(),
        _ => "tap".into(),
    }
}

// ---------------------------------------------------------------------------
// Private Local Pages (Phase 3)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BotPage {
    pub id: String,
    pub bot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub title: String,
    pub markdown: String,
    pub summary: String,
    #[serde(default)]
    pub citations: Vec<String>,
    pub created_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PagesDisk {
    #[serde(default)]
    pages: Vec<BotPage>,
}

pub struct BotPagesStore {
    path: Option<PathBuf>,
    pages: Mutex<Vec<BotPage>>,
    persist_lock: Mutex<()>,
    rev: AtomicU64,
}

static GLOBAL_PAGES: OnceLock<Arc<BotPagesStore>> = OnceLock::new();

impl BotPagesStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_PAGES.get_or_init(|| {
            Arc::new(Self::open(state_root().map(|r| r.join("bot-pages.json"))))
        })
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let pages = path
            .as_deref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<PagesDisk>(&b).ok())
            .map(|d| d.pages)
            .unwrap_or_default();
        Self {
            path,
            pages: Mutex::new(pages),
            persist_lock: Mutex::new(()),
            rev: AtomicU64::new(1),
        }
    }

    pub fn rev(&self) -> u64 {
        self.rev.load(Ordering::Acquire)
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_snapshot(&self, list: Vec<BotPage>) {
        self.rev.fetch_add(1, Ordering::Release);
        if let Some(ref path) = self.path {
            let _io = self.persist_lock.lock().unwrap();
            write_json_atomic(path, &PagesDisk { pages: list });
        }
    }

    pub fn publish(
        &self,
        bot_id: String,
        session_id: Option<String>,
        title: String,
        markdown: String,
        summary: String,
        citations: Vec<String>,
    ) -> BotPage {
        let page = BotPage {
            id: format!(
                "page-{}",
                crate::secret::random_hex(4).unwrap_or_else(|_| format!("{}", unix_now()))
            ),
            bot_id,
            session_id,
            title: title.trim().chars().take(180).collect(),
            markdown,
            summary: clamp_summary(&summary),
            citations,
            created_at: unix_now(),
        };
        let snapshot = {
            let mut guard = self.pages.lock().unwrap();
            guard.push(page.clone());
            if guard.len() > 250 {
                let drain = guard.len() - 250;
                guard.drain(..drain);
            }
            guard.clone()
        };
        self.persist_snapshot(snapshot);
        page
    }

    pub fn list_for_bot(&self, bot_id: &str) -> Vec<BotPage> {
        self.pages
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.bot_id == bot_id)
            .cloned()
            .collect()
    }

    pub fn get_for_bot(&self, bot_id: &str, page_id: &str) -> Option<BotPage> {
        self.pages
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.bot_id == bot_id && p.id == page_id)
            .cloned()
    }

    pub fn list_recent(&self, limit: usize) -> Vec<BotPage> {
        let guard = self.pages.lock().unwrap();
        let n = guard.len();
        guard[n.saturating_sub(limit)..].to_vec()
    }
}

pub fn clamp_summary(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Bot Tracked Tasks with Resume Body (Phase 5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BotTask {
    pub id: String,
    pub bot_id: String,
    pub title: String,
    /// `"working" | "waiting" | "done" | "failed" | "stopped"`
    pub status: String,
    pub session_id: String,
    #[serde(default)]
    pub body: String,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_ref: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TasksDisk {
    #[serde(default)]
    tasks: Vec<BotTask>,
}

pub struct BotTasksStore {
    path: Option<PathBuf>,
    tasks: Mutex<Vec<BotTask>>,
    persist_lock: Mutex<()>,
}

static GLOBAL_TASKS: OnceLock<Arc<BotTasksStore>> = OnceLock::new();

impl BotTasksStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_TASKS.get_or_init(|| {
            Arc::new(Self::open(state_root().map(|r| r.join("bot-tasks.json"))))
        })
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let tasks = path
            .as_deref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<TasksDisk>(&b).ok())
            .map(|d| d.tasks)
            .unwrap_or_default();
        Self {
            path,
            tasks: Mutex::new(tasks),
            persist_lock: Mutex::new(()),
        }
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_snapshot(&self, list: Vec<BotTask>) {
        if let Some(ref path) = self.path {
            let _io = self.persist_lock.lock().unwrap();
            write_json_atomic(path, &TasksDisk { tasks: list });
        }
    }

    pub fn create_for_session(
        &self,
        bot_id: &str,
        session_id: &str,
        title: &str,
        body: &str,
    ) -> BotTask {
        let now = unix_now();
        let clean_title = title.trim();
        let resolved_title: String = if !clean_title.is_empty() {
            clean_title.chars().take(160).collect()
        } else {
            body.trim()
                .strip_prefix("Queued task:")
                .unwrap_or(body.trim())
                .trim()
                .chars()
                .take(160)
                .collect()
        };
        let task = BotTask {
            id: format!("task-{session_id}"),
            bot_id: bot_id.to_string(),
            title: resolved_title,
            status: "working".into(),
            session_id: session_id.to_string(),
            body: body.to_string(),
            created_at: now,
            updated_at: now,
            result_ref: None,
        };
        let (out, snapshot) = {
            let mut guard = self.tasks.lock().unwrap();
            if let Some(existing) = guard.iter_mut().find(|t| t.session_id == session_id) {
                existing.title = task.title.clone();
                existing.status = "working".into();
                existing.body = task.body.clone();
                existing.updated_at = now;
                (existing.clone(), guard.clone())
            } else {
                guard.push(task.clone());
                if guard.len() > 300 {
                    let drain = guard.len() - 300;
                    guard.drain(..drain);
                }
                (task, guard.clone())
            }
        };
        self.persist_snapshot(snapshot);
        out
    }

    pub fn update_for_session(
        &self,
        session_id: &str,
        status: Option<&str>,
        body: Option<&str>,
        result_ref: Option<&str>,
    ) {
        let snapshot = {
            let mut guard = self.tasks.lock().unwrap();
            if let Some(t) = guard.iter_mut().find(|t| t.session_id == session_id) {
                if let Some(st) = status {
                    t.status = st.to_string();
                }
                if let Some(b) = body {
                    t.body = b.to_string();
                }
                if let Some(r) = result_ref {
                    t.result_ref = Some(r.to_string());
                }
                t.updated_at = unix_now();
                Some(guard.clone())
            } else {
                None
            }
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
    }

    pub fn list_for_bot(&self, bot_id: &str) -> Vec<BotTask> {
        let mut out: Vec<BotTask> = self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .filter(|t| t.bot_id == bot_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        out
    }

    pub fn list_recent(&self, limit: usize) -> Vec<BotTask> {
        let mut out = self.tasks.lock().unwrap().clone();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        out.truncate(limit);
        out
    }

    pub fn get_for_session(&self, session_id: &str) -> Option<BotTask> {
        self.tasks
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.session_id == session_id)
            .cloned()
    }

    /// Stop all open (`working` or `waiting`) tracked tasks owned by a deleted bot.
    pub fn close_for_bot(&self, bot_id: &str) -> usize {
        let target = bot_id.trim();
        if target.is_empty() {
            return 0;
        }
        let now = unix_now();
        let mut closed = 0usize;
        let mut guard = self.tasks.lock().unwrap();
        for task in guard.iter_mut() {
            if task.bot_id == target && matches!(task.status.as_str(), "working" | "waiting") {
                task.status = "stopped".into();
                task.updated_at = now;
                closed += 1;
            }
        }
        let snapshot = (closed > 0).then(|| guard.clone());
        drop(guard);
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        closed
    }

    /// Mark any open (`working` or `waiting`) tracked tasks for the given sessions as `"stopped"`.
    pub fn stop_for_sessions(&self, session_ids: &[String]) -> usize {
        if session_ids.is_empty() {
            return 0;
        }
        let ids: HashSet<&str> = session_ids.iter().map(String::as_str).collect();
        let now = unix_now();
        let mut stopped = 0usize;
        let snapshot = {
            let mut guard = self.tasks.lock().unwrap();
            for task in guard.iter_mut() {
                if ids.contains(task.session_id.as_str())
                    && matches!(task.status.as_str(), "working" | "waiting")
                {
                    task.status = "stopped".into();
                    task.updated_at = now;
                    stopped += 1;
                }
            }
            (stopped > 0).then(|| guard.clone())
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        stopped
    }

    /// Reconcile every open (`working` or `waiting`) tracked task against the current session
    /// statuses and the set of sessions that actually have a live worker or active listener.
    /// Ensures no task stays `"working"` without a live session.
    pub fn reconcile_with_sessions(
        &self,
        session_statuses: &std::collections::HashMap<String, String>,
        live_session_ids: &HashSet<String>,
    ) -> usize {
        let now = unix_now();
        let mut changed = 0usize;
        let snapshot = {
            let mut guard = self.tasks.lock().unwrap();
            for task in guard.iter_mut() {
                if !matches!(task.status.as_str(), "working" | "waiting") {
                    continue;
                }
                let session_status = session_statuses.get(&task.session_id).map(String::as_str);
                let is_live = live_session_ids.contains(&task.session_id);
                // A job that is just starting has its task before it has a worker.
                if !is_live
                    && matches!(session_status, None | Some("running"))
                    && now.saturating_sub(task.created_at) < 10
                    && !live_session_ids.is_empty()
                {
                    continue;
                }
                let desired = match (session_status, is_live) {
                    (Some("running"), true) => "working",
                    (Some("paused" | "needs_human"), true) => "waiting",
                    (Some("done"), _) => "done",
                    (Some("failed"), _) => "failed",
                    _ => "stopped",
                };
                if task.status != desired {
                    task.status = desired.into();
                    task.updated_at = now;
                    changed += 1;
                }
            }
            (changed > 0).then(|| guard.clone())
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// Connector Tool Classification (Phases 4 & 10)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolClassEntry {
    pub server: String,
    pub tool: String,
    /// `"read" | "outbound" | "unknown"`
    pub class: String,
    /// `"preset" | "user" | "default"`
    pub set_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_hash: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ToolClassDisk {
    #[serde(default)]
    entries: BTreeMap<String, ToolClassEntry>,
}

pub struct ToolClassStore {
    path: Option<PathBuf>,
    entries: Mutex<BTreeMap<String, ToolClassEntry>>,
    persist_lock: Mutex<()>,
}

static GLOBAL_TOOL_CLASSES: OnceLock<Arc<ToolClassStore>> = OnceLock::new();

impl ToolClassStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_TOOL_CLASSES.get_or_init(|| {
            Arc::new(Self::open(state_root().map(|r| r.join("tool-classes.json"))))
        })
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_deref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<ToolClassDisk>(&b).ok())
            .map(|d| d.entries)
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
            persist_lock: Mutex::new(()),
        }
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn key(server: &str, tool: &str) -> String {
        format!("{}:{}", server.trim().to_ascii_lowercase(), tool.trim())
    }

    fn persist_snapshot(&self, map: BTreeMap<String, ToolClassEntry>) {
        if let Some(ref path) = self.path {
            let _io = self.persist_lock.lock().unwrap();
            write_json_atomic(path, &ToolClassDisk { entries: map });
        }
    }

    pub fn list_for_server(&self, server: &str) -> Vec<ToolClassEntry> {
        let prefix = format!("{}:", server.trim().to_ascii_lowercase());
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.clone())
            .collect()
    }

    pub fn set_class(
        &self,
        server: &str,
        tool: &str,
        class: &str,
        set_by: &str,
        schema_hash: Option<String>,
    ) -> Result<ToolClassEntry> {
        let norm_class = match class.trim().to_ascii_lowercase().as_str() {
            "read" => "read",
            "outbound" => "outbound",
            "unknown" => "unknown",
            _ => bail!("invalid tool class `{class}` (expected read|outbound|unknown)"),
        };
        let norm_by = match set_by.trim().to_ascii_lowercase().as_str() {
            "preset" => "preset",
            "user" => "user",
            _ => "default",
        };
        let entry = ToolClassEntry {
            server: server.trim().to_string(),
            tool: tool.trim().to_string(),
            class: norm_class.into(),
            set_by: norm_by.into(),
            schema_hash,
        };
        let snapshot = {
            let mut guard = self.entries.lock().unwrap();
            guard.insert(Self::key(server, tool), entry.clone());
            guard.clone()
        };
        self.persist_snapshot(snapshot);
        Ok(entry)
    }

    /// Resolve effective class: user/preset entries hold unless schema hash changed (resets to `"unknown"`).
    pub fn resolve(
        &self,
        server: &str,
        tool: &str,
        preset_class: Option<&str>,
        current_schema_hash: Option<&str>,
    ) -> ToolClassEntry {
        self.resolve_many(server, [(tool, preset_class)], current_schema_hash).pop().unwrap()
    }

    /// Probes × tools: one lookup per tool, at most one disk write per batch.
    pub fn resolve_many<'a>(
        &self,
        server: &str,
        tools: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
        current_schema_hash: Option<&str>,
    ) -> Vec<ToolClassEntry> {
        let (classes, snapshot) = {
            let mut guard = self.entries.lock().unwrap();
            let mut changed = false;
            let mut classes = Vec::new();
            for (tool, preset) in tools {
                let key = Self::key(server, tool);
                if let Some(existing) = guard.get_mut(&key) {
                    if let (Some(prev), Some(cur)) = (existing.schema_hash.as_deref(), current_schema_hash)
                        && !prev.is_empty() && prev != cur
                    {
                        existing.class = "unknown".into();
                        existing.set_by = "default".into();
                        existing.schema_hash = Some(cur.to_owned());
                        changed = true;
                    }
                    classes.push(existing.clone());
                    continue;
                }
                let entry = ToolClassEntry {
                    server: server.trim().to_owned(),
                    tool: tool.trim().to_owned(),
                    class: preset.unwrap_or("unknown").into(),
                    set_by: if preset.is_some() { "preset" } else { "default" }.into(),
                    schema_hash: current_schema_hash.map(str::to_owned),
                };
                if preset.is_some() && current_schema_hash.is_some_and(|h| !h.is_empty()) {
                    guard.insert(key, entry.clone());
                    changed = true;
                }
                classes.push(entry);
            }
            (classes, changed.then(|| guard.clone()))
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
        classes
    }

    /// On schema hash change during probe/pin, reset all saved tools for `server` to `"unknown"`.
    pub fn reset_server_on_schema_change(&self, server: &str, new_schema_hash: &str) {
        let prefix = format!("{}:", server.trim().to_ascii_lowercase());
        let snapshot = {
            let mut guard = self.entries.lock().unwrap();
            let mut changed = false;
            for (k, entry) in guard.iter_mut() {
                if k.starts_with(&prefix) {
                    entry.class = "unknown".into();
                    entry.set_by = "default".into();
                    entry.schema_hash = Some(new_schema_hash.to_string());
                    changed = true;
                }
            }
            changed.then(|| guard.clone())
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
    }
}

/// True when a tool should NEVER execute directly and instead become a user-approved `draft` card.
pub fn should_gate_as_draft(entry: &ToolClassEntry) -> bool {
    if entry.set_by == "user" && entry.class == "read" {
        return false;
    }
    if entry.set_by == "preset" && entry.class == "read" {
        return infer_outbound_by_name(&entry.tool);
    }
    true
}

fn split_tool_tokens(tool: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in tool.chars() {
        if !ch.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if ch.is_ascii_uppercase() && !cur.is_empty() && cur.chars().last().is_some_and(|p| p.is_ascii_lowercase()) {
            tokens.push(std::mem::take(&mut cur));
        }
        cur.push(ch.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

pub fn infer_outbound_by_name(tool: &str) -> bool {
    let tokens = split_tool_tokens(tool);
    if tokens.is_empty() {
        return false;
    }
    let strong_verbs = [
        "post", "send", "reply", "publish", "tweet", "retweet", "forward",
        "merge", "delete", "trash", "remove", "purchase", "buy", "pay",
        "transfer", "deploy", "promote", "share", "invite",
    ];
    if tokens.iter().any(|t| strong_verbs.contains(&t.as_str())) {
        return true;
    }
    if tokens.iter().any(|t| matches!(t.as_str(), "create" | "update"))
        && tokens.iter().any(|t| t == "issue" || t == "issues")
    {
        return true;
    }
    // Nouns like `dm`, `dms`, `email`, `mail`, `comment`, `follow`, `like`, `react`
    // are safe when the tool name explicitly begins with a read verb (`list_dms`, `get_email`).
    let starts_with_read = matches!(
        tokens.first().map(String::as_str),
        Some("get" | "list" | "read" | "search" | "fetch" | "query" | "inspect" | "view" | "show" | "lookup" | "find")
    );
    if starts_with_read {
        return false;
    }
    let contextual = ["dm", "dms", "email", "mail", "comment", "follow", "like", "react"];
    tokens.iter().any(|t| contextual.contains(&t.as_str()))
}

pub fn looks_like_money(tool: &str) -> bool {
    let low = tool.to_ascii_lowercase();
    ["pay", "purchase", "transfer", "charge", "refund", "checkout", "invoice", "subscription", "order"].iter().any(|w| low.contains(w))
}

pub fn looks_like_multi_recipient_or_money(tool: &str, args: &Value) -> bool {
    let low = tool.to_ascii_lowercase();
    if low.contains("pay")
        || low.contains("purchase")
        || low.contains("transfer")
        || low.contains("charge")
        || low.contains("refund")
        || low.contains("mass")
        || low.contains("broadcast")
    {
        return true;
    }
    for key in ["to", "cc", "bcc", "recipients", "recipient_ids"] {
        if let Some(arr) = args.get(key).and_then(Value::as_array)
            && arr.len() > 1
        {
            return true;
        }
        if let Some(s) = args.get(key).and_then(Value::as_str)
            && s.contains(',')
        {
            return true;
        }
    }
    false
}

pub fn preview_text_for_tool_call(tool: &str, args: &Value) -> String {
    for key in ["text", "body", "message", "content", "status", "title", "subject"] {
        if let Some(s) = args.get(key).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return s.chars().take(600).collect();
        }
    }
    format!("{tool}: {}", serde_json::to_string(args).unwrap_or_default())
        .chars()
        .take(600)
        .collect()
}

// ---------------------------------------------------------------------------
// Lightweight Reply-Flow Triage & Honesty Calibration Block (Phases 1 & 8)
// ---------------------------------------------------------------------------

pub const CALIBRATION_PROMPT_BLOCK: &str = "\n\nCALIBRATION & DELIVERABLE POLICY:\n\
- Give calibrated, honest answers: state explicit caveats on uncertain facts or outcomes that depend on external systems, flag items the user should verify themselves, and acknowledge clearly when corrected.\n\
- DELIVERABLES AS PAGES: Any research list, report > 15 lines, or markdown table MUST be written via `page_publish(title, markdown, summary, citations?)` instead of pasted into chat; reply in chat with <= 3 concise lines plus the page reference.\n\
- ROUTINES AS OFFERS: Never create an unprompted recurring routine behind the user's back; call `routine_offer(name, schedule, what_it_does, ...)` so the user approves it from an Offer card first.";

/// Classify whether a chat turn can answer inline without spawning a background job card.
/// Rule: anything needing tools, files, browser, long execution (>20s), or multi-step work is a job.
pub fn triage_needs_background_job(task: &str, has_attachments: bool) -> bool {
    if has_attachments {
        return true;
    }
    let clean = task.trim();
    let low = clean.to_ascii_lowercase();
    if clean.len() > 180 {
        return true;
    }
    let tool_or_work_cues = [
        "search", "find ", "look up", "browse", "open ", "click", "create ",
        "write ", "draft ", "post ", "send ", "schedule", "watch ", "check ",
        "run ", "build ", "fix ", "edit ", "file", ".rs", ".ts", ".tsx",
        ".py", "http://", "https://", "list ", "summarize ", "research",
        "pptx", "docx", "xlsx", "table", "chrome", "gmail", "x ", "twitter",
        "github", "mcp", "install", "make me a", "monitor", "every ",
    ];
    if tool_or_work_cues.iter().any(|c| low.contains(c)) {
        return true;
    }
    // Simple math, definitions, yes/no quick advice without workspace references can stay inline.
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_keeps_older_decisions_across_bots_and_ignores_completed_activity() {
        let store = BotCardsStore::open(None);
        for i in 0..590 {
            store.create(serde_json::from_value(json!({
                "id": format!("c{i}"), "bot_id": format!("bot{}", i % 2),
                "kind": "question", "prompt": "Continue?", "created_at": i + 1,
                "status": if i < 81 { "open" } else { "answered" }
            })).unwrap());
        }
        let (page, total) = store.inbox(0);
        assert_eq!((page.len(), total), (80, 81));
        assert_eq!(page[0].id, "c80");
        assert_eq!(page[1].bot_id, "bot1");
        assert_eq!(store.inbox(80).0[0].id, "c0");
        assert_eq!(store.relay_cards(), (page, total));
    }

    #[test]
    fn bulk_classes_keep_order_and_persist_schema_resets() {
        let path = std::env::temp_dir().join(format!("tm-bulk-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = ToolClassStore::for_test(path.clone());
        let tools = [("list", Some("read")), ("custom", None), ("post", Some("outbound"))];
        let classes = store.resolve_many("notes", tools, Some("v1"));
        assert_eq!(classes.iter().map(|c| c.class.as_str()).collect::<Vec<_>>(), ["read", "unknown", "outbound"]);
        assert_eq!(store.list_for_server("notes").len(), 2);
        store.resolve_many("notes", tools, Some("v2"));
        let saved = ToolClassStore::for_test(path.clone()).list_for_server("notes");
        assert_eq!(saved.len(), 2);
        assert!(saved.iter().all(|c| c.class == "unknown" && c.schema_hash.as_deref() == Some("v2")));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn custom_tool_defaults_outbound_and_schema_change_resets() {
        let dir = std::env::temp_dir().join(format!("tm-toolcls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ToolClassStore::for_test(dir.join("classes.json"));

        let def = store.resolve("mycustom", "list_items", None, Some("h1"));
        assert_eq!(def.class, "unknown");
        assert!(should_gate_as_draft(&def));

        store
            .set_class("mycustom", "list_items", "read", "user", Some("h1".into()))
            .unwrap();
        let approved = store.resolve("mycustom", "list_items", None, Some("h1"));
        assert_eq!(approved.class, "read");
        assert!(!should_gate_as_draft(&approved));

        // Schema hash mismatch resets classification to `unknown` (gated again).
        let changed = store.resolve("mycustom", "list_items", None, Some("h2"));
        assert_eq!(changed.class, "unknown");
        assert!(should_gate_as_draft(&changed));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_send_enforces_answer_block_voice_phrase_and_expiry_safety() {
        let dir = std::env::temp_dir().join(format!("tm-drafts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cards = BotCardsStore::for_test(dir.join("cards.json"));

        let created = cards.create(Card {
            id: "c1".into(),
            bot_id: "taskmaster-pa".into(),
            session_id: Some("s1".into()),
            kind: "draft".into(),
            created_at: 100,
            status: "open".into(),
            prompt: "Hello world".into(),
            options: vec!["Send".into(), "Edit".into(), "Discard".into()],
            multi: false,
            allow_custom: false,
            allow_skip: true,
            payload: json!({
                "server": "x-account",
                "tool": "post_tweet",
                "arguments": { "text": "Hello world" },
                "preview": "Hello world",
                "multi_recipient_or_money": false,
            }),
            answer: None,
            answered_by: None,
            answered_at: None,
            audit_log: Vec::new(),
        });
        assert_eq!(created.audit_log.len(), 1);

        let mut outdated = created.payload.clone();
        outdated["arguments"]["text"] = json!("A different message");
        let stale = DraftSendRequest {
            via: "tap".into(),
            reviewed_payload: Some(outdated),
            ..Default::default()
        };
        let err = cards.authorize_draft_send("taskmaster-pa", "c1", &stale, false).unwrap_err();
        assert_eq!(err.to_string(), "Review the current draft before sending.");
        assert_eq!(cards.get("c1").unwrap().status, "open");

        // Model/answer path cannot send a draft directly
        assert!(cards
            .answer("taskmaster-pa", "c1", CardAnswerRequest::default())
            .is_err());

        // Voice send rejected when voice_send_enabled=false
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c1",
                &DraftSendRequest {
                    via: "voice".into(),
                    transcript: Some("send it now".into()),
                    via_push_to_talk: true,
                    ms_since_readback: Some(2000),
                    draft_changed_since_readback: false,
                    reviewed_payload: Some(created.payload.clone()),
                },
                false,
            )
            .is_err());

        // Bare "yes" rejected even when voice_send_enabled=true
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c1",
                &DraftSendRequest {
                    via: "voice".into(),
                    transcript: Some("yes".into()),
                    via_push_to_talk: true,
                    ms_since_readback: Some(2000),
                    draft_changed_since_readback: false,
                    reviewed_payload: Some(created.payload.clone()),
                },
                true,
            )
            .is_err());

        // Explicit phrase within 15s + PTT + enabled succeeds and atomically claims `sending`
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c1",
                &DraftSendRequest {
                    via: "voice".into(),
                    transcript: Some("send it now".into()),
                    via_push_to_talk: true,
                    ms_since_readback: Some(2000),
                    draft_changed_since_readback: false,
                    reviewed_payload: Some(created.payload.clone()),
                },
                true,
            )
            .is_ok());

        // Concurrent double-send attempt fails while `sending`, and cannot be discarded after send
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c1",
                &DraftSendRequest { via: "tap".into(), ..Default::default() },
                true,
            )
            .is_err());
        assert!(cards
            .complete_draft_send(
                "taskmaster-pa",
                "c1",
                &DraftSendRequest { via: "tap".into(), ..Default::default() },
                "sent ok",
            )
            .is_ok());
        assert!(cards
            .answer(
                "taskmaster-pa",
                "c1",
                CardAnswerRequest { action: Some("discard".into()), ..Default::default() },
            )
            .is_err());

        // Bogus/empty via cannot bypass send gate on fresh draft
        let _ = cards.create(Card {
            id: "c2".into(),
            bot_id: "taskmaster-pa".into(),
            session_id: Some("s1".into()),
            kind: "draft".into(),
            created_at: 100,
            status: "open".into(),
            prompt: "Pay $10".into(),
            options: vec!["Send".into()],
            multi: false,
            allow_custom: false,
            allow_skip: true,
            payload: json!({
                "server": "bank",
                "tool": "send_money",
                "preview": "Pay $10",
                "multi_recipient_or_money": true,
            }),
            answer: None,
            answered_by: None,
            answered_at: None,
            audit_log: Vec::new(),
        });
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c2",
                &DraftSendRequest { via: "typed".into(), ..Default::default() },
                true,
            )
            .is_err());

        // Expiry NEVER triggers send
        assert_eq!(cards.expire_old_drafts(60), 1);
        assert_eq!(cards.get("c2").unwrap().status, "expired");
        assert!(cards
            .authorize_draft_send(
                "taskmaster-pa",
                "c2",
                &DraftSendRequest {
                    via: "tap".into(),
                    ..Default::default()
                },
                false,
            )
            .is_err());

        // Offer "Not now" choice marks cancelled (never answered)
        let _ = cards.create(Card {
            id: "off1".into(),
            bot_id: "taskmaster-pa".into(),
            session_id: None,
            kind: "offer".into(),
            created_at: 100,
            status: "open".into(),
            prompt: "Watch news?".into(),
            options: vec!["Set it up".into(), "Not now".into()],
            multi: false,
            allow_custom: false,
            allow_skip: true,
            payload: json!({ "name": "News", "schedule": "morning" }),
            answer: None,
            answered_by: None,
            answered_at: None,
            audit_log: Vec::new(),
        });
        let declined = cards
            .answer(
                "taskmaster-pa",
                "off1",
                CardAnswerRequest { choice: vec!["Not now".into()], ..Default::default() },
            )
            .unwrap();
        assert_eq!(declined.status, "cancelled");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn triage_keeps_quick_questions_inline_and_routes_work_to_job() {
        assert!(!triage_needs_background_job("What is 2 + 2?", false));
        assert!(!triage_needs_background_job("Should I use a VPN for this?", false));
        assert!(triage_needs_background_job("Find 30 AI accounts worth following", false));
        assert!(triage_needs_background_job("Open Chrome and check my inbox", false));
    }

    #[test]
    fn preset_read_gate_handles_outbound_verbs_and_token_boundaries() {
        let dir = std::env::temp_dir().join(format!("tm-preset-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ToolClassStore::for_test(dir.join("classes.json"));

        let timeline = store.resolve("x-reads", "timeline", Some("read"), Some("h1"));
        assert!(!should_gate_as_draft(&timeline));

        let dms_read = store.resolve("x-account", "list_dms", Some("read"), Some("h1"));
        assert!(!should_gate_as_draft(&dms_read));

        let admin_read = store.resolve("github", "get_admin_user", Some("read"), Some("h1"));
        assert!(!should_gate_as_draft(&admin_read));

        let readme_read = store.resolve("github", "readme", Some("read"), Some("h1"));
        assert!(!should_gate_as_draft(&readme_read));

        // Disguised outbound verb inside a preset-read entry must still gate.
        let spoofed_send = store.resolve("x-reads", "send_dm", Some("read"), Some("h1"));
        assert!(should_gate_as_draft(&spoofed_send));

        // Schema rug-pull mutation on previously safe preset-read resets to unknown/gated.
        let mutated = store.resolve("x-reads", "timeline", Some("read"), Some("h2"));
        assert_eq!(mutated.class, "unknown");
        assert!(should_gate_as_draft(&mutated));

        assert!(!infer_outbound_by_name("admin"));
        assert!(!infer_outbound_by_name("readme"));
        assert!(!infer_outbound_by_name("list_emails"));
        assert!(infer_outbound_by_name("send_dm"));
        assert!(infer_outbound_by_name("postTweet"));
        assert!(infer_outbound_by_name("create_issue"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inbox_for_bots_excludes_deleted_bots_and_create_task_handles_empty_title() {
        let store = BotCardsStore::open(None);
        store.create(serde_json::from_value(json!({
            "id": "alive-1", "bot_id": "bot-alive", "kind": "question", "prompt": "Proceed?", "created_at": 1, "status": "open"
        })).unwrap());
        store.create(serde_json::from_value(json!({
            "id": "gone-1", "bot_id": "bot-gone", "kind": "question", "prompt": "Orphan?", "created_at": 2, "status": "open"
        })).unwrap());
        let existing = HashSet::from(["bot-alive".to_string()]);
        let (page, total) = store.inbox_for_bots(&existing, 0);
        assert_eq!(total, 1);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, "alive-1");

        let tasks = BotTasksStore::open(None);
        let t = tasks.create_for_session("bot-alive", "s-1", "", "Queued task: Summarize quarterly report");
        assert_eq!(t.title, "Summarize quarterly report");
    }

    #[test]
    fn cards_and_pages_revisions_advance_on_mutation() {
        let cards = BotCardsStore::open(None);
        let r0 = cards.rev();
        cards.create(serde_json::from_value(json!({
            "id": "rev-1", "bot_id": "bot-a", "kind": "question", "prompt": "Go?", "created_at": 1, "status": "open"
        })).unwrap());
        assert!(cards.rev() > r0);

        let pages = BotPagesStore::open(None);
        let p0 = pages.rev();
        pages.publish("bot-a".into(), None, "Title".into(), "Body".into(), "Sum".into(), Vec::new());
        assert!(pages.rev() > p0);
    }
}
