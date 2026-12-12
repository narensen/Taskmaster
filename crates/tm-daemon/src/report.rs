//! `tm-daemon report`: where a run's time, tokens and money went, from its own records.
//!
//! Everything comes from the run's ledger (every agent call, with its end time and length),
//! its transcript (tool calls, and verify's own timing lines) and its status. Stages are
//! worked out from when calls ran, so overlapping calls are not counted twice, and the
//! time no call and no check covers is shown as idle.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tm_core::{ChangeKind, LedgerEntry, PageState, Role, Run, totals};

use crate::checks::Timing;
use crate::live::Live;
use crate::store::Records;

/// Threshold (in seconds) above which a divergence between wall-clock duration and
/// monotonic duration is flagged (e.g., host suspend/freeze or NTP jump).
pub const CLOCK_SKEW_THRESHOLD_SECS: f64 = 30.0;

/// Both wall-clock (`SystemTime`) and monotonic (`Instant`) timing recorded for a run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunTiming {
    pub wall_started_at: String,
    pub wall_ended_at: String,
    pub wall_started_unix_ms: u64,
    pub wall_ended_unix_ms: u64,
    pub wall_seconds: f64,
    pub monotonic_start_ms: u64,
    pub monotonic_end_ms: u64,
    pub monotonic_seconds: f64,
    pub clock_skew_seconds: f64,
    pub clock_skew_flagged: bool,
}

impl RunTiming {
    /// Construct a [`RunTiming`] from explicit wall-clock epoch milliseconds and monotonic
    /// start/end milliseconds, flagging when `|wall_seconds - monotonic_seconds| > 30s`.
    pub fn from_unix_ms(
        wall_started_unix_ms: u64,
        wall_ended_unix_ms: u64,
        monotonic_start_ms: u64,
        monotonic_end_ms: u64,
    ) -> Self {
        let wall_ms = wall_ended_unix_ms.saturating_sub(wall_started_unix_ms);
        let mono_ms = monotonic_end_ms.saturating_sub(monotonic_start_ms);
        let wall_seconds = wall_ms as f64 / 1000.0;
        let monotonic_seconds = mono_ms as f64 / 1000.0;
        let clock_skew_seconds = (wall_seconds - monotonic_seconds).abs();
        let clock_skew_flagged = clock_skew_seconds > CLOCK_SKEW_THRESHOLD_SECS;
        Self {
            wall_started_at: crate::time::rfc3339(wall_started_unix_ms / 1000),
            wall_ended_at: crate::time::rfc3339(wall_ended_unix_ms / 1000),
            wall_started_unix_ms,
            wall_ended_unix_ms,
            wall_seconds,
            monotonic_start_ms,
            monotonic_end_ms,
            monotonic_seconds,
            clock_skew_seconds,
            clock_skew_flagged,
        }
    }

    /// Build a [`RunTiming`] from a run's wall-clock start/end and elapsed monotonic duration,
    /// preserving the original start timestamp and accumulated monotonic time across resumes.
    pub fn from_bounds(
        wall_start: SystemTime,
        wall_end: SystemTime,
        monotonic_elapsed: Duration,
        prior: Option<&RunTiming>,
    ) -> Self {
        let unix_ms = |t: SystemTime| -> u64 {
            t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
        };
        let wall_started_unix_ms = prior
            .map(|p| p.wall_started_unix_ms)
            .filter(|&ms| ms > 0)
            .unwrap_or_else(|| unix_ms(wall_start));
        let wall_ended_unix_ms = unix_ms(wall_end).max(wall_started_unix_ms);
        let monotonic_start_ms = prior.map_or(0, |p| p.monotonic_start_ms);
        let monotonic_end_ms = prior
            .map_or(0, |p| p.monotonic_end_ms)
            .saturating_add(monotonic_elapsed.as_millis() as u64);
        Self::from_unix_ms(wall_started_unix_ms, wall_ended_unix_ms, monotonic_start_ms, monotonic_end_ms)
    }
}

/// One row of the stage table.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stage {
    pub name: String,
    /// Wall-clock seconds the stage's calls covered.
    pub seconds: f64,
    pub calls: usize,
    pub fresh: u64,
    pub cache_read: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub run: String,
    pub outcome: String,
    pub stages: Vec<Stage>,
    pub planning_share: f64,
    pub total_seconds: f64,
    pub wall_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monotonic_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_skew_seconds: Option<f64>,
    pub clock_skew_flagged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<RunTiming>,
    pub idle_seconds: f64,
    pub verify_seconds: f64,
    pub fresh: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// Cache reads over all input: uncached, written to the cache, and read from it.
    pub cache_hit: f64,
    pub cost: String,
    pub tool_calls: usize,
    pub run_code_calls: usize,
    pub refused: usize,
}

fn seconds_of(at: &str) -> Option<f64> {
    crate::time::parse_rfc3339(at).map(|t| t as f64)
}

/// The length of the union of `spans` (start, end), in seconds.
fn covered(mut spans: Vec<(f64, f64)>) -> f64 {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0;
    let mut current: Option<(f64, f64)> = None;
    for (start, end) in spans {
        match &mut current {
            Some((_, last)) if start <= *last => *last = last.max(end),
            _ => {
                if let Some((s, e)) = current {
                    total += e - s;
                }
                current = Some((start, end));
            }
        }
    }
    if let Some((s, e)) = current {
        total += e - s;
    }
    total
}

fn span(entry: &LedgerEntry) -> Option<(f64, f64)> {
    let end = seconds_of(&entry.at)?;
    Some((end - entry.seconds, end))
}

fn stage(name: String, rows: &[&LedgerEntry]) -> Stage {
    Stage {
        name,
        seconds: covered(rows.iter().filter_map(|e| span(e)).collect()),
        calls: rows.len(),
        fresh: rows.iter().map(|e| e.input + e.output).sum(),
        cache_read: rows.iter().map(|e| e.cache_read).sum(),
    }
}

/// The seconds a `verify: a 1.2s ok, b 3.4s failed` line adds up to.
fn verify_line_seconds(text: &str) -> f64 {
    let first_line = text.lines().next().unwrap_or("");
    let Some(rest) = first_line.trim().strip_prefix("verify:") else { return 0.0 };
    rest.split(',')
        .filter_map(|part| part.split_whitespace().find_map(|w| w.strip_suffix('s').and_then(|n| n.parse::<f64>().ok())))
        .sum()
}

pub fn build(records: &Records, run: &str) -> anyhow::Result<Report> {
    let ledger = records.ledger(run)?;
    let transcript = records.transcript(run)?;
    let status = records.status(run)?.unwrap_or(Value::Null);
    let outcome = match status["ok"].as_bool() {
        Some(true) => "finished".to_string(),
        Some(false) => "failed".to_string(),
        None => status["phase"].as_str().unwrap_or("not finished").to_string(),
    };
    let planning: Vec<&LedgerEntry> = ledger.iter().filter(|e| e.role == Role::Planner).collect();
    let mut stages = vec![stage("planning".into(), &planning)];
    // Each unit's builders, in the order they first ran.
    let mut units: BTreeMap<String, (f64, Vec<&LedgerEntry>)> = BTreeMap::new();
    for entry in ledger.iter().filter(|e| e.page.is_some() && matches!(e.role, Role::Worker | Role::Mid | Role::Master)) {
        let first = span(entry).map_or(f64::MAX, |s| s.0);
        let slot = units.entry(entry.agent()).or_insert((first, Vec::new()));
        slot.0 = slot.0.min(first);
        slot.1.push(entry);
    }
    let mut ordered: Vec<(String, (f64, Vec<&LedgerEntry>))> = units.into_iter().collect();
    ordered.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
    for (agent, (_, rows)) in &ordered {
        let mut row = stage(format!("build {agent}"), rows);
        if rows.len() > 1 {
            row.name.push_str(&format!(" ({} repairs)", rows.len() - 1));
        }
        stages.push(row);
    }
    let builds: Vec<&LedgerEntry> = ordered.iter().flat_map(|(_, (_, rows))| rows.iter().copied()).collect();
    if ordered.len() > 1 {
        stages.push(stage("build, all units (wall clock)".into(), &builds));
    }
    let master: Vec<&LedgerEntry> = ledger.iter().filter(|e| e.page.is_none() && matches!(e.role, Role::Master | Role::Arbiter)).collect();
    if !master.is_empty() {
        stages.push(stage("master repairs".into(), &master));
    }
    let others: Vec<&LedgerEntry> = ledger.iter().filter(|e| matches!(e.role, Role::Reviewer | Role::Security | Role::Verifier | Role::Checker)).collect();
    if !others.is_empty() {
        stages.push(stage("review and checks by agents".into(), &others));
    }
    let runtime = |e: &&Value| e["agent"]["id"] == "runtime";
    let verify_seconds: f64 = transcript.iter().filter(runtime).filter(|e| e["kind"] == "output").filter_map(|e| e["text"].as_str()).map(verify_line_seconds).sum();
    stages.push(Stage { name: "verify (the project's own checks)".into(), seconds: verify_seconds, calls: 0, fresh: 0, cache_read: 0 });
    // The run's wall clock: from the first record to the last.
    let mut times: Vec<f64> = ledger.iter().filter_map(span).flat_map(|(s, e)| [s, e]).collect();
    times.extend(transcript.iter().filter_map(|e| e["at"].as_str()).filter_map(seconds_of));
    let (first, last) = (times.iter().copied().fold(f64::MAX, f64::min), times.iter().copied().fold(f64::MIN, f64::max));
    let total_seconds = if times.is_empty() { 0.0 } else { (last - first).max(0.0) };
    let busy = covered(ledger.iter().filter_map(span).collect()) + verify_seconds;
    let idle_seconds = (total_seconds - busy).max(0.0);
    let planning_seconds = stages[0].seconds;
    let sum = totals(&ledger);
    // Every input token is one of three: uncached, written to the cache, or read from it.
    let all_input = sum.input + sum.cache_write + sum.cache_read;
    let cache_hit = if all_input == 0 { 0.0 } else { sum.cache_read as f64 / all_input as f64 };
    let calls: Vec<&Value> = transcript.iter().filter(|e| e["kind"] == "tool_call").collect();
    let timing: Option<RunTiming> = status
        .get("timing")
        .cloned()
        .and_then(|v| serde_json::from_value::<RunTiming>(v).ok())
        .map(|mut t| {
            t.clock_skew_seconds = (t.wall_seconds - t.monotonic_seconds).abs();
            t.clock_skew_flagged = t.clock_skew_seconds > CLOCK_SKEW_THRESHOLD_SECS;
            t
        });
    let wall_seconds = timing.as_ref().map_or(total_seconds, |t| t.wall_seconds);
    let monotonic_seconds = timing.as_ref().map(|t| t.monotonic_seconds);
    let clock_skew_seconds = timing.as_ref().map(|t| t.clock_skew_seconds);
    let clock_skew_flagged = timing.as_ref().is_some_and(|t| t.clock_skew_flagged);
    Ok(Report {
        run: run.to_string(),
        outcome,
        stages,
        planning_share: if total_seconds > 0.0 { planning_seconds / total_seconds } else { 0.0 },
        total_seconds,
        wall_seconds,
        monotonic_seconds,
        clock_skew_seconds,
        clock_skew_flagged,
        timing,
        idle_seconds,
        verify_seconds,
        fresh: sum.fresh,
        input: sum.input,
        output: sum.output,
        cache_read: sum.cache_read,
        cache_hit,
        cost: crate::engine::cost_words(&ledger),
        tool_calls: calls.len(),
        run_code_calls: calls.iter().filter(|e| e["name"].as_str().is_some_and(|n| n.contains("run_code"))).count(),
        refused: ledger.iter().map(|e| e.refused.len()).sum(),
    })
}

/// The report as text: the stage table, then the totals.
pub fn render(report: &Report) -> String {
    let mut out = format!("Run {} ({})\n\n", report.run, report.outcome);
    out.push_str("| Stage | Time | Calls | Fresh tokens | Cache reads |\n|---|---|---|---|---|\n");
    for stage in &report.stages {
        out.push_str(&format!("| {} | {:.0}s | {} | {} | {} |\n", stage.name, stage.seconds, stage.calls, stage.fresh, stage.cache_read));
    }
    out.push_str(&format!("| idle | {:.0}s | | | |\n", report.idle_seconds));
    out.push_str(&format!("| total | {:.0}s | | {} | {} |\n\n", report.total_seconds, report.fresh, report.cache_read));
    if let Some(timing) = &report.timing {
        out.push_str(&format!(
            "Timing: wall {:.1}s, monotonic {:.1}s ({} -> {})\n",
            timing.wall_seconds, timing.monotonic_seconds, timing.wall_started_at, timing.wall_ended_at
        ));
        if timing.clock_skew_flagged {
            out.push_str(&format!(
                "WARNING: clock skew detected — wall ({:.1}s) and monotonic ({:.1}s) differ by {:.1}s (>30s; host suspend/freeze suspected)\n",
                timing.wall_seconds, timing.monotonic_seconds, timing.clock_skew_seconds
            ));
        }
    }
    out.push_str(&format!("Planning share: {:.0}%\n", report.planning_share * 100.0));
    out.push_str(&format!(
        "Tokens: {} fresh ({} in, {} out), {} read from cache; cache-hit ratio {:.2}\n",
        report.fresh, report.input, report.output, report.cache_read, report.cache_hit
    ));
    out.push_str(&format!("Cost: {}\n", report.cost));
    out.push_str(&format!("Tool calls: {} (run_code {}), refused {}\n", report.tool_calls, report.run_code_calls, report.refused));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_calls_are_counted_once() {
        assert_eq!(covered(vec![(0.0, 10.0), (5.0, 15.0), (20.0, 25.0)]), 20.0);
        assert_eq!(covered(vec![]), 0.0);
        assert!((verify_line_seconds("verify: setup 1.7s ok, setup 0.4s ok, test 0.2s ok") - 2.3).abs() < 1e-9);
        assert_eq!(verify_line_seconds("taskmaster: nothing"), 0.0);
    }

    #[test]
    fn run_timing_records_monotonic_and_wall_and_flags_skew_over_30s() {
        // Exactly 30.0s difference is NOT flagged; > 30s IS flagged.
        let ok = RunTiming::from_unix_ms(1_700_000_000_000, 1_700_000_130_000, 0, 100_000);
        assert!((ok.wall_seconds - 130.0).abs() < 1e-6);
        assert!((ok.monotonic_seconds - 100.0).abs() < 1e-6);
        assert!((ok.clock_skew_seconds - 30.0).abs() < 1e-6);
        assert!(!ok.clock_skew_flagged, "30.0s skew should not be flagged");

        let skewed = RunTiming::from_unix_ms(1_700_000_000_000, 1_700_000_446_000, 0, 100_000);
        assert!((skewed.wall_seconds - 446.0).abs() < 1e-6);
        assert!((skewed.monotonic_seconds - 100.0).abs() < 1e-6);
        assert!((skewed.clock_skew_seconds - 346.0).abs() < 1e-6);
        assert!(skewed.clock_skew_flagged, "346s skew must be flagged");

        // Persist into a temporary Records store and verify report::build + report::render.
        let dir = std::env::temp_dir().join(format!("tm-report-timing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let records = Records::files(&dir);

        records
            .save_status("skewed", &serde_json::json!({ "ok": true, "phase": "Done", "timing": skewed }))
            .unwrap();
        let built_skewed = build(&records, "skewed").unwrap();
        assert!(built_skewed.clock_skew_flagged);
        assert!((built_skewed.wall_seconds - 446.0).abs() < 1e-6);
        assert_eq!(built_skewed.monotonic_seconds, Some(100.0));
        let rendered_skewed = render(&built_skewed);
        assert!(rendered_skewed.contains("Timing: wall 446.0s, monotonic 100.0s"), "{rendered_skewed}");
        assert!(rendered_skewed.contains("WARNING: clock skew detected"), "{rendered_skewed}");

        records
            .save_status("clean", &serde_json::json!({ "ok": true, "phase": "Done", "timing": ok }))
            .unwrap();
        let built_ok = build(&records, "clean").unwrap();
        assert!(!built_ok.clock_skew_flagged);
        let rendered_ok = render(&built_ok);
        assert!(rendered_ok.contains("Timing: wall 130.0s, monotonic 100.0s"), "{rendered_ok}");
        assert!(!rendered_ok.contains("WARNING: clock skew detected"), "{rendered_ok}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// One verification check recorded during a run (`passed | failed | timeout | skipped | warning | waived`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordedCheck {
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One actionable pending item remaining after agents finish (or while blocked).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingItem {
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

/// T3-style structured run summary & handoff persisted at run completion and enriched live by the API.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunSummaryReport {
    pub takeaway: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub checks: Vec<RecordedCheck>,
    #[serde(default)]
    pub pending: Vec<PendingItem>,
    pub generated_at: String,
}

/// The planner can stream prose and an untagged plan in the same reply.
/// Old saved snippets can end partway through the plan, before its closing brace.
fn before_plan(text: &str) -> &str {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if let Some(body) = line.trim_start().strip_prefix('{')
            && let Some((key, value)) = body.split_once(':')
            && matches!(key.trim(), "\"contracts\"" | "\"pages\"" | "\"units\"")
            && value.trim_start().starts_with('[')
        {
            return text[..offset].trim_end().trim_end_matches("```json").trim_end_matches("```").trim_end();
        }
        offset += line.len();
    }
    text
}

fn clean_agent_closing_text(raw: &str) -> String {
    let mut kept = Vec::new();
    let mut in_plan = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.contains("<tm_plan") {
            in_plan = true;
            continue;
        }
        if in_plan {
            if trimmed.contains("</tm_plan>") {
                in_plan = false;
            }
            continue;
        }
        if trimmed.starts_with("RELEASE ") {
            continue;
        }
        if trimmed.starts_with("{\"flag\"") {
            continue;
        }
        kept.push(line);
    }
    before_plan(kept.join("\n").trim()).to_string()
}

fn extract_agent_takeaway_and_notes(transcript: &[Value], plan_summary: &str, files: &[String]) -> (String, Vec<PendingItem>) {
    let mut agent_replies: Vec<(String, String)> = Vec::new();
    let mut cur_id = String::new();
    let mut cur_buf = String::new();

    for entry in transcript {
        let kind = entry["kind"].as_str().unwrap_or("");
        if kind != "text" && kind != "turn" {
            continue;
        }
        if kind == "turn" {
            if !cur_buf.trim().is_empty() {
                agent_replies.push((cur_id.clone(), std::mem::take(&mut cur_buf)));
            }
            cur_id.clear();
            continue;
        }
        let aid = entry["agent"]["id"].as_str().unwrap_or("").to_string();
        let role = entry["agent"]["role"].as_str().unwrap_or("");
        if matches!(role, "runtime" | "person") {
            continue;
        }
        let chunk = entry["text"].as_str().unwrap_or("");
        if chunk.is_empty() {
            continue;
        }
        if aid != cur_id && !cur_buf.trim().is_empty() {
            agent_replies.push((cur_id.clone(), std::mem::take(&mut cur_buf)));
        }
        cur_id = aid;
        cur_buf.push_str(chunk);
    }
    if !cur_buf.trim().is_empty() {
        agent_replies.push((cur_id, cur_buf));
    }

    let mut pending_bullets = Vec::new();
    let mut best_reply = String::new();
    for (_aid, raw) in agent_replies.iter().rev() {
        let cleaned = clean_agent_closing_text(raw);
        if cleaned.is_empty() || cleaned.starts_with('{') && cleaned.ends_with('}') {
            continue;
        }
        if best_reply.is_empty() {
            best_reply = cleaned.clone();
        }
        let mut capture_pending = false;
        for line in cleaned.lines() {
            let low = line.trim().to_ascii_lowercase();
            let heading = low.trim_start_matches(['#', '*', ' ']).trim_end_matches(':');
            if matches!(
                heading,
                "pending" | "what's pending" | "what is pending" | "remaining" | "next" | "next steps" | "unverified" | "not run" | "blockers" | "caveats"
            ) || low.starts_with("pending:")
                || low.starts_with("remaining:")
                || low.starts_with("not run:")
                || low.starts_with("blocked:")
                || low.starts_with("next:")
            {
                capture_pending = true;
                if let Some((_, after)) = line.split_once(':') {
                    let item = after.trim().trim_start_matches(['-', '*', ' ']).trim();
                    if !item.is_empty() && !item.eq_ignore_ascii_case("none") && pending_bullets.len() < 4 {
                        pending_bullets.push(PendingItem {
                            kind: "followup".into(),
                            title: item.chars().take(160).collect(),
                            detail: None,
                            action: None,
                        });
                    }
                }
                continue;
            }
            if capture_pending {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    capture_pending = false;
                    continue;
                }
                if let Some(bullet) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    let b = bullet.trim();
                    if !b.is_empty() && !b.eq_ignore_ascii_case("none") && pending_bullets.len() < 4 {
                        pending_bullets.push(PendingItem {
                            kind: "followup".into(),
                            title: b.chars().take(160).collect(),
                            detail: None,
                            action: None,
                        });
                    }
                }
            }
        }
        if !best_reply.is_empty() && !pending_bullets.is_empty() {
            break;
        }
    }

    let mut takeaway = String::new();
    let ps = plan_summary.trim();
    if !best_reply.is_empty() {
        let mut snippet: String = best_reply.chars().take(650).collect();
        if best_reply.chars().count() > 650 {
            snippet.push('…');
        }
        takeaway = snippet;
    } else if !ps.is_empty() {
        takeaway = ps.to_string();
    } else if !files.is_empty() {
        takeaway = format!("Modified {} file{}.", files.len(), if files.len() == 1 { "" } else { "s" });
    }
    (takeaway, pending_bullets)
}

fn recorded_status(status: &str) -> Option<&'static str> {
    match status {
        "ok" => Some("passed"),
        "failed" => Some("failed"),
        "timeout" => Some("timeout"),
        "skipped" => Some("skipped"),
        _ => None,
    }
}

const LEGACY_AGENT_E2E: &str = "Playwright E2E run inside agent verification loop";

fn checks_from_timings_and_transcript(
    tree: &Path,
    timings: &[Timing],
    transcript: &[Value],
    warning_count: usize,
) -> Vec<RecordedCheck> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for t in timings {
        let status = recorded_status(t.status).unwrap_or("skipped");
        seen.insert(t.name.clone());
        out.push(RecordedCheck {
            name: t.name.clone(),
            status: status.to_string(),
            duration_ms: Some(t.took.as_millis() as u64),
            detail: t.reason.clone(),
        });
    }

    if out.is_empty() {
        // Reconstruct check summary from the runtime `verify:` output lines when reopening an older run.
        for entry in transcript.iter().rev() {
            if entry["agent"]["id"] != "runtime" || entry["kind"] != "output" {
                continue;
            }
            let Some(text) = entry["text"].as_str() else { continue };
            let first = text.lines().next().unwrap_or("").trim();
            let Some(rest) = first.strip_prefix("verify:") else { continue };
            let rest = rest.trim();
            let failed = rest == "failed" || rest.starts_with("failed — ");
            let body = rest.strip_prefix("failed — ").unwrap_or(rest);
            // Parse only the runtime's explicit result token. Reasons can contain
            // words like "failed" even for checks skipped before they started.
            for part in body.split(", ") {
                let Some((label, raw)) = part.split(" (").next().and_then(|s| s.rsplit_once(' ')) else { continue };
                let Some(status) = recorded_status(raw) else { continue };
                let name = label.rsplit_once(' ').and_then(|(name, elapsed)| {
                    elapsed.strip_suffix('s')?.parse::<f64>().ok().map(|_| name)
                }).unwrap_or(label);
                if !name.is_empty() && seen.insert(name.to_owned()) {
                    out.push(RecordedCheck {
                        name: name.to_owned(),
                        status: status.to_owned(),
                        duration_ms: None,
                        detail: None,
                    });
                }
            }
            if failed && !out.iter().any(|c| matches!(c.status.as_str(), "failed" | "timeout")) {
                out.push(RecordedCheck {
                    name: "verification".into(),
                    status: "failed".into(),
                    duration_ms: None,
                    detail: None,
                });
            }
            break;
        }
    }

    // Runtime timings or a runtime verify line are evidence. A model can request
    // a test, quote a command or print output without a check ever completing.
    if !seen.contains("e2e") && crate::runtime::has_playwright(tree) {
        out.push(RecordedCheck {
            name: "e2e".into(),
            status: "skipped".into(),
            duration_ms: None,
            detail: Some("No Playwright result was recorded for this run.".into()),
        });
    }

    if warning_count > 0 && seen.insert("gates".into()) {
        out.push(RecordedCheck {
            name: "gates".into(),
            status: "warning".into(),
            duration_ms: None,
            detail: Some(format!("{warning_count} verification warning(s) recorded")),
        });
    }
    out
}

/// Build the persisted end-of-run [`RunSummaryReport`].
pub fn compile_run_summary(
    tree: &Path,
    records: &Records,
    run_id: &str,
    run: &Run,
    timings: &[Timing],
) -> RunSummaryReport {
    let changes = records.changes(run_id).unwrap_or_default();
    let mut files = Vec::new();
    let mut file_seen = BTreeSet::new();
    let mut warning_count = 0usize;
    for ch in &changes {
        if ch.kind == ChangeKind::GateWarning {
            warning_count += 1;
        }
        if matches!(ch.kind, ChangeKind::PageBuilt | ChangeKind::PageRepaired | ChangeKind::SharedRepaired) {
            for f in &ch.files {
                if !tm_core::is_internal_path(f) && file_seen.insert(f.clone()) {
                    files.push(f.clone());
                }
            }
        }
    }
    let transcript = records.transcript(run_id).unwrap_or_default();
    let plan_summary = run.plan.as_ref().map(|p| p.summary.as_str()).unwrap_or("");
    let (takeaway, pending) = extract_agent_takeaway_and_notes(&transcript, plan_summary, &files);
    files.truncate(30);
    let checks = checks_from_timings_and_transcript(tree, timings, &transcript, warning_count);

    RunSummaryReport {
        takeaway,
        files,
        checks,
        pending,
        generated_at: crate::time::rfc3339_now(),
    }
}

/// Enrich a [`RunSummaryReport`] with live pending items (unmerged branches, swarm workers,
/// approvals, interactions, elicitations, queued notes, unmet goals, skipped E2E, failed checks).
pub fn enrich_live_pending(
    project: &Path,
    records: &Records,
    live: &Live,
    run_id: &str,
    run: &Run,
    status: &Value,
    mut base: RunSummaryReport,
) -> RunSummaryReport {
    // Older completed runs may have persisted a report before machine files were excluded.
    base.files.retain(|file| !tm_core::is_internal_path(file));
    base.takeaway.truncate(before_plan(&base.takeaway).len());
    let mut live_pending = Vec::new();

    for (pid, pstate) in &run.pages {
        if matches!(pstate.state, PageState::Failed | PageState::Flagged) {
            live_pending.push(PendingItem {
                kind: "unit".into(),
                title: format!("Unit `{pid}` {}", if pstate.state == PageState::Failed { "failed" } else { "flagged" }),
                detail: Some("Inspect transcript or retry/steer this unit.".into()),
                action: Some("stream".into()),
            });
        }
    }

    for chk in &mut base.checks {
        // Older reports inferred results from arbitrary agent text and
        // interpreted every gate warning as an explicit waiver.
        if chk.name == "e2e" && chk.detail.as_deref() == Some(LEGACY_AGENT_E2E) {
            chk.status = "skipped".into();
            chk.detail = Some("This older report has no confirmed Playwright result.".into());
        }
        if chk.name == "gates" && chk.status == "waived"
            && chk.detail.as_deref().is_some_and(|d| d.ends_with("repeated verification warning(s) waived"))
        {
            chk.status = "warning".into();
            chk.detail = None;
        }
        if chk.status == "failed" {
            live_pending.push(PendingItem {
                kind: "check".into(),
                title: format!("`{}` check failed", chk.name),
                detail: chk.detail.clone(),
                action: Some("review".into()),
            });
        } else if chk.status == "timeout" || chk.status == "warning" {
            live_pending.push(PendingItem {
                kind: "check".into(),
                title: if chk.status == "timeout" {
                    format!("{} timed out", chk.name)
                } else {
                    "Review verification warnings".into()
                },
                detail: chk.detail.clone(),
                action: Some("review".into()),
            });
        } else if chk.status == "waived" {
            live_pending.push(PendingItem {
                kind: "check".into(),
                title: "Waived gate warnings remain".into(),
                detail: chk.detail.clone(),
                action: Some("review".into()),
            });
        } else if chk.name == "e2e" && chk.status == "skipped" {
            live_pending.push(PendingItem {
                kind: "e2e".into(),
                title: "No confirmed Playwright result".into(),
                detail: chk.detail.clone(),
                action: Some("followup".into()),
            });
        }
    }

    if let Some(branch) = status.get("branch").and_then(Value::as_str).filter(|b| !b.is_empty()) {
        let merged = status.get("merged").and_then(Value::as_bool).unwrap_or(false);
        let undone = status.get("undone").and_then(Value::as_bool).unwrap_or(false);
        if !merged && !undone {
            live_pending.push(PendingItem {
                kind: "branch".into(),
                title: format!("Branch `{branch}` not merged yet"),
                detail: Some("Review changes, open a pull request, or merge into base.".into()),
                action: Some("review".into()),
            });
        }
    }

    let board = crate::swarm::load_board(project, run_id);
    for w in board.workers.values() {
        if matches!(w.state.as_str(), "working" | "waiting") {
            live_pending.push(PendingItem {
                kind: "swarm".into(),
                title: format!("Swarm worker `@{}` still {}", w.name, w.state),
                detail: w.summary.clone(),
                action: Some("swarm".into()),
            });
        } else if w.state != "killed" && !w.merged && w.branch.is_some() {
            live_pending.push(PendingItem {
                kind: "swarm".into(),
                title: format!("Swarm branch for `@{}` unmerged", w.name),
                detail: w.branch.clone(),
                action: Some("swarm".into()),
            });
        }
    }

    let approvals = live.approvals.list(Some(run_id));
    if !approvals.is_empty() {
        live_pending.push(PendingItem {
            kind: "approval".into(),
            title: format!("{} tool approval(s) waiting", approvals.len()),
            detail: None,
            action: Some("stream".into()),
        });
    }

    let interactions = crate::agent_tools::InteractionBroker::global().pending(Some(run_id));
    if !interactions.is_empty() {
        live_pending.push(PendingItem {
            kind: "interaction".into(),
            title: format!("{} agent question / secret request waiting", interactions.len()),
            detail: interactions.first().map(|i| i.prompt.chars().take(120).collect()),
            action: Some("interaction".into()),
        });
    }

    let elicitations = crate::mcp_http::list_elicitations(Some(run_id));
    if !elicitations.is_empty() {
        live_pending.push(PendingItem {
            kind: "elicitation".into(),
            title: format!("{} MCP confirmation / form waiting", elicitations.len()),
            detail: elicitations.first().map(|e| e.message.chars().take(120).collect()),
            action: Some("interaction".into()),
        });
    }

    let undelivered: Vec<_> = live.notes(run_id).into_iter().filter(|n| !n.delivered).collect();
    if !undelivered.is_empty() {
        live_pending.push(PendingItem {
            kind: "note".into(),
            title: format!("{} follow-up note(s) queued", undelivered.len()),
            detail: undelivered.first().map(|n| n.text.chars().take(120).collect()),
            action: None,
        });
    }

    if let Ok(Some(goal)) = records.goal(run_id)
        && goal.state != "met"
    {
        live_pending.push(PendingItem {
            kind: "goal".into(),
            title: format!("Goal `{}` is `{}`", goal.condition, goal.state),
            detail: goal.last_check,
            action: None,
        });
    }

    let touched_ui = base.files.iter().any(|f| {
        [".tsx", ".jsx", ".html", ".css", ".scss", ".vue", ".svelte", ".astro"]
            .iter()
            .any(|ext| f.ends_with(ext))
    });
    let smoke_passed = base.checks.iter().any(|c| matches!(c.name.as_str(), "smoke" | "browser" | "e2e") && c.status == "passed");
    if touched_ui && !smoke_passed && records.screenshots(run_id).unwrap_or_default().is_empty() {
        live_pending.push(PendingItem {
            kind: "preview".into(),
            title: "Live UI preview & visual checks not verified yet".into(),
            detail: Some("Launch Live Preview to inspect desktop and mobile views before shipping.".into()),
            action: Some("preview".into()),
        });
    }

    let touched_manifest = base.files.iter().any(|f| {
        let name = f.rsplit('/').next().unwrap_or(f);
        matches!(name, "package.json" | "Cargo.toml" | "pyproject.toml")
    });
    if touched_manifest {
        live_pending.push(PendingItem {
            kind: "ship".into(),
            title: "Package manifest modified — publish dry-run available".into(),
            detail: Some("Open Ship / Server to inspect publish readiness or run --dry-run.".into()),
            action: Some("ship".into()),
        });
    }

    // Preserve model-reported follow-up items while avoiding duplicate titles.
    let mut seen_titles: BTreeSet<String> = live_pending.iter().map(|i| i.title.clone()).collect();
    for item in base.pending.drain(..) {
        if item.kind == "followup" && seen_titles.insert(item.title.clone()) {
            live_pending.push(item);
        }
    }
    base.pending = live_pending;
    base
}

#[cfg(test)]
mod summary_tests {
    use super::*;
    use std::sync::Arc;
    use serde_json::json;
    use tm_core::ChangeEntry;

    #[test]
    fn summaries_leave_the_planner_payload_in_the_transcript() {
        let entries = [
            json!({"kind":"text", "agent":{"id":"master"}, "text":"Planned a shop.\n\n{\"contra"}),
            json!({"kind":"text", "agent":{"id":"master"}, "text":"cts\":[],\"pages\":[]}"}),
        ];
        let (summary, _) = extract_agent_takeaway_and_notes(&entries, "", &[]);
        assert_eq!(summary, "Planned a shop.");
        assert_eq!(before_plan("First line.\n```json\n{ \"units\": [ …"), "First line.");
        let example = "Output example\n{\"count\": 3}";
        assert_eq!(before_plan(example), example);
    }

    #[test]
    fn report_requires_a_runtime_verdict_and_preserves_timeouts() {
        let temp = std::env::temp_dir().join(format!("tm-checks-{}", std::process::id()));
        let transcript = [
            json!({"agent":{"id":"runtime"}, "kind":"output", "text":"verify: no checks apply"}),
            json!({"kind":"tool_call", "input":"await e2e()"}),
            json!({"kind":"tool_result", "output":"playwright test"}),
        ];
        assert!(checks_from_timings_and_transcript(&temp, &[], &transcript, 0).is_empty());
        let timings = [Timing::new("type check", Duration::from_secs(90), "timeout")];
        let checks = checks_from_timings_and_transcript(&temp, &timings, &transcript, 1);
        assert_eq!(checks[0].status, "timeout");
        assert_eq!(checks[1].status, "warning");

        let old = [json!({"agent":{"id":"runtime"}, "kind":"output",
            "text":"verify: failed — type check 1.0s ok, smoke 0.1s skipped (failed to start), e2e 90.0s timeout"})];
        let checks = checks_from_timings_and_transcript(&temp, &[], &old, 0);
        assert_eq!(checks[0].name, "type check");
        assert_eq!(checks[0].status, "passed");
        assert_eq!(checks[1].status, "skipped");
        assert_eq!(checks[2].status, "timeout");
        assert_eq!(checks.len(), 3);
    }

    #[test]
    fn compile_and_enrich_report_surfaces_takeaway_checks_and_live_pending() {
        let dir = std::env::temp_dir().join(format!("tm-report-summary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("playwright.config.ts"), "export default {};").unwrap();
        let store = Arc::new(crate::store::FileStore::in_project(&dir));
        let records = Records::new(store.clone());
        let live = Live::new(store);

        let run_id = "rep-1";
        records
            .save_changes(
                run_id,
                &[ChangeEntry {
                    at: "2026-12-08T10:00:00Z".into(),
                    kind: ChangeKind::PageBuilt,
                    page: Some("agent".into()),
                    commit: None,
                    model: None,
                    files: vec!["src/app.tsx".into()],
                    keys: vec![],
                    summary: "Built app".into(),
                }],
            )
            .unwrap();

        live.push(
            run_id,
            &json!({ "id": "agent", "role": "worker" }),
            "text",
            json!({
                "text": "Updated the checkout summary card.\n\nPending:\n- Verify webhook retries against staging\nRELEASE unit:agent"
            }),
        );
        live.flush(run_id);

        let run = Run::new(2);
        let timings = vec![Timing::new("test", Duration::from_millis(450), "ok")];
        let base = compile_run_summary(&dir, &records, run_id, &run, &timings);
        assert!(base.takeaway.contains("Updated the checkout summary card"), "{}", base.takeaway);
        assert!(!base.takeaway.contains("RELEASE unit:agent"));
        assert_eq!(base.files, vec!["src/app.tsx"]);
        assert!(base.checks.iter().any(|c| c.name == "test" && c.status == "passed"));
        assert!(base.checks.iter().any(|c| c.name == "e2e" && c.status == "skipped"));
        assert!(base.pending.iter().any(|p| p.title.contains("Verify webhook retries")));

        let _ = live.add_note(run_id, "master", "Check mobile viewport");
        let status = json!({ "branch": "tm/checkout", "merged": false });
        let mut old = base;
        let check = old.checks.iter_mut().find(|c| c.name == "e2e").unwrap();
        check.status = "passed".into();
        check.detail = Some(LEGACY_AGENT_E2E.into());
        let enriched = enrich_live_pending(&dir, &records, &live, run_id, &run, &status, old);
        assert!(enriched.checks.iter().any(|c| c.name == "e2e" && c.status == "skipped"));
        assert!(enriched.pending.iter().any(|p| p.kind == "branch"));
        assert!(enriched.pending.iter().any(|p| p.kind == "e2e"));
        assert!(enriched.pending.iter().any(|p| p.kind == "note"));
        assert!(enriched.pending.iter().any(|p| p.kind == "followup"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
