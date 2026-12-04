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
    /// Reset timestamp or CLI-reported label, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProviderUsage {
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_5h: Option<WindowUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_7d: Option<WindowUsage>,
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
            for item in items {
                let key = canonical_provider(&item.provider);
                if !key.is_empty() {
                    map.insert(key, item);
                }
            }
        }
        Self {
            inner: Arc::new(Mutex::new(TrackerState {
                map,
                storage_path: Some(path),
            })),
        }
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
            plan: None,
            note: None,
            source: "cli".into(),
            updated_at: String::new(),
            warning: false,
        });
        if let Some(pct) = report.window_5h_pct {
            entry.window_5h = Some(WindowUsage {
                pct: pct.clamp(0.0, 100.0),
                resets_at: report
                    .reset_5h
                    .clone()
                    .or_else(|| entry.window_5h.as_ref().and_then(|w| w.resets_at.clone())),
            });
        }
        if let Some(pct) = report.window_7d_pct {
            entry.window_7d = Some(WindowUsage {
                pct: pct.clamp(0.0, 100.0),
                resets_at: report
                    .reset_7d
                    .clone()
                    .or_else(|| entry.window_7d.as_ref().and_then(|w| w.resets_at.clone())),
            });
        }
        if let Some(src) = &report.source {
            entry.source = src.clone();
        }
        entry.note = None;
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

    /// Probe local session logs AND (when `allow_oauth` is true) query provider OAuth usage endpoints
    /// using installed local credentials (`~/.claude/.credentials.json`, `~/.codex/auth.json`).
    pub fn refresh(&self, allow_oauth: bool) {
        self.probe_local_sessions();
        if !allow_oauth {
            return;
        }
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let home_path = PathBuf::from(home);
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
    (!report.is_empty()).then_some(report)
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
            if let Ok(body) = ok_resp.into_json::<Value>()
                && let Some((report, plan)) = parse_codex_wham_usage_body(&body)
            {
                tracker.record_report("codex", &report);
                if plan.is_some() {
                    tracker.record_meta("codex", plan, None, "codex-oauth");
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

/// Summarize aggregate tokens & cost across Coding Runs and Computer sessions.
pub fn summarize_activity(records: &Records, computer_sessions: &[ComputerSession]) -> Value {
    #[derive(Default)]
    struct Bucket {
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        cost_usd: f64,
        turns: u64,
    }

    let mut total = Bucket::default();
    let mut by_provider: BTreeMap<String, Bucket> = BTreeMap::new();
    let mut run_count = 0u64;

    if let Ok(ledgers) = records.recent_ledgers(100) {
        for entries in ledgers {
            if !entries.is_empty() {
                run_count += 1;
            }
            for e in entries {
                let p = canonical_provider(&e.harness);
                let b = by_provider.entry(p).or_default();
                b.input += e.input;
                b.output += e.output;
                b.cache_read += e.cache_read;
                b.cache_write += e.cache_write;
                b.cost_usd += e.cost_usd.unwrap_or(0.0);
                b.turns += 1;

                total.input += e.input;
                total.output += e.output;
                total.cache_read += e.cache_read;
                total.cache_write += e.cache_write;
                total.cost_usd += e.cost_usd.unwrap_or(0.0);
                total.turns += 1;
            }
        }
    }

    let mut computer_count = 0u64;
    for s in computer_sessions {
        computer_count += 1;
        let p = canonical_provider(&s.harness);
        let b = by_provider.entry(p).or_default();
        b.input += s.input_tokens;
        b.output += s.output_tokens;
        b.cache_read += s.cache_read_tokens;
        b.cache_write += s.cache_write_tokens;
        b.cost_usd += s.cost_usd.unwrap_or(0.0);
        b.turns += 1;

        total.input += s.input_tokens;
        total.output += s.output_tokens;
        total.cache_read += s.cache_read_tokens;
        total.cache_write += s.cache_write_tokens;
        total.cost_usd += s.cost_usd.unwrap_or(0.0);
        total.turns += 1;
    }

    let providers: Vec<Value> = by_provider
        .into_iter()
        .map(|(provider, b)| {
            json!({
                "provider": provider,
                "input": b.input,
                "output": b.output,
                "cache_read": b.cache_read,
                "cache_write": b.cache_write,
                "tokens": b.input + b.output + b.cache_read + b.cache_write,
                "cost_usd": b.cost_usd,
                "turns": b.turns,
            })
        })
        .collect();

    json!({
        "input": total.input,
        "output": total.output,
        "cache_read": total.cache_read,
        "cache_write": total.cache_write,
        "tokens": total.input + total.output + total.cache_read + total.cache_write,
        "cost_usd": total.cost_usd,
        "coding_runs": run_count,
        "computer_sessions": computer_count,
        "providers": providers,
    })
}

fn rfc3339_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    epoch_to_iso(secs)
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
        assert_eq!(snap[0].window_7d.as_ref().unwrap().pct, 85.0);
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
            "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":27.5,\"resets_at\":\"2026-12-05T05:00:00Z\"},\"secondary\":{\"used_percent\":9.0}}}}\n",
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
}
