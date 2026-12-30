//! Direct GitHub Release self-updater for `tm-daemon` / `taskmaster` and its bundled web UI.
//!
//! Checks the configured GitHub repository's releases (`narensen/Taskmaster` by default),
//! downloads the matching platform tarball and `SHA256SUMS.txt`, verifies the SHA-256 digest,
//! and runs the tarball's `install.sh --no-path` to atomically replace binaries and the web
//! bundle in place without a manual reinstall.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const DEFAULT_REPO: &str = "narensen/Taskmaster";
pub const AUTO_CHECK_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_TARBALL_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug, Clone)]
struct CachedCheck {
    repo: String,
    include_prerelease: bool,
    checked_at: Instant,
    result: UpdateCheck,
}

#[derive(Debug, Default)]
struct CheckCache {
    entry: Option<CachedCheck>,
}

impl CheckCache {
    const fn new() -> Self {
        Self { entry: None }
    }

    fn get(
        &self,
        repo: &str,
        include_prerelease: bool,
        now: Instant,
        ttl: Duration,
    ) -> Option<UpdateCheck> {
        let entry = self.entry.as_ref()?;
        if entry.repo == repo
            && entry.include_prerelease == include_prerelease
            && now.saturating_duration_since(entry.checked_at) < ttl
        {
            Some(entry.result.clone())
        } else {
            None
        }
    }

    fn put(&mut self, repo: String, include_prerelease: bool, now: Instant, result: UpdateCheck) {
        self.entry = Some(CachedCheck {
            repo,
            include_prerelease,
            checked_at: now,
            result,
        });
    }
}

static CHECK_CACHE: Mutex<CheckCache> = Mutex::new(CheckCache::new());

fn check_cache() -> MutexGuard<'static, CheckCache> {
    CHECK_CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// True when automatic update checks are disabled by environment (`TASKMASTER_OFFLINE` or
/// `TASKMASTER_NO_AUTO_UPDATE`).
pub fn auto_update_disabled_by_env() -> bool {
    if crate::settings::offline_env_enabled() {
        return true;
    }
    std::env::var("TASKMASTER_NO_AUTO_UPDATE")
        .ok()
        .is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
}

fn offline_noop_check(repo: &str) -> UpdateCheck {
    let current = current_version().to_string();
    UpdateCheck {
        repo: repo.to_string(),
        current_version: current.clone(),
        latest_version: current.clone(),
        tag: format!("v{current}"),
        update_available: false,
        prerelease: false,
        release_url: String::new(),
        published_at: None,
        notes: String::new(),
        asset_name: None,
        asset_url: None,
        sha256sums_url: None,
    }
}

/// Current compiled daemon version.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Configured GitHub `owner/repo` (`TASKMASTER_UPDATE_REPO` env var or [`DEFAULT_REPO`]).
pub fn default_repo() -> String {
    std::env::var("TASKMASTER_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| valid_repo_slug(s))
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

/// Validate a GitHub `owner/repo` slug (alphanumeric, `-`, `_`, `.`, single `/`).
pub fn valid_repo_slug(repo: &str) -> bool {
    let Some((owner, name)) = repo.trim().split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && [owner, name]
            .iter()
            .all(|part| part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheck {
    pub repo: String,
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub update_available: bool,
    pub prerelease: bool,
    pub release_url: String,
    pub published_at: Option<String>,
    pub notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub sha256sums_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub repo: String,
    pub updated_from: String,
    pub updated_to: String,
    pub bin_dir: String,
    pub restart_required: bool,
    pub verified_sha256: bool,
}

/// How much of the release has arrived. `total` is missing when the server did not say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// The install under way in this process, if there is one.
static INSTALLING: Mutex<Option<DownloadProgress>> = Mutex::new(None);

fn installing() -> MutexGuard<'static, Option<DownloadProgress>> {
    INSTALLING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Progress of the install under way, or `None` when nothing is being installed.
pub fn install_progress() -> Option<DownloadProgress> {
    *installing()
}

/// Held for the length of one install, so two of them never write over each other.
pub struct InstallSlot(());

impl InstallSlot {
    /// `None` when an install is already under way.
    pub fn claim() -> Option<Self> {
        let mut now = installing();
        if now.is_some() {
            return None;
        }
        *now = Some(DownloadProgress::default());
        Some(Self(()))
    }

    pub fn report(&self, progress: DownloadProgress) {
        *installing() = Some(progress);
    }
}

impl Drop for InstallSlot {
    fn drop(&mut self) {
        *installing() = None;
    }
}

fn platform_asset_hint() -> (&'static str, &'static str) {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        other => other,
    };
    let arch = std::env::consts::ARCH;
    (os, arch)
}

/// Parse a GitHub Release JSON object into an [`UpdateCheck`].
pub fn parse_github_release(repo: &str, release: &Value, current: &str) -> anyhow::Result<UpdateCheck> {
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("GitHub release has no tag_name")?
        .to_string();
    let latest_version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    let prerelease = release.get("prerelease").and_then(Value::as_bool).unwrap_or(false);
    let release_url = release
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let published_at = release
        .get("published_at")
        .and_then(Value::as_str)
        .map(str::to_string);
    let notes = release
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let (os, arch) = platform_asset_hint();
    let mut asset_name = None;
    let mut asset_url = None;
    let mut sha256sums_url = None;

    if let Some(assets) = release.get("assets").and_then(Value::as_array) {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(Value::as_str) else { continue };
            let Some(url) = asset.get("browser_download_url").and_then(Value::as_str) else { continue };
            if name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                sha256sums_url = Some(url.to_string());
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".tar.gz")
                && lower.contains(os)
                && (lower.contains(arch) || (arch == "x86_64" && lower.contains("amd64")))
            {
                asset_name = Some(name.to_string());
                asset_url = Some(url.to_string());
            }
        }
    }

    let update_available = tm_harness::setup::newer(&latest_version, current);
    Ok(UpdateCheck {
        repo: repo.to_string(),
        current_version: current.to_string(),
        latest_version,
        tag,
        update_available,
        prerelease,
        release_url,
        published_at,
        notes,
        asset_name,
        asset_url,
        sha256sums_url,
    })
}

fn resolve_repo(repo_override: Option<&str>) -> anyhow::Result<String> {
    let repo = repo_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_repo);
    if !valid_repo_slug(&repo) {
        bail!("invalid GitHub repository `{repo}`: expected `owner/name`");
    }
    Ok(repo)
}

/// Check GitHub Releases for a newer Taskmaster build, with optional auto-check TTL caching
/// and offline/opt-out short-circuiting.
pub fn check_release_with_options(
    repo_override: Option<&str>,
    include_prerelease: bool,
    auto: bool,
) -> anyhow::Result<UpdateCheck> {
    let repo = resolve_repo(repo_override)?;
    if auto && auto_update_disabled_by_env() {
        return Ok(offline_noop_check(&repo));
    }
    if auto
        && let Some(cached) =
            check_cache().get(&repo, include_prerelease, Instant::now(), AUTO_CHECK_CACHE_TTL)
    {
        return Ok(cached);
    }
    check_release(Some(&repo), include_prerelease)
}

/// Check GitHub Releases for a newer Taskmaster build.
pub fn check_release(repo_override: Option<&str>, include_prerelease: bool) -> anyhow::Result<UpdateCheck> {
    let repo = resolve_repo(repo_override)?;
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
    let url = if include_prerelease {
        format!("https://api.github.com/repos/{repo}/releases?per_page=10")
    } else {
        format!("https://api.github.com/repos/{repo}/releases/latest")
    };
    let mut req = agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", concat!("Taskmaster/", env!("CARGO_PKG_VERSION")));
    if let Ok(tok) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN"))
        && !tok.trim().is_empty()
    {
        req = req.set("Authorization", &format!("Bearer {}", tok.trim()));
    }
    let resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => bail!("no published GitHub releases found for `{repo}`"),
        Err(err) => bail!("could not check GitHub releases for `{repo}`: {err}"),
    };
    let val: Value = resp.into_json().context("GitHub release API returned invalid JSON")?;
    let release = if include_prerelease {
        val.as_array()
            .and_then(|arr| arr.iter().find(|r| !r["draft"].as_bool().unwrap_or(false)))
            .context("no published releases found")?
            .clone()
    } else {
        val
    };
    let check = parse_github_release(&repo, &release, current_version())?;
    check_cache().put(repo, include_prerelease, Instant::now(), check.clone());
    Ok(check)
}

/// Verify `tarball_bytes` against `expected_name` inside `SHA256SUMS.txt`.
pub fn verify_sha256(sums_text: &str, expected_name: &str, tarball_bytes: &[u8]) -> anyhow::Result<()> {
    let expected_hex = sums_text
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let file = parts.next()?.trim_start_matches('*').trim_start_matches("./");
            (file == expected_name).then(|| hash.to_ascii_lowercase())
        })
        .with_context(|| format!("SHA256SUMS.txt does not list `{expected_name}`"))?;
    let mut hasher = Sha256::new();
    hasher.update(tarball_bytes);
    let actual_hex = format!("{:x}", hasher.finalize());
    if actual_hex != expected_hex {
        bail!("SHA-256 mismatch for `{expected_name}`: expected {expected_hex}, got {actual_hex}");
    }
    Ok(())
}

/// Determine the directory where the running `tm-daemon` / `taskmaster` binary lives, falling
/// back to `~/.local/bin`.
pub fn install_bin_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.is_dir()
        && !dir.to_string_lossy().contains("/target/")
    {
        return dir.to_path_buf();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".local").join("bin")
}

/// Read a release to the end, reporting after every chunk (at most 64 KiB each).
fn read_release(
    mut reader: impl Read,
    total: Option<u64>,
    on_progress: &dyn Fn(DownloadProgress),
) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    on_progress(DownloadProgress { downloaded: 0, total });
    loop {
        let n = match reader.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err).context("failed reading release tarball"),
        };
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() as u64 > MAX_TARBALL_BYTES {
            bail!("release tarball exceeds {MAX_TARBALL_BYTES} byte safety cap");
        }
        on_progress(DownloadProgress { downloaded: bytes.len() as u64, total });
    }
}

/// Download, SHA-256 verify, unpack, and install the release described by `check` in place.
pub fn apply_update(
    check: &UpdateCheck,
    bin_dir_override: Option<&Path>,
    on_progress: &dyn Fn(DownloadProgress),
) -> anyhow::Result<UpdateResult> {
    let Some(asset_url) = check.asset_url.as_deref() else {
        let (os, arch) = platform_asset_hint();
        bail!(
            "release {} has no downloadable tarball for {os}-{arch} (see {})",
            check.tag,
            check.release_url
        );
    };
    let asset_name = check.asset_name.as_deref().unwrap_or("taskmaster.tar.gz");
    if !asset_url.starts_with("https://") {
        bail!("refusing to download release from non-HTTPS URL");
    }

    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).build();
    let resp = agent
        .get(asset_url)
        .set("User-Agent", concat!("Taskmaster/", env!("CARGO_PKG_VERSION")))
        .call()
        .with_context(|| format!("failed to download `{asset_name}`"))?;
    let total = resp.header("Content-Length").and_then(|len| len.parse().ok());
    let bytes = read_release(resp.into_reader(), total, on_progress)?;

    let mut verified_sha256 = false;
    if let Some(sums_url) = check.sha256sums_url.as_deref() {
        if !sums_url.starts_with("https://") {
            bail!("refusing non-HTTPS SHA256SUMS.txt URL");
        }
        let sums_text = agent
            .get(sums_url)
            .set("User-Agent", concat!("Taskmaster/", env!("CARGO_PKG_VERSION")))
            .call()
            .context("failed to download SHA256SUMS.txt")?
            .into_string()
            .context("SHA256SUMS.txt was not UTF-8")?;
        verify_sha256(&sums_text, asset_name, &bytes)?;
        verified_sha256 = true;
    }

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("tm-self-update-{}-{ts}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)?;
    let cleanup = TempDirGuard(tmp_dir.clone());
    let archive_path = tmp_dir.join(asset_name);
    std::fs::write(&archive_path, &bytes)?;

    let unpack_dir = tmp_dir.join("unpacked");
    std::fs::create_dir_all(&unpack_dir)?;
    let status = Command::new("tar")
        .args(["-xzf", &archive_path.display().to_string(), "-C", &unpack_dir.display().to_string()])
        .status()
        .context("failed to run `tar` to unpack release")?;
    if !status.success() {
        bail!("`tar -xzf` exited with {status}");
    }

    let install_sh = find_install_sh(&unpack_dir)
        .context("unpacked release tarball does not contain install.sh")?;
    let bin_dir = bin_dir_override.map(PathBuf::from).unwrap_or_else(install_bin_dir);
    let out = Command::new("/bin/sh")
        .arg(&install_sh)
        .arg("--no-path")
        .arg(&bin_dir)
        .output()
        .context("failed to execute release install.sh")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        bail!("install.sh failed: {}", stderr.trim().if_empty(stdout.trim()));
    }
    drop(cleanup);

    Ok(UpdateResult {
        repo: check.repo.clone(),
        updated_from: check.current_version.clone(),
        updated_to: check.latest_version.clone(),
        bin_dir: bin_dir.display().to_string(),
        restart_required: true,
        verified_sha256,
    })
}

fn find_install_sh(root: &Path) -> Option<PathBuf> {
    let direct = root.join("install.sh");
    if direct.is_file() {
        return Some(direct);
    }
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let candidate = entry.path().join("install.sh");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

trait StrOr {
    fn if_empty<'a>(&'a self, other: &'a str) -> &'a str;
}
impl StrOr for str {
    fn if_empty<'a>(&'a self, other: &'a str) -> &'a str {
        if self.is_empty() { other } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_github_release_and_detects_newer_version() {
        let payload = json!({
            "tag_name": "v2.5.0",
            "prerelease": false,
            "html_url": "https://github.com/narensen/Taskmaster/releases/tag/v2.5.0",
            "published_at": "2026-12-01T10:00:00Z",
            "body": "- Added OpenRouter\n- Added direct updater",
            "assets": [
                {
                    "name": "taskmaster-v2.5.0-linux-x86_64.tar.gz",
                    "browser_download_url": "https://github.com/narensen/Taskmaster/releases/download/v2.5.0/taskmaster-v2.5.0-linux-x86_64.tar.gz"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/narensen/Taskmaster/releases/download/v2.5.0/SHA256SUMS.txt"
                }
            ]
        });
        let check = parse_github_release("narensen/Taskmaster", &payload, "2.0.1").unwrap();
        assert_eq!(check.latest_version, "2.5.0");
        assert!(check.update_available);
        assert!(check.sha256sums_url.is_some());
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(check.asset_name.as_deref(), Some("taskmaster-v2.5.0-linux-x86_64.tar.gz"));
        }
    }

    #[test]
    fn verifies_sha256sums_line_and_rejects_mismatch() {
        let data = b"hello release tarball";
        let mut h = Sha256::new();
        h.update(data);
        let hex = format!("{:x}", h.finalize());
        let sums = format!("{hex}  taskmaster-v2.5.0-linux-x86_64.tar.gz\n");
        verify_sha256(&sums, "taskmaster-v2.5.0-linux-x86_64.tar.gz", data).unwrap();
        assert!(verify_sha256(&sums, "taskmaster-v2.5.0-linux-x86_64.tar.gz", b"tampered").is_err());
        assert!(verify_sha256(&sums, "other.tar.gz", data).is_err());
    }

    #[test]
    fn reading_a_release_reports_progress_up_to_the_last_byte() {
        let data = vec![7u8; 150_000];
        let seen = std::cell::RefCell::new(Vec::new());
        let bytes = read_release(&data[..], Some(150_000), &|p| seen.borrow_mut().push(p)).unwrap();
        assert_eq!(bytes, data);
        let seen = seen.into_inner();
        assert_eq!(seen.first(), Some(&DownloadProgress { downloaded: 0, total: Some(150_000) }));
        assert_eq!(seen.last(), Some(&DownloadProgress { downloaded: 150_000, total: Some(150_000) }));
        assert!(seen.len() > 2 && seen.windows(2).all(|w| w[0].downloaded < w[1].downloaded));
    }

    #[test]
    fn a_download_that_breaks_off_is_an_error() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("connection reset"))
            }
        }
        let err = read_release((&b"half"[..]).chain(Broken), Some(8), &|_| {}).unwrap_err();
        assert_eq!(format!("{err:#}"), "failed reading release tarball: connection reset");
    }

    #[test]
    fn only_one_install_at_a_time_and_its_progress_clears() {
        assert_eq!(install_progress(), None);
        let slot = InstallSlot::claim().unwrap();
        assert!(InstallSlot::claim().is_none());
        slot.report(DownloadProgress { downloaded: 5, total: Some(10) });
        assert_eq!(install_progress(), Some(DownloadProgress { downloaded: 5, total: Some(10) }));
        drop(slot);
        assert_eq!(install_progress(), None);
        assert!(InstallSlot::claim().is_some());
    }

    #[test]
    fn validates_repo_slug() {
        assert!(valid_repo_slug("narensen/Taskmaster"));
        assert!(!valid_repo_slug("https://github.com/narensen/Taskmaster"));
        assert!(!valid_repo_slug("bad/repo/extra"));
        assert!(!valid_repo_slug("nope"));
    }

    #[test]
    fn check_cache_hits_within_ttl_and_misses_on_mismatch_or_expiry() {
        let mut cache = CheckCache::new();
        let t0 = Instant::now();
        let sample = offline_noop_check("narensen/Taskmaster");
        cache.put("narensen/Taskmaster".into(), false, t0, sample.clone());

        // Hit within TTL.
        assert_eq!(
            cache.get("narensen/Taskmaster", false, t0 + Duration::from_secs(60), AUTO_CHECK_CACHE_TTL),
            Some(sample)
        );
        // Miss on different repo.
        assert_eq!(
            cache.get("other/repo", false, t0 + Duration::from_secs(60), AUTO_CHECK_CACHE_TTL),
            None
        );
        // Miss on different prerelease flag.
        assert_eq!(
            cache.get("narensen/Taskmaster", true, t0 + Duration::from_secs(60), AUTO_CHECK_CACHE_TTL),
            None
        );
        // Miss at/after TTL expiry.
        assert_eq!(
            cache.get("narensen/Taskmaster", false, t0 + AUTO_CHECK_CACHE_TTL, AUTO_CHECK_CACHE_TTL),
            None
        );
    }

    #[test]
    fn offline_noop_check_reports_up_to_date_without_assets() {
        let check = offline_noop_check("narensen/Taskmaster");
        assert!(!check.update_available);
        assert_eq!(check.repo, "narensen/Taskmaster");
        assert_eq!(check.current_version, current_version());
        assert_eq!(check.latest_version, current_version());
        assert_eq!(check.tag, format!("v{}", current_version()));
        assert!(check.release_url.is_empty());
        assert!(check.notes.is_empty());
        assert!(check.published_at.is_none());
        assert!(check.asset_name.is_none());
        assert!(check.asset_url.is_none());
        assert!(check.sha256sums_url.is_none());
    }
}
