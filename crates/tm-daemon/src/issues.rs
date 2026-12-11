//! Issue trackers (GitHub, GitLab, Linear, Jira) & per-run Issue/PR link persistence.
//!
//! Parses issue URLs and keys, connects Linear (GraphQL) & Jira (REST v3) alongside
//! GitHub/GitLab, lists & reads issues with comments, formats structured fix prompts,
//! and persists linked Issues, stacked Pull Requests, and PR review guides per run.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueHost {
    GitHub,
    GitLab,
    Linear,
    Jira,
}

impl IssueHost {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Linear => "linear",
            Self::Jira => "jira",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRef {
    pub host: IssueHost,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub author: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSummary {
    pub key: String,
    pub host: IssueHost,
    pub title: String,
    pub state: String,
    pub url: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDetails {
    pub issue: IssueRef,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<IssueComment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_prs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LinearConfig {
    pub api_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct JiraConfig {
    pub base_url: String,
    pub email: String,
    pub api_token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackerStore {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linear: Option<LinearConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jira: Option<JiraConfig>,
}

pub fn tracker_store_path() -> PathBuf {
    std::env::var_os("TASKMASTER_ISSUE_TRACKERS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            home.join(".taskmaster").join("issue_trackers.json")
        })
}

pub fn load_trackers() -> TrackerStore {
    let mut store: TrackerStore = fs::read_to_string(tracker_store_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if store.linear.is_none()
        && let Ok(key) = std::env::var("LINEAR_API_KEY")
        && !key.trim().is_empty()
    {
        store.linear = Some(LinearConfig { api_key: key.trim().to_string() });
    }
    if store.jira.is_none()
        && let (Ok(base), Ok(email), Ok(tok)) = (
            std::env::var("JIRA_BASE_URL"),
            std::env::var("JIRA_EMAIL"),
            std::env::var("JIRA_API_TOKEN"),
        )
        && !base.trim().is_empty()
        && !tok.trim().is_empty()
    {
        store.jira = Some(JiraConfig {
            base_url: base.trim().trim_end_matches('/').to_string(),
            email: email.trim().to_string(),
            api_token: tok.trim().to_string(),
        });
    }
    store
}

pub fn save_trackers(store: &TrackerStore) -> anyhow::Result<()> {
    let path = tracker_store_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(store)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        f.write_all(&data)?;
    }
    #[cfg(not(unix))]
    fs::write(&path, &data)?;
    Ok(())
}

pub fn trackers_status(project: &Path) -> Value {
    let store = load_trackers();
    let has_gh_remote = crate::git::remotes(project).ok().is_some_and(|r| !r.is_empty());
    json!({
        "linear": {
            "connected": store.linear.as_ref().is_some_and(|l| !l.api_key.trim().is_empty()),
        },
        "jira": {
            "connected": store.jira.as_ref().is_some_and(|j| !j.base_url.trim().is_empty() && !j.api_token.trim().is_empty()),
            "base_url": store.jira.as_ref().map(|j| j.base_url.clone()),
            "email": store.jira.as_ref().map(|j| j.email.clone()),
        },
        "github": { "available": has_gh_remote },
    })
}

/// Parse GitHub, GitLab, Linear, or Jira issue URLs (or bare tracker keys when requested).
pub fn parse_issue_url(raw: &str) -> anyhow::Result<IssueRef> {
    let url = raw.trim();
    if let Some(without_scheme) = url.strip_prefix("https://") {
        let clean = without_scheme.split(['?', '#']).next().unwrap_or(without_scheme).trim_end_matches('/');
        let parts: Vec<&str> = clean.split('/').collect();
        if parts.len() >= 5 && parts[0].eq_ignore_ascii_case("github.com") && parts[3] == "issues" {
            let number: u64 = parts[4].parse().map_err(|_| anyhow::anyhow!("invalid GitHub issue number"))?;
            return Ok(IssueRef {
                host: IssueHost::GitHub,
                owner: parts[1].to_string(),
                repo: parts[2].to_string(),
                number,
                key: Some(format!("#{number}")),
                url: url.to_string(),
            });
        }
        if parts.len() >= 6
            && parts[0].to_ascii_lowercase().contains("gitlab")
            && let Some(dash_idx) = parts.iter().position(|p| *p == "-")
            && parts.get(dash_idx + 1) == Some(&"issues")
            && let Some(num_s) = parts.get(dash_idx + 2)
            && dash_idx >= 3
        {
            let number: u64 = num_s.parse().map_err(|_| anyhow::anyhow!("invalid GitLab issue number"))?;
            let owner = parts[1..dash_idx - 1].join("/");
            let repo = parts[dash_idx - 1].to_string();
            return Ok(IssueRef {
                host: IssueHost::GitLab,
                owner,
                repo,
                number,
                key: Some(format!("#{number}")),
                url: url.to_string(),
            });
        }
        // Linear: https://linear.app/<workspace>/issue/<TEAM-123>[/slug]
        if parts.len() >= 4 && parts[0].eq_ignore_ascii_case("linear.app") && parts[2] == "issue" {
            let key = parts[3].to_ascii_uppercase();
            let num = key.split('-').nth(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            return Ok(IssueRef {
                host: IssueHost::Linear,
                owner: parts[1].to_string(),
                repo: "linear".into(),
                number: num,
                key: Some(key),
                url: url.to_string(),
            });
        }
        // Jira: https://<host>/browse/PROJ-123
        if parts.len() >= 3 && parts[1] == "browse" && is_issue_key(parts[2]) {
            let key = parts[2].to_ascii_uppercase();
            let proj = key.split('-').next().unwrap_or("JIRA").to_string();
            let num = key.split('-').nth(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            return Ok(IssueRef {
                host: IssueHost::Jira,
                owner: parts[0].to_string(),
                repo: proj,
                number: num,
                key: Some(key),
                url: url.to_string(),
            });
        }
    }
    if is_issue_key(url) {
        let store = load_trackers();
        let key = url.to_ascii_uppercase();
        let num = key.split('-').nth(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        if store.linear.is_some() {
            return Ok(IssueRef {
                host: IssueHost::Linear,
                owner: "linear".into(),
                repo: key.split('-').next().unwrap_or("LINEAR").to_string(),
                number: num,
                key: Some(key.clone()),
                url: format!("https://linear.app/issue/{key}"),
            });
        }
        if let Some(jira) = store.jira {
            return Ok(IssueRef {
                host: IssueHost::Jira,
                owner: jira.base_url.trim_start_matches("https://").to_string(),
                repo: key.split('-').next().unwrap_or("JIRA").to_string(),
                number: num,
                key: Some(key.clone()),
                url: format!("{}/browse/{key}", jira.base_url.trim_end_matches('/')),
            });
        }
    }
    anyhow::bail!("unsupported issue URL or key (expected GitHub, GitLab, Linear, or Jira)")
}

pub fn is_issue_key(raw: &str) -> bool {
    let Some((prefix, num)) = raw.trim().split_once('-') else {
        return false;
    };
    !prefix.is_empty()
        && prefix.len() <= 12
        && prefix.chars().all(|c| c.is_ascii_alphanumeric())
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
}

/// Format an [`IssueDetails`] into a clean Taskmaster run prompt.
pub fn issue_to_prompt(details: &IssueDetails) -> String {
    let label = details
        .issue
        .key
        .as_deref()
        .filter(|k| !k.starts_with('#'))
        .map(|k| format!("{k}:"))
        .unwrap_or_else(|| format!("#{}:", details.issue.number));
    let mut out = format!(
        "Resolve issue {label} {}\nSource: {}\n",
        details.title.trim(),
        details.issue.url
    );
    if !details.labels.is_empty() {
        out.push_str(&format!("Labels: {}\n", details.labels.join(", ")));
    }
    if !details.body.trim().is_empty() {
        out.push_str("\nIssue description:\n");
        out.push_str(details.body.trim());
        out.push('\n');
    }
    if !details.comments.is_empty() {
        out.push_str("\nRecent comments:\n");
        for c in details.comments.iter().take(5) {
            out.push_str(&format!("- @{}: {}\n", c.author, c.body.trim()));
        }
    }
    out.push_str("\nAdd a regression test that reproduces the issue before verifying the fix.\n");
    out
}

/// PR body line linking back to the originating issue.
pub fn closing_link(issue: &IssueRef) -> String {
    match (&issue.host, &issue.key) {
        (IssueHost::Linear | IssueHost::Jira, Some(k)) => format!("Fixes {k} ({})", issue.url),
        _ => format!("Closes #{} ({})", issue.number, issue.url),
    }
}

fn jira_auth_header(cfg: &JiraConfig) -> String {
    if cfg.email.trim().is_empty() {
        format!("Bearer {}", cfg.api_token.trim())
    } else {
        let token = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", cfg.email.trim(), cfg.api_token.trim()));
        format!("Basic {token}")
    }
}

fn extract_jira_adf_text(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    let mut out = String::new();
    fn walk(node: &Value, out: &mut String) {
        if let Some(t) = node.get("text").and_then(Value::as_str) {
            out.push_str(t);
        }
        if let Some(arr) = node.get("content").and_then(Value::as_array) {
            for child in arr {
                walk(child, out);
            }
            if node.get("type").and_then(Value::as_str) == Some("paragraph") {
                out.push('\n');
            }
        }
    }
    walk(val, &mut out);
    out.trim().to_string()
}

/// Fetch issue details from GitHub, GitLab, Linear, or Jira.
pub async fn fetch_issue(raw_url: &str) -> anyhow::Result<IssueDetails> {
    let issue = parse_issue_url(raw_url)?;
    let store = load_trackers();
    match issue.host {
        IssueHost::Linear => {
            let cfg = store
                .linear
                .filter(|l| !l.api_key.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("Linear is not connected (configure LINEAR_API_KEY or Reviews -> Trackers)"))?;
            let id_key = issue.key.clone().unwrap_or_default();
            let query = json!({
                "query": r#"query IssueById($id: String!) {
                    issue(id: $id) {
                        identifier title description url
                        state { name }
                        assignee { name }
                        labels { nodes { name } }
                        comments(first: 10) { nodes { body createdAt user { name } } }
                        attachments { nodes { url } }
                    }
                }"#,
                "variables": { "id": id_key }
            });
            let api_key = cfg.api_key.clone();
            let val: Value = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
                let resp = agent
                    .post("https://api.linear.app/graphql")
                    .set("Authorization", &api_key)
                    .set("Content-Type", "application/json")
                    .send_json(query)?;
                Ok(resp.into_json()?)
            })
            .await??;
            let node = &val["data"]["issue"];
            if node.is_null() {
                anyhow::bail!("Linear issue not found");
            }
            let labels = node["labels"]["nodes"]
                .as_array()
                .map(|a| a.iter().filter_map(|l| l["name"].as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let comments = node["comments"]["nodes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| IssueComment {
                            author: c["user"]["name"].as_str().unwrap_or("user").to_string(),
                            body: c["body"].as_str().unwrap_or("").to_string(),
                            created_at: c["createdAt"].as_str().map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let linked_prs = node["attachments"]["nodes"]
                .as_array()
                .map(|a| a.iter().filter_map(|n| n["url"].as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let mut enriched = issue;
            if let Some(u) = node["url"].as_str() {
                enriched.url = u.to_string();
            }
            if let Some(k) = node["identifier"].as_str() {
                enriched.key = Some(k.to_string());
            }
            Ok(IssueDetails {
                issue: enriched,
                title: node["title"].as_str().unwrap_or("Linear issue").to_string(),
                body: node["description"].as_str().unwrap_or("").to_string(),
                labels,
                state: node["state"]["name"].as_str().map(str::to_string),
                assignee: node["assignee"]["name"].as_str().map(str::to_string),
                comments,
                linked_prs,
            })
        }
        IssueHost::Jira => {
            let cfg = store
                .jira
                .filter(|j| !j.base_url.trim().is_empty() && !j.api_token.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("Jira is not connected (configure JIRA_BASE_URL/JIRA_API_TOKEN or Reviews -> Trackers)"))?;
            let key = issue.key.clone().unwrap_or_default();
            let url = format!("{}/rest/api/3/issue/{key}", cfg.base_url.trim_end_matches('/'));
            let auth = jira_auth_header(&cfg);
            let val: Value = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
                let resp = agent
                    .get(&url)
                    .set("Authorization", &auth)
                    .set("Accept", "application/json")
                    .call()?;
                Ok(resp.into_json()?)
            })
            .await??;
            let fields = &val["fields"];
            let labels = fields["labels"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let comments = fields["comment"]["comments"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| IssueComment {
                            author: c["author"]["displayName"].as_str().unwrap_or("user").to_string(),
                            body: extract_jira_adf_text(&c["body"]),
                            created_at: c["created"].as_str().map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(IssueDetails {
                issue,
                title: fields["summary"].as_str().unwrap_or("Jira issue").to_string(),
                body: extract_jira_adf_text(&fields["description"]),
                labels,
                state: fields["status"]["name"].as_str().map(str::to_string),
                assignee: fields["assignee"]["displayName"].as_str().map(str::to_string),
                comments,
                linked_prs: Vec::new(),
            })
        }
        IssueHost::GitHub | IssueHost::GitLab => {
            let api_url = match issue.host {
                IssueHost::GitHub => format!(
                    "https://api.github.com/repos/{}/{}/issues/{}",
                    issue.owner, issue.repo, issue.number
                ),
                IssueHost::GitLab => {
                    let encoded = format!("{}%2F{}", issue.owner.replace('/', "%2F"), issue.repo);
                    format!("https://gitlab.com/api/v4/projects/{encoded}/issues/{}", issue.number)
                }
                _ => unreachable!(),
            };
            let val: Value = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
                let resp = agent
                    .get(&api_url)
                    .set("User-Agent", "taskmaster-daemon")
                    .call()
                    .map_err(|err| match err {
                        ureq::Error::Status(code, _) => anyhow::anyhow!("could not fetch issue (HTTP {code})"),
                        ureq::Error::Transport(t) => anyhow::anyhow!("could not fetch issue: {t}"),
                    })?;
                Ok(resp.into_json()?)
            })
            .await??;
            let title = val["title"].as_str().unwrap_or("Untitled issue").to_string();
            let body = val["body"]
                .as_str()
                .or_else(|| val["description"].as_str())
                .unwrap_or("")
                .to_string();
            let labels = val["labels"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|l| l.as_str().or_else(|| l["name"].as_str()).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Ok(IssueDetails {
                issue,
                title,
                body,
                labels,
                state: val["state"].as_str().map(str::to_string),
                assignee: val["assignee"]["login"].as_str().map(str::to_string),
                comments: Vec::new(),
                linked_prs: Vec::new(),
            })
        }
    }
}

/// List issues across configured trackers (`linear`, `jira`, `github`) newest updated first.
pub async fn list_issues(
    project: &Path,
    tracker: Option<&str>,
    state: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> anyhow::Result<Vec<IssueSummary>> {
    let limit = limit.clamp(1, 50);
    let store = load_trackers();
    let chosen = tracker.map(str::to_ascii_lowercase).unwrap_or_else(|| {
        if store.linear.is_some() {
            "linear".into()
        } else if store.jira.is_some() {
            "jira".into()
        } else {
            "github".into()
        }
    });
    match chosen.as_str() {
        "linear" => {
            let cfg = store
                .linear
                .ok_or_else(|| anyhow::anyhow!("Linear is not connected"))?;
            let state_type = match state.unwrap_or("open") {
                "closed" => Some("completed"),
                "open" => Some("started"),
                _ => None,
            };
            let gql = json!({
                "query": r#"query ListIssues($first: Int!, $filter: IssueFilter) {
                    issues(first: $first, orderBy: updatedAt, filter: $filter) {
                        nodes {
                            identifier title url updatedAt
                            state { name type }
                            assignee { name }
                            labels { nodes { name } }
                        }
                    }
                }"#,
                "variables": {
                    "first": limit,
                    "filter": match (state_type, query.filter(|q| !q.trim().is_empty())) {
                        (Some(st), Some(q)) => json!({ "state": { "type": { "eq": st } }, "title": { "containsIgnoreCase": q } }),
                        (Some(st), None) => json!({ "state": { "type": { "eq": st } } }),
                        (None, Some(q)) => json!({ "title": { "containsIgnoreCase": q } }),
                        (None, None) => Value::Null,
                    }
                }
            });
            let key = cfg.api_key.clone();
            let val: Value = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
                let resp = agent
                    .post("https://api.linear.app/graphql")
                    .set("Authorization", &key)
                    .set("Content-Type", "application/json")
                    .send_json(gql)?;
                Ok(resp.into_json()?)
            })
            .await??;
            Ok(val["data"]["issues"]["nodes"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|n| IssueSummary {
                            key: n["identifier"].as_str().unwrap_or("").to_string(),
                            host: IssueHost::Linear,
                            title: n["title"].as_str().unwrap_or("").to_string(),
                            state: n["state"]["name"].as_str().unwrap_or("open").to_string(),
                            url: n["url"].as_str().unwrap_or("").to_string(),
                            labels: n["labels"]["nodes"]
                                .as_array()
                                .map(|a| a.iter().filter_map(|l| l["name"].as_str().map(str::to_string)).collect())
                                .unwrap_or_default(),
                            assignee: n["assignee"]["name"].as_str().map(str::to_string),
                            updated_at: n["updatedAt"].as_str().map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
        "jira" => {
            let cfg = store.jira.ok_or_else(|| anyhow::anyhow!("Jira is not connected"))?;
            let jql = match (state.unwrap_or("open"), query.filter(|q| !q.trim().is_empty())) {
                ("closed", Some(q)) => format!("statusCategory = Done AND summary ~ \"{}\" ORDER BY updated DESC", q.replace('"', "")),
                ("open", Some(q)) => format!("statusCategory != Done AND summary ~ \"{}\" ORDER BY updated DESC", q.replace('"', "")),
                ("closed", None) => "statusCategory = Done ORDER BY updated DESC".into(),
                ("open", None) => "statusCategory != Done ORDER BY updated DESC".into(),
                _ => "ORDER BY updated DESC".into(),
            };
            let url = format!("{}/rest/api/3/search/jql", cfg.base_url.trim_end_matches('/'));
            let base = cfg.base_url.trim_end_matches('/').to_string();
            let auth = jira_auth_header(&cfg);
            let val: Value = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
                let resp = agent
                    .post(&url)
                    .set("Authorization", &auth)
                    .set("Content-Type", "application/json")
                    .send_json(json!({ "jql": jql, "maxResults": limit, "fields": ["summary", "status", "assignee", "labels", "updated"] }))?;
                Ok(resp.into_json()?)
            })
            .await??;
            Ok(val["issues"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|n| {
                            let k = n["key"].as_str().unwrap_or("").to_string();
                            IssueSummary {
                                url: format!("{base}/browse/{k}"),
                                key: k,
                                host: IssueHost::Jira,
                                title: n["fields"]["summary"].as_str().unwrap_or("").to_string(),
                                state: n["fields"]["status"]["name"].as_str().unwrap_or("open").to_string(),
                                labels: n["fields"]["labels"]
                                    .as_array()
                                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                                    .unwrap_or_default(),
                                assignee: n["fields"]["assignee"]["displayName"].as_str().map(str::to_string),
                                updated_at: n["fields"]["updated"].as_str().map(str::to_string),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
        _ => {
            let root = project.to_path_buf();
            let gh_state = match state.unwrap_or("open") {
                "closed" => "closed",
                "all" => "all",
                _ => "open",
            };
            let mut args = vec![
                "issue".into(),
                "list".into(),
                "--state".into(),
                gh_state.into(),
                "--limit".into(),
                limit.to_string(),
                "--json".into(),
                "number,title,state,url,labels,assignees,updatedAt".into(),
            ];
            if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
                args.extend(["--search".into(), q.to_string()]);
            }
            let out = tokio::process::Command::new("gh")
                .args(&args)
                .current_dir(&root)
                .output()
                .await?;
            if !out.status.success() {
                anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
            }
            let arr: Vec<Value> = serde_json::from_slice(&out.stdout)?;
            Ok(arr
                .into_iter()
                .map(|n| IssueSummary {
                    key: format!("#{}", n["number"].as_u64().unwrap_or(0)),
                    host: IssueHost::GitHub,
                    title: n["title"].as_str().unwrap_or("").to_string(),
                    state: n["state"].as_str().unwrap_or("OPEN").to_string(),
                    url: n["url"].as_str().unwrap_or("").to_string(),
                    labels: n["labels"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|l| l["name"].as_str().map(str::to_string)).collect())
                        .unwrap_or_default(),
                    assignee: n["assignees"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|u| u["login"].as_str())
                        .map(str::to_string),
                    updated_at: n["updatedAt"].as_str().map(str::to_string),
                })
                .collect())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedIssue {
    pub url: String,
    pub key: String,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedPullRequest {
    pub url: String,
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default)]
    pub stack_order: usize,
    #[serde(default)]
    pub watching: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrGuideRecord {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    pub summary: String,
    pub layers: Value,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkedRun {
    pub run_id: String,
    #[serde(default = "default_relation")]
    pub relation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

fn default_relation() -> String {
    "relates_to".into()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunLinks {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<LinkedIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<LinkedPullRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pr_guides: Vec<PrGuideRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<LinkedRun>,
}

fn links_path(project: &Path, run: &str) -> PathBuf {
    crate::run_directory(project, run).join("links.json")
}

pub fn load_links(project: &Path, run: &str) -> RunLinks {
    fs::read_to_string(links_path(project, run))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_links(project: &Path, run: &str, links: &RunLinks) -> anyhow::Result<()> {
    let path = links_path(project, run);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, serde_json::to_vec_pretty(links)?)?;
    Ok(())
}

pub fn link_run_to_run(project: &Path, run: &str, linked: LinkedRun) -> anyhow::Result<RunLinks> {
    let mut links = load_links(project, run);
    links.runs.retain(|r| r.run_id != linked.run_id);
    links.runs.push(linked);
    save_links(project, run, &links)?;
    Ok(links)
}

pub fn unlink_run_from_run(project: &Path, run: &str, target_run: &str) -> anyhow::Result<(bool, RunLinks)> {
    let mut links = load_links(project, run);
    let before = links.runs.len();
    links.runs.retain(|r| r.run_id != target_run);
    let removed = links.runs.len() != before;
    if removed {
        save_links(project, run, &links)?;
    }
    Ok((removed, links))
}

pub fn link_issue_to_run(project: &Path, run: &str, issue: LinkedIssue) -> anyhow::Result<RunLinks> {
    let mut links = load_links(project, run);
    links.issues.retain(|i| i.url != issue.url && i.key != issue.key);
    links.issues.push(issue);
    save_links(project, run, &links)?;
    Ok(links)
}

pub fn unlink_issue_from_run(project: &Path, run: &str, url_or_key: &str) -> anyhow::Result<(bool, RunLinks)> {
    let mut links = load_links(project, run);
    let before = links.issues.len();
    links.issues.retain(|i| i.url != url_or_key && !i.key.eq_ignore_ascii_case(url_or_key));
    let removed = links.issues.len() != before;
    if removed {
        save_links(project, run, &links)?;
    }
    Ok((removed, links))
}

pub fn link_pr_to_run(project: &Path, run: &str, pr: LinkedPullRequest) -> anyhow::Result<RunLinks> {
    let mut links = load_links(project, run);
    if let Some(existing) = links.pull_requests.iter_mut().find(|p| p.url == pr.url || (p.number > 0 && p.number == pr.number)) {
        *existing = pr;
    } else {
        let mut next = pr;
        next.stack_order = links.pull_requests.len();
        links.pull_requests.push(next);
    }
    save_links(project, run, &links)?;
    Ok(links)
}

pub fn unlink_pr_from_run(project: &Path, run: &str, url_or_num: &str) -> anyhow::Result<(bool, RunLinks)> {
    let mut links = load_links(project, run);
    let num = url_or_num.parse::<u64>().ok();
    let before = links.pull_requests.len();
    links
        .pull_requests
        .retain(|p| p.url != url_or_num && num.is_none_or(|n| p.number != n));
    let removed = links.pull_requests.len() != before;
    if removed {
        save_links(project, run, &links)?;
    }
    Ok((removed, links))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_gitlab_linear_and_jira_issues_and_persists_run_links() {
        let gh = parse_issue_url("https://github.com/acme/widget/issues/42#issuecomment-1").unwrap();
        assert_eq!(gh.host, IssueHost::GitHub);
        assert_eq!((gh.owner.as_str(), gh.repo.as_str(), gh.number), ("acme", "widget", 42));
        assert_eq!(closing_link(&gh), "Closes #42 (https://github.com/acme/widget/issues/42#issuecomment-1)");

        let gl = parse_issue_url("https://gitlab.com/org/sub/app/-/issues/19").unwrap();
        assert_eq!(gl.host, IssueHost::GitLab);
        assert_eq!((gl.owner.as_str(), gl.repo.as_str(), gl.number), ("org/sub", "app", 19));

        let lin = parse_issue_url("https://linear.app/acme/issue/ENG-123/fix-login").unwrap();
        assert_eq!(lin.host, IssueHost::Linear);
        assert_eq!(lin.key.as_deref(), Some("ENG-123"));
        assert!(closing_link(&lin).contains("Fixes ENG-123"));

        let jira = parse_issue_url("https://acme.atlassian.net/browse/CORE-99").unwrap();
        assert_eq!(jira.host, IssueHost::Jira);
        assert_eq!(jira.key.as_deref(), Some("CORE-99"));

        let dir = std::env::temp_dir().join(format!("tm-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let links = link_issue_to_run(
            &dir,
            "run-1",
            LinkedIssue {
                url: lin.url.clone(),
                key: "ENG-123".into(),
                host: "linear".into(),
                title: Some("Fix login".into()),
                state: Some("In Progress".into()),
            },
        )
        .unwrap();
        assert_eq!(links.issues.len(), 1);
        let (removed, after) = unlink_issue_from_run(&dir, "run-1", "ENG-123").unwrap();
        assert!(removed);
        assert!(after.issues.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
