//! What lets a bot carry on: its open provider session, its work folder, and which engine to
//! try next when one cannot work.
//!
//! A bot has one conversation. Each provider keeps its own transcript of it, so the next message
//! resumes that transcript instead of starting a new agent with the whole brief again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use tm_dictionary::{LocalStore, McpState};

use crate::reply::{LimitKind, ProviderLimit};

/// A provider session is started afresh after this many turns, before its transcript is
/// large enough to slow every turn. The bot's own history still goes into the new brief.
const MAX_TURNS: u32 = 40;
/// Providers clean up old transcripts themselves. Do not count on one older than this.
const MAX_AGE_SECS: u64 = 5 * 24 * 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// The provider's own session id.
    pub session: String,
    /// The Taskmaster turn it last answered. A newer one means it missed something.
    pub last_turn: String,
    /// What its opening brief was built from. A change needs a new brief.
    pub setup: String,
    pub turns: u32,
    pub updated: u64,
}

impl Thread {
    pub fn usable(&self, setup: &str, now: u64) -> bool {
        self.setup == setup && self.turns < MAX_TURNS && now.saturating_sub(self.updated) < MAX_AGE_SECS
    }
}

/// How long an agent waits, running, for the next message. Restarting one and loading its
/// transcript costs seconds; an idle one costs memory.
const KEEP_WARM: Duration = Duration::from_secs(600);
/// Running agents that may wait at once, across all bots.
const MAX_WARM: usize = 2;

/// The tool server an agent is connected to. It lives as long as the agent, and each turn puts
/// its own tools on it.
pub struct Desk {
    pub mcp: Arc<McpState>,
    pub url: String,
    pub main_token: String,
    pub worker_token: String,
    dir: PathBuf,
    server: tokio::task::AbortHandle,
}

impl Desk {
    pub async fn open(id: &str) -> anyhow::Result<Self> {
        let dir = std::env::temp_dir().join(format!("tm-computer-{id}"));
        let dir_for_open = dir.clone();
        let open_stores = tokio::task::spawn_blocking(move || -> anyhow::Result<Arc<McpState>> {
            let (dict, commons) = (dir_for_open.join("dict"), dir_for_open.join("commons"));
            std::fs::create_dir_all(&dict)?;
            std::fs::create_dir_all(&commons)?;
            Ok(McpState::with_commons(LocalStore::open(&dict)?, LocalStore::open(&commons)?))
        });
        let bind_fut = tokio::net::TcpListener::bind("127.0.0.1:0");
        let (stores_res, listener_res) = tokio::join!(open_stores, bind_fut);
        let mcp = stores_res.context("tool server store task panicked")??;
        let listener = listener_res.context("cannot bind the bot's tool server")?;
        let url = format!("http://{}/mcp", listener.local_addr()?);
        let served = mcp.clone();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, tm_dictionary::router(served)).await;
        })
        .abort_handle();
        Ok(Self { mcp, url, main_token: crate::secret::random_hex(16)?, worker_token: crate::secret::random_hex(16)?, dir, server })
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// An agent left running between two messages.
pub struct Warm {
    pub session: Box<dyn tm_harness::Session>,
    pub desk: Arc<Desk>,
    since: Instant,
}

/// Open provider sessions by bot and engine, kept in one small file.
#[derive(Default)]
pub struct Threads {
    path: Option<PathBuf>,
    open: Mutex<HashMap<String, Thread>>,
    warm: Mutex<HashMap<String, Warm>>,
}

fn key(bot: &str, engine: &str) -> String {
    format!("{bot}|{}", tm_harness::canonical_name(engine))
}

impl Threads {
    pub fn open(path: Option<PathBuf>) -> Arc<Self> {
        let open = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Arc::new(Self { path, open: Mutex::new(open), warm: Mutex::default() })
    }

    /// Take a bot's session for one turn. A second turn at the same time gets none, so two
    /// agents never write to one transcript. The old value returns if the turn never finishes.
    pub fn lease(self: &Arc<Self>, bot: &str, engine: &str) -> Lease {
        let key = key(bot, engine);
        let held = self.open.lock().unwrap().remove(&key);
        Lease { threads: Arc::clone(self), key, held }
    }

    /// Take the agent still running for this bot, if there is one.
    pub fn take_warm(&self, bot: &str, engine: &str) -> Option<Warm> {
        self.warm.lock().unwrap().remove(&key(bot, engine))
    }

    /// Leave an agent running for the next message. The one that waited longest makes room.
    pub fn keep_warm(self: &Arc<Self>, bot: &str, engine: &str, session: Box<dyn tm_harness::Session>, desk: Arc<Desk>) {
        let (key, since) = (key(bot, engine), Instant::now());
        let mut out = Vec::new();
        {
            let mut warm = self.warm.lock().unwrap();
            out.extend(warm.insert(key.clone(), Warm { session, desk, since }));
            while warm.len() > MAX_WARM {
                let Some(oldest) = warm.iter().min_by_key(|(_, w)| w.since).map(|(k, _)| k.clone()) else { break };
                out.extend(warm.remove(&oldest));
            }
        }
        let threads = Arc::downgrade(self);
        tokio::spawn(async move {
            for old in out {
                old.session.detach();
            }
            tokio::time::sleep(KEEP_WARM).await;
            let Some(threads) = threads.upgrade() else { return };
            let idle = {
                let mut warm = threads.warm.lock().unwrap();
                if warm.get(&key).is_some_and(|w| w.since == since) { warm.remove(&key) } else { None }
            };
            if let Some(idle) = idle {
                // `detach` leaves the transcript on disk, so the next message can still resume it.
                idle.session.detach();
            }
        });
    }

    /// Forget every session of one bot, for a cleared or deleted conversation.
    pub fn forget_bot(&self, bot: &str) {
        let prefix = format!("{bot}|");
        self.open.lock().unwrap().retain(|k, _| !k.starts_with(&prefix));
        self.warm.lock().unwrap().retain(|k, _| !k.starts_with(&prefix));
        self.save();
    }

    pub fn forget_all(&self) {
        self.open.lock().unwrap().clear();
        self.warm.lock().unwrap().clear();
        self.save();
    }

    /// Detach all warm provider sessions cleanly on daemon shutdown so their transcripts remain
    /// intact on disk for the next restart, then flush `bot-threads.json`.
    pub fn detach_all_warm(&self) {
        let warm: Vec<Warm> = self.warm.lock().unwrap().drain().map(|(_, w)| w).collect();
        for w in warm {
            w.session.detach();
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let Ok(bytes) = serde_json::to_vec(&*self.open.lock().unwrap()) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

pub struct Lease {
    threads: Arc<Threads>,
    key: String,
    held: Option<Thread>,
}

impl Lease {
    pub fn thread(&self) -> Option<&Thread> {
        self.held.as_ref()
    }

    /// The session could not be resumed. Do not offer it again.
    pub fn discard(&mut self) {
        self.held = None;
    }

    pub fn keep(&mut self, session: String, turn: &str, setup: &str, now: u64) {
        let turns = match &self.held {
            Some(old) if old.session == session => old.turns + 1,
            _ => 1,
        };
        self.held = Some(Thread { session, last_turn: turn.into(), setup: setup.into(), turns, updated: now });
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(thread) = self.held.take() {
            self.threads.open.lock().unwrap().entry(self.key.clone()).or_insert(thread);
        }
        self.threads.save();
    }
}

/// A bot's own work folder. Providers find a transcript by the folder it was started in, so it
/// must be the same one each time.
pub fn work_dir(base: Option<&Path>, bot: &str, turn: &str) -> PathBuf {
    let clean = |s: &str| -> String { s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(80).collect() };
    match base {
        Some(base) => base.join("bot-work").join(clean(bot)),
        None => std::env::temp_dir().join(format!("tm-computer-{}", clean(turn))).join("work"),
    }
}

/// Engines that may take over a job on their own. `opencode` and `openrouter` can route to free
/// third-party models, so a job only runs there when the person chose it.
const TAKEOVER: [&str; 4] = ["claude", "codex", "agy", "grok"];

/// When an engine that failed may be tried again, by name.
static RESTING: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

pub fn rest(engine: &str, until: u64) {
    RESTING.lock().unwrap().insert(tm_harness::canonical_name(engine).to_string(), until);
}

pub fn wake(engine: &str) {
    RESTING.lock().unwrap().remove(tm_harness::canonical_name(engine));
}

pub fn resting(engine: &str, now: u64) -> bool {
    RESTING.lock().unwrap().get(tm_harness::canonical_name(engine)).is_some_and(|&until| until > now)
}

fn engine_available(name: &str, now: u64) -> bool {
    if resting(name, now) {
        return false;
    }
    let canonical = tm_harness::canonical_name(name);
    if canonical == "openrouter" {
        return tm_harness::openrouter::has_api_key();
    }
    if tm_harness::is_local_provider(canonical) {
        return tm_harness::harness(canonical).is_ok();
    }
    tm_harness::sandbox::resolve_binary(canonical).is_ok()
}

/// The next engine that is installed, not resting and not already tried for this job.
pub fn next_engine(tried: &[String], now: u64) -> Option<String> {
    next_engine_with_backup(tried, None, now)
}

/// The next engine to try, honouring an explicit per-bot `backup` engine if the person chose one.
/// Without a chosen backup, a local or custom engine never moves to a cloud one; cloud bots keep
/// today's automatic failover across [`TAKEOVER`].
pub fn next_engine_with_backup(tried: &[String], backup: Option<&str>, now: u64) -> Option<String> {
    // Unit tests must never start a real provider that happens to be installed.
    if cfg!(test) {
        return None;
    }
    pick_with_backup(tried, backup, |name| engine_available(name, now))
}

fn pick_with_backup(tried: &[String], backup: Option<&str>, ready: impl Fn(&str) -> bool) -> Option<String> {
    if let Some(chosen) = backup.map(str::trim).filter(|s| !s.is_empty()) {
        let canonical = tm_harness::canonical_name(chosen);
        let already_tried = tried.iter().any(|t| tm_harness::canonical_name(t) == canonical);
        if !already_tried && ready(canonical) {
            return Some(canonical.to_string());
        }
    }
    pick(tried, ready)
}

fn pick(tried: &[String], ready: impl Fn(&str) -> bool) -> Option<String> {
    // A bot on a local model, or on any engine outside this list, was put there on purpose.
    // Its conversation must not leave for a cloud account because that engine failed.
    if tried.iter().any(|t| !TAKEOVER.contains(&tm_harness::canonical_name(t))) {
        return None;
    }
    TAKEOVER
        .iter()
        .find(|name| !tried.iter().any(|t| tm_harness::canonical_name(t) == **name) && ready(name))
        .map(|name| name.to_string())
}

/// Why a job moved to another engine: one sentence for the person, and how long the old one rests.
pub fn switch_reason(engine: &str, limit: Option<&ProviderLimit>, err: Option<&str>) -> Option<(String, u64)> {
    let name = display_name(engine);
    if let Some(limit) = limit {
        let hour = 3600;
        return Some(match limit.kind {
            LimitKind::Auth => (format!("{name} needs you to sign in again."), 600),
            LimitKind::Balance => (format!("{name} is out of credit."), hour),
            LimitKind::RateLimit => (format!("{name} is busy."), limit.retry_after_secs.unwrap_or(120).min(hour)),
            LimitKind::Quota => (format!("{name} reached its limit."), limit.retry_after_secs.unwrap_or(hour).min(24 * hour)),
        });
    }
    let err = err?;
    // A job that used up its time would use it up again elsewhere.
    if err.contains("timed out after") {
        return None;
    }
    if err.contains("not installed") || err.contains("not found on PATH") {
        return Some((format!("{name} isn’t installed."), 600));
    }
    Some((format!("{name} stopped with an error."), 60))
}

pub fn display_name(engine: &str) -> &str {
    match tm_harness::canonical_name(engine) {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "agy" => "Antigravity",
        "grok" => "Grok Build",
        "opencode" => "OpenCode",
        "openrouter" => "OpenRouter",
        "ollama" => "Ollama (Local)",
        "lmstudio" => "LM Studio (Local)",
        "vllm" => "vLLM (Local)",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_resumed_by_one_turn_at_a_time_and_survives_an_abandoned_turn() {
        let dir = std::env::temp_dir().join(format!("tm-threads-{}", crate::secret::random_hex(4).unwrap()));
        let path = dir.join("threads.json");
        let threads = Threads::open(Some(path.clone()));
        let mut lease = threads.lease("mail", "antigravity");
        assert!(lease.thread().is_none());
        lease.keep("s1".into(), "turn-1", "setup", 10);
        drop(lease);

        let held = threads.lease("mail", "agy");
        assert_eq!(held.thread().unwrap().session, "s1");
        assert!(threads.lease("mail", "agy").thread().is_none(), "a second turn must not share the transcript");
        drop(held);

        let again = Threads::open(Some(path));
        let mut lease = again.lease("mail", "agy");
        assert_eq!(lease.thread().unwrap().last_turn, "turn-1");
        lease.discard();
        drop(lease);
        assert!(again.lease("mail", "agy").thread().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_long_or_differently_set_up_session_is_not_resumed() {
        let t = Thread { session: "s".into(), last_turn: "t".into(), setup: "a".into(), turns: 1, updated: 100 };
        assert!(t.usable("a", 200));
        assert!(!t.usable("b", 200));
        assert!(!t.usable("a", 100 + MAX_AGE_SECS));
        assert!(!Thread { turns: MAX_TURNS, ..t }.usable("a", 200));
    }

    #[test]
    fn takeover_skips_tried_engines_by_any_name_and_never_picks_a_free_router() {
        assert_eq!(pick(&["claude-code".into(), "codex".into()], |_| true).as_deref(), Some("agy"));
        assert_eq!(pick(&["antigravity".into()], |n| n == "agy" || n == "grok").as_deref(), Some("grok"));
        assert_eq!(pick(&["claude".into(), "codex".into(), "agy".into(), "grok".into()], |_| true), None);
    }

    #[test]
    fn a_bot_on_a_local_or_chosen_engine_never_moves_to_a_cloud_one() {
        for own in ["ollama", "lmstudio", "vllm", "local-qwen", "openrouter", "opencode"] {
            assert_eq!(pick(&[own.into()], |_| true), None, "{own}");
            assert_eq!(pick_with_backup(&[own.into()], None, |_| true), None, "{own} without backup");
        }
    }

    #[test]
    fn a_local_bot_uses_its_chosen_backup_only_when_configured_and_does_not_cascade() {
        assert_eq!(
            pick_with_backup(&["ollama".into()], Some("claude"), |_| true).as_deref(),
            Some("claude")
        );
        // Once the chosen backup has also been tried, it must not cascade to other cloud engines.
        assert_eq!(
            pick_with_backup(&["ollama".into(), "claude".into()], Some("claude"), |_| true),
            None
        );
        // Cloud bots with no chosen backup keep today's takeover order.
        assert_eq!(
            pick_with_backup(&["claude".into()], None, |_| true).as_deref(),
            Some("codex")
        );
        // Cloud bots with a chosen backup prefer it first.
        assert_eq!(
            pick_with_backup(&["claude".into()], Some("grok"), |_| true).as_deref(),
            Some("grok")
        );
    }

    #[test]
    fn a_missing_program_switches_and_a_timeout_does_not() {
        let (why, _) = switch_reason("claude-code", None, Some("`claude` is not installed: not found on PATH")).unwrap();
        assert_eq!(why, "Claude Code isn’t installed.");
        assert!(switch_reason("grok", None, Some("grok-build timed out after 600s")).is_none());
    }
}
