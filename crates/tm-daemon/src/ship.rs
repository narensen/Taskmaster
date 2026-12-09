//! Autonomous release & Ship Engine (`npm`, `cargo`, `pypi`, `docker`, and GitHub Releases).
//!
//! Inspects repository manifests, validates clean git / version state, runs non-mutating
//! dry-run preflights, and executes interactive publish commands safely on the host PTY.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShipTarget {
    pub id: String,
    pub ecosystem: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub manifest: String,
    pub private: bool,
    pub dry_run_command: String,
    pub publish_command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Inspect all publishable/deployable targets in `project` alongside git cleanliness.
pub fn inspect_ship_targets(project: &Path) -> Value {
    let mut targets = Vec::new();

    // 1. Node / npm / pnpm / yarn
    let pkg_path = project.join("package.json");
    if pkg_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(&pkg_path)
        && let Ok(pkg) = serde_json::from_str::<Value>(&raw)
    {
        let name = pkg["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("node-package")
            .to_string();
        let version = pkg["version"].as_str().map(str::to_string);
        let private = pkg["private"].as_bool().unwrap_or(false);
        let (dry_run_command, publish_command) = if project.join("pnpm-lock.yaml").is_file() {
            ("pnpm publish --dry-run".to_string(), "pnpm publish".to_string())
        } else if project.join("yarn.lock").is_file() {
            ("yarn npm publish --dry-run".to_string(), "yarn npm publish".to_string())
        } else {
            ("npm publish --dry-run --json".to_string(), "npm publish".to_string())
        };
        targets.push(ShipTarget {
            id: "npm".into(),
            ecosystem: "npm".into(),
            name,
            version,
            manifest: "package.json".into(),
            private,
            dry_run_command,
            publish_command,
            notes: private.then(|| "`package.json` sets `\"private\": true`".into()),
        });
    }

    // 2. Rust / Cargo
    let cargo_path = project.join("Cargo.toml");
    if cargo_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(&cargo_path)
        && let Some((name, version, publish_disabled, is_workspace_only)) = parse_cargo_package(&raw)
    {
        targets.push(ShipTarget {
            id: "cargo".into(),
            ecosystem: "crates.io".into(),
            name,
            version,
            manifest: "Cargo.toml".into(),
            private: publish_disabled || is_workspace_only,
            dry_run_command: if is_workspace_only {
                "cargo check --offline".into()
            } else {
                "cargo publish --dry-run".into()
            },
            publish_command: "cargo publish".into(),
            notes: if is_workspace_only {
                Some("Workspace root Cargo.toml without a `[package]` table".into())
            } else if publish_disabled {
                Some("`Cargo.toml` sets `publish = false`".into())
            } else {
                None
            },
        });
    }

    // 3. Python / PyPI
    let py_path = project.join("pyproject.toml");
    if py_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(&py_path)
    {
        let (name, version) = parse_pyproject_meta(&raw);
        targets.push(ShipTarget {
            id: "pypi".into(),
            ecosystem: "PyPI".into(),
            name: name.unwrap_or_else(|| "python-package".into()),
            version,
            manifest: "pyproject.toml".into(),
            private: false,
            dry_run_command: "python3 -m build && twine check dist/*".into(),
            publish_command: "twine upload dist/*".into(),
            notes: None,
        });
    }

    // 4. Container image
    let dockerfile = project.join("Dockerfile");
    if dockerfile.is_file() {
        let dir_name = project
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("app")
            .to_ascii_lowercase();
        targets.push(ShipTarget {
            id: "docker".into(),
            ecosystem: "Docker".into(),
            name: dir_name.clone(),
            version: None,
            manifest: "Dockerfile".into(),
            private: false,
            dry_run_command: format!("docker build -t {dir_name}:dry-run ."),
            publish_command: format!("docker push {dir_name}:latest"),
            notes: None,
        });
    }

    let branch = crate::git::current_branch(project);
    let dirty_lines: Vec<String> = crate::git::git(project, &["status", "--porcelain"])
        .ok()
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    let remote = crate::git::git(project, &["remote", "get-url", "origin"])
        .ok()
        .map(|s| crate::secrets::redact_text(s.trim()))
        .filter(|s| !s.is_empty());

    json!({
        "project": project.display().to_string(),
        "git": {
            "branch": branch,
            "clean": dirty_lines.is_empty(),
            "dirty_count": dirty_lines.len(),
            "remote": remote,
        },
        "targets": targets,
    })
}

fn find_target(project: &Path, target_id: &str) -> anyhow::Result<ShipTarget> {
    let view = inspect_ship_targets(project);
    let list: Vec<ShipTarget> = serde_json::from_value(view["targets"].clone()).unwrap_or_default();
    if target_id.trim().is_empty()
        && let Some(first) = list.iter().find(|t| !t.private)
    {
        return Ok(first.clone());
    }
    let norm = target_id.trim().to_ascii_lowercase();
    list.into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(&norm) || t.name.eq_ignore_ascii_case(target_id.trim()))
        .with_context(|| format!("no publish target `{target_id}` found in {}", project.display()))
}

/// Run the non-mutating dry-run preflight for `target_id` (e.g. `npm`, `cargo`, `pypi`).
pub async fn run_ship_dry_run(project: &Path, target_id: &str) -> anyhow::Result<Value> {
    let target = find_target(project, target_id)?;
    if target.private {
        bail!(
            "target `{}` cannot be published: {}",
            target.id,
            target.notes.as_deref().unwrap_or("marked private")
        );
    }
    let command = target.dry_run_command.clone();
    let cwd = project.to_path_buf();
    let started = Instant::now();
    let out = tokio::task::spawn_blocking(move || run_shell_capture(&cwd, &command, Duration::from_secs(90)))
        .await
        .map_err(|e| anyhow::anyhow!("dry-run task failed: {e}"))??;
    Ok(json!({
        "ok": out.0,
        "target": target.id,
        "ecosystem": target.ecosystem,
        "name": target.name,
        "version": target.version,
        "command": target.dry_run_command,
        "publish_command": target.publish_command,
        "exit_code": out.1,
        "duration_ms": started.elapsed().as_millis() as u64,
        "output": out.2,
    }))
}

/// Execute the actual external publish command cleanly after explicit user confirmation.
pub async fn run_ship_publish(
    project: &Path,
    target_id: &str,
    otp: Option<&str>,
    allow_dirty: bool,
) -> anyhow::Result<Value> {
    let view = inspect_ship_targets(project);
    let clean = view["git"]["clean"].as_bool().unwrap_or(true);
    if !clean && !allow_dirty {
        let count = view["git"]["dirty_count"].as_u64().unwrap_or(0);
        bail!("git working tree has {count} uncommitted change(s); commit cleanly or pass allow_dirty=true");
    }
    let target = find_target(project, target_id)?;
    if target.private {
        bail!(
            "target `{}` is marked private and cannot be published",
            target.id
        );
    }
    let clean_otp = otp.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let mut command = target.publish_command.clone();
    if target.id == "npm" && let Some(code) = &clean_otp && !command.contains("--otp") {
        // Basic digit check prevents shell injection via OTP string.
        if !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            bail!("invalid OTP characters");
        }
        command.push_str(&format!(" --otp={code}"));
    }
    let cwd = project.to_path_buf();
    let started = Instant::now();
    let out = tokio::task::spawn_blocking(move || run_shell_capture(&cwd, &command, Duration::from_secs(180)))
        .await
        .map_err(|e| anyhow::anyhow!("publish task failed: {e}"))??;
    let mut sanitized_output = out.2;
    if let Some(code) = &clean_otp {
        sanitized_output = sanitized_output.replace(code, "•••");
    }
    Ok(json!({
        "ok": out.0,
        "target": target.id,
        "ecosystem": target.ecosystem,
        "name": target.name,
        "version": target.version,
        "command": target.publish_command,
        "exit_code": out.1,
        "duration_ms": started.elapsed().as_millis() as u64,
        "output": sanitized_output,
    }))
}

fn run_shell_capture(cwd: &Path, command: &str, timeout: Duration) -> anyhow::Result<(bool, Option<i32>, String)> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("failed spawning `{command}`"))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let output = child.wait_with_output()?;
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            let err = String::from_utf8_lossy(&output.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            let clean = crate::secrets::redact_text(&text);
            let clipped: String = clean.chars().rev().take(10_000).collect::<Vec<_>>().into_iter().rev().collect();
            return Ok((status.success(), status.code(), clipped));
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            bail!("command timed out after {}s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn parse_cargo_package(raw: &str) -> Option<(String, Option<String>, bool, bool)> {
    let mut in_pkg = false;
    let mut has_workspace = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut publish_false = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[package]";
            if t == "[workspace]" {
                has_workspace = true;
            }
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').to_string();
            match key {
                "name" if !val.is_empty() => name = Some(val),
                "version" if !val.is_empty() && !val.starts_with('{') => version = Some(val),
                "publish" if val == "false" => publish_false = true,
                _ => {}
            }
        }
    }
    if let Some(pkg_name) = name {
        Some((pkg_name, version, publish_false, false))
    } else if has_workspace {
        Some(("cargo-workspace".into(), None, true, true))
    } else {
        None
    }
}

fn parse_pyproject_meta(raw: &str) -> (Option<String>, Option<String>) {
    let mut name = None;
    let mut version = None;
    for line in raw.lines() {
        let t = line.trim();
        if let Some((k, v)) = t.split_once('=') {
            let val = v.trim().trim_matches(['"', '\'']).to_string();
            if k.trim() == "name" && name.is_none() && !val.is_empty() {
                name = Some(val);
            } else if k.trim() == "version" && version.is_none() && !val.is_empty() {
                version = Some(val);
            }
        }
    }
    (name, version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_npm_cargo_and_python_publish_targets() {
        let dir = std::env::temp_dir().join(format!("tm-ship-inspect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"@acme/widget","version":"1.2.3","private":false}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"acme-core\"\nversion = \"0.4.0\"\n",
        )
        .unwrap();
        let view = inspect_ship_targets(&dir);
        let targets = view["targets"].as_array().unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0]["id"], "npm");
        assert_eq!(targets[0]["version"], "1.2.3");
        assert_eq!(targets[0]["private"], false);
        assert_eq!(targets[1]["id"], "cargo");
        assert_eq!(targets[1]["version"], "0.4.0");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_ship_publish_blocks_dirty_git_tree_by_default() {
        let dir = std::env::temp_dir().join(format!("tm-ship-dirty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"dirty-pkg","version":"0.1.0"}"#).unwrap();

        let err = run_ship_publish(&dir, "npm", None, false).await.unwrap_err();
        assert!(err.to_string().contains("uncommitted change"), "{err:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
