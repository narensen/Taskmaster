//! OS keychain storage and universal runtime secret redaction (Item 3.1).
//!
//! Host tokens and API keys are stored in the OS keychain (`secret-tool` on Linux
//! Secret Service, `security` on macOS Keychain) whenever available, falling back cleanly
//! to a mode-`0600` file on headless machines without a desktop keyring. Any registered
//! secret value plus common token patterns (`sk-…`, `ghp_…`, `Bearer …`) are scrubbed to
//! `•••` across transcripts, logs, terminal output, and exports.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;

static RUNTIME_SECRETS: LazyLock<RwLock<Vec<String>>> = LazyLock::new(|| RwLock::new(Vec::new()));

/// Register a known secret value in memory so every transcript, log, and export scrubs it.
pub fn register_secret(secret: &str) {
    let trimmed = secret.trim();
    if trimmed.len() >= 6 {
        let mut guard = RUNTIME_SECRETS.write().unwrap();
        if !guard.iter().any(|existing| existing == trimmed) {
            guard.push(trimmed.to_string());
        }
    }
}

/// Snapshot of registered runtime secrets.
pub fn registered_secrets() -> Vec<String> {
    RUNTIME_SECRETS.read().unwrap().clone()
}

/// Scrub all registered runtime secrets and common token patterns from `input`.
pub fn redact_text(input: &str) -> String {
    let extras = RUNTIME_SECRETS.read().unwrap();
    crate::policy::redact_text(input, &extras)
}

/// Scrub all registered runtime secrets and common token patterns in-place inside JSON.
pub fn redact_json(value: &mut Value) {
    let extras = RUNTIME_SECRETS.read().unwrap();
    crate::policy::redact_json(value, &extras);
}

/// Byte offset where a trailing partial secret begins, including registered runtime secrets.
pub fn potential_secret_tail_start(input: &str) -> Option<usize> {
    let extras = RUNTIME_SECRETS.read().unwrap();
    crate::policy::potential_secret_tail_start(input, &extras)
}

/// Abstraction over secret storage (OS keychain or mode-0600 file fallback).
pub trait SecretVault: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn set(&self, service: &str, account: &str, secret: &str) -> anyhow::Result<()>;
    fn get(&self, service: &str, account: &str) -> anyhow::Result<Option<String>>;
    fn delete(&self, service: &str, account: &str) -> anyhow::Result<()>;
}

/// Attempts the platform keychain (`secret-tool` on Linux, `security` on macOS) and falls
/// back transparently to a mode-0600 JSON map on headless environments.
pub struct OsKeychain {
    fallback_file: PathBuf,
}

impl OsKeychain {
    pub fn new(fallback_file: PathBuf) -> Self {
        Self { fallback_file }
    }

    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(".taskmaster").join("vault.json")
    }

    fn has_secret_tool() -> bool {
        #[cfg(target_os = "linux")]
        {
            Command::new("secret-tool")
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    fn has_macos_security() -> bool {
        #[cfg(target_os = "macos")]
        {
            Command::new("security")
                .arg("-h")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn load_fallback(&self) -> std::collections::BTreeMap<String, String> {
        std::fs::read(&self.fallback_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save_fallback(&self, map: &std::collections::BTreeMap<String, String>) -> anyhow::Result<()> {
        if let Some(parent) = self.fallback_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(map)?;
        write_private(&self.fallback_file, &bytes)
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = path.with_extension("tmp");
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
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

const KEYRING_TIMEOUT: Duration = Duration::from_secs(2);

/// Run a keyring CLI and give up if it waits on a locked session or a prompt.
/// Headless machines often have `secret-tool` with no secret service, and that
/// process can sit forever on the request thread. Callers then use the file fallback.
fn keyring_output(program: &str, args: &[&str], stdin_bytes: Option<&[u8]>) -> Option<std::process::Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(if stdin_bytes.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(bytes) = stdin_bytes
        && let Some(mut input) = child.stdin.take()
    {
        use std::io::Write;
        let _ = input.write_all(bytes);
    }
    let deadline = Instant::now() + KEYRING_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

impl SecretVault for OsKeychain {
    fn backend_name(&self) -> &'static str {
        if Self::has_secret_tool() {
            "linux-secret-service"
        } else if Self::has_macos_security() {
            "macos-keychain"
        } else {
            "file-0600"
        }
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> anyhow::Result<()> {
        register_secret(secret);
        let label = format!("Taskmaster {service}:{account}");
        if Self::has_secret_tool()
            && keyring_output(
                "secret-tool",
                &["store", "--label", &label, "service", service, "account", account],
                Some(secret.as_bytes()),
            )
            .is_some_and(|out| out.status.success())
        {
            return Ok(());
        }
        if Self::has_macos_security()
            && keyring_output(
                "security",
                &["add-generic-password", "-U", "-s", service, "-a", account, "-w", secret],
                None,
            )
            .is_some_and(|out| out.status.success())
        {
            return Ok(());
        }
        let mut map = self.load_fallback();
        map.insert(format!("{service}:{account}"), secret.to_string());
        self.save_fallback(&map)
    }

    fn get(&self, service: &str, account: &str) -> anyhow::Result<Option<String>> {
        if Self::has_secret_tool()
            && let Some(out) = keyring_output("secret-tool", &["lookup", "service", service, "account", account], None)
            && out.status.success()
        {
            let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !val.is_empty() {
                register_secret(&val);
                return Ok(Some(val));
            }
        }
        if Self::has_macos_security()
            && let Some(out) = keyring_output("security", &["find-generic-password", "-w", "-s", service, "-a", account], None)
            && out.status.success()
        {
            let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !val.is_empty() {
                register_secret(&val);
                return Ok(Some(val));
            }
        }
        let map = self.load_fallback();
        let val = map.get(&format!("{service}:{account}")).cloned();
        if let Some(ref s) = val {
            register_secret(s);
        }
        Ok(val)
    }

    fn delete(&self, service: &str, account: &str) -> anyhow::Result<()> {
        if Self::has_secret_tool() {
            let _ = keyring_output("secret-tool", &["clear", "service", service, "account", account], None);
        }
        if Self::has_macos_security() {
            let _ = keyring_output("security", &["delete-generic-password", "-s", service, "-a", account], None);
        }
        let mut map = self.load_fallback();
        if map.remove(&format!("{service}:{account}")).is_some() {
            self.save_fallback(&map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_secret_is_redacted_in_text_and_json_and_stored_with_0600() {
        let dir = std::env::temp_dir().join(format!("tm-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vault_path = dir.join("vault.json");
        let vault = OsKeychain::new(vault_path.clone());
        let fake_val = "tm_test_synthetic_secret_value_998877";
        vault.save_fallback(&std::collections::BTreeMap::from([("s:a".into(), fake_val.into())])).unwrap();
        register_secret(fake_val);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&vault_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let scrubbed = redact_text(&format!("printed {fake_val} and Bearer eyJhbGciOiJIUzI1NiJ9.abcdef"));
        assert!(!scrubbed.contains(fake_val));
        assert!(scrubbed.contains("•••"));

        let mut val = serde_json::json!({ "text": format!("leaked {fake_val}") });
        redact_json(&mut val);
        assert_eq!(val["text"], "leaked •••");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
