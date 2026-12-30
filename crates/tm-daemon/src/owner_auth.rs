//! Direct owner authentication, signed sessions, CSRF tokens, and HMAC signing.
//!
//! Enables direct remote control of a Taskmaster daemon (over HTTPS, reverse proxy,
//! Cloudflare/ngrok tunnel, or LAN) without requiring Tailscale or third-party relays.
//! Credentials use PBKDF2-HMAC-SHA256 (`ring::pbkdf2`, 210,000 iterations) and live in
//! `<state_dir>/owner_auth.json` (mode `0600` on Unix). Active sessions live in
//! `<state_dir>/sessions.json` (`0600`) with only SHA-256 token hashes stored on disk.

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::{hmac, pbkdf2};
use serde::{Deserialize, Serialize};

use crate::auth::Principal;
use crate::secret::{fingerprint, random_bytes, random_hex};
use crate::time::{rfc3339_after, rfc3339_now};

/// Cookie name for signed browser sessions.
pub const SESSION_COOKIE_NAME: &str = "tm_session";

/// PBKDF2 iteration count (OWASP 2024+ recommendation for HMAC-SHA256).
const PBKDF2_ITERATIONS: u32 = 210_000;
/// Default browser/CLI login session TTL: 14 days.
pub const SESSION_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
/// Failed login attempts allowed per client IP within `RATE_LIMIT_WINDOW`.
const RATE_LIMIT_MAX_FAILS: usize = 8;
/// Sliding window for login brute-force throttling.
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(10 * 60);
/// Maximum concurrent tracked sessions before pruning oldest expired/revoked entries.
const MAX_SESSIONS: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredOwnerAuth {
    /// Signing key (32 bytes, base64url) always present for HMAC cookies, preview portals,
    /// and trajectory share links even before password login is configured.
    signing_secret_b64: String,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    salt_b64: Option<String>,
    #[serde(default)]
    pbkdf2_hash_b64: Option<String>,
    #[serde(default)]
    iterations: Option<u32>,
    #[serde(default)]
    public_url: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub username: String,
    pub label: String,
    pub kind: String,
    /// SHA-256 hex digest of the bearer token (`tms_...`). Never returned to clients.
    pub token_hash: String,
    /// Per-session CSRF token required on cookie-authenticated POST mutations.
    pub csrf_token: String,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: u64,
    #[serde(default)]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionView {
    pub id: String,
    pub username: String,
    pub label: String,
    pub kind: String,
    pub created_at: String,
    pub expires_at: String,
    pub last_seen_at: Option<String>,
    pub active: bool,
}

impl SessionRecord {
    pub fn view(&self, now_unix: u64) -> SessionView {
        SessionView {
            id: self.id.clone(),
            username: self.username.clone(),
            label: self.label.clone(),
            kind: self.kind.clone(),
            created_at: self.created_at.clone(),
            expires_at: self.expires_at.clone(),
            last_seen_at: self.last_seen_at.clone(),
            active: !self.revoked && self.expires_at_unix > now_unix,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoginGrant {
    pub session: SessionView,
    pub token: String,
    pub cookie_value: String,
    pub csrf_token: String,
}

#[derive(Debug, Clone)]
pub struct AuthIdentity {
    pub principal: Principal,
    pub username: String,
    pub session_id: String,
    pub csrf_token: String,
    pub via_cookie: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthStatusView {
    pub configured: bool,
    pub password_login_enabled: bool,
    pub username_hint: Option<String>,
    pub public_url: Option<String>,
    pub active_sessions: usize,
}

#[derive(Debug)]
pub enum LoginError {
    NotConfigured,
    RateLimited { retry_after_secs: u64 },
    InvalidCredentials,
    Internal(anyhow::Error),
}

pub struct OwnerAuth {
    dir: PathBuf,
    state: Mutex<StoredOwnerAuth>,
    sessions: Mutex<Vec<SessionRecord>>,
    rate_limit: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl OwnerAuth {
    /// Load owner auth & signing state inside `dir`. Never creates files on disk until
    /// credentials, sessions, or `public_url` are written so clean git repos stay clean.
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        let auth_path = dir.join("owner_auth.json");
        let state = if auth_path.is_file() {
            let text = std::fs::read_to_string(&auth_path)
                .with_context(|| format!("reading {}", auth_path.display()))?;
            let mut parsed: StoredOwnerAuth = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", auth_path.display()))?;
            if parsed.signing_secret_b64.trim().is_empty() {
                parsed.signing_secret_b64 = URL_SAFE_NO_PAD.encode(random_bytes(32)?);
                write_private_json(&auth_path, &parsed)?;
            }
            parsed
        } else {
            StoredOwnerAuth {
                signing_secret_b64: URL_SAFE_NO_PAD.encode(random_bytes(32)?),
                username: None,
                salt_b64: None,
                pbkdf2_hash_b64: None,
                iterations: None,
                public_url: None,
                created_at: None,
                updated_at: None,
            }
        };

        let sessions_path = dir.join("sessions.json");
        let sessions: Vec<SessionRecord> = if sessions_path.is_file() {
            std::fs::read_to_string(&sessions_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        Ok(Self {
            dir: dir.to_path_buf(),
            state: Mutex::new(state),
            sessions: Mutex::new(sessions),
            rate_limit: Mutex::new(HashMap::new()),
        })
    }

    fn auth_path(&self) -> PathBuf {
        self.dir.join("owner_auth.json")
    }

    fn sessions_path(&self) -> PathBuf {
        self.dir.join("sessions.json")
    }

    fn signing_key_bytes(&self) -> Vec<u8> {
        let state = self.state.lock().unwrap();
        URL_SAFE_NO_PAD
            .decode(&state.signing_secret_b64)
            .unwrap_or_else(|_| state.signing_secret_b64.as_bytes().to_vec())
    }

    /// Ensure the signing key is persisted to `owner_auth.json` (called when creating
    /// long-lived signed preview portals or trajectory share links).
    pub fn ensure_persisted(&self) -> anyhow::Result<()> {
        let path = self.auth_path();
        if !path.is_file() {
            let state = self.state.lock().unwrap();
            write_private_json(&path, &*state)?;
        }
        Ok(())
    }

    /// Domain-separated HMAC-SHA256 signature (base64url, no padding).
    pub fn sign_blob(&self, purpose: &str, payload: &[u8]) -> String {
        let key_bytes = self.signing_key_bytes();
        let key = hmac::Key::new(hmac::HMAC_SHA256, &key_bytes);
        let mut ctx = hmac::Context::with_key(&key);
        ctx.update(purpose.as_bytes());
        ctx.update(b":");
        ctx.update(payload);
        URL_SAFE_NO_PAD.encode(ctx.sign().as_ref())
    }

    /// Constant-time verification of a domain-separated HMAC-SHA256 signature.
    pub fn verify_blob(&self, purpose: &str, payload: &[u8], sig_b64: &str) -> bool {
        let Ok(sig) = URL_SAFE_NO_PAD.decode(sig_b64.trim()) else {
            return false;
        };
        let key_bytes = self.signing_key_bytes();
        let key = hmac::Key::new(hmac::HMAC_SHA256, &key_bytes);
        let mut msg = Vec::with_capacity(purpose.len() + 1 + payload.len());
        msg.extend_from_slice(purpose.as_bytes());
        msg.push(b':');
        msg.extend_from_slice(payload);
        hmac::verify(&key, &msg, &sig).is_ok()
    }

    pub fn is_configured(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.username.as_deref().is_some_and(|u| !u.is_empty())
            && state.pbkdf2_hash_b64.as_deref().is_some_and(|h| !h.is_empty())
    }

    pub fn public_url(&self) -> Option<String> {
        self.state.lock().unwrap().public_url.clone()
    }

    pub fn set_public_url(&self, url: Option<String>) -> anyhow::Result<Option<String>> {
        let normalized = match url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(raw) => {
                if !raw.starts_with("https://")
                    && !raw.starts_with("http://localhost")
                    && !raw.starts_with("http://127.0.0.1")
                {
                    bail!("public_url must start with https:// (or http://localhost for local testing)");
                }
                Some(raw.trim_end_matches('/').to_string())
            }
        };
        let mut state = self.state.lock().unwrap();
        state.public_url = normalized.clone();
        state.updated_at = Some(rfc3339_now());
        write_private_json(&self.auth_path(), &*state)?;
        Ok(normalized)
    }

    pub fn status(&self) -> AuthStatusView {
        let state = self.state.lock().unwrap();
        let configured = state.username.as_deref().is_some_and(|u| !u.is_empty())
            && state.pbkdf2_hash_b64.as_deref().is_some_and(|h| !h.is_empty());
        let now = unix_now();
        let active_sessions = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| !s.revoked && s.expires_at_unix > now)
            .count();
        AuthStatusView {
            configured,
            password_login_enabled: configured,
            username_hint: state.username.clone(),
            public_url: state.public_url.clone(),
            active_sessions,
        }
    }

    /// Initial owner account creation. Fails if credentials are already configured unless `overwrite` is true.
    pub fn setup_owner(
        &self,
        username: &str,
        password: &str,
        label: &str,
        kind: &str,
        overwrite: bool,
    ) -> anyhow::Result<LoginGrant> {
        let clean_user = validate_username(username)?;
        validate_password(password)?;
        if !overwrite && self.state.lock().unwrap().pbkdf2_hash_b64.is_some() {
            bail!("owner credentials are already configured; use password change instead");
        }
        // Run PBKDF2 outside `self.state` lock so concurrent auth checks never stall.
        let salt = random_bytes(16)?;
        let mut hash = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(PBKDF2_ITERATIONS).unwrap(),
            &salt,
            password.as_bytes(),
            &mut hash,
        );
        let snapshot = {
            let mut state = self.state.lock().unwrap();
            if !overwrite && state.pbkdf2_hash_b64.is_some() {
                bail!("owner credentials are already configured; use password change instead");
            }
            let now = rfc3339_now();
            state.username = Some(clean_user.clone());
            state.salt_b64 = Some(URL_SAFE_NO_PAD.encode(&salt));
            state.pbkdf2_hash_b64 = Some(URL_SAFE_NO_PAD.encode(hash));
            state.iterations = Some(PBKDF2_ITERATIONS);
            if state.created_at.is_none() {
                state.created_at = Some(now.clone());
            }
            state.updated_at = Some(now);
            state.clone()
        };
        write_private_json(&self.auth_path(), &snapshot)?;
        self.mint_session(&clean_user, label, kind, SESSION_TTL)
    }

    /// Verify username & password with per-IP sliding-window rate limiting and issue a session.
    pub fn login(
        &self,
        username: &str,
        password: &str,
        label: &str,
        kind: &str,
        client_key: &str,
    ) -> Result<LoginGrant, LoginError> {
        if let Some(retry_after) = self.check_rate_limit(client_key) {
            return Err(LoginError::RateLimited { retry_after_secs: retry_after });
        }

        let (stored_user, salt_b64, hash_b64, iters) = {
            let state = self.state.lock().unwrap();
            let (Some(u), Some(s), Some(h)) = (
                state.username.clone(),
                state.salt_b64.clone(),
                state.pbkdf2_hash_b64.clone(),
            ) else {
                return Err(LoginError::NotConfigured);
            };
            (u, s, h, state.iterations.unwrap_or(PBKDF2_ITERATIONS))
        };

        let user_ok = constant_time_eq_ascii_ci(username.trim(), stored_user.trim());
        let salt = URL_SAFE_NO_PAD.decode(&salt_b64).unwrap_or_default();
        let expected_hash = URL_SAFE_NO_PAD.decode(&hash_b64).unwrap_or_default();
        let pass_ok = !salt.is_empty()
            && !expected_hash.is_empty()
            && NonZeroU32::new(iters)
                .map(|n| pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, n, &salt, password.as_bytes(), &expected_hash).is_ok())
                .unwrap_or(false);

        if !(user_ok && pass_ok) {
            self.record_failure(client_key);
            return Err(LoginError::InvalidCredentials);
        }

        self.clear_failures(client_key);
        self.mint_session(&stored_user, label, kind, SESSION_TTL)
            .map_err(LoginError::Internal)
    }

    /// Rotate owner password after verifying the current password.
    pub fn change_password(
        &self,
        current_password: &str,
        new_username: Option<&str>,
        new_password: &str,
        revoke_others: bool,
        keep_session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        validate_password(new_password)?;
        let next_user = match new_username.map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => Some(validate_username(u)?),
            None => None,
        };
        let (salt_b64, hash_b64, iters) = {
            let state = self.state.lock().unwrap();
            let (Some(salt_b64), Some(hash_b64)) = (state.salt_b64.clone(), state.pbkdf2_hash_b64.clone()) else {
                bail!("owner password is not configured yet");
            };
            let iters = NonZeroU32::new(state.iterations.unwrap_or(PBKDF2_ITERATIONS)).unwrap();
            (salt_b64, hash_b64, iters)
        };
        // Verify current password and derive new hash outside `self.state` lock.
        let salt = URL_SAFE_NO_PAD.decode(&salt_b64).unwrap_or_default();
        let expected = URL_SAFE_NO_PAD.decode(&hash_b64).unwrap_or_default();
        if pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, iters, &salt, current_password.as_bytes(), &expected).is_err() {
            bail!("current password is incorrect");
        }
        let new_salt = random_bytes(16)?;
        let mut new_hash = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(PBKDF2_ITERATIONS).unwrap(),
            &new_salt,
            new_password.as_bytes(),
            &mut new_hash,
        );
        let snapshot = {
            let mut state = self.state.lock().unwrap();
            if state.pbkdf2_hash_b64.as_deref() != Some(hash_b64.as_str()) {
                bail!("owner password changed concurrently; retry");
            }
            if let Some(u) = next_user {
                state.username = Some(u);
            }
            state.salt_b64 = Some(URL_SAFE_NO_PAD.encode(&new_salt));
            state.pbkdf2_hash_b64 = Some(URL_SAFE_NO_PAD.encode(new_hash));
            state.iterations = Some(PBKDF2_ITERATIONS);
            state.updated_at = Some(rfc3339_now());
            state.clone()
        };
        write_private_json(&self.auth_path(), &snapshot)?;
        if revoke_others {
            let snapshot = {
                let mut sessions = self.sessions.lock().unwrap();
                for s in sessions.iter_mut() {
                    if keep_session_id.is_none_or(|keep| s.id != keep) {
                        s.revoked = true;
                    }
                }
                sessions.clone()
            };
            write_private_json(&self.sessions_path(), &snapshot)?;
        }
        Ok(())
    }

    fn mint_session(&self, username: &str, label: &str, kind: &str, ttl: Duration) -> anyhow::Result<LoginGrant> {
        let id = format!("sess_{}", random_hex(8)?);
        let token = format!("tms_{}", random_hex(32)?);
        let csrf_token = random_hex(16)?;
        let now_unix = unix_now();
        let expires_at_unix = now_unix.saturating_add(ttl.as_secs());
        let created_at = rfc3339_now();
        let expires_at = rfc3339_after(ttl);
        let clean_kind = match kind.trim().to_ascii_lowercase().as_str() {
            "phone" | "desktop" | "machine" | "cli" => kind.trim().to_ascii_lowercase(),
            _ => "browser".to_string(),
        };
        let clean_label: String = label.chars().filter(|c| !c.is_control()).take(60).collect();
        let clean_label = if clean_label.trim().is_empty() {
            format!("{username} ({clean_kind})")
        } else {
            clean_label.trim().to_string()
        };

        let record = SessionRecord {
            id: id.clone(),
            username: username.to_string(),
            label: clean_label,
            kind: clean_kind,
            token_hash: fingerprint(&token),
            csrf_token: csrf_token.clone(),
            created_at,
            expires_at,
            expires_at_unix,
            last_seen_at: Some(rfc3339_now()),
            revoked: false,
        };
        let view = record.view(now_unix);

        let mut sessions = self.sessions.lock().unwrap();
        sessions.push(record);
        if sessions.len() > MAX_SESSIONS {
            sessions.retain(|s| !s.revoked && s.expires_at_unix > now_unix);
            if sessions.len() > MAX_SESSIONS {
                let excess = sessions.len() - MAX_SESSIONS;
                sessions.drain(0..excess);
            }
        }
        write_private_json(&self.sessions_path(), &*sessions)?;

        let payload = format!("{id}.{expires_at_unix}");
        let sig = self.sign_blob("tm-session-v1", payload.as_bytes());
        let cookie_value = format!("v1.{payload}.{sig}");

        Ok(LoginGrant { session: view, token, cookie_value, csrf_token })
    }

    /// Identify a caller from a `tms_...` bearer token.
    pub fn identify_bearer(&self, token: &str) -> Option<AuthIdentity> {
        if !token.starts_with("tms_") {
            return None;
        }
        let hash = fingerprint(token);
        let now = unix_now();
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions
            .iter_mut()
            .find(|s| !s.revoked && s.expires_at_unix > now && s.token_hash == hash)?;
        session.last_seen_at = Some(rfc3339_now());
        Some(AuthIdentity {
            principal: Principal::full(session.id.clone(), session.kind.clone()),
            username: session.username.clone(),
            session_id: session.id.clone(),
            csrf_token: session.csrf_token.clone(),
            via_cookie: false,
        })
    }

    /// Identify a caller from a signed `tm_session=v1.<id>.<exp>.<sig>` cookie value.
    pub fn identify_cookie(&self, cookie_val: &str) -> Option<AuthIdentity> {
        let mut parts = cookie_val.trim().split('.');
        let ver = parts.next()?;
        let id = parts.next()?;
        let exp_str = parts.next()?;
        let sig = parts.next()?;
        if ver != "v1" || parts.next().is_some() {
            return None;
        }
        let exp: u64 = exp_str.parse().ok()?;
        let now = unix_now();
        if exp <= now {
            return None;
        }
        let payload = format!("{id}.{exp_str}");
        if !self.verify_blob("tm-session-v1", payload.as_bytes(), sig) {
            return None;
        }
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions
            .iter_mut()
            .find(|s| s.id == id && !s.revoked && s.expires_at_unix > now)?;
        session.last_seen_at = Some(rfc3339_now());
        Some(AuthIdentity {
            principal: Principal::full(session.id.clone(), session.kind.clone()),
            username: session.username.clone(),
            session_id: session.id.clone(),
            csrf_token: session.csrf_token.clone(),
            via_cookie: true,
        })
    }

    pub fn list_sessions(&self) -> Vec<SessionView> {
        let now = unix_now();
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| !s.revoked && s.expires_at_unix > now)
            .map(|s| s.view(now))
            .collect()
    }

    pub fn revoke_session(&self, id: &str) -> anyhow::Result<bool> {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.iter_mut().find(|s| s.id == id && !s.revoked) else {
            return Ok(false);
        };
        entry.revoked = true;
        write_private_json(&self.sessions_path(), &*sessions)?;
        Ok(true)
    }

    fn check_rate_limit(&self, client_key: &str) -> Option<u64> {
        let mut table = self.rate_limit.lock().unwrap();
        let entries = table.get_mut(client_key)?;
        let now = Instant::now();
        while entries.front().is_some_and(|t| now.duration_since(*t) >= RATE_LIMIT_WINDOW) {
            entries.pop_front();
        }
        if entries.len() >= RATE_LIMIT_MAX_FAILS {
            let oldest = *entries.front()?;
            let elapsed = now.duration_since(oldest);
            let wait = RATE_LIMIT_WINDOW.saturating_sub(elapsed).as_secs().max(1);
            return Some(wait);
        }
        None
    }

    fn record_failure(&self, client_key: &str) {
        let mut table = self.rate_limit.lock().unwrap();
        let entries = table.entry(client_key.to_string()).or_default();
        let now = Instant::now();
        while entries.front().is_some_and(|t| now.duration_since(*t) >= RATE_LIMIT_WINDOW) {
            entries.pop_front();
        }
        entries.push_back(now);
        if table.len() > 1024 {
            table.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW));
        }
    }

    fn clear_failures(&self, client_key: &str) {
        self.rate_limit.lock().unwrap().remove(client_key);
    }
}

/// Extract a named cookie value from an HTTP `Cookie` header.
pub fn extract_cookie<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    for part in cookie_header.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=')
            && k.trim() == name
        {
            return Some(v.trim());
        }
    }
    None
}

/// Format a `Set-Cookie` header for `tm_session`.
pub fn format_session_cookie(value: &str, max_age_secs: u64, secure: bool) -> String {
    let mut s = format!("{SESSION_COOKIE_NAME}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}");
    if secure {
        s.push_str("; Secure");
    }
    s
}

/// Format a clearing `Set-Cookie` header for `tm_session`.
pub fn clear_session_cookie(secure: bool) -> String {
    let mut s = format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        s.push_str("; Secure");
    }
    s
}

fn validate_username(raw: &str) -> anyhow::Result<String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 64 {
        bail!("username must be between 1 and 64 characters");
    }
    if clean.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("username must not contain whitespace or control characters");
    }
    Ok(clean.to_string())
}

fn validate_password(raw: &str) -> anyhow::Result<()> {
    if raw.len() < 8 {
        bail!("password must be at least 8 characters");
    }
    if raw.len() > 256 {
        bail!("password must be at most 256 characters");
    }
    Ok(())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn constant_time_eq_ascii_ci(a: &str, b: &str) -> bool {
    let a = a.to_ascii_lowercase();
    let b = b.to_ascii_lowercase();
    constant_time_eq(a.as_bytes(), b.as_bytes())
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_private_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(value)?;
    std::fs::write(&tmp, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_auth_setup_login_cookie_revoke_and_rate_limit_work() {
        let dir = std::env::temp_dir().join(format!("tm-owner-auth-{}", random_hex(6).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        let auth = OwnerAuth::open(&dir).unwrap();
        assert!(!auth.is_configured());

        let grant = auth
            .setup_owner("naren", "super-secret-pass", "MacBook", "browser", false)
            .unwrap();
        assert!(auth.is_configured());
        assert!(grant.token.starts_with("tms_"));
        assert!(auth.identify_bearer(&grant.token).is_some());
        assert!(auth.identify_cookie(&grant.cookie_value).is_some());

        // Login with correct credentials succeeds.
        let grant2 = auth
            .login("NAREN", "super-secret-pass", "Phone", "phone", "203.0.113.1")
            .unwrap();
        assert_eq!(auth.list_sessions().len(), 2);

        // Revoking a session invalidates both bearer and cookie immediately.
        assert!(auth.revoke_session(&grant2.session.id).unwrap());
        assert!(auth.identify_bearer(&grant2.token).is_none());
        assert!(auth.identify_cookie(&grant2.cookie_value).is_none());

        // Password rotation with revoke_others kills older sessions.
        auth.change_password("super-secret-pass", None, "new-stronger-pass", true, None)
            .unwrap();
        assert!(auth.identify_bearer(&grant.token).is_none());
        assert!(matches!(
            auth.login("naren", "super-secret-pass", "x", "browser", "198.51.100.7"),
            Err(LoginError::InvalidCredentials)
        ));
        assert!(auth.login("naren", "new-stronger-pass", "x", "browser", "198.51.100.7").is_ok());

        // Rate limiter kicks in after RATE_LIMIT_MAX_FAILS bad attempts from one IP.
        for _ in 0..RATE_LIMIT_MAX_FAILS {
            assert!(matches!(
                auth.login("naren", "wrong-pass", "x", "browser", "198.51.100.9"),
                Err(LoginError::InvalidCredentials)
            ));
        }
        assert!(matches!(
            auth.login("naren", "new-stronger-pass", "x", "browser", "198.51.100.9"),
            Err(LoginError::RateLimited { .. })
        ));

        // HMAC blob sign/verify roundtrip.
        let sig = auth.sign_blob("portal", b"run-1:portal-1");
        assert!(auth.verify_blob("portal", b"run-1:portal-1", &sig));
        assert!(!auth.verify_blob("share", b"run-1:portal-1", &sig));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
