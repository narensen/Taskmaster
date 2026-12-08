//! Finds machines the person already reaches: the `Host` entries of `~/.ssh/config`, and the
//! WSL distributions on a Windows host. Nothing is contacted; a runner still has to be
//! enrolled by hand with a token.

use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredHost {
    /// `ssh` or `wsl`.
    pub source: &'static str,
    pub name: String,
    pub address: String,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// The concrete `Host` aliases in an ssh config. Patterns (`*`, `?`, `!`) are skipped, and a
/// `HostName`, `User` and `Port` line belongs to the `Host` block it sits in.
pub fn parse_ssh_config(text: &str) -> Vec<DiscoveredHost> {
    let mut out: Vec<DiscoveredHost> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        let value = value.trim().trim_start_matches('=').trim().trim_matches('"');
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                open.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    open.push(out.len());
                    out.push(DiscoveredHost { source: "ssh", name: alias.into(), address: alias.into(), user: None, port: None });
                }
            }
            "match" => open.clear(),
            "hostname" => open.iter().for_each(|&i| out[i].address = value.into()),
            "user" => open.iter().for_each(|&i| out[i].user = Some(value.into())),
            "port" => {
                if let Ok(p) = value.parse::<u16>() {
                    open.iter().for_each(|&i| out[i].port = Some(p));
                }
            }
            _ => {}
        }
    }
    out
}

/// Distribution names from `wsl.exe -l -q`, which prints UTF-16.
pub fn parse_wsl_list(raw: &[u8]) -> Vec<String> {
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = if raw.len() >= 2 && raw.len().is_multiple_of(2) && raw.get(1) == Some(&0) {
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    text.lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\0').to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn ssh_config_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| Path::new(&h).join(".ssh").join("config"))
}

pub fn discover() -> Vec<DiscoveredHost> {
    let mut out = ssh_config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_ssh_config(&t))
        .unwrap_or_default();
    if crate::computer_use::has_bin("wsl.exe")
        && let Ok(o) = std::process::Command::new("wsl.exe").args(["-l", "-q"]).output()
        && o.status.success()
    {
        for name in parse_wsl_list(&o.stdout) {
            out.push(DiscoveredHost { source: "wsl", address: "localhost".into(), name, user: None, port: None });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_config_hosts_keep_their_own_settings_and_skip_patterns() {
        let cfg = "Host *\n  User nobody\n\nHost build box # lab\n  HostName 10.0.0.7\n  User ci\n  Port 2222\n\nHost gpu-*\n  HostName x\n\nHost laptop\n  hostname=laptop.local\n";
        let hosts = parse_ssh_config(cfg);
        let names: Vec<_> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["build", "box", "laptop"]);
        assert_eq!(hosts[0].address, "10.0.0.7");
        assert_eq!(hosts[1].user.as_deref(), Some("ci"));
        assert_eq!(hosts[1].port, Some(2222));
        assert_eq!(hosts[2].address, "laptop.local");
    }

    #[test]
    fn wsl_lists_decode_utf16_and_plain_text() {
        let utf16: Vec<u8> = "Ubuntu\r\nDebian\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_wsl_list(&utf16), ["Ubuntu", "Debian"]);
        assert_eq!(parse_wsl_list(b"Alpine\n"), ["Alpine"]);
    }
}
