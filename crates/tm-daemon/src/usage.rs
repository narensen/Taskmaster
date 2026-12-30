//! Provider rate-limit and usage tracking before limits bite (O4).
//!
//! Tracks 5-hour and 7-day rolling utilization windows and reset times per provider,
//! populated from:
//! - Structured CLI/ACP events (`rate_limit_event`, Codex `rate_limits`, ACP quota)
//! - Local Codex session files (`~/.codex/sessions/**/*.jsonl`)
//! - Explicit refresh or opt-in OAuth usage polling (Claude & Codex OAuth usage endpoints)
//! - Aggregate token & cost totals from coding runs and Computer Team sessions

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_harness::{RateLimitReport, parse_rate_limit_value};

use crate::computer_team::ComputerSession;
use crate::store::Records;

/// Utilization percentage at or above which a provider triggers a warning and is skipped by Auto.
pub const WARNING_THRESHOLD_PCT: f64 = 80.0;

/// Normalize harness ids (`"claude-code"` -> `"claude"`, etc.) so CLI events, `Roles`, and UI agree.
pub fn canonical_provider(id: &str) -> String {
    let trimmed = id.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "claude-code" | "claude_code" | "anthropic" => "claude".into(),
        "openai" | "codex-cli" => "codex".into(),
        "antigravity" => "agy".into(),
        "grok-build" | "grok_build" => "grok".into(),
        _ => trimmed,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct WindowUsage {
    /// Utilization percentage 0.0..=100.0.
    pub pct: f64,
    /// Remaining capacity percentage 0.0..=100.0 (`100.0 - pct`).
    #[serde(default)]
    pub remaining_pct: f64,
    /// Reset timestamp or CLI-reported label, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

impl WindowUsage {
    pub fn from_used(pct: f64, resets_at: Option<String>) -> Self {
        let clamped = pct.clamp(0.0, 100.0);
        let rem = ((100.0 - clamped) * 10.0).round() / 10.0;
        Self {
            pct: clamped,
            remaining_pct: rem,
            resets_at,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProviderUsage {
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_5h: Option<WindowUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_7d: Option<WindowUsage>,
    /// Optional remaining credit/spend balance in USD (e.g. OpenRouter credits, Codex credits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_usd: Option<f64>,
    /// Optional total spend/credit cap in USD when capped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_usd: Option<f64>,
    /// Short human-readable remaining limit summary (never contains secrets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_label: Option<String>,
    /// Optional subscription / tier label (e.g. `"max"`, `"pro"`, `"plus"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Optional status note (never includes tokens/secrets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Where this reading came from (`"claude-cli"`, `"claude-oauth"`, `"codex-cli"`, `"codex-oauth"`, `"acp"`, `"event"`).
    pub source: String,
    pub updated_at: String,
    /// True when either the 5-hour or 7-day window is at or above [`WARNING_THRESHOLD_PCT`].
    pub warning: bool,
}

impl ProviderUsage {
    pub fn max_pct(&self) -> f64 {
        let a = self.window_5h.as_ref().map_or(0.0, |w| w.pct);
        let b = self.window_7d.as_ref().map_or(0.0, |w| w.pct);
        a.max(b)
    }

    pub fn is_near_limit(&self) -> bool {
        self.max_pct() >= WARNING_THRESHOLD_PCT
    }
}

/// Balance / credit-limit snapshot to merge into a [`ProviderUsage`] entry.
#[derive(Debug, Clone, Default)]
pub struct BalanceReport {
    pub remaining_usd: Option<f64>,
    pub limit_usd: Option<f64>,
    pub remaining_label: Option<String>,
    pub plan: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct TrackerState {
    map: BTreeMap<String, ProviderUsage>,
    storage_path: Option<PathBuf>,
}

/// Thread-safe tracker of provider usage windows, shared across `Live` and `App`.
#[derive(Debug, Clone, Default)]
pub struct UsageTracker {
    inner: Arc<Mutex<TrackerState>>,
}

impl UsageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load persisted usage windows from `~/.taskmaster/provider-usage.json` if present.
    pub fn load_default() -> Self {
        let Some(home) = std::env::var_os("HOME") else {
            return Self::new();
        };
        let path = PathBuf::from(home).join(".taskmaster").join("provider-usage.json");
        Self::load_from(path)
    }

    pub fn load_from(path: PathBuf) -> Self {
        let mut map = BTreeMap::new();
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(items) = serde_json::from_slice::<Vec<ProviderUsage>>(&bytes)
        {
            for mut item in items {
                let key = canonical_provider(&item.provider);
                if !key.is_empty() {
                    if let Some(ref mut w5) = item.window_5h {
                        *w5 = WindowUsage::from_used(w5.pct, w5.resets_at.clone());
                    }
                    if let Some(ref mut w7) = item.window_7d {
                        *w7 = WindowUsage::from_used(w7.pct, w7.resets_at.clone());
                    }
                    map.insert(key, item);
                }
            }
        }
        let tracker = Self {
            inner: Arc::new(Mutex::new(TrackerState {
                map,
                storage_path: Some(path),
            })),
        };
        tracker.prune_expired();
        tracker
    }

    fn persist_locked(state: &TrackerState) {
        let Some(ref path) = state.storage_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let values: Vec<&ProviderUsage> = state.map.values().collect();
        if let Ok(json) = serde_json::to_vec_pretty(&values) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &json).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    /// Record a CLI rate-limit report for `provider`, merging any present windows.
    pub fn record_report(&self, provider: &str, report: &RateLimitReport) {
        if report.is_empty() {
            return;
        }
        let key = canonical_provider(provider);
        if key.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let entry = state.map.entry(key.clone()).or_insert_with(|| ProviderUsage {
            provider: key,
            window_5h: None,
            window_7d: None,
            remaining_usd: None,
            limit_usd: None,
            remaining_label: None,
            plan: None,
            note: None,
            source: "cli".into(),
            updated_at: String::new(),
            warning: false,
        });
        let now_secs = unix_now_secs();
        if let Some(pct) = report.window_5h_pct {
            entry.window_5h = Some(WindowUsage::from_used(
                pct,
                report
                    .reset_5h
                    .as_deref()
                    .map(|r| normalize_reset_timestamp(r, now_secs))
                    .or_else(|| entry.window_5h.as_ref().and_then(|w| w.resets_at.clone())),
            ));
        }
        if let Some(pct) = report.window_7d_pct {
            entry.window_7d = Some(WindowUsage::from_used(
                pct,
                report
                    .reset_7d
                    .as_deref()
                    .map(|r| normalize_reset_timestamp(r, now_secs))
                    .or_else(|| entry.window_7d.as_ref().and_then(|w| w.resets_at.clone())),
            ));
        }
        if let Some(src) = &report.source {
            entry.source = src.clone();
        }
        entry.note = None;
        entry.updated_at = rfc3339_now();
        entry.warning = entry.is_near_limit();
        Self::persist_locked(&state);
    }

    /// Record explicit remaining dollar balance / credit cap for a provider.
    pub fn record_balance(&self, provider: &str, report: BalanceReport, source: &str) {
        let key = canonical_provider(provider);
        if key.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let entry = state.map.entry(key.clone()).or_insert_with(|| ProviderUsage {
            provider: key,
            window_5h: None,
            window_7d: None,
            remaining_usd: None,
            limit_usd: None,
            remaining_label: None,
            plan: None,
            note: None,
            source: source.to_string(),
            updated_at: String::new(),
            warning: false,
        });
        if report.remaining_usd.is_some() {
            entry.remaining_usd = report.remaining_usd;
        }
        if report.limit_usd.is_some() {
            entry.limit_usd = report.limit_usd;
        }
        if let Some(lbl) = report.remaining_label.filter(|s| !s.trim().is_empty()) {
            entry.remaining_label = Some(lbl);
        }
        if let Some(p) = report.plan.filter(|s| !s.trim().is_empty()) {
            entry.plan = Some(p);
        }
        if report.note.is_some() {
            entry.note = report.note;
        }
        if !source.is_empty() {
            entry.source = source.to_string();
        }
        entry.updated_at = rfc3339_now();
        entry.warning = entry.is_near_limit();
        Self::persist_locked(&state);
    }

    /// Attach non-secret plan/status metadata (e.g. from local auth/OAuth check).
    pub fn record_meta(
        &self,
        provider: &str,
        plan: Option<String>,
        note: Option<String>,
        source: &str,
    ) {
        let key = canonical_provider(provider);
        if key.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let entry = state.map.entry(key.clone()).or_insert_with(|| ProviderUsage {
            provider: key,
            window_5h: None,
            window_7d: None,
            remaining_usd: None,
            limit_usd: None,
            remaining_label: None,
            plan: None,
            note: None,
            source: source.to_string(),
            updated_at: String::new(),
            warning: false,
        });
        if let Some(p) = plan.filter(|s| !s.trim().is_empty()) {
            entry.plan = Some(p);
        }
        entry.note = note;
        if !source.is_empty() {
            entry.source = source.to_string();
        }
        entry.updated_at = rfc3339_now();
        entry.warning = entry.is_near_limit();
        Self::persist_locked(&state);
    }

    /// Record status/account for an installed signed-in provider when no quota window exists yet.
    pub fn record_signed_in_fallback(&self, provider: &str, account: Option<String>, note: String) {
        let key = canonical_provider(provider);
        if key.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let entry = state.map.entry(key.clone()).or_insert_with(|| ProviderUsage {
            provider: key,
            window_5h: None,
            window_7d: None,
            remaining_usd: None,
            limit_usd: None,
            remaining_label: None,
            plan: account.clone(),
            note: Some(note.clone()),
            source: "cli".into(),
            updated_at: rfc3339_now(),
            warning: false,
        });
        if entry.window_5h.is_none() && entry.window_7d.is_none() {
            if entry.plan.is_none() {
                entry.plan = account;
            }
            if entry.note.is_none() {
                entry.note = Some(note);
            }
            entry.updated_at = rfc3339_now();
        }
        Self::persist_locked(&state);
    }

    /// Record a successful turn for `provider`: clears any stale 100% rate-limit block so a
    /// provider that is actively succeeding never stays frozen at "100% used".
    pub fn record_success(&self, provider: &str) {
        let key = canonical_provider(provider);
        if key.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap();
        let mut changed = false;
        if let Some(entry) = state.map.get_mut(&key) {
            if entry.window_5h.as_ref().is_some_and(|w| w.pct >= 99.0) {
                entry.window_5h = None;
                changed = true;
            }
            if entry.window_7d.as_ref().is_some_and(|w| w.pct >= 99.0) {
                entry.window_7d = None;
                changed = true;
            }
            if changed {
                entry.warning = entry.is_near_limit();
                entry.note = Some("Active · limit reset".into());
                entry.updated_at = rfc3339_now();
            }
        }
        if changed {
            Self::persist_locked(&state);
        }
    }

    /// Clear expired or stale rate-limit windows (past ISO `resets_at`, legacy relative strings
    /// whose `updated_at + delta` has passed, or 5-hour windows older than 6 hours without refresh).
    pub fn prune_expired(&self) {
        let now = unix_now_secs();
        let mut state = self.inner.lock().unwrap();
        let mut changed = false;
        for entry in state.map.values_mut() {
            let updated_secs = parse_iso_epoch(&entry.updated_at).unwrap_or(now);
            let age_secs = now.saturating_sub(updated_secs);
            if let Some(ref mut w5) = entry.window_5h {
                if age_secs > 6 * 3600 || window_is_expired(w5, updated_secs, now) {
                    entry.window_5h = None;
                    changed = true;
                } else if let Some(ref raw) = w5.resets_at {
                    let norm = normalize_reset_timestamp(raw, updated_secs);
                    if &norm != raw {
                        w5.resets_at = Some(norm);
                        changed = true;
                    }
                }
            }
            if let Some(ref mut w7) = entry.window_7d {
                if age_secs > 8 * 86_400 || window_is_expired(w7, updated_secs, now) {
                    entry.window_7d = None;
                    changed = true;
                } else if let Some(ref raw) = w7.resets_at {
                    let norm = normalize_reset_timestamp(raw, updated_secs);
                    if &norm != raw {
                        w7.resets_at = Some(norm);
                        changed = true;
                    }
                }
            }
            let next_warn = entry.is_near_limit();
            if entry.warning != next_warn {
                entry.warning = next_warn;
                changed = true;
            }
        }
        if changed {
            Self::persist_locked(&state);
        }
    }

    /// Snapshot of all tracked providers, sorted by provider id.
    pub fn snapshot(&self) -> Vec<ProviderUsage> {
        self.inner.lock().unwrap().map.values().cloned().collect()
    }

    /// Canonical provider ids currently at or above [`WARNING_THRESHOLD_PCT`].
    pub fn near_limit(&self) -> BTreeSet<String> {
        self.inner
            .lock()
            .unwrap()
            .map
            .values()
            .filter(|u| u.is_near_limit())
            .map(|u| u.provider.clone())
            .collect()
    }

    /// Clear tracked usage (used in tests).
    #[cfg(test)]
    pub fn clear(&self) {
        self.inner.lock().unwrap().map.clear();
    }

    /// Scan local Codex session logs (`~/.codex/sessions/**/*.jsonl`) for rate-limit windows.
    /// Does zero network calls and touches zero tokens.
    pub fn probe_local_sessions(&self) {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let root = PathBuf::from(home).join(".codex").join("sessions");
        if let Some((report, plan)) = scan_codex_sessions_dir(&root) {
            self.record_report("codex", &report);
            if plan.is_some() {
                self.record_meta("codex", plan, None, "codex-session");
            }
        }
    }

    /// Probe local session logs, expire stale windows, and query live provider usage APIs
    /// (OpenRouter `/api/v1/key`, plus Claude & Codex OAuth endpoints when `allow_oauth` is true).
    pub fn refresh(&self, allow_oauth: bool) {
        self.refresh_with_network(allow_oauth, !crate::settings::offline_env_enabled());
    }

    pub fn refresh_with_network(&self, allow_oauth: bool, allow_network: bool) {
        self.prune_expired();
        self.probe_local_sessions();
        if !allow_network {
            return;
        }
        probe_openrouter_usage(self);
        if !allow_oauth {
            return;
        }
        let home_path = crate::computer_platform::home_dir();
        probe_claude_oauth(self, &home_path.join(".claude").join(".credentials.json"));
        probe_codex_oauth(self, &home_path.join(".codex").join("auth.json"));
    }
}

fn collect_jsonl_newest_first(dir: &Path, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jsonl_newest_first(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            out.push((mtime, p));
        }
    }
}

pub(crate) fn scan_codex_sessions_dir(root: &Path) -> Option<(RateLimitReport, Option<String>)> {
    if !root.exists() {
        return None;
    }
    let mut files = Vec::new();
    collect_jsonl_newest_first(root, &mut files);
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().take(25) {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines().rev() {
            if !line.contains("rate_limits") {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let payload = val.get("payload").unwrap_or(&val);
            let Some(rl) = payload.get("rate_limits").filter(|v| !v.is_null()) else {
                continue;
            };
            if let Some(report) = parse_rate_limit_value(rl, "codex-session")
                && !report.is_empty()
            {
                let plan = rl
                    .get("plan_type")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                return Some((report, plan));
            }
        }
    }
    None
}

fn epoch_to_iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

fn parse_reset_field(obj: &Value) -> Option<String> {
    obj.get("resets_at")
        .or_else(|| obj.get("reset_at"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(epoch_to_iso))
                .or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| epoch_to_iso(n as u64)))
        })
}

pub(crate) fn parse_claude_oauth_usage_body(body: &Value) -> Option<RateLimitReport> {
    let mut report = RateLimitReport {
        source: Some("claude-oauth".into()),
        ..Default::default()
    };
    if let Some(w5) = body.get("five_hour")
        && !w5.is_null()
        && let Some(pct) = w5.get("utilization").and_then(Value::as_f64)
    {
        let normalized = if pct <= 1.0 && pct > 0.0 && w5.get("is_ratio").and_then(Value::as_bool).unwrap_or(false) {
            pct * 100.0
        } else {
            pct
        };
        report.window_5h_pct = Some(normalized.clamp(0.0, 100.0));
        report.reset_5h = parse_reset_field(w5);
    }
    if let Some(w7) = body.get("seven_day")
        && !w7.is_null()
        && let Some(pct) = w7.get("utilization").and_then(Value::as_f64)
    {
        let normalized = if pct <= 1.0 && pct > 0.0 && w7.get("is_ratio").and_then(Value::as_bool).unwrap_or(false) {
            pct * 100.0
        } else {
            pct
        };
        report.window_7d_pct = Some(normalized.clamp(0.0, 100.0));
        report.reset_7d = parse_reset_field(w7);
    }
    if report.window_7d_pct.is_none()
        && let Some(extra) = body.get("extra_usage").filter(|v| v.get("is_enabled").and_then(Value::as_bool) == Some(true))
        && let Some(pct) = extra.get("utilization").and_then(Value::as_f64)
    {
        report.window_7d_pct = Some(pct.clamp(0.0, 100.0));
    }
    (!report.is_empty()).then_some(report)
}

pub(crate) fn parse_codex_wham_credits(body: &Value) -> (Option<f64>, Option<String>) {
    let Some(credits) = body.get("credits").filter(|v| v.is_object()) else {
        return (None, None);
    };
    if credits.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return (None, Some("Unlimited credits".into()));
    }
    let bal = credits
        .get("balance")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok())));
    let label = bal.map(|b| format!("${b:.2} credits left"));
    (bal, label)
}

pub(crate) fn parse_codex_wham_usage_body(body: &Value) -> Option<(RateLimitReport, Option<String>)> {
    let rl = body.get("rate_limit").unwrap_or(body);
    let mut report = RateLimitReport {
        source: Some("codex-oauth".into()),
        ..Default::default()
    };
    if let Some(p) = rl.get("primary_window").filter(|v| !v.is_null())
        && let Some(pct) = p.get("used_percent").and_then(Value::as_f64)
    {
        report.window_5h_pct = Some(pct.clamp(0.0, 100.0));
        report.reset_5h = parse_reset_field(p);
    }
    if let Some(s) = rl.get("secondary_window").filter(|v| !v.is_null())
        && let Some(pct) = s.get("used_percent").and_then(Value::as_f64)
    {
        report.window_7d_pct = Some(pct.clamp(0.0, 100.0));
        report.reset_7d = parse_reset_field(s);
    }
    if report.is_empty() {
        return None;
    }
    let plan = body
        .get("plan_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some((report, plan))
}

fn probe_claude_oauth(tracker: &UsageTracker, cred_path: &Path) {
    let Ok(bytes) = std::fs::read(cred_path) else {
        return;
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let oauth = json.get("claudeAiOauth").unwrap_or(&json);
    let Some(token) = oauth
        .get("accessToken")
        .or_else(|| oauth.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let plan = oauth
        .get("subscriptionType")
        .and_then(Value::as_str)
        .map(str::to_string);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build();
    let resp = agent
        .get("https://api.anthropic.com/api/oauth/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", "taskmaster/2.1")
        .set("Accept", "application/json")
        .call();

    match resp {
        Ok(ok_resp) => {
            if let Ok(body) = ok_resp.into_json::<Value>()
                && let Some(report) = parse_claude_oauth_usage_body(&body)
            {
                tracker.record_report("claude", &report);
                if plan.is_some() {
                    tracker.record_meta("claude", plan, None, "claude-oauth");
                }
            }
        }
        Err(ureq::Error::Status(code, _)) if code == 401 || code == 403 => {
            tracker.record_meta(
                "claude",
                plan,
                Some("OAuth session expired — re-login in Providers".into()),
                "claude-oauth",
            );
        }
        Err(_) => {
            // Leave existing cached windows untouched on transient network failures.
            if plan.is_some() && tracker.snapshot().iter().all(|u| u.provider != "claude") {
                tracker.record_meta(
                    "claude",
                    plan,
                    Some("Could not reach Anthropic OAuth usage endpoint".into()),
                    "claude-oauth",
                );
            }
        }
    }
}

fn probe_codex_oauth(tracker: &UsageTracker, auth_path: &Path) {
    let Ok(bytes) = std::fs::read(auth_path) else {
        return;
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(token) = json
        .get("tokens")
        .and_then(|t| t.get("access_token"))
        .or_else(|| json.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build();
    let resp = agent
        .get("https://chatgpt.com/backend-api/wham/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("User-Agent", "taskmaster/2.1")
        .set("Accept", "application/json")
        .call();

    match resp {
        Ok(ok_resp) => {
            if let Ok(body) = ok_resp.into_json::<Value>() {
                let (bal, bal_label) = parse_codex_wham_credits(&body);
                if let Some((report, plan)) = parse_codex_wham_usage_body(&body) {
                    tracker.record_report("codex", &report);
                    tracker.record_balance(
                        "codex",
                        BalanceReport {
                            remaining_usd: bal,
                            remaining_label: bal_label,
                            plan,
                            ..Default::default()
                        },
                        "codex-oauth",
                    );
                }
            }
        }
        Err(ureq::Error::Status(code, _)) if code == 401 || code == 403 => {
            tracker.record_meta(
                "codex",
                None,
                Some("Codex OAuth session expired — re-login in Providers".into()),
                "codex-oauth",
            );
        }
        Err(_) => {}
    }
}

#[derive(Debug, Clone)]
pub(crate) struct OpenRouterCredits {
    pub pct: Option<f64>,
    pub limit_usd: Option<f64>,
    pub remaining_usd: Option<f64>,
    pub label: String,
}

pub(crate) fn parse_openrouter_credits_body(body: &Value) -> Option<OpenRouterCredits> {
    let data = body.get("data").unwrap_or(body);
    let total_credits = data.get("total_credits").and_then(Value::as_f64)?;
    let total_usage = data.get("total_usage").and_then(Value::as_f64).unwrap_or(0.0);
    let remaining = (total_credits - total_usage).max(0.0);
    let pct = (total_credits > 0.0).then(|| (total_usage / total_credits * 100.0).clamp(0.0, 100.0));
    let label = format!("${remaining:.2} left of ${total_credits:.2} credits");
    Some(OpenRouterCredits {
        pct,
        limit_usd: Some(total_credits),
        remaining_usd: Some(remaining),
        label,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct OpenRouterKeyInfo {
    pub pct: Option<f64>,
    pub limit_usd: Option<f64>,
    pub remaining_usd: Option<f64>,
    pub remaining_label: Option<String>,
    pub plan: Option<String>,
    pub note: String,
}

pub(crate) fn parse_openrouter_key_info(body: &Value) -> Option<OpenRouterKeyInfo> {
    let data = body.get("data").unwrap_or(body);
    let usage_total = data.get("usage").and_then(Value::as_f64);
    let usage_daily = data.get("usage_daily").and_then(Value::as_f64);
    let usage_weekly = data.get("usage_weekly").and_then(Value::as_f64);
    let usage_monthly = data.get("usage_monthly").and_then(Value::as_f64);
    let limit = data.get("limit").and_then(Value::as_f64).filter(|&v| v > 0.0);
    let remaining = data.get("limit_remaining").and_then(Value::as_f64);
    let is_free = data.get("is_free_tier").and_then(Value::as_bool).unwrap_or(false);

    if usage_total.is_none() && usage_daily.is_none() && limit.is_none() {
        return None;
    }

    let pct = limit.and_then(|lim| {
        usage_total
            .map(|u| (u / lim * 100.0).clamp(0.0, 100.0))
            .or_else(|| remaining.map(|r| ((lim - r) / lim * 100.0).clamp(0.0, 100.0)))
    });
    let remaining_label = match (remaining, limit) {
        (Some(rem), Some(lim)) => Some(format!("${rem:.2} left of ${lim:.2} key limit")),
        (Some(rem), None) => Some(format!("${rem:.2} remaining")),
        _ => None,
    };
    let plan = Some(if is_free { "Free tier".into() } else { "Credits".into() });
    let mut parts = Vec::new();
    if let Some(d) = usage_daily {
        parts.push(format!("Today ${d:.2}"));
    }
    if let Some(w) = usage_weekly {
        parts.push(format!("7d ${w:.2}"));
    } else if let Some(m) = usage_monthly {
        parts.push(format!("30d ${m:.2}"));
    }
    if let Some(rem) = remaining {
        parts.push(format!("${rem:.2} left"));
    } else if let Some(u) = usage_total {
        parts.push(format!("Total ${u:.2}"));
    }
    let note = if parts.is_empty() {
        "OpenRouter key active".into()
    } else {
        parts.join(" · ")
    };
    Some(OpenRouterKeyInfo {
        pct,
        limit_usd: limit,
        remaining_usd: remaining,
        remaining_label,
        plan,
        note,
    })
}

fn probe_openrouter_usage(tracker: &UsageTracker) {
    if cfg!(test) {
        return;
    }
    let base_url = tm_harness::openrouter::load_base_url();
    if tm_harness::openrouter::is_local_endpoint(&base_url) {
        tracker.record_balance(
            "openrouter",
            BalanceReport {
                remaining_label: Some("Unlimited (local endpoint)".into()),
                plan: Some("Local".into()),
                note: Some(format!("Connected to {base_url}")),
                ..Default::default()
            },
            "local-llm",
        );
        return;
    }
    let Some(key) = tm_harness::openrouter::load_api_key() else {
        return;
    };
    static LAST_PROBE: std::sync::OnceLock<Mutex<Option<std::time::Instant>>> = std::sync::OnceLock::new();
    let slot = LAST_PROBE.get_or_init(|| Mutex::new(None));
    {
        let mut g = slot.lock().unwrap();
        if let Some(prev) = *g
            && prev.elapsed() < Duration::from_secs(60)
        {
            return;
        }
        *g = Some(std::time::Instant::now());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(4))
        .build();
    let resp = agent
        .get("https://openrouter.ai/api/v1/key")
        .set("Authorization", &format!("Bearer {key}"))
        .set("Accept", "application/json")
        .call();
    let mut info = if let Ok(ok_resp) = resp
        && let Ok(body) = ok_resp.into_json::<Value>()
    {
        parse_openrouter_key_info(&body)
    } else {
        None
    };

    // When key limit is null (default unlimited OpenRouter API keys), fetch account credits balance.
    if info.as_ref().is_none_or(|i| i.remaining_usd.is_none())
        && let Ok(cred_resp) = agent
            .get("https://openrouter.ai/api/v1/credits")
            .set("Authorization", &format!("Bearer {key}"))
            .set("Accept", "application/json")
            .call()
        && let Ok(cbody) = cred_resp.into_json::<Value>()
        && let Some(credits) = parse_openrouter_credits_body(&cbody)
    {
        if let Some(ref mut existing) = info {
            existing.pct = existing.pct.or(credits.pct);
            existing.limit_usd = existing.limit_usd.or(credits.limit_usd);
            existing.remaining_usd = existing.remaining_usd.or(credits.remaining_usd);
            existing.remaining_label = Some(credits.label.clone());
            existing.note = format!("{} · {}", existing.note, credits.label);
        } else {
            info = Some(OpenRouterKeyInfo {
                pct: credits.pct,
                limit_usd: credits.limit_usd,
                remaining_usd: credits.remaining_usd,
                remaining_label: Some(credits.label.clone()),
                plan: Some("Credits".into()),
                note: credits.label,
            });
        }
    }

    if let Some(i) = info {
        if let Some(p) = i.pct {
            tracker.record_report(
                "openrouter",
                &RateLimitReport {
                    window_5h_pct: None,
                    reset_5h: None,
                    window_7d_pct: Some(p),
                    reset_7d: None,
                    source: Some("openrouter-api".into()),
                },
            );
        }
        tracker.record_balance(
            "openrouter",
            BalanceReport {
                remaining_usd: i.remaining_usd,
                limit_usd: i.limit_usd,
                remaining_label: i.remaining_label,
                plan: i.plan,
                note: Some(i.note),
            },
            "openrouter-api",
        );
    }
}

/// Read at most the last `max_bytes` bytes of a UTF-8 log file (skipping a partial leading line).
fn read_tail_text(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    if start > 0
        && let Some(nl) = text.find('\n')
    {
        return Ok(text[nl + 1..].to_string());
    }
    Ok(text.into_owned())
}

/// Summarize aggregate tokens, spend, turns, top models, and rolling time windows (`5h`, `24h`,
/// `7d`, `all`) across Coding Runs, Computer sessions, and persisted diagnostic session logs.
pub fn summarize_activity(records: &Records, computer_sessions: &[ComputerSession]) -> Value {
    let rows: Vec<crate::computer_team::SessionUsageRow> = computer_sessions
        .iter()
        .map(|s| crate::computer_team::SessionUsageRow {
            id: s.id.clone(),
            harness: s.harness.clone(),
            model: s.model.clone(),
            created_at: s.created_at,
            input_tokens: s.input_tokens,
            output_tokens: s.output_tokens,
            cache_read_tokens: s.cache_read_tokens,
            cache_write_tokens: s.cache_write_tokens,
            cost_usd: s.cost_usd,
        })
        .collect();
    summarize_activity_rows(records, &rows)
}

/// Lightweight variant of [`summarize_activity`] that takes [`crate::computer_team::SessionUsageRow`]
/// projections instead of deep-cloning full `ComputerSession` structs.
pub fn summarize_activity_rows(
    records: &Records,
    computer_sessions: &[crate::computer_team::SessionUsageRow],
) -> Value {
    struct TurnSample<'a> {
        provider: &'a str,
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        cost: f64,
        model: Option<&'a str>,
        ts_epoch: u64,
        is_computer: bool,
    }

    #[derive(Default, Clone)]
    struct Bucket {
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        cost_usd: f64,
        turns: u64,
        models: BTreeMap<String, u64>,
        last_used_epoch: u64,
    }

    impl Bucket {
        fn add(&mut self, s: &TurnSample<'_>) {
            self.input = self.input.saturating_add(s.input);
            self.output = self.output.saturating_add(s.output);
            self.cache_read = self.cache_read.saturating_add(s.cache_read);
            self.cache_write = self.cache_write.saturating_add(s.cache_write);
            self.cost_usd += s.cost;
            self.turns = self.turns.saturating_add(1);
            if let Some(m) = s.model.map(str::trim).filter(|m| !m.is_empty()) {
                *self.models.entry(m.to_string()).or_insert(0) += 1;
            }
            if s.ts_epoch > self.last_used_epoch {
                self.last_used_epoch = s.ts_epoch;
            }
        }

        fn to_json(&self, provider: &str) -> Value {
            let top_model = self
                .models
                .iter()
                .max_by_key(|(_, c)| *c)
                .map(|(m, _)| m.clone());
            json!({
                "provider": provider,
                "input": self.input,
                "output": self.output,
                "cache_read": self.cache_read,
                "cache_write": self.cache_write,
                "tokens": self.input + self.output + self.cache_read + self.cache_write,
                "cost_usd": self.cost_usd,
                "turns": self.turns,
                "top_model": top_model,
                "last_used_at": (self.last_used_epoch > 0).then(|| epoch_to_iso(self.last_used_epoch)),
            })
        }
    }

    #[derive(Default)]
    struct WindowAgg {
        total: Bucket,
        by_provider: BTreeMap<String, Bucket>,
        coding_runs: u64,
        computer_sessions: u64,
    }

    impl WindowAgg {
        fn record(&mut self, s: &TurnSample<'_>) {
            let p = canonical_provider(s.provider);
            let p_key = if p.is_empty() { "other".to_string() } else { p };
            self.by_provider.entry(p_key).or_default().add(s);
            self.total.add(s);
            if s.is_computer {
                self.computer_sessions += 1;
            }
        }

        fn to_json(&self) -> Value {
            let mut providers: Vec<(u64, u64, Value)> = self
                .by_provider
                .iter()
                .map(|(p, b)| {
                    let toks = b.input + b.output + b.cache_read + b.cache_write;
                    (toks, b.turns, b.to_json(p))
                })
                .collect();
            providers.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            let providers: Vec<Value> = providers.into_iter().map(|(_, _, v)| v).collect();
            json!({
                "input": self.total.input,
                "output": self.total.output,
                "cache_read": self.total.cache_read,
                "cache_write": self.total.cache_write,
                "tokens": self.total.input + self.total.output + self.total.cache_read + self.total.cache_write,
                "cost_usd": self.total.cost_usd,
                "turns": self.total.turns,
                "coding_runs": self.coding_runs,
                "computer_sessions": self.computer_sessions,
                "providers": providers,
            })
        }
    }

    struct Windows {
        now: u64,
        all: WindowAgg,
        d7: WindowAgg,
        h24: WindowAgg,
        h5: WindowAgg,
    }

    impl Windows {
        fn feed_turn(&mut self, s: &TurnSample<'_>) {
            let age = if s.ts_epoch > 0 { self.now.saturating_sub(s.ts_epoch) } else { u64::MAX };
            self.all.record(s);
            if age <= 7 * 86_400 {
                self.d7.record(s);
            }
            if age <= 86_400 {
                self.h24.record(s);
            }
            if age <= 5 * 3600 {
                self.h5.record(s);
            }
        }
    }

    let now = unix_now_secs();
    let mut wins = Windows {
        now,
        all: WindowAgg::default(),
        d7: WindowAgg::default(),
        h24: WindowAgg::default(),
        h5: WindowAgg::default(),
    };

    if let Ok(ledgers) = records.recent_ledgers(150) {
        for entries in ledgers {
            if entries.is_empty() {
                continue;
            }
            wins.all.coding_runs += 1;
            let mut in_7d = false;
            let mut in_24h = false;
            let mut in_5h = false;
            for e in entries {
                let ts_epoch = parse_iso_epoch(&e.at).unwrap_or(0);
                let age = if ts_epoch > 0 { now.saturating_sub(ts_epoch) } else { u64::MAX };
                if age <= 7 * 86_400 { in_7d = true; }
                if age <= 86_400 { in_24h = true; }
                if age <= 5 * 3600 { in_5h = true; }
                wins.feed_turn(&TurnSample {
                    provider: &e.harness,
                    input: e.input,
                    output: e.output,
                    cache_read: e.cache_read,
                    cache_write: e.cache_write,
                    cost: e.cost_usd.unwrap_or(0.0),
                    model: e.model_used.as_deref().or(e.model.as_deref()),
                    ts_epoch,
                    is_computer: false,
                });
            }
            if in_7d { wins.d7.coding_runs += 1; }
            if in_24h { wins.h24.coding_runs += 1; }
            if in_5h { wins.h5.coding_runs += 1; }
        }
    }

    let mut seen_sessions = BTreeSet::new();
    for s in computer_sessions {
        seen_sessions.insert(s.id.clone());
        wins.feed_turn(&TurnSample {
            provider: &s.harness,
            input: s.input_tokens,
            output: s.output_tokens,
            cache_read: s.cache_read_tokens,
            cache_write: s.cache_write_tokens,
            cost: s.cost_usd.unwrap_or(0.0),
            model: s.model.as_deref(),
            ts_epoch: s.created_at,
            is_computer: true,
        });
    }

    // Also include persisted computer-logs.jsonl session rows not currently in memory so
    // providers like Antigravity/Grok show real turn counts & active models across restarts.
    // Read only the tail (<= 512 KiB) instead of slurping multi-megabyte log files.
    if !cfg!(test)
        && let Some(log_path) = crate::computer_logs::log_path()
        && let Ok(text) = read_tail_text(&log_path, 512 * 1024)
    {
        for line in text.lines().rev().take(1200) {
            if !line.contains("\"kind\":\"session\"") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(sid) = v.get("session_id").and_then(Value::as_str) else {
                continue;
            };
            if !seen_sessions.insert(sid.to_string()) {
                continue;
            }
            let harness = v.get("harness").and_then(Value::as_str).unwrap_or("other");
            let model = v.get("model").and_then(Value::as_str);
            let ts_epoch = v.get("ts").and_then(Value::as_str).and_then(parse_iso_epoch).unwrap_or(0);
            wins.feed_turn(&TurnSample {
                provider: harness,
                input: 0,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                cost: 0.0,
                model,
                ts_epoch,
                is_computer: true,
            });
        }
    }

    let mut root = wins.all.to_json();
    if let Some(obj) = root.as_object_mut() {
        obj.insert(
            "windows".into(),
            json!({
                "5h": wins.h5.to_json(),
                "24h": wins.h24.to_json(),
                "7d": wins.d7.to_json(),
                "all": wins.all.to_json(),
            }),
        );
    }
    root
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn rfc3339_now() -> String {
    epoch_to_iso(unix_now_secs())
}

/// Parse relative durations like `"in 75h50m50s"`, `"in 4h 20m"`, `"30m"` into seconds.
pub(crate) fn parse_relative_duration_secs(raw: &str) -> Option<u64> {
    let s = raw.trim().to_ascii_lowercase();
    let rest = s.strip_prefix("in ").unwrap_or(&s).trim();
    if rest.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    let mut num = String::new();
    let mut matched = false;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else if matches!(ch, 'd' | 'h' | 'm' | 's') {
            if let Ok(v) = num.parse::<u64>() {
                total = total.saturating_add(match ch {
                    'd' => v.saturating_mul(86_400),
                    'h' => v.saturating_mul(3_600),
                    'm' => v.saturating_mul(60),
                    's' => v,
                    _ => 0,
                });
                matched = true;
            }
            num.clear();
        } else if !ch.is_whitespace() {
            return None;
        }
    }
    matched.then_some(total)
}

/// Convert relative reset strings (`"in 4h20m"`) into real ISO-8601 UTC timestamps anchored at `now_secs`.
pub(crate) fn normalize_reset_timestamp(raw: &str, now_secs: u64) -> String {
    if let Some(delta) = parse_relative_duration_secs(raw) {
        return epoch_to_iso(now_secs.saturating_add(delta));
    }
    raw.trim().to_string()
}

fn parse_iso_epoch(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.len() < 19 || !s.is_ascii() {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    let hh: u64 = s[11..13].parse().ok()?;
    let mm: u64 = s[14..16].parse().ok()?;
    let ss: u64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    let days = days_from_civil(y, m, d);
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn window_is_expired(w: &WindowUsage, updated_secs: u64, now_secs: u64) -> bool {
    let Some(ref raw) = w.resets_at else {
        return false;
    };
    if let Some(target) = parse_iso_epoch(raw) {
        return now_secs >= target;
    }
    if let Some(delta) = parse_relative_duration_secs(raw) {
        return now_secs >= updated_secs.saturating_add(delta);
    }
    false
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_flags_warning_at_80_pct_and_merges_windows() {
        let tracker = UsageTracker::new();
        tracker.record_report(
            "claude-code",
            &RateLimitReport {
                window_5h_pct: Some(52.0),
                reset_5h: Some("2026-11-22T22:00:00Z".into()),
                window_7d_pct: None,
                reset_7d: None,
                source: Some("claude-cli".into()),
            },
        );
        assert!(tracker.near_limit().is_empty());

        tracker.record_report(
            "claude",
            &RateLimitReport {
                window_5h_pct: None,
                reset_5h: None,
                window_7d_pct: Some(85.0),
                reset_7d: Some("2026-11-28T00:00:00Z".into()),
                source: Some("claude-cli".into()),
            },
        );
        let snap = tracker.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].provider, "claude");
        assert_eq!(snap[0].window_5h.as_ref().unwrap().pct, 52.0);
        assert_eq!(snap[0].window_5h.as_ref().unwrap().remaining_pct, 48.0);
        assert_eq!(snap[0].window_7d.as_ref().unwrap().pct, 85.0);
        assert_eq!(snap[0].window_7d.as_ref().unwrap().remaining_pct, 15.0);
        assert!(snap[0].warning);
        assert!(tracker.near_limit().contains("claude"));
    }

    #[test]
    fn parses_claude_and_codex_oauth_usage_payloads() {
        let claude = json!({
            "five_hour": { "utilization": 34.5, "resets_at": "2026-12-05T03:00:00Z" },
            "seven_day": { "utilization": 12.0, "resets_at": "2026-12-10T00:00:00Z" }
        });
        let parsed = parse_claude_oauth_usage_body(&claude).unwrap();
        assert_eq!(parsed.window_5h_pct, Some(34.5));
        assert_eq!(parsed.window_7d_pct, Some(12.0));

        let codex = json!({
            "plan_type": "pro",
            "rate_limit": {
                "primary_window": { "used_percent": 18, "reset_at": 1_765_000_000 },
                "secondary_window": { "used_percent": 41, "reset_at": "2026-12-11T00:00:00Z" }
            }
        });
        let (creport, plan) = parse_codex_wham_usage_body(&codex).unwrap();
        assert_eq!(plan.as_deref(), Some("pro"));
        assert_eq!(creport.window_5h_pct, Some(18.0));
        assert_eq!(creport.window_7d_pct, Some(41.0));
    }

    #[test]
    fn scans_codex_sessions_dir_and_persists_tracker() {
        let dir = std::env::temp_dir().join(format!("tm-usage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("rollout.jsonl");
        std::fs::write(
            &file,
            "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":27.5,\"resets_at\":\"2099-12-05T05:00:00Z\"},\"secondary\":{\"used_percent\":9.0}}}}\n",
        )
        .unwrap();

        let (report, _) = scan_codex_sessions_dir(&dir).expect("should find codex rate limits");
        assert_eq!(report.window_5h_pct, Some(27.5));
        assert_eq!(report.window_7d_pct, Some(9.0));

        let persist = dir.join("provider-usage.json");
        let t1 = UsageTracker::load_from(persist.clone());
        t1.record_report("codex", &report);
        let t2 = UsageTracker::load_from(persist);
        let snap = t2.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].provider, "codex");
        assert_eq!(snap[0].window_5h.as_ref().unwrap().pct, 27.5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_relative_resets_prunes_stale_limits_and_parses_openrouter() {
        assert_eq!(parse_relative_duration_secs("in 75h50m50s"), Some(75 * 3600 + 50 * 60 + 50));
        assert_eq!(parse_relative_duration_secs("in 2h 15m"), Some(2 * 3600 + 15 * 60));

        let tracker = UsageTracker::new();
        tracker.record_report(
            "agy",
            &RateLimitReport {
                window_5h_pct: Some(100.0),
                reset_5h: Some("2020-01-01T00:00:00Z".into()),
                window_7d_pct: None,
                reset_7d: None,
                source: Some("acp".into()),
            },
        );
        tracker.prune_expired();
        let snap = tracker.snapshot();
        assert!(snap[0].window_5h.is_none());
        assert!(!snap[0].warning);

        tracker.record_report(
            "agy",
            &RateLimitReport {
                window_5h_pct: Some(100.0),
                reset_5h: Some("2099-01-01T00:00:00Z".into()),
                window_7d_pct: None,
                reset_7d: None,
                source: Some("acp".into()),
            },
        );
        tracker.record_success("agy");
        let snap2 = tracker.snapshot();
        assert!(snap2[0].window_5h.is_none());
        assert!(!snap2[0].warning);

        let or_body = json!({
            "data": {
                "usage": 4.5,
                "usage_daily": 0.75,
                "usage_weekly": 2.10,
                "limit": 10.0,
                "limit_remaining": 5.5,
                "is_free_tier": false
            }
        });
        let info = parse_openrouter_key_info(&or_body).unwrap();
        assert!((info.pct.unwrap() - 45.0).abs() < 0.01);
        assert_eq!(info.plan.as_deref(), Some("Credits"));
        assert!(info.note.contains("Today $0.75"));
        assert!(info.note.contains("$5.50 left"));

        let credits_body = json!({ "data": { "total_credits": 20.0, "total_usage": 5.0 } });
        let credits = parse_openrouter_credits_body(&credits_body).unwrap();
        assert!((credits.pct.unwrap() - 25.0).abs() < 0.01);
        assert_eq!(credits.limit_usd, Some(20.0));
        assert_eq!(credits.remaining_usd, Some(15.0));
        assert!(credits.label.contains("$15.00 left"));

        let codex_credits = json!({
            "plan_type": "plus",
            "credits": { "has_credits": true, "unlimited": false, "balance": "12.50" }
        });
        let (bal, blab) = parse_codex_wham_credits(&codex_credits);
        assert_eq!(bal, Some(12.5));
        assert_eq!(blab.as_deref(), Some("$12.50 credits left"));
    }
}
