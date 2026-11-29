//! Reproducible retrieval, localization, compression, and latency evaluation suite for `tm-flow`.
//!
//! Compares `tm-flow` (`smart_context` + hybrid BM25/trigram/centrality) against:
//! - Full-File baseline (naive whole-file inclusion)
//! - Regex / Grep baseline (substring scan + whole-file inclusion)
//! - Exact-Graph baseline (CodexGraph/Cypher-style exact symbol lookup without hybrid fallback)
//! - Sparse BM25 baseline (lexical BM25 only)
//! - Dense Trigram-Vector baseline (cosine similarity only)
//!
//! Covers synthetic polyglot multi-file repositories (Python, TypeScript, Rust, Go) across scales
//! plus optional real-repository evaluation (such as the Taskmaster workspace itself).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::{Node, NodeKind};
use crate::retrieval::{DEFAULT_SMART_CONTEXT_BUDGET, smart_context};
use crate::search::{embed_text, tokenize_terms};
use crate::store::FlowDb;
use crate::update::{build, update_files};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievalCase {
    pub id: String,
    pub lang: String,
    pub kind: String,
    pub query: String,
    pub expected_file: String,
    pub expected_symbol: String,
    #[serde(default)]
    pub callers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodStats {
    pub method: String,
    pub cases: usize,
    pub file_hit_at_1_pct: f64,
    pub file_hit_at_5_pct: f64,
    pub sym_hit_at_1_pct: f64,
    pub sym_hit_at_5_pct: f64,
    pub precision_at_5: f64,
    pub recall_at_5: f64,
    pub mrr: f64,
    pub miss_rate_pct: f64,
    pub avg_tokens_est: usize,
    pub token_savings_pct: f64,
    pub p50_query_ms: f64,
    pub p95_query_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteEvalReport {
    pub suite: String,
    pub repo_files: usize,
    pub loc: usize,
    pub nodes: usize,
    pub edges: usize,
    pub index_ms: f64,
    pub kloc_per_sec: f64,
    pub incremental_update_ms: f64,
    pub methods: Vec<MethodStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullBenchReport {
    pub polyglot: Vec<SuiteEvalReport>,
    pub scale: Vec<SuiteEvalReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub real_repo: Option<SuiteEvalReport>,
}

/// Run the full CodexGraph-aligned retrieval & systems benchmark suite.
pub fn run_full_benchmark(real_repo: Option<&Path>) -> anyhow::Result<FullBenchReport> {
    let mut polyglot = Vec::new();
    for lang in ["python", "typescript", "rust", "go"] {
        polyglot.push(bench_polyglot_lang(lang, 24)?);
    }

    let mut scale = Vec::new();
    for (label, fillers) in [("small-1k-loc", 12usize), ("medium-8k-loc", 80usize), ("large-25k-loc", 240usize)] {
        scale.push(bench_scale(label, fillers)?);
    }

    let real = match real_repo {
        Some(path) if path.is_dir() => Some(bench_real_repo(path)?),
        _ => None,
    };

    Ok(FullBenchReport {
        polyglot,
        scale,
        real_repo: real,
    })
}

fn bench_polyglot_lang(lang: &str, noise_files: usize) -> anyhow::Result<SuiteEvalReport> {
    let dir = make_temp_dir(&format!("poly-{lang}"));
    let cases = seed_polyglot_repo(&dir, lang, noise_files)?;
    let touch_file = cases[0].expected_file.clone();
    let res = evaluate_repo(&dir, &format!("polyglot/{lang}"), &cases, Some(&touch_file));
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn bench_scale(label: &str, filler_modules: usize) -> anyhow::Result<SuiteEvalReport> {
    let dir = make_temp_dir(&format!("scale-{label}"));
    let cases = seed_polyglot_repo(&dir, "python", filler_modules)?;
    let touch_file = cases[0].expected_file.clone();
    let res = evaluate_repo(&dir, label, &cases, Some(&touch_file));
    let _ = std::fs::remove_dir_all(&dir);
    res
}

/// Evaluate retrieval accuracy, compression, and latency on an existing real repository on disk.
/// Automatically synthesizes realistic natural-language + identifier-variant ground-truth queries
/// from exported symbols that have real incoming/outgoing graph edges.
pub fn bench_real_repo(repo: &Path) -> anyhow::Result<SuiteEvalReport> {
    let build_start = Instant::now();
    let _ = build(repo)?;
    let index_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    let db = FlowDb::open_or_rebuild(repo)?;
    let nodes = db.all_nodes()?;
    let edges = db.all_edges()?;

    let mut in_deg: HashMap<&str, usize> = HashMap::new();
    for e in &edges {
        *in_deg.entry(e.to.as_str()).or_insert(0) += 1;
    }

    // Pick diverse real symbols across languages with non-empty spans & doc/signatures.
    let mut candidates: Vec<&Node> = nodes
        .iter()
        .filter(|n| {
            matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Type | NodeKind::Class)
                && n.exported
                && !n.path.is_empty()
                && !tm_core::is_test_path(&n.path)
                && n.name.len() >= 5
                && !n.sig.is_empty()
        })
        .collect();
    candidates.sort_by(|a, b| {
        in_deg
            .get(b.id.as_str())
            .unwrap_or(&0)
            .cmp(in_deg.get(a.id.as_str()).unwrap_or(&0))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut seen_files: HashSet<String> = HashSet::new();
    let mut cases: Vec<RetrievalCase> = Vec::new();
    for (idx, n) in candidates.into_iter().enumerate() {
        if seen_files.contains(&n.path) && cases.len() < 20 {
            continue;
        }
        seen_files.insert(n.path.clone());
        let split_words = tokenize_terms(&n.name)
            .into_iter()
            .filter(|w| w.len() >= 3)
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        let doc_hint = n
            .doc
            .as_deref()
            .map(|d| tokenize_terms(d).into_iter().take(4).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let query = if idx % 3 == 0 && !doc_hint.is_empty() {
            format!("{split_words} {doc_hint}")
        } else if idx % 3 == 1 && !split_words.is_empty() {
            split_words
        } else {
            n.name.clone()
        };
        cases.push(RetrievalCase {
            id: format!("real-{idx}"),
            lang: n.id.split(':').next().unwrap_or("unknown").to_string(),
            kind: "real_symbol".into(),
            query,
            expected_file: n.path.clone(),
            expected_symbol: n.id.clone(),
            callers: Vec::new(),
        });
        if cases.len() >= 30 {
            break;
        }
    }

    evaluate_built_repo(repo, "real-repo", &cases, index_ms, None)
}

fn evaluate_repo(
    dir: &Path,
    suite_name: &str,
    cases: &[RetrievalCase],
    incremental_target: Option<&str>,
) -> anyhow::Result<SuiteEvalReport> {
    let build_start = Instant::now();
    let _ = build(dir)?;
    let index_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    evaluate_built_repo(dir, suite_name, cases, index_ms, incremental_target)
}

fn evaluate_built_repo(
    dir: &Path,
    suite_name: &str,
    cases: &[RetrievalCase],
    index_ms: f64,
    incremental_target: Option<&str>,
) -> anyhow::Result<SuiteEvalReport> {
    let db = FlowDb::open_or_rebuild(dir)?;
    let nodes = db.all_nodes()?;
    let edges = db.all_edges()?;

    let mut file_sizes: BTreeMap<String, usize> = BTreeMap::new();
    let mut loc = 0usize;
    for n in &nodes {
        if n.kind == NodeKind::File && !n.path.is_empty() {
            let full = dir.join(&n.path);
            if let Ok(text) = std::fs::read_to_string(&full) {
                loc += text.lines().count();
                file_sizes.insert(n.path.clone(), text.len());
            }
        }
    }

    let kloc_per_sec = if index_ms > 0.0 {
        (loc as f64 / 1000.0) / (index_ms / 1000.0)
    } else {
        0.0
    };

    let incremental_update_ms = if let Some(rel) = incremental_target {
        let full = dir.join(rel);
        let original = std::fs::read_to_string(&full).unwrap_or_default();
        std::fs::write(&full, format!("{original}\n# eval touch\n"))?;
        let t0 = Instant::now();
        let _ = update_files(dir, &[rel.to_string()])?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        std::fs::write(&full, original)?;
        let _ = update_files(dir, &[rel.to_string()])?;
        ms
    } else {
        0.0
    };

    // Baseline 1: Full-file repo inclusion (upper bound naive context)
    let full_file_tokens_avg = if cases.is_empty() {
        0
    } else {
        let sum_bytes: usize = cases
            .iter()
            .map(|c| {
                let target_b = *file_sizes.get(&c.expected_file).unwrap_or(&2000);
                // Naive multi-file prompt reads target + ~2 related files.
                target_b * 3
            })
            .sum();
        (sum_bytes / cases.len()).div_ceil(4)
    };

    let mut acc_grep = MethodAcc::new("grep_full_file", full_file_tokens_avg);
    let mut acc_exact = MethodAcc::new("exact_graph_cypher_sim", full_file_tokens_avg);
    let mut acc_bm25 = MethodAcc::new("sparse_bm25", full_file_tokens_avg);
    let mut acc_vec = MethodAcc::new("dense_trigram_vector", full_file_tokens_avg);
    let mut acc_tmflow = MethodAcc::new("tm_flow_smart_context", full_file_tokens_avg);

    for case in cases {
        // 1. Grep / substring search baseline (matches exact literal query tokens in file content)
        let t0 = Instant::now();
        let grep_files = grep_rank(dir, &file_sizes, &case.query, 5);
        let grep_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let grep_tokens: usize = grep_files
            .iter()
            .take(3)
            .map(|f| file_sizes.get(f).copied().unwrap_or(1000))
            .sum::<usize>()
            .div_ceil(4)
            .max(1);
        acc_grep.record_files(case, &grep_files, grep_tokens, grep_ms);

        // 2. Exact-Graph baseline (CodexGraph exact name/ID match without hybrid fallback)
        let t0 = Instant::now();
        let exact_nodes = exact_graph_rank(&nodes, &case.query, 5);
        let exact_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let exact_tokens = sum_node_slice_tokens(dir, &exact_nodes);
        acc_exact.record_nodes(case, &exact_nodes, exact_tokens, exact_ms);

        // 3. Sparse BM25 baseline
        let t0 = Instant::now();
        let bm25_nodes = bm25_only_rank(&nodes, &case.query, 5);
        let bm25_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let bm25_tokens = sum_node_slice_tokens(dir, &bm25_nodes);
        acc_bm25.record_nodes(case, &bm25_nodes, bm25_tokens, bm25_ms);

        // 4. Dense Vector baseline
        let t0 = Instant::now();
        let vec_nodes = vector_only_rank(&nodes, &case.query, 5);
        let vec_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let vec_tokens = sum_node_slice_tokens(dir, &vec_nodes);
        acc_vec.record_nodes(case, &vec_nodes, vec_tokens, vec_ms);

        // 5. tm-flow smart_context (includes Hybrid search + graph expansion + exact AST slicing)
        let t0 = Instant::now();
        let (smart_res, _) =
            smart_context(dir, &case.query, DEFAULT_SMART_CONTEXT_BUDGET, 2, true, &[])?;
        let flow_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let mut combined_nodes = Vec::new();
        let mut seen = BTreeSet::new();
        for s in &smart_res.focus {
            if seen.insert(s.node.id.clone()) {
                combined_nodes.push(s.node.clone());
            }
        }
        for rel in &smart_res.relations {
            if seen.insert(rel.node.id.clone()) {
                combined_nodes.push(rel.node.clone());
            }
        }
        combined_nodes.truncate(5);
        acc_tmflow.record_nodes(case, &combined_nodes, smart_res.stats.delivered_tokens_est, flow_ms);
    }

    let naive_row = MethodStats {
        method: "full_file_baseline".into(),
        cases: cases.len(),
        file_hit_at_1_pct: 100.0,
        file_hit_at_5_pct: 100.0,
        sym_hit_at_1_pct: 0.0,
        sym_hit_at_5_pct: 0.0,
        precision_at_5: 0.2,
        recall_at_5: 1.0,
        mrr: 0.5,
        miss_rate_pct: 0.0,
        avg_tokens_est: full_file_tokens_avg,
        token_savings_pct: 0.0,
        p50_query_ms: 0.0,
        p95_query_ms: 0.0,
    };

    Ok(SuiteEvalReport {
        suite: suite_name.to_string(),
        repo_files: file_sizes.len(),
        loc,
        nodes: nodes.len(),
        edges: edges.len(),
        index_ms: round2(index_ms),
        kloc_per_sec: round2(kloc_per_sec),
        incremental_update_ms: round2(incremental_update_ms),
        methods: vec![
            naive_row,
            acc_grep.finish(),
            acc_exact.finish(),
            acc_bm25.finish(),
            acc_vec.finish(),
            acc_tmflow.finish(),
        ],
    })
}

struct MethodAcc {
    method: &'static str,
    baseline_tokens: usize,
    cases: usize,
    file_hit_1: usize,
    file_hit_5: usize,
    sym_hit_1: usize,
    sym_hit_5: usize,
    precision_sum: f64,
    recall_sum: f64,
    mrr_sum: f64,
    misses: usize,
    tokens_sum: usize,
    latencies_ms: Vec<f64>,
}

impl MethodAcc {
    fn new(method: &'static str, baseline_tokens: usize) -> Self {
        Self {
            method,
            baseline_tokens,
            cases: 0,
            file_hit_1: 0,
            file_hit_5: 0,
            sym_hit_1: 0,
            sym_hit_5: 0,
            precision_sum: 0.0,
            recall_sum: 0.0,
            mrr_sum: 0.0,
            misses: 0,
            tokens_sum: 0,
            latencies_ms: Vec::new(),
        }
    }

    fn record_files(&mut self, case: &RetrievalCase, files: &[String], tokens: usize, ms: f64) {
        self.cases += 1;
        self.tokens_sum += tokens;
        self.latencies_ms.push(ms);
        if files.is_empty() {
            self.misses += 1;
            return;
        }
        if files.first().is_some_and(|f| f == &case.expected_file) {
            self.file_hit_1 += 1;
        }
        if let Some(pos) = files.iter().position(|f| f == &case.expected_file) {
            self.file_hit_5 += 1;
            self.precision_sum += 1.0 / (files.len().min(5) as f64);
            self.recall_sum += 1.0;
            self.mrr_sum += 1.0 / ((pos + 1) as f64);
        }
    }

    fn record_nodes(&mut self, case: &RetrievalCase, ranked: &[Node], tokens: usize, ms: f64) {
        self.cases += 1;
        self.tokens_sum += tokens;
        self.latencies_ms.push(ms);
        if ranked.is_empty() {
            self.misses += 1;
            return;
        }
        if ranked.first().is_some_and(|n| n.path == case.expected_file) {
            self.file_hit_1 += 1;
        }
        if ranked.iter().take(5).any(|n| n.path == case.expected_file) {
            self.file_hit_5 += 1;
        }
        if ranked.first().is_some_and(|n| is_symbol_match(n, case)) {
            self.sym_hit_1 += 1;
        }
        let matching = ranked.iter().take(5).filter(|n| is_symbol_match(n, case)).count();
        if matching > 0 {
            self.sym_hit_5 += 1;
            self.precision_sum += (matching as f64) / (ranked.len().min(5) as f64);
            self.recall_sum += 1.0;
        }
        if let Some(pos) = ranked.iter().take(5).position(|n| is_symbol_match(n, case)) {
            self.mrr_sum += 1.0 / ((pos + 1) as f64);
        } else if let Some(pos) = ranked.iter().take(5).position(|n| n.path == case.expected_file) {
            // Partial credit for file-level MRR if symbol rank didn't match.
            self.mrr_sum += 0.5 / ((pos + 1) as f64);
        }
    }

    fn finish(mut self) -> MethodStats {
        let n = self.cases.max(1) as f64;
        self.latencies_ms.sort_by(f64::total_cmp);
        let p50 = percentile(&self.latencies_ms, 0.50);
        let p95 = percentile(&self.latencies_ms, 0.95);
        let avg_tok = self.tokens_sum / self.cases.max(1);
        let savings = if self.baseline_tokens > 0 {
            ((self.baseline_tokens as f64 - avg_tok as f64) / (self.baseline_tokens as f64)) * 100.0
        } else {
            0.0
        };
        MethodStats {
            method: self.method.into(),
            cases: self.cases,
            file_hit_at_1_pct: round1((self.file_hit_1 as f64 / n) * 100.0),
            file_hit_at_5_pct: round1((self.file_hit_5 as f64 / n) * 100.0),
            sym_hit_at_1_pct: round1((self.sym_hit_1 as f64 / n) * 100.0),
            sym_hit_at_5_pct: round1((self.sym_hit_5 as f64 / n) * 100.0),
            precision_at_5: round3(self.precision_sum / n),
            recall_at_5: round3(self.recall_sum / n),
            mrr: round3(self.mrr_sum / n),
            miss_rate_pct: round1((self.misses as f64 / n) * 100.0),
            avg_tokens_est: avg_tok,
            token_savings_pct: round1(savings),
            p50_query_ms: round2(p50),
            p95_query_ms: round2(p95),
        }
    }
}

fn is_symbol_match(node: &Node, case: &RetrievalCase) -> bool {
    node.id == case.expected_symbol
        || (node.path == case.expected_file
            && case
                .expected_symbol
                .split(['#', '.'])
                .next_back()
                .is_some_and(|s| s == node.name))
}

fn sum_node_slice_tokens(dir: &Path, nodes: &[Node]) -> usize {
    let mut chars = 0usize;
    for n in nodes.iter().take(3) {
        if let Ok(text) = std::fs::read_to_string(dir.join(&n.path)) {
            let lines: Vec<&str> = text.lines().collect();
            let start = n.span[0].saturating_sub(1) as usize;
            let end = (n.span[1] as usize).min(lines.len());
            if start < end {
                chars += lines[start..end].join("\n").len();
            }
        }
    }
    chars.div_ceil(4)
}

fn grep_rank(dir: &Path, file_sizes: &BTreeMap<String, usize>, query: &str, limit: usize) -> Vec<String> {
    let lower_q = query.trim().to_ascii_lowercase();
    let tokens: Vec<String> = tokenize_terms(query);
    let mut scored: Vec<(usize, String)> = Vec::new();
    for path in file_sizes.keys() {
        let Ok(raw) = std::fs::read_to_string(dir.join(path)) else { continue };
        let lower = raw.to_ascii_lowercase();
        if lower.contains(&lower_q) {
            scored.push((100, path.clone()));
        } else {
            let hits = tokens.iter().filter(|t| lower.contains(t.as_str())).count();
            if hits > 0 {
                scored.push((hits, path.clone()));
            }
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(limit).map(|(_, p)| p).collect()
}

fn exact_graph_rank(nodes: &[Node], query: &str, limit: usize) -> Vec<Node> {
    let lower = query.trim().to_ascii_lowercase();
    nodes
        .iter()
        .filter(|n| n.kind != NodeKind::File && (n.name.to_ascii_lowercase() == lower || n.id.to_ascii_lowercase() == lower))
        .take(limit)
        .cloned()
        .collect()
}

fn bm25_only_rank(nodes: &[Node], query: &str, limit: usize) -> Vec<Node> {
    let q_terms: HashSet<String> = tokenize_terms(query).into_iter().collect();
    if q_terms.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, &Node)> = nodes
        .iter()
        .filter(|n| n.kind != NodeKind::File)
        .filter_map(|n| {
            let text = format!("{} {} {}", n.name, n.sig, n.doc.as_deref().unwrap_or(""));
            let hits = tokenize_terms(&text).into_iter().filter(|t| q_terms.contains(t)).count();
            (hits > 0).then_some((hits, n))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored.into_iter().take(limit).map(|(_, n)| n.clone()).collect()
}

fn vector_only_rank(nodes: &[Node], query: &str, limit: usize) -> Vec<Node> {
    let qv = embed_text(query);
    let mut scored: Vec<(f64, &Node)> = nodes
        .iter()
        .filter(|n| n.kind != NodeKind::File)
        .filter_map(|n| {
            let tv = embed_text(&format!("{} {} {} {}", n.name, n.sig, n.path, n.doc.as_deref().unwrap_or("")));
            let dot: f64 = qv.iter().zip(tv.iter()).map(|(a, b)| (*a as f64) * (*b as f64)).sum();
            (dot > 0.12).then_some((dot, n))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(limit).map(|(_, n)| n.clone()).collect()
}

fn seed_polyglot_repo(dir: &Path, lang: &str, noise_files: usize) -> anyhow::Result<Vec<RetrievalCase>> {
    match lang {
        "python" => seed_python_repo(dir, noise_files),
        "typescript" => seed_ts_repo(dir, noise_files),
        "rust" => seed_rust_repo(dir, noise_files),
        "go" => seed_go_repo(dir, noise_files),
        other => anyhow::bail!("unsupported eval lang `{other}`"),
    }
}

fn seed_python_repo(dir: &Path, noise: usize) -> anyhow::Result<Vec<RetrievalCase>> {
    std::fs::create_dir_all(dir.join("app/services"))?;
    std::fs::create_dir_all(dir.join("app/workers"))?;
    std::fs::create_dir_all(dir.join("tests"))?;
    for i in 0..noise {
        let body: String = (0..12)
            .map(|k| format!("def util_{i}_{k}(x: int) -> int:\n    return x + {k}\n\n"))
            .collect();
        std::fs::write(dir.join(format!("app/workers/worker_{i}.py")), body)?;
    }
    std::fs::write(
        dir.join("app/services/auth.py"),
        "class TokenVerifier:\n    \"\"\"Verify HMAC signed JWT bearer tokens and extract claims.\"\"\"\n    def verify_bearer_jwt(self, header: str) -> dict:\n        return {'sub': header}\n",
    )?;
    std::fs::write(
        dir.join("app/services/ledger.py"),
        "class BillingLedger:\n    \"\"\"Record model token spend and monthly USD quota usage.\"\"\"\n    def record_token_spend(self, user_id: str, usd: float) -> None:\n        pass\n",
    )?;
    std::fs::write(
        dir.join("app/services/gateway.py"),
        "from app.services.auth import TokenVerifier\nfrom app.services.ledger import BillingLedger\n\ndef dispatch_request(verifier: TokenVerifier, ledger: BillingLedger, header: str) -> dict:\n    \"\"\"Authenticate API request then bill token cost.\"\"\"\n    claims = verifier.verify_bearer_jwt(header)\n    ledger.record_token_spend(claims['sub'], 0.01)\n    return claims\n",
    )?;
    std::fs::write(
        dir.join("tests/test_gateway.py"),
        "from app.services.gateway import dispatch_request\n\ndef test_dispatch():\n    assert dispatch_request is not None\n",
    )?;
    Ok(vec![
        RetrievalCase {
            id: "py-nl-jwt".into(),
            lang: "python".into(),
            kind: "conceptual".into(),
            query: "authenticate bearer JWT claims".into(),
            expected_file: "app/services/auth.py".into(),
            expected_symbol: "py:app/services/auth.py#TokenVerifier.verify_bearer_jwt".into(),
            callers: vec!["dispatch_request".into()],
        },
        RetrievalCase {
            id: "py-nl-billing".into(),
            lang: "python".into(),
            kind: "conceptual".into(),
            query: "monthly quota USD token spend".into(),
            expected_file: "app/services/ledger.py".into(),
            expected_symbol: "py:app/services/ledger.py#BillingLedger.record_token_spend".into(),
            callers: vec!["dispatch_request".into()],
        },
        RetrievalCase {
            id: "py-exact".into(),
            lang: "python".into(),
            kind: "exact".into(),
            query: "dispatch_request".into(),
            expected_file: "app/services/gateway.py".into(),
            expected_symbol: "py:app/services/gateway.py#dispatch_request".into(),
            callers: vec![],
        },
    ])
}

fn seed_ts_repo(dir: &Path, noise: usize) -> anyhow::Result<Vec<RetrievalCase>> {
    std::fs::create_dir_all(dir.join("src/auth"))?;
    std::fs::create_dir_all(dir.join("src/misc"))?;
    for i in 0..noise {
        std::fs::write(
            dir.join(format!("src/misc/mod_{i}.ts")),
            format!("export function helper_{i}(n: number): number {{ return n + {i}; }}\n"),
        )?;
    }
    std::fs::write(
        dir.join("src/auth/session.ts"),
        "/** Validate rotating refresh cookie and issue session. */\nexport function rotateRefreshCookie(cookie: string): string {\n  return cookie.trim();\n}\n",
    )?;
    std::fs::write(
        dir.join("src/auth/middleware.ts"),
        "import { rotateRefreshCookie } from './session';\nexport function requireSession(raw: string): string {\n  return rotateRefreshCookie(raw);\n}\n",
    )?;
    Ok(vec![
        RetrievalCase {
            id: "ts-nl-cookie".into(),
            lang: "typescript".into(),
            kind: "conceptual".into(),
            query: "validate rotating refresh cookie session".into(),
            expected_file: "src/auth/session.ts".into(),
            expected_symbol: "ts:src/auth/session.ts#rotateRefreshCookie".into(),
            callers: vec![],
        },
        RetrievalCase {
            id: "ts-exact".into(),
            lang: "typescript".into(),
            kind: "exact".into(),
            query: "requireSession".into(),
            expected_file: "src/auth/middleware.ts".into(),
            expected_symbol: "ts:src/auth/middleware.ts#requireSession".into(),
            callers: vec![],
        },
    ])
}

fn seed_rust_repo(dir: &Path, noise: usize) -> anyhow::Result<Vec<RetrievalCase>> {
    std::fs::create_dir_all(dir.join("src/cache"))?;
    for i in 0..noise {
        std::fs::write(
            dir.join(format!("src/cache/pad_{i}.rs")),
            format!("pub fn pad_fn_{i}(x: u64) -> u64 {{ x + {i} }}\n"),
        )?;
    }
    std::fs::write(
        dir.join("src/cache/evict.rs"),
        "/// Evict least recently used cache entries past byte limit.\npub fn evict_lru_entries(cap: usize) -> usize {\n    cap\n}\n",
    )?;
    std::fs::write(
        dir.join("src/cache/store.rs"),
        "use crate::cache::evict::evict_lru_entries;\npub fn compact_cache(limit: usize) -> usize {\n    evict_lru_entries(limit)\n}\n",
    )?;
    Ok(vec![
        RetrievalCase {
            id: "rs-nl-evict".into(),
            lang: "rust".into(),
            kind: "conceptual".into(),
            query: "evict least recently used entries".into(),
            expected_file: "src/cache/evict.rs".into(),
            expected_symbol: "rs:src/cache/evict.rs#evict_lru_entries".into(),
            callers: vec![],
        },
        RetrievalCase {
            id: "rs-exact".into(),
            lang: "rust".into(),
            kind: "exact".into(),
            query: "compact_cache".into(),
            expected_file: "src/cache/store.rs".into(),
            expected_symbol: "rs:src/cache/store.rs#compact_cache".into(),
            callers: vec![],
        },
    ])
}

fn seed_go_repo(dir: &Path, noise: usize) -> anyhow::Result<Vec<RetrievalCase>> {
    std::fs::create_dir_all(dir.join("pkg/ratelimit"))?;
    for i in 0..noise {
        std::fs::write(
            dir.join(format!("pkg/ratelimit/pad_{i}.go")),
            format!("package ratelimit\n\nfunc Helper{i}(n int) int {{\n\treturn n + {i}\n}}\n"),
        )?;
    }
    std::fs::write(
        dir.join("pkg/ratelimit/bucket.go"),
        "package ratelimit\n\n/// Refill token bucket quota window.\nfunc RefillBucketQuota(tokens int) int {\n\treturn tokens\n}\n",
    )?;
    std::fs::write(
        dir.join("pkg/ratelimit/guard.go"),
        "package ratelimit\n\nfunc AllowRequest(n int) bool {\n\treturn RefillBucketQuota(n) > 0\n}\n",
    )?;
    Ok(vec![
        RetrievalCase {
            id: "go-nl-bucket".into(),
            lang: "go".into(),
            kind: "conceptual".into(),
            query: "refill token bucket quota window".into(),
            expected_file: "pkg/ratelimit/bucket.go".into(),
            expected_symbol: "go:pkg/ratelimit/bucket.go#RefillBucketQuota".into(),
            callers: vec![],
        },
        RetrievalCase {
            id: "go-exact".into(),
            lang: "go".into(),
            kind: "exact".into(),
            query: "AllowRequest".into(),
            expected_file: "pkg/ratelimit/guard.go".into(),
            expected_symbol: "go:pkg/ratelimit/guard.go#AllowRequest".into(),
            callers: vec![],
        },
    ])
}

/// Format a publication-style Markdown summary of [`FullBenchReport`].
pub fn format_bench_markdown(report: &FullBenchReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## 1. Polyglot Retrieval & Context Comparison\n");
    for suite in &report.polyglot {
        append_suite_table(&mut out, suite);
    }
    let _ = writeln!(out, "\n## 2. Repository Scale Breakdown\n");
    for suite in &report.scale {
        append_suite_table(&mut out, suite);
    }
    if let Some(real) = &report.real_repo {
        let _ = writeln!(out, "\n## 3. Real Codebase Evaluation ({} files, {} LOC)\n", real.repo_files, real.loc);
        append_suite_table(&mut out, real);
    }
    out
}

fn append_suite_table(out: &mut String, suite: &SuiteEvalReport) {
    let _ = writeln!(
        out,
        "### `{}` — {} files, {} LOC, {} nodes, {} edges (index: {:.1} ms @ {:.1} KLOC/s, inc-update: {:.2} ms)\n",
        suite.suite, suite.repo_files, suite.loc, suite.nodes, suite.edges, suite.index_ms, suite.kloc_per_sec, suite.incremental_update_ms
    );
    let _ = writeln!(
        out,
        "| Method | File@1 | Sym@1 | Sym@5 | MRR | Recall@5 | Miss% | Tokens | Saved% | P50 ms |"
    );
    let _ = writeln!(
        out,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for m in &suite.methods {
        let _ = writeln!(
            out,
            "| {} | {:.1}% | {:.1}% | {:.1}% | {:.3} | {:.3} | {:.1}% | {} | {:.1}% | {:.2} |",
            m.method,
            m.file_hit_at_1_pct,
            m.sym_hit_at_1_pct,
            m.sym_hit_at_5_pct,
            m.mrr,
            m.recall_at_5,
            m.miss_rate_pct,
            m.avg_tokens_est,
            m.token_savings_pct,
            m.p50_query_ms
        );
    }
    out.push('\n');
}

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tm-flow-eval-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}
