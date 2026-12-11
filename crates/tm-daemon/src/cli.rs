//! Standalone CLI for Taskmaster (`taskmaster` / `tm` and `tm-daemon` subcommands).
//!
//! Covers first-time provider setup, interactive or headless runs, preflight checks,
//! live watching, run inspection/resume/approve/reject/note/cancel/diff/undo/pr,
//! config management, log tailing, ASCII branding, and consent-gated True RSI issue reporting.

use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value, json};
use tm_core::{Event, Run, RunPhase, totals, valid_key};
use tm_harness::{HARNESSES, ProviderReport, harness, provider_report, provider_reports, require_model};

use crate::doctor::{CheckStatus, DoctorReport};
use crate::hosts::LiveFetch;
use crate::live::{Live, tool_target};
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

/// Official Taskmaster ASCII emblem (trimmed to content bounds so it fits terminal panes cleanly).
pub const ASCII_LOGO: &str = r#"                                      :+*#%@+
                                == .#@@@@@%:    :-:
                             -@@* +@@@@@%=.-+*@#+#%##-
                           :%@@%:*@@@#-. :+=:+@%:.*@@*##+-
                          :@@@@=-@#.   -#=+##   . :..=-.#-@=
                       =:.@@@@- :-+##*:    ..           -.-%:
                     .%@--%:=-#@@@@%=       :*@@@@@#+-   :-=-
                    .%@@+- .#@@@@%-   .  =@@@@@@@@@@@@@@=   .#@:
                    #@@@+ +@%*-   +#%#: =@@@%+-:   -*##@@@:   +*
                    @@@@:-::-=  . .     =@@-----:.    :@#+@+ .:--
                 +: %#+-:%@@@:*@@@@#.  -@%.  :*@@*   .#@@+ .-  +
                :@@.=- #@@@*.=.       -@@@@@@@@@@*::%@@@@@@: . .*.
                =@@@ .*=:     .*+=-   %@@@@@@@@@@@@@@%@*-..--. .#=
                :@%@: *@@@%-        =  .-@@@@@@@@@@+=:..    -   -.
                 =%.:%==.          *+@#@@@%@@@@@@@@@%%#+-..:@= .=
                  :.== %=          :+%%@@@@@@@@@@@+. .-==:  +@- .
                .%- ==             =-.-+=-##=:%@+= -@@@=  :+ +-
                 +@@:#=:   =::.=++.%%#%+@%*%%@%-=*@@@@@@@@*=-::
                  -==%%.   :*++@@* -*:.*=:+%#:#@%=%%*@@@%%*@#:*
                   -%=-       ..   *#+ :#=#.  ... =-*:=.   -*%@-
                   :%-  +:          =  +=     :.            .*.#.
                    .-:#*       +@#                            -:
                      #=+-     =@@@#.                         .=
                      +%       #@@@@@.                       :
                       .=:::   %@@@@@@..++=-:           ..
                          @:   @@@@@@@#+@@@@@@-       =-%#
                          .#-  @@@@@@@@@@@@@@=         .@@.
                               @@@@@@@@@@@@*.          =@@*
                              .@@@@@=+@@@@@*     +=    *@*--*%@@@@@%+
                              :@@@@@= +@@@%.   *@*      -%@@@@@@@%@@@@%-
                              -@@@@@-  *@@-  .#@%.  :+%@@@%*-          :.
                    -#%#-. =%*+@%*@@-   *+   +#-.=#@@@@%-.:=*#%@@@@@@@@%*-
                  *@@#.  +@%. @@#.@@-       .+%@@@@@@%@@@@@@@@@@@@@@@@@@@@@%.
             :*@@@@@%:  +#- :%@@= -+.  :=#@@@@@@@@@@@%*+*%@@@#=.         .-*@#.
           .%#=:.   :***#%-.#*-.  :+#@@@@@@@@@@@*-:..+%@@@#:    :*%@@@@@@%*: .-.
          =+++-.  +#-#@@%=@- -#@@@@@@@@@@@#-     .*@@@@@-     +@@@@@@@@@@@@@@*
      .*@@@@@@@@-*=%@@@@%+@.-%@%%##+=:       .-#@@@@@+.    .*@@@@@@@@@@%%%@@@@@-
    :%@%+-..    =#+@@@@+*#.              -*%@@@@@@*.     :#@@@@@@@*-.       :*@@+
   +#.    -+%@%-.@%=-+%%:  -@@@@%%@@@@@@@@@@@@@%-      :@@@@@@@+               -@-
     :*@@@@#-  :+:.::   ..   :+#@@@@@@@@@@@%*:      :*@@@@@#=                    -
   +@@@@*:   +%@-   : : :#-       .:::::.        -*@@@@@*-
 .@@@@-    *@@#.   ** :@.+@%.                -#@@@@@%=
.@@*.    =@@@#    -@%. %%-%@@*.     .=*%%@@@@@@%*-.
++.    :%@@@*     #@@- .@@*%@@@#:       .....
      -@@@@+     :@@@*  =@@@@@@@@@*
     .#@@@*      -@@@@:  =@@@@@@@@@@@+.
        -#.      =@@@@%    =%@@@@@@@@@@@%+:
                 :%@@@@@      .+@@@@@@@@@@@@@@+:
                    :+#%#.           .:--======--:."#;

pub fn use_color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// Render [`ASCII_LOGO`] with optional ANSI shading that preserves every character identically.
pub fn render_logo(colored: bool) -> String {
    if !colored {
        return ASCII_LOGO.to_string();
    }
    let mut out = String::with_capacity(ASCII_LOGO.len() * 2);
    for (idx, line) in ASCII_LOGO.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let mut active: Option<&'static str> = None;
        for ch in line.chars() {
            let code = match ch {
                '@' | '%' => Some("\x1b[1;38;5;214m"),
                '#' | '*' => Some("\x1b[38;5;39m"),
                '+' | '=' => Some("\x1b[36m"),
                ':' | '-' | '.' => Some("\x1b[2;37m"),
                _ => None,
            };
            if code != active {
                if active.is_some() {
                    out.push_str("\x1b[0m");
                }
                if let Some(c) = code {
                    out.push_str(c);
                }
                active = code;
            }
            out.push(ch);
        }
        if active.is_some() {
            out.push_str("\x1b[0m");
        }
    }
    out
}

/// Print the CLI help screen, optionally preceded by the Taskmaster ASCII emblem.
pub fn print_cli_help(with_logo: bool) {
    if with_logo {
        println!("{}\n", render_logo(use_color()));
    }
    println!("{CLI_USAGE}");
}

/// Render a human-friendly provider table for `taskmaster providers` on interactive terminals.
pub fn render_providers_table(reports: &[ProviderReport]) -> String {
    let mut out = String::from("PROVIDER    NAME            STATUS      AUTH / DETAIL                 MODELS  DEFAULT\n");
    for r in reports {
        let status = if r.installed { "installed" } else { "missing" };
        let detail = if !r.installed {
            format!("install: {}", r.install)
        } else if !r.login.is_empty() {
            r.login.clone()
        } else if let Some(err) = &r.error {
            err.clone()
        } else {
            "ready".into()
        };
        let detail_clipped: String = detail.chars().take(28).collect();
        let def = r
            .models
            .iter()
            .find(|m| m.default)
            .or_else(|| r.models.first())
            .map(|m| m.id.as_str())
            .unwrap_or("-");
        out.push_str(&format!(
            "{:<10}  {:<14}  {:<10}  {:<28}  {:>6}  {}\n",
            r.id,
            r.name,
            status,
            detail_clipped,
            r.models.len(),
            def
        ));
    }
    out.push_str("\nTip: pass `--json` for machine-readable output, or run `taskmaster setup` to configure.");
    out
}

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
                 [--offline] [--no-runtime-checks] [--no-effort-routing] [--json]
  taskmaster ls [<project>] [--active] [--limit <n>] [--json]
  taskmaster status [<run-id>] [<project>] [--run <id>] [--active] [--limit <n>] [--json]
  taskmaster watch [<run-id>] [<project>] [--interval <ms>] [--no-agents]
  taskmaster resume [<run-id>] [<project>] [--yes] [--provider <h>] [--model <m>]
  taskmaster approve [<run-id>] [<project>] [--note <text>]
  taskmaster reject [<run-id>] [<project>] [--prompt <text>] [--note <text>]
  taskmaster note [<run-id>] [<project>] [--to <target>] [--mode auto|code|agent] [--queue] <text>
  taskmaster cancel [<run-id>] [<project>]
  taskmaster diff [<run-id>] [<project>] [--stat] [--page <id>] [--json]
  taskmaster undo [<run-id>] [<project>] [--yes]
  taskmaster pr [<run-id>] [<project>] [--title <t>] [--ready] [--dry-run]
  taskmaster doctor [<project>] [--json]
  taskmaster config [<project>] [show | set-provider <h> [--model <m>] | set <role> <h> |
                                 set-model <role|all> <m> | set-approvals <never|risky|always> [--timeout <secs>] |
                                 set-code-mode <on|off> | set-checker <on|off> |
                                 set-rsi <on|off> [--repo <owner/repo>] | reset] [--global] [--json]
  taskmaster logs [--lines <n>]
  taskmaster issue [<project>] [--run <id>] [--review <id>] [--error <text>] [--title <t>] [--notes <text>] [--repo <owner/repo>] [--dry-run] [--yes]
  taskmaster logo [--plain]

Web UI / Daemon & Evaluation:
  taskmaster serve <project> [--bind <addr>] [--lan] [--tailscale] [--auto-resume] [--offline] [--web <dir>]
  taskmaster preview [<project>] [--run <id>] [--port <n>] [--open]
  taskmaster providers [--harness <h>] [--json]
  taskmaster report [<project>] [--run <id>] [--json] [--append <file>]
  taskmaster --version

Harnesses: claude, agy, grok, codex, opencode (worker also accepts auto)
Quickstart:
  1. taskmaster setup                  # detect installed CLIs and choose default provider
  2. taskmaster doctor                 # check git, providers, Node Code Mode, sandbox
  3. taskmaster run \"Add dark mode\"    # plan, review, approve interactively, and build";

#[derive(Debug, Clone)]
pub enum Command {
    Logo(LogoArgs),
    Setup(SetupArgs),
    Run(Box<RunArgs>),
    Doctor(DoctorArgs),
    Status(StatusArgs),
    Watch(WatchArgs),
    Resume(ResumeArgs),
    Approve(ApproveArgs),
    Reject(RejectArgs),
    Note(NoteArgs),
    Cancel(CancelArgs),
    Diff(DiffArgs),
    Undo(UndoArgs),
    Pr(PrArgs),
    Config(ConfigArgs),
    Logs(LogsArgs),
    Issue(IssueArgs),
}

#[derive(Debug, Clone)]
pub struct LogoArgs {
    pub plain: bool,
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
    pub json: bool,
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
    pub active: bool,
    pub limit: Option<usize>,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct WatchArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub interval_ms: u64,
    pub no_agents: bool,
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
pub struct RejectArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub prompt: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NoteArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub to: String,
    pub mode: Option<String>,
    pub queue: bool,
    pub text: Option<String>,
    pub positionals: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CancelArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
}

#[derive(Debug, Clone)]
pub struct DiffArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub stat: bool,
    pub page: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct UndoArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub yes: bool,
}

#[derive(Debug, Clone)]
pub struct PrArgs {
    pub run_id: Option<String>,
    pub project: PathBuf,
    pub title: Option<String>,
    pub ready: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub enum ConfigAction {
    Show,
    SetProvider { provider: String, model: Option<String> },
    SetRole { role: String, provider: String },
    SetModel { role: String, model: String },
    SetApprovals { mode: String, timeout_secs: Option<u64> },
    SetCodeMode { enabled: bool },
    SetChecker { enabled: bool },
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
        "logo" => Some(parse_logo(rest)),
        "setup" | "init" => Some(parse_setup(rest)),
        "run" | "start" => Some(parse_run(rest)),
        "doctor" => Some(parse_doctor(rest)),
        "ls" | "list" | "status" | "runs" => Some(parse_status(rest)),
        "watch" | "tail" => Some(parse_watch(rest)),
        "resume" => Some(parse_resume(rest)),
        "approve" => Some(parse_approve(rest)),
        "reject" => Some(parse_reject(rest)),
        "note" | "steer" => Some(parse_note(rest)),
        "cancel" => Some(parse_cancel(rest)),
        "diff" => Some(parse_diff(rest)),
        "undo" => Some(parse_undo(rest)),
        "pr" => Some(parse_pr(rest)),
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

fn parse_bool_flag(raw: &str, name: &str, usage: &str) -> anyhow::Result<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        _ => Err(usage_err(format!("{name} expects `on` or `off`\n{usage}"))),
    }
}

fn parse_logo(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster logo [--plain]";
    let mut plain = false;
    for arg in argv {
        if is_help_flag(arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--plain" | "--raw" | "--no-color" => plain = true,
            other => return Err(usage_err(format!("unknown option `{other}`\n{usage}"))),
        }
    }
    Ok(Command::Logo(LogoArgs { plain }))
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
            "--project" | "-C" => {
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
    let usage = "usage: taskmaster run [<prompt>] [--project <dir>] [--provider <h>] [--model <m>] [--mode auto|code|agent] [--yes] [--parallel <n>] [--timeout <secs>] [--run <id>] [--json]";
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
        json: false,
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
            "--json" => args.json = true,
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
            "--project" | "-C" => {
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
    let usage = "usage: taskmaster ls|status [<run-id>] [<project>] [--run <id>] [--active] [--limit <n>] [--json]";
    let mut args = StatusArgs {
        project: PathBuf::from("."),
        run: None,
        active: false,
        limit: None,
        json: false,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--run" => args.run = Some(next_val(&mut it, "--run", usage)?),
            "--active" => args.active = true,
            "--limit" | "-n" => {
                let raw = next_val(&mut it, "--limit", usage)?;
                let lim: usize = raw
                    .parse()
                    .map_err(|_| usage_err(format!("--limit `{raw}` must be a positive number")))?;
                if lim == 0 {
                    return Err(usage_err("--limit must be 1 or greater"));
                }
                args.limit = Some(lim);
            }
            "--json" => args.json = true,
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run, &mut args.project, usage)?;
    Ok(Command::Status(args))
}

fn parse_watch(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster watch [<run-id>] [<project>] [--interval <ms>] [--no-agents]";
    let mut args = WatchArgs {
        run_id: None,
        project: PathBuf::from("."),
        interval_ms: 400,
        no_agents: false,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--no-agents" => args.no_agents = true,
            "--interval" => {
                let raw = next_val(&mut it, "--interval", usage)?;
                let ms: u64 = raw
                    .parse()
                    .map_err(|_| usage_err(format!("--interval `{raw}` must be milliseconds")))?;
                args.interval_ms = ms.max(100);
            }
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Watch(args))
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
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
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
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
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

fn parse_reject(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster reject [<run-id>] [<project>] [--prompt <text>] [--note <text>]";
    let mut args = RejectArgs {
        run_id: None,
        project: PathBuf::from("."),
        prompt: None,
        note: None,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--prompt" => args.prompt = Some(next_val(&mut it, "--prompt", usage)?),
            "--note" => args.note = Some(next_val(&mut it, "--note", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Reject(args))
}

fn parse_note(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster note [<run-id>] [<project>] [--to <target>] [--mode auto|code|agent] [--queue] <text>";
    let mut args = NoteArgs {
        run_id: None,
        project: PathBuf::from("."),
        to: "master".into(),
        mode: None,
        queue: false,
        text: None,
        positionals: Vec::new(),
    };
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--to" => {
                let target = next_val(&mut it, "--to", usage)?;
                if !crate::api::desk::valid_recipient(&target) {
                    return Err(usage_err(format!(
                        "invalid recipient `{target}` (use master, workers, reviewer, verifier, or page:<id>)\n{usage}"
                    )));
                }
                args.to = target;
            }
            "--mode" => {
                let raw = next_val(&mut it, "--mode", usage)?;
                let mode = RunMode::parse(&raw)
                    .ok_or_else(|| usage_err(format!("unknown mode `{raw}` (use auto, code, or agent)")))?;
                args.mode = Some(mode.id().to_string());
            }
            "--queue" | "-q" => args.queue = true,
            "--text" => args.text = Some(next_val(&mut it, "--text", usage)?),
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            word => args.positionals.push(word.to_string()),
        }
    }
    if args.text.is_some() && !args.positionals.is_empty() {
        assign_run_and_project(&args.positionals, &mut args.run_id, &mut args.project, usage)?;
        args.positionals.clear();
    }
    Ok(Command::Note(args))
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
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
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

fn parse_diff(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster diff [<run-id>] [<project>] [--stat] [--page <id>] [--json]";
    let mut args = DiffArgs {
        run_id: None,
        project: PathBuf::from("."),
        stat: false,
        page: None,
        json: false,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--stat" => args.stat = true,
            "--page" => args.page = Some(next_val(&mut it, "--page", usage)?),
            "--json" => args.json = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Diff(args))
}

fn parse_undo(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster undo [<run-id>] [<project>] [--yes]";
    let mut args = UndoArgs {
        run_id: None,
        project: PathBuf::from("."),
        yes: false,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--yes" | "-y" => args.yes = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Undo(args))
}

fn parse_pr(argv: &[String]) -> anyhow::Result<Command> {
    let usage = "usage: taskmaster pr [<run-id>] [<project>] [--title <t>] [--ready] [--dry-run]";
    let mut args = PrArgs {
        run_id: None,
        project: PathBuf::from("."),
        title: None,
        ready: false,
        dry_run: false,
    };
    let mut positionals: Vec<String> = Vec::new();
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--project" | "-C" => args.project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--run" => args.run_id = Some(next_val(&mut it, "--run", usage)?),
            "--title" => args.title = Some(next_val(&mut it, "--title", usage)?),
            "--ready" => args.ready = true,
            "--dry-run" => args.dry_run = true,
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            pos => positionals.push(pos.to_string()),
        }
    }
    assign_run_and_project(&positionals, &mut args.run_id, &mut args.project, usage)?;
    Ok(Command::Pr(args))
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
    let usage = "usage: taskmaster config [<project>] [show | set-provider <h> [--model <m>] | set <role> <h> | set-model <role|all> <m> | set-approvals <never|risky|always> [--timeout <secs>] | set-code-mode <on|off> | set-checker <on|off> | set-rsi <on|off> [--repo <owner/repo>] | reset] [--global] [--json]";
    let mut project = PathBuf::from(".");
    let mut global = false;
    let mut json = false;
    let mut rest_words: Vec<String> = Vec::new();
    let mut model: Option<String> = None;
    let mut repo: Option<String> = None;
    let mut timeout_secs: Option<u64> = None;
    let mut it = argv.iter().cloned();
    while let Some(arg) = it.next() {
        if is_help_flag(&arg) {
            return Err(usage_err(usage));
        }
        match arg.as_str() {
            "--global" | "-g" => global = true,
            "--json" => json = true,
            "--project" | "-C" => project = PathBuf::from(next_val(&mut it, "--project", usage)?),
            "--model" | "-m" => model = Some(next_val(&mut it, "--model", usage)?),
            "--repo" => repo = Some(next_val(&mut it, "--repo", usage)?),
            "--timeout" => {
                let raw = next_val(&mut it, "--timeout", usage)?;
                timeout_secs = Some(
                    raw.parse()
                        .map_err(|_| usage_err(format!("--timeout `{raw}` must be seconds")))?,
                );
            }
            other if other.starts_with('-') => {
                return Err(usage_err(format!("unknown option `{other}`\n{usage}")));
            }
            word => rest_words.push(word.to_string()),
        }
    }
    let words: &[String] = match rest_words.first().map(String::as_str) {
        Some(first)
            if !matches!(
                first,
                "show"
                    | "set-provider"
                    | "set"
                    | "set-model"
                    | "set-approvals"
                    | "set-code-mode"
                    | "set-checker"
                    | "set-rsi"
                    | "reset"
            ) && Path::new(first).exists() =>
        {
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
        Some("set-model") => {
            let role = words
                .get(1)
                .cloned()
                .ok_or_else(|| usage_err(format!("set-model needs <role|all> <model>\n{usage}")))?;
            let model_id = words
                .get(2)
                .cloned()
                .ok_or_else(|| usage_err(format!("set-model needs <role|all> <model>\n{usage}")))?;
            ConfigAction::SetModel { role, model: model_id }
        }
        Some("set-approvals") => {
            let mode = words
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .ok_or_else(|| usage_err(format!("set-approvals needs never, risky, or always\n{usage}")))?;
            if !matches!(mode.as_str(), "never" | "risky" | "always") {
                return Err(usage_err(format!(
                    "set-approvals expects `never`, `risky`, or `always`\n{usage}"
                )));
            }
            ConfigAction::SetApprovals { mode, timeout_secs }
        }
        Some("set-code-mode") => {
            let flag = words
                .get(1)
                .ok_or_else(|| usage_err(format!("set-code-mode needs on or off\n{usage}")))?;
            ConfigAction::SetCodeMode {
                enabled: parse_bool_flag(flag, "set-code-mode", usage)?,
            }
        }
        Some("set-checker") => {
            let flag = words
                .get(1)
                .ok_or_else(|| usage_err(format!("set-checker needs on or off\n{usage}")))?;
            ConfigAction::SetChecker {
                enabled: parse_bool_flag(flag, "set-checker", usage)?,
            }
        }
        Some("set-rsi") => {
            let flag = words
                .get(1)
                .ok_or_else(|| usage_err(format!("set-rsi needs on or off\n{usage}")))?;
            ConfigAction::SetRsi {
                ask_on_error: parse_bool_flag(flag, "set-rsi", usage)?,
                repo,
            }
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
            "--project" | "-C" => {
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
        Command::Logo(args) => {
            let colored = !args.plain && use_color();
            println!("{}", render_logo(colored));
            println!(
                "taskmaster {} — autonomous multi-agent coding orchestrator",
                env!("CARGO_PKG_VERSION")
            );
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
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
        Command::Watch(args) => run_watch(args).await,
        Command::Resume(args) => run_resume(args).await,
        Command::Approve(args) => run_approve(args).await,
        Command::Reject(args) => run_reject(args).await,
        Command::Note(args) => {
            run_note(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Cancel(args) => {
            run_cancel(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Diff(args) => {
            run_diff(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Undo(args) => {
            run_undo(args)?;
            Ok(CliResult::Exit(ExitCode::SUCCESS))
        }
        Command::Pr(args) => {
            run_pr(args)?;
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
    if interactive_tty() {
        println!("{}\n", render_logo(use_color()));
    }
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

#[derive(Default)]
struct RunConfigOpts<'a> {
    parallel: usize,
    timeout_secs: Option<u64>,
    prices_file: Option<&'a Path>,
    offline: bool,
    no_effort_routing: bool,
}

fn build_run_config(
    project: &Path,
    settings: &Settings,
    run_id: String,
    opts: RunConfigOpts<'_>,
) -> anyhow::Result<Config> {
    let mut config = Config::new(project);
    config.skills = Some(crate::skills::default_root());
    config.run_id = run_id;
    config.parallel = opts.parallel;
    config.timeout = agent_limit(opts.timeout_secs.unwrap_or(settings.agents.timeout_secs));
    config.commons = crate::settings::home_dir().map(|h| h.join(".taskmaster/commons"));
    config.store = settings.store(project)?;
    config.checker = settings.checker.enabled;
    config.code_mode = settings.code_mode.enabled;
    config.code_script_secs = settings.code_mode.script_secs;
    config.code_sh_secs = settings.code_mode.sh_secs;
    config.worker_shell = settings.sandbox.shell;
    config.package_indexes = settings.sandbox.package_indexes;
    config.effort_routing = if opts.no_effort_routing {
        false
    } else {
        effective_effort_routing(settings.agents.effort_routing)
    };
    config.offline = opts.offline || offline_env_enabled();
    config.brownfield_scout = settings.scout.enabled;
    config.brownfield_scout_min_files = settings.scout.min_files;
    config.quota = settings.quota.clone();
    config.prices = load_price_table(settings, project, opts.prices_file)?;
    config.remote = settings.remote();
    Ok(config)
}

/// Snapshot of live progress printed by `taskmaster run` heartbeats.
#[derive(Debug, Clone, PartialEq)]
pub struct RunProgress {
    pub elapsed_secs: u64,
    pub unit: Option<String>,
    pub tool_calls: u64,
    pub last_tool: Option<String>,
    pub spent_usd: f64,
    pub spent_tokens: u64,
    pub estimate_usd: Option<f64>,
    pub estimate_tokens: Option<u64>,
}

const RUN_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(45);

fn format_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m{:02}s", secs / 3600, (secs % 3600) / 60, secs % 60)
    }
}

/// Format a plain one-line heartbeat for `taskmaster run` (never uses terminal redraws, so
/// piped/non-TTY logs stay clean).
pub fn format_heartbeat_line(p: &RunProgress) -> String {
    let who = p.unit.as_deref().unwrap_or("run");
    let elapsed = format_elapsed(p.elapsed_secs);
    let calls = if p.tool_calls == 1 {
        "1 tool call".to_string()
    } else {
        format!("{} tool calls", p.tool_calls)
    };
    let last = p
        .last_tool
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| format!(" | last: {s}"))
        .unwrap_or_default();
    let spend = match (p.estimate_usd, p.estimate_tokens) {
        (Some(est), _) if est > 0.0 => format!("${:.2} / est ${:.2}", p.spent_usd, est),
        (_, Some(est_tok)) if est_tok > 0 => {
            format!("{} / est {} tokens", p.spent_tokens, est_tok)
        }
        _ if p.spent_usd > 0.0 => format!("${:.2} ({} tokens)", p.spent_usd, p.spent_tokens),
        _ => format!("{} tokens", p.spent_tokens),
    };
    format!("taskmaster: [{who}] {elapsed} elapsed | {calls}{last} | spend {spend}")
}

/// Format a heartbeat snapshot as a JSON object for `taskmaster run --json`.
pub fn format_heartbeat_json(run_id: &str, p: &RunProgress) -> Value {
    json!({
        "kind": "heartbeat",
        "run_id": run_id,
        "elapsed_secs": p.elapsed_secs,
        "unit": p.unit,
        "tool_calls": p.tool_calls,
        "last_tool": p.last_tool,
        "spent_usd": p.spent_usd,
        "spent_tokens": p.spent_tokens,
        "estimate_usd": p.estimate_usd,
        "estimate_tokens": p.estimate_tokens,
    })
}

fn clip_label(s: &str, max_chars: usize) -> String {
    let clean: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in clean.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Inspect the run's live transcript, ledger, and plan to summarize active progress.
pub fn collect_run_progress(records: &Records, live: &Live, run_id: &str, started: Instant) -> RunProgress {
    let (_, entries) = live.read(run_id, 0);
    let mut open_calls: Vec<(String, u64, usize)> = Vec::new();
    let mut tool_calls = 0u64;
    let mut last_tool: Option<String> = None;

    for (idx, entry) in entries.iter().enumerate() {
        let kind = entry["kind"].as_str().unwrap_or("");
        let agent_id = entry["agent"]["id"].as_str().unwrap_or("");
        let call_num = entry["agent"]["call"].as_u64().unwrap_or(0);
        match kind {
            "start" if !agent_id.is_empty() => {
                open_calls.retain(|(id, c, _)| !(id == agent_id && *c == call_num));
                open_calls.push((agent_id.to_string(), call_num, idx));
            }
            "end" if !agent_id.is_empty() => {
                open_calls.retain(|(id, c, _)| !(id == agent_id && *c == call_num));
            }
            "tool_call" | "tool" => {
                tool_calls = tool_calls.saturating_add(1);
                let name = entry["name"]
                    .as_str()
                    .or_else(|| entry["data"]["name"].as_str())
                    .unwrap_or("tool");
                let target = entry["target"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| tool_target(&entry["input"]))
                    .or_else(|| entry["data"]["target"].as_str().map(str::to_string));
                let label = match target.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    Some(t) => format!("{name} {}", clip_label(t, 48)),
                    None => name.to_string(),
                };
                last_tool = Some(label);
            }
            _ => {}
        }
    }

    let unit = open_calls
        .iter()
        .rev()
        .find(|(id, _, _)| id.starts_with("page:") || id.starts_with("unit:"))
        .or_else(|| open_calls.last())
        .map(|(id, _, _)| {
            id.strip_prefix("page:")
                .or_else(|| id.strip_prefix("unit:"))
                .unwrap_or(id)
                .to_string()
        });
    if let Some((_, _, start_idx)) = open_calls.last() {
        let active_calls = entries[*start_idx..]
            .iter()
            .filter(|e| matches!(e["kind"].as_str(), Some("tool_call" | "tool")))
            .count() as u64;
        if active_calls > 0 {
            tool_calls = active_calls;
        }
    }

    let ledger = records.ledger(run_id).unwrap_or_default();
    let spent = totals(&ledger);
    let estimate = records
        .plan(run_id)
        .ok()
        .flatten()
        .or_else(|| {
            records
                .events(run_id)
                .ok()
                .and_then(|evs| Run::replay(4, evs).plan)
        })
        .map(|p| p.estimate);
    RunProgress {
        elapsed_secs: started.elapsed().as_secs(),
        unit,
        tool_calls,
        last_tool,
        spent_usd: spent.cost_usd,
        spent_tokens: spent.tokens,
        estimate_usd: estimate.as_ref().and_then(|e| e.priced.then_some(e.usd)),
        estimate_tokens: estimate.map(|e| e.tokens),
    }
}

async fn drive_with_heartbeat(
    mut config: Config,
    harnesses: Harnesses,
    records: &Records,
    live: &Arc<Live>,
    json: bool,
) -> anyhow::Result<Outcome> {
    config.live = Some(live.clone());
    config.quiet = json;
    let run_id = config.run_id.clone();
    let records = records.clone();
    let live_bg = live.clone();
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let started = Instant::now();
    let beat_handle = tokio::spawn(async move {
        let mut tick = tokio::time::interval(RUN_HEARTBEAT_INTERVAL);
        tick.tick().await;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let progress = collect_run_progress(&records, &live_bg, &run_id, started);
                    if progress.unit.is_some() || progress.tool_calls > 0 {
                        if json {
                            println!("{}", serde_json::to_string(&format_heartbeat_json(&run_id, &progress)).unwrap_or_default());
                        } else {
                            println!("{}", format_heartbeat_line(&progress));
                        }
                    }
                }
                _ = stop_rx.changed() => break,
            }
        }
    });
    let res = drive(config, harnesses).await;
    let _ = stop_tx.send(true);
    let _ = beat_handle.await;
    res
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
    } else if plan.is_none() && interactive_tty() {
        let entered = prompt_line("What should Taskmaster build? ")?;
        if entered.trim().is_empty() {
            bail!("the prompt is empty");
        }
        Some(entered)
    } else if plan.is_none() {
        return Err(usage_err(
            "pass a prompt or --plan <file>\nusage: taskmaster run [<prompt>] [--project <dir>]",
        ));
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
        estimate_budget_multiplier: Some(settings.agents.estimate_budget_multiplier),
        continue_over_budget: false,
        template: args.template.clone(),
        mode: args.mode,
        permission_mode: None,
        goal: None,
        hold: false,
        race: None,
        computer_use: None,
        workspace: None,
        base_ref: None,
    };
    records.save_request(&run_id, &request)?;

    let mut config = build_run_config(
        &project,
        &settings,
        run_id.clone(),
        RunConfigOpts {
            parallel: args.parallel,
            timeout_secs: args.timeout,
            prices_file: args.prices.as_deref(),
            offline: args.offline,
            no_effort_routing: args.no_effort_routing,
        },
    )?;
    config.plan = plan;
    config.prompt = prompt;
    config.mode = args.mode;
    config.yes = args.yes;
    config.max_cost_usd = request.max_cost_usd;
    config.estimate_budget_multiplier = settings.agents.estimate_budget_multiplier;
    config.runtime_checks = !args.no_runtime_checks;
    config.dictionary = args.dictionary;
    if let Some(commons) = args.commons {
        config.commons = Some(commons);
    }
    config.template = args.template;
    config.models = models;

    let live = Arc::new(live_for(&settings, &project)?);
    if !args.json {
        println!("taskmaster: starting run `{run_id}` in {}", project.display());
    }
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let mut outcome = drive_with_heartbeat(config.clone(), harnesses.clone(), &records, &live, args.json).await?;

    if let Outcome::NeedsApproval { summary } = &outcome {
        if args.json {
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "kind": "needs_approval",
                    "run_id": run_id,
                    "summary": summary,
                }))?
            );
            return Ok(CliResult::RunOutcome { outcome, project, run_id });
        }
        println!("\nPlan ready for `{run_id}`:\n{summary}\n");
        if interactive_tty() {
            if confirm_yes("Approve and build this plan? [Y/n]: ", true)? {
                config.yes = true;
                outcome = drive_with_heartbeat(config, harnesses, &records, &live, false).await?;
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

    if args.json {
        let mut payload = summarize_run(&records, &run_id)?.unwrap_or_else(|| json!({ "id": run_id }));
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("kind".into(), json!("outcome"));
            obj.insert("ok".into(), json!(matches!(outcome, Outcome::Finished { ok: true })));
            obj.insert(
                "attempts_dir".into(),
                json!(crate::run_directory(&project, &run_id).join("attempts").display().to_string()),
            );
        }
        println!("{}", serde_json::to_string(&payload)?);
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
            let phase = info["phase"].as_str().unwrap_or("unknown");
            println!("Run:    {}", info["id"].as_str().unwrap_or(&run_id));
            println!("Phase:  {phase}");
            if let Some(prompt) = info["prompt"].as_str() {
                println!("Prompt: {}", prompt.lines().next().unwrap_or(""));
            }
            if let Some(branch) = info["branch"].as_str() {
                println!("Branch: {branch}");
            }
            if info["merged"].as_bool() == Some(true) {
                let state = if info["undone"].is_string() {
                    format!("undone ({})", info["undone"].as_str().unwrap_or(""))
                } else {
                    "merged".into()
                };
                println!("Merge:  {state}");
            }
            println!(
                "Usage:  {} tokens, ${:.4}",
                info["tokens"].as_u64().unwrap_or(0),
                info["cost_usd"].as_f64().unwrap_or(0.0)
            );
            if let Some(err) = info["error"].as_str() {
                println!("Error:  {err}");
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
            match phase {
                "awaiting_approval" | "AwaitingApproval" => println!(
                    "\nNext: `taskmaster approve {run_id}` or `taskmaster reject {run_id} --prompt \"...\"`"
                ),
                "done" | "Done" => println!(
                    "\nNext: `taskmaster diff {run_id}` | `taskmaster pr {run_id}` | `taskmaster undo {run_id}`"
                ),
                _ if info["cancelled"].as_bool() == Some(true)
                    || phase.eq_ignore_ascii_case("failed") =>
                {
                    println!("\nNext: `taskmaster resume {run_id}` or `taskmaster issue --run {run_id}`");
                }
                _ => println!("\nNext: `taskmaster watch {run_id}` | `taskmaster note {run_id} \"...\"`"),
            }
        }
        return Ok(());
    }

    let ids = records.run_ids()?;
    let mut rows = Vec::new();
    for id in ids {
        if let Some(row) = summarize_run(&records, &id)? {
            if args.active {
                let phase = row["phase"].as_str().unwrap_or("");
                if matches!(phase, "done" | "Done" | "failed" | "Failed") {
                    continue;
                }
            }
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
    if let Some(limit) = args.limit {
        rows.truncate(limit);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&json!({ "runs": rows }))?);
        return Ok(());
    }
    if rows.is_empty() {
        if args.active {
            println!("No active runs in {}.", project.display());
        } else {
            println!("No runs recorded in {}.", project.display());
            println!("Start one with: taskmaster run \"Describe what to build\"");
        }
        return Ok(());
    }
    println!(
        "{:<18} {:<18} {:<7} {:>9}  {:<22}  SUMMARY",
        "RUN", "PHASE", "UNITS", "COST", "BRANCH"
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
        let branch: String = r["branch"].as_str().unwrap_or("-").chars().take(22).collect();
        let note = r["error"]
            .as_str()
            .or_else(|| r["prompt"].as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("");
        let note_clipped: String = note.chars().take(48).collect();
        println!("{id:<18} {phase:<18} {units:<7} {cost:>9}  {branch:<22}  {note_clipped}");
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
        "merged": status.as_ref().and_then(|s| s["merged"].as_bool()).unwrap_or(false),
        "undone": status.as_ref().and_then(|s| s["undone"]["commit"].as_str()).map(str::to_string),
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

fn live_for(settings: &Settings, project: &Path) -> anyhow::Result<Live> {
    let store: std::sync::Arc<dyn crate::Store> = settings
        .store(project)?
        .unwrap_or_else(|| std::sync::Arc::new(FileStore::in_project(project)));
    Ok(Live::new(store))
}

fn pick_latest_or_active_run(records: &Records, explicit: Option<&str>) -> anyhow::Result<String> {
    if let Some(id) = explicit {
        return Ok(id.to_string());
    }
    if let Ok(active) = pick_run_id(records, None, |_, phase| {
        !matches!(phase, RunPhase::Done | RunPhase::Failed)
    }) {
        return Ok(active);
    }
    pick_run_id(records, None, |_, _| true)
}

async fn run_watch(args: WatchArgs) -> anyhow::Result<CliResult> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_latest_or_active_run(&records, args.run_id.as_deref())?;

    let live = live_for(&settings, &project)?;
    let initial_events = records.events(&run_id)?;
    let initial_status = records.status(&run_id)?;
    let req = records.request(&run_id)?;
    if initial_events.is_empty() && initial_status.is_none() && req.is_none() {
        bail!("there is no run `{run_id}` in {}", project.display());
    }

    println!("Watching `{run_id}` in {} (Ctrl-C to detach)", project.display());
    if let Some(prompt) = req.as_ref().and_then(|r| r.prompt.as_deref()) {
        println!("Prompt: {}", prompt.lines().next().unwrap_or(""));
    }

    let mut seen_events = 0usize;
    let mut seen_entries = 0usize;
    let mut last_phase: Option<String> = None;

    loop {
        let events = records.events(&run_id)?;
        let status = records.status(&run_id)?;
        let meta = records.meta(&run_id)?;
        let parallel = meta.as_ref().map(|m| m.parallel).unwrap_or(4);
        let focused = meta.as_ref().is_some_and(|m| m.focused);
        let run = Run::replay_with(parallel, focused, events.clone());
        let phase_str = status
            .as_ref()
            .and_then(|s| s["phase"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| phase_label(run.phase).to_string());

        if last_phase.as_deref() != Some(phase_str.as_str()) {
            println!("[phase] {phase_str}");
            last_phase = Some(phase_str.clone());
        }

        if events.len() < seen_events {
            seen_events = 0;
        }
        for ev in &events[seen_events..] {
            if let Some(line) = format_watch_event(ev) {
                println!("{line}");
            }
        }
        seen_events = events.len();

        if !args.no_agents {
            let (total, entries) = live.read(&run_id, seen_entries);
            for entry in &entries {
                if let Some(line) = format_watch_entry(entry) {
                    println!("{line}");
                }
            }
            seen_entries = total;
        }

        match run.phase {
            RunPhase::Done => {
                println!("taskmaster: run `{run_id}` finished cleanly.");
                return Ok(CliResult::Exit(ExitCode::SUCCESS));
            }
            RunPhase::Failed => {
                let err = status
                    .as_ref()
                    .and_then(|s| s["error"].as_str())
                    .unwrap_or("run failed");
                eprintln!("taskmaster: run `{run_id}` failed: {err}");
                return Ok(CliResult::Exit(ExitCode::from(1)));
            }
            RunPhase::AwaitingApproval => {
                if interactive_tty() {
                    if let Some(plan) = &run.plan {
                        println!("\nPlan for `{run_id}` ({} unit(s)):", plan.pages.len());
                        for p in &plan.pages {
                            println!("  - {:18} {} ({})", p.id, p.route, p.owned_glob);
                        }
                    }
                    if confirm_yes("\nApprove and build this plan now? [Y/n]: ", true)? {
                        return run_approve(ApproveArgs {
                            run_id: Some(run_id),
                            project,
                            note: None,
                        })
                        .await;
                    }
                }
                println!("Plan awaiting approval: run `taskmaster approve {run_id}` or `taskmaster reject {run_id}`.");
                return Ok(CliResult::Exit(ExitCode::from(2)));
            }
            _ => {}
        }

        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(args.interval_ms)) => {}
            _ = tokio::signal::ctrl_c() => {
                println!("\nDetached from `{run_id}`.");
                return Ok(CliResult::Exit(ExitCode::SUCCESS));
            }
        }
    }
}

fn format_watch_event(ev: &Event) -> Option<String> {
    match ev {
        Event::PlanReady(plan) => Some(format!("[plan]   ready ({} unit(s))", plan.pages.len())),
        Event::PlanApproved => Some("[plan]   approved".into()),
        Event::PlanRejected => Some("[plan]   rejected".into()),
        Event::WorkerFinished { page, outcome } => {
            Some(format!("[worker] {page}: {}", serde_json::to_string(outcome).unwrap_or_default()))
        }
        Event::FlagResolved { page, key, .. } => Some(format!("[flag]   {page}: resolved `{key}`")),
        Event::ReviewFinished { findings } => Some(format!("[review] finished ({} finding(s))", findings.len())),
        Event::FindingsVerified { confirmed } => Some(format!("[verify] {} finding(s) confirmed", confirmed.len())),
        Event::VerifyFinished { ok, .. } => Some(format!("[verify] {}", if *ok { "passed" } else { "failed" })),
        Event::PageFresh { page } => Some(format!("[cache]  {page}: fresh")),
        Event::PhaseAdded { plan } => Some(format!("[phase]  added ({} unit(s))", plan.pages.len())),
        Event::FollowUp => Some("[turn]   follow-up".into()),
        Event::AgentTurn { plan } => Some(format!("[turn]   agent turn ({} unit(s))", plan.pages.len())),
        Event::Resumed => Some("[run]    resumed".into()),
        Event::EscalateToPlanner => Some("[plan]   escalated to planner".into()),
        Event::Cancelled => Some("[run]    cancelled".into()),
    }
}

fn format_watch_entry(entry: &Value) -> Option<String> {
    let agent = entry["agent"]["id"].as_str().unwrap_or("agent");
    match entry["kind"].as_str().unwrap_or("") {
        "start" => Some(format!("  [{agent}] started")),
        "tool" => {
            let name = entry["data"]["name"].as_str().unwrap_or("tool");
            Some(format!("  [{agent}] tool: {name}"))
        }
        "say" | "note" | "text" => {
            let text = entry["data"]["text"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                None
            } else {
                let first: String = text.lines().next().unwrap_or("").chars().take(120).collect();
                Some(format!("  [{agent}] {first}"))
            }
        }
        "end" => {
            let ok = entry["data"]["ok"].as_bool().unwrap_or(true);
            if ok {
                Some(format!("  [{agent}] finished"))
            } else {
                let err = entry["data"]["error"].as_str().unwrap_or("stopped");
                Some(format!("  [{agent}] failed: {err}"))
            }
        }
        _ => None,
    }
}

async fn run_resume(args: ResumeArgs) -> anyhow::Result<CliResult> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_run_id(&records, args.run_id.as_deref(), |_, phase| phase != RunPhase::Done)?;

    let saved_req = records.request(&run_id)?.unwrap_or_default();
    let saved_state = records.run_state(&run_id).ok().flatten();
    let events = records.events(&run_id)?;
    let status = records.status(&run_id)?;
    if events.is_empty() && status.is_none() && saved_state.is_none() && saved_req.prompt.is_none() && saved_req.plan.is_none() {
        bail!("there is no run `{run_id}` in {}", project.display());
    }
    let was_paused_or_cancelled = events.last() == Some(&Event::Cancelled)
        || status.as_ref().and_then(|s| s["cancelled"].as_bool()).unwrap_or(false)
        || status
            .as_ref()
            .and_then(|s| s["state"].as_str())
            .is_some_and(|st| matches!(st, "paused_quota" | "needs_auth" | "paused_budget"))
        || saved_state
            .as_ref()
            .is_some_and(|st| matches!(st.status.as_str(), "paused_quota" | "needs_auth" | "paused_budget"));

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

    let parallel = saved_req.parallel.unwrap_or(4);
    let mut config = build_run_config(
        &project,
        &settings,
        run_id.clone(),
        RunConfigOpts {
            parallel,
            timeout_secs: saved_req.timeout_secs,
            ..Default::default()
        },
    )?;
    config.prompt = saved_req.prompt;
    config.plan = saved_req.plan;
    config.models = models;
    config.mode = saved_req.mode;
    config.template = saved_req.template;
    config.yes = args.yes || !matches!(Run::replay(config.parallel, events).phase, RunPhase::AwaitingApproval | RunPhase::Planning);
    config.resume_cancelled = was_paused_or_cancelled;

    let live = Arc::new(live_for(&settings, &project)?);
    println!("taskmaster: resuming run `{run_id}`");
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let outcome = drive_with_heartbeat(config, harnesses, &records, &live, false).await?;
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
        live_for(&settings, &project)?.add_note(&run_id, "master", note)?;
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

    let mut config = build_run_config(
        &project,
        &settings,
        run_id.clone(),
        RunConfigOpts {
            parallel: saved_req.parallel.unwrap_or(4),
            timeout_secs: saved_req.timeout_secs,
            ..Default::default()
        },
    )?;
    config.prompt = saved_req.prompt;
    config.plan = saved_req.plan;
    config.models = models;
    config.mode = saved_req.mode;
    config.template = saved_req.template;
    config.yes = true;

    let live = Arc::new(live_for(&settings, &project)?);
    println!("taskmaster: approved `{run_id}`, building now…");
    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let outcome = drive_with_heartbeat(config, harnesses, &records, &live, false).await?;
    Ok(CliResult::RunOutcome { outcome, project, run_id })
}

async fn run_reject(args: RejectArgs) -> anyhow::Result<CliResult> {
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
        live_for(&settings, &project)?.add_note(&run_id, "master", note)?;
    }

    let next_prompt = if let Some(p) = args.prompt.clone().filter(|t| !t.trim().is_empty()) {
        Some(p)
    } else if interactive_tty() {
        let entered = prompt_line("Revised prompt (Enter to reject and stop here): ")?;
        (!entered.trim().is_empty()).then_some(entered)
    } else {
        None
    };

    let mut saved_req = records.request(&run_id)?.unwrap_or_default();
    saved_req.plan = None;
    saved_req.prompt = next_prompt.clone();
    records.save_request(&run_id, &saved_req)?;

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

    let mut config = build_run_config(
        &project,
        &settings,
        run_id.clone(),
        RunConfigOpts {
            parallel: saved_req.parallel.unwrap_or(4),
            timeout_secs: saved_req.timeout_secs,
            ..Default::default()
        },
    )?;
    config.prompt = next_prompt;
    config.plan = None;
    config.models = models;
    config.mode = saved_req.mode;
    config.template = saved_req.template;
    config.yes = false;
    config.reject = true;

    let harnesses = Harnesses::from_roles(&roles, &harness)?;
    let outcome = drive(config, harnesses).await?;
    if matches!(outcome, Outcome::Rejected) {
        println!("taskmaster: rejected plan for `{run_id}`");
    } else if let Outcome::NeedsApproval { ref summary } = outcome {
        println!("\nRevised plan ready for `{run_id}`:\n{summary}\n");
        println!("Approve with: `taskmaster approve {run_id}`");
    }
    Ok(CliResult::RunOutcome { outcome, project, run_id })
}

fn run_note(args: NoteArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;

    let mut explicit_run = args.run_id.clone();
    let text = if let Some(t) = args.text {
        t
    } else if args.positionals.is_empty() {
        if interactive_tty() {
            prompt_line("Note text: ")?
        } else {
            return Err(usage_err(
                "pass note text\nusage: taskmaster note [<run-id>] [<project>] [--to <target>] <text>",
            ));
        }
    } else if explicit_run.is_none() && args.positionals.len() >= 2 {
        let candidate = &args.positionals[0];
        let known = !records.events(candidate)?.is_empty()
            || records.status(candidate)?.is_some()
            || records.request(candidate)?.is_some();
        if known {
            explicit_run = Some(candidate.clone());
            args.positionals[1..].join(" ")
        } else {
            args.positionals.join(" ")
        }
    } else {
        args.positionals.join(" ")
    };

    if text.trim().is_empty() {
        bail!("note text cannot be empty");
    }
    let run_id = pick_latest_or_active_run(&records, explicit_run.as_deref())?;
    let note = live_for(&settings, &project)?.add_note_full(
        &run_id,
        &args.to,
        text.trim(),
        args.mode.as_deref(),
        args.queue,
    )?;
    println!(
        "Added {} note #{} to `{run_id}` (to: {})",
        if note.queued { "queued" } else { "steering" },
        note.id,
        note.to
    );
    Ok(())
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

fn run_diff(args: DiffArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_latest_or_active_run(&records, args.run_id.as_deref())?;
    let meta = records
        .meta(&run_id)?
        .with_context(|| format!("run `{run_id}` has not started building"))?;
    let (Some(base), Some(branch)) = (meta.base.clone(), meta.branch.clone()) else {
        bail!("run `{run_id}` built in the project's own working tree, so it has no separate branch");
    };
    let live = live_for(&settings, &project)?;
    let head = crate::api::desk::resolve_head(&project, &live, &run_id, &branch)
        .with_context(|| format!("branch `{branch}` is gone and its tip commit was not kept"))?;

    let mut git_args: Vec<String> = vec!["diff".into()];
    if args.stat {
        git_args.push("--stat".into());
    }
    git_args.extend(["--no-color".into(), base.clone(), head.clone()]);
    if let Some(page) = &args.page {
        if !valid_key(page) {
            bail!("invalid unit id `{page}`");
        }
        let mut files: Vec<String> = records
            .changes(&run_id)?
            .into_iter()
            .filter(|c| c.page.as_deref() == Some(page.as_str()))
            .flat_map(|c| c.files)
            .collect();
        files.sort();
        files.dedup();
        if files.is_empty() {
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "id": run_id,
                        "base": base,
                        "branch": branch,
                        "head": head,
                        "page": page,
                        "stat": args.stat,
                        "diff": ""
                    }))?
                );
            } else {
                println!("No recorded file changes for unit `{page}` in `{run_id}`.");
            }
            return Ok(());
        }
        git_args.push("--".into());
        git_args.extend(files);
    }

    let refs: Vec<&str> = git_args.iter().map(String::as_str).collect();
    let raw = crate::git::git(&project, &refs)?;
    let text = crate::git::unroot_worktrees(&project, &raw);
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": run_id,
                "base": base,
                "branch": branch,
                "head": head,
                "page": args.page,
                "stat": args.stat,
                "diff": text
            }))?
        );
    } else if text.trim().is_empty() {
        println!("(no diff between `{base}` and `{head}`)");
    } else {
        print!("{text}");
        if !text.ends_with('\n') {
            println!();
        }
    }
    Ok(())
}

fn run_undo(args: UndoArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = if let Some(id) = args.run_id {
        id
    } else {
        let mut ids = records.run_ids()?;
        ids.reverse();
        ids.into_iter()
            .find(|id| {
                records
                    .status(id)
                    .ok()
                    .flatten()
                    .is_some_and(|st| st["merged"].as_bool() == Some(true) && st["undone"].is_null())
            })
            .context("no merged run available to undo; pass `<run-id>` explicitly")?
    };

    if !args.yes
        && interactive_tty()
        && !confirm_yes(
            &format!("Revert merged changes from `{run_id}` into a new commit? [y/N]: "),
            false,
        )?
    {
        println!("Cancelled.");
        return Ok(());
    }

    match crate::undo::undo_run(&project, &records, &run_id)? {
        crate::undo::Undo::Done { commit, files } => {
            println!("Undid `{run_id}` in commit {commit} ({files} file(s) restored).");
            Ok(())
        }
        crate::undo::Undo::Refused(why) => bail!("{why}"),
    }
}

fn run_pr(args: PrArgs) -> anyhow::Result<()> {
    let project = canonical_project(&args.project)?;
    let settings = Settings::load(&project)?;
    let records = settings.records(&project)?;
    let run_id = pick_run_id(&records, args.run_id.as_deref(), |_, phase| phase == RunPhase::Done)?;

    let events = records.events(&run_id)?;
    let run = Run::replay(4, events);
    if run.phase != RunPhase::Done {
        bail!(
            "pull requests are opened once a run is done (current phase: {})",
            phase_label(run.phase)
        );
    }
    let plan = run
        .plan
        .clone()
        .with_context(|| format!("run `{run_id}` has no recorded plan"))?;
    let meta = records.meta(&run_id)?;
    let branch = meta
        .and_then(|m| m.branch)
        .with_context(|| format!("run `{run_id}` built in the main tree and has no branch"))?;
    let prompt = records.request(&run_id)?.and_then(|r| r.prompt);
    let (default_title, body) = crate::api::desk::pr_text(&run_id, prompt.as_deref(), &plan);
    let title = args.title.unwrap_or(default_title);
    let live = live_for(&settings, &project)?;
    let head = crate::api::desk::resolve_head(&project, &live, &run_id, &branch)
        .with_context(|| format!("branch `{branch}` is gone and its last commit was not kept"))?;

    if args.dry_run {
        println!("=== Pull Request Preview ===");
        println!("Run:    {run_id}");
        println!("Branch: {branch} (commit {head})");
        println!("Mode:   {}", if args.ready { "ready" } else { "draft" });
        println!("Title:  {title}\n");
        println!("{body}");
        return Ok(());
    }

    if crate::api::desk::gh_account(&project)["account"].is_null() {
        bail!("gh is not signed in on this machine (`gh auth login`), or run `taskmaster pr {run_id} --dry-run`");
    }
    let refspec = if head == branch {
        branch.clone()
    } else {
        format!("{head}:refs/heads/{branch}")
    };
    crate::git::git(&project, &["push", "-u", "origin", &refspec])?;

    let mut gh_args = vec!["pr", "create"];
    if !args.ready {
        gh_args.push("--draft");
    }
    gh_args.extend(["--head", &branch, "--title", &title, "--body", &body]);
    let out = crate::api::desk::gh(&project, &gh_args).map_err(|e| anyhow::anyhow!("{e}"))?;
    let url = out
        .lines()
        .map(str::trim)
        .rfind(|line| line.starts_with("http"))
        .unwrap_or(out.trim())
        .to_string();

    let mut flags = records.flags(&run_id)?.unwrap_or_default();
    flags.pr_url = Some(url.clone());
    records.save_flags(&run_id, &flags)?;
    println!("Opened pull request: {url}");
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
        target_file
            .parent()
            .and_then(|p| p.parent())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    } else {
        canonical_project(&args.project)?
    };

    match args.action {
        ConfigAction::Show => {
            let s = Settings::load(&project_for_load)?;
            let roles = Settings::saved_roles(&project_for_load);
            let rsi_repo = crate::rsi::target_repo(&s, None)
                .unwrap_or_else(|_| crate::rsi::DEFAULT_REPO.into());
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "file": target_file.display().to_string(),
                        "roles": roles,
                        "models": s.models,
                        "approvals": {
                            "mode": s.approvals.mode,
                            "timeout_secs": s.approvals.timeout_secs,
                        },
                        "code_mode": { "enabled": s.code_mode.enabled },
                        "checker": { "enabled": s.checker.enabled },
                        "rsi": {
                            "ask_on_error": s.rsi.ask_on_error,
                            "repo": rsi_repo,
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
                println!(
                    "Approvals:   mode={}, timeout={}s",
                    s.approvals.mode, s.approvals.timeout_secs
                );
                println!(
                    "Code Mode:   {}",
                    if s.code_mode.enabled { "on" } else { "off" }
                );
                println!(
                    "Checker:     {}",
                    if s.checker.enabled { "on" } else { "off" }
                );
                println!(
                    "True RSI:    ask_on_error={}, repo={rsi_repo}",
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
        ConfigAction::SetModel { role, model } => {
            let value = if model == "default" || model.trim().is_empty() {
                Value::Null
            } else {
                Value::String(model.clone())
            };
            let mut map = serde_json::Map::new();
            if role == "all" {
                for name in Roles::NAMES {
                    map.insert(name.into(), value.clone());
                }
            } else if Roles::NAMES.contains(&role.as_str()) {
                map.insert(role.clone(), value);
            } else {
                return Err(usage_err(format!(
                    "unknown role `{role}`: use `all` or one of {}",
                    Roles::NAMES.join(", ")
                )));
            }
            write_setting_at(&target_file, "models", Value::Object(map), true)?;
            println!("Updated {} -> {role} model={model}", target_file.display());
        }
        ConfigAction::SetApprovals { mode, timeout_secs } => {
            let mut map = serde_json::Map::new();
            map.insert("mode".into(), json!(mode));
            if let Some(secs) = timeout_secs {
                map.insert("timeout_secs".into(), json!(secs));
            }
            write_setting_at(&target_file, "approvals", Value::Object(map), true)?;
            println!(
                "Updated {} -> approvals.mode={mode}",
                target_file.display()
            );
        }
        ConfigAction::SetCodeMode { enabled } => {
            write_setting_at(&target_file, "code_mode", json!({ "enabled": enabled }), true)?;
            println!(
                "Updated {} -> code_mode.enabled={}",
                target_file.display(),
                if enabled { "on" } else { "off" }
            );
        }
        ConfigAction::SetChecker { enabled } => {
            write_setting_at(&target_file, "checker", json!({ "enabled": enabled }), true)?;
            println!(
                "Updated {} -> checker.enabled={}",
                target_file.display(),
                if enabled { "on" } else { "off" }
            );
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
            session: None,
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

        match try_parse(&args("run Build a landing page --provider codex --mode agent --yes --json")).unwrap().unwrap() {
            Command::Run(r) => {
                assert_eq!(r.prompt.as_deref(), Some("Build a landing page"));
                assert_eq!(r.provider.as_deref(), Some("codex"));
                assert_eq!(r.mode, RunMode::Agent);
                assert!(r.yes && r.json);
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

        match try_parse(&args("logo --plain")).unwrap().unwrap() {
            Command::Logo(l) => assert!(l.plain),
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("ls --active --limit 5 --json")).unwrap().unwrap() {
            Command::Status(s) => assert!(s.active && s.json && s.limit == Some(5)),
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("watch run-9 --interval 250 --no-agents")).unwrap().unwrap() {
            Command::Watch(w) => {
                assert_eq!(w.run_id.as_deref(), Some("run-9"));
                assert_eq!(w.interval_ms, 250);
                assert!(w.no_agents);
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("reject run-9 --prompt TryAgain --note concise")).unwrap().unwrap() {
            Command::Reject(r) => {
                assert_eq!(r.run_id.as_deref(), Some("run-9"));
                assert_eq!(r.prompt.as_deref(), Some("TryAgain"));
                assert_eq!(r.note.as_deref(), Some("concise"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("note --run run-9 --to workers --mode code --queue fix spacing")).unwrap().unwrap() {
            Command::Note(n) => {
                assert_eq!(n.run_id.as_deref(), Some("run-9"));
                assert_eq!(n.to, "workers");
                assert_eq!(n.mode.as_deref(), Some("code"));
                assert!(n.queue);
                assert_eq!(n.positionals, vec!["fix", "spacing"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(try_parse(&args("note --to invalid-target hi")).unwrap().is_err());

        match try_parse(&args("diff run-9 --stat --page home --json")).unwrap().unwrap() {
            Command::Diff(d) => {
                assert_eq!(d.run_id.as_deref(), Some("run-9"));
                assert!(d.stat && d.json);
                assert_eq!(d.page.as_deref(), Some("home"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("undo run-9 --yes")).unwrap().unwrap() {
            Command::Undo(u) => {
                assert_eq!(u.run_id.as_deref(), Some("run-9"));
                assert!(u.yes);
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("pr run-9 --ready --dry-run --title ShipIt")).unwrap().unwrap() {
            Command::Pr(p) => {
                assert_eq!(p.run_id.as_deref(), Some("run-9"));
                assert!(p.ready && p.dry_run);
                assert_eq!(p.title.as_deref(), Some("ShipIt"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("config set-model worker gpt-5")).unwrap().unwrap() {
            Command::Config(c) => match c.action {
                ConfigAction::SetModel { role, model } => {
                    assert_eq!(role, "worker");
                    assert_eq!(model, "gpt-5");
                }
                _ => panic!("expected SetModel"),
            },
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("config set-approvals risky --timeout 120")).unwrap().unwrap() {
            Command::Config(c) => match c.action {
                ConfigAction::SetApprovals { mode, timeout_secs } => {
                    assert_eq!(mode, "risky");
                    assert_eq!(timeout_secs, Some(120));
                }
                _ => panic!("expected SetApprovals"),
            },
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("config set-code-mode off")).unwrap().unwrap() {
            Command::Config(c) => assert!(matches!(c.action, ConfigAction::SetCodeMode { enabled: false })),
            other => panic!("unexpected: {other:?}"),
        }

        match try_parse(&args("config set-checker on")).unwrap().unwrap() {
            Command::Config(c) => assert!(matches!(c.action, ConfigAction::SetChecker { enabled: true })),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn ascii_logo_and_providers_table_render_cleanly() {
        assert_eq!(ASCII_LOGO.lines().count(), 49);
        let plain = render_logo(false);
        assert_eq!(plain, ASCII_LOGO);
        let colored = render_logo(true);
        assert!(colored.contains("\x1b["));
        assert!(colored.ends_with("\x1b[0m"));
        assert!(plain.contains("@@@@@@@@@@@@@@"));

        let table = render_providers_table(&[ProviderReport {
            id: "claude".into(),
            name: "Claude Code".into(),
            installed: true,
            install: "npm i -g @anthropic-ai/claude-code".into(),
            login: "signed in".into(),
            models: vec![tm_harness::ModelChoice {
                id: "claude-sonnet-4-6".into(),
                name: "Sonnet 4.6".into(),
                default: true,
            }],
            error: None,
        }]);
        assert!(table.contains("claude") && table.contains("installed") && table.contains("claude-sonnet-4-6"));
    }

    #[test]
    fn config_note_diff_and_cancel_work_on_project_records() {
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
        run_config(ConfigArgs {
            project: dir.clone(),
            global: false,
            json: false,
            action: ConfigAction::SetModel {
                role: "worker".into(),
                model: "claude-haiku-4-5".into(),
            },
        })
        .unwrap();
        run_config(ConfigArgs {
            project: dir.clone(),
            global: false,
            json: false,
            action: ConfigAction::SetApprovals {
                mode: "risky".into(),
                timeout_secs: Some(90),
            },
        })
        .unwrap();
        run_config(ConfigArgs {
            project: dir.clone(),
            global: false,
            json: false,
            action: ConfigAction::SetCodeMode { enabled: false },
        })
        .unwrap();
        run_config(ConfigArgs {
            project: dir.clone(),
            global: false,
            json: false,
            action: ConfigAction::SetChecker { enabled: true },
        })
        .unwrap();

        let saved = Settings::load(&dir).unwrap();
        assert_eq!(saved.roles.master, "claude");
        assert_eq!(saved.roles.worker, "claude");
        assert_eq!(saved.models.master.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(saved.models.worker.as_deref(), Some("claude-haiku-4-5"));
        assert_eq!(saved.approvals.mode, "risky");
        assert_eq!(saved.approvals.timeout_secs, 90);
        assert!(!saved.code_mode.enabled);
        assert!(saved.checker.enabled);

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

        run_note(NoteArgs {
            run_id: None,
            project: dir.clone(),
            to: "workers".into(),
            mode: Some("code".into()),
            queue: true,
            text: None,
            positionals: vec!["run-1".into(), "keep".into(), "it".into(), "simple".into()],
        })
        .unwrap();
        let notes = Live::new(std::sync::Arc::new(FileStore::in_project(&dir))).notes("run-1");
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].to, "workers");
        assert_eq!(notes[0].text, "keep it simple");
        assert!(notes[0].queued);

        run_cancel(CancelArgs { run_id: Some("run-1".into()), project: dir.clone() }).unwrap();
        let events = records.events("run-1").unwrap();
        assert_eq!(events.last(), Some(&Event::Cancelled));
        let st = records.status("run-1").unwrap().unwrap();
        assert_eq!(st["cancelled"], json!(true));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heartbeat_formatter_and_collector_include_elapsed_calls_last_tool_and_spend() {
        let store = std::sync::Arc::new(crate::store::tests::Memory::default());
        let records = Records::new(store.clone());
        let live = Live::new(store);
        let plan = tm_core::Plan {
            estimate: tm_core::Estimate { tokens: 117_377, usd: 0.40, priced: true, ..Default::default() },
            ..Default::default()
        };
        records.save_plan("run-hb", &plan).unwrap();
        records
            .charge(
                "run-hb",
                &tm_core::LedgerEntry {
                    at: "2026-12-10T00:00:00Z".into(),
                    role: tm_core::Role::Worker,
                    page: Some("voice-route".into()),
                    harness: "grok".into(),
                    model: Some("grok-4.7-build-fast".into()),
                    model_requested: None,
                    model_used: None,
                    input: 20_000,
                    output: 4_000,
                    cache_read: 0,
                    cache_write: 0,
                    cost_usd: Some(0.14),
                    seconds: 12.0,
                    ok: true,
                    refused: Vec::new(),
                    agent: Some("page:voice-route".into()),
                    unit: None,
                    priced_by: Some("provider".into()),
                    brief_hash: None,
                    difficulty: None,
                    language: None,
                    requests: Some(2),
                    mcp_calls: Some(0),
                    mcp_reply_bytes: Some(0),
                },
            )
            .unwrap();
        let agent = json!({ "id": "page:voice-route", "call": 1, "role": "worker", "page": "voice-route" });
        live.push("run-hb", &agent, "start", json!({ "brief": "route voice" }));
        live.push(
            "run-hb",
            &agent,
            "tool_call",
            json!({ "id": "t1", "name": "read_file", "target": "web/src/botJob.ts", "input": {} }),
        );
        live.push(
            "run-hb",
            &agent,
            "tool_call",
            json!({ "id": "t2", "name": "edit_file", "target": "web/src/AssistantWorkspace.tsx", "input": {} }),
        );
        live.flush("run-hb");

        let mut progress = collect_run_progress(&records, &live, "run-hb", Instant::now());
        progress.elapsed_secs = 95;
        assert_eq!(progress.unit.as_deref(), Some("voice-route"));
        assert_eq!(progress.tool_calls, 2);
        assert_eq!(progress.last_tool.as_deref(), Some("edit_file web/src/AssistantWorkspace.tsx"));
        assert!((progress.spent_usd - 0.14).abs() < 1e-6);
        assert_eq!(progress.estimate_usd, Some(0.40));

        let line = format_heartbeat_line(&progress);
        assert!(line.contains("voice-route"), "{line}");
        assert!(line.contains("1m35s"), "{line}");
        assert!(line.contains("2 tool calls"), "{line}");
        assert!(line.contains("edit_file web/src/AssistantWorkspace.tsx"), "{line}");
        assert!(line.contains("$0.14 / est $0.40"), "{line}");

        let as_json = format_heartbeat_json("run-hb", &progress);
        assert_eq!(as_json["kind"], "heartbeat");
        assert_eq!(as_json["elapsed_secs"], 95);
        assert_eq!(as_json["tool_calls"], 2);
        assert_eq!(as_json["unit"], "voice-route");
    }
}
