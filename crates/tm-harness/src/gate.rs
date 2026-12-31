//! The permission gate: the daemon's answer to "may this worker do that?".

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Execute,
    /// A fetch from the network.
    Fetch,
    /// A call to the Dictionary's MCP server. The adapter recognises it, because each
    /// harness names MCP tools differently.
    Dictionary,
    /// Taskmaster's browser tool. Allowed only on the run's own preview origin.
    Browser,
    Other,
}

#[derive(Debug, Clone)]
pub struct PermissionRequest {
    pub tool: String,
    pub kind: ToolKind,
    /// Files the call touches, when the harness reports them.
    pub paths: Vec<PathBuf>,
    pub command: Option<String>,
    /// The address a browser call opens, when it names one.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
}

/// The reason of [`PermissionGate::answer`] when a rule said no and no person was asked.
pub const NO_BY_RULE: &str = "\u{0}rule";

#[async_trait::async_trait]
pub trait PermissionGate: Send + Sync {
    fn decide(&self, request: &PermissionRequest) -> Decision;

    /// Like `decide`, but a gate may wait for a person to answer. Adapters call this one.
    async fn decide_async(&self, request: &PermissionRequest) -> Decision {
        self.decide(request)
    }

    /// The same with the person's reason for a no, which a live engine passes on to the agent.
    async fn answer(&self, request: &PermissionRequest) -> (Decision, Option<String>) {
        (self.decide_async(request).await, None)
    }

    /// The agent asks the person something. `None` when nobody is there to answer: the agent then goes on without.
    async fn question(&self, _questions: &[crate::live::Question]) -> Option<Vec<crate::live::Said>> {
        None
    }
}

/// Confines a worker to its worktree: file access inside `root` only, a shell only when the
/// agent runs inside the sandbox, fetches only from the hosts it is given, and only the tools
/// named in `allowed_tool_prefixes` (the Dictionary) beyond that.
#[derive(Debug, Clone)]
pub struct WorktreeGate {
    root: PathBuf,
    allowed_tool_prefixes: Vec<String>,
    /// Extra read-only locations, e.g. the harness's own state directory.
    readable: Vec<PathBuf>,
    read_only: bool,
    /// Refuse filesystem reads inside the worktree (e.g. brownfield planner already given a `.flow`
    /// repo summary), while still allowing explicit `readable` harness config directories and MCP.
    no_file_reads: bool,
    /// The one origin the browser tool may open (`http://127.0.0.1:<port>`). `None` refuses
    /// every preview browser call unless `computer_browser` is enabled for CDP DOM tools.
    browser: Option<String>,
    /// Allow Computer Use's Virtual Chrome CDP DOM tools (`browser_click`) even when no preview
    /// origin is attached to the page. `browser_open` / `browser_audit` remain origin-confined.
    computer_browser: bool,
    /// Shell commands are allowed: the agent runs inside the sandbox, so they are confined.
    shell: bool,
    /// Hosts a fetch may reach, such as the package indexes.
    fetch_hosts: Vec<String>,
    /// Allow the harness's built-in web search tool when provider is set to `native`.
    native_search: bool,
    /// Optional cap on native web search calls for this gate (independent of MCP search budgets).
    native_search_cap: Option<usize>,
    /// Shared counter tracking native search calls allowed through this gate.
    native_search_used: Arc<AtomicUsize>,
    /// Allow safe public HTTP/HTTPS `web_fetch` calls (blocking loopback/private/metadata SSRF
    /// targets), including on read-only web-research sessions like Computer PA/Bots.
    public_https_fetch: bool,
    /// Full-access per-run permission mode: bypass confinement refusals for non-read-only tasks.
    full_access: bool,
}

impl WorktreeGate {
    pub fn new(root: impl Into<PathBuf>, allowed_tool_prefixes: Vec<String>) -> Self {
        let root = root.into();
        let root = crate::paths::canonicalize(&root).unwrap_or_else(|_| normalize(&root));
        WorktreeGate {
            root,
            allowed_tool_prefixes,
            readable: Vec::new(),
            read_only: false,
            no_file_reads: false,
            browser: None,
            computer_browser: false,
            shell: false,
            fetch_hosts: Vec::new(),
            native_search: false,
            native_search_cap: None,
            native_search_used: Arc::new(AtomicUsize::new(0)),
            public_https_fetch: false,
            full_access: false,
        }
    }

    /// Allow full access (shell, network, and edits) for non-read-only tasks when explicitly selected.
    pub fn with_full_access(mut self) -> Self {
        self.full_access = true;
        self
    }

    /// Allow shell commands. Give this only to an agent that runs inside the sandbox.
    pub fn with_shell(mut self) -> Self {
        self.shell = true;
        self
    }

    /// Allow fetches from these hosts and their subdomains, and from nowhere else.
    pub fn with_fetch_hosts(mut self, hosts: &[&str]) -> Self {
        self.fetch_hosts = hosts.iter().map(|h| h.to_ascii_lowercase()).collect();
        self
    }

    /// Allow the harness's native web search tool (used when Web access provider is `native`).
    pub fn with_native_search(mut self) -> Self {
        self.native_search = true;
        self
    }

    /// Allow the harness's native web search tool up to `max` calls (0 = unlimited).
    pub fn with_native_search_cap(mut self, max: usize) -> Self {
        self.native_search = true;
        self.native_search_cap = (max > 0).then_some(max);
        self
    }

    /// Allow native `web_fetch` tools on public HTTP/HTTPS URLs (SSRF targets like loopback,
    /// RFC1918 private ranges, cloud metadata, and `file://` remain strictly denied).
    pub fn with_public_https_fetch(mut self) -> Self {
        self.public_https_fetch = true;
        self
    }

    pub fn allows_shell(&self) -> bool {
        (self.shell || self.full_access) && !self.read_only
    }

    /// Refuse every edit, for reviewers and verifiers.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Refuse direct filesystem reads inside the worktree (used when the planner already receives
    /// a `.flow` repository summary and touched-symbol map). Extra `readable` harness directories
    /// and allowed MCP tool prefixes remain accessible.
    pub fn without_file_reads(mut self) -> Self {
        self.no_file_reads = true;
        self
    }

    /// Allow reads (never writes) under `dir`.
    pub fn with_readable(mut self, dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        self.readable.push(crate::paths::canonicalize(&dir).unwrap_or_else(|_| normalize(&dir)));
        self
    }

    /// Allow the browser tool, on `origin` only.
    pub fn with_browser(mut self, origin: impl Into<String>) -> Self {
        self.browser = Some(origin.into().trim_end_matches('/').to_string());
        self
    }

    /// Allow Virtual Chrome CDP browser interaction (`browser_click`) for Computer Use sessions
    /// and coding runs with computer access enabled. Preview `browser_open` / `browser_audit`
    /// still enforce `with_browser(origin)`.
    pub fn with_computer_browser(mut self) -> Self {
        self.computer_browser = true;
        self
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Why a call the gate refuses is still worth putting to a person: it runs a shell
    /// command, fetches from the network, or writes outside the worktree. `None` for
    /// anything else, such as a read outside the worktree or any edit by a read-only
    /// agent, which stay refused.
    pub fn risk(&self, request: &PermissionRequest) -> Option<&'static str> {
        if self.native_search && is_native_search_tool(request) {
            return None;
        }
        if self.public_fetch_allowed(request) {
            return None;
        }
        if self.read_only || self.full_access {
            return None;
        }
        match request.kind {
            ToolKind::Execute if self.allows_shell() => None,
            ToolKind::Execute => Some("runs a shell command"),
            ToolKind::Fetch if self.fetch_allowed(request) => None,
            ToolKind::Fetch => Some("fetches from the network"),
            ToolKind::Edit if !request.paths.is_empty() && !request.paths.iter().all(|p| self.inside(p)) => {
                Some("writes outside the worktree")
            }
            _ => None,
        }
    }

    fn fetch_allowed(&self, request: &PermissionRequest) -> bool {
        let Some(host) = request.url.as_deref().and_then(host_of) else { return false };
        self.fetch_hosts.iter().any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
    }

    fn public_fetch_allowed(&self, request: &PermissionRequest) -> bool {
        if !self.public_https_fetch || request.kind != ToolKind::Fetch || !is_native_fetch_tool_name(&request.tool) {
            return false;
        }
        match request.url.as_deref() {
            Some(url) if !url.trim().is_empty() => is_safe_public_http_url(url),
            // Some ACP harnesses omit the URL on the preflight permission request (or pass an array).
            _ => true,
        }
    }

    /// The path relative to the worktree root, or `None` when it lies outside it.
    pub fn relative(&self, path: &Path) -> Option<PathBuf> {
        self.resolve(path).strip_prefix(&self.root).ok().map(Path::to_path_buf)
    }

    fn inside(&self, path: &Path) -> bool {
        self.resolve(path).starts_with(&self.root)
    }

    /// True when `path` targets `.flow` or any file under `.flow/` inside the worktree.
    pub fn is_flow_path(&self, path: &Path) -> bool {
        let Some(rel) = self.relative(path) else {
            return false;
        };
        matches!(rel.components().next(), Some(Component::Normal(first)) if first == ".flow")
    }

    /// True when `request` attempts to edit any file inside `.flow/`.
    pub fn is_flow_edit(&self, request: &PermissionRequest) -> bool {
        request.kind == ToolKind::Edit && request.paths.iter().any(|p| self.is_flow_path(p))
    }

    fn readable(&self, path: &Path) -> bool {
        let resolved = self.resolve(path);
        (!self.no_file_reads && resolved.starts_with(&self.root))
            || self.readable.iter().any(|r| resolved.starts_with(r))
    }

    fn resolve(&self, path: &Path) -> PathBuf {
        let absolute = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        // Resolve symlinks where the path exists, so a link cannot point out of the worktree.
        crate::paths::canonicalize(&absolute).unwrap_or_else(|_| normalize(&absolute))
    }
}

impl PermissionGate for WorktreeGate {
    fn decide(&self, request: &PermissionRequest) -> Decision {
        // Workers may never write into `.flow/`; only Taskmaster updates the knowledge graph.
        if request.kind == ToolKind::Edit && request.paths.iter().any(|p| self.is_flow_path(p)) {
            return Decision::Deny;
        }
        // Before the prefixes: the preview browser tool is served beside the Dictionary,
        // confined to the run's own preview origin. Virtual Chrome CDP `browser_click`
        // shares the `browser_click` name, so `computer_browser` permits non-origin-scoped
        // clicks when no preview origin is bound.
        if request.kind == ToolKind::Browser {
            let allowed = match (&self.browser, &request.url, self.computer_browser) {
                (Some(_), None, _) => true,
                (Some(origin), Some(url), _) => same_origin(origin, url),
                (None, _, true) => {
                    !request.tool.ends_with("browser_open") && !request.tool.ends_with("browser_audit")
                }
                (None, _, false) => false,
            };
            return if allowed { Decision::Allow } else { Decision::Deny };
        }
        if self.full_access && !self.read_only {
            return Decision::Allow;
        }
        if self.native_search && is_native_search_tool(request) {
            if let Some(cap) = self.native_search_cap {
                let mut cur = self.native_search_used.load(Ordering::Acquire);
                loop {
                    if cur >= cap {
                        return Decision::Deny;
                    }
                    match self.native_search_used.compare_exchange_weak(
                        cur,
                        cur + 1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return Decision::Allow,
                        Err(next) => cur = next,
                    }
                }
            }
            return Decision::Allow;
        }
        if self.public_fetch_allowed(request) {
            return Decision::Allow;
        }
        if self.allowed_tool_prefixes.iter().any(|p| request.tool.starts_with(p.as_str())) {
            return Decision::Allow;
        }
        match request.kind {
            ToolKind::Dictionary => Decision::Allow,
            ToolKind::Read
                if !request.paths.is_empty() && request.paths.iter().all(|p| self.readable(p)) =>
            {
                Decision::Allow
            }
            ToolKind::Edit
                if !self.read_only
                    && !request.paths.is_empty()
                    && request.paths.iter().all(|p| self.inside(p)) =>
            {
                Decision::Allow
            }
            ToolKind::Execute if self.allows_shell() => Decision::Allow,
            ToolKind::Fetch if !self.read_only && self.fetch_allowed(request) => Decision::Allow,
            _ => Decision::Deny,
        }
    }
}

/// True when `tool_name` names a harness's built-in web fetch tool (distinct from web search).
pub fn is_native_fetch_tool_name(tool_name: &str) -> bool {
    let norm = tool_name.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    matches!(
        norm.as_str(),
        "web_fetch"
            | "webfetch"
            | "fetch"
            | "fetch_url"
            | "read_url_content"
            | "http_fetch"
            | "url_fetch"
            | "get_url"
            | "browse_page"
    )
}

/// True when `raw` is a public `http://` or `https://` URL whose host is not loopback,
/// RFC1918 private, link-local/metadata, CGNAT, or internal-only.
pub fn is_safe_public_http_url(raw: &str) -> bool {
    let Some(host) = host_of(raw) else { return false };
    let h = host.trim_matches(|c| c == '[' || c == ']');
    if h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return is_public_ip(ip);
    }
    true
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..=127).contains(&b)))
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(std::net::IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg0 & 0xffc0) == 0xfe80) // link-local fe80::/10
        }
    }
}

/// True when `tool_name` names a harness's built-in web search tool (never fetch/edit/shell).
/// Shared between [`WorktreeGate`] and daemon transcript/ledger accounting.
pub fn is_native_search_tool_name(tool_name: &str) -> bool {
    let norm = tool_name.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    matches!(
        norm.as_str(),
        "web_search"
            | "websearch"
            | "search_web"
            | "google_search"
            | "bing_search"
            | "brave_search"
            | "internet_search"
            | "x_search"
            | "live_search"
            | "online_search"
            | "grok_search"
            | "gemini_search"
            | "duckduckgo_search"
            | "perplexity_search"
            | "tavily_search"
            | "exa_search"
    )
}

/// True when `request` invokes a harness's built-in web search tool (never edits, fetch, or shell).
fn is_native_search_tool(request: &PermissionRequest) -> bool {
    if matches!(request.kind, ToolKind::Edit | ToolKind::Execute | ToolKind::Browser) {
        return false;
    }
    is_native_search_tool_name(&request.tool)
}

/// Whether `url` is on `origin` (`scheme://host:port`), or is a path on it.
pub fn same_origin(origin: &str, url: &str) -> bool {
    if url.starts_with('/') && !url.starts_with("//") {
        return true;
    }
    let origin = origin.trim_end_matches('/');
    match url.strip_prefix(origin) {
        Some(rest) => rest.is_empty() || rest.starts_with(['/', '?', '#']),
        None => false,
    }
}

/// The host of an `http` or `https` address, lower-cased, without a port or credentials.
/// `None` for anything else.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    // `user:pass@host` names `host`; a lookalike such as `pypi.org@evil.test` is `evil.test`.
    let host = authority.rsplit('@').next()?;
    let host = if host.starts_with('[') { host.split(']').next()?.trim_start_matches('[') } else { host.split(':').next()? };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Resolve `.` and `..` without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(tool: &str, kind: ToolKind, paths: &[&str]) -> PermissionRequest {
        PermissionRequest {
            tool: tool.into(),
            kind,
            paths: paths.iter().map(PathBuf::from).collect(),
            command: None,
            url: None,
        }
    }

    fn gate() -> WorktreeGate {
        WorktreeGate::new("/nonexistent/tm/work-a", vec!["mcp_dict_".into()])
    }

    #[test]
    fn allows_files_inside_the_worktree() {
        let g = gate();
        let inside = request("write_file", ToolKind::Edit, &["/nonexistent/tm/work-a/app/page.tsx"]);
        assert_eq!(g.decide(&inside), Decision::Allow);
        let relative = request("view_file", ToolKind::Read, &["app/page.tsx"]);
        assert_eq!(g.decide(&relative), Decision::Allow);
    }

    #[test]
    fn denies_files_outside_the_worktree() {
        let g = gate();
        let sibling = request("view_file", ToolKind::Read, &["/nonexistent/tm/work-b/greeting.ts"]);
        assert_eq!(g.decide(&sibling), Decision::Deny);
        let escape = request("write_file", ToolKind::Edit, &["../work-b/x.ts"]);
        assert_eq!(g.decide(&escape), Decision::Deny);
        // A sibling whose name merely starts with the worktree's name is still outside.
        let lookalike = request("view_file", ToolKind::Read, &["/nonexistent/tm/work-a2/x.ts"]);
        assert_eq!(g.decide(&lookalike), Decision::Deny);
    }

    #[test]
    fn denies_shell_and_unknown_tools_but_allows_the_dictionary() {
        let g = gate();
        assert_eq!(g.decide(&request("run_command", ToolKind::Execute, &[])), Decision::Deny);
        assert_eq!(g.decide(&request("browser", ToolKind::Other, &[])), Decision::Deny);
        assert_eq!(g.decide(&request("view_file", ToolKind::Read, &[])), Decision::Deny);
        assert_eq!(g.decide(&request("mcp_dict_cite", ToolKind::Other, &[])), Decision::Allow);
        assert_eq!(g.decide(&request("dict__cite", ToolKind::Dictionary, &[])), Decision::Allow);
        let strict = WorktreeGate::new("/nonexistent/tm/work-a", vec![]);
        assert_eq!(strict.decide(&request("other__tool", ToolKind::Other, &[])), Decision::Deny);
    }

    #[test]
    fn a_sandboxed_worker_runs_commands_and_fetches_only_from_package_indexes() {
        let fetch = |url: &str| PermissionRequest { tool: "web_fetch".into(), kind: ToolKind::Fetch, paths: vec![], command: None, url: Some(url.into()) };
        let g = gate().with_shell().with_fetch_hosts(&crate::PACKAGE_INDEXES);
        assert_eq!(g.decide(&request("run_command", ToolKind::Execute, &[])), Decision::Allow);
        assert!(g.risk(&request("run_command", ToolKind::Execute, &[])).is_none(), "nothing to ask a person");
        assert_eq!(g.decide(&fetch("https://pypi.org/pypi/pydantic/json")), Decision::Allow);
        assert_eq!(g.decide(&fetch("https://files.pythonhosted.org/packages/x.whl")), Decision::Allow);
        assert_eq!(g.decide(&fetch("https://example.com/")), Decision::Deny);
        assert_eq!(g.decide(&fetch("https://pypi.org@evil.test/")), Decision::Deny);
        assert_eq!(g.decide(&fetch("https://pypi.org.evil.test/")), Decision::Deny);
        assert_eq!(g.decide(&fetch("file:///etc/passwd")), Decision::Deny);
        // Without the sandbox there is no shell, and a reviewer never gets one.
        assert_eq!(gate().decide(&request("run_command", ToolKind::Execute, &[])), Decision::Deny);
        assert_eq!(gate().with_shell().read_only().decide(&request("run_command", ToolKind::Execute, &[])), Decision::Deny);
        assert_eq!(gate().with_fetch_hosts(&crate::PACKAGE_INDEXES).read_only().decide(&fetch("https://pypi.org/")), Decision::Deny);
        // Writes outside the worktree stay refused with a shell.
        assert_eq!(g.decide(&request("write_file", ToolKind::Edit, &["/etc/hosts"])), Decision::Deny);
    }

    #[test]
    fn a_hosts_name_is_read_without_port_or_credentials() {
        assert_eq!(host_of("https://PyPI.org:443/simple").as_deref(), Some("pypi.org"));
        assert_eq!(host_of("http://u:p@registry.npmjs.org/x").as_deref(), Some("registry.npmjs.org"));
        assert_eq!(host_of("ftp://pypi.org/"), None);
        assert_eq!(host_of("pypi.org"), None);
    }

    #[test]
    fn a_read_only_gate_refuses_edits_inside_the_worktree() {
        let g = gate().read_only();
        let edit = request("write_file", ToolKind::Edit, &["/nonexistent/tm/work-a/app/page.tsx"]);
        assert_eq!(g.decide(&edit), Decision::Deny);
        let read = request("view_file", ToolKind::Read, &["/nonexistent/tm/work-a/app/page.tsx"]);
        assert_eq!(g.decide(&read), Decision::Allow);
    }

    #[test]
    fn extra_readable_dirs_are_read_only() {
        let g = gate().with_readable("/nonexistent/state");
        let read = request("view_file", ToolKind::Read, &["/nonexistent/state/brain/x.md"]);
        assert_eq!(g.decide(&read), Decision::Allow);
        let write = request("write_file", ToolKind::Edit, &["/nonexistent/state/brain/x.md"]);
        assert_eq!(g.decide(&write), Decision::Deny);
    }

    #[test]
    fn the_browser_opens_only_the_preview_origin() {
        let browse = |url: Option<&str>| PermissionRequest {
            tool: "mcp__dictionary__browser_open".into(),
            kind: ToolKind::Browser,
            paths: vec![],
            command: None,
            url: url.map(str::to_string),
        };
        // Without a preview, no browser at all, even through the Dictionary's prefix.
        assert_eq!(gate().decide(&browse(Some("/"))), Decision::Deny);
        let g = gate().with_browser("http://127.0.0.1:4321/");
        assert_eq!(g.decide(&browse(None)), Decision::Allow);
        assert_eq!(g.decide(&browse(Some("/cart?x=1"))), Decision::Allow);
        assert_eq!(g.decide(&browse(Some("http://127.0.0.1:4321/cart"))), Decision::Allow);
        assert_eq!(g.decide(&browse(Some("http://127.0.0.1:4321"))), Decision::Allow);
        assert_eq!(g.decide(&browse(Some("http://127.0.0.1:43210/"))), Decision::Deny);
        assert_eq!(g.decide(&browse(Some("http://127.0.0.1:8737/api/runs"))), Decision::Deny);
        assert_eq!(g.decide(&browse(Some("https://example.com/"))), Decision::Deny);
        assert_eq!(g.decide(&browse(Some("//example.com/"))), Decision::Deny);
        assert_eq!(g.decide(&browse(Some("http://127.0.0.1:4321@evil.test/"))), Decision::Deny);
        assert!(g.risk(&browse(Some("https://example.com/"))).is_none(), "never put to a person");

        let click = PermissionRequest {
            tool: "mcp_taskmaster_browser_click".into(),
            kind: ToolKind::Browser,
            paths: vec![],
            command: None,
            url: None,
        };
        assert_eq!(gate().read_only().decide(&click), Decision::Deny);
        let comp = gate().read_only().with_computer_browser();
        assert_eq!(comp.decide(&click), Decision::Allow);
        assert_eq!(comp.decide(&browse(Some("https://example.com/"))), Decision::Deny);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_cannot_lead_out_of_the_worktree() {
        let base = std::env::temp_dir().join(format!("tm-gate-{}", std::process::id()));
        let (root, outside) = (base.join("work"), base.join("secret"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("key.txt"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

        let g = WorktreeGate::new(&root, vec![]);
        let via_link = root.join("link/key.txt");
        let req = request("view_file", ToolKind::Read, &[via_link.to_str().unwrap()]);
        assert_eq!(g.decide(&req), Decision::Deny);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn native_search_passthrough_allows_search_only() {
        let search = PermissionRequest {
            tool: "WebSearch".into(),
            kind: ToolKind::Fetch,
            paths: vec![],
            command: None,
            url: None,
        };
        let fetch = PermissionRequest {
            tool: "WebFetch".into(),
            kind: ToolKind::Fetch,
            paths: vec![],
            command: None,
            url: Some("https://example.com".into()),
        };
        // Denied by default.
        assert_eq!(gate().read_only().decide(&search), Decision::Deny);
        // Allowed when opted in, including for read-only roles (planner/reviewer).
        let g = gate().read_only().with_native_search();
        assert_eq!(g.decide(&search), Decision::Allow);
        assert!(g.risk(&search).is_none());
        // Does not widen WebFetch or shell.
        assert_eq!(g.decide(&fetch), Decision::Deny);
        assert_eq!(g.decide(&request("run_command", ToolKind::Execute, &[])), Decision::Deny);
    }

    #[test]
    fn denies_worker_edits_into_flow_dir_while_allowing_reads() {
        let g = gate();
        let edit_meta = request("write_file", ToolKind::Edit, &["/nonexistent/tm/work-a/.flow/meta.json"]);
        let edit_rel = request("write_file", ToolKind::Edit, &[".flow/files/app.py.json"]);
        assert_eq!(g.decide(&edit_meta), Decision::Deny);
        assert_eq!(g.decide(&edit_rel), Decision::Deny);
        assert_eq!(g.clone().with_full_access().decide(&edit_meta), Decision::Deny);

        let read_meta = request("view_file", ToolKind::Read, &["/nonexistent/tm/work-a/.flow/meta.json"]);
        assert_eq!(g.decide(&read_meta), Decision::Allow);
    }

    #[test]
    fn without_file_reads_denies_worktree_reads_but_keeps_harness_state_and_dictionary() {
        let g = gate()
            .read_only()
            .without_file_reads()
            .with_readable("/nonexistent/home/.claude");
        let repo_read = request("view_file", ToolKind::Read, &["/nonexistent/tm/work-a/pkg/store.py"]);
        let state_read = request("view_file", ToolKind::Read, &["/nonexistent/home/.claude/settings.json"]);
        let dict_call = request("mcp__dictionary__flow_query", ToolKind::Dictionary, &[]);
        assert_eq!(g.decide(&repo_read), Decision::Deny);
        assert_eq!(g.decide(&state_read), Decision::Allow);
        assert_eq!(g.decide(&dict_call), Decision::Allow);
    }

    #[test]
    fn tb18_native_search_cap_enforced_and_native_fetch_denied() {
        let g = gate().read_only().with_native_search_cap(2);
        let grok_search = request("x_search", ToolKind::Fetch, &[]);
        let gemini_search = request("live_search", ToolKind::Fetch, &[]);
        let third_search = request("WebSearch", ToolKind::Fetch, &[]);
        assert_eq!(g.decide(&grok_search), Decision::Allow);
        assert_eq!(g.decide(&gemini_search), Decision::Allow);
        assert_eq!(g.decide(&third_search), Decision::Deny, "cap of 2 must deny 3rd native search");
        assert!(g.risk(&third_search).is_none(), "capped native search must deny without interactive prompt");

        // Local native fetch tools MUST remain denied even with native_search enabled.
        for fetch_tool in ["WebFetch", "web_fetch", "read_url_content", "fetch_url"] {
            let fetch_req = PermissionRequest {
                tool: fetch_tool.into(),
                kind: ToolKind::Fetch,
                paths: vec![],
                command: None,
                url: Some("https://example.com".into()),
            };
            assert_eq!(g.decide(&fetch_req), Decision::Deny, "{fetch_tool} must remain denied");
        }
    }

    #[test]
    fn public_https_fetch_allows_public_web_fetch_and_blocks_ssrf_targets() {
        let g = gate().read_only().with_public_https_fetch();
        let req = |tool: &str, url: Option<&str>| PermissionRequest {
            tool: tool.into(),
            kind: ToolKind::Fetch,
            paths: vec![],
            command: None,
            url: url.map(str::to_string),
        };
        assert_eq!(g.decide(&req("web_fetch", Some("https://docs.rs/tokio"))), Decision::Allow);
        assert_eq!(g.decide(&req("WebFetch", Some("https://github.com/narensen/Taskmaster"))), Decision::Allow);
        assert_eq!(g.decide(&req("read_url_content", Some("https://example.org/page"))), Decision::Allow);
        assert_eq!(g.decide(&req("web_fetch", None)), Decision::Allow);
        assert!(g.risk(&req("web_fetch", Some("https://docs.rs/tokio"))).is_none());

        for blocked in [
            "http://127.0.0.1:47737/api/settings",
            "http://localhost:8737/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/admin",
            "http://192.168.1.1/",
            "http://172.16.0.5/",
            "http://100.64.0.1:47737/",
            "https://[::1]/",
            "https://service.internal/secret",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                g.decide(&req("web_fetch", Some(blocked))),
                Decision::Deny,
                "SSRF target {blocked} must stay denied"
            );
        }
        // Does not unlock shell or edits on read-only gates.
        assert_eq!(g.decide(&request("run_command", ToolKind::Execute, &[])), Decision::Deny);
        assert_eq!(g.decide(&request("write_file", ToolKind::Edit, &["/nonexistent/tm/work-a/a.txt"])), Decision::Deny);
    }
}
