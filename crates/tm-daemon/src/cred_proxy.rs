//! Outbound Credential Proxy: injects vaulted credentials into outbound HTTP requests strictly
//! matching domain allowlists, while blocking loopback/private/link-local SSRF targets and
//! scrubbing every secret from responses and logs.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::secret::random_hex;
use crate::secrets::SecretVault;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CredRule {
    pub id: String,
    pub host_pattern: String,
    pub header_name: String,
    pub secret_key: String,
    pub scheme_prefix: String,
    pub enabled: bool,
}

impl Default for CredRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            host_pattern: String::new(),
            header_name: "Authorization".into(),
            secret_key: String::new(),
            scheme_prefix: "Bearer ".into(),
            enabled: true,
        }
    }
}

fn rules_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/cred-proxy.json")
}

pub fn list_rules(project: &Path) -> Vec<CredRule> {
    std::fs::read_to_string(rules_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_rules(project: &Path, rules: &[CredRule]) -> anyhow::Result<()> {
    let path = rules_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(rules)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn upsert_rule(project: &Path, mut rule: CredRule) -> anyhow::Result<CredRule> {
    if rule.host_pattern.trim().is_empty() || rule.secret_key.trim().is_empty() {
        anyhow::bail!("`host_pattern` and `secret_key` are required");
    }
    if rule.header_name.trim().is_empty() {
        rule.header_name = "Authorization".into();
    }
    if rule.id.trim().is_empty() {
        rule.id = format!("cr-{}", random_hex(4)?);
    }
    let mut rules = list_rules(project);
    if let Some(ex) = rules.iter_mut().find(|r| r.id == rule.id) {
        *ex = rule.clone();
    } else {
        rules.push(rule.clone());
    }
    save_rules(project, &rules)?;
    Ok(rule)
}

pub fn delete_rule(project: &Path, id: &str) -> anyhow::Result<bool> {
    let mut rules = list_rules(project);
    let before = rules.len();
    rules.retain(|r| r.id != id);
    if rules.len() == before {
        return Ok(false);
    }
    save_rules(project, &rules)?;
    Ok(true)
}

pub fn host_matches(pattern: &str, host: &str) -> bool {
    let pat = pattern.trim().to_ascii_lowercase();
    let h = host.trim().to_ascii_lowercase();
    if pat.is_empty() || h.is_empty() {
        return false;
    }
    if let Ok(glob) = globset::Glob::new(&pat) {
        glob.compile_matcher().is_match(&h)
    } else {
        pat == h
    }
}

pub fn is_blocked_ssrf_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "::1"
        || lower == "[::1]"
    {
        return true;
    }
    let bare = lower.trim_matches(['[', ']']);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
        };
    }
    false
}

fn extract_https_host(url: &str) -> Result<String, String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .ok_or_else(|| "credential proxy allows only https:// URLs".to_string())?;
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_port.contains('@') {
        return Err("userinfo in URL is forbidden".into());
    }
    let host = host_port
        .rsplit_once(':')
        .map_or(host_port, |(h, _)| h)
        .trim();
    if host.is_empty() || is_blocked_ssrf_host(host) {
        return Err(format!("blocked or invalid outbound host `{host}`"));
    }
    Ok(host.to_string())
}

pub fn execute_proxied_request(
    project: &Path,
    url: &str,
    method: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let host = extract_https_host(url)?;
    let rules = list_rules(project);
    let rule = rules
        .into_iter()
        .find(|r| r.enabled && host_matches(&r.host_pattern, &host))
        .ok_or_else(|| format!("host `{host}` does not match any enabled credential proxy rule"))?;

    let vault = crate::web_access::default_vault();
    let secret = vault
        .get("taskmaster-secrets", &rule.secret_key)
        .ok()
        .flatten()
        .or_else(|| std::env::var(&rule.secret_key).ok())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("secret `{}` not found in keychain or environment", rule.secret_key))?;
    crate::secrets::register_secret(&secret);

    let header_val = if rule.scheme_prefix.is_empty() {
        secret
    } else {
        format!("{}{}", rule.scheme_prefix, secret)
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .redirects(0)
        .build();
    let m = method.trim().to_ascii_uppercase();
    let mut req = match m.as_str() {
        "" | "GET" => agent.get(url),
        "POST" => agent.post(url),
        "PUT" => agent.put(url),
        "DELETE" => agent.delete(url),
        "PATCH" => agent.request("PATCH", url),
        other => return Err(format!("unsupported HTTP method `{other}`")),
    };
    req = req.set(&rule.header_name, &header_val);
    let resp = if let Some(b) = body
        && !matches!(m.as_str(), "" | "GET" | "HEAD")
    {
        req.send_json(b.clone())
    } else {
        req.call()
    };

    let (status, raw_body) = match resp {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(err) => return Err(crate::secrets::redact_text(&err.to_string())),
    };
    let scrubbed = crate::secrets::redact_text(&raw_body);
    let clipped: String = scrubbed.chars().take(16_000).collect();
    Ok(json!({
        "status": status,
        "host": host,
        "rule": rule.id,
        "body": clipped,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_ssrf_targets_and_matches_domain_globs() {
        assert!(is_blocked_ssrf_host("127.0.0.1"));
        assert!(is_blocked_ssrf_host("169.254.169.254"));
        assert!(is_blocked_ssrf_host("10.0.0.5"));
        assert!(is_blocked_ssrf_host("localhost"));
        assert!(!is_blocked_ssrf_host("api.stripe.com"));

        assert!(host_matches("*.stripe.com", "api.stripe.com"));
        assert!(!host_matches("*.stripe.com", "evil.com"));
        assert!(extract_https_host("http://api.stripe.com/v1").is_err());
        assert!(extract_https_host("https://169.254.169.254/latest").is_err());
        assert_eq!(extract_https_host("https://api.stripe.com/v1/charges").unwrap(), "api.stripe.com");
    }
}
