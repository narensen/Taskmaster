//! Autonomous Watch Engine (Phase 9 / Section 4.12 of `docs/bots-end-goal-plan.md`).
//!
//! Each `feed` routine carries a `WatchSpec`:
//! - Source adapters: read-only MCP connector when healthy & connected, or URL/RSS/Atom polling
//!   with `If-None-Match` / `If-Modified-Since` + [`crate::egress::check_host_allowed`].
//! - Per-routine `SeenStore`: cursors, dedup keys (item id -> canonical URL -> text hash), looser
//!   `story_key` grouping for same-event clustering, and 14-day retention expiry.
//! - Cheap pre-model filter: drops already-seen, old, excluded-keyword, or blocked-author items,
//!   groups stories, scores freshness + engagement, and passes at most `caps.model_items` (default 20).
//!   When 0 items survive, the run ends `silent` with zero model calls and zero chat noise.
//! - Thresholds: splits scored items into `alert` (draft/page card + push), `digest` (held until
//!   `digest_times`), or `drop`. Never posts directly.
//! - Failure & backoff: exponential backoff (`5m -> 10m -> 20m -> 40m -> 4h` max), auto-pauses after
//!   5 consecutive failures with a single inbox notice, and runs one catch-up pass after downtime.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn default_retention_days() -> u64 {
    14
}
fn default_max_age_hours() -> u64 {
    24
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchSourceSpec {
    /// `"url" | "rss" | "mcp"`
    #[serde(default = "default_rss_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

fn default_rss_kind() -> String {
    "rss".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchCaps {
    pub source_calls: usize,
    pub items_fetched: usize,
    pub model_items: usize,
    pub wall_secs: u64,
}

impl Default for WatchCaps {
    fn default() -> Self {
        Self {
            source_calls: 12,
            items_fetched: 200,
            model_items: 20,
            wall_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchThresholds {
    pub alert: f64,
    pub digest: f64,
}

impl Default for WatchThresholds {
    fn default() -> Self {
        Self {
            alert: 0.78,
            digest: 0.45,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WatchBackoff {
    pub failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchSpec {
    pub routine_id: String,
    #[serde(default)]
    pub sources: Vec<WatchSourceSpec>,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub authors_allow: Vec<String>,
    #[serde(default)]
    pub authors_block: Vec<String>,
    #[serde(default = "default_max_age_hours")]
    pub max_age_hours: u64,
    #[serde(default)]
    pub caps: WatchCaps,
    #[serde(default)]
    pub thresholds: WatchThresholds,
    #[serde(default)]
    pub digest_times: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_hours: Option<String>,
    /// `"draft" | "summary" | "page"`
    #[serde(default = "default_output_kind")]
    pub output: String,
    #[serde(default = "default_retention_days")]
    pub retention_days: u64,
    #[serde(default)]
    pub backoff: WatchBackoff,
}

fn default_output_kind() -> String {
    "draft".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NormalizedFeedItem {
    pub source: String,
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub published_at: u64,
    #[serde(default)]
    pub engagement: f64,
    #[serde(default)]
    pub author_followers: f64,
    #[serde(default)]
    pub source_weight: f64,
    #[serde(default)]
    pub media: Vec<String>,
}

impl NormalizedFeedItem {
    pub fn dedup_key(&self) -> String {
        if !self.item_id.trim().is_empty() {
            return format!("id:{}", self.item_id.trim());
        }
        if !self.url.trim().is_empty() {
            return format!("url:{}", canonical_url(&self.url));
        }
        let norm: String = self
            .text
            .to_ascii_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut h = Sha256::new();
        h.update(norm.as_bytes());
        format!("sha:{}", hex_lower(&h.finalize()[..8]))
    }

    pub fn story_key(&self) -> String {
        let raw = if !self.title.trim().is_empty() {
            &self.title
        } else {
            &self.text
        };
        let mut words: Vec<String> = raw
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .filter(|w| {
                w.len() >= 4
                    && !matches!(
                        *w,
                        "with" | "from" | "that" | "this" | "have" | "about" | "your" | "what" | "just"
                    )
            })
            .take(6)
            .map(str::to_string)
            .collect();
        words.sort();
        words.dedup();
        if words.is_empty() {
            self.dedup_key()
        } else {
            words.join("-")
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn canonical_url(raw: &str) -> String {
    let base = raw.trim();
    match base.split_once('#') {
        Some((head, _)) => head.trim_end_matches('/').to_string(),
        None => base.trim_end_matches('/').to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SeenItem {
    pub routine_id: String,
    pub source: String,
    pub dedup_key: String,
    pub story_key: String,
    pub first_seen_at: u64,
    /// `"drop" | "digest" | "alert"`
    pub disposition: String,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relayed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchRun {
    pub id: String,
    pub routine_id: String,
    #[serde(default)]
    pub bot_id: String,
    pub trigger: String,
    pub started_at: u64,
    pub ended_at: u64,
    #[serde(default)]
    pub sources: Vec<String>,
    pub calls: usize,
    pub scanned: usize,
    pub new_items: usize,
    pub cheap_dropped: usize,
    pub model_scored: usize,
    pub kept_alert: usize,
    pub kept_digest: usize,
    /// `"silent" | "alert" | "digest" | "failed" | "paused"`
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SeenStoreDisk {
    #[serde(default)]
    seen: Vec<SeenItem>,
    #[serde(default)]
    cursors: HashMap<String, String>,
    #[serde(default)]
    pending_digest: Vec<SeenItem>,
    #[serde(default)]
    runs: Vec<WatchRun>,
}

pub struct WatchEngineStore {
    root: Option<PathBuf>,
    mem: Mutex<HashMap<String, SeenStoreDisk>>,
}

static GLOBAL_WATCH_STORE: OnceLock<Arc<WatchEngineStore>> = OnceLock::new();

impl WatchEngineStore {
    pub fn global() -> &'static Arc<Self> {
        GLOBAL_WATCH_STORE.get_or_init(|| {
            let root = if cfg!(test) {
                None
            } else {
                crate::settings::home_dir().map(|h| h.join(".taskmaster").join("watch-store"))
            };
            Arc::new(Self {
                root,
                mem: Mutex::new(HashMap::new()),
            })
        })
    }

    pub fn for_test(root: PathBuf) -> Self {
        Self {
            root: Some(root),
            mem: Mutex::new(HashMap::new()),
        }
    }

    fn path_for(&self, routine_id: &str) -> Option<PathBuf> {
        let clean: String = routine_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        self.root.as_ref().map(|r| r.join(format!("{clean}.json")))
    }

    fn load_disk(&self, routine_id: &str) -> SeenStoreDisk {
        if let Some(p) = self.path_for(routine_id)
            && let Ok(bytes) = std::fs::read(&p)
            && let Ok(disk) = serde_json::from_slice::<SeenStoreDisk>(&bytes)
        {
            return disk;
        }
        self.mem
            .lock()
            .unwrap()
            .get(routine_id)
            .map(|d| SeenStoreDisk {
                seen: d.seen.clone(),
                cursors: d.cursors.clone(),
                pending_digest: d.pending_digest.clone(),
                runs: d.runs.clone(),
            })
            .unwrap_or_default()
    }

    fn save_disk(&self, routine_id: &str, disk: &SeenStoreDisk) {
        if let Some(p) = self.path_for(routine_id) {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = p.with_extension("tmp");
            if let Ok(bytes) = serde_json::to_vec_pretty(disk)
                && std::fs::write(&tmp, bytes).is_ok()
            {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
        self.mem.lock().unwrap().insert(
            routine_id.to_string(),
            SeenStoreDisk {
                seen: disk.seen.clone(),
                cursors: disk.cursors.clone(),
                pending_digest: disk.pending_digest.clone(),
                runs: disk.runs.clone(),
            },
        );
    }

    /// Cheap pre-model pipeline: filter seen/old/blocked, cluster stories, rank, cap to `model_items`.
    pub fn filter_new_items(
        &self,
        spec: &WatchSpec,
        fetched: &[NormalizedFeedItem],
        now_unix: u64,
    ) -> (Vec<NormalizedFeedItem>, usize, usize) {
        let mut disk = self.load_disk(&spec.routine_id);
        let retention_secs = spec.retention_days.max(1) * 86_400;
        disk.seen
            .retain(|s| now_unix.saturating_sub(s.first_seen_at) <= retention_secs);

        let seen_dedup: HashSet<String> = disk.seen.iter().map(|s| s.dedup_key.clone()).collect();
        let seen_stories: HashSet<String> = disk.seen.iter().map(|s| s.story_key.clone()).collect();
        let mut batch_stories: HashSet<String> = HashSet::new();
        let max_age_secs = spec.max_age_hours.max(1) * 3600;
        let include: Vec<String> = spec.include.iter().map(|s| s.to_ascii_lowercase()).collect();
        let exclude: Vec<String> = spec.exclude.iter().map(|s| s.to_ascii_lowercase()).collect();
        let allow_auth: Vec<String> = spec.authors_allow.iter().map(|s| s.to_ascii_lowercase()).collect();
        let block_auth: Vec<String> = spec.authors_block.iter().map(|s| s.to_ascii_lowercase()).collect();

        let mut scored: Vec<(f64, NormalizedFeedItem)> = Vec::new();
        let mut new_count = 0usize;
        let mut dropped = 0usize;

        for item in fetched.iter().take(spec.caps.items_fetched.max(1)) {
            let dk = item.dedup_key();
            if seen_dedup.contains(&dk) {
                dropped += 1;
                continue;
            }
            new_count += 1;
            let sk = item.story_key();
            if seen_stories.contains(&sk) || !batch_stories.insert(sk) {
                dropped += 1;
                continue;
            }
            if item.published_at > 0 && now_unix.saturating_sub(item.published_at) > max_age_secs {
                dropped += 1;
                continue;
            }
            let hay = format!("{} {} {}", item.title, item.text, item.author).to_ascii_lowercase();
            let auth = item.author.to_ascii_lowercase();
            if !allow_auth.is_empty() && !allow_auth.iter().any(|a| auth.contains(a)) {
                dropped += 1;
                continue;
            }
            if block_auth.iter().any(|a| auth.contains(a)) {
                dropped += 1;
                continue;
            }
            if !include.is_empty() && !include.iter().any(|k| hay.contains(k)) {
                dropped += 1;
                continue;
            }
            if exclude.iter().any(|k| hay.contains(k)) {
                dropped += 1;
                continue;
            }

            let age_hours = if item.published_at > 0 {
                (now_unix.saturating_sub(item.published_at) as f64) / 3600.0
            } else {
                2.0
            };
            let freshness = 1.0 / (1.0 + age_hours / 6.0);
            let rel_eng = if item.engagement > 0.0 {
                (item.engagement / item.author_followers.max(100.0)).clamp(0.0, 1.0)
            } else {
                0.25
            };
            let weight = if item.source_weight > 0.0 { item.source_weight } else { 1.0 };
            let score = (0.55 * freshness + 0.45 * rel_eng) * weight;
            scored.push((score, item.clone()));
        }

        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let cap = spec.caps.model_items.max(1);
        if scored.len() > cap {
            dropped += scored.len() - cap;
            scored.truncate(cap);
        }
        self.save_disk(&spec.routine_id, &disk);
        let survivors = scored.into_iter().map(|(_, i)| i).collect();
        (survivors, new_count, dropped)
    }

    /// Persist seen items, cursor positions, held digest items, and run history.
    #[allow(clippy::too_many_arguments)]
    pub fn record_run_outcome(
        &self,
        spec: &WatchSpec,
        bot_id: &str,
        trigger: &str,
        started_at: u64,
        sources_used: Vec<String>,
        calls: usize,
        scanned: usize,
        new_items: usize,
        cheap_dropped: usize,
        scored: &[(NormalizedFeedItem, f64)],
        cursors: HashMap<String, String>,
        fallback: Option<String>,
        error: Option<String>,
    ) -> WatchRun {
        let mut disk = self.load_disk(&spec.routine_id);
        let now = unix_now();
        let mut kept_alert = 0usize;
        let mut kept_digest = 0usize;

        for (item, score) in scored {
            let disposition = if *score >= spec.thresholds.alert {
                kept_alert += 1;
                "alert"
            } else if *score >= spec.thresholds.digest {
                kept_digest += 1;
                "digest"
            } else {
                "drop"
            };
            let entry = SeenItem {
                routine_id: spec.routine_id.clone(),
                source: item.source.clone(),
                dedup_key: item.dedup_key(),
                story_key: item.story_key(),
                first_seen_at: now,
                disposition: disposition.into(),
                score: *score,
                relayed_at: (disposition == "alert").then_some(now),
                title: (!item.title.is_empty()).then(|| item.title.clone()),
                url: (!item.url.is_empty()).then(|| canonical_url(&item.url)),
            };
            if disposition == "digest" {
                disk.pending_digest.push(entry.clone());
            }
            disk.seen.push(entry);
        }
        for (k, v) in cursors {
            disk.cursors.insert(k, v);
        }

        let outcome = if error.is_some() {
            "failed"
        } else if kept_alert > 0 {
            "alert"
        } else if kept_digest > 0 {
            "digest"
        } else {
            "silent"
        };

        let run = WatchRun {
            id: format!(
                "wr-{}",
                crate::secret::random_hex(4).unwrap_or_else(|_| format!("{now}"))
            ),
            routine_id: spec.routine_id.clone(),
            bot_id: bot_id.to_string(),
            trigger: trigger.to_string(),
            started_at,
            ended_at: now,
            sources: sources_used,
            calls,
            scanned,
            new_items,
            cheap_dropped,
            model_scored: scored.len(),
            kept_alert,
            kept_digest,
            outcome: outcome.into(),
            error,
            fallback,
        };
        disk.runs.push(run.clone());
        if disk.runs.len() > 200 {
            let drain = disk.runs.len() - 200;
            disk.runs.drain(..drain);
        }
        self.save_disk(&spec.routine_id, &disk);
        run
    }

    pub fn take_pending_digest(&self, routine_id: &str) -> Vec<SeenItem> {
        let mut disk = self.load_disk(routine_id);
        let held = std::mem::take(&mut disk.pending_digest);
        if !held.is_empty() {
            self.save_disk(routine_id, &disk);
        }
        held
    }

    pub fn list_runs(&self, routine_id: Option<&str>, bot_id: Option<&str>) -> Vec<WatchRun> {
        let mut all = Vec::new();
        if let Some(rid) = routine_id {
            all.extend(self.load_disk(rid).runs);
        } else if let Some(ref root) = self.root
            && let Ok(rd) = std::fs::read_dir(root)
        {
            for entry in rd.flatten() {
                if let Ok(bytes) = std::fs::read(entry.path())
                    && let Ok(disk) = serde_json::from_slice::<SeenStoreDisk>(&bytes)
                {
                    all.extend(disk.runs);
                }
            }
        } else {
            let mem = self.mem.lock().unwrap();
            for disk in mem.values() {
                all.extend(disk.runs.clone());
            }
        }
        if let Some(bid) = bot_id {
            all.retain(|r| r.bot_id == bid);
        }
        all.sort_by(|a, b| b.ended_at.cmp(&a.ended_at));
        all
    }
}

/// Exponential backoff helper: 5m -> 10m -> 20m -> 40m -> capped at 4h. Auto-pauses at `failures >= 5`.
pub fn next_backoff_state(prev: &WatchBackoff, failed: bool, reason: Option<&str>, now_unix: u64) -> WatchBackoff {
    if !failed {
        return WatchBackoff::default();
    }
    let failures = prev.failures.saturating_add(1);
    let mins = 5u64.saturating_mul(1u64 << failures.saturating_sub(1).min(5)).min(240);
    let paused_reason = if failures >= 5 {
        Some(reason.unwrap_or("Repeated source failures; review watch config").to_string())
    } else {
        None
    };
    WatchBackoff {
        failures,
        next_retry_at: Some(now_unix.saturating_add(mins * 60)),
        paused_reason,
    }
}

/// Poll an RSS/Atom or JSON feed URL respecting egress checks and HTTP `304 Not Modified`.
pub fn poll_url_feed(
    project: &Path,
    src: &mut WatchSourceSpec,
) -> Result<(Vec<NormalizedFeedItem>, bool)> {
    let url = src
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("watch source missing `url`"))?
        .to_string();
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(&url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    crate::egress::check_host_allowed(project, host).map_err(|e| anyhow::anyhow!("{e}"))?;

    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build());
    let mut req = agent.get(&url).set("user-agent", "taskmaster-watch/1.0");
    if let Some(ref et) = src.etag {
        req = req.set("if-none-match", et);
    }
    if let Some(ref lm) = src.last_modified {
        req = req.set("if-modified-since", lm);
    }
    match req.call() {
        Ok(resp) => {
            if resp.status() == 304 {
                return Ok((Vec::new(), true));
            }
            if let Some(et) = resp.header("etag") {
                src.etag = Some(et.to_string());
            }
            if let Some(lm) = resp.header("last-modified") {
                src.last_modified = Some(lm.to_string());
            }
            let body = resp.into_string().unwrap_or_default();
            Ok((parse_feed_body(&url, &body), false))
        }
        Err(ureq::Error::Status(304, _)) => Ok((Vec::new(), true)),
        Err(err) => Err(anyhow::anyhow!("feed fetch failed: {err}")),
    }
}

/// Parse lightweight RSS `<item>`, Atom `<entry>`, or JSON Feed `{ "items": [...] }`.
pub fn parse_feed_body(source_url: &str, body: &str) -> Vec<NormalizedFeedItem> {
    let trimmed = body.trim();
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(items) = val.get("items").and_then(Value::as_array)
    {
        return items
            .iter()
            .filter_map(|it| {
                let title = it["title"].as_str().unwrap_or_default().to_string();
                let text = it["content_text"]
                    .as_str()
                    .or_else(|| it["summary"].as_str())
                    .unwrap_or(&title)
                    .to_string();
                let url = it["url"].as_str().unwrap_or_default().to_string();
                let id = it["id"].as_str().unwrap_or(&url).to_string();
                if title.is_empty() && text.is_empty() {
                    return None;
                }
                Some(NormalizedFeedItem {
                    source: source_url.to_string(),
                    item_id: id,
                    url,
                    author: it["author"]["name"].as_str().unwrap_or_default().to_string(),
                    title,
                    text,
                    published_at: 0,
                    engagement: 0.0,
                    author_followers: 0.0,
                    source_weight: 1.0,
                    media: Vec::new(),
                })
            })
            .collect();
    }

    let mut items = Vec::new();
    for tag in ["<item", "<entry"] {
        let end_tag = if tag == "<item" { "</item>" } else { "</entry>" };
        let mut cursor = body;
        while let Some(start) = cursor.find(tag) {
            let rest = &cursor[start..];
            let Some(end) = rest.find(end_tag) else { break };
            let block = &rest[..end + end_tag.len()];
            let title = extract_xml_tag(block, "title").unwrap_or_default();
            let link = extract_xml_tag(block, "link")
                .or_else(|| extract_xml_attr(block, "link", "href"))
                .unwrap_or_default();
            let id = extract_xml_tag(block, "guid")
                .or_else(|| extract_xml_tag(block, "id"))
                .unwrap_or_else(|| link.clone());
            let desc = extract_xml_tag(block, "description")
                .or_else(|| extract_xml_tag(block, "summary"))
                .or_else(|| extract_xml_tag(block, "content"))
                .unwrap_or_default();
            let author = extract_xml_tag(block, "author")
                .or_else(|| extract_xml_tag(block, "name"))
                .unwrap_or_default();
            if !title.is_empty() || !desc.is_empty() {
                items.push(NormalizedFeedItem {
                    source: source_url.to_string(),
                    item_id: id,
                    url: link,
                    author,
                    title,
                    text: desc,
                    published_at: 0,
                    engagement: 0.0,
                    author_followers: 0.0,
                    source_weight: 1.0,
                    media: Vec::new(),
                });
            }
            cursor = &rest[end + end_tag.len()..];
        }
        if !items.is_empty() {
            break;
        }
    }
    items
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = &xml[start + open.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    let raw = body[..end].trim();
    let stripped = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw);
    Some(stripped.trim().to_string())
}

fn extract_xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let slice = &xml[start..];
    let end = slice.find('>')?;
    let tag_slice = &slice[..end];
    let needle = format!("{attr}=\"");
    let a = tag_slice.find(&needle)? + needle.len();
    let rest = &tag_slice[a..];
    let q = rest.find('"')?;
    Some(rest[..q].to_string())
}

/// Format plain-text summary line for watch run history (also read aloud by voice).
pub fn format_watch_run_summary(run: &WatchRun) -> String {
    let kept = run.kept_alert + run.kept_digest;
    if let Some(ref err) = run.error {
        format!("failed ({err})")
    } else {
        format!(
            "{}, {} scanned, {} kept ({} alert)",
            run.outcome, run.scanned, kept, run.kept_alert
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_spec(routine_id: &str) -> WatchSpec {
        WatchSpec {
            routine_id: routine_id.into(),
            sources: vec![],
            include: vec![],
            exclude: vec!["spam".into()],
            authors_allow: vec![],
            authors_block: vec!["blocked-bot".into()],
            max_age_hours: 24,
            caps: WatchCaps {
                source_calls: 5,
                items_fetched: 250,
                model_items: 20,
                wall_secs: 30,
            },
            thresholds: WatchThresholds {
                alert: 0.75,
                digest: 0.45,
            },
            digest_times: vec!["09:00".into()],
            quiet_hours: None,
            output: "draft".into(),
            retention_days: 14,
            backoff: WatchBackoff::default(),
        }
    }

    #[test]
    fn seen_store_dedups_items_groups_stories_and_caps_model_survivors() {
        let dir = std::env::temp_dir().join(format!("tm-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = WatchEngineStore::for_test(dir.clone());
        let spec = mk_spec("rt-news-1");
        let now = 1_700_000_000u64;

        let mut batch = Vec::new();
        for i in 0..200 {
            batch.push(NormalizedFeedItem {
                source: "https://news.example/rss".into(),
                item_id: format!("item-{i}"),
                url: format!("https://news.example/{i}"),
                author: format!("author-{i}"),
                title: format!("Unique announcement topic{i:04}"),
                text: format!("Important engineering milestone details for entry #{i}"),
                published_at: now - (i as u64 * 120),
                engagement: (200 - i) as f64 * 10.0,
                author_followers: 1000.0,
                source_weight: 1.0,
                media: vec![],
            });
        }
        // Duplicate story with different item_id should be grouped into 1 survivor
        batch.push(NormalizedFeedItem {
            source: "https://news.example/rss".into(),
            item_id: "item-dup".into(),
            url: "https://other.example/dup".into(),
            author: "reposter".into(),
            title: "Unique announcement topic0000".into(),
            text: "Same story repeated".into(),
            published_at: now - 10,
            engagement: 50.0,
            author_followers: 500.0,
            source_weight: 1.0,
            media: vec![],
        });

        let (survivors, new_cnt, dropped) = store.filter_new_items(&spec, &batch, now);
        assert_eq!(survivors.len(), 20);
        assert!(new_cnt > 20);
        assert!(dropped > 0);

        // Record scored run: top over alert threshold, some digest
        let scored: Vec<_> = survivors
            .iter()
            .enumerate()
            .map(|(idx, it)| {
                let s = if idx == 0 { 0.85 } else if idx < 4 { 0.55 } else { 0.2 };
                (it.clone(), s)
            })
            .collect();
        let run = store.record_run_outcome(
            &spec,
            "taskmaster-pa",
            "cron",
            now,
            vec!["https://news.example/rss".into()],
            1,
            batch.len(),
            new_cnt,
            dropped,
            &scored,
            HashMap::new(),
            None,
            None,
        );
        assert_eq!(run.outcome, "alert");
        assert_eq!(run.kept_alert, 1);
        assert_eq!(run.kept_digest, 3);
        assert_eq!(store.take_pending_digest("rt-news-1").len(), 3);

        // Second run with the already-seen items -> silent (0 survivors)
        let (again, _, _) = store.filter_new_items(&spec, &survivors, now + 60);
        assert!(again.is_empty());

        // Exponential backoff auto-pauses at 5 failures
        let mut bk = WatchBackoff::default();
        for _ in 0..5 {
            bk = next_backoff_state(&bk, true, Some("auth expired"), now);
        }
        assert_eq!(bk.failures, 5);
        assert!(bk.paused_reason.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
