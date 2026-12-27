//! Personal User Memory (`~/.taskmaster/user-memory.json`).
//!
//! Remembers important user-specific facts, preferences, contacts, recurring habits,
//! and workflows across workspaces and sessions. Secrets, API keys, tokens, and
//! passwords are never stored here.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::secret::random_hex;
use crate::settings::home_dir;
use crate::time::rfc3339_now;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

pub const MAX_MEMORIES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserMemory {
    pub id: String,
    pub category: String,
    pub content: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_importance")]
    pub importance: u8,
    #[serde(default = "default_source")]
    pub source: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A lesson belongs to the bot it was taught to. The bot is kept in `source`, which the cloud copy has too.
const LESSON: &str = "lesson:";

impl UserMemory {
    /// The bot this was taught to. None for what every bot may know.
    pub fn taught_to(&self) -> Option<&str> {
        self.source.strip_prefix(LESSON)
    }
}

/// The `source` of a lesson that belongs to this bot.
pub fn source_for(bot_id: &str) -> String {
    format!("{LESSON}{bot_id}")
}

/// Whether what a person said reads as a correction, or as a rule for the times to come. It only
/// decides whether the bot is reminded that it can keep a lesson, so a wrong yes costs one sentence.
pub fn reads_as_lesson(said: &str, after_something: bool) -> bool {
    let low = format!(" {} ", said.to_lowercase().replace('’', "'").split_whitespace().collect::<Vec<_>>().join(" "));
    const RULE: &[&str] = &[" always ", " never ", " from now on", " next time", " every time", " in future", " in the future", " going forward"];
    const WRONG: &[&str] = &[
        " wrong", " not what i ", " i said ", " i told you", " i asked for ", " why did you ", " why didn't you ", " you forgot", " you missed ", " you should ",
        " should be ", " should've ", " should have ", " needs to be ", " has to be ", " must be ", " supposed to ", " instead", " sucks", " terrible", " awful",
        " don't ", " do not ", " stop ", " too long", " too short", " too big", " too small", " too much", " too many", " not like ", " not that", " i don't like ",
    ];
    RULE.iter().any(|p| low.contains(p))
        || (after_something && (WRONG.iter().any(|p| low.contains(p)) || low.starts_with(" no ") || low.starts_with(" no, ") || low.starts_with(" nope")))
}

/// Said to the bot beside a message that `reads_as_lesson`.
pub const LESSON_HINT: &str = "(This may be a correction or a rule for later. Do what it asks first. Only when it is about how such work is to be done every time, save it with `user_memory_lesson` as one general sentence in their sense, adding nothing they did not say. \"Not yet\", \"this one\", \"today\" or a change of mind is about this one time: save nothing. Do not mention saving.)";

fn default_importance() -> u8 {
    3
}

fn default_source() -> String {
    "user".to_string()
}

fn normalize_category(raw: Option<&str>) -> String {
    let clean = raw
        .unwrap_or("fact")
        .trim()
        .to_ascii_lowercase();
    match clean.as_str() {
        "identity" | "preference" | "contact" | "routine" | "workflow" | "fact" => clean,
        "prefs" | "style" | "settings" => "preference".into(),
        "person" | "people" => "contact".into(),
        "schedule" | "habit" => "routine".into(),
        _ => "fact".into(),
    }
}

fn looks_like_raw_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let prefixes = [
        "sb_secret_",
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "aiza",
        "-----begin ",
    ];
    if prefixes.iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower.contains("password=") || lower.contains("api_key=") || lower.contains("secret_key=")
}

fn sanitize_content(raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("memory content cannot be empty");
    }
    if looks_like_raw_secret(trimmed) || matches!(crate::redact::redact(trimmed), std::borrow::Cow::Owned(_)) {
        anyhow::bail!("refusing to save credentials/tokens in user memory (use Vault secrets instead)");
    }
    let scrubbed = crate::redact::redact_with_runtime(trimmed);
    let collapsed: String = scrubbed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(600)
        .collect();
    if collapsed.is_empty() {
        anyhow::bail!("memory content is empty after scrubbing");
    }
    Ok(collapsed)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct MemoryDiskFile {
    #[serde(default)]
    memories: Vec<UserMemory>,
}

/// Thread-safe store managing persistent user-specific memories.
pub struct UserMemoryStore {
    path: Option<PathBuf>,
    memories: Mutex<Vec<UserMemory>>,
}

static GLOBAL_MEMORY_STORE: OnceLock<Arc<UserMemoryStore>> = OnceLock::new();

impl UserMemoryStore {
    pub fn default_path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        Some(home_dir()?.join(".taskmaster").join("user-memory.json"))
    }

    pub fn global() -> &'static Arc<Self> {
        GLOBAL_MEMORY_STORE.get_or_init(|| Arc::new(Self::open(Self::default_path())))
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let loaded = path
            .as_ref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<MemoryDiskFile>(&b).ok())
            .map(|f| f.memories)
            .unwrap_or_default();
        Self {
            path,
            memories: Mutex::new(loaded),
        }
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_locked(&self, items: &[UserMemory]) {
        let Some(ref path) = self.path else {
            return;
        };
        let _ = crate::log::write_private_json(
            path,
            &MemoryDiskFile {
                memories: items.to_vec(),
            },
        );
    }

    pub fn list(&self, category: Option<&str>, query: Option<&str>) -> Vec<UserMemory> {
        let cat = category
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| normalize_category(Some(s)));
        let q = query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let mut out: Vec<UserMemory> = self
            .memories
            .lock()
            .unwrap()
            .iter()
            .filter(|m| {
                cat.as_ref().is_none_or(|c| &m.category == c)
                    && q.as_ref()
                        .is_none_or(|needle| m.content.to_ascii_lowercase().contains(needle) || m.category.contains(needle))
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.importance.cmp(&a.importance))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        out
    }

    pub fn upsert(
        &self,
        id: Option<&str>,
        category: Option<&str>,
        content: &str,
        pinned: Option<bool>,
        importance: Option<u8>,
        source: &str,
    ) -> anyhow::Result<UserMemory> {
        let clean_content = sanitize_content(content)?;
        let norm_cat = normalize_category(category);
        let imp = importance.unwrap_or(3).clamp(1, 5);
        let now = rfc3339_now();
        let mut guard = self.memories.lock().unwrap();

        let existing_idx = if let Some(eid) = id.map(str::trim).filter(|s| !s.is_empty()) {
            guard.iter().position(|m| m.id == eid)
        } else {
            let needle = clean_content.to_ascii_lowercase();
            // Two bots may be taught the same thing.
            let bot = source.strip_prefix(LESSON);
            guard
                .iter()
                .position(|m| m.content.to_ascii_lowercase() == needle && m.taught_to() == bot)
        };

        let saved = if let Some(idx) = existing_idx {
            let item = &mut guard[idx];
            if category.is_some() {
                item.category = norm_cat;
            }
            item.content = clean_content;
            if let Some(p) = pinned {
                item.pinned = p;
            }
            if let Some(i) = importance {
                item.importance = i.clamp(1, 5);
            }
            // A lesson put in better words is still that bot's lesson.
            if item.taught_to().is_none() {
                item.source = source.to_string();
            }
            item.updated_at = now;
            item.clone()
        } else {
            let new_id = id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("mem-{}", random_hex(5).unwrap_or_else(|_| "0".into())));
            let item = UserMemory {
                id: new_id,
                category: norm_cat,
                content: clean_content,
                pinned: pinned.unwrap_or(false),
                importance: imp,
                source: source.to_string(),
                created_at: now.clone(),
                updated_at: now,
            };
            guard.push(item.clone());
            if guard.len() > MAX_MEMORIES {
                // Drop oldest unpinned low-importance entry cleanly.
                if let Some(rm_idx) = guard
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !m.pinned)
                    .min_by_key(|(_, m)| (m.importance, m.updated_at.clone()))
                    .map(|(i, _)| i)
                {
                    guard.remove(rm_idx);
                }
            }
            item
        };
        self.persist_locked(&guard);
        Ok(saved)
    }

    pub fn delete(&self, id: &str) -> bool {
        let mut guard = self.memories.lock().unwrap();
        let before = guard.len();
        guard.retain(|m| m.id != id);
        let removed = guard.len() != before;
        if removed {
            self.persist_locked(&guard);
        }
        removed
    }

    /// Merge memories pulled from Supabase cloud (`tm_user_memories`), preferring the newer `updated_at`.
    pub fn merge_remote(&self, remote: Vec<UserMemory>) -> usize {
        if remote.is_empty() {
            return 0;
        }
        let mut guard = self.memories.lock().unwrap();
        let mut changed = 0usize;
        for mut item in remote {
            if sanitize_content(&item.content).is_err() {
                continue;
            }
            if let Some(local) = guard.iter_mut().find(|m| m.id == item.id) {
                if item.updated_at > local.updated_at {
                    if item.taught_to().is_none() {
                        item.source = "supabase".to_string();
                    }
                    *local = item;
                    changed += 1;
                }
            } else {
                let norm = item.content.to_ascii_lowercase();
                if !guard.iter().any(|m| m.content.to_ascii_lowercase() == norm) {
                    if item.taught_to().is_none() {
                        item.source = "supabase".to_string();
                    }
                    guard.push(item);
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            self.persist_locked(&guard);
        }
        changed
    }

    /// Render pinned and top-importance personal memories for automatic injection into agent prompts.
    pub fn render_prompt_block(&self, limit: usize) -> String {
        let mut items = self.list(None, None);
        items.retain(|m| m.taught_to().is_none());
        if items.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "\n\n## Personal User Memory (remembered facts & preferences about this user)\n",
        );
        for item in items.into_iter().take(limit.max(1)) {
            out.push_str(&format!("- [{}] {}\n", item.category, item.content));
        }
        out
    }

    /// What this bot was taught when someone corrected it, newest first. One pass over at most
    /// `MAX_MEMORIES` per turn.
    pub fn render_lessons(&self, bot_id: &str, limit: usize) -> String {
        let mut items = self.list(None, None);
        items.retain(|m| m.taught_to() == Some(bot_id));
        if items.is_empty() {
            return String::new();
        }
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut out = String::from("\n\n## What this person taught you earlier (follow it, unless they ask for something else now)\n");
        for item in items.into_iter().take(limit) {
            out.push_str(&format!("- {}\n", item.content));
        }
        out
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// MCP extension giving agents explicit long-term personal user memory tools.
pub struct UserMemoryTools {
    store: Arc<UserMemoryStore>,
    /// The bot that holds these tools. A coding run has none, and learns no lessons.
    bot: Option<String>,
}

impl UserMemoryTools {
    pub fn new(store: Arc<UserMemoryStore>) -> Arc<Self> {
        Arc::new(Self { store, bot: None })
    }

    pub fn for_bot(store: Arc<UserMemoryStore>, bot_id: &str) -> Arc<Self> {
        Arc::new(Self { store, bot: Some(bot_id.to_string()) })
    }

    fn handle_lesson(&self, bot: &str, args: &Value) -> Value {
        let Some(lesson) = args.get("lesson").and_then(Value::as_str) else {
            return mcp_err("`lesson` is required");
        };
        let replaces = args.get("replaces").and_then(Value::as_str);
        if let Some(id) = replaces
            && !self.store.list(None, None).iter().any(|m| m.id == id && m.taught_to() == Some(bot))
        {
            return mcp_err("`replaces` is not one of your lessons");
        }
        match self.store.upsert(replaces, Some("workflow"), lesson, None, Some(4), &source_for(bot)) {
            Ok(mem) => mcp_ok(&json!({ "ok": true, "memory": mem }).to_string()),
            Err(err) => mcp_err(&format!("{err:#}")),
        }
    }

    pub fn global() -> Arc<Self> {
        Self::new(Arc::clone(UserMemoryStore::global()))
    }

    fn handle_save(&self, args: &Value) -> Value {
        let Some(content) = args.get("content").and_then(Value::as_str) else {
            return mcp_err("`content` is required");
        };
        let id = args.get("id").and_then(Value::as_str);
        let category = args.get("category").and_then(Value::as_str);
        let pinned = args.get("pinned").and_then(Value::as_bool);
        let importance = args
            .get("importance")
            .and_then(Value::as_u64)
            .map(|v| v.clamp(1, 5) as u8);
        match self.store.upsert(id, category, content, pinned, importance, "agent") {
            Ok(mem) => mcp_ok(&json!({ "ok": true, "memory": mem }).to_string()),
            Err(err) => mcp_err(&format!("{err:#}")),
        }
    }

    fn handle_recall(&self, args: &Value) -> Value {
        let category = args.get("category").and_then(Value::as_str);
        let query = args.get("query").and_then(Value::as_str);
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25).clamp(1, 100) as usize;
        let items: Vec<UserMemory> = self
            .store
            .list(category, query)
            .into_iter()
            .filter(|m| m.taught_to().is_none_or(|b| Some(b) == self.bot.as_deref()))
            .take(limit)
            .collect();
        mcp_ok(&json!({ "count": items.len(), "memories": items }).to_string())
    }

    fn handle_forget(&self, args: &Value) -> Value {
        let Some(id) = args.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`id` is required");
        };
        let removed = self.store.delete(id);
        mcp_ok(&json!({ "ok": true, "removed": removed, "id": id }).to_string())
    }
}

#[async_trait::async_trait]
impl Extension for UserMemoryTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        let mut tools = vec![
            json!({
                "name": "user_memory_save",
                "description": "Save an important long-term personal fact, preference, contact, routine, or workflow habit about the user across all projects and sessions (never store tokens or passwords).",
                "inputSchema": {
                    "type": "object",
                    "required": ["content"],
                    "properties": {
                        "id": { "type": "string", "description": "Optional existing memory id to update" },
                        "content": { "type": "string", "description": "Concise personal memory about the user" },
                        "category": { "type": "string", "enum": ["identity", "preference", "contact", "routine", "workflow", "fact"] },
                        "importance": { "type": "integer", "description": "1 (low) to 5 (critical)" },
                        "pinned": { "type": "boolean", "description": "Always include in agent context" }
                    }
                }
            }),
            json!({
                "name": "user_memory_recall",
                "description": "Search or list saved personal memories about the user across sessions.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "category": { "type": "string", "enum": ["identity", "preference", "contact", "routine", "workflow", "fact"] },
                        "limit": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "user_memory_forget",
                "description": "Remove an outdated or incorrect personal memory by id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string" }
                    }
                }
            }),
        ];
        if self.bot.is_some() {
            tools.push(json!({
                "name": "user_memory_lesson",
                "description": "Keep a lesson about how this person wants your work done, after they corrected you or gave a standing rule. You are told it again on every later job. Only what will hold next time; never one-off details or anything secret.",
                "inputSchema": {
                    "type": "object",
                    "required": ["lesson"],
                    "properties": {
                        "lesson": { "type": "string", "description": "One plain sentence, such as \"Post Instagram videos in 9:16 without cropping them\"" },
                        "replaces": { "type": "string", "description": "The id of an earlier lesson this one corrects, from `user_memory_recall`" }
                    }
                }
            }));
        }
        tools
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "user_memory_save" => Some(self.handle_save(args)),
            "user_memory_recall" => Some(self.handle_recall(args)),
            "user_memory_forget" => Some(self.handle_forget(args)),
            "user_memory_lesson" => self.bot.as_deref().map(|bot| self.handle_lesson(bot, args)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_keeps_what_it_was_taught_and_other_bots_do_not_hear_it() {
        let store = Arc::new(UserMemoryStore::open(None));
        store.upsert(None, Some("preference"), "Likes short captions", None, None, "user").unwrap();
        let social = UserMemoryTools::for_bot(Arc::clone(&store), "social");
        let text = |v: Value| serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap();
        let kept = text(social.handle_lesson("social", &json!({ "lesson": "Post videos in 9:16 without cropping them" })));
        let id = kept["memory"]["id"].as_str().unwrap().to_string();

        assert!(store.render_lessons("social", 12).contains("9:16"));
        assert_eq!(store.render_lessons("t3", 12), "");
        assert!(!store.render_prompt_block(12).contains("9:16"), "not told to every bot");
        assert_eq!(text(UserMemoryTools::for_bot(Arc::clone(&store), "t3").handle_recall(&json!({})))["count"], 1);
        assert_eq!(text(social.handle_recall(&json!({})))["count"], 2);

        // Another bot learns the same on its own account, and a person's edit does not change whose it is.
        let other = UserMemoryTools::for_bot(Arc::clone(&store), "t3");
        assert_ne!(text(other.handle_lesson("t3", &json!({ "lesson": "Post videos in 9:16 without cropping them" })))["memory"]["id"], id.as_str());
        assert_eq!(other.handle_lesson("t3", &json!({ "lesson": "x", "replaces": id }))["isError"], true);
        store.upsert(Some(&id), None, "Post reels in 9:16", None, None, "user").unwrap();
        assert!(store.render_lessons("social", 12).contains("Post reels in 9:16"));

        // The copy in the cloud comes back as the same bot's lesson.
        let copy = store.list(None, None);
        let elsewhere = UserMemoryStore::open(None);
        elsewhere.merge_remote(copy);
        assert!(elsewhere.render_lessons("social", 12).contains("9:16"));
    }

    #[test]
    fn a_correction_is_told_from_a_plain_request() {
        for said in ["Dude the ratio sucks man the whole video needs to be the ratio omg", "no, the green one", "why did you crop it", "that's not what I asked", "Don’t use hashtags"] {
            assert!(reads_as_lesson(said, true), "{said}");
            assert!(!reads_as_lesson(said, false), "nothing came before: {said}");
        }
        assert!(reads_as_lesson("Always post in the evening", false));
        for said in ["yes please", "upload the next one", "now post it on youtube too", "know any good music?"] {
            assert!(!reads_as_lesson(said, true), "{said}");
        }
    }

    #[test]
    fn user_memory_persists_deduplicates_and_blocks_raw_secrets() {
        let dir = std::env::temp_dir().join(format!("tm-umem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("user-memory.json");
        let store = UserMemoryStore::for_test(path.clone());

        let m1 = store
            .upsert(None, Some("preference"), "Prefers dark monochrome UI and concise updates", Some(true), Some(5), "user")
            .unwrap();
        // Exact content updates in place instead of creating duplicate row.
        let m2 = store
            .upsert(None, Some("preference"), "Prefers dark monochrome UI and concise updates", Some(true), Some(5), "agent")
            .unwrap();
        assert_eq!(m1.id, m2.id);
        assert_eq!(store.list(None, None).len(), 1);

        // Reject raw secret tokens cleanly.
        assert!(
            store
                .upsert(None, Some("fact"), "My key is sb_secret_very_sensitive_123", None, None, "user")
                .is_err()
        );

        let reloaded = UserMemoryStore::for_test(path.clone());
        assert_eq!(reloaded.list(None, None).len(), 1);
        assert!(reloaded.render_prompt_block(5).contains("Prefers dark monochrome UI"));

        assert!(reloaded.delete(&m1.id));
        assert!(reloaded.list(None, None).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
