//! True RSI (Recursive Self-Improvement): ask the user before filing a redacted
//! GitHub issue when Taskmaster or an agent hits an error.
//!
//! Nothing is ever sent automatically. Both the CLI and the HTTP API require
//! two explicit steps:
//! 1. Build a redacted preview draft (`build_draft`), showing the target
//!    repository, title, and body with secrets and `$HOME` paths scrubbed.
//! 2. Submit only when the user explicitly confirms (`consent: true`).

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{App, Reply, fail, ok};
use crate::hosts::{self, Fetch, Kind, LiveFetch};
use crate::settings::{Settings, is_placeholder};

/// Default repository where Taskmaster issues are filed.
pub const DEFAULT_REPO: &str = "narensen/Taskmaster";

const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 32_000;
const MAX_URL_BODY_CHARS: usize = 3_200;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RsiDraftRequest {
    /// Error category: `"run"`, `"review"`, `"computer"`, `"cli"`, or `"manual"`.
    pub kind: Option<String>,
    /// Failing run ID, if any.
    pub run: Option<String>,
    /// Failing review job ID, if any.
    pub review: Option<String>,
    /// Failing Computer / bot session ID, if any.
    pub session: Option<String>,
    /// Optional suggested title override.
    pub title: Option<String>,
    /// Error text from the UI, CLI, or daemon.
    pub error: Option<String>,
    /// Additional user notes or reproduction steps.
    pub notes: Option<String>,
    /// Target `owner/repo` override.
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RsiDraft {
    pub repo: String,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    /// Pre-filled GitHub new-issue URL for users who are not signed into `gh` or a token.
    pub github_url: String,
    /// True when the daemon can submit directly via `gh` CLI or a saved GitHub token.
    pub can_post: bool,
    /// `"cli"`, `"token"`, or `None`.
    pub via: Option<String>,
    pub account: Option<String>,
    pub ask_on_error: bool,
    pub redacted_notes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RsiSubmitRequest {
    pub repo: Option<String>,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Must be explicitly `true` (confirmed by the user).
    pub consent: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RsiSubmitResponse {
    pub ok: bool,
    pub url: String,
    pub number: Option<u64>,
    pub repo: String,
    pub via: String,
}

#[derive(Debug, Clone)]
pub struct SubmitError {
    pub status: StatusCode,
    pub message: String,
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Validate that `repo` looks like `owner/name` without unsafe characters.
pub fn validate_repo(repo: &str) -> Result<String, String> {
    let trimmed = repo.trim().trim_matches('/');
    let Some((owner, name)) = trimmed.split_once('/') else {
        return Err("repository must be in `owner/repo` form".into());
    };
    if owner.is_empty()
        || name.is_empty()
        || name.contains('/')
        || owner.contains("..")
        || name.contains("..")
    {
        return Err("repository must be in `owner/repo` form".into());
    }
    let valid_part = |s: &str| {
        s.len() <= 100
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !s.starts_with('.')
    };
    if !valid_part(owner) || !valid_part(name) {
        return Err("repository owner/name uses letters, digits, `.`, `_`, and `-`".into());
    }
    Ok(format!("{owner}/{name}"))
}

/// Resolve the target GitHub repository (`owner/repo`) in precedence order:
/// 1. Explicit override (request / CLI flag)
/// 2. `TASKMASTER_RSI_REPO` environment variable
/// 3. `settings.rsi.repo` (when non-empty and not a placeholder)
/// 4. [`DEFAULT_REPO`] (`narensen/Taskmaster`)
pub fn target_repo(settings: &Settings, override_repo: Option<&str>) -> Result<String, String> {
    if let Some(raw) = override_repo.map(str::trim).filter(|s| !s.is_empty()) {
        return validate_repo(raw);
    }
    if let Ok(raw) = std::env::var("TASKMASTER_RSI_REPO")
        && !raw.trim().is_empty()
    {
        return validate_repo(&raw);
    }
    if !is_placeholder(&settings.rsi.repo) && !settings.rsi.repo.trim().is_empty() {
        return validate_repo(&settings.rsi.repo);
    }
    Ok(DEFAULT_REPO.to_string())
}

/// Scrub secrets, credentialed URLs, registered runtime secrets, explicit `extra_tokens`,
/// and `$HOME` paths from `input`.
pub fn sanitize(input: &str, extra_tokens: &[&str]) -> String {
    let mut out = crate::secrets::redact_text(input);
    out = crate::api::redact(&out);
    for token in extra_tokens {
        let trimmed = token.trim();
        if trimmed.len() >= 6 {
            out = out.replace(trimmed, "•••");
        }
    }
    if let Some(home) = crate::settings::home_dir() {
        let home_str = home.to_string_lossy();
        let home_trimmed = home_str.trim_end_matches('/');
        if home_trimmed.len() > 1 {
            out = out.replace(home_trimmed, "~");
        }
    }
    out
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in text.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Build a clickable pre-filled GitHub new-issue URL for fallback or browser open.
pub fn new_issue_url(repo: &str, title: &str, body: &str) -> String {
    let body_trimmed = if body.chars().count() > MAX_URL_BODY_CHARS {
        let clipped: String = body.chars().take(MAX_URL_BODY_CHARS).collect();
        format!("{clipped}\n\n_(truncated for URL length — paste full details from Taskmaster)_")
    } else {
        body.to_string()
    };
    format!(
        "https://github.com/{repo}/issues/new?title={}&body={}",
        percent_encode(title),
        percent_encode(&body_trimmed)
    )
}

fn auth_status(saved_github: Option<&hosts::Saved>) -> (bool, Option<String>, Option<String>) {
    if let Some(account) = hosts::cli_account(Kind::Github) {
        return (true, Some("cli".into()), Some(account));
    }
    if let Some(saved) = saved_github {
        let acct = (!saved.user.trim().is_empty()).then(|| saved.user.clone());
        return (true, Some("token".into()), acct);
    }
    (false, None, None)
}

/// Collect redacted diagnostic context and construct an inspectable GitHub issue draft.
pub fn build_draft(project: Option<&Path>, req: &RsiDraftRequest) -> RsiDraft {
    let settings = project
        .and_then(|p| Settings::load(p).ok())
        .unwrap_or_default();
    let repo = target_repo(&settings, req.repo.as_deref())
        .unwrap_or_else(|_| DEFAULT_REPO.to_string());
    let saved_github = hosts::saved_for(&hosts::store_path(), "github")
        .ok()
        .flatten();
    let mut extra_tokens: Vec<String> = Vec::new();
    if let Some(saved) = &saved_github {
        extra_tokens.push(saved.token.clone());
    }
    let extra_refs: Vec<&str> = extra_tokens.iter().map(String::as_str).collect();
    let (can_post, via, account) = auth_status(saved_github.as_ref());

    let mut summary_error = req
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut context_lines: Vec<String> = Vec::new();
    let mut providers_summary: Option<String> = None;

    if let Some(proj) = project
        && let Ok(records) = settings.records(proj)
    {
        if let Some(run_id) = req.run.as_deref().filter(|s| !s.trim().is_empty()) {
            context_lines.push(format!("- **Run ID:** `{run_id}`"));
            if let Ok(Some(status)) = records.status(run_id) {
                if let Some(phase) = status["phase"].as_str() {
                    context_lines.push(format!("- **Phase:** `{phase}`"));
                }
                if summary_error.is_none()
                    && let Some(err) = status["error"].as_str().filter(|s| !s.trim().is_empty())
                {
                    summary_error = Some(err.to_string());
                }
                if let Some(pages) = status["pages"].as_array() {
                    let page_bits: Vec<String> = pages
                        .iter()
                        .filter_map(|p| {
                            let id = p["id"].as_str()?;
                            let state = p["state"].as_str().unwrap_or("unknown");
                            Some(format!("{id}: {state}"))
                        })
                        .collect();
                    if !page_bits.is_empty() {
                        context_lines.push(format!("- **Units:** {}", page_bits.join(", ")));
                    }
                }
            }
            if let Ok(Some(run_req)) = records.request(run_id) {
                let mut pairs = Vec::new();
                for role in crate::Roles::NAMES {
                    let h = run_req.roles.get(role);
                    if !h.is_empty() {
                        let m = match role {
                            "master" => run_req.models.master.as_deref(),
                            "mid" => run_req.models.mid.as_deref(),
                            "worker" => run_req.models.worker.as_deref(),
                            "reviewer" => run_req.models.reviewer.as_deref(),
                            "verifier" => run_req.models.verifier.as_deref(),
                            _ => None,
                        };
                        pairs.push(match m {
                            Some(model) => format!("{role}={h}:{model}"),
                            None => format!("{role}={h}"),
                        });
                    }
                }
                if !pairs.is_empty() {
                    providers_summary = Some(pairs.join(", "));
                }
                context_lines.push(format!("- **Mode:** `{}`", run_req.mode.id()));
            }
        }
        if let Some(rev_id) = req.review.as_deref().filter(|s| !s.trim().is_empty()) {
            context_lines.push(format!("- **Review ID:** `{rev_id}`"));
            if let Ok(Some(job)) = records.review(rev_id) {
                if let Some(status) = job["status"].as_str() {
                    context_lines.push(format!("- **Review Status:** `{status}`"));
                }
                let reviewer = job["reviewer"].as_str().unwrap_or("unknown");
                let verifier = job["verifier"].as_str().unwrap_or("unknown");
                providers_summary.get_or_insert_with(|| {
                    format!("reviewer={reviewer}, verifier={verifier}")
                });
                if summary_error.is_none()
                    && let Some(err) = job["error"].as_str().filter(|s| !s.trim().is_empty())
                {
                    summary_error = Some(err.to_string());
                }
            }
        }
        let target_session = req.session.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if target_session.is_some() || req.kind.as_deref() == Some("computer") {
            let report = crate::computer_logs::query(3, target_session, target_session.is_none(), None);
            if let Some(trace) = report.sessions.first() {
                let s = &trace.session;
                context_lines.push(format!("- **Computer Session:** `{}` (`{}`)", s.session_id, s.status));
                context_lines.push(format!("- **Mode / Harness:** `{}` / `{}`", s.mode, s.harness));
                providers_summary.get_or_insert_with(|| match s.model.as_deref() {
                    Some(m) => format!("computer={}:{m}", s.harness),
                    None => format!("computer={}", s.harness),
                });
                if summary_error.is_none()
                    && let Some(err) = s.error.as_deref().filter(|e| !e.trim().is_empty())
                {
                    summary_error = Some(err.to_string());
                }
                if !s.issues.is_empty() {
                    context_lines.push(format!("- **Session Issues:** {}", s.issues.join(", ")));
                }
                let err_steps: Vec<String> = trace
                    .steps
                    .iter()
                    .filter(|st| !st.ok || st.issue_tag.is_some())
                    .take(5)
                    .map(|st| {
                        let tag = st.issue_tag.as_deref().unwrap_or("err");
                        format!("{}({}) [{}]: {}", st.tool, st.action, tag, sanitize(&st.result_preview, &extra_refs))
                    })
                    .collect();
                if !err_steps.is_empty() {
                    context_lines.push(format!("- **Recent Step Diagnostics:**\n  - {}", err_steps.join("\n  - ")));
                }
            }
        }
    }

    if providers_summary.is_none() {
        let mut pairs = Vec::new();
        for role in crate::Roles::NAMES {
            let h = settings.roles.get(role);
            if !h.is_empty() {
                pairs.push(format!("{role}={h}"));
            }
        }
        if !pairs.is_empty() {
            providers_summary = Some(pairs.join(", "));
        }
    }

    let kind_label = match req.kind.as_deref() {
        Some("review") => "Code review error",
        Some("computer") => "Computer bot session error",
        Some("cli") => "CLI error",
        Some("manual") => "Bug report",
        _ if req.review.is_some() => "Code review error",
        _ if req.session.is_some() => "Computer bot session error",
        _ => "Agent / run error",
    };

    let clean_error = sanitize(
        summary_error.as_deref().unwrap_or("Taskmaster encountered an unexpected error."),
        &extra_refs,
    );
    let first_error_line = clean_error
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Unexpected error");

    let raw_title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| sanitize(s, &extra_refs))
        .unwrap_or_else(|| format!("[Bug] {kind_label}: {first_error_line}"));
    let title = clip_chars(
        raw_title.lines().next().unwrap_or("[Bug] Taskmaster error").trim(),
        MAX_TITLE_CHARS,
    );

    let mut body = String::new();
    body.push_str("## Problem Summary\n\n");
    body.push_str(&format!("**Category:** {kind_label}\n\n"));
    body.push_str("```\n");
    body.push_str(&clip_chars(&clean_error, 4000));
    body.push_str("\n```\n\n");

    body.push_str("## Environment\n\n");
    body.push_str(&format!("- **Taskmaster:** `v{}`\n", env!("CARGO_PKG_VERSION")));
    body.push_str(&format!(
        "- **OS / Arch:** `{}` / `{}`\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if let Some(prov) = providers_summary {
        body.push_str(&format!("- **Providers:** `{}`\n", sanitize(&prov, &extra_refs)));
    }
    for line in &context_lines {
        body.push_str(&sanitize(line, &extra_refs));
        body.push('\n');
    }

    if let Some(notes) = req.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        body.push_str("\n## Additional Context\n\n");
        body.push_str(&sanitize(notes, &extra_refs));
        body.push('\n');
    }

    let (_, log_lines) = crate::log::tail(15);
    if !log_lines.is_empty() {
        let scrubbed_log = sanitize(&log_lines.join("\n"), &extra_refs);
        body.push_str("\n<details>\n<summary>Recent daemon log tail (secrets scrubbed)</summary>\n\n```\n");
        body.push_str(&clip_chars(&scrubbed_log, 6000));
        body.push_str("\n```\n\n</details>\n");
    }

    let body = clip_chars(&sanitize(&body, &extra_refs), MAX_BODY_CHARS);
    let github_url = new_issue_url(&repo, &title, &body);

    RsiDraft {
        repo,
        title,
        body,
        labels: Vec::new(),
        github_url,
        can_post,
        via,
        account,
        ask_on_error: settings.rsi.ask_on_error,
        redacted_notes: vec![
            "API keys, bearer tokens, credentialed git URLs, and home directory paths are redacted before preview or submission.".into(),
        ],
    }
}

/// Submit a confirmed GitHub issue report. Fails immediately unless `req.consent` is `true`.
pub fn submit_issue(
    project: Option<&Path>,
    req: &RsiSubmitRequest,
    fetch: &dyn Fetch,
) -> Result<RsiSubmitResponse, SubmitError> {
    if !req.consent {
        return Err(SubmitError {
            status: StatusCode::BAD_REQUEST,
            message: "User permission (`consent: true`) is required before filing a GitHub issue.".into(),
        });
    }
    let settings = project
        .and_then(|p| Settings::load(p).ok())
        .unwrap_or_default();
    let repo = target_repo(&settings, req.repo.as_deref()).map_err(|msg| SubmitError {
        status: StatusCode::BAD_REQUEST,
        message: msg,
    })?;

    let saved_github = hosts::saved_for(&hosts::store_path(), "github")
        .ok()
        .flatten();
    let mut extra_tokens: Vec<String> = Vec::new();
    if let Some(saved) = &saved_github {
        extra_tokens.push(saved.token.clone());
    }
    let extra_refs: Vec<&str> = extra_tokens.iter().map(String::as_str).collect();

    let title = clip_chars(sanitize(req.title.trim(), &extra_refs).trim(), MAX_TITLE_CHARS);
    let body = clip_chars(sanitize(req.body.trim(), &extra_refs).trim(), MAX_BODY_CHARS);
    if title.is_empty() {
        return Err(SubmitError {
            status: StatusCode::BAD_REQUEST,
            message: "Issue title cannot be empty.".into(),
        });
    }
    if body.is_empty() {
        return Err(SubmitError {
            status: StatusCode::BAD_REQUEST,
            message: "Issue description cannot be empty.".into(),
        });
    }

    // 1. Prefer signed-in `gh` CLI when available (matching hosts.rs).
    if hosts::cli_account(Kind::Github).is_some() {
        match create_with_gh(&repo, &title, &body, &req.labels) {
            Ok((url, number)) => {
                crate::log::note(&format!("rsi issue filed via gh: {url}"));
                return Ok(RsiSubmitResponse {
                    ok: true,
                    url,
                    number,
                    repo,
                    via: "cli".into(),
                });
            }
            Err(cli_err) => {
                if saved_github.is_none() {
                    return Err(SubmitError {
                        status: StatusCode::BAD_GATEWAY,
                        message: format!("gh could not create the issue: {cli_err}"),
                    });
                }
            }
        }
    }

    // 2. Fallback to saved GitHub token in ~/.taskmaster/hosts.json.
    if let Some(saved) = saved_github {
        let endpoint = format!("{}/repos/{repo}/issues", hosts::github_api(&saved.base));
        let headers = hosts::github_headers(&saved.token).map_err(|msg| SubmitError {
            status: StatusCode::BAD_REQUEST,
            message: hosts::scrub(&msg, &saved.token),
        })?;
        let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut payload = json!({
            "title": title,
            "body": body,
        });
        if !req.labels.is_empty() {
            payload["labels"] = json!(req.labels);
        }
        let reply = fetch
            .post(&endpoint, &refs, &payload.to_string())
            .map_err(|err| SubmitError {
                status: StatusCode::BAD_GATEWAY,
                message: hosts::scrub(&err, &saved.token),
            })?;
        let parsed: Value = serde_json::from_str(&reply).map_err(|_| SubmitError {
            status: StatusCode::BAD_GATEWAY,
            message: "GitHub returned an unreadable response.".into(),
        })?;
        let url = parsed["html_url"]
            .as_str()
            .filter(|u| u.starts_with("https://"))
            .map(str::to_string)
            .ok_or_else(|| SubmitError {
                status: StatusCode::BAD_GATEWAY,
                message: "GitHub did not return an issue URL.".into(),
            })?;
        let number = parsed["number"].as_u64();
        crate::log::note(&format!("rsi issue filed via token: {url}"));
        return Ok(RsiSubmitResponse {
            ok: true,
            url,
            number,
            repo,
            via: "token".into(),
        });
    }

    // 3. No CLI session and no saved token.
    Err(SubmitError {
        status: StatusCode::FAILED_DEPENDENCY,
        message: "GitHub is not signed in. Sign in with `gh auth login`, connect GitHub in Settings -> Source control, or use the pre-filled browser link.".into(),
    })
}

fn create_with_gh(
    repo: &str,
    title: &str,
    body: &str,
    labels: &[String],
) -> Result<(String, Option<u64>), String> {
    let program = std::env::var("TASKMASTER_GH").unwrap_or_else(|_| "gh".into());
    let mut cmd = Command::new(&program);
    cmd.args(["issue", "create", "--repo", repo, "--title", title, "--body-file", "-"]);
    for label in labels {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            cmd.args(["--label", trimmed]);
        }
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("{program} could not start: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|err| format!("failed to send issue body to {program}: {err}"))?;
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > Duration::from_secs(25) => {
                let _ = child.kill();
                return Err(format!("{program} timed out creating issue"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(err) => return Err(format!("{program} failed: {err}")),
        }
    };
    let out = child
        .wait_with_output()
        .map_err(|err| format!("{program} failed: {err}"))?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !status.success() {
        return Err(sanitize(combined.trim(), &[]));
    }
    let url = combined
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("https://"))
        .map(str::to_string)
        .ok_or_else(|| "gh did not print the created issue URL".to_string())?;
    let number = url.rsplit('/').next().and_then(|s| s.parse::<u64>().ok());
    Ok((url, number))
}

/// `GET /api/rsi/draft`
pub(crate) async fn draft_get(
    State(app): State<Arc<App>>,
    Query(query): Query<RsiDraftRequest>,
) -> Reply {
    let project = app.project();
    let draft = tokio::task::spawn_blocking(move || build_draft(Some(&project), &query))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    ok(json!(draft))
}

/// `POST /api/rsi/draft`
pub(crate) async fn draft_post(
    State(app): State<Arc<App>>,
    Json(body): Json<RsiDraftRequest>,
) -> Reply {
    let project = app.project();
    let draft = tokio::task::spawn_blocking(move || build_draft(Some(&project), &body))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    ok(json!(draft))
}

/// `POST /api/rsi/report`
pub(crate) async fn report(
    State(app): State<Arc<App>>,
    Json(body): Json<RsiSubmitRequest>,
) -> Reply {
    if !body.consent {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "user permission (consent: true) is required before filing a GitHub issue",
        ));
    }
    let project = app.project();
    let result = tokio::task::spawn_blocking(move || submit_issue(Some(&project), &body, &LiveFetch))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    match result {
        Ok(resp) => ok(json!(resp)),
        Err(err) => Err(fail(err.status, err.message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct FakeFetch {
        response: Result<String, String>,
        last_url: Mutex<String>,
        last_body: Mutex<String>,
    }

    impl Fetch for FakeFetch {
        fn get(&self, _url: &str, _headers: &[(&str, &str)]) -> Result<String, String> {
            Err("unexpected GET".into())
        }

        fn post(&self, url: &str, headers: &[(&str, &str)], body: &str) -> Result<String, String> {
            *self.last_url.lock().unwrap() = url.to_string();
            *self.last_body.lock().unwrap() = body.to_string();
            assert!(
                headers
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v.contains("Bearer "))
            );
            self.response.clone()
        }
    }

    #[test]
    fn sanitize_scrubs_tokens_urls_and_home_paths() {
        let _guard = ENV_LOCK.lock().unwrap();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/testuser".into());
        let sample = format!(
            "Failed at {home}/secret-repo pushing https://user:ghp_1234567890abcdef@github.com/a/b with Bearer tok-secret-999"
        );
        let cleaned = sanitize(&sample, &["tok-secret-999"]);
        assert!(!cleaned.contains("ghp_1234567890abcdef"), "{cleaned}");
        assert!(!cleaned.contains("tok-secret-999"), "{cleaned}");
        assert!(!cleaned.contains(&format!("{home}/secret-repo")), "{cleaned}");
        assert!(cleaned.contains("~/secret-repo"), "{cleaned}");
        assert!(cleaned.contains("https://***@github.com"), "{cleaned}");
    }

    #[test]
    fn validate_repo_rejects_bad_names() {
        assert_eq!(validate_repo("narensen/Taskmaster").unwrap(), "narensen/Taskmaster");
        assert!(validate_repo("just-owner").is_err());
        assert!(validate_repo("a/b/c").is_err());
        assert!(validate_repo("../evil/repo").is_err());
        assert!(validate_repo("owner/.hidden").is_err());
    }

    #[test]
    fn submit_refuses_without_explicit_consent() {
        let req = RsiSubmitRequest {
            repo: Some("narensen/Taskmaster".into()),
            title: "Bug".into(),
            body: "Details".into(),
            labels: vec![],
            consent: false,
        };
        let fetch = FakeFetch {
            response: Ok("{}".into()),
            last_url: Mutex::new(String::new()),
            last_body: Mutex::new(String::new()),
        };
        let err = submit_issue(None, &req, &fetch).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(err.message.contains("consent"), "{}", err.message);
        assert!(fetch.last_url.lock().unwrap().is_empty());
    }

    #[test]
    fn draft_reads_failed_run_and_redacts_home() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("tm-rsi-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let records = crate::store::Records::files(&dir);
        records
            .save_status(
                "r-fail",
                &json!({
                    "phase": "Failed",
                    "error": "agent crashed on sk-secret-abcdef123456",
                    "pages": [{"id": "api", "state": "failed"}]
                }),
            )
            .unwrap();
        records
            .save_request(
                "r-fail",
                &crate::RunRequest {
                    prompt: Some("Private prompt should not appear".into()),
                    roles: crate::Roles {
                        master: "claude".into(),
                        mid: "claude".into(),
                        worker: "codex".into(),
                        reviewer: "claude".into(),
                        verifier: "codex".into(),
                    },
                    ..Default::default()
                },
            )
            .unwrap();

        let draft = build_draft(
            Some(&dir),
            &RsiDraftRequest {
                kind: Some("run".into()),
                run: Some("r-fail".into()),
                ..Default::default()
            },
        );
        assert_eq!(draft.repo, DEFAULT_REPO);
        assert!(draft.title.contains("Agent / run error"), "{}", draft.title);
        assert!(!draft.body.contains("sk-secret-abcdef123456"), "{}", draft.body);
        assert!(!draft.body.contains("Private prompt should not appear"), "{}", draft.body);
        assert!(draft.body.contains("r-fail"), "{}", draft.body);
        assert!(draft.github_url.starts_with("https://github.com/narensen/Taskmaster/issues/new?"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn submit_with_consent_uses_saved_token_or_fake_gh() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("tm-rsi-submit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hosts_path = dir.join("hosts.json");
        let old_hosts = std::env::var_os("TASKMASTER_HOSTS");
        let old_gh = std::env::var_os("TASKMASTER_GH");
        unsafe {
            std::env::set_var("TASKMASTER_HOSTS", &hosts_path);
            std::env::set_var("TASKMASTER_GH", "/nonexistent-gh-for-test");
        }
        // Write a saved github token directly in hosts.json
        std::fs::write(
            &hosts_path,
            r#"{"connections":[{"kind":"github","base":"https://github.com","token":"ghp_mocktoken12345678","user":"tester"}]}"#,
        )
        .unwrap();

        let fetch = FakeFetch {
            response: Ok(r#"{"html_url":"https://github.com/narensen/Taskmaster/issues/42","number":42}"#.into()),
            last_url: Mutex::new(String::new()),
            last_body: Mutex::new(String::new()),
        };
        let resp = submit_issue(
            None,
            &RsiSubmitRequest {
                repo: None,
                title: "Test crash with ghp_mocktoken12345678".into(),
                body: "Trace shows ghp_mocktoken12345678".into(),
                labels: vec![],
                consent: true,
            },
            &fetch,
        )
        .unwrap();

        assert!(resp.ok);
        assert_eq!(resp.number, Some(42));
        assert_eq!(resp.via, "token");
        assert_eq!(
            *fetch.last_url.lock().unwrap(),
            "https://api.github.com/repos/narensen/Taskmaster/issues"
        );
        let sent_body = fetch.last_body.lock().unwrap().clone();
        assert!(!sent_body.contains("ghp_mocktoken12345678"), "{sent_body}");

        match old_hosts {
            Some(v) => unsafe { std::env::set_var("TASKMASTER_HOSTS", v) },
            None => unsafe { std::env::remove_var("TASKMASTER_HOSTS") },
        }
        match old_gh {
            Some(v) => unsafe { std::env::set_var("TASKMASTER_GH", v) },
            None => unsafe { std::env::remove_var("TASKMASTER_GH") },
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn submit_with_consent_uses_gh_cli_when_signed_in() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("tm-rsi-gh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_gh = dir.join("gh");
        let captured = dir.join("captured.txt");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"api\" ]; then echo tester; exit 0; fi\ncat > \"{}\"\necho \"https://github.com/narensen/Taskmaster/issues/99\"\n",
            captured.display()
        );
        std::fs::write(&fake_gh, script).unwrap();
        std::fs::set_permissions(&fake_gh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let old_gh = std::env::var_os("TASKMASTER_GH");
        let old_hosts = std::env::var_os("TASKMASTER_HOSTS");
        unsafe {
            std::env::set_var("TASKMASTER_GH", &fake_gh);
            std::env::set_var("TASKMASTER_HOSTS", dir.join("empty-hosts.json"));
        }

        let fetch = FakeFetch {
            response: Err("should not hit HTTP fetch when gh succeeds".into()),
            last_url: Mutex::new(String::new()),
            last_body: Mutex::new(String::new()),
        };
        let resp = submit_issue(
            None,
            &RsiSubmitRequest {
                repo: None,
                title: "Test CLI error".into(),
                body: "Body detail".into(),
                labels: vec![],
                consent: true,
            },
            &fetch,
        )
        .unwrap();

        assert_eq!(resp.via, "cli");
        assert_eq!(resp.number, Some(99));
        assert_eq!(resp.url, "https://github.com/narensen/Taskmaster/issues/99");
        assert_eq!(std::fs::read_to_string(&captured).unwrap(), "Body detail");

        match old_gh {
            Some(v) => unsafe { std::env::set_var("TASKMASTER_GH", v) },
            None => unsafe { std::env::remove_var("TASKMASTER_GH") },
        }
        match old_hosts {
            Some(v) => unsafe { std::env::set_var("TASKMASTER_HOSTS", v) },
            None => unsafe { std::env::remove_var("TASKMASTER_HOSTS") },
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
