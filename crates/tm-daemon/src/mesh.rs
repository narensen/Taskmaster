//! Remote Runner Mesh & Environment registry (Items 3.13 & 4.8).
//!
//! Manages remote headless `tm-daemon` nodes (over HTTPS / Tailscale / mTLS) for worktree
//! offloading (3.13) and remote daemon environment switching (4.8). Pairing tokens are stored
//! through [`crate::secrets::OsKeychain`] and are NEVER returned in API JSON responses.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::secrets::{OsKeychain, SecretVault};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteNode {
    pub id: String,
    pub name: String,
    /// `https://host:port` or `http://127.0.0.1:port` (for local tests).
    pub url: String,
    /// `runner` (offload worktrees) or `environment` (switchable remote daemon).
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default = "default_slots")]
    pub max_parallel: usize,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Always computed dynamically — never contains the secret token itself.
    #[serde(default)]
    pub has_token: bool,
}

fn default_kind() -> String {
    "runner".into()
}
fn default_slots() -> usize {
    4
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeHealth {
    pub id: String,
    pub reachable: bool,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn store_path(project: &Path, filename: &str) -> PathBuf {
    project.join(".taskmaster").join(filename)
}

pub fn list_nodes(project: &Path, filename: &str) -> Vec<RemoteNode> {
    let path = store_path(project, filename);
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_nodes(project: &Path, filename: &str, nodes: &[RemoteNode]) -> anyhow::Result<()> {
    let path = store_path(project, filename);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(nodes)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn upsert_node(
    project: &Path,
    filename: &str,
    vault: &dyn SecretVault,
    mut node: RemoteNode,
    token: Option<&str>,
) -> anyhow::Result<RemoteNode> {
    if node.name.trim().is_empty() {
        anyhow::bail!("node name cannot be empty");
    }
    let url = node.url.trim();
    if !is_allowed_node_url(url) {
        anyhow::bail!("remote URL must use https://, Tailscale (100.64.0.0/10 or *.ts.net), or localhost");
    }
    node.url = url.trim_end_matches('/').to_string();
    if node.id.trim().is_empty() {
        node.id = crate::secret::random_hex(5)?;
    }
    if let Some(tok) = token.map(str::trim).filter(|t| !t.is_empty()) {
        vault.set("taskmaster-node", &node.id, tok)?;
        node.has_token = true;
    } else {
        node.has_token = vault.get("taskmaster-node", &node.id)?.is_some();
    }
    let mut nodes = list_nodes(project, filename);
    if let Some(existing) = nodes.iter_mut().find(|n| n.id == node.id) {
        *existing = node.clone();
    } else {
        nodes.push(node.clone());
    }
    save_nodes(project, filename, &nodes)?;
    Ok(node)
}

pub fn remove_node(
    project: &Path,
    filename: &str,
    vault: &dyn SecretVault,
    id: &str,
) -> anyhow::Result<bool> {
    let mut nodes = list_nodes(project, filename);
    let before = nodes.len();
    nodes.retain(|n| n.id != id);
    let _ = vault.delete("taskmaster-node", id);
    save_nodes(project, filename, &nodes)?;
    Ok(nodes.len() != before)
}

/// Probe a remote `tm-daemon` node's `/api/health` endpoint.
pub async fn probe_node(node: &RemoteNode) -> NodeHealth {
    let start = Instant::now();
    let id = node.id.clone();
    let url = format!("{}/api/health", node.url.trim_end_matches('/'));
    let outcome = tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build();
        match agent.get(&url).call() {
            Ok(resp) => {
                let body: serde_json::Value = resp.into_json().unwrap_or_default();
                Ok(body["version"].as_str().map(str::to_string))
            }
            Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
            Err(ureq::Error::Transport(err)) => Err(err.to_string()),
        }
    })
    .await;
    let latency_ms = start.elapsed().as_millis() as u64;
    match outcome {
        Ok(Ok(version)) => NodeHealth {
            id,
            reachable: true,
            latency_ms,
            version,
            error: None,
        },
        Ok(Err(err)) => NodeHealth {
            id,
            reachable: false,
            latency_ms,
            version: None,
            error: Some(err),
        },
        Err(err) => NodeHealth {
            id,
            reachable: false,
            latency_ms,
            version: None,
            error: Some(err.to_string()),
        },
    }
}

pub fn default_vault() -> OsKeychain {
    OsKeychain::new(OsKeychain::default_path())
}

/// Allow HTTPS URLs, loopback URLs for local dev/testing, and private Tailscale URLs
/// (`100.64.0.0/10` or `*.ts.net`, already WireGuard-encrypted at L3).
pub fn is_allowed_node_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1" {
        return true;
    }
    if host.to_ascii_lowercase().ends_with(".ts.net") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, _, _] = ip.octets();
        return a == 100 && (64..=127).contains(&b);
    }
    false
}

// ---------- Self-Hosted Orbs: Enrolled Remote Runners, Heartbeats & NAT-Safe Job Queue ----------

const ENROLLMENTS_FILE: &str = "runner_enrollments.json";
const ENROLLED_RUNNERS_FILE: &str = "enrolled_runners.json";
const RUNNER_JOBS_FILE: &str = "runner_jobs.json";
const RUNNER_ONLINE_SECS: u64 = 90;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollmentOffer {
    pub id: String,
    pub token_hash: String,
    pub label: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default = "default_slots")]
    pub max_parallel: usize,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: u64,
    #[serde(default)]
    pub used: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedEnrollment {
    pub id: String,
    pub token: String,
    pub label: String,
    pub labels: Vec<String>,
    pub max_parallel: usize,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrolledRunner {
    pub id: String,
    pub name: String,
    /// SHA-256 hash of `tmr_node_...` bearer token. Never serialized to API views.
    pub token_hash: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default = "default_slots")]
    pub max_parallel: usize,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpus: usize,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub active_jobs: usize,
    #[serde(default)]
    pub load_avg: f64,
    pub created_at: String,
    pub last_seen_at: String,
    pub last_seen_unix: u64,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnrolledRunnerView {
    pub id: String,
    pub name: String,
    pub labels: Vec<String>,
    pub max_parallel: usize,
    pub os: String,
    pub arch: String,
    pub cpus: usize,
    pub harnesses: Vec<String>,
    pub public_url: Option<String>,
    pub enabled: bool,
    pub online: bool,
    pub active_jobs: usize,
    pub load_avg: f64,
    pub created_at: String,
    pub last_seen_at: String,
}

impl EnrolledRunner {
    pub fn view(&self, now_unix: u64) -> EnrolledRunnerView {
        EnrolledRunnerView {
            id: self.id.clone(),
            name: self.name.clone(),
            labels: self.labels.clone(),
            max_parallel: self.max_parallel,
            os: self.os.clone(),
            arch: self.arch.clone(),
            cpus: self.cpus,
            harnesses: self.harnesses.clone(),
            public_url: self.public_url.clone(),
            enabled: self.enabled,
            online: !self.revoked && now_unix.saturating_sub(self.last_seen_unix) <= RUNNER_ONLINE_SECS,
            active_jobs: self.active_jobs,
            load_avg: self.load_avg,
            created_at: self.created_at.clone(),
            last_seen_at: self.last_seen_at.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteJob {
    pub id: String,
    pub runner_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub kind: String,
    pub prompt: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    pub status: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn save_private_json<T: Serialize>(project: &Path, filename: &str, value: &T) -> anyhow::Result<()> {
    let path = store_path(project, filename);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn load_json_vec<T: for<'de> Deserialize<'de>>(project: &Path, filename: &str) -> Vec<T> {
    let Ok(bytes) = std::fs::read(store_path(project, filename)) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Mint a one-time runner enrollment token (`tmr_enroll_...`) so a remote machine can join
/// this coordinator over plain HTTPS without Tailscale or inbound firewall ports.
pub fn create_enrollment(
    project: &Path,
    label: &str,
    labels: Vec<String>,
    max_parallel: Option<usize>,
    ttl_secs: Option<u64>,
) -> anyhow::Result<CreatedEnrollment> {
    let ttl = ttl_secs.unwrap_or(1800).clamp(60, 24 * 3600);
    let now_unix = crate::owner_auth::unix_now();
    let expires_at_unix = now_unix.saturating_add(ttl);
    let expires_at = crate::time::rfc3339_after(Duration::from_secs(ttl));
    let id = format!("enr_{}", crate::secret::random_hex(5)?);
    let token = format!("tmr_enroll_{}", crate::secret::random_hex(24)?);
    let clean_label: String = label.chars().filter(|c| !c.is_control()).take(60).collect();
    let clean_label = if clean_label.trim().is_empty() {
        "Remote Runner".to_string()
    } else {
        clean_label.trim().to_string()
    };
    let slots = max_parallel.unwrap_or(4).clamp(1, 32);
    let mut offers: Vec<EnrollmentOffer> = load_json_vec(project, ENROLLMENTS_FILE);
    offers.retain(|o| !o.used && o.expires_at_unix > now_unix);
    offers.push(EnrollmentOffer {
        id: id.clone(),
        token_hash: crate::secret::fingerprint(&token),
        label: clean_label.clone(),
        labels: labels.clone(),
        max_parallel: slots,
        created_at: crate::time::rfc3339_now(),
        expires_at: expires_at.clone(),
        expires_at_unix,
        used: false,
    });
    save_private_json(project, ENROLLMENTS_FILE, &offers)?;
    Ok(CreatedEnrollment {
        id,
        token,
        label: clean_label,
        labels,
        max_parallel: slots,
        expires_at,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisterRunnerRequest {
    pub enrollment_token: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpus: usize,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default)]
    pub public_url: Option<String>,
}

/// Exchange a one-time enrollment token for a persistent runner bearer token (`tmr_node_...`).
pub fn register_runner(
    project: &Path,
    req: RegisterRunnerRequest,
) -> anyhow::Result<(EnrolledRunnerView, String)> {
    let now_unix = crate::owner_auth::unix_now();
    let hash = crate::secret::fingerprint(req.enrollment_token.trim());
    let mut offers: Vec<EnrollmentOffer> = load_json_vec(project, ENROLLMENTS_FILE);
    let Some(offer) = offers
        .iter_mut()
        .find(|o| !o.used && o.expires_at_unix > now_unix && o.token_hash == hash)
    else {
        anyhow::bail!("invalid or expired runner enrollment token");
    };
    offer.used = true;
    let default_name = offer.label.clone();
    let mut merged_labels = offer.labels.clone();
    for l in req.labels {
        if !l.trim().is_empty() && !merged_labels.contains(&l) {
            merged_labels.push(l);
        }
    }
    let slots = req.max_parallel.unwrap_or(offer.max_parallel).clamp(1, 32);
    save_private_json(project, ENROLLMENTS_FILE, &offers)?;

    if let Some(ref url) = req.public_url
        && !url.trim().is_empty()
        && !is_allowed_node_url(url.trim())
    {
        anyhow::bail!("runner public_url must use https://, Tailscale, or localhost");
    }

    let runner_id = format!("orb_{}", crate::secret::random_hex(6)?);
    let runner_token = format!("tmr_node_{}", crate::secret::random_hex(32)?);
    let name = if req.name.trim().is_empty() {
        default_name
    } else {
        req.name.trim().chars().filter(|c| !c.is_control()).take(60).collect()
    };
    let now_str = crate::time::rfc3339_now();
    let runner = EnrolledRunner {
        id: runner_id,
        name,
        token_hash: crate::secret::fingerprint(&runner_token),
        labels: merged_labels,
        max_parallel: slots,
        os: req.os.trim().to_string(),
        arch: req.arch.trim().to_string(),
        cpus: req.cpus,
        harnesses: req.harnesses,
        public_url: req.public_url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty()),
        enabled: true,
        active_jobs: 0,
        load_avg: 0.0,
        created_at: now_str.clone(),
        last_seen_at: now_str,
        last_seen_unix: now_unix,
        revoked: false,
    };
    let view = runner.view(now_unix);
    let mut runners: Vec<EnrolledRunner> = load_json_vec(project, ENROLLED_RUNNERS_FILE);
    runners.push(runner);
    save_private_json(project, ENROLLED_RUNNERS_FILE, &runners)?;
    Ok((view, runner_token))
}

pub fn authenticate_runner(project: &Path, runner_id: &str, token: &str) -> bool {
    let hash = crate::secret::fingerprint(token.trim());
    let runners: Vec<EnrolledRunner> = load_json_vec(project, ENROLLED_RUNNERS_FILE);
    runners
        .iter()
        .any(|r| r.id == runner_id && !r.revoked && r.enabled && crate::owner_auth::constant_time_eq(r.token_hash.as_bytes(), hash.as_bytes()))
}

pub fn heartbeat_runner(
    project: &Path,
    runner_id: &str,
    active_jobs: usize,
    load_avg: f64,
    harnesses: Option<Vec<String>>,
    public_url: Option<String>,
) -> anyhow::Result<EnrolledRunnerView> {
    let now_unix = crate::owner_auth::unix_now();
    let mut runners: Vec<EnrolledRunner> = load_json_vec(project, ENROLLED_RUNNERS_FILE);
    let Some(runner) = runners.iter_mut().find(|r| r.id == runner_id && !r.revoked) else {
        anyhow::bail!("unknown or revoked runner `{runner_id}`");
    };
    runner.active_jobs = active_jobs;
    runner.load_avg = load_avg;
    if let Some(h) = harnesses {
        runner.harnesses = h;
    }
    if let Some(u) = public_url {
        let trimmed = u.trim().trim_end_matches('/').to_string();
        if !trimmed.is_empty() && is_allowed_node_url(&trimmed) {
            runner.public_url = Some(trimmed);
        }
    }
    runner.last_seen_unix = now_unix;
    runner.last_seen_at = crate::time::rfc3339_now();
    let view = runner.view(now_unix);
    save_private_json(project, ENROLLED_RUNNERS_FILE, &runners)?;
    Ok(view)
}

pub fn list_enrolled_runners(project: &Path) -> Vec<EnrolledRunnerView> {
    let now_unix = crate::owner_auth::unix_now();
    load_json_vec::<EnrolledRunner>(project, ENROLLED_RUNNERS_FILE)
        .into_iter()
        .filter(|r| !r.revoked)
        .map(|r| r.view(now_unix))
        .collect()
}

pub fn revoke_enrolled_runner(project: &Path, runner_id: &str) -> anyhow::Result<bool> {
    let mut runners: Vec<EnrolledRunner> = load_json_vec(project, ENROLLED_RUNNERS_FILE);
    let Some(r) = runners.iter_mut().find(|r| r.id == runner_id && !r.revoked) else {
        return Ok(false);
    };
    r.revoked = true;
    save_private_json(project, ENROLLED_RUNNERS_FILE, &runners)?;
    Ok(true)
}

pub fn enqueue_job(
    project: &Path,
    runner_id: &str,
    run_id: Option<String>,
    kind: &str,
    prompt: &str,
    payload: serde_json::Value,
) -> anyhow::Result<RemoteJob> {
    let runners: Vec<EnrolledRunner> = load_json_vec(project, ENROLLED_RUNNERS_FILE);
    if !runners.iter().any(|r| r.id == runner_id && !r.revoked) {
        anyhow::bail!("unknown runner `{runner_id}`");
    }
    let job = RemoteJob {
        id: format!("job_{}", crate::secret::random_hex(6)?),
        runner_id: runner_id.to_string(),
        run_id,
        kind: if kind.trim().is_empty() { "run".into() } else { kind.trim().to_string() },
        prompt: prompt.to_string(),
        payload,
        status: "queued".into(),
        created_at: crate::time::rfc3339_now(),
        claimed_at: None,
        finished_at: None,
        exit_code: None,
        output: None,
        error: None,
    };
    let mut jobs: Vec<RemoteJob> = load_json_vec(project, RUNNER_JOBS_FILE);
    jobs.push(job.clone());
    if jobs.len() > 256 {
        let excess = jobs.len() - 256;
        jobs.drain(0..excess);
    }
    save_private_json(project, RUNNER_JOBS_FILE, &jobs)?;
    Ok(job)
}

pub fn poll_next_job(project: &Path, runner_id: &str) -> anyhow::Result<Option<RemoteJob>> {
    let mut jobs: Vec<RemoteJob> = load_json_vec(project, RUNNER_JOBS_FILE);
    let Some(job) = jobs.iter_mut().find(|j| j.runner_id == runner_id && j.status == "queued") else {
        return Ok(None);
    };
    job.status = "running".into();
    job.claimed_at = Some(crate::time::rfc3339_now());
    let claimed = job.clone();
    save_private_json(project, RUNNER_JOBS_FILE, &jobs)?;
    Ok(Some(claimed))
}

pub fn report_job(
    project: &Path,
    runner_id: &str,
    job_id: &str,
    status: &str,
    exit_code: Option<i32>,
    output: Option<String>,
    error: Option<String>,
) -> anyhow::Result<RemoteJob> {
    let mut jobs: Vec<RemoteJob> = load_json_vec(project, RUNNER_JOBS_FILE);
    let Some(job) = jobs.iter_mut().find(|j| j.id == job_id && j.runner_id == runner_id) else {
        anyhow::bail!("unknown job `{job_id}` for runner `{runner_id}`");
    };
    job.status = match status.trim() {
        "done" | "failed" | "cancelled" | "running" => status.trim().to_string(),
        _ => "done".to_string(),
    };
    job.exit_code = exit_code;
    job.output = output;
    job.error = error;
    if job.status != "running" {
        job.finished_at = Some(crate::time::rfc3339_now());
    }
    let updated = job.clone();
    save_private_json(project, RUNNER_JOBS_FILE, &jobs)?;
    Ok(updated)
}

pub fn list_jobs(project: &Path, runner_id: Option<&str>) -> Vec<RemoteJob> {
    let mut jobs: Vec<RemoteJob> = load_json_vec(project, RUNNER_JOBS_FILE);
    if let Some(id) = runner_id {
        jobs.retain(|j| j.runner_id == id);
    }
    jobs.reverse();
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_https_localhost_and_tailscale_node_urls_only() {
        assert!(is_allowed_node_url("https://oracle.example.com:8737"));
        assert!(is_allowed_node_url("http://127.0.0.1:8737"));
        assert!(is_allowed_node_url("http://localhost:8737"));
        assert!(is_allowed_node_url("http://100.64.0.1:47737"));
        assert!(is_allowed_node_url("http://100.127.255.254:47737"));
        assert!(is_allowed_node_url("http://oracle-arm.tailnet-abc.ts.net:47737"));
        assert!(!is_allowed_node_url("http://100.63.0.1:47737"));
        assert!(!is_allowed_node_url("http://100.128.0.1:47737"));
        assert!(!is_allowed_node_url("http://192.168.1.50:47737"));
        assert!(!is_allowed_node_url("http://evil.example.com"));
        assert!(!is_allowed_node_url("ftp://100.64.0.1"));
    }

    #[test]
    fn node_upsert_stores_token_in_vault_and_never_serializes_it() {
        let dir = std::env::temp_dir().join(format!("tm-mesh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = OsKeychain::new(dir.join("vault.json"));

        let saved = upsert_node(
            &dir,
            "runners.json",
            &vault,
            RemoteNode {
                id: "gpu-1".into(),
                name: "Linux Build Box".into(),
                url: "https://build.ts.net:7420".into(),
                kind: "runner".into(),
                labels: vec!["linux".into(), "rust".into()],
                max_parallel: 8,
                enabled: true,
                has_token: false,
            },
            Some("secret-pairing-token-123456"),
        )
        .unwrap();
        assert!(saved.has_token);

        let raw = std::fs::read_to_string(dir.join(".taskmaster/runners.json")).unwrap();
        assert!(!raw.contains("secret-pairing-token-123456"));
        assert_eq!(list_nodes(&dir, "runners.json").len(), 1);
        assert!(remove_node(&dir, "runners.json", &vault, "gpu-1").unwrap());
        assert!(list_nodes(&dir, "runners.json").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
