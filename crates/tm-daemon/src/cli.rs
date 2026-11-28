//! Standalone CLI for Taskmaster (`taskmaster` / `tm` and `tm-daemon` subcommands).
//!
//! Covers first-time provider setup, interactive or headless runs, preflight checks,
//! run inspection/resume/approve/cancel, config management, log tailing, and
//! consent-gated True RSI GitHub issue reporting.

use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, bail};
use serde_json::{Value, json};
use tm_core::{Event, Run, RunPhase, totals, valid_key};
use tm_harness::{HARNESSES, harness, provider_report, provider_reports, require_model};

use crate::doctor::{CheckStatus, DoctorReport};
use crate::hosts::LiveFetch;
use crate::live::Live;
use crate::rsi::{RsiDraftRequest, RsiSubmitRequest, build_draft, submit_issue, validate_repo};
use crate::secret::random_hex;
use crate::settings::{
    Settings, agent_limit, effective_effort_routing, global_settings_file, load_price_table,
    offline_env_enabled, settings_file, write_setting_at,
};
use crate::store::{FileStore, Records};
use crate::{Config, Harnesses, Models, Outcome, Roles, RunMode, RunRequest, check_models, drive};

/// Returned for invalid CLI flags/arguments so `main` prints usage without treating
/// a command-line typo as a runtime bug for True RSI.
#[derive(Debug)]
pub struct CliUsageError(pub String);

impl std::fmt::Display for CliUsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CliUsageError {}

/// Friendly help text for the standalone `taskmaster` / `tm` CLI.
pub const CLI_USAGE: &str = "\
taskmaster — autonomous multi-agent coding orchestrator

Usage:
  taskmaster setup [<project>] [--global] [--provider <h>] [--model <m>] [--yes]
  taskmaster run [<prompt>] [--project <dir>] [--provider <h>] [--model <m>]
                 [--mode auto|code|agent] [--yes] [--parallel <n>] [--timeout <secs>]
                 [--plan <file> | --prompt <text> | --prompt-file <path>]
                 [--worker <h|auto>] [--mid <h>] [--master <h>] [--reviewer <h>] [--verifier <h>]
                 [--worker-model <m>] [--mid-model <m>] [--master-model <m>]
                 [--reviewer-model <m>] [--verifier-model <m>]
                 [--run <id>] [--template <next|dir>] [--prices <file>]
                 [--offline] [--no-runtime-checks] [--no-effort-routing]
  taskmaster status [<project>] [--run <id>] [--json]
  taskmaster resume [<run-id>] [<project>] [--yes] [--provider <h>] [--model <m>]
  taskmaster approve [<run-id>] [<project>] [--note <text>]
  taskmaster cancel [<run-id>] [<project>]
  taskmaster doctor [<project>] [--json]
  taskmaster config [<project>] [show | set-provider <h> [--model <m>] | set <role> <h> | set-rsi <on|off> [--repo <owner/repo>] | reset] [--global] [--json]
  taskmaster logs [--lines <n>]
  taskmaster issue [<project>] [--run <id>] [--review <id>] [--error <text>] [--title <t>] [--notes <text>] [--repo <owner/repo>] [--dry-run] [--yes]

Web UI / Daemon & Evaluation:
  taskmaster serve <project> [--bind <addr>] [--lan] [--tailscale] [--auto-resume] [--offline] [--web <dir>]
  taskmaster preview [<project>] [--run <id>] [--port <n>] [--open]
  taskmaster providers [--harness <h>]
  taskmaster report [<project>] [--run <id>] [--json] [--append <file>]
  taskmaster --version

Harnesses: claude, agy, grok, codex, opencode (worker also accepts auto)
Quickstart:
  1. taskmaster setup                  # detect installed CLIs and choose default provider
  2. taskmaster doctor                 # check git, providers, Node Code Mode, sandbox
  3. taskmaster run \"Add dark mode\"    # plan, review, approve interactively, and build";

#[derive(Debug, Clone)]
pub enum Command {
    Setup(SetupArgs),
    Run(Box<RunArgs>),
    Doctor(DoctorArgs),
    Status(StatusArgs),
    Resume(ResumeArgs),
    Approve(ApproveArgs),
    Cancel(CancelArgs),
    Config(ConfigArgs),
    Logs(LogsArgs),
    Issue(IssueArgs),
}

#[derive(Debug, Clone)]
pub struct SetupArgs {
    pub project: PathBuf,
    pub global: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub yes: bool,
}

#[derive(Debug, Clone)]
pub struct RunArgs {
    pub project: PathBuf,
    pub prompt: Option<String>,
    pub prompt_file: Option<PathBuf>,
    pub plan: Option<PathBuf>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub mode: RunMode,
    pub run_id: Option<String>,
    pub parallel: usize,
    pub timeout: Option<u64>,
    pub dictionary: Option<PathBuf>,
    pub commons: Option<PathBuf>,
    pub prices: Option<PathBuf>,
    pub template: Option<String>,
    pub yes: bool,
    pub no_runtime_checks: bool,
    pub no_effort_routing: bool,
    pub offline: bool,
    pub roles: Roles,
    pub models: Models,
}

#[derive(Debug, Clone)]
pub struct DoctorArgs {
    pub project: PathBuf,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct StatusArgs {
    pub project: PathBuf,
    pub run: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct ResumeArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub yes: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ApproveArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CancelArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
}

#[derive(Debug, Clone)]
pub enum ConfigAction {
    Show,
    SetProvider { provider: String, model: Option<String> },
    SetRole { role: String, provider: String },
    SetRsi { ask_on_error: bool, repo: Option<String> },
    Reset,
}

#[derive(Debug, Clone)]
pub struct ConfigArgs {
    pub project: PathBuf,
    pub global: bool,
    pub json: bool,
    pub action: ConfigAction,
}

#[derive(Debug, Clone)]
pub struct LogsArgs {
    pub lines: usize,
}

#[derive(Debug, Clone)]
pub struct IssueArgs {
    pub project: PathBuf,
    pub run: Option<String>,
    pub review: Option<String>,
    pub error: Option<String>,
    pub title: Option<String>,
    pub notes: Option<String>,
    pub repo: Option<String>,
    pub dry_run: bool,
    pub yes: bool,
}

pub enum CliResult {
    Exit(ExitCode),
    RunOutcome {
        outcome: Outcome,
        project: PathBuf,
        run_id: String,
    },
}

/// Returns `Some(Ok(cmd))` if `argv[0]` matches one of the standalone CLI subcommands,
/// `Some(Err(...))` if parsing that subcommand failed, or `None` for legacy `tm-daemon`
/// syntax / built-in subcommands (`serve`, `providers`, `preview`, `eval`, `report`).
pub fn try_parse(argv: &[String]) -> Option<anyhow::Result<Command>> {
    let first = argv.first()?.as_str();
    let rest = &argv[1..];
    match first {
        "setup" | "init" => Some(parse_setup(rest)),
        "run" | "start" => Some(parse_run(rest)),
        "doctor" => Some(parse_doctor(rest)),
        "status" | "runs" => Some(parse_status(rest)),
        "resume" => Some(parse_resume(rest)),
        "approve" => Some(parse_approve(rest)),
        "cancel" => Some(parse_cancel(rest)),
        "config" => Some(parse_config(rest)),
        "logs" => Some(parse_logs(rest)),
        "issue" | "report-issue" => Some(parse_issue(rest)),
        _ => None,
    }
}

fn usage_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(CliUsageError(msg.into()))
}

fn next_val(it: &mut impl Iterator<Item = String>, flag: &str, usage: &str) -> anyhow::Result<String> {
    it.next()
        .ok_or_else(|| usage_err(format!("{flag} needs a value\n{usage}")))
}

fn is_help_flag(s: &str) -> bool {
    matches!(s, "-h" | "--help" | "help")
}

fn parse_setup(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster setup [<project>] [--global] [--provider <h>] [--model <m>] [--yes]";
    let mut args = SetupArgs {
        project: PathBuf::from("."),
        global: false,
        provider: None,
        model: None,
        yes: false,
    };
    let mut project_set = false;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--global" | "-g" => args.global = true,
            "--provider" | "-p" => args.provider = Some(next_val(&mut it, "--provider", usage)?),
            "--model" | "-m" => args.model = Some(next_val(&mut it, "--model", usage)?),
            "--yes" | "-y" => args.yes = true,
            "--project" => {
                args.project = PathBuf::from(next_val(&mut it, "--project", usage)?);
                project_set = true;
            }
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            path if !project_set => {
                args.project = PathBuf::from(path);
                project_set = true;
            }
            extra => return Err(usage_err(format!("unexpected argument `{extra}`\n{usage}"))),
        }
    }
    Ok(Command::Setup(args))
}

fn parse_run(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster run [<prompt>] [--project <dir>] [--provider <h>] [--model <m>] [--mode auto|code|agent] [--yes] [--parallel <n>] [--timeout <secs>] [--run <id>]";
    let mut args = RunArgs {
        project: PathBuf::from("."),
        prompt: None,
        prompt_file: None,
        plan: None,
        provider: None,
        model: None,
        mode: RunMode::Auto,
        run_id: None,
        parallel: 4,
        timeout: None,
        dictionary: None,
        commons: None,
        prices: None,
        template: None,
        yes: false,
        no_runtime_checks: false,
        no_effort_routing: false,
        offline: false,
        roles: Roles::default(),
        models: Models::default(),
    };
    let mut positional_prompt: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--prompt" => args.prompt = Some(next_val(&mut it, "--prompt", usage)?),
            "--prompt-file" => args.prompt_file = Some(PathBuf::from(next_val(&mut it, "--prompt-file", usage)?)),
            "--plan" => args.plan = Some(PathBuf::from(next_val(&mut it, "--plan", usage)?)),
            "--provider" | "-p" => args.provider = Some(next_val(&mut it, "--provider", usage)?),
            "--model" | "-m" => args.model = Some(next_val(&mut it, "--model", usage)?),
            "--worker" => args.roles.worker = next_val(&mut it, "--worker", usage)?,
            "--mid" => args.roles.mid = next_val(&mut it, "--mid", usage)?,
            "--master" => args.roles.master = next_val(&mut it, "--master", usage)?,
            "--reviewer" => args.roles.reviewer = next_val(&mut it, "--reviewer", usage)?,
            "--verifier" => args.roles.verifier = next_val(&mut it, "--verifier", usage)?,
            "--worker-model" => args.models.worker = Some(next_val(&mut it, "--worker-model", usage)?),
            "--mid-model" => args.models.mid = Some(next_val(&mut it, "--mid-model", usage)?),
            "--master-model" => args.models.master = Some(next_val(&mut it, "--master-model", usage)?),
            "--reviewer-model" => args.models.reviewer = Some(next_val(&mut it, "--reviewer-model", usage)?),
            "--verifier-model" => args.models.verifier = Some(next_val(&mut it, "--verifier-model", usage)?),
            "--mode" => {
                let raw = next_val(&mut it, "--mode", usage)?;
                args.mode = RunMode::parse(&raw)
                    .ok_or_else(|| usage_err(format!("unknown mode `{raw}` (use auto, code, or agent)")))?;
            }
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--parallel" => {
                let raw = next_val(&mut it, "--parallel", usage)?;
                args.parallel = raw
                    .parse()
                    .map_err(|_| usage_err(format!("--parallel `{raw}` must be a positive number")))?;
                if args.parallel == 0 {
                    return Err(usage_err("--parallel must be 1 or greater"));
                }
            }
            "--timeout" => {
                let raw = next_val(&mut it, "--timeout", usage)?;
                args.timeout = Some(
                    raw.parse()
                        .map_err(|_| usage_err(format!("--timeout `{raw}` must be seconds (0 for no limit)")))?,
                );
            }
            "--dictionary" => args.dictionary = Some(PathBuf::from(next_val(&mut it, "--dictionary", usage)?)),
            "--commons" => args.commons = Some(PathBuf::from(next_val(&mut it, "--commons", usage)?)),
            "--prices" => args.prices = Some(PathBuf::from(next_val(&mut it, "--prices", usage)?)),
            "--template" => args.template = Some(next_val(&mut it, "--template", usage)?),
            "--yes" | "-y" => args.yes = true,
            "--no-runtime-checks" => args.no_runtime_checks = true,
            "--no-effort-routing" => args.no_effort_routing = true,
            "--offline" => args.offline = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            word => positional_prompt.push(word.to_string()),
        }
    }
    if !positional_prompt.is_empty() {
        if args.prompt.is_some() {
            return Err(usage_err("pass the prompt either positionally or with --prompt, not both"));
        }
        args.prompt = Some(positional_prompt.join(" "));
    }
    if args.plan.is_some() && (args.prompt.is_some() || args.prompt_file.is_some()) {
        return Err(usage_err("pass only one of --plan and --prompt/--prompt-file"));
    }
    if args.prompt.is_some() && args.prompt_file.is_some() {
        return Err(usage_err("pass only one of --prompt and --prompt-file"));
    }
    if args.plan.is_none() && args.prompt.is_none() && args.prompt_file.is_none() {
        return Err(usage_err(format!("pass a prompt or --plan <file>\n{usage}")));
    }
    Ok(Command::Run(Box::new(args)))
}

fn parse_doctor(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster doctor [<project>] [--json]";
    let mut args = DoctorArgs { project: PathBuf::from("."), json: false };
    let mut project_set = false;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--json" => args.json = true,
            "--project" => {
                args.project = PathBuf::from(next_val(&mut it, "--project", usage)?);
                project_set = true;
            }
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            path if !project_set => {
                args.project = PathBuf::from(path);
                project_set = true;
            }
            extra => return Err(usage_err(format!("unexpected argument `{extra}`\n{usage}"))),
        }
    }
    Ok(Command::Doctor(args))
}

fn parse_status(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster status [<project>] [--run <id>] [--json]";
    let mut args = StatusArgs { project: PathBuf::from("."), run: None, json: false };
    let mut project_set = false;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--run" => args.run = Some(next_val(&mut it, "--run", usage)?),
            "--json" => args.json = true,
            "--project" => {
                args.project = PathBuf::from(next_val(&mut it, "--project", usage)?);
                project_set = true;
            }
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            path if !project_set => {
                args.project = PathBuf::from(path);
                project_set = true;
            }
            extra => return Err(usage_err(format!("unexpected argument `{extra}`\n{usage}"))),
        }
    }
    Ok(Command::Status(args))
}

fn parse_resume(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster resume [<run-id>] [<project>] [--yes] [--provider <h>] [--model <m>]";
    let mut args = ResumeArgs {
        run_id: None,
        project: PathBuf::from("."),
        yes: false,
        provider: None,
        model: None,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--provider" | "-p" => args.provider = Some(next_val(&mut it, "--provider", usage)?),
            "--model" | "-m" => args.model = Some(next_val(&mut it, "--model", usage)?),
            "--yes" | "-y" => args.yes = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Resume(args))
}

fn parse_approve(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster approve [<run-id>] [<project>] [--note <text>]";
    let mut args = ApproveArgs { run_id: None, project: PathBuf::from("."), note: None };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--note" => args.note = Some(next_val(&mut it, "--note", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Approve(args))
}

fn parse_cancel(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster cancel [<run-id>] [<project>]";
    let mut args = CancelArgs { run_id: None, project: PathBuf::from(".") };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Cancel(args))
}

fn assign_run_and_project(
    positionals: &[String],
    run_id: &mut Option<String>,
    project: &mut PathBuf,
    usage: &str,
) -> anyhow::Result<()> {
    match positionals {
        [] => {}
        [one] => {
            if one == "." || Path::new(one).is_dir() {
                *project = PathBuf::from(one);
            } else if run_id.is_none() {
                *run_id = Some(one.clone());
            } else {
                *project = PathBuf::from(one);
            }
        }
        [first, second] => {
            if run_id.is_none() {
                *run_id = Some(first.clone());
            }
            *project = PathBuf::from(second);
        }
        _ => return Err(usage_err(format!("too many positional arguments\n{usage}"))),
    }
    Ok(())
}

fn parse_config(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster config [<project>] [show | set-provider <h> [--model <m>] | set <role> <h> | set-rsi <on|off> [--repo <owner/repo>] | reset] [--global] [--json]";
    let mut project = PathBuf::from(".");
    let mut global = false;
    let mut json = false;
    let mut rest_words: Vec<String> = Vec::new();
    let mut model: Option<String> = None;
    let mut repo: Option<String> = None;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--global" | "-g" => global = true,
            "--json" => json = true,
            "--project" => project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--model" | "-m" => model = Some(next_val(&mut it, "--model", usage)?),
            "--repo" => repo = Some(next_val(&mut it, "--repo", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            word => rest_words.push(word.to_string()),
        }
    }
    let words: &[String] = match rest_words.first().map(String::as_str) {
        Some(first) if !matches!(first, "show" | "set-provider" | "set" | "set-rsi" | "reset") && Path::new(first).exists() => {
            project = PathBuf::from(first);
            &rest_words[1..]
        }
        _ => &rest_words,
    };
    let action = match words.first().map(String::as_str) {
        None | Some("show") => ConfigAction::Show,
        Some("set-provider") => {
            let provider = words
                .get(1)
                .cloned()
                .ok_or_else(|| usage_err(format!("set-provider needs a harness id\n{usage}")))?;
            ConfigAction::SetProvider { provider, model }
        }
        Some("set") => {
            let role = words
                .get(1)
                .cloned()
                .ok_or_else(|| usage_err(format!("set needs <role> <provider>\n{usage}")))?;
            let provider = words
                .get(2)
                .cloned()
                .ok_or_else(|| usage_err(format!("set needs <role> <provider>\n{usage}")))?;
            ConfigAction::SetRole { role, provider }
        }
        Some("set-rsi") => {
            let flag = words
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .ok_or_else(|| usage_err(format!("set-rsi needs on or off\n{usage}")))?;
            let ask_on_error = match flag.as_str() {
                "on" | "true" | "1" | "yes" => true,
                "off" | "false" | "0" | "no" => false,
                _ => return Err(usage_err(format!("set-rsi expects `on` or `off`\n{usage}"))),
            };
            ConfigAction::SetRsi { ask_on_error, repo }
        }
        Some("reset") => ConfigAction::Reset,
        Some(other) => return Err(usage_err(format!("unknown config action `{other}`\n{usage}"))),
    };
    Ok(Command::Config(ConfigArgs { project, global, json, action }))
}

fn parse_logs(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster logs [--lines <n>]";
    let mut lines = 50usize;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--lines" | "-n" => {
                let raw = next_val(&mut it, "--lines", usage)?;
                lines = raw
                    .parse()
                    .map_err(|_| usage_err(format!("--lines `{raw}` must be a number")))?;
            }
            other => return Err(usage_err(format!("unknown option `{other}`\n{usage}"))),
        }
    }
    Ok(Command::Logs(LogsArgs { lines }))
}

fn parse_issue(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster issue [<project>] [--run <id>] [--review <id>] [--error <text>] [--title <t>] [--notes <text>] [--repo <owner/repo>] [--dry-run] [--yes]";
    let mut args = IssueArgs {
        project: PathBuf::from("."),
        run: None,
        review: None,
        error: None,
        title: None,
        notes: None,
        repo: None,
        dry_run: false,
        yes: false,
    };
    let mut project_set = false;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" => {
                args.project = PathBuf::from(next_val(&mut it, "--project", usage)?);
                project_set = true;
            }
            "--run" => args.run = Some(next_val(&mut it, "--run", usage)?),
            "--review" => args.review = Some(next_val(&mut it, "--review", usage)?),
            "--error" => args.error = Some(next_val(&mut it, "--error", usage)?),
            "--title" => args.title = Some(next_val(&mut it, "--title", usage)?),
            "--notes" => args.notes = Some(next_val(&mut it, "--notes", usage)?),
            "--repo" => args.repo = Some(next_val(&mut it, "--repo", usage)?),
            "--dry-run" => args.dry_run = true,
            "--yes" | "-y" => args.yes = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            path if !project_set => {
                args.project = PathBuf::from(path);
                project_set = true;
            }
            extra => return Err(usage_err(format!("unexpected argument `{extra}`\n{usage}"))),
        }
    }
    Ok(Command::Issue(args))
}

/// Execute a parsed standalone CLI command.
pub async fn execute(cmd: Command) -> anyhow::Result<CliResult> {
    match cmd {
        Command::Setup(args) => {
            run_setup(args).await?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Run(args) => run_task(*args).await,
        Command::Doctor(args) => {
            let exit = run_doctor(args)?;
            Ok(CliResult::Exit(exit))
        }
        Command::Status(args) => {
            run_status(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Resume(args) => run_resume(args).await,
        Command::Approve(args) => run_approve(args).await,
        Command::Cancel(args) => {
            run_cancel(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Config(args) => {
            run_config(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Logs(args) => {
            run_logs(args);
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Issue(args) => {
            run_issue(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
    }
}

fn canonical_project(project: &Path) -> anyhow::Result<PathBuf> {
    project
        .canonicalize()
        .with_context(|| format!("cannot open {}", project.display()))
}

fn validate_harness(id: &str) -> anyhow::Result<()> {
    if !HARNESSES.contains(&id) {
        bail!("unknown harness `{id}`: use one of {}", HARNESSES.join(", "));
    }
    Ok(())
}

fn set_all_roles(provider: &str, model: Option<String>) -> (serde_json::Map<String, Value>, Models) {
    let mut roles = serde_json::Map::new();
    for role in Roles::NAMES {
        roles.insert(role.into(), json!(provider));
    }
    let models = Models {
        worker: model.clone(),
        mid: model.clone(),
        master: model.clone(),
        reviewer: model.clone(),
        verifier: model,
    };
    (roles, models)
}

fn interactive_tty() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn prompt_line(label: &str) -> anyhow::Result<String> {
    print!("{label}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn confirm_yes(label: &str, default_yes: bool) -> anyhow::Result<bool> {
    let reply = prompt_line(label)?.to_ascii_lowercase();
    if reply.is_empty() {
        return Ok(default_yes);
    }
    Ok(matches!(reply.as_str(), "y" | "yes"))
}

async fn run_setup(args: SetupArgs) -> anyhow::Result<()> {
    let target_file = if args.global {
        global_settings_file()?
    } else {
        let project = canonical_project(&args.project)?;
        project.join(".taskmaster/config.json")
    };

    let reports = provider_reports().await;
    println!("Taskmaster Setup — Provider Check:\n");
    for r in &reports {
        let state = if r.installed { "installed" } else { "missing" };
        println!("  {:10} {:14} [{}]", r.id, r.name, state);
        if !r.installed {
            println!("             install: {}", r.install);
        } else if !r.login.is_empty() {
            println!("             login:   {}", r.login);
        }
    }
    println!();

    let chosen_provider = if let Some(p) = &args.provider {
        validate_harness(p)?;
        p.clone()
    } else {
        let installed: Vec<&tm_harness::ProviderReport> = reports.iter().filter(|r| r.installed).collect();
        if installed.is_empty() {
            bail!(
                "no supported provider CLI was found on PATH.\nInstall one first (for example `claude`, `codex`, `agy`, `grok`, or `opencode`), then re-run `taskmaster setup`."
            );
        }
        if !args.yes && interactive_tty() {
            println!("Installed providers:");
            for (idx, r) in installed.iter().enumerate() {
                println!("  {}) {} ({})", idx + 1, r.id, r.name);
            }
            let raw = prompt_line(&format!(
                "Default provider for all roles [1 = {}]: ",
                installed[0].id
            ))?;
            if raw.is_empty() {
                installed[0].id.clone()
            } else if let Ok(num) = raw.parse::<usize>()
                && (1..=installed.len()).contains(&num)
            {
                installed[num - 1].id.clone()
            } else {
                validate_harness(&raw)?;
                raw
            }
        } else {
            installed[0].id.clone()
        }
    };

    let report = provider_report(&chosen_provider).await;
    let chosen_model = if let Some(m) = &args.model {
        require_model(&report, "--model", m)?;
        Some(m.clone())
    } else if !args.yes && interactive_tty() && !report.models.is_empty() {
        println!("\nAvailable models for `{chosen_provider}`:");
        for (idx, m) in report.models.iter().take(12).enumerate() {
            let def = if m.default { " (default)" } else { "" };
            println!("  {}) {}{}", idx + 1, m.id, def);
        }
        let raw = prompt_line("Model id (Enter for provider default): ")?;
        if raw.is_empty() {
            None
        } else if let Ok(num) = raw.parse::<usize>()
            && (1..=report.models.len().min(12)).contains(&num)
        {
            Some(report.models[num - 1].id.clone())
        } else {
            require_model(&report, "--model", &raw)?;
            Some(raw)
        }
    } else {
        None
    };

    let ask_rsi = if !args.yes && interactive_tty() {
        confirm_yes(
            "Ask before filing a redacted GitHub issue on errors (True RSI)? [Y/n]: ",
            true,
        )?
    } else {
        true
    };

    let (roles_map, models_struct) = set_all_roles(&chosen_provider, chosen_model.clone());
    write_setting_at(&target_file, "roles", Value::Object(roles_map), false)?;
    write_setting_at(&target_file, "models", serde_json::to_value(&models_struct)?, false)?;
    write_setting_at(&target_file, "rsi", json!({ "ask_on_error": ask_rsi }), true)?;

    println!(
        "\nSaved configuration to {}:\n  provider: {}\n  model:    {}\n  True RSI: {}",
        target_file.display(),
        chosen_provider,
        chosen_model.as_deref().unwrap_or("(provider default)"),
        if ask_rsi { "ask on error (on)" } else { "off" }
    );
    Ok(())
}

fn fill_roles_and_models(
    saved_roles: &serde_json::Map<String, Value>,
    saved_models: &Models,
    explicit_roles: &Roles,
    explicit_models: &Models,
    provider: Option<&str>,
    model: Option<&str>,
) -> anyhow::Result<(Roles, Models)> {
    let mut chosen = match serde_json::to_value(explicit_roles)? {
        Value::Object(map) => map,
        _ => Default::default(),
    };
    let mut models = if chosen.values().all(|v| v.as_str().is_none_or(|s| s.trim().is_empty())) {
        saved_models.clone()
    } else {
        Models::default()
    };

    if let Some(p) = provider {
        if !p.eq_ignore_ascii_case("auto") {
            validate_harness(p)?;
        }
        // `--provider` sets every role not explicitly passed by a role flag.
        for role in Roles::NAMES {
            if explicit_roles.get(role).trim().is_empty() {
                chosen.insert(role.into(), json!(p));
            }
        }
        if let Some(m) = model {
            for role in Roles::NAMES {
                if explicit_roles.get(role).trim().is_empty() {
                    set_role_model(&mut models, role, Some(m.to_string()));
                }
            }
        }
    }

    if let Some(m) = explicit_models.worker.clone() {
        models.worker = Some(m);
    }
    if let Some(m) = explicit_models.mid.clone() {
        models.mid = Some(m);
    }
    if let Some(m) = explicit_models.master.clone() {
        models.master = Some(m);
    }
    if let Some(m) = explicit_models.reviewer.clone() {
        models.reviewer = Some(m);
    }
    if let Some(m) = explicit_models.verifier.clone() {
        models.verifier = Some(m);
    }
    if provider.is_none()
        && let Some(m) = model
    {
        for role in Roles::NAMES {
            if get_role_model(&models, role).is_none() {
                set_role_model(&mut models, role, Some(m.to_string()));
            }
        }
    }

    let roles = Roles::resolve(saved_roles, &chosen).context(
        "no providers configured yet; run `taskmaster setup` or pass --provider <claude|agy|grok|codex|opencode>",
    )?;
    Ok((roles, models))
}

fn get_role_model<'a>(models: &'a Models, role: &str) -> Option<&'a str> {
    match role {
        "worker" => models.worker.as_deref(),
        "mid" => models.mid.as_deref(),
        "master" => models.master.as_deref(),
        "reviewer" => models.reviewer.as_deref(),
        "verifier" => models.verifier.as_deref(),
        _ => None,
    }
}

fn set_role_model(models: &mut Models, role: &str, value: Option<String>) {
    match role {
        "worker" => models.worker = value,
        "mid" => models.mid = value,
        "master" => models.master = value,
        "reviewer" => models.reviewer = value,
        "verifier" => models.verifier = value,
        _ => {}
    }
}

fn new_run_id() -> String {
    match random_hex(4) {
        Ok(hex) => format!("run-{hex}"),
        Err(_) => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("run-{secs}")
        }
    }
}

async fn run_task(args: RunArgs) -> anyhow::Result<CliResult> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;

    let (mut roles, mut models) = fill_roles_and_models(
        &Settings::saved_roles(&project),
        &settings.models,
        &args.roles,
        &args.models,
        args.provider.as_deref(),
        args.model.as_deref(),
    )?;
    roles.resolve_auto(&records, &mut models, "normal", "general");
    check_models(&roles, &models).await?;

    let plan = match &args.plan {
        Some(path) => Some(
            serde_json::from_reader(
                std::fs::File::open(path)
                    .with_context(|| format!("cannot read {}", path.display()))?,
            )
            .with_context(|| format!("{} is not a plan", path.display()))?,
        ),
        None => None,
    };
    let prompt = if let Some(text) = args.prompt.clone() {
        Some(text)
    } else if let Some(path) = &args.prompt_file {
        Some(
            std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?,
        )
    } else {
        None
    };
    if prompt.as_ref().is_some_and(|t| t.trim().is_empty()) {
        bail!("the prompt is empty");
    }

    let run_id = args.run_id.unwrap_or_else(new_run_id);
    if !valid_key(&run_id) {
        bail!("run id `{run_id}` must use letters, digits, `_`, and `-`");
    }

    let request = RunRequest {
        prompt: prompt.clone(),
        plan: plan.clone(),
        roles: roles.clone(),
        models: models.clone(),
        parallel: Some(args.parallel),
        timeout_secs: args.timeout,
        max_cost_usd: (settings.agents.budget_usd > 0.0).then_some(settings.agents.budget_usd),
        template: args.template.clone(),
        mode: args.mode,
        permission_mode: None,
        goal: None,
        hold: false,
        race: None,
    };
    records.save_request(&run_id, &request)?;

    let mut config = Config::new(&project);
    config.skills = Some(crate::skills::default_root());
    config.plan = plan;
    config.prompt = prompt;
    config.yes = args.yes;
    config.runtime_checks = !args.no_runtime_checks;
    config.parallel = args.parallel;
    config.timeout = agent_limit(args.timeout.unwrap_or(settings.agents.timeout_secs));
    config.dictionary = args.dictionary;
    config.commons = args
        .commons
        .or_else(|| crate::settings::home_dir().map(|h| h.join(".taskmaster/commons")));
    config.run_id = run_id.clone();
    config.template = args.template;
    config.models = models;
    config.store = settings.store(&project)?;
    config.checker = settings.checker.enabled;
    config.code_mode = settings.code_mode.enabled;
    config.code_script_secs = settings.code_mode.script_secs;
    config.code_sh_secs = settings.code_mode.sh_secs;
    config.worker_shell = settings.sandbox.shell;
    config.package_indexes = settings.sandbox.package_indexes;
    config.effort_routing = if args.no_effort_routing {
        false
    } else {
        effective_effort_routing(settings.agents.effort_routing)
    };
    config.offline = args.offline || offline_env_enabled();
    config.brownfield_scout = settings.scout.enabled;
    config.brownfield_scout_min_files = settings.scout.min_files;
    config.prices = load_price_table(&settings, &project, args.prices.as_deref())?;
    config.remote = settings.remote();

    println!("taskmaster: starting run `{run_id}` in {}", project.display());
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let mut outcome = match drive(config.clone(), harnesses.clone()).await {
        Ok(o) => o,
        Err(err) => return Err(err),
    };

    if let Outcome::NeedsApproval { summary } = &outcome {
        println!("\nPlan ready for `{run_id}`:\n{summary}\n");
        if interactive_tty() {
            if confirm_yes("Approve and build this plan? [Y/n]: ", true)? {
                config.yes = true;
                outcome = drive(config, harnesses).await?;
            } else {
                println!(
                    "Kept plan waiting. Approve later with:\n  taskmaster approve {run_id}"
                );
            }
        } else {
            eprintln!(
                "taskmaster: plan awaiting approval. Approve and build with:\n  taskmaster approve {run_id}"
            );
        }
    }

    Ok(CliResult::RunOutcome { outcome, project, run_id })
}

fn run_doctor(args: DoctorArgs) -> anyhow::Result<ExitCode> {
    let project = canonical_project(&args.project)?;
    let report = crate::doctor::run(&project);
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_doctor(&report));
    }
    Ok(if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

pub fn render_doctor(report: &DoctorReport) -> String {
    let mut out = format!("Taskmaster Doctor — {}\n\n", report.summary);
    for c in &report.checks {
        let tag = match c.status {
            CheckStatus::Ok => "[ok]  ",
            CheckStatus::Warn => "[warn]",
            CheckStatus::Fail => "[fail]",
        };
        out.push_str(&format!("  {tag} {:22} {}\n", c.label, c.detail));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("         fix: {fix}\n"));
        }
    }
    out
}

fn run_status(args: StatusArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let records = Settings::load(&project)?.records(&project)?;

    if let Some(run_id) = args.run {
        let info = summarize_run(&records, &run_id)?
            .with_context(|| format!("there is no run `{run_id}` in {}", project.display()))?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else {
            println!("Run: {}", info["id"].as_str().unwrap_or(&run_id));
            println!("Phase: {}", info["phase"].as_str().unwrap_or("unknown"));
            if let Some(prompt) = info["prompt"].as_str() {
                println!("Prompt: {}", prompt.lines().next().unwrap_or(""));
            }
            if let Some(branch) = info["branch"].as_str() {
                println!("Branch: {branch}");
            }
            println!(
                "Usage: {} tokens, ${:.4}",
                info["tokens"].as_u64().unwrap_or(0),
                info["cost_usd"].as_f64().unwrap_or(0.0)
            );
            if let Some(err) = info["error"].as_str() {
                println!("Error: {err}");
            }
            if let Some(pages) = info["pages"].as_array()
                && !pages.is_empty()
            {
                println!("Units:");
                for p in pages {
                    println!(
                        "  - {:20} {}",
                        p["id"].as_str().unwrap_or(""),
                        p["state"].as_str().unwrap_or("unknown")
                    );
                }
            }
        }
        return Ok(());
    }

    let ids = records.run_ids()?;
    let mut rows = Vec::new();
    for id in ids {
        if let Some(row) = summarize_run(&records, &id)? {
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));

    if args.json {
        println!("{}", serde_json::to_string_pretty(&json!({ "runs": rows }))?);
        return Ok(());
    }
    if rows.is_empty() {
        println!("No runs recorded in {}.", project.display());
        println!("Start one with: taskmaster run \"Describe what to build\"");
        return Ok(());
    }
    println!(
        "{:<18} {:<18} {:<10} {:>10}  SUMMARY",
        "RUN", "PHASE", "UNITS", "COST"
    );
    for r in rows {
        let id = r["id"].as_str().unwrap_or("");
        let phase = r["phase"].as_str().unwrap_or("unknown");
        let passed = r["passed"].as_u64().unwrap_or(0);
        let total = r["total_pages"].as_u64().unwrap_or(0);
        let units = if total > 0 {
            format!("{passed}/{total}")
        } else {
            "-".into()
        };
        let cost = format!("${:.3}", r["cost_usd"].as_f64().unwrap_or(0.0));
        let note = r["error"]
            .as_str()
            .or_else(|| r["prompt"].as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("");
        let note_clipped: String = note.chars().take(60).collect();
        println!("{id:<18} {phase:<18} {units:<10} {cost:>10}  {note_clipped}");
    }
    Ok(())
}

fn summarize_run(records: &Records, run_id: &str) -> anyhow::Result<Option<Value>> {
    let events = records.events(run_id)?;
    let status = records.status(run_id)?;
    let req = records.request(run_id)?;
    if events.is_empty() && status.is_none() && req.is_none() {
        return Ok(None);
    }
    let meta = records.meta(run_id)?;
    let ledger = records.ledger(run_id)?;
    let tot = totals(&ledger);
    let parallel = meta.as_ref().map(|m| m.parallel).unwrap_or(4);
    let run = Run::replay_with(parallel, meta.as_ref().is_some_and(|m| m.focused), events);

    let phase = status
        .as_ref()
        .and_then(|s| s["phase"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| phase_label(run.phase).to_string());
    let error = status
        .as_ref()
        .and_then(|s| s["error"].as_str())
        .map(str::to_string);
    let pages: Vec<Value> = run
        .pages
        .iter()
        .map(|(id, p)| {
            json!({
                "id": id,
                "state": format!("{:?}", p.state).to_ascii_lowercase(),
            })
        })
        .collect();
    let passed = run
        .pages
        .values()
        .filter(|p| p.state == tm_core::PageState::Passed)
        .count();

    Ok(Some(json!({
        "id": run_id,
        "phase": phase,
        "error": error,
        "cancelled": status.as_ref().and_then(|s| s["cancelled"].as_bool()).unwrap_or(false),
        "branch": meta.and_then(|m| m.branch),
        "prompt": req.and_then(|r| r.prompt),
        "passed": passed,
        "total_pages": run.pages.len(),
        "pages": pages,
        "tokens": tot.tokens,
        "cost_usd": tot.cost_usd,
    })))
}

fn phase_label(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Planning => "planning",
        RunPhase::AwaitingApproval => "awaiting_approval",
        RunPhase::Building => "building",
        RunPhase::Reviewing => "reviewing",
        RunPhase::Verifying => "verifying",
        RunPhase::Done => "done",
        RunPhase::Failed => "failed",
    }
}

fn pick_run_id<F>(records: &Records, explicit: Option<&str>, predicate: F) -> anyhow::Result<String>
where
    F: Fn(&str, RunPhase) -> bool,
{
    if let Some(id) = explicit {
        return Ok(id.to_string());
    }
    let mut ids = records.run_ids()?;
    ids.reverse();
    for id in ids {
        let events = records.events(&id)?;
        let status = records.status(&id)?;
        if events.is_empty() && status.is_none() {
            continue;
        }
        let run = Run::replay(4, events);
        if predicate(&id, run.phase) {
            return Ok(id);
        }
    }
    bail!("no matching run found; pass --run <id> explicitly")
}

async fn run_resume(args: ResumeArgs) -> anyhow::Result<CliResult> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_run_id(&records, args.run_id.as_deref(), |_, phase| phase != RunPhase::Done)?;

    let saved_req = records.request(&run_id)?.unwrap_or_default();
    let events = records.events(&run_id)?;
    let status = records.status(&run_id)?;
    if events.is_empty() && status.is_none() && saved_req.prompt.is_none() && saved_req.plan.is_none() {
        bail!("there is no run `{run_id}` in {}", project.display());
    }
    let was_cancelled = events.last() == Some(&Event::Cancelled)
        || status.as_ref().and_then(|s| s["cancelled"].as_bool()).unwrap_or(false);

    let (mut roles, mut models) = fill_roles_and_models(
        &Settings::saved_roles(&project),
        &saved_req.models,
        &saved_req.roles,
        &saved_req.models,
        args.provider.as_deref(),
        args.model.as_deref(),
    )?;
    roles.resolve_auto(&records, &mut models, "normal", "general");
    check_models(&roles, &models).await?;

    let mut config = Config::new(&project);
    config.skills = Some(crate::skills::default_root());
    config.run_id = run_id.clone();
    config.prompt = saved_req.prompt;
    config.plan = saved_req.plan;
    config.models = models;
    config.mode = saved_req.mode;
    config.parallel = saved_req.parallel.unwrap_or(4);
    config.timeout = agent_limit(saved_req.timeout_secs.unwrap_or(settings.agents.timeout_secs));
    config.template = saved_req.template;
    config.yes = args.yes || !matches!(Run::replay(config.parallel, events).phase, RunPhase::AwaitingApproval | RunPhase::Planning);
    config.resume_cancelled = was_cancelled;
    config.store = settings.store(&project)?;
    config.checker = settings.checker.enabled;
    config.code_mode = settings.code_mode.enabled;
    config.code_script_secs = settings.code_mode.script_secs;
    config.code_sh_secs = settings.code_mode.sh_secs;
    config.worker_shell = settings.sandbox.shell;
    config.package_indexes = settings.sandbox.package_indexes;
    config.effort_routing = effective_effort_routing(settings.agents.effort_routing);
    config.offline = offline_env_enabled();
    config.brownfield_scout = settings.scout.enabled;
    config.brownfield_scout_min_files = settings.scout.min_files;
    config.prices = load_price_table(&settings, &project, None)?;
    config.remote = settings.remote();

    println!("taskmaster: resuming run `{run_id}`");
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let outcome = drive(config, harnesses).await?;
    Ok(CliResult::RunOutcome { outcome, project, run_id })
}

async fn run_approve(args: ApproveArgs) -> anyhow::Result<CliResult> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_run_id(&records, args.run_id.as_deref(), |_, phase| {
        phase == RunPhase::AwaitingApproval
    })?;

    let events = records.events(&run_id)?;
    let run = Run::replay(4, events);
    if run.phase != RunPhase::AwaitingApproval {
        bail!(
            "run `{run_id}` is not awaiting approval (current phase: {})",
            phase_label(run.phase)
        );
    }

    if let Some(note) = &args.note
        && !note.trim().is_empty()
    {
        let store: std::sync::Arc<dyn crate::Store> = settings
            .store(&project)?
            .unwrap_or_else(|| std::sync::Arc::new(FileStore::in_project(&project)));
        let live = Live::new(store);
        live.add_note(&run_id, "master", note)?;
    }

    let saved_req = records.request(&run_id)?.unwrap_or_default();
    let (mut roles, mut models) = fill_roles_and_models(
        &Settings::saved_roles(&project),
        &saved_req.models,
        &saved_req.roles,
        &saved_req.models,
        None,
        None,
    )?;
    roles.resolve_auto(&records, &mut models, "normal", "general");
    check_models(&roles, &models).await?;

    let mut config = Config::new(&project);
    config.skills = Some(crate::skills::default_root());
    config.run_id = run_id.clone();
    config.prompt = saved_req.prompt;
    config.plan = saved_req.plan;
    config.models = models;
    config.mode = saved_req.mode;
    config.parallel = saved_req.parallel.unwrap_or(4);
    config.timeout = agent_limit(saved_req.timeout_secs.unwrap_or(settings.agents.timeout_secs));
    config.template = saved_req.template;
    config.yes = true;
    config.store = settings.store(&project)?;
    config.checker = settings.checker.enabled;
    config.code_mode = settings.code_mode.enabled;
    config.code_script_secs = settings.code_mode.script_secs;
    config.code_sh_secs = settings.code_mode.sh_secs;
    config.worker_shell = settings.sandbox.shell;
    config.package_indexes = settings.sandbox.package_indexes;
    config.effort_routing = effective_effort_routing(settings.agents.effort_routing);
    config.offline = offline_env_enabled();
    config.brownfield_scout = settings.scout.enabled;
    config.brownfield_scout_min_files = settings.scout.min_files;
    config.prices = load_price_table(&settings, &project, None)?;
    config.remote = settings.remote();

    println!("taskmaster: approved `{run_id}`, building now…");
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let outcome = drive(config, harnesses).await?;
    Ok(CliResult::RunOutcome { outcome, project, run_id })
}

fn run_cancel(args: CancelArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_run_id(&records, args.run_id.as_deref(), |_, phase| {
        !matches!(phase, RunPhase::Done | RunPhase::Failed)
    })?;
    let mut events = records.events(&run_id)?;
    let status = records.status(&run_id)?;
    if events.is_empty() && status.is_none() {
        bail!("there is no run `{run_id}` in {}", project.display());
    }
    let run = Run::replay(4, events.clone());
    if matches!(run.phase, RunPhase::Done | RunPhase::Failed) {
        bail!("run `{run_id}` is already {}", phase_label(run.phase));
    }
    events.push(Event::Cancelled);
    records.save_events(&run_id, &events)?;
    let mut next_status = status.unwrap_or_else(|| json!({}));
    if let Some(obj) = next_status.as_object_mut() {
        obj.insert("phase".into(), json!("Failed"));
        obj.insert("ok".into(), json!(false));
        obj.insert("cancelled".into(), json!(true));
        obj.insert("error".into(), json!("cancelled"));
    }
    records.save_status(&run_id, &next_status)?;
    println!("taskmaster: cancelled run `{run_id}`");
    Ok(())
}

fn run_config(args: ConfigArgs) -> anyhow::Result<()> {
    let target_file = if args.global {
        global_settings_file()?
    } else {
        let project = canonical_project(&args.project)?;
        settings_file(&project)
    };
    let project_for_load = if args.global {
        target_file.parent().and_then(|p| p.parent()).unwrap_or_else(|| Path::new(".")).to_path_buf()
    } else {
        canonical_project(&args.project)?
    };

    match args.action {
        ConfigAction::Show => {
            let s = Settings::load(&project_for_load)?;
            let roles = Settings::saved_roles(&project_for_load);
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "file": target_file.display().to_string(),
                        "roles": roles,
                        "models": s.models,
                        "rsi": {
                            "ask_on_error": s.rsi.ask_on_error,
                            "repo": crate::rsi::target_repo(&s, None).unwrap_or_else(|_| crate::rsi::DEFAULT_REPO.into()),
                        }
                    }))?
                );
            } else {
                println!("Config file: {}", target_file.display());
                println!("Roles:");
                for role in Roles::NAMES {
                    let h = roles.get(role).and_then(|v| v.as_str()).unwrap_or("(unset)");
                    let m = get_role_model(&s.models, role).unwrap_or("default");
                    println!("  {role:<10} {h:<10} model={m}");
                }
                let repo = crate::rsi::target_repo(&s, None).unwrap_or_else(|_| crate::rsi::DEFAULT_REPO.into());
                println!(
                    "True RSI: ask_on_error={}, repo={repo}",
                    if s.rsi.ask_on_error { "on" } else { "off" }
                );
            }
        }
        ConfigAction::SetProvider { provider, model } => {
            validate_harness(&provider)?;
            let (roles_map, models_struct) = set_all_roles(&provider, model.clone());
            write_setting_at(&target_file, "roles", Value::Object(roles_map), false)?;
            write_setting_at(&target_file, "models", serde_json::to_value(&models_struct)?, false)?;
            println!(
                "Updated {} -> all roles={}, model={}",
                target_file.display(),
                provider,
                model.as_deref().unwrap_or("(default)")
            );
        }
        ConfigAction::SetRole { role, provider } => {
            if !Roles::NAMES.contains(&role.as_str()) {
                return Err(usage_err(format!(
                    "unknown role `{role}`: use one of {}",
                    Roles::NAMES.join(", ")
                )));
            }
            if !(role == "worker" && provider.eq_ignore_ascii_case("auto")) {
                validate_harness(&provider)?;
            }
            write_setting_at(&target_file, "roles", json!({ role.clone(): provider }), true)?;
            println!("Updated {} -> {role}={provider}", target_file.display());
        }
        ConfigAction::SetRsi { ask_on_error, repo } => {
            let mut map = serde_json::Map::new();
            map.insert("ask_on_error".into(), json!(ask_on_error));
            if let Some(r) = repo {
                let clean = if r.trim().is_empty() {
                    String::new()
                } else {
                    validate_repo(&r).map_err(|e| anyhow::anyhow!(e))?
                };
                map.insert("repo".into(), json!(clean));
            }
            write_setting_at(&target_file, "rsi", Value::Object(map), true)?;
            println!(
                "Updated {} -> True RSI ask_on_error={}",
                target_file.display(),
                if ask_on_error { "on" } else { "off" }
            );
        }
        ConfigAction::Reset => {
            write_setting_at(&target_file, "roles", json!({}), false)?;
            write_setting_at(&target_file, "models", json!({}), false)?;
            println!("Reset saved provider & model choices in {}", target_file.display());
        }
    }
    Ok(())
}

fn run_logs(args: LogsArgs) {
    let (path, lines) = crate::log::tail(args.lines);
    if let Some(p) = path {
        println!("Log: {p}");
    }
    if lines.is_empty() {
        println!("(no log lines yet)");
    } else {
        for line in lines {
            println!("{line}");
        }
    }
}

fn run_issue(args: IssueArgs) -> anyhow::Result<()> {
    let project = args.project.canonicalize().ok();
    let draft = build_draft(
        project.as_deref(),
        &RsiDraftRequest {
            kind: Some(if args.run.is_some() {
                "run"
            } else if args.review.is_some() {
                "review"
            } else {
                "manual"
            }
            .into()),
            run: args.run,
            review: args.review,
            title: args.title,
            error: args.error,
            notes: args.notes,
            repo: args.repo,
        },
    );

    println!("=== True RSI GitHub Issue Preview ===");
    println!("Repo:  {}", draft.repo);
    println!(
        "Auth:  {}",
        if draft.can_post {
            format!(
                "ready via {} ({})",
                draft.via.as_deref().unwrap_or("github"),
                draft.account.as_deref().unwrap_or("signed in")
            )
        } else {
            "not signed in (browser fallback URL ready)".into()
        }
    );
    println!("Title: {}\n", draft.title);
    println!("{}\n", draft.body);
    println!("(Privacy: tokens, credentials, and `$HOME` paths were scrubbed.)");

    if args.dry_run {
        println!("\nDry run — nothing was submitted.");
        if !draft.can_post {
            println!("Pre-filled URL:\n  {}", draft.github_url);
        }
        return Ok(());
    }

    let approved = if args.yes {
        true
    } else if interactive_tty() {
        confirm_yes(&format!("\nSubmit this issue to {}? [y/N]: ", draft.repo), false)?
    } else {
        println!("\nNot prompting in non-interactive mode (no issue was filed).");
        println!("Re-run with `--yes` after reviewing, or open:\n  {}", draft.github_url);
        return Ok(());
    };

    if !approved {
        println!("Cancelled — no GitHub issue was filed.");
        return Ok(());
    }

    if !draft.can_post {
        println!("GitHub is not signed in via `gh` or a saved token.");
        println!("Open this pre-filled link to submit it in your browser:\n  {}", draft.github_url);
        return Ok(());
    }

    let resp = submit_issue(
        project.as_deref(),
        &RsiSubmitRequest {
            repo: Some(draft.repo),
            title: draft.title,
            body: draft.body,
            labels: draft.labels,
            consent: true,
        },
        &LiveFetch,
    )
    .map_err(|e| anyhow::anyhow!(e.message))?;
    println!("Created issue: {}", resp.url);
    Ok(())
}

/// Interactive True RSI error ask hook invoked when a CLI command hits a runtime failure.
/// Never files automatically without explicit confirmation.
pub fn maybe_prompt_rsi_on_error(project: Option<&Path>, run_id: Option<&str>, error: &str) {
    let settings = project
        .and_then(|p| Settings::load(p).ok())
        .unwrap_or_default();
    if !settings.rsi.ask_on_error {
        return;
    }
    if let (Some(proj), Some(id)) = (project, run_id)
        && let Ok(records) = settings.records(proj)
        && let Ok(Some(st)) = records.status(id)
        && st["cancelled"].as_bool() == Some(true)
    {
        return;
    }
    let draft = build_draft(
        project,
        &RsiDraftRequest {
            kind: Some(if run_id.is_some() { "run" } else { "cli" }.into()),
            run: run_id.map(str::to_string),
            error: Some(error.to_string()),
            ..Default::default()
        },
    );
    if !interactive_tty() {
        let hint = match run_id {
            Some(id) => format!("taskmaster issue --run {id}"),
            None => "taskmaster issue".into(),
        };
        eprintln!("taskmaster: want to report this problem on {}? Run `{hint}`.", draft.repo);
        return;
    }

    eprintln!("\ntaskmaster: ran into an error ({})", draft.title);
    let Ok(want_preview) = confirm_yes(
        &format!("Would you like to preview & pull a GitHub issue on {}? [y/N]: ", draft.repo),
        false,
    ) else {
        return;
    };
    if !want_preview {
        return;
    }
    println!("\nRepo:  {}", draft.repo);
    println!("Title: {}\n", draft.title);
    println!("{}\n", draft.body);
    let Ok(want_send) = confirm_yes("Confirm creating this GitHub issue now? [y/N]: ", false) else {
        return;
    };
    if !want_send {
        println!("Cancelled — no issue filed.");
        return;
    }
    if !draft.can_post {
        println!("Open this pre-filled link to file the issue:\n  {}", draft.github_url);
        return;
    }
    match submit_issue(
        project,
        &RsiSubmitRequest {
            repo: Some(draft.repo),
            title: draft.title,
            body: draft.body,
            labels: draft.labels,
            consent: true,
        },
        &LiveFetch,
    ) {
        Ok(resp) => println!("Created GitHub issue: {}", resp.url),
        Err(err) => eprintln!("Could not submit issue automatically: {}", err.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn parses_standalone_cli_subcommands() {
        match try_parse(&args("setup --global --provider claude --model claude-sonnet-4-6 --yes")).unwrap().unwrap() {
            Command::Setup(s) => {
                assert!(s.global && s.yes);
                assert_eq!(s.provider.as_deref(), Some("claude"));
                assert_eq!(s.model.as_deref(), Some("claude-sonnet-4-6"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("run Build a landing page --provider codex --mode agent --yes")).unwrap().unwrap() {
            Command::Run(r) => {
                assert_eq!(r.prompt.as_deref(), Some("Build a landing page"));
                assert_eq!(r.provider.as_deref(), Some("codex"));
                assert_eq!(r.mode, RunMode::Agent);
                assert!(r.yes);
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("status --run run-123 --json")).unwrap().unwrap() {
            Command::Status(s) => {
                assert_eq!(s.run.as_deref(), Some("run-123"));
                assert!(s.json);
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("doctor --json")).unwrap().unwrap() {
            Command::Doctor(d) => assert!(d.json),
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("approve run-abc --note ship_it")).unwrap().unwrap() {
            Command::Approve(a) => {
                assert_eq!(a.run_id.as_deref(), Some("run-abc"));
                assert_eq!(a.note.as_deref(), Some("ship_it"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("cancel run-abc")).unwrap().unwrap() {
            Command::Cancel(c) => assert_eq!(c.run_id.as_deref(), Some("run-abc")),
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("config set-rsi off --repo acme/tm")).unwrap().unwrap() {
            Command::Config(c) => match c.action {
                ConfigAction::SetRsi { ask_on_error, repo } => {
                    assert!(!ask_on_error);
                    assert_eq!(repo.as_deref(), Some("acme/tm"));
                }
                _ => panic!("expected SetRsi"),
            },
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("issue --dry-run --error boom")).unwrap().unwrap() {
            Command::Issue(i) => {
                assert!(i.dry_run);
                assert_eq!(i.error.as_deref(), Some("boom"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        assert!(try_parse(&args("serve .")).is_none());
        assert!(try_parse(&args("providers")).is_none());
    }

    #[test]
    fn config_and_cancel_work_on_project_records() {
        let dir = std::env::temp_dir().join(format!("tm-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        run_config(ConfigArgs {
            project: dir.clone(),
            global: false,
            json: false,
            action: ConfigAction::SetProvider {
                provider: "claude".into(),
                model: Some("claude-sonnet-4-6".into()),
            },
        })
        .unwrap();
        let saved = Settings::load(&dir).unwrap();
        assert_eq!(saved.roles.master, "claude");
        assert_eq!(saved.roles.worker, "claude");
        assert_eq!(saved.models.master.as_deref(), Some("claude-sonnet-4-6"));

        let records = Records::files(&dir);
        let plan = tm_core::Plan {
            pages: vec![tm_core::PagePlan {
                id: "home".into(),
                owned_glob: "src/**".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        records
            .save_events("run-1", &[Event::PlanReady(plan), Event::PlanApproved])
            .unwrap();
        run_cancel(CancelArgs { run_id: Some("run-1".into()), project: dir.clone() }).unwrap();
        let events = records.events("run-1").unwrap();
        assert_eq!(events.last(), Some(&Event::Cancelled));
        let st = records.status("run-1").unwrap().unwrap();
        assert_eq!(st["cancelled"], json!(true));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
