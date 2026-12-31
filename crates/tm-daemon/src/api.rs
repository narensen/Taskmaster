//! The HTTP API a frontend talks to.
//!
//! ```text
//! GET  /                          the phone page
//! GET  /api/health                no token needed
//! POST /api/pair                  {code, label?, kind?} -> {token}: the printed code, or a one-time
//!                                 code from a pairing link (see `api/connect.rs`)
//!
//! GET  /api/runs                  every run, with its phase, pages and spend
//! POST /api/runs                  {prompt | plan, id?, yes?, roles?, models?, parallel?, timeout_secs?, template?}
//!                                 a role left out takes the saved choice; with neither, the run is refused
//! GET  /api/runs/{id}             one run, with its plan and how it was asked for
//! GET  /api/runs/{id}/events      ?after=<n> -> {next, events}
//! GET  /api/runs/{id}/stream      the same events as they happen (server-sent events)
//! GET  /api/runs/{id}/ledger      what each agent call cost
//! GET  /api/runs/{id}/changes     what was committed, and by which model
//! GET  /api/runs/{id}/attempts/{page}  every attempt at a page: who, what, and why it was not kept
//! GET  /api/runs/{id}/screens     pages with a screenshot from the browser check
//! GET  /api/runs/{id}/screens/{page}   the screenshot, as PNG
//! POST /api/runs/{id}/approve     build the plan that is waiting
//! POST /api/runs/{id}/reject      {prompt?} drop the plan, and plan again when a prompt is given
//! POST /api/runs/{id}/resume      carry on a run that stopped part way
//! POST /api/runs/{id}/cancel
//! POST /api/runs/{id}/undo        take a merged run back out: one commit that puts its files back
//!
//! GET  /api/providers             ?harness=<h> installed harnesses and their models
//! GET  /api/templates             the built-in templates; a directory path works as well
//! GET  /api/dictionary            ?q=<text> Commons first, then the project
//! GET  /api/dictionary/{key}
//! GET  /api/errorography          recurring mistakes, per model
//! GET  /api/scorecard             per-model first-pass rate, cache hit rate, cost and speed
//! GET  /api/reviews               reviews started here
//! POST /api/reviews               {target?, base?, head?, pr?, dirty?, reviewer?, verifier?, ...}
//! GET  /api/reviews/{id}
//! POST /api/reviews/{id}/cancel
//! POST /api/runs/{id}/review     one combined review of a finished run's diff; returns {id}
//! GET  /api/commons/entries       this daemon's Commons, for another daemon to pull
//! POST /api/commons/entries       an entry another daemon promoted
//! GET  /api/projects              the workspace's git repositories, the open one first
//! POST /api/projects              {name, prompt?, ...} a new project, and its first run
//! POST /api/projects/open         {path} open another repository of the workspace
//!
//! GET  /api/hosts                 GitHub, GitLab, Gitea and Bitbucket, and who is signed in
//! POST /api/hosts                 {kind, token, base?, user?} check a token, then keep it
//! DELETE /api/hosts/{id}          forget a saved token (a CLI sign-in stays)
//! POST /api/hosts/{id}/repos      {name, private?, push?} create a repository and push
//! GET  /api/git                   branch, dirty state, remotes
//! POST /api/git/remote            {name, url}
//! POST /api/git/push              {remote?, branch?}
//! POST /api/git/clone             {url, name?} into the workspace, without switching to it
//!
//! GET  /api/atlas                 ?refresh=1 cached Living Codebase Atlas
//! GET  /api/doctor                sub-second Preflight readiness checks
//! GET  /api/policy                active Policy-as-Code rules and TOML
//! POST /api/policy                {policy, repo_file?} validate and save policy
//! POST /api/runs/{id}/plan        {plan} edit a plan while awaiting approval
//! GET  /api/runs/{id}/checkpoints git checkpoints and unit commits for time-travel
//! POST /api/runs/{id}/fork        {id?, prompt?, plan?, yes?, parallel?, max_cost_usd?, note?}
//! GET  /api/runs/{id}/bundle      secret-redacted portable .tmrun.json Flight Recorder bundle
//!
//! GET  /metrics                   Prometheus text exposition metrics
//! GET  /api/metrics/spend         monthly project spend and budget alert
//! GET  /api/egress                daemon egress audit log
//! POST /api/gc                    retention garbage collection
//! GET  /api/runners               remote runner mesh nodes
//! POST /api/runners               add or update a remote runner
//! POST /api/runners/{id}/remove   remove a remote runner
//! POST /api/runners/{id}/probe    probe a remote runner's /api/health
//! GET  /api/environments          remote headless daemon environments
//! POST /api/environments          add or update an environment
//! POST /api/environments/{id}/remove  remove an environment
//! GET  /api/mcp                   user-configured MCP servers
//! POST /api/mcp                   add or update a user MCP server
//! POST /api/mcp/{name}/remove     remove a user MCP server
//! POST /api/connect/network       {mode?, open?} listen on LAN, Tailscale, or local only
//! GET  /api/push                  phone notifications: VAPID key, subscriptions, ntfy
//! POST /api/push/subscribe        {endpoint, p256dh, auth, label?} a browser's Web Push subscription
//! POST /api/push/unsubscribe      {endpoint}
//! POST /api/push/ntfy             {on, server?} a private ntfy topic, or none
//! POST /api/push/test             one notification to every channel
//! GET  /api/notifications         notification preferences
//! POST /api/notifications         update notification preferences
//! POST /api/notifications/test    send a test notification
//! GET  /api/schedules             scheduled recurring and one-shot project runs
//! POST /api/schedules             add or update a schedule
//! POST /api/schedules/{id}/toggle enable or disable a schedule
//! POST /api/schedules/{id}/remove remove a schedule
//! POST /api/schedules/{id}/run    trigger a schedule immediately
//! GET  /api/computer/routines     Computer Team routines and scheduled future tasks
//! GET  /api/computer/routines/history cross-kind routine and workflow execution history
//! POST /api/computer/routines     create or update a routine or one-shot future task
//! POST /api/computer/routines/{id}/toggle enable or pause a Computer routine
//! POST /api/computer/routines/{id}/remove remove a Computer routine
//! POST /api/computer/routines/{id}/run    run a Computer routine immediately
//! POST /api/computer/routines/clear-completed remove finished one-shot tasks
//! GET  /api/computer/search?q=    where words were said in any bot's chat
//! GET  /api/computer/settings     dedicated Computer Team & Routines settings
//! POST /api/computer/settings     update dedicated Computer Team & Routines settings
//! GET  /api/computer/macros       list saved Computer macros
//! POST /api/computer/macros/{name}/run    replay a saved macro
//! POST /api/computer/macros/{name}/remove delete a saved macro
//! POST /api/computer/open-file  open a local file:// path in the host's default application
//! GET  /api/memories            list or search personal user memories
//! POST /api/memories            create or update a personal user memory
//! POST /api/memories/{id}/delete delete a personal user memory
//! .../api/code...                coding threads, listed in `api/code.rs`
//! .../api/memory/long...         the long memory, listed in `api/recall.rs`
//! GET  /api/bots                list Taskmaster PA, specialist, and custom bots + cute avatar presets
//! POST /api/bots                create or update a custom bot
//! POST /api/bots/{id}           update a bot by id
//! POST /api/bots/{id}/clone     clone any bot into a new custom bot
//! POST /api/bots/{id}/pin       pin or unpin a bot
//! POST /api/bots/{id}/afk       {on} finish without asking, except for money and secrets
//! POST /api/bots/{id}/reset     restore a built-in bot to factory defaults
//! POST /api/bots/{id}/delete    delete a custom bot
//! GET  /api/web-access            Phase 1 web access settings, vault status, and cache stats
//! POST /api/web-access            update web access settings and vault provider API key
//! POST /api/web-access/cache/clear clear cached web fetches
//! GET  /api/runs/{id}/web         each agent's web searches, fetches, and local docs calls
//! POST /api/issues/parse          parse/fetch GitHub or GitLab issue URL into a prompt
//! GET  /api/runs/{id}/attachments list run attachments
//! POST /api/runs/{id}/attachments upload an image or context attachment
//! GET  /api/runs/{id}/pr/status   CI check status via gh
//! POST /api/runs/{id}/pr/sync     attribute CI failures and PR review comments into notes
//! POST /api/runs/{id}/contracts/propose evaluate mid-flight Contract RFC (additive vs breaking)
//! GET  /api/scorecard/stratified  stratified per-(model, difficulty, language) scorecard & auto-route
//! GET  /api/eval/suite            list bench/suite evaluation tasks
//! GET  /api/rsi/draft             build a redacted GitHub issue preview for a run/review error
//! POST /api/rsi/draft             build a redacted GitHub issue preview from an error payload
//! POST /api/rsi/report            file a confirmed GitHub issue (requires explicit consent: true)
//! GET  /api/acp/agents            list built-in ACP presets and custom ACP agent specs
//! POST /api/acp/agents            upsert a custom ACP agent spec (`~/.taskmaster/acp-agents.json`)
//! POST /api/acp/agents/delete     delete a custom ACP agent spec by id
//! GET  /api/native-providers      list native Rust agent providers (?probe_local=1 probes local LLMs)
//! POST /api/native-providers      upsert a native LLM provider profile and optional 0600 API key
//! POST /api/native-providers/delete delete a custom native LLM provider profile by id
//! GET  /api/models/catalog        models.dev capability and pricing catalog (?refresh=1&provider=&q=)
//! GET  /api/runs/{id}/tour        graph-backed Change-Stack Tour, blast-radius graph, taint & supply-chain badges
//! POST /api/runs/{id}/hunk        accept or revert a single diff hunk in ReviewLens 2.0
//! POST /api/runs/{id}/pr/stack    push multi-phase/layer run as chained stacked PRs
//! POST /api/phone/call            one turn of a phone call with a bot
//! GET  /api/phone/notes           ?after=&wait= what a paired phone should notify about (held open)
//! GET  /api/phone/app             updates for the paired phone app (page, apk)
//! GET  /get                       the page a phone without the app opens by scanning: install, then pair
//! GET  /get/taskmaster.apk        the app itself, for anyone who can reach this computer
//! POST /api/file                  safe inline file edit inside the project root
//! GET  /api/file/raw              serve raw bytes + MIME for images, PDFs, Office docs, audio/video, fonts
//! GET  /api/git/status            detailed working-tree status (staged/unstaged/untracked/conflicted)
//! GET  /api/git/branches          local branches with upstream ahead/behind
//! POST /api/git/checkout          switch or create a branch
//! POST /api/git/branch/delete     delete a local branch
//! POST /api/git/stage             stage paths or all changes
//! POST /api/git/unstage           unstage paths or all changes
//! POST /api/git/discard           discard working-tree changes for paths
//! POST /api/git/commit            commit staged index
//! GET  /api/git/stash             list stashes
//! POST /api/git/stash             push a new stash
//! POST /api/git/stash/apply       apply or pop a stash
//! POST /api/git/stash/drop        drop a stash
//! POST /api/git/conflicts/resolve resolve a conflicted file (ours/theirs/mark)
//! POST /api/git/abort             abort an active merge or rebase
//! GET  /api/git/diff              working-tree or staged diff (?staged=1&path=)
//! POST /api/git/hunk              stage, unstage, or discard a single diff hunk
//! GET  /api/extension/status      Chrome Extension connection status, tabs, and config
//! POST /api/extension/config      update Chrome Extension pause, safety, and domain rules
//! GET  /api/extension/stream      authenticated SSE command stream to the Chrome Extension
//! POST /api/extension/hello       Chrome Extension heartbeat and open tab list
//! POST /api/extension/reply       Chrome Extension JSON result for an in-flight command
//! POST /api/extension/command     dispatch an extension command (UI diagnostics & tests)
//! GET  /api/extension/screen      latest or fresh Chrome tab screenshot for web & phone
//! ```
//!
//! Installing, updating and signing in to harness CLIs is in `api/setup.rs`, and the
//! skills store in `api/skills.rs`. Terminals a person opens (a shell on a PTY in the
//! project) are in `api/terms.rs`. Studio endpoints are in `api/studio.rs`, and production
//! ops/workflow endpoints are in `api/ops.rs`.
//!
//! The control surface's own routes (the agent transcript, notes, the terminal, diffs,
//! opening files in an editor, completions, gh) are listed in `api/desk.rs`.
//!
//! `health` also says how to sign in: with a pairing code, an account, or either. When a
//! built frontend is given (`web`), every path that is not under `/api` serves it.
//!
//! Everything under `/api` except `health` and `pair` needs `Authorization: Bearer <token>`.
//! A browser's `EventSource` cannot send that header, so `stream` also takes `?token=`.
//!
//! Each run builds on its own branch, so several can run at once. The exception is a
//! repository with no commit yet: its first run builds in place and runs alone.
//!
//! `stream` sends an `event` for each entry in the run's log, numbered from 1, and then an
//! `idle` when nothing is driving the run, with its phase. The stream ends there: nothing
//! more can happen until someone approves, resumes or cancels. `?after=<n>` or a
//! `Last-Event-ID` header skips what the client already has.
//!
//! `stream` also sends an `agent` for each entry of the agent transcript (an agent's text,
//! thoughts and tool calls with the gate's answer, tagged with the agent), without an id so
//! the log's numbering is unchanged. `?agents_after=<n>` skips entries the client has.
//! `approve` takes `{note?}`: a note to every worker that builds after it.

use tm_harness::paths::RealPath as _;
use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use futures_util::stream::{self, Stream};
use tm_core::{DictTier, DictionaryEntry, EntryStats, Event, Plan, Run, RunPhase, totals, valid_key};
use tm_dictionary::{Catalog, CommonsRemote, LocalStore};
use tm_harness::Harness;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};

pub(crate) mod alerts;
mod call_clock;
pub(crate) mod calls;
mod code;
mod code_run;
mod code_pull;
mod code_git;
mod code_look;
pub(crate) mod duplex;
pub(crate) mod auth_api;
pub(crate) mod connect;
pub(crate) mod desk;
mod everyday;
mod extension;
mod hosts;
pub(crate) mod ops;
mod workspace;
mod phone_app;
mod race;
mod recall;
mod settle;
mod setup;
pub(crate) mod switch;
pub(crate) mod skills;
pub(crate) mod studio;
mod terms;

pub(crate) use desk::redact;

#[cfg(test)]
pub(crate) use desk::{Style, choose_editor, sensitive};

use crate::auth::Auth;
use crate::live::Live;
use crate::secret::random_hex;
use crate::store::{Records, Store};
use crate::time::rfc3339_now;
use crate::{Config, Harnesses, Models, Outcome, Roles, RunRequest, drive};

const PAGE: &str = include_str!("phone.html");

/// Turns a harness name into its adapter. Tests pass a fake here.
pub type HarnessFactory = Arc<dyn Fn(&str) -> anyhow::Result<Arc<dyn Harness>> + Send + Sync>;

pub struct ServerOptions {
    pub project: PathBuf,
    pub bind: SocketAddr,
    pub auth: Arc<dyn Auth>,
    /// `None` is `.taskmaster/` in the project.
    pub store: Option<Arc<dyn Store>>,
    pub remote: Option<Arc<dyn CommonsRemote>>,
    pub dictionary: Option<PathBuf>,
    pub commons: Option<PathBuf>,
    pub harness: HarnessFactory,
    /// A built frontend: a directory with an `index.html`. `None` serves the small
    /// built-in page.
    pub web: Option<PathBuf>,
    /// When agents' risky tool calls wait for a person. The default asks nothing.
    pub approvals: crate::approvals::Policy,
    /// The settings file's `editor`: an editor id or a program name. Empty finds one.
    pub editor: String,
    /// The settings file's `preview.command`. Empty reads the project's `package.json`.
    pub preview_command: String,
    /// Chooses the commands of install, update and sign-in jobs. Tests pass their own.
    pub setup_planner: Option<crate::jobs::Planner>,
    /// The skills store shared by every harness.
    pub skills: PathBuf,
    /// Where skills are searched for and fetched from. Tests pass canned answers.
    pub skills_fetch: Arc<dyn crate::skills::Fetch>,
    /// H3: the holder builders are started in, so they outlive a daemon update. `None` starts
    /// them here; `tm-daemon serve` sets it.
    pub holder: Option<tm_harness::hold::Holder>,
    /// Where phone notifications (Web Push, ntfy) keep their key and subscriptions. `None` turns
    /// them off; `tm-daemon serve` uses `~/.taskmaster/push.json`.
    pub push: Option<PathBuf>,
    /// Where Supabase Cloud Relay settings live (`None` keeps relay off in tests;
    /// `tm-daemon serve` uses `~/.taskmaster/supabase.json`).
    pub supabase: Option<PathBuf>,
    /// Where this computer keeps the key phones know it by. `None` cannot be reached that way;
    /// `tm-daemon serve` uses `~/.taskmaster/phone_link.json`.
    pub phone_link: Option<PathBuf>,
    /// Force offline mode for every run started by this server (`--offline` / `TASKMASTER_OFFLINE=1`).
    pub offline: bool,
    /// Enable automatic headless browser verification & web-entry checks (`Config::browser`).
    pub browser: bool,
}

impl ServerOptions {
    pub fn new(project: impl Into<PathBuf>, bind: SocketAddr, auth: Arc<dyn Auth>) -> Self {
        ServerOptions {
            project: project.into(),
            bind,
            auth,
            store: None,
            remote: None,
            dictionary: None,
            commons: None,
            harness: Arc::new(tm_harness::harness),
            web: None,
            approvals: crate::approvals::Policy::default(),
            editor: String::new(),
            preview_command: String::new(),
            setup_planner: None,
            skills: crate::skills::default_root(),
            skills_fetch: Arc::new(crate::skills::Web),
            holder: None,
            push: None,
            supabase: None,
            phone_link: None,
            offline: false,
            browser: true,
        }
    }
}

/// A running API. Dropping it stops the listener; a run in progress is cancelled.
pub struct Server {
    pub url: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    app: Arc<App>,
}

impl Drop for Server {
    fn drop(&mut self) {
        crate::log::note("shutting down");
        // H3: handed-off runs are not cancelled and their questions not refused: the next
        // daemon carries on with them.
        let handing_off = self.app.holder.as_ref().is_some_and(|holder| holder.handing_off());
        for ctx in self.app.all_ctxs() {
            if !handing_off {
                for active in ctx.active.lock().unwrap().values() {
                    let _ = active.cancel_mode.send(crate::CancelMode::Force);
                    let _ = active.cancel.send(true);
                }
                ctx.live.approvals.refuse_all();
            }
            ctx.previews.stop_all();
        }
        self.app.computer_team.graceful_shutdown();
        if let Some((_, task)) = self.app.network.lock().unwrap().take() {
            task.abort();
        }
        if let Some(link) = self.app.phone_link.lock().unwrap().take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move { link.close().await });
        }
        self.app.supabase.mark_offline_best_effort();
        self.app.jobs.stop_all();
        self.app.look.close_all();
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
impl Server {
    pub(crate) fn computer_team(&self) -> &crate::computer_team::ComputerTeamManager {
        &self.app.computer_team
    }
}

tokio::task_local! {
    /// Per-request or per-background-task project context, allowing concurrent multi-project execution.
    pub(crate) static SCOPED_PROJECT: Arc<ProjectCtx>;
}

pub(crate) struct Active {
    cancel: watch::Sender<bool>,
    cancel_mode: watch::Sender<crate::CancelMode>,
    budget_usd: Option<f64>,
    worker_restarts: crate::WorkerRestarts,
    /// The run commits into the project's own working tree, so it must run alone.
    in_place: bool,
}

/// Isolated state for one open repository in the multi-project daemon registry.
pub(crate) struct ProjectCtx {
    pub(crate) path: PathBuf,
    pub(crate) records: Records,
    pub(crate) dictionary: PathBuf,
    pub(crate) commons: PathBuf,
    pub(crate) active: Mutex<HashMap<String, Active>>,
    pub(crate) live: Arc<Live>,
    pub(crate) previews: crate::preview::Previews,
    pub(crate) reviews: Mutex<HashMap<String, tokio::task::AbortHandle>>,
}

type RunFingerprint = [(u64, u128); 4];
type SummaryCache = HashMap<(PathBuf, String), (RunFingerprint, Arc<str>, Value)>;

#[derive(Default)]
struct RunsTracker {
    seq: u64,
    /// Per `(project, run_id)` last JSON representation and the `seq` when it changed.
    entries: HashMap<(PathBuf, String), (Arc<str>, u64)>,
}

#[derive(Clone)]
struct CachedAsset {
    len: u64,
    mtime_ns: u128,
    etag: String,
    bytes: axum::body::Bytes,
    kind: &'static str,
}

pub(crate) struct App {
    /// Parent of the first project this daemon opened; new projects are created here.
    workspace: PathBuf,
    /// Registry of concurrently open repositories keyed by canonical project path.
    projects: Mutex<HashMap<PathBuf, Arc<ProjectCtx>>>,
    /// Fast-path cache mapping raw `X-Taskmaster-Project` / `?project=` hints to `Arc<ProjectCtx>`
    /// so hot project-scoped requests avoid a synchronous `canonicalize` (`real_path`) syscall.
    project_hint_cache: Mutex<HashMap<String, Arc<ProjectCtx>>>,
    /// Default project used when a request does not specify `X-Taskmaster-Project` or `?project=`.
    default_project: Mutex<PathBuf>,
    /// Preview command override from startup settings, applied to newly opened projects.
    preview_command: String,
    /// Shared approval policy applied to all open and newly opened projects.
    approvals_policy: Mutex<crate::approvals::Policy>,
    /// Optional phone-alert forwarder registered on every project's `Live::approvals`.
    alerts_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<(String, Value)>>>,
    auth: Arc<dyn Auth>,
    pub(crate) owner_auth: Arc<crate::owner_auth::OwnerAuth>,
    store: Option<Arc<dyn Store>>,
    remote: Option<Arc<dyn CommonsRemote>>,
    harness: HarnessFactory,
    web: Option<PathBuf>,
    /// In-memory cache of static web assets validated against file length & mtime.
    asset_cache: Mutex<HashMap<PathBuf, CachedAsset>>,
    /// Cached `view()` JSON + pre-serialized string for settled (inactive) runs, validated via O(1) file metadata stats.
    summary_cache: Mutex<SummaryCache>,
    /// Tracks per-run revision numbers so `GET /api/runs?since=<seq>` returns only changed rows.
    runs_tracker: Mutex<RunsTracker>,
    /// The address the API listens on, for the links that pair a device.
    addr: SocketAddr,
    /// Each harness's model list, kept so a page or a new run does not wait on five CLIs.
    providers: crate::provider_cache::ProviderCache,
    /// The editor override; the settings file's value until `POST /api/settings` changes it.
    editor: Mutex<String>,
    jobs: Arc<crate::jobs::Jobs>,
    terms: terms::Terminals,
    pub(crate) look: crate::look::Look,
    skills_root: PathBuf,
    skills_fetch: Arc<dyn crate::skills::Fetch>,
    /// Cached responses for POST requests carrying an `Idempotency-Key` header (Item 3.9).
    idempotency: Mutex<HashMap<String, IdempotencyEntry>>,
    /// What agents said in each run, for search from Ctrl+K (A7).
    run_index: Arc<crate::run_index::RunIndex>,
    /// H3: where builders are started so a daemon update can hand them on.
    holder: Option<tm_harness::hold::Holder>,
    /// Phone notifications: Web Push subscriptions and ntfy.
    push: Option<Arc<crate::push::Push>>,
    /// The routes, kept so a second listener (the local network) can serve them too.
    router: std::sync::OnceLock<Router>,
    /// The listener on the local-network address, when Connect opened one.
    network: Mutex<Option<(SocketAddr, tokio::task::JoinHandle<()>)>>,
    /// Where the phone road keeps its key, and the road itself while it is open.
    phone_link_path: Option<PathBuf>,
    phone_link: Mutex<Option<Arc<crate::phone_link::PhoneLink>>>,
    /// One change to the phone road at a time.
    phone_link_turn: tokio::sync::Mutex<()>,
    /// Force offline mode on runs started by this server.
    offline: bool,
    /// Automatic headless browser verification & web-entry checks.
    browser: bool,
    /// Standalone Computer Team sessions (Main Agent + specialist subagents).
    pub(crate) computer_team: Arc<crate::computer_team::ComputerTeamManager>,
    /// Coding threads. `None` where there is no home folder.
    pub(crate) code: Option<Arc<crate::code_threads::Threads>>,
    /// Supabase Cloud Relay state & command bridge.
    pub(crate) supabase: Arc<crate::supabase::SupabaseBridge>,
}

type IdempotencyEntry = (Instant, StatusCode, Vec<u8>);

impl Server {
    /// `<route>/pair#code=<code>` for every route to this server: this computer, and the
    /// local network and tailnet when it listens there.
    pub fn pairing_links(&self, code: &str) -> Vec<String> {
        let wide = self.app.addr.ip().is_unspecified();
        let lan = if wide { connect::lan_route() } else { None };
        let tailnet = if wide { tailscale_ipv4().ok() } else { None };
        let mut routes = connect::routes(self.app.addr, lan, tailnet);
        if let Some(net_addr) = self.app.network.lock().unwrap().as_ref().map(|(addr, _)| *addr) {
            for route in connect::routes(net_addr, None, None) {
                if !routes.iter().any(|existing| existing.url == route.url) {
                    routes.push(route);
                }
            }
        }
        routes.into_iter().map(|route| format!("{}pair#code={code}", route.url)).collect()
    }

    /// Ask every provider for its models in the background, so the first page that offers
    /// a model, and the first run, find the lists ready.
    /// H3: hand the builders of every active run to the next daemon. Their output stops being
    /// read at a line boundary, what was read reaches the transcript, and the holder keeps them
    /// for [`tm_harness::hold::KEEP_FOR`]. Returns how many it keeps. Drop the server after.
    pub async fn hand_off(&self) -> usize {
        let Some(holder) = &self.app.holder else { return 0 };
        let kept = holder.hand_off(tm_harness::hold::KEEP_FOR, std::time::Duration::from_millis(400)).await.unwrap_or_else(|err| {
            eprintln!("taskmaster: the holder did not take the agents ({err}); they stop with this daemon");
            0
        });
        let mut total_runs = 0usize;
        for ctx in self.app.all_ctxs() {
            let runs: Vec<String> = ctx.active.lock().unwrap().keys().cloned().collect();
            total_runs += runs.len();
            for run in &runs {
                ctx.live.flush(run);
            }
        }
        crate::log::note(&format!("handed {kept} agent(s) of {total_runs} run(s) to the next daemon"));
        kept
    }

    pub fn warm_providers(&self) {
        let cache = self.app.providers.clone();
        tokio::spawn(async move {
            cache.reports(false).await;
        });
    }

    pub async fn serve(options: ServerOptions) -> anyhow::Result<Self> {
        let project = options
            .project
            .real_path()
            .with_context(|| format!("cannot open {}", options.project.display()))?;
        let records = match &options.store {
            Some(store) => Records::new(store.clone()),
            None => Records::files(&project),
        };
        let listener =
            TcpListener::bind(options.bind).await.with_context(|| format!("cannot bind {}", options.bind))?;
        let addr = listener.local_addr().context("the API listener has no address")?;
        let live_store: Arc<dyn Store> = match &options.store {
            Some(store) => store.clone(),
            None => Arc::new(crate::store::FileStore::in_project(&project)),
        };
        let live = Arc::new(Live::new(live_store));
        live.approvals.set_policy(options.approvals);
        let project_for_previews = project.clone();
        let workspace = project.parent().unwrap_or(&project).to_path_buf();
        let dictionary = options.dictionary.unwrap_or_else(|| project.join(".taskmaster/dictionary"));
        let commons = options.commons.unwrap_or_else(|| project.join(".taskmaster/commons"));
        let initial_ctx = Arc::new(ProjectCtx {
            path: project.clone(),
            records,
            dictionary,
            commons,
            active: Mutex::new(HashMap::new()),
            live,
            previews: crate::preview::Previews::new(project_for_previews, options.preview_command.clone()),
            reviews: Mutex::new(HashMap::new()),
        });
        let mut projects = HashMap::new();
        projects.insert(project.clone(), initial_ctx);
        let owner_auth = Arc::new(
            crate::owner_auth::OwnerAuth::open(&project.join(".taskmaster"))
                .context("cannot initialize owner authentication store")?,
        );
        let code = crate::code_threads::home().map(|root| crate::code_threads::Threads::at(root, options.harness.clone()));
        let app = Arc::new(App {
            workspace,
            projects: Mutex::new(projects),
            project_hint_cache: Mutex::new(HashMap::new()),
            default_project: Mutex::new(project),
            preview_command: options.preview_command,
            approvals_policy: Mutex::new(options.approvals),
            alerts_tx: Mutex::new(None),
            auth: options.auth,
            owner_auth,
            store: options.store,
            remote: options.remote,
            harness: options.harness,
            web: options.web.filter(|dir| dir.join("index.html").is_file()),
            asset_cache: Mutex::new(HashMap::new()),
            summary_cache: Mutex::new(HashMap::new()),
            run_index: Arc::default(),
            runs_tracker: Mutex::new(RunsTracker::default()),
            addr,
            providers: Default::default(),
            editor: Mutex::new(options.editor),
            jobs: Arc::new(crate::jobs::Jobs::new(options.setup_planner.unwrap_or_else(crate::jobs::default_planner))),
            terms: terms::Terminals::default(),
            look: crate::look::Look::new(),
            skills_root: options.skills,
            skills_fetch: options.skills_fetch,
            idempotency: Mutex::new(HashMap::new()),
            holder: options.holder,
            push: options.push.and_then(|path| match crate::push::Push::open(&path) {
                Ok(push) => Some(Arc::new(push)),
                Err(err) => {
                    eprintln!("taskmaster: phone notifications are off: {err:#}");
                    None
                }
            }),
            router: std::sync::OnceLock::new(),
            network: Mutex::new(None),
            phone_link_path: options.phone_link,
            phone_link: Mutex::new(None),
            phone_link_turn: tokio::sync::Mutex::new(()),
            offline: options.offline,
            browser: options.browser,
            computer_team: Arc::new(crate::computer_team::ComputerTeamManager::new()),
            code,
            supabase: Arc::new(crate::supabase::SupabaseBridge::new(options.supabase)),
        });
        if let Some(code) = &app.code {
            let _ = app.computer_team.admin.set(Arc::clone(&code.admin));
            let _ = app.computer_team.code.set(Arc::clone(code));
            let host = if addr.ip().is_unspecified() { std::net::IpAddr::from([127, 0, 0, 1]) } else { addr.ip() };
            let cache = app.providers.clone();
            code.open_door(crate::code_threads::tools::Door {
                url: format!("http://{}/mcp/code", SocketAddr::new(host, addr.port())),
                bot_name: |id| crate::bots::BotStore::global().get(id).map(|b| b.name),
                engines: Box::new(move || {
                    let cache = cache.clone();
                    Box::pin(async move { cache.reports(false).await })
                }),
                limits: {
                    let app = Arc::downgrade(&app);
                    Box::new(move |engine, report| {
                        if let Some(app) = app.upgrade() {
                            app.live().usage.record_report(engine, report);
                        }
                    })
                },
            });
        }
        {
            let app_weak = Arc::downgrade(&app);
            app.jobs.set_on_provider_done(Arc::new(move |id| {
                if let Some(app) = app_weak.upgrade() {
                    app.forget_provider(id);
                }
            }));
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            if let Some(memory) = crate::long_memory::LongMemory::global() {
                let team = Arc::downgrade(&app.computer_team);
                memory.start(move || team.upgrade().map(|t| t.for_long_memory()).unwrap_or_default());
            }
            app.computer_team.recover_on_startup(Some(
                crate::job_recovery::RecoveryLaunchCtx {
                    project: app.project(),
                    live: app.live(),
                    records: app.records(),
                    rt,
                },
            ));
        }
        let (tx, rx) = oneshot::channel();
        let router = router(app.clone());
        let _ = app.router.set(router.clone());
        // Start accepting HTTP requests immediately before spawning background loops or optional LAN bind.
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });
        // Sweep interrupted review jobs asynchronously after HTTP starts accepting connections.
        {
            let app_reviews = app.clone();
            tokio::task::spawn_blocking(move || app_reviews.close_interrupted_reviews());
        }
        // H3: runs whose agents the last daemon handed to this one go on at once.
        if app.holder.is_some() {
            let app = app.clone();
            tokio::spawn(async move { app.take_over_held().await });
        }
        settle::spawn_sweeper(Arc::downgrade(&app));
        app.spawn_alerts();
        crate::scheduler::spawn_runner(Arc::downgrade(&app));
        ops::spawn_workflow_supervisor(Arc::downgrade(&app));
        crate::supabase::SupabaseBridge::spawn(app.clone());
        // Opened to LAN or Tailscale from Connect before: open it again in the background so
        // loopback readiness never waits on network interface probing.
        {
            let app_net = Arc::clone(&app);
            tokio::spawn(async move {
                let project = app_net.project();
                let mode = tokio::task::spawn_blocking(move || {
                    crate::settings::Settings::load(&project).ok().and_then(|settings| {
                        settings
                            .connect
                            .mode
                            .as_deref()
                            .filter(|m| matches!(*m, "lan" | "tailscale" | "local"))
                            .or(if settings.connect.network { Some("lan") } else { None })
                            .filter(|m| *m == "lan" || *m == "tailscale")
                            .map(str::to_string)
                    })
                })
                .await
                .ok()
                .flatten();
                if let Some(mode) = mode
                    && let Err(err) = app_net.open_network_mode(&mode).await
                {
                    eprintln!("taskmaster: the {mode} network could not be opened: {err:#}");
                }
            });
            let app = Arc::clone(&app);
            tokio::spawn(async move {
                let project = app.project();
                let on = tokio::task::spawn_blocking(move || crate::settings::Settings::load(&project).is_ok_and(|s| s.connect.anywhere)).await;
                if matches!(on, Ok(true))
                    && let Err(err) = app.open_phone_link().await
                {
                    eprintln!("taskmaster: phones cannot reach this computer from elsewhere: {err:#}");
                }
            });
        }
        let url = format!("http://{addr}/");
        crate::log::note(&format!("serving {url}"));
        Ok(Server { url, shutdown: Some(tx), task: Some(task), app })
    }
}

fn router(app: Arc<App>) -> Router {
    // 10 MiB of attachments expand to ~13.4 MiB in base64. Leave room for the prompt.
    let upload = axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024);
    let private = Router::new()
        .route("/api/runs", get(list_runs).post(create_run).layer(upload))
        .route("/api/runs/{id}", get(show_run).delete(delete_run))
        .route("/api/runs/{id}/events", get(run_events))
        .route("/api/runs/{id}/ledger", get(run_ledger))
        .route("/api/runs/{id}/changes", get(run_changes))
        .route("/api/runs/{id}/attempts/{page}", get(run_attempts))
        .route("/api/runs/{id}/screens", get(run_screens))
        .route("/api/runs/{id}/screens/{page}", get(run_screen))
        .route("/api/runs/{id}/approve", post(approve_run))
        .route("/api/runs/{id}/reject", post(reject_run))
        .route("/api/runs/{id}/resume", post(resume_run))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/runs/{id}/flags", post(settle::set_flags))
        .route("/api/runs/{id}/roles", post(switch::switch_roles))
        .route("/api/runs/{id}/handoff", post(switch::switch_roles))
        .route("/api/runs/{id}/tree", get(studio::session_tree))
        .route("/api/runs/{id}/compact", post(studio::compact_run))
        .route("/api/runs/{id}/compactions", get(studio::list_compactions))
        .route("/api/races", post(race::create_race).layer(upload))
        .route("/api/races/{id}", get(race::show_race))
        .route("/api/races/{id}/pick", post(race::pick_winner))
        .route("/api/runs/{id}/undo", post(undo_run))
        .route("/api/runs/{id}/workers/{page}/restart", post(restart_worker))
        .route("/api/search", get(web_search))
        .route("/api/providers", get(providers))
        .route("/api/providers/usage", get(provider_usage_cached))
        .route("/api/providers/usage/refresh", post(provider_usage_refresh))
        .route("/api/templates", get(templates))
        .route("/api/projects", get(list_projects).post(create_project).layer(upload))
        .route("/api/projects/open", post(open_project))
        .route("/api/runs/{id}/actions", get(desk::list_run_actions))
        .route("/api/runs/{id}/actions/{action_id}/trust", post(desk::trust_run_action))
        .route("/api/runs/{id}/actions/{action_id}/run", post(desk::run_run_action))
        .route("/api/runs/{id}/actions/processes/{proc_id}/stop", post(desk::stop_run_action_process))
        .route("/api/project-config", get(desk::project_config))
        .route("/api/project-config/trust", post(desk::trust_project_config))
        .route("/api/project-config/generate", post(desk::generate_project_config))
        .route("/api/project-config/extras", get(desk::get_project_extras).post(desk::save_project_extras))
        .route("/api/project-config/import-t3", post(desk::import_t3_actions_route))
        .route("/api/project-config/actions/{action_id}/run", post(desk::run_project_action))
        .route("/api/server", get(desk::get_server))
        .route("/api/server/start", post(desk::start_server))
        .route("/api/server/restart", post(desk::restart_server))
        .route("/api/server/stop", post(desk::stop_server))
        .route("/api/ship", get(desk::get_ship))
        .route("/api/ship/dry-run", post(desk::ship_dry_run))
        .route("/api/ship/publish", post(desk::ship_publish))
        .route("/api/hooks", get(desk::list_hooks))
        .route("/api/hooks/test", post(desk::test_hooks))
        .route("/api/dictionary", get(search_dictionary))
        .route("/api/dictionary/{key}", get(show_entry))
        .route("/api/errorography", get(errorography))
        .route("/api/errorography/sync", post(ops::sync_errorography))
        .route("/api/commons/errorography", get(ops::hub_list_errorography).post(ops::hub_submit_errorography))
        .route("/api/scorecard", get(scorecard))
        .route("/api/reviews", get(list_reviews).post(create_review))
        .route("/api/reviews/{id}", get(show_review))
        .route("/api/reviews/{id}/cancel", post(cancel_review))
        .route("/api/runs/{id}/review", post(review_run))
        .route("/api/integrations/trackers", get(desk::get_trackers).post(desk::save_tracker))
        .route("/api/integrations/trackers/{kind}", axum::routing::delete(desk::delete_tracker))
        .route("/api/issues", get(desk::list_tracker_issues))
        .route("/api/issues/read", get(desk::read_tracker_issue))
        .route("/api/runs/{id}/links", get(desk::run_links))
        .route("/api/runs/{id}/links/issue", post(desk::link_run_issue).delete(desk::unlink_run_issue))
        .route("/api/runs/{id}/links/pr", post(desk::link_run_pr).delete(desk::unlink_run_pr))
        .route("/api/runs/{id}/links/run", post(desk::link_run_run).delete(desk::unlink_run_run))
        .route("/api/commons/entries", get(commons_entries).post(commons_add))
        .route("/api/runs/{id}/agents", get(desk::agents_cached))
        .route("/api/runs/{id}/agents/{index}", get(desk::agent_entry))
        .route("/api/runs/{id}/output/stream", get(desk::command_output_stream))
        .route("/api/runs/{id}/notes", get(desk::notes).post(desk::add_note))
        .route("/api/runs/{id}/notes/batch", post(desk::add_notes_batch))
        .route("/api/runs/{id}/feedback/check", post(desk::check_feedback))
        .route("/api/runs/{id}/notes/{note}", post(desk::edit_note))
        .route("/api/runs/{id}/notes/{note}/promote", post(desk::promote_note))
        .route("/api/runs/{id}/notes/{note}/reorder", post(desk::reorder_note))
        .route("/api/runs/{id}/swarm", get(desk::get_swarm).post(desk::post_swarm))
        .route("/api/runs/{id}/rewind", post(rewind_run))
        .route("/api/runs/{id}/terminal", post(desk::terminal))
        .route("/api/runs/{id}/diff", get(desk::diff_cached))
        .route("/api/runs/{id}/diff-stats", get(desk::diff_stats))
        .route("/api/runs/{id}/tour", get(desk::review_tour))
        .route("/api/runs/{id}/hunk", post(desk::apply_run_hunk))
        .route("/api/runs/{id}/pr", post(desk::open_pr))
        .route("/api/runs/{id}/pr/prepare", get(desk::get_pr_prepare).post(desk::save_pr_prepare))
        .route("/api/runs/{id}/pr/stack", post(desk::open_stacked_prs))
        .route("/api/runs/{id}/preview", get(desk::preview).post(desk::start_preview))
        .route("/api/runs/{id}/preview/restart", post(desk::restart_preview))
        .route("/api/runs/{id}/preview/stop", post(desk::stop_preview))
        .route("/api/runs/{id}/preview/control", get(desk::preview_control))
        .route("/api/runs/{id}/preview/takeover", post(desk::preview_takeover))
        .route("/api/runs/{id}/preview/return", post(desk::preview_return))
        .route("/api/runs/{id}/preview/agent-action", post(desk::preview_agent_action))
        .route("/api/prs/hub", get(desk::pr_hub))
        .route("/api/multi-repo/tasks", get(desk::list_multi_repo_tasks).post(desk::create_multi_repo_task))
        .route("/api/multi-repo/tasks/{id}/retry", post(desk::retry_multi_repo_task))
        .route("/api/multi-repo/tasks/{id}/diff", get(desk::multi_repo_task_diff))
        .route("/api/multi-repo/tasks/{id}/cleanup", post(desk::cleanup_multi_repo_task))
        .route(
            "/api/multi-repo/tasks/{id}/repos/{repo_id}/pr/prepare",
            get(desk::multi_repo_get_pr_prepare).post(desk::multi_repo_save_pr_prepare),
        )
        .route("/api/multi-repo/tasks/{id}/repos/{repo_id}/pr", post(desk::multi_repo_open_pr))
        .route("/api/runs/{id}/preview/capture", post(desk::preview_capture))
        .route("/api/runs/{id}/preview/record", post(desk::preview_record))
        .route("/api/runs/{id}/preview/cookies", post(desk::preview_cookies))
        .route("/api/runs/{id}/preview/forwards", get(desk::preview_forwards_list).post(desk::preview_forwards_start))
        .route("/api/runs/{id}/preview/forwards/{fid}/stop", post(desk::preview_forwards_stop))
        .route("/api/approvals", get(desk::approvals))
        .route("/api/approvals/{id}/{decision}", post(desk::decide))
        .route("/api/settings", get(desk::settings).post(desk::update_settings))
        .route("/api/settings/export", get(desk::export_settings))
        .route("/api/settings/import", post(desk::import_settings))
        .route("/api/settings/reset", post(desk::reset_settings))
        .route("/api/logs", get(desk::logs))
        .route("/api/editors", get(desk::editors))
        .route("/api/open", post(desk::open))
        .route("/api/paths", post(desk::paths))
        .route("/api/file", get(desk::file).post(desk::save_file))
        .route("/api/file/raw", get(desk::file_raw))
        .route("/api/files", get(desk::files_cached))
        .route("/api/grep", get(desk::grep))
        .route("/api/code", get(code::overview))
        .route("/api/code/projects", post(code::add_project).delete(code::drop_project))
        .route("/api/code/find", get(code::find))
        .route("/api/code/branches", get(code_git::project_branches))
        .route("/api/code/engine", get(code::engine))
        .route("/api/code/search", get(code::search))
        .route("/api/code/attached", get(code::attached))
        .route("/api/code/attach", post(code::attach).layer(upload))
        .route("/api/code/threads", post(code::start))
        .route("/api/code/threads/{id}", axum::routing::patch(code::change).delete(code::delete))
        .route("/api/code/threads/{id}/log", get(code::log))
        .route("/api/code/threads/{id}/entries/{n}", get(code::entry))
        .route("/api/code/threads/{id}/say", post(code::say))
        .route("/api/code/threads/{id}/stop", post(code::stop))
        .route("/api/code/threads/{id}/asks/{ask}", post(code::answer))
        .route("/api/code/threads/{id}/queue/{at}", axum::routing::delete(code::unqueue).post(code::arrange))
        .route("/api/code/threads/{id}/compact", post(code::compact))
        .route("/api/code/threads/{id}/rewind", post(code::rewind))
        .route("/api/code/threads/{id}/split", post(code::split))
        .route("/api/code/threads/{id}/later", post(code::later))
        .route("/api/code/threads/{id}/diff", get(code_git::diff))
        .route("/api/code/threads/{id}/commits", get(code_git::commits))
        .route("/api/code/threads/{id}/branches", get(code_git::thread_branches))
        .route("/api/code/threads/{id}/branch", post(code_git::switch_branch))
        .route("/api/code/threads/{id}/own-branch", post(code_git::own_branch))
        .route("/api/code/threads/{id}/restore", post(code::restore))
        .route("/api/code/threads/{id}/git", get(code::git))
        .route("/api/code/threads/{id}/actions", get(code_run::list).post(code_run::keep))
        .route("/api/code/threads/{id}/actions/{action}", post(code_run::run).delete(code_run::drop))
        .route("/api/code/threads/{id}/look", post(code_look::open))
        .route("/api/code/threads/{id}/tree", get(code::tree))
        .route("/api/code/threads/{id}/file", get(code::file).post(code::save_file).layer(upload))
        .route("/api/code/threads/{id}/picture", get(code::picture))
        .route("/api/code/threads/{id}/commit", post(code::commit))
        .route("/api/code/threads/{id}/merge", post(code::merge))
        .route("/api/code/threads/{id}/update", post(code::update))
        .route("/api/code/threads/{id}/pull-request", post(code::pull_request))
        .route("/api/code/threads/{id}/ship", post(code_pull::ship).delete(code_pull::clear_or_stop_ship))
        .route("/api/code/threads/{id}/words", post(code_pull::words))
        .route("/api/code/threads/{id}/pull", get(code_pull::pull))
        .route("/api/code/threads/{id}/pull/log", get(code_pull::pull_log))
        .route("/api/code/threads/{id}/pull/merge", post(code_pull::pull_merge))
        .route("/api/code/threads/{id}/pull/ready", post(code_pull::pull_ready))
        .route("/api/code/threads/{id}/pull/reply", post(code_pull::pull_reply))
        .route("/api/code/threads/{id}/pull/watch", post(code_pull::pull_watch))
        .route("/api/code/pulls", get(code_pull::pulls))
        .route("/api/terminals", get(terms::list).post(terms::open))
        .route("/api/terminals/{id}/input", post(terms::input))
        .route("/api/terminals/{id}/resize", post(terms::resize))
        .route("/api/terminals/{id}/close", post(terms::close))
        .route("/api/skills", get(skills::list))
        .route("/api/skills/search", get(skills::search))
        .route("/api/skills/updates", get(skills::updates))
        .route("/api/skills/install", post(skills::install))
        .route("/api/skills/{name}/enable", post(skills::enable))
        .route("/api/skills/{name}/update", post(skills::update))
        .route("/api/skills/{name}/remove", post(skills::remove))
        .route("/api/skills/{name}/import", post(skills::import))
        .route("/api/skills/import-all", post(skills::import_all))
        .route("/api/plugins", get(skills::list_plugins))
        .route("/api/plugins/import", post(skills::import_plugin))
        .route("/api/gh", get(desk::gh_status))
        .route("/api/gh/pr/{number}", get(desk::gh_pr))
        .route("/api/hosts", get(hosts::list).post(hosts::connect))
        .route("/api/hosts/{id}", axum::routing::delete(hosts::forget))
        .route("/api/hosts/{id}/repos", post(hosts::create_repo))
        .route("/api/git", get(hosts::git_state))
        .route("/api/git/status", get(hosts::git_status))
        .route("/api/git/branches", get(hosts::git_branches))
        .route("/api/git/checkout", post(hosts::git_checkout))
        .route("/api/git/branch/delete", post(hosts::git_delete_branch))
        .route("/api/git/stage", post(hosts::git_stage))
        .route("/api/git/unstage", post(hosts::git_unstage))
        .route("/api/git/discard", post(hosts::git_discard))
        .route("/api/git/commit", post(hosts::git_commit))
        .route("/api/git/stash", get(hosts::git_stash_list).post(hosts::git_stash_push))
        .route("/api/git/stash/apply", post(hosts::git_stash_apply))
        .route("/api/git/stash/drop", post(hosts::git_stash_drop))
        .route("/api/git/conflicts/resolve", post(hosts::git_resolve_conflict))
        .route("/api/git/abort", post(hosts::git_abort))
        .route("/api/git/diff", get(hosts::git_working_diff))
        .route("/api/git/hunk", post(hosts::git_hunk))
        .route("/api/git/remote", post(hosts::set_remote))
        .route("/api/git/push", post(hosts::push))
        .route("/api/git/clone", post(hosts::clone))
        .route("/api/setup", get(setup::overview))
        .route("/api/setup/local-llms", get(setup::local_llms))
        .route("/api/setup/providers/{id}/key", post(setup::set_provider_key))
        .route("/api/setup/providers/{id}/endpoint", post(setup::set_provider_endpoint))
        .route("/api/setup/providers/{id}/{action}", post(setup::provider_action))
        .route("/api/setup/runtimes/{id}/install", post(setup::runtime_install))
        .route("/api/setup/jobs/{id}", get(setup::job))
        .route("/api/setup/jobs/{id}/input", post(setup::input))
        .route("/api/setup/jobs/{id}/cancel", post(setup::cancel))
        .route("/api/atlas", get(studio::atlas))
        .route("/api/doctor", get(studio::doctor))
        .route("/api/policy", get(studio::get_policy).post(studio::save_policy))
        .route("/api/runs/{id}/plan", post(studio::update_plan))
        .route("/api/runs/{id}/checkpoints", get(studio::checkpoints))
        .route("/api/runs/{id}/fork", post(studio::fork_run))
        .route("/api/runs/{id}/bundle", get(studio::bundle))
        .route("/api/runs/{id}/share", post(studio::create_share_link))
        .route("/api/shares", get(studio::list_shares))
        .route("/api/shares/{id}/revoke", post(studio::revoke_share))
        .route("/api/runs/{id}/preview/portal", post(desk::create_preview_portal))
        .route("/api/runs/{id}/preview/portals", get(desk::list_preview_portals))
        .route("/api/runs/{id}/preview/portals/{portal_id}/revoke", post(desk::revoke_preview_portal))
        .route("/api/metrics/spend", get(ops::monthly_spend))
        .route("/api/interactions", get(ops::list_interactions))
        .route("/api/interactions/{id}", post(ops::respond_interaction))
        .route("/api/update/check", get(ops::check_update))
        .route("/api/update/apply", post(ops::apply_update))
        .route("/api/update/progress", get(ops::update_progress))
        .route("/api/computer/status", get(ops::computer_status))
        .route("/api/computer/toggle", post(ops::computer_toggle))
        .route("/api/computer/mode", post(ops::computer_mode))
        .route("/api/computer/virtual/stop", post(ops::computer_virtual_stop))
        .route("/api/computer/virtual/login", post(ops::computer_virtual_login))
        .route("/api/research/library", post(workspace::research))
        .route("/api/swarm/report", post(workspace::report))
        .route("/api/workspace/handoff", post(workspace::handoff))
        .route("/api/computer/screen", post(ops::computer_screen))
        .route("/api/computer/screen/stream", get(ops::desktop_stream))
        .route("/api/computer/act", post(ops::computer_act))
        .route("/api/computer/wayland/connect", post(ops::computer_wayland_connect))
        .route(
            "/api/computer/sessions",
            get(ops::list_computer_sessions)
                .post(ops::start_computer_session)
                .delete(ops::clear_computer_sessions),
        )
        .route("/api/computer/sessions/batch", post(ops::batch_computer_sessions))
        .route(
            "/api/computer/sessions/{id}",
            get(ops::get_computer_session).delete(ops::delete_computer_session),
        )
        .route("/api/computer/search", get(ops::search_computer_sessions))
        .route("/api/computer/sessions/{id}/resume", post(ops::resume_computer_session))
        .route("/api/computer/sessions/{id}/cancel", post(ops::cancel_computer_session))
        .route("/api/computer/sessions/{id}/ask", post(ops::ask_computer_session))
        .route("/api/computer/sessions/{id}/steer", post(ops::steer_computer_session))
        .route("/api/computer/sessions/{id}/talk", post(ops::talk_computer_session))
        .route(
            "/api/computer/logs",
            get(ops::get_computer_logs).delete(ops::clear_computer_logs),
        )
        .route("/api/computer/logs/export", get(ops::export_computer_logs))
        .route(
            "/api/computer/files",
            post(ops::upload_computer_file)
                .layer(axum::extract::DefaultBodyLimit::max(36 * 1024 * 1024)),
        )
        .route("/api/computer/activity", get(everyday::activity))
        .route("/api/computer/activity/{id}", get(everyday::activity_one))
        .route("/api/computer/activity/{id}/undo", post(everyday::undo))
        .route("/api/computer/first", get(everyday::first))
        .route("/api/computer/first/sort", post(everyday::sort))
        .route("/api/setup/local-model", get(everyday::local_model).post(everyday::fetch_local_model))
        .route("/api/computer/demo", get(everyday::demo))
        .route("/api/computer/demo/{step}", post(everyday::demo_step))
        .route("/api/computer/recipes", get(everyday::list_recipes).post(everyday::save_recipe))
        .route("/api/computer/recipes/{id}", axum::routing::delete(everyday::remove_recipe))
        .route("/api/computer/recipes/{id}/run", post(everyday::run_recipe))
        .route("/api/bots/import", post(everyday::import_bot))
        .route("/api/bots/{id}/share", get(everyday::share_bot))
        .route("/api/extension/seen", post(everyday::seen_in_chrome))
        .route("/api/computer/browse", get(ops::browse_files))
        .route("/api/computer/browse/thumb", get(ops::browse_thumb))
        .route("/api/computer/browse/json", get(ops::browse_json))
        .route("/api/computer/files/pick", post(ops::pick_computer_file))
        .route("/api/computer/docs", get(ops::list_computer_docs))
        .route("/api/computer/docs/{id}", get(ops::get_computer_doc))
        .route("/api/computer/docs/{id}/open", post(ops::open_computer_doc))
        .route("/api/egress", get(ops::egress_log))
        .route("/api/gc", post(ops::run_gc))
        .route("/api/runners", get(ops::list_runners).post(ops::upsert_runner))
        .route("/api/runners/{id}/remove", post(ops::remove_runner))
        .route("/api/runners/{id}/probe", post(ops::probe_runner))
        .route("/api/runners/enroll", post(ops::enroll_runner))
        .route("/api/runners/enrolled", get(ops::list_enrolled_runners))
        .route("/api/runners/enrolled/{id}/revoke", post(ops::revoke_enrolled_runner))
        .route("/api/runners/{id}/dispatch", post(ops::dispatch_runner_job))
        .route("/api/environments", get(ops::list_environments).post(ops::upsert_environment))
        .route("/api/environments/{id}/remove", post(ops::remove_environment))
        .route("/api/mcp", get(ops::list_mcp).post(ops::upsert_mcp))
        .route("/api/mcp/discover", get(ops::discover_mcp))
        .route("/api/mcp/import", post(ops::import_mcp))
        .route("/api/mcp/presets", get(ops::mcp_presets))
        .route("/api/mcp/preset", post(ops::install_mcp_preset))
        .route("/api/mcp/registry", get(ops::mcp_registry_search))
        .route("/api/mcp/elicitations", get(ops::list_mcp_elicitations))
        .route("/api/mcp/elicitations/{id}/respond", post(ops::respond_mcp_elicitation))
        .route("/api/mcp/{name}/remove", post(ops::remove_mcp))
        .route("/api/mcp/{name}/probe", post(ops::probe_mcp))
        .route("/api/mcp/{name}/pin", post(ops::pin_mcp_schema))
        .route("/api/mcp/{name}/tools/classes", get(ops::list_mcp_tool_classes))
        .route("/api/mcp/{name}/tools/class", post(ops::set_mcp_tool_class))
        .route("/api/mcp/{name}/tools/call", post(ops::call_mcp_tool_api))
        .route("/api/mcp/{name}/resources", get(ops::list_mcp_resources))
        .route("/api/mcp/{name}/resources/read", post(ops::read_mcp_resource))
        .route("/api/mcp/{name}/prompts", get(ops::list_mcp_prompts))
        .route("/api/mcp/{name}/prompts/get", post(ops::get_mcp_prompt))
        .route("/api/mcp/{name}/tasks/get", post(ops::get_mcp_task))
        .route("/api/mcp/{name}/tasks/cancel", post(ops::cancel_mcp_task))
        .route("/api/mcp/{name}/oauth/start", post(ops::mcp_oauth_start))
        .route("/api/mcp/{name}/oauth/disconnect", post(ops::mcp_oauth_disconnect))
        .route("/api/rules", get(ops::get_rules_status))
        .route("/api/rules/sync", post(ops::sync_rules_files))
        .route("/api/rules/context-pack", get(ops::get_context_pack))
        .route("/api/runs/{id}/otel", get(ops::export_run_otel))
        .route("/api/runs/{id}/pr/watch", get(ops::get_pr_watch).post(ops::set_pr_watch))
        .route("/api/notifications", get(ops::get_notifications).post(ops::update_notifications))
        .route("/api/notifications/test", post(ops::test_notification))
        .route("/api/notifications/feed", get(ops::get_notifications_feed_cached))
        .route("/api/notifications/read", post(ops::mark_notifications_read))
        .route("/api/notifications/clear", post(ops::clear_notifications_feed))
        .route("/api/schedules", get(ops::list_schedules).post(ops::upsert_schedule))
        .route("/api/schedules/{id}/toggle", post(ops::toggle_schedule))
        .route("/api/schedules/{id}/remove", post(ops::remove_schedule))
        .route("/api/schedules/{id}/run", post(ops::run_schedule))
        .route("/api/computer/routines", get(ops::list_computer_routines).post(ops::upsert_computer_routine))
        .route("/api/computer/routines/history", get(ops::list_computer_routine_history))
        .route("/api/computer/routines/preview", post(ops::preview_watch))
        .route("/api/computer/routines/clear-completed", post(ops::clear_completed_computer_routines))
        .route("/api/computer/routines/{id}/toggle", post(ops::toggle_computer_routine))
        .route("/api/computer/routines/{id}/remove", post(ops::remove_computer_routine))
        .route("/api/computer/routines/{id}/run", post(ops::run_computer_routine))
        .route("/api/computer/routines/{id}/relay", post(ops::relay_computer_routine))
        .route("/api/computer/waits", get(crate::waits::api_list_waits))
        .route("/api/computer/waits/{id}", axum::routing::delete(crate::waits::api_delete_wait))
        .route("/api/computer/settings", get(ops::get_computer_settings).post(ops::update_computer_settings))
        .route("/api/computer/macros", get(ops::list_computer_macros))
        .route("/api/computer/macros/{name}/run", post(ops::run_computer_macro))
        .route("/api/computer/macros/{name}/remove", post(ops::remove_computer_macro))
        .route("/api/computer/open-file", post(ops::open_computer_file))
        .route("/api/voice/prepare", post(duplex::prepare))
        .route("/api/voice/duplex", get(duplex::connect))
        .route("/api/voice/conversation", post(ops::voice_conversation))
        .route("/api/computer/voice/speak", post(ops::computer_voice_speak))
        .route(
            "/api/computer/voice/transcribe",
            post(ops::computer_voice_transcribe).layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024)),
        )
        .route("/api/issues/parse", post(ops::parse_issue))
        .route("/api/memories", get(ops::list_user_memories).post(ops::upsert_user_memory))
        .route("/api/memories/{id}/delete", post(ops::delete_user_memory))
        .route("/api/memory/long", get(recall::status).post(recall::change))
        .route("/api/memory/long/search", get(recall::search))
        .route("/api/memory/long/items/{id}", get(recall::item).delete(recall::forget))
        .route("/api/memory/long/forget-all", post(recall::forget_all))
        .route("/api/memory/long/model", post(recall::fetch_model))
        .route("/api/bots", get(ops::list_bots).post(ops::upsert_bot))
        .route("/api/bots/converse", post(ops::create_bot_converse))
        .route("/api/bots/{id}", post(ops::update_bot))
        .route("/api/bots/{id}/clone", post(ops::clone_bot))
        .route("/api/bots/{id}/pin", post(ops::pin_bot))
        .route("/api/bots/{id}/afk", post(ops::afk_bot))
        .route("/api/bots/{id}/reset", post(ops::reset_bot))
        .route("/api/bots/{id}/delete", post(ops::delete_bot))
        .route("/api/inbox/bots", get(ops::bot_inbox))
        .route("/api/bots/{id}/cards", get(ops::list_bot_cards))
        .route("/api/bots/{id}/cards/{card}/answer", post(ops::answer_bot_card))
        .route("/api/bots/{id}/cards/{card}/send", post(ops::send_bot_draft_card))
        .route("/api/bots/{id}/pages", get(ops::list_bot_pages))
        .route("/api/bots/{id}/pages/{page}", get(ops::get_bot_page))
        .route("/api/bots/{id}/tasks", get(ops::list_bot_tasks))
        .route("/api/bots/{id}/watches/runs", get(ops::list_bot_watch_runs))
        .route("/api/runs/{id}/attachments", get(ops::list_attachments).post(ops::add_attachment).layer(upload))
        .route("/api/runs/{id}/pr/status", get(ops::pr_status))
        .route("/api/runs/{id}/pr/sync", post(ops::pr_sync))
        .route("/api/runs/{id}/contracts/propose", post(ops::propose_contract))
        .route("/api/scorecard/stratified", get(ops::stratified_scorecard))
        .route("/api/ops/pressure", get(ops::host_pressure))
        .route("/api/voice/status", get(ops::voice_status))
        .route("/api/voice/install", post(ops::voice_install))
        .route("/api/voice/warm", post(ops::voice_warm))
        .route("/api/dexter/status", get(ops::dexter_status))
        .route("/api/dexter/install", post(ops::dexter_install))
        .route("/api/dexter/start", post(ops::dexter_start))
        .route("/api/dexter/stop", post(ops::dexter_stop))
        .route("/api/t3-code/status", get(ops::t3_code_status))
        .route("/api/t3-code/connect", post(ops::t3_code_connect))
        .route("/api/t3-code/sync", post(ops::t3_code_sync))
        .route("/api/t3-code/threads", get(ops::t3_code_threads))
        .route("/api/t3-code/prompt", post(ops::t3_code_prompt))
        .route("/api/t3-code/environments", get(ops::t3_code_environments))
        .route("/api/voice/route", post(ops::voice_route))
        .route("/api/voice/latency", post(ops::record_voice_latency))
        .route("/api/hosts/discover", get(ops::discover_hosts))
        .route("/api/ops/snapshot/windows", get(ops::os_windows))
        .route("/api/ops/snapshot", post(ops::os_snapshot))
        .route("/api/ops/processes", get(ops::list_processes))
        .route("/api/ops/processes/{pid}/signal", post(ops::signal_process))
        .route("/api/ops/storage", get(ops::storage_report))
        .route("/api/ops/storage/cleanup", post(ops::storage_cleanup))
        .route("/api/history/external", get(ops::list_external_sessions))
        .route("/api/history/import", post(ops::import_external_session))
        .route("/api/workflows", get(ops::list_workflows).post(ops::upsert_workflow))
        .route("/api/workflows/{id}", axum::routing::delete(ops::delete_workflow))
        .route("/api/workflows/{id}/trigger", post(ops::trigger_workflow))
        .route("/api/workflows/executions/{id}/recover", post(ops::recover_workflow_execution))
        .route("/api/workflows/executions/{id}/approve", post(ops::approve_workflow_execution))
        .route("/api/ops/cred-proxy/rules", get(ops::list_cred_rules).post(ops::upsert_cred_rule))
        .route("/api/ops/cred-proxy/rules/{id}", axum::routing::delete(ops::delete_cred_rule))
        .route("/api/ops/cred-proxy/request", post(ops::cred_proxy_request))
        .route("/api/providers/pricing", get(ops::list_pricing).post(ops::upsert_pricing))
        .route("/api/providers/pricing/{id}", axum::routing::delete(ops::delete_pricing))
        .route("/api/simulators", get(desk::simulators_list))
        .route("/api/simulators/open", post(desk::simulators_open))
        .route("/api/simulators/close", post(desk::simulators_close))
        .route("/api/simulators/screenshot", post(desk::simulators_screenshot))
        .route("/api/simulators/act", post(desk::simulators_act))
        .route("/api/eval/suite", get(ops::eval_suite))
        .route("/api/eval/runs", get(ops::list_eval_runs))
        .route("/api/eval/run", post(ops::run_eval))
        .route("/api/rsi/draft", get(crate::rsi::draft_get).post(crate::rsi::draft_post))
        .route("/api/rsi/report", post(crate::rsi::report))
        .route("/api/web-access", get(ops::get_web_access).post(ops::update_web_access))
        .route("/api/web-access/cache/clear", post(ops::clear_web_cache))
        .route("/api/acp/agents", get(ops::list_acp_agents).post(ops::upsert_acp_agent))
        .route("/api/acp/agents/delete", post(ops::delete_acp_agent))
        .route("/api/native-providers", get(ops::list_native_providers).post(ops::upsert_native_provider))
        .route("/api/native-providers/delete", post(ops::delete_native_provider))
        .route("/api/models/catalog", get(ops::models_catalog))
        .route("/api/connect", get(connect::overview))
        .route("/api/connect/network", post(connect::set_network))
        .route("/api/connect/anywhere", post(connect::set_anywhere))
        .route("/api/connect/supabase", get(connect::supabase_status).post(connect::supabase_configure))
        .route("/api/connect/supabase/migration", get(connect::supabase_migration))
        .route("/api/connect/supabase/disconnect", post(connect::supabase_disconnect))
        .route("/api/connect/supabase/sync", post(connect::supabase_sync))
        .route("/api/connect/supabase/pair", post(connect::supabase_pair))
        .route("/api/connect/supabase/phones/{id}/revoke", post(connect::supabase_revoke_phone))
        .route("/api/extension/status", get(extension::status))
        .route("/api/extension/config", post(extension::update_config))
        .route("/api/extension/stream", get(extension::stream))
        .route("/api/extension/hello", post(extension::hello))
        .route("/api/extension/reply", post(extension::reply))
        .route("/api/extension/command", post(extension::command))
        .route("/api/extension/screen", get(extension::screen))
        .route("/api/push", get(alerts::push_view))
        .route("/api/push/subscribe", post(alerts::subscribe))
        .route("/api/push/unsubscribe", post(alerts::unsubscribe))
        .route("/api/push/ntfy", post(alerts::set_ntfy))
        .route("/api/push/phone", post(alerts::phone))
        .route("/api/push/test", post(alerts::test))
        .route("/api/pairing", post(connect::create_pairing))
        .route("/api/devices", get(connect::devices))
        .route("/api/phone/app", get(phone_app::overview))
        .route("/api/phone/notes", get(alerts::phone_notes))
        .route("/api/phone/call", post(calls::call).layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/api/phone/app/page", get(phone_app::page))
        .route("/api/phone/app/apk", get(phone_app::apk))
        .route("/api/devices/agent", post(connect::mint_agent))
        .route("/api/devices/{id}/rename", post(connect::rename_device))
        .route("/api/devices/{id}/scopes", post(connect::set_device_scopes).patch(connect::set_device_scopes))
        .route("/api/devices/{id}/revoke", post(connect::revoke_device))
        .route("/api/auth/password", post(auth_api::change_password))
        .route("/api/auth/sessions", get(auth_api::list_sessions))
        .route("/api/auth/sessions/{id}/revoke", post(auth_api::revoke_session))
        .route("/api/auth/public-url", post(auth_api::set_public_url))
        .route("/api/admin", get(code::admin_asks))
        .route("/api/admin/{id}", post(code::admin_answer))
        .route("/mcp", post(connect::mcp).get(connect::mcp_no_stream))
        .route("/mcp/up/{name}", post(ops::mcp_gateway_up))
        .route("/api/runs/{id}/web", get(ops::run_web_activity))
        .route("/api/search/runs", get(search_runs))
        .route_layer(middleware::from_fn_with_state(app.clone(), idempotency_guard))
        .route_layer(middleware::from_fn_with_state(app.clone(), scope_project))
        .route_layer(middleware::from_fn_with_state(app.clone(), guard));
    Router::new()
        .route("/metrics", get(ops::prometheus_metrics))
        .route("/api/runs/{id}/stream", get(run_stream))
        .route("/api/computer/sessions/{id}/stream", get(computer_session_stream))
        .route("/api/runs/{id}/preview/proxy", get(desk::preview_proxy_root))
        .route("/api/runs/{id}/preview/proxy/", get(desk::preview_proxy_root))
        .route("/api/runs/{id}/preview/proxy/{*path}", get(desk::preview_proxy_path))
        .route("/api/server/proxy", get(desk::server_proxy_root))
        .route("/api/server/proxy/", get(desk::server_proxy_root))
        .route("/api/server/proxy/{*path}", get(desk::server_proxy_path))
        .route("/api/setup/jobs/{id}/stream", get(setup::stream_job))
        .route("/api/terminals/{id}/stream", get(terms::stream))
        .route("/mcp/code", post(code::mcp).get(connect::mcp_no_stream))
        .route("/api/code/events", get(code::events))
        .route("/api/code/threads/{id}/stream", get(code::stream))
        .route("/api/computer/docs/{id}/pages/{page}", get(ops::computer_doc_page))
        .route("/api/computer/docs/{id}/download", get(ops::download_computer_doc))
        .route("/api/computer/triggers/{token}", post(ops::fire_computer_webhook))
        .route("/api/workflows/{id}/webhook", post(ops::webhook_workflow))
        .route("/get", get(phone_app::get_page))
        .route("/get/taskmaster.apk", get(phone_app::apk))
        .route("/get/icon.png", get(phone_app::icon))
        .route("/api/health", get(health))
        .route("/api/pair", post(pair))
        .route("/api/auth/status", get(auth_api::status))
        .route("/api/auth/setup", post(auth_api::setup))
        .route("/api/auth/login", post(auth_api::login))
        .route("/api/auth/logout", post(auth_api::logout))
        .route("/api/share/{id}", get(studio::read_public_share))
        .route("/api/share/{id}/comments", post(studio::post_public_share_comment))
        .route("/api/mcp/oauth/callback", get(ops::mcp_oauth_callback))
        .route("/api/mcp/oauth/client-metadata.json", get(ops::mcp_client_metadata))
        .route("/api/runners/register", post(ops::register_runner))
        .route("/api/runners/{id}/heartbeat", post(ops::runner_heartbeat))
        .route("/api/runners/{id}/jobs/poll", post(ops::runner_poll_job))
        .route("/api/runners/{id}/jobs/{job_id}/report", post(ops::runner_report_job))
        .route("/portal/{token}", get(desk::portal_proxy_root).post(desk::portal_proxy_root))
        .route("/portal/{token}/", get(desk::portal_proxy_root).post(desk::portal_proxy_root))
        .route("/portal/{token}/{*path}", get(desk::portal_proxy_path).post(desk::portal_proxy_path))
        .route("/skill.md", get(connect::skill))
        .merge(private)
        .fallback(frontend)
        .layer(middleware::from_fn(json_errors))
        .layer(middleware::from_fn(cors))
        .with_state(app)
}

// Access.

fn required_scope(method: &Method, path: &str) -> &'static str {
    if matches!(path, "/api/voice/duplex" | "/api/voice/prepare") { return "runs:write"; }
    if path.starts_with("/api/connect/supabase") || matches!(path,
        "/api/connect/network" | "/api/connect/anywhere" | "/api/t3-code/connect" | "/api/t3-code/sync"
        // The person's own folders are for their own app, not for a device that may only read runs.
        | "/api/computer/browse" | "/api/computer/browse/thumb" | "/api/computer/browse/json" | "/api/computer/files/pick" | "/api/code/projects") {
        return "admin";
    }
    if path.starts_with("/api/admin/") {
        return "admin";
    }
    if *method == Method::GET || *method == Method::HEAD || path == "/api/auth/logout" {
        return "read";
    }
    if path.starts_with("/api/approvals") || path.starts_with("/api/interactions") {
        return "approve";
    }
    if path.starts_with("/api/devices")
        || path == "/api/pairing"
        || path.starts_with("/api/auth/")
        || path.starts_with("/api/settings")
        || path == "/api/policy"
    {
        return "admin";
    }
    "runs:write"
}

async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    match auth_api::identify_request(&app, request.headers()) {
        // An outside agent's token is for the MCP server only: it cannot pair devices,
        // revoke them, or read the rest of the API.
        Some((principal, _))
            if principal.is_agent()
                && request.uri().path() != "/mcp"
                && !request.uri().path().starts_with("/mcp/up/") =>
        {
            fail(StatusCode::FORBIDDEN, "an agent token works only on /mcp").into_response()
        }
        Some((principal, _))
            if !principal.allows(required_scope(request.method(), request.uri().path())) =>
        {
            let scope = required_scope(request.method(), request.uri().path());
            fail(
                StatusCode::FORBIDDEN,
                format!("token lacks `{scope}` permission scope for this action"),
            )
            .into_response()
        }
        Some((_, Some(id)))
            if request.method() == Method::POST && !auth_api::csrf_ok_for_cookie(request.headers(), &id) =>
        {
            fail(StatusCode::FORBIDDEN, "CSRF validation failed for cookie-authenticated POST").into_response()
        }
        Some(_) => next.run(request).await,
        None => fail(StatusCode::UNAUTHORIZED, "a token is required").into_response(),
    }
}

fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Ok(s), Some(v)) = (
                    std::str::from_utf8(&bytes[i + 1..i + 3]),
                    std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()),
                ) {
                    let _ = s;
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn extract_project_hint(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(val) = headers
        .get("x-taskmaster-project")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(val.to_string());
    }
    if let Some(qs) = query {
        for pair in qs.split('&') {
            if let Some(val) = pair.strip_prefix("project=") {
                let decoded = percent_decode_query(val);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

/// Bind `SCOPED_PROJECT` for authenticated requests specifying `X-Taskmaster-Project` or `?project=`.
async fn scope_project(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let hint = extract_project_hint(request.headers(), request.uri().query());
    let Some(raw) = hint else {
        return next.run(request).await;
    };
    match app.resolve_project_ctx(&raw) {
        Ok(ctx) => SCOPED_PROJECT.scope(ctx, next.run(request)).await,
        Err(err) => err.into_response(),
    }
}

/// Replay cached JSON responses for POST requests repeating an `Idempotency-Key` header (Item 3.9).
async fn idempotency_guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let Some(raw_key) = request
        .headers()
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|k| !k.is_empty() && k.len() <= 128)
        .map(str::to_string)
    else {
        return next.run(request).await;
    };
    let cache_key = format!("{}::{}::{}", app.project().display(), request.uri().path(), raw_key);
    let ttl = Duration::from_secs(600);
    {
        let mut cache = app.idempotency.lock().unwrap();
        cache.retain(|_, (at, _, _)| at.elapsed() < ttl);
        if let Some((_, status, body)) = cache.get(&cache_key) {
            return (*status, [(header::CONTENT_TYPE, "application/json")], body.clone()).into_response();
        }
    }
    let response = next.run(request).await;
    let status = response.status();
    if status.is_success() {
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024).await.unwrap_or_default().to_vec();
        {
            let mut cache = app.idempotency.lock().unwrap();
            if cache.len() >= 256 {
                cache.clear();
            }
            cache.insert(cache_key, (Instant::now(), status, bytes.clone()));
        }
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    response
}

pub(super) fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
}

impl App {
    /// Identify a caller from `Authorization: Bearer`, signed `tm_session` cookie, or `?token=`.
    pub(crate) fn identify_any(
        &self,
        headers: &HeaderMap,
        query_token: Option<&str>,
    ) -> Option<crate::auth::Principal> {
        if let Some((p, _)) = auth_api::identify_request(self, headers) {
            return Some(p);
        }
        let tok = query_token.map(str::trim).filter(|s| !s.is_empty())?;
        if let Some(id) = self.owner_auth.identify_bearer(tok) {
            return Some(id.principal);
        }
        self.auth.identify(tok)
    }
}

/// A frontend served from somewhere else (a dev server, a desktop or phone shell) may
/// call the API. Access is by bearer token, not cookies, so any origin is safe to allow.
async fn cors(request: Request, next: Next) -> Response {
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight { StatusCode::NO_CONTENT.into_response() } else { next.run(request).await };
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type, idempotency-key, if-none-match, x-taskmaster-project, x-tm-csrf"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("etag"),
    );
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
    response
}

/// Every error under `/api` is `{"error": "<what went wrong>"}`, including the ones the
/// framework makes before a handler runs (a body that is not JSON, a number that is not
/// one, a method the route does not take).
async fn json_errors(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let response = next.run(request).await;
    if !api || !(response.status().is_client_error() || response.status().is_server_error()) {
        return response;
    }
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if json {
        return response;
    }
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    let message = if text.is_empty() { parts.status.canonical_reason().unwrap_or("error").to_lowercase() } else { text };
    let mut headers = parts.headers;
    headers.remove(header::CONTENT_LENGTH);
    headers.remove(header::CONTENT_TYPE);
    let mut reply = (parts.status, Json(json!({ "error": message }))).into_response();
    reply.headers_mut().extend(headers);
    reply
}

#[derive(Debug)]
pub(crate) struct ApiError(StatusCode, pub(crate) String);

pub(crate) fn fail(status: StatusCode, message: impl Into<String>) -> ApiError {
    ApiError(status, message.into())
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }
}

pub(crate) type Reply = Result<Response, ApiError>;

pub(crate) fn ok(body: Value) -> Reply {
    Ok(Json(body).into_response())
}

pub(crate) fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| raw == etag || raw.split(',').any(|part| part.trim() == etag))
}

/// The tag is the content itself. Counters start again with the daemon, and a browser that kept a
/// reply from before a restart would then be told that nothing changed.
pub(crate) fn content_etag(bytes: &[u8]) -> String {
    format!("W/\"{}\"", crate::preview_codec::sha256_short(bytes))
}

pub(crate) fn json_bytes_reply(
    headers: &HeaderMap,
    etag: Option<&str>,
    bytes: axum::body::Bytes,
) -> Reply {
    if let Some(tag) = etag
        && etag_matches(headers, tag)
    {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, tag), (header::CACHE_CONTROL, "no-cache")],
        )
            .into_response());
    }
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(tag) = etag {
        builder = builder
            .header(header::ETAG, tag)
            .header(header::CACHE_CONTROL, "no-cache");
    }
    Ok(builder
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
}

fn accepted(body: Value) -> Reply {
    Ok((StatusCode::ACCEPTED, Json(body)).into_response())
}

async fn health(State(app): State<Arc<App>>) -> Json<Value> {
    let mut auth = app.auth.describe();
    if let Some(obj) = auth.as_object_mut() {
        let configured = app.owner_auth.is_configured();
        obj.insert("password_login".into(), json!(configured));
        if configured
            && let Some(methods) = obj.get_mut("methods").and_then(|m| m.as_array_mut())
            && !methods.iter().any(|v| v.as_str() == Some("password"))
        {
            methods.push(json!("password"));
        }
    }
    // `terminal` is false where this build has no terminal (Windows, for now).
    Json(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION"), "auth": auth, "terminal": tm_harness::pty::AVAILABLE }))
}

fn accepts_encoding(headers: &HeaderMap, coding: &str) -> bool {
    let Some(value) = headers.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    value.split(',').any(|part| {
        let mut bits = part.trim().split(';');
        let name = bits.next().unwrap_or("").trim();
        let quality = bits
            .find_map(|b| b.trim().strip_prefix("q="))
            .and_then(|q| q.parse::<f32>().ok())
            .unwrap_or(1.0);
        quality > 0.0 && (name.eq_ignore_ascii_case(coding) || name == "*")
    })
}

fn compressed_candidate(file: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(".");
    name.push(suffix);
    std::path::PathBuf::from(name)
}

/// Pick a precompressed neighbour when the browser accepts it; text assets are built with `.br`/`.gz`.
fn precompressed(file: &std::path::Path, headers: &HeaderMap) -> (std::path::PathBuf, Option<&'static str>) {
    let is_text = matches!(
        file.extension().and_then(|e| e.to_str()),
        Some("js" | "mjs" | "css" | "html" | "svg" | "json" | "webmanifest" | "txt")
    );
    if is_text {
        if accepts_encoding(headers, "br") {
            let br = compressed_candidate(file, "br");
            if br.is_file() {
                return (br, Some("br"));
            }
        }
        if accepts_encoding(headers, "gzip") {
            let gz = compressed_candidate(file, "gz");
            if gz.is_file() {
                return (gz, Some("gzip"));
            }
        }
    }
    (file.to_path_buf(), None)
}

/// Everything that is not the API: the built frontend, or the small built-in page.
async fn frontend(State(app): State<Arc<App>>, method: Method, headers: HeaderMap, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if method != Method::GET || path == "api" || path.starts_with("api/") {
        return fail(StatusCode::NOT_FOUND, "no such route").into_response();
    }
    let Some(web) = &app.web else {
        // A pairing link (`/pair#code=…`) opens the built-in page, which reads the code.
        return if path.is_empty() || path == "pair" { Html(PAGE).into_response() } else { StatusCode::NOT_FOUND.into_response() };
    };
    let rel = std::path::Path::new(path);
    let inside = rel.components().all(|part| matches!(part, std::path::Component::Normal(_)));
    let file = web.join(rel);
    if inside && path.starts_with("assets/") {
        // Fast-path for immutable hashed `/assets/*`: serve directly from `asset_cache` with zero
        // filesystem `stat` syscalls once cached.
        let is_text = matches!(
            file.extension().and_then(|e| e.to_str()),
            Some("js" | "mjs" | "css" | "html" | "svg" | "json" | "webmanifest" | "txt")
        );
        let hit = {
            let map = app.asset_cache.lock().unwrap();
            if is_text && accepts_encoding(&headers, "br") {
                map.get(&compressed_candidate(&file, "br"))
                    .cloned()
                    .map(|a| (a, Some("br")))
            } else if is_text && accepts_encoding(&headers, "gzip") {
                map.get(&compressed_candidate(&file, "gz"))
                    .cloned()
                    .map(|a| (a, Some("gzip")))
            } else {
                map.get(&file).cloned().map(|a| (a, None))
            }
        };
        if let Some((asset, encoding)) = hit {
            let cache = "public, max-age=31536000, immutable";
            if let Some(tag) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
                && (tag == asset.etag || tag.split(',').any(|part| part.trim() == asset.etag))
            {
                let mut res = (
                    StatusCode::NOT_MODIFIED,
                    [(header::ETAG, asset.etag.as_str()), (header::CACHE_CONTROL, cache)],
                )
                    .into_response();
                if encoding.is_some() {
                    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
                }
                return res;
            }
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, asset.kind)
                .header(header::CACHE_CONTROL, cache)
                .header(header::ETAG, asset.etag.as_str())
                .body(axum::body::Body::from(asset.bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            if let Some(coding) = encoding {
                res.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
                res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            }
            return res;
        }
    }
    if path.starts_with("assets/") && !(inside && file.is_file()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // A path the app routes itself, such as `/runs/web`, gets the app.
    let (file, cache) = if inside && !path.is_empty() && file.is_file() {
        (file, if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" })
    } else {
        (web.join("index.html"), "no-cache")
    };
    let kind = match file.extension().and_then(|ext| ext.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "txt" => "text/plain; charset=utf-8",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    };
    let (serve_file, encoding) = precompressed(&file, &headers);
    let Ok(meta) = tokio::fs::metadata(&serve_file).await else { return StatusCode::NOT_FOUND.into_response() };
    let len = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let cached = app
        .asset_cache
        .lock()
        .unwrap()
        .get(&serve_file)
        .filter(|entry| entry.len == len && entry.mtime_ns == mtime_ns)
        .cloned();
    let asset = if let Some(hit) = cached {
        hit
    } else {
        let Ok(raw) = tokio::fs::read(&serve_file).await else { return StatusCode::NOT_FOUND.into_response() };
        let entry = CachedAsset {
            len,
            mtime_ns,
            etag: format!("\"{len:x}-{mtime_ns:x}\""),
            bytes: axum::body::Bytes::from(raw),
            kind,
        };
        if len <= 4 * 1024 * 1024 {
            let mut map = app.asset_cache.lock().unwrap();
            if map.len() >= 512 && !map.contains_key(&serve_file) {
                map.clear();
            }
            map.insert(serve_file, entry.clone());
        }
        entry
    };
    if let Some(tag) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && (tag == asset.etag || tag.split(',').any(|part| part.trim() == asset.etag))
    {
        let mut res = (StatusCode::NOT_MODIFIED, [(header::ETAG, asset.etag.as_str()), (header::CACHE_CONTROL, cache)]).into_response();
        if encoding.is_some() {
            res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return res;
    }
    let mut res = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, asset.kind)
        .header(header::CACHE_CONTROL, cache)
        .header(header::ETAG, asset.etag.as_str())
        .body(axum::body::Body::from(asset.bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if let Some(coding) = encoding {
        res.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
        res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    res
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    /// What the device calls itself, such as "Chrome on Android". A pairing link's own
    /// name wins over it.
    #[serde(default)]
    label: String,
    /// `browser`, `phone`, `desktop`, `machine` or `agent`.
    #[serde(default)]
    kind: String,
}

async fn pair(State(app): State<Arc<App>>, Json(body): Json<PairBody>) -> Reply {
    match app.auth.enroll_as(&body.code, &body.label, &body.kind) {
        Ok(Some(token)) => ok(json!({ "token": token })),
        Ok(None) => Err(fail(StatusCode::UNAUTHORIZED, "that code was refused")),
        Err(err) => Err(fail(StatusCode::TOO_MANY_REQUESTS, format!("{err:#}"))),
    }
}

// Runs.

enum Decision {
    /// Carry on from wherever the run is.
    Continue,
    /// Resume a cancelled run, keeping already-passed pages and rebuilding the rest.
    ResumeCancelled,
    Approve,
    Reject,
    Cancel,
}

impl App {
    /// Active project context for the current request/task, or the daemon's default project.
    pub(crate) fn ctx(&self) -> Arc<ProjectCtx> {
        if let Ok(ctx) = SCOPED_PROJECT.try_with(Arc::clone) {
            return ctx;
        }
        let default_path = self.default_project.lock().unwrap().clone();
        let map = self.projects.lock().unwrap();
        if let Some(ctx) = map.get(&default_path) {
            return Arc::clone(ctx);
        }
        map.values().next().map(Arc::clone).expect("at least one ProjectCtx registered")
    }

    pub(crate) fn live(&self) -> Arc<Live> {
        self.ctx().live.clone()
    }

    pub(crate) fn all_ctxs(&self) -> Vec<Arc<ProjectCtx>> {
        self.projects.lock().unwrap().values().cloned().collect()
    }

    pub(crate) fn register_alerts_tx(&self, tx: tokio::sync::mpsc::UnboundedSender<(String, Value)>) {
        *self.alerts_tx.lock().unwrap() = Some(tx.clone());
        for ctx in self.all_ctxs() {
            ctx.live.set_alerts(tx.clone());
        }
    }

    pub(crate) fn set_approvals_policy_all(&self, policy: crate::approvals::Policy) {
        *self.approvals_policy.lock().unwrap() = policy;
        for ctx in self.all_ctxs() {
            ctx.live.approvals.set_policy(policy);
        }
    }

    pub(crate) fn get_or_open_ctx(&self, path: PathBuf) -> Result<Arc<ProjectCtx>, ApiError> {
        if let Some(existing) = self.projects.lock().unwrap().get(&path).cloned() {
            return Ok(existing);
        }
        if self.store.is_some() {
            return Err(fail(
                StatusCode::CONFLICT,
                "this daemon keeps records in a shared store, so it cannot open another project",
            ));
        }
        let records = Records::files(&path);
        let live_store: Arc<dyn Store> = Arc::new(crate::store::FileStore::in_project(&path));
        let live = Arc::new(Live::new(live_store));
        let policy = *self.approvals_policy.lock().unwrap();
        live.approvals.set_policy(policy);
        if let Some(tx) = self.alerts_tx.lock().unwrap().clone() {
            live.set_alerts(tx);
        }
        let previews = crate::preview::Previews::new(path.clone(), self.preview_command.clone());
        let ctx = Arc::new(ProjectCtx {
            dictionary: path.join(".taskmaster/dictionary"),
            commons: path.join(".taskmaster/commons"),
            path: path.clone(),
            records,
            active: Mutex::new(HashMap::new()),
            live,
            previews,
            reviews: Mutex::new(HashMap::new()),
        });
        let mut map = self.projects.lock().unwrap();
        Ok(Arc::clone(map.entry(path).or_insert(ctx)))
    }

    pub(crate) fn resolve_project_ctx(&self, raw: &str) -> Result<Arc<ProjectCtx>, ApiError> {
        let trimmed = raw.trim();
        if let Some(cached) = self.project_hint_cache.lock().unwrap().get(trimmed).cloned() {
            return Ok(cached);
        }
        let candidate = PathBuf::from(trimmed);
        let resolved = if !candidate.is_absolute() && valid_key(trimmed) {
            self.workspace.join(trimmed)
        } else {
            candidate
        };
        let path = resolved
            .real_path()
            .map_err(|_| fail(StatusCode::NOT_FOUND, format!("`{trimmed}` is not a folder on this machine")))?;
        if let Some(existing) = self.projects.lock().unwrap().get(&path).cloned() {
            let mut hints = self.project_hint_cache.lock().unwrap();
            if hints.len() >= 64 {
                hints.clear();
            }
            hints.insert(trimmed.to_string(), Arc::clone(&existing));
            return Ok(existing);
        }
        let workspace = self.workspace.real_path().unwrap_or_else(|_| self.workspace.clone());
        if path.parent() != Some(workspace.as_path()) || !path.join(".git").exists() {
            return Err(fail(StatusCode::BAD_REQUEST, "open a git repository that sits in the workspace"));
        }
        let ctx = self.get_or_open_ctx(path)?;
        let mut hints = self.project_hint_cache.lock().unwrap();
        if hints.len() >= 64 {
            hints.clear();
        }
        hints.insert(trimmed.to_string(), Arc::clone(&ctx));
        Ok(ctx)
    }

    pub(crate) fn project(&self) -> PathBuf {
        self.ctx().path.clone()
    }

    pub(crate) fn records(&self) -> Records {
        self.ctx().records.clone()
    }

    fn dictionary(&self) -> PathBuf {
        self.ctx().dictionary.clone()
    }

    fn commons(&self) -> PathBuf {
        self.ctx().commons.clone()
    }

    /// Open `path` as the default project without disturbing active runs, reviews, or previews
    /// in other open projects.
    fn use_project(&self, path: PathBuf) -> Result<Arc<ProjectCtx>, ApiError> {
        let ctx = self.get_or_open_ctx(path.clone())?;
        *self.default_project.lock().unwrap() = path;
        Ok(ctx)
    }

    fn is_active(&self, id: &str) -> bool {
        self.ctx().active.lock().unwrap().contains_key(id)
    }

    pub(crate) fn cancel_active(&self, id: &str) -> bool {
        let ctx = self.ctx();
        let active = ctx.active.lock().unwrap();
        if let Some(run) = active.get(id) {
            let _ = run.cancel_mode.send(crate::CancelMode::Graceful);
            let _ = run.cancel.send(true);
            return true;
        }
        false
    }

    fn replay(&self, id: &str) -> anyhow::Result<Option<Run>> {
        let events = self.records().events(id)?;
        if events.is_empty() && self.records().request(id)?.is_none() {
            return Ok(None);
        }
        Ok(Some(Run::replay_with(self.parallel(id), self.focused(id), events)))
    }

    /// Replay with the parallelism the run was built with, as the engine does: with 1, a
    /// page that finished out of order (fresh pages report in any order) is dropped and
    /// the run looks stuck in building.
    fn parallel(&self, id: &str) -> usize {
        self.records().meta(id).ok().flatten().map(|meta| meta.parallel.max(1)).unwrap_or(1)
    }

    fn focused(&self, id: &str) -> bool {
        self.records().meta(id).ok().flatten().is_some_and(|meta| meta.focused)
    }

    /// Lightweight existence check for sub-endpoints like `run_events` that don't need a full replay.
    fn run_exists(&self, id: &str) -> Result<(), ApiError> {
        if !valid_key(id) {
            return Err(fail(StatusCode::NOT_FOUND, "no such run"));
        }
        let records = self.records();
        let ev_stat = records.stat(&format!("runs/{id}/events.jsonl"));
        let req_stat = records.stat(&format!("runs/{id}/request.json"));
        if let (Some((ev_len, _)), Some((req_len, _))) = (ev_stat, req_stat) {
            if ev_len > 0 || req_len > 0 {
                return Ok(());
            }
            return Err(fail(StatusCode::NOT_FOUND, "no such run"));
        }
        self.known(id).map(|_| ())
    }

    fn known(&self, id: &str) -> Result<Run, ApiError> {
        if !valid_key(id) {
            return Err(fail(StatusCode::NOT_FOUND, "no such run"));
        }
        self.replay(id)?.ok_or_else(|| fail(StatusCode::NOT_FOUND, "no such run"))
    }

    fn view(&self, id: &str, run: &Run) -> anyhow::Result<Value> {
        self.view_with(id, run, None, None, None)
    }

    fn view_with(
        &self,
        id: &str,
        run: &Run,
        preloaded_status: Option<Value>,
        preloaded_request: Option<Option<RunRequest>>,
        preloaded_cancelled: Option<bool>,
    ) -> anyhow::Result<Value> {
        let status = match preloaded_status {
            Some(s) => s,
            None => self.records().status(id)?.unwrap_or(Value::Null),
        };
        let routes: HashMap<&str, &str> = run
            .plan
            .iter()
            .flat_map(|plan| plan.pages.iter().map(|page| (page.id.as_str(), page.route.as_str())))
            .collect();
        let pages: Vec<Value> = run
            .pages
            .iter()
            .map(|(page, state)| {
                json!({
                    "id": page,
                    "route": routes.get(page.as_str()),
                    "state": state.state,
                    "tier": state.tier,
                    "repairs": state.repairs,
                })
            })
            .collect();
        // A cancelled run ends in the failed phase; the log says which it was.
        let cancelled = match preloaded_cancelled {
            Some(c) => c,
            None => {
                run.phase == RunPhase::Failed
                    && self.records().events_arc(id)?.last() == Some(&tm_core::Event::Cancelled)
            }
        };
        let (is_active, cancelling, budget_usd) = {
            let ctx = self.ctx();
            let guard = ctx.active.lock().unwrap();
            match guard.get(id) {
                Some(active) => (true, active.cancel_mode.borrow().as_str(), active.budget_usd),
                None => (false, None, None),
            }
        };
        // What the gallery and the sidebar show for a run comes with the list, so they do
        // not fetch each run's ledger and request one by one.
        let ledger = self.records().ledger_arc(id)?;
        let started_at = ledger.iter().map(|entry| entry.at.as_str()).min();
        let last_at = ledger.iter().map(|entry| entry.at.as_str()).max();
        let request = match preloaded_request {
            Some(r) => r,
            None => self.records().request(id).ok().flatten(),
        };
        let prompt_head = request.as_ref().and_then(|r| r.prompt.as_deref()).and_then(|prompt| {
            prompt.lines().map(str::trim).find(|line| !line.is_empty()).map(|line| line.chars().take(160).collect::<String>())
        });
        let approvals = self.live().approvals.list(Some(id));
        let pending_approvals = approvals.len();
        let pending_interactions_list = crate::agent_tools::InteractionBroker::global().pending(Some(id));
        let pending_interactions = pending_interactions_list.len();
        let pending_elicitations_list = crate::mcp_http::list_elicitations(Some(id));
        let pending_elicitations = pending_elicitations_list.len();
        let mut blocked_agents: Vec<Value> = approvals
            .iter()
            .map(|a| {
                let tool = a["tool"].as_str().unwrap_or("tool");
                let detail = a["command"]
                    .as_str()
                    .or_else(|| a["paths"].as_array().and_then(|arr| arr.first()).and_then(|v| v.as_str()))
                    .map(|s| s.chars().take(80).collect::<String>());
                let reason = match detail {
                    Some(d) if !d.is_empty() => format!("waiting on approval `{tool}: {d}`"),
                    _ => format!("waiting on approval `{tool}`"),
                };
                json!({
                    "id": a["id"],
                    "call": a["agent"]["call"],
                    "role": a["agent"]["role"],
                    "page": a["agent"]["page"],
                    "reason": reason,
                })
            })
            .collect();
        for inter in &pending_interactions_list {
            let what = if inter.kind == "secret" {
                inter.secret_name.as_deref().unwrap_or("secret/password")
            } else {
                "answer"
            };
            blocked_agents.push(json!({
                "id": inter.id,
                "kind": inter.kind,
                "reason": format!("waiting on {} ({what})", if inter.kind == "secret" { "secret" } else { "input" }),
            }));
        }
        for el in &pending_elicitations_list {
            blocked_agents.push(json!({
                "id": el.id,
                "kind": "elicitation",
                "reason": format!("waiting on MCP input ({})", el.server),
            }));
        }
        let has_limit = status.get("limit").is_some_and(|v| !v.is_null());
        let has_budget_guard = status
            .get("budget_guard")
            .and_then(|v| v.get("active"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (state, needs_you, state_reason) = if let Some(first) = blocked_agents.first() {
            (
                "blocked",
                true,
                first["reason"].as_str().unwrap_or("waiting on approval").to_string(),
            )
        } else if run.phase == RunPhase::AwaitingApproval && !is_active {
            ("blocked", true, "waiting on plan approval".to_string())
        } else if (has_limit || has_budget_guard) && !is_active {
            (
                "blocked",
                true,
                status
                    .get("budget_guard")
                    .filter(|_| has_budget_guard)
                    .and_then(|b| b.get("sentence"))
                    .and_then(|v| v.as_str())
                    .or_else(|| status.get("error").and_then(|v| v.as_str()))
                    .unwrap_or(if has_budget_guard {
                        "paused on estimate budget guard"
                    } else {
                        "paused on provider limit"
                    })
                    .to_string(),
            )
        } else if cancelled {
            ("stopped", false, "stopped by you".to_string())
        } else if is_active {
            let phase_name = format!("{:?}", run.phase).to_lowercase();
            let reason = if pages.is_empty() {
                phase_name
            } else {
                format!("{phase_name} ({} page{})", pages.len(), if pages.len() == 1 { "" } else { "s" })
            };
            ("working", false, reason)
        } else if run.phase == RunPhase::Done {
            ("done", false, "finished".to_string())
        } else if run.phase == RunPhase::Failed {
            let err = status
                .get("error")
                .and_then(|v| v.as_str())
                .map(|e| format!("failed: {}", e.chars().take(120).collect::<String>()))
                .unwrap_or_else(|| "failed".to_string());
            ("failed", false, err)
        } else {
            ("idle", false, "idle".to_string())
        };
        let meta = self.records().meta(id).ok().flatten();
        let meta_branch = meta.as_ref().and_then(|m| m.branch.clone());
        let workspace_mode = if meta_branch.is_some() { "worktree" } else { "local" };
        let flags = self.run_flags(id);
        let branch_val = match status.get("branch") {
            Some(v) if !v.is_null() => v.clone(),
            _ => meta_branch.map(Value::String).unwrap_or(Value::Null),
        };
        Ok(json!({
            "id": id,
            "phase": run.phase,
            "state": state,
            "needs_you": needs_you,
            "state_reason": state_reason,
            "blocked_agents": blocked_agents,
            "parallel": self.parallel(id),
            "prompt_head": prompt_head,
            "mode": request.as_ref().map(|r| r.mode),
            "workspace_mode": workspace_mode,
            "hold": request.as_ref().is_some_and(|r| r.hold),
            "pr_url": flags.pr_url.clone(),
            "permission_mode": request.as_ref().and_then(|r| r.permission_mode),
            "goal": self.records().goal(id).ok().flatten(),
            "flags": flags,
            "started_at": started_at,
            "last_at": last_at,
            "cancelled": cancelled,
            "cancelling": cancelling,
            "budget_usd": budget_usd,
            "active": is_active,
            "pending_approvals": pending_approvals,
            "pending_interactions": pending_interactions,
            "pending_elicitations": pending_elicitations,
            "error": status.get("error"),
            "limit": status.get("limit"),
            "budget_guard": status.get("budget_guard").filter(|b| b.get("active").and_then(Value::as_bool).unwrap_or(false)),
            "branch": branch_val,
            "merged": status.get("merged"),
            "base": status.get("base").filter(|v| !v.is_null()).cloned().or_else(|| meta.and_then(|m| m.base).map(Value::String)),
            "merge_commit": status.get("merge_commit"),
            "undone": status.get("undone"),
            "pages": pages,
            "estimate": run.plan.as_ref().map(|plan| &plan.estimate),
            "spent": totals(ledger.as_slice()),
            "review_rounds": run.review_rounds,
            "amendments": run.amendments,
            "phase_at": run.phase_at,
            "next_phase": run.next_phase,
        }))
    }

    /// Start driving `id` in the background.
    fn start(self: &Arc<Self>, id: &str, request: RunRequest, decision: Decision) -> Result<(), ApiError> {
        let ctx = self.ctx();
        let initial_cancel = if matches!(decision, Decision::Cancel) { crate::CancelMode::Force } else { crate::CancelMode::None };
        let (cancel, cancelled) = watch::channel(initial_cancel.is_cancelled());
        let (cancel_mode, cancel_mode_rx) = watch::channel(initial_cancel);
        let worker_restarts: crate::WorkerRestarts = Arc::new(Mutex::new(HashMap::new()));
        // Reserve the run slot quickly under `ctx.active` lock, then release the lock before running
        // synchronous git / Settings / Policy I/O so concurrent readers are never blocked.
        {
            let mut active = ctx.active.lock().unwrap();
            if active.contains_key(id) {
                return Err(fail(StatusCode::CONFLICT, format!("run `{id}` is in progress")));
            }
            active.insert(
                id.to_string(),
                Active {
                    cancel: cancel.clone(),
                    cancel_mode: cancel_mode.clone(),
                    budget_usd: None,
                    worker_restarts: worker_restarts.clone(),
                    in_place: false,
                },
            );
        }
        let rollback = || {
            ctx.active.lock().unwrap().remove(id);
        };

        if !ctx.path.join(".git").exists() {
            let _ = std::fs::create_dir_all(&ctx.path);
            let _ = std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&ctx.path)
                .status();
        }
        let workspace_local = match ctx.records.meta(id) {
            Ok(Some(meta)) => meta.branch.is_none(),
            Ok(None) => request.workspace.as_deref() == Some("local") || !crate::git::has_head(&ctx.path),
            Err(err) => {
                rollback();
                return Err(err.into());
            }
        };
        let in_place = workspace_local;
        let harnesses = match Harnesses::from_roles(&request.roles, &*self.harness) {
            Ok(h) => h,
            Err(err) => {
                rollback();
                return Err(fail(StatusCode::BAD_REQUEST, format!("{err:#}")));
            }
        };
        let mut config = Config::new(ctx.path.clone());
        config.skills = Some(self.skills_root.clone());
        let saved = crate::settings::Settings::load(&ctx.path).unwrap_or_default();
        config.checker = saved.checker.enabled;
        config.code_mode = saved.code_mode.enabled;
        config.code_script_secs = saved.code_mode.script_secs;
        config.code_sh_secs = saved.code_mode.sh_secs;
        config.worker_shell = saved.sandbox.shell;
        config.package_indexes = saved.sandbox.package_indexes;
        config.prices = crate::settings::load_price_table(&saved, &ctx.path, None)
            .unwrap_or_else(|_| crate::settings::price_table(&saved));
        config.timeout = crate::settings::agent_limit(saved.agents.timeout_secs);
        config.warm_idle = std::time::Duration::from_secs(saved.agents.warm_idle_secs);
        config.effort_routing = crate::settings::effective_effort_routing(saved.agents.effort_routing);
        config.offline = self.offline || crate::settings::offline_env_enabled();
        config.browser = self.browser;
        config.brownfield_scout = saved.scout.enabled;
        config.brownfield_scout_min_files = saved.scout.min_files;
        config.quota = saved.quota.clone();
        let policy = crate::policy::Policy::load(&ctx.path);
        let policy_cap = policy.max_run_cost_usd.filter(|v| v.is_finite() && *v > 0.0);
        let req_or_saved = request
            .max_cost_usd
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| (saved.agents.budget_usd.is_finite() && saved.agents.budget_usd > 0.0).then_some(saved.agents.budget_usd));
        let budget_usd = match (req_or_saved, policy_cap) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        config.max_cost_usd = budget_usd;
        config.estimate_budget_multiplier = request
            .estimate_budget_multiplier
            .unwrap_or(saved.agents.estimate_budget_multiplier);
        config.continue_over_budget = request.continue_over_budget;
        config.run_id = id.to_string();
        config.plan = request.plan;
        config.prompt = request.prompt;
        config.yes = matches!(decision, Decision::Approve);
        config.reject = matches!(decision, Decision::Reject);
        config.resume_cancelled = matches!(decision, Decision::ResumeCancelled);
        config.parallel = request.parallel.unwrap_or(config.parallel).max(1);
        if let Some(secs) = request.timeout_secs {
            config.timeout = crate::settings::agent_limit(secs);
        }
        config.models = request.models;
        config.template = request.template;
        config.mode = request.mode;
        config.workspace_local = workspace_local;
        if let Some(ref base_ref) = request.base_ref {
            config.base = Some(base_ref.clone());
        }
        if request.hold {
            config.merge = false;
        }
        config.permission_mode = request.permission_mode;
        config.computer_use = request.computer_use;
        config.master_answers = saved.approvals.master_answers;
        config.holder = self.holder.clone();
        config.dictionary = Some(ctx.dictionary.clone());
        config.commons = Some(ctx.commons.clone());
        config.store = self.store.clone();
        config.remote = self.remote.clone();
        let launcher_app = Arc::clone(self);
        config.run_launcher = Some(Arc::new(move |req| {
            let app = Arc::clone(&launcher_app);
            Box::pin(async move { app.launch_from_agent(req).await })
        }));
        let inv_app = Arc::clone(self);
        config.flags_invalidator = Some(Arc::new(move |run_id| {
            inv_app.summary_cache.lock().unwrap().remove(&(inv_app.project(), run_id.to_string()));
        }));
        config.cancel = cancelled;
        config.cancel_mode = Some(cancel_mode_rx);
        config.worker_restarts = Some(worker_restarts.clone());
        config.live = Some(ctx.live.clone());

        {
            let mut active = ctx.active.lock().unwrap();
            let has_other = active.keys().any(|k| k != id);
            let other_in_place = active.iter().any(|(k, v)| k != id && v.in_place);
            if has_other && (in_place || other_in_place) {
                active.remove(id);
                return Err(fail(
                    StatusCode::CONFLICT,
                    "a run is building in the project's own working tree, because the repository had no \
                     commit to branch from; wait for it to finish",
                ));
            }
            active.insert(id.to_string(), Active { cancel, cancel_mode, budget_usd, worker_restarts, in_place });
        }
        ctx.live.approvals.reopen(id);
        // The run is about to change what it built, so a preview of the old build goes.
        ctx.previews.stop(id);
        self.summary_cache.lock().unwrap().remove(&(ctx.path.clone(), id.to_string()));
        self.unsettle_on_start(id);
        let _ = ctx.records.save_suggestion(id, None);

        let app = self.clone();
        let id = id.to_string();
        let spawn_ctx = Arc::clone(&ctx);
        tokio::spawn(SCOPED_PROJECT.scope(spawn_ctx, async move {
            let result = drive(config, harnesses).await;
            if let Err(err) = &result {
                eprintln!("taskmaster: run {id}: {err:#}");
                let line = format!("{err:#}").lines().next().unwrap_or("run failed").chars().take(200).collect::<String>();
                crate::log::note(&format!("run {id}: {line}"));
            }
            crate::telemetry::record(&app.project(), if result.is_ok() { "run_finished" } else { "run_failed" });
            // Nothing drives the run now: a call still open was cut off, not working.
            let why = if app.records().events(&id).ok().and_then(|events| events.last().cloned()) == Some(tm_core::Event::Cancelled) {
                "Stopped: the run was cancelled."
            } else {
                "Stopped: the run ended before this call did."
            };
            let live = app.live();
            live.close_open_calls(&id, why);
            let _limited = matches!(&result, Err(err) if err.downcast_ref::<crate::reply::ReportedLimit>().is_some());
            live.approvals.set_advisor(&id, None);
            app.record_outcome(&id, result);
            // A4: If this run has an active goal and no human note is already queued, check
            // the goal while the run is still marked active so polling clients do not observe
            // a premature idle window before the follow-up Agent turn starts.
            app.evaluate_goal(&id, budget_usd).await;
            app.ctx().active.lock().unwrap().remove(&id);
            app.summary_cache.lock().unwrap().remove(&(app.project(), id.clone()));
            live.notify_events(&id);
            // A note (from a person or from an unmet goal) wakes the next turn now.
            if let Err(err) = app.wake_for_note(&id) {
                eprintln!("taskmaster: run {id}: a note was not picked up: {}", err.1);
            }
            // A5 (Labs): suggest the next message, in the background.
            if !app.is_active(&id) {
                app.suggest_next(&id);
            }
            // A8: a run that has nothing left to do settles itself (the sweep asks gh about
            // pull requests; this does not).
            if !app.is_active(&id) {
                let settler = app.clone();
                let run = id.clone();
                let settle_ctx = app.ctx();
                let _ = tokio::task::spawn_blocking(move || {
                    SCOPED_PROJECT.sync_scope(settle_ctx, || settler.auto_settle(&run, false))
                })
                .await;
                // Phase 2: honor `stop_on_settle` and trusted `run_on_settle` project actions.
                let _stopped = app.terms.stop_run_settle_actions(&id);
                let settle_project = app.project();
                let settle_cwd = terms::resolve_terminal_cwd(&app, Some(&id), None, true)
                    .ok()
                    .and_then(Result::ok)
                    .map(|r| r.cwd)
                    .unwrap_or_else(|| settle_project.clone());
                let extras = crate::project_config::load_extras(&settle_project);
                for act in extras.actions.into_iter().filter(|a| a.run_on_settle && !a.command.trim().is_empty()) {
                    if crate::project_config::is_action_trusted(&settle_project, &act.id, &act.command) {
                        let cwd = settle_cwd.clone();
                        let cmd = act.command.clone();
                        let _ = tokio::task::spawn_blocking(move || crate::project_config::run_setup(&cwd, &cmd)).await;
                    }
                }
                ops::on_child_run_settled(&app, &id).await;
                if let Ok(Some(replayed)) = app.replay(&id)
                    && matches!(replayed.phase, RunPhase::Done | RunPhase::Failed)
                {
                    let cancelled = app
                        .records()
                        .events(&id)
                        .ok()
                        .and_then(|ev| ev.last().cloned())
                        == Some(tm_core::Event::Cancelled);
                    if !cancelled && !app.is_active(&id) {
                        app.send_completion(crate::push::Note {
                            title: if replayed.phase == RunPhase::Done { "A coding run is done".into() } else { "A coding run couldn’t finish".into() },
                            body: "Open it to see the result.".into(),
                            path: format!("/runs/{id}"),
                            tag: format!("run-{id}"),
                        });
                    }
                    ops::fire_event_workflows(
                        &app,
                        "run_done",
                        &format!("run_done:{id}"),
                        json!({
                            "run_id": id,
                            "phase": format!("{:?}", replayed.phase).to_lowercase(),
                            "ok": replayed.phase == RunPhase::Done && !cancelled,
                            "cancelled": cancelled,
                        }),
                    )
                    .await;
                }
            }
        }));
        Ok(())
    }

    /// A5 (Labs, off by default): one small call to the master's provider suggests what the
    /// person may send next. It runs after the run is idle and never delays it.
    fn suggest_next(self: &Arc<Self>, id: &str) {
        let project = self.project();
        let settings = crate::settings::Settings::load(&project).unwrap_or_default();
        if !settings.labs.suggest_next {
            return;
        }
        let Ok(Some(run)) = self.replay(id) else { return };
        if !matches!(run.phase, RunPhase::Done | RunPhase::Failed) {
            return;
        }
        let Ok(request) = self.request_for(id) else { return };
        let Ok(harnesses) = Harnesses::from_roles(&request.roles, &*self.harness) else { return };
        let (total, _) = self.live().read(id, usize::MAX);
        let (_, tail) = self.live().read(id, total.saturating_sub(300));
        let asked = tail
            .iter()
            .rev()
            .find(|e| e["kind"] == "turn" && e["agent"]["id"] == "person")
            .and_then(|e| e["text"].as_str().map(str::to_string))
            .or(request.prompt.clone())
            .unwrap_or_default();
        let status = self.records().status(id).ok().flatten().unwrap_or_default();
        let outcome = match (run.phase, status["error"].as_str()) {
            (RunPhase::Done, _) => "finished".to_string(),
            (_, Some(error)) => format!("failed: {}", error.chars().take(200).collect::<String>()),
            _ => "failed".to_string(),
        };
        let pages = run.pages.iter().map(|(page, state)| format!("{page} {}", serde_json::to_value(state.state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())).collect::<Vec<_>>().join(", ");
        let prompt = crate::suggest::brief(&crate::suggest::Context { asked: &asked, outcome: &outcome, pages, said: crate::suggest::last_words(&tail, 6) });
        let model = request.models.master.clone();
        let app = self.clone();
        let id = id.to_string();
        let ctx = self.ctx();
        tokio::spawn(SCOPED_PROJECT.scope(ctx, async move {
            let scratch = std::env::temp_dir().join(format!("tm-suggest-{id}"));
            let _ = std::fs::create_dir_all(&scratch);
            let (text, entry) = crate::suggest::ask(harnesses.master.clone(), model, &scratch, prompt).await;
            let _ = std::fs::remove_dir_all(&scratch);
            if let Some(entry) = entry {
                let _ = app.records().charge(&id, &entry);
            }
            // A turn that started meanwhile makes the suggestion stale.
            if app.is_active(&id) {
                return;
            }
            if let Some(text) = text {
                let _ = app.records().save_suggestion(&id, Some(&crate::suggest::Suggestion { text, at: crate::time::rfc3339_now() }));
                app.summary_cache.lock().unwrap().remove(&(app.project(), id.clone()));
                app.live().notify_events(&id);
            }
        }));
    }

    /// A4: after a turn, check the run's goal. While it does not hold, queue an Agent turn
    /// with the failure as its task, up to the goal's turn cap or the run's budget. Runs while
    /// the run is still marked active, so a client never sees it idle between turns.
    async fn evaluate_goal(self: &Arc<Self>, id: &str, budget_usd: Option<f64>) {
        let Ok(Some(request)) = self.records().request(id) else { return };
        let Some(goal) = request.goal else { return };
        let Ok(Some(run)) = self.replay(id) else { return };
        if !matches!(run.phase, RunPhase::Done | RunPhase::Failed) || run.pages.is_empty() {
            return;
        }
        let prev = self.records().goal(id).ok().flatten().unwrap_or_else(|| crate::goals::GoalProgress::initial(&goal));
        if matches!(prev.state.as_str(), "met" | "stopped") {
            return;
        }
        // A Stop, a typed limit, or a note the person already left comes first.
        let cancelled = self.records().events(id).ok().and_then(|events| events.last().cloned()) == Some(tm_core::Event::Cancelled);
        let status = self.records().status(id).ok().flatten().unwrap_or(Value::Null);
        let limited = status.get("limit").is_some_and(|limit| !limit.is_null());
        let live = self.live();
        if cancelled || limited || live.notes(id).iter().any(|note| !note.delivered) {
            return;
        }
        if let Some(cap) = budget_usd.filter(|cap| cap.is_finite() && *cap > 0.0) {
            let spent = totals(&self.records().ledger(id).unwrap_or_default()).cost_usd;
            if spent >= cap {
                let why = format!("stopped: ${spent:.2} spent of the ${cap:.2} budget");
                self.finish_goal(id, prev, "stopped", why);
                return;
            }
        }
        let mut checking = prev.clone();
        checking.state = "checking".into();
        let _ = self.records().save_goal(id, &checking);
        live.notify_events(id);

        let ctx = self.ctx();
        let branch = self.records().meta(id).ok().flatten().and_then(|meta| meta.branch);
        let merged = status["merged"].as_bool().unwrap_or(false);
        let check = crate::goals::check_goal(&ctx.path, branch.as_deref(), merged, id, &goal, &ctx.previews).await;
        let stopped_meanwhile = ctx.active.lock().unwrap().get(id).is_some_and(|active| *active.cancel.borrow());
        if stopped_meanwhile {
            self.finish_goal(id, prev, "stopped", "stopped: the run was cancelled during the goal check".into());
            return;
        }
        let next = crate::goals::next_progress(&prev, &check);
        let _ = self.records().save_goal(id, &next);
        self.push_goal(id, &next, check.met, &check.detail);
        if !check.met && next.state == "active" {
            let task = crate::goals::follow_up_prompt(&goal, next.attempts, &check);
            if let Err(err) = live.add_note_full(id, "master", &task, Some("agent"), false) {
                eprintln!("taskmaster: run {id}: the goal's next turn was not queued: {err:#}");
            }
        }
    }

    fn finish_goal(&self, id: &str, mut progress: crate::goals::GoalProgress, state: &str, why: String) {
        progress.state = state.into();
        progress.last_check = Some(why.clone());
        progress.checked_at = Some(crate::time::rfc3339_now());
        let _ = self.records().save_goal(id, &progress);
        self.push_goal(id, &progress, false, &why);
    }

    /// The check's outcome as a daemon line: the Terminal tab shows it with the daemon's
    /// other commands, and the stream builder leaves it out of the agents.
    fn push_goal(&self, id: &str, progress: &crate::goals::GoalProgress, met: bool, detail: &str) {
        let head = match progress.state.as_str() {
            "met" => format!("goal met: {}", progress.condition),
            "stopped" => format!("goal not met, stopped after {} of {} turns: {}", progress.attempts, progress.max_turns, progress.condition),
            _ if progress.max_turns == crate::goals::NO_CAP => format!("goal not met yet (turn {}): {}", progress.attempts, progress.condition),
            _ => format!("goal not met yet ({} of {} turns): {}", progress.attempts, progress.max_turns, progress.condition),
        };
        self.live().push(
            id,
            &json!({ "id": "runtime", "role": "runtime" }),
            "goal",
            json!({
                "text": format!("{head}\n{detail}"),
                "ok": met,
                "condition": progress.condition,
                "attempt": progress.attempts,
                "max_turns": progress.max_turns,
                "state": progress.state,
            }),
        );
    }

    /// A note on a finished run starts the master again. The event is written before the
    /// driver starts, so a crash mid-follow-up resumes the pages instead of stopping.
    fn wake_for_note(self: &Arc<Self>, id: &str) -> Result<(), ApiError> {
        let live = self.live();
        // Quick pre-check before running git checkpoint captures outside `notes_lock`.
        let pre_turn = {
            let _notes = live.write_lock();
            if self.is_active(id) {
                return Ok(());
            }
            let run = match self.replay(id) {
                Ok(Some(run)) => run,
                _ => return Ok(()),
            };
            if !matches!(run.phase, RunPhase::Done | RunPhase::Failed) || run.pages.is_empty() {
                return Ok(());
            }
            let has_pending = live.notes(id).iter().any(|note| !note.delivered);
            if !has_pending {
                return Ok(());
            }
            let events = self.records().events_arc(id)?;
            events.iter().filter(|event| matches!(event, Event::FollowUp | Event::AgentTurn { .. })).count() + 2
        };
        // Capture git checkpoints outside `notes_lock` so note reads/writes never block on git subprocesses.
        let _ = crate::checkpoints::capture(&self.project(), id, pre_turn);
        if let Some(branch) = self.records().meta(id).ok().flatten().and_then(|m| m.branch) {
            let _ = crate::checkpoints::capture_branch(&self.project(), id, pre_turn, &branch);
        }

        let notes = live.write_lock();
        if self.is_active(id) {
            return Ok(());
        }
        let run = match self.replay(id) {
            Ok(Some(run)) => run,
            _ => return Ok(()),
        };
        if !matches!(run.phase, RunPhase::Done | RunPhase::Failed) || run.pages.is_empty() {
            return Ok(());
        }
        let pending: Vec<crate::live::Note> = live.notes(id).into_iter().filter(|note| !note.delivered).collect();
        if pending.is_empty() {
            return Ok(());
        }
        let request = self.request_for(id)?;
        let mut events = self.records().events(id)?;
        let turn = events.iter().filter(|event| matches!(event, Event::FollowUp | Event::AgentTurn { .. })).count() + 2;
        let mode = crate::turns::turn_mode(&pending, request.mode);
        let mut taken: Vec<String> = Vec::new();
        let appended = match events.last() {
            Some(Event::FollowUp | Event::AgentTurn { .. }) => false,
            _ if mode == crate::RunMode::Agent => {
                // One agent takes the notes as its task: the master does not read them first.
                let notes_taken = live.take_fresh_held(&notes, id, |_| true);
                taken = notes_taken.iter().map(|note| note.id.clone()).collect();
                let failed = (run.phase == RunPhase::Failed).then(|| self.records().status(id).ok().flatten()).flatten();
                let error = failed.as_ref().and_then(|status| status["error"].as_str()).map(str::to_string)
                    .or_else(|| (run.phase == RunPhase::Failed).then(|| "the run did not pass its checks".to_string()));
                let handoff = crate::handoff::peek_pending_text(&self.records(), id);
                let plan = crate::turns::turn_plan(turn, &notes_taken, request.prompt.as_deref(), run.plan.as_ref(), error.as_deref(), handoff.as_deref());
                let (agent, fields) = crate::turns::turn_entry(turn, mode, &notes_taken);
                live.push_held(&notes, id, &agent, "turn", fields);
                events.push(Event::AgentTurn { plan });
                true
            }
            _ => {
                live.unqueue_all_held(&notes, id);
                let (agent, fields) = crate::turns::turn_entry(turn, mode, &pending);
                live.push_held(&notes, id, &agent, "turn", fields);
                events.push(Event::FollowUp);
                true
            }
        };
        if appended {
            self.records().save_events(id, &events)?;
            live.notify_events(id);
        }
        // The lock is held through start so a second note cannot start a second driver.
        match self.start(id, request, Decision::Continue) {
            Ok(()) => Ok(()),
            Err(err) => {
                if appended {
                    events.pop();
                    let _ = self.records().save_events(id, &events);
                    live.notify_events(id);
                    live.return_held(&notes, id, &taken);
                }
                Err(err)
            }
        }
    }

    /// An error is kept with the run, so a client that was not connected still sees it.
    fn record_outcome(&self, id: &str, result: anyhow::Result<Outcome>) {
        let mut status = self.records().status(id).ok().flatten().unwrap_or_else(|| json!({}));
        let Some(fields) = status.as_object_mut() else { return };
        match result {
            Ok(_) => {
                let error_gone = fields.remove("error").is_none();
                let limit_gone = fields.remove("limit").is_none();
                if error_gone && limit_gone {
                    return;
                }
            }
            Err(err) => {
                if let Some(limit) = err.downcast_ref::<crate::reply::ReportedLimit>() {
                    fields.insert("error".into(), json!(limit.sentence()));
                    fields.insert("limit".into(), json!(limit));
                    if let Ok(mut book) = self.records().book() {
                        book.record(&limit.provider, &limit.sentence());
                        let _ = self.records().save_book(&book);
                    }
                } else {
                    fields.insert("error".into(), json!(format!("{err:#}")));
                    fields.remove("limit");
                }
            }
        }
        let _ = self.records().save_status(id, &status);
    }

    fn request_for(&self, id: &str) -> anyhow::Result<RunRequest> {
        Ok(self.records().request(id)?.unwrap_or_default())
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct RunsQuery {
    since: Option<u64>,
}

pub(crate) async fn list_runs(
    State(app): State<Arc<App>>,
    Query(query): Query<RunsQuery>,
    headers: HeaderMap,
) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    type RunSummaryPair = (String, Arc<str>, Value);
    let (project, pairs) = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Vec<RunSummaryPair>), ApiError> {
        SCOPED_PROJECT.sync_scope(ctx, || {
            let project = app_bg.project();
            let records = app_bg.records();
            let run_ids = records.run_ids()?;
            {
                // Drop cached summaries for runs that were deleted or belong to a closed project.
                let current: std::collections::HashSet<&str> = run_ids.iter().map(String::as_str).collect();
                let mut cache = app_bg.summary_cache.lock().unwrap();
                cache.retain(|(p, id), _| p != &project || current.contains(id.as_str()));
            }
            let mut pairs: Vec<(String, Arc<str>, Value)> = Vec::new();
            for id in run_ids {
                let is_active = app_bg.is_active(&id);
                let pending_approvals = app_bg.live().approvals.list(Some(&id)).len();
                let fp = (!is_active && pending_approvals == 0).then(|| records.run_fingerprint(&id)).flatten();
                if let Some(fp) = fp {
                    let hit = app_bg
                        .summary_cache
                        .lock()
                        .unwrap()
                        .get(&(project.clone(), id.clone()))
                        .filter(|(cached_fp, _, _)| *cached_fp == fp)
                        .map(|(_, raw, v)| (raw.clone(), v.clone()));
                    if let Some((raw, view)) = hit {
                        pairs.push((id, raw, view));
                        continue;
                    }
                }
                if let Some(run) = app_bg.replay(&id)? {
                    let view = app_bg.view(&id, &run)?;
                    let raw: Arc<str> = Arc::from(serde_json::to_string(&view).unwrap_or_default());
                    if let Some(fp) = fp {
                        app_bg
                            .summary_cache
                            .lock()
                            .unwrap()
                            .insert((project.clone(), id.clone()), (fp, raw.clone(), view.clone()));
                    }
                    pairs.push((id, raw, view));
                }
            }
            Ok((project, pairs))
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    let (seq, delta_reply) = {
        let mut tracker = app.runs_tracker.lock().unwrap();
        let current_ids: std::collections::HashSet<&str> = pairs.iter().map(|(id, _, _)| id.as_str()).collect();
        let had_removed = tracker
            .entries
            .keys()
            .any(|(p, id)| p == &project && !current_ids.contains(id.as_str()));
        let mut changed = Vec::new();
        for (idx, (id, raw, _)) in pairs.iter().enumerate() {
            let unchanged = tracker
                .entries
                .get(&(project.clone(), id.clone()))
                .map(|(prev, _)| Arc::ptr_eq(prev, raw) || prev.as_ref() == raw.as_ref())
                .unwrap_or(false);
            if !unchanged {
                changed.push((idx, raw.clone()));
            }
        }
        if had_removed || !changed.is_empty() {
            tracker.seq = tracker.seq.saturating_add(1);
            let next_seq = tracker.seq;
            if had_removed {
                tracker.entries.retain(|(p, id), _| p != &project || current_ids.contains(id.as_str()));
            }
            for (idx, raw) in changed {
                let id = pairs[idx].0.clone();
                tracker.entries.insert((project.clone(), id), (raw, next_seq));
            }
        }
        let seq = tracker.seq;
        let delta = query.since.map(|since| {
            let all_ids: Vec<String> = pairs.iter().map(|(id, _, _)| id.clone()).collect();
            let delta_runs: Vec<Value> = pairs
                .iter()
                .filter_map(|(id, _, view)| {
                    let entry_seq = tracker.entries.get(&(project.clone(), id.clone())).map(|(_, s)| *s).unwrap_or(seq);
                    (entry_seq > since).then(|| view.clone())
                })
                .collect();
            (all_ids, delta_runs)
        });
        (seq, delta)
    };
    // `runs_tracker` mutex is dropped BEFORE JSON serialization and ETag hashing.
    if let Some((all_ids, delta_runs)) = delta_reply {
        ok(json!({ "runs": delta_runs, "seq": seq, "all_ids": all_ids, "delta": true }))
    } else {
        let runs: Vec<Value> = pairs.into_iter().map(|(_, _, v)| v).collect();
        let bytes = axum::body::Bytes::from(
            serde_json::to_vec(&json!({ "runs": runs, "seq": seq }))
                .unwrap_or_else(|_| b"{\"runs\":[],\"seq\":0}".to_vec()),
        );
        let etag = content_etag(&bytes);
        json_bytes_reply(&headers, Some(&etag), bytes)
    }
}

/// Restart one worker without cancelling sibling parallel workers. If the worker is currently
/// executing, signals its per-page restart channel so the driver aborts and re-queues it;
/// otherwise queues a retry note for `page:<page>` and wakes the run.
async fn restart_worker(
    State(app): State<Arc<App>>,
    UrlPath((id, page)): UrlPath<(String, String)>,
) -> Reply {
    app.known(&id)?;
    if !valid_key(&page) {
        return Err(fail(StatusCode::BAD_REQUEST, "invalid worker page id"));
    }
    let live_tx = {
        let ctx = app.ctx();
        let active = ctx.active.lock().unwrap();
        active
            .get(&id)
            .and_then(|run| run.worker_restarts.lock().unwrap().get(&page).cloned())
    };
    if let Some(tx) = live_tx {
        tx.send_modify(|v| *v += 1);
        return ok(json!({ "ok": true, "mode": "restarted", "page": page }));
    }
    app.live().add_note(&id, &format!("page:{page}"), "Retry this worker and fix the failure.")?;
    app.wake_for_note(&id)?;
    ok(json!({ "ok": true, "mode": "queued", "page": page }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct StagedAttachment {
    name: String,
    mime: String,
    data_base64: String,
}

struct Upload {
    name: String,
    mime: String,
    bytes: Vec<u8>,
}

// Decode once per submission, including a race with up to three entrants.
fn decode_uploads(files: Vec<StagedAttachment>) -> Result<Vec<Upload>, ApiError> {
    let mut total = 0;
    let mut uploads = Vec::new();
    for file in files {
        let bytes = crate::attachments::decode_base64(&file.data_base64)
            .map_err(|_| fail(StatusCode::BAD_REQUEST, "an attachment could not be read"))?;
        total += bytes.len();
        if bytes.is_empty() || total > crate::attachments::MAX_ATTACHMENT_BYTES {
            return Err(fail(StatusCode::BAD_REQUEST, "attachments must be nonempty and total at most 10 MiB"));
        }
        let mime = if file.mime.trim().is_empty() { "application/octet-stream".into() } else { file.mime };
        uploads.push(Upload { name: file.name, mime, bytes });
    }
    Ok(uploads)
}

fn save_uploads(project: &std::path::Path, id: &str, files: &[Upload]) -> Result<(), ApiError> {
    for file in files {
        crate::attachments::save(project, id, &file.name, &file.mime, &file.bytes)
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "could not save the attachments"))?;
    }
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct NewRun {
    id: Option<String>,
    prompt: Option<String>,
    plan: Option<Plan>,
    /// Build as soon as the plan is ready, without waiting for approval.
    yes: bool,
    /// Any role left out comes from the settings file's role defaults.
    roles: serde_json::Map<String, Value>,
    models: serde_json::Map<String, Value>,
    parallel: Option<usize>,
    timeout_secs: Option<u64>,
    template: Option<String>,
    max_cost_usd: Option<f64>,
    estimate_budget_multiplier: Option<f64>,
    /// `auto` (the default), `code` (master and workers) or `agent` (one agent).
    mode: Option<String>,
    /// Per-run permission mode (`supervised`, `auto_edits`, `auto`, `full_access`) (A3).
    permission_mode: Option<String>,
    /// Goal condition checked after each turn until met or capped (A4).
    goal: Option<String>,
    /// Maximum goal verification attempts / turns (default 5, capped at 20).
    goal_max_turns: Option<u32>,
    /// Allow coding agents in this run to access Computer & Virtual Chrome CDP tools.
    computer_use: Option<bool>,
    /// Keep changes on the run's branch instead of auto-merging when done.
    hold: bool,
    /// Workspace mode: `"worktree"` (default) or `"local"` (run directly in project root).
    workspace: Option<String>,
    /// Optional git ref/commit SHA to branch the worktree from.
    base_ref: Option<String>,
    /// Optional existing multi-repo task id to bind this Direct Agent / Swarm run to.
    multi_repo_task_id: Option<String>,
    /// Optional list of repositories to set up as a new multi-repo task up front.
    #[serde(default)]
    multi_repo: Vec<crate::multi_repo::MultiRepoSpec>,
    /// Optional staged attachments written before the agent starts.
    attachments: Vec<StagedAttachment>,
}

fn workspace_of(text: Option<&str>) -> Result<Option<String>, ApiError> {
    match text.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "worktree" | "local" => Ok(Some(raw.to_ascii_lowercase())),
            _ => Err(fail(StatusCode::BAD_REQUEST, format!("unknown workspace `{raw}`: use `worktree` or `local`"))),
        },
    }
}

/// The run mode a request names. A missing one is `auto`.
fn mode_of(text: Option<&str>) -> Result<crate::RunMode, ApiError> {
    match text {
        None => Ok(crate::RunMode::Auto),
        Some(text) => crate::RunMode::parse(text)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, format!("unknown mode `{text}`: use `auto`, `code` or `agent`"))),
    }
}

/// Parse an optional per-run permission mode (A3).
fn permission_mode_of(text: Option<&str>) -> Result<Option<tm_harness::PermissionMode>, ApiError> {
    match text.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(text) => tm_harness::PermissionMode::parse(text).map(Some).ok_or_else(|| {
            fail(
                StatusCode::BAD_REQUEST,
                format!("unknown permission_mode `{text}`: use `supervised`, `auto_edits`, `auto` or `full_access`"),
            )
        }),
    }
}

/// A4: the goal comes from the `goal` field or a leading `/goal <condition>` line, which is
/// taken off the prompt. The field wins when both are sent.
fn prompt_and_goal(prompt: Option<String>, goal: Option<&str>, max_turns: Option<u32>) -> (Option<String>, Option<crate::goals::GoalSpec>) {
    let (prompt, parsed) = match prompt {
        Some(text) => {
            let (clean, goal) = crate::goals::extract_goal(&text);
            (Some(clean), goal)
        }
        None => (None, None),
    };
    let goal = goal.and_then(|text| crate::goals::GoalSpec::new(text, max_turns)).or_else(|| {
        parsed.map(|mut spec| {
            if let Some(cap) = max_turns {
                spec.max_turns = cap;
            }
            spec
        })
    });
    (prompt, goal)
}

/// The saved defaults with the request's own choices laid over them.
fn with_defaults<T: serde::Serialize + serde::de::DeserializeOwned>(saved: &T, chosen: serde_json::Map<String, Value>) -> anyhow::Result<T> {
    let mut merged = serde_json::to_value(saved)?;
    if let Some(object) = merged.as_object_mut() {
        object.extend(chosen);
    }
    Ok(serde_json::from_value(merged)?)
}

pub(crate) async fn create_run(State(app): State<Arc<App>>, Json(body): Json<NewRun>) -> Reply {
    let id = app.launch_new_run(body).await?;
    accepted(json!({ "id": id }))
}

impl App {
    pub(crate) async fn launch_new_run(self: &Arc<Self>, body: NewRun) -> Result<String, ApiError> {
        let app = self;
        let id = match body.id {
            Some(id) => id,
            None => format!("run-{}", random_hex(4)?),
        };
        if !valid_key(&id) {
            return Err(fail(StatusCode::BAD_REQUEST, "a run id uses letters, digits, `_` and `-`"));
        }
        if app.replay(&id)?.is_some() {
            return Err(fail(StatusCode::CONFLICT, format!("run `{id}` already exists")));
        }
        let raw_prompt = body.prompt.filter(|text| !text.trim().is_empty());
        if raw_prompt.is_some() == body.plan.is_some() {
            return Err(fail(StatusCode::BAD_REQUEST, "send a prompt or a plan, and not both"));
        }
        let (mut prompt, goal) = prompt_and_goal(raw_prompt, body.goal.as_deref(), body.goal_max_turns);
        let multi_repo_task_id = if let Some(tid) = body
            .multi_repo_task_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if crate::multi_repo::get_task(&app.project(), tid).is_none() {
                return Err(fail(
                    StatusCode::NOT_FOUND,
                    format!("multi-repo task `{tid}` not found"),
                ));
            }
            Some(tid.to_string())
        } else if !body.multi_repo.is_empty() {
            let title = prompt
                .as_deref()
                .map(|p| p.lines().next().unwrap_or("Multi-repo task").chars().take(80).collect::<String>())
                .unwrap_or_else(|| format!("Run {id}"));
            let proj = app.project();
            let specs = body.multi_repo;
            let created = tokio::task::spawn_blocking(move || {
                crate::multi_repo::create_task(&proj, title, specs)
            })
            .await
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "stopped"))?
            .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
            Some(created.id)
        } else {
            None
        };
        if let Some(ref tid) = multi_repo_task_id
            && let Some(task) = crate::multi_repo::get_task(&app.project(), tid)
            && let Some(ref mut p) = prompt
        {
            let mut scope_lines = Vec::new();
            for r in &task.repos {
                let wt = if r.worktree_path.is_empty() { "<unavailable>" } else { r.worktree_path.as_str() };
                let base_sha = if r.base_sha.is_empty() { "?" } else { &r.base_sha[..r.base_sha.len().min(8)] };
                scope_lines.push(format!(
                    "- repo `{}` (id={}): worktree=`{wt}`, base=`{}` ({base_sha}), branch=`{}`, publish_target=`{}/{}`",
                    r.name,
                    r.id,
                    r.base_branch,
                    r.branch,
                    r.remote.as_deref().unwrap_or(""),
                    r.publish_target.as_deref().unwrap_or("")
                ));
            }
            if !scope_lines.is_empty() {
                p.push_str("\n\nMulti-repo task scope (strictly target each repo's own worktree path; never mix files across repos):\n");
                p.push_str(&scope_lines.join("\n"));
            }
        }
        let saved = crate::settings::Settings::load(&app.project()).unwrap_or_default();
        let bad_request = |err: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{err:#}"));
        // A request that names roles but no models does not inherit the saved models, which belong to the saved harnesses.
        let mut models: Models = if body.roles.is_empty() { with_defaults(&saved.models, body.models).map_err(bad_request)? } else { with_defaults(&Models::default(), body.models).map_err(bad_request)? };
        let mut roles = Roles::resolve(&crate::settings::Settings::saved_roles(&app.project()), &body.roles).map_err(bad_request)?;
        roles.resolve_auto_with_usage(
            &app.records(),
            &mut models,
            "normal",
            "general",
            &app.live().usage.near_limit(),
        );
        app.check_models_cached(&roles, &models).await.map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
        if let Some(name) = &body.template {
            crate::template::load(name).map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
        }
        let permission_mode = permission_mode_of(body.permission_mode.as_deref())?;
        let mode = mode_of(body.mode.as_deref())?;
        let workspace = workspace_of(body.workspace.as_deref())?;
        let base_ref = body.base_ref.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let has_custom_plan = body.plan.is_some();
        let auto_parallel = body.parallel.or_else(|| {
            crate::api::desk::machine()["max_parallel"]
                .as_u64()
                .map(|n| (n as usize).clamp(1, 6))
        });
        let request = RunRequest {
            prompt,
            plan: body.plan,
            roles,
            models,
            parallel: auto_parallel,
            timeout_secs: body.timeout_secs,
            template: body.template,
            max_cost_usd: body.max_cost_usd,
            estimate_budget_multiplier: body.estimate_budget_multiplier,
            continue_over_budget: false,
            mode,
            permission_mode,
            goal: goal.clone(),
            hold: body.hold,
            race: None,
            computer_use: body.computer_use,
            workspace,
            base_ref,
            multi_repo_task_id,
        };
        let effective_yes = body.yes || (mode == crate::RunMode::Agent && !has_custom_plan);
        let decision = if effective_yes { Decision::Approve } else { Decision::Continue };
        let uploads = decode_uploads(body.attachments)?;
        save_uploads(&app.project(), &id, &uploads)?;
        app.records().save_request(&id, &request)?;
        if let Some(spec) = &goal {
            app.records().save_goal(&id, &crate::goals::GoalProgress::initial(spec))?;
        }
        app.start(&id, request, decision)?;
        Ok(id)
    }

    /// Launch a project run triggered by a due or manually-run [`crate::scheduler::ScheduledRun`].
    pub(crate) async fn launch_scheduled_run(
        self: &Arc<Self>,
        sched: crate::scheduler::ScheduledRun,
    ) -> Result<String, ApiError> {
        let id = format!("sched-{}", random_hex(4)?);
        let body = NewRun {
            id: Some(id),
            prompt: Some(sched.prompt),
            yes: sched.auto_approve,
            max_cost_usd: sched.max_cost_usd,
            ..Default::default()
        };
        self.launch_new_run(body).await
    }

    /// Launch a new top-level run requested by an agent via the `thread_launch` MCP tool.
    pub(crate) async fn launch_from_agent(
        self: &Arc<Self>,
        req: crate::RunLaunchRequest,
    ) -> anyhow::Result<String> {
        let mut roles = serde_json::Map::new();
        if let Some(h) = req.harness.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            roles.insert("master".into(), Value::String(h.to_string()));
            roles.insert("mid".into(), Value::String(h.to_string()));
            roles.insert("worker".into(), Value::String(h.to_string()));
        }
        let mut models = serde_json::Map::new();
        if let Some(m) = req.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            models.insert("master".into(), Value::String(m.to_string()));
            models.insert("worker".into(), Value::String(m.to_string()));
        }
        let body = NewRun {
            id: req.id,
            prompt: Some(req.prompt),
            yes: req.yes,
            roles,
            models,
            mode: req.mode,
            workspace: req.workspace,
            base_ref: req.base_ref,
            ..Default::default()
        };
        self.launch_new_run(body)
            .await
            .map_err(|ApiError(status, msg)| anyhow::anyhow!("HTTP {status}: {msg}"))
    }
}

type LiveReportCacheKey = (PathBuf, String);
type LiveReportCacheVal = (Option<(u64, u128)>, Option<(u64, u128)>, crate::report::RunSummaryReport);

static LIVE_REPORT_CACHE: std::sync::OnceLock<Mutex<HashMap<LiveReportCacheKey, LiveReportCacheVal>>> =
    std::sync::OnceLock::new();

pub(crate) async fn show_run(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let view = tokio::task::spawn_blocking(move || -> Result<Value, ApiError> {
        SCOPED_PROJECT.sync_scope(ctx, || {
            if !valid_key(&id) {
                return Err(fail(StatusCode::NOT_FOUND, "no such run"));
            }
            let records = app_bg.records();
            let project = app_bg.project();
            let events = records.events_arc(&id)?;
            let req_opt = records.request(&id)?;
            if events.is_empty() && req_opt.is_none() {
                return Err(fail(StatusCode::NOT_FOUND, "no such run"));
            }
            let meta = records.meta(&id).ok().flatten();
            let parallel = meta.as_ref().map(|m| m.parallel.max(1)).unwrap_or(1);
            let focused = meta.as_ref().is_some_and(|m| m.focused);
            let run = Run::replay_with(parallel, focused, (*events).clone());
            let cancelled = run.phase == RunPhase::Failed && events.last() == Some(&tm_core::Event::Cancelled);
            let status = records.status(&id)?.unwrap_or(Value::Null);
            let mut view = app_bg.view_with(
                &id,
                &run,
                Some(status.clone()),
                Some(req_opt.clone()),
                Some(cancelled),
            )?;
            let request = req_opt.unwrap_or_default();
            view["plan"] = json!(run.plan);
            view["prompt"] = json!(request.prompt);
            view["mode"] = json!(request.mode);
            view["permission_mode"] = json!(request.permission_mode);
            view["suggestion"] = json!(records.suggestion(&id).ok().flatten());
            view["race"] = json!(request.race);
            view["roles"] = json!(request.roles);
            view["models"] = json!(request.models);
            view["multi_repo_task_id"] = json!(request.multi_repo_task_id);
            if let Some(ref tid) = request.multi_repo_task_id {
                view["multi_repo_task"] = json!(crate::multi_repo::get_task(&project, tid));
            }
            let meta_computer = meta.and_then(|m| m.computer_use);
            let saved_computer = crate::settings::Settings::load(&project)
                .map(|s| s.computer_use)
                .unwrap_or(false);
            view["computer_use"] = json!(
                request.computer_use.or(meta_computer).unwrap_or(saved_computer)
                    || crate::computer_use::computer_use_env_enabled()
            );
            let base_report = match records.run_report(&id).ok().flatten() {
                Some(r) => r,
                None => {
                    let agents_stat = records.stat(&format!("runs/{id}/agents.jsonl"));
                    let changes_stat = records.stat(&format!("runs/{id}/changes.jsonl"));
                    let cache = LIVE_REPORT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
                    let key = (project.clone(), id.clone());
                    let cached = cache
                        .lock()
                        .unwrap()
                        .get(&key)
                        .filter(|(a, c, _)| *a == agents_stat && *c == changes_stat)
                        .map(|(_, _, r)| r.clone());
                    if let Some(hit) = cached {
                        hit
                    } else {
                        let compiled = crate::report::compile_run_summary(&project, &records, &id, &run, &[]);
                        let mut guard = cache.lock().unwrap();
                        if guard.len() >= 32 && !guard.contains_key(&key) {
                            guard.clear();
                        }
                        guard.insert(key, (agents_stat, changes_stat, compiled.clone()));
                        compiled
                    }
                }
            };
            let enriched_report = crate::report::enrich_live_pending(
                &project,
                &records,
                &app_bg.live(),
                &id,
                &run,
                &status,
                base_report,
            );
            view["report"] = json!(enriched_report);
            Ok(view)
        })
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    ok(view)
}

async fn run_events(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Reply {
    app.run_exists(&id)?;
    let events = app.records().events_arc(&id)?;
    let after = query.get("after").and_then(|n| n.parse::<usize>().ok()).unwrap_or(0).min(events.len());
    ok(json!({ "next": events.len(), "events": &events[after..] }))
}

struct Feed {
    ctx: Arc<ProjectCtx>,
    id: String,
    /// How many of the run's events the client already has.
    seen: usize,
    /// How many agent transcript entries it has.
    agents_seen: usize,
    ready: VecDeque<SseEvent>,
    over: bool,
    seq: tokio::sync::watch::Receiver<crate::live::RunSeq>,
    last_seq: crate::live::RunSeq,
    last_events_stat: Option<(u64, u128)>,
    last_agents_stat: Option<(u64, u128)>,
    cached_events: Vec<Event>,
    initialized: bool,
    check_stat: bool,
}

async fn run_stream(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    if app.identify_any(&headers, query.get("token").map(String::as_str)).is_none() {
        return Err(fail(StatusCode::UNAUTHORIZED, "a token is required"));
    }
    let project_hint = headers
        .get("x-taskmaster-project")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| query.get("project").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let ctx = match project_hint {
        Some(raw) => app.resolve_project_ctx(&raw)?,
        None => app.ctx(),
    };
    SCOPED_PROJECT.sync_scope(Arc::clone(&ctx), || app.known(&id))?;
    let resume = headers.get("last-event-id").and_then(|value| value.to_str().ok()).map(str::to_string);
    let seen = resume.or_else(|| query.get("after").cloned()).and_then(|n| n.parse().ok()).unwrap_or(0);
    let agents_seen = query.get("agents_after").and_then(|n| n.parse().ok()).unwrap_or(0);
    let seq = ctx.live.watch(&id);
    let last_seq = *seq.borrow();
    let feed = Feed {
        ctx,
        id,
        seen,
        agents_seen,
        ready: VecDeque::new(),
        over: false,
        seq,
        last_seq,
        last_events_stat: None,
        last_agents_stat: None,
        cached_events: Vec::new(),
        initialized: false,
        check_stat: false,
    };
    let events = stream::unfold(feed, |mut feed| async move {
        let events_key = format!("runs/{}/events.jsonl", feed.id);
        let agents_key = format!("runs/{}/agents.jsonl", feed.id);
        loop {
            if let Some(event) = feed.ready.pop_front() {
                return Some((Ok(event), feed));
            }
            if feed.over {
                return None;
            }
            // Read "is it running" before checking the sequence/files: anything written
            // while it ran is then seen before emitting `idle`.
            let active = feed.ctx.active.lock().unwrap().contains_key(&feed.id);
            let cur_seq = *feed.seq.borrow_and_update();

            let mut read_agents = !feed.initialized || cur_seq.agents != feed.last_seq.agents;
            let mut read_events = !feed.initialized || cur_seq.events != feed.last_seq.events;
            if feed.check_stat || !active {
                feed.check_stat = false;
                let records = &feed.ctx.records;
                if !read_agents {
                    let st = records.stat(&agents_key);
                    if st.is_none() || st != feed.last_agents_stat {
                        read_agents = true;
                    }
                }
                if !read_events {
                    let st = records.stat(&events_key);
                    if st.is_none() || st != feed.last_events_stat {
                        read_events = true;
                    }
                }
            }

            if read_agents {
                let start_idx = feed.agents_seen;
                // Hot path: read pre-stubbed, pre-serialized wire JSON directly from in-memory buffer
                // (0ms flush delay, 0 disk I/O, 0 per-subscriber JSON serialization).
                // Fall back to disk when the run is inactive or not yet in memory.
                let mem_hit = if active {
                    feed.ctx.live.read_wire_mem(&feed.id, start_idx)
                } else {
                    None
                };
                let (agents_total, wire_entries) = match mem_hit {
                    Some(hit) => hit,
                    None => {
                        let live = feed.ctx.live.clone();
                        let rid = feed.id.clone();
                        tokio::task::spawn_blocking(move || live.read_wire(&rid, start_idx))
                            .await
                            .unwrap_or((start_idx, Vec::new()))
                    }
                };
                feed.last_seq.agents = cur_seq.agents;
                if !active || feed.check_stat {
                    feed.last_agents_stat = feed.ctx.records.stat(&agents_key);
                }
                for wire in wire_entries {
                    feed.ready.push_back(SseEvent::default().event("agent").data(wire.as_ref()));
                }
                feed.agents_seen = agents_total.max(feed.agents_seen);
            }

            if read_events {
                let records = &feed.ctx.records;
                let events = records.events_arc(&feed.id).unwrap_or_default();
                feed.last_seq.events = cur_seq.events;
                feed.last_events_stat = records.stat(&events_key);
                if events.len() > feed.seen {
                    for (index, event) in events.iter().enumerate().skip(feed.seen) {
                        let body = serde_json::to_string(event).unwrap_or_default();
                        feed.ready.push_back(SseEvent::default().event("event").id((index + 1).to_string()).data(body));
                    }
                    feed.seen = events.len();
                }
                feed.cached_events = (*events).clone();
            }

            feed.initialized = true;

            if !feed.ready.is_empty() {
                continue;
            }
            if !active {
                let meta = feed.ctx.records.meta(&feed.id).ok().flatten();
                let parallel = meta.as_ref().map(|m| m.parallel.max(1)).unwrap_or(1);
                let focused = meta.is_some_and(|m| m.focused);
                let phase = Run::replay_with(parallel, focused, feed.cached_events.clone()).phase;
                feed.ready.push_back(SseEvent::default().event("idle").data(json!({ "phase": phase }).to_string()));
                feed.over = true;
            } else {
                // Wake immediately on in-process `seq.changed()`; a 3 s stat-gated fallback covers
                // writers in another process without reading files when nothing moved.
                // Frequency × cardinality: open run streams × (1/3 Hz fallback + live events).
                tokio::select! {
                    changed = feed.seq.changed() => {
                        if changed.is_err() {
                            feed.check_stat = true;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {
                        feed.check_stat = true;
                    }
                }
            }
        }
    });
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

async fn computer_session_stream(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    if app.identify_any(&headers, query.get("token").map(String::as_str)).is_none() {
        return Err(fail(StatusCode::UNAUTHORIZED, "a token is required"));
    }
    let initial = app
        .computer_team
        .get(&id)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("unknown computer session `{id}`")))?;
    let rx = app.computer_team.subscribe_session_stream(&id);
    let stream = stream::unfold(
        (app, id, rx, Some(initial), false),
        |(app, id, mut rx, mut initial, mut done)| async move {
            loop {
                if done {
                    return None;
                }
                if let Some(snap) = initial.take() {
                    let is_terminal = !matches!(snap.status.as_str(), "running" | "needs_human");
                    let data = serde_json::to_string(&snap).unwrap_or_default();
                    if is_terminal {
                        done = true;
                    }
                    return Some((
                        Ok(SseEvent::default().event("snapshot").data(data)),
                        (app, id, rx, None, done),
                    ));
                }
                match rx.recv().await {
                    Ok((kind, data)) => {
                        if kind == "done" {
                            if let Some(snap) = app.computer_team.get(&id) {
                                return Some((
                                    Ok(SseEvent::default()
                                        .event("snapshot")
                                        .data(serde_json::to_string(&snap).unwrap_or_default())),
                                    (app, id, rx, None, true),
                                ));
                            }
                            done = true;
                        }
                        return Some((
                            Ok(SseEvent::default().event(kind).data(data.as_ref())),
                            (app, id, rx, None, done),
                        ));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if let Some(snap) = app.computer_team.get(&id) {
                            let is_terminal = !matches!(snap.status.as_str(), "running" | "needs_human");
                            let data = serde_json::to_string(&snap).unwrap_or_default();
                            return Some((
                                Ok(SseEvent::default().event("snapshot").data(data)),
                                (app, id, rx, None, is_terminal),
                            ));
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return None;
                    }
                }
            }
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize, Default)]
struct LedgerQuery {
    after: Option<usize>,
}

async fn run_ledger(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<LedgerQuery>,
) -> Reply {
    app.known(&id)?;
    let entries = app.records().ledger(&id)?;
    let total_entries = entries.len();
    let tot = totals(&entries);
    if let Some(after) = query.after {
        let start = after.min(total_entries);
        ok(json!({
            "totals": tot,
            "entries": &entries[start..],
            "total_entries": total_entries,
            "after": start,
        }))
    } else {
        ok(json!({
            "totals": tot,
            "entries": entries,
            "total_entries": total_entries,
        }))
    }
}

async fn run_changes(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(json!({ "changes": app.records().project_changes(&id)? }))
}

async fn run_attempts(State(app): State<Arc<App>>, UrlPath((id, page)): UrlPath<(String, String)>) -> Reply {
    app.known(&id)?;
    if !valid_key(&page) {
        return Err(fail(StatusCode::NOT_FOUND, "no such page"));
    }
    ok(json!({ "attempts": app.records().attempts(&id, &page)? }))
}

async fn run_screens(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    ok(json!({ "pages": app.records().screenshots(&id)? }))
}

async fn run_screen(State(app): State<Arc<App>>, UrlPath((id, page)): UrlPath<(String, String)>) -> Reply {
    app.known(&id)?;
    if !valid_key(&page) {
        return Err(fail(StatusCode::NOT_FOUND, "no such page"));
    }
    match app.records().screenshot(&id, &page)? {
        Some(png) => Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-cache")], png).into_response()),
        None => Err(fail(StatusCode::NOT_FOUND, "no screenshot of this page")),
    }
}

fn waiting(run: &Run) -> Result<(), ApiError> {
    if run.phase == RunPhase::AwaitingApproval {
        return Ok(());
    }
    Err(fail(StatusCode::CONFLICT, "this run has no plan waiting for approval"))
}

#[derive(Deserialize)]
pub(crate) struct RewindBody {
    pub turn: usize,
    #[serde(default)]
    pub revert_files: bool,
}

pub(crate) async fn rewind_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<RewindBody>,
) -> Reply {
    app.known(&id)?;
    if body.turn == 0 {
        return Err(fail(StatusCode::BAD_REQUEST, "turn must be 1 or greater"));
    }
    if app.is_active(&id) {
        return Err(fail(StatusCode::CONFLICT, "cannot rewind a run while it is active"));
    }
    if body.revert_files && !app.ctx().active.lock().unwrap().is_empty() {
        return Err(fail(
            StatusCode::CONFLICT,
            "cannot revert files while another run is building in this checkout",
        ));
    }

    // Read full transcript and locate the turn boundary.
    let live = app.live();
    live.flush(&id);
    let (_, entries) = live.read(&id, 0);
    let mut message = String::new();
    let mut keep_entries = entries.len();
    let mut drop_note_ids: Vec<String> = Vec::new();
    if body.turn == 1 {
        keep_entries = 0;
        message = app
            .records()
            .request(&id)
            .ok()
            .flatten()
            .and_then(|r| r.prompt)
            .unwrap_or_default();
        for e in &entries {
            if e["kind"].as_str() == Some("turn")
                && let Some(arr) = e["notes"].as_array()
            {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        drop_note_ids.push(s.to_string());
                    }
                }
            }
        }
    } else {
        let mut found = false;
        for (idx, e) in entries.iter().enumerate() {
            if e["kind"].as_str() == Some("turn")
                && let Some(t) = e["turn"].as_u64()
                && (t as usize) >= body.turn
            {
                if !found && (t as usize) == body.turn {
                    keep_entries = idx;
                    message = e["text"].as_str().unwrap_or("").to_string();
                    found = true;
                } else if !found {
                    keep_entries = idx;
                    found = true;
                }
                if let Some(arr) = e["notes"].as_array() {
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            drop_note_ids.push(s.to_string());
                        }
                    }
                }
            }
        }
    }

    // Revert files BEFORE mutating events/transcript if requested, so missing checkpoint fails cleanly.
    if body.revert_files {
        crate::checkpoints::restore_async(&app.project(), &id, body.turn)
            .await
            .map_err(|err| fail(StatusCode::CONFLICT, format!("cannot restore checkpoint for turn {}: {err:#}", body.turn)))?;
        if let Some(branch) = app.records().meta(&id)?.and_then(|m| m.branch) {
            let _ = crate::checkpoints::restore_branch_async(&app.project(), &id, body.turn, &branch).await;
        }
    }

    // Truncate events.jsonl before `body.turn`.
    let mut events = app.records().events(&id)?;
    if body.turn == 1 {
        events.clear();
    } else {
        let target_idx = body.turn - 2; // 0th FollowUp/AgentTurn = turn 2, 1st = turn 3, ...
        let mut seen = 0usize;
        if let Some(pos) = events.iter().position(|ev| {
            if matches!(ev, Event::FollowUp | Event::AgentTurn { .. }) {
                let hit = seen == target_idx;
                seen += 1;
                hit
            } else {
                false
            }
        }) {
            events.truncate(pos);
        }
    }
    app.records().save_events(&id, &events)?;

    let cutoff_at = entries
        .get(keep_entries)
        .and_then(|e| e["at"].as_str())
        .map(str::to_string);

    let dropped_entries = live.truncate_transcript(&id, keep_entries)?;
    if body.turn == 1 {
        let _ = app.records().save_changes(&id, &[]);
        let _ = app.records().save_ledger(&id, &[]);
    } else if let Some(ref cutoff) = cutoff_at {
        let cutoff_ts = crate::time::parse_rfc3339(cutoff);
        let before_cutoff = |at: &str| match (crate::time::parse_rfc3339(at), cutoff_ts) {
            (Some(a), Some(b)) => a < b,
            _ => at < cutoff.as_str(),
        };
        if let Ok(mut changes) = app.records().changes(&id) {
            changes.retain(|c| before_cutoff(&c.at));
            let _ = app.records().save_changes(&id, &changes);
        }
        if let Ok(mut ledger) = app.records().ledger(&id) {
            ledger.retain(|l| before_cutoff(&l.at));
            let _ = app.records().save_ledger(&id, &ledger);
        }
    }
    let _ = live.remove_notes(&id, &drop_note_ids);
    crate::checkpoints::prune_from(&app.project(), &id, body.turn + 1);
    app.summary_cache.lock().unwrap().remove(&(app.project(), id.clone()));
    live.notify_events(&id);

    ok(json!({
        "ok": true,
        "turn": body.turn,
        "message": message,
        "reverted_files": body.revert_files,
        "dropped_entries": dropped_entries,
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ApproveBody {
    /// A note the master reads before any worker starts.
    note: Option<String>,
}

pub(crate) async fn approve_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<ApproveBody>>,
) -> Reply {
    waiting(&app.known(&id)?)?;
    if let Some(note) = body.and_then(|Json(body)| body.note).filter(|text| !text.trim().is_empty()) {
        app.live().add_note(&id, "master", note.trim())?;
    }
    app.start(&id, app.request_for(&id)?, Decision::Approve)?;
    accepted(json!({ "id": id }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RejectBody {
    /// What to plan instead. Without it the run goes back to planning and waits.
    prompt: Option<String>,
}

pub(crate) async fn reject_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<RejectBody>>,
) -> Reply {
    waiting(&app.known(&id)?)?;
    let prompt = body.and_then(|Json(body)| body.prompt).filter(|text| !text.trim().is_empty());
    let mut request = app.request_for(&id)?;
    request.plan = None;
    request.prompt = prompt;
    app.start(&id, request.clone(), Decision::Reject)?;
    app.records().save_request(&id, &request)?;
    accepted(json!({ "id": id }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CancelBody {
    mode: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ResumeBody {
    override_budget: Option<bool>,
}

pub(crate) async fn resume_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<ResumeBody>>,
) -> Reply {
    let run = app.known(&id)?;
    let cancelled = run.phase == RunPhase::Failed && app.records().events(&id)?.last() == Some(&tm_core::Event::Cancelled);
    if matches!(run.phase, RunPhase::Done | RunPhase::Failed) && !cancelled {
        return Err(fail(StatusCode::CONFLICT, "this run is over"));
    }
    let mut request = app.request_for(&id)?;
    let override_req = body.and_then(|Json(b)| b.override_budget).unwrap_or(false);
    if let Ok(Some(mut st)) = app.records().status(&id) {
        let guard_active = st
            .get("budget_guard")
            .and_then(|g| g.get("active"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if override_req || guard_active {
            request.continue_over_budget = true;
            let _ = app.records().save_request(&id, &request);
            if let Some(obj) = st.as_object_mut() {
                obj.remove("budget_guard");
                obj.remove("error");
                obj.remove("paused_reason");
                obj.remove("state");
            }
            let _ = app.records().save_status(&id, &st);
        }
    } else if override_req {
        request.continue_over_budget = true;
        let _ = app.records().save_request(&id, &request);
    }
    let decision = if cancelled { Decision::ResumeCancelled } else { Decision::Continue };
    app.start(&id, request, decision)?;
    accepted(json!({ "id": id }))
}

/// One commit on the branch the run was merged into that puts back every file it changed.
/// Refused, with the reason, while the run is going, or when those files were edited since.
pub(crate) async fn undo_run(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    app.known(&id)?;
    if app.is_active(&id) {
        return Err(fail(StatusCode::CONFLICT, format!("run `{id}` is in progress; undo it once it finishes")));
    }
    let (project, records, run) = (app.project(), app.records(), id.clone());
    let undone = tokio::task::spawn_blocking(move || crate::undo::undo_run(&project, &records, &run))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("the undo stopped: {err}")))??;
    match undone {
        crate::undo::Undo::Done { commit, files } => {
            crate::log::note(&format!("run {id}: undone in {commit} ({files} file(s))"));
            ok(json!({ "id": id, "commit": commit, "files": files }))
        }
        crate::undo::Undo::Refused(why) => Err(fail(StatusCode::CONFLICT, why)),
    }
}

async fn delete_run(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let _ = app.known(&id)?;
    app.stop_run_reviews(&id);
    let ctx = app.ctx();
    {
        let active = ctx.active.lock().unwrap();
        if let Some(active) = active.get(&id) {
            let _ = active.cancel_mode.send(crate::CancelMode::Force);
            let _ = active.cancel.send(true);
        }
    }
    ctx.live.approvals.refuse_run(&id);
    ctx.previews.stop(&id);
    app.records()
        .delete_run(&id)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    crate::log::note(&format!("run {id}: deleted"));
    ok(json!({ "ok": true, "deleted": id }))
}

pub(crate) async fn cancel_run(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, body: axum::body::Bytes) -> Reply {
    let run = app.known(&id)?;
    let parsed: CancelBody = if body.is_empty() {
        CancelBody::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let explicit = match parsed.mode.as_deref().map(str::trim) {
        Some("force") | Some("immediate") => Some(crate::CancelMode::Force),
        Some("graceful") | Some("drain") => Some(crate::CancelMode::Graceful),
        Some(other) if !other.is_empty() => {
            return Err(fail(StatusCode::BAD_REQUEST, format!("unknown cancel mode `{other}`: use `graceful` or `force`")));
        }
        _ => None,
    };
    app.stop_run_reviews(&id);
    let ctx = app.ctx();
    {
        let active = ctx.active.lock().unwrap();
        if let Some(active) = active.get(&id) {
            let current = *active.cancel_mode.borrow();
            // A second cancel while already draining gracefully escalates immediately to Force.
            let next = match explicit {
                Some(crate::CancelMode::Force) => crate::CancelMode::Force,
                Some(crate::CancelMode::Graceful) => {
                    if current.is_force() { crate::CancelMode::Force } else { crate::CancelMode::Graceful }
                }
                Some(crate::CancelMode::None) | None => {
                    if current.is_cancelled() { crate::CancelMode::Force } else { crate::CancelMode::Graceful }
                }
            };
            let _ = active.cancel_mode.send(next);
            let _ = active.cancel.send(true);
            ctx.live.push(
                &id,
                &json!({ "id": "master", "role": "master" }),
                "cancelling",
                json!({ "mode": next.as_str().unwrap_or("graceful") }),
            );
            ctx.live.approvals.refuse_run(&id);
            ctx.previews.stop(&id);
            return accepted(json!({ "id": id, "mode": next.as_str().unwrap_or("graceful") }));
        }
    }
    if matches!(run.phase, RunPhase::Done | RunPhase::Failed) {
        if let Ok(Some(mut st)) = app.records().status(&id)
            && st
                .get("budget_guard")
                .and_then(|g| g.get("active"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            if let Some(obj) = st.as_object_mut() {
                if let Some(guard) = obj.get_mut("budget_guard").and_then(Value::as_object_mut) {
                    guard.insert("active".into(), json!(false));
                }
                obj.insert("state".into(), json!("stopped"));
                obj.remove("paused_reason");
            }
            let _ = app.records().save_status(&id, &st);
            app.summary_cache.lock().unwrap().remove(&(app.project(), id.clone()));
            app.live().notify_events(&id);
            return ok(json!({ "id": id, "mode": "stopped" }));
        }
        return Err(fail(StatusCode::CONFLICT, "this run is over"));
    }
    // Not running: drive it once with the cancel flag set, so the log records the end.
    let mut request = app.request_for(&id)?;
    (request.plan, request.prompt) = (None, None);
    app.start(&id, request, Decision::Cancel)?;
    accepted(json!({ "id": id, "mode": "force" }))
}

// What the project knows.

/// Only fetch the cached CLI catalog on explicit phone requests. Do not
/// include shell commands or provider diagnostics in the relay response.
pub(crate) async fn phone_providers(app: &App) -> Value {
    let reports = app.providers.reports(false).await;
    let providers: Vec<_> = reports.into_iter().filter(|p| p.installed)
        .map(|p| json!({"id": p.id, "name": p.name, "installed": true, "models": p.models}))
        .collect();
    json!({"providers": providers})
}

async fn providers(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    // `fresh=1` asks the CLIs now; otherwise a recent list is answered at once.
    let fresh = query.get("fresh").is_some_and(|v| v == "1" || v == "true");
    let reports = match query.get("harness") {
        Some(id) if tm_harness::is_known_provider(id) => vec![if fresh { app.providers.fetch(id).await } else { app.providers.report(id).await }],
        Some(id) => return Err(fail(StatusCode::BAD_REQUEST, format!("unknown harness `{id}`"))),
        None => app.providers.reports(fresh).await,
    };
    ok(json!({ "providers": reports }))
}

type UsageActivityCacheKey = (PathBuf, u64, Option<(u64, u128)>);
static USAGE_ACTIVITY_CACHE: std::sync::OnceLock<Mutex<Option<(UsageActivityCacheKey, Value)>>> =
    std::sync::OnceLock::new();

fn computer_logs_stamp() -> Option<(u64, u128)> {
    let path = crate::computer_logs::log_path()?;
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), mtime))
}

async fn summarize_activity_cached(app: &Arc<App>) -> Value {
    let project = app.project();
    let list_rev = app.computer_team.list_rev();
    let log_stamp = computer_logs_stamp();
    let key = (project, list_rev, log_stamp);
    let cache = USAGE_ACTIVITY_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((ref ck, ref val)) = *cache.lock().unwrap()
        && *ck == key
    {
        return val.clone();
    }
    let records = app.records();
    let rows = app.computer_team.usage_summary_rows();
    let val = tokio::task::spawn_blocking(move || crate::usage::summarize_activity_rows(&records, &rows))
        .await
        .unwrap_or_else(|_| json!({}));
    *cache.lock().unwrap() = Some((key, val.clone()));
    val
}

pub(crate) async fn provider_usage(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let saved = tokio::task::spawn_blocking(move || crate::settings::Settings::load(&project).unwrap_or_default())
        .await
        .unwrap_or_default();
    let live = app.live();
    let usage = live.usage.clone();
    let oauth_polling = saved.usage.oauth_polling;
    let allow_network = !app.offline && !crate::settings::offline_env_enabled();
    let _ = tokio::task::spawn_blocking(move || {
        usage.refresh_with_network(oauth_polling, allow_network);
    })
    .await;
    let activity = summarize_activity_cached(&app).await;
    ok(json!({
        "usage": live.usage.snapshot(),
        "oauth_polling": saved.usage.oauth_polling,
        "warning_threshold_pct": crate::usage::WARNING_THRESHOLD_PCT,
        "activity": activity,
    }))
}

async fn provider_usage_cached(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    let project = app.project();
    let saved = tokio::task::spawn_blocking(move || crate::settings::Settings::load(&project).unwrap_or_default())
        .await
        .unwrap_or_default();
    let live = app.live();
    let usage = live.usage.clone();
    let oauth_polling = saved.usage.oauth_polling;
    let allow_network = !app.offline && !crate::settings::offline_env_enabled();
    let _ = tokio::task::spawn_blocking(move || {
        usage.refresh_with_network(oauth_polling, allow_network);
    })
    .await;
    let activity = summarize_activity_cached(&app).await;
    let bytes = axum::body::Bytes::from(
        serde_json::to_vec(&json!({
            "usage": live.usage.snapshot(),
            "oauth_polling": saved.usage.oauth_polling,
            "warning_threshold_pct": crate::usage::WARNING_THRESHOLD_PCT,
            "activity": activity,
        }))
        .unwrap_or_else(|_| b"{}".to_vec()),
    );
    let etag = content_etag(&bytes);
    json_bytes_reply(&headers, Some(&etag), bytes)
}

async fn provider_usage_refresh(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let saved = tokio::task::spawn_blocking(move || crate::settings::Settings::load(&project).unwrap_or_default())
        .await
        .unwrap_or_default();
    let live = app.live();
    let usage = live.usage.clone();
    let allow_network = !app.offline && !crate::settings::offline_env_enabled();
    let _ = tokio::task::spawn_blocking(move || {
        usage.refresh_with_network(allow_network, allow_network);
    })
    .await;
    for st in tm_harness::setup::provider_statuses().await {
        if st.installed && st.signed_in == Some(true) {
            live.usage.record_signed_in_fallback(
                &st.id,
                st.account,
                "Signed in · live turns tracked locally".into(),
            );
        }
    }
    let activity = summarize_activity_cached(&app).await;
    ok(json!({
        "usage": live.usage.snapshot(),
        "oauth_polling": saved.usage.oauth_polling,
        "warning_threshold_pct": crate::usage::WARNING_THRESHOLD_PCT,
        "activity": activity,
    }))
}

impl App {
    /// [`check_models`] from a fresh list. A report older than [`crate::provider_cache::FRESH`]
    /// is asked again before a previously chosen model is accepted. A model missing from that
    /// fresh list is asked once more, in case the CLI added it after the list was read.
    async fn check_models_cached(&self, roles: &Roles, models: &Models) -> anyhow::Result<()> {
        let cache = self.providers.clone();
        let cached = crate::check_models_with(roles, models, |id: &str| {
            let (cache, id) = (cache.clone(), id.to_string());
            async move { cache.report_for_chosen(&id).await }
        })
        .await;
        if cached.is_ok() {
            return cached;
        }
        crate::check_models_with(roles, models, |id: &str| {
            let (cache, id) = (cache.clone(), id.to_string());
            async move { cache.fetch(&id).await }
        })
        .await
    }

    /// A provider was installed, updated or signed in to: its list and status are asked for again.
    pub(crate) fn forget_provider(&self, id: &str) {
        self.providers.forget(id);
        tm_harness::setup::forget_provider_status(id);
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NewProject {
    /// A single path segment: letters, digits, `_` and `-`.
    name: String,
    prompt: Option<String>,
    plan: Option<Plan>,
    yes: bool,
    roles: serde_json::Map<String, Value>,
    models: serde_json::Map<String, Value>,
    parallel: Option<usize>,
    timeout_secs: Option<u64>,
    template: Option<String>,
    max_cost_usd: Option<f64>,
    estimate_budget_multiplier: Option<f64>,
    /// `auto`, `code` or `agent`, as on a new run.
    mode: Option<String>,
    /// As on a new run (A3).
    permission_mode: Option<String>,
    /// As on a new run (A4).
    goal: Option<String>,
    goal_max_turns: Option<u32>,
    /// Open the new project in this daemon. Defaults to true when a prompt or plan is sent.
    switch: Option<bool>,
    /// Allow coding agents in this run to access Computer & Virtual Chrome CDP tools.
    computer_use: Option<bool>,
    hold: bool,
    workspace: Option<String>,
    attachments: Vec<StagedAttachment>,
}

fn workspace_child(workspace: &std::path::Path, name: &str) -> Result<PathBuf, ApiError> {
    if !valid_key(name) {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "a project name uses letters, digits, `_` and `-`, up to 64 characters",
        ));
    }
    let dest = workspace.join(name);
    if dest.parent() != Some(workspace) {
        return Err(fail(StatusCode::BAD_REQUEST, "a project stays in the workspace"));
    }
    Ok(dest)
}

/// The projects in the workspace: its folders that are git repositories, the open one first.
pub(crate) async fn list_projects(State(app): State<Arc<App>>) -> Reply {
    let current = app.default_project.lock().unwrap().clone();
    let active_by_path: HashMap<PathBuf, usize> = app
        .all_ctxs()
        .into_iter()
        .map(|ctx| {
            let count = ctx.active.lock().unwrap().len();
            (ctx.path.clone(), count)
        })
        .collect();
    let mut list: Vec<Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&app.workspace) {
        for entry in entries.flatten().take(2000) {
            let path = entry.path();
            if !path.is_dir() || !path.join(".git").exists() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = path.real_path().unwrap_or(path);
            let active_runs = active_by_path.get(&path).copied().unwrap_or(0);
            let opened = active_by_path.contains_key(&path);
            list.push(json!({
                "name": name,
                "path": path.display().to_string(),
                "current": path == current,
                "opened": opened,
                "active_runs": active_runs,
            }));
        }
    }
    if !list.iter().any(|p| p["current"] == true) {
        let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let active_runs = active_by_path.get(&current).copied().unwrap_or(0);
        list.push(json!({
            "name": name,
            "path": current.display().to_string(),
            "current": true,
            "opened": true,
            "active_runs": active_runs,
        }));
    }
    list.sort_by(|a, b| b["current"].as_bool().cmp(&a["current"].as_bool()).then(a["name"].as_str().cmp(&b["name"].as_str())));
    ok(json!({ "projects": list, "workspace": app.workspace.display().to_string() }))
}

#[derive(Deserialize)]
pub(crate) struct OpenProject {
    pub path: String,
}

/// Open another project of the workspace, or the one open already.
pub(crate) async fn open_project(State(app): State<Arc<App>>, Json(body): Json<OpenProject>) -> Reply {
    let path = PathBuf::from(body.path.trim())
        .real_path()
        .map_err(|_| fail(StatusCode::NOT_FOUND, format!("`{}` is not a folder on this machine", body.path)))?;
    let current_default = app.default_project.lock().unwrap().clone();
    if path == current_default {
        return ok(json!({ "project": path.display().to_string() }));
    }
    let workspace = app.workspace.real_path().unwrap_or_else(|_| app.workspace.clone());
    if path.parent() != Some(workspace.as_path()) || !path.join(".git").exists() {
        return Err(fail(StatusCode::BAD_REQUEST, "open a git repository that sits in the workspace"));
    }
    app.use_project(path.clone())?;
    ok(json!({ "project": path.display().to_string() }))
}

/// Create a new project folder and repository under the workspace (the current
/// project's parent). With a prompt or a plan, the daemon opens that project and
/// starts its first run.
async fn create_project(State(app): State<Arc<App>>, Json(body): Json<NewProject>) -> Reply {
    let dest = workspace_child(&app.workspace, body.name.trim())?;
    if dest.exists() {
        let empty = dest.is_dir() && dest.read_dir().map(|mut e| e.next().is_none()).unwrap_or(false);
        if !empty {
            return Err(fail(StatusCode::CONFLICT, format!("`{}` already exists", dest.display())));
        }
    }
    let uploads = decode_uploads(body.attachments)?;
    // Validate a first run before creating its directory or changing the open project.
    let (prompt, goal) = prompt_and_goal(body.prompt.filter(|text| !text.trim().is_empty()), body.goal.as_deref(), body.goal_max_turns);
    let switch = body.switch.unwrap_or(prompt.is_some() || body.plan.is_some());
    let start = if switch && (prompt.is_some() || body.plan.is_some()) {
        let saved = crate::settings::Settings::load(&dest).unwrap_or_default();
        let bad_request = |err: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{err:#}"));
        let models: Models = if body.roles.is_empty() {
            with_defaults(&saved.models, body.models).map_err(bad_request)?
        } else {
            with_defaults(&Models::default(), body.models).map_err(bad_request)?
        };
        let roles = Roles::resolve(&crate::settings::Settings::saved_roles(&dest), &body.roles).map_err(bad_request)?;
        app.check_models_cached(&roles, &models).await.map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
        if let Some(name) = &body.template {
            crate::template::load(name).map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
        }
        let mode = mode_of(body.mode.as_deref())?;
        let workspace = workspace_of(body.workspace.as_deref())?;
        let has_custom_plan = body.plan.is_some();
        let request = RunRequest {
            prompt,
            plan: body.plan,
            roles,
            models,
            parallel: body.parallel,
            timeout_secs: body.timeout_secs,
            template: body.template,
            max_cost_usd: body.max_cost_usd,
            estimate_budget_multiplier: body.estimate_budget_multiplier,
            continue_over_budget: false,
            mode,
            permission_mode: permission_mode_of(body.permission_mode.as_deref())?,
            goal: goal.clone(),
            hold: body.hold,
            race: None,
            computer_use: body.computer_use,
            workspace,
            base_ref: None,
            multi_repo_task_id: None,
        };
        let effective_yes = body.yes || (mode == crate::RunMode::Agent && !has_custom_plan);
        let decision = if effective_yes { Decision::Approve } else { Decision::Continue };
        Some((request, decision))
    } else {
        None
    };
    if !dest.exists() {
        std::fs::create_dir_all(&dest).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot create {}: {err}", dest.display())))?;
    }
    let from = app.project();
    crate::git::init_repo(&dest, Some(&from)).map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    let path = dest.real_path().map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    let Some((request, decision)) = start else {
        if switch {
            app.use_project(path.clone())?;
        }
        return ok(json!({ "project": path.display().to_string() }));
    };
    let new_ctx = app.get_or_open_ctx(path.clone())?;
    SCOPED_PROJECT
        .scope(new_ctx, async move {
            let id = format!("run-{}", random_hex(4)?);
            save_uploads(&path, &id, &uploads)?;
            app.records().save_request(&id, &request)?;
            if let Some(spec) = &goal {
                app.records().save_goal(&id, &crate::goals::GoalProgress::initial(spec))?;
            }
            app.start(&id, request, decision)?;
            app.use_project(path.clone())?;
            accepted(json!({ "id": id, "project": path.display().to_string() }))
        })
        .await
}

/// The MCP server's tool names, for the check that the shipped skill names the same ones.
#[cfg(test)]
pub(crate) fn mcp_tool_names() -> Vec<String> {
    connect::tool_names()
}

/// `GET /api/search/runs?q=…`: words from the project's runs (A7), each hit with the run,
/// the entry, the agent and the turn, so the palette can open the run at it.
async fn search_runs(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let q: String = query.get("q").map(|q| q.trim().chars().take(200).collect()).unwrap_or_default();
    let limit = query.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(20).clamp(1, 50);
    let records = app.records();
    let project = app.project();
    let index = app.run_index.clone();
    let found = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let runs = records.run_ids()?;
        let hits = index.search(&project, records.store().as_ref(), &runs, &q, limit, 3);
        // The request's first line names the run in the palette; read once per run.
        let mut heads: HashMap<String, Option<String>> = HashMap::new();
        Ok(hits
            .iter()
            .map(|hit| {
                let head = heads.entry(hit.run.clone()).or_insert_with(|| {
                    records.request(&hit.run).ok().flatten().and_then(|r| r.prompt).and_then(|p| {
                        p.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(80).collect())
                    })
                });
                let mut row = hit.to_json();
                row["prompt_head"] = json!(head);
                row
            })
            .collect())
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err}")))??;
    ok(json!({ "hits": found }))
}

async fn templates() -> Json<Value> {
    Json(json!({ "templates": crate::template::BUILT_IN }))
}

async fn web_search(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let q = query.get("q").map(|q| q.trim().to_string()).unwrap_or_default();
    if q.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "q is required"));
    }
    let endpoint = match query.get("endpoint").map(|e| e.trim()).filter(|e| !e.is_empty()) {
        Some(e) => e.to_string(),
        None => crate::settings::Settings::load(&app.project()).unwrap_or_default().search_endpoint(),
    };
    let url = crate::search::build_url(&endpoint, &q);
    let shown = endpoint.split('?').next().unwrap_or("").to_string();
    let fetched = tokio::task::spawn_blocking(move || {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(6))
            .build()
            .get(&url)
            .set("accept", "application/json")
            .call()
            .map_err(|e| e.to_string())?
            .into_json::<Value>()
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match fetched {
        Ok(value) => ok(json!({ "endpoint": shown, "results": crate::search::parse(&value) })),
        Err(e) => Err(fail(StatusCode::BAD_GATEWAY, format!("the search endpoint {shown} did not answer: {e}"))),
    }
}

async fn search_dictionary(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let catalog = Catalog::open(app.dictionary(), app.commons())?;
    let found = catalog.search(query.get("q").map(String::as_str).unwrap_or(""))?;
    ok(json!({ "entries": found }))
}

async fn show_entry(State(app): State<Arc<App>>, UrlPath(key): UrlPath<String>) -> Reply {
    if !valid_key(&key) {
        return Err(fail(StatusCode::NOT_FOUND, "no such entry"));
    }
    match Catalog::open(app.dictionary(), app.commons())?.resolve(&key)? {
        Some(entry) => ok(json!(entry)),
        None => Err(fail(StatusCode::NOT_FOUND, "no such entry")),
    }
}

pub(crate) async fn errorography(State(app): State<Arc<App>>) -> Reply {
    ok(json!(app.records().book()?))
}

pub(crate) async fn scorecard(State(app): State<Arc<App>>) -> Reply {
    ok(json!(app.records().scorecard(crate::store::SCORECARD_RUNS)?))
}

// The Commons, for other daemons.

async fn commons_entries(State(app): State<Arc<App>>) -> Reply {
    ok(json!({ "entries": LocalStore::open(app.commons())?.entries()? }))
}

async fn commons_add(State(app): State<Arc<App>>, Json(mut entry): Json<DictionaryEntry>) -> Reply {
    let commons = LocalStore::open(app.commons())?;
    if !valid_key(&entry.key) {
        return Err(fail(StatusCode::BAD_REQUEST, "an entry key uses letters, digits, `_` and `-`"));
    }
    if !tm_dictionary::matches_hash(&entry) {
        return Err(fail(StatusCode::BAD_REQUEST, format!("entry {} does not match its hash", entry.key)));
    }
    // The same content is already here, with the pass and fail counts made here.
    if commons.get(&entry.key)?.is_some_and(|have| have.hash == entry.hash) {
        return ok(json!({ "key": entry.key, "hash": entry.hash, "added": false }));
    }
    // Counts are earned on this hub, not taken from whoever sent the entry.
    entry.tier = DictTier::Commons;
    entry.stats = Some(EntryStats { reuses: 0, pass_rate: 1.0, passes: 0, fails: 0 });
    // `put` refuses content that does not match its hash.
    commons.put(&entry).map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(json!({ "key": entry.key, "hash": entry.hash, "added": true }))
}

// Reviews.

#[derive(Deserialize, Default)]
#[serde(default)]
struct NewReview {
    /// A path, a repository URL or a request URL. The project when left out.
    target: Option<String>,
    base: Option<String>,
    head: Option<String>,
    pr: Option<u64>,
    dirty: bool,
    install_lints: bool,
    reviewer: Option<String>,
    verifier: Option<String>,
    reviewer_model: Option<String>,
    verifier_model: Option<String>,
    /// What to look at in particular, from the run composer's Review mode.
    focus: Option<String>,
}

impl App {
    /// A review that was running when the daemon stopped will never finish.
    /// H3: start again, at once, each run of this project whose agents the holder kept for a
    /// next daemon. The run's own drive picks the agents up.
    async fn take_over_held(self: &Arc<Self>) {
        let Some(holder) = &self.holder else { return };
        let mut pairs: Vec<(String, String)> = holder
            .list()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|info| info.kept)
            .filter_map(|info| {
                let proj = info.meta["project"].as_str()?.to_string();
                let run = info.meta["run"].as_str()?.to_string();
                Some((proj, run))
            })
            .collect();
        pairs.sort();
        pairs.dedup();
        for (proj, run) in pairs {
            let Ok(ctx) = self.resolve_project_ctx(&proj) else { continue };
            let app = Arc::clone(self);
            SCOPED_PROJECT
                .scope(ctx, async move {
                    if app.is_active(&run) {
                        return;
                    }
                    let request = match app.request_for(&run) {
                        Ok(request) => request,
                        Err(err) => {
                            eprintln!("taskmaster: run {run} could not be picked up: {err:#}");
                            return;
                        }
                    };
                    match app.start(&run, request, Decision::Continue) {
                        Ok(()) => crate::log::note(&format!("run {run}: picked up from the last daemon")),
                        Err(err) => eprintln!("taskmaster: run {run} could not be picked up: {}", err.1),
                    }
                })
                .await;
        }
    }

    fn close_interrupted_reviews(&self) {
        for id in self.records().review_ids().unwrap_or_default() {
            let Ok(Some(mut job)) = self.records().review(&id) else { continue };
            if job["status"] == "running" {
                job["status"] = json!("failed");
                job["error"] = json!("the daemon stopped before this review finished");
                let _ = self.records().save_review(&id, &job);
            }
        }
    }
}

async fn create_review(State(app): State<Arc<App>>, body: Option<Json<NewReview>>) -> Reply {
    start_review(&app, body.map(|Json(body)| body).unwrap_or_default(), None)
}

/// Review a finished run's whole diff, once, on request. A run never reviews itself.
async fn review_run(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, body: Option<Json<NewReview>>) -> Reply {
    let run = app.known(&id)?;
    if !matches!(run.phase, RunPhase::Done | RunPhase::Failed) {
        return Err(fail(StatusCode::CONFLICT, "review a run once it has finished"));
    }
    let meta = app.records().meta(&id)?.ok_or_else(|| fail(StatusCode::CONFLICT, "this run has not started building"))?;
    let (Some(base), Some(branch)) = (meta.base, meta.branch) else {
        return Err(fail(StatusCode::CONFLICT, "this run built in the project's own working tree, so it has no branch to review"));
    };
    let head = desk::run_head(&app, &id, &branch)
        .ok_or_else(|| fail(StatusCode::CONFLICT, format!("branch `{branch}` is gone and its last commit was not kept")))?;
    let focus = body.and_then(|Json(body)| body.focus);
    // The run's own reviewer and verifier, when it named them; the settings' otherwise.
    let asked = app.request_for(&id).unwrap_or_default();
    let named = |name: &str| (!name.is_empty()).then(|| name.to_string());
    let body = NewReview {
        base: Some(base),
        head: Some(head),
        focus,
        reviewer: named(&asked.roles.reviewer),
        verifier: named(&asked.roles.verifier),
        reviewer_model: asked.models.reviewer.clone(),
        verifier_model: asked.models.verifier.clone(),
        ..Default::default()
    };
    start_review(&app, body, Some(id))
}

async fn cancel_review(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    if !valid_key(&id) {
        return Err(fail(StatusCode::NOT_FOUND, "no such review"));
    }
    let Some(mut job) = app.records().review(&id)? else { return Err(fail(StatusCode::NOT_FOUND, "no such review")) };
    if job["status"] != "running" {
        return Err(fail(StatusCode::CONFLICT, "this review is over"));
    }
    app.stop_review(&id);
    job["status"] = json!("failed");
    job["error"] = json!("cancelled");
    app.records().save_review(&id, &job)?;
    accepted(json!({ "id": id }))
}

impl App {
    /// Abort a review job. Its agents die with it: each runs in its own process group that
    /// is killed when the task's future is dropped.
    fn stop_run_reviews(&self, run: &str) {
        for id in self.records().review_ids().unwrap_or_default() {
            let Ok(Some(mut job)) = self.records().review(&id) else { continue };
            if job["run"] == run && job["status"] == "running" {
                self.stop_review(&id);
                job["status"] = json!("failed");
                job["error"] = json!("cancelled");
                let _ = self.records().save_review(&id, &job);
            }
        }
    }

    fn stop_review(&self, id: &str) {
        if let Some(handle) = self.ctx().reviews.lock().unwrap().remove(id) {
            handle.abort();
        }
    }
}

fn start_review(app: &Arc<App>, body: NewReview, run: Option<String>) -> Reply {
    let defaults = crate::settings::Settings::load(&app.project()).unwrap_or_default().roles;
    let reviewer_name = body.reviewer.filter(|n| !n.is_empty()).unwrap_or(defaults.reviewer);
    let verifier_name = body.verifier.filter(|n| !n.is_empty()).unwrap_or(defaults.verifier);
    if reviewer_name.is_empty() || verifier_name.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "choose a provider for the reviewer and verifier roles first"));
    }
    let bad = |err: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{err:#}"));
    let reviewer = (app.harness)(&reviewer_name).map_err(bad)?;
    let verifier = (app.harness)(&verifier_name).map_err(bad)?;
    let target = body.target.unwrap_or_else(|| app.project().to_string_lossy().into_owned());
    let mut options = tm_review::run::Options::new(target.clone());
    options.base = body.base;
    options.head = body.head;
    options.pr = body.pr;
    options.dirty = body.dirty;
    options.install_lints = body.install_lints;
    options.reviewer_model = body.reviewer_model;
    options.verifier_model = body.verifier_model;
    options.focus = body.focus.clone();

    let id = format!("review-{}", random_hex(4)?);
    let mut job = json!({
        "id": id,
        "status": "running",
        "at": rfc3339_now(),
        "target": target,
        "reviewer": reviewer_name,
        "verifier": verifier_name,
        "run": run,
        "focus": body.focus,
    });
    app.records().save_review(&id, &job)?;
    let ctx = app.ctx();
    let (records, job_id, review_ctx) = (ctx.records.clone(), id.clone(), Arc::clone(&ctx));
    let handle = tokio::spawn(SCOPED_PROJECT.scope(Arc::clone(&ctx), async move {
        match tm_review::run::run(&options, reviewer, verifier).await {
            Ok(report) => {
                job["status"] = json!("done");
                job["text"] = json!(report.render());
                job["report"] = json!(report);
            }
            Err(err) => {
                job["status"] = json!("failed");
                job["error"] = json!(format!("{err:#}"));
            }
        }
        if let Err(err) = records.save_review(&job_id, &job) {
            eprintln!("taskmaster: review {job_id} was not recorded: {err:#}");
        }
        review_ctx.reviews.lock().unwrap().remove(&job_id);
    }));
    ctx.reviews.lock().unwrap().insert(id.clone(), handle.abort_handle());
    accepted(json!({ "id": id }))
}

async fn list_reviews(State(app): State<Arc<App>>) -> Reply {
    let mut jobs = Vec::new();
    for id in app.records().review_ids()? {
        let Some(job) = app.records().review(&id)? else { continue };
        let confirmed = job["report"]["findings"]
            .as_array()
            .map(|list| list.iter().filter(|finding| finding["outcome"] == "confirmed").count());
        jobs.push(json!({
            "id": job["id"],
            "status": job["status"],
            "cancelled": job["error"] == "cancelled",
            "at": job["at"],
            "target": job["target"],
            "run": job["run"],
            "confirmed": confirmed,
        }));
    }
    jobs.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    ok(json!({ "reviews": jobs }))
}

async fn show_review(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    if !valid_key(&id) {
        return Err(fail(StatusCode::NOT_FOUND, "no such review"));
    }
    match app.records().review(&id)? {
        Some(job) => ok(job),
        None => Err(fail(StatusCode::NOT_FOUND, "no such review")),
    }
}

// The tailnet.

/// The IPv4 address Tailscale gives this machine. It is inside 100.64.0.0/10.
pub fn tailscale_ipv4() -> anyhow::Result<Ipv4Addr> {
    let output = std::process::Command::new("tailscale")
        .args(["ip", "-4"])
        .output()
        .context("tailscale is not installed")?;
    if !output.status.success() {
        bail!("tailscale is not running");
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let Ok(ip) = line.trim().parse::<Ipv4Addr>() else { continue };
        if is_tailscale(ip) {
            return Ok(ip);
        }
    }
    bail!("tailscale has no IPv4 address in 100.64.0.0/10");
}

pub fn is_tailscale(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_range_is_the_cgnat_block() {
        assert!(is_tailscale("100.64.0.1".parse().unwrap()));
        assert!(is_tailscale("100.127.255.255".parse().unwrap()));
        assert!(!is_tailscale("100.63.0.1".parse().unwrap()));
        assert!(!is_tailscale("127.0.0.1".parse().unwrap()));
        assert!(!is_tailscale("10.0.0.1".parse().unwrap()));
    }

    #[test]
    fn a_reply_tag_follows_the_content_and_outlives_a_restart() {
        let tag = content_etag(b"[1]");
        assert_eq!(tag, content_etag(b"[1]"));
        // Same length, different content.
        assert_ne!(tag, content_etag(b"[2]"));
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, tag.parse().unwrap());
        assert!(etag_matches(&headers, &tag));
        assert!(!etag_matches(&headers, &content_etag(b"[2]")));
    }

    #[tokio::test]
    async fn frontend_caches_static_assets_and_serves_304_on_matching_etag() {
        let root = std::env::temp_dir().join(format!("tm-api-asset-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let web = root.join("web");
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::write(web.join("index.html"), "<!doctype html><html></html>").unwrap();
        std::fs::write(web.join("assets/app-123.js"), "console.log('cached');").unwrap();
        std::fs::write(web.join("assets/app-123.js.br"), "brotli-bytes").unwrap();
        std::fs::write(web.join("assets/app-123.js.gz"), "gzip-bytes").unwrap();

        let auth = Arc::new(crate::PairingAuth::new(Records::files(&proj)).unwrap());
        let initial_ctx = Arc::new(ProjectCtx {
            path: proj.clone(),
            records: Records::files(&proj),
            dictionary: root.join("dict"),
            commons: root.join("commons"),
            active: Mutex::new(HashMap::new()),
            live: Arc::new(Live::new(Arc::new(crate::store::FileStore::in_project(&proj)))),
            previews: crate::preview::Previews::new(proj.clone(), String::new()),
            reviews: Mutex::new(HashMap::new()),
        });
        let mut projects = HashMap::new();
        projects.insert(proj.clone(), initial_ctx);
        let app = Arc::new(App {
            workspace: root.clone(),
            projects: Mutex::new(projects),
            project_hint_cache: Mutex::new(HashMap::new()),
            default_project: Mutex::new(proj.clone()),
            preview_command: String::new(),
            approvals_policy: Mutex::new(crate::approvals::Policy::default()),
            alerts_tx: Mutex::new(None),
            auth,
            owner_auth: Arc::new(crate::owner_auth::OwnerAuth::open(&proj.join(".taskmaster")).unwrap()),
            store: None,
            remote: None,
            harness: Arc::new(tm_harness::harness),
            web: Some(web),
            asset_cache: Mutex::new(HashMap::new()),
            summary_cache: Mutex::new(HashMap::new()),
            run_index: Arc::default(),
            runs_tracker: Mutex::new(RunsTracker::default()),
            addr: ([127, 0, 0, 1], 0).into(),
            providers: Default::default(),
            editor: Mutex::new(String::new()),
            jobs: Arc::new(crate::jobs::Jobs::new(crate::jobs::default_planner())),
            terms: terms::Terminals::default(),
            look: crate::look::Look::new(),
            skills_root: root.join("skills"),
            skills_fetch: Arc::new(crate::skills::Web),
            idempotency: Mutex::new(HashMap::new()),
            holder: None,
            push: None,
            router: std::sync::OnceLock::new(),
            network: Mutex::new(None),
            phone_link_path: None,
            phone_link: Mutex::new(None),
            phone_link_turn: tokio::sync::Mutex::new(()),
            offline: false,
            browser: false,
            code: None,
            computer_team: Arc::new(crate::computer_team::ComputerTeamManager::new()),
            supabase: Arc::new(crate::supabase::SupabaseBridge::new(None)),
        });

        let first = frontend(
            State(app.clone()),
            Method::GET,
            HeaderMap::new(),
            "/assets/app-123.js".parse().unwrap(),
        )
        .await;
        assert_eq!(first.status(), StatusCode::OK);
        let etag = first.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();
        assert_eq!(first.headers().get(header::CACHE_CONTROL).unwrap(), "public, max-age=31536000, immutable");
        assert_eq!(app.asset_cache.lock().unwrap().len(), 1);

        let mut req_headers = HeaderMap::new();
        req_headers.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
        let second = frontend(
            State(app.clone()),
            Method::GET,
            req_headers,
            "/assets/app-123.js".parse().unwrap(),
        )
        .await;
        assert_eq!(second.status(), StatusCode::NOT_MODIFIED);

        let mut encoded = HeaderMap::new();
        encoded.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
        let third = frontend(State(app.clone()), Method::GET, encoded, "/assets/app-123.js".parse().unwrap()).await;
        assert_eq!(third.status(), StatusCode::OK);
        assert_eq!(third.headers().get(header::CONTENT_ENCODING).unwrap(), "br");
        assert_eq!(third.headers().get(header::VARY).unwrap(), "Accept-Encoding");
        let body = axum::body::to_bytes(third.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"brotli-bytes");

        let mut gzip_only = HeaderMap::new();
        gzip_only.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let fourth = frontend(State(app.clone()), Method::GET, gzip_only, "/assets/app-123.js".parse().unwrap()).await;
        assert_eq!(fourth.headers().get(header::CONTENT_ENCODING).unwrap(), "gzip");
        let body = axum::body::to_bytes(fourth.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"gzip-bytes");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn managing_device_connections_requires_admin() {
    for path in ["/api/connect/network", "/api/connect/anywhere", "/api/t3-code/connect", "/api/t3-code/sync", "/api/connect/supabase/pair"] {
        assert_eq!(required_scope(&Method::POST, path), "admin");
    }
    assert_eq!(required_scope(&Method::POST, "/api/t3-code/prompt"), "runs:write");
}
