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
use crate::secrets::redact_text;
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
    if looks_like_raw_secret(trimmed) {
        anyhow::bail!("refusing to save credentials/tokens in user memory (use Vault secrets instead)");
    }
    let scrubbed = redact_text(trimmed);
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
            .and_then(|p| std::fs::read(p).ok())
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
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&MemoryDiskFile {
            memories: items.to_vec(),
        }) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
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
            guard
                .iter()
                .position(|m| m.content.to_ascii_lowercase() == needle)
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
            item.source = source.to_string();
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
                    item.source = "supabase".to_string();
                    *local = item;
                    changed += 1;
                }
            } else {
                let norm = item.content.to_ascii_lowercase();
                if !guard.iter().any(|m| m.content.to_ascii_lowercase() == norm) {
                    item.source = "supabase".to_string();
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
        let items = self.list(None, None);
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

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// MCP extension giving agents explicit long-term personal user memory tools.
pub struct UserMemoryTools {
    store: Arc<UserMemoryStore>,
}

impl UserMemoryTools {
    pub fn new(store: Arc<UserMemoryStore>) -> Arc<Self> {
        Arc::new(Self { store })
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
        let items: Vec<UserMemory> = self.store.list(category, query).into_iter().take(limit).collect();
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
        vec![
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
        ]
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
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
