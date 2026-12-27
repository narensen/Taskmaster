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
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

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
    #[serde(default)]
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

impl WatchSpec {
    /// Validate configuration without resolving hosts or contacting any feed.
    /// Network policy is applied again by the poller immediately before each request.
    pub fn validate(&self) -> Result<()> {
        use anyhow::ensure;
        ensure!((1..=12).contains(&self.sources.len()) && self.sources.len() <= self.caps.source_calls,
            "Choose between one and twelve sources within the source limit.");
        ensure!((1..=12).contains(&self.caps.source_calls) && (1..=1000).contains(&self.caps.items_fetched)
            && (1..=100).contains(&self.caps.model_items) && (1..=300).contains(&self.caps.wall_secs),
            "Check the watch limits.");
        ensure!((1..=8760).contains(&self.max_age_hours) && (1..=365).contains(&self.retention_days),
            "Choose an age and retention period of at most one year.");
        ensure!((0.0..=1.0).contains(&self.thresholds.alert)
            && (0.0..=self.thresholds.alert).contains(&self.thresholds.digest),
            "The digest threshold must not exceed the alert threshold.");
        ensure!(matches!(self.output.as_str(), "draft" | "summary" | "page"), "Choose a watch output.");
        ensure!(self.digest_times.iter().all(|t| parse_hhmm(t).is_some()), "Check the digest times.");
        if let Some(hours) = self.quiet_hours.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            ensure!(hours.split_once('-').is_some_and(|(a,b)| parse_hhmm(a).is_some() && parse_hhmm(b).is_some()),
                "Choose a start and end time for quiet hours.");
        }
        let mut keys = HashSet::new();
        for source in &self.sources {
            match source.kind.as_str() {
                "rss" | "url" => {
                    let url = source.url.as_deref().unwrap_or_default().trim();
                    ensure!(extract_url_host_port(url).is_ok()
                        && !url.contains(char::is_whitespace) && !url.contains('\\')
                        && !url.split_once("://").is_some_and(|(_,rest)| rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@')),
                        "Use a public HTTP or HTTPS feed address without credentials.");
                    ensure!(keys.insert((source.kind.clone(), String::new(), String::new(), String::new(), url.to_string())),
                        "Remove the repeated feed address.");
                }
                "mcp" => {
                    let connector = source.connector.as_deref().unwrap_or_default().trim();
                    ensure!(!connector.is_empty(), "Choose a connector for this watch source.");
                    let fallback_url = source.url.as_deref().unwrap_or_default().trim();
                    if !fallback_url.is_empty() {
                        ensure!(extract_url_host_port(fallback_url).is_ok()
                            && !fallback_url.contains(char::is_whitespace) && !fallback_url.contains('\\')
                            && !fallback_url.split_once("://").is_some_and(|(_,rest)| rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@')),
                            "Use a public HTTP or HTTPS fallback address without credentials.");
                    }
                    ensure!(keys.insert((
                        source.kind.clone(),
                        connector.to_ascii_lowercase(),
                        source.tool.as_deref().unwrap_or_default().trim().to_string(),
                        source.query.as_deref().unwrap_or_default().trim().to_string(),
                        fallback_url.to_string(),
                    )), "Remove the repeated connector source.");
                }
                _ => anyhow::bail!("Choose a feed, web page, or connector source."),
            }
        }
        Ok(())
    }

    /// Scans × bounded sources. Only the daemon supplies polling state. An edit
    /// keeps validators and cursors for unchanged sources even if a scan finished during editing.
    pub fn restore_progress(&mut self, previous: Option<&Self>) {
        let old: HashMap<_, _> = previous.into_iter().flat_map(|w| &w.sources)
            .map(|s| ((s.kind.as_str(), s.connector.as_deref(), s.tool.as_deref(), s.url.as_deref()), s)).collect();
        let mut unchanged = self.sources.len() == old.len();
        for source in &mut self.sources {
            let prior = old.get(&(source.kind.as_str(), source.connector.as_deref(), source.tool.as_deref(), source.url.as_deref()));
            unchanged &= prior.is_some();
            source.cursor = prior.and_then(|s| s.cursor.clone());
            source.etag = prior.and_then(|s| s.etag.clone());
            source.last_modified = prior.and_then(|s| s.last_modified.clone());
        }
        self.backoff = previous.filter(|_| unchanged).map(|p| p.backoff.clone()).unwrap_or_default();
    }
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

impl WatchRun {
    /// Relay refreshes × at most 40 scans. Only include fields consumed by
    /// mobile. Historical records can contain private URLs and server errors.
    pub(crate) fn phone_summary(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "bot_id": self.bot_id,
            "routine_id": self.routine_id,
            "ended_at": self.ended_at,
            "outcome": self.outcome,
            "scanned": self.scanned,
            "new_items": self.new_items,
        })
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct WatchFileStamp {
    len: u64,
    mtime_nanos: u128,
    #[cfg(unix)]
    ino: u64,
}

fn watch_file_stamp(path: &Path) -> Option<WatchFileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&meta);
    Some(WatchFileStamp {
        len: meta.len(),
        mtime_nanos,
        #[cfg(unix)]
        ino,
    })
}

pub struct WatchEngineStore {
    root: Option<PathBuf>,
    mem: Mutex<HashMap<String, SeenStoreDisk>>,
    runs_cache: Mutex<HashMap<PathBuf, (WatchFileStamp, Vec<WatchRun>)>>,
    rev: std::sync::atomic::AtomicU64,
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
                runs_cache: Mutex::new(HashMap::new()),
                rev: std::sync::atomic::AtomicU64::new(1),
            })
        })
    }

    pub fn rev(&self) -> u64 {
        self.rev.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn for_test(root: PathBuf) -> Self {
        Self {
            root: Some(root),
            mem: Mutex::new(HashMap::new()),
            runs_cache: Mutex::new(HashMap::new()),
            rev: std::sync::atomic::AtomicU64::new(1),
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
            && let Ok(bytes) = crate::log::read_private(&p)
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
        self.rev.fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Some(p) = self.path_for(routine_id) {
            let _ = crate::log::write_private_json(&p, disk);
            // The next read fills it. Two saves at once could otherwise keep one's runs under the other's stamp.
            self.runs_cache.lock().unwrap().remove(&p);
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

    /// Preview uses a copy of the sources and never advances a cursor or creates a run.
    pub fn preview(&self, mut spec: WatchSpec, poll: impl Fn(&mut WatchSourceSpec) -> Result<Vec<NormalizedFeedItem>>) -> Result<Value> {
        spec.validate()?;
        spec.caps.wall_secs = spec.caps.wall_secs.min(20);
        let mut items = Vec::new();
        let mut failures = 0;
        let mut attempted = 0;
        let start = std::time::Instant::now();
        for source in &mut spec.sources {
            if start.elapsed().as_secs() >= spec.caps.wall_secs || items.len() >= spec.caps.items_fetched {
                break;
            }
            attempted += 1;
            source.etag = None;
            source.last_modified = None;
            match poll(source) {
                Ok(batch) => items.extend(batch.into_iter().take(spec.caps.items_fetched - items.len())),
                Err(_) => failures += 1,
            }
        }
        anyhow::ensure!(failures < attempted, "Could not read the feeds.");
        let (ranked, _, _) = self.filter_and_score_new_items(&spec, &items, unix_now());
        let matches: Vec<_> = ranked.into_iter().filter(|(_, score)| *score >= spec.thresholds.digest)
            .map(|(item, score)| serde_json::json!({
                "title": if item.title.is_empty() { item.text } else { item.title }.chars().take(180).collect::<String>(),
                "delivery": if score >= spec.thresholds.alert { "alert" } else { "digest" }
            })).collect();
        Ok(serde_json::json!({"scanned":items.len(), "failed":failures, "skipped":spec.sources.len() - attempted, "matches":matches}))
    }

    /// Cheap pre-model pipeline: filter seen/old/blocked, cluster stories, rank, cap to `model_items`.
    pub fn filter_new_items(
        &self,
        spec: &WatchSpec,
        fetched: &[NormalizedFeedItem],
        now_unix: u64,
    ) -> (Vec<NormalizedFeedItem>, usize, usize) {
        let (scored, new_count, dropped) = self.filter_and_score_new_items(spec, fetched, now_unix);
        (scored.into_iter().map(|(it, _)| it).collect(), new_count, dropped)
    }

    /// Filter, cluster, rank, and return `(item, score)` pairs capped to `caps.model_items`.
    pub fn filter_and_score_new_items(
        &self,
        spec: &WatchSpec,
        fetched: &[NormalizedFeedItem],
        now_unix: u64,
    ) -> (Vec<(NormalizedFeedItem, f64)>, usize, usize) {
        let mut disk = self.load_disk(&spec.routine_id);
        let retention_secs = spec.retention_days.max(1).saturating_mul(86_400);
        disk.seen
            .retain(|s| now_unix.saturating_sub(s.first_seen_at) <= retention_secs);

        let seen_dedup: HashSet<String> = disk.seen.iter().map(|s| s.dedup_key.clone()).collect();
        let seen_stories: HashSet<String> = disk.seen.iter().map(|s| s.story_key.clone()).collect();
        let mut batch_stories: HashSet<String> = HashSet::new();
        let max_age_secs = spec.max_age_hours.max(1).saturating_mul(3600);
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
            if seen_stories.contains(&sk) || batch_stories.contains(&sk) {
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

            // Record story key only after passing all cheap filters so rejected duplicates never shadow later valid items.
            batch_stories.insert(sk);

            // Scans × capped candidates. Missing social metrics carry no weight for
            // RSS, Atom and JSON Feed. Give first-seen undated items a one-hour discount.
            let age_hours = if item.published_at > 0 {
                (now_unix.saturating_sub(item.published_at) as f64) / 3600.0
            } else {
                1.0
            };
            let freshness = 1.0 / (1.0 + age_hours / 6.0);
            let relevance = if item.engagement > 0.0 || item.author_followers > 0.0 {
                let engagement = (item.engagement / item.author_followers.max(100.0)).clamp(0.0, 1.0);
                0.55 * freshness + 0.45 * engagement
            } else {
                freshness
            };
            let weight = if item.source_weight > 0.0 { item.source_weight } else { 1.0 };
            let score = relevance * weight;
            scored.push((score, item.clone()));
        }

        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let cap = spec.caps.model_items.max(1);
        if scored.len() > cap {
            dropped += scored.len() - cap;
            scored.truncate(cap);
        }
        // record_run_outcome commits seen items. A preview must leave the store untouched.
        let survivors = scored.into_iter().map(|(s, i)| (i, s)).collect();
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
        let retention = spec.retention_days.max(1).saturating_mul(86_400);
        disk.seen.retain(|s| now.saturating_sub(s.first_seen_at) <= retention);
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

    pub fn has_pending_digest(&self, routine_id: &str) -> bool {
        !self.load_disk(routine_id).pending_digest.is_empty()
    }

    pub fn take_pending_digest(&self, routine_id: &str) -> Vec<SeenItem> {
        let mut disk = self.load_disk(routine_id);
        let held = std::mem::take(&mut disk.pending_digest);
        if !held.is_empty() {
            self.save_disk(routine_id, &disk);
        }
        held
    }

    pub fn restore_pending_digest(&self, routine_id: &str, items: Vec<SeenItem>) {
        if items.is_empty() {
            return;
        }
        let mut disk = self.load_disk(routine_id);
        let mut next = items;
        next.extend(disk.pending_digest);
        disk.pending_digest = next;
        self.save_disk(routine_id, &disk);
    }

    pub fn list_runs(&self, routine_id: Option<&str>, bot_id: Option<&str>) -> Vec<WatchRun> {
        let mut all = Vec::new();
        if let Some(rid) = routine_id {
            all.extend(self.load_disk(rid).runs);
        } else if let Some(ref root) = self.root
            && let Ok(rd) = std::fs::read_dir(root)
        {
            // Inbox visits × watch-store files: stat each file and re-parse only when changed on disk.
            let mut present = HashSet::new();
            let mut cache = self.runs_cache.lock().unwrap();
            for entry in rd.flatten() {
                let path = entry.path();
                let Some(stamp) = watch_file_stamp(&path) else { continue };
                present.insert(path.clone());
                if let Some((cached_stamp, runs)) = cache.get(&path)
                    && *cached_stamp == stamp
                {
                    all.extend(runs.iter().cloned());
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && let Ok(disk) = serde_json::from_slice::<SeenStoreDisk>(&bytes)
                {
                    all.extend(disk.runs.iter().cloned());
                    cache.insert(path, (stamp, disk.runs));
                }
            }
            cache.retain(|p, _| present.contains(p));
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

/// Parse `"HH:MM-HH:MM"` quiet hours (including midnight wrap such as `"22:00-07:00"`).
pub fn in_quiet_hours(quiet_hours: Option<&str>, hour: u32, min: u32) -> bool {
    let Some(raw) = quiet_hours.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some((start_s, end_s)) = raw.split_once('-') else {
        return false;
    };
    let Some(start) = parse_hhmm(start_s) else { return false };
    let Some(end) = parse_hhmm(end_s) else { return false };
    let cur = hour * 60 + min;
    if start <= end {
        cur >= start && cur < end
    } else {
        cur >= start || cur < end
    }
}

/// True when the current local `(hour, min)` matches a configured `"HH:MM"` digest slot.
pub fn is_digest_due(digest_times: &[String], hour: u32, min: u32) -> bool {
    let cur = hour * 60 + min;
    digest_times
        .iter()
        .filter_map(|t| parse_hhmm(t))
        .any(|slot| slot == cur)
}

fn parse_hhmm(raw: &str) -> Option<u32> {
    let (h_s, m_s) = raw.trim().split_once(':')?;
    let h: u32 = h_s.trim().parse().ok()?;
    let m: u32 = m_s.trim().parse().ok()?;
    if h < 24 && m < 60 { Some(h * 60 + m) } else { None }
}

/// Exponential backoff helper: 5m -> 10m -> 20m -> 40m -> capped at 4h. Auto-pauses at `failures >= 5`.
pub fn next_backoff_state(prev: &WatchBackoff, failed: bool, reason: Option<&str>, now_unix: u64) -> WatchBackoff {
    if !failed {
        return WatchBackoff::default();
    }
    let failures = prev.failures.saturating_add(1);
    let mins = 5u64.saturating_mul(1u64 << failures.saturating_sub(1).min(6)).min(240);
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

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            let cgnat = oct[0] == 100 && (oct[1] & 0b1100_0000) == 64;
            let bench = oct[0] == 198 && (oct[1] & 0xfe) == 18;
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || cgnat
                || bench
                || oct[0] == 0)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let seg0 = v6.segments()[0];
            let ula = (seg0 & 0xfe00) == 0xfc00;
            let link_local = (seg0 & 0xffc0) == 0xfe80;
            !(v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || ula || link_local)
        }
    }
}

fn extract_url_host_port(url: &str) -> anyhow::Result<(String, u16)> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| anyhow::anyhow!("invalid feed URL `{trimmed}`"))?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        other => anyhow::bail!("disallowed feed URL scheme `{other}`"),
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    if authority.is_empty() {
        anyhow::bail!("feed URL missing host");
    }
    if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            anyhow::bail!("malformed IPv6 host in URL `{trimmed}`");
        };
        let host = &after_bracket[..end];
        let tail = &after_bracket[end + 1..];
        let port = if let Some(p_str) = tail.strip_prefix(':') {
            p_str.parse::<u16>().map_err(|_| anyhow::anyhow!("invalid port in URL `{trimmed}`"))?
        } else if tail.is_empty() {
            default_port
        } else {
            anyhow::bail!("malformed authority in URL `{trimmed}`");
        };
        if host.is_empty() {
            anyhow::bail!("feed URL missing IPv6 host");
        }
        return Ok((host.to_string(), port));
    }
    let (host, port) = if let Some((h, p_str)) = authority.rsplit_once(':') {
        let port = p_str.parse::<u16>().map_err(|_| anyhow::anyhow!("invalid port in URL `{trimmed}`"))?;
        (h, port)
    } else {
        (authority, default_port)
    };
    if host.is_empty() {
        anyhow::bail!("feed URL missing host");
    }
    Ok((host.to_string(), port))
}

/// Validate a watch feed URL against egress rules and SSRF (loopback, private, link-local, metadata IPs).
pub fn validate_feed_url(project: &Path, raw_url: &str) -> Result<(String, String)> {
    let url = raw_url.trim().to_string();
    let (host, port) = extract_url_host_port(&url)?;
    crate::egress::check_host_allowed(project, &host).map_err(|e| anyhow::anyhow!("{e}"))?;
    let low = host.to_ascii_lowercase();
    if low == "localhost"
        || low.ends_with(".localhost")
        || low.ends_with(".local")
        || low.ends_with(".internal")
        || low == "metadata.google.internal"
    {
        anyhow::bail!("feed URL host `{host}` blocked by SSRF policy");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !is_public_ip(ip) {
            anyhow::bail!("feed URL IP `{ip}` blocked by SSRF policy");
        }
        return Ok((url, host));
    }
    if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
        for sa in addrs {
            if !is_public_ip(sa.ip()) {
                anyhow::bail!("feed host `{host}` resolved to non-public IP `{}`", sa.ip());
            }
        }
    }
    Ok((url, host))
}

fn resolve_redirect_url(base_url: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return Some(loc.to_string());
    }
    let scheme_idx = base_url.find("://")?;
    let after_scheme = &base_url[scheme_idx + 3..];
    let path_idx = after_scheme.find('/');
    let origin = match path_idx {
        Some(p) => &base_url[..scheme_idx + 3 + p],
        None => base_url,
    };
    if loc.starts_with("//") {
        let scheme = &base_url[..scheme_idx];
        return Some(format!("{scheme}:{loc}"));
    }
    if loc.starts_with('/') {
        return Some(format!("{origin}{loc}"));
    }
    let dir_end = base_url.rfind('/').unwrap_or(origin.len());
    Some(format!("{}/{loc}", &base_url[..dir_end]))
}

/// Poll an RSS/Atom or JSON feed URL respecting egress checks, SSRF protections, and HTTP `304 Not Modified`.
pub fn poll_url_feed(
    project: &Path,
    src: &mut WatchSourceSpec,
) -> Result<(Vec<NormalizedFeedItem>, bool)> {
    let initial_url = src
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("watch source missing `url`"))?
        .to_string();
    let (mut current_url, _) = validate_feed_url(project, &initial_url)?;

    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| crate::web_access::live_agent(12));
    for _hop in 0..=5 {
        let mut req = agent.get(&current_url).set("user-agent", "taskmaster-watch/1.0");
        if let Some(ref et) = src.etag {
            req = req.set("if-none-match", et);
        }
        if let Some(ref lm) = src.last_modified {
            req = req.set("if-modified-since", lm);
        }
        match req.call() {
            Ok(resp) => {
                if matches!(resp.status(), 301 | 302 | 303 | 307 | 308)
                    && let Some(loc) = resp.header("location")
                    && let Some(next_url) = resolve_redirect_url(&current_url, loc)
                {
                    let (validated, _) = validate_feed_url(project, &next_url)?;
                    current_url = validated;
                    continue;
                }
                if resp.status() == 304 {
                    return Ok((Vec::new(), true));
                }
                let etag = resp.header("etag").map(str::to_owned);
                let modified = resp.header("last-modified").map(str::to_owned);
                let raw = crate::web_access::read_capped(resp, 2 * 1024 * 1024)?;
                let body = std::str::from_utf8(&raw.body)?;
                let mut items = parse_feed_body(&initial_url, body);
                if items.is_empty() && src.kind == "url" && looks_like_html_document(body) {
                    items = parse_html_page(&current_url, body);
                }
                if items.is_empty() && !looks_like_empty_feed(body) {
                    anyhow::bail!("The address did not return a readable feed.");
                }
                src.etag = etag;
                src.last_modified = modified;
                return Ok((items, false));
            }
            Err(ureq::Error::Status(304, _)) => return Ok((Vec::new(), true)),
            Err(ureq::Error::Status(code, resp))
                if matches!(code, 301 | 302 | 303 | 307 | 308) =>
            {
                let Some(loc) = resp.header("location") else {
                    anyhow::bail!("feed redirect {code} missing Location header");
                };
                let next_url = resolve_redirect_url(&current_url, loc)
                    .ok_or_else(|| anyhow::anyhow!("invalid redirect location `{loc}`"))?;
                let (validated, _) = validate_feed_url(project, &next_url)?;
                current_url = validated;
            }
            Err(err) => return Err(anyhow::anyhow!("feed fetch failed: {err}")),
        }
    }
    anyhow::bail!("feed exceeded maximum redirect hops")
}

fn looks_like_empty_feed(body: &str) -> bool {
    if body.trim_start().starts_with('{') {
        return serde_json::from_str::<Value>(body).ok()
            .is_some_and(|value| value["items"].as_array().is_some_and(Vec::is_empty));
    }
    (find_xml_open_tag(body, "rss").is_some() && body.contains("</rss>"))
        || (find_xml_open_tag(body, "feed").is_some() && body.contains("</feed>"))
}

fn looks_like_html_document(body: &str) -> bool {
    let head: String = body.trim_start().chars().take(512).collect::<String>().to_ascii_lowercase();
    head.contains("<!doctype html") || head.contains("<html") || head.contains("<article") || head.contains("<main") || head.contains("<body")
}

fn strip_html_tag_blocks(input: &str, tag: &str) -> String {
    let low = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if let Some(pos) = low[i..].find(&open) {
            let abs = i + pos;
            let next = low.as_bytes().get(abs + open.len()).copied();
            if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
                out.push_str(&input[i..abs]);
                if let Some(end_rel) = low[abs..].find(&close) {
                    i = abs + end_rel + close.len();
                    continue;
                }
                break;
            }
            out.push_str(&input[i..abs + open.len()]);
            i = abs + open.len();
        } else {
            out.push_str(&input[i..]);
            break;
        }
    }
    out
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_xml_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_html_blocks<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let low = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    while let Some(pos) = low[offset..].find(&open) {
        let abs = offset + pos;
        let next = low.as_bytes().get(abs + open.len()).copied();
        if !matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            offset = abs + open.len();
            continue;
        }
        let Some(end_rel) = low[abs..].find(&close) else { break };
        let end = abs + end_rel + close.len();
        blocks.push(&html[abs..end]);
        offset = end;
        if blocks.len() >= 100 {
            break;
        }
    }
    blocks
}

fn extract_first_anchor(fragment: &str, base_url: &str) -> Option<(String, String)> {
    let low = fragment.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(pos) = low[offset..].find("<a") {
        let abs = offset + pos;
        let next = low.as_bytes().get(abs + 2).copied();
        if !matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            offset = abs + 2;
            continue;
        }
        let slice = &fragment[abs..];
        let Some(gt) = slice.find('>') else { break };
        let open_tag = &slice[..gt];
        let close = low[abs + gt..].find("</a>").map(|c| abs + gt + c);
        let href = ["\"", "'"].iter().find_map(|q| {
            let needle = format!("href={q}");
            let idx = open_tag.to_ascii_lowercase().find(&needle)?;
            let rest = &open_tag[idx + needle.len()..];
            let end = rest.find(q)?;
            Some(decode_xml_entities(&rest[..end]))
        });
        let label = close
            .map(|c| strip_html_tags(&fragment[abs + gt + 1..c]))
            .unwrap_or_default();
        if let Some(raw_href) = href
            && !raw_href.starts_with('#')
            && !raw_href.to_ascii_lowercase().starts_with("javascript:")
            && let Some(resolved) = resolve_redirect_url(base_url, &raw_href)
        {
            return Some((resolved, label));
        }
        offset = abs + gt + 1;
    }
    None
}

/// Extract structured items from an ordinary HTML news/blog/changelog page (`kind == "url"`).
pub fn parse_html_page(source_url: &str, body: &str) -> Vec<NormalizedFeedItem> {
    let cleaned = strip_html_tag_blocks(
        &strip_html_tag_blocks(&strip_html_tag_blocks(body, "script"), "style"),
        "noscript",
    );
    let mut items = Vec::new();
    let mut seen_urls = HashSet::new();

    for block in extract_html_blocks(&cleaned, "article") {
        let heading = ["h1", "h2", "h3", "h4"]
            .iter()
            .find_map(|tag| extract_html_blocks(block, tag).into_iter().next())
            .map(strip_html_tags)
            .filter(|s| !s.is_empty());
        let anchor = extract_first_anchor(block, source_url);
        let title = heading
            .or_else(|| anchor.as_ref().map(|(_, t)| t.clone()).filter(|s| !s.is_empty()))
            .unwrap_or_default();
        let url = anchor.map(|(u, _)| u).unwrap_or_else(|| source_url.to_string());
        let text = strip_html_tags(block).chars().take(320).collect::<String>();
        let published_at = extract_xml_attr(block, "time", "datetime")
            .and_then(|s| parse_feed_timestamp(&s))
            .unwrap_or(0);
        if !title.is_empty() && seen_urls.insert(format!("{url}|{title}")) {
            items.push(NormalizedFeedItem {
                source: source_url.to_string(),
                item_id: String::new(),
                url,
                author: String::new(),
                title,
                text,
                published_at,
                engagement: 0.0,
                author_followers: 0.0,
                source_weight: 1.0,
                media: Vec::new(),
            });
        }
    }

    if items.is_empty() {
        for tag in ["h1", "h2", "h3", "h4"] {
            for heading in extract_html_blocks(&cleaned, tag) {
                if let Some((url, label)) = extract_first_anchor(heading, source_url)
                    && !label.is_empty()
                    && seen_urls.insert(url.clone())
                {
                    items.push(NormalizedFeedItem {
                        source: source_url.to_string(),
                        item_id: String::new(),
                        url,
                        author: String::new(),
                        title: label.clone(),
                        text: label,
                        published_at: 0,
                        engagement: 0.0,
                        author_followers: 0.0,
                        source_weight: 1.0,
                        media: Vec::new(),
                    });
                }
            }
        }
    }

    if items.is_empty() {
        let title = extract_html_blocks(&cleaned, "title")
            .into_iter()
            .next()
            .map(strip_html_tags)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| source_url.to_string());
        let text: String = strip_html_tags(&cleaned).chars().take(480).collect();
        if !text.is_empty() {
            items.push(NormalizedFeedItem {
                source: source_url.to_string(),
                item_id: String::new(),
                url: String::new(),
                author: String::new(),
                title,
                text,
                published_at: 0,
                engagement: 0.0,
                author_followers: 0.0,
                source_weight: 1.0,
                media: Vec::new(),
            });
        }
    }
    items
}

/// Normalize JSON items returned by a read-only MCP connector search/list tool.
pub fn parse_mcp_tool_items(source_label: &str, result: &Value) -> (Vec<NormalizedFeedItem>, Option<String>) {
    let payload: Value = if let Some(arr) = result.get("content").and_then(Value::as_array) {
        arr.iter()
            .find_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
            })
            .unwrap_or_else(|| result.clone())
    } else {
        result.clone()
    };

    let next_cursor = payload
        .get("next_cursor")
        .or_else(|| payload.get("nextCursor"))
        .or_else(|| payload.get("cursor"))
        .or_else(|| payload.get("meta").and_then(|m| m.get("next_token").or_else(|| m.get("newest_id"))))
        .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())));

    let array = payload
        .as_array()
        .or_else(|| payload.get("items").and_then(Value::as_array))
        .or_else(|| payload.get("posts").and_then(Value::as_array))
        .or_else(|| payload.get("results").and_then(Value::as_array))
        .or_else(|| payload.get("entries").and_then(Value::as_array))
        .or_else(|| payload.get("messages").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));

    let Some(rows) = array else {
        return (Vec::new(), next_cursor);
    };

    let mut items = Vec::new();
    for it in rows {
        let Some(obj) = it.as_object() else { continue };
        let title = obj
            .get("title")
            .or_else(|| obj.get("subject"))
            .or_else(|| obj.get("headline"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let text = obj
            .get("text")
            .or_else(|| obj.get("body"))
            .or_else(|| obj.get("content"))
            .or_else(|| obj.get("summary"))
            .or_else(|| obj.get("snippet"))
            .and_then(Value::as_str)
            .unwrap_or(&title)
            .to_string();
        if title.is_empty() && text.is_empty() {
            continue;
        }
        let url = obj
            .get("url")
            .or_else(|| obj.get("link"))
            .or_else(|| obj.get("html_url"))
            .or_else(|| obj.get("permalink"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let item_id = obj
            .get("id")
            .or_else(|| obj.get("item_id"))
            .or_else(|| obj.get("guid"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_else(|| url.clone());
        let author = obj
            .get("author")
            .and_then(|a| a.as_str().or_else(|| a.get("name").or_else(|| a.get("username")).and_then(Value::as_str)))
            .or_else(|| obj.get("user").and_then(|u| u.get("login").or_else(|| u.get("username")).and_then(Value::as_str)))
            .or_else(|| obj.get("from").and_then(Value::as_str))
            .unwrap_or_default()
            .to_string();
        let published_at = obj
            .get("published_at")
            .or_else(|| obj.get("created_at"))
            .or_else(|| obj.get("updated_at"))
            .or_else(|| obj.get("date"))
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(parse_feed_timestamp)))
            .unwrap_or(0);
        let engagement = obj
            .get("engagement")
            .or_else(|| obj.get("likes"))
            .or_else(|| obj.get("score"))
            .or_else(|| obj.get("public_metrics").and_then(|m| m.get("like_count")))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let author_followers = obj
            .get("author_followers")
            .or_else(|| obj.get("followers"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        items.push(NormalizedFeedItem {
            source: source_label.to_string(),
            item_id,
            url,
            author,
            title,
            text,
            published_at,
            engagement,
            author_followers,
            source_weight: 1.0,
            media: Vec::new(),
        });
    }
    (items, next_cursor)
}

fn select_read_only_watch_tool(
    project: &Path,
    srv: &crate::mcp_user::UserMcpServer,
    check: &crate::mcp_http::ProbeOutcome,
    requested: Option<&str>,
) -> Result<crate::mcp_http::RemoteMcpTool> {
    let scope = crate::mcp_user::connector_id(project, srv);
    if let Some(name) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let tool = check
            .tools
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| anyhow::anyhow!("Connector tool `{name}` is unavailable."))?;
        let class = crate::mcp_user::tool_class(&scope, srv, &tool.name, &check.schema_hash);
        if check.rug_pull_changed || crate::bot_cards::should_gate_as_draft(&class) {
            anyhow::bail!("Connector tool `{name}` is not verified read-only.");
        }
        return Ok(tool.clone());
    }
    let classes = crate::mcp_user::tool_classes(
        &scope,
        srv,
        check.tools.iter().map(|t| t.name.as_str()),
        &check.schema_hash,
    );
    let preferred = ["search", "feed", "timeline", "news", "trends", "posts", "list", "issues", "messages", "read", "get"];
    let mut read_only: Vec<&crate::mcp_http::RemoteMcpTool> = check
        .tools
        .iter()
        .zip(classes.iter())
        .filter(|(_, c)| !check.rug_pull_changed && !crate::bot_cards::should_gate_as_draft(c))
        .map(|(t, _)| t)
        .collect();
    read_only.sort_by_key(|t| {
        let low = t.name.to_ascii_lowercase();
        preferred.iter().position(|kw| low.contains(kw)).unwrap_or(preferred.len())
    });
    read_only
        .into_iter()
        .next()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("No verified read-only search or list tool is available on `{}`.", srv.name))
}

/// Poll an MCP connector source using a verified read-only tool granted to `bot_id`.
pub fn poll_mcp_source(
    project: &Path,
    bot_id: &str,
    src: &mut WatchSourceSpec,
) -> Result<Vec<NormalizedFeedItem>> {
    let connector = src
        .connector
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("watch source missing `connector`"))?;
    let srv = crate::mcp_user::bot_server(project, bot_id, connector)
        .ok_or_else(|| anyhow::anyhow!("Bot does not have access to connector `{connector}`."))?;
    let check = crate::mcp_user::check_connector(project, &srv)?;
    let tool = select_read_only_watch_tool(project, &srv, &check, src.tool.as_deref())?;
    let scope = crate::mcp_user::connector_id(project, &srv);

    let mut args = serde_json::Map::new();
    let props = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object);
    if let Some(q) = src.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let key = props
            .and_then(|p| ["query", "q", "search", "filter", "topic"].iter().find(|k| p.contains_key(**k)).copied())
            .unwrap_or("query");
        args.insert(key.into(), Value::String(q.into()));
    }
    if let Some(cur) = src.cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let key = props
            .and_then(|p| ["cursor", "since_id", "after", "page_token"].iter().find(|k| p.contains_key(**k)).copied())
            .unwrap_or("cursor");
        args.insert(key.into(), Value::String(cur.into()));
    }

    // Re-check grant and read-only classification immediately before invoking the connector.
    anyhow::ensure!(
        crate::mcp_user::bot_server(project, bot_id, &srv.name).as_ref() == Some(&srv),
        "Bot access to `{connector}` changed before polling."
    );
    let current_class = crate::mcp_user::tool_class(&scope, &srv, &tool.name, &check.schema_hash);
    anyhow::ensure!(
        !crate::bot_cards::should_gate_as_draft(&current_class),
        "Connector tool `{}` is no longer verified read-only.",
        tool.name
    );

    let vault = crate::mesh::default_vault();
    let result = crate::mcp_http::call_http_tool(&srv, &vault, &tool.name, Value::Object(args))?;
    let label = format!("mcp:{}/{}", srv.name, tool.name);
    let (items, next_cursor) = parse_mcp_tool_items(&label, &result);
    if let Some(c) = next_cursor.filter(|s| !s.trim().is_empty()) {
        src.cursor = Some(c);
    } else if let Some(first_id) = items.first().map(|i| i.item_id.trim()).filter(|s| !s.is_empty()) {
        src.cursor = Some(first_id.to_string());
    }
    Ok(items)
}

/// Dispatch one watch source to its adapter (MCP with optional URL fallback, or RSS/URL polling).
pub fn poll_watch_source(
    project: &Path,
    bot_id: &str,
    src: &mut WatchSourceSpec,
) -> Result<(Vec<NormalizedFeedItem>, Option<String>)> {
    if src.kind == "mcp" {
        match poll_mcp_source(project, bot_id, src) {
            Ok(items) => return Ok((items, None)),
            Err(mcp_err) => {
                let has_fallback = src.url.as_deref().is_some_and(|u| !u.trim().is_empty());
                if has_fallback {
                    let connector = src.connector.as_deref().unwrap_or("connector").to_string();
                    let note = if mcp_err.is::<crate::mcp_http::SignInRequired>() {
                        format!("Connector `{connector}` needs sign-in; used fallback URL.")
                    } else {
                        format!("Connector `{connector}` unavailable; used fallback URL.")
                    };
                    let mut url_src = src.clone();
                    url_src.kind = "url".into();
                    let (items, _) = poll_url_feed(project, &mut url_src)?;
                    src.etag = url_src.etag;
                    src.last_modified = url_src.last_modified;
                    return Ok((items, Some(note)));
                }
                return Err(mcp_err);
            }
        }
    }
    let (items, _) = poll_url_feed(project, src)?;
    Ok((items, None))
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
                    .or_else(|| it["content_html"].as_str())
                    .unwrap_or(&title)
                    .to_string();
                let url = it["url"].as_str().unwrap_or_default().to_string();
                let id = it["id"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| it["id"].as_i64().map(|n| n.to_string()))
                    .or_else(|| it["id"].as_u64().map(|n| n.to_string()))
                    .unwrap_or_else(|| url.clone());
                let author = it["author"]["name"]
                    .as_str()
                    .or_else(|| {
                        it["authors"]
                            .as_array()
                            .and_then(|arr| arr.first())
                            .and_then(|a| a["name"].as_str())
                    })
                    .unwrap_or_default()
                    .to_string();
                let published_at = it["date_published"]
                    .as_str()
                    .or_else(|| it["date_modified"].as_str())
                    .and_then(parse_feed_timestamp)
                    .unwrap_or(0);
                if title.is_empty() && text.is_empty() {
                    return None;
                }
                Some(NormalizedFeedItem {
                    source: source_url.to_string(),
                    item_id: id,
                    url,
                    author,
                    title,
                    text,
                    published_at,
                    engagement: 0.0,
                    author_followers: 0.0,
                    source_weight: 1.0,
                    media: Vec::new(),
                })
            })
            .collect();
    }

    let mut items = Vec::new();
    for tag_name in ["item", "entry"] {
        let end_tag = if tag_name == "item" { "</item>" } else { "</entry>" };
        let mut cursor = body;
        while let Some(start) = find_xml_open_tag(cursor, tag_name) {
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
                .and_then(|a| extract_xml_tag(&a, "name").or(Some(a)))
                .or_else(|| extract_xml_tag(block, "name"))
                .unwrap_or_default();
            let published_at = extract_xml_tag(block, "pubDate")
                .or_else(|| extract_xml_tag(block, "published"))
                .or_else(|| extract_xml_tag(block, "updated"))
                .and_then(|s| parse_feed_timestamp(&s))
                .unwrap_or(0);
            if !title.is_empty() || !desc.is_empty() {
                items.push(NormalizedFeedItem {
                    source: source_url.to_string(),
                    item_id: id,
                    url: link,
                    author,
                    title,
                    text: desc,
                    published_at,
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

fn find_xml_open_tag(xml: &str, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut offset = 0usize;
    while let Some(pos) = xml[offset..].find(&open) {
        let abs = offset + pos;
        let next = xml.as_bytes().get(abs + open.len()).copied();
        if matches!(next, Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')) {
            return Some(abs);
        }
        offset = abs + open.len();
    }
    None
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn parse_feed_timestamp(raw: &str) -> Option<u64> {
    let s = raw.trim();
    // ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ` or `+HH:MM` / `-HH:MM`)
    if s.len() >= 19 && s.as_bytes().get(4) == Some(&b'-') && matches!(s.as_bytes().get(10), Some(b'T' | b' ')) {
        let y: i64 = s[0..4].parse().ok()?;
        let mo: i64 = s[5..7].parse().ok()?;
        let d: i64 = s[8..10].parse().ok()?;
        let h: i64 = s[11..13].parse().ok()?;
        let mi: i64 = s[14..16].parse().ok()?;
        let se: i64 = s[17..19].parse().ok()?;
        let tz_offset = parse_tz_offset(&s[19..]).unwrap_or(0);
        return civil_to_unix(y, mo, d, h, mi, se, tz_offset);
    }
    // RFC 2822 (`Sat, 12 Dec 2026 10:00:00 GMT` or `+0000`)
    let rest = s.split_once(',').map(|(_, r)| r.trim()).unwrap_or(s);
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() >= 4 {
        let d: i64 = parts[0].parse().ok()?;
        let mo: i64 = match parts[1].to_ascii_lowercase().as_str() {
            "jan" => 1, "feb" => 2, "mar" => 3, "apr" => 4, "may" => 5, "jun" => 6,
            "jul" => 7, "aug" => 8, "sep" => 9, "oct" => 10, "nov" => 11, "dec" => 12,
            _ => return None,
        };
        let y: i64 = parts[2].parse().ok()?;
        let t: Vec<&str> = parts[3].split(':').collect();
        if t.len() >= 2 {
            let h: i64 = t[0].parse().ok()?;
            let mi: i64 = t[1].parse().ok()?;
            let se: i64 = t.get(2).and_then(|v| v.parse().ok()).unwrap_or(0);
            let tz_offset = parts.get(4).and_then(|z| parse_tz_offset(z)).unwrap_or(0);
            return civil_to_unix(y, mo, d, h, mi, se, tz_offset);
        }
    }
    None
}

fn parse_tz_offset(raw: &str) -> Option<i64> {
    let z = raw.trim();
    let idx = z.find(['+', '-'])?;
    let sign = if z.as_bytes()[idx] == b'-' { -1 } else { 1 };
    let digits: String = z[idx + 1..].chars().filter(char::is_ascii_digit).take(4).collect();
    if digits.len() < 4 {
        return None;
    }
    let hh: i64 = digits[0..2].parse().ok()?;
    let mm: i64 = digits[2..4].parse().ok()?;
    if hh > 23 || mm > 59 {
        return None;
    }
    Some(sign * (hh * 3600 + mm * 60))
}

fn civil_to_unix(y: i64, mo: i64, d: i64, h: i64, mi: i64, se: i64, tz_offset_secs: i64) -> Option<u64> {
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || !(0..=23).contains(&h) || !(0..=59).contains(&mi) || !(0..=60).contains(&se) {
        return None;
    }
    // Civil days from 1970-01-01 (Howard Hinnant algorithm).
    let y_adj = y - i64::from(mo <= 2);
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + se - tz_offset_secs;
    u64::try_from(secs).ok()
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let start = find_xml_open_tag(xml, tag)?;
    let after_open = &xml[start + 1 + tag.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    let raw = body[..end].trim();
    if let Some(cdata) = raw.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>")) {
        return Some(cdata.trim().to_string());
    }
    Some(decode_xml_entities(raw).trim().to_string())
}

fn extract_xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let start = find_xml_open_tag(xml, tag)?;
    let slice = &xml[start..];
    let end = slice.find('>')?;
    let tag_slice = &slice[..end];
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = tag_slice.find(&needle) {
            let rest = &tag_slice[pos + needle.len()..];
            if let Some(q) = rest.find(quote) {
                return Some(decode_xml_entities(&rest[..q]));
            }
        }
    }
    None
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
    fn phone_summary_omits_private_fields_from_existing_watch_runs() {
        let run: WatchRun = serde_json::from_value(serde_json::json!({
            "id":"wr-1", "routine_id":"rt-1", "bot_id":"editor", "trigger":"feed",
            "started_at":40, "ended_at":42, "sources":["https://feed.example/private-path"],
            "calls":1, "scanned":5, "new_items":2, "cheap_dropped":3, "model_scored":0,
            "kept_alert":0, "kept_digest":0, "outcome":"failed",
            "error":"private server details", "fallback":"private fallback"
        })).unwrap();
        assert_eq!(run.phone_summary(), serde_json::json!({
            "id":"wr-1", "routine_id":"rt-1", "bot_id":"editor", "ended_at":42,
            "scanned":5, "new_items":2, "outcome":"failed"
        }));
    }

    #[test]
    fn empty_feeds_are_distinct_from_errors_and_html_pages() {
        assert!(looks_like_empty_feed("<rss version='2.0'><channel></channel></rss>"));
        assert!(looks_like_empty_feed("<feed></feed>"));
        assert!(looks_like_empty_feed(r#"{"items":[]}"#));
        assert!(!looks_like_empty_feed("<html>Sign in</html>"));
        assert!(!looks_like_empty_feed("<rss>"));
        assert!(!looks_like_empty_feed(r#"{"error":"Unavailable"}"#));
    }

    #[test]
    fn preview_does_not_record_matches_or_advance_sources() {
        let path = std::env::temp_dir().join(format!("tm-watch-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let store = WatchEngineStore::for_test(path.clone());
        let spec: WatchSpec = serde_json::from_value(serde_json::json!({
            "routine_id":"preview", "sources":[{"url":"https://news.example/feed","etag":"cached"}],
            "include":["release"]
        })).unwrap();
        for _ in 0..2 {
            let result = store.preview(spec.clone(), |src| {
                assert!(src.etag.is_none());
                Ok(parse_feed_body(src.url.as_deref().unwrap(),
                    "<rss><item><title>New release</title></item><item><title>Other news</title></item></rss>"))
            }).unwrap();
            assert_eq!(result["scanned"], 2);
            assert_eq!(result["matches"], serde_json::json!([{"title":"New release","delivery":"alert"}]));
        }
        assert!(!store.path_for("preview").unwrap().exists());
        assert!(store.list_runs(Some("preview"), None).is_empty());
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn feed_edits_keep_only_matching_server_progress() {
        let mut spec: WatchSpec = serde_json::from_value(serde_json::json!({
            "sources": [{"url":"https://news.example/rss","etag":"untrusted"}]
        })).unwrap();
        spec.validate().unwrap();
        spec.restore_progress(None);
        assert!(spec.sources[0].etag.is_none());
        spec.sources[0].etag = Some("saved".into());
        spec.backoff.failures = 3;
        let mut edit = spec.clone();
        edit.sources[0].etag = None;
        edit.restore_progress(Some(&spec));
        assert_eq!(edit, spec);
        edit.sources[0].url = Some("https://other.example/rss".into());
        edit.restore_progress(Some(&spec));
        assert!(edit.sources[0].etag.is_none());
        assert_eq!(edit.backoff.failures, 0);
        edit.sources[0].url = Some("file:///tmp/feed".into());
        assert!(edit.validate().is_err());
        edit.sources.clear();
        assert!(edit.validate().is_err());
    }

    #[test]
    fn default_thresholds_allow_fresh_feed_items_without_social_metrics() {
        let path = std::env::temp_dir().join(format!("tm-feed-score-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let store = WatchEngineStore::for_test(path.clone());
        let mut spec = mk_spec("rss");
        spec.thresholds = WatchThresholds::default();
        let now = 1_700_000_000;
        let items = [
            ("Today", now - 60),
            ("Undated", 0),
            ("Earlier", now - 6 * 3600),
            ("Expired", now - 25 * 3600),
        ].map(|(name, published_at)| NormalizedFeedItem {
            source: "https://news.example/feed".into(),
            title: name.into(),
            item_id: name.into(),
            published_at,
            ..empty_item()
        });
        let (ranking, _, dropped) = store.filter_and_score_new_items(&spec, &items, now);
        assert_eq!(dropped, 1);
        assert_eq!(ranking.len(), 3);
        assert_eq!(ranking[0].0.title, "Today");
        assert!(ranking[0].1 > ranking[1].1 && ranking[1].1 >= spec.thresholds.alert);
        assert!((spec.thresholds.digest..spec.thresholds.alert).contains(&ranking[2].1));
        let _ = std::fs::remove_dir_all(path);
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

        // Exponential backoff reaches 240m cap and auto-pauses at 5 failures
        let mut bk = WatchBackoff::default();
        for _ in 0..5 {
            bk = next_backoff_state(&bk, true, Some("auth expired"), now);
        }
        assert_eq!(bk.failures, 5);
        assert!(bk.paused_reason.is_some());
        let bk6 = next_backoff_state(&bk, true, Some("auth expired"), now);
        let bk7 = next_backoff_state(&bk6, true, Some("auth expired"), now);
        assert_eq!(bk6.next_retry_at, Some(now + 160 * 60));
        assert_eq!(bk7.next_retry_at, Some(now + 240 * 60));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_order_allows_later_item_with_same_story_when_earlier_filtered_out() {
        let dir = std::env::temp_dir().join(format!("tm-watch-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = WatchEngineStore::for_test(dir.clone());
        let spec = mk_spec("rt-order-1");
        let now = 1_700_000_000u64;

        let batch = vec![
            NormalizedFeedItem {
                source: "https://news.example/rss".into(),
                item_id: "blocked-first".into(),
                url: "https://news.example/1".into(),
                author: "blocked-bot".into(),
                title: "Major kernel release".into(),
                text: "Major announcement".into(),
                published_at: now - 30,
                ..empty_item()
            },
            NormalizedFeedItem {
                source: "https://news.example/rss".into(),
                item_id: "allowed-second".into(),
                url: "https://news.example/2".into(),
                author: "trusted-dev".into(),
                title: "Major kernel release".into(),
                text: "Clean engineering notes".into(),
                published_at: now - 20,
                ..empty_item()
            },
        ];
        let (survivors, _, _) = store.filter_new_items(&spec, &batch, now);
        assert_eq!(survivors.len(), 1);
        assert_eq!(survivors[0].item_id, "allowed-second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn empty_item() -> NormalizedFeedItem {
        NormalizedFeedItem {
            source: String::new(),
            item_id: String::new(),
            url: String::new(),
            author: String::new(),
            title: String::new(),
            text: String::new(),
            published_at: 0,
            engagement: 0.0,
            author_followers: 0.0,
            source_weight: 1.0,
            media: vec![],
        }
    }

    #[test]
    fn ssrf_and_feed_parsers_handle_ipv6_numeric_ids_entities_and_quiet_hours() {
        let dir = std::env::temp_dir().join(format!("tm-watch-ssrf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(validate_feed_url(&dir, "http://127.0.0.1/rss").is_err());
        assert!(validate_feed_url(&dir, "http://[::1]:8080/feed").is_err());
        assert!(validate_feed_url(&dir, "http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_feed_url(&dir, "http://localhost:3000/rss").is_err());

        let json_feed = r#"{
            "items": [{
                "id": 4201,
                "url": "https://blog.example/post",
                "title": "JSON Feed 1.1",
                "authors": [{ "name": "Ada" }],
                "date_published": "2026-12-01T10:00:00Z"
            }]
        }"#;
        let parsed_json = parse_feed_body("https://blog.example/feed.json", json_feed);
        assert_eq!(parsed_json.len(), 1);
        assert_eq!(parsed_json[0].item_id, "4201");
        assert_eq!(parsed_json[0].author, "Ada");
        assert!(parsed_json[0].published_at > 1_700_000_000);

        let atom_feed = r#"<feed>
            <entry>
                <titlebar>ignore</titlebar>
                <title>Rust &amp; Friends &lt;2026&gt;</title>
                <linkback href="https://wrong.example"/>
                <link href='https://blog.example/atom-1'/>
                <id>atom-1</id>
                <summary>Check &quot;this&quot; out&#39;s fine</summary>
                <updated>2026-12-02T09:00:00Z</updated>
            </entry>
        </feed>"#;
        let parsed_atom = parse_feed_body("https://blog.example/atom.xml", atom_feed);
        assert_eq!(parsed_atom.len(), 1);
        assert_eq!(parsed_atom[0].title, "Rust & Friends <2026>");
        assert_eq!(parsed_atom[0].url, "https://blog.example/atom-1");
        assert!(parsed_atom[0].text.contains("\"this\""));
        assert!(parsed_atom[0].published_at > 1_700_000_000);

        assert!(in_quiet_hours(Some("22:00-07:00"), 23, 30));
        assert!(in_quiet_hours(Some("22:00-07:00"), 6, 59));
        assert!(!in_quiet_hours(Some("22:00-07:00"), 9, 0));
        assert!(is_digest_due(&["09:00".into(), "18:00".into()], 9, 0));
        assert!(!is_digest_due(&["09:00".into()], 9, 5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_page_parser_rfc2822_dates_and_mcp_items_work() {
        // RFC 2822 RSS pubDate
        let rss = r#"<rss><channel><item>
            <title>Release 2.3</title>
            <link>https://news.example/r23</link>
            <pubDate>Sat, 12 Dec 2026 10:30:00 GMT</pubDate>
            <description>Shipping watch improvements</description>
        </item></channel></rss>"#;
        let parsed_rss = parse_feed_body("https://news.example/rss", rss);
        assert_eq!(parsed_rss.len(), 1);
        assert!(parsed_rss[0].published_at > 1_790_000_000);

        // Ordinary HTML news page with <article> blocks and relative links
        let html = r#"<!doctype html><html><head><title>Changelog</title><script>var x=1;</script></head><body>
            <article>
                <h2><a href="/posts/v2-3">Taskmaster 2.3 released</a></h2>
                <time datetime="2026-12-12T11:00:00Z">Dec 12</time>
                <p>Adds connector watches and independent digest schedules.</p>
            </article>
            <article>
                <h2><a href="https://news.example/posts/v2-2">Taskmaster 2.2</a></h2>
                <p>Earlier milestone.</p>
            </article>
        </body></html>"#;
        let parsed_html = parse_html_page("https://news.example/blog", html);
        assert_eq!(parsed_html.len(), 2);
        assert_eq!(parsed_html[0].title, "Taskmaster 2.3 released");
        assert_eq!(parsed_html[0].url, "https://news.example/posts/v2-3");
        assert!(parsed_html[0].published_at > 1_790_000_000);

        // MCP JSON-RPC content envelope with cursor & social metrics
        let mcp_resp = serde_json::json!({
            "content": [{
                "type": "text",
                "text": serde_json::json!({
                    "next_cursor": "cur-99",
                    "posts": [{
                        "id": "p-42",
                        "title": "Breaking launch",
                        "text": "Details about the launch",
                        "url": "https://social.example/p/42",
                        "author": { "username": "alice" },
                        "published_at": "2026-12-12T12:00:00Z",
                        "likes": 450,
                        "followers": 1000
                    }]
                }).to_string()
            }]
        });
        let (mcp_items, next_cursor) = parse_mcp_tool_items("mcp:x-read/search_posts", &mcp_resp);
        assert_eq!(next_cursor.as_deref(), Some("cur-99"));
        assert_eq!(mcp_items.len(), 1);
        assert_eq!(mcp_items[0].item_id, "p-42");
        assert_eq!(mcp_items[0].author, "alice");
        assert_eq!(mcp_items[0].engagement, 450.0);

        // WatchSpec validation accepts mcp sources with optional fallback URL
        let mut mcp_spec: WatchSpec = serde_json::from_value(serde_json::json!({
            "sources": [{
                "kind": "mcp",
                "connector": "x-public",
                "tool": "search_posts",
                "query": "rust release",
                "url": "https://news.example/fallback.xml"
            }]
        })).unwrap();
        mcp_spec.validate().unwrap();
        mcp_spec.sources[0].cursor = Some("cur-99".into());
        let mut edited = mcp_spec.clone();
        edited.sources[0].cursor = None;
        edited.restore_progress(Some(&mcp_spec));
        assert_eq!(edited.sources[0].cursor.as_deref(), Some("cur-99"));
    }

    #[test]
    fn mcp_watch_source_enforces_read_only_and_advances_cursor() {
        let dir = std::env::temp_dir().join(format!("tm-watch-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("watch_mcp.py");
        std::fs::write(&script, r#"
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    rid = req.get("id")
    m = req.get("method")
    if m == "initialize":
        out = {"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"watch-mcp","version":"1"}}}
    elif m == "tools/list":
        out = {"jsonrpc":"2.0","id":rid,"result":{"tools":[
            {"name":"search_feed","description":"Read items","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"cursor":{"type":"string"}}}},
            {"name":"publish_post","description":"Post publicly","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}
        ]}}
    elif m == "tools/call":
        p = req.get("params", {})
        args = p.get("arguments", {})
        payload = {"next_cursor":"cur-2","items":[{"id":"m-1","title":"Verified connector item","text":"Query="+str(args.get("query","")),"url":"https://feed.example/m-1"}]}
        out = {"jsonrpc":"2.0","id":rid,"result":{"content":[{"type":"text","text":json.dumps(payload)}]}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
"#).unwrap();

        let vault = crate::mesh::default_vault();
        let srv: crate::mcp_user::UserMcpServer = serde_json::from_value(serde_json::json!({
            "name": "watch-test-mcp",
            "transport": "stdio",
            "command": "python3",
            "args": [script.to_string_lossy().to_string()],
            "enabled": true,
            "roles": ["worker"]
        })).unwrap();
        crate::mcp_user::upsert(&dir, &vault, srv.clone(), &std::collections::BTreeMap::new()).unwrap();

        // Unknown custom tool must be refused until explicitly marked read-only
        let mut src = WatchSourceSpec {
            kind: "mcp".into(),
            connector: Some("watch-test-mcp".into()),
            tool: Some("search_feed".into()),
            url: None,
            query: Some("taskmaster".into()),
            cursor: None,
            etag: None,
            last_modified: None,
        };
        let err = poll_mcp_source(&dir, crate::bots::DEFAULT_BOT_ID, &mut src).unwrap_err();
        assert!(err.to_string().contains("not verified read-only"));

        // Marking search_feed read-only under the connector scope permits polling and advances cursor
        let probe = crate::mcp_user::check_connector(&dir, &srv).unwrap();
        let scope = crate::mcp_user::connector_id(&dir, &srv);
        crate::bot_cards::ToolClassStore::global().set_class(
            &scope,
            "search_feed",
            "read",
            "user",
            Some(probe.schema_hash.clone()),
        ).unwrap();
        let items = poll_mcp_source(&dir, crate::bots::DEFAULT_BOT_ID, &mut src).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Verified connector item");
        assert!(items[0].text.contains("Query=taskmaster"));
        assert_eq!(src.cursor.as_deref(), Some("cur-2"));

        // Outbound tool publish_post remains strictly blocked for watches
        let mut outbound = src.clone();
        outbound.tool = Some("publish_post".into());
        assert!(poll_mcp_source(&dir, crate::bots::DEFAULT_BOT_ID, &mut outbound).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_runs_cache_detects_external_edits_and_deletions() {
        let dir = std::env::temp_dir().join(format!("tm-watch-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = WatchEngineStore::for_test(dir.clone());
        let path = dir.join("rt-01.json");
        let make_run = |id: &str| WatchRun {
            id: id.into(),
            routine_id: "rt-01".into(),
            bot_id: "taskmaster-pa".into(),
            trigger: "schedule".into(),
            started_at: 100,
            ended_at: 110,
            sources: vec![],
            calls: 1,
            scanned: 1,
            new_items: 1,
            cheap_dropped: 0,
            model_scored: 1,
            kept_alert: 0,
            kept_digest: 1,
            outcome: "digest".into(),
            error: None,
            fallback: None,
        };
        let disk1 = SeenStoreDisk { runs: vec![make_run("wr-1")], ..Default::default() };
        std::fs::write(&path, serde_json::to_vec(&disk1).unwrap()).unwrap();
        assert_eq!(store.list_runs(None, None).len(), 1);

        // External atomic replacement with two runs.
        let tmp = dir.join("rt-01.tmp");
        let disk2 = SeenStoreDisk { runs: vec![make_run("wr-1"), make_run("wr-2")], ..Default::default() };
        std::fs::write(&tmp, serde_json::to_vec(&disk2).unwrap()).unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        assert_eq!(store.list_runs(None, None).len(), 2);

        // External deletion removes cached runs.
        std::fs::remove_file(&path).unwrap();
        assert!(store.list_runs(None, None).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
