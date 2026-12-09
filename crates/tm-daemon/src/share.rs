//! Authenticated Live Preview Portals & `tm share` Signed Read-Only Trajectory Snapshots.
//!
//! Both features reuse [`crate::owner_auth::OwnerAuth`]'s domain-separated HMAC-SHA256
//! signing key so links are cryptographically bound, time-limited, and revocable without
//! exposing daemon bearer tokens.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::owner_auth::{OwnerAuth, unix_now};
use crate::policy::{Policy, redact_json};
use crate::secret::random_hex;
use crate::time::{rfc3339_after, rfc3339_now};

const DEFAULT_PORTAL_TTL_SECS: u64 = 24 * 3600;
const MAX_PORTAL_TTL_SECS: u64 = 30 * 24 * 3600;
const DEFAULT_SHARE_TTL_SECS: u64 = 14 * 24 * 3600;
const MAX_SHARE_TTL_SECS: u64 = 90 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewPortal {
    pub id: String,
    pub run_id: String,
    pub label: String,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: u64,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedPortal {
    pub portal: PreviewPortal,
    pub token: String,
    pub path: String,
}

fn portals_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/preview_portals.json")
}

fn load_portals(project: &Path) -> Vec<PreviewPortal> {
    std::fs::read_to_string(portals_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_portals(project: &Path, list: &[PreviewPortal]) -> anyhow::Result<()> {
    let path = portals_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Mint a signed, scoped, revocable preview portal URL for `run_id`.
pub fn create_portal(
    project: &Path,
    owner_auth: &OwnerAuth,
    run_id: &str,
    label: &str,
    ttl_secs: Option<u64>,
) -> anyhow::Result<CreatedPortal> {
    let ttl = ttl_secs
        .unwrap_or(DEFAULT_PORTAL_TTL_SECS)
        .clamp(300, MAX_PORTAL_TTL_SECS);
    let id = format!("prt_{}", random_hex(6)?);
    let now_unix = unix_now();
    let expires_at_unix = now_unix.saturating_add(ttl);
    let clean_label: String = label.chars().filter(|c| !c.is_control()).take(80).collect();
    let clean_label = if clean_label.trim().is_empty() {
        format!("Live preview ({run_id})")
    } else {
        clean_label.trim().to_string()
    };
    let portal = PreviewPortal {
        id: id.clone(),
        run_id: run_id.to_string(),
        label: clean_label,
        created_at: rfc3339_now(),
        expires_at: rfc3339_after(Duration::from_secs(ttl)),
        expires_at_unix,
        revoked: false,
    };
    let mut list = load_portals(project);
    list.push(portal.clone());
    save_portals(project, &list)?;

    let _ = owner_auth.ensure_persisted();
    let payload = format!("{id}.{expires_at_unix}");
    let sig = owner_auth.sign_blob("tm-portal-v1", payload.as_bytes());
    let token = format!("v1.{payload}.{sig}");
    let path = format!("/portal/{token}/");
    Ok(CreatedPortal { portal, token, path })
}

/// Verify an HMAC-signed portal token against expiry and the project's revocation store.
pub fn verify_portal(
    project: &Path,
    owner_auth: &OwnerAuth,
    token: &str,
) -> Option<PreviewPortal> {
    let mut parts = token.trim().split('.');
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
    if !owner_auth.verify_blob("tm-portal-v1", payload.as_bytes(), sig) {
        return None;
    }
    load_portals(project)
        .into_iter()
        .find(|p| p.id == id && !p.revoked && p.expires_at_unix > now)
}

pub fn list_portals(project: &Path, run_id: Option<&str>) -> Vec<PreviewPortal> {
    let now = unix_now();
    load_portals(project)
        .into_iter()
        .filter(|p| !p.revoked && p.expires_at_unix > now)
        .filter(|p| run_id.is_none_or(|r| p.run_id == r))
        .collect()
}

pub fn revoke_portal(project: &Path, id: &str) -> anyhow::Result<bool> {
    let mut list = load_portals(project);
    let Some(p) = list.iter_mut().find(|p| p.id == id && !p.revoked) else {
        return Ok(false);
    };
    p.revoked = true;
    save_portals(project, &list)?;
    Ok(true)
}

// ---------- `tm share` Signed Read-Only Trajectory Snapshots ----------

fn default_interactive() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareMeta {
    pub id: String,
    pub run_id: String,
    pub title: String,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: u64,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default = "default_interactive")]
    pub interactive: bool,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareComment {
    pub id: String,
    pub author: String,
    pub kind: String,
    pub text: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareSnapshot {
    pub meta: ShareMeta,
    pub bundle: Value,
}

fn shares_dir(project: &Path) -> PathBuf {
    project.join(".taskmaster/shares")
}

fn share_file(project: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty()
        || id.len() > 64
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(shares_dir(project).join(format!("{id}.json")))
}

/// Create an immutable, secret-redacted, HMAC-signed trajectory share snapshot.
pub fn create_share(
    project: &Path,
    owner_auth: &OwnerAuth,
    run_id: &str,
    title: Option<&str>,
    mut bundle: Value,
    ttl_secs: Option<u64>,
) -> anyhow::Result<ShareMeta> {
    let ttl = ttl_secs
        .unwrap_or(DEFAULT_SHARE_TTL_SECS)
        .clamp(300, MAX_SHARE_TTL_SECS);
    let id = format!("shr_{}", random_hex(7)?);
    let now_unix = unix_now();
    let expires_at_unix = now_unix.saturating_add(ttl);
    let clean_title: String = title
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    let clean_title = if clean_title.trim().is_empty() {
        format!("Shared Run {run_id}")
    } else {
        clean_title.trim().to_string()
    };

    // Always redact secrets with project policy before persisting public trajectory snapshots.
    let policy = Policy::load(project);
    redact_json(&mut bundle, &policy.redact_patterns);

    let _ = owner_auth.ensure_persisted();
    let payload = format!("{id}:{run_id}:{expires_at_unix}");
    let signature = owner_auth.sign_blob("tm-share-v1", payload.as_bytes());
    let meta = ShareMeta {
        id: id.clone(),
        run_id: run_id.to_string(),
        title: clean_title,
        created_at: rfc3339_now(),
        expires_at: rfc3339_after(Duration::from_secs(ttl)),
        expires_at_unix,
        revoked: false,
        interactive: true,
        signature,
    };
    let snapshot = ShareSnapshot { meta: meta.clone(), bundle };
    let dir = shares_dir(project);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{id}.json"));
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&snapshot)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(meta)
}

/// Read and verify a public read-only trajectory share by `id` and `sig`.
pub fn read_verified_share(
    project: &Path,
    owner_auth: &OwnerAuth,
    id: &str,
    sig: &str,
) -> Option<ShareSnapshot> {
    let path = share_file(project, id)?;
    let text = std::fs::read_to_string(&path).ok()?;
    let snap: ShareSnapshot = serde_json::from_str(&text).ok()?;
    let now = unix_now();
    if snap.meta.revoked || snap.meta.expires_at_unix <= now {
        return None;
    }
    let payload = format!(
        "{}:{}:{}",
        snap.meta.id, snap.meta.run_id, snap.meta.expires_at_unix
    );
    if !owner_auth.verify_blob("tm-share-v1", payload.as_bytes(), sig) {
        return None;
    }
    Some(snap)
}

pub fn list_shares(project: &Path) -> Vec<ShareMeta> {
    let dir = shares_dir(project);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let now = unix_now();
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(snap) = serde_json::from_str::<ShareSnapshot>(&text)
            && !snap.meta.revoked
            && snap.meta.expires_at_unix > now
        {
            out.push(snap.meta);
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    out
}

pub fn revoke_share(project: &Path, id: &str) -> anyhow::Result<bool> {
    let Some(path) = share_file(project, id) else {
        return Ok(false);
    };
    if !path.is_file() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&path)?;
    let mut snap: ShareSnapshot = serde_json::from_str(&text)?;
    if snap.meta.revoked {
        return Ok(false);
    }
    snap.meta.revoked = true;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&snap)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(true)
}

pub fn set_share_interactive(project: &Path, id: &str, interactive: bool) -> anyhow::Result<()> {
    let Some(path) = share_file(project, id) else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)?;
    let mut snap: ShareSnapshot = serde_json::from_str(&text)?;
    snap.meta.interactive = interactive;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&snap)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn comments_file(project: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty()
        || id.len() > 64
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(shares_dir(project).join(format!("{id}.comments.json")))
}

pub fn list_share_comments(project: &Path, id: &str) -> Vec<ShareComment> {
    let Some(path) = comments_file(project, id) else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn add_share_comment(
    project: &Path,
    owner_auth: &OwnerAuth,
    id: &str,
    sig: &str,
    author: &str,
    kind: &str,
    text: &str,
) -> anyhow::Result<Option<(ShareMeta, ShareComment)>> {
    let Some(snap) = read_verified_share(project, owner_auth, id, sig) else {
        return Ok(None);
    };
    if !snap.meta.interactive {
        anyhow::bail!("comments are disabled for this shared run");
    }
    let policy = Policy::load(project);
    let mut body_val = serde_json::json!({ "text": text.trim() });
    redact_json(&mut body_val, &policy.redact_patterns);
    let clean_text = body_val["text"].as_str().unwrap_or("").trim().to_string();
    if clean_text.is_empty() {
        anyhow::bail!("comment text is required");
    }
    let clean_author: String = author.chars().filter(|c| !c.is_control()).take(60).collect();
    let comment = ShareComment {
        id: format!("c_{}", random_hex(5)?),
        author: if clean_author.trim().is_empty() { "Guest".into() } else { clean_author.trim().to_string() },
        kind: if kind == "prompt" { "prompt".into() } else { "comment".into() },
        text: clean_text,
        created_at: rfc3339_now(),
    };
    let mut list = list_share_comments(project, id);
    list.push(comment.clone());
    if list.len() > 200 {
        let drop = list.len() - 200;
        list.drain(..drop);
    }
    if let Some(path) = comments_file(project, id) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&list)?)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(Some((snap.meta, comment)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preview_portal_and_share_snapshot_verify_and_revoke_cleanly() {
        let dir = std::env::temp_dir().join(format!("tm-share-test-{}", random_hex(6).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".taskmaster")).unwrap();
        let owner = OwnerAuth::open(&dir.join(".taskmaster")).unwrap();

        let created = create_portal(&dir, &owner, "run-42", "Staging preview", Some(3600)).unwrap();
        let verified = verify_portal(&dir, &owner, &created.token).unwrap();
        assert_eq!(verified.run_id, "run-42");
        assert!(verify_portal(&dir, &owner, &format!("{}x", created.token)).is_none());
        assert!(revoke_portal(&dir, &created.portal.id).unwrap());
        assert!(verify_portal(&dir, &owner, &created.token).is_none());

        let meta = create_share(
            &dir,
            &owner,
            "run-42",
            Some("Demo trajectory"),
            json!({ "format": "tmrun/v1", "secret": "sk-proj-1234567890abcdefghijklmnop" }),
            Some(3600),
        )
        .unwrap();
        let loaded = read_verified_share(&dir, &owner, &meta.id, &meta.signature).unwrap();
        assert_eq!(loaded.meta.run_id, "run-42");
        assert!(!loaded.bundle.to_string().contains("sk-proj-1234567890abcdefghijklmnop"));
        assert!(read_verified_share(&dir, &owner, &meta.id, "bad-sig").is_none());
        assert!(revoke_share(&dir, &meta.id).unwrap());
        assert!(read_verified_share(&dir, &owner, &meta.id, &meta.signature).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
