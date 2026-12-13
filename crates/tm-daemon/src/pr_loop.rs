//! PR CI loop and review-comment sync (Item 4.1).
//!
//! Reads CI check status and PR review comments for a run's pull request, attributes
//! failures and inline review comments to the owning plan page by its glob, and turns
//! them into follow-up notes addressed to `page:<id>` (or `master` for shared files).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tm_core::Plan;

#[derive(Debug, Clone, Serialize)]
pub struct PrWatchState {
    pub run_id: String,
    pub enabled: bool,
    pub failing_checks: usize,
    pub synced_notes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
    #[serde(skip)]
    pub seen_keys: HashSet<String>,
}

fn pr_watches() -> &'static Mutex<HashMap<String, PrWatchState>> {
    static MAP: OnceLock<Mutex<HashMap<String, PrWatchState>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn set_watch(run_id: &str, enabled: bool) -> PrWatchState {
    let mut map = pr_watches().lock().unwrap();
    let entry = map.entry(run_id.to_string()).or_insert_with(|| PrWatchState {
        run_id: run_id.to_string(),
        enabled,
        failing_checks: 0,
        synced_notes: 0,
        last_checked_at: None,
        seen_keys: HashSet::new(),
    });
    entry.enabled = enabled;
    entry.clone()
}

pub fn get_watch(run_id: &str) -> PrWatchState {
    pr_watches()
        .lock()
        .unwrap()
        .get(run_id)
        .cloned()
        .unwrap_or(PrWatchState {
            run_id: run_id.to_string(),
            enabled: false,
            failing_checks: 0,
            synced_notes: 0,
            last_checked_at: None,
            seen_keys: HashSet::new(),
        })
}

pub fn record_watch_sync(run_id: &str, failing_checks: usize, synced_notes: usize) -> PrWatchState {
    let mut map = pr_watches().lock().unwrap();
    let entry = map.entry(run_id.to_string()).or_insert_with(|| PrWatchState {
        run_id: run_id.to_string(),
        enabled: true,
        failing_checks: 0,
        synced_notes: 0,
        last_checked_at: None,
        seen_keys: HashSet::new(),
    });
    entry.failing_checks = failing_checks;
    entry.synced_notes += synced_notes;
    entry.last_checked_at = Some(crate::time::rfc3339_now());
    entry.clone()
}

/// Filter out attributed notes already seen for `(run_id, head_sha)` so repeated PR syncs
/// never enqueue duplicate watch notifications. Returns `(new_notes, skipped_count)`.
pub fn dedupe_watch_notes(
    run_id: &str,
    head_sha: &str,
    notes: Vec<AttributedNote>,
) -> (Vec<AttributedNote>, usize) {
    let mut map = pr_watches().lock().unwrap();
    let entry = map.entry(run_id.to_string()).or_insert_with(|| PrWatchState {
        run_id: run_id.to_string(),
        enabled: false,
        failing_checks: 0,
        synced_notes: 0,
        last_checked_at: None,
        seen_keys: HashSet::new(),
    });
    let mut fresh = Vec::new();
    let mut skipped = 0usize;
    for note in notes {
        let key = format!("{}:{}:{}", note.source, head_sha, note.target);
        if entry.seen_keys.insert(key) {
            fresh.push(note);
        } else {
            skipped += 1;
        }
    }
    (fresh, skipped)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReadiness {
    /// `"ready"` | `"blocked"` | `"unknown"` — an unknown or missing check is NEVER `"ready"`.
    pub state: String,
    pub passing: usize,
    pub failing: usize,
    pub pending_or_unknown: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// Evaluate merge readiness from CI checks and unresolved review comments.
/// Strictly treats empty, pending, or unknown checks as `"unknown"` (never green/`"ready"`).
pub fn evaluate_merge_readiness(checks: &[CiCheck], comments: &[PrReviewComment]) -> MergeReadiness {
    let mut passing = 0usize;
    let mut failing = 0usize;
    let mut pending_or_unknown = 0usize;
    let mut reasons = Vec::new();

    for check in checks {
        match check.state.trim().to_ascii_lowercase().as_str() {
            "pass" | "passed" | "success" | "neutral" | "skipped" => passing += 1,
            "fail" | "failed" | "failure" | "error" | "cancelled" | "timed_out" | "action_required" => {
                failing += 1;
                reasons.push(format!("Check `{}` failed ({})", check.name, check.state));
            }
            other => {
                pending_or_unknown += 1;
                let label = if other.is_empty() { "unknown" } else { other };
                reasons.push(format!("Check `{}` is {label} (not green)", check.name));
            }
        }
    }
    if !comments.is_empty() {
        reasons.push(format!("{} unresolved PR review comment(s)", comments.len()));
    }
    let state = if failing > 0 || !comments.is_empty() {
        "blocked"
    } else if checks.is_empty() {
        reasons.push("No CI check results reported yet (unknown readiness)".into());
        "unknown"
    } else if pending_or_unknown > 0 {
        "unknown"
    } else {
        "ready"
    };
    MergeReadiness {
        state: state.into(),
        passing,
        failing,
        pending_or_unknown,
        reasons,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiCheck {
    pub name: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReviewComment {
    pub id: String,
    pub author: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributedNote {
    pub target: String,
    pub source: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSyncReport {
    pub checks: Vec<CiCheck>,
    pub failing_checks: usize,
    pub comments_synced: usize,
    pub queued_notes: Vec<AttributedNote>,
    #[serde(default)]
    pub deduplicated_notes: usize,
    #[serde(default)]
    pub merge_readiness: MergeReadiness,
}

/// Find which page of `plan` owns `rel_path`, returning `page:<id>` or `"master"`.
pub fn owner_target(plan: &Plan, rel_path: &str) -> String {
    let clean = rel_path.trim().trim_start_matches("./");
    for page in &plan.pages {
        if let Ok(glob) = globset::Glob::new(&page.owned_glob)
            && glob.compile_matcher().is_match(clean)
        {
            return format!("page:{}", page.id);
        }
    }
    "master".to_string()
}

/// Extract file paths referenced in a CI failure log and attribute each failing check
/// plus each PR review comment to the owning page.
pub fn attribute_pr_feedback(
    plan: &Plan,
    checks: &[CiCheck],
    comments: &[PrReviewComment],
) -> Vec<AttributedNote> {
    let mut notes = Vec::new();
    for check in checks {
        let lower = check.state.to_ascii_lowercase();
        if !matches!(lower.as_str(), "fail" | "failed" | "failure" | "error") {
            continue;
        }
        let excerpt = check.log_excerpt.as_deref().unwrap_or("").trim();
        let target = find_path_in_log(excerpt)
            .map(|p| owner_target(plan, &p))
            .unwrap_or_else(|| "master".to_string());
        let text = if excerpt.is_empty() {
            format!("CI check `{}` failed. Inspect and fix the failure.", check.name)
        } else {
            format!("CI check `{}` failed:\n{}", check.name, excerpt.chars().take(1200).collect::<String>())
        };
        notes.push(AttributedNote {
            target,
            source: format!("ci:{}", check.name),
            text,
        });
    }
    for comment in comments {
        let target = owner_target(plan, &comment.path);
        let loc = match comment.line {
            Some(l) => format!("{}:{l}", comment.path),
            None => comment.path.clone(),
        };
        notes.push(AttributedNote {
            target,
            source: format!("pr_comment:{}", comment.id),
            text: format!("PR review comment from @{} on `{loc}`:\n{}", comment.author, comment.body.trim()),
        });
    }
    notes
}

fn find_path_in_log(log: &str) -> Option<String> {
    for token in log.split_whitespace() {
        let clean = token
            .trim_matches(|c: char| matches!(c, '\'' | '"' | '`' | '(' | ')' | ',' | ';'));
        let path_part = clean.split(':').next().unwrap_or(clean);
        let path_part = path_part.split('(').next().unwrap_or(path_part);
        if path_part.contains('/')
            && (path_part.ends_with(".ts")
                || path_part.ends_with(".tsx")
                || path_part.ends_with(".js")
                || path_part.ends_with(".rs")
                || path_part.ends_with(".py")
                || path_part.ends_with(".go"))
        {
            return Some(path_part.trim_start_matches("./").to_string());
        }
    }
    None
}

fn gh_bin() -> String {
    std::env::var("TASKMASTER_GH").unwrap_or_else(|_| "gh".into())
}

/// Query `gh pr checks --json name,state,link` for the current branch if `gh` is installed.
pub fn fetch_gh_checks(project: &Path, pr_ref: Option<&str>) -> Vec<CiCheck> {
    let mut args = vec!["pr", "checks"];
    if let Some(r) = pr_ref.filter(|s| !s.is_empty()) {
        args.push(r);
    }
    args.extend(["--json", "name,state,link"]);
    let Ok(out) = std::process::Command::new(gh_bin())
        .args(&args)
        .current_dir(project)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) else {
        return Vec::new();
    };
    items
        .into_iter()
        .map(|v| CiCheck {
            name: v["name"].as_str().unwrap_or("check").to_string(),
            state: v["state"].as_str().unwrap_or("unknown").to_string(),
            url: v["link"].as_str().map(str::to_string),
            log_excerpt: None,
        })
        .collect()
}

/// Fetch unresolved GitHub PR review comments via `gh api` when `gh` is available.
pub fn fetch_gh_comments(project: &Path, pr_ref: Option<&str>) -> Vec<PrReviewComment> {
    let mut view_args = vec!["pr", "view"];
    if let Some(r) = pr_ref.filter(|s| !s.is_empty()) {
        view_args.push(r);
    }
    view_args.extend(["--json", "number,url"]);
    let Ok(meta_out) = std::process::Command::new(gh_bin())
        .args(&view_args)
        .current_dir(project)
        .output()
    else {
        return Vec::new();
    };
    if !meta_out.status.success() {
        return Vec::new();
    }
    let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&meta_out.stdout) else {
        return Vec::new();
    };
    let Some(num) = meta["number"].as_u64() else {
        return Vec::new();
    };
    let api_path = format!("repos/{{owner}}/{{repo}}/pulls/{num}/comments");
    let Ok(comments_out) = std::process::Command::new(gh_bin())
        .args(["api", &api_path])
        .current_dir(project)
        .output()
    else {
        return Vec::new();
    };
    if !comments_out.status.success() {
        return Vec::new();
    }
    let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&comments_out.stdout) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| {
            let id = v["id"].as_u64()?.to_string();
            let path = v["path"].as_str()?.to_string();
            let body = v["body"].as_str()?.trim().to_string();
            if body.is_empty() {
                return None;
            }
            Some(PrReviewComment {
                id,
                author: v["user"]["login"].as_str().unwrap_or("reviewer").to_string(),
                path,
                line: v["line"].as_u64().or_else(|| v["original_line"].as_u64()).map(|n| n as u32),
                body,
            })
        })
        .collect()
}

/// Multi-forge REST helper (GitLab, Bitbucket, Gitea/Codeberg, Azure DevOps) alongside GitHub.
/// Uses saved host credentials from `~/.taskmaster/hosts.json` when available.
pub async fn fetch_forge_pr_by_url(pr_url: &str) -> anyhow::Result<serde_json::Value> {
    let trimmed = pr_url.trim().to_string();
    let saved = crate::hosts::load(&crate::hosts::store_path()).unwrap_or_default();
    tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let lower = trimmed.to_ascii_lowercase();
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(12)).build();
        if lower.contains("gitlab") && let Some((base, rest)) = trimmed.split_once("://").and_then(|(_, r)| r.split_once('/')) {
            let origin = format!("https://{base}");
            if let Some((proj_raw, mr_part)) = rest.split_once("/-/merge_requests/") {
                let num = mr_part.split(['/', '?', '#']).next().unwrap_or("");
                let encoded = proj_raw.replace('/', "%2F");
                let api = format!("{origin}/api/v4/projects/{encoded}/merge_requests/{num}");
                let mut req = agent.get(&api).set("User-Agent", "taskmaster-daemon");
                if let Some(host) = saved.iter().find(|h| h.kind == crate::hosts::Kind::Gitlab && h.base == origin) {
                    req = req.set("PRIVATE-TOKEN", &host.token);
                }
                let val: serde_json::Value = req.call()?.into_json()?;
                return Ok(serde_json::json!({
                    "forge": "gitlab",
                    "number": val["iid"],
                    "title": val["title"],
                    "state": val["state"],
                    "url": val["web_url"],
                    "head": val["source_branch"],
                    "base": val["target_branch"],
                    "body": val["description"],
                }));
            }
        }
        if lower.contains("bitbucket.org/") && let Some((_, rest)) = trimmed.split_once("bitbucket.org/") {
            let parts: Vec<&str> = rest.split('/').collect();
            if parts.len() >= 4 && parts[2] == "pull-requests" {
                let api = format!("https://api.bitbucket.org/2.0/repositories/{}/{}/pullrequests/{}", parts[0], parts[1], parts[3]);
                let mut req = agent.get(&api).set("User-Agent", "taskmaster-daemon");
                if let Some(host) = saved.iter().find(|h| h.kind == crate::hosts::Kind::Bitbucket) {
                    let hdrs = crate::hosts::auth_headers(host.kind, &host.token, &host.user).map_err(anyhow::Error::msg)?;
                    for (k, v) in hdrs {
                        req = req.set(&k, &v);
                    }
                }
                let val: serde_json::Value = req.call()?.into_json()?;
                return Ok(serde_json::json!({
                    "forge": "bitbucket",
                    "number": val["id"],
                    "title": val["title"],
                    "state": val["state"],
                    "url": val["links"]["html"]["href"],
                    "head": val["source"]["branch"]["name"],
                    "base": val["destination"]["branch"]["name"],
                    "body": val["description"],
                }));
            }
        }
        if let Some((base, rest)) = trimmed.strip_prefix("https://").and_then(|s| s.split_once('/')) {
            let origin = format!("https://{base}");
            let parts: Vec<&str> = rest.split('/').collect();
            // Gitea / Forgejo / Codeberg: /owner/repo/pulls/<id>
            if parts.len() >= 4 && parts[2] == "pulls" && (lower.contains("gitea") || lower.contains("codeberg") || lower.contains("forgejo")) {
                let api = format!("{origin}/api/v1/repos/{}/{}/pulls/{}", parts[0], parts[1], parts[3]);
                let mut req = agent.get(&api).set("User-Agent", "taskmaster-daemon");
                if let Some(host) = saved.iter().find(|h| h.kind == crate::hosts::Kind::Gitea && h.base == origin) {
                    req = req.set("Authorization", &format!("token {}", host.token));
                }
                let val: serde_json::Value = req.call()?.into_json()?;
                return Ok(serde_json::json!({
                    "forge": "gitea",
                    "number": val["number"],
                    "title": val["title"],
                    "state": val["state"],
                    "url": val["html_url"],
                    "head": val["head"]["ref"],
                    "base": val["base"]["ref"],
                    "body": val["body"],
                }));
            }
        }
        anyhow::bail!("unsupported non-GitHub PR URL (or missing host token in hosts.json): {trimmed}")
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tm_core::PagePlan;

    #[test]
    fn attributes_ci_failures_and_pr_comments_to_owning_pages() {
        let plan = Plan {
            pages: vec![
                PagePlan { id: "cart".into(), owned_glob: "src/cart/**".into(), ..Default::default() },
                PagePlan { id: "auth".into(), owned_glob: "src/auth/**".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let checks = vec![
            CiCheck {
                name: "typecheck".into(),
                state: "FAILURE".into(),
                url: None,
                log_excerpt: Some("src/cart/total.ts(14,3): error TS2322: Type mismatch".into()),
            },
            CiCheck {
                name: "lint".into(),
                state: "SUCCESS".into(),
                url: None,
                log_excerpt: None,
            },
        ];
        let comments = vec![PrReviewComment {
            id: "c1".into(),
            author: "reviewer".into(),
            path: "src/auth/login.ts".into(),
            line: Some(42),
            body: "Check token expiry before redirecting.".into(),
        }];

        let notes = attribute_pr_feedback(&plan, &checks, &comments);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].target, "page:cart");
        assert!(notes[0].text.contains("TS2322"));
        assert_eq!(notes[1].target, "page:auth");
        assert!(notes[1].text.contains("src/auth/login.ts:42"));
    }
}
