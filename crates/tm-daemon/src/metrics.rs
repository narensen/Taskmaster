//! Observability: Prometheus `/metrics` exposition, structured span tracing, and
//! monthly project spend aggregation with budget alerts (Item 3.8).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tm_core::{Event, WorkerOutcome, totals};

use crate::store::Records;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PressureLevel {
    None,
    Elevated,
    Severe,
}

impl PressureLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Elevated => "elevated",
            Self::Severe => "severe",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostPressure {
    pub overall: PressureLevel,
    pub memory: PressureLevel,
    pub cpu: PressureLevel,
    pub io: PressureLevel,
    pub disk: PressureLevel,
    pub memory_used_pct: Option<f64>,
    pub cpu_psi_avg60: Option<f64>,
    pub io_psi_avg60: Option<f64>,
    pub disk_free_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub warning: Option<String>,
}

fn parse_psi_line(content: &str, key: &str) -> Option<f64> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(key) {
            for part in trimmed.split_whitespace() {
                if let Some(val) = part.strip_prefix("avg60=")
                    && let Ok(n) = val.parse::<f64>()
                {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn classify_disk_pressure(free: u64, total: u64) -> PressureLevel {
    const GIB: u64 = 1024 * 1024 * 1024;
    if total == 0 {
        return PressureLevel::None;
    }
    let severe_thresh = (5 * GIB).min((total / 20).max(1));
    let elevated_thresh = (20 * GIB).min(((total * 15) / 100).max(1));
    if free <= severe_thresh {
        PressureLevel::Severe
    } else if free <= elevated_thresh {
        PressureLevel::Elevated
    } else {
        PressureLevel::None
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_df_kb(out: &str) -> Option<(u64, u64)> {
    // POSIX `df -k -P <path>`: header line, then `<fs> <1024-blocks> <used> <available> <cap%> <mount>`.
    let line = out.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let total_kb = cols[1].parse::<u64>().ok()?;
    let avail_kb = cols[3].parse::<u64>().ok()?;
    Some((avail_kb.saturating_mul(1024), total_kb.saturating_mul(1024)))
}

fn read_cgroup_memory_pct() -> Option<f64> {
    let max_raw = std::fs::read_to_string("/sys/fs/cgroup/memory.max").ok()?;
    let max_bytes: u64 = max_raw.trim().parse().ok()?;
    if max_bytes == 0 {
        return None;
    }
    let cur_raw = std::fs::read_to_string("/sys/fs/cgroup/memory.current").ok()?;
    let cur_bytes: u64 = cur_raw.trim().parse().ok()?;
    Some((cur_bytes as f64 / max_bytes as f64) * 100.0)
}

fn read_proc_mem_pct() -> Option<f64> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|n| n.parse().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|n| n.parse().ok());
        }
    }
    let (Some(tot), Some(avail)) = (total_kb, avail_kb) else { return None };
    if tot == 0 {
        return None;
    }
    Some(((tot.saturating_sub(avail)) as f64 / tot as f64) * 100.0)
}

fn sample_disk_bytes(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        let out = std::process::Command::new("df")
            .args(["-k", "-P"])
            .arg(path)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_df_kb(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Sample host memory, CPU, I/O, and disk pressure (cached for 10s to keep polling O(1)).
pub fn sample_host_pressure(path: &Path) -> HostPressure {
    static CACHE: OnceLock<Mutex<Option<(Instant, PathBuf, HostPressure)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, cached_path, snap)) = cache.lock().unwrap().as_ref()
        && at.elapsed() < Duration::from_secs(10)
        && cached_path == path
    {
        return snap.clone();
    }

    let mem_psi = std::fs::read_to_string("/proc/pressure/memory")
        .ok()
        .and_then(|s| parse_psi_line(&s, "some"));
    let cpu_psi = std::fs::read_to_string("/proc/pressure/cpu")
        .ok()
        .and_then(|s| parse_psi_line(&s, "some"));
    let io_psi = std::fs::read_to_string("/proc/pressure/io")
        .ok()
        .and_then(|s| parse_psi_line(&s, "full"));

    let memory_used_pct = read_cgroup_memory_pct().or_else(read_proc_mem_pct);
    let memory = if mem_psi.is_some_and(|v| v >= 40.0) || memory_used_pct.is_some_and(|p| p >= 95.0) {
        PressureLevel::Severe
    } else if mem_psi.is_some_and(|v| v >= 15.0) || memory_used_pct.is_some_and(|p| p >= 85.0) {
        PressureLevel::Elevated
    } else {
        PressureLevel::None
    };

    let cpu = if cpu_psi.is_some_and(|v| v >= 60.0) {
        PressureLevel::Severe
    } else if cpu_psi.is_some_and(|v| v >= 25.0) {
        PressureLevel::Elevated
    } else {
        PressureLevel::None
    };

    let io = if io_psi.is_some_and(|v| v >= 40.0) {
        PressureLevel::Severe
    } else if io_psi.is_some_and(|v| v >= 15.0) {
        PressureLevel::Elevated
    } else {
        PressureLevel::None
    };

    let (disk_free_bytes, disk_total_bytes, disk) = match sample_disk_bytes(path) {
        Some((free, total)) => (Some(free), Some(total), classify_disk_pressure(free, total)),
        None => (None, None, PressureLevel::None),
    };

    let overall = memory.max(cpu).max(io).max(disk);
    let mut parts = Vec::new();
    if memory != PressureLevel::None {
        parts.push(match memory_used_pct {
            Some(p) => format!("memory {p:.0}%"),
            None => "memory pressure".into(),
        });
    }
    if cpu != PressureLevel::None {
        parts.push("CPU contention".into());
    }
    if io != PressureLevel::None {
        parts.push("disk I/O pressure".into());
    }
    if disk != PressureLevel::None
        && let Some(free) = disk_free_bytes
    {
        let gib = free as f64 / (1024.0 * 1024.0 * 1024.0);
        parts.push(format!("{gib:.1} GiB free disk"));
    }
    let warning = (!parts.is_empty()).then(|| format!("Host resource warning ({}): {}", overall.as_str(), parts.join(" · ")));

    let snap = HostPressure {
        overall,
        memory,
        cpu,
        io,
        disk,
        memory_used_pct,
        cpu_psi_avg60: cpu_psi,
        io_psi_avg60: io_psi,
        disk_free_bytes,
        disk_total_bytes,
        warning,
    };
    *cache.lock().unwrap() = Some((Instant::now(), path.to_path_buf(), snap.clone()));
    snap
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonthlySpendReport {
    pub current_month: String,
    pub current_month_usd: f64,
    pub alert_threshold_usd: Option<f64>,
    pub alert_triggered: bool,
    pub by_month: BTreeMap<String, f64>,
    pub total_runs: usize,
    pub total_calls: u64,
}

/// Render Prometheus text format metrics for `GET /metrics`.
pub fn render_prometheus(records: &Records, active_runs: usize) -> String {
    let run_ids = records.run_ids().unwrap_or_default();
    let mut total_calls = 0u64;
    let mut total_tokens = 0u64;
    let mut total_cache_read = 0u64;
    let mut total_cost_usd = 0.0f64;
    let mut total_seconds = 0.0f64;
    let mut total_check_failures = 0u64;
    let mut runs_done = 0u64;
    let mut runs_failed = 0u64;

    for id in &run_ids {
        if let Ok(entries) = records.ledger(id) {
            let sum = totals(&entries);
            total_calls += sum.calls;
            total_tokens += sum.tokens;
            total_cache_read += sum.cache_read;
            total_cost_usd += sum.cost_usd;
            total_seconds += sum.seconds;
        }
        if let Ok(events) = records.events(id) {
            total_check_failures += events
                .iter()
                .filter(|ev| matches!(ev, Event::WorkerFinished { outcome: WorkerOutcome::CheckFailed { .. }, .. }))
                .count() as u64;
        }
        if let Ok(Some(status)) = records.status(id) {
            match status["phase"].as_str() {
                Some("done") => runs_done += 1,
                Some("failed") => runs_failed += 1,
                _ => {}
            }
        }
    }

    format!(
        "# HELP taskmaster_runs_total Total recorded runs in the open project.\n\
         # TYPE taskmaster_runs_total counter\n\
         taskmaster_runs_total {}\n\
         # HELP taskmaster_runs_by_outcome Recorded runs by terminal outcome.\n\
         # TYPE taskmaster_runs_by_outcome counter\n\
         taskmaster_runs_by_outcome{{outcome=\"done\"}} {runs_done}\n\
         taskmaster_runs_by_outcome{{outcome=\"failed\"}} {runs_failed}\n\
         # HELP taskmaster_active_runs Currently running orchestrations.\n\
         # TYPE taskmaster_active_runs gauge\n\
         taskmaster_active_runs {active_runs}\n\
         # HELP taskmaster_agent_calls_total Total agent calls across runs.\n\
         # TYPE taskmaster_agent_calls_total counter\n\
         taskmaster_agent_calls_total {total_calls}\n\
         # HELP taskmaster_tokens_total Total tokens processed (including cache reads).\n\
         # TYPE taskmaster_tokens_total counter\n\
         taskmaster_tokens_total {total_tokens}\n\
         # HELP taskmaster_cache_read_tokens_total Total tokens served from provider prompt cache.\n\
         # TYPE taskmaster_cache_read_tokens_total counter\n\
         taskmaster_cache_read_tokens_total {total_cache_read}\n\
         # HELP taskmaster_cost_usd_total Cumulative recorded USD spend.\n\
         # TYPE taskmaster_cost_usd_total counter\n\
         taskmaster_cost_usd_total {total_cost_usd:.6}\n\
         # HELP taskmaster_agent_seconds_total Cumulative agent wall seconds.\n\
         # TYPE taskmaster_agent_seconds_total counter\n\
         taskmaster_agent_seconds_total {total_seconds:.3}\n\
         # HELP taskmaster_check_failures_total Total check failures across runs.\n\
         # TYPE taskmaster_check_failures_total counter\n\
         taskmaster_check_failures_total {total_check_failures}\n",
        run_ids.len()
    )
}

/// Aggregate USD spend by calendar month (`YYYY-MM`) and flag when current-month spend
/// exceeds `alert_threshold_usd`.
pub fn monthly_spend(records: &Records, alert_threshold_usd: Option<f64>) -> MonthlySpendReport {
    let now = crate::time::rfc3339_now();
    let current_month = now.get(0..7).unwrap_or("unknown").to_string();
    let mut by_month: BTreeMap<String, f64> = BTreeMap::new();
    let run_ids = records.run_ids().unwrap_or_default();
    let mut total_calls = 0u64;

    for id in &run_ids {
        if let Ok(entries) = records.ledger(id) {
            for e in entries {
                total_calls += 1;
                if let Some(usd) = e.cost_usd {
                    let month = e.at.get(0..7).filter(|m| m.len() == 7).unwrap_or(&current_month).to_string();
                    *by_month.entry(month).or_insert(0.0) += usd;
                }
            }
        }
    }
    let current_month_usd = *by_month.get(&current_month).unwrap_or(&0.0);
    let alert_triggered = alert_threshold_usd.is_some_and(|t| t > 0.0 && current_month_usd >= t);
    MonthlySpendReport {
        current_month,
        current_month_usd,
        alert_threshold_usd,
        alert_triggered,
        by_month,
        total_runs: run_ids.len(),
        total_calls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tm_core::{LedgerEntry, Role};

    #[test]
    fn prometheus_and_monthly_spend_reflect_recorded_ledger_and_alert() {
        let dir = std::env::temp_dir().join(format!("tm-metrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let records = Records::files(&dir);
        let now = crate::time::rfc3339_now();
        records
            .charge(
                "run-1",
                &LedgerEntry {
                    at: now,
                    role: Role::Worker,
                    page: Some("a".into()),
                    harness: "grok".into(),
                    model: Some("grok-4".into()),
                    model_requested: None,
                    model_used: None,
                    input: 1000,
                    output: 200,
                    cache_read: 800,
                    cache_write: 0,
                    cost_usd: Some(12.50),
                    seconds: 4.2,
                    ok: true,
                    refused: vec![],
                    agent: Some("page:a".into()),
                    unit: None,
                    priced_by: Some("provider".into()),
                    brief_hash: None,
                    difficulty: None,
                    language: None,
                    requests: None,
                    mcp_calls: None,
                    mcp_reply_bytes: None,
                },
            )
            .unwrap();

        let prom = render_prometheus(&records, 1);
        assert!(prom.contains("taskmaster_active_runs 1"));
        assert!(prom.contains("taskmaster_agent_calls_total 1"));
        assert!(prom.contains("taskmaster_cost_usd_total 12.500000"));
        assert!(prom.contains("taskmaster_cache_read_tokens_total 800"));

        let spend = monthly_spend(&records, Some(10.0));
        assert!(spend.alert_triggered);
        assert!((spend.current_month_usd - 12.50).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_pressure_parsers_and_disk_thresholds_behave_accurately() {
        let psi = "some avg10=1.25 avg60=32.50 avg300=12.00 total=100\nfull avg10=0.00 avg60=5.10 avg300=1.00 total=10\n";
        assert_eq!(parse_psi_line(psi, "some"), Some(32.50));
        assert_eq!(parse_psi_line(psi, "full"), Some(5.10));

        let df_sample = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/nvme0n1p1 104857600 94371840 10485760 90% /\n";
        let (free, total) = parse_df_kb(df_sample).unwrap();
        assert_eq!(free, 10 * 1024 * 1024 * 1024);
        assert_eq!(total, 100 * 1024 * 1024 * 1024);
        assert_eq!(classify_disk_pressure(free, total), PressureLevel::Elevated);
        assert_eq!(classify_disk_pressure(2 * 1024 * 1024 * 1024, total), PressureLevel::Severe);
        assert_eq!(classify_disk_pressure(50 * 1024 * 1024 * 1024, total), PressureLevel::None);
    }
}
