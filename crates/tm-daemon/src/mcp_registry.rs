//! Official MCP Registry client (`registry.modelcontextprotocol.io/v0.1`)
//! and curated 2025/2026 developer MCP presets & starter stacks.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Context;
use serde::Serialize;
use serde_json::Value;

const REGISTRY_BASE: &str = "https://registry.modelcontextprotocol.io/v0.1/servers";

#[derive(Debug, Clone, Serialize)]
pub struct CuratedMcpPreset {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<&'static str>,
    pub args: &'static [&'static str],
    pub oauth_supported: bool,
    pub oauth_scopes: &'static [&'static str],
    pub secret_env_keys: &'static [&'static str],
    pub default_roles: &'static [&'static str],
    pub lazy_recommended: bool,
    pub pooled_recommended: bool,
    pub official: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpStarterPack {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub preset_ids: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize)]
pub struct RegistryServerEntry {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
    pub website_url: Option<String>,
    pub registry_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegistrySearchResult {
    pub query: String,
    pub servers: Vec<RegistryServerEntry>,
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Curated 2025/2026 official & high-signal developer MCP presets ready for 1-click install.
pub fn curated_presets() -> Vec<CuratedMcpPreset> {
    vec![
        CuratedMcpPreset {
            id: "t3-code",
            title: "T3 Code",
            category: "Code & PRs",
            description: "Native T3 Code MCP bridge: craft engineering prompts, launch coding threads, read progress, and target linked Oracle/VMware/remote environments.",
            transport: "http",
            url: Some("http://127.0.0.1:3773/mcp"),
            command: None,
            args: &[],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &["T3_ACP_MCP_AUTHORIZATION"],
            default_roles: &["planner", "master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://t3.codes"),
        },
        CuratedMcpPreset {
            id: "context7",
            title: "Context7 Docs",
            category: "Docs",
            description: "Live, versioned library and framework documentation injected with tiny context cost.",
            transport: "http",
            url: Some("https://mcp.context7.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "master", "worker", "mid"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://context7.com"),
        },
        CuratedMcpPreset {
            id: "playwright",
            title: "Playwright MCP",
            category: "Browser",
            description: "Accessibility-tree browser automation, E2E flow verification, and network/DOM inspection.",
            transport: "stdio",
            url: None,
            command: Some("npx"),
            args: &["-y", "@playwright/mcp@latest"],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["worker", "verifier"],
            lazy_recommended: true,
            pooled_recommended: true,
            official: true,
            docs_url: Some("https://github.com/microsoft/playwright-mcp"),
        },
        CuratedMcpPreset {
            id: "chrome-devtools",
            title: "Chrome DevTools MCP",
            category: "Browser",
            description: "Live Chrome DevTools Protocol inspection for console logs, layout perf, and network debugging.",
            transport: "stdio",
            url: None,
            command: Some("npx"),
            args: &["-y", "chrome-devtools-mcp@latest"],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["worker", "verifier"],
            lazy_recommended: true,
            pooled_recommended: true,
            official: true,
            docs_url: Some("https://github.com/ChromeDevTools/chrome-devtools-mcp"),
        },
        CuratedMcpPreset {
            id: "github",
            title: "GitHub Official",
            category: "Code & PRs",
            description: "Official remote GitHub MCP for PR reviews, issues, code search, and workflow runs.",
            transport: "http",
            url: Some("https://api.githubcopilot.com/mcp/"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["repo", "read:user"],
            secret_env_keys: &["GITHUB_PERSONAL_ACCESS_TOKEN"],
            default_roles: &["planner", "master", "worker", "reviewer"],
            lazy_recommended: true,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://github.com/github/github-mcp-server"),
        },
        CuratedMcpPreset {
            id: "linear",
            title: "Linear",
            category: "Planning",
            description: "Fetch sprint issues, acceptance criteria, and update Linear ticket states via OAuth.",
            transport: "http",
            url: Some("https://mcp.linear.app/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["read", "write"],
            secret_env_keys: &[],
            default_roles: &["planner", "master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://linear.app/docs/mcp"),
        },
        CuratedMcpPreset {
            id: "sentry",
            title: "Sentry",
            category: "Observability",
            description: "Pull stack traces, error groups, and release regressions directly into run triage.",
            transport: "http",
            url: Some("https://mcp.sentry.dev/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["org:read", "project:read", "event:read"],
            secret_env_keys: &[],
            default_roles: &["planner", "worker", "reviewer"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://docs.sentry.io/product/sentry-mcp/"),
        },
        CuratedMcpPreset {
            id: "figma",
            title: "Figma",
            category: "Design",
            description: "Read Figma frames, spacing tokens, typography, and component structure directly in builds.",
            transport: "http",
            url: Some("https://mcp.figma.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["file_content:read"],
            secret_env_keys: &[],
            default_roles: &["planner", "master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://help.figma.com"),
        },
        CuratedMcpPreset {
            id: "cloudflare",
            title: "Cloudflare",
            category: "Deploy & Edge",
            description: "Inspect Cloudflare Docs, Workers, Pages, KV, R2, and D1 bindings via official MCP.",
            transport: "http",
            url: Some("https://docs.mcp.cloudflare.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "worker"],
            lazy_recommended: true,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://developers.cloudflare.com/agents/model-context-protocol/"),
        },
        CuratedMcpPreset {
            id: "vercel",
            title: "Vercel",
            category: "Deploy & Edge",
            description: "Check Vercel preview deployments, build error logs, domains, and project config.",
            transport: "http",
            url: Some("https://mcp.vercel.com"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://vercel.com/docs/mcp/vercel-mcp"),
        },
        CuratedMcpPreset {
            id: "neon",
            title: "Neon Postgres",
            category: "Database",
            description: "Create ephemeral Neon database branches, inspect schemas, and test migrations safely.",
            transport: "http",
            url: Some("https://mcp.neon.tech/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://neon.tech/docs/ai/neon-mcp-server"),
        },
        CuratedMcpPreset {
            id: "supabase",
            title: "Supabase",
            category: "Database",
            description: "Inspect tables, Edge Functions, Postgres RLS policies, and migration SQL via OAuth.",
            transport: "http",
            url: Some("https://mcp.supabase.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "worker"],
            lazy_recommended: true,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://supabase.com/docs/guides/getting-started/mcp"),
        },
        CuratedMcpPreset {
            id: "stripe",
            title: "Stripe",
            category: "Payments",
            description: "Test checkout flows, inspect webhook events, and read Stripe billing schemas safely.",
            transport: "http",
            url: Some("https://mcp.stripe.com"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://docs.stripe.com/mcp"),
        },
        CuratedMcpPreset {
            id: "sequential-thinking",
            title: "Sequential Thinking",
            category: "Reasoning",
            description: "Structured hypothesis decomposition for tricky architecture planning and debugging.",
            transport: "stdio",
            url: None,
            command: Some("npx"),
            args: &["-y", "@modelcontextprotocol/server-sequential-thinking"],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["planner", "master"],
            lazy_recommended: false,
            pooled_recommended: true,
            official: true,
            docs_url: Some("https://github.com/modelcontextprotocol/servers"),
        },
        CuratedMcpPreset {
            id: "ast-grep",
            title: "ast-grep Structural Search",
            category: "Code Intelligence",
            description: "AST-aware code pattern search and structural refactoring across repositories.",
            transport: "stdio",
            url: None,
            command: Some("uvx"),
            args: &["ast-grep-mcp"],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["master", "worker", "reviewer"],
            lazy_recommended: false,
            pooled_recommended: true,
            official: false,
            docs_url: Some("https://github.com/ast-grep/ast-grep-mcp"),
        },
        CuratedMcpPreset {
            id: "x-reads",
            title: "X Public Reads",
            category: "Social & News",
            description: "Search public X posts, trends, counts, and news threads for research & watches.",
            transport: "http",
            url: Some("https://mcp.x.com/public"),
            command: None,
            args: &[],
            oauth_supported: false,
            oauth_scopes: &[],
            secret_env_keys: &["X_BEARER_TOKEN"],
            default_roles: &["master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://developer.x.com"),
        },
        CuratedMcpPreset {
            id: "x-account",
            title: "X Account",
            category: "Social & News",
            description: "Read own timeline, mentions & DMs; posting/DM actions are strictly draft-gated.",
            transport: "http",
            url: Some("https://mcp.x.com/account"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["tweet.read", "tweet.write", "users.read", "dm.read", "dm.write"],
            secret_env_keys: &[],
            default_roles: &["master"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://developer.x.com"),
        },
        CuratedMcpPreset {
            id: "gmail",
            title: "Gmail",
            category: "Productivity",
            description: "Search threads and summarize mail; send/reply/forward actions stay draft-gated.",
            transport: "http",
            url: Some("https://mcp.google.com/gmail"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["https://www.googleapis.com/auth/gmail.readonly"],
            secret_env_keys: &[],
            default_roles: &["master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://developers.google.com/gmail"),
        },
        CuratedMcpPreset {
            id: "google-docs",
            title: "Google Docs & Drive",
            category: "Docs",
            description: "List, read, and export Docs & Drive files; create/edit/share stay draft-gated.",
            transport: "http",
            url: Some("https://mcp.google.com/drive"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["https://www.googleapis.com/auth/drive.readonly"],
            secret_env_keys: &[],
            default_roles: &["master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://developers.google.com/drive"),
        },
        CuratedMcpPreset {
            id: "notion",
            title: "Notion",
            category: "Docs",
            description: "Search and read workspace pages & databases; writes are draft-gated.",
            transport: "http",
            url: Some("https://mcp.notion.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &[],
            default_roles: &["master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://developers.notion.com"),
        },
        CuratedMcpPreset {
            id: "render",
            title: "Render",
            category: "Deploy",
            description: "Inspect service status, logs, and deploy history; deploys/scaling are draft-gated.",
            transport: "http",
            url: Some("https://mcp.render.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &[],
            secret_env_keys: &["RENDER_API_KEY"],
            default_roles: &["master", "worker"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: true,
            docs_url: Some("https://render.com/docs/mcp-server"),
        },
        CuratedMcpPreset {
            id: "google-calendar",
            title: "Google Calendar",
            category: "Productivity",
            description: "Read daily agenda & free/busy slots; event creation & invites are draft-gated.",
            transport: "http",
            url: Some("https://mcp.google.com/calendar"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["https://www.googleapis.com/auth/calendar.readonly"],
            secret_env_keys: &[],
            default_roles: &["master"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://developers.google.com/calendar"),
        },
        CuratedMcpPreset {
            id: "slack",
            title: "Slack",
            category: "Productivity",
            description: "Read channels and search threads; posting/replying/reacting are draft-gated.",
            transport: "http",
            url: Some("https://mcp.slack.com/mcp"),
            command: None,
            args: &[],
            oauth_supported: true,
            oauth_scopes: &["channels:history", "search:read"],
            secret_env_keys: &[],
            default_roles: &["master"],
            lazy_recommended: false,
            pooled_recommended: false,
            official: false,
            docs_url: Some("https://api.slack.com"),
        },
    ]
}

/// Built-in connector tool classifications shipped with Section 4.13 catalog presets.
pub fn preset_tool_classification(server: &str, tool: &str) -> Option<&'static str> {
    let srv = server.trim().to_ascii_lowercase();
    let t = tool.trim().to_ascii_lowercase();
    match srv.as_str() {
        "x-reads" => Some("read"),
        "x-account" => {
            if crate::bot_cards::infer_outbound_by_name(&t) {
                Some("outbound")
            } else if matches!(t.as_str(), "timeline" | "mentions" | "list_dms" | "profile" | "search")
                || t.starts_with("get_")
                || t.starts_with("read_")
                || t.starts_with("list_")
            {
                Some("read")
            } else {
                Some("outbound")
            }
        }
        "gmail" | "google-docs" | "notion" | "google-calendar" | "slack" | "github" | "linear"
        | "render" | "vercel" | "neon" | "supabase" => {
            if crate::bot_cards::infer_outbound_by_name(&t) {
                Some("outbound")
            } else if t.starts_with("get")
                || t.starts_with("list")
                || t.starts_with("read")
                || t.starts_with("search")
                || t.starts_with("query")
                || t.starts_with("inspect")
                || t.starts_with("fetch")
                || t.starts_with("summary")
                || t.starts_with("export")
                || t.starts_with("free")
            {
                Some("read")
            } else {
                Some("outbound")
            }
        }
        "finance-reader" => {
            if crate::bot_cards::infer_outbound_by_name(&t) {
                Some("outbound")
            } else {
                Some("read")
            }
        }
        _ => None,
    }
}

pub fn starter_packs() -> Vec<McpStarterPack> {
    vec![
        McpStarterPack {
            id: "frontend",
            title: "Frontend & UI Stack",
            description: "Live library docs (Context7) + Figma tokens + Playwright UI automation.",
            preset_ids: &["context7", "figma", "playwright"],
        },
        McpStarterPack {
            id: "debug",
            title: "Live Debug & Triage",
            description: "Chrome DevTools DOM/network trace + Sentry errors + Context7 docs.",
            preset_ids: &["chrome-devtools", "sentry", "context7"],
        },
        McpStarterPack {
            id: "fullstack",
            title: "Full-Stack Product Stack",
            description: "Context7 docs + Linear tickets + Supabase/Postgres + Playwright checks.",
            preset_ids: &["context7", "linear", "supabase", "playwright"],
        },
    ]
}

fn clean_server_id(full_name: &str) -> String {
    let raw = full_name.rsplit('/').next().unwrap_or(full_name);
    let out: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c.to_ascii_lowercase() } else { '-' })
        .collect();
    out.trim_matches('-').to_string()
}

pub fn parse_registry_response(query: &str, payload: &Value) -> RegistrySearchResult {
    let mut out = Vec::new();
    let arr = payload["servers"].as_array().cloned().unwrap_or_default();
    for item in arr {
        let srv = if item.get("server").is_some() { &item["server"] } else { &item };
        let Some(name) = srv["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let title = srv["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(name)
            .to_string();
        let description = srv["description"].as_str().unwrap_or_default().to_string();
        let version = srv["version"].as_str().unwrap_or("latest").to_string();
        let website_url = srv["websiteUrl"].as_str().map(str::to_string);

        // Prefer remote Streamable HTTP over package stdio when available.
        let mut transport = String::new();
        let mut url = None;
        let mut command = None;
        let mut args = Vec::new();
        let mut env_keys = Vec::new();
        let mut registry_type = None;

        if let Some(remotes) = srv["remotes"].as_array() {
            for r in remotes {
                let kind = r["type"].as_str().unwrap_or("");
                if matches!(kind, "streamable-http" | "http" | "sse")
                    && let Some(u) = r["url"].as_str().filter(|s| s.starts_with("http"))
                {
                    transport = "http".into();
                    url = Some(u.to_string());
                    registry_type = Some(kind.to_string());
                    break;
                }
            }
        }
        if transport.is_empty()
            && let Some(pkgs) = srv["packages"].as_array()
            && let Some(pkg) = pkgs.first()
        {
            let rtype = pkg["registryType"].as_str().unwrap_or("npm");
            let ident = pkg["identifier"].as_str().unwrap_or("").trim();
            if !ident.is_empty() {
                transport = "stdio".into();
                registry_type = Some(rtype.to_string());
                match rtype {
                    "npm" => {
                        command = Some("npx".into());
                        args = vec!["-y".into(), ident.to_string()];
                    }
                    "pypi" => {
                        command = Some("uvx".into());
                        args = vec![ident.to_string()];
                    }
                    "oci" => {
                        command = Some("docker".into());
                        args = vec!["run".into(), "-i".into(), "--rm".into(), ident.to_string()];
                    }
                    _ => {
                        command = Some(ident.to_string());
                    }
                }
                if let Some(envs) = pkg["environmentVariables"].as_array() {
                    for ev in envs {
                        if let Some(k) = ev["name"].as_str().filter(|s| !s.is_empty()) {
                            env_keys.push(k.to_string());
                        }
                    }
                }
            }
        }
        if transport.is_empty() {
            continue;
        }
        let mut id = clean_server_id(name);
        if id.is_empty() {
            id = "mcp-server".into();
        }
        out.push(RegistryServerEntry {
            id,
            name: name.to_string(),
            title,
            description,
            version,
            transport,
            url,
            command,
            args,
            env_keys,
            website_url,
            registry_type,
        });
    }
    let next_cursor = payload["metadata"]["nextCursor"]
        .as_str()
        .map(str::to_string);
    RegistrySearchResult {
        query: query.to_string(),
        servers: out,
        next_cursor,
        note: None,
    }
}

/// Query the official MCP Registry (`GET /v0.1/servers`) with a short timeout.
/// Per MCP Registry v0.1 spec, non-empty `search` params require >= 3 chars.
pub fn search_registry(query: &str, cursor: Option<&str>) -> anyhow::Result<RegistrySearchResult> {
    let q = query.trim();
    if !q.is_empty() && q.chars().count() < 3 {
        let matched: Vec<RegistryServerEntry> = curated_presets()
            .into_iter()
            .filter(|p| {
                let l = q.to_ascii_lowercase();
                p.id.contains(&l) || p.title.to_ascii_lowercase().contains(&l)
            })
            .map(|p| RegistryServerEntry {
                id: p.id.to_string(),
                name: format!("curated/{}", p.id),
                title: p.title.to_string(),
                description: p.description.to_string(),
                version: "curated".into(),
                transport: p.transport.to_string(),
                url: p.url.map(str::to_string),
                command: p.command.map(str::to_string),
                args: p.args.iter().map(|s| s.to_string()).collect(),
                env_keys: p.secret_env_keys.iter().map(|s| s.to_string()).collect(),
                website_url: p.docs_url.map(str::to_string),
                registry_type: Some("curated".into()),
            })
            .collect();
        return Ok(RegistrySearchResult {
            query: q.to_string(),
            servers: matched,
            next_cursor: None,
            note: Some("Enter 3+ characters to search the live official MCP Registry.".into()),
        });
    }
    let mut url = format!("{REGISTRY_BASE}?version=latest&limit=20");
    if !q.is_empty() {
        url.push_str("&search=");
        url.push_str(&crate::mcp_http::url_encode(q));
    }
    if let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
        url.push_str("&cursor=");
        url.push_str(&crate::mcp_http::url_encode(c));
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
    let resp = agent
        .get(&url)
        .set("Accept", "application/json")
        .call()
        .with_context(|| "querying official MCP Registry")?;
    let val: Value = resp.into_json().context("parsing MCP Registry JSON")?;
    Ok(parse_registry_response(q, &val))
}

/// Build an installable `UserMcpServer` + secret keys placeholder list from a curated preset id.
pub fn preset_by_id(id: &str) -> Option<CuratedMcpPreset> {
    curated_presets().into_iter().find(|p| p.id == id)
}

pub fn preset_to_user_server(preset: &CuratedMcpPreset) -> crate::mcp_user::UserMcpServer {
    let oauth = if preset.oauth_supported {
        Some(crate::mcp_user::McpOAuthConfig {
            authorization_url: String::new(),
            token_url: String::new(),
            client_id: String::new(),
            has_client_secret: false,
            scopes: preset.oauth_scopes.iter().map(|s| s.to_string()).collect(),
        })
    } else {
        None
    };
    crate::mcp_user::UserMcpServer {
        name: preset.id.to_string(),
        transport: preset.transport.to_string(),
        command: preset.command.unwrap_or_default().to_string(),
        args: preset.args.iter().map(|s| s.to_string()).collect(),
        url: preset.url.map(str::to_string),
        headers: BTreeMap::new(),
        oauth,
        oauth_connected: false,
        env: BTreeMap::new(),
        secret_env_keys: vec![],
        roles: preset.default_roles.iter().map(|s| s.to_string()).collect(),
        enabled: true,
        require_approval: true,
        lazy: preset.lazy_recommended,
        pooled: preset.pooled_recommended,
        pinned_schema_hash: None,
        description: Some(preset.description.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_presets_and_starter_packs_are_self_consistent() {
        let presets = curated_presets();
        assert!(presets.len() >= 12);
        for p in &presets {
            assert!(!p.id.is_empty() && !p.title.is_empty());
            assert!(matches!(p.transport, "http" | "stdio"));
            if p.transport == "http" {
                let url = p.url.unwrap_or_default();
                assert!(
                    url.starts_with("https://") || url.starts_with("http://127.0.0.1:"),
                    "{}",
                    p.id
                );
                assert!(
                    !url.contains(".local") && !url.contains(".internal") && !url.contains("localhost") && !url.contains("example."),
                    "unusable placeholder URL on preset {}: {url}",
                    p.id
                );
            } else {
                assert!(p.command.is_some(), "{}", p.id);
            }
        }
        for pack in starter_packs() {
            for pid in pack.preset_ids {
                assert!(preset_by_id(pid).is_some(), "missing preset {pid} in pack {}", pack.id);
            }
        }
    }

    #[test]
    fn parses_official_registry_v0_1_servers_payload() {
        let payload = serde_json::json!({
            "servers": [
                {
                    "server": {
                        "name": "io.github.upstash/context7",
                        "title": "Context7",
                        "description": "Live docs",
                        "version": "1.2.0",
                        "remotes": [{ "type": "streamable-http", "url": "https://mcp.context7.com/mcp" }]
                    }
                },
                {
                    "server": {
                        "name": "com.example/ast-tools",
                        "description": "AST helper",
                        "version": "0.4.0",
                        "packages": [{
                            "registryType": "pypi",
                            "identifier": "ast-grep-mcp",
                            "environmentVariables": [{ "name": "API_TOKEN" }]
                        }]
                    }
                }
            ],
            "metadata": { "nextCursor": "abc123" }
        });
        let res = parse_registry_response("context7", &payload);
        assert_eq!(res.next_cursor.as_deref(), Some("abc123"));
        assert_eq!(res.servers.len(), 2);
        assert_eq!(res.servers[0].id, "context7");
        assert_eq!(res.servers[0].transport, "http");
        assert_eq!(res.servers[0].url.as_deref(), Some("https://mcp.context7.com/mcp"));
        assert_eq!(res.servers[1].transport, "stdio");
        assert_eq!(res.servers[1].command.as_deref(), Some("uvx"));
        assert_eq!(res.servers[1].env_keys, vec!["API_TOKEN"]);
    }

    #[test]
    fn preset_tool_classification_respects_token_boundaries_for_admin_and_readme() {
        assert_eq!(preset_tool_classification("github", "get_admin_user"), Some("read"));
        assert_eq!(preset_tool_classification("github", "read_readme"), Some("read"));
        assert_eq!(preset_tool_classification("gmail", "list_emails"), Some("read"));
        assert_eq!(preset_tool_classification("gmail", "send_email"), Some("outbound"));
        assert_eq!(preset_tool_classification("x-account", "list_dms"), Some("read"));
        assert_eq!(preset_tool_classification("x-account", "send_dm"), Some("outbound"));
    }
}
