//! Supabase Cloud Relay for connecting phones to a running Taskmaster daemon over the internet.
//!
//! Security model:
//! - Non-secret connection settings (`url`, `publishable_key`, `machine_id`, `enabled`) are saved in
//!   `~/.taskmaster/supabase.json` (mode `0600`) and NEVER contain `sb_secret_*`.
//! - The Supabase secret key lives strictly inside the OS vault ([`OsKeychain`]) and is registered
//!   with [`crate::secrets::register_secret`] so logs, transcripts, exports, and error messages scrub it.
//! - Paired phones authenticate via Supabase Auth + Postgres RLS (`auth.uid()` + `is_paired_for_machine`)
//!   and only ever hold `publishable_key` + their per-device user session.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use axum::extract::{Path as UrlPath, Query, State};
use axum::Json;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD as BASE64_URL};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, Notify};

use crate::api::App;
use crate::api::connect::body_of;
use crate::secret::random_hex;
use crate::secrets::{OsKeychain, SecretVault, redact_text, register_secret};
use crate::settings::home_dir;
use crate::time::{rfc3339_after, rfc3339_now};

/// SQL migrations embedded in the daemon so `/api/connect/supabase/migration` always serves them.
pub const MIGRATION_SQL: &str = concat!(
    include_str!("../../../supabase/migrations/001_taskmaster_phone_bridge.sql"),
    "\n",
    include_str!("../../../supabase/migrations/002_bot_messages_and_voice.sql"),
    "\n",
    include_str!("../../../supabase/migrations/003_chrome_extension_and_computer_sync.sql"),
);

/// Private Storage bucket for Computer screenshots and run previews.
pub const SCREENS_BUCKET: &str = "taskmaster-screens";

const VAULT_SERVICE: &str = "taskmaster-supabase";
const VAULT_ACCOUNT: &str = "secret_key";
const HTTP_TIMEOUT: Duration = Duration::from_secs(12);
const ACTIVE_POLL_SECS: u64 = 1;
const IDLE_POLL_SECS: u64 = 6;
const SCHEMA_PROBE_TTL: Duration = Duration::from_secs(60);
/// Refresh heartbeat and freshness timestamps at most this often while content is unchanged.
const FRESHNESS_REFRESH_TTL: Duration = Duration::from_secs(20);
/// Re-read the paired-phone list at most this often; pairing and revocation update it directly.
const PHONES_REFRESH_TTL: Duration = Duration::from_secs(30);

const REQUIRED_TABLES: &[&str] = &[
    "tm_machines",
    "tm_paired_phones",
    "tm_pairing_offers",
    "tm_runs",
    "tm_computer_state",
    "tm_interactions",
    "tm_commands",
    "tm_user_memories",
    "tm_cloud_state",
];

/// Non-secret Supabase configuration saved locally on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct SupabaseConfig {
    pub enabled: bool,
    pub url: String,
    pub publishable_key: String,
    pub machine_id: String,
    pub machine_name: String,
}

impl SupabaseConfig {
    /// Ensure this machine has a persistent unique `machine_id` and human-readable `machine_name`.
    pub fn ensure_identity(&mut self) -> anyhow::Result<bool> {
        let mut changed = false;
        if self.machine_id.trim().is_empty() {
            self.machine_id = format!("tm-{}", random_hex(6)?);
            changed = true;
        }
        if self.machine_name.trim().is_empty() {
            self.machine_name = detect_machine_name();
            changed = true;
        }
        Ok(changed)
    }

    /// Derive the Supabase Dashboard SQL Editor URL when using `https://<ref>.supabase.co`.
    pub fn sql_editor_url(&self) -> Option<String> {
        let rest = self.url.strip_prefix("https://")?;
        let host = rest.split('/').next()?;
        let project_ref = host.strip_suffix(".supabase.co")?;
        if !project_ref.is_empty()
            && project_ref
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            Some(format!(
                "https://supabase.com/dashboard/project/{project_ref}/sql/new"
            ))
        } else {
            None
        }
    }
}

/// Summary of one paired phone stored in `public.tm_paired_phones`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SupabasePhone {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_seen_at: Option<String>,
}

/// Current Supabase bridge health and pairing status returned to the Connect UI.
#[derive(Debug, Clone, Serialize, Default)]
pub struct SupabaseStatus {
    pub available: bool,
    pub enabled: bool,
    pub configured: bool,
    pub url: String,
    pub publishable_key: String,
    pub has_secret_key: bool,
    pub machine_id: String,
    pub machine_name: String,
    pub online: bool,
    pub schema_ready: bool,
    pub missing_tables: Vec<String>,
    pub bucket_ready: bool,
    pub sql_editor_url: Option<String>,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
    pub paired_phones: Vec<SupabasePhone>,
}

/// Result returned when generating a new remote phone pairing credential / offer.
#[derive(Debug, Clone, Serialize)]
pub struct PairPhoneResult {
    pub phone_id: String,
    pub label: String,
    pub machine_id: String,
    pub machine_name: String,
    pub code: String,
    pub expires_at: String,
    pub supabase_url: String,
    pub publishable_key: String,
    pub email: String,
    pub password: String,
    pub pair_payload_b64: String,
    pub pair_fragment: String,
}

#[derive(Debug, Clone, Default)]
struct ProbeState {
    online: bool,
    schema_ready: bool,
    missing_tables: Vec<String>,
    bucket_ready: bool,
    last_sync_at: Option<String>,
    last_error: Option<String>,
    paired_phones: Vec<SupabasePhone>,
}

/// Per-machine push cache so unchanged rows are not rewritten every poll cycle.
#[derive(Debug, Clone, Default)]
struct SyncPushCache {
    machine_hash: Option<String>,
    computer_hash: Option<String>,
    run_hashes: HashMap<String, String>,
    run_ids: Option<Vec<String>>,
    interaction_hashes: HashMap<String, String>,
    interaction_ids: Option<Vec<String>>,
    memory_hashes: HashMap<String, String>,
    memory_ids: Option<Vec<String>>,
    cloud_state_hashes: HashMap<String, String>,
    bot_message_hashes: HashMap<String, String>,
    freshness_refreshed_at: Option<Instant>,
}

/// What one snapshot push actually needs to send.
#[derive(Debug, Default)]
struct SnapshotPushPlan {
    machine_upsert: Option<Value>,
    machine_touch: bool,
    run_upserts: Vec<Value>,
    delete_runs: bool,
    computer_upsert: Option<Value>,
    computer_touch: bool,
    delete_interactions: bool,
    interaction_upserts: Vec<Value>,
    delete_memories: bool,
    memory_upserts: Vec<Value>,
    cloud_state_upserts: Vec<Value>,
    bots_touch: bool,
    bot_message_upserts: Vec<Value>,
    next_cache: SyncPushCache,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SupabaseCommand {
    #[serde(default)]
    user_id: String,
    id: String,
    kind: String,
    #[serde(default)]
    payload_json: Value,
}

struct SnapshotPayload {
    machine_row: Value,
    run_rows: Vec<Value>,
    run_ids: Vec<String>,
    computer_row: Value,
    interactions: Vec<Value>,
    memory_rows: Vec<Value>,
    memory_ids: Vec<String>,
    cloud_state_rows: Vec<Value>,
    bot_message_rows: Vec<Value>,
    screen_upload: Option<(String, String, Vec<u8>)>,
    has_active_work: bool,
}

/// Parameters accepted when configuring Supabase connectivity.
#[derive(Debug, Clone, Default)]
pub(crate) struct SupabaseConfigureParams {
    pub url: Option<String>,
    pub publishable_key: Option<String>,
    pub secret_key: Option<String>,
    pub clear_secret: bool,
    pub machine_name: Option<String>,
    pub enabled: Option<bool>,
}

/// Manages local Supabase config, vaulted secret access, background sync, and phone pairing.
pub struct SupabaseBridge {
    config_path: Option<PathBuf>,
    vault_file: PathBuf,
    use_os_keyring: bool,
    in_memory_config: Mutex<SupabaseConfig>,
    in_memory_secret: Mutex<Option<String>>,
    runtime: Mutex<ProbeState>,
    last_screen_hash: Mutex<Option<String>>,
    cached_client: Mutex<Option<(String, String, SupabaseClient)>>,
    schema_verified_at: Mutex<Option<(Instant, bool)>>,
    push_cache: Mutex<SyncPushCache>,
    last_phones_at: Mutex<Option<Instant>>,
    /// Heavy full-snapshot collection is throttled separately from the 1 s command poll.
    last_snapshot_at: Mutex<Option<Instant>>,
    last_active: AtomicBool,
    sync_lock: AsyncMutex<()>,
    wake: Notify,
}

impl SupabaseBridge {
    /// Wake the background sync loop immediately after a state mutation.
    pub fn wake_sync(&self) {
        self.wake.notify_one();
    }
}

/// Default config path (`~/.taskmaster/supabase.json`) when running `tm-daemon serve`.
pub fn default_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".taskmaster").join("supabase.json"))
}

fn detect_machine_name() -> String {
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let clean = name.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    if let Ok(name) = std::env::var("HOSTNAME") {
        let clean = name.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    "Taskmaster Laptop".to_string()
}

/// Validate and normalize a Supabase project URL (`https://...` or loopback in tests).
pub fn normalize_url(raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 300 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("Supabase URL contains invalid characters or is too long");
    }
    let url = url::Url::parse(trimmed).context("Invalid Supabase project URL")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || url.path() != "/" || url.query().is_some() || url.fragment().is_some()
        || !url.username().is_empty() || url.password().is_some() || trimmed.contains('\\') {
        bail!("Enter the HTTPS project origin without credentials, paths or query parameters.");
    }
    Ok(url.origin().ascii_serialization())
}

/// Hash a one-time pairing code cleanly with lowercase SHA-256 hex (matches SQL `claim_phone_pairing`).
pub fn hash_pairing_code(code: &str) -> String {
    Sha256::digest(code.trim().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = path.with_extension(format!("{}.tmp", random_hex(8)?));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

impl SupabaseBridge {
    /// Open or initialize a bridge. `config_path: None` keeps state in memory (for isolated tests).
    pub fn new(config_path: Option<PathBuf>) -> Self {
        let vault_file = OsKeychain::default_path();
        let mut cfg = config_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<SupabaseConfig>(&text).ok())
            .unwrap_or_default();
        if config_path.is_some()
            && cfg.ensure_identity().unwrap_or(false)
            && let Some(path) = config_path.as_deref()
            && let Ok(bytes) = serde_json::to_vec_pretty(&cfg)
        {
            let _ = write_private(path, &bytes);
        }
        let bridge = Self {
            config_path,
            vault_file,
            use_os_keyring: true,
            in_memory_config: Mutex::new(cfg),
            in_memory_secret: Mutex::new(None),
            runtime: Mutex::new(ProbeState::default()),
            last_screen_hash: Mutex::new(None),
            cached_client: Mutex::new(None),
            schema_verified_at: Mutex::new(None),
            push_cache: Mutex::new(SyncPushCache::default()),
            last_phones_at: Mutex::new(None),
            last_snapshot_at: Mutex::new(None),
            last_active: AtomicBool::new(false),
            sync_lock: AsyncMutex::new(()),
            wake: Notify::new(),
        };
        if let Some(secret) = bridge.load_secret() {
            register_secret(&secret);
        }
        bridge
    }

    #[cfg(test)]
    pub(crate) fn for_test(config_path: PathBuf, vault_file: PathBuf) -> Self {
        let mut cfg = SupabaseConfig::default();
        let _ = cfg.ensure_identity();
        Self {
            config_path: Some(config_path),
            vault_file,
            use_os_keyring: false,
            in_memory_config: Mutex::new(cfg),
            in_memory_secret: Mutex::new(None),
            runtime: Mutex::new(ProbeState::default()),
            last_screen_hash: Mutex::new(None),
            cached_client: Mutex::new(None),
            schema_verified_at: Mutex::new(None),
            push_cache: Mutex::new(SyncPushCache::default()),
            last_phones_at: Mutex::new(None),
            last_snapshot_at: Mutex::new(None),
            last_active: AtomicBool::new(false),
            sync_lock: AsyncMutex::new(()),
            wake: Notify::new(),
        }
    }

    fn client_for(&self, url: &str, secret: &str) -> SupabaseClient {
        let mut slot = self.cached_client.lock().unwrap();
        if let Some((ref u, ref s, ref c)) = *slot
            && u == url
            && s == secret
        {
            return c.clone();
        }
        let client = SupabaseClient::new(url.to_string(), secret.to_string(), HTTP_TIMEOUT);
        *slot = Some((url.to_string(), secret.to_string(), client.clone()));
        client
    }

    /// True when the daemon is allowed to touch ~/.taskmaster/supabase.json and sync.
    pub fn is_available(&self) -> bool {
        self.config_path.is_some()
    }

    /// Current non-secret configuration.
    pub fn config(&self) -> SupabaseConfig {
        if let Some(path) = &self.config_path
            && let Ok(text) = std::fs::read_to_string(path)
            && let Ok(mut cfg) = serde_json::from_str::<SupabaseConfig>(&text)
        {
            let _ = cfg.ensure_identity();
            *self.in_memory_config.lock().unwrap() = cfg.clone();
            return cfg;
        }
        self.in_memory_config.lock().unwrap().clone()
    }

    fn save_config(&self, cfg: &SupabaseConfig) -> anyhow::Result<()> {
        *self.in_memory_config.lock().unwrap() = cfg.clone();
        if let Some(path) = &self.config_path {
            let bytes = serde_json::to_vec_pretty(cfg)?;
            write_private(path, &bytes)?;
        }
        Ok(())
    }

    fn vault(&self) -> OsKeychain {
        OsKeychain::new(self.vault_file.clone())
    }

    /// Load the secret key from OS vault (and register it with the redactor).
    pub fn load_secret(&self) -> Option<String> {
        if self.config_path.is_none() {
            return self.in_memory_secret.lock().unwrap().clone();
        }
        let secret = if self.use_os_keyring {
            self.vault().get(VAULT_SERVICE, VAULT_ACCOUNT).ok().flatten()
        } else {
            let key = format!("{VAULT_SERVICE}:{VAULT_ACCOUNT}");
            std::fs::read(&self.vault_file)
                .ok()
                .and_then(|b| serde_json::from_slice::<std::collections::BTreeMap<String, String>>(&b).ok())
                .and_then(|m| m.get(&key).cloned())
        }
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
        if let Some(ref s) = secret {
            register_secret(s);
        }
        secret
    }

    fn save_secret(&self, secret: Option<&str>) -> anyhow::Result<()> {
        if self.config_path.is_none() {
            let mut slot = self.in_memory_secret.lock().unwrap();
            *slot = secret
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(ref s) = *slot {
                register_secret(s);
            }
            return Ok(());
        }
        if !self.use_os_keyring {
            let key = format!("{VAULT_SERVICE}:{VAULT_ACCOUNT}");
            let mut map: std::collections::BTreeMap<String, String> = std::fs::read(&self.vault_file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            match secret.map(str::trim).filter(|s| !s.is_empty()) {
                Some(clean) => {
                    register_secret(clean);
                    map.insert(key, clean.to_string());
                }
                None => {
                    map.remove(&key);
                }
            }
            return write_private(&self.vault_file, &serde_json::to_vec_pretty(&map)?);
        }
        let vault = self.vault();
        match secret.map(str::trim).filter(|s| !s.is_empty()) {
            Some(clean) => {
                register_secret(clean);
                vault.set(VAULT_SERVICE, VAULT_ACCOUNT, clean)
            }
            None => vault.delete(VAULT_SERVICE, VAULT_ACCOUNT),
        }
    }

    /// Return status without leaking the vaulted secret key.
    pub fn status(&self) -> SupabaseStatus {
        let mut cfg = self.config();
        let _ = cfg.ensure_identity();
        let secret = self.load_secret();
        let rt = self.runtime.lock().unwrap().clone();
        let configured = !cfg.url.is_empty() && !cfg.publishable_key.is_empty() && secret.is_some();
        SupabaseStatus {
            available: self.is_available(),
            enabled: cfg.enabled,
            configured,
            sql_editor_url: cfg.sql_editor_url(),
            url: cfg.url,
            publishable_key: cfg.publishable_key,
            has_secret_key: secret.is_some(),
            machine_id: cfg.machine_id,
            machine_name: cfg.machine_name,
            online: rt.online,
            schema_ready: rt.schema_ready,
            missing_tables: rt.missing_tables,
            bucket_ready: rt.bucket_ready,
            last_sync_at: rt.last_sync_at,
            last_error: rt.last_error,
            paired_phones: rt.paired_phones,
        }
    }

    /// Save updated connection details and immediately test / probe the Supabase project.
    pub(crate) async fn configure(
        self: &Arc<Self>,
        app: &Arc<App>,
        params: SupabaseConfigureParams,
    ) -> anyhow::Result<SupabaseStatus> {
        let guard = self.sync_lock.lock().await;
        let mut cfg = self.config();
        cfg.ensure_identity()?;
        let previous_url = cfg.url.clone();
        if let Some(url) = params.url {
            cfg.url = normalize_url(&url)?;
        }
        if previous_url != cfg.url && self.load_secret().is_some() && !params.clear_secret {
            bail!("Remove the saved relay key before changing projects.");
        }
        if let Some(pk) = params.publishable_key {
            let clean = pk.trim();
            if clean.starts_with("sb_secret_") || clean.starts_with("eyJ") {
                bail!("Use a publishable key, never a secret or service role token.");
            }
            if clean.chars().any(|c| c.is_control() || c.is_whitespace()) {
                bail!("Publishable key cannot contain whitespace");
            }
            cfg.publishable_key = clean.to_string();
        }
        if let Some(name) = params.machine_name {
            let clean: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
            let clean = clean.trim();
            if !clean.is_empty() {
                cfg.machine_name = clean.to_string();
            }
        }
        if params.clear_secret {
            self.save_secret(None)?;
        } else if let Some(sk) = params.secret_key
            && !sk.trim().is_empty()
        {
            let clean = sk.trim();
            if clean.chars().any(|c| c.is_control() || c.is_whitespace()) {
                bail!("Secret key cannot contain whitespace");
            }
            self.save_secret(Some(clean))?;
        }
        if let Some(en) = params.enabled {
            cfg.enabled = en;
        } else if !cfg.url.is_empty()
            && !cfg.publishable_key.is_empty()
            && self.load_secret().is_some()
        {
            cfg.enabled = true;
        }
        self.save_config(&cfg)?;

        *self.schema_verified_at.lock().unwrap() = None;
        *self.cached_client.lock().unwrap() = None;
        *self.runtime.lock().unwrap() = ProbeState::default();
        *self.last_screen_hash.lock().unwrap() = None;
        *self.push_cache.lock().unwrap() = SyncPushCache::default();
        *self.last_phones_at.lock().unwrap() = None;
        drop(guard);
        if cfg.enabled && !cfg.url.is_empty() && !cfg.publishable_key.is_empty() && self.load_secret().is_some() {
            let _ = self.sync_once(app).await;
            self.wake.notify_one();
        } else {
            let mut rt = self.runtime.lock().unwrap();
            rt.online = false;
            rt.last_error = None;
        }
        Ok(self.status())
    }

    /// Disable the relay (and optionally clear the stored secret key).
    pub async fn disconnect(&self, clear_secret: bool) -> anyhow::Result<SupabaseStatus> {
        let _guard = self.sync_lock.lock().await;
        let mut cfg = self.config();
        cfg.enabled = false;
        self.save_config(&cfg)?;
        if clear_secret {
            self.save_secret(None)?;
        }
        {
            let mut rt = self.runtime.lock().unwrap();
            rt.online = false;
            rt.last_error = None;
        }
        *self.schema_verified_at.lock().unwrap() = None;
        *self.cached_client.lock().unwrap() = None;
        *self.push_cache.lock().unwrap() = SyncPushCache::default();
        *self.last_phones_at.lock().unwrap() = None;
        Ok(self.status())
    }

    /// Wake background sync loop right away.
    pub fn trigger_wake(&self) {
        self.wake.notify_one();
    }

    // At most one outstanding write per active chat. Coalesce partial text into
    // the normal reply row, never replay the full workspace for individual tokens.
    async fn relay_local_chat(app: Arc<App>, cfg: SupabaseConfig, id: String) {
        let mut previous = 0;
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let bridge = &app.supabase;
            if *bridge.in_memory_config.lock().unwrap() != cfg { return; }
            let Some(client) = bridge.cached_client.lock().unwrap().as_ref()
                .filter(|(url, _, _)| *url == cfg.url).map(|(_, _, c)| c.clone()) else { return };
            let preview = app.computer_team.local_preview(&id);
            let finished = preview.is_none();
            if finished { bridge.wake_sync(); }
            let (bot, text) = preview.unwrap_or_default();
            if !finished && text.len() == previous { continue; }
            let first = previous == 0;
            if finished && first { return; }
            previous = text.len();
            let machine = cfg.machine_id.clone();
            let session = id.clone();
            let result = tokio::task::spawn_blocking(move || {
                client.publish_preview(&machine, &session, &bot, &text, first, finished)
            }).await;
            if finished || !matches!(result, Ok(Ok(()))) { return; }
        }
    }

    /// Start background heartbeat, snapshot push, and phone command poll loop.
    pub(crate) fn spawn(app: Arc<App>) {
        if !app.supabase.is_available() {
            return;
        }
        // One notification per local turn, independent of token count and phone count.
        let mut chats = app.computer_team.local_chats.subscribe();
        let owner = Arc::downgrade(&app);
        tokio::spawn(async move {
            loop {
                match chats.recv().await {
                    Ok(id) => {
                        let Some(app) = owner.upgrade() else { break };
                        let cfg = app.supabase.in_memory_config.lock().unwrap().clone();
                        if cfg.enabled && app.supabase.runtime.lock().unwrap().online {
                            tokio::spawn(Self::relay_local_chat(app, cfg, id));
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let weak = Arc::downgrade(&app);
        tokio::spawn(async move {
            loop {
                let Some(app) = weak.upgrade() else { return };
                // 1 look/min at the settings while the relay is off, or at once on `wake_sync()`.
                if !app.supabase.config().enabled {
                    let supabase = Arc::clone(&app.supabase);
                    drop(app);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                        _ = supabase.wake.notified() => {}
                    }
                    continue;
                }
                let active = app.supabase.sync_cycle(&app).await;
                let secs = if active { ACTIVE_POLL_SECS } else { IDLE_POLL_SECS };
                let supabase = Arc::clone(&app.supabase);
                drop(app);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                    _ = supabase.wake.notified() => {}
                }
            }
        });
    }

    /// Best-effort synchronous offline marker on daemon shutdown.
    pub fn mark_offline_best_effort(&self) {
        if !self.is_available() {
            return;
        }
        let cfg = self.config();
        let Some(secret) = self.load_secret() else { return };
        if !cfg.enabled || cfg.url.is_empty() || cfg.machine_id.is_empty() {
            return;
        }
        let client = SupabaseClient::new(cfg.url, secret, Duration::from_millis(1500));
        let _ = client.upsert_rows(
            "tm_machines",
            "id",
            &[json!({
                "id": cfg.machine_id,
                "online": false,
                "last_seen_at": rfc3339_now(),
            })],
        );
    }

    /// Execute one full cycle: probe/prepare -> poll+run commands -> sync machine/runs/computer state.
    pub(crate) async fn sync_once(&self, app: &Arc<App>) -> bool {
        self.sync_cycle(app).await
    }

    async fn sync_cycle(&self, app: &Arc<App>) -> bool {
        let _guard = self.sync_lock.lock().await;
        let mut cfg = self.config();
        if cfg.ensure_identity().unwrap_or(false) {
            let _ = self.save_config(&cfg);
        }
        let Some(secret) = self.load_secret() else {
            return false;
        };
        if !cfg.enabled || cfg.url.is_empty() || cfg.publishable_key.is_empty() {
            return false;
        }

        let client = self.client_for(&cfg.url, &secret);

        // 1. Reuse recent schema verification so active command polls do not pay probe RTTs every cycle.
        let cached_bucket = {
            let slot = self.schema_verified_at.lock().unwrap();
            match *slot {
                Some((at, bucket)) if at.elapsed() < SCHEMA_PROBE_TTL => Some(bucket),
                _ => None,
            }
        };
        let (schema_ready, missing_tables, bucket_ready) = if let Some(bucket) = cached_bucket {
            (true, Vec::new(), bucket)
        } else {
            let probe_client = client.clone();
            let probe_res = tokio::task::spawn_blocking(move || probe_client.probe_and_prepare())
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            match probe_res {
                Ok((ready, missing, bucket)) => {
                    if ready {
                        *self.schema_verified_at.lock().unwrap() = Some((Instant::now(), bucket));
                    }
                    (ready, missing, bucket)
                }
                Err(err) => {
                    let msg = redact_text(&format!("{err:#}"));
                    let mut rt = self.runtime.lock().unwrap();
                    rt.online = false;
                    rt.last_error = Some(msg);
                    return false;
                }
            }
        };

        if !schema_ready {
            let mut rt = self.runtime.lock().unwrap();
            rt.online = true;
            rt.schema_ready = false;
            rt.missing_tables = missing_tables;
            rt.bucket_ready = bucket_ready;
            rt.last_error = Some("Run the Supabase setup SQL migration once to finish setup.".into());
            return false;
        }

        // 2. Pull pending phone commands and remote memories in parallel.
        let cmd_client = client.clone();
        let mid_cmds = cfg.machine_id.clone();
        let mem_client = client.clone();
        let mid_mem = cfg.machine_id.clone();
        let cmd_task = tokio::task::spawn_blocking(move || cmd_client.fetch_pending_commands(&mid_cmds));
        let mem_task = tokio::task::spawn_blocking(move || mem_client.fetch_user_memories(&mid_mem));
        let commands_res = cmd_task.await;

        let Ok(Ok(mut commands)) = commands_res else {
            let mut rt = self.runtime.lock().unwrap();
            rt.online = false;
            rt.last_error = Some("Could not read phone commands. Check relay permissions and sync again.".into());
            return false;
        };

        // A phone checking T3 can also be starting a call. Prioritize one
        // bounded batch of commands before memory sync and slow tool discovery.
        commands.sort_by_key(|cmd| !matches!(cmd.kind.as_str(), "voice.duplex" | "voice.prepare"));
        let phone_active = !commands.is_empty();
        for cmd in commands {
            let claim_client = client.clone();
            let mid_claim = cfg.machine_id.clone();
            let cid = cmd.id.clone();
            let claimed = tokio::task::spawn_blocking(move || {
                claim_client.claim_command(&cid, &mid_claim)
            })
            .await
            .unwrap_or(Ok(false))
            .unwrap_or(false);
            if !claimed {
                continue;
            }
            let clear_payload = clears_payload(&cmd.kind);
            let spoken = is_speech(&cmd.kind);
            let outcome = if matches!(cmd.kind.as_str(), "voice.duplex" | "voice.prepare") {
                let relay = client.clone();
                let machine = cfg.machine_id.clone();
                let user = cmd.user_id.clone();
                let paired = tokio::task::spawn_blocking(move || !user.is_empty() && relay.list_phones(&machine)
                    .is_ok_and(|phones| phones.iter().any(|p| p.user_id == user))).await.unwrap_or(false);
                if paired && cmd.kind == "voice.prepare" {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default().as_secs();
                    let requested = cmd.payload_json["at"].as_u64().unwrap_or_default();
                    if requested.abs_diff(now) <= 30 {
                        crate::api::duplex::prepare_next().map(|()| json!({"ok":true}))
                            .map_err(|_| "Install the PersonaPlex worker first.".to_string())
                    } else {
                        Err("Voice preparation expired.".into())
                    }
                } else if paired {
                    crate::api::duplex::start_cloud_call(&cfg.url, &cfg.publishable_key, &cmd.payload_json).await
                } else {
                    Err("Phone pairing could not be verified.".into())
                }
            } else if cmd.kind == "t3_code.auth.finish" || cmd.kind == "t3_code.auth.start" {
                let relay = client.clone();
                let machine = cfg.machine_id.clone();
                tokio::task::spawn_blocking(move || {
                    let paired = !cmd.user_id.is_empty() && relay.list_phones(&machine)
                        .is_ok_and(|phones| phones.iter().any(|p| p.user_id == cmd.user_id));
                    if !paired {
                        return Err("Phone pairing could not be verified.".to_string());
                    }
                    crate::t3_code::oauth::phone((machine, cmd.user_id), &cmd.kind, &cmd.payload_json)
                        .map_err(|e| e.to_string())
                }).await.unwrap_or_else(|_| Err("Phone sign-in interrupted.".into()))
            } else {
                execute_command(app, &cmd.kind, &cmd.payload_json).await
            };
            let finish_client = client.clone();
            let late_client = client.clone();
            let cid = cmd.id;
            let late_id = cid.clone();
            let _ = tokio::task::spawn_blocking(move || match outcome {
                Ok(val) => finish_client.finish_command(&cid, clear_payload, true, Some(redact_json_value(val)), None),
                Err(err) => finish_client.finish_command(&cid, clear_payload, false, None, Some(redact_text(&err))),
            })
            .await;
            // One late write per spoken piece: the phone has read its answer long before this.
            if spoken {
                tokio::spawn(async move {
                    tokio::time::sleep(SPEECH_KEPT).await;
                    let _ = tokio::task::spawn_blocking(move || {
                        late_client.patch_row("tm_commands", &format!("id=eq.{late_id}"), &json!({"result_json": null}))
                    })
                    .await;
                });
            }
        }

        // 2.5 Merge any remote personal user memories saved from paired devices before pushing
        if let Ok(Ok(remote_mems)) = mem_task.await {
            crate::user_memory::UserMemoryStore::global().merge_remote(remote_mems);
        }

        // 3. Collect local daemon state & push to Supabase.
        // Commands still poll every second; the expensive full-project snapshot runs less
        // often (immediately after phone activity, else 2 s active / 10 s idle).
        let previous_active = self.last_active.load(Ordering::Relaxed);
        let snapshot_gap = Duration::from_secs(if previous_active { 2 } else { 10 });
        let snapshot_due = phone_active
            || self
                .last_snapshot_at
                .lock()
                .unwrap()
                .is_none_or(|at| at.elapsed() >= snapshot_gap);
        if !snapshot_due {
            return previous_active;
        }
        *self.last_snapshot_at.lock().unwrap() = Some(Instant::now());
        let prev_hash = self.last_screen_hash.lock().unwrap().clone();
        let mut snap = collect_snapshot(app, &cfg, prev_hash.as_deref()).await;
        if !bucket_ready {
            snap.screen_upload = None;
            for field in ["screen_path", "screen_hash", "screen_updated_at"] {
                snap.computer_row[field] = Value::Null;
            }
            *self.last_screen_hash.lock().unwrap() = None;
        }
        let has_active = snap.has_active_work;
        let uploaded_hash = snap.screen_upload.as_ref().map(|(hash, _, _)| hash.clone());

        let cache = self.push_cache.lock().unwrap().clone();
        let push_client = client.clone();
        let mid_push = cfg.machine_id.clone();
        let push_task = tokio::task::spawn_blocking(move || {
            push_client.push_snapshot(&mid_push, snap, cache)
        });
        let skip_phones = self
            .last_phones_at
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < PHONES_REFRESH_TTL);
        let phones_task = if skip_phones {
            None
        } else {
            let list_client = client;
            let mid_list = cfg.machine_id.clone();
            Some(tokio::task::spawn_blocking(move || list_client.list_phones(&mid_list)))
        };
        let push_res = push_task
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
        let phones = match phones_task {
            Some(task) => Some(task.await),
            None => None,
        };

        let mut rt = self.runtime.lock().unwrap();
        rt.schema_ready = true;
        rt.missing_tables.clear();
        rt.bucket_ready = bucket_ready;
        if let Some(Ok(Ok(phones))) = phones {
            rt.paired_phones = phones;
            *self.last_phones_at.lock().unwrap() = Some(Instant::now());
        }
        match push_res {
            Ok(next_cache) => {
                *self.push_cache.lock().unwrap() = next_cache;
                self.last_active.store(has_active, Ordering::Relaxed);
                rt.online = true;
                if let Some(hash) = uploaded_hash {
                    *self.last_screen_hash.lock().unwrap() = Some(hash);
                }
                rt.last_sync_at = Some(rfc3339_now());
                rt.last_error = None;
            }
            Err(err) => {
                *self.schema_verified_at.lock().unwrap() = None;
                rt.online = false;
                rt.last_error = Some(redact_text(&format!("{err:#}")));
            }
        }
        has_active || phone_active
    }

    /// Provision a new paired phone user + one-time pairing offer in Supabase.
    pub async fn pair_phone(
        &self,
        label: &str,
        ttl_secs: u64,
    ) -> anyhow::Result<PairPhoneResult> {
        let _guard = self.sync_lock.lock().await;
        let mut cfg = self.config();
        cfg.ensure_identity()?;
        let state = self.runtime.lock().unwrap().clone();
        if !cfg.enabled || !state.online || !state.schema_ready || state.last_error.is_some() {
            bail!("Connect and sync the relay before pairing a phone.");
        }
        if cfg.url.is_empty() || cfg.publishable_key.is_empty() {
            bail!("Configure Supabase URL and Publishable Key first");
        }
        let secret = self
            .load_secret()
            .context("Save your Supabase Secret Key before pairing a phone")?;

        let phone_id = format!("ph-{}", random_hex(6)?);
        let clean_label: String = label
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect();
        let clean_label = if clean_label.trim().is_empty() {
            "Phone".to_string()
        } else {
            clean_label.trim().to_string()
        };
        let code = random_hex(16)?.to_ascii_uppercase();
        let email = format!("{phone_id}@device.taskmaster.local");
        let password = random_hex(20)?;
        let expires_at = rfc3339_after(Duration::from_secs(ttl_secs.clamp(60, 86_400)));

        let client = SupabaseClient::new(cfg.url.clone(), secret, HTTP_TIMEOUT);
        let cfg_clone = cfg.clone();
        let phone_id_clone = phone_id.clone();
        let label_clone = clean_label.clone();
        let email_clone = email.clone();
        let password_clone = password.clone();
        let code_hash = hash_pairing_code(&code);
        let expires_clone = expires_at.clone();

        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let (schema_ready, missing, _) = client.probe_and_prepare()?;
            if !schema_ready {
                bail!(
                    "Supabase tables are not created yet (missing: {}). Run the setup SQL first.",
                    missing.join(", ")
                );
            }
            client.upsert_rows(
                "tm_machines",
                "id",
                &[json!({
                    "id": cfg_clone.machine_id,
                    "name": cfg_clone.machine_name,
                    "hostname": detect_machine_name(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "online": true,
                    "last_seen_at": rfc3339_now(),
                })],
            )?;
            let user_id = client.create_phone_user(
                &email_clone,
                &password_clone,
                json!({
                    "machine_id": cfg_clone.machine_id,
                    "phone_id": phone_id_clone,
                    "label": label_clone,
                }),
            )?;
            client.upsert_rows(
                "tm_paired_phones",
                "id",
                &[json!({
                    "id": phone_id_clone,
                    "machine_id": cfg_clone.machine_id,
                    "user_id": user_id,
                    "label": label_clone,
                    "created_at": rfc3339_now(),
                    // Inactive until the account redeems its offer.
                    "revoked_at": rfc3339_now(),
                })],
            )?;
            client.upsert_rows(
                "tm_pairing_offers",
                "code_hash",
                &[json!({
                    "code_hash": code_hash,
                    "intended_user_id": user_id,
                    "machine_id": cfg_clone.machine_id,
                    "label": label_clone,
                    "expires_at": expires_clone,
                })],
            )?;
            Ok(())
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))??;

        let payload = json!({
            "v": 1,
            "url": cfg.url,
            "anonKey": cfg.publishable_key,
            "machineId": cfg.machine_id,
            "machineName": cfg.machine_name,
            "email": email,
            "password": password,
            "code": code,
        });
        let pair_payload_b64 = BASE64_URL.encode(serde_json::to_vec(&payload)?);
        let pair_fragment = format!("#pair={pair_payload_b64}");

        // Refresh paired phone cache immediately
        if let Some(secret) = self.load_secret() {
            let list_client = SupabaseClient::new(cfg.url.clone(), secret, HTTP_TIMEOUT);
            let mid = cfg.machine_id.clone();
            if let Ok(Ok(phones)) =
                tokio::task::spawn_blocking(move || list_client.list_phones(&mid)).await
            {
                self.runtime.lock().unwrap().paired_phones = phones;
                *self.last_phones_at.lock().unwrap() = Some(Instant::now());
            }
        }

        Ok(PairPhoneResult {
            phone_id,
            label: clean_label,
            machine_id: cfg.machine_id,
            machine_name: cfg.machine_name,
            code,
            expires_at,
            supabase_url: cfg.url,
            publishable_key: cfg.publishable_key,
            email,
            password,
            pair_payload_b64,
            pair_fragment,
        })
    }

    /// Revoke a paired phone immediately in both RLS table and Supabase Auth.
    pub async fn revoke_phone(&self, phone_id: &str) -> anyhow::Result<bool> {
        let _guard = self.sync_lock.lock().await;
        let phone_id = phone_id.trim();
        if phone_id.is_empty() || !phone_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            bail!("Invalid phone id");
        }
        let cfg = self.config();
        let secret = self
            .load_secret()
            .context("Supabase secret key is not configured")?;
        if cfg.url.is_empty() || cfg.machine_id.is_empty() {
            bail!("Supabase is not configured");
        }
        let client = SupabaseClient::new(cfg.url.clone(), secret, HTTP_TIMEOUT);
        let mid = cfg.machine_id.clone();
        let pid = phone_id.to_string();
        let found = tokio::task::spawn_blocking(move || client.revoke_phone(&mid, &pid))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))??;
        if found {
            let mut rt = self.runtime.lock().unwrap();
            rt.paired_phones.retain(|p| p.id != phone_id);
        }
        Ok(found)
    }
}

#[derive(Clone)]
struct SupabaseClient {
    base: String,
    secret: String,
    agent: ureq::Agent,
}

impl SupabaseClient {
    fn new(base: String, secret: String, timeout: Duration) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            secret,
            agent: ureq::AgentBuilder::new().redirects(0).timeout(timeout).build(),
        }
    }

    fn req(&self, method: &str, path: &str) -> ureq::Request {
        let url = format!("{}{path}", self.base);
        self.agent
            .request(method, &url)
            .set("apikey", &self.secret)
            .set("authorization", &format!("Bearer {}", self.secret))
            .set("user-agent", "taskmaster-daemon")
    }

    fn call_json(&self, req: ureq::Request, body: Option<&Value>) -> anyhow::Result<Value> {
        let resp = match body {
            Some(v) => req.set("content-type", "application/json").send_json(v.clone()),
            None => req.call(),
        };
        match resp {
            Ok(r) => {
                if !(200..300).contains(&r.status()) { bail!("Unexpected relay redirect."); }
                let text = r.into_string().context("Could not read relay response")?;
                if text.trim().is_empty() {
                    Ok(Value::Null)
                } else {
                    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
                }
            }
            Err(ureq::Error::Status(code, r)) => {
                let msg = r.into_string().unwrap_or_default();
                bail!("{}", redact_text(&format!("HTTP {code}: {msg}")));
            }
            Err(e) => bail!("{}", redact_text(&format!("network error: {e}"))),
        }
    }

    fn probe_and_prepare(&self) -> anyhow::Result<(bool, Vec<String>, bool)> {
        let doc = self.call_json(self.req("GET", "/rest/v1/"), None)?;
        let paths = doc
            .get("paths")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut missing = Vec::new();
        for table in REQUIRED_TABLES {
            let key = format!("/{table}");
            if !paths.contains_key(&key) {
                missing.push((*table).to_string());
            }
        }
        if doc.pointer("/definitions/tm_pairing_offers/properties/intended_user_id").is_none() {
            missing.push("tm_pairing_offers.intended_user_id".into());
        }
        let schema_ready = missing.is_empty();
        let bucket_ready = self.ensure_bucket().is_ok();
        Ok((schema_ready, missing, bucket_ready))
    }

    fn ensure_bucket(&self) -> anyhow::Result<()> {
        let path = format!("/storage/v1/bucket/{SCREENS_BUCKET}");
        match self.req("GET", &path).call() {
            Ok(r) if r.status() == 200 => {
                let bucket: Value = serde_json::from_str(&r.into_string()?)?;
                if bucket["public"] != false {
                    bail!("Screen storage must be private");
                }
                Ok(())
            }
            Ok(_) => bail!("Unexpected bucket response"),
            Err(ureq::Error::Status(400 | 404, _)) => {
                let body = json!({
                    "id": SCREENS_BUCKET,
                    "name": SCREENS_BUCKET,
                    "public": false,
                    "file_size_limit": 10_485_760,
                    "allowed_mime_types": ["image/png", "image/jpeg", "image/webp"],
                });
                let _ = self.call_json(self.req("POST", "/storage/v1/bucket"), Some(&body))?;
                Ok(())
            }
            Err(e) => bail!("{}", redact_text(&format!("bucket check failed: {e}"))),
        }
    }

    // A slow preview must never overwrite or delete the final reply. Normal
    // snapshot sync upserts the same key with via=typed on completion.
    fn publish_preview(&self, machine: &str, session: &str, bot: &str, text: &str, first: bool, finished: bool) -> anyhow::Result<()> {
        let key = format!("{session}:reply");
        if first {
            let req = self.req("POST", "/rest/v1/tm_bot_messages?on_conflict=machine_id,message_key")
                .set("prefer", "resolution=ignore-duplicates,return=minimal");
            self.call_json(req, Some(&json!({
                "machine_id": machine, "message_key": key, "bot_id": bot, "session_id": session,
                "role": "assistant", "text": redact_text(text), "via": "local-stream",
            })))?;
        } else {
            let filter = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("machine_id", &format!("eq.{machine}"))
                .append_pair("message_key", &format!("eq.{key}"))
                .append_pair("via", "eq.local-stream").finish();
            let path = format!("/rest/v1/tm_bot_messages?{filter}");
            if finished {
                self.call_json(self.req("DELETE", &path), None)?;
            } else {
                self.call_json(self.req("PATCH", &path), Some(&json!({"text": redact_text(text)})))?;
            }
        }
        Ok(())
    }

    fn upsert_rows(&self, table: &str, conflict: &str, rows: &[Value]) -> anyhow::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let path = format!("/rest/v1/{table}?on_conflict={conflict}");
        let req = self
            .req("POST", &path)
            .set("prefer", "resolution=merge-duplicates,return=minimal");
        let _ = self.call_json(req, Some(&Value::Array(rows.to_vec())))?;
        Ok(())
    }

    fn upload_screen(&self, object_path: &str, mime: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let path = format!("/storage/v1/object/{SCREENS_BUCKET}/{object_path}");
        match self
            .req("POST", &path)
            .set("content-type", mime)
            .set("x-upsert", "true")
            .send_bytes(bytes)
        {
            Ok(r) if (200..300).contains(&r.status()) => Ok(()),
            Ok(_) => bail!("Unexpected screen upload response"),
            Err(ureq::Error::Status(code, r)) => {
                let msg = r.into_string().unwrap_or_default();
                bail!("{}", redact_text(&format!("screen upload HTTP {code}: {msg}")));
            }
            Err(e) => bail!("{}", redact_text(&format!("screen upload error: {e}"))),
        }
    }

    fn create_phone_user(
        &self,
        email: &str,
        password: &str,
        metadata: Value,
    ) -> anyhow::Result<String> {
        let body = json!({
            "email": email,
            "password": password,
            "email_confirm": true,
            "user_metadata": metadata,
        });
        let created = self.call_json(self.req("POST", "/auth/v1/admin/users"), Some(&body))?;
        let id = created["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("Supabase Auth did not return user id")?;
        Ok(id.to_string())
    }

    fn list_phones(&self, machine_id: &str) -> anyhow::Result<Vec<SupabasePhone>> {
        let path = format!(
            "/rest/v1/tm_paired_phones?machine_id=eq.{machine_id}&revoked_at=is.null&select=id,label,user_id,created_at,last_seen_at&order=created_at.desc"
        );
        let value = self.call_json(self.req("GET", &path), None)?;
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    fn revoke_phone(&self, machine_id: &str, phone_id: &str) -> anyhow::Result<bool> {
        let query = format!(
            "/rest/v1/tm_paired_phones?id=eq.{phone_id}&machine_id=eq.{machine_id}&revoked_at=is.null&select=id,user_id"
        );
        let found = self.call_json(self.req("GET", &query), None)?;
        let Some(first) = found.as_array().and_then(|arr| arr.first()) else {
            return Ok(false);
        };
        let user_id = first["user_id"].as_str().unwrap_or_default().to_string();
        let patch_path = format!(
            "/rest/v1/tm_paired_phones?id=eq.{phone_id}&machine_id=eq.{machine_id}"
        );
        let _ = self.call_json(
            self.req("PATCH", &patch_path),
            Some(&json!({ "revoked_at": rfc3339_now() })),
        )?;
        if !user_id.is_empty() {
            let del_path = format!("/auth/v1/admin/users/{user_id}");
            let _ = self.call_json(self.req("DELETE", &del_path), None);
        }
        Ok(true)
    }

    fn fetch_user_memories(&self, machine_id: &str) -> anyhow::Result<Vec<crate::user_memory::UserMemory>> {
        let path = format!(
            "/rest/v1/tm_user_memories?machine_id=eq.{machine_id}&select=memory_id,category,content,pinned,importance,source,created_at,updated_at"
        );
        let value = self.call_json(self.req("GET", &path), None)?;
        let rows = value.as_array().cloned().unwrap_or_default();
        let out = rows
            .into_iter()
            .filter_map(|r| {
                let id = r["memory_id"].as_str()?.to_string();
                let content = r["content"].as_str()?.to_string();
                Some(crate::user_memory::UserMemory {
                    id,
                    category: r["category"].as_str().unwrap_or("fact").to_string(),
                    content,
                    pinned: r["pinned"].as_bool().unwrap_or(false),
                    importance: r["importance"].as_u64().unwrap_or(3).clamp(1, 5) as u8,
                    source: r["source"].as_str().unwrap_or("supabase").to_string(),
                    created_at: r["created_at"].as_str().unwrap_or_default().to_string(),
                    updated_at: r["updated_at"].as_str().unwrap_or_default().to_string(),
                })
            })
            .collect();
        Ok(out)
    }

    fn fetch_pending_commands(&self, machine_id: &str) -> anyhow::Result<Vec<SupabaseCommand>> {
        let path = format!(
            "/rest/v1/tm_commands?machine_id=eq.{machine_id}&status=eq.pending&select=id,user_id,kind,payload_json&order=created_at.asc&limit=10"
        );
        let value = self.call_json(self.req("GET", &path), None)?;
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    fn claim_command(&self, cmd_id: &str, machine_id: &str) -> anyhow::Result<bool> {
        let path = format!(
            "/rest/v1/tm_commands?id=eq.{cmd_id}&machine_id=eq.{machine_id}&status=eq.pending"
        );
        let res = self.call_json(
            self.req("PATCH", &path).set("prefer", "return=representation"),
            Some(&json!({ "status": "running", "started_at": rfc3339_now() })),
        )?;
        Ok(res.as_array().is_some_and(|arr| !arr.is_empty()))
    }

    fn finish_command(
        &self,
        cmd_id: &str,
        clear_payload: bool,
        ok: bool,
        result: Option<Value>,
        error: Option<String>,
    ) -> anyhow::Result<()> {
        let path = format!("/rest/v1/tm_commands?id=eq.{cmd_id}");
        let mut body = json!({
            "status": if ok { "done" } else { "failed" },
            "result_json": result,
            "error": error,
            "completed_at": rfc3339_now(),
        });
        if clear_payload { body["payload_json"] = json!({}); }
        let _ = self.call_json(self.req("PATCH", &path), Some(&body))?;
        Ok(())
    }

    fn patch_row(&self, table: &str, filter: &str, body: &Value) -> anyhow::Result<bool> {
        let path = format!("/rest/v1/{table}?{filter}");
        let res = self.call_json(
            self.req("PATCH", &path).set("prefer", "return=representation"),
            Some(body),
        )?;
        Ok(res.as_array().is_some_and(|arr| !arr.is_empty()))
    }

    fn upsert_computer_row(&self, row: &Value) -> anyhow::Result<()> {
        if let Err(err) = self.upsert_rows(
            "tm_computer_state",
            "machine_id",
            std::slice::from_ref(row),
        ) {
            // Backward-compatible fallback if migration 003 hasn't been applied to Supabase yet.
            let msg = format!("{err:#}");
            if msg.contains("chrome_extension_json")
                || msg.contains("capabilities_json")
                || msg.contains("PGRST204")
            {
                let mut legacy = row.clone();
                if let Some(obj) = legacy.as_object_mut() {
                    obj.remove("chrome_extension_json");
                    obj.remove("capabilities_json");
                }
                self.upsert_rows("tm_computer_state", "machine_id", &[legacy])?;
            } else {
                return Err(err);
            }
        }
        Ok(())
    }

    fn push_snapshot(
        &self,
        machine_id: &str,
        snap: SnapshotPayload,
        cache: SyncPushCache,
    ) -> anyhow::Result<SyncPushCache> {
        if let Some((_, ref mime, ref bytes)) = snap.screen_upload {
            let obj = format!("{machine_id}/computer/latest");
            self.upload_screen(&obj, mime, bytes)?;
        }
        let refresh_freshness = cache
            .freshness_refreshed_at
            .is_none_or(|at| at.elapsed() >= FRESHNESS_REFRESH_TTL);
        let plan = build_push_plan(&snap, &cache, refresh_freshness);
        let now = rfc3339_now();

        if let Some(row) = plan.machine_upsert {
            self.upsert_rows("tm_machines", "id", &[row])?;
        } else if plan.machine_touch
            && !self.patch_row(
                "tm_machines",
                &format!("id=eq.{machine_id}"),
                &json!({ "last_seen_at": now }),
            )?
        {
            self.upsert_rows("tm_machines", "id", &[snap.machine_row])?;
        }

        if !plan.run_upserts.is_empty() {
            self.upsert_rows("tm_runs", "machine_id,run_id", &plan.run_upserts)?;
        }
        if plan.delete_runs {
            self.sync_deleted_runs(machine_id, &snap.run_ids);
        }

        if let Some(row) = plan.computer_upsert {
            self.upsert_computer_row(&row)?;
        } else if plan.computer_touch
            && !self.patch_row(
                "tm_computer_state",
                &format!("machine_id=eq.{machine_id}"),
                &json!({ "updated_at": now }),
            )?
        {
            self.upsert_computer_row(&snap.computer_row)?;
        }

        if plan.delete_interactions {
            let active_ids: Vec<String> = snap
                .interactions
                .iter()
                .filter_map(|v| v["interaction_id"].as_str().map(str::to_string))
                .collect();
            self.sync_deleted_interactions(machine_id, &active_ids);
        }
        if !plan.interaction_upserts.is_empty() {
            self.upsert_rows(
                "tm_interactions",
                "machine_id,interaction_id",
                &plan.interaction_upserts,
            )?;
        }

        if plan.delete_memories {
            self.sync_deleted_memories(machine_id, &snap.memory_ids);
        }
        if !plan.memory_upserts.is_empty() {
            self.upsert_rows(
                "tm_user_memories",
                "machine_id,memory_id",
                &plan.memory_upserts,
            )?;
        }

        if !plan.cloud_state_upserts.is_empty() {
            self.upsert_rows("tm_cloud_state", "machine_id,namespace", &plan.cloud_state_upserts)?;
        }
        if plan.bots_touch {
            let touched = self.patch_row(
                "tm_cloud_state",
                &format!("machine_id=eq.{machine_id}&namespace=eq.bots"),
                &json!({ "updated_at": now }),
            )?;
            if !touched
                && let Some(row) = snap
                    .cloud_state_rows
                    .iter()
                    .find(|r| r["namespace"].as_str() == Some("bots"))
            {
                self.upsert_rows(
                    "tm_cloud_state",
                    "machine_id,namespace",
                    std::slice::from_ref(row),
                )?;
            }
        }

        if !plan.bot_message_upserts.is_empty() {
            let _ = self.upsert_rows(
                "tm_bot_messages",
                "machine_id,message_key",
                &plan.bot_message_upserts,
            );
        }
        Ok(plan.next_cache)
    }

    fn sync_deleted_memories(&self, machine_id: &str, keep_ids: &[String]) {
        let path = if keep_ids.is_empty() {
            format!("/rest/v1/tm_user_memories?machine_id=eq.{machine_id}")
        } else {
            let list = keep_ids
                .iter()
                .map(|s| format!("\"{}\"", s.replace('"', "")))
                .collect::<Vec<_>>()
                .join(",");
            format!("/rest/v1/tm_user_memories?machine_id=eq.{machine_id}&memory_id=not.in.({list})")
        };
        let _ = self.call_json(self.req("DELETE", &path), None);
    }

    fn sync_deleted_runs(&self, machine_id: &str, keep_ids: &[String]) {
        let path = if keep_ids.is_empty() {
            format!("/rest/v1/tm_runs?machine_id=eq.{machine_id}")
        } else {
            let list = keep_ids
                .iter()
                .map(|s| format!("\"{}\"", s.replace('"', "")))
                .collect::<Vec<_>>()
                .join(",");
            format!("/rest/v1/tm_runs?machine_id=eq.{machine_id}&run_id=not.in.({list})")
        };
        let _ = self.call_json(self.req("DELETE", &path), None);
    }

    fn sync_deleted_interactions(&self, machine_id: &str, keep_ids: &[String]) {
        let path = if keep_ids.is_empty() {
            format!("/rest/v1/tm_interactions?machine_id=eq.{machine_id}")
        } else {
            let list = keep_ids
                .iter()
                .map(|s| format!("\"{}\"", s.replace('"', "")))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "/rest/v1/tm_interactions?machine_id=eq.{machine_id}&interaction_id=not.in.({list})"
            )
        };
        let _ = self.call_json(self.req("DELETE", &path), None);
    }
}

fn digest_value(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn digest_without(mut value: Value, ignored: &[&str]) -> String {
    if let Some(obj) = value.as_object_mut() {
        for key in ignored {
            obj.remove(*key);
        }
    }
    digest_value(&value)
}

/// Compare the freshly collected snapshot with the last successful push.
/// Only changed rows are uploaded; unchanged freshness timestamps are touched separately.
fn build_push_plan(
    snap: &SnapshotPayload,
    prev: &SyncPushCache,
    refresh_freshness: bool,
) -> SnapshotPushPlan {
    let mut plan = SnapshotPushPlan::default();
    let mut next = SyncPushCache::default();

    let machine_hash = digest_without(snap.machine_row.clone(), &["last_seen_at"]);
    if prev.machine_hash.as_deref() != Some(machine_hash.as_str()) {
        plan.machine_upsert = Some(snap.machine_row.clone());
    } else if refresh_freshness {
        plan.machine_touch = true;
    }
    next.machine_hash = Some(machine_hash);

    let computer_hash = digest_without(
        snap.computer_row.clone(),
        &["updated_at", "screen_updated_at"],
    );
    if prev.computer_hash.as_deref() != Some(computer_hash.as_str()) {
        plan.computer_upsert = Some(snap.computer_row.clone());
    } else if refresh_freshness {
        plan.computer_touch = true;
    }
    next.computer_hash = Some(computer_hash);

    let mut run_ids = Vec::with_capacity(snap.run_rows.len());
    for row in &snap.run_rows {
        let Some(id) = row["run_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        run_ids.push(id.to_string());
        let hash = digest_without(row.clone(), &["updated_at"]);
        if prev.run_hashes.get(id).map(String::as_str) != Some(hash.as_str()) {
            plan.run_upserts.push(row.clone());
        }
        next.run_hashes.insert(id.to_string(), hash);
    }
    run_ids.sort();
    run_ids.dedup();
    plan.delete_runs = prev.run_ids.as_deref() != Some(run_ids.as_slice());
    next.run_ids = Some(run_ids);

    let mut interaction_ids = Vec::with_capacity(snap.interactions.len());
    for row in &snap.interactions {
        let Some(id) = row["interaction_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        interaction_ids.push(id.to_string());
        let hash = digest_value(row);
        if prev.interaction_hashes.get(id).map(String::as_str) != Some(hash.as_str()) {
            plan.interaction_upserts.push(row.clone());
        }
        next.interaction_hashes.insert(id.to_string(), hash);
    }
    interaction_ids.sort();
    interaction_ids.dedup();
    plan.delete_interactions =
        prev.interaction_ids.as_deref() != Some(interaction_ids.as_slice());
    next.interaction_ids = Some(interaction_ids);

    let mut memory_ids = Vec::with_capacity(snap.memory_rows.len());
    for row in &snap.memory_rows {
        let Some(id) = row["memory_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        memory_ids.push(id.to_string());
        let hash = digest_value(row);
        if prev.memory_hashes.get(id).map(String::as_str) != Some(hash.as_str()) {
            plan.memory_upserts.push(row.clone());
        }
        next.memory_hashes.insert(id.to_string(), hash);
    }
    memory_ids.sort();
    memory_ids.dedup();
    plan.delete_memories = prev.memory_ids.as_deref() != Some(memory_ids.as_slice());
    next.memory_ids = Some(memory_ids);

    for row in &snap.cloud_state_rows {
        let Some(namespace) = row["namespace"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let hash = row.get("state_json").map(digest_value).unwrap_or_default();
        if prev.cloud_state_hashes.get(namespace).map(String::as_str) != Some(hash.as_str()) {
            plan.cloud_state_upserts.push(row.clone());
        } else if namespace == "bots" && refresh_freshness {
            plan.bots_touch = true;
        }
        next.cloud_state_hashes.insert(namespace.to_string(), hash);
    }

    for row in &snap.bot_message_rows {
        let Some(key) = row["message_key"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let hash = digest_value(row);
        if prev.bot_message_hashes.get(key).map(String::as_str) != Some(hash.as_str()) {
            plan.bot_message_upserts.push(row.clone());
        }
        next.bot_message_hashes.insert(key.to_string(), hash);
    }

    next.freshness_refreshed_at = if refresh_freshness {
        Some(Instant::now())
    } else {
        prev.freshness_refreshed_at
    };
    plan.next_cache = next;
    plan
}

/// Relay snapshots and live status both carry desktop capabilities plus the Chrome Extension
/// status object. Keep the extension flags aligned with that object so phone clients see the
/// same values whichever transport they use.
fn normalize_relay_computer_capabilities(
    mut capabilities: Value,
    chrome_extension: &crate::chrome_extension::ExtensionStatus,
) -> Value {
    if let Some(obj) = capabilities.as_object_mut() {
        obj.insert("chrome_extension_connected".into(), json!(chrome_extension.connected));
        obj.insert("chrome_extension_paused".into(), json!(chrome_extension.paused));
        obj.insert("chrome_extension_tabs".into(), json!(chrome_extension.tab_count));
    }
    capabilities
}

async fn collect_snapshot(
    app: &Arc<App>,
    cfg: &SupabaseConfig,
    prev_screen_hash: Option<&str>,
) -> SnapshotPayload {
    let project_path = app.project();
    let project_name = project_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    // Runs (active + top 12 most recent)
    let listed = body_of(
        crate::api::list_runs(State(app.clone()), Query(crate::api::RunsQuery::default()), axum::http::HeaderMap::new()).await,
    )
    .await
    .unwrap_or_else(|_| json!({ "runs": [] }));
    let mut runs = listed["runs"].as_array().cloned().unwrap_or_default();
    runs.sort_by(|a, b| {
        b["active"]
            .as_bool()
            .unwrap_or(false)
            .cmp(&a["active"].as_bool().unwrap_or(false))
            .then_with(|| b["last_at"].as_str().unwrap_or("").cmp(a["last_at"].as_str().unwrap_or("")))
    });
    let runs: Vec<Value> = runs.into_iter().take(12).collect();

    let mut run_rows = Vec::with_capacity(runs.len());
    let mut run_ids = Vec::with_capacity(runs.len());
    let mut any_run_active = false;
    for r in runs {
        let run_id = r["id"].as_str().unwrap_or_default().to_string();
        if run_id.is_empty() {
            continue;
        }
        run_ids.push(run_id.clone());
        let active = r["active"].as_bool().unwrap_or(false);
        let pending_approvals = r["pending_approvals"].as_u64().unwrap_or(0);
        let phase = r["phase"].as_str().unwrap_or_default().to_string();
        if active || pending_approvals > 0 || phase == "awaiting_approval" {
            any_run_active = true;
        }
        let detail = body_of(crate::api::show_run(State(app.clone()), UrlPath(run_id.clone())).await)
            .await
            .unwrap_or_else(|_| r.clone());
        run_rows.push(json!({
            "machine_id": cfg.machine_id,
            "run_id": run_id,
            "project": project_name,
            "phase": phase,
            "active": active,
            "title": r["title"].as_str().unwrap_or_default(),
            "prompt": detail["prompt"].as_str().or_else(|| r["prompt_head"].as_str()).unwrap_or_default(),
            "error": r["error"],
            "spent_usd": r["spent"]["cost_usd"].as_f64().unwrap_or(0.0),
            "pending_approvals": pending_approvals,
            "summary_json": r,
            "detail_json": detail,
            "updated_at": rfc3339_now(),
        }));
    }

    // Computer capabilities, sessions & conditional screen preview upload
    let comp_caps = body_of(crate::api::ops::computer_status(State(app.clone()), axum::http::HeaderMap::new()).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let comp_enabled = comp_caps["enabled"].as_bool().unwrap_or(false);
    let comp_mode = comp_caps["mode"].as_str().unwrap_or("host").to_string();
    let summaries = app.computer_team.list();
    let mut active_session_id: Option<String> = None;
    let mut sessions_detail = Vec::new();
    let mut full_sessions: Vec<crate::computer_team::ComputerSession> = Vec::new();
    let mut comp_working = false;
    let mut interactions: Vec<Value> = Vec::new();
    let mut seen_interactions: HashSet<String> = HashSet::new();

    for sum in summaries.iter().take(10) {
        if let Some(full) = app.computer_team.get_relay(&sum.id) {
            if matches!(full.status.as_str(), "running" | "needs_human" | "waiting_human") {
                comp_working = true;
                if active_session_id.is_none() {
                    active_session_id = Some(full.id.clone());
                }
            }
            if matches!(full.status.as_str(), "needs_human" | "waiting_human")
                && let Some(ref handoff) = full.handoff
            {
                let iid = format!("handoff:{}", full.id);
                if seen_interactions.insert(iid.clone()) {
                    interactions.push(json!({
                        "machine_id": cfg.machine_id,
                        "interaction_id": iid,
                        "kind": "computer_handoff",
                        "title": format!("Computer needs input · {}", handoff.category),
                        "message": handoff.reason,
                        "source_id": full.id,
                        "payload_json": json!(handoff),
                    }));
                }
            }
            sessions_detail.push(json!(&full));
            full_sessions.push(full);
        }
    }

    // Pending approvals across all concurrently active projects
    for ctx in app.all_ctxs() {
        let proj_path = ctx.path.to_string_lossy().to_string();
        let proj_name = ctx
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        for mut apr in ctx.live.approvals.list(None) {
            let aid = apr["id"].as_str().unwrap_or_default().to_string();
            if aid.is_empty() {
                continue;
            }
            if let Some(obj) = apr.as_object_mut() {
                obj.insert("project".into(), json!(proj_path));
                obj.insert("project_name".into(), json!(proj_name));
            }
            let iid = format!("approval:{aid}");
            if seen_interactions.insert(iid.clone()) {
                interactions.push(json!({
                    "machine_id": cfg.machine_id,
                    "interaction_id": iid,
                    "kind": "approval",
                    "title": format!("Approve tool · {}", apr["tool"].as_str().unwrap_or("action")),
                    "message": apr["reason"].as_str().unwrap_or("Approval requested"),
                    "source_id": aid,
                    "payload_json": apr,
                }));
            }
        }
    }

    // Pending broker interactions
    for intr in crate::agent_tools::InteractionBroker::global().pending(None) {
        let iid = format!("broker:{}", intr.id);
        if seen_interactions.insert(iid.clone()) {
            interactions.push(json!({
                "machine_id": cfg.machine_id,
                "interaction_id": iid,
                "kind": "interaction",
                "title": format!("Agent input · {}", intr.kind),
                "message": intr.prompt,
                "source_id": intr.id,
                "payload_json": json!(intr),
            }));
        }
    }

    // In Virtual Computer mode, live frames come from the isolated Xvfb display.
    // In Host mode, NEVER poll the user's real screen every 2s in the background —
    // only relay frames already captured by an active agent/user action.
    // The computer of the bot working now, else the main bot's if that is on.
    let screen_of = match app.computer_team.working_target() {
        Some(target) => target,
        None => crate::virtual_desktop::legacy_default_target(),
    };
    let in_virtual = screen_of.active_display().is_some();
    let mut screen_upload: Option<(String, String, Vec<u8>)> = None;
    let mut next_hash = prev_screen_hash.map(str::to_string);
    if in_virtual {
        let prev = prev_screen_hash.map(str::to_string);
        if let Ok(Ok(preview)) = tokio::task::spawn_blocking(move || {
            // Only looking: the bot's own idea of its screen stays as it was.
            crate::virtual_desktop::with_target_sync(screen_of, || crate::computer_use::watch_frame(prev.as_deref()))
        })
        .await
        {
            next_hash = Some(preview.hash.clone());
            if !preview.unchanged
                && let Some(b64) = preview.data
                && let Ok(bytes) = BASE64_STD.decode(b64.as_bytes())
            {
                screen_upload = Some((preview.hash, preview.mime, bytes));
            }
        }
    } else if comp_working {
        let prev = prev_screen_hash.map(str::to_string);
        if let Ok(Some(preview)) = tokio::task::spawn_blocking(move || {
            crate::virtual_desktop::with_target_sync(screen_of, || crate::computer_use::cached_screen_preview(prev.as_deref()))
        })
        .await
        {
            next_hash = Some(preview.hash.clone());
            if !preview.unchanged
                && let Some(b64) = preview.data
                && let Ok(bytes) = BASE64_STD.decode(b64.as_bytes())
            {
                screen_upload = Some((preview.hash, preview.mime, bytes));
            }
        }
    }

    let screen_path = next_hash
        .as_ref()
        .map(|_| format!("{}/computer/latest", cfg.machine_id));
    // Reuse the desktop status returned above instead of probing the desktop twice, so the
    // relay row and cloud snapshot carry the exact desktop fields (bot_desktop, backends,
    // display_scale, virtual desktop availability/hints and Chrome flags).
    let ext_state_snap = crate::chrome_extension::ChromeExtensionHub::global().status();
    let comp_caps_snap = normalize_relay_computer_capabilities(comp_caps, &ext_state_snap);
    let computer_row = json!({
        "machine_id": cfg.machine_id,
        "enabled": comp_enabled,
        "mode": comp_mode,
        "active_session_id": active_session_id,
        "screen_path": screen_path,
        "screen_hash": next_hash,
        "screen_updated_at": screen_upload.as_ref().map(|_| rfc3339_now()),
        "sessions_json": Value::Array(sessions_detail),
        "chrome_extension_json": ext_state_snap,
        "capabilities_json": comp_caps_snap,
        "updated_at": rfc3339_now(),
    });

    let memories = crate::user_memory::UserMemoryStore::global().list(None, None);
    let memory_ids: Vec<String> = memories.iter().map(|m| m.id.clone()).collect();
    let memory_rows: Vec<Value> = memories
        .iter()
        .map(|m| {
            json!({
                "machine_id": cfg.machine_id,
                "memory_id": m.id,
                "category": m.category,
                "content": m.content,
                "pinned": m.pinned,
                "importance": m.importance,
                "source": m.source,
                "created_at": m.created_at,
                "updated_at": m.updated_at,
            })
        })
        .collect();

    let usage_data = body_of(crate::api::provider_usage(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let spend_data = body_of(
        crate::api::ops::monthly_spend(State(app.clone()), Query(std::collections::HashMap::new()))
            .await,
    )
    .await
    .unwrap_or_else(|_| json!({}));
    let notifs_data = body_of(crate::api::ops::get_notifications_feed(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let routines_data = sanitize_routines_for_relay(
        body_of(crate::api::ops::list_computer_routines(axum::http::HeaderMap::new()).await)
            .await
            .unwrap_or_else(|_| json!({})),
    );
    let schedules_data = body_of(crate::api::ops::list_schedules(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let comp_settings_data = body_of(crate::api::ops::get_computer_settings().await)
        .await
        .unwrap_or_else(|_| json!({}));
    let exported_settings = body_of(crate::api::desk::export_settings(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let skills_data = body_of(crate::api::skills::list(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let errorography_data = body_of(crate::api::errorography(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let scorecard_data = body_of(crate::api::scorecard(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let runners_data = body_of(crate::api::ops::list_runners(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));
    let envs_data = body_of(crate::api::ops::list_environments(State(app.clone())).await)
        .await
        .unwrap_or_else(|_| json!({}));

    let swarm_boards: Value = json!(
        run_ids
            .iter()
            .filter_map(|rid| {
                let b = crate::swarm::load_board(&project_path, rid);
                if b.title.is_none() && b.workers.is_empty() && b.posts.is_empty() {
                    None
                } else {
                    Some((rid.clone(), b))
                }
            })
            .collect::<std::collections::BTreeMap<String, crate::swarm::SwarmBoard>>()
    );
    let (bot_cards, open_count) = crate::bot_cards::BotCardsStore::global().relay_cards();
    let bots_data = serde_json::to_value(crate::bots::BotStore::global().list())
        .unwrap_or_else(|_| json!([]));

    let now_ts = rfc3339_now();
    let cloud_state_rows = vec![
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "usage",
            "state_json": { "providers": usage_data, "spend": spend_data },
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "notifications",
            "state_json": notifs_data,
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "routines",
            "state_json": { "computer": routines_data, "schedules": schedules_data },
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "computer_settings",
            "state_json": comp_settings_data,
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "settings",
            "state_json": exported_settings,
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "skills",
            "state_json": skills_data,
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "errorography",
            "state_json": { "errorography": errorography_data, "scorecard": scorecard_data },
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "runners",
            "state_json": { "runners": runners_data, "environments": envs_data },
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "swarms",
            "state_json": swarm_boards,
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "computer_status",
            "state_json": {
                "capabilities": comp_caps_snap,
                "chrome_extension": ext_state_snap,
            },
            "updated_at": now_ts,
        }),
        json!({
            "machine_id": cfg.machine_id,
            "namespace": "bots",
            "state_json": {
                "bots": bots_data,
                "cards": redact_json_value(json!(bot_cards)),
                "open_count": open_count,
                "pages": redact_json_value(json!(crate::bot_cards::BotPagesStore::global().list_recent(40))),
                "tasks": redact_json_value(json!(crate::bot_cards::BotTasksStore::global().list_recent(40))),
                "watch_runs": crate::watch_engine::WatchEngineStore::global().list_runs(None, None).iter().take(40).map(crate::watch_engine::WatchRun::phone_summary).collect::<Vec<_>>(),
                "connectors": crate::mcp_user::connector_summaries(&project_path),
            },
            "updated_at": now_ts,
        }),
    ];

    let machine_row = json!({
        "id": cfg.machine_id,
        "name": cfg.machine_name,
        "hostname": detect_machine_name(),
        "project": project_path.display().to_string(),
        "version": env!("CARGO_PKG_VERSION"),
        "online": true,
        "last_seen_at": rfc3339_now(),
        "summary_json": {
            "project_name": project_name,
            "run_count": run_ids.len(),
            "pending_interactions": interactions.len(),
            "memory_count": memory_ids.len(),
            "computer_enabled": comp_enabled,
            "computer_mode": comp_mode,
            "chrome_extension_connected": ext_state_snap.connected,
            "chrome_extension_paused": ext_state_snap.paused,
            "chrome_extension_tabs": ext_state_snap.tab_count,
        },
    });

    let bot_message_rows = collect_bot_message_rows(&cfg.machine_id, &full_sessions);

    SnapshotPayload {
        machine_row,
        run_rows,
        run_ids,
        computer_row,
        interactions,
        memory_rows,
        memory_ids,
        cloud_state_rows,
        bot_message_rows,
        screen_upload,
        has_active_work: any_run_active || comp_working,
    }
}

/// How long a phone may take to pick up what it said, or the voice that answers it.
const SPEECH_KEPT: Duration = Duration::from_secs(60);

fn is_speech(kind: &str) -> bool {
    matches!(kind, "voice.transcribe" | "voice.speak")
}

/// Commands whose request must not stay in the relay table once it is answered.
fn clears_payload(kind: &str) -> bool {
    is_speech(kind) || matches!(kind, "t3_code.auth.finish" | "push.phone" | "voice.conversation" | "computer.search")
}

fn redact_json_value(val: Value) -> Value {
    match val {
        Value::String(s) => Value::String(redact_text(&s)),
        Value::Array(arr) => Value::Array(arr.into_iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_value(v)))
                .collect(),
        ),
        other => other,
    }
}

fn collect_bot_message_rows(
    machine_id: &str,
    sessions: &[crate::computer_team::ComputerSession],
) -> Vec<Value> {
    let mut rows = Vec::new();
    for s in sessions {
        let bot_id = if s.bot_id.trim().is_empty() {
            crate::bots::DEFAULT_BOT_ID
        } else {
            s.bot_id.as_str()
        };
        if !s.task.trim().is_empty() {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:task", s.id),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "user",
                "text": redact_text(&s.task),
                "card_json": Value::Null,
                "via": "typed",
            }));
        }
        for (idx, m) in s.job.milestones.iter().enumerate() {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:ms:{}:{}", s.id, m.seq, idx),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "milestone",
                "text": redact_text(&m.text),
                "card_json": json!({ "seq": m.seq, "ts": m.ts, "kind": m.kind }),
                "via": "typed",
            }));
        }
        for (idx, a) in s.job.asides.iter().enumerate() {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:aside_q:{}:{}", s.id, a.ts, idx),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "user",
                "text": redact_text(&a.question),
                "card_json": Value::Null,
                "via": "typed",
            }));
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:aside_a:{}:{}", s.id, a.ts, idx),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "aside",
                "text": redact_text(&a.answer),
                "card_json": json!({ "ts": a.ts, "source": a.source }),
                "via": "typed",
            }));
        }
        for (idx, st) in s.job.steers.iter().enumerate() {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:steer:{}:{}", s.id, st.ts, idx),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "steer",
                "text": redact_text(&st.text),
                "card_json": json!({ "ts": st.ts, "state": st.state }),
                "via": "typed",
            }));
        }
        if let Some(ref ho) = s.handoff {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:handoff:{}", s.id, ho.id),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "handoff",
                "text": redact_text(&ho.reason),
                "card_json": redact_json_value(json!(ho)),
                "via": "typed",
            }));
        }
        if !s.final_reply.trim().is_empty() {
            rows.push(json!({
                "machine_id": machine_id,
                "message_key": format!("{}:reply", s.id),
                "bot_id": bot_id,
                "session_id": s.id,
                "role": "assistant",
                "text": redact_text(&s.final_reply),
                "card_json": Value::Null,
                "via": "typed",
            }));
        }
    }
    rows
}

async fn execute_command(app: &Arc<App>, kind: &str, payload: &Value) -> Result<Value, String> {
    if kind != "project.open"
        && let Some(proj) = payload
            .get("project")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let ctx = app.resolve_project_ctx(proj).map_err(|e| e.1)?;
        return crate::api::SCOPED_PROJECT
            .scope(ctx, execute_command_inner(app, kind, payload))
            .await;
    }
    execute_command_inner(app, kind, payload).await
}

fn relay_screen_body(payload: &Value) -> Value {
    let mut body = json!({ "compact": true });
    if let Some(since_hash) = payload.get("since_hash").and_then(Value::as_str) {
        body["since_hash"] = json!(since_hash);
    }
    // The computer of the bot in this chat. A phone from before asked without it.
    if let Some(session) = payload.get("session_id").and_then(Value::as_str) {
        body["session_id"] = json!(session);
        body["watch"] = json!(true);
    }
    body
}

async fn execute_command_inner(app: &Arc<App>, kind: &str, payload: &Value) -> Result<Value, String> {
    match kind {
        "refresh" => Ok(json!({ "ok": true })),
        "run.create" => {
            let body: crate::api::NewRun = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid run.create payload: {e}"))?;
            body_of(crate::api::create_run(State(app.clone()), Json(body)).await).await
        }
        "run.approve" => {
            let id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let note = payload.get("note").and_then(Value::as_str).map(str::to_string);
            let body: crate::api::ApproveBody = serde_json::from_value(json!({ "note": note }))
                .map_err(|e| format!("{e}"))?;
            body_of(crate::api::approve_run(State(app.clone()), UrlPath(id), Some(Json(body))).await)
                .await
        }
        "run.reject" => {
            let id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let prompt = payload.get("prompt").and_then(Value::as_str).map(str::to_string);
            let body: crate::api::RejectBody =
                serde_json::from_value(json!({ "prompt": prompt })).map_err(|e| format!("{e}"))?;
            body_of(crate::api::reject_run(State(app.clone()), UrlPath(id), Some(Json(body))).await)
                .await
        }
        "run.resume" => {
            let id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::resume_run(State(app.clone()), UrlPath(id), None).await).await
        }
        "run.cancel" => {
            let id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let mode = payload["mode"].as_str().unwrap_or("graceful");
            let bytes = axum::body::Bytes::from(json!({ "mode": mode }).to_string());
            body_of(crate::api::cancel_run(State(app.clone()), UrlPath(id), bytes).await).await
        }
        "run.note" => {
            let id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let req = json!({
                "to": payload["to"].as_str().unwrap_or("master"),
                "text": payload["text"].as_str().unwrap_or(""),
                "mode": payload.get("mode"),
                "queued": payload["queued"].as_bool().unwrap_or(false),
            });
            let body: crate::api::desk::NoteBody =
                serde_json::from_value(req).map_err(|e| format!("invalid run.note payload: {e}"))?;
            body_of(crate::api::desk::add_note(State(app.clone()), UrlPath(id), Json(body)).await)
                .await
        }
        "approval.decide" => {
            let id = payload["approval_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("approval_id is required")?
                .to_string();
            let decision = payload["decision"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("decision is required")?
                .to_string();
            body_of(crate::api::desk::decide(State(app.clone()), UrlPath((id, decision))).await)
                .await
        }
        "interaction.respond" => {
            let raw_id = payload["interaction_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("interaction_id is required")?;
            let value = payload["value"]
                .as_str()
                .or_else(|| payload["note"].as_str())
                .or_else(|| payload["action"].as_str())
                .unwrap_or("continue")
                .to_string();
            if let Some(sess_id) = raw_id.strip_prefix("handoff:") {
                let note = (!value.trim().is_empty()).then_some(value);
                if app.computer_team.resume_handoff(sess_id, note) {
                    Ok(json!({ "ok": true, "session_id": sess_id }))
                } else {
                    Err(format!("computer session `{sess_id}` is not waiting for handoff"))
                }
            } else {
                let bid = raw_id.strip_prefix("broker:").unwrap_or(raw_id).to_string();
                let body: crate::api::ops::InteractionReplyBody =
                    serde_json::from_value(json!({ "value": value })).map_err(|e| format!("{e}"))?;
                body_of(crate::api::ops::respond_interaction(State(app.clone()), UrlPath(bid), Json(body)).await).await
            }
        }
        "computer.toggle" => {
            let body: crate::api::ops::ComputerToggleBody =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::computer_toggle(State(app.clone()), Json(body)).await).await
        }
        "computer.mode" => {
            let body: crate::api::ops::ComputerModeBody =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::computer_mode(State(app.clone()), Json(body)).await).await
        }
        "computer.providers" => Ok(crate::api::phone_providers(app).await),
        "computer.start" => {
            let body: crate::api::ops::StartComputerSessionBody =
                serde_json::from_value(payload.clone())
                    .map_err(|e| format!("invalid computer.start payload: {e}"))?;
            body_of(crate::api::ops::start_computer_session(State(app.clone()), Json(body)).await)
                .await
        }
        "computer.resume" => {
            let id = payload["session_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("session_id is required")?
                .to_string();
            let note = payload.get("note").and_then(Value::as_str).map(str::to_string);
            let body: crate::api::ops::ResumeComputerSessionBody =
                serde_json::from_value(json!({ "note": note, "handoff_id": payload.get("handoff_id") })).map_err(|e| format!("{e}"))?;
            body_of(
                crate::api::ops::resume_computer_session(
                    State(app.clone()),
                    UrlPath(id),
                    Json(body),
                )
                .await,
            )
            .await
        }
        "computer.cancel" => {
            let id = payload["session_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("session_id is required")?
                .to_string();
            body_of(crate::api::ops::cancel_computer_session(State(app.clone()), UrlPath(id)).await)
                .await
        }
        "computer.ask" => {
            let id = payload["session_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("session_id is required")?
                .to_string();
            let question = payload["question"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("question is required")?
                .to_string();
            let allow_model = payload.get("allow_model").and_then(Value::as_bool).unwrap_or(true);
            let body: crate::api::ops::AskComputerSessionBody =
                serde_json::from_value(json!({ "question": question, "allow_model": allow_model }))
                    .map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::ask_computer_session(State(app.clone()), UrlPath(id), Json(body)).await)
                .await
        }
        "computer.steer" => {
            let id = payload["session_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("session_id is required")?
                .to_string();
            let text = payload["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("text is required")?
                .to_string();
            let body: crate::api::ops::SteerComputerSessionBody =
                serde_json::from_value(json!({ "text": text })).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::steer_computer_session(State(app.clone()), UrlPath(id), Json(body)).await)
                .await
        }
        "computer.talk" => {
            let id = payload["session_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("session_id is required")?
                .to_string();
            let body: crate::api::ops::TalkComputerSessionBody =
                serde_json::from_value(json!({ "text": payload["text"] })).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::talk_computer_session(State(app.clone()), UrlPath(id), Json(body)).await).await
        }
        "computer.search" => {
            let words: String = payload["q"].as_str().unwrap_or("").chars().take(200).collect();
            Ok(redact_json_value(json!({ "hits": app.computer_team.search_said(&words, 30) })))
        }
        "bot.converse" => {
            let body: crate::api::ops::ConverseBotBody =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::create_bot_converse(State(app.clone()), Json(body)).await).await
        }
        "push.phone" => {
            body_of(crate::api::alerts::phone(State(app.clone()), Json(payload.clone())).await).await
        }
        "t3_code.status" => {
            let project = app.project();
            let t3 = tokio::task::spawn_blocking(move || crate::t3_code::checked_status(Some(&project)))
                .await
                .map_err(|e| format!("{e}"))?;
            Ok(json!({ "t3_code": t3 }))
        }
        "t3_code.threads" => {
            let q = payload.get("query").and_then(Value::as_str).map(str::to_string);
            let proj = payload.get("project_path").and_then(Value::as_str).map(str::to_string);
            let lim = payload.get("limit").and_then(Value::as_u64).unwrap_or(15) as u32;
            let env_id = payload.get("environment_id").and_then(Value::as_str).map(str::to_string);
            tokio::task::spawn_blocking(move || {
                crate::t3_code::list_threads(proj.as_deref(), q.as_deref(), lim, env_id.as_deref())
            })
            .await
            .map_err(|e| format!("{e}"))?
            .map_err(|e| format!("{e:#}"))
        }
        "t3_code.read" => {
            let tid = payload["thread_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("thread_id is required")?
                .to_string();
            let env_id = payload.get("environment_id").and_then(Value::as_str).map(str::to_string);
            tokio::task::spawn_blocking(move || crate::t3_code::read_thread(&tid, env_id.as_deref()))
                .await
                .map_err(|e| format!("{e}"))?
                .map_err(|e| format!("{e:#}"))
        }
        "t3_code.prompt" => {
            let req: crate::t3_code::T3PromptRequest =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            let project = app.project();
            let out = tokio::task::spawn_blocking(move || {
                crate::t3_code::dispatch_prompt(&req, Some(&project))
            })
            .await
            .map_err(|e| format!("{e}"))?
            .map_err(|e| format!("{e:#}"))?;
            serde_json::to_value(out).map_err(|e| format!("{e}"))
        }
        "dexter.status" => {
            let dexter = tokio::task::spawn_blocking(crate::dexter::status)
                .await
                .map_err(|e| format!("{e}"))?;
            Ok(json!({ "dexter": dexter }))
        }
        "dexter.start" => {
            let dexter = tokio::task::spawn_blocking(|| {
                crate::dexter::ensure_server_running()?;
                Ok::<_, anyhow::Error>(crate::dexter::status())
            })
            .await
            .map_err(|e| format!("{e}"))?
            .map_err(|e| format!("{e:#}"))?;
            Ok(json!({ "dexter": dexter }))
        }
        "dexter.stop" => {
            let stopped = tokio::task::spawn_blocking(crate::dexter::stop_server)
                .await
                .map_err(|e| format!("{e}"))?;
            let dexter = tokio::task::spawn_blocking(crate::dexter::status)
                .await
                .map_err(|e| format!("{e}"))?;
            Ok(json!({ "stopped": stopped, "dexter": dexter }))
        }
        "computer.act" => {
            if payload["action"] == "phone_control" && payload["control"] == "type" {
                return Err("Phone typing requires a direct connection.".into());
            }
            body_of(crate::api::ops::computer_act(State(app.clone()), Json(payload.clone())).await).await
        }
        "card.answer" => {
            let bot_id = payload["bot_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("bot_id is required")?.to_string();
            let card_id = payload["card_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("card_id is required")?.to_string();
            let body: crate::bot_cards::CardAnswerRequest =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::answer_bot_card(State(app.clone()), UrlPath((bot_id, card_id)), Json(body)).await).await
        }
        "card.send" => {
            let bot_id = payload["bot_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("bot_id is required")?.to_string();
            let card_id = payload["card_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("card_id is required")?.to_string();
            let body: crate::bot_cards::DraftSendRequest =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            body_of(crate::api::ops::send_bot_draft_card(State(app.clone()), UrlPath((bot_id, card_id)), Json(body)).await).await
        }
        "watch.pause" => {
            let rid = payload["routine_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("routine_id is required")?.to_string();
            let enabled = payload.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let updated = crate::scheduler::toggle_routine(&rid, enabled)
                .map_err(|e| format!("{e:#}"))?
                .ok_or_else(|| format!("routine `{rid}` not found"))?;
            Ok(json!({ "ok": true, "routine": sanitize_routine_for_relay(&serde_json::to_value(updated).unwrap_or_default()) }))
        }
        "routine.run" => {
            let rid = payload["routine_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("routine_id is required")?.to_string();
            let (routine, session_id) = crate::scheduler::trigger_computer_routine(
                &app.computer_team,
                &app.project(),
                &app.live(),
                &app.records(),
                &rid,
            )
            .await
            .map_err(|e| format!("{e:#}"))?;
            Ok(json!({
                "ok": true,
                "routine": sanitize_routine_for_relay(&serde_json::to_value(routine).unwrap_or_default()),
                "session_id": session_id,
            }))
        }
        "routine.upsert" => {
            let body: crate::api::ops::ComputerRoutineBody =
                serde_json::from_value(payload.clone()).map_err(|e| format!("{e}"))?;
            let resp = body_of(crate::api::ops::upsert_computer_routine(State(app.clone()), Json(body)).await).await?;
            Ok(json!({
                "ok": true,
                "routine": sanitize_routine_for_relay(&resp["routine"]),
            }))
        }
        "computer.status" => {
            let capabilities = body_of(
                crate::api::ops::computer_status(State(app.clone()), axum::http::HeaderMap::new()).await,
            )
            .await?;
            let chrome_extension = crate::chrome_extension::ChromeExtensionHub::global().status();
            Ok(json!({
                "ok": true,
                "capabilities": normalize_relay_computer_capabilities(capabilities, &chrome_extension),
                "chrome_extension": chrome_extension,
            }))
        }
        "extension.status" => {
            Ok(json!({
                "ok": true,
                "status": crate::chrome_extension::ChromeExtensionHub::global().status(),
            }))
        }
        "extension.pause" => {
            let paused = payload.get("paused").and_then(Value::as_bool).unwrap_or(true);
            let hub = crate::chrome_extension::ChromeExtensionHub::global();
            hub.update_config(crate::chrome_extension::ExtensionConfigPatch {
                paused: Some(paused),
                ..Default::default()
            })
            .map_err(|e| format!("{e:#}"))?;
            Ok(json!({ "ok": true, "status": hub.status() }))
        }
        "extension.screen" => {
            let hub = crate::chrome_extension::ChromeExtensionHub::global();
            if hub.is_connected() {
                let frame = hub
                    .call("tabs.screenshot", json!({ "format": "jpeg", "quality": 65 }), Some(8_000))
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                Ok(json!({ "ok": true, "source": "chrome", "frame": frame }))
            } else if let Some(cached) = hub.last_frame() {
                Ok(json!({ "ok": true, "source": "chrome", "stale": true, "frame": cached }))
            } else {
                Err("Chrome extension is not connected".into())
            }
        }
        "computer.screen" => {
            let source = payload.get("source").and_then(Value::as_str).unwrap_or("desktop");
            if source == "chrome" {
                let hub = crate::chrome_extension::ChromeExtensionHub::global();
                if hub.is_connected()
                    && let Ok(frame) = hub
                        .call("tabs.screenshot", json!({ "format": "jpeg", "quality": 65 }), Some(8_000))
                        .await
                {
                    return Ok(json!({
                        "ok": true,
                        "source": "chrome",
                        "mime": frame.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg"),
                        "data": frame.get("data_base64").and_then(Value::as_str),
                        "url": frame.get("url"),
                        "title": frame.get("title"),
                    }));
                }
                // A tab-only request must never capture the entire desktop.
                return Err("Chrome tab unavailable. Check the extension on your computer.".into());
            }
            let body: crate::api::ops::ScreenPreviewBody =
                serde_json::from_value(relay_screen_body(payload)).map_err(|e| format!("{e}"))?;
            body_of(
                crate::api::ops::computer_screen(State(app.clone()), Some(Json(body))).await,
            )
            .await
        }
        "memory.save" => {
            let content = payload["content"]
                .as_str()
                .ok_or("content is required")?;
            let saved = crate::user_memory::UserMemoryStore::global()
                .upsert(
                    payload.get("id").and_then(Value::as_str),
                    payload.get("category").and_then(Value::as_str),
                    content,
                    payload.get("pinned").and_then(Value::as_bool),
                    payload.get("importance").and_then(Value::as_u64).map(|v| v as u8),
                    "supabase",
                )
                .map_err(|e| format!("{e:#}"))?;
            Ok(json!({ "ok": true, "memory": saved }))
        }
        "memory.delete" => {
            let id = payload["memory_id"]
                .as_str()
                .or_else(|| payload["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("memory_id is required")?;
            let removed = crate::user_memory::UserMemoryStore::global().delete(id);
            if removed {
                app.computer_team.forget_learned(id);
            }
            Ok(json!({ "ok": true, "removed": removed, "id": id }))
        }
        "note.promote" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let note_id = payload["note_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("note_id is required")?
                .to_string();
            body_of(crate::api::desk::promote_note(State(app.clone()), UrlPath((run_id, note_id))).await).await
        }
        "swarm.status" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::desk::get_swarm(State(app.clone()), UrlPath(run_id)).await).await
        }
        "swarm.post" | "swarm.action" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let body: crate::api::desk::SwarmActionBody = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid swarm.post payload: {e}"))?;
            body_of(crate::api::desk::post_swarm(State(app.clone()), UrlPath(run_id), Json(body)).await).await
        }
        "project.list" => body_of(crate::api::list_projects(State(app.clone())).await).await,
        "project.open" => {
            let body: crate::api::OpenProject = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid project.open payload: {e}"))?;
            let res = body_of(crate::api::open_project(State(app.clone()), Json(body)).await).await?;
            app.supabase.wake_sync();
            Ok(res)
        }
        "files.tree" => body_of(crate::api::desk::files(State(app.clone())).await).await,
        "files.read" => {
            let path = payload["path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("path is required")?
                .to_string();
            let mut query = std::collections::HashMap::new();
            query.insert("path".to_string(), path);
            if let Some(run_id) = payload.get("run_id").or_else(|| payload.get("run")).and_then(Value::as_str)
                && !run_id.trim().is_empty()
            {
                query.insert("run".to_string(), run_id.trim().to_string());
            }
            body_of(crate::api::desk::file(State(app.clone()), Query(query)).await).await
        }
        "run.diff" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let mut query = std::collections::HashMap::new();
            for key in ["scope", "page", "file"] {
                if let Some(val) = payload.get(key).and_then(Value::as_str)
                    && !val.trim().is_empty()
                {
                    query.insert(key.to_string(), val.trim().to_string());
                }
            }
            body_of(crate::api::desk::diff(State(app.clone()), UrlPath(run_id), Query(query)).await).await
        }
        "run.diff_stats" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::desk::diff_stats(State(app.clone()), UrlPath(run_id)).await).await
        }
        "run.pr" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let body: crate::api::desk::OpenPrBody =
                serde_json::from_value(payload.clone()).unwrap_or_default();
            body_of(crate::api::desk::open_pr(State(app.clone()), UrlPath(run_id), Some(Json(body))).await).await
        }
        "run.pr_status" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let mut query = std::collections::HashMap::new();
            if let Some(pr) = payload.get("pr").and_then(Value::as_str)
                && !pr.trim().is_empty()
            {
                query.insert("pr".to_string(), pr.trim().to_string());
            }
            body_of(crate::api::ops::pr_status(State(app.clone()), UrlPath(run_id), Query(query)).await).await
        }
        "run.undo" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::undo_run(State(app.clone()), UrlPath(run_id)).await).await
        }
        "run.rewind" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let body: crate::api::RewindBody = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid run.rewind payload: {e}"))?;
            body_of(crate::api::rewind_run(State(app.clone()), UrlPath(run_id), Json(body)).await).await
        }
        "run.fork" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let body: crate::api::studio::ForkRunBody = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid run.fork payload: {e}"))?;
            body_of(crate::api::studio::fork_run(State(app.clone()), UrlPath(run_id), Json(body)).await).await
        }
        "run.switch_roles" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            let body: crate::api::switch::SwitchBody = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid run.switch_roles payload: {e}"))?;
            body_of(crate::api::switch::switch_roles(State(app.clone()), UrlPath(run_id), Json(body)).await).await
        }
        "preview.status" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::desk::preview(State(app.clone()), UrlPath(run_id)).await).await
        }
        "preview.start" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::desk::start_preview(State(app.clone()), UrlPath(run_id)).await).await
        }
        "preview.stop" => {
            let run_id = payload["run_id"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("run_id is required")?
                .to_string();
            body_of(crate::api::desk::stop_preview(State(app.clone()), UrlPath(run_id)).await).await
        }
        "bot.upsert" => {
            let up: crate::bots::BotUpsert = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid bot.upsert payload: {e}"))?;
            let saved = crate::bots::BotStore::global()
                .upsert(up)
                .map_err(|e| format!("{e:#}"))?;
            app.supabase.wake_sync();
            Ok(json!({ "ok": true, "bot": saved }))
        }
        "bot.delete" => {
            let id = payload["bot_id"]
                .as_str()
                .or_else(|| payload["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("bot_id is required")?;
            crate::bots::BotStore::global()
                .delete(id)
                .map_err(|e| format!("{e:#}"))?;
            app.supabase.wake_sync();
            Ok(json!({ "ok": true, "id": id }))
        }
        "bot.pin" => {
            let id = payload["bot_id"]
                .as_str()
                .or_else(|| payload["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("bot_id is required")?;
            let pinned = payload["pinned"].as_bool();
            let bot = crate::bots::BotStore::global()
                .toggle_pin(id, pinned)
                .map_err(|e| format!("{e:#}"))?;
            app.supabase.wake_sync();
            Ok(json!({ "ok": true, "bot": bot }))
        }
        "bot.afk" => {
            let id = payload["bot_id"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("bot_id is required")?;
            let on = payload["on"].as_bool().ok_or("on is required")?;
            let bot = crate::api::ops::switch_afk(app, id, on).map_err(|e| format!("{e:#}"))?;
            Ok(json!({ "ok": true, "bot": bot }))
        }
        "voice.transcribe" => {
            let body: crate::api::ops::VoiceTranscribeBody = serde_json::from_value(payload.clone())
                .map_err(|e| format!("invalid voice.transcribe payload: {e}"))?;
            body_of(crate::api::ops::computer_voice_transcribe(State(app.clone()), Json(body)).await).await
        }
        "voice.conversation" => {
            body_of(crate::api::ops::voice_conversation(Json(payload.clone())).await).await
        }
        "voice.speak" => {
            let text = payload["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("text is required")?
                .chars()
                .take(2000)
                .collect::<String>();
            let voice = payload.get("voice").and_then(Value::as_str).map(str::to_string);
            let bot_voice = payload
                .get("bot_id")
                .and_then(Value::as_str)
                .and_then(|id| crate::bots::BotStore::global().get(id))
                .map(|b| b.voice)
                .filter(|v| !v.trim().is_empty());
            let resolved_voice = voice.or(bot_voice);
            let allow_cloud = payload
                .get("cloud_fallback")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| crate::computer_team::load_computer_settings().voice_cloud_fallback);
            tokio::task::spawn_blocking(move || -> Result<Value, String> {
                let wav = std::env::temp_dir().join(format!(
                    "tm-voice-relay-{}.wav",
                    random_hex(4).unwrap_or_else(|_| "tts".into())
                ));
                let meta = crate::meet::synthesize_speech_wav_with_meta(
                    &text,
                    resolved_voice.as_deref(),
                    &wav,
                    allow_cloud,
                )
                .map_err(|e| format!("{e:#}"))?;
                let bytes = std::fs::read(&wav).map_err(|e| format!("{e:#}"))?;
                let _ = std::fs::remove_file(&wav);
                Ok(json!({
                    "ok": true,
                    "wav_base64": BASE64_STD.encode(bytes),
                    "engine": meta.engine,
                    "cloud_fallback": meta.cloud_fallback,
                    "synth_ms": meta.synth_ms,
                }))
            })
            .await
            .map_err(|e| format!("{e}"))?
        }
        "acp.agents" => body_of(crate::api::ops::list_acp_agents().await).await,
        "native.providers" => {
            let mut q = std::collections::HashMap::new();
            if payload["probe_local"].as_bool().unwrap_or(false) {
                q.insert("probe_local".to_string(), "1".to_string());
            }
            body_of(crate::api::ops::list_native_providers(Query(q)).await).await
        }
        "models.catalog" => {
            let mut q = std::collections::HashMap::new();
            if payload["refresh"].as_bool().unwrap_or(false) {
                q.insert("refresh".to_string(), "1".to_string());
            }
            if let Some(p) = payload["provider"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                q.insert("provider".to_string(), p.to_string());
            }
            if let Some(search) = payload["q"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                q.insert("q".to_string(), search.to_string());
            }
            body_of(crate::api::ops::models_catalog(State(app.clone()), Query(q)).await).await
        }
        other => Err(format!("unknown remote command `{other}`")),
    }
}

/// Strip local-only paths, webhook tokens, private feed URLs and diagnostic errors
/// before uploading routine summaries to Supabase cloud state.
fn sanitize_routine_for_relay(routine: &Value) -> Value {
    let watch = routine.get("watch").filter(|v| v.is_object()).map(|w| {
        let source_count = w
            .get("sources")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let paused = w
            .get("backoff")
            .and_then(|b| b.get("paused_reason"))
            .and_then(Value::as_str)
            .is_some();
        json!({
            "source_count": source_count,
            "output": w.get("output").and_then(Value::as_str).unwrap_or("draft"),
            "digest_times": w.get("digest_times").cloned().unwrap_or_else(|| json!([])),
            "quiet_hours": w.get("quiet_hours").cloned().unwrap_or(Value::Null),
            "paused": paused,
        })
    });
    json!({
        "id": routine.get("id").cloned().unwrap_or_else(|| json!("")),
        "name": routine.get("name").cloned().unwrap_or_else(|| json!("")),
        "kind": routine.get("kind").cloned().unwrap_or_else(|| json!("cron")),
        "schedule": routine.get("schedule").cloned().unwrap_or_else(|| json!("")),
        "bot_id": routine.get("bot_id").cloned().unwrap_or(Value::Null),
        "enabled": routine.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        "run_count": routine.get("run_count").and_then(Value::as_u64).unwrap_or(0),
        "last_run_at": routine.get("last_run_at").cloned().unwrap_or(Value::Null),
        "last_status": routine.get("last_status").cloned().unwrap_or(Value::Null),
        "next_run_at": routine.get("next_run_at").cloned().unwrap_or(Value::Null),
        "watch_summary": watch,
    })
}

fn sanitize_routines_for_relay(raw: Value) -> Value {
    let list = raw
        .get("routines")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(sanitize_routine_for_relay).collect::<Vec<_>>())
        .unwrap_or_default();
    json!({
        "now_local": raw.get("now_local").cloned().unwrap_or(Value::Null),
        "routines": list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TmpDir(PathBuf);
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp_dir(name: &str) -> TmpDir {
        let path = std::env::temp_dir().join(format!(
            "tm-supabase-test-{name}-{}-{}",
            std::process::id(),
            random_hex(4).unwrap()
        ));
        std::fs::create_dir_all(&path).unwrap();
        TmpDir(path)
    }

    fn sample_snapshot() -> SnapshotPayload {
        SnapshotPayload {
            machine_row: json!({
                "id": "mach-1",
                "name": "Laptop",
                "hostname": "laptop",
                "project": "/work/app",
                "version": "2.2.0",
                "online": true,
                "last_seen_at": "2026-12-17T10:00:00Z",
                "summary_json": { "run_count": 2 },
            }),
            run_rows: vec![
                json!({
                    "machine_id": "mach-1",
                    "run_id": "r1",
                    "project": "app",
                    "phase": "done",
                    "active": false,
                    "title": "First",
                    "prompt": "hello",
                    "error": null,
                    "spent_usd": 0.1,
                    "pending_approvals": 0,
                    "summary_json": { "id": "r1", "phase": "done" },
                    "detail_json": { "id": "r1", "prompt": "hello" },
                    "updated_at": "2026-12-17T10:00:00Z",
                }),
                json!({
                    "machine_id": "mach-1",
                    "run_id": "r2",
                    "project": "app",
                    "phase": "running",
                    "active": true,
                    "title": "Second",
                    "prompt": "world",
                    "error": null,
                    "spent_usd": 0.2,
                    "pending_approvals": 0,
                    "summary_json": { "id": "r2", "phase": "running" },
                    "detail_json": { "id": "r2", "prompt": "world" },
                    "updated_at": "2026-12-17T10:00:00Z",
                }),
            ],
            run_ids: vec!["r1".into(), "r2".into()],
            computer_row: json!({
                "machine_id": "mach-1",
                "enabled": true,
                "mode": "host",
                "active_session_id": "cs1",
                "screen_path": "mach-1/computer/latest",
                "screen_hash": "abc",
                "screen_updated_at": null,
                "sessions_json": [{ "id": "cs1", "status": "running" }],
                "chrome_extension_json": {},
                "capabilities_json": {},
                "updated_at": "2026-12-17T10:00:00Z",
            }),
            interactions: vec![json!({
                "machine_id": "mach-1",
                "interaction_id": "approval:a1",
                "kind": "approval",
                "title": "Approve tool",
                "message": "run",
                "source_id": "a1",
                "payload_json": { "id": "a1" },
            })],
            memory_rows: vec![json!({
                "machine_id": "mach-1",
                "memory_id": "m1",
                "category": "fact",
                "content": "likes tea",
                "pinned": false,
                "importance": 3,
                "source": "user",
                "created_at": "2026-12-17T09:00:00Z",
                "updated_at": "2026-12-17T09:00:00Z",
            })],
            memory_ids: vec!["m1".into()],
            cloud_state_rows: vec![
                json!({
                    "machine_id": "mach-1",
                    "namespace": "bots",
                    "state_json": { "bots": [{ "id": "taskmaster-pa" }] },
                    "updated_at": "2026-12-17T10:00:00Z",
                }),
                json!({
                    "machine_id": "mach-1",
                    "namespace": "routines",
                    "state_json": { "computer": { "routines": [] } },
                    "updated_at": "2026-12-17T10:00:00Z",
                }),
            ],
            bot_message_rows: vec![json!({
                "machine_id": "mach-1",
                "message_key": "cs1:task",
                "bot_id": "taskmaster-pa",
                "session_id": "cs1",
                "role": "user",
                "text": "check mail",
                "card_json": null,
                "via": "typed",
            })],
            screen_upload: None,
            has_active_work: true,
        }
    }

    #[test]
    fn push_plan_uploads_everything_once_then_only_changes_and_freshness_ticks() {
        let snap = sample_snapshot();
        let first = build_push_plan(&snap, &SyncPushCache::default(), true);
        assert!(first.machine_upsert.is_some());
        assert!(first.computer_upsert.is_some());
        assert_eq!(first.run_upserts.len(), 2);
        assert!(first.delete_runs);
        assert_eq!(first.interaction_upserts.len(), 1);
        assert!(first.delete_interactions);
        assert_eq!(first.memory_upserts.len(), 1);
        assert!(first.delete_memories);
        assert_eq!(first.cloud_state_upserts.len(), 2);
        assert_eq!(first.bot_message_upserts.len(), 1);
        assert!(!first.machine_touch && !first.computer_touch && !first.bots_touch);
        let cache = first.next_cache;

        // Identical content inside the freshness window sends no writes at all.
        let quiet = build_push_plan(&snap, &cache, false);
        assert!(quiet.machine_upsert.is_none() && !quiet.machine_touch);
        assert!(quiet.computer_upsert.is_none() && !quiet.computer_touch);
        assert!(quiet.run_upserts.is_empty() && !quiet.delete_runs);
        assert!(quiet.interaction_upserts.is_empty() && !quiet.delete_interactions);
        assert!(quiet.memory_upserts.is_empty() && !quiet.delete_memories);
        assert!(quiet.cloud_state_upserts.is_empty() && !quiet.bots_touch);
        assert!(quiet.bot_message_upserts.is_empty());
        assert_eq!(quiet.next_cache.freshness_refreshed_at, cache.freshness_refreshed_at);

        // When the freshness tick is due, only the three timestamps are patched.
        let tick = build_push_plan(&snap, &cache, true);
        assert!(tick.machine_upsert.is_none() && tick.machine_touch);
        assert!(tick.computer_upsert.is_none() && tick.computer_touch);
        assert!(tick.run_upserts.is_empty() && !tick.delete_runs);
        assert!(tick.cloud_state_upserts.is_empty() && tick.bots_touch);
        assert!(tick.next_cache.freshness_refreshed_at.is_some());
    }

    #[test]
    fn push_plan_ignores_synced_timestamps_and_uploads_only_changed_rows() {
        let snap = sample_snapshot();
        let first = build_push_plan(&snap, &SyncPushCache::default(), true);
        let cache = first.next_cache;

        let mut bumped = sample_snapshot();
        // Timestamps the daemon writes each cycle must not mark rows as changed.
        bumped.machine_row["last_seen_at"] = json!("2026-12-17T10:00:20Z");
        bumped.computer_row["updated_at"] = json!("2026-12-17T10:00:20Z");
        bumped.computer_row["screen_updated_at"] = json!("2026-12-17T10:00:10Z");
        bumped.run_rows[0]["updated_at"] = json!("2026-12-17T10:00:20Z");
        for row in &mut bumped.cloud_state_rows {
            row["updated_at"] = json!("2026-12-17T10:00:20Z");
        }
        let quiet = build_push_plan(&bumped, &cache, false);
        assert!(quiet.machine_upsert.is_none());
        assert!(quiet.computer_upsert.is_none());
        assert!(quiet.run_upserts.is_empty());
        assert!(quiet.cloud_state_upserts.is_empty());

        let mut changed = sample_snapshot();
        changed.run_rows[1]["detail_json"] = json!({ "id": "r2", "prompt": "world", "reply": "new" });
        changed.run_rows.remove(0);
        changed.run_ids = vec!["r2".into()];
        changed.interactions.clear();
        changed.memory_rows[0]["content"] = json!("likes coffee");
        changed.cloud_state_rows[1]["state_json"] = json!({ "computer": { "routines": [{ "id": "rt1" }] } });
        changed.bot_message_rows.push(json!({
            "machine_id": "mach-1",
            "message_key": "cs1:reply",
            "bot_id": "taskmaster-pa",
            "session_id": "cs1",
            "role": "assistant",
            "text": "done",
            "card_json": null,
            "via": "typed",
        }));
        let plan = build_push_plan(&changed, &cache, false);
        assert_eq!(plan.run_upserts.len(), 1);
        assert_eq!(plan.run_upserts[0]["run_id"], "r2");
        assert!(plan.delete_runs);
        assert!(plan.interaction_upserts.is_empty());
        assert!(plan.delete_interactions);
        assert_eq!(plan.memory_upserts.len(), 1);
        assert!(!plan.delete_memories);
        assert_eq!(plan.cloud_state_upserts.len(), 1);
        assert_eq!(plan.cloud_state_upserts[0]["namespace"], "routines");
        assert_eq!(plan.bot_message_upserts.len(), 1);
        assert_eq!(plan.bot_message_upserts[0]["message_key"], "cs1:reply");
        assert!(plan.machine_upsert.is_none() && !plan.machine_touch);
        assert!(plan.computer_upsert.is_none() && !plan.computer_touch);

        // A due freshness tick still patches bots even when another namespace uploads.
        let tick = build_push_plan(&changed, &cache, true);
        assert_eq!(tick.cloud_state_upserts.len(), 1);
        assert!(tick.bots_touch);
    }

    #[test]
    fn push_plan_uploads_computer_row_when_screen_changes() {
        let snap = sample_snapshot();
        let cache = build_push_plan(&snap, &SyncPushCache::default(), true).next_cache;
        let mut moved = sample_snapshot();
        moved.computer_row["screen_hash"] = json!("def");
        moved.computer_row["screen_updated_at"] = json!("2026-12-17T10:01:00Z");
        let plan = build_push_plan(&moved, &cache, false);
        assert!(plan.computer_upsert.is_some());
        assert!(!plan.computer_touch);
    }

    #[test]
    fn validates_supabase_urls_and_derives_sql_editor() {
        assert_eq!(
            normalize_url("https://demo-project.supabase.co/").unwrap(),
            "https://demo-project.supabase.co"
        );
        for bad in ["http://localhost.example", "http://127.0.0.10", "https://user@example.org", "https://example.org/rest", "https://example.org?key=x"] {
            assert!(normalize_url(bad).is_err());
        }
        assert_eq!(normalize_url("http://localhost:54321").unwrap(), "http://localhost:54321");
        assert!(normalize_url("ftp://bad.example.com").is_err());
        assert!(normalize_url("https://has spaces.supabase.co").is_err());

        let cfg = SupabaseConfig {
            url: "https://demo-project.supabase.co".into(),
            ..Default::default()
        };
        assert_eq!(
            cfg.sql_editor_url().as_deref(),
            Some("https://supabase.com/dashboard/project/demo-project/sql/new")
        );
    }

    #[test]
    fn relay_screen_forwards_since_hash_for_incremental_preview() {
        assert_eq!(
            relay_screen_body(&json!({ "source": "desktop" })),
            json!({ "compact": true })
        );
        assert_eq!(
            relay_screen_body(&json!({ "source": "desktop", "since_hash": "abc123" })),
            json!({ "compact": true, "since_hash": "abc123" })
        );
    }

    #[tokio::test]
    async fn paused_relay_refuses_phone_credentials() {
        let bridge = SupabaseBridge::new(None);
        assert!(bridge.pair_phone("Phone", 600).await.unwrap_err().to_string().contains("Connect and sync"));
    }

    #[test]
    fn hashes_pairing_codes_matching_pgcrypto_sha256() {
        assert_eq!(hash_pairing_code(" ABCD1234 "), hash_pairing_code("ABCD1234"));
        assert_eq!(hash_pairing_code("hello").len(), 64);
        assert_eq!(
            hash_pairing_code("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn a_recording_does_not_stay_in_the_relay() {
        for kind in ["voice.transcribe", "voice.speak"] {
            assert!(is_speech(kind) && clears_payload(kind), "{kind}");
        }
        assert!(clears_payload("voice.conversation") && !is_speech("voice.conversation"));
        assert!(!clears_payload("project.open"));
    }

    #[test]
    fn vault_keeps_secret_out_of_config_file_and_redacts_errors() {
        let dir = tmp_dir("vault");
        let cfg_path = dir.0.join("supabase.json");
        let vault_path = dir.0.join("vault.json");
        let bridge = SupabaseBridge::for_test(cfg_path.clone(), vault_path.clone());

        let mut cfg = bridge.config();
        cfg.url = "https://demo-project.supabase.co".into();
        cfg.publishable_key = "sb_publishable_demo_key".into();
        cfg.enabled = true;
        bridge.save_config(&cfg).unwrap();
        bridge
            .save_secret(Some("sb_secret_super_sensitive_value_12345"))
            .unwrap();

        let raw_cfg = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(!raw_cfg.contains("sb_secret_super_sensitive_value_12345"));

        let status = bridge.status();
        assert!(status.has_secret_key);
        assert!(status.configured);
        let status_json = serde_json::to_string(&status).unwrap();
        assert!(!status_json.contains("sb_secret_super_sensitive_value_12345"));

        let scrubbed = redact_text("request failed with sb_secret_super_sensitive_value_12345");
        assert!(!scrubbed.contains("sb_secret_super_sensitive_value_12345"));
    }

    #[test]
    fn migration_sql_defines_all_required_tables_and_rls() {
        for table in REQUIRED_TABLES {
            assert!(
                MIGRATION_SQL.contains(table),
                "migration SQL missing {table}"
            );
        }
        assert!(MIGRATION_SQL.contains("tm_bot_messages"));
        assert!(MIGRATION_SQL.contains("enable row level security"));
        assert!(MIGRATION_SQL.contains("claim_phone_pairing"));
        assert!(MIGRATION_SQL.contains(SCREENS_BUCKET));
    }

    #[test]
    fn collect_bot_message_rows_emits_deterministic_text_rows() {
        let sess = crate::computer_team::ComputerSession {
            id: "cs-voice-1".into(),
            bot_id: "taskmaster-pa".into(),
            bot_name: "Taskmaster".into(),
            bot_avatar: "/icon.png".into(),
            task: "check the news".into(),
            harness: "claude".into(),
            model: None,
            status: "done".into(),
            created_at: 100,
            parent_session_id: None,
            agents: Vec::new(),
            steps: Vec::new(),
            handoff: None,
            latest_screen: None,
            final_reply: "Here is your digest.".into(),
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
            is_inline: false,
            task_id: None,
            origin: "user".into(),
            title: None,
            notices: Vec::new(),
            finished_at: None,
            job: crate::bot_jobs::JobState {
                client_ids: Vec::new(),
                milestones: vec![crate::bot_jobs::Milestone {
                    seq: 1,
                    ts: 101,
                    text: "Fetched headlines".into(),
                    kind: "progress".into(),
                }],
                learned: vec![crate::bot_jobs::Learned { id: "mem-1".into(), text: "kept-here".into() }],
                asides: vec![crate::bot_jobs::Aside {
                    ts: 102,
                    question: "how's it going".into(),
                    answer: "Still working (2s).".into(),
                    source: "digest".into(),
                }],
                steers: vec![crate::bot_jobs::SteerNote {
                    ts: 103,
                    text: "skip crypto".into(),
                    state: "delivered".into(),
                }],
                status_line: "Done in 4s".into(),
                recovery: Default::default(),
                ..Default::default()
            },
        };
        let rows = collect_bot_message_rows("mach-1", &[sess]);
        let keys: Vec<_> = rows
            .iter()
            .filter_map(|r| r["message_key"].as_str())
            .collect();
        assert_eq!(
            keys,
            vec![
                "cs-voice-1:task",
                "cs-voice-1:ms:1:0",
                "cs-voice-1:aside_q:102:0",
                "cs-voice-1:aside_a:102:0",
                "cs-voice-1:steer:103:0",
                "cs-voice-1:reply",
            ]
        );
    }

    #[test]
    fn relay_computer_capabilities_preserve_desktop_fields_and_extension_precedence() {
        let desktop = json!({
            "enabled": true,
            "bot_desktop": false,
            "mode": "host",
            "display_scale": 1.5,
            "virtual_desktop": {
                "available": true,
                "xvfb_installed": true,
                "wm": "openbox",
                "running": false,
                "display": null,
                "width": 1920,
                "height": 1080,
                "install_hint": "sudo apt install -y xvfb openbox",
            },
            "display": ":0",
            "wayland": "wayland-0",
            "wayland_remote_connected": true,
            "screenshot_backend": "grim",
            "pointer_backend": "wayland-portal",
            "keyboard_backend": "wayland-portal",
            "window_backend": "wayland-atspi",
            "clipboard_backend": "wl-clipboard",
            "install_hint": "Allow remote desktop permission",
            "chrome_extension_connected": false,
            "chrome_extension_paused": false,
            "chrome_extension_tabs": 0,
            "dexter": {
                "installed": true,
                "running": false,
                "server_url": "http://127.0.0.1:8080",
                "model": "dexter-1",
                "install_dir": "/tmp/dexter",
            },
        });
        let extension = crate::chrome_extension::ExtensionStatus {
            connected: true,
            enabled: true,
            paused: true,
            session_id: None,
            extension_version: None,
            browser_name: None,
            connected_at: None,
            last_seen_at: None,
            active_tab_id: None,
            tab_count: 4,
            tabs: Vec::new(),
            config: Default::default(),
            has_screenshot: false,
            last_screenshot_at: None,
        };

        let normalized = normalize_relay_computer_capabilities(desktop.clone(), &extension);
        for field in [
            "enabled",
            "bot_desktop",
            "mode",
            "display_scale",
            "virtual_desktop",
            "display",
            "wayland",
            "wayland_remote_connected",
            "screenshot_backend",
            "pointer_backend",
            "keyboard_backend",
            "window_backend",
            "clipboard_backend",
            "install_hint",
            "dexter",
        ] {
            assert_eq!(normalized[field], desktop[field], "relay dropped {field}");
        }
        assert_eq!(normalized["bot_desktop"], false);
        assert_eq!(normalized["display_scale"], 1.5);
        assert_eq!(normalized["wayland"], "wayland-0");
        assert_eq!(normalized["keyboard_backend"], "wayland-portal");
        assert_eq!(normalized["virtual_desktop"]["available"], true);
        assert_eq!(
            normalized["virtual_desktop"]["install_hint"],
            "sudo apt install -y xvfb openbox"
        );
        assert_eq!(normalized["install_hint"], "Allow remote desktop permission");
        assert_eq!(normalized["chrome_extension_connected"], true);
        assert_eq!(normalized["chrome_extension_paused"], true);
        assert_eq!(normalized["chrome_extension_tabs"], 4);

        let snapshot = json!({
            "capabilities": normalize_relay_computer_capabilities(desktop, &extension),
            "chrome_extension": extension,
        });
        let live = json!({
            "ok": true,
            "capabilities": normalized,
            "chrome_extension": extension,
        });
        assert_eq!(snapshot["capabilities"], live["capabilities"]);
        assert_eq!(snapshot["chrome_extension"], live["chrome_extension"]);
    }

    #[test]
    fn sanitize_routines_for_relay_strips_private_urls_paths_and_tokens() {
        let raw = json!({
            "now_local": "2026-12-13 10:00",
            "routines": [{
                "id": "rt-1",
                "name": "News watch",
                "kind": "feed",
                "schedule": "0 * * * *",
                "bot_id": "taskmaster-pa",
                "enabled": true,
                "run_count": 3,
                "last_status": "silent",
                "webhook_token": "wh-secret-token",
                "watch_path": "/home/user/private.txt",
                "watch": {
                    "sources": [{"kind": "rss", "url": "https://private.internal/secret-feed.xml"}],
                    "output": "draft",
                    "digest_times": ["09:00"],
                    "quiet_hours": "22:00-07:00",
                    "backoff": { "failures": 5, "paused_reason": "internal error detail" }
                }
            }]
        });
        let sanitized = sanitize_routines_for_relay(raw);
        let serialized = sanitized.to_string();
        assert!(!serialized.contains("secret-feed.xml"));
        assert!(!serialized.contains("wh-secret-token"));
        assert!(!serialized.contains("/home/user/private.txt"));
        assert!(!serialized.contains("internal error detail"));
        assert_eq!(sanitized["routines"][0]["watch_summary"]["source_count"], 1);
        assert_eq!(sanitized["routines"][0]["watch_summary"]["paused"], true);
    }
}
