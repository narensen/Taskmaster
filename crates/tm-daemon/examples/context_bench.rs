//! Agentic A/B evaluation harness for `tm-flow` context management vs. naive baseline.
//!
//! Holds the agent harness and model fixed and swaps ONLY whether `.flow` MCP retrieval
//! (`flow_query`: `smart_context`, `search`, `impact`, `source`) is attached:
//!
//! ```text
//! cargo run --release --offline -p tm-daemon --example context_bench -- \
//!     --harness grok --model grok-4.7 --out bench/context_results.jsonl
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::Context;
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use tm_daemon::flow_tools::{FlowAblationPolicy, FlowSchemaMode, FlowTools};
use tm_daemon::live::Live;
use tm_daemon::store::FileStore;
use tm_dictionary::{Grant, LocalStore, McpState};
use tm_harness::{DictionaryAccess, HarnessEvent, WorkerTask, WorktreeGate, harness};

#[derive(Clone)]
struct ContextTask {
    id: &'static str,
    lang: &'static str,
    prompt: &'static str,
    files: Vec<(&'static str, String)>,
    hidden_test_file: &'static str,
    hidden_test_content: &'static str,
    hidden_test_cmd: &'static [&'static str],
}

#[derive(Debug, Default, Clone)]
struct McpStats {
    flow_calls: usize,
    flow_errors: usize,
    flow_bytes: usize,
}

#[derive(Debug, Serialize)]
struct BenchRow {
    task_id: String,
    lang: String,
    arm: String,
    schema: String,
    schema_bytes: usize,
    ablation: String,
    harness: String,
    model: String,
    passed: bool,
    agent_ok: bool,
    seconds: f64,
    turns: Option<u32>,
    tool_calls: usize,
    read_calls: usize,
    grep_calls: usize,
    flow_calls: usize,
    flow_errors: usize,
    flow_bytes: usize,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    cost_usd: Option<f64>,
    error: Option<String>,
}

fn build_tasks() -> Vec<ContextTask> {
    // Task 1: Cross-file Python bugfix + feature across 3 interacting modules hidden among 28 distractor files.
    let mut py_files: Vec<(&'static str, String)> = Vec::new();
    let pad_a: String = (0..18)
        .map(|i| format!("def distractor_alpha_{i}(x: int) -> int:\n    return (x * {i}) + 7\n\n"))
        .collect();
    let pad_b: String = (0..18)
        .map(|i| format!("def distractor_beta_{i}(s: str) -> str:\n    return f'{{s}}:{i}'\n\n"))
        .collect();
    py_files.push(("app/workers/alpha_0.py", pad_a.clone()));
    py_files.push(("app/workers/alpha_1.py", pad_a.clone()));
    py_files.push(("app/workers/alpha_2.py", pad_a.clone()));
    py_files.push(("app/workers/beta_0.py", pad_b.clone()));
    py_files.push(("app/workers/beta_1.py", pad_b.clone()));
    py_files.push(("app/workers/beta_2.py", pad_b.clone()));
    py_files.push((
        "app/services/token_clock.py",
        "class TokenClock:\n    \"\"\"Provides deterministic epoch seconds for session expiry checks.\"\"\"\n    def __init__(self, now: int = 1000) -> None:\n        self.now = now\n    def current_ts(self) -> int:\n        return self.now\n".into(),
    ));
    py_files.push((
        "app/services/auth_session.py",
        "from app.services.token_clock import TokenClock\n\nclass SessionStore:\n    \"\"\"Tracks issued bearer sessions and enforces expiry + revocation.\"\"\"\n    def __init__(self, clock: TokenClock) -> None:\n        self.clock = clock\n        self._sessions = {}\n        self._revoked = set()\n\n    def issue(self, sid: str, user: str, ttl: int) -> None:\n        self._sessions[sid] = {'user': user, 'exp': self.clock.current_ts() + ttl}\n\n    def revoke(self, sid: str) -> None:\n        self._revoked.add(sid)\n\n    def verify(self, sid: str) -> str | None:\n        rec = self._sessions.get(sid)\n        if not rec:\n            return None\n        # BUG: revoked sessions are not rejected here and exact expiry boundary exp == now should stay valid!\n        if self.clock.current_ts() >= rec['exp']:\n            return None\n        return rec['user']\n".into(),
    ));
    py_files.push((
        "app/services/gateway.py",
        "from app.services.auth_session import SessionStore\n\ndef authorize_header(store: SessionStore, header: str) -> dict:\n    \"\"\"Authorize `Bearer <sid>` header and return identity or raise ValueError.\"\"\"\n    if not header.startswith('Bearer '):\n        raise ValueError('missing bearer prefix')\n    sid = header[7:].strip()\n    user = store.verify(sid)\n    if user is None:\n        raise ValueError('unauthorized session')\n    return {'user': user, 'sid': sid}\n".into(),
    ));

    // Task 2: Cross-file JS/ESM completion + bugfix across 3 modules with distractors.
    let mut js_files: Vec<(&'static str, String)> = Vec::new();
    let js_pad: String = (0..18)
        .map(|i| format!("export function noisyUtil{i}(v) {{ return v + {i}; }}\n"))
        .collect();
    js_files.push(("src/noise/m1.mjs", js_pad.clone()));
    js_files.push(("src/noise/m2.mjs", js_pad.clone()));
    js_files.push(("src/noise/m3.mjs", js_pad.clone()));
    js_files.push((
        "src/quota/window.mjs",
        "/** Rolling window calculator for request budgets. */\nexport function remainingQuota(limit, used, grace = 0) {\n  return Math.max(0, limit - used);\n}\n".into(),
    ));
    js_files.push((
        "src/quota/limiter.mjs",
        "import { remainingQuota } from './window.mjs';\n\nexport class QuotaLimiter {\n  constructor(limit, grace = 0) {\n    this.limit = limit;\n    this.grace = grace;\n    this.counts = new Map();\n  }\n  consume(key, cost = 1) {\n    const used = this.counts.get(key) ?? 0;\n    const rem = remainingQuota(this.limit, used, this.grace);\n    if (cost > rem) return { allowed: false, remaining: rem };\n    this.counts.set(key, used + cost);\n    return { allowed: true, remaining: remainingQuota(this.limit, used + cost, this.grace) };\n  }\n}\n".into(),
    ));
    js_files.push((
        "src/quota/headers.mjs",
        "export function rateHeaders(result) {\n  return {\n    'X-Allowed': result.allowed ? 'true' : 'false',\n    'X-Remaining': String(result.remaining),\n  };\n}\n".into(),
    ));

    vec![
        ContextTask {
            id: "py-auth-expiry-revocation",
            lang: "python",
            prompt: "Fix `SessionStore.verify` in this repository so that: (1) revoked session IDs in `self._revoked` always return `None`, and (2) an exact boundary `clock.current_ts() == rec['exp']` is STILL valid (only strictly past `> rec['exp']` expires). Keep `authorize_header` working cleanly and edit only what is needed.",
            files: py_files,
            hidden_test_file: "_hidden_eval_test.py",
            hidden_test_content: "from app.services.token_clock import TokenClock\nfrom app.services.auth_session import SessionStore\nfrom app.services.gateway import authorize_header\n\nclk = TokenClock(100)\nstore = SessionStore(clk)\nstore.issue('s1', 'alice', 50)\nassert authorize_header(store, 'Bearer s1')['user'] == 'alice'\nclk.now = 150\nassert authorize_header(store, 'Bearer s1')['user'] == 'alice'\nstore.revoke('s1')\nassert store.verify('s1') is None\nclk.now = 151\nstore.issue('s2', 'bob', 10)\nclk.now = 162\nassert store.verify('s2') is None\nprint('PASS')\n",
            hidden_test_cmd: &["python3", "_hidden_eval_test.py"],
        },
        ContextTask {
            id: "js-quota-grace",
            lang: "javascript",
            prompt: "Update `remainingQuota(limit, used, grace = 0)` so `grace` adds extra temporary allowance above `limit` (`Math.max(0, limit + grace - used)`), and make sure `QuotaLimiter.consume` and `rateHeaders` work consistently with it. Edit only what is needed.",
            files: js_files,
            hidden_test_file: "_hidden_eval_test.mjs",
            hidden_test_content: "import assert from 'node:assert/strict';\nimport { QuotaLimiter } from './src/quota/limiter.mjs';\nimport { rateHeaders } from './src/quota/headers.mjs';\nconst ql = new QuotaLimiter(2, 1);\nassert.equal(ql.consume('u1', 2).allowed, true);\nconst third = ql.consume('u1', 1);\nassert.equal(third.allowed, true);\nassert.equal(third.remaining, 0);\nconst fourth = ql.consume('u1', 1);\nassert.equal(fourth.allowed, false);\nassert.deepEqual(rateHeaders(fourth), { 'X-Allowed': 'false', 'X-Remaining': '0' });\nconsole.log('PASS');\n",
            hidden_test_cmd: &["node", "_hidden_eval_test.mjs"],
        },
    ]
}

fn temp_ws(label: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tm-ctx-bench-{label}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn seed_repo(dir: &Path, files: &[(&str, String)], build_flow: bool) -> anyhow::Result<()> {
    for (rel, content) in files {
        let dst = dir.join(rel);
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(dst, content)?;
    }
    Command::new("git").args(["-C", &dir.display().to_string(), "init", "-q"]).output()?;
    Command::new("git").args(["-C", &dir.display().to_string(), "add", "."]).output()?;
    Command::new("git")
        .args(["-C", &dir.display().to_string(), "-c", "user.email=bench@tm", "-c", "user.name=bench", "commit", "-q", "-m", "seed"])
        .output()?;
    if build_flow {
        tm_flow::build(dir)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_one_arm_in_dir(
    dir: PathBuf,
    task_id: &str,
    lang: &str,
    prompt: &str,
    arm: &str,
    schema_mode: FlowSchemaMode,
    ablation_policy: &FlowAblationPolicy,
    harness_id: &str,
    model: Option<String>,
    use_flow: bool,
    timeout_secs: u64,
    hidden_test: Option<(&str, &str, &[&str])>,
    patch_out: Option<&Path>,
    cleanup_dir: bool,
) -> anyhow::Result<BenchRow> {
    if use_flow && !dir.join(tm_flow::FLOW_DIR).is_dir() {
        tm_flow::build(&dir)?;
    }

    let mcp_stats = Arc::new(Mutex::new(McpStats::default()));
    let mut schema_bytes = 0usize;
    let (dictionary, _server_handle) = if use_flow {
        let dict_dir = dir.join(".bench-dict");
        let comm_dir = dir.join(".bench-comm");
        let mcp = McpState::with_commons(LocalStore::open(&dict_dir)?, LocalStore::open(&comm_dir)?);
        let store = Arc::new(FileStore::in_project(&dir));
        let live = Arc::new(Live::new(store));
        let flow = FlowTools::with_options(dir.clone(), live, schema_mode, ablation_policy.clone());
        let grant = Grant { run: "bench".into(), page: "worker".into(), unit: String::new() };
        schema_bytes = flow.schema_bytes(&grant);
        mcp.extend(flow);
        let stats_cb = mcp_stats.clone();
        mcp.on_reply(Arc::new(move |rec| {
            let mut g = stats_cb.lock().unwrap();
            if rec.tool == "flow_query" {
                g.flow_calls += 1;
                g.flow_bytes += rec.reply_bytes;
                if rec.is_error {
                    g.flow_errors += 1;
                }
            }
        }));
        let tok = format!("bench-tok-{}", std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
        mcp.grant(&tok, grant);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, tm_dictionary::router(mcp)).await;
        });
        (
            Some(DictionaryAccess {
                name: "dictionary".into(),
                url: format!("http://{addr}/mcp"),
                bearer_token: tok,
            }),
            Some(srv),
        )
    } else {
        (None, None)
    };

    let brief = if use_flow {
        format!(
            "Code knowledge graph `.flow` is available via `flow_query` (`locate`, `smart_context`, `search`, `impact`, `source`). Use `flow_query(op=\"locate\")` or `smart_context` to pinpoint symbols instead of scanning unrelated files; if the exact file is already named in the task, inspect/edit it directly.\n\nTask:\n{prompt}"
        )
    } else {
        format!("Task:\n{prompt}")
    };

    let wt = WorkerTask {
        brief,
        cwd: dir.clone(),
        model: model.clone(),
        effort: None,
        dictionary,
        timeout: Duration::from_secs(timeout_secs),
        stall: None,
        read_only: false,
        code_mode: false,
        shell: None,
        permission_mode: None,
        native_search: false,
        hold: None, output_schema: None, user_mcp_servers: Vec::new(),
        live: None,
    };

    let (tx, mut rx) = mpsc::channel::<HarnessEvent>(1024);
    let tool_counts = Arc::new(Mutex::new((0usize, 0usize, 0usize)));
    let tc = tool_counts.clone();
    let drain = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let HarnessEvent::ToolCall { name, .. } = ev {
                let low = name.to_ascii_lowercase();
                let mut g = tc.lock().unwrap();
                g.0 += 1;
                if low.contains("read") || low.contains("view") || low.contains("cat") {
                    g.1 += 1;
                }
                if low.contains("grep") || low.contains("search") || low.contains("find") || low.contains("glob") {
                    g.2 += 1;
                }
            }
        }
    });

    let started = Instant::now();
    let gate = Arc::new(WorktreeGate::new(&dir, vec![]).with_full_access());
    let res = harness(harness_id)?.run(wt, gate, tx).await;
    let seconds = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    let _ = drain.await;

    let (agent_ok, usage, cost_usd, turns, err_str) = match res {
        Ok(s) => (s.ok, s.usage, s.cost_usd, s.requests, if s.ok { None } else { Some(format!("denied={:?}", s.denied)) }),
        Err(e) => (false, Default::default(), None, None, Some(format!("{e:#}"))),
    };

    if let Some(pout) = patch_out {
        let diff_out = Command::new("git")
            .args(["-C", &dir.display().to_string(), "diff"])
            .output()
            .context("capturing git diff")?;
        if let Some(parent) = pout.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(pout, &diff_out.stdout)?;
    }

    let passed = if let Some((tfile, tcontent, tcmd)) = hidden_test {
        let test_dst = dir.join(tfile);
        std::fs::write(&test_dst, tcontent)?;
        let test_out = Command::new(tcmd[0])
            .args(&tcmd[1..])
            .current_dir(&dir)
            .output()
            .context("running hidden test")?;
        test_out.status.success()
    } else {
        agent_ok
    };

    let (tool_calls, read_calls, grep_calls) = *tool_counts.lock().unwrap();
    let ms = mcp_stats.lock().unwrap().clone();
    let _ = std::fs::remove_dir_all(dir.join(".bench-dict"));
    let _ = std::fs::remove_dir_all(dir.join(".bench-comm"));
    if cleanup_dir {
        let _ = std::fs::remove_dir_all(&dir);
    }

    let schema_label = match schema_mode {
        FlowSchemaMode::Slim => "slim",
        FlowSchemaMode::Verbose => "verbose",
    };
    let ablation_label = match ablation_policy {
        FlowAblationPolicy::Auto => "auto".to_string(),
        FlowAblationPolicy::Fixed(s) => s.clone(),
    };

    Ok(BenchRow {
        task_id: task_id.into(),
        lang: lang.into(),
        arm: arm.into(),
        schema: if use_flow { schema_label.into() } else { "none".into() },
        schema_bytes,
        ablation: if use_flow { ablation_label } else { "none".into() },
        harness: harness_id.into(),
        model: model.unwrap_or_else(|| "default".into()),
        passed,
        agent_ok,
        seconds,
        turns,
        tool_calls,
        read_calls,
        grep_calls,
        flow_calls: ms.flow_calls,
        flow_errors: ms.flow_errors,
        flow_bytes: ms.flow_bytes,
        input_tokens: usage.input,
        cache_read_tokens: usage.cache_read,
        cache_write_tokens: usage.cache_write,
        output_tokens: usage.output,
        cost_usd,
        error: err_str,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pairs: Vec<(String, Option<String>)> = Vec::new();
    let mut out_path: Option<PathBuf> = None;
    let mut cur_harness = String::from("grok");
    let mut repo_dir: Option<PathBuf> = None;
    let mut ext_task_id = String::from("external-task");
    let mut ext_lang = String::from("python");
    let mut prompt_file: Option<PathBuf> = None;
    let mut arm_filter: Option<String> = None;
    let mut patch_out: Option<PathBuf> = None;
    let mut schema_mode = FlowSchemaMode::Slim;
    let mut ablation_policy = FlowAblationPolicy::Auto;
    let mut timeout_secs = 240u64;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--harness" => {
                cur_harness = args.get(i + 1).context("--harness needs value")?.clone();
                i += 2;
            }
            "--model" => {
                let m = args.get(i + 1).context("--model needs value")?.clone();
                pairs.push((cur_harness.clone(), Some(m)));
                i += 2;
            }
            "--spec" => {
                // `<harness>:<model>` shorthand
                let s = args.get(i + 1).context("--spec needs harness:model")?;
                if let Some((h, m)) = s.split_once(':') {
                    pairs.push((h.to_string(), Some(m.to_string())));
                } else {
                    pairs.push((s.to_string(), None));
                }
                i += 2;
            }
            "--out" => {
                out_path = Some(PathBuf::from(args.get(i + 1).context("--out needs path")?));
                i += 2;
            }
            "--repo-dir" => {
                repo_dir = Some(PathBuf::from(args.get(i + 1).context("--repo-dir needs path")?));
                i += 2;
            }
            "--task-id" => {
                ext_task_id = args.get(i + 1).context("--task-id needs value")?.clone();
                i += 2;
            }
            "--language" | "--lang" => {
                ext_lang = args.get(i + 1).context("--language needs value")?.clone();
                i += 2;
            }
            "--prompt-file" => {
                prompt_file = Some(PathBuf::from(args.get(i + 1).context("--prompt-file needs path")?));
                i += 2;
            }
            "--arm" => {
                arm_filter = Some(args.get(i + 1).context("--arm needs baseline|tm_flow")?.clone());
                i += 2;
            }
            "--schema" => {
                let s = args.get(i + 1).context("--schema needs slim|verbose")?;
                schema_mode = match s.as_str() {
                    "slim" => FlowSchemaMode::Slim,
                    "verbose" => FlowSchemaMode::Verbose,
                    other => anyhow::bail!("unknown --schema `{other}` (use slim|verbose)"),
                };
                i += 2;
            }
            "--ablation" => {
                let s = args.get(i + 1).context("--ablation needs mode")?;
                ablation_policy = if s == "auto" {
                    FlowAblationPolicy::Auto
                } else {
                    FlowAblationPolicy::Fixed(s.clone())
                };
                i += 2;
            }
            "--timeout" => {
                timeout_secs = args
                    .get(i + 1)
                    .context("--timeout needs seconds")?
                    .parse()
                    .context("invalid --timeout")?;
                i += 2;
            }
            "--patch-out" => {
                patch_out = Some(PathBuf::from(args.get(i + 1).context("--patch-out needs path")?));
                i += 2;
            }
            other => anyhow::bail!("unknown arg `{other}`"),
        }
    }
    if pairs.is_empty() {
        pairs.push((cur_harness, None));
    }

    let mut rows = Vec::new();
    if let Some(rdir) = repo_dir {
        let pfile = prompt_file.context("--prompt-file is required with --repo-dir")?;
        let prompt = std::fs::read_to_string(&pfile)?;
        let arm = arm_filter.unwrap_or_else(|| "tm_flow".into());
        let use_flow = arm != "baseline";
        for (h, m) in pairs {
            let row = run_one_arm_in_dir(
                rdir.clone(),
                &ext_task_id,
                &ext_lang,
                &prompt,
                &arm,
                schema_mode,
                &ablation_policy,
                &h,
                m.clone(),
                use_flow,
                timeout_secs,
                None,
                patch_out.as_deref(),
                false,
            )
            .await?;
            let line = serde_json::to_string(&row)?;
            println!("{line}");
            if let Some(p) = &out_path {
                use std::io::Write;
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p)?;
                writeln!(f, "{line}")?;
            }
            rows.push(row);
        }
        return Ok(());
    }

    let tasks = build_tasks();
    for (h, m) in pairs {
        for task in &tasks {
            for (arm, use_flow) in [("baseline", false), ("tm_flow", true)] {
                let dir = temp_ws(&format!("{}-{arm}", task.id));
                seed_repo(&dir, &task.files, use_flow)?;
                let row = run_one_arm_in_dir(
                    dir,
                    task.id,
                    task.lang,
                    task.prompt,
                    arm,
                    schema_mode,
                    &ablation_policy,
                    &h,
                    m.clone(),
                    use_flow,
                    timeout_secs,
                    Some((task.hidden_test_file, task.hidden_test_content, task.hidden_test_cmd)),
                    None,
                    true,
                )
                .await?;
                let line = serde_json::to_string(&row)?;
                println!("{line}");
                if let Some(p) = &out_path {
                    use std::io::Write;
                    if let Some(parent) = p.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p)?;
                    writeln!(f, "{line}")?;
                }
                rows.push(row);
            }
        }
    }

    // Print compact comparison summary by (harness, model, arm).
    let mut groups: BTreeMap<(String, String, String), Vec<&BenchRow>> = BTreeMap::new();
    for r in &rows {
        groups
            .entry((r.harness.clone(), r.model.clone(), r.arm.clone()))
            .or_default()
            .push(r);
    }
    eprintln!("\n=== Agentic Context Benchmark Summary ===");
    eprintln!("BACKBONE              ARM       PASS   TIME(s)  TOOLS  FLOW  IN_TOK   OUT_TOK");
    for ((h, m, arm), grp) in groups {
        let passed = grp.iter().filter(|r| r.passed).count();
        let avg_s: f64 = grp.iter().map(|r| r.seconds).sum::<f64>() / grp.len() as f64;
        let tools: usize = grp.iter().map(|r| r.tool_calls).sum();
        let flows: usize = grp.iter().map(|r| r.flow_calls).sum();
        let inp: u64 = grp.iter().map(|r| r.input_tokens).sum();
        let outp: u64 = grp.iter().map(|r| r.output_tokens).sum();
        eprintln!(
            "{:<20}  {:<8}  {}/{}   {:>6.1}   {:>4}   {:>3}   {:>6}   {:>6}",
            format!("{h}:{m}"),
            arm,
            passed,
            grp.len(),
            avg_s,
            tools,
            flows,
            inp,
            outp
        );
    }
    Ok(())
}
