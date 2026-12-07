//! Deterministic lifecycle hook executor for `taskmaster.yaml` (`hooks:` section).
//!
//! Hooks only execute when the project's `taskmaster.yaml` command hash has been approved in
//! `.taskmaster/trusted_yaml.json`, enforcing the same trust gate as `setup`/`archive`.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use serde::Serialize;

use crate::project_config::{LifecycleHook, LoadedProjectConfig};

#[derive(Debug, Clone)]
pub struct HookContext<'a> {
    pub worktree: &'a Path,
    pub run_id: &'a str,
    pub event: &'a str,
    pub tool: Option<&'a str>,
    pub target: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HookOutcome {
    pub name: String,
    pub event: String,
    pub command: String,
    pub ok: bool,
    pub blocked: bool,
    pub fail_mode: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

fn hook_matches(hook: &LifecycleHook, ctx: &HookContext<'_>) -> bool {
    if !hook.event.eq_ignore_ascii_case(ctx.event) {
        return false;
    }
    let Some(matcher) = hook.matcher.as_deref().map(str::trim).filter(|m| !m.is_empty()) else {
        return true;
    };
    if matcher == "*" {
        return true;
    }
    let haystack = format!(
        "{} {}",
        ctx.tool.unwrap_or_default(),
        ctx.target.unwrap_or_default()
    )
    .to_ascii_lowercase();
    matcher
        .split('|')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .any(|part| haystack.contains(&part))
}

/// Run all matching deterministic hooks for `ctx`. Refuses to execute if `cfg.trusted` is false.
pub fn run_hooks(cfg: &LoadedProjectConfig, ctx: &HookContext<'_>) -> anyhow::Result<Vec<HookOutcome>> {
    if !cfg.trusted {
        anyhow::bail!("taskmaster.yaml commands/hooks are not trusted yet; approve them first");
    }
    let mut outcomes = Vec::new();
    for hook in &cfg.config.hooks {
        if !hook_matches(hook, ctx) {
            continue;
        }
        let start = Instant::now();
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", &hook.command]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", &hook.command]);
            c
        };
        cmd.current_dir(ctx.worktree)
            .env("TASKMASTER_HOOK_EVENT", ctx.event)
            .env("TASKMASTER_HOOK_NAME", &hook.name)
            .env("TASKMASTER_RUN_ID", ctx.run_id)
            .env("TASKMASTER_WORKTREE", ctx.worktree);
        if let Some(tool) = ctx.tool {
            cmd.env("TASKMASTER_HOOK_TOOL", tool);
        }
        if let Some(target) = ctx.target {
            cmd.env("TASKMASTER_HOOK_TARGET", target);
        }
        let out = cmd.output();
        let duration_ms = start.elapsed().as_millis() as u64;
        match out {
            Ok(output) => {
                let ok = output.status.success();
                let blocked = !ok && hook.fail_mode != "warn";
                outcomes.push(HookOutcome {
                    name: hook.name.clone(),
                    event: hook.event.clone(),
                    command: hook.command.clone(),
                    ok,
                    blocked,
                    fail_mode: hook.fail_mode.clone(),
                    exit_code: output.status.code(),
                    stdout: String::from_utf8_lossy(&output.stdout).chars().take(4000).collect(),
                    stderr: String::from_utf8_lossy(&output.stderr).chars().take(4000).collect(),
                    duration_ms,
                });
                if blocked {
                    break;
                }
            }
            Err(err) => {
                let blocked = hook.fail_mode != "warn";
                outcomes.push(HookOutcome {
                    name: hook.name.clone(),
                    event: hook.event.clone(),
                    command: hook.command.clone(),
                    ok: false,
                    blocked,
                    fail_mode: hook.fail_mode.clone(),
                    exit_code: None,
                    stdout: String::new(),
                    stderr: err.to_string(),
                    duration_ms,
                });
                if blocked {
                    break;
                }
            }
        }
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_config::{load, parse_yaml, trust};

    #[test]
    fn parses_and_runs_trusted_hooks_with_block_and_warn_modes() {
        let dir = std::env::temp_dir().join(format!("tm-hooks-test-{}", crate::secret::random_hex(5).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let yaml = r#"
setup: echo setup
hooks:
  pre_tool:
    - name: check-bash
      matcher: bash
      command: echo "hook:$TASKMASTER_HOOK_EVENT:$TASKMASTER_HOOK_TOOL"
      fail_mode: block
  pre_merge:
    - name: fail-warn
      command: exit 1
      fail_mode: warn
"#;
        std::fs::write(dir.join("taskmaster.yaml"), yaml).unwrap();
        let parsed = parse_yaml(yaml).unwrap();
        assert_eq!(parsed.hooks.len(), 2);

        // Untrusted config must refuse execution.
        let loaded = load(&dir).unwrap().unwrap();
        assert!(!loaded.trusted);
        assert!(run_hooks(
            &loaded,
            &HookContext {
                worktree: &dir,
                run_id: "r1",
                event: "pre_tool",
                tool: Some("bash"),
                target: None,
            },
        )
        .is_err());

        // Approve hash -> hooks execute deterministically.
        trust(&dir, &loaded.hash).unwrap();
        let loaded = load(&dir).unwrap().unwrap();
        assert!(loaded.trusted);
        let res = run_hooks(
            &loaded,
            &HookContext {
                worktree: &dir,
                run_id: "r1",
                event: "pre_tool",
                tool: Some("bash"),
                target: None,
            },
        )
        .unwrap();
        assert_eq!(res.len(), 1);
        assert!(res[0].ok);
        assert!(res[0].stdout.contains("hook:pre_tool:bash"));

        let warn_res = run_hooks(
            &loaded,
            &HookContext {
                worktree: &dir,
                run_id: "r1",
                event: "pre_merge",
                tool: None,
                target: None,
            },
        )
        .unwrap();
        assert_eq!(warn_res.len(), 1);
        assert!(!warn_res[0].ok);
        assert!(!warn_res[0].blocked);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
