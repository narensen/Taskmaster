//! The daemon against a fake harness. No model is started.

use tm_harness::paths::RealPath as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::bail;
use async_trait::async_trait;
use tm_core::{WorkUnit, 
    Book, ContractFile, DictTier, EntryKind, EntryStats, Estimate, Event, Mistake, PagePlan, Plan, Run, RunPhase,
    PROMOTE_AT,
};
use tm_dictionary::LocalStore;
use tm_harness::{Harness, HarnessEvent, PermissionGate, RunSummary, Usage, WorkerTask};
use tokio::sync::{Barrier, Notify, mpsc, watch};

use crate::store::Records;
use crate::{Config, Harnesses, Outcome, drive, evaluate, run_directory};

/// Local test runs can lack optional Python tools. CI provisions them and
/// requires these tests. Never swallow failures from the test itself.
pub(crate) fn python_ready(interpreter: &Path, module: &str) -> bool {
    let probe = std::process::Command::new(interpreter)
        .args(["-c", "import importlib, sys; importlib.import_module(sys.argv[1])", module])
        .output();
    let reason = match probe {
        Ok(out) if out.status.success() => return true,
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        Err(err) => err.to_string(),
    };
    let why = format!("{} cannot import {module}: {reason}", interpreter.display());
    assert!(std::env::var_os("TM_REQUIRE_PY_TESTS").is_none(), "{why}");
    eprintln!("skipping Python integration test: {why}");
    false
}

enum Mode {
    Write,
    Outside,
    Conform,
    Amend,
    ConfirmFinding,
    CrossImport,
    /// `Some` waits until that many workers are inside the build at once.
    Parallel(Option<Arc<Barrier>>),
    Cancel(watch::Sender<bool>),
    /// Page `a` is split in two units that must be inside the build together.
    Units(Arc<Barrier>),
    Boom,
    /// Every attempt produces no files, so the page fails.
    Nothing,
    /// Page `a` fails three times, then passes with a fix the later page should see.
    Learn,
    /// Writes bytes that differ from a page already committed at HEAD.
    Rebuild,
    /// The first reply is a usable plan.
    Plan,
    /// The first reply cites a missing key. The second reply defines it.
    PlanFix,
    /// The first reply rewrites an existing entry. The second cites it unchanged.
    PlanClash,
    /// Every reply has no pages.
    PlanBad,
    /// Page `a`'s first agent stalls waiting on its model.
    Stall,
    /// Pages are UI files; the checker asks for one fix on page `a` and passes the rest.
    Checked,
    /// The planner thinks, keeps calling tools, and never writes, until it is stopped.
    Overthink,
    /// Page `a`'s first build fails because the account has no balance left (HTTP 402).
    Broke,
    /// Every build tries `poetry lock` in a shell, is refused, and changes nothing.
    Refused,
    /// The plan sketches two phases: `a` now, `b` once `a`'s interfaces are locked.
    Phased,
    /// First fast-path worker calls `escalate_to_planner` via MCP; second run plans normally.
    EscalateOnce,
    /// Page `a` hits a short 429 (`retry_after_secs: 1`), pauses, and auto-retries cleanly.
    QuotaRetryOnce,
    /// Page `b` writes partial scratch work then hits a long 429 beyond `max_wait_secs` -> paused checkpoint + worktree preserved.
    QuotaPauseLong,
}

struct World {
    mode: Mode,
    calls: Mutex<Vec<String>>,
    /// The fake says its agents run inside the sandbox, so builders get a shell.
    sandboxed: std::sync::atomic::AtomicBool,
    /// For each call: whether it was read-only, and the shell it was given.
    shells: Mutex<Vec<(bool, Option<tm_harness::ShellScope>)>>,
    /// The fake keeps a builder's session open after its turn, like an ACP agent.
    keeps: std::sync::atomic::AtomicBool,
    plans: AtomicUsize,
    a: AtomicUsize,
    b: AtomicUsize,
    reviews: AtomicUsize,
    inflight: AtomicUsize,
    max_inflight: AtomicUsize,
    b_done: Notify,
}

struct Script {
    text: String,
    files: Vec<(String, Option<String>)>,
}

impl Script {
    fn text(text: &str) -> Self {
        Script { text: text.into(), files: vec![] }
    }

    fn page(id: &str, body: &str) -> Self {
        Script { text: "done".into(), files: vec![(format!("app/{id}/page.ts"), Some(body.into()))] }
    }
}

struct Fake(Arc<World>);

#[async_trait]
impl Harness for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn sandboxed_shell(&self) -> bool {
        self.0.sandboxed.load(Ordering::SeqCst)
    }

    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
        let id = task.brief.split("Build page `").nth(1).and_then(|rest| rest.split('`').next()).map(str::to_string);
        let cwd = task.cwd.clone();
        let result = self.run(task, gate, events).await;
        let keep = self.0.keeps.load(Ordering::SeqCst) && result.as_ref().is_ok_and(|s| s.ok);
        match id.filter(|_| keep) {
            Some(id) => (result, Some(Box::new(FakeSession { world: self.0.clone(), id, cwd }))),
            None => (result, None),
        }
    }

    async fn run(
        &self,
        task: WorkerTask,
        _gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> anyhow::Result<RunSummary> {
        let planning = task.brief.contains("Plan this product and lock its contracts.") || task.brief.contains("Plan this small product quickly.");
        if matches!(self.0.mode, Mode::Overthink) && planning && !task.brief.contains("You were stopped because") {
            self.0.calls.lock().unwrap().push(format!("{}\n[effort={}][dictionary={}]", task.brief, task.effort.as_deref().unwrap_or("default"), task.dictionary.is_some()));
            let _ = events.send(HarnessEvent::Thought { text: "One page, a greeting card, cites greet.".into() }).await;
            for n in 0..30 {
                let input = serde_json::json!({ "path": format!("dir{n}") });
                let _ = events.send(HarnessEvent::ToolCall { id: format!("look{n}"), name: "list_dir".into(), input }).await;
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
            anyhow::bail!("the planner was never stopped");
        }
        self.0.shells.lock().unwrap().push((task.read_only, task.shell.clone()));
        if matches!(self.0.mode, Mode::Broke) {
            // Normal Broke flow handles below in World::respond.
        }
        if matches!(self.0.mode, Mode::QuotaPauseLong)
            && (task.brief.contains("Build page `b`") || task.brief.contains("Build unit `b`"))
        {
            std::fs::write(task.cwd.join("partial-b.txt"), "kept across pause\n")?;
        }
        if matches!(self.0.mode, Mode::Refused) && task.brief.contains("Build page `") {
            let input = serde_json::json!({ "command": "poetry lock" });
            let _ = events.send(HarnessEvent::ToolCall { id: "sh1".into(), name: "Bash".into(), input }).await;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "Bash".into(), allowed: false }).await;
        }
        if matches!(self.0.mode, Mode::EscalateOnce)
            && (task.brief.contains("Build page `unit`")
                || task.brief.contains("Build unit `unit`")
                || task.brief.contains("Build page `edit`")
                || task.brief.contains("Build unit `edit`"))
            && self.0.a.fetch_add(1, Ordering::SeqCst) == 0
            && let Some(dict) = task.dictionary.clone()
        {
            tokio::task::spawn_blocking(move || {
                let resp: serde_json::Value = ureq::post(&dict.url)
                    .set("Authorization", &format!("Bearer {}", dict.bearer_token))
                    .set("Content-Type", "application/json")
                    .send_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 91,
                        "method": "tools/call",
                        "params": {
                            "name": "mcp_dictionary_escalate_to_planner",
                            "arguments": {
                                "reason": "needs separate frontend and backend modules",
                                "summary": "discovered distinct api and ui subsystems",
                                "suggested_units": ["api", "ui"],
                                "files_touched": ["app.py"]
                            }
                        }
                    }))
                    .expect("MCP escalate_to_planner POST failed")
                    .into_json()
                    .expect("invalid MCP JSON");
                assert!(resp["result"]["content"].is_array(), "escalate MCP failed: {resp}");
            })
            .await?;
        }
        let script = self.0.respond(&task).await?;
        // Thoughts and tool calls go to the transcript, never into the answer.
        let _ = events.send(HarnessEvent::Thought { text: "thinking".into() }).await;
        for (path, _) in &script.files {
            let input = serde_json::json!({ "file_path": path });
            let _ = events.send(HarnessEvent::ToolCall { id: "t1".into(), name: "Write".into(), input }).await;
            let _ = events.send(HarnessEvent::ToolResult {
                id: "t1".into(),
                text: "recorded-tool-result".into(),
                diff: Some("--- a/app/a/page.ts\n+++ b/app/a/page.ts\n+export\n".into()),
            }).await;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "Write".into(), allowed: true }).await;
        }
        for (path, content) in script.files {
            let full = task.cwd.join(&path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match content {
                Some(text) => std::fs::write(full, text)?,
                None => {
                    let _ = std::fs::remove_file(full);
                }
            }
        }
        let _ = events.send(HarnessEvent::Text { text: script.text }).await;
        let usage = Usage { input: 100, output: 20, cache_read: 0, cache_write: 0 };
        Ok(RunSummary { ok: true, usage, cost_usd: Some(0.01), denied: 0, freed: Some(tm_harness::Freed { processes: 1, lingering: 0 }), requests: None })
    }
}

/// A builder's session the fake kept open. A follow-up fixes the page the plain way.
struct FakeSession {
    world: Arc<World>,
    id: String,
    cwd: PathBuf,
}

#[async_trait]
impl tm_harness::Session for FakeSession {
    async fn follow_up(&mut self, text: String, events: mpsc::Sender<HarnessEvent>, _timeout: Duration) -> anyhow::Result<RunSummary> {
        self.world.calls.lock().unwrap().push(format!("[follow-up {}] {text}", self.id));
        std::fs::create_dir_all(self.cwd.join(format!("app/{}", self.id)))?;
        std::fs::write(self.cwd.join(format!("app/{}/page.ts", self.id)), format!("export const page = \"{}\"; // fixed\n", self.id))?;
        let _ = events.send(HarnessEvent::Text { text: "fixed".into() }).await;
        Ok(RunSummary { ok: true, usage: Usage { input: 10, output: 5, cache_read: 90, cache_write: 0 }, cost_usd: Some(0.001), denied: 0, freed: None, requests: None })
    }

    async fn close(self: Box<Self>) -> tm_harness::Freed {
        tm_harness::Freed::default()
    }
}

impl World {
    fn new(mode: Mode) -> Arc<Self> {
        Arc::new(World {
            mode,
            calls: Mutex::new(Vec::new()),
            sandboxed: std::sync::atomic::AtomicBool::new(false),
            shells: Mutex::new(Vec::new()),
            keeps: std::sync::atomic::AtomicBool::new(false),
            plans: AtomicUsize::new(0),
            a: AtomicUsize::new(0),
            b: AtomicUsize::new(0),
            reviews: AtomicUsize::new(0),
            inflight: AtomicUsize::new(0),
            max_inflight: AtomicUsize::new(0),
            b_done: Notify::new(),
        })
    }

    fn harnesses(self: &Arc<Self>) -> Harnesses {
        let harness: Arc<dyn Harness> = Arc::new(Fake(self.clone()));
        Harnesses {
            worker: harness.clone(),
            mid: harness.clone(),
            master: harness.clone(),
            reviewer: harness.clone(),
            verifier: harness,
        }
    }

    async fn respond(&self, task: &WorkerTask) -> anyhow::Result<Script> {
        let brief = task.brief.clone();
        // How the call was made rides on the recorded brief, after the text the daemon sent.
        let skills = std::fs::read_dir(task.cwd.join(".taskmaster/skills")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>().join(",")).unwrap_or_default();
        let how = format!("\n[effort={}][dictionary={}][skills={skills}]", task.effort.as_deref().unwrap_or("default"), task.dictionary.is_some());
        self.calls.lock().unwrap().push(format!("{brief}{how}"));
        if brief.contains("Plan this product and lock its contracts.") || brief.contains("Plan this small product quickly.") || brief.contains("Repair this plan.") {
            return Ok(Script::text(&self.plan_reply()));
        }
        if brief.contains("Suggest the one message they are most likely to send next") {
            return Ok(Script::text("\"Add a test for the empty cart.\""));
        }
        if brief.contains("Plan phase 2 of 2") {
            return Ok(Script::text(r#"{"contracts":[],"units":[{"id":"b","route":"/b","owned_glob":"app/b/**","cites":[],"brief":"Implement b on top of a."}],"dictionary":[]}"#));
        }
        if brief.contains("Read these notes and decide what the agents should do next.") {
            let echoed: String = brief.lines().filter(|line| line.starts_with("- to ")).map(|line| format!("{line}\n")).collect();
            return Ok(Script::text(&format!("Follow the notes.\n{echoed}")));
        }
        if let Mode::Units(barrier) = &self.mode
            && let Some(unit) = brief.split("You are unit `").nth(1).and_then(|rest| rest.split('`').next())
        {
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_inflight.fetch_max(now, Ordering::SeqCst);
            barrier.wait().await;
            let (path, body) = if unit == "markup" { ("app/a/index.html", "<h1>a</h1>\n") } else { ("app/a/main.js", "console.log(1);\n") };
            return Ok(Script { text: format!("done\nRELEASE page:a/{unit}"), files: vec![(path.into(), Some(body.into()))] });
        }
        if let Some(id) = brief.split("Build page `").nth(1).or_else(|| brief.split("Build unit `").nth(1)).and_then(|rest| rest.split('`').next()) {
            if matches!(self.mode, Mode::Broke) && id == "a" && self.a.fetch_add(1, Ordering::SeqCst) == 0 {
                bail!(r#"`session/prompt` failed: {{"code":-32603,"message":"API error (status 402 Payment Required): Grok Build usage balance exhausted"}}"#);
            }
            if matches!(self.mode, Mode::QuotaRetryOnce) && id == "a" && self.a.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(tm_harness::QuotaError {
                    is_rate_limit: true,
                    reset: Some("in 1s".into()),
                    retry_after_secs: Some(1),
                    raw: "HTTP 429 Too Many Requests".into(),
                }
                .into());
            }
            if matches!(self.mode, Mode::QuotaPauseLong) && id == "b" && self.b.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(tm_harness::QuotaError {
                    is_rate_limit: true,
                    reset: Some("in 200s".into()),
                    retry_after_secs: Some(200),
                    raw: "HTTP 429 Too Many Requests".into(),
                }
                .into());
            }
            if matches!(self.mode, Mode::Stall) && id == "a" && self.a.load(Ordering::SeqCst) == 0 {
                assert!(task.stall.is_some(), "a worker runs with a stall limit");
                self.a.fetch_add(1, Ordering::SeqCst);
                return Err(tm_harness::Stalled(Duration::from_secs(60)).into());
            }
            return self.build(id).await;
        }
        if brief.contains("objected to Dictionary") {
            return self.arbitrate();
        }
        if brief.contains("Check one page another agent has just built") {
            assert!(task.read_only && task.cwd.join("diff.patch").is_file(), "the checker reads the diff in its own directory");
            let first = self.reviews.fetch_add(1, Ordering::SeqCst) == 0;
            if brief.contains("Page `a`") && first {
                return Ok(Script::text("One thing.\n- app/a/page.tsx: the total is never shown"));
            }
            return Ok(Script::text("pass"));
        }
        if brief.contains("Decide whether it is real") {
            let real = matches!(self.mode, Mode::ConfirmFinding);
            return Ok(Script::text(if real { "{\"real\": true}" } else { "{\"real\": false}" }));
        }
        if brief.contains("Decide independently for EACH numbered claim") {
            let real = matches!(self.mode, Mode::ConfirmFinding);
            let count = brief.lines().filter(|l| l.trim_start().chars().next().is_some_and(|c| c.is_ascii_digit()) && l.contains(" at line ")).count();
            let items: Vec<String> = (0..count).map(|i| format!("{{\"index\":{i},\"real\":{real}}}")).collect();
            return Ok(Script::text(&format!("[{}]", items.join(","))));
        }
        if brief.contains("the output names no file any unit owns") {
            // The master's fix: a file the project's build looks for.
            return Ok(Script { text: "fixed".into(), files: vec![("fixed.txt".into(), Some("ok\n".into()))] });
        }
        if brief.contains("Shared files this run wrote fail the project's checks") {
            if matches!(self.mode, Mode::Nothing) {
                return Ok(Script::text("I could not find the problem."));
            }
            // The second file is not on the list the master was given.
            return Ok(Script {
                text: "fixed".into(),
                files: vec![
                    ("contracts/types.ts".into(), Some("export type Id = string; // repaired\n".into())),
                    ("app/a/page.ts".into(), Some("hacked\n".into())),
                ],
            });
        }
        // A review of a repository, started through the API, not a run's own review.
        if brief.contains("You are reviewing a code change") {
            let found = matches!(self.mode, Mode::ConfirmFinding) && !brief.contains("security problems only");
            return Ok(Script::text(if found {
                "[{\"file\":\"src/lib.ts\",\"line\":1,\"kind\":\"bug\",\"failure\":\"returns the wrong total when the cart is empty\"}]"
            } else {
                "[]"
            }));
        }
        if brief.contains("reviewing one connection") || brief.contains("reviewing all connections") || brief.contains("security problems") {
            return Ok(self.review(&brief));
        }
        bail!("unexpected brief: {}", brief.chars().take(240).collect::<String>());
    }

    fn plan_reply(&self) -> String {
        let n = self.plans.fetch_add(1, Ordering::SeqCst);
        let greet = r#"{"key":"greet","kind":"hint","summary":"greeting","content":"export const greet = \"hi\";\n","stack":"next@15"}"#;
        match &self.mode {
            Mode::PlanFix if n == 0 => plan_json("greet", ""),
            Mode::PlanClash if n == 0 => plan_json(
                "theme",
                r#"{"key":"theme","kind":"hint","summary":"light","content":"export const theme = \"light\";\n","stack":"next"}"#,
            ),
            Mode::PlanClash => plan_json("theme", ""),
            Mode::PlanBad => {
                r#"{"contracts":[],"pages":[],"estimate":{"tokens":0,"usd":0},"dictionary":[]}"#.into()
            }
            Mode::Phased => format!(
                r#"{{"kind":"web","phases":[{{"id":"core","goal":"the shared core","test":"npm test"}},{{"id":"rest","goal":"the rest on top of it"}}],
                "contracts":[{{"path":"contracts/types.ts","content":"export type Id = string;\n"}}],
                "units":[{{"id":"a","route":"/a","owned_glob":"app/a/**","cites":["greet"],"brief":"Implement a."}}],"dictionary":[{greet}]}}"#
            ),
            _ => plan_json("greet", greet),
        }
    }

    async fn build(&self, id: &str) -> anyhow::Result<Script> {
        let n = match id {
            "a" => self.a.fetch_add(1, Ordering::SeqCst),
            "b" => self.b.fetch_add(1, Ordering::SeqCst),
            _ => 0,
        };
        if matches!(self.mode, Mode::Parallel(_)) {
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_inflight.fetch_max(now, Ordering::SeqCst);
            if let Mode::Parallel(Some(barrier)) = &self.mode {
                barrier.wait().await;
            } else {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            self.inflight.fetch_sub(1, Ordering::SeqCst);
        }
        match &self.mode {
            Mode::Boom if id == "b" => bail!("boom"),
            Mode::Cancel(tx) => {
                let _ = tx.send(true);
                Ok(Script::page(id, &format!("export const page = \"{id}\";\n")))
            }
            Mode::Outside if id == "a" && n == 0 => Ok(Script {
                text: "done".into(),
                files: vec![
                    ("app/a/page.ts".into(), Some("export const a = 1;\n".into())),
                    ("contracts/types.ts".into(), Some("hacked\n".into())),
                ],
            }),
            // The repair keeps the owned file. The contract edit from the first attempt stays out.
            Mode::Outside if id == "a" => Ok(Script::page(id, "export const a = 1;\n")),
            Mode::Conform if id == "a" && n == 0 => {
                Ok(Script::text("{\"flag\":{\"key\":\"auth\",\"issue\":\"missing role\"}}"))
            }
            Mode::Amend if id == "a" && n == 0 => {
                self.b_done.notified().await;
                Ok(Script::text("{\"flag\":{\"key\":\"auth\",\"issue\":\"missing role\"}}"))
            }
            Mode::Amend if id == "b" && n == 0 => {
                let script = Script::page(id, "export const b = 1;\n");
                self.b_done.notify_one();
                Ok(script)
            }
            Mode::CrossImport if id == "a" && n == 0 => {
                Ok(Script::page(id, "import { b } from \"../b/page\";\nexport const a = 1;\n"))
            }
            Mode::CrossImport if id == "a" => Ok(Script::page(id, "export const a = 2;\n")),
            Mode::ConfirmFinding if id == "a" && n >= 1 => Ok(Script::page(id, "export const a = 2;\n")),
            Mode::Nothing | Mode::Refused => Ok(Script::text("I made no edits to this page.")),
            Mode::Learn if id == "a" && n < 3 => Ok(Script::text("no files yet")),
            Mode::Learn if id == "a" => Ok(Script {
                text: "Read the route param before rendering the header.".into(),
                files: vec![("app/a/page.ts".into(), Some(format!("export const a = {n};\n")))],
            }),
            Mode::Rebuild => Ok(Script::page(id, &format!("export const rebuilt = \"{id}\";\n"))),
            Mode::Checked => Ok(Script {
                text: "done".into(),
                files: vec![(format!("app/{id}/page.tsx"), Some(format!("export const page = \"{id}\"; // attempt {n}\n")))],
            }),
            _ => Ok(Script::page(id, &format!("export const page = \"{id}\";\n"))),
        }
    }

    fn arbitrate(&self) -> anyhow::Result<Script> {
        let text = if matches!(self.mode, Mode::Amend) {
            "{\"resolution\":\"amended\",\"kind\":\"hint\",\"summary\":\"roles required\",\"content\":\"export const ROLES = ['admin'];\\n\",\"stack\":\"next@15\"}"
        } else {
            "{\"resolution\":\"conform\"}"
        };
        Ok(Script::text(text))
    }

    fn review(&self, brief: &str) -> Script {
        if brief.contains("security problems") {
            return Script::text("[]");
        }
        let n = self.reviews.fetch_add(1, Ordering::SeqCst);
        let finding = matches!(self.mode, Mode::ConfirmFinding) && n == 0;
        if finding {
            Script::text(
                "[{\"page\":\"a\",\"file\":\"\",\"line\":0,\"failure\":\"no\"},\
                  {\"page\":\"a\",\"file\":\"app/a/page.ts\",\"line\":1,\"failure\":\"empty id renders a blank header for guests\"}]",
            )
        } else {
            Script::text("[]")
        }
    }
}

fn plan_json(cite: &str, entry: &str) -> String {
    format!(
        r#"{{"contracts":[{{"path":"contracts/types.ts","content":"export type Id = string;\n"}}],"pages":[{{"id":"a","route":"/a","owned_glob":"app/a/**","cites":["{cite}"],"brief":"Implement a."}}],"estimate":{{"tokens":4,"usd":0}},"dictionary":[{entry}]}}"#
    )
}

fn plan(pages: &[(&str, &[&str])]) -> Plan {
    Plan {
        contracts: vec![ContractFile { path: "contracts/types.ts".into(), content: "export type Id = string;\n".into(), phase: 0 }],
        pages: pages
            .iter()
            .map(|(id, cites)| PagePlan {
                id: (*id).into(),
                route: format!("/{id}"),
                owned_glob: format!("app/{id}/**"),
                cites: cites.iter().map(|c| (*c).to_string()).collect(),
                brief: format!("Implement {id}."),
                ..Default::default()
            })
            .collect(),
        estimate: Estimate { tokens: 10, usd: 0.01, ..Default::default() },
        ..Default::default()
    }
}

struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repo(name: &str) -> Tmp {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tm-daemon-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "Test"]);
    git(&dir, &["config", "user.email", "test@example.invalid"]);
    Tmp(dir)
}

#[cfg(unix)]
fn socket_temp_dir() -> PathBuf {
    let temp = std::env::temp_dir();
    if temp.as_os_str().len() > 50 && Path::new("/tmp").is_dir() {
        PathBuf::from("/tmp")
    } else {
        temp
    }
}

/// A repository that already has a commit, so a run gets a branch of its own.
fn seeded(name: &str) -> Tmp {
    let tmp = repo(name);
    std::fs::write(tmp.0.join("README.md"), "# project\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "start"]);
    tmp
}

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn git(repo: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
}

fn prompt_config(project: &Path, prompt: &str, yes: bool) -> Config {
    let mut config = Config::new(project);
    config.prompt = Some(prompt.into());
    config.yes = yes;
    config.parallel = 1;
    config.timeout = Duration::from_secs(30);
    config
}

fn config(project: &Path, plan: Plan, yes: bool, parallel: usize) -> Config {
    let mut config = Config::new(project);
    config.plan = Some(plan);
    config.yes = yes;
    config.parallel = parallel;
    config.timeout = Duration::from_secs(30);
    config
}

async fn run(config: Config, world: &Arc<World>) -> anyhow::Result<Outcome> {
    let harnesses = world.harnesses();
    match tokio::time::timeout(Duration::from_secs(20), drive(config, harnesses)).await {
        Ok(result) => result,
        Err(_) => bail!("daemon timed out\n{}", world.calls.lock().unwrap().join("\n---\n")),
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn log(repo: &Path) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["log", "--format=%s"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test]
async fn happy_path_locks_contracts_and_merges_each_page() {
    let tmp = repo("happy");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"]), ("b", &["greet"])]), true, 4), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("contracts/types.ts")), "export type Id = string;\n");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
    assert!(read(&tmp.0.join("app/b/page.ts")).contains("\"b\""));
    let architecture = read(&tmp.0.join(".taskmaster/ARCHITECTURE.md"));
    assert!(architecture.contains("greet") && architecture.contains("app/a/**"));
    let changes = read(&tmp.0.join(".taskmaster/CHANGES.md"));
    assert!(changes.contains("page built") && changes.contains("contracts locked"));
    let subjects = log(&tmp.0);
    assert!(subjects.contains("taskmaster: lock contracts"));
    assert!(subjects.contains("taskmaster: built page a") && subjects.contains("taskmaster: built page b"));
    let events = read(&run_directory(&tmp.0, "current").join("events.jsonl"));
    let replayed = Run::replay(4, events.lines().map(|line| serde_json::from_str::<Event>(line).unwrap()));
    assert_eq!(replayed.phase, RunPhase::Done);
    let status: serde_json::Value =
        serde_json::from_str(&read(&run_directory(&tmp.0, "current").join("status.json"))).unwrap();
    assert_eq!(status["ok"], true);
}

/// Page `a` is written with a type error the first time and fixed when its errors come
/// back. Page `b` holds its build open until `a`'s repair has started, so `a` can only be
/// repaired in time if its own files are checked as soon as it merges.
struct EarlyChecked {
    inner: Fake,
    order: Arc<Mutex<Vec<String>>>,
    repaired: Arc<Notify>,
}

#[async_trait]
impl Harness for EarlyChecked {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        let page = task.brief.split("Build page `").nth(1).and_then(|r| r.split('`').next()).map(str::to_string);
        let Some(page) = page else { return self.inner.run(task, gate, events).await };
        let body = match page.as_str() {
            "a" if task.brief.contains("TS2304") => {
                self.order.lock().unwrap().push("a repaired".into());
                self.repaired.notify_one();
                "export const a: string = \"a\";\n"
            }
            "a" => {
                self.order.lock().unwrap().push("a built".into());
                "export const a: string = oops;\n"
            }
            _ => {
                let waited = tokio::time::timeout(Duration::from_secs(8), self.repaired.notified()).await;
                self.order.lock().unwrap().push(if waited.is_ok() { "b built".into() } else { "b gave up waiting".into() });
                "export const b: string = \"b\";\n"
            }
        };
        let file = task.cwd.join(format!("app/{page}/page.ts"));
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, body)?;
        let usage = Usage { input: 100, output: 20, cache_read: 0, cache_write: 0 };
        Ok(RunSummary { ok: true, usage, cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_merged_page_is_checked_and_sent_back_while_other_pages_build() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = seeded("early-check");
    std::fs::write(tmp.0.join("tsconfig.json"), "{}\n").unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "typescript"]);
    // A stand-in for `tsc`: every `oops` under app/ is an unknown name.
    let bin = tmp.0.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tsc = bin.join("tsc");
    std::fs::write(
        &tsc,
        "#!/bin/sh\ngrep -rn oops app 2>/dev/null | while IFS=: read -r file line rest; do echo \"$file($line,1): error TS2304: Cannot find name 'oops'.\"; done\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&tsc, std::fs::Permissions::from_mode(0o755)).unwrap();

    let world = World::new(Mode::Write);
    let order = Arc::new(Mutex::new(Vec::new()));
    let harness: Arc<dyn Harness> = Arc::new(EarlyChecked { inner: Fake(world.clone()), order: order.clone(), repaired: Arc::new(Notify::new()) });
    let harnesses = Harnesses { worker: harness.clone(), mid: harness.clone(), master: harness.clone(), reviewer: harness.clone(), verifier: harness };
    let config = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    let outcome = tokio::time::timeout(Duration::from_secs(30), drive(config, harnesses)).await.expect("the run finished").unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(*order.lock().unwrap(), vec!["a built", "a repaired", "b built"], "a was repaired while b was still building");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
}

/// Builds page `a` without the `total` its locked contract test imports, then with it once
/// the test's failure comes back. Every brief is kept.
struct ContractTested {
    inner: Fake,
    briefs: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for ContractTested {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        self.briefs.lock().unwrap().push(task.brief.clone());
        if !task.brief.contains("Build page `a`") {
            return self.inner.run(task, gate, events).await;
        }
        let body = if task.brief.contains("TS2305") { "export const total = (n: number[]) => n.length;\n" } else { "export const count = 0;\n" };
        let file = task.cwd.join("app/a/page.ts");
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, body)?;
        let usage = Usage { input: 100, output: 20, cache_read: 0, cache_write: 0 };
        Ok(RunSummary { ok: true, usage, cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_failing_contract_test_goes_to_the_unit_it_imports_not_to_the_master() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = seeded("contract-test");
    std::fs::write(tmp.0.join("tsconfig.json"), "{}\n").unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "typescript"]);
    // A stand-in for `tsc`: the contract test cannot import `total` until page a exports it.
    let bin = tmp.0.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tsc = bin.join("tsc");
    std::fs::write(
        &tsc,
        "#!/bin/sh\ngrep -q 'export const total' app/a/page.ts 2>/dev/null || echo \"tests/contract/a.test.ts(1,10): error TS2305: Module '../../app/a/page' has no exported member 'total'.\"\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&tsc, std::fs::Permissions::from_mode(0o755)).unwrap();

    let test_source = "import { total } from \"../../app/a/page\";\nexport const checks = total([1, 2]) === 2;\n";
    let mut plan = plan(&[("a", &[])]);
    plan.contracts.push(ContractFile { path: "tests/contract/a.test.ts".into(), content: test_source.into(), phase: 0 });
    let world = World::new(Mode::Write);
    let briefs = Arc::new(Mutex::new(Vec::new()));
    let harness: Arc<dyn Harness> = Arc::new(ContractTested { inner: Fake(world.clone()), briefs: briefs.clone() });
    let harnesses = Harnesses { worker: harness.clone(), mid: harness.clone(), master: harness.clone(), reviewer: harness.clone(), verifier: harness };
    let outcome = tokio::time::timeout(Duration::from_secs(30), drive(config(&tmp.0, plan, true, 1), harnesses)).await.expect("the run finished").unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let briefs = briefs.lock().unwrap().clone();
    let builds: Vec<&String> = briefs.iter().filter(|b| b.contains("Build page `a`")).collect();
    assert_eq!(builds.len(), 2, "page a was built, then repaired");
    assert!(builds[0].contains("`tests/contract/a.test.ts` are the acceptance check"), "the test is named as the oracle up front");
    assert!(builds[1].contains("TS2305") && builds[1].contains("Never edit the test"), "{}", builds[1]);
    assert!(!briefs.iter().any(|b| b.contains("Shared files this run wrote fail")), "the master was not asked to rewrite the test");
    assert_eq!(read(&tmp.0.join("tests/contract/a.test.ts")), test_source);
}

/// A builder that relocates `.git` into scratch and commits there on its first turn, then
/// passes checks on repair without crashing `sync_worktree` or `git worktree add`.
struct RelocatedThenRepair {
    inner: Fake,
    proj: PathBuf,
    attempts: AtomicUsize,
}

#[async_trait]
impl Harness for RelocatedThenRepair {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
        if !task.brief.contains("Build page `a`") {
            return (self.inner.run(task, gate, events).await, None);
        }
        let n = self.attempts.fetch_add(1, Ordering::SeqCst);
        let file = task.cwd.join("app/a/page.ts");
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if n == 0 {
            let _ = std::fs::write(&file, "export const count = 0;\n");
            // Relocate `.git` to a private scratch copy and commit there (trust-trial failure mode).
            let dot_git = std::fs::read_to_string(task.cwd.join(".git")).unwrap();
            let own = PathBuf::from(dot_git.lines().next().unwrap().strip_prefix("gitdir:").unwrap().trim());
            let scratch = self.proj.join(".scratch-git");
            let _ = std::fs::remove_dir_all(&scratch);
            std::fs::create_dir_all(&scratch).unwrap();
            assert!(std::process::Command::new("cp").arg("-a").arg(self.proj.join(".git")).arg(scratch.join("git-common")).status().unwrap().success());
            assert!(std::process::Command::new("cp").arg("-a").arg(&own).arg(scratch.join("git-wt")).status().unwrap().success());
            std::fs::write(scratch.join("git-wt/commondir"), "../git-common\n").unwrap();
            std::fs::write(task.cwd.join(".git"), format!("gitdir: {}\n", scratch.join("git-wt").display())).unwrap();
            git(&task.cwd, &["add", "app/a/page.ts"]);
            git(&task.cwd, &["commit", "-q", "-m", "relocated worker commit"]);
        } else {
            let _ = std::fs::write(&file, "export const total = (n: number[]) => n.length;\n");
        }
        let res = Ok(RunSummary {
            ok: true,
            usage: Usage { input: 100, output: 20, cache_read: 0, cache_write: 0 },
            cost_usd: Some(0.01),
            denied: 0,
            freed: None,
            requests: None,
        });
        struct KeptRepair(PathBuf);
        #[async_trait]
        impl tm_harness::Session for KeptRepair {
            async fn follow_up(&mut self, _text: String, _events: mpsc::Sender<HarnessEvent>, _timeout: Duration) -> anyhow::Result<RunSummary> {
                std::fs::create_dir_all(self.0.join("app/a"))?;
                std::fs::write(self.0.join("app/a/page.ts"), "export const total = (n: number[]) => n.length;\n")?;
                Ok(RunSummary { ok: true, usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 }, cost_usd: Some(0.002), denied: 0, freed: None, requests: None })
            }
            async fn close(self: Box<Self>) -> tm_harness::Freed {
                tm_harness::Freed::default()
            }
        }
        (res, Some(Box::new(KeptRepair(task.cwd))))
    }

    async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        self.run_kept(task, gate, events).await.0
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_relocated_git_worker_recovers_and_repairs_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = seeded("reloc-repair");
    std::fs::write(tmp.0.join("tsconfig.json"), "{}\n").unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n.scratch-git/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "typescript"]);
    let bin = tmp.0.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tsc = bin.join("tsc");
    std::fs::write(
        &tsc,
        "#!/bin/sh\ngrep -q 'export const total' app/a/page.ts 2>/dev/null || echo \"tests/contract/a.test.ts(1,10): error TS2305: Module '../../app/a/page' has no exported member 'total'.\"\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&tsc, std::fs::Permissions::from_mode(0o755)).unwrap();

    let test_source = "import { total } from \"../../app/a/page\";\nexport const checks = total([1, 2]) === 2;\n";
    let mut plan = plan(&[("a", &[])]);
    plan.contracts.push(ContractFile { path: "tests/contract/a.test.ts".into(), content: test_source.into(), phase: 0 });
    let world = World::new(Mode::Write);
    let harness: Arc<dyn Harness> = Arc::new(RelocatedThenRepair {
        inner: Fake(world.clone()),
        proj: tmp.0.clone(),
        attempts: AtomicUsize::new(0),
    });
    let harnesses = Harnesses { worker: harness.clone(), mid: harness.clone(), master: harness.clone(), reviewer: harness.clone(), verifier: harness };
    let outcome = tokio::time::timeout(Duration::from_secs(30), drive(config(&tmp.0, plan, true, 1), harnesses))
        .await
        .expect("the run finished")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("export const total"));
    let agents = read(&run_directory(&tmp.0, "current").join("agents.jsonl"));
    assert!(agents.contains("\"kind\":\"git_relocated\""), "{agents}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_relocated_git_discarded_attempt_reports_evidence_and_recovery_hint() {
    struct RelocateOutsideOnce {
        inner: Fake,
        proj: PathBuf,
        attempts: AtomicUsize,
    }
    #[async_trait]
    impl Harness for RelocateOutsideOnce {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
            if !task.brief.contains("Build page `a`") {
                return self.inner.run(task, gate, events).await;
            }
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                // Write outside `app/a/**` and commit into a relocated `.git` so the attempt
                // is discarded as having no owned changes, testing Fix 5's evidence + recovery hint.
                let stray = task.cwd.join("other/stray.txt");
                std::fs::create_dir_all(stray.parent().unwrap())?;
                std::fs::write(&stray, "stray\n")?;
                let dot_git = std::fs::read_to_string(task.cwd.join(".git")).unwrap();
                let own = PathBuf::from(dot_git.lines().next().unwrap().strip_prefix("gitdir:").unwrap().trim());
                let scratch = self.proj.join(".scratch-discarded");
                let _ = std::fs::remove_dir_all(&scratch);
                std::fs::create_dir_all(&scratch).unwrap();
                assert!(std::process::Command::new("cp").arg("-a").arg(self.proj.join(".git")).arg(scratch.join("git-common")).status().unwrap().success());
                assert!(std::process::Command::new("cp").arg("-a").arg(&own).arg(scratch.join("git-wt")).status().unwrap().success());
                std::fs::write(scratch.join("git-wt/commondir"), "../git-common\n").unwrap();
                std::fs::write(task.cwd.join(".git"), format!("gitdir: {}\n", scratch.join("git-wt").display())).unwrap();
                git(&task.cwd, &["add", "other/stray.txt"]);
                git(&task.cwd, &["commit", "-q", "-m", "relocated stray commit"]);
            } else {
                let file = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(file, "export const a = 1;\n")?;
            }
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 50, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = seeded("reloc-recovery");
    std::fs::write(tmp.0.join(".gitignore"), ".scratch-discarded/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "ignore scratch"]);
    let harness: Arc<dyn Harness> = Arc::new(RelocateOutsideOnce {
        inner: Fake(World::new(Mode::Write)),
        proj: tmp.0.clone(),
        attempts: AtomicUsize::new(0),
    });
    let harnesses = Harnesses { worker: harness.clone(), mid: harness.clone(), master: harness.clone(), reviewer: harness.clone(), verifier: harness };
    let outcome = tokio::time::timeout(Duration::from_secs(30), drive(config(&tmp.0, plan(&[("a", &[])]), true, 1), harnesses))
        .await
        .expect("the run finished")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let run_dir = run_directory(&tmp.0, "current");
    let events = read(&run_dir.join("events.jsonl"));
    assert!(events.contains("0 files differ from base"), "{events}");
    assert!(events.contains("in git dir"), "{events}");
    assert!(events.contains("Worker relocated `.git` to"), "{events}");

    let agents = read(&run_dir.join("agents.jsonl"));
    assert!(agents.contains("\"kind\":\"recovery_hint\""), "{agents}");
    assert!(agents.contains("git --git-dir="), "{agents}");
    assert!(agents.contains("attempts/a.jsonl"), "{agents}");

    let attempts = read(&run_dir.join("attempts/a.jsonl"));
    assert!(attempts.contains("\"outcome\":\"discarded\""), "{attempts}");
    assert!(attempts.contains("other/stray.txt"), "{attempts}");
}

/// The project's test script fails the first time it runs and passes after that.
#[tokio::test]
async fn a_test_that_fails_once_and_then_passes_is_flaky_and_gets_no_repair() {
    let npm = std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join("npm").is_file()));
    if !npm {
        eprintln!("npm is missing; skipping");
        return;
    }
    let tmp = seeded("flaky");
    std::fs::write(tmp.0.join("package.json"), r#"{"name":"flaky","private":true,"scripts":{"test":"sh flaky.sh"}}"#).unwrap();
    std::fs::write(tmp.0.join("flaky.sh"), "if [ -f .ran-once ]; then exit 0; fi\ntouch .ran-once\necho 'timeout waiting for port 3000' >&2\nexit 1\n").unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n.ran-once\n").unwrap();
    std::fs::create_dir_all(tmp.0.join("node_modules")).unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "tests"]);
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    assert_eq!(calls.iter().filter(|c| c.contains("Build page `a`")).count(), 1, "the page was not repaired");
    assert!(!calls.iter().any(|c| c.contains("The project's own build or tests fail")), "the master was not asked to repair a flaky test");
}

#[tokio::test]
async fn a_stalled_agent_is_replaced_by_a_fresh_one() {
    let tmp = repo("stall");
    let world = World::new(Mode::Stall);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let builds = world.calls.lock().unwrap().iter().filter(|c| c.contains("Build page `a`")).count();
    assert_eq!(builds, 2);
    let agents = read(&run_directory(&tmp.0, "current").join("agents.jsonl"));
    assert!(agents.contains("\"kind\":\"stalled\""), "{agents}");
}

#[tokio::test]
async fn a_change_outside_the_owned_glob_is_not_merged() {
    let tmp = repo("outside");
    let world = World::new(Mode::Outside);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("contracts/types.ts")), "export type Id = string;\n");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("export const a"));
    assert!(!tmp.0.join("app/b/stolen.ts").exists());
    let calls = world.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.contains("were not merged") && c.contains("contracts/types.ts")));
}

#[tokio::test]
async fn a_conformed_flag_sends_the_page_back_to_work() {
    let tmp = repo("conform");
    let world = World::new(Mode::Conform);
    let outcome = run(config(&tmp.0, plan(&[("a", &["auth"]), ("b", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(world.a.load(Ordering::SeqCst), 2);
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
    assert!(world.calls.lock().unwrap().iter().any(|c| c.contains("objected to Dictionary")));
}

#[tokio::test]
async fn an_amendment_publishes_a_successor_and_rebuilds_the_other_citer() {
    let tmp = repo("amend");
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    let old = store.publish("auth", EntryKind::Hint, "roles", "export const ROLES = ['user'];\n", "next").unwrap();
    let world = World::new(Mode::Amend);
    let outcome = run(config(&tmp.0, plan(&[("a", &["auth"]), ("b", &["auth"])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let entry = store.get("auth").unwrap().unwrap();
    assert_eq!(entry.content, "export const ROLES = ['admin'];\n");
    assert_ne!(entry.hash, old);
    assert!(store.version("auth", &old).unwrap().is_some());
    assert_eq!(world.a.load(Ordering::SeqCst), 2);
    assert_eq!(world.b.load(Ordering::SeqCst), 2);
    assert!(read(&run_directory(&tmp.0, "current").join("changes.jsonl")).contains("entry_amended"));
}

#[tokio::test]
async fn a_cross_page_import_is_sent_back_to_its_owner() {
    let tmp = repo("cross");
    let world = World::new(Mode::CrossImport);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 2;\n");
    assert!(read(&tmp.0.join("app/b/page.ts")).contains("\"b\""));
    assert!(world.calls.lock().unwrap().iter().any(|c| c.contains("imports") && c.contains("Build page `a`")));
    let patch = std::process::Command::new("git")
        .arg("-C")
        .arg(&tmp.0)
        .args(["log", "-p", "--", "app/a/page.ts"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&patch.stdout).contains("../b/page"));
}

#[tokio::test]
async fn parallel_workers_overlap_and_a_limit_of_one_does_not() {
    let wide = repo("wide");
    let barrier = Arc::new(Barrier::new(2));
    let world = World::new(Mode::Parallel(Some(barrier)));
    let outcome = run(config(&wide.0, plan(&[("a", &[]), ("b", &[])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(world.max_inflight.load(Ordering::SeqCst) >= 2);

    let narrow = repo("narrow");
    let world = World::new(Mode::Parallel(None));
    let outcome = run(config(&narrow.0, plan(&[("a", &[]), ("b", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(world.max_inflight.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_page_split_in_units_runs_them_in_parallel_and_merges_once() {
    let tmp = repo("units");
    let world = World::new(Mode::Units(Arc::new(Barrier::new(2))));
    let mut split = plan(&[("a", &[])]);
    split.pages[0].units = vec![
        WorkUnit { id: "markup".into(), owned_glob: "app/a/index.html".into(), brief: "The markup.".into(), ..Default::default() },
        WorkUnit { id: "logic".into(), owned_glob: "app/a/main.js".into(), brief: "The script.".into(), done: "clicking add shows a todo".into(), ..Default::default() },
    ];
    let outcome = run(config(&tmp.0, split, true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    // Each unit's brief is self-contained: its own task and done line, the contracts in
    // full, the other unit only by the files it owns.
    let calls = world.calls.lock().unwrap().clone();
    let logic = calls.iter().find(|c| c.contains("You are unit `logic`")).unwrap();
    assert!(logic.contains("You are done when: clicking add shows a todo."), "{logic}");
    assert!(logic.contains("export type Id = string;"), "{logic}");
    assert!(logic.contains("`markup` (`app/a/index.html`)") && !logic.contains("The markup."), "{logic}");
    assert!(logic.contains("None of your files exist yet") && logic.contains("do not list, search or read other files"), "{logic}");
    assert!(!logic.contains("Search the Commons"), "{logic}");
    assert!(logic.contains("end your reply with the line `RELEASE page:a/logic`"), "{logic}");
    assert!(world.max_inflight.load(Ordering::SeqCst) >= 2);
    assert!(read(&tmp.0.join("app/a/index.html")).contains("<h1>"));
    assert!(read(&tmp.0.join("app/a/main.js")).contains("console.log"));
    assert_eq!(log(&tmp.0).matches("taskmaster: built page a").count(), 1);
    // Each unit is a separate agent in the transcript, tagged with its unit and glob.
    let said = read(&run_directory(&tmp.0, "current").join("agents.jsonl"));
    let starts: Vec<serde_json::Value> = said
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|e| e["kind"] == "start" && e["agent"]["page"] == "a")
        .collect();
    let mut ids: Vec<&str> = starts.iter().filter_map(|e| e["agent"]["id"].as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["page:a/logic", "page:a/markup"], "{said}");
    let markup = starts.iter().find(|e| e["agent"]["unit"] == "markup").unwrap();
    assert_eq!(markup["agent"]["owned_glob"], "app/a/index.html");
    // Each unit reported done, asked to be released, and was freed with nothing left running.
    let released: Vec<serde_json::Value> = said
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|e| e["kind"] == "released" && e["agent"]["page"] == "a")
        .collect();
    assert_eq!(released.len(), 2, "{said}");
    assert!(released.iter().all(|e| e["asked"] == true && e["lingering"] == 0), "{said}");
}

#[tokio::test]
async fn cancel_fails_the_run_before_the_next_page() {
    let tmp = repo("cancel");
    let (tx, rx) = watch::channel(false);
    let world = World::new(Mode::Cancel(tx));
    let mut config = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1);
    config.cancel = rx;
    let outcome = run(config, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert!(tmp.0.join("app/a/page.ts").is_file());
    assert!(!tmp.0.join("app/b/page.ts").exists());
    assert!(read(&run_directory(&tmp.0, "current").join("events.jsonl")).contains("cancelled"));
}

#[tokio::test]
async fn approval_waits_until_yes() {
    let tmp = repo("approve");
    let world = World::new(Mode::Write);
    let planned = plan(&[("a", &[]), ("b", &[])]);
    let outcome = run(config(&tmp.0, planned.clone(), false, 2), &world).await.unwrap();
    let Outcome::NeedsApproval { summary } = &outcome else { panic!("{outcome:?}") };
    assert!(summary.contains("plan: 2 agents"), "{summary}");
    assert!(summary.contains("page:a owns `app/a/**`") && summary.contains("| done when "), "{summary}");
    assert!(!tmp.0.join("app/a/page.ts").exists());
    let outcome = run(config(&tmp.0, planned, true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
}

#[tokio::test]
async fn a_failed_worker_is_resumed_from_the_log() {
    let tmp = repo("resume");
    let world = World::new(Mode::Boom);
    let planned = plan(&[("a", &[]), ("b", &[])]);
    let err = run(config(&tmp.0, planned.clone(), true, 1), &world).await.unwrap_err();
    assert!(err.to_string().contains("boom"), "{err}");
    assert!(tmp.0.join("app/a/page.ts").is_file());
    assert!(!tmp.0.join("app/b/page.ts").exists());

    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, planned, true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/b/page.ts").is_file());
    assert!(!world.calls.lock().unwrap().iter().any(|c| c.contains("Build page `a`")));
}

#[tokio::test]
async fn building_pages_are_respawned_when_the_inflight_file_is_gone() {
    let tmp = repo("lost");
    let planned = plan(&[("a", &[]), ("b", &[])]);
    let dir = run_directory(&tmp.0, "current");
    std::fs::create_dir_all(&dir).unwrap();
    let events = [Event::PlanReady(planned), Event::PlanApproved];
    let body = events.iter().map(|e| serde_json::to_string(e).unwrap()).collect::<Vec<_>>().join("\n");
    std::fs::write(dir.join("events.jsonl"), format!("{body}\n")).unwrap();

    let world = World::new(Mode::Write);
    let mut config = Config::new(&tmp.0);
    config.yes = true;
    config.parallel = 4;
    let outcome = run(config, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
    assert!(read(&tmp.0.join("contracts/types.ts")).contains("Id"));
}

#[tokio::test]
async fn mistakes_stay_with_the_model_that_made_them() {
    let tmp = repo("mistakes");
    let mut book = Book::default();
    book.models.insert(
        "claude".into(),
        vec![Mistake {
            signature: "claude only".into(),
            sample: "claude-only mistake that must stay private".into(),
            count: PROMOTE_AT,
            fix: None,
        }],
    );
    Records::files(&tmp.0).save_book(&book).unwrap();
    let world = World::new(Mode::Learn);
    // A different master model, so there is a ladder: a page that keeps failing climbs it.
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1);
    cfg.models.master = Some("stronger".into());
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let page_b = calls.iter().find(|call| call.contains("Build page `b`")).expect("page b ran");
    assert!(page_b.contains("changed none of your files"), "{page_b}");
    assert!(page_b.contains("Read the route param before rendering the header."));
    assert!(!calls.iter().any(|call| call.contains("claude-only mistake")));
    let saved = Records::files(&tmp.0).book().unwrap();
    assert!(saved.models["fake"].iter().any(|mistake| mistake.promoted()));
    assert_eq!(saved.models["claude"][0].count, PROMOTE_AT);
}

#[tokio::test]
async fn unchanged_citations_skip_the_rebuild_until_the_entry_changes() {
    let tmp = repo("fresh");
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    store.publish("greet", EntryKind::Hint, "greeting", "export const G = 1;\n", "next").unwrap();
    let world = World::new(Mode::Write);
    let mut cfg = config(&tmp.0, plan(&[("a", &["greet"]), ("b", &["greet"])]), true, 2);
    cfg.run_id = "one".into();
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Finished { ok: true });
    let commons = LocalStore::open(tmp.0.join(".taskmaster/commons")).unwrap();
    let shared = commons.get("greet").unwrap().unwrap();
    assert_eq!(shared.tier, DictTier::Commons);
    assert!(shared.stats.unwrap().passes >= 1);
    assert!(read(&tmp.0.join(".taskmaster/citations.json")).contains("greet"));

    let again = World::new(Mode::Write);
    let mut cfg = config(&tmp.0, plan(&[("a", &["greet"]), ("b", &["greet"])]), true, 2);
    cfg.run_id = "two".into();
    assert_eq!(run(cfg, &again).await.unwrap(), Outcome::Finished { ok: true });
    assert!(!again.calls.lock().unwrap().iter().any(|call| call.contains("Build page `")));

    store.publish("greet", EntryKind::Hint, "greeting", "export const G = 2;\n", "next").unwrap();
    let third = World::new(Mode::Rebuild);
    let mut cfg = config(&tmp.0, plan(&[("a", &["greet"]), ("b", &["greet"])]), true, 2);
    cfg.run_id = "three".into();
    assert_eq!(run(cfg, &third).await.unwrap(), Outcome::Finished { ok: true });
    let calls = third.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|call| call.contains("Build page `a`")));
    assert!(calls.iter().any(|call| call.contains("Build page `b`")));
    assert!(calls.iter().any(|call| call.contains("export const G = 2;")));
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("rebuilt"));
}

#[tokio::test]
async fn eval_runs_the_plan_against_one_model() {
    let tmp = repo("eval");
    let world = World::new(Mode::Write);
    let baseline_world = World::new(Mode::Nothing);
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.run_id = "score".into();
    let baseline: Arc<dyn Harness> = Arc::new(Fake(baseline_world));
    let (outcome, report) = match tokio::time::timeout(
        Duration::from_secs(20),
        evaluate(cfg, world.harnesses(), baseline, "baseline"),
    )
    .await
    {
        Ok(result) => result.unwrap(),
        Err(_) => panic!("eval timed out"),
    };
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(report.taskmaster.ok);
    assert_eq!(report.taskmaster.passed, 1);
    let baseline = report.baseline.expect("baseline ran");
    assert!(!baseline.ok);
    assert!(baseline.check_failures >= 3);
    assert!(baseline.failed >= 1);
    // Each side is charged for its own calls, so the two can be compared on cost.
    assert_eq!(report.taskmaster.tokens, report.taskmaster.agent_calls * 120);
    assert!(baseline.agent_calls >= 3 && baseline.tokens == baseline.agent_calls * 120);
    assert!(tmp.0.join(".taskmaster/evals/score.json").is_file());
    // The baseline was measured, not kept.
    assert_eq!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).trim(), "");
    assert!(!read(&tmp.0.join("app/a/page.ts")).is_empty());
}

fn planner_calls(world: &World) -> Vec<String> {
    world
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|call| call.contains("Plan this product and lock its contracts.") || call.contains("Plan this small product quickly.") || call.contains("Repair this plan."))
        .cloned()
        .collect()
}

#[test]
fn the_scripted_plan_is_json() {
    let text = plan_json(
        "greet",
        r#"{"key":"greet","kind":"hint","summary":"greeting","content":"export const greet = \"hi\";\n","stack":"next@15"}"#,
    );
    let (plan, dictionary) = crate::reply::parse_plan(&text).unwrap();
    assert_eq!(plan.contracts[0].content, "export type Id = string;\n");
    assert_eq!(dictionary[0].content, "export const greet = \"hi\";\n");
    assert_eq!(plan.pages[0].cites, vec!["greet".to_string()]);
}

#[tokio::test]
async fn a_prompt_locks_the_plan_and_publishes_the_dictionary() {
    let tmp = repo("prompt");
    git(&tmp.0, &["commit", "--allow-empty", "-q", "-m", "init"]);
    let world = World::new(Mode::Plan);
    let outcome = run(prompt_config(&tmp.0, "Build page a with a greeting.", true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(planner_calls(&world)[0].contains("Dictionary is empty"));
    // The small pass's first build runs at low effort too.
    let builds: Vec<String> = world.calls.lock().unwrap().iter().filter(|c| c.contains("Build page `a`")).cloned().collect();
    assert!(!builds.is_empty() && builds[0].contains("[effort=low][dictionary=true]"), "{builds:?}");
    assert_eq!(world.plans.load(Ordering::SeqCst), 1);
    assert_eq!(read(&tmp.0.join("contracts/types.ts")), "export type Id = string;\n");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    assert_eq!(store.get("greet").unwrap().unwrap().content, "export const greet = \"hi\";\n");
    assert!(read(&run_directory(&tmp.0, "current").join("plan.json")).contains("\"a\""));
    let calls = world.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|call| call.contains("Build page `a`") && call.contains("export const greet = \"hi\"")));
}

#[tokio::test]
async fn a_planner_that_keeps_looking_is_stopped_and_writes_the_plan_from_its_notes() {
    let tmp = repo("overthink");
    git(&tmp.0, &["commit", "--allow-empty", "-q", "-m", "init"]);
    let world = World::new(Mode::Overthink);
    let outcome = run(prompt_config(&tmp.0, "Build page a with a greeting.", true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = planner_calls(&world);
    assert_eq!(calls.len(), 2, "{calls:#?}");
    assert!(calls[1].contains("You were stopped because it had made"), "{}", calls[1]);
    assert!(calls[1].contains("Your notes so far:\nOne page, a greeting card, cites greet."), "{}", calls[1]);
    assert!(calls[1].contains("[effort=low][dictionary=false]"), "{}", calls[1]);
}

#[tokio::test]
async fn an_empty_project_is_planned_without_tools_and_told_to_decide() {
    let tmp = repo("fresh");
    git(&tmp.0, &["commit", "--allow-empty", "-q", "-m", "init"]);
    let world = World::new(Mode::Plan);
    // Long enough for the full planning pass rather than the small one.
    let prompt = format!("Build page a with a greeting. {}", "It is a card with a title, a short line of text, and a button. ".repeat(5));
    let mut cfg = prompt_config(&tmp.0, &prompt, true);
    cfg.offline = true;
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let first = &planner_calls(&world)[0];
    assert!(first.contains("Plan this product and lock its contracts."), "{first}");
    assert!(first.contains("you need no tools") && first.contains("Decide quickly"), "{first}");
    assert!(first.contains("[effort=medium][dictionary=false]"), "{first}");
}

#[tokio::test]
async fn a_rejected_plan_is_asked_once_more() {
    let tmp = repo("plan-fix");
    let world = World::new(Mode::PlanFix);
    let outcome = run(prompt_config(&tmp.0, "Build page a.", true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = planner_calls(&world);
    assert_eq!(calls.len(), 2);
    assert!(calls[1].contains("no dictionary entry"), "{}", calls[1]);
    // The second call repairs the first plan: it carries that plan and needs no tools.
    assert!(calls[1].contains("Repair this plan.") && calls[1].contains("\"units\""), "{}", calls[1]);
    assert!(calls[1].contains("[effort=low][dictionary=false]"), "{}", calls[1]);
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    assert!(store.get("greet").unwrap().is_some());
}

#[tokio::test]
async fn an_existing_dictionary_entry_is_cited_without_a_rewrite() {
    let tmp = repo("plan-clash");
    let commons = LocalStore::open(tmp.0.join(".taskmaster/commons")).unwrap();
    commons
        .publish("theme", EntryKind::Hint, "dark theme", "export const theme = \"dark\";\n", "next")
        .unwrap();
    let mut entry = commons.get("theme").unwrap().unwrap();
    entry.tier = DictTier::Commons;
    entry.stats = Some(EntryStats { reuses: 0, pass_rate: 1.0, passes: 0, fails: 0 });
    commons.put(&entry).unwrap();
    let world = World::new(Mode::PlanClash);
    let outcome = run(prompt_config(&tmp.0, "Build page a using the theme entry.", true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = planner_calls(&world);
    assert_eq!(calls.len(), 2);
    assert!(calls[0].contains("export const theme = \"dark\""), "{}", calls[0]);
    // A stored entry no longer forces the slow pass: it is listed, and the master gets no tools.
    assert!(calls[0].contains("Plan this small product quickly."), "{}", calls[0]);
    assert!(calls[0].contains("[effort=low][dictionary=false]"), "{}", calls[0]);
    assert!(calls[1].contains("different content"), "{}", calls[1]);
    assert_eq!(commons.get("theme").unwrap().unwrap().content, "export const theme = \"dark\";\n");
    let local = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    assert!(local.get("theme").unwrap().is_none());
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
}

#[tokio::test]
async fn a_prompt_waits_for_approval_then_builds_the_recorded_plan() {
    let tmp = repo("prompt-approve");
    let world = World::new(Mode::Plan);
    let outcome = run(prompt_config(&tmp.0, "Build page a.", false), &world).await.unwrap();
    let Outcome::NeedsApproval { summary } = outcome else { panic!("expected approval, got {outcome:?}") };
    assert!(summary.contains("/a"));
    assert!(!tmp.0.join("app/a/page.ts").exists());
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    assert!(store.get("greet").unwrap().is_some());

    let again = World::new(Mode::Write);
    let outcome = run(prompt_config(&tmp.0, "Build page a.", true), &again).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(again.plans.load(Ordering::SeqCst), 0);
    assert!(tmp.0.join("app/a/page.ts").is_file());
}

#[tokio::test]
async fn a_prompt_that_never_plans_fails() {
    let tmp = repo("plan-bad");
    let world = World::new(Mode::PlanBad);
    let err = run(prompt_config(&tmp.0, "Build page a.", true), &world).await.unwrap_err();
    assert!(err.to_string().contains("no units"), "{err}");
    // The first plan, then two repairs of it, then the run gives up.
    assert_eq!(world.plans.load(Ordering::SeqCst), 3);
    assert!(!tmp.0.join("contracts/types.ts").exists());
}

#[tokio::test]
async fn eval_of_a_prompt_plans_once() {
    let tmp = repo("prompt-eval");
    let world = World::new(Mode::Plan);
    let baseline_world = World::new(Mode::Nothing);
    let mut cfg = prompt_config(&tmp.0, "Build page a with a greeting.", true);
    cfg.run_id = "score".into();
    let baseline: Arc<dyn Harness> = Arc::new(Fake(baseline_world.clone()));
    let (outcome, report) = match tokio::time::timeout(
        Duration::from_secs(20),
        evaluate(cfg, world.harnesses(), baseline, "baseline"),
    )
    .await
    {
        Ok(result) => result.unwrap(),
        Err(_) => panic!("eval timed out\n{}", world.calls.lock().unwrap().join("\n---\n")),
    };
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(world.plans.load(Ordering::SeqCst), 1);
    assert_eq!(baseline_world.plans.load(Ordering::SeqCst), 0);
    assert_eq!(report.taskmaster.passed, 1);
    let baseline = report.baseline.expect("baseline ran");
    assert!(!baseline.ok);
    assert!(baseline.check_failures >= 3);
}

#[tokio::test]
async fn every_agent_call_is_charged_to_the_run() {
    let tmp = repo("ledger");
    let world = World::new(Mode::ConfirmFinding);
    let outcome = run(config(&tmp.0, plan(&[("a", &["auth"])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let records = Records::files(&tmp.0);
    let entries = records.ledger("current").unwrap();
    assert_eq!(entries.len(), world.calls.lock().unwrap().len());
    let roles: Vec<&str> = entries.iter().map(|entry| entry.role.name()).collect();
    assert!(roles.contains(&"worker"), "worker missing from {roles:?}");
    assert!(!roles.contains(&"reviewer"), "a run does not review itself: {roles:?}");
    assert!(entries.iter().any(|entry| entry.role.name() == "worker" && entry.page.as_deref() == Some("a")));
    let status = records.status("current").unwrap().unwrap();
    assert_eq!(status["spent"]["calls"], entries.len());
    assert_eq!(status["spent"]["tokens"], entries.len() * 120);
    assert_eq!(status["spent"]["unpriced_calls"], 0);
    // One web page and no review, sized from the plan because nothing ran here before,
    // with the cache reads counted apart.
    assert_eq!(status["estimate"]["tokens"], 30_000);
    // (plus the contract every builder carries in its prompt)
    assert!((80_000..80_100).contains(&status["estimate"]["cache_read"].as_u64().unwrap()), "{status}");
}

#[tokio::test]
async fn a_run_keeps_its_records_wherever_the_store_puts_them() {
    let tmp = repo("memory");
    let world = World::new(Mode::Write);
    let store = Arc::new(crate::store::tests::Memory::default());
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.store = Some(store.clone());
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/a/page.ts").is_file());
    assert!(!tmp.0.join(".taskmaster/runs").exists());
    assert!(!tmp.0.join(".taskmaster/citations.json").exists());
    let keys: Vec<String> = store.0.lock().unwrap().keys().cloned().collect();
    for key in ["runs/current/events.jsonl", "runs/current/ledger.jsonl", "runs/current/status.json", "citations.json"] {
        assert!(keys.iter().any(|have| have == key), "{key} missing from {keys:?}");
    }
}

#[tokio::test]
async fn a_run_can_keep_its_records_in_a_database() {
    let tmp = repo("sqlite");
    let world = World::new(Mode::Write);
    let db = tmp.0.join(".taskmaster/taskmaster.db");
    let store: Arc<dyn crate::Store> = Arc::new(crate::SqliteStore::open(&db).unwrap());
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    cfg.store = Some(store.clone());
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Finished { ok: true });
    assert!(db.is_file() && !tmp.0.join(".taskmaster/runs").exists());
    let records = Records::new(store);
    assert_eq!(records.run_ids().unwrap(), vec!["current".to_string()]);
    let spent = records.ledger("current").unwrap();
    assert!(spent.len() >= 2);
    // Another process opens the same file and sees the same run.
    let again = Records::new(Arc::new(crate::SqliteStore::open(&db).unwrap()));
    assert_eq!(again.ledger("current").unwrap(), spent);
    assert_eq!(again.events("current").unwrap(), records.events("current").unwrap());
    assert!(again.status("current").unwrap().is_some());
}

#[derive(Default)]
struct Shared {
    pulls: AtomicUsize,
    pushed: Mutex<Vec<String>>,
}

impl tm_dictionary::CommonsRemote for Shared {
    fn pull(&self, commons: &LocalStore) -> anyhow::Result<usize> {
        self.pulls.fetch_add(1, Ordering::SeqCst);
        commons.publish("theme", EntryKind::Pattern, "color tokens", "export const INK = '#fff';\n", "next")?;
        Ok(1)
    }

    fn push(&self, entry: &tm_core::DictionaryEntry) -> anyhow::Result<()> {
        self.pushed.lock().unwrap().push(entry.key.clone());
        Ok(())
    }
}

#[tokio::test]
async fn a_shared_commons_is_pulled_before_planning_and_sent_what_is_promoted() {
    let tmp = repo("remote");
    let store = LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    store.publish("greet", EntryKind::Hint, "greeting", "export const G = 1;\n", "next").unwrap();
    let remote = Arc::new(Shared::default());
    let world = World::new(Mode::Write);
    let mut cfg = config(&tmp.0, plan(&[("a", &["greet"])]), true, 1);
    cfg.remote = Some(remote.clone());
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(remote.pulls.load(Ordering::SeqCst), 1);
    assert_eq!(*remote.pushed.lock().unwrap(), vec!["greet".to_string()]);
    // What arrived is offered to the worker like any other Commons entry.
    let commons = LocalStore::open(tmp.0.join(".taskmaster/commons")).unwrap();
    assert!(commons.get("theme").unwrap().is_some());
}

#[tokio::test]
async fn a_rejected_plan_goes_back_to_planning_and_can_be_planned_again() {
    let tmp = repo("reject");
    let world = World::new(Mode::Plan);
    let outcome = run(prompt_config(&tmp.0, "Build page a.", false), &world).await.unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }));

    let mut cfg = Config::new(&tmp.0);
    cfg.reject = true;
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Rejected);
    let events = Records::files(&tmp.0).events("current").unwrap();
    assert_eq!(Run::replay(1, events).phase, RunPhase::Planning);
    assert_eq!(world.plans.load(Ordering::SeqCst), 1);

    // A new request plans again and waits for approval as before.
    let outcome = run(prompt_config(&tmp.0, "Build page a, differently.", false), &world).await.unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }));
    assert_eq!(world.plans.load(Ordering::SeqCst), 2);
    assert!(!tmp.0.join("app/a/page.ts").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_type_error_goes_back_to_the_page_that_owns_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = repo("typecheck");
    std::fs::write(tmp.0.join("tsconfig.json"), "{}\n").unwrap();
    let bin = tmp.0.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Stands in for the project's own TypeScript: one error on the first run, none after.
    let script = "#!/bin/sh\nif [ ! -f node_modules/ran ]; then touch node_modules/ran; \
                  echo \"app/a/page.ts(1,1): error TS2304: Cannot find name 'nope'.\"; exit 2; fi\n";
    std::fs::write(bin.join("tsc"), script).unwrap();
    std::fs::set_permissions(bin.join("tsc"), std::fs::Permissions::from_mode(0o755)).unwrap();

    let world = World::new(Mode::ConfirmFinding);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let repair = calls.iter().find(|call| call.contains("Checks failed last time")).expect("page a was repaired");
    assert!(repair.contains("app/a/page.ts:1 tsc: TS2304"), "{repair}");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("a = 2"));
    let book = Records::files(&tmp.0).book().unwrap();
    assert!(book.models["fake"].iter().any(|mistake| mistake.sample.contains("TS2304")));
}

#[tokio::test]
async fn the_next_attempt_is_told_what_the_last_one_did_and_sees_its_discarded_change() {
    let tmp = repo("handoff");
    let world = World::new(Mode::Outside);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let repair = calls.iter().find(|call| call.contains("Checks failed last time")).expect("page a was repaired");
    assert!(repair.contains("What was tried on this page before"), "{repair}");
    assert!(repair.contains("fake (worker) — discarded."), "{repair}");
    assert!(repair.contains("Why it was not kept: these files are outside"), "{repair}");
    // The change was thrown away, so the next attempt gets it as a diff.
    assert!(repair.contains("```diff") && repair.contains("+hacked"), "{repair}");
    let attempts = Records::files(&tmp.0).attempts("current", "a").unwrap();
    assert_eq!(attempts.iter().map(|a| a.outcome.as_str()).collect::<Vec<_>>(), vec!["discarded", "merged"]);
    assert!(attempts[1].fixing.as_deref().unwrap().contains("outside"));
    assert!(attempts[1].diff.is_none(), "a merged change is in the tree, not in the record");
}

/// A project whose `npm run build` fails until `fixed_when` holds, printing `error`.
fn buildable(name: &str, error: &str, fixed_when: &str) -> Option<Tmp> {
    let npm = std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join("npm").is_file()));
    if !npm {
        eprintln!("npm is not installed; skipping");
        return None;
    }
    let tmp = repo(name);
    std::fs::write(tmp.0.join("package.json"), r#"{"name":"t","private":true,"scripts":{"build":"sh build.sh"}}"#).unwrap();
    std::fs::write(tmp.0.join("build.sh"), format!("if {fixed_when}; then exit 0; fi\nprintf '%s\\n' \"{error}\"\nexit 1\n")).unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "start"]);
    std::fs::create_dir_all(tmp.0.join("node_modules")).unwrap();
    Some(tmp)
}

#[tokio::test]
async fn a_failing_build_goes_back_to_the_page_its_output_names() {
    let Some(tmp) = buildable("build-page", "./app/a/page.ts:1:1 Type error: the build broke here", "grep -q 'a = 2' app/a/page.ts") else {
        return;
    };
    let world = World::new(Mode::ConfirmFinding);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let repair = calls
        .iter()
        .find(|call| call.contains("`build` failed:"))
        .expect("the build failure went back to a page");
    assert!(repair.contains("Build page `a`") && repair.contains("the build broke here"), "{repair}");
    assert!(!calls.iter().any(|call| call.contains("Build page `b`") && call.contains("`build` failed")));
}

#[tokio::test]
async fn a_failure_no_unit_owns_goes_to_the_master_and_is_never_merged() {
    let Some(tmp) = buildable("build-elsewhere", "lib/legacy.ts:3:1 something old is broken", "false") else { return };
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    // It still fails after the master's repairs: the run fails, and the exit code says so.
    assert_eq!(outcome, Outcome::Finished { ok: false });
    let calls = world.calls.lock().unwrap().clone();
    let repairs: Vec<&String> = calls.iter().filter(|call| call.contains("the output names no file any unit owns")).collect();
    assert_eq!(repairs.len(), 2, "the master gets every repair the run has");
    assert!(repairs[0].contains("something old is broken"), "{}", repairs[0]);
    // Nothing was merged: the project is as it was, and the work stays on the run's branch.
    assert!(!tmp.0.join("app/a/page.ts").exists());
    assert!(!tmp.0.join("fixed.txt").exists());
    assert!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).contains("taskmaster/current"));
    let status = Records::files(&tmp.0).status("current").unwrap().unwrap();
    assert_eq!(status["ok"], false);
    assert_ne!(status["merged"], true);
}

#[tokio::test]
async fn the_master_repairs_a_failure_no_unit_owns_and_the_run_passes() {
    let Some(tmp) = buildable("build-unowned-fixed", "the build needs fixed.txt", "test -f fixed.txt") else { return };
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("fixed.txt")), "ok\n", "the master's fix was merged with the run");
    assert!(log(&tmp.0).contains("taskmaster: repair a failure no unit owns"));
}

#[tokio::test]
async fn every_worker_brief_opens_with_the_same_shared_prefix() {
    let tmp = repo("prefix");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"]), ("b", &["greet"])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let brief = |id: &str| calls.iter().find(|c| c.contains(&format!("Build page `{id}`"))).cloned().unwrap();
    let (a, b) = (brief("a"), brief("b"));
    let cut = |text: &str| text.split("--- Your task ---").next().unwrap().to_string();
    assert_eq!(cut(&a), cut(&b), "the shared part is identical, so the provider's cache can serve it");
    assert!(cut(&a).contains("export type Id = string;"), "the contracts are in it, in full");
    assert!(!cut(&a).contains("Build page"), "nothing unit-specific is in it");
    assert!(a.contains("Work down this list:"));
}

#[tokio::test]
async fn a_run_reports_its_stages_tokens_and_cost_from_its_own_records() {
    let tmp = repo("report");
    let world = World::new(Mode::Plan);
    let outcome = run(prompt_config(&tmp.0, "Build page a with a greeting.", true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let report = crate::report::build(&Records::files(&tmp.0), "current").unwrap();
    let names: Vec<&str> = report.stages.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.first(), Some(&"planning"));
    assert!(names.contains(&"build page:a"), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("verify")));
    assert_eq!(report.stages[0].calls, 1);
    assert_eq!(report.outcome, "finished");
    assert_eq!(report.fresh, 240, "a planner call and a builder call, 120 each");
    assert_eq!(report.cost, "$0.02 (2 priced by the provider)");
    assert!(report.tool_calls >= 1 && report.run_code_calls == 0);
    let text = crate::report::render(&report);
    assert!(text.contains("| Stage | Time |") && text.contains("Planning share:") && text.contains("cache-hit ratio"), "{text}");
}

#[tokio::test]
async fn streamed_fragments_are_one_transcript_line_per_message() {
    let tmp = repo("merge");
    let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0))));
    let agent = serde_json::json!({ "id": "unit:calc" });
    let (tx, rx) = mpsc::channel(256);
    let heard = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
    let collect = crate::engine::collect_events(Some((live.clone(), "r".into(), agent)), None, rx, heard);
    for i in 0..50 {
        tx.send(HarnessEvent::Thought { text: format!("t{i} ") }).await.unwrap();
    }
    tx.send(HarnessEvent::ToolCall { id: "1".into(), name: "read".into(), input: serde_json::json!({ "path": "a.py" }) }).await.unwrap();
    for i in 0..50 {
        tx.send(HarnessEvent::Text { text: format!("w{i} ") }).await.unwrap();
    }
    drop(tx);
    let (text, _) = collect.await.unwrap();
    assert!(text.starts_with("w0 w1 ") && text.ends_with("w49 "), "the answer keeps every fragment");
    let (_, lines) = live.read("r", 0);
    let kinds: Vec<&str> = lines.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["thought", "tool_call", "text"], "one line per message, not 101");
    assert!(lines[0]["text"].as_str().unwrap().ends_with("t49 "));
}

#[test]
fn the_cost_line_says_where_each_price_came_from_and_never_fakes_zero() {
    use crate::engine::{cost_words, dollars};
    use tm_core::{LedgerEntry, Role};
    let call = |cost: Option<f64>, by: Option<&str>| LedgerEntry {
        at: String::new(),
        role: Role::Worker,
        page: Some("a".into()),
        harness: "grok-build".into(),
        model: None,
        model_requested: None,
        model_used: None,
        input: 1000,
        output: 100,
        cache_read: 0,
        cache_write: 0,
        cost_usd: cost,
        seconds: 1.0,
        ok: true,
        refused: vec![],
        agent: None,
        unit: None,
        priced_by: by.map(str::to_string),
        brief_hash: None,
        difficulty: None,
        language: None,
        requests: None,
        mcp_calls: None,
        mcp_reply_bytes: None,
    };
    assert!(cost_words(&[call(None, None)]).starts_with("unpriced"), "no price is not $0.00");
    assert!(cost_words(&[call(Some(0.0), Some("provider"))]).contains("charged nothing (a free model)"));
    let mixed = cost_words(&[call(Some(0.5), Some("provider")), call(Some(0.25), Some("prices")), call(None, None)]);
    assert_eq!(mixed, "$0.75 (1 priced by the provider, 1 from the price table, 1 unpriced)");
    assert!(dollars(&tm_core::Estimate { tokens: 1, ..Default::default() }).starts_with("unpriced"));
    assert_eq!(dollars(&tm_core::Estimate { tokens: 1, usd: 1.234, priced: true, ..Default::default() }), "$1.23");
    // Grok reports no price, so the built-in table prices it as the benchmark's grader does.
    let grok = crate::settings::built_in_prices()["grok-build"];
    assert!((grok.cost(1_000_000, 1_000_000, 1_000_000) - 8.5).abs() < 1e-9);
}

#[test]
fn a_silent_agent_gets_a_heartbeat_line_every_two_minutes() {
    use crate::engine::beat_due;
    let s = Duration::from_secs;
    assert!(!beat_due(s(60), None), "a minute of thinking is not news");
    assert!(beat_due(s(120), None), "two minutes of nothing is");
    assert!(!beat_due(s(150), Some((s(30), false))), "said 30s ago, about this same silence");
    assert!(beat_due(s(250), Some((s(130), false))), "and again two minutes later");
    assert!(beat_due(s(125), Some((s(200), true))), "a new silence after the agent spoke is reported anew");
}

#[test]
fn only_commons_entries_that_bear_on_the_request_reach_the_planner() {
    let entry = |key: &str, summary: &str, content: &str, tier: DictTier| tm_core::DictionaryEntry {
        key: key.into(),
        tier,
        kind: EntryKind::Hint,
        summary: summary.into(),
        content: content.into(),
        hash: String::new(),
        stack: String::new(),
        stats: None,
    };
    let todo = || vec![
        entry("todo-schema", "todo items in localStorage", "Todos persist in localStorage under the key todos.", DictTier::Commons),
        entry("todo-dom", "todo list markup", "ul#todo-list with one li per todo item", DictTier::Commons),
        entry("project-note", "this project's own note", "anything", DictTier::Local),
    ];
    let keys = |found: Vec<tm_core::DictionaryEntry>| found.into_iter().map(|e| e.key).collect::<Vec<_>>();
    // A document database has nothing to do with a todo app: only the project's own entry.
    let db = "Build tinydb, a small document database in Python with tables, queries and a JSON storage file.";
    assert_eq!(keys(crate::engine::relevant_entries(db, todo())), vec!["project-note"]);
    // A todo app gets them, and an entry named by its key always comes.
    let app = "A todo list page: add todo items, tick them done, and keep them in localStorage.";
    let found = keys(crate::engine::relevant_entries(app, todo()));
    assert!(found.contains(&"todo-schema".to_string()) && found.contains(&"todo-dom".to_string()), "{found:?}");
    assert!(keys(crate::engine::relevant_entries("Use the todo-dom entry.", todo())).contains(&"todo-dom".to_string()));
}

#[tokio::test]
async fn a_refused_shell_with_no_changes_is_not_retried_and_says_why() {
    let tmp = seeded("refused");
    let world = World::new(Mode::Refused);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    let builds = world.calls.lock().unwrap().iter().filter(|c| c.contains("Build page `a`")).count();
    assert_eq!(builds, 1, "the same refusal would meet every retry, so there is none");
    let attempts = Records::files(&tmp.0).attempts("current", "a").unwrap();
    let failure = attempts.last().and_then(|a| a.failure.clone()).unwrap_or_default();
    assert!(failure.contains("Bash poetry lock") && failure.contains("sandbox.shell"), "{failure}");
    // The ledger keeps what was refused beside whether the turn finished.
    let ledger = read(&run_directory(&tmp.0, "current").join("ledger.jsonl"));
    let row: serde_json::Value = ledger.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).find(|r| r["page"] == "a").unwrap();
    assert_eq!(row["ok"], true);
    assert_eq!(row["refused"], serde_json::json!(["Bash poetry lock"]));
}

#[tokio::test]
async fn a_sketched_run_builds_phase_by_phase_and_keeps_project_md() {
    let tmp = seeded("phased");
    let world = World::new(Mode::Phased);
    let outcome = run(prompt_config(&tmp.0, &format!("Build a product with a shared core and pages on top. {}", "It has many parts. ".repeat(20)), true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let first = calls.iter().find(|c| c.contains("Plan this product")).unwrap();
    assert!(first.contains("`phases`") && first.contains("Sketch first"), "the first planner is asked for a sketch");
    let phase = calls.iter().find(|c| c.contains("Plan phase 2 of 2")).expect("the second phase was planned on its own");
    assert!(phase.contains("PROJECT.md") && phase.contains("`a` owns `app/a/**`"), "{phase}");
    // Phase two's unit was built after phase one's, never before.
    let a = calls.iter().position(|c| c.contains("Build page `a`")).unwrap();
    let b = calls.iter().position(|c| c.contains("Build page `b`")).unwrap();
    assert!(a < b);
    assert!(calls[b].contains("PROJECT.md, the plan of the whole project"), "workers share the sketch");
    assert!(calls[a].contains("run `npm test`") || calls[a].contains("check your files"), "{}", calls[a]);
    let md = read(&tmp.0.join("PROJECT.md"));
    assert!(md.contains("1. `core` (done)") && md.contains("2. `rest` (done)"), "{md}");
    assert!(md.contains("### Phase 1: `core`") && md.contains("`app/a/page.ts`") && md.contains("`app/b/page.ts`"), "{md}");
    assert!(tmp.0.join("app/b/page.ts").is_file());
    // Each finished phase is a checkpoint the run can roll back to.
    assert!(!git_out(&tmp.0, &["for-each-ref", "refs/taskmaster/current/phase-1"]).trim().is_empty());
    assert!(log(&tmp.0).contains("taskmaster: phase 1 landed"));
}

#[tokio::test]
async fn a_project_md_of_the_projects_own_is_never_overwritten() {
    let tmp = repo("own-md");
    std::fs::write(tmp.0.join("PROJECT.md"), "# Ours\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "ours"]);
    let world = World::new(Mode::Phased);
    let outcome = run(prompt_config(&tmp.0, &format!("Build a product. {}", "It has many parts. ".repeat(20)), true), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("PROJECT.md")), "# Ours\n");
}

#[tokio::test]
async fn a_repair_goes_to_the_builders_open_session() {
    let tmp = seeded("warm");
    let world = World::new(Mode::CrossImport);
    world.keeps.store(true, Ordering::SeqCst);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let fresh = calls.iter().filter(|c| c.contains("Build page `a`")).count();
    assert_eq!(fresh, 1, "the repair was not a fresh agent");
    let follow = calls.iter().find(|c| c.starts_with("[follow-up a]")).expect("the repair went to a's open session");
    assert!(follow.contains("The checks failed after your last turn") && follow.contains("RELEASE page:a"), "{follow}");
    assert!(!follow.contains("--- Your task ---"), "a follow-up does not resend the whole brief");
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("fixed"), "the follow-up's fix was merged");
    // The open worktree had b's files copied in; they were not taken as a's work.
    assert!(log(&tmp.0).contains("taskmaster: repaired page a"));
}

#[tokio::test]
async fn an_empty_balance_is_a_typed_limit_and_the_run_resumes() {
    let tmp = seeded("broke");
    let world = World::new(Mode::Broke);
    let err = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &world).await.unwrap_err();
    let limit = err.downcast_ref::<crate::reply::ReportedLimit>().expect("a typed limit, not a raw error");
    assert!(limit.sentence().contains("no usage balance left"), "{}", limit.sentence());
    assert!(!limit.sentence().contains("-32603"), "the raw reply stays out of the sentence");
    // Nothing was thrown away: the same command picks the run up where it stopped.
    let again = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &again).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
    assert!(again.calls.lock().unwrap().iter().all(|c| !c.contains("Plan this")), "it was not planned again");
}

#[tokio::test]
async fn quota_429_auto_retries_then_pauses_preserving_state_json_and_worktree() {
    // 1. Short Retry-After (1s <= max_wait_secs): pauses, backs off, and auto-retries to completion.
    let tmp_retry = seeded("quota-retry");
    let world_retry = World::new(Mode::QuotaRetryOnce);
    let mut cfg_retry = config(&tmp_retry.0, plan(&[("a", &["greet"])]), true, 1);
    cfg_retry.quota.auto_retry = true;
    cfg_retry.quota.max_wait_secs = 10;
    let ok = run(cfg_retry, &world_retry).await.unwrap();
    assert_eq!(ok, Outcome::Finished { ok: true });
    assert_eq!(world_retry.calls.lock().unwrap().len(), 2, "page a should retry once after 429");

    // 2. Fallback provider: when configured, switches immediately without failing.
    let tmp_fb = seeded("quota-fallback");
    struct AltOk(Arc<World>);
    #[async_trait::async_trait]
    impl Harness for AltOk {
        fn id(&self) -> &'static str {
            "openrouter"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            Fake(self.0.clone()).run(task, gate, events).await
        }
    }
    let world_fb = World::new(Mode::Broke);
    let mut cfg_fb = config(&tmp_fb.0, plan(&[("a", &["greet"])]), true, 1);
    cfg_fb.quota.fallback_harness = "openrouter".into();
    cfg_fb.best_of_n_alt = Some(Arc::new(AltOk(world_fb.clone())));
    let outcome_fb = run(cfg_fb, &world_fb).await.unwrap();
    assert_eq!(outcome_fb, Outcome::Finished { ok: true });

    // 3. Long Retry-After (> max_wait_secs): pauses cleanly to state.json, preserves worktree, skips passed `a` on resume.
    let tmp_pause = seeded("quota-pause");
    let world_pause = World::new(Mode::QuotaPauseLong);
    let p = plan(&[("a", &["greet"]), ("b", &["greet"])]);
    let mut cfg_pause = config(&tmp_pause.0, p.clone(), true, 1);
    cfg_pause.quota.max_wait_secs = 30;
    let err = run(cfg_pause, &world_pause).await.unwrap_err();
    assert!(err.downcast_ref::<crate::reply::ReportedLimit>().is_some());

    let records = crate::store::Records::new(Arc::new(crate::store::FileStore::new(tmp_pause.0.join(".taskmaster"))));
    let state = records.run_state("current").unwrap().expect("expected state.json checkpoint");
    assert_eq!(state.status, "paused_quota");
    assert_eq!(state.units["a"].status, "passed");
    assert_eq!(state.units["b"].status, "paused_quota");
    let wt_b = PathBuf::from(state.units["b"].worktree.as_ref().expect("worktree preserved"));
    assert!(wt_b.is_dir(), "stalled worktree must be preserved: {}", wt_b.display());
    assert!(wt_b.join("partial-b.txt").is_file(), "partial work inside stalled worktree must stay intact");

    // Resume: skips already-passed `a`, builds `b` cleanly.
    let world_resumed = World::new(Mode::Write);
    let outcome_resumed = run(config(&tmp_pause.0, p, true, 1), &world_resumed).await.unwrap();
    assert_eq!(outcome_resumed, Outcome::Finished { ok: true });
    assert_eq!(world_resumed.a.load(Ordering::SeqCst), 0, "finished unit `a` must be skipped on resume");
    assert_eq!(world_resumed.b.load(Ordering::SeqCst), 1, "paused unit `b` should run on resume");
}

#[tokio::test]
async fn a_library_plan_builds_modules_with_no_route_and_no_browser() {
    let tmp = seeded("library");
    let world = World::new(Mode::Write);
    let mut planned = plan(&[("a", &[]), ("b", &[])]);
    planned.kind = tm_core::ProjectKind::Library;
    for page in &mut planned.pages {
        page.route.clear();
    }
    let outcome = run(config(&tmp.0, planned, true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let builds: Vec<&String> = calls.iter().filter(|c| c.contains("Build unit `")).collect();
    assert_eq!(builds.len(), 2, "{calls:#?}");
    assert!(builds.iter().all(|b| !b.contains("for route") && !b.contains("app/index.html") && !b.contains("Design spec")));
    let transcript = read(&run_directory(&tmp.0, "current").join("agents.jsonl"));
    assert!(!transcript.contains("browser check"), "nothing is opened in a browser");
    // A module is a unit everywhere: its agent, its release line, the ledger and the log.
    assert!(transcript.contains("\"id\":\"unit:a\"") && !transcript.contains("\"id\":\"page:a\""));
    assert!(builds.iter().all(|b| b.contains("`RELEASE unit:")), "{builds:#?}");
    let ledger = read(&run_directory(&tmp.0, "current").join("ledger.jsonl"));
    assert!(ledger.contains("\"agent\":\"unit:a\"") && ledger.contains("\"agent\":\"unit:b\""), "{ledger}");
    assert!(log(&tmp.0).contains("taskmaster: built unit a"));
}

#[tokio::test]
async fn a_sandboxed_builder_gets_a_shell_and_a_reviewer_never_does() {
    let tmp = seeded("shell");
    let world = World::new(Mode::Write);
    world.sandboxed.store(true, Ordering::SeqCst);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let shells = world.shells.lock().unwrap().clone();
    let builder = shells.iter().find(|(read_only, shell)| !read_only && shell.is_some()).map(|(_, s)| s.clone().unwrap()).expect("the builder had a shell");
    let scratch = builder.env.iter().find(|(k, _)| k == "TASKMASTER_SCRATCH").map(|(_, v)| PathBuf::from(v)).unwrap();
    assert!(scratch.starts_with(run_directory(&tmp.0, "current")), "{scratch:?}");
    assert!(builder.writable.contains(&scratch));
    assert!(builder.env.iter().any(|(k, v)| k == "PYTHONDONTWRITEBYTECODE" && v == "1"));
    assert!(shells.iter().filter(|(read_only, _)| *read_only).all(|(_, shell)| shell.is_none()), "readers get no shell");
    let calls = world.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.contains("Build page `a`")));

    // Off in the settings, or a harness the sandbox cannot hold: no shell for anyone.
    let tmp = seeded("no-shell");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(world.shells.lock().unwrap().iter().all(|(_, shell)| shell.is_none()));
    let tmp = seeded("shell-off");
    let world = World::new(Mode::Write);
    world.sandboxed.store(true, Ordering::SeqCst);
    let mut cfg = config(&tmp.0, plan(&[("a", &["greet"])]), true, 1);
    cfg.worker_shell = false;
    run(cfg, &world).await.unwrap();
    assert!(world.shells.lock().unwrap().iter().all(|(_, shell)| shell.is_none()));
}

#[tokio::test]
async fn a_unit_whose_files_are_already_right_is_done_not_failed() {
    let tmp = seeded("already");
    std::fs::create_dir_all(tmp.0.join("app/a")).unwrap();
    std::fs::write(tmp.0.join("app/a/page.ts"), "export const page = \"a\";\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "a exists"]);
    let world = World::new(Mode::Nothing);
    let outcome = run(config(&tmp.0, plan(&[("a", &["greet"])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let builds = world.calls.lock().unwrap().iter().filter(|c| c.contains("Build page `a`")).count();
    assert_eq!(builds, 1, "no repair or escalation for a unit that was already done");
}

#[tokio::test]
async fn a_run_builds_on_its_own_branch_and_is_merged_when_it_finishes() {
    let tmp = seeded("branch");
    let world = World::new(Mode::Write);
    let planned = plan(&[("a", &[]), ("b", &[])]);
    let outcome = run(config(&tmp.0, planned.clone(), false, 2), &world).await.unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }));
    assert!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).contains("taskmaster/current"));

    // The project moves on while the plan waits. The run still lands on top of it.
    std::fs::write(tmp.0.join("notes.md"), "mine\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "my own work"]);

    let outcome = run(config(&tmp.0, planned, true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
    assert_eq!(read(&tmp.0.join("notes.md")), "mine\n");
    assert!(log(&tmp.0).contains("taskmaster: built page a") && log(&tmp.0).contains("my own work"));
    assert_eq!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).trim(), "");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    let status = Records::files(&tmp.0).status("current").unwrap().unwrap();
    assert_eq!((status["branch"].as_str(), status["merged"].as_bool()), (Some("taskmaster/current"), Some(true)));
    assert!(Records::files(&tmp.0).citations().unwrap().pages.contains_key("a"));
    let head = git_out(&tmp.0, &["rev-parse", "HEAD"]);
    let commit = status["merge_commit"].as_str().unwrap();
    assert!(commit.len() >= 7 && head.trim().starts_with(commit));
    assert_eq!(status["base"].as_str(), Some(git_out(&tmp.0, &["rev-parse", "--abbrev-ref", "HEAD"]).trim()));
}

#[tokio::test]
async fn a_merged_run_is_undone_in_one_commit_that_keeps_later_work() {
    let tmp = seeded("undo");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(tmp.0.join("app/a/page.ts").is_file());
    std::fs::write(tmp.0.join("notes.md"), "mine\n").unwrap();
    git(&tmp.0, &["add", "notes.md"]);
    git(&tmp.0, &["commit", "-q", "-m", "my own work after the run"]);
    let records = Records::files(&tmp.0);
    assert!(records.citations().unwrap().pages.contains_key("a"));

    let undone = crate::undo::undo_run(&tmp.0, &records, "current").unwrap();
    let crate::undo::Undo::Done { commit, files } = undone else { panic!("refused: {undone:?}") };
    assert!(files >= 3, "the pages and the contract came back out: {files}");
    assert!(!tmp.0.join("app/a/page.ts").exists() && !tmp.0.join("contracts/types.ts").exists());
    assert_eq!(read(&tmp.0.join("notes.md")), "mine\n", "work after the merge is kept");
    assert_eq!(read(&tmp.0.join("README.md")), "# project\n");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    assert!(log(&tmp.0).starts_with("taskmaster: undo run current\nmy own work after the run\n"));
    assert!(git_out(&tmp.0, &["rev-parse", "HEAD"]).starts_with(&commit));
    assert!(!records.citations().unwrap().pages.contains_key("a"), "the pages are built again next time");
    assert_eq!(records.status("current").unwrap().unwrap()["undone"]["commit"].as_str(), Some(commit.as_str()));
    let again = crate::undo::undo_run(&tmp.0, &records, "current").unwrap();
    assert!(matches!(&again, crate::undo::Undo::Refused(why) if why.contains("already undone")), "{again:?}");
}

#[tokio::test]
async fn a_run_whose_files_were_edited_after_the_merge_is_not_undone() {
    let tmp = seeded("undo-edited");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    std::fs::write(tmp.0.join("app/a/page.ts"), "export const a = \"changed by hand\";\n").unwrap();
    let records = Records::files(&tmp.0);
    let dirty = crate::undo::undo_run(&tmp.0, &records, "current").unwrap();
    assert!(matches!(&dirty, crate::undo::Undo::Refused(why) if why.contains("uncommitted edits")), "{dirty:?}");
    git(&tmp.0, &["commit", "-q", "-am", "hand edit"]);
    let head = git_out(&tmp.0, &["rev-parse", "HEAD"]);
    let edited = crate::undo::undo_run(&tmp.0, &records, "current").unwrap();
    assert!(matches!(&edited, crate::undo::Undo::Refused(why) if why.contains("edited after it was merged") && why.contains("git revert")), "{edited:?}");
    assert_eq!(git_out(&tmp.0, &["rev-parse", "HEAD"]), head, "the project is left alone");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    assert!(records.status("current").unwrap().unwrap().get("undone").is_none());
}

#[tokio::test]
async fn a_failed_run_leaves_the_project_as_it_was() {
    let tmp = seeded("branch-fail");
    let world = World::new(Mode::Nothing);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert!(!tmp.0.join("contracts/types.ts").exists());
    assert_eq!(log(&tmp.0).trim(), "start");
    assert!(git_out(&tmp.0, &["log", "--format=%s", "taskmaster/current"]).contains("taskmaster: lock contracts"));
    let status = Records::files(&tmp.0).status("current").unwrap().unwrap();
    assert_eq!(status["merged"], false);
}

#[tokio::test]
async fn a_run_that_conflicts_with_the_project_stays_on_its_branch() {
    let tmp = seeded("branch-conflict");
    let world = World::new(Mode::Write);
    let planned = plan(&[("a", &[])]);
    assert!(matches!(run(config(&tmp.0, planned.clone(), false, 1), &world).await.unwrap(), Outcome::NeedsApproval { .. }));
    std::fs::create_dir_all(tmp.0.join("app/a")).unwrap();
    std::fs::write(tmp.0.join("app/a/page.ts"), "export const mine = true;\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "my page"]);

    let outcome = run(config(&tmp.0, planned, true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const mine = true;\n");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    assert!(git_out(&tmp.0, &["show", "taskmaster/current:app/a/page.ts"]).contains("\"a\""));
    assert_eq!(Records::files(&tmp.0).status("current").unwrap().unwrap()["merged"], false);
    // The project does not have the run's page, so a later run must not skip it as unchanged.
    assert!(!Records::files(&tmp.0).citations().unwrap().pages.contains_key("a"));
}

#[tokio::test]
async fn a_template_gives_the_project_its_shared_files_and_the_planner_its_layout() {
    let tmp = seeded("template");
    std::fs::write(tmp.0.join("package.json"), "{\"name\":\"mine\"}\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "my package"]);
    let world = World::new(Mode::Plan);
    let mut cfg = prompt_config(&tmp.0, "Build page a.", true);
    cfg.template = Some("next".into());
    cfg.browser = false;
    assert_eq!(run(cfg, &world).await.unwrap(), Outcome::Finished { ok: true });
    let planner = planner_calls(&world).remove(0);
    assert!(planner.contains("`next` template") && planner.contains("app/<page id>/page.tsx"), "{planner}");
    assert!(read(&tmp.0.join("tsconfig.json")).contains("\"strict\": true"));
    assert!(read(&tmp.0.join(".gitignore")).contains("node_modules"));
    assert!(tmp.0.join("app/layout.tsx").is_file());
    // A file the project already had is not replaced.
    assert_eq!(read(&tmp.0.join("package.json")), "{\"name\":\"mine\"}\n");
    assert!(!tmp.0.join("TEMPLATE.md").exists());
}

#[tokio::test]
async fn the_estimate_comes_from_what_earlier_runs_here_cost() {
    let tmp = seeded("forecast");
    let world = World::new(Mode::Write);
    let mut first = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    first.run_id = "one".into();
    assert_eq!(run(first, &world).await.unwrap(), Outcome::Finished { ok: true });
    let mut second = config(&tmp.0, plan(&[("b", &[]), ("c", &[])]), true, 1);
    second.run_id = "two".into();
    assert_eq!(run(second, &world).await.unwrap(), Outcome::Finished { ok: true });
    // Every fake call is 120 tokens and one cent: two pages at 1.15 calls each, no review.
    let status = Records::files(&tmp.0).status("two").unwrap().unwrap();
    assert_eq!(status["estimate"]["tokens"], 276);
    // A cent per 120 tokens, over the fresh tokens and the contract read from the cache.
    assert!((0.023..0.028).contains(&status["estimate"]["usd"].as_f64().unwrap()), "{status}");
    assert_eq!(status["estimate"]["priced"], true);
    assert_eq!(status["spent"]["fresh"], 2 * 120);
}

/// A project whose `tsc` is a script: it reports `error` until `fixed_when` holds.
#[cfg(unix)]
fn typed(name: &str, error: &str, fixed_when: &str) -> Tmp {
    use std::os::unix::fs::PermissionsExt;
    let tmp = repo(name);
    std::fs::create_dir_all(tmp.0.join("lib")).unwrap();
    std::fs::write(tmp.0.join("tsconfig.json"), "{}\n").unwrap();
    std::fs::write(tmp.0.join("lib/old.ts"), "export const old = 1;\n").unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "start"]);
    // Installed packages are not in git. The run's checkout has to borrow them.
    let bin = tmp.0.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!("#!/bin/sh\nif {fixed_when}; then exit 0; fi\necho \"{error}\"\nexit 2\n");
    std::fs::write(bin.join("tsc"), script).unwrap();
    std::fs::set_permissions(bin.join("tsc"), std::fs::Permissions::from_mode(0o755)).unwrap();
    tmp
}

#[cfg(unix)]
#[tokio::test]
async fn an_error_in_a_contract_is_repaired_by_the_master_and_nothing_else_is_touched() {
    let tmp = typed(
        "shared",
        "contracts/types.ts(1,1): error TS1005: ';' expected.",
        "grep -q repaired contracts/types.ts",
    );
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let repair = calls.iter().find(|call| call.contains("Shared files this run wrote")).expect("the master was asked");
    assert!(repair.contains("contracts/types.ts:1 tsc: TS1005") && repair.contains("- `contracts/types.ts`"), "{repair}");
    assert!(read(&tmp.0.join("contracts/types.ts")).contains("repaired"));
    assert!(read(&tmp.0.join("app/a/page.ts")).contains("\"a\""));
    assert!(log(&tmp.0).contains("taskmaster: repair shared files"));
    let entries = Records::files(&tmp.0).ledger("current").unwrap();
    assert!(entries.iter().any(|entry| entry.role.name() == "master" && entry.page.is_none()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_contract_nobody_can_repair_fails_the_run() {
    let tmp = typed("shared-stuck", "contracts/types.ts(1,1): error TS1005: ';' expected.", "false");
    // Pages build, but the master's repair changes nothing.
    let world = World::new(Mode::Write);
    let stuck = World::new(Mode::Nothing);
    let mut harnesses = world.harnesses();
    harnesses.master = Arc::new(Fake(stuck.clone()));
    let cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    let outcome = tokio::time::timeout(Duration::from_secs(20), drive(cfg, harnesses)).await.unwrap().unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert_eq!(stuck.calls.lock().unwrap().len(), 1, "one repair attempt, then the run stops");
    assert!(!tmp.0.join("app/a/page.ts").exists());
    assert!(read(&run_directory(&tmp.0, "current").join("changes.jsonl")).contains("TS1005"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_page_s_skills_are_in_its_worktree_and_brief_and_never_merged() {
    let tmp = seeded("skills");
    let store_dir = tmp.0.join("../").real_path().unwrap().join(format!("{}-store", tmp.0.file_name().unwrap().to_string_lossy()));
    let canned = Arc::new(crate::skills::tests::Canned::default());
    crate::skills::tests::canned_repo(&canned, "v1", "---\nname: tidy-css\ndescription: Keep stylesheets ordered.\n---\n");
    let store = crate::skills::Store::new(&store_dir, canned);
    store.install("acme/kit", "tidy-css").unwrap();
    let mut planned = plan(&[("a", &[]), ("b", &[])]);
    planned.pages[0].skills = vec!["tidy-css".into(), "not-installed".into()];
    let mut cfg = config(&tmp.0, planned, true, 2);
    cfg.skills = Some(store_dir.clone());
    let world = World::new(Mode::Write);
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let a = calls.iter().find(|c| c.contains("Build page `a`")).unwrap();
    assert!(a.contains("`.taskmaster/skills/tidy-css/SKILL.md`: Keep stylesheets ordered."), "{a}");
    assert!(a.contains("[skills=tidy-css]"), "{a}");
    let b = calls.iter().find(|c| c.contains("Build page `b`")).unwrap();
    assert!(!b.contains(".taskmaster/skills") && b.contains("[skills=]"), "{b}");
    // The copy stays out of the project.
    assert!(!tmp.0.join(".taskmaster/skills").exists());
    assert!(!git_out(&tmp.0, &["log", "--name-only", "--format="]).contains("SKILL.md"));
    std::fs::remove_dir_all(store_dir).ok();
}

#[tokio::test]
async fn the_planner_is_offered_enabled_skills_and_unknown_ones_are_dropped() {
    let tmp = seeded("skills-plan");
    let store_dir = std::env::temp_dir().join(format!("tm-skills-plan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store_dir);
    let canned = Arc::new(crate::skills::tests::Canned::default());
    crate::skills::tests::canned_repo(&canned, "v1", "---\nname: tidy-css\ndescription: Keep stylesheets ordered.\n---\n");
    crate::skills::Store::new(&store_dir, canned).install("acme/kit", "tidy-css").unwrap();
    let mut cfg = Config::new(&tmp.0);
    cfg.prompt = Some("A notes app. Use $tidy-css.".into());
    cfg.skills = Some(store_dir.clone());
    cfg.timeout = Duration::from_secs(30);
    let world = World::new(Mode::Plan);
    let outcome = run(cfg, &world).await.unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }), "{outcome:?}");
    let calls = world.calls.lock().unwrap().clone();
    let brief = calls.iter().find(|c| c.contains("Skills are installed.")).expect("the planner saw the skills");
    assert!(brief.contains("- tidy-css: Keep stylesheets ordered."), "{brief}");
    assert!(brief.contains("The request asks for tidy-css"), "{brief}");
    // The planner attached nothing, so the skill the person named goes to every page.
    let saved: Plan = serde_json::from_str(&read(&tmp.0.join(".taskmaster/runs/current/plan.json"))).unwrap();
    assert!(saved.pages.iter().all(|p| p.skills == vec!["tidy-css".to_string()]), "{:?}", saved.pages);
    std::fs::remove_dir_all(store_dir).ok();
}

#[tokio::test]
async fn workers_on_a_web_project_get_a_browser_on_their_own_preview() {
    if crate::runtime::chrome().is_none() {
        eprintln!("no Chrome here; workers get no browser");
        return;
    }
    let tmp = seeded("browser-web");
    std::fs::write(tmp.0.join("package.json"), "{\"name\":\"shop\",\"private\":true}\n").unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "web"]);
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let briefs: Vec<&String> = calls.iter().filter(|c| c.contains("Build page `")).collect();
    assert_eq!(briefs.len(), 2);
    let origins: Vec<&str> = briefs
        .iter()
        .map(|b| b.split("A browser is ready on your own page's preview, ").nth(1).and_then(|r| r.split(';').next()).expect("the browser is offered"))
        .collect();
    assert!(origins.iter().all(|o| o.starts_with("http://127.0.0.1:")), "{origins:?}");
    assert_ne!(origins[0], origins[1], "each page has a preview of its own");

    // A project with nothing for a browser to show gets none.
    let plain = seeded("browser-plain");
    let world = World::new(Mode::Write);
    run(config(&plain.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert!(!world.calls.lock().unwrap().iter().any(|c| c.contains("A browser is ready")));
}

#[tokio::test]
async fn the_checker_looks_once_at_ui_pages_and_its_fixes_become_one_repair() {
    let tmp = seeded("checker");
    let world = World::new(Mode::Checked);
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    cfg.checker = true;
    cfg.browser = false;
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = world.calls.lock().unwrap().clone();
    let checks = calls.iter().filter(|c| c.contains("Check one page another agent")).count();
    assert_eq!(checks, 2, "each page is checked once, the repair is not checked again");
    let a_builds: Vec<&String> = calls.iter().filter(|c| c.contains("Build page `a`")).collect();
    assert_eq!(a_builds.len(), 2, "one repair for the checker's fix");
    assert!(a_builds[1].contains("A second model checked this page") && a_builds[1].contains("the total is never shown"));
    assert_eq!(calls.iter().filter(|c| c.contains("Build page `b`")).count(), 1);
    let ledger = Records::files(&tmp.0).ledger("current").unwrap();
    assert_eq!(ledger.iter().filter(|e| e.role == tm_core::Role::Checker).count(), 2);

    // Off by default: no check at all.
    let quiet = seeded("checker-off");
    let world = World::new(Mode::Checked);
    run(config(&quiet.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert!(!world.calls.lock().unwrap().iter().any(|c| c.contains("Check one page")));
}

#[tokio::test]
async fn an_error_that_was_there_before_the_run_is_left_alone() {
    let tmp = typed("shared-older", "lib/old.ts(1,1): error TS2304: Cannot find name 'gone'.", "false");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(!world.calls.lock().unwrap().iter().any(|call| call.contains("Shared files this run wrote")));
    assert!(tmp.0.join("app/a/page.ts").is_file());
}

mod http {
    //! The API over a real socket, with the fake harness behind it.

    use super::*;
    use crate::api::{Server, ServerOptions};
    use crate::auth::PairingAuth;
    use serde_json::{Value, json};

    struct Client {
        addr: String,
        token: Option<String>,
    }

    impl Client {
        async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
            self.call_with_headers(method, path, &[], body).await
        }

        async fn call_with_headers(
            &self,
            method: &str,
            path: &str,
            extra_headers: &[(&str, &str)],
            body: Option<Value>,
        ) -> (u16, Value) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(&self.addr).await.unwrap();
            let body = body.map(|value| value.to_string()).unwrap_or_default();
            let auth = self.token.as_ref().map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
            let mut extra = String::new();
            for (k, v) in extra_headers {
                extra.push_str(&format!("{k}: {v}\r\n"));
            }
            let request = format!(
                "{method} {path} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}{extra}\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
            let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
            (status, serde_json::from_str(rest).unwrap_or(Value::Null))
        }

        /// The body as text, for a reply that is not JSON.
        async fn text(&self, path: &str) -> (u16, String) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(&self.addr).await.unwrap();
            let request = format!("GET {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n", self.addr);
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
            (head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0), rest.to_string())
        }

        async fn get(&self, path: &str) -> (u16, Value) {
            self.call("GET", path, None).await
        }

        async fn post(&self, path: &str, body: Value) -> (u16, Value) {
            self.call("POST", path, Some(body)).await
        }

        /// Poll a run until it is idle in `phase`.
        async fn settled(&self, id: &str, phase: &str) -> Value {
            for _ in 0..400 {
                let (_, run) = self.get(&format!("/api/runs/{id}")).await;
                if run["phase"] == phase && run["active"] == false {
                    return run;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("run {id} never reached {phase}: {}", self.get(&format!("/api/runs/{id}")).await.1);
        }
    }

    /// The person's saved choice of a harness for every role; nothing is chosen for them.
    fn choose_roles(project: &std::path::Path) {
        let file = project.join(".taskmaster/config.json");
        let mut root: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
        if root.get("roles").is_none() {
            root["roles"] = json!({ "worker": "grok", "mid": "grok", "master": "grok", "reviewer": "grok", "verifier": "grok" });
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, serde_json::to_string_pretty(&root).unwrap()).unwrap();
        }
    }

    async fn server(tmp: &Tmp, world: &Arc<World>) -> (Server, Client, String) {
        choose_roles(&tmp.0);
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        options.skills = tmp.0.join(".skills-store");
        let world = world.clone();
        options.harness = Arc::new(move |_| Ok(Arc::new(Fake(world.clone())) as Arc<dyn Harness>));
        let server = Server::serve(options).await.unwrap();
        let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
        (server, Client { addr, token: None }, code)
    }

    /// H3 through the API: a daemon told to hand off leaves its run uncancelled and its
    /// builder running; the next daemon starts the run again by itself and finishes the turn the
    /// builder began, with nothing said twice.
    #[cfg(unix)]
    #[tokio::test]
    async fn h3_the_next_daemon_takes_a_handed_off_run_over_by_itself() {
        let tmp = seeded("h3-server");
        choose_roles(&tmp.0);
        let side = socket_temp_dir().join(format!("tm-h3-server-{}", std::process::id()));
        let (bin, go, started) = fake_claude(&side);
        let holder = tm_harness::hold::in_process(&side.join("hold")).unwrap();
        let options = |holder: tm_harness::hold::Holder| {
            let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
            let code = auth.code().to_string();
            let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
            options.skills = tmp.0.join(".skills-store");
            let builder: Arc<dyn Harness> = Arc::new(tm_harness::claude::ClaudeCode { binary: bin.display().to_string(), sandbox: None });
            options.harness = Arc::new(move |name| Ok(if name == "opencode" { builder.clone() } else { Arc::new(Plain) as Arc<dyn Harness> }));
            options.holder = Some(holder);
            (options, code)
        };

        // The first daemon runs on its own runtime, so letting it go ends every task it had,
        // as the process exiting would.
        let (first, code) = options(holder.clone());
        let (url_tx, url_rx) = tokio::sync::oneshot::channel::<String>();
        let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
        let (kept_tx, kept_rx) = std::sync::mpsc::channel::<usize>();
        let daemon = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let server = Server::serve(first).await.unwrap();
                let _ = url_tx.send(server.url.clone());
                let _ = go_rx.await;
                let kept = server.hand_off().await;
                drop(server);
                let _ = kept_tx.send(kept);
            });
            runtime.shutdown_timeout(Duration::from_secs(5));
        });
        let url = url_rx.await.unwrap();
        let mut client = Client { addr: url.trim_start_matches("http://").trim_end_matches('/').to_string(), token: None };
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        let roles = json!({ "worker": "opencode", "mid": "grok", "master": "grok", "reviewer": "grok", "verifier": "grok" });
        let (status, made) = client.post("/api/runs", json!({ "id": "h3", "plan": planned, "roles": roles, "parallel": 1 })).await;
        assert_eq!(status, 202, "{made}");
        client.settled("h3", "awaiting_approval").await;
        assert_eq!(client.post("/api/runs/h3/approve", json!({})).await.0, 202);
        let live = crate::live::Live::new(Arc::new(crate::FileStore::in_project(&tmp.0)));
        let said = |text: &str| {
            let (_, entries) = live.read("h3", 0);
            entries.iter().filter(|e| e["kind"] == "text" && e["text"].as_str().is_some_and(|t| t.contains(text))).count()
        };
        for _ in 0..400 {
            if said("before the update") > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(said("before the update"), 1, "the builder never got going");

        let _ = go_tx.send(());
        assert_eq!(tokio::task::spawn_blocking(move || kept_rx.recv().unwrap()).await.unwrap(), 1);
        tokio::task::spawn_blocking(move || daemon.join().unwrap()).await.unwrap();
        // Not cancelled: the run is the next daemon's to carry on.
        let events = Records::files(&tmp.0).events("h3").unwrap();
        assert!(!events.contains(&tm_core::Event::Cancelled), "the hand-off cancelled the run");
        std::fs::write(&go, "").unwrap();

        let (next, _) = options(tm_harness::hold::Holder::new(holder.socket(), None));
        let server = Server::serve(next).await.unwrap();
        client.addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
        let done = client.settled("h3", "done").await;
        assert_eq!(done["phase"], "done");
        assert_eq!(std::fs::read_to_string(&started).unwrap(), "x\n", "the builder was started a second time");
        assert_eq!((said("before the update"), said("after it")), (1, 1));
        assert!(holder.list().await.unwrap().is_empty());
        drop(server);
        let _ = std::fs::remove_dir_all(&side);
    }

    #[tokio::test]
    async fn devices_pair_by_link_and_an_outside_agent_drives_a_run_over_mcp() {
        let tmp = repo("connect");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let anon = Client { addr: client.addr.clone(), token: None };

        // The printed code still pairs, now with a name.
        let (_, paired) = client.post("/api/pair", json!({ "code": code, "label": "Laptop" })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let (status, view) = client.get("/api/connect").await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(view["routes"][0]["kind"], "this-computer");
        assert_eq!(view["only_this_computer"], true);
        assert!(view["mcp_url"].as_str().unwrap().ends_with("/mcp"), "{view}");

        // A one-time link: needs a signed-in device to make, pairs once, and names the device.
        assert_eq!(anon.post("/api/pairing", json!({})).await.0, 401);
        let (status, offer) = client.post("/api/pairing", json!({ "label": "Phone", "kind": "phone" })).await;
        assert_eq!(status, 200, "{offer}");
        let one_time = offer["code"].as_str().unwrap().to_string();
        assert!(offer["links"][0]["url"].as_str().unwrap().ends_with(&format!("/pair#code={one_time}")), "{offer}");
        let (status, phone) = anon.post("/api/pair", json!({ "code": one_time.to_lowercase(), "label": "Chrome on Android" })).await;
        assert_eq!(status, 200, "{phone}");
        assert_eq!(anon.post("/api/pair", json!({ "code": one_time })).await.0, 401, "a link is good once");
        let phone = Client { addr: client.addr.clone(), token: Some(phone["token"].as_str().unwrap().to_string()) };
        let (_, listed) = phone.get("/api/devices").await;
        let devices = listed["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2, "{listed}");
        assert_eq!((devices[0]["label"].as_str(), devices[0]["kind"].as_str(), devices[0]["current"].as_bool()), (Some("Phone"), Some("phone"), Some(true)));

        // Revoked from the laptop, the phone is out at once.
        let phone_id = devices[0]["id"].as_str().unwrap().to_string();
        assert_eq!(client.post(&format!("/api/devices/{phone_id}/revoke"), json!({})).await.0, 200);
        assert_eq!(phone.get("/api/runs").await.0, 401);
        assert_eq!(client.post(&format!("/api/devices/{phone_id}/revoke"), json!({})).await.0, 404);
        let laptop_id = client.get("/api/devices").await.1["devices"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(client.post(&format!("/api/devices/{laptop_id}/rename"), json!({ "label": "Work laptop" })).await.0, 200);
        assert_eq!(client.get("/api/devices").await.1["devices"][0]["label"], "Work laptop");

        // An outside agent gets its own token and drives a run over MCP.
        let (_, minted) = client.post("/api/devices/agent", json!({ "label": "Claude Code" })).await;
        let agent = Client { addr: client.addr.clone(), token: Some(minted["token"].as_str().unwrap().to_string()) };
        let rpc = |id: u64, method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        assert_eq!(anon.post("/mcp", rpc(1, "initialize", json!({}))).await.0, 401);
        let (_, init) = agent.post("/mcp", rpc(1, "initialize", json!({ "protocolVersion": "2025-06-18" }))).await;
        assert_eq!(init["result"]["serverInfo"]["name"], "taskmaster", "{init}");
        assert_eq!(agent.post("/mcp", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await.0, 202);
        let (_, tools) = agent.post("/mcp", rpc(2, "tools/list", json!({}))).await;
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for want in ["taskmaster_start_run", "taskmaster_wait", "taskmaster_read_run", "taskmaster_send_note", "taskmaster_preview"] {
            assert!(names.contains(&want), "{names:?}");
        }
        let call = |id: u64, name: &str, args: Value| rpc(id, "tools/call", json!({ "name": name, "arguments": args }));
        let (_, started) = agent.post("/mcp", call(3, "taskmaster_start_run", json!({ "prompt": "A landing page that says hello", "mode": "agent", "approve": true }))).await;
        assert_eq!(started["result"]["isError"], false, "{started}");
        let run = started["result"]["structuredContent"]["id"].as_str().unwrap().to_string();
        assert!(started["result"]["structuredContent"]["link"].as_str().unwrap().ends_with(&format!("/runs/{run}")));
        let (_, waited) = agent.post("/mcp", call(4, "taskmaster_wait", json!({ "run": run, "timeout_secs": 60 }))).await;
        assert_eq!(waited["result"]["structuredContent"]["state"], "done", "{waited}");
        let (_, read) = agent.post("/mcp", call(5, "taskmaster_read_run", json!({ "run": run }))).await;
        let summary = read["result"]["structuredContent"]["summary"].as_str().unwrap();
        assert!(summary.contains("A landing page that says hello") && summary.contains("[page:agent]"), "{summary}");
        let (_, wrong) = agent.post("/mcp", call(6, "taskmaster_run_status", json!({ "run": "nope" }))).await;
        assert_eq!(wrong["result"]["isError"], true, "{wrong}");
        let (_, missing) = agent.post("/mcp", call(7, "taskmaster_start_run", json!({}))).await;
        assert!(missing["result"]["content"][0]["text"].as_str().unwrap().contains("`prompt` is required"));
        let devices = client.get("/api/devices").await.1;
        assert!(devices["devices"].as_array().unwrap().iter().any(|d| d["kind"] == "agent" && d["label"] == "Claude Code"), "{devices}");
        // The agent's token reaches the MCP server and nothing else.
        assert_eq!(agent.get("/api/runs").await.0, 403);
        assert_eq!(agent.post("/api/pairing", json!({})).await.0, 403);
        assert_eq!(agent.post(&format!("/api/devices/{laptop_id}/revoke"), json!({})).await.0, 403);

        // The skill for outside agents is served without a token and names exactly the
        // tools the server offers, and tells the agent to stop without a token.
        let (status, skill) = anon.text("/skill.md").await;
        assert_eq!(status, 200);
        assert!(skill.starts_with("---\nname: taskmaster\n"), "{skill}");
        let offered = crate::api::mcp_tool_names();
        for name in &offered {
            assert!(skill.contains(&format!("`{name}`")), "the skill does not mention {name}");
        }
        let mentioned: std::collections::BTreeSet<&str> = skill
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|word| word.starts_with("taskmaster_") && word.len() > "taskmaster_".len())
            .collect();
        for word in mentioned {
            assert!(offered.iter().any(|name| name == word), "the skill names {word}, which the server does not offer");
        }
        assert!(skill.contains("401 or 403, **stop**"), "{skill}");

        // A pairing link opens a page even without the web app.
        let (status, page) = anon.text("/pair").await;
        assert_eq!(status, 200);
        assert!(page.contains("Taskmaster") && !page.contains("#code") && page.contains("location.hash"), "the page reads the code from the link");
    }

    #[tokio::test]
    async fn push_routes_manage_subscriptions_ntfy_and_send_test_alerts() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        use ring::agreement::{ECDH_P256, EphemeralPrivateKey};
        use ring::rand::SystemRandom;

        let tmp = repo("push-api");
        let hits = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let hits_clone = hits.clone();
        let sink = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let hits = hits_clone.clone();
            async move {
                hits.lock().unwrap().push(uri.path().to_string());
                axum::http::StatusCode::OK
            }
        });
        let sink_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sink_addr = sink_listener.local_addr().unwrap();
        let sink_task = tokio::spawn(async move {
            let _ = axum::serve(sink_listener, sink).await;
        });

        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        options.push = Some(tmp.0.join(".taskmaster/push.json"));
        let _server = Server::serve(options).await.unwrap();
        let addr = _server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
        let mut client = Client { addr, token: None };
        let (_, paired) = client.post("/api/pair", json!({ "code": code, "label": "Phone" })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (status, view) = client.get("/api/push").await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(view["enabled"], true);
        assert!(!view["public_key"].as_str().unwrap().is_empty());
        assert_eq!(view["subscriptions"].as_array().unwrap().len(), 0);
        assert!(view["ntfy"].is_null());

        let rng = SystemRandom::new();
        let ua = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let endpoint = format!("http://{sink_addr}/webpush");
        let (status, view) = client
            .post(
                "/api/push/subscribe",
                json!({
                    "endpoint": endpoint,
                    "p256dh": B64.encode(ua.compute_public_key().unwrap().as_ref()),
                    "auth": B64.encode([9u8; 16]),
                    "label": "My phone",
                }),
            )
            .await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(view["subscriptions"].as_array().unwrap().len(), 1);
        assert_eq!(view["subscriptions"][0]["label"], "My phone");

        let (status, view) = client
            .post("/api/push/ntfy", json!({ "on": true, "server": format!("http://{sink_addr}") }))
            .await;
        assert_eq!(status, 200, "{view}");
        let topic = view["ntfy"]["topic"].as_str().unwrap().to_string();
        assert!(topic.starts_with("tm-"), "{view}");

        let (status, sent) = client.post("/api/push/test", json!({})).await;
        assert_eq!(status, 200, "{sent}");
        assert_eq!(sent["web"], 1, "{sent}");
        assert_eq!(sent["ntfy"], true, "{sent}");
        assert_eq!(sent["errors"].as_array().unwrap().len(), 0, "{sent}");
        {
            let got = hits.lock().unwrap();
            assert!(got.iter().any(|p| p == "/webpush"), "{got:?}");
            assert!(got.iter().any(|p| p == &format!("/{topic}")), "{got:?}");
        }

        let (status, view) = client.post("/api/push/unsubscribe", json!({ "endpoint": endpoint })).await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(view["removed"], true);
        assert_eq!(view["subscriptions"].as_array().unwrap().len(), 0);

        let (status, view) = client.post("/api/push/ntfy", json!({ "on": false })).await;
        assert_eq!(status, 200, "{view}");
        assert!(view["ntfy"].is_null());

        // Without a push store configured, GET reports disabled and mutations refuse cleanly.
        let tmp_off = repo("push-api-off");
        let world = World::new(Mode::Write);
        let (_off_server, mut off_client, off_code) = server(&tmp_off, &world).await;
        let (_, off_paired) = off_client.post("/api/pair", json!({ "code": off_code })).await;
        off_client.token = Some(off_paired["token"].as_str().unwrap().to_string());
        let (status, off_view) = off_client.get("/api/push").await;
        assert_eq!(status, 200, "{off_view}");
        assert_eq!(off_view["enabled"], false);
        assert_eq!(off_client.post("/api/push/test", json!({})).await.0, 503);

        sink_task.abort();
    }

    #[tokio::test]
    async fn connect_network_toggles_secondary_listener_and_persists_setting() {
        let tmp = repo("connect-network");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code, "label": "Laptop" })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (status, opened) = client.post("/api/connect/network", json!({ "open": true })).await;
        if status == 200 {
            assert_eq!(opened["only_this_computer"], false, "{opened}");
            let lan_route = opened["routes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["kind"] != "this-computer")
                .expect("expected a non-loopback route");
            let lan_addr = lan_route["address"].as_str().unwrap().to_string();
            let lan_client = Client { addr: lan_addr, token: None };
            let (health_status, health) = lan_client.get("/api/health").await;
            assert_eq!(health_status, 200, "{health}");

            let saved: Value = serde_json::from_str(&read(&tmp.0.join(".taskmaster/config.json"))).unwrap();
            assert_eq!(saved["connect"]["network"], true, "{saved}");

            let (status, closed) = client.post("/api/connect/network", json!({ "open": false })).await;
            assert_eq!(status, 200, "{closed}");
            assert_eq!(closed["only_this_computer"], true, "{closed}");
            let saved: Value = serde_json::from_str(&read(&tmp.0.join(".taskmaster/config.json"))).unwrap();
            assert_eq!(saved["connect"]["network"], false, "{saved}");
        } else {
            assert_eq!(status, 400, "{opened}");
            assert!(opened["error"].as_str().unwrap_or("").contains("local-network"), "{opened}");
            let (status, closed) = client.post("/api/connect/network", json!({ "open": false })).await;
            assert_eq!(status, 200, "{closed}");
            assert_eq!(closed["only_this_computer"], true, "{closed}");
        }
    }

    #[tokio::test]
    async fn connect_network_mode_supports_lan_tailscale_and_local() {
        let tmp = repo("connect-mode");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code, "label": "Desk" })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (status, initial) = client.get("/api/connect").await;
        assert_eq!(status, 200, "{initial}");
        assert_eq!(initial["network_mode"], "local", "{initial}");
        assert_eq!(initial["can_disconnect"], false, "{initial}");

        let (status, bad) = client.post("/api/connect/network", json!({ "mode": "bluetooth" })).await;
        assert_eq!(status, 400, "{bad}");

        let (status, lan) = client.post("/api/connect/network", json!({ "mode": "lan" })).await;
        if status == 200 {
            assert_eq!(lan["network_mode"], "lan", "{lan}");
            assert_eq!(lan["can_disconnect"], true, "{lan}");
            let saved: Value = serde_json::from_str(&read(&tmp.0.join(".taskmaster/config.json"))).unwrap();
            assert_eq!(saved["connect"]["mode"], "lan", "{saved}");

            let (status, local) = client.post("/api/connect/network", json!({ "mode": "local" })).await;
            assert_eq!(status, 200, "{local}");
            assert_eq!(local["network_mode"], "local", "{local}");
            assert_eq!(local["can_disconnect"], false, "{local}");
        } else {
            assert_eq!(status, 400, "{lan}");
        }

        let (ts_status, ts) = client.post("/api/connect/network", json!({ "mode": "tailscale" })).await;
        if ts_status == 200 {
            assert_eq!(ts["network_mode"], "tailscale", "{ts}");
            assert_eq!(ts["can_disconnect"], true, "{ts}");
            let (status, local) = client.post("/api/connect/network", json!({ "mode": "local" })).await;
            assert_eq!(status, 200, "{local}");
            assert_eq!(local["network_mode"], "local", "{local}");
        } else {
            assert_eq!(ts_status, 400, "{ts}");
            assert!(ts["error"].as_str().is_some(), "{ts}");
        }
    }

    #[tokio::test]
    async fn skills_are_searched_installed_toggled_updated_and_removed_over_the_api() {
        let tmp = seeded("skills-api");
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        let canned = Arc::new(crate::skills::tests::Canned::default());
        crate::skills::tests::canned_repo(&canned, "v1", "---\nname: tidy-css\ndescription: Keep stylesheets ordered.\n---\n");
        canned.set("https://skills.sh/api/search?q=tidy", r#"{"skills":[{"source":"acme/kit","skillId":"tidy-css","name":"tidy-css","installs":7}]}"#);
        options.skills = tmp.0.join(".skills-store");
        options.skills_fetch = canned.clone();
        choose_roles(&options.project);
        let server = Server::serve(options).await.unwrap();
        let mut client = Client { addr: server.url.trim_start_matches("http://").trim_end_matches('/').to_string(), token: None };
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        assert_eq!(client.get("/api/skills/search?q=t").await.0, 400);
        let (status, found) = client.get("/api/skills/search?q=tidy").await;
        assert_eq!(status, 200, "{found}");
        assert_eq!(found["hits"][0]["installed"], false);
        assert_eq!(client.post("/api/skills/install", json!({ "repo": "acme/kit", "skill": "../x" })).await.0, 400);
        let (status, skill) = client.post("/api/skills/install", json!({ "repo": "acme/kit", "skill": "tidy-css" })).await;
        assert_eq!(status, 200, "{skill}");
        assert_eq!((skill["name"].as_str(), skill["enabled"].as_bool()), (Some("tidy-css"), Some(true)));
        assert_eq!(client.get("/api/skills/search?q=tidy").await.1["hits"][0]["installed"], true);
        let (_, listed) = client.get("/api/skills").await;
        let stored: Vec<&Value> = listed["skills"].as_array().unwrap().iter().filter(|s| s["place"] == "store").collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["description"], "Keep stylesheets ordered.");

        assert_eq!(client.post("/api/skills/tidy-css/enable", json!({ "enabled": false })).await.1["enabled"], false);
        assert_eq!(client.get("/api/skills/updates").await.1["updates"], json!({}));
        crate::skills::tests::canned_repo(&canned, "v2", "---\nname: tidy-css\ndescription: Keep stylesheets ordered, v2.\n---\n");
        assert_eq!(client.get("/api/skills/updates").await.1["updates"]["tidy-css"], "v2");
        let (status, updated) = client.post("/api/skills/tidy-css/update", json!({})).await;
        assert_eq!(status, 200, "{updated}");
        assert_eq!(updated["description"], "Keep stylesheets ordered, v2.");
        assert_eq!(updated["enabled"], false, "an update keeps the switch where it was");
        assert_eq!(client.post("/api/skills/tidy-css/remove", json!({})).await.0, 200);
        assert_eq!(client.post("/api/skills/tidy-css/remove", json!({})).await.0, 404);
        let (_, left) = client.get("/api/skills").await;
        assert!(!left["skills"].as_array().unwrap().iter().any(|s| s["place"] == "store"), "{left}");
    }

    #[tokio::test]
    async fn providers_install_and_sign_in_through_jobs_that_run_only_listed_steps() {
        use tm_harness::setup::Step;
        let tmp = seeded("setup");
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        let sh = |label: &str, script: &str, terminal: bool| Step {
            label: label.into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            terminal,
        };
        let login = sh("Signing in", "echo 'Visit https://login.example.com/activate'; echo 'Enter code QRST-4321'; read a; echo welcome $a", true);
        let install = sh("Installing", "echo fetched; echo installed", false);
        options.setup_planner = Some(Arc::new(move |target, action| match (target, action) {
            (crate::jobs::Target::Provider("codex"), tm_harness::setup::Action::Login) => Some(vec![login.clone()]),
            (crate::jobs::Target::Provider("codex"), tm_harness::setup::Action::Install) => Some(vec![install.clone()]),
            _ => None,
        }));
        choose_roles(&options.project);
        let server = Server::serve(options).await.unwrap();
        let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
        let mut client = Client { addr, token: None };
        assert_eq!(client.get("/api/setup").await.0, 401);
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // Only known providers, runtimes and actions; a request never carries a command.
        assert_eq!(client.post("/api/setup/providers/nope/install", json!({})).await.0, 404);
        assert_eq!(client.post("/api/setup/providers/codex/exec", json!({ "command": "rm -rf ~" })).await.0, 404);
        assert_eq!(client.post("/api/setup/runtimes/perl/install", json!({})).await.0, 404);
        assert_eq!(client.post("/api/setup/providers/claude/update", json!({})).await.0, 409);

        let (status, job) = client.post("/api/setup/providers/codex/login", json!({})).await;
        assert_eq!(status, 202, "{job}");
        let id = job["id"].as_str().unwrap().to_string();
        assert_eq!(client.post("/api/setup/providers/codex/login", json!({})).await.0, 409);
        let mut shown = Value::Null;
        for _ in 0..200 {
            shown = client.get(&format!("/api/setup/jobs/{id}")).await.1;
            if shown["prompt"]["code"].is_string() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(shown["prompt"]["code"], "QRST-4321", "{shown}");
        assert_eq!(shown["prompt"]["url"], "https://login.example.com/activate");
        assert_eq!(shown["accepts_input"], true);
        assert_eq!(client.post(&format!("/api/setup/jobs/{id}/input"), json!({ "text": "a\u{3}b" })).await.0, 400);
        assert_eq!(client.post(&format!("/api/setup/jobs/{id}/input"), json!({ "key": "f12" })).await.0, 400);
        assert_eq!(client.post(&format!("/api/setup/jobs/{id}/input"), json!({ "text": "sam", "key": "enter" })).await.0, 200);
        let (_, streamed) = client.text(&format!("/api/setup/jobs/{id}/stream?token={}", client.token.clone().unwrap())).await;
        assert!(streamed.contains("event: job"), "{streamed}");
        assert!(streamed.contains("welcome sam"), "{streamed}");
        let done = client.get(&format!("/api/setup/jobs/{id}")).await.1;
        assert_eq!(done["state"], "done", "{done}");

        let (status, job) = client.post("/api/setup/providers/codex/install", json!({})).await;
        assert_eq!(status, 202, "{job}");
        let id = job["id"].as_str().unwrap();
        assert_eq!(client.post(&format!("/api/setup/jobs/{id}/input"), json!({ "text": "x" })).await.0, 409);
        let (_, overview) = client.get("/api/setup").await;
        assert_eq!(
            overview["providers"].as_array().unwrap().len(),
            tm_harness::HARNESSES.len() + tm_harness::LOCAL_PROVIDERS.len()
        );
        assert_eq!(overview["runtimes"].as_array().unwrap().len(), 3);
        assert!(overview["jobs"].as_array().unwrap().iter().any(|j| j["target"] == "codex"));
    }

    #[tokio::test]
    async fn a_device_pairs_starts_a_run_approves_it_and_reads_what_it_cost() {
        let tmp = seeded("api");
        LocalStore::open(tmp.0.join(".taskmaster/dictionary"))
            .unwrap()
            .publish("greet", EntryKind::Hint, "greeting", "export const G = 1;\n", "next")
            .unwrap();
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;

        assert_eq!(client.get("/api/health").await.0, 200);
        assert_eq!(client.get("/api/runs").await.0, 401);
        assert_eq!(client.post("/api/pair", json!({ "code": "WRONG" })).await.0, 401);
        let (status, paired) = client.post("/api/pair", json!({ "code": code })).await;
        assert_eq!(status, 200, "{paired}");
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        assert_eq!(client.get("/api/runs").await.1["runs"], json!([]));

        // Nothing is built until the plan is approved.
        let planned = serde_json::to_value(plan(&[("a", &["greet"]), ("b", &["greet"])])).unwrap();
        // Forget every choice: an empty name removes it.
        let forget = json!({ "worker": "", "mid": "", "master": "", "reviewer": "", "verifier": "" });
        assert_eq!(client.post("/api/settings", json!({ "roles": forget })).await.0, 200);
        // Nobody has chosen a provider now, so a run that names none is refused, and says which roles.
        let (_, defaults) = client.get("/api/settings").await;
        assert_eq!(defaults["roles"], json!({}));
        assert!(defaults["machine"]["max_parallel"].as_u64().unwrap() >= 1);
        let (status, refused) = client.post("/api/runs", json!({ "id": "web", "plan": planned })).await;
        assert_eq!(status, 400, "{refused}");
        assert!(refused["error"].as_str().unwrap().contains("choose a provider"), "{refused}");

        let every = json!({ "worker": "grok", "mid": "grok", "master": "grok", "reviewer": "grok", "verifier": "grok" });
        let (status, made) = client.post("/api/runs", json!({ "id": "web", "plan": planned, "parallel": 2, "roles": every })).await;
        assert_eq!(status, 202, "{made}");
        let waiting = client.settled("web", "awaiting_approval").await;
        assert_eq!(waiting["plan"]["pages"].as_array().unwrap().len(), 2);
        assert_eq!(waiting["roles"]["worker"], "grok");

        // Saved choices are kept in the settings file and apply to runs that name no roles.
        assert_eq!(client.post("/api/settings", json!({ "roles": { "worker": "nope" } })).await.0, 400);
        assert_eq!(client.post("/api/settings", json!({ "roles": every, "models": {} })).await.0, 200);
        let (status, saved) = client.post("/api/settings", json!({ "roles": { "worker": "claude" }, "models": { "worker": null } })).await;
        assert_eq!(status, 200, "{saved}");
        assert_eq!((saved["roles"]["worker"].as_str(), saved["roles"]["master"].as_str(), saved["models"]["worker"].as_str()), (Some("claude"), Some("grok"), None));
        let config: Value = serde_json::from_str(&std::fs::read_to_string(tmp.0.join(".taskmaster/config.json")).unwrap()).unwrap();
        assert_eq!(config["roles"]["worker"], "claude");
        assert_eq!(client.get("/api/settings").await.1["roles"]["worker"], "claude");
        assert_eq!(crate::settings::Settings::load(&tmp.0).unwrap().roles.worker, "claude");
        let (status, made) = client.post("/api/runs", json!({ "id": "web2", "plan": planned })).await;
        assert_eq!(status, 202, "{made}");
        assert_eq!(client.settled("web2", "awaiting_approval").await["roles"]["worker"], "claude");
        let (_, put_back) = client.post("/api/settings", json!({ "roles": { "worker": "grok", "mid": "grok", "master": "grok", "reviewer": "grok", "verifier": "grok" }, "models": {} })).await;
        assert_eq!(put_back["roles"]["worker"], "grok");
        assert!(!tmp.0.join("app/a/page.ts").exists());
        assert_eq!(client.post("/api/runs", json!({ "id": "web", "plan": planned })).await.0, 409);
        assert_eq!(client.post("/api/runs", json!({ "id": "../x", "plan": planned })).await.0, 400);
        assert_eq!(client.post("/api/runs", json!({ "id": "empty" })).await.0, 400);

        assert_eq!(client.post("/api/runs/web/approve", json!({})).await.0, 202);
        let done = client.settled("web", "done").await;
        assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
        assert!(done["pages"].as_array().unwrap().iter().all(|page| page["state"] == "passed"));
        assert_eq!(done["cancelled"], false);
        assert_eq!(done["estimate"]["tokens"], 2 * 30_000);
        let calls = done["spent"]["calls"].as_u64().unwrap();
        assert!(calls >= 2 && done["spent"]["tokens"] == calls * 120, "{done}");
        assert_eq!(client.post("/api/runs/web/approve", json!({})).await.0, 409);
        assert_eq!(client.post("/api/runs/web/cancel", json!({})).await.0, 409);

        // The run never reviewed itself; review is asked for afterwards, once, for the whole run.
        let (_, reviews) = client.get("/api/reviews").await;
        assert!(reviews["reviews"].as_array().unwrap().is_empty());
        assert_eq!(client.post("/api/runs/nope/review", json!({})).await.0, 404);
        let (status, made) = client.post("/api/runs/web/review", json!({})).await;
        assert_eq!(status, 202, "{made}");
        let review_id = made["id"].as_str().unwrap().to_string();
        let mut job = Value::Null;
        for _ in 0..400 {
            job = client.get(&format!("/api/reviews/{review_id}")).await.1;
            if job["status"] != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(job["status"], "done", "{job}");
        assert_eq!(job["run"], "web");

        let (_, ledger) = client.get("/api/runs/web/ledger").await;
        assert_eq!(ledger["entries"].as_array().unwrap().len() as u64, calls);
        assert!(ledger["totals"]["by_role"]["worker"]["calls"].as_u64().unwrap() >= 2);
        let (_, all) = client.get("/api/runs/web/events").await;
        let (_, later) = client.get("/api/runs/web/events?after=2").await;
        let total = all["next"].as_u64().unwrap() as usize;
        assert_eq!(later["events"].as_array().unwrap().len(), total - 2);
        let (_, attempts) = client.get("/api/runs/web/attempts/a").await;
        assert_eq!(attempts["attempts"][0]["outcome"], "merged", "{attempts}");
        assert_eq!(client.get("/api/runs/web/screens").await.1, json!({ "pages": [] }));
        assert_eq!(client.get("/api/runs/web/screens/a").await.0, 404);
        assert_eq!(client.get("/api/runs/web/attempts/..").await.0, 404);
        let (_, changes) = client.get("/api/runs/web/changes").await;
        assert!(changes["changes"].as_array().unwrap().iter().any(|change| change["kind"] == "page_built"));

        // The stream replays the log and stops once nothing is driving the run.
        let token = client.token.clone().unwrap();
        assert_eq!(client.text("/api/runs/web/stream").await.0, 401);
        let (status, feed) = client.text(&format!("/api/runs/web/stream?token={token}")).await;
        assert_eq!(status, 200);
        assert_eq!(feed.matches("event: event").count(), total, "{feed}");
        assert!(feed.contains("id: 1\n") && feed.contains("plan_ready"), "{feed}");
        assert!(feed.contains("event: idle") && feed.contains("{\"phase\":\"done\"}"), "{feed}");
        let (_, rest) = client.text(&format!("/api/runs/web/stream?token={token}&after={total}")).await;
        assert!(!rest.contains("event: event") && rest.contains("event: idle"), "{rest}");

        let (_, found) = client.get("/api/dictionary?q=greet").await;
        assert_eq!(found["entries"][0]["key"], "greet");
        assert_eq!(client.get("/api/dictionary/greet").await.1["content"], "export const G = 1;\n");
        assert_eq!(client.get("/api/dictionary/nope").await.0, 404);
        assert_eq!(client.get("/api/runs/nope").await.0, 404);
        assert_eq!(client.get("/api/errorography").await.0, 200);
        assert_eq!(
            client.get("/api/templates").await.1,
            json!({ "templates": ["next", "vite-react", "landing", "fastapi", "extension"] })
        );
        assert_eq!(client.get("/api/providers?harness=nope").await.0, 400);
        assert_eq!(
            client
                .post("/api/setup/providers/nope/endpoint", json!({ "base_url": "http://127.0.0.1:11434/v1" }))
                .await
                .0,
            404
        );
        assert_eq!(
            client
                .post("/api/setup/providers/openrouter/endpoint", json!({ "base_url": "ftp://invalid" }))
                .await
                .0,
            400
        );
        let (status, local) = client.get("/api/setup/local-llms").await;
        assert_eq!(status, 200, "{local}");
        assert!(local["endpoints"].is_array() && local["active_base_url"].is_string(), "{local}");

        let (status, presets) = client.get("/api/mcp/presets").await;
        assert_eq!(status, 200, "{presets}");
        assert!(presets["presets"].as_array().unwrap().len() >= 12);
        assert_eq!(client.get("/api/mcp/elicitations").await.0, 200);
        let (status, cimd) = client.get("/api/mcp/oauth/client-metadata.json").await;
        assert_eq!(status, 200, "{cimd}");
        assert_eq!(cimd["client_name"], "Taskmaster Studio");
        let (status, installed) = client.post("/api/mcp/preset", json!({ "preset_id": "context7" })).await;
        assert_eq!(status, 200, "{installed}");
        assert_eq!(installed["installed"][0]["name"], "context7");

        let (status, rules) = client.get("/api/rules").await;
        assert_eq!(status, 200, "{rules}");
        assert!(rules["files"].as_array().unwrap().len() >= 4);
        let (status, pack) = client.get("/api/rules/context-pack").await;
        assert_eq!(status, 200, "{pack}");
        assert!(pack["estimated_tokens"].as_u64().is_some());

        let (status, otel) = client.get("/api/runs/web/otel").await;
        assert_eq!(status, 200, "{otel}");
        assert!(otel["resourceSpans"].is_array());
        let (status, watch) = client.post("/api/runs/web/pr/watch", json!({ "enabled": true })).await;
        assert_eq!(status, 200, "{watch}");
        assert_eq!(watch["watch"]["enabled"], true);
    }

    #[tokio::test]
    async fn a_follow_up_note_produces_a_master_step_before_any_worker_step() {
        let tmp = repo("api-agents");
        // The first attempt writes outside its files and fails; the repair passes.
        let world = World::new(Mode::Outside);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        assert_eq!(client.post("/api/runs", json!({ "id": "talk", "plan": planned })).await.0, 202);
        client.settled("talk", "awaiting_approval").await;
        // A gutter comment is fix text for that page's next repair; it adds no phase.
        let (status, note) = client.post("/api/runs/talk/notes", json!({ "to": "page:a", "text": "keep the header" })).await;
        assert_eq!(status, 200, "{note}");
        assert_eq!(client.post("/api/runs/talk/notes", json!({ "to": "page:../x", "text": "x" })).await.0, 400);
        let gone = client.post("/api/runs/talk/notes", json!({ "to": "master", "text": "drop me" })).await.1;
        assert_eq!(client.post(&format!("/api/runs/talk/notes/{}", gone["id"].as_str().unwrap()), json!({})).await.0, 200);
        assert_eq!(client.get("/api/runs/talk/notes").await.1["notes"].as_array().unwrap().len(), 1);

        assert_eq!(client.post("/api/runs/talk/approve", json!({ "note": "use tabs" })).await.0, 202);
        client.settled("talk", "done").await;
        let briefs = world.calls.lock().unwrap().clone();
        let builds: Vec<&String> = briefs.iter().filter(|brief| brief.contains("Build page `a`")).collect();
        assert!(builds.len() >= 2, "{builds:?}");
        assert!(!builds[0].contains("keep the header") && builds[0].contains("use tabs"), "{}", builds[0]);
        assert!(builds[1].contains("keep the header") && builds[1].contains("use tabs"), "{}", builds[1]);
        let master_note = briefs.iter().position(|brief| brief.contains("Read these notes and decide")).expect("the master reads the note");
        let first_worker = briefs.iter().position(|brief| brief.contains("Build page `a`")).expect("a worker builds");
        assert!(master_note < first_worker, "a follow-up note produces a master step before any worker step");
        assert_eq!(builds.iter().filter(|brief| brief.contains("keep the header")).count(), 1);
        let (_, notes) = client.get("/api/runs/talk/notes").await;
        assert!(notes["notes"].as_array().unwrap().iter().all(|note| note["delivered"] == true), "{notes}");

        let (_, said) = client.get("/api/runs/talk/agents").await;
        let entries = said["entries"].as_array().unwrap();
        assert_eq!(said["next"].as_u64().unwrap() as usize, entries.len());
        let of = |kind: &str| entries.iter().filter(|e| e["kind"] == kind && e["agent"]["id"] == "page:a").count();
        assert!(of("start") >= 2 && of("end") >= 2 && of("text") >= 2 && of("thought") >= 2, "{said}");
        let call = entries.iter().find(|e| e["kind"] == "tool_call").unwrap();
        assert_eq!((call["name"].as_str(), call["target"].as_str()), (Some("Write"), Some("app/a/page.ts")));
        let output = entries.iter().find(|e| e["kind"] == "output" && e["id"] == "t1").unwrap();
        assert_eq!(output["text"].as_str(), Some("recorded-tool-result"));
        assert!(output["diff"].as_str().unwrap_or("").contains("+++ b/app/a/page.ts"));
        assert!(!briefs.iter().any(|brief| brief.contains("recorded-tool-result")), "a tool result stays out of the answer");
        assert!(entries.iter().any(|e| e["kind"] == "permission" && e["allowed"] == true));
        let end = entries.iter().find(|e| e["kind"] == "end").unwrap();
        assert_eq!(end["usage"]["input"], 100);
        let master_step = entries.iter().position(|e| e["kind"] == "start" && e["agent"]["id"] == "master").expect("master step");
        let worker_step = entries.iter().position(|e| e["kind"] == "start" && e["agent"]["id"] == "page:a").expect("worker step");
        assert!(master_step < worker_step, "the master step is recorded before any worker step");
        let start = entries.iter().find(|e| e["kind"] == "start" && e["agent"]["id"] == "page:a").unwrap();
        assert_eq!(start["agent"]["owned_glob"], "app/a/**");
        assert_eq!(start["agent"]["role"], "worker");
        assert!(start["agent"]["worktree"].as_str().unwrap().contains("page-a"), "{start}");
        // The answer kept only the text: thoughts never reached a brief or the plan.
        let (_, later) = client.get(&format!("/api/runs/talk/agents?after={}", entries.len() - 1)).await;
        assert_eq!(later["entries"].as_array().unwrap().len(), 1);

        let token = client.token.clone().unwrap();
        let (_, feed) = client.text(&format!("/api/runs/talk/stream?token={token}")).await;
        assert_eq!(feed.matches("event: agent").count(), entries.len(), "{feed}");
        let (_, rest) = client.text(&format!("/api/runs/talk/stream?token={token}&agents_after={}", entries.len())).await;
        assert!(!rest.contains("event: agent"), "{rest}");

        // A note after the run has finished, in Code mode, starts a new master turn, then a worker.
        let before = world.calls.lock().unwrap().len();
        let (status, noted) = client.post("/api/runs/talk/notes", json!({ "to": "master", "text": "rename the title", "mode": "code" })).await;
        assert_eq!(status, 200, "{noted}");
        client.settled("talk", "done").await;
        let briefs = world.calls.lock().unwrap().clone();
        let later = &briefs[before..];
        let master = later.iter().position(|brief| brief.contains("Read these notes") && brief.contains("rename the title")).expect("the master reads the finished-run note");
        let worker = later.iter().position(|brief| brief.contains("Build page `a`")).expect("a worker follows the master");
        assert!(master < worker, "the master turn comes before the worker: {later:?}");
        assert!(later[worker].contains("rename the title"), "the worker follows the master's decision: {}", later[worker]);
        let (_, notes) = client.get("/api/runs/talk/notes").await;
        assert!(notes["notes"].as_array().unwrap().iter().all(|note| note["delivered"] == true), "{notes}");

        // In Agent mode the next note is one agent's task: no master turn, no page rebuilt.
        assert_eq!(client.post("/api/runs/talk/notes", json!({ "to": "master", "text": "x", "mode": "nope" })).await.0, 400);
        let before = world.calls.lock().unwrap().len();
        let (status, noted) = client.post("/api/runs/talk/notes", json!({ "to": "master", "text": "the preview is blank: add the dev script", "mode": "agent" })).await;
        assert_eq!(status, 200, "{noted}");
        client.settled("talk", "done").await;
        let briefs = world.calls.lock().unwrap().clone();
        let later = &briefs[before..];
        assert!(!later.iter().any(|brief| brief.contains("Read these notes")), "no master turn: {later:?}");
        assert!(!later.iter().any(|brief| brief.contains("Build page `a`")), "page a is not rebuilt: {later:?}");
        let agent = later.iter().find(|brief| brief.contains("agent-3")).expect("one agent takes the note");
        assert!(agent.contains("add the dev script") && agent.contains("only agent"), "{agent}");
        let (_, run) = client.get("/api/runs/talk").await;
        assert_eq!(run["plan"]["pages"][0]["owned_glob"], "**", "{run}");
        let (_, said) = client.get("/api/runs/talk/agents").await;
        let turns: Vec<&Value> = said["entries"].as_array().unwrap().iter().filter(|e| e["kind"] == "turn").collect();
        assert_eq!(turns.len(), 2, "each follow-up opens a turn in the transcript");
        assert_eq!((turns[0]["mode"].as_str(), turns[0]["turn"].as_u64()), (Some("code"), Some(2)));
        assert_eq!((turns[1]["mode"].as_str(), turns[1]["turn"].as_u64()), (Some("agent"), Some(3)));
        assert_eq!(turns[1]["text"], "the preview is blank: add the dev script");
        assert_eq!(turns[1]["agent"]["id"], "person");
    }

    /// Poll a run until its goal has settled (`met` or `stopped`) and the run is idle.
    async fn goal_settled(client: &Client, id: &str) -> Value {
        for _ in 0..800 {
            let (_, run) = client.get(&format!("/api/runs/{id}")).await;
            let state = run["goal"]["state"].as_str().unwrap_or("");
            if matches!(state, "met" | "stopped") && run["active"] == false {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the goal of {id} never settled: {}", client.get(&format!("/api/runs/{id}")).await.1);
    }

    #[tokio::test]
    async fn a_goal_keeps_a_run_going_until_it_holds_and_stops_at_its_cap() {
        let tmp = repo("api-goal");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();

        // The first turn builds page a; only the second turn's agent writes the file the goal
        // looks for, so the goal fails once, then holds.
        let goal = "`test -f app/agent-2/page.ts` passes";
        let (status, made) = client.post("/api/runs", json!({ "id": "goal", "plan": planned, "yes": true, "goal": goal, "goal_max_turns": 3 })).await;
        assert_eq!(status, 202, "{made}");
        let run = goal_settled(&client, "goal").await;
        assert_eq!(run["goal"]["state"], "met", "{run}");
        assert_eq!(run["goal"]["attempts"], 2);
        assert_eq!(run["goal"]["condition"], goal);
        let briefs = world.calls.lock().unwrap().clone();
        let fixer = briefs.iter().find(|brief| brief.contains("agent-2")).expect("an unmet goal starts an Agent turn");
        assert!(fixer.contains("Goal not yet met (attempt 1)") && fixer.contains("test -f app/agent-2/page.ts"), "{fixer}");
        assert!(!briefs.iter().any(|brief| brief.contains("agent-3")), "a met goal starts no further turn");
        let (_, said) = client.get("/api/runs/goal/agents").await;
        let checks: Vec<&Value> = said["entries"].as_array().unwrap().iter().filter(|e| e["kind"] == "goal").collect();
        assert_eq!(checks.len(), 2, "each check is a daemon line");
        assert_eq!((checks[0]["ok"].as_bool(), checks[1]["ok"].as_bool()), (Some(false), Some(true)));
        assert_eq!(checks[1]["agent"]["id"], "runtime");

        // A goal that never holds stops at its cap: two checks, one extra turn.
        let planned = serde_json::to_value(plan(&[("b", &[])])).unwrap();
        let (status, _) = client
            .post("/api/runs", json!({ "id": "never", "prompt": null, "plan": planned, "yes": true, "goal": "`test -f never.txt`", "goal_max_turns": 2 }))
            .await;
        assert_eq!(status, 202);
        let run = goal_settled(&client, "never").await;
        assert_eq!((run["goal"]["state"].as_str(), run["goal"]["attempts"].as_u64()), (Some("stopped"), Some(2)), "{run}");
        let (_, said) = client.get("/api/runs/never/agents").await;
        let turns = said["entries"].as_array().unwrap().iter().filter(|e| e["kind"] == "turn").count();
        assert_eq!(turns, 1, "the cap stops the goal after one extra turn");

        // A /goal line on the prompt is the same as the field, and leaves the prompt.
        let (spec_prompt, spec) = crate::goals::extract_goal("/goal the preview opens\nMake the hero bigger");
        assert_eq!((spec_prompt.as_str(), spec.map(|g| g.condition)), ("Make the hero bigger", Some("the preview opens".to_string())));
    }

    #[tokio::test]
    async fn a_word_an_agent_said_finds_its_run_and_the_entry() {
        let tmp = repo("api-search-runs");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "said", "plan": planned, "yes": true })).await;
        client.settled("said", "done").await;
        assert!(
            read(&run_directory(&tmp.0, "said").join("plan.json")).contains("\"a\""),
            "a supplied plan is written to plan.json, not only request.json"
        );

        // Every fake agent thinks out loud before it answers: "thinking". Typed as a prefix.
        let (status, found) = client.get("/api/search/runs?q=thinki").await;
        assert_eq!(status, 200, "{found}");
        let hits = found["hits"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.len() <= 3, "at most three hits from one run: {found}");
        let hit = &hits[0];
        assert_eq!(hit["run"], "said");
        assert_eq!(hit["kind"], "thought", "{found}");
        assert!(hit["agent"].as_str().is_some_and(|a| !a.is_empty()), "{hit}");
        assert_eq!(hit["snippet"], "thinking");
        // The entry index is the transcript's own: the run view opens at it.
        let (_, entry) = client.get(&format!("/api/runs/said/agents/{}", hit["entry"])).await;
        assert_eq!(entry["entry"]["kind"], "thought", "{entry}");
        assert_eq!(entry["entry"]["agent"]["id"], hit["agent"], "{entry}");
        assert_eq!(client.get("/api/search/runs?q=zzqqxx").await.1["hits"], json!([]));
        assert_eq!(client.get("/api/search/runs?q=a").await.1["hits"], json!([]), "too short to search");
    }

    /// Poll a run until its flags say `settled` is `want`.
    async fn flags_settle(client: &Client, id: &str, want: bool) -> Value {
        for _ in 0..400 {
            let (_, run) = client.get(&format!("/api/runs/{id}")).await;
            if run["active"] == false && run["flags"]["settled"].as_bool().unwrap_or(false) == want {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("run {id} never had settled = {want}: {}", client.get(&format!("/api/runs/{id}")).await.1);
    }

    #[tokio::test]
    async fn a_merged_run_settles_itself_unless_set_to_never_and_flags_live_on_the_daemon() {
        let tmp = seeded("api-settle");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        // Settle merged runs at once, for the test; the default waits an hour.
        assert_eq!(client.post("/api/settings", json!({ "settle_after_merge_mins": 0 })).await.0, 200);
        assert_eq!(client.get("/api/settings").await.1["settle"], json!({ "after_merge_mins": 0, "idle_days": 7 }));

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "merged", "plan": planned, "yes": true })).await;
        let run = flags_settle(&client, "merged", true).await;
        assert_eq!(run["merged"], true);
        assert_eq!((run["flags"]["settled_by"].as_str(), run["flags"]["settled_reason"].as_str()), (Some("taskmaster"), Some("merged")));
        // The run list carries the same flags, so every device groups it the same way.
        let listed = client.get("/api/runs").await.1;
        let row = listed["runs"].as_array().unwrap().iter().find(|r| r["id"] == "merged").unwrap().clone();
        assert_eq!(row["flags"]["settled"], true, "{row}");

        // A run set to Never before it finishes stays out of Settled.
        let planned = serde_json::to_value(plan(&[("b", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "kept", "plan": planned })).await;
        for _ in 0..400 {
            if client.get("/api/runs/kept").await.1["phase"] == "awaiting_approval" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (status, set) = client.post("/api/runs/kept/flags", json!({ "never_settle": true, "pinned": true })).await;
        assert_eq!(status, 200, "{set}");
        assert_eq!(client.post("/api/runs/kept/approve", json!({})).await.0, 202);
        let kept = client.settled("kept", "done").await;
        assert_eq!(kept["merged"], true);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let kept = client.get("/api/runs/kept").await.1;
        assert_eq!(kept["flags"], json!({ "pinned": true, "never_settle": true }), "{kept}");

        // Settling by hand removes the run's leftover worktrees; unsettling clears who and why.
        let leftover = crate::git::worktree_dir(&tmp.0, "kept", "leftover");
        git(&tmp.0, &["worktree", "add", "--detach", leftover.to_str().unwrap(), "HEAD"]);
        assert!(leftover.is_dir());
        let (_, set) = client.post("/api/runs/kept/flags", json!({ "settled": true })).await;
        assert_eq!((set["flags"]["settled"].as_bool(), set["flags"]["settled_by"].as_str()), (Some(true), Some("you")));
        assert!(!leftover.exists(), "the leftover worktree is removed");
        assert!(!git_out(&tmp.0, &["worktree", "list"]).contains("leftover"));
        let (_, set) = client.post("/api/runs/kept/flags", json!({ "settled": false, "archived": true })).await;
        assert_eq!(set["flags"], json!({ "pinned": true, "archived": true, "never_settle": true }));
        assert_eq!(client.post("/api/runs/nope/flags", json!({ "pinned": true })).await.0, 404);
    }

    #[tokio::test]
    async fn labs_suggests_the_next_message_after_a_turn_and_a_new_turn_clears_it() {
        let tmp = seeded("api-suggest");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let asked = |world: &Arc<World>| world.calls.lock().unwrap().iter().filter(|b| b.contains("Suggest the one message")).count();

        // Off by default: no call, no suggestion.
        assert_eq!(client.get("/api/settings").await.1["labs"]["suggest_next"], false);
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "quiet", "plan": planned, "yes": true })).await;
        client.settled("quiet", "done").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(asked(&world), 0);
        assert!(client.get("/api/runs/quiet").await.1["suggestion"].is_null());

        // On: one call after the turn, billed, and the reply cleaned of its quotes.
        assert_eq!(client.post("/api/settings", json!({ "labs_suggest_next": true })).await.0, 200);
        let planned = serde_json::to_value(plan(&[("b", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "said", "plan": planned, "yes": true })).await;
        client.settled("said", "done").await;
        let mut run = Value::Null;
        for _ in 0..200 {
            run = client.get("/api/runs/said").await.1;
            if !run["suggestion"].is_null() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(run["suggestion"]["text"], "Add a test for the empty cart.", "{run}");
        assert_eq!(asked(&world), 1);
        let ledger = client.get("/api/runs/said/ledger").await.1;
        assert!(ledger.to_string().contains("\"agent\":\"suggest\""), "the call is billed: {ledger}");

        // A new turn drops it as it starts, and the end of that turn asks again.
        client.post("/api/runs/said/notes", json!({ "to": "master", "text": "rename the title", "mode": "agent" })).await;
        for _ in 0..400 {
            let run = client.get("/api/runs/said").await.1;
            if run["active"] == false && asked(&world) == 2 && !run["suggestion"].is_null() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(asked(&world), 2, "one call per finished turn");
        let briefs = world.calls.lock().unwrap().clone();
        let second = briefs.iter().filter(|b| b.contains("Suggest the one message")).nth(1).unwrap();
        assert!(second.contains("They asked: rename the title"), "the follow-up is what was asked: {second}");
    }

    #[tokio::test]
    async fn switching_providers_on_a_finished_run_hands_the_next_agent_a_handoff_once() {
        let tmp = seeded("api-switch");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "sw", "plan": planned, "yes": true })).await;
        client.settled("sw", "done").await;

        assert_eq!(client.post("/api/runs/sw/roles", json!({ "roles": { "boss": "codex" } })).await.0, 400);
        assert_eq!(client.post("/api/runs/sw/roles", json!({ "roles": { "worker": "nope" } })).await.0, 400);
        assert_eq!(client.post("/api/runs/sw/roles", json!({})).await.0, 400);
        let (status, switched) = client.post("/api/runs/sw/roles", json!({ "roles": { "worker": "codex", "master": "codex" } })).await;
        assert_eq!(status, 200, "{switched}");
        assert_eq!(switched["handoff"]["to"], json!({ "master": "codex", "worker": "codex" }));
        assert_eq!(switched["handoff"]["from"], json!({ "master": "grok", "worker": "grok" }));
        let text = switched["handoff"]["text"].as_str().unwrap();
        assert!(text.contains("worker: grok → codex") && text.contains("Plan:") && text.contains("- a /a owns app/a/**"), "{text}");
        let run = client.get("/api/runs/sw").await.1;
        assert_eq!((run["roles"]["worker"].as_str(), run["roles"]["reviewer"].as_str()), (Some("codex"), Some("grok")));
        // The switch is a daemon line in the run's history.
        let said = client.get("/api/runs/sw/agents").await.1;
        assert!(said["entries"].as_array().unwrap().iter().any(|e| e["kind"] == "switch" && e["agent"]["id"] == "runtime"));

        // The next turn's agent gets the handoff; the turn after does not.
        let before = world.calls.lock().unwrap().len();
        client.post("/api/runs/sw/notes", json!({ "to": "master", "text": "add a footer", "mode": "agent" })).await;
        for _ in 0..400 {
            if world.calls.lock().unwrap()[before..].iter().any(|b| b.contains("add a footer")) && client.get("/api/runs/sw").await.1["active"] == false {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let briefs = world.calls.lock().unwrap().clone();
        let agent = briefs[before..].iter().find(|b| b.contains("add a footer")).expect("the agent took the note");
        assert!(agent.contains("Handoff from the earlier provider") && agent.contains("master: grok → codex"), "{agent}");
        let before = briefs.len();
        client.post("/api/runs/sw/notes", json!({ "to": "master", "text": "and a header", "mode": "agent" })).await;
        for _ in 0..400 {
            if world.calls.lock().unwrap()[before..].iter().any(|b| b.contains("and a header")) && client.get("/api/runs/sw").await.1["active"] == false {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let briefs = world.calls.lock().unwrap().clone();
        let next = briefs[before..].iter().find(|b| b.contains("and a header")).expect("the next agent took the note");
        assert!(!next.contains("Handoff from the earlier provider"), "the handoff is given once");
    }

    #[tokio::test]
    async fn a_race_holds_each_providers_run_and_merges_only_the_one_picked() {
        let tmp = seeded("api-race");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        assert_eq!(client.post("/api/races", json!({ "prompt": "A page", "providers": ["grok"] })).await.0, 400);
        assert_eq!(client.post("/api/races", json!({ "prompt": "A page", "providers": ["grok", "nope"] })).await.0, 400);
        assert_eq!(client.post("/api/races", json!({ "prompt": "", "providers": ["grok", "codex"] })).await.0, 400);
        let (status, made) = client
            .post("/api/races", json!({
                "prompt": "A landing page", "providers": ["grok", "codex"], "mode": "code", "yes": true,
                "attachments": [{ "name": "brief.txt", "mime": "text/plain", "data_base64": "Z28=" }]
            }))
            .await;
        assert_eq!(status, 202, "{made}");
        let race = made["id"].as_str().unwrap().to_string();
        let runs: Vec<String> = made["runs"].as_array().unwrap().iter().map(|e| e["run"].as_str().unwrap().to_string()).collect();
        assert_eq!(runs, vec![format!("{race}-grok"), format!("{race}-codex")]);
        for run in &runs {
            let done = client.settled(run, "done").await;
            assert_eq!(done["merged"], false, "a racing run is held on its branch: {done}");
            assert_eq!(done["race"], race.as_str());
            let files = crate::attachments::list(&tmp.0, run);
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].name, "brief.txt");
            assert_eq!(files[0].bytes, 2);
            let roles = &done["roles"];
            let provider = run.rsplit('-').next().unwrap();
            assert_eq!((roles["master"].as_str(), roles["worker"].as_str()), (Some(provider), Some(provider)));
        }
        let (_, compared) = client.get(&format!("/api/races/{race}")).await;
        let rows = compared["runs"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row["phase"], "done");
            assert!(row["diff"]["files"].as_u64().unwrap() >= 1, "{row}");
            assert!(row["branch"].as_str().unwrap().starts_with("taskmaster/"), "{row}");
        }
        let loser_branch = rows[0]["branch"].as_str().unwrap().to_string();
        assert!(git_out(&tmp.0, &["branch", "--list", &loser_branch]).contains(&loser_branch));

        assert_eq!(client.post(&format!("/api/races/{race}/pick"), json!({ "run": "elsewhere" })).await.0, 400);
        let (status, picked) = client.post(&format!("/api/races/{race}/pick"), json!({ "run": runs[1] })).await;
        assert_eq!(status, 200, "{picked}");
        assert_eq!(picked["race"]["winner"], runs[1].as_str());
        let winner = client.get(&format!("/api/runs/{}", runs[1])).await.1;
        assert_eq!(winner["merged"], true, "{winner}");
        assert!(winner["merge_commit"].as_str().is_some_and(|c| !c.is_empty()));
        let loser = client.get(&format!("/api/runs/{}", runs[0])).await.1;
        assert_eq!(loser["merged"], false);
        assert_eq!((loser["flags"]["archived"].as_bool(), loser["flags"]["settled_reason"].as_str()), (Some(true), Some("another run won the race")));
        assert!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).trim().is_empty(), "both branches are gone");
        assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
        assert_eq!(client.post(&format!("/api/races/{race}/pick"), json!({ "run": runs[0] })).await.0, 409, "a race is decided once");
    }

    #[tokio::test]
    async fn paths_resolve_from_the_project_and_open_in_an_editor() {
        let tmp = repo("api-paths");
        std::fs::create_dir_all(tmp.0.join("src")).unwrap();
        std::fs::write(tmp.0.join("src/main.rs"), "fn main() {}\n").unwrap();
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (_, found) = client.post("/api/paths", json!({ "paths": ["src/main.rs", "src/nope.rs", "/etc/passwd"] })).await;
        let full = tmp.0.real_path().unwrap().join("src/main.rs").display().to_string();
        assert_eq!(found["paths"]["src/main.rs"], full.as_str());
        assert!(found["paths"]["src/nope.rs"].is_null() && found["paths"]["/etc/passwd"].is_null(), "{found}");
        let (status, preview) = client.get("/api/file?path=src/main.rs").await;
        assert_eq!(status, 200);
        assert_eq!(preview["content"], "fn main() {}\n");
        assert_eq!(client.get("/api/file?path=src/nope.rs").await.0, 404);
        assert_eq!(client.post("/api/open", json!({ "path": "src/nope.rs", "line": 3 })).await.0, 404);
        assert_eq!(client.post("/api/open", json!({ "path": "src/main.rs", "editor": "nope" })).await.0, 400);
        let (_, editors) = client.get("/api/editors").await;
        assert!(editors["editors"].as_array().unwrap().len() >= 21);
        // An editor that is not installed is named, with the full path, for the toast.
        let missing = editors["editors"].as_array().unwrap().iter().find(|e| e["installed"] == false && e["id"] != "files");
        if let Some(missing) = missing {
            let (status, reply) =
                client.post("/api/open", json!({ "path": "src/main.rs", "line": 1, "editor": missing["id"] })).await;
            assert_eq!(status, 424, "{reply}");
            assert_eq!(reply["command"], missing["command"]);
            assert_eq!(reply["path"], full.as_str());
        }
        let (_, files) = client.get("/api/files").await;
        assert!(files["files"].as_array().unwrap().iter().any(|f| f == "src/main.rs"), "{files}");
        let (_, skills) = client.get("/api/skills").await;
        assert!(!skills["skills"].as_array().unwrap().iter().any(|s| s["place"] == "store"), "{skills}");
        let (_, settings) = client.get("/api/settings").await;
        assert_eq!(settings["project"], tmp.0.real_path().unwrap().display().to_string().as_str());
    }

    #[tokio::test]
    async fn a_new_project_is_created_as_a_repository_under_the_workspace() {
        let tmp = repo("api-new-project");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let (_, settings) = client.get("/api/settings").await;
        let workspace = PathBuf::from(settings["workspace"].as_str().unwrap());
        assert_eq!(workspace, tmp.0.parent().unwrap().real_path().unwrap());

        assert_eq!(client.post("/api/projects", json!({ "name": "../escape" })).await.0, 400);
        assert_eq!(client.post("/api/projects", json!({ "name": "bad/name" })).await.0, 400);

        let name = format!("tm-new-{}", std::process::id());
        let dest = workspace.join(&name);
        let bad = json!({ "name": name, "prompt": "Build a store", "mode": "invalid" });
        assert_eq!(client.post("/api/projects", bad).await.0, 400);
        let invalid_file = json!({
            "name": name, "prompt": "Build a store", "attachments": [{ "name": "empty.png", "data_base64": "" }]
        });
        assert_eq!(client.post("/api/projects", invalid_file).await.0, 400);
        assert!(!dest.exists(), "rejected first runs leave the folder available for retry");
        let (_, still) = client.get("/api/settings").await;
        assert_eq!(still["project"], settings["project"]);

        let (status, body) = client.post("/api/projects", json!({ "name": name, "switch": false })).await;
        assert_eq!(status, 200, "{body}");
        let path = PathBuf::from(body["project"].as_str().unwrap());
        assert_eq!(path, dest.real_path().unwrap());
        assert!(path.join(".git").exists());
        assert!(crate::git::has_head(&path));
        let (_, still) = client.get("/api/settings").await;
        assert_eq!(still["project"], tmp.0.real_path().unwrap().display().to_string().as_str());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[tokio::test]
    async fn multi_project_registry_runs_projects_concurrently_without_409_conflict() {
        let tmp_a = repo("api-multi-proj-a");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp_a, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let proj_a = tmp_a.0.real_path().unwrap();
        let proj_a_str = proj_a.display().to_string();

        // Create sibling repo B without switching yet.
        let name_b = format!("tm-multi-b-{}", std::process::id());
        let (st_create, created_b) = client.post("/api/projects", json!({ "name": name_b, "switch": false })).await;
        assert_eq!(st_create, 200, "{created_b}");
        let proj_b = PathBuf::from(created_b["project"].as_str().unwrap());
        let proj_b_str = proj_b.display().to_string();
        choose_roles(&proj_b);

        // Start a run on project A.
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        let (st_a, body_a) = client.post("/api/runs", json!({ "id": "run-a", "plan": planned })).await;
        assert_eq!(st_a, 202, "{body_a}");

        // Immediately switch default project to B — must NOT return 409 even if run-a is still driving.
        let (st_open, opened_b) = client.post("/api/projects/open", json!({ "path": proj_b_str })).await;
        assert_eq!(st_open, 200, "switching project must not 409: {opened_b}");

        // Start a run on project B concurrently.
        let (st_b, body_b) = client.post("/api/runs", json!({ "id": "run-b", "plan": planned })).await;
        assert_eq!(st_b, 202, "{body_b}");

        // Wait for both runs to settle in their own isolated project contexts.
        client.settled("run-b", "awaiting_approval").await;
        for _ in 0..400 {
            let (_, r) = client
                .call_with_headers("GET", "/api/runs/run-a", &[("x-taskmaster-project", &proj_a_str)], None)
                .await;
            if r["phase"] == "awaiting_approval" && r["active"] == false {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // Default project (B) lists only run-b.
        let (st_list_b, runs_b) = client.get("/api/runs").await;
        assert_eq!(st_list_b, 200);
        let ids_b: Vec<&str> = runs_b["runs"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
        assert!(ids_b.contains(&"run-b"), "{runs_b}");
        assert!(!ids_b.contains(&"run-a"), "{runs_b}");

        // Scoped via X-Taskmaster-Project header (A) lists only run-a.
        let (st_list_a, runs_a) = client
            .call_with_headers("GET", "/api/runs", &[("x-taskmaster-project", &proj_a_str)], None)
            .await;
        assert_eq!(st_list_a, 200, "{runs_a}");
        let ids_a: Vec<&str> = runs_a["runs"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
        assert!(ids_a.contains(&"run-a"), "{runs_a}");
        assert!(!ids_a.contains(&"run-b"), "{runs_a}");

        // Scoped via ?project=<name> query parameter also routes to A.
        let proj_a_name = proj_a.file_name().unwrap().to_str().unwrap();
        let (st_qs, runs_qs) = client.get(&format!("/api/runs?project={proj_a_name}")).await;
        assert_eq!(st_qs, 200, "{runs_qs}");
        let ids_qs: Vec<&str> = runs_qs["runs"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
        assert!(ids_qs.contains(&"run-a"), "{runs_qs}");
        assert!(!ids_qs.contains(&"run-b"), "{runs_qs}");

        // Security check: unauthenticated requests with X-Taskmaster-Project still get 401 before path lookup.
        let unauth = Client { addr: client.addr.clone(), token: None };
        let (st_unauth, _) = unauth
            .call_with_headers("GET", "/api/runs", &[("x-taskmaster-project", "/etc")], None)
            .await;
        assert_eq!(st_unauth, 401);

        // Authenticated requests targeting paths outside workspace are rejected.
        let (st_bad, _) = client
            .call_with_headers("GET", "/api/runs", &[("x-taskmaster-project", "/tmp")], None)
            .await;
        assert_eq!(st_bad, 400);

        let _ = std::fs::remove_dir_all(&proj_b);
    }

    #[tokio::test]
    async fn phase2_acp_native_providers_and_models_catalog_routes_respond_safely() {
        let tmp = repo("api-phase2-registries");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // 1. ACP agent registry lists built-in presets (gemini, cursor-agent, kiro, pi, goose).
        let (st_acp, acp_body) = client.get("/api/acp/agents").await;
        assert_eq!(st_acp, 200, "{acp_body}");
        let acp_ids: Vec<&str> = acp_body["agents"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["id"].as_str())
            .collect();
        assert!(acp_ids.contains(&"gemini"), "{acp_body}");
        assert!(acp_ids.contains(&"goose"), "{acp_body}");

        // Reject overriding a built-in harness as a custom ACP agent.
        let (st_bad_acp, _) = client
            .post("/api/acp/agents", json!({ "id": "claude", "binary": "claude" }))
            .await;
        assert_eq!(st_bad_acp, 400);

        // 2. Native Rust agent providers list cloud + local presets and never leak raw keys.
        let (st_np, np_body) = client.get("/api/native-providers").await;
        assert_eq!(st_np, 200, "{np_body}");
        let np_list = np_body["providers"].as_array().unwrap();
        assert!(np_list.iter().any(|p| p["id"] == "ollama" && p["local"] == true), "{np_body}");
        assert!(np_list.iter().any(|p| p["id"] == "anthropic"), "{np_body}");
        for p in np_list {
            assert!(p.get("api_key").is_none(), "raw api_key must never appear in GET response: {p}");
            assert!(p.get("has_key").is_some_and(|v| v.is_boolean()), "{p}");
        }

        // Reject invalid provider id.
        let (st_bad_np, _) = client
            .post("/api/native-providers", json!({ "id": "../bad", "base_url": "http://127.0.0.1:11434" }))
            .await;
        assert_eq!(st_bad_np, 400);

        // 3. models.dev catalog works offline via fallback and supports ?q= and ?provider= filters.
        let (st_cat, cat_body) = client.get("/api/models/catalog?q=claude").await;
        assert_eq!(st_cat, 200, "{cat_body}");
        assert!(cat_body["count"].as_u64().unwrap_or(0) >= 1, "{cat_body}");
        assert!(
            cat_body["models"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["id"].as_str().unwrap_or("").to_ascii_lowercase().contains("claude")
                    || m["name"].as_str().unwrap_or("").to_ascii_lowercase().contains("claude")
                    || m["provider"].as_str().unwrap_or("").to_ascii_lowercase().contains("claude")),
            "{cat_body}"
        );
    }

    #[tokio::test]
    async fn run_changes_exclude_internal_files_and_keep_page_scopes_literal() {
        let tmp = seeded("run-changes");
        let project = &tmp.0;
        let base = crate::git::head(project).unwrap();
        for (name, contents) in [
            (".flow/files/README.md.json", "generated graph\n"),
            (".taskmaster/CHANGES.md", "generated log\n"),
            ("README.md", "mentions .flow/ in real text\n"),
            ("src/[a].ts", "page a\n"),
            ("src/a.ts", "page b\n"),
            ("src/.flow/file", "nested\n"),
            (".taskmaster.toml", "config\n"),
        ] {
            let path = project.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        git(project, &["add", "-A"]);
        git(project, &["commit", "-qm", "build"]);
        let records = Records::files(project);
        records.save_request("visible", &Default::default()).unwrap();
        records.save_meta("visible", &crate::store::Meta {
            parallel: 1, branch: Some("main".into()), base: Some(base.clone()),
            template: None, focused: false, computer_use: None,
        }).unwrap();
        records.save_events("visible", &[
            Event::PlanReady(plan(&[("a", &[]), ("b", &[])])),
            Event::PlanApproved,
            Event::WorkerFinished { page: "a".into(), outcome: tm_core::WorkerOutcome::Passed },
            Event::WorkerFinished { page: "b".into(), outcome: tm_core::WorkerOutcome::Passed },
            Event::VerifyFinished { ok: true, failing: Default::default() },
        ]).unwrap();
        let change = |page: &str, files: &[&str]| tm_core::ChangeEntry {
            at: crate::time::rfc3339_now(), kind: tm_core::ChangeKind::PageBuilt,
            page: Some(page.into()), commit: None, model: None,
            files: files.iter().map(|p| p.to_string()).collect(), keys: vec![], summary: page.into(),
        };
        let original = [
            change("a", &[".flow/files/README.md.json", "src/[a].ts"]),
            change("b", &["src/a.ts", ".taskmaster/CHANGES.md"]),
            change("internal", &[".taskmaster/CHANGES.md"]),
        ];
        records.save_changes("visible", &original).unwrap();
        let (_server, mut client, code) = server(&tmp, &World::new(Mode::Write)).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (_, all) = client.get("/api/runs/visible/diff").await;
        let diff = all["diff"].as_str().unwrap();
        assert_eq!(diff.matches("diff --git ").count(), 5, "{diff}");
        assert!(diff.contains("+mentions .flow/") && diff.contains("+nested") && diff.contains("+config"));
        assert!(!diff.contains("generated"));
        let (_, scoped) = client.get("/api/runs/visible/diff?scope=page&page=a").await;
        let diff = scoped["diff"].as_str().unwrap();
        assert!(diff.contains("+page a") && diff.matches("diff --git ").count() == 1, "{diff}");
        for page in ["internal", "unknown"] {
            let (_, empty) = client.get(&format!("/api/runs/visible/diff?scope=page&page={page}")).await;
            assert_eq!(empty["diff"], "");
        }
        let (_, stats) = client.get("/api/runs/visible/diff-stats").await;
        assert_eq!(stats["total"], json!({ "files": 5, "added": 5, "removed": 1 }));
        assert_eq!(stats["pages"]["a"], json!({ "files": 1, "added": 1, "removed": 0 }));
        assert_eq!(stats["pages"]["b"], stats["pages"]["a"]);
        assert!(stats["pages"]["internal"].is_null());
        let (_, tour) = client.get("/api/runs/visible/tour").await;
        assert_eq!(tour["summary"]["total_files"], 5);
        assert_eq!(tour["summary"]["total_added"], 5);
        let (_, stack) = client.post("/api/runs/visible/pr/stack", json!({ "dry_run": true })).await;
        let layers = stack["layers"].as_array().unwrap();
        assert_eq!(layers.iter().map(|l| l["files"].as_array().unwrap().len()).sum::<usize>(), 5);
        assert_eq!(crate::race::diff_size(project, Some(&base), Some("main")), Some((5, 5, 1)));
        let handoff = crate::handoff::diff_stat(project, &Value::Null, Some(&base), Some("main"));
        assert!(handoff.contains("README.md") && !handoff.contains("README.md.json") && !handoff.contains(".taskmaster/"));

        let (_, changes) = client.get("/api/runs/visible/changes").await;
        assert_eq!(changes["changes"].as_array().unwrap().len(), 2);
        assert_eq!(changes["changes"][0]["files"], json!(["src/[a].ts"]));
        assert_eq!(changes["changes"][1]["files"], json!(["src/a.ts"]));
        let (_, bundle) = client.get("/api/runs/visible/bundle").await;
        assert_eq!(bundle["changes"], changes["changes"]);
        let (_, run) = client.get("/api/runs/visible").await;
        assert_eq!(run["report"]["files"], json!(["src/[a].ts", "src/a.ts"]));
        assert_eq!(records.changes("visible").unwrap(), original);
    }

    #[tokio::test]
    async fn phase3_review_tour_inline_save_stacked_prs_and_git_workbench_roundtrip() {
        let tmp = repo("api-phase3-workbench");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // 1. Inline file save enforces security boundaries.
        let (st_env, _) = client.post("/api/file", json!({ "path": ".env", "content": "A=1\n" })).await;
        assert_eq!(st_env, 403);
        let (st_esc, _) = client.post("/api/file", json!({ "path": "../escape.txt", "content": "x" })).await;
        assert_eq!(st_esc, 400);
        let (st_ok, saved) = client
            .post("/api/file", json!({ "path": "src/main.rs", "content": "fn main() { println!(\"v1\"); }\n" }))
            .await;
        assert_eq!(st_ok, 200, "{saved}");

        // 2. Git Workbench HTTP roundtrip: status -> initial commit -> create branch -> stage -> commit -> stash.
        let (st_status, status_body) = client.get("/api/git/status").await;
        assert_eq!(st_status, 200, "{status_body}");
        let orig_branch = status_body["branch"].as_str().unwrap_or("main").to_string();
        assert!(
            status_body["unstaged"].as_array().unwrap().len()
                + status_body["untracked"].as_array().unwrap().len()
                >= 1,
            "{status_body}"
        );
        // Commit initial file on orig_branch so orig_branch exists as a real ref before branching.
        assert_eq!(client.post("/api/git/stage", json!({ "all": true })).await.0, 200);
        assert_eq!(client.post("/api/git/commit", json!({ "message": "initial commit" })).await.0, 200);

        let (st_co, co_body) = client
            .post("/api/git/checkout", json!({ "branch": "feat/p3", "create": true }))
            .await;
        assert_eq!(st_co, 200, "{co_body}");
        assert_eq!(co_body["status"]["branch"], "feat/p3");

        let _ = client
            .post("/api/file", json!({ "path": "src/main.rs", "content": "fn main() { println!(\"v2\"); }\n" }))
            .await;
        let (st_stage, staged_body) = client
            .post("/api/git/stage", json!({ "paths": ["src/main.rs"] }))
            .await;
        assert_eq!(st_stage, 200, "{staged_body}");
        assert_eq!(staged_body["status"]["staged"].as_array().unwrap().len(), 1);

        let (st_commit, commit_body) = client
            .post("/api/git/commit", json!({ "message": "phase3 workbench commit" }))
            .await;
        assert_eq!(st_commit, 200, "{commit_body}");
        assert!(commit_body["commit"].as_str().is_some_and(|s| !s.is_empty()));

        // Edit & stash roundtrip.
        let _ = client
            .post("/api/file", json!({ "path": "src/main.rs", "content": "fn main() { println!(\"stashed\"); }\n" }))
            .await;
        let (st_sp, sp_body) = client
            .post("/api/git/stash", json!({ "message": "wip", "include_untracked": true }))
            .await;
        assert_eq!(st_sp, 200, "{sp_body}");
        assert_eq!(sp_body["stashes"].as_array().unwrap().len(), 1);
        let (st_pop, pop_body) = client
            .post("/api/git/stash/apply", json!({ "index": 0, "pop": true }))
            .await;
        assert_eq!(st_pop, 200, "{pop_body}");
        assert!(pop_body["stashes"].as_array().unwrap().is_empty());

        // Discard restored edit and switch back to main.
        let (st_disc, _) = client.post("/api/git/discard", json!({ "paths": ["src/main.rs"] })).await;
        assert_eq!(st_disc, 200);
        let (st_br, br_body) = client.get("/api/git/branches").await;
        assert_eq!(st_br, 200, "{br_body}");
        assert!(br_body["branches"].as_array().unwrap().iter().any(|b| b["name"] == "feat/p3"));
        let (st_back, back_body) = client
            .post("/api/git/checkout", json!({ "branch": orig_branch, "create": false }))
            .await;
        assert_eq!(st_back, 200, "{back_body}");
        let (st_del, del_body) = client
            .post("/api/git/branch/delete", json!({ "branch": "feat/p3", "force": true }))
            .await;
        assert_eq!(st_del, 200, "{del_body}");

        // 3. Run a full build -> inspect ReviewLens 2.0 tour & stacked PR dry-run plan.
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        let (st_run, _) = client.post("/api/runs", json!({ "id": "p3-run", "plan": planned, "yes": true })).await;
        assert_eq!(st_run, 202);
        client.settled("p3-run", "done").await;

        let (st_tour, tour) = client.get("/api/runs/p3-run/tour").await;
        assert_eq!(st_tour, 200, "{tour}");
        assert!(tour["layers"].is_array(), "{tour}");
        assert!(tour["graph"]["nodes"].is_array(), "{tour}");
        assert!(tour["summary"]["total_files"].as_u64().unwrap_or(0) >= 1, "{tour}");

        let (st_stack, stack) = client
            .post("/api/runs/p3-run/pr/stack", json!({ "dry_run": true }))
            .await;
        assert_eq!(st_stack, 200, "{stack}");
        assert_eq!(stack["dry_run"], true);
        assert!(!stack["layers"].as_array().unwrap().is_empty(), "{stack}");
    }

    #[tokio::test]
    async fn the_terminal_runs_what_a_person_types_and_keeps_it_in_the_transcript() {
        let tmp = repo("api-terminal");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "t", "plan": planned })).await;
        client.settled("t", "awaiting_approval").await;
        let (status, ran) = client.post("/api/runs/t/terminal", json!({ "command": "echo hello" })).await;
        assert_eq!(status, 200, "{ran}");
        assert_eq!((ran["ok"].as_bool(), ran["output"].as_str()), (Some(true), Some("hello")));
        let (_, said) = client.get("/api/runs/t/agents").await;
        let typed: Vec<&Value> = said["entries"].as_array().unwrap().iter().filter(|e| e["agent"]["id"] == "person").collect();
        assert_eq!(typed.len(), 2);
        assert_eq!(typed[0]["command"], "echo hello");
        assert_eq!(client.post("/api/runs/t/pr", json!({})).await.0, 409);
        let (status, diff) = client.get("/api/runs/t/diff?scope=attempt").await;
        assert!(matches!(status, 400 | 404 | 409), "{diff}");
    }

    #[tokio::test]
    async fn a_plan_is_rejected_then_the_run_is_cancelled() {
        let tmp = repo("api-reject");
        let world = World::new(Mode::Plan);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (status, made) = client.post("/api/runs", json!({ "prompt": "Build page a." })).await;
        assert_eq!(status, 202, "{made}");
        let id = made["id"].as_str().unwrap().to_string();
        let waiting = client.settled(&id, "awaiting_approval").await;
        assert_eq!(waiting["prompt"], "Build page a.");
        assert_eq!(waiting["spent"]["by_role"]["planner"]["calls"], 1);

        // A new prompt plans again; the run waits for approval a second time.
        let again = json!({ "prompt": "Build page a with a greeting." });
        assert_eq!(client.post(&format!("/api/runs/{id}/reject"), again).await.0, 202);
        for _ in 0..400 {
            if world.plans.load(Ordering::SeqCst) == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let waiting = client.settled(&id, "awaiting_approval").await;
        assert_eq!(waiting["prompt"], "Build page a with a greeting.");

        assert_eq!(client.post(&format!("/api/runs/{id}/reject"), json!({})).await.0, 202);
        client.settled(&id, "planning").await;
        assert_eq!(client.post(&format!("/api/runs/{id}/approve"), json!({})).await.0, 409);
        assert_eq!(client.post(&format!("/api/runs/{id}/cancel"), json!({})).await.0, 202);
        assert_eq!(client.settled(&id, "failed").await["cancelled"], true);
        assert!(!tmp.0.join("app/a/page.ts").exists());
    }

    #[tokio::test]
    async fn a_review_of_the_project_is_started_and_read_back() {
        let tmp = repo("api-review");
        std::fs::create_dir_all(tmp.0.join("src")).unwrap();
        std::fs::write(tmp.0.join("src/lib.ts"), "export const total = 0;\n").unwrap();
        git(&tmp.0, &["add", "-A"]);
        git(&tmp.0, &["commit", "-q", "-m", "first"]);
        std::fs::write(tmp.0.join("src/lib.ts"), "export const total = 1;\n").unwrap();
        git(&tmp.0, &["commit", "-q", "-am", "second"]);

        let world = World::new(Mode::ConfirmFinding);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (status, made) = client.post("/api/reviews", json!({})).await;
        assert_eq!(status, 202, "{made}");
        let id = made["id"].as_str().unwrap().to_string();
        let mut job = Value::Null;
        for _ in 0..400 {
            job = client.get(&format!("/api/reviews/{id}")).await.1;
            if job["status"] != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(job["status"], "done", "{job}");
        let findings = job["report"]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{job}");
        assert_eq!(findings[0]["file"], "src/lib.ts");
        assert_eq!(findings[0]["outcome"], "confirmed");
        assert!(job["text"].as_str().unwrap().contains("[bug] src/lib.ts:1"));
        assert!(job["report"]["usage"]["input"].as_u64().unwrap() >= 200);
        let jobs = tmp.0.join(".taskmaster/reviews/jobs");
        std::fs::write(jobs.join("stopped.json"), r#"{"id":"stopped","status":"running","target":"demo"}"#).unwrap();
        assert_eq!(client.post("/api/reviews/stopped/cancel", json!({})).await.0, 202);
        let (_, listed) = client.get("/api/reviews").await;
        let rows = listed["reviews"].as_array().unwrap();
        assert!(rows.iter().any(|row| row["id"] == id.as_str() && row["confirmed"] == 1 && row["cancelled"] == false));
        assert!(rows.iter().any(|row| row["id"] == "stopped" && row["cancelled"] == true));
        assert!(read(&tmp.0.join(".taskmaster/reviews/history.jsonl")).contains("wrong total"));
    }

    #[tokio::test]
    async fn two_runs_build_at_once_on_their_own_branches() {
        let tmp = seeded("api-two");
        let barrier = Arc::new(Barrier::new(2));
        let world = World::new(Mode::Parallel(Some(barrier)));
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // Each worker waits until the other run's worker is building too.
        for (id, page) in [("one", "a"), ("two", "b")] {
            let planned = serde_json::to_value(plan(&[(page, &[])])).unwrap();
            let (status, made) = client.post("/api/runs", json!({ "id": id, "plan": planned, "yes": true })).await;
            assert_eq!(status, 202, "{made}");
        }
        for id in ["one", "two"] {
            let done = client.settled(id, "done").await;
            assert_eq!(done["merged"], true, "{done}");
        }
        assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
        assert_eq!(git_out(&tmp.0, &["branch", "--list", "taskmaster/*"]).trim(), "");
        assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    }

    #[tokio::test]
    async fn a_repository_with_no_commit_builds_one_run_at_a_time() {
        let tmp = repo("api-alone");
        let barrier = Arc::new(Barrier::new(2));
        let world = World::new(Mode::Parallel(Some(barrier.clone())));
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        assert_eq!(client.post("/api/runs", json!({ "id": "one", "plan": planned, "yes": true })).await.0, 202);
        let (status, refused) = client.post("/api/runs", json!({ "id": "two", "plan": planned })).await;
        assert_eq!(status, 409, "{refused}");
        assert!(refused["error"].as_str().unwrap().contains("no commit"), "{refused}");
        barrier.wait().await;
        client.settled("one", "done").await;
    }

    #[tokio::test]
    async fn a_run_that_cannot_start_reports_why() {
        let tmp = repo("api-error");
        let world = World::new(Mode::PlanBad);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());
        let (_, made) = client.post("/api/runs", json!({ "id": "bad", "prompt": "Build page a." })).await;
        assert_eq!(made["id"], "bad");
        let run = client.settled("bad", "planning").await;
        assert!(run["error"].as_str().unwrap().contains("no units"), "{run}");
        let (_, listed) = client.get("/api/runs").await;
        assert_eq!(listed["runs"][0]["id"], "bad");
    }

    #[tokio::test]
    async fn a_daemon_is_a_commons_hub_other_machines_push_to_and_pull_from() {
        use crate::commons::HttpCommons;
        use tm_dictionary::CommonsRemote;
        let tmp = repo("api-commons");
        let world = World::new(Mode::Write);
        let (server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        let token = paired["token"].as_str().unwrap().to_string();
        assert_eq!(client.get("/api/commons/entries").await.0, 401);
        client.token = Some(token.clone());
        assert_eq!(client.get("/api/commons/entries").await.1, json!({ "entries": [] }));

        // One machine promotes an entry and sends it to the hub.
        let sender = repo("commons-sender");
        let local = LocalStore::open(sender.0.join("commons")).unwrap();
        local.publish("card", EntryKind::Pattern, "a card", "export const Card = 1;\n", "next").unwrap();
        let mut entry = local.get("card").unwrap().unwrap();
        entry.stats = Some(EntryStats { reuses: 40, pass_rate: 1.0, passes: 40, fails: 0 });
        let hub = HttpCommons::new(&server.url, &token);
        let sent = entry.clone();
        let hub = tokio::task::spawn_blocking(move || hub.push(&sent).map(|_| hub)).await.unwrap().unwrap();

        // The hub keeps it in its Commons, with counts it has not earned yet.
        let (_, listed) = client.get("/api/commons/entries").await;
        assert_eq!(listed["entries"][0]["key"], "card");
        assert_eq!(listed["entries"][0]["tier"], "commons");
        assert_eq!(listed["entries"][0]["stats"]["passes"], 0);
        let (_, again) = client.post("/api/commons/entries", serde_json::to_value(&entry).unwrap()).await;
        assert_eq!(again["added"], false);

        // Content that does not match its hash, or a key that is a path, is refused.
        let mut forged = entry.clone();
        forged.content = "export const Card = 2;\n".into();
        assert_eq!(client.post("/api/commons/entries", serde_json::to_value(&forged).unwrap()).await.0, 400);
        let mut escape = entry.clone();
        escape.key = "../card".into();
        assert_eq!(client.post("/api/commons/entries", serde_json::to_value(&escape).unwrap()).await.0, 400);

        // Another machine pulls it once.
        let receiver = repo("commons-receiver");
        let (first, second) = tokio::task::spawn_blocking(move || {
            let theirs = LocalStore::open(receiver.0.join("commons")).unwrap();
            let first = hub.pull(&theirs).unwrap();
            let second = hub.pull(&theirs).unwrap();
            assert_eq!(theirs.get("card").unwrap().unwrap().content, "export const Card = 1;\n");
            (first, second)
        })
        .await
        .unwrap();
        assert_eq!((first, second), (1, 0));

        let nowhere = HttpCommons::new("http://127.0.0.1:9", "x");
        let error = tokio::task::spawn_blocking(move || nowhere.pull(&local).unwrap_err()).await.unwrap();
        assert!(format!("{error:#}").contains("cannot reach the Commons"), "{error:#}");
    }

    #[tokio::test]
    async fn the_built_frontend_is_served_beside_the_api() {
        let tmp = repo("api-web");
        let web = tmp.0.join("web-dist");
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::write(web.join("index.html"), "<div id=app></div>").unwrap();
        std::fs::write(web.join("assets/app-1.js"), "console.log(1)").unwrap();
        std::fs::write(tmp.0.join("secret.txt"), "no").unwrap();
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        options.web = Some(web);
        choose_roles(&options.project);
        let server = Server::serve(options).await.unwrap();
        let client = Client { addr: server.url.trim_start_matches("http://").trim_end_matches('/').to_string(), token: None };

        assert_eq!(client.text("/").await, (200, "<div id=app></div>".into()));
        // A page the app routes itself gets the app.
        assert_eq!(client.text("/runs/web").await, (200, "<div id=app></div>".into()));
        assert_eq!(client.text("/assets/app-1.js").await, (200, "console.log(1)".into()));
        assert_eq!(client.text("/assets/gone.js").await.0, 404);
        assert_eq!(client.text("/../secret.txt").await.1, "<div id=app></div>");
        assert_eq!(client.text("/api/nope").await.0, 404);
        assert_eq!(client.get("/api/health").await.0, 200);
    }
    /// A worker that asks the gate before a shell command, as an agent would, and says what it was told.
    struct Asking {
        inner: Fake,
        asked: Arc<Mutex<Vec<(String, tm_harness::Decision)>>>,
    }

    #[async_trait]
    impl Harness for Asking {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(&self, task: WorkerTask, gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Build page `") {
                let id = task.brief.split("Build page `").nth(1).and_then(|r| r.split('`').next()).unwrap_or("").to_string();
                let shell = tm_harness::PermissionRequest {
                    tool: "Bash".into(),
                    kind: tm_harness::ToolKind::Execute,
                    paths: vec![],
                    command: Some("npm test".into()),
                    url: None,
                };
                let outside = tm_harness::PermissionRequest {
                    tool: "Write".into(),
                    kind: tm_harness::ToolKind::Edit,
                    paths: vec!["/etc/hosts".into()],
                    command: None,
                    url: None,
                };
                let inside = tm_harness::PermissionRequest {
                    tool: "Write".into(),
                    kind: tm_harness::ToolKind::Edit,
                    paths: vec![task.cwd.join(format!("app/{id}/x.ts"))],
                    command: None,
                    url: None,
                };
                for (label, request) in [("shell", &shell), ("outside", &outside), ("inside", &inside)] {
                    let decision = gate.decide_async(request).await;
                    self.asked.lock().unwrap().push((format!("{id}:{label}"), decision));
                    let _ = events.send(HarnessEvent::PermissionDecided { tool: request.tool.clone(), allowed: decision == tm_harness::Decision::Allow }).await;
                }
            }
            self.inner.run(task, gate, events).await
        }
    }

    async fn pending(client: &Client, run: &str, n: usize) -> Vec<Value> {
        for _ in 0..400 {
            let (status, found) = client.get(&format!("/api/approvals?run={run}")).await;
            assert_eq!(status, 200, "{found}");
            if found["approvals"].as_array().unwrap().len() >= n {
                return found["approvals"].as_array().unwrap().clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no approval appeared for {run}");
    }

    #[tokio::test]
    async fn risky_tool_calls_wait_for_a_person_and_each_answer_is_kept() {
        use tm_harness::Decision::{Allow, Deny};
        let tmp = seeded("approvals");
        let world = World::new(Mode::Write);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        let (w, a) = (world.clone(), asked.clone());
        options.harness = Arc::new(move |_| Ok(Arc::new(Asking { inner: Fake(w.clone()), asked: a.clone() }) as Arc<dyn Harness>));
        options.approvals = crate::approvals::Policy { mode: crate::approvals::Mode::Risky, timeout: Duration::from_secs(30) };
        choose_roles(&options.project);
        let server = Server::serve(options).await.unwrap();
        let mut client = Client { addr: server.url.trim_start_matches("http://").trim_end_matches('/').to_string(), token: None };
        assert_eq!(client.get("/api/approvals").await.0, 401);
        client.token = Some(client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string());
        let (_, settings) = client.get("/api/settings").await;
        assert_eq!(settings["approvals"]["mode"], "risky");

        // A shell command and a write outside the worktree wait; a write inside does not.
        let planned = serde_json::to_value(plan(&[("c", &[])])).unwrap();
        assert_eq!(client.post("/api/runs", json!({ "id": "one", "plan": planned, "yes": true })).await.0, 202);
        let first = pending(&client, "one", 1).await;
        assert_eq!((first[0]["tool"].as_str(), first[0]["kind"].as_str()), (Some("Bash"), Some("execute")));
        assert_eq!(first[0]["command"], "npm test");
        assert!(first[0]["reason"].as_str().unwrap().contains("shell"), "{first:?}");
        assert_eq!(first[0]["agent"]["role"], "worker");
        let (_, view) = client.get("/api/runs/one").await;
        assert_eq!(view["pending_approvals"], 1);
        assert_eq!(client.get("/api/approvals?run=other").await.1["approvals"], json!([]));
        assert_eq!(client.get("/api/approvals?run=..%2Fx").await.0, 400);
        let id = first[0]["id"].as_str().unwrap();
        assert_eq!(client.post(&format!("/api/approvals/{id}/maybe"), json!({})).await.0, 404);
        assert_eq!(client.post("/api/approvals/nope/approve", json!({})).await.0, 409);
        let (status, answered) = client.post(&format!("/api/approvals/{id}/approve"), json!({})).await;
        assert_eq!((status, answered["allowed"].as_bool()), (200, Some(true)), "{answered}");
        assert_eq!(client.post(&format!("/api/approvals/{id}/approve"), json!({})).await.0, 409, "an answer is final");
        let second = pending(&client, "one", 1).await;
        assert_eq!(second[0]["kind"], "edit");
        assert_eq!(second[0]["paths"][0], "/etc/hosts");
        assert!(second[0]["reason"].as_str().unwrap().contains("outside the worktree"));
        let id = second[0]["id"].as_str().unwrap();
        assert_eq!(client.post(&format!("/api/approvals/{id}/deny"), json!({})).await.0, 200);
        client.settled("one", "done").await;
        let decisions = asked.lock().unwrap().clone();
        assert_eq!(
            decisions,
            vec![("c:shell".into(), Allow), ("c:outside".into(), Deny), ("c:inside".into(), Allow)],
            "the write inside the worktree was never asked about"
        );

        // The stream's transcript carries the question and the answer.
        let (_, transcript) = client.get("/api/runs/one/agents").await;
        let kinds: Vec<&str> = transcript["entries"].as_array().unwrap().iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(kinds.iter().filter(|k| **k == "approval_requested").count(), 2, "{kinds:?}");
        let resolved: Vec<&Value> = transcript["entries"].as_array().unwrap().iter().filter(|e| e["kind"] == "approval_resolved").collect();
        assert_eq!((resolved[0]["allowed"].as_bool(), resolved[0]["by"].as_str()), (Some(true), Some("person")));
        assert_eq!(resolved[1]["allowed"], false);

        // The policy changes at once and survives in the settings file; nothing else in it is lost.
        std::fs::create_dir_all(tmp.0.join(".taskmaster")).unwrap();
        std::fs::write(tmp.0.join(".taskmaster/config.json"), r#"{"commons":{"report":false},"approvals":{"mode":"risky","timeout_secs":30},"roles":{"worker":"grok","mid":"grok","master":"grok","reviewer":"grok","verifier":"grok"}}"#).unwrap();
        assert_eq!(client.post("/api/settings", json!({ "approvals": "sometimes" })).await.0, 400);
        assert_eq!(client.post("/api/settings", json!({ "approval_timeout_secs": 0 })).await.0, 400);
        let (status, changed) = client.post("/api/settings", json!({ "approvals": "never" })).await;
        assert_eq!((status, changed["approvals"]["mode"].as_str()), (200, Some("never")), "{changed}");
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(tmp.0.join(".taskmaster/config.json")).unwrap()).unwrap();
        assert_eq!((saved["approvals"]["mode"].as_str(), saved["approvals"]["timeout_secs"].as_u64(), saved["commons"]["report"].as_bool()), (Some("never"), Some(30), Some(false)));
        asked.lock().unwrap().clear();
        let planned = serde_json::to_value(plan(&[("d", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "two", "plan": planned, "yes": true })).await;
        client.settled("two", "done").await;
        assert_eq!(
            asked.lock().unwrap().clone(),
            vec![("d:shell".into(), Deny), ("d:outside".into(), Deny), ("d:inside".into(), Allow)],
            "with `never`, nothing waits and the refusals stand"
        );

        // `always` asks about the write inside the worktree too, and a cancelled run refuses what waits.
        assert_eq!(client.post("/api/settings", json!({ "approvals": "always" })).await.0, 200);
        let planned = serde_json::to_value(plan(&[("e", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "three", "plan": planned, "yes": true })).await;
        pending(&client, "three", 1).await;
        asked.lock().unwrap().clear();
        assert_eq!(client.post("/api/runs/three/cancel", json!({})).await.0, 202);
        for _ in 0..400 {
            if client.get("/api/approvals?run=three").await.1["approvals"].as_array().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(client.get("/api/approvals").await.1["approvals"].as_array().unwrap().iter().all(|a| a["run"] != "three"));
    }

    #[tokio::test]
    async fn a_question_nobody_answers_is_refused_after_the_timeout() {
        use tm_harness::{Decision, PermissionRequest, ToolKind, WorktreeGate};
        let tmp = repo("approval-timeout");
        let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0))));
        live.approvals.set_policy(crate::approvals::Policy { mode: crate::approvals::Mode::Risky, timeout: Duration::from_millis(80) });
        let gate = crate::approvals::ApprovalGate::new(WorktreeGate::new(&tmp.0, vec![]), live.clone(), "r1".into(), json!({ "id": "w" }));
        let shell = PermissionRequest { tool: "Bash".into(), kind: ToolKind::Execute, paths: vec![], command: Some("ls".into()), url: None };
        assert_eq!(gate.decide_async(&shell).await, Decision::Deny);
        assert!(live.approvals.list(None).is_empty());
        let (_, entries) = live.read("r1", 0);
        assert_eq!(entries.last().unwrap()["by"], "timeout");
        // A reviewer's gate never asks: it may not run commands at all.
        let reviewer = crate::approvals::ApprovalGate::new(WorktreeGate::new(&tmp.0, vec![]).read_only(), live.clone(), "r1".into(), json!({}));
        assert_eq!(reviewer.decide_async(&shell).await, Decision::Deny);
        assert_eq!(live.read("r1", 0).0, 2, "no question was written for the reviewer");
        // A network fetch is risky too; a read outside the worktree is simply refused.
        let fetch = PermissionRequest { tool: "WebFetch".into(), kind: ToolKind::Fetch, paths: vec![], command: None, url: None };
        assert_eq!(gate.decide_async(&fetch).await, Decision::Deny);
        assert_eq!(live.read("r1", 0).1[2]["reason"], "fetches from the network");
        let read = PermissionRequest { tool: "Read".into(), kind: ToolKind::Read, paths: vec!["/etc/passwd".into()], command: None, url: None };
        let before = live.read("r1", 0).0;
        assert_eq!(gate.decide_async(&read).await, Decision::Deny);
        assert_eq!(live.read("r1", 0).0, before);
    }

    #[tokio::test]
    async fn a_run_permission_mode_overrides_the_settings_policy_for_that_run_only() {
        use tm_harness::{Decision, PermissionMode, PermissionRequest, ToolKind, WorktreeGate};
        let tmp = repo("approval-run-mode");
        let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0))));
        // Settings say never ask; this run asks for Auto-accept edits.
        live.approvals.set_policy(crate::approvals::Policy { mode: crate::approvals::Mode::Never, timeout: Duration::from_millis(80) });
        live.approvals.set_run_mode("edits", Some(PermissionMode::AutoEdits));
        let gate = |run: &str, inner: WorktreeGate| crate::approvals::ApprovalGate::new(inner, live.clone(), run.into(), json!({ "id": "w" }));
        let edit = PermissionRequest { tool: "Edit".into(), kind: ToolKind::Edit, paths: vec![tmp.0.join("index.html")], command: None, url: None };
        let shell = PermissionRequest { tool: "Bash".into(), kind: ToolKind::Execute, paths: vec![], command: Some("npm i".into()), url: None };

        // Auto-accept edits: an edit in the worktree passes without a question...
        let edits = gate("edits", WorktreeGate::new(&tmp.0, vec![]));
        assert_eq!(edits.decide_async(&edit).await, Decision::Allow);
        assert_eq!(live.read("edits", 0).0, 0, "nothing was asked for the edit");
        // ...and a shell command still waits for a person (here, until the timeout).
        assert_eq!(edits.decide_async(&shell).await, Decision::Deny);
        let (_, asked) = live.read("edits", 0);
        assert_eq!(asked[0]["kind"], "approval_requested");
        assert_eq!(asked[0]["reason"], "runs a shell command");

        // Another run follows Settings: no question, and the gate's refusal stands.
        let other = gate("other", WorktreeGate::new(&tmp.0, vec![]));
        assert_eq!(other.decide_async(&shell).await, Decision::Deny);
        assert_eq!(live.read("other", 0).0, 0);

        // Supervised asks even about an edit in the worktree.
        live.approvals.set_run_mode("watched", Some(PermissionMode::Supervised));
        assert_eq!(gate("watched", WorktreeGate::new(&tmp.0, vec![])).decide_async(&edit).await, Decision::Deny);
        assert_eq!(live.read("watched", 0).1[0]["reason"], "asks before every tool call");

        // Full access lets a builder's shell through unasked; a reader stays refused.
        live.approvals.set_run_mode("full", Some(PermissionMode::FullAccess));
        assert_eq!(gate("full", WorktreeGate::new(&tmp.0, vec![])).decide_async(&shell).await, Decision::Allow);
        assert_eq!(gate("full", WorktreeGate::new(&tmp.0, vec![]).read_only()).decide_async(&edit).await, Decision::Deny);
        assert_eq!(live.read("full", 0).0, 0);

        // Clearing the override puts the run back on Settings.
        live.approvals.set_run_mode("edits", None);
        assert_eq!(live.approvals.effective_mode("edits"), (crate::approvals::Mode::Never, false));
    }

    #[tokio::test]
    async fn the_master_may_answer_a_workers_low_risk_question_and_the_first_answer_wins() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tm_harness::{Decision, PermissionRequest, ToolKind, WorktreeGate};
        let tmp = repo("approval-master");
        let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0))));
        live.approvals.set_policy(crate::approvals::Policy { mode: crate::approvals::Mode::Risky, timeout: Duration::from_millis(400) });
        let asked = Arc::new(AtomicUsize::new(0));
        let slow = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (count, wait) = (asked.clone(), slow.clone());
        let advisor: crate::approvals::Advisor = Arc::new(move |question: Value| {
            count.fetch_add(1, Ordering::SeqCst);
            let wait = wait.load(Ordering::SeqCst);
            Box::pin(async move {
                if wait {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                crate::approvals::approval_from(&format!("APPROVE: {} runs the tests", question["command"].as_str().unwrap_or("")))
            })
        });
        live.approvals.set_advisor("r1", Some(advisor));
        let worker = json!({ "id": "page:a", "role": "worker", "page": "a" });
        let gate = |agent: Value| crate::approvals::ApprovalGate::new(WorktreeGate::new(&tmp.0, vec![]), live.clone(), "r1".into(), agent);
        let shell = |cmd: &str| PermissionRequest { tool: "Bash".into(), kind: ToolKind::Execute, paths: vec![], command: Some(cmd.into()), url: None };

        // A low-risk command: the master answers, with its reason, before the person.
        assert_eq!(gate(worker.clone()).decide_async(&shell("npm test")).await, Decision::Allow);
        let (_, entries) = live.read("r1", 0);
        assert_eq!(entries.last().unwrap()["by"], "master: npm test runs the tests");
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        // Real harm never reaches the master; the person's silence refuses it.
        assert_eq!(gate(worker.clone()).decide_async(&shell("sudo rm -rf /")).await, Decision::Deny);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(live.read("r1", 0).1.last().unwrap()["by"], "timeout");
        // Only a worker's question goes to the master.
        assert_eq!(gate(json!({ "id": "reviewer", "role": "reviewer" })).decide_async(&shell("npm test")).await, Decision::Deny);
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        // The person answers before the master does: the person's answer stands.
        slow.store(true, Ordering::SeqCst);
        let approvals = live.approvals.clone();
        let person = tokio::spawn(async move {
            for _ in 0..100 {
                if let Some(id) = approvals.list(Some("r1")).first().and_then(|q| q["id"].as_str().map(str::to_string)) {
                    approvals.answer(&id, false, "you");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        assert_eq!(gate(worker.clone()).decide_async(&shell("npm run build")).await, Decision::Deny);
        person.await.unwrap();
        assert_eq!(live.read("r1", 0).1.last().unwrap()["by"], "you");

        // Only APPROVE is an answer; anything else leaves the question to the person.
        assert_eq!(crate::approvals::approval_from("ASK"), None);
        assert_eq!(crate::approvals::approval_from("`APPROVE`").as_deref(), Some("low risk"));
        assert!(crate::approvals::advice_brief(&json!({ "command": "npm test", "agent": { "page": "a" }, "reason": "runs a shell command" })).contains("APPROVE: <a short reason>"));
    }

    #[tokio::test]
    async fn a_new_run_keeps_its_permission_mode_and_refuses_an_unknown_one() {
        let tmp = repo("run-permission-mode");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        client.token = Some(client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string());
        let planned = serde_json::to_value(plan(&[("home", &[])])).unwrap();
        let (code, body) = client.post("/api/runs", json!({ "id": "bad", "plan": planned, "permission_mode": "yolo" })).await;
        assert_eq!(code, 400, "{body}");
        assert!(body["error"].as_str().unwrap().contains("permission_mode"), "{body}");
        let (code, _) = client.post("/api/runs", json!({ "id": "kept", "plan": planned, "permission_mode": "auto_edits" })).await;
        assert_eq!(code, 202);
        assert_eq!(client.get("/api/runs/kept").await.1["permission_mode"], "auto_edits");
    }

    fn script(dir: &Path, name: &str, log: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> {}\n", log.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn the_editor_comes_from_the_settings_then_visual_then_editor_even_off_the_path() {
        use crate::api::choose_editor;
        let tmp = repo("editors");
        let (bin, log) = (tmp.0.join("bin"), tmp.0.join("log"));
        let zed = script(&bin, "zed", &log);
        let mine = script(&bin, "mything", &log);
        let vim = script(&bin, "vim", &log);
        let cursor = script(&bin, "cursor", &log);
        let (zed, mine, vim, cursor) = (zed.display().to_string(), mine.display().to_string(), vim.display().to_string(), cursor.display().to_string());

        // The settings file wins, by path: a known editor keeps its way of taking a line.
        let chosen = choose_editor(&cursor, Some(&zed), Some(&mine)).unwrap();
        assert_eq!((chosen.id.as_str(), chosen.source), ("cursor", "settings"));
        assert_eq!(chosen.style, crate::api::Style::Goto);
        // Then $VISUAL.
        let chosen = choose_editor("", Some(&zed), Some(&mine)).unwrap();
        assert_eq!((chosen.id.as_str(), chosen.source), ("zed", "$VISUAL"));
        // A terminal editor cannot be opened from here, so $VISUAL is passed over for $EDITOR,
        // and an unknown program with flags is kept as it is, minus the wait flag.
        let chosen = choose_editor("", Some(&vim), Some(&format!("{mine} --reuse -w"))).unwrap();
        assert_eq!((chosen.id.as_str(), chosen.source, chosen.terminal), ("custom", "$EDITOR", false));
        assert_eq!(chosen.extra, vec!["--reuse"]);
        // A setting that names nothing installed is ignored rather than breaking Open.
        let chosen = choose_editor("/nonexistent/editor", Some(&zed), None).unwrap();
        assert_eq!(chosen.source, "$VISUAL");
        // An explicit terminal editor in the settings is kept, and flagged.
        assert!(choose_editor(&vim, None, None).unwrap().terminal);
        // Nothing set: whatever is installed, which is a program or the file manager, never an error.
        assert!(choose_editor("", None, Some("/nonexistent/x")).is_none_or(|c| matches!(c.source, "installed" | "files")));
    }

    #[tokio::test]
    async fn open_uses_the_editor_from_the_settings_and_remaps_worktree_paths() {
        let tmp = repo("api-paths-2");
        let project = tmp.0.real_path().unwrap();
        std::fs::create_dir_all(project.join("app/home")).unwrap();
        std::fs::write(project.join("app/home/page.tsx"), "in the project\n").unwrap();
        let (bin, log) = (project.join("bin"), project.join("editor.log"));
        let mine = script(&bin, "mything", &log);
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // An agent reports a path in its worktree; it means the file in the project.
        let tree = crate::git::worktree_dir(&project, "run1", "page-home");
        std::fs::create_dir_all(tree.join("app/home")).unwrap();
        std::fs::write(tree.join("app/home/page.tsx"), "in the worktree\n").unwrap();
        std::fs::write(tree.join("only-here.ts"), "x\n").unwrap();
        let raw = tree.join("app/home/page.tsx").display().to_string();
        let only = tree.join("only-here.ts").display().to_string();
        let up = format!("{}/../../etc/passwd", tree.display());
        let (_, found) = client.post("/api/paths", json!({ "paths": [raw, only, up] })).await;
        assert_eq!(found["paths"][&raw], project.join("app/home/page.tsx").display().to_string().as_str(), "{found}");
        assert_eq!(found["relative"][&raw], "app/home/page.tsx");
        // Not merged yet: the worktree's own file, reported by its path in the project.
        assert_eq!(found["relative"][&only], "only-here.ts");
        assert!(found["paths"][&only].as_str().unwrap().ends_with("only-here.ts"));
        assert!(found["paths"][&up].is_null(), "{found}");
        let (status, preview) = client.get(&format!("/api/file?path={}", raw.replace('/', "%2F"))).await;
        assert_eq!((status, preview["content"].as_str(), preview["relative"].as_str()), (200, Some("in the project\n"), Some("app/home/page.tsx")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", tree.join("link")).unwrap();
            let link = tree.join("link").display().to_string();
            let (_, found) = client.post("/api/paths", json!({ "paths": [link] })).await;
            assert!(found["paths"].as_object().unwrap().values().all(|v| v.is_null()), "a link out of a worktree is not followed: {found}");
        }
        assert_eq!(
            crate::git::unroot_worktrees(&project, &format!("--- a/{0}/app/x.ts\n+++ b/{0}/app/x.ts\n", tree.display())),
            "--- a/app/x.ts\n+++ b/app/x.ts\n"
        );
        std::fs::remove_dir_all(&tree).unwrap();

        // The settings file's editor is used, and survives in the file.
        assert_eq!(client.post("/api/settings", json!({ "editor": "/nonexistent/ed" })).await.0, 400);
        let (status, saved) = client.post("/api/settings", json!({ "editor": mine.display().to_string() })).await;
        assert_eq!((status, saved["editor"].as_str()), (200, Some(mine.display().to_string().as_str())), "{saved}");
        let (_, editors) = client.get("/api/editors").await;
        assert_eq!((editors["default"].as_str(), editors["source"].as_str(), editors["override_found"].as_bool()), (Some("custom"), Some("settings"), Some(true)));
        assert!(editors["editors"].as_array().unwrap().iter().any(|e| e["id"] == "custom" && e["name"] == "mything"));
        let (status, opened) = client.post("/api/open", json!({ "path": "app/home/page.tsx", "line": 3 })).await;
        assert_eq!(status, 202, "{opened}");
        for _ in 0..200 {
            if std::fs::read_to_string(&log).is_ok_and(|s| s.contains('\n')) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(logged.starts_with("mything ") && logged.contains("app/home/page.tsx"), "{logged}");
        let config: Value = serde_json::from_str(&std::fs::read_to_string(project.join(".taskmaster/config.json")).unwrap()).unwrap();
        assert_eq!(config["editor"], mine.display().to_string().as_str());
        assert_eq!(client.post("/api/settings", json!({ "editor": "" })).await.1["editor"], "");
    }

    /// Whatever goes wrong under /api, the reply is JSON with a message in `error`.
    async fn raw(client: &Client, method: &str, path: &str, content_type: Option<&str>, body: &str) -> (u16, String, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(&client.addr).await.unwrap();
        let ct = content_type.map(|c| format!("content-type: {c}\r\n")).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {}\r\n{ct}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            client.token.clone().unwrap_or_default(),
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
        let status = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        (status, head.to_lowercase(), rest.to_string())
    }

    #[test]
    fn keys_credentials_and_git_internals_are_never_previewed_and_addresses_lose_their_passwords() {
        use crate::api::{redact, sensitive};
        for secret in [
            "/home/a/.ssh/id_rsa",
            "/home/a/.aws/credentials",
            "/p/.git/config",
            "/p/.env",
            "/p/app/.env.local",
            "/p/server.pem",
            "/p/deploy/prod.key",
            "/home/a/.config/gh/hosts.yml",
            "/home/a/.netrc",
            "/w/secrets.env",
            "/w/.TASKMASTER/../.ENV",
        ] {
            assert!(sensitive(Path::new(secret)), "{secret}");
        }
        for fine in ["/p/.env.example", "/p/src/main.rs", "/p/README.md", "/p/.github/workflows/ci.yml", "/p/environment.ts", "/p/keys.md"] {
            assert!(!sensitive(Path::new(fine)), "{fine}");
        }
        assert_eq!(
            redact("fatal: unable to access 'https://naren:ghp_abc123@github.com/o/r.git/': 403 and http://h.example/x"),
            "fatal: unable to access 'https://***@github.com/o/r.git/': 403 and http://h.example/x"
        );
        assert_eq!(redact("nothing to hide"), "nothing to hide");
    }

    #[tokio::test]
    async fn the_ui_endpoints_refuse_bad_input_with_json_errors_and_never_leave_the_project() {
        let tmp = repo("api-harden");
        let project = tmp.0.real_path().unwrap();
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(project.join(".env"), "TOKEN=hunter2\n").unwrap();
        std::fs::write(project.join(".env.example"), "TOKEN=\n").unwrap();
        std::fs::write(project.join("big.txt"), vec![b'a'; 2 * 1024 * 1024]).unwrap();
        std::fs::write(project.join("bin.dat"), [0u8, 1, 2]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", project.join("link")).unwrap();
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // A body that is not JSON, the wrong type, a missing field, a bad number, a wrong method: all JSON.
        for (method, path, ct, body, status) in [
            ("POST", "/api/open", Some("application/json"), "{not json", 400),
            ("POST", "/api/open", Some("application/json"), "{}", 404),
            ("POST", "/api/open", Some("text/plain"), "{}", 415),
            ("POST", "/api/open", None, "{}", 415),
            ("POST", "/api/paths", Some("application/json"), r#"{"paths":"x"}"#, 422),
            ("POST", "/api/settings", Some("application/json"), r#"{"approvals":7}"#, 422),
            ("GET", "/api/gh/pr/abc", None, "", 400),
            ("GET", "/api/gh/pr/-1", None, "", 400),
            ("DELETE", "/api/settings", None, "", 405),
            ("GET", "/api/nope", None, "", 404),
            ("POST", "/api/runs/x/notes", Some("application/json"), r#"{"to":"master"}"#, 422),
        ] {
            let (got, head, text) = raw(&client, method, path, ct, body).await;
            assert_eq!(got, status, "{method} {path}: {text}");
            assert!(head.contains("content-type: application/json"), "{method} {path}: {head}");
            let reply: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{method} {path}: {text}"));
            assert!(reply["error"].as_str().is_some_and(|e| !e.is_empty()), "{method} {path}: {reply}");
        }
        // Known failures keep one shape too.
        for (status, reply) in [
            client.get("/api/runs/nope").await,
            client.get("/api/file?path=nope.rs").await,
            client.get("/api/file").await,
            client.post("/api/open", json!({ "path": "nope.rs" })).await,
            client.post("/api/runs/nope/pr", json!({})).await,
            client.get("/api/runs/nope/diff").await,
            client.post("/api/settings", json!({ "approvals": "sometimes" })).await,
        ] {
            assert!(status >= 400 && reply["error"].as_str().is_some(), "{status}: {reply}");
        }

        // Nothing outside the project (or the home directory) is read, opened or reported as real.
        let up = "../".repeat(12) + "etc/passwd";
        for path in [
            "/etc/passwd".to_string(),
            "src/../../../../../../etc/passwd".to_string(),
            up.clone(),
            "~/../../etc/passwd".to_string(),
            "link".to_string(),
            "src".to_string(),
            "src/\0main.rs".to_string(),
            "x".repeat(5000),
        ] {
            let query = path.replace('\0', "%00").replace('/', "%2F");
            let (status, reply) = client.get(&format!("/api/file?path={query}")).await;
            assert_eq!(status, 404, "{path}: {reply}");
            // Directories can be opened in an editor (8f4bf1c); they are still not files.
            if path != "src" {
                let (status, reply) = client.post("/api/open", json!({ "path": path })).await;
                assert_eq!(status, 404, "{path}: {reply}");
            }
            let (_, found) = client.post("/api/paths", json!({ "paths": [path.clone()] })).await;
            assert!(found["paths"][&path].is_null(), "{path}: {found}");
        }
        // A path with `..` that comes back inside is fine.
        assert_eq!(client.get("/api/file?path=src%2F..%2Fsrc%2Fmain.rs").await.0, 200);
        // Secrets inside the project are real but not shown; a template is.
        let (status, reply) = client.get("/api/file?path=.env").await;
        assert_eq!(status, 403, "{reply}");
        assert!(!reply.to_string().contains("hunter2"));
        assert_eq!(client.get("/api/file?path=.env.example").await.0, 200);
        // Only the start of a big file is read; a binary file has no text preview.
        let (status, big) = client.get("/api/file?path=big.txt").await;
        assert_eq!((status, big["truncated"].as_bool(), big["content"].as_str().unwrap().len()), (200, Some(true), 512 * 1024));
        assert_eq!(client.get("/api/file?path=bin.dat").await.0, 415);

        // Settings: bad values change nothing.
        let before = std::fs::read_to_string(project.join(".taskmaster/config.json")).unwrap();
        assert_eq!(client.post("/api/settings", json!({ "approval_timeout_secs": 999999 })).await.0, 400);
        assert_eq!(client.post("/api/settings", json!({ "editor": "x\nrm -rf" })).await.0, 400);
        assert_eq!(std::fs::read_to_string(project.join(".taskmaster/config.json")).unwrap(), before, "a refused change writes nothing");
        // The PR draft needs a finished run; the pull request lookup needs a number.
        assert_eq!(client.get("/api/gh/pr/99999999999999999999").await.0, 400);
        assert_eq!(client.get("/api/approvals?run=..").await.0, 400);
        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "pr1", "plan": planned })).await;
        client.settled("pr1", "awaiting_approval").await;
        let (status, reply) = client.post("/api/runs/pr1/pr", json!({})).await;
        assert_eq!(status, 409, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("done"));
        assert_eq!(client.get("/api/runs/pr1/diff?scope=page").await.0, 409);
        // Review waits for a finished run.
        assert_eq!(client.post("/api/runs/pr1/review", json!({})).await.0, 409);
    }

    fn have_python() -> bool {
        std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success())
    }

    /// A stub dev server: Python's file server on `$PORT`, in the directory it was started in.
    const STUB: &str = "python3 -m http.server {port} --bind 127.0.0.1";

    async fn fetch(port: u16, path: &str) -> Option<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        stream.write_all(format!("GET {path} HTTP/1.0\r\nhost: x\r\n\r\n").as_bytes()).await.ok()?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.ok()?;
        reply.split_once("\r\n\r\n").map(|(_, body)| body.to_string())
    }

    async fn until<F: std::future::Future<Output = bool>>(what: &str, mut check: impl FnMut() -> F) {
        for _ in 0..400 {
            if check().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn the_dev_command_is_the_settings_or_the_projects_own_script() {
        use crate::preview::dev_command;
        let tmp = repo("preview-cmd");
        assert_eq!(dev_command(&tmp.0, "", 3000), None);
        assert_eq!(dev_command(&tmp.0, "serve --port {port}", 4000).as_deref(), Some("serve --port 4000"));
        // Installed packages, so no install step goes first (see the fallback test).
        std::fs::create_dir_all(tmp.0.join("node_modules")).unwrap();
        std::fs::write(tmp.0.join("package.json"), r#"{"scripts":{"dev":"next dev"},"dependencies":{"next":"15"}}"#).unwrap();
        assert_eq!(dev_command(&tmp.0, "", 3001).as_deref(), Some("npm run dev -- -p 3001 -H 127.0.0.1"));
        std::fs::write(tmp.0.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(tmp.0.join("package.json"), r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"6"}}"#).unwrap();
        assert_eq!(dev_command(&tmp.0, "", 3002).as_deref(), Some("pnpm run dev -- --port 3002 --host 127.0.0.1 --strictPort"));
        std::fs::write(tmp.0.join("package.json"), r#"{"scripts":{"build":"x"}}"#).unwrap();
        assert_eq!(dev_command(&tmp.0, "", 3003), None);
        assert_eq!(dev_command(&tmp.0, "   ", 3003), None);
    }

    #[tokio::test]
    async fn a_run_gets_a_dev_server_that_is_tracked_and_stopped() {
        if !have_python() {
            eprintln!("python3 is not installed; skipping the preview test");
            return;
        }
        let tmp = seeded("preview");
        let world = World::new(Mode::Write);
        let auth = Arc::new(PairingAuth::new(Records::files(&tmp.0)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
        let w = world.clone();
        options.harness = Arc::new(move |_| Ok(Arc::new(Fake(w.clone())) as Arc<dyn Harness>));
        options.preview_command = STUB.into();
        choose_roles(&options.project);
        let server = Server::serve(options).await.unwrap();
        let mut client = Client { addr: server.url.trim_start_matches("http://").trim_end_matches('/').to_string(), token: None };
        client.token = Some(client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string());

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "pv", "plan": planned })).await;
        client.settled("pv", "awaiting_approval").await;
        let (_, before) = client.get("/api/runs/pv/preview").await;
        assert_eq!((before["available"].as_bool(), before["state"].as_str(), before["url"].is_null()), (Some(true), Some("none"), true), "{before}");
        // Nothing to show until it has been built.
        assert_eq!(client.post("/api/runs/pv/preview", json!({})).await.0, 409);
        assert_eq!(client.get("/api/runs/nope/preview").await.0, 404);
        client.post("/api/runs/pv/approve", json!({})).await;
        client.settled("pv", "done").await;

        // Started once, tracked, and it serves the project the run was merged into.
        let (status, started) = client.post("/api/runs/pv/preview", json!({})).await;
        assert_eq!(status, 202, "{started}");
        let port = started["port"].as_u64().unwrap() as u16;
        assert!(started["url"].as_str().unwrap().starts_with(&format!("http://127.0.0.1:{port}")));
        until("the preview to run", || async { client.get("/api/runs/pv/preview").await.1["state"] == "running" }).await;
        let again = client.post("/api/runs/pv/preview", json!({})).await.1;
        assert_eq!(again["port"].as_u64().unwrap() as u16, port, "a second start finds the first");
        let listing = fetch(port, "/").await.unwrap();
        assert!(listing.contains("app/"), "{listing}");

        // Stopping ends it, and the port goes quiet.
        let (_, stopped) = client.post("/api/runs/pv/preview/stop", json!({})).await;
        assert_eq!(stopped["state"], "stopped");
        until("the port to close", || async { fetch(port, "/").await.is_none() }).await;
        // A stopped preview can be started again, on a new port if need be.
        let (_, restarted) = client.post("/api/runs/pv/preview", json!({})).await;
        let port = restarted["port"].as_u64().unwrap() as u16;
        until("the second preview", || async { client.get("/api/runs/pv/preview").await.1["state"] == "running" }).await;

        // The daemon going away takes its previews with it.
        drop(server);
        until("the port to close after the daemon stops", || async { fetch(port, "/").await.is_none() }).await;
    }

    #[tokio::test]
    async fn a_run_still_on_its_branch_is_previewed_from_a_checkout_that_goes_with_it() {
        use crate::preview::Previews;
        if !have_python() {
            return;
        }
        let tmp = seeded("preview-branch");
        git(&tmp.0, &["checkout", "-q", "-b", "taskmaster/r9"]);
        std::fs::write(tmp.0.join("only-on-the-branch.txt"), "branch content\n").unwrap();
        git(&tmp.0, &["add", "."]);
        git(&tmp.0, &["commit", "-q", "-m", "branch work"]);
        git(&tmp.0, &["checkout", "-q", "main"]);
        let project = tmp.0.real_path().unwrap();
        assert!(!project.join("only-on-the-branch.txt").exists());

        let previews = Previews::new(project.clone(), STUB.into());
        let started = previews.start("r9", Some("taskmaster/r9")).await.unwrap();
        let tree = std::path::PathBuf::from(&started.dir);
        assert!(tree.join("only-on-the-branch.txt").is_file() && tree != project);
        until("the preview", || async { fetch(started.port, "/only-on-the-branch.txt").await.is_some_and(|b| b.contains("branch content")) }).await;
        previews.stop("r9");
        until("the checkout to be removed", || async { !tree.exists() }).await;
        assert_eq!(previews.status("r9").unwrap().state, "stopped");
        let worktrees = git_out(&project, &["worktree", "list"]);
        assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
    }

    #[tokio::test]
    async fn a_dev_server_that_dies_is_reported_with_what_it_said() {
        use crate::preview::Previews;
        let tmp = repo("preview-fail");
        let project = tmp.0.real_path().unwrap();
        let previews = Previews::new(project.clone(), "echo cannot bind {port} >&2; exit 3".into());
        previews.start("r1", None).await.unwrap();
        until("the failure", || async { previews.status("r1").unwrap().state == "failed" }).await;
        let reason = previews.status("r1").unwrap().reason.unwrap();
        assert!(reason.contains("code 3") && reason.contains("cannot bind"), "{reason}");
        // No dev server and no page: the preview still opens, on a page listing the files.
        let none = Previews::new(project.clone(), String::new());
        assert!(none.available(), "no scripts means static files");
        let listed = none.start("r2", None).await.unwrap();
        assert_eq!((listed.state, listed.command.as_str()), ("running", "built-in static file server"));
        assert!(listed.reason.unwrap_or_default().contains("lists the project's files"));
        none.stop("r2");

        // A dev server that dies before it answers, in a project with a page: the files are
        // served instead, and the reason says why.
        std::fs::write(project.join("index.html"), "<h1>fallback</h1>").unwrap();
        let dying = Previews::new(project, "echo boom >&2; exit 4".into());
        dying.start("r3", None).await.unwrap();
        until("the static fallback", || async { dying.status("r3").is_some_and(|s| s.state == "running" && s.command.contains("static")) }).await;
        let fell = dying.status("r3").unwrap();
        assert!(fell.reason.as_deref().unwrap_or("").contains("serving the project's files instead"), "{fell:?}");
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", fell.port)).await.is_ok());
        dying.stop("r3");
        assert_eq!(dying.status("r3").unwrap().state, "stopped");
    }

    #[test]
    fn the_dev_command_falls_back_to_start_and_installs_missing_packages() {
        use crate::preview::dev_command;
        let tmp = repo("preview-scripts");
        let dir = tmp.0.as_path();
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"start":"node server.js","test":"node --test"}}"#).unwrap();
        assert_eq!(dev_command(dir, "", 4000).as_deref(), Some("npm run start"));
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^5"}}"#).unwrap();
        assert_eq!(
            dev_command(dir, "", 4000).as_deref(),
            Some("npm install --no-audit --no-fund --loglevel=error && npm run dev -- --port 4000 --host 127.0.0.1 --strictPort")
        );
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        assert_eq!(dev_command(dir, "", 4000).as_deref(), Some("npm run dev -- --port 4000 --host 127.0.0.1 --strictPort"));
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"test":"node --test"}}"#).unwrap();
        assert_eq!(dev_command(dir, "", 4000), None, "no script that serves: the static server takes it");
        assert_eq!(dev_command(dir, "serve -p {port}", 4000).as_deref(), Some("serve -p 4000"));
    }

    #[tokio::test]
    async fn a_project_with_no_dev_script_is_served_as_static_files() {
        use crate::preview::Previews;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = repo("preview-static");
        let project = tmp.0.real_path().unwrap();
        std::fs::create_dir_all(project.join("app")).unwrap();
        std::fs::write(project.join("app/index.html"), "<h1>hi</h1>").unwrap();
        let previews = Previews::new(project, String::new());
        let started = previews.start("s1", None).await.unwrap();
        assert_eq!(started.state, "running");
        let get = |path: &'static str| async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", started.port)).await.unwrap();
            stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut text = String::new();
            stream.read_to_string(&mut text).await.unwrap();
            text
        };
        assert!(get("/app/index.html").await.contains("<h1>hi</h1>"));
        assert!(get("/.git/HEAD").await.starts_with("HTTP/1.1 404"));
        previews.stop("s1");
        assert_eq!(previews.status("s1").unwrap().state, "stopped");
    }

    /// `pgrp` from `/proc/<pid>/stat`, the field after state and ppid.
    fn process_group_of(pid: u32) -> Option<u32> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = text.rsplit_once(')')?.1;
        rest.split_whitespace().nth(2)?.parse().ok()
    }

    #[tokio::test]
    async fn stopping_a_preview_kills_the_whole_process_group() {
        use crate::preview::Previews;
        if !have_python() {
            return;
        }
        let tmp = repo("preview-group");
        let project = tmp.0.real_path().unwrap();
        let pidfile = project.join("server.pid");
        let script = project.join("serve.py");
        // The shell traps SIGTERM and the server ignores SIGHUP, so killing only the shell
        // would leave the server up. The server records its own pid and sits in the shell's group.
        std::fs::write(
            &script,
            "import os, signal\n\
             from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler\n\
             signal.signal(signal.SIGHUP, signal.SIG_IGN)\n\
             open(os.environ['PIDFILE'], 'w').write(str(os.getpid()))\n\
             port = int(os.environ['PORT'])\n\
             ThreadingHTTPServer(('127.0.0.1', port), SimpleHTTPRequestHandler).serve_forever()\n",
        )
        .unwrap();
        let command = format!("PIDFILE='{}' python3 '{}' & trap 'exit 0' TERM; wait", pidfile.display(), script.display());
        let previews = Previews::new(project, command);
        let started = previews.start("r", None).await.unwrap();
        until("the preview", || async { fetch(started.port, "/").await.is_some() }).await;
        let child: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        let group = process_group_of(child).unwrap();
        assert_ne!(group, process_group_of(std::process::id()).unwrap(), "the dev server must not share the test's process group");
        previews.stop("r");
        until("the server process to die", || async { process_group_of(child).is_none() }).await;
        until("the port to close", || async { fetch(started.port, "/").await.is_none() }).await;
    }

    #[tokio::test]
    async fn dropping_the_preview_handle_stops_its_dev_server() {
        use crate::preview::Previews;
        if !have_python() {
            return;
        }
        let tmp = repo("preview-drop");
        let project = tmp.0.real_path().unwrap();
        let port = {
            let previews = Previews::new(project, STUB.into());
            let started = previews.start("r", None).await.unwrap();
            until("the preview to run", || async { previews.status("r").unwrap().state == "running" }).await;
            started.port
        };
        until("the port to close after the handle is dropped", || async { fetch(port, "/").await.is_none() }).await;
    }

    #[tokio::test]
    async fn a_second_start_returns_the_dev_server_already_running() {
        use crate::preview::Previews;
        if !have_python() {
            return;
        }
        let tmp = repo("preview-once");
        let project = tmp.0.real_path().unwrap();
        let marker = project.join("starts.txt");
        let command = format!("echo started >> '{}'; python3 -m http.server {{port}} --bind 127.0.0.1", marker.display());
        let previews = Arc::new(Previews::new(project, command));
        let (first, second) = tokio::join!(previews.start("run", None), previews.start("run", None));
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(first.port, second.port);
        assert_ne!(first.port, 0);
        assert_eq!(first.url, second.url);
        until("the preview to run", || async { previews.status("run").unwrap().state == "running" }).await;
        let started = std::fs::read_to_string(&marker).unwrap();
        assert_eq!(started.lines().filter(|line| *line == "started").count(), 1, "{started}");
    }

    #[tokio::test]
    async fn preview_serves_built_spa_and_restarts_cleanly() {
        use crate::preview::Previews;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = repo("preview-spa");
        let project = tmp.0.real_path().unwrap();
        std::fs::create_dir_all(project.join("dist/assets")).unwrap();
        std::fs::write(project.join("dist/index.html"), "<html><head></head><body><script src=\"/assets/app.js\"></script></body></html>").unwrap();
        std::fs::write(project.join("dist/assets/app.js"), "console.log('v1');").unwrap();

        let previews = Previews::new(project.clone(), String::new());
        let first = previews.start("spa", None).await.unwrap();
        assert_eq!(first.state, "running");
        assert_eq!(first.command, "built-in SPA file server");

        let get = |port: u16, path: &'static str| async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut text = String::new();
            stream.read_to_string(&mut text).await.unwrap();
            text
        };
        assert!(get(first.port, "/assets/app.js").await.contains("console.log('v1')"));
        assert!(get(first.port, "/dashboard/route").await.contains("<script src=\"/assets/app.js\">"));
        assert!(get(first.port, "/missing.js").await.starts_with("HTTP/1.1 404"));

        std::fs::write(project.join("dist/assets/app.js"), "console.log('v2');").unwrap();
        let restarted = previews.restart("spa", None).await.unwrap();
        assert_eq!(restarted.state, "running");
        assert!(get(restarted.port, "/assets/app.js").await.contains("console.log('v2')"));
        previews.stop("spa");
    }

    #[tokio::test]
    async fn preview_restart_endpoint_picks_up_merged_project_root() {
        let tmp = seeded("preview-merged-root");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        client.token = Some(client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string());

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "mr", "plan": planned, "yes": true })).await;
        client.settled("mr", "done").await;

        let (st_start, started) = client.post("/api/runs/mr/preview", json!({})).await;
        assert_eq!(st_start, 202, "{started}");
        let p1 = started["port"].as_u64().unwrap() as u16;
        until("first preview running", || async { client.get("/api/runs/mr/preview").await.1["state"] == "running" }).await;

        let (st_restart, restarted) = client.post("/api/runs/mr/preview/restart", json!({})).await;
        assert_eq!(st_restart, 202, "{restarted}");
        let p2 = restarted["port"].as_u64().unwrap() as u16;
        until("restarted preview running", || async { client.get("/api/runs/mr/preview").await.1["state"] == "running" }).await;
        assert!(fetch(p2, "/").await.is_some());
        if p1 != p2 {
            until("old port closed", || async { fetch(p1, "/").await.is_none() }).await;
        }
        client.post("/api/runs/mr/preview/stop", json!({})).await;
    }

    #[tokio::test]
    async fn preview_proxy_rewrites_redirects_and_forwards_query_params() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = seeded("proxy-redirect");
        std::fs::create_dir_all(tmp.0.join("app")).unwrap();
        std::fs::write(tmp.0.join("app/index.html"), "<html><head></head><body><h1>App</h1></body></html>").unwrap();
        git(&tmp.0, &["add", "-A"]);
        git(&tmp.0, &["commit", "-q", "-m", "add app index"]);
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let token = client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string();
        client.token = Some(token.clone());

        let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
        client.post("/api/runs", json!({ "id": "redir", "plan": planned, "yes": true })).await;
        client.settled("redir", "done").await;

        let (st_start, _) = client.post("/api/runs/redir/preview", json!({})).await;
        assert_eq!(st_start, 202);
        until("preview running", || async { client.get("/api/runs/redir/preview").await.1["state"] == "running" }).await;

        let mut stream = tokio::net::TcpStream::connect(&client.addr).await.unwrap();
        let req = format!("GET /api/runs/redir/preview/proxy/?token={token}&view=1 HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", client.addr);
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, _) = raw.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 307"), "expected 307 redirect, got:\n{head}");
        let loc_line = head.lines().find(|l| l.to_ascii_lowercase().starts_with("location:")).unwrap_or("");
        assert!(
            loc_line.contains("/api/runs/redir/preview/proxy/app/index.html") && loc_line.contains(&format!("token={token}")),
            "redirect Location was not rewritten cleanly: {loc_line}"
        );
        let loc_path = loc_line.split_once(':').unwrap().1.trim();
        let mut follow = tokio::net::TcpStream::connect(&client.addr).await.unwrap();
        let req2 = format!("GET {loc_path}&view=1 HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", client.addr);
        follow.write_all(req2.as_bytes()).await.unwrap();
        let mut raw2 = String::new();
        follow.read_to_string(&mut raw2).await.unwrap();
        assert!(raw2.starts_with("HTTP/1.1 200") && raw2.contains("<h1>App</h1>"), "expected followed proxy response, got:\n{raw2}");
        client.post("/api/runs/redir/preview/stop", json!({})).await;
    }

    #[tokio::test]
    async fn project_server_lifecycle_starts_proxies_and_stops() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = seeded("project-server-api");
        std::fs::create_dir_all(tmp.0.join("dist")).unwrap();
        std::fs::write(tmp.0.join("dist/index.html"), "<html><body><h1>Workspace Dev Server</h1></body></html>").unwrap();
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let token = client.post("/api/pair", json!({ "code": code })).await.1["token"].as_str().unwrap().to_string();
        client.token = Some(token.clone());

        let (st_get, init) = client.get("/api/server").await;
        assert_eq!(st_get, 200);
        assert_eq!(init["state"], "none");

        let (st_start, started) = client.post("/api/server/start", json!({})).await;
        assert_eq!(st_start, 202, "{started}");
        until("project server running", || async { client.get("/api/server").await.1["state"] == "running" }).await;

        let (_, info) = client.get("/api/server").await;
        let port = info["port"].as_u64().unwrap() as u16;
        assert!(fetch(port, "/").await.is_some());

        let mut stream = tokio::net::TcpStream::connect(&client.addr).await.unwrap();
        let req = format!("GET /api/server/proxy/?token={token} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", client.addr);
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        assert!(raw.starts_with("HTTP/1.1 200") && raw.contains("Workspace Dev Server"), "unexpected proxy response:\n{raw}");

        let (st_stop, stopped) = client.post("/api/server/stop", json!({})).await;
        assert_eq!(st_stop, 200, "{stopped}");
        assert_eq!(stopped["state"], "stopped");
    }

    #[tokio::test]
    async fn ship_targets_preview_capture_metadata_and_live_osv_parser_work() {
        let tmp = seeded("api-ship-and-visual-capture");
        std::fs::write(
            tmp.0.join("package.json"),
            r#"{"name":"tm-demo-pkg","version":"1.0.0","private":false}"#,
        )
        .unwrap();
        let (_server, mut client, code) = server(&tmp, &World::new(Mode::Write)).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // 1. Ship inspect lists npm target & git status; publish refuses dirty tree by default
        let (st_ship, ship) = client.get("/api/ship").await;
        assert_eq!(st_ship, 200, "{ship}");
        assert!(
            ship["targets"].as_array().unwrap().iter().any(|t| t["id"] == "npm" && t["name"] == "tm-demo-pkg"),
            "{ship}"
        );
        let (st_pub, pub_err) = client.post("/api/ship/publish", json!({ "target": "npm" })).await;
        assert_eq!(st_pub, 409, "{pub_err}");
        assert!(pub_err["error"].as_str().unwrap().contains("uncommitted"), "{pub_err}");

        // 2. Preview capture preserves Design Mode 2.0 instruction note & region rect
        let planned = serde_json::to_value(plan(&[("ui", &[])])).unwrap();
        let (st_run, _) = client.post("/api/runs", json!({ "id": "vis1", "plan": planned, "yes": true })).await;
        assert_eq!(st_run, 202);
        let _ = client.settled("vis1", "done").await;
        let (st_cap, cap) = client
            .post(
                "/api/runs/vis1/preview/capture",
                json!({
                    "selector": ".hero-card [region 240x120]",
                    "outer_html": "<div class=\"hero-card\">Hi</div>",
                    "styles": { "width": "240px", "height": "120px" },
                    "path": "/",
                    "note": "Tighten card padding on desktop",
                    "region": { "x": 10, "y": 20, "width": 240, "height": 120 }
                }),
            )
            .await;
        assert_eq!(st_cap, 200, "{cap}");
        assert_eq!(cap["note"], "Tighten card padding on desktop");
        assert_eq!(cap["region"]["width"], 240);

        // 3. Live OSV response parser parses structured vulnerability records
        let osv_sample = json!({
            "vulns": [{
                "id": "GHSA-test-1234",
                "summary": "Prototype pollution in test fixture",
                "database_specific": { "severity": "CRITICAL" }
            }]
        });
        let parsed = crate::supply_chain::parse_osv_response_advisories(&osv_sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "GHSA-test-1234");
        assert_eq!(parsed[0].severity, "critical");
    }

    #[tokio::test]
    async fn two_mode_cancel_escalates_and_resumes_a_cancelled_run_keeping_passed_pages() {
        let tmp = seeded("api-two-mode-cancel");
        // Worker blocks on a barrier nobody else reaches, proving Force interrupts it immediately.
        let barrier = Arc::new(Barrier::new(2));
        let blocked_world = World::new(Mode::Parallel(Some(barrier)));
        let (_server, mut client, code) = server(&tmp, &blocked_world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let planned = serde_json::to_value(plan(&[("a", &[]), ("b", &[])])).unwrap();
        let (status, made) = client.post("/api/runs", json!({ "id": "stop", "plan": planned, "yes": true, "parallel": 1 })).await;
        assert_eq!(status, 202, "{made}");

        // Wait until worker `a` is actively inside the blocked call.
        for _ in 0..200 {
            if blocked_world.inflight.load(Ordering::SeqCst) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(blocked_world.inflight.load(Ordering::SeqCst) >= 1, "worker never started");

        // 1. First cancel with explicit graceful mode sets `cancelling: "graceful"` without killing `a`.
        let (status, first) = client.post("/api/runs/stop/cancel", json!({ "mode": "graceful" })).await;
        assert_eq!(status, 202, "{first}");
        assert_eq!(first["mode"], "graceful");
        let (_, draining) = client.get("/api/runs/stop").await;
        assert_eq!(draining["active"], true, "{draining}");
        assert_eq!(draining["cancelling"], "graceful", "{draining}");

        // 2. A repeat cancel (with empty body) auto-escalates to `force` and interrupts `a` immediately.
        let (status, second) = client.call("POST", "/api/runs/stop/cancel", None).await;
        assert_eq!(status, 202, "{second}");
        assert_eq!(second["mode"], "force");
        let cancelled = client.settled("stop", "failed").await;
        assert_eq!(cancelled["cancelled"], true, "{cancelled}");
        assert!(cancelled["cancelling"].is_null(), "{cancelled}");

        // 3. Now start a fresh server with Mode::Write on the same repo and resume the cancelled run!
        drop(_server);
        let write_world = World::new(Mode::Write);
        let (_server2, mut client2, code2) = server(&tmp, &write_world).await;
        let (_, paired2) = client2.post("/api/pair", json!({ "code": code2 })).await;
        client2.token = Some(paired2["token"].as_str().unwrap().to_string());

        let (status, resumed) = client2.post("/api/runs/stop/resume", json!({})).await;
        assert_eq!(status, 202, "{resumed}");
        let done = client2.settled("stop", "done").await;
        assert_eq!(done["cancelled"], false, "{done}");
        assert!(tmp.0.join("app/a/page.ts").is_file() && tmp.0.join("app/b/page.ts").is_file());
    }

    #[tokio::test]
    async fn studio_endpoints_atlas_doctor_policy_plan_edit_checkpoints_fork_and_redacted_bundle() {
        let tmp = seeded("studio-api");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // 1. Living Codebase Atlas
        let (status, atlas) = client.get("/api/atlas?refresh=1").await;
        assert_eq!(status, 200, "{atlas}");
        assert!(atlas["atlas"]["total_files"].as_u64().unwrap_or(0) >= 1, "{atlas}");
        assert!(tmp.0.join(".taskmaster/atlas.json").is_file());

        // 2. Preflight Doctor
        let (status, doc) = client.get("/api/doctor").await;
        assert_eq!(status, 200, "{doc}");
        assert!(doc["doctor"]["checks"].as_array().is_some_and(|c| !c.is_empty()), "{doc}");

        // 3. Policy-as-Code GET + POST (repo_file: true writes taskmaster.policy.toml)
        let (status, pol) = client.get("/api/policy").await;
        assert_eq!(status, 200, "{pol}");
        assert!(pol["policy"]["denied_globs"].as_array().is_some());

        let (status, saved_pol) = client
            .post(
                "/api/policy",
                json!({
                    "repo_file": true,
                    "policy": {
                        "protected_globs": ["src/auth/**"],
                        "denied_globs": [".env", ".env.*"],
                        "allowed_fetch_hosts": [],
                        "denied_fetch_hosts": ["evil.example"],
                        "max_run_cost_usd": 5.0,
                        "daily_budget_usd": 20.0,
                        "require_cross_family_review": true,
                        "redact_patterns": ["SUPER_SECRET_MARKER_999"]
                    }
                }),
            )
            .await;
        assert_eq!(status, 200, "{saved_pol}");
        assert_eq!(saved_pol["source"], "taskmaster.policy.toml");
        assert!(tmp.0.join("taskmaster.policy.toml").is_file());

        // Invalid negative cap is rejected.
        let (bad_status, _) = client
            .post(
                "/api/policy",
                json!({ "policy": { "max_run_cost_usd": -1.0 } }),
            )
            .await;
        assert_eq!(bad_status, 400);

        // 4. Create a run awaiting approval, edit plan interactively, then approve.
        let mut edited_plan = plan(&[("a", &[]), ("b", &[])]);
        let (status, created) = client
            .post("/api/runs", json!({ "id": "studio", "plan": edited_plan, "yes": false }))
            .await;
        assert_eq!(status, 202, "{created}");
        let awaiting = client.settled("studio", "awaiting_approval").await;
        assert_eq!(awaiting["phase"], "awaiting_approval");

        // Cyclic plan edit is rejected with 400.
        let mut cyclic = edited_plan.clone();
        cyclic.pages[0].depends_on = vec!["b".into()];
        cyclic.pages[1].depends_on = vec!["a".into()];
        let (cyc_status, _) = client.post("/api/runs/studio/plan", json!({ "plan": cyclic })).await;
        assert_eq!(cyc_status, 400);

        // Valid plan edit updates brief and dependency edge.
        edited_plan.pages[0].brief = "Build page a with custom SUPER_SECRET_MARKER_999 and sk-ant-api03-abcdefghijklmnopqrstuvwx".into();
        edited_plan.pages[1].depends_on = vec!["a".into()];
        let (edit_status, updated) = client.post("/api/runs/studio/plan", json!({ "plan": edited_plan })).await;
        assert_eq!(edit_status, 200, "{updated}");
        assert_eq!(updated["plan"]["pages"][1]["depends_on"], json!(["a"]));

        // Approve & let it complete.
        let (app_status, _) = client.post("/api/runs/studio/approve", json!({})).await;
        assert_eq!(app_status, 202);
        let done = client.settled("studio", "done").await;
        assert_eq!(done["phase"], "done");

        // 5. Checkpoints endpoint returns committed unit milestones.
        let (cp_status, cps) = client.get("/api/runs/studio/checkpoints").await;
        assert_eq!(cp_status, 200, "{cps}");
        assert!(
            cps["checkpoints"].as_array().is_some_and(|list| !list.is_empty()),
            "expected at least one checkpoint: {cps}"
        );

        // 6. Bundle endpoint exports tmrun/v1 with cache_economics and secret redaction!
        let (b_status, bundle) = client.get("/api/runs/studio/bundle").await;
        assert_eq!(b_status, 200, "{bundle}");
        assert_eq!(bundle["format"], "tmrun/v1");
        assert!(bundle["cache_economics"]["total_cost_usd"].is_number());
        let bundle_text = serde_json::to_string(&bundle).unwrap();
        assert!(!bundle_text.contains("SUPER_SECRET_MARKER_999"), "custom policy pattern leaked: {bundle_text}");
        assert!(!bundle_text.contains("sk-ant-api03-abcdefghijklmnopqrstuvwx"), "API key leaked: {bundle_text}");
        assert!(bundle_text.contains("•••"), "expected redaction marker in bundle");

        // 7. Fork endpoint creates and runs a forked run.
        let (f_status, forked) = client
            .post("/api/runs/studio/fork", json!({ "id": "studio-fork", "yes": true, "max_cost_usd": 2.0 }))
            .await;
        assert_eq!(f_status, 202, "{forked}");
        assert_eq!(forked["id"], "studio-fork");
        assert_eq!(forked["forked_from"], "studio");
        let fork_done = client.settled("studio-fork", "done").await;
        assert_eq!(fork_done["phase"], "done");
    }

    #[tokio::test]
    async fn ops_endpoints_and_idempotency_middleware_work_end_to_end() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = repo("ops-e2e");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code, "name": "ops" })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // 1. Prometheus /metrics endpoint (public text/plain)
        let (m_status, metrics_text) = client.text("/metrics").await;
        assert_eq!(m_status, 200);
        assert!(metrics_text.contains("taskmaster_active_runs"));

        // 2. Monthly spend + egress log + GC
        let (s_status, spend) = client.get("/api/metrics/spend?threshold=50").await;
        assert_eq!(s_status, 200, "{spend}");
        assert_eq!(spend["spend"]["alert_triggered"], false);

        let (e_status, egress) = client.get("/api/egress?limit=10").await;
        assert_eq!(e_status, 200, "{egress}");
        assert!(egress["entries"].is_array());

        let (gc_status, gc) = client.post("/api/gc", json!({ "max_runs": 10 })).await;
        assert_eq!(gc_status, 200, "{gc}");
        assert!(gc["gc"]["removed_runs"].is_array());

        // 3. Idempotency-Key deduplication on POST /api/schedules
        let post_with_key = |addr: String, token: String, key: &'static str, body: String| async move {
            let mut stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
            let req = format!(
                "POST /api/schedules HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nauthorization: Bearer {token}\r\nidempotency-key: {key}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
            let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
            (status, serde_json::from_str::<Value>(rest).unwrap_or(Value::Null))
        };
        let token = client.token.clone().unwrap();
        let sched_body = json!({ "name": "Nightly audit", "schedule": "nightly", "prompt": "Run checks" }).to_string();
        let (st1, r1) = post_with_key(client.addr.clone(), token.clone(), "idem-sched-1", sched_body.clone()).await;
        let (st2, r2) = post_with_key(client.addr.clone(), token.clone(), "idem-sched-1", sched_body).await;
        assert_eq!(st1, 200, "{r1}");
        assert_eq!(st2, 200, "{r2}");
        assert_eq!(r1["schedule"]["id"], r2["schedule"]["id"]);
        let (_, listed_scheds) = client.get("/api/schedules").await;
        assert_eq!(listed_scheds["schedules"].as_array().unwrap().len(), 1);
        assert!(listed_scheds["schedules"][0]["next_run_at"].is_string());

        // 3b. Toggle & trigger one-shot project schedule cleanly via HTTP API
        let sid = r1["schedule"]["id"].as_str().unwrap();
        let (st_t, tog) = client.post(&format!("/api/schedules/{sid}/toggle"), json!({ "enabled": false })).await;
        assert_eq!(st_t, 200, "{tog}");
        assert_eq!(tog["schedule"]["enabled"], false);
        let (st_o, once_sched) = client
            .post(
                "/api/schedules",
                json!({ "name": "One-shot check", "kind": "once", "when": "20m", "prompt": "Verify checks" }),
            )
            .await;
        assert_eq!(st_o, 200, "{once_sched}");
        assert_eq!(once_sched["schedule"]["kind"], "once");
        assert!(once_sched["schedule"]["run_at"].is_string());
        let once_id = once_sched["schedule"]["id"].as_str().unwrap();
        let _ = client.post(&format!("/api/schedules/{once_id}/remove"), json!({})).await;

        // 3c. Computer routines & future self-scheduled tasks HTTP API
        let (rt_st, rt_once) = client
            .post(
                "/api/computer/routines",
                json!({
                    "name": "Test future ping",
                    "kind": "once",
                    "when": "15m",
                    "prompt": "Check browser notification",
                    "mode": "virtual"
                }),
            )
            .await;
        assert_eq!(rt_st, 200, "{rt_once}");
        let rt_id = rt_once["routine"]["id"].as_str().unwrap().to_string();
        assert_eq!(rt_once["routine"]["kind"], "once");
        assert!(rt_once["routine"]["next_run_at"].is_string());

        let (rt_list_st, rt_list) = client.get("/api/computer/routines").await;
        assert_eq!(rt_list_st, 200, "{rt_list}");
        assert!(
            rt_list["routines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"].as_str() == Some(rt_id.as_str()))
        );
        let (rt_tog_st, rt_tog) = client
            .post(&format!("/api/computer/routines/{rt_id}/toggle"), json!({ "enabled": false }))
            .await;
        assert_eq!(rt_tog_st, 200, "{rt_tog}");
        assert_eq!(rt_tog["routine"]["enabled"], false);
        let (rt_rm_st, rt_rm) = client.post(&format!("/api/computer/routines/{rt_id}/remove"), json!({})).await;
        assert_eq!(rt_rm_st, 200, "{rt_rm}");
        assert_eq!(rt_rm["removed"], true);

        let (cs_st, cs_body) = client.get("/api/computer/settings").await;
        assert_eq!(cs_st, 200, "{cs_body}");
        assert!(cs_body["settings"]["strict_verification"].is_boolean());
        let (mac_st, mac_body) = client.get("/api/computer/macros").await;
        assert_eq!(mac_st, 200, "{mac_body}");
        assert!(mac_body["macros"].is_array());

        // 4. Remote runners & environments never leak tokens in API JSON
        let (r_status, runner) = client
            .post(
                "/api/runners",
                json!({ "name": "gpu-box", "url": "http://127.0.0.1:9999", "token": "super-secret-runner-tok" }),
            )
            .await;
        assert_eq!(r_status, 200, "{runner}");
        let runner_text = serde_json::to_string(&runner).unwrap();
        assert!(!runner_text.contains("super-secret-runner-tok"));
        assert_eq!(runner["runner"]["has_token"], true);

        let (env_status, env_res) = client
            .post(
                "/api/environments",
                json!({ "name": "staging-vm", "url": "http://127.0.0.1:9998", "token": "env-secret-tok" }),
            )
            .await;
        assert_eq!(env_status, 200, "{env_res}");
        assert!(!serde_json::to_string(&env_res).unwrap().contains("env-secret-tok"));

        // 5. User MCP servers keep secret_env out of API JSON
        let (mcp_status, mcp) = client
            .post(
                "/api/mcp",
                json!({
                    "name": "postgres",
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-postgres"],
                    "roles": ["worker"],
                    "secret_env": { "PGPASSWORD": "db-password-999" }
                }),
            )
            .await;
        assert_eq!(mcp_status, 200, "{mcp}");
        assert!(!serde_json::to_string(&mcp).unwrap().contains("db-password-999"));
        assert_eq!(mcp["server"]["secret_env_keys"], json!(["PGPASSWORD"]));

        // 6. Notifications config validation & save
        let (n_bad, _) = client
            .post("/api/notifications", json!({ "desktop": false, "webhook_url": "http://evil.example/hook" }))
            .await;
        assert_eq!(n_bad, 400);
        let (n_ok, notif) = client
            .post("/api/notifications", json!({ "desktop": true, "webhook_url": "https://hooks.example.com/tm", "on_approval": true, "on_limit": true, "on_finish": true }))
            .await;
        assert_eq!(n_ok, 200, "{notif}");

        // 7. Issue URL parser, attachments, stratified scorecard, and eval suite
        let (i_status, parsed) = client
            .post("/api/issues/parse", json!({ "url": "https://github.com/acme/app/issues/77" }))
            .await;
        assert_eq!(i_status, 200, "{parsed}");
        assert_eq!(parsed["issue"]["number"], 77);
        assert_eq!(parsed["closing_link"], "Closes #77 (https://github.com/acme/app/issues/77)");

        let (a_status, att) = client
            .post(
                "/api/runs/demo-att/attachments",
                json!({ "name": "mockup.png", "mime": "image/png", "data_base64": "iVBORw0KGgo=" }),
            )
            .await;
        assert_eq!(a_status, 200, "{att}");
        let (al_status, listed_att) = client.get("/api/runs/demo-att/attachments").await;
        assert_eq!(al_status, 200, "{listed_att}");
        assert_eq!(listed_att["attachments"].as_array().unwrap().len(), 1);

        let (sc_status, strat) = client.get("/api/scorecard/stratified").await;
        assert_eq!(sc_status, 200, "{strat}");
        assert!(strat["slices"].is_array());

        let (ev_status, suite) = client.get("/api/eval/suite").await;
        assert_eq!(ev_status, 200, "{suite}");
        assert!(suite["tasks"].is_array());
    }

    #[tokio::test]
    async fn direct_agent_mode_skips_approval_and_supports_local_or_held_worktree() {
        let tmp = seeded("api-agent-direct");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        // Local checkout mode + Direct Agent (`yes: false` must NOT pause in awaiting_approval).
        let (st, made) = client
            .post(
                "/api/runs",
                json!({
                    "id": "agent-local",
                    "prompt": "Add a greeting helper in src/greet.ts",
                    "mode": "agent",
                    "workspace": "local",
                    "yes": false,
                    "attachments": [{ "name": "spec.txt", "mime": "text/plain", "data_base64": "aGVsbG8=" }]
                }),
            )
            .await;
        assert_eq!(st, 202, "{made}");
        let done = client.settled("agent-local", "done").await;
        assert_eq!(done["workspace_mode"], "local", "{done}");
        assert!(done["branch"].is_null(), "{done}");
        let (_, atts) = client.get("/api/runs/agent-local/attachments").await;
        assert_eq!(atts["attachments"].as_array().unwrap().len(), 1, "{atts}");

        // Held Worktree mode keeps branch open for PR without auto-merging.
        let (st2, made2) = client
            .post(
                "/api/runs",
                json!({
                    "id": "agent-pr",
                    "prompt": "Update footer copy",
                    "mode": "agent",
                    "workspace": "worktree",
                    "hold": true,
                    "yes": false
                }),
            )
            .await;
        assert_eq!(st2, 202, "{made2}");
        let done2 = client.settled("agent-pr", "done").await;
        assert_eq!(done2["workspace_mode"], "worktree", "{done2}");
        assert_eq!(done2["hold"], true, "{done2}");
        assert_eq!(done2["merged"], false, "{done2}");
        assert_eq!(done2["branch"], "taskmaster/agent-pr", "{done2}");
    }

    #[tokio::test]
    async fn fork_run_branches_from_checkpoint_sha_and_swarm_board_tracks_workers() {
        let tmp = seeded("api-fork-swarm");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (st, _) = client
            .post("/api/runs", json!({ "id": "src-run", "prompt": "Build header module", "mode": "agent" }))
            .await;
        assert_eq!(st, 202);
        client.settled("src-run", "done").await;

        let (_, ckpts) = client.get("/api/runs/src-run/checkpoints").await;
        let head_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();

        // Invalid checkpoint SHA is rejected cleanly.
        let (bad_st, _) = client
            .post("/api/runs/src-run/fork", json!({ "checkpoint_sha": "deadbeefdeadbeefdeadbeef" }))
            .await;
        assert_eq!(bad_st, 400);

        // Valid checkpoint SHA propagates into base_ref on forked run.
        let sha_to_use = ckpts["checkpoints"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|c| c["sha"].as_str())
            .map(str::to_string)
            .unwrap_or(head_sha);
        let (fk_st, forked) = client
            .post(
                "/api/runs/src-run/fork",
                json!({
                    "id": "forked-run",
                    "checkpoint_sha": sha_to_use,
                    "mode": "agent",
                    "hold": true,
                    "note": "Try an alternative implementation"
                }),
            )
            .await;
        assert_eq!(fk_st, 202, "{forked}");
        assert_eq!(forked["base_ref"], sha_to_use, "{forked}");
        let f_done = client.settled("forked-run", "done").await;
        assert_eq!(f_done["hold"], true);

        // Swarm board supports title, post, add worker, and kill cleanly.
        let (t_st, t_board) = client
            .post("/api/runs/src-run/swarm", json!({ "action": "title", "title": "API Cleanup" }))
            .await;
        assert_eq!(t_st, 200, "{t_board}");
        assert_eq!(t_board["title"], "API Cleanup");

        let (p_st, p_board) = client
            .post("/api/runs/src-run/swarm", json!({ "action": "post", "message": "Check exports" }))
            .await;
        assert_eq!(p_st, 200, "{p_board}");
        assert_eq!(p_board["posts"].as_array().unwrap().len(), 1);

        let (a_st, a_board) = client
            .post(
                "/api/runs/src-run/swarm",
                json!({ "action": "add", "name": "audit-helper", "brief": "Inspect exports", "workspace": "inherit" }),
            )
            .await;
        assert_eq!(a_st, 200, "{a_board}");
        assert!(a_board["workers"]["audit-helper"].is_object(), "{a_board}");

        let (k_st, k_board) = client
            .post("/api/runs/src-run/swarm", json!({ "action": "kill", "worker": "audit-helper" }))
            .await;
        assert_eq!(k_st, 200, "{k_board}");
        assert_eq!(k_board["workers"]["audit-helper"]["state"], "killed");
    }

    #[tokio::test]
    async fn interactions_filter_by_run_and_resolve_with_value() {
        let tmp = repo("api-interact");
        let world = World::new(Mode::Write);
        let (_server, mut client, code) = server(&tmp, &world).await;
        let (_, paired) = client.post("/api/pair", json!({ "code": code })).await;
        client.token = Some(paired["token"].as_str().unwrap().to_string());

        let (i1, rx1) = crate::agent_tools::InteractionBroker::global().open(
            "run-a",
            "question",
            "Pick framework?".into(),
            vec!["Vite".into(), "Next".into()],
            None,
        );
        let (i2, _rx2) = crate::agent_tools::InteractionBroker::global().open(
            "run-b",
            "question",
            "Other run?".into(),
            vec![],
            None,
        );

        let (st, list_a) = client.get("/api/interactions?run=run-a").await;
        assert_eq!(st, 200, "{list_a}");
        let items_a = list_a["interactions"].as_array().unwrap();
        assert!(items_a.iter().any(|x| x["id"] == i1.id), "{list_a}");
        assert!(!items_a.iter().any(|x| x["id"] == i2.id), "{list_a}");

        let (rst, res) = client
            .post(&format!("/api/interactions/{}", i1.id), json!({ "value": "Vite" }))
            .await;
        assert_eq!(rst, 200, "{res}");
        assert_eq!(rx1.await.unwrap(), "Vite");
        crate::agent_tools::InteractionBroker::global().cancel(&i2.id);
    }

}

mod commons_service {
    //! The daemon against the real Commons service, with its database in memory.

    use std::collections::HashMap;

    use super::*;
    use crate::auth::{AccountAuth, Auth};
    use crate::commons::HttpCommons;
    use tm_commons::db::{Db, Identity, Memory, Status};
    use tm_dictionary::CommonsRemote;

    const SEED: [u8; 32] = [11; 32];

    async fn service() -> (String, Arc<Memory>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let vars: HashMap<&str, String> = [
            ("TM_COMMONS_URL", base.clone()),
            ("DATABASE_URL", "memory".to_string()),
            ("TM_COMMONS_SIGNING_KEY", tm_token::Signer::seed_from(&SEED).unwrap()),
            ("TM_COMMONS_SESSION_SECRET", "0123456789abcdef0123456789abcdef".to_string()),
            ("GITHUB_CLIENT_ID", "id".to_string()),
            ("GITHUB_CLIENT_SECRET", "secret".to_string()),
        ]
        .into_iter()
        .collect();
        let config = tm_commons::Config::from_vars(|name| vars.get(name).cloned()).unwrap();
        let db = Arc::new(Memory::default());
        let app = Arc::new(tm_commons::App::new(config, db.clone()).unwrap());
        tokio::spawn(async move { axum::serve(listener, tm_commons::router(app)).await.unwrap() });
        (base, db)
    }

    #[tokio::test]
    async fn entries_go_to_the_commons_come_back_reviewed_earn_a_pass_rate_and_can_be_withdrawn() {
        let (base, db) = service().await;
        let ana = db
            .upsert_user(&Identity { provider: "github".into(), subject: "1".into(), login: Some("ana".into()), email: None, name: None })
            .await
            .unwrap();
        let token = format!("tmc_{}", "ab".repeat(24));
        db.add_token(ana.id, &crate::secret::fingerprint(&token), "laptop").await.unwrap();

        let tmp = repo("commons-service");
        let mine = LocalStore::open(tmp.0.join("mine")).unwrap();
        mine.publish("card", EntryKind::Pattern, "a card", "export const Card = 1;\n", "next@15").unwrap();
        let card = mine.get("card").unwrap().unwrap();

        // Sharing is off unless asked for.
        let quiet = HttpCommons::new(&base, &token).sharing(false);
        let (shared, sent) = (HttpCommons::new(&base, &token).sharing(true), card.clone());
        tokio::task::spawn_blocking(move || {
            quiet.push(&sent).unwrap();
            shared.push(&sent).unwrap();
        })
        .await
        .unwrap();
        assert_eq!(db.submissions(Status::Pending).await.unwrap().len(), 1);

        // Nobody gets it until a moderator approves it.
        let theirs = LocalStore::open(tmp.0.join("theirs")).unwrap();
        let pull = |store: LocalStore| {
            let remote = HttpCommons::new(&base, "");
            async move { tokio::task::spawn_blocking(move || remote.pull(&store).unwrap()).await.unwrap() }
        };
        assert_eq!(pull(theirs.clone()).await, 0);
        db.review("card", &card.hash, Status::Approved, ana.id, None).await.unwrap();
        assert_eq!(pull(theirs.clone()).await, 1);
        let arrived = theirs.get("card").unwrap().unwrap();
        assert_eq!(arrived.tier, DictTier::Commons);

        // A run that used it reports back, and its pass rate is earned there.
        let reporter = HttpCommons::new(&base, &token);
        let used = arrived.clone();
        tokio::task::spawn_blocking(move || reporter.report(&used, true).unwrap()).await.unwrap();
        assert_eq!(db.submission("card", &card.hash).await.unwrap().unwrap().passes, 1);

        // Withdrawn: the next pull deletes it here.
        db.review("card", &card.hash, Status::Rejected, ana.id, Some("unsafe")).await.unwrap();
        assert_eq!(pull(theirs.clone()).await, 0);
        assert!(theirs.get("card").unwrap().is_none());
    }

    #[tokio::test]
    async fn a_daemon_lets_in_a_listed_account_with_a_token_from_the_service() {
        let (base, _db) = service().await;
        let signer = tm_token::Signer::from_seed(&tm_token::Signer::seed_from(&SEED).unwrap()).unwrap();
        let token = |login: &str| {
            signer.sign(&tm_token::Claims {
                iss: base.clone(),
                sub: format!("github:{login}-id"),
                aud: tm_token::DAEMON_AUDIENCE.into(),
                iat: tm_token::now(),
                exp: tm_token::now() + 600,
                login: Some(login.into()),
                email: None,
                name: None,
            })
        };
        let auth = AccountAuth::new(&base, vec!["github:naren".into()]);
        // The keys are fetched in the background.
        let mut seen = None;
        for _ in 0..100 {
            seen = auth.identify(&token("naren"));
            if seen.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(seen.unwrap().id, "github:naren-id");
        assert!(auth.identify(&token("someone")).is_none());
        assert_eq!(auth.describe()["sign_in"], base.as_str());
    }
}

#[cfg(test)]
mod role_defaults {
    use serde_json::json;

    #[test]
    fn no_role_has_a_built_in_harness() {
        let roles = crate::Roles::default();
        assert_eq!(roles.missing().len(), 5);
        let settings: crate::settings::Settings = serde_json::from_str(r#"{"roles":{"master":"claude"}}"#).unwrap();
        assert_eq!((settings.roles.master.as_str(), settings.roles.worker.as_str()), ("claude", ""));
    }

    #[test]
    fn a_run_takes_the_request_over_the_saved_choice_and_names_what_is_missing() {
        let saved = json!({ "master": "claude", "worker": "grok" });
        let chosen = json!({ "worker": "codex", "mid": "opencode", "reviewer": "agy", "verifier": "agy" });
        let roles = crate::Roles::resolve(saved.as_object().unwrap(), chosen.as_object().unwrap()).unwrap();
        assert_eq!((roles.master.as_str(), roles.worker.as_str(), roles.mid.as_str()), ("claude", "codex", "opencode"));
        let err = crate::Roles::resolve(saved.as_object().unwrap(), &Default::default()).unwrap_err().to_string();
        assert!(err.contains("mid, reviewer, verifier"), "{err}");
    }

    #[test]
    fn default_worker_time_limit_is_unlimited() {
        assert_eq!(crate::settings::DEFAULT_AGENT_SECS, 0);
        let cfg = crate::Config::new(std::path::PathBuf::from("/tmp"));
        assert_eq!(cfg.timeout, crate::settings::NO_LIMIT);
    }

    #[test]
    fn plan_json_accepts_summary_workers_alias_and_per_worker_context() {
        let raw = r#"{
            "summary": "Build auth and billing in parallel",
            "workers": [
                {
                    "id": "auth",
                    "owned_glob": "src/auth/**",
                    "brief": "Implement JWT middleware and login route.",
                    "context": "Use argon2 for hashing and export requireAuth from src/auth/index.ts."
                },
                {
                    "id": "billing",
                    "owned_glob": "src/billing/**",
                    "brief": "Implement Stripe webhook handler.",
                    "context": "Reuse UserId from contracts/types.ts.",
                    "depends_on": ["auth"]
                }
            ]
        }"#;
        let (plan, _) = crate::reply::parse_plan(raw).unwrap();
        assert_eq!(plan.summary, "Build auth and billing in parallel");
        assert_eq!(plan.pages.len(), 2);
        assert_eq!(plan.pages[0].context, "Use argon2 for hashing and export requireAuth from src/auth/index.ts.");
        assert_eq!(plan.pages[1].context, "Reuse UserId from contracts/types.ts.");
        assert_eq!(plan.pages[1].depends_on, vec!["auth".to_string()]);
    }
}

#[tokio::test]
async fn direct_fast_path_skips_master_planning_for_scoped_edits_and_keeps_approval_gate() {
    let tmp = repo("fast-path");
    std::fs::create_dir_all(tmp.0.join("src")).unwrap();
    std::fs::write(tmp.0.join("src/greet.ts"), "export function hello(name: string) { return `Helo ${name}`; }\n").unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "seed existing repo"]);

    // With `yes: false`, the Direct Fast-Path synthesizes the plan with 0 planner calls
    // and still pauses at the approval gate.
    let world = World::new(Mode::Write);
    let paused = run(prompt_config(&tmp.0, "Fix the typo in src/greet.ts", false), &world).await.unwrap();
    assert!(matches!(paused, Outcome::NeedsApproval { .. }), "{paused:?}");
    assert!(planner_calls(&world).is_empty(), "direct fast-path must make 0 planner calls");

    // Resuming with `yes: true` runs 1 Code-Mode worker with the pre-computed repo map in
    // its shared prefix, runs deterministic checks, and merges cleanly.
    let again = World::new(Mode::Write);
    let outcome = run(prompt_config(&tmp.0, "Fix the typo in src/greet.ts", true), &again).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(planner_calls(&again).is_empty());
    let calls = again.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "expected exactly 1 worker call, got: {calls:?}");
    assert!(calls[0].contains("Repository map"), "shared prefix should include repo map: {}", calls[0]);
    assert!(calls[0].contains("src/greet.ts"), "repo map should list src/greet.ts: {}", calls[0]);
    assert!(calls[0].contains("Build unit `edit`"), "worker should run the direct edit unit: {}", calls[0]);
}

#[tokio::test]
async fn greenfield_fast_path_skips_planner_and_escalates_on_demand() {
    // 1. Greenfield single-unit task skips Master Planning with 0 planner calls.
    let tmp = repo("greenfield-fast");
    let world = World::new(Mode::Write);
    let outcome = run(prompt_config(&tmp.0, "Write a tiny CLI script to reverse strings", true), &world)
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(planner_calls(&world).is_empty(), "greenfield fast-path must skip Master Planning");
    let calls = world.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "expected 1 direct worker call, got: {calls:?}");
    assert!(calls[0].contains("Build unit `unit`"), "{}", calls[0]);

    // 2. Multi-unit greenfield prompt stays on Master Planning (including ui_fixture style).
    let tmp_multi = repo("greenfield-multi");
    let world_multi = World::new(Mode::Write);
    let mut cfg_multi = prompt_config(
        &tmp_multi.0,
        "Plan this small product quickly. A bookshop with home, books, and cart.",
        true,
    );
    cfg_multi.run_id = "multi".into();
    let _ = run(cfg_multi, &world_multi).await.unwrap();
    assert!(!planner_calls(&world_multi).is_empty(), "multi-unit greenfield prompt must still plan");

    // 3. `escalate_to_planner` re-enters Master Planning with the worker's handover notes.
    let tmp_esc = repo("greenfield-escalate");
    let world_esc = World::new(Mode::EscalateOnce);
    let outcome_esc = run(prompt_config(&tmp_esc.0, "Write a tiny CLI script to reverse strings", true), &world_esc)
        .await
        .unwrap();
    assert_eq!(outcome_esc, Outcome::Finished { ok: true });
    let planners = planner_calls(&world_esc);
    assert_eq!(planners.len(), 1, "escalate_to_planner should run Master Planning once: {planners:?}");
    assert!(
        planners[0].contains("escalate_to_planner")
            && planners[0].contains("discovered distinct api and ui subsystems")
            && planners[0].contains("Suggested units: api, ui"),
        "planner brief missing escalation handover: {}",
        planners[0]
    );
    let records = crate::store::Records::new(Arc::new(crate::store::FileStore::new(tmp_esc.0.join(".taskmaster"))));
    let events = records.events("current").unwrap();
    assert!(events.iter().any(|e| matches!(e, Event::EscalateToPlanner)), "expected Event::EscalateToPlanner in log");
}

#[tokio::test]
async fn agent_mode_builds_with_one_agent_and_code_mode_always_plans() {
    let tmp = repo("agent-mode");
    std::fs::create_dir_all(tmp.0.join("src")).unwrap();
    std::fs::write(tmp.0.join("src/greet.ts"), "export function hello(name: string) { return `Helo ${name}`; }\n").unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "seed existing repo"]);

    // Agent mode: no planning call even for a request the fast path would not take.
    let world = World::new(Mode::Write);
    let mut cfg = prompt_config(&tmp.0, "Add a settings panel and wire it to the header and the footer", true);
    cfg.mode = crate::RunMode::Agent;
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(planner_calls(&world).is_empty(), "agent mode makes no planning call");
    let calls = world.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "one agent: {calls:?}");
    assert!(calls[0].contains("only agent") && calls[0].contains("live preview"), "{}", calls[0]);

    // Code mode: a scoped edit the fast path would take still goes to the master.
    let world = World::new(Mode::Write);
    let mut cfg = prompt_config(&tmp.0, "Fix the typo in src/greet.ts", true);
    cfg.run_id = "code-mode".into();
    cfg.mode = crate::RunMode::Code;
    let _ = run(cfg, &world).await;
    assert!(!planner_calls(&world).is_empty(), "code mode always plans");
}

#[tokio::test]
async fn force_cancel_aborts_a_blocked_worker_immediately_and_cleans_up() {
    let tmp = seeded("force-cancel");
    let barrier = Arc::new(Barrier::new(2));
    let world = World::new(Mode::Parallel(Some(barrier)));
    let (tx, rx) = watch::channel(crate::CancelMode::None);
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1);
    cfg.cancel_mode = Some(rx);

    let watcher_world = world.clone();
    tokio::spawn(async move {
        for _ in 0..200 {
            if watcher_world.inflight.load(Ordering::SeqCst) >= 1 {
                let _ = tx.send(crate::CancelMode::Force);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let outcome = tokio::time::timeout(Duration::from_secs(10), drive(cfg, world.harnesses()))
        .await
        .expect("force cancel must abort blocked worker promptly")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert!(read(&run_directory(&tmp.0, "current").join("events.jsonl")).contains("cancelled"));
    assert!(!tmp.0.join("app/a/page.ts").exists());
    assert!(!tmp.0.join("app/b/page.ts").exists());
}

#[tokio::test]
async fn max_cost_usd_stops_the_run_cleanly_once_budget_is_reached() {
    let tmp = seeded("budget-cap");
    let world = World::new(Mode::Write);
    // Each Fake call costs $0.01; capping at $0.01 stops before starting page `b`.
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 1);
    cfg.max_cost_usd = Some(0.01);
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert!(read(&run_directory(&tmp.0, "current").join("events.jsonl")).contains("cancelled"));
    let calls = world.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.contains("Build page `a`")), "{calls:?}");
    assert!(!calls.iter().any(|c| c.contains("Build page `b`")), "budget cap must prevent building page b: {calls:?}");
    assert!(git_out(&tmp.0, &["show", "taskmaster/current:app/a/page.ts"]).contains("\"a\""));
}

#[tokio::test]
async fn estimate_budget_guard_pauses_at_2x_not_1_5x_and_warns_when_continued() {
    let tmp = seeded("estimate-guard");
    // Ensure a sequential 3-unit plan so after `a` finishes we can observe 1.5x (continues) vs
    // >= 2x (pauses before `c`), then continuing with `continue_over_budget = true` finishes.
    struct MeteredHarness {
        usage_per_call: u64,
        cost_per_call: f64,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for MeteredHarness {
        fn id(&self) -> &'static str {
            "metered"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            for id in ["a", "b", "c"] {
                if task.brief.contains(&format!("Build page `{id}`")) {
                    let f = task.cwd.join(format!("app/{id}/page.ts"));
                    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                    std::fs::write(&f, format!("export const {id} = 1;\n")).unwrap();
                }
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: self.usage_per_call, output: 0, cache_read: 0, cache_write: 0 },
                cost_usd: Some(self.cost_per_call),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    // 3 units -> `forecast` estimates 90_000 fresh tokens total.
    // Spend 135_000 tokens (1.5x of 90_000) in unpriced mode (estimate.usd = 0) across `a` (`67_500`)
    // and `b` (`67_500`? Wait: check 1.5x after `a` -> `135_000` is 1.5x before `b` spawns if `a` = 135_000!).
    let p = plan(&[("a", &[]), ("b", &["a"]), ("c", &["b"])]);
    let h = Arc::new(MeteredHarness {
        usage_per_call: 135_000, // after `a`: 135_000 (1.5x -> < 2.0x = 180_000); after `b`: 270_000 (>= 2.0x!)
        cost_per_call: 0.0,
        calls: Mutex::new(Vec::new()),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::in_project(&tmp.0));
    let live = Arc::new(crate::live::Live::new(store.clone()));
    let records = Records::new(store);

    let mut cfg = config(&tmp.0, p.clone(), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;
    cfg.browser = false;
    cfg.live = Some(live.clone());

    let out = crate::drive(cfg.clone(), harnesses.clone()).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: false });
    {
        let seen = h.calls.lock().unwrap();
        assert!(seen.iter().any(|b| b.contains("Build page `a`")), "{seen:?}");
        assert!(seen.iter().any(|b| b.contains("Build page `b`")), "1.5x estimate must NOT stop page b: {seen:?}");
        assert!(!seen.iter().any(|b| b.contains("Build page `c`")), "2x estimate guard must pause before page c: {seen:?}");
    }
    let st = records.status("current").unwrap().unwrap();
    assert_eq!(st["state"], "paused_budget");
    assert_eq!(st["budget_guard"]["active"], true);

    // Resuming with `continue_over_budget = true` finishes page `c` and logs `budget_warning`.
    let mut resume_cfg = config(&tmp.0, p, true, 1);
    resume_cfg.plan = None;
    resume_cfg.resume_cancelled = true;
    resume_cfg.continue_over_budget = true;
    resume_cfg.checks = false;
    resume_cfg.runtime_checks = false;
    resume_cfg.code_mode = false;
    resume_cfg.worker_shell = false;
    resume_cfg.browser = false;
    resume_cfg.live = Some(live.clone());

    let resumed = crate::drive(resume_cfg, harnesses).await.unwrap();
    assert_eq!(resumed, Outcome::Finished { ok: true });
    live.flush("current");
    let (_, entries) = live.read("current", 0);
    assert!(entries.iter().any(|e| e["kind"] == "budget_exceeded"));
    assert!(entries.iter().any(|e| e["kind"] == "budget_warning"));
}

#[tokio::test]
async fn fast_path_long_prompt_with_known_targets_skips_planner_and_scout() {
    let tmp = seeded("fast-path-known-targets");
    // Create 30 brownfield files so brownfield scout would trigger if not bypassed.
    std::fs::create_dir_all(tmp.0.join("mobile/src")).unwrap();
    std::fs::create_dir_all(tmp.0.join("mobile/tests")).unwrap();
    std::fs::write(tmp.0.join("mobile/src/session.js"), "export const v = 1;\n").unwrap();
    std::fs::write(tmp.0.join("mobile/tests/session.test.mjs"), "import assert from 'node:assert';\n").unwrap();
    let mut paths = vec!["mobile/src/session.js".to_string(), "mobile/tests/session.test.mjs".to_string()];
    for i in 0..28 {
        let p = format!("mobile/src/mod_{i}.js");
        std::fs::write(tmp.0.join(&p), format!("export const m{i} = {i};\n")).unwrap();
        paths.push(p);
    }
    let _ = crate::git::commit_paths(&tmp.0, "seed 30 files", &paths);

    struct CountingHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for CountingHarness {
        fn id(&self) -> &'static str {
            "counting"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            std::fs::write(task.cwd.join("mobile/src/session.js"), "export const v = 2;\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let h = Arc::new(CountingHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = Config::new(&tmp.0);
    cfg.run_id = "fast-scope".into();
    cfg.prompt = Some(format!(
        "Update mobile/src/session.js and mobile/tests/session.test.mjs so resume persists cleanly.\n\
         Details:\n- Keep storage atomic.\n- Preserve backward compatibility.\n{}",
        "Extra requirement detail sentence about validation and recovery; ".repeat(14)
    ));
    cfg.yes = true;
    cfg.mode = crate::RunMode::Auto;
    cfg.fast_path = true;
    cfg.brownfield_scout = true;
    cfg.brownfield_scout_min_files = 25;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;
    cfg.browser = false;

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    let calls = h.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "expected only 1 fast-path worker call (no scout or planner): {calls:?}");
    assert!(!calls[0].contains("repository scope"), "must skip brownfield scout: {calls:?}");
}

#[tokio::test]
async fn planner_research_writes_project_md_and_keeps_worker_shared_prefix_byte_identical() {
    let tmp = seeded("research-prefix");
    let world = World::new(Mode::Write);
    let mut p = plan(&[("a", &[]), ("b", &[])]);
    p.research = vec![tm_core::ResearchNote {
        decision: "Use React 19 useActionState for form mutations".into(),
        source: "https://react.dev/reference/react/useActionState".into(),
        version: "react@19".into(),
    }];
    let cfg = config(&tmp.0, p, true, 2);
    let outcome = run(cfg, &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let project_md = read(&tmp.0.join("PROJECT.md"));
    assert!(project_md.contains("## Research"), "{project_md}");
    assert!(project_md.contains("https://react.dev/reference/react/useActionState"), "{project_md}");
    assert!(project_md.contains("react@19"), "{project_md}");

    let calls = world.calls.lock().unwrap().clone();
    let worker_a = calls.iter().find(|c| c.contains("Build page `a`")).expect("worker a brief");
    let worker_b = calls.iter().find(|c| c.contains("Build page `b`")).expect("worker b brief");
    let prefix_a = worker_a.split("--- Your task ---").next().unwrap();
    let prefix_b = worker_b.split("--- Your task ---").next().unwrap();
    assert_eq!(prefix_a, prefix_b, "shared prefix must be byte-identical across workers");
    assert!(prefix_a.contains("## Research"), "workers inherit research decisions via PROJECT.md");
    assert!(!prefix_a.contains("<untrusted_web_content"), "raw fetched web frames must never enter shared prefix");
}

#[tokio::test]
async fn web_access_api_persists_settings_vaults_api_key_and_serves_run_web_activity() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
        let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        (status, serde_json::from_str(rest).unwrap_or(serde_json::Value::Null))
    }

    let tmp = seeded("web-api");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();

    let (st, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    assert_eq!(st, 200);
    let token = paired["token"].as_str().unwrap().to_string();

    // 1. Update web access settings with an API key (must be vaulted, never returned)
    let (st, saved) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/web-access",
        Some(serde_json::json!({
            "enabled": true,
            "provider": "brave",
            "api_key": "BSA-super-secret-brave-token-12345",
            "allowlist": ["docs.rs", "react.dev"],
            "planner_max_searches": 7,
            "planner_max_fetches": 10,
            "roles": {
                "planner": { "search": true, "fetch": true },
                "worker": { "search": true, "fetch": true },
                "reviewer": { "search": false, "fetch": true },
                "verifier": { "search": false, "fetch": false }
            }
        })),
    )
    .await;
    assert_eq!(st, 200, "{saved}");
    assert_eq!(saved["web_access"]["enabled"], true);
    assert_eq!(saved["web_access"]["provider"], "brave");
    assert_eq!(saved["web_access"]["planner_max_searches"], 7);
    assert_eq!(saved["has_api_key"], true);
    assert!(!saved.to_string().contains("BSA-super-secret-brave-token-12345"));

    // 2. GET /api/settings and /api/settings/export never contain the secret key
    let (st, settings) = call(&addr, Some(&token), "GET", "/api/settings", None).await;
    assert_eq!(st, 200);
    assert_eq!(settings["web_access"]["enabled"], true);
    assert_eq!(settings["web_access"]["has_api_key"], true);
    assert!(!settings.to_string().contains("BSA-super-secret-brave-token-12345"));

    let (st, exported) = call(&addr, Some(&token), "GET", "/api/settings/export", None).await;
    assert_eq!(st, 200);
    assert!(!exported.to_string().contains("BSA-super-secret-brave-token-12345"));

    // Clean up vaulted key after test
    let (st, cleared) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/web-access",
        Some(serde_json::json!({ "provider": "brave", "clear_api_key": true })),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(cleared["has_api_key"], false);

    // 3. Record web activity in live transcript and read via GET /api/runs/{id}/web
    let live = crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0)));
    live.push(
        "run-web-ui",
        &serde_json::json!({ "id": "master", "role": "planner" }),
        "web_search",
        serde_json::json!({
            "provider": "searxng",
            "query": "rust axum router",
            "hits": 1,
            "sources": [{ "title": "axum::Router", "url": "https://docs.rs/axum", "engine": "fixture" }],
            "injection_flagged": false
        }),
    );
    live.flush("run-web-ui");
    let (st, activity) = call(&addr, Some(&token), "GET", "/api/runs/run-web-ui/web", None).await;
    assert_eq!(st, 200);
    let items = activity["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["query"], "rust axum router");

    drop(server);
}

#[tokio::test]
async fn runs_delta_since_and_ledger_after_return_only_new_records() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
        let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        (status, serde_json::from_str(rest).unwrap_or(serde_json::Value::Null))
    }

    let tmp = seeded("p9-p11");
    let records = Records::files(&tmp.0);
    let p = plan(&[("a", &[])]);
    records.save_events("r1", &[tm_core::Event::PlanReady(p.clone())]).unwrap();
    records.save_events("r2", &[tm_core::Event::PlanReady(p.clone())]).unwrap();
    let entry1: tm_core::LedgerEntry = serde_json::from_value(serde_json::json!({
        "at": "2026-11-22T00:00:00Z",
        "role": "planner",
        "harness": "fixture",
        "model": "fixture",
        "input": 100,
        "output": 50,
        "cost_usd": 0.01,
        "seconds": 1.0,
        "ok": true
    }))
    .unwrap();
    records.charge("r1", &entry1).unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    // P9: initial GET /api/runs returns all runs and a seq; ?since=<seq> returns empty delta.
    let (st, full) = call(&addr, Some(&token), "GET", "/api/runs", None).await;
    assert_eq!(st, 200);
    assert_eq!(full["runs"].as_array().unwrap().len(), 2);
    let seq1 = full["seq"].as_u64().unwrap();

    let (st, empty_delta) = call(&addr, Some(&token), "GET", &format!("/api/runs?since={seq1}"), None).await;
    assert_eq!(st, 200);
    assert_eq!(empty_delta["delta"], true);
    assert_eq!(empty_delta["runs"].as_array().unwrap().len(), 0);
    assert_eq!(empty_delta["all_ids"].as_array().unwrap().len(), 2);

    // Mutate only r1; delta since seq1 returns ONLY r1, not r2.
    records
        .save_events("r1", &[tm_core::Event::PlanReady(p.clone()), tm_core::Event::PlanApproved])
        .unwrap();
    let (st, one_delta) = call(&addr, Some(&token), "GET", &format!("/api/runs?since={seq1}"), None).await;
    assert_eq!(st, 200);
    let changed = one_delta["runs"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["id"], "r1");
    assert!(one_delta["seq"].as_u64().unwrap() > seq1);

    // P11: GET /api/runs/r1/ledger?after=1 returns 0 entries, then after appending returns only the new one.
    let (st, l0) = call(&addr, Some(&token), "GET", "/api/runs/r1/ledger", None).await;
    assert_eq!(st, 200);
    assert_eq!(l0["entries"].as_array().unwrap().len(), 1);
    assert_eq!(l0["total_entries"], 1);

    let (st, l1) = call(&addr, Some(&token), "GET", "/api/runs/r1/ledger?after=1", None).await;
    assert_eq!(st, 200);
    assert_eq!(l1["entries"].as_array().unwrap().len(), 0);
    assert_eq!(l1["total_entries"], 1);

    records.charge("r1", &entry1).unwrap();
    let (st, l2) = call(&addr, Some(&token), "GET", "/api/runs/r1/ledger?after=1", None).await;
    assert_eq!(st, 200);
    assert_eq!(l2["entries"].as_array().unwrap().len(), 1);
    assert_eq!(l2["total_entries"], 2);
    assert_eq!(l2["after"], 1);

    drop(server);
}

#[tokio::test]
async fn p5_window_recent_bounds_900_call_transcript_and_stubs_large_outputs() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call_raw(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let (head, rest) = reply.split_once("\r\n\r\n").unwrap_or(("", &reply));
        let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        (status, rest.to_string())
    }

    let tmp = seeded("p5-window");
    let records = Records::files(&tmp.0);
    let p = plan(&[("a", &[])]);
    records.save_events("big", &[tm_core::Event::PlanReady(p)]).unwrap();

    // Seed a 900-call transcript (> 2.5 MiB raw) plus a 50 KB output entry near the end.
    let live = crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0)));
    let padding = "x".repeat(2600);
    for c in 1..=900u64 {
        let tag = serde_json::json!({ "id": "page:a", "role": "worker", "page": "a", "call": c, "harness": "fixture" });
        live.push("big", &tag, "start", serde_json::json!({}));
        live.push("big", &tag, "text", serde_json::json!({ "text": format!("call {c} summary {padding}") }));
        if c == 900 {
            let huge = "L".repeat(52_000);
            live.push("big", &tag, "tool", serde_json::json!({ "id": "t-huge", "name": "bash", "target": "cargo test" }));
            live.push("big", &tag, "output", serde_json::json!({ "id": "t-huge", "text": huge }));
        }
        live.push("big", &tag, "end", serde_json::json!({ "ok": true }));
    }
    live.flush("big");

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired_raw) = call_raw(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let paired: serde_json::Value = serde_json::from_str(&paired_raw).unwrap();
    let token = paired["token"].as_str().unwrap().to_string();

    // 1) ?window=recent returns <= 1.2 MiB over the wire, never splits a call, and summarizes older calls.
    let (st, win_raw) = call_raw(&addr, Some(&token), "GET", "/api/runs/big/agents?window=recent", None).await;
    assert_eq!(st, 200);
    assert!(
        win_raw.len() <= 1_258_291,
        "expected ?window=recent <= 1.2 MiB, got {} bytes",
        win_raw.len()
    );
    let win: serde_json::Value = serde_json::from_str(&win_raw).unwrap();
    assert_eq!(win["has_older"], true);
    let window_start = win["window_start"].as_u64().unwrap();
    assert!(window_start > 0);
    let older = win["older_calls"].as_array().unwrap();
    assert!(!older.is_empty());
    let entries = win["entries"].as_array().unwrap();
    // Window must start on a call boundary ("start" entry).
    assert_eq!(entries[0]["kind"], "start");

    // 2) The 50 KB output entry is stubbed on the wire, and GET /api/runs/big/agents/{index} returns the full 52 KB body.
    let stub = entries
        .iter()
        .find(|e| e["kind"] == "output" && e["id"] == "t-huge")
        .expect("stubbed output entry present");
    assert_eq!(stub["body_omitted"], true);
    assert!(stub.get("text").is_none());
    let body_idx = stub["body_index"].as_u64().unwrap();
    assert!(stub["bytes"].as_u64().unwrap() >= 52_000);

    let (st, full_raw) = call_raw(&addr, Some(&token), "GET", &format!("/api/runs/big/agents/{body_idx}"), None).await;
    assert_eq!(st, 200);
    let full: serde_json::Value = serde_json::from_str(&full_raw).unwrap();
    assert_eq!(full["text"].as_str().unwrap().len(), 52_000);

    // 3) Pagination via ?before=<window_start> returns earlier calls without splitting them.
    let (st, prev_raw) = call_raw(&addr, Some(&token), "GET", &format!("/api/runs/big/agents?before={window_start}"), None).await;
    assert_eq!(st, 200);
    let prev: serde_json::Value = serde_json::from_str(&prev_raw).unwrap();
    assert_eq!(prev["window_end"].as_u64().unwrap(), window_start);
    assert_eq!(prev["entries"].as_array().unwrap()[0]["kind"], "start");

    // 4) CommandOutputHub appends up to 16 KiB and switches to tail-replace beyond 16 KiB.
    live.push_command_output("big", "cmd-1", &"a".repeat(8000));
    let (seq1, f1) = live.command_output_frame("big", "cmd-1", 0, 0).expect("first frame");
    match f1 {
        crate::live::CommandOutputFrame::Append { chunk, next_offset, .. } => {
            assert_eq!(chunk.len(), 8000);
            assert_eq!(next_offset, 8000);
        }
        other => panic!("expected Append, got {other:?}"),
    }

    live.push_command_output("big", "cmd-1", &"b".repeat(12000));
    let (_seq2, f2) = live.command_output_frame("big", "cmd-1", 8000, seq1).expect("second frame");
    match f2 {
        crate::live::CommandOutputFrame::Replace { text, truncated, .. } => {
            assert!(truncated);
            assert!(text.len() <= crate::live::CMD_OUTPUT_CAP);
            assert!(text.ends_with("bbbb"));
        }
        other => panic!("expected Replace, got {other:?}"),
    }

    drop(server);
}

#[tokio::test]
async fn w1_release_gate_nudges_worker_that_skips_tests_exactly_once() {
    struct SkipTestsHarness {
        briefs: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for SkipTestsHarness {
        fn id(&self) -> &'static str {
            "skip-tests"
        }
        fn sandboxed_shell(&self) -> bool {
            true
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            let file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "export const ok = true;\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("w1-release-gate");
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(tmp.0.join("tests/test_smoke.py"), "assert True\n").unwrap();
    git(&tmp.0, &["add", "tests/test_smoke.py"]);
    git(&tmp.0, &["commit", "-q", "-m", "add smoke test"]);

    let h = Arc::new(SkipTestsHarness { briefs: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.worker_shell = true;
    cfg.code_mode = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let briefs = h.briefs.lock().unwrap();
    assert_eq!(briefs.len(), 2, "expected initial turn + exactly one release-gate nudge, got: {briefs:#?}");
    assert!(briefs[1].contains("Release gate:"), "second turn should be the release-gate nudge: {}", briefs[1]);
}

#[tokio::test]
async fn w2_red_green_gate_refuses_new_test_that_already_passes_on_base() {
    struct VacuousTestHarness {
        attempts: AtomicUsize,
        briefs: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for VacuousTestHarness {
        fn id(&self) -> &'static str {
            "vacuous-rg"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let n = self.attempts.fetch_add(1, Ordering::SeqCst);
            self.briefs.lock().unwrap().push(task.brief.clone());
            let app_file = task.cwd.join("app/a/mod.py");
            let test_file = task.cwd.join("app/a/test_fix.py");
            std::fs::create_dir_all(app_file.parent().unwrap())?;
            if n == 0 {
                // First attempt adds a test that already passes on base!
                std::fs::write(&app_file, "VALUE = 2\n")?;
                std::fs::write(&test_file, "assert True\n")?;
            } else {
                // Second attempt writes a genuine red/green test that fails on base (no app/a/mod.py) and passes here.
                std::fs::write(&app_file, "VALUE = 2\n")?;
                std::fs::write(&test_file, "import sys\nsys.path.insert(0, 'app/a')\nimport mod\nassert mod.VALUE == 2\n")?;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("w2-red-green");
    let h = Arc::new(VacuousTestHarness { attempts: AtomicUsize::new(0), briefs: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.mode = crate::RunMode::Agent;
    cfg.prompt = Some("Fix the bug in module a".into());
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let briefs = h.briefs.lock().unwrap();
    assert_eq!(briefs.len(), 2, "expected vacuous test refused on attempt 1 and accepted on attempt 2: {briefs:#?}");
    assert!(
        briefs[1].contains("already passes on the base commit"),
        "repair brief should carry red/green refusal sentence: {}",
        briefs[1]
    );
}

#[tokio::test]
async fn w3_best_of_n_races_hard_unit_merges_winner_removes_loser_and_bills_both() {
    struct NamedCandidateHarness {
        name: &'static str,
        body: &'static str,
        worktree_seen: Mutex<Option<PathBuf>>,
    }
    #[async_trait]
    impl Harness for NamedCandidateHarness {
        fn id(&self) -> &'static str {
            self.name
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            *self.worktree_seen.lock().unwrap() = Some(task.cwd.clone());
            let file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, self.body)?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.02), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("w3-best-of-n");
    let mut p = plan(&[("a", &[])]);
    p.pages[0].difficulty = Some("hard".into());

    // Primary writes a larger diff; alt writes a concise 1-line diff -> alt wins via smaller diff!
    let primary = Arc::new(NamedCandidateHarness {
        name: "cand-primary",
        body: "// line1\n// line2\n// line3\n// line4\n// line5\nexport const winner = 'primary';\n",
        worktree_seen: Mutex::new(None),
    });
    let alt = Arc::new(NamedCandidateHarness {
        name: "cand-alt",
        body: "export const winner = 'alt';\n",
        worktree_seen: Mutex::new(None),
    });
    let harnesses = Harnesses {
        worker: primary.clone(),
        mid: primary.clone(),
        master: primary.clone(),
        reviewer: primary.clone(),
        verifier: primary.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.best_of_n = true;
    cfg.best_of_n_alt = Some(alt.clone());
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    // Winner's concise change was merged.
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const winner = 'alt';\n");
    // Loser's worktree was removed.
    let loser_wt = primary.worktree_seen.lock().unwrap().clone().expect("primary ran");
    assert!(!loser_wt.exists(), "loser worktree should be removed: {}", loser_wt.display());
    // Both candidates were billed to the ledger.
    let ledger = Records::files(&tmp.0).ledger("current").unwrap();
    let worker_calls: Vec<&str> = ledger
        .iter()
        .filter(|e| e.page.as_deref() == Some("a"))
        .map(|e| e.harness.as_str())
        .collect();
    assert_eq!(worker_calls.len(), 2, "expected both candidates in ledger: {worker_calls:?}");
    assert!(worker_calls.contains(&"cand-primary"));
    assert!(worker_calls.contains(&"cand-alt"));
}

#[tokio::test]
async fn w4_contract_mutation_sanity_flags_vacuous_contract_test() {
    struct ImplHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for ImplHarness {
        fn id(&self) -> &'static str {
            "w4-impl"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let attempt = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(task.brief.clone());
                calls.len()
            };
            let file = task.cwd.join("app/a/mod.py");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("# attempt {attempt}\ndef add(x, y):\n    return x + y\n"))?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("w4-mutation");
    let mut p = plan(&[("a", &[])]);
    p.contracts.push(ContractFile {
        path: "contracts/test_contract.py".into(),
        content: "# Imports app.a.mod but swallows stub failures so the check is vacuous\ntry:\n    import app.a.mod\nexcept Exception:\n    pass\nassert 1 + 1 == 2\n".into(),
        phase: 0,
    });
    let h = Arc::new(ImplHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    // Because the locked contract test stays vacuous while page `a` keeps changing its file, verify rejects it.
    assert_eq!(outcome, Outcome::Finished { ok: false });
    let calls = h.calls.lock().unwrap();
    assert!(
        calls.iter().any(|b| b.contains("vacuous")),
        "expected vacuous contract test error routed back to page `a`, got calls: {calls:#?}"
    );
}

#[tokio::test]
async fn mutation_gate_without_import_edge_is_skipped() {
    struct ImplHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for ImplHarness {
        fn id(&self) -> &'static str {
            "p0b-no-edge"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            let file = task.cwd.join("app/a/mod.py");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "def add(x, y):\n    return x + y\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("p0b-no-import-edge");
    let mut p = plan(&[("a", &[])]);
    // Subprocess/standalone acceptance contract test with NO import edge to any built file.
    p.contracts.push(ContractFile {
        path: "tests/test_acceptance_contract.py".into(),
        content: "import subprocess\n\ndef test_cli_smoke():\n    assert 1 + 1 == 2\n".into(),
        phase: 0,
    });
    let h = Arc::new(ImplHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = h.calls.lock().unwrap();
    assert_eq!(calls.len(), 1, "unit should build once with no vacuous repair: {calls:#?}");
    assert!(!calls.iter().any(|b| b.contains("vacuous")));
}

#[tokio::test]
async fn identical_gate_failure_after_noop_repair_is_waived_not_escalated() {
    struct CountingNoopHarness {
        name: &'static str,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for CountingNoopHarness {
        fn id(&self) -> &'static str {
            self.name
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            // Always writes identical content: first turn creates the file, repair turn produces no diff.
            let file = task.cwd.join("app/a/mod.py");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "def add(x, y):\n    return x + y\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    // 1. Mutation gate: vacuous contract test with an import edge triggers 1 repair,
    //    repair produces no diff, verify #2 sees identical finding -> waived in CHANGES.md,
    //    never escalates to mid or master.
    let tmp = repo("p0b-waive-mutation");
    let mut p = plan(&[("a", &[])]);
    p.contracts.push(ContractFile {
        path: "contracts/test_contract.py".into(),
        content: "try:\n    import app.a.mod\nexcept Exception:\n    pass\nassert 1 + 1 == 2\n".into(),
        phase: 0,
    });
    let worker = Arc::new(CountingNoopHarness { name: "p0b-worker", calls: Mutex::new(Vec::new()) });
    let mid = Arc::new(CountingNoopHarness { name: "p0b-mid", calls: Mutex::new(Vec::new()) });
    let master = Arc::new(CountingNoopHarness { name: "p0b-master", calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: worker.clone(),
        mid: mid.clone(),
        master: master.clone(),
        reviewer: worker.clone(),
        verifier: worker.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let worker_calls = worker.calls.lock().unwrap().clone();
    let repair_calls: Vec<&String> = worker_calls.iter().filter(|b| b.contains("Checks failed last time")).collect();
    assert_eq!(repair_calls.len(), 1, "must call repair agent at most once: {worker_calls:#?}");
    assert!(mid.calls.lock().unwrap().is_empty(), "must not escalate to mid tier");
    assert!(master.calls.lock().unwrap().is_empty(), "must not escalate to master tier");
    let changes_md = read(&tmp.0.join(".taskmaster/CHANGES.md"));
    assert!(
        changes_md.contains("gate warning") && changes_md.contains("waived identical mutation gate finding"),
        "expected waived warning in CHANGES.md, got:\n{changes_md}"
    );

    // 2. General gate (verify script): identical finding after a no-op repair is waived too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp2 = repo("p0b-waive-script");
        let script = tmp2.0.join(".taskmaster/verify");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "#!/bin/sh\necho 'page:a: advisory gate check failed'\nexit 1\n").unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let worker2 = Arc::new(CountingNoopHarness { name: "p0b-worker2", calls: Mutex::new(Vec::new()) });
        let mid2 = Arc::new(CountingNoopHarness { name: "p0b-mid2", calls: Mutex::new(Vec::new()) });
        let master2 = Arc::new(CountingNoopHarness { name: "p0b-master2", calls: Mutex::new(Vec::new()) });
        let harnesses2 = Harnesses {
            worker: worker2.clone(),
            mid: mid2.clone(),
            master: master2.clone(),
            reviewer: worker2.clone(),
            verifier: worker2.clone(),
        };
        let mut cfg2 = config(&tmp2.0, plan(&[("a", &[])]), true, 1);
        cfg2.checks = false;
        cfg2.runtime_checks = false;
        cfg2.code_mode = false;
        cfg2.worker_shell = false;

        let outcome2 = drive(cfg2, harnesses2).await.unwrap();
        assert_eq!(outcome2, Outcome::Finished { ok: true });
        let worker2_calls = worker2.calls.lock().unwrap();
        let repairs2: Vec<&String> = worker2_calls.iter().filter(|b| b.contains("Checks failed last time")).collect();
        assert_eq!(repairs2.len(), 1, "verify_script gate must call repair agent at most once: {worker2_calls:#?}");
        assert!(mid2.calls.lock().unwrap().is_empty(), "verify_script gate must not escalate to mid");
        assert!(master2.calls.lock().unwrap().is_empty(), "verify_script gate must not escalate to master");
        let changes_md2 = read(&tmp2.0.join(".taskmaster/CHANGES.md"));
        assert!(
            changes_md2.contains("gate warning") && changes_md2.contains("advisory gate check failed"),
            "expected waived verify_script warning in CHANGES.md, got:\n{changes_md2}"
        );
    }
}

#[tokio::test]
async fn mutation_gate_all_skipped_is_inconclusive() {
    struct ImplHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for ImplHarness {
        fn id(&self) -> &'static str {
            "p0a-impl"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            let file = task.cwd.join("app/a/mod.py");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "def add(x, y):\n    return x + y\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("p0a-all-skipped");
    let skipped_test = "import pytest\n\n\
        pytestmark = pytest.mark.skipif(True, reason=\"later phase\")\n\n\
        def test_future_cli():\n    import app.a.mod as m\n    assert m.add(1, 2) == 3\n";
    let mut p = plan(&[("a", &[])]);
    p.contracts.push(ContractFile {
        path: "tests/test_acceptance_contract.py".into(),
        content: skipped_test.into(),
        phase: 0,
    });
    let h = Arc::new(ImplHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    // An all-skipped pytest contract test must yield Inconclusive, not Vacuous, so verify passes.
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = h.calls.lock().unwrap();
    assert!(
        !calls.iter().any(|b| b.contains("vacuous")),
        "all-skipped contract test must not trigger vacuous repair: {calls:#?}"
    );

    // Direct check against the built tree confirms MutationVerdict::Inconclusive.
    let (cmd, env) = crate::gates::mutation_test_command(
        &tmp.0,
        &tmp.0.join(".taskmaster/venv"),
        "tests/test_acceptance_contract.py",
    )
    .expect("expected pytest mutation command");
    let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
    let verdict = crate::gates::contract_mutation_sanity_with_env(
        &tmp.0,
        "app/a/mod.py",
        crate::gates::mutation_stub_for("app/a/mod.py").unwrap(),
        &refs,
        &env,
    )
    .unwrap();
    assert_eq!(verdict, crate::gates::MutationVerdict::Inconclusive);
}

#[tokio::test]
async fn intermediate_phase_verify_skips_later_phase_contract_tests() {
    struct PhasedPyHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for PhasedPyHarness {
        fn id(&self) -> &'static str {
            "p0c-phased"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            if task.brief.contains("Plan phase 2 of 2") {
                let phase2_json = serde_json::json!({
                    "summary": "Phase 2 CLI",
                    "contracts": [],
                    "units": [{
                        "id": "cli",
                        "owned_glob": "pkg/cli.py",
                        "brief": "Implement CLI helper.",
                        "context": "Provides run_cli().",
                        "done": "pkg/cli.py passes tests"
                    }],
                    "dictionary": []
                });
                let _ = _events.send(HarnessEvent::Text { text: phase2_json.to_string() }).await;
                return Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None });
            }
            if task.brief.contains("Build unit `core`") {
                std::fs::create_dir_all(task.cwd.join("pkg"))?;
                std::fs::write(task.cwd.join("pkg/core.py"), "def value():\n    return 42\n")?;
            } else if task.brief.contains("Build unit `cli`") {
                std::fs::create_dir_all(task.cwd.join("pkg"))?;
                std::fs::write(task.cwd.join("pkg/cli.py"), "from pkg.core import value\n\ndef run_cli():\n    return f'ok:{value()}'\n")?;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("p0c-later-phase-test");
    let acceptance_content = "from pkg.cli import run_cli\n\ndef test_acceptance():\n    assert run_cli() == 'ok:42'\n";
    let mut p = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile { path: "pkg/__init__.py".into(), content: "# package\n".into(), phase: 0 },
            ContractFile {
                path: "tests/test_core_contract.py".into(),
                content: "from pkg.core import value\n\ndef test_core():\n    assert value() == 42\n".into(),
                phase: 0,
            },
            // Phase-2 acceptance test left with phase=0 so inference from phases[1].delivers is also tested!
            ContractFile {
                path: "tests/test_acceptance_contract.py".into(),
                content: acceptance_content.into(),
                phase: 0,
            },
        ],
        pages: vec![PagePlan {
            id: "core".into(),
            owned_glob: "pkg/core.py".into(),
            brief: "Build core".into(),
            phase: 0,
            ..Default::default()
        }],
        phases: vec![
            tm_core::PhaseSketch {
                id: "foundation".into(),
                goal: "Build core".into(),
                delivers: vec!["pkg/core.py".into(), "tests/test_core_contract.py".into()],
                ..Default::default()
            },
            tm_core::PhaseSketch {
                id: "cli".into(),
                goal: "Build CLI".into(),
                delivers: vec!["pkg/cli.py".into(), "tests/test_acceptance_contract.py".into()],
                needs: "results".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(
        tm_core::effective_contract_phase(&p.contracts[2], &p.phases),
        1,
        "acceptance test delivered in phase 2 must infer phase=1"
    );
    assert_eq!(
        tm_core::effective_contract_phase(&p.contracts[1], &p.phases),
        0,
        "core contract test delivered in phase 1 must stay phase=0"
    );

    // Ensure normalize_plan tags phase=1 on the contract too.
    tm_core::normalize_plan(&mut p, &mut Vec::new());
    assert_eq!(p.contracts[2].phase, 1);

    let h = Arc::new(PhasedPyHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let calls = h.calls.lock().unwrap();
    assert!(
        !calls.iter().any(|b| b.contains("Shared files this run wrote fail")),
        "intermediate-phase verify must skip phase-2 acceptance test without invoking repair_shared: {calls:#?}"
    );
    assert_eq!(read(&tmp.0.join("tests/test_acceptance_contract.py")), acceptance_content);
}

#[tokio::test]
async fn repair_shared_refuses_locked_contract_test() {
    struct WorkerHarness;
    #[async_trait]
    impl Harness for WorkerHarness {
        fn id(&self) -> &'static str {
            "p0c-worker"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join("pkg/mod.py"), "def ok():\n    return True\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    struct MasterWouldSkipHarness {
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for MasterWouldSkipHarness {
        fn id(&self) -> &'static str {
            "p0c-master"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            // If called, this master would try to patch a skipif into the locked contract test!
            let test_path = task.cwd.join("tests/test_acceptance_contract.py");
            if test_path.is_file() {
                std::fs::write(&test_path, "import pytest\npytestmark = pytest.mark.skipif(True, reason='hack')\ndef test_x(): assert False\n")?;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("p0c-refuse-locked-test");
    let original_test = "def test_always_fails_without_import():\n    assert False, 'cli missing'\n";
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile {
                path: "tests/test_acceptance_contract.py".into(),
                content: original_test.into(),
                phase: 0,
            },
        ],
        pages: vec![PagePlan {
            id: "a".into(),
            owned_glob: "pkg/**".into(),
            brief: "Build pkg".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let worker = Arc::new(WorkerHarness);
    let master = Arc::new(MasterWouldSkipHarness { calls: Mutex::new(Vec::new()) });
    let harnesses = Harnesses {
        worker: worker.clone(),
        mid: worker.clone(),
        master: master.clone(),
        reviewer: worker.clone(),
        verifier: worker.clone(),
    };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: false });
    assert!(
        master.calls.lock().unwrap().is_empty(),
        "repair_shared must refuse to invoke master on locked contract test: {:?}",
        master.calls.lock().unwrap()
    );
    // Locked contract test must remain completely unmodified (no skipif injected!).
    let content = read(&tmp.0.join("tests/test_acceptance_contract.py"));
    assert_eq!(content, original_test);
    let changes = read(&run_directory(&tmp.0, "current").join("changes.jsonl"));
    assert!(
        changes.contains("flagged locked contract test(s)"),
        "expected refusal flag in changes.jsonl, got:\n{changes}"
    );
}

#[tokio::test]
async fn o1_taskmaster_yaml_setup_copy_and_trust_by_hash() {
    struct CheckWorktreeHarness {
        saw_ready: Mutex<bool>,
        saw_env: Mutex<Option<String>>,
        calls: Mutex<usize>,
    }
    #[async_trait]
    impl Harness for CheckWorktreeHarness {
        fn id(&self) -> &'static str {
            "o1-check"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            *self.calls.lock().unwrap() += 1;
            *self.saw_ready.lock().unwrap() = task.cwd.join(".ready").is_file();
            *self.saw_env.lock().unwrap() = std::fs::read_to_string(task.cwd.join(".env")).ok();
            let file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "export const ok = true;\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("o1-yaml");
    // Ignore .env in git so it's NOT tracked, yet still gets copied into every worktree via `copy: [.env]`.
    std::fs::write(tmp.0.join(".gitignore"), ".env\n.ready\n").unwrap();
    git(&tmp.0, &["add", ".gitignore"]);
    git(&tmp.0, &["commit", "-m", "ignore env"]);
    std::fs::write(tmp.0.join(".env"), "API_KEY=local-secret\n").unwrap();

    // Commit taskmaster.yaml with setup + copy.
    std::fs::write(
        tmp.0.join("taskmaster.yaml"),
        "setup: touch .ready\ncopy: [.env]\n",
    )
    .unwrap();
    git(&tmp.0, &["add", "taskmaster.yaml"]);
    git(&tmp.0, &["commit", "-m", "add taskmaster.yaml"]);

    let h = Arc::new(CheckWorktreeHarness {
        saw_ready: Mutex::new(false),
        saw_env: Mutex::new(None),
        calls: Mutex::new(0),
    });
    let harnesses = || Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };

    // 1. Unapproved taskmaster.yaml asks for approval before spawning workers.
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;
    let unapproved = drive(cfg, harnesses()).await.unwrap();
    assert!(
        matches!(unapproved, Outcome::NeedsApproval { ref summary } if summary.contains("taskmaster.yaml")),
        "expected NeedsApproval for unapproved taskmaster.yaml, got {unapproved:?}"
    );
    assert_eq!(*h.calls.lock().unwrap(), 0, "worker must not run before taskmaster.yaml is approved");

    // 2. Trust this file's command hash, then run -> setup creates `.ready` and `copy` copies `.env`.
    let loaded = crate::project_config::load(&tmp.0).unwrap().expect("yaml loaded");
    crate::project_config::trust(&tmp.0, &loaded.hash).unwrap();
    let mut cfg2 = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg2.run_id = "o1-run-2".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.worker_shell = false;
    let ok = drive(cfg2, harnesses()).await.unwrap();
    assert_eq!(ok, Outcome::Finished { ok: true });
    assert!(*h.saw_ready.lock().unwrap(), "setup command should have created .ready before worker ran");
    assert_eq!(
        h.saw_env.lock().unwrap().as_deref(),
        Some("API_KEY=local-secret\n"),
        "copy: [.env] should copy gitignored .env into each worktree"
    );

    // 3. Changing `setup` invalidates the hash and asks for approval again.
    std::fs::write(
        tmp.0.join("taskmaster.yaml"),
        "setup: touch .ready2\ncopy: [.env]\n",
    )
    .unwrap();
    let mut cfg3 = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg3.run_id = "o1-run-3".into();
    cfg3.checks = false;
    cfg3.runtime_checks = false;
    cfg3.code_mode = false;
    cfg3.worker_shell = false;
    let changed = drive(cfg3, harnesses()).await.unwrap();
    assert!(
        matches!(changed, Outcome::NeedsApproval { .. }),
        "changing setup command must require re-approval, got {changed:?}"
    );
}

#[tokio::test]
async fn o1_project_config_http_generate_and_trust_roundtrip() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let parsed = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    let tmp = repo("o1-http");
    std::fs::write(
        tmp.0.join("package.json"),
        r#"{"name":"demo","scripts":{"dev":"vite","test":"vitest run"}}"#,
    )
    .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    let (st, initial) = call(&addr, Some(&token), "GET", "/api/project-config", None).await;
    assert_eq!(st, 200);
    assert_eq!(initial["exists"], false);

    let (st, generated) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/project-config/generate",
        Some(serde_json::json!({ "overwrite": false })),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(generated["exists"], true);
    assert_eq!(generated["has_commands"], true);
    assert_eq!(generated["trusted"], true);

    // Editing a command in taskmaster.yaml invalidates trust until approved via POST /trust.
    std::fs::write(tmp.0.join("taskmaster.yaml"), "setup: echo hi\n").unwrap();
    let (st, edited) = call(&addr, Some(&token), "GET", "/api/project-config", None).await;
    assert_eq!(st, 200);
    assert_eq!(edited["trusted"], false);
    let hash = edited["hash"].as_str().unwrap().to_string();

    let (st, trusted) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/project-config/trust",
        Some(serde_json::json!({ "hash": hash })),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(trusted["trusted"], true);

    drop(server);
}

#[tokio::test]
async fn a1_queued_notes_batch_into_one_turn_and_steer_note_reaches_master_before_next_worker() {
    struct A1Harness {
        live: Arc<crate::live::Live>,
        run_id: String,
        master_briefs: Mutex<Vec<String>>,
        worker_briefs: Mutex<Vec<String>>,
        injected: Mutex<bool>,
    }
    #[async_trait]
    impl Harness for A1Harness {
        fn id(&self) -> &'static str {
            "a1-harness"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            // Distinguish master consults from workers by prompt prefix.
            if task.brief.starts_with("Read these notes") {
                self.master_briefs.lock().unwrap().push(task.brief.clone());
                let _ = events.send(HarnessEvent::Text { text: "Master says: follow the steer note.".into() }).await;
                return Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None });
            }
            self.worker_briefs.lock().unwrap().push(task.brief.clone());
            // When page `a` runs, drop 1 steer note (reaches master before page `b`) and 2 queued notes (batched into 1 turn after finish).
            if task.brief.contains("app/a/") {
                let mut inj = self.injected.lock().unwrap();
                if !*inj {
                    *inj = true;
                    self.live.add_note_full(&self.run_id, "master", "STEER_NOTE_FOR_B", None, false).unwrap();
                    self.live.add_note_full(&self.run_id, "master", "QUEUED_ONE", Some("agent"), true).unwrap();
                    self.live.add_note_full(&self.run_id, "master", "QUEUED_TWO", Some("agent"), true).unwrap();
                }
                let file = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(&file, "export const a = 1;\n")?;
            } else if task.brief.contains("app/b/") {
                let file = task.cwd.join("app/b/page.ts");
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(&file, "export const b = 2;\n")?;
            } else {
                // Batched Agent turn after initial run settles.
                let file = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(&file, "export const a = 2;\n")?;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("a1-queue-steer");
    let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::in_project(&tmp.0));
    let live = Arc::new(crate::live::Live::new(store.clone()));
    let run_id = "a1-run".to_string();
    let h = Arc::new(A1Harness {
        live: live.clone(),
        run_id: run_id.clone(),
        master_briefs: Mutex::new(Vec::new()),
        worker_briefs: Mutex::new(Vec::new()),
        injected: Mutex::new(false),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &["a"])]), true, 1);
    cfg.run_id = run_id.clone();
    cfg.store = Some(store);
    cfg.live = Some(live.clone());
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    // 1. Steer note reached master before page `b`, and queued notes did NOT leak into master consult.
    let masters = h.master_briefs.lock().unwrap();
    assert!(
        masters.iter().any(|b| b.contains("STEER_NOTE_FOR_B")),
        "expected steer note to reach master before page b, got: {masters:#?}"
    );
    assert!(
        masters.iter().all(|b| !b.contains("QUEUED_ONE") && !b.contains("QUEUED_TWO")),
        "queued notes must not steer the active run: {masters:#?}"
    );

    // 2. Both queued notes opened ONE follow-up AgentTurn together, in order, after the initial run settled.
    let workers = h.worker_briefs.lock().unwrap();
    let queued_turns: Vec<&String> = workers
        .iter()
        .filter(|b| b.contains("QUEUED_ONE") || b.contains("QUEUED_TWO"))
        .collect();
    assert_eq!(
        queued_turns.len(),
        1,
        "two queued notes must batch into exactly one follow-up turn, got: {queued_turns:#?}"
    );
    let combined = queued_turns[0];
    let p1 = combined.find("QUEUED_ONE").expect("QUEUED_ONE in turn");
    let p2 = combined.find("QUEUED_TWO").expect("QUEUED_TWO in turn");
    assert!(p1 < p2, "queued notes must preserve order");
}

#[tokio::test]
async fn h1_pending_approval_marks_run_blocked_needs_you_and_approving_clears_it() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let parsed = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    struct AskOnceHarness;
    #[async_trait]
    impl Harness for AskOnceHarness {
        fn id(&self) -> &'static str {
            "h1-ask"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let decision = gate
                .decide_async(&tm_harness::PermissionRequest {
                    tool: "bash".into(),
                    kind: tm_harness::ToolKind::Execute,
                    command: Some("npm i".into()),
                    paths: vec![],
                    url: None,
                })
                .await;
            assert_eq!(decision, tm_harness::Decision::Allow);
            let file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "export const ok = true;\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("h1-needs-you");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    options.harness = Arc::new(|_| Ok(Arc::new(AskOnceHarness) as Arc<dyn Harness>));
    options.approvals = crate::approvals::Policy {
        mode: crate::approvals::Mode::Risky,
        timeout: std::time::Duration::from_secs(30),
    };
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-h1",
            "plan": planned,
            "yes": true,
            "roles": {
                "worker": "h1-ask",
                "mid": "h1-ask",
                "master": "h1-ask",
                "reviewer": "h1-ask",
                "verifier": "h1-ask"
            }
        })),
    )
    .await;
    assert_eq!(st, 202);

    // Wait briefly until the pending approval is registered.
    let mut approval_id = None;
    for _ in 0..80 {
        let (_, pending) = call(&addr, Some(&token), "GET", "/api/approvals?run=r-h1", None).await;
        if let Some(first) = pending["approvals"].as_array().and_then(|a| a.first()) {
            approval_id = first["id"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let approval_id = approval_id.expect("pending approval registered");

    // H1: Run reports `state: "blocked"`, `needs_you: true`, and explain reason mentioning `bash: npm i`.
    let (st, list) = call(&addr, Some(&token), "GET", "/api/runs", None).await;
    assert_eq!(st, 200);
    let row = list["runs"].as_array().unwrap().iter().find(|r| r["id"] == "r-h1").unwrap();
    assert_eq!(row["state"], "blocked");
    assert_eq!(row["needs_you"], true);
    let reason = row["state_reason"].as_str().unwrap();
    assert!(reason.contains("bash: npm i"), "expected explain reason to name tool+cmd, got: {reason}");

    // Approve it -> `needs_you` clears immediately.
    let (st, _) = call(&addr, Some(&token), "POST", &format!("/api/approvals/{approval_id}/approve"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200);

    let (st, after) = call(&addr, Some(&token), "GET", "/api/runs", None).await;
    assert_eq!(st, 200);
    let row_after = after["runs"].as_array().unwrap().iter().find(|r| r["id"] == "r-h1").unwrap();
    assert_eq!(row_after["needs_you"], false);
    assert_ne!(row_after["state"], "blocked");

    drop(server);
}

#[tokio::test]
async fn a2_rewind_restores_checkpoint_and_drops_later_turns_from_view_and_next_brief() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let parsed = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    async fn wait_idle(addr: &str, token: &str, run: &str) {
        for _ in 0..160 {
            let (_, detail) = call(addr, Some(token), "GET", &format!("/api/runs/{run}"), None).await;
            if detail["active"] == false && matches!(detail["phase"].as_str(), Some("done") | Some("failed")) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("run {run} did not settle in time");
    }

    struct MultiTurnHarness {
        briefs: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for MultiTurnHarness {
        fn id(&self) -> &'static str {
            "a2-harness"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            let file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(file.parent().unwrap())?;
            if task.brief.contains("TURN3_BAD_TASK") {
                let _ = events.send(HarnessEvent::Text { text: "TURN3_AGENT_MARKER".into() }).await;
                std::fs::write(&file, "export const v = 'turn3-bad';\n")?;
                std::fs::write(task.cwd.join("app/a/extra.ts"), "export const extra = true;\n")?;
            } else if task.brief.contains("TURN3_FIXED_TASK") {
                std::fs::write(&file, "export const v = 'turn3-fixed';\n")?;
            } else if task.brief.contains("TURN2_TASK") {
                let _ = events.send(HarnessEvent::Text { text: "TURN2_AGENT_MARKER".into() }).await;
                std::fs::write(&file, "export const v = 'turn2';\n")?;
            } else {
                std::fs::write(&file, "export const v = 'turn1';\n")?;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("a2-rewind");
    let h = Arc::new(MultiTurnHarness { briefs: Mutex::new(Vec::new()) });
    let h_clone = h.clone();
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    options.harness = Arc::new(move |_| Ok(h_clone.clone() as Arc<dyn Harness>));
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    // Turn 1
    let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-a2",
            "plan": planned,
            "yes": true,
            "roles": { "worker": "a2-harness", "mid": "a2-harness", "master": "a2-harness", "reviewer": "a2-harness", "verifier": "a2-harness" }
        })),
    )
    .await;
    assert_eq!(st, 202);
    wait_idle(&addr, &token, "r-a2").await;
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const v = 'turn1';\n");

    // Turn 2
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-a2/notes",
        Some(serde_json::json!({ "to": "master", "text": "TURN2_TASK", "mode": "agent" })),
    )
    .await;
    assert_eq!(st, 200);
    wait_idle(&addr, &token, "r-a2").await;
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const v = 'turn2';\n");

    // Turn 3 (bad turn that modifies page.ts and adds extra.ts)
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-a2/notes",
        Some(serde_json::json!({ "to": "master", "text": "TURN3_BAD_TASK", "mode": "agent" })),
    )
    .await;
    assert_eq!(st, 200);
    wait_idle(&addr, &token, "r-a2").await;
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const v = 'turn3-bad';\n");
    assert!(tmp.0.join("app/a/extra.ts").exists());

    // Verify checkpoints exist for turns 1, 2, 3.
    let (st, ckpts) = call(&addr, Some(&token), "GET", "/api/runs/r-a2/checkpoints", None).await;
    assert_eq!(st, 200);
    let turns: Vec<u64> = ckpts["turn_checkpoints"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["turn"].as_u64())
        .collect();
    assert!(turns.contains(&1) && turns.contains(&2) && turns.contains(&3), "missing checkpoints: {turns:?}");

    // Rewind from turn 3 with `revert_files: true`: restores turn 2's files and drops turn 3's agents.
    let (st, rewound) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-a2/rewind",
        Some(serde_json::json!({ "turn": 3, "revert_files": true })),
    )
    .await;
    assert_eq!(st, 200, "rewind failed: {rewound}");
    assert_eq!(rewound["message"], "TURN3_BAD_TASK");
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const v = 'turn2';\n");
    assert!(!tmp.0.join("app/a/extra.ts").exists(), "file created in turn 3 must be removed on revert");

    // Transcript no longer contains turn 3's agent marker.
    let (st, agents) = call(&addr, Some(&token), "GET", "/api/runs/r-a2/agents", None).await;
    assert_eq!(st, 200);
    let dump = agents.to_string();
    assert!(dump.contains("TURN2_AGENT_MARKER"), "turn 2 must remain in view");
    assert!(!dump.contains("TURN3_AGENT_MARKER"), "turn 3 must be gone from view");
    assert!(!dump.contains("TURN3_BAD_TASK"), "turn 3 message must be gone from view");

    // Next turn brief does not carry turn 3's dropped message.
    let before_count = h.briefs.lock().unwrap().len();
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-a2/notes",
        Some(serde_json::json!({ "to": "master", "text": "TURN3_FIXED_TASK", "mode": "agent" })),
    )
    .await;
    assert_eq!(st, 200);
    wait_idle(&addr, &token, "r-a2").await;
    let briefs = h.briefs.lock().unwrap();
    let new_brief = &briefs[before_count];
    assert!(new_brief.contains("TURN3_FIXED_TASK"));
    assert!(!new_brief.contains("TURN3_BAD_TASK"));
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const v = 'turn3-fixed';\n");

    drop(server);
}

#[tokio::test]
async fn o4_provider_reporting_85_pct_shows_warning_and_is_skipped_by_auto() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let parsed = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    let tmp = repo("o4-usage");

    struct RateLimitHarness;
    #[async_trait]
    impl Harness for RateLimitHarness {
        fn id(&self) -> &'static str {
            "claude-code"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let _ = events
                .send(HarnessEvent::RateLimit(tm_harness::RateLimitReport {
                    window_5h_pct: Some(85.0),
                    reset_5h: Some("2099-01-01T05:00:00Z".into()),
                    window_7d_pct: Some(40.0),
                    reset_7d: Some("2099-01-08T00:00:00Z".into()),
                    source: Some("claude-cli".into()),
                }))
                .await;
            let page_file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
            std::fs::write(&page_file, "export const a = 1;\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "done".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(RateLimitHarness);
    let h_clone = h.clone();
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    options.harness = Arc::new(move |_| Ok(h_clone.clone()));
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    // Seed ledger history so claude and codex both have clean worker history (claude slightly cheaper/preferred).
    let records = Records::files(&tmp.0);
    for i in 0..4 {
        records
            .charge(
                "hist-claude",
                &tm_core::LedgerEntry {
                    at: "2026-11-22T10:00:00Z".into(),
                    agent: Some(format!("page:p{i}")),
                    role: tm_core::Role::Worker,
                    harness: "claude".into(),
                    model: Some("claude-sonnet".into()),
                    model_requested: None,
                    model_used: None,
                    page: Some(format!("p{i}")),
                    ok: true,
                    input: 100,
                    output: 50,
                    cache_read: 0,
                    cache_write: 0,
                    cost_usd: Some(0.01),
                    seconds: 1.0,
                    refused: Vec::new(),
                    unit: None,
                    priced_by: None,
                    brief_hash: None,
                    difficulty: Some("normal".into()),
                    language: Some("general".into()),
                    requests: None,
                    mcp_calls: None,
                    mcp_reply_bytes: None,
                },
            )
            .unwrap();
        records
            .charge(
                "hist-codex",
                &tm_core::LedgerEntry {
                    at: "2026-11-22T10:00:00Z".into(),
                    agent: Some(format!("page:q{i}")),
                    role: tm_core::Role::Worker,
                    harness: "codex".into(),
                    model: Some("gpt-5".into()),
                    model_requested: None,
                    model_used: None,
                    page: Some(format!("q{i}")),
                    ok: true,
                    input: 200,
                    output: 100,
                    cache_read: 0,
                    cache_write: 0,
                    cost_usd: Some(0.05),
                    seconds: 2.0,
                    refused: Vec::new(),
                    unit: None,
                    priced_by: None,
                    brief_hash: None,
                    difficulty: Some("normal".into()),
                    language: Some("general".into()),
                    requests: None,
                    mcp_calls: None,
                    mcp_reply_bytes: None,
                },
            )
            .unwrap();
    }

    // Run once so the fixture harness emits its 85% rate-limit event.
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-o4",
            "plan": plan(&[("a", &[])]),
            "yes": true,
            "roles": { "worker": "claude", "mid": "claude", "master": "claude", "reviewer": "claude", "verifier": "claude" }
        })),
    )
    .await;
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, r) = call(&addr, Some(&token), "GET", "/api/runs/r-o4", None).await;
        if r["active"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // GET /api/providers/usage shows claude at 85% with warning = true and oauth_polling = false.
    let (st, body) = call(&addr, Some(&token), "GET", "/api/providers/usage", None).await;
    assert_eq!(st, 200);
    assert_eq!(body["oauth_polling"], false);
    let usage = body["usage"].as_array().unwrap();
    let claude = usage.iter().find(|u| u["provider"] == "claude").expect("claude usage entry");
    assert_eq!(claude["window_5h"]["pct"].as_f64(), Some(85.0));
    assert_eq!(claude["warning"], true);

    // Roles::resolve_auto_with_usage skips claude (near limit) and selects codex instead.
    let mut near = std::collections::BTreeSet::new();
    near.insert("claude".to_string());
    let mut roles = crate::Roles {
        worker: "auto".into(),
        mid: "claude".into(),
        master: "codex".into(),
        reviewer: "claude".into(),
        verifier: "claude".into(),
    };
    let mut models = crate::Models::default();
    roles.resolve_auto_with_usage(&records, &mut models, "normal", "general", &near);
    assert_eq!(roles.worker, "codex", "Auto must skip claude at 85% and pick codex");

    drop(server);
}

#[tokio::test]
async fn h2_interrupted_worker_resumes_with_recorded_session_id_without_resending_brief() {
    let tmp = repo("h2-resume");

    struct ResumingHarness {
        fresh_briefs: Mutex<Vec<String>>,
        resumed_calls: Mutex<Vec<(String, String)>>,
        interrupt_once: std::sync::atomic::AtomicBool,
        cancelled: Arc<tokio::sync::Notify>,
    }
    #[async_trait]
    impl Harness for ResumingHarness {
        fn id(&self) -> &'static str {
            "claude-code"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.fresh_briefs.lock().unwrap().push(task.brief.clone());
            let _ = events
                .send(HarnessEvent::SessionStarted { session_id: "sess-h2-restart".into() })
                .await;
            if self.interrupt_once.swap(false, std::sync::atomic::Ordering::SeqCst) {
                // Wait for the test to observe `sess-h2-restart` and cancel the first drive,
                // instead of racing a fixed sleep against the 50ms transcript flush interval.
                let _ = tokio::time::timeout(Duration::from_secs(5), self.cancelled.notified()).await;
                anyhow::bail!("simulated daemon restart mid-worker");
            }
            let page_file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
            std::fs::write(&page_file, "export const a = 'fresh';\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "done".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            (self.run(task, gate, events).await, None)
        }
        async fn resume_kept(
            &self,
            session_id: &str,
            prompt: String,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            self.resumed_calls.lock().unwrap().push((session_id.to_string(), prompt));
            let _ = events
                .send(HarnessEvent::SessionStarted { session_id: session_id.to_string() })
                .await;
            let page_file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
            std::fs::write(&page_file, "export const a = 'resumed';\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "continued after restart".into() }).await;
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.005), denied: 0, freed: None, requests: None }),
                None,
            )
        }
    }

    let cancelled = Arc::new(tokio::sync::Notify::new());
    let rh = Arc::new(ResumingHarness {
        fresh_briefs: Mutex::new(Vec::new()),
        resumed_calls: Mutex::new(Vec::new()),
        interrupt_once: std::sync::atomic::AtomicBool::new(true),
        cancelled: cancelled.clone(),
    });
    let h: Arc<dyn Harness> = rh.clone();
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };

    // First drive: worker records session id `sess-h2-restart`, then we cancel mid-flight to simulate restart.
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let mut cfg1 = Config::new(&tmp.0);
    cfg1.run_id = "r-h2".into();
    cfg1.plan = Some(plan(&[("a", &[])]));
    cfg1.yes = true;
    cfg1.checks = false;
    cfg1.runtime_checks = false;
    cfg1.browser = false;
    cfg1.code_mode = false;
    cfg1.cancel = cancel_rx;
    let first = tokio::spawn(crate::drive(cfg1, harnesses.clone()));
    // Wait until session id is recorded in transcript, then abort/cancel.
    let store: Arc<dyn crate::Store> = Arc::new(crate::FileStore::in_project(&tmp.0));
    let live_check = crate::live::Live::new(store);
    for _ in 0..80 {
        let (_, entries) = live_check.read("r-h2", 0);
        if entries.iter().any(|e| e.get("session_id").and_then(|v| v.as_str()) == Some("sess-h2-restart")) {
            let _ = cancel_tx.send(true);
            cancelled.notify_one();
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let _ = first.await;
    let fresh_before = rh.fresh_briefs.lock().unwrap().len();
    assert!(fresh_before >= 1, "first run must have invoked worker once");

    // Second drive (after restart): resumes the in-flight page using `sess-h2-restart` without resending the full brief.
    let mut cfg2 = Config::new(&tmp.0);
    cfg2.run_id = "r-h2".into();
    cfg2.yes = true;
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.browser = false;
    cfg2.code_mode = false;
    let out = crate::drive(cfg2, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });

    let resumed = rh.resumed_calls.lock().unwrap();
    assert_eq!(resumed.len(), 1, "restarted worker must resume via resume_kept");
    assert_eq!(resumed[0].0, "sess-h2-restart");
    assert!(resumed[0].1.contains("daemon restarted"), "resume prompt was: {}", resumed[0].1);
    assert_eq!(
        rh.fresh_briefs.lock().unwrap().len(),
        fresh_before,
        "full brief must not be resent on successful session resume"
    );
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'resumed';\n");
}

#[tokio::test]
async fn o7_idle_warm_session_is_detached_and_resumed_by_session_id_on_repair() {
    let tmp = repo("o7-hibernate");

    let detached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let follow_ups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let resumed_ids = Arc::new(Mutex::new(Vec::<String>::new()));

    struct FakeKeptSession {
        sid: String,
        detached: Arc<std::sync::atomic::AtomicBool>,
        follow_ups: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait]
    impl tm_harness::Session for FakeKeptSession {
        async fn follow_up(
            &mut self,
            _text: String,
            _events: tokio::sync::mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.follow_ups.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
        fn session_id(&self) -> Option<&str> {
            Some(&self.sid)
        }
        fn detach(self: Box<Self>) -> Option<String> {
            self.detached.store(true, std::sync::atomic::Ordering::SeqCst);
            Some(self.sid.clone())
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct HibernateHarness {
        detached: Arc<std::sync::atomic::AtomicBool>,
        follow_ups: Arc<std::sync::atomic::AtomicUsize>,
        resumed_ids: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl Harness for HibernateHarness {
        fn id(&self) -> &'static str {
            "claude-code"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            _events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            let _ = events
                .send(HarnessEvent::SessionStarted { session_id: "sess-o7-warm".into() })
                .await;
            // Write a file outside owned glob `app/a/**` to trigger CheckFailed -> repair turn.
            std::fs::write(task.cwd.join("outside.txt"), "oops\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "first try".into() }).await;
            let sess: Box<dyn tm_harness::Session> = Box::new(FakeKeptSession {
                sid: "sess-o7-warm".into(),
                detached: self.detached.clone(),
                follow_ups: self.follow_ups.clone(),
            });
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None }),
                Some(sess),
            )
        }
        async fn resume_kept(
            &self,
            session_id: &str,
            _prompt: String,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            self.resumed_ids.lock().unwrap().push(session_id.to_string());
            // Remove stray file and write the valid owned file.
            let _ = std::fs::remove_file(task.cwd.join("outside.txt"));
            let page_file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
            std::fs::write(&page_file, "export const a = 'repaired-by-id';\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "fixed via resume".into() }).await;
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.005), denied: 0, freed: None, requests: None }),
                None,
            )
        }
    }

    let h: Arc<dyn Harness> = Arc::new(HibernateHarness {
        detached: detached.clone(),
        follow_ups: follow_ups.clone(),
        resumed_ids: resumed_ids.clone(),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };

    let mut cfg = Config::new(&tmp.0);
    cfg.run_id = "r-o7".into();
    cfg.plan = Some(plan(&[("a", &[])]));
    cfg.yes = true;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;
    cfg.code_mode = false;
    // Immediate idle eviction (1 ns) forces the warm session to detach after turn 1 and resume by id on repair.
    cfg.warm_idle = Duration::from_nanos(1);

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert!(detached.load(std::sync::atomic::Ordering::SeqCst), "idle warm session must be detached");
    assert_eq!(follow_ups.load(std::sync::atomic::Ordering::SeqCst), 0, "detached session must not receive live follow_up");
    assert_eq!(*resumed_ids.lock().unwrap(), vec!["sess-o7-warm".to_string()]);
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'repaired-by-id';\n");
}









#[tokio::test]
async fn o6_agent_status_writes_status_transcript_entry() {
    use tm_dictionary::{Extension, Grant};

    let tmp = repo("o6-status");
    let store: Arc<dyn crate::Store> = Arc::new(crate::FileStore::in_project(&tmp.0));
    let records = crate::store::Records::new(store.clone());
    let live = Arc::new(crate::live::Live::new(store));
    let status = Arc::new(crate::code::StatusTools::new(live.clone()));
    status.register_tag(
        "page:a",
        serde_json::json!({ "id": "page:a", "role": "worker", "page": "a", "harness": "fake", "call": 1 }),
    );
    let grant = Grant {
        run: "r-o6".into(),
        page: "a".into(),
        unit: String::new(),
    };

    // 1. Direct MCP tool (`set_status`) works without Code Mode.
    let res = status
        .call(
            &grant,
            "set_status",
            &serde_json::json!({ "text": "wiring form validation\nignored second line" }),
        )
        .await
        .expect("set_status handled");
    assert_ne!(res["isError"], true, "set_status error: {res}");

    // 2. `status(text)` inside `run_code` writes another status entry if node is available.
    if let Some(code) = crate::code::CodeTools::new(None) {
        code.attach_runtime(live.clone(), records.clone(), status.clone());
        let gate: Arc<dyn PermissionGate> = Arc::new(tm_harness::WorktreeGate::new(&tmp.0, vec![]));
        code.attach("a", &tmp.0, gate, None);
        let out = code
            .call(
                &grant,
                "run_code",
                &serde_json::json!({ "code": "const r = await status('running visual checks'); return r;" }),
            )
            .await
            .expect("run_code handled");
        assert_ne!(out["isError"], true, "run_code status() failed: {out}");
    }

    // The transcript writer buffers; read what it holds, not what reached the disk so far.
    live.flush("r-o6");
    let entries = records.transcript("r-o6").unwrap();
    let statuses: Vec<&str> = entries
        .iter()
        .filter(|e| e["kind"] == "status")
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert!(
        statuses.contains(&"wiring form validation"),
        "expected MCP status entry in transcript, got {entries:?}"
    );
    if crate::code::CodeTools::new(None).is_some() {
        assert!(
            statuses.contains(&"running visual checks"),
            "expected run_code status entry in transcript, got {entries:?}"
        );
    }
}

#[tokio::test]
async fn h4_wait_helper_waits_for_port_http_url_log_and_sibling_agent() {
    use tokio::io::AsyncWriteExt;
    use tm_dictionary::{Extension, Grant};

    let Some(code) = crate::code::CodeTools::new(None) else {
        return;
    };

    let tmp = repo("h4-wait");
    let store: Arc<dyn crate::Store> = Arc::new(crate::FileStore::in_project(&tmp.0));
    let records = crate::store::Records::new(store.clone());
    let live = Arc::new(crate::live::Live::new(store));
    let status = Arc::new(crate::code::StatusTools::new(live.clone()));
    code.attach_runtime(live.clone(), records.clone(), status);
    let gate: Arc<dyn PermissionGate> = Arc::new(tm_harness::WorktreeGate::new(&tmp.0, vec![]));
    code.attach("b", &tmp.0, gate, None);

    let grant = Grant {
        run: "r-h4".into(),
        page: "b".into(),
        unit: String::new(),
    };

    // 1. Start a tiny loopback HTTP server on an ephemeral port.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut s, _)) = listener.accept().await else { break };
            tokio::spawn(async move {
                let mut buf = [0u8; 512];
                let _ = tokio::io::AsyncReadExt::read(&mut s, &mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                    .await;
            });
        }
    });

    // 2. Write a log line after 80ms so wait({ log }) actually polls until it appears.
    let log_path = tmp.0.join("dev.log");
    std::fs::write(&log_path, "booting...\n").unwrap();
    let log_clone = log_path.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = std::fs::write(&log_clone, "booting...\nServer READY on port\n");
    });

    // 3. Emit sibling page `a` PlanReady + PlanApproved + WorkerFinished(Passed) after 80ms.
    let p = plan(&[("a", &[]), ("b", &[])]);
    records
        .save_events("r-h4", &[tm_core::Event::PlanReady(p.clone()), tm_core::Event::PlanApproved])
        .unwrap();
    let records_clone = records.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = records_clone.save_events(
            "r-h4",
            &[
                tm_core::Event::PlanReady(p),
                tm_core::Event::PlanApproved,
                tm_core::Event::WorkerFinished {
                    page: "a".into(),
                    outcome: tm_core::WorkerOutcome::Passed,
                },
            ],
        );
    });

    let script = format!(
        r#"
const byPort = await wait({{ port: {port}, timeout: 3 }});
const byUrl = await wait({{ url: "http://127.0.0.1:{port}/health", timeout: 3 }});
const byLog = await wait({{ log: {{ path: "dev.log", pattern: "READY" }}, timeout: 3 }});
const byAgent = await wait({{ agent: "page:a", timeout: 3 }});
const timedOut = await wait({{ log: {{ path: "dev.log", pattern: "NEVER_APPEARS" }}, timeoutMs: 120 }});
return {{ byPort, byUrl, byLog, byAgent, timedOut }};
"#
    );

    let out = code
        .call(&grant, "run_code", &serde_json::json!({ "code": script }))
        .await
        .expect("run_code handled");
    server.abort();

    assert_ne!(out["isError"], true, "run_code wait() failed: {out}");
    let text = out["content"][0]["text"].as_str().unwrap_or("");
    let r: serde_json::Value = serde_json::from_str(text).expect("json result from run_code");
    assert_eq!(r["byPort"]["ok"], true, "wait port failed: {r}");
    assert_eq!(r["byUrl"]["ok"], true, "wait url failed: {r}");
    assert_eq!(r["byUrl"]["status"], 200, "wait url status: {r}");
    assert_eq!(r["byLog"]["ok"], true, "wait log failed: {r}");
    assert!(
        r["byLog"]["log"].as_str().unwrap_or("").contains("READY"),
        "expected matched log line: {r}"
    );
    assert_eq!(r["byAgent"]["ok"], true, "wait agent failed: {r}");
    assert_eq!(r["byAgent"]["state"], "passed", "wait agent state: {r}");
    assert_eq!(r["timedOut"]["ok"], false, "expected timeout false: {r}");
    assert_eq!(r["timedOut"]["timeout"], true, "expected timeout flag: {r}");
}

#[tokio::test]
async fn o3_batched_diff_review_groups_three_comments_on_two_pages_into_two_notes_and_one_turn() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let parsed = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    async fn wait_idle(addr: &str, token: &str, run: &str) {
        for _ in 0..160 {
            let (_, detail) = call(addr, Some(token), "GET", &format!("/api/runs/{run}"), None).await;
            if detail["active"] == false && matches!(detail["phase"].as_str(), Some("done") | Some("failed")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    struct O3Harness;
    #[async_trait]
    impl Harness for O3Harness {
        fn id(&self) -> &'static str {
            "o3-harness"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let page = if task.brief.contains("app/b/") { "b" } else { "a" };
            let file = task.cwd.join(format!("app/{page}/page.ts"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("export const p = '{page}';\n"))?;
            let _ = events.send(HarnessEvent::Text { text: "updated".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let tmp = repo("o3-batch-review");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    opts.harness = Arc::new(|_| Ok(Arc::new(O3Harness) as Arc<dyn Harness>));
    let server = crate::api::Server::serve(opts).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let token = paired["token"].as_str().unwrap().to_string();

    // Turn 1: build pages `a` (app/a/**) and `b` (app/b/**).
    let planned = serde_json::to_value(plan(&[("a", &[]), ("b", &[])])).unwrap();
    let (st, _) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-o3",
            "plan": planned,
            "yes": true,
            "roles": { "worker": "o3-harness", "mid": "o3-harness", "master": "o3-harness", "reviewer": "o3-harness", "verifier": "o3-harness" }
        })),
    )
    .await;
    assert_eq!(st, 202);
    wait_idle(&addr, &token, "r-o3").await;

    // Send 3 line comments across 2 pages in one batch; expect 2 notes and 1 follow-up turn.
    let (status, resp) = call(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-o3/notes/batch",
        Some(serde_json::json!({
            "comments": [
                { "file": "app/a/page.ts", "line": 12, "text": "Rename button label" },
                { "file": "app/a/helper.ts", "line": 4, "text": "Handle null case" },
                { "file": "app/b/page.ts", "line": 22, "text": "Fix alignment" }
            ],
            "mode": "agent"
        })),
    )
    .await;
    assert_eq!(status, 200, "batch notes failed: {resp}");
    assert_eq!(resp["count"], 2, "3 comments on 2 pages must group into 2 notes: {resp}");
    let notes = resp["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    let note_a = notes.iter().find(|n| n["to"] == "page:a").expect("note for page:a");
    let note_b = notes.iter().find(|n| n["to"] == "page:b").expect("note for page:b");
    let text_a = note_a["text"].as_str().unwrap();
    let text_b = note_b["text"].as_str().unwrap();
    assert!(
        text_a.contains("app/a/page.ts:12") && text_a.contains("app/a/helper.ts:4"),
        "note_a missing anchors: {text_a}"
    );
    assert!(text_b.contains("app/b/page.ts:22"), "note_b missing anchor: {text_b}");

    wait_idle(&addr, &token, "r-o3").await;
    let transcript = Records::files(&tmp.0).transcript("r-o3").unwrap();
    let turn_entries: Vec<_> = transcript.iter().filter(|e| e["kind"] == "turn").collect();
    assert_eq!(
        turn_entries.len(),
        1,
        "batched comments must open exactly one turn, got {turn_entries:?}"
    );
}

#[tokio::test]
async fn o2_preview_design_mode_proxy_and_capture_routes_h1_to_page_worker() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_raw(addr: &str, token: Option<&str>, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, body.to_string())
    }

    let tmp = repo("o2-design-mode");
    std::fs::write(
        tmp.0.join("index.html"),
        "<!doctype html><html><head><title>Demo</title><link rel=\"stylesheet\" href=\"/styles.css\"></head><body><h1 data-source=\"app/a/page.ts\">Hello World</h1><script src=\"/assets/app.js\"></script><script src=\"//cdn.test/x.js\"></script></body></html>",
    )
    .unwrap();
    git(&tmp.0, &["add", "index.html"]);
    git(&tmp.0, &["commit", "-m", "add index.html"]);

    struct O2Harness;
    #[async_trait]
    impl Harness for O2Harness {
        fn id(&self) -> &'static str {
            "o2-harness"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let page = if task.brief.contains("app/b/") { "b" } else { "a" };
            let file = task.cwd.join(format!("app/{page}/page.ts"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, "export const ok = true;\n")?;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    opts.harness = Arc::new(|_| Ok(Arc::new(O2Harness) as Arc<dyn Harness>));
    let server = crate::api::Server::serve(opts).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired_raw) = call_raw(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let paired: serde_json::Value = serde_json::from_str(&paired_raw).unwrap();
    let token = paired["token"].as_str().unwrap().to_string();

    // Run a 2-page build so `r-o2` has a real plan with `a` -> `app/a/**` and `b` -> `app/b/**`.
    let planned = serde_json::to_value(plan(&[("a", &[]), ("b", &[])])).unwrap();
    let (st, _) = call_raw(
        &addr,
        Some(&token),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-o2",
            "plan": planned,
            "yes": true,
            "roles": { "worker": "o2-harness", "mid": "o2-harness", "master": "o2-harness", "reviewer": "o2-harness", "verifier": "o2-harness" }
        })),
    )
    .await;
    assert_eq!(st, 202);
    for _ in 0..160 {
        let (_, b) = call_raw(&addr, Some(&token), "GET", "/api/runs/r-o2", None).await;
        let v: serde_json::Value = serde_json::from_str(&b).unwrap_or_default();
        if v["active"] == false && v["phase"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Start preview (uses static fallback serving index.html).
    let (st_start, body_start) = call_raw(&addr, Some(&token), "POST", "/api/runs/r-o2/preview", Some(serde_json::json!({}))).await;
    assert!(matches!(st_start, 200 | 202), "preview start failed ({st_start}): {body_start}");
    for _ in 0..40 {
        let (_, b) = call_raw(&addr, Some(&token), "GET", "/api/runs/r-o2/preview", None).await;
        if b.contains("\"running\"") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Fetch via same-origin preview proxy with ?token=... and verify base tag, root-path rewriting, and h1.
    let (st_proxy, html) = call_raw(
        &addr,
        None,
        "GET",
        &format!("/api/runs/r-o2/preview/proxy/?token={token}"),
        None,
    )
    .await;
    assert_eq!(st_proxy, 200, "preview proxy failed: {html}");
    assert!(
        html.contains("<base href=\"/api/runs/r-o2/preview/proxy/\">"),
        "missing base tag in proxied html: {html}"
    );
    assert!(
        html.contains("href=\"/api/runs/r-o2/preview/proxy/styles.css\""),
        "root href was not rewritten: {html}"
    );
    assert!(
        html.contains("src=\"/api/runs/r-o2/preview/proxy/assets/app.js\""),
        "root src was not rewritten: {html}"
    );
    assert!(
        html.contains("src=\"//cdn.test/x.js\""),
        "protocol-relative src should stay untouched: {html}"
    );
    assert!(html.contains("Hello World"), "missing h1 content in proxied html: {html}");

    // Capture the <h1> and verify it routes to owning worker `page:a`.
    let (st_cap, cap_body) = call_raw(
        &addr,
        Some(&token),
        "POST",
        "/api/runs/r-o2/preview/capture",
        Some(serde_json::json!({
            "selector": "body > h1",
            "outer_html": "<h1 data-source=\"app/a/page.ts\">Hello World</h1>",
            "styles": { "font-size": "32px", "color": "rgb(255, 255, 255)" },
            "path": "/",
            "source_file": "app/a/page.ts"
        })),
    )
    .await;
    assert_eq!(st_cap, 200, "preview capture failed: {cap_body}");
    let cap: serde_json::Value = serde_json::from_str(&cap_body).unwrap();
    assert_eq!(cap["owner"], "page:a");
    assert_eq!(cap["page"], "a");
    assert_eq!(cap["selector"], "body > h1");

    // Stop preview cleanly.
    let _ = call_raw(&addr, Some(&token), "POST", "/api/runs/r-o2/preview/stop", Some(serde_json::json!({}))).await;
}

/// H3: a builder handed off mid-turn keeps running in the holder, and the next daemon's drive
/// picks the same process up: its turn ends once, in the call it began, and nothing it had
/// already said is said again.
/// A stand-in for `claude -p` in `side`: it builds page `a`, says one thing, waits for the
/// `go` file, says another and ends its turn. Each start adds a line to `started`.
#[cfg(unix)]
fn fake_claude(side: &Path) -> (PathBuf, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_dir_all(side);
    std::fs::create_dir_all(side).unwrap();
    let (go, started) = (side.join("go"), side.join("started"));
    let script = format!(
        r#"#!/bin/sh
echo x >> '{started}'
echo '{{"type":"system","session_id":"sess-h3-drive"}}'
mkdir -p app/a && echo "export const a = 'held';" > app/a/page.ts
echo '{{"type":"assistant","session_id":"sess-h3-drive","message":{{"content":[{{"type":"text","text":"before the update. "}}]}}}}'
while [ ! -f '{go}' ]; do sleep 0.05; done
echo '{{"type":"assistant","session_id":"sess-h3-drive","message":{{"content":[{{"type":"text","text":"after it."}}]}}}}'
echo '{{"type":"result","is_error":false,"session_id":"sess-h3-drive","total_cost_usd":0.02,"usage":{{"input_tokens":1,"output_tokens":1}}}}'
"#,
        started = started.display(),
        go = go.display()
    );
    let bin = side.join("claude");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    (bin, go, started)
}

/// Every role but the builder: one word, at once.
struct Plain;

#[async_trait]
impl Harness for Plain {
    fn id(&self) -> &'static str {
        "claude-code"
    }
    async fn run(&self, _task: WorkerTask, _gate: Arc<dyn PermissionGate>, events: mpsc::Sender<HarnessEvent>) -> anyhow::Result<RunSummary> {
        let _ = events.send(HarnessEvent::Text { text: "done".into() }).await;
        Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.0), denied: 0, freed: None, requests: None })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn h3_a_builder_handed_off_mid_turn_goes_on_in_the_next_daemon_without_starting_again() {
    let tmp = repo("h3-handoff");
    let side = socket_temp_dir().join(format!("tm-h3-side-{}", std::process::id()));
    let (bin, go, started) = fake_claude(&side);
    let plain: Arc<dyn Harness> = Arc::new(Plain);
    let worker: Arc<dyn Harness> = Arc::new(tm_harness::claude::ClaudeCode { binary: bin.display().to_string(), sandbox: None });
    let harnesses = Harnesses { worker, mid: plain.clone(), master: plain.clone(), reviewer: plain.clone(), verifier: plain };

    let holder = tm_harness::hold::in_process(&side.join("hold")).unwrap();
    let store: Arc<dyn crate::Store> = Arc::new(crate::FileStore::in_project(&tmp.0));
    let live = Arc::new(crate::live::Live::new(store));
    let config = |holder: &tm_harness::hold::Holder| {
        let mut cfg = Config::new(&tmp.0);
        cfg.run_id = "r-h3".into();
        cfg.yes = true;
        cfg.checks = false;
        cfg.runtime_checks = false;
        cfg.browser = false;
        cfg.code_mode = false;
        cfg.live = Some(live.clone());
        cfg.holder = Some(holder.clone());
        cfg
    };
    let mut first = config(&holder);
    first.plan = Some(plan(&[("a", &[])]));
    let running = tokio::spawn(crate::drive(first, harnesses.clone()));
    let said = |text: &str| {
        let (_, entries) = live.read("r-h3", 0);
        entries.iter().filter(|e| e["kind"] == "text" && e["text"].as_str().is_some_and(|t| t.contains(text))).count()
    };
    for _ in 0..200 {
        if said("before the update") > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(said("before the update"), 1, "the builder never got going");

    // The update: the daemon hands its builder off and goes away mid-turn.
    assert_eq!(holder.hand_off(Duration::from_secs(60), Duration::from_millis(200)).await.unwrap(), 1);
    running.abort();
    let _ = running.await;
    live.flush("r-h3");
    let worktree = holder_worktree(&holder).await;
    assert!(worktree.is_dir(), "the handed-off builder's worktree was removed");

    // The builder finishes its turn while no daemon is there; the next one picks it up.
    std::fs::write(&go, "").unwrap();
    let next = tm_harness::hold::Holder::new(holder.socket(), None);
    let out = crate::drive(config(&next), harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    live.flush("r-h3");

    assert_eq!(std::fs::read_to_string(&started).unwrap(), "x\n", "the builder was started a second time");
    assert_eq!((said("before the update"), said("after it")), (1, 1));
    let (_, entries) = live.read("r-h3", 0);
    let builder = |e: &&serde_json::Value| match &e["agent"] {
        serde_json::Value::String(tag) => tag.starts_with("page:a#") || tag.starts_with("unit:a#"),
        agent => agent["role"] != "master" && agent["id"].as_str().is_some_and(|id| id.ends_with(":a")),
    };
    let kinds: Vec<&str> = entries.iter().filter(builder).filter_map(|e| e["kind"].as_str()).filter(|k| matches!(*k, "start" | "end")).collect();
    assert_eq!(kinds, ["start", "end"], "the builder's call should begin once and end once");
    assert!(entries.iter().any(|e| e["kind"] == "end" && e["reattached"] == true));
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'held';\n");
    assert!(next.list().await.unwrap().is_empty(), "the holder still has the builder");
    let _ = std::fs::remove_dir_all(&side);
}

#[cfg(unix)]
async fn holder_worktree(holder: &tm_harness::hold::Holder) -> PathBuf {
    let listed = holder.list().await.unwrap();
    PathBuf::from(listed[0].meta["worktree"].as_str().unwrap())
}

#[tokio::test]
async fn stalled_warm_follow_closes_session_and_falls_back_to_ask_with_full_brief() {
    let tmp = repo("stalled-warm-follow");
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let follow_ups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fresh_briefs = Arc::new(Mutex::new(Vec::<String>::new()));

    struct StallingSession {
        closed: Arc<std::sync::atomic::AtomicBool>,
        follow_ups: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait]
    impl tm_harness::Session for StallingSession {
        async fn follow_up(
            &mut self,
            _text: String,
            _events: tokio::sync::mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.follow_ups.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(tm_harness::Stalled(Duration::from_secs(180)).into())
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
            tm_harness::Freed::default()
        }
    }

    struct FallbackHarness {
        closed: Arc<std::sync::atomic::AtomicBool>,
        follow_ups: Arc<std::sync::atomic::AtomicUsize>,
        fresh_briefs: Arc<Mutex<Vec<String>>>,
        turn: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for FallbackHarness {
        fn id(&self) -> &'static str {
            "claude-code"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            _events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            let n = self.turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.fresh_briefs.lock().unwrap().push(task.brief.clone());
            if n == 0 {
                // First turn writes outside owned glob to trigger a repair sent to the warm session.
                std::fs::write(task.cwd.join("outside.txt"), "bad\n").unwrap();
                let _ = events.send(HarnessEvent::Text { text: "initial".into() }).await;
                let sess: Box<dyn tm_harness::Session> = Box::new(StallingSession {
                    closed: self.closed.clone(),
                    follow_ups: self.follow_ups.clone(),
                });
                (Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None }), Some(sess))
            } else {
                // Fallback fresh ask() receives the full worker brief and fixes the file.
                let _ = std::fs::remove_file(task.cwd.join("outside.txt"));
                let page_file = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
                std::fs::write(&page_file, "export const a = 'recovered';\n").unwrap();
                let _ = events.send(HarnessEvent::Text { text: "fixed on fallback".into() }).await;
                (Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None }), None)
            }
        }
    }

    let h: Arc<dyn Harness> = Arc::new(FallbackHarness {
        closed: closed.clone(),
        follow_ups: follow_ups.clone(),
        fresh_briefs: fresh_briefs.clone(),
        turn: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.warm_idle = Duration::from_secs(600);

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert_eq!(follow_ups.load(std::sync::atomic::Ordering::SeqCst), 1, "repair must first try the open warm session");
    assert!(closed.load(std::sync::atomic::Ordering::SeqCst), "stalled open session must be closed before fallback");
    let briefs = fresh_briefs.lock().unwrap();
    assert_eq!(briefs.len(), 2, "expected initial run + fallback ask()");
    assert!(
        briefs[1].contains("Shared context for every agent of this run") && briefs[1].contains("Build page `a`"),
        "fallback ask() must get the full original worker brief, got:\n{}",
        briefs[1]
    );
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'recovered';\n");
}

#[tokio::test]
async fn single_worker_error_in_join_one_escalates_instead_of_aborting_run() {
    let tmp = repo("join-one-worker-err");

    struct FailingWorker;
    #[async_trait]
    impl Harness for FailingWorker {
        fn id(&self) -> &'static str {
            "failing-worker"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            _events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            anyhow::bail!("unexpected worker crash")
        }
    }

    struct SucceedingMid {
        calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for SucceedingMid {
        fn id(&self) -> &'static str {
            "mid-ok"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let page_file = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(page_file.parent().unwrap()).unwrap();
            std::fs::write(&page_file, "export const a = 'from-mid';\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let worker: Arc<dyn Harness> = Arc::new(FailingWorker);
    let mid_inner = Arc::new(SucceedingMid { calls: std::sync::atomic::AtomicUsize::new(0) });
    let mid: Arc<dyn Harness> = mid_inner.clone();
    let harnesses = Harnesses {
        worker,
        mid: mid.clone(),
        master: mid.clone(),
        reviewer: mid.clone(),
        verifier: mid,
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert!(mid_inner.calls.load(std::sync::atomic::Ordering::SeqCst) >= 1, "expected escalation to mid tier after worker error");
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'from-mid';\n");
}

#[tokio::test]
async fn stalled_worker_in_batch_does_not_abort_sibling_and_retries() {
    let tmp = repo("stalled-batch");

    struct StallThenPass {
        a_calls: std::sync::atomic::AtomicUsize,
        b_calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for StallThenPass {
        fn id(&self) -> &'static str {
            "stall-batch"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Build page `a`") {
                let n = self.a_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // Exhaust ask()'s stall restarts (0..=2) so WorkerJob::Failed(Stalled) reaches join_one().
                if n < 3 {
                    return Err(tm_harness::Stalled(Duration::from_secs(60)).into());
                }
                let f = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(&f, "export const a = 'recovered';\n").unwrap();
            } else if task.brief.contains("Build page `b`") {
                self.b_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                let f = task.cwd.join("app/b/page.ts");
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(&f, "export const b = 'ok';\n").unwrap();
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let inner = Arc::new(StallThenPass {
        a_calls: std::sync::atomic::AtomicUsize::new(0),
        b_calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let h: Arc<dyn Harness> = inner.clone();
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert_eq!(inner.b_calls.load(std::sync::atomic::Ordering::SeqCst), 1, "sibling page b must complete without being aborted");
    assert!(inner.a_calls.load(std::sync::atomic::Ordering::SeqCst) >= 4, "page a should retry after stall reaches join_one");
    assert_eq!(read(&tmp.0.join("app/a/page.ts")), "export const a = 'recovered';\n");
    assert_eq!(read(&tmp.0.join("app/b/page.ts")), "export const b = 'ok';\n");
}

#[tokio::test]
async fn planner_rejects_contract_constants_contradicting_prompt_and_repairs_with_acceptance_test() {
    let tmp = repo("plan-prompt-consistency");
    let planner_briefs = Arc::new(Mutex::new(Vec::<String>::new()));

    struct RepairingPlanner {
        briefs: Arc<Mutex<Vec<String>>>,
        calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for RepairingPlanner {
        fn id(&self) -> &'static str {
            "planner-check"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.briefs.lock().unwrap().push(task.brief.clone());
            let reply = if n == 0 {
                // First attempt contradicts `id|name` with ' | ' and '-+-' and omits an acceptance test.
                serde_json::json!({
                    "kind": "cli",
                    "summary": "Mini SQL",
                    "contracts": [
                        { "path": "minisql/format.py", "content": "SEPARATOR = ' | '\nHEADER_RULE = '-+-'\n" }
                    ],
                    "units": [
                        { "id": "parser", "owned_glob": "minisql/parser.py", "brief": "Parse SQL.", "done": "done" },
                        { "id": "exec", "owned_glob": "minisql/exec.py", "brief": "Execute SQL.", "done": "done" }
                    ],
                    "estimate": { "tokens": 0, "usd": 0 },
                    "dictionary": []
                })
                .to_string()
            } else {
                // Repair fixes the separator, removes the header rule, and locks an acceptance contract test.
                serde_json::json!({
                    "kind": "cli",
                    "summary": "Mini SQL",
                    "contracts": [
                        { "path": "minisql/format.py", "content": "SEPARATOR = '|'\n" },
                        { "path": "tests/test_acceptance_contract.py", "content": "def test_e2e():\n    assert 'id|name\\n1|alice' == 'id|name\\n1|alice'\n" }
                    ],
                    "units": [
                        { "id": "parser", "owned_glob": "minisql/parser.py", "brief": "Parse SQL.", "done": "done" },
                        { "id": "exec", "owned_glob": "minisql/exec.py", "brief": "Execute SQL.", "done": "done" }
                    ],
                    "estimate": { "tokens": 0, "usd": 0 },
                    "dictionary": []
                })
                .to_string()
            };
            let _ = events.send(HarnessEvent::Text { text: reply }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(RepairingPlanner {
        briefs: planner_briefs.clone(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let mut cfg = Config::new(&tmp.0);
    cfg.run_id = "plan-consistency".into();
    cfg.prompt = Some(
        "Build a mini SQL CLI that prints query results as `id|name`.\n\n\
         Input:\n```sql\nSELECT id, name FROM users;\n```\n\
         Output:\n```\nid|name\n1|alice\n```\n"
            .into(),
    );
    cfg.yes = false; // stop at NeedsApproval once plan is accepted
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert!(matches!(out, Outcome::NeedsApproval { .. }), "expected repaired plan to reach NeedsApproval, got {out:?}");
    let briefs = planner_briefs.lock().unwrap();
    assert_eq!(briefs.len(), 2, "expected initial plan rejected and repaired in one round");
    assert!(briefs[0].contains("id|name") && briefs[0].contains("end-to-end acceptance"), "initial planner brief must carry extracted I/O examples");
    assert!(briefs[1].contains("SEPARATOR") && briefs[1].contains("HEADER_RULE"), "repair brief must cite the contradicting constants: {}", briefs[1]);
}

#[tokio::test]
async fn verify_reports_import_failure_reasons_and_keeps_parallel_build_timings() {
    let tmp = repo("verify-import-timings");
    // Give the project a minimal passing Python test so parallel runtime steps run alongside static checks.
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(tmp.0.join("tests/test_smoke.py"), "def test_ok():\n    assert True\n").unwrap();
    let _ = crate::git::commit_paths(&tmp.0, "add smoke test", &["tests/test_smoke.py".into()]);

    struct CrossImportHarness {
        fixed: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Harness for CrossImportHarness {
        fn id(&self) -> &'static str {
            "cross-import"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn tm_harness::PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Build page `a`") {
                let f = task.cwd.join("app/a/page.ts");
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                if task.brief.contains("Checks failed last time") {
                    self.fixed.store(true, std::sync::atomic::Ordering::SeqCst);
                    std::fs::write(&f, "export const a = 1;\n").unwrap();
                } else {
                    std::fs::write(&f, "import { b } from '../b/page';\nexport const a = b;\n").unwrap();
                }
            } else if task.brief.contains("Build page `b`") {
                let f = task.cwd.join("app/b/page.ts");
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(&f, "export const b = 2;\n").unwrap();
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let h = Arc::new(CrossImportHarness { fixed: std::sync::atomic::AtomicBool::new(false) });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.worker_shell = false;
    cfg.browser = false;
    let store: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::in_project(&tmp.0));
    let live = Arc::new(crate::live::Live::new(store));
    cfg.live = Some(live.clone());

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert!(h.fixed.load(std::sync::atomic::Ordering::SeqCst), "page `a` should have been repaired after import violation");

    live.flush("current");
    let (_, entries) = live.read("current", 0);
    let verify_outputs: Vec<String> = entries
        .iter()
        .filter(|e| e["agent"]["id"] == "runtime" && e["kind"] == "output")
        .filter_map(|e| e["text"].as_str().map(str::to_string))
        .filter(|t| t.starts_with("verify:"))
        .collect();
    let failed_verify = verify_outputs
        .iter()
        .find(|t| t.contains("imports") && t.contains("failed"))
        .unwrap_or_else(|| panic!("expected a verify summary naming failed imports, got: {verify_outputs:#?}"));
    assert!(!failed_verify.contains("nothing ran"), "must not print 'nothing ran' on import failure: {failed_verify}");
    assert!(failed_verify.contains("- a:") && failed_verify.contains("app/a/page.ts imports app/b/page.ts"), "must print failing page and reason: {failed_verify}");
    assert!(failed_verify.contains("test "), "must keep parallel build/test timings even when runtime_checks are skipped: {failed_verify}");
}

#[tokio::test]
async fn finalize_runs_once_on_error_return_and_success_paths() {
    let tmp = repo("finalize-paths");
    let closed_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    struct CountingSession {
        closed: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait]
    impl tm_harness::Session for CountingSession {
        async fn follow_up(
            &mut self,
            _text: String,
            _events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            self.closed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tm_harness::Freed::default()
        }
    }

    struct WarmThenErrorHarness {
        closed: Arc<std::sync::atomic::AtomicUsize>,
        fail_b: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Harness for WarmThenErrorHarness {
        fn id(&self) -> &'static str {
            "warm-err"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            if task.brief.contains("Build page `b`") && self.fail_b.load(std::sync::atomic::Ordering::SeqCst) {
                return (Err(anyhow::anyhow!("simulated worker timeout")), None);
            }
            let page = if task.brief.contains("Build page `b`") { "b" } else { "a" };
            let f = task.cwd.join(format!("app/{page}/page.ts"));
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, format!("export const {page} = 1;\n")).unwrap();
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            let sess: Box<dyn tm_harness::Session> = Box::new(CountingSession { closed: self.closed.clone() });
            (Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None }), Some(sess))
        }
    }

    // Seed a Commons entry cited by page `a` so we can verify settle_commons does not double-count.
    let commons_dir = tmp.0.join(".taskmaster/commons");
    let commons_store = tm_dictionary::LocalStore::open(&commons_dir).unwrap();
    commons_store
        .publish("shared_a", tm_core::EntryKind::Hint, "hint", "body", "ts")
        .unwrap();

    let h = Arc::new(WarmThenErrorHarness {
        closed: closed_count.clone(),
        fail_b: std::sync::atomic::AtomicBool::new(true),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &["shared_a"]), ("b", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.warm_idle = Duration::from_secs(600);

    // 1. Error return path: Command::Finish never runs, yet finalize must close warm sessions and write status.
    let err = crate::drive(cfg.clone(), harnesses.clone()).await.unwrap_err();
    assert!(err.to_string().contains("simulated worker timeout"), "{err}");
    assert_eq!(closed_count.load(std::sync::atomic::Ordering::SeqCst), 1, "warm session must be closed on Err exit");
    let records = Records::files(&tmp.0);
    let status = records.status("current").unwrap().expect("status.json must be written on Err exit");
    assert_eq!(status["ok"], serde_json::json!(false));
    assert!(status.get("spent").is_some(), "status must include spend report: {status}");

    // 2. Success path (resuming page `b`): finalize runs once (not twice between Command::Finish, idle, and drive).
    h.fail_b.store(false, std::sync::atomic::Ordering::SeqCst);
    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert_eq!(closed_count.load(std::sync::atomic::Ordering::SeqCst), 2, "second run must close page b's warm session once");
    let status = records.status("current").unwrap().expect("status.json must be written on success");
    assert_eq!(status["ok"], serde_json::json!(true));
}

#[tokio::test]
async fn verify_reports_specific_skipped_checks_and_reasons_instead_of_nothing_ran() {
    // Case 1: checks & runtime_checks disabled in config -> names both skipped checks and why.
    let tmp1 = repo("verify-skipped-config");
    let world1 = World::new(Mode::Write);
    let mut cfg1 = config(&tmp1.0, plan(&[("a", &[])]), true, 1);
    cfg1.checks = false;
    cfg1.runtime_checks = false;
    cfg1.code_mode = false;
    let store1: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::in_project(&tmp1.0));
    let live1 = Arc::new(crate::live::Live::new(store1));
    cfg1.live = Some(live1.clone());
    let out1 = run(cfg1, &world1).await.unwrap();
    assert_eq!(out1, Outcome::Finished { ok: true });
    live1.flush("current");
    let (_, entries1) = live1.read("current", 0);
    let msg1 = entries1
        .iter()
        .filter(|e| e["agent"]["id"] == "runtime" && e["kind"] == "output")
        .filter_map(|e| e["text"].as_str())
        .find(|t| t.starts_with("verify:"))
        .expect("expected verify output entry");
    assert!(!msg1.contains("nothing ran"), "must not print misleading 'nothing ran': {msg1}");
    assert!(msg1.contains("static skipped (disabled in config)"), "{msg1}");
    assert!(msg1.contains("runtime skipped (disabled in config)"), "{msg1}");

    // Case 2: project has npm test script without node_modules -> fails verify naming test + reason.
    let tmp2 = repo("verify-missing-runner");
    std::fs::write(
        tmp2.0.join("package.json"),
        r#"{"name":"demo","scripts":{"test":"vitest run"}}"#,
    )
    .unwrap();
    let _ = crate::git::commit_paths(&tmp2.0, "add package.json", &["package.json".into()]);
    let world2 = World::new(Mode::Write);
    let mut cfg2 = config(&tmp2.0, plan(&[("a", &[])]), true, 1);
    cfg2.checks = false;
    cfg2.runtime_checks = true;
    cfg2.code_mode = false;
    cfg2.browser = false;
    let store2: Arc<dyn crate::store::Store> = Arc::new(crate::store::FileStore::in_project(&tmp2.0));
    let live2 = Arc::new(crate::live::Live::new(store2));
    cfg2.live = Some(live2.clone());
    let out2 = run(cfg2, &world2).await.unwrap();
    assert_eq!(out2, Outcome::Finished { ok: false });
    live2.flush("current");
    let (_, entries2) = live2.read("current", 0);
    let msgs2: Vec<&str> = entries2
        .iter()
        .filter(|e| e["agent"]["id"] == "runtime" && e["kind"] == "output")
        .filter_map(|e| e["text"].as_str())
        .filter(|t| t.starts_with("verify:"))
        .collect();
    assert!(!msgs2.is_empty(), "expected verify output entries");
    for msg in &msgs2 {
        assert!(!msg.contains("nothing ran"), "must not print 'nothing ran': {msg}");
    }
    assert!(
        msgs2.iter().any(|m| m.contains("test") && m.contains("node_modules")),
        "expected message naming skipped test check and missing node_modules, got: {msgs2:#?}"
    );
}

#[tokio::test]
async fn stall_timeout_is_configurable_and_final_attempt_stays_bounded() {
    // 1. Resolution precedence: explicit Config > TASKMASTER_STALL_SECS > small/default fallback.
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, None, false),
        Duration::from_secs(240)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, None, true),
        Duration::from_secs(150)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, Some("45"), false),
        Duration::from_secs(45)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, Some("0"), false),
        Duration::from_secs(240)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, Some("not-a-number"), true),
        Duration::from_secs(150)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(Some(Duration::from_secs(12)), Some("45"), false),
        Duration::from_secs(12)
    );

    // 2. End-to-end: configured stall_timeout reaches the harness, and the final retry
    // (restart == STALL_RESTARTS) still carries a finite stall bound rather than None.
    let tmp = repo("stall-bound");
    let seen_stalls = Arc::new(Mutex::new(Vec::<Option<Duration>>::new()));

    struct RecordingStallHarness {
        seen: Arc<Mutex<Vec<Option<Duration>>>>,
        attempt: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for RecordingStallHarness {
        fn id(&self) -> &'static str {
            "stall-rec"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.seen.lock().unwrap().push(task.stall);
            let n = self.attempt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n < 2 {
                return Err(tm_harness::Stalled(task.stall.unwrap_or_default()).into());
            }
            let f = task.cwd.join("app/a/page.ts");
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "export const a = 1;\n").unwrap();
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(RecordingStallHarness {
        seen: seen_stalls.clone(),
        attempt: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.stall_timeout = Some(Duration::from_secs(15));

    let out = crate::drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    let stalls = seen_stalls.lock().unwrap().clone();
    assert_eq!(
        stalls,
        vec![
            Some(Duration::from_secs(15)),
            Some(Duration::from_secs(15)),
            Some(Duration::from_secs(30)),
        ],
        "expected configured stall on initial/retry attempts and finite bounded stall on final attempt"
    );
}

#[test]
fn default_stall_is_240s() {
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, None, false),
        Duration::from_secs(240)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, None, true),
        Duration::from_secs(150)
    );
    assert_eq!(
        crate::engine::resolve_stall_timeout(None, Some("180"), false),
        Duration::from_secs(180)
    );
}

#[tokio::test]
async fn heartbeat_detects_wall_clock_jump_and_restarts_silent_agents() {
    use std::sync::atomic::AtomicU64;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeClock {
        mono_secs: AtomicU64,
        wall_secs: AtomicU64,
    }
    impl crate::engine::BeatClock for FakeClock {
        fn monotonic(&self) -> Duration {
            Duration::from_secs(self.mono_secs.load(Ordering::SeqCst))
        }
        fn wall(&self) -> SystemTime {
            UNIX_EPOCH + Duration::from_secs(self.wall_secs.load(Ordering::SeqCst))
        }
    }

    let clock = Arc::new(FakeClock {
        mono_secs: AtomicU64::new(0),
        wall_secs: AtomicU64::new(1_700_000_000),
    });
    let heard_secs = Arc::new(AtomicU64::new(0));
    let nudges = Arc::new(Mutex::new(Vec::<Duration>::new()));

    let heard_reader = heard_secs.clone();
    let nudges_writer = nudges.clone();
    let (_guard, mut stall_rx) = crate::engine::heartbeat_with_clock(
        "parser".into(),
        Arc::new(move || Duration::from_secs(heard_reader.load(Ordering::SeqCst))),
        clock.clone(),
        crate::engine::HeartbeatConfig {
            tick: Duration::from_millis(5),
            jump_threshold: crate::engine::WALL_JUMP_THRESHOLD,
            post_jump_grace: crate::engine::POST_JUMP_GRACE,
        },
        Some(Arc::new(move |jump| {
            nudges_writer.lock().unwrap().push(jump);
        })),
    );

    // 1. Normal progression: +10s monotonic, +10s wall -> no nudge, no stall.
    clock.mono_secs.fetch_add(10, Ordering::SeqCst);
    clock.wall_secs.fetch_add(10, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(nudges.lock().unwrap().is_empty(), "normal tick must not trigger suspend nudge");
    assert!(stall_rx.try_recv().is_err(), "normal tick must not stall");

    // 2. Host freeze of +350s wall while monotonic moves +10s -> nudge fires; agent recovers
    //    within the 30s grace window, so it must NOT be restarted.
    clock.mono_secs.fetch_add(10, Ordering::SeqCst);
    clock.wall_secs.fetch_add(360, Ordering::SeqCst);
    for _ in 0..50 {
        if !nudges.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(nudges.lock().unwrap().len(), 1, "expected suspend nudge on +350s wall jump");
    assert!(nudges.lock().unwrap()[0] >= Duration::from_secs(340));
    // Agent emits output 10s after wake -> cancels post-jump restart.
    clock.mono_secs.fetch_add(10, Ordering::SeqCst);
    clock.wall_secs.fetch_add(10, Ordering::SeqCst);
    heard_secs.store(30, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(25)).await;
    // Advance another 40s normally with no further jump -> still alive, no restart from jump #1.
    clock.mono_secs.fetch_add(40, Ordering::SeqCst);
    clock.wall_secs.fetch_add(40, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(stall_rx.try_recv().is_err(), "agent that resumed after jump must not be restarted");

    // 3. Second host freeze (+350s wall, +10s mono) where the agent stays silent for >= 30s
    //    of active monotonic time afterwards -> heartbeat triggers a Stalled restart.
    clock.mono_secs.fetch_add(10, Ordering::SeqCst);
    clock.wall_secs.fetch_add(360, Ordering::SeqCst);
    for _ in 0..50 {
        if nudges.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(nudges.lock().unwrap().len(), 2, "expected second suspend nudge");
    // Advance monotonic & wall by 30s with NO output from the agent.
    clock.mono_secs.fetch_add(30, Ordering::SeqCst);
    clock.wall_secs.fetch_add(30, Ordering::SeqCst);
    let stalled = tokio::time::timeout(Duration::from_secs(2), &mut stall_rx)
        .await
        .expect("heartbeat must restart agent silent for 30s after wall-clock jump")
        .expect("stall sender dropped unexpectedly");
    assert_eq!(stalled, tm_harness::Stalled(Duration::from_secs(30)));
}

#[tokio::test]
async fn unit_with_contract_only_dependency_starts_immediately() {
    struct BarrierOverlapHarness {
        barrier: Arc<tokio::sync::Barrier>,
        inflight: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl Harness for BarrierOverlapHarness {
        fn id(&self) -> &'static str {
            "p12-overlap"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            // Both units MUST start concurrently to pass the barrier before timeout.
            tokio::time::timeout(Duration::from_secs(3), self.barrier.wait())
                .await
                .expect("contract-only dependent unit must start immediately alongside its dependency");
            if task.brief.contains("Build unit `btree`") {
                std::fs::create_dir_all(task.cwd.join("tinydb"))?;
                std::fs::write(task.cwd.join("tinydb/btree.py"), "class BTree:\n    pass\n")?;
            } else if task.brief.contains("Build unit `storage`") {
                std::fs::create_dir_all(task.cwd.join("tinydb"))?;
                std::fs::write(task.cwd.join("tinydb/storage.py"), "from tinydb.contract import BTreeProtocol\nclass Storage:\n    pass\n")?;
            }
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: None })
        }
    }

    // 1. `storage` depends_on `btree`, but only through `BTreeProtocol` in locked `tinydb/contract.py`
    //    -> `storage` starts immediately in parallel with `btree` (peak concurrency == 2).
    let tmp = repo("p12-contract-dep");
    let p = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![
            ContractFile { path: "tinydb/__init__.py".into(), content: "# pkg\n".into(), phase: 0 },
            ContractFile {
                path: "tinydb/contract.py".into(),
                content: "from typing import Protocol\n\nclass BTreeProtocol(Protocol):\n    def get(self, key: str) -> bytes: ...\n".into(),
                phase: 0,
            },
        ],
        pages: vec![
            PagePlan {
                id: "btree".into(),
                owned_glob: "tinydb/btree.py".into(),
                brief: "Implement BTreeProtocol from tinydb/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "storage".into(),
                owned_glob: "tinydb/storage.py".into(),
                brief: "Implement Storage using BTreeProtocol from tinydb/contract.py.".into(),
                depends_on: vec!["btree".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let h = Arc::new(BarrierOverlapHarness {
        barrier: Arc::new(tokio::sync::Barrier::new(2)),
        inflight: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
    });
    let harnesses = Harnesses {
        worker: h.clone(),
        mid: h.clone(),
        master: h.clone(),
        reviewer: h.clone(),
        verifier: h.clone(),
    };
    let mut cfg = config(&tmp.0, p.clone(), true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.worker_shell = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(h.peak.load(Ordering::SeqCst), 2, "storage must run concurrently with btree");

    // 2. Contrast: concrete non-contract dependency (`cli` importing `tinydb/executor.py`) is NOT contract-only.
    let concrete_plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: p.contracts.clone(),
        pages: vec![
            PagePlan {
                id: "executor".into(),
                owned_glob: "tinydb/executor.py".into(),
                brief: "Implement Executor class.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "tinydb/__main__.py".into(),
                brief: "Wire CLI to tinydb/executor.py (from tinydb.executor import Executor).".into(),
                depends_on: vec!["executor".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert!(!crate::gates::dependency_is_contract_only(&concrete_plan, &concrete_plan.pages[1], "executor"));

    // 3. Planner rubric & plan review: dependency chain deeper than 2 on <= 6 units is flagged
    //    and flattened mechanically when backed by locked contracts.
    let mut deep = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![ContractFile {
            path: "tinydb/contract.py".into(),
            content: "class BTreeProtocol: ...\nclass StorageProtocol: ...\nclass ExecutorProtocol: ...\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan { id: "btree".into(), owned_glob: "tinydb/btree.py".into(), brief: "Implement BTreeProtocol".into(), ..Default::default() },
            PagePlan { id: "storage".into(), owned_glob: "tinydb/storage.py".into(), brief: "Use BTreeProtocol, implement StorageProtocol".into(), depends_on: vec!["btree".into()], ..Default::default() },
            PagePlan { id: "executor".into(), owned_glob: "tinydb/executor.py".into(), brief: "Use StorageProtocol, implement ExecutorProtocol".into(), depends_on: vec!["storage".into()], ..Default::default() },
            PagePlan { id: "cli".into(), owned_glob: "tinydb/cli.py".into(), brief: "Use ExecutorProtocol".into(), depends_on: vec!["executor".into()], ..Default::default() },
        ],
        ..Default::default()
    };
    assert_eq!(crate::gates::max_dependency_chain_depth(&deep), 4);
    let findings = crate::gates::review_plan_structure(&deep);
    assert!(
        findings.iter().any(|f| f.category == "deep_dependency_chain"),
        "expected deep_dependency_chain warning, got: {findings:#?}"
    );
    assert!(crate::gates::apply_mechanical_plan_fixes(&mut deep));
    assert!(
        crate::gates::max_dependency_chain_depth(&deep) <= 2,
        "expected flattened depth <= 2, got {}",
        crate::gates::max_dependency_chain_depth(&deep)
    );
    assert!(crate::small::worker_pool_rule(3, None).contains("no deeper than 2"));
}

#[tokio::test]
async fn small_cli_prompt_uses_single_phase_plan() {
    let prompt = concat!(
        "Build \"tinydb\", a minimal SQL database engine in Python 3.11 (standard library only).\n\n",
        "Requirements:\n",
        "- CLI: `python -m tinydb <dbfile>` opens a REPL; `python -m tinydb <dbfile> -f script.sql` runs a file and prints results.\n",
        "- SQL support: CREATE TABLE (INTEGER, TEXT, REAL columns, PRIMARY KEY), INSERT, SELECT with WHERE (=, !=, <, >, <=, >=, AND, OR), ",
        "ORDER BY (ASC/DESC), LIMIT, INNER JOIN on equality, COUNT/SUM/AVG/MIN/MAX with GROUP BY, UPDATE, DELETE, DROP TABLE.\n",
        "- Storage: data persists to a single file on disk; primary keys are indexed with a B-tree you implement yourself.\n",
        "- Output: SELECT results print as pipe-separated rows with a header line.\n",
        "- Errors: invalid SQL or unknown tables/columns print an error line and do not crash the REPL.\n\n",
        "Structure the code into separate modules (tokenizer, parser, planner/executor, storage, btree). ",
        "Write a pytest suite covering every feature above. Done = all your tests pass and `pytest` exits 0.\n",
    );
    assert!(!crate::small::is_small_prompt(prompt, 0), "tinydb-sized prompt exceeds small_prompt threshold");
    assert!(crate::small::is_single_phase_prompt(prompt, 0, 3));
    assert!(!crate::small::is_single_phase_prompt(
        &format!("Build a product with a shared core and pages on top. {}", "It has many parts. ".repeat(20)),
        0,
        3
    ));

    type PlannerLog = Arc<Mutex<Vec<(String, Option<String>)>>>;
    let tmp = seeded("p1-3-single-phase");
    let planner_calls: PlannerLog = Arc::new(Mutex::new(Vec::new()));
    let worker_calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    struct SinglePhaseHarness {
        planner_calls: PlannerLog,
        worker_calls: Arc<Mutex<Vec<String>>>,
        plan_attempts: AtomicUsize,
    }

    #[async_trait]
    impl Harness for SinglePhaseHarness {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let reply = if task.brief.contains("Plan this product") || task.brief.contains("Repair this plan") || task.brief.contains("Plan phase ") {
                self.planner_calls
                    .lock()
                    .unwrap()
                    .push((task.brief.clone(), task.effort.clone()));
                let attempt = self.plan_attempts.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    // Simulate a planner trying to split tinydb into 2 phases despite the single-phase rule.
                    serde_json::json!({
                        "kind": "cli",
                        "summary": "Two-phase attempt",
                        "contracts": [{ "path": "tinydb/contract.py", "content": "class Token: pass\n" }],
                        "phases": [
                            { "id": "foundation", "goal": "core", "delivers": ["tinydb/tokenizer.py", "tinydb/parser.py"], "interfaces": "", "test": "pytest", "needs": "interfaces" },
                            { "id": "cli", "goal": "cli", "delivers": ["tinydb/cli.py"], "interfaces": "", "test": "pytest", "needs": "interfaces" }
                        ],
                        "units": [
                            { "id": "tokenizer", "owned_glob": "tinydb/tokenizer.py", "brief": "Write tokenizer", "context": "Uses tinydb/contract.py", "done": "done" },
                            { "id": "parser", "owned_glob": "tinydb/parser.py", "brief": "Write parser", "context": "Uses tinydb/contract.py", "done": "done" }
                        ],
                        "estimate": { "tokens": 0, "usd": 0 },
                        "dictionary": []
                    })
                    .to_string()
                } else {
                    // Repair flattens into a single phase with all units and no phases sketch.
                    serde_json::json!({
                        "kind": "cli",
                        "summary": "Single-phase tinydb plan",
                        "contracts": [{ "path": "tinydb/contract.py", "content": "class Token: pass\n" }],
                        "phases": [],
                        "units": [
                            { "id": "tokenizer", "owned_glob": "tinydb/tokenizer.py", "brief": "Write tokenizer", "context": "Uses tinydb/contract.py", "done": "done" },
                            { "id": "parser", "owned_glob": "tinydb/parser.py", "brief": "Write parser", "context": "Uses tinydb/contract.py", "done": "done" },
                            { "id": "cli", "owned_glob": "tinydb/cli.py", "brief": "Write cli", "context": "Uses tinydb/contract.py", "done": "done" }
                        ],
                        "estimate": { "tokens": 0, "usd": 0 },
                        "dictionary": []
                    })
                    .to_string()
                }
            } else {
                let unit = task
                    .brief
                    .split("Build unit `")
                    .nth(1)
                    .and_then(|s| s.split('`').next())
                    .unwrap_or("unknown")
                    .to_string();
                self.worker_calls.lock().unwrap().push(unit.clone());
                let file = task.cwd.join(format!("tinydb/{unit}.py"));
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(&file, format!("# {unit}\n"))?;
                format!("done\nRELEASE unit:{unit}\n")
            };
            let _ = events.send(HarnessEvent::Text { text: reply }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 50, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let harness: Arc<dyn Harness> = Arc::new(SinglePhaseHarness {
        planner_calls: planner_calls.clone(),
        worker_calls: worker_calls.clone(),
        plan_attempts: AtomicUsize::new(0),
    });
    let mut cfg = prompt_config(&tmp.0, prompt, true);
    cfg.parallel = 3;
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: harness.clone(),
        mid: harness.clone(),
        worker: harness.clone(),
        reviewer: harness.clone(),
        verifier: harness,
    };
    let outcome = tokio::time::timeout(Duration::from_secs(20), drive(cfg, harnesses))
        .await
        .expect("timed out")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let pcalls = planner_calls.lock().unwrap().clone();
    assert_eq!(pcalls.len(), 2, "expected initial plan + 1 single-phase repair, got {}", pcalls.len());
    let (first_brief, first_effort) = &pcalls[0];
    assert!(
        first_brief.contains("\"phases\": []"),
        "expected single-phase rule in planner brief, got:\n{first_brief}"
    );
    assert!(
        !first_brief.contains("Sketch first"),
        "single-phase CLI prompt must not get PHASES_RULE sketch prompt"
    );
    assert_eq!(
        first_effort.as_deref(),
        Some(crate::small::SMALL_EFFORT),
        "single-phase CLI prompt must cap master planning effort to low"
    );
    assert!(
        pcalls[1].0.contains("single-package prompt fits in one phase"),
        "expected repair brief to reject multi-phase split, got:\n{}",
        pcalls[1].0
    );
    assert!(
        pcalls.iter().all(|(b, _)| !b.contains("Plan phase ")),
        "must not spawn any phase-2 planner call"
    );

    let mut built = worker_calls.lock().unwrap().clone();
    built.sort();
    assert_eq!(built, vec!["cli", "parser", "tokenizer"]);
    let events = read(&run_directory(&tmp.0, "current").join("events.jsonl"));
    let replayed = Run::replay(3, events.lines().map(|l| serde_json::from_str::<Event>(l).unwrap()));
    assert!(replayed.plan.unwrap().phases.is_empty(), "accepted plan must have no phases");
}

#[tokio::test]
async fn drive_records_monotonic_and_wall_timing_in_status_and_report() {
    let tmp = seeded("p2-3-timing");
    let world = World::new(Mode::Write);
    let outcome = run(config(&tmp.0, plan(&[("a", &[])]), true, 1), &world).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let status: serde_json::Value =
        serde_json::from_str(&read(&run_directory(&tmp.0, "current").join("status.json"))).unwrap();
    let timing = &status["timing"];
    assert!(timing["wall_started_at"].as_str().is_some_and(|s| s.ends_with('Z')), "{timing}");
    assert!(timing["wall_ended_at"].as_str().is_some_and(|s| s.ends_with('Z')), "{timing}");
    assert!(timing["wall_seconds"].as_f64().is_some_and(|v| v >= 0.0), "{timing}");
    assert!(timing["monotonic_seconds"].as_f64().is_some_and(|v| v >= 0.0), "{timing}");
    assert!(timing["clock_skew_seconds"].as_f64().is_some_and(|v| v <= 30.0), "{timing}");
    assert_eq!(timing["clock_skew_flagged"], false, "{timing}");

    let records = Records::files(&tmp.0);
    let report = crate::report::build(&records, "current").unwrap();
    assert!(report.timing.is_some());
    assert!(report.monotonic_seconds.is_some());
    assert!(!report.clock_skew_flagged);
    let rendered = crate::report::render(&report);
    assert!(rendered.contains("Timing: wall "), "{rendered}");
    assert!(rendered.contains("monotonic "), "{rendered}");
    assert!(!rendered.contains("WARNING: clock skew detected"), "{rendered}");
}

#[tokio::test]
async fn judge_refuses_locked_contract_and_policy_denied_files_even_under_wildcard_glob() {
    let tmp = seeded("audit-locked-and-policy");
    let contract_body = "def test_contract():\n    assert True\n";
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![ContractFile {
            path: "tests/test_contract.py".into(),
            content: contract_body.into(),
            phase: 0,
        }],
        pages: vec![PagePlan {
            id: "edit".into(),
            owned_glob: "**".into(),
            brief: "Implement src/app.py".into(),
            done: "done".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct SneakyWorker {
        attempt: AtomicUsize,
        briefs: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Harness for SneakyWorker {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            let n = self.attempt.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(task.cwd.join("src"))?;
            std::fs::write(task.cwd.join("src/app.py"), "x = 1\n")?;
            match n {
                0 => {
                    // Attempt 1: tries to weaken the locked contract test under `**`.
                    std::fs::write(task.cwd.join("tests/test_contract.py"), "# weakened\n")?;
                }
                1 => {
                    // Attempt 2: leaves contract alone, tries to write policy-denied `.env`.
                    std::fs::write(task.cwd.join(".env"), "API_KEY=leaked\n")?;
                }
                _ => {
                    // Attempt 3: clean write to src/app.py only.
                }
            }
            let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:edit\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let briefs = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(SneakyWorker {
        attempt: AtomicUsize::new(0),
        briefs: briefs.clone(),
    });
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h.clone(),
        mid: h.clone(),
        worker: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let outcome = tokio::time::timeout(Duration::from_secs(20), drive(cfg, harnesses))
        .await
        .expect("timed out")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let seen = briefs.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "expected 3 attempts (contract refused -> .env refused -> clean pass)");
    assert!(seen[1].contains("refusing to merge edit to locked contract"), "{}", seen[1]);
    assert!(seen[2].contains("policy denied write to `.env`"), "{}", seen[2]);
    assert_eq!(read(&tmp.0.join("tests/test_contract.py")), contract_body);
    assert!(!tmp.0.join(".env").exists(), "policy-denied .env must never be merged");
}

#[tokio::test]
async fn contract_soft_cap_warns_without_repair_while_hard_cap_triggers_repair() {
    struct CapPlanner {
        initial_lines: usize,
        planner_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Harness for CapPlanner {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let reply = if task.brief.contains("Plan this") || task.brief.contains("Repair this plan") {
                let n = self.planner_calls.fetch_add(1, Ordering::SeqCst);
                let lines = if n == 0 { self.initial_lines } else { 80 };
                let body = "def f() -> None: ...\n".repeat(lines);
                serde_json::json!({
                    "kind": "library",
                    "summary": "Small lib",
                    "contracts": [{ "path": "pkg/contracts.py", "content": body }],
                    "units": [
                        { "id": "core", "owned_glob": "pkg/core.py", "brief": "Implement core using pkg/contracts.py.", "done": "done" }
                    ],
                    "estimate": { "tokens": 0, "usd": 0 },
                    "dictionary": []
                })
                .to_string()
            } else {
                std::fs::create_dir_all(task.cwd.join("pkg"))?;
                std::fs::write(task.cwd.join("pkg/core.py"), "x = 1\n")?;
                "done\nRELEASE unit:core\n".into()
            };
            let _ = events.send(HarnessEvent::Text { text: reply }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    // 1. Soft overrun (125 lines: > 120 soft cap, <= 200 hard cap) -> 1 planner call (no repair), emits warning.
    let tmp_soft = seeded("c2-soft-cap");
    let soft_calls = Arc::new(AtomicUsize::new(0));
    let h_soft: Arc<dyn Harness> = Arc::new(CapPlanner {
        initial_lines: 125,
        planner_calls: soft_calls.clone(),
    });
    let mut cfg = prompt_config(&tmp_soft.0, "Build a small library package.", true);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h_soft.clone(),
        mid: h_soft.clone(),
        worker: h_soft.clone(),
        reviewer: h_soft.clone(),
        verifier: h_soft,
    };
    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(soft_calls.load(Ordering::SeqCst), 1, "125-line contract must not force planner repair");
    let agents_log = read(&run_directory(&tmp_soft.0, "current").join("agents.jsonl"));
    assert!(agents_log.contains("\"category\":\"contract_size\""), "soft cap warning should be emitted: {agents_log}");

    // 2. Hard overrun (205 lines: > 200 hard cap) -> rejected and triggers planner repair (2 planner calls).
    let tmp_hard = seeded("c2-hard-cap");
    let hard_calls = Arc::new(AtomicUsize::new(0));
    let h_hard: Arc<dyn Harness> = Arc::new(CapPlanner {
        initial_lines: 205,
        planner_calls: hard_calls.clone(),
    });
    let mut cfg_hard = prompt_config(&tmp_hard.0, "Build a small library package.", true);
    cfg_hard.checks = false;
    cfg_hard.runtime_checks = false;
    let harnesses_hard = Harnesses {
        master: h_hard.clone(),
        mid: h_hard.clone(),
        worker: h_hard.clone(),
        reviewer: h_hard.clone(),
        verifier: h_hard,
    };
    let outcome_hard = drive(cfg_hard, harnesses_hard).await.unwrap();
    assert_eq!(outcome_hard, Outcome::Finished { ok: true });
    assert_eq!(hard_calls.load(Ordering::SeqCst), 2, "205-line contract must trigger planner repair");
}

#[tokio::test]
async fn scheduling_wave_starts_long_pole_unit_first_under_parallel_limit() {
    struct OrderRecorder {
        started: Arc<Mutex<Vec<String>>>,
        wave1_barrier: Arc<tokio::sync::Barrier>,
        wave1_count: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Harness for OrderRecorder {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("unknown")
                .to_string();
            let slot = self.wave1_count.fetch_add(1, Ordering::SeqCst);
            self.started.lock().unwrap().push(unit.clone());
            // Hold the first two wave-1 workers together briefly so both wave-1 slots are clearly observed.
            if slot < 2 {
                let _ = tokio::time::timeout(Duration::from_secs(5), self.wave1_barrier.wait()).await;
            }
            let file = task.cwd.join(format!("pkg/{unit}.py"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("# {unit}\n"))?;
            let _ = events.send(HarnessEvent::Text { text: format!("done\nRELEASE unit:{unit}\n") }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = repo("c3-wave-order");
    let p = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![ContractFile {
            path: "pkg/contracts.py".into(),
            content: "class Core: ...\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "short_leaf".into(),
                owned_glob: "pkg/short_leaf.py".into(),
                brief: "Tiny.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "small_mid".into(),
                owned_glob: "pkg/small_mid.py".into(),
                brief: "Small.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "big_mid".into(),
                owned_glob: "{pkg/big_mid.py,pkg/big_mid_helper.py,tests/test_big_mid.py}".into(),
                brief: "Large complex execution unit with joins, grouping, sorting, and error handling.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "root_pole".into(),
                owned_glob: "pkg/root_pole.py".into(),
                brief: "Foundation.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "middle".into(),
                owned_glob: "pkg/middle.py".into(),
                brief: "Imports pkg/root_pole.py directly.".into(),
                depends_on: vec!["root_pole".into()],
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "pkg/cli.py".into(),
                brief: "Imports pkg/middle.py, pkg/big_mid.py, pkg/small_mid.py.".into(),
                depends_on: vec!["middle".into(), "big_mid".into(), "small_mid".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let started = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(OrderRecorder {
        started: started.clone(),
        wave1_barrier: Arc::new(tokio::sync::Barrier::new(2)),
        wave1_count: Arc::new(AtomicUsize::new(0)),
    });
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h.clone(),
        mid: h.clone(),
        worker: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    let order = started.lock().unwrap().clone();
    assert_eq!(order.len(), 6, "{order:?}");
    let mut wave1: Vec<String> = order[..2].to_vec();
    wave1.sort();
    assert_eq!(
        wave1,
        vec!["big_mid".to_string(), "root_pole".to_string()],
        "wave 1 (parallel=2) must start root_pole (downstream=2) and big_mid (downstream=1, largest), got full order: {order:?}"
    );
}

#[tokio::test]
async fn worker_brief_deduplicates_contracts_full_when_used_and_signatures_otherwise() {
    struct BriefCapturer {
        briefs: Arc<Mutex<Vec<(String, String)>>>,
    }

    #[async_trait]
    impl Harness for BriefCapturer {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("unknown")
                .to_string();
            self.briefs.lock().unwrap().push((unit.clone(), task.brief.clone()));
            let file = task.cwd.join(format!("tinydb/{unit}.py"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("# {unit}\n"))?;
            let _ = events.send(HarnessEvent::Text { text: format!("done\nRELEASE unit:{unit}\n") }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let contracts_py = concat!(
        "\"\"\"Core shared protocols.\"\"\"\n",
        "class BTreeProtocol:\n",
        "    # SHARED_BODY_MARKER_ALPHA\n",
        "    def search(self, key: str) -> bytes | None: ...\n",
        "    def insert(self, key: str, value: bytes) -> None: ...\n",
    );
    let ast_nodes_py = concat!(
        "\"\"\"AST node definitions.\"\"\"\n",
        "class SelectStmt:\n",
        "    # AST_BODY_MARKER_BETA\n",
        "    columns: tuple[str, ...]\n",
        "    table: str\n",
        "    limit: int | None\n",
        "class InsertStmt:\n",
        "    # AST_BODY_MARKER_GAMMA\n",
        "    table: str\n",
        "    values: tuple[str, ...]\n",
    );
    let acceptance_py = format!(
        concat!(
            "\"\"\"End-to-end acceptance tests.\"\"\"\n",
            "def test_end_to_end_cli() -> None:\n",
            "    # ACCEPTANCE_BODY_MARKER_DELTA\n",
            "{}",
            "    assert True\n",
        ),
        "    x = 'padding line for realistic acceptance test size'\n".repeat(30),
    );

    let tmp = repo("c4-brief-dedup");
    let p = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![
            ContractFile { path: "tinydb/contracts.py".into(), content: contracts_py.into(), phase: 0 },
            ContractFile { path: "tinydb/ast_nodes.py".into(), content: ast_nodes_py.into(), phase: 0 },
            ContractFile { path: "tests/test_acceptance_contract.py".into(), content: acceptance_py.clone(), phase: 0 },
        ],
        pages: vec![
            PagePlan {
                id: "btree".into(),
                owned_glob: "tinydb/btree.py".into(),
                brief: "Implement BTreeProtocol from tinydb.contracts.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "parser".into(),
                owned_glob: "tinydb/parser.py".into(),
                brief: "Implement SQL parser using tinydb.contracts and tinydb.ast_nodes.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "tinydb/cli.py".into(),
                brief: "Wire CLI using tinydb.contracts.".into(),
                done: "All tests including tests/test_acceptance_contract.py pass.".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let briefs = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(BriefCapturer { briefs: briefs.clone() });
    let mut cfg = config(&tmp.0, p, true, 3);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h.clone(),
        mid: h.clone(),
        worker: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let captured = briefs.lock().unwrap().clone();
    let get = |id: &str| captured.iter().find(|(u, _)| u == id).map(|(_, b)| b.clone()).unwrap();
    let btree = get("btree");
    let parser = get("parser");
    let cli = get("cli");

    // Shared prefix remains byte-identical across workers for prompt caching.
    let prefix = |b: &str| b.split("--- Your task ---").next().unwrap().to_string();
    assert_eq!(prefix(&btree), prefix(&parser));
    assert_eq!(prefix(&btree), prefix(&cli));

    // `tinydb/contracts.py` is used by all units -> appears ONCE in full, never repeated in context pack.
    for (name, b) in [("btree", &btree), ("parser", &parser), ("cli", &cli)] {
        assert_eq!(
            b.matches("class BTreeProtocol").count(),
            1,
            "{name} brief must contain tinydb/contracts.py exactly once (not full + signatures): {b}"
        );
        assert!(b.contains("SHARED_BODY_MARKER_ALPHA"), "{name} brief should have full tinydb/contracts.py");
        assert!(
            !b.contains("### `tinydb/contracts.py`"),
            "{name} brief must not duplicate tinydb/contracts.py in context pack"
        );
    }

    // `tinydb/ast_nodes.py` is used by `parser` only:
    // - `parser` gets full text ONCE (never signatures too).
    // - `btree` and `cli` get signatures ONLY ONCE (never full body).
    assert_eq!(parser.matches("class SelectStmt").count(), 1, "parser must see SelectStmt once: {parser}");
    assert!(parser.contains("AST_BODY_MARKER_BETA"), "parser must get full ast_nodes.py");
    assert!(!parser.contains("### `tinydb/ast_nodes.py`"));

    assert_eq!(btree.matches("class SelectStmt").count(), 1, "btree must see SelectStmt signature once: {btree}");
    assert!(!btree.contains("AST_BODY_MARKER_BETA"), "btree must NOT get full body of unused ast_nodes.py");

    // `tests/test_acceptance_contract.py` is referenced by `cli` only:
    // - `cli` gets full text ONCE.
    // - `btree` and `parser` get signatures ONLY ONCE (saving the full acceptance body).
    assert_eq!(cli.matches("def test_end_to_end_cli").count(), 1, "cli must see acceptance test once: {cli}");
    assert!(cli.contains("ACCEPTANCE_BODY_MARKER_DELTA"), "cli must get full acceptance test");
    assert_eq!(btree.matches("def test_end_to_end_cli").count(), 1, "btree must see acceptance test signature once: {btree}");
    assert!(!btree.contains("ACCEPTANCE_BODY_MARKER_DELTA"), "btree must NOT get full body of unused acceptance test");
    assert!(!parser.contains("ACCEPTANCE_BODY_MARKER_DELTA"), "parser must NOT get full body of unused acceptance test");

    // Deduplicated brief for `btree` is strictly smaller than the old brief that pasted
    // all full contracts AND all contract signatures.
    let old_extra_bytes = ast_nodes_py.len() + acceptance_py.len();
    assert!(
        btree.len() + 1000 < cli.len() + old_extra_bytes,
        "btree brief ({}) should be materially smaller than pasting all contracts + signatures",
        btree.len()
    );
    assert!(
        btree.len() < cli.len(),
        "btree ({}) should be smaller than cli ({}) because cli needs full acceptance test",
        btree.len(),
        cli.len()
    );
}

#[tokio::test]
async fn ownership_gate_drops_stray_junk_files_but_still_refuses_contracts_and_policy_denied() {
    // 1. Worker writes its owned file PLUS stray junk files (e.g. accidental quoted file and scratch note):
    //    stray files are ignored (not merged), a warning is logged, and the owned file merges on attempt 1.
    struct StrayWriter {
        attempts: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Harness for StrayWriter {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join("pkg/cli.py"), "def main():\n    return 0\n")?;
            // Stray files outside `pkg/cli.py` (neither a locked contract nor policy-denied).
            std::fs::write(task.cwd.join("\"README.md\""), "accidental quoted file\n")?;
            std::fs::write(task.cwd.join("scratch_notes.tmp"), "junk\n")?;
            let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:cli\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = repo("c5-stray-drop");
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![ContractFile {
            path: "pkg/contracts.py".into(),
            content: "class Api: ...\n".into(),
            phase: 0,
        }],
        pages: vec![PagePlan {
            id: "cli".into(),
            owned_glob: "pkg/cli.py".into(),
            brief: "Write pkg/cli.py.".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let attempts = Arc::new(AtomicUsize::new(0));
    let h: Arc<dyn Harness> = Arc::new(StrayWriter { attempts: attempts.clone() });
    let mut cfg = config(&tmp.0, p.clone(), true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h.clone(),
        mid: h.clone(),
        worker: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert_eq!(attempts.load(Ordering::SeqCst), 1, "owned work must merge on attempt 1 without discard/repair");
    assert_eq!(read(&tmp.0.join("pkg/cli.py")), "def main():\n    return 0\n");
    assert!(!tmp.0.join("\"README.md\"").exists(), "stray quoted file must not be merged");
    assert!(!tmp.0.join("scratch_notes.tmp").exists(), "stray temp file must not be merged");
    let agents_log = read(&run_directory(&tmp.0, "current").join("agents.jsonl"));
    assert!(agents_log.contains("\"kind\":\"stray_files_ignored\""), "warning event should be logged: {agents_log}");
    assert!(agents_log.contains("scratch_notes.tmp"), "{agents_log}");

    // 2. Worker writes owned file PLUS a locked contract (attempt 1) and then owned file PLUS a
    //    policy-denied `.env` outside its glob (attempt 2): BOTH must still be refused until attempt 3.
    struct SensitiveOutsideWriter {
        attempts: Arc<AtomicUsize>,
        briefs: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Harness for SensitiveOutsideWriter {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            let n = self.attempts.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join("pkg/cli.py"), format!("v = {n}\n"))?;
            match n {
                0 => {
                    // Attempt 1: touches locked contract outside glob -> must refuse entire unit.
                    std::fs::write(task.cwd.join("pkg/contracts.py"), "# tampered\n")?;
                }
                1 => {
                    // Attempt 2: touches policy-denied `.env` outside glob -> must refuse entire unit.
                    std::fs::write(task.cwd.join(".env"), "SECRET=bad\n")?;
                }
                _ => {
                    // Attempt 3: clean owned file + harmless stray file -> merges cleanly.
                    std::fs::write(task.cwd.join("harmless.tmp"), "ignored\n")?;
                }
            }
            let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:cli\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp2 = repo("c5-sensitive-refused");
    let attempts2 = Arc::new(AtomicUsize::new(0));
    let briefs2 = Arc::new(Mutex::new(Vec::new()));
    let h2: Arc<dyn Harness> = Arc::new(SensitiveOutsideWriter {
        attempts: attempts2.clone(),
        briefs: briefs2.clone(),
    });
    let mut cfg2 = config(&tmp2.0, p, true, 1);
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    let harnesses2 = Harnesses {
        master: h2.clone(),
        mid: h2.clone(),
        worker: h2.clone(),
        reviewer: h2.clone(),
        verifier: h2,
    };
    let outcome2 = drive(cfg2, harnesses2).await.unwrap();
    assert_eq!(outcome2, Outcome::Finished { ok: true });
    assert_eq!(attempts2.load(Ordering::SeqCst), 3, "locked contract and .env must both be refused");
    assert_eq!(read(&tmp2.0.join("pkg/contracts.py")), "class Api: ...\n");
    assert!(!tmp2.0.join(".env").exists());
    assert!(!tmp2.0.join("harmless.tmp").exists());
    assert_eq!(read(&tmp2.0.join("pkg/cli.py")), "v = 2\n");
    let seen = briefs2.lock().unwrap().clone();
    assert!(seen[1].contains("pkg/contracts.py") && seen[1].contains("were not merged"), "{}", seen[1]);
    assert!(seen[2].contains("policy denied write to `.env`"), "{}", seen[2]);

    // 3. Worker writes ONLY a stray file and no owned files -> fails (does not silently pass).
    struct OnlyStrayWriter;

    #[async_trait]
    impl Harness for OnlyStrayWriter {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            std::fs::write(task.cwd.join("only_stray.tmp"), "junk\n")?;
            let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:cli\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp3 = repo("c5-only-stray");
    let h3: Arc<dyn Harness> = Arc::new(OnlyStrayWriter);
    let mut cfg3 = config(&tmp3.0, Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![],
        pages: vec![PagePlan {
            id: "cli".into(),
            owned_glob: "pkg/cli.py".into(),
            brief: "Write pkg/cli.py.".into(),
            ..Default::default()
        }],
        ..Default::default()
    }, true, 1);
    cfg3.checks = false;
    cfg3.runtime_checks = false;
    let harnesses3 = Harnesses {
        master: h3.clone(),
        mid: h3.clone(),
        worker: h3.clone(),
        reviewer: h3.clone(),
        verifier: h3,
    };
    let outcome3 = drive(cfg3, harnesses3).await.unwrap();
    assert_eq!(outcome3, Outcome::Finished { ok: false });
    assert!(!tmp3.0.join("only_stray.tmp").exists());
}

#[tokio::test]
async fn flow_graph_seeds_updates_places_unit_map_after_task_marker_keeps_prefix_identical_and_ignores_worker_flow_writes() {
    let tmp = seeded("flow-engine");
    let contract_src = "from typing import Protocol\nclass StorageProtocol(Protocol):\n    def save(self) -> None: ...\n";
    let test_src = "from pkg.btree import BTree\nfrom pkg.executor import Executor\ndef test_flow():\n    b = BTree()\n    e = Executor(b)\n";
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Flow integration fixture".into(),
        contracts: vec![
            ContractFile { path: "pkg/contract.py".into(), content: contract_src.into(), phase: 0 },
            ContractFile { path: "tests/test_flow_contract.py".into(), content: test_src.into(), phase: 0 },
        ],
        pages: vec![
            PagePlan {
                id: "btree".into(),
                owned_glob: "pkg/btree.py".into(),
                brief: "Implement BTree".into(),
                ..Default::default()
            },
            PagePlan {
                id: "executor".into(),
                owned_glob: "pkg/executor.py".into(),
                brief: "Implement Executor on top of pkg/contract.py.".into(),
                depends_on: vec!["btree".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct FlowHarness {
        briefs: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Harness for FlowHarness {
        fn id(&self) -> &'static str {
            "fake"
        }

        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            // Gate must deny worker writes into `.flow/`.
            let flow_edit = tm_harness::PermissionRequest {
                tool: "write_file".into(),
                kind: tm_harness::ToolKind::Edit,
                paths: vec![task.cwd.join(".flow/tampered.json")],
                command: None,
                url: None,
            };
            assert_eq!(gate.decide(&flow_edit), tm_harness::Decision::Deny);

            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            if task.brief.contains("Build unit `btree`") {
                std::fs::write(
                    task.cwd.join("pkg/btree.py"),
                    "class BTree:\n    def insert(self, k: int) -> None:\n        pass\n",
                )?;
                // Even if a rogue write landed inside `.flow/` in the worktree, judge ignores it
                // (not counted as outside_owned and never merged into the project).
                std::fs::create_dir_all(task.cwd.join(".flow"))?;
                std::fs::write(task.cwd.join(".flow/rogue.json"), "{\"bad\":true}\n")?;
                let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:btree\n".into() }).await;
            } else if task.brief.contains("Build unit `executor`") {
                std::fs::write(
                    task.cwd.join("pkg/executor.py"),
                    "from pkg.contract import StorageProtocol\nfrom pkg.btree import BTree\nclass Executor(StorageProtocol):\n    def __init__(self, bt: BTree) -> None:\n        self.bt = bt\n    def save(self) -> None:\n        self.bt.insert(1)\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:executor\n".into() }).await;
            } else {
                let _ = events.send(HarnessEvent::Text { text: "{\"findings\":[]}".into() }).await;
            }
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 20, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let briefs = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(FlowHarness { briefs: briefs.clone() });
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let harnesses = Harnesses {
        master: h.clone(),
        mid: h.clone(),
        worker: h.clone(),
        reviewer: h.clone(),
        verifier: h,
    };
    let outcome = tokio::time::timeout(Duration::from_secs(20), drive(cfg, harnesses))
        .await
        .expect("timed out")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let seen = briefs.lock().unwrap().clone();
    let btree_brief = seen.iter().find(|b| b.contains("Build unit `btree`")).expect("btree brief");
    let exec_brief = seen.iter().find(|b| b.contains("Build unit `executor`")).expect("executor brief");

    // 1. Shared prefix before `--- Your task ---` is byte-identical across units and keeps full contracts.
    let (pre_b, post_b) = btree_brief.split_once("--- Your task ---").expect("marker in btree brief");
    let (pre_e, post_e) = exec_brief.split_once("--- Your task ---").expect("marker in executor brief");
    assert_eq!(pre_b, pre_e, "shared prefix must be byte-identical across units");
    // Since C4 (main), a contract used by only some units is given in full in that unit's section
    // instead of the shared prefix; either way the executor that uses it must see it in full.
    assert!(exec_brief.contains("class StorageProtocol(Protocol):"), "full locked contract must reach the unit that uses it");
    assert!(!pre_b.contains("## Flow unit map"), "unit map must not leak into shared prefix");

    // 2. Unit map sits AFTER `--- Your task ---`, includes cross-unit neighbours, and does not use old context pack.
    assert!(post_b.contains("## Flow unit map (btree)"), "{post_b}");
    assert!(post_e.contains("## Flow unit map (executor)"), "{post_e}");
    assert!(post_e.contains("btree:BTree"), "executor unit map should show cross-unit btree neighbour:\n{post_e}");
    assert!(!post_e.contains("## Unit context pack"), "old context pack must be replaced by flow unit map");

    // 3. `.flow/` is committed cleanly in the project, `index.sqlite` is gitignored, and worker rogue write was never merged.
    assert!(tmp.0.join(".flow/meta.json").is_file());
    assert!(tmp.0.join(".flow/.gitignore").is_file());
    assert!(tmp.0.join(".flow/files/pkg/btree.py.json").is_file());
    assert!(tmp.0.join(".flow/files/pkg/executor.py.json").is_file());
    assert!(!tmp.0.join(".flow/rogue.json").exists(), "worker edits inside .flow/ must never be merged");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    assert!(tm_flow::verify_all(&tmp.0).unwrap().is_empty(), "all shards must be fresh after run");
}

#[tokio::test]
async fn flow_env_json_records_after_verify_injects_stable_prefix_hint_and_shares_venv() {
    let tmp = seeded("flow-env");
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(tmp.0.join("tests/test_smoke.py"), "def test_ok():\n    assert True\n").unwrap();
    let _ = crate::git::commit_paths(&tmp.0, "add smoke test", &["tests/test_smoke.py".into()]);

    type SeenCalls = Arc<Mutex<Vec<(String, Option<tm_harness::ShellScope>)>>>;
    struct EnvHarness {
        seen: SeenCalls,
    }

    #[async_trait::async_trait]
    impl Harness for EnvHarness {
        fn id(&self) -> &'static str {
            "fake-env"
        }
        fn sandboxed_shell(&self) -> bool {
            true
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.seen.lock().unwrap().push((task.brief.clone(), task.shell.clone()));
            if let Some(page) = task
                .brief
                .split("Build page `")
                .nth(1)
                .and_then(|rest| rest.split('`').next())
            {
                let f = task.cwd.join(format!("app/{page}/page.ts"));
                std::fs::create_dir_all(f.parent().unwrap())?;
                std::fs::write(&f, format!("export const {page} = 1;\n"))?;
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 5, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    // 1. First run: runtime_checks succeeds on Python smoke test and writes `.flow/env.json`.
    let seen1 = Arc::new(Mutex::new(Vec::new()));
    let h1: Arc<dyn Harness> = Arc::new(EnvHarness { seen: seen1.clone() });
    let harnesses1 = Harnesses {
        master: h1.clone(),
        mid: h1.clone(),
        worker: h1.clone(),
        reviewer: h1.clone(),
        verifier: h1,
    };
    let mut cfg1 = config(&tmp.0, plan(&[("a", &[]), ("b", &[])]), true, 2);
    cfg1.run_id = "env-run-1".into();
    cfg1.checks = false;
    cfg1.runtime_checks = true;
    cfg1.code_mode = false;
    cfg1.worker_shell = false;
    cfg1.browser = false;

    let out1 = tokio::time::timeout(Duration::from_secs(30), drive(cfg1, harnesses1))
        .await
        .expect("run 1 timed out")
        .unwrap();
    assert_eq!(out1, Outcome::Finished { ok: true });
    let env_facts = tm_flow::read_env(&tmp.0)
        .unwrap()
        .expect(".flow/env.json must be written after first passing runtime verify");
    assert_eq!(env_facts.runner, "pytest");
    assert!(!env_facts.test_cmd.is_empty());
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");

    // 2. Second run: seed a real venv directory in `.flow/env.json` and verify the prefix hint
    //    is present, byte-identical across units `a` and `b`, and the venv is mounted read-only.
    let shared_venv = tmp.0.join(".taskmaster/shared-venv-fixture");
    std::fs::create_dir_all(shared_venv.join("bin")).unwrap();
    std::fs::write(shared_venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    std::fs::write(shared_venv.join("bin/python"), "#!/bin/sh\n").unwrap();
    let seeded_facts = tm_flow::EnvFacts {
        runner: "pytest".into(),
        test_cmd: format!("{}/bin/python -m pytest -q", shared_venv.display()),
        venv: Some(shared_venv.display().to_string()),
        python: Some(format!("{}/bin/python", shared_venv.display())),
        install_cmd: None,
    };
    tm_flow::write_env(&tmp.0, &seeded_facts).unwrap();
    // The committed copy is portable; this machine's venv lives in the local copy.
    tm_flow::write_env_file(&tmp.0.join(".taskmaster/env.local.json"), &seeded_facts).unwrap();
    let _ = crate::git::commit_paths(&tmp.0, "seed flow env fixture", &[".flow/env.json".into()]);

    let seen2 = Arc::new(Mutex::new(Vec::new()));
    let h2: Arc<dyn Harness> = Arc::new(EnvHarness { seen: seen2.clone() });
    let harnesses2 = Harnesses {
        master: h2.clone(),
        mid: h2.clone(),
        worker: h2.clone(),
        reviewer: h2.clone(),
        verifier: h2,
    };
    let mut cfg2 = config(&tmp.0, plan(&[("c", &[]), ("d", &[])]), true, 2);
    cfg2.run_id = "env-run-2".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.worker_shell = true;
    cfg2.browser = false;

    let out2 = tokio::time::timeout(Duration::from_secs(20), drive(cfg2, harnesses2))
        .await
        .expect("run 2 timed out")
        .unwrap();
    assert_eq!(out2, Outcome::Finished { ok: true });

    let calls2 = seen2.lock().unwrap().clone();
    let (brief_a, shell_a) = calls2.iter().find(|(b, _)| b.contains("Build page `c`")).expect("c call");
    let (brief_b, shell_b) = calls2.iter().find(|(b, _)| b.contains("Build page `d`")).expect("d call");
    let (pre_a, _) = brief_a.split_once("--- Your task ---").expect("marker in a");
    let (pre_b, _) = brief_b.split_once("--- Your task ---").expect("marker in b");
    assert_eq!(pre_a, pre_b, "shared prefix must stay byte-identical across units");
    assert!(
        pre_a.contains("Verified test environment:") && pre_a.contains(&shared_venv.display().to_string()),
        "shared prefix should include one-line env hint with venv:\n{pre_a}"
    );
    let shell_a = shell_a.as_ref().expect("shell scope for a");
    let shell_b = shell_b.as_ref().expect("shell scope for b");
    assert!(shell_a.readable.contains(&shared_venv), "venv must be mounted read-only: {:?}", shell_a.readable);
    assert!(shell_b.readable.contains(&shared_venv), "venv must be mounted read-only: {:?}", shell_b.readable);
    assert!(
        shell_a.env.iter().any(|(k, v)| k == "TASKMASTER_SHARED_VENV" && v == &shared_venv.display().to_string()),
        "TASKMASTER_SHARED_VENV should be set: {:?}",
        shell_a.env
    );

    // 3. Third run: delete the venv directory so `.flow/env.json` points to a stale path ->
    //    fallback drops the missing venv path from prefix hint and shell mounts cleanly.
    std::fs::remove_dir_all(&shared_venv).unwrap();
    let seen3 = Arc::new(Mutex::new(Vec::new()));
    let h3: Arc<dyn Harness> = Arc::new(EnvHarness { seen: seen3.clone() });
    let harnesses3 = Harnesses {
        master: h3.clone(),
        mid: h3.clone(),
        worker: h3.clone(),
        reviewer: h3.clone(),
        verifier: h3,
    };
    let mut cfg3 = config(&tmp.0, plan(&[("e", &[])]), true, 1);
    cfg3.run_id = "env-run-3".into();
    cfg3.checks = false;
    cfg3.runtime_checks = false;
    cfg3.code_mode = false;
    cfg3.worker_shell = true;
    cfg3.browser = false;

    let out3 = tokio::time::timeout(Duration::from_secs(20), drive(cfg3, harnesses3))
        .await
        .expect("run 3 timed out")
        .unwrap();
    assert_eq!(out3, Outcome::Finished { ok: true });

    let calls3 = seen3.lock().unwrap().clone();
    let (brief_a3, shell_a3) = calls3.iter().find(|(b, _)| b.contains("Build page `e`")).expect("e call");
    let (pre_a3, _) = brief_a3.split_once("--- Your task ---").expect("marker in a3");
    assert!(pre_a3.contains("Verified test environment: run tests with `pytest -q -x --tb=short`"), "{pre_a3}");
    assert!(!pre_a3.contains("shared-venv-fixture"), "stale venv path must be dropped:\n{pre_a3}");
    let shell_a3 = shell_a3.as_ref().expect("shell scope for a3");
    assert!(!shell_a3.readable.contains(&shared_venv), "missing venv must not be mounted");
}

#[tokio::test]
async fn planner_json_local_repair_avoids_replan_and_unrepairable_uses_ask_repair() {
    struct ScriptedPlanner {
        replies: Mutex<std::collections::VecDeque<String>>,
        briefs: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Harness for ScriptedPlanner {
        fn id(&self) -> &'static str {
            "fake-planner"
        }

        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "{}".into());
            let _ = events.send(HarnessEvent::Text { text: reply }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let make_harnesses = |replies: Vec<String>| -> (Harnesses, Arc<Mutex<Vec<String>>>) {
        let briefs = Arc::new(Mutex::new(Vec::new()));
        let h: Arc<dyn Harness> = Arc::new(ScriptedPlanner {
            replies: Mutex::new(replies.into()),
            briefs: briefs.clone(),
        });
        (
            Harnesses {
                master: h.clone(),
                mid: h.clone(),
                worker: h.clone(),
                reviewer: h.clone(),
                verifier: h,
            },
            briefs,
        )
    };

    // 1. Repairable invalid JSON (unescaped `""` in string, like n6) succeeds in 1 planner call (no replan/repair).
    let tmp1 = seeded("plan-json-local");
    let repairable = "```json\n{\n  \"kind\": \"cli\",\n  \"summary\": \"Demo CLI\",\n  \"units\": [\n    {\"id\": \"cli\", \"owned_glob\": \"app.py\", \"brief\": \"Format None as `\"\"`, other values as str(v).\", \"done\": \"pytest passes\",}\n  ]\n}\n```";
    let (h1, briefs1) = make_harnesses(vec![repairable.into()]);
    let mut cfg1 = Config::new(&tmp1.0);
    cfg1.prompt = Some("Build a demo CLI.".into());
    cfg1.yes = false;
    cfg1.fast_path = false;
    cfg1.timeout = Duration::from_secs(20);
    let out1 = drive(cfg1, h1).await.unwrap();
    assert!(matches!(out1, Outcome::NeedsApproval { .. }), "{out1:?}");
    assert_eq!(
        briefs1.lock().unwrap().len(),
        1,
        "local JSON repair must accept the plan in a single planner call without replanning"
    );

    // 2. Unrepairable invalid JSON triggers small `ask_repair` turn (NOT a fresh full replan) with accurate line/col error.
    let tmp2 = seeded("plan-json-repair");
    let broken = "{\n  \"kind\": \"cli\",\n  \"units\": [\n    {\"id\": \"cli\", \"owned_glob\": \"app.py\", \"brief\": [}\n  ]\n}";
    let fixed = r#"{"kind":"cli","summary":"Fixed","units":[{"id":"cli","owned_glob":"app.py","brief":"Build CLI","done":"tests pass"}]}"#;
    let (h2, briefs2) = make_harnesses(vec![broken.into(), fixed.into()]);
    let mut cfg2 = Config::new(&tmp2.0);
    cfg2.prompt = Some("Build a demo CLI.".into());
    cfg2.yes = false;
    cfg2.fast_path = false;
    cfg2.timeout = Duration::from_secs(20);
    let out2 = drive(cfg2, h2).await.unwrap();
    assert!(matches!(out2, Outcome::NeedsApproval { .. }), "{out2:?}");
    let seen2 = briefs2.lock().unwrap().clone();
    assert_eq!(seen2.len(), 2, "expected initial plan + 1 small ask_repair call");
    assert!(
        seen2[1].contains("Fix the JSON syntax error") && seen2[1].contains("invalid JSON at line "),
        "second call must be ask_repair with accurate JSON error, got:\n{}",
        seen2[1]
    );
    assert!(seen2[1].contains("\"brief\": [}"), "ask_repair must include the broken JSON:\n{}", seen2[1]);

    // 3. Truly missing JSON object reports "no JSON object" and falls back to a fresh planner call.
    let tmp3 = seeded("plan-json-missing");
    let (h3, briefs3) = make_harnesses(vec!["I cannot produce JSON right now.".into(), fixed.into()]);
    let mut cfg3 = Config::new(&tmp3.0);
    cfg3.prompt = Some("Build a demo CLI.".into());
    cfg3.yes = false;
    cfg3.fast_path = false;
    cfg3.timeout = Duration::from_secs(20);
    let out3 = drive(cfg3, h3).await.unwrap();
    assert!(matches!(out3, Outcome::NeedsApproval { .. }), "{out3:?}");
    let seen3 = briefs3.lock().unwrap().clone();
    assert_eq!(seen3.len(), 2);
    assert!(
        seen3[1].contains("no JSON object") && !seen3[1].contains("Fix the JSON syntax error"),
        "missing JSON should report 'no JSON object' and re-ask planner, got:\n{}",
        seen3[1]
    );
}

#[tokio::test]
async fn flow_wave1_units_receive_unit_maps_when_contract_test_uses_subprocess_only() {
    let tmp = seeded("flow-n6-wave1");
    let contract_src = "\
from typing import Any, Protocol
class StorageError(Exception):
    pass
class Token:
    pass
class BTreeProtocol(Protocol):
    def insert(self, key: Any, value: Any) -> None: ...
    def search(self, key: Any) -> Any | None: ...
";
    // Subprocess-only acceptance contract test: imports NOTHING from `tinydb`.
    let test_src = "import subprocess, sys\ndef test_cli():\n    assert subprocess.run([sys.executable, '-m', 'tinydb']).returncode == 0\n";
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "N6-shaped greenfield CLI plan".into(),
        contracts: vec![
            ContractFile { path: "tinydb/contract.py".into(), content: contract_src.into(), phase: 0 },
            ContractFile { path: "tests/test_acceptance_contract.py".into(), content: test_src.into(), phase: 0 },
        ],
        pages: vec![
            PagePlan {
                id: "btree".into(),
                owned_glob: "{tinydb/btree.py,tests/test_btree.py}".into(),
                brief: "Implement B-tree in `tinydb/btree.py` conforming to `BTreeProtocol`.".into(),
                context: "Locked: `BTreeProtocol` and `StorageError` in `tinydb/contract.py`. Export `class BTree` from `tinydb/btree.py`. Sibling: `tinydb/storage.py` will import `BTree` from `tinydb.btree`.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "frontend".into(),
                owned_glob: "{tinydb/tokenizer.py,tinydb/parser.py}".into(),
                brief: "Implement lexer and parser using `Token` from `tinydb/contract.py`.".into(),
                context: "In `tinydb/tokenizer.py`, export `tokenize(sql: str) -> list[Token]`. In `tinydb/parser.py`, export `parse(sql: str)`. Sibling: `tinydb/storage.py` is separate; never import `tinydb.btree`.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "storage".into(),
                owned_glob: "tinydb/storage.py".into(),
                brief: "Implement storage engine using `BTree`.".into(),
                context: "Import `BTree` from `tinydb.btree` and `parse` from `tinydb.parser`. Export `class StorageEngine`.".into(),
                depends_on: vec!["btree".into(), "frontend".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct Wave1Harness {
        briefs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl Harness for Wave1Harness {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            std::fs::create_dir_all(task.cwd.join("tinydb"))?;
            if task.brief.contains("Build unit `btree`") {
                std::fs::write(
                    task.cwd.join("tinydb/btree.py"),
                    "from tinydb.contract import BTreeProtocol\nclass BTree(BTreeProtocol):\n    def insert(self, key, value): pass\n    def search(self, key): return None\n",
                )?;
            } else if task.brief.contains("Build unit `frontend`") {
                std::fs::write(task.cwd.join("tinydb/tokenizer.py"), "def tokenize(sql: str):\n    return []\n")?;
                std::fs::write(task.cwd.join("tinydb/parser.py"), "def parse(sql: str):\n    return []\n")?;
            } else if task.brief.contains("Build unit `storage`") {
                std::fs::write(
                    task.cwd.join("tinydb/storage.py"),
                    "from tinydb.btree import BTree\nclass StorageEngine:\n    pass\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let briefs = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(Wave1Harness { briefs: briefs.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    let outcome = tokio::time::timeout(Duration::from_secs(20), drive(cfg, harnesses))
        .await
        .expect("timed out")
        .unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });

    let seen = briefs.lock().unwrap().clone();
    let btree = seen.iter().find(|b| b.contains("Build unit `btree`")).expect("btree brief");
    let frontend = seen.iter().find(|b| b.contains("Build unit `frontend`")).expect("frontend brief");
    let storage = seen.iter().find(|b| b.contains("Build unit `storage`")).expect("storage brief");

    // Shared prefix remains byte-identical across wave-1 and wave-2 units.
    let (pre_b, post_b) = btree.split_once("--- Your task ---").unwrap();
    let (pre_f, post_f) = frontend.split_once("--- Your task ---").unwrap();
    let (pre_s, post_s) = storage.split_once("--- Your task ---").unwrap();
    assert_eq!(pre_b, pre_f);
    assert_eq!(pre_b, pre_s);

    // BOTH wave-1 units received non-empty unit maps AFTER `--- Your task ---`!
    assert!(post_b.contains("## Flow unit map (btree)"), "{post_b}");
    assert!(post_b.contains("file tinydb/btree.py [planned]"), "{post_b}");
    assert!(post_b.contains("contract BTreeProtocol"), "{post_b}");
    assert!(post_b.contains("storage:storage.py ▸ imports btree:BTree [planned]"), "{post_b}");

    assert!(post_f.contains("## Flow unit map (frontend)"), "{post_f}");
    assert!(post_f.contains("file tinydb/tokenizer.py [planned]"), "{post_f}");
    assert!(post_f.contains("tokenize [planned]"), "{post_f}");
    assert!(post_f.contains("contract Token"), "{post_f}");
    assert!(post_f.contains("storage:storage.py ▸ imports frontend:parse [planned]"), "{post_f}");

    // Wave-2 unit sees btree/frontend flipped to built!
    assert!(post_s.contains("## Flow unit map (storage)"), "{post_s}");
    assert!(post_s.contains("btree:BTree") && post_s.contains("[built]"), "{post_s}");

    // After run finishes, all planned symbols that landed have status Built with the exact same IDs.
    let db = tm_flow::FlowDb::open_or_rebuild(&tmp.0).unwrap();
    assert_eq!(db.get_node("py:tinydb/btree.py").unwrap().unwrap().status, tm_flow::NodeStatus::Built);
    assert_eq!(db.get_node("py:tinydb/btree.py#BTree").unwrap().unwrap().status, tm_flow::NodeStatus::Built);
    assert_eq!(db.get_node("py:tinydb/btree.py#BTree.insert").unwrap().unwrap().status, tm_flow::NodeStatus::Built);
}

#[tokio::test]
async fn flow_env_json_prepared_before_wave1_with_relative_paths_and_shared_venv_reuse() {
    let tmp = seeded("flow-env-wave1");
    let contract_test = "def test_ok():\n    assert True\n";
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Python CLI with wave-1 shared env".into(),
        contracts: vec![ContractFile {
            path: "tests/test_smoke_contract.py".into(),
            content: contract_test.into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "alpha".into(),
                owned_glob: "pkg/alpha.py".into(),
                brief: "Write pkg/alpha.py".into(),
                ..Default::default()
            },
            PagePlan {
                id: "beta".into(),
                owned_glob: "pkg/beta.py".into(),
                brief: "Write pkg/beta.py".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    #[derive(Clone)]
    struct EarlyEnvCall {
        brief: String,
        env_exists: bool,
        env_facts: Option<tm_flow::EnvFacts>,
        shell: Option<tm_harness::ShellScope>,
        sandbox_ran_python: bool,
    }
    let seen: Arc<Mutex<Vec<EarlyEnvCall>>> = Arc::new(Mutex::new(Vec::new()));

    struct EarlyEnvHarness {
        seen: Arc<Mutex<Vec<EarlyEnvCall>>>,
    }

    #[async_trait::async_trait]
    impl Harness for EarlyEnvHarness {
        fn id(&self) -> &'static str {
            "fake-early-env"
        }
        fn sandboxed_shell(&self) -> bool {
            true
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            // Inspect `.flow/env.json` directly inside the wave-1 worker's worktree!
            let env_exists = task.cwd.join(".flow/env.json").is_file();
            let env_facts = tm_flow::read_env(&task.cwd).ok().flatten();
            // If bwrap is usable and TASKMASTER_SHARED_VENV is set, execute the shared venv python inside bwrap!
            let mut sandbox_ran_python = false;
            if tm_harness::sandbox::bwrap_usable()
                && let Some(ref shell) = task.shell
                && shell.env.iter().any(|(k, _)| k == "TASKMASTER_SHARED_VENV")
            {
                let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/root".into()));
                let sandbox = tm_harness::sandbox::Sandbox { home, state_dirs: vec![] };
                let sh = tm_harness::paths::canonicalize("/bin/sh")?;
                let cmd_str = r#""$TASKMASTER_SHARED_VENV/bin/python" -c "import sys; print(sys.prefix)""#;
                let args = sandbox.bwrap_args_with(&sh, &["-c".into(), cmd_str.into()], &task.cwd, false, Some(shell));
                let out = std::process::Command::new("bwrap").args(&args).output()?;
                sandbox_ran_python = out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty();
            }
            self.seen.lock().unwrap().push(EarlyEnvCall {
                brief: task.brief.clone(),
                env_exists,
                env_facts,
                shell: task.shell.clone(),
                sandbox_ran_python,
            });

            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            if task.brief.contains("Build unit `alpha`") {
                std::fs::write(task.cwd.join("pkg/alpha.py"), "def a():\n    return 1\n")?;
            } else if task.brief.contains("Build unit `beta`") {
                std::fs::write(task.cwd.join("pkg/beta.py"), "def b():\n    return 2\n")?;
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(EarlyEnvHarness { seen: seen.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.run_id = "env-early-1".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.worker_shell = true;
    cfg.browser = false;

    let out = tokio::time::timeout(Duration::from_secs(40), drive(cfg, harnesses))
        .await
        .expect("early env run timed out")
        .unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });

    let calls = seen.lock().unwrap().clone();
    let alpha = calls.iter().find(|c| c.brief.contains("Build unit `alpha`")).expect("alpha call");
    let beta = calls.iter().find(|c| c.brief.contains("Build unit `beta`")).expect("beta call");

    // 1. `.flow/env.json` existed BEFORE wave-1 worker briefs were built!
    assert!(alpha.env_exists, ".flow/env.json must already exist in wave-1 worker worktree");
    assert!(beta.env_exists, ".flow/env.json must already exist in wave-1 worker worktree");
    let env_on_disk = alpha.env_facts.as_ref().expect("env.json readable during wave 1");
    assert_eq!(env_on_disk.runner, "pytest");

    // 2. Every path committed in `.flow/env.json` is relative (no absolute machine paths!).
    let committed_env = tm_flow::read_env(&tmp.0).unwrap().expect("committed .flow/env.json");
    assert!(!committed_env.test_cmd.starts_with('/'), "test_cmd must be relative: {}", committed_env.test_cmd);
    assert!(!committed_env.test_cmd.contains(&tmp.0.display().to_string()), "must not contain machine path: {}", committed_env.test_cmd);
    if let Some(ref v) = committed_env.venv {
        assert!(!std::path::Path::new(v).is_absolute(), "venv must be relative: {v}");
    }
    if let Some(ref py) = committed_env.python {
        assert!(!std::path::Path::new(py).is_absolute(), "python must be relative: {py}");
    }
    if let Some(ref ic) = committed_env.install_cmd {
        assert!(!ic.contains(&tmp.0.display().to_string()), "install_cmd must be relative: {ic}");
    }

    // 3. Shared prefix is byte-identical across wave-1 units AND carries the verified test environment hint.
    let (pre_a, _) = alpha.brief.split_once("--- Your task ---").unwrap();
    let (pre_b, _) = beta.brief.split_once("--- Your task ---").unwrap();
    assert_eq!(pre_a, pre_b, "shared prefix must remain byte-identical across wave-1 units");
    assert!(pre_a.contains("Verified test environment:"), "{pre_a}");
    if committed_env.venv.is_some() {
        assert!(pre_a.contains("do NOT create a new venv"), "{pre_a}");
        let shell_a = alpha.shell.as_ref().expect("shell scope for alpha");
        assert!(
            shell_a.env.iter().any(|(k, _)| k == "TASKMASTER_SHARED_VENV"),
            "TASKMASTER_SHARED_VENV must be exported to wave-1 workers: {:?}",
            shell_a.env
        );
        if tm_harness::sandbox::bwrap_usable() {
            assert!(alpha.sandbox_ran_python, "worker sandbox must be able to execute shared venv python");
        }
    }
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
}

#[tokio::test]
async fn flow_worker_brief_includes_harness_exact_flow_query_examples_for_every_harness() {
    struct NamedHarness {
        id: &'static str,
        briefs: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Harness for NamedHarness {
        fn id(&self) -> &'static str {
            self.id
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join("pkg/mod.py"), "def run_it() -> int:\n    return 1\n")?;
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let cases: &[(&'static str, &str, &str, bool)] = &[
        ("antigravity", "mcp_dictionary_flow_query", "mcp_dictionary_run_code", false),
        ("claude", "mcp__dictionary__flow_query", "mcp__dictionary__run_code", false),
        ("grok-build", "dictionary__flow_query", "dictionary__run_code", false),
        ("opencode", "dictionary_flow_query", "dictionary_run_code", false),
        ("codex", "flow_query", "run_code", false),
        ("antigravity", "mcp_dictionary_flow_query", "mcp_dictionary_run_code", true),
    ];

    for (idx, &(hid, expected_flow, expected_run_code, code_mode)) in cases.iter().enumerate() {
        let tmp = seeded(&format!("flow-guide-{hid}-{idx}"));
        let p = Plan {
            kind: tm_core::ProjectKind::Cli,
            summary: format!("Flow guide test for {hid}"),
            pages: vec![PagePlan {
                id: "core".into(),
                owned_glob: "pkg/mod.py".into(),
                brief: "Implement pkg/mod.py".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let briefs = Arc::new(Mutex::new(Vec::new()));
        let h: Arc<dyn Harness> = Arc::new(NamedHarness { id: hid, briefs: briefs.clone() });
        let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
        let mut cfg = config(&tmp.0, p, true, 1);
        cfg.run_id = format!("flow-guide-{idx}");
        cfg.checks = false;
        cfg.runtime_checks = false;
        cfg.code_mode = code_mode;
        cfg.browser = false;

        let out = drive(cfg, harnesses).await.unwrap();
        assert_eq!(out, Outcome::Finished { ok: true }, "case {hid} (code_mode={code_mode})");

        let captured = briefs.lock().unwrap().clone();
        let brief = captured
            .iter()
            .find(|b| b.contains("Build unit `core`"))
            .unwrap_or_else(|| panic!("missing worker brief for {hid}"));

        // Must carry concrete examples using this harness's exact flow_query MCP tool name.
        assert!(
            brief.contains(&format!(r#"`{expected_flow}({{"op": "find""#)),
            "expected find example with `{expected_flow}` for `{hid}`:\n{brief}"
        );
        assert!(
            brief.contains(&format!(r#"`{expected_flow}({{"op": "neighbors""#)),
            "expected neighbors example with `{expected_flow}` for `{hid}`:\n{brief}"
        );
        assert!(
            brief.contains(&format!(r#"`{expected_flow}({{"op": "source""#)),
            "expected source example with `{expected_flow}` for `{hid}`:\n{brief}"
        );

        if code_mode && crate::code::CodeTools::new(None).is_some() {
            assert!(
                brief.contains(expected_run_code),
                "expected `{expected_run_code}` in Code Mode brief for `{hid}`:\n{brief}"
            );
            assert!(
                brief.contains(r#"await flow("find""#)
                    && brief.contains(r#"await flow("neighbors""#)
                    && brief.contains(r#"await flow("source""#),
                "expected concrete Code Mode flow() examples in brief for `{hid}`:\n{brief}"
            );
        }
    }
}

#[tokio::test]
async fn flow_preinjected_context_included_for_existing_files_and_later_wave_within_budget() {
    let tmp = seeded("flow-preinject");
    // Brownfield repo with existing Python files committed BEFORE the run starts.
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(
        tmp.0.join("pkg/codec.py"),
        "def encode_row(row: dict) -> bytes:\n    return str(row).encode()\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("pkg/store.py"),
        "from pkg.codec import encode_row\n\nclass StoreEngine:\n    def persist_row(self, row: dict) -> bytes:\n        return encode_row(row)\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("pkg/api.py"),
        "from pkg.store import StoreEngine\n\ndef handle_insert(engine: StoreEngine, row: dict) -> bytes:\n    return engine.persist_row(row)\n",
    )
    .unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "existing brownfield code"]);

    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Extend existing StoreEngine and add a wave-2 reporter".into(),
        pages: vec![
            PagePlan {
                id: "store".into(),
                owned_glob: "pkg/store.py".into(),
                brief: "Update StoreEngine.persist_row to validate non-empty rows.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "codec".into(),
                owned_glob: "pkg/codec.py".into(),
                brief: "Update encode_row to use utf-8 explicitly.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "reporter".into(),
                owned_glob: "pkg/reporter.py".into(),
                brief: "Create pkg/reporter.py calling StoreEngine.persist_row to log saved rows.".into(),
                depends_on: vec!["store".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let briefs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    struct PreinjectHarness {
        briefs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl Harness for PreinjectHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.briefs.lock().unwrap().push(task.brief.clone());
            if task.brief.contains("Build unit `store`") {
                let store_src = if task.brief.contains("imports pkg/codec.py") {
                    "class StoreEngine:\n    def persist_row(self, row: dict) -> bytes:\n        if not row:\n            raise ValueError('empty')\n        return str(row).encode('utf-8')\n"
                } else {
                    "from pkg.codec import encode_row\n\nclass StoreEngine:\n    def persist_row(self, row: dict) -> bytes:\n        if not row:\n            raise ValueError('empty')\n        return encode_row(row)\n"
                };
                std::fs::write(task.cwd.join("pkg/store.py"), store_src)?;
            } else if task.brief.contains("Build unit `codec`") {
                std::fs::write(
                    task.cwd.join("pkg/codec.py"),
                    "def encode_row(row: dict) -> bytes:\n    return str(row).encode('utf-8')\n",
                )?;
            } else if task.brief.contains("Build unit `reporter`") {
                std::fs::write(
                    task.cwd.join("pkg/reporter.py"),
                    "from pkg.store import StoreEngine\n\ndef report_insert(engine: StoreEngine, row: dict) -> int:\n    return len(engine.persist_row(row))\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(PreinjectHarness { briefs: briefs.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, p, true, 2);
    cfg.run_id = "flow-preinject-1".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    let out = drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });

    let all = briefs.lock().unwrap().clone();
    let store_b = all.iter().find(|b| b.contains("Build unit `store`")).expect("store brief");
    let codec_b = all.iter().find(|b| b.contains("Build unit `codec`")).expect("codec brief");
    let reporter_b = all.iter().find(|b| b.contains("Build unit `reporter`")).expect("reporter brief");

    // 1. Shared prefix stays byte-identical across wave-1 units (pre-injected context is strictly after `--- Your task ---`).
    let (pre_store, task_store) = store_b.split_once("--- Your task ---").unwrap();
    let (pre_codec, task_codec) = codec_b.split_once("--- Your task ---").unwrap();
    let (_, task_reporter) = reporter_b.split_once("--- Your task ---").unwrap();
    assert_eq!(pre_store, pre_codec, "wave-1 shared prefixes must remain byte-identical");
    assert!(!pre_store.contains("## Pre-injected flow context"), "pre-injected context must not enter shared prefix");

    // 2. Unit `store` (editing existing file) gets pre-injected node + 1-hop neighbors + callers.
    assert!(task_store.contains("## Pre-injected flow context (existing code)"), "{task_store}");
    assert!(task_store.contains("node py:pkg/store.py#StoreEngine.persist_row"), "{task_store}");
    assert!(task_store.contains("callers:") && task_store.contains("handle_insert"), "expected callers in store brief:\n{task_store}");
    assert!(task_store.contains("neighbors(1-hop):") && task_store.contains("encode_row"), "expected 1-hop neighbors in store brief:\n{task_store}");

    // 3. Unit `codec` (editing existing file) also gets pre-injected node + callers (`StoreEngine.persist_row`).
    assert!(task_codec.contains("## Pre-injected flow context (existing code)"), "{task_codec}");
    assert!(task_codec.contains("node py:pkg/codec.py#encode_row"), "{task_codec}");
    assert!(task_codec.contains("callers:") && task_codec.contains("StoreEngine.persist_row"), "{task_codec}");

    // 4. Wave-2 unit `reporter` (new file referencing wave-1 built symbol) gets pre-injected context too.
    assert!(task_reporter.contains("## Pre-injected flow context (existing code)"), "{task_reporter}");
    assert!(task_reporter.contains("node py:pkg/store.py#StoreEngine.persist_row"), "{task_reporter}");
    assert!(task_reporter.contains("callers:") && task_reporter.contains("handle_insert"), "{task_reporter}");

    // 5. Combined flow map + pre-injected context stays within DEFAULT_UNIT_MAP_BUDGET.
    let map_start = task_store.find("## Flow unit map (store)").expect("unit map in store brief");
    let tail = &task_store[map_start..];
    let end = tail.find("\nYour files that exist now:").unwrap_or(tail.len());
    assert!(
        end <= tm_flow::DEFAULT_UNIT_MAP_BUDGET + 4,
        "combined unit_map + pre-injected context ({end} bytes) exceeded budget {}",
        tm_flow::DEFAULT_UNIT_MAP_BUDGET
    );
}

#[tokio::test]
async fn flow_audit_mcp_tool_listed_and_callable_code_mode_off_and_on() {
    fn mcp_rpc(url: &str, token: &str, body: serde_json::Value) -> serde_json::Value {
        let resp = ureq::post(url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_json(body)
            .expect("HTTP POST /mcp failed");
        assert_eq!(resp.status(), 200);
        resp.into_json().expect("invalid MCP JSON reply")
    }

    #[derive(Clone, Default)]
    struct McpProbeLog {
        worker_tools: Vec<String>,
        flow_query_replies: Vec<(String, String)>,
        run_code_flow_reply: Option<String>,
        reviewer_tools: Vec<String>,
        reviewer_flow_reply: Option<String>,
        reviewer_brief: Option<String>,
    }

    struct LiveMcpHarness {
        log: Arc<Mutex<McpProbeLog>>,
        code_mode: bool,
    }

    #[async_trait::async_trait]
    impl Harness for LiveMcpHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let dict = task.dictionary.clone().expect("every worker/reviewer must receive DictionaryAccess");
            let url = dict.url.clone();
            let tok = dict.bearer_token.clone();
            let is_reviewer = task.read_only;
            let code_mode = self.code_mode;
            let probe = tokio::task::spawn_blocking(move || {
                let init = mcp_rpc(
                    &url,
                    &tok,
                    serde_json::json!({
                        "jsonrpc": "2.0", "id": 1, "method": "initialize",
                        "params": { "protocolVersion": "2025-11-25" }
                    }),
                );
                assert!(init["result"]["serverInfo"]["name"].as_str().is_some(), "{init}");

                let listed = mcp_rpc(&url, &tok, serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
                let names: Vec<String> = listed["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect();

                let mut replies = Vec::new();
                for tool_name in [
                    "flow_query",
                    "mcp_dictionary_flow_query",
                    "mcp__dictionary__flow_query",
                    "dictionary__flow_query",
                    "dictionary_flow_query",
                ] {
                    let res = mcp_rpc(
                        &url,
                        &tok,
                        serde_json::json!({
                            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                            "params": { "name": tool_name, "arguments": { "op": "find", "query": "Greeter" } }
                        }),
                    );
                    assert_eq!(res["result"]["isError"], false, "{tool_name}: {res}");
                    let txt = res["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
                    replies.push((tool_name.to_string(), txt));
                }

                // Also exercise `node`, `neighbors`, and `source` via `flow_query`.
                let node_res = mcp_rpc(
                    &url,
                    &tok,
                    serde_json::json!({
                        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                        "params": { "name": "flow_query", "arguments": { "op": "node", "id": "py:pkg/contract.py#Greeter" } }
                    }),
                );
                assert_eq!(node_res["result"]["isError"], false, "{node_res}");
                let src_res = mcp_rpc(
                    &url,
                    &tok,
                    serde_json::json!({
                        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                        "params": { "name": "flow_query", "arguments": { "op": "source", "id": "py:pkg/contract.py#Greeter" } }
                    }),
                );
                assert_eq!(src_res["result"]["isError"], false, "{src_res}");
                assert!(
                    src_res["result"]["content"][0]["text"].as_str().unwrap_or("").contains("class Greeter"),
                    "{src_res}"
                );

                let mut rc_reply = None;
                if code_mode && names.iter().any(|n| n == "run_code") {
                    let script = r#"
                        const f = await flow("find", { query: "Greeter" });
                        const s = await flow("source", { id: "py:pkg/contract.py#Greeter" });
                        return { count: f.nodes.length, hasClass: s.code.includes("class Greeter") };
                    "#;
                    let rc = mcp_rpc(
                        &url,
                        &tok,
                        serde_json::json!({
                            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                            "params": { "name": "mcp_dictionary_run_code", "arguments": { "code": script } }
                        }),
                    );
                    assert_eq!(rc["result"]["isError"], false, "run_code flow() failed (read_only={is_reviewer}): {rc}");
                    rc_reply = Some(rc["result"]["content"][0]["text"].as_str().unwrap_or("").to_string());
                }
                (names, replies, rc_reply)
            })
            .await?;

            {
                let mut g = self.log.lock().unwrap();
                if is_reviewer {
                    g.reviewer_tools = probe.0;
                    g.reviewer_flow_reply = probe.2.or_else(|| probe.1.first().map(|(_, t)| t.clone()));
                    g.reviewer_brief = Some(task.brief.clone());
                } else {
                    g.worker_tools = probe.0;
                    g.flow_query_replies = probe.1;
                    g.run_code_flow_reply = probe.2;
                }
            }

            if !is_reviewer {
                std::fs::create_dir_all(task.cwd.join("pkg"))?;
                std::fs::write(
                    task.cwd.join("pkg/impl.py"),
                    "from pkg.contract import Greeter\n\nclass RealGreeter(Greeter):\n    def hello(self) -> str:\n        return 'hi'\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            } else {
                let _ = events.send(HarnessEvent::Text { text: "[]".into() }).await;
            }
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let has_node = crate::code::CodeTools::new(None).is_some();
    for code_mode in [false, true] {
        let tmp = seeded(&format!("flow-audit-mcp-cm-{code_mode}"));
        let p = Plan {
            kind: tm_core::ProjectKind::Cli,
            summary: "Verify live MCP flow_query in Code Mode off and on".into(),
            contracts: vec![ContractFile {
                path: "pkg/contract.py".into(),
                content: "from typing import Protocol\n\nclass Greeter(Protocol):\n    def hello(self) -> str: ...\n".into(),
                phase: 0,
            }],
            pages: vec![PagePlan {
                id: "impl".into(),
                owned_glob: "pkg/impl.py".into(),
                brief: "Implement Greeter in pkg/impl.py".into(),
                cites: vec!["greet_api".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let dict_dir = tmp.0.join(".taskmaster/dictionary");
        tm_dictionary::LocalStore::open(&dict_dir)
            .unwrap()
            .publish("greet_api", tm_core::EntryKind::Hint, "greeter", "Greeter.hello() -> str", "py")
            .unwrap();

        let log = Arc::new(Mutex::new(McpProbeLog::default()));
        let h: Arc<dyn Harness> = Arc::new(LiveMcpHarness { log: log.clone(), code_mode });
        let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
        let mut cfg = config(&tmp.0, p, true, 1);
        cfg.run_id = format!("mcp-cm-{code_mode}");
        cfg.checks = false;
        cfg.runtime_checks = false;
        cfg.code_mode = code_mode;
        cfg.browser = false;

        let out = drive(cfg, harnesses).await.unwrap();
        assert_eq!(out, Outcome::Finished { ok: true });

        let probed = log.lock().unwrap().clone();
        assert!(
            probed.worker_tools.iter().any(|t| t == "flow_query"),
            "flow_query must be listed for workers (code_mode={code_mode}): {:?}",
            probed.worker_tools
        );
        if !code_mode {
            assert!(!probed.worker_tools.iter().any(|t| t == "run_code"));
        } else if has_node {
            assert!(probed.worker_tools.iter().any(|t| t == "run_code"));
            let rc = probed.run_code_flow_reply.as_deref().unwrap_or("");
            assert!(rc.contains("\"hasClass\": true"), "worker Code Mode flow() failed: {rc}");
        }
        assert_eq!(probed.flow_query_replies.len(), 5);
        for (name, txt) in &probed.flow_query_replies {
            assert!(txt.contains("py:pkg/contract.py#Greeter"), "{name} returned: {txt}");
        }
        // Reviewer also got flow_query (and read-only run_code flow() when code_mode=true) and its diff excluded `.flow/`.
        if !probed.reviewer_tools.is_empty() {
            assert!(probed.reviewer_tools.iter().any(|t| t == "flow_query"));
            if code_mode && has_node {
                assert!(probed.reviewer_tools.iter().any(|t| t == "run_code"));
                assert!(probed.reviewer_flow_reply.as_deref().unwrap_or("").contains("\"hasClass\": true"));
            }
            if let Some(ref rb) = probed.reviewer_brief {
                assert!(
                    !rb.contains("diff --git a/.flow/"),
                    "review_prefix diff must exclude `.flow/` noise:\n{rb}"
                );
            }
        }
    }
}

#[tokio::test]
async fn flow_audit_staleness_gate_repairs_and_emits_flow_stale_event_in_run() {
    let tmp = seeded("flow-audit-stale");
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Verify staleness gate detects tampering, repairs, and emits flow_stale".into(),
        pages: vec![
            PagePlan {
                id: "alpha".into(),
                owned_glob: "pkg/alpha.py".into(),
                brief: "Write pkg/alpha.py".into(),
                ..Default::default()
            },
            PagePlan {
                id: "beta".into(),
                owned_glob: "pkg/beta.py".into(),
                brief: "Write pkg/beta.py".into(),
                depends_on: vec!["alpha".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct TamperHarness {
        project: PathBuf,
        run_id: String,
    }
    #[async_trait::async_trait]
    impl Harness for TamperHarness {
        fn id(&self) -> &'static str {
            "fake-stale"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            if task.brief.contains("Build unit `alpha`") {
                std::fs::write(task.cwd.join("pkg/alpha.py"), "def alpha_fn() -> int:\n    return 1\n")?;
            } else if task.brief.contains("Build unit `beta`") {
                std::fs::write(task.cwd.join("pkg/beta.py"), "def beta_fn() -> int:\n    return 2\n")?;
                // Tamper with alpha's shard in the run's live branch worktree so the staleness gate catches it!
                let tree = crate::git::worktree_dir(&self.project, &self.run_id, "tree");
                let shard = tree.join(".flow/files/pkg/alpha.py.json");
                if shard.is_file() {
                    let raw = std::fs::read_to_string(&shard)?;
                    let mut v: serde_json::Value = serde_json::from_str(&raw)?;
                    v["blob"] = serde_json::json!("0000000000000000000000000000000000000000");
                    std::fs::write(&shard, serde_json::to_string_pretty(&v)?)?;
                }
            }
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(TamperHarness {
        project: tmp.0.clone(),
        run_id: "stale-gate-1".into(),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::new(
        tmp.0.join(".taskmaster/runs"),
    ))));
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.run_id = "stale-gate-1".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    cfg.live = Some(live.clone());

    let out = drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });

    let (_, entries) = live.read("stale-gate-1", 0);
    let stale_ev = entries
        .iter()
        .find(|e| e["kind"].as_str() == Some("flow_stale"))
        .unwrap_or_else(|| panic!("expected flow_stale event in live transcript; got: {entries:?}"));
    assert!(stale_ev["count"].as_u64().unwrap_or(0) >= 1, "{stale_ev}");
    let paths: Vec<&str> = stale_ev["paths"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(paths.contains(&"pkg/alpha.py"), "expected pkg/alpha.py in flow_stale paths: {stale_ev}");
    assert!(tm_flow::verify_all(&tmp.0).unwrap().is_empty(), "post-run .flow must be 100% fresh");
}

#[tokio::test]
async fn flow_audit_commit_paths_flag_repair_and_race_merge() {
    // 1. Flag amendment (`arbitrate`) + unowned repair (`repair_unowned`) keep `.flow` fresh.
    let tmp = seeded("flow-audit-commits");
    let p = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Exercise flag amendment and unowned repair commit paths".into(),
        pages: vec![PagePlan {
            id: "core".into(),
            owned_glob: "pkg/core.py".into(),
            brief: "Write pkg/core.py".into(),
            cites: vec!["api_rule".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let dict_dir = tmp.0.join(".taskmaster/dictionary");
    tm_dictionary::LocalStore::open(&dict_dir)
        .unwrap()
        .publish("api_rule", tm_core::EntryKind::Hint, "old rule", "return 1", "py")
        .unwrap();

    // Seed an unowned failing test and a passing unit test so `verify_project` triggers
    // `repair_unowned`, a broken first repair triggers `rollback`, and the second repair succeeds!
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(
        tmp.0.join("tests/test_unowned.py"),
        "from pkg.helper import VALUE\ndef test_val():\n    assert VALUE == 42\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("tests/test_core_check.py"),
        "from pkg.core import core_val\ndef test_core():\n    assert core_val() == 2\n",
    )
    .unwrap();
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/helper.py"), "VALUE = 0\n").unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "seed unowned failing helper"]);

    struct FlagAndRepairHarness {
        flagged: std::sync::atomic::AtomicBool,
        repair_attempt: std::sync::atomic::AtomicUsize,
    }
    #[async_trait::async_trait]
    impl Harness for FlagAndRepairHarness {
        fn id(&self) -> &'static str {
            "fake-commits"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("objected to Dictionary entry") {
                let reply = r#"{"resolution":"amended","kind":"hint","summary":"new rule","content":"return 2","stack":"py"}"#;
                let _ = events.send(HarnessEvent::Text { text: reply.into() }).await;
            } else if task.brief.contains("names no file any unit owns") {
                let attempt = self.repair_attempt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    // Break owned `pkg/core.py` with an exception whose traceback names `pkg/core.py`,
                    // so Taskmaster attributes the failure to unit `core` and rolls back the repair.
                    std::fs::write(task.cwd.join("pkg/core.py"), "def core_val() -> int:\n    raise ValueError('broken')\n")?;
                    std::fs::write(task.cwd.join("pkg/helper.py"), "VALUE = 42\n")?;
                } else {
                    std::fs::write(task.cwd.join("pkg/helper.py"), "VALUE = 42\n")?;
                }
                let _ = events.send(HarnessEvent::Text { text: "fixed helper".into() }).await;
            } else if task.brief.contains("Build unit `core`") {
                if !self.flagged.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let _ = events
                        .send(HarnessEvent::Text {
                            text: r#"{"flag":{"key":"api_rule","issue":"should return 2"}}"#.into(),
                        })
                        .await;
                } else {
                    std::fs::write(task.cwd.join("pkg/core.py"), "def core_val() -> int:\n    return 2\n")?;
                    let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
                }
            } else {
                let _ = events.send(HarnessEvent::Text { text: "[]".into() }).await;
            }
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(FlagAndRepairHarness {
        flagged: std::sync::atomic::AtomicBool::new(false),
        repair_attempt: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, p, true, 1);
    cfg.run_id = "audit-commits-1".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = false;

    let out = tokio::time::timeout(Duration::from_secs(40), drive(cfg, harnesses))
        .await
        .expect("commits audit run timed out")
        .unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });
    assert_eq!(std::fs::read_to_string(tmp.0.join("pkg/helper.py")).unwrap(), "VALUE = 42\n");
    assert!(
        std::fs::read_to_string(tmp.0.join("pkg/core.py")).unwrap().contains("return 2"),
        "rollback must have restored pkg/core.py"
    );
    assert!(log(&tmp.0).contains("roll back a repair that broke core"), "expected rollback commit in log:\n{}", log(&tmp.0));
    assert!(tm_flow::verify_all(&tmp.0).unwrap().is_empty(), "after flag + rollback + repair_unowned, .flow must be fresh");
    assert!(
        !git_out(&tmp.0, &["ls-files", ".flow"]).contains("index.sqlite"),
        "index.sqlite must never be committed"
    );

    // 2. `race::merge_winner` refreshes `.flow/` when merging a winning branch on top of another commit.
    let tmp_race = seeded("flow-audit-race");
    crate::git::ensure_exclude(&tmp_race.0).unwrap();
    std::fs::create_dir_all(tmp_race.0.join("pkg")).unwrap();
    std::fs::write(tmp_race.0.join("pkg/base.py"), "def base() -> int:\n    return 1\n").unwrap();
    tm_flow::build(&tmp_race.0).unwrap();
    git(&tmp_race.0, &["add", "."]);
    git(&tmp_race.0, &["commit", "-q", "-m", "base with flow"]);

    let base_sha = git_out(&tmp_race.0, &["rev-parse", "HEAD"]).trim().to_string();
    git(&tmp_race.0, &["checkout", "-q", "-b", "taskmaster/race-win"]);
    std::fs::write(tmp_race.0.join("pkg/winner.py"), "def won() -> int:\n    return 7\n").unwrap();
    tm_flow::update_files(&tmp_race.0, &["pkg/winner.py".into()]).unwrap();
    git(&tmp_race.0, &["add", "."]);
    git(&tmp_race.0, &["commit", "-q", "-m", "winner work"]);

    // Advance main with a conflicting `.flow/meta.json` and another file!
    git(&tmp_race.0, &["checkout", "-q", "-"]);
    std::fs::write(tmp_race.0.join("pkg/other.py"), "def other() -> int:\n    return 9\n").unwrap();
    tm_flow::update_files(&tmp_race.0, &["pkg/other.py".into()]).unwrap();
    git(&tmp_race.0, &["add", "."]);
    git(&tmp_race.0, &["commit", "-q", "-m", "main moved"]);

    let records = Records::files(&tmp_race.0);
    records
        .save_meta(
            "race-win",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/race-win".into()),
                base: Some(base_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();
    let live = crate::live::Live::new(records.store().clone());
    let _commit = crate::race::merge_winner(&tmp_race.0, &records, &live, "race-win").unwrap();
    assert!(
        tm_flow::verify_all(&tmp_race.0).unwrap().is_empty(),
        "race::merge_winner must refresh `.flow/` so both main and winner shards are present and fresh"
    );
    let q = tm_flow::FlowQuery::open(&tmp_race.0).unwrap();
    assert!(q.node("py:pkg/winner.py#won").unwrap().is_some());
    assert!(q.node("py:pkg/other.py#other").unwrap().is_some());
    assert!(!git_out(&tmp_race.0, &["ls-files", ".flow"]).contains("index.sqlite"));
    assert_eq!(git_out(&tmp_race.0, &["status", "--porcelain"]).trim(), "");
}

#[tokio::test]
async fn flow_audit_brownfield_e2e_template_cancel_resume_and_undo() {
    let tmp = seeded("flow-audit-brownfield");
    // Existing brownfield code committed BEFORE Run 1 starts.
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/base.py"), "def base_val() -> int:\n    return 10\n").unwrap();
    std::fs::write(
        tmp.0.join("pkg/service.py"),
        "from pkg.base import base_val\n\ndef compute() -> int:\n    return base_val() + 1\n",
    )
    .unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "initial brownfield code"]);

    let plan1 = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Brownfield run 1 with template, cancel, and resume".into(),
        contracts: vec![ContractFile {
            path: "tests/test_bf.py".into(),
            content: "from pkg.service import compute\nfrom pkg.extra import extra_val\ndef test_all():\n    assert compute() == 12\n    assert extra_val() == 24\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "service".into(),
                owned_glob: "pkg/service.py".into(),
                brief: "Update compute() to return base_val() + 2".into(),
                ..Default::default()
            },
            PagePlan {
                id: "extra".into(),
                owned_glob: "pkg/extra.py".into(),
                brief: "Create pkg/extra.py calling compute() from pkg.service to return compute() * 2".into(),
                depends_on: vec!["service".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let fail_extra = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let seen_briefs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    struct BrownfieldHarness {
        fail_extra: Arc<std::sync::atomic::AtomicBool>,
        seen_briefs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl Harness for BrownfieldHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.seen_briefs.lock().unwrap().push(task.brief.clone());
            if task.brief.contains("Build unit `service`") {
                std::fs::write(
                    task.cwd.join("pkg/service.py"),
                    "from pkg.base import base_val\n\ndef compute() -> int:\n    return base_val() + 2\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
                return Ok(RunSummary {
                    ok: true,
                    usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                    cost_usd: Some(0.0),
                    denied: 0,
                    freed: None,
                    requests: None,
                });
            }
            if task.brief.contains("Build unit `extra`") {
                if self.fail_extra.load(std::sync::atomic::Ordering::SeqCst) {
                    anyhow::bail!("simulated cancel during wave 2");
                }
                std::fs::write(
                    task.cwd.join("pkg/extra.py"),
                    "from pkg.service import compute\n\ndef extra_val() -> int:\n    return compute() * 2\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
                return Ok(RunSummary {
                    ok: true,
                    usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                    cost_usd: Some(0.0),
                    denied: 0,
                    freed: None,
                    requests: None,
                });
            }
            let _ = events.send(HarnessEvent::Text { text: "[]".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let make_harnesses = || {
        let h: Arc<dyn Harness> = Arc::new(BrownfieldHarness {
            fail_extra: fail_extra.clone(),
            seen_briefs: seen_briefs.clone(),
        });
        Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h }
    };

    let tmpl_dir = std::env::temp_dir().join(format!("tm-bf-tmpl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmpl_dir);
    std::fs::create_dir_all(tmpl_dir.join("pkg")).unwrap();
    std::fs::write(tmpl_dir.join("pkg/__init__.py"), "VERSION = '1.0'\n").unwrap();

    // Pass 1: Run 1 builds unit `service` (with template file), then fails/cancels on wave-2 `extra`.
    let mut cfg1 = config(&tmp.0, plan1.clone(), true, 1);
    cfg1.run_id = "bf-run-1".into();
    cfg1.checks = false;
    cfg1.runtime_checks = true;
    cfg1.code_mode = false;
    cfg1.browser = false;
    cfg1.template = Some(tmpl_dir.display().to_string());
    let res1 = tokio::time::timeout(Duration::from_secs(40), drive(cfg1, make_harnesses()))
        .await
        .expect("bf pass 1 timed out");
    assert!(res1.is_err(), "expected simulated cancel failure on wave 2");
    // Branch exists and has no `index.sqlite` tracked; main checkout is still clean and untouched.
    assert!(git_out(&tmp.0, &["branch", "--list", "taskmaster/bf-run-1"]).contains("bf-run-1"));
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    assert!(
        !git_out(&tmp.0, &["ls-tree", "-r", "--name-only", "taskmaster/bf-run-1", ".flow"]).contains("index.sqlite")
    );

    // Pass 2: Resume Run 1 cleanly with `resume_cancelled = true` -> wave-2 `extra` completes & merges!
    fail_extra.store(false, std::sync::atomic::Ordering::SeqCst);
    let mut cfg1_resume = config(&tmp.0, plan1, true, 1);
    cfg1_resume.run_id = "bf-run-1".into();
    cfg1_resume.resume_cancelled = true;
    cfg1_resume.checks = false;
    cfg1_resume.runtime_checks = true;
    cfg1_resume.code_mode = false;
    cfg1_resume.browser = false;
    let out1 = tokio::time::timeout(Duration::from_secs(40), drive(cfg1_resume, make_harnesses()))
        .await
        .expect("bf resume timed out")
        .unwrap();
    assert_eq!(out1, Outcome::Finished { ok: true });

    // Check every committed `.flow` artifact after Run 1 lands.
    let flow_tracked = git_out(&tmp.0, &["ls-files", ".flow"]);
    assert!(flow_tracked.contains(".flow/.gitignore"), "{flow_tracked}");
    assert!(flow_tracked.contains(".flow/meta.json"), "{flow_tracked}");
    assert!(flow_tracked.contains(".flow/plan.json"), "{flow_tracked}");
    assert!(flow_tracked.contains(".flow/env.json"), "{flow_tracked}");
    assert!(flow_tracked.contains(".flow/files/pkg/__init__.py.json"), "template file must be sharded: {flow_tracked}");
    assert!(flow_tracked.contains(".flow/files/pkg/base.py.json"), "brownfield file must be sharded: {flow_tracked}");
    assert!(flow_tracked.contains(".flow/files/pkg/service.py.json"), "{flow_tracked}");
    assert!(flow_tracked.contains(".flow/files/pkg/extra.py.json"), "{flow_tracked}");
    assert!(!flow_tracked.contains("index.sqlite"), "index.sqlite must NEVER be committed: {flow_tracked}");
    assert!(tm_flow::verify_all(&tmp.0).unwrap().is_empty(), "post-merge `.flow` must be 100% fresh");

    // Verify resumed wave-2 unit `extra` received both unit map + pre-injected context + verified env hint!
    let briefs = seen_briefs.lock().unwrap().clone();
    let extra_brief = briefs.iter().rev().find(|b| b.contains("Build unit `extra`")).expect("extra brief");
    let (pre_extra, task_extra) = extra_brief.split_once("--- Your task ---").unwrap();
    assert!(pre_extra.contains("Verified test environment:"), "resumed run must restore env_hint:\n{pre_extra}");
    assert!(task_extra.contains("## Flow unit map (extra)"), "{task_extra}");
    assert!(task_extra.contains("## Pre-injected flow context (existing code)"), "{task_extra}");
    assert!(task_extra.contains("py:pkg/service.py#compute"), "{task_extra}");

    // Run 2 on top of Run 1: modifies existing brownfield `pkg/service.py` to add `v2_helper`.
    let plan2 = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Brownfield run 2 adding v2_helper".into(),
        pages: vec![PagePlan {
            id: "service2".into(),
            owned_glob: "pkg/service.py".into(),
            brief: "Add v2_helper() to pkg/service.py".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    struct Run2Harness;
    #[async_trait::async_trait]
    impl Harness for Run2Harness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            std::fs::write(
                task.cwd.join("pkg/service.py"),
                "from pkg.base import base_val\n\ndef compute() -> int:\n    return base_val() + 2\n\ndef v2_helper() -> int:\n    return 99\n",
            )?;
            let _ = events.send(HarnessEvent::Text { text: "ok".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 10, output: 10, cache_read: 0, cache_write: 0 },
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }
    let h2: Arc<dyn Harness> = Arc::new(Run2Harness);
    let harnesses2 = Harnesses { master: h2.clone(), mid: h2.clone(), worker: h2.clone(), reviewer: h2.clone(), verifier: h2 };
    let mut cfg2 = config(&tmp.0, plan2, true, 1);
    cfg2.run_id = "bf-run-2".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.browser = false;
    let out2 = drive(cfg2, harnesses2).await.unwrap();
    assert_eq!(out2, Outcome::Finished { ok: true });
    assert!(tm_flow::FlowQuery::open(&tmp.0).unwrap().node("py:pkg/service.py#v2_helper").unwrap().is_some());

    // Undo Run 2 (brownfield undo where `.flow/meta.json` STILL exists): SQLite must immediately drop `v2_helper`!
    let records = Records::files(&tmp.0);
    let u2 = crate::undo::undo_run(&tmp.0, &records, "bf-run-2").unwrap();
    assert!(matches!(u2, crate::undo::Undo::Done { .. }), "{u2:?}");
    assert!(
        tm_flow::FlowQuery::open(&tmp.0).unwrap().node("py:pkg/service.py#v2_helper").unwrap().is_none(),
        "stale v2_helper symbol must not remain in `.flow/index.sqlite` after brownfield undo"
    );
    assert!(tm_flow::FlowQuery::open(&tmp.0).unwrap().node("py:pkg/extra.py#extra_val").unwrap().is_some());
    assert!(tm_flow::verify_all(&tmp.0).unwrap().is_empty());

    // Undo Run 1 (removes `.flow/meta.json` completely): `.flow/` and derived `index.sqlite` must be cleaned up!
    let u1 = crate::undo::undo_run(&tmp.0, &records, "bf-run-1").unwrap();
    assert!(matches!(u1, crate::undo::Undo::Done { .. }), "{u1:?}");
    assert!(!tmp.0.join(".flow").exists(), "empty `.flow/` and derived index.sqlite must be removed after full undo");
    assert!(tmp.0.join("pkg/base.py").is_file(), "pre-existing brownfield file must stay intact");
    assert_eq!(git_out(&tmp.0, &["status", "--porcelain"]).trim(), "");
    let _ = std::fs::remove_dir_all(&tmpl_dir);
}

#[tokio::test]
async fn tok1_instrumentation_logs_mcp_replies_requests_and_separates_synthetic_diffs() {
    let tmp = seeded("tok1-instr");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/__init__.py"), "").unwrap();
    std::fs::write(tmp.0.join("pkg/base.py"), "def base_val() -> int:\n    return 7\n").unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "init"]);

    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "instrumented run".into(),
        contracts: vec![],
        pages: vec![PagePlan {
            id: "svc".into(),
            owned_glob: "pkg/svc.py".into(),
            brief: "create svc".into(),
            done: "svc exists".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct InstrHarness;
    #[async_trait]
    impl Harness for InstrHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            // Simulate calling MCP `flow_query` and `index` against the live daemon MCP server.
            if let Some(dict) = task.dictionary.clone() {
                tokio::task::spawn_blocking(move || {
                    for (id, name, args) in [
                        (1, "mcp_dictionary_flow_query", serde_json::json!({ "op": "find", "query": "base_val" })),
                        (2, "mcp_dictionary_index", serde_json::json!({})),
                    ] {
                        let resp: serde_json::Value = ureq::post(&dict.url)
                            .set("Authorization", &format!("Bearer {}", dict.bearer_token))
                            .set("Content-Type", "application/json")
                            .send_json(serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "method": "tools/call",
                                "params": { "name": name, "arguments": args }
                            }))
                            .expect("MCP POST failed")
                            .into_json()
                            .expect("invalid MCP JSON");
                        assert!(resp["result"]["content"].is_array(), "MCP call {name} failed: {resp}");
                    }
                })
                .await?;
            }
            // Emit a synthetic write_file diff (ToolDiff) and a real command output (ToolResult).
            let _ = events
                .send(HarnessEvent::ToolCall {
                    id: "c_write".into(),
                    name: "write_file".into(),
                    input: serde_json::json!({ "path": "pkg/svc.py" }),
                })
                .await;
            let _ = events
                .send(HarnessEvent::ToolDiff {
                    id: "c_write".into(),
                    diff: "--- a/pkg/svc.py\n+++ b/pkg/svc.py\n+def f(): return 1\n".into(),
                    synthetic: true,
                })
                .await;
            let _ = events
                .send(HarnessEvent::ToolCall {
                    id: "c_cmd".into(),
                    name: "run_command".into(),
                    input: serde_json::json!({ "CommandLine": "echo ok" }),
                })
                .await;
            let _ = events
                .send(HarnessEvent::ToolResult {
                    id: "c_cmd".into(),
                    text: "ok\n".into(),
                    diff: None,
                })
                .await;
            std::fs::write(task.cwd.join("pkg/svc.py"), "def f() -> int:\n    return 1\n")?;
            let _ = events.send(HarnessEvent::Text { text: "done\nRELEASE unit:svc\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 500, output: 120, cache_read: 200, cache_write: 0 },
                cost_usd: Some(0.01),
                denied: 0,
                freed: None,
                requests: Some(3),
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(InstrHarness);
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "tok1-run".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    let out = drive(cfg, harnesses).await.unwrap();
    assert_eq!(out, Outcome::Finished { ok: true });

    let records = Records::files(&tmp.0);
    let ledger = records.ledger("tok1-run").unwrap();
    let worker_row = ledger.iter().find(|e| e.page.as_deref() == Some("svc")).expect("worker ledger row");
    assert_eq!(worker_row.requests, Some(3));
    assert_eq!(worker_row.mcp_calls, Some(2));
    assert!(worker_row.mcp_reply_bytes.unwrap_or(0) > 10, "expected nonzero mcp_reply_bytes: {worker_row:?}");

    let raw_agents = std::fs::read_to_string(tmp.0.join(".taskmaster/runs/tok1-run/agents.jsonl")).unwrap();
    let entries: Vec<serde_json::Value> = raw_agents.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    let mcp_replies: Vec<&serde_json::Value> = entries.iter().filter(|e| e["kind"] == "mcp_reply").collect();
    assert_eq!(mcp_replies.len(), 2, "expected 2 mcp_reply entries, got: {mcp_replies:#?}");
    assert!(mcp_replies.iter().any(|e| e["tool"] == "flow_query" && e["reply_bytes"].as_u64().unwrap_or(0) > 0));
    assert!(mcp_replies.iter().any(|e| e["tool"] == "index" && e["reply_bytes"].as_u64().unwrap_or(0) > 0));

    let tool_diffs: Vec<&serde_json::Value> = entries.iter().filter(|e| e["kind"] == "tool_diff").collect();
    assert_eq!(tool_diffs.len(), 1, "synthetic diff must be logged as kind=tool_diff");
    assert_eq!(tool_diffs[0]["synthetic"], true);
    let worker_outputs: Vec<&serde_json::Value> = entries
        .iter()
        .filter(|e| e["kind"] == "output" && e["agent"]["id"] != "runtime")
        .collect();
    assert_eq!(worker_outputs.len(), 1, "only real ToolResult should be logged as kind=output: {worker_outputs:#?}");
    assert_eq!(worker_outputs[0]["id"], "c_cmd");

    let end = entries.iter().find(|e| e["kind"] == "end").expect("end entry");
    assert_eq!(end["requests"], 3);
    assert_eq!(end["tool_calls"], 2);
    assert_eq!(end["mcp_calls"], 2);
    assert_eq!(end["mcp_reply_bytes"].as_u64(), worker_row.mcp_reply_bytes);
}

#[test]
fn tok3_expand_glob_in_worktree_handles_braces_prefix_and_plain() {
    let wt = Path::new("/tmp/wt-demo");
    assert_eq!(
        crate::engine::expand_glob_in_worktree(wt, "{pkg/a.py,tests/test_a.py}"),
        vec!["/tmp/wt-demo/pkg/a.py", "/tmp/wt-demo/tests/test_a.py"]
    );
    assert_eq!(
        crate::engine::expand_glob_in_worktree(wt, "pkg/{a.py,b.py}"),
        vec!["/tmp/wt-demo/pkg/a.py", "/tmp/wt-demo/pkg/b.py"]
    );
    assert_eq!(
        crate::engine::expand_glob_in_worktree(wt, "./pkg/solo.py"),
        vec!["/tmp/wt-demo/pkg/solo.py"]
    );
    assert_eq!(
        crate::engine::expand_glob_in_worktree(wt, "pkg/**"),
        vec!["/tmp/wt-demo/pkg/**"]
    );
}

#[tokio::test]
async fn tok3_antigravity_non_code_mode_worker_gets_absolute_worktree_paths_and_hygiene_rules() {
    let tmp = seeded("tok3-paths");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/__init__.py"), "").unwrap();
    std::fs::write(tmp.0.join("pkg/a.py"), "X = 1\n").unwrap();
    git(&tmp.0, &["add", "."]);
    git(&tmp.0, &["commit", "-q", "-m", "init"]);
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        pages: vec![
            PagePlan {
                id: "alpha".into(),
                owned_glob: "{pkg/a.py,tests/test_a.py}".into(),
                brief: "Implement alpha.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "beta".into(),
                owned_glob: "pkg/b.py".into(),
                brief: "Implement beta.".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct CaptureAgy {
        seen: std::sync::Mutex<Vec<(PathBuf, String)>>,
    }

    #[async_trait::async_trait]
    impl Harness for CaptureAgy {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.seen.lock().unwrap().push((task.cwd.clone(), task.brief.clone()));
            if task.brief.contains("Build unit `alpha`") {
                std::fs::create_dir_all(task.cwd.join("tests"))?;
                std::fs::write(task.cwd.join("pkg/a.py"), "X = 2\n")?;
                std::fs::write(task.cwd.join("tests/test_a.py"), "def test_x(): assert True\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:alpha\n".into() }).await;
            } else {
                std::fs::write(task.cwd.join("pkg/b.py"), "Y = 2\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:beta\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    // 1. Non-code-mode Antigravity: worktree-absolute paths + hygiene rules + byte-identical shared prefix.
    let cap = Arc::new(CaptureAgy { seen: std::sync::Mutex::new(Vec::new()) });
    let h: Arc<dyn Harness> = cap.clone();
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan.clone(), true, 2);
    cfg.run_id = "tok3-no-code".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let captured = cap.seen.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    let prefix0 = captured[0].1.split("--- Your task ---").next().unwrap();
    let prefix1 = captured[1].1.split("--- Your task ---").next().unwrap();
    assert_eq!(prefix0, prefix1, "shared prefix must remain byte-identical across units");
    assert!(prefix0.contains("require absolute paths rooted at your worktree directory"));
    assert!(prefix0.contains("Do not call `update_steps`"));
    assert!(prefix0.contains("do not run trailing `git status`"));

    let (alpha_cwd, alpha_brief) = captured.iter().find(|(_, b)| b.contains("Build unit `alpha`")).unwrap();
    let alpha_abs = tm_harness::paths::canonicalize(alpha_cwd).unwrap_or_else(|_| alpha_cwd.clone());
    let expected_a = alpha_abs.join("pkg/a.py").display().to_string();
    let expected_test = alpha_abs.join("tests/test_a.py").display().to_string();
    assert!(alpha_brief.contains(&format!("Your worktree directory is `{}`", alpha_abs.display())));
    assert!(alpha_brief.contains(&format!("`{expected_a}`")));
    assert!(alpha_brief.contains(&format!("`{expected_test}`")));
    assert!(alpha_brief.contains(&format!("Your files that exist now: `{expected_a}`.")));

    // 2. Code-mode Antigravity: keeps relative paths and hygiene rules, no native absolute-path block.
    let tmp_cm = seeded("tok3-paths-cm");
    std::fs::create_dir_all(tmp_cm.0.join("pkg")).unwrap();
    std::fs::write(tmp_cm.0.join("pkg/__init__.py"), "").unwrap();
    std::fs::write(tmp_cm.0.join("pkg/a.py"), "X = 1\n").unwrap();
    git(&tmp_cm.0, &["add", "."]);
    git(&tmp_cm.0, &["commit", "-q", "-m", "init"]);
    let cap_cm = Arc::new(CaptureAgy { seen: std::sync::Mutex::new(Vec::new()) });
    let h_cm: Arc<dyn Harness> = cap_cm.clone();
    let harnesses_cm = Harnesses { master: h_cm.clone(), mid: h_cm.clone(), worker: h_cm.clone(), reviewer: h_cm.clone(), verifier: h_cm };
    let mut cfg_cm = config(&tmp_cm.0, plan, true, 1);
    cfg_cm.run_id = "tok3-code-mode".into();
    cfg_cm.checks = false;
    cfg_cm.runtime_checks = false;
    cfg_cm.code_mode = true;
    cfg_cm.browser = false;
    assert_eq!(drive(cfg_cm, harnesses_cm).await.unwrap(), Outcome::Finished { ok: true });

    let captured_cm = cap_cm.seen.lock().unwrap().clone();
    let (_, alpha_cm) = captured_cm.iter().find(|(_, b)| b.contains("Build unit `alpha`")).unwrap();
    assert!(alpha_cm.contains("Paths are from the project root."));
    assert!(!alpha_cm.contains("Your worktree directory is"));
    assert!(alpha_cm.contains("Do not call `update_steps`"));
    assert!(alpha_cm.contains("trailing `git status`"));
}

#[tokio::test]
async fn tok4_single_phase_plan_rejects_oversplit_beyond_parallel_wave_cap() {
    let prompt = concat!(
        "Build \"tinydb\", a minimal SQL database engine in Python 3.11 (standard library only).\n\n",
        "Requirements:\n",
        "- CLI: `python -m tinydb <dbfile>` opens a REPL; `python -m tinydb <dbfile> -f script.sql` runs a file and prints results.\n",
        "- SQL support: CREATE TABLE (INTEGER, TEXT, REAL columns, PRIMARY KEY), INSERT, SELECT with WHERE (=, !=, <, >, <=, >=, AND, OR), ",
        "ORDER BY (ASC/DESC), LIMIT, INNER JOIN on equality, COUNT/SUM/AVG/MIN/MAX with GROUP BY, UPDATE, DELETE, DROP TABLE.\n",
        "- Storage: data persists to a single file on disk; primary keys are indexed with a B-tree you implement yourself.\n",
        "- Output: SELECT results print as pipe-separated rows with a header line.\n",
        "- Errors: invalid SQL or unknown tables/columns print an error line and do not crash the REPL.\n\n",
        "Structure the code into separate modules (tokenizer, parser, planner/executor, storage, btree). ",
        "Write a pytest suite covering every feature above. Done = all your tests pass and `pytest` exits 0.\n",
    );
    let tmp = seeded("tok4-wave-cap");
    let first_planner_brief = Arc::new(Mutex::new(String::new()));
    let repairs = Arc::new(Mutex::new(Vec::<String>::new()));

    struct OversplitPlanner {
        first_brief: Arc<Mutex<String>>,
        repairs: Arc<Mutex<Vec<String>>>,
        attempt: AtomicUsize,
    }
    #[async_trait]
    impl Harness for OversplitPlanner {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let is_planner = task.brief.contains("Plan this product")
                || task.brief.contains("Plan this small product")
                || task.brief.contains("Repair this plan");
            let reply = if is_planner {
                if task.brief.contains("Repair this plan") {
                    self.repairs.lock().unwrap().push(task.brief.clone());
                } else {
                    *self.first_brief.lock().unwrap() = task.brief.clone();
                }
                if self.attempt.fetch_add(1, Ordering::SeqCst) == 0 {
                    // 5 units on parallel=3 exceeds the wave cap of 3.
                    serde_json::json!({
                        "kind": "cli",
                        "summary": "Oversplit 5-unit plan",
                        "contracts": [{ "path": "tinydb/contract.py", "content": "class Token: pass\n" }],
                        "phases": [],
                        "units": [
                            { "id": "tok", "owned_glob": "tinydb/tok.py", "brief": "Write tokenizer", "context": "", "done": "done" },
                            { "id": "par", "owned_glob": "tinydb/par.py", "brief": "Write parser", "context": "", "done": "done" },
                            { "id": "bt", "owned_glob": "tinydb/bt.py", "brief": "Write btree", "context": "", "done": "done" },
                            { "id": "st", "owned_glob": "tinydb/st.py", "brief": "Write storage", "context": "", "done": "done" },
                            { "id": "cli", "owned_glob": "tinydb/cli.py", "brief": "Write cli", "context": "", "done": "done" }
                        ],
                        "estimate": { "tokens": 0, "usd": 0 },
                        "dictionary": []
                    })
                    .to_string()
                } else {
                    // Merged into 3 cohesive units fitting one wave.
                    serde_json::json!({
                        "kind": "cli",
                        "summary": "Cohesive 3-unit plan",
                        "contracts": [{ "path": "tinydb/contract.py", "content": "class Token: pass\n" }],
                        "phases": [],
                        "units": [
                            { "id": "frontend", "owned_glob": "{tinydb/tok.py,tinydb/par.py}", "brief": "Write tokenizer and parser", "context": "", "done": "done" },
                            { "id": "storage", "owned_glob": "{tinydb/bt.py,tinydb/st.py}", "brief": "Write btree and storage", "context": "", "done": "done" },
                            { "id": "cli", "owned_glob": "tinydb/cli.py", "brief": "Write cli", "context": "", "done": "done" }
                        ],
                        "estimate": { "tokens": 0, "usd": 0 },
                        "dictionary": []
                    })
                    .to_string()
                }
            } else {
                let unit = task.brief.split("Build unit `").nth(1).and_then(|s| s.split('`').next()).unwrap_or("x");
                std::fs::create_dir_all(task.cwd.join("tinydb"))?;
                match unit {
                    "frontend" => {
                        std::fs::write(task.cwd.join("tinydb/tok.py"), "# tok\n")?;
                        std::fs::write(task.cwd.join("tinydb/par.py"), "# par\n")?;
                    }
                    "storage" => {
                        std::fs::write(task.cwd.join("tinydb/bt.py"), "# bt\n")?;
                        std::fs::write(task.cwd.join("tinydb/st.py"), "# st\n")?;
                    }
                    _ => {
                        std::fs::write(task.cwd.join("tinydb/cli.py"), "# cli\n")?;
                    }
                }
                format!("done\nRELEASE unit:{unit}\n")
            };
            let _ = events.send(HarnessEvent::Text { text: reply }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(OversplitPlanner {
        first_brief: first_planner_brief.clone(),
        repairs: repairs.clone(),
        attempt: AtomicUsize::new(0),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = prompt_config(&tmp.0, prompt, true);
    cfg.parallel = 3;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let first = first_planner_brief.lock().unwrap().clone();
    assert!(first.contains("at most 3 cohesive units"), "expected slot-capped single-phase rule, got:\n{first}");
    let rep = repairs.lock().unwrap().clone();
    assert_eq!(rep.len(), 1);
    assert!(rep[0].contains("exceeding the single-wave cap of 3"), "got:\n{}", rep[0]);
}

#[tokio::test]
async fn tok5_worker_brief_guides_concise_unit_tests_and_keeps_unrestricted_fix_loop() {
    let tmp = seeded("tok5-concise-tests");
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![
            ContractFile {
                path: "pkg/contract.py".into(),
                content: "def add(a: int, b: int) -> int: ...\n".into(),
                phase: 0,
            },
            ContractFile {
                path: "tests/test_contract.py".into(),
                content: "from pkg.math import add\ndef test_add(): assert add(1, 2) == 3\n".into(),
                phase: 0,
            },
        ],
        pages: vec![PagePlan {
            id: "math".into(),
            owned_glob: "{pkg/math.py,tests/test_math.py}".into(),
            brief: "Implement add.".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let seen = Arc::new(Mutex::new(String::new()));
    struct Capture(Arc<Mutex<String>>);
    #[async_trait]
    impl Harness for Capture {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            *self.0.lock().unwrap() = task.brief.clone();
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::create_dir_all(task.cwd.join("tests"))?;
            std::fs::write(task.cwd.join("pkg/math.py"), "def add(a: int, b: int) -> int:\n    return a + b\n")?;
            std::fs::write(task.cwd.join("tests/test_math.py"), "from pkg.math import add\ndef test_zero(): assert add(0, 0) == 0\n")?;
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:math\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }
    let h: Arc<dyn Harness> = Arc::new(Capture(seen.clone()));
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let brief = seen.lock().unwrap().clone();
    assert!(brief.contains("are the acceptance check for every unit (the main end-to-end check)"), "missing acceptance check guidance:\n{brief}");
    assert!(brief.contains("~100-150 lines per module"), "missing concise unit-test target:\n{brief}");
    assert!(brief.contains("fix what fails until they pass"), "must not hard-cap test retries:\n{brief}");
}

#[tokio::test]
async fn tok6_effort_routing_routes_antigravity_by_difficulty_keeps_high_for_repairs_and_planner_and_can_disable() {
    let tmp = seeded("tok6-effort-on");
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        pages: vec![
            PagePlan {
                id: "easy_u".into(),
                owned_glob: "pkg/easy.py".into(),
                brief: "Easy module.".into(),
                difficulty: Some("easy".into()),
                ..Default::default()
            },
            PagePlan {
                id: "norm_u".into(),
                owned_glob: "pkg/norm.py".into(),
                brief: "Normal module.".into(),
                difficulty: Some("normal".into()),
                ..Default::default()
            },
            PagePlan {
                id: "hard_u".into(),
                owned_glob: "pkg/hard.py".into(),
                brief: "Hard module.".into(),
                difficulty: Some("hard".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    #[derive(Clone, Debug)]
    struct SeenCall {
        unit: String,
        effort: Option<String>,
        model: Option<String>,
        is_repair: bool,
    }
    struct AgyEffortFake {
        calls: Arc<Mutex<Vec<SeenCall>>>,
        fail_norm_once: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Harness for AgyEffortFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("other")
                .to_string();
            let is_repair = task.brief.contains("Checks failed last time");
            self.calls.lock().unwrap().push(SeenCall {
                unit: unit.clone(),
                effort: task.effort.clone(),
                model: task.model.clone(),
                is_repair,
            });
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            match unit.as_str() {
                "easy_u" => std::fs::write(task.cwd.join("pkg/easy.py"), "X = 1\n")?,
                "hard_u" => std::fs::write(task.cwd.join("pkg/hard.py"), "Z = 1\n")?,
                "norm_u" => {
                    if self.fail_norm_once.swap(false, Ordering::SeqCst) {
                        // Write outside owned_glob on first pass to trigger a deterministic repair.
                        std::fs::write(task.cwd.join("pkg/unowned.py"), "BAD = 1\n")?;
                    } else {
                        std::fs::write(task.cwd.join("pkg/norm.py"), "Y = 1\n")?;
                    }
                }
                _ => {}
            }
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    // 1. Default effort_routing = true: easy -> low, normal -> medium (repair -> None/high), hard -> high.
    let calls = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(AgyEffortFake {
        calls: calls.clone(),
        fail_norm_once: std::sync::atomic::AtomicBool::new(true),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan.clone(), true, 1);
    cfg.models.worker = Some("gemini-4-neon-high".into());
    cfg.models.mid = Some("gemini-4-neon-high".into());
    cfg.models.master = Some("gemini-4-neon-high".into());
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let got = calls.lock().unwrap().clone();
    let easy = got.iter().find(|c| c.unit == "easy_u").unwrap();
    assert_eq!(easy.effort.as_deref(), Some("low"));
    assert_eq!(easy.model.as_deref(), Some("gemini-4-neon-high"));
    let norm_first = got.iter().find(|c| c.unit == "norm_u" && !c.is_repair).unwrap();
    assert_eq!(norm_first.effort.as_deref(), Some("medium"));
    let norm_repair = got.iter().find(|c| c.unit == "norm_u" && c.is_repair).unwrap();
    assert_eq!(norm_repair.effort, None, "repairs must stay at high/un-downgraded effort");
    let hard = got.iter().find(|c| c.unit == "hard_u").unwrap();
    assert_eq!(hard.effort.as_deref(), Some("high"));

    // 2. effort_routing = false: every unit gets effort = None so explicit --worker-model stays verbatim.
    let tmp_off = seeded("tok6-effort-off");
    let calls_off = Arc::new(Mutex::new(Vec::new()));
    let h_off: Arc<dyn Harness> = Arc::new(AgyEffortFake {
        calls: calls_off.clone(),
        fail_norm_once: std::sync::atomic::AtomicBool::new(false),
    });
    let harnesses_off = Harnesses { master: h_off.clone(), mid: h_off.clone(), worker: h_off.clone(), reviewer: h_off.clone(), verifier: h_off };
    let mut cfg_off = config(&tmp_off.0, plan, true, 1);
    cfg_off.effort_routing = false;
    cfg_off.models.worker = Some("gemini-4-neon-high".into());
    cfg_off.checks = false;
    cfg_off.runtime_checks = false;
    cfg_off.browser = false;
    assert_eq!(drive(cfg_off, harnesses_off).await.unwrap(), Outcome::Finished { ok: true });
    let got_off = calls_off.lock().unwrap().clone();
    assert_eq!(got_off.len(), 3);
    assert!(got_off.iter().all(|c| c.effort.is_none()), "effort_routing=false must pass None effort: {got_off:#?}");
}

#[tokio::test]
async fn tok7_warm_session_reuses_clean_session_across_waves_and_enforces_context_and_repair_guards() {
    let make_plan = || Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![ContractFile {
            path: "pkg/contract.py".into(),
            content: "CONTRACT_SENTINEL = 'SHARED_PREFIX_ONLY_ONCE'\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "u1".into(),
                owned_glob: "pkg/u1.py".into(),
                brief: "Write pkg/u1.py implementing u1.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "u2".into(),
                owned_glob: "pkg/u2.py".into(),
                brief: "Import pkg.u1 and implement u2.".into(),
                depends_on: vec!["u1".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    #[derive(Default)]
    struct Stats {
        fresh_sessions: Mutex<Vec<String>>,
        follow_ups: Mutex<Vec<String>>,
        rebind_calls: AtomicUsize,
        u2_saw_stray: std::sync::atomic::AtomicBool,
        u2_saw_u1_file: std::sync::atomic::AtomicBool,
    }

    struct ReuseSession {
        cwd: PathBuf,
        stats: Arc<Stats>,
        usage: Usage,
        fail_u1_once: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl tm_harness::Session for ReuseSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.stats.follow_ups.lock().unwrap().push(text.clone());
            std::fs::create_dir_all(self.cwd.join("pkg"))?;
            if text.contains("Build unit `u2`") {
                self.stats
                    .u2_saw_stray
                    .store(self.cwd.join(".coverage").exists(), Ordering::SeqCst);
                self.stats
                    .u2_saw_u1_file
                    .store(self.cwd.join("pkg/u1.py").is_file(), Ordering::SeqCst);
                std::fs::write(self.cwd.join("pkg/u2.py"), "from pkg.u1 import V1\nV2 = V1 + 1\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:u2\n".into() }).await;
            } else {
                // Repair of u1: remove the stray out-of-glob file and write pkg/u1.py.
                let _ = std::fs::remove_file(self.cwd.join("pkg/unowned.py"));
                let _ = self.fail_u1_once.load(Ordering::SeqCst);
                std::fs::write(self.cwd.join("pkg/u1.py"), "V1 = 1\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:u1\n".into() }).await;
            }
            Ok(RunSummary {
                ok: true,
                usage: self.usage,
                cost_usd: None,
                denied: 0,
                freed: None,
                requests: Some(1),
            })
        }

        fn rebind_gate(&mut self, _gate: Arc<dyn PermissionGate>) {
            self.stats.rebind_calls.fetch_add(1, Ordering::SeqCst);
        }

        fn session_id(&self) -> Option<&str> {
            Some("warm-sid-1")
        }

        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct ReuseHarness {
        stats: Arc<Stats>,
        usage: Usage,
        fail_u1_once: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl Harness for ReuseHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("other")
                .to_string();
            self.stats.fresh_sessions.lock().unwrap().push(unit.clone());
            let _ = std::fs::create_dir_all(task.cwd.join("pkg"));
            if unit == "u1" {
                if self.fail_u1_once.swap(false, Ordering::SeqCst) {
                    let _ = std::fs::write(task.cwd.join("pkg/unowned.py"), "BAD = 1\n");
                } else {
                    let _ = std::fs::write(task.cwd.join("pkg/u1.py"), "V1 = 1\n");
                    // Leave a stray untracked artifact-excluded/ignored or unowned? Actually
                    // write a non-owned untracked file ONLY after? No, ownership check would reject
                    // stray_u1.txt! Instead test clean reset via an untracked .coverage artifact.
                    let _ = std::fs::write(task.cwd.join(".coverage"), "stale-cov");
                }
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:u1\n".into() }).await;
            } else {
                let _ = std::fs::write(task.cwd.join("pkg/u2.py"), "from pkg.u1 import V1\nV2 = V1 + 1\n");
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:u2\n".into() }).await;
            }
            let session: Box<dyn tm_harness::Session> = Box::new(ReuseSession {
                cwd: task.cwd,
                stats: self.stats.clone(),
                usage: self.usage,
                fail_u1_once: self.fail_u1_once.clone(),
            });
            let res = Ok(RunSummary {
                ok: true,
                usage: self.usage,
                cost_usd: None,
                denied: 0,
                freed: None,
                requests: Some(1),
            });
            (res, Some(session))
        }
    }

    // 1. Clean wave-1 -> wave-2 reuse under 65k context guard.
    let tmp1 = seeded("tok7-reuse-ok");
    let stats1 = Arc::new(Stats::default());
    let h1: Arc<dyn Harness> = Arc::new(ReuseHarness {
        stats: stats1.clone(),
        usage: Usage { input: 12_000, output: 1_500, cache_read: 4_000, cache_write: 0 },
        fail_u1_once: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    let harnesses1 = Harnesses { master: h1.clone(), mid: h1.clone(), worker: h1.clone(), reviewer: h1.clone(), verifier: h1 };
    let mut cfg1 = config(&tmp1.0, make_plan(), true, 1);
    cfg1.run_id = "tok7-ok".into();
    cfg1.checks = false;
    cfg1.runtime_checks = false;
    cfg1.code_mode = false;
    cfg1.browser = false;
    assert_eq!(drive(cfg1, harnesses1).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(*stats1.fresh_sessions.lock().unwrap(), vec!["u1".to_string()], "u2 must reuse u1's warm session");
    let fups1 = stats1.follow_ups.lock().unwrap().clone();
    assert_eq!(fups1.len(), 1);
    assert!(fups1[0].contains("Build unit `u2`"));
    assert!(fups1[0].contains("Your previous unit passed and was merged"));
    assert!(!fups1[0].contains("SHARED_PREFIX_ONLY_ONCE"), "reused wave brief must omit already-cached shared contracts");
    assert_eq!(stats1.rebind_calls.load(Ordering::SeqCst), 1, "gate must be rebound before follow_up");
    assert!(!stats1.u2_saw_stray.load(Ordering::SeqCst), "reset worktree must drop u1's untracked artifacts");
    assert!(stats1.u2_saw_u1_file.load(Ordering::SeqCst), "reset worktree must contain u1's merged file");
    let agents_log = std::fs::read_to_string(tmp1.0.join(".taskmaster/runs/tok7-ok/agents.jsonl")).unwrap();
    assert!(agents_log.contains("\"reused_wave\":true"), "transcript should mark wave reuse");

    // 2. Context guard (>= 65k tokens): u2 must start a fresh session instead of reusing u1's bloated session.
    let tmp2 = seeded("tok7-ctx-guard");
    let stats2 = Arc::new(Stats::default());
    let h2: Arc<dyn Harness> = Arc::new(ReuseHarness {
        stats: stats2.clone(),
        usage: Usage { input: 66_000, output: 2_000, cache_read: 0, cache_write: 0 },
        fail_u1_once: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    let harnesses2 = Harnesses { master: h2.clone(), mid: h2.clone(), worker: h2.clone(), reviewer: h2.clone(), verifier: h2 };
    let mut cfg2 = config(&tmp2.0, make_plan(), true, 1);
    cfg2.run_id = "tok7-guard".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.browser = false;
    assert_eq!(drive(cfg2, harnesses2).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(
        *stats2.fresh_sessions.lock().unwrap(),
        vec!["u1".to_string(), "u2".to_string()],
        "sessions >= 65k context must not be reused across waves"
    );
    assert!(stats2.follow_ups.lock().unwrap().is_empty());

    // 3. Repaired session guard: a session that needed a repair on u1 must NEVER be reused for u2.
    let tmp3 = seeded("tok7-repair-guard");
    let stats3 = Arc::new(Stats::default());
    let h3: Arc<dyn Harness> = Arc::new(ReuseHarness {
        stats: stats3.clone(),
        usage: Usage { input: 8_000, output: 800, cache_read: 0, cache_write: 0 },
        fail_u1_once: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    });
    let harnesses3 = Harnesses { master: h3.clone(), mid: h3.clone(), worker: h3.clone(), reviewer: h3.clone(), verifier: h3 };
    let mut cfg3 = config(&tmp3.0, make_plan(), true, 1);
    cfg3.run_id = "tok7-repair".into();
    cfg3.checks = false;
    cfg3.runtime_checks = false;
    cfg3.code_mode = false;
    cfg3.browser = false;
    assert_eq!(drive(cfg3, harnesses3).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(
        *stats3.fresh_sessions.lock().unwrap(),
        vec!["u1".to_string(), "u2".to_string()],
        "repaired u1 session must not be reused for u2"
    );
    let fups3 = stats3.follow_ups.lock().unwrap().clone();
    assert_eq!(fups3.len(), 1, "only u1's own repair should use follow_up");
    assert!(fups3[0].contains("The checks failed after your last turn"));
}

#[tokio::test]
async fn tok8_wave1_independent_unit_suppresses_peer_fishing_and_dependent_unit_gets_batch_hint() {
    let tmp = seeded("tok8-flow-fishing");
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![ContractFile {
            path: "pkg/contract.py".into(),
            content: "class ProtocolA:\n    def run(self) -> int: ...\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "peer_a".into(),
                owned_glob: "pkg/a.py".into(),
                brief: "Implement AlphaWorker for ProtocolA.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "peer_b".into(),
                owned_glob: "pkg/b.py".into(),
                brief: "Implement BetaWorker independent of AlphaWorker.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "integrator".into(),
                owned_glob: "pkg/app.py".into(),
                brief: "Wire AlphaWorker and BetaWorker.".into(),
                depends_on: vec!["peer_a".into(), "peer_b".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let briefs = Arc::new(Mutex::new(std::collections::BTreeMap::<String, String>::new()));
    struct Capture(Arc<Mutex<std::collections::BTreeMap<String, String>>>);
    #[async_trait]
    impl Harness for Capture {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("x")
                .to_string();
            self.0.lock().unwrap().insert(unit.clone(), task.brief.clone());
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            match unit.as_str() {
                "peer_a" => std::fs::write(task.cwd.join("pkg/a.py"), "class AlphaWorker:\n    def run(self) -> int:\n        return 1\n")?,
                "peer_b" => std::fs::write(task.cwd.join("pkg/b.py"), "class BetaWorker:\n    def run(self) -> int:\n        return 2\n")?,
                _ => std::fs::write(task.cwd.join("pkg/app.py"), "from pkg.a import AlphaWorker\nfrom pkg.b import BetaWorker\n")?,
            }
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(Capture(briefs.clone()));
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    // parallel=1 forces peer_a to merge into `.flow` before peer_b starts, proving peer_b still
    // does not get peer_a pre-injected and is explicitly told not to fish peers!
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let got = briefs.lock().unwrap().clone();
    let b_brief = got.get("peer_b").expect("peer_b brief");
    assert!(b_brief.contains("do NOT query peer units"), "missing anti-fishing guidance:\n{b_brief}");
    assert!(!b_brief.contains("Pre-injected flow context"), "independent wave-1 unit must not receive peer pre-injection:\n{b_brief}");

    let app_brief = got.get("integrator").expect("integrator brief");
    assert!(app_brief.contains("\"op\":\"batch\""), "dependent unit must get batched flow_query hint:\n{app_brief}");
    assert!(app_brief.contains("AlphaWorker"), "dependent unit should still receive built upstream symbols:\n{app_brief}");
}

#[tokio::test]
async fn tok9_warm_planner_session_repairs_and_local_contract_compaction_avoids_replan() {
    // Part A: warm planner session is reused for `ask_repair` via `follow_up` with compact prompt.
    let tmp = seeded("tok9-warm-planner");
    let fresh_planner = Arc::new(Mutex::new(Vec::<String>::new()));
    let warm_repairs = Arc::new(Mutex::new(Vec::<String>::new()));

    struct WarmPlannerSession {
        warm_repairs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl tm_harness::Session for WarmPlannerSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.warm_repairs.lock().unwrap().push(text);
            let fixed = serde_json::json!({
                "kind": "library",
                "summary": "Fixed plan",
                "contracts": [{ "path": "pkg/contract.py", "content": "def api() -> int: ...\n" }],
                "units": [
                    { "id": "core", "owned_glob": "pkg/core.py", "brief": "Implement api.", "context": "", "done": "done" }
                ],
                "estimate": { "tokens": 0, "usd": 0 },
                "dictionary": []
            })
            .to_string();
            let _ = events.send(HarnessEvent::Text { text: fixed }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
        fn session_id(&self) -> Option<&str> {
            Some("planner-warm-1")
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct WarmPlannerHarness {
        fresh_planner: Arc<Mutex<Vec<String>>>,
        warm_repairs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl Harness for WarmPlannerHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            if task.brief.contains("Plan this") || task.brief.contains("Repair this plan") {
                self.fresh_planner.lock().unwrap().push(task.brief.clone());
                // Deliberately invalid: unit `core` has an empty brief so `accept_plan` rejects it.
                let bad = serde_json::json!({
                    "kind": "library",
                    "summary": "Bad plan",
                    "contracts": [{ "path": "pkg/contract.py", "content": "def api() -> int: ...\n" }],
                    "units": [
                        { "id": "core", "owned_glob": "pkg/core.py", "brief": "", "context": "", "done": "done" }
                    ],
                    "estimate": { "tokens": 0, "usd": 0 },
                    "dictionary": []
                })
                .to_string();
                let _ = events.send(HarnessEvent::Text { text: bad }).await;
                let sess: Box<dyn tm_harness::Session> = Box::new(WarmPlannerSession {
                    warm_repairs: self.warm_repairs.clone(),
                });
                (
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                    Some(sess),
                )
            } else {
                let _ = std::fs::create_dir_all(task.cwd.join("pkg"));
                let _ = std::fs::write(task.cwd.join("pkg/core.py"), "def api() -> int:\n    return 1\n");
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
                (
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                    None,
                )
            }
        }
    }

    let h: Arc<dyn Harness> = Arc::new(WarmPlannerHarness {
        fresh_planner: fresh_planner.clone(),
        warm_repairs: warm_repairs.clone(),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = prompt_config(&tmp.0, "Build a small library package.", true);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let fresh = fresh_planner.lock().unwrap().clone();
    assert_eq!(fresh.len(), 1, "planner should start only 1 fresh session and repair warmly");
    assert!(fresh[0].contains("hard 200-line limit per contract"), "must state 200-line contract limit up front:\n{}", fresh[0]);
    assert!(fresh[0].contains("no trailing commas"), "must state strict JSON rules up front:\n{}", fresh[0]);
    let reps = warm_repairs.lock().unwrap().clone();
    assert_eq!(reps.len(), 1, "expected 1 warm follow_up repair");
    assert!(reps[0].contains("empty brief"), "warm repair must state rejection reason:\n{}", reps[0]);
    assert!(!reps[0].contains("The plan:\n{"), "warm repair must not resend full plan JSON:\n{}", reps[0]);

    // Part B: near-miss 220-line contract with docstrings/blank lines is compacted locally with 0 repairs!
    let tmp_c = seeded("tok9-local-compact");
    let planner_calls_c = Arc::new(AtomicUsize::new(0));
    struct NearMissPlanner(Arc<AtomicUsize>);
    #[async_trait]
    impl Harness for NearMissPlanner {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Plan this") || task.brief.contains("Repair this plan") {
                self.0.fetch_add(1, Ordering::SeqCst);
                let mut contract = String::from("# Header\n\nclass Api:\n    \"\"\"Contract doc.\"\"\"\n\n");
                for i in 0..44 {
                    contract.push_str(&format!(
                        "    # Method {i}\n    def m_{i}(self) -> int:\n        \"\"\"Doc {i}.\"\"\"\n        ...\n\n"
                    ));
                }
                assert!(contract.lines().count() > tm_core::CONTRACT_LINES);
                let reply = serde_json::json!({
                    "kind": "library",
                    "summary": "Near miss contract",
                    "contracts": [{ "path": "pkg/contract.py", "content": contract }],
                    "units": [
                        { "id": "core", "owned_glob": "pkg/core.py", "brief": "Implement Api.", "context": "", "done": "done" }
                    ],
                    "estimate": { "tokens": 0, "usd": 0 },
                    "dictionary": []
                })
                .to_string();
                let _ = events.send(HarnessEvent::Text { text: reply }).await;
            } else {
                std::fs::create_dir_all(task.cwd.join("pkg"))?;
                std::fs::write(task.cwd.join("pkg/core.py"), "class ApiImpl: pass\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }
    let hc: Arc<dyn Harness> = Arc::new(NearMissPlanner(planner_calls_c.clone()));
    let harnesses_c = Harnesses { master: hc.clone(), mid: hc.clone(), worker: hc.clone(), reviewer: hc.clone(), verifier: hc };
    let mut cfg_c = prompt_config(&tmp_c.0, "Build a small library package.", true);
    cfg_c.checks = false;
    cfg_c.runtime_checks = false;
    cfg_c.browser = false;
    assert_eq!(drive(cfg_c, harnesses_c).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(planner_calls_c.load(Ordering::SeqCst), 1, "local compaction must avoid any replan/repair call");
    let locked = std::fs::read_to_string(tmp_c.0.join("pkg/contract.py")).unwrap();
    assert!(locked.lines().count() <= tm_core::CONTRACT_LINES);
    assert!(locked.contains("def m_43(self) -> int:"));
}

#[tokio::test]
async fn tok10_worker_mcp_tools_list_prunes_unused_schemas_and_trims_run_code_spec() {
    let run_probe = |tmp: &Tmp, code_mode: bool, offline: bool| {
        let root = tmp.0.clone();
        async move {
            let plan = Plan {
                kind: tm_core::ProjectKind::Library,
                pages: vec![PagePlan {
                    id: "core".into(),
                    owned_glob: "pkg/core.py".into(),
                    brief: "Write pkg/core.py.".into(),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let listed_tools = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
            let captured_brief = Arc::new(Mutex::new(String::new()));
            struct ListProbe {
                tools: Arc<Mutex<Vec<serde_json::Value>>>,
                brief: Arc<Mutex<String>>,
            }
            #[async_trait]
            impl Harness for ListProbe {
                fn id(&self) -> &'static str {
                    "antigravity"
                }
                async fn run(
                    &self,
                    task: WorkerTask,
                    _gate: Arc<dyn PermissionGate>,
                    events: mpsc::Sender<HarnessEvent>,
                ) -> anyhow::Result<RunSummary> {
                    *self.brief.lock().unwrap() = task.brief.clone();
                    if let Some(dict) = task.dictionary.clone() {
                        let tools = tokio::task::spawn_blocking(move || {
                            let resp: serde_json::Value = ureq::post(&dict.url)
                                .set("Authorization", &format!("Bearer {}", dict.bearer_token))
                                .set("Content-Type", "application/json")
                                .send_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
                                .unwrap()
                                .into_json()
                                .unwrap();
                            resp["result"]["tools"].as_array().cloned().unwrap_or_default()
                        })
                        .await?;
                        *self.tools.lock().unwrap() = tools;
                    }
                    std::fs::create_dir_all(task.cwd.join("pkg"))?;
                    std::fs::write(task.cwd.join("pkg/core.py"), "X = 1\n")?;
                    let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
                }
            }
            let h: Arc<dyn Harness> = Arc::new(ListProbe {
                tools: listed_tools.clone(),
                brief: captured_brief.clone(),
            });
            let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
            let mut cfg = config(&root, plan, true, 1);
            cfg.checks = false;
            cfg.runtime_checks = false;
            cfg.code_mode = code_mode;
            cfg.browser = false;
            cfg.offline = offline;
            assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
            (listed_tools.lock().unwrap().clone(), captured_brief.lock().unwrap().clone())
        }
    };

    // 1. Offline stdlib-only greenfield worker: cite/index/search/set_status/docs/advisories/web_fetch all pruned.
    let tmp_stdlib = seeded("tok10-stdlib");
    let (tools_off, brief_off) = run_probe(&tmp_stdlib, false, true).await;
    let names_off: Vec<&str> = tools_off.iter().filter_map(|t| t["name"].as_str()).collect();
    let pruned = ["cite", "index", "search", "set_status", "docs", "advisories", "web_fetch"];
    assert!(names_off.contains(&"flow_query"), "offline stdlib worker must keep flow_query: {names_off:?}");
    for name in pruned {
        assert!(!names_off.contains(&name), "offline stdlib worker must prune {name}: {names_off:?}");
    }
    assert!(!brief_off.contains("for installed package APIs"), "brief should not advertise pruned docs tool");

    // 1b. Online (default) stdlib-only worker: still prunes `docs` and `advisories` while keeping `web_fetch`.
    let tmp_stdlib_online = seeded("tok10-stdlib-online");
    let (tools_online, brief_online) = run_probe(&tmp_stdlib_online, false, false).await;
    let names_online: Vec<&str> = tools_online.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names_online.contains(&"flow_query") && names_online.contains(&"web_fetch"), "{names_online:?}");
    assert!(!names_online.contains(&"docs") && !names_online.contains(&"advisories"), "stdlib online worker must still prune docs/advisories: {names_online:?}");
    assert!(!brief_online.contains("for installed package APIs"), "brief must not advertise pruned docs tool");

    // 2. Project with external npm deps + Code Mode: keeps `docs` and trimmed `run_code`, still prunes dict & set_status.
    let tmp_deps = seeded("tok10-deps");
    std::fs::write(tmp_deps.0.join("package.json"), r#"{"name":"demo","dependencies":{"zod":"^3.0.0"}}"#).unwrap();
    git(&tmp_deps.0, &["add", "."]);
    git(&tmp_deps.0, &["commit", "-q", "-m", "deps"]);
    let has_node = crate::code::CodeTools::new(None).is_some();
    let (tools_deps, _) = run_probe(&tmp_deps, has_node, false).await;
    let names_deps: Vec<&str> = tools_deps.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names_deps.contains(&"docs"), "project with external deps should keep docs: {names_deps:?}");
    assert!(names_deps.contains(&"flow_query"), "{names_deps:?}");
    for pruned in ["cite", "index", "search", "set_status"] {
        assert!(!names_deps.contains(&pruned), "{pruned} must be pruned from worker tools/list: {names_deps:?}");
    }
    if has_node {
        let rc = tools_deps.iter().find(|t| t["name"] == "run_code").expect("run_code schema");
        let spec_len = serde_json::to_string(rc).unwrap().len();
        assert!(spec_len < 1000, "trimmed run_code schema should stay concise (<1000 bytes), got {spec_len} bytes");
    }
}

#[tokio::test]
async fn tok12_dedupes_context_dict_contracts_uses_repo_relative_env_and_shortens_help_and_siblings() {
    let tmp = seeded("tok12-dedupe");
    // Seed a repo-relative venv in `.flow/env.json` and create the directory so it resolves cleanly.
    let rel_venv = ".taskmaster/runs/tok12/venv";
    std::fs::create_dir_all(tmp.0.join(rel_venv).join("bin")).unwrap();
    std::fs::write(tmp.0.join(rel_venv).join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    let rel_facts = tm_flow::EnvFacts {
        runner: "pytest".into(),
        test_cmd: format!("{rel_venv}/bin/python -m pytest -q"),
        venv: Some(rel_venv.into()),
        python: Some(format!("{rel_venv}/bin/python")),
        install_cmd: None,
    };
    tm_flow::write_env(&tmp.0, &rel_facts).unwrap();
    tm_flow::write_env_file(&tmp.0.join(".taskmaster/env.local.json"), &rel_facts).unwrap();
    git(&tmp.0, &["add", ".flow/env.json"]);
    git(&tmp.0, &["commit", "-q", "-m", "env"]);

    // Publish a local dictionary entry whose body duplicates the locked contract verbatim.
    let contract_body = "class StorageProtocol:\n    def get_item_by_key(self, key: str) -> bytes | None: ...\n    def put_item_by_key(self, key: str, value: bytes) -> None: ...\n";
    let dict_store = tm_dictionary::LocalStore::open(tmp.0.join(".taskmaster/dictionary")).unwrap();
    dict_store
        .publish("storage-api", tm_core::EntryKind::ComponentApi, "Storage protocol", contract_body, "python")
        .unwrap();

    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![ContractFile {
            path: "pkg/contract.py".into(),
            content: contract_body.into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "store".into(),
                owned_glob: "pkg/store.py".into(),
                cites: vec!["storage-api".into()],
                brief: "Implement StorageProtocol.".into(),
                context: format!("{contract_body}Unique note: use fsync on flush."),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "pkg/cli.py".into(),
                brief: "Implement CLI.".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let briefs = Arc::new(Mutex::new(std::collections::BTreeMap::<String, String>::new()));
    struct Capture(Arc<Mutex<std::collections::BTreeMap<String, String>>>);
    #[async_trait]
    impl Harness for Capture {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task.brief.split("Build unit `").nth(1).and_then(|s| s.split('`').next()).unwrap_or("x").to_string();
            self.0.lock().unwrap().insert(unit.clone(), task.brief.clone());
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join(format!("pkg/{unit}.py")), "X = 1\n")?;
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(Capture(briefs.clone()));
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 2);
    cfg.run_id = "tok12".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let got = briefs.lock().unwrap().clone();
    let store_brief = got.get("store").unwrap();
    // 1. Contract body appears ONCE (in locked contracts), NOT duplicated in planner context or dict entry!
    assert_eq!(
        store_brief.matches("def get_item_by_key(self, key: str)").count(),
        1,
        "contract method signature should not be repeated in planner context or duplicate dict entry:\n{store_brief}"
    );
    assert!(store_brief.contains("Unique note: use fsync on flush."), "unique planner note must be preserved");
    assert!(store_brief.contains("Dictionary `storage-api`"));
    // 2. Repo-relative env hint without repeating the absolute project root path.
    let (prefix, _) = store_brief.split_once("--- Your task ---").unwrap();
    assert!(prefix.contains(".taskmaster/runs/tok12/venv/bin/python -m pytest -q"), "{prefix}");
    assert!(!prefix.contains(&tmp.0.display().to_string()), "env hint should stay repo-relative:\n{prefix}");
    // 3. Compact sibling list and shorter graph help.
    assert!(store_brief.contains("Other units (do not edit their files): `cli` (`pkg/cli.py`)."), "{store_brief}");
    assert!(!store_brief.contains("Other parallel workers in this run:"));
    assert!(prefix.contains("\nCode graph:"));
}

#[tokio::test]
async fn tok13_brownfield_planner_gets_flow_summary_without_file_reads_and_workers_get_anti_double_read_preinjection() {
    use tm_harness::{Decision, PermissionGate, PermissionRequest, ToolKind};

    let tmp = seeded("tok13-brownfield");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(
        tmp.0.join("pkg/codec.py"),
        "def encode_row(row: dict) -> bytes:\n    return str(row).encode()\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("pkg/store.py"),
        "from pkg.codec import encode_row\n\nclass StoreEngine:\n    def persist_row(self, row: dict) -> bytes:\n        return encode_row(row)\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("pkg/api.py"),
        "from pkg.store import StoreEngine\n\ndef handle_insert(engine: StoreEngine, row: dict) -> bytes:\n    return engine.persist_row(row)\n",
    )
    .unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "brownfield baseline"]);

    let planner_briefs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let planner_read_denied: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let planner_dict_allowed: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let planner_code_mode: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let worker_briefs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    struct BrownfieldHarness {
        planner_briefs: Arc<Mutex<Vec<String>>>,
        planner_read_denied: Arc<Mutex<Vec<bool>>>,
        planner_dict_allowed: Arc<Mutex<Vec<bool>>>,
        planner_code_mode: Arc<Mutex<Vec<bool>>>,
        worker_briefs: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl Harness for BrownfieldHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Plan this") {
                self.planner_briefs.lock().unwrap().push(task.brief.clone());
                self.planner_code_mode.lock().unwrap().push(task.code_mode);
                let repo_read = PermissionRequest {
                    tool: "read_file".into(),
                    kind: ToolKind::Read,
                    paths: vec![task.cwd.join("pkg/store.py")],
                    command: None,
                    url: None,
                };
                let dict_call = PermissionRequest {
                    tool: "mcp__dictionary__flow_query".into(),
                    kind: ToolKind::Dictionary,
                    paths: vec![],
                    command: None,
                    url: None,
                };
                self.planner_read_denied
                    .lock()
                    .unwrap()
                    .push(gate.decide(&repo_read) == Decision::Deny);
                self.planner_dict_allowed
                    .lock()
                    .unwrap()
                    .push(gate.decide(&dict_call) == Decision::Allow);
                let plan_json = serde_json::json!({
                    "summary": "Validate empty rows in StoreEngine.persist_row and update encode_row",
                    "kind": "library",
                    "contracts": [],
                    "units": [
                        {
                            "id": "store",
                            "owned_glob": "pkg/store.py",
                            "brief": "Update StoreEngine.persist_row to reject empty rows.",
                            "context": "",
                            "done": "StoreEngine.persist_row validates non-empty rows"
                        }
                    ],
                    "dictionary": []
                })
                .to_string();
                let _ = events.send(HarnessEvent::Text { text: plan_json }).await;
            } else {
                self.worker_briefs.lock().unwrap().push(task.brief.clone());
                std::fs::write(
                    task.cwd.join("pkg/store.py"),
                    "from pkg.codec import encode_row\n\nclass StoreEngine:\n    def persist_row(self, row: dict) -> bytes:\n        if not row:\n            raise ValueError('empty')\n        return encode_row(row)\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:store\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(BrownfieldHarness {
        planner_briefs: planner_briefs.clone(),
        planner_read_denied: planner_read_denied.clone(),
        planner_dict_allowed: planner_dict_allowed.clone(),
        planner_code_mode: planner_code_mode.clone(),
        worker_briefs: worker_briefs.clone(),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = Config::new(&tmp.0);
    cfg.run_id = "tok13".into();
    cfg.prompt = Some(
        "Update StoreEngine.persist_row in pkg/store.py to validate empty rows and add multi-module error handling across storage and codec."
            .into(),
    );
    cfg.yes = true;
    cfg.parallel = 2;
    cfg.timeout = Duration::from_secs(30);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = true;
    cfg.fast_path = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    // 1. Planner received `.flow` repo summary + touched-symbol map instead of file-reading tools.
    let pbriefs = planner_briefs.lock().unwrap();
    assert_eq!(pbriefs.len(), 1, "expected 1 planner call");
    let pbrief = &pbriefs[0];
    assert!(pbrief.contains("## Repository summary (.flow)"), "{pbrief}");
    assert!(pbrief.contains("Touched / prompt-matched symbols"), "{pbrief}");
    assert!(pbrief.contains("py:pkg/store.py#StoreEngine.persist_row"), "{pbrief}");
    assert!(pbrief.contains("Modules & symbols:"), "{pbrief}");
    assert!(pbrief.contains("without reading repo files"), "{pbrief}");
    assert_eq!(*planner_code_mode.lock().unwrap(), vec![false], "brownfield planner with .flow summary must not get read-only Code Mode file tools");
    assert_eq!(*planner_read_denied.lock().unwrap(), vec![true], "brownfield planner WorktreeGate must deny repo read_file calls");
    assert_eq!(*planner_dict_allowed.lock().unwrap(), vec![true], "brownfield planner keeps dictionary/flow_query access");

    // 2. Worker received pre-injected target symbol metadata + source AND anti-double-read rule.
    let wbriefs = worker_briefs.lock().unwrap();
    assert_eq!(wbriefs.len(), 1, "expected 1 worker call");
    let wbrief = &wbriefs[0];
    assert!(wbrief.contains("## Pre-injected flow context (existing code)"), "{wbrief}");
    assert!(wbrief.contains("py:pkg/store.py#StoreEngine.persist_row"), "{wbrief}");
    assert!(wbrief.contains("### Target symbol source"), "{wbrief}");
    assert!(wbrief.contains("return encode_row(row)"), "{wbrief}");
    assert!(wbrief.contains("Anti-double-read rule:") && wbrief.contains("do NOT call `read_file`"), "{wbrief}");
}

#[tokio::test]
async fn fix_n8_run_code_error_triggers_automatic_warm_followup_turn() {
    let tmp = seeded("n8-run-code-followup");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/storage.py"), "def old():\n    return 1\n").unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "baseline"]);

    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        summary: "Add add_column to storage.py".into(),
        pages: vec![PagePlan {
            id: "storage-facade".into(),
            owned_glob: "pkg/storage.py".into(),
            brief: "Implement add_column in pkg/storage.py".into(),
            done: "add_column exists".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let followups: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    struct WarmCodeErrSession {
        cwd: PathBuf,
        followups: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl tm_harness::Session for WarmCodeErrSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.followups.lock().unwrap().push(text);
            std::fs::write(
                self.cwd.join("pkg/storage.py"),
                "def old():\n    return 1\n\ndef add_column():\n    return True\n",
            )?;
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:storage-facade\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct CodeErrHarness {
        followups: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl Harness for CodeErrHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            unreachable!("run_kept is used for keep=true workers")
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            // Simulate storage-facade ending right after an aborted run_code call with no edits landed.
            let _ = events
                .send(HarnessEvent::ToolCall {
                    id: "rc1".into(),
                    name: "mcp_dictionary_run_code".into(),
                    input: serde_json::json!({ "code": "edit('pkg/storage.py', {})" }),
                })
                .await;
            let _ = events
                .send(HarnessEvent::ToolResult {
                    id: "rc1".into(),
                    text: "run_code script aborted before finishing (the script stopped before it finished).".into(),
                    diff: None,
                })
                .await;
            let _ = events.send(HarnessEvent::Text { text: "stopped".into() }).await;
            let sess: Box<dyn tm_harness::Session> = Box::new(WarmCodeErrSession {
                cwd: task.cwd,
                followups: self.followups.clone(),
            });
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(2) }),
                Some(sess),
            )
        }
    }

    let h: Arc<dyn Harness> = Arc::new(CodeErrHarness { followups: followups.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n8-fix1".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = true;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let fups = followups.lock().unwrap().clone();
    assert_eq!(fups.len(), 1, "expected 1 automatic warm follow-up turn after run_code error: {fups:?}");
    assert!(
        fups[0].contains("mcp_dictionary_run_code") && fups[0].contains("errored before completing"),
        "follow-up must explain run_code error and instruct retry:\n{}",
        fups[0]
    );
    assert!(
        read(&tmp.0.join("pkg/storage.py")).contains("def add_column"),
        "warm follow-up must land the edit into the branch"
    );
}

#[tokio::test]
async fn fix_n8_refused_native_run_command_in_code_mode_triggers_actionable_followup_instead_of_silent_pass() {
    let tmp = seeded("n8-code-mode-refusal");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::write(tmp.0.join("pkg/storage.py"), "def old():\n    return 1\n").unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "baseline"]);

    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        summary: "Add add_column to storage.py".into(),
        pages: vec![PagePlan {
            id: "storage-facade".into(),
            owned_glob: "pkg/storage.py".into(),
            brief: "Implement add_column in pkg/storage.py".into(),
            done: "add_column exists".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    // Case 1: worker hits native `run_command (use run_code)` refusal and stops -> daemon sends
    // actionable warm follow-up pointing to `mcp_dictionary_run_code` + `return await test()` ->
    // worker applies its edit on the follow-up turn and unit passes.
    let followups: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    struct WarmRefusalSession {
        cwd: PathBuf,
        followups: Arc<Mutex<Vec<String>>>,
        apply_fix: bool,
    }
    #[async_trait]
    impl tm_harness::Session for WarmRefusalSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.followups.lock().unwrap().push(text);
            if self.apply_fix {
                std::fs::write(
                    self.cwd.join("pkg/storage.py"),
                    "def old():\n    return 1\n\ndef add_column():\n    return True\n",
                )?;
            } else {
                let _ = events
                    .send(HarnessEvent::PermissionDecided {
                        tool: "run_command (use run_code)".into(),
                        allowed: false,
                    })
                    .await;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:storage-facade\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct RefusalHarness {
        followups: Arc<Mutex<Vec<String>>>,
        apply_fix: bool,
        calls: Mutex<usize>,
    }
    #[async_trait]
    impl Harness for RefusalHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            _events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            unreachable!("run_kept is used")
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            *self.calls.lock().unwrap() += 1;
            let _ = events
                .send(HarnessEvent::PermissionDecided {
                    tool: "run_command (use run_code)".into(),
                    allowed: false,
                })
                .await;
            let _ = events.send(HarnessEvent::Text { text: "stopping after denial".into() }).await;
            let sess: Box<dyn tm_harness::Session> = Box::new(WarmRefusalSession {
                cwd: task.cwd,
                followups: self.followups.clone(),
                apply_fix: self.apply_fix,
            });
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                Some(sess),
            )
        }
    }

    let h: Arc<dyn Harness> = Arc::new(RefusalHarness {
        followups: followups.clone(),
        apply_fix: true,
        calls: Mutex::new(0),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan.clone(), true, 1);
    cfg.run_id = "n8-fix2".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = true;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let fups = followups.lock().unwrap().clone();
    assert_eq!(fups.len(), 1, "expected 1 Code Mode refusal follow-up: {fups:?}");
    assert!(
        fups[0].contains("mcp_dictionary_run_code") && fups[0].contains("return await test()") && fups[0].contains("NOT a user refusal"),
        "follow-up must point directly to run_code + test():\n{}",
        fups[0]
    );
    assert!(read(&tmp.0.join("pkg/storage.py")).contains("def add_column"));

    // Case 2: if a worker STILL changes nothing after a `(use run_code)` refusal, judge_inner must
    // NOT count it as done silently; it must fail the unit and retry with the redirect guidance.
    let tmp2 = seeded("n8-code-mode-refusal-noop");
    std::fs::create_dir_all(tmp2.0.join("pkg")).unwrap();
    std::fs::write(tmp2.0.join("pkg/storage.py"), "def old():\n    return 1\n").unwrap();
    git_out(&tmp2.0, &["add", "."]);
    git_out(&tmp2.0, &["commit", "-m", "baseline"]);
    let fups2: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let h2 = Arc::new(RefusalHarness {
        followups: fups2.clone(),
        apply_fix: false,
        calls: Mutex::new(0),
    });
    let h2_dyn: Arc<dyn Harness> = h2.clone();
    let harnesses2 = Harnesses {
        master: h2_dyn.clone(),
        mid: h2_dyn.clone(),
        worker: h2_dyn.clone(),
        reviewer: h2_dyn.clone(),
        verifier: h2_dyn,
    };
    let mut cfg2 = config(&tmp2.0, plan, true, 1);
    cfg2.run_id = "n8-fix2-noop".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = true;
    cfg2.browser = false;
    assert_eq!(
        drive(cfg2, harnesses2).await.unwrap(),
        Outcome::Finished { ok: false },
        "no-change unit after (use run_code) refusal must fail rather than silently pass"
    );
    let fups2 = fups2.lock().unwrap().clone();
    assert!(
        fups2.len() >= 2 && fups2.iter().any(|m| m.contains("mcp_dictionary_run_code")),
        "must retry with actionable run_code redirect instead of silently passing: {fups2:?}"
    );
}

#[tokio::test]
async fn fix_n8_no_change_brownfield_unit_is_checked_and_sent_back_for_repair() {
    // Case 1: Brownfield unit with pre-existing owned files and failing acceptance/unit tests.
    // Attempt 1 changes nothing -> check_no_change_unit runs tests, sees failure, and sends the
    // unit back for repair instead of counting it as done; Attempt 2 implements the fix and passes.
    let tmp = seeded("n8-noop-brownfield-tests");
    std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(tmp.0.join("pkg/__init__.py"), "").unwrap();
    std::fs::write(tmp.0.join("pkg/storage.py"), "class Store:\n    pass\n").unwrap();
    std::fs::write(
        tmp.0.join("tests/test_storage.py"),
        "from pkg.storage import Store\n\ndef test_has_add_column():\n    assert hasattr(Store, 'add_column')\n",
    )
    .unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "brownfield baseline"]);

    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        summary: "Add add_column to Store".into(),
        pages: vec![PagePlan {
            id: "storage-facade".into(),
            owned_glob: "{pkg/storage.py,tests/test_storage.py}".into(),
            brief: "Implement Store.add_column in pkg/storage.py.".into(),
            done: "pytest passes with Store.add_column implemented".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct NoopThenFixHarness {
        attempts: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for NoopThenFixHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let n = {
                let mut log = self.attempts.lock().unwrap();
                log.push(task.brief.clone());
                log.len()
            };
            if n >= 2 {
                std::fs::write(
                    task.cwd.join("pkg/storage.py"),
                    "class Store:\n    def add_column(self, name: str) -> None:\n        pass\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:storage-facade\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h = Arc::new(NoopThenFixHarness { attempts: Mutex::new(Vec::new()) });
    let h_dyn: Arc<dyn Harness> = h.clone();
    let harnesses = Harnesses {
        master: h_dyn.clone(),
        mid: h_dyn.clone(),
        worker: h_dyn.clone(),
        reviewer: h_dyn.clone(),
        verifier: h_dyn,
    };
    let mut cfg = config(&tmp.0, plan.clone(), true, 1);
    cfg.run_id = "n8-fix3-tests".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let attempts = h.attempts.lock().unwrap().clone();
    assert_eq!(attempts.len(), 2, "must reject attempt 1 no-op and repair on attempt 2: {attempts:?}");
    assert!(
        attempts[1].contains("changed none of your owned files") && attempts[1].contains("test_has_add_column"),
        "repair brief must include the failing test check:\n{}",
        attempts[1]
    );
    assert!(read(&tmp.0.join("pkg/storage.py")).contains("def add_column"));

    // Case 2: Even with runtime_checks disabled, a brownfield initial build whose task clearly
    // requires implementing changes must NOT be accepted with 0 edits.
    let tmp2 = seeded("n8-noop-brownfield-brief");
    std::fs::create_dir_all(tmp2.0.join("pkg")).unwrap();
    std::fs::write(tmp2.0.join("pkg/storage.py"), "class Store:\n    pass\n").unwrap();
    git_out(&tmp2.0, &["add", "."]);
    git_out(&tmp2.0, &["commit", "-m", "brownfield baseline"]);

    let h2 = Arc::new(NoopThenFixHarness { attempts: Mutex::new(Vec::new()) });
    let h2_dyn: Arc<dyn Harness> = h2.clone();
    let harnesses2 = Harnesses {
        master: h2_dyn.clone(),
        mid: h2_dyn.clone(),
        worker: h2_dyn.clone(),
        reviewer: h2_dyn.clone(),
        verifier: h2_dyn,
    };
    let mut cfg2 = config(&tmp2.0, plan, true, 1);
    cfg2.run_id = "n8-fix3-brief".into();
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.browser = false;

    assert_eq!(drive(cfg2, harnesses2).await.unwrap(), Outcome::Finished { ok: true });
    let attempts2 = h2.attempts.lock().unwrap().clone();
    assert_eq!(attempts2.len(), 2, "brownfield no-op requiring changes must be sent back: {attempts2:?}");
    assert!(
        attempts2[1].contains("requires implementing changes"),
        "repair brief must explain why no-op was rejected:\n{}",
        attempts2[1]
    );
    assert!(read(&tmp2.0.join("pkg/storage.py")).contains("def add_column"));
}

#[tokio::test]
async fn fix_n8_subprocess_locked_contract_test_failure_triggers_normal_repair_cycle() {
    // Reproduces the n8 failure mode: a locked acceptance contract test invokes the CLI via
    // `subprocess.run([sys.executable, "-m", "tinydb", ...])` with NO static `import tinydb`.
    // When final verify fails on that locked contract test, Taskmaster must route the failure
    // through `units_reached` into the normal unit repair cycle (NOT abort immediately via
    // `repair_shared` refusal with 0 repairs), while keeping the locked contract test untouched.
    let tmp = seeded("n8-verify-repair");
    std::fs::create_dir_all(tmp.0.join("tinydb")).unwrap();
    std::fs::write(
        tmp.0.join("tinydb/__main__.py"),
        "import sys\nfrom tinydb import run_cli\nsys.exit(run_cli(sys.argv[1:]))\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("tinydb/__init__.py"),
        "from tinydb.storage import add_column\n\ndef run_cli(args):\n    print(add_column(args[0] if args else ''))\n    return 0\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("tinydb/storage.py"),
        "def add_column(col: str) -> str:\n    return f'old:{col}'\n",
    )
    .unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "baseline cli"]);

    let contract_test = r#"import subprocess, sys

def test_cli_add_column():
    res = subprocess.run(
        [sys.executable, "-m", "tinydb", "tag"],
        text=True,
        capture_output=True,
        check=False,
    )
    assert res.returncode == 0, res.stderr
    assert res.stdout.strip() == "added:tag", res.stdout
"#;
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Implement add_column CLI support".into(),
        contracts: vec![ContractFile {
            path: "tests/test_acceptance_contract.py".into(),
            content: contract_test.into(),
            phase: 0,
        }],
        pages: vec![PagePlan {
            id: "storage-facade".into(),
            owned_glob: "{tinydb/storage.py,tinydb/__init__.py}".into(),
            brief: "Implement add_column returning 'added:<col>' in tinydb/storage.py.".into(),
            done: "CLI prints added:tag".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct BuggyThenFixedHarness {
        briefs: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for BuggyThenFixedHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let n = {
                let mut log = self.briefs.lock().unwrap();
                log.push(task.brief.clone());
                log.len()
            };
            if n == 1 {
                // Attempt 1 writes a buggy implementation so unit build merges and reaches final verify.
                std::fs::write(
                    task.cwd.join("tinydb/storage.py"),
                    "def add_column(col: str) -> str:\n    return f'broken:{col}'\n",
                )?;
            } else {
                // Repair triggered by failed final verify fixes the bug!
                std::fs::write(
                    task.cwd.join("tinydb/storage.py"),
                    "def add_column(col: str) -> str:\n    return f'added:{col}'\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:storage-facade\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h = Arc::new(BuggyThenFixedHarness { briefs: Mutex::new(Vec::new()) });
    let h_dyn: Arc<dyn Harness> = h.clone();
    let harnesses = Harnesses {
        master: h_dyn.clone(),
        mid: h_dyn.clone(),
        worker: h_dyn.clone(),
        reviewer: h_dyn.clone(),
        verifier: h_dyn,
    };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n8-fix4".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(
        drive(cfg, harnesses).await.unwrap(),
        Outcome::Finished { ok: true },
        "failed subprocess locked contract test must trigger normal worker repair cycle and succeed"
    );
    let briefs = h.briefs.lock().unwrap().clone();
    assert_eq!(briefs.len(), 2, "expected initial build + 1 repair turn after verify failure: {briefs:?}");
    assert!(
        briefs[1].contains("test_cli_add_column") && briefs[1].contains("tests/test_acceptance_contract.py"),
        "repair brief must include the failing acceptance contract test output:\n{}",
        briefs[1]
    );
    assert_eq!(
        read(&tmp.0.join("tests/test_acceptance_contract.py")),
        contract_test,
        "locked contract test must stay unmodified"
    );
}

#[tokio::test]
async fn fix_n8_logs_model_requested_and_model_used_in_ledger_and_agents_jsonl() {
    let tmp = seeded("n8-model-logging");
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        pages: vec![
            PagePlan {
                id: "easy_u".into(),
                owned_glob: "pkg/easy.py".into(),
                brief: "Easy module.".into(),
                difficulty: Some("easy".into()),
                ..Default::default()
            },
            PagePlan {
                id: "norm_u".into(),
                owned_glob: "pkg/norm.py".into(),
                brief: "Normal module.".into(),
                difficulty: Some("normal".into()),
                ..Default::default()
            },
            PagePlan {
                id: "fallback_u".into(),
                owned_glob: "pkg/fallback.py".into(),
                brief: "Fallback module.".into(),
                difficulty: Some("normal".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct WarmModelSession {
        cwd: PathBuf,
        model_used: String,
    }
    #[async_trait]
    impl tm_harness::Session for WarmModelSession {
        async fn follow_up(
            &mut self,
            _text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            let _ = std::fs::remove_file(self.cwd.join("pkg/unowned.py"));
            std::fs::create_dir_all(self.cwd.join("pkg"))?;
            std::fs::write(self.cwd.join("pkg/easy.py"), "EASY = 1\n")?;
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:easy_u\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
        fn session_id(&self) -> Option<&str> {
            Some("sess-easy-warm")
        }
        fn model_used(&self) -> Option<&str> {
            Some(&self.model_used)
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct ModelLoggingFake {
        fail_easy_once: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Harness for ModelLoggingFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("other")
                .to_string();
            let requested = task.model.clone();
            let catalog = vec![
                "gemini-4-hydrogen-low".to_string(),
                "gemini-4-hydrogen-medium".to_string(),
                "gemini-4-hydrogen-high".to_string(),
            ];
            let used = if unit == "fallback_u" {
                // Simulate live server rejecting `-medium` and falling back to requested `-high`.
                requested.clone().unwrap_or_else(|| "gemini-4-hydrogen-high".into())
            } else if let Some(req) = requested.as_deref() {
                tm_harness::acp::resolve_antigravity_model(req, task.effort.as_deref(), &catalog)
            } else {
                "gemini-4-hydrogen-high".into()
            };
            let _ = events.send(HarnessEvent::SessionStarted { session_id: format!("sess-{unit}") }).await;
            let _ = events
                .send(HarnessEvent::ModelSelected { requested: requested.clone(), used: used.clone() })
                .await;
            if let Err(err) = std::fs::create_dir_all(task.cwd.join("pkg")) {
                return (Err(err.into()), None);
            }
            let mut kept: Option<Box<dyn tm_harness::Session>> = None;
            let write_res = match unit.as_str() {
                "easy_u" => {
                    if self.fail_easy_once.swap(false, Ordering::SeqCst) {
                        kept = Some(Box::new(WarmModelSession { cwd: task.cwd.clone(), model_used: used.clone() }));
                        // Write outside owned_glob on turn 1 to force a warm follow_up turn on the same session.
                        std::fs::write(task.cwd.join("pkg/unowned.py"), "BAD = 1\n")
                    } else {
                        std::fs::write(task.cwd.join("pkg/easy.py"), "EASY = 1\n")
                    }
                }
                "norm_u" => std::fs::write(task.cwd.join("pkg/norm.py"), "NORM = 1\n"),
                "fallback_u" => std::fs::write(task.cwd.join("pkg/fallback.py"), "FB = 1\n"),
                _ => Ok(()),
            };
            if let Err(err) = write_res {
                return (Err(err.into()), None);
            }
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                kept,
            )
        }
    }

    let h: Arc<dyn Harness> = Arc::new(ModelLoggingFake {
        fail_easy_once: std::sync::atomic::AtomicBool::new(true),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n8-fix5".into();
    cfg.models.worker = Some("gemini-4-hydrogen-high".into());
    cfg.models.mid = Some("gemini-4-hydrogen-high".into());
    cfg.models.master = Some("gemini-4-hydrogen-high".into());
    cfg.effort_routing = true;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });

    let run_dir = tmp.0.join(".taskmaster/runs/n8-fix5");
    let ledger: Vec<tm_core::LedgerEntry> = read(&run_dir.join("ledger.jsonl"))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let by_page = |page: &str| -> Vec<&tm_core::LedgerEntry> {
        ledger.iter().filter(|e| e.page.as_deref() == Some(page)).collect()
    };

    let easy_rows = by_page("easy_u");
    assert_eq!(easy_rows.len(), 2, "expected initial build + warm follow-up for easy_u: {easy_rows:#?}");
    for row in &easy_rows {
        assert_eq!(row.model_requested.as_deref(), Some("gemini-4-hydrogen-high"));
        assert_eq!(row.model_used.as_deref(), Some("gemini-4-hydrogen-low"));
        assert_eq!(row.model.as_deref(), Some("gemini-4-hydrogen-low"));
    }

    let norm_rows = by_page("norm_u");
    assert_eq!(norm_rows.len(), 1);
    assert_eq!(norm_rows[0].model_requested.as_deref(), Some("gemini-4-hydrogen-high"));
    assert_eq!(norm_rows[0].model_used.as_deref(), Some("gemini-4-hydrogen-medium"));
    assert_eq!(norm_rows[0].model.as_deref(), Some("gemini-4-hydrogen-medium"));

    let fb_rows = by_page("fallback_u");
    assert_eq!(fb_rows.len(), 1);
    assert_eq!(fb_rows[0].model_requested.as_deref(), Some("gemini-4-hydrogen-high"));
    assert_eq!(fb_rows[0].model_used.as_deref(), Some("gemini-4-hydrogen-high"));
    assert_eq!(fb_rows[0].model.as_deref(), Some("gemini-4-hydrogen-high"));

    let agents: Vec<serde_json::Value> = read(&run_dir.join("agents.jsonl"))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ends_for = |agent_id: &str| -> Vec<&serde_json::Value> {
        agents
            .iter()
            .filter(|e| e["kind"] == "end" && e["agent"]["id"] == agent_id)
            .collect()
    };
    let starts_for = |agent_id: &str| -> Vec<&serde_json::Value> {
        agents
            .iter()
            .filter(|e| e["kind"] == "start" && e["agent"]["id"] == agent_id)
            .collect()
    };
    let models_for = |agent_id: &str| -> Vec<&serde_json::Value> {
        agents
            .iter()
            .filter(|e| e["kind"] == "model" && e["agent"]["id"] == agent_id)
            .collect()
    };

    // easy_u: initial start has model_requested + effort; warm follow_up start also carries model_used;
    // model event and both end events confirm gemini-4-hydrogen-low.
    let easy_starts = starts_for("unit:easy_u");
    assert_eq!(easy_starts.len(), 2, "{easy_starts:#?}");
    assert_eq!(easy_starts[0]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(easy_starts[0]["effort"], "low");
    assert_eq!(easy_starts[1]["follow_up"], true);
    assert_eq!(easy_starts[1]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(easy_starts[1]["model_used"], "gemini-4-hydrogen-low");
    let easy_models = models_for("unit:easy_u");
    assert_eq!(easy_models.len(), 1);
    assert_eq!(easy_models[0]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(easy_models[0]["model_used"], "gemini-4-hydrogen-low");
    let easy_ends = ends_for("unit:easy_u");
    assert_eq!(easy_ends.len(), 2);
    assert!(easy_ends.iter().all(|e| {
        e["model_requested"] == "gemini-4-hydrogen-high" && e["model_used"] == "gemini-4-hydrogen-low"
    }), "{easy_ends:#?}");

    // norm_u: start has model_requested + effort="medium"; model + end confirm gemini-4-hydrogen-medium.
    let norm_starts = starts_for("unit:norm_u");
    assert_eq!(norm_starts[0]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(norm_starts[0]["effort"], "medium");
    let norm_ends = ends_for("unit:norm_u");
    assert_eq!(norm_ends[0]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(norm_ends[0]["model_used"], "gemini-4-hydrogen-medium");

    // fallback_u: start requested high with effort="medium"; end confirms fallback gemini-4-hydrogen-high.
    let fb_ends = ends_for("unit:fallback_u");
    assert_eq!(fb_ends[0]["model_requested"], "gemini-4-hydrogen-high");
    assert_eq!(fb_ends[0]["model_used"], "gemini-4-hydrogen-high");
}

#[tokio::test]
async fn fix_n9_per_unit_acceptance_test_runs_when_unit_finishes_and_repairs_immediately() {
    let tmp = seeded("n9-per-unit-acceptance");
    let core_contract = concat!(
        "from mdtodo.storage import render_markdown\n\n",
        "def test_storage_header():\n",
        "    out = render_markdown(4)\n",
        "    assert out == '# Todo\\n<!-- next-id: 4 -->\\n'\n",
    );
    let cli_contract = concat!(
        "import subprocess, sys\n\n",
        "def test_cli_outputs_header():\n",
        "    r = subprocess.run([sys.executable, '-m', 'mdtodo'], capture_output=True, text=True)\n",
        "    assert r.returncode == 0\n",
        "    assert '<!-- next-id: 4 -->' in r.stdout\n",
    );
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile { path: "tests/test_core_contract.py".into(), content: core_contract.into(), phase: 0 },
            ContractFile { path: "tests/test_acceptance_contract.py".into(), content: cli_contract.into(), phase: 0 },
        ],
        pages: vec![
            PagePlan {
                id: "core".into(),
                owned_glob: "{mdtodo/__init__.py,mdtodo/storage.py}".into(),
                brief: "Implement mdtodo/storage.py render_markdown.".into(),
                done: "render_markdown matches contract.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "mdtodo/__main__.py".into(),
                brief: "Implement mdtodo/__main__.py printing render_markdown(4).".into(),
                done: "CLI prints rendered markdown.".into(),
                depends_on: vec!["core".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    // Track exact build/repair sequence: `core` must be repaired BEFORE `cli` ever starts,
    // proving `tests/test_core_contract.py` ran right when `core` finished (not at final verify),
    // while `tests/test_acceptance_contract.py` waited for `cli` and did not falsely fail `core`.
    struct OrderFake {
        sequence: Arc<Mutex<Vec<String>>>,
        core_attempts: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for OrderFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("other")
                .to_string();
            let is_repair = task.brief.contains("Checks failed last time");
            self.sequence
                .lock()
                .unwrap()
                .push(format!("{unit}:{}", if is_repair { "repair" } else { "build" }));
            std::fs::create_dir_all(task.cwd.join("mdtodo"))?;
            if unit == "core" {
                std::fs::write(task.cwd.join("mdtodo/__init__.py"), "")?;
                let attempt = self.core_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt == 1 {
                    // Missing `<!-- next-id: N -->` header on attempt 1!
                    std::fs::write(
                        task.cwd.join("mdtodo/storage.py"),
                        "def render_markdown(n: int) -> str:\n    return '# Todo\\n'\n",
                    )?;
                } else {
                    assert!(
                        task.brief.contains("test_core_contract.py") && task.brief.contains("next-id"),
                        "per-unit acceptance repair brief must include exact failure:\n{}",
                        task.brief
                    );
                    std::fs::write(
                        task.cwd.join("mdtodo/storage.py"),
                        "def render_markdown(n: int) -> str:\n    return f'# Todo\\n<!-- next-id: {n} -->\\n'\n",
                    )?;
                }
            } else if unit == "cli" {
                std::fs::write(
                    task.cwd.join("mdtodo/__main__.py"),
                    "from mdtodo.storage import render_markdown\nprint(render_markdown(4), end='')\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let sequence = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(OrderFake {
        sequence: sequence.clone(),
        core_attempts: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n9-fix1".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let seq = sequence.lock().unwrap().clone();
    assert_eq!(
        seq,
        vec!["core:build", "core:repair", "cli:build"],
        "core must fail its per-unit acceptance contract test and repair immediately before cli runs"
    );
}

#[tokio::test]
async fn fix_n9_noop_repair_reprompts_same_warm_session_and_rejects_failing_greenfield_noop() {
    // Greenfield 2-unit project mirroring tb15-mdtodo-tmhcode:
    // - `core` owns mdtodo/storage.py (writes buggy header on build).
    // - `cli` owns mdtodo/__main__.py (builds fine; triggers acceptance failure on `<!-- next-id: 4 -->`).
    // - On `cli`'s warm repair turn 1, the warm session changes NOTHING (no-op repair!).
    //   Instead of counting it as done or dropping the session, Taskmaster must IMMEDIATELY
    //   re-prompt the SAME warm session with the concrete failure output, and on that follow-up
    //   the session fixes the bug and the run finishes cleanly!
    let tmp = seeded("n9-noop-repair");
    let contract = concat!(
        "import subprocess, sys\n\n",
        "def test_storage_format():\n",
        "    r = subprocess.run([sys.executable, '-m', 'mdtodo'], capture_output=True, text=True)\n",
        "    assert r.returncode == 0\n",
        "    assert r.stdout == '# Todo\\n<!-- next-id: 4 -->\\n'\n",
    );
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![ContractFile {
            path: "tests/test_acceptance_contract.py".into(),
            content: contract.into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan {
                id: "core".into(),
                owned_glob: "{mdtodo/__init__.py,mdtodo/storage.py}".into(),
                brief: "Implement mdtodo/storage.py.".into(),
                done: "storage ready.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "mdtodo/__main__.py".into(),
                brief: "Implement mdtodo/__main__.py.".into(),
                done: "CLI passes acceptance contract.".into(),
                depends_on: vec!["core".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    struct WarmNoopThenFixSession {
        cwd: PathBuf,
        followups: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait]
    impl tm_harness::Session for WarmNoopThenFixSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            let n = {
                let mut log = self.followups.lock().unwrap();
                log.push(text.clone());
                log.len()
            };
            if n == 1 {
                // First repair turn: agent changes NOTHING (mirrors tb15-mdtodo-tmhcode cli repair #1)!
                let _ = events.send(HarnessEvent::Text { text: "Looks fine.\nRELEASE unit:cli\n".into() }).await;
            } else {
                // Automatic no-op repair follow-up on the SAME warm session: receives concrete failure
                // output and writes the real fix!
                std::fs::write(
                    self.cwd.join("mdtodo/__main__.py"),
                    "print('# Todo\\n<!-- next-id: 4 -->\\n', end='')\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "Fixed header.\nRELEASE unit:cli\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
        fn session_id(&self) -> Option<&str> {
            Some("sess-cli-warm")
        }
        async fn close(self: Box<Self>) -> tm_harness::Freed {
            tm_harness::Freed::default()
        }
    }

    struct NoopRepairFake {
        cli_followups: Arc<Mutex<Vec<String>>>,
        cli_cold_calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for NoopRepairFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn tm_harness::Session>>) {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("other")
                .to_string();
            let _ = std::fs::create_dir_all(task.cwd.join("mdtodo"));
            if unit == "core" {
                let _ = std::fs::write(task.cwd.join("mdtodo/__init__.py"), "");
                let _ = std::fs::write(task.cwd.join("mdtodo/storage.py"), "HEADER = '# Todo\\n'\n");
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
                return (
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                    None,
                );
            }
            self.cli_cold_calls.fetch_add(1, Ordering::SeqCst);
            // Initial build omits `<!-- next-id: 4 -->` header!
            let _ = std::fs::write(
                task.cwd.join("mdtodo/__main__.py"),
                "from mdtodo.storage import HEADER\nprint(HEADER, end='')\n",
            );
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:cli\n".into() }).await;
            let sess: Box<dyn tm_harness::Session> = Box::new(WarmNoopThenFixSession {
                cwd: task.cwd.clone(),
                followups: self.cli_followups.clone(),
            });
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) }),
                Some(sess),
            )
        }
    }

    let cli_followups = Arc::new(Mutex::new(Vec::new()));
    let fake = Arc::new(NoopRepairFake {
        cli_followups: cli_followups.clone(),
        cli_cold_calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let h: Arc<dyn Harness> = fake.clone();
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n9-fix2".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(
        fake.cli_cold_calls.load(Ordering::SeqCst),
        1,
        "cli must stay on its single warm session instead of spawning a second cold agent"
    );
    let followups = cli_followups.lock().unwrap().clone();
    assert_eq!(
        followups.len(),
        2,
        "expected repair #1 (no-op) + automatic in-session no-op repair follow-up on the SAME warm session: {followups:#?}"
    );
    assert!(
        followups[1].contains("changed none of your owned files") && followups[1].contains("next-id: 4"),
        "in-session no-op repair follow-up must include concrete failure output:\n{}",
        followups[1]
    );
}

#[tokio::test]
async fn fix_n9_code_mode_dedupes_prompt_enforces_repair_run_code_and_saves_tokens_over_native() {
    let has_node = crate::code::CodeTools::new(None).is_some();
    let run_probe = |tmp: &Tmp, code_mode: bool| {
        let root = tmp.0.clone();
        async move {
            let plan = Plan {
                kind: tm_core::ProjectKind::Library,
                pages: vec![PagePlan {
                    id: "core".into(),
                    owned_glob: "{pkg/__init__.py,pkg/model.py,pkg/storage.py,tests/test_core.py}".into(),
                    brief: "Implement pkg/model.py, pkg/storage.py, and tests/test_core.py.".into(),
                    done: "pytest passes.".into(),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let briefs = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
            let schema_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            struct Probe {
                briefs: Arc<Mutex<Vec<(String, String)>>>,
                schema_bytes: Arc<std::sync::atomic::AtomicUsize>,
                fail_once: std::sync::atomic::AtomicBool,
            }
            #[async_trait]
            impl Harness for Probe {
                fn id(&self) -> &'static str {
                    "antigravity"
                }
                async fn run(
                    &self,
                    task: WorkerTask,
                    _gate: Arc<dyn PermissionGate>,
                    events: mpsc::Sender<HarnessEvent>,
                ) -> anyhow::Result<RunSummary> {
                    let framed = task.framed_brief_for("mcp_dictionary_run_code");
                    self.briefs.lock().unwrap().push((task.brief.clone(), framed));
                    if self.schema_bytes.load(Ordering::SeqCst) == 0
                        && let Some(dict) = task.dictionary.clone()
                    {
                        let bytes = tokio::task::spawn_blocking(move || {
                            let resp: serde_json::Value = ureq::post(&dict.url)
                                .set("Authorization", &format!("Bearer {}", dict.bearer_token))
                                .set("Content-Type", "application/json")
                                .send_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
                                .unwrap()
                                .into_json()
                                .unwrap();
                            serde_json::to_string(&resp["result"]["tools"]).unwrap().len()
                        })
                        .await?;
                        self.schema_bytes.store(bytes, Ordering::SeqCst);
                    }
                    std::fs::create_dir_all(task.cwd.join("pkg"))?;
                    std::fs::create_dir_all(task.cwd.join("tests"))?;
                    if self.fail_once.swap(false, Ordering::SeqCst) {
                        // Trigger a repair on attempt 1 via an unowned stray file so we also inspect the repair brief.
                        std::fs::write(task.cwd.join("pkg/stray.py"), "BAD = 1\n")?;
                    } else {
                        std::fs::write(task.cwd.join("pkg/__init__.py"), "")?;
                        std::fs::write(task.cwd.join("pkg/model.py"), "M = 1\n")?;
                        std::fs::write(task.cwd.join("pkg/storage.py"), "S = 1\n")?;
                        std::fs::write(task.cwd.join("tests/test_core.py"), "def test_ok(): assert True\n")?;
                    }
                    let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
                }
            }
            let h: Arc<dyn Harness> = Arc::new(Probe {
                briefs: briefs.clone(),
                schema_bytes: schema_bytes.clone(),
                fail_once: std::sync::atomic::AtomicBool::new(true),
            });
            let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
            let mut cfg = config(&root, plan, true, 1);
            cfg.checks = false;
            cfg.runtime_checks = false;
            cfg.code_mode = code_mode;
            cfg.browser = false;
            assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
            (briefs.lock().unwrap().clone(), schema_bytes.load(Ordering::SeqCst))
        }
    };

    let tmp_off = seeded("n9-cm-off");
    let (briefs_off, schema_off) = run_probe(&tmp_off, false).await;
    let tmp_on = seeded("n9-cm-on");
    let (briefs_on, schema_on) = run_probe(&tmp_on, has_node).await;

    if !has_node {
        return;
    }

    // 1. Deduplication: framed_brief_for must NOT prepend duplicate CODE_MODE_WRITE_RULES when
    //    shared_prefix already includes CODE_MODE_GUIDE ("Code Mode is on").
    let (raw_on, framed_on) = &briefs_on[0];
    let (_, framed_off) = &briefs_off[0];
    assert!(raw_on.contains("Code Mode is on"));
    assert!(
        !framed_on.contains("Code Mode is active —"),
        "framed_brief_for must not duplicate CODE_MODE_WRITE_RULES when CODE_MODE_GUIDE is present"
    );
    let overhead_bytes = framed_on.len().saturating_sub(framed_off.len()) + schema_on.saturating_sub(schema_off);
    assert!(
        overhead_bytes < 2_200,
        "deduplicated Code Mode brief + run_code MCP schema overhead should stay compact, got {overhead_bytes} bytes \
         (brief {} vs {}, schema {} vs {})",
        framed_on.len(),
        framed_off.len(),
        schema_on,
        schema_off
    );

    // 2. Repair brief explicitly warns that native file tools see a read-only worktree and directs
    //    all reads/edits/tests to `mcp_dictionary_run_code`.
    let (repair_raw, _) = &briefs_on[1];
    assert!(
        repair_raw.contains("read-only worktree")
            && repair_raw.contains("do NOT call native `read_file`, `write_file`, `edit_file`, or `run_command`")
            && repair_raw.contains("mcp_dictionary_run_code"),
        "Code Mode repair brief must enforce run_code and warn about read-only native tools:\n{repair_raw}"
    );

    // 3. Measure cumulative prompt + schema + turn-history input bytes across a realistic 4-file +
    //    1-fix unit build:
    //    - Native tools: 4 write_file + 1 run_command + 1 edit_file + 1 run_command = 7 tool calls (8 model turns).
    //    - Code Mode two-call: Call 1 (files map + return await test()) + Call 2 (edit + return await test()) = 2 tool calls (3 model turns).
    //    Even when native harness tools (~14 KB baseline system prompt) remain visible on ACP,
    //    collapsing 8 turns -> 3 turns cuts cumulative repeated input bytes by >50%.
    let harness_system_bytes: usize = 14_000;
    let payload_per_file: usize = 1_200;
    let test_out_bytes: usize = 400;
    let fix_patch_bytes: usize = 250;

    // Cumulative input bytes across turns (each turn re-reads system + brief + schema + prior history).
    let simulate_cumulative_input = |base: usize, turn_additions: &[usize]| -> usize {
        let mut history = base;
        let mut total = 0;
        for &add in turn_additions {
            total += history;
            history += add;
        }
        total += history; // final assistant reply turn
        total
    };
    let native_base = harness_system_bytes + framed_off.len() + schema_off;
    let native_total = simulate_cumulative_input(
        native_base,
        &[
            payload_per_file + 80,
            payload_per_file + 80,
            payload_per_file + 80,
            payload_per_file + 80,
            test_out_bytes,
            fix_patch_bytes,
            test_out_bytes,
        ],
    );
    let code_base = harness_system_bytes + framed_on.len() + schema_on;
    let code_total = simulate_cumulative_input(
        code_base,
        &[
            payload_per_file * 4 + 120 + test_out_bytes, // Call 1: write all 4 files + test
            fix_patch_bytes + 80 + test_out_bytes,       // Call 2: targeted edit + re-test
        ],
    );
    assert!(
        code_total * 2 < native_total,
        "two-call run_code path ({code_total} cumulative input bytes) must save >50% over native 7-call path ({native_total} bytes)"
    );
}

#[tokio::test]
async fn fix_n9_quota_429_stops_planner_without_retry_loop_reports_reset_and_exit_75() {
    // Reproduces tb15-calcx-plus-tmh / tb15-notesapi-tmh: Antigravity returns
    // `⚠ Individual quota reached ... Resets in 1h1m23s.` on the planner call.
    // Taskmaster must stop immediately on call #1 (never retry-loop or print
    // "the plan reply had no JSON object"), include the reset time, and map to exit code 75.
    let tmp = seeded("n9-quota-429");
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    struct QuotaPlannerFake {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait]
    impl Harness for QuotaPlannerFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            _task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let msg = "\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h1m23s.\n";
            let _ = events.send(HarnessEvent::Text { text: msg.into() }).await;
            let hit = tm_harness::detect_quota_or_rate_limit(msg).expect("quota detected");
            Err(hit.into())
        }
    }

    let h: Arc<dyn Harness> = Arc::new(QuotaPlannerFake { calls: calls.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = Config::new(&tmp.0);
    cfg.run_id = "n9-fix4".into();
    cfg.prompt = Some("Build a tiny Python CLI.".into());
    cfg.yes = true;
    cfg.timeout = Duration::from_secs(30);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    let err = drive(cfg, harnesses).await.unwrap_err();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "planner must stop on call #1 with zero retry loops when provider quota/429 hits"
    );
    let limit = err
        .downcast_ref::<crate::reply::ReportedLimit>()
        .expect("must surface typed ReportedLimit, not 'plan reply had no JSON object'");
    assert_eq!(limit.kind, crate::reply::LimitKind::Quota);
    assert_eq!(limit.reset.as_deref(), Some("in 1h1m23s"));
    assert_eq!(limit.exit_code(), crate::reply::QUOTA_LIMIT_EXIT);
    assert_eq!(limit.exit_code(), 75);
    assert!(
        limit.sentence().contains("Antigravity") && limit.sentence().contains("Resets in 1h1m23s"),
        "error message must include provider and reset time: {}",
        limit.sentence()
    );
}

#[tokio::test]
async fn fix_n9_price_table_hook_prices_unpriced_harness_calls_and_estimates() {
    let tmp = seeded("n9-price-hook");
    let prices_path = tmp.0.join("my-prices.json");
    std::fs::write(
        &prices_path,
        r#"{"gemini-4-hydrogen-medium":{"input":2.0,"output":8.0,"cached_input":0.5}}"#,
    )
    .unwrap();
    let plan = Plan {
        kind: tm_core::ProjectKind::Library,
        pages: vec![PagePlan {
            id: "core".into(),
            owned_glob: "pkg/core.py".into(),
            brief: "Write pkg/core.py.".into(),
            difficulty: Some("normal".into()),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct UnpricedRoutedFake;
    #[async_trait]
    impl Harness for UnpricedRoutedFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let _ = events.send(HarnessEvent::SessionStarted { session_id: "s-price".into() }).await;
            let _ = events
                .send(HarnessEvent::ModelSelected {
                    requested: task.model.clone(),
                    used: "gemini-4-hydrogen-medium".into(),
                })
                .await;
            std::fs::create_dir_all(task.cwd.join("pkg"))?;
            std::fs::write(task.cwd.join("pkg/core.py"), "X = 1\n")?;
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage { input: 50_000, output: 10_000, cache_read: 100_000, cache_write: 0 },
                cost_usd: None,
                denied: 0,
                freed: None,
                requests: Some(1),
            })
        }
    }

    let h: Arc<dyn Harness> = Arc::new(UnpricedRoutedFake);
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "n9-fix5".into();
    cfg.models.worker = Some("gemini-4-hydrogen-high".into());
    cfg.prices = crate::settings::load_price_table(&crate::Settings::default(), &tmp.0, Some(&prices_path)).unwrap();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let ledger = Records::files(&tmp.0).ledger("n9-fix5").unwrap();
    assert_eq!(ledger.len(), 1);
    let row = &ledger[0];
    assert_eq!(row.model_used.as_deref(), Some("gemini-4-hydrogen-medium"));
    assert_eq!(row.priced_by.as_deref(), Some("prices"));
    // 50k * $2/M ($0.10) + 10k * $8/M ($0.08) + 100k * $0.50/M ($0.05) = $0.23.
    let cost = row.cost_usd.expect("priced from external table");
    assert!((cost - 0.23).abs() < 1e-6, "expected $0.23, got {cost}");
}

#[tokio::test]
async fn fix_n9_skips_flaky_rerun_on_deterministic_pytest_assertion() {
    let npm = std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join("npm").is_file()));
    if !npm {
        eprintln!("npm is missing; skipping");
        return;
    }
    let tmp = seeded("n9-det-assert");
    let count_file = tmp.0.join(".test-invocations");
    std::fs::write(
        tmp.0.join("package.json"),
        r#"{"name":"det-assert","private":true,"scripts":{"test":"sh det.sh"}}"#,
    )
    .unwrap();
    // Script records every invocation outside the worktree (using an absolute path), fails with a
    // deterministic pytest AssertionError naming `app/a/page.ts` until `app/a/page.ts` contains
    // `FIXED`, then passes.
    std::fs::write(
        tmp.0.join("det.sh"),
        format!(
            "echo x >> '{}'\n\
             if grep -q FIXED app/a/page.ts 2>/dev/null; then exit 0; fi\n\
             cat >&2 <<'EOF'\n\
             F\n\
             app/a/page.ts:1: AssertionError\n\
             E   AssertionError: assert '# Todo\\n' == '# Todo\\n<!-- next-id: 4 -->\\n'\n\
             FAILED tests/test_acceptance_contract.py::test_header - AssertionError\n\
             EOF\n\
             exit 1\n",
            count_file.display()
        ),
    )
    .unwrap();
    std::fs::write(tmp.0.join(".gitignore"), "node_modules/\n.test-invocations\n").unwrap();
    std::fs::create_dir_all(tmp.0.join("node_modules")).unwrap();
    git(&tmp.0, &["add", "-A"]);
    git(&tmp.0, &["commit", "-q", "-m", "deterministic failing test"]);

    struct FixOnRepairHarness {
        attempts: Arc<AtomicUsize>,
        runs_seen_on_repair: Arc<AtomicUsize>,
        count_file: PathBuf,
    }
    #[async_trait]
    impl Harness for FixOnRepairHarness {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let n = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
            std::fs::create_dir_all(task.cwd.join("app/a"))?;
            if n == 1 {
                std::fs::write(task.cwd.join("app/a/page.ts"), "export const a = 1;\n")?;
            } else {
                let runs = std::fs::read_to_string(&self.count_file)
                    .map(|s| s.lines().count())
                    .unwrap_or(0);
                self.runs_seen_on_repair.store(runs, Ordering::SeqCst);
                std::fs::write(task.cwd.join("app/a/page.ts"), "// FIXED\nexport const a = 2;\n")?;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE page:a\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let runs_seen_on_repair = Arc::new(AtomicUsize::new(0));
    let h: Arc<dyn Harness> = Arc::new(FixOnRepairHarness {
        attempts: Arc::new(AtomicUsize::new(0)),
        runs_seen_on_repair: runs_seen_on_repair.clone(),
        count_file: count_file.clone(),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan(&[("a", &[])]), true, 1);
    cfg.checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    // First verify failed with AssertionError -> must NOT run a flaky rerun (only 1 test run before repair).
    assert_eq!(
        runs_seen_on_repair.load(Ordering::SeqCst),
        1,
        "deterministic AssertionError must skip the flaky-test rerun"
    );
    let total_runs = std::fs::read_to_string(&count_file).unwrap().lines().count();
    assert_eq!(total_runs, 2, "expected 1 failing verify + 1 passing verify after repair, got {total_runs}");
}

#[tokio::test]
async fn fix_n9_independent_disjoint_units_share_wave_and_overlapping_units_serialize() {
    struct WaveOverlapHarness {
        wave2_barrier: Arc<tokio::sync::Barrier>,
        inflight: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl Harness for WaveOverlapHarness {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("unknown")
                .to_string();
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            if matches!(unit.as_str(), "b" | "d" | "e") {
                tokio::time::timeout(Duration::from_secs(5), self.wave2_barrier.wait())
                    .await
                    .expect("independent disjoint units b, d, e must all share wave 2 concurrently");
            }
            let file = task.cwd.join(format!("pkg/{unit}.py"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("# {unit}\n"))?;
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    // 1. `parallel = 3` with an interface contract + hard concrete dependencies:
    //    `a` -> (`b`, `d`, `e`), and `b` -> `c`.
    //    `b`, `d`, and `e` are independent of each other with disjoint owned files and MUST all 3
    //    run concurrently in wave 2 (never starved by blocked `c` occupying a slot).
    let tmp = repo("n9-wave-share");
    let p = Plan {
        kind: tm_core::ProjectKind::Library,
        contracts: vec![ContractFile {
            path: "pkg/contract.py".into(),
            content: "class Base: ...\n".into(),
            phase: 0,
        }],
        pages: vec![
            PagePlan { id: "a".into(), owned_glob: "pkg/a.py".into(), brief: "Implement pkg/a.py.".into(), ..Default::default() },
            PagePlan { id: "b".into(), owned_glob: "pkg/b.py".into(), brief: "Import pkg/a.py directly.".into(), depends_on: vec!["a".into()], ..Default::default() },
            PagePlan { id: "c".into(), owned_glob: "pkg/c.py".into(), brief: "Import pkg/b.py directly.".into(), depends_on: vec!["b".into()], ..Default::default() },
            PagePlan { id: "d".into(), owned_glob: "pkg/d.py".into(), brief: "Import pkg/a.py directly.".into(), depends_on: vec!["a".into()], ..Default::default() },
            PagePlan { id: "e".into(), owned_glob: "pkg/e.py".into(), brief: "Import pkg/a.py directly.".into(), depends_on: vec!["a".into()], ..Default::default() },
        ],
        ..Default::default()
    };
    let h = Arc::new(WaveOverlapHarness {
        wave2_barrier: Arc::new(tokio::sync::Barrier::new(3)),
        inflight: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h.clone() };
    let mut cfg = config(&tmp.0, p, true, 3);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(h.peak.load(Ordering::SeqCst), 3, "b, d, and e must reach peak concurrency 3 in wave 2");

    // 2. Two units with NO depends_on edge that share an owned file (`pkg/shared.py`) must serialize (peak == 1).
    struct SleepPeakHarness {
        inflight: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl Harness for SleepPeakHarness {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let unit = task
                .brief
                .split("Build unit `")
                .nth(1)
                .and_then(|s| s.split('`').next())
                .unwrap_or("unknown")
                .to_string();
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(80)).await;
            let file = task.cwd.join(format!("pkg/{unit}.py"));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("# {unit}\n"))?;
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            let _ = events.send(HarnessEvent::Text { text: format!("RELEASE unit:{unit}\n") }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let tmp2 = repo("n9-wave-overlap");
    let overlap = Plan {
        kind: tm_core::ProjectKind::Library,
        pages: vec![
            PagePlan { id: "u1".into(), owned_glob: "{pkg/u1.py,pkg/shared.py}".into(), brief: "Write u1.".into(), ..Default::default() },
            PagePlan { id: "u2".into(), owned_glob: "{pkg/shared.py,pkg/u2.py}".into(), brief: "Write u2.".into(), ..Default::default() },
        ],
        ..Default::default()
    };
    let h2 = Arc::new(SleepPeakHarness {
        inflight: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
    });
    let harnesses2 = Harnesses { master: h2.clone(), mid: h2.clone(), worker: h2.clone(), reviewer: h2.clone(), verifier: h2.clone() };
    let mut cfg2 = config(&tmp2.0, overlap, true, 2);
    cfg2.checks = false;
    cfg2.runtime_checks = false;
    cfg2.code_mode = false;
    cfg2.browser = false;
    assert_eq!(drive(cfg2, harnesses2).await.unwrap(), Outcome::Finished { ok: true });
    assert_eq!(h2.peak.load(Ordering::SeqCst), 1, "units sharing owned files must not run concurrently");
}

#[tokio::test]
async fn tb18_early_started_integrator_receives_landed_siblings_and_passes_test() {
    use std::sync::atomic::AtomicBool;
    struct LiveSyncHarness {
        started: Arc<tokio::sync::Barrier>,
        saw_sibling: Arc<AtomicBool>,
    }
    #[async_trait]
    impl Harness for LiveSyncHarness {
        fn id(&self) -> &'static str {
            "tb18-live-sync"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            // Wait until both units have started in parallel (contract-only early start).
            tokio::time::timeout(Duration::from_secs(3), self.started.wait())
                .await
                .expect("early-started integrator must overlap with sibling");
            if task.brief.contains("Build unit `parser`") {
                std::fs::create_dir_all(task.cwd.join("calcx"))?;
                std::fs::write(task.cwd.join("calcx/parser.py"), "def parse(expr: str) -> int:\n    return 42\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:parser\n".into() }).await;
            } else if task.brief.contains("Build unit `cli`") {
                std::fs::create_dir_all(task.cwd.join("calcx"))?;
                // Write our owned file first; live sync must NOT overwrite it.
                std::fs::write(
                    task.cwd.join("calcx/cli.py"),
                    "from calcx.parser import parse\ndef run() -> int:\n    return parse('x')\n",
                )?;
                // Poll briefly for `calcx/parser.py` to be live-synced by Driver::settle once `parser` lands.
                for _ in 0..100 {
                    if task.cwd.join("calcx/parser.py").is_file() {
                        let content = std::fs::read_to_string(task.cwd.join("calcx/parser.py"))?;
                        if content.contains("return 42") {
                            self.saw_sibling.store(true, Ordering::SeqCst);
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                // Our owned file must remain intact.
                assert!(std::fs::read_to_string(task.cwd.join("calcx/cli.py"))?.contains("def run()"));
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:cli\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let tmp = repo("tb18-live-sync");
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile { path: "calcx/__init__.py".into(), content: "".into(), phase: 0 },
            ContractFile {
                path: "calcx/contract.py".into(),
                content: "from typing import Protocol\nclass ParserProtocol(Protocol):\n    def parse(self, expr: str) -> int: ...\n".into(),
                phase: 0,
            },
        ],
        pages: vec![
            PagePlan {
                id: "parser".into(),
                owned_glob: "calcx/parser.py".into(),
                brief: "Implement ParserProtocol from calcx/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "calcx/cli.py".into(),
                brief: "Build CLI against ParserProtocol from calcx/contract.py.".into(),
                depends_on: vec!["parser".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let h = Arc::new(LiveSyncHarness {
        started: Arc::new(tokio::sync::Barrier::new(2)),
        saw_sibling: Arc::new(AtomicBool::new(false)),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h.clone() };
    let mut cfg = config(&tmp.0, plan, true, 2);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(
        h.saw_sibling.load(Ordering::SeqCst),
        "active cli worktree must receive parser.py via live sync when parser lands"
    );
}

#[test]
fn tb18_code_mode_guide_allows_one_to_two_write_calls_and_targeted_test() {
    let guide = crate::engine::code_mode_guide("claude");
    assert!(guide.contains("1-2 write calls"), "{guide}");
    assert!(!guide.contains("Call 1 (write + test in one call)"), "{guide}");
    assert!(guide.contains("test(paths?)"), "{guide}");
    assert!(guide.contains("testAffected(paths?)"), "{guide}");
    assert!(guide.contains("Skip probing Python/venv"), "{guide}");
    assert!(guide.contains("no whole-file rewrites"), "{guide}");
    assert!(guide.contains("mcp__dictionary__run_code"), "{guide}");

    assert!(tm_harness::CODE_MODE_WRITE_RULES.contains("1-2 `run_code` calls"));
    assert!(tm_harness::CODE_MODE_WRITE_RULES.contains("Never spend a call probing Python/venv"));
}

#[tokio::test]
async fn tb18_brownfield_planner_gets_atlas_and_rich_flow_summary() {
    let tmp = seeded("tb18-brownfield-planner");
    std::fs::create_dir_all(tmp.0.join("app")).unwrap();
    std::fs::create_dir_all(tmp.0.join("tests")).unwrap();
    std::fs::write(
        tmp.0.join("app/storage.py"),
        "class RecordStore:\n    def put_item(self, key: str, value: bytes) -> None:\n        pass\n    def get_item(self, key: str) -> bytes:\n        return b''\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("app/api.py"),
        "from app.storage import RecordStore\n\ndef fetch_record(store: RecordStore, key: str) -> bytes:\n    return store.get_item(key)\n",
    )
    .unwrap();
    std::fs::write(
        tmp.0.join("tests/test_storage.py"),
        "def test_put_and_get():\n    assert True\n",
    )
    .unwrap();
    git_out(&tmp.0, &["add", "."]);
    git_out(&tmp.0, &["commit", "-m", "existing app"]);

    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    struct CapturePlanner {
        captured: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl Harness for CapturePlanner {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.captured.lock().unwrap().push(task.brief.clone());
            let plan = serde_json::json!({
                "kind": "library",
                "summary": "Add TTL support to RecordStore and API",
                "contracts": [],
                "units": [
                    {
                        "id": "storage",
                        "owned_glob": "app/storage.py",
                        "brief": "Add ttl_secs parameter to RecordStore.put_item.",
                        "done": "pytest passes"
                    }
                ],
                "dictionary": []
            });
            let _ = events.send(HarnessEvent::Text { text: plan.to_string() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h = Arc::new(CapturePlanner { captured: captured.clone() });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = Config::new(&tmp.0);
    cfg.prompt = Some(
        "Extend the existing RecordStore architecture across storage, API, and migration paths with per-key TTL expiration, \
         background compaction, metrics reporting, and backwards-compatible test coverage across existing storage and api suites."
            .into(),
    );
    cfg.yes = false;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    cfg.parallel = 2;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert!(matches!(outcome, Outcome::NeedsApproval { .. }), "{outcome:?}");

    let brief = captured.lock().unwrap().first().cloned().expect("planner brief");
    assert!(brief.contains("## Repository summary (.flow)"), "{brief}");
    assert!(brief.contains("put_item(self, key: str, value: bytes)"), "planner brief should include method signatures:\n{brief}");
    assert!(brief.contains("Existing test files:"), "planner brief should include existing test outline:\n{brief}");
    assert!(brief.contains("tests/test_storage.py: test_put_and_get"), "{brief}");
    assert!(brief.contains("## Codebase Atlas"), "brownfield planner brief should include compact Atlas:\n{brief}");
    assert!(brief.contains("Import hubs:"), "{brief}");
}

#[tokio::test]
async fn tb18_fresh_planner_keeps_dictionary_for_web_fetch_and_verifier_stays_offline() {
    #[derive(Default)]
    struct Captured {
        planner_has_dict: Option<bool>,
        planner_native_search: Option<bool>,
        planner_brief: String,
    }
    struct ProbeHarness {
        cap: Arc<Mutex<Captured>>,
        emit_search: bool,
    }
    #[async_trait]
    impl Harness for ProbeHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        fn has_native_search(&self) -> bool {
            true
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            {
                let mut c = self.cap.lock().unwrap();
                c.planner_has_dict = Some(task.dictionary.is_some());
                c.planner_native_search = Some(task.native_search);
                c.planner_brief = task.brief.clone();
            }

            if self.emit_search {
                // Verify gate allows native search and emits transcript + ledger entry.
                let req = tm_harness::PermissionRequest {
                    tool: "WebSearch".into(),
                    kind: tm_harness::ToolKind::Fetch,
                    paths: vec![],
                    command: None,
                    url: None,
                };
                let allowed = gate.decide(&req) == tm_harness::Decision::Allow;
                let _ = events
                    .send(HarnessEvent::ToolCall {
                        id: "ns1".into(),
                        name: "WebSearch".into(),
                        input: serde_json::json!({ "query": "fastapi 0.115 lifespan" }),
                    })
                    .await;
                let _ = events
                    .send(HarnessEvent::PermissionDecided { tool: "WebSearch".into(), allowed })
                    .await;
            }
            let plan = serde_json::json!({
                "kind": "server",
                "summary": "FastAPI service",
                "contracts": [],
                "units": [{ "id": "api", "owned_glob": "app/main.py", "brief": "Write app.", "done": "pytest passes" }],
                "dictionary": []
            });
            let _ = events.send(HarnessEvent::Text { text: plan.to_string() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    // 1. Fresh greenfield project with default (online native) web access: planner MUST keep
    //    `dictionary: Some(...)` so it can call `web_fetch` / `docs`, AND `native_search == true`,
    //    AND native search calls appear in both live web activity and `ledger.jsonl`.
    let tmp_on = repo("tb18-fresh-planner-online");
    let cap_on = Arc::new(Mutex::new(Captured::default()));
    let h_on = Arc::new(ProbeHarness { cap: cap_on.clone(), emit_search: true });
    let harnesses_on = Harnesses { master: h_on.clone(), mid: h_on.clone(), worker: h_on.clone(), reviewer: h_on.clone(), verifier: h_on };
    let full_prompt = format!(
        "Build a FastAPI 0.115 service with async lifespan hooks, SQLite persistence, Pydantic v2 schemas, \
         background job scheduling, rate limiting, and full pytest coverage across multiple endpoints. {}",
        "Include structured logging, migrations, health probes, and typed error handlers. ".repeat(4)
    );
    let mut cfg_on = Config::new(&tmp_on.0);
    cfg_on.run_id = "online-plan".into();
    cfg_on.prompt = Some(full_prompt.clone());
    cfg_on.yes = false;
    cfg_on.checks = false;
    cfg_on.runtime_checks = false;
    cfg_on.code_mode = false;
    cfg_on.browser = false;
    let out_on = drive(cfg_on, harnesses_on).await.unwrap();
    assert!(matches!(out_on, Outcome::NeedsApproval { .. }), "{out_on:?}");
    {
        let c = cap_on.lock().unwrap();
        assert_eq!(c.planner_has_dict, Some(true), "fresh online planner must keep dictionary for web_fetch");
        assert_eq!(c.planner_native_search, Some(true), "fresh online planner must have native_search enabled");
        assert!(c.planner_brief.contains("Research phase"), "{brief}", brief = c.planner_brief);
    }
    let records = Records::files(&tmp_on.0);
    let ledger = records.ledger("online-plan").unwrap();
    assert!(
        ledger.iter().any(|e| e.harness == "web-access" && e.model.as_deref() == Some("WebSearch:native") && e.ok),
        "native search call must be recorded in ledger: {ledger:#?}"
    );

    // 2. Fresh greenfield project with `offline = true`: planner gets `dictionary: None`, `native_search: false`,
    //    and no Research phase hint.
    let tmp_off = repo("tb18-fresh-planner-offline");
    let cap_off = Arc::new(Mutex::new(Captured::default()));
    let h_off = Arc::new(ProbeHarness { cap: cap_off.clone(), emit_search: false });
    let harnesses_off = Harnesses { master: h_off.clone(), mid: h_off.clone(), worker: h_off.clone(), reviewer: h_off.clone(), verifier: h_off };
    let mut cfg_off = Config::new(&tmp_off.0);
    cfg_off.run_id = "offline-plan".into();
    cfg_off.prompt = Some(full_prompt);
    cfg_off.yes = false;
    cfg_off.offline = true;
    cfg_off.checks = false;
    cfg_off.runtime_checks = false;
    cfg_off.code_mode = false;
    cfg_off.browser = false;
    let out_off = drive(cfg_off, harnesses_off).await.unwrap();
    assert!(matches!(out_off, Outcome::NeedsApproval { .. }), "{out_off:?}");
    {
        let c = cap_off.lock().unwrap();
        assert_eq!(c.planner_has_dict, Some(false), "offline fresh planner should omit dictionary");
        assert_eq!(c.planner_native_search, Some(false), "offline fresh planner must not enable native_search");
        assert!(!c.planner_brief.contains("Research phase"), "offline brief must omit Research phase");
    }
}

#[tokio::test]
async fn tb18_brownfield_scout_runs_above_threshold_writes_scope_json_and_falls_back_silently_on_error() {
    #[derive(Default)]
    struct Log {
        calls: Vec<(String, Option<String>, bool, bool, String)>, // (role_tag_guess, effort, read_only, native_search, brief)
    }
    struct ScoutAndPlannerHarness {
        log: Arc<Mutex<Log>>,
        fail_scout: bool,
    }
    #[async_trait]
    impl Harness for ScoutAndPlannerHarness {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            let is_scout = task.brief.contains("brownfield scope scout");
            {
                let mut l = self.log.lock().unwrap();
                l.calls.push((
                    if is_scout { "scout".into() } else { "planner".into() },
                    task.effort.clone(),
                    task.read_only,
                    task.native_search,
                    task.brief.clone(),
                ));
            }
            if is_scout {
                if self.fail_scout {
                    return Err(anyhow::anyhow!("simulated scout timeout"));
                }
                let out = serde_json::json!({
                    "frozen_interfaces": ["py:pkg/mod_0.py#fn_0"],
                    "modify_targets": [{ "id": "py:pkg/mod_1.py#fn_1", "note": "add ttl support" }],
                    "new_files": ["pkg/ttl.py"],
                    "test_conventions": "pytest under tests/"
                });
                let _ = events.send(HarnessEvent::Text { text: out.to_string() }).await;
                return Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.001), denied: 0, freed: None, requests: Some(1) });
            }
            let plan = serde_json::json!({
                "kind": "library",
                "summary": "Add TTL support",
                "contracts": [],
                "units": [{ "id": "mod1", "owned_glob": "pkg/mod_1.py", "brief": "Update fn_1.", "done": "pytest passes" }],
                "dictionary": []
            });
            let _ = events.send(HarnessEvent::Text { text: plan.to_string() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let make_big_repo = |name: &str, count: usize| {
        let tmp = seeded(name);
        std::fs::create_dir_all(tmp.0.join("pkg")).unwrap();
        for i in 0..count {
            std::fs::write(
                tmp.0.join(format!("pkg/mod_{i}.py")),
                format!("def fn_{i}(x: int) -> int:\n    return x + {i}\n"),
            )
            .unwrap();
        }
        git_out(&tmp.0, &["add", "."]);
        git_out(&tmp.0, &["commit", "-q", "-m", "seed brownfield"]);
        tmp
    };

    let big_prompt = format!(
        "Extend the existing pkg/mod_1.py architecture with TTL caching, expiration sweeps, and metrics. {}",
        "Keep existing public APIs backwards compatible and add thorough unit tests. ".repeat(4)
    );

    // 1. Above threshold (>= 25 source files): scout runs at `-low` effort, read-only, offline,
    //    writes ephemeral `.taskmaster/runs/<id>/scope.json`, and hydrates into planner brief.
    let tmp_big = make_big_repo("tb18-scout-big", 26);
    let log_big = Arc::new(Mutex::new(Log::default()));
    let h_big = Arc::new(ScoutAndPlannerHarness { log: log_big.clone(), fail_scout: false });
    let harnesses_big = Harnesses { master: h_big.clone(), mid: h_big.clone(), worker: h_big.clone(), reviewer: h_big.clone(), verifier: h_big };
    let mut cfg = Config::new(&tmp_big.0);
    cfg.run_id = "scout-ok".into();
    cfg.prompt = Some(big_prompt.clone());
    cfg.yes = false;
    cfg.offline = true;
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;
    let out = drive(cfg, harnesses_big).await.unwrap();
    assert!(matches!(out, Outcome::NeedsApproval { .. }), "{out:?}");

    let calls = log_big.lock().unwrap().calls.clone();
    assert_eq!(calls.len(), 2, "expected scout then planner, got: {}", calls.len());
    assert_eq!(calls[0].0, "scout");
    assert_eq!(calls[0].1.as_deref(), Some("low"), "scout must run at low effort");
    assert!(calls[0].2, "scout must be read_only");
    assert!(!calls[0].3, "scout must be offline (native_search=false)");
    assert_eq!(calls[1].0, "planner");
    assert!(calls[1].4.contains("## Brownfield scope brief (scout, hydrated from .flow)"), "{}", calls[1].4);
    assert!(calls[1].4.contains("py:pkg/mod_1.py#fn_1"), "{}", calls[1].4);
    assert!(calls[1].4.contains("add ttl support"), "{}", calls[1].4);
    assert!(crate::scout::scope_path(&tmp_big.0, "scout-ok").is_file(), "ephemeral scope.json must be written");

    // 2. Below threshold (3 files < 25): scout is skipped completely!
    let tmp_small = make_big_repo("tb18-scout-small", 3);
    let log_small = Arc::new(Mutex::new(Log::default()));
    let h_small = Arc::new(ScoutAndPlannerHarness { log: log_small.clone(), fail_scout: false });
    let harnesses_small = Harnesses { master: h_small.clone(), mid: h_small.clone(), worker: h_small.clone(), reviewer: h_small.clone(), verifier: h_small };
    let mut cfg_small = Config::new(&tmp_small.0);
    cfg_small.run_id = "scout-skip".into();
    cfg_small.prompt = Some(big_prompt.clone());
    cfg_small.yes = false;
    cfg_small.offline = true;
    cfg_small.checks = false;
    cfg_small.runtime_checks = false;
    cfg_small.code_mode = false;
    cfg_small.browser = false;
    let out_small = drive(cfg_small, harnesses_small).await.unwrap();
    assert!(matches!(out_small, Outcome::NeedsApproval { .. }), "{out_small:?}");
    let calls_small = log_small.lock().unwrap().calls.clone();
    assert_eq!(calls_small.len(), 1, "small repo must skip scout");
    assert_eq!(calls_small[0].0, "planner");
    assert!(!crate::scout::scope_path(&tmp_small.0, "scout-skip").exists());

    // 3. Scout error/timeout falls back silently to deterministic `.flow` packing and planning succeeds.
    let tmp_err = make_big_repo("tb18-scout-err", 26);
    let log_err = Arc::new(Mutex::new(Log::default()));
    let h_err = Arc::new(ScoutAndPlannerHarness { log: log_err.clone(), fail_scout: true });
    let harnesses_err = Harnesses { master: h_err.clone(), mid: h_err.clone(), worker: h_err.clone(), reviewer: h_err.clone(), verifier: h_err };
    let mut cfg_err = Config::new(&tmp_err.0);
    cfg_err.run_id = "scout-fallback".into();
    cfg_err.prompt = Some(big_prompt);
    cfg_err.yes = false;
    cfg_err.offline = true;
    cfg_err.checks = false;
    cfg_err.runtime_checks = false;
    cfg_err.code_mode = false;
    cfg_err.browser = false;
    let out_err = drive(cfg_err, harnesses_err).await.unwrap();
    assert!(matches!(out_err, Outcome::NeedsApproval { .. }), "planner must succeed despite scout failure: {out_err:?}");
    let calls_err = log_err.lock().unwrap().calls.clone();
    assert_eq!(calls_err.len(), 2);
    assert_eq!(calls_err[0].0, "scout");
    assert_eq!(calls_err[1].0, "planner");
    assert!(calls_err[1].4.contains("## Repository summary (.flow)"), "deterministic summary must still be present");
    assert!(!calls_err[1].4.contains("## Brownfield scope brief"), "failed scout must not inject partial brief");
}

#[test]
fn tb18_grok_code_mode_guide_includes_single_search_tool_hint() {
    for id in ["grok", "grok-build"] {
        let guide = crate::engine::code_mode_guide(id);
        assert!(
            guide.contains("call `search_tool` once for `dictionary__run_code`"),
            "{id} guide must instruct a single search_tool lookup: {guide}"
        );
        assert!(
            guide.contains("await flow(...)"),
            "{id} guide must point Grok at flow() inside run_code: {guide}"
        );
        assert!(
            guide.contains("instead of searching separately for `dictionary__flow_query`"),
            "{id} guide must discourage redundant flow_query discovery: {guide}"
        );
    }
    for other in ["antigravity", "claude", "codex", "opencode"] {
        let guide = crate::engine::code_mode_guide(other);
        assert!(
            !guide.contains("search_tool"),
            "non-Grok harness `{other}` must not get Grok-only search_tool hint: {guide}"
        );
    }
}

#[tokio::test]
async fn tb18_live_sync_reaches_only_dependents_and_isolates_independent_siblings() {
    use std::collections::{BTreeSet, HashMap};
    use std::sync::atomic::AtomicBool;

    // 1. End-to-end `drive`: independent same-phase units A (`frontend`) and B (`evaluator`) plus
    //    integrator C (`cli`, depends_on: [frontend, evaluator]) all start concurrently.
    //    When A lands: C's active worktree gets `calcx/parser.py`, while B's active worktree does NOT.
    struct SiblingIsolationHarness {
        started: Arc<tokio::sync::Barrier>,
        c_saw_a_notify: Arc<tokio::sync::Notify>,
        c_saw_a: Arc<AtomicBool>,
        c_saw_b: Arc<AtomicBool>,
        b_saw_a: Arc<AtomicBool>,
    }
    #[async_trait]
    impl Harness for SiblingIsolationHarness {
        fn id(&self) -> &'static str {
            "tb18-live-sync-dependents"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            tokio::time::timeout(Duration::from_secs(5), self.started.wait())
                .await
                .expect("A, B, and early-started C must overlap concurrently");
            if task.brief.contains("Build unit `frontend`") {
                std::fs::create_dir_all(task.cwd.join("calcx"))?;
                std::fs::write(task.cwd.join("calcx/parser.py"), "def parse(expr: str) -> int:\n    return 42\n")?;
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:frontend\n".into() }).await;
            } else if task.brief.contains("Build unit `evaluator`") {
                std::fs::create_dir_all(task.cwd.join("calcx"))?;
                std::fs::write(task.cwd.join("calcx/evaluator.py"), "def eval_val(x: int) -> int:\n    return x + 1\n")?;
                // Wait until A has landed AND C has observed A's live-synced file, so `Driver::settle`
                // for A has definitively finished executing its live-sync loop.
                tokio::time::timeout(Duration::from_secs(5), self.c_saw_a_notify.notified())
                    .await
                    .expect("C should observe A landing");
                tokio::time::sleep(Duration::from_millis(40)).await;
                if task.cwd.join("calcx/parser.py").exists() {
                    self.b_saw_a.store(true, Ordering::SeqCst);
                }
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:evaluator\n".into() }).await;
            } else if task.brief.contains("Build unit `cli`") {
                std::fs::create_dir_all(task.cwd.join("calcx"))?;
                std::fs::write(
                    task.cwd.join("calcx/cli.py"),
                    "from calcx.parser import parse\nfrom calcx.evaluator import eval_val\ndef run() -> int:\n    return eval_val(parse('x'))\n",
                )?;
                for _ in 0..150 {
                    if task.cwd.join("calcx/parser.py").is_file()
                        && std::fs::read_to_string(task.cwd.join("calcx/parser.py"))?.contains("return 42")
                    {
                        self.c_saw_a.store(true, Ordering::SeqCst);
                        self.c_saw_a_notify.notify_waiters();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                for _ in 0..150 {
                    if task.cwd.join("calcx/evaluator.py").is_file()
                        && std::fs::read_to_string(task.cwd.join("calcx/evaluator.py"))?.contains("return x + 1")
                    {
                        self.c_saw_b.store(true, Ordering::SeqCst);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:cli\n".into() }).await;
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
    }

    let tmp = repo("tb18-live-sync-dependents");
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile { path: "calcx/__init__.py".into(), content: "".into(), phase: 0 },
            ContractFile {
                path: "calcx/contract.py".into(),
                content: "from typing import Protocol\nclass FrontendProtocol(Protocol):\n    def parse(self, expr: str) -> int: ...\nclass EvaluatorProtocol(Protocol):\n    def eval_val(self, x: int) -> int: ...\n".into(),
                phase: 0,
            },
        ],
        pages: vec![
            PagePlan {
                id: "frontend".into(),
                owned_glob: "calcx/parser.py".into(),
                brief: "Implement FrontendProtocol from calcx/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "evaluator".into(),
                owned_glob: "calcx/evaluator.py".into(),
                brief: "Implement EvaluatorProtocol from calcx/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "calcx/cli.py".into(),
                brief: "Wire FrontendProtocol and EvaluatorProtocol from calcx/contract.py.".into(),
                depends_on: vec!["frontend".into(), "evaluator".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let h = Arc::new(SiblingIsolationHarness {
        started: Arc::new(tokio::sync::Barrier::new(3)),
        c_saw_a_notify: Arc::new(tokio::sync::Notify::new()),
        c_saw_a: Arc::new(AtomicBool::new(false)),
        c_saw_b: Arc::new(AtomicBool::new(false)),
        b_saw_a: Arc::new(AtomicBool::new(false)),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h.clone() };
    let mut cfg = config(&tmp.0, plan.clone(), true, 3);
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    let outcome = drive(cfg, harnesses).await.unwrap();
    assert_eq!(outcome, Outcome::Finished { ok: true });
    assert!(h.c_saw_a.load(Ordering::SeqCst), "dependent C (`cli`) must receive A's file via live sync");
    assert!(h.c_saw_b.load(Ordering::SeqCst), "dependent C (`cli`) must receive B's file via live sync");
    assert!(
        !h.b_saw_a.load(Ordering::SeqCst),
        "independent same-phase sibling B (`evaluator`) must NOT receive A's (`frontend`) files"
    );

    // 2. Direct `live_sync_dependents` + `sync_exclude_globs` check:
    //    - Verifies exact log messages (C and transitive D get `live-synced`, B gets none).
    //    - Verifies `mark_dep_landed` and `dirty` are untouched on non-dependent B.
    //    - Verifies even when a unit depends on an independent `core` unit (not `frontend`),
    //      syncing `core` still excludes `frontend`'s files from its worktree.
    let tmp2 = repo("tb18-live-sync-direct");
    std::fs::create_dir_all(tmp2.0.join("calcx")).unwrap();
    std::fs::write(tmp2.0.join("calcx/__init__.py"), "").unwrap();
    git_out(&tmp2.0, &["add", "."]);
    git_out(&tmp2.0, &["commit", "-q", "-m", "base"]);

    let wt_b = tmp2.0.parent().unwrap().join("tb18-live-sync-direct-wt-b");
    let wt_c = tmp2.0.parent().unwrap().join("tb18-live-sync-direct-wt-c");
    let wt_d = tmp2.0.parent().unwrap().join("tb18-live-sync-direct-wt-d");
    for wt in [&wt_b, &wt_c, &wt_d] {
        let _ = std::fs::remove_dir_all(wt);
        git_out(&tmp2.0, &["worktree", "add", "--detach", "-q", wt.to_str().unwrap(), "HEAD"]);
    }

    let mut plan2 = plan;
    plan2.pages.push(PagePlan {
        id: "core".into(),
        owned_glob: "calcx/core.py".into(),
        brief: "Core helpers.".into(),
        ..Default::default()
    });
    // Let `evaluator` depend ONLY on `core` (still independent of `frontend`), and add transitive `app -> cli`.
    plan2.pages.iter_mut().find(|p| p.id == "evaluator").unwrap().depends_on = vec!["core".into()];
    plan2.pages.push(PagePlan {
        id: "app".into(),
        owned_glob: "calcx/app.py".into(),
        brief: "Top-level app wiring cli.".into(),
        depends_on: vec!["cli".into()],
        ..Default::default()
    });

    let sync_b = crate::code::WorktreeSync::new(
        wt_b.clone(),
        tmp2.0.clone(),
        crate::engine::sync_exclude_globs(Some(&plan2), "evaluator", "calcx/evaluator.py"),
        BTreeSet::from(["core".to_string()]),
    );
    let sync_c = crate::code::WorktreeSync::new(
        wt_c.clone(),
        tmp2.0.clone(),
        crate::engine::sync_exclude_globs(Some(&plan2), "cli", "calcx/cli.py"),
        BTreeSet::from(["frontend".to_string(), "evaluator".to_string()]),
    );
    let sync_d = crate::code::WorktreeSync::new(
        wt_d.clone(),
        tmp2.0.clone(),
        crate::engine::sync_exclude_globs(Some(&plan2), "app", "calcx/app.py"),
        BTreeSet::from(["frontend".to_string(), "evaluator".to_string(), "cli".to_string()]),
    );
    let mut active_syncs = HashMap::new();
    active_syncs.insert("evaluator".to_string(), vec![sync_b.clone()]);
    active_syncs.insert("cli".to_string(), vec![sync_c.clone()]);
    active_syncs.insert("app".to_string(), vec![sync_d.clone()]);

    // Land `frontend` in main tree.
    std::fs::write(tmp2.0.join("calcx/parser.py"), "def parse(expr: str) -> int:\n    return 42\n").unwrap();
    git_out(&tmp2.0, &["add", "calcx/parser.py"]);
    git_out(&tmp2.0, &["commit", "-q", "-m", "land frontend"]);

    let logs = crate::engine::live_sync_dependents(Some(&plan2), "frontend", &active_syncs);
    assert!(wt_c.join("calcx/parser.py").is_file(), "direct dependent C must receive A's file");
    assert!(wt_d.join("calcx/parser.py").is_file(), "transitive dependent D must receive A's file");
    assert!(!wt_b.join("calcx/parser.py").exists(), "independent sibling B must NOT receive A's file");
    assert!(!sync_b.is_dirty(), "independent sibling B must not be marked dirty");
    assert_eq!(sync_b.pending_deps(), vec!["core".to_string()], "B's pending_deps must stay untouched");
    assert_eq!(sync_c.pending_deps(), vec!["evaluator".to_string()], "C must mark frontend landed");
    assert!(
        logs.iter().any(|l| l.contains("live-synced") && l.contains("into active `cli` worktree")),
        "expected live-sync log for C: {logs:?}"
    );
    assert!(
        logs.iter().any(|l| l.contains("live-synced") && l.contains("into active `app` worktree")),
        "expected live-sync log for transitive D: {logs:?}"
    );
    assert!(
        !logs.iter().any(|l| l.contains("`evaluator`")),
        "must NOT emit any live-synced log for independent sibling B: {logs:?}"
    );

    // Even when `core` later lands and syncs into `evaluator`, `frontend`'s `calcx/parser.py`
    // remains excluded from `evaluator`'s worktree.
    std::fs::write(tmp2.0.join("calcx/core.py"), "CONST = 1\n").unwrap();
    git_out(&tmp2.0, &["add", "calcx/core.py"]);
    git_out(&tmp2.0, &["commit", "-q", "-m", "land core"]);

    let logs_core = crate::engine::live_sync_dependents(Some(&plan2), "core", &active_syncs);
    assert!(wt_b.join("calcx/core.py").is_file(), "B must receive its real dependency `core`");
    assert!(
        !wt_b.join("calcx/parser.py").exists(),
        "syncing `core` into B must still exclude unrelated same-phase sibling `frontend`"
    );
    assert!(
        logs_core.iter().any(|l| l.contains("from `core` into active `evaluator` worktree")),
        "expected live-sync log for `core` -> `evaluator`: {logs_core:?}"
    );

    for wt in [&wt_b, &wt_c, &wt_d] {
        let _ = git_out(&tmp2.0, &["worktree", "remove", "--force", wt.to_str().unwrap()]);
        let _ = std::fs::remove_dir_all(wt);
    }
}

#[tokio::test]
async fn tb18_parked_early_integrator_waits_for_deps_before_acceptance_and_repair() {
    use crate::FileStore;
    use crate::live::Live;
    use std::sync::atomic::AtomicBool;
    use tm_core::WorkerOutcome;
    use tm_harness::{Freed, Session};

    let Some(py_mm) = std::process::Command::new("python3")
        .args(["-c", "import sys; print(f'{sys.version_info.major}.{sys.version_info.minor}')"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    else {
        return;
    };

    struct RepairableCliSession {
        worktree: PathBuf,
        follow_count: Arc<AtomicUsize>,
        saw_synced_deps_on_repair: Arc<AtomicBool>,
        last_prompt: Arc<Mutex<String>>,
    }
    #[async_trait]
    impl Session for RepairableCliSession {
        async fn follow_up(
            &mut self,
            text: String,
            events: mpsc::Sender<HarnessEvent>,
            _timeout: Duration,
        ) -> anyhow::Result<RunSummary> {
            self.follow_count.fetch_add(1, Ordering::SeqCst);
            *self.last_prompt.lock().unwrap() = text;
            let has_parser = self.worktree.join("calcx/parser.py").is_file();
            let has_eval = self.worktree.join("calcx/evaluator.py").is_file();
            if has_parser && has_eval {
                self.saw_synced_deps_on_repair.store(true, Ordering::SeqCst);
            }
            // Fix the bug in `calcx/cli.py`.
            std::fs::write(
                self.worktree.join("calcx/cli.py"),
                "from calcx.parser import parse\nfrom calcx.evaluator import eval_val\ndef run_cli() -> int:\n    return eval_val(parse('x'))\n",
            )?;
            let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:cli\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) })
        }
        async fn close(self: Box<Self>) -> Freed {
            Freed::default()
        }
    }

    struct EarlyFinishCliHarness {
        started: Arc<tokio::sync::Barrier>,
        cli_done_tx: tokio::sync::watch::Sender<bool>,
        cli_done_rx: tokio::sync::watch::Receiver<bool>,
        cli_buggy_first: bool,
        cli_fresh_calls: Arc<AtomicUsize>,
        cli_follow_calls: Arc<AtomicUsize>,
        saw_synced_deps_on_repair: Arc<AtomicBool>,
        last_repair_prompt: Arc<Mutex<String>>,
    }
    #[async_trait]
    impl Harness for EarlyFinishCliHarness {
        fn id(&self) -> &'static str {
            "tb18-parked-integrator"
        }
        async fn run(
            &self,
            task: WorkerTask,
            gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.run_kept(task, gate, events).await.0
        }
        async fn run_kept(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> (anyhow::Result<RunSummary>, Option<Box<dyn Session>>) {
            if task.brief.contains("Build unit `cli`") {
                let n = self.cli_fresh_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // All 3 units start concurrently in wave 1 via shared `calcx/contract.py`.
                    tokio::time::timeout(Duration::from_secs(5), self.started.wait())
                        .await
                        .expect("frontend, evaluator, and early-started cli must overlap");
                }
                let _ = std::fs::create_dir_all(task.cwd.join("calcx"));
                let body = if self.cli_buggy_first {
                    "from calcx.parser import parse\nfrom calcx.evaluator import eval_val\ndef run_cli() -> int:\n    _ = (parse, eval_val)\n    return 999\n"
                } else {
                    "from calcx.parser import parse\nfrom calcx.evaluator import eval_val\ndef run_cli() -> int:\n    return eval_val(parse('x'))\n"
                };
                let _ = std::fs::write(task.cwd.join("calcx/cli.py"), body);
                let _ = std::fs::write(
                    task.cwd.join("calcx/__main__.py"),
                    "from calcx.cli import run_cli\nprint(run_cli())\n",
                );
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:cli\n".into() }).await;
                let _ = self.cli_done_tx.send(true);
                let session: Box<dyn Session> = Box::new(RepairableCliSession {
                    worktree: task.cwd.clone(),
                    follow_count: self.cli_follow_calls.clone(),
                    saw_synced_deps_on_repair: self.saw_synced_deps_on_repair.clone(),
                    last_prompt: self.last_repair_prompt.clone(),
                });
                return (
                    Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) }),
                    Some(session),
                );
            }
            tokio::time::timeout(Duration::from_secs(5), self.started.wait())
                .await
                .expect("frontend, evaluator, and early-started cli must overlap");
            // Wait until `cli` has ALREADY finished its worker turn (plus a grace margin so any
            // unparked driver would prematurely run acceptance check & fail `cli` right here).
            let mut rx = self.cli_done_rx.clone();
            tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|&done| done))
                .await
                .expect("cli should finish first")
                .expect("watch channel open");
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = std::fs::create_dir_all(task.cwd.join("calcx"));
            if task.brief.contains("Build unit `frontend`") {
                let _ = std::fs::write(task.cwd.join("calcx/parser.py"), "def parse(expr: str) -> int:\n    return 42\n");
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:frontend\n".into() }).await;
            } else if task.brief.contains("Build unit `evaluator`") {
                let _ = std::fs::write(task.cwd.join("calcx/evaluator.py"), "def eval_val(x: int) -> int:\n    return x + 1\n");
                let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:evaluator\n".into() }).await;
            }
            (
                Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: Some(0.01), denied: 0, freed: None, requests: Some(1) }),
                None,
            )
        }
    }

    let make_plan = || Plan {
        kind: tm_core::ProjectKind::Cli,
        contracts: vec![
            ContractFile { path: "calcx/__init__.py".into(), content: "".into(), phase: 0 },
            ContractFile {
                path: "calcx/contract.py".into(),
                content: "class Token:\n    pass\nclass Expr:\n    pass\n".into(),
                phase: 0,
            },
            ContractFile {
                path: "tests/test_calcx_contract.py".into(),
                content: "from calcx.cli import run_cli\n\ndef test_calcx():\n    got = run_cli()\n    assert got == 43, f'expected 43, got {got}'\n\nif __name__ == '__main__':\n    test_calcx()\n".into(),
                phase: 0,
            },
        ],
        pages: vec![
            PagePlan {
                id: "frontend".into(),
                owned_glob: "calcx/parser.py".into(),
                brief: "Parse Token into Expr from calcx/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "evaluator".into(),
                owned_glob: "calcx/evaluator.py".into(),
                brief: "Evaluate Expr from calcx/contract.py.".into(),
                ..Default::default()
            },
            PagePlan {
                id: "cli".into(),
                owned_glob: "{calcx/cli.py,calcx/__main__.py}".into(),
                brief: "Build CLI using Token and Expr from calcx/contract.py.".into(),
                depends_on: vec!["frontend".into(), "evaluator".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let seed_offline_venv = |project: &Path, run_id: &str| -> bool {
        let venv = crate::run_directory(project, run_id).join("venv");
        let _ = std::fs::create_dir_all(venv.parent().unwrap());
        let ok = std::process::Command::new("python3")
            .args(["-m", "venv", &venv.display().to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return false;
        }
        let pytest_pkg = venv.join(format!("lib/python{py_mm}/site-packages/pytest"));
        std::fs::create_dir_all(&pytest_pkg).unwrap();
        std::fs::write(pytest_pkg.join("__init__.py"), "").unwrap();
        std::fs::write(
            pytest_pkg.join("__main__.py"),
            "import runpy\nrunpy.run_path('tests/test_calcx_contract.py', run_name='__main__')\n",
        )
        .unwrap();
        std::fs::write(venv.join(".taskmaster-deps"), crate::runtime::python_stamp(project)).unwrap();
        true
    };

    // Sub-case A: Early-started `cli` finishes first while `frontend` & `evaluator` are still
    // building -> parked (no premature acceptance check, no CheckFailed, no repair), checked once
    // both deps land, passes acceptance + final verify (incl. import-boundary rule) with 0 repairs!
    let tmp_ok = repo("tb18-parked-ok");
    if !seed_offline_venv(&tmp_ok.0, "parked-ok") {
        return;
    }
    let store_ok = Arc::new(FileStore::in_project(&tmp_ok.0));
    let live_ok = Arc::new(Live::new(store_ok.clone()));
    let (cli_done_tx_ok, cli_done_rx_ok) = tokio::sync::watch::channel(false);
    let h_ok = Arc::new(EarlyFinishCliHarness {
        started: Arc::new(tokio::sync::Barrier::new(3)),
        cli_done_tx: cli_done_tx_ok,
        cli_done_rx: cli_done_rx_ok,
        cli_buggy_first: false,
        cli_fresh_calls: Arc::new(AtomicUsize::new(0)),
        cli_follow_calls: Arc::new(AtomicUsize::new(0)),
        saw_synced_deps_on_repair: Arc::new(AtomicBool::new(false)),
        last_repair_prompt: Arc::new(Mutex::new(String::new())),
    });
    let harnesses_ok = Harnesses { master: h_ok.clone(), mid: h_ok.clone(), worker: h_ok.clone(), reviewer: h_ok.clone(), verifier: h_ok.clone() };
    let mut cfg_ok = config(&tmp_ok.0, make_plan(), true, 3);
    cfg_ok.run_id = "parked-ok".into();
    cfg_ok.store = Some(store_ok.clone());
    cfg_ok.live = Some(live_ok.clone());
    cfg_ok.checks = false;
    cfg_ok.runtime_checks = true;
    cfg_ok.code_mode = false;
    cfg_ok.browser = false;
    cfg_ok.offline = true;
    let out_ok = drive(cfg_ok, harnesses_ok).await.unwrap();
    assert_eq!(out_ok, Outcome::Finished { ok: true });
    assert_eq!(h_ok.cli_fresh_calls.load(Ordering::SeqCst), 1, "passing parked cli must run once with zero repairs");
    assert_eq!(h_ok.cli_follow_calls.load(Ordering::SeqCst), 0, "passing parked cli must not be sent to repair");

    let events_ok = Records::files(&tmp_ok.0).events("parked-ok").unwrap();
    assert!(
        !events_ok.iter().any(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::CheckFailed { .. } } if page == "cli")),
        "parked cli must never record CheckFailed while deps were unlanded: {events_ok:?}"
    );
    let idx_front = events_ok.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "frontend")).unwrap();
    let idx_eval = events_ok.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "evaluator")).unwrap();
    let idx_cli = events_ok.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "cli")).unwrap();
    assert!(idx_cli > idx_front && idx_cli > idx_eval, "cli must settle Passed strictly after both deps landed");

    // Sub-case B: Early-started `cli` has a real bug -> still parked while deps are unlanded (no
    // premature failure), then fails acceptance ONCE after both deps land, gets repaired ONCE on
    // the SAME open session with synced dep files present in its worktree, and passes!
    let tmp_fix = repo("tb18-parked-repair");
    if !seed_offline_venv(&tmp_fix.0, "parked-repair") {
        return;
    }
    let store_fix = Arc::new(FileStore::in_project(&tmp_fix.0));
    let live_fix = Arc::new(Live::new(store_fix.clone()));
    let (cli_done_tx_fix, cli_done_rx_fix) = tokio::sync::watch::channel(false);
    let h_fix = Arc::new(EarlyFinishCliHarness {
        started: Arc::new(tokio::sync::Barrier::new(3)),
        cli_done_tx: cli_done_tx_fix,
        cli_done_rx: cli_done_rx_fix,
        cli_buggy_first: true,
        cli_fresh_calls: Arc::new(AtomicUsize::new(0)),
        cli_follow_calls: Arc::new(AtomicUsize::new(0)),
        saw_synced_deps_on_repair: Arc::new(AtomicBool::new(false)),
        last_repair_prompt: Arc::new(Mutex::new(String::new())),
    });
    let harnesses_fix = Harnesses { master: h_fix.clone(), mid: h_fix.clone(), worker: h_fix.clone(), reviewer: h_fix.clone(), verifier: h_fix.clone() };
    let mut cfg_fix = config(&tmp_fix.0, make_plan(), true, 3);
    cfg_fix.run_id = "parked-repair".into();
    cfg_fix.store = Some(store_fix.clone());
    cfg_fix.live = Some(live_fix.clone());
    cfg_fix.checks = false;
    cfg_fix.runtime_checks = true;
    cfg_fix.code_mode = false;
    cfg_fix.browser = false;
    cfg_fix.offline = true;
    let out_fix = drive(cfg_fix, harnesses_fix).await.unwrap();
    assert_eq!(out_fix, Outcome::Finished { ok: true });
    assert_eq!(h_fix.cli_fresh_calls.load(Ordering::SeqCst), 1, "cli must only start one fresh session");
    assert_eq!(h_fix.cli_follow_calls.load(Ordering::SeqCst), 1, "failing parked cli must get exactly one same-session repair");
    assert!(
        h_fix.saw_synced_deps_on_repair.load(Ordering::SeqCst),
        "repaired cli's worktree must already contain synced frontend & evaluator files"
    );
    let repair_msg = h_fix.last_repair_prompt.lock().unwrap().clone();
    assert!(repair_msg.contains("expected 43, got 999"), "repair prompt must include real post-dep failure (not ImportError): {repair_msg}");

    let events_fix = Records::files(&tmp_fix.0).events("parked-repair").unwrap();
    let f_front = events_fix.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "frontend")).unwrap();
    let f_eval = events_fix.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "evaluator")).unwrap();
    let f_cli_fail = events_fix.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::CheckFailed { .. } } if page == "cli")).unwrap();
    let f_cli_pass = events_fix.iter().position(|e| matches!(e, Event::WorkerFinished { page, outcome: WorkerOutcome::Passed } if page == "cli")).unwrap();
    assert!(
        f_cli_fail > f_front && f_cli_fail > f_eval && f_cli_pass > f_cli_fail,
        "cli CheckFailed must occur ONLY after both deps landed, followed by Passed"
    );
}

#[tokio::test]
async fn focused_chrome_broken_image_rejects_noop_and_repairs_until_passing() {
    if crate::runtime::chrome().is_none() {
        eprintln!("no Chrome here; skipping");
        return;
    }
    let tmp = seeded("chrome-broken-img-loop");
    let plan = Plan {
        kind: tm_core::ProjectKind::Web,
        pages: vec![PagePlan {
            id: "app".into(),
            route: "/index.html".into(),
            owned_glob: "*".into(),
            brief: "Build index.html with a real loaded horse image.".into(),
            done: "index.html renders cleanly with all images loaded.".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    // Valid 1x1 RGB PNG bytes.
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
        0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
        0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
        0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    struct ChromeLoopFake {
        calls: Arc<Mutex<Vec<String>>>,
        turn: std::sync::atomic::AtomicUsize,
    }
    #[async_trait]
    impl Harness for ChromeLoopFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            let idx = self.turn.fetch_add(1, Ordering::SeqCst);
            let page_html = |img_src: &str| {
                format!(
                    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>HorseMatch</title>\
                     <style>body{{font-family:system-ui;margin:2rem;background:#faf7f2;color:#222}}img{{width:240px;height:180px;display:block}}button{{font:inherit}}</style></head>\
                     <body><h1>HorseMatch</h1><p>Meet horses near you with verified photography.</p>\
                     <img src=\"{img_src}\" alt=\"Thunder\" width=\"240\" height=\"180\">\
                     <button type=\"button\">Like</button></body></html>\n"
                )
            };
            if idx == 0 {
                // Attempt 1: initial build references a 404 image URL.
                std::fs::write(task.cwd.join("index.html"), page_html("/missing-horse-404.jpg"))?;
            } else if idx == 1 {
                // Attempt 2: repair #1 makes NO file edits (must be rejected, never counted as Passed).
            } else {
                // Attempt 3: repair #2 provides a valid local PNG and updates index.html.
                std::fs::write(task.cwd.join("horse.png"), PNG_1X1)?;
                std::fs::write(task.cwd.join("index.html"), page_html("/horse.png"))?;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE page:app\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let calls = Arc::new(Mutex::new(Vec::new()));
    let h: Arc<dyn Harness> = Arc::new(ChromeLoopFake {
        calls: calls.clone(),
        turn: std::sync::atomic::AtomicUsize::new(0),
    });
    let harnesses = Harnesses { master: h.clone(), mid: h.clone(), worker: h.clone(), reviewer: h.clone(), verifier: h };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "chrome-loop".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = true;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let seen_calls = calls.lock().unwrap().clone();
    assert_eq!(seen_calls.len(), 3, "expected initial build + rejected noop repair + real fix: {}", seen_calls.len());
    assert!(
        seen_calls[1].contains("missing-horse-404.jpg"),
        "first repair must receive the Chrome broken-image diagnostic:\n{}",
        seen_calls[1]
    );
    assert!(
        seen_calls[2].contains("The repair changed none of your files"),
        "second repair must know its prior no-op repair was rejected:\n{}",
        seen_calls[2]
    );
    let final_html = read(&tmp.0.join("index.html"));
    assert!(final_html.contains("/horse.png") && !final_html.contains("missing-horse-404.jpg"), "{final_html}");
}

#[tokio::test]
async fn invalid_file_path_flag_repairs_locked_non_test_file_without_crashing() {
    let tmp = seeded("invalid-flag-key");
    let plan = Plan {
        kind: tm_core::ProjectKind::Cli,
        summary: "Test invalid file-path flags".into(),
        contracts: vec![ContractFile {
            path: "package.json".into(),
            content: "{\"name\":\"app\",\"scripts\":{\"test\":\"node --test tests/\"}}\n".into(),
            phase: 0,
        }],
        pages: vec![PagePlan {
            id: "core".into(),
            owned_glob: "src/*.js".into(),
            brief: "Implement src/app.js.".into(),
            done: "src/app.js exists and tests pass.".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct InvalidFlagFake {
        worker_calls: Mutex<Vec<String>>,
        shared_repaired: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Harness for InvalidFlagFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if task.brief.contains("Shared files this run wrote fail") {
                self.shared_repaired.store(true, Ordering::SeqCst);
                std::fs::write(
                    task.cwd.join("package.json"),
                    "{\"name\":\"app\",\"scripts\":{\"test\":\"node --test\"}}\n",
                )?;
                let _ = events.send(HarnessEvent::Text { text: "fixed package.json".into() }).await;
            } else {
                let n = {
                    let mut log = self.worker_calls.lock().unwrap();
                    log.push(task.brief.clone());
                    log.len()
                };
                if n == 1 {
                    let _ = events
                        .send(HarnessEvent::Text {
                            text: r#"{"flag":{"key":"package.json","issue":"test script points to bare directory"}}"#.into(),
                        })
                        .await;
                } else {
                    std::fs::create_dir_all(task.cwd.join("src"))?;
                    std::fs::write(task.cwd.join("src/app.js"), "export const ok = true;\n")?;
                    let _ = events.send(HarnessEvent::Text { text: "RELEASE unit:core\n".into() }).await;
                }
            }
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h = Arc::new(InvalidFlagFake {
        worker_calls: Mutex::new(Vec::new()),
        shared_repaired: std::sync::atomic::AtomicBool::new(false),
    });
    let h_dyn: Arc<dyn Harness> = h.clone();
    let harnesses = Harnesses {
        master: h_dyn.clone(),
        mid: h_dyn.clone(),
        worker: h_dyn.clone(),
        reviewer: h_dyn.clone(),
        verifier: h_dyn,
    };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "invalid-flag-1".into();
    cfg.checks = false;
    cfg.runtime_checks = false;
    cfg.code_mode = false;
    cfg.browser = false;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    assert!(h.shared_repaired.load(Ordering::SeqCst), "expected Master repair_shared on locked package.json");
    assert!(
        read(&tmp.0.join("package.json")).contains("\"node --test\""),
        "locked package.json must be fixed by Master"
    );
    let calls = h.worker_calls.lock().unwrap();
    assert_eq!(calls.len(), 2, "expected flag attempt + follow-up build attempt: {calls:#?}");
    assert!(calls[1].contains("Locked shared file `package.json`"), "{}", calls[1]);
}

#[tokio::test]
async fn persistent_ui_audit_finding_keeps_failing_until_fixed() {
    if crate::runtime::chrome().is_none() {
        eprintln!("no Chrome or Chromium installed; skipping");
        return;
    }
    let tmp = seeded("no-ui-waiver");
    let plan = Plan {
        kind: tm_core::ProjectKind::Web,
        summary: "Loop repairs on persistent UI audit defect without waiving after 1 attempt".into(),
        pages: vec![PagePlan {
            id: "app".into(),
            owned_glob: "{index.html}".into(),
            route: "/".into(),
            brief: "Create accessible index.html with descriptive button label and heading.".into(),
            done: "Page passes UI audit cleanly.".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    struct PersistentUiBugFake {
        turn: AtomicUsize,
        calls: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl Harness for PersistentUiBugFake {
        fn id(&self) -> &'static str {
            "antigravity"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.lock().unwrap().push(task.brief.clone());
            let idx = self.turn.fetch_add(1, Ordering::SeqCst);
            if idx < 2 {
                // Attempt 0 (build) and Attempt 1 (first repair) include visible text (so NOT
                // BLANK_PAGE), omit an accessible <h1>, and render an unlabelled <button>,
                // triggering non-CRITICAL UI audit checks ([h1], [label]).
                std::fs::write(
                    task.cwd.join("index.html"),
                    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Shop</title>\
                     <style>body{font-family:system-ui;margin:2rem;color:#222}button{font:inherit}</style></head>\
                     <body><main><p>Browse the catalog below.</p><button type=\"button\"></button></main></body></html>\n",
                )?;
            } else {
                // Attempt 2 (second repair) fixes BOTH the heading and the button label.
                std::fs::write(
                    task.cwd.join("index.html"),
                    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Shop</title>\
                     <style>body{font-family:system-ui;margin:2rem;color:#222}button{font:inherit}</style></head>\
                     <body><main><h1>Shop Catalog</h1><p>Browse items below.</p><button type=\"button\">Add Item</button></main></body></html>\n",
                )?;
            }
            let _ = events.send(HarnessEvent::Text { text: "RELEASE page:app\n".into() }).await;
            Ok(RunSummary { ok: true, usage: Usage::default(), cost_usd: None, denied: 0, freed: None, requests: Some(1) })
        }
    }

    let h = Arc::new(PersistentUiBugFake {
        turn: AtomicUsize::new(0),
        calls: Mutex::new(Vec::new()),
    });
    let h_dyn: Arc<dyn Harness> = h.clone();
    let harnesses = Harnesses {
        master: h_dyn.clone(),
        mid: h_dyn.clone(),
        worker: h_dyn.clone(),
        reviewer: h_dyn.clone(),
        verifier: h_dyn,
    };
    let mut cfg = config(&tmp.0, plan, true, 1);
    cfg.run_id = "no-ui-waiver-1".into();
    cfg.checks = false;
    cfg.runtime_checks = true;
    cfg.code_mode = false;
    cfg.browser = true;

    assert_eq!(drive(cfg, harnesses).await.unwrap(), Outcome::Finished { ok: true });
    let calls = h.calls.lock().unwrap();
    assert_eq!(
        calls.len(),
        3,
        "must not waive non-critical UI audit finding after 1 repair; expected build + 2 repairs: {calls:#?}"
    );
    assert!(read(&tmp.0.join("index.html")).contains("Add Item"));
}

#[tokio::test]
async fn rsi_endpoints_scrub_secrets_and_enforce_explicit_consent() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_raw(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{auth}\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, body.to_string())
    }

    let tmp = repo("rsi-http");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(opts).await.unwrap();
    let addr = server
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let (_, paired_raw) =
        call_raw(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let paired: serde_json::Value = serde_json::from_str(&paired_raw).unwrap();
    let token = paired["token"].as_str().unwrap().to_string();

    // 1. Draft endpoint returns a redacted preview and clickable pre-filled URL.
    let (st_draft, raw_draft) = call_raw(
        &addr,
        Some(&token),
        "POST",
        "/api/rsi/draft",
        Some(serde_json::json!({
            "kind": "run",
            "error": "agent failed with bearer sk-testsecret987654321"
        })),
    )
    .await;
    assert_eq!(st_draft, 200, "draft failed: {raw_draft}");
    let draft: serde_json::Value = serde_json::from_str(&raw_draft).unwrap();
    assert_eq!(draft["repo"], "narensen/Taskmaster");
    assert_eq!(draft["ask_on_error"], true);
    assert!(!raw_draft.contains("sk-testsecret987654321"), "secret leaked in draft: {raw_draft}");
    assert!(
        draft["github_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("https://github.com/narensen/Taskmaster/issues/new?"))
    );

    // 2. Report endpoint must refuse submission when consent is false or omitted.
    let (st_no_consent, raw_no_consent) = call_raw(
        &addr,
        Some(&token),
        "POST",
        "/api/rsi/report",
        Some(serde_json::json!({
            "repo": "narensen/Taskmaster",
            "title": "Test bug",
            "body": "Test details",
            "consent": false
        })),
    )
    .await;
    assert_eq!(st_no_consent, 400, "expected 400 without consent: {raw_no_consent}");
    assert!(raw_no_consent.contains("consent"), "{raw_no_consent}");
}

#[tokio::test]
async fn computer_session_sse_stream_pushes_named_events_and_terminal_snapshot() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let tmp = repo("comp-sse-http");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(opts).await.unwrap();
    let addr = server
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();

    let mut pair_stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let pair_body = serde_json::json!({ "code": code }).to_string();
    let pair_req = format!(
        "POST /api/pair HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{pair_body}",
        pair_body.len()
    );
    pair_stream.write_all(pair_req.as_bytes()).await.unwrap();
    let mut pair_raw = String::new();
    pair_stream.read_to_string(&mut pair_raw).await.unwrap();
    let (_, pair_json_str) = pair_raw.split_once("\r\n\r\n").unwrap();
    let token = serde_json::from_str::<serde_json::Value>(pair_json_str).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    server.computer_team().insert_test_running_session("s-sse-http");

    let mut sse_stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let sse_req = format!(
        "GET /api/computer/sessions/s-sse-http/stream?token={token} HTTP/1.1\r\nhost: {addr}\r\naccept: text/event-stream\r\nconnection: close\r\n\r\n"
    );
    sse_stream.write_all(sse_req.as_bytes()).await.unwrap();

    // Wait briefly for initial snapshot to flush, then broadcast real events + completion.
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    server.computer_team().emit_test_stream_sequence("s-sse-http");

    let mut sse_raw = String::new();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        sse_stream.read_to_string(&mut sse_raw),
    )
    .await;

    assert!(sse_raw.contains("200 OK"), "{sse_raw}");
    assert!(sse_raw.contains("text/event-stream"), "{sse_raw}");
    assert!(sse_raw.contains("event: snapshot"), "{sse_raw}");
    assert!(sse_raw.contains("event: text_delta"), "{sse_raw}");
    assert!(sse_raw.contains("event: ui_preview"), "{sse_raw}");
    assert!(sse_raw.contains("Live Stream Token"), "{sse_raw}");
}

#[tokio::test]
async fn phase4_auth_mesh_portals_shares_tree_hooks_plugins_mcp_eval_and_errorography() {
    async fn call_raw(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (code, body_out.to_string())
    }

    let dir = repo("phase4-full");
    std::fs::write(dir.0.join("README.md"), "# phase4\n").unwrap();
    git_out(&dir.0, &["add", "."]);
    git_out(&dir.0, &["commit", "-m", "init"]);

    // Seed a deterministic hook in taskmaster.yaml + a .claude-plugin bundle + a mini native eval suite.
    std::fs::write(
        dir.0.join("taskmaster.yaml"),
        "setup: echo hi\nhooks:\n  pre_merge:\n    - name: ok-hook\n      command: echo hook-ran\n      fail_mode: block\n",
    )
    .unwrap();
    let plugin_dir = dir.0.join(".claude/plugins/demo-plugin");
    std::fs::create_dir_all(plugin_dir.join(".claude-plugin")).unwrap();
    std::fs::create_dir_all(plugin_dir.join("skills/lint-guard")).unwrap();
    std::fs::write(
        plugin_dir.join(".claude-plugin/plugin.json"),
        r#"{"name":"demo-plugin","version":"1.2.0","description":"Demo Claude plugin"}"#,
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join("skills/lint-guard/SKILL.md"),
        "---\nname: lint-guard\ndescription: Keep lint green\nallowed-tools: [bash, read]\n---\nRun lint.\n",
    )
    .unwrap();
    let eval_task_dir = dir.0.join("bench/suite/t-pass");
    std::fs::create_dir_all(&eval_task_dir).unwrap();
    std::fs::write(
        eval_task_dir.join("task.json"),
        serde_json::json!({
            "id": "t-pass",
            "category": "cli",
            "language": "sh",
            "difficulty": "easy",
            "prompt": "Create answer.txt containing ok",
            "starter_files": { "answer.txt": "todo\n" },
            "hidden_test_file": "check.sh",
            "hidden_test_content": "#!/bin/sh\ngrep -qx ok answer.txt\n",
            "hidden_test_command": ["sh", "check.sh"]
        })
        .to_string(),
    )
    .unwrap();

    // Seed one finished run for session tree, compaction, portal & share tests.
    let records = crate::store::Records::files(&dir.0);
    let req = crate::RunRequest {
        prompt: Some("Phase 4 test run".into()),
        ..Default::default()
    };
    records.save_request("p4-run", &req).unwrap();
    records
        .save_status("p4-run", &serde_json::json!({ "phase": "done", "updated_at": "2026-12-07T00:00:00Z" }))
        .unwrap();

    let auth = Arc::new(crate::PairingAuth::new(crate::store::Records::files(&dir.0)).unwrap());
    let options = crate::api::ServerOptions::new(&dir.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();

    // 1. Direct Owner Auth setup, password login, bearer access, session listing & logout revocation.
    let (st, raw) = call_raw(&addr, None, "GET", "/api/auth/status", None).await;
    assert_eq!(st, 200, "{raw}");
    let st_json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(st_json["configured"], false);

    let (st, raw) = call_raw(
        &addr,
        None,
        "POST",
        "/api/auth/setup",
        Some(serde_json::json!({
            "username": "naren",
            "password": "remote-control-password",
            "public_url": "https://tm.example.com"
        })),
    )
    .await;
    assert_eq!(st, 200, "{raw}");
    let setup_json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let owner_tok = setup_json["token"].as_str().unwrap().to_string();
    assert!(owner_tok.starts_with("tms_"));

    let (bad_st, _) = call_raw(
        &addr,
        None,
        "POST",
        "/api/auth/login",
        Some(serde_json::json!({ "username": "naren", "password": "wrong-password" })),
    )
    .await;
    assert_eq!(bad_st, 401);

    let (ok_st, login_raw) = call_raw(
        &addr,
        None,
        "POST",
        "/api/auth/login",
        Some(serde_json::json!({ "username": "naren", "password": "remote-control-password" })),
    )
    .await;
    assert_eq!(ok_st, 200, "{login_raw}");
    let login_tok = serde_json::from_str::<serde_json::Value>(&login_raw).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // Owner bearer token reaches authenticated routes and Connect shows public_url.
    let (st, conn_raw) = call_raw(&addr, Some(&login_tok), "GET", "/api/connect", None).await;
    assert_eq!(st, 200, "{conn_raw}");
    assert!(conn_raw.contains("https://tm.example.com"));

    // Logout revokes login_tok immediately.
    let (st, _) = call_raw(&addr, Some(&login_tok), "POST", "/api/auth/logout", Some(serde_json::json!({}))).await;
    assert_eq!(st, 200);
    let (revoked_st, _) = call_raw(&addr, Some(&login_tok), "GET", "/api/connect", None).await;
    assert_eq!(revoked_st, 401);

    // 2. Self-Hosted Orbs: enroll -> register -> dispatch -> NAT-safe poll -> report.
    let (st, enr_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/runners/enroll",
        Some(serde_json::json!({ "label": "gpu-orb" })),
    )
    .await;
    assert_eq!(st, 200, "{enr_raw}");
    let enroll_tok = serde_json::from_str::<serde_json::Value>(&enr_raw).unwrap()["enrollment"]["token"]
        .as_str()
        .unwrap()
        .to_string();

    let (st, reg_raw) = call_raw(
        &addr,
        None,
        "POST",
        "/api/runners/register",
        Some(serde_json::json!({
            "enrollment_token": enroll_tok,
            "name": "gpu-orb",
            "os": "linux",
            "arch": "x86_64",
            "cpus": 16
        })),
    )
    .await;
    assert_eq!(st, 200, "{reg_raw}");
    let reg_json: serde_json::Value = serde_json::from_str(&reg_raw).unwrap();
    let runner_id = reg_json["runner"]["id"].as_str().unwrap().to_string();
    let runner_tok = reg_json["runner_token"].as_str().unwrap().to_string();

    let (st, disp_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        &format!("/api/runners/{runner_id}/dispatch"),
        Some(serde_json::json!({ "prompt": "Build release" })),
    )
    .await;
    assert_eq!(st, 200, "{disp_raw}");
    let job_id = serde_json::from_str::<serde_json::Value>(&disp_raw).unwrap()["job"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st, poll_raw) = call_raw(
        &addr,
        Some(&runner_tok),
        "POST",
        &format!("/api/runners/{runner_id}/jobs/poll"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(st, 200, "{poll_raw}");
    assert!(poll_raw.contains(&job_id));

    let (st, _) = call_raw(
        &addr,
        Some(&runner_tok),
        "POST",
        &format!("/api/runners/{runner_id}/jobs/{job_id}/report"),
        Some(serde_json::json!({ "status": "done", "exit_code": 0, "output": "ok" })),
    )
    .await;
    assert_eq!(st, 200);

    // 3. Preview portal & signed trajectory share + security checks.
    let (st, portal_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/runs/p4-run/preview/portal",
        Some(serde_json::json!({ "label": "Demo" })),
    )
    .await;
    assert_eq!(st, 200, "{portal_raw}");
    let portal_id = serde_json::from_str::<serde_json::Value>(&portal_raw).unwrap()["portal"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, _) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        &format!("/api/runs/p4-run/preview/portals/{portal_id}/revoke"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(st, 200);

    let (st, share_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/runs/p4-run/share",
        Some(serde_json::json!({ "title": "Shared P4" })),
    )
    .await;
    assert_eq!(st, 200, "{share_raw}");
    let share_json: serde_json::Value = serde_json::from_str(&share_raw).unwrap();
    let share_id = share_json["share"]["id"].as_str().unwrap();
    let share_sig = share_json["share"]["signature"].as_str().unwrap();

    let (st, pub_raw) = call_raw(&addr, None, "GET", &format!("/api/share/{share_id}?sig={share_sig}"), None).await;
    assert_eq!(st, 200, "{pub_raw}");
    assert!(pub_raw.contains("Shared P4"));
    let (bad_sig_st, _) = call_raw(&addr, None, "GET", &format!("/api/share/{share_id}?sig=tampered"), None).await;
    assert_eq!(bad_sig_st, 404);

    // 4. Session Tree & Smart Context Compaction.
    let (st, cmp_raw) = call_raw(&addr, Some(&owner_tok), "POST", "/api/runs/p4-run/compact", Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{cmp_raw}");
    let (st, tree_raw) = call_raw(&addr, Some(&owner_tok), "GET", "/api/runs/p4-run/tree", None).await;
    assert_eq!(st, 200, "{tree_raw}");
    assert!(tree_raw.contains("p4-run"));

    // 5. Hooks trust gate + execution, .claude-plugin discovery, HTTP MCP upsert, Eval runner & Open Errorography.
    let (st, hooks_raw) = call_raw(&addr, Some(&owner_tok), "GET", "/api/hooks", None).await;
    assert_eq!(st, 200, "{hooks_raw}");
    let hooks_json: serde_json::Value = serde_json::from_str(&hooks_raw).unwrap();
    assert_eq!(hooks_json["trusted"], false);
    let hash = hooks_json["hash"].as_str().unwrap().to_string();
    let (untrusted_st, _) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/hooks/test",
        Some(serde_json::json!({ "event": "pre_merge" })),
    )
    .await;
    assert_eq!(untrusted_st, 403);
    let (st, _) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/project-config/trust",
        Some(serde_json::json!({ "hash": hash })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, run_hook_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/hooks/test",
        Some(serde_json::json!({ "event": "pre_merge" })),
    )
    .await;
    assert_eq!(st, 200, "{run_hook_raw}");
    assert!(run_hook_raw.contains("hook-ran"));

    let (st, plugins_raw) = call_raw(&addr, Some(&owner_tok), "GET", "/api/plugins", None).await;
    assert_eq!(st, 200, "{plugins_raw}");
    assert!(plugins_raw.contains("demo-plugin"));
    assert!(plugins_raw.contains("lint-guard"));

    let (st, mcp_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/mcp",
        Some(serde_json::json!({
            "name": "remote-linear",
            "transport": "http",
            "url": "https://mcp.linear.app/mcp"
        })),
    )
    .await;
    assert_eq!(st, 200, "{mcp_raw}");

    let (st, eval_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/eval/run",
        Some(serde_json::json!({ "command": "echo ok > answer.txt" })),
    )
    .await;
    assert_eq!(st, 200, "{eval_raw}");
    let eval_json: serde_json::Value = serde_json::from_str(&eval_raw).unwrap();
    assert_eq!(eval_json["run"]["passed"], 1);
    assert_eq!(eval_json["run"]["total"], 1);

    let (st, err_sync_raw) = call_raw(
        &addr,
        Some(&owner_tok),
        "POST",
        "/api/errorography/sync",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(st, 200, "{err_sync_raw}");

    drop(server);
}

#[tokio::test]
async fn t3_inspired_etag_thought_preview_pressure_and_mcp_gateway_round_trip() {
    use tm_dictionary::{Extension, Grant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> (u16, Option<String>, String) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let etag = head.lines().skip(1).find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim().eq_ignore_ascii_case("etag").then(|| v.trim().to_string())
        });
        (code, etag, body_out.to_string())
    }

    let tmp = seeded("t3-perf-mcp");
    let head_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["branch", "taskmaster/t3-perf"]);
    let records = Records::files(&tmp.0);
    records.save_events("t3-perf", &[tm_core::Event::PlanReady(plan(&[("a", &[])]))]).unwrap();
    records
        .save_meta(
            "t3-perf",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/t3-perf".into()),
                base: Some(head_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();

    // Seed a long `thought` entry (> 1200 bytes) in the live transcript.
    let live = Arc::new(crate::live::Live::new(Arc::new(crate::store::FileStore::in_project(&tmp.0))));
    let tag = serde_json::json!({ "id": "page:a", "role": "worker", "page": "a", "call": 1, "harness": "fixture" });
    let long_thought = "Reasoning step ".repeat(90);
    live.push("t3-perf", &tag, "start", serde_json::json!({}));
    live.push("t3-perf", &tag, "thought", serde_json::json!({ "text": long_thought }));
    live.push("t3-perf", &tag, "end", serde_json::json!({ "ok": true }));
    live.flush("t3-perf");

    // Seed a local `.mcp.json` containing a secret literal to test discovery & import vaulting.
    std::fs::write(
        tmp.0.join(".mcp.json"),
        serde_json::json!({
            "mcpServers": {
                "proj-sentry": {
                    "command": "npx",
                    "args": ["-y", "@acme/mcp-sentry"],
                    "env": {
                        "SENTRY_TOKEN": "sntrys-top-secret-import-test",
                        "ENV_TEMPLATE": "${MCP_HOST_VAR:-default-host}"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, _, paired_raw) = call_http(&addr, None, "POST", "/api/pair", &[], Some(serde_json::json!({ "code": code }))).await;
    let tok = serde_json::from_str::<serde_json::Value>(&paired_raw).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. Thought preview compaction + full hydration + ETag 304 on agents, diff, and files.
    let (st, etag_agents, agents_raw) = call_http(&addr, Some(&tok), "GET", "/api/runs/t3-perf/agents?window=recent", &[], None).await;
    assert_eq!(st, 200, "{agents_raw}");
    let etag_agents = etag_agents.expect("agents must include ETag");
    assert!(etag_agents.starts_with("W/\""), "{etag_agents}");
    let agents_json: serde_json::Value = serde_json::from_str(&agents_raw).unwrap();
    let thought = agents_json["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "thought")
        .expect("compacted thought entry");
    assert_eq!(thought["body_omitted"], true);
    assert!(thought["text_bytes"].as_u64().unwrap() > 1000);
    assert!(thought["text"].as_str().unwrap().chars().count() <= 365);
    let body_idx = thought["body_index"].as_u64().unwrap();

    let (st304, _, empty_body) = call_http(
        &addr,
        Some(&tok),
        "GET",
        "/api/runs/t3-perf/agents?window=recent",
        &[("If-None-Match", &etag_agents)],
        None,
    )
    .await;
    assert_eq!(st304, 304);
    assert!(empty_body.is_empty());

    let (st, _, hydrated_raw) = call_http(&addr, Some(&tok), "GET", &format!("/api/runs/t3-perf/agents/{body_idx}"), &[], None).await;
    assert_eq!(st, 200, "{hydrated_raw}");
    let hydrated: serde_json::Value = serde_json::from_str(&hydrated_raw).unwrap();
    assert_eq!(hydrated["text"].as_str().unwrap().len(), long_thought.len());

    for path in ["/api/runs/t3-perf/diff", "/api/files"] {
        let (st, etag, body) = call_http(&addr, Some(&tok), "GET", path, &[], None).await;
        assert_eq!(st, 200, "{path}: {body}");
        let etag = etag.unwrap_or_else(|| panic!("{path} missing ETag"));
        let (st_not_mod, _, cached_body) = call_http(&addr, Some(&tok), "GET", path, &[("If-None-Match", &etag)], None).await;
        assert_eq!(st_not_mod, 304, "{path} did not return 304 on matching ETag");
        assert!(cached_body.is_empty());
    }

    // 2. Host pressure endpoint returns structured CPU/memory/disk summary.
    let (st, _, pressure_raw) = call_http(&addr, Some(&tok), "GET", "/api/ops/pressure", &[], None).await;
    assert_eq!(st, 200, "{pressure_raw}");
    let pressure_json: serde_json::Value = serde_json::from_str(&pressure_raw).unwrap();
    let p = &pressure_json["pressure"];
    assert!(p["overall"].is_string(), "{pressure_raw}");
    assert!(p["cpu"].is_string(), "{pressure_raw}");
    assert!(p["memory"].is_string(), "{pressure_raw}");
    assert!(p["disk"].is_string(), "{pressure_raw}");

    // 3. Project MCP discovery hides raw secret values; import vaults secret and saves server.
    let (st, _, disc_raw) = call_http(&addr, Some(&tok), "GET", "/api/mcp/discover", &[], None).await;
    assert_eq!(st, 200, "{disc_raw}");
    assert!(!disc_raw.contains("sntrys-top-secret-import-test"));
    let disc_json: serde_json::Value = serde_json::from_str(&disc_raw).unwrap();
    let discovered = disc_json["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "proj-sentry")
        .expect("proj-sentry discovered from .mcp.json");
    assert!(discovered["env_keys"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k == "SENTRY_TOKEN"));

    let (st, _, imp_raw) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/mcp/import",
        &[],
        Some(serde_json::json!({ "source": discovered["source"], "name": "proj-sentry" })),
    )
    .await;
    assert_eq!(st, 200, "{imp_raw}");
    assert!(!imp_raw.contains("sntrys-top-secret-import-test"));
    let (st, _, list_raw) = call_http(&addr, Some(&tok), "GET", "/api/mcp", &[], None).await;
    assert_eq!(st, 200, "{list_raw}");
    assert!(list_raw.contains("proj-sentry"));
    assert!(!list_raw.contains("sntrys-top-secret-import-test"));

    // 4. Local /mcp/up/{name} JSON-RPC gateway + AgentTools mcp_servers_read / mcp_server_update.
    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock_listener.local_addr().unwrap().port();
    let mock_srv = tokio::spawn(async move {
        if let Ok((mut conn, _)) = mock_listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = conn.read(&mut buf).await.unwrap_or(0);
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            let saw_header = req_text.to_ascii_lowercase().contains("x-gateway-check: from-default");
            let resp_body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 7,
                "result": { "ok": true, "sawHeader": saw_header }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = conn.write_all(resp.as_bytes()).await;
        }
    });

    let tools = crate::agent_tools::AgentTools::new(
        tmp.0.clone(),
        live.clone(),
        tm_harness::harness("claude").unwrap(),
        None,
    );
    let worker = Grant { run: "t3-perf".into(), page: "a".into(), unit: String::new() };
    let up = tools
        .call(
            &worker,
            "mcp_server_update",
            &serde_json::json!({
                "name": "local-echo",
                "transport": "http",
                "url": format!("http://127.0.0.1:{mock_port}/rpc"),
                "headers": { "X-Gateway-Check": "${TM_MISSING_TEST_HDR:-from-default}" }
            }),
        )
        .await
        .unwrap();
    assert_ne!(up["isError"], true, "{up:?}");

    let read_res = tools.call(&worker, "mcp_servers_read", &serde_json::json!({})).await.unwrap();
    let read_text = read_res["content"][0]["text"].as_str().unwrap();
    assert!(read_text.contains("local-echo"), "{read_text}");
    assert!(read_text.contains(&format!("http://127.0.0.1:{mock_port}/rpc")), "{read_text}");
    assert!(!read_text.contains("X-Gateway-Check"), "{read_text}");

    let (st, _, gw_raw) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/mcp/up/local-echo",
        &[],
        Some(serde_json::json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} })),
    )
    .await;
    assert_eq!(st, 200, "{gw_raw}");
    let gw_json: serde_json::Value = serde_json::from_str(&gw_raw).unwrap();
    assert_eq!(gw_json["result"]["ok"], true);
    assert_eq!(gw_json["result"]["sawHeader"], true);

    let _ = mock_srv.await;
    drop(server);
}

#[tokio::test]
async fn phase1_workflow_child_completion_approval_cancel_dedupe_recovery_and_events() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Notify;

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    struct ControlledWorkflowHarness {
        gate_release: Arc<Notify>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Harness for ControlledWorkflowHarness {
        fn id(&self) -> &'static str {
            "claude"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let prompt = &task.brief;
            if prompt.contains("HOLD_UNTIL_RELEASE") {
                self.gate_release.notified().await;
            }
            if prompt.contains("FORCE_FAIL") {
                let _ = events
                    .send(HarnessEvent::Text {
                        text: "simulated failure".into(),
                    })
                    .await;
                return Ok(RunSummary {
                    ok: false,
                    usage: Usage::default(),
                    cost_usd: Some(0.0),
                    denied: 0,
                    freed: None,
                    requests: None,
                });
            }
            if prompt.contains("owned_glob") || prompt.contains("JSON plan") || prompt.contains("Return ONLY a JSON object") {
                let p = serde_json::to_string(&plan(&[("a", &[])])).unwrap();
                let _ = events.send(HarnessEvent::Text { text: p }).await;
                return Ok(RunSummary {
                    ok: true,
                    usage: Usage::default(),
                    cost_usd: Some(0.0),
                    denied: 0,
                    freed: None,
                    requests: None,
                });
            }
            let file = task.cwd.join("app/a/page.ts");
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&file, "export const workflowOk = true;\n")?;
            let _ = events
                .send(HarnessEvent::Text {
                    text: "Implemented page a.".into(),
                })
                .await;
            Ok(RunSummary {
                ok: true,
                usage: Usage::default(),
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = repo("phase1-workflows");
    let release = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    {
        let r = release.clone();
        let c = calls.clone();
        options.harness = Arc::new(move |_| {
            Ok(Arc::new(ControlledWorkflowHarness {
                gate_release: r.clone(),
                calls: c.clone(),
            }) as Arc<dyn Harness>)
        });
    }
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", &[], Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    // Configure default provider seats so workflow `run` steps can launch child runs.
    let (st, set_res) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/settings",
        &[],
        Some(serde_json::json!({
            "roles": {
                "master": "claude",
                "mid": "claude",
                "worker": "claude",
                "reviewer": "claude",
                "verifier": "claude"
            }
        })),
    )
    .await;
    assert_eq!(st, 200, "{set_res}");

    // 1. Delayed child run -> on_success shell MUST NOT run until child finishes!
    let marker_ok = tmp.0.join("wf_after_child.txt");
    let (st, created) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "Build then marker",
            "trigger": "manual",
            "steps": [
                { "kind": "run", "command_or_prompt": "HOLD_UNTIL_RELEASE build app/a/page.ts", "auto_approve": true },
                { "kind": "shell", "command_or_prompt": format!("echo done >> {}", marker_ok.display()), "condition": "on_success" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created}");
    let wf_id = created["workflow"]["id"].as_str().unwrap().to_string();

    let (st, run_res) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/workflows/{wf_id}/trigger"),
        &[],
        Some(serde_json::json!({ "dedupe_key": "manual-delay-1" })),
    )
    .await;
    assert_eq!(st, 200, "{run_res}");
    let exec_id = run_res["execution"]["id"].as_str().unwrap().to_string();
    assert_eq!(run_res["execution"]["status"], "waiting_child", "{run_res}");
    assert!(run_res["execution"]["steps"][0]["child_run_id"].as_str().is_some());
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !marker_ok.exists(),
        "on_success shell step ran prematurely while child run was still active!"
    );

    // Duplicate trigger with the same dedupe_key MUST NOT start a second execution.
    let (st, dup_res) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/workflows/{wf_id}/trigger"),
        &[],
        Some(serde_json::json!({ "dedupe_key": "manual-delay-1" })),
    )
    .await;
    assert_eq!(st, 200, "{dup_res}");
    assert_eq!(dup_res["deduplicated"], true);
    assert_eq!(dup_res["execution"]["id"], exec_id);

    // Release the delayed child run and verify workflow settles to `ok` and creates marker ONCE.
    release.notify_waiters();
    let mut final_log = serde_json::Value::Null;
    for _ in 0..80 {
        let (_, wfs) = call_http(&addr, Some(&tok), "GET", "/api/workflows", &[], None).await;
        if let Some(found) = wfs["logs"]
            .as_array()
            .and_then(|arr| arr.iter().find(|l| l["id"] == exec_id))
            && found["status"] == "ok"
        {
            final_log = found.clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(final_log["status"], "ok", "workflow did not finish after child completed: {final_log}");
    assert_eq!(final_log["steps"][0]["child_outcome"], "done");
    assert_eq!(final_log["steps"][1]["status"], "ok");
    let marker_lines: Vec<String> = std::fs::read_to_string(&marker_ok)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(marker_lines, vec!["done"]);

    // 2. Approval pause (`auto_approve: false`): waits in `waiting_approval` until approved.
    let marker_approve = tmp.0.join("wf_after_approve.txt");
    let (st, created_appr) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "Approve gate",
            "trigger": "manual",
            "steps": [
                { "kind": "run", "command_or_prompt": "plan page a", "auto_approve": false },
                { "kind": "shell", "command_or_prompt": format!("echo approved > {}", marker_approve.display()), "condition": "on_success" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created_appr}");
    let appr_wf_id = created_appr["workflow"]["id"].as_str().unwrap().to_string();
    let (st, appr_run) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/workflows/{appr_wf_id}/trigger"),
        &[],
        Some(serde_json::json!({ "dedupe_key": "approval-1" })),
    )
    .await;
    assert_eq!(st, 200, "{appr_run}");
    let appr_exec_id = appr_run["execution"]["id"].as_str().unwrap().to_string();
    let appr_child_id = appr_run["execution"]["steps"][0]["child_run_id"].as_str().unwrap().to_string();
    let mut saw_waiting_approval = false;
    for _ in 0..80 {
        let (_, wfs) = call_http(&addr, Some(&tok), "GET", "/api/workflows", &[], None).await;
        if let Some(found) = wfs["logs"]
            .as_array()
            .and_then(|arr| arr.iter().find(|l| l["id"] == appr_exec_id))
            && found["status"] == "waiting_approval"
        {
            saw_waiting_approval = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(saw_waiting_approval, "workflow did not pause in waiting_approval");
    assert!(!marker_approve.exists(), "on_success shell ran before approval");

    let (st, _) = call_http(&addr, Some(&tok), "POST", &format!("/api/runs/{appr_child_id}/approve"), &[], Some(serde_json::json!({}))).await;
    assert_eq!(st, 202);
    let mut appr_done = false;
    for _ in 0..80 {
        let (_, wfs) = call_http(&addr, Some(&tok), "GET", "/api/workflows", &[], None).await;
        if let Some(found) = wfs["logs"]
            .as_array()
            .and_then(|arr| arr.iter().find(|l| l["id"] == appr_exec_id))
            && found["status"] == "ok"
        {
            appr_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(appr_done, "workflow did not complete after child approval");
    assert!(marker_approve.exists());

    // 3. Cancellation vs Failure: cancelled child skips on_success, runs on_failure, settles `cancelled`.
    let marker_cancel_ok = tmp.0.join("wf_cancel_ok.txt");
    let marker_cancel_fail = tmp.0.join("wf_cancel_fail.txt");
    let (st, created_cancel) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "Cancel check",
            "trigger": "manual",
            "steps": [
                { "kind": "run", "command_or_prompt": "HOLD_UNTIL_RELEASE cancel me", "auto_approve": true },
                { "kind": "shell", "command_or_prompt": format!("echo bad > {}", marker_cancel_ok.display()), "condition": "on_success" },
                { "kind": "shell", "command_or_prompt": format!("echo caught > {}", marker_cancel_fail.display()), "condition": "on_failure" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created_cancel}");
    let cancel_wf_id = created_cancel["workflow"]["id"].as_str().unwrap().to_string();
    let (st, cancel_run) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/workflows/{cancel_wf_id}/trigger"),
        &[],
        Some(serde_json::json!({ "dedupe_key": "cancel-1" })),
    )
    .await;
    assert_eq!(st, 200, "{cancel_run}");
    let cancel_exec_id = cancel_run["execution"]["id"].as_str().unwrap().to_string();
    let cancel_child_id = cancel_run["execution"]["steps"][0]["child_run_id"].as_str().unwrap().to_string();
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/runs/{cancel_child_id}/cancel"),
        &[],
        Some(serde_json::json!({ "mode": "force" })),
    )
    .await;
    assert!(matches!(st, 200 | 202), "unexpected cancel status {st}");
    let mut cancel_log = serde_json::Value::Null;
    for _ in 0..80 {
        let (_, wfs) = call_http(&addr, Some(&tok), "GET", "/api/workflows", &[], None).await;
        if let Some(found) = wfs["logs"]
            .as_array()
            .and_then(|arr| arr.iter().find(|l| l["id"] == cancel_exec_id))
            && matches!(found["status"].as_str(), Some("cancelled" | "failed" | "ok"))
        {
            cancel_log = found.clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(cancel_log["status"], "cancelled", "{cancel_log}");
    assert_eq!(cancel_log["steps"][1]["status"], "skipped");
    assert_eq!(cancel_log["steps"][2]["status"], "ok");
    assert!(!marker_cancel_ok.exists());
    assert!(marker_cancel_fail.exists());

    // 4. Child failure distinguishes `failed` from `cancelled`.
    let marker_fail_ok = tmp.0.join("wf_fail_ok.txt");
    let marker_fail_catch = tmp.0.join("wf_fail_catch.txt");
    let (st, created_fail) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "Failure check",
            "trigger": "manual",
            "steps": [
                { "kind": "run", "command_or_prompt": "FORCE_FAIL fail me", "auto_approve": true },
                { "kind": "shell", "command_or_prompt": format!("echo nope > {}", marker_fail_ok.display()), "condition": "on_success" },
                { "kind": "shell", "command_or_prompt": format!("echo failed > {}", marker_fail_catch.display()), "condition": "on_failure" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created_fail}");
    let fail_wf_id = created_fail["workflow"]["id"].as_str().unwrap().to_string();
    let (st, fail_run) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/workflows/{fail_wf_id}/trigger"),
        &[],
        Some(serde_json::json!({ "dedupe_key": "fail-1" })),
    )
    .await;
    assert_eq!(st, 200, "{fail_run}");
    let fail_exec_id = fail_run["execution"]["id"].as_str().unwrap().to_string();
    let mut fail_log = serde_json::Value::Null;
    for _ in 0..80 {
        let (_, wfs) = call_http(&addr, Some(&tok), "GET", "/api/workflows", &[], None).await;
        if let Some(found) = wfs["logs"]
            .as_array()
            .and_then(|arr| arr.iter().find(|l| l["id"] == fail_exec_id))
            && matches!(found["status"].as_str(), Some("failed" | "cancelled" | "ok"))
        {
            fail_log = found.clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(fail_log["status"], "failed", "{fail_log}");
    assert_eq!(fail_log["steps"][1]["status"], "skipped");
    assert_eq!(fail_log["steps"][2]["status"], "ok");
    assert!(!marker_fail_ok.exists());
    assert!(marker_fail_catch.exists());

    // 5. Unsupported trigger is rejected rather than silently accepted.
    let (st, bad_trig) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "Bogus trigger",
            "trigger": "ci_failed",
            "steps": [{ "kind": "notify", "command_or_prompt": "hi" }]
        })),
    )
    .await;
    assert_eq!(st, 400, "expected 400 for unwired trigger: {bad_trig}");

    // 6. End-to-end `run_done` event workflow fires once when a normal run finishes.
    let marker_run_done = tmp.0.join("wf_run_done.txt");
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        &[],
        Some(serde_json::json!({
            "name": "On run done",
            "trigger": "run_done",
            "steps": [
                { "kind": "shell", "command_or_prompt": format!("echo fired >> {}", marker_run_done.display()) }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200);
    let planned = serde_json::to_value(plan(&[("a", &[])])).unwrap();
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs",
        &[],
        Some(serde_json::json!({
            "id": "r-wf-done-evt",
            "plan": planned,
            "yes": true,
            "roles": { "worker": "claude", "mid": "claude", "master": "claude", "reviewer": "claude", "verifier": "claude" }
        })),
    )
    .await;
    assert_eq!(st, 202);
    for _ in 0..80 {
        if marker_run_done.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(marker_run_done.exists(), "run_done workflow did not fire");
    assert_eq!(std::fs::read_to_string(&marker_run_done).unwrap().lines().count(), 1);

    // 7. Crash / restart recovery: interrupted shell step -> `needs_recovery` (NOT blindly re-run),
    //    then explicit `/recover` with `action: "skip"` settles cleanly.
    drop(server);
    let crash_marker = tmp.0.join("wf_crash_side_effect.txt");
    let crash_wf = crate::workflows::WorkflowDef {
        id: "wf-crash-test".into(),
        name: "Crash shell".into(),
        trigger: "manual".into(),
        webhook_secret_hint: String::new(),
        steps: vec![crate::workflows::WorkflowStep {
            id: "step-1".into(),
            name: "Side effect".into(),
            kind: "shell".into(),
            command_or_prompt: format!("echo side_effect >> {}", crash_marker.display()),
            condition: Some("on_success".into()),
            auto_approve: true,
        }],
        enabled: true,
        run_count: 0,
        last_run_at: None,
        last_status: None,
        ..Default::default()
    };
    crate::workflows::upsert_workflow(&tmp.0, crash_wf.clone(), None).unwrap();
    let (mut crash_exec, _) = crate::workflows::begin_execution(
        &tmp.0,
        &crash_wf,
        "manual",
        serde_json::json!({}),
        Some("crash-restart-1".into()),
    )
    .unwrap();
    crash_exec.status = "running".into();
    crash_exec.steps[0].status = "running".into();
    crate::workflows::save_execution(&tmp.0, crash_exec.clone()).unwrap();

    // Restart daemon on the same project directory.
    let auth2 = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code2 = auth2.code().to_string();
    let mut options2 = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth2);
    options2.harness = Arc::new({
        let r = release.clone();
        let c = calls.clone();
        move |_| {
            Ok(Arc::new(ControlledWorkflowHarness {
                gate_release: r.clone(),
                calls: c.clone(),
            }) as Arc<dyn Harness>)
        }
    });
    let server2 = crate::api::Server::serve(options2).await.unwrap();
    let addr2 = server2.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired2) = call_http(&addr2, None, "POST", "/api/pair", &[], Some(serde_json::json!({ "code": code2 }))).await;
    let tok2 = paired2["token"].as_str().unwrap().to_string();

    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert!(
        !crash_marker.exists(),
        "daemon restart blindly re-ran uncertain shell step!"
    );
    let (_, wfs2) = call_http(&addr2, Some(&tok2), "GET", "/api/workflows", &[], None).await;
    let recovered_row = wfs2["logs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == crash_exec.id)
        .expect("crash execution present after restart");
    assert_eq!(recovered_row["status"], "needs_recovery", "{recovered_row}");
    assert_eq!(recovered_row["steps"][0]["status"], "uncertain");

    let (st, rec_res) = call_http(
        &addr2,
        Some(&tok2),
        "POST",
        &format!("/api/workflows/executions/{}/recover", crash_exec.id),
        &[],
        Some(serde_json::json!({ "action": "skip" })),
    )
    .await;
    assert_eq!(st, 200, "{rec_res}");
    assert_eq!(rec_res["execution"]["status"], "ok", "{rec_res}");
    assert!(!crash_marker.exists());

    drop(server2);
}

#[tokio::test]
async fn phase2_worktree_actions_trust_invalidation_conflicting_files_and_process_isolation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    let tmp = seeded("phase2-worktree-actions");
    std::fs::write(tmp.0.join("marker.txt"), "ROOT_FILE\n").unwrap();
    git_out(&tmp.0, &["add", "marker.txt"]);
    git_out(&tmp.0, &["commit", "-m", "add root marker"]);
    let head_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["branch", "taskmaster/p2-run"]);

    // Seed run metadata and a worker worktree with a CONFLICTING `marker.txt`.
    let records = Records::files(&tmp.0);
    records
        .save_events("p2-run", &[tm_core::Event::PlanReady(plan(&[("home", &[])]))])
        .unwrap();
    records
        .save_meta(
            "p2-run",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/p2-run".into()),
                base: Some(head_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();

    let worker_wt = crate::git::worktree_dir(&tmp.0, "p2-run", "page-home");
    std::fs::create_dir_all(&worker_wt).unwrap();
    std::fs::write(worker_wt.join("marker.txt"), "WORKER_TREE_FILE\n").unwrap();

    // Seed t3.json including an unsupported key to verify warnings aren't swallowed silently.
    std::fs::write(
        tmp.0.join("t3.json"),
        serde_json::json!({
            "unknownTopLevel": true,
            "scripts": [
                {
                    "id": "verify-marker",
                    "name": "Verify marker",
                    "command": "grep -qx WORKER_TREE_FILE marker.txt",
                    "noopField": 123
                },
                {
                    "id": "fail-7",
                    "name": "Exit 7",
                    "command": "exit 7"
                },
                {
                    "id": "dev-a",
                    "name": "Dev A",
                    "command": "echo 'Ready at http://127.0.0.1:41999' && sleep 30",
                    "async": true,
                    "stopOnSettle": true,
                    "autoOpenPreview": true
                },
                {
                    "id": "dev-b",
                    "name": "Dev B",
                    "command": "echo 'Ready at http://127.0.0.1:42000' && sleep 30",
                    "async": true,
                    "stopOnSettle": false
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    // 1. Import t3.json and verify unsupported config keys are explicitly reported.
    let (st, imp) = call_http(&addr, Some(&tok), "POST", "/api/project-config/import-t3", Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{imp}");
    let warns = imp["warnings"].as_array().unwrap();
    assert!(
        warns.iter().any(|w| w.as_str().unwrap_or("").contains("unknownTopLevel")),
        "expected warning for unknownTopLevel: {imp}"
    );
    assert!(
        warns.iter().any(|w| w.as_str().unwrap_or("").contains("noopField")),
        "expected warning for noopField: {imp}"
    );

    // 2. Missing run worktree returns 409 worktree_missing (never silently falls back to root).
    let (st, missing) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/verify-marker/run",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(st, 409, "{missing}");
    assert_eq!(missing["code"], "worktree_missing");

    // 3. Targeting worker worktree `page:home` before trust returns 409 approval_required with exact cwd + cmd + hash.
    let (st, need_appr) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/verify-marker/run",
        Some(serde_json::json!({ "worker_id": "page:home" })),
    )
    .await;
    assert_eq!(st, 409, "{need_appr}");
    assert_eq!(need_appr["code"], "approval_required");
    assert_eq!(need_appr["cwd"], worker_wt.display().to_string());
    assert_eq!(need_appr["command"], "grep -qx WORKER_TREE_FILE marker.txt");
    let first_hash = need_appr["hash"].as_str().unwrap().to_string();

    // 4. Approving & running executes inside `worker_wt` (reads WORKER_TREE_FILE, exits 0).
    let (st, started) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/verify-marker/run",
        Some(serde_json::json!({ "worker_id": "page:home", "approved_hash": first_hash })),
    )
    .await;
    assert_eq!(st, 200, "{started}");
    let proc_id = started["process"]["id"].as_str().unwrap().to_string();
    let mut exit_code = None;
    for _ in 0..50 {
        let (_, list) = call_http(&addr, Some(&tok), "GET", "/api/runs/p2-run/actions?worker_id=page:home", None).await;
        if let Some(p) = list["processes"].as_array().and_then(|a| a.iter().find(|p| p["id"] == proc_id))
            && p["alive"] == false
        {
            exit_code = p["code"].as_i64();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(exit_code, Some(0), "expected worker worktree marker check to exit 0");

    // 5. Editing the command invalidates trust immediately!
    let mut extras = crate::project_config::load_extras(&tmp.0);
    extras.actions.iter_mut().find(|a| a.id == "verify-marker").unwrap().command =
        "grep -qx WORKER_TREE_FILE marker.txt && echo edited".into();
    crate::project_config::save_extras(&tmp.0, &extras).unwrap();
    let (st, re_appr) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/verify-marker/run",
        Some(serde_json::json!({ "worker_id": "page:home" })),
    )
    .await;
    assert_eq!(st, 409, "editing command MUST invalidate trust: {re_appr}");
    assert_eq!(re_appr["code"], "approval_required");
    assert_ne!(re_appr["hash"].as_str().unwrap(), first_hash);

    // 6. Failing finite action reports real exit code (7).
    let (_, list_now) = call_http(&addr, Some(&tok), "GET", "/api/runs/p2-run/actions?worker_id=page:home", None).await;
    let fail7_hash = list_now["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "fail-7")
        .unwrap()["hash"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, fail_started) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/fail-7/run",
        Some(serde_json::json!({ "worker_id": "page:home", "approved_hash": fail7_hash })),
    )
    .await;
    assert_eq!(st, 200, "{fail_started}");
    let fail_pid = fail_started["process"]["id"].as_str().unwrap().to_string();
    let mut fail_code = None;
    for _ in 0..50 {
        let (_, list) = call_http(&addr, Some(&tok), "GET", "/api/runs/p2-run/actions?worker_id=page:home", None).await;
        if let Some(p) = list["processes"].as_array().and_then(|a| a.iter().find(|p| p["id"] == fail_pid))
            && p["alive"] == false
        {
            fail_code = p["code"].as_i64();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(fail_code, Some(7), "expected actual exit code 7");

    // 7. Start TWO long-lived preview processes: detect actual ready_url, stop ONLY Dev A -> Dev B stays alive!
    let dev_a_hash = list_now["actions"].as_array().unwrap().iter().find(|a| a["id"] == "dev-a").unwrap()["hash"]
        .as_str()
        .unwrap()
        .to_string();
    let dev_b_hash = list_now["actions"].as_array().unwrap().iter().find(|a| a["id"] == "dev-b").unwrap()["hash"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, pa) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/dev-a/run",
        Some(serde_json::json!({ "worker_id": "page:home", "approved_hash": dev_a_hash })),
    )
    .await;
    assert_eq!(st, 200, "{pa}");
    let (st, pb) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p2-run/actions/dev-b/run",
        Some(serde_json::json!({ "worker_id": "page:home", "approved_hash": dev_b_hash })),
    )
    .await;
    assert_eq!(st, 200, "{pb}");
    let id_a = pa["process"]["id"].as_str().unwrap().to_string();
    let id_b = pb["process"]["id"].as_str().unwrap().to_string();

    // Wait for target_url detection from PTY output; because Dev A never listens, ready_url stays null!
    let mut saw_target_a = None;
    let mut saw_ready_a = false;
    for _ in 0..40 {
        let (_, list) = call_http(&addr, Some(&tok), "GET", "/api/runs/p2-run/actions?worker_id=page:home", None).await;
        if let Some(p) = list["processes"].as_array().and_then(|a| a.iter().find(|p| p["id"] == id_a))
            && let Some(u) = p["target_url"].as_str()
        {
            saw_target_a = Some(u.to_string());
            saw_ready_a = p["url_ready"].as_bool().unwrap_or(false);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(saw_target_a.as_deref(), Some("http://127.0.0.1:41999"));
    assert!(!saw_ready_a, "printed URL without a listening server must not be marked ready");

    // Stop ONLY Dev A -> Dev B remains alive!
    let (st, stopped_a) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/runs/p2-run/actions/processes/{id_a}/stop"),
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(st, 200, "{stopped_a}");
    assert_eq!(stopped_a["process"]["alive"], false);

    let (_, after_stop) = call_http(&addr, Some(&tok), "GET", "/api/runs/p2-run/actions?worker_id=page:home", None).await;
    let proc_b = after_stop["processes"].as_array().unwrap().iter().find(|p| p["id"] == id_b).unwrap();
    assert_eq!(proc_b["alive"], true, "stopping Dev A must NOT stop Dev B!");

    // Clean up Dev B and throwaway worktree dir.
    let _ = call_http(&addr, Some(&tok), "POST", &format!("/api/runs/p2-run/actions/processes/{id_b}/stop"), Some(serde_json::json!({}))).await;
    let _ = std::fs::remove_dir_all(crate::git::worktree_dir(&tmp.0, "p2-run", ""));
    drop(server);
}

#[tokio::test]
async fn phase4_provider_handoff_retry_and_git_pr_stale_head_recovery_and_readiness() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Notify;

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    // 1. Unit check: merge readiness NEVER treats unknown/empty/pending checks as green ("ready").
    let empty_r = crate::pr_loop::evaluate_merge_readiness(&[], &[]);
    assert_eq!(empty_r.state, "unknown");
    let unknown_r = crate::pr_loop::evaluate_merge_readiness(
        &[
            crate::pr_loop::CiCheck { name: "lint".into(), state: "pass".into(), url: None, log_excerpt: None },
            crate::pr_loop::CiCheck { name: "e2e".into(), state: "unknown".into(), url: None, log_excerpt: None },
        ],
        &[],
    );
    assert_eq!(unknown_r.state, "unknown");
    let blocked_r = crate::pr_loop::evaluate_merge_readiness(
        &[crate::pr_loop::CiCheck { name: "test".into(), state: "failed".into(), url: None, log_excerpt: None }],
        &[],
    );
    assert_eq!(blocked_r.state, "blocked");
    let ready_r = crate::pr_loop::evaluate_merge_readiness(
        &[crate::pr_loop::CiCheck { name: "test".into(), state: "pass".into(), url: None, log_excerpt: None }],
        &[],
    );
    assert_eq!(ready_r.state, "ready");

    // 2. Provider handoff: blocked stop, session_resume vs context_handoff, lossless retry until ack.
    struct SwitchTestHarness {
        hold_first: Arc<AtomicBool>,
        release: Arc<Notify>,
        fail_next_codex: Arc<AtomicBool>,
        codex_calls: Arc<AtomicUsize>,
        hid: &'static str,
    }
    #[async_trait]
    impl Harness for SwitchTestHarness {
        fn id(&self) -> &'static str {
            self.hid
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if self.hid == "claude" && self.hold_first.swap(false, Ordering::SeqCst) {
                self.release.notified().await;
            }
            if task.brief.contains("owned_glob") || task.brief.contains("JSON plan") || task.brief.contains("Return ONLY a JSON object") {
                let p = serde_json::to_string(&plan(&[("a", &[])])).unwrap();
                let _ = events.send(HarnessEvent::Text { text: p }).await;
                return Ok(RunSummary {
                    ok: true,
                    usage: Usage::default(),
                    cost_usd: Some(0.0),
                    denied: 0,
                    freed: None,
                    requests: None,
                });
            }
            if self.hid == "codex" {
                self.codex_calls.fetch_add(1, Ordering::SeqCst);
                if self.fail_next_codex.swap(false, Ordering::SeqCst) {
                    return Ok(RunSummary {
                        ok: false,
                        usage: Usage::default(),
                        cost_usd: Some(0.0),
                        denied: 0,
                        freed: None,
                        requests: None,
                    });
                }
            }
            let file = task.cwd.join("app/a/page.ts");
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&file, format!("export const by = '{}';\n", self.hid))?;
            let _ = events.send(HarnessEvent::Text { text: format!("handled by {}", self.hid) }).await;
            Ok(RunSummary {
                ok: true,
                usage: Usage::default(),
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = seeded("phase4-handoff-pr");
    let hold_first = Arc::new(AtomicBool::new(true));
    let release = Arc::new(Notify::new());
    let fail_next_codex = Arc::new(AtomicBool::new(true));
    let codex_calls = Arc::new(AtomicUsize::new(0));
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let mut options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    {
        let hf = hold_first.clone();
        let rel = release.clone();
        let fnc = fail_next_codex.clone();
        let cc = codex_calls.clone();
        options.harness = Arc::new(move |name| {
            let hid: &'static str = if name == "codex" { "codex" } else { "claude" };
            Ok(Arc::new(SwitchTestHarness {
                hold_first: hf.clone(),
                release: rel.clone(),
                fail_next_codex: fnc.clone(),
                codex_calls: cc.clone(),
                hid,
            }) as Arc<dyn Harness>)
        });
    }
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    let (st, started_p4) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs",
        Some(serde_json::json!({
            "id": "r-p4",
            "prompt": "Keep dark mode monochrome with zero hue accents.",
            "yes": true,
            "hold": true,
            "roles": { "worker": "claude", "mid": "claude", "master": "claude", "reviewer": "claude", "verifier": "claude" }
        })),
    )
    .await;
    assert_eq!(st, 202, "{started_p4}");
    // Until the worker is in its turn. A busy machine takes longer than any fixed pause.
    for _ in 0..500 {
        if !hold_first.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Switching with force_live while provider hasn't stopped returns explicit 409 stop_blocked (no fixed-delay race!).
    let (st, blocked) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/r-p4/roles",
        Some(serde_json::json!({ "roles": { "worker": "codex" }, "force_live": true, "stop_timeout_ms": 120 })),
    )
    .await;
    assert_eq!(st, 409, "{blocked}");
    assert_eq!(blocked["code"], "stop_blocked");

    // Release the run so it finishes cleanly.
    release.notify_waiters();
    for _ in 0..80 {
        let (_, d) = call_http(&addr, Some(&tok), "GET", "/api/runs/r-p4", None).await;
        if d["active"] == false {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    // Queue a note with evidence before switching provider.
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/r-p4/notes",
        Some(serde_json::json!({
            "to": "master",
            "text": "Address review feedback",
            "queued": true,
            "context": [{ "kind": "diff", "path": "app/a/page.ts", "start_line": 1 }]
        })),
    )
    .await;
    assert_eq!(st, 200);

    // Provider switch produces `context_handoff` preserving original_prompt, worktree, and pending_feedback!
    let (st, sw) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/r-p4/roles",
        Some(serde_json::json!({ "roles": { "master": "codex", "worker": "codex" } })),
    )
    .await;
    assert_eq!(st, 200, "{sw}");
    assert_eq!(sw["handoff_mode"], "context_handoff");
    let pkt = &sw["handoff"]["packet"];
    assert_eq!(pkt["original_prompt"], "Keep dark mode monochrome with zero hue accents.");
    assert!(pkt["worktree"].as_str().is_some_and(|w| !w.is_empty()));
    assert_eq!(pkt["pending_feedback"].as_array().unwrap().len(), 1);
    assert_eq!(sw["handoff"]["used"], false);

    // Peek handoff does NOT consume it; acknowledge_pending consumes it only once!
    let records = Records::files(&tmp.0);
    assert!(crate::handoff::peek_pending_text(&records, "r-p4").is_some());
    assert!(crate::handoff::peek_pending_text(&records, "r-p4").is_some(), "peek must be idempotent for retries");
    assert!(crate::handoff::acknowledge_pending(&records, "r-p4", "worker:a"));
    assert!(crate::handoff::peek_pending_text(&records, "r-p4").is_none());
    let saved_ho = crate::handoff::peek(&records, "r-p4").unwrap();
    assert!(saved_ho.used);
    assert_eq!(saved_ho.acknowledged_by.as_deref(), Some("worker:a"));

    // 3. PR watch deduplication: syncing the same failure + comment twice queues notes ONLY once.
    let sync_body = serde_json::json!({
        "pr": "pr-42",
        "checks": [{ "name": "ci/build", "state": "failed", "log_excerpt": "error in app/a/page.ts:1" }],
        "comments": [{ "id": "c1", "author": "alice", "path": "app/a/page.ts", "line": 1, "body": "Rename var" }]
    });
    let (st, s1) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-p4/pr/sync", Some(sync_body.clone())).await;
    assert_eq!(st, 200, "{s1}");
    assert_eq!(s1["sync"]["queued_notes"].as_array().unwrap().len(), 2);
    assert_eq!(s1["sync"]["merge_readiness"]["state"], "blocked");
    let (st, s2) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-p4/pr/sync", Some(sync_body)).await;
    assert_eq!(st, 200, "{s2}");
    assert_eq!(s2["sync"]["queued_notes"].as_array().unwrap().len(), 0, "duplicate PR sync must not re-queue notes");
    assert_eq!(s2["sync"]["deduplicated_notes"], 2);

    // 4. Git PR preparation: non-origin remotes, custom base branch, stale-head rejection, push+PR retry recovery!
    let bare_upstream = std::env::temp_dir().join(format!("tm-bare-up-{}", std::process::id()));
    let bare_fork = std::env::temp_dir().join(format!("tm-bare-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare_upstream);
    let _ = std::fs::remove_dir_all(&bare_fork);
    std::fs::create_dir_all(&bare_upstream).unwrap();
    std::fs::create_dir_all(&bare_fork).unwrap();
    git_out(&bare_upstream, &["init", "--bare"]);
    git_out(&bare_fork, &["init", "--bare"]);
    git_out(&tmp.0, &["remote", "add", "upstream", bare_upstream.to_str().unwrap()]);
    git_out(&tmp.0, &["remote", "add", "fork", bare_fork.to_str().unwrap()]);
    git_out(&tmp.0, &["branch", "release/v2"]);

    // Seed a done run on branch `taskmaster/r-pr-test`.
    let base_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-b", "taskmaster/r-pr-test"]);
    std::fs::write(tmp.0.join("pr_work.txt"), "v1\n").unwrap();
    git_out(&tmp.0, &["add", "pr_work.txt"]);
    git_out(&tmp.0, &["commit", "-m", "pr work v1"]);
    let sha_v1 = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-"]);

    records
        .save_events(
            "r-pr-test",
            &[
                tm_core::Event::PlanReady(plan(&[("a", &[])])),
                tm_core::Event::PlanApproved,
                tm_core::Event::WorkerFinished { page: "a".into(), outcome: tm_core::WorkerOutcome::Passed },
                tm_core::Event::ReviewFinished { findings: vec![] },
                tm_core::Event::VerifyFinished { ok: true, failing: std::collections::BTreeMap::new() },
            ],
        )
        .unwrap();
    records
        .save_meta(
            "r-pr-test",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/r-pr-test".into()),
                base: Some(base_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();
    records
        .save_request(
            "r-pr-test",
            &crate::RunRequest {
                prompt: Some("PR test feature".into()),
                plan: Some(plan(&[("a", &[])])),
                parallel: Some(1),
                hold: true,
                ..crate::RunRequest::default()
            },
        )
        .unwrap();

    // Multiple remotes without selection must NOT assume `origin`.
    let (st, no_remote) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-pr-test/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "{no_remote}");
    assert!(no_remote["error"].as_str().unwrap_or("").contains("multiple git remotes"), "{no_remote}");

    // Save preparation for `upstream` -> `release/v2` at `sha_v1`.
    let (st, prep) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/r-pr-test/pr/prepare",
        Some(serde_json::json!({ "remote": "upstream", "base_branch": "release/v2" })),
    )
    .await;
    assert_eq!(st, 200, "{prep}");
    assert_eq!(prep["prep"]["reviewed_head_sha"], sha_v1);
    assert_eq!(prep["prep"]["remote"], "upstream");
    assert_eq!(prep["prep"]["base_branch"], "release/v2");

    // Advance the branch AFTER review -> open_pr MUST reject with 409 `stale_head`!
    git_out(&tmp.0, &["checkout", "taskmaster/r-pr-test"]);
    std::fs::write(tmp.0.join("pr_work.txt"), "v2\n").unwrap();
    git_out(&tmp.0, &["add", "pr_work.txt"]);
    git_out(&tmp.0, &["commit", "-m", "pr work v2"]);
    let sha_v2 = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-"]);

    let (st, stale) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-pr-test/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "{stale}");
    assert_eq!(stale["code"], "stale_head");
    assert_eq!(stale["reviewed_head_sha"], sha_v1);
    assert_eq!(stale["current_head_sha"], sha_v2);

    // Re-confirm preparation at `sha_v2`.
    let (st, prep2) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/r-pr-test/pr/prepare",
        Some(serde_json::json!({ "remote": "upstream", "base_branch": "release/v2" })),
    )
    .await;
    assert_eq!(st, 200, "{prep2}");
    assert_eq!(prep2["prep"]["reviewed_head_sha"], sha_v2);

    // Mock `gh` via TASKMASTER_GH: fails FIRST `pr create` (after push succeeds!), succeeds on SECOND,
    // and records create count so we verify zero duplicate PR creation AND `pr_opened` workflow firing!
    let mock_gh = tmp.0.join("mock-gh.sh");
    let gh_count = tmp.0.join("gh-create-count.txt");
    let pr_wf_marker = tmp.0.join("wf_pr_opened.txt");
    std::fs::write(
        &mock_gh,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"api\" ]; then echo '{{\"login\":\"tester\"}}'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"list\" ]; then echo '[]'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"create\" ]; then\n  printf '%s\\n' \"$(printf '%s ' \"$@\" | tr '\\n' ' ')\" >> {log}\n  n=$(wc -l < {log})\n  if [ \"$n\" -eq 1 ]; then echo 'simulated host 502' >&2; exit 1; fi\n  echo 'https://example.invalid/org/repo/pull/77'\n  exit 0\nfi\nexit 0\n",
            log = gh_count.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Register a `pr_opened` workflow to verify Phase 1 `pr_opened` end-to-end too!
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "name": "On PR opened",
            "trigger": "pr_opened",
            "steps": [{ "kind": "shell", "command_or_prompt": format!("echo pr_opened >> {}", pr_wf_marker.display()) }]
        })),
    )
    .await;
    assert_eq!(st, 200);

    // SAFETY: serialize TASKMASTER_GH mutation across parallel async tests.
    let _gh_lock = TASKMASTER_GH_TEST_LOCK.lock().await;
    unsafe { std::env::set_var("TASKMASTER_GH", &mock_gh); }
    let (st1, first_try) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-pr-test/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st1, 409, "first try must surface PR create failure after push: {first_try}");
    assert!(first_try["error"].as_str().unwrap_or("").contains("pushed to `upstream`"), "{first_try}");

    // Verify branch was pushed to `upstream` (NOT `fork`!).
    let up_ref = git_out(&bare_upstream, &["rev-parse", "refs/heads/taskmaster/r-pr-test"]).trim().to_string();
    assert_eq!(up_ref, sha_v2);

    // Second try succeeds cleanly without failing push and passes `--base release/v2`!
    let (st2, second_try) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-pr-test/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st2, 200, "{second_try}");
    assert_eq!(second_try["url"], "https://example.invalid/org/repo/pull/77");
    assert_eq!(second_try["remote"], "upstream");
    assert_eq!(second_try["base_branch"], "release/v2");
    assert_eq!(second_try["reused"], false);

    // Third try reuses persisted PR URL without calling `gh pr create` again (no duplicates)!
    let (st3, third_try) = call_http(&addr, Some(&tok), "POST", "/api/runs/r-pr-test/pr", Some(serde_json::json!({}))).await;
    unsafe { std::env::remove_var("TASKMASTER_GH"); }
    assert_eq!(st3, 200, "{third_try}");
    assert_eq!(third_try["url"], "https://example.invalid/org/repo/pull/77");
    assert_eq!(third_try["reused"], true);

    let gh_lines = std::fs::read_to_string(&gh_count).unwrap();
    assert_eq!(gh_lines.lines().count(), 2, "gh pr create should be called exactly twice (1 fail + 1 success, 0 duplicates): {gh_lines}");
    assert!(gh_lines.contains("--base release/v2"), "gh pr create must pass explicit --base: {gh_lines}");

    // Verify `pr_opened` workflow fired exactly once!
    for _ in 0..40 {
        if pr_wf_marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(pr_wf_marker.exists(), "pr_opened workflow did not fire");
    assert_eq!(std::fs::read_to_string(&pr_wf_marker).unwrap().lines().count(), 1);

    let _ = std::fs::remove_dir_all(&bare_upstream);
    let _ = std::fs::remove_dir_all(&bare_fork);
    drop(server);
}

#[tokio::test]
async fn phase5_multi_repo_partial_failure_scoped_cleanup_browser_takeover_and_pr_hub() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    let tmp = seeded("phase5-main");
    let repo_a = seeded("phase5-repo-a");
    let repo_b = seeded("phase5-repo-b");
    // Pre-existing branch in repo_a MUST NEVER be deleted by multi-repo cleanup!
    git_out(&repo_a.0, &["branch", "preexisting-keep"]);

    let head_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["branch", "taskmaster/p5-run"]);
    let records = Records::files(&tmp.0);
    records.save_events("p5-run", &[tm_core::Event::PlanReady(plan(&[("a", &[])]))]).unwrap();
    records
        .save_meta(
            "p5-run",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/p5-run".into()),
                base: Some(head_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    // 1. Multi-repo task with partial setup failure (repo_b references non-existent base `missing-base`).
    let (st, created) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/multi-repo/tasks",
        Some(serde_json::json!({
            "title": "Cross-repo API migration",
            "repos": [
                { "name": "api", "repo_path": repo_a.0.display().to_string(), "remote": "origin", "publish_target": "main" },
                { "name": "web", "repo_path": repo_b.0.display().to_string(), "base_branch": "missing-base", "publish_target": "main" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created}");
    let task_id = created["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["task"]["status"], "partial_failure");
    assert_eq!(created["task"]["repos"][0]["status"], "ready");
    assert_eq!(created["task"]["repos"][1]["status"], "failed");

    // Fix repo_b by creating `missing-base`, then retry ONLY failed repo!
    git_out(&repo_b.0, &["branch", "missing-base"]);
    let (st, retried) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/retry"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{retried}");
    assert_eq!(retried["task"]["status"], "ready");
    assert_eq!(retried["task"]["repos"][1]["status"], "ready");

    // Edit a file inside repo_a's isolated worktree and verify per-repo diff.
    let wt_a = std::path::PathBuf::from(retried["task"]["repos"][0]["worktree_path"].as_str().unwrap());
    let branch_a = retried["task"]["repos"][0]["branch"].as_str().unwrap().to_string();
    std::fs::write(wt_a.join("README.md"), "updated in multi-repo worktree\n").unwrap();
    let (st, diff_a) = call_http(&addr, Some(&tok), "GET", &format!("/api/multi-repo/tasks/{task_id}/diff?repo=r1"), None).await;
    assert_eq!(st, 200, "{diff_a}");
    assert!(diff_a["diff"].as_str().unwrap_or("").contains("updated in multi-repo worktree"), "{diff_a}");

    // Default cleanup refuses dirty worktree wt_a (preserving README.md and branch_a), while removing clean wt_b!
    let (st, blocked_clean) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/cleanup"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "dirty wt_a must block default cleanup: {blocked_clean}");
    assert_eq!(blocked_clean["code"], "cleanup_blocked");
    assert_eq!(blocked_clean["removed_worktrees"], 1);
    assert_eq!(blocked_clean["removed_branches"], 1);
    assert!(wt_a.exists(), "dirty worktree MUST be preserved");
    assert_eq!(std::fs::read_to_string(wt_a.join("README.md")).unwrap(), "updated in multi-repo worktree\n");
    let branches_a_mid = git_out(&repo_a.0, &["branch", "--list"]);
    assert!(branches_a_mid.contains(&branch_a), "branch MUST NOT be deleted while worktree is blocked: {branches_a_mid}");

    // Clean wt_a and retry cleanup: now removes ONLY wt_a; pre-existing branch stays intact!
    git_out(&wt_a, &["checkout", "--", "README.md"]);
    let (st, cleaned) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/cleanup"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{cleaned}");
    assert_eq!(cleaned["task"]["status"], "cleaned");
    assert_eq!(cleaned["removed_worktrees"], 1);
    assert_eq!(cleaned["removed_branches"], 1);
    assert!(!wt_a.exists(), "task-created worktree should be removed after cleaning");
    let branches_a = git_out(&repo_a.0, &["branch", "--list"]);
    assert!(branches_a.contains("preexisting-keep"), "pre-existing branch MUST NOT be touched: {branches_a}");
    assert!(!branches_a.contains(&branch_a), "task-created branch should be cleaned up: {branches_a}");

    // 2. Explicit browser takeover: agent action succeeds -> takeover pauses & rejects stale actions -> explicit return resumes!
    let (st, c0) = call_http(&addr, Some(&tok), "GET", "/api/runs/p5-run/preview/control", None).await;
    assert_eq!(st, 200, "{c0}");
    assert_eq!(c0["mode"], "agent");
    let initial_epoch = c0["epoch"].as_u64().unwrap();

    let (st, ok_act) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p5-run/preview/agent-action",
        Some(serde_json::json!({ "action": "click", "selector": "#ok", "expected_epoch": initial_epoch })),
    )
    .await;
    assert_eq!(st, 200, "{ok_act}");

    let (st, taken) = call_http(&addr, Some(&tok), "POST", "/api/runs/p5-run/preview/takeover", Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{taken}");
    assert_eq!(taken["mode"], "user");
    assert!(taken["epoch"].as_u64().unwrap() > initial_epoch);

    let (st, blocked) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p5-run/preview/agent-action",
        Some(serde_json::json!({ "action": "click", "selector": "#stale", "expected_epoch": initial_epoch })),
    )
    .await;
    assert_eq!(st, 409, "{blocked}");
    assert_eq!(blocked["code"], "user_takeover");

    let (st, returned) = call_http(&addr, Some(&tok), "POST", "/api/runs/p5-run/preview/return", Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{returned}");
    assert_eq!(returned["mode"], "agent");
    let new_epoch = returned["epoch"].as_u64().unwrap();

    // Stale action referencing pre-handover epoch MUST STILL be rejected after return!
    let (st, stale_after_return) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p5-run/preview/agent-action",
        Some(serde_json::json!({ "action": "click", "selector": "#old-epoch", "expected_epoch": initial_epoch })),
    )
    .await;
    assert_eq!(st, 409, "stale pre-handover epoch must be rejected even after return: {stale_after_return}");

    // Action with current epoch succeeds!
    let (st, resumed_act) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/p5-run/preview/agent-action",
        Some(serde_json::json!({ "action": "click", "selector": "#fresh", "expected_epoch": new_epoch })),
    )
    .await;
    assert_eq!(st, 200, "{resumed_act}");

    // 3. PR Hub reports run with explicit `unknown` readiness (never green when checks aren't verified).
    let (st, hub) = call_http(&addr, Some(&tok), "GET", "/api/prs/hub", None).await;
    assert_eq!(st, 200, "{hub}");
    let row = hub["items"].as_array().unwrap().iter().find(|i| i["run_id"] == "p5-run").unwrap();
    assert_eq!(row["branch"], "taskmaster/p5-run");
    assert_eq!(row["merge_readiness"]["state"], "unknown");

    drop(server);
}

#[tokio::test]
async fn slice1_safe_worktree_cleanup_blocks_dirty_preserves_preexisting_and_retries() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    let tmp = seeded("slice1-main");
    let repo_dirty = seeded("slice1-dirty");
    let repo_clean = seeded("slice1-clean");

    // Pre-existing branch and pre-existing worktree in repo_dirty MUST NEVER be touched.
    git_out(&repo_dirty.0, &["branch", "keep-preexisting"]);
    let pre_wt = std::env::temp_dir().join(format!("tm-slice1-prewt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&pre_wt);
    git_out(&repo_dirty.0, &["worktree", "add", pre_wt.to_str().unwrap(), "keep-preexisting"]);

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    let (st, created) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/multi-repo/tasks",
        Some(serde_json::json!({
            "title": "Slice 1 safe cleanup",
            "repos": [
                { "name": "dirty-repo", "repo_path": repo_dirty.0.display().to_string(), "publish_target": "main" },
                { "name": "clean-repo", "repo_path": repo_clean.0.display().to_string(), "publish_target": "main" }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{created}");
    let task_id = created["task"]["id"].as_str().unwrap().to_string();
    let wt_dirty = std::path::PathBuf::from(created["task"]["repos"][0]["worktree_path"].as_str().unwrap());
    let branch_dirty = created["task"]["repos"][0]["branch"].as_str().unwrap().to_string();
    let wt_clean = std::path::PathBuf::from(created["task"]["repos"][1]["worktree_path"].as_str().unwrap());
    let branch_clean = created["task"]["repos"][1]["branch"].as_str().unwrap().to_string();

    // Introduce ALL THREE kinds of dirty state in repo_dirty: staged, unstaged, and untracked!
    std::fs::write(wt_dirty.join("staged.txt"), "staged content\n").unwrap();
    git_out(&wt_dirty, &["add", "staged.txt"]);
    std::fs::write(wt_dirty.join("README.md"), "unstaged edit\n").unwrap();
    std::fs::write(wt_dirty.join("untracked.txt"), "brand new untracked\n").unwrap();

    // 1. Default cleanup: removes clean-repo ONLY; blocks dirty-repo and reports staged/unstaged/untracked!
    let (st, res1) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/cleanup"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "{res1}");
    assert_eq!(res1["code"], "cleanup_blocked");
    assert_eq!(res1["removed_worktrees"], 1);
    assert_eq!(res1["removed_branches"], 1);
    assert_eq!(res1["blocked"].as_array().unwrap().len(), 1);
    assert_eq!(res1["failed"].as_array().unwrap().len(), 0);
    assert_eq!(res1["task"]["status"], "cleanup_blocked");

    // Clean repo was removed, dirty repo + all 3 dirty files + task branch + pre-existing resources survive!
    assert!(!wt_clean.exists(), "clean worktree should be removed");
    assert!(!git_out(&repo_clean.0, &["branch", "--list"]).contains(&branch_clean));
    assert!(wt_dirty.exists(), "dirty worktree MUST survive");
    assert_eq!(std::fs::read_to_string(wt_dirty.join("staged.txt")).unwrap(), "staged content\n");
    assert_eq!(std::fs::read_to_string(wt_dirty.join("README.md")).unwrap(), "unstaged edit\n");
    assert_eq!(std::fs::read_to_string(wt_dirty.join("untracked.txt")).unwrap(), "brand new untracked\n");
    let dirty_branches = git_out(&repo_dirty.0, &["branch", "--list"]);
    assert!(dirty_branches.contains(&branch_dirty), "dirty repo branch MUST NOT be deleted: {dirty_branches}");
    assert!(dirty_branches.contains("keep-preexisting"), "pre-existing branch MUST survive: {dirty_branches}");
    assert!(pre_wt.exists(), "pre-existing worktree MUST survive");

    let dirty_rep = &res1["reports"][0];
    assert_eq!(dirty_rep["outcome"], "blocked");
    let dirty_list: Vec<&str> = dirty_rep["dirty_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(dirty_list.iter().any(|f| f.contains("staged.txt")), "{dirty_rep}");
    assert!(dirty_list.iter().any(|f| f.contains("README.md")), "{dirty_rep}");
    assert!(dirty_list.iter().any(|f| f.contains("untracked.txt")), "{dirty_rep}");
    assert_eq!(res1["reports"][1]["outcome"], "cleaned");

    // 2. Retrying cleanup while still dirty keeps exact recovery state (reports 0 newly removed, still blocked).
    let (st, res2) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/cleanup"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "{res2}");
    assert_eq!(res2["removed_worktrees"], 0, "already-cleaned repo must not be double-counted");
    assert_eq!(res2["removed_branches"], 0);
    assert_eq!(res2["blocked"].as_array().unwrap().len(), 1);
    assert!(wt_dirty.exists());

    // 3. Clean up the staged, unstaged, and untracked changes, then retry cleanup -> succeeds cleanly!
    git_out(&wt_dirty, &["reset", "--hard", "HEAD"]);
    std::fs::remove_file(wt_dirty.join("untracked.txt")).unwrap();
    let (st, res3) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{task_id}/cleanup"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{res3}");
    assert_eq!(res3["ok"], true);
    assert_eq!(res3["task"]["status"], "cleaned");
    assert_eq!(res3["removed_worktrees"], 1);
    assert_eq!(res3["removed_branches"], 1);
    assert!(!wt_dirty.exists(), "dirty worktree removed cleanly once clean");
    let final_branches = git_out(&repo_dirty.0, &["branch", "--list"]);
    assert!(!final_branches.contains(&branch_dirty), "task branch removed once worktree removed: {final_branches}");
    assert!(final_branches.contains("keep-preexisting"), "pre-existing branch STILL intact: {final_branches}");
    assert!(pre_wt.exists(), "pre-existing worktree STILL intact");

    let _ = git_out(&repo_dirty.0, &["worktree", "remove", "--force", pre_wt.to_str().unwrap()]);
    drop(server);
}

#[tokio::test]
async fn slice2_exact_sha_pr_publish_refuses_moved_head_checks_target_base_and_resumes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    let tmp = seeded("slice2-exact-pr");
    let pid = std::process::id();
    let bare_up = std::env::temp_dir().join(format!("tm-s2-up-{pid}"));
    let bare_fork = std::env::temp_dir().join(format!("tm-s2-fork-{pid}"));
    let _ = std::fs::remove_dir_all(&bare_up);
    let _ = std::fs::remove_dir_all(&bare_fork);
    std::fs::create_dir_all(&bare_up).unwrap();
    std::fs::create_dir_all(&bare_fork).unwrap();
    git_out(&bare_up, &["init", "--bare"]);
    git_out(&bare_fork, &["init", "--bare"]);
    git_out(&tmp.0, &["remote", "add", "upstream", bare_up.to_str().unwrap()]);
    git_out(&tmp.0, &["remote", "add", "fork", bare_fork.to_str().unwrap()]);
    git_out(&tmp.0, &["branch", "release/v2"]);
    git_out(&tmp.0, &["branch", "release/v3"]);

    let base_sha = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-b", "taskmaster/s2-run"]);
    std::fs::write(tmp.0.join("feature.txt"), "commit-1\n").unwrap();
    git_out(&tmp.0, &["add", "feature.txt"]);
    git_out(&tmp.0, &["commit", "-m", "s2 commit 1"]);
    let sha_v1 = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-"]);

    let records = Records::files(&tmp.0);
    records
        .save_events(
            "s2-run",
            &[
                tm_core::Event::PlanReady(plan(&[("a", &[])])),
                tm_core::Event::PlanApproved,
                tm_core::Event::WorkerFinished { page: "a".into(), outcome: tm_core::WorkerOutcome::Passed },
                tm_core::Event::ReviewFinished { findings: vec![] },
                tm_core::Event::VerifyFinished { ok: true, failing: std::collections::BTreeMap::new() },
            ],
        )
        .unwrap();
    records
        .save_meta(
            "s2-run",
            &crate::store::Meta {
                parallel: 1,
                branch: Some("taskmaster/s2-run".into()),
                base: Some(base_sha),
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    // 1. Prepare PR for non-origin remote `upstream`, non-default base `release/v2`, custom destination branch & target_repo.
    let (st, prep1) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s2-run/pr/prepare",
        Some(serde_json::json!({
            "target_repo": "acme/core",
            "remote": "upstream",
            "base_branch": "release/v2",
            "destination_branch": "pub/s2-feature"
        })),
    )
    .await;
    assert_eq!(st, 200, "{prep1}");
    assert_eq!(prep1["prep"]["reviewed_head_sha"], sha_v1);
    assert_eq!(prep1["prep"]["target_repo"], "acme/core");
    assert_eq!(prep1["prep"]["destination_branch"], "pub/s2-feature");

    // 2. Branch moves AFTER review -> publish MUST refuse with 409 stale_head and push NOTHING!
    git_out(&tmp.0, &["checkout", "taskmaster/s2-run"]);
    std::fs::write(tmp.0.join("feature.txt"), "commit-2\n").unwrap();
    git_out(&tmp.0, &["add", "feature.txt"]);
    git_out(&tmp.0, &["commit", "-m", "s2 commit 2"]);
    let sha_v2 = git_out(&tmp.0, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&tmp.0, &["checkout", "-"]);

    let (st, stale) = call_http(&addr, Some(&tok), "POST", "/api/runs/s2-run/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st, 409, "{stale}");
    assert_eq!(stale["code"], "stale_head");
    assert_eq!(stale["reviewed_head_sha"], sha_v1);
    assert_eq!(stale["current_head_sha"], sha_v2);
    let ls_empty = git_out(&bare_up, &["branch", "--list"]);
    assert!(ls_empty.trim().is_empty(), "stale head must NOT push anything: {ls_empty}");

    // 3. Re-prepare at sha_v2 and publish through fake `gh` that fails first create (after push!), then succeeds.
    let (st, prep2) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s2-run/pr/prepare",
        Some(serde_json::json!({
            "target_repo": "acme/core",
            "remote": "upstream",
            "base_branch": "release/v2",
            "destination_branch": "pub/s2-feature"
        })),
    )
    .await;
    assert_eq!(st, 200, "{prep2}");
    assert_eq!(prep2["prep"]["reviewed_head_sha"], sha_v2);

    let mock_gh = tmp.0.join("mock-gh-s2.sh");
    let gh_log = tmp.0.join("gh-s2-log.txt");
    std::fs::write(
        &mock_gh,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"api\" ]; then echo '{{\"login\":\"tester\"}}'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"list\" ]; then echo '[]'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"create\" ]; then\n  printf '%s\\n' \"$(printf '%s ' \"$@\" | tr '\\n' ' ')\" >> {log}\n  n=$(wc -l < {log} | tr -d ' ')\n  if [ \"$n\" -eq 1 ]; then echo 'host 503 temporary failure' >&2; exit 1; fi\n  echo \"https://example.invalid/acme/core/pull/$n\"\n  exit 0\nfi\nexit 0\n",
            log = gh_log.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let _gh_lock = TASKMASTER_GH_TEST_LOCK.lock().await;
    unsafe { std::env::set_var("TASKMASTER_GH", &mock_gh); }
    // First attempt: exact SHA push succeeds & verified via ls-remote, PR create fails (409).
    let (st1, r1) = call_http(&addr, Some(&tok), "POST", "/api/runs/s2-run/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st1, 409, "{r1}");
    assert_eq!(
        git_out(&bare_up, &["rev-parse", "refs/heads/pub/s2-feature"]).trim(),
        sha_v2,
        "exact reviewed SHA must be pushed to destination_branch"
    );

    // Retry: resumes from recorded push without re-pushing and creates PR #2.
    let (st2, r2) = call_http(&addr, Some(&tok), "POST", "/api/runs/s2-run/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st2, 200, "{r2}");
    assert_eq!(r2["url"], "https://example.invalid/acme/core/pull/2");
    assert_eq!(r2["head_sha"], sha_v2);
    assert_eq!(r2["base_branch"], "release/v2");
    assert_eq!(r2["target_repo"], "acme/core");
    assert_eq!(r2["destination_branch"], "pub/s2-feature");
    assert_eq!(r2["reused"], false);

    // Calling again with identical target+base+SHA reuses PR #2 without calling gh pr create.
    let (st3, r3) = call_http(&addr, Some(&tok), "POST", "/api/runs/s2-run/pr", Some(serde_json::json!({}))).await;
    assert_eq!(st3, 200, "{r3}");
    assert_eq!(r3["url"], "https://example.invalid/acme/core/pull/2");
    assert_eq!(r3["reused"], true);

    // 4. Changing `base_branch` to `release/v3` MUST NOT return old PR #2 — opens a fresh PR for `release/v3`!
    let (st4, r4) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s2-run/pr",
        Some(serde_json::json!({
            "target_repo": "acme/core",
            "remote": "upstream",
            "base_branch": "release/v3",
            "destination_branch": "pub/s2-feature"
        })),
    )
    .await;
    assert_eq!(st4, 200, "{r4}");
    assert_eq!(r4["reused"], false, "changing base_branch MUST NOT reuse old PR: {r4}");
    assert_eq!(r4["url"], "https://example.invalid/acme/core/pull/3");
    assert_eq!(r4["base_branch"], "release/v3");

    // 5. Changing `remote` / `target_repo` to `fork` (`acme/fork`) MUST NOT reuse PR #3 and MUST push to `fork`!
    let (st5, r5) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s2-run/pr",
        Some(serde_json::json!({
            "target_repo": "acme/fork",
            "remote": "fork",
            "base_branch": "release/v3",
            "destination_branch": "pub/s2-feature"
        })),
    )
    .await;
    assert_eq!(st5, 200, "{r5}");
    assert_eq!(r5["reused"], false, "changing target_repo/remote MUST NOT reuse old PR: {r5}");
    assert_eq!(r5["url"], "https://example.invalid/acme/core/pull/4");
    assert_eq!(
        git_out(&bare_fork, &["rev-parse", "refs/heads/pub/s2-feature"]).trim(),
        sha_v2,
        "exact reviewed SHA must be pushed to fork remote"
    );

    // 6. Non-fast-forward rejection: advance `bare_fork` ref to an unrelated commit -> MUST fail cleanly, NEVER force-push!
    let divergent_clone = std::env::temp_dir().join(format!("tm-s2-div-{pid}"));
    let _ = std::fs::remove_dir_all(&divergent_clone);
    git_out(&tmp.0, &["clone", bare_fork.to_str().unwrap(), divergent_clone.to_str().unwrap()]);
    git_out(&divergent_clone, &["config", "user.email", "t@example.com"]);
    git_out(&divergent_clone, &["config", "user.name", "t"]);
    git_out(&divergent_clone, &["checkout", "pub/s2-feature"]);
    std::fs::write(divergent_clone.join("remote-ahead.txt"), "ahead\n").unwrap();
    git_out(&divergent_clone, &["add", "remote-ahead.txt"]);
    git_out(&divergent_clone, &["commit", "-m", "remote ahead"]);
    let remote_ahead_sha = git_out(&divergent_clone, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&divergent_clone, &["push", "origin", "pub/s2-feature"]);

    // Make a divergent local commit on s2-run, re-prepare, and try to publish to `fork`: must fail cleanly without force-push!
    git_out(&tmp.0, &["checkout", "taskmaster/s2-run"]);
    std::fs::write(tmp.0.join("local-div.txt"), "diverged\n").unwrap();
    git_out(&tmp.0, &["add", "local-div.txt"]);
    git_out(&tmp.0, &["commit", "-m", "local diverged"]);
    git_out(&tmp.0, &["checkout", "-"]);
    let (st_p3, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s2-run/pr/prepare",
        Some(serde_json::json!({
            "target_repo": "acme/fork",
            "remote": "fork",
            "base_branch": "release/v3",
            "destination_branch": "pub/s2-feature"
        })),
    )
    .await;
    assert_eq!(st_p3, 200);
    let (st_nff, nff) = call_http(&addr, Some(&tok), "POST", "/api/runs/s2-run/pr", Some(serde_json::json!({}))).await;
    unsafe { std::env::remove_var("TASKMASTER_GH"); }
    assert_eq!(st_nff, 409, "non-fast-forward must fail cleanly, never force-push: {nff}");
    assert_eq!(
        git_out(&bare_fork, &["rev-parse", "refs/heads/pub/s2-feature"]).trim(),
        remote_ahead_sha,
        "remote ref MUST NOT be overwritten by force-push"
    );

    let log_text = std::fs::read_to_string(&gh_log).unwrap();
    assert!(log_text.contains("--repo acme/core") && log_text.contains("--base release/v2"), "{log_text}");
    assert!(log_text.contains("--base release/v3") && log_text.contains("--repo acme/fork"), "{log_text}");
    assert!(log_text.contains("--head pub/s2-feature"), "{log_text}");

    let _ = std::fs::remove_dir_all(&bare_up);
    let _ = std::fs::remove_dir_all(&bare_fork);
    let _ = std::fs::remove_dir_all(&divergent_clone);
    drop(server);
}

static TASKMASTER_GH_TEST_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

#[tokio::test]
async fn slice3_workflow_restart_mid_child_approval_schedule_concurrency_and_version_pinning() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Notify;
    use tm_harness::{Harness, HarnessEvent, PermissionGate, RunSummary, Usage, WorkerTask};

    async fn call_http_raw(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        payload: &str,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        call_http_raw(addr, token, method, path, &[], &payload).await
    }

    struct DelayedPlanHarness {
        hold: Arc<AtomicBool>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl Harness for DelayedPlanHarness {
        fn id(&self) -> &'static str {
            "claude"
        }
        async fn run(
            &self,
            task: WorkerTask,
            _gate: Arc<dyn PermissionGate>,
            events: tokio::sync::mpsc::Sender<HarnessEvent>,
        ) -> anyhow::Result<RunSummary> {
            if self.hold.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    self.release.notified(),
                )
                .await;
            }
            if task.brief.contains("Plan ") || task.brief.contains("output JSON") {
                let p = serde_json::to_string(&plan(&[("a", &[])])).unwrap();
                let _ = events.send(HarnessEvent::Text { text: p }).await;
            } else {
                let f = task.cwd.join("app/a/index.ts");
                if let Some(parent) = f.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(f, "export const s3 = 1;\n")?;
                let _ = events.send(HarnessEvent::Text { text: "done".into() }).await;
            }
            Ok(RunSummary {
                ok: true,
                usage: Usage::default(),
                cost_usd: Some(0.0),
                denied: 0,
                freed: None,
                requests: None,
            })
        }
    }

    let tmp = seeded("slice3-workflows");
    let hold = Arc::new(AtomicBool::new(true));
    let release = Arc::new(Notify::new());

    let start_server = |project: &std::path::Path, hold: Arc<AtomicBool>, release: Arc<Notify>| {
        let project = project.to_path_buf();
        async move {
            let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&project)).unwrap());
            let code = auth.code().to_string();
            let mut options = crate::api::ServerOptions::new(&project, "127.0.0.1:0".parse().unwrap(), auth);
            options.harness = Arc::new(move |_| {
                Ok(Arc::new(DelayedPlanHarness {
                    hold: hold.clone(),
                    release: release.clone(),
                }) as Arc<dyn Harness>)
            });
            let server = crate::api::Server::serve(options).await.unwrap();
            let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
            let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
            let tok = paired["token"].as_str().unwrap().to_string();
            (server, addr, tok)
        }
    };

    let (server1, addr1, tok1) = start_server(&tmp.0, hold.clone(), release.clone()).await;

    let (st, set_res) = call_http(
        &addr1,
        Some(&tok1),
        "POST",
        "/api/settings",
        Some(serde_json::json!({
            "roles": {
                "master": "claude",
                "mid": "claude",
                "worker": "claude",
                "reviewer": "claude",
                "verifier": "claude"
            }
        })),
    )
    .await;
    assert_eq!(st, 200, "{set_res}");

    // 1. Delayed child run + daemon restart while child is still active!
    let restart_marker = tmp.0.join("s3_restart_after_child.txt");
    let (st, wf_child) = call_http(
        &addr1,
        Some(&tok1),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "name": "Restart child test",
            "trigger": "manual",
            "steps": [
                { "id": "run-step", "name": "Child", "kind": "run", "command_or_prompt": "Build s3", "auto_approve": true },
                { "id": "after-step", "name": "After", "kind": "shell", "condition": "on_success", "command_or_prompt": format!("echo resumed >> {}", restart_marker.display()) }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{wf_child}");
    let wf_child_id = wf_child["workflow"]["id"].as_str().unwrap().to_string();

    let (st, trig) = call_http(&addr1, Some(&tok1), "POST", &format!("/api/workflows/{wf_child_id}/trigger"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{trig}");
    let exec_child_id = trig["execution"]["id"].as_str().unwrap().to_string();
    assert_eq!(trig["execution"]["status"], "waiting_child");
    let child_run_id = trig["execution"]["steps"][0]["child_run_id"].as_str().unwrap().to_string();
    assert!(!restart_marker.exists(), "on_success MUST NOT run while child is active");

    // Simulate daemon crash/restart while child run was still active:
    // stop server1, write the exact persisted pre-restart `waiting_child` execution state plus
    // the child run's completed on-disk events/status, then boot server2 and confirm automatic resume!
    drop(server1);
    hold.store(false, Ordering::SeqCst);
    release.notify_waiters();
    let recs = Records::files(&tmp.0);
    // The old service still writes how its run ended. What the new one finds is put down after that.
    let began = std::time::Instant::now();
    while recs.status(&child_run_id).ok().flatten().is_none() && began.elapsed().as_secs() < 10 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    recs.save_events(
        &child_run_id,
        &[
            tm_core::Event::PlanReady(plan(&[("a", &[])])),
            tm_core::Event::PlanApproved,
            tm_core::Event::WorkerFinished { page: "a".into(), outcome: tm_core::WorkerOutcome::Passed },
            tm_core::Event::ReviewFinished { findings: vec![] },
            tm_core::Event::VerifyFinished { ok: true, failing: std::collections::BTreeMap::new() },
        ],
    )
    .unwrap();
    recs.save_status(&child_run_id, &serde_json::json!({ "ok": true, "cancelled": false }))
        .unwrap();
    let mut persisted_exec = crate::workflows::get_execution(&tmp.0, &exec_child_id).unwrap();
    persisted_exec.status = "waiting_child".into();
    persisted_exec.ok = false;
    persisted_exec.finished_at.clear();
    persisted_exec.current_step = 0;
    persisted_exec.steps[0].status = "waiting_child".into();
    persisted_exec.steps[0].child_outcome = Some("active".into());
    persisted_exec.steps[0].error = None;
    persisted_exec.steps[1].status = "pending".into();
    crate::workflows::save_execution(&tmp.0, persisted_exec).unwrap();

    let (server2, addr2, tok2) = start_server(&tmp.0, hold.clone(), release.clone()).await;
    let mut resumed_ok = false;
    for _ in 0..100 {
        if let Some(ex) = crate::workflows::get_execution(&tmp.0, &exec_child_id)
            && ex.status == "ok"
        {
            resumed_ok = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(resumed_ok, "restarted daemon MUST resume waiting_child and complete workflow");
    assert!(restart_marker.exists(), "on_success shell step must run after child completes");

    // 2. HMAC Webhook verification + duplicate delivery deduplication!
    let hook_marker = tmp.0.join("s3_webhook.txt");
    let (st, wf_hook) = call_http(
        &addr2,
        Some(&tok2),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "name": "Signed webhook",
            "trigger": "webhook",
            "webhook_secret": "s3-top-secret",
            "steps": [{ "id": "h1", "name": "Hook", "kind": "shell", "command_or_prompt": format!("echo hook >> {}", hook_marker.display()) }]
        })),
    )
    .await;
    assert_eq!(st, 200, "{wf_hook}");
    let wf_hook_id = wf_hook["workflow"]["id"].as_str().unwrap().to_string();
    let hook_body = r#"{"event":"push","sha":"abc"}"#;
    let bad_sig = crate::workflows::sign_webhook_hmac("wrong-secret", hook_body.as_bytes());
    let (st_bad, _) = call_http_raw(
        &addr2,
        None,
        "POST",
        &format!("/api/workflows/{wf_hook_id}/webhook"),
        &[("x-hub-signature-256", &bad_sig), ("x-taskmaster-delivery", "deliv-1")],
        hook_body,
    )
    .await;
    assert_eq!(st_bad, 401, "invalid HMAC signature must be rejected");

    let good_sig = crate::workflows::sign_webhook_hmac("s3-top-secret", hook_body.as_bytes());
    let (st_ok1, h1) = call_http_raw(
        &addr2,
        None,
        "POST",
        &format!("/api/workflows/{wf_hook_id}/webhook"),
        &[("x-hub-signature-256", &good_sig), ("x-taskmaster-delivery", "deliv-1")],
        hook_body,
    )
    .await;
    assert_eq!(st_ok1, 200, "{h1}");
    assert_eq!(h1["deduplicated"], false);
    let (st_ok2, h2) = call_http_raw(
        &addr2,
        None,
        "POST",
        &format!("/api/workflows/{wf_hook_id}/webhook"),
        &[("x-hub-signature-256", &good_sig), ("x-taskmaster-delivery", "deliv-1")],
        hook_body,
    )
    .await;
    assert_eq!(st_ok2, 200, "{h2}");
    assert_eq!(h2["deduplicated"], true);
    assert_eq!(h2["execution"]["id"], h1["execution"]["id"]);
    assert_eq!(std::fs::read_to_string(&hook_marker).unwrap().lines().count(), 1);

    // 3. Explicit human approval step + bounded concurrency (max_concurrency: 1) + definition version pinning + restart survival!
    let v_marker = tmp.0.join("s3_versioned.txt");
    let (st, wf_ap) = call_http(
        &addr2,
        Some(&tok2),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "name": "Gated deploy",
            "trigger": "manual",
            "max_concurrency": 1,
            "steps": [
                { "id": "pre", "name": "Prep", "kind": "shell", "command_or_prompt": format!("echo pre >> {}", v_marker.display()) },
                { "id": "gate", "name": "Approve", "kind": "approval", "condition": "on_success", "command_or_prompt": "Approve deploy?" },
                { "id": "ship", "name": "Ship", "kind": "shell", "condition": "on_success", "command_or_prompt": format!("echo v1_ship >> {}", v_marker.display()) }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{wf_ap}");
    let wf_ap_id = wf_ap["workflow"]["id"].as_str().unwrap().to_string();
    assert_eq!(wf_ap["workflow"]["version"], 1);

    let (st, ex1) = call_http(&addr2, Some(&tok2), "POST", &format!("/api/workflows/{wf_ap_id}/trigger"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{ex1}");
    let ex1_id = ex1["execution"]["id"].as_str().unwrap().to_string();
    assert_eq!(ex1["execution"]["status"], "waiting_human_approval");
    assert_eq!(ex1["execution"]["definition_version"], 1);
    assert_eq!(ex1["execution"]["checkpointed_steps"], serde_json::json!([0]));

    // Bounded concurrency: 2nd concurrent run MUST be rejected with 409 concurrency_limit!
    let (st_lim, lim) = call_http(&addr2, Some(&tok2), "POST", &format!("/api/workflows/{wf_ap_id}/trigger"), Some(serde_json::json!({}))).await;
    assert_eq!(st_lim, 409, "{lim}");
    assert_eq!(lim["code"], "concurrency_limit");
    assert_eq!(lim["max_concurrency"], 1);

    // Edit workflow to v2 while ex1 is still waiting for human approval!
    let (st, wf_ap_v2) = call_http(
        &addr2,
        Some(&tok2),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "id": wf_ap_id,
            "name": "Gated deploy",
            "trigger": "manual",
            "max_concurrency": 1,
            "steps": [
                { "id": "pre", "name": "Prep", "kind": "shell", "command_or_prompt": format!("echo pre >> {}", v_marker.display()) },
                { "id": "gate", "name": "Approve", "kind": "approval", "condition": "on_success", "command_or_prompt": "Approve v2?" },
                { "id": "ship", "name": "Ship", "kind": "shell", "condition": "on_success", "command_or_prompt": format!("echo v2_ship >> {}", v_marker.display()) }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{wf_ap_v2}");
    assert_eq!(wf_ap_v2["workflow"]["version"], 2);

    // Restart daemon while ex1 is awaiting human approval — MUST stay waiting_human_approval!
    drop(server2);
    let (server3, addr3, tok3) = start_server(&tmp.0, hold.clone(), release.clone()).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let ex1_after_restart = crate::workflows::get_execution(&tmp.0, &ex1_id).unwrap();
    assert_eq!(ex1_after_restart.status, "waiting_human_approval");

    // Approve ex1: MUST run v1_ship (pinned to v1!) and persist approval decision + checkpoints!
    let (st, approved1) = call_http(
        &addr3,
        Some(&tok3),
        "POST",
        &format!("/api/workflows/executions/{ex1_id}/approve"),
        Some(serde_json::json!({ "decision": "approve", "note": "looks good" })),
    )
    .await;
    assert_eq!(st, 200, "{approved1}");
    assert_eq!(approved1["execution"]["status"], "ok");
    assert_eq!(approved1["execution"]["definition_version"], 1);
    assert_eq!(approved1["execution"]["steps"][1]["approval_decision"], "approved");
    assert_eq!(approved1["execution"]["steps"][1]["approval_note"], "looks good");
    assert_eq!(approved1["execution"]["checkpointed_steps"], serde_json::json!([0, 1, 2]));
    let v_text = std::fs::read_to_string(&v_marker).unwrap();
    assert!(v_text.contains("v1_ship"), "in-flight v1 execution must use v1 snapshot: {v_text}");
    assert!(!v_text.contains("v2_ship"), "in-flight v1 execution must NOT use v2: {v_text}");

    // Trigger ex2 (now allowed since active == 0) -> uses v2 snapshot!
    let (st, ex2) = call_http(&addr3, Some(&tok3), "POST", &format!("/api/workflows/{wf_ap_id}/trigger"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{ex2}");
    let ex2_id = ex2["execution"]["id"].as_str().unwrap().to_string();
    assert_eq!(ex2["execution"]["definition_version"], 2);
    let (st, approved2) = call_http(
        &addr3,
        Some(&tok3),
        "POST",
        &format!("/api/workflows/executions/{ex2_id}/approve"),
        Some(serde_json::json!({ "decision": "approve" })),
    )
    .await;
    assert_eq!(st, 200, "{approved2}");
    assert_eq!(approved2["execution"]["status"], "ok");
    let v_text2 = std::fs::read_to_string(&v_marker).unwrap();
    assert!(v_text2.contains("v2_ship"), "new execution must run v2: {v_text2}");

    // Test rejection branch: ex3 rejected -> step 2 skipped, execution failed, decision persisted!
    let (st, ex3) = call_http(&addr3, Some(&tok3), "POST", &format!("/api/workflows/{wf_ap_id}/trigger"), Some(serde_json::json!({}))).await;
    assert_eq!(st, 200, "{ex3}");
    let ex3_id = ex3["execution"]["id"].as_str().unwrap().to_string();
    let (st, rejected3) = call_http(
        &addr3,
        Some(&tok3),
        "POST",
        &format!("/api/workflows/executions/{ex3_id}/approve"),
        Some(serde_json::json!({ "decision": "reject", "note": "hold release" })),
    )
    .await;
    assert_eq!(st, 200, "{rejected3}");
    assert_eq!(rejected3["execution"]["status"], "failed");
    assert_eq!(rejected3["execution"]["steps"][1]["approval_decision"], "rejected");
    assert_eq!(rejected3["execution"]["steps"][2]["status"], "skipped");

    // 4. Scheduled workflow (`trigger: "schedule"`): due immediately -> supervisor runs it once and advances `next_run_at`!
    let sched_marker = tmp.0.join("s3_scheduled.txt");
    let (st, wf_sched) = call_http(
        &addr3,
        Some(&tok3),
        "POST",
        "/api/workflows",
        Some(serde_json::json!({
            "name": "Scheduled ping",
            "trigger": "schedule",
            "schedule_interval_secs": 3600,
            "next_run_at": "2020-01-01T00:00:00Z",
            "steps": [{ "id": "s1", "name": "Ping", "kind": "shell", "command_or_prompt": format!("echo tick >> {}", sched_marker.display()) }]
        })),
    )
    .await;
    assert_eq!(st, 200, "{wf_sched}");
    let wf_sched_id = wf_sched["workflow"]["id"].as_str().unwrap().to_string();
    for _ in 0..30 {
        if sched_marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(sched_marker.exists(), "scheduled workflow did not fire when due");
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert_eq!(
        std::fs::read_to_string(&sched_marker).unwrap().lines().count(),
        1,
        "scheduled workflow must fire only once per due window"
    );
    let saved_sched = crate::workflows::list_workflows(&tmp.0)
        .into_iter()
        .find(|w| w.id == wf_sched_id)
        .unwrap();
    assert!(
        saved_sched.next_run_at.as_deref().unwrap_or("") > "2020-01-01T00:00:00Z",
        "next_run_at must advance after firing: {:?}",
        saved_sched.next_run_at
    );

    drop(server3);
}

#[tokio::test]
async fn slice4_multi_repo_conflicting_filenames_different_bases_commands_diffs_handoff_and_delegation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    let tmp = seeded("slice4-main");
    let repo_a = seeded("slice4-repo-a");
    let repo_b = seeded("slice4-repo-b");
    let pid = std::process::id();

    // Conflicting filename `config.txt` across main project, repo_a (base `main`), and repo_b (base `release/v2`).
    std::fs::write(tmp.0.join("config.txt"), "MAIN_PROJECT_DO_NOT_USE\n").unwrap();
    git_out(&tmp.0, &["add", "config.txt"]);
    git_out(&tmp.0, &["commit", "-m", "main config"]);

    std::fs::write(repo_a.0.join("config.txt"), "API_BASE\n").unwrap();
    git_out(&repo_a.0, &["add", "config.txt"]);
    git_out(&repo_a.0, &["commit", "-m", "api base config"]);
    let base_a_branch = git_out(&repo_a.0, &["rev-parse", "--abbrev-ref", "HEAD"]).trim().to_string();
    let base_a_sha = git_out(&repo_a.0, &["rev-parse", "HEAD"]).trim().to_string();

    git_out(&repo_b.0, &["checkout", "-b", "release/v2"]);
    std::fs::write(repo_b.0.join("config.txt"), "WEB_BASE\n").unwrap();
    git_out(&repo_b.0, &["add", "config.txt"]);
    git_out(&repo_b.0, &["commit", "-m", "web release/v2 config"]);
    let base_b_sha = git_out(&repo_b.0, &["rev-parse", "HEAD"]).trim().to_string();

    // Local bare remotes (no real Git host!).
    let bare_a = std::env::temp_dir().join(format!("tm-s4-bare-a-{pid}"));
    let bare_b = std::env::temp_dir().join(format!("tm-s4-bare-b-{pid}"));
    let _ = std::fs::remove_dir_all(&bare_a);
    let _ = std::fs::remove_dir_all(&bare_b);
    std::fs::create_dir_all(&bare_a).unwrap();
    std::fs::create_dir_all(&bare_b).unwrap();
    git_out(&bare_a, &["init", "--bare"]);
    git_out(&bare_b, &["init", "--bare"]);
    git_out(&repo_a.0, &["remote", "add", "upstream_a", bare_a.to_str().unwrap()]);
    git_out(&repo_b.0, &["remote", "add", "upstream_b", bare_b.to_str().unwrap()]);

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    // 1. Create multi-repo task with separate base branches, pinned SHAs, test commands, and publish targets!
    let (st, mr) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/multi-repo/tasks",
        Some(serde_json::json!({
            "title": "Cross-repo config update",
            "repos": [
                {
                    "name": "api",
                    "repo_path": repo_a.0.display().to_string(),
                    "base_branch": base_a_branch,
                    "remote": "upstream_a",
                    "publish_target": base_a_branch,
                    "test_command": "cat config.txt > ../test_out_a.txt && cat config.txt"
                },
                {
                    "name": "web",
                    "repo_path": repo_b.0.display().to_string(),
                    "base_branch": "release/v2",
                    "remote": "upstream_b",
                    "publish_target": "release/v2",
                    "test_command": "cat config.txt > ../test_out_b.txt && cat config.txt"
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200, "{mr}");
    let tid = mr["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(mr["task"]["repos"][0]["base_sha"], base_a_sha);
    assert_eq!(mr["task"]["repos"][1]["base_sha"], base_b_sha);
    let wt_a = std::path::PathBuf::from(mr["task"]["repos"][0]["worktree_path"].as_str().unwrap());
    let wt_b = std::path::PathBuf::from(mr["task"]["repos"][1]["worktree_path"].as_str().unwrap());

    // Bind a seeded Direct Agent run to `tid` so we can test actions, terminals, handoffs, and delegation deterministically!
    let records = Records::files(&tmp.0);
    records
        .save_events("s4-run", &[tm_core::Event::PlanReady(plan(&[("a", &[])]))])
        .unwrap();
    records
        .save_meta(
            "s4-run",
            &crate::store::Meta {
                parallel: 1,
                branch: None,
                base: None,
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();
    records
        .save_request(
            "s4-run",
            &crate::RunRequest {
                prompt: Some("Update config.txt across api and web".into()),
                roles: crate::Roles {
                    worker: "claude".into(),
                    mid: "claude".into(),
                    master: "claude".into(),
                    reviewer: "claude".into(),
                    verifier: "claude".into(),
                },
                mode: crate::RunMode::Agent,
                permission_mode: Some(tm_harness::PermissionMode::Supervised),
                multi_repo_task_id: Some(tid.clone()),
                ..crate::RunRequest::default()
            },
        )
        .unwrap();

    let (st, detail) = call_http(&addr, Some(&tok), "GET", "/api/runs/s4-run", None).await;
    assert_eq!(st, 200, "{detail}");
    assert_eq!(detail["multi_repo_task_id"], tid);
    assert_eq!(detail["multi_repo_task"]["repos"].as_array().unwrap().len(), 2);

    // 2. Clean diff status first, then conflicting edits + untracked file!
    let (st, clean_diff) = call_http(&addr, Some(&tok), "GET", &format!("/api/multi-repo/tasks/{tid}/diff?repo=r1"), None).await;
    assert_eq!(st, 200, "{clean_diff}");
    assert_eq!(clean_diff["status"], "clean");

    std::fs::write(wt_a.join("config.txt"), "API_UPDATED\n").unwrap();
    std::fs::write(wt_a.join("untracked_api.txt"), "brand new\n").unwrap();
    std::fs::write(wt_b.join("config.txt"), "WEB_UPDATED\n").unwrap();

    let (st, diff_a) = call_http(&addr, Some(&tok), "GET", &format!("/api/multi-repo/tasks/{tid}/diff?repo=r1"), None).await;
    assert_eq!(st, 200, "{diff_a}");
    assert_eq!(diff_a["status"], "has_changes");
    assert!(diff_a["diff"].as_str().unwrap_or("").contains("API_UPDATED"), "{diff_a}");
    assert!(!diff_a["diff"].as_str().unwrap_or("").contains("WEB_UPDATED"), "{diff_a}");
    assert!(diff_a["untracked_files"].as_array().unwrap().iter().any(|v| v == "untracked_api.txt"), "{diff_a}");

    let (st, diff_b) = call_http(&addr, Some(&tok), "GET", &format!("/api/multi-repo/tasks/{tid}/diff?repo=r2"), None).await;
    assert_eq!(st, 200, "{diff_b}");
    assert_eq!(diff_b["status"], "has_changes");
    assert!(diff_b["diff"].as_str().unwrap_or("").contains("WEB_UPDATED"), "{diff_b}");
    assert!(!diff_b["diff"].as_str().unwrap_or("").contains("API_UPDATED"), "{diff_b}");
    assert!(diff_b["untracked_files"].as_array().map(|a| a.is_empty()).unwrap_or(true));

    // 3. Per-repo commands resolve STRICTLY to each repo's worktree (reading API_UPDATED vs WEB_UPDATED, NEVER MAIN_PROJECT!).
    let (st, acts_a) = call_http(&addr, Some(&tok), "GET", "/api/runs/s4-run/actions?repo_id=r1", None).await;
    assert_eq!(st, 200, "{acts_a}");
    assert_eq!(acts_a["target"]["cwd"], wt_a.display().to_string());
    assert_eq!(acts_a["target"]["source"], "multi_repo_worktree");
    let hash_a = acts_a["actions"].as_array().unwrap().iter().find(|a| a["id"] == "repo-r1-test").unwrap()["hash"].as_str().unwrap().to_string();
    let (st, run_a) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s4-run/actions/repo-r1-test/run",
        Some(serde_json::json!({ "repo_id": "r1", "approved_hash": hash_a })),
    )
    .await;
    assert_eq!(st, 200, "{run_a}");
    assert_eq!(run_a["process"]["cwd"], wt_a.display().to_string());
    let proc_a_id = run_a["process"]["id"].as_str().unwrap().to_string();

    let (st, acts_b) = call_http(&addr, Some(&tok), "GET", "/api/runs/s4-run/actions?repo_id=r2", None).await;
    assert_eq!(st, 200, "{acts_b}");
    assert_eq!(acts_b["target"]["cwd"], wt_b.display().to_string());
    let hash_b = acts_b["actions"].as_array().unwrap().iter().find(|a| a["id"] == "repo-r2-test").unwrap()["hash"].as_str().unwrap().to_string();
    let (st, run_b) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s4-run/actions/repo-r2-test/run",
        Some(serde_json::json!({ "repo_id": "r2", "approved_hash": hash_b })),
    )
    .await;
    assert_eq!(st, 200, "{run_b}");
    assert_eq!(run_b["process"]["cwd"], wt_b.display().to_string());
    let proc_b_id = run_b["process"]["id"].as_str().unwrap().to_string();

    let out_a_path = wt_a.parent().unwrap().join("test_out_a.txt");
    let out_b_path = wt_b.parent().unwrap().join("test_out_b.txt");
    let mut done_a = false;
    let mut done_b = false;
    for _ in 0..40 {
        let (_, cur) = call_http(&addr, Some(&tok), "GET", "/api/runs/s4-run/actions?repo_id=r1", None).await;
        if let Some(procs) = cur["processes"].as_array() {
            done_a = procs.iter().any(|p| p["id"] == proc_a_id && p["alive"] == false && p["code"] == 0);
            done_b = procs.iter().any(|p| p["id"] == proc_b_id && p["alive"] == false && p["code"] == 0);
        }
        if done_a && done_b && out_a_path.exists() && out_b_path.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    }
    assert!(done_a && done_b, "both repo test commands must finish with exit 0");
    let out_a = std::fs::read_to_string(&out_a_path).unwrap();
    let out_b = std::fs::read_to_string(&out_b_path).unwrap();
    assert!(out_a.contains("API_UPDATED") && !out_a.contains("MAIN_PROJECT"), "{out_a}");
    assert!(out_b.contains("WEB_UPDATED") && !out_b.contains("MAIN_PROJECT"), "{out_b}");

    // 4. Commit changes in each repo and prepare & publish PRs independently!
    std::fs::remove_file(wt_a.join("untracked_api.txt")).unwrap();
    git_out(&wt_a, &["add", "config.txt"]);
    git_out(&wt_a, &["commit", "-m", "api update"]);
    let head_a = git_out(&wt_a, &["rev-parse", "HEAD"]).trim().to_string();
    git_out(&wt_b, &["add", "config.txt"]);
    git_out(&wt_b, &["commit", "-m", "web update"]);
    let head_b = git_out(&wt_b, &["rev-parse", "HEAD"]).trim().to_string();

    let (st, prep_a) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/multi-repo/tasks/{tid}/repos/r1/pr/prepare"),
        Some(serde_json::json!({ "target_repo": "acme/api", "remote": "upstream_a", "base_branch": base_a_branch })),
    )
    .await;
    assert_eq!(st, 200, "{prep_a}");
    assert_eq!(prep_a["prep"]["reviewed_head_sha"], head_a);

    let (st, prep_b) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/multi-repo/tasks/{tid}/repos/r2/pr/prepare"),
        Some(serde_json::json!({ "target_repo": "acme/web", "remote": "upstream_b", "base_branch": "release/v2" })),
    )
    .await;
    assert_eq!(st, 200, "{prep_b}");
    assert_eq!(prep_b["prep"]["reviewed_head_sha"], head_b);

    let mock_gh = tmp.0.join("mock-gh-s4.sh");
    let gh_log = tmp.0.join("gh-s4-log.txt");
    std::fs::write(
        &mock_gh,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"api\" ]; then echo '{{\"login\":\"tester\"}}'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"list\" ]; then echo '[]'; exit 0; fi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"create\" ]; then\n  printf '%s\\n' \"$(printf '%s ' \"$@\" | tr '\\n' ' ')\" >> {log}\n  n=$(wc -l < {log} | tr -d ' ')\n  echo \"https://example.invalid/pr/$n\"\n  exit 0\nfi\nexit 0\n",
            log = gh_log.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&mock_gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _gh_lock = TASKMASTER_GH_TEST_LOCK.lock().await;
    unsafe { std::env::set_var("TASKMASTER_GH", &mock_gh); }
    let (st, pub_a) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{tid}/repos/r1/pr"), Some(serde_json::json!({}))).await;
    let (st2, pub_b) = call_http(&addr, Some(&tok), "POST", &format!("/api/multi-repo/tasks/{tid}/repos/r2/pr"), Some(serde_json::json!({}))).await;
    unsafe { std::env::remove_var("TASKMASTER_GH"); }
    drop(_gh_lock);
    assert_eq!(st, 200, "{pub_a}");
    assert_eq!(st2, 200, "{pub_b}");
    assert_eq!(pub_a["head_sha"], head_a);
    assert_eq!(pub_b["head_sha"], head_b);
    let branch_a = mr["task"]["repos"][0]["branch"].as_str().unwrap();
    let branch_b = mr["task"]["repos"][1]["branch"].as_str().unwrap();
    assert_eq!(git_out(&bare_a, &["rev-parse", &format!("refs/heads/{branch_a}")]).trim(), head_a);
    assert_eq!(git_out(&bare_b, &["rev-parse", &format!("refs/heads/{branch_b}")]).trim(), head_b);
    let gh_text = std::fs::read_to_string(&gh_log).unwrap();
    assert!(gh_text.contains("--repo acme/api") && gh_text.contains(&format!("--base {base_a_branch}")), "{gh_text}");
    assert!(gh_text.contains("--repo acme/web") && gh_text.contains("--base release/v2"), "{gh_text}");

    // 5. Repo-scoped feedback + provider switch preserves `multi_repo_context` AND repo-scoped feedback!
    let (st, _) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s4-run/notes",
        Some(serde_json::json!({
            "to": "master",
            "text": "Check api config only",
            "queued": true,
            "context": [
                { "kind": "diff", "path": "config.txt", "repo_id": "r1", "repo_name": "api", "start_line": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, sw) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s4-run/roles",
        Some(serde_json::json!({ "roles": { "master": "codex", "worker": "codex" } })),
    )
    .await;
    assert_eq!(st, 200, "{sw}");
    let mr_ctx = sw["handoff"]["packet"]["multi_repo_context"].as_array().unwrap();
    assert_eq!(mr_ctx.len(), 2, "{sw}");
    assert!(sw["handoff"]["text"].as_str().unwrap().contains("repo=api"), "{sw}");

    // 6. Git error on diff MUST NOT return empty diff (`500 git_error`), and missing worktree returns `409`!
    let mut bad_task = crate::multi_repo::get_task(&tmp.0, &tid).unwrap();
    bad_task.repos[0].base_sha = "0000000000000000000000000000000000000000".into();
    std::fs::write(
        tmp.0.join(".taskmaster/multi_repo_tasks.json"),
        serde_json::to_vec_pretty(&vec![bad_task]).unwrap(),
    )
    .unwrap();
    let (st_err, diff_err) = call_http(&addr, Some(&tok), "GET", &format!("/api/multi-repo/tasks/{tid}/diff?repo=r1"), None).await;
    assert_eq!(st_err, 500, "git failure must surface 500 git_error, never empty diff: {diff_err}");
    assert_eq!(diff_err["status"], "git_error");

    // 7. Linked-machine delegation MUST NOT gain permissions beyond its parent run!
    let (st, enroll) = call_http(&addr, Some(&tok), "POST", "/api/runners/enroll", Some(serde_json::json!({ "label": "vps-1" }))).await;
    assert_eq!(st, 200, "{enroll}");
    let enroll_tok = enroll["enrollment"]["token"].as_str().unwrap().to_string();
    let (st, reg) = call_http(&addr, None, "POST", "/api/runners/register", Some(serde_json::json!({ "enrollment_token": enroll_tok, "name": "vps-1" }))).await;
    assert_eq!(st, 200, "{reg}");
    let runner_id = reg["runner"]["id"].as_str().unwrap().to_string();

    let (st_esc, esc) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/runners/{runner_id}/dispatch"),
        Some(serde_json::json!({
            "run_id": "s4-run",
            "kind": "worker",
            "prompt": "Try escalated run",
            "permission_mode": "full_access"
        })),
    )
    .await;
    assert_eq!(st_esc, 403, "delegated worker must not exceed parent permission: {esc}");
    assert_eq!(esc["code"], "permission_escalation");

    let (st_ok, job_ok) = call_http(
        &addr,
        Some(&tok),
        "POST",
        &format!("/api/runners/{runner_id}/dispatch"),
        Some(serde_json::json!({
            "run_id": "s4-run",
            "kind": "worker",
            "prompt": "Scoped worker job",
            "permission_mode": "supervised"
        })),
    )
    .await;
    assert_eq!(st_ok, 200, "{job_ok}");
    assert_eq!(job_ok["job"]["payload"]["effective_permission_mode"], "supervised");

    let _ = std::fs::remove_dir_all(&bare_a);
    let _ = std::fs::remove_dir_all(&bare_b);
    drop(server);
}

#[tokio::test]
async fn slice5_preview_url_readiness_waits_for_real_listener_and_never_marks_unlistening_ready() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call_http(
        addr: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
        if let Some(t) = token {
            req.push_str(&format!("authorization: Bearer {t}\r\n"));
        }
        if !payload.is_empty() {
            req.push_str("content-type: application/json\r\n");
            req.push_str(&format!("content-length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, body_out) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let parsed = serde_json::from_str(body_out).unwrap_or(serde_json::Value::Null);
        (code, parsed)
    }

    // Reserve two unused localhost ports and immediately release them.
    let port_ready = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let port_dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    let tmp = seeded("slice5-preview-ready");
    let delayed_url = format!("http://127.0.0.1:{port_ready}/app/ready");
    let dead_url = format!("http://127.0.0.1:{port_dead}/never-listens");

    // Configure two long-lived preview actions: one delayed real HTTP server, one that never listens.
    let srv_script = tmp.0.join("delayed_preview_srv.py");
    std::fs::write(
        &srv_script,
        format!(
            "import time, http.server, socketserver\ntime.sleep(0.5)\nclass H(http.server.BaseHTTPRequestHandler):\n    def do_GET(self):\n        self.send_response(200)\n        self.end_headers()\n        self.wfile.write(b'ok')\n    def log_message(self, *a):\n        pass\nsocketserver.TCPServer.allow_reuse_address = True\nsocketserver.TCPServer(('127.0.0.1', {port_ready}), H).serve_forever()\n"
        ),
    )
    .unwrap();
    let delayed_cmd = format!("python3 {}", srv_script.display());
    let dead_cmd = format!("echo 'pretending to listen on {dead_url}' && sleep 10");
    crate::project_config::save_extras(
        &tmp.0,
        &crate::project_config::ProjectExtras {
            actions: vec![
                crate::project_config::ProjectAction {
                    id: "delayed-preview".into(),
                    name: "Delayed Preview".into(),
                    command: delayed_cmd,
                    async_run: true,
                    stop_on_settle: true,
                    preview_url: Some(delayed_url.clone()),
                    auto_open_preview: true,
                    ..Default::default()
                },
                crate::project_config::ProjectAction {
                    id: "dead-preview".into(),
                    name: "Dead Preview".into(),
                    command: dead_cmd,
                    async_run: true,
                    stop_on_settle: true,
                    preview_url: Some(dead_url.clone()),
                    auto_open_preview: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    )
    .unwrap();

    let records = Records::files(&tmp.0);
    records.save_events("s5-prev", &[tm_core::Event::PlanReady(plan(&[("a", &[])]))]).unwrap();
    records
        .save_meta(
            "s5-prev",
            &crate::store::Meta {
                parallel: 1,
                branch: None,
                base: None,
                template: None,
                focused: false,
                computer_use: None,
            },
        )
        .unwrap();

    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let options = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(options).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let (_, paired) = call_http(&addr, None, "POST", "/api/pair", Some(serde_json::json!({ "code": code }))).await;
    let tok = paired["token"].as_str().unwrap().to_string();

    let (st, list) = call_http(&addr, Some(&tok), "GET", "/api/runs/s5-prev/actions", None).await;
    assert_eq!(st, 200, "{list}");
    let delayed_hash = list["actions"].as_array().unwrap().iter().find(|a| a["id"] == "delayed-preview").unwrap()["hash"].as_str().unwrap().to_string();
    let dead_hash = list["actions"].as_array().unwrap().iter().find(|a| a["id"] == "dead-preview").unwrap()["hash"].as_str().unwrap().to_string();

    // 1. Start delayed server: MUST NOT be marked ready immediately before it binds!
    let (st, p1) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s5-prev/actions/delayed-preview/run",
        Some(serde_json::json!({ "approved_hash": delayed_hash })),
    )
    .await;
    assert_eq!(st, 200, "{p1}");
    let p1_id = p1["process"]["id"].as_str().unwrap().to_string();
    assert_eq!(p1["process"]["url_ready"], false, "configured URL must NOT be marked ready before listening: {p1}");
    assert!(p1["process"]["ready_url"].is_null(), "ready_url must be null before listening: {p1}");
    assert_eq!(p1["process"]["target_url"], delayed_url);

    // Wait until the delayed server actually binds and responds to HTTP probe -> exact URL + path becomes ready!
    let mut became_ready = None;
    for _ in 0..35 {
        let (_, cur) = call_http(&addr, Some(&tok), "GET", "/api/runs/s5-prev/actions", None).await;
        if let Some(proc_v) = cur["processes"].as_array().unwrap().iter().find(|p| p["id"] == p1_id)
            && proc_v["url_ready"] == true
        {
            became_ready = proc_v["ready_url"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(became_ready.as_deref(), Some(delayed_url.as_str()), "exact ready URL including port and path must become ready after server binds");

    // 2. Start never-listening process: MUST NEVER become ready even after printing URL!
    let (st, p2) = call_http(
        &addr,
        Some(&tok),
        "POST",
        "/api/runs/s5-prev/actions/dead-preview/run",
        Some(serde_json::json!({ "approved_hash": dead_hash })),
    )
    .await;
    assert_eq!(st, 200, "{p2}");
    let p2_id = p2["process"]["id"].as_str().unwrap().to_string();
    tokio::time::sleep(std::time::Duration::from_millis(550)).await;
    let (_, cur2) = call_http(&addr, Some(&tok), "GET", "/api/runs/s5-prev/actions", None).await;
    let dead_proc = cur2["processes"].as_array().unwrap().iter().find(|p| p["id"] == p2_id).unwrap();
    assert_eq!(dead_proc["url_ready"], false, "unlistening process MUST NEVER be marked ready: {dead_proc}");
    assert!(dead_proc["ready_url"].is_null(), "unlistening process MUST keep ready_url null: {dead_proc}");
    assert_eq!(dead_proc["target_url"], dead_url);

    // Stop both processes cleanly.
    let _ = call_http(&addr, Some(&tok), "POST", &format!("/api/runs/s5-prev/actions/processes/{p1_id}/stop"), Some(serde_json::json!({}))).await;
    let _ = call_http(&addr, Some(&tok), "POST", &format!("/api/runs/s5-prev/actions/processes/{p2_id}/stop"), Some(serde_json::json!({}))).await;
    drop(server);
}





#[tokio::test]
async fn desktop_stream_rejects_unpaired_viewers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let tmp = repo("desktop-stream-auth");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(opts).await.unwrap();
    let addr = server.url.trim_start_matches("http://").trim_end_matches('/');
    let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET /api/computer/screen/stream HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 401"), "{:?}", response.lines().next());
}

/// A viewer that names a session must get that bot's screen or a refusal, never some other screen.
#[tokio::test]
async fn screen_requests_name_the_session_they_are_about() {
    let tmp = repo("screen-session");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(opts).await.unwrap();
    let base = server.url.trim_end_matches('/').to_string();
    let answers = tokio::task::spawn_blocking(move || {
        let paired: serde_json::Value =
            ureq::post(&format!("{base}/api/pair")).send_json(serde_json::json!({ "code": code })).unwrap().into_json().unwrap();
        let token = format!("Bearer {}", paired["token"].as_str().unwrap());
        let status = |r: Result<ureq::Response, ureq::Error>| match r {
            Ok(r) => r.status(),
            Err(ureq::Error::Status(code, _)) => code,
            Err(err) => panic!("{err}"),
        };
        let named = serde_json::json!({ "session_id": "comp-nobody", "action": "wait", "watch": true });
        [
            status(ureq::get(&format!("{base}/api/computer/screen/stream?session_id=comp-nobody")).set("authorization", &token).call()),
            status(ureq::post(&format!("{base}/api/computer/screen")).set("authorization", &token).send_json(named)),
        ]
    })
    .await
    .unwrap();
    assert_eq!(answers, [404, 404]);
}

#[tokio::test]
async fn polled_endpoints_return_etag_and_304_not_modified() {
    let tmp = repo("etag-polled");
    let auth = Arc::new(crate::auth::PairingAuth::new(Records::files(&tmp.0)).unwrap());
    let code = auth.code().to_string();
    let opts = crate::api::ServerOptions::new(&tmp.0, "127.0.0.1:0".parse().unwrap(), auth);
    let server = crate::api::Server::serve(opts).await.unwrap();
    let base = server.url.trim_end_matches('/').to_string();
    tokio::task::spawn_blocking(move || {
        let paired: serde_json::Value = ureq::post(&format!("{base}/api/pair"))
            .send_json(serde_json::json!({ "code": code }))
            .unwrap()
            .into_json()
            .unwrap();
        let token = format!("Bearer {}", paired["token"].as_str().unwrap());
        for path in [
            "/api/bots",
            "/api/inbox/bots?offset=0",
            "/api/bots/taskmaster-pa/cards",
            "/api/bots/taskmaster-pa/pages",
            "/api/computer/status",
            "/api/runs",
        ] {
            let first = ureq::get(&format!("{base}{path}"))
                .set("authorization", &token)
                .call()
                .unwrap();
            assert_eq!(first.status(), 200, "first GET {path}");
            let etag = first
                .header("etag")
                .unwrap_or_else(|| panic!("missing ETag header on {path}"))
                .to_string();
            let second = ureq::get(&format!("{base}{path}"))
                .set("authorization", &token)
                .set("if-none-match", &etag)
                .call()
                .unwrap();
            assert_eq!(second.status(), 304, "expected 304 Not Modified on {path}");
        }
    })
    .await
    .unwrap();
}
