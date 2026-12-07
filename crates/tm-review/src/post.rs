//! Post confirmed `tm-review` findings back onto a GitHub Pull Request (`--post-pr`).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::findings::Kind;
use crate::history::Outcome;
use crate::forge;
use crate::run::Report;

fn gh_program() -> String {
    std::env::var("TASKMASTER_GH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "gh".into())
}

fn kind_badge(kind: Kind) -> &'static str {
    match kind {
        Kind::Security => "SECURITY",
        Kind::Bug => "BUG",
        Kind::Rule => "RULE",
        Kind::Lint => "LINT",
    }
}

/// Build a GitHub Pull Request Review API payload from confirmed findings.
pub fn build_pr_review_payload(report: &Report) -> Value {
    let confirmed: Vec<_> = report
        .findings
        .iter()
        .filter(|j| j.outcome == Outcome::Confirmed)
        .collect();

    let comments: Vec<Value> = confirmed
        .iter()
        .filter(|j| j.finding.line > 0 && !j.finding.file.trim().is_empty())
        .map(|j| {
            let mut text = format!(
                "**[{}]** {}",
                kind_badge(j.finding.kind),
                j.finding.failure.trim()
            );
            if let Some(why) = j.why.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                text.push_str(&format!("\n\n_Verifier:_ {why}"));
            }
            json!({
                "path": j.finding.file.replace('\\', "/"),
                "line": j.finding.line,
                "side": "RIGHT",
                "body": text,
            })
        })
        .collect();

    let has_blocking = confirmed
        .iter()
        .any(|j| matches!(j.finding.kind, Kind::Security | Kind::Bug));
    let event = if has_blocking { "REQUEST_CHANGES" } else { "COMMENT" };

    let mut body = String::from("### Taskmaster Automated Review\n\n");
    if confirmed.is_empty() {
        body.push_str("No confirmed issues found across the diff.\n");
    } else {
        body.push_str(&format!(
            "Found **{}** confirmed finding(s) (reviewer `{}`, verifier `{}`):\n\n",
            confirmed.len(),
            report.reviewer,
            report.verifier
        ));
        for j in &confirmed {
            body.push_str(&format!(
                "- **[{}]** `{}:{}` — {}\n",
                kind_badge(j.finding.kind),
                j.finding.file,
                j.finding.line,
                j.finding.failure
            ));
        }
        body.push_str("\n_Comment `@taskmaster fix` to automatically apply fixes for these findings._\n");
    }

    let mut payload = json!({
        "body": body,
        "event": event,
        "comments": comments,
    });
    if !report.head.trim().is_empty() && report.head.len() >= 7 {
        payload["commit_id"] = json!(report.head);
    }
    payload
}

/// Resolve GitHub `owner/repo` from an explicit flag, `GITHUB_REPOSITORY`, a PR URL, or `git remote origin`.
pub fn resolve_github_repo(spec: &str, explicit_repo: Option<&str>) -> Option<String> {
    if let Some(r) = explicit_repo.map(str::trim).filter(|s| s.contains('/')) {
        return Some(r.to_string());
    }
    if let Ok(env_repo) = std::env::var("GITHUB_REPOSITORY")
        && env_repo.contains('/')
    {
        return Some(env_repo.trim().to_string());
    }
    if let Some(req) = forge::parse_request(spec)
        && req.remote.forge == forge::Forge::GitHub
    {
        return Some(format!("{}/{}", req.remote.owner, req.remote.repo));
    }
    let path = Path::new(spec);
    if path.is_dir()
        && let Ok(url) = crate::git::git(path, &["remote", "get-url", "origin"])
        && let Some(remote) = forge::parse_remote(url.trim())
        && remote.forge == forge::Forge::GitHub
    {
        return Some(format!("{}/{}", remote.owner, remote.repo));
    }
    None
}

/// Resolve a PR number from `--pr`, a GitHub PR URL spec, or `GITHUB_PR_NUMBER`.
pub fn resolve_pr_number(spec: &str, explicit_pr: Option<u64>) -> Option<u64> {
    if let Some(n) = explicit_pr {
        return Some(n);
    }
    if let Some(req) = forge::parse_request(spec) {
        return Some(req.number);
    }
    std::env::var("GITHUB_PR_NUMBER")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

/// Post the review payload to GitHub via `gh api` (falling back to a summary PR comment if inline
/// line anchoring is rejected by GitHub because a finding falls outside the diff hunk).
pub fn post_pr_review(
    cwd: Option<&Path>,
    repo_slug: &str,
    pr_number: u64,
    report: &Report,
) -> anyhow::Result<String> {
    let payload = build_pr_review_payload(report);
    let json_bytes = serde_json::to_vec(&payload)?;
    let endpoint = format!("repos/{repo_slug}/pulls/{pr_number}/reviews");

    let mut cmd = Command::new(gh_program());
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .args(["api", "--method", "POST", &endpoint, "--input", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to run `gh api` (is GitHub CLI installed?)")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&json_bytes);
    }
    let out = child.wait_with_output().context("waiting for `gh api` failed")?;
    if out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Ok(v) = serde_json::from_str::<Value>(&text)
            && let Some(url) = v["html_url"].as_str()
        {
            return Ok(url.to_string());
        }
        return Ok(format!("Posted review to {repo_slug}#{pr_number}"));
    }

    // Fallback: post summary body as a PR issue comment if inline line comments failed validation.
    let body = payload["body"].as_str().unwrap_or("");
    let mut fallback = Command::new(gh_program());
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        fallback.current_dir(dir);
    }
    let out2 = fallback
        .args([
            "pr",
            "comment",
            &pr_number.to_string(),
            "--repo",
            repo_slug,
            "--body",
            body,
        ])
        .output()
        .context("failed to run `gh pr comment`")?;
    if !out2.status.success() {
        bail!(
            "failed to post PR review to {repo_slug}#{pr_number}: {}",
            String::from_utf8_lossy(&out2.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out2.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::findings::Finding;
    use crate::history::Judged;
    use tm_harness::Usage;

    #[test]
    fn review_payload_formats_inline_comments_and_requests_changes_on_bug() {
        let report = Report {
            at: "2026-12-07T00:00:00Z".into(),
            base: "1111111111".into(),
            head: "2222222222".into(),
            dirty: false,
            reviewer: "claude".into(),
            verifier: "agy".into(),
            reviewed: true,
            findings: vec![Judged {
                finding: Finding {
                    kind: Kind::Bug,
                    file: "src/lib.rs".into(),
                    line: 18,
                    failure: "Panic on empty slice".into(),
                },
                outcome: Outcome::Confirmed,
                why: Some("reproduced".into()),
            }],
            dropped: 0,
            duplicates: 0,
            failed: Vec::new(),
            lint_notes: Vec::new(),
            has_rules: false,
            usage: Usage::default(),
        };

        let payload = build_pr_review_payload(&report);
        assert_eq!(payload["event"], "REQUEST_CHANGES");
        assert_eq!(payload["commit_id"], "2222222222");
        let comments = payload["comments"].as_array().unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["path"], "src/lib.rs");
        assert_eq!(comments[0]["line"], 18);
        assert!(payload["body"].as_str().unwrap().contains("@taskmaster fix"));
    }

    #[test]
    fn resolves_pr_number_and_repo_from_github_url() {
        let url = "https://github.com/narensen/Taskmaster/pull/42";
        assert_eq!(resolve_pr_number(url, None), Some(42));
        assert_eq!(resolve_github_repo(url, None).as_deref(), Some("narensen/Taskmaster"));
    }
}
